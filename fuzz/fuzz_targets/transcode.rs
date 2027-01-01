//! Arbitrary bytes as a small image instance, converted from one transfer syntax to another
//! (`src/codecs/transcode.rs`).

#![no_main]

use dcmkit_fuzz::codecs::{jpeg_xl, transcode};
use libfuzzer_sys::Corpus;

// JPEG XL has a target of its own, `jpeg_xl`, as it does not keep to the limits of this one.
libfuzzer_sys::fuzz_target!(|bytes: &[u8]| -> Corpus {
    if jpeg_xl::in_transcode(bytes) {
        return Corpus::Reject;
    }
    let _ = transcode::check(bytes);
    Corpus::Keep
});
