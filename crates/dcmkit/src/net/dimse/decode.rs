//! Command sets to messages.

use crate::core::Tag;
use crate::dictionary::tags;

use super::command_set::Element;
use super::{
    CCancelRq, CEchoRq, CEchoRsp, CFindRq, CFindRsp, CGetRq, CGetRsp, CMoveRq, CMoveRsp, CStoreRq,
    CStoreRsp, Command, CommandField, CommandSet, Detail, ErrorComment, FieldError, Priority,
    Status, StatusDetail, SubOperations,
};
use crate::net::negotiation::{AeTitle, AeTitleError, Name};

/// The message that `set` is.
pub(super) fn command(set: &CommandSet) -> Result<Command, FieldError> {
    let fields = Fields(set);
    let command = match set.command_field() {
        CommandField::C_ECHO_RQ => Command::CEchoRq(CEchoRq {
            message_id: fields.number(tags::MESSAGE_ID)?,
            sop_class: fields.name(tags::AFFECTED_SOP_CLASS_UID)?,
        }),
        CommandField::C_ECHO_RSP => Command::CEchoRsp(CEchoRsp {
            message_id_being_responded_to: fields.responds_to()?,
            sop_class: fields.optional_name(tags::AFFECTED_SOP_CLASS_UID),
            status: fields.status()?,
            detail: fields.detail(),
        }),
        CommandField::C_STORE_RQ => Command::CStoreRq(CStoreRq {
            message_id: fields.number(tags::MESSAGE_ID)?,
            sop_class: fields.name(tags::AFFECTED_SOP_CLASS_UID)?,
            sop_instance: fields.name(tags::AFFECTED_SOP_INSTANCE_UID)?,
            priority: fields.priority()?,
            move_originator_ae_title: fields
                .optional_ae_title(tags::MOVE_ORIGINATOR_APPLICATION_ENTITY_TITLE)?,
            move_originator_message_id: fields.optional_number(tags::MOVE_ORIGINATOR_MESSAGE_ID)?,
            allow_malformed_sop_instance: false,
        }),
        CommandField::C_STORE_RSP => Command::CStoreRsp(CStoreRsp {
            message_id_being_responded_to: fields.responds_to()?,
            sop_class: fields.optional_name(tags::AFFECTED_SOP_CLASS_UID),
            sop_instance: fields.optional_name(tags::AFFECTED_SOP_INSTANCE_UID),
            status: fields.status()?,
            detail: fields.detail(),
        }),
        CommandField::C_FIND_RQ => Command::CFindRq(CFindRq {
            message_id: fields.number(tags::MESSAGE_ID)?,
            sop_class: fields.name(tags::AFFECTED_SOP_CLASS_UID)?,
            priority: fields.priority()?,
        }),
        CommandField::C_FIND_RSP => Command::CFindRsp(CFindRsp {
            message_id_being_responded_to: fields.responds_to()?,
            sop_class: fields.optional_name(tags::AFFECTED_SOP_CLASS_UID),
            status: fields.status()?,
            detail: fields.detail(),
            has_identifier: set.has_data_set(),
        }),
        CommandField::C_GET_RQ => Command::CGetRq(CGetRq {
            message_id: fields.number(tags::MESSAGE_ID)?,
            sop_class: fields.name(tags::AFFECTED_SOP_CLASS_UID)?,
            priority: fields.priority()?,
        }),
        CommandField::C_GET_RSP => Command::CGetRsp(CGetRsp {
            message_id_being_responded_to: fields.responds_to()?,
            sop_class: fields.optional_name(tags::AFFECTED_SOP_CLASS_UID),
            status: fields.status()?,
            detail: fields.detail(),
            sub_operations: fields.sub_operations()?,
            has_identifier: set.has_data_set(),
        }),
        CommandField::C_MOVE_RQ => Command::CMoveRq(CMoveRq {
            message_id: fields.number(tags::MESSAGE_ID)?,
            sop_class: fields.name(tags::AFFECTED_SOP_CLASS_UID)?,
            priority: fields.priority()?,
            move_destination: fields.ae_title(tags::MOVE_DESTINATION)?,
        }),
        CommandField::C_MOVE_RSP => Command::CMoveRsp(CMoveRsp {
            message_id_being_responded_to: fields.responds_to()?,
            sop_class: fields.optional_name(tags::AFFECTED_SOP_CLASS_UID),
            status: fields.status()?,
            detail: fields.detail(),
            sub_operations: fields.sub_operations()?,
            has_identifier: set.has_data_set(),
        }),
        CommandField::C_CANCEL_RQ => Command::CCancelRq(CCancelRq {
            message_id_being_responded_to: fields.responds_to()?,
        }),
        _ => Command::Other(set.clone()),
    };
    // A message that can have an Identifier says itself whether it does, so these differ only
    // where the message leaves no choice.
    match (command.has_data_set(), set.has_data_set()) {
        (true, false) => Err(FieldError::MissingDataSet {
            command: set.command_field(),
        }),
        (false, true) => Err(FieldError::UnexpectedDataSet {
            command: set.command_field(),
        }),
        _ => Ok(command),
    }
}

/// The fields of a command set by their types.
struct Fields<'a>(&'a CommandSet);

impl Fields<'_> {
    /// `field`, which the message must have.
    fn required<T>(&self, tag: Tag, field: Option<T>) -> Result<T, FieldError> {
        field.ok_or(FieldError::Missing {
            command: self.0.command_field(),
            tag,
        })
    }

    fn optional_number(&self, tag: Tag) -> Result<Option<u16>, FieldError> {
        let Some(Element { offset, value, .. }) = self.0.element(tag) else {
            return Ok(None);
        };
        match value.try_into() {
            Ok(number) => Ok(Some(u16::from_le_bytes(number))),
            Err(_) => Err(FieldError::InvalidLength {
                command: self.0.command_field(),
                tag,
                offset,
                length: value.len() as u64,
            }),
        }
    }

    fn number(&self, tag: Tag) -> Result<u16, FieldError> {
        self.required(tag, self.optional_number(tag)?)
    }

    fn optional_name(&self, tag: Tag) -> Option<Name> {
        self.0.get(tag).map(name)
    }

    fn name(&self, tag: Tag) -> Result<Name, FieldError> {
        self.required(tag, self.optional_name(tag))
    }

    fn optional_ae_title(&self, tag: Tag) -> Result<Option<AeTitle>, FieldError> {
        let Some(Element { offset, value, .. }) = self.0.element(tag) else {
            return Ok(None);
        };
        ae_title(value)
            .map(Some)
            .map_err(|error| FieldError::AeTitle {
                command: self.0.command_field(),
                tag,
                offset,
                error,
            })
    }

    fn ae_title(&self, tag: Tag) -> Result<AeTitle, FieldError> {
        self.required(tag, self.optional_ae_title(tag)?)
    }

    fn priority(&self) -> Result<Priority, FieldError> {
        self.number(tags::PRIORITY).map(Priority::from_code)
    }

    fn responds_to(&self) -> Result<u16, FieldError> {
        self.number(tags::MESSAGE_ID_BEING_RESPONDED_TO)
    }

    fn status(&self) -> Result<Status, FieldError> {
        self.number(tags::STATUS).map(Status::from_code)
    }

    /// What explains the status. No fault in it is an error.
    fn detail(&self) -> StatusDetail {
        StatusDetail {
            offending_elements: self.optional_detail(tags::OFFENDING_ELEMENT, tag_list),
            error_comment: self.optional_detail(tags::ERROR_COMMENT, |value| {
                ErrorComment::new(std::str::from_utf8(value).ok()?).ok()
            }),
            error_id: self.optional_detail(tags::ERROR_ID, |value| {
                value.try_into().ok().map(u16::from_le_bytes)
            }),
        }
    }

    fn optional_detail<T>(&self, tag: Tag, read: fn(&[u8]) -> Option<T>) -> Option<Detail<T>> {
        let value = self.0.get(tag)?;
        Some(read(value).map_or_else(|| Detail::Invalid(value.to_vec()), Detail::Valid))
    }

    fn sub_operations(&self) -> Result<SubOperations, FieldError> {
        Ok(SubOperations {
            remaining: self.optional_number(tags::NUMBER_OF_REMAINING_SUBOPERATIONS)?,
            completed: self.optional_number(tags::NUMBER_OF_COMPLETED_SUBOPERATIONS)?,
            failed: self.optional_number(tags::NUMBER_OF_FAILED_SUBOPERATIONS)?,
            warning: self.optional_number(tags::NUMBER_OF_WARNING_SUBOPERATIONS)?,
        })
    }
}

/// The name in the value of a UI element, where one NUL pads a UID of odd length (PS3.5 §9.1).
/// A malformed name that is UI text without it ([`Name::is_ui_text`]) is kept without it too, as
/// it was sent; what is not even that is kept with it, as received.
fn name(value: &[u8]) -> Name {
    let unpadded = match value.split_last() {
        Some((0, rest)) if rest.len() % 2 != 0 => rest,
        _ => value,
    };
    match Name::from_bytes(unpadded) {
        name if name.is_ui_text() => name,
        Name::Valid(uid) => Name::Valid(uid),
        Name::Invalid(_) => Name::Invalid(value.to_vec()),
    }
}

/// The title in the value of an AE element, which spaces pad.
fn ae_title(value: &[u8]) -> Result<AeTitle, AeTitleError> {
    match std::str::from_utf8(value) {
        Ok(title) => AeTitle::new(title),
        Err(error) => {
            let offset = error.valid_up_to();
            let byte = value.get(offset).copied().unwrap_or_default();
            Err(AeTitleError::Character { byte, offset })
        }
    }
}

/// The tags in the value of an AT element, if there is at least one and no remainder.
fn tag_list(value: &[u8]) -> Option<Vec<Tag>> {
    let (chunks, rest) = value.as_chunks();
    if chunks.is_empty() || !rest.is_empty() {
        return None;
    }
    let tags = chunks
        .iter()
        .map(|[a, b, c, d]| Tag::new(u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d])));
    Some(tags.collect())
}
