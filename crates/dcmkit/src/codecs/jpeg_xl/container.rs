//! The container that a JPEG XL codestream can be in, a sequence of boxes, as `cjxl --container=1` writes
//! it and as its public documentation describes it (ISO/IEC 18181-2).
//!
//! A box is its length as 4 bytes, big-endian, that of these included, 4 bytes of its type, and its
//! content. A length of 1 stands for one of 8 bytes after the type, and 0 for all that follows. Nothing is
//! read of a content but what the codestream needs, and a length is checked against the bytes there are.

use std::borrow::Cow;

use crate::codecs::decode::{count, reserve};
use crate::codecs::{CodecError, JpegXlError};

/// The first box of a container.
const SIGNATURE: [u8; 12] = *b"\0\0\0\x0CJXL \r\n\x87\n";

/// What a codestream starts with.
const START: [u8; 2] = [0xFF, 0x0A];

/// The bit of the number of a part that says that it is the last.
const LAST: u32 = 1 << 31;

/// The codestream, and what the container says beside it.
#[derive(Debug)]
pub(super) struct Contents<'c> {
    /// The codestream. It can have bytes after its end, which only reading it tells.
    pub(super) codestream: Cow<'c, [u8]>,
    /// Whether there is what it takes to get the JPEG file back that the image was made from.
    pub(super) is_jpeg: bool,
    /// How many bytes at the end are no box.
    pub(super) surplus: u64,
}

/// The codestream in `bytes`: all of them, or in a container.
pub(super) fn open(bytes: &[u8]) -> Result<Contents<'_>, CodecError> {
    if bytes.starts_with(&START) {
        return Ok(Contents {
            codestream: Cow::Borrowed(bytes),
            is_jpeg: false,
            surplus: 0,
        });
    }
    let Some(mut rest) = bytes.strip_prefix(&SIGNATURE) else {
        return Err(JpegXlError::NoStart.into());
    };
    let mut parts = Parts::default();
    let mut is_jpeg = false;
    let mut surplus = 0;
    while !rest.is_empty() {
        let offset = count(bytes.len() - rest.len());
        let Some((kind, content, after)) = next(rest) else {
            if !parts.complete {
                return Err(JpegXlError::BoxLength { offset }.into());
            }
            surplus = count(rest.len());
            break;
        };
        // No box has such a type: these are bytes of padding, which read as a box to the end.
        if parts.complete && *kind == [0; 4] {
            surplus = count(rest.len());
            break;
        }
        match kind {
            b"jxlc" => parts.whole(content, offset)?,
            b"jxlp" => parts.part(content, offset)?,
            b"jbrd" => is_jpeg = true,
            // The level (`jxll`) is not needed, as `jxl` decodes within the limits of Level 5 in any
            // case, and nor is metadata, compressed (`brob`) or not.
            _ => {}
        }
        rest = after;
    }
    if !parts.complete {
        return Err(JpegXlError::NoCodestream.into());
    }
    Ok(Contents {
        codestream: parts.codestream,
        is_jpeg,
        surplus,
    })
}

/// The type and the content of the box at the start of `bytes`, and what follows it. None if there is no
/// box of a possible length.
fn next(bytes: &[u8]) -> Option<(&[u8; 4], &[u8], &[u8])> {
    let (length, rest) = bytes.split_first_chunk::<4>()?;
    let (kind, rest) = rest.split_first_chunk::<4>()?;
    let (content, after) = match u32::from_be_bytes(*length) {
        0 => (rest, &[][..]),
        1 => {
            let (length, rest) = rest.split_first_chunk::<8>()?;
            let length = usize::try_from(u64::from_be_bytes(*length)).ok()?;
            rest.split_at_checked(length.checked_sub(16)?)?
        }
        length => {
            let length = usize::try_from(length).ok()?;
            rest.split_at_checked(length.checked_sub(8)?)?
        }
    };
    Some((kind, content, after))
}

/// The codestream as far as it was found: in one box `jxlc`, or in the boxes `jxlp` by their numbers.
#[derive(Default)]
struct Parts<'c> {
    codestream: Cow<'c, [u8]>,
    /// How many parts there were.
    number: u32,
    complete: bool,
}

impl<'c> Parts<'c> {
    fn whole(&mut self, content: &'c [u8], offset: u64) -> Result<(), CodecError> {
        if self.complete || self.number > 0 {
            return Err(JpegXlError::BoxOrder { offset }.into());
        }
        self.codestream = Cow::Borrowed(content);
        self.complete = true;
        Ok(())
    }

    fn part(&mut self, content: &'c [u8], offset: u64) -> Result<(), CodecError> {
        let Some((number, data)) = content.split_first_chunk::<4>() else {
            return Err(JpegXlError::BoxLength { offset }.into());
        };
        let number = u32::from_be_bytes(*number);
        if self.complete || number & !LAST != self.number {
            return Err(JpegXlError::BoxOrder { offset }.into());
        }
        if self.codestream.is_empty() {
            self.codestream = Cow::Borrowed(data);
        } else {
            let all = self.codestream.to_mut();
            reserve(all, data.len())?;
            all.extend_from_slice(data);
        }
        // Each part is a box of at least 12 bytes of the input, so there are fewer than that.
        self.number = self.number.saturating_add(1);
        self.complete = number & LAST != 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{LAST, SIGNATURE, open};
    use crate::codecs::{CodecError, JpegXlError};

    fn boxed(kind: [u8; 4], content: &[u8]) -> Vec<u8> {
        let length = u32::try_from(content.len() + 8).unwrap().to_be_bytes();
        [&length[..], &kind, content].concat()
    }

    fn part(number: u32, data: &[u8]) -> Vec<u8> {
        boxed(*b"jxlp", &[&number.to_be_bytes()[..], data].concat())
    }

    fn file(boxes: &[Vec<u8>]) -> Vec<u8> {
        [&SIGNATURE[..], &boxes.concat()].concat()
    }

    fn error(bytes: &[u8]) -> JpegXlError {
        match open(bytes) {
            Err(CodecError::Malformed(error)) => {
                error.downcast_ref::<JpegXlError>().unwrap().clone()
            }
            other => panic!("{other:?}"),
        }
    }

    // Covers: REQ-CODEC-0009
    #[test]
    fn the_codestream_is_found_in_every_form_of_a_box() {
        let bare = [0xFF, 0x0A, 1, 2, 3];
        let found = open(&bare).unwrap();
        assert_eq!((&*found.codestream, found.surplus), (&bare[..], 0));

        let to_the_end = [&[0; 4], &b"jxlc"[..], &bare].concat();
        let long = [&[0, 0, 0, 1], &b"jxlc"[..], &21_u64.to_be_bytes(), &bare].concat();
        for (boxes, is_jpeg) in [
            (vec![boxed(*b"jxlc", &bare)], false),
            (vec![to_the_end], false),
            (vec![long, boxed(*b"Exif", &[0; 9])], false),
            (vec![boxed(*b"jxll", &[10]), boxed(*b"jxlc", &bare)], false),
            (vec![boxed(*b"jbrd", &[7]), boxed(*b"jxlc", &bare)], true),
            (vec![boxed(*b"jxlc", &bare), boxed(*b"jbrd", &[7])], true),
            (
                vec![boxed(*b"brob", b"Exif\x0B"), boxed(*b"jxlc", &bare)],
                false,
            ),
            (vec![part(LAST, &bare)], false),
            (
                vec![
                    part(0, &bare[..1]),
                    boxed(*b"xml ", b"<a/>"),
                    part(1, &[]),
                    part(2, &bare[1..4]),
                    part(3 | LAST, &bare[4..]),
                ],
                false,
            ),
        ] {
            let bytes = file(&boxes);
            let found = open(&bytes).unwrap();
            assert_eq!(*found.codestream, bare, "{bytes:X?}");
            assert_eq!((found.is_jpeg, found.surplus), (is_jpeg, 0), "{bytes:X?}");
        }
    }

    // Covers: REQ-CODEC-0009
    #[test]
    fn what_is_no_container_of_a_codestream_is_an_error() {
        let bare = [0xFF, 0x0A, 1];
        for bytes in [&[][..], &[0xFF], &[0xFF, 0xD8], &SIGNATURE[..11]] {
            assert_eq!(error(bytes), JpegXlError::NoStart);
        }
        assert_eq!(error(&SIGNATURE), JpegXlError::NoCodestream);
        for (boxes, expected) in [
            (vec![boxed(*b"Exif", &[0])], JpegXlError::NoCodestream),
            (vec![part(0, &bare)], JpegXlError::NoCodestream),
            (
                vec![boxed(*b"Exif", &[0]), boxed(*b"jxlc", &bare)[..10].to_vec()],
                JpegXlError::BoxLength { offset: 21 },
            ),
            (
                vec![boxed(*b"jxlp", &[0; 3])],
                JpegXlError::BoxLength { offset: 12 },
            ),
            // Shorter than its own header, in both forms.
            (
                vec![b"\0\0\0\x07jxlc\xFF\x0A".to_vec()],
                JpegXlError::BoxLength { offset: 12 },
            ),
            (
                vec![b"\0\0\0\x01jxlc\0\0\0\0\0\0\0\x0F\xFF\x0A".to_vec()],
                JpegXlError::BoxLength { offset: 12 },
            ),
            (
                vec![[&b"\0\0\0\x01jxlc"[..], &[0xFF; 8], &bare].concat()],
                JpegXlError::BoxLength { offset: 12 },
            ),
            (vec![part(1, &bare)], JpegXlError::BoxOrder { offset: 12 }),
            (
                vec![part(0, &bare), part(0, &bare)],
                JpegXlError::BoxOrder { offset: 27 },
            ),
            (
                vec![part(LAST, &bare), part(1 | LAST, &bare)],
                JpegXlError::BoxOrder { offset: 27 },
            ),
            (
                vec![boxed(*b"jxlc", &bare), boxed(*b"jxlc", &bare)],
                JpegXlError::BoxOrder { offset: 23 },
            ),
            (
                vec![part(0, &bare), boxed(*b"jxlc", &bare)],
                JpegXlError::BoxOrder { offset: 27 },
            ),
        ] {
            assert_eq!(error(&file(&boxes)), expected);
        }
    }

    /// The byte that pads the fragment is one of them.
    // Covers: REQ-CODEC-0009
    #[test]
    fn bytes_after_the_last_box_are_counted() {
        for (after, surplus) in [
            (&[0][..], 1),
            (&[9; 5], 5),
            (&[9; 30], 30),
            (&[0; 7], 7),
            (&[0; 8], 8),
            (&[0; 40], 40),
        ] {
            let bytes = file(&[boxed(*b"jxlc", &[0xFF, 0x0A]), after.to_vec()]);
            assert_eq!(open(&bytes).unwrap().surplus, surplus);
        }
    }
}
