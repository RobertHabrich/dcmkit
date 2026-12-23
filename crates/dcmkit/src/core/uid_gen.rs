//! UID generation (PS3.5 §9, Annex B).
//!
//! Two forms, both drawn from the operating system's random number generator:
//!
//! - the UUID-derived form `2.25.<decimal UUID>` (PS3.5 §B.2), from a random (version 4) UUID —
//!   [`Uid::generate`], and [`UidGenerator`] for the root `2.25`;
//! - an organizationally derived form `<org root>.<random decimal>` (PS3.5 §B.1) under a
//!   caller-supplied root — [`UidGenerator`].
//!
//! Neither keeps state between UIDs: uniqueness across processes and time rests on at least 96
//! (`<org root>` form) or 122 (UUID form) random bits per UID.

use crate::core::{Uid, UidError};

/// The `<org root>` PS3.5 §9 reserves for DICOM-defined items; a generator may not use it, nor
/// any root under it.
const DICOM_ORG_ROOT: &str = "1.2.840.10008";

/// The root of UUID-derived UIDs (PS3.5 §B.2, ISO/IEC 9834-8).
const UUID_ROOT: &str = "2.25";

/// The fewest random bits a suffix under a caller-supplied root carries.
const MIN_SUFFIX_BITS: u32 = 96;

/// The fewest decimal digits that hold every value below 2^96 (10^29 > 2^96 > 10^28).
const MIN_SUFFIX_DIGITS: usize = 29;

/// The most decimal digits a 128-bit value takes (2^128 - 1 has 39 digits).
const MAX_SUFFIX_DIGITS: usize = 39;

impl Uid {
    /// Generates a UUID-derived UID, `2.25.` followed by the decimal value of a random
    /// (version 4) UUID (PS3.5 §B.2).
    ///
    /// The UUID is 128 bits read as an unsigned big-endian integer: 122 bits from the operating
    /// system's random number generator, with the version (`0100`) and variant (`10`) bits set as
    /// RFC 9562 §5.4 defines them. Its decimal form has at most 39 digits and no leading zero, so
    /// the UID is at most 44 characters long and valid per PS3.5 §9.1.
    ///
    /// # Errors
    /// [`UidGenError::Random`] if the operating system's random number generator fails.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Uid;
    ///
    /// let uid = Uid::generate()?;
    /// assert!(uid.as_str().starts_with("2.25."));
    /// assert_ne!(uid, Uid::generate()?);
    /// # Ok::<(), dcmkit::core::UidGenError>(())
    /// ```
    pub fn generate() -> Result<Uid, UidGenError> {
        let uuid = random_uuid_v4()?;
        Ok(join(UUID_ROOT, uuid))
    }
}

/// Generates UIDs under one `<org root>` (PS3.5 §9, Annex B).
///
/// Each UID is `<org root>.<suffix>`, where the suffix is a random number in decimal with no
/// leading zero (PS3.5 §9.1) — an organizationally derived UID (PS3.5 §B.1) whose uniqueness
/// within the root rests on the suffix's randomness. The suffix takes the room the root leaves
/// within the 64-character limit (PS3.5 §9.1), up to 39 digits: with `d` digits of room it is
/// drawn uniformly from `0 .. 2^b`, where `b` is the largest bit count with `2^b <= 10^d` (so
/// every value fits in `d` digits), at most 128. A root of at most [`MAX_ROOT_LEN`] characters
/// leaves at least 29 digits, so `b >= 96`.
///
/// The root `2.25` is special: it generates the UUID-derived form of [`Uid::generate`]
/// (PS3.5 §B.2), whose suffix must be a UUID.
///
/// [`MAX_ROOT_LEN`]: UidGenerator::MAX_ROOT_LEN
///
/// # Examples
/// ```
/// use dcmkit::core::{UidGenerator, UidRootError};
///
/// // An example root; use the one registered to your organization.
/// let generator = UidGenerator::new("1.2.3.4")?;
/// let uid = generator.generate()?;
/// assert!(uid.as_str().starts_with("1.2.3.4."));
/// assert!(uid.as_str().len() <= 64);
///
/// assert_eq!(UidGenerator::new("1.2.840.10008.9").unwrap_err(), UidRootError::DicomRoot);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UidGenerator {
    /// The `<org root>`, validated.
    root: Uid,
    /// How the suffix is formed.
    suffix: Suffix,
}

/// How a [`UidGenerator`] forms the suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Suffix {
    /// A version 4 UUID, for the root `2.25` (PS3.5 §B.2).
    Uuid,
    /// A uniformly random integer below `2^bits`, `MIN_SUFFIX_BITS..=128`.
    Random {
        /// The number of random bits.
        bits: u32,
    },
}

impl UidGenerator {
    /// The longest `<org root>` [`UidGenerator::new`] accepts: it leaves 29 digits for the
    /// suffix after the separating `.` within the 64-character limit (PS3.5 §9.1), room for 96
    /// random bits.
    pub const MAX_ROOT_LEN: usize = Uid::MAX_LEN - 1 - MIN_SUFFIX_DIGITS;

    /// Creates a generator for UIDs under `root`, an `<org root>` (PS3.5 §9).
    ///
    /// The root should be one registered to the caller's organization (PS3.5 §9, Annex C), or `2.25`
    /// for UUID-derived UIDs (PS3.5 §B.2).
    ///
    /// # Errors
    /// Checked in this order:
    /// - [`UidRootError::Invalid`] if `root` is not a valid UID (PS3.5 §9.1);
    /// - [`UidRootError::DicomRoot`] if `root` is the DICOM root `1.2.840.10008` or under it,
    ///   which PS3.5 §9 reserves for DICOM-defined items;
    /// - [`UidRootError::TooLong`] if `root` is longer than [`UidGenerator::MAX_ROOT_LEN`]
    ///   characters, leaving room for fewer than 96 random bits.
    pub fn new(root: &str) -> Result<UidGenerator, UidRootError> {
        let uid = Uid::new(root).map_err(UidRootError::Invalid)?;
        if is_dicom_root(root) {
            return Err(UidRootError::DicomRoot);
        }
        if root.len() > Self::MAX_ROOT_LEN {
            return Err(UidRootError::TooLong {
                len: root.len(),
                max: Self::MAX_ROOT_LEN,
            });
        }
        let suffix = if root == UUID_ROOT {
            Suffix::Uuid
        } else {
            let digits = (Uid::MAX_LEN - 1 - root.len()).min(MAX_SUFFIX_DIGITS);
            Suffix::Random {
                bits: suffix_bits(digits),
            }
        };
        Ok(UidGenerator { root: uid, suffix })
    }

    /// The `<org root>` this generator was created with.
    #[must_use]
    pub fn root(&self) -> &Uid {
        &self.root
    }

    /// Generates a UID, `<org root>.<random suffix>`; see [`UidGenerator`] for the suffix.
    ///
    /// # Errors
    /// [`UidGenError::Random`] if the operating system's random number generator fails.
    pub fn generate(&self) -> Result<Uid, UidGenError> {
        let value = match self.suffix {
            Suffix::Uuid => random_uuid_v4()?,
            Suffix::Random { bits } => random_u128()? & mask(bits),
        };
        Ok(join(self.root.as_str(), value))
    }
}

/// Whether `root` is the DICOM `<org root>` or a UID under it, compared component by component
/// (so `1.2.840.100081` is not under it).
fn is_dicom_root(root: &str) -> bool {
    root.strip_prefix(DICOM_ORG_ROOT)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The largest `b <= 128` with `2^b <= 10^digits`: every value below `2^b` has at most `digits`
/// decimal digits. `digits` is in `MIN_SUFFIX_DIGITS..=MAX_SUFFIX_DIGITS`.
const fn suffix_bits(digits: usize) -> u32 {
    if digits >= MAX_SUFFIX_DIGITS {
        return 128;
    }
    // digits <= 38, so 10^digits < 2^127 fits; 10^digits is not a power of two, so its floor
    // log2 is the largest b with 2^b < 10^digits.
    let mut power: u128 = 1;
    let mut i = 0;
    while i < digits {
        power *= 10;
        i += 1;
    }
    power.ilog2()
}

// MIN_SUFFIX_DIGITS is the fewest digits that give MIN_SUFFIX_BITS random bits.
const _: () = assert!(
    suffix_bits(MIN_SUFFIX_DIGITS) >= MIN_SUFFIX_BITS
        && suffix_bits(MIN_SUFFIX_DIGITS - 1) < MIN_SUFFIX_BITS
);

/// The low `bits` bits set, `bits` in `1..=128`.
fn mask(bits: u32) -> u128 {
    u128::MAX >> (128 - bits)
}

/// 16 bytes from the operating system's random number generator.
fn random_bytes() -> Result<[u8; 16], UidGenError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| UidGenError::Random(e.into()))?;
    Ok(bytes)
}

/// A uniformly random 128-bit integer.
fn random_u128() -> Result<u128, UidGenError> {
    random_bytes().map(u128::from_be_bytes)
}

/// A random (version 4) UUID as a 128-bit integer (RFC 9562 §5.4): octet 6's high nibble is the
/// version `0100`, octet 8's two high bits the variant `10`, the other 122 bits random.
fn random_uuid_v4() -> Result<u128, UidGenError> {
    let mut bytes = random_bytes()?;
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    Ok(u128::from_be_bytes(bytes))
}

/// `<root>.<value>` as a UID. The callers guarantee a valid root with room for `value`'s digits.
fn join(root: &str, value: u128) -> Uid {
    let text = format!("{root}.{value}");
    match Uid::new(&text) {
        Ok(uid) => uid,
        Err(e) => unreachable!("generated UID {text:?} is invalid: {e}"),
    }
}

/// Why a [`UidGenerator`] cannot use a root (PS3.5 §9, §9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum UidRootError {
    /// The root is not a valid UID (PS3.5 §9.1).
    #[error("invalid UID root: {0}")]
    Invalid(#[source] UidError),

    /// The root is too long to leave room for a suffix of at least 96 random bits within the
    /// 64-character limit (PS3.5 §9.1).
    #[error("UID root is {len} characters long, more than the maximum of {max}")]
    TooLong {
        /// The root's length.
        len: usize,
        /// The longest root accepted, [`UidGenerator::MAX_ROOT_LEN`].
        max: usize,
    },

    /// The root is `1.2.840.10008` or under it, which PS3.5 §9 reserves for DICOM-defined
    /// items.
    #[error("UID root is under 1.2.840.10008, which is reserved for DICOM-defined items")]
    DicomRoot,
}

/// Why a UID could not be generated.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UidGenError {
    /// The operating system's random number generator failed; the error describes how.
    #[error("the operating system's random number generator failed: {0}")]
    Random(#[source] std::io::Error),
}

#[cfg(test)]
mod tests;
