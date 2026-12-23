//! The proposal of an association-requestor.

use std::num::NonZeroU32;

use crate::core::Uid;
use crate::parser::Implementation;

use super::read::{Context, ContextIds, VariableItems, request_user_information};
use super::write::{self, UserData};
use super::{
    AeTitle, AsynchronousOperations, CommonExtendedNegotiation, DEFAULT_MAXIMUM_LENGTH,
    DICOM_APPLICATION_CONTEXT, ExtendedNegotiation, ImplementationIdentity, Name,
    NegotiationEncodeError, NegotiationError, RoleSelection, UserIdentity, item_type,
};
use crate::net::pdu::{AssociateRq, PROTOCOL_VERSION, PduType, RawItem};

/// A request for an association: the content of an A-ASSOCIATE-RQ PDU (PS3.8 §9.3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AssociationRequest {
    /// The application entity the request is for.
    pub called_ae_title: AeTitle,
    /// The application entity that makes the request.
    pub calling_ae_title: AeTitle,
    /// The application context. A received request always has DICOM's, `1.2.840.10008.3.1.1.1`:
    /// [`from_pdu`](Self::from_pdu) refuses any other.
    pub application_context: Uid,
    /// The presentation contexts proposed.
    pub contexts: Vec<ProposedContext>,
    /// The User Information.
    pub user_information: UserInformationRq,
    /// Items of unrecognized types. They are sent too, if the standard does not define their
    /// type.
    pub unknown: Vec<RawItem>,
}

/// A presentation context of a request (PS3.8 §9.3.2.2): an abstract syntax, usually a SOP Class,
/// and the transfer syntaxes it could be used with.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProposedContext {
    /// The Presentation-context-ID: odd, and different from that of every other context.
    pub id: u8,
    /// What the context is for.
    pub abstract_syntax: Name,
    /// The encodings the requestor offers. Their order has no meaning.
    pub transfer_syntaxes: Vec<Name>,
    /// Sub-items of unrecognized types. They are sent too, if the standard does not define their
    /// type.
    pub unknown: Vec<RawItem>,
}

/// The User Information of a request (PS3.8 §9.3.2.3, PS3.7 Annex D.3.3).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UserInformationRq {
    /// The longest P-DATA-TF PDU the requestor receives, as its PDU-length counts (PS3.8 Annex
    /// D.1). `None` is sent as 0, and means that there is no maximum.
    ///
    /// Default:
    /// [`PduLimits::DEFAULT_MAX_DATA_LEN`](crate::net::pdu::PduLimits::DEFAULT_MAX_DATA_LEN).
    /// Received PDUs are measured with [`PduLimits::max_data_len`](crate::net::pdu::PduLimits),
    /// which should not be less than what is announced here.
    pub maximum_length: Option<NonZeroU32>,
    /// The implementation that makes the request.
    pub implementation: ImplementationIdentity,
    /// The Asynchronous Operations Window offered; `None` is one operation at a time.
    pub asynchronous_operations: Option<AsynchronousOperations>,
    /// The roles proposed, at most one selection for each SOP Class. For a SOP Class without one
    /// the requestor is SCU.
    pub roles: Vec<RoleSelection>,
    /// SOP Class Extended Negotiations, at most one for each SOP Class.
    pub extended: Vec<ExtendedNegotiation>,
    /// SOP Class Common Extended Negotiations, at most one for each SOP Class.
    pub common_extended: Vec<CommonExtendedNegotiation>,
    /// The identity of the user.
    pub user_identity: Option<UserIdentity>,
    /// Sub-items of unrecognized types. They are sent too, if the standard does not define their
    /// type.
    pub unknown: Vec<RawItem>,
}

impl ProposedContext {
    /// The most presentation contexts an association has: one for each odd ID from 1 to 255
    /// (PS3.8 §9.3.2.2).
    pub const MAX_CONTEXTS: usize = 128;

    /// A context with its ID, which [`AssociationRequest::to_pdu`] checks.
    #[must_use]
    pub fn new(
        id: u8,
        abstract_syntax: Uid,
        transfer_syntaxes: impl IntoIterator<Item = Uid>,
    ) -> Self {
        Self {
            id,
            abstract_syntax: abstract_syntax.into(),
            transfer_syntaxes: transfer_syntaxes.into_iter().map(Name::from).collect(),
            unknown: Vec::new(),
        }
    }

    /// Contexts with the IDs 1, 3, 5 and so on, each from an abstract syntax and its transfer
    /// syntaxes.
    ///
    /// # Errors
    ///
    /// [`NegotiationEncodeError::TooManyContexts`] for more than
    /// [`MAX_CONTEXTS`](Self::MAX_CONTEXTS), as there are no more IDs.
    pub fn numbered<T>(
        contexts: impl IntoIterator<Item = (Uid, T)>,
    ) -> Result<Vec<Self>, NegotiationEncodeError>
    where
        T: IntoIterator<Item = Uid>,
    {
        let mut ids = (1..=u8::MAX).step_by(2);
        contexts
            .into_iter()
            .map(|(abstract_syntax, transfer_syntaxes)| {
                let id = ids.next().ok_or(NegotiationEncodeError::TooManyContexts)?;
                Ok(Self::new(id, abstract_syntax, transfer_syntaxes))
            })
            .collect()
    }

    /// Contexts for as many associations as they need: in batches of at most
    /// [`MAX_CONTEXTS`](Self::MAX_CONTEXTS), one for each association, each from an abstract
    /// syntax and its transfer syntaxes, in the order given.
    ///
    /// An association can have at most 128 presentation contexts, whose IDs are the odd integers
    /// from 1 to 255 (PS3.8 §9.3.2.2), so every batch but the last has 128, and each is numbered
    /// 1, 3, 5 and so on, as [`numbered`](Self::numbered) numbers one. Nothing is merged or left
    /// out: a context given twice is in the batches twice. No contexts give no batches.
    ///
    /// ```
    /// use dcmkit::core::Uid;
    /// use dcmkit::dictionary::uids;
    /// use dcmkit::net::negotiation::ProposedContext;
    ///
    /// let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
    /// let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
    /// let batches = ProposedContext::batched((0..200).map(|_| (ct, [explicit])));
    /// assert_eq!(batches.len(), 2);
    /// assert_eq!((batches[0].len(), batches[1].len()), (128, 72));
    /// assert_eq!((batches[1][0].id, batches[1][71].id), (1, 143));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn batched<T>(contexts: impl IntoIterator<Item = (Uid, T)>) -> Vec<Vec<Self>>
    where
        T: IntoIterator<Item = Uid>,
    {
        let mut batches: Vec<Vec<Self>> = Vec::new();
        for (abstract_syntax, transfer_syntaxes) in contexts {
            if batches
                .last()
                .is_none_or(|batch| batch.len() == Self::MAX_CONTEXTS)
            {
                batches.push(Vec::new());
            }
            if let Some(batch) = batches.last_mut() {
                // 2 × 127 + 1 = 255 at most, which fits.
                let id = u8::try_from(2 * batch.len() + 1).unwrap_or(u8::MAX);
                batch.push(Self::new(id, abstract_syntax, transfer_syntaxes));
            }
        }
        batches
    }

    /// Whether `name` is a well-formed transfer syntax that this context proposes.
    pub(super) fn proposes(&self, name: &Name) -> bool {
        name.uid().is_some() && self.transfer_syntaxes.contains(name)
    }
}

impl AssociationRequest {
    /// A request of the application entity `calling` to `called`, for DICOM's application
    /// context.
    ///
    /// `implementation` is the identity of the application, which has no default (PS3.7 Annex
    /// D.3.3.2). Everything optional is left out, and the Maximum Length is
    /// [`PduLimits::DEFAULT_MAX_DATA_LEN`](crate::net::pdu::PduLimits::DEFAULT_MAX_DATA_LEN).
    #[must_use]
    pub fn new(
        called: AeTitle,
        calling: AeTitle,
        implementation: Implementation,
        contexts: Vec<ProposedContext>,
    ) -> Self {
        Self {
            called_ae_title: called,
            calling_ae_title: calling,
            application_context: DICOM_APPLICATION_CONTEXT,
            contexts,
            user_information: UserInformationRq {
                maximum_length: DEFAULT_MAXIMUM_LENGTH,
                implementation: implementation.into(),
                asynchronous_operations: None,
                roles: Vec::new(),
                extended: Vec::new(),
                common_extended: Vec::new(),
                user_identity: None,
                unknown: Vec::new(),
            },
            unknown: Vec::new(),
        }
    }

    /// The request in a PDU.
    ///
    /// # Errors
    ///
    /// [`NegotiationError`] for the first fault, whose [`reply`](NegotiationError::reply) is the
    /// answer to send. The order is that in which one fault can hide another: the protocol
    /// version, which items there are, the application context, what is in the items, and last
    /// the titles. So a request is only rejected for a title if it is otherwise well-formed.
    pub fn from_pdu(pdu: &AssociateRq) -> Result<Self, NegotiationError> {
        if pdu.protocol_version & PROTOCOL_VERSION == 0 {
            return Err(NegotiationError::ProtocolVersion {
                pdu_type: PduType::AssociateRq,
                version: pdu.protocol_version,
            });
        }
        let items = VariableItems::read(&pdu.items, item_type::PROPOSED_CONTEXT)?;
        // What the User Information means depends on the application context (PS3.8 §7.1.1.6).
        let name = items.application_context.name();
        if name.uid() != Some(DICOM_APPLICATION_CONTEXT) {
            return Err(NegotiationError::ApplicationContext {
                offset: items.application_context.offset,
                name,
            });
        }
        let mut ids = ContextIds::new();
        let mut contexts = Vec::new();
        for item in items.contexts {
            let context = Context::read(item, &mut ids)?;
            let id = context.id;
            let (abstract_syntax, syntaxes) = context.proposed()?;
            contexts.push(ProposedContext {
                id,
                abstract_syntax,
                transfer_syntaxes: syntaxes.transfer,
                unknown: syntaxes.unknown,
            });
        }
        let (data, own) = request_user_information(items.user_information)?;
        let mut request = Self {
            called_ae_title: AeTitle::from_bytes(&pdu.called_ae_title)
                .map_err(NegotiationError::CalledAeTitle)?,
            calling_ae_title: AeTitle::from_bytes(&pdu.calling_ae_title)
                .map_err(NegotiationError::CallingAeTitle)?,
            application_context: DICOM_APPLICATION_CONTEXT,
            contexts,
            user_information: UserInformationRq {
                maximum_length: data.maximum_length,
                implementation: data.implementation,
                asynchronous_operations: data.asynchronous_operations,
                roles: data.roles,
                extended: data.extended,
                common_extended: own.common_extended,
                user_identity: own.user_identity,
                unknown: data.unknown,
            },
            unknown: items.unknown,
        };
        request.shrink_to_fit();
        Ok(request)
    }

    /// Gives back the room its lists grew into while they were read: a received request is kept
    /// for as long as its association lasts.
    fn shrink_to_fit(&mut self) {
        self.contexts.shrink_to_fit();
        for context in &mut self.contexts {
            context.transfer_syntaxes.shrink_to_fit();
            context.unknown.shrink_to_fit();
        }
        let user = &mut self.user_information;
        user.roles.shrink_to_fit();
        user.extended.shrink_to_fit();
        user.common_extended.shrink_to_fit();
        for negotiation in &mut user.common_extended {
            negotiation.related_general_sop_classes.shrink_to_fit();
        }
        user.unknown.shrink_to_fit();
        self.unknown.shrink_to_fit();
    }

    /// The PDU that makes this request. Items are in ascending order of their types.
    ///
    /// # Errors
    ///
    /// [`NegotiationEncodeError`] if something does not fit its field, or is not what the
    /// standard allows a requestor to send.
    pub fn to_pdu(&self) -> Result<AssociateRq, NegotiationEncodeError> {
        if self.contexts.is_empty() {
            return Err(NegotiationEncodeError::NoContext);
        }
        let mut items = vec![write::name_item(
            item_type::APPLICATION_CONTEXT,
            &self.application_context.into(),
        )?];
        let mut ids = ContextIds::new();
        for context in &self.contexts {
            write::check_id(context.id, &mut ids)?;
            items.push(context.to_item()?);
        }
        items.push(self.user_information.to_item()?);
        Ok(AssociateRq::new(
            self.called_ae_title.padded(),
            self.calling_ae_title.padded(),
            write::ascending(items, &self.unknown)?,
        ))
    }
}

impl ProposedContext {
    fn to_item(&self) -> Result<RawItem, NegotiationEncodeError> {
        if self.transfer_syntaxes.is_empty() {
            return Err(NegotiationEncodeError::NoTransferSyntax { id: self.id });
        }
        let mut sub_items = vec![write::name_item(
            item_type::ABSTRACT_SYNTAX,
            &self.abstract_syntax,
        )?];
        for transfer_syntax in &self.transfer_syntaxes {
            sub_items.push(write::name_item(
                item_type::TRANSFER_SYNTAX,
                transfer_syntax,
            )?);
        }
        let sub_items = write::ascending(sub_items, &self.unknown)?;
        write::context(item_type::PROPOSED_CONTEXT, self.id, 0, &sub_items)
    }
}

impl UserInformationRq {
    fn to_item(&self) -> Result<RawItem, NegotiationEncodeError> {
        if self.roles.iter().any(|r| !r.roles.scu && !r.roles.scp) {
            return Err(NegotiationEncodeError::NoRole);
        }
        let mut data = UserData::new(self.maximum_length, &self.implementation)?;
        data.asynchronous_operations(self.asynchronous_operations)?;
        data.roles(&self.roles)?;
        data.extended(&self.extended)?;
        data.common_extended(&self.common_extended)?;
        data.user_identity(self.user_identity.as_ref())?;
        data.finish(&self.unknown)
    }
}
