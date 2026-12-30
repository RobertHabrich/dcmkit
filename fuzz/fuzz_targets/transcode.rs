//! Arbitrary bytes as a small image instance, converted from one transfer syntax to another
//! (`src/codecs/transcode.rs`).

#![no_main]

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    let _ = dcmkit_fuzz::codecs::transcode::check(bytes);
});
