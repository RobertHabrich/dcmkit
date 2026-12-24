//! Decoding tables of the multi-byte character sets that ISO 2022 code extensions designate in
//! DICOM (PS3.3 §C.12.1.1.2 Table C.12-4), for `dcmkit::object`.
//!
//! Each is a 94 × 94 code table: the two bytes of a character, with the high bit cleared, are in
//! 0x21–0x7E (PS3.5 §6.1.2.5; ISO/IEC 2022). One `[u16; 8836]` table per set maps
//! `(first - 0x21) * 94 + (second - 0x21)` to the code point, or `UNMAPPED`.
//!
//! - ISO-IR 87, JIS X 0208: `standard/unicode-mappings/JIS0208.TXT` (its second column). The file
//!   maps 0x2140 to U+005C REVERSE SOLIDUS; the table has U+FF3C FULLWIDTH REVERSE SOLIDUS there
//!   instead, as iconv does, so that a decoded kanji value never holds the value delimiter of
//!   PS3.5 §6.1.2.3 and encodes back to the same bytes. Every other mapping is the file's (e.g.
//!   0x2141 → U+301C WAVE DASH).
//! - ISO-IR 159, JIS X 0212: `standard/unicode-mappings/JIS0212.TXT`.
//! - ISO-IR 149, KS X 1001: `standard/unicode-mappings/KSX1001.TXT`.
//! - ISO-IR 58, GB 2312: the GB 2312 positions of the WHATWG Encoding Standard's
//!   `standard/whatwg-encoding/index-gb18030.txt` (Unicode no longer publishes a GB 2312 table).
//!   GBK and GB18030 fill in further positions of the same region (lead and trail bytes
//!   0xA1–0xFE), with characters GB 2312 lacks and with Private Use code points; those are left
//!   out by the layout of GB 2312 itself, [`GB2312_ROWS`], which holds 7445 characters.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

/// The sentinel for a position the set does not define, as in the single-byte tables.
const UNMAPPED: u16 = 0xFFFF;

/// Rows and columns of a 94 × 94 code table.
const SIZE: usize = 94;

/// Positions in a table.
const CELLS: usize = SIZE * SIZE;

/// How many tables are generated.
pub(crate) const TABLE_COUNT: usize = 4;

/// The characters GB 2312-80 defines: per row (1–94), the column ranges (1–94) that hold
/// characters. Rows 1–9 are symbols and non-Chinese scripts, 16–55 the 3755 level-1 hanzi (row 55
/// ends at column 89), 56–87 the 3008 level-2 hanzi.
const GB2312_ROWS: &[(usize, &[(usize, usize)])] = &[
    // General symbols.
    (1, &[(1, 94)]),
    // Numerals: 1.–20., (1)–(20), ①–⑩, ㈠–㈩, Ⅰ–Ⅻ.
    (2, &[(17, 66), (69, 78), (81, 92)]),
    // Full-width ASCII.
    (3, &[(1, 94)]),
    // Hiragana.
    (4, &[(1, 83)]),
    // Katakana.
    (5, &[(1, 86)]),
    // Greek, upper and lower case.
    (6, &[(1, 24), (33, 56)]),
    // Cyrillic, upper and lower case.
    (7, &[(1, 33), (49, 81)]),
    // Pinyin letters with tone marks, then bopomofo.
    (8, &[(1, 26), (37, 73)]),
    // Box drawing.
    (9, &[(4, 79)]),
];

/// GB 2312's character count.
const GB2312_COUNT: usize = 7445;

/// Renders the generated module from the files under `standard`.
pub(crate) fn render(standard: &Path) -> Result<String, String> {
    let unicode = standard.join("unicode-mappings");
    let read = |path: &Path| -> Result<String, String> {
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // Comments may hold non-ASCII text; only the mapping lines matter, and they are ASCII.
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let jis0208_path = unicode.join("JIS0208.TXT");
    let mut jis0208 = parse_94x94(&read(&jis0208_path)?, 1)
        .map_err(|e| format!("{}: {e}", jis0208_path.display()))?;
    // 0x2140: U+005C in the file, U+FF3C here (see the module documentation).
    let backslash = cell(0x21, 0x40);
    if jis0208[backslash] != 0x005C {
        return Err(format!(
            "{}: 0x2140 is not U+005C; check the substitution",
            jis0208_path.display()
        ));
    }
    jis0208[backslash] = 0xFF3C;
    let jis0212_path = unicode.join("JIS0212.TXT");
    let jis0212 = parse_94x94(&read(&jis0212_path)?, 0)
        .map_err(|e| format!("{}: {e}", jis0212_path.display()))?;
    let ksx1001_path = unicode.join("KSX1001.TXT");
    let ksx1001 = parse_94x94(&read(&ksx1001_path)?, 0)
        .map_err(|e| format!("{}: {e}", ksx1001_path.display()))?;
    let gb_path = standard.join("whatwg-encoding").join("index-gb18030.txt");
    let gb2312 = gb2312(&read(&gb_path)?).map_err(|e| format!("{}: {e}", gb_path.display()))?;

    // Constant, defined term, description (source).
    let tables: [(&str, &str, &str, &[u16; CELLS]); TABLE_COUNT] = [
        (
            "JIS_X_0208",
            "ISO 2022 IR 87",
            "JIS X 0208, kanji, hiragana and katakana (`JIS0208.TXT`, 0x2140 as U+FF3C)",
            &jis0208,
        ),
        (
            "JIS_X_0212",
            "ISO 2022 IR 159",
            "JIS X 0212, supplementary kanji (`JIS0212.TXT`)",
            &jis0212,
        ),
        (
            "KS_X_1001",
            "ISO 2022 IR 149",
            "KS X 1001, Hangul and Hanja (`KSX1001.TXT`)",
            &ksx1001,
        ),
        (
            "GB_2312",
            "ISO 2022 IR 58",
            "GB 2312, simplified Chinese (the GB 2312 positions of `index-gb18030.txt`)",
            &gb2312,
        ),
    ];
    let mut out = String::from(
        "// @generated by `cargo xtask codegen` from standard/unicode-mappings/{JIS0208,JIS0212,\n\
         // KSX1001}.TXT (Unicode, Inc. mapping tables, LICENSE-UNICODE) and standard/whatwg-encoding/\n\
         // index-gb18030.txt (WHATWG Encoding Standard; what is in source code is under BSD-3-Clause,\n\
         // LICENSE-WHATWG). Do not edit; regenerate instead.\n\
         //\n\
         // One table per multi-byte set of ISO 2022 code extensions: the position\n\
         // (first - 0x21) * 94 + (second - 0x21) of a two-byte character, its bytes with the high\n\
         // bit cleared, to its code point; `UNMAPPED` where the set defines nothing. One line per\n\
         // row of the code table. JIS X 0208 0x2140 is U+FF3C, not the file's U+005C.\n\
         \n\
         use super::charset_tables::UNMAPPED;\n",
    );
    for (name, term, description, table) in tables {
        let defined = table.iter().filter(|&&c| c != UNMAPPED).count();
        let _ = write!(
            out,
            "\n/// `{term}` — {description}: {defined} characters.\n\
             #[rustfmt::skip]\n\
             pub(in crate::object) static {name}: [u16; {CELLS}] = [\n"
        );
        for row in table.chunks(SIZE) {
            out.push_str("   ");
            for value in row {
                if *value == UNMAPPED {
                    out.push_str(" UNMAPPED,");
                } else {
                    let _ = write!(out, " 0x{value:04X},");
                }
            }
            out.push('\n');
        }
        out.push_str("];\n");
    }
    Ok(out)
}

/// The position of the character with the bytes `first`, `second` (each 0x21–0x7E).
const fn cell(first: usize, second: usize) -> usize {
    (first - 0x21) * SIZE + (second - 0x21)
}

/// Parses a Unicode mapping file of a 94 × 94 set: `#` comments, and lines whose whitespace-
/// separated column `column` is the code (`0x2121`) and the next the code point.
fn parse_94x94(text: &str, column: usize) -> Result<Box<[u16; CELLS]>, String> {
    let mut table = Box::new([UNMAPPED; CELLS]);
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let context = |what: &str| format!("line {}: {what}", number + 1);
        let fields: Vec<&str> = line.split_whitespace().collect();
        let code = fields
            .get(column)
            .and_then(|field| parse_hex(field))
            .ok_or_else(|| context("bad code"))?;
        let code_point = fields
            .get(column + 1)
            .and_then(|field| parse_hex(field))
            .ok_or_else(|| context("bad code point"))?;
        let (first, second) = ((code >> 8) as usize, (code & 0xFF) as usize);
        if code > 0xFFFF || !(0x21..=0x7E).contains(&first) || !(0x21..=0x7E).contains(&second) {
            return Err(context("code outside the 94 x 94 table"));
        }
        store(&mut table, cell(first, second), code_point).map_err(|e| context(&e))?;
    }
    check_unique(&table)?;
    Ok(table)
}

/// Pointers of the two-byte region of the WHATWG `index-gb18030.txt`: lead bytes 0x81–0xFE,
/// 190 trail bytes each (0x40–0x7E, 0x80–0xFE).
pub(crate) const GB18030_POINTERS: usize = 126 * 190;

/// Parses the WHATWG `index-gb18030.txt`: `pointer<TAB>0xXXXX<TAB>...` lines, `#` comments. A
/// pointer is `(lead - 0x81) * 190 + (trail - offset)`, with `offset` 0x40 below trail byte 0x7F
/// and 0x41 from 0x80 (WHATWG Encoding Standard §11.1.1, gb18030 decoder).
pub(crate) fn parse_gb18030_index(text: &str) -> Result<Vec<Option<u32>>, String> {
    let mut index = vec![None; GB18030_POINTERS];
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let context = |what: &str| format!("line {}: {what}", number + 1);
        let mut fields = line.split_whitespace();
        let pointer: usize = fields
            .next()
            .and_then(|field| field.parse().ok())
            .ok_or_else(|| context("bad pointer"))?;
        let code_point = fields
            .next()
            .and_then(parse_hex)
            .ok_or_else(|| context("bad code point"))?;
        let slot = index
            .get_mut(pointer)
            .ok_or_else(|| context("pointer out of range"))?;
        if slot.replace(code_point).is_some() {
            return Err(context("pointer listed twice"));
        }
    }
    Ok(index)
}

/// The GB 2312 table from the WHATWG `index-gb18030.txt` (see [`parse_gb18030_index`]).
fn gb2312(text: &str) -> Result<Box<[u16; CELLS]>, String> {
    let index = parse_gb18030_index(text)?;
    let mut table = Box::new([UNMAPPED; CELLS]);
    let rows = GB2312_ROWS
        .iter()
        .copied()
        .chain((16..=55).map(|row| {
            (
                row,
                if row == 55 {
                    &[(1, 89)][..]
                } else {
                    &[(1, 94)][..]
                },
            )
        }))
        .chain((56..=87).map(|row| (row, &[(1, 94)][..])));
    let mut count = 0;
    for (row, columns) in rows {
        for &(first, last) in columns {
            for column in first..=last {
                // GB 2312 row r, column c is the EUC bytes 0xA0 + r, 0xA0 + c.
                let (lead, trail) = (0xA0 + row, 0xA0 + column);
                let pointer = (lead - 0x81) * 190 + (trail - 0x41);
                let code_point =
                    index.get(pointer).copied().flatten().ok_or_else(|| {
                        format!("GB 2312 {lead:02X}{trail:02X} is not in the index")
                    })?;
                if (0xE000..=0xF8FF).contains(&code_point) {
                    return Err(format!(
                        "GB 2312 {lead:02X}{trail:02X} maps to the Private Use U+{code_point:04X}"
                    ));
                }
                store(&mut table, cell(0x20 + row, 0x20 + column), code_point)?;
                count += 1;
            }
        }
    }
    if count != GB2312_COUNT {
        return Err(format!(
            "GB 2312 has {GB2312_COUNT} characters, the layout gives {count}"
        ));
    }
    check_unique(&table)?;
    Ok(table)
}

/// Stores `code_point` at `cell`, which must be free; it must be a BMP character other than the
/// sentinel, a control and SPACE (which is SPACE in every G0 set, PS3.5 Annex H).
fn store(table: &mut [u16; CELLS], cell: usize, code_point: u32) -> Result<(), String> {
    let value = u16::try_from(code_point)
        .ok()
        .filter(|&value| value != UNMAPPED)
        .filter(|_| char::from_u32(code_point).is_some_and(|c| !c.is_control() && c != ' '))
        .ok_or_else(|| format!("U+{code_point:04X} is not a graphic BMP character"))?;
    if table[cell] != UNMAPPED {
        return Err(format!("position {cell} mapped twice"));
    }
    table[cell] = value;
    Ok(())
}

/// No two positions of a table map to the same code point, so encoding is the exact inverse.
fn check_unique(table: &[u16; CELLS]) -> Result<(), String> {
    let mut seen = vec![false; 0x1_0000];
    for &value in table.iter().filter(|&&value| value != UNMAPPED) {
        let slot = &mut seen[usize::from(value)];
        if *slot {
            return Err(format!("U+{value:04X} is mapped twice"));
        }
        *slot = true;
    }
    Ok(())
}

pub(crate) fn parse_hex(field: &str) -> Option<u32> {
    u32::from_str_radix(field.trim().strip_prefix("0x")?, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::{CELLS, UNMAPPED, cell, gb2312, parse_94x94};

    #[test]
    fn parses_either_column_layout() {
        let three = "# comment\n0x8140\t0x2121\t0x3000\t# IDEOGRAPHIC SPACE\n";
        let table = parse_94x94(three, 1).unwrap();
        assert_eq!(table[cell(0x21, 0x21)], 0x3000);
        let two = "0x2122  0x3001  # IDEOGRAPHIC COMMA\n";
        let table = parse_94x94(two, 0).unwrap();
        assert_eq!(table[cell(0x21, 0x22)], 0x3001);
        assert_eq!(table[cell(0x21, 0x21)], UNMAPPED);
        assert_eq!(table.len(), CELLS);
    }

    #[test]
    fn rejects_what_is_no_94x94_mapping() {
        assert!(
            parse_94x94("0x2021\t0x3000\n", 0).is_err(),
            "first byte 0x20"
        );
        assert!(
            parse_94x94("0x217F\t0x3000\n", 0).is_err(),
            "second byte 0x7F"
        );
        assert!(
            parse_94x94("0x2121\t0x3000\n0x2121\t0x3001\n", 0).is_err(),
            "twice"
        );
        assert!(
            parse_94x94("0x2121\t0x3000\n0x2122\t0x3000\n", 0).is_err(),
            "same code point"
        );
        assert!(
            parse_94x94("0x2121\t0x10000\n", 0).is_err(),
            "beyond the BMP"
        );
        assert!(parse_94x94("0x2121\t0x000A\n", 0).is_err(), "a control");
    }

    #[test]
    fn gb2312_needs_every_position_of_its_layout() {
        assert!(gb2312("0\t0x4E02\n").is_err());
    }
}
