# Vendored DICOM standard sources

The DocBook XML sources of the DICOM standard that our tables are **generated** from, and the parts
the code cites without generating anything from them (PS3.5, PS3.18). One edition
is vendored at a time, under `standard/<edition>/`; bumping the edition is a deliberate, reviewed
change (replace the files, update `SHA256SUMS`, run `cargo xtask codegen`, review the table diff).

| Edition | File | Source |
|---------|------|--------|
| 2026c | `part05.xml` (PS3.5 Data Structures and Encoding) | `https://dicom.nema.org/medical/dicom/2026c/source/docbook/part05/part05.xml` (fetched 2026-11-11) |
| 2026c | `part06.xml` (PS3.6 Data Dictionary) | `https://dicom.nema.org/medical/dicom/2026c/source/docbook/part06/part06.xml` (fetched 2026-09-15 from `/current/`) |
| 2026c | `part18.xml` (PS3.18 Web Services; Annex F, the DICOM JSON Model) | `https://dicom.nema.org/medical/dicom/2026c/source/docbook/part18/part18.xml` (fetched 2026-11-04) |

Integrity: `sha256sum -c standard/<edition>/SHA256SUMS` (run in CI).

## Unicode mapping files (`standard/unicode-mappings/`)
Not the DICOM standard, but the same idea: the Unicode Consortium's byte-to-code-point mapping
tables for the repertoires that Specific Character Set (0008,0005) can name: the single-byte ones
(PS3.3 §C.12.1.1.2 Tables C.12-2 and C.12-3) and the multi-byte ones of ISO 2022 code extensions
(Table C.12-4), from `https://www.unicode.org/Public/MAPPINGS/` (fetched 2026-09-20; the JIS X
0208, JIS X 0212 and KS X 1001 files 2026-11-12).

| File | Repertoire | Defined term |
|------|------------|--------------|
| `8859-1.TXT` … `8859-9.TXT`, `8859-15.TXT` | ISO 8859-1 … -9, -15 | `ISO_IR 100`, `101`, `109`, `110`, `144`, `127`, `126`, `138`, `148`, `203` |
| `8859-11.TXT` | ISO 8859-11 (TIS 620-2533 plus NBSP) | `ISO_IR 166` |
| `JIS0201.TXT` (`OBSOLETE/EASTASIA/JIS/`) | JIS X 0201 romaji + katakana | `ISO_IR 13` |
| `JIS0208.TXT` (`OBSOLETE/EASTASIA/JIS/`) | JIS X 0208 (ISO-IR 87), its second column | `ISO 2022 IR 87` |
| `JIS0212.TXT` (`OBSOLETE/EASTASIA/JIS/`) | JIS X 0212 (ISO-IR 159) | `ISO 2022 IR 159` |
| `KSX1001.TXT` (`OBSOLETE/EASTASIA/KSC/`) | KS X 1001 (ISO-IR 149) | `ISO 2022 IR 149` |

They describe the *current* editions of each standard, which are supersets of the ISO-IR
registrations DICOM cites (e.g. ISO 8859-7:2003 adds `€`, `₯`, `ͺ` to ISO-IR 126); the extra code
points only affect bytes that would otherwise be decoding errors. Same integrity check
(`SHA256SUMS`). The files are © Unicode, Inc., under the Unicode License v3 (`Unicode-3.0`, which
`deny.toml` allows), as the Unicode Terms of Use state for every data file under
`https://www.unicode.org/Public/`.
One mapping is changed in generation: `JIS0208.TXT` maps 0x2140 to U+005C REVERSE SOLIDUS, the
table has U+FF3C FULLWIDTH REVERSE SOLIDUS (as iconv does), so that decoded kanji text never holds
the value delimiter.

## WHATWG Encoding Standard indexes (`standard/whatwg-encoding/`)
The indexes of the WHATWG Encoding Standard's gb18030 encoding, for the Chinese character sets:

- GB18030 and GBK (`GB18030`, `GBK`; PS3.5 §6.1.2.5.4): the two-byte codes, which both share,
  in `index-gb18030.txt`, and the four-byte codes of GB18030 in the BMP in
  `index-gb18030-ranges.txt`.
- GB 2312 (ISO-IR 58, `ISO 2022 IR 58`), for which Unicode no longer publishes a table: only the
  positions of GB 2312's own 7445 characters in `index-gb18030.txt` (rows 1–9 and 16–87 of its
  94 × 94 table, as laid out in `xtask/src/multibyte.rs`).

| File | Source |
|------|--------|
| `index-gb18030.txt` | `https://encoding.spec.whatwg.org/index-gb18030.txt` (fetched 2026-11-12; its header: Identifier ff1c9a92…, Date 2024-09-18) |
| `index-gb18030-ranges.txt` | `https://encoding.spec.whatwg.org/index-gb18030-ranges.txt` (fetched 2026-11-12; its header: Identifier f963aaa1…, Date 2024-09-18) |

Same integrity check (`SHA256SUMS`). The files are from the
[Encoding Standard](https://encoding.spec.whatwg.org/), © WHATWG (Apple, Google, Mozilla,
Microsoft), licensed under a [Creative Commons Attribution 4.0 International
License](https://creativecommons.org/licenses/by/4.0/); they are vendored unmodified, and the
generated tables are derived from them. The standard licenses the portions of it incorporated
into source code under the BSD 3-Clause License instead, so the generated table in
`crates/dicom-object/src/generated/multibyte_tables.rs` is BSD-3-Clause, a license CLAUDE.md
allows. The CC BY 4.0 files themselves are vendored data, not a dependency, as the DICOM XML is
(owner decision on #41, 2026-11-12).

## What is generated from it
- `crates/dicom-dictionary/src/generated/data_elements.rs` — PS3.6 Tables 6-1 (data elements),
  7-1 (File Meta elements), 8-1 (directory structuring elements).
- `crates/dicom-dictionary/src/generated/tags.rs` — one `Tag` constant per keyword
  (`tags::PATIENT_NAME`).
- `crates/dicom-dictionary/src/generated/uid_registry.rs` — PS3.6 Table A-1 (UID values: transfer
  syntaxes, SOP Classes, well-known instances, …).
- `crates/dicom-dictionary/src/generated/uids.rs` — one `&str` constant per UID keyword
  (`uids::EXPLICIT_VR_LITTLE_ENDIAN`).
- `crates/dicom-object/src/generated/charset_tables.rs` — one `[u16; 256]` byte-to-code-point
  table per single-byte repertoire, from `standard/unicode-mappings/`.
- `crates/dicom-object/src/generated/multibyte_tables.rs` — one `[u16; 8836]` (94 × 94)
  table per multi-byte set of ISO 2022 code extensions (JIS X 0208, JIS X 0212, KS X 1001,
  GB 2312), from `standard/unicode-mappings/` and `standard/whatwg-encoding/`.

Regenerate with `cargo xtask codegen`; CI runs `cargo xtask codegen --check` to prove the
checked-in output is current.

## Copyright
The DICOM Standard is copyright NEMA (National Electrical Manufacturers Association) and is
published free of charge at <https://www.dicomstandard.org/>. The XML is vendored unmodified for
reproducible builds; the generated Rust tables contain the standard's factual registry data (tags,
keywords, VRs, VMs, UIDs). This directory is not a Cargo dependency and is not subject to
`cargo deny`.
