//! Decoding tables of GB18030 and GBK, the variable-length Chinese character sets that Specific
//! Character Set (0008,0005) names with the single values `GB18030` and `GBK` (PS3.3 §C.12.1.1.2
//! Table C.12-5; PS3.5 §6.1.2.5.4), for `dcmkit::object`.
//!
//! The mapping is GB 18030-2022's. It is derived from the WHATWG Encoding Standard's indexes
//! under `standard/whatwg-encoding/`, with explicit, checked overrides (owner decision on #167,
//! 2026-11-12):
//!
//! - `index-gb18030.txt`, the two-byte codes (lead byte 0x81–0xFE, trail byte 0x40–0x7E or
//!   0x80–0xFE), which GBK and GB18030 share: one `u16` code point per pointer
//!   `(lead - 0x81) * 190 + (trail - offset)` (see [`crate::multibyte::parse_gb18030_index`]).
//!   One mapping is changed: pointer 6555, the bytes 0xA3A0, is U+3000 IDEOGRAPHIC SPACE in the
//!   index, a web-compatibility choice of the Encoding Standard that maps U+3000 twice (it is
//!   0xA1A1 too). GB 18030 has 0xA3A0 in a user-defined area, mapped to the Private Use U+E5E5,
//!   as GNU libiconv 1.18 does; so does the table, which makes every code point appear once.
//! - `index-gb18030-ranges.txt`, the four-byte codes of GB18030 in the BMP: each line starts a
//!   run of pointers that map to consecutive code points. A four-byte code `b1 b2 b3 b4` (0x81–0xFE,
//!   0x30–0x39, 0x81–0xFE, 0x30–0x39) is the pointer
//!   `((b1 - 0x81) * 10 + (b2 - 0x30)) * 1260 + (b3 - 0x81) * 10 + (b4 - 0x30)`. Pointer 7457
//!   is U+E7C7, not the U+1E3F of its run, which has the two-byte code 0xA8BC since GB 18030-2005
//!   (the Encoding Standard's index gb18030 ranges code point). The file's last line, pointer
//!   189000 for U+10000, starts the supplementary planes, which follow linearly to U+10FFFF.
//! - The 18 characters GB 18030-2022 moved to two-byte codes ([`SWAPPED`]): the index has them at
//!   their two-byte codes (0xA6D9 is U+FE10), and the ranges still at the four-byte codes they
//!   had under GB 18030-2005 (0x84318236 is U+FE10 too). GB 18030-2022, as ICU 73 and later map
//!   it, gives those four-byte codes the Private Use code points the two-byte codes had under
//!   2005 (0x84318236 is U+E78D), so that the mapping is one-to-one: every BMP scalar from
//!   U+0080 on has exactly one code, which the generator checks.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::multibyte::{GB18030_POINTERS, parse_gb18030_index, parse_hex};

/// The two-byte code 0xA3A0 as a pointer, and the code points of the index and of GB 18030 there.
const A3A0: (usize, u32, u32) = ((0xA3 - 0x81) * 190 + (0xA0 - 0x41), 0x3000, 0xE5E5);

/// The four-byte pointer the ranges do not describe, the code point its run would give it (which
/// has the two-byte code 0xA8BC), and its own.
const SPECIAL: (u32, u32, u32) = (7457, 0x1E3F, 0xE7C7);

/// GB 18030-2022's 18 changed characters: the two-byte code, its code point in the index (and in
/// GB 18030-2022), and the Private Use code point it had under GB 18030-2005, which the four-byte
/// code the ranges give that character maps to instead.
const SWAPPED: [(u16, u32, u32); 18] = [
    (0xA6D9, 0xFE10, 0xE78D),
    (0xA6DA, 0xFE12, 0xE78E),
    (0xA6DB, 0xFE11, 0xE78F),
    (0xA6DC, 0xFE13, 0xE790),
    (0xA6DD, 0xFE14, 0xE791),
    (0xA6DE, 0xFE15, 0xE792),
    (0xA6DF, 0xFE16, 0xE793),
    (0xA6EC, 0xFE17, 0xE794),
    (0xA6ED, 0xFE18, 0xE795),
    (0xA6F3, 0xFE19, 0xE796),
    (0xFE59, 0x9FB4, 0xE81E),
    (0xFE61, 0x9FB5, 0xE826),
    (0xFE66, 0x9FB6, 0xE82B),
    (0xFE67, 0x9FB7, 0xE82C),
    (0xFE6D, 0x9FB8, 0xE832),
    (0xFE7E, 0x9FB9, 0xE843),
    (0xFE90, 0x9FBA, 0xE854),
    (0xFEA0, 0x9FBB, 0xE864),
];

/// The pointer of a two-byte code.
fn two_byte_pointer(code: u16) -> usize {
    let [lead, trail] = code.to_be_bytes();
    let offset = if trail < 0x7F { 0x40 } else { 0x41 };
    (usize::from(lead) - 0x81) * 190 + (usize::from(trail) - offset)
}

/// The first pointer of the supplementary planes, and its code point.
const SUPPLEMENTARY: (u32, u32) = (189_000, 0x1_0000);

/// Renders the generated module from the files under `standard`.
pub(crate) fn render(standard: &Path) -> Result<String, String> {
    let whatwg = standard.join("whatwg-encoding");
    let read = |name: &str| -> Result<(String, String), String> {
        let path = whatwg.join(name);
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        // Comments hold non-ASCII text; the mapping lines are ASCII.
        Ok((
            String::from_utf8_lossy(&bytes).into_owned(),
            path.display().to_string(),
        ))
    };
    let (index, index_path) = read("index-gb18030.txt")?;
    let two_byte = two_byte(&index).map_err(|e| format!("{index_path}: {e}"))?;
    let (ranges, ranges_path) = read("index-gb18030-ranges.txt")?;
    let (ranges, bmp_pointers) = ranges_bmp(&ranges).map_err(|e| format!("{ranges_path}: {e}"))?;
    let exceptions = four_byte_exceptions(&two_byte, &ranges, bmp_pointers)
        .map_err(|e| format!("{ranges_path}: {e}"))?;

    let mut out = String::from(
        "// @generated by `cargo xtask codegen` from standard/whatwg-encoding/index-gb18030.txt and\n\
         // index-gb18030-ranges.txt (WHATWG Encoding Standard; what is in source code is under\n\
         // BSD-3-Clause, LICENSE-WHATWG). Do not edit; regenerate instead.\n\
         //\n\
         // GB18030 and GBK (PS3.5 §6.1.2.5.4) as GB 18030-2022 maps them: the two-byte codes both\n\
         // share, and the four-byte codes of GB18030 in the BMP as runs of consecutive code points\n\
         // and the pointers outside them. 0xA3A0 is U+E5E5, not the index's U+3000; the four-byte\n\
         // codes of the 18 characters GB 18030-2022 gave two-byte codes are their former Private\n\
         // Use code points.\n",
    );
    let _ = write!(
        out,
        "\n/// The two-byte codes: the code point of pointer `(lead - 0x81) * 190 + (trail - offset)`,\n\
         /// `offset` 0x40 for a trail byte below 0x7F and 0x41 above it. Every pointer is defined,\n\
         /// each code point once. One line per lead byte and half of its trail bytes.\n\
         #[rustfmt::skip]\n\
         pub(in crate::object) static TWO_BYTE: [u16; {GB18030_POINTERS}] = [\n"
    );
    for row in two_byte.chunks(95) {
        out.push_str("   ");
        for value in row {
            let _ = write!(out, " 0x{value:04X},");
        }
        out.push('\n');
    }
    out.push_str("];\n");
    let _ = write!(
        out,
        "\n/// The four-byte codes in the BMP: (first pointer, its code point) of each run of pointers\n\
         /// that map to consecutive code points, ascending in both, up to pointer\n\
         /// [`FOUR_BYTE_BMP_POINTERS`] (U+FFFF), but for the [`FOUR_BYTE_EXCEPTIONS`].\n\
         #[rustfmt::skip]\n\
         pub(in crate::object) static FOUR_BYTE_RANGES: [(u16, u16); {}] = [\n",
        ranges.len()
    );
    for row in ranges.chunks(8) {
        out.push_str("   ");
        for (pointer, code_point) in row {
            let _ = write!(out, " ({pointer}, 0x{code_point:04X}),");
        }
        out.push('\n');
    }
    out.push_str("];\n");
    let _ = write!(
        out,
        "\n/// The four-byte pointers in the BMP are those below this one.\n\
         pub(in crate::object) const FOUR_BYTE_BMP_POINTERS: u32 = {bmp_pointers};\n\
         \n\
         /// The four-byte pointer of U+10000, from which the supplementary planes follow linearly.\n\
         pub(in crate::object) const FOUR_BYTE_SUPPLEMENTARY: u32 = {}_{:03};\n\
         \n\
         /// The four-byte pointers in the BMP outside their runs, ascending: (pointer, code point).\n\
         /// Pointer {} is U+{:04X}, where its run has U+{:04X} (0xA8BC); the others are the 18\n\
         /// characters GB 18030-2022 gave two-byte codes, as their former Private Use code points.\n\
         #[rustfmt::skip]\n\
         pub(in crate::object) static FOUR_BYTE_EXCEPTIONS: [(u16, u16); {}] = [\n",
        SUPPLEMENTARY.0 / 1000,
        SUPPLEMENTARY.0 % 1000,
        SPECIAL.0,
        SPECIAL.2,
        SPECIAL.1,
        exceptions.len()
    );
    for row in exceptions.chunks(8) {
        out.push_str("   ");
        for (pointer, code_point) in row {
            let _ = write!(out, " ({pointer}, 0x{code_point:04X}),");
        }
        out.push('\n');
    }
    out.push_str("];\n");
    Ok(out)
}

/// The two-byte table: every pointer of the index, 0xA3A0 as U+E5E5, each code point once and
/// none of them ASCII, a surrogate or the sentinel U+FFFF; the [`SWAPPED`] characters must be at
/// their two-byte codes.
fn two_byte(text: &str) -> Result<Vec<u16>, String> {
    let mut index = parse_gb18030_index(text)?;
    let (pointer, web, standard) = A3A0;
    match index.get_mut(pointer) {
        Some(slot @ Some(_)) if *slot == Some(web) => *slot = Some(standard),
        _ => {
            return Err(format!(
                "pointer {pointer} (0xA3A0) is not U+{web:04X}; check the substitution"
            ));
        }
    }
    for (code, code_point, _) in SWAPPED {
        if index.get(two_byte_pointer(code)).copied().flatten() != Some(code_point) {
            return Err(format!(
                "0x{code:04X} is not U+{code_point:04X}; check the GB 18030-2022 swap"
            ));
        }
    }
    let mut seen = vec![false; 0x1_0000];
    let mut table = Vec::with_capacity(GB18030_POINTERS);
    for (pointer, code_point) in index.into_iter().enumerate() {
        let code_point = code_point.ok_or_else(|| format!("pointer {pointer} is not listed"))?;
        let value = u16::try_from(code_point)
            .ok()
            .filter(|&value| value >= 0x80 && value != 0xFFFF)
            .filter(|_| char::from_u32(code_point).is_some())
            .ok_or_else(|| format!("pointer {pointer}: U+{code_point:04X} is out of range"))?;
        let slot = &mut seen[usize::from(value)];
        if *slot {
            return Err(format!("U+{value:04X} is mapped twice"));
        }
        *slot = true;
        table.push(value);
    }
    Ok(table)
}

/// The BMP runs of `index-gb18030-ranges.txt` and the number of BMP pointers they cover; the
/// last line must be the one of U+10000.
fn ranges_bmp(text: &str) -> Result<(Vec<(u16, u16)>, u32), String> {
    let mut lines = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let context = |what: &str| format!("line {}: {what}", number + 1);
        let mut fields = line.split_whitespace();
        let pointer: u32 = fields
            .next()
            .and_then(|field| field.parse().ok())
            .ok_or_else(|| context("bad pointer"))?;
        let code_point = fields
            .next()
            .and_then(parse_hex)
            .ok_or_else(|| context("bad code point"))?;
        lines.push((pointer, code_point));
    }
    if lines.pop() != Some(SUPPLEMENTARY) {
        return Err(format!(
            "the last line is not pointer {} for U+{:04X}",
            SUPPLEMENTARY.0, SUPPLEMENTARY.1
        ));
    }
    if lines.first() != Some(&(0, 0x80)) {
        return Err("the first line is not pointer 0 for U+0080".into());
    }
    for pair in lines.windows(2) {
        if let [(p0, c0), (p1, c1)] = pair
            && !(p0 < p1 && c0 + (p1 - p0) <= *c1)
        {
            return Err(format!("the runs at pointers {p0} and {p1} overlap"));
        }
    }
    let &(last_pointer, last_code_point) = lines.last().ok_or("no BMP runs")?;
    let bmp_pointers = last_pointer + (0x1_0000 - last_code_point);
    let ranges = lines
        .into_iter()
        .map(|(pointer, code_point)| {
            Some((
                u16::try_from(pointer).ok()?,
                u16::try_from(code_point).ok()?,
            ))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("a BMP run beyond 16 bits")?;
    Ok((ranges, bmp_pointers))
}

/// The four-byte pointers in the BMP outside their runs, ascending: [`SPECIAL`], and the
/// four-byte code of each [`SWAPPED`] character, which must be in a run, as its Private Use code
/// point. Checks that with them every scalar of the BMP from U+0080 on has exactly one code: none
/// twice, none both a two- and a four-byte code, none missing.
fn four_byte_exceptions(
    two_byte: &[u16],
    ranges: &[(u16, u16)],
    bmp_pointers: u32,
) -> Result<Vec<(u16, u16)>, String> {
    let mut seen = vec![false; 0x1_0000];
    for &value in two_byte {
        seen[usize::from(value)] = true;
    }
    let mut exceptions = Vec::new();
    for (at, &(pointer, code_point)) in ranges.iter().enumerate() {
        let end = ranges
            .get(at + 1)
            .map_or(bmp_pointers, |&(next, _)| u32::from(next));
        for p in u32::from(pointer)..end {
            let mut value = u32::from(code_point) + (p - u32::from(pointer));
            if p == SPECIAL.0 {
                if value != SPECIAL.1 {
                    return Err(format!("pointer {p}: its run gives U+{value:04X}"));
                }
                value = SPECIAL.2;
                exceptions.push((p, value));
            } else if let Some(&(_, _, private)) =
                SWAPPED.iter().find(|&&(_, swapped, _)| swapped == value)
            {
                value = private;
                exceptions.push((p, value));
            }
            if (0xD800..=0xDFFF).contains(&value) || value > 0xFFFF {
                return Err(format!("pointer {p}: U+{value:04X} is no BMP character"));
            }
            let slot = &mut seen[value as usize];
            if *slot {
                return Err(format!("U+{value:04X} has two codes"));
            }
            *slot = true;
        }
    }
    if exceptions.len() != SWAPPED.len() + 1 {
        return Err(format!(
            "{} pointers outside their runs, not {}; check the GB 18030-2022 swap",
            exceptions.len(),
            SWAPPED.len() + 1
        ));
    }
    if let Some(missing) = (0x80..0x1_0000_usize)
        .filter(|c| !(0xD800..=0xDFFF).contains(c))
        .find(|&c| !seen[c])
    {
        return Err(format!("U+{missing:04X} has no code"));
    }
    exceptions
        .into_iter()
        .map(|(pointer, code_point)| {
            Some((
                u16::try_from(pointer).ok()?,
                u16::try_from(code_point).ok()?,
            ))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "an exception beyond 16 bits".into())
}

#[cfg(test)]
mod tests {
    use super::{ranges_bmp, two_byte};

    #[test]
    fn the_ranges_need_their_first_and_last_lines() {
        assert!(ranges_bmp("0\t0x0080\n36\t0x00A5\n189000\t0x10000\n").is_ok());
        assert!(ranges_bmp("0\t0x0080\n36\t0x00A5\n").is_err(), "no U+10000");
        assert!(ranges_bmp("1\t0x0080\n189000\t0x10000\n").is_err());
        assert!(
            ranges_bmp("0\t0x0080\n36\t0x0090\n189000\t0x10000\n").is_err(),
            "overlapping runs"
        );
        let (ranges, bmp) = ranges_bmp("0\t0x0080\n36\t0xFFE6\n189000\t0x10000\n").unwrap();
        assert_eq!(ranges, [(0, 0x80), (36, 0xFFE6)]);
        assert_eq!(bmp, 36 + 26);
    }

    #[test]
    fn the_two_byte_table_needs_every_pointer() {
        assert!(two_byte("0\t0x4E02\n").is_err());
    }
}
