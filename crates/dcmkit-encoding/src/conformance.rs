//! Conformance warnings: departures from the encoding rules that a reader accepts rather than
//! fails on, because non-conformant producers are common and the data is still readable.

use std::fmt;

use dcmkit_core::Tag;

/// A departure from the encoding rules found while reading, at a byte offset in the input.
///
/// Lenient reading records it and goes on; strict reading fails with it instead. The validator
/// and the tools report the same values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConformanceWarning {
    /// Byte offset of the tag of the element or item the warning is about.
    pub offset: u64,
    /// That element's tag; an Item (FFFE,E000) for a fragment of encapsulated Pixel Data.
    pub tag: Tag,
    /// What is wrong.
    pub kind: WarningKind,
}

impl ConformanceWarning {
    /// A warning of `kind` about the element or item tagged `tag` at `offset`.
    #[must_use]
    pub const fn new(offset: u64, tag: Tag, kind: WarningKind) -> Self {
        Self { offset, tag, kind }
    }
}

/// The kinds of [`ConformanceWarning`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WarningKind {
    /// A value field of odd length. Every value field has even length (PS3.5 §7.1.1), and so do
    /// the Basic Offset Table and the fragments of encapsulated Pixel Data (PS3.5 Annex A.4).
    /// The value is read as it is, odd length and all.
    OddLength {
        /// The value length as encoded.
        length: u32,
    },
}

impl fmt::Display for ConformanceWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at byte offset {}: {}",
            self.tag, self.offset, self.kind
        )
    }
}

impl fmt::Display for WarningKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OddLength { length } => {
                write!(f, "odd value length {length} (PS3.5 §7.1.1)")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ConformanceWarning, WarningKind};
    use dcmkit_dictionary::tags;

    #[test]
    fn displays_tag_offset_and_rule() {
        // Covers: REQ-ENC-0009
        let warning = ConformanceWarning::new(
            132,
            tags::PATIENT_NAME,
            WarningKind::OddLength { length: 3 },
        );
        assert_eq!(
            warning.to_string(),
            format!(
                "{} at byte offset 132: odd value length 3 (PS3.5 §7.1.1)",
                tags::PATIENT_NAME
            )
        );
    }
}
