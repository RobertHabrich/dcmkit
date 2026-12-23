//! Fragments of messages against PS3.8 Annex E: the bytes sent, what is accepted, and each
//! sequence that is forbidden.

use std::num::NonZeroU32;

use dcmkit::core::Uid;
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::dimse::{
    CEchoRq, CEchoRsp, CStoreRq, Command, CommandSet, CommandSetError, Priority, Status,
    StatusDetail,
};
use dcmkit::net::pdu::{Abort, AbortReason, Decoded, PData, Pdu, PduLimits, RawPdv, decode};
use dcmkit::net::pdv::{FragmentError, Fragmenter, Part, PdvError, Reassembler};
use dcmkit::net::state::{Effect, Event, Machine, State};

/// The Message Control Headers (PS3.8 Annex E.2).
const COMMAND: u8 = 1;
const LAST_COMMAND: u8 = 3;
const DATA: u8 = 0;
const LAST_DATA: u8 = 2;

/// A C-ECHO-RQ, which has no data set.
fn echo() -> CommandSet {
    let request = CEchoRq::new(7, Uid::new(uids::VERIFICATION).unwrap());
    Command::from(request).to_set().unwrap()
}

/// A C-STORE-RQ, which has one.
fn store() -> CommandSet {
    let sop_class = Uid::new(uids::CT_IMAGE_STORAGE).unwrap();
    let request = CStoreRq::new(8, sop_class, Uid::new("1.2.3").unwrap(), Priority::Medium);
    Command::from(request).to_set().unwrap()
}

/// A fragment with its Message Control Header.
fn pdv(header: u8, fragment: &[u8]) -> Vec<u8> {
    [&[header], fragment].concat()
}

/// A PDU with these presentation data values, in their contexts.
fn pdu<'a>(pdvs: &[(u8, &'a [u8])]) -> PData<'a> {
    let pdvs = pdvs
        .iter()
        .map(|&(context_id, data)| RawPdv { context_id, data });
    PData {
        pdvs: pdvs.collect(),
    }
}

/// The command set as its only fragment.
fn whole(set: &CommandSet) -> Vec<u8> {
    pdv(LAST_COMMAND, set.as_bytes())
}

fn command<'a>(context_id: u8, set: CommandSet) -> Part<'a> {
    Part::Command { context_id, set }
}

/// Receives `pdus` with the contexts 1 and 3 accepted. All but the last are fine, the last one
/// fails with `error`, and the association is over.
#[track_caller]
fn refused(pdus: &[PData<'_>], error: PdvError, reason: AbortReason) {
    let mut reassembler = Reassembler::new([1, 3]);
    let (last, before) = pdus.split_last().expect("a PDU");
    for pdu in before {
        reassembler.receive(pdu).expect("no fault yet");
    }
    assert_eq!(reassembler.receive(last), Err(error));
    assert_eq!(error.abort_reason(), reason);
    assert!(!reassembler.is_idle());

    // Nothing is received any more, not even what would be fine, or nothing at all.
    let echo = whole(&echo());
    for pdu in [pdu(&[(1, &echo)]), pdu(&[])] {
        assert_eq!(reassembler.receive(&pdu), Err(error));
    }
}

fn max(maximum: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(maximum)
}

/// The PDUs `sent` consists of, as (PDU-length, context ID, control header, fragment).
fn sent(mut sent: &[u8]) -> Vec<(u32, u8, u8, Vec<u8>)> {
    let mut pdus = Vec::new();
    while !sent.is_empty() {
        let Ok(Decoded::Pdu {
            pdu: Pdu::PData(data),
            len,
        }) = decode(sent, &PduLimits::new())
        else {
            panic!("a P-DATA-TF PDU");
        };
        let [pdv] = data.pdvs[..] else {
            panic!("one presentation data value");
        };
        let length = u32::from_be_bytes(sent[2..6].try_into().unwrap());
        pdus.push((length, pdv.context_id, pdv.data[0], pdv.data[1..].to_vec()));
        sent = &sent[len..];
    }
    pdus
}

/// Feeds all of `input`, and gives the number of PDUs sent.
fn feed(fragmenter: &mut Fragmenter, mut input: &[u8], out: &mut Vec<u8>) -> usize {
    let mut count = 0;
    while fragmenter.data(&mut input, out).expect("a data set is due") {
        count += 1;
    }
    assert!(input.is_empty());
    count
}

// Covers: REQ-NET-0005
#[test]
fn the_layout_of_a_message() {
    let store = store();
    let mut fragmenter = Fragmenter::new(None).unwrap();
    let mut out = Vec::new();
    fragmenter.start(5, &store, &mut out).unwrap();

    let length = u8::try_from(store.as_bytes().len()).unwrap();
    let mut expected = vec![0x04, 0x00]; // PDU-type, reserved
    expected.extend([0x00, 0x00, 0x00, length + 6]); // PDU-length
    expected.extend([0x00, 0x00, 0x00, length + 2]); // Item-length
    expected.push(0x05); // Presentation-context-ID
    expected.push(0x03); // Message Control Header: command, last fragment
    expected.extend_from_slice(store.as_bytes());
    assert_eq!(out, expected);
    assert!(!fragmenter.is_idle());

    out.clear();
    assert_eq!(feed(&mut fragmenter, b"data", &mut out), 0);
    assert_eq!(out, b"");
    fragmenter.finish(&mut out).unwrap();
    assert_eq!(out, b"\x04\x00\x00\x00\x00\x0A\x00\x00\x00\x06\x05\x02data");
    assert!(fragmenter.is_idle());
}

// Covers: REQ-NET-0005
#[test]
fn the_control_headers_of_several_fragments() {
    // 14 leaves 8 bytes for a fragment.
    let mut fragmenter = Fragmenter::new(max(14)).unwrap();
    let mut out = Vec::new();
    let store = store();
    fragmenter.start(1, &store, &mut out).unwrap();
    let pdus = sent(&out);
    let (last, before) = pdus.split_last().unwrap();
    assert!(before.len() > 1);
    assert!(before.iter().all(|pdu| (pdu.0, pdu.2) == (14, COMMAND)));
    assert_eq!(last.2, LAST_COMMAND);
    let bytes: Vec<u8> = pdus.iter().flat_map(|pdu| pdu.3.clone()).collect();
    assert_eq!(bytes, store.as_bytes());

    out.clear();
    assert_eq!(feed(&mut fragmenter, b"0123456789ABCDEFGH", &mut out), 2);
    fragmenter.finish(&mut out).unwrap();
    assert_eq!(
        sent(&out),
        [
            (14, 1, DATA, b"01234567".to_vec()),
            (14, 1, DATA, b"89ABCDEF".to_vec()),
            (8, 1, LAST_DATA, b"GH".to_vec()),
        ]
    );
}

// Covers: REQ-NET-0005
// A fragment that fills its PDU is held back, as it may be the last one.
#[test]
fn a_full_last_fragment() {
    let mut fragmenter = Fragmenter::new(max(10)).unwrap();
    let mut out = Vec::new();
    fragmenter.start(1, &store(), &mut out).unwrap();
    out.clear();
    assert_eq!(feed(&mut fragmenter, b"0123", &mut out), 0);
    assert_eq!(feed(&mut fragmenter, b"", &mut out), 0);
    assert_eq!(out, b"");
    // One more byte sends it.
    assert_eq!(feed(&mut fragmenter, b"4", &mut out), 1);
    assert_eq!(feed(&mut fragmenter, b"567", &mut out), 0);
    fragmenter.finish(&mut out).unwrap();
    assert_eq!(
        sent(&out),
        [
            (10, 1, DATA, b"0123".to_vec()),
            (10, 1, LAST_DATA, b"4567".to_vec()),
        ]
    );
}

// Covers: REQ-NET-0005
#[test]
fn short_and_odd_maxima() {
    for maximum in 1..8 {
        let error = FragmentError::MaximumTooShort { maximum };
        assert_eq!(Fragmenter::new(max(maximum)).unwrap_err(), error);
        let own = Fragmenter::new(None).unwrap().with_max_pdu_len(maximum);
        assert_eq!(own.unwrap_err(), error);
    }
    let own = Fragmenter::new(None).unwrap().with_max_pdu_len(0);
    let error = FragmentError::MaximumTooShort { maximum: 0 };
    assert_eq!(own.unwrap_err(), error);

    for (maximum, longest) in [(8, 8), (9, 8), (10, 10), (11, 10), (101, 100)] {
        let of_the_peer = Fragmenter::new(max(maximum)).unwrap();
        let own = Fragmenter::new(None)
            .unwrap()
            .with_max_pdu_len(maximum)
            .unwrap();
        for mut fragmenter in [of_the_peer, own] {
            let mut out = Vec::new();
            fragmenter.start(1, &store(), &mut out).unwrap();
            feed(&mut fragmenter, &[0; 200], &mut out);
            fragmenter.finish(&mut out).unwrap();
            let lengths = sent(&out).into_iter().map(|pdu| pdu.0);
            assert_eq!(lengths.max(), Some(longest), "{maximum}");
        }
    }
}

// Covers: REQ-NET-0005
#[test]
fn the_lower_maximum_holds() {
    let own = Fragmenter::DEFAULT_MAX_PDU_LEN;
    let data = vec![0; own as usize + 10];
    for (peer, set, longest) in [
        (None, None, own),
        (max(u32::MAX), None, own),
        (max(own + 2), None, own),
        (max(own - 2), None, own - 2),
        (max(100), Some(u32::MAX), 100),
        (max(100), Some(50), 50),
        (None, Some(own + 2), own + 2),
    ] {
        let mut fragmenter = Fragmenter::new(peer).unwrap();
        if let Some(set) = set {
            fragmenter = fragmenter.with_max_pdu_len(set).unwrap();
        }
        let mut out = Vec::new();
        fragmenter.start(1, &store(), &mut out).unwrap();
        out.clear();
        // One PDU is enough to see it.
        assert_eq!(fragmenter.data(&mut &data[..], &mut out), Ok(true));
        assert_eq!(sent(&out)[0].0, longest, "{peer:?} {set:?}");
    }
}

/// Neither `data` nor `finish` does anything, as no data set is due.
#[track_caller]
fn no_data_set_is_due(fragmenter: &mut Fragmenter, out: &mut Vec<u8>) {
    let before = out.clone();
    for data in [&b"data"[..], b""] {
        let mut input = data;
        let result = fragmenter.data(&mut input, out);
        assert_eq!((result, input), (Err(FragmentError::NoDataSet), data));
    }
    assert_eq!(fragmenter.finish(out), Err(FragmentError::NoDataSet));
    assert_eq!(*out, before);
    assert!(fragmenter.is_idle());
}

// Covers: REQ-NET-0005
#[test]
fn a_data_set_that_is_not_due() {
    let mut fragmenter = Fragmenter::new(None).unwrap();
    let mut out = b"before".to_vec();
    no_data_set_is_due(&mut fragmenter, &mut out);
    // After a message without one, and after the end of one.
    fragmenter.start(1, &echo(), &mut out).unwrap();
    assert!(out.starts_with(b"before\x04"));
    no_data_set_is_due(&mut fragmenter, &mut out);
    fragmenter.start(1, &store(), &mut out).unwrap();
    feed(&mut fragmenter, b"data", &mut out);
    fragmenter.finish(&mut out).unwrap();
    no_data_set_is_due(&mut fragmenter, &mut out);
}

// Covers: REQ-NET-0005
#[test]
fn an_empty_or_odd_data_set_is_not_sent() {
    let mut fragmenter = Fragmenter::new(max(10)).unwrap();
    let mut out = Vec::new();
    fragmenter.start(1, &store(), &mut out).unwrap();
    out.clear();
    assert_eq!(feed(&mut fragmenter, b"", &mut out), 0);
    assert_eq!(
        fragmenter.finish(&mut out),
        Err(FragmentError::EmptyDataSet)
    );
    assert!(out.is_empty() && !fragmenter.is_idle());

    feed(&mut fragmenter, b"0123456", &mut out);
    let before = out.clone();
    let odd = FragmentError::OddDataSet { length: 7 };
    assert_eq!(fragmenter.finish(&mut out), Err(odd));
    assert!(out == before && !fragmenter.is_idle());

    // The message is as it was, so one more byte mends it.
    feed(&mut fragmenter, b"7", &mut out);
    fragmenter.finish(&mut out).unwrap();
    assert_eq!(
        sent(&out),
        [
            (10, 1, DATA, b"0123".to_vec()),
            (10, 1, LAST_DATA, b"4567".to_vec()),
        ]
    );
}

// Covers: REQ-NET-0005
#[test]
fn no_message_starts_within_another() {
    let mut fragmenter = Fragmenter::new(None).unwrap();
    let mut out = Vec::new();
    fragmenter.start(1, &store(), &mut out).unwrap();
    out.clear();
    for data in [&b""[..], b"data"] {
        feed(&mut fragmenter, data, &mut out);
        let result = fragmenter.start(1, &echo(), &mut out);
        assert_eq!(result, Err(FragmentError::Unfinished));
        assert!(out.is_empty() && !fragmenter.is_idle());
    }
    fragmenter.finish(&mut out).unwrap();
    assert_eq!(sent(&out), [(10, 1, LAST_DATA, b"data".to_vec())]);

    // Nor is there another maximum, for which too much may be held already.
    fragmenter.start(1, &store(), &mut out).unwrap();
    let error = fragmenter.with_max_pdu_len(8).unwrap_err();
    assert_eq!(error, FragmentError::Unfinished);
}

// Covers: REQ-NET-0005
#[test]
fn a_message_in_one_pdu() {
    let store = store();
    let set = whole(&store);
    let mut reassembler = Reassembler::new([1]);
    assert!(reassembler.is_idle());
    assert_eq!(
        reassembler.receive(&pdu(&[(1, &set), (1, b"\x02data")])),
        Ok(vec![command(1, store), Part::Data(b"data"), Part::End])
    );
    assert!(reassembler.is_idle());

    let echo = echo();
    assert_eq!(
        reassembler.receive(&pdu(&[(1, &whole(&echo))])),
        Ok(vec![command(1, echo), Part::End])
    );
    assert!(reassembler.is_idle());
}

// Covers: REQ-NET-0005
// PS3.8 Annex E.1 recommends against consecutive fragments of one type in a PDU, and prohibits
// sending empty ones, but has receivers process both. Bits 2 to 7 are never checked (Annex E.2).
#[test]
fn what_receivers_process() {
    let store = store();
    let (start, end) = store.as_bytes().split_at(10);
    let mut reassembler = Reassembler::new([1, 3]);
    let first = pdv(COMMAND | 0b1111_1100, start);
    let received = reassembler.receive(&pdu(&[(3, b"\x01"), (3, &first), (3, b"\x01")]));
    assert_eq!(received, Ok(vec![]));
    assert!(!reassembler.is_idle());

    let second = pdv(COMMAND | 0b1010_0000, end);
    let received = reassembler.receive(&pdu(&[
        (3, &second),
        (3, b"\x83"), // an empty last fragment
        (3, b"\x00"),
        (3, b"\xFC12"),
        (3, b"\x0034"),
    ]));
    let expected = vec![command(3, store), Part::Data(b"12"), Part::Data(b"34")];
    assert_eq!(received, Ok(expected));
    assert!(!reassembler.is_idle());

    assert_eq!(reassembler.receive(&pdu(&[(3, b"\x00")])), Ok(vec![]));
    assert_eq!(
        reassembler.receive(&pdu(&[(3, b"\x02")])),
        Ok(vec![Part::End])
    );
    assert!(reassembler.is_idle());
}

// Covers: REQ-NET-0005
// The sender here refuses to send it, but a peer may, in an empty last fragment.
#[test]
fn an_empty_data_set_is_received() {
    let store = store();
    let set = whole(&store);
    assert_eq!(
        Reassembler::new([1]).receive(&pdu(&[(1, &set), (1, b"\x02")])),
        Ok(vec![command(1, store), Part::End])
    );
}

// Covers: REQ-NET-0005
#[test]
fn data_before_the_command() {
    let reason = AbortReason::UnexpectedPduParameter;
    let error = PdvError::UnexpectedData { offset: 6 };
    for header in [DATA, LAST_DATA] {
        refused(&[pdu(&[(1, &pdv(header, b"data"))])], error, reason);
    }
    // The command set has begun, but its last fragment has not come.
    let start = pdv(COMMAND, &store().as_bytes()[..10]);
    refused(
        &[pdu(&[(1, &start)]), pdu(&[(1, b"\x02data")])],
        error,
        reason,
    );
    let error = PdvError::UnexpectedData { offset: 6 + 5 + 11 };
    refused(&[pdu(&[(1, &start), (1, b"\x02data")])], error, reason);
}

// Covers: REQ-NET-0005
#[test]
fn data_after_a_command_without_a_data_set() {
    refused(
        &[pdu(&[(1, &whole(&echo()))]), pdu(&[(1, b"\x02data")])],
        PdvError::UnexpectedData { offset: 6 },
        AbortReason::UnexpectedPduParameter,
    );
}

// Covers: REQ-NET-0005
#[test]
fn a_command_before_the_end_of_the_data_set() {
    let reason = AbortReason::UnexpectedPduParameter;
    let (store, echo) = (whole(&store()), whole(&echo()));
    let error = PdvError::UnexpectedCommand { offset: 6 };
    // Right after the command set, and after some data.
    refused(&[pdu(&[(1, &store)]), pdu(&[(1, &echo)])], error, reason);
    refused(
        &[pdu(&[(1, &store), (1, b"\x00data")]), pdu(&[(1, b"\x01")])],
        error,
        reason,
    );
}

// Covers: REQ-NET-0005
#[test]
fn another_context_within_a_message() {
    let reason = AbortReason::InvalidPduParameterValue;
    let error = PdvError::ContextChanged {
        offset: 6,
        context_id: 3,
        expected: 1,
    };
    let store = store();
    let start = pdv(COMMAND, &store.as_bytes()[..10]);
    let rest = pdv(LAST_COMMAND, &store.as_bytes()[10..]);
    refused(&[pdu(&[(1, &start)]), pdu(&[(3, &rest)])], error, reason);
    let store = whole(&store);
    refused(
        &[pdu(&[(1, &store)]), pdu(&[(3, b"\x02data")])],
        error,
        reason,
    );
    // Two messages interleaved.
    refused(&[pdu(&[(1, &store)]), pdu(&[(3, &store)])], error, reason);
}

// Covers: REQ-NET-0005
#[test]
fn a_context_that_was_not_accepted() {
    let reason = AbortReason::InvalidPduParameterValue;
    let (store, echo) = (whole(&store()), whole(&echo()));
    for context_id in [0, 2, 5, 255] {
        let error = PdvError::ContextNotAccepted {
            offset: 6,
            context_id,
        };
        refused(&[pdu(&[(context_id, &echo)])], error, reason);
        refused(
            &[pdu(&[(1, &store)]), pdu(&[(context_id, b"\x02data")])],
            error,
            reason,
        );
    }
    let received = Reassembler::new([]).receive(&pdu(&[(1, &echo)]));
    assert!(matches!(received, Err(PdvError::ContextNotAccepted { .. })));
}

// Covers: REQ-NET-0005
#[test]
fn a_value_without_a_control_header() {
    let error = PdvError::NoControlHeader { offset: 6 };
    let reason = AbortReason::InvalidPduParameterValue;
    refused(&[pdu(&[(1, b"")])], error, reason);
    refused(
        &[pdu(&[(1, &whole(&store()))]), pdu(&[(1, b"")])],
        error,
        reason,
    );
}

// Covers: REQ-NET-0005
#[test]
fn a_fragment_of_odd_length() {
    let reason = AbortReason::InvalidPduParameterValue;
    let store = store();
    let start = pdv(COMMAND, &store.as_bytes()[..11]);
    let error = PdvError::OddLength {
        offset: 6,
        length: 11,
    };
    refused(&[pdu(&[(1, &start)])], error, reason);
    let error = PdvError::OddLength {
        offset: 6,
        length: 5,
    };
    for header in [DATA, LAST_DATA] {
        let data = pdv(header, b"12345");
        refused(
            &[pdu(&[(1, &whole(&store))]), pdu(&[(1, &data)])],
            error,
            reason,
        );
    }
}

// Covers: REQ-NET-0005
// The presentation data values of a PDU shall be of one message (PS3.8 Annex E.1).
#[test]
fn two_messages_in_a_pdu() {
    let reason = AbortReason::UnexpectedPduParameter;
    let (store, echo) = (whole(&store()), whole(&echo()));
    let error = PdvError::AfterEnd {
        offset: 6 + 5 + echo.len() as u64,
    };
    // Whatever comes after the end, nothing of the PDU is given.
    for after in [(1, &echo[..]), (3, &echo), (1, b"\x02data"), (1, b"\x02")] {
        refused(&[pdu(&[(1, &echo), after])], error, reason);
    }
    // The end of one message, and the start of the next.
    refused(
        &[pdu(&[(1, &store)]), pdu(&[(1, b"\x02data"), (1, &echo)])],
        PdvError::AfterEnd { offset: 6 + 5 + 5 },
        reason,
    );
}

// Covers: REQ-NET-0005
#[test]
fn a_malformed_command_set() {
    let reason = AbortReason::InvalidPduParameterValue;
    let echo = echo();
    let cut = pdv(LAST_COMMAND, &echo.as_bytes()[..10]);
    let fault = CommandSetError::ElementOverrun {
        offset: 0,
        needed: 12,
        remaining: 10,
    };
    let error = PdvError::CommandSet(fault);
    refused(&[pdu(&[(1, &cut)])], error, reason);
    let source = std::error::Error::source(&error).map(ToString::to_string);
    assert_eq!(source, Some(fault.to_string()));

    // The same in two fragments.
    let start = pdv(COMMAND, &echo.as_bytes()[..6]);
    let rest = pdv(LAST_COMMAND, &echo.as_bytes()[6..10]);
    refused(&[pdu(&[(1, &start), (1, &rest)])], error, reason);
    // Nothing at all.
    let error = PdvError::CommandSet(CommandSetError::Missing {
        tag: tags::COMMAND_GROUP_LENGTH,
    });
    refused(&[pdu(&[(1, b"\x01"), (1, b"\x03")])], error, reason);
}

// Covers: REQ-NET-0005
#[test]
fn the_limit_of_the_command_set() {
    let set = echo();
    let bytes = set.as_bytes();
    let len = u32::try_from(bytes.len()).unwrap();
    // In one fragment, and in fragments of 2 bytes, each in a PDU of its own.
    for size in [bytes.len(), 2] {
        let (before, last) = bytes.split_at((bytes.len() - 1) / size * size);
        let mut exact = Reassembler::new([1]).with_max_command_len(len);
        let mut over = Reassembler::new([1]).with_max_command_len(len - 1);
        for fragment in before.chunks(size) {
            let fragment = pdv(COMMAND, fragment);
            assert_eq!(exact.receive(&pdu(&[(1, &fragment)])), Ok(vec![]));
            assert_eq!(over.receive(&pdu(&[(1, &fragment)])), Ok(vec![]));
        }
        let last = pdv(LAST_COMMAND, last);
        let last = pdu(&[(1, &last)]);
        let expected = vec![command(1, set.clone()), Part::End];
        assert_eq!(exact.receive(&last), Ok(expected));
        let error = PdvError::CommandTooLong {
            offset: 6,
            length: u64::from(len),
            max: len - 1,
        };
        assert_eq!(over.receive(&last), Err(error));
        assert_eq!(over.receive(&last), Err(error));
    }
}

// Covers: REQ-NET-0005
#[test]
fn the_default_limit_of_the_command_set() {
    let limit = Reassembler::DEFAULT_MAX_COMMAND_LEN;
    let half = pdv(COMMAND, &vec![0; limit as usize / 2]);
    // Exactly the limit is taken, 2 bytes more are not, though the command set is not complete.
    refused(
        &[
            pdu(&[(1, &half), (1, &half), (1, b"\x01")]),
            pdu(&[(1, b"\x01\x00\x00")]),
        ],
        PdvError::CommandTooLong {
            offset: 6,
            length: u64::from(limit) + 2,
            max: limit,
        },
        AbortReason::NotSpecified,
    );
}

// Covers: REQ-NET-0005
#[test]
fn a_breach_aborts_the_association() {
    let (store, echo) = (whole(&store()), whole(&echo()));
    let mut reassembler = Reassembler::new([1, 3]);
    let mut machine = Machine::new();
    for event in [
        Event::TransportRequested,
        Event::AssociateRqPdu { acceptable: true },
        Event::AssociateAccept,
        Event::DataPdu,
    ] {
        let _ = machine.handle(event).expect("an action");
    }
    assert_eq!(machine.state(), State::Sta6);

    reassembler.receive(&pdu(&[(1, &store)])).unwrap();
    let error = reassembler.receive(&pdu(&[(1, &echo)])).unwrap_err();
    let step = machine
        .handle(Event::InvalidPdu(error.abort_reason()))
        .expect("an action");
    let reason = AbortReason::UnexpectedPduParameter;
    assert_eq!(
        step.effects().collect::<Vec<_>>(),
        [
            Effect::SendAbort(Abort::ServiceProvider(reason)),
            Effect::IndicateProviderAbort(Some(reason)),
            Effect::StartArtim,
        ]
    );
    assert_eq!(machine.state(), State::Sta13);
}

// Covers: REQ-NET-0005
// A command set longer than a PDU of the peer, as a response with many Offending Elements can be.
#[test]
fn a_long_command_set() {
    let request = CEchoRq::new(7, Uid::new(uids::VERIFICATION).unwrap());
    let mut response = CEchoRsp::answering(&request, Status::PROCESSING_FAILURE);
    response.detail = StatusDetail::new().with_offending_elements(vec![tags::PATIENT_NAME; 3000]);
    let set = Command::from(response).to_set().unwrap();
    let mut out = Vec::new();
    let mut fragmenter = Fragmenter::new(max(4096)).unwrap();
    fragmenter.start(1, &set, &mut out).unwrap();
    let pdus = sent(&out);
    assert_eq!(pdus.len(), 3);

    let mut reassembler = Reassembler::new([1]);
    let mut commands = Vec::new();
    for (_, context_id, header, fragment) in &pdus {
        let fragment = pdv(*header, fragment);
        for part in reassembler
            .receive(&pdu(&[(*context_id, &fragment)]))
            .unwrap()
        {
            match part {
                Part::Command { set, .. } => commands.push(set),
                part => assert_eq!(part, Part::End),
            }
        }
    }
    assert_eq!(commands, [set]);
    assert!(reassembler.is_idle());
}

// Covers: REQ-NET-0005
// Fragments may hold patient data.
#[test]
fn debug_shows_lengths_only() {
    let mut fragmenter = Fragmenter::new(None).unwrap();
    fragmenter.start(1, &store(), &mut Vec::new()).unwrap();
    feed(&mut fragmenter, &[211; 4], &mut Vec::new());
    let mut reassembler = Reassembler::new([1]);
    let fragment = pdv(COMMAND, &[211; 4]);
    reassembler.receive(&pdu(&[(1, &fragment)])).unwrap();
    let parts = [command(1, echo()), Part::Data(&[211; 4]), Part::End];

    for text in [
        format!("{fragmenter:?}"),
        format!("{reassembler:?}"),
        format!("{parts:?}"),
    ] {
        assert!(text.contains("4 bytes") && !text.contains("211"), "{text}");
    }
}
