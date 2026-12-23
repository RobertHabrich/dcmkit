//! Messages to command sets.

use crate::core::Tag;
use crate::dictionary::tags;
use crate::encoding::{RawElement, TransferSyntax, encode_element, implicit_vr};

use super::{
    Command, CommandEncodeError, CommandField, CommandSet, DATA_SET, Detail, NO_DATA_SET, Priority,
    Status, StatusClass, StatusDetail, SubOperations,
};
use crate::net::negotiation::{AeTitle, Name};

/// The command set of `command`.
pub(super) fn command_set(command: &Command) -> Result<CommandSet, CommandEncodeError> {
    if let Command::Other(set) = command
        && !set.command_field().is_typed()
    {
        return Ok(set.clone());
    }
    let mut bytes = Vec::with_capacity(CAPACITY);
    let head = write(command, &mut bytes)?;
    Ok(CommandSet::from_parts(
        bytes,
        head.command_field,
        head.has_data_set,
    ))
}

/// What a command set says of its message besides its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::net) struct Head {
    /// The Command Field (0000,0100).
    pub(in crate::net) command_field: CommandField,
    /// Whether a data set follows: the Command Data Set Type (0000,0800) is not 0101H.
    pub(in crate::net) has_data_set: bool,
}

/// Appends the command set of `command` to `out`, as [`command_set`] would give it, without a
/// [`CommandSet`] in between: for a sender that encodes every message into the same buffer.
///
/// On an error, `out` is left as it was.
pub(in crate::net) fn write(
    command: &Command,
    out: &mut Vec<u8>,
) -> Result<Head, CommandEncodeError> {
    let start = out.len();
    let written = write_elements(command, out);
    if written.is_err() {
        out.truncate(start);
    }
    written
}

fn write_elements(command: &Command, out: &mut Vec<u8>) -> Result<Head, CommandEncodeError> {
    if let Command::Other(set) = command {
        if set.command_field().is_typed() {
            return Err(CommandEncodeError::NotOther {
                command: set.command_field(),
            });
        }
        out.extend_from_slice(set.as_bytes());
        return Ok(Head {
            command_field: set.command_field(),
            has_data_set: set.has_data_set(),
        });
    }
    let mut writer = Writer::new(command.command_field(), out)?;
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
            if rq.allow_malformed_sop_instance {
                writer.ui_text(tags::AFFECTED_SOP_INSTANCE_UID, &rq.sop_instance)?;
            } else {
                writer.name(tags::AFFECTED_SOP_INSTANCE_UID, &rq.sop_instance)?;
            }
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
        // Written above.
        Command::Other(_) => {}
    }
    writer.finish()
}

/// The room a command set is given at first, in bytes: enough for every command of DIMSE-C,
/// whose UIDs and titles have at most 64 and 16 characters (PS3.5 Table 6.2-1), so that
/// encoding one allocates once. Only a long list of Offending Elements or a long Error Comment
/// takes more.
const CAPACITY: usize = 256;

/// The bytes of the Command Group Length element: tag, Value Length, and a value of 4 bytes.
const GROUP_LENGTH_LEN: usize = 12;

/// Writes the elements of a command set to the end of a buffer. They have to be given in the
/// order of their tags.
///
/// The Command Group Length goes first, with its value written once the length of the rest is
/// known (PS3.7 §6.3.1).
pub(super) struct Writer<'a> {
    /// The buffer, which the command set is appended to.
    out: &'a mut Vec<u8>,
    /// Where the command set starts in `out`.
    start: usize,
    command_field: CommandField,
    has_data_set: bool,
}

impl<'a> Writer<'a> {
    /// Starts a command set at the end of `out`, with its Command Group Length, whose value
    /// [`finish`](Self::finish) writes.
    pub(super) fn new(
        command_field: CommandField,
        out: &'a mut Vec<u8>,
    ) -> Result<Self, CommandEncodeError> {
        let start = out.len();
        put(tags::COMMAND_GROUP_LENGTH, &[0; 4], out)?;
        Ok(Self {
            out,
            start,
            command_field,
            has_data_set: false,
        })
    }

    /// Writes the Command Group Length, the length of the elements after it: the command set is
    /// complete.
    pub(super) fn finish(self) -> Result<Head, CommandEncodeError> {
        let elements = self.out.len().saturating_sub(self.start + GROUP_LENGTH_LEN);
        let length = group_length(elements as u64)?;
        let value_at = self.start + GROUP_LENGTH_LEN - 4;
        if let Some(value) = self.out.get_mut(value_at..self.start + GROUP_LENGTH_LEN) {
            value.copy_from_slice(&length.to_le_bytes());
        }
        Ok(Head {
            command_field: self.command_field,
            has_data_set: self.has_data_set,
        })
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

    /// Writes a name that may be malformed, as long as it is UI text: what a peer can still read
    /// as a UI value (PS3.5 Table 6.2-1).
    fn ui_text(&mut self, tag: Tag, name: &Name) -> Result<(), CommandEncodeError> {
        if name.is_ui_text() {
            self.put(tag, name.as_bytes())
        } else {
            Err(CommandEncodeError::InvalidName { tag })
        }
    }

    fn ae_title(&mut self, tag: Tag, title: &AeTitle) -> Result<(), CommandEncodeError> {
        self.put(tag, title.as_str().as_bytes())
    }

    fn put(&mut self, tag: Tag, value: &[u8]) -> Result<(), CommandEncodeError> {
        put(tag, value, self.out)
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
    use crate::core::Uid;
    use crate::dictionary::uids;

    use super::{CAPACITY, CommandEncodeError, group_length, write};
    use crate::net::dimse::{
        CEchoRq, CFindRq, CFindRsp, CStoreRq, Command, CommandSet, Priority, Status,
    };
    use crate::net::negotiation::AeTitle;

    // Covers: REQ-NET-0004
    // Tested here because a message this long takes 4 GiB.
    #[test]
    fn the_group_length_has_32_bits() {
        assert_eq!(group_length(0xFFFF_FFFF), Ok(u32::MAX));
        let length = 0x1_0000_0000;
        let error = CommandEncodeError::TooLong { length };
        assert_eq!(group_length(length), Err(error));
    }

    fn uid(text: &str) -> Uid {
        Uid::new(text).unwrap()
    }

    /// A UID of 64 characters, the most PS3.5 §9.1 allows.
    fn longest_uid() -> Uid {
        uid(&format!("1.2.{}", "3".repeat(60)))
    }

    // Covers: REQ-NET-0004
    #[test]
    fn writing_appends_what_the_command_set_has() {
        let echo: Command = CEchoRq::new(7, uid(uids::VERIFICATION)).into();
        let find = CFindRq::new(8, uid("1.2.3"), Priority::High);
        let pending: Command = CFindRsp::answering(&find, Status::from_code(0xFF00)).into();
        // Encoded by a peer: sent as it is.
        let other = CommandSet::decode(
            b"\x00\x00\x00\x00\x04\x00\x00\x00\x14\x00\x00\x00\
              \x00\x00\x00\x01\x02\x00\x00\x00\x10\x01\
              \x00\x00\x00\x08\x02\x00\x00\x00\x01\x01",
        )
        .unwrap();
        for command in [echo, pending, Command::Other(other)] {
            let set = command.to_set().unwrap();
            let mut out = b"before".to_vec();
            let head = write(&command, &mut out).unwrap();
            assert_eq!(out.get(..6), Some(&b"before"[..]));
            assert_eq!(out.get(6..), Some(set.as_bytes()));
            assert_eq!(head.command_field, set.command_field());
            assert_eq!(head.has_data_set, set.has_data_set());
        }
    }

    // Covers: REQ-NET-0004
    #[test]
    fn a_command_that_cannot_be_sent_writes_nothing() {
        let find = CFindRq::new(8, uid("1.2.3"), Priority::High);
        let mut pending = CFindRsp::answering(&find, Status::from_code(0xFF00));
        pending.has_identifier = false;
        let mut out = b"before".to_vec();
        let error = write(&pending.into(), &mut out).unwrap_err();
        assert!(matches!(
            error,
            CommandEncodeError::MissingIdentifier { .. }
        ));
        assert_eq!(out, b"before");
    }

    #[test]
    fn the_longest_command_of_dimse_c_takes_one_allocation() {
        // A C-STORE-RQ of a C-MOVE, with every UID and title as long as it can be.
        let mut store = CStoreRq::new(1, longest_uid(), longest_uid(), Priority::Medium);
        store.move_originator_ae_title = Some(AeTitle::new("ABCDEFGHIJKLMNOP").unwrap());
        store.move_originator_message_id = Some(2);
        let bytes = Command::from(store).to_set().unwrap().into_bytes();
        // Its first room was enough: it has not grown.
        assert!(bytes.len() <= CAPACITY, "{} bytes", bytes.len());
        assert!(
            bytes.capacity() <= CAPACITY,
            "room for {} bytes",
            bytes.capacity()
        );
    }
}
