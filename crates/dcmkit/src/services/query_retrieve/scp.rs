//! The Query/Retrieve FIND SOP Classes as SCP: the service that answers C-FINDs, and the handler
//! an application gives it.

use std::future::Future;
use std::sync::Arc;

use crate::core::{Tag, Uid};
use crate::dictionary::{tags, uids};
use crate::encoding::{EncodeError, TransferSyntax};
use crate::net::dimse::StatusDetail;
use crate::net::dimse::{CFindRq, CFindRsp, Command, CommandField, ErrorComment, Status};
use crate::net::negotiation::{AeTitle, ImplementationIdentity};
use crate::net::server::Connection;
use crate::object::Dataset;
use crate::query::{Query, QueryError};
use tokio::sync::{mpsc, oneshot};

use super::identifier::{self, IdentifierError};
use super::{
    DEFAULT_MAX_IDENTIFIER_LEN, DOES_NOT_MATCH_SOP_CLASS, OUT_OF_RESOURCES, PATIENT_ROOT_FIND,
    PENDING, PENDING_OPTIONAL_KEYS_UNSUPPORTED, STUDY_ROOT_FIND, UNABLE_TO_PROCESS, find_model,
};
use crate::services::scp::{Operation, Service, SopClass};
use crate::services::standard_uid;

/// Why a [`FindHandler`] ends without Success: a Failure status of PS3.4 Table C.4-1, and what
/// explains it, Offending Element (0000,0901) and Error Comment (0000,0902) (PS3.7 Annex C).
///
/// Its status is one of the table's: Refused: Out of resources, A700H; Error: Data Set does not
/// match SOP Class, A900H; or Failed: Unable to process, a code of the application's own from
/// C000H to CFFFH (PS3.4 §C.4.1.1.4). The table relates an Offending Element to the last two
/// only.
///
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::net::dimse::ErrorComment;
/// use dcmkit::services::query_retrieve::FindFailure;
///
/// let failure = FindFailure::unable_to_process(0xC123)
///     .expect("a code of Cxxx")
///     .with_error_comment(ErrorComment::new("database offline")?);
/// assert_eq!(failure.status().code(), 0xC123);
/// assert!(FindFailure::unable_to_process(0xA700).is_none());
/// let refused = FindFailure::does_not_match_sop_class().with_offending_elements([tags::PATIENT_ID]);
/// assert_eq!(refused.status().code(), 0xA900);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindFailure {
    status: Status,
    detail: StatusDetail,
}

impl FindFailure {
    /// Refused: Out of resources, A700H.
    #[must_use]
    pub fn out_of_resources() -> Self {
        Self::new(OUT_OF_RESOURCES)
    }

    /// Error: Data Set does not match SOP Class, A900H: the query is none the SCP can answer for
    /// the SOP Class.
    #[must_use]
    pub fn does_not_match_sop_class() -> Self {
        Self::new(DOES_NOT_MATCH_SOP_CLASS)
    }

    /// Failed: Unable to process, with `code`, which must be from C000H to CFFFH (PS3.4
    /// §C.4.1.1.4): `None` for another.
    #[must_use]
    pub fn unable_to_process(code: u16) -> Option<Self> {
        matches!(code, 0xC000..=0xCFFF).then(|| Self::new(Status::from_code(code)))
    }

    fn new(status: Status) -> Self {
        Self {
            status,
            detail: StatusDetail::new(),
        }
    }

    /// This failure, with an Error Comment (0000,0902).
    #[must_use]
    pub fn with_error_comment(mut self, comment: ErrorComment) -> Self {
        self.detail = self.detail.with_error_comment(comment);
        self
    }

    /// This failure, with an Offending Element (0000,0901): the elements of the Identifier in
    /// which the error was detected. PS3.4 Table C.4-1 relates it to A900H and Cxxx only: with
    /// Refused: Out of resources, A700H, it is not sent.
    #[must_use]
    pub fn with_offending_elements(mut self, tags: impl IntoIterator<Item = Tag>) -> Self {
        self.detail = self.detail.with_offending_elements(tags);
        self
    }

    /// This failure, with `detail` in place of the one it had. A detail of
    /// [`Detail::Invalid`](crate::net::dimse::Detail) cannot be sent: the request is answered
    /// with Processing failure, 0110H, then.
    #[must_use]
    pub fn with_detail(mut self, detail: StatusDetail) -> Self {
        self.detail = detail;
        self
    }

    /// The status.
    #[must_use]
    pub const fn status(&self) -> Status {
        self.status
    }

    /// What explains the status.
    #[must_use]
    pub const fn detail(&self) -> &StatusDetail {
        &self.detail
    }
}

/// A C-FIND request as the SCP has read it: the query, and the facts of its association. What a
/// [`FindHandler`] is given.
#[derive(Debug)]
pub struct FindRequest {
    query: Query,
    connection: Connection,
    calling_ae_title: AeTitle,
    called_ae_title: AeTitle,
    peer_implementation: ImplementationIdentity,
    request: CFindRq,
    transfer_syntax: Uid,
}

impl FindRequest {
    /// The query of the Identifier, read with [`Query::from_identifier`] for the model of the
    /// request's SOP Class: its model, level, keys, Specific Character Set, and Query/Retrieve
    /// View or Timezone Offset From UTC if it has them, which are carried, not acted on.
    #[must_use]
    pub const fn query(&self) -> &Query {
        &self.query
    }

    /// The connection the association is on.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    /// The AE title of the peer, the C-FIND SCU: the Calling AE Title of the association.
    #[must_use]
    pub const fn calling_ae_title(&self) -> AeTitle {
        self.calling_ae_title
    }

    /// The AE title the peer called, this SCP's: the Called AE Title of the association.
    #[must_use]
    pub const fn called_ae_title(&self) -> AeTitle {
        self.called_ae_title
    }

    /// The peer's implementation, as its association request announced it (PS3.7 Annex
    /// D.3.3.2): untrusted, possibly malformed.
    #[must_use]
    pub const fn peer_implementation(&self) -> &ImplementationIdentity {
        &self.peer_implementation
    }

    /// The request: Message ID, Affected SOP Class UID, the abstract syntax of its presentation
    /// context, and Priority (PS3.7 §9.1.2.1).
    #[must_use]
    pub const fn request(&self) -> &CFindRq {
        &self.request
    }

    /// The transfer syntax of the presentation context, in which the Identifiers travel.
    #[must_use]
    pub const fn transfer_syntax(&self) -> Uid {
        self.transfer_syntax
    }
}

/// A match handed from the handler to the service, and where to say whether it went out.
struct Handoff {
    identifier: Vec<u8>,
    status: Status,
    sent: oneshot::Sender<bool>,
}

/// Where a [`FindHandler`] sends its matches: each becomes a Pending response, with the match as
/// its Identifier (PS3.4 §C.4.1.3.1).
///
/// [`send`](Self::send) returns once the response is out: a peer that reads slowly holds the
/// handler back, and no more than one match waits in memory.
pub struct Matches<'a> {
    sender: &'a mpsc::Sender<Handoff>,
    transfer_syntax: TransferSyntax,
    sent: usize,
}

impl std::fmt::Debug for Matches<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Matches")
            .field("transfer_syntax", &self.transfer_syntax)
            .field("sent", &self.sent)
            .finish_non_exhaustive()
    }
}

/// Why [`Matches::send`] did not send a match.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MatchError {
    /// The match cannot be encoded in the transfer syntax of the presentation context. Nothing
    /// was sent; the operation goes on.
    #[error("the match cannot be encoded: {0}")]
    Encode(#[source] EncodeError),

    /// The match has no elements: a Pending response needs an Identifier (PS3.7 §9.1.2.1.6).
    /// Nothing was sent; the operation goes on.
    #[error("the match has no elements")]
    Empty,

    /// The response could not be sent: the association has failed or ended. The handler should
    /// return; what it returns is not sent.
    #[error("the operation has ended")]
    Ended,
}

impl Matches<'_> {
    /// Sends `identifier`, a match, in a Pending response, FF00H: the optional keys of the query
    /// were supported as the required ones are. It returns once the response is out.
    ///
    /// The identifier holds the attributes the query asked for, with the values of the match
    /// (PS3.4 §C.4.1.1.3.2): [`Query::response`] makes one of a record. It is encoded in the
    /// transfer syntax of the presentation context as it is.
    ///
    /// # Errors
    ///
    /// [`MatchError`]: the identifier cannot be encoded, or is empty, and nothing was sent; or
    /// the association has ended.
    ///
    /// # Cancel safety
    ///
    /// Cancelled, the match may still be sent.
    pub async fn send(&mut self, identifier: &Dataset<'_>) -> Result<(), MatchError> {
        self.send_with(identifier, PENDING).await
    }

    /// [`send`](Self::send), in a Pending response with the warning FF01H: one or more of the
    /// optional keys of the query were not supported, for existence or for matching, for this
    /// identifier (PS3.4 Table C.4-1).
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn send_optional_keys_unsupported(
        &mut self,
        identifier: &Dataset<'_>,
    ) -> Result<(), MatchError> {
        self.send_with(identifier, PENDING_OPTIONAL_KEYS_UNSUPPORTED)
            .await
    }

    /// How many matches have been sent.
    #[must_use]
    pub const fn sent(&self) -> usize {
        self.sent
    }

    /// The transfer syntax of the presentation context, in which the matches are encoded.
    #[must_use]
    pub const fn transfer_syntax(&self) -> TransferSyntax {
        self.transfer_syntax
    }

    async fn send_with(
        &mut self,
        identifier: &Dataset<'_>,
        status: Status,
    ) -> Result<(), MatchError> {
        // Checked on the data set: a deflated empty one is not empty bytes.
        if identifier.is_empty() {
            return Err(MatchError::Empty);
        }
        let identifier =
            identifier::encode(identifier, self.transfer_syntax).map_err(MatchError::Encode)?;
        let (sent, out) = oneshot::channel();
        self.sender
            .send(Handoff {
                identifier,
                status,
                sent,
            })
            .await
            .map_err(|_| MatchError::Ended)?;
        if out.await.unwrap_or(false) {
            self.sent += 1;
            Ok(())
        } else {
            Err(MatchError::Ended)
        }
    }
}

/// What the C-FIND SCP does with a query: the application's part of the Query/Retrieve FIND SOP
/// Classes as SCP (PS3.4 §C.4.1.3.1).
///
/// An implementation writes `async fn find`, whose future must be [`Send`]: each association is
/// served in a task of its own, on any thread of the runtime. One handler serves every
/// association at once. [`Records`](super::Records) is the default: it matches data sets held in
/// memory.
///
/// It sends each match through `matches` as it finds it, and returns `Ok(())` once it has sent
/// them all: the final response is Success, 0000H, which says a response has been sent for each
/// match known to the SCP. An `Err` is sent as the final response, a Failure.
///
/// If the peer cancels the operation with a C-CANCEL-FIND request, or the server shuts down, the
/// handler is stopped: its future is dropped wherever it waits, and the final response is
/// Cancel, FE00H. A handler that keeps something open across an `.await` closes it on drop.
///
/// ```
/// use dcmkit::services::query_retrieve::{FindFailure, FindHandler, FindRequest, Matches};
///
/// /// Answers every query with the one record it has, if it matches.
/// struct One(dcmkit::object::Dataset<'static>);
///
/// impl FindHandler for One {
///     async fn find(&self, request: &FindRequest, matches: &mut Matches<'_>) -> Result<(), FindFailure> {
///         let query = request.query();
///         if query.matches(&self.0) {
///             // The operation has ended if this fails: what is returned then is not sent.
///             let _ = matches.send(&query.response(&self.0)).await;
///         }
///         Ok(())
///     }
/// }
/// ```
pub trait FindHandler: Send + Sync + 'static {
    /// Finds the matches of `request`'s query, a C-FIND request for one of the SOP Classes of
    /// the [`Find`] service, on a presentation context for it, and sends each through
    /// `matches`.
    fn find(
        &self,
        request: &FindRequest,
        matches: &mut Matches<'_>,
    ) -> impl Future<Output = Result<(), FindFailure>> + Send;
}

impl<H: FindHandler> FindHandler for Arc<H> {
    fn find(
        &self,
        request: &FindRequest,
        matches: &mut Matches<'_>,
    ) -> impl Future<Output = Result<(), FindFailure>> + Send {
        H::find(self, request, matches)
    }
}

/// The Query/Retrieve FIND SOP Classes as SCP: the [`Service`] of an [`Scp`](crate::services::scp::Scp)
/// that answers C-FINDs of the Patient Root and Study Root Query/Retrieve Information Models
/// (PS3.4 §C.6.1.3, §C.6.2.3), and gives each query to its [`FindHandler`].
///
/// It serves both SOP Classes in Explicit VR Little Endian, then Implicit VR Little Endian, by
/// default; [`with_transfer_syntaxes`](Self::with_transfer_syntaxes) changes that. Only the
/// baseline behavior is performed (PS3.4 §C.4.1.3.1): no extended negotiation is answered
/// (PS3.4 §C.5.1.1), so an SCU cannot take relational queries, or the other extended
/// behaviors, to be agreed.
///
/// For each request:
///
/// | The Identifier | The responses |
/// |----------------|---------------|
/// | longer than [`with_max_identifier_len`](Self::with_max_identifier_len) allows | Failed: Unable to process, C000H, with an Error Comment; the rest of it skipped |
/// | does not decode in the transfer syntax of the context | C000H, with an Error Comment |
/// | decodes, but is no query of the model ([`QueryError`]) | Error: Data Set does not match SOP Class, A900H, with an Error Comment, and an Offending Element where the error names an element |
/// | a query | a Pending response for each match the handler sends; then Success, the handler's [`FindFailure`], or Cancel, FE00H, once a C-CANCEL-FIND request or the server's shutdown has stopped it |
///
/// The association goes on after each of them. The requests the frame refuses before, such as
/// one with a faulty field, never reach the service: see the [frame](crate::services::scp).
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::dictionary::uids;
/// use dcmkit::parser::Implementation;
/// use dcmkit::services::query_retrieve::{Find, Records};
/// use dcmkit::services::scp::Scp;
///
/// let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
/// let find = Find::new(Records::new([]))
///     .with_transfer_syntaxes([explicit])
///     .with_max_identifier_len(64 * 1024);
/// # let identity = Implementation::LIBRARY;
/// let scp = Scp::new(identity).with_service(find);
/// assert_eq!(scp.sop_classes().count(), 3, "Verification, and the two FIND SOP Classes");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Find<H> {
    handler: H,
    transfer_syntaxes: Vec<Uid>,
    max_identifier_len: usize,
}

impl<H: FindHandler> Find<H> {
    /// The service, giving each query to `handler`, for both FIND SOP Classes in Explicit VR
    /// Little Endian, then Implicit VR Little Endian, with Identifiers of at most
    /// [`DEFAULT_MAX_IDENTIFIER_LEN`] bytes.
    #[must_use]
    pub fn new(handler: H) -> Self {
        Self {
            handler,
            transfer_syntaxes: vec![
                standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN),
            ],
            max_identifier_len: DEFAULT_MAX_IDENTIFIER_LEN,
        }
    }
}

impl<H> Find<H> {
    /// This service, serving its SOP Classes in `transfer_syntaxes`, the preferred one first, in
    /// place of those it served. A transfer syntax this library cannot read and write
    /// ([`TransferSyntax::from_uid`] does not know it) is left out: a context that proposes only
    /// such ones is not accepted, and the SCU can fall back on another it proposed.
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

    /// The handler of the queries.
    #[must_use]
    pub const fn handler(&self) -> &H {
        &self.handler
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
}

/// How the handler's part of an operation ended.
enum End {
    /// It returned.
    Returned(Result<(), FindFailure>),
    /// A C-CANCEL-FIND request, or the server's shutdown, stopped it; or the association ended.
    Stopped,
}

/// What the service waits for while the handler runs.
enum Event {
    Match(Handoff),
    End(End),
}

impl<H: FindHandler> Service for Find<H> {
    fn sop_classes(&self) -> Vec<SopClass> {
        [PATIENT_ROOT_FIND, STUDY_ROOT_FIND]
            .into_iter()
            .map(|sop_class| SopClass::new(sop_class, self.transfer_syntaxes.iter().copied()))
            .collect()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_FIND_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CFindRq(request) = operation.command().clone() else {
            return; // not possible: the frame gives C-FIND requests only
        };
        let context = *operation.context();
        let Some(model) = find_model(context.abstract_syntax) else {
            return; // not possible: the frame gives requests of our SOP Classes only
        };
        // Resolved first: a syntax the library cannot read is refused before the Identifier is
        // read. `with_transfer_syntaxes` serves none such, but a `ContextSelector` of the
        // application may accept one the peer proposes.
        let Some(transfer_syntax) = TransferSyntax::from_uid(context.transfer_syntax.as_str())
        else {
            let failure = unable_to_process("the transfer syntax is not supported");
            respond_final(operation, &request, failure.status, failure.detail).await;
            return;
        };
        let query = match read_query(
            operation,
            model,
            context.transfer_syntax,
            self.max_identifier_len,
        )
        .await
        {
            Ok(query) => query,
            Err(Some(failure)) => {
                respond_final(operation, &request, failure.status, failure.detail).await;
                return;
            }
            Err(None) => return, // the association has ended
        };
        let proposal = operation.proposal();
        let find_request = FindRequest {
            query,
            connection: *operation.connection(),
            calling_ae_title: proposal.calling_ae_title,
            called_ae_title: proposal.called_ae_title,
            peer_implementation: proposal.user_information.implementation.clone(),
            request: request.clone(),
            transfer_syntax: context.transfer_syntax,
        };
        let shutdown = operation.shutdown().clone();
        // One match at a time: the handler waits until each is out.
        let (sender, mut receiver) = mpsc::channel(1);
        let mut matches = Matches {
            sender: &sender,
            transfer_syntax,
            sent: 0,
        };
        let end = {
            let handling = self.handler.find(&find_request, &mut matches);
            let mut handling = std::pin::pin!(handling);
            loop {
                // A C-CANCEL comes first: the handler is stopped even if it has more to send.
                let event = tokio::select! {
                    biased;
                    () = operation.cancelled() => Event::End(End::Stopped),
                    () = shutdown.requested() => Event::End(End::Stopped),
                    Some(handoff) = receiver.recv() => Event::Match(handoff),
                    result = &mut handling => Event::End(End::Returned(result)),
                };
                match event {
                    Event::Match(handoff) => {
                        let response = CFindRsp::answering(&request, handoff.status);
                        let sent = operation
                            .respond(&response.into(), Some(handoff.identifier.as_slice()))
                            .await
                            .is_ok();
                        let _ = handoff.sent.send(sent);
                        if !sent {
                            return; // the association has failed
                        }
                    }
                    Event::End(end) => break end,
                }
            }
        };
        let (status, detail) = match end {
            End::Returned(Ok(())) => (Status::SUCCESS, StatusDetail::new()),
            End::Returned(Err(failure)) => (failure.status, failure.detail),
            // Matching terminated due to Cancel request (PS3.4 §C.4.1.3.1); a shutdown ends it
            // the same way.
            End::Stopped if operation.is_cancelled() || shutdown.is_requested() => {
                (Status::CANCEL, StatusDetail::new())
            }
            End::Stopped => return, // the association has ended
        };
        respond_final(operation, &request, status, detail).await;
    }
}

/// Sends the final response to `request`, with `status`, Success, Cancel or one of
/// [`FindFailure`]'s, and `detail`.
async fn respond_final(
    operation: &mut Operation<'_>,
    request: &CFindRq,
    status: Status,
    detail: StatusDetail,
) {
    let mut response = CFindRsp::answering(request, status);
    response.detail = detail;
    if status == OUT_OF_RESOURCES {
        // PS3.4 Table C.4-1 relates only an Error Comment to A700H.
        response.detail.offending_elements = None;
    }
    // A detail that cannot be sent is refused before anything is sent, and the frame answers
    // with Processing failure. Any other error is one of the association, which is over.
    let _ = operation.respond(&response.into(), None::<&[u8]>).await;
}

/// Reads the Identifier of the request of `operation` as a query of `model`: `Err(Some)` with
/// the failure to answer it with, `Err(None)` if the association has ended.
async fn read_query(
    operation: &mut Operation<'_>,
    model: crate::query::Model,
    transfer_syntax: Uid,
    max: usize,
) -> Result<Query, Option<FindFailure>> {
    read_query_with(operation, model, transfer_syntax, max, |dataset| dataset).await
}

/// [`read_query`], with the decoded Identifier passed through `prepare` before it is read as a
/// query: for a C-MOVE, which ignores the keys that are not Unique Keys.
pub(super) async fn read_query_with(
    operation: &mut Operation<'_>,
    model: crate::query::Model,
    transfer_syntax: Uid,
    max: usize,
    prepare: impl FnOnce(Dataset<'static>) -> Dataset<'static>,
) -> Result<Query, Option<FindFailure>> {
    let Some(mut data) = operation.data() else {
        // Not possible: a C-FIND request without an Identifier is faulty, and the frame refuses
        // it (PS3.7 §9.1.2.1.6).
        return Err(Some(unable_to_process("the request has no Identifier")));
    };
    let bytes = identifier::read_bounded(&mut data, max).await;
    let dataset = match bytes.and_then(|bytes| identifier::decode(&bytes, transfer_syntax, max)) {
        Ok(dataset) => dataset,
        Err(IdentifierError::Read(_)) => return Err(None),
        // The text of a decoding error is not sent: its offsets are those of the Part-10 file the
        // Identifier is read in, not the peer's.
        Err(IdentifierError::Decode(_)) => {
            return Err(Some(unable_to_process(
                "the Identifier does not decode in the transfer syntax",
            )));
        }
        Err(error) => return Err(Some(unable_to_process(&error.to_string()))),
    };
    let dataset = prepare(dataset);
    Query::from_identifier(model, &dataset).map_err(|error| {
        let mut failure = commented(FindFailure::does_not_match_sop_class(), &error.to_string());
        if let Some(tag) = offending(&error) {
            failure = failure.with_offending_elements([tag]);
        }
        Some(failure)
    })
}

/// Failed: Unable to process, C000H, with `text` as its Error Comment.
fn unable_to_process(text: &str) -> FindFailure {
    commented(FindFailure::new(UNABLE_TO_PROCESS), text)
}

/// The element of the Identifier a [`QueryError`] is about, if it names one.
fn offending(error: &QueryError) -> Option<Tag> {
    match error {
        QueryError::MissingLevel
        | QueryError::UnknownLevel { .. }
        | QueryError::LevelNotInModel { .. } => Some(tags::QUERY_RETRIEVE_LEVEL),
        QueryError::UnsupportedCharacterSet => Some(tags::SPECIFIC_CHARACTER_SET),
        QueryError::MissingUniqueKey { tag, .. }
        | QueryError::UniqueKeyNotSingle { tag, .. }
        | QueryError::KeyAboveLevel { tag, .. }
        | QueryError::KeyBelowLevel { tag, .. }
        | QueryError::MatchingNotAllowed { tag, .. }
        | QueryError::InvalidValue { tag, .. }
        | QueryError::NotAKey { tag }
        | QueryError::Unencodable { tag } => Some(*tag),
        _ => None,
    }
}

/// `text` as an Error Comment (0000,0902), an LO of at most 64 characters of the default
/// repertoire without a backslash (PS3.7 Annex C): each other character becomes `?`, and what is
/// past the 64th is cut off.
pub(super) fn comment(text: &str) -> Option<ErrorComment> {
    let printable: String = text
        .chars()
        .map(|c| {
            if c == ' ' || (c.is_ascii_graphic() && c != '\\') {
                c
            } else {
                '?'
            }
        })
        .take(ErrorComment::MAX_LEN)
        .collect();
    // Only printable ASCII, at most 64 characters: always a comment.
    ErrorComment::new(&printable).ok()
}

/// `failure`, with `text` as its Error Comment.
fn commented(failure: FindFailure, text: &str) -> FindFailure {
    match comment(text) {
        Some(comment) => failure.with_error_comment(comment),
        None => failure,
    }
}

#[cfg(test)]
mod tests {
    use crate::dictionary::tags;
    use crate::net::dimse::ErrorComment;
    use crate::query::{Level, Model, QueryError};
    use proptest::prelude::*;

    use crate::encoding::TransferSyntax;
    use crate::object::Dataset;
    use tokio::sync::mpsc;

    use super::{Find, FindFailure, MatchError, Matches, comment, offending};
    use crate::services::query_retrieve::Records;
    use crate::services::scp::Service;

    proptest! {
        // Whatever the text, the comment is one an Error Comment can be: at most 64 characters,
        // each of the default repertoire, no backslash; an ASCII text short enough is kept.
        #[test]
        fn any_text_makes_a_comment(text in "\\PC{0,100}") {
            let made = comment(&text).expect("a comment");
            prop_assert!(made.as_str().chars().count() <= ErrorComment::MAX_LEN);
            prop_assert!(ErrorComment::new(made.as_str()).is_ok());
            if text.len() <= ErrorComment::MAX_LEN
                && text.bytes().all(|b| (0x20..=0x7E).contains(&b) && b != b'\\')
            {
                prop_assert_eq!(made.as_str(), text.trim_matches(' '));
            }
        }
    }

    #[test]
    fn a_comment_is_cut_on_a_character_boundary() {
        let text = "é".repeat(100);
        assert_eq!(comment(&text).expect("a comment").as_str(), "?".repeat(64));
        assert_eq!(comment("C:\\path").expect("a comment").as_str(), "C:?path");
    }

    #[test]
    fn the_offending_element_is_the_one_the_error_names() {
        assert_eq!(
            offending(&QueryError::MissingLevel),
            Some(tags::QUERY_RETRIEVE_LEVEL)
        );
        let below = QueryError::KeyBelowLevel {
            tag: tags::SERIES_INSTANCE_UID,
            key_level: Level::Series,
            level: Level::Study,
        };
        assert_eq!(offending(&below), Some(tags::SERIES_INSTANCE_UID));
        let not_in_model = QueryError::LevelNotInModel {
            model: Model::StudyRoot,
            level: Level::Patient,
        };
        assert_eq!(offending(&not_in_model), Some(tags::QUERY_RETRIEVE_LEVEL));
    }

    #[tokio::test]
    async fn an_empty_match_is_refused_in_every_transfer_syntax() {
        let (sender, mut receiver) = mpsc::channel(1);
        for transfer_syntax in [
            TransferSyntax::ExplicitVrLittleEndian,
            TransferSyntax::DeflatedExplicitVrLittleEndian,
        ] {
            let mut matches = Matches {
                sender: &sender,
                transfer_syntax,
                sent: 0,
            };
            let refused = matches.send(&Dataset::new()).await;
            assert!(
                matches!(refused, Err(MatchError::Empty)),
                "{transfer_syntax:?}"
            );
            assert_eq!(matches.sent(), 0);
        }
        assert!(receiver.try_recv().is_err(), "nothing handed on");
    }

    #[test]
    fn a_transfer_syntax_the_library_cannot_read_is_not_served() {
        let private = crate::core::Uid::new("1.2.826.0.1.3680043.9.9999.542.99").expect("a UID");
        let explicit =
            crate::core::Uid::new(TransferSyntax::ExplicitVrLittleEndian.uid()).expect("a UID");
        let find = Find::new(Records::default()).with_transfer_syntaxes([private, explicit]);
        assert_eq!(find.transfer_syntaxes(), [explicit]);
        for sop_class in find.sop_classes() {
            assert_eq!(sop_class.transfer_syntaxes, [explicit]);
        }
    }

    #[test]
    fn unable_to_process_takes_codes_of_cxxx_only() {
        for code in [0xC000, 0xC001, 0xCFFF] {
            let failure = FindFailure::unable_to_process(code).expect("in range");
            assert_eq!(failure.status().code(), code);
        }
        for code in [0x0000, 0xA700, 0xBFFF, 0xD000, 0xFE00, 0xFF00] {
            assert!(FindFailure::unable_to_process(code).is_none());
        }
        assert_eq!(FindFailure::out_of_resources().status().code(), 0xA700);
        assert_eq!(
            FindFailure::does_not_match_sop_class().status().code(),
            0xA900
        );
    }
}
