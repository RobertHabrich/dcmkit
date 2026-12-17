//! The Verification SOP Class as SCU.

use dcmkit_net::association::{Association, AssociationError, Message, Received};
use dcmkit_net::dimse::{CEchoRq, CEchoRsp, Command, CommandField, FieldError};
use dcmkit_net::negotiation::AgreedContext;
use dcmkit_net::pdu::Abort;
use tokio::io::{AsyncRead, AsyncWrite};

use super::VERIFICATION;

/// Why [`echo`] has no response.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EchoError {
    /// No presentation context for the Verification SOP Class was accepted on the association
    /// in which this side can be its SCU. Nothing was sent, and the association goes on.
    #[error("no presentation context for the Verification SOP Class was accepted")]
    NotAccepted,

    /// The association failed, or the request could not be sent: [`AssociationError`] says
    /// whether the association is over.
    #[error(transparent)]
    Association(#[from] AssociationError),

    /// The peer released the association before it responded. The association is over.
    #[error("the peer released the association before it responded")]
    Released,

    /// The peer aborted the association before it responded, with this A-ABORT PDU. The
    /// association is over.
    #[error("the peer aborted the association before it responded: {0:?}")]
    Aborted(Abort),

    /// The peer sent another message than a C-ECHO-RSP: a request of its own, or the response
    /// of another command. It has been dropped, with its data set; the association goes on.
    #[error("the peer sent a {0} in place of the C-ECHO-RSP")]
    Unexpected(CommandField),

    /// The peer sent a C-ECHO-RSP to another Message ID than that of the request. The
    /// association goes on.
    #[error("the peer responded to Message ID {received}, not to the request's {sent}")]
    MessageIdMismatch {
        /// The Message ID of the request.
        sent: u16,
        /// The Message ID Being Responded To of the response.
        received: u16,
    },

    /// The peer sent a message with a faulty field, such as a C-ECHO-RSP without a Status, or
    /// with a data set (PS3.7 §9.3.5.2). It has been dropped, with its data set; the association
    /// goes on.
    #[error("the peer sent a faulty message in place of the C-ECHO-RSP: {0}")]
    Malformed(#[source] FieldError),
}

/// Sends a C-ECHO request on `association`, and returns the peer's response (PS3.4 Annex A,
/// PS3.7 §9.3.5).
///
/// The request goes on the first presentation context accepted for the Verification SOP Class
/// in which this side can be the SCU: the requestor by default, the acceptor if the peer has
/// taken the SCP role (PS3.7 Annex D.3.3.4). It has the association's
/// [next Message ID](Association::next_message_id). The response is returned whatever its
/// status: [`CEchoRsp::status`] says whether the peer verified the communication.
///
/// It waits for the response as long as the association's
/// [idle timeout](dcmkit_net::association::AssociationOptions::idle_timeout) allows, and has no
/// timer of its own. What to do with the association afterwards, whatever the result, is the
/// caller's: it is not aborted here.
///
/// # Errors
///
/// [`EchoError`]: no context to send the request on, an association that fails or that the peer
/// ends, or another message than the response.
///
/// # Cancel safety
///
/// Cancelled while the request is being sent, it leaves the association broken, as
/// [`Association::send`] does. Cancelled while it waits for the response, the response is left
/// for the next [`Association::receive`].
pub async fn echo<S>(association: &mut Association<S>) -> Result<CEchoRsp, EchoError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let requestor = association.is_requestor();
    let context_id = association
        .contexts()
        .iter()
        .find(|context| is_scu_of_verification(context, requestor))
        .map(|context| context.id)
        .ok_or(EchoError::NotAccepted)?;
    let message_id = association.next_message_id();
    let request = CEchoRq::new(message_id, VERIFICATION);
    association
        .send(context_id, &request.into(), None::<&[u8]>)
        .await?;
    // Taken apart in a `let`: the data set, if one came, is dropped here, and skipped by the next
    // call on the association.
    let Message { command, set, .. } = match association.receive().await? {
        Received::Message(message) => message,
        Received::Released => return Err(EchoError::Released),
        Received::Aborted(abort) => return Err(EchoError::Aborted(abort)),
        // `Received` may have more variants one day. Every one but a message is an end of the
        // association, which is what a new one would most likely be too.
        _ => return Err(EchoError::Association(AssociationError::Ended)),
    };
    match command {
        Ok(Command::CEchoRsp(response)) if response.message_id_being_responded_to == message_id => {
            Ok(response)
        }
        Ok(Command::CEchoRsp(response)) => Err(EchoError::MessageIdMismatch {
            sent: message_id,
            received: response.message_id_being_responded_to,
        }),
        Ok(_) => Err(EchoError::Unexpected(set.command_field())),
        Err(error) => Err(EchoError::Malformed(error)),
    }
}

/// Whether this side, the requestor or not, can be the SCU of the Verification SOP Class on
/// `context`.
fn is_scu_of_verification(context: &AgreedContext, requestor: bool) -> bool {
    let roles = context.requestor_roles;
    // The acceptor is SCU where the requestor is SCP, and SCP where it is SCU (PS3.7 Annex
    // D.3.3.4).
    context.abstract_syntax == VERIFICATION && if requestor { roles.scu } else { roles.scp }
}
