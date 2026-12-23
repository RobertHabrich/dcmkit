//! Context groups of PS3.16 Annex B: the sets of coded concepts the standard defines for a coded
//! attribute, such as the codes of De-identification Method Code Sequence (0012,0064), CID 7050.
//!
//! The groups are **generated** from the vendored `DocBook` XML of PS3.16 of the pinned edition
//! ([`EDITION`](crate::dictionary::EDITION)) by `cargo xtask codegen`. Only the groups the library uses are
//! generated, each a static named by its keyword in `UPPER_SNAKE_CASE`
//! ([`DEIDENTIFICATION_METHOD`] for `DeidentificationMethod`). Rows the generator leaves out (a
//! row that includes another group, whose codes are not expanded) are listed in
//! `src/generated/UNPARSED.md` of this crate.
//!
//! # Examples
//! ```
//! use dcmkit::dictionary::cid::{self, ContextGroupType};
//!
//! let group = cid::get(7050).expect("generated");
//! assert_eq!(group.name, "De-identification Method");
//! assert_eq!(group.group_type, ContextGroupType::Extensible);
//! let code = group.code("DCM", "113100").expect("in CID 7050");
//! assert_eq!(code.meaning, "Basic Application Confidentiality Profile");
//! ```

// Every generated group's static, and `CONTEXT_GROUPS`, the crate's index of them.
pub use crate::dictionary::generated::context_groups::*;

/// A coded concept: a code of a context group, as the Basic Code Sequence Macro conveys it in an
/// item (PS3.3 §8.8, Table 8.8-1a).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Code {
    /// The Coding Scheme Designator (0008,0102), e.g. `"DCM"` (PS3.16 §8), without a version.
    pub scheme: &'static str,
    /// The Coding Scheme Version (0008,0103), e.g. `"2.0b"`, where the code needs one to be
    /// unambiguous (PS3.3 §8.2, Table 8.8-1a), as PS3.16 writes it in brackets after the
    /// designator: `NCDR [2.0b]` (PS3.16 §6.1). `None` for most codes.
    pub scheme_version: Option<&'static str>,
    /// The Code Value (0008,0100), e.g. `"113100"`.
    pub value: &'static str,
    /// The Code Meaning (0008,0104), e.g. `"Basic Application Confidentiality Profile"`.
    pub meaning: &'static str,
}

impl Code {
    /// A coded concept of the coding scheme designator `scheme`, the code value `value` and the
    /// code meaning `meaning`, as a table outside this module (such as PS3.15 Table E.3.4-1)
    /// lists it, without a coding scheme version ([`Code::with_scheme_version`] adds one).
    /// Nothing is checked: the three are kept as given.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::cid::{Code, DEIDENTIFICATION_METHOD};
    ///
    /// const BASIC: Code = Code::new("DCM", "113100", "Basic Application Confidentiality Profile");
    /// assert_eq!(BASIC.value, "113100");
    /// assert_eq!(DEIDENTIFICATION_METHOD.code("DCM", "113100"), Some(&BASIC));
    /// ```
    #[must_use]
    pub const fn new(scheme: &'static str, value: &'static str, meaning: &'static str) -> Code {
        Code {
            scheme,
            scheme_version: None,
            value,
            meaning,
        }
    }

    /// This code with the Coding Scheme Version (0008,0103) `version`, as PS3.16 writes
    /// `CSD [CSV]` (§6.1). Nothing is checked.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::cid::Code;
    ///
    /// // PS3.16 writes the code EV (15, NCDR [2.0b], "Admission DateTime").
    /// const ADMISSION: Code = Code::new("NCDR", "15", "Admission DateTime").with_scheme_version("2.0b");
    /// assert_eq!((ADMISSION.scheme, ADMISSION.scheme_version), ("NCDR", Some("2.0b")));
    /// assert_ne!(ADMISSION, Code::new("NCDR", "15", "Admission DateTime"));
    /// ```
    #[must_use]
    pub const fn with_scheme_version(self, version: &'static str) -> Code {
        Code {
            scheme_version: Some(version),
            ..self
        }
    }
}

/// Whether a context group may be extended: its "Type" in PS3.16 Annex B, defined in PS3.16 §3.1
/// (Extensible and Non-Extensible Context Group) and PS3.3 Table 5.6-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ContextGroupType {
    /// An application may extend the group with additional concepts.
    Extensible,
    /// An application shall not extend the group's defined set of concepts.
    NonExtensible,
}

/// A context group of PS3.16 Annex B (a "CID"): its identification and its codes, with the
/// fields of PS3.16 §7.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ContextGroup {
    /// The Context Group Identifier, the number of `CID 7050`.
    pub cid: u32,
    /// The keyword, e.g. `"DeidentificationMethod"`.
    pub keyword: &'static str,
    /// The name, the section's title, e.g. `"De-identification Method"`.
    pub name: &'static str,
    /// The UID of the value set, e.g. `"1.2.840.10008.6.1.925"` (PS3.6 Table A-3).
    pub uid: &'static str,
    /// Whether the group is extensible.
    pub group_type: ContextGroupType,
    /// The Context Group Version (0008,0106) as PS3.16 gives it, e.g. `"20170914"`.
    pub version: &'static str,
    /// The codes, in the standard's order.
    pub codes: &'static [Code],
}

impl ContextGroup {
    /// The code of this group with the coding scheme designator `scheme` and the code value
    /// `value`, compared exactly; `None` if the group does not list it.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::cid::DEIDENTIFICATION_METHOD;
    ///
    /// let code = DEIDENTIFICATION_METHOD.code("DCM", "113111").expect("listed");
    /// assert_eq!(code.meaning, "Retain Safe Private Option");
    /// assert!(DEIDENTIFICATION_METHOD.code("SCT", "113111").is_none());
    /// ```
    #[must_use]
    pub fn code(&self, scheme: &str, value: &str) -> Option<&'static Code> {
        self.codes
            .iter()
            .find(|code| code.scheme == scheme && code.value == value)
    }
}

/// The generated context group with the number `cid`, e.g. `7050`; `None` for a group the
/// library does not generate.
#[must_use]
pub fn get(cid: u32) -> Option<&'static ContextGroup> {
    CONTEXT_GROUPS
        .binary_search_by_key(&cid, |group| group.cid)
        .ok()
        .and_then(|i| CONTEXT_GROUPS.get(i).copied())
}

/// The generated context group with the keyword `keyword`, e.g. `"DeidentificationMethod"`.
#[must_use]
pub fn by_keyword(keyword: &str) -> Option<&'static ContextGroup> {
    CONTEXT_GROUPS
        .iter()
        .copied()
        .find(|group| group.keyword == keyword)
}

/// Every generated context group, by CID number ascending.
#[must_use]
pub fn context_groups() -> &'static [&'static ContextGroup] {
    &CONTEXT_GROUPS
}

#[cfg(test)]
mod tests {
    use super::{CONTEXT_GROUPS, ContextGroupType, DEIDENTIFICATION_METHOD, by_keyword, get};

    #[test]
    fn the_groups_are_sorted_and_their_codes_unique() {
        assert!(CONTEXT_GROUPS.windows(2).all(|w| w[0].cid < w[1].cid));
        for group in CONTEXT_GROUPS {
            assert!(!group.codes.is_empty(), "CID {}", group.cid);
            for (i, code) in group.codes.iter().enumerate() {
                assert!(
                    group.codes[..i]
                        .iter()
                        .all(|c| (c.scheme, c.value) != (code.scheme, code.value)),
                    "CID {} lists {code:?} twice",
                    group.cid
                );
            }
        }
    }

    #[test]
    fn cid_7050_is_the_deidentification_method() {
        let group = get(7050).expect("generated");
        assert_eq!(group, &DEIDENTIFICATION_METHOD);
        assert_eq!(by_keyword("DeidentificationMethod"), Some(group));
        assert_eq!(group.uid, "1.2.840.10008.6.1.925");
        assert_eq!(group.group_type, ContextGroupType::Extensible);
        assert_eq!(group.codes.len(), 13, "DCM 113100 … 113112");
        assert!(group.codes.iter().all(|code| code.scheme == "DCM"));
        let first = group.codes.first().expect("codes");
        assert_eq!(
            (first.value, first.meaning),
            ("113100", "Basic Application Confidentiality Profile")
        );
        assert!(get(7051).is_none());
        assert!(by_keyword("Unknown").is_none());
    }
}
