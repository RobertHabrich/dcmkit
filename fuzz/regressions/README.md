# Fuzzer regressions

One `.dcm` file per fixed fuzzer finding: the bytes that reached the reader, named
`<target>-<short description>.dcm`. `crates/dcmkit-parser/tests/fuzz_inputs.rs` replays every
one of them in `cargo test`. Empty until the first finding.
