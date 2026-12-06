//! Deflated Explicit VR Little Endian (PS3.5 Annex A.5): the data set after the File Meta
//! Information is one raw `deflate` stream (RFC 1951, no zlib or gzip framing).

use std::io::Write as _;

use flate2::write::DeflateEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};

use crate::error::DecodeError;

/// Output buffer to start with, bounded so a large input does not reserve four times its size
/// up front; the buffer doubles as needed.
const INITIAL_CAPACITY_CAP: usize = 16 * 1024 * 1024;

/// Inflates a raw `deflate` stream (RFC 1951) — the data set of a
/// [`TransferSyntax::DeflatedExplicitVrLittleEndian`] file — into the Explicit VR Little Endian
/// bytes it encodes (PS3.5 Annex A.5).
///
/// The stream must be complete: input that ends before the final block is reported as
/// [`DecodeError::TruncatedDeflateStream`], and input that is not a `deflate` stream (including
/// one wrapped in a zlib or gzip header, which the standard does not allow) as
/// [`DecodeError::CorruptDeflateStream`]. Bytes after the end of the stream are ignored. Empty
/// input is an empty data set.
///
/// The output is at most `max_len` bytes. A stream that inflates to more — a few kilobytes of
/// `deflate` can encode gigabytes, a "deflate bomb" — is [`DecodeError::InflatedSizeExceeded`]
/// as soon as its output passes `max_len`: the buffer never grows beyond `max_len + 1` bytes, so
/// hostile input cannot claim more memory than the caller allows.
///
/// [`inflate_measured`] also tells where in `deflated` the stream ends.
///
/// [`TransferSyntax::DeflatedExplicitVrLittleEndian`]: crate::TransferSyntax::DeflatedExplicitVrLittleEndian
pub fn inflate(deflated: &[u8], max_len: usize) -> Result<Vec<u8>, DecodeError> {
    inflate_measured(deflated, max_len).map(|inflated| inflated.bytes)
}

/// What [`inflate_measured`] inflated: the bytes, and how much of its input the `deflate` stream
/// took.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Inflated {
    /// The inflated bytes: what [`inflate`] returns.
    pub bytes: Vec<u8>,
    /// How many bytes of the input the `deflate` stream occupies, from its start up to and
    /// including the last byte of its final block (RFC 1951 §3.2.3): where in the input the
    /// stream ends, and whatever follows it — the NULL byte that pads a stream of odd length
    /// (PS3.5 Annex A.5), or anything else — starts. 0 for empty input.
    pub stream_len: usize,
}

/// Inflates a raw `deflate` stream as [`inflate`] does, and also measures it: the result's
/// [`stream_len`](Inflated::stream_len) is where in `deflated` the stream ends, found from the
/// stream itself (its final block), so a reader can tell the trailing NULL byte that PS3.5
/// Annex A.5 requires after a stream of odd length from a stream without it, or from other bytes
/// after it.
///
/// # Errors
/// Those of [`inflate`], in the same cases.
///
/// # Examples
/// ```
/// use dcmkit_encoding::{deflate, inflate_measured};
///
/// let stream = deflate(b"DICOM data set");
/// let mut padded = stream.clone();
/// if padded.len() % 2 == 1 {
///     padded.push(0); // the NULL pad of PS3.5 Annex A.5
/// }
/// let inflated = inflate_measured(&padded, 1024)?;
/// assert_eq!(inflated.bytes, b"DICOM data set");
/// assert_eq!(inflated.stream_len, stream.len(), "the pad is not part of the stream");
/// assert!(padded[inflated.stream_len..].iter().all(|&b| b == 0));
/// # Ok::<(), dcmkit_encoding::DecodeError>(())
/// ```
pub fn inflate_measured(deflated: &[u8], max_len: usize) -> Result<Inflated, DecodeError> {
    if deflated.is_empty() {
        return Ok(Inflated {
            bytes: Vec::new(),
            stream_len: 0,
        });
    }
    // One byte past the limit tells a stream of exactly `max_len` bytes from a longer one.
    let ceiling = max_len.saturating_add(1);
    let exceeded = || DecodeError::InflatedSizeExceeded { limit: max_len };
    // `false`: raw deflate, no zlib header.
    let mut decoder = Decompress::new(false);
    let mut out = Vec::with_capacity(
        deflated
            .len()
            .saturating_mul(4)
            .clamp(4096, INITIAL_CAPACITY_CAP)
            .min(ceiling),
    );
    loop {
        let consumed = total_in(&decoder);
        let produced = out.len();
        if produced == out.capacity() {
            // Doubling, up to the ceiling.
            let grown = out.capacity().saturating_mul(2).min(ceiling);
            out.reserve_exact(grown - produced);
        }
        // `None`, not `Finish`: `Finish` on the first call demands an output buffer that fits
        // the whole stream and poisons the decoder otherwise. The end of the stream is signalled
        // by `StreamEnd` regardless of the flush mode.
        let status = decoder
            .decompress_vec(&deflated[consumed..], &mut out, FlushDecompress::None)
            .map_err(|_| DecodeError::CorruptDeflateStream)?;
        if out.len() > max_len {
            return Err(exceeded());
        }
        match status {
            // The decoder stops consuming at the end of the final block, so what it has taken is
            // the stream, and only the stream.
            Status::StreamEnd => {
                return Ok(Inflated {
                    bytes: out,
                    stream_len: total_in(&decoder),
                });
            }
            Status::Ok | Status::BufError => {
                let all_input_used = total_in(&decoder) == deflated.len();
                let output_full = out.len() == out.capacity();
                if all_input_used && !output_full {
                    // Nothing left to read, room to write, and no final block seen.
                    return Err(DecodeError::TruncatedDeflateStream);
                }
                if total_in(&decoder) == consumed && out.len() == produced && !output_full {
                    // No progress although input and output space remain: never expected from
                    // a working decoder; refuse rather than spin.
                    return Err(DecodeError::CorruptDeflateStream);
                }
            }
        }
    }
}

/// How hard [`deflate_with`] compresses: a level from 0, no compression (stored blocks), to 9,
/// the smallest stream at the most work.
///
/// PS3.5 Annex A.5 names the algorithm, RFC 1951, and leaves its parameters to the producer: any
/// level gives a stream every reader inflates to the same bytes. The level trades the size of the
/// stream for the time it takes to write; the default, 6, is the usual balance and what
/// [`deflate`] uses.
///
/// # Examples
/// ```
/// use dcmkit_encoding::{DeflateLevel, deflate_with, inflate};
///
/// assert_eq!(DeflateLevel::default().get(), 6);
/// assert_eq!(DeflateLevel::new(10), None, "0 to 9");
/// let level = DeflateLevel::new(9).expect("in range");
/// assert_eq!(level, DeflateLevel::BEST);
///
/// let bytes = vec![0x5A; 4096];
/// let smallest = deflate_with(&bytes, DeflateLevel::BEST);
/// let stored = deflate_with(&bytes, DeflateLevel::NONE);
/// assert!(smallest.len() < stored.len());
/// assert_eq!(inflate(&smallest, bytes.len())?, inflate(&stored, bytes.len())?);
/// # Ok::<(), dcmkit_encoding::DecodeError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeflateLevel(u8);

impl DeflateLevel {
    /// Level 0: stored blocks, no compression. The stream is a little longer than its input.
    pub const NONE: Self = Self(0);
    /// Level 1: the fastest compression.
    pub const FASTEST: Self = Self(1);
    /// Level 9: the smallest stream, at the most work.
    pub const BEST: Self = Self(9);
    /// Level 6: the default, the usual balance of size and speed.
    pub const DEFAULT: Self = Self(6);

    /// The level `level`, or `None` if it is above 9.
    #[must_use]
    pub const fn new(level: u8) -> Option<Self> {
        if level <= 9 { Some(Self(level)) } else { None }
    }

    /// The level, 0 to 9.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for DeflateLevel {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Deflates `bytes` — an Explicit VR Little Endian data set — into the raw `deflate` stream
/// (RFC 1951, no zlib or gzip framing) that a [`TransferSyntax::DeflatedExplicitVrLittleEndian`]
/// file carries after its File Meta Information (PS3.5 Annex A.5), at the default
/// [`DeflateLevel`]. The inverse of [`inflate`]; [`deflate_with`] chooses the level.
///
/// [`TransferSyntax::DeflatedExplicitVrLittleEndian`]: crate::TransferSyntax::DeflatedExplicitVrLittleEndian
#[must_use]
pub fn deflate(bytes: &[u8]) -> Vec<u8> {
    deflate_with(bytes, DeflateLevel::default())
}

/// Deflates `bytes` as [`deflate`] does, at compression level `level`. Every level gives a stream
/// that [`inflate`] turns back into `bytes`; only its length and the time taken differ.
///
/// # Panics
/// Never: the stream is written into memory, which cannot fail.
#[must_use]
pub fn deflate_with(bytes: &[u8], level: DeflateLevel) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(u32::from(level.get())));
    encoder
        .write_all(bytes)
        .expect("writing into a Vec<u8> cannot fail");
    encoder
        .finish()
        .expect("writing into a Vec<u8> cannot fail")
}

/// Bytes of input the decoder has consumed so far.
fn total_in(decoder: &Decompress) -> usize {
    usize::try_from(decoder.total_in()).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::{DeflateLevel, Inflated, deflate, deflate_with, inflate_measured};

    /// Inflates without a size limit, for the tests about something else.
    fn inflate(deflated: &[u8]) -> Result<Vec<u8>, DecodeError> {
        super::inflate(deflated, usize::MAX)
    }
    use crate::error::DecodeError;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use proptest::prelude::*;
    use std::io::Write as _;

    proptest! {
        #[test]
        fn deflate_is_undone_by_inflate(bytes in proptest::collection::vec(any::<u8>(), 0..4096)) {
            // Covers: REQ-ENC-0015
            prop_assert_eq!(inflate(&deflate(&bytes)).unwrap(), bytes);
        }

        #[test]
        fn the_measured_stream_is_what_deflate_wrote_whatever_follows(
            bytes in proptest::collection::vec(any::<u8>(), 0..4096),
            level in 0_u8..=9,
            trailing in proptest::collection::vec(any::<u8>(), 0..16),
        ) {
            // Covers: REQ-ENC-0010
            let level = DeflateLevel::new(level).expect("in range");
            let stream = deflate_with(&bytes, level);
            let mut input = stream.clone();
            input.extend_from_slice(&trailing);
            let inflated = inflate_measured(&input, usize::MAX).unwrap();
            prop_assert_eq!(inflated.stream_len, stream.len());
            prop_assert_eq!(&inflated.bytes, &bytes);
        }

        #[test]
        fn every_level_is_undone_by_inflate(
            bytes in proptest::collection::vec(any::<u8>(), 0..4096),
            level in 0_u8..=9,
        ) {
            // Covers: REQ-ENC-0015
            let level = DeflateLevel::new(level).expect("in range");
            prop_assert_eq!(inflate(&deflate_with(&bytes, level)).unwrap(), bytes);
        }
    }

    #[test]
    fn levels_are_0_to_9_and_the_default_is_6() {
        // Covers: REQ-ENC-0015
        for level in 0..=9 {
            assert_eq!(DeflateLevel::new(level).map(DeflateLevel::get), Some(level));
        }
        assert_eq!(DeflateLevel::new(10), None);
        assert_eq!(DeflateLevel::new(u8::MAX), None);
        assert_eq!(DeflateLevel::default().get(), 6);
        assert_eq!(
            (
                DeflateLevel::NONE.get(),
                DeflateLevel::FASTEST.get(),
                DeflateLevel::BEST.get()
            ),
            (0, 1, 9)
        );
    }

    /// Bytes that compress well: a few kilobytes under Miri, where compressing is slow, tens of
    /// kilobytes otherwise.
    fn compressible() -> Vec<u8> {
        let values = if cfg!(miri) { 500 } else { 20_000_u32 };
        (0..values).flat_map(|i| (i % 253).to_le_bytes()).collect()
    }

    #[test]
    fn the_default_level_writes_what_deflate_always_wrote() {
        // Covers: REQ-ENC-0015
        // `deflate` compressed at flate2's `Compression::default()` before levels were
        // selectable; its output must not change.
        let bytes = compressible();
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&bytes).unwrap();
        let before = encoder.finish().unwrap();
        assert_eq!(deflate(&bytes), before);
        assert_eq!(deflate_with(&bytes, DeflateLevel::default()), before);
    }

    #[test]
    fn higher_levels_give_shorter_streams() {
        // Covers: REQ-ENC-0015
        let bytes = compressible();
        let stored = deflate_with(&bytes, DeflateLevel::NONE);
        let best = deflate_with(&bytes, DeflateLevel::BEST);
        assert!(
            stored.len() > bytes.len(),
            "stored blocks add their headers"
        );
        assert!(best.len() < bytes.len() / 2);
        assert_eq!(inflate(&stored).unwrap(), bytes);
        assert_eq!(inflate(&best).unwrap(), bytes);
    }

    #[test]
    fn deflate_writes_a_raw_stream_without_zlib_framing() {
        // Covers: REQ-ENC-0015
        // A zlib stream opens with CMF 0x78 (deflate, 32 KiB window); a raw stream opens with a
        // block header instead, and a zlib-only reader would reject it.
        let stream = deflate(b"DICOM");
        assert_ne!(stream[0], 0x78);
        assert_eq!(inflate(&stream).unwrap(), b"DICOM");
    }

    #[test]
    fn inflates_a_raw_deflate_stream() {
        // Covers: REQ-ENC-0010
        let original: Vec<u8> = (0..10_000_u32)
            .flat_map(|i| (i % 251).to_le_bytes())
            .collect();
        let deflated = deflate(&original);
        assert!(deflated.len() < original.len());
        assert_eq!(inflate(&deflated).unwrap(), original);

        // A stream that expands well past the initial buffer exercises the growth loop. Under
        // Miri a smaller one still grows the 4 KiB initial buffer several times, at a fraction of
        // the interpretation time.
        let big_len = if cfg!(miri) {
            256 * 1024
        } else {
            40 * 1024 * 1024
        };
        let big = vec![0x5A_u8; big_len];
        let deflated = deflate(&big);
        assert!(deflated.len() < big_len / 32);
        assert_eq!(inflate(&deflated).unwrap(), big);
    }

    #[test]
    fn empty_input_and_empty_stream_are_empty_output() {
        // Covers: REQ-ENC-0010
        assert_eq!(inflate(&[]).unwrap(), Vec::<u8>::new());
        assert_eq!(inflate(&deflate(&[])).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn trailing_bytes_after_the_stream_are_ignored() {
        // Covers: REQ-ENC-0010
        let stream = deflate(b"DICOM");
        let mut deflated = stream.clone();
        deflated.extend_from_slice(&[0x00, 0x00]);
        assert_eq!(inflate(&deflated).unwrap(), b"DICOM");
        assert_eq!(
            inflate_measured(&deflated, usize::MAX).unwrap().stream_len,
            stream.len(),
            "ignored, and not counted as the stream"
        );
    }

    #[test]
    fn the_stream_length_is_measured_across_sizes_and_trailing_bytes() {
        // Covers: REQ-ENC-0010
        // Sizes on both sides of the stored-block limit (65535 bytes) and of the decoder's
        // initial output buffer; trailing bytes as a pad, as junk, and as a gzip trailer.
        let sizes: &[usize] = if cfg!(miri) {
            &[0, 1, 2, 3, 255, 256, 257]
        } else {
            &[
                0, 1, 2, 3, 7, 255, 256, 257, 4095, 4096, 4097, 65_535, 65_536, 200_000,
            ]
        };
        let trailers: [&[u8]; 6] = [
            &[],
            &[0],
            &[0, 0],
            &[0xFF],
            &[0, 0xFF, 0x12],
            &[0x9E, 0x3C, 0x5A, 0x01, 0x1A, 0x02, 0x04, 0x00],
        ];
        for &size in sizes {
            // Half compressible, half not: some blocks fixed or dynamic, some stored.
            let bytes: Vec<u8> = (0..size)
                .map(|i| {
                    let i = u32::try_from(i).expect("small");
                    if i % 2 == 0 {
                        (i / 2 % 7) as u8
                    } else {
                        (i.wrapping_mul(2_654_435_761) >> 24) as u8
                    }
                })
                .collect();
            for level in [
                DeflateLevel::NONE,
                DeflateLevel::DEFAULT,
                DeflateLevel::BEST,
            ] {
                let stream = deflate_with(&bytes, level);
                for trailer in trailers {
                    let input = [&stream[..], trailer].concat();
                    let Inflated {
                        bytes: inflated,
                        stream_len,
                    } = inflate_measured(&input, usize::MAX).unwrap();
                    assert_eq!(
                        stream_len,
                        stream.len(),
                        "{size} bytes, {level:?}, {trailer:?}"
                    );
                    assert_eq!(inflated, bytes, "{size} bytes, {level:?}, {trailer:?}");
                }
            }
        }
    }

    #[test]
    fn empty_input_is_a_stream_of_no_bytes() {
        // Covers: REQ-ENC-0010
        assert_eq!(
            inflate_measured(&[], 0),
            Ok(Inflated {
                bytes: Vec::new(),
                stream_len: 0
            })
        );
        // An empty data set deflated is still a stream of a few bytes, all of them measured.
        let stream = deflate(&[]);
        assert!(!stream.is_empty());
        let measured = inflate_measured(&[&stream[..], &[0, 0, 0]].concat(), 0).unwrap();
        assert_eq!(measured.stream_len, stream.len());
        assert!(measured.bytes.is_empty());
    }

    #[test]
    fn measuring_fails_as_inflating_does() {
        // Covers: REQ-ENC-0010, REQ-PARSE-0016
        let stream = deflate(&compressible());
        let bomb = zero_bomb(100);
        let reserved = [0x07, 0x00, 0x00, 0x00];
        let cases: [(&[u8], usize); 5] = [
            (&stream[..1], usize::MAX),
            (&stream[..stream.len() / 2], usize::MAX),
            (&stream[..stream.len() - 1], usize::MAX),
            (&reserved, usize::MAX),
            (&bomb, 1000),
        ];
        for (input, limit) in cases {
            let expected = super::inflate(input, limit);
            assert!(expected.is_err(), "a failing case");
            assert_eq!(
                inflate_measured(input, limit).map(|inflated| inflated.bytes),
                expected
            );
        }
        let measured = inflate_measured(&bomb, usize::MAX).unwrap();
        assert_eq!(measured.stream_len, bomb.len(), "a hand-built stream too");
        assert_eq!(measured.bytes.len(), 1 + 258 * 100);
    }

    #[test]
    fn truncated_stream_is_a_typed_error() {
        // Covers: REQ-ENC-0010
        // Compressing this input is the slow part under Miri (36 minutes at 5,000 values); a few
        // hundred values still give a stream to cut at its start, middle and end.
        let values = if cfg!(miri) { 500 } else { 5_000_u32 };
        let original: Vec<u8> = (0..values).flat_map(u32::to_le_bytes).collect();
        let deflated = deflate(&original);
        for cut in [1, deflated.len() / 2, deflated.len() - 1] {
            assert_eq!(
                inflate(&deflated[..cut]),
                Err(DecodeError::TruncatedDeflateStream),
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn corrupt_and_wrongly_framed_streams_are_typed_errors() {
        // Covers: REQ-ENC-0010
        // Block type 11 is reserved (RFC 1951 §3.2.3).
        assert_eq!(
            inflate(&[0x07, 0x00, 0x00, 0x00]),
            Err(DecodeError::CorruptDeflateStream)
        );
        // A zlib-wrapped stream is not what Annex A.5 specifies.
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(b"DICOM").unwrap();
        let zlib = encoder.finish().unwrap();
        assert!(matches!(
            inflate(&zlib),
            Err(DecodeError::CorruptDeflateStream | DecodeError::TruncatedDeflateStream)
        ));
    }

    /// A deflate bomb: one fixed-Huffman block (RFC 1951 §3.2.6) holding a literal zero byte and
    /// then `copies` back-references of length 258 at distance 1, so 1 + 258 × `copies` zero
    /// bytes from 13 bits per copy.
    fn zero_bomb(copies: usize) -> Vec<u8> {
        struct Bits {
            out: Vec<u8>,
            acc: u32,
            n: u32,
        }
        impl Bits {
            /// Appends the `n` low bits of `value`, least significant first (RFC 1951 §3.1.1).
            fn put(&mut self, value: u32, n: u32) {
                for i in 0..n {
                    self.acc |= ((value >> i) & 1) << self.n;
                    self.n += 1;
                    if self.n == 8 {
                        self.out.push(u8::try_from(self.acc).expect("one byte"));
                        self.acc = 0;
                        self.n = 0;
                    }
                }
            }
            /// Appends an `n`-bit Huffman code, most significant bit first.
            fn code(&mut self, code: u32, n: u32) {
                for i in (0..n).rev() {
                    self.put(code >> i, 1);
                }
            }
        }
        let mut bits = Bits {
            out: Vec::with_capacity(copies * 13 / 8 + 8),
            acc: 0,
            n: 0,
        };
        bits.put(1, 1); // BFINAL
        bits.put(1, 2); // BTYPE 01: fixed Huffman codes
        bits.code(0b0011_0000, 8); // literal 0
        for _ in 0..copies {
            bits.code(0b1100_0101, 8); // length code 285: 258, no extra bits
            bits.code(0, 5); // distance code 0: 1, no extra bits
        }
        bits.code(0, 7); // end of block (256)
        bits.put(0, 7); // pad to a whole byte
        bits.out
    }

    #[test]
    fn inflation_stops_with_a_typed_error_past_the_limit() {
        // Covers: REQ-PARSE-0016
        let bomb = zero_bomb(1000);
        let len = 1 + 258 * 1000;
        assert_eq!(
            super::inflate(&bomb, len),
            Ok(vec![0; len]),
            "exactly the limit"
        );
        assert_eq!(
            super::inflate(&bomb, len - 1),
            Err(DecodeError::InflatedSizeExceeded { limit: len - 1 })
        );
        assert_eq!(
            super::inflate(&bomb, 4096),
            Err(DecodeError::InflatedSizeExceeded { limit: 4096 }),
            "well below the stream's size"
        );
        assert_eq!(
            super::inflate(&deflate(b"DICOM"), 0),
            Err(DecodeError::InflatedSizeExceeded { limit: 0 })
        );
    }

    #[test]
    // 256 MiB of output is hours of interpretation under Miri; the small bombs above cover the
    // same code there.
    #[cfg_attr(miri, ignore)]
    fn a_two_megabyte_bomb_stops_at_a_256_mib_limit() {
        // Covers: REQ-PARSE-0016
        const LIMIT: usize = 256 * 1024 * 1024; // the reader's default
        let bomb = zero_bomb(LIMIT / 258 + 1000);
        assert!(bomb.len() < 2 * 1024 * 1024, "{} bytes", bomb.len());
        assert_eq!(
            super::inflate(&bomb, LIMIT),
            Err(DecodeError::InflatedSizeExceeded { limit: LIMIT })
        );
    }
}
