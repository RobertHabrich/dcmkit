//! Arbitrary bytes as a JPEG file, made a DICOM instance with its metadata kept and removed
//! (`src/codecs/encapsulate.rs`).

#![no_main]

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    let _ = dcmkit_fuzz::codecs::encapsulate::check(bytes);
});
