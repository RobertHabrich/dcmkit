//! A Storage SCU that sends many instances, over as many associations as their presentation
//! contexts need.

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;

use crate::core::{Uid, UidError};
use crate::net::association::{AssociateError, Association, AssociationOptions};
use crate::net::dimse::{CStoreRsp, Priority};
use crate::net::negotiation::{AeTitle, AssociationRequest, Name, ProposedContext};
use crate::parser::Implementation;
use tokio::net::{TcpStream, ToSocketAddrs};

use super::scu::{MoveOriginator, context_for, context_in, plan, send, store_for};
use super::transcoding::{self, Job, make, while_listening};
use super::{
    Instance, StoreError, StoreResponse, TranscodeFailure, TranscodeRefusal, TranscodedCopy,
    Transcoding,
};

/// A Storage SCU, which sends instances to a Storage SCP by C-STORE: what it says of itself, and
/// how it sends.
///
/// [`run`](Self::run) sends a list of instances, and gives what became of each, one at a time.
/// It opens one association for each set of presentation contexts [`propose`](super::propose)
/// makes for them, sends each instance of it with [`store`](super::store), and releases it.
///
/// Each instance is sent as it is stored, or not at all. With
/// [`with_transcoding`](Self::with_transcoding), one whose transfer syntax the peer does not accept is
/// sent as a transcoded copy; [`Transcoding`] says which, and what is proposed then.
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
    transcoding: Option<Transcoding>,
}

impl StoreScu {
    /// A Storage SCU of the implementation `identity`, whose AE title is `calling`, sending to the
    /// SCP whose AE title is `called`: with Priority (0000,0700) MEDIUM, going on after an
    /// instance that is not stored, without transcoding, and the default [`AssociationOptions`].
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
            transcoding: None,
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

    /// This SCU, transcoding an instance whose own transfer syntax the peer does not accept for its SOP
    /// Class, as `transcoding` says (REQ-SVC-0008). By default nothing is transcoded, and such an
    /// instance is not sent ([`StoreError::NotAccepted`]).
    #[must_use]
    pub fn with_transcoding(mut self, transcoding: Transcoding) -> Self {
        self.transcoding = Some(transcoding);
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
        let batches = match &self.transcoding {
            Some(transcoding) => transcoding::plan(&instances, transcoding),
            None => plan(&instances),
        };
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
    /// The instance, as it was given: the original, where a transcoded copy was sent.
    pub instance: Instance,
    /// The peer's response, whatever its status, Success, Warning or Failure (PS3.4 Table
    /// B.2-1), or why there is none.
    pub result: Result<CStoreRsp, NotSent>,
    /// The transfer syntax the data set was sent in: that of the presentation context the
    /// C-STORE request went on, whether or not a response came. It is the instance's own
    /// ([`Instance::transfer_syntax`]), but where a transcoded copy was sent
    /// ([`transcoded`](Self::transcoded)), or a C-GET SCP converted the data set into another
    /// ([`Conversion`](crate::services::query_retrieve::Conversion)). `None` where no request was
    /// sent: no context was accepted for it, its data set could not be opened, converted or
    /// transcoded, or it was never reached ([`NotSent::Associate`], [`NotSent::AssociationLost`],
    /// [`NotSent::Stopped`]).
    pub transfer_syntax: Option<Uid>,
    /// What was made of the instance, where the request was sent with a transcoded copy of it
    /// ([`StoreScu::with_transcoding`]), whether or not a response came: with the new SOP Instance UID
    /// of a copy compressed with a loss. `None` where it was sent as it is stored, and where no request
    /// was sent. A C-GET SCP, which converts between Explicit and Implicit VR Little Endian only, never
    /// gives it.
    pub transcoded: Option<TranscodedCopy>,
    /// Why the Affected SOP Instance UID (0000,1000) the C-STORE request was sent with is
    /// malformed (PS3.5 §9.1), where it is: the instance's, a file's Media Storage SOP Instance
    /// UID (0002,0003) kept as it is stored, being UI text a peer can still read
    /// ([`Instance::malformed_sop_instance`], REQ-SVC-0007). `None` for a UID, such as the new one of
    /// a lossy copy, and where no request was sent, as for
    /// [`transfer_syntax`](Self::transfer_syntax).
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

    /// Its transfer syntax was not accepted, and there was no copy to send in another, with a
    /// [`Transcoding`] only. Nothing was sent, and the run goes on. A file that could not be read to
    /// transcode it is [`Store`](Self::Store) with [`StoreError::Open`], and a copy that the
    /// association opened again does not have a context for is one with [`StoreError::NotAccepted`].
    #[error(transparent)]
    Transcode(TranscodeRefusal),

    /// The association that was to send it could not be established: the connection failed, or
    /// the SCP rejected the association; or the one to be opened again in its place, where it had ended
    /// while an instance was transcoded. Every instance that was to go on it has the same error.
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
/// could be out of step, each instance told the response to the one before it. One that ends while an
/// instance is transcoded, before the copy is sent, is opened again, once for each such instance
/// ([`Transcoding`]).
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
                transcoded: None,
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
    /// [`StoreError::NotAccepted`] all the same: nothing is sent for it. If the next instance is one to
    /// transcode ([`StoreScu::with_transcoding`]), the broken association is noticed before its copy is
    /// sent, as one that ended meanwhile, and opened again: that instance and those after it are sent.
    ///
    /// Cancelled while it transcodes an instance ([`StoreScu::with_transcoding`]), that instance has no
    /// outcome either, but nothing of it was sent, and the association is as it was. The conversion
    /// cannot be interrupted: it runs on to its end on its blocking thread, beside that of the next
    /// instance if there is one, takes the memory it needs, and its result is dropped. A runtime that
    /// is dropped waits for it.
    pub async fn next(&mut self) -> Option<Outcome> {
        loop {
            if let Some(outcome) = self.ready.pop_front() {
                return Some(outcome);
            }
            if self.stopped {
                if let Some(association) = self.association.take() {
                    let _ = Box::pin(association.release()).await;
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
            if batch.instances.is_empty() {
                // Each instance of the association has its outcome.
                if let Some(association) = self.association.take() {
                    let _ = Box::pin(association.release()).await;
                }
                self.batches.pop_front();
                continue;
            }
            let Some(association) = self.association.as_mut() else {
                if let Err(error) = self.open().await {
                    self.not_opened(&error);
                }
                continue;
            };
            let Some((index, instance)) = batch.instances.pop_front() else {
                continue; // not possible: there is one
            };
            let turn = match self.scu.transcoding.as_ref() {
                Some(transcoding) if context_for(association, &instance).is_none() => {
                    match transcoding.job(association, &instance) {
                        Ok(job) => Box::pin(self.send_copy(&instance, job)).await,
                        Err(refusal) => Turn::not_sent(NotSent::Transcode(*refusal)),
                    }
                }
                _ => {
                    let scu = &self.scu;
                    let result =
                        store_for(association, &instance, scu.priority, scu.originator).await;
                    Turn::of(result, instance.transfer_syntax(), None)
                }
            };
            return Some(self.settle(index, instance, turn).await);
        }
    }

    /// Opens the association of the first batch.
    async fn open(&mut self) -> Result<(), Arc<AssociateError>> {
        let Some(batch) = self.batches.front() else {
            return Ok(()); // not possible: it is asked for one
        };
        let request = self.scu.request(&batch.contexts);
        let address = self.address.clone();
        // Boxed, as is what else a run waits for seldom: its future stays a small one.
        let association = Box::pin(Association::connect(address, request, &self.scu.options))
            .await
            .map_err(Arc::new)?;
        self.association = Some(association);
        Ok(())
    }

    /// Gives up the first batch, whose association could not be opened because of `error`.
    fn not_opened(&mut self, error: &Arc<AssociateError>) {
        if let Some(batch) = self.batches.pop_front() {
            let why = || NotSent::Associate(Arc::clone(error));
            self.ready.extend(batch.not_sent(why));
        }
        self.stopped = self.scu.stop_on_failure;
    }

    /// Transcodes `instance` as `job` says, and sends the copy: on the association, or, if that has
    /// ended meanwhile, on one opened again in its place, once.
    async fn send_copy(&mut self, instance: &Instance, job: Job) -> Turn {
        let Some(association) = self.association.as_mut() else {
            return Turn::not_sent(NotSent::AssociationLost); // not possible: the job is for it
        };
        let to = job.first();
        let work = tokio::task::spawn_blocking(move || make(&job));
        let (made, is_open) = while_listening(association, work).await;
        if !is_open {
            // Nothing has been sent on it for this instance. What is left of the batch goes on the
            // next one, whatever becomes of the copy.
            self.association = None;
        }
        let copy = match made {
            Ok(Ok(copy)) => copy,
            Ok(Err(why)) => return Turn::not_sent(*why),
            Err(error) => {
                let source = TranscodeFailure::Ended(io::Error::other(error));
                let refusal = TranscodeRefusal::Failed { to, source };
                return Turn::not_sent(NotSent::Transcode(refusal));
            }
        };
        if self.association.is_none()
            && let Err(error) = self.open().await
        {
            self.not_opened(&error);
            return Turn::not_sent(NotSent::Associate(error));
        }
        let Some(association) = self.association.as_mut() else {
            return Turn::not_sent(NotSent::AssociationLost); // not possible: it is open
        };
        let transfer_syntax = copy.transfer_syntax;
        let sop_class = instance.sop_class();
        // Not there only if the association is another one than the copy was made for.
        let Some(context_id) = context_in(association, sop_class, transfer_syntax) else {
            return Turn::not_sent(NotSent::Store(StoreError::NotAccepted {
                sop_class,
                transfer_syntax,
            }));
        };
        let message_id = association.next_message_id();
        let mut request = instance.request(message_id, self.scu.priority);
        if let Some(new) = copy.made.sop_instance {
            request.sop_instance = Name::Valid(new);
        }
        let data = copy.data.as_slice();
        let result = send(association, context_id, request, data, self.scu.originator).await;
        Turn::of(result, transfer_syntax, Some(copy.made))
    }

    /// The outcome of `instance` after `turn`, having ended the association and given up what is left
    /// of its batch, or stopped the run, where that is what follows.
    async fn settle(&mut self, index: usize, instance: Instance, turn: Turn) -> Outcome {
        let Turn { result, sent } = turn;
        let failed = |is: fn(&StoreError) -> bool| match &result {
            Err(NotSent::Store(error)) => is(error),
            _ => false,
        };
        let lost = failed(StoreError::ends_association);
        // The responses may be out of step: each later instance could be told the response
        // to the one before it. The association is ended, as `store` advises.
        let out_of_step = failed(StoreError::out_of_step);
        let (transfer_syntax, transcoded) = match sent {
            Some((transfer_syntax, transcoded)) => (Some(transfer_syntax), transcoded),
            None => (None, None),
        };
        let has_new_uid = transcoded
            .as_ref()
            .is_some_and(|copy| copy.sop_instance.is_some());
        let malformed_sop_instance = match transfer_syntax {
            Some(_) if !has_new_uid => instance.malformed_sop_instance(),
            _ => None,
        };
        let outcome = Outcome {
            index,
            instance,
            result,
            transfer_syntax,
            transcoded,
            malformed_sop_instance,
        };
        if out_of_step && let Some(association) = self.association.take() {
            let _ = Box::pin(association.abort()).await;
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
        outcome
    }
}

/// What became of an instance whose turn it was.
struct Turn {
    result: Result<CStoreRsp, NotSent>,
    /// The transfer syntax the request was sent in, and what it was transcoded to, if it was: `None`
    /// where no request was sent.
    sent: Option<(Uid, Option<TranscodedCopy>)>,
}

impl Turn {
    /// Nothing was sent, because of `why`.
    const fn not_sent(why: NotSent) -> Self {
        Self {
            result: Err(why),
            sent: None,
        }
    }

    /// The `result` of sending an instance in `transfer_syntax`, transcoded to `copy` if it was.
    fn of(
        result: Result<CStoreRsp, StoreError>,
        transfer_syntax: Uid,
        copy: Option<TranscodedCopy>,
    ) -> Self {
        let sent = match &result {
            Err(error) if error.before_request() => None,
            _ => Some((transfer_syntax, copy)),
        };
        Self {
            result: result.map_err(NotSent::Store),
            sent,
        }
    }
}
