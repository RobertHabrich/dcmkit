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
/// [`TransferSyntax::DeflatedExplicitVrLittleEndian`]: crate::TransferSyntax::DeflatedExplicitVrLittleEndian
pub fn inflate(deflated: &[u8]) -> Result<Vec<u8>, DecodeError> {
    if deflated.is_empty() {
        return Ok(Vec::new());
    }
    // `false`: raw deflate, no zlib header.
    let mut decoder = Decompress::new(false);
    let mut out = Vec::with_capacity(
        deflated
            .len()
            .saturating_mul(4)
            .clamp(4096, INITIAL_CAPACITY_CAP),
    );
    loop {
        let consumed = total_in(&decoder);
        let produced = out.len();
        if produced == out.capacity() {
            out.reserve(out.capacity());
        }
        // `None`, not `Finish`: `Finish` on the first call demands an output buffer that fits
        // the whole stream and poisons the decoder otherwise. The end of the stream is signalled
        // by `StreamEnd` regardless of the flush mode.
        let status = decoder
            .decompress_vec(&deflated[consumed..], &mut out, FlushDecompress::None)
            .map_err(|_| DecodeError::CorruptDeflateStream)?;
        match status {
            Status::StreamEnd => return Ok(out),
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

/// Deflates `bytes` — an Explicit VR Little Endian data set — into the raw `deflate` stream
/// (RFC 1951, no zlib or gzip framing) that a [`TransferSyntax::DeflatedExplicitVrLittleEndian`]
/// file carries after its File Meta Information (PS3.5 Annex A.5). The inverse of [`inflate`].
///
/// # Panics
/// Never: the stream is written into memory, which cannot fail.
///
/// [`TransferSyntax::DeflatedExplicitVrLittleEndian`]: crate::TransferSyntax::DeflatedExplicitVrLittleEndian
#[must_use]
pub fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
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
    use super::{deflate, inflate};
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
        let mut deflated = deflate(b"DICOM");
        deflated.extend_from_slice(&[0x00, 0x00]);
        assert_eq!(inflate(&deflated).unwrap(), b"DICOM");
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
}
