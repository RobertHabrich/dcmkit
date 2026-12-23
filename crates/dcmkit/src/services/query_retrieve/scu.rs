//! The Query/Retrieve FIND SOP Classes as SCU: a query sent on an association, and its matches
//! received as they come.

use crate::core::Uid;
use crate::dictionary::tags;
use crate::encoding::{EncodeError, TransferSyntax};
use crate::net::association::{Association, AssociationError, Message, Received};
use crate::net::dimse::{
    CCancelRq, CFindRq, CFindRsp, Command, CommandField, CommandSet, FieldError, Priority, Status,
    StatusClass,
};
use crate::net::negotiation::AgreedContext;
use crate::net::pdu::Abort;
use crate::object::Dataset;
use crate::query::{Model, Query, QueryError};
use tokio::io::{AsyncRead, AsyncWrite};

use super::identifier::{self, IdentifierError};
use super::{DEFAULT_MAX_IDENTIFIER_LEN, PENDING, find_sop_class};

/// Why [`find`] could not send its query, or a [`FindRun`] has no match.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FindError {
    /// No presentation context was accepted on the association for the FIND SOP Class of the
    /// query's model, in a transfer syntax this library encodes, in which this side can be the
    /// SCU. Nothing was sent; the association goes on.
    #[error("no presentation context was accepted for {sop_class}")]
    NotAccepted {
        /// The SOP Class.
        sop_class: Uid,
    },

    /// The query's model is not one this module serves: it has no FIND SOP Class here
    /// ([`find_sop_class`](super::find_sop_class)). Nothing was sent.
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

    /// A Pending response came whose Identifier cannot be had: it does not decode, it is longer
    /// than [`FindOptions::with_max_identifier_len`] allows, or it could not be read. The match
    /// is lost; the run goes on.
    #[error("the Identifier of a match cannot be had: {error}")]
    Identifier {
        /// The response.
        response: CFindRsp,
        /// Why its Identifier cannot be had.
        #[source]
        error: IdentifierError,
    },

    /// The peer sent another message than a C-FIND-RSP: a request of its own, which has been
    /// refused with Unrecognized operation, 0211H (PS3.7 §C.5.23), or the response of another
    /// command, which has been dropped. Its data set has been skipped; the run goes on.
    #[error("the peer sent a {0} in place of a C-FIND-RSP")]
    Unexpected(CommandField),

    /// The peer sent a C-FIND-RSP to another Message ID than that of the request. It has been
    /// dropped, with its data set; the run goes on.
    #[error("the peer responded to Message ID {received}, not to the request's {sent}")]
    MessageIdMismatch {
        /// The Message ID of the request.
        sent: u16,
        /// The Message ID Being Responded To of the response.
        received: u16,
    },

    /// The peer responded to the request with a C-FIND-RSP that has a faulty field, such as a
    /// Pending one without an Identifier (PS3.7 §9.1.2.1.6). It has been dropped, with its data
    /// set. The run goes on if its status is Pending; otherwise it was the final response, and
    /// the run is over, without a [`response`](FindRun::response).
    #[error("the peer sent a faulty C-FIND-RSP: {0}")]
    Malformed(#[source] FieldError),
}

/// How [`find_with`] sends a query, and receives its matches.
///
/// ```
/// use dcmkit::net::dimse::Priority;
/// use dcmkit::services::query_retrieve::{DEFAULT_MAX_IDENTIFIER_LEN, FindOptions};
///
/// let options = FindOptions::new().with_priority(Priority::High).with_max_identifier_len(4096);
/// assert_eq!(options.priority, Priority::High);
/// assert_eq!(FindOptions::new().max_identifier_len, DEFAULT_MAX_IDENTIFIER_LEN);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FindOptions {
    /// The Priority (0000,0700) of the request (PS3.7 §9.1.2.1): MEDIUM by default.
    pub priority: Priority,
    /// The most bytes the Identifier of a Pending response may have, as received or once
    /// inflated: [`DEFAULT_MAX_IDENTIFIER_LEN`] by default. A longer one is
    /// [`FindError::Identifier`] for that match, and the rest of it is skipped.
    pub max_identifier_len: usize,
}

impl FindOptions {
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

    /// These options, with `len` as the most bytes a match's Identifier may have.
    #[must_use]
    pub const fn with_max_identifier_len(mut self, len: usize) -> Self {
        self.max_identifier_len = len;
        self
    }
}

impl Default for FindOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// A match of a [`FindRun`]: a Pending response, and its Identifier, decoded.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Match {
    /// The Identifier: the attributes the query asked for, with the values of the match (PS3.4
    /// §C.4.1.1.3.2).
    pub identifier: Dataset<'static>,
    /// The response: Pending, FF00H or FF01H.
    pub response: CFindRsp,
}

impl Match {
    /// Whether the SCP supported every Optional Key of the query as it does the Required Keys:
    /// the status is FF00H, not FF01H (PS3.4 Table C.4-1). Where it did not, the match may not
    /// match the Optional Keys: an SCU filters the matches then (PS3.4 §C.4.1.2.1).
    #[must_use]
    pub fn optional_keys_supported(&self) -> bool {
        self.response.status == PENDING
    }
}

/// A query sent by [`find`], and the responses to come: what `find` gives.
///
/// Its [`next`](Self::next) receives the next response, and gives the match of a Pending one,
/// until the final response, after which it gives `None`, and [`response`](Self::response)
/// has the final response: Success, Cancel, or a Failure (PS3.4 Table C.4-1).
///
/// It borrows the association until it is dropped. Dropped before the final response, it
/// leaves the responses still to come on the association, where the next
/// [`Association::receive`] finds them: [`cancel`](Self::cancel), and read on to the end, to
/// stop early.
#[derive(Debug)]
pub struct FindRun<'a, S> {
    association: &'a mut Association<S>,
    context_id: u8,
    transfer_syntax: Uid,
    message_id: u16,
    max_identifier_len: usize,
    /// The final response, once it has come.
    response: Option<CFindRsp>,
    /// Whether the run is over: the final response has come, or the association has ended.
    over: bool,
    /// Whether a C-CANCEL has been sent.
    cancelled: bool,
}

/// Sends `query` by C-FIND on `association`, with the default [`FindOptions`], and gives the run
/// whose [`next`](FindRun::next) receives its matches (PS3.4 §C.4.1.2.1, PS3.7 §9.1.2).
///
/// See [`find_with`].
///
/// # Errors
///
/// As [`find_with`].
pub async fn find<'a, S>(
    association: &'a mut Association<S>,
    query: &Query,
) -> Result<FindRun<'a, S>, FindError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    find_with(association, query, &FindOptions::new()).await
}

/// Sends `query` by C-FIND on `association`, as `options` say, and gives the run whose
/// [`next`](FindRun::next) receives its matches (PS3.4 §C.4.1.2.1, PS3.7 §9.1.2).
///
/// The request is for the FIND SOP Class of the query's model ([`find_sop_class`]), on the
/// first presentation context accepted for it in a transfer syntax this library encodes, in which
/// this side can be the SCU: the requestor by default, the acceptor if the peer has taken the
/// SCP role (PS3.7 Annex D.3.3.4). It has the association's
/// [next Message ID](Association::next_message_id), and the query's Identifier
/// ([`Query::to_identifier`]) encoded in the context's transfer syntax. The query is sent as it
/// is: one that breaks the rules of the baseline behavior (PS3.4 §C.4.1.2.1) is for the SCP to
/// refuse; [`Query::validate`] checks it first.
///
/// [`find_sop_class`]: super::find_sop_class
///
/// # Errors
///
/// [`FindError::UnsupportedModel`], [`FindError::NotAccepted`], [`FindError::Query`] and
/// [`FindError::Encode`] before anything is sent; [`FindError::Association`] if the request could not be sent.
///
/// # Cancel safety
///
/// Cancelled while the request is being sent, it leaves the association broken, as
/// [`Association::send`] does.
pub async fn find_with<'a, S>(
    association: &'a mut Association<S>,
    query: &Query,
    options: &FindOptions,
) -> Result<FindRun<'a, S>, FindError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let model = query.model();
    let sop_class = find_sop_class(model).ok_or(FindError::UnsupportedModel(model))?;
    let requestor = association.is_requestor();
    let (context_id, transfer_syntax, syntax) = association
        .contexts()
        .iter()
        .filter(|context| is_scu_for(context, sop_class, requestor))
        .find_map(|context| {
            let syntax = TransferSyntax::from_uid(context.transfer_syntax.as_str())?;
            Some((context.id, context.transfer_syntax, syntax))
        })
        .ok_or(FindError::NotAccepted { sop_class })?;
    let identifier = query.to_identifier().map_err(FindError::Query)?;
    let identifier = identifier::encode(&identifier, syntax).map_err(FindError::Encode)?;
    let message_id = association.next_message_id();
    let request = CFindRq::new(message_id, sop_class, options.priority);
    association
        .send(context_id, &request.into(), Some(identifier.as_slice()))
        .await?;
    Ok(FindRun {
        association,
        context_id,
        transfer_syntax,
        message_id,
        max_identifier_len: options.max_identifier_len,
        response: None,
        over: false,
        cancelled: false,
    })
}

impl<S: AsyncRead + AsyncWrite + Unpin> FindRun<'_, S> {
    /// Receives the next response: the match of a Pending one, its Identifier decoded; `None`
    /// once the final response has come, which [`response`](Self::response) then has, and ever
    /// after.
    ///
    /// An error for a message that is not the next response of the run, or for a match whose
    /// Identifier cannot be had ([`FindError::Identifier`]), leaves the run going: the next call
    /// receives the next response. One for the end of the association ends it.
    ///
    /// A request from the peer in place of a response is refused with Unrecognized operation,
    /// 0211H (PS3.7 §C.5.23), its data set skipped, and reported as `Unexpected`.
    ///
    /// It waits as long as the association's
    /// [idle timeout](crate::net::association::AssociationOptions::idle_timeout) allows, and has
    /// no timer of its own. That timeout must exceed the longest time the SCP may take between two
    /// responses, the time it takes to find the next match, which PS3.7 §9.1.2.2 does not bound:
    /// the SCP does not abort its side for that.
    ///
    /// # Errors
    ///
    /// [`FindError`]: an association that fails or that the peer ends, another message than a
    /// response to the request, a faulty response, or an Identifier that cannot be had.
    ///
    /// # Cancel safety
    ///
    /// Cancelled while it waits for a response, nothing is lost. Cancelled while it reads the
    /// Identifier of a match, that match is lost: the next call skips what is left of it.
    pub async fn next(&mut self) -> Result<Option<Match>, FindError> {
        if self.over {
            return Ok(None);
        }
        let received = match self.association.receive().await {
            Ok(received) => received,
            Err(error) => {
                self.over = true;
                return Err(FindError::Association(error));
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
                return Err(FindError::Released);
            }
            Received::Aborted(abort) => {
                self.over = true;
                return Err(FindError::Aborted(abort));
            }
            // `Received` may have more variants one day. Every one but a message is an end of
            // the association, which is what a new one would most likely be too.
            _ => {
                self.over = true;
                return Err(FindError::Association(AssociationError::Ended));
            }
        };
        match command {
            Ok(Command::CFindRsp(response))
                if response.message_id_being_responded_to == self.message_id =>
            {
                if response.status.class() != StatusClass::Pending {
                    self.over = true;
                    self.response = Some(response);
                    return Ok(None);
                }
                // A Pending response has an Identifier: one without is faulty, and decoding gives
                // an error in place of it (PS3.7 §9.1.2.1.6).
                let Some(mut data) = data else {
                    return Err(FindError::Malformed(FieldError::MissingDataSet {
                        command: CommandField::C_FIND_RSP,
                    }));
                };
                let max = self.max_identifier_len;
                // What is left of a long one is skipped by the next call.
                let bytes = identifier::read_bounded(&mut data, max).await;
                match bytes.and_then(|bytes| identifier::decode(&bytes, self.transfer_syntax, max))
                {
                    Ok(identifier) => Ok(Some(Match {
                        identifier,
                        response,
                    })),
                    Err(error) => Err(FindError::Identifier { response, error }),
                }
            }
            Ok(Command::CFindRsp(response)) => Err(FindError::MessageIdMismatch {
                sent: self.message_id,
                received: response.message_id_being_responded_to,
            }),
            Ok(_) => Err(self.unexpected(context_id, &set).await),
            // A faulty message is a response of this run only if it says so: a C-FIND-RSP to its
            // Message ID (one that lacks the Message ID Being Responded To, which it must have,
            // is taken for one).
            Err(error) => match set.message_id_being_responded_to() {
                _ if set.command_field() != CommandField::C_FIND_RSP => {
                    Err(self.unexpected(context_id, &set).await)
                }
                Some(received) if received != self.message_id => {
                    Err(FindError::MessageIdMismatch {
                        sent: self.message_id,
                        received,
                    })
                }
                _ => {
                    if !is_pending(&set) {
                        self.over = true;
                    }
                    Err(FindError::Malformed(error))
                }
            },
        }
    }

    /// The error for a request received on `context_id` with the command set `set`, or the
    /// response of another command: a request is refused with Unrecognized operation, 0211H
    /// (PS3.7 §C.5.23), and its data set is skipped by the next call; the run goes on.
    async fn unexpected(&mut self, context_id: u8, set: &CommandSet) -> FindError {
        let field = set.command_field();
        let Some(refusal) = set.refusal(Status::UNRECOGNIZED_OPERATION) else {
            return FindError::Unexpected(field);
        };
        if let Err(error) = self
            .association
            .send_command_set(context_id, &refusal, None::<&[u8]>)
            .await
        {
            self.over = true;
            return FindError::Association(error);
        }
        FindError::Unexpected(field)
    }

    /// Asks the peer to cancel the operation: sends a C-CANCEL-FIND request (PS3.4 §C.4.1.2.1,
    /// PS3.7 §9.3.2.3). Nothing is sent if the run is over, or a C-CANCEL has been sent already.
    ///
    /// The responses the peer sent before it took the C-CANCEL still come, and
    /// [`next`](Self::next) gives their matches, then `None`: the final response, Cancel, FE00H,
    /// if the peer cancelled the operation, or another if it had ended before.
    ///
    /// # Errors
    ///
    /// [`FindError::Association`] if the request could not be sent.
    ///
    /// # Cancel safety
    ///
    /// Cancelled while the request is being sent, it leaves the association broken, as
    /// [`Association::send`] does.
    pub async fn cancel(&mut self) -> Result<(), FindError> {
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

    /// The final response, once [`next`](Self::next) has received it: its status, Success, Cancel
    /// or a Failure (PS3.4 Table C.4-1), and the detail that explains a Failure.
    #[must_use]
    pub const fn response(&self) -> Option<&CFindRsp> {
        self.response.as_ref()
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

/// Whether this side, the requestor or not, can send a request for `sop_class` on `context`.
pub(super) fn is_scu_for(context: &AgreedContext, sop_class: Uid, requestor: bool) -> bool {
    let roles = context.requestor_roles;
    // The acceptor is SCU where the requestor is SCP, and SCP where it is SCU (PS3.7 Annex
    // D.3.3.4).
    let scu = if requestor { roles.scu } else { roles.scp };
    scu && context.abstract_syntax == sop_class
}

/// Whether the response `set` has the status Pending: more responses follow (PS3.7 Annex C).
pub(super) fn is_pending(set: &CommandSet) -> bool {
    set.get(tags::STATUS)
        .and_then(|value| <[u8; 2]>::try_from(value).ok())
        .is_some_and(|code| {
            Status::from_code(u16::from_le_bytes(code)).class() == StatusClass::Pending
        })
}
