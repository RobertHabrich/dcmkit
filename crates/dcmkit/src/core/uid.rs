use core::fmt;
use core::str::FromStr;

/// A DICOM Unique Identifier (UID), validated against the encoding rules of PS3.5 §9.1.
///
/// A UID is a series of numeric components separated by `.`: each component is one or more
/// digits with no leading zero unless it is the single digit `0`, and the whole UID is at most
/// [`Uid::MAX_LEN`] (64) characters. Its `<org root>` is an ISO/IEC 8824 object identifier
/// (PS3.5 §9), whose first component is `0`, `1` or `2`.
///
/// Because a UID never exceeds 64 ASCII bytes, it is stored inline: `Uid` is `Copy`, allocates
/// nothing, and can be constructed in `const` context with [`Uid::new`].
///
/// Deliberately not checked, since PS3.5 §9.1 does not state them: the ISO/IEC 8824 limit on the
/// second component of roots `0` and `1`, and the presence of a `<suffix>` after the `<org root>`
/// (a single-component UID is accepted). The even-length NULL padding of an encoded UI value
/// (PS3.5 §9.1, §6.2) is not part of the UID and is rejected here; strip it before parsing.
///
/// # Examples
/// ```
/// use dcmkit::core::{Uid, UidError};
///
/// let uid: Uid = "1.2.840.10008.1.2".parse()?;
/// assert_eq!(uid.as_str(), "1.2.840.10008.1.2");
/// assert_eq!(uid, "1.2.840.10008.1.2");
///
/// assert_eq!(Uid::new("1.02"), Err(UidError::LeadingZero { offset: 2 }));
/// assert_eq!(Uid::new("3.1"), Err(UidError::InvalidFirstComponent));
/// # Ok::<(), UidError>(())
/// ```
#[derive(Clone, Copy)]
pub struct Uid {
    /// The UID's ASCII bytes, zero-filled past `len`.
    bytes: [u8; Uid::MAX_LEN],
    /// Number of significant bytes, `1..=MAX_LEN`.
    len: u8,
}

impl Uid {
    /// The maximum length of a UID in characters (PS3.5 §9.1).
    pub const MAX_LEN: usize = 64;

    /// Validates `s` as a UID (PS3.5 §9.1).
    ///
    /// Usable in `const` context, so standard UIDs can be constants:
    /// ```
    /// use dcmkit::core::Uid;
    ///
    /// const IMPLICIT_VR_LE: Uid = match Uid::new("1.2.840.10008.1.2") {
    ///     Ok(uid) => uid,
    ///     Err(_) => panic!("not a valid UID"),
    /// };
    /// assert_eq!(IMPLICIT_VR_LE.as_str(), "1.2.840.10008.1.2");
    /// ```
    pub const fn new(s: &str) -> Result<Uid, UidError> {
        let src = s.as_bytes();
        if src.is_empty() {
            return Err(UidError::Empty);
        }
        if src.len() > Uid::MAX_LEN {
            return Err(UidError::TooLong { len: src.len() });
        }

        let mut bytes = [0u8; Uid::MAX_LEN];
        let mut component_start = 0;
        let mut i = 0;
        while i <= src.len() {
            // A component ends at a "." or at the end of the input.
            if i == src.len() || src[i] == b'.' {
                if let Err(e) = Self::check_component(src, component_start, i) {
                    return Err(e);
                }
                component_start = i + 1;
            } else if !src[i].is_ascii_digit() {
                return Err(UidError::InvalidCharacter {
                    byte: src[i],
                    offset: i,
                });
            }
            if i < src.len() {
                bytes[i] = src[i];
            }
            i += 1;
        }

        #[allow(
            clippy::cast_possible_truncation,
            reason = "len <= MAX_LEN, checked above"
        )]
        let len = src.len() as u8;
        Ok(Uid { bytes, len })
    }

    /// The UID these bytes are, without padding, or why they are none (PS3.5 §9.1): what
    /// [`new`](Self::new) says of text, and for bytes that are no UTF-8
    /// [`UidError::InvalidCharacter`] with the first byte that is not, whatever their length.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Uid, UidError> {
        let text = core::str::from_utf8(bytes).map_err(|error| {
            let offset = error.valid_up_to();
            let byte = bytes.get(offset).copied().unwrap_or_default();
            UidError::InvalidCharacter { byte, offset }
        })?;
        Uid::new(text)
    }

    /// Checks the component `src[start..end]`, which contains digits only (PS3.5 §9.1).
    const fn check_component(src: &[u8], start: usize, end: usize) -> Result<(), UidError> {
        let digits = end - start;
        if digits == 0 {
            return Err(UidError::EmptyComponent { offset: start });
        }
        if digits > 1 && src[start] == b'0' {
            return Err(UidError::LeadingZero { offset: start });
        }
        // ISO/IEC 8824 root arcs: 0 (itu-t), 1 (iso), 2 (joint-iso-itu-t).
        if start == 0 && !(digits == 1 && src[0] <= b'2') {
            return Err(UidError::InvalidFirstComponent);
        }
        Ok(())
    }

    /// The UID as text, without padding.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match core::str::from_utf8(self.as_bytes()) {
            Ok(s) => s,
            Err(_) => unreachable!("a Uid holds validated ASCII"),
        }
    }

    /// The UID's bytes — ASCII digits and `.`, without padding.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

impl fmt::Display for Uid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for Uid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Uid({:?})", self.as_str())
    }
}

impl PartialEq for Uid {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for Uid {}

impl PartialOrd for Uid {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Lexicographic on the text, as [`str`] orders — not numeric per component.
impl Ord for Uid {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

impl core::hash::Hash for Uid {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

impl PartialEq<str> for Uid {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Uid {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<Uid> for str {
    fn eq(&self, other: &Uid) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<Uid> for &str {
    fn eq(&self, other: &Uid) -> bool {
        *self == other.as_str()
    }
}

impl AsRef<str> for Uid {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for Uid {
    type Err = UidError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uid::new(s)
    }
}

impl TryFrom<&str> for Uid {
    type Error = UidError;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        Uid::new(s)
    }
}

/// Why a string is not a valid UID (PS3.5 §9.1). Offsets are byte positions in the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum UidError {
    /// The input is empty.
    #[error("UID is empty")]
    Empty,

    /// The input exceeds [`Uid::MAX_LEN`] characters.
    #[error("UID is {len} characters long, more than the maximum of 64")]
    TooLong {
        /// The input's length.
        len: usize,
    },

    /// A character other than a digit or `.`.
    #[error("invalid character {byte:#04x} at offset {offset}; a UID contains only digits and '.'")]
    InvalidCharacter {
        /// The offending byte.
        byte: u8,
        /// Where it occurs.
        offset: usize,
    },

    /// Two consecutive `.`, or a `.` at the start or end of the input.
    #[error("empty component at offset {offset}")]
    EmptyComponent {
        /// Where the missing component would start.
        offset: usize,
    },

    /// A multi-digit component starting with `0`.
    #[error("component at offset {offset} has a leading zero")]
    LeadingZero {
        /// Where the component starts.
        offset: usize,
    },

    /// The first component is not `0`, `1` or `2` (ISO/IEC 8824 root arcs; PS3.5 §9).
    #[error("first component is not 0, 1 or 2")]
    InvalidFirstComponent,
}

#[cfg(test)]
mod tests {
    use super::{Uid, UidError};
    use proptest::prelude::*;

    #[test]
    fn accepts_well_formed_uids() {
        // Covers: REQ-CORE-0003
        for text in [
            "0",
            "1",
            "2.25.329800735698586629295641978511506172918",
            "1.2.840.10008.1.2",
            "1.2.840.10008.5.1.4.1.1.2",
            "1.0.0",
            "2.16.840.1.113883",
        ] {
            let uid = Uid::new(text).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(uid.as_str(), text);
            assert_eq!(uid, text);
            assert_eq!(text, uid);
            assert_eq!(uid.to_string(), text);
        }
    }

    #[test]
    fn accepts_exactly_64_characters_and_rejects_65() {
        // Covers: REQ-CORE-0003
        let sixty_four = format!("1.{}", "2".repeat(62));
        assert_eq!(sixty_four.len(), 64);
        assert!(Uid::new(&sixty_four).is_ok());

        let sixty_five = format!("{sixty_four}2");
        assert_eq!(Uid::new(&sixty_five), Err(UidError::TooLong { len: 65 }));
    }

    #[test]
    fn rejects_leading_zeros() {
        // Covers: REQ-CORE-0003
        assert_eq!(Uid::new("1.02"), Err(UidError::LeadingZero { offset: 2 }));
        assert_eq!(Uid::new("1.2.00"), Err(UidError::LeadingZero { offset: 4 }));
        assert_eq!(Uid::new("01.2"), Err(UidError::LeadingZero { offset: 0 }));
        assert!(Uid::new("1.0.2").is_ok(), "a single 0 is a valid component");
    }

    #[test]
    fn rejects_non_numeric_components() {
        // Covers: REQ-CORE-0003
        assert_eq!(
            Uid::new("1.2.a"),
            Err(UidError::InvalidCharacter {
                byte: b'a',
                offset: 4
            })
        );
        assert_eq!(
            Uid::new("1.2 "),
            Err(UidError::InvalidCharacter {
                byte: b' ',
                offset: 3
            })
        );
        assert_eq!(
            Uid::new("1.2\0"),
            Err(UidError::InvalidCharacter { byte: 0, offset: 3 }),
            "UI value padding is not part of the UID"
        );
        assert_eq!(
            Uid::new("1.2.-3"),
            Err(UidError::InvalidCharacter {
                byte: b'-',
                offset: 4
            })
        );
        assert_eq!(
            Uid::new("1.2.٣"),
            Err(UidError::InvalidCharacter {
                byte: 0xD9,
                offset: 4
            }),
            "only ASCII digits"
        );
    }

    #[test]
    fn rejects_empty_components_and_empty_input() {
        // Covers: REQ-CORE-0003
        assert_eq!(Uid::new(""), Err(UidError::Empty));
        assert_eq!(Uid::new("."), Err(UidError::EmptyComponent { offset: 0 }));
        assert_eq!(Uid::new(".1"), Err(UidError::EmptyComponent { offset: 0 }));
        assert_eq!(Uid::new("1."), Err(UidError::EmptyComponent { offset: 2 }));
        assert_eq!(
            Uid::new("1..2"),
            Err(UidError::EmptyComponent { offset: 2 })
        );
    }

    #[test]
    fn rejects_first_component_outside_iso_8824_root_arcs() {
        // Covers: REQ-CORE-0003
        for text in ["3", "3.1", "9.2", "10.1", "12.840.10008"] {
            assert_eq!(
                Uid::new(text),
                Err(UidError::InvalidFirstComponent),
                "{text}"
            );
        }
        for text in ["0.1", "1.1", "2.1"] {
            assert!(Uid::new(text).is_ok(), "{text}");
        }
    }

    #[test]
    fn first_error_in_input_order_wins() {
        // A leading-zero first component is reported as such, not as a bad root arc.
        assert_eq!(Uid::new("00.1"), Err(UidError::LeadingZero { offset: 0 }));
        // Length is checked before content.
        let long = "x".repeat(65);
        assert_eq!(Uid::new(&long), Err(UidError::TooLong { len: 65 }));
    }

    #[test]
    fn equality_ordering_and_hashing_follow_the_text() {
        use std::collections::HashSet;

        let a = Uid::new("1.2.3").unwrap();
        let b = Uid::new("1.2.3").unwrap();
        let c = Uid::new("1.2.30").unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a < c, "prefix sorts first");
        assert!(Uid::new("1.2.9").unwrap() > c, "lexicographic, not numeric");

        let set: HashSet<Uid> = [a, b, c].into_iter().collect();
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn conversions_and_formatting() {
        let uid: Uid = "1.2.840.10008.1.2.1".parse().unwrap();
        assert_eq!(Uid::try_from("1.2.840.10008.1.2.1"), Ok(uid));
        assert_eq!(uid.as_ref(), "1.2.840.10008.1.2.1");
        assert_eq!(uid.as_bytes(), b"1.2.840.10008.1.2.1");
        assert_eq!(format!("{uid:?}"), "Uid(\"1.2.840.10008.1.2.1\")");
        assert_eq!(
            "3.1".parse::<Uid>().unwrap_err().to_string(),
            "first component is not 0, 1 or 2"
        );
    }

    /// A component per PS3.5 §9.1: `0`, or a digit string with no leading zero.
    fn component() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => Just("0".to_owned()),
            10 => "[1-9][0-9]{0,11}",
        ]
    }

    /// A valid UID: a root arc, then components, trimmed to at most 64 characters.
    fn valid_uid() -> impl Strategy<Value = String> {
        (0..=2u8, prop::collection::vec(component(), 0..12)).prop_map(|(root, rest)| {
            let mut uid = root.to_string();
            for c in rest {
                if uid.len() + 1 + c.len() > Uid::MAX_LEN {
                    break;
                }
                uid.push('.');
                uid.push_str(&c);
            }
            uid
        })
    }

    /// A byte that is neither a digit nor `.`.
    fn foreign_byte() -> impl Strategy<Value = u8> {
        any::<u8>().prop_filter("digit or '.'", |b| !b.is_ascii_digit() && *b != b'.')
    }

    proptest! {
        #[test]
        fn valid_uids_round_trip(text in valid_uid()) {
            // Covers: REQ-CORE-0003
            let uid = Uid::new(&text).expect("generated UID is valid");
            prop_assert_eq!(uid.as_str(), text.as_str());
            prop_assert_eq!(uid.to_string(), text.clone());
            prop_assert_eq!(text.parse::<Uid>(), Ok(uid));
            prop_assert!(uid.as_str().len() <= Uid::MAX_LEN);
        }

        #[test]
        fn overlong_uids_are_rejected(text in valid_uid(), extra in "[1-9][0-9]{0,70}") {
            // Covers: REQ-CORE-0003
            let long = format!("{text}.{extra}");
            prop_assume!(long.len() > Uid::MAX_LEN);
            prop_assert_eq!(Uid::new(&long), Err(UidError::TooLong { len: long.len() }));
        }

        #[test]
        fn leading_zero_components_are_rejected(text in valid_uid(), digits in "[0-9]{1,5}") {
            // Covers: REQ-CORE-0003
            let bad = format!("{text}.0{digits}");
            prop_assume!(bad.len() <= Uid::MAX_LEN);
            prop_assert_eq!(
                Uid::new(&bad),
                Err(UidError::LeadingZero { offset: text.len() + 1 })
            );
        }

        #[test]
        fn foreign_bytes_are_rejected(text in valid_uid(), byte in foreign_byte(), at in any::<prop::sample::Index>()) {
            // Covers: REQ-CORE-0003
            let mut bytes = text.into_bytes();
            let offset = at.index(bytes.len());
            bytes[offset] = byte;
            // A non-ASCII byte cannot form a `str` on its own; the validator would reject it
            // the same way, but the input type rules it out first.
            let Ok(s) = std::str::from_utf8(&bytes) else {
                return Ok(());
            };
            // Everything before the foreign byte is a valid prefix, so it is the first error.
            prop_assert_eq!(Uid::new(s), Err(UidError::InvalidCharacter { byte, offset }));
        }

        #[test]
        fn first_component_outside_root_arcs_is_rejected(root in "[3-9][0-9]{0,3}|[1-9][0-9]{1,3}", rest in valid_uid()) {
            // Covers: REQ-CORE-0003
            let bad = format!("{root}.{rest}");
            prop_assume!(bad.len() <= Uid::MAX_LEN);
            prop_assert_eq!(Uid::new(&bad), Err(UidError::InvalidFirstComponent));
        }

        #[test]
        fn empty_components_are_rejected(text in valid_uid(), at in any::<prop::sample::Index>()) {
            // Covers: REQ-CORE-0003
            // Insert a '.' at a position: ".", "..", or a trailing "." all yield an empty component.
            let mut bad = text.clone();
            let offset = at.index(bad.len() + 1);
            bad.insert(offset, '.');
            prop_assume!(bad.len() <= Uid::MAX_LEN);
            let result = Uid::new(&bad);
            // Splitting a component in two ("1.2" -> "1..2") is still an empty component; splitting
            // inside a multi-digit component ("12" -> "1.2") may instead produce a valid UID or a
            // leading-zero / root-arc error, so only assert on the definite cases.
            let adjacent_to_dot_or_edge = offset == 0
                || offset == text.len()
                || text.as_bytes()[offset - 1] == b'.'
                || text.as_bytes()[offset] == b'.';
            if adjacent_to_dot_or_edge {
                prop_assert!(matches!(result, Err(UidError::EmptyComponent { .. })), "{bad}: {result:?}");
            }
        }
    }
}
