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
tables for the single-byte repertoires that Specific Character Set (0008,0005) can name (PS3.3
§C.12.1.1.2 Table C.12-2), from `https://www.unicode.org/Public/MAPPINGS/` (fetched 2026-09-20).

| File | Repertoire | Defined term |
|------|------------|--------------|
| `8859-1.TXT` … `8859-9.TXT`, `8859-15.TXT` | ISO 8859-1 … -9, -15 | `ISO_IR 100`, `101`, `109`, `110`, `144`, `127`, `126`, `138`, `148`, `203` |
| `8859-11.TXT` | ISO 8859-11 (TIS 620-2533 plus NBSP) | `ISO_IR 166` |
| `JIS0201.TXT` (`OBSOLETE/EASTASIA/JIS/`) | JIS X 0201 romaji + katakana | `ISO_IR 13` |

They describe the *current* editions of each standard, which are supersets of the ISO-IR
registrations DICOM cites (e.g. ISO 8859-7:2003 adds `€`, `₯`, `ͺ` to ISO-IR 126); the extra code
points only affect bytes that would otherwise be decoding errors. Same integrity check
(`SHA256SUMS`). The files are © Unicode, Inc., under the Unicode data-files license (permissive).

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

Regenerate with `cargo xtask codegen`; CI runs `cargo xtask codegen --check` to prove the
checked-in output is current.

## Copyright
The DICOM Standard is copyright NEMA (National Electrical Manufacturers Association) and is
published free of charge at <https://www.dicomstandard.org/>. The XML is vendored unmodified for
reproducible builds; the generated Rust tables contain the standard's factual registry data (tags,
keywords, VRs, VMs, UIDs). This directory is not a Cargo dependency and is not subject to
`cargo deny`.
