//! The Storage SOP Classes as SCU: C-STORE on an association, and the presentation contexts to
//! propose for it.

use std::collections::HashMap;
use std::io;

use crate::core::Uid;
use crate::net::association::{Association, AssociationError, Message, Received};
use crate::net::dimse::{CStoreRq, CStoreRsp, Command, CommandField, FieldError, Priority};
use crate::net::negotiation::{AeTitle, AgreedContext, ProposedContext};
use crate::net::pdu::Abort;
use crate::parser::{ParseError, TranscodeError};
use tokio::io::{AsyncRead, AsyncWrite};

use super::Instance;

/// [`ProposedContext::MAX_CONTEXTS`], the number of contexts in each batch of [`plan`] but the
/// last.
pub(in crate::services) const MAX_CONTEXTS: usize = ProposedContext::MAX_CONTEXTS;

/// Why [`store`] has no response.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// No presentation context was accepted on the association for the instance's SOP Class in
    /// its transfer syntax, in which this side can be the SCU. Nothing was sent; the association
    /// goes on. [`store`] never converts a data set into another transfer syntax. A
    /// [`StoreScu`](super::StoreScu) with a [`Transcoding`](super::Transcoding) does, and fails
    /// with this only for a copy whose `transfer_syntax` the peer accepted at first, and not on the
    /// association opened again for it; a C-GET SCP ([`Get`](crate::services::query_retrieve::Get))
    /// converts one between Explicit and Implicit VR Little Endian where it can, as its
    /// [`Conversion`](crate::services::query_retrieve::Conversion) says, and fails with this where
    /// it cannot.
    #[error("no presentation context was accepted for {sop_class} in {transfer_syntax}")]
    NotAccepted {
        /// The SOP Class of the instance.
        sop_class: Uid,
        /// The transfer syntax of its data set.
        transfer_syntax: Uid,
    },

    /// The instance's data set could not be opened: [`Instance::data`] failed, or, for one that a
    /// [`Transcoding`](super::Transcoding) converts, the file could not be read, or, for a data set
    /// a C-GET SCP converts into another transfer syntax, reading it whole failed, or the memory to
    /// read it into could not be allocated (an error of kind [`io::ErrorKind::OutOfMemory`]).
    /// Nothing was sent, and the association goes on. Reading it once it is being sent is
    /// [`AssociationError::Source`], which ends the association.
    #[error("cannot open the data set: {0}")]
    Open(#[source] io::Error),

    /// The instance's data set was to be converted into the transfer syntax `to`, that of the
    /// presentation context accepted for its SOP Class, and could not be: it does not decode in
    /// the transfer syntax it is stored in, or does not encode in `to`. Only a C-GET SCP
    /// ([`Get`](crate::services::query_retrieve::Get)) converts, between Explicit and Implicit VR
    /// Little Endian, as its [`Conversion`](crate::services::query_retrieve::Conversion) says.
    /// Nothing was sent, and the association goes on.
    #[error("cannot convert the data set into {to}: {source}")]
    Convert {
        /// The transfer syntax it was to be sent in.
        to: Uid,
        /// Why it could not be.
        #[source]
        source: ConvertError,
    },

    /// The association failed, or the request could not be sent, or its data set could not be
    /// read while it was sent ([`AssociationError::Source`]): [`AssociationError`] says whether
    /// the association is over.
    #[error(transparent)]
    Association(#[from] AssociationError),

    /// The peer released the association before it responded. The association is over.
    #[error("the peer released the association before it responded")]
    Released,

    /// The peer aborted the association before it responded, with this A-ABORT PDU. The
    /// association is over.
    #[error("the peer aborted the association before it responded: {0:?}")]
    Aborted(Abort),

    /// The peer sent another message than the C-STORE-RSP: a request of its own, or the response
    /// of another command, well-formed or not. It has been dropped, with its data set; the
    /// association goes on, but the response to the request may still come, and be taken for that
    /// of the next one: see [`store`].
    #[error("the peer sent a {0} in place of the C-STORE-RSP")]
    Unexpected(CommandField),

    /// The peer sent a C-STORE-RSP to another Message ID than that of the request, well-formed or
    /// not. The association goes on, but the responses may be out of step: see [`store`].
    #[error("the peer responded to Message ID {received}, not to the request's {sent}")]
    MessageIdMismatch {
        /// The Message ID of the request.
        sent: u16,
        /// The Message ID Being Responded To of the response.
        received: u16,
    },

    /// The peer responded to the request with a C-STORE-RSP that has a faulty field, such as one
    /// without a Status, or with a data set (PS3.7 §9.3.1.2). It has been dropped, with its data
    /// set; the association goes on, in step: it was the response to this request. A faulty
    /// message that is not a C-STORE-RSP to its Message ID is [`Unexpected`](Self::Unexpected)
    /// or [`MessageIdMismatch`](Self::MessageIdMismatch).
    #[error("the peer sent a faulty message in place of the C-STORE-RSP: {0}")]
    Malformed(#[source] FieldError),
}

/// Why the data set of an instance could not be converted into another transfer syntax:
/// [`StoreError::Convert`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConvertError {
    /// It does not decode as a data set in the transfer syntax it is stored in (PS3.5 §7). It is
    /// decoded as the data set of a Part-10 file whose File Meta Information names that transfer
    /// syntax, and the byte offsets of the error are in that file: those in the data set, plus
    /// what comes before it. That is the 128-byte File Preamble, the 4-byte `DICM` prefix, the
    /// 12-byte File Meta Information Group Length (0002,0000), and the 8-byte header of Transfer
    /// Syntax UID (0002,0010) with its UID padded to an even length: 172 bytes for Explicit VR
    /// Little Endian, 170 for Implicit VR Little Endian, the two a data set is converted from.
    /// Subtract it for the offset in the data set.
    #[error("the data set does not decode in its transfer syntax: {0}")]
    Decode(#[source] ParseError),

    /// It decodes, but cannot be encoded in the other transfer syntax: a sequence Implicit VR
    /// cannot carry, or a Private Creator too long for its 16-bit length in Explicit VR, for example
    /// ([`transcode_dataset`](crate::parser::transcode_dataset)). Another value too long for that
    /// length is no such case: it is sent with VR UN (PS3.5 §6.2.2).
    #[error("the data set cannot be encoded: {0}")]
    Encode(#[source] TranscodeError),
}

impl StoreError {
    /// Whether this error came before a C-STORE request was sent: no context to send it on, a
    /// data set that could not be opened or converted. Nothing was sent then.
    pub(in crate::services) const fn before_request(&self) -> bool {
        matches!(
            self,
            Self::NotAccepted { .. } | Self::Open(_) | Self::Convert { .. }
        )
    }

    /// Whether the responses on the association may be out of step with the requests after this
    /// error: the peer sent another message in place of the response, which may still come.
    pub(in crate::services) const fn out_of_step(&self) -> bool {
        matches!(self, Self::Unexpected(_) | Self::MessageIdMismatch { .. })
    }

    /// Whether the association is over with this error.
    pub(in crate::services) const fn ends_association(&self) -> bool {
        match self {
            Self::NotAccepted { .. }
            | Self::Open(_)
            | Self::Convert { .. }
            | Self::Unexpected(_)
            | Self::MessageIdMismatch { .. }
            | Self::Malformed(_) => false,
            Self::Association(error) => !matches!(
                error,
                AssociationError::ContextNotAccepted { .. }
                    | AssociationError::DataSetMismatch { .. }
                    | AssociationError::Command(_)
            ),
            Self::Released | Self::Aborted(_) => true,
        }
    }
}

/// Sends `instance` by C-STORE on `association`, with `priority`, and returns the peer's
/// response (PS3.4 Annex B, PS3.7 §9.1.1).
///
/// The request goes on the first presentation context accepted for the instance's SOP Class in
/// exactly the transfer syntax of its data set, in which this side can be the SCU: the
/// requestor by default, the acceptor if the peer has taken the SCP role (PS3.7 Annex D.3.3.4).
/// Its Affected SOP Class and Instance UIDs are the instance's, and it has the association's
/// [next Message ID](Association::next_message_id). The data set is sent as it is encoded,
/// byte for byte (REQ-SVC-0007), read from [`Instance::data`] one PDU at a time, as the peer
/// takes it: it is never held whole.
///
/// Where no such context was accepted, nothing is sent: the data set is never converted into
/// another transfer syntax here ([`StoreError::NotAccepted`]); a
/// [`StoreScu`](super::StoreScu) with a [`Transcoding`](super::Transcoding) does that. The response
/// is returned whatever its status: [`CStoreRsp::status`] says whether the instance was stored,
/// Success, Warning, or Failure (PS3.4 Table B.2-1).
///
/// After [`StoreError::Unexpected`] or [`StoreError::MessageIdMismatch`] the association goes on,
/// but the peer's response to this request may still come, and would then be received in place
/// of the response to the next one: the responses may be out of step with the requests. A caller
/// should usually end the association then, as [`StoreScu`](super::StoreScu)'s run does, which
/// aborts it.
///
/// It waits for the response as long as the association's
/// [idle timeout](crate::net::association::AssociationOptions::idle_timeout) allows, and has no
/// timer of its own. What to do with the association afterwards, whatever the result, is the
/// caller's: it is not aborted here.
///
/// # Errors
///
/// [`StoreError`]: no context to send the instance on, a data set that cannot be opened, an
/// association that fails or that the peer ends, or another message than the response. Each
/// variant says whether the association goes on.
///
/// # Cancel safety
///
/// Cancelled while the request is being sent, it leaves the association broken, as
/// [`Association::send`] does. Cancelled while it waits for the response, the response is left
/// for the next [`Association::receive`].
pub async fn store<S>(
    association: &mut Association<S>,
    instance: &Instance,
    priority: Priority,
) -> Result<CStoreRsp, StoreError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    store_for(association, instance, priority, None).await
}

/// [`store`], as a sub-operation of the C-MOVE of `originator` if there is one.
pub(in crate::services) async fn store_for<S>(
    association: &mut Association<S>,
    instance: &Instance,
    priority: Priority,
    originator: Option<MoveOriginator>,
) -> Result<CStoreRsp, StoreError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let context_id = context_for(association, instance).ok_or(StoreError::NotAccepted {
        sop_class: instance.sop_class(),
        transfer_syntax: instance.transfer_syntax(),
    })?;
    let data = instance.data().await.map_err(StoreError::Open)?;
    let request = instance.request(association.next_message_id(), priority);
    send(association, context_id, request, data, originator).await
}

/// The C-MOVE operation a C-STORE is a sub-operation of, as its request names it: Move
/// Originator Application Entity Title (0000,1030) and Move Originator Message ID (0000,1031)
/// (PS3.7 §9.3.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::services) struct MoveOriginator {
    /// The AE title of the C-MOVE's SCU.
    pub(in crate::services) ae_title: AeTitle,
    /// The Message ID of its C-MOVE-RQ.
    pub(in crate::services) message_id: u16,
}

/// The ID of the first presentation context of `association` on which `instance` can be sent.
pub(in crate::services) fn context_for<S>(
    association: &Association<S>,
    instance: &Instance,
) -> Option<u8> {
    context_in(
        association,
        instance.sop_class(),
        instance.transfer_syntax(),
    )
}

/// The ID of the first presentation context of `association` on which an instance of `sop_class`
/// whose data set is in `transfer_syntax` can be sent.
pub(in crate::services) fn context_in<S>(
    association: &Association<S>,
    sop_class: Uid,
    transfer_syntax: Uid,
) -> Option<u8> {
    let requestor = association.is_requestor();
    association
        .contexts()
        .iter()
        .find(|context| is_scu_for(context, sop_class, transfer_syntax, requestor))
        .map(|context| context.id)
}

/// Sends the C-STORE `request`, whose Message ID is the association's next, with its data set read
/// from `data`, on `context_id`, as a sub-operation of the C-MOVE of `originator` if there is one,
/// and receives the response.
pub(in crate::services) async fn send<S>(
    association: &mut Association<S>,
    context_id: u8,
    mut request: CStoreRq,
    data: impl AsyncRead + Unpin,
    originator: Option<MoveOriginator>,
) -> Result<CStoreRsp, StoreError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let message_id = request.message_id;
    if let Some(originator) = originator {
        request.move_originator_ae_title = Some(originator.ae_title);
        request.move_originator_message_id = Some(originator.message_id);
    }
    association
        .send(context_id, &request.into(), Some(data))
        .await?;
    // Taken apart in a `let`: the data set, if one came, is dropped here, and skipped by the next
    // call on the association.
    let Message { command, set, .. } = match association.receive().await? {
        Received::Message(message) => message,
        Received::Released => return Err(StoreError::Released),
        Received::Aborted(abort) => return Err(StoreError::Aborted(abort)),
    };
    match command {
        Ok(Command::CStoreRsp(response))
            if response.message_id_being_responded_to == message_id =>
        {
            Ok(response)
        }
        Ok(Command::CStoreRsp(response)) => Err(StoreError::MessageIdMismatch {
            sent: message_id,
            received: response.message_id_being_responded_to,
        }),
        Ok(_) => Err(StoreError::Unexpected(set.command_field())),
        // A faulty message is the response to this request only if it says so: a C-STORE-RSP
        // to its Message ID. Then the response is consumed, and the association stays in step
        // (one that lacks the Message ID Being Responded To, which it must have, is taken for
        // it). Any other may leave the response still to come, as a well-formed one does.
        Err(error) => match set.message_id_being_responded_to() {
            _ if set.command_field() != CommandField::C_STORE_RSP => {
                Err(StoreError::Unexpected(set.command_field()))
            }
            Some(received) if received != message_id => Err(StoreError::MessageIdMismatch {
                sent: message_id,
                received,
            }),
            _ => Err(StoreError::Malformed(error)),
        },
    }
}

/// Whether this side, the requestor or not, can send an instance of `sop_class` whose data set is
/// in `transfer_syntax` on `context`: it is for that SOP Class, in exactly that transfer syntax,
/// and this side can be the SCU of it.
fn is_scu_for(
    context: &AgreedContext,
    sop_class: Uid,
    transfer_syntax: Uid,
    requestor: bool,
) -> bool {
    let roles = context.requestor_roles;
    // The acceptor is SCU where the requestor is SCP, and SCP where it is SCU (PS3.7 Annex
    // D.3.3.4).
    let scu = if requestor { roles.scu } else { roles.scp };
    scu && context.abstract_syntax == sop_class && context.transfer_syntax == transfer_syntax
}

/// The presentation contexts to propose for sending `instances`, one association's at a time: one
/// context for each distinct pair of SOP Class and transfer syntax, in the order the instances
/// first have it, which proposes exactly that one transfer syntax, as the data set is sent in
/// the transfer syntax it is encoded in, and in no other.
///
/// An association can have at most 128 presentation contexts, whose IDs are the odd integers
/// from 1 to 255 (PS3.8 §9.3.2.2), so the contexts are split into as many associations as they
/// need, 128 to each but the last, each numbered 1, 3, 5 and so on. None for no instances.
///
/// This is for sending the instances unchanged. A [`StoreScu`](super::StoreScu) with a
/// [`Transcoding`](super::Transcoding) proposes more, and splits them otherwise.
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::dictionary::uids;
/// use dcmkit::services::storage::{Instance, propose};
///
/// let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
/// let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
/// let mut instances = Vec::new();
/// for n in 1..=3 {
///     let sop_instance = Uid::new(&format!("1.2.826.0.1.3680043.9.9999.{n}"))?;
///     instances.push(Instance::from_encoded(ct, sop_instance, explicit, vec![0; 8])?);
/// }
///
/// let associations = propose(&instances);
/// assert_eq!(associations.len(), 1);
/// let [context] = &associations[0][..] else { panic!("one context") };
/// assert_eq!(context.id, 1);
/// assert_eq!(context.transfer_syntaxes, [explicit.into()]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use]
pub fn propose<'a>(instances: impl IntoIterator<Item = &'a Instance>) -> Vec<Vec<ProposedContext>> {
    plan(instances)
        .into_iter()
        .map(|batch| batch.contexts)
        .collect()
}

/// The instances one association sends, and the presentation contexts it proposes for them.
#[derive(Debug)]
pub(in crate::services) struct Batch {
    /// The contexts, numbered 1, 3, 5 and so on.
    pub(in crate::services) contexts: Vec<ProposedContext>,
    /// The positions of the instances in the order they were given.
    pub(in crate::services) instances: Vec<usize>,
}

/// The associations that send `instances`, as [`propose`] has their contexts: each instance goes
/// with the one that has the context for its SOP Class and transfer syntax, in the order given.
pub(in crate::services) fn plan<'a>(
    instances: impl IntoIterator<Item = &'a Instance>,
) -> Vec<Batch> {
    // The distinct pairs of SOP Class and transfer syntax, in the order first met, and the
    // position of each among them.
    let mut pairs = Vec::new();
    let mut positions = HashMap::new();
    // The batch of each instance: the one its pair's position falls in, as every batch of
    // contexts but the last is full.
    let batch_of: Vec<usize> = instances
        .into_iter()
        .map(|instance| {
            let pair = (instance.sop_class(), instance.transfer_syntax());
            let position = *positions.entry(pair).or_insert_with(|| {
                pairs.push(pair);
                pairs.len() - 1
            });
            position / MAX_CONTEXTS
        })
        .collect();
    let contexts = pairs
        .into_iter()
        .map(|(sop_class, transfer_syntax)| (sop_class, [transfer_syntax]));
    let mut batches: Vec<Batch> = ProposedContext::batched(contexts)
        .into_iter()
        .map(|contexts| Batch {
            contexts,
            instances: Vec::new(),
        })
        .collect();
    for (index, batch) in batch_of.into_iter().enumerate() {
        if let Some(batch) = batches.get_mut(batch) {
            batch.instances.push(index);
        }
    }
    batches
}
