//! Raw items to the parts of a request or an answer.
//!
//! Everything here borrows from the PDU, and copies a value only once its length is known to be
//! right. Offsets are those of the PDU the items were decoded from.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;

use super::{
    AsynchronousOperations, CommonExtendedNegotiation, Credentials, ExtendedNegotiation,
    ImplementationIdentity, Name, NegotiationError, RoleSelection, Roles, ServerResponse,
    UserIdentity, item_type,
};
use crate::net::pdu::RawItem;

/// Where the variable items of an associate PDU start (byte 75, PS3.8 §9.3.2 and §9.3.3).
const ITEMS_OFFSET: u64 = 74;

/// The bytes of an item before its value: Item-type, a reserved byte, and Item-length.
const ITEM_HEADER_LEN: u64 = 4;

/// An item or sub-item.
#[derive(Clone, Copy)]
pub(super) struct Item<'a> {
    /// The Item-type.
    code: u8,
    /// Byte 2, which is reserved in all items but one.
    second: u8,
    /// Where the item starts in the PDU.
    pub(super) offset: u64,
    value: &'a [u8],
}

impl<'a> Item<'a> {
    /// The item as it is kept if its type is unknown.
    pub(super) fn to_raw(self) -> RawItem {
        RawItem {
            item_type: self.code,
            value: self.value.to_vec(),
        }
    }

    /// The value as one name.
    pub(super) fn name(self) -> Name {
        Name::from_bytes(self.value)
    }

    /// The sub-items that make up the value.
    fn sub_items(self) -> SubItems<'a> {
        self.fields().sub_items()
    }

    fn fields(self) -> Fields<'a> {
        Fields {
            item: self,
            rest: self.value,
        }
    }

    fn invalid_length(self) -> NegotiationError {
        NegotiationError::InvalidLength {
            item_type: self.code,
            offset: self.offset,
            length: self.value.len() as u64,
        }
    }

    fn duplicate(self) -> NegotiationError {
        NegotiationError::DuplicateItem {
            item_type: self.code,
            offset: self.offset,
        }
    }

    /// [`NegotiationError::MissingItem`] for a sub-item of this item.
    fn missing(self, item_type: u8) -> NegotiationError {
        NegotiationError::MissingItem {
            item_type,
            offset: self.offset,
        }
    }
}

/// Walks sub-items. After an error it ends, as where the next one starts is not known.
pub(super) struct SubItems<'a> {
    offset: u64,
    rest: &'a [u8],
}

impl<'a> Iterator for SubItems<'a> {
    type Item = Result<Item<'a>, NegotiationError>;

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = std::mem::take(&mut self.rest);
        if bytes.is_empty() {
            return None;
        }
        let offset = self.offset;
        let overrun = |needed| {
            Some(Err(NegotiationError::SubItemOverrun {
                offset,
                needed,
                remaining: bytes.len() as u64,
            }))
        };
        let Some((&[code, second, l0, l1], rest)) = bytes.split_first_chunk() else {
            return overrun(ITEM_HEADER_LEN);
        };
        let len = u16::from_be_bytes([l0, l1]);
        let Some((value, rest)) = rest.split_at_checked(usize::from(len)) else {
            return overrun(ITEM_HEADER_LEN + u64::from(len));
        };
        self.offset += ITEM_HEADER_LEN + u64::from(len);
        self.rest = rest;
        Some(Ok(Item {
            code,
            second,
            offset,
            value,
        }))
    }
}

/// Reads the fields of an item one after the other.
struct Fields<'a> {
    item: Item<'a>,
    rest: &'a [u8],
}

impl<'a> Fields<'a> {
    /// Where the next field starts in the PDU.
    fn offset(&self) -> u64 {
        self.item.offset + ITEM_HEADER_LEN + (self.item.value.len() - self.rest.len()) as u64
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], NegotiationError> {
        let (&array, rest) = self
            .rest
            .split_first_chunk()
            .ok_or_else(|| self.item.invalid_length())?;
        self.rest = rest;
        Ok(array)
    }

    fn u16(&mut self) -> Result<u16, NegotiationError> {
        self.array().map(u16::from_be_bytes)
    }

    /// A field after its own 16-bit length.
    fn counted(&mut self) -> Result<&'a [u8], NegotiationError> {
        let len = usize::from(self.u16()?);
        let (field, rest) = self
            .rest
            .split_at_checked(len)
            .ok_or_else(|| self.item.invalid_length())?;
        self.rest = rest;
        Ok(field)
    }

    /// A byte that is 0 or 1.
    fn flag(&mut self) -> Result<bool, NegotiationError> {
        let offset = self.offset();
        match self.array()? {
            [0] => Ok(false),
            [1] => Ok(true),
            [value] => Err(NegotiationError::InvalidFlag {
                item_type: self.item.code,
                offset,
                value,
            }),
        }
    }

    /// Everything that is left, as sub-items.
    fn sub_items(self) -> SubItems<'a> {
        SubItems {
            offset: self.offset(),
            rest: self.rest,
        }
    }

    /// Checks that nothing is left.
    fn end(self) -> Result<(), NegotiationError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(self.item.invalid_length())
        }
    }
}

/// Puts the value of `item` into `slot`, unless another item has done so.
fn once<T>(slot: &mut Option<T>, item: Item<'_>, value: T) -> Result<(), NegotiationError> {
    match slot.replace(value) {
        Some(_) => Err(item.duplicate()),
        None => Ok(()),
    }
}

/// The variable items of an associate PDU by their type.
pub(super) struct VariableItems<'a> {
    pub(super) application_context: Item<'a>,
    /// At least one.
    pub(super) contexts: Vec<Item<'a>>,
    pub(super) user_information: Item<'a>,
    pub(super) unknown: Vec<RawItem>,
}

impl<'a> VariableItems<'a> {
    /// Sorts `items`, whose presentation contexts have the type `context_type`.
    pub(super) fn read(items: &'a [RawItem], context_type: u8) -> Result<Self, NegotiationError> {
        let (mut application_context, mut user_information) = (None, None);
        let (mut contexts, mut unknown) = (Vec::new(), Vec::new());
        let mut offset = ITEMS_OFFSET;
        for raw in items {
            let item = Item {
                code: raw.item_type,
                second: 0,
                offset,
                value: &raw.value,
            };
            offset += ITEM_HEADER_LEN + raw.value.len() as u64;
            match raw.item_type {
                item_type::APPLICATION_CONTEXT => once(&mut application_context, item, item)?,
                item_type::USER_INFORMATION => once(&mut user_information, item, item)?,
                other if other == context_type => contexts.push(item),
                _ => unknown.push(item.to_raw()),
            }
        }
        let missing = |item_type| NegotiationError::MissingItem {
            item_type,
            offset: 0,
        };
        if contexts.is_empty() {
            return Err(missing(context_type));
        }
        Ok(Self {
            application_context: application_context
                .ok_or(missing(item_type::APPLICATION_CONTEXT))?,
            contexts,
            user_information: user_information.ok_or(missing(item_type::USER_INFORMATION))?,
            unknown,
        })
    }
}

/// The Presentation-context-IDs a PDU has used so far.
pub(super) struct ContextIds([bool; 256]);

impl ContextIds {
    pub(super) const fn new() -> Self {
        Self([false; 256])
    }

    /// Whether `id` is new. It is from now on not.
    pub(super) fn insert(&mut self, id: u8) -> bool {
        // An index of 8 bits cannot be out of bounds.
        !std::mem::replace(&mut self.0[usize::from(id)], true)
    }
}

/// The fixed fields of a presentation context item (PS3.8 §9.3.2.2 and §9.3.3.2).
pub(super) struct Context<'a> {
    item: Item<'a>,
    pub(super) id: u8,
    /// The Result/Reason, which is reserved in a request.
    pub(super) result: u8,
    sub_items: SubItems<'a>,
}

/// The sub-items of a presentation context.
#[derive(Default)]
pub(super) struct Syntaxes {
    pub(super) transfer: Vec<Name>,
    pub(super) unknown: Vec<RawItem>,
}

impl<'a> Context<'a> {
    pub(super) fn read(item: Item<'a>, ids: &mut ContextIds) -> Result<Self, NegotiationError> {
        let mut fields = item.fields();
        let [id, _, result, _] = fields.array()?;
        let offset = item.offset;
        if id.is_multiple_of(2) {
            return Err(NegotiationError::EvenContextId { offset, id });
        }
        if !ids.insert(id) {
            return Err(NegotiationError::DuplicateContextId { offset, id });
        }
        Ok(Self {
            item,
            id,
            result,
            sub_items: fields.sub_items(),
        })
    }

    /// One abstract syntax, and one or more transfer syntaxes.
    pub(super) fn proposed(self) -> Result<(Name, Syntaxes), NegotiationError> {
        let mut abstract_syntax = None;
        let mut syntaxes = Syntaxes::default();
        for item in self.sub_items {
            let item = item?;
            match item.code {
                item_type::ABSTRACT_SYNTAX => once(&mut abstract_syntax, item, item.name())?,
                item_type::TRANSFER_SYNTAX => syntaxes.transfer.push(item.name()),
                _ => syntaxes.unknown.push(item.to_raw()),
            }
        }
        let abstract_syntax =
            abstract_syntax.ok_or_else(|| self.item.missing(item_type::ABSTRACT_SYNTAX))?;
        if syntaxes.transfer.is_empty() {
            return Err(self.item.missing(item_type::TRANSFER_SYNTAX));
        }
        Ok((abstract_syntax, syntaxes))
    }

    /// The one transfer syntax of an accepted context, and the unknown sub-items.
    pub(super) fn accepted(self) -> Result<(Name, Vec<RawItem>), NegotiationError> {
        let (mut transfer_syntax, mut unknown) = (None, Vec::new());
        for item in self.sub_items {
            let item = item?;
            match item.code {
                item_type::TRANSFER_SYNTAX => once(&mut transfer_syntax, item, item.name())?,
                _ => unknown.push(item.to_raw()),
            }
        }
        let transfer_syntax =
            transfer_syntax.ok_or_else(|| self.item.missing(item_type::TRANSFER_SYNTAX))?;
        Ok((transfer_syntax, unknown))
    }
}

/// The User-Data sub-items that both directions have.
pub(super) struct UserData {
    pub(super) maximum_length: Option<NonZeroU32>,
    pub(super) implementation: ImplementationIdentity,
    pub(super) asynchronous_operations: Option<AsynchronousOperations>,
    pub(super) roles: Vec<RoleSelection>,
    pub(super) extended: Vec<ExtendedNegotiation>,
    pub(super) unknown: Vec<RawItem>,
}

/// The User-Data sub-items that only a request has.
#[derive(Default)]
pub(super) struct RequestData {
    pub(super) common_extended: Vec<CommonExtendedNegotiation>,
    pub(super) user_identity: Option<UserIdentity>,
}

/// The User Information item of a request.
pub(super) fn request_user_information(
    item: Item<'_>,
) -> Result<(UserData, RequestData), NegotiationError> {
    let mut own = RequestData::default();
    let data = user_data(item, Repeats::Refused, |item, seen| {
        match item.code {
            item_type::COMMON_EXTENDED_NEGOTIATION => {
                own.common_extended.push(common_extended(item, seen)?);
            }
            item_type::USER_IDENTITY => once(&mut own.user_identity, item, user_identity(item)?)?,
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    Ok((data, own))
}

/// The User Information item of an answer.
pub(super) fn accept_user_information(
    item: Item<'_>,
) -> Result<(UserData, Option<ServerResponse>), NegotiationError> {
    let mut response = None;
    let data = user_data(item, Repeats::Identical, |item, _| {
        if item.code != item_type::SERVER_RESPONSE {
            return Ok(false);
        }
        let mut fields = item.fields();
        let bytes = fields.counted()?;
        fields.end()?;
        once(&mut response, item, ServerResponse(bytes.to_vec()))?;
        Ok(true)
    })?;
    Ok((data, response))
}

/// The SOP Classes that have had their item, with the type of the item. A set, as an item of
/// 64 KiB has room for thousands of them.
#[derive(Default)]
struct SopClasses<'a>(HashSet<(u8, &'a [u8])>);

impl<'a> SopClasses<'a> {
    /// The SOP Class `bytes` of `item`, if it is the first for its type.
    fn first(&mut self, item: Item<'a>, bytes: &'a [u8]) -> Result<Name, NegotiationError> {
        if self.0.insert((item.code, bytes)) {
            Ok(Name::from_bytes(bytes))
        } else {
            Err(NegotiationError::DuplicateSopClass {
                item_type: item.code,
                offset: item.offset,
            })
        }
    }
}

/// Whether a User Information item may repeat the SCP/SCU Role Selection item of a SOP Class.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Repeats {
    /// No: the Association-requestor "may only offer one SOP Class SCP/SCU Role Selection
    /// Sub-Item for each SOP Class UID" (PS3.7 §D.3.3.4.1).
    Refused,
    /// Yes, if its roles are those of the first, which it then adds nothing to. PS3.7 §D.3.3.4
    /// has the Association-acceptor answer "for each SCP/SCU Role Selection item offered", and
    /// §D.3.3.4.2 allows "one or more" items in an A-ASSOCIATE-AC without limiting them to one
    /// per SOP Class. Some acceptors answer once per presentation context, so a SOP Class
    /// proposed in two contexts gets two identical items. Two that differ say nothing certain, and
    /// are refused.
    Identical,
}

/// Reads the sub-items of a User Information item. `own` gets those that are not common to both
/// directions, and says whether it knows them. `repeats` says what a repeated SCP/SCU Role
/// Selection item for a SOP Class is.
fn user_data<'a>(
    parent: Item<'a>,
    repeats: Repeats,
    mut own: impl FnMut(Item<'a>, &mut SopClasses<'a>) -> Result<bool, NegotiationError>,
) -> Result<UserData, NegotiationError> {
    let mut maximum_length = None;
    let mut class_uid = None;
    let mut version_name = None;
    let mut asynchronous_operations = None;
    let (mut roles, mut extended, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    let mut seen = SopClasses::default();
    // The roles of each SOP Class that has had its Role Selection item, for the same reason that
    // `SopClasses` is a set. A repeat that is let through adds nothing to it, nor to `roles`.
    let mut selections = HashMap::<&'a [u8], Roles>::new();
    for item in parent.sub_items() {
        let item = item?;
        let mut fields = item.fields();
        match item.code {
            item_type::MAXIMUM_LENGTH => {
                let length = u32::from_be_bytes(fields.array()?);
                fields.end()?;
                once(&mut maximum_length, item, NonZeroU32::new(length))?;
            }
            item_type::IMPLEMENTATION_CLASS_UID => once(&mut class_uid, item, item.name())?,
            item_type::IMPLEMENTATION_VERSION_NAME => {
                once(&mut version_name, item, item.value.to_vec())?;
            }
            item_type::ASYNCHRONOUS_OPERATIONS => {
                let window = AsynchronousOperations {
                    invoked: fields.u16()?,
                    performed: fields.u16()?,
                };
                fields.end()?;
                once(&mut asynchronous_operations, item, window)?;
            }
            item_type::ROLE_SELECTION => {
                let sop_class = fields.counted()?;
                let selected = Roles {
                    scu: fields.flag()?,
                    scp: fields.flag()?,
                };
                fields.end()?;
                match selections.insert(sop_class, selected) {
                    None => roles.push(RoleSelection {
                        sop_class: Name::from_bytes(sop_class),
                        roles: selected,
                    }),
                    Some(first) if repeats == Repeats::Identical && first == selected => {}
                    Some(_) => {
                        return Err(NegotiationError::DuplicateSopClass {
                            item_type: item.code,
                            offset: item.offset,
                        });
                    }
                }
            }
            item_type::EXTENDED_NEGOTIATION => {
                let sop_class = fields.counted()?;
                extended.push(ExtendedNegotiation {
                    sop_class: seen.first(item, sop_class)?,
                    information: fields.rest.to_vec(),
                });
            }
            _ => {
                if !own(item, &mut seen)? {
                    unknown.push(item.to_raw());
                }
            }
        }
    }
    Ok(UserData {
        maximum_length: maximum_length.ok_or_else(|| parent.missing(item_type::MAXIMUM_LENGTH))?,
        implementation: ImplementationIdentity {
            class_uid: class_uid
                .ok_or_else(|| parent.missing(item_type::IMPLEMENTATION_CLASS_UID))?,
            version_name,
        },
        asynchronous_operations,
        roles,
        extended,
        unknown,
    })
}

/// A SOP Class Common Extended Negotiation (PS3.7 Annex D.3.3.6.1).
fn common_extended<'a>(
    item: Item<'a>,
    seen: &mut SopClasses<'a>,
) -> Result<CommonExtendedNegotiation, NegotiationError> {
    let version = item.second;
    let mut fields = item.fields();
    let sop_class = fields.counted()?;
    let service_class = Name::from_bytes(fields.counted()?);
    let mut related = Fields {
        item,
        rest: fields.counted()?,
    };
    let mut related_general_sop_classes = Vec::new();
    while !related.rest.is_empty() {
        related_general_sop_classes.push(Name::from_bytes(related.counted()?));
    }
    // "Reserved for additional fields of the sub-item. Shall be zero-length for Version 0."
    if version == 0 {
        fields.end()?;
    }
    Ok(CommonExtendedNegotiation {
        version,
        sop_class: seen.first(item, sop_class)?,
        service_class,
        related_general_sop_classes,
    })
}

/// A User Identity of a request (PS3.7 Annex D.3.3.7.1).
fn user_identity(item: Item<'_>) -> Result<UserIdentity, NegotiationError> {
    let mut fields = item.fields();
    let [identity_type] = fields.array()?;
    let positive_response_requested = fields.flag()?;
    let primary = fields.counted()?.to_vec();
    let secondary = fields.counted()?;
    fields.end()?;
    // The Secondary-field-length "shall be non-zero only if User-Identity-Type has the value 2".
    if matches!(identity_type, 1 | 3..=5) && !secondary.is_empty() {
        return Err(item.invalid_length());
    }
    let credentials = match identity_type {
        1 => Credentials::Username(primary),
        2 => Credentials::UsernameAndPasscode {
            username: primary,
            passcode: secondary.to_vec(),
        },
        3 => Credentials::KerberosTicket(primary),
        4 => Credentials::SamlAssertion(primary),
        5 => Credentials::JsonWebToken(primary),
        _ => Credentials::Other {
            identity_type,
            primary,
            secondary: secondary.to_vec(),
        },
    };
    Ok(UserIdentity {
        credentials,
        positive_response_requested,
    })
}
