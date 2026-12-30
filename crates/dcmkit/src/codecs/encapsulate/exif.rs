//! The orientation of a picture by its Exif data: a TIFF structure whose first directory has it (Exif
//! 2.32 §4.6.4, TIFF 6.0 §2).

/// The tag of Orientation, and its type SHORT.
const ORIENTATION: u16 = 0x0112;
const SHORT: u16 = 3;

/// The bytes of an entry of a directory: tag, type, count, and value or offset.
const ENTRY: usize = 12;

/// The Orientation in the structure `tiff`, from 1, which is upright, to 8. `None` if it has none, or
/// one that cannot be read or is no such number.
pub(super) fn orientation(tiff: &[u8]) -> Option<u8> {
    let number: fn([u8; 2]) -> u16 = match tiff.first_chunk()? {
        b"II" => u16::from_le_bytes,
        b"MM" => u16::from_be_bytes,
        _ => return None,
    };
    let short = |at: usize| {
        let bytes = tiff.get(at..)?.first_chunk()?;
        Some(number(*bytes))
    };
    let little = tiff.starts_with(b"II");
    let long = |at: usize| {
        let bytes = tiff.get(at..)?.first_chunk()?;
        let value = if little {
            u32::from_le_bytes(*bytes)
        } else {
            u32::from_be_bytes(*bytes)
        };
        usize::try_from(value).ok()
    };
    if short(2)? != 42 {
        return None;
    }
    let directory = long(4)?;
    let entries = short(directory)?;
    let first = directory.checked_add(2)?;
    let entries = tiff.get(first..)?.chunks_exact(ENTRY).take(entries.into());
    let at = entries
        .zip((first..).step_by(ENTRY))
        .find_map(|(_, at)| (short(at) == Some(ORIENTATION)).then_some(at))?;
    if (short(at + 2)?, long(at + 4)?) != (SHORT, 1) {
        return None;
    }
    let value = u8::try_from(short(at + 8)?).ok()?;
    (1..=8).contains(&value).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::orientation;

    /// A structure with the directory at `directory`, after `padding` other entries.
    fn tiff(little: bool, directory: u32, padding: u16, entry: (u16, u16, u32, u16)) -> Vec<u8> {
        let short = |value: u16| {
            if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let long = |value: u32| {
            if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let mut bytes = if little { *b"II" } else { *b"MM" }.to_vec();
        bytes.extend(short(42));
        bytes.extend(long(directory));
        bytes.resize(usize::try_from(directory).unwrap(), 0);
        bytes.extend(short(padding + 1));
        for _ in 0..padding {
            bytes.extend(short(0x010F));
            bytes.extend([0; 10]);
        }
        let (tag, kind, number, value) = entry;
        bytes.extend(short(tag));
        bytes.extend(short(kind));
        bytes.extend(long(number));
        bytes.extend(short(value));
        bytes.extend([0; 2]);
        bytes
    }

    // Covers: REQ-CODEC-0013
    #[test]
    fn the_orientation_is_read_in_both_byte_orders() {
        for little in [false, true] {
            for (directory, padding) in [(8, 0), (8, 3), (31, 1)] {
                for value in 1..=8 {
                    let tiff = tiff(little, directory, padding, (0x0112, 3, 1, value));
                    assert_eq!(orientation(&tiff).map(u16::from), Some(value));
                }
            }
        }
    }

    // Covers: REQ-CODEC-0013
    #[test]
    fn what_is_no_orientation_is_none() {
        for entry in [
            (0x0112, 3, 1, 0),
            (0x0112, 3, 1, 9),
            (0x0112, 3, 1, 0x0101),
            (0x0112, 4, 1, 6),
            (0x0112, 3, 2, 6),
            (0x0113, 3, 1, 6),
        ] {
            assert_eq!(orientation(&tiff(true, 8, 0, entry)), None, "{entry:?}");
        }
        let right = tiff(false, 8, 2, (0x0112, 3, 1, 6));
        // The last two bytes only fill the value.
        for len in 0..right.len() - 2 {
            assert_eq!(orientation(&right[..len]), None, "{len}");
        }
        for (at, bytes) in [
            (0, &b"IM"[..]),
            (2, &[0, 43]),
            (4, &[0xFF; 4]),
            (4, &[0, 0, 0, 47]),
        ] {
            let mut wrong = right.clone();
            wrong[at..at + bytes.len()].copy_from_slice(bytes);
            assert_eq!(orientation(&wrong), None, "{at}");
        }
        // As many entries as there can be, of which only the first are there.
        let mut many = right;
        many[8..10].fill(0xFF);
        assert_eq!(orientation(&many), Some(6));
    }
}
