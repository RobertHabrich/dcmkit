# Fuzzer regressions

One file per fixed fuzzer finding. For the reader's targets, a `.dcm` file: the bytes that reached
the reader, named `<target>-<short description>.dcm`, which
`crates/dcmkit/tests/integration/parser/fuzz_inputs.rs` replays in `cargo test`. For `net`, a `.bin`
file: the input, named `net-<short description>.bin`, which
`crates/dcmkit/tests/integration/net/fuzz_inputs.rs` replays. For the targets of the codecs, the input
as well, named `codec-<short description>.bin`, `jpeg_xl-<short description>.bin`, `transcode-<short description>.bin` and
`encapsulate-<short description>.jpg`, which
`crates/dcmkit/tests/integration/codecs/fuzz_inputs.rs` replays.

The first byte of an input of `codec` and `jpeg_xl`, and the first two of `transcode`, name a transfer syntax. A byte
that names none stands for one all the same, but for another once a codec is added. So change it to
the one that names it, and see that the input still fails without the fix.
