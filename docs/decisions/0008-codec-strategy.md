# ADR 0008 — Pixel codecs: our own RLE, JPEG and JPEG-LS; pure-Rust crates for JPEG 2000 and JPEG XL; no C

- **Status:** accepted
- **Date:** 2026-12-19
- **Changed by:** [ADR 0009](0009-one-library-crate.md) (point 5: a module of `dcmkit`, not a crate),
  [ADR 0013](0013-jpeg-2000-of-our-own.md) (point 2: JPEG 2000 and HTJ2K are our own; point 5: without
  the feature `jpeg2000`)
- **Issue:** #50 · **Requirement:** REQ-CODEC-0004 to REQ-CODEC-0010

## Context

0.6 decodes the compressed transfer syntaxes of PS3.5 §8.2 and encodes some of them: RLE, JPEG
(Baseline, Extended 12-bit, Lossless), JPEG-LS, JPEG 2000 with HTJ2K, JPEG XL, and Deflated Image
Frame Compression; the encoders are the lossless ones and JPEG Baseline. 0.7 compiles the same
library for the browser (wasm32-unknown-unknown), so a codec that does not build there is missing
from the browser tools. Codestreams are untrusted input like everything else the parser reads.

A survey of what exists (2026-12-19, crates.io, the projects' repositories and changelogs):

| Codec | Mature, permissive C/C++ | Pure Rust |
|---|---|---|
| JPEG | libjpeg-turbo 3.x: 12-bit, lossless 2–16 bit. The safe Rust API (`turbojpeg`) is 8-bit only; the rest needs raw FFI. Its static build carries the IJG notice terms, which `cargo deny` does not see. | `zune-jpeg` (the `image` crate's decoder): 8-bit only, lossless 8-bit only, no encoder, bit-exactness "never an aim". `jpeg-decoder`: maintenance mode, no 12-bit DCT, no encoder. `jpeg-encoder`: Baseline only, licensed `(MIT OR Apache-2.0) AND IJG`, so refused by `deny.toml`. One 2026 crate covers 12-bit and lossless encoding but builds only for x86-64 and aarch64. |
| JPEG-LS | CharLS (BSD-3), the reference implementation, C++17 and CMake. | Five crates, all first published in 2026, one maintainer each, few users; some lack the HP colour transforms. |
| JPEG 2000, HTJ2K | OpenJPEG (BSD-2): full Part 1, HTJ2K decoding since 2.5. | `openjp2` (BSD-2): OpenJPEG ported to Rust, core `#![forbid(unsafe_code)]`, decodes and encodes, passes OpenJPEG's test suite, builds for WASM; its HTJ2K decoder is a port whose depth is unverified. `hayro-jpeg2000`: decoding only, 8-bit output documented, no HTJ2K. Several 2026 crates cover Part 1 and HTJ2K. |
| JPEG XL | libjxl (BSD-3); its Rust binding is GPL-3.0. | `jxl` (jxl-rs, BSD-3), the decoder Chrome and Firefox use; `jxl-oxide` (MIT/Apache), with fuzz and WASM crates. |

None of the C/C++ libraries has a documented wasm32-unknown-unknown build. Wrapping them would
mean C and C++ toolchains (CMake, NASM) on all five CI platforms, `unsafe` FFI that Miri cannot
check, and a second set of codecs for the browser.

DCMTK decodes JPEG with IJG 6b and its default integer IDCT, and converts YCbCr to RGB unless told
not to. ITU-T T.81 does not fix the IDCT, only its accuracy, so two conforming lossy decoders may
differ in the last bit; OpenJPEG's own conformance tests allow PEAK and MSE tolerances for lossy
JPEG 2000 (ITU-T T.803). Lossless decoding has one right answer.

## Decision

1. **We implement RLE, JPEG and JPEG-LS ourselves**, RLE from PS3.5 Annex G, JPEG from ITU-T T.81
   (processes 1, 2 and 4, and 14 with every predictor; encoding process 1 at 8 bits and process 14
   with selection value 1), JPEG-LS from ITU-T T.87 (decoding lossless and near-lossless in every
   interleave mode; encoding lossless). Clean-room as for the rest of the library: no code taken
   from libjpeg, libjpeg-turbo, CharLS or any other implementation; they are reference peers.
   These codecs are safe Rust.
2. *(Changed by [ADR 0013](0013-jpeg-2000-of-our-own.md): JPEG 2000 and HTJ2K are our own.)*
   **JPEG 2000 and HTJ2K come from `openjp2`.** If its HTJ2K decoder does not decode the corpus,
   the HTJ2K issue adds a second pure-Rust crate for HTJ2K alone and says why. **JPEG XL comes
   from `jxl`** (jxl-rs), or from `jxl-oxide` if `jxl` does not build for wasm32-unknown-unknown
   or cannot return 16-bit samples. Deflated Image Frame Compression uses `flate2`, as the parser
   already does.
3. **No C or C++ in the library crates**, and no crate under IJG terms: `deny.toml` stays as it
   is. Every codec builds for wasm32-unknown-unknown, which CI checks.
4. **A public codec interface.** Decoders and encoders implement public traits and are found
   through a registry keyed by transfer syntax UID. An application may register its own codec
   for a transfer syntax, a wrapper of a C library included, which then replaces the built-in one.
5. *(Changed by [ADR 0009](0009-one-library-crate.md), point 4: the module `dcmkit::codecs`, with
   the features `jpeg2000` and `jpeg-xl` only, off by default; and by
   [ADR 0013](0013-jpeg-2000-of-our-own.md), point 3: without the feature `jpeg2000`.)*
   **One crate, `dcmkit-codecs`, one Cargo feature per codec** (`rle`, `jpeg`, `jpeg-ls`,
   `jpeg2000` with HTJ2K, `jpeg-xl`, `deflate-frames`), all on by default. The crate also holds
   the pixel description, native frame access, rendering, and compressed transcoding. It comes
   after `dcmkit-parser` in the layering, beside `dcmkit-net`, as transcoding writes through the
   parser; the `dcmkit` facade re-exports it.
6. **What "correct" means for a decoder:** output equal to DCMTK's or GDCM's, bit for bit, for
   every lossless transfer syntax (RLE, JPEG process 14, JPEG-LS lossless, reversible JPEG 2000
   and HTJ2K, Deflated Image Frame); for a lossy one, within a tolerance stated per transfer
   syntax in the corpus expectations (JPEG-LS near-lossless within its NEAR parameter). A
   decoder returns the colour components as encoded unless the caller asks for a conversion.
   *(Changed 2027-01-01, #698: JPEG XL is the exception. `jxl` converts YCbCr and XYB to RGB and cannot
   switch that off, so its color frames come back as RGB, and the decoded description says so.)*
   Where our JPEG decoder happens to match DCMTK's lossy output exactly, the corpus records it;
   the criterion does not require it.
7. **Untrusted codestreams:** typed errors, no panic, allocations bounded by a caller-set limit,
   and a fuzz target per decoder, ours and the dependencies' alike.
   *(Changed 2027-01-01, #698: JPEG XL is the exception. `jxl` 0.8 does not limit its memory to what a
   caller sets, so until it does, decoding JPEG XL is exempt from that limit, and a frame of more
   than 29 million pixels is refused.)*

## Consequences

- Three codecs are ours to write and maintain: JPEG and JPEG-LS are the largest single pieces of
  0.6. In return we control the IDCT, the colour handling and the error paths, fuzz them like the
  parser, and they run in the browser.
- JPEG 2000 and JPEG XL depend on crates we do not control. `openjp2` follows a long-lived C
  code base; `jxl` is maintained by the libjxl team. A crate that falls behind can be replaced
  behind the codec traits without an API change.
- An application that needs a C library's speed or coverage registers it as a codec; the library
  does not carry it.
- `cargo deny` keeps refusing IJG-licensed crates, so `jpeg-encoder` and `mozjpeg` stay out.
- Lossy decoding is tested against tolerances, so a lossy result can differ from DCMTK's in the
  last bit and still pass.

## Alternatives rejected

- **Wrap the C libraries** (libjpeg-turbo, CharLS, OpenJPEG): the most mature, but no WASM build,
  C and C++ toolchains on every CI platform, `unsafe` FFI outside Miri, the IJG notice, and
  12-bit or lossless JPEG only through raw FFI.
- **Pure-Rust crates for everything:** the least work, but JPEG 12-bit, lossless JPEG encoding
  and JPEG-LS would rest on crates less than a year old with one maintainer each, and the only
  crate that has 12-bit JPEG does not build for WASM.
- **Pure Rust by default, C optional behind features:** two backends per codec to test and keep
  in step, for a gain the public codec interface already offers to an application that wants it.
