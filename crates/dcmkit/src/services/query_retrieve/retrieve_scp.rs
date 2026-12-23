//! What the retrieve SOP Classes as SCP share in serving a request, C-MOVE and C-GET: reading the
//! Identifier as a retrieve query, and the responses, Pending, final and refusals.

use std::future::Future;

use crate::dictionary::tags;
use crate::encoding::TransferSyntax;
use crate::net::dimse::{
    CGetRsp, CMoveRsp, Command, Priority, Status, StatusDetail, SubOperations,
};
use crate::net::negotiation::ImplementationIdentity;
use crate::net::server::Shutdown;
use crate::object::Dataset;
use crate::parser::Implementation;
use crate::query::{Level, Matching, Model};

use super::identifier;
use super::retrieve::{Tally, failed_list_identifier};
use super::scp::{comment, read_query_with};
use super::{
    MOVE_DESTINATION_UNKNOWN, OUT_OF_RESOURCES_UNABLE_TO_CALCULATE, PENDING, RetrieveCommand,
    RetrieveFailure, RetrieveRequest, UNABLE_TO_PROCESS,
};
use crate::services::scp::Operation;

/// The response to `request` with `status`, `detail`, the numbers of sub-operations `numbers`, and
/// an Identifier if `has_identifier`: a C-MOVE-RSP or a C-GET-RSP, as the request is.
fn response(
    request: &RetrieveCommand,
    status: Status,
    detail: StatusDetail,
    numbers: SubOperations,
    has_identifier: bool,
) -> Command {
    match request {
        RetrieveCommand::Move(request) => {
            let mut response = CMoveRsp::answering(request, status);
            response.detail = detail;
            response.sub_operations = numbers;
            response.has_identifier = has_identifier;
            response.into()
        }
        RetrieveCommand::Get(request) => {
            let mut response = CGetRsp::answering(request, status);
            response.detail = detail;
            response.sub_operations = numbers;
            response.has_identifier = has_identifier;
            response.into()
        }
    }
}

/// Numbers of sub-operations of zero, which every C-MOVE and C-GET response but a Pending or a
/// Cancel one has before any sub-operation (PS3.4 §C.4.2.1.7 to §C.4.2.1.9, §C.4.3.1.6 to
/// §C.4.3.1.8).
const NONE_PERFORMED: SubOperations = SubOperations {
    remaining: None,
    completed: Some(0),
    failed: Some(0),
    warning: Some(0),
};

/// Reads the request of `operation`, `request`, as a retrieve request of `model`: with the
/// transfer syntax of its context. `None` if it was refused, or the association has ended.
pub(super) async fn read(
    operation: &mut Operation<'_>,
    request: RetrieveCommand,
    model: Model,
    max_identifier_len: usize,
) -> Option<(RetrieveRequest, TransferSyntax)> {
    let context = *operation.context();
    // Resolved first: a syntax the library cannot read is refused before the Identifier is
    // read, as a `ContextSelector` of the application may accept one.
    let Some(transfer_syntax) = TransferSyntax::from_uid(context.transfer_syntax.as_str()) else {
        let failure = commented(
            RetrieveFailure::new(UNABLE_TO_PROCESS),
            "the transfer syntax is not supported",
        );
        respond_failure(operation, &request, failure).await;
        return None;
    };
    let query = match read_query_with(
        operation,
        model,
        context.transfer_syntax,
        max_identifier_len,
        |identifier| unique_keys(model, &identifier),
    )
    .await
    {
        Ok(query) => query,
        Err(Some(failure)) => {
            let failure = RetrieveFailure {
                status: failure.status(),
                detail: failure.detail().clone(),
            };
            respond_failure(operation, &request, failure).await;
            return None;
        }
        Err(None) => return None, // the association has ended
    };
    if let Some(failure) = unretrievable(&query) {
        respond_failure(operation, &request, failure).await;
        return None;
    }
    let proposal = operation.proposal();
    let retrieve = RetrieveRequest {
        query,
        connection: *operation.connection(),
        calling_ae_title: proposal.calling_ae_title,
        called_ae_title: proposal.called_ae_title,
        peer_implementation: proposal.user_information.implementation.clone(),
        request,
        transfer_syntax: context.transfer_syntax,
    };
    Some((retrieve, transfer_syntax))
}

/// Sends a Pending response to `request` with the numbers of `tally` (PS3.4 §C.4.2.1.6,
/// §C.4.3.1.5): whether it went out; if not, the association has ended.
pub(super) async fn respond_pending(
    operation: &mut Operation<'_>,
    request: &RetrieveCommand,
    tally: &Tally,
) -> bool {
    let pending = response(
        request,
        PENDING,
        StatusDetail::new(),
        tally.pending(),
        false,
    );
    operation.respond(&pending, None::<&[u8]>).await.is_ok()
}

/// Sends the final response to `request` once its sub-operations have ended, as `tally` counts
/// them: Cancel, with those not initiated as the remaining ones, if they were `stopped`; else the
/// status the tally comes to. Its Identifier is the Failed SOP Instance UID List, if one failed
/// (PS3.4 §C.4.2.1.4.2, §C.4.3.1.3.2).
pub(super) async fn respond_final(
    operation: &mut Operation<'_>,
    request: &RetrieveCommand,
    tally: &Tally,
    stopped: bool,
    transfer_syntax: TransferSyntax,
) {
    let (status, numbers) = if stopped {
        // Sub-operations terminated due to Cancel Indication (PS3.4 Table C.4-2, Table C.4-3); a
        // shutdown ends them the same way.
        (Status::CANCEL, tally.cancelled())
    } else {
        (tally.status(), tally.performed())
    };
    let identifier = if tally.failed().is_empty() {
        None
    } else {
        let list = failed_list_identifier(tally.failed(), transfer_syntax);
        let Ok(encoded) = identifier::encode(&list, transfer_syntax) else {
            // Not possible: a UID list encodes in every transfer syntax, as UN where it is too
            // long for UI. Were it to fail, the response would still need its Identifier (PS3.4
            // §C.4.2.1.4.2), which cannot be had: Processing failure says so.
            let refusal = response(
                request,
                Status::PROCESSING_FAILURE,
                StatusDetail::new(),
                tally.performed(),
                false,
            );
            let _ = operation.respond(&refusal, None::<&[u8]>).await;
            return;
        };
        Some(encoded)
    };
    let last = response(
        request,
        status,
        StatusDetail::new(),
        numbers,
        identifier.is_some(),
    );
    // Any error is one of the association, which is over.
    let _ = operation.respond(&last, identifier.as_deref()).await;
}

/// `identifier`, the Identifier of a C-MOVE or C-GET request of `model`, with only the attributes
/// a baseline retrieve SCP acts on: Query/Retrieve Level (0008,0052), the Unique Keys of that
/// level and of the levels above it (PS3.4 §C.2.2.1.1), and Specific Character Set (0008,0005),
/// Timezone Offset From UTC (0008,0201) and Query/Retrieve View (0008,0053), which the query
/// carries. A retrieve's Identifier has no other key (PS3.4 §C.4.2.1.4.1, §C.4.3.1.3.1), and the
/// SCP selects the entities by the Unique Keys alone (PS3.4 §C.4.2.3.1, §C.4.3.3.1): any other
/// key, of any level, a private attribute too, is ignored, not refused. With no level that can be
/// read, every Unique Key is kept, and
/// [`Query::from_identifier`](crate::query::Query::from_identifier) refuses the Identifier for its
/// level.
fn unique_keys(model: Model, identifier: &Dataset<'static>) -> Dataset<'static> {
    let level = identifier
        .get(tags::QUERY_RETRIEVE_LEVEL)
        .and_then(|element| element.value_bytes())
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|text| Level::from_code(text.trim_matches(' ')))
        .filter(|&level| model.has_level(level));
    let carried = [
        tags::QUERY_RETRIEVE_LEVEL,
        tags::SPECIFIC_CHARACTER_SET,
        tags::TIMEZONE_OFFSET_FROM_UTC,
        tags::QUERY_RETRIEVE_VIEW,
    ];
    let mut kept = Dataset::new();
    for element in identifier {
        let tag = element.tag;
        let is_unique_key = model.key(tag).is_some_and(|(key_level, _)| {
            model.unique_key(key_level) == Some(tag) && level.is_none_or(|level| key_level <= level)
        });
        if carried.contains(&tag) || is_unique_key {
            kept.insert(element.clone());
        }
    }
    kept
}

/// Why `query` selects no entities a retrieve can send, if it does not: the Unique Key of its
/// level asks for another matching than Single Value or List of UID Matching. The SCU of a C-MOVE
/// or C-GET supplies one value, or a list of UIDs, for that key (PS3.4 §C.4.2.2.1, §C.4.3.2.1),
/// and the SCP identifies the entities to send by it (PS3.4 §C.4.2.3.1, §C.4.3.3.1): a universal,
/// wild card or range value there names no entity. Error: Data Set does not match SOP Class,
/// A900H, with that key as the Offending Element. The Unique Keys of the levels above are single
/// values already: [`Query::from_identifier`](crate::query::Query::from_identifier) refuses any
/// other matching there (PS3.4 §C.4.1.2.1).
fn unretrievable(query: &crate::query::Query) -> Option<RetrieveFailure> {
    let tag = query.model().unique_key(query.level())?;
    let key = query.key(tag)?;
    if matches!(key.matching(), Matching::Single(_) | Matching::UidList(_)) {
        return None;
    }
    let failure = RetrieveFailure::does_not_match_sop_class().with_offending_elements([tag]);
    Some(commented(
        failure,
        &format!("Unique Key {tag} is not one value or a UID list"),
    ))
}

/// Runs `work` until it ends, or a C-CANCEL for `operation` comes, or the association ends, or
/// `shutdown` is requested: `None` then, and `work` is dropped.
pub(super) async fn until_stopped<F: Future>(
    operation: &mut Operation<'_>,
    shutdown: &Shutdown,
    work: F,
) -> Option<F::Output> {
    tokio::select! {
        biased;
        () = operation.cancelled() => None,
        () = shutdown.requested() => None,
        output = work => Some(output),
    }
}

/// Answers `request` with Cancel and no sub-operations, if a C-CANCEL or the shutdown stopped
/// it; with nothing if the association has ended.
pub(super) async fn respond_stopped(
    operation: &mut Operation<'_>,
    request: &RetrieveCommand,
    shutdown: &Shutdown,
) {
    if !operation.is_cancelled() && !shutdown.is_requested() {
        return; // the association has ended
    }
    let cancel = response(
        request,
        Status::CANCEL,
        StatusDetail::new(),
        NONE_PERFORMED,
        false,
    );
    let _ = operation.respond(&cancel, None::<&[u8]>).await;
}

/// Answers `request` with `failure`, and numbers of sub-operations of zero, which every C-MOVE
/// and C-GET response but a Cancel one has (PS3.4 §C.4.2.1.7 to §C.4.2.1.9, §C.4.3.1.6 to
/// §C.4.3.1.8).
pub(super) async fn respond_failure(
    operation: &mut Operation<'_>,
    request: &RetrieveCommand,
    failure: RetrieveFailure,
) {
    let mut detail = failure.detail;
    if matches!(
        failure.status,
        OUT_OF_RESOURCES_UNABLE_TO_CALCULATE | MOVE_DESTINATION_UNKNOWN
    ) {
        // PS3.4 Table C.4-2 and Table C.4-3 relate only an Error Comment to A701H and A801H.
        detail.offending_elements = None;
    }
    let refusal = response(request, failure.status, detail, NONE_PERFORMED, false);
    // A detail that cannot be sent is refused before anything is sent, and the frame answers
    // with Processing failure. Any other error is one of the association, which is over.
    let _ = operation.respond(&refusal, None::<&[u8]>).await;
}

/// `failure`, with `text` as its Error Comment.
pub(super) fn commented(failure: RetrieveFailure, text: &str) -> RetrieveFailure {
    match comment(text) {
        Some(comment) => failure.with_error_comment(comment),
        None => failure,
    }
}

/// `priority` as the C-STOREs can send it: one the standard does not define, which cannot be
/// sent, as MEDIUM.
pub(super) const fn sendable(priority: Priority) -> Priority {
    match priority {
        Priority::Other(_) => Priority::Medium,
        priority => priority,
    }
}

/// `identity`, an implementation as an association announced it, as one to announce again;
/// `None` if it is malformed.
pub(super) fn implementation(identity: &ImplementationIdentity) -> Option<Implementation> {
    let class_uid = identity.class_uid.uid()?;
    let version_name = std::str::from_utf8(identity.version_name.as_deref()?).ok()?;
    Implementation::new(class_uid.as_str(), version_name).ok()
}

#[cfg(test)]
mod tests {
    use crate::core::{Tag, Vr};
    use crate::dictionary::tags;
    use crate::net::dimse::Priority;
    use crate::object::{DataElement, Dataset};
    use crate::query::Model;

    use super::{sendable, unique_keys};

    /// The tags of `identifier` once [`unique_keys`] has kept what it keeps.
    fn kept(model: Model, identifier: &Dataset<'static>) -> Vec<Tag> {
        unique_keys(model, identifier)
            .iter()
            .map(|element| element.tag)
            .collect()
    }

    fn text(dataset: &mut Dataset<'static>, tag: Tag, vr: Vr, value: &[u8]) {
        dataset.insert(DataElement::bytes(tag, vr, value.to_vec()));
    }

    #[test]
    fn only_the_unique_keys_of_the_level_and_above_are_kept() {
        let mut study = Dataset::new();
        text(
            &mut study,
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            b"ISO_IR 100",
        );
        text(&mut study, tags::QUERY_RETRIEVE_LEVEL, Vr::Cs, b"STUDY ");
        text(&mut study, tags::PATIENT_ID, Vr::Lo, b"P1");
        text(&mut study, tags::PATIENT_NAME, Vr::Pn, b"DOE^JANE");
        text(&mut study, tags::STUDY_DATE, Vr::Da, b"20260101");
        study
            .set_uid(tags::STUDY_INSTANCE_UID, "1.2.3")
            .expect("a UID");
        study
            .set_uid(tags::SERIES_INSTANCE_UID, "1.2.3.4")
            .expect("a UID");
        study
            .set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4.5")
            .expect("a UID");
        text(&mut study, Tag::new(0x0009, 0x0010), Vr::Lo, b"ACME");
        assert_eq!(
            kept(Model::PatientRoot, &study),
            [
                tags::SPECIFIC_CHARACTER_SET,
                tags::QUERY_RETRIEVE_LEVEL,
                tags::PATIENT_ID,
                tags::STUDY_INSTANCE_UID
            ]
        );
        // Patient ID is a key of the STUDY level in the Study Root model, not a Unique Key.
        assert_eq!(
            kept(Model::StudyRoot, &study),
            [
                tags::SPECIFIC_CHARACTER_SET,
                tags::QUERY_RETRIEVE_LEVEL,
                tags::STUDY_INSTANCE_UID
            ]
        );

        // Without a level, every Unique Key stays, for the query to refuse.
        let mut no_level = Dataset::new();
        no_level
            .set_uid(tags::STUDY_INSTANCE_UID, "1.2.3")
            .expect("a UID");
        no_level
            .set_uid(tags::SERIES_INSTANCE_UID, "1.2.3.4")
            .expect("a UID");
        text(&mut no_level, tags::MODALITY, Vr::Cs, b"CT");
        assert_eq!(
            kept(Model::StudyRoot, &no_level),
            [tags::STUDY_INSTANCE_UID, tags::SERIES_INSTANCE_UID]
        );
    }

    #[test]
    fn a_priority_that_cannot_be_sent_is_medium() {
        assert_eq!(sendable(Priority::High), Priority::High);
        assert_eq!(sendable(Priority::Low), Priority::Low);
        assert_eq!(sendable(Priority::Other(7)), Priority::Medium);
    }
}
