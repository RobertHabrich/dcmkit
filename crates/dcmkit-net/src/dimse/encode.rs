//! Messages to command sets.

use dcmkit_core::Tag;
use dcmkit_dictionary::tags;
use dcmkit_encoding::{RawElement, TransferSyntax, encode_element, implicit_vr};

use super::{
    Command, CommandEncodeError, CommandField, CommandSet, DATA_SET, Detail, NO_DATA_SET, Priority,
    Status, StatusClass, StatusDetail, SubOperations,
};
use crate::negotiation::{AeTitle, Name};

/// The command set of `command`.
pub(super) fn command_set(command: &Command) -> Result<CommandSet, CommandEncodeError> {
    let mut writer = Writer::new(command.command_field());
    match command {
        Command::CEchoRq(rq) => {
            writer.request(&rq.sop_class, rq.message_id)?;
            writer.data_set_type(false)?;
        }
        Command::CEchoRsp(rsp) => {
            let id = rsp.message_id_being_responded_to;
            writer.response(rsp.sop_class.as_ref(), id, false, rsp.status)?;
            writer.detail(&rsp.detail)?;
        }
        Command::CStoreRq(rq) => {
            writer.request(&rq.sop_class, rq.message_id)?;
            writer.priority(rq.priority)?;
            writer.data_set_type(true)?;
            writer.name(tags::AFFECTED_SOP_INSTANCE_UID, &rq.sop_instance)?;
            if let Some(title) = &rq.move_originator_ae_title {
                writer.ae_title(tags::MOVE_ORIGINATOR_APPLICATION_ENTITY_TITLE, title)?;
            }
            if let Some(id) = rq.move_originator_message_id {
                writer.number(tags::MOVE_ORIGINATOR_MESSAGE_ID, id)?;
            }
        }
        Command::CStoreRsp(rsp) => {
            let id = rsp.message_id_being_responded_to;
            writer.response(rsp.sop_class.as_ref(), id, false, rsp.status)?;
            writer.detail(&rsp.detail)?;
            if let Some(name) = &rsp.sop_instance {
                writer.name(tags::AFFECTED_SOP_INSTANCE_UID, name)?;
            }
        }
        Command::CFindRq(rq) => {
            writer.request(&rq.sop_class, rq.message_id)?;
            writer.priority(rq.priority)?;
            writer.data_set_type(true)?;
        }
        Command::CFindRsp(rsp) => {
            let status = rsp.status;
            let id = rsp.message_id_being_responded_to;
            writer.response(rsp.sop_class.as_ref(), id, rsp.has_identifier, status)?;
            writer.detail(&rsp.detail)?;
            match (status.class() == StatusClass::Pending, rsp.has_identifier) {
                (true, false) => return Err(CommandEncodeError::MissingIdentifier { status }),
                (false, true) => return Err(CommandEncodeError::UnexpectedIdentifier { status }),
                _ => {}
            }
        }
        Command::CGetRq(rq) => {
            writer.request(&rq.sop_class, rq.message_id)?;
            writer.priority(rq.priority)?;
            writer.data_set_type(true)?;
        }
        Command::CGetRsp(rsp) => {
            let id = rsp.message_id_being_responded_to;
            writer.response(rsp.sop_class.as_ref(), id, rsp.has_identifier, rsp.status)?;
            writer.detail(&rsp.detail)?;
            writer.sub_operations(&rsp.sub_operations, rsp.status)?;
        }
        Command::CMoveRq(rq) => {
            writer.request(&rq.sop_class, rq.message_id)?;
            writer.ae_title(tags::MOVE_DESTINATION, &rq.move_destination)?;
            writer.priority(rq.priority)?;
            writer.data_set_type(true)?;
        }
        Command::CMoveRsp(rsp) => {
            let id = rsp.message_id_being_responded_to;
            writer.response(rsp.sop_class.as_ref(), id, rsp.has_identifier, rsp.status)?;
            writer.detail(&rsp.detail)?;
            writer.sub_operations(&rsp.sub_operations, rsp.status)?;
        }
        Command::CCancelRq(rq) => {
            writer.command_field()?;
            writer.number(
                tags::MESSAGE_ID_BEING_RESPONDED_TO,
                rq.message_id_being_responded_to,
            )?;
            writer.data_set_type(false)?;
        }
        Command::Other(set) if set.command_field().is_typed() => {
            return Err(CommandEncodeError::NotOther {
                command: set.command_field(),
            });
        }
        Command::Other(set) => return Ok(set.clone()),
    }
    writer.finish()
}

/// Writes the elements of a command set. They have to be given in the order of their tags.
pub(super) struct Writer {
    /// The elements after the Command Group Length.
    elements: Vec<u8>,
    command_field: CommandField,
    has_data_set: bool,
}

impl Writer {
    pub(super) const fn new(command_field: CommandField) -> Self {
        Self {
            elements: Vec::new(),
            command_field,
            has_data_set: false,
        }
    }

    /// The command set, with its Command Group Length.
    pub(super) fn finish(self) -> Result<CommandSet, CommandEncodeError> {
        let length = group_length(self.elements.len() as u64)?;
        let mut bytes = Vec::new();
        put(
            tags::COMMAND_GROUP_LENGTH,
            &length.to_le_bytes(),
            &mut bytes,
        )?;
        bytes.extend_from_slice(&self.elements);
        Ok(CommandSet::from_parts(
            bytes,
            self.command_field,
            self.has_data_set,
        ))
    }

    /// What every request starts with, but a C-CANCEL.
    fn request(&mut self, sop_class: &Name, message_id: u16) -> Result<(), CommandEncodeError> {
        self.name(tags::AFFECTED_SOP_CLASS_UID, sop_class)?;
        self.command_field()?;
        self.number(tags::MESSAGE_ID, message_id)
    }

    /// What every response starts with.
    pub(super) fn response(
        &mut self,
        sop_class: Option<&Name>,
        message_id_being_responded_to: u16,
        has_data_set: bool,
        status: Status,
    ) -> Result<(), CommandEncodeError> {
        if status.class() == StatusClass::Unassigned {
            return Err(CommandEncodeError::UnassignedStatus { status });
        }
        if let Some(name) = sop_class {
            self.name(tags::AFFECTED_SOP_CLASS_UID, name)?;
        }
        self.command_field()?;
        self.number(
            tags::MESSAGE_ID_BEING_RESPONDED_TO,
            message_id_being_responded_to,
        )?;
        self.data_set_type(has_data_set)?;
        self.number(tags::STATUS, status.code())
    }

    fn command_field(&mut self) -> Result<(), CommandEncodeError> {
        self.number(tags::COMMAND_FIELD, self.command_field.code())
    }

    fn data_set_type(&mut self, has_data_set: bool) -> Result<(), CommandEncodeError> {
        self.has_data_set = has_data_set;
        let code = if has_data_set { DATA_SET } else { NO_DATA_SET };
        self.number(tags::COMMAND_DATA_SET_TYPE, code)
    }

    fn priority(&mut self, priority: Priority) -> Result<(), CommandEncodeError> {
        if let Priority::Other(priority) = priority {
            return Err(CommandEncodeError::UndefinedPriority { priority });
        }
        self.number(tags::PRIORITY, priority.code())
    }

    fn detail(&mut self, detail: &StatusDetail) -> Result<(), CommandEncodeError> {
        if let Some(elements) = valid(tags::OFFENDING_ELEMENT, detail.offending_elements.as_ref())?
        {
            if elements.is_empty() {
                return Err(CommandEncodeError::NoOffendingElement);
            }
            let value: Vec<u8> = elements
                .iter()
                .flat_map(|tag| [tag.group, tag.element])
                .flat_map(u16::to_le_bytes)
                .collect();
            self.put(tags::OFFENDING_ELEMENT, &value)?;
        }
        if let Some(comment) = valid(tags::ERROR_COMMENT, detail.error_comment.as_ref())? {
            self.put(tags::ERROR_COMMENT, comment.as_str().as_bytes())?;
        }
        if let Some(id) = valid(tags::ERROR_ID, detail.error_id.as_ref())? {
            self.number(tags::ERROR_ID, *id)?;
        }
        Ok(())
    }

    /// The numbers of sub-operations, if they go with `status` (PS3.7 §9.1.3.1 and §9.1.4.1).
    fn sub_operations(
        &mut self,
        numbers: &SubOperations,
        status: Status,
    ) -> Result<(), CommandEncodeError> {
        let command = self.command_field;
        let class = status.class();
        if numbers.remaining.is_some()
            && !matches!(class, StatusClass::Pending | StatusClass::Cancel)
        {
            return Err(CommandEncodeError::UnexpectedRemaining { command, status });
        }
        for (tag, number) in [
            (tags::NUMBER_OF_REMAINING_SUBOPERATIONS, numbers.remaining),
            (tags::NUMBER_OF_COMPLETED_SUBOPERATIONS, numbers.completed),
            (tags::NUMBER_OF_FAILED_SUBOPERATIONS, numbers.failed),
            (tags::NUMBER_OF_WARNING_SUBOPERATIONS, numbers.warning),
        ] {
            match number {
                Some(number) => self.number(tag, number)?,
                None if class == StatusClass::Pending => {
                    return Err(CommandEncodeError::MissingSubOperations {
                        command,
                        status,
                        tag,
                    });
                }
                None => {}
            }
        }
        Ok(())
    }

    fn number(&mut self, tag: Tag, number: u16) -> Result<(), CommandEncodeError> {
        self.put(tag, &number.to_le_bytes())
    }

    fn name(&mut self, tag: Tag, name: &Name) -> Result<(), CommandEncodeError> {
        match name {
            Name::Valid(uid) => self.put(tag, uid.as_bytes()),
            Name::Invalid(_) => Err(CommandEncodeError::InvalidName { tag }),
        }
    }

    fn ae_title(&mut self, tag: Tag, title: &AeTitle) -> Result<(), CommandEncodeError> {
        self.put(tag, title.as_str().as_bytes())
    }

    fn put(&mut self, tag: Tag, value: &[u8]) -> Result<(), CommandEncodeError> {
        put(tag, value, &mut self.elements)
    }
}

/// Appends an element, its value padded to even length as its VR demands.
fn put(tag: Tag, value: &[u8], out: &mut Vec<u8>) -> Result<(), CommandEncodeError> {
    let element = RawElement::new(tag, implicit_vr(tag), value);
    // The binary values are even, and the VRs of the others have a padding byte. So only the
    // length can be a fault.
    encode_element(&element, TransferSyntax::ImplicitVrLittleEndian, out).map_err(|_| {
        CommandEncodeError::TooLong {
            length: value.len() as u64,
        }
    })
}

/// The value of a detail, if there is one and it can be sent.
fn valid<T>(tag: Tag, detail: Option<&Detail<T>>) -> Result<Option<&T>, CommandEncodeError> {
    match detail {
        None => Ok(None),
        Some(Detail::Valid(value)) => Ok(Some(value)),
        Some(Detail::Invalid(_)) => Err(CommandEncodeError::InvalidDetail { tag }),
    }
}

/// `length` as a Command Group Length.
fn group_length(length: u64) -> Result<u32, CommandEncodeError> {
    u32::try_from(length).map_err(|_| CommandEncodeError::TooLong { length })
}

#[cfg(test)]
mod tests {
    use super::{CommandEncodeError, group_length};

    // Covers: REQ-NET-0004
    // Tested here because a message this long takes 4 GiB.
    #[test]
    fn the_group_length_has_32_bits() {
        assert_eq!(group_length(0xFFFF_FFFF), Ok(u32::MAX));
        let length = 0x1_0000_0000;
        let error = CommandEncodeError::TooLong { length };
        assert_eq!(group_length(length), Err(error));
    }
}
