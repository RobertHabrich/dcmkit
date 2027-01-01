//! Arbitrary bytes as a codestream of JPEG XL, in an input of the target `codec`, decoded as a frame
//! (`src/codecs/jpeg_xl.rs`).

#![no_main]

use libfuzzer_sys::Corpus;

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| -> Corpus {
    match dcmkit_fuzz::codecs::jpeg_xl::check(bytes) {
        Some(_) => Corpus::Keep,
        None => Corpus::Reject,
    }
});
