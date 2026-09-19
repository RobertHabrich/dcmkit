# Vendored DICOM standard sources

The DocBook XML sources of the DICOM standard that our tables are **generated** from. One edition
is vendored at a time, under `standard/<edition>/`; bumping the edition is a deliberate, reviewed
change (replace the files, update `SHA256SUMS`, run `cargo xtask codegen`, review the table diff).

| Edition | File | Source |
|---------|------|--------|
| 2026c | `part06.xml` (PS3.6 Data Dictionary) | `https://dicom.nema.org/medical/dicom/2026c/source/docbook/part06/part06.xml` (fetched 2026-09-15 from `/current/`) |

Integrity: `sha256sum -c standard/<edition>/SHA256SUMS` (run in CI).

## What is generated from it
- `crates/dicom-dictionary/src/generated/data_elements.rs` — PS3.6 Tables 6-1 (data elements),
  7-1 (File Meta elements), 8-1 (directory structuring elements).
- `crates/dicom-dictionary/src/generated/tags.rs` — one `Tag` constant per keyword
  (`tags::PATIENT_NAME`).
- `crates/dicom-dictionary/src/generated/uid_registry.rs` — PS3.6 Table A-1 (UID values: transfer
  syntaxes, SOP Classes, well-known instances, …).
- `crates/dicom-dictionary/src/generated/uids.rs` — one `&str` constant per UID keyword
  (`uids::EXPLICIT_VR_LITTLE_ENDIAN`).

Regenerate with `cargo xtask codegen`; CI runs `cargo xtask codegen --check` to prove the
checked-in output is current.

## Copyright
The DICOM Standard is copyright NEMA (National Electrical Manufacturers Association) and is
published free of charge at <https://www.dicomstandard.org/>. The XML is vendored unmodified for
reproducible builds; the generated Rust tables contain the standard's factual registry data (tags,
keywords, VRs, VMs, UIDs). This directory is not a Cargo dependency and is not subject to
`cargo deny`.
