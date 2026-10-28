//! A plausible element stream, built from the fuzzer's input and then damaged a little, into
//! the reader: reaches the structural error paths that random bytes rarely get to.

#![no_main]

libfuzzer_sys::fuzz_target!(|file: dicom_fuzz::File| {
    dicom_fuzz::check(&file.render());
});
