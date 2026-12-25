//! Names that are UIDs.

use std::fmt;

use crate::core::{Uid, UidError};

use crate::net::text::Text;

/// A name in an association item: an application context, an abstract or transfer syntax, a SOP
/// Class, a service class, or an Implementation Class UID. All are UIDs by PS3.8 Annex F.
///
/// What a peer sends may not be one. It is then kept as received, and nothing is repaired: PS3.8
/// Annex F.1 allows no padding after the last digit, so in an association item a UID that ends in
/// a NUL is malformed.
///
/// It also names the UIDs of DIMSE commands, where one NUL pads a UID of odd length (PS3.5 §9.1):
/// decoding a command takes that NUL off, from a UID and from a malformed name that is
/// [UI text](Self::is_ui_text) without it, and keeps it with anything else.
///
/// [`from_bytes`](Self::from_bytes) gives `Invalid` only for bytes that are no UID, and so does
/// decoding. An `Invalid` cannot be sent, whatever it holds, but as the Affected SOP Instance UID
/// of a C-STORE-RQ that allows it
/// ([`CStoreRq::allow_malformed_sop_instance`](crate::net::dimse::CStoreRq::allow_malformed_sop_instance)),
/// and only if it [is UI text](Self::is_ui_text).
///
/// `Debug` and `Display` show a malformed name escaped, and its first 64 bytes at most.
#[derive(Clone, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "a name received is a UID or not")]
pub enum Name {
    /// A well-formed UID.
    Valid(Uid),
    /// The bytes received, which are not a UID.
    Invalid(Vec<u8>),
}

impl Name {
    /// The name with these bytes.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Self {
        match Uid::from_bytes(bytes) {
            Ok(uid) => Self::Valid(uid),
            Err(_) => Self::Invalid(bytes.to_vec()),
        }
    }

    /// The UID, or `None` for a malformed name.
    #[must_use]
    pub const fn uid(&self) -> Option<Uid> {
        match self {
            Self::Valid(uid) => Some(*uid),
            Self::Invalid(_) => None,
        }
    }

    /// Whether the bytes of the name are the text of a UI value, though maybe no UID: 1 to 64
    /// characters, each a digit or a period, the repertoire and the length PS3.5 Table 6.2-1
    /// gives the VR UI, without padding. A UID is; a malformed name may be, such as one with an
    /// empty component or a leading zero (PS3.5 §9.1), which a peer can still read as a UI value.
    #[must_use]
    pub fn is_ui_text(&self) -> bool {
        match self {
            Self::Valid(_) => true,
            Self::Invalid(bytes) => {
                (1..=Uid::MAX_LEN).contains(&bytes.len())
                    && bytes
                        .iter()
                        .all(|&byte| byte.is_ascii_digit() || byte == b'.')
            }
        }
    }

    /// Why the name is no UID (PS3.5 §9.1), or `None` for a UID.
    ///
    /// The reason is that of [`Uid::new`]; for bytes that are no UTF-8 it is
    /// [`UidError::InvalidCharacter`] with the first byte that is not, whatever their length.
    ///
    /// An `Invalid` made by hand around the bytes of a well-formed UID gives `None` too, though
    /// [`uid`](Self::uid) gives no UID for it. [`from_bytes`](Self::from_bytes) never makes one.
    ///
    /// ```
    /// use dcmkit::core::UidError;
    /// use dcmkit::net::negotiation::Name;
    ///
    /// assert_eq!(Name::from_bytes(b"1.2.34").malformed(), None);
    /// assert_eq!(
    ///     Name::from_bytes(b"1.2..34").malformed(),
    ///     Some(UidError::EmptyComponent { offset: 4 })
    /// );
    /// ```
    #[must_use]
    pub fn malformed(&self) -> Option<UidError> {
        match self {
            Self::Valid(_) => None,
            Self::Invalid(bytes) => Uid::from_bytes(bytes).err(),
        }
    }

    /// The bytes of the name, as received or as sent.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Valid(uid) => uid.as_bytes(),
            Self::Invalid(bytes) => bytes,
        }
    }
}

impl From<Uid> for Name {
    fn from(uid: Uid) -> Self {
        Self::Valid(uid)
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Valid(uid) => fmt::Display::fmt(uid, f),
            Self::Invalid(bytes) => fmt::Debug::fmt(&Text(bytes), f),
        }
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Valid(uid) => f.debug_tuple("Valid").field(uid).finish(),
            Self::Invalid(bytes) => f.debug_tuple("Invalid").field(&Text(bytes)).finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn a_uid_is_not_malformed() {
        assert_eq!(Name::from_bytes(b"1.2.34").malformed(), None);
    }

    #[test]
    fn a_malformed_name_says_why() {
        let too_long = "1".repeat(Uid::MAX_LEN + 1);
        for (bytes, reason) in [
            (&b""[..], UidError::Empty),
            (too_long.as_bytes(), UidError::TooLong { len: 65 }),
            (
                b"1.2.x",
                UidError::InvalidCharacter {
                    byte: b'x',
                    offset: 4,
                },
            ),
            // PS3.8 Annex F.1 allows no padding.
            (b"1.2\0", UidError::InvalidCharacter { byte: 0, offset: 3 }),
            (b"1.2..34", UidError::EmptyComponent { offset: 4 }),
            (b"1.02", UidError::LeadingZero { offset: 2 }),
            (b"3.1", UidError::InvalidFirstComponent),
        ] {
            let name = Name::from_bytes(bytes);
            assert_eq!(name.malformed(), Some(reason), "{name}");
        }
    }

    // The first byte that is no UTF-8 is the reason, before a character that is no digit and
    // before the length.
    #[test]
    fn a_name_that_is_no_utf_8_says_where() {
        let mut long = vec![b'1'; Uid::MAX_LEN + 1];
        long.push(0xFF);
        for (bytes, byte, offset) in [
            (&b"1.2.\xFF"[..], 0xFF, 4),
            (b"1.x.\xC3", 0xC3, 4),
            (&long, 0xFF, 65),
        ] {
            let name = Name::from_bytes(bytes);
            let reason = UidError::InvalidCharacter { byte, offset };
            assert_eq!(name.malformed(), Some(reason), "{name}");
        }
    }

    #[test]
    fn an_invalid_made_by_hand_around_a_uid_has_no_reason() {
        let name = Name::Invalid(b"1.2.34".to_vec());
        assert_eq!(name.uid(), None);
        assert_eq!(name.malformed(), None);
    }

    /// Any bytes, and digits and periods, which are often a UID.
    fn arb_bytes() -> impl Strategy<Value = Vec<u8>> {
        prop_oneof![
            prop::collection::vec(any::<u8>(), 0..80),
            "[0-9.]{0,70}".prop_map(String::into_bytes),
            r"[0-2](\.(0|[1-9][0-9]{0,4})){0,10}".prop_map(String::into_bytes),
        ]
    }

    proptest! {
        #[test]
        fn a_name_from_bytes_is_malformed_or_a_uid(bytes in arb_bytes()) {
            let name = Name::from_bytes(&bytes);
            prop_assert_eq!(name.malformed().is_some(), name.uid().is_none());
        }
    }
}
