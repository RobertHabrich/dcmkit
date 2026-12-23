//! What the retrieve SOP Classes as SCP share, C-MOVE and C-GET: the request a handler is given,
//! the handler that names the instances to send, its failures, the destinations of a C-MOVE, and
//! the tally of the C-STORE sub-operations.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use crate::core::{Tag, Uid, Vr};
use crate::dictionary::tags;
use crate::encoding::TransferSyntax;
use crate::net::dimse::{
    CGetRq, CMoveRq, ErrorComment, Priority, Status, StatusClass, StatusDetail, SubOperations,
};
use crate::net::negotiation::{AeTitle, ImplementationIdentity, Name};
use crate::net::server::Connection;
use crate::object::{DataElement, Dataset, trim_padding};
use crate::query::Query;

use super::{
    DOES_NOT_MATCH_SOP_CLASS, OUT_OF_RESOURCES_SUB_OPERATIONS,
    OUT_OF_RESOURCES_UNABLE_TO_CALCULATE, SUB_OPERATIONS_WARNING, UNABLE_TO_PROCESS,
};
use crate::services::storage::{Instance, NotSent, Outcome};

/// The request of a retrieve operation, as it came: what [`RetrieveRequest::request`] gives, a
/// C-MOVE or a C-GET request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RetrieveCommand {
    /// A C-MOVE-RQ (PS3.7 §9.3.4.1): the instances go to its Move Destination, over an
    /// association of their own.
    Move(CMoveRq),
    /// A C-GET-RQ (PS3.7 §9.3.3.1): the instances come back on the same association, by C-STORE
    /// sub-operations the SCP invokes on it (PS3.4 §C.4.3.3.1).
    Get(CGetRq),
}

impl RetrieveCommand {
    /// The Message ID of the request.
    #[must_use]
    pub const fn message_id(&self) -> u16 {
        match self {
            Self::Move(request) => request.message_id,
            Self::Get(request) => request.message_id,
        }
    }

    /// The Affected SOP Class UID of the request: the retrieve SOP Class of its presentation
    /// context.
    #[must_use]
    pub const fn sop_class(&self) -> &Name {
        match self {
            Self::Move(request) => &request.sop_class,
            Self::Get(request) => &request.sop_class,
        }
    }

    /// The Priority of the request, which the C-STORE sub-operations have too (PS3.4
    /// §C.4.2.1.2, §C.4.3.1.2).
    #[must_use]
    pub const fn priority(&self) -> Priority {
        match self {
            Self::Move(request) => request.priority,
            Self::Get(request) => request.priority,
        }
    }

    /// The Move Destination (0000,0600) of a C-MOVE request: the AE title the instances go to.
    /// `None` for a request that has none, a C-GET's.
    #[must_use]
    pub const fn move_destination(&self) -> Option<AeTitle> {
        match self {
            Self::Move(request) => Some(request.move_destination),
            Self::Get(_) => None,
        }
    }
}

/// A retrieve request as the SCP has read it: the query that selects the instances, and the
/// facts of its association. What a [`RetrieveHandler`] and the [`Destinations`] are given.
#[derive(Debug)]
pub struct RetrieveRequest {
    pub(super) query: Query,
    pub(super) connection: Connection,
    pub(super) calling_ae_title: AeTitle,
    pub(super) called_ae_title: AeTitle,
    pub(super) peer_implementation: ImplementationIdentity,
    pub(super) request: RetrieveCommand,
    pub(super) transfer_syntax: Uid,
}

impl RetrieveRequest {
    /// The query of the Identifier, read with [`Query::from_identifier`] for the model of the
    /// request's SOP Class, with only its Unique Keys: those of the query's level and of the
    /// levels above it (PS3.4 §C.2.2.1.1). An Identifier of a retrieve request has these and no
    /// other key (PS3.4 §C.4.2.1.4.1); any other the peer sends, of any level, is dropped before
    /// the Identifier is read as a query, and never reaches the handler. Its Specific Character
    /// Set, and Query/Retrieve View or Timezone Offset From UTC if it has them, are kept, and
    /// carried, not acted on.
    #[must_use]
    pub const fn query(&self) -> &Query {
        &self.query
    }

    /// The connection the association is on.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    /// The AE title of the peer, the SCU of the retrieve: the Calling AE Title of the
    /// association. The Move Originator of the C-STORE sub-operations of a C-MOVE, and the Storage
    /// SCP of those of a C-GET.
    #[must_use]
    pub const fn calling_ae_title(&self) -> AeTitle {
        self.calling_ae_title
    }

    /// The AE title the peer called, this SCP's: the Called AE Title of the association. The
    /// Calling AE Title of the Storage associations of a C-MOVE.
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

    /// The request, a C-MOVE or a C-GET: its Message ID, Affected SOP Class UID, Priority, and
    /// the Move Destination of a C-MOVE.
    #[must_use]
    pub const fn request(&self) -> &RetrieveCommand {
        &self.request
    }

    /// The transfer syntax of the presentation context of the request, in which the Identifiers
    /// travel.
    #[must_use]
    pub const fn transfer_syntax(&self) -> Uid {
        self.transfer_syntax
    }
}

/// Why a [`RetrieveHandler`] names no instances: a Failure status of PS3.4 Table C.4-2 (C-MOVE)
/// or Table C.4-3 (C-GET), and what explains it, Offending Element (0000,0901) and Error Comment
/// (0000,0902) (PS3.7 Annex C).
///
/// Its status is one of the table's: Refused: Out of resources - Unable to calculate number of
/// matches, A701H; Error: Data Set does not match SOP Class, A900H; or Failed: Unable to
/// process, a code of the application's own from C000H to CFFFH (PS3.4 §C.4.2.1.5,
/// §C.4.3.1.4). The tables relate an Offending Element to the last two only.
///
/// ```
/// use dcmkit::net::dimse::ErrorComment;
/// use dcmkit::services::query_retrieve::RetrieveFailure;
///
/// let failure = RetrieveFailure::unable_to_process(0xC123)
///     .expect("a code of Cxxx")
///     .with_error_comment(ErrorComment::new("archive offline")?);
/// assert_eq!(failure.status().code(), 0xC123);
/// assert!(RetrieveFailure::unable_to_process(0xA701).is_none());
/// assert_eq!(RetrieveFailure::out_of_resources().status().code(), 0xA701);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrieveFailure {
    pub(super) status: Status,
    pub(super) detail: StatusDetail,
}

impl RetrieveFailure {
    /// Refused: Out of resources - Unable to calculate number of matches, A701H.
    #[must_use]
    pub fn out_of_resources() -> Self {
        Self::new(OUT_OF_RESOURCES_UNABLE_TO_CALCULATE)
    }

    /// Error: Data Set does not match SOP Class, A900H: the query is none the SCP can answer for
    /// the SOP Class.
    #[must_use]
    pub fn does_not_match_sop_class() -> Self {
        Self::new(DOES_NOT_MATCH_SOP_CLASS)
    }

    /// Failed: Unable to process, with `code`, which must be from C000H to CFFFH (PS3.4
    /// §C.4.2.1.5): `None` for another.
    #[must_use]
    pub fn unable_to_process(code: u16) -> Option<Self> {
        matches!(code, 0xC000..=0xCFFF).then(|| Self::new(Status::from_code(code)))
    }

    pub(super) fn new(status: Status) -> Self {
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
    /// which the error was detected. PS3.4 Table C.4-2 relates it to A900H and Cxxx only: with
    /// A701H, it is not sent.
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

/// What a retrieve SCP sends: the application's part of the Query/Retrieve MOVE and GET SOP
/// Classes as SCP (PS3.4 §C.4.2.3.1, §C.4.3.3.1).
///
/// An implementation writes `async fn instances`, whose future must be [`Send`]: each
/// association is served in a task of its own, on any thread of the runtime. One handler serves
/// every association at once. [`Records`](super::Records) is the default: it sends the records
/// held in memory that match.
///
/// `instances` names every instance the request selects, all at once, before any is sent: each
/// Pending response tells the peer how many sub-operations remain (PS3.4 §C.4.2.1.6,
/// §C.4.3.1.5). An
/// [`Instance::from_file`] reads nothing until it is sent, so a long list costs little. None is
/// Success, with no sub-operations. An `Err` is sent as the final response, a Failure.
///
/// If the peer cancels the operation with a C-CANCEL request, or the server shuts down, while
/// `instances` runs, its future is dropped wherever it waits, and the final response is Cancel,
/// FE00H, with no sub-operations.
///
/// After each sub-operation, [`sub_operation`](Self::sub_operation) is told what became of it:
/// an audit trail or a log can be kept there. By default it does nothing.
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::dictionary::uids;
/// use dcmkit::services::query_retrieve::{RetrieveFailure, RetrieveHandler, RetrieveRequest};
/// use dcmkit::services::storage::Instance;
///
/// /// Sends the one file it has, whatever the query.
/// struct One;
///
/// impl RetrieveHandler for One {
///     async fn instances(&self, _: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
///         let ct = Uid::new(uids::CT_IMAGE_STORAGE).expect("a UID");
///         let sop_instance = Uid::new("1.2.826.0.1.3680043.9.9999.1").expect("a UID");
///         let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN).expect("a UID");
///         Ok(vec![Instance::from_file("ct1.dcm", ct, sop_instance, explicit)])
///     }
/// }
/// ```
pub trait RetrieveHandler: Send + Sync + 'static {
    /// The instances `request`'s query selects, a retrieve request for one of the SOP Classes of
    /// the service, on a presentation context for it.
    fn instances(
        &self,
        request: &RetrieveRequest,
    ) -> impl Future<Output = Result<Vec<Instance>, RetrieveFailure>> + Send;

    /// Called after each C-STORE sub-operation of `request`, with what became of it: the
    /// Storage SCP's response, or why there is none. Called for the sub-operations of a C-MOVE
    /// and of a C-GET alike; not called for the instances a C-CANCEL left unsent. Does nothing by
    /// default.
    fn sub_operation(
        &self,
        request: &RetrieveRequest,
        outcome: &Outcome,
    ) -> impl Future<Output = ()> + Send {
        let _ = (request, outcome);
        std::future::ready(())
    }
}

impl<H: RetrieveHandler> RetrieveHandler for Arc<H> {
    fn instances(
        &self,
        request: &RetrieveRequest,
    ) -> impl Future<Output = Result<Vec<Instance>, RetrieveFailure>> + Send {
        H::instances(self, request)
    }

    fn sub_operation(
        &self,
        request: &RetrieveRequest,
        outcome: &Outcome,
    ) -> impl Future<Output = ()> + Send {
        H::sub_operation(self, request, outcome)
    }
}

/// Where the instances of a C-MOVE go: the address of the Storage SCP, and the AE title to call
/// it by. What [`Destinations::resolve`] gives for a Move Destination.
///
/// ```
/// use dcmkit::services::query_retrieve::Destination;
///
/// let destination = Destination::new("archive.example:104", "ARCHIVE".parse()?);
/// assert_eq!(destination.address(), "archive.example:104");
/// assert_eq!(destination.called_ae_title().as_str(), "ARCHIVE");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    address: String,
    called_ae_title: AeTitle,
}

impl Destination {
    /// The Storage SCP at `address`, `host:port` (a host name or an IP address, and a port), with
    /// the AE title `called_ae_title`, the Called AE Title of the associations to it.
    #[must_use]
    pub fn new(address: impl Into<String>, called_ae_title: AeTitle) -> Self {
        Self {
            address: address.into(),
            called_ae_title,
        }
    }

    /// The address, `host:port`.
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The AE title the associations call.
    #[must_use]
    pub const fn called_ae_title(&self) -> AeTitle {
        self.called_ae_title
    }
}

/// How a C-MOVE SCP finds its Move Destinations: the application's part in resolving the AE
/// title of a C-MOVE request's Move Destination (0000,0600) to the Storage SCP it names.
///
/// An implementation writes `async fn resolve`, whose future must be [`Send`]. `None` refuses
/// the request with Refused: Move Destination unknown, A801H (PS3.4 Table C.4-2): an SCP should
/// not send instances where it was not told it may. [`AeRegistry`] is the default: a fixed map.
pub trait Destinations: Send + Sync + 'static {
    /// The Storage SCP `destination` names, for `request`, whose calling AE title and query a
    /// policy may weigh; `None` if there is none it may send to.
    fn resolve(
        &self,
        destination: AeTitle,
        request: &RetrieveRequest,
    ) -> impl Future<Output = Option<Destination>> + Send;
}

impl<D: Destinations> Destinations for Arc<D> {
    fn resolve(
        &self,
        destination: AeTitle,
        request: &RetrieveRequest,
    ) -> impl Future<Output = Option<Destination>> + Send {
        D::resolve(self, destination, request)
    }
}

/// The default [`Destinations`]: a map from AE titles to the Storage SCPs they name. A Move
/// Destination that is not in it is unknown.
///
/// ```
/// use dcmkit::services::query_retrieve::{AeRegistry, Destination};
///
/// let registry = AeRegistry::new()
///     .with("WORKSTATION".parse()?, "10.0.0.7:11112")
///     .with_destination(
///         "ARCHIVE".parse()?,
///         Destination::new("archive.example:104", "STORE_SCP".parse()?),
///     );
/// let workstation = registry.get("WORKSTATION".parse()?).expect("registered");
/// assert_eq!(workstation.called_ae_title().as_str(), "WORKSTATION");
/// assert!(registry.get("ELSEWHERE".parse()?).is_none());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct AeRegistry {
    destinations: HashMap<AeTitle, Destination>,
}

impl AeRegistry {
    /// An empty registry: every Move Destination is unknown.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// This registry, with `ae_title` naming the Storage SCP at `address`, `host:port`, called
    /// by `ae_title` itself. It replaces what `ae_title` named.
    #[must_use]
    pub fn with(self, ae_title: AeTitle, address: impl Into<String>) -> Self {
        self.with_destination(ae_title, Destination::new(address, ae_title))
    }

    /// This registry, with `ae_title` naming `destination`, which may be called by another AE
    /// title. It replaces what `ae_title` named.
    #[must_use]
    pub fn with_destination(mut self, ae_title: AeTitle, destination: Destination) -> Self {
        self.destinations.insert(ae_title, destination);
        self
    }

    /// The destination `ae_title` names, if it is registered.
    #[must_use]
    pub fn get(&self, ae_title: AeTitle) -> Option<&Destination> {
        self.destinations.get(&ae_title)
    }

    /// How many AE titles are registered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.destinations.len()
    }

    /// Whether none is.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.destinations.is_empty()
    }
}

impl Destinations for AeRegistry {
    async fn resolve(&self, destination: AeTitle, _: &RetrieveRequest) -> Option<Destination> {
        self.get(destination).cloned()
    }
}

/// The C-STORE sub-operations of a retrieve, counted as PS3.4 §C.4.2.1.6 to §C.4.2.1.9 and
/// §C.4.2.3.1 count them for a C-MOVE, and §C.4.3.1.5 to §C.4.3.1.8 and §C.4.3.3.1 for a C-GET.
#[derive(Debug)]
pub(super) struct Tally {
    /// How many there are to perform.
    total: usize,
    /// Those with a Success status.
    completed: usize,
    /// Those with a Warning status.
    warning: usize,
    /// The SOP Instances of the failed ones: a Failure status, or none.
    failed: Vec<Name>,
    /// Whether an association with the destination was established: for a C-MOVE, learnt from
    /// the outcomes; for a C-GET, whether the association has a context the SCP can store on.
    established: bool,
    /// Whether [`established`](Self::established) is learnt from the outcomes, a C-MOVE's.
    learns_established: bool,
}

impl Tally {
    /// The tally of `total` sub-operations of a C-MOVE, none performed, whether an association
    /// with the destination is established learnt from their outcomes.
    pub(super) const fn new(total: usize) -> Self {
        Self {
            total,
            completed: 0,
            warning: 0,
            failed: Vec::new(),
            established: false,
            learns_established: true,
        }
    }

    /// The tally of `total` sub-operations of a C-GET, none performed, on an association that has
    /// a presentation context on which the SCP can be the SCU of a Storage SOP Class if
    /// `can_store`: else none can be performed, and all failing is Refused: Out of resources -
    /// Unable to perform sub-operations, A702H (PS3.4 Table C.4-3), as for a C-MOVE whose
    /// destination cannot be reached.
    pub(super) const fn on_the_association(total: usize, can_store: bool) -> Self {
        Self {
            total,
            completed: 0,
            warning: 0,
            failed: Vec::new(),
            established: can_store,
            learns_established: false,
        }
    }

    /// Counts `outcome`: a Success response as completed, a Warning one as a warning, and
    /// anything else as failed (PS3.4 §C.4.2.3.1): a Failure response, or none, for no
    /// presentation context was accepted for the instance, the destination could not be reached,
    /// the association was lost, or the instance could not be read (PS3.4 §C.4.3.3.1 alike).
    pub(super) fn record(&mut self, outcome: &Outcome) {
        match &outcome.result {
            Ok(response) => {
                self.established |= self.learns_established;
                match response.status.class() {
                    StatusClass::Success => self.completed += 1,
                    StatusClass::Warning => self.warning += 1,
                    _ => self.failed.push(outcome.instance.sop_instance().clone()),
                }
            }
            Err(why) => {
                if self.learns_established && !matches!(why, NotSent::Associate(_)) {
                    self.established = true;
                }
                self.failed.push(outcome.instance.sop_instance().clone());
            }
        }
    }

    /// How many have been performed.
    fn done(&self) -> usize {
        self.completed + self.warning + self.failed.len()
    }

    /// The numbers of a Pending response: all four.
    pub(super) fn pending(&self) -> SubOperations {
        let mut numbers = self.performed();
        numbers.remaining = Some(count(self.total.saturating_sub(self.done())));
        numbers
    }

    /// The numbers of the final response after a C-CANCEL: those of the sub-operations performed,
    /// and those not initiated as the remaining ones (PS3.4 §C.4.2.3.1, §C.4.3.3.1).
    pub(super) fn cancelled(&self) -> SubOperations {
        self.pending()
    }

    /// The numbers of the sub-operations performed, Completed, Failed and Warning: those of a
    /// final response but Cancel, which has no Remaining (PS3.4 §C.4.2.1.6 to §C.4.2.1.9).
    pub(super) fn performed(&self) -> SubOperations {
        SubOperations {
            remaining: None,
            completed: Some(count(self.completed)),
            failed: Some(count(self.failed.len())),
            warning: Some(count(self.warning)),
        }
    }

    /// The status of the final response once every sub-operation has been performed (PS3.4
    /// §C.4.2.3.1, §C.4.3.3.1): Success if all succeeded, or there were none; Failure if all
    /// failed, Refused: Out of resources - Unable to perform sub-operations, A702H, if no
    /// association with the destination could be established (a C-GET: the association has no
    /// context to store on), Failed: Sub-operations Complete - All yielding Failure, C000H, if one
    /// could; Warning, B000H, otherwise (PS3.4 Table C.4-2, Table C.4-3).
    pub(super) fn status(&self) -> Status {
        if self.failed.is_empty() && self.warning == 0 {
            Status::SUCCESS
        } else if self.completed == 0 && self.warning == 0 {
            if self.established {
                UNABLE_TO_PROCESS
            } else {
                OUT_OF_RESOURCES_SUB_OPERATIONS
            }
        } else {
            SUB_OPERATIONS_WARNING
        }
    }

    /// The SOP Instances of the failed sub-operations.
    pub(super) fn failed(&self) -> &[Name] {
        &self.failed
    }
}

/// `n` as the number of a C-MOVE or C-GET response, an US: 65535 at most.
fn count(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

/// The longest value of a VR with a 16-bit Value Length Field, such as UI, in an Explicit VR
/// transfer syntax: 65534 bytes, FFFEH (PS3.5 §6.2.2).
const MAX_SHORT_VALUE_LEN: usize = 0xFFFE;

/// The Identifier of a final response whose sub-operations failed for `failed`, to be encoded in
/// `transfer_syntax`: Failed SOP Instance UID List (0008,0058), and no Specific Character Set
/// (PS3.4 §C.4.2.1.4.2).
///
/// The list is a UI, whose Value Length Field has 16 bits in an Explicit VR transfer syntax: a
/// value longer than 65534 bytes, some 1200 UIDs, is given the VR UN there, as PS3.5 §6.2.2 says,
/// whose length has 32 bits. The value is the same; a reader that knows the attribute reads it
/// as UI.
pub(super) fn failed_list_identifier(
    failed: &[Name],
    transfer_syntax: TransferSyntax,
) -> Dataset<'static> {
    let mut value = Vec::new();
    for (n, uid) in failed.iter().enumerate() {
        if n > 0 {
            value.push(b'\\');
        }
        value.extend_from_slice(uid.as_bytes());
    }
    if value.len() % 2 == 1 {
        value.push(0); // UI pads with NUL (PS3.5 §6.2)
    }
    let vr = if transfer_syntax.is_explicit_vr() && value.len() > MAX_SHORT_VALUE_LEN {
        Vr::Un
    } else {
        Vr::Ui
    };
    let mut identifier = Dataset::new();
    identifier.insert(DataElement::bytes(
        tags::FAILED_SOP_INSTANCE_UID_LIST,
        vr,
        value,
    ));
    identifier
}

/// The UIDs of the Failed SOP Instance UID List (0008,0058) of `identifier`, as received: each
/// value without its padding, a malformed one kept as [`Name::Invalid`]. None if it has none.
pub(super) fn failed_list(identifier: &Dataset<'_>) -> Vec<Name> {
    let Some(bytes) = identifier
        .get(tags::FAILED_SOP_INSTANCE_UID_LIST)
        .and_then(|element| element.value_bytes())
    else {
        return Vec::new();
    };
    bytes
        .split(|&byte| byte == b'\\')
        .filter_map(|value| trim_padding(Vr::Ui, value))
        .filter(|value| !value.is_empty())
        .map(Name::from_bytes)
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::core::Uid;
    use crate::dictionary::tags;
    use crate::net::negotiation::Name;
    use proptest::prelude::*;

    use crate::core::Vr;
    use crate::encoding::TransferSyntax;

    use super::super::identifier::{decode, encode};
    use super::{RetrieveFailure, failed_list, failed_list_identifier};

    proptest! {
        // The Failed SOP Instance UID List written for some UIDs reads back as them, in order.
        #[test]
        fn the_failed_list_reads_back(numbers in proptest::collection::vec(1_u32..1_000_000, 1..20)) {
            let uids: Vec<Name> = numbers
                .iter()
                .map(|n| Uid::new(&format!("1.2.826.0.1.3680043.9.9999.543.{n}")).expect("a UID"))
                .map(Name::Valid)
                .collect();
            let identifier = failed_list_identifier(&uids, TransferSyntax::ExplicitVrLittleEndian);
            let value = identifier
                .get(tags::FAILED_SOP_INSTANCE_UID_LIST)
                .and_then(|element| element.value_bytes())
                .expect("a value");
            prop_assert_eq!(value.len() % 2, 0);
            prop_assert_eq!(failed_list(&identifier), uids);
        }
    }

    #[test]
    fn a_list_too_long_for_ui_is_un_in_an_explicit_vr_transfer_syntax_and_reads_back() {
        // 1300 UIDs of 60 characters: some 79 000 bytes, more than a UI can hold there.
        let uids: Vec<Name> = (0..1300)
            .map(|n| {
                Uid::new(&format!(
                    "1.2.826.0.1.3680043.9.9999.543.1234567890.1234567890.{}",
                    100_000 + n
                ))
                .expect("a UID")
            })
            .map(Name::Valid)
            .collect();
        let expected = uids.clone();
        for (transfer_syntax, vr) in [
            (TransferSyntax::ExplicitVrLittleEndian, Vr::Un),
            (TransferSyntax::DeflatedExplicitVrLittleEndian, Vr::Un),
            (TransferSyntax::ExplicitVrBigEndian, Vr::Un),
            (TransferSyntax::ImplicitVrLittleEndian, Vr::Ui),
        ] {
            let identifier = failed_list_identifier(&uids, transfer_syntax);
            let element = identifier
                .get(tags::FAILED_SOP_INSTANCE_UID_LIST)
                .expect("the list");
            assert_eq!(element.vr, vr, "{transfer_syntax:?}");
            let encoded = encode(&identifier, transfer_syntax).expect("encoded");
            let uid = Uid::new(transfer_syntax.uid()).expect("a UID");
            let decoded = decode(&encoded, uid, 1 << 20).expect("decoded");
            assert_eq!(failed_list(&decoded), expected, "{transfer_syntax:?}");
        }
        // A short list stays UI.
        let short = failed_list_identifier(&uids[..2], TransferSyntax::ExplicitVrLittleEndian);
        let element = short
            .get(tags::FAILED_SOP_INSTANCE_UID_LIST)
            .expect("the list");
        assert_eq!(element.vr, Vr::Ui);
    }

    #[test]
    fn a_malformed_uid_in_the_list_is_kept_as_received() {
        let mut identifier = crate::object::Dataset::new();
        identifier.insert(crate::object::DataElement::bytes(
            tags::FAILED_SOP_INSTANCE_UID_LIST,
            crate::core::Vr::Ui,
            b"1.2.3\\1..2\\\\".to_vec(),
        ));
        let read = failed_list(&identifier);
        assert_eq!(read.len(), 2);
        assert_eq!(read[0], Name::Valid(Uid::new("1.2.3").expect("a UID")));
        assert_eq!(read[1], Name::Invalid(b"1..2".to_vec()));
        assert!(failed_list(&crate::object::Dataset::new()).is_empty());
    }

    // Covers: REQ-SVC-0007
    #[test]
    fn a_malformed_sop_instance_sent_as_stored_is_listed_as_it_is_padded_to_even() {
        // The UID of an instance sent as stored, malformed but UI text (PS3.5 §9.1).
        let failed = [
            Name::Valid(Uid::new("1.2.3").expect("a UID")),
            Name::Invalid(b"1..23".to_vec()),
        ];
        let identifier = failed_list_identifier(&failed, TransferSyntax::ExplicitVrLittleEndian);
        let value = identifier
            .get(tags::FAILED_SOP_INSTANCE_UID_LIST)
            .and_then(|element| element.value_bytes())
            .expect("a value");
        assert_eq!(value, b"1.2.3\\1..23\0");
        assert_eq!(failed_list(&identifier), failed);
    }

    #[test]
    fn unable_to_process_takes_codes_of_cxxx_only() {
        for code in [0xC000, 0xC001, 0xCFFF] {
            assert_eq!(
                RetrieveFailure::unable_to_process(code)
                    .expect("in range")
                    .status()
                    .code(),
                code
            );
        }
        for code in [0x0000, 0xA701, 0xA801, 0xB000, 0xD000, 0xFE00, 0xFF00] {
            assert!(RetrieveFailure::unable_to_process(code).is_none());
        }
        assert_eq!(
            RetrieveFailure::does_not_match_sop_class().status().code(),
            0xA900
        );
    }
}
