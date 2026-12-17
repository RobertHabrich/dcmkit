//! Arbitrary bytes as what a peer sends, through the network protocol: the PDUs, the negotiation,
//! the messages and their command sets, and the state machine, from any state (`src/net.rs`).

#![no_main]

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    let _ = dcmkit_fuzz::net::check(bytes);
});
