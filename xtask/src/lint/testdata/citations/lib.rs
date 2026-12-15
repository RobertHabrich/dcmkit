//! The fixture of the citation lint (`xtask/src/lint/citations.rs`).
//! PS3.5 §7.1, PS3.5 Annex A and PS3.5 Table 7.1-1 exist,
//! and so does PS3.6 §6, by its `xml:id` alone, but
//! PS3.5 §7.9 does not.
/// PS3.5 §A.1 exists, and
/// PS3.5
/// Table 7.1-9 does not (wrapped).
/// PS3.5 2026c §7.1 is of the vendored edition;
/// PS3.5 2026b §7.1 is not.
/// PS3.7 §9.1 is of a part not vendored, PS3.5-2004 §7.6 of a past edition.
/// PS3.5: §7.99, after a colon, does not exist.
/// PS3.5 §3.1, a section of the definitions, exists, and
/// PS3.5 §3.2 does not.
pub fn f() {}
