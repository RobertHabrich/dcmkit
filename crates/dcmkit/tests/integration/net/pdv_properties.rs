//! Properties of fragmentation and reassembly: any message comes back, whatever the maximum and
//! however it is cut, and no sequence of fragments makes reassembly panic or go on after an error.

use std::num::NonZeroU32;

use dcmkit::core::{Tag, Uid};
use dcmkit::dictionary::{entries, uids};
use dcmkit::net::dimse::{
    CEchoRq, CEchoRsp, CFindRq, CStoreRq, Command, CommandSet, Priority, Status, StatusDetail,
};
use dcmkit::net::pdu::{Decoded, PData, Pdu, PduLimits, RawPdv, decode, encode};
use dcmkit::net::pdv::{Fragmenter, Part, Reassembler};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use proptest::sample::{Index, select};

/// The bits of the Message Control Header (PS3.8 Annex E.2).
const COMMAND: u8 = 1;
const LAST: u8 = 2;

/// The longest data set generated, in 16-bit words.
const MAX_WORDS: usize = if cfg!(miri) { 20 } else { 1000 };

/// A message, and the pieces in which the sender gets its data set.
#[derive(Debug, Clone)]
struct Message {
    context_id: u8,
    command: CommandSet,
    /// Empty if the command has no data set.
    data: Vec<u8>,
    cuts: Vec<Index>,
}

impl Message {
    /// The data set cut into pieces, some of them empty.
    fn pieces(&self) -> Vec<&[u8]> {
        let mut cuts: Vec<usize> = self
            .cuts
            .iter()
            .map(|cut| cut.index(self.data.len() + 1))
            .collect();
        cuts.extend([0, self.data.len()]);
        cuts.sort_unstable();
        cuts.windows(2)
            .map(|cut| &self.data[cut[0]..cut[1]])
            .collect()
    }
}

/// A presentation data value: context ID, Message Control Header, fragment.
type Pdv = (u8, u8, Vec<u8>);

/// A message as received: context ID, command set, data set.
type Received = (u8, CommandSet, Vec<u8>);

fn tag() -> impl Strategy<Value = Tag> {
    any::<Index>().prop_map(|index| entries()[index.index(entries().len())].tag)
}

fn uid() -> impl Strategy<Value = Uid> {
    "[0-2](\\.(0|[1-9][0-9]{0,8})){0,6}".prop_map(|text| Uid::new(&text).expect("a UID"))
}

fn set(command: impl Into<Command>) -> CommandSet {
    command.into().to_set().expect("can be sent")
}

/// A short command set, or one with a list of any length.
fn without_data_set() -> impl Strategy<Value = CommandSet> {
    prop_oneof![
        (any::<u16>(), uid()).prop_map(|(id, sop_class)| set(CEchoRq::new(id, sop_class))),
        (any::<u16>(), vec(tag(), 1..50)).prop_map(|(id, elements)| {
            let verification = Uid::new(uids::VERIFICATION).expect("a UID");
            let request = CEchoRq::new(id, verification);
            let mut response = CEchoRsp::answering(&request, Status::PROCESSING_FAILURE);
            response.detail = StatusDetail::new().with_offending_elements(elements);
            set(response)
        }),
    ]
}

fn with_data_set() -> impl Strategy<Value = CommandSet> {
    prop_oneof![
        (any::<u16>(), uid(), uid()).prop_map(|(id, sop_class, instance)| {
            set(CStoreRq::new(id, sop_class, instance, Priority::Medium))
        }),
        (any::<u16>(), uid()).prop_map(|(id, sop_class)| set(CFindRq::new(
            id,
            sop_class,
            Priority::Low
        ))),
    ]
}

/// The bytes of a data set: any even number of them but 0.
fn data() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        vec(any::<[u8; 2]>(), 1..8),
        vec(any::<[u8; 2]>(), 1..MAX_WORDS),
    ]
    .prop_map(|words| words.concat())
}

fn message() -> impl Strategy<Value = Message> {
    let message = prop_oneof![
        1 => without_data_set().prop_map(|command| (command, Vec::new())),
        3 => (with_data_set(), data()),
    ];
    (select(vec![1, 3, 255]), message, vec(any::<Index>(), 0..8)).prop_map(
        |(context_id, (command, data), cuts)| Message {
            context_id,
            command,
            data,
            cuts,
        },
    )
}

/// A Maximum Length of the peer. The short ones matter most.
fn maximum() -> impl Strategy<Value = Option<NonZeroU32>> {
    prop_oneof![
        3 => (8..40_u32).prop_map(NonZeroU32::new),
        2 => (40..3000_u32).prop_map(NonZeroU32::new),
        1 => (8..=u32::MAX).prop_map(NonZeroU32::new),
        1 => Just(None),
    ]
}

/// Sends `message`, and gives the PDUs.
fn send(fragmenter: &mut Fragmenter, message: &Message) -> Vec<u8> {
    let mut wire = Vec::new();
    fragmenter
        .start(message.context_id, &message.command, &mut wire)
        .expect("starts");
    if message.command.has_data_set() {
        let mut pdu = Vec::new();
        for mut piece in message.pieces() {
            while fragmenter.data(&mut piece, &mut pdu).expect("is due") {
                assert!(!piece.is_empty(), "there is more input");
                assert_eq!(pdus(&pdu, u32::MAX).len(), 1);
                wire.append(&mut pdu);
            }
            assert!(piece.is_empty() && pdu.is_empty());
        }
        fragmenter.finish(&mut wire).expect("finishes");
    }
    assert!(fragmenter.is_idle());
    wire
}

/// The PDUs that `wire` consists of, none of them longer than `maximum`.
fn pdus(mut wire: &[u8], maximum: u32) -> Vec<PData<'_>> {
    let limits = PduLimits::new().with_max_data_len(maximum);
    let mut pdus = Vec::new();
    while !wire.is_empty() {
        match decode(wire, &limits) {
            Ok(Decoded::Pdu {
                pdu: Pdu::PData(pdu),
                len,
            }) => {
                pdus.push(pdu);
                wire = &wire[len..];
            }
            other => panic!("{other:?}"),
        }
    }
    pdus
}

/// Receives all of `pdus`, and gives the messages, all of them whole. The parts must come in their
/// order.
fn receive(reassembler: &mut Reassembler, pdus: &[PData<'_>]) -> Vec<Received> {
    let (mut messages, mut current): (_, Option<Received>) = (Vec::new(), None);
    for pdu in pdus {
        for part in reassembler.receive(pdu).expect("a valid sequence") {
            match part {
                Part::Command { context_id, set } => {
                    assert_eq!(current, None);
                    current = Some((context_id, set, Vec::new()));
                }
                Part::Data(data) => {
                    assert!(!data.is_empty());
                    let (_, _, bytes) = current.as_mut().expect("a command before");
                    bytes.extend_from_slice(data);
                }
                Part::End => messages.push(current.take().expect("a command before")),
            }
        }
    }
    assert_eq!(current, None);
    assert!(reassembler.is_idle());
    messages
}

/// What `message` is when received.
fn expected(message: &Message) -> Received {
    (
        message.context_id,
        message.command.clone(),
        message.data.clone(),
    )
}

/// Fragments that need not fit together: command sets, pieces of data sets, and noise.
fn any_pdv() -> impl Strategy<Value = Pdv> {
    let context_id = prop_oneof![20 => Just(1), 1 => Just(3), 1 => any::<u8>()];
    let set = prop_oneof![without_data_set(), with_data_set()].prop_map(CommandSet::into_bytes);
    let content = prop_oneof![
        3 => set.prop_map(|bytes| (COMMAND | LAST, bytes)),
        1 => Just((COMMAND, Vec::new())),
        4 => (select(vec![0, 0, LAST]), vec(any::<[u8; 2]>(), 0..4))
            .prop_map(|(header, words)| (header, words.concat())),
        1 => (any::<u8>(), vec(any::<u8>(), 0..20)),
    ];
    (context_id, content)
        .prop_map(|(context_id, (header, fragment))| (context_id, header, fragment))
}

/// `pdvs` as they are sent, each with the next of the `reserved` bits 2 to 7.
fn values(pdvs: &[Pdv], reserved: &[u8]) -> Vec<(u8, Vec<u8>)> {
    pdvs.iter()
        .zip(reserved.iter().cycle())
        .map(|((context_id, header, fragment), reserved)| {
            let header = header | reserved << 2;
            (*context_id, [&[header], &fragment[..]].concat())
        })
        .collect()
}

fn raw((context_id, data): &(u8, Vec<u8>)) -> RawPdv<'_> {
    RawPdv {
        context_id: *context_id,
        data,
    }
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    // Covers: REQ-NET-0005
    #[test]
    fn every_message_comes_back(
        messages in vec(message(), 1..4),
        peer in maximum(),
        own in option::of(8..3000_u32),
    ) {
        let mut fragmenter = Fragmenter::new(peer).unwrap();
        if let Some(own) = own {
            fragmenter = fragmenter.with_max_pdu_len(own).unwrap();
        }
        let maximum = peer
            .map_or(u32::MAX, NonZeroU32::get)
            .min(own.unwrap_or(Fragmenter::DEFAULT_MAX_PDU_LEN));
        let mut reassembler = Reassembler::new([1, 3, 255]);
        for message in &messages {
            let wire = send(&mut fragmenter, message);
            let pdus = pdus(&wire, maximum);

            // The rules of PS3.8 Annex E.1 and E.2 for a sender.
            let commands = pdus.iter().filter(|pdu| pdu.pdvs[0].data[0] & COMMAND != 0).count();
            for (i, pdu) in pdus.iter().enumerate() {
                prop_assert_eq!(pdu.pdvs.len(), 1);
                let pdv = pdu.pdvs[0];
                prop_assert_eq!(pdv.context_id, message.context_id);
                let (header, fragment) = pdv.data.split_first().unwrap();
                let is_last = i + 1 == commands || i + 1 == pdus.len();
                let expected = u8::from(i < commands) * COMMAND + u8::from(is_last) * LAST;
                prop_assert_eq!(*header, expected);
                prop_assert!(!fragment.is_empty() && fragment.len() % 2 == 0);
                // No more PDUs than needed.
                prop_assert!(is_last || fragment.len() + 8 > maximum as usize);
            }
            let received = receive(&mut reassembler, &pdus);
            prop_assert_eq!(received, [expected(message)]);
        }
    }

    // Covers: REQ-NET-0005
    // Other senders put several fragments into a PDU, some of them empty, and set reserved bits.
    #[test]
    fn every_grouping_is_the_same(
        messages in vec(message(), 1..3),
        peer in (8..300_u32).prop_map(NonZeroU32::new),
        empty in vec(any::<Index>(), 0..6),
        empty_last in any::<[bool; 2]>(),
        ends in vec(any::<bool>(), 1..20),
        reserved in vec(0..64_u8, 1..20),
    ) {
        let mut fragmenter = Fragmenter::new(peer).unwrap();
        let mut wire = Vec::new();
        for message in &messages {
            let sent = send(&mut fragmenter, message);
            let mut pdvs: Vec<Pdv> = Vec::new();
            for pdu in pdus(&sent, u32::MAX) {
                let pdv = pdu.pdvs[0];
                let (&header, fragment) = pdv.data.split_first().unwrap();
                let kind = header & COMMAND;
                if header & LAST != 0 && empty_last[usize::from(kind)] {
                    // Not marked as the last fragment, but followed by an empty one that is.
                    pdvs.push((pdv.context_id, kind, fragment.to_vec()));
                    pdvs.push((pdv.context_id, header, Vec::new()));
                } else {
                    pdvs.push((pdv.context_id, header, fragment.to_vec()));
                }
            }
            for at in &empty {
                // Of the type of the fragment it comes before.
                let at = at.index(pdvs.len());
                let (context_id, header, _) = pdvs[at];
                pdvs.insert(at, (context_id, header & COMMAND, Vec::new()));
            }

            // A PDU ends where `ends` says so, and with its message.
            let values = values(&pdvs, &reserved);
            let mut group = Vec::new();
            for (i, (value, ends)) in values.iter().zip(ends.iter().cycle()).enumerate() {
                group.push(raw(value));
                if *ends || i + 1 == values.len() {
                    let pdvs = std::mem::take(&mut group);
                    encode(&Pdu::PData(PData { pdvs }), &mut wire).unwrap();
                }
            }
        }
        let mut reassembler = Reassembler::new([1, 3, 255]);
        let received = receive(&mut reassembler, &pdus(&wire, u32::MAX));
        prop_assert_eq!(received, messages.iter().map(expected).collect::<Vec<_>>());
    }

    // Covers: REQ-NET-0005
    // Whatever comes, nothing panics. The parts come in their order, and an error is the end.
    #[test]
    fn nothing_goes_on_after_an_error(
        pdus in vec(vec(any_pdv(), 0..4), 1..12),
        max in prop_oneof![Just(Reassembler::DEFAULT_MAX_COMMAND_LEN), 0..200_u32],
    ) {
        let mut reassembler = Reassembler::new([1, 3]).with_max_command_len(max);
        // The error, and whether the message that has begun has a data set.
        let (mut failed, mut within) = (None, None);
        for pdvs in pdus {
            let values = values(&pdvs, &[0]);
            let pdvs = values.iter().map(raw).collect();
            let result = reassembler.receive(&PData { pdvs });
            if let Some(error) = failed {
                prop_assert_eq!(result, Err(error));
                continue;
            }
            let parts = match result {
                Ok(parts) => parts,
                Err(error) => {
                    prop_assert!(!error.to_string().is_empty());
                    prop_assert!(!reassembler.is_idle());
                    failed = Some(error);
                    continue;
                }
            };
            for (i, part) in parts.iter().enumerate() {
                match part {
                    Part::Command { set, .. } => {
                        prop_assert_eq!(within, None);
                        prop_assert!(set.as_bytes().len() <= max as usize);
                        within = Some(set.has_data_set());
                    }
                    Part::Data(data) => {
                        prop_assert_eq!(within, Some(true));
                        prop_assert!(!data.is_empty() && data.len() % 2 == 0);
                    }
                    Part::End => {
                        prop_assert!(within.take().is_some());
                        prop_assert_eq!(i + 1, parts.len());
                    }
                }
            }
            prop_assert!(!(reassembler.is_idle() && within.is_some()));
        }
    }
}
