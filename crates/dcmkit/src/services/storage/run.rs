//! A Storage SCU that sends many instances, over as many associations as their presentation
//! contexts need.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::core::{Uid, UidError};
use crate::net::association::{AssociateError, Association, AssociationOptions};
use crate::net::dimse::{CStoreRsp, Priority};
use crate::net::negotiation::{AeTitle, AssociationRequest, ProposedContext};
use crate::parser::Implementation;
use tokio::net::{TcpStream, ToSocketAddrs};

use super::scu::{MoveOriginator, plan, store_for};
use super::{Instance, StoreError, StoreResponse};

/// A Storage SCU, which sends instances to a Storage SCP by C-STORE: what it says of itself, and
/// how it sends.
///
/// [`run`](Self::run) sends a list of instances, and gives what became of each, one at a time.
/// It opens one association for each set of presentation contexts [`propose`](super::propose)
/// makes for them, sends each instance of it with [`store`](super::store), and releases it.
///
/// ```no_run
/// use dcmkit::parser::Implementation;
/// use dcmkit::services::storage::{Instance, StoreScu};
///
/// # async fn send() -> Result<(), Box<dyn std::error::Error>> {
/// let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
/// let scu = StoreScu::new(identity, "ACME".parse()?, "ARCHIVE".parse()?);
/// let instances = vec![Instance::open("ct1.dcm").await?, Instance::open("ct2.dcm").await?];
/// let mut run = scu.run("archive.example:104", instances);
/// while let Some(outcome) = run.next().await {
///     match outcome.result {
///         Ok(response) => println!("{}: {:?}", outcome.instance.sop_instance(), response.status),
///         Err(why) => println!("{}: not stored: {why}", outcome.instance.sop_instance()),
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct StoreScu {
    identity: Implementation,
    calling: AeTitle,
    called: AeTitle,
    priority: Priority,
    stop_on_failure: bool,
    options: AssociationOptions,
    originator: Option<MoveOriginator>,
}

impl StoreScu {
    /// A Storage SCU of the implementation `identity`, whose AE title is `calling`, sending to the
    /// SCP whose AE title is `called`: with Priority (0000,0700) MEDIUM, going on after an
    /// instance that is not stored, and the default [`AssociationOptions`].
    #[must_use]
    pub fn new(identity: Implementation, calling: AeTitle, called: AeTitle) -> Self {
        Self {
            identity,
            calling,
            called,
            priority: Priority::Medium,
            stop_on_failure: false,
            options: AssociationOptions::new(),
            originator: None,
        }
    }

    /// This SCU, sending its requests with `priority` (PS3.7 §9.1.1.1).
    #[must_use]
    pub const fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    /// This SCU, stopping a run at the first instance that is not stored, if `stop`: one whose
    /// response has a status of Failure, or of no class that says it was stored (Success or
    /// Warning), or that was not sent. What is left of the run is then
    /// [`NotSent::Stopped`]. By default a run goes on.
    #[must_use]
    pub const fn with_stop_on_failure(mut self, stop: bool) -> Self {
        self.stop_on_failure = stop;
        self
    }

    /// This SCU, opening its associations with `options`.
    #[must_use]
    pub const fn with_association_options(mut self, options: AssociationOptions) -> Self {
        self.options = options;
        self
    }

    /// This SCU, sending its C-STOREs as the sub-operations of a C-MOVE (PS3.4 §C.4.2): each
    /// request carries Move Originator Application Entity Title (0000,1030), `ae_title`, the AE
    /// title of the C-MOVE's SCU, and Move Originator Message ID (0000,1031), `message_id`, the
    /// Message ID of its C-MOVE-RQ (PS3.7 §9.3.1.1). By default a request carries neither.
    #[must_use]
    pub const fn with_move_originator(mut self, ae_title: AeTitle, message_id: u16) -> Self {
        self.originator = Some(MoveOriginator {
            ae_title,
            message_id,
        });
        self
    }

    /// Sends `instances` to the SCP at `address`, over TCP: the run, from which
    /// [`next`](StoreRun::next) takes what became of each instance, one at a time, as it is
    /// sent.
    ///
    /// Nothing happens until it is asked for: each call to `next` sends the next instance,
    /// opening and releasing the associations on the way. Each instance has one [`Outcome`],
    /// association by association, those of an association in the order given.
    pub fn run<A>(&self, address: A, instances: impl IntoIterator<Item = Instance>) -> StoreRun<A>
    where
        A: ToSocketAddrs + Clone,
    {
        let instances: Vec<Instance> = instances.into_iter().collect();
        let batches = plan(&instances);
        let mut instances: Vec<Option<Instance>> = instances.into_iter().map(Some).collect();
        let batches = batches
            .into_iter()
            .map(|batch| RunBatch {
                instances: batch
                    .instances
                    .into_iter()
                    .filter_map(|index| {
                        let instance = instances.get_mut(index)?.take()?;
                        Some((index, instance))
                    })
                    .collect(),
                contexts: batch.contexts,
            })
            .collect();
        StoreRun {
            scu: self.clone(),
            address,
            batches,
            association: None,
            ready: VecDeque::new(),
            stopped: false,
        }
    }

    /// The association request that proposes `contexts`.
    fn request(&self, contexts: &[ProposedContext]) -> AssociationRequest {
        AssociationRequest::new(self.called, self.calling, self.identity, contexts.to_vec())
    }
}

/// What became of one instance of a [`StoreRun`], or of a C-STORE sub-operation of a C-MOVE or
/// C-GET SCP
/// ([`RetrieveHandler::sub_operation`](crate::services::query_retrieve::RetrieveHandler::sub_operation)).
#[derive(Debug)]
#[non_exhaustive]
pub struct Outcome {
    /// Its position in the instances given to [`StoreScu::run`], or named by the retrieve
    /// handler.
    pub index: usize,
    /// The instance.
    pub instance: Instance,
    /// The peer's response, whatever its status, Success, Warning or Failure (PS3.4 Table
    /// B.2-1), or why there is none.
    pub result: Result<CStoreRsp, NotSent>,
    /// The transfer syntax the data set was sent in: that of the presentation context the
    /// C-STORE request went on, whether or not a response came. It is the instance's own
    /// ([`Instance::transfer_syntax`]), but where a C-GET SCP converted the data set into another
    /// ([`Conversion`](crate::services::query_retrieve::Conversion)). `None` where no request was
    /// sent: no context was accepted for it, its data set could not be opened or converted, or it
    /// was never reached ([`NotSent::Associate`], [`NotSent::AssociationLost`],
    /// [`NotSent::Stopped`]).
    pub transfer_syntax: Option<Uid>,
    /// Why the Affected SOP Instance UID (0000,1000) the C-STORE request was sent with is
    /// malformed (PS3.5 §9.1), where it is: the instance's, a file's Media Storage SOP Instance
    /// UID (0002,0003) kept as it is stored, being UI text a peer can still read
    /// ([`Instance::malformed_sop_instance`], REQ-SVC-0007). `None` for a UID, and where no
    /// request was sent, as for [`transfer_syntax`](Self::transfer_syntax).
    pub malformed_sop_instance: Option<UidError>,
}

impl Outcome {
    /// Whether the instance was stored: there is a response, and its status says it is
    /// ([`StoreResponse::is_stored`]): Success or Warning.
    #[must_use]
    pub fn is_stored(&self) -> bool {
        self.result
            .as_ref()
            .is_ok_and(|response| StoreResponse::from(response.status).is_stored())
    }
}

/// Why an instance of a [`StoreRun`] has no response.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NotSent {
    /// [`store`](super::store) failed: no presentation context was accepted for it
    /// ([`StoreError::NotAccepted`]), its data set could not be read, or the association failed
    /// or ended while it was sent.
    #[error(transparent)]
    Store(StoreError),

    /// The association that was to send it could not be established: the connection failed, or
    /// the SCP rejected the association. Every instance of that association has the same error.
    #[error("no association: {0}")]
    Associate(#[source] Arc<AssociateError>),

    /// The association that was to send it ended with an instance before it, whose
    /// [`Outcome`] says why: it failed, the peer ended it, or the run aborted it because the
    /// peer sent another message in place of a response ([`StoreError::Unexpected`],
    /// [`StoreError::MessageIdMismatch`]), after which its responses could be out of step.
    #[error("the association ended before the instance was sent")]
    AssociationLost,

    /// The run stopped before the instance: at one that was not stored, as
    /// [`StoreScu::with_stop_on_failure`] has it, or because [`StoreRun::stop`] stopped it.
    #[error("the run stopped before the instance was sent")]
    Stopped,
}

/// A run of a [`StoreScu`] over a list of instances: what [`StoreScu::run`] gives.
///
/// Its [`next`](Self::next) sends the next instance and gives its [`Outcome`], until there are
/// none left. An instance that is not stored does not end the run, unless
/// [`StoreScu::with_stop_on_failure`] says so; an association that cannot be established, or
/// that ends, leaves its instances unsent, and the run goes on with the next association. One on
/// which the peer sends another message in place of a response is aborted: its later responses
/// could be out of step, each instance told the response to the one before it.
///
/// Dropped before its end, it drops the association it has open, which closes the connection
/// without a release: the peer takes that for an abort.
#[derive(Debug)]
pub struct StoreRun<A> {
    scu: StoreScu,
    address: A,
    /// The associations still to open, or the one open, first.
    batches: VecDeque<RunBatch>,
    /// The association open, that of the first batch.
    association: Option<Association<TcpStream>>,
    /// The outcomes known, not given yet.
    ready: VecDeque<Outcome>,
    /// Whether the run has stopped at an instance not stored.
    stopped: bool,
}

/// The instances one association of a run sends, those not sent yet, and the presentation
/// contexts it proposes for them.
#[derive(Debug)]
struct RunBatch {
    contexts: Vec<ProposedContext>,
    /// Each with its position in the instances given.
    instances: VecDeque<(usize, Instance)>,
}

impl RunBatch {
    /// The outcomes of the instances not sent yet, each not sent because of `why`.
    fn not_sent(self, why: impl Fn() -> NotSent) -> impl Iterator<Item = Outcome> {
        self.instances
            .into_iter()
            .map(move |(index, instance)| Outcome {
                index,
                instance,
                result: Err(why()),
                transfer_syntax: None,
                malformed_sop_instance: None,
            })
    }
}

impl<A> StoreRun<A> {
    /// Stops the run: no instance is sent after those whose outcome is known. The next call to
    /// [`next`](Self::next) gives the outcomes known and not given yet, then releases the
    /// association open, and gives each instance not sent as [`NotSent::Stopped`].
    ///
    /// A C-MOVE SCP stops its sub-operations this way when the C-MOVE is cancelled (PS3.4
    /// §C.4.2.3.1).
    pub const fn stop(&mut self) {
        self.stopped = true;
    }
}

impl<A: ToSocketAddrs + Clone> StoreRun<A> {
    /// Sends the next instance, and gives what became of it; `None` once every instance has its
    /// [`Outcome`], and the last association has been released.
    ///
    /// A failure to release an association, once each of its instances has its outcome, is not
    /// reported: the instances were stored or not all the same.
    ///
    /// # Cancel safety
    ///
    /// It is not cancel-safe. Cancelled while it sends an instance, that instance has no outcome,
    /// and the association is broken, as [`store`](super::store) leaves it: the next instance
    /// sent on it fails with
    /// [`AssociationError::Broken`](crate::net::association::AssociationError::Broken), which ends
    /// the association, and the rest of its instances are [`NotSent::AssociationLost`]. An
    /// instance before that for which no context was accepted is
    /// [`StoreError::NotAccepted`] all the same: nothing is sent for it.
    pub async fn next(&mut self) -> Option<Outcome> {
        loop {
            if let Some(outcome) = self.ready.pop_front() {
                return Some(outcome);
            }
            if self.stopped {
                if let Some(association) = self.association.take() {
                    let _ = association.release().await;
                }
                for batch in self.batches.drain(..) {
                    self.ready.extend(batch.not_sent(|| NotSent::Stopped));
                }
                if self.ready.is_empty() {
                    return None;
                }
                continue;
            }
            let batch = self.batches.front_mut()?;
            let Some(association) = self.association.as_mut() else {
                let request = self.scu.request(&batch.contexts);
                let address = self.address.clone();
                match Association::connect(address, request, &self.scu.options).await {
                    Ok(association) => self.association = Some(association),
                    Err(error) => {
                        let error = Arc::new(error);
                        if let Some(batch) = self.batches.pop_front() {
                            let why = || NotSent::Associate(Arc::clone(&error));
                            self.ready.extend(batch.not_sent(why));
                        }
                        self.stopped = self.scu.stop_on_failure;
                    }
                }
                continue;
            };
            let Some((index, instance)) = batch.instances.pop_front() else {
                // Each instance of the association has its outcome.
                if let Some(association) = self.association.take() {
                    let _ = association.release().await;
                }
                self.batches.pop_front();
                continue;
            };
            let result = store_for(
                association,
                &instance,
                self.scu.priority,
                self.scu.originator,
            )
            .await;
            let lost = result.as_ref().is_err_and(StoreError::ends_association);
            // The responses may be out of step: each later instance could be told the response
            // to the one before it. The association is ended, as `store` advises.
            let out_of_step = result.as_ref().is_err_and(StoreError::out_of_step);
            // Sent as it is stored, never converted.
            let transfer_syntax = match &result {
                Err(error) if error.before_request() => None,
                _ => Some(instance.transfer_syntax()),
            };
            let outcome = Outcome {
                index,
                malformed_sop_instance: transfer_syntax.and(instance.malformed_sop_instance()),
                instance,
                result: result.map_err(NotSent::Store),
                transfer_syntax,
            };
            if out_of_step && let Some(association) = self.association.take() {
                let _ = association.abort().await;
            }
            if lost || out_of_step {
                self.association = None;
                if let Some(batch) = self.batches.pop_front() {
                    self.ready
                        .extend(batch.not_sent(|| NotSent::AssociationLost));
                }
            }
            if self.scu.stop_on_failure && !outcome.is_stored() {
                self.stopped = true;
            }
            return Some(outcome);
        }
    }
}
