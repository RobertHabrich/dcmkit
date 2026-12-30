# ADR 0013 — JPEG 2000 and HTJ2K are our own as well

- **Status:** accepted
- **Date:** 2026-12-30
- **Issue:** #951 · **Requirement:** REQ-CODEC-0008
- **Changes:** [ADR 0008](0008-codec-strategy.md), point 2

## Context

ADR 0008 took JPEG 2000 and HTJ2K from `openjp2`, a port of OpenJPEG to Rust. #695 built the
decoder on its version 0.7.2, and measured it:

- **Common images are right.** 62 of the 64 JPEG 2000 files of the corpus decode, 58 of them equal
  to GDCM's output, and for the other 4 the reason of the difference is known.
- **It is as fast as OpenJPEG on one core, but only on one.** Over the corpus it decodes 30 MB/s; GDCM,
  which uses OpenJPEG, 12 to 38 MB/s per second of processor time on six large images. A lock lets one
  image decode at a time in a process, so 8 decodes on 8 threads take 7 to 8 times as long as one.
- **Unusual codestreams give a wrong image without an error,** in six ways:
  1. tile-parts beyond the number that is stated are dropped;
  2. data that ends at a packet header is taken as complete;
  3. a tile's progression order changes do not override those of the main header (T.800 §A.6.6);
  4. a region of interest (T.800 §H.1) is recognized with a threshold that is one bit too low;
  5. a region of interest is wrong together with the bypass of the arithmetic coder;
  6. a region of interest with a shift of 31 or more loses the background.
- **Its own limit does not bound memory and time.** 112 bytes took over 3 GiB, 2.4 KB took 20 s.

`dcmkit` guards against these. It reads every header itself, rewrites codestreams, predicts memory and
time, and refuses regions of interest and packed packet headers. About 800 lines are there only to
predict what the crate does or to work around it.

`hayro-jpeg2000` 0.6.0, the alternative, decodes 38 MB/s over the corpus. But one damaged file made
it ask for 15 TB, which ends the process; its samples are `f32`; and it has neither HTJ2K nor an
encoder.

## Decision

1. **We implement JPEG 2000 Part 1 ourselves,** decoding and lossless encoding, in safe Rust, from
   ITU-T T.800, clean-room as for JPEG and JPEG-LS (ADR 0008, point 1).
2. **HTJ2K decoding is ours too,** from ITU-T T.814: a second block decoder behind the same packets and
   wavelets.
3. **The feature `jpeg2000` goes,** as features are for codecs with a third-party dependency
   ([ADR 0009](0009-one-library-crate.md), point 4). It goes before 0.6 is released, so no release has
   it.
4. **`openjp2` may stay as a dev-dependency,** as a peer in tests. It has the same origin as GDCM's
   decoder, so where both agree is one opinion, not two; `hayro-jpeg2000` is one of its own.
5. **Until the replacement is merged,** `openjp2` stays as #695 left it.

JPEG XL still comes from a crate, as ADR 0008 says.

## Consequences

- The largest codec of the library is ours to write and maintain, and 0.6 takes longer.
- Limits hold where memory and time are spent, instead of being predicted. Frames decode at the same time.
  A panic is ours to prevent, which matters most where it cannot be caught, as in the browser.
- Our decoder can be slower than `openjp2` on one core. That is measured before `openjp2` goes.
- The error for a codec whose feature is off (REQ-CODEC-0004) then has JPEG XL as its only case. It keeps
  a test in between.
- The text of T.800 that we work from is that of 11/2015, which ITU offers free of charge. The edition in
  force, of 07/2024, is sold, and the two have not been compared. Neither can be in this repository, as ITU
  does not allow redistribution.

## Alternatives rejected

- **Keep `openjp2`:** the least work, and right for common images. But each fault above needs its own guard,
  the lock stays, and regions of interest stay refused.
- **`hayro-jpeg2000`:** decoding only, and it does not bound memory.
- **Decode ourselves, encode and HTJ2K through crates:** the packets, the wavelets and the arithmetic coder
  are shared by all three, so the crate would add little and bring its feature back. The encoder of `openjp2`
  also writes negative samples wrong.
