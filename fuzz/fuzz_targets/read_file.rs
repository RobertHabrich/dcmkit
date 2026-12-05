//! Arbitrary bytes into the reader, under every combination of options.

#![no_main]

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    dcmkit_fuzz::check(bytes);
});
