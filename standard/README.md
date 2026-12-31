# Vendored DICOM standard sources

The DocBook XML sources of the DICOM standard that our tables are **generated** from, and the parts
the code cites without generating anything from them (PS3.8, PS3.10, PS3.18). One edition
is vendored at a time, under `standard/<edition>/`; bumping the edition is a deliberate, reviewed
change ([below](#fetching-an-edition)), under the policy of
[ADR 0004](../docs/decisions/0004-standard-editions.md).

| Edition | File | Source |
|---------|------|--------|
| 2026e | `part03.xml` (PS3.3 Information Object Definitions) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part03/part03.xml` (fetched 2026-12-12) |
| 2026e | `part04.xml` (PS3.4 Service Class Specifications) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part04/part04.xml` (fetched 2026-12-12) |
| 2026e | `part05.xml` (PS3.5 Data Structures and Encoding; §8.2, the pixel data tables) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part05/part05.xml` (fetched 2026-12-12) |
| 2026e | `part06.xml` (PS3.6 Data Dictionary) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part06/part06.xml` (fetched 2026-12-12) |
| 2026e | `part07.xml` (PS3.7 Message Exchange; Annex E, the command elements) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part07/part07.xml` (fetched 2026-12-15) |
| 2026e | `part08.xml` (PS3.8 Network Communication Support for Message Exchange) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part08/part08.xml` (fetched 2026-12-15) |
| 2026e | `part10.xml` (PS3.10 Media Storage and File Format; §7.1, the File Meta Information) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part10/part10.xml` (fetched 2026-12-12) |
| 2026e | `part15.xml` (PS3.15 Security and System Management Profiles; Annex E, de-identification) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part15/part15.xml` (fetched 2026-12-12) |
| 2026e | `part16.xml` (PS3.16 Content Mapping Resource; the context groups, CID 7050) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part16/part16.xml` (fetched 2026-12-12) |
| 2026e | `part18.xml` (PS3.18 Web Services; Annex F, the DICOM JSON Model) | `https://dicom.nema.org/medical/dicom/current/source/docbook/part18/part18.xml` (fetched 2026-12-12) |

Integrity: `sha256sum -c standard/<edition>/SHA256SUMS` (run in CI). `.gitattributes` marks the
vendored files `-text`, so that git never converts their line endings.

A new edition is noticed by `.github/workflows/edition.yml`: monthly, and on demand, it compares
the edition that `https://dicom.nema.org/medical/dicom/current/` serves with
`dcmkit::dictionary::EDITION`, and opens the issue "Bump the standard to <edition>" if the former is
newer and no issue of that title exists. `.github/scripts/check-edition.sh --dry-run` shows locally
what it would do.

## Fetching an edition
    mkdir -p target/old && cp -r standard/<vendored> target/old/   # the edition vendored now
    cargo xtask standard fetch <new>
    cargo xtask standard diff target/old/<vendored> standard/<new> > target/standard-diff.md
    cargo xtask codegen                     # then review the table diff
    cargo xtask lint-citations              # fix the citations the edition moved

`<vendored>` is the edition under `standard/` now and `<new>` the one to bump to: for example,
`2026e` and `2027a`.

`standard fetch` downloads every part listed above with the system `curl` (some 100 MB), from the
edition's own folder, `https://dicom.nema.org/medical/dicom/<edition>/`. NEMA serves the newest
edition only under `/medical/dicom/current/`, until a newer one is out: where the numbered folder
answers 404, and only then, the part is taken from there. Either way, a file is accepted only if
its subtitle names the part and the requested edition (`codegen` checks the same of every
vendored part). It then writes `SHA256SUMS` and the source and date in the table above (a row
whose file is unchanged is kept), and replaces the vendored edition. If anything fails,
`standard/` stays as it was. A part that is new to the list is added in
`xtask/src/standard/fetch.rs`, with a row in the table.

`standard fetch` replaces the vendored edition, so the old one is copied aside first, into a
directory named for its edition. `standard diff <old-dir> <new-dir>` reads both with the
generators of `codegen` and prints, as Markdown, what changed in the tables they read: the data
elements and Table 9-1, the VRs, the command elements of PS3.7, the UIDs, the IODs, modules,
attributes with their Types and conditions, the SOP Classes, the Value Types, the context groups
and the tables of PS3.15 Annex E. Each table lists the rows added, removed, retired and changed,
with old → new, or says it is unchanged. It starts with the likely behavior changes (a new VR or
transfer syntax, a removed row, a changed VR or VM, a changed module usage, Type, condition or value
list, a SOP Class of another IOD, a changed Annex E action), each of which gets its own issue ([ADR
0004](../docs/decisions/0004-standard-editions.md), point 4). The summary is the review text of the
bump PR; the generated-code diff is the proof behind it. An edition the generators cannot read is an
error, and the generators change first. An old directory copied from before PS3.7 was vendored
(#283) has no `part07.xml`: the report then says that the command elements were not compared, and
compares the rest.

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
  from `index-gb18030.txt`, and the four-byte codes of GB18030 in the BMP from
  `index-gb18030-ranges.txt`. The generated mapping is GB 18030-2022's, one code per character:
  the indexes with two kinds of explicit, checked overrides in `xtask/src/gb18030.rs` (owner
  decision on #167, 2026-11-12):
  - 0xA3A0 is U+E5E5 (Private Use), as GB 18030 has it, not the index's U+3000, a web
    compatibility choice that would map IDEOGRAPHIC SPACE twice.
  - The 18 characters GB 18030-2022 gave two-byte codes (0xA6D9 U+FE10 … 0xFEA0 U+9FBB, as the
    index has them) still have their GB 18030-2005 four-byte codes in the ranges. GB 18030-2022,
    as ICU 73 and later map it, gives those four-byte codes the Private Use code points the
    two-byte codes had under 2005 (0x84318236 is U+E78D), and so do the tables.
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
into source code under the BSD 3-Clause License instead, so the generated tables in
`crates/dcmkit/src/object/generated/multibyte_tables.rs` and `gb18030_tables.rs` are BSD-3-Clause,
a license CLAUDE.md allows. The CC BY 4.0 files themselves are vendored data, not a dependency, as
the DICOM XML is (owner decision on #41, 2026-11-12).

## What is generated from it
- `crates/dcmkit/src/dictionary/generated/data_elements.rs` — PS3.6 Tables 6-1 (data elements),
  7-1 (File Meta elements), 8-1 (directory structuring elements), 9-1 (Dynamic RTP Payload
  elements); PS3.7 Tables E.1-1 (command fields) and E.2-1 (retired command fields): the command
  elements, group 0000.
- `crates/dcmkit/src/dictionary/generated/tags.rs` — one `Tag` constant per keyword
  (`tags::PATIENT_NAME`).
- `crates/dcmkit/src/dictionary/generated/uid_registry.rs` — PS3.6 Table A-1 (UID values: transfer
  syntaxes, SOP Classes, well-known instances, …).
- `crates/dcmkit/src/dictionary/generated/uids.rs` — one `&str` constant per UID keyword
  (`uids::EXPLICIT_VR_LITTLE_ENDIAN`).
- `crates/dcmkit/src/object/generated/charset_tables.rs` — one `[u16; 256]` byte-to-code-point
  table per single-byte repertoire, from `standard/unicode-mappings/`.
- `crates/dcmkit/src/object/generated/multibyte_tables.rs` — one `[u16; 8836]` (94 × 94)
  table per multi-byte set of ISO 2022 code extensions (JIS X 0208, JIS X 0212, KS X 1001,
  GB 2312), from `standard/unicode-mappings/` and `standard/whatwg-encoding/`.
- `crates/dcmkit/src/object/generated/gb18030_tables.rs` — the two-byte codes of GB18030 and GBK
  (`[u16; 23940]`), and the runs of GB18030's four-byte codes in the BMP with the 19 pointers
  outside them, from `standard/whatwg-encoding/`.
- `crates/dcmkit/src/iod/generated/iod_tables.rs` — from PS3.3: the module table of every IOD of
  Annex A and of the Basic Directory IOD (§F.3), with each module's Information Entity and usage
  (M, C with its condition, U); the attribute table of each module those tables reference (Annex
  C, Annex F) and of each macro an attribute table includes (Section 10, Annex C, …), with each
  attribute's tag, type (1, 1C, 2, 2C, 3), the condition of a 1C/2C attribute, and the nesting of
  sequence items. From PS3.4: Tables B.5-1, GG.3-1 and I.4-1 (Storage, Non-Patient Object Storage
  and Media Storage Directory Storage), SOP Class UID → IOD.
- `crates/dcmkit/src/iod/generated/UNPARSED.md` — every IOD table, module, row and SOP Class of
  those that the generator could not read cleanly, with what it did instead: generated beside the
  tables, so that nothing is dropped silently.
- `crates/dcmkit/src/deid/generated/profile_tables.rs` — from PS3.15: Table E.1-1 (Application
  Level Confidentiality Profile Attributes), each row's attribute name, tag (one tag, a repeating
  group, or the private attributes), Retd. and In Std. Comp. IOD flags, and the action code
  (PS3.15 Table E.1-1a) of the Basic Profile and of each option column that has one.
- `crates/dcmkit/src/deid/generated/UNPARSED.md` — every row of Table E.1-1 that the generator
  could not read cleanly, or that does not match the dictionary (a tag it does not name, a name
  or retired flag that differs), with what it did instead.
- `crates/dcmkit/src/dictionary/generated/context_groups.rs` — from PS3.16 Annex B: the context
  groups the library uses (listed in `xtask/src/cid.rs`; CID 7050, De-identification Method),
  each with its keyword, name, UID, type, version, and codes (Coding Scheme Designator, Code
  Value, Code Meaning).
- `crates/dcmkit/src/dictionary/generated/UNPARSED.md` — every row of those context groups that
  the generator left out (such as a row that includes another group), with the reason.
- `crates/dcmkit/src/dictionary/generated/pixel_data_tables.rs` — from the tables of PS3.5 §8.2 per
  codec (Tables 8.2.1-1, 8.2.1-2, 8.2.2-1, 8.2.3-1, 8.2.4-1, 8.2.14-1 and 8.2.15-1): the Photometric
  Interpretations each compressed transfer syntax they name allows.

Regenerate with `cargo xtask codegen`; CI runs `cargo xtask codegen --check` to prove the
checked-in output is current.

## Copyright
The DICOM Standard is copyright NEMA (National Electrical Manufacturers Association) and is
published free of charge at <https://www.dicomstandard.org/>. The XML is vendored unmodified for
reproducible builds; the generated Rust tables contain the standard's factual registry data (tags,
keywords, VRs, VMs, UIDs; of PS3.7, the command elements without their descriptions), the
structure of its IOD, module and macro tables, with their conditions quoted, and the rows of its
de-identification tables (PS3.15 Table E.1-1: attribute names, tags and action codes), and the codes
of the context groups of PS3.16 the library uses. This directory is not a Cargo dependency and is
not subject to `cargo deny`.
