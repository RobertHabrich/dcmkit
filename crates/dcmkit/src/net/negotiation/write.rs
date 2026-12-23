//! The parts of a request or an answer to raw items.
//!
//! [`item`] makes every item, so no length is cut to its field.

use std::collections::HashSet;
use std::num::NonZeroU32;

use super::read::ContextIds;
use super::{
    AsynchronousOperations, CommonExtendedNegotiation, ExtendedNegotiation, ImplementationIdentity,
    Name, NegotiationEncodeError, RoleSelection, ServerResponse, UserIdentity, item_type,
};
use crate::net::pdu::RawItem;

/// An item, if its value fits the Item-length.
pub(super) fn item(item_type: u8, value: Vec<u8>) -> Result<RawItem, NegotiationEncodeError> {
    if value.len() > usize::from(u16::MAX) {
        return Err(NegotiationEncodeError::ItemTooLong {
            item_type,
            length: value.len() as u64,
        });
    }
    Ok(RawItem { item_type, value })
}

/// An item whose value is one name.
pub(super) fn name_item(item_type: u8, name: &Name) -> Result<RawItem, NegotiationEncodeError> {
    item(item_type, name_bytes(item_type, name)?)
}

fn name_bytes(item_type: u8, name: &Name) -> Result<Vec<u8>, NegotiationEncodeError> {
    match name {
        Name::Valid(uid) => Ok(uid.as_bytes().to_vec()),
        Name::Invalid(_) => Err(NegotiationEncodeError::InvalidName { item_type }),
    }
}

/// Appends a field after its own 16-bit length. If it is too long for that, so is the item that
/// contains it, which [`item`] refuses.
fn push_counted(out: &mut Vec<u8>, field: &[u8]) {
    let len = u16::try_from(field.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(field);
}

/// `items` and the `unknown` ones, in ascending order of their types (PS3.8 §9.3.1). Items of the
/// same type stay in their order.
pub(super) fn ascending(
    mut items: Vec<RawItem>,
    unknown: &[RawItem],
) -> Result<Vec<RawItem>, NegotiationEncodeError> {
    for raw in unknown {
        if item_type::is_defined(raw.item_type) {
            return Err(NegotiationEncodeError::NotUnknown {
                item_type: raw.item_type,
            });
        }
        items.push(item(raw.item_type, raw.value.clone())?);
    }
    items.sort_by_key(|item| item.item_type);
    Ok(items)
}

/// Appends sub-items that [`item`] made.
fn push_sub_items(out: &mut Vec<u8>, sub_items: &[RawItem]) {
    for sub_item in sub_items {
        out.extend_from_slice(&[sub_item.item_type, 0]);
        push_counted(out, &sub_item.value);
    }
}

/// Checks a Presentation-context-ID.
pub(super) fn check_id(id: u8, ids: &mut ContextIds) -> Result<(), NegotiationEncodeError> {
    if id.is_multiple_of(2) {
        Err(NegotiationEncodeError::EvenContextId { id })
    } else if !ids.insert(id) {
        Err(NegotiationEncodeError::DuplicateContextId { id })
    } else {
        Ok(())
    }
}

/// A presentation context item (PS3.8 §9.3.2.2 and §9.3.3.2). `result` is reserved, and 0, in a
/// request.
pub(super) fn context(
    item_type: u8,
    id: u8,
    result: u8,
    sub_items: &[RawItem],
) -> Result<RawItem, NegotiationEncodeError> {
    let mut value = vec![id, 0, result, 0];
    push_sub_items(&mut value, sub_items);
    item(item_type, value)
}

/// The User-Data sub-items, as they are collected.
pub(super) struct UserData {
    items: Vec<RawItem>,
}

impl UserData {
    /// Starts with the two sub-items that have to be there, and the version name.
    pub(super) fn new(
        maximum_length: Option<NonZeroU32>,
        implementation: &ImplementationIdentity,
    ) -> Result<Self, NegotiationEncodeError> {
        let maximum_length = maximum_length.map_or(0, NonZeroU32::get);
        let mut items = vec![
            item(
                item_type::MAXIMUM_LENGTH,
                maximum_length.to_be_bytes().to_vec(),
            )?,
            name_item(
                item_type::IMPLEMENTATION_CLASS_UID,
                &implementation.class_uid,
            )?,
        ];
        if let Some(name) = &implementation.version_name {
            if !matches!(name.len(), 1..=16) || name.iter().any(|b| !matches!(b, 0x20..=0x7E)) {
                return Err(NegotiationEncodeError::InvalidVersionName);
            }
            items.push(item(item_type::IMPLEMENTATION_VERSION_NAME, name.clone())?);
        }
        Ok(Self { items })
    }

    fn push(&mut self, item_type: u8, value: Vec<u8>) -> Result<(), NegotiationEncodeError> {
        self.items.push(item(item_type, value)?);
        Ok(())
    }

    /// Adds an item for each of `entries`, whose SOP Classes must differ. `rest` appends what
    /// follows the SOP Class.
    fn per_sop_class<'a, T>(
        &mut self,
        item_type: u8,
        entries: &'a [T],
        sop_class: impl Fn(&'a T) -> &'a Name,
        rest: impl Fn(&'a T, &mut Vec<u8>) -> Result<(), NegotiationEncodeError>,
    ) -> Result<(), NegotiationEncodeError> {
        let mut seen = HashSet::new();
        for entry in entries {
            let sop_class = sop_class(entry);
            if !seen.insert(sop_class) {
                return Err(NegotiationEncodeError::DuplicateSopClass { item_type });
            }
            let mut value = Vec::new();
            push_counted(&mut value, &name_bytes(item_type, sop_class)?);
            rest(entry, &mut value)?;
            self.push(item_type, value)?;
        }
        Ok(())
    }

    pub(super) fn asynchronous_operations(
        &mut self,
        window: Option<AsynchronousOperations>,
    ) -> Result<(), NegotiationEncodeError> {
        let Some(AsynchronousOperations { invoked, performed }) = window else {
            return Ok(());
        };
        let value = [invoked.to_be_bytes(), performed.to_be_bytes()].concat();
        self.push(item_type::ASYNCHRONOUS_OPERATIONS, value)
    }

    pub(super) fn roles(&mut self, roles: &[RoleSelection]) -> Result<(), NegotiationEncodeError> {
        self.per_sop_class(
            item_type::ROLE_SELECTION,
            roles,
            |selection| &selection.sop_class,
            |selection, value| {
                let roles = selection.roles;
                value.extend_from_slice(&[u8::from(roles.scu), u8::from(roles.scp)]);
                Ok(())
            },
        )
    }

    pub(super) fn extended(
        &mut self,
        extended: &[ExtendedNegotiation],
    ) -> Result<(), NegotiationEncodeError> {
        self.per_sop_class(
            item_type::EXTENDED_NEGOTIATION,
            extended,
            |negotiation| &negotiation.sop_class,
            |negotiation, value| {
                value.extend_from_slice(&negotiation.information);
                Ok(())
            },
        )
    }

    pub(super) fn common_extended(
        &mut self,
        common: &[CommonExtendedNegotiation],
    ) -> Result<(), NegotiationEncodeError> {
        const TYPE: u8 = item_type::COMMON_EXTENDED_NEGOTIATION;
        self.per_sop_class(
            TYPE,
            common,
            |negotiation| &negotiation.sop_class,
            |negotiation, value| {
                // Byte 2 of the item is this version: 0, like the reserved byte of the others.
                let version = negotiation.version;
                if version != 0 {
                    return Err(NegotiationEncodeError::CommonExtendedVersion { version });
                }
                push_counted(value, &name_bytes(TYPE, &negotiation.service_class)?);
                let mut related = Vec::new();
                for sop_class in &negotiation.related_general_sop_classes {
                    push_counted(&mut related, &name_bytes(TYPE, sop_class)?);
                }
                push_counted(value, &related);
                Ok(())
            },
        )
    }

    pub(super) fn user_identity(
        &mut self,
        identity: Option<&UserIdentity>,
    ) -> Result<(), NegotiationEncodeError> {
        let Some(identity) = identity else {
            return Ok(());
        };
        let identity_type = identity.credentials.identity_type();
        if let super::Credentials::Other { .. } = identity.credentials {
            return Err(NegotiationEncodeError::ReservedIdentityType { identity_type });
        }
        let (primary, secondary) = identity.credentials.fields();
        let mut value = vec![
            identity_type,
            u8::from(identity.positive_response_requested),
        ];
        push_counted(&mut value, primary);
        push_counted(&mut value, secondary);
        self.push(item_type::USER_IDENTITY, value)
    }

    pub(super) fn server_response(
        &mut self,
        response: Option<&ServerResponse>,
    ) -> Result<(), NegotiationEncodeError> {
        let Some(ServerResponse(response)) = response else {
            return Ok(());
        };
        let mut value = Vec::new();
        push_counted(&mut value, response);
        self.push(item_type::SERVER_RESPONSE, value)
    }

    /// The User Information item.
    pub(super) fn finish(self, unknown: &[RawItem]) -> Result<RawItem, NegotiationEncodeError> {
        let mut value = Vec::new();
        push_sub_items(&mut value, &ascending(self.items, unknown)?);
        item(item_type::USER_INFORMATION, value)
    }
}
