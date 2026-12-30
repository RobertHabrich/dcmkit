//! The Query/Retrieve GET SOP Classes as SCP: the service that answers C-GETs, sending the
//! instances its handler names back to the peer by C-STORE sub-operations on the same
//! association.

use std::io;

use crate::core::Uid;
use crate::dictionary::uids;
use crate::encoding::TransferSyntax;
use crate::net::association::AssociationError;
use crate::net::dimse::{CStoreRsp, Command, CommandField, Priority};
use crate::parser::{ReadOptions, WriteOptions, read_file_with, transcode_dataset};
use tokio::io::AsyncReadExt;

use super::identifier::part10_prefix;
use super::retrieve::Tally;
use super::retrieve_scp::{
    read, respond_failure, respond_final, respond_pending, respond_stopped, sendable, until_stopped,
};
use super::{
    DEFAULT_MAX_IDENTIFIER_LEN, PATIENT_ROOT_GET, RetrieveCommand, RetrieveHandler, STUDY_ROOT_GET,
    get_model,
};
use crate::services::scp::{Operation, OperationError, Service, SopClass, can_invoke};
use crate::services::standard_uid;
use crate::services::storage::{
    ConvertError, Instance, InstanceData, NotSent, Outcome, StoreError,
    registry_storage_sop_classes,
};

/// Whether a C-GET SCP ([`Get`]) converts an instance into another transfer syntax for the peer,
/// where no presentation context was accepted for its SOP Class in the transfer syntax it is
/// stored in.
///
/// The SCP accepts each presentation context the peer proposes with one transfer syntax, at
/// negotiation, before it knows the instances a C-GET will select (PS3.4 §C.5.3); an instance
/// without a context accepted for its SOP Class in a transfer syntax it can be sent in fails, and
/// no C-STORE is attempted for it (PS3.4 §C.4.3.3.1). A peer that proposes one context for each
/// Storage SOP Class, with both Explicit and Implicit VR Little Endian, has Explicit VR Little
/// Endian accepted, and would receive none of the instances stored in Implicit VR Little Endian if
/// they were sent as stored only.
///
/// Whatever this says, an instance goes on a context in the transfer syntax it is stored in where
/// one was accepted, byte for byte as it is stored.
///
/// ```
/// use dcmkit::services::query_retrieve::{Conversion, Get, Records};
///
/// let service = Get::new(Records::new([]));
/// assert_eq!(service.conversion(), Conversion::UncompressedLittleEndian);
/// let strict = service.with_conversion(Conversion::AsStored);
/// assert_eq!(strict.conversion(), Conversion::AsStored);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Conversion {
    /// Between Explicit VR Little Endian and Implicit VR Little Endian, both ways: an instance
    /// stored in one of them, without a context accepted in it, goes on a context accepted for
    /// its SOP Class in the other, its data set encoded anew for it (PS3.5 §7.1, Annex A.1, A.2),
    /// as [`transcode_dataset`] encodes it. The values do not change; the VRs of a data set stored
    /// in Implicit VR Little Endian are those of the dictionary, UN for a private or unknown
    /// element, and UN too for a value too long for the 16-bit length its VR has in Explicit VR
    /// (PS3.5 §6.2.2), which the SCP does not report; and a data-set Group Length is recomputed.
    /// Every element is kept, those a stored data set shall not hold too
    /// ([`WriteOptions::pass_through`]). An instance stored in any other transfer syntax is sent as
    /// stored, or not at all. The default.
    ///
    /// The data set converted is read whole into memory, decoded, and encoded again there: an
    /// instance claims about twice its size while it is converted and sent, on top of what is
    /// read as it is sent for the others. No limit bounds it, as the instances are the SCP's
    /// own; one for which the memory to read it cannot be allocated fails with
    /// [`StoreError::Open`], an error of kind [`io::ErrorKind::OutOfMemory`]. A data set that does
    /// not decode in the transfer syntax it is stored in, or does not encode in the other, fails,
    /// with [`StoreError::Convert`]. Either way no C-STORE is attempted for it.
    #[default]
    UncompressedLittleEndian,
    /// None: each instance is sent as it is stored, byte for byte, on a context accepted in its
    /// transfer syntax, or fails with [`StoreError::NotAccepted`].
    AsStored,
}

/// The Query/Retrieve GET SOP Classes as SCP: the [`Service`] of an
/// [`Scp`](crate::services::scp::Scp) that answers C-GETs of the Patient Root and Study Root
/// Query/Retrieve Information Models (PS3.4 §C.6.1.3, §C.6.2.3). It asks its [`RetrieveHandler`]
/// which instances the query selects, and sends them back to the peer by C-STORE, as the SCU of the
/// Storage Service Class, on the same association (PS3.4 §C.4.3.3.1).
///
/// It serves both GET SOP Classes in Explicit VR Little Endian, then Implicit VR Little Endian, by
/// default; [`with_transfer_syntaxes`](Self::with_transfer_syntaxes) changes that. Only the
/// baseline behavior is performed (PS3.4 §C.4.3.3.1): no extended negotiation is answered, so
/// relational retrieve and Enhanced Multi-Frame Image Conversion are never agreed.
///
/// # Negotiation
///
/// The C-STOREs go on presentation contexts of their own SOP Classes, which the peer, the
/// association-requestor, proposes with an SCP/SCU Role Selection that gives it the SCP role
/// (PS3.4 §C.5.3, PS3.7 Annex D.3.3.4). The service names them to the
/// [`Scp`](crate::services::scp::Scp) as the SOP Classes it
/// [invokes](Service::invoked_sop_classes): every Storage SOP Class of the registry by default,
/// retired ones included, as stored instances may be of one;
/// [`with_storage_sop_classes`](Self::with_storage_sop_classes),
/// [`with_storage_sop_class`](Self::with_storage_sop_class) and
/// [`without_storage_sop_class`](Self::without_storage_sop_class) change the set. The `Scp` accepts
/// such a context in every transfer syntax of the registry, as an instance is sent in the transfer
/// syntax it is stored in, and allows the requestor the SCP role on it. A
/// [`Storage`](crate::services::storage::Storage) service registered beside it keeps its own
/// transfer syntaxes, and receives the peer's C-STOREs on the same contexts.
///
/// # Sub-operations
///
/// Each instance is sent as it is stored, byte for byte, on the first context accepted for its
/// SOP Class in exactly its transfer syntax on which the peer has the SCP role. Where there is
/// none, an instance stored in Explicit VR Little Endian or Implicit VR Little Endian is converted
/// into the other, and sent on the first such context accepted in that one, as
/// [`with_conversion`](Self::with_conversion) allows by default
/// ([`Conversion::UncompressedLittleEndian`]). An instance without a context it can go on fails,
/// and no C-STORE is attempted for it (PS3.4 §C.4.3.3.1), and so does one whose data set could
/// not be converted ([`StoreError::Convert`]). The [`Outcome`] given to the handler's
/// [`sub_operation`](RetrieveHandler::sub_operation) says the transfer syntax the data set was
/// sent in ([`Outcome::transfer_syntax`]). The C-STOREs have the C-GET's Priority (PS3.4
/// §C.4.3.1.2), and no Move Originator.
///
/// The peer's contexts decide which instances can go: the SCP accepts each with one transfer
/// syntax, Explicit VR Little Endian first where it is proposed (PS3.4 §C.5.3). A peer that
/// proposes one context for a SOP Class, in Explicit and Implicit VR Little Endian, as
/// [`GetContexts`](super::GetContexts) does by default, receives its instances stored in Implicit
/// VR Little Endian converted into Explicit VR Little Endian, unless it proposes a context in
/// Implicit VR Little Endian alone too, on which they go as stored. With
/// [`Conversion::AsStored`] it receives none of them. It receives compressed instances only where
/// it proposes contexts for their transfer syntaxes.
///
/// For each request:
///
/// | The request | The responses |
/// |-------------|---------------|
/// | an Identifier longer than [`with_max_identifier_len`](Self::with_max_identifier_len) allows, or that does not decode | Failed: Unable to process, C000H, with an Error Comment |
/// | an Identifier that is no query of the model, once the keys that are no Unique Keys of its level or of a level above are dropped | Error: Data Set does not match SOP Class, A900H, with an Error Comment, and an Offending Element where the error names an element |
/// | a Unique Key of the query's level that asks for another matching than Single Value or List of UID Matching: universal, wild card, range (PS3.4 §C.4.3.2.1) | A900H, with an Error Comment, and that key as the Offending Element, before the handler runs |
/// | a query the handler fails | the handler's [`RetrieveFailure`](super::RetrieveFailure) |
/// | a query that selects instances | a Pending response, FF00H, after each sub-operation, with the numbers of Remaining, Completed, Failed and Warning ones; then the final response, with Completed, Failed and Warning |
///
/// The final status of the sub-operations is Success, 0000H, if all of them succeeded, or there
/// were none; Warning, B000H, if some had a Warning status, or failed, but not all failed; and if
/// all failed, Refused: Out of resources - Unable to perform sub-operations, A702H, when the
/// association has no presentation context on which this side may be the SCU of a Storage SOP
/// Class (the peer proposed none, or its SCP role was refused), else Failed: Sub-operations
/// Complete - All yielding Failure, C000H (PS3.4 §C.4.3.3.1, Table C.4-3). A sub-operation fails
/// with a Failure response, or with none: no context for its instance, the instance could not be
/// read, or the association failed. Where one failed, the final response has an Identifier, the
/// Failed SOP Instance UID List (0008,0058) (PS3.4 §C.4.3.1.3.2).
///
/// A C-CANCEL-GET request, which the SCP reads while it waits for the response to a C-STORE and
/// before each sub-operation, or the server's shutdown, lets the C-STORE in flight end, starts no
/// more, and answers Cancel, FE00H, with the numbers of the sub-operations performed, and those
/// not initiated as the remaining ones. Before any sub-operation, while the handler runs, it drops
/// its future, and answers Cancel with no sub-operations. A refusal or a failure carries Completed, Failed and
/// Warning numbers of zero.
///
/// The refusals before any sub-operation, C000H, A900H and the handler's
/// [`RetrieveFailure`](super::RetrieveFailure), have no Identifier: no sub-operation failed, so
/// the Failed SOP Instance UID List is absent, and no data set is sent (PS3.4 §C.4.3.1.3.2).
///
/// The association goes on after each of them. If it ends during the sub-operations, they stop,
/// and nothing more is sent.
///
/// Only the Unique Keys of the Identifier, those of its level and of the levels above (PS3.4
/// §C.2.2.1.1), are read, as for a C-MOVE ([`Move`](super::Move)): any other key is ignored.
///
/// # Timeouts
///
/// While the handler's [`instances`](RetrieveHandler::instances) runs, the C-GET's SCU sends
/// nothing, and the SCP only listens for a C-CANCEL, which does not count as idle
/// ([`Operation::cancelled`](crate::services::scp::Operation::cancelled)): that run may take longer
/// than the association's [idle
/// timeout](crate::net::association::AssociationOptions::idle_timeout). The wait for each C-STORE
/// response is a wait for the peer's answer, and that timeout, 60 seconds by default, bounds it, as
/// it bounds the sending of the instance: the server's
/// [`ServerOptions::with_association`](crate::net::server::ServerOptions::with_association) sets
/// it.
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::dictionary::uids;
/// use dcmkit::parser::Implementation;
/// use dcmkit::services::query_retrieve::{Get, Records};
/// use dcmkit::services::scp::Scp;
///
/// let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
/// let mr = Uid::new(uids::MR_IMAGE_STORAGE)?;
/// let service = Get::new(Records::new([])).with_storage_sop_classes([ct, mr]);
/// # let identity = Implementation::LIBRARY;
/// let scp = Scp::new(identity).with_service(service);
/// assert_eq!(scp.sop_classes().count(), 3, "Verification, and the two GET SOP Classes");
/// assert_eq!(scp.invoked_sop_classes().count(), 2, "CT and MR, for the C-STOREs");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Get<H> {
    handler: H,
    transfer_syntaxes: Vec<Uid>,
    storage_sop_classes: Vec<Uid>,
    max_identifier_len: usize,
    conversion: Conversion,
}

impl<H: RetrieveHandler> Get<H> {
    /// The service, asking `handler` for the instances, for both GET SOP Classes in Explicit VR
    /// Little Endian, then Implicit VR Little Endian, sending instances of every Storage SOP Class
    /// of the registry, converted between Explicit and Implicit VR Little Endian where they must
    /// be ([`Conversion::UncompressedLittleEndian`]), with Identifiers of at most
    /// [`DEFAULT_MAX_IDENTIFIER_LEN`] bytes.
    #[must_use]
    pub fn new(handler: H) -> Self {
        Self {
            handler,
            transfer_syntaxes: vec![
                standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN),
            ],
            storage_sop_classes: registry_storage_sop_classes(),
            max_identifier_len: DEFAULT_MAX_IDENTIFIER_LEN,
            conversion: Conversion::UncompressedLittleEndian,
        }
    }
}

impl<H> Get<H> {
    /// This service, serving its GET SOP Classes in `transfer_syntaxes`, the preferred one first,
    /// in place of those it served. A transfer syntax this library cannot read and write
    /// ([`TransferSyntax::from_uid`] does not know it) is left out. The contexts of the C-STOREs
    /// are not concerned: see [`with_storage_sop_classes`](Self::with_storage_sop_classes).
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

    /// This service, sending instances of exactly `sop_classes`, in place of those it sent: the
    /// SOP Classes whose contexts, with the peer as SCP, the [`Scp`](crate::services::scp::Scp)
    /// accepts for the C-STOREs. An instance of another fails, unless another service has a context
    /// for its SOP Class accepted with that role.
    #[must_use]
    pub fn with_storage_sop_classes(mut self, sop_classes: impl IntoIterator<Item = Uid>) -> Self {
        self.storage_sop_classes.clear();
        for sop_class in sop_classes {
            self = self.with_storage_sop_class(sop_class);
        }
        self
    }

    /// This service, sending instances of `sop_class` too: a private Storage SOP Class, for
    /// example.
    #[must_use]
    pub fn with_storage_sop_class(mut self, sop_class: Uid) -> Self {
        if !self.storage_sop_classes.contains(&sop_class) {
            self.storage_sop_classes.push(sop_class);
        }
        self
    }

    /// This service, without `sop_class` among those it sends.
    #[must_use]
    pub fn without_storage_sop_class(mut self, sop_class: Uid) -> Self {
        self.storage_sop_classes.retain(|known| *known != sop_class);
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

    /// This service, converting an instance into another transfer syntax where no context was
    /// accepted in its own as `conversion` says, in place of
    /// [`Conversion::UncompressedLittleEndian`]: [`Conversion::AsStored`] sends each instance as
    /// stored, or not at all.
    #[must_use]
    pub const fn with_conversion(mut self, conversion: Conversion) -> Self {
        self.conversion = conversion;
        self
    }

    /// Whether it converts an instance into another transfer syntax where no context was accepted
    /// in its own.
    #[must_use]
    pub const fn conversion(&self) -> Conversion {
        self.conversion
    }

    /// The handler that names the instances.
    #[must_use]
    pub const fn handler(&self) -> &H {
        &self.handler
    }

    /// The transfer syntaxes it serves its GET SOP Classes in, the preferred one first.
    #[must_use]
    pub fn transfer_syntaxes(&self) -> &[Uid] {
        &self.transfer_syntaxes
    }

    /// The Storage SOP Classes of the instances it sends.
    #[must_use]
    pub fn storage_sop_classes(&self) -> &[Uid] {
        &self.storage_sop_classes
    }

    /// The most bytes an Identifier may have.
    #[must_use]
    pub const fn max_identifier_len(&self) -> usize {
        self.max_identifier_len
    }
}

impl<H: RetrieveHandler> Service for Get<H> {
    fn sop_classes(&self) -> Vec<SopClass> {
        [PATIENT_ROOT_GET, STUDY_ROOT_GET]
            .into_iter()
            .map(|sop_class| SopClass::new(sop_class, self.transfer_syntaxes.iter().copied()))
            .collect()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_GET_RQ]
    }

    fn invoked_sop_classes(&self) -> Vec<Uid> {
        self.storage_sop_classes.clone()
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CGetRq(request) = operation.command().clone() else {
            return; // not possible: the frame gives C-GET requests only
        };
        let Some(model) = get_model(operation.context().abstract_syntax) else {
            return; // not possible: the frame gives requests of our SOP Classes only
        };
        let command = RetrieveCommand::Get(request.clone());
        let Some((retrieve, transfer_syntax)) =
            read(operation, command.clone(), model, self.max_identifier_len).await
        else {
            return; // refused, or the association has ended
        };
        let shutdown = operation.shutdown().clone();
        let instances =
            match until_stopped(operation, &shutdown, self.handler.instances(&retrieve)).await {
                Some(Ok(instances)) => instances,
                Some(Err(failure)) => {
                    respond_failure(operation, &command, failure).await;
                    return;
                }
                None => return respond_stopped(operation, &command, &shutdown).await,
            };

        // Whether any C-STORE can be sent: a context, other than the C-GET's, on which the peer
        // has the SCP role (PS3.4 §C.5.3).
        let own_context = operation.context().id;
        let can_store = operation
            .contexts()
            .iter()
            .any(|context| context.id != own_context && can_invoke(context, false));
        let priority = sendable(request.priority);
        let mut tally = Tally::on_the_association(instances.len(), can_store);
        // Whether the sub-operations are to stop: a C-CANCEL, or the shutdown.
        let mut stopping = false;
        // Whether the association has ended.
        let mut ended = false;
        for (index, instance) in instances.into_iter().enumerate() {
            // A C-CANCEL that has come since, even while no C-STORE was in flight: the
            // sub-operations shall be interrupted (PS3.4 §C.4.3.3.1).
            if cancel_has_come(operation).await || shutdown.is_requested() {
                // Not initiated: counted as remaining (PS3.4 §C.4.3.3.1).
                stopping = true;
                break;
            }
            let (result, lost, transfer_syntax) =
                store(operation, &instance, priority, self.conversion).await;
            let outcome = Outcome {
                index,
                malformed_sop_instance: transfer_syntax.and(instance.malformed_sop_instance()),
                instance,
                result,
                transfer_syntax,
                transcoded: None,
            };
            tally.record(&outcome);
            self.handler.sub_operation(&retrieve, &outcome).await;
            if lost {
                ended = true;
                break;
            }
            // A C-CANCEL read while the C-STORE was in flight, or since: it has ended, and no more
            // starts.
            if cancel_has_come(operation).await || shutdown.is_requested() {
                stopping = true;
                break;
            }
            if !respond_pending(operation, &command, &tally).await {
                ended = true;
                break;
            }
        }
        if !ended {
            respond_final(operation, &command, &tally, stopping, transfer_syntax).await;
        }
    }
}

/// Whether a C-CANCEL for `operation` has come: one noted already, or one the peer has sent
/// since, which is received without waiting for more. [`Operation::cancelled`] is polled once: it
/// is cancel-safe, and loses nothing when it is dropped.
async fn cancel_has_come(operation: &mut Operation<'_>) -> bool {
    tokio::select! {
        biased;
        () = operation.cancelled() => {}
        () = std::future::ready(()) => {}
    }
    operation.is_cancelled()
}

/// Sends `instance` by C-STORE, with `priority`, on the first context of the association of
/// `operation` for its SOP Class in exactly its transfer syntax on which this side, the
/// acceptor, is SCU; else, as `conversion` allows, converted on the first such context in the
/// other uncompressed Little Endian transfer syntax: the peer's response, or why there is none;
/// whether the association is over; and the transfer syntax of the context the request went on,
/// if it was sent.
async fn store(
    operation: &mut Operation<'_>,
    instance: &Instance,
    priority: Priority,
    conversion: Conversion,
) -> (Result<CStoreRsp, NotSent>, bool, Option<Uid>) {
    let not_sent = |error| (Err(NotSent::Store(error)), false, None);
    let Some(target) = target(operation, instance, conversion) else {
        // The peer did not offer an appropriate presentation context: a Failure, and no C-STORE
        // is attempted (PS3.4 §C.4.3.3.1).
        return not_sent(StoreError::NotAccepted {
            sop_class: instance.sop_class(),
            transfer_syntax: instance.transfer_syntax(),
        });
    };
    let body = match target.convert {
        None => match instance.data().await {
            Ok(data) => Body::Stored(data),
            Err(error) => return not_sent(StoreError::Open(error)),
        },
        Some((from, to)) => match convert(instance, from, to, target.transfer_syntax).await {
            Ok(data) => Body::Converted(data),
            Err(error) => return not_sent(error),
        },
    };
    let message_id = operation.next_message_id();
    let request = instance.request(message_id, priority).into();
    let sent = match body {
        Body::Stored(data) => {
            operation
                .request(target.context_id, &request, Some(data))
                .await
        }
        Body::Converted(data) => {
            operation
                .request(target.context_id, &request, Some(data.as_slice()))
                .await
        }
    };
    let error = match sent {
        Ok(Command::CStoreRsp(response)) => {
            return (Ok(response), false, Some(target.transfer_syntax));
        }
        // Not possible: `request` gives the response to the request only.
        Ok(other) => StoreError::Unexpected(other.command_field()),
        Err(OperationError::Association(error)) => StoreError::Association(error),
        Err(OperationError::Released) => StoreError::Released,
        Err(OperationError::Aborted(abort)) => StoreError::Aborted(abort),
        Err(OperationError::Malformed(error)) => StoreError::Malformed(error),
        Err(OperationError::Command(error)) => {
            StoreError::Association(AssociationError::Command(error))
        }
        // Not possible: the operation has had no final response, the request is one, and its
        // context was checked. Taken for the end of the association, which stops the
        // sub-operations.
        Err(_) => StoreError::Association(AssociationError::Ended),
    };
    let lost = error.ends_association();
    (
        Err(NotSent::Store(error)),
        lost,
        Some(target.transfer_syntax),
    )
}

/// The data set of a C-STORE request: as stored, read as it is sent, or converted, whole.
enum Body {
    Stored(InstanceData),
    Converted(Vec<u8>),
}

/// The presentation context an instance goes on, and whether its data set is converted for it.
struct Target {
    /// The context's ID.
    context_id: u8,
    /// Its transfer syntax: the one the data set is sent in.
    transfer_syntax: Uid,
    /// The transfer syntaxes to convert the data set from and to, if it is converted.
    convert: Option<(TransferSyntax, TransferSyntax)>,
}

/// The context of the association of `operation` that `instance` goes on: the first accepted for
/// its SOP Class in exactly its transfer syntax on which this side, the acceptor, is SCU, else, as
/// `conversion` allows, the first such context in the other uncompressed Little Endian transfer
/// syntax. A context in the stored transfer syntax always wins, wherever it is in the list.
fn target(
    operation: &Operation<'_>,
    instance: &Instance,
    conversion: Conversion,
) -> Option<Target> {
    let context_in = |transfer_syntax: Uid| {
        operation
            .contexts()
            .iter()
            .find(|context| {
                can_invoke(context, false)
                    && context.abstract_syntax == instance.sop_class()
                    && context.transfer_syntax == transfer_syntax
            })
            .map(|context| context.id)
    };
    if let Some(context_id) = context_in(instance.transfer_syntax()) {
        return Some(Target {
            context_id,
            transfer_syntax: instance.transfer_syntax(),
            convert: None,
        });
    }
    let from = TransferSyntax::from_uid(instance.transfer_syntax().as_str())?;
    let to = match (conversion, from) {
        (Conversion::UncompressedLittleEndian, TransferSyntax::ExplicitVrLittleEndian) => {
            TransferSyntax::ImplicitVrLittleEndian
        }
        (Conversion::UncompressedLittleEndian, TransferSyntax::ImplicitVrLittleEndian) => {
            TransferSyntax::ExplicitVrLittleEndian
        }
        _ => return None,
    };
    let transfer_syntax = Uid::new(to.uid()).ok()?;
    Some(Target {
        context_id: context_in(transfer_syntax)?,
        transfer_syntax,
        convert: Some((from, to)),
    })
}

/// How many bytes of a data set to convert are read at a time.
const READ_CHUNK: usize = 64 * 1024;

/// The data set of `instance`, stored in `from`, converted into `to`, whose UID is `to_uid`: read
/// whole, decoded in exactly `from`, and encoded in `to` with every element kept
/// ([`WriteOptions::pass_through`]), on a blocking thread of the runtime. Memory for the data set
/// read that cannot be allocated is [`StoreError::Open`] with an error of kind
/// [`io::ErrorKind::OutOfMemory`].
async fn convert(
    instance: &Instance,
    from: TransferSyntax,
    to: TransferSyntax,
    to_uid: Uid,
) -> Result<Vec<u8>, StoreError> {
    let mut data = instance.data().await.map_err(StoreError::Open)?;
    // Decoded as the data set of a Part-10 file whose File Meta Information names the transfer
    // syntax it is stored in, so that it is decoded in exactly that one, as an Identifier is.
    let mut file = part10_prefix(instance.transfer_syntax(), 0);
    // Memory that cannot be had fails the sub-operation rather than the process: a length known
    // is reserved exactly, once, and what is read grows the buffer only by `try_reserve`.
    let out_of_memory = || StoreError::Open(io::Error::from(io::ErrorKind::OutOfMemory));
    if let Some(len) = instance.data_len() {
        let len = usize::try_from(len).map_err(|_| out_of_memory())?;
        file.try_reserve_exact(len).map_err(|_| out_of_memory())?;
    }
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        let read = data.read(&mut chunk).await.map_err(StoreError::Open)?;
        let Some(read) = chunk.get(..read).filter(|read| !read.is_empty()) else {
            break;
        };
        file.try_reserve(read.len()).map_err(|_| out_of_memory())?;
        file.extend_from_slice(read);
    }
    let converted = tokio::task::spawn_blocking(move || {
        let read = read_file_with(&file, ReadOptions::new()).map_err(ConvertError::Decode)?;
        transcode_dataset(&read.dataset, from, to, WriteOptions::pass_through())
            .map(|written| written.bytes)
            .map_err(ConvertError::Encode)
    })
    .await
    .map_err(|error| StoreError::Open(io::Error::other(error)))?;
    converted.map_err(|source| StoreError::Convert { to: to_uid, source })
}
