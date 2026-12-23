//! Replays the inputs of the `net` fuzz target as ordinary tests (REQ-NET-0001 to REQ-NET-0005):
//! the committed seeds (`fuzz/seeds-net/`) and every reproducer of a fixed finding of that target
//! (`fuzz/regressions/net-*`), under the checks the target applies, so a finding stays fixed
//! without a nightly toolchain or libFuzzer.
//!
//! The checks are not copied: this test includes the fuzz workspace's `fuzz/src/net.rs` itself,
//! which depends on nothing but this library and the crates it depends on.

use std::path::{Path, PathBuf};

use dcmkit::net::pdu::{self, Decoded, PduLimits};

#[allow(
    dead_code,
    unreachable_pub,
    reason = "shared with the fuzz target and the seed generator, which use the rest"
)]
#[path = "../../../../../fuzz/src/net.rs"]
mod net;

fn fuzz_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz")
        .join(name)
}

/// The regular files directly in `dir` whose names start with `prefix` and end with `.bin`, as
/// the seed generator and the regressions name them, sorted; none if `dir` does not exist.
fn files(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.extension().is_some_and(|extension| extension == "bin")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(prefix))
        })
        .collect();
    files.sort();
    files
}

#[test]
fn every_seed_is_whole_pdus_and_passes_the_fuzz_checks() {
    // Covers: REQ-NET-0001, REQ-NET-0002, REQ-NET-0003, REQ-NET-0004, REQ-NET-0005
    let seeds = files(&fuzz_dir("seeds-net"), "");
    assert!(
        seeds.len() >= 7,
        "seeds missing: run `cargo xtask fuzz-seeds`"
    );
    for path in seeds {
        let bytes = std::fs::read(&path).expect("readable");
        let mut rest = net::Input::parse(&bytes).stream;
        assert!(!rest.is_empty(), "seed {} sends nothing", path.display());
        while !rest.is_empty() {
            match pdu::decode(rest, &PduLimits::new()) {
                Ok(Decoded::Pdu { len, .. }) => rest = &rest[len..],
                other => panic!("seed {} has no whole PDU: {other:?}", path.display()),
            }
        }
        let summary = net::check(&bytes);
        // The seeds made to carry a message still get one through.
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let (commands, data) = match name {
            "acceptor-echo" | "requestor-echo" => (1, 0),
            "store-fragments" => (1, 100),
            _ => (0, 0),
        };
        assert_eq!(
            (summary.commands, summary.data),
            (commands, data),
            "seed {name}: {summary:?}"
        );
    }
}

#[test]
fn every_fuzzer_finding_stays_fixed() {
    // Covers: REQ-NET-0001, REQ-NET-0002, REQ-NET-0003, REQ-NET-0004, REQ-NET-0005
    for path in files(&fuzz_dir("regressions"), "net-") {
        let bytes = std::fs::read(&path).expect("readable");
        let _ = net::check(&bytes);
    }
}

#[test]
fn every_start_reaches_its_state() {
    // Covers: REQ-NET-0003
    use dcmkit::net::state::{Machine, State};
    let expected = [
        State::Sta1,
        State::Sta2,
        State::Sta3,
        State::Sta4,
        State::Sta5,
        State::Sta6,
        State::Sta6,
        State::Sta7,
        State::Sta7,
        State::Sta8,
        State::Sta8,
        State::Sta9,
        State::Sta10,
        State::Sta11,
        State::Sta12,
        State::Sta13,
        State::Sta13,
        State::Sta13,
        State::Sta13,
        State::Sta13,
    ];
    assert_eq!(net::STARTS.len(), expected.len());
    for (path, state) in net::STARTS.iter().zip(expected) {
        let mut machine = Machine::new();
        for &event in *path {
            let _ = machine.handle(event).expect("an action");
        }
        assert_eq!(machine.state(), state, "{path:?}");
    }
}

#[test]
fn any_short_input_passes_the_fuzz_checks() {
    // Covers: REQ-NET-0001, REQ-NET-0003
    // Every start and configuration (bits 0 to 5), with nothing sent, a lone byte, and a cut-off
    // header. Under Miri, the configurations that set none or all of the bits.
    let configs: Vec<u8> = if cfg!(miri) {
        vec![0, 0b11_1111]
    } else {
        (0..=0b11_1111).collect()
    };
    for start in 0..u8::try_from(net::STARTS.len()).expect("fits") {
        for &config in &configs {
            for stream in [&[][..], &[0x07], &[0x04, 0, 0, 0]] {
                let mut bytes = vec![start, config, 0];
                bytes.extend_from_slice(stream);
                let _ = net::check(&bytes);
            }
        }
    }
}
