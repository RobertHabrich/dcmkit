//! GB18030 and GBK, the variable-length Chinese character sets of Specific Character Set
//! (0008,0005) `GB18030` and `GBK` (PS3.3 §C.12.1.1.2 Table C.12-5; PS3.5 §6.1.2.5.4): no code
//! extensions, one to four bytes per character.
//!
//! The mapping is GB 18030-2022's, one-to-one: every Unicode scalar has exactly one GB18030 code.
//! The tables are generated from the WHATWG Encoding Standard's indexes with two overrides (see
//! `xtask/src/gb18030.rs`), without which two codes would have one character: 0xA3A0 is U+E5E5,
//! not U+3000, which 0xA1A1 is; and the four-byte codes of the 18 characters GB 18030-2022 gave
//! two-byte codes (U+FE10, formerly 0x84318236, is now 0xA6D9) are the Private Use code points
//! those two-byte codes had under GB 18030-2005 (0x84318236 is U+E78D), as ICU 73 and later map
//! them.
//!
//! - One byte, 0x00–0x7F: ASCII.
//! - Two bytes, both sets: a lead byte 0x81–0xFE and a trail byte 0x40–0x7E or 0x80–0xFE, through
//!   the two-byte table, which defines every such pair.
//! - Four bytes, GB18030 only: 0x81–0xFE, 0x30–0x39, 0x81–0xFE, 0x30–0x39. The rest of the BMP,
//!   through runs of consecutive code points and the pointers outside them, and the
//!   supplementary planes U+10000–U+10FFFF, linearly.
//!
//! Anything else is invalid, the lone bytes 0x80 and 0xFF included: GB 18030 assigns neither (the
//! WHATWG decoder's 0x80 for U+20AC is a web-compatibility choice; U+20AC is 0xA2E3).
//!
//! A trail byte may be 05/12, the value delimiter (PS3.5 §6.4), or 05/14 (`^`), PN's component
//! delimiter. "Only the character that encodes as a single byte valued 05/12 is a delimiter"
//! (PS3.5 §6.1.2.3, Note), so [`split`] steps over whole characters; PN components are split
//! in the decoded text.

use std::borrow::Cow;
use std::sync::OnceLock;

use super::CharsetError;
use crate::object::generated::gb18030_tables::{
    FOUR_BYTE_BMP_POINTERS, FOUR_BYTE_EXCEPTIONS, FOUR_BYTE_RANGES, FOUR_BYTE_SUPPLEMENTARY,
    TWO_BYTE,
};

/// Trail bytes per lead byte of a two-byte code.
const TRAILS: u16 = 190;

/// The last four-byte pointer, that of U+10FFFF.
const LAST_POINTER: u32 = FOUR_BYTE_SUPPLEMENTARY + (0x10_FFFF - 0x1_0000);

/// The value delimiter (PS3.5 §6.4).
const DELIMITER: u8 = b'\\';

/// The character at the start of `bytes` and how many bytes it takes; `None` if the bytes there
/// are no character of the set (GBK if not `four_byte`), or are cut short.
fn decode_char(bytes: &[u8], four_byte: bool) -> Option<(char, usize)> {
    match *bytes {
        [byte, ..] if byte.is_ascii() => Some((char::from(byte), 1)),
        [lead @ 0x81..=0xFE, trail @ (0x40..=0x7E | 0x80..=0xFE), ..] => {
            let offset = if trail < 0x7F { 0x40 } else { 0x41 };
            let pointer = u16::from(lead - 0x81) * TRAILS + u16::from(trail - offset);
            let code_point = TWO_BYTE.get(usize::from(pointer))?;
            Some((char::from_u32(u32::from(*code_point))?, 2))
        }
        [
            b1 @ 0x81..=0xFE,
            b2 @ 0x30..=0x39,
            b3 @ 0x81..=0xFE,
            b4 @ 0x30..=0x39,
            ..,
        ] if four_byte => {
            let pointer = ((u32::from(b1 - 0x81) * 10 + u32::from(b2 - 0x30)) * 126
                + u32::from(b3 - 0x81))
                * 10
                + u32::from(b4 - 0x30);
            Some((four_byte_code_point(pointer)?, 4))
        }
        _ => None,
    }
}

/// The character of a four-byte pointer, if it has one.
fn four_byte_code_point(pointer: u32) -> Option<char> {
    if pointer < FOUR_BYTE_BMP_POINTERS {
        if let Some(code_point) = exception(pointer) {
            return char::from_u32(u32::from(code_point));
        }
        // The last run that starts at or before the pointer; the first starts at 0.
        let run = FOUR_BYTE_RANGES.partition_point(|&(start, _)| u32::from(start) <= pointer);
        let &(start, code_point) = FOUR_BYTE_RANGES.get(run.checked_sub(1)?)?;
        char::from_u32(u32::from(code_point) + (pointer - u32::from(start)))
    } else if (FOUR_BYTE_SUPPLEMENTARY..=LAST_POINTER).contains(&pointer) {
        char::from_u32(0x1_0000 + (pointer - FOUR_BYTE_SUPPLEMENTARY))
    } else {
        None
    }
}

/// Decodes one value (or a whole field: a 05/12 decodes as the backslash it is). With `lossy`,
/// each byte where no character starts is U+FFFD and decoding goes on at the next byte, as the
/// other sets do; else that is [`CharsetError::InvalidByte`] at its offset.
pub(super) fn decode(
    bytes: &[u8],
    four_byte: bool,
    lossy: bool,
) -> Result<Cow<'_, str>, CharsetError> {
    if bytes.is_ascii() {
        return std::str::from_utf8(bytes).map(Cow::Borrowed).map_err(|e| {
            CharsetError::InvalidByte {
                offset: e.valid_up_to(),
            }
        });
    }
    let mut text = String::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(rest @ [_, ..]) = bytes.get(at..) {
        match decode_char(rest, four_byte) {
            Some((c, len)) => {
                text.push(c);
                at += len;
            }
            None if lossy => {
                text.push(char::REPLACEMENT_CHARACTER);
                at += 1;
            }
            None => return Err(CharsetError::InvalidByte { offset: at }),
        }
    }
    Ok(Cow::Owned(text))
}

/// Encodes the text of one value. Under GB18030 every character has a code; under GBK one that
/// only a four-byte code has is [`CharsetError::Unencodable`] at its byte offset in `text`.
pub(super) fn encode(text: &str, four_byte: bool) -> Result<Cow<'_, [u8]>, CharsetError> {
    if text.is_ascii() {
        return Ok(Cow::Borrowed(text.as_bytes()));
    }
    let mut bytes = Vec::with_capacity(text.len());
    for (offset, c) in text.char_indices() {
        let unencodable = CharsetError::Unencodable { offset };
        if c.is_ascii() {
            // Just checked: ASCII.
            bytes.push(u8::try_from(c).map_err(|_| unencodable)?);
        } else if let Some(pointer) = two_byte_pointer(c) {
            let (lead, trail) = (pointer / TRAILS, pointer % TRAILS);
            let offset = if trail < 0x3F { 0x40 } else { 0x41 };
            let byte = |value: u16| u8::try_from(value).map_err(|_| unencodable);
            bytes.extend_from_slice(&[byte(lead + 0x81)?, byte(trail + offset)?]);
        } else if four_byte && let Some(pointer) = four_byte_pointer(c) {
            let byte = |value: u32| u8::try_from(value).map_err(|_| unencodable);
            bytes.extend_from_slice(&[
                byte(pointer / 12_600 + 0x81)?,
                byte(pointer / 1260 % 10 + 0x30)?,
                byte(pointer / 10 % 126 + 0x81)?,
                byte(pointer % 10 + 0x30)?,
            ]);
        } else {
            return Err(unencodable);
        }
    }
    Ok(Cow::Owned(bytes))
}

/// The two-byte pointer of `c`, if it has one.
fn two_byte_pointer(c: char) -> Option<u16> {
    static REVERSE: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
    let code_point = u16::try_from(u32::from(c)).ok()?;
    let reverse = REVERSE.get_or_init(|| {
        // Each code point is in the table once (the code generator checks).
        let mut reverse: Vec<(u16, u16)> = TWO_BYTE.iter().copied().zip(0_u16..).collect();
        reverse.sort_unstable();
        reverse
    });
    let at = reverse
        .binary_search_by_key(&code_point, |&(code_point, _)| code_point)
        .ok()?;
    reverse.get(at).map(|&(_, pointer)| pointer)
}

/// The code point of a four-byte pointer of the BMP outside its run, if it is one.
fn exception(pointer: u32) -> Option<u16> {
    let at = FOUR_BYTE_EXCEPTIONS
        .binary_search_by_key(&pointer, |&(pointer, _)| u32::from(pointer))
        .ok()?;
    FOUR_BYTE_EXCEPTIONS
        .get(at)
        .map(|&(_, code_point)| code_point)
}

/// The four-byte pointer of `c`, if it has one: one outside the runs, one in the run of the BMP
/// that holds it, or one of the supplementary planes. Code points with a two-byte code are asked
/// for that first; those of the BMP outside every run have no four-byte code.
fn four_byte_pointer(c: char) -> Option<u32> {
    let code_point = u32::from(c);
    if code_point >= 0x1_0000 {
        return Some(FOUR_BYTE_SUPPLEMENTARY + (code_point - 0x1_0000));
    }
    if let Some(&(pointer, _)) = FOUR_BYTE_EXCEPTIONS
        .iter()
        .find(|&&(_, exception)| u32::from(exception) == code_point)
    {
        return Some(u32::from(pointer));
    }
    // The runs ascend in code point as in pointer: the last one starting at or before it.
    let run = FOUR_BYTE_RANGES.partition_point(|&(_, start)| u32::from(start) <= code_point);
    let at = run.checked_sub(1)?;
    let &(start, start_code_point) = FOUR_BYTE_RANGES.get(at)?;
    let pointer = u32::from(start) + (code_point - u32::from(start_code_point));
    let end = FOUR_BYTE_RANGES
        .get(at + 1)
        .map_or(FOUR_BYTE_BMP_POINTERS, |&(next, _)| u32::from(next));
    // Within its run, and not a pointer outside it, whose code point the run would give is one
    // with a two-byte code.
    (pointer < end && exception(pointer).is_none()).then_some(pointer)
}

/// The values of the field `field` (padding stripped) of a backslash-delimited VR: split at each
/// 05/12 that is a character of its own, not at one that is the trail byte of a two-byte
/// character (PS3.5 §6.1.2.3). A byte where no character starts is stepped over alone, as
/// lenient decoding replaces it alone.
pub(super) fn split(field: &[u8], four_byte: bool) -> Vec<&[u8]> {
    let mut values = Vec::new();
    let mut rest = field;
    let mut at = 0;
    while let Some(tail @ [byte, ..]) = rest.get(at..) {
        if *byte == DELIMITER {
            let (value, next) = rest.split_at(at);
            values.push(value);
            rest = next.get(1..).unwrap_or_default();
            at = 0;
            continue;
        }
        at += decode_char(tail, four_byte).map_or(1, |(_, len)| len);
    }
    values.push(rest);
    values
}

#[cfg(test)]
mod tests;
