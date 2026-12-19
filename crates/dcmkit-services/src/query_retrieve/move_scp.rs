//! The Query/Retrieve MOVE SOP Classes as SCP: the service that answers C-MOVEs, sending the
//! instances its handler names to the Move Destination over Storage associations of its own.

use std::future::Future;
use std::pin::pin;

use dcmkit_core::Uid;
use dcmkit_dictionary::{tags, uids};
use dcmkit_encoding::TransferSyntax;
use dcmkit_net::association::AssociationOptions;
use dcmkit_net::dimse::{
    CMoveRq, CMoveRsp, Command, CommandField, Priority, Status, SubOperations,
};
use dcmkit_net::negotiation::ImplementationIdentity;
use dcmkit_net::server::Shutdown;
use dcmkit_object::Dataset;
use dcmkit_parser::Implementation;
use dcmkit_query::{Level, Matching, Model};

use super::Destinations;
use super::identifier;
use super::retrieve::{Tally, failed_list_identifier};
use super::scp::{comment, read_query_with};
use super::{
    DEFAULT_MAX_IDENTIFIER_LEN, MOVE_DESTINATION_UNKNOWN, OUT_OF_RESOURCES_UNABLE_TO_CALCULATE,
    PATIENT_ROOT_MOVE, PENDING, RetrieveCommand, RetrieveFailure, RetrieveHandler, RetrieveRequest,
    STUDY_ROOT_MOVE, UNABLE_TO_PROCESS, move_model,
};
use crate::scp::{Operation, Service, SopClass};
use crate::standard_uid;
use crate::storage::{NotSent, StoreScu};

/// The Query/Retrieve MOVE SOP Classes as SCP: the [`Service`] of an [`Scp`](crate::scp::Scp)
/// that answers C-MOVEs of the Patient Root and Study Root Query/Retrieve Information Models
/// (PS3.4 §C.6.1.3, §C.6.2.3). It asks its [`Destinations`] where the Move Destination is, its
/// [`RetrieveHandler`] which instances the query selects, and sends them there by C-STORE, as
/// the SCU of the Storage Service Class, over associations of its own (PS3.4 §C.4.2.3.1).
///
/// It serves both SOP Classes in Explicit VR Little Endian, then Implicit VR Little Endian, by
/// default; [`with_transfer_syntaxes`](Self::with_transfer_syntaxes) changes that. Only the
/// baseline behavior is performed (PS3.4 §C.4.2.3.1): no extended negotiation is answered, so
/// relational retrieve and Enhanced Multi-Frame Image Conversion are never agreed.
///
/// The C-STOREs go through a [`StoreScu`]: each instance is sent in exactly the transfer syntax
/// it is stored in, over as many associations as its presentation contexts need, 128 to each
/// (PS3.8 §9.3.2.2). They call the destination's AE title, as this SCP's AE title, the Called AE
/// Title of the C-MOVE's association; they carry the Move Originator Application Entity Title,
/// the C-MOVE's Calling AE Title, and Move Originator Message ID, the C-MOVE's Message ID (PS3.7
/// §9.3.1.1); and they have the C-MOVE's Priority (PS3.4 §C.4.2.1.2).
///
/// For each request:
///
/// | The request | The responses |
/// |-------------|---------------|
/// | an Identifier longer than [`with_max_identifier_len`](Self::with_max_identifier_len) allows, or that does not decode | Failed: Unable to process, C000H, with an Error Comment |
/// | an Identifier that is no query of the model, once the keys that are no Unique Keys of its level or of a level above are dropped (see below) | Error: Data Set does not match SOP Class, A900H, with an Error Comment, and an Offending Element where the error names an element |
/// | a Unique Key of the query's level that asks for another matching than Single Value or List of UID Matching: universal, wild card, range (PS3.4 §C.4.2.2.1) | A900H, with an Error Comment, and that key as the Offending Element, before the destination is resolved or the handler runs |
/// | a Move Destination the [`Destinations`] do not know | Refused: Move Destination unknown, A801H, with an Error Comment |
/// | a query the handler fails | the handler's [`RetrieveFailure`] |
/// | a query that selects instances | a Pending response, FF00H, after each sub-operation, with the numbers of Remaining, Completed, Failed and Warning ones; then the final response, with Completed, Failed and Warning |
///
/// The final status of the sub-operations is Success, 0000H, if all of them succeeded, or there
/// were none; Warning, B000H, if some had a Warning status, or failed, but not all failed; and if
/// all failed, Refused: Out of resources - Unable to perform sub-operations, A702H, when no
/// association with the destination could be established, else Failed: Sub-operations Complete -
/// All yielding Failure, C000H (PS3.4 §C.4.2.3.1, Table C.4-2). A sub-operation fails with a
/// Failure response, or with none: no presentation context was accepted for its instance, the
/// destination could not be reached, the association was lost, or the instance could not be read.
/// Where one failed, the final response has an Identifier, the Failed SOP Instance UID List
/// (0008,0058) (PS3.4 §C.4.2.1.4.2).
///
/// A C-CANCEL-MOVE request, or the server's shutdown, lets the C-STORE in flight end, starts no
/// more, releases the Storage association, and answers Cancel, FE00H, with the numbers of the
/// sub-operations performed, and those not initiated as the remaining ones. Before any
/// sub-operation, while the destination is resolved or the handler runs, it drops their future,
/// and answers Cancel with no sub-operations. A refusal or a failure carries Completed, Failed
/// and Warning numbers of zero, as every C-MOVE response but a Cancel one has them (PS3.4
/// §C.4.2.1.7 to §C.4.2.1.9).
///
/// The refusals before any sub-operation, C000H, A900H, A801H and the handler's
/// [`RetrieveFailure`], have no Identifier: no sub-operation failed, so the Failed SOP Instance
/// UID List is absent, and no data set is sent (PS3.4 §C.4.2.1.4.2).
///
/// The association goes on after each of them. If it ends during the sub-operations, they stop
/// as they do on a cancel, and nothing more is sent (PS3.4 §C.4.2.3.1 leaves this undefined).
///
/// Only the Unique Keys of the Identifier, those of its level and of the levels above (PS3.4
/// §C.2.2.1.1), are read: a C-MOVE's Identifier has no other key (PS3.4 §C.4.2.1.4.1), and the
/// SCP selects the instances by them alone (PS3.4 §C.4.2.3.1). Any other key, of any level, is
/// ignored, not refused as a baseline C-FIND SCP refuses it; the rest of the Identifier is read
/// with [`Query::from_identifier`](dcmkit_query::Query::from_identifier), which still refuses a
/// missing Unique Key, or one of a level above with more than one value. The Unique Key of the
/// query's level must ask for Single Value or List of UID Matching (PS3.4 §C.4.2.2.1), where a
/// C-FIND accepts a wild card too: anything else names no entity to send, and is refused with
/// A900H.
///
/// # Timeouts
///
/// While the sub-operations run, the C-MOVE's SCU sends nothing: it waits for the responses, and
/// the SCP waits for a C-CANCEL. The SCP's association then counts as idle, and is aborted once
/// its [idle timeout](dcmkit_net::association::AssociationOptions::idle_timeout) runs out, 60
/// seconds by default. That timeout must exceed the longest single sub-operation, a C-STORE of
/// the largest instance to the slowest destination, and the run of the handler's
/// [`instances`](RetrieveHandler::instances) and of the [`Destinations`]: the server's
/// [`ServerOptions::with_association`], with [`AssociationOptions::with_idle_timeout`], sets it:
///
/// ```
/// use std::time::Duration;
///
/// use dcmkit_net::association::AssociationOptions;
/// use dcmkit_net::server::ServerOptions;
///
/// let idle = AssociationOptions::new().with_idle_timeout(Some(Duration::from_secs(600)));
/// let options = ServerOptions::new().with_association(idle);
/// # let _ = options;
/// ```
///
/// The Storage associations have their own, from
/// [`with_association_options`](Self::with_association_options).
///
/// [`ServerOptions::with_association`]: dcmkit_net::server::ServerOptions::with_association
/// [`AssociationOptions::with_idle_timeout`]: dcmkit_net::association::AssociationOptions::with_idle_timeout
///
/// ```
/// use dcmkit_services::query_retrieve::{AeRegistry, Move, Records};
/// use dcmkit_services::scp::Scp;
/// use dcmkit_parser::Implementation;
///
/// let registry = AeRegistry::new().with("WORKSTATION".parse()?, "10.0.0.7:11112");
/// let service = Move::new(Records::new([]), registry).with_max_identifier_len(64 * 1024);
/// # let identity = Implementation::LIBRARY;
/// let scp = Scp::new(identity).with_service(service);
/// assert_eq!(scp.sop_classes().count(), 3, "Verification, and the two MOVE SOP Classes");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Move<H, D> {
    handler: H,
    destinations: D,
    transfer_syntaxes: Vec<Uid>,
    max_identifier_len: usize,
    association_options: AssociationOptions,
    identity: Option<Implementation>,
}

impl<H: RetrieveHandler, D: Destinations> Move<H, D> {
    /// The service, asking `handler` for the instances and `destinations` for the Move
    /// Destination, for both MOVE SOP Classes in Explicit VR Little Endian, then Implicit VR
    /// Little Endian, with Identifiers of at most [`DEFAULT_MAX_IDENTIFIER_LEN`] bytes, and the
    /// default [`AssociationOptions`] for the Storage associations.
    #[must_use]
    pub fn new(handler: H, destinations: D) -> Self {
        Self {
            handler,
            destinations,
            transfer_syntaxes: vec![
                standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN),
            ],
            max_identifier_len: DEFAULT_MAX_IDENTIFIER_LEN,
            association_options: AssociationOptions::new(),
            identity: None,
        }
    }
}

impl<H, D> Move<H, D> {
    /// This service, serving its SOP Classes in `transfer_syntaxes`, the preferred one first, in
    /// place of those it served. A transfer syntax this library cannot read and write
    /// ([`TransferSyntax::from_uid`] does not know it) is left out.
    #[must_use]
    pub fn with_transfer_syntaxes(
        mut self,
        transfer_syntaxes: impl IntoIterator<Item = Uid>,
    ) -> Self {
        self.transfer_syntaxes.clear();
        for transfer_syntax in transfer_syntaxes {
            if TransferSyntax::from_uid(transfer_syntax.as_str()).is_some()
                && !self.transfer_syntaxes.contains(&transfer_syntax)
            {
                self.transfer_syntaxes.push(transfer_syntax);
            }
        }
        self
    }

    /// This service, answering a request whose Identifier is longer than `len` bytes, as received
    /// or once inflated, with Failed: Unable to process, C000H, in place of
    /// [`DEFAULT_MAX_IDENTIFIER_LEN`].
    #[must_use]
    pub const fn with_max_identifier_len(mut self, len: usize) -> Self {
        self.max_identifier_len = len;
        self
    }

    /// This service, opening the Storage associations to the destinations with `options`.
    #[must_use]
    pub const fn with_association_options(mut self, options: AssociationOptions) -> Self {
        self.association_options = options;
        self
    }

    /// This service, announcing `identity` on the Storage associations (PS3.7 Annex D.3.3.2).
    /// By default they announce the implementation the C-MOVE's association was accepted with,
    /// the [`Scp`](crate::scp::Scp)'s, or [`Implementation::LIBRARY`] where that is malformed.
    #[must_use]
    pub const fn with_identity(mut self, identity: Implementation) -> Self {
        self.identity = Some(identity);
        self
    }

    /// The handler that names the instances.
    #[must_use]
    pub const fn handler(&self) -> &H {
        &self.handler
    }

    /// What resolves the Move Destinations.
    #[must_use]
    pub const fn destinations(&self) -> &D {
        &self.destinations
    }

    /// The transfer syntaxes it serves its SOP Classes in, the preferred one first.
    #[must_use]
    pub fn transfer_syntaxes(&self) -> &[Uid] {
        &self.transfer_syntaxes
    }

    /// The most bytes an Identifier may have.
    #[must_use]
    pub const fn max_identifier_len(&self) -> usize {
        self.max_identifier_len
    }

    /// The options of the Storage associations.
    #[must_use]
    pub const fn association_options(&self) -> &AssociationOptions {
        &self.association_options
    }
}

impl<H: RetrieveHandler, D: Destinations> Service for Move<H, D> {
    fn sop_classes(&self) -> Vec<SopClass> {
        [PATIENT_ROOT_MOVE, STUDY_ROOT_MOVE]
            .into_iter()
            .map(|sop_class| SopClass::new(sop_class, self.transfer_syntaxes.iter().copied()))
            .collect()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_MOVE_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CMoveRq(request) = operation.command().clone() else {
            return; // not possible: the frame gives C-MOVE requests only
        };
        let Some((retrieve, transfer_syntax)) = self.read(operation, &request).await else {
            return; // refused, or the association has ended
        };
        let own = operation
            .acceptance()
            .user_information
            .implementation
            .clone();
        let shutdown = operation.shutdown().clone();

        let resolving = self
            .destinations
            .resolve(request.move_destination, &retrieve);
        let destination = match until_stopped(operation, &shutdown, resolving).await {
            Some(Some(destination)) => destination,
            Some(None) => {
                let failure = commented(
                    RetrieveFailure::new(MOVE_DESTINATION_UNKNOWN),
                    &format!("Move Destination {} unknown", request.move_destination),
                );
                respond_failure(operation, &request, failure).await;
                return;
            }
            None => return respond_stopped(operation, &request, &shutdown).await,
        };
        let instances =
            match until_stopped(operation, &shutdown, self.handler.instances(&retrieve)).await {
                Some(Ok(instances)) => instances,
                Some(Err(failure)) => {
                    respond_failure(operation, &request, failure).await;
                    return;
                }
                None => return respond_stopped(operation, &request, &shutdown).await,
            };

        let identity = self
            .identity
            .or_else(|| implementation(&own))
            .unwrap_or(Implementation::LIBRARY);
        let scu = StoreScu::new(
            identity,
            retrieve.called_ae_title,
            destination.called_ae_title(),
        )
        .with_priority(sendable(request.priority))
        .with_association_options(self.association_options)
        .with_move_originator(retrieve.calling_ae_title, request.message_id);
        let mut tally = Tally::new(instances.len());
        let mut run = scu.run(destination.address().to_owned(), instances);
        // Whether the sub-operations are to stop: a C-CANCEL, the shutdown, or the end of the
        // association.
        let mut stopping = false;
        // Whether the association has ended.
        let mut ended = false;
        loop {
            if stopping {
                run.stop();
            }
            let next = {
                let mut next = pin!(run.next());
                loop {
                    // The C-STORE in flight ends whatever comes: a C-CANCEL only keeps more from
                    // starting (PS3.4 §C.4.2.3.1).
                    tokio::select! {
                        biased;
                        () = operation.cancelled(), if !stopping => {
                            stopping = true;
                            ended = !operation.is_cancelled();
                        }
                        () = shutdown.requested(), if !stopping => stopping = true,
                        outcome = &mut next => break outcome,
                    }
                }
            };
            let Some(outcome) = next else { break };
            if matches!(outcome.result, Err(NotSent::Stopped)) {
                continue; // not initiated: counted as remaining
            }
            tally.record(&outcome);
            self.handler.sub_operation(&retrieve, &outcome).await;
            if !stopping {
                let mut response = CMoveRsp::answering(&request, PENDING);
                response.sub_operations = tally.pending();
                if operation
                    .respond(&response.into(), None::<&[u8]>)
                    .await
                    .is_err()
                {
                    stopping = true;
                    ended = true;
                }
            }
        }
        if !ended {
            respond_final(operation, &request, &tally, stopping, transfer_syntax).await;
        }
    }
}

impl<H: RetrieveHandler, D: Destinations> Move<H, D> {
    /// Reads the request of `operation`, `request`, as a retrieve request: with the transfer
    /// syntax of its context. `None` if it was refused, or the association has ended.
    async fn read(
        &self,
        operation: &mut Operation<'_>,
        request: &CMoveRq,
    ) -> Option<(RetrieveRequest, TransferSyntax)> {
        let context = *operation.context();
        let Some(model) = move_model(context.abstract_syntax) else {
            return None; // not possible: the frame gives requests of our SOP Classes only
        };
        // Resolved first: a syntax the library cannot read is refused before the Identifier is
        // read, as a `ContextSelector` of the application may accept one.
        let Some(transfer_syntax) = TransferSyntax::from_uid(context.transfer_syntax.as_str())
        else {
            let failure = commented(
                RetrieveFailure::new(UNABLE_TO_PROCESS),
                "the transfer syntax is not supported",
            );
            respond_failure(operation, request, failure).await;
            return None;
        };
        let query = match read_query_with(
            operation,
            model,
            context.transfer_syntax,
            self.max_identifier_len,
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
                respond_failure(operation, request, failure).await;
                return None;
            }
            Err(None) => return None, // the association has ended
        };
        if let Some(failure) = unretrievable(&query) {
            respond_failure(operation, request, failure).await;
            return None;
        }
        let proposal = operation.proposal();
        let retrieve = RetrieveRequest {
            query,
            connection: *operation.connection(),
            calling_ae_title: proposal.calling_ae_title,
            called_ae_title: proposal.called_ae_title,
            peer_implementation: proposal.user_information.implementation.clone(),
            request: RetrieveCommand::Move(request.clone()),
            transfer_syntax: context.transfer_syntax,
        };
        Some((retrieve, transfer_syntax))
    }
}

/// Sends the final response to `request` once its sub-operations have ended, as `tally` counts
/// them: Cancel, with those not initiated as the remaining ones, if they were `stopped`; else the
/// status the tally comes to. Its Identifier is the Failed SOP Instance UID List, if one failed
/// (PS3.4 §C.4.2.1.4.2).
async fn respond_final(
    operation: &mut Operation<'_>,
    request: &CMoveRq,
    tally: &Tally,
    stopped: bool,
    transfer_syntax: TransferSyntax,
) {
    let (status, numbers) = if stopped {
        // Sub-operations terminated due to Cancel Indication (PS3.4 Table C.4-2); a shutdown ends
        // them the same way.
        (Status::CANCEL, tally.cancelled())
    } else {
        (tally.status(), tally.performed())
    };
    let mut response = CMoveRsp::answering(request, status);
    response.sub_operations = numbers;
    let identifier = if tally.failed().is_empty() {
        None
    } else {
        let list = failed_list_identifier(tally.failed(), transfer_syntax);
        let Ok(encoded) = identifier::encode(&list, transfer_syntax) else {
            // Not possible: a UID list encodes in every transfer syntax, as UN where it is too
            // long for UI. Were it to fail, the response would still need its Identifier (PS3.4
            // §C.4.2.1.4.2), which cannot be had: Processing failure says so.
            let mut refusal = CMoveRsp::answering(request, Status::PROCESSING_FAILURE);
            refusal.sub_operations = tally.performed();
            let _ = operation.respond(&refusal.into(), None::<&[u8]>).await;
            return;
        };
        Some(encoded)
    };
    response.has_identifier = identifier.is_some();
    // Any error is one of the association, which is over.
    let _ = operation
        .respond(&response.into(), identifier.as_deref())
        .await;
}

/// `identifier`, the Identifier of a C-MOVE request of `model`, with only the attributes a
/// baseline C-MOVE SCP acts on: Query/Retrieve Level (0008,0052), the Unique Keys of that level
/// and of the levels above it (PS3.4 §C.2.2.1.1), and Specific Character Set (0008,0005),
/// Timezone Offset From UTC (0008,0201) and Query/Retrieve View (0008,0053), which the query
/// carries. A C-MOVE's Identifier has no other key (PS3.4 §C.4.2.1.4.1), and the SCP selects the
/// entities by the Unique Keys alone (PS3.4 §C.4.2.3.1): any other key, of any level, a private
/// attribute too, is ignored, not refused. With no level that can be read, every Unique Key is
/// kept, and [`Query::from_identifier`](dcmkit_query::Query::from_identifier) refuses the
/// Identifier for its level.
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

/// Why `query` selects no entities a C-MOVE can retrieve, if it does not: the Unique Key of its
/// level asks for another matching than Single Value or List of UID Matching. The SCU of a
/// C-MOVE supplies one value, or a list of UIDs, for that key (PS3.4 §C.4.2.2.1), and the SCP
/// identifies the entities to send by it (PS3.4 §C.4.2.3.1): a universal, wild card or range
/// value there names no entity. Error: Data Set does not match SOP Class, A900H, with that key as
/// the Offending Element. The Unique Keys of the levels above are single values already:
/// [`Query::from_identifier`](dcmkit_query::Query::from_identifier) refuses any other matching
/// there (PS3.4 §C.4.1.2.1).
fn unretrievable(query: &dcmkit_query::Query) -> Option<RetrieveFailure> {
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
async fn until_stopped<F: Future>(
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
async fn respond_stopped(operation: &mut Operation<'_>, request: &CMoveRq, shutdown: &Shutdown) {
    if !operation.is_cancelled() && !shutdown.is_requested() {
        return; // the association has ended
    }
    let mut response = CMoveRsp::answering(request, Status::CANCEL);
    response.sub_operations = SubOperations {
        remaining: None,
        completed: Some(0),
        failed: Some(0),
        warning: Some(0),
    };
    let _ = operation.respond(&response.into(), None::<&[u8]>).await;
}

/// Answers `request` with `failure`, and numbers of sub-operations of zero, which every C-MOVE
/// response but a Cancel one has (PS3.4 §C.4.2.1.7 to §C.4.2.1.9).
async fn respond_failure(
    operation: &mut Operation<'_>,
    request: &CMoveRq,
    failure: RetrieveFailure,
) {
    let mut response = CMoveRsp::answering(request, failure.status);
    response.detail = failure.detail;
    if matches!(
        failure.status,
        OUT_OF_RESOURCES_UNABLE_TO_CALCULATE | MOVE_DESTINATION_UNKNOWN
    ) {
        // PS3.4 Table C.4-2 relates only an Error Comment to A701H and A801H.
        response.detail.offending_elements = None;
    }
    response.sub_operations = SubOperations {
        remaining: None,
        completed: Some(0),
        failed: Some(0),
        warning: Some(0),
    };
    // A detail that cannot be sent is refused before anything is sent, and the frame answers
    // with Processing failure. Any other error is one of the association, which is over.
    let _ = operation.respond(&response.into(), None::<&[u8]>).await;
}

/// `failure`, with `text` as its Error Comment.
fn commented(failure: RetrieveFailure, text: &str) -> RetrieveFailure {
    match comment(text) {
        Some(comment) => failure.with_error_comment(comment),
        None => failure,
    }
}

/// `priority` as the C-STOREs can send it: one the standard does not define, which cannot be
/// sent, as MEDIUM.
const fn sendable(priority: Priority) -> Priority {
    match priority {
        Priority::Other(_) => Priority::Medium,
        priority => priority,
    }
}

/// `identity`, an implementation as an association announced it, as one to announce again;
/// `None` if it is malformed.
fn implementation(identity: &ImplementationIdentity) -> Option<Implementation> {
    let class_uid = identity.class_uid.uid()?;
    let version_name = std::str::from_utf8(identity.version_name.as_deref()?).ok()?;
    Implementation::new(class_uid.as_str(), version_name).ok()
}

#[cfg(test)]
mod tests {
    use dcmkit_core::{Tag, Vr};
    use dcmkit_dictionary::tags;
    use dcmkit_net::dimse::Priority;
    use dcmkit_object::{DataElement, Dataset};
    use dcmkit_query::Model;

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
