//! The Query/Retrieve MOVE SOP Classes as SCP: the service that answers C-MOVEs, sending the
//! instances its handler names to the Move Destination over Storage associations of its own.

use std::pin::pin;

use dcmkit_core::Uid;
use dcmkit_dictionary::uids;
use dcmkit_encoding::TransferSyntax;
use dcmkit_net::association::AssociationOptions;
use dcmkit_net::dimse::{Command, CommandField};
use dcmkit_parser::Implementation;

use super::Destinations;
use super::retrieve::Tally;
use super::retrieve_scp::{
    commented, implementation, read, respond_failure, respond_final, respond_pending,
    respond_stopped, sendable, until_stopped,
};
use super::{
    DEFAULT_MAX_IDENTIFIER_LEN, MOVE_DESTINATION_UNKNOWN, PATIENT_ROOT_MOVE, RetrieveCommand,
    RetrieveFailure, RetrieveHandler, STUDY_ROOT_MOVE, move_model,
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
        let Some(model) = move_model(operation.context().abstract_syntax) else {
            return; // not possible: the frame gives requests of our SOP Classes only
        };
        let command = RetrieveCommand::Move(request.clone());
        let Some((retrieve, transfer_syntax)) =
            read(operation, command.clone(), model, self.max_identifier_len).await
        else {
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
                respond_failure(operation, &command, failure).await;
                return;
            }
            None => return respond_stopped(operation, &command, &shutdown).await,
        };
        let instances =
            match until_stopped(operation, &shutdown, self.handler.instances(&retrieve)).await {
                Some(Ok(instances)) => instances,
                Some(Err(failure)) => {
                    respond_failure(operation, &command, failure).await;
                    return;
                }
                None => return respond_stopped(operation, &command, &shutdown).await,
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
            if !stopping && !respond_pending(operation, &command, &tally).await {
                stopping = true;
                ended = true;
            }
        }
        if !ended {
            respond_final(operation, &command, &tally, stopping, transfer_syntax).await;
        }
    }
}
