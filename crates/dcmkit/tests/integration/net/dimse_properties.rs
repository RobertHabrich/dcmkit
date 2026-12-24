//! Properties of the DIMSE codec: every message that can be sent comes back, and no input makes
//! decoding panic.

use std::collections::BTreeMap;

use dcmkit::core::{Tag, Uid};
use dcmkit::dictionary::{entries, tags};
use dcmkit::net::dimse::{
    CCancelRq, CEchoRq, CEchoRsp, CFindRq, CFindRsp, CGetRq, CGetRsp, CMoveRq, CMoveRsp, CStoreRq,
    CStoreRsp, Command, CommandError, CommandField, CommandSet, ErrorComment, Priority, Status,
    StatusClass, StatusDetail, SubOperations, decode, encode,
};
use dcmkit::net::negotiation::{AeTitle, Name};
use dcmkit_test_support::proptest_config;
use proptest::collection::{btree_map, vec};
use proptest::option;
use proptest::prelude::*;
use proptest::sample::{Index, select};

/// The longest value generated for an unknown element, in 16-bit words.
const MAX_WORDS: usize = if cfg!(miri) { 4 } else { 40 };

fn uid() -> impl Strategy<Value = Uid> {
    "[0-2](\\.(0|[1-9][0-9]{0,8})){0,6}".prop_map(|text| Uid::new(&text).expect("a UID"))
}

/// A UID for a request that is only answered, where the response gets another.
fn any_uid() -> Uid {
    Uid::new("1.2").expect("a UID")
}

/// The UID of a response, which need not have one.
fn name() -> impl Strategy<Value = Option<Name>> {
    option::of(uid().prop_map(Name::from))
}

fn title() -> impl Strategy<Value = AeTitle> {
    "[ -\\[\\]-~]{0,15}[!-\\[\\]-~]".prop_map(|title| AeTitle::new(&title).expect("a title"))
}

fn priority() -> impl Strategy<Value = Priority> {
    select(vec![Priority::Medium, Priority::High, Priority::Low])
}

/// A status that can be sent, of all classes.
fn status() -> impl Strategy<Value = Status> {
    prop_oneof![
        Just(0x0000_u16),
        Just(0xFE00),
        0xFF00..=0xFF01_u16,
        0x0100..=0x02FF_u16,
        0xA000..=0xCFFF_u16,
        Just(0x0001),
    ]
    .prop_map(Status::from_code)
}

/// A tag of the dictionary.
fn tag() -> impl Strategy<Value = Tag> {
    any::<Index>().prop_map(|index| entries()[index.index(entries().len())].tag)
}

fn detail() -> impl Strategy<Value = StatusDetail> {
    let comment = "[ -\\[\\]-~]{0,64}".prop_map(|text| ErrorComment::new(&text).expect("valid"));
    (
        option::of(vec(tag(), 1..5)),
        option::of(comment),
        option::of(any::<u16>()),
    )
        .prop_map(|(elements, comment, id)| {
            let mut detail = StatusDetail::new();
            if let Some(elements) = elements {
                detail = detail.with_offending_elements(elements);
            }
            if let Some(comment) = comment {
                detail = detail.with_error_comment(comment);
            }
            if let Some(id) = id {
                detail = detail.with_error_id(id);
            }
            detail
        })
}

/// What the responses have in common: Message ID Being Responded To, Affected SOP Class UID,
/// status and its detail.
fn response() -> BoxedStrategy<(u16, Option<Name>, Status, StatusDetail)> {
    (any::<u16>(), name(), status(), detail()).boxed()
}

/// [`response`] with the numbers of sub-operations that go with the status, and whether an
/// Identifier follows.
fn retrieve_response() -> impl Strategy<
    Value = (
        (u16, Option<Name>, Status, StatusDetail),
        SubOperations,
        bool,
    ),
> {
    let numbers = any::<[(bool, u16); 4]>();
    (response(), numbers, any::<bool>()).prop_map(|(response, numbers, has_identifier)| {
        let class = response.2.class();
        let [remaining, completed, failed, warning] = numbers
            .map(|(present, number)| (present || class == StatusClass::Pending).then_some(number));
        let may_remain = matches!(class, StatusClass::Pending | StatusClass::Cancel);
        let numbers = SubOperations {
            remaining: remaining.filter(|_| may_remain),
            completed,
            failed,
            warning,
        };
        (response, numbers, has_identifier)
    })
}

// Boxed, as one value with the states of all these strategies overflows the stack of a test thread.
fn request() -> BoxedStrategy<Command> {
    let request = || (any::<u16>(), uid(), priority());
    prop_oneof![
        (any::<u16>(), uid()).prop_map(|(id, sop_class)| CEchoRq::new(id, sop_class).into()),
        (
            request(),
            uid(),
            option::of(title()),
            option::of(any::<u16>())
        )
            .prop_map(
                |((id, sop_class, priority), sop_instance, title, originator)| {
                    let mut request = CStoreRq::new(id, sop_class, sop_instance, priority);
                    request.move_originator_ae_title = title;
                    request.move_originator_message_id = originator;
                    request.into()
                }
            ),
        request()
            .prop_map(|(id, sop_class, priority)| { CFindRq::new(id, sop_class, priority).into() }),
        request()
            .prop_map(|(id, sop_class, priority)| { CGetRq::new(id, sop_class, priority).into() }),
        (request(), title()).prop_map(|((id, sop_class, priority), destination)| {
            CMoveRq::new(id, sop_class, priority, destination).into()
        }),
        any::<u16>().prop_map(|id| CCancelRq::new(id).into()),
    ]
    .boxed()
}

fn answer() -> BoxedStrategy<Command> {
    prop_oneof![
        response().prop_map(|(id, sop_class, status, detail)| {
            let mut message = CEchoRsp::answering(&CEchoRq::new(id, any_uid()), status);
            message.sop_class = sop_class;
            message.detail = detail;
            message.into()
        }),
        (response(), name()).prop_map(|((id, sop_class, status, detail), sop_instance)| {
            let mut message = CStoreRsp::answering(
                &CStoreRq::new(id, any_uid(), any_uid(), Priority::Low),
                status,
            );
            message.sop_class = sop_class;
            message.sop_instance = sop_instance;
            message.detail = detail;
            message.into()
        }),
        response().prop_map(|(id, sop_class, status, detail)| {
            let mut message =
                CFindRsp::answering(&CFindRq::new(id, any_uid(), Priority::Low), status);
            message.sop_class = sop_class;
            message.detail = detail;
            message.into()
        }),
        retrieve_response().prop_map(
            |((id, sop_class, status, detail), sub_operations, has_identifier)| {
                let mut message =
                    CGetRsp::answering(&CGetRq::new(id, any_uid(), Priority::Low), status);
                message.sop_class = sop_class;
                message.detail = detail;
                message.sub_operations = sub_operations;
                message.has_identifier = has_identifier;
                message.into()
            }
        ),
        retrieve_response().prop_map(
            |((id, sop_class, status, detail), sub_operations, has_identifier)| {
                let mut message = CMoveRsp::answering(
                    &CMoveRq::new(
                        id,
                        any_uid(),
                        Priority::Low,
                        AeTitle::new("ANY").expect("a title"),
                    ),
                    status,
                );
                message.sop_class = sop_class;
                message.detail = detail;
                message.sub_operations = sub_operations;
                message.has_identifier = has_identifier;
                message.into()
            }
        ),
    ]
    .boxed()
}

/// A command set with any values, its structure right: a message with some elements replaced or
/// added, or elements that need not be a message.
fn any_set() -> impl Strategy<Value = Vec<u8>> {
    let command_elements: Vec<Tag> = entries()
        .iter()
        .map(|entry| entry.tag)
        .filter(|tag| tag.group == 0x0000 && *tag != tags::COMMAND_GROUP_LENGTH)
        .collect();
    let tag = prop_oneof![
        4 => select(command_elements),
        1 => (1..=u16::MAX).prop_map(|element| Tag::new(0x0000, element)),
    ];
    let value = prop_oneof![
        3 => vec(any::<u8>(), 2),
        1 => vec(any::<[u8; 2]>(), 0..MAX_WORDS).prop_map(|words| words.concat()),
    ];
    let message = prop_oneof![request(), answer()].prop_map(|command| {
        let set = command.to_set().expect("can be sent");
        let elements = set.elements().skip(1);
        elements
            .map(|(tag, value)| (tag, value.to_vec()))
            .collect::<BTreeMap<_, _>>()
    });
    let two_elements = any::<[[u8; 2]; 2]>().prop_map(|[field, data_set_type]| {
        BTreeMap::from([
            (tags::COMMAND_FIELD, field.to_vec()),
            (tags::COMMAND_DATA_SET_TYPE, data_set_type.to_vec()),
        ])
    });
    let start = prop_oneof![3 => message, 1 => two_elements];
    (start, btree_map(tag, value, 0..6)).prop_map(|(mut elements, changes)| {
        for (tag, value) in changes {
            let is_needed = [tags::COMMAND_FIELD, tags::COMMAND_DATA_SET_TYPE].contains(&tag);
            if !is_needed || value.len() == 2 {
                elements.insert(tag, value);
            }
        }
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
    })
}

/// Bytes that reach every part of the decoder: noise, and command sets with a few bytes changed.
fn hostile() -> impl Strategy<Value = Vec<u8>> {
    let sound = prop_oneof![
        request().prop_map(|command| encode(&command).expect("encodes")),
        answer().prop_map(|command| encode(&command).expect("encodes")),
        any_set(),
    ];
    let byte = prop_oneof![0..4_u8, any::<u8>()];
    let damaged = (sound, vec((any::<Index>(), byte), 0..4)).prop_map(|(mut bytes, changes)| {
        for (at, value) in changes {
            let at = at.index(bytes.len());
            bytes[at] = value;
        }
        bytes
    });
    prop_oneof![1 => vec(any::<u8>(), 0..100), 4 => damaged]
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    // Covers: REQ-NET-0004
    #[test]
    fn every_request_comes_back(command in request()) {
        let bytes = encode(&command).unwrap();
        prop_assert_eq!(decode(&bytes), Ok(command));
    }

    // Covers: REQ-NET-0004
    #[test]
    fn every_response_comes_back(command in answer()) {
        let bytes = encode(&command).unwrap();
        prop_assert_eq!(decode(&bytes), Ok(command));
    }

    // Covers: REQ-NET-0004, REQ-SVC-0007
    // A malformed SOP Instance UID that is UI text, sent where the request allows it, comes back
    // as it was given: the NUL that pads it is taken off, as a UID's is (PS3.5 §9.1).
    #[test]
    fn a_malformed_sop_instance_that_is_ui_text_comes_back(
        id in any::<u16>(),
        sop_class in uid(),
        text in "[0-9.]{1,64}",
    ) {
        let sop_instance = Name::from_bytes(text.as_bytes());
        prop_assume!(sop_instance.uid().is_none());
        let mut request = CStoreRq::new(id, sop_class, sop_class, Priority::Medium);
        request.sop_instance = sop_instance.clone();
        request.allow_malformed_sop_instance = true;
        let bytes = encode(&request.into()).unwrap();
        let Ok(Command::CStoreRq(received)) = decode(&bytes) else {
            return Err(TestCaseError::fail("not a C-STORE-RQ"));
        };
        prop_assert_eq!(received.sop_instance, sop_instance);
    }

    // Covers: REQ-NET-0004
    // What is written has the structure PS3.7 §6.3.1 demands, and both steps agree about it.
    #[test]
    fn the_command_set_says_the_same(command in prop_oneof![request(), answer()]) {
        let set = command.to_set().unwrap();
        prop_assert_eq!(CommandSet::decode(set.as_bytes()), Ok(set.clone()));
        prop_assert_eq!(set.command_field(), command.command_field());
        prop_assert_eq!(set.has_data_set(), command.has_data_set());
        let expected: &[u8] = if command.has_data_set() { &[0x02, 0x01] } else { &[0x01, 0x01] };
        prop_assert_eq!(set.get(tags::COMMAND_DATA_SET_TYPE), Some(expected));
        prop_assert!(set.elements().all(|(_, value)| value.len() % 2 == 0));
    }

    // Covers: REQ-NET-0004
    // Any elements make a command set. If the message can be sent, it comes back.
    #[test]
    fn every_command_set_is_kept(bytes in any_set()) {
        let set = CommandSet::decode(&bytes).unwrap();
        prop_assert_eq!(set.as_bytes(), &bytes[..]);
        let Ok(command) = Command::from_set(&set) else { return Ok(()) };
        prop_assert_eq!(command.command_field(), set.command_field());
        prop_assert_eq!(command.has_data_set(), set.has_data_set());
        if let Ok(sent) = encode(&command) {
            prop_assert_eq!(decode(&sent), Ok(command));
        }
    }

    // Covers: REQ-NET-0004
    // Damaged or not, nothing panics, and an error says something, but not much.
    #[test]
    fn no_input_makes_decoding_panic(bytes in hostile()) {
        match decode(&bytes) {
            Ok(command) => {
                let _ = (encode(&command), format!("{command:?}"));
            }
            Err(error) => {
                let text = error.to_string();
                prop_assert!(!text.is_empty() && text.len() < 300, "{}", text);
            }
        }
        if let Ok(set) = CommandSet::decode(&bytes) {
            prop_assert!(set.elements().count() > 2);
            if let Some(refusal) = set.refusal(Status::UNRECOGNIZED_OPERATION) {
                prop_assert!(refusal.command_field().is_response());
                prop_assert_eq!(refusal.message_id_being_responded_to(), set.message_id());
                prop_assert_eq!(CommandSet::decode(refusal.as_bytes()), Ok(refusal));
            }
        }
    }

    // Covers: REQ-NET-0004
    // A command set that is cut off anywhere is none.
    #[test]
    fn every_truncation_is_an_error(command in prop_oneof![request(), answer()]) {
        let bytes = encode(&command).unwrap();
        for len in 0..bytes.len() {
            let result = decode(&bytes[..len]);
            prop_assert!(matches!(result, Err(CommandError::Set(_))), "{} bytes: {:?}", len, result);
        }
    }

    // Covers: REQ-NET-0004
    // Whatever a request is, it can be refused, but for a C-CANCEL.
    #[test]
    fn every_request_can_be_refused(command in request()) {
        let refusal = command.to_set().unwrap().refusal(Status::NOT_AUTHORIZED);
        if command.command_field() == CommandField::C_CANCEL_RQ {
            prop_assert_eq!(refusal, None);
        } else {
            let response = Command::from_set(&refusal.unwrap()).unwrap();
            prop_assert_eq!(
                response.command_field().code(),
                command.command_field().code() | 0x8000
            );
            prop_assert!(encode(&response).is_ok());
        }
    }
}
