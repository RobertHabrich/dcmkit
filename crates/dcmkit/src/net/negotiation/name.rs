//! Names that are UIDs.

use std::fmt;

use crate::core::Uid;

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
        match std::str::from_utf8(bytes).map(Uid::new) {
            Ok(Ok(uid)) => Self::Valid(uid),
            _ => Self::Invalid(bytes.to_vec()),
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
