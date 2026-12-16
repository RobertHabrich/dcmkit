//! Names that are UIDs.

use std::fmt;

use dcmkit_core::Uid;

/// A name in an association item: an application context, an abstract or transfer syntax, a SOP
/// Class, a service class, or an Implementation Class UID. All are UIDs by PS3.8 Annex F.
///
/// What a peer sends may not be one. It is then kept as received, and nothing is repaired: PS3.8
/// Annex F.1 allows no padding after the last digit, so a UID that ends in a NUL is malformed.
///
/// [`from_bytes`](Self::from_bytes) gives `Invalid` only for bytes that are no UID, and so does
/// decoding. An `Invalid` cannot be sent, whatever it holds.
///
/// `Debug` and `Display` show a malformed name escaped, and its first 64 bytes at most.
#[derive(Clone, PartialEq, Eq, Hash)]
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

/// Received bytes that should be text, for a message: quoted, escaped, and cut off, as a peer
/// can send 64 KiB of them.
pub(super) struct Text<'a>(pub(super) &'a [u8]);

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.split_at_checked(64) {
            Some((shown, rest)) if !rest.is_empty() => {
                write!(
                    f,
                    "\"{}\"... ({} bytes)",
                    shown.escape_ascii(),
                    self.0.len()
                )
            }
            _ => write!(f, "\"{}\"", self.0.escape_ascii()),
        }
    }
}
