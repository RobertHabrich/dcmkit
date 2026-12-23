//! What the `net` fuzz target checks: bytes as a peer sends them, through the network protocol of
//! `dcmkit::net` (REQ-NET-0001 to REQ-NET-0005).
//!
//! [`check`] splits what the peer sends into PDUs, reads the negotiation of the associate PDUs,
//! puts the messages of the P-DATA-TF PDUs together and decodes their command sets, and drives
//! the Upper Layer state machine with the events all that stands for, from any state, with local
//! events in between. It does what the driver of an association does with what it receives
//! (`association` in `dcmkit::net`), so a peer that sends anything in any state is covered.
//!
//! This file is shared: `crates/dcmkit/tests/integration/net/fuzz_inputs.rs` includes it with
//! `#[path]`, to replay the committed seeds and regressions on the stable toolchain, and the
//! `net_fuzz_seeds` example of `dcmkit` includes it to check the seeds it writes. It uses the
//! library and the crates it depends on, and nothing of the fuzz workspace.
//!
//! # The input
//!
//! | Bytes | Meaning |
//! |---|---|
//! | 0 | where the machine starts: an index into [`STARTS`], modulo its length |
//! | 1 | the configuration, see [`Config`] |
//! | 2 | `n`, the number of local events that follow |
//! | 3 to `n` + 2 | the local events, see [`Peer::local`]: the one at index `i` happens before the peer's `i`-th PDU arrives, those left after the last |
//! | the rest | what the peer sends |
//!
//! Missing bytes of the first three count as 0.

use std::collections::BTreeSet;

use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::dimse::{self, Command, CommandSet, Status};
use dcmkit::net::negotiation::{
    Acceptor, AeTitle, Answer, AssociationAccept, AssociationRequest, ProposedContext, Reply, Roles,
};
use dcmkit::net::pdu::{
    self, Abort, AbortReason, AssociateAc, AssociateRq, Decoded, PData, Pdu, PduLimits, PduType,
    RawItem,
};
use dcmkit::net::pdv::{Part, Reassembler};
use dcmkit::net::state::{Effect, Event, Machine, State, Step};
use dcmkit::parser::Implementation;

/// The bytes before the local events: the start, the configuration and their number.
pub const HEADER_LEN: usize = 3;

/// The called AE title of the request the machine sends as requestor, and the only one the
/// acceptor answers to if [`Config::one_title`] says so.
pub const CALLED_AE_TITLE: &str = "ANY-SCP";

/// The calling AE title of the request the machine sends as requestor.
pub const CALLING_AE_TITLE: &str = "FUZZ-SCU";

/// The PDU-length of the PDUs of fixed length (PS3.8 §9.3.4, §9.3.6 to §9.3.8).
const SHORT_PDU_LEN: usize = 4;

/// The bytes of PDU-type, a reserved byte and PDU-length, which start every PDU (PS3.8 §9.3.1).
const PDU_HEADER_LEN: usize = 6;

/// The local events, by their code modulo the length; `None` is no event.
pub const LOCAL_EVENTS: [Option<Event>; 12] = [
    None,
    Some(Event::AssociateRequest),
    Some(Event::TransportOpened),
    Some(Event::TransportRequested),
    Some(Event::AssociateAccept),
    Some(Event::AssociateReject),
    Some(Event::DataRequest),
    Some(Event::ReleaseRequest),
    Some(Event::ReleaseResponse),
    Some(Event::AbortRequest),
    Some(Event::TransportClosed),
    Some(Event::ArtimExpired),
];

/// The code of a local event in [`LOCAL_EVENTS`]: what to write into an input.
///
/// # Panics
/// If `event` is no local event.
#[must_use]
pub fn local_event_code(event: Option<Event>) -> u8 {
    let index = LOCAL_EVENTS
        .iter()
        .position(|local| *local == event)
        .unwrap_or_else(|| panic!("{event:?} is no local event"));
    u8::try_from(index).unwrap_or(u8::MAX)
}

const ACCEPTABLE_RQ: Event = Event::AssociateRqPdu { acceptable: true };
const UNACCEPTABLE_RQ: Event = Event::AssociateRqPdu { acceptable: false };

/// The paths from [`State::Sta1`] to every state of PS3.8 Table 9-10, on the side of the
/// requestor and of the acceptor where both can be there, and to [`State::Sta13`] on several
/// ways. Each ends in the state named in its comment.
pub const STARTS: [&[Event]; 20] = {
    use Event::{
        AbortRequest, AssociateAcPdu, AssociateAccept, AssociateReject, AssociateRequest,
        ReleaseRequest, ReleaseResponse, ReleaseRpPdu, ReleaseRqPdu, TransportOpened,
        TransportRequested,
    };
    [
        // 0: Sta1.
        &[],
        // 1: Sta2, the acceptor awaiting the request.
        &[TransportRequested],
        // 2: Sta3, the acceptor's application to answer the request.
        &[TransportRequested, ACCEPTABLE_RQ],
        // 3: Sta4, the requestor's connection being opened.
        &[AssociateRequest],
        // 4: Sta5, the requestor awaiting the answer.
        &[AssociateRequest, TransportOpened],
        // 5: Sta6, the requestor.
        &[AssociateRequest, TransportOpened, AssociateAcPdu],
        // 6: Sta6, the acceptor.
        &[TransportRequested, ACCEPTABLE_RQ, AssociateAccept],
        // 7: Sta7, the requestor.
        &[
            AssociateRequest,
            TransportOpened,
            AssociateAcPdu,
            ReleaseRequest,
        ],
        // 8: Sta7, the acceptor.
        &[
            TransportRequested,
            ACCEPTABLE_RQ,
            AssociateAccept,
            ReleaseRequest,
        ],
        // 9: Sta8, the requestor.
        &[
            AssociateRequest,
            TransportOpened,
            AssociateAcPdu,
            ReleaseRqPdu,
        ],
        // 10: Sta8, the acceptor.
        &[
            TransportRequested,
            ACCEPTABLE_RQ,
            AssociateAccept,
            ReleaseRqPdu,
        ],
        // 11: Sta9, a release collision on the requestor's side.
        &[
            AssociateRequest,
            TransportOpened,
            AssociateAcPdu,
            ReleaseRequest,
            ReleaseRqPdu,
        ],
        // 12: Sta10, a release collision on the acceptor's side.
        &[
            TransportRequested,
            ACCEPTABLE_RQ,
            AssociateAccept,
            ReleaseRequest,
            ReleaseRqPdu,
        ],
        // 13: Sta11.
        &[
            AssociateRequest,
            TransportOpened,
            AssociateAcPdu,
            ReleaseRequest,
            ReleaseRqPdu,
            ReleaseResponse,
        ],
        // 14: Sta12.
        &[
            TransportRequested,
            ACCEPTABLE_RQ,
            AssociateAccept,
            ReleaseRequest,
            ReleaseRqPdu,
            ReleaseRpPdu,
        ],
        // 15: Sta13, the request rejected by the service-provider.
        &[TransportRequested, UNACCEPTABLE_RQ],
        // 16: Sta13, the request rejected by the application.
        &[TransportRequested, ACCEPTABLE_RQ, AssociateReject],
        // 17: Sta13, the requestor has aborted.
        &[AssociateRequest, TransportOpened, AbortRequest],
        // 18: Sta13, the requestor has answered the peer's release.
        &[
            AssociateRequest,
            TransportOpened,
            AssociateAcPdu,
            ReleaseRqPdu,
            ReleaseResponse,
        ],
        // 19: Sta13, the acceptor has answered the peer's release.
        &[
            TransportRequested,
            ACCEPTABLE_RQ,
            AssociateAccept,
            ReleaseRqPdu,
            ReleaseResponse,
        ],
    ]
};

/// The configuration of a run, from byte 1 of the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Bits 0 and 1: the limits PDUs are decoded with, see [`Config::limits`].
    pub limits: PduLimits,
    /// Bit 2: the limit of a command set, the default one or [`SMALL_COMMAND_LEN`].
    pub max_command_len: u32,
    /// Bits 3 and 4: the presentation contexts accepted until a negotiation in the input says
    /// otherwise: 1; 1, 3 and 5; every odd ID; every ID.
    pub accepted: u8,
    /// Bit 5: the acceptor answers only to [`CALLED_AE_TITLE`].
    pub one_title: bool,
}

/// The small limit of a command set: shorter than most of them.
pub const SMALL_COMMAND_LEN: u32 = 64;

impl Config {
    /// The configuration that `byte` stands for.
    #[must_use]
    pub fn from_byte(byte: u8) -> Self {
        let limits = match byte & 0b11 {
            0 => PduLimits::new(),
            1 => PduLimits::new()
                .with_max_associate_len(4096)
                .with_max_data_len(1024),
            // The least that lets an associate PDU, and a P-DATA-TF PDU, through: without any
            // item, and with one empty fragment.
            2 => PduLimits::new()
                .with_max_associate_len(68)
                .with_max_data_len(6),
            _ => PduLimits::new()
                .with_max_associate_len(u32::MAX)
                .with_max_data_len(u32::MAX),
        };
        Self {
            limits,
            max_command_len: if byte & 0b100 == 0 {
                Reassembler::DEFAULT_MAX_COMMAND_LEN
            } else {
                SMALL_COMMAND_LEN
            },
            accepted: (byte >> 3) & 0b11,
            one_title: byte & 0b10_0000 != 0,
        }
    }

    /// The IDs of the presentation contexts accepted before any negotiation.
    fn accepted_ids(self) -> Vec<u8> {
        match self.accepted {
            0 => vec![1],
            1 => vec![1, 3, 5],
            2 => (1..=u8::MAX).step_by(2).collect(),
            _ => (0..=u8::MAX).collect(),
        }
    }
}

/// An input taken apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input<'a> {
    /// The index into [`STARTS`].
    pub start: usize,
    /// The configuration.
    pub config: Config,
    /// The local events, as codes.
    pub script: &'a [u8],
    /// What the peer sends.
    pub stream: &'a [u8],
}

impl<'a> Input<'a> {
    /// Takes `bytes` apart. Any bytes are an input.
    #[must_use]
    pub fn parse(bytes: &'a [u8]) -> Self {
        let byte = |index| bytes.get(index).copied().unwrap_or(0);
        let rest = bytes.get(HEADER_LEN..).unwrap_or_default();
        let (script, stream) = rest.split_at(usize::from(byte(2)).min(rest.len()));
        Self {
            start: usize::from(byte(0)) % STARTS.len(),
            config: Config::from_byte(byte(1)),
            script,
            stream,
        }
    }
}

/// Runs `bytes` as an input (see the [module documentation](self)), and checks what the library
/// promises for anything a peer sends:
///
/// - nothing panics (libFuzzer reports it);
/// - a decoded PDU is no longer than the limits allow, and is incomplete when cut before its last
///   byte or right after its header (REQ-NET-0001);
/// - a PDU, a request, an acceptance and a command decoded and encoded again decode to the same
///   (REQ-NET-0001, REQ-NET-0002, REQ-NET-0004), and the acceptor's answer fits the request
///   (REQ-NET-0002);
/// - a PDU that arrives on an open connection always has an action in the state machine, what the
///   caller has by carrying out the effects fits the state, and a lost connection ends in
///   [`State::Sta1`] (REQ-NET-0003);
/// - every message is a command set no longer than its limit, data of even length and an end, in
///   an accepted presentation context, and after a fault the reassembly stays failed
///   (REQ-NET-0005).
///
/// Returns how far the run got, which the fuzz target ignores.
///
/// # Panics
/// When a promise is broken: that is the finding.
#[must_use]
pub fn check(bytes: &[u8]) -> Summary {
    let input = Input::parse(bytes);
    let mut peer = Peer::new(input.config);
    for &event in STARTS.get(input.start).copied().unwrap_or_default() {
        let step = peer.handle(event);
        assert!(
            step.is_some(),
            "the path to start {} fails at {event}",
            input.start
        );
    }
    let mut script = input.script.iter();
    let mut rest = input.stream;
    loop {
        if let Some(&code) = script.next() {
            peer.local(code);
        }
        if rest.is_empty() || !peer.receiving() {
            break;
        }
        match pdu::decode(rest, &peer.config.limits) {
            Ok(Decoded::Pdu { pdu, len }) => {
                peer.summary.pdus += 1;
                check_pdu(&pdu, len, rest, peer.config.limits);
                rest = rest.get(len..).unwrap_or_default();
                peer.receive(pdu);
            }
            Ok(Decoded::Incomplete { needed }) => {
                assert!(needed > 0, "nothing needed to complete a PDU");
                break;
            }
            Err(error) => {
                describe(&error);
                // Where the next PDU starts is not known: nothing more can be read.
                peer.pdu_event(Event::InvalidPdu(error.abort_reason()));
                break;
            }
        }
    }
    for &code in script {
        peer.local(code);
    }
    if peer.machine.state() != State::Sta1 {
        peer.handle(Event::TransportClosed);
    }
    assert_eq!(
        peer.machine,
        Machine::new(),
        "a lost connection does not end it"
    );
    peer.summary
}

/// How far a run got: for the tests, that a seed still reaches what it was made for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    /// The PDUs decoded.
    pub pdus: usize,
    /// The command sets the reassembly gave.
    pub commands: usize,
    /// The bytes of data sets it gave.
    pub data: usize,
}

/// A registered UID.
fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a registered UID")
}

/// A valid AE title.
fn title(title: &str) -> AeTitle {
    AeTitle::new(title).expect("a valid AE title")
}

/// The request the side under test sends as requestor: from [`CALLING_AE_TITLE`] to
/// [`CALLED_AE_TITLE`], with Verification in Implicit VR Little Endian as context 1, and CT Image
/// Storage in Explicit or Implicit VR Little Endian as context 3.
///
/// # Panics
/// Never: it is made of constants.
#[must_use]
pub fn own_request() -> AssociationRequest {
    let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
    let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let contexts = ProposedContext::numbered([
        (uid(uids::VERIFICATION), vec![implicit]),
        (uid(uids::CT_IMAGE_STORAGE), vec![explicit, implicit]),
    ])
    .expect("two contexts");
    AssociationRequest::new(
        title(CALLED_AE_TITLE),
        title(CALLING_AE_TITLE),
        Implementation::LIBRARY,
        contexts,
    )
}

/// The policy of the side under test as acceptor: Verification and CT Image Storage, in either
/// Little Endian transfer syntax, the requestor in both roles for CT; to every called AE title,
/// or only to [`CALLED_AE_TITLE`] if `one_title`.
#[must_use]
pub fn acceptor(one_title: bool) -> Acceptor {
    let (verification, ct) = (uid(uids::VERIFICATION), uid(uids::CT_IMAGE_STORAGE));
    let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
    let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let acceptor = Acceptor::new(Implementation::LIBRARY)
        .with_abstract_syntax(verification, [implicit, explicit])
        .with_abstract_syntax(ct, [explicit, implicit])
        .with_requestor_roles(ct, Roles::BOTH);
    if one_title {
        acceptor.with_called_ae_titles([title(CALLED_AE_TITLE)])
    } else {
        acceptor
    }
}

/// The side of the association under test, as its driver keeps it: the state machine, the timer
/// and the connection it has been told to start and open, and what it negotiated.
#[derive(Debug)]
pub struct Peer {
    config: Config,
    machine: Machine,
    /// Whether the ARTIM timer runs.
    timer: bool,
    /// Whether a transport connection is open, or being opened.
    connection: bool,
    /// What it asks for as requestor, and that request's PDU.
    request: AssociationRequest,
    request_pdu: AssociateRq,
    acceptor: Acceptor,
    reassembler: Reassembler,
    /// The presentation contexts `reassembler` accepts.
    accepted: BTreeSet<u8>,
    /// Whether a message has begun, and if so whether it has a data set.
    message: Option<bool>,
    summary: Summary,
}

impl Peer {
    /// A side in [`State::Sta1`].
    ///
    /// # Panics
    /// Never: the request and the acceptor are made of constants.
    #[must_use]
    pub fn new(config: Config) -> Self {
        let request = own_request();
        let request_pdu = request.to_pdu().expect("a request that can be sent");
        let mut peer = Self {
            config,
            machine: Machine::new(),
            timer: false,
            connection: false,
            request,
            request_pdu,
            acceptor: acceptor(config.one_title),
            reassembler: Reassembler::new([]),
            accepted: BTreeSet::new(),
            message: None,
            summary: Summary::default(),
        };
        peer.accept_contexts(config.accepted_ids());
        peer
    }

    /// Whether a PDU of the peer can arrive: the connection is open, not only being opened. Once
    /// it is closed, nothing more of it arrives (`Effect::CloseTransport`).
    fn receiving(&self) -> bool {
        self.connection && self.machine.state() != State::Sta4
    }

    /// Starts the reassembly of messages anew, in the presentation contexts `ids`.
    fn accept_contexts(&mut self, ids: impl IntoIterator<Item = u8>) {
        self.accepted = ids.into_iter().collect();
        self.reassembler = Reassembler::new(self.accepted.iter().copied())
            .with_max_command_len(self.config.max_command_len);
        self.message = None;
    }

    /// Handles the local event of `code`, if the caller could have it now: the connection is
    /// opened only after it was asked for, a peer connects only where there is none, a connection
    /// closes only if there is one, and the timer expires only if it runs. The application may
    /// ask for anything at any time.
    pub fn local(&mut self, code: u8) {
        let Some(event) = LOCAL_EVENTS
            .get(usize::from(code) % LOCAL_EVENTS.len())
            .copied()
            .flatten()
        else {
            return;
        };
        let possible = match event {
            Event::TransportOpened => self.machine.state() == State::Sta4,
            Event::TransportRequested => !self.connection,
            Event::TransportClosed => self.connection,
            Event::ArtimExpired => self.timer,
            _ => true,
        };
        if possible {
            self.handle(event);
        }
    }

    /// Hands `event` to the machine and keeps track of what its effects do; `None` if the table
    /// has no action for it, which changes nothing.
    fn handle(&mut self, event: Event) -> Option<Step> {
        let before = self.machine;
        let step = match self.machine.handle(event) {
            Ok(step) => step,
            Err(error) => {
                assert_eq!(self.machine, before, "{error} changed the machine");
                assert_eq!((error.state, error.event), (before.state(), event));
                let _ = error.to_string();
                return None;
            }
        };
        assert_eq!(step.state, self.machine.state(), "{event}");
        match event {
            Event::ArtimExpired => self.timer = false,
            Event::TransportClosed => self.connection = false,
            _ => {}
        }
        for effect in step.effects() {
            self.carry_out(effect, before.state(), event);
        }
        let state = self.machine.state();
        assert_eq!(
            self.timer,
            matches!(state, State::Sta2 | State::Sta13),
            "the timer in {state} after {event}"
        );
        assert_eq!(
            self.connection,
            state != State::Sta1,
            "the connection in {state} after {event}"
        );
        Some(step)
    }

    /// Keeps track of `effect` of `event` in the state `before`.
    fn carry_out(&mut self, effect: Effect, before: State, event: Event) {
        match effect {
            Effect::StartArtim => self.timer = true,
            Effect::StopArtim => self.timer = false,
            Effect::OpenTransport | Effect::AcceptTransport => {
                assert!(!self.connection, "a second connection, after {event}");
                self.connection = true;
            }
            Effect::CloseTransport => {
                assert!(self.connection, "nothing to close, after {event}");
                self.connection = false;
            }
            Effect::SendAssociateRq
            | Effect::SendAssociateAc
            | Effect::SendAssociateRj
            | Effect::SendData
            | Effect::SendReleaseRq
            | Effect::SendReleaseRp
            | Effect::SendAbort(_) => {
                assert!(self.connection, "nowhere to send, after {event}");
                let open = before != State::Sta4 || event == Event::TransportOpened;
                assert!(open, "sends before the connection is open, after {event}");
            }
            Effect::IndicateData => {
                assert_eq!(event, Event::DataPdu, "data indicated without data");
            }
            Effect::IndicateAssociate
            | Effect::ConfirmAssociateAccept
            | Effect::ConfirmAssociateReject
            | Effect::IndicateRelease
            | Effect::ConfirmRelease
            | Effect::IndicateAbort
            | Effect::IndicateProviderAbort(_) => {}
        }
    }

    /// Hands the machine `event`, which a PDU received on the open connection stands for.
    fn pdu_event(&mut self, event: Event) {
        let _ = self.pdu_step(event);
    }

    /// [`pdu_event`](Self::pdu_event), with the step. The table has an action for every PDU while
    /// the connection is open.
    fn pdu_step(&mut self, event: Event) -> Step {
        let state = self.machine.state();
        assert!(self.receiving(), "{event} without an open connection");
        self.handle(event)
            .unwrap_or_else(|| panic!("no action for {event} in {state}"))
    }

    /// Handles a PDU of the peer, as the driver of an association does.
    fn receive(&mut self, pdu: Pdu<'_>) {
        let state = self.machine.state();
        let event = match pdu {
            Pdu::AssociateRq(request) => self.request(&request, state),
            Pdu::AssociateAc(accept) => self.acceptance(&accept, state),
            Pdu::AssociateRj(_) => Event::AssociateRjPdu,
            Pdu::PData(data) => return self.data(&data),
            Pdu::ReleaseRq => Event::ReleaseRqPdu,
            Pdu::ReleaseRp => Event::ReleaseRpPdu,
            Pdu::Abort(abort) => Event::AbortPdu(abort),
        };
        self.pdu_event(event);
    }

    /// The event of an A-ASSOCIATE-RQ PDU in `state`. Only in [`State::Sta2`] does its content
    /// matter; it is read in any state, to check it.
    fn request(&mut self, pdu: &AssociateRq, state: State) -> Event {
        let event = match AssociationRequest::from_pdu(pdu) {
            Ok(request) => {
                check_request(&request);
                let contexts = self.answer(&request, pdu);
                if state == State::Sta2 {
                    self.accept_contexts(contexts);
                }
                ACCEPTABLE_RQ
            }
            Err(error) => {
                describe(&error);
                match error.reply() {
                    Reply::Reject(reject) => {
                        check_pdu_trip(&Pdu::AssociateRj(reject));
                        UNACCEPTABLE_RQ
                    }
                    Reply::Abort(reason) => Event::InvalidPdu(reason),
                }
            }
        };
        if state == State::Sta2 {
            event
        } else {
            ACCEPTABLE_RQ
        }
    }

    /// The acceptor's answer to `request`, which arrived in `pdu`, checked; the IDs of the
    /// presentation contexts it accepts.
    fn answer(&self, request: &AssociationRequest, pdu: &AssociateRq) -> Vec<u8> {
        match self.acceptor.answer(request) {
            Answer::Reject(reject) => {
                check_pdu_trip(&Pdu::AssociateRj(reject));
                Vec::new()
            }
            Answer::Accept(accept) => {
                let agreed = request.accepted_contexts(&accept).unwrap_or_else(|error| {
                    panic!("the acceptor's answer does not fit the request: {error}")
                });
                check_accept(&accept, pdu);
                agreed.iter().map(|context| context.id).collect()
            }
        }
    }

    /// The event of an A-ASSOCIATE-AC PDU in `state`. Only in [`State::Sta5`], where it answers
    /// the request, does its content matter; it is read in any state, to check it.
    fn acceptance(&mut self, pdu: &AssociateAc, state: State) -> Event {
        let accept = match AssociationAccept::from_pdu(pdu) {
            Ok(accept) => accept,
            Err(error) => {
                describe(&error);
                let reason = match error.reply() {
                    Reply::Abort(reason) => reason,
                    Reply::Reject(_) => AbortReason::InvalidPduParameterValue,
                };
                return if state == State::Sta5 {
                    Event::InvalidPdu(reason)
                } else {
                    Event::AssociateAcPdu
                };
            }
        };
        check_accept(&accept, &self.request_pdu);
        if state != State::Sta5 {
            return Event::AssociateAcPdu;
        }
        match self.request.accepted_contexts(&accept) {
            Ok(agreed) => {
                self.accept_contexts(agreed.iter().map(|context| context.id));
                Event::AssociateAcPdu
            }
            Err(error) => {
                describe(&error);
                match error.abort() {
                    Abort::ServiceProvider(reason) => Event::InvalidPdu(reason),
                    Abort::ServiceUser | Abort::Other { .. } => Event::AbortRequest,
                }
            }
        }
    }

    /// Handles a P-DATA-TF PDU: its data reaches the reassembly only where the machine indicates
    /// it, and a fault of the fragments aborts the association.
    fn data(&mut self, data: &PData<'_>) {
        let step = self.pdu_step(Event::DataPdu);
        if !step.effects().any(|effect| effect == Effect::IndicateData) {
            return;
        }
        match self.reassembler.receive(data) {
            Ok(parts) => {
                for part in parts {
                    self.part(part);
                }
                // Not idle within a command set as well, which gives no part before its end.
                assert!(
                    self.message.is_none() || !self.reassembler.is_idle(),
                    "idle within a message"
                );
            }
            Err(error) => {
                describe(&error);
                let again = self.reassembler.receive(data);
                assert_eq!(
                    again.err(),
                    Some(error),
                    "the reassembly goes on after {error}"
                );
                assert!(!self.reassembler.is_idle(), "idle after {error}");
                self.pdu_event(Event::InvalidPdu(error.abort_reason()));
            }
        }
    }

    /// Checks a part of a message, in the order of the parts.
    fn part(&mut self, part: Part<'_>) {
        match part {
            Part::Command { context_id, set } => {
                assert_eq!(self.message, None, "a command set within a message");
                assert!(
                    self.accepted.contains(&context_id),
                    "a message in context {context_id}, which was not accepted"
                );
                assert!(
                    set.as_bytes().len() <= self.config.max_command_len as usize,
                    "a command set of {} bytes, over the limit",
                    set.as_bytes().len()
                );
                check_command(&set);
                self.message = Some(set.has_data_set());
                self.summary.commands += 1;
            }
            Part::Data(bytes) => {
                assert_eq!(self.message, Some(true), "data without a data set due");
                assert!(
                    bytes.len() >= 2 && bytes.len() % 2 == 0,
                    "data of {} bytes",
                    bytes.len()
                );
                self.summary.data += bytes.len();
            }
            Part::End => {
                assert!(self.message.is_some(), "the end of no message");
                self.message = None;
            }
        }
    }
}

/// Formats an error both ways, which must not panic.
fn describe(error: &impl std::error::Error) {
    let _ = (error.to_string(), format!("{error:?}"));
}

/// Checks a decoded PDU, `len` bytes at the front of `buf`: no longer than `limits` allow,
/// incomplete without its last byte or with its header alone, and the same when encoded and
/// decoded again.
fn check_pdu(pdu: &Pdu<'_>, len: usize, buf: &[u8], limits: PduLimits) {
    let _ = format!("{pdu:?}");
    let body = len.saturating_sub(PDU_HEADER_LEN);
    let as_usize = |limit: u32| usize::try_from(limit).unwrap_or(usize::MAX);
    match pdu.pdu_type() {
        PduType::AssociateRq | PduType::AssociateAc => assert!(
            body <= as_usize(limits.max_associate_len),
            "an associate PDU of length {body}, over the limit"
        ),
        PduType::PData => assert!(
            body <= as_usize(limits.max_data_len),
            "a P-DATA-TF PDU of length {body}, over the limit"
        ),
        PduType::AssociateRj | PduType::ReleaseRq | PduType::ReleaseRp | PduType::Abort => {
            assert_eq!(body, SHORT_PDU_LEN, "the length of a {}", pdu.pdu_type());
        }
    }
    for (prefix, needed) in [(len - 1, 1), (PDU_HEADER_LEN, body)] {
        let piece = buf.get(..prefix).unwrap_or_default();
        assert_eq!(
            pdu::decode(piece, &limits),
            Ok(Decoded::Incomplete { needed }),
            "the first {prefix} bytes of a {} of {len}",
            pdu.pdu_type()
        );
    }
    let encoded = check_pdu_trip(pdu);
    assert_eq!(encoded.len(), len, "a {} encoded anew", pdu.pdu_type());
}

/// Encodes `pdu`, decodes it again, and checks that it is the same: but for the reserved bytes
/// of an A-ASSOCIATE-RQ PDU, which are received as they come and sent as zeros. Then encodes that,
/// which gives the same bytes. Returns the bytes.
fn check_pdu_trip(pdu: &Pdu<'_>) -> Vec<u8> {
    let mut encoded = Vec::new();
    if let Err(error) = pdu::encode(pdu, &mut encoded) {
        panic!("a decoded {} does not encode: {error}", pdu.pdu_type());
    }
    let again = decode_whole(&encoded);
    match (pdu, &again) {
        (Pdu::AssociateRq(sent), Pdu::AssociateRq(received)) => {
            assert_eq!(
                (
                    sent.protocol_version,
                    sent.called_ae_title,
                    sent.calling_ae_title,
                    &sent.items
                ),
                (
                    received.protocol_version,
                    received.called_ae_title,
                    received.calling_ae_title,
                    &received.items
                ),
                "an A-ASSOCIATE-RQ PDU encoded and decoded"
            );
        }
        _ => assert_eq!(&again, pdu, "a {} encoded and decoded", pdu.pdu_type()),
    }
    let mut twice = Vec::new();
    let result = pdu::encode(&again, &mut twice);
    assert!(
        result.is_ok() && twice == encoded,
        "a {} encoded twice",
        pdu.pdu_type()
    );
    encoded
}

/// The PDU that `bytes` are, all of them, under no limits.
fn decode_whole(bytes: &[u8]) -> Pdu<'_> {
    let unlimited = PduLimits::new()
        .with_max_associate_len(u32::MAX)
        .with_max_data_len(u32::MAX);
    match pdu::decode(bytes, &unlimited) {
        Ok(Decoded::Pdu { pdu, len }) if len == bytes.len() => pdu,
        other => panic!("an encoded PDU decodes as {other:?}"),
    }
}

/// Checks that `request`, if it can be sent, is received as it is.
fn check_request(request: &AssociationRequest) {
    let _ = format!("{request:?}");
    let Ok(pdu) = request.to_pdu() else {
        return;
    };
    let encoded = check_pdu_trip(&Pdu::AssociateRq(pdu));
    let Pdu::AssociateRq(received) = decode_whole(&encoded) else {
        panic!("a request encoded is no request");
    };
    // Unknown items are sent in ascending order of their types (PS3.8 §9.3.1).
    let mut expected = request.clone();
    ascending(&mut expected.unknown);
    ascending(&mut expected.user_information.unknown);
    for context in &mut expected.contexts {
        ascending(&mut context.unknown);
    }
    assert_eq!(
        AssociationRequest::from_pdu(&received),
        Ok(expected),
        "a request encoded and decoded"
    );
}

/// Sorts unknown items by their types, as they are sent; those of a type keep their order.
fn ascending(items: &mut [RawItem]) {
    items.sort_by_key(|item| item.item_type);
}

/// Checks that `accept`, if it can be sent as the answer to `request`, is received as it is.
fn check_accept(accept: &AssociationAccept, request: &AssociateRq) {
    let _ = format!("{accept:?}");
    let Ok(pdu) = accept.to_pdu(request) else {
        return;
    };
    assert_eq!(
        pdu.echoed(),
        AssociateAc::answering(request, Vec::new()).echoed(),
        "an acceptance that does not repeat the request"
    );
    let encoded = check_pdu_trip(&Pdu::AssociateAc(pdu));
    let Pdu::AssociateAc(received) = decode_whole(&encoded) else {
        panic!("an acceptance encoded is no acceptance");
    };
    let mut expected = accept.clone();
    ascending(&mut expected.unknown);
    ascending(&mut expected.user_information.unknown);
    for context in &mut expected.contexts {
        ascending(&mut context.unknown);
    }
    assert_eq!(
        AssociationAccept::from_pdu(&received),
        Ok(expected),
        "an acceptance encoded and decoded"
    );
}

/// Checks a command set the reassembly gave: it decodes from its bytes to the same, its command
/// encoded and decoded again is the same, and the response that refuses it is one.
fn check_command(set: &CommandSet) {
    let _ = format!("{set:?}");
    assert_eq!(
        CommandSet::decode(set.as_bytes()).as_ref(),
        Ok(set),
        "a command set decoded again"
    );
    let _ = (
        set.elements().count(),
        set.message_id(),
        set.message_id_being_responded_to(),
    );
    let command = match Command::from_set(set) {
        Ok(command) => command,
        Err(error) => {
            describe(&error);
            check_refusal(set, Status::PROCESSING_FAILURE);
            return;
        }
    };
    let _ = format!("{command:?}");
    assert_eq!(command.command_field(), set.command_field());
    assert_eq!(command.has_data_set(), set.has_data_set());
    if let Command::Other(_) = command {
        check_refusal(set, Status::UNRECOGNIZED_OPERATION);
    }
    let Ok(encoded) = command.to_set() else {
        return;
    };
    let decoded = CommandSet::decode(encoded.as_bytes());
    assert_eq!(
        decoded.as_ref(),
        Ok(&encoded),
        "an encoded command set decoded"
    );
    assert_eq!(
        Command::from_set(&encoded).as_ref(),
        Ok(&command),
        "a command encoded and decoded"
    );
    assert_eq!(
        dimse::encode(&command).as_deref(),
        Ok(encoded.as_bytes()),
        "a command encoded two ways"
    );
}

/// Checks the response that refuses `set` with `status`, if there is one: a command set without
/// a data set, which answers the Message ID, and a response that can be read.
fn check_refusal(set: &CommandSet, status: Status) {
    let Some(refusal) = set.refusal(status) else {
        return;
    };
    assert_eq!(
        CommandSet::decode(refusal.as_bytes()).as_ref(),
        Ok(&refusal),
        "a refusal decoded"
    );
    assert!(refusal.command_field().is_response() && !refusal.has_data_set());
    assert_eq!(refusal.message_id_being_responded_to(), set.message_id());
    if let Err(error) = Command::from_set(&refusal) {
        panic!(
            "the refusal of {:?} cannot be read: {error}",
            set.command_field()
        );
    }
}
