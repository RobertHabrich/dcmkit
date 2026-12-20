//! The Query/Retrieve GET SOP Classes as SCU: the presentation contexts and roles to propose, a
//! C-GET sent on an association, and the instances it retrieves received on the same association,
//! with the progress of its sub-operations.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use dcmkit_core::Uid;
use dcmkit_dictionary::uids;
use dcmkit_encoding::{EncodeError, TransferSyntax};
use dcmkit_net::association::{Association, AssociationError, Message, Received as Inbound};
use dcmkit_net::dimse::{
    CCancelRq, CGetRq, CGetRsp, CStoreRq, CStoreRsp, Command, CommandField, CommandSet, FieldError,
    Priority, Status, StatusClass, SubOperations,
};
use dcmkit_net::negotiation::{
    AeTitle, AssociationRequest, Name, NegotiationEncodeError, ProposedContext, RoleSelection,
    Roles,
};
use dcmkit_net::pdu::Abort;
use dcmkit_net::server::Connection;
use dcmkit_parser::Implementation;
use dcmkit_query::{Model, Query, QueryError};
use tokio::io::{AsyncRead, AsyncWrite};

use super::identifier::{self, IdentifierError};
use super::retrieve::failed_list;
use super::scu::{is_pending, is_scu_for};
use super::{DEFAULT_MAX_IDENTIFIER_LEN, PATIENT_ROOT_GET, STUDY_ROOT_GET, get_sop_class};
use crate::scp::{RequestData, can_invoke};
use crate::standard_uid;
use crate::storage::{Facts, Received, StoreHandler, store_response};

/// Why [`get`] could not send its request, or a [`GetRun`] has no progress to give.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GetError {
    /// No presentation context was accepted on the association for the GET SOP Class of the
    /// query's model, in a transfer syntax this library encodes, in which this side can be the
    /// SCU. Nothing was sent; the association goes on.
    #[error("no presentation context was accepted for {sop_class}")]
    NotAccepted {
        /// The SOP Class.
        sop_class: Uid,
    },

    /// The query's model is not one this module serves: it has no GET SOP Class here
    /// ([`get_sop_class`](super::get_sop_class)). Nothing was sent.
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
    /// longer than [`GetOptions::with_max_identifier_len`] allows, or it could not be read. The
    /// run is over: [`GetRun::response`] has the response, and [`GetRun::failed_instances`] is
    /// empty.
    #[error("the Identifier of the final response cannot be had: {error}")]
    Identifier {
        /// The response.
        response: CGetRsp,
        /// Why its Identifier cannot be had.
        #[source]
        error: IdentifierError,
    },

    /// The peer sent another message than a C-GET-RSP or a C-STORE-RQ: a request of its own,
    /// which has been refused with Unrecognized operation, 0211H (PS3.7 §C.5.23), or the response
    /// of another command, which has been dropped. Its data set has been skipped; the run goes
    /// on.
    #[error("the peer sent a {0} in place of a C-GET-RSP or a C-STORE-RQ")]
    Unexpected(CommandField),

    /// The peer sent a C-GET-RSP to another Message ID than that of the request. It has been
    /// dropped, with its data set; the run goes on.
    #[error("the peer responded to Message ID {received}, not to the request's {sent}")]
    MessageIdMismatch {
        /// The Message ID of the request.
        sent: u16,
        /// The Message ID Being Responded To of the response.
        received: u16,
    },

    /// The peer responded to the request with a C-GET-RSP that has a faulty field. It has been
    /// dropped, with its data set. The run goes on if its status is Pending; otherwise it was
    /// the final response, and the run is over, without a [`response`](GetRun::response).
    #[error("the peer sent a faulty C-GET-RSP: {0}")]
    Malformed(#[source] FieldError),
}

/// How [`get_with`] sends a C-GET, and receives its responses and sub-operations.
///
/// ```
/// use dcmkit_net::dimse::Priority;
/// use dcmkit_services::query_retrieve::{DEFAULT_MAX_IDENTIFIER_LEN, GetOptions};
///
/// let options = GetOptions::new().with_priority(Priority::High).with_max_identifier_len(4096);
/// assert_eq!(options.priority, Priority::High);
/// assert_eq!(GetOptions::new().max_identifier_len, DEFAULT_MAX_IDENTIFIER_LEN);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct GetOptions {
    /// The Priority (0000,0700) of the request, which the SCP gives its C-STORE sub-operations
    /// too (PS3.4 §C.4.3.1.2): MEDIUM by default.
    pub priority: Priority,
    /// The most bytes the Identifier of the final response may have, as received or once
    /// inflated: [`DEFAULT_MAX_IDENTIFIER_LEN`] by default. A longer one is
    /// [`GetError::Identifier`], and the rest of it is skipped.
    pub max_identifier_len: usize,
    /// The connection each [`Received`] given to the [`StoreHandler`] names
    /// ([`Received::connection`]). No server accepted the association, which this side requested:
    /// by default it is connection 0, with the unspecified address `0.0.0.0:0` as the peer's.
    pub connection: Connection,
}

impl GetOptions {
    /// The defaults.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            priority: Priority::Medium,
            max_identifier_len: DEFAULT_MAX_IDENTIFIER_LEN,
            connection: Connection::new(0, SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)),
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

    /// These options, with `connection` as the one each received instance names: the address
    /// the association was connected to, for example.
    #[must_use]
    pub const fn with_connection(mut self, connection: Connection) -> Self {
        self.connection = connection;
        self
    }
}

impl Default for GetOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// A C-GET sent by [`get`], the responses to come, and the instances it retrieves: what `get`
/// gives.
///
/// Its [`next`](Self::next) receives what the peer sends: each C-STORE request of a
/// sub-operation, which it gives to the [`StoreHandler`] and answers with the handler's response,
/// and each response to the C-GET, of which it gives the numbers of sub-operations of a Pending
/// one, Remaining, Completed, Failed and Warning, until the final response. After that it gives
/// `None`, and [`response`](Self::response) has the final response: Success, Warning, Cancel or
/// a Failure (PS3.4 Table C.4-3), with the numbers of the sub-operations performed in its
/// [`sub_operations`](CGetRsp::sub_operations), and [`failed_instances`](Self::failed_instances)
/// the SOP Instances that were not stored, if it says.
///
/// It borrows the association until it is dropped. Dropped before the final response, it leaves
/// what is still to come on the association, C-STORE requests too, which nothing answers then:
/// [`cancel`](Self::cancel), and read on to the end, to stop early.
#[derive(Debug)]
pub struct GetRun<'a, S, H> {
    association: &'a mut Association<S>,
    handler: &'a H,
    connection: Connection,
    context_id: u8,
    transfer_syntax: Uid,
    message_id: u16,
    max_identifier_len: usize,
    /// The storage SOP Classes this side proposed the SCP role for, and has not got.
    refused: Vec<Uid>,
    /// How many C-STORE requests were given to the handler.
    stored: usize,
    /// The final response, once it has come.
    response: Option<CGetRsp>,
    /// The Failed SOP Instance UID List of the final response.
    failed: Vec<Name>,
    /// Whether the run is over: the final response has come, or the association has ended.
    over: bool,
    /// Whether a C-CANCEL has been sent.
    cancelled: bool,
}

/// Asks the peer, the SCP, to send the instances `query` selects back on `association` by C-GET,
/// with the default [`GetOptions`], giving each to `handler`, and gives the run whose
/// [`next`](GetRun::next) receives them and the progress (PS3.4 §C.4.3.2.1, PS3.7 §9.1.3).
///
/// See [`get_with`].
///
/// # Errors
///
/// As [`get_with`].
pub async fn get<'a, S, H>(
    association: &'a mut Association<S>,
    query: &Query,
    handler: &'a H,
) -> Result<GetRun<'a, S, H>, GetError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
    H: StoreHandler,
{
    get_with(association, query, handler, &GetOptions::new()).await
}

/// Asks the peer, the SCP, to send the instances `query` selects back on `association` by C-GET,
/// as `options` say, giving each to `handler`, and gives the run whose [`next`](GetRun::next)
/// receives them and the progress (PS3.4 §C.4.3.2.1, PS3.7 §9.1.3).
///
/// The instances come by C-STORE sub-operations on the same association, each on a presentation
/// context of its SOP Class on which this side, the requestor, has the SCP role: the association
/// must have been requested with those contexts and roles (PS3.4 §C.5.3, PS3.7 Annex D.3.3.4),
/// as [`GetContexts`] makes them. The request is sent all the same where some or all of those
/// roles were not agreed: [`GetRun::refused_storage_sop_classes`] names the SOP Classes, whose
/// instances the SCP counts as failed.
///
/// The query has the Unique Keys of its level and of the levels above it (PS3.4 §C.4.3.2.1): a
/// single value for each level above, and one value, or a list of UIDs, for its level. It is sent
/// as it is.
///
/// The request is for the GET SOP Class of the query's model ([`get_sop_class`]), on the first
/// presentation context accepted for it in a transfer syntax this library encodes, in which this
/// side can be the SCU. It has the association's
/// [next Message ID](Association::next_message_id), and the query's Identifier
/// ([`Query::to_identifier`]) encoded in the context's transfer syntax.
///
/// [`get_sop_class`]: super::get_sop_class
///
/// # Errors
///
/// [`GetError::UnsupportedModel`], [`GetError::NotAccepted`], [`GetError::Query`] and
/// [`GetError::Encode`] before anything is sent; [`GetError::Association`] if the request could
/// not be sent.
///
/// # Cancel safety
///
/// Cancelled while the request is being sent, it leaves the association broken, as
/// [`Association::send`] does.
pub async fn get_with<'a, S, H>(
    association: &'a mut Association<S>,
    query: &Query,
    handler: &'a H,
    options: &GetOptions,
) -> Result<GetRun<'a, S, H>, GetError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
    H: StoreHandler,
{
    let model = query.model();
    let sop_class = get_sop_class(model).ok_or(GetError::UnsupportedModel(model))?;
    let requestor = association.is_requestor();
    let (context_id, transfer_syntax, syntax) = association
        .contexts()
        .iter()
        .filter(|context| is_scu_for(context, sop_class, requestor))
        .find_map(|context| {
            let syntax = TransferSyntax::from_uid(context.transfer_syntax.as_str())?;
            Some((context.id, context.transfer_syntax, syntax))
        })
        .ok_or(GetError::NotAccepted { sop_class })?;
    let identifier = query.to_identifier().map_err(GetError::Query)?;
    let identifier = identifier::encode(&identifier, syntax).map_err(GetError::Encode)?;
    let refused = refused_storage_sop_classes(association);
    let message_id = association.next_message_id();
    let request = CGetRq::new(message_id, sop_class, options.priority);
    association
        .send(context_id, &request.into(), Some(identifier.as_slice()))
        .await?;
    Ok(GetRun {
        association,
        handler,
        connection: options.connection,
        context_id,
        transfer_syntax,
        message_id,
        max_identifier_len: options.max_identifier_len,
        refused,
        stored: 0,
        response: None,
        failed: Vec::new(),
        over: false,
        cancelled: false,
    })
}

/// The Failed SOP Instance UID List of the Identifier of a final response, read from `data` in
/// `transfer_syntax`, of at most `max` bytes.
async fn read_failed_list(
    mut data: impl AsyncRead + Unpin,
    transfer_syntax: Uid,
    max: usize,
) -> Result<Vec<Name>, IdentifierError> {
    let bytes = identifier::read_bounded(&mut data, max).await?;
    let identifier = identifier::decode(&bytes, transfer_syntax, max)?;
    Ok(failed_list(&identifier))
}

/// The SOP Classes this side, the requestor of `association`, proposed the SCP role for, which no
/// accepted context gives it: the role was refused, or no context was accepted for the SOP Class.
/// Empty on an association this side accepted.
fn refused_storage_sop_classes<S>(association: &Association<S>) -> Vec<Uid> {
    if !association.is_requestor() {
        return Vec::new();
    }
    let mut refused = Vec::new();
    for selection in &association.proposal().user_information.roles {
        let Some(sop_class) = selection.sop_class.uid() else {
            continue;
        };
        let agreed = association
            .contexts()
            .iter()
            .any(|context| context.abstract_syntax == sop_class && context.requestor_roles.scp);
        if selection.roles.scp && !agreed && !refused.contains(&sop_class) {
            refused.push(sop_class);
        }
    }
    refused
}

impl<S, H> GetRun<'_, S, H>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
    H: StoreHandler,
{
    /// Receives what the peer sends until the next response: each C-STORE request on the way is
    /// given to the handler and answered; the response gives the numbers of sub-operations of a
    /// Pending one, Remaining, Completed, Failed and Warning, as the peer sent them (PS3.4
    /// §C.4.3.1.5 to §C.4.3.1.8); `None` once the final response has come, which
    /// [`response`](Self::response) then has, and ever after.
    ///
    /// A C-STORE request is given to the handler as a [`Received`], whose
    /// [`peer_ae_title`](Received::peer_ae_title) is the SCP's, the Called AE Title of the
    /// association, and answered with the handler's [`StoreResponse`](crate::storage::StoreResponse)
    /// as the [`Storage`](crate::storage::Storage) service answers it. One on a presentation
    /// context on which this side does not have the SCP role, or for another SOP Class than the
    /// context's, is refused with Refused: SOP Class not supported, 0122H (PS3.7 §C.5.6), and one
    /// with a faulty field with Processing failure, 0110H (PS3.7 §C.5.21), as an
    /// [`Scp`](crate::scp::Scp) refuses them, without the handler.
    ///
    /// A Pending response is given as it came: one that lacks a number has it `None`, and the
    /// data set of one that has any is skipped. The final response's Identifier is read for its
    /// Failed SOP Instance UID List, which [`failed_instances`](Self::failed_instances) gives.
    ///
    /// An error for a message that is not the next response of the run leaves the run going:
    /// the next call receives the next response. One for the end of the association, or for the
    /// final response, ends it.
    ///
    /// It waits as long as the association's
    /// [idle timeout](dcmkit_net::association::AssociationOptions::idle_timeout) allows, and has
    /// no timer of its own.
    ///
    /// # Errors
    ///
    /// [`GetError`]: an association that fails or that the peer ends, another message than a
    /// response to the request or a C-STORE request, a faulty response, or a final response whose
    /// Identifier cannot be had.
    ///
    /// # Cancel safety
    ///
    /// Cancelled while it waits for a message, nothing is lost. Cancelled while the handler
    /// stores an instance, or its response is sent, the association is left broken, or the
    /// request unanswered. Cancelled while it reads the Identifier of the final response, the run
    /// is over without it.
    pub async fn next(&mut self) -> Result<Option<SubOperations>, GetError> {
        loop {
            if self.over {
                return Ok(None);
            }
            let received = match self.association.receive().await {
                Ok(received) => received,
                Err(error) => {
                    self.over = true;
                    return Err(GetError::Association(error));
                }
            };
            let Message {
                context_id,
                command,
                set,
                data,
                ..
            } = match received {
                Inbound::Message(message) => message,
                Inbound::Released => {
                    self.over = true;
                    return Err(GetError::Released);
                }
                Inbound::Aborted(abort) => {
                    self.over = true;
                    return Err(GetError::Aborted(abort));
                }
                // `Received` may have more variants one day. Every one but a message is an end of
                // the association, which is what a new one would most likely be too.
                _ => {
                    self.over = true;
                    return Err(GetError::Association(AssociationError::Ended));
                }
            };
            match command {
                Ok(Command::CGetRsp(response))
                    if response.message_id_being_responded_to == self.message_id =>
                {
                    if response.status.class() == StatusClass::Pending {
                        // A Pending response has no Identifier (PS3.4 §C.4.3.1.3.2): one that has
                        // is skipped by the next call.
                        return Ok(Some(response.sub_operations));
                    }
                    self.over = true;
                    // Set before the Identifier is read: a run cancelled while it reads is over
                    // all the same.
                    self.response = Some(response.clone());
                    let Some(data) = data else {
                        return Ok(None);
                    };
                    let max = self.max_identifier_len;
                    return match read_failed_list(data, self.transfer_syntax, max).await {
                        Ok(failed) => {
                            self.failed = failed;
                            Ok(None)
                        }
                        Err(error) => Err(GetError::Identifier { response, error }),
                    };
                }
                Ok(Command::CGetRsp(response)) => {
                    return Err(GetError::MessageIdMismatch {
                        sent: self.message_id,
                        received: response.message_id_being_responded_to,
                    });
                }
                Ok(Command::CStoreRq(request)) => self.store(context_id, &set, request).await?,
                Ok(_) => return Err(self.unexpected(context_id, &set).await),
                // A faulty C-STORE request is refused, as an SCP refuses it.
                Err(_) if set.command_field() == CommandField::C_STORE_RQ => {
                    self.refuse(context_id, &set, Status::PROCESSING_FAILURE)
                        .await?;
                }
                Err(error) => return Err(self.faulty(context_id, &set, error).await),
            }
        }
    }

    /// The error for a message received on `context_id` with the command set `set` that is
    /// neither a response of the run nor a C-STORE request: a request is refused with
    /// Unrecognized operation, 0211H (PS3.7 §C.5.23), and the response of another command
    /// dropped.
    async fn unexpected(&mut self, context_id: u8, set: &CommandSet) -> GetError {
        let field = set.command_field();
        match self
            .refuse(context_id, set, Status::UNRECOGNIZED_OPERATION)
            .await
        {
            Ok(()) => GetError::Unexpected(field),
            Err(error) => error,
        }
    }

    /// The error for a faulty message received on `context_id` with the command set `set`, that
    /// is not a C-STORE request, with the fault `error`. It is a response of this run only if it
    /// says so: a C-GET-RSP to its Message ID (one that lacks the Message ID Being Responded To,
    /// which it must have, is taken for one).
    async fn faulty(&mut self, context_id: u8, set: &CommandSet, error: FieldError) -> GetError {
        if set.command_field() != CommandField::C_GET_RSP {
            return self.unexpected(context_id, set).await;
        }
        match set.message_id_being_responded_to() {
            Some(received) if received != self.message_id => GetError::MessageIdMismatch {
                sent: self.message_id,
                received,
            },
            _ => {
                if !is_pending(set) {
                    self.over = true;
                }
                GetError::Malformed(error)
            }
        }
    }

    /// Gives the C-STORE request `request`, received on `context_id` with the command set `set`,
    /// to the handler, and sends its response; or refuses it, if it is not one this side, the
    /// Storage SCP of the sub-operations, performs there.
    async fn store(
        &mut self,
        context_id: u8,
        set: &CommandSet,
        request: CStoreRq,
    ) -> Result<(), GetError> {
        let requestor = self.association.is_requestor();
        let context = self
            .association
            .contexts()
            .iter()
            .find(|context| context.id == context_id)
            .copied();
        // The peer invokes the C-STORE as the SCU of the SOP Class of the context, which this
        // side is the SCP of (PS3.7 Annex D.3.3.4), and for that SOP Class.
        let Some(context) = context.filter(|context| {
            can_invoke(context, !requestor)
                && request.sop_class.uid() == Some(context.abstract_syntax)
        }) else {
            return self
                .refuse(context_id, set, Status::SOP_CLASS_NOT_SUPPORTED)
                .await;
        };
        let facts = Facts::of(
            self.connection,
            self.association.proposal(),
            self.association.acceptance(),
            requestor,
        );
        let data = RequestData::new(&mut *self.association);
        let mut received = Received::new(facts, request, context.transfer_syntax, data);
        let answer = self.handler.store(&mut received).await;
        let request = received.into_request();
        self.stored += 1;
        let response = store_response(&request, answer);
        match self
            .association
            .send(context_id, &response.into(), None::<&[u8]>)
            .await
        {
            Ok(()) => Ok(()),
            // A detail that cannot be sent: nothing was sent, and Processing failure says what
            // went wrong (PS3.7 §C.5.21).
            Err(AssociationError::Command(_)) => {
                let failure = CStoreRsp::answering(&request, Status::PROCESSING_FAILURE);
                self.send(context_id, &failure.into()).await
            }
            Err(error) => {
                self.over = true;
                Err(GetError::Association(error))
            }
        }
    }

    /// Refuses the request whose command set is `set`, received on `context_id`, with `status`,
    /// if it has a response: not a C-CANCEL, nor one without a Message ID.
    async fn refuse(
        &mut self,
        context_id: u8,
        set: &CommandSet,
        status: Status,
    ) -> Result<(), GetError> {
        let Some(refusal) = set.refusal(status) else {
            return Ok(());
        };
        if let Err(error) = self
            .association
            .send_command_set(context_id, &refusal, None::<&[u8]>)
            .await
        {
            self.over = true;
            return Err(GetError::Association(error));
        }
        Ok(())
    }

    /// Sends `command` on `context_id`; an error ends the run.
    async fn send(&mut self, context_id: u8, command: &Command) -> Result<(), GetError> {
        if let Err(error) = self
            .association
            .send(context_id, command, None::<&[u8]>)
            .await
        {
            self.over = true;
            return Err(GetError::Association(error));
        }
        Ok(())
    }

    /// Asks the peer to cancel the operation: sends a C-CANCEL-GET request (PS3.4 §C.4.3.2.1,
    /// PS3.7 §9.3.3.3). Nothing is sent if the run is over, or a C-CANCEL has been sent already.
    ///
    /// What the peer sent before it took the C-CANCEL still comes, and [`next`](Self::next)
    /// goes on answering the C-STORE requests, giving the numbers of the Pending responses, then
    /// `None`: the final response, Cancel, FE00H, with the numbers of the sub-operations
    /// performed and, as Remaining, those not initiated, if the peer cancelled the operation, or
    /// another if it had ended before.
    ///
    /// # Errors
    ///
    /// [`GetError::Association`] if the request could not be sent.
    ///
    /// # Cancel safety
    ///
    /// Cancelled while the request is being sent, it leaves the association broken, as
    /// [`Association::send`] does.
    pub async fn cancel(&mut self) -> Result<(), GetError> {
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
}

impl<S, H> GetRun<'_, S, H> {
    /// The final response, once [`next`](Self::next) has received it: its status, Success,
    /// Warning, Cancel or a Failure (PS3.4 Table C.4-3), the numbers of the sub-operations
    /// performed, and the detail that explains a Failure.
    #[must_use]
    pub const fn response(&self) -> Option<&CGetRsp> {
        self.response.as_ref()
    }

    /// The SOP Instances whose sub-operations failed, from the Failed SOP Instance UID List
    /// (0008,0058) of the final response's Identifier (PS3.4 §C.4.3.1.3.2), as received: a
    /// malformed UID is kept as [`Name::Invalid`]. Empty before the final response, and for one
    /// without an Identifier.
    #[must_use]
    pub fn failed_instances(&self) -> &[Name] {
        &self.failed
    }

    /// The SOP Classes this side proposed the SCP role for, in the order of its SCP/SCU Role
    /// Selections, for which no presentation context accepted gives it that role: the peer refused
    /// the role, or the context (PS3.7 Annex D.3.3.4). The peer can send no instance of them on
    /// this association, and counts each as a failed sub-operation (PS3.4 §C.4.3.3.1). Empty if
    /// every role was agreed.
    #[must_use]
    pub fn refused_storage_sop_classes(&self) -> &[Uid] {
        &self.refused
    }

    /// How many C-STORE requests have been given to the handler so far.
    #[must_use]
    pub const fn received(&self) -> usize {
        self.stored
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

/// The presentation contexts and SCP/SCU Role Selections a C-GET SCU proposes in its association
/// request: one context for each GET SOP Class, and two for each Storage SOP Class whose
/// instances it is to receive, with one Role Selection for the SOP Class that gives it the SCP
/// role (PS3.4 §C.5.3, PS3.7 Annex D.3.3.4).
///
/// By default: the GET SOP Classes of the Patient Root and Study Root models, each in Explicit VR
/// Little Endian and Implicit VR Little Endian, and the 63 Storage SOP Classes of
/// [`DEFAULT_STORAGE_SOP_CLASSES`](Self::DEFAULT_STORAGE_SOP_CLASSES), each with two contexts:
/// one in Explicit VR Little Endian and Implicit VR Little Endian, one in Implicit VR Little Endian
/// only. 2 + 2 × 63 = 128 contexts, all an association can have.
///
/// The SCP accepts a context with one transfer syntax, the one it prefers of those proposed:
/// Explicit VR Little Endian, most likely, for the first context of a SOP Class (PS3.4 §C.5.3).
/// Many SCPs send an instance only in the transfer syntax it is stored in, and a sub-operation
/// without an appropriate presentation context fails (PS3.4 §C.4.3.3.1): the second context is
/// there for the instances stored in Implicit VR Little Endian, which then go as stored. (The
/// C-GET SCP of this library, [`Get`](super::Get), converts such an instance into Explicit VR
/// Little Endian where it has no context in its own, unless configured not to.) A compressed
/// instance, JPEG for example, needs a context of its own, which
/// [`with_storage_context`](Self::with_storage_context) adds, in place of some of the default SOP
/// Classes ([`with_storage_sop_classes`](Self::with_storage_sop_classes)) to stay within 128.
/// From an SCP that sends instances only as stored, an instance without a context accepted in its
/// transfer syntax fails, and an SCU that proposes one context for each SOP Class receives the
/// instances stored in Implicit VR Little Endian, or compressed, only where that is the transfer
/// syntax the SCP accepted.
///
/// An association has at most 128 presentation contexts (PS3.8 §9.3.2.2): more is
/// [`NegotiationEncodeError::TooManyContexts`].
///
/// ```
/// use dcmkit_core::Uid;
/// use dcmkit_dictionary::uids;
/// use dcmkit_parser::Implementation;
/// use dcmkit_services::query_retrieve::GetContexts;
///
/// let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
/// let jpeg = Uid::new(uids::JPEG_BASELINE8_BIT)?;
/// // The defaults fill the 128 contexts: CT alone, with JPEG Baseline too.
/// let contexts = GetContexts::new()
///     .with_storage_sop_classes([ct])
///     .with_storage_context(ct, [jpeg]);
/// # let identity = Implementation::LIBRARY;
/// let request = contexts.request("ARCHIVE".parse()?, "VIEWER".parse()?, identity)?;
/// assert_eq!(request.contexts.len(), 5);
/// assert_eq!(request.user_information.roles.len(), 1);
/// assert!(request.user_information.roles.iter().any(|role| role.roles.scp));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetContexts {
    /// The GET SOP Classes.
    get: Vec<Uid>,
    /// The transfer syntaxes of the contexts of the GET SOP Classes, and of the first context of
    /// each Storage SOP Class given without its own.
    transfer_syntaxes: Vec<Uid>,
    /// The contexts of the Storage SOP Classes.
    storage: Vec<(Uid, Vec<Uid>)>,
}

impl GetContexts {
    /// The Storage SOP Classes proposed by default: a hand-picked list of 63 common ones, none
    /// retired, whose two contexts each fill the 128 of an association with those of the two GET
    /// SOP Classes.
    ///
    /// CT, Enhanced and Legacy Converted Enhanced CT; MR, Enhanced MR and MR Color, Legacy
    /// Converted Enhanced MR, MR Spectroscopy; CR; Digital X-Ray, Mammography and Intra-Oral X-Ray
    /// for Presentation and for Processing (Intra-Oral for Presentation only), Breast
    /// Tomosynthesis; Ultrasound, Ultrasound Multi-frame, Enhanced US Volume; Nuclear Medicine;
    /// PET, Enhanced and Legacy Converted Enhanced PET; X-Ray Angiographic and Enhanced XA, X-Ray
    /// Radiofluoroscopic and Enhanced XRF, X-Ray 3D Angiographic; Secondary Capture and the four
    /// Multi-frame Secondary Captures; RT Image, Dose, Structure Set, Plan, Ion Plan and Beams
    /// Treatment Record; Basic Text, Enhanced, Comprehensive and Comprehensive 3D SR, X-Ray
    /// Radiation Dose SR; Key Object Selection; Grayscale and Color Softcopy Presentation State;
    /// Encapsulated PDF; VL Endoscopic, Microscopic, Photographic and Whole Slide
    /// Microscopy, Video Endoscopic and Photographic; Ophthalmic Photography 8 Bit and Ophthalmic
    /// Tomography; Segmentation and Surface Segmentation; Spatial Registration, Deformable Spatial
    /// Registration and Spatial Fiducials; Parametric Map; 12-lead and General ECG.
    pub const DEFAULT_STORAGE_SOP_CLASSES: &'static [Uid] = &[
        standard_uid(uids::CT_IMAGE_STORAGE),
        standard_uid(uids::ENHANCED_CT_IMAGE_STORAGE),
        standard_uid(uids::LEGACY_CONVERTED_ENHANCED_CT_IMAGE_STORAGE),
        standard_uid(uids::MR_IMAGE_STORAGE),
        standard_uid(uids::ENHANCED_MR_IMAGE_STORAGE),
        standard_uid(uids::ENHANCED_MR_COLOR_IMAGE_STORAGE),
        standard_uid(uids::LEGACY_CONVERTED_ENHANCED_MR_IMAGE_STORAGE),
        standard_uid(uids::MR_SPECTROSCOPY_STORAGE),
        standard_uid(uids::COMPUTED_RADIOGRAPHY_IMAGE_STORAGE),
        standard_uid(uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION),
        standard_uid(uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PROCESSING),
        standard_uid(uids::DIGITAL_MAMMOGRAPHY_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION),
        standard_uid(uids::DIGITAL_MAMMOGRAPHY_X_RAY_IMAGE_STORAGE_FOR_PROCESSING),
        standard_uid(uids::DIGITAL_INTRA_ORAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION),
        standard_uid(uids::BREAST_TOMOSYNTHESIS_IMAGE_STORAGE),
        standard_uid(uids::ULTRASOUND_IMAGE_STORAGE),
        standard_uid(uids::ULTRASOUND_MULTI_FRAME_IMAGE_STORAGE),
        standard_uid(uids::ENHANCED_US_VOLUME_STORAGE),
        standard_uid(uids::NUCLEAR_MEDICINE_IMAGE_STORAGE),
        standard_uid(uids::POSITRON_EMISSION_TOMOGRAPHY_IMAGE_STORAGE),
        standard_uid(uids::ENHANCED_PET_IMAGE_STORAGE),
        standard_uid(uids::LEGACY_CONVERTED_ENHANCED_PET_IMAGE_STORAGE),
        standard_uid(uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE),
        standard_uid(uids::ENHANCED_XA_IMAGE_STORAGE),
        standard_uid(uids::X_RAY_RADIOFLUOROSCOPIC_IMAGE_STORAGE),
        standard_uid(uids::ENHANCED_XRF_IMAGE_STORAGE),
        standard_uid(uids::X_RAY3D_ANGIOGRAPHIC_IMAGE_STORAGE),
        standard_uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
        standard_uid(uids::MULTI_FRAME_SINGLE_BIT_SECONDARY_CAPTURE_IMAGE_STORAGE),
        standard_uid(uids::MULTI_FRAME_GRAYSCALE_BYTE_SECONDARY_CAPTURE_IMAGE_STORAGE),
        standard_uid(uids::MULTI_FRAME_GRAYSCALE_WORD_SECONDARY_CAPTURE_IMAGE_STORAGE),
        standard_uid(uids::MULTI_FRAME_TRUE_COLOR_SECONDARY_CAPTURE_IMAGE_STORAGE),
        standard_uid(uids::RT_IMAGE_STORAGE),
        standard_uid(uids::RT_DOSE_STORAGE),
        standard_uid(uids::RT_STRUCTURE_SET_STORAGE),
        standard_uid(uids::RT_PLAN_STORAGE),
        standard_uid(uids::RT_ION_PLAN_STORAGE),
        standard_uid(uids::RT_BEAMS_TREATMENT_RECORD_STORAGE),
        standard_uid(uids::BASIC_TEXT_SR_STORAGE),
        standard_uid(uids::ENHANCED_SR_STORAGE),
        standard_uid(uids::COMPREHENSIVE_SR_STORAGE),
        standard_uid(uids::COMPREHENSIVE3DSR_STORAGE),
        standard_uid(uids::X_RAY_RADIATION_DOSE_SR_STORAGE),
        standard_uid(uids::KEY_OBJECT_SELECTION_DOCUMENT_STORAGE),
        standard_uid(uids::GRAYSCALE_SOFTCOPY_PRESENTATION_STATE_STORAGE),
        standard_uid(uids::COLOR_SOFTCOPY_PRESENTATION_STATE_STORAGE),
        standard_uid(uids::ENCAPSULATED_PDF_STORAGE),
        standard_uid(uids::VL_ENDOSCOPIC_IMAGE_STORAGE),
        standard_uid(uids::VL_MICROSCOPIC_IMAGE_STORAGE),
        standard_uid(uids::VL_PHOTOGRAPHIC_IMAGE_STORAGE),
        standard_uid(uids::VL_WHOLE_SLIDE_MICROSCOPY_IMAGE_STORAGE),
        standard_uid(uids::VIDEO_ENDOSCOPIC_IMAGE_STORAGE),
        standard_uid(uids::VIDEO_PHOTOGRAPHIC_IMAGE_STORAGE),
        standard_uid(uids::OPHTHALMIC_PHOTOGRAPHY8_BIT_IMAGE_STORAGE),
        standard_uid(uids::OPHTHALMIC_TOMOGRAPHY_IMAGE_STORAGE),
        standard_uid(uids::SEGMENTATION_STORAGE),
        standard_uid(uids::SURFACE_SEGMENTATION_STORAGE),
        standard_uid(uids::SPATIAL_REGISTRATION_STORAGE),
        standard_uid(uids::DEFORMABLE_SPATIAL_REGISTRATION_STORAGE),
        standard_uid(uids::SPATIAL_FIDUCIALS_STORAGE),
        standard_uid(uids::PARAMETRIC_MAP_STORAGE),
        standard_uid(uids::TWELVE_LEAD_ECG_WAVEFORM_STORAGE),
        standard_uid(uids::GENERAL_ECG_WAVEFORM_STORAGE),
    ];

    /// The defaults: the GET SOP Classes of both models, in Explicit VR Little Endian and
    /// Implicit VR Little Endian, and the
    /// [`DEFAULT_STORAGE_SOP_CLASSES`](Self::DEFAULT_STORAGE_SOP_CLASSES), each with a context in
    /// Explicit VR Little Endian and Implicit VR Little Endian and one in Implicit VR Little
    /// Endian only: 128 contexts.
    #[must_use]
    pub fn new() -> Self {
        Self {
            get: vec![PATIENT_ROOT_GET, STUDY_ROOT_GET],
            transfer_syntaxes: vec![
                standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN),
            ],
            storage: Vec::new(),
        }
        .with_storage_sop_classes(Self::DEFAULT_STORAGE_SOP_CLASSES.iter().copied())
    }

    /// These contexts, with the GET SOP Classes of `models` in place of those of both: one model
    /// saves a context. A model without a GET SOP Class here ([`get_sop_class`]) is left out.
    #[must_use]
    pub fn with_models(mut self, models: impl IntoIterator<Item = Model>) -> Self {
        self.get.clear();
        for sop_class in models.into_iter().filter_map(get_sop_class) {
            if !self.get.contains(&sop_class) {
                self.get.push(sop_class);
            }
        }
        self
    }

    /// These contexts, with two contexts for each of `sop_classes`, one in Explicit VR Little
    /// Endian and Implicit VR Little Endian, one in Implicit VR Little Endian only, in place of
    /// every Storage SOP Class context they had. The SCP accepts the first in Explicit VR Little
    /// Endian, most likely, and the second is there for the instances stored in Implicit VR
    /// Little Endian, which are sent as stored.
    #[must_use]
    pub fn with_storage_sop_classes(mut self, sop_classes: impl IntoIterator<Item = Uid>) -> Self {
        let implicit = standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
        self.storage.clear();
        for sop_class in sop_classes {
            self.storage
                .push((sop_class, self.transfer_syntaxes.clone()));
            self.storage.push((sop_class, vec![implicit]));
        }
        self
    }

    /// These contexts, with one more for `sop_class`, in `transfer_syntaxes`: a compressed
    /// transfer syntax for a SOP Class proposed already, or a SOP Class of its own, a private one
    /// for example. Its Role Selection is that of the SOP Class.
    #[must_use]
    pub fn with_storage_context(
        mut self,
        sop_class: Uid,
        transfer_syntaxes: impl IntoIterator<Item = Uid>,
    ) -> Self {
        self.storage
            .push((sop_class, transfer_syntaxes.into_iter().collect()));
        self
    }

    /// The Storage SOP Classes proposed, each once, in the order of their first context.
    #[must_use]
    pub fn storage_sop_classes(&self) -> Vec<Uid> {
        let mut sop_classes: Vec<Uid> = Vec::new();
        for (sop_class, _) in &self.storage {
            if !sop_classes.contains(sop_class) {
                sop_classes.push(*sop_class);
            }
        }
        sop_classes
    }

    /// The presentation contexts: those of the GET SOP Classes, then those of the Storage SOP
    /// Classes, numbered 1, 3, 5 and so on.
    ///
    /// # Errors
    ///
    /// [`NegotiationEncodeError::TooManyContexts`] for more than 128 (PS3.8 §9.3.2.2).
    pub fn contexts(&self) -> Result<Vec<ProposedContext>, NegotiationEncodeError> {
        let get = self
            .get
            .iter()
            .map(|sop_class| (*sop_class, self.transfer_syntaxes.clone()));
        ProposedContext::numbered(get.chain(self.storage.iter().cloned()))
    }

    /// The SCP/SCU Role Selections: one for each Storage SOP Class, with the SCP role and not the
    /// SCU role, which the C-GET does not need (PS3.4 §C.5.3).
    #[must_use]
    pub fn roles(&self) -> Vec<RoleSelection> {
        self.storage_sop_classes()
            .into_iter()
            .map(|sop_class| RoleSelection {
                sop_class: sop_class.into(),
                roles: Roles::SCP,
            })
            .collect()
    }

    /// An association request of `calling` to `called`, of the implementation `identity`, that
    /// proposes these [`contexts`](Self::contexts) and [`roles`](Self::roles).
    ///
    /// # Errors
    ///
    /// [`NegotiationEncodeError::TooManyContexts`] for more than 128 contexts.
    pub fn request(
        &self,
        called: AeTitle,
        calling: AeTitle,
        identity: Implementation,
    ) -> Result<AssociationRequest, NegotiationEncodeError> {
        let mut request = AssociationRequest::new(called, calling, identity, self.contexts()?);
        request.user_information.roles = self.roles();
        Ok(request)
    }
}

impl Default for GetContexts {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use dcmkit_core::Uid;
    use dcmkit_dictionary::{sop_class, uids};
    use dcmkit_net::negotiation::{NegotiationEncodeError, Roles};
    use dcmkit_query::Model;
    use proptest::prelude::*;

    use super::GetContexts;
    use crate::standard_uid;
    use crate::storage::registry_storage_sop_classes;

    #[test]
    fn the_default_storage_sop_classes_are_storage_ones_none_retired() {
        let defaults = GetContexts::DEFAULT_STORAGE_SOP_CLASSES;
        assert!(defaults.len() > 50);
        for (n, uid) in defaults.iter().enumerate() {
            let entry = sop_class(uid.as_str()).expect("registered");
            assert!(entry.is_storage_sop_class(), "{uid}");
            assert!(!entry.retired, "{uid}");
            assert!(!defaults[..n].contains(uid), "{uid} twice");
        }
    }

    // Covers: REQ-SVC-0005
    #[test]
    fn the_defaults_fit_in_an_association_with_the_scp_role_for_each_storage_sop_class() {
        let get = GetContexts::new();
        let contexts = get.contexts().expect("at most 128");
        // 2 GET contexts and 2 × 63 Storage ones: exactly the 128 there are.
        assert_eq!(GetContexts::DEFAULT_STORAGE_SOP_CLASSES.len(), 63);
        assert_eq!(contexts.len(), 128);
        let patient = standard_uid(uids::PATIENT_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_GET);
        let study = standard_uid(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_GET);
        assert_eq!(contexts[0].abstract_syntax, patient.into());
        assert_eq!(contexts[1].abstract_syntax, study.into());
        let explicit = standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let implicit = standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
        for context in &contexts[..2] {
            assert_eq!(
                context.transfer_syntaxes,
                [explicit.into(), implicit.into()]
            );
        }
        // Each Storage SOP Class: Explicit and Implicit VR Little Endian, then Implicit only, for
        // the instances stored in Implicit VR Little Endian.
        for (pair, uid) in contexts[2..]
            .chunks(2)
            .zip(GetContexts::DEFAULT_STORAGE_SOP_CLASSES)
        {
            assert_eq!(pair[0].abstract_syntax, (*uid).into());
            assert_eq!(pair[1].abstract_syntax, (*uid).into());
            assert_eq!(
                pair[0].transfer_syntaxes,
                [explicit.into(), implicit.into()]
            );
            assert_eq!(pair[1].transfer_syntaxes, [implicit.into()]);
        }
        let roles = get.roles();
        assert_eq!(roles.len(), GetContexts::DEFAULT_STORAGE_SOP_CLASSES.len());
        for (role, uid) in roles.iter().zip(GetContexts::DEFAULT_STORAGE_SOP_CLASSES) {
            assert_eq!(role.sop_class, (*uid).into());
            assert_eq!(role.roles, Roles::SCP);
        }
        // The GET SOP Classes have no Role Selection: the requestor is their SCU.
        assert!(!roles.iter().any(|role| role.sop_class == patient.into()));

        let one = get.clone().with_models([Model::StudyRoot]);
        assert_eq!(one.contexts().expect("fits").len(), contexts.len() - 1);
        // One context more than the defaults is one too many.
        let more = get.with_storage_context(explicit, [explicit]);
        assert_eq!(
            more.contexts(),
            Err(NegotiationEncodeError::TooManyContexts)
        );
    }

    // Covers: REQ-SVC-0005
    #[test]
    fn more_than_128_contexts_is_an_error() {
        // Every Storage SOP Class of the registry: well over 128.
        let all = registry_storage_sop_classes();
        assert!(all.len() > 126);
        let get = GetContexts::new().with_storage_sop_classes(all);
        assert_eq!(get.contexts(), Err(NegotiationEncodeError::TooManyContexts));
        let identity = dcmkit_parser::Implementation::LIBRARY;
        let request = get.request(
            "A".parse().expect("a title"),
            "B".parse().expect("a title"),
            identity,
        );
        assert_eq!(request, Err(NegotiationEncodeError::TooManyContexts));
    }

    #[test]
    fn an_added_context_shares_the_role_selection_of_its_sop_class() {
        let ct = standard_uid(uids::CT_IMAGE_STORAGE);
        let jpeg = standard_uid(uids::JPEG_BASELINE8_BIT);
        let get = GetContexts::new()
            .with_storage_sop_classes([ct])
            .with_storage_context(ct, [jpeg]);
        let contexts = get.contexts().expect("fits");
        assert_eq!(contexts.len(), 5);
        assert_eq!(contexts[4].transfer_syntaxes, [jpeg.into()]);
        assert_eq!(get.storage_sop_classes(), [ct]);
        assert_eq!(get.roles().len(), 1);
    }

    proptest! {
        // For any number of Storage SOP Classes, the contexts are those of the GET SOP Classes
        // and two for each, numbered 1, 3, 5 ..., as long as they fit in 128; and an error
        // beyond.
        #[test]
        fn the_contexts_fit_or_fail(count in 0_usize..200) {
            let sop_classes: Vec<Uid> = registry_storage_sop_classes()
                .into_iter()
                .cycle()
                .take(count)
                .collect();
            let get = GetContexts::new().with_storage_sop_classes(sop_classes);
            match get.contexts() {
                Ok(contexts) => {
                    prop_assert!(2 * count + 2 <= 128);
                    prop_assert_eq!(contexts.len(), 2 * count + 2);
                    for (n, context) in contexts.iter().enumerate() {
                        prop_assert_eq!(usize::from(context.id), 2 * n + 1);
                    }
                }
                Err(error) => {
                    prop_assert!(2 * count + 2 > 128);
                    prop_assert_eq!(error, NegotiationEncodeError::TooManyContexts);
                }
            }
        }
    }
}
