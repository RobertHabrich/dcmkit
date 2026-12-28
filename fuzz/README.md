# Fuzzing the reader and the network protocol

Coverage-guided fuzzing with [cargo-fuzz] and libFuzzer of `dcmkit::parser::read_file_with`, for
REQ-PARSE-0006: whatever the input, reading returns a data set or a typed error with its byte
offset, and never panics, hangs or allocates without bound; and of what `dcmkit::net` does with
the bytes a peer sends, for REQ-NET-0001 to REQ-NET-0005.

This is a workspace of its own: the targets need a nightly toolchain and libFuzzer, which the
stable workspace must not depend on.

## Targets

| Target | Input |
|---|---|
| `read_file` | arbitrary bytes |
| `structured` | a plausible file built by [`arbitrary`] — Part-10 header, bare File Meta group or none; any of five encodings; elements, sequences, items and encapsulated Pixel Data with right or deliberately wrong lengths — then a few bytes damaged and possibly cut short. It reaches the structural error paths random bytes rarely get to. |
| `net` | arbitrary bytes as an exchange with a peer: three bytes that choose the state the association starts in and the limits, then local events (timers, the connection, the application's requests), then the bytes the peer sends ([`src/net.rs`](src/net.rs) has the layout). |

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
mkdir -p corpus/read_file corpus/structured corpus/net
cargo +nightly-2026-10-01 fuzz run read_file corpus/read_file seeds regressions -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048
cargo +nightly-2026-10-01 fuzz run structured corpus/structured -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048
cargo +nightly-2026-10-01 fuzz run net corpus/net seeds-net regressions -- -max_total_time=60 -max_len=65536 -timeout=10 -rss_limit_mb=2048 -malloc_limit_mb=64
```

CI also seeds `read_file` with the conformance corpus. To do the same, fetch it on the host
(`cargo xtask corpus fetch`) and add `../target/corpus` after `regressions`. The fetch writes to
`target/corpus/` unless `CORPUS_DIR` is set; then add that directory instead, relative to `fuzz/`.
It has to be inside the repository for the container to see it.

### Replaying a finding

The fuzzer writes the input that failed to `artifacts/<target>/` and prints its path. A CI
run's finding is in its `fuzz-artifacts-<target>` download: unpack that into `fuzz/artifacts/`.
Give the file instead of the directories to run just that input, with the target's limits (for
`net`, `-malloc_limit_mb=64` too):

```sh
cargo +nightly-2026-10-01 fuzz run read_file artifacts/read_file/crash-<hash> -- -timeout=10 -rss_limit_mb=2048
```

### In CI

CI runs the targets in parallel (`.github/workflows/hardening.yml`), with `read_file` also
seeded from the conformance corpus: for 5 minutes each nightly and on demand, and for 60
seconds on a pull request that changes this workspace or the workflow. `net` runs with
`-malloc_limit_mb=64` as well: no length a peer claims may make the library allocate much, and
its documented worst case is about 24 times an input of at most 64 KiB.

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
  process and, those named `dct-…`, of Baseline and Extended. No target reads them yet.
- `regressions/` — one file per fixed finding: the bytes that reached the reader, named
  `<target>-<short description>.dcm`, and for `net` the input, named
  `net-<short description>.bin`. For a `structured` finding, that is the rendered file, not
  libFuzzer's artifact.

The reader's are replayed by `crates/dcmkit/tests/integration/parser/fuzz_inputs.rs` under the same
checks on the stable toolchain, so a finding stays fixed in every `cargo test`; those of `net` by
`crates/dcmkit/tests/integration/net/fuzz_inputs.rs`, which includes `src/net.rs` itself. To land a
finding: fix it, add its reproducer to `regressions/`, and keep `check` and the parser's test in
step.

[cargo-fuzz]: https://github.com/rust-fuzz/cargo-fuzz
[`arbitrary`]: https://docs.rs/arbitrary

## Licensing

`libfuzzer-sys` bundles LLVM's libFuzzer under the NCSA license, in addition to MIT/Apache-2.0.
It is test tooling in this separate workspace, never a dependency of the library.
