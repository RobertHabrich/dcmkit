//! Writes the seed inputs of the `net` fuzz target into a directory (`fuzz/seeds-net/` by
//! convention, via `cargo xtask fuzz-seeds`): short exchanges with a peer, as the target reads
//! them (`fuzz/src/net.rs`), each with the PDUs this library sends. They are the library's own
//! output, so committing them vendors nothing (docs/decisions/0001-conformance-corpus.md). Each is
//! checked as the target checks it before it is written.
//!
//! Usage: `cargo run -p dcmkit-net --example net_fuzz_seeds -- <dir>`. Not named `fuzz_seeds`
//! as `dcmkit-parser`'s is: examples of one workspace build into one directory.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;

use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::dimse::{self, CEchoRq, CEchoRsp, CStoreRq, Command, Priority, Status};
use dcmkit::net::negotiation::Answer;
use dcmkit::net::pdu::{
    self, Abort, AssociateRj, PData, Pdu, RawPdv, RejectResult, RejectSource, UserRejectReason,
};
use dcmkit::net::pdv::Fragmenter;
use dcmkit::net::state::Event;

#[allow(
    dead_code,
    unreachable_pub,
    reason = "shared with the fuzz target and the replay test, which use the rest"
)]
#[path = "../../../fuzz/src/net.rs"]
mod net;

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: net_fuzz_seeds <dir>");
        return ExitCode::from(2);
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("net_fuzz_seeds: cannot create {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    for (name, bytes) in seeds() {
        let _ = net::check(&bytes);
        let path = dir.join(name);
        if let Err(e) = std::fs::write(&path, bytes) {
            eprintln!("net_fuzz_seeds: cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// The indices into `net::STARTS` the seeds start from.
const STA2: u8 = 1;
const STA5: u8 = 4;
const STA6_ACCEPTOR: u8 = 6;
const STA7_REQUESTOR: u8 = 7;

/// The configuration of `net::Config` with the default limits, in which the presentation
/// contexts 1, 3 and 5 are accepted before any negotiation.
const CONTEXTS_1_3_5: u8 = 0b0_1000;

/// Every seed, by file name.
fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let request = net::own_request().to_pdu().expect("a request");
    let Answer::Accept(accept) = net::acceptor(false).answer(&net::own_request()) else {
        panic!("the acceptor answers every called AE title");
    };
    let accept = accept.to_pdu(&request).expect("an acceptance");
    let echo = CEchoRq::new(1, uid(uids::VERIFICATION));
    let echo_rq = command(&echo.clone().into());
    let echo_rsp = command(&CEchoRsp::answering(&echo, Status::SUCCESS).into());
    let mut unsupported = request.clone();
    unsupported.protocol_version = 2;
    let rejection = AssociateRj {
        result: RejectResult::Permanent,
        source: RejectSource::ServiceUser(UserRejectReason::NoReasonGiven),
    };
    let echo_rq = last_command_fragment(&echo_rq);
    let echo_rsp = last_command_fragment(&echo_rsp);
    vec![
        (
            "acceptor-echo.bin",
            seed(
                STA2,
                0,
                &[
                    None,
                    Some(Event::AssociateAccept),
                    None,
                    Some(Event::ReleaseResponse),
                ],
                &[
                    Pdu::AssociateRq(request.clone()),
                    Pdu::PData(PData {
                        pdvs: vec![pdv(1, &echo_rq)],
                    }),
                    Pdu::ReleaseRq,
                ],
            ),
        ),
        (
            "requestor-echo.bin",
            seed(
                STA5,
                0,
                &[None, None, Some(Event::ReleaseRequest)],
                &[
                    Pdu::AssociateAc(accept),
                    Pdu::PData(PData {
                        pdvs: vec![pdv(1, &echo_rsp)],
                    }),
                    Pdu::ReleaseRp,
                ],
            ),
        ),
        (
            "requestor-rejected.bin",
            seed(STA5, 0, &[], &[Pdu::AssociateRj(rejection)]),
        ),
        (
            "provider-rejects.bin",
            seed(STA2, 0, &[], &[Pdu::AssociateRq(unsupported)]),
        ),
        (
            "aborted.bin",
            seed(STA6_ACCEPTOR, 0, &[], &[Pdu::Abort(Abort::ServiceUser)]),
        ),
        (
            "release-collision.bin",
            seed(
                STA7_REQUESTOR,
                0,
                &[None, Some(Event::ReleaseResponse)],
                &[Pdu::ReleaseRq, Pdu::ReleaseRp],
            ),
        ),
        ("store-fragments.bin", store_fragments()),
    ]
}

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a valid UID")
}

/// The command set of `command`.
fn command(command: &Command) -> Vec<u8> {
    dimse::encode(command).expect("a command that can be sent")
}

/// A command set as the presentation data value of its only fragment: the Message Control Header
/// of the last command fragment (PS3.8 Annex E.2), then the command set.
fn last_command_fragment(set: &[u8]) -> Vec<u8> {
    let mut value = vec![0b11];
    value.extend_from_slice(set);
    value
}

fn pdv(context_id: u8, data: &[u8]) -> RawPdv<'_> {
    RawPdv { context_id, data }
}

/// An input: its header, the local events, and the PDUs the peer sends.
fn seed(start: u8, config: u8, script: &[Option<Event>], pdus: &[Pdu<'_>]) -> Vec<u8> {
    let mut bytes = vec![
        start,
        config,
        u8::try_from(script.len()).expect("a short script"),
    ];
    bytes.extend(script.iter().map(|&event| net::local_event_code(event)));
    for pdu in pdus {
        pdu::encode(pdu, &mut bytes).expect("a PDU that can be sent");
    }
    bytes
}

/// A C-STORE request with a data set of 100 bytes in presentation context 3, in P-DATA-TF PDUs
/// of at most 64 bytes, to an established association; then the peer releases it.
fn store_fragments() -> Vec<u8> {
    let request = CStoreRq::new(
        7,
        uid(uids::CT_IMAGE_STORAGE),
        uid("1.2.826.0.1.3680043.9.9999.1"),
        Priority::Medium,
    );
    let set = Command::from(request).to_set().expect("a command set");
    let mut bytes = seed(STA6_ACCEPTOR, CONTEXTS_1_3_5, &[], &[]);
    let mut fragmenter = Fragmenter::new(NonZeroU32::new(64)).expect("room for a fragment");
    let mut pdus = Vec::new();
    fragmenter.start(3, &set, &mut pdus).expect("a command set");
    let mut data_set = &[0x42; 100][..];
    while fragmenter
        .data(&mut data_set, &mut pdus)
        .expect("the data set")
    {
        bytes.append(&mut pdus);
    }
    fragmenter
        .finish(&mut pdus)
        .expect("the end of the data set");
    bytes.append(&mut pdus);
    pdu::encode(&Pdu::ReleaseRq, &mut bytes).expect("a PDU that can be sent");
    bytes
}
