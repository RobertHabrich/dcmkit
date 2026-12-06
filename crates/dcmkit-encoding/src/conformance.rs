//! Conformance warnings: departures from the encoding rules that a reader accepts rather than
//! fails on, because non-conformant producers are common and the data is still readable.

use std::fmt;

use dcmkit_core::Tag;

/// A departure from the encoding rules found while reading, at a byte offset in the input.
///
/// Most are about one element or item; some, such as
/// [`WarningKind::MissingDeflatePad`], are about how the data set is encoded as a whole.
/// Lenient reading records it and goes on; strict reading fails with it instead. The validator
/// and the tools report the same values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConformanceWarning {
    /// Byte offset of the tag of the element or item the warning is about — within a deflated
    /// data set, a position in the inflated stream (PS3.5 Annex A.5). For a warning about the
    /// encoding of the data set as a whole, the byte offset in the input where the departure is:
    /// for those about a deflated data set's stream, where the stream ends in the input.
    pub offset: u64,
    /// That element's tag; an Item (FFFE,E000) for a fragment of encapsulated Pixel Data. For a
    /// warning about the encoding of the data set as a whole, the element that declares that
    /// encoding: Transfer Syntax UID (0002,0010).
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
    /// A deflated data set whose `deflate` stream has odd length and ends the input, without
    /// the single trailing NULL byte that PS3.5 Annex A.5 adds after a stream of odd length.
    /// The data set is read as it is.
    ///
    /// The warning's offset is where the stream ends in the input — where the pad is missing —
    /// not a position in the inflated stream, and its tag is Transfer Syntax UID (0002,0010), the
    /// element that declares the deflated encoding. A read that stops before a given tag looks at
    /// nothing after the stop, and does not report it.
    MissingDeflatePad,
    /// Bytes after the end of a deflated data set's `deflate` stream other than the single
    /// trailing NULL byte that pads a stream of odd length (PS3.5 Annex A.5): more than one
    /// byte, a byte that is not NULL, or any byte after a stream of even length. The end of the
    /// stream is found from the stream itself (its final block), and the data set is the rest of
    /// the input, so nothing else belongs there. The bytes are ignored and the data set is read
    /// as it is.
    ///
    /// The warning's offset is where the stream ends in the input — where the bytes after it
    /// start — not a position in the inflated stream, and its tag is Transfer Syntax UID
    /// (0002,0010), the element that declares the deflated encoding. A read that stops before a
    /// given tag looks at nothing after the stop, and does not report it.
    DataAfterDeflateStream {
        /// How many bytes follow the end of the stream, all of them: a NULL pad among them
        /// included.
        length: u64,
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
            Self::MissingDeflatePad => write!(
                f,
                "deflate stream of odd length without its trailing NULL byte (PS3.5 Annex A.5)"
            ),
            Self::DataAfterDeflateStream { length } => {
                let bytes = if *length == 1 { "byte" } else { "bytes" };
                write!(
                    f,
                    "{length} {bytes} after the end of the deflate stream, where only the NULL \
                     byte that pads a stream of odd length may follow (PS3.5 Annex A.5)"
                )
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

    #[test]
    fn deflate_stream_warnings_display_the_transfer_syntax_and_rule() {
        // Covers: REQ-ENC-0010
        let ts = tags::TRANSFER_SYNTAX_UID;
        let missing = ConformanceWarning::new(301, ts, WarningKind::MissingDeflatePad);
        assert_eq!(
            missing.to_string(),
            format!(
                "{ts} at byte offset 301: deflate stream of odd length without its trailing \
                 NULL byte (PS3.5 Annex A.5)"
            )
        );
        for (length, bytes) in [(1, "1 byte"), (8, "8 bytes")] {
            let after =
                ConformanceWarning::new(300, ts, WarningKind::DataAfterDeflateStream { length });
            assert_eq!(
                after.to_string(),
                format!(
                    "{ts} at byte offset 300: {bytes} after the end of the deflate stream, \
                     where only the NULL byte that pads a stream of odd length may follow \
                     (PS3.5 Annex A.5)"
                )
            );
        }
    }
}
