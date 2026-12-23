//! The items of the associate PDUs byte for byte, written by hand from the tables of PS3.8
//! §9.3.2, §9.3.3 and Annex D.1 and of PS3.7 Annex D.3.3, every fault with its reply, and what
//! cannot be sent.

use std::num::NonZeroU32;

use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::negotiation::{
    AeTitle, AeTitleError, AnsweredContext, AssociationAccept, AssociationRequest,
    AsynchronousOperations, CommonExtendedNegotiation, ContextResult, Credentials,
    ExtendedNegotiation, ImplementationIdentity, Name, NegotiationEncodeError, NegotiationError,
    ProposedContext, Reply, RoleSelection, Roles, ServerResponse, UserIdentity,
};
use dcmkit::net::pdu::{
    AbortReason, AcseRejectReason, AssociateAc, AssociateRj, AssociateRq, PduLimits, PduType,
    RawItem, RejectResult, RejectSource, UserRejectReason,
};
use dcmkit::parser::Implementation;

/// The Implementation Class UID of the tests: 5 characters.
const CLASS_UID: &str = "1.2.3";

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn identity() -> Implementation {
    Implementation::new(CLASS_UID, "ACME_1").expect("an identity")
}

fn raw(item_type: u8, value: &[u8]) -> RawItem {
    RawItem {
        item_type,
        value: value.to_vec(),
    }
}

/// A title as it is sent.
fn title(title: &str) -> [u8; 16] {
    title.parse::<AeTitle>().expect("a title").padded()
}

fn context(id: u8) -> ProposedContext {
    ProposedContext::new(
        id,
        uid(uids::VERIFICATION),
        [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
    )
}

fn request() -> AssociationRequest {
    AssociationRequest::new(
        "CALLED".parse().unwrap(),
        "CALLING".parse().unwrap(),
        identity(),
        vec![context(1)],
    )
}

fn accept() -> AssociationAccept {
    let result = ContextResult::accepted(uid(uids::IMPLICIT_VR_LITTLE_ENDIAN));
    AssociationAccept::new(identity(), vec![AnsweredContext::new(1, result)])
}

/// The value of a 20H item (PS3.8 §9.3.2.2).
#[rustfmt::skip]
const CONTEXT: &[u8] = &[
    0x01, 0x00, 0x00, 0x00, // 5: Presentation-context-ID, 6-8: reserved
    // Abstract Syntax Sub-Item: type, reserved, length 17, Verification
    0x30, 0x00, 0x00, 0x11,
    b'1', b'.', b'2', b'.', b'8', b'4', b'0', b'.', b'1', b'0', b'0', b'0', b'8', b'.', b'1',
    b'.', b'1',
    // Transfer Syntax Sub-Item: type, reserved, length 17, Implicit VR Little Endian
    0x40, 0x00, 0x00, 0x11,
    b'1', b'.', b'2', b'.', b'8', b'4', b'0', b'.', b'1', b'0', b'0', b'0', b'8', b'.', b'1',
    b'.', b'2',
];

/// The value of a 21H item (PS3.8 §9.3.3.2) that accepts Implicit VR Little Endian.
#[rustfmt::skip]
const ACCEPTED: &[u8] = &[
    0x01, 0x00, 0x00, 0x00, // 5: Presentation-context-ID, 6: reserved, 7: result, 8: reserved
    0x40, 0x00, 0x00, 0x11,
    b'1', b'.', b'2', b'.', b'8', b'4', b'0', b'.', b'1', b'0', b'0', b'0', b'8', b'.', b'1',
    b'.', b'2',
];

/// Maximum Length 16384 (PS3.8 Annex D.1.1).
const MAXIMUM_LENGTH: &[u8] = &[0x51, 0x00, 0x00, 0x04, 0x00, 0x00, 0x40, 0x00];
/// Implementation Class UID (PS3.7 Annex D.3.3.2.1).
const IMPLEMENTATION: &[u8] = &[0x52, 0x00, 0x00, 0x05, b'1', b'.', b'2', b'.', b'3'];

const APPLICATION_CONTEXT: &[u8] = uids::DICOM_APPLICATION_CONTEXT.as_bytes();

/// The least a User Information item can have, and then `more`.
fn user_information(more: &[u8]) -> RawItem {
    raw(0x50, &[MAXIMUM_LENGTH, IMPLEMENTATION, more].concat())
}

fn request_pdu(items: Vec<RawItem>) -> AssociateRq {
    AssociateRq::new(title("CALLED"), title("CALLING"), items)
}

/// A request with `more` in its User Information.
fn request_with(more: &[u8]) -> AssociateRq {
    request_pdu(vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x20, CONTEXT),
        user_information(more),
    ])
}

fn accept_pdu(items: Vec<RawItem>) -> AssociateAc {
    AssociateAc::answering(&request_pdu(Vec::new()), items)
}

fn accept_with(more: &[u8]) -> AssociateAc {
    accept_pdu(vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x21, ACCEPTED),
        user_information(more),
    ])
}

/// The request of [`request_with`], with nothing more.
fn minimal_request() -> AssociationRequest {
    let mut request = request();
    request.user_information.maximum_length = NonZeroU32::new(16384);
    request.user_information.implementation.version_name = None;
    request
}

fn minimal_accept() -> AssociationAccept {
    let mut accept = accept();
    accept.user_information.maximum_length = NonZeroU32::new(16384);
    accept.user_information.implementation.version_name = None;
    accept
}

/// `item` is the sub-item that `change` makes to the minimal request, in both directions.
#[track_caller]
fn request_sub_item(item: &[u8], change: impl FnOnce(&mut AssociationRequest)) {
    let mut expected = minimal_request();
    change(&mut expected);
    assert_eq!(
        AssociationRequest::from_pdu(&request_with(item)),
        Ok(expected.clone())
    );
    assert_eq!(expected.to_pdu(), Ok(request_with(item)));
}

#[track_caller]
fn accept_sub_item(item: &[u8], change: impl FnOnce(&mut AssociationAccept)) {
    let mut expected = minimal_accept();
    change(&mut expected);
    assert_eq!(
        AssociationAccept::from_pdu(&accept_with(item)),
        Ok(expected.clone())
    );
    assert_eq!(
        expected.to_pdu(&request_pdu(Vec::new())),
        Ok(accept_with(item))
    );
}

// Covers: REQ-NET-0002
#[test]
fn the_items_every_associate_pdu_has() {
    request_sub_item(&[], |_| ());
    accept_sub_item(&[], |_| ());
    assert_eq!(
        minimal_request().application_context.as_str(),
        uids::DICOM_APPLICATION_CONTEXT
    );
}

// Covers: REQ-NET-0002
#[test]
fn a_context_with_several_transfer_syntaxes() {
    let mut value = CONTEXT.to_vec();
    value[0] = 0xFF; // Presentation-context-ID 255
    value.extend_from_slice(b"\x40\x00\x00\x031.2");
    let mut expected = minimal_request();
    expected.contexts = vec![ProposedContext::new(
        255,
        uid(uids::VERIFICATION),
        [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN), uid("1.2")],
    )];
    let pdu = request_pdu(vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x20, &value),
        user_information(&[]),
    ]);
    assert_eq!(AssociationRequest::from_pdu(&pdu), Ok(expected.clone()));
    assert_eq!(expected.to_pdu(), Ok(pdu));
}

// Covers: REQ-NET-0002
// PS3.8 Annex D.1: 0 "indicates that no maximum length is specified".
#[test]
fn maximum_length_zero_is_none() {
    let value = [&[0x51, 0, 0, 4, 0, 0, 0, 0], IMPLEMENTATION].concat();
    let mut expected = minimal_request();
    expected.user_information.maximum_length = None;
    let pdu = request_pdu(vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x20, CONTEXT),
        raw(0x50, &value),
    ]);
    assert_eq!(AssociationRequest::from_pdu(&pdu), Ok(expected.clone()));
    assert_eq!(expected.to_pdu(), Ok(pdu));
}

// Covers: REQ-NET-0002
#[test]
fn implementation_version_name() {
    let item = b"\x55\x00\x00\x06ACME_1";
    let name = Some(b"ACME_1".to_vec());
    request_sub_item(item, |request| {
        request.user_information.implementation.version_name = name.clone();
        assert_eq!(request.user_information.implementation, identity().into());
    });
    accept_sub_item(item, |accept| {
        accept.user_information.implementation.version_name = name.clone();
    });
}

// Covers: REQ-NET-0002
#[test]
fn asynchronous_operations_window() {
    let item = [0x53, 0x00, 0x00, 0x04, 0x01, 0x02, 0x00, 0x03];
    let window = Some(AsynchronousOperations {
        invoked: 0x0102,
        performed: 3,
    });
    request_sub_item(&item, |request| {
        request.user_information.asynchronous_operations = window;
    });
    accept_sub_item(&item, |accept| {
        accept.user_information.asynchronous_operations = window;
    });
}

// Covers: REQ-NET-0002
#[test]
fn role_selection() {
    // Item-length 7 and UID-length 3, the UID, SCU-role, SCP-role.
    let item = b"\x54\x00\x00\x07\x00\x031.2\x00\x01\x54\x00\x00\x07\x00\x031.4\x01\x00";
    let roles = vec![
        RoleSelection {
            sop_class: uid("1.2").into(),
            roles: Roles::SCP,
        },
        RoleSelection {
            sop_class: uid("1.4").into(),
            roles: Roles::SCU,
        },
    ];
    request_sub_item(item, |request| {
        request.user_information.roles.clone_from(&roles);
    });
    accept_sub_item(item, |accept| accept.user_information.roles = roles);
}

// Covers: REQ-NET-0002
#[test]
fn extended_negotiation() {
    // Item-length 8 and SOP-class-uid-length 3, the UID, the application information.
    let item = b"\x56\x00\x00\x08\x00\x031.2\x01\x00\x02";
    let extended = vec![ExtendedNegotiation {
        sop_class: uid("1.2").into(),
        information: vec![1, 0, 2],
    }];
    request_sub_item(item, |request| {
        request.user_information.extended.clone_from(&extended);
    });
    accept_sub_item(item, |accept| accept.user_information.extended = extended);
}

// Covers: REQ-NET-0002
#[test]
fn common_extended_negotiation() {
    // Item-length 22: SOP class, service class, the length of the related classes, each with its
    // own length. Then an item of length 12 without related classes.
    let item = b"\x57\x00\x00\x16\
        \x00\x031.2\x00\x031.3\x00\x0A\x00\x031.4\x00\x031.5\
        \x57\x00\x00\x0C\x00\x031.6\x00\x031.3\x00\x00";
    let expected = |sop_class, related: &[&str]| {
        let related = related.iter().map(|name| uid(name));
        CommonExtendedNegotiation::new(uid(sop_class), uid("1.3"), related)
    };
    request_sub_item(item, |request| {
        request.user_information.common_extended =
            vec![expected("1.2", &["1.4", "1.5"]), expected("1.6", &[])];
    });
}

// Covers: REQ-NET-0002
// PS3.7 Annex D.3.3.6.1: byte 2 is the version, and only version 0 has no additional fields.
#[test]
fn a_later_version_of_common_extended_negotiation() {
    let later = b"\x57\x02\x00\x0F\x00\x031.2\x00\x031.3\x00\x00new";
    let request = AssociationRequest::from_pdu(&request_with(later)).unwrap();
    let mut expected = CommonExtendedNegotiation::new(uid("1.2"), uid("1.3"), []);
    expected.version = 2;
    assert_eq!(request.user_information.common_extended, [expected]);
    assert_eq!(
        request.to_pdu(),
        Err(NegotiationEncodeError::CommonExtendedVersion { version: 2 })
    );

    let mut version_0 = later.to_vec();
    version_0[1] = 0;
    assert_eq!(
        AssociationRequest::from_pdu(&request_with(&version_0)),
        Err(NegotiationError::InvalidLength {
            item_type: 0x57,
            offset: more_offset(),
            length: 15
        })
    );
}

// Covers: REQ-NET-0002
#[test]
fn user_identity() {
    // Item-length, User-Identity-Type, Positive-response-requested, Primary-field-length and
    // Primary-field, Secondary-field-length and Secondary-field.
    let of = |credentials, positive_response_requested| {
        move |request: &mut AssociationRequest| {
            request.user_information.user_identity = Some(UserIdentity {
                credentials,
                positive_response_requested,
            });
        }
    };
    request_sub_item(
        b"\x58\x00\x00\x09\x01\x00\x00\x03joe\x00\x00",
        of(Credentials::Username(b"joe".to_vec()), false),
    );
    request_sub_item(
        b"\x58\x00\x00\x0B\x02\x01\x00\x03joe\x00\x02\xFF\x00",
        of(
            Credentials::UsernameAndPasscode {
                username: b"joe".to_vec(),
                passcode: vec![0xFF, 0],
            },
            true,
        ),
    );
    request_sub_item(
        b"\x58\x00\x00\x08\x03\x01\x00\x02\x01\x02\x00\x00",
        of(Credentials::KerberosTicket(vec![1, 2]), true),
    );
    request_sub_item(
        b"\x58\x00\x00\x08\x04\x00\x00\x02<>\x00\x00",
        of(Credentials::SamlAssertion(b"<>".to_vec()), false),
    );
    request_sub_item(
        b"\x58\x00\x00\x09\x05\x00\x00\x03a.b\x00\x00",
        of(Credentials::JsonWebToken(b"a.b".to_vec()), false),
    );
}

// Covers: REQ-NET-0002
#[test]
fn a_reserved_user_identity_type_is_read_but_not_sent() {
    let item = b"\x58\x00\x00\x0A\x06\x00\x00\x03joe\x00\x01x";
    let request = AssociationRequest::from_pdu(&request_with(item)).unwrap();
    assert_eq!(
        request.user_information.user_identity,
        Some(UserIdentity {
            credentials: Credentials::Other {
                identity_type: 6,
                primary: b"joe".to_vec(),
                secondary: b"x".to_vec(),
            },
            positive_response_requested: false,
        })
    );
    assert_eq!(
        request.to_pdu(),
        Err(NegotiationEncodeError::ReservedIdentityType { identity_type: 6 })
    );
}

// Covers: REQ-NET-0002
// PS3.7 Annex D.3.3.7.2: the Server-response-length "may be zero".
#[test]
fn server_response() {
    accept_sub_item(b"\x59\x00\x00\x04\x00\x02\x01\x02", |accept| {
        accept.user_information.server_response = Some(ServerResponse(vec![1, 2]));
    });
    accept_sub_item(b"\x59\x00\x00\x02\x00\x00", |accept| {
        accept.user_information.server_response = Some(ServerResponse(Vec::new()));
    });
}

// Covers: REQ-NET-0002
// The values of PS3.8 Table 9-18, and one it does not have. What is in the transfer syntax field
// of a rejected context is not tested, not even for its length.
#[test]
fn every_result_of_a_context() {
    let results = [
        ContextResult::UserRejection,
        ContextResult::NoReason,
        ContextResult::AbstractSyntaxNotSupported,
        ContextResult::TransferSyntaxesNotSupported,
        ContextResult::Other(5),
    ];
    for (code, result) in (1..).zip(results) {
        assert_eq!(result.code(), code);
        for field in [&b""[..], b"\x40\x00\x00\x00", b"\x40\x00\xFF\xFFx", b"junk"] {
            let value = [&[1, 0xFF, code, 0xFF], field].concat();
            let pdu = accept_pdu(vec![
                raw(0x10, APPLICATION_CONTEXT),
                raw(0x21, &value),
                user_information(&[]),
            ]);
            let accept = AssociationAccept::from_pdu(&pdu).expect("accepts");
            assert_eq!(accept.contexts, [AnsweredContext::new(1, result.clone())]);
        }

        let mut accept = minimal_accept();
        accept.contexts = vec![AnsweredContext::new(1, result)];
        let sent = accept.to_pdu(&request_pdu(Vec::new()));
        if code == 5 {
            let error = NegotiationEncodeError::UndefinedResult { id: 1, result: 5 };
            assert_eq!(sent, Err(error));
        } else {
            // "This variable field shall contain one Transfer Syntax Sub-Item."
            let mut value = ACCEPTED.to_vec();
            value[2] = code;
            assert_eq!(sent.unwrap().items[1], raw(0x21, &value));
        }
    }
}

// Covers: REQ-NET-0002
// PS3.8 §9.3.1 has unrecognized items skipped. Items of a type that does not belong there are
// kept with them, but are not sent again.
#[test]
fn unknown_items_are_kept_at_every_level() {
    let mut value = CONTEXT.to_vec();
    value.extend_from_slice(b"\x41\x00\x00\x02ab");
    let more = b"\x5A\x00\x00\x01c\xFF\x00\x00\x00";
    let items = vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x20, &value),
        user_information(more),
        raw(0x51, b"d"),
    ];
    let request = AssociationRequest::from_pdu(&request_pdu(items)).unwrap();
    assert_eq!(request.unknown, [raw(0x51, b"d")]);
    assert_eq!(request.contexts[0].unknown, [raw(0x41, b"ab")]);
    let sub_items = &request.user_information.unknown;
    assert_eq!(sub_items, &[raw(0x5A, b"c"), raw(0xFF, b"")]);
    assert_eq!(
        request.to_pdu(),
        Err(NegotiationEncodeError::NotUnknown { item_type: 0x51 })
    );

    let mut value = ACCEPTED.to_vec();
    value.extend_from_slice(b"\x41\x00\x00\x02ab");
    let accept = AssociationAccept::from_pdu(&accept_pdu(vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x21, &value),
        // A Common Extended Negotiation and a User Identity, which an answer does not have.
        user_information(b"\x57\x00\x00\x01x\x58\x00\x00\x01y"),
        raw(0x60, b"d"),
    ]))
    .unwrap();
    assert_eq!(accept.unknown, [raw(0x60, b"d")]);
    assert_eq!(accept.contexts[0].unknown, [raw(0x41, b"ab")]);
    let sub_items = &accept.user_information.unknown;
    assert_eq!(sub_items, &[raw(0x57, b"x"), raw(0x58, b"y")]);
}

// Covers: REQ-NET-0002
// PS3.8 §9.3.1: "Items shall appear in an increasing order of their item types." They are sent so,
// and read in any order.
#[test]
fn items_are_sent_in_ascending_order_and_read_in_any() {
    let mut request = request();
    request.unknown = vec![raw(0xFF, b""), raw(0x01, b""), raw(0x22, b"")];
    request.contexts[0].unknown = vec![raw(0x41, b""), raw(0x31, b"")];
    let user_information = &mut request.user_information;
    user_information.unknown = vec![raw(0x5A, b""), raw(0x4F, b"")];
    user_information.user_identity = Some(UserIdentity {
        credentials: Credentials::Username(b"joe".to_vec()),
        positive_response_requested: false,
    });
    user_information.asynchronous_operations = Some(AsynchronousOperations::SYNCHRONOUS);

    let mut pdu = request.to_pdu().unwrap();
    let types = |items: &[RawItem]| items.iter().map(|i| i.item_type).collect::<Vec<_>>();
    assert_eq!(types(&pdu.items), [0x01, 0x10, 0x20, 0x22, 0x50, 0xFF]);
    let sub_types = |mut value: &[u8]| {
        let mut types = Vec::new();
        while let [item_type, _, l0, l1, rest @ ..] = value {
            types.push(*item_type);
            value = &rest[usize::from(u16::from_be_bytes([*l0, *l1]))..];
        }
        types
    };
    assert_eq!(
        sub_types(&pdu.items[2].value[4..]),
        [0x30, 0x31, 0x40, 0x41]
    );
    assert_eq!(
        sub_types(&pdu.items[4].value),
        [0x4F, 0x51, 0x52, 0x53, 0x55, 0x58, 0x5A]
    );

    pdu.items.reverse();
    let read = AssociationRequest::from_pdu(&pdu).unwrap();
    assert_eq!(
        read.contexts,
        AssociationRequest::from_pdu(&request.to_pdu().unwrap())
            .unwrap()
            .contexts
    );
    let user_information = [IMPLEMENTATION, MAXIMUM_LENGTH].concat();
    let transfer_syntax_first = [&CONTEXT[..4], &CONTEXT[25..], &CONTEXT[4..25]].concat();
    let pdu = request_pdu(vec![
        raw(0x50, &user_information),
        raw(0x20, &transfer_syntax_first),
        raw(0x10, APPLICATION_CONTEXT),
    ]);
    assert_eq!(AssociationRequest::from_pdu(&pdu), Ok(minimal_request()));
}

// Covers: REQ-NET-0002
// Nothing is repaired, and the fault stays with its name (PS3.8 Annex F.1).
#[test]
fn malformed_names_are_kept_as_received() {
    let mut value = vec![1, 0, 0, 0];
    value.extend_from_slice(b"\x30\x00\x00\x041.2\0\x40\x00\x00\x00\x40\x00\x00\x041.02");
    let more = b"\x54\x00\x00\x08\x00\x041.2 \x01\x01\x55\x00\x00\x00";
    let pdu = request_pdu(vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x20, &value),
        raw(0x50, &[MAXIMUM_LENGTH, b"\x52\x00\x00\x01?", more].concat()),
    ]);
    let request = AssociationRequest::from_pdu(&pdu).unwrap();
    let [context] = &request.contexts[..] else {
        panic!("one context");
    };
    assert_eq!(context.abstract_syntax, Name::Invalid(b"1.2\0".to_vec()));
    assert_eq!(context.abstract_syntax.uid(), None);
    assert_eq!(
        context.transfer_syntaxes,
        [Name::Invalid(Vec::new()), Name::Invalid(b"1.02".to_vec())]
    );
    let user_information = &request.user_information;
    assert_eq!(user_information.roles[0].sop_class.as_bytes(), b"1.2 ");
    assert_eq!(
        user_information.implementation,
        ImplementationIdentity {
            class_uid: Name::Invalid(b"?".to_vec()),
            version_name: Some(Vec::new()),
        }
    );
    assert_eq!(
        format!("{:?}", context.abstract_syntax),
        r#"Invalid("1.2\x00")"#
    );
    assert_eq!(
        Name::from_bytes(&[b'7'; 65]).to_string(),
        format!("\"{}\"... (65 bytes)", "7".repeat(64))
    );
}

/// Where the User Information item of [`request_with`] starts: after the fixed fields, the
/// application context of 21 characters, and the context.
fn user_information_offset() -> u64 {
    74 + (4 + 21) + (4 + 46)
}

/// Where `more` of [`request_with`] starts.
fn more_offset() -> u64 {
    user_information_offset() + 4 + 8 + 9
}

fn rejected(source: RejectSource) -> Reply {
    Reply::Reject(AssociateRj {
        result: RejectResult::Permanent,
        source,
    })
}

const ABORT: Reply = Reply::Abort(AbortReason::InvalidPduParameterValue);

/// The fault of `pdu`.
#[track_caller]
fn fault(pdu: &AssociateRq) -> NegotiationError {
    AssociationRequest::from_pdu(pdu).expect_err("must be refused")
}

// Covers: REQ-NET-0002
#[test]
fn what_a_request_is_rejected_for() {
    // PS3.8 §9.3.2: only bit 0 is tested, and it is tested before the items are looked at.
    let mut pdu = request_pdu(Vec::new());
    pdu.protocol_version = 0xFFFE;
    let error = fault(&pdu);
    assert_eq!(
        error,
        NegotiationError::ProtocolVersion {
            pdu_type: PduType::AssociateRq,
            version: 0xFFFE
        }
    );
    let reason = AcseRejectReason::ProtocolVersionNotSupported;
    assert_eq!(error.reply(), rejected(RejectSource::ProviderAcse(reason)));
    let mut pdu = request_with(&[]);
    pdu.protocol_version = 0xFFFF;
    assert_eq!(AssociationRequest::from_pdu(&pdu), Ok(minimal_request()));

    let mut pdu = request_with(&[]);
    pdu.called_ae_title = [b' '; 16];
    pdu.calling_ae_title = [0; 16];
    let error = fault(&pdu);
    assert_eq!(error, NegotiationError::CalledAeTitle(AeTitleError::Empty));
    let reason = UserRejectReason::CalledAeTitleNotRecognized;
    assert_eq!(error.reply(), rejected(RejectSource::ServiceUser(reason)));

    pdu.called_ae_title = title("CALLED");
    let error = fault(&pdu);
    let character = AeTitleError::Character { byte: 0, offset: 0 };
    assert_eq!(error, NegotiationError::CallingAeTitle(character));
    let reason = UserRejectReason::CallingAeTitleNotRecognized;
    assert_eq!(error.reply(), rejected(RejectSource::ServiceUser(reason)));

    let padded = [APPLICATION_CONTEXT, b"\0"].concat();
    for name in [&b"1.2.3"[..], &padded, b""] {
        let error = fault(&request_pdu(vec![
            raw(0x10, name),
            raw(0x20, CONTEXT),
            // It means something else in another application context (PS3.8 §7.1.1.6).
            raw(0x50, b"anything"),
        ]));
        assert_eq!(
            error,
            NegotiationError::ApplicationContext {
                offset: 74,
                name: Name::from_bytes(name)
            }
        );
        let reason = UserRejectReason::ApplicationContextNameNotSupported;
        assert_eq!(error.reply(), rejected(RejectSource::ServiceUser(reason)));
    }
}

// Covers: REQ-NET-0002
#[test]
fn a_missing_or_second_item_is_a_fault() {
    let items = || {
        vec![
            raw(0x10, APPLICATION_CONTEXT),
            raw(0x20, CONTEXT),
            user_information(&[]),
        ]
    };
    for (index, item_type) in [0x10, 0x20, 0x50].into_iter().enumerate() {
        let mut missing = items();
        missing.remove(index);
        let error = fault(&request_pdu(missing));
        let offset = 0;
        assert_eq!(error, NegotiationError::MissingItem { item_type, offset });
        assert_eq!(error.reply(), ABORT);
    }
    for index in [0, 2] {
        let mut twice = items();
        let item = twice[index].clone();
        let item_type = item.item_type;
        let offset = 74 + twice.iter().map(|i| 4 + i.value.len() as u64).sum::<u64>();
        twice.push(item);
        let error = fault(&request_pdu(twice));
        assert_eq!(error, NegotiationError::DuplicateItem { item_type, offset });
        assert_eq!(error.reply(), ABORT);
    }

    let context_offset = 74 + 4 + 21;
    let of_context = |value: &[u8]| {
        let mut items = items();
        items[1] = raw(0x20, value);
        fault(&request_pdu(items))
    };
    let missing = |item_type| NegotiationError::MissingItem {
        item_type,
        offset: context_offset,
    };
    assert_eq!(of_context(&CONTEXT[..4]), missing(0x30));
    assert_eq!(of_context(&CONTEXT[..25]), missing(0x40));
    assert_eq!(
        of_context(&[CONTEXT, &CONTEXT[4..25]].concat()),
        NegotiationError::DuplicateItem {
            item_type: 0x30,
            offset: context_offset + 4 + 46
        }
    );

    for (value, item_type) in [(MAXIMUM_LENGTH, 0x52), (IMPLEMENTATION, 0x51), (&[], 0x51)] {
        let mut items = items();
        items[2] = raw(0x50, value);
        let error = fault(&request_pdu(items));
        let offset = user_information_offset();
        assert_eq!(error, NegotiationError::MissingItem { item_type, offset });
        assert_eq!(error.reply(), ABORT);
    }
    for item in [
        MAXIMUM_LENGTH,
        IMPLEMENTATION,
        b"\x53\x00\x00\x04\x00\x01\x00\x01",
        b"\x55\x00\x00\x01A",
        b"\x58\x00\x00\x06\x01\x00\x00\x00\x00\x00",
    ] {
        let error = fault(&request_with(&[item, item].concat()));
        let NegotiationError::DuplicateItem { item_type, .. } = error else {
            panic!("{error:?}");
        };
        assert_eq!(item_type, item[0]);
        assert_eq!(error.reply(), ABORT);
    }
}

// Covers: REQ-NET-0002
#[test]
fn an_even_or_second_context_id_is_a_fault() {
    let with_ids = |ids: &[u8]| {
        let mut items = vec![raw(0x10, APPLICATION_CONTEXT), user_information(&[])];
        for id in ids {
            let mut value = CONTEXT.to_vec();
            value[0] = *id;
            items.push(raw(0x20, &value));
        }
        request_pdu(items)
    };
    // The contexts follow a User Information item of 21 bytes here.
    let first = 74 + 25 + 21;
    for id in [0, 2, 254] {
        let error = fault(&with_ids(&[id]));
        assert_eq!(error, NegotiationError::EvenContextId { offset: first, id });
        assert_eq!(error.reply(), ABORT);
    }
    let error = fault(&with_ids(&[3, 1, 3]));
    let offset = first + 2 * 50;
    assert_eq!(
        error,
        NegotiationError::DuplicateContextId { offset, id: 3 }
    );
    assert_eq!(error.reply(), ABORT);

    let all: Vec<u8> = (1..=255).step_by(2).collect();
    let request = AssociationRequest::from_pdu(&with_ids(&all)).unwrap();
    assert_eq!(request.contexts.len(), 128);
}

// Covers: REQ-NET-0002
#[test]
fn a_second_item_for_a_sop_class_is_a_fault() {
    for item in [
        &b"\x54\x00\x00\x07\x00\x031.2\x01\x00"[..],
        b"\x56\x00\x00\x05\x00\x031.2",
        b"\x57\x00\x00\x0C\x00\x031.2\x00\x031.3\x00\x00",
        // Malformed, but the same.
        b"\x54\x00\x00\x04\x00\x00\x01\x00",
    ] {
        let error = fault(&request_with(&[item, item].concat()));
        let offset = more_offset() + item.len() as u64;
        let item_type = item[0];
        assert_eq!(
            error,
            NegotiationError::DuplicateSopClass { item_type, offset }
        );
        assert_eq!(error.reply(), ABORT);
    }
    // One of each type is fine.
    let different = b"\x54\x00\x00\x07\x00\x031.2\x01\x00\x56\x00\x00\x05\x00\x031.2";
    assert!(AssociationRequest::from_pdu(&request_with(different)).is_ok());
}

/// An SCP/SCU Role Selection Sub-Item (PS3.7 Annex D.3.3.4.1) for `sop_class`, with the
/// SCU-role and SCP-role `roles`.
fn role_item(sop_class: &str, roles: [u8; 2]) -> Vec<u8> {
    let uid = sop_class.as_bytes();
    let uid_length = u16::try_from(uid.len()).unwrap();
    [
        &[0x54, 0x00][..],
        &(uid_length + 4).to_be_bytes(),
        &uid_length.to_be_bytes(),
        uid,
        &roles,
    ]
    .concat()
}

// Covers: REQ-NET-0002
// PS3.7 §D.3.3.4.2 allows "one or more" items in an A-ASSOCIATE-AC, and limits only the
// requestor to one per SOP Class (§D.3.3.4.1). Some acceptors answer one item per presentation
// context, so a SOP Class proposed in two contexts gets two that are the same.
#[test]
fn an_acceptance_may_repeat_a_role_selection_with_the_same_roles() {
    let item = role_item(uids::VERIFICATION, [1, 1]);
    let mut second = ACCEPTED.to_vec();
    second[0] = 3;
    let pdu = accept_pdu(vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x21, ACCEPTED),
        raw(0x21, &second),
        user_information(&[&item[..], &item, &item].concat()),
    ]);
    let accept = AssociationAccept::from_pdu(&pdu).unwrap();
    let selection = RoleSelection {
        sop_class: uid(uids::VERIFICATION).into(),
        roles: Roles::BOTH,
    };
    assert_eq!(
        accept.user_information.roles,
        std::slice::from_ref(&selection)
    );

    // Both contexts have the roles agreed on.
    let mut request = request();
    request.contexts.push(context(3));
    request.user_information.roles = vec![selection];
    let agreed = request.accepted_contexts(&accept).unwrap();
    let roles: Vec<_> = agreed.iter().map(|agreed| agreed.requestor_roles).collect();
    assert_eq!(roles, [Roles::BOTH, Roles::BOTH]);
}

// Covers: REQ-NET-0002
// What two different answers mean is not said, a repeat in a request is not allowed, and the
// leniency is for the Role Selection item only.
#[test]
fn a_repeat_with_other_roles_or_in_a_request_is_a_fault() {
    // Where `more` of `accept_with` starts.
    let more = 74 + (4 + 21) + (4 + 25) + (4 + 17);
    let item = role_item(uids::VERIFICATION, [1, 1]);
    for other in [[1, 0], [0, 1], [0, 0]] {
        let repeat = [item.clone(), role_item(uids::VERIFICATION, other)].concat();
        let error = AssociationAccept::from_pdu(&accept_with(&repeat)).unwrap_err();
        let offset = more + item.len() as u64;
        assert_eq!(
            error,
            NegotiationError::DuplicateSopClass {
                item_type: 0x54,
                offset
            }
        );
        assert_eq!(error.reply(), ABORT);
    }

    let error = fault(&request_with(&[&item[..], &item].concat()));
    let offset = more_offset() + item.len() as u64;
    assert_eq!(
        error,
        NegotiationError::DuplicateSopClass {
            item_type: 0x54,
            offset
        }
    );

    let extended = b"\x56\x00\x00\x05\x00\x031.2";
    let error =
        AssociationAccept::from_pdu(&accept_with(&[&extended[..], extended].concat())).unwrap_err();
    let offset = more + extended.len() as u64;
    assert_eq!(
        error,
        NegotiationError::DuplicateSopClass {
            item_type: 0x56,
            offset
        }
    );
}

// Covers: REQ-NET-0002
// As many as fit: about 65000 bytes of User Information, each SOP Class its own.
#[test]
fn thousands_of_role_selections() {
    let count = if cfg!(miri) { 50 } else { 4500 };
    let mut more = Vec::new();
    for n in 1000..1000 + count {
        more.extend_from_slice(b"\x54\x00\x00\x0A\x00\x06");
        more.extend_from_slice(format!("1.{n}").as_bytes());
        more.extend_from_slice(&[1, 1]);
    }
    let request = AssociationRequest::from_pdu(&request_with(&more)).unwrap();
    assert_eq!(request.user_information.roles.len(), count);
    assert_eq!(request.to_pdu(), Ok(request_with(&more)));
}

// Covers: REQ-NET-0002
#[test]
fn a_flag_other_than_0_and_1_is_a_fault() {
    for (item, at, value) in [
        (&b"\x54\x00\x00\x07\x00\x031.2\x02\x00"[..], 9, 2),
        (b"\x54\x00\x00\x07\x00\x031.2\x01\xFF", 10, 0xFF),
        (b"\x58\x00\x00\x06\x01\x02\x00\x00\x00\x00", 5, 2),
    ] {
        let error = fault(&request_with(item));
        let expected = NegotiationError::InvalidFlag {
            item_type: item[0],
            offset: more_offset() + at,
            value,
        };
        assert_eq!(error, expected);
        assert_eq!(error.reply(), ABORT);
    }
}

// Covers: REQ-NET-0002
// Every field in turn is cut off, or followed by a byte too many.
#[test]
fn a_length_that_does_not_fit_is_a_fault() {
    let overrun = |offset, needed, remaining| NegotiationError::SubItemOverrun {
        offset,
        needed,
        remaining,
    };
    assert_eq!(
        fault(&request_with(b"\x60\x00\x00")),
        overrun(more_offset(), 4, 3)
    );
    let error = fault(&request_with(b"\x60\x00\xFF\xFFab"));
    assert_eq!(error, overrun(more_offset(), 65539, 6));
    assert_eq!(error.reply(), ABORT);

    let short_context = request_pdu(vec![
        raw(0x10, APPLICATION_CONTEXT),
        raw(0x20, &[1, 0, 0]),
        user_information(&[]),
    ]);
    assert_eq!(
        fault(&short_context),
        NegotiationError::InvalidLength {
            item_type: 0x20,
            offset: 74 + 25,
            length: 3
        }
    );

    let items: [(u8, &[u8]); 5] = [
        (0x51, b"\x00\x00\x40\x00"),
        (0x53, b"\x00\x01\x00\x01"),
        (0x54, b"\x00\x031.2\x01\x00"),
        (0x57, b"\x00\x031.2\x00\x031.3\x00\x05\x00\x031.4"),
        (0x58, b"\x02\x00\x00\x03joe\x00\x01x"),
    ];
    for (item_type, value) in items {
        let longer = [value, b"!"].concat();
        for length in (0..value.len()).chain([longer.len()]) {
            wrong_length(item_type, &longer[..length]);
        }
    }
    // A UID that goes past the end, in an item whose application information may have any length.
    wrong_length(0x56, b"\x00\x041.2");
    // The list of related classes ends within one of them.
    wrong_length(0x57, b"\x00\x031.2\x00\x031.3\x00\x04\x00\x031.4");
    // The Secondary-field-length "shall be non-zero only if User-Identity-Type has the value 2".
    for identity_type in [1, 3, 4, 5] {
        let value = [&[identity_type], &b"\x00\x00\x03joe\x00\x01x"[..]].concat();
        wrong_length(0x58, &value);
    }
}

/// A sub-item of a request with this value is refused for its length.
#[track_caller]
fn wrong_length(item_type: u8, value: &[u8]) {
    let length = u8::try_from(value.len()).unwrap();
    let item = [&[item_type, 0, 0, length], value].concat();
    let error = fault(&request_with(&item));
    let expected = NegotiationError::InvalidLength {
        item_type,
        offset: more_offset(),
        length: length.into(),
    };
    assert_eq!(error, expected, "{item_type:#04X} {value:02X?}");
    assert_eq!(error.reply(), ABORT);
}

// Covers: REQ-NET-0002
// An A-ASSOCIATE-AC cannot be rejected: each of its faults is answered with an abort.
#[test]
fn faults_of_an_acceptance() {
    let of = |pdu: &AssociateAc| {
        let error = AssociationAccept::from_pdu(pdu).expect_err("must be refused");
        assert_eq!(error.reply(), ABORT, "{error}");
        error
    };
    let mut pdu = accept_with(&[]);
    pdu.protocol_version = 2;
    let pdu_type = PduType::AssociateAc;
    assert_eq!(
        of(&pdu),
        NegotiationError::ProtocolVersion {
            pdu_type,
            version: 2
        }
    );

    let with_contexts = |values: &[&[u8]]| {
        let mut items = vec![raw(0x10, APPLICATION_CONTEXT), user_information(&[])];
        items.extend(values.iter().map(|value| raw(0x21, value)));
        of(&accept_pdu(items))
    };
    let offset = 74 + 25 + 21;
    assert_eq!(
        with_contexts(&[]),
        NegotiationError::MissingItem {
            item_type: 0x21,
            offset: 0
        }
    );
    assert_eq!(
        with_contexts(&[&ACCEPTED[..4]]),
        NegotiationError::MissingItem {
            item_type: 0x40,
            offset
        }
    );
    assert_eq!(
        with_contexts(&[&[ACCEPTED, &ACCEPTED[4..]].concat()]),
        NegotiationError::DuplicateItem {
            item_type: 0x40,
            offset: offset + 4 + 25
        }
    );
    assert_eq!(
        with_contexts(&[&[2, 0, 3, 0]]),
        NegotiationError::EvenContextId { offset, id: 2 }
    );
    assert_eq!(
        with_contexts(&[&[1, 0, 3, 0], ACCEPTED]),
        NegotiationError::DuplicateContextId {
            offset: offset + 8,
            id: 1
        }
    );

    for length in [0, 1, 3] {
        let item = [&[0x59, 0, 0, length], &b"\x00\x00!"[..usize::from(length)]].concat();
        assert_eq!(
            of(&accept_with(&item)),
            NegotiationError::InvalidLength {
                item_type: 0x59,
                offset: 74 + (4 + 21) + (4 + 25) + (4 + 17),
                length: length.into()
            }
        );
    }
    of(&accept_with(
        b"\x59\x00\x00\x02\x00\x00\x59\x00\x00\x02\x00\x00",
    ));
}

// Covers: REQ-NET-0002
#[test]
fn what_cannot_be_sent() {
    use NegotiationEncodeError as Error;
    let of = |change: &dyn Fn(&mut AssociationRequest)| {
        let mut request = request();
        change(&mut request);
        request.to_pdu().expect_err("must be refused")
    };
    let role = |name: Name, roles| RoleSelection {
        sop_class: name,
        roles,
    };
    let invalid = || Name::Invalid(b"1.2\0".to_vec());

    assert_eq!(of(&|r| r.contexts.clear()), Error::NoContext);
    assert_eq!(
        of(&|r| r.contexts[0].id = 4),
        Error::EvenContextId { id: 4 }
    );
    assert_eq!(
        of(&|r| r.contexts.push(context(1))),
        Error::DuplicateContextId { id: 1 }
    );
    assert_eq!(
        of(&|r| r.contexts[0].transfer_syntaxes.clear()),
        Error::NoTransferSyntax { id: 1 }
    );
    assert_eq!(
        of(&|r| r.contexts[0].abstract_syntax = invalid()),
        Error::InvalidName { item_type: 0x30 }
    );
    assert_eq!(
        of(&|r| r.contexts[0].transfer_syntaxes.push(invalid())),
        Error::InvalidName { item_type: 0x40 }
    );
    assert_eq!(
        of(&|r| r.user_information.implementation.class_uid = invalid()),
        Error::InvalidName { item_type: 0x52 }
    );
    assert_eq!(
        of(&|r| r.user_information.roles = vec![role(invalid(), Roles::SCU)]),
        Error::InvalidName { item_type: 0x54 }
    );
    for name in [&b""[..], b"12345678901234567", b"A\n", b"\x80"] {
        assert_eq!(
            of(&|r| r.user_information.implementation.version_name = Some(name.to_vec())),
            Error::InvalidVersionName
        );
    }
    assert_eq!(
        of(&|r| {
            let selection = role(uid("1.2").into(), Roles::SCU);
            r.user_information.roles = vec![selection.clone(), selection];
        }),
        Error::DuplicateSopClass { item_type: 0x54 }
    );
    let none = Roles {
        scu: false,
        scp: false,
    };
    assert_eq!(
        of(&|r| r.user_information.roles = vec![role(uid("1.2").into(), none)]),
        Error::NoRole
    );
    assert_eq!(
        of(&|r| r.user_information.unknown = vec![raw(0x58, b"")]),
        Error::NotUnknown { item_type: 0x58 }
    );
    // An acceptor does decline every role this way.
    let mut accept = accept();
    accept.user_information.roles = vec![role(uid("1.2").into(), none)];
    assert!(accept.to_pdu(&request_pdu(Vec::new())).is_ok());
    accept.contexts.clear();
    assert_eq!(
        accept.to_pdu(&request_pdu(Vec::new())),
        Err(Error::NoContext)
    );
}

// Covers: REQ-NET-0002
// Nothing is cut to the 16 bits of a length.
#[test]
fn what_is_too_long_to_be_sent() {
    let identity_of = |length: usize| {
        let mut request = minimal_request();
        request.user_information.user_identity = Some(UserIdentity {
            credentials: Credentials::SamlAssertion(vec![b'x'; length]),
            positive_response_requested: false,
        });
        request.to_pdu()
    };
    // The User Information has 17 bytes besides this sub-item, which has 4 + 6 besides the
    // assertion.
    let longest = 65535 - 17 - 10;
    let pdu = identity_of(longest).expect("fits");
    assert_eq!(pdu.items[2].value.len(), 65535);
    assert!(AssociationRequest::from_pdu(&pdu).is_ok());
    let too_long =
        |item_type, length| Err(NegotiationEncodeError::ItemTooLong { item_type, length });
    assert_eq!(identity_of(longest + 1), too_long(0x50, 65536));
    assert_eq!(identity_of(65530), too_long(0x58, 65536));
    assert_eq!(identity_of(70000), too_long(0x58, 70006));

    let mut request = request();
    request.contexts[0].transfer_syntaxes = vec![uid("1.2").into(); 65536 / 7];
    assert_eq!(request.to_pdu(), too_long(0x20, 4 + 21 + 9362 * 7));

    let one_more = (0..129).map(|_| (uid("1.2"), [uid("1.3")]));
    assert_eq!(
        ProposedContext::numbered(one_more.clone()),
        Err(NegotiationEncodeError::TooManyContexts)
    );
    let all = ProposedContext::numbered(one_more.take(128)).unwrap();
    let ids: Vec<u8> = all.iter().map(|context| context.id).collect();
    assert_eq!(ids, (1..=255).step_by(2).collect::<Vec<u8>>());
}

// Covers: REQ-NET-0002
// PS3.8 §9.3.2.2: more contexts than IDs go to more associations.
#[test]
fn contexts_are_batched_128_to_an_association() {
    let contexts = |n: usize| (0..n).map(|_| (uid("1.2"), [uid("1.3")]));
    let sizes = |n| -> Vec<usize> {
        ProposedContext::batched(contexts(n))
            .iter()
            .map(Vec::len)
            .collect()
    };
    assert!(sizes(0).is_empty());
    assert_eq!(sizes(1), [1]);
    assert_eq!(sizes(128), [128]);
    assert_eq!(sizes(129), [128, 1]);
    assert_eq!(sizes(256), [128, 128]);
    assert_eq!(sizes(257), [128, 128, 1]);
    let batches = ProposedContext::batched(contexts(129));
    assert_eq!(batches[0][127].id, 255);
    assert_eq!(batches[1][0].id, 1);
    // A batch is one association's request.
    for batch in batches {
        let request = AssociationRequest::new(
            AeTitle::new("A").unwrap(),
            AeTitle::new("B").unwrap(),
            Implementation::LIBRARY,
            batch,
        );
        assert!(request.to_pdu().is_ok());
    }
}

// Covers: REQ-NET-0002
// PS3.8 §9.3.2 and PS3.5 §6.2.
#[test]
fn ae_titles() {
    for (text, trimmed) in [
        ("A", "A"),
        ("  A B  ", "A B"),
        ("SIXTEEN_LETTERS_", "SIXTEEN_LETTERS_"),
        ("                 A                 ", "A"),
        ("~!\"'", "~!\"'"),
    ] {
        let title = AeTitle::new(text).unwrap();
        assert_eq!(title.as_str(), trimmed);
        assert_eq!(title.to_string(), trimmed);
        assert_eq!(title, trimmed.parse().unwrap());
        assert_eq!(title.padded()[..], *format!("{trimmed:16}").as_bytes());
    }
    let character = |byte, offset| AeTitleError::Character { byte, offset };
    for (text, error) in [
        ("", AeTitleError::Empty),
        ("                ", AeTitleError::Empty),
        ("SEVENTEEN_LETTERS", AeTitleError::TooLong { len: 17 }),
        (" A\\B", character(b'\\', 2)),
        ("A\0", character(0, 1)),
        ("\tA", character(b'\t', 0)),
        ("A\x7F", character(0x7F, 1)),
        ("\u{C4}", character(0xC3, 0)),
    ] {
        assert_eq!(AeTitle::new(text), Err(error), "{text:?}");
    }
    assert_ne!(AeTitle::new("a"), AeTitle::new("A"));

    // As received: the 16 bytes of the field, spaces on either side.
    let mut pdu = request_with(&[]);
    pdu.called_ae_title = *b"    CALLED      ";
    assert_eq!(AssociationRequest::from_pdu(&pdu), Ok(minimal_request()));
}

// Covers: REQ-NET-0002
#[test]
fn debug_output_and_errors_hide_secrets() {
    const SECRET: &[u8] = b"hunter2";
    let credentials = [
        Credentials::Username(SECRET.to_vec()),
        Credentials::UsernameAndPasscode {
            username: SECRET.to_vec(),
            passcode: SECRET.to_vec(),
        },
        Credentials::KerberosTicket(SECRET.to_vec()),
        Credentials::SamlAssertion(SECRET.to_vec()),
        Credentials::JsonWebToken(SECRET.to_vec()),
        Credentials::Other {
            identity_type: 6,
            primary: SECRET.to_vec(),
            secondary: SECRET.to_vec(),
        },
    ];
    // Both as text and as a list of numbers.
    let hidden = |output: &str| !output.contains("hunter2") && !output.contains("104, ");
    let extended = vec![ExtendedNegotiation {
        sop_class: uid("1.2").into(),
        information: SECRET.to_vec(),
    }];
    for credentials in credentials {
        let mut request = request();
        let user_information = &mut request.user_information;
        user_information.extended.clone_from(&extended);
        user_information.unknown = vec![raw(0x5A, SECRET)];
        user_information.user_identity = Some(UserIdentity {
            credentials,
            positive_response_requested: true,
        });
        for output in [format!("{request:?}"), format!("{request:#?}")] {
            assert!(hidden(&output), "{output}");
            assert!(output.contains("7 bytes"), "{output}");
        }
    }
    let mut accept = accept();
    accept.user_information.extended = extended;
    accept.user_information.server_response = Some(ServerResponse(SECRET.to_vec()));
    let output = format!("{accept:?}");
    assert!(hidden(&output), "{output}");
    assert!(output.contains("ServerResponse(7 bytes)"), "{output}");

    // A passcode that is cut off.
    let error = fault(&request_with(
        b"\x58\x00\x00\x10\x02\x00\x00\x03joe\x00\x09hunter2",
    ));
    let output = format!("{error} {error:?}");
    assert!(hidden(&output), "{output}");
}

// Covers: REQ-NET-0002
#[test]
fn the_default_maximum_length_is_the_default_limit() {
    let default = NonZeroU32::new(PduLimits::DEFAULT_MAX_DATA_LEN);
    assert_eq!(request().user_information.maximum_length, default);
    assert_eq!(accept().user_information.maximum_length, default);
}
