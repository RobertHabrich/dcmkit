# Fuzzing the reader, the network protocol and the codecs

Coverage-guided fuzzing with [cargo-fuzz] and libFuzzer of `dcmkit::parser::read_file_with`, for
REQ-PARSE-0006: whatever the input, reading returns a data set or a typed error with its byte
offset, and never panics, hangs or allocates without bound; of what `dcmkit::net` does with
the bytes a peer sends, for REQ-NET-0001 to REQ-NET-0005; and of what `dcmkit::codecs` does with
compressed images, for REQ-CODEC-0004, REQ-CODEC-0009, REQ-CODEC-0011 and REQ-CODEC-0013.

This is a workspace of its own: the targets need a nightly toolchain and libFuzzer, which the
stable workspace must not depend on.

## Targets

| Target | Input |
|---|---|
| `read_file` | arbitrary bytes |
| `structured` | a plausible file built by [`arbitrary`] — Part-10 header, bare File Meta group or none; any of five encodings; elements, sequences, items and encapsulated Pixel Data with right or deliberately wrong lengths — then a few bytes damaged and possibly cut short. It reaches the structural error paths random bytes rarely get to. |
| `net` | arbitrary bytes as an exchange with a peer: three bytes that choose the state the association starts in and the limits, then local events (timers, the connection, the application's requests), then the bytes the peer sends ([`src/net.rs`](src/net.rs) has the layout). |
| `codec` | arbitrary bytes as the codestream of one frame, after ten that choose the transfer syntax, a limit and the attributes of the image ([`src/codecs/codec.rs`](src/codecs/codec.rs)). The transfer syntaxes are those the library has a decoder for in this build (see "A new codec" below), but for JPEG XL. |
| `jpeg_xl` | the same, for JPEG XL only, with frames of at most 64 KiB ([`src/codecs/jpeg_xl.rs`](src/codecs/jpeg_xl.rs)). It is apart as the crate that decodes does not bound its memory to the caller's limit ([#990](https://github.com/RobertHabrich/dcmkit/issues/990)). |
| `transcode` | a small image instance and the transfer syntax to convert it to: 21 bytes that choose both transfer syntaxes, the limits, the attributes, the number of frames, the offset table, where the fragments are cut and whether there is an icon, then the pixel data ([`src/codecs/transcode.rs`](src/codecs/transcode.rs)). |
| `encapsulate` | arbitrary bytes as a JPEG file. |

The reader's targets apply [`check`](src/lib.rs): under every combination of `allow_raw` and
`strict`,

- reading never panics;
- an error's offset lies within the input (for a deflated data set: within what it may inflate
  to, which the targets cap at 16 MiB);
- a file that reads, and that the writer accepts, reads back.

`net` applies [`net::check`](src/net.rs). It splits what the peer sends into PDUs, reads the
negotiation of the associate PDUs and runs an acceptor's policy on a request, puts the messages
of the P-DATA-TF PDUs together and decodes their command sets, and drives the Upper Layer state
machine with the events all that stands for, as the driver of an association does. It checks that

- nothing panics;
- a decoded PDU is no longer than the limits allow, and a command set no longer than its limit;
- a PDU, a request, an acceptance and a command decoded and encoded again decode to the same,
  and the acceptor's answer fits the request;
- a PDU that arrives on an open connection always has an action in the state machine, the timer
  and the connection the effects leave fit the state, and a lost connection ends the association;
- every message is a command set, data of even length and an end, in an accepted presentation
  context.

The targets of the codecs apply the checks in [`src/codecs/`](src/codecs/mod.rs), each to what the
documentation promises. Nothing panics, not even where the library catches it, and every error is a typed one that says something. And:

- `codec` and `jpeg_xl`, of a frame that decodes: it is within the limit, and refused with a limit of one byte less;
  it is as long as its description says; its samples can be read; and a decoder told to fill what is
  missing gives the same frame, or says what is missing;
- `transcode`, of an image that is converted: the result reads; the Pixel Data made is within the
  limit, and refused with a limit of one byte less (checked up to 64 KiB of it only, as the image is
  converted a second time for this); every frame decodes, to the samples it had if the target is
  lossless, and the attributes say what the frames are; a loss is stated; and pixel data that is not to
  be converted stays byte for byte;
- `encapsulate`, of a file that is accepted: the codestream is that of the file, less the metadata
  where it is to be removed; the instance is written and read; and removing the metadata changes neither
  whether the frame decodes nor to what, and nothing the second time.

### A new codec

The targets find the codecs by asking the library, so one that every build has is fuzzed at once. The
rest is by hand:

- a codec behind a Cargo feature of `dcmkit` (ADR 0008, ADR 0009) is only there if the dependency in
  [`Cargo.toml`](Cargo.toml) enables the feature. Without it, the codec is not fuzzed, and nothing says
  so. It enables `jpeg-xl`;
- a decoder that can fill what is missing goes into `lenient` in `src/codecs/codec.rs`;
- a transfer syntax that always loses something, as the library's own list has it, goes into
  `lossy_source` in `src/codecs/transcode.rs`; one that can be lossless too, as JPEG 2000 can, does
  not. With an encoder, what Photometric Interpretation its result has is checked
  against the source for JPEG Baseline only, by `baseline_label` there. A lossless one whose result has
  another interpretation than its frames once they are decoded, as JPEG 2000 has for `RGB`, goes into
  `same_frames`;
- it needs seeds (below). Those of a codec behind a feature can be made, and be expected by the test
  that replays them, only where the feature is on;
- its documented memory may need another `-malloc_limit_mb` ("In CI").

## Running

libFuzzer is Linux and macOS territory. On Windows, run the targets in a Linux container
([`Dockerfile`](Dockerfile), with Docker Desktop or any other Docker). cargo-fuzz cannot
build the targets natively on Windows with the pinned nightly: `cargo fuzz run -s none` fails to
link (unresolved `__start___sancov_pcs`), and without the PC table LLVM fails with "Associative
COMDAT".

### In a container

From the repository root, in PowerShell or a POSIX shell (in Git Bash, set
`MSYS_NO_PATHCONV=1` first, or it rewrites the paths):

```sh
docker build -t dcmkit-fuzz fuzz
docker run --rm -it -v "${PWD}:/src" -v dcmkit-fuzz-target:/target -v dcmkit-fuzz-registry:/usr/local/cargo/registry dcmkit-fuzz bash
```

That opens a shell in `fuzz/` for the commands under [The targets' commands](#the-targets-commands).
The repository is mounted, so what the fuzzer finds lands on the host, in `fuzz/corpus/` and
`fuzz/artifacts/`. Build output and downloaded crates stay in the two named volumes: they make
the next run fast, keep out of the host's `target/` directories, and can be removed with
`docker volume rm`.
Every checkout is `/src` in the container and cargo judges by modification times what to rebuild,
so when switching checkouts, remove `dcmkit-fuzz-target` (or use another name), or the other
one's binary may run.

### Natively on Linux or macOS

The container works there too (on Linux, what it writes into the repository belongs to root).
Or install what it holds, with a C++ compiler at hand, and run the same commands in `fuzz/`:

```sh
rustup toolchain install nightly-2026-10-01 --profile minimal
cargo install cargo-fuzz --version 0.13.2 --locked
cd fuzz
```

The nightly and cargo-fuzz are the pins of `.github/workflows/hardening.yml`, repeated in
[`Dockerfile`](Dockerfile) and in the commands here: change all of them together.

### The targets' commands

With the flags and seeds of CI, but for 60 seconds. libFuzzer adds what it finds to the first
directory, which has to exist; the others are only read.

```sh
mkdir -p corpus/read_file corpus/structured corpus/net corpus/codec corpus/jpeg_xl corpus/transcode corpus/encapsulate
cargo +nightly-2026-10-01 fuzz run read_file corpus/read_file seeds regressions -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048
cargo +nightly-2026-10-01 fuzz run structured corpus/structured -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048
cargo +nightly-2026-10-01 fuzz run net corpus/net seeds-net regressions -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048 -malloc_limit_mb=64
cargo +nightly-2026-10-01 fuzz run codec corpus/codec seeds-codec regressions -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048 -malloc_limit_mb=34
cargo +nightly-2026-10-01 fuzz run jpeg_xl corpus/jpeg_xl seeds-codec regressions -- -max_total_time=60 -max_len=65536 -timeout=60 -rss_limit_mb=4096 -malloc_limit_mb=1024
cargo +nightly-2026-10-01 fuzz run transcode corpus/transcode seeds-transcode regressions -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048 -malloc_limit_mb=12
cargo +nightly-2026-10-01 fuzz run encapsulate corpus/encapsulate seeds-jpeg seeds-encapsulate regressions -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048 -malloc_limit_mb=4
```

CI also seeds `read_file` with the conformance corpus. To do the same, fetch it on the host
(`cargo xtask corpus fetch`) and add `../target/corpus` after `regressions`. The fetch writes to
`target/corpus/` unless `CORPUS_DIR` is set; then add that directory instead, relative to `fuzz/`.
It has to be inside the repository for the container to see it.

### Replaying a finding

The fuzzer writes the input that failed to `artifacts/<target>/` and prints its path. A CI
run's finding is in its `fuzz-artifacts-<target>` download: unpack that into `fuzz/artifacts/`.
Give the file instead of the directories to run just that input, with the target's limits (the
`-malloc_limit_mb` of its command above too, where it has one):

```sh
cargo +nightly-2026-10-01 fuzz run read_file artifacts/read_file/crash-<hash> -- -timeout=10 -rss_limit_mb=2048
```

### In CI

CI runs the targets in parallel (`.github/workflows/hardening.yml`), with `read_file` also
seeded from the conformance corpus: for 5 minutes each nightly and on demand, and for 60
seconds on a pull request that changes this workspace or the workflow. `net` runs with
`-malloc_limit_mb=64` as well: no length a peer claims may make the library allocate much, and
its documented worst case is about 24 times an input of at most 64 KiB.

The targets of the codecs have a `-malloc_limit_mb` too, for the largest single allocation. They set
the limits that an application would, so it follows from these and from the memory that the codecs
document beside the frame:

| Target | Limits it sets | Largest allocation | `-malloc_limit_mb` |
|---|---|---|---|
| `codec` | a frame of 4 MiB | of the decoder of JPEG 2000, 33 MiB: 8 times the frame, and 1 MiB. The others take at most the frame at once, and 3 MiB for some lines | 34 |
| `jpeg_xl` | a frame of 64 KiB | not bounded by the limit: what ordinary images take is far below the number, and a finding is not always one of the library, so see [#990](https://github.com/RobertHabrich/dcmkit/issues/990) first | 1024 |
| `transcode` | a frame of 1 MiB, 4 MiB of Pixel Data | of the decoder of JPEG 2000, 9 MiB; of an encoder, 10 MiB for some lines, 8 bytes for each of up to a million samples, 4 bytes for each sample of a component with JPEG 2000 (a frame of single bits is of 256 KiB at most there, so 8 MiB), or a codestream of JPEG-LS as it grows, which has at most 4 times the bits of the frame, twice; and the result as it grows, twice the Pixel Data | 12 |
| `encapsulate` | a frame of 1 MiB | 3 MiB for some lines | 4 |

An allocation of exactly the limit counts as over it. A codec that is added and documents more needs
another number, here and in the workflow. `jpeg_xl` also has 60 seconds for an input and 4 GiB in all, where
the others have 10 seconds and 2 GiB.

## Seeds and regressions

- `seeds/` — small synthetic files, one per structure the reader handles, written by this
  library (`cargo xtask fuzz-seeds` regenerates them; the output is deterministic). Being our own
  output, they vendor nothing (docs/decisions/0001-conformance-corpus.md).
- `seeds-net/` — the seeds of `net`, written by the same command: short exchanges with a peer
  (an association requested, accepted with a C-ECHO and released, from either side; rejected by
  the peer or by the service-provider; aborted; a release collision; a C-STORE in fragments),
  with the PDUs this library sends. Not under `seeds/`, whose files the reader's tests and the
  corpus harness read as DICOM files, and which libFuzzer would read recursively for
  `read_file`. They hold the library's implementation version name, so they change at a version
  bump; the generator does not delete a seed that is renamed or dropped.
- `seeds-jpeg/` — JPEG codestreams, without a DICOM file around them, written by the same command
  with the encoders of the decoder's tests: one per structure the decoder handles, of the lossless
  process and, those named `dct-…`, of Baseline and Extended. `encapsulate` reads them as they are.
- `seeds-codec/`, `seeds-transcode/`, `seeds-encapsulate/` — the seeds of the targets of the codecs,
  written by the same command from `crates/dcmkit/tests/integration/codecs/fuzz_seeds.rs`: the
  codestreams of `seeds-jpeg/` with the attributes that go with them, and others of JPEG-LS, RLE
  Lossless, Deflated Image Frame Compression and Encapsulated Uncompressed, files of JPEG XL from
  `crates/dcmkit/tests/integration/codecs/jpeg_xl_files/`, and those of JPEG 2000, which `openjp2` encodes, one of them with
  the segments that it does not write itself: POC in the main header and in a tile, and COC; images to
  convert, from and to every transfer syntax with a codec; and JPEG files with the segments of JFIF, Exif, Adobe and ICC profiles, and comments. A codec that is
  added needs a seed that decodes and, with an encoder, one that is converted to it: the test that
  replays them fails without. The generator does not delete a seed that is renamed or dropped, but the
  test finds it.
- `regressions/` — one file per fixed finding: the bytes that reached the reader, named
  `<target>-<short description>.dcm`, and for `net` the input, named
  `net-<short description>.bin`. For a `structured` finding, that is the rendered file, not
  libFuzzer's artifact. The names for the targets of the codecs, and what to look at in their inputs,
  are in [`regressions/README.md`](regressions/README.md).

The reader's are replayed by `crates/dcmkit/tests/integration/parser/fuzz_inputs.rs` under the same
checks on the stable toolchain, so a finding stays fixed in every `cargo test`; those of `net` by
`crates/dcmkit/tests/integration/net/fuzz_inputs.rs`, which includes `src/net.rs` itself; and those of
the codecs by `crates/dcmkit/tests/integration/codecs/fuzz_inputs.rs`, which includes `src/codecs/`. To land a
finding: fix it, add its reproducer to `regressions/`, and keep `check` and the parser's test in
step.

[cargo-fuzz]: https://github.com/rust-fuzz/cargo-fuzz
[`arbitrary`]: https://docs.rs/arbitrary

## Licensing

`libfuzzer-sys` bundles LLVM's libFuzzer under the NCSA license, in addition to MIT/Apache-2.0.
It is test tooling in this separate workspace, never a dependency of the library.
