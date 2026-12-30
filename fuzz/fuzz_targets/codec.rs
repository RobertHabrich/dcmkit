//! Arbitrary bytes as a codestream, with a transfer syntax, attributes and a limit before it, decoded
//! as a frame by the codec of the library (`src/codecs/codec.rs`).

#![no_main]

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    let _ = dcmkit_fuzz::codecs::codec::check(bytes);
});
