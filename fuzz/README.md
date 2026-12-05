# Fuzzing the reader

Coverage-guided fuzzing of `dcmkit_parser::read_file_with` with [cargo-fuzz] and libFuzzer, for
REQ-PARSE-0006: whatever the input, reading returns a data set or a typed error with its byte
offset, and never panics, hangs or allocates without bound.

This is a workspace of its own: the targets need a nightly toolchain and libFuzzer, which the
stable workspace must not depend on.

## Targets

| Target | Input |
|---|---|
| `read_file` | arbitrary bytes |
| `structured` | a plausible file built by [`arbitrary`] — Part-10 header, bare File Meta group or none; any of five encodings; elements, sequences, items and encapsulated Pixel Data with right or deliberately wrong lengths — then a few bytes damaged and possibly cut short. It reaches the structural error paths random bytes rarely get to. |

Both apply [`check`](src/lib.rs): under every combination of `allow_raw` and `strict`,

- reading never panics;
- an error's offset lies within the input (for a deflated data set: within what it may inflate
  to, which the targets cap at 16 MiB);
- a file that reads, and that the writer accepts, reads back.

## Running

```sh
rustup toolchain install nightly
cargo install cargo-fuzz
cd fuzz
cargo +nightly fuzz run read_file seeds -- -max_total_time=60
cargo +nightly fuzz run structured -- -max_total_time=60
```

libFuzzer is Linux and macOS territory; on Windows, run it in WSL. CI runs both targets in
parallel (`.github/workflows/hardening.yml`), with `read_file` also seeded from the conformance
corpus: for 5 minutes each nightly and on demand, and for 60 seconds on a pull request that
changes this workspace or the workflow.

## Seeds and regressions

- `seeds/` — small synthetic files, one per structure the reader handles, written by this
  library (`cargo xtask fuzz-seeds` regenerates them; the output is deterministic). Being our own
  output, they vendor nothing (docs/decisions/0001-conformance-corpus.md).
- `regressions/` — one file per fixed finding: the bytes that reached the reader, named
  `<target>-<short description>.dcm`. For a `structured` finding, that is the rendered file, not
  libFuzzer's artifact.

Both are replayed by `crates/dcmkit-parser/tests/fuzz_inputs.rs` under the same checks on the
stable toolchain, so a finding stays fixed in every `cargo test`. To land a finding: fix it, add
its reproducer to `regressions/`, and keep `check` and that test in step.

[cargo-fuzz]: https://github.com/rust-fuzz/cargo-fuzz
[`arbitrary`]: https://docs.rs/arbitrary

## Licensing

`libfuzzer-sys` bundles LLVM's libFuzzer under the NCSA license, in addition to MIT/Apache-2.0.
It is test tooling in this separate workspace, never a dependency of the library.
