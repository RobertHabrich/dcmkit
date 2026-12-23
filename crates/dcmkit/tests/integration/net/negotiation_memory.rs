//! What a received request or acceptance keeps (#632): within the bound that
//! `PduLimits::max_associate_items` documents, `176 × N + L` bytes of heap for a PDU of length
//! `L` with `N` items and sub-items, and no list with room to spare.

use std::mem::size_of;

use dcmkit::dictionary::uids;
use dcmkit::net::negotiation::{
    AnsweredContext, AssociationAccept, AssociationRequest, CommonExtendedNegotiation,
    ContextResult, Credentials, ExtendedNegotiation, ImplementationIdentity, Name, ProposedContext,
    RoleSelection,
};
use dcmkit::net::pdu::{
    self, AssociateAc, AssociateRq, Decoded, Pdu, PduError, PduLimits, PduType, RawItem,
};

/// The most bytes one item or sub-item becomes, as `PduLimits::max_associate_items` documents.
const PER_ITEM: usize = 176;

/// None of the values an item or sub-item is read into is larger than that bound.
#[test]
fn no_value_an_item_is_read_into_is_larger_than_documented() {
    let sizes = [
        size_of::<ProposedContext>(),
        size_of::<Name>(),
        size_of::<RawItem>(),
        size_of::<RoleSelection>(),
        size_of::<ExtendedNegotiation>(),
        size_of::<CommonExtendedNegotiation>(),
        size_of::<AnsweredContext>(),
    ];
    // On a 64-bit target they are these; on a 32-bit one, as WASM, less.
    assert!(sizes.into_iter().all(|size| size <= PER_ITEM), "{sizes:?}");
    assert!(size_of::<AssociationRequest>() <= 424);
}

/// An item or sub-item: type, reserved, Item-length, value.
fn item(item_type: u8, value: &[u8]) -> Vec<u8> {
    let length = u16::try_from(value.len()).unwrap().to_be_bytes();
    [&[item_type, 0][..], &length, value].concat()
}

/// A field after its 16-bit length.
fn counted(field: &[u8]) -> Vec<u8> {
    [
        &u16::try_from(field.len()).unwrap().to_be_bytes()[..],
        field,
    ]
    .concat()
}

fn raw(item_type: u8, value: Vec<u8>) -> RawItem {
    RawItem { item_type, value }
}

/// A presentation context of a request: ID, three reserved bytes, the sub-items.
fn context(id: u8, sub_items: &[Vec<u8>]) -> RawItem {
    raw(0x20, [vec![id, 0, 0, 0], sub_items.concat()].concat())
}

/// The sub-items of a User Information item that a request usually has, and `more`.
fn user_information(more: &[Vec<u8>]) -> RawItem {
    let required = [
        item(0x51, &[0, 0, 0x40, 0]),
        item(0x52, b"1.2.3"),
        item(0x55, b"ACME_1"),
    ];
    raw(0x50, [required.concat(), more.concat()].concat())
}

/// A well-formed request: DICOM's application context, the contexts and User Information given,
/// and `more` items of other types.
fn request(contexts: Vec<RawItem>, user: RawItem, more: Vec<RawItem>) -> Vec<u8> {
    let mut items = vec![raw(
        0x10,
        uids::DICOM_APPLICATION_CONTEXT.as_bytes().to_vec(),
    )];
    items.extend(contexts);
    items.push(user);
    items.extend(more);
    let mut bytes = Vec::new();
    pdu::encode(
        &Pdu::AssociateRq(AssociateRq::new([b'A'; 16], [b'B'; 16], items)),
        &mut bytes,
    )
    .unwrap();
    bytes
}

/// The one context that every request has, for Verification.
fn verification() -> RawItem {
    context(
        1,
        &[
            item(0x30, uids::VERIFICATION.as_bytes()),
            item(0x40, uids::IMPLICIT_VR_LITTLE_ENDIAN.as_bytes()),
        ],
    )
}

/// The items and sub-items of the associate PDU `bytes`: the least limit it is decoded under.
fn item_count(bytes: &[u8]) -> usize {
    let decodes = |max| pdu::decode(bytes, &PduLimits::new().with_max_associate_items(max)).is_ok();
    // A binary search: the PDUs here have thousands.
    let (mut low, mut high) = (1u32, u32::MAX);
    while low < high {
        let middle = low + (high - low) / 2;
        if decodes(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low as usize
}

/// The heap a name holds.
fn name_heap(name: &Name) -> usize {
    match name {
        Name::Valid(_) => 0,
        Name::Invalid(bytes) => bytes.capacity(),
    }
}

/// The heap a list of raw items holds.
fn raw_heap(items: &Vec<RawItem>) -> usize {
    items.capacity() * size_of::<RawItem>()
        + items
            .iter()
            .map(|item| item.value.capacity())
            .sum::<usize>()
}

/// The heap a list holds for its values, with what each value holds.
fn list_heap<T>(list: &Vec<T>, each: impl Fn(&T) -> usize) -> usize {
    list.capacity() * size_of::<T>() + list.iter().map(each).sum::<usize>()
}

/// The heap a request holds; every list must have no room to spare.
fn request_heap(request: &AssociationRequest) -> usize {
    let user = &request.user_information;
    let spare = request.contexts.capacity() > request.contexts.len()
        || request.contexts.iter().any(|context| {
            context.transfer_syntaxes.capacity() > context.transfer_syntaxes.len()
                || context.unknown.capacity() > context.unknown.len()
        })
        || user.roles.capacity() > user.roles.len()
        || user.extended.capacity() > user.extended.len()
        || user.common_extended.capacity() > user.common_extended.len()
        || user.common_extended.iter().any(|negotiation| {
            let related = &negotiation.related_general_sop_classes;
            related.capacity() > related.len()
        })
        || user.unknown.capacity() > user.unknown.len()
        || request.unknown.capacity() > request.unknown.len();
    assert!(!spare, "a list with room to spare");
    let contexts = list_heap(&request.contexts, |context| {
        name_heap(&context.abstract_syntax)
            + list_heap(&context.transfer_syntaxes, name_heap)
            + raw_heap(&context.unknown)
    });
    let identity = user
        .user_identity
        .as_ref()
        .map_or(0, |identity| match &identity.credentials {
            Credentials::Username(bytes)
            | Credentials::KerberosTicket(bytes)
            | Credentials::SamlAssertion(bytes)
            | Credentials::JsonWebToken(bytes) => bytes.capacity(),
            Credentials::UsernameAndPasscode { username, passcode } => {
                username.capacity() + passcode.capacity()
            }
            Credentials::Other {
                primary, secondary, ..
            } => primary.capacity() + secondary.capacity(),
            _ => panic!("credentials of a kind this test does not know"),
        });
    contexts
        + implementation_heap(&user.implementation)
        + list_heap(&user.roles, |role| name_heap(&role.sop_class))
        + list_heap(&user.extended, |extended| {
            name_heap(&extended.sop_class) + extended.information.capacity()
        })
        + list_heap(&user.common_extended, |negotiation| {
            name_heap(&negotiation.sop_class)
                + name_heap(&negotiation.service_class)
                + list_heap(&negotiation.related_general_sop_classes, name_heap)
        })
        + identity
        + raw_heap(&user.unknown)
        + raw_heap(&request.unknown)
}

fn implementation_heap(implementation: &ImplementationIdentity) -> usize {
    name_heap(&implementation.class_uid)
        + implementation
            .version_name
            .as_ref()
            .map_or(0, Vec::capacity)
}

/// Decodes `bytes` under the default limits, reads the request, and checks that it keeps no
/// more than the bound. Returns what it keeps, and the bound.
#[track_caller]
fn kept(bytes: &[u8]) -> (usize, usize) {
    let Ok(Decoded::Pdu {
        pdu: Pdu::AssociateRq(pdu),
        ..
    }) = pdu::decode(bytes, &PduLimits::new())
    else {
        panic!("does not decode");
    };
    let request = AssociationRequest::from_pdu(&pdu).expect("a request");
    let heap = request_heap(&request);
    let bound = PER_ITEM * item_count(bytes) + (bytes.len() - 6);
    assert!(heap <= bound, "{heap} bytes kept, over {bound}");
    (heap, bound)
}

/// How many of something make a PDU of about 1 MiB, or less under Miri.
const fn scaled(count: usize) -> usize {
    if cfg!(miri) { count / 16 } else { count }
}

// Covers: REQ-NET-0001
// The worst a request can be for each kind of value it is read into, within the default limits:
// what it keeps stays within `176 × N + L`.
#[test]
fn what_a_request_keeps_is_bounded() {
    let limit = PduLimits::DEFAULT_MAX_ASSOCIATE_ITEMS as usize;
    let one = || vec![verification()];

    // 128 contexts with 29 transfer syntaxes each: 3973 items and sub-items.
    let contexts = (0..128u8)
        .map(|n| {
            let mut sub_items = vec![item(0x30, format!("1.2.{n}").as_bytes())];
            sub_items
                .extend((0..29).map(|_| item(0x40, uids::EXPLICIT_VR_LITTLE_ENDIAN.as_bytes())));
            context(2 * n + 1, &sub_items)
        })
        .collect();
    let many_contexts = request(contexts, user_information(&[]), Vec::new());
    assert_eq!(item_count(&many_contexts), 3973);

    // Transfer syntaxes each malformed and 64 bytes long, which are copied: 900 in each of 4
    // contexts, as many as fit into a context's 64 KiB.
    let malformed = item(0x40, &[b'x'; 64]);
    let mut sub_items = vec![item(0x30, uids::VERIFICATION.as_bytes())];
    sub_items.extend((0..scaled(900)).map(|_| malformed.clone()));
    let contexts = if cfg!(miri) { 1 } else { 4 };
    let malformed_syntaxes = request(
        (0..contexts)
            .map(|n| context(2 * n + 1, &sub_items))
            .collect(),
        user_information(&[]),
        Vec::new(),
    );

    // As many SOP Class Common Extended Negotiations as fit into a User Information item.
    let negotiations: Vec<Vec<u8>> = (0..scaled(3000))
        .map(|n| {
            let fields = [
                counted(format!("1.{n}").as_bytes()),
                counted(b"1.2"),
                counted(b""),
            ];
            item(0x57, &fields.concat())
        })
        .collect();
    let common_extended = request(one(), user_information(&negotiations), Vec::new());

    // One of them with as many related general SOP Classes as allowed, all empty: each is kept
    // as a name of 72 bytes, from 2 bytes of the PDU.
    let related: Vec<u8> = (0..scaled(limit - 9)).flat_map(|_| counted(b"")).collect();
    let fields = [counted(b"1.2.3"), counted(b"1.2"), counted(&related)];
    let related = request(
        one(),
        user_information(&[item(0x57, &fields.concat())]),
        Vec::new(),
    );
    assert_eq!(item_count(&related), 9 + scaled(limit - 9));

    // As many empty items of an unknown type as allowed: each kept as a raw item of 32 bytes.
    let empty = (0..scaled(limit - 8))
        .map(|_| raw(0xEE, Vec::new()))
        .collect();
    let empty_items = request(one(), user_information(&[]), empty);

    // Items of an unknown type up to 1 MiB: their bytes are kept.
    let large = (0..scaled(15))
        .map(|_| raw(0xEE, vec![7; 65_535]))
        .collect();
    let large_items = request(one(), user_information(&[]), large);

    for (name, bytes) in [
        ("many contexts", many_contexts),
        ("malformed transfer syntaxes", malformed_syntaxes),
        ("common extended negotiations", common_extended),
        ("related general SOP Classes", related),
        ("empty items", empty_items),
        ("large items", large_items),
    ] {
        assert!(
            bytes.len() - 6 <= PduLimits::DEFAULT_MAX_ASSOCIATE_LEN as usize,
            "{name}"
        );
        assert!(item_count(&bytes) <= limit, "{name}");
        let (heap, bound) = kept(&bytes);
        // Under 1.7 MiB, whatever the request.
        assert!(bound <= 424 + 176 * limit + (1 << 20), "{name}: {bound}");
        assert!(heap > 0, "{name}");
    }
}

// Covers: REQ-NET-0001
// What was not refused before #632, and was kept whole: a User Information item with a related
// general SOP Class in every two of its 64 KiB, which was kept as 2.3 MiB of names.
#[test]
fn a_request_over_the_limit_is_refused_before_it_is_read() {
    let limit = u32::try_from(scaled(PduLimits::DEFAULT_MAX_ASSOCIATE_ITEMS as usize)).unwrap();
    let count = scaled(32_000);
    let related: Vec<u8> = (0..count).flat_map(|_| counted(b"")).collect();
    let fields = [counted(b"1.2.3"), counted(b"1.2"), counted(&related)];
    let one = vec![verification()];
    let bytes = request(
        one,
        user_information(&[item(0x57, &fields.concat())]),
        Vec::new(),
    );
    assert!(matches!(
        pdu::decode(&bytes, &PduLimits::new().with_max_associate_items(limit)),
        Err(PduError::TooManyItems {
            pdu_type: PduType::AssociateRq,
            ..
        })
    ));
}

// Covers: REQ-NET-0001
// An acceptance is kept as long as a request: its lists have no room to spare either.
#[test]
fn an_acceptance_keeps_no_room_to_spare() {
    let contexts = (0..scaled(128))
        .map(|n| {
            let id = u8::try_from(2 * n + 1).unwrap();
            let sub_items = [item(0x40, uids::IMPLICIT_VR_LITTLE_ENDIAN.as_bytes())];
            raw(0x21, [vec![id, 0, 0, 0], sub_items.concat()].concat())
        })
        .collect::<Vec<_>>();
    let roles: Vec<Vec<u8>> = (0..scaled(1000))
        .map(|n| {
            item(
                0x54,
                &[counted(format!("1.{n}").as_bytes()), vec![1, 0]].concat(),
            )
        })
        .collect();
    let mut items = vec![raw(
        0x10,
        uids::DICOM_APPLICATION_CONTEXT.as_bytes().to_vec(),
    )];
    items.extend(contexts);
    items.push(user_information(&roles));
    items.extend((0..scaled(100)).map(|_| raw(0xEE, Vec::new())));
    let request = AssociateRq::new([b'A'; 16], [b'B'; 16], Vec::new());
    let mut bytes = Vec::new();
    pdu::encode(
        &Pdu::AssociateAc(AssociateAc::answering(&request, items)),
        &mut bytes,
    )
    .unwrap();
    let Ok(Decoded::Pdu {
        pdu: Pdu::AssociateAc(pdu),
        ..
    }) = pdu::decode(&bytes, &PduLimits::new())
    else {
        panic!("does not decode");
    };
    let accept = AssociationAccept::from_pdu(&pdu).expect("an acceptance");
    assert_eq!(accept.contexts.len(), scaled(128));
    assert!(matches!(
        accept.contexts[0].result,
        ContextResult::Accepted(_)
    ));
    let user = &accept.user_information;
    assert_eq!(user.roles.len(), scaled(1000));
    for (capacity, len) in [
        (accept.contexts.capacity(), accept.contexts.len()),
        (user.roles.capacity(), user.roles.len()),
        (user.extended.capacity(), user.extended.len()),
        (user.unknown.capacity(), user.unknown.len()),
        (accept.unknown.capacity(), accept.unknown.len()),
    ] {
        assert_eq!(capacity, len);
    }
}
