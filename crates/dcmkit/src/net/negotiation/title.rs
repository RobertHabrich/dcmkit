//! Application entity titles.

use std::fmt;
use std::str::FromStr;

/// The title of an application entity: 1 to 16 characters of printable ASCII without a backslash
/// (PS3.8 §9.3.2, and PS3.5 §6.2 for the VR AE).
///
/// Leading and trailing spaces are not significant, so they are no part of the title, and titles
/// that differ only in them are equal. Case is significant. [`new`](Self::new) is usable in
/// `const` context.
///
/// ```
/// use dcmkit::net::negotiation::{AeTitle, AeTitleError};
///
/// let title: AeTitle = " STORE SCP ".parse()?;
/// assert_eq!(title.as_str(), "STORE SCP");
/// assert_eq!(&title.padded(), b"STORE SCP       ");
/// assert_eq!(AeTitle::new("   "), Err(AeTitleError::Empty));
/// # Ok::<(), AeTitleError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AeTitle {
    /// The title, filled up with spaces.
    padded: [u8; AeTitle::MAX_LEN],
    /// Number of significant bytes, `1..=MAX_LEN`.
    len: u8,
}

impl AeTitle {
    /// The longest title, and the length of the field it is sent in.
    pub const MAX_LEN: usize = 16;

    /// The title in `title`, without the spaces around it.
    ///
    /// # Errors
    ///
    /// [`AeTitleError`] if nothing is left, more than 16 characters, or a character a title
    /// cannot have.
    pub const fn new(title: &str) -> Result<Self, AeTitleError> {
        Self::from_bytes(title.as_bytes())
    }

    /// [`new`](Self::new) for the bytes of a PDU.
    pub(super) const fn from_bytes(bytes: &[u8]) -> Result<Self, AeTitleError> {
        let mut start = 0;
        let mut end = bytes.len();
        while start < end && bytes[start] == b' ' {
            start += 1;
        }
        while end > start && bytes[end - 1] == b' ' {
            end -= 1;
        }
        if start == end {
            return Err(AeTitleError::Empty);
        }
        if end - start > Self::MAX_LEN {
            return Err(AeTitleError::TooLong { len: end - start });
        }
        let mut padded = [b' '; Self::MAX_LEN];
        let mut i = 0;
        while i < end - start {
            let offset = start + i;
            let byte = bytes[offset];
            if byte < 0x20 || byte > 0x7E || byte == b'\\' {
                return Err(AeTitleError::Character { byte, offset });
            }
            padded[i] = byte;
            i += 1;
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "at most MAX_LEN, checked above"
        )]
        let len = (end - start) as u8;
        Ok(Self { padded, len })
    }

    /// The title, without spaces around it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match std::str::from_utf8(&self.padded[..usize::from(self.len)]) {
            Ok(title) => title,
            Err(_) => unreachable!("an AeTitle holds validated ASCII"),
        }
    }

    /// The 16 characters that are sent: the title, then spaces.
    #[must_use]
    pub const fn padded(&self) -> [u8; Self::MAX_LEN] {
        self.padded
    }
}

impl fmt::Display for AeTitle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl fmt::Debug for AeTitle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AeTitle({:?})", self.as_str())
    }
}

impl FromStr for AeTitle {
    type Err = AeTitleError;

    fn from_str(title: &str) -> Result<Self, Self::Err> {
        Self::new(title)
    }
}

impl TryFrom<&str> for AeTitle {
    type Error = AeTitleError;

    fn try_from(title: &str) -> Result<Self, Self::Error> {
        Self::new(title)
    }
}

/// Why something is no application entity title. Offsets are byte positions in the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum AeTitleError {
    /// Nothing but spaces, which means "no Application Name specified" and "shall not be used"
    /// (PS3.8 §9.3.2).
    #[error("AE title is empty or only spaces")]
    Empty,

    /// More than 16 characters, the spaces around them not counted.
    #[error("AE title is {len} bytes long, more than the maximum of 16")]
    TooLong {
        /// The length without the spaces around it.
        len: usize,
    },

    /// A control character, a backslash, or a byte outside ASCII.
    #[error("invalid character {byte:#04x} at offset {offset} of the AE title")]
    Character {
        /// The offending byte.
        byte: u8,
        /// Where it occurs.
        offset: usize,
    },
}
