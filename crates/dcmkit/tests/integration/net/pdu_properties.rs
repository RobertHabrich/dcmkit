//! Properties of the PDU codec: what is encoded comes back, however it is cut into pieces, and no
//! input makes decoding panic.

use dcmkit::net::pdu::{
    Abort, AssociateAc, AssociateRj, AssociateRq, Decoded, PData, Pdu, PduLimits, RawItem, RawPdv,
    RejectResult, RejectSource, decode, encode,
};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;

/// The longest item value and fragment generated.
const MAX_VALUE: usize = if cfg!(miri) { 16 } else { 300 };

/// A PDU that owns its fragments: `Pdu` borrows them, so a strategy cannot give one.
#[derive(Debug, Clone)]
enum Owned {
    Whole(Pdu<'static>),
    PData(Vec<(u8, Vec<u8>)>),
}

impl Owned {
    fn pdu(&self) -> Pdu<'_> {
        match self {
            Self::Whole(pdu) => pdu.clone(),
            Self::PData(pdvs) => Pdu::PData(PData {
                pdvs: pdvs
                    .iter()
                    .map(|(context_id, data)| RawPdv {
                        context_id: *context_id,
                        data,
                    })
                    .collect(),
            }),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        encode(&self.pdu(), &mut out).expect("encodes");
        out
    }
}

fn items() -> impl Strategy<Value = Vec<RawItem>> {
    let item = (any::<u8>(), vec(any::<u8>(), 0..MAX_VALUE));
    vec(
        item.prop_map(|(item_type, value)| RawItem { item_type, value }),
        0..6,
    )
}

fn associate_rq() -> impl Strategy<Value = AssociateRq> {
    (any::<[[u8; 16]; 2]>(), any::<u16>(), items()).prop_map(
        |([called, calling], version, items)| {
            let mut request = AssociateRq::new(called, calling, items);
            request.protocol_version = version;
            request
        },
    )
}

/// An acceptance with any bytes 11 to 74: the answer to a request that had them.
fn associate_ac() -> impl Strategy<Value = AssociateAc> {
    (vec(any::<u8>(), 64), any::<u16>(), items()).prop_map(|(echoed, version, items)| {
        let mut request = vec![1, 0, 0, 0, 0, 68, 0, 1, 0, 0];
        request.extend(&echoed);
        let Ok(Decoded::Pdu {
            pdu: Pdu::AssociateRq(request),
            ..
        }) = decode(&request, &PduLimits::new())
        else {
            panic!("an A-ASSOCIATE-RQ");
        };
        let mut accept = AssociateAc::answering(&request, items);
        assert_eq!(accept.echoed()[..], echoed);
        accept.protocol_version = version;
        accept
    })
}

/// Every PDU, its codes as decoding gives them.
fn any_pdu() -> impl Strategy<Value = Owned> {
    prop_oneof![
        associate_rq().prop_map(|request| Owned::Whole(Pdu::AssociateRq(request))),
        associate_ac().prop_map(|accept| Owned::Whole(Pdu::AssociateAc(accept))),
        // The defined codes and some beyond, more often than the rest of the 256.
        prop_oneof![[0..10_u8, 0..5, 0..10], any::<[u8; 3]>()].prop_map(
            |[result, source, reason]| {
                Owned::Whole(Pdu::AssociateRj(AssociateRj {
                    result: RejectResult::from_code(result),
                    source: RejectSource::from_codes(source, reason),
                }))
            }
        ),
        vec((any::<u8>(), vec(any::<u8>(), 0..MAX_VALUE)), 1..6).prop_map(Owned::PData),
        Just(Owned::Whole(Pdu::ReleaseRq)),
        Just(Owned::Whole(Pdu::ReleaseRp)),
        prop_oneof![[0..5_u8, 0..10], any::<[u8; 2]>()].prop_map(|[source, reason]| {
            Owned::Whole(Pdu::Abort(Abort::from_codes(source, reason)))
        }),
    ]
}

/// Bytes that reach every part of the decoder: noise, and PDUs with a few bytes changed.
fn hostile() -> impl Strategy<Value = Vec<u8>> {
    let damaged = (
        any_pdu(),
        vec((any::<prop::sample::Index>(), any::<u8>()), 0..4),
    )
        .prop_map(|(pdu, changes)| {
            let mut bytes = pdu.bytes();
            for (at, value) in changes {
                let at = at.index(bytes.len());
                bytes[at] = value;
            }
            bytes
        });
    // A PDU header with a true length, its content noise.
    let framed = (0..9_u8, vec(any::<u8>(), 0..100)).prop_map(|(code, body)| {
        let mut bytes = vec![code, 0, 0, 0, 0, u8::try_from(body.len()).unwrap()];
        bytes.extend(body);
        bytes
    });
    prop_oneof![vec(any::<u8>(), 0..100), damaged, framed]
}

/// Where the PDU at the front of `bytes` ends by its header, or the header if it is not whole.
fn end(bytes: &[u8]) -> u64 {
    match bytes.first_chunk::<6>() {
        Some([_, _, length @ ..]) => 6 + u64::from(u32::from_be_bytes(*length)),
        None => 6,
    }
}

proptest! {
    #![proptest_config(proptest_config(256, 4))]

    // Covers: REQ-NET-0001
    #[test]
    fn every_pdu_comes_back(pdu in any_pdu(), after in vec(any::<u8>(), 0..10)) {
        let mut bytes = pdu.bytes();
        let len = bytes.len();
        bytes.extend(after);
        prop_assert_eq!(
            decode(&bytes, &PduLimits::new()),
            Ok(Decoded::Pdu { pdu: pdu.pdu(), len })
        );
    }

    // Covers: REQ-NET-0001
    // Whatever has arrived, the decoder asks for more or gives the result of the whole input, so
    // the pieces in which it arrives don't matter. Errors included, and none of it panics.
    #[test]
    fn every_prefix_is_incomplete_or_final(
        bytes in prop_oneof![hostile(), any_pdu().prop_map(|pdu| pdu.bytes())],
        max in prop_oneof![Just(PduLimits::DEFAULT_MAX_DATA_LEN), Just(u32::MAX), 0..200_u32],
    ) {
        let limits = PduLimits::new().with_max_associate_len(max).with_max_data_len(max);
        let whole = decode(&bytes, &limits);
        let mut settled = false;
        for received in 0..=bytes.len() {
            let arrived = &bytes[..received];
            match decode(arrived, &limits) {
                Ok(Decoded::Incomplete { needed }) => {
                    prop_assert!(!settled, "settled before {received} bytes");
                    prop_assert!(needed > 0, "no progress at {received} bytes");
                    prop_assert_eq!(received as u64 + needed as u64, end(arrived));
                }
                result => {
                    settled = true;
                    prop_assert_eq!(&result, &whole);
                }
            }
        }
    }

    // Covers: REQ-NET-0001
    // A reader that receives exactly what is asked for reads the header, then the rest, and
    // nothing of what follows.
    #[test]
    fn reading_what_is_needed_ends_with_the_pdu(pdu in any_pdu(), after in vec(any::<u8>(), 1..10)) {
        let mut bytes = pdu.bytes();
        let end = bytes.len();
        bytes.extend(after);
        let (mut received, mut steps) = (0, 0);
        while let Ok(Decoded::Incomplete { needed }) =
            decode(&bytes[..received], &PduLimits::new())
        {
            received += needed;
            steps += 1;
        }
        prop_assert_eq!((received, steps), (end, 2));
    }
}
