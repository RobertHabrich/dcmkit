# Fuzzer regressions

One file per fixed fuzzer finding. For the reader's targets, a `.dcm` file: the bytes that reached
the reader, named `<target>-<short description>.dcm`, which
`crates/dcmkit/tests/integration/parser/fuzz_inputs.rs` replays in `cargo test`. For `net`, a `.bin`
file: the input, named `net-<short description>.bin`, which
`crates/dcmkit/tests/integration/net/fuzz_inputs.rs` replays.
