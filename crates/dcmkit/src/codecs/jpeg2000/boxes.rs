//! The JP2 file format (T.800 Annex I), as far as it takes to find the codestream in it.

use std::ops::Range;

use crate::codecs::decode::count;
use crate::codecs::jpeg2000::Jpeg2000Error;
use crate::codecs::jpeg2000::headers::marker;

/// The JP2 signature box, with which each such file starts (T.800 §I.5.1).
const SIGNATURE: [u8; 12] = *b"\0\0\0\x0CjP  \r\n\x87\n";

/// The type of the box that holds the codestream (T.800 §I.5.4).
const CODESTREAM: [u8; 4] = *b"jp2c";

/// Where the codestream is in `bytes`: all of it, or the content of the first codestream box, where that
/// is a JP2 file. A box that states to be longer than the file ends with it.
pub(super) fn codestream(bytes: &[u8]) -> Result<Range<usize>, Jpeg2000Error> {
    if bytes.starts_with(&[0xFF, marker::SOC]) {
        return Ok(0..bytes.len());
    }
    if !bytes.starts_with(&SIGNATURE) {
        return Err(Jpeg2000Error::NoStart);
    }
    let mut at = SIGNATURE.len();
    while let Some((length, rest)) = bytes.get(at..).and_then(<[u8]>::split_first_chunk::<4>) {
        let Some((kind, rest)) = rest.split_first_chunk::<4>() else {
            break;
        };
        let wrong = Jpeg2000Error::BoxLength { offset: count(at) };
        // The length counts the header. 1 is for one in 8 bytes that follow, and 0 for the rest of the
        // file (T.800 §I.4).
        let (header, length) = match u32::from_be_bytes(*length) {
            0 => (8, None),
            1 => {
                let (long, _) = rest.split_first_chunk::<8>().ok_or(wrong.clone())?;
                (16, Some(u64::from_be_bytes(*long)))
            }
            short => (8, Some(short.into())),
        };
        if length.is_some_and(|length| length < header) {
            return Err(wrong);
        }
        let end = length
            .and_then(|length| usize::try_from(length).ok())
            .and_then(|length| at.checked_add(length))
            .map_or(bytes.len(), |end| end.min(bytes.len()));
        if *kind == CODESTREAM {
            let start = if header == 16 { at + 16 } else { at + 8 };
            return Ok(start..end.max(start));
        }
        at = end;
    }
    Err(Jpeg2000Error::NoCodestream)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(boxes: &[u8]) -> Vec<u8> {
        [&SIGNATURE, boxes].concat()
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn the_codestream_is_found_whatever_way_its_length_is_stated() {
        assert_eq!(codestream(b"\xFF\x4F\xFF\x51"), Ok(0..4));
        for (boxes, found) in [
            (&b"\0\0\0\x0Ajp2cAB\0\0"[..], 20..22),
            (b"\0\0\0\0jp2cABCD", 20..24),
            (b"\0\0\0\x01jp2c\0\0\0\0\0\0\0\x12AB\0", 28..30),
            (b"\0\0\0\x09ftypX\0\0\0\x09jp2cA", 29..30),
            (b"\0\0\0\xFFjp2cAB", 20..22),
            (b"\0\0\0\x01jp2c\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFFAB", 28..30),
        ] {
            assert_eq!(codestream(&file(boxes)), Ok(found), "{boxes:?}");
        }
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn a_file_without_a_codestream_or_with_an_impossible_box_is_an_error() {
        assert_eq!(codestream(b""), Err(Jpeg2000Error::NoStart));
        assert_eq!(codestream(b"\xFF\xD8\xFF\xE0"), Err(Jpeg2000Error::NoStart));
        for boxes in [
            &b""[..],
            b"\0\0\0\0ftyp",
            b"\0\0\0\x08ftyp",
            b"\0\0\0\x08jp",
        ] {
            let found = codestream(&file(boxes));
            assert_eq!(found, Err(Jpeg2000Error::NoCodestream), "{boxes:?}");
        }
        for boxes in [
            &b"\0\0\0\x07jp2cAB"[..],
            b"\0\0\0\x01jp2c\0\0\0\0\0\0\0\x0FAB",
            b"\0\0\0\x01jp2c\0\0\0",
        ] {
            let found = codestream(&file(boxes));
            assert_eq!(found, Err(Jpeg2000Error::BoxLength { offset: 12 }));
        }
    }
}
