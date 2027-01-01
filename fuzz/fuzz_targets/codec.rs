//! Arbitrary bytes as a codestream, with a transfer syntax, attributes and a limit before it, decoded
//! as a frame by the codec of the library (`src/codecs/codec.rs`).

#![no_main]

use dcmkit_fuzz::codecs::{codec, jpeg_xl};
use libfuzzer_sys::Corpus;

// JPEG XL has a target of its own, `jpeg_xl`, as it does not keep to the limits of this one.
libfuzzer_sys::fuzz_target!(|bytes: &[u8]| -> Corpus {
    if jpeg_xl::in_codec(bytes) {
        return Corpus::Reject;
    }
    let _ = codec::check(bytes);
    Corpus::Keep
});
