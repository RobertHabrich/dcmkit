//! The Query/Retrieve MOVE SOP Classes as SCU: a C-MOVE sent on an association, and the progress
//! of its sub-operations received as it comes.

use crate::core::Uid;
use crate::encoding::{EncodeError, TransferSyntax};
use crate::net::association::{Association, AssociationError, Message, Received};
use crate::net::dimse::{
    CCancelRq, CMoveRq, CMoveRsp, Command, CommandField, CommandSet, FieldError, Priority, Status,
    StatusClass, SubOperations,
};
use crate::net::negotiation::{AeTitle, Name};
use crate::net::pdu::Abort;
use crate::query::{Model, Query, QueryError};
use tokio::io::{AsyncRead, AsyncWrite};

use super::identifier::{self, IdentifierError};
use super::retrieve::failed_list;
use super::scu::{is_pending, is_scu_for};
use super::{DEFAULT_MAX_IDENTIFIER_LEN, move_sop_class};

/// Why [`move_to`] could not send its request, or a [`MoveRun`] has no progress to give.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MoveError {
    /// No presentation context was accepted on the association for the MOVE SOP Class of the
    /// query's model, in a transfer syntax this library encodes, in which this side can be the
    /// SCU. Nothing was sent; the association goes on.
    #[error("no presentation context was accepted for {sop_class}")]
    NotAccepted {
        /// The SOP Class.
        sop_class: Uid,
    },

    /// The query's model is not one this module serves: it has no MOVE SOP Class here
    /// ([`move_sop_class`](super::move_sop_class)). Nothing was sent.
    #[error("the {0:?} model is not served")]
    UnsupportedModel(Model),

    /// The query has no Identifier: [`Query::to_identifier`] failed. Nothing was sent.
    #[error("the query cannot be written: {0}")]
    Query(#[source] QueryError),

    /// The Identifier of the query cannot be encoded in the transfer syntax of the presentation
    /// context. Nothing was sent.
    #[error("the Identifier cannot be encoded: {0}")]
    Encode(#[source] EncodeError),

    /// The association failed, or a message could not be sent: [`AssociationError`] says whether
    /// the association is over.
    #[error(transparent)]
    Association(#[from] AssociationError),

    /// The peer released the association before the final response. The association is over.
    #[error("the peer released the association before the final response")]
    Released,

    /// The peer aborted the association before the final response, with this A-ABORT PDU. The
    /// association is over.
    #[error("the peer aborted the association before the final response: {0:?}")]
    Aborted(Abort),

    /// The final response came with an Identifier that cannot be had: it does not decode, it is
    /// longer than [`MoveOptions::with_max_identifier_len`] allows, or it could not be read. The
    /// run is over: [`MoveRun::response`] has the response, and
    /// [`MoveRun::failed_instances`] is empty.
    #[error("the Identifier of the final response cannot be had: {error}")]
    Identifier {
        /// The response.
        response: CMoveRsp,
        /// Why its Identifier cannot be had.
        #[source]
        error: IdentifierError,
    },

    /// The peer sent another message than a C-MOVE-RSP: a request of its own, which has been
    /// refused with Unrecognized operation, 0211H (PS3.7 §C.5.23), or the response of another
    /// command, which has been dropped. Its data set has been skipped; the run goes on.
    #[error("the peer sent a {0} in place of a C-MOVE-RSP")]
    Unexpected(CommandField),

    /// The peer sent a C-MOVE-RSP to another Message ID than that of the request. It has been
    /// dropped, with its data set; the run goes on.
    #[error("the peer responded to Message ID {received}, not to the request's {sent}")]
    MessageIdMismatch {
        /// The Message ID of the request.
        sent: u16,
        /// The Message ID Being Responded To of the response.
        received: u16,
    },

    /// The peer responded to the request with a C-MOVE-RSP that has a faulty field. It has been
    /// dropped, with its data set. The run goes on if its status is Pending; otherwise it was
    /// the final response, and the run is over, without a [`response`](MoveRun::response).
    #[error("the peer sent a faulty C-MOVE-RSP: {0}")]
    Malformed(#[source] FieldError),
}

/// How [`move_to_with`] sends a C-MOVE, and receives its responses.
///
/// ```
/// use dcmkit::net::dimse::Priority;
/// use dcmkit::services::query_retrieve::{DEFAULT_MAX_IDENTIFIER_LEN, MoveOptions};
///
/// let options = MoveOptions::new().with_priority(Priority::Low).with_max_identifier_len(4096);
/// assert_eq!(options.priority, Priority::Low);
/// assert_eq!(MoveOptions::new().max_identifier_len, DEFAULT_MAX_IDENTIFIER_LEN);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct MoveOptions {
    /// The Priority (0000,0700) of the request, which the SCP gives its C-STORE sub-operations
    /// too (PS3.4 §C.4.2.1.2): MEDIUM by default.
    pub priority: Priority,
    /// The most bytes the Identifier of the final response may have, as received or once
    /// inflated: [`DEFAULT_MAX_IDENTIFIER_LEN`] by default. A longer one is
    /// [`MoveError::Identifier`], and the rest of it is skipped.
    pub max_identifier_len: usize,
}

impl MoveOptions {
    /// The defaults.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            priority: Priority::Medium,
            max_identifier_len: DEFAULT_MAX_IDENTIFIER_LEN,
        }
    }

    /// These options, with `priority`.
    #[must_use]
    pub const fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    /// These options, with `len` as the most bytes the final response's Identifier may have.
    #[must_use]
    pub const fn with_max_identifier_len(mut self, len: usize) -> Self {
        self.max_identifier_len = len;
        self
    }
}

impl Default for MoveOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// A C-MOVE sent by [`move_to`], and the responses to come: what `move_to` gives.
///
/// Its [`next`](Self::next) receives the next response, and gives the numbers of sub-operations
/// of a Pending one, Remaining, Completed, Failed and Warning, until the final response, after
/// which it gives `None`, and [`response`](Self::response) has the final response: Success,
/// Warning, Cancel or a Failure (PS3.4 Table C.4-2), with the numbers of the sub-operations
/// performed in its [`sub_operations`](CMoveRsp::sub_operations), and
/// [`failed_instances`](Self::failed_instances) the SOP Instances that were not stored, if it
/// says.
///
/// It borrows the association until it is dropped. Dropped before the final response, it
/// leaves the responses still to come on the association, where the next
/// [`Association::receive`] finds them: [`cancel`](Self::cancel), and read on to the end, to
/// stop early.
#[derive(Debug)]
pub struct MoveRun<'a, S> {
    association: &'a mut Association<S>,
    context_id: u8,
    transfer_syntax: Uid,
    message_id: u16,
    max_identifier_len: usize,
    /// The final response, once it has come.
    response: Option<CMoveRsp>,
    /// The Failed SOP Instance UID List of the final response.
    failed: Vec<Name>,
    /// Whether the run is over: the final response has come, or the association has ended.
    over: bool,
    /// Whether a C-CANCEL has been sent.
    cancelled: bool,
}

/// Asks the peer, the SCP, to send the instances `query` selects to `destination` by C-MOVE on
/// `association`, with the default [`MoveOptions`], and gives the run whose
/// [`next`](MoveRun::next) receives its progress (PS3.4 §C.4.2.2.1, PS3.7 §9.1.4).
///
/// See [`move_to_with`].
///
/// # Errors
///
/// As [`move_to_with`].
pub async fn move_to<'a, S>(
    association: &'a mut Association<S>,
    query: &Query,
    destination: AeTitle,
) -> Result<MoveRun<'a, S>, MoveError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    move_to_with(association, query, destination, &MoveOptions::new()).await
}

/// Asks the peer, the SCP, to send the instances `query` selects to `destination` by C-MOVE on
/// `association`, as `options` say, and gives the run whose [`next`](MoveRun::next) receives
/// its progress (PS3.4 §C.4.2.2.1, PS3.7 §9.1.4).
///
/// `destination` is the Move Destination (0000,0600): the AE title of a Storage SCP the peer
/// knows, this application's own or another's. The query has the Unique Keys of its level and of
/// the levels above it (PS3.4 §C.4.2.2.1): a single value for each level above, and one value, or
/// a list of UIDs, for its level. It is sent as it is: [`Query::validate`] checks the
/// hierarchical rules first, and an SCP of this library ignores any other key.
///
/// The request is for the MOVE SOP Class of the query's model ([`move_sop_class`]), on the
/// first presentation context accepted for it in a transfer syntax this library encodes, in which
/// this side can be the SCU. It has the association's
/// [next Message ID](Association::next_message_id), and the query's Identifier
/// ([`Query::to_identifier`]) encoded in the context's transfer syntax.
///
/// [`move_sop_class`]: super::move_sop_class
///
/// # Errors
///
/// [`MoveError::UnsupportedModel`], [`MoveError::NotAccepted`], [`MoveError::Query`] and
/// [`MoveError::Encode`] before anything is sent; [`MoveError::Association`] if the request could
/// not be sent.
///
/// # Cancel safety
///
/// Cancelled while the request is being sent, it leaves the association broken, as
/// [`Association::send`] does.
pub async fn move_to_with<'a, S>(
    association: &'a mut Association<S>,
    query: &Query,
    destination: AeTitle,
    options: &MoveOptions,
) -> Result<MoveRun<'a, S>, MoveError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let model = query.model();
    let sop_class = move_sop_class(model).ok_or(MoveError::UnsupportedModel(model))?;
    let requestor = association.is_requestor();
    let (context_id, transfer_syntax, syntax) = association
        .contexts()
        .iter()
        .filter(|context| is_scu_for(context, sop_class, requestor))
        .find_map(|context| {
            let syntax = TransferSyntax::from_uid(context.transfer_syntax.as_str())?;
            Some((context.id, context.transfer_syntax, syntax))
        })
        .ok_or(MoveError::NotAccepted { sop_class })?;
    let identifier = query.to_identifier().map_err(MoveError::Query)?;
    let identifier = identifier::encode(&identifier, syntax).map_err(MoveError::Encode)?;
    let message_id = association.next_message_id();
    let request = CMoveRq::new(message_id, sop_class, options.priority, destination);
    association
        .send(context_id, &request.into(), Some(identifier.as_slice()))
        .await?;
    Ok(MoveRun {
        association,
        context_id,
        transfer_syntax,
        message_id,
        max_identifier_len: options.max_identifier_len,
        response: None,
        failed: Vec::new(),
        over: false,
        cancelled: false,
    })
}

impl<S: AsyncRead + AsyncWrite + Unpin> MoveRun<'_, S> {
    /// Receives the next response: the numbers of sub-operations of a Pending one, Remaining,
    /// Completed, Failed and Warning, as the peer sent them (PS3.4 §C.4.2.1.6 to §C.4.2.1.9);
    /// `None` once the final response has come, which [`response`](Self::response) then has, and
    /// ever after.
    ///
    /// A Pending response is given as it came: one that lacks a number has it `None`, and the
    /// data set of one that has any is skipped. The final response's Identifier is read for its
    /// Failed SOP Instance UID List, which [`failed_instances`](Self::failed_instances) gives.
    ///
    /// An error for a message that is not the next response of the run leaves the run going:
    /// the next call receives the next response. One for the end of the association, or for the
    /// final response, ends it.
    ///
    /// A request from the peer in place of a response is refused with Unrecognized operation,
    /// 0211H (PS3.7 §C.5.23), its data set skipped, and reported as `Unexpected`.
    ///
    /// It waits as long as the association's
    /// [idle timeout](crate::net::association::AssociationOptions::idle_timeout) allows, and has
    /// no timer of its own: the sub-operations of a C-MOVE can take longer than a C-FIND. That
    /// timeout must exceed the longest time the SCP may take between two responses: Pending
    /// responses are optional (PS3.7 §9.1.4.2), so it can be a whole sub-operation, or the time
    /// before the first, and the SCP does not abort its side for that.
    ///
    /// # Errors
    ///
    /// [`MoveError`]: an association that fails or that the peer ends, another message than a
    /// response to the request, a faulty response, or a final response whose Identifier cannot be
    /// had.
    ///
    /// # Cancel safety
    ///
    /// Cancelled while it waits for a response, nothing is lost. Cancelled while it reads the
    /// Identifier of the final response, the run is over without it.
    pub async fn next(&mut self) -> Result<Option<SubOperations>, MoveError> {
        if self.over {
            return Ok(None);
        }
        let received = match self.association.receive().await {
            Ok(received) => received,
            Err(error) => {
                self.over = true;
                return Err(MoveError::Association(error));
            }
        };
        let Message {
            context_id,
            command,
            set,
            data,
            ..
        } = match received {
            Received::Message(message) => message,
            Received::Released => {
                self.over = true;
                return Err(MoveError::Released);
            }
            Received::Aborted(abort) => {
                self.over = true;
                return Err(MoveError::Aborted(abort));
            }
            // `Received` may have more variants one day. Every one but a message is an end of
            // the association, which is what a new one would most likely be too.
            _ => {
                self.over = true;
                return Err(MoveError::Association(AssociationError::Ended));
            }
        };
        match command {
            Ok(Command::CMoveRsp(response))
                if response.message_id_being_responded_to == self.message_id =>
            {
                if response.status.class() == StatusClass::Pending {
                    // A Pending response has no Identifier (PS3.4 §C.4.2.1.4.2): one that has
                    // is skipped by the next call.
                    return Ok(Some(response.sub_operations));
                }
                self.over = true;
                let Some(mut data) = data else {
                    self.response = Some(response);
                    return Ok(None);
                };
                // Set before the Identifier is read: a run cancelled while it reads is over all
                // the same.
                self.response = Some(response.clone());
                let max = self.max_identifier_len;
                let bytes = identifier::read_bounded(&mut data, max).await;
                match bytes.and_then(|bytes| identifier::decode(&bytes, self.transfer_syntax, max))
                {
                    Ok(identifier) => {
                        self.failed = failed_list(&identifier);
                        Ok(None)
                    }
                    Err(error) => Err(MoveError::Identifier { response, error }),
                }
            }
            Ok(Command::CMoveRsp(response)) => Err(MoveError::MessageIdMismatch {
                sent: self.message_id,
                received: response.message_id_being_responded_to,
            }),
            Ok(_) => Err(self.unexpected(context_id, &set).await),
            // A faulty message is a response of this run only if it says so: a C-MOVE-RSP to its
            // Message ID (one that lacks the Message ID Being Responded To, which it must have,
            // is taken for one).
            Err(error) => match set.message_id_being_responded_to() {
                _ if set.command_field() != CommandField::C_MOVE_RSP => {
                    Err(self.unexpected(context_id, &set).await)
                }
                Some(received) if received != self.message_id => {
                    Err(MoveError::MessageIdMismatch {
                        sent: self.message_id,
                        received,
                    })
                }
                _ => {
                    if !is_pending(&set) {
                        self.over = true;
                    }
                    Err(MoveError::Malformed(error))
                }
            },
        }
    }

    /// The error for a request received on `context_id` with the command set `set`, or the
    /// response of another command: a request is refused with Unrecognized operation, 0211H
    /// (PS3.7 §C.5.23), and its data set is skipped by the next call; the run goes on.
    async fn unexpected(&mut self, context_id: u8, set: &CommandSet) -> MoveError {
        let field = set.command_field();
        let Some(refusal) = set.refusal(Status::UNRECOGNIZED_OPERATION) else {
            return MoveError::Unexpected(field);
        };
        if let Err(error) = self
            .association
            .send_command_set(context_id, &refusal, None::<&[u8]>)
            .await
        {
            self.over = true;
            return MoveError::Association(error);
        }
        MoveError::Unexpected(field)
    }

    /// Asks the peer to cancel the operation: sends a C-CANCEL-MOVE request (PS3.4 §C.4.2.2.1,
    /// PS3.7 §9.3.4.3). Nothing is sent if the run is over, or a C-CANCEL has been sent already.
    ///
    /// The responses the peer sent before it took the C-CANCEL still come, and
    /// [`next`](Self::next) gives their numbers, then `None`: the final response, Cancel, FE00H,
    /// with the numbers of the sub-operations performed and, as Remaining, those not initiated,
    /// if the peer cancelled the operation, or another if it had ended before.
    ///
    /// # Errors
    ///
    /// [`MoveError::Association`] if the request could not be sent.
    ///
    /// # Cancel safety
    ///
    /// Cancelled while the request is being sent, it leaves the association broken, as
    /// [`Association::send`] does.
    pub async fn cancel(&mut self) -> Result<(), MoveError> {
        if self.over || self.cancelled {
            return Ok(());
        }
        let request = CCancelRq::new(self.message_id);
        self.association
            .send(self.context_id, &request.into(), None::<&[u8]>)
            .await?;
        self.cancelled = true;
        Ok(())
    }

    /// The final response, once [`next`](Self::next) has received it: its status, Success,
    /// Warning, Cancel or a Failure (PS3.4 Table C.4-2), the numbers of the sub-operations
    /// performed, and the detail that explains a Failure.
    #[must_use]
    pub const fn response(&self) -> Option<&CMoveRsp> {
        self.response.as_ref()
    }

    /// The SOP Instances whose sub-operations failed, from the Failed SOP Instance UID List
    /// (0008,0058) of the final response's Identifier (PS3.4 §C.4.2.1.4.2), as received: a
    /// malformed UID is kept as [`Name::Invalid`]. Empty before the final response, and for one
    /// without an Identifier.
    #[must_use]
    pub fn failed_instances(&self) -> &[Name] {
        &self.failed
    }

    /// Whether the run is over: the final response has come, or the association has ended, or
    /// a faulty final response was dropped.
    #[must_use]
    pub const fn is_over(&self) -> bool {
        self.over
    }

    /// The Message ID of the request.
    #[must_use]
    pub const fn message_id(&self) -> u16 {
        self.message_id
    }

    /// The transfer syntax of the presentation context the request went on, in which the
    /// Identifiers travel.
    #[must_use]
    pub const fn transfer_syntax(&self) -> Uid {
        self.transfer_syntax
    }
}
