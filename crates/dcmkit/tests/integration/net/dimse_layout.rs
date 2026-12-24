//! The DIMSE-C messages byte for byte, written by hand from PS3.7 Tables 9.3-1 to 9.3-13, every
//! fault, what is kept as received, and what cannot be sent.

use dcmkit::core::{Tag, Uid};
use dcmkit::dictionary::tags;
use dcmkit::net::dimse::{
    CCancelRq, CEchoRq, CEchoRsp, CFindRq, CFindRsp, CGetRq, CGetRsp, CMoveRq, CMoveRsp, CStoreRq,
    CStoreRsp, Command, CommandEncodeError, CommandError, CommandField, CommandSet,
    CommandSetError, Detail, ErrorComment, ErrorCommentError, FieldError, Priority, Status,
    StatusClass, StatusDetail, SubOperations, decode, encode,
};
use dcmkit::net::negotiation::{AeTitleError, Name};

/// A SOP Class UID of odd length, which is padded.
const SOP_CLASS: &str = "1.2.3";
/// A SOP Instance UID of even length, which is not.
const SOP_INSTANCE: &str = "1.22";

const PENDING: Status = Status::from_code(0xFF00);

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn comment(text: &str) -> ErrorComment {
    ErrorComment::new(text).expect("a comment")
}

// Each line of the messages is one element: group, element, Value Length, value.

#[rustfmt::skip]
const C_ECHO_RQ: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 44, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x30, 0x00, // Command Field
    0x00, 0x00, 0x10, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x01, 0x01, // Command Data Set Type
];

#[rustfmt::skip]
const C_ECHO_RSP: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 54, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x30, 0x80, // Command Field
    0x00, 0x00, 0x20, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID Being Responded To
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x01, 0x01, // Command Data Set Type
    0x00, 0x00, 0x00, 0x09, 2, 0, 0, 0, 0x00, 0x00, // Status
];

#[rustfmt::skip]
const C_STORE_RQ: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 90, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x01, 0x00, // Command Field
    0x00, 0x00, 0x10, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID
    0x00, 0x00, 0x00, 0x07, 2, 0, 0, 0, 0x02, 0x00, // Priority
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x02, 0x01, // Command Data Set Type
    0x00, 0x00, 0x00, 0x10, 4, 0, 0, 0, b'1', b'.', b'2', b'2', // Affected SOP Instance UID
    // Move Originator Application Entity Title
    0x00, 0x00, 0x30, 0x10, 6, 0, 0, 0, b'M', b'O', b'V', b'E', b'R', b' ',
    0x00, 0x00, 0x31, 0x10, 2, 0, 0, 0, 0x78, 0x56, // Move Originator Message ID
];

/// With every field of a [`StatusDetail`] (PS3.7 §C.5.21 and §C.5.3).
#[rustfmt::skip]
const C_STORE_RSP: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 110, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x01, 0x80, // Command Field
    0x00, 0x00, 0x20, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID Being Responded To
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x01, 0x01, // Command Data Set Type
    0x00, 0x00, 0x00, 0x09, 2, 0, 0, 0, 0x10, 0x01, // Status
    // Offending Element: (0010,0020) and (7FE0,0010)
    0x00, 0x00, 0x01, 0x09, 8, 0, 0, 0, 0x10, 0x00, 0x20, 0x00, 0xE0, 0x7F, 0x10, 0x00,
    // Error Comment
    0x00, 0x00, 0x02, 0x09, 10, 0, 0, 0,
    b'd', b'i', b's', b'k', b' ', b'f', b'u', b'l', b'l', b' ',
    0x00, 0x00, 0x03, 0x09, 2, 0, 0, 0, 0xBC, 0x9A, // Error ID
    0x00, 0x00, 0x00, 0x10, 4, 0, 0, 0, b'1', b'.', b'2', b'2', // Affected SOP Instance UID
];

#[rustfmt::skip]
const C_FIND_RQ: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 54, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x20, 0x00, // Command Field
    0x00, 0x00, 0x10, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID
    0x00, 0x00, 0x00, 0x07, 2, 0, 0, 0, 0x00, 0x00, // Priority
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x02, 0x01, // Command Data Set Type
];

#[rustfmt::skip]
const C_FIND_RSP: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 54, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x20, 0x80, // Command Field
    0x00, 0x00, 0x20, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID Being Responded To
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x02, 0x01, // Command Data Set Type
    0x00, 0x00, 0x00, 0x09, 2, 0, 0, 0, 0x00, 0xFF, // Status
];

#[rustfmt::skip]
const C_GET_RQ: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 54, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x10, 0x00, // Command Field
    0x00, 0x00, 0x10, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID
    0x00, 0x00, 0x00, 0x07, 2, 0, 0, 0, 0x01, 0x00, // Priority
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x02, 0x01, // Command Data Set Type
];

#[rustfmt::skip]
const C_GET_RSP: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 94, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x10, 0x80, // Command Field
    0x00, 0x00, 0x20, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID Being Responded To
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x01, 0x01, // Command Data Set Type
    0x00, 0x00, 0x00, 0x09, 2, 0, 0, 0, 0x00, 0xFF, // Status
    0x00, 0x00, 0x20, 0x10, 2, 0, 0, 0, 0x01, 0x01, // Number of Remaining Sub-operations
    0x00, 0x00, 0x21, 0x10, 2, 0, 0, 0, 0x02, 0x00, // Number of Completed Sub-operations
    0x00, 0x00, 0x22, 0x10, 2, 0, 0, 0, 0x03, 0x00, // Number of Failed Sub-operations
    0x00, 0x00, 0x23, 0x10, 2, 0, 0, 0, 0x04, 0x00, // Number of Warning Sub-operations
];

#[rustfmt::skip]
const C_MOVE_RQ: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 68, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x21, 0x00, // Command Field
    0x00, 0x00, 0x10, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID
    0x00, 0x00, 0x00, 0x06, 6, 0, 0, 0, b'S', b'T', b'O', b'R', b'E', b' ', // Move Destination
    0x00, 0x00, 0x00, 0x07, 2, 0, 0, 0, 0x00, 0x00, // Priority
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x02, 0x01, // Command Data Set Type
];

#[rustfmt::skip]
const C_MOVE_RSP: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 84, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x02, 0x00, 6, 0, 0, 0, b'1', b'.', b'2', b'.', b'3', 0, // Affected SOP Class UID
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x21, 0x80, // Command Field
    0x00, 0x00, 0x20, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID Being Responded To
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x02, 0x01, // Command Data Set Type
    0x00, 0x00, 0x00, 0x09, 2, 0, 0, 0, 0x00, 0xB0, // Status
    0x00, 0x00, 0x21, 0x10, 2, 0, 0, 0, 0x02, 0x00, // Number of Completed Sub-operations
    0x00, 0x00, 0x22, 0x10, 2, 0, 0, 0, 0x03, 0x00, // Number of Failed Sub-operations
    0x00, 0x00, 0x23, 0x10, 2, 0, 0, 0, 0x04, 0x00, // Number of Warning Sub-operations
];

/// The same for C-FIND, C-GET and C-MOVE.
#[rustfmt::skip]
const C_CANCEL_RQ: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 30, 0, 0, 0, // Command Group Length
    0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0xFF, 0x0F, // Command Field
    0x00, 0x00, 0x20, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID Being Responded To
    0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x01, 0x01, // Command Data Set Type
];

const ALL: [&[u8]; 11] = [
    C_ECHO_RQ,
    C_ECHO_RSP,
    C_STORE_RQ,
    C_STORE_RSP,
    C_FIND_RQ,
    C_FIND_RSP,
    C_GET_RQ,
    C_GET_RSP,
    C_MOVE_RQ,
    C_MOVE_RSP,
    C_CANCEL_RQ,
];

/// An element for [`set`]: its tag and its value, of even length.
type Element = (Tag, Vec<u8>);

/// The command set of `elements`, whatever they are, with the right Command Group Length.
fn set(elements: &[Element]) -> Vec<u8> {
    let mut body = Vec::new();
    for (tag, value) in elements {
        body.extend(tag.group.to_le_bytes());
        body.extend(tag.element.to_le_bytes());
        body.extend(u32::try_from(value.len()).unwrap().to_le_bytes());
        body.extend(value);
    }
    let mut bytes = vec![0, 0, 0, 0, 4, 0, 0, 0];
    bytes.extend(u32::try_from(body.len()).unwrap().to_le_bytes());
    bytes.extend(body);
    bytes
}

/// The elements of a command set but its Command Group Length.
fn elements(message: &[u8]) -> Vec<Element> {
    let set = CommandSet::decode(message).expect("a command set");
    set.elements()
        .skip(1)
        .map(|(tag, value)| (tag, value.to_vec()))
        .collect()
}

/// `message` with another value for `tag`, or with one if it had none.
fn with(message: &[u8], tag: Tag, value: &[u8]) -> Vec<u8> {
    let mut elements = elements(message);
    elements.retain(|(other, _)| *other != tag);
    elements.push((tag, value.to_vec()));
    elements.sort_by_key(|(tag, _)| *tag);
    set(&elements)
}

/// `message` without `tag`.
fn without(message: &[u8], tag: Tag) -> Vec<u8> {
    let mut elements = elements(message);
    elements.retain(|(other, _)| *other != tag);
    set(&elements)
}

#[track_caller]
fn same(bytes: &[u8], message: impl Into<Command>) {
    let command = message.into();
    assert_eq!(decode(bytes), Ok(command.clone()));
    assert_eq!(encode(&command), Ok(bytes.to_vec()));

    let set = CommandSet::decode(bytes).expect("a command set");
    assert_eq!(command.to_set(), Ok(set.clone()));
    assert_eq!(set.command_field(), command.command_field());
    assert_eq!(set.has_data_set(), command.has_data_set());
    assert_eq!(set.as_bytes(), bytes);
}

#[track_caller]
fn set_fault(bytes: &[u8], error: CommandSetError, message: &str) {
    assert_eq!(CommandSet::decode(bytes), Err(error));
    assert_eq!(decode(bytes), Err(CommandError::Set(error)));
    assert_eq!(CommandError::Set(error).to_string(), message);
}

/// The command set can be read, the message cannot.
#[track_caller]
fn field_fault(bytes: &[u8], error: FieldError, message: &str) {
    let set = CommandSet::decode(bytes).expect("a command set");
    assert_eq!(Command::from_set(&set), Err(error));
    assert_eq!(decode(bytes), Err(CommandError::Field(error)));
    assert_eq!(CommandError::Field(error).to_string(), message);
}

#[track_caller]
fn refused(message: impl Into<Command>, error: CommandEncodeError, text: &str) {
    assert_eq!(encode(&message.into()), Err(error));
    assert_eq!(error.to_string(), text);
}

// Covers: REQ-NET-0004
// PS3.7 Tables 9.3-12 and 9.3-13.
#[test]
fn c_echo() {
    let request = CEchoRq::new(0x1234, uid(SOP_CLASS));
    same(C_ECHO_RQ, request.clone());
    same(C_ECHO_RSP, CEchoRsp::answering(&request, Status::SUCCESS));
}

// Covers: REQ-NET-0004
// PS3.7 Tables 9.3-1 and 9.3-2.
#[test]
fn c_store() {
    let mut request = CStoreRq::new(0x1234, uid(SOP_CLASS), uid(SOP_INSTANCE), Priority::Low);
    request.move_originator_ae_title = Some("MOVER".parse().unwrap());
    request.move_originator_message_id = Some(0x5678);
    same(C_STORE_RQ, request.clone());

    let mut response = CStoreRsp::answering(&request, Status::PROCESSING_FAILURE);
    response.detail = StatusDetail::new()
        .with_offending_elements([tags::PATIENT_ID, tags::PIXEL_DATA])
        .with_error_comment(comment("disk full"))
        .with_error_id(0x9ABC);
    same(C_STORE_RSP, response);
}

// Covers: REQ-NET-0004
// PS3.7 Tables 9.3-3 and 9.3-4.
#[test]
fn c_find() {
    let request = CFindRq::new(0x1234, uid(SOP_CLASS), Priority::Medium);
    same(C_FIND_RQ, request.clone());
    same(C_FIND_RSP, CFindRsp::answering(&request, PENDING));

    let last = CFindRsp::answering(&request, Status::SUCCESS);
    assert!(!last.has_identifier);
    assert!(encode(&last.into()).is_ok());
}

// Covers: REQ-NET-0004
// PS3.7 Tables 9.3-6 and 9.3-7.
#[test]
fn c_get() {
    let request = CGetRq::new(0x1234, uid(SOP_CLASS), Priority::High);
    same(C_GET_RQ, request.clone());

    let mut response = CGetRsp::answering(&request, PENDING);
    response.sub_operations = SubOperations {
        remaining: Some(0x0101),
        completed: Some(2),
        failed: Some(3),
        warning: Some(4),
    };
    same(C_GET_RSP, response);
}

// Covers: REQ-NET-0004
// PS3.7 Tables 9.3-9 and 9.3-10. The first lists the Move Destination after elements with higher
// tags, but it is sent in order.
#[test]
fn c_move() {
    let destination = "STORE".parse().unwrap();
    let request = CMoveRq::new(0x1234, uid(SOP_CLASS), Priority::Medium, destination);
    same(C_MOVE_RQ, request.clone());

    let mut response = CMoveRsp::answering(&request, Status::from_code(0xB000));
    response.sub_operations = SubOperations {
        remaining: None,
        completed: Some(2),
        failed: Some(3),
        warning: Some(4),
    };
    response.has_identifier = true;
    same(C_MOVE_RSP, response);
}

// Covers: REQ-NET-0004
// PS3.7 Tables 9.3-5, 9.3-8 and 9.3-11.
#[test]
fn c_cancel() {
    same(C_CANCEL_RQ, CCancelRq::new(0x1234));
}

// Covers: REQ-NET-0004
// Every element of every message is left out in turn. Those the message must have are named by the
// error (PS3.7 Tables 9.1-1 to 9.1-5), and the others are optional.
#[test]
fn every_missing_field() {
    let mandatory = |message: &[u8]| {
        let mut tags = vec![tags::COMMAND_FIELD, tags::COMMAND_DATA_SET_TYPE];
        tags.extend(match CommandSet::decode(message).unwrap().command_field() {
            CommandField::C_ECHO_RQ => vec![tags::MESSAGE_ID, tags::AFFECTED_SOP_CLASS_UID],
            CommandField::C_STORE_RQ => vec![
                tags::MESSAGE_ID,
                tags::AFFECTED_SOP_CLASS_UID,
                tags::AFFECTED_SOP_INSTANCE_UID,
                tags::PRIORITY,
            ],
            CommandField::C_FIND_RQ | CommandField::C_GET_RQ => {
                vec![
                    tags::MESSAGE_ID,
                    tags::AFFECTED_SOP_CLASS_UID,
                    tags::PRIORITY,
                ]
            }
            CommandField::C_MOVE_RQ => vec![
                tags::MESSAGE_ID,
                tags::AFFECTED_SOP_CLASS_UID,
                tags::PRIORITY,
                tags::MOVE_DESTINATION,
            ],
            CommandField::C_CANCEL_RQ => vec![tags::MESSAGE_ID_BEING_RESPONDED_TO],
            response => {
                assert!(response.is_response());
                vec![tags::MESSAGE_ID_BEING_RESPONDED_TO, tags::STATUS]
            }
        });
        tags
    };
    for message in ALL {
        let command = CommandSet::decode(message).unwrap().command_field();
        let mandatory = mandatory(message);
        for (tag, _) in elements(message) {
            let expected = match tag {
                tags::COMMAND_FIELD | tags::COMMAND_DATA_SET_TYPE => {
                    Some(CommandError::Set(CommandSetError::Missing { tag }))
                }
                _ if mandatory.contains(&tag) => {
                    Some(CommandError::Field(FieldError::Missing { command, tag }))
                }
                _ => None,
            };
            assert_eq!(
                decode(&without(message, tag)).err(),
                expected,
                "{command} without {tag}"
            );
        }
    }
    field_fault(
        &without(C_MOVE_RQ, tags::MOVE_DESTINATION),
        FieldError::Missing {
            command: CommandField::C_MOVE_RQ,
            tag: tags::MOVE_DESTINATION,
        },
        "C-MOVE-RQ without Move Destination (0000,0600)",
    );
}

// Covers: REQ-NET-0004
#[test]
fn a_message_with_only_what_it_must_have() {
    let mut response = elements(C_STORE_RSP);
    response.retain(|(tag, _)| {
        matches!(
            *tag,
            tags::COMMAND_FIELD
                | tags::MESSAGE_ID_BEING_RESPONDED_TO
                | tags::COMMAND_DATA_SET_TYPE
                | tags::STATUS
        )
    });
    let request = CStoreRq::new(0x1234, uid(SOP_CLASS), uid(SOP_INSTANCE), Priority::Low);
    let mut expected = CStoreRsp::answering(&request, Status::PROCESSING_FAILURE);
    expected.sop_class = None;
    expected.sop_instance = None;
    same(&set(&response), expected);

    let request = without(C_STORE_RQ, tags::MOVE_ORIGINATOR_MESSAGE_ID);
    let request = without(&request, tags::MOVE_ORIGINATOR_APPLICATION_ENTITY_TITLE);
    let expected = CStoreRq::new(0x1234, uid(SOP_CLASS), uid(SOP_INSTANCE), Priority::Low);
    same(&request, expected);
}

// Covers: REQ-NET-0004
// Every number of every message, but those of a StatusDetail, is 4 bytes long in turn, and empty.
#[test]
fn every_number_of_another_length() {
    for message in ALL {
        let command = CommandSet::decode(message).unwrap().command_field();
        let mut offset = 12;
        for (tag, value) in elements(message) {
            for length in [0, 4] {
                let error = decode(&with(message, tag, &vec![0; length])).err();
                let length = length as u64;
                match tag {
                    tags::COMMAND_FIELD | tags::COMMAND_DATA_SET_TYPE => {
                        let error = error.expect("an error");
                        let expected = CommandSetError::InvalidLength {
                            offset,
                            tag,
                            length,
                            required: 2,
                        };
                        assert_eq!(error, CommandError::Set(expected));
                    }
                    tags::MESSAGE_ID
                    | tags::MESSAGE_ID_BEING_RESPONDED_TO
                    | tags::PRIORITY
                    | tags::STATUS
                    | tags::MOVE_ORIGINATOR_MESSAGE_ID
                    | tags::NUMBER_OF_REMAINING_SUBOPERATIONS
                    | tags::NUMBER_OF_COMPLETED_SUBOPERATIONS
                    | tags::NUMBER_OF_FAILED_SUBOPERATIONS
                    | tags::NUMBER_OF_WARNING_SUBOPERATIONS => {
                        let expected = FieldError::InvalidLength {
                            command,
                            tag,
                            offset,
                            length,
                        };
                        assert_eq!(error, Some(CommandError::Field(expected)), "{command}");
                    }
                    tags::MOVE_DESTINATION | tags::MOVE_ORIGINATOR_APPLICATION_ENTITY_TITLE => {
                        assert!(error.is_some());
                    }
                    _ => assert_eq!(error, None, "{command} {tag}"),
                }
            }
            offset += 8 + value.len() as u64;
        }
    }
    field_fault(
        &with(C_FIND_RQ, tags::PRIORITY, &[0; 4]),
        FieldError::InvalidLength {
            command: CommandField::C_FIND_RQ,
            tag: tags::PRIORITY,
            offset: 46,
            length: 4,
        },
        "Priority (0000,0700) at byte offset 46 of the C-FIND-RQ is 4 bytes long, must be 2",
    );
}

// Covers: REQ-NET-0004
#[test]
fn malformed_titles() {
    let title = |tag, command, offset, error| FieldError::AeTitle {
        command,
        tag,
        offset,
        error,
    };
    let originator = tags::MOVE_ORIGINATOR_APPLICATION_ENTITY_TITLE;
    for empty in [&b""[..], b"  "] {
        field_fault(
            &with(C_STORE_RQ, originator, empty),
            title(
                originator,
                CommandField::C_STORE_RQ,
                78,
                AeTitleError::Empty,
            ),
            "Move Originator Application Entity Title (0000,1030) at byte offset 78 of the \
             C-STORE-RQ: AE title is empty or only spaces",
        );
    }
    let destination = |value: &[u8], error: AeTitleError| {
        field_fault(
            &with(C_MOVE_RQ, tags::MOVE_DESTINATION, value),
            title(tags::MOVE_DESTINATION, CommandField::C_MOVE_RQ, 46, error),
            &format!("Move Destination (0000,0600) at byte offset 46 of the C-MOVE-RQ: {error}"),
        );
    };
    let character = |byte, offset| AeTitleError::Character { byte, offset };
    destination(&[b'A'; 18], AeTitleError::TooLong { len: 18 });
    destination(b"A\\", character(b'\\', 1));
    destination(b"STORE\0", character(0, 5));
    destination(b"AB\xFFC", character(0xFF, 2));
    destination("\u{E4}".as_bytes(), character(0xC3, 0));

    let padded = decode(&with(C_MOVE_RQ, tags::MOVE_DESTINATION, b" STORE  "));
    assert_eq!(padded, decode(C_MOVE_RQ));
}

// Covers: REQ-NET-0004
#[test]
fn a_data_set_where_the_message_has_none() {
    for (message, command) in [
        (C_ECHO_RQ, CommandField::C_ECHO_RQ),
        (C_ECHO_RSP, CommandField::C_ECHO_RSP),
        (C_STORE_RSP, CommandField::C_STORE_RSP),
        (C_CANCEL_RQ, CommandField::C_CANCEL_RQ),
    ] {
        field_fault(
            &with(message, tags::COMMAND_DATA_SET_TYPE, &[0x02, 0x01]),
            FieldError::UnexpectedDataSet { command },
            &format!("{command} with a data set, which it cannot have"),
        );
    }
    for (message, command) in [
        (C_STORE_RQ, CommandField::C_STORE_RQ),
        (C_FIND_RQ, CommandField::C_FIND_RQ),
        (C_GET_RQ, CommandField::C_GET_RQ),
        (C_MOVE_RQ, CommandField::C_MOVE_RQ),
    ] {
        field_fault(
            &with(message, tags::COMMAND_DATA_SET_TYPE, &[0x01, 0x01]),
            FieldError::MissingDataSet { command },
            &format!("{command} without a data set"),
        );
    }
}

// Covers: REQ-NET-0004
// PS3.7 Table E.1-1: "any other value indicates a Data Set is included".
#[test]
fn any_other_data_set_type_means_a_data_set() {
    for value in [[0x00, 0x00], [0x01, 0x00], [0x00, 0x01], [0xFF, 0xFF]] {
        let received = with(C_FIND_RQ, tags::COMMAND_DATA_SET_TYPE, &value);
        assert_eq!(decode(&received), decode(C_FIND_RQ));
    }
}

// Covers: REQ-NET-0004
#[test]
fn a_faulty_structure() {
    // An element that goes past the end, and a header that does.
    let error = CommandSetError::ElementOverrun {
        offset: 46,
        needed: 10,
        remaining: 9,
    };
    let message = "element at byte offset 46 takes 10 bytes, 9 are left";
    set_fault(&C_ECHO_RQ[..C_ECHO_RQ.len() - 1], error, message);
    let error = CommandSetError::ElementOverrun {
        offset: 46,
        needed: 8,
        remaining: 7,
    };
    let message = "element at byte offset 46 takes 8 bytes, 7 are left";
    set_fault(&C_ECHO_RQ[..C_ECHO_RQ.len() - 3], error, message);

    // The largest length there is.
    let mut bytes = C_ECHO_RQ.to_vec();
    bytes[16..20].copy_from_slice(&[0xFE, 0xFF, 0xFF, 0xFF]);
    let error = CommandSetError::ElementOverrun {
        offset: 12,
        needed: 0x1_0000_0006,
        remaining: 44,
    };
    let message = "element at byte offset 12 takes 4294967302 bytes, 44 are left";
    set_fault(&bytes, error, message);

    bytes[16..20].copy_from_slice(&[0xFF; 4]);
    let (offset, tag) = (12, tags::AFFECTED_SOP_CLASS_UID);
    let error = CommandSetError::UndefinedLength { offset, tag };
    let message = "Affected SOP Class UID (0000,0002) at byte offset 12 has undefined length";
    set_fault(&bytes, error, message);

    bytes[16..20].copy_from_slice(&[5, 0, 0, 0]);
    let error = CommandSetError::OddLength {
        offset,
        tag,
        length: 5,
    };
    let message = "Affected SOP Class UID (0000,0002) at byte offset 12 has odd length 5";
    set_fault(&bytes, error, message);

    // A data set after the command set.
    let mut more = elements(C_ECHO_RQ);
    more.push((tags::PATIENT_ID, b"42".to_vec()));
    let error = CommandSetError::NotACommandElement {
        offset: 56,
        tag: tags::PATIENT_ID,
    };
    let message = "(0010,0020) at byte offset 56 is no command element, its group number is not \
                   0000";
    set_fault(&set(&more), error, message);
}

// Covers: REQ-NET-0004
#[test]
fn elements_out_of_order_or_twice() {
    let mut swapped = elements(C_ECHO_RQ);
    swapped.swap(0, 1);
    let error = CommandSetError::OutOfOrder {
        offset: 22,
        tag: tags::AFFECTED_SOP_CLASS_UID,
        after: tags::COMMAND_FIELD,
    };
    let message = "Affected SOP Class UID (0000,0002) at byte offset 22 comes after (0000,0100)";
    set_fault(&set(&swapped), error, message);

    let mut twice = elements(C_ECHO_RQ);
    twice.insert(1, twice[0].clone());
    let error = CommandSetError::Duplicate {
        offset: 26,
        tag: tags::AFFECTED_SOP_CLASS_UID,
    };
    let message = "second Affected SOP Class UID (0000,0002) at byte offset 26";
    set_fault(&set(&twice), error, message);

    let unknown = Tag::new(0x0000, 0x9999);
    let more = [(unknown, Vec::new()), (unknown, Vec::new())];
    let error = CommandSetError::Duplicate {
        offset: 20,
        tag: unknown,
    };
    let message = "second element (0000,9999) at byte offset 20";
    set_fault(&set(&more), error, message);
}

// Covers: REQ-NET-0004
#[test]
fn a_faulty_group_length() {
    let tag = tags::COMMAND_GROUP_LENGTH;
    let message = "command set without Command Group Length (0000,0000)";
    for bytes in [&[][..], &C_ECHO_RQ[12..]] {
        set_fault(bytes, CommandSetError::Missing { tag }, message);
    }

    for stated in [0, 43, 45, u32::MAX] {
        let mut bytes = C_ECHO_RQ.to_vec();
        bytes[8..12].copy_from_slice(&stated.to_le_bytes());
        let error = CommandSetError::GroupLength { stated, actual: 44 };
        let message =
            format!("Command Group Length (0000,0000) is {stated}, but 44 bytes follow it");
        set_fault(&bytes, error, &message);
    }

    let mut bytes = C_ECHO_RQ.to_vec();
    bytes.splice(4..12, [2, 0, 0, 0, 44, 0]);
    let error = CommandSetError::InvalidLength {
        offset: 0,
        tag,
        length: 2,
        required: 4,
    };
    let message = "Command Group Length (0000,0000) at byte offset 0 is 2 bytes long, must be 4";
    set_fault(&bytes, error, message);
}

// Covers: REQ-NET-0004
// The SCP decides about them, so they are no error.
#[test]
fn malformed_uids_are_kept_as_received() {
    let instance = |value: &[u8]| {
        let bytes = with(C_STORE_RQ, tags::AFFECTED_SOP_INSTANCE_UID, value);
        match decode(&bytes) {
            Ok(Command::CStoreRq(request)) => request.sop_instance,
            other => panic!("{other:?}"),
        }
    };
    let invalid = |value: &[u8]| Name::Invalid(value.to_vec());
    assert_eq!(instance(b"1.2.3\0"), Name::Valid(uid("1.2.3")));
    // Malformed but UI text: its padding is taken off as a UID's is.
    for (value, unpadded) in [(&b"1.023\0"[..], &b"1.023"[..]), (b"1..2", b"1..2")] {
        assert_eq!(instance(value), invalid(unpadded), "{value:?}");
    }
    for value in [
        &b""[..],
        b"1.02",
        // The padding stays with what is no UI text.
        b"1.2.03.4\0\0",
        // A UID of even length is not padded, and spaces are no padding.
        b"1.22\0\0",
        b"1.2.3 ",
        b"\0\0",
        b"caf\xC3\xA9\0",
    ] {
        assert_eq!(instance(value), invalid(value), "{value:?}");
    }

    // A UID of the greatest length, and one longer than that.
    let longest = format!("1.{}", "2".repeat(62));
    assert_eq!(instance(longest.as_bytes()), Name::Valid(uid(&longest)));
    let longer = format!("1.{}", "2".repeat(64)).into_bytes();
    assert_eq!(instance(&longer), invalid(&longer));

    // An optional one that is there, but empty, is not the same as none.
    let received = decode(&with(C_ECHO_RSP, tags::AFFECTED_SOP_CLASS_UID, b""));
    let Ok(Command::CEchoRsp(response)) = received else {
        panic!("{received:?}");
    };
    assert_eq!(response.sop_class, Some(invalid(b"")));
}

// Covers: REQ-NET-0004
#[test]
fn a_response_repeats_no_malformed_uid() {
    let bytes = with(C_STORE_RQ, tags::AFFECTED_SOP_INSTANCE_UID, b"1.02");
    let Ok(Command::CStoreRq(request)) = decode(&bytes) else {
        panic!("a C-STORE-RQ");
    };
    let response = CStoreRsp::answering(&request, Status::INVALID_SOP_INSTANCE);
    assert_eq!(response.sop_class, Some(uid(SOP_CLASS).into()));
    assert_eq!(response.sop_instance, None);
    assert!(encode(&response.into()).is_ok());
}

// Covers: REQ-NET-0004
// They explain a failure, and must not hide it.
#[test]
fn malformed_details_are_kept_as_received() {
    let detail = |tag, value: &[u8]| match decode(&with(C_STORE_RSP, tag, value)) {
        Ok(Command::CStoreRsp(response)) => {
            assert_eq!(response.status, Status::PROCESSING_FAILURE);
            response.detail
        }
        other => panic!("{other:?}"),
    };
    for value in [&b""[..], b"\x10\x00", b"\x10\x00\x20\x00\x10\x00"] {
        let elements = detail(tags::OFFENDING_ELEMENT, value).offending_elements;
        assert_eq!(elements, Some(Detail::Invalid(value.to_vec())));
    }
    for value in [&b""[..], b"\x01\x00\x00\x00"] {
        let id = detail(tags::ERROR_ID, value).error_id;
        assert_eq!(id, Some(Detail::Invalid(value.to_vec())));
    }
    for value in [
        &[b'x'; 66][..],
        b"C:\\x",
        b"a\nb ",
        b"\x1B$",
        b"voll\xE4\xDF",
    ] {
        let comment = detail(tags::ERROR_COMMENT, value).error_comment;
        assert_eq!(comment, Some(Detail::Invalid(value.to_vec())));
        assert_eq!(comment.unwrap().valid(), None);
    }
    // Spaces are padding, and what is left fits.
    for (value, text) in [(&b""[..], ""), (b"  ", ""), (b"  a b ", "a b")] {
        let read = detail(tags::ERROR_COMMENT, value).error_comment;
        assert_eq!(read, Some(Detail::Valid(comment(text))));
    }
}

// Covers: REQ-NET-0004
#[test]
fn received_text_is_shown_escaped_and_cut_off() {
    let shown = |bytes: &[u8]| Detail::<ErrorComment>::Invalid(bytes.to_vec()).to_string();
    assert_eq!(shown(b"a\nb\x1B\xE4"), r#""a\nb\x1b\xe4""#);
    let long = vec![b'x'; 1000];
    let expected = format!("\"{}\"... (1000 bytes)", "x".repeat(64));
    assert_eq!(shown(&long), expected);
    assert_eq!(shown(&long[..64]), format!("\"{}\"", "x".repeat(64)));
    let detail = Detail::<u16>::Invalid(long);
    assert_eq!(format!("{detail:?}"), format!("Invalid({expected})"));

    let valid = Detail::Valid(comment("disk full"));
    assert_eq!(valid.to_string(), "disk full");
    assert_eq!(format!("{valid:?}"), r#"Valid(ErrorComment("disk full"))"#);

    let set = CommandSet::decode(C_STORE_RQ).unwrap();
    assert_eq!(
        format!("{set:?}"),
        "CommandSet { command_field: CommandField(C-STORE-RQ), message_id: Some(4660), \
         has_data_set: true, bytes: 102 bytes }"
    );
}

// Covers: REQ-NET-0004
#[test]
fn what_a_comment_can_be() {
    let longest = "x".repeat(64);
    assert_eq!(comment(&longest).as_str(), longest);
    assert_eq!(comment(&format!(" {longest}  ")).as_str(), longest);
    let error = ErrorComment::new(&"x".repeat(65)).unwrap_err();
    assert_eq!(error, ErrorCommentError::TooLong { len: 65 });
    assert_eq!(
        error.to_string(),
        "error comment is 65 bytes long, more than the maximum of 64"
    );

    for byte in 0x00..=0x7F_u8 {
        let text = format!(" a{}b", char::from(byte));
        let allowed = (0x20..=0x7E).contains(&byte) && byte != b'\\';
        let expected = ErrorCommentError::Character { byte, offset: 2 };
        assert_eq!(
            ErrorComment::new(&text).err(),
            (!allowed).then_some(expected)
        );
    }
    let error = ErrorComment::new("\u{E4}").unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid character 0xc3 at offset 0 of the error comment"
    );
}

// Covers: REQ-NET-0004
// They change nothing for the receiver, and stay in the command set.
#[test]
fn elements_that_are_not_part_of_the_message() {
    let unknown = Tag::new(0x0000, 0x9999);
    for (message, tag, value) in [
        // The Message ID that a response once could have (PS3.7 §9.1.1.1.1).
        (C_STORE_RSP, tags::MESSAGE_ID, &[7, 0][..]),
        (C_ECHO_RQ, tags::COMMAND_LENGTH_TO_END, &[0; 4]),
        (C_ECHO_RQ, tags::STATUS, &[]),
        (C_ECHO_RQ, unknown, b"more"),
    ] {
        let bytes = with(message, tag, value);
        assert_eq!(decode(&bytes), decode(message));
        assert_eq!(CommandSet::decode(message).unwrap().get(tag), None);
        assert_eq!(CommandSet::decode(&bytes).unwrap().get(tag), Some(value));
    }
}

// Covers: REQ-NET-0004
#[test]
fn an_undefined_priority() {
    let received = decode(&with(C_FIND_RQ, tags::PRIORITY, &[3, 0]));
    let Ok(Command::CFindRq(request)) = received else {
        panic!("{received:?}");
    };
    assert_eq!(request.priority, Priority::Other(3));
    let error = CommandEncodeError::UndefinedPriority { priority: 3 };
    refused(request, error, "undefined priority 0003H");
    for code in 0..5 {
        assert_eq!(Priority::from_code(code).code(), code);
    }
}

// Covers: REQ-NET-0004
// What a response says about sub-operations and Identifiers is read whatever its status.
#[test]
fn responses_that_do_not_fit_their_status() {
    let success = [0, 0];
    let received = decode(&with(C_FIND_RSP, tags::STATUS, &success));
    let Ok(Command::CFindRsp(response)) = received else {
        panic!("{received:?}");
    };
    assert!(response.has_identifier);
    let status = Status::SUCCESS;
    let error = CommandEncodeError::UnexpectedIdentifier { status };
    let text = "C-FIND-RSP with status 0000H has an identifier, only a pending one can";
    refused(response, error, text);

    let received = decode(&with(C_FIND_RSP, tags::COMMAND_DATA_SET_TYPE, &[1, 1]));
    let Ok(Command::CFindRsp(response)) = received else {
        panic!("{received:?}");
    };
    assert!(!response.has_identifier);
    let error = CommandEncodeError::MissingIdentifier { status: PENDING };
    let text = "C-FIND-RSP with the pending status FF00H has no identifier";
    refused(response, error, text);

    let received = decode(&with(C_GET_RSP, tags::STATUS, &success));
    let Ok(Command::CGetRsp(response)) = received else {
        panic!("{received:?}");
    };
    assert_eq!(response.sub_operations.remaining, Some(0x0101));
    let command = CommandField::C_GET_RSP;
    let error = CommandEncodeError::UnexpectedRemaining { command, status };
    let text = "C-GET-RSP with status 0000H has a number of remaining sub-operations";
    refused(response, error, text);

    let received = decode(&with(C_MOVE_RSP, tags::STATUS, &[0x01, 0xFF]));
    let Ok(Command::CMoveRsp(response)) = received else {
        panic!("{received:?}");
    };
    let error = CommandEncodeError::MissingSubOperations {
        command: CommandField::C_MOVE_RSP,
        status: Status::from_code(0xFF01),
        tag: tags::NUMBER_OF_REMAINING_SUBOPERATIONS,
    };
    let text = "C-MOVE-RSP with the pending status FF01H without Number of Remaining \
                Sub-operations (0000,1020)";
    refused(response, error, text);
}

// Covers: REQ-NET-0004
// PS3.7 §9.1.3.1.7 to §9.1.3.1.10, and the same for C-MOVE.
#[test]
fn which_numbers_of_sub_operations_can_be_sent() {
    let get = CGetRq::new(1, uid(SOP_CLASS), Priority::Medium);
    let destination = "STORE".parse().unwrap();
    let retrieve = CMoveRq::new(1, uid(SOP_CLASS), Priority::Medium, destination);
    for code in [0x0000, 0xFE00, 0xFF00, 0xFF01, 0xB000, 0xA702, 0x0122] {
        let status = Status::from_code(code);
        for present in 0..16 {
            let number = |bit: u16| (present & bit != 0).then_some(bit);
            let sub_operations = SubOperations {
                remaining: number(1),
                completed: number(2),
                failed: number(4),
                warning: number(8),
            };
            let allowed = match status.class() {
                StatusClass::Pending => present == 15,
                StatusClass::Cancel => true,
                _ => present & 1 == 0,
            };
            let mut response = CGetRsp::answering(&get, status);
            response.sub_operations = sub_operations;
            assert_eq!(encode(&response.into()).is_ok(), allowed, "{status}");
            let mut response = CMoveRsp::answering(&retrieve, status);
            response.sub_operations = sub_operations;
            assert_eq!(encode(&response.into()).is_ok(), allowed, "{status}");
        }
    }
}

// Covers: REQ-NET-0004
#[test]
fn what_cannot_be_sent() {
    let request = CStoreRq::new(1, uid(SOP_CLASS), uid(SOP_INSTANCE), Priority::Medium);

    // Not even if it holds a UID.
    let mut malformed = request.clone();
    malformed.sop_instance = Name::Invalid(b"1.2".to_vec());
    let error = CommandEncodeError::InvalidName {
        tag: tags::AFFECTED_SOP_INSTANCE_UID,
    };
    let text = "malformed UID in Affected SOP Instance UID (0000,1000)";
    refused(malformed, error, text);

    let status = Status::from_code(0x0300);
    let error = CommandEncodeError::UnassignedStatus { status };
    let text = "status 0300H is in none of the status classes";
    refused(CStoreRsp::answering(&request, status), error, text);

    let with_detail = |change: fn(&mut StatusDetail)| {
        let mut response = CStoreRsp::answering(&request, Status::PROCESSING_FAILURE);
        change(&mut response.detail);
        response
    };
    let response = with_detail(|detail| {
        detail.offending_elements = Some(Detail::Invalid(vec![0x10, 0, 0x20, 0]));
    });
    let tag = tags::OFFENDING_ELEMENT;
    let text = "malformed Offending Element (0000,0901)";
    refused(response, CommandEncodeError::InvalidDetail { tag }, text);
    let response = with_detail(|detail| {
        detail.error_comment = Some(Detail::Invalid(b"text".to_vec()));
    });
    let tag = tags::ERROR_COMMENT;
    let text = "malformed Error Comment (0000,0902)";
    refused(response, CommandEncodeError::InvalidDetail { tag }, text);
    let response = with_detail(|detail| detail.error_id = Some(Detail::Invalid(vec![1, 0])));
    let tag = tags::ERROR_ID;
    let text = "malformed Error ID (0000,0903)";
    refused(response, CommandEncodeError::InvalidDetail { tag }, text);

    let response = with_detail(|detail| *detail = StatusDetail::new().with_offending_elements([]));
    let text = "Offending Element (0000,0901) without a tag";
    refused(response, CommandEncodeError::NoOffendingElement, text);

    // The command set of a message that has a type goes through that type.
    let other = Command::Other(CommandSet::decode(C_STORE_RQ).unwrap());
    let command = CommandField::C_STORE_RQ;
    let text = "C-STORE-RQ as a command without a type";
    refused(other, CommandEncodeError::NotOther { command }, text);

    let error = CommandEncodeError::TooLong { length: 1 << 32 };
    assert_eq!(
        error.to_string(),
        "command of 4294967296 bytes, at most 4294967295 can be sent"
    );
}

// Covers: REQ-NET-0004, REQ-SVC-0007
// The Affected SOP Instance UID of a stored file may be malformed, yet UI text (PS3.5 §9.1, PS3.5
// Table 6.2-1): sent as it is where the request allows it, and only there.
#[test]
fn a_c_store_rq_may_allow_a_malformed_sop_instance_that_is_ui_text() {
    let request = CStoreRq::new(1, uid(SOP_CLASS), uid(SOP_INSTANCE), Priority::Medium);
    let refusal = CommandEncodeError::InvalidName {
        tag: tags::AFFECTED_SOP_INSTANCE_UID,
    };
    let with = |bytes: &[u8], allow: bool| {
        let mut request = request.clone();
        request.sop_instance = Name::Invalid(bytes.to_vec());
        request.allow_malformed_sop_instance = allow;
        request
    };
    let longest = format!("1..{}", "2".repeat(61)).into_bytes();
    assert_eq!(longest.len(), 64);
    for (bytes, padded) in [
        // An empty component, of odd length: padded with a NUL, as a UID is.
        (&b"1.2..34"[..], &b"1.2..34\0"[..]),
        // A leading zero, of even length: as it is.
        (b"1.02.3", b"1.02.3"),
        (b".", b".\0"),
        (&longest, &longest),
    ] {
        // Refused unless allowed.
        assert_eq!(
            encode(&with(bytes, false).into()),
            Err(refusal),
            "{bytes:?}"
        );
        let set = encode(&with(bytes, true).into()).expect("sent");
        // The element: tag, Value Length, value (PS3.5 §7.1.3).
        let length = u8::try_from(padded.len()).expect("short");
        let mut element = vec![0x00, 0x00, 0x00, 0x10, length, 0, 0, 0];
        element.extend_from_slice(padded);
        assert!(
            set.windows(element.len()).any(|window| window == element),
            "{bytes:?}"
        );
        // The peer reads it back as it was given, without the NUL that pads it (PS3.5 §9.1).
        let Ok(Command::CStoreRq(received)) = decode(set.as_slice()) else {
            panic!("a C-STORE-RQ");
        };
        assert_eq!(received.sop_instance, Name::Invalid(bytes.to_vec()));
        assert!(!received.allow_malformed_sop_instance);
    }
    // A UID is sent as ever.
    let mut allowed = request.clone();
    allowed.allow_malformed_sop_instance = true;
    assert_eq!(encode(&allowed.into()), encode(&request.clone().into()));

    // What is no UI text stays refused: another character, padding, empty, too long.
    let longer = format!("1..{}", "2".repeat(62)).into_bytes();
    for bytes in [
        &b"1.2.a"[..],
        b"1.2.3\0",
        b"1.2 ",
        b"",
        b"caf\xC3\xA9",
        &longer,
    ] {
        assert_eq!(encode(&with(bytes, true).into()), Err(refusal), "{bytes:?}");
    }

    // The leniency is the SOP Instance's only: never a malformed SOP Class.
    let mut class = with(b"1.2..34", true);
    class.sop_class = Name::Invalid(b"1.2..3".to_vec());
    let tag = tags::AFFECTED_SOP_CLASS_UID;
    assert_eq!(
        encode(&class.into()),
        Err(CommandEncodeError::InvalidName { tag })
    );
}

/// An N-CREATE-RQ (PS3.7 §10.3.5.1), which has no type here, with a data set.
fn n_create_rq() -> Vec<u8> {
    set(&[
        (tags::AFFECTED_SOP_CLASS_UID, b"1.2.3\0".to_vec()),
        (tags::COMMAND_FIELD, vec![0x40, 0x01]),
        (tags::MESSAGE_ID, vec![0x34, 0x12]),
        (tags::COMMAND_DATA_SET_TYPE, vec![0x00, 0x00]),
    ])
}

// Covers: REQ-NET-0004
#[test]
fn an_unknown_command_is_kept() {
    for (code, name) in [(0x0140_u16, "N-CREATE-RQ"), (0x0999, "0999H")] {
        let bytes = with(&n_create_rq(), tags::COMMAND_FIELD, &code.to_le_bytes());
        let set = CommandSet::decode(&bytes).unwrap();
        assert_eq!(set.command_field().to_string(), name);
        assert_eq!(set.message_id(), Some(0x1234));
        assert_eq!(set.message_id_being_responded_to(), None);
        let command = Command::Other(set);
        assert!(command.has_data_set());
        assert_eq!(command.command_field(), CommandField::from_code(code));
        assert_eq!(decode(&bytes), Ok(command.clone()));
        assert_eq!(encode(&command), Ok(bytes));
    }
}

// Covers: REQ-NET-0004
#[test]
fn the_refusal_of_a_request() {
    let set = CommandSet::decode(&n_create_rq()).unwrap();
    let refusal = set.refusal(Status::UNRECOGNIZED_OPERATION).unwrap();
    #[rustfmt::skip]
    let expected: &[u8] = &[
        0x00, 0x00, 0x00, 0x00, 4, 0, 0, 0, 40, 0, 0, 0, // Command Group Length
        0x00, 0x00, 0x00, 0x01, 2, 0, 0, 0, 0x40, 0x81, // Command Field
        0x00, 0x00, 0x20, 0x01, 2, 0, 0, 0, 0x34, 0x12, // Message ID Being Responded To
        0x00, 0x00, 0x00, 0x08, 2, 0, 0, 0, 0x01, 0x01, // Command Data Set Type
        0x00, 0x00, 0x00, 0x09, 2, 0, 0, 0, 0x11, 0x02, // Status
    ];
    assert_eq!(refusal.as_bytes(), expected);
    assert_eq!(CommandSet::decode(expected), Ok(refusal.clone()));
    assert_eq!(refusal.command_field(), CommandField::N_CREATE_RSP);
    assert!(!refusal.has_data_set());

    // A known request with a faulty field.
    let faulty = with(C_MOVE_RQ, tags::MOVE_DESTINATION, b"");
    let set = CommandSet::decode(&faulty).unwrap();
    assert!(Command::from_set(&set).is_err());
    let refusal = set.refusal(Status::PROCESSING_FAILURE).unwrap();
    let Ok(Command::CMoveRsp(response)) = Command::from_set(&refusal) else {
        panic!("a C-MOVE-RSP");
    };
    assert_eq!(response.message_id_being_responded_to, 0x1234);
    assert_eq!(response.status, Status::PROCESSING_FAILURE);
}

// Covers: REQ-NET-0004
#[test]
fn what_has_no_refusal() {
    let refusal = |bytes: &[u8], status| CommandSet::decode(bytes).unwrap().refusal(status);
    let failure = Status::UNRECOGNIZED_OPERATION;
    assert!(refusal(C_ECHO_RQ, failure).is_some());

    // Responses, even with the retired Message ID, and a cancel request, even with one.
    let response = with(C_ECHO_RSP, tags::MESSAGE_ID, &[7, 0]);
    let unknown = with(&response, tags::COMMAND_FIELD, &[0x99, 0x89]);
    let cancel = with(C_CANCEL_RQ, tags::MESSAGE_ID, &[7, 0]);
    for bytes in [&response, &unknown, &cancel] {
        assert_eq!(refusal(bytes, failure), None);
    }

    // Without a Message ID that can be repeated.
    assert_eq!(
        refusal(&without(C_ECHO_RQ, tags::MESSAGE_ID), failure),
        None
    );
    let four_bytes = with(C_ECHO_RQ, tags::MESSAGE_ID, &[7, 0, 0, 0]);
    assert_eq!(refusal(&four_bytes, failure), None);

    // A status that refuses nothing, or that cannot be sent.
    for code in [0x0000, 0xFF00, 0xFE00, 0xB000, 0x0300] {
        assert_eq!(refusal(C_ECHO_RQ, Status::from_code(code)), None);
    }
}

// Covers: REQ-NET-0004
// The limits of the ranges in the table of PS3.7 Annex C. `dimse_standard.rs` has every code.
#[test]
fn status_classes_at_their_limits() {
    for (class, codes) in [
        (StatusClass::Success, &[0x0000_u16][..]),
        (
            StatusClass::Warning,
            &[0x0001, 0x0107, 0x0116, 0xB000, 0xBFFF],
        ),
        (
            StatusClass::Failure,
            &[
                0x0100, 0x0106, 0x0108, 0x0115, 0x0117, 0x01FF, 0x0200, 0x02FF, 0xA000, 0xAFFF,
                0xC000, 0xCFFF,
            ],
        ),
        (StatusClass::Cancel, &[0xFE00]),
        (StatusClass::Pending, &[0xFF00, 0xFF01]),
        (
            StatusClass::Unassigned,
            &[
                0x0002, 0x00FF, 0x0300, 0x9FFF, 0xD000, 0xFDFF, 0xFE01, 0xFEFF, 0xFF02, 0xFFFF,
            ],
        ),
    ] {
        for code in codes {
            let status = Status::from_code(*code);
            assert_eq!(status.class(), class, "{status}");
            assert_eq!(status.code(), *code);
        }
    }
    assert_eq!(format!("{:?}", Status::CANCEL), "Status(FE00H)");
}
