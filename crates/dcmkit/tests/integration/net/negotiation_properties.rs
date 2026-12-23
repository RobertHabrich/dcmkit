//! Properties of the negotiation: what is sent comes back, every answer to a request fits it, and
//! no input makes reading or answering panic.

use std::num::NonZeroU32;

use dcmkit::core::Uid;
use dcmkit::net::negotiation::{
    Acceptor, AeTitle, Answer, AnsweredContext, AssociationAccept, AssociationRequest,
    AsynchronousOperations, CommonExtendedNegotiation, ContextResult, Credentials,
    ExtendedNegotiation, Name, ProposedContext, RoleSelection, Roles, ServerResponse, UserIdentity,
};
use dcmkit::net::pdu::{
    AssociateAc, AssociateRq, Decoded, Pdu, PduLimits, RawItem, decode, encode,
};
use dcmkit::parser::Implementation;
use dcmkit_test_support::proptest_config;
use proptest::collection::{hash_map, vec};
use proptest::option;
use proptest::prelude::*;
use proptest::sample::Index;

/// The longest field generated.
const MAX_FIELD: usize = if cfg!(miri) { 16 } else { 200 };

/// A UID, often one of a few, so that requests and policies have some in common.
fn uid() -> impl Strategy<Value = Uid> {
    prop_oneof![
        3 => (1..6_u8).prop_map(|n| format!("1.2.{n}")),
        1 => "[0-2](\\.(0|[1-9][0-9]{0,8})){0,6}",
    ]
    .prop_map(|text| Uid::new(&text).expect("a UID"))
}

fn name() -> impl Strategy<Value = Name> {
    uid().prop_map(Name::from)
}

fn identity() -> impl Strategy<Value = Implementation> {
    (uid(), "[!-\\[\\]-~]{1,16}")
        .prop_map(|(uid, version)| Implementation::new(uid.as_str(), &version).expect("valid"))
}

fn title() -> impl Strategy<Value = AeTitle> {
    "[ -\\[\\]-~]{0,15}[!-\\[\\]-~]".prop_map(|title| AeTitle::new(&title).expect("a title"))
}

fn bytes() -> impl Strategy<Value = Vec<u8>> {
    vec(any::<u8>(), 0..MAX_FIELD)
}

/// Items of types the standard does not define, in the order they are sent in.
fn unknown() -> impl Strategy<Value = Vec<RawItem>> {
    let item_type = prop_oneof![0..0x10_u8, 0x11..0x20_u8, 0x41..0x50_u8, 0x5A..=0xFF_u8];
    let item = (item_type, bytes()).prop_map(|(item_type, value)| RawItem { item_type, value });
    vec(item, 0..3).prop_map(|mut items| {
        items.sort_by_key(|item| item.item_type);
        items
    })
}

/// Up to `max` different odd IDs, in any order.
fn ids(max: usize) -> impl Strategy<Value = Vec<u8>> {
    let all: Vec<u8> = (1..=255).step_by(2).collect();
    prop::sample::subsequence(all, 1..=max).prop_shuffle()
}

fn maximum_length() -> impl Strategy<Value = Option<NonZeroU32>> {
    prop_oneof![Just(0), any::<u32>()].prop_map(NonZeroU32::new)
}

fn window() -> impl Strategy<Value = Option<AsynchronousOperations>> {
    option::of(
        any::<[u16; 2]>()
            .prop_map(|[invoked, performed]| AsynchronousOperations { invoked, performed }),
    )
}

/// Role selections of different SOP Classes. Only an answer may have neither role.
fn roles(answer: bool) -> impl Strategy<Value = Vec<RoleSelection>> {
    let roles = any::<[bool; 2]>()
        .prop_filter("a role", move |[scu, scp]| answer || *scu || *scp)
        .prop_map(|[scu, scp]| Roles { scu, scp });
    hash_map(name(), roles, 0..4).prop_map(|selections| {
        selections
            .into_iter()
            .map(|(sop_class, roles)| RoleSelection { sop_class, roles })
            .collect()
    })
}

fn extended() -> impl Strategy<Value = Vec<ExtendedNegotiation>> {
    hash_map(name(), bytes(), 0..4).prop_map(|negotiations| {
        negotiations
            .into_iter()
            .map(|(sop_class, information)| ExtendedNegotiation {
                sop_class,
                information,
            })
            .collect()
    })
}

fn common_extended() -> impl Strategy<Value = Vec<CommonExtendedNegotiation>> {
    hash_map(uid(), (uid(), vec(uid(), 0..4)), 0..4).prop_map(|negotiations| {
        negotiations
            .into_iter()
            .map(|(sop_class, (service_class, related))| {
                CommonExtendedNegotiation::new(sop_class, service_class, related)
            })
            .collect()
    })
}

fn user_identity() -> impl Strategy<Value = UserIdentity> {
    let credentials = prop_oneof![
        bytes().prop_map(Credentials::Username),
        (bytes(), bytes()).prop_map(|(username, passcode)| {
            Credentials::UsernameAndPasscode { username, passcode }
        }),
        bytes().prop_map(Credentials::KerberosTicket),
        bytes().prop_map(Credentials::SamlAssertion),
        bytes().prop_map(Credentials::JsonWebToken),
    ];
    (credentials, any::<bool>()).prop_map(|(credentials, requested)| UserIdentity {
        credentials,
        positive_response_requested: requested,
    })
}

/// A request without the optional User Information.
fn plain_request() -> impl Strategy<Value = AssociationRequest> {
    let context = (uid(), vec(uid(), 1..4), unknown());
    let contexts = (ids(6), vec(context, 6)).prop_map(|(ids, contexts)| {
        ids.into_iter()
            .zip(contexts)
            .map(|(id, (abstract_syntax, transfer_syntaxes, unknown))| {
                let mut context = ProposedContext::new(id, abstract_syntax, transfer_syntaxes);
                context.unknown = unknown;
                context
            })
            .collect()
    });
    (title(), title(), identity(), contexts).prop_map(|(called, calling, identity, contexts)| {
        AssociationRequest::new(called, calling, identity, contexts)
    })
}

fn request() -> impl Strategy<Value = AssociationRequest> {
    (
        plain_request(),
        (maximum_length(), window(), roles(false), extended()),
        (common_extended(), option::of(user_identity())),
        [unknown(), unknown()],
    )
        .prop_map(|(mut request, shared, own, unknown)| {
            let data = &mut request.user_information;
            (
                data.maximum_length,
                data.asynchronous_operations,
                data.roles,
                data.extended,
            ) = shared;
            (data.common_extended, data.user_identity) = own;
            [request.unknown, data.unknown] = unknown;
            request
        })
}

fn accept() -> impl Strategy<Value = AssociationAccept> {
    let result = prop_oneof![
        4 => uid().prop_map(ContextResult::accepted),
        1 => Just(ContextResult::UserRejection),
        1 => Just(ContextResult::NoReason),
        1 => Just(ContextResult::AbstractSyntaxNotSupported),
        1 => Just(ContextResult::TransferSyntaxesNotSupported),
    ];
    let contexts = (ids(6), vec((result, unknown()), 6)).prop_map(|(ids, results)| {
        ids.into_iter()
            .zip(results)
            .map(|(id, (result, unknown))| {
                let mut context = AnsweredContext::new(id, result);
                // Those of a rejected context are not read.
                if let ContextResult::Accepted(_) = context.result {
                    context.unknown = unknown;
                }
                context
            })
            .collect()
    });
    (
        (identity(), contexts, name()),
        (maximum_length(), window(), roles(true), extended()),
        option::of(bytes().prop_map(ServerResponse)),
        [unknown(), unknown()],
    )
        .prop_map(|((identity, contexts, name), shared, response, unknown)| {
            let mut accept = AssociationAccept::new(identity, contexts);
            accept.application_context = name;
            let data = &mut accept.user_information;
            (
                data.maximum_length,
                data.asynchronous_operations,
                data.roles,
                data.extended,
            ) = shared;
            data.server_response = response;
            [accept.unknown, data.unknown] = unknown;
            accept
        })
}

/// A policy that has UIDs in common with [`request`].
fn acceptor() -> impl Strategy<Value = Acceptor> {
    let supported = vec((uid(), vec(uid(), 0..4), any::<[bool; 2]>()), 0..5);
    (identity(), supported, maximum_length()).prop_map(|(identity, supported, maximum_length)| {
        supported.into_iter().fold(
            Acceptor::new(identity).with_maximum_length(maximum_length),
            |acceptor, (abstract_syntax, transfer_syntaxes, [scu, scp])| {
                acceptor
                    .with_abstract_syntax(abstract_syntax, transfer_syntaxes)
                    .with_requestor_roles(abstract_syntax, Roles { scu, scp })
            },
        )
    })
}

/// The bytes of `pdu`.
fn encoded(pdu: &Pdu<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode(pdu, &mut bytes).expect("encodes");
    bytes
}

/// The PDU in `bytes`.
fn decoded(bytes: &[u8]) -> Pdu<'_> {
    match decode(bytes, &PduLimits::new()) {
        Ok(Decoded::Pdu { pdu, .. }) => pdu,
        other => panic!("{other:?}"),
    }
}

/// What happens to which item, where in its value, and with which byte.
type Change = (u8, Index, Index, u8);

fn changes() -> impl Strategy<Value = Vec<Change>> {
    let byte = prop_oneof![0..4_u8, 0x50..0x5A_u8, any::<u8>()];
    vec((0..12_u8, any::<Index>(), any::<Index>(), byte), 0..4)
}

/// Applies `changes`: an item is left out or repeated, its value cut off, or a byte of it
/// replaced.
fn damage(mut items: Vec<RawItem>, changes: &[Change]) -> Vec<RawItem> {
    for (kind, item, at, byte) in changes {
        if items.is_empty() {
            break;
        }
        let index = item.index(items.len());
        let item = &mut items[index];
        match kind {
            0 => drop(items.remove(index)),
            1 => {
                let again = item.clone();
                items.push(again);
            }
            2 => item.value.truncate(at.index(item.value.len() + 1)),
            _ if item.value.is_empty() => item.value.push(*byte),
            _ => {
                let at = at.index(item.value.len());
                item.value[at] = *byte;
            }
        }
    }
    items
}

/// Items of the types there are, with noise in them.
fn noise() -> impl Strategy<Value = Vec<RawItem>> {
    let item_type = prop_oneof![
        4 => prop::sample::select(vec![0x10_u8, 0x20, 0x21, 0x50]),
        1 => any::<u8>()
    ];
    let item = (item_type, vec(any::<u8>(), 0..60));
    let item = item.prop_map(|(item_type, value)| RawItem { item_type, value });
    vec(item, 0..5)
}

proptest! {
    #![proptest_config(proptest_config(256, 4))]

    // Covers: REQ-NET-0002
    #[test]
    fn every_request_comes_back(request in request()) {
        let bytes = encoded(&Pdu::AssociateRq(request.to_pdu().unwrap()));
        let Pdu::AssociateRq(pdu) = decoded(&bytes) else { panic!("a request") };
        prop_assert_eq!(AssociationRequest::from_pdu(&pdu), Ok(request));
    }

    // Covers: REQ-NET-0002
    #[test]
    fn every_acceptance_comes_back(accept in accept(), request in plain_request()) {
        let request = request.to_pdu().unwrap();
        let bytes = encoded(&Pdu::AssociateAc(accept.to_pdu(&request).unwrap()));
        let Pdu::AssociateAc(pdu) = decoded(&bytes) else { panic!("an acceptance") };
        prop_assert_eq!(&pdu.echoed()[..16], &request.called_ae_title);
        prop_assert_eq!(AssociationAccept::from_pdu(&pdu), Ok(accept));
    }

    // Covers: REQ-NET-0002
    // An acceptor may answer a Role Selection item more than once, with the same roles (PS3.7
    // §D.3.3.4.2); the repeats add nothing.
    #[test]
    fn repeated_role_selections_of_an_acceptance_are_one(
        accept in accept(),
        request in plain_request(),
        repeats in vec(0..4_usize, 4),
    ) {
        let mut pdu = accept.to_pdu(&request.to_pdu().unwrap()).unwrap();
        let user_information = pdu
            .items
            .iter_mut()
            .find(|item| item.item_type == 0x50)
            .expect("a User Information item");
        let mut rest = &user_information.value[..];
        let mut more = Vec::new();
        let mut index = 0;
        while let [code, _, l0, l1, ..] = *rest {
            let (item, after) = rest.split_at(4 + usize::from(u16::from_be_bytes([l0, l1])));
            if code == 0x54 {
                for _ in 0..repeats[index % repeats.len()] {
                    more.extend_from_slice(item);
                }
                index += 1;
            }
            rest = after;
        }
        user_information.value.extend_from_slice(&more);
        prop_assert_eq!(AssociationAccept::from_pdu(&pdu), Ok(accept));
    }

    // Covers: REQ-NET-0002
    // Whatever is received and understood gets an answer that can be sent, and that the requestor
    // takes: one result per context, and no role that was not proposed.
    #[test]
    fn every_answer_fits_its_request(
        request in request(),
        changes in changes(),
        acceptor in acceptor(),
    ) {
        let mut pdu = request.to_pdu().unwrap();
        pdu.items = damage(pdu.items, &changes);
        let Ok(request) = AssociationRequest::from_pdu(&pdu) else { return Ok(()) };
        let Answer::Accept(answer) = acceptor.answer(&request) else {
            panic!("every title is answered");
        };
        let accept = AssociationAccept::from_pdu(&answer.to_pdu(&pdu).unwrap()).unwrap();
        prop_assert_eq!(&accept, &answer);

        let mut usable = request.accepted_contexts(&accept).unwrap().into_iter();
        prop_assert_eq!(accept.contexts.len(), request.contexts.len());
        for (proposed, answered) in request.contexts.iter().zip(&accept.contexts) {
            prop_assert_eq!(proposed.id, answered.id);
            if let ContextResult::Accepted(transfer_syntax) = &answered.result {
                let usable = usable.next().unwrap();
                prop_assert_eq!(usable.id, proposed.id);
                prop_assert_eq!(Some(usable.abstract_syntax), proposed.abstract_syntax.uid());
                prop_assert_eq!(Some(usable.transfer_syntax), transfer_syntax.uid());
                prop_assert!(proposed.transfer_syntaxes.contains(transfer_syntax));
            }
        }
        prop_assert!(usable.next().is_none());
        for answered in &accept.user_information.roles {
            let mut proposed = request.user_information.roles.iter();
            let proposed = proposed.find(|p| p.sop_class == answered.sop_class).unwrap();
            prop_assert!(proposed.roles.scu || !answered.roles.scu);
            prop_assert!(proposed.roles.scp || !answered.roles.scp);
        }
    }

    // Covers: REQ-NET-0002
    // Neither noise nor a damaged PDU panics, whichever direction it is read as. What is read and
    // can be sent again stays the same from then on.
    #[test]
    fn no_items_make_reading_panic(
        items in prop_oneof![
            noise(),
            request().prop_map(|request| request.to_pdu().unwrap().items),
            (accept(), plain_request()).prop_map(|(accept, request)| {
                accept.to_pdu(&request.to_pdu().unwrap()).unwrap().items
            }),
        ],
        changes in changes(),
        against in plain_request(),
    ) {
        let pdu = AssociateRq::new([b'A'; 16], [b'B'; 16], damage(items, &changes));
        match AssociationRequest::from_pdu(&pdu) {
            Ok(request) => if let Ok(sent) = request.to_pdu() {
                let again = AssociationRequest::from_pdu(&sent).unwrap();
                prop_assert_eq!(again.to_pdu(), Ok(sent));
            },
            Err(error) => {
                let _ = error.reply();
                prop_assert!(!error.to_string().is_empty());
            }
        }
        match AssociationAccept::from_pdu(&AssociateAc::answering(&pdu, pdu.items.clone())) {
            Ok(accept) => {
                let _ = against.accepted_contexts(&accept);
                if let Ok(sent) = accept.to_pdu(&pdu) {
                    let again = AssociationAccept::from_pdu(&sent).unwrap();
                    prop_assert_eq!(again.to_pdu(&pdu), Ok(sent));
                }
            }
            Err(error) => prop_assert!(!error.to_string().is_empty()),
        }
    }
}

proptest! {
    #![proptest_config(proptest_config(64, 4))]

    // Covers: REQ-NET-0002
    // PS3.8 §9.3.2.2: at most 128 contexts to an association, with the odd IDs 1 to 255.
    #[test]
    fn batches_keep_every_context_in_order(
        contexts in vec((uid(), vec(uid(), 1..3)), 0..if cfg!(miri) { 140 } else { 400 }),
    ) {
        let batches = ProposedContext::batched(contexts.clone());
        prop_assert_eq!(batches.len(), contexts.len().div_ceil(128));
        for (index, batch) in batches.iter().enumerate() {
            prop_assert!(!batch.is_empty() && batch.len() <= 128);
            // Every batch but the last is full.
            prop_assert!(index + 1 == batches.len() || batch.len() == 128);
            let ids: Vec<u8> = batch.iter().map(|context| context.id).collect();
            let expected: Vec<u8> = (1..=255).step_by(2).take(batch.len()).collect();
            prop_assert_eq!(ids, expected);
        }
        let again: Vec<(Uid, Vec<Uid>)> = batches
            .iter()
            .flatten()
            .map(|context| {
                let uid = |name: &Name| name.uid().expect("a UID");
                (
                    uid(&context.abstract_syntax),
                    context.transfer_syntaxes.iter().map(uid).collect(),
                )
            })
            .collect();
        prop_assert_eq!(again, contexts);
    }
}
