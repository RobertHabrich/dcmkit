//! Command sets: the elements of group 0000 (PS3.7 §6.3.1).

use std::fmt;

use dcmkit_core::Tag;
use dcmkit_dictionary::tags;
use dcmkit_encoding::{ByteReader, Length, TransferSyntax, decode_element_header};

use super::encode::Writer;
use super::{CommandField, CommandSetError, NO_DATA_SET, Status, StatusClass};

/// The bytes of tag and Value Length, which start every element.
const HEADER_LEN: u64 = 8;

/// The command set of a message as received: its structure is checked, its fields are not
/// (PS3.7 §6.3.1).
///
/// Its elements are all of group 0000, in order, each at most once, and the Command Group Length
/// is right. It has a Command Field and a Command Data Set Type. Everything else is as it came,
/// and there may be elements the standard has retired or does not define.
///
/// `Debug` shows what command it is and its length, not its content.
#[derive(Clone, PartialEq, Eq)]
pub struct CommandSet {
    /// The whole command set, encoded.
    bytes: Vec<u8>,
    command_field: CommandField,
    has_data_set: bool,
}

impl CommandSet {
    /// The command set that `bytes` are, all of them, in Implicit VR Little Endian.
    ///
    /// It allocates one copy of `bytes`. How long they can be is for the caller to limit.
    ///
    /// # Errors
    ///
    /// [`CommandSetError`] if the structure is not that of PS3.7 §6.3.1.
    pub fn decode(bytes: &[u8]) -> Result<Self, CommandSetError> {
        let (mut group_length, mut command_field, mut data_set_type) = (None, None, None);
        let mut before: Option<Tag> = None;
        for element in Elements::new(bytes) {
            let element = element?;
            let Element { offset, tag, .. } = element;
            match before {
                Some(after) if tag == after => {
                    return Err(CommandSetError::Duplicate { offset, tag });
                }
                Some(after) if tag < after => {
                    return Err(CommandSetError::OutOfOrder { offset, tag, after });
                }
                _ => before = Some(tag),
            }
            match tag {
                tags::COMMAND_GROUP_LENGTH => {
                    group_length = Some(u32::from_le_bytes(element.number()?));
                }
                tags::COMMAND_FIELD => {
                    command_field = Some(u16::from_le_bytes(element.number()?));
                }
                tags::COMMAND_DATA_SET_TYPE => {
                    data_set_type = Some(u16::from_le_bytes(element.number()?));
                }
                _ => {}
            }
        }

        let missing = |tag| CommandSetError::Missing { tag };
        let stated = group_length.ok_or(missing(tags::COMMAND_GROUP_LENGTH))?;
        // The elements are in order, so it is the first one, with 4 bytes of value.
        let actual = (bytes.len() as u64).saturating_sub(HEADER_LEN + 4);
        if u64::from(stated) != actual {
            return Err(CommandSetError::GroupLength { stated, actual });
        }
        let command_field = command_field.ok_or(missing(tags::COMMAND_FIELD))?;
        let data_set_type = data_set_type.ok_or(missing(tags::COMMAND_DATA_SET_TYPE))?;
        Ok(Self {
            bytes: bytes.to_vec(),
            command_field: CommandField::from_code(command_field),
            has_data_set: data_set_type != NO_DATA_SET,
        })
    }

    /// The command set that [`Writer`] has written.
    pub(super) const fn from_parts(
        bytes: Vec<u8>,
        command_field: CommandField,
        has_data_set: bool,
    ) -> Self {
        Self {
            bytes,
            command_field,
            has_data_set,
        }
    }

    /// The encoded command set, as received or as it is to be sent.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// [`as_bytes`](Self::as_bytes), without a copy.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// The Command Field (0000,0100): what command this is.
    #[must_use]
    pub const fn command_field(&self) -> CommandField {
        self.command_field
    }

    /// Whether a data set follows the command set: its Command Data Set Type (0000,0800) is any
    /// value but 0101H.
    #[must_use]
    pub const fn has_data_set(&self) -> bool {
        self.has_data_set
    }

    /// The Message ID (0000,0110), or `None` if there is none of 2 bytes.
    ///
    /// Every request but C-CANCEL has one. In a response it is retired and has no meaning (PS3.7
    /// §9.1.1.1.1).
    #[must_use]
    pub fn message_id(&self) -> Option<u16> {
        self.number(tags::MESSAGE_ID)
    }

    /// The Message ID Being Responded To (0000,0120), or `None` if there is none of 2 bytes.
    ///
    /// It tells which operation a response or a C-CANCEL request belongs to, even if another of
    /// its fields is faulty.
    #[must_use]
    pub fn message_id_being_responded_to(&self) -> Option<u16> {
        self.number(tags::MESSAGE_ID_BEING_RESPONDED_TO)
    }

    /// The value of the element `tag` as encoded, its padding included.
    #[must_use]
    pub fn get(&self, tag: Tag) -> Option<&[u8]> {
        self.element(tag).map(|element| element.value)
    }

    /// The elements, in order: their tags, and their values as encoded. The Command Group Length
    /// is the first.
    pub fn elements(&self) -> impl Iterator<Item = (Tag, &[u8])> {
        self.parts().map(|element| (element.tag, element.value))
    }

    /// The response that refuses this request: the same command with the response bit, its
    /// Message ID, and `status`, without a data set.
    ///
    /// It works for a command that is not known, such as those of DIMSE-N, and for a known one
    /// with a faulty field. It repeats no UIDs, which are optional in a response. A
    /// [`CStoreRsp`](super::CStoreRsp) and the other typed responses can say more.
    ///
    /// `None` if there is nothing to respond to: this is itself a response, or a C-CANCEL
    /// request, which has no response (PS3.7 §9.3.2.3), or a request without a Message ID. Also
    /// `None` if `status` is not of the class [`Failure`](StatusClass::Failure).
    #[must_use]
    pub fn refusal(&self, status: Status) -> Option<Self> {
        let command = self.command_field;
        if command.is_response()
            || command == CommandField::C_CANCEL_RQ
            || status.class() != StatusClass::Failure
        {
            return None;
        }
        let message_id = self.message_id()?;
        let mut bytes = Vec::new();
        let mut writer = Writer::new(command.response(), &mut bytes).ok()?;
        writer.response(None, message_id, false, status).ok()?;
        let head = writer.finish().ok()?;
        Some(Self::from_parts(
            bytes,
            head.command_field,
            head.has_data_set,
        ))
    }

    /// The number in the element `tag`, if it is 2 bytes long.
    fn number(&self, tag: Tag) -> Option<u16> {
        let value = self.get(tag)?;
        value.try_into().ok().map(u16::from_le_bytes)
    }

    pub(super) fn element(&self, tag: Tag) -> Option<Element<'_>> {
        self.parts().find(|element| element.tag == tag)
    }

    /// The elements. Decoding has seen that there is no fault in them.
    fn parts(&self) -> impl Iterator<Item = Element<'_>> {
        Elements::new(&self.bytes).map_while(Result::ok)
    }
}

impl fmt::Debug for CommandSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandSet")
            .field("command_field", &self.command_field)
            .field("message_id", &self.message_id())
            .field("has_data_set", &self.has_data_set)
            .field("bytes", &format_args!("{} bytes", self.bytes.len()))
            .finish()
    }
}

/// An element of a command set.
#[derive(Clone, Copy)]
pub(super) struct Element<'a> {
    /// Where it starts.
    pub(super) offset: u64,
    pub(super) tag: Tag,
    pub(super) value: &'a [u8],
}

impl Element<'_> {
    /// The value of one of the three elements every command set has, which is `N` bytes long.
    fn number<const N: usize>(&self) -> Result<[u8; N], CommandSetError> {
        self.value
            .try_into()
            .map_err(|_| CommandSetError::InvalidLength {
                offset: self.offset,
                tag: self.tag,
                length: self.value.len() as u64,
                required: N as u64,
            })
    }
}

/// The elements of an encoded command set. Nothing can be read after an error.
struct Elements<'a> {
    reader: ByteReader<'a>,
}

impl<'a> Elements<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self {
            reader: ByteReader::new(bytes),
        }
    }

    fn read(&mut self) -> Result<Element<'a>, CommandSetError> {
        let offset = self.reader.position() as u64;
        let remaining = self.reader.remaining() as u64;
        let overrun = |needed| CommandSetError::ElementOverrun {
            offset,
            needed,
            remaining,
        };
        // Reading a header of Implicit VR fails only if it is cut off.
        let header =
            decode_element_header(&mut self.reader, TransferSyntax::ImplicitVrLittleEndian)
                .map_err(|_| overrun(HEADER_LEN))?;
        let tag = header.tag;
        if tag.group != 0x0000 {
            return Err(CommandSetError::NotACommandElement { offset, tag });
        }
        let Length::Defined(length) = header.length else {
            return Err(CommandSetError::UndefinedLength { offset, tag });
        };
        if length % 2 != 0 {
            return Err(CommandSetError::OddLength {
                offset,
                tag,
                length,
            });
        }
        let value = usize::try_from(length)
            .ok()
            .and_then(|length| self.reader.read_bytes(length).ok())
            .ok_or_else(|| overrun(HEADER_LEN + u64::from(length)))?;
        Ok(Element { offset, tag, value })
    }
}

impl<'a> Iterator for Elements<'a> {
    type Item = Result<Element<'a>, CommandSetError>;

    fn next(&mut self) -> Option<Self::Item> {
        (!self.reader.is_empty()).then(|| self.read())
    }
}
