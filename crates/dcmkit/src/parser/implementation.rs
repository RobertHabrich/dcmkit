//! The identity an implementation declares in the files it writes (PS3.10 §7.1) and the
//! associations it negotiates (PS3.7 Annex D.3.3.2).

use crate::core::{Uid, UidError};

/// The Implementation Class UID of this library (PS3.10 §7.1, PS3.7 Annex D.3.3.2). A
/// UUID-derived UID (PS3.5 §B.2), so it needs no registered root.
pub const IMPLEMENTATION_CLASS_UID: &str = "2.25.261757437358883793638742052668518817176";

/// The Implementation Version Name of this library (PS3.10 §7.1, PS3.7 Annex D.3.3.2):
/// `DCMKIT_<major>.<minor>.<patch>`, the version of this release. A pre-release has the name of the
/// release it precedes, as a suffix might not fit into the 16 characters.
pub const IMPLEMENTATION_VERSION_NAME: &str = concat!(
    "DCMKIT_",
    env!("CARGO_PKG_VERSION_MAJOR"),
    ".",
    env!("CARGO_PKG_VERSION_MINOR"),
    ".",
    env!("CARGO_PKG_VERSION_PATCH")
);

// A version whose name is too long fails the build.
const _: () = assert!(IMPLEMENTATION_VERSION_NAME.len() <= Implementation::MAX_VERSION_NAME_LEN);

/// An implementation's identity: the Implementation Class UID and Implementation Version Name
/// it writes into a file's (0002,0012)/(0002,0013) (PS3.10 §7.1) and sends in an association's
/// User Information (PS3.7 Annex D.3.3.2).
///
/// Validated when built, so a value of this type is always one the standard allows. The
/// default is this library's own identity, [`Implementation::LIBRARY`].
///
/// # Declaring your application's identity
///
/// The identity names the implementation a peer or reader can look up in a conformance
/// statement (PS3.2). **An application built on this library that has its own conformance
/// statement must declare its own identity**; left at the default, its files claim to have been
/// written by this library. Nothing is configured globally: declare the identity once, as
/// constants in your crate, and pass the options wherever you write. Construction is `const`, so
/// an invalid UID or name fails your build rather than a write:
///
/// ```
/// use dcmkit::parser::{Implementation, WriteOptions};
///
/// /// This application's identity, as its conformance statement gives it.
/// pub const ACME: Implementation =
///     match Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_VIEWER_2.1") {
///         Ok(identity) => identity,
///         Err(_) => panic!("invalid implementation identity"),
///     };
/// /// How this application writes files.
/// pub const WRITE: WriteOptions = WriteOptions::new().with_implementation(ACME);
///
/// // …and at every write: `dcmkit::parser::write_file(&file, transfer_syntax, WRITE)`.
/// assert_eq!(WRITE.implementation.version_name(), "ACME_VIEWER_2.1");
/// assert_eq!(ACME.class_uid().as_str(), "1.2.826.0.1.3680043.9.9999");
/// assert_eq!(Implementation::default(), Implementation::LIBRARY);
/// ```
///
/// Validating an identity only known at run time — read from configuration — is the same call,
/// with the error handled rather than turned into a build failure:
///
/// ```
/// use dcmkit::parser::{Implementation, ImplementationError};
///
/// let from_config = Implementation::new("1.2.3", "HAS\\BACKSLASH");
/// assert!(matches!(
///     from_config,
///     Err(ImplementationError::VersionNameCharacter { byte: b'\\', offset: 3 })
/// ));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Implementation {
    class_uid: Uid,
    /// The version name's bytes, zero-filled past `version_len`.
    version: [u8; Implementation::MAX_VERSION_NAME_LEN],
    version_len: u8,
}

impl Implementation {
    /// The longest Implementation Version Name: an SH of 16 characters (PS3.5 Table 6.2-1,
    /// PS3.7 Annex D.3.3.2).
    pub const MAX_VERSION_NAME_LEN: usize = 16;

    /// This library's identity: [`IMPLEMENTATION_CLASS_UID`] and [`IMPLEMENTATION_VERSION_NAME`].
    pub const LIBRARY: Implementation =
        match Implementation::new(IMPLEMENTATION_CLASS_UID, IMPLEMENTATION_VERSION_NAME) {
            Ok(identity) => identity,
            // Evaluated at compile time: an invalid constant fails the build, never a caller.
            Err(_) => panic!("this library's own implementation identity is invalid"),
        };

    /// Validates an identity.
    ///
    /// # Errors
    /// [`ImplementationError::ClassUid`] if `class_uid` is not a UID (PS3.5 §9.1), and the
    /// `VersionName…` variants if `version_name` is not 1 to 16 characters of the basic G0 set
    /// (printable ASCII) without a backslash (PS3.5 Table 6.2-1, PS3.7 Annex D.3.3.2), or
    /// begins or ends with a space, which is insignificant in an SH and would not survive being
    /// written and read back.
    pub const fn new(class_uid: &str, version_name: &str) -> Result<Self, ImplementationError> {
        let class_uid = match Uid::new(class_uid) {
            Ok(uid) => uid,
            Err(e) => return Err(ImplementationError::ClassUid(e)),
        };
        let src = version_name.as_bytes();
        if src.is_empty() {
            return Err(ImplementationError::VersionNameEmpty);
        }
        if src.len() > Self::MAX_VERSION_NAME_LEN {
            return Err(ImplementationError::VersionNameTooLong { len: src.len() });
        }
        if src[0] == b' ' || src[src.len() - 1] == b' ' {
            return Err(ImplementationError::VersionNamePadding);
        }
        let mut version = [0; Self::MAX_VERSION_NAME_LEN];
        let mut i = 0;
        while i < src.len() {
            let byte = src[i];
            if byte < 0x20 || byte > 0x7E || byte == b'\\' {
                return Err(ImplementationError::VersionNameCharacter { byte, offset: i });
            }
            version[i] = byte;
            i += 1;
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "len <= MAX_VERSION_NAME_LEN, checked above"
        )]
        let version_len = src.len() as u8;
        Ok(Self {
            class_uid,
            version,
            version_len,
        })
    }

    /// The Implementation Class UID.
    #[must_use]
    pub const fn class_uid(&self) -> Uid {
        self.class_uid
    }

    /// The Implementation Version Name.
    #[must_use]
    pub fn version_name(&self) -> &str {
        match core::str::from_utf8(&self.version[..self.version_len as usize]) {
            Ok(name) => name,
            Err(_) => unreachable!("a version name holds validated ASCII"),
        }
    }
}

impl Default for Implementation {
    fn default() -> Self {
        Self::LIBRARY
    }
}

/// Why a class UID and version name are not a valid [`Implementation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ImplementationError {
    /// The Implementation Class UID is not a UID (PS3.5 §9.1).
    #[error("invalid Implementation Class UID: {0}")]
    ClassUid(#[source] UidError),

    /// The Implementation Version Name is empty; it has 1 to 16 characters (PS3.7 Annex D.3.3.2).
    #[error("Implementation Version Name is empty")]
    VersionNameEmpty,

    /// The Implementation Version Name exceeds the 16 characters of an SH.
    #[error("Implementation Version Name is {len} characters long, more than the maximum of 16")]
    VersionNameTooLong {
        /// The name's length.
        len: usize,
    },

    /// A character outside the basic G0 set (printable ASCII), or a backslash, which separates
    /// values (PS3.5 §6.1.2, Table 6.2-1).
    #[error("invalid character {byte:#04x} at offset {offset} in Implementation Version Name")]
    VersionNameCharacter {
        /// The offending byte.
        byte: u8,
        /// Where it occurs.
        offset: usize,
    },

    /// The name begins or ends with a space, which an SH treats as insignificant padding.
    #[error("Implementation Version Name begins or ends with a space")]
    VersionNamePadding,
}

#[cfg(test)]
mod tests {
    use super::{
        IMPLEMENTATION_CLASS_UID, IMPLEMENTATION_VERSION_NAME, Implementation, ImplementationError,
    };
    use crate::core::UidError;
    use proptest::prelude::*;

    #[test]
    fn the_library_identity_is_the_default_and_matches_the_constants() {
        // Covers: REQ-PARSE-0011
        let identity = Implementation::default();
        assert_eq!(identity, Implementation::LIBRARY);
        assert_eq!(identity.class_uid().as_str(), IMPLEMENTATION_CLASS_UID);
        assert_eq!(identity.version_name(), IMPLEMENTATION_VERSION_NAME);
    }

    #[test]
    fn the_version_name_names_the_library_and_its_release() {
        // Covers: REQ-PARSE-0011
        let version = IMPLEMENTATION_VERSION_NAME
            .strip_prefix("DCMKIT_")
            .expect("the library's name");
        // The package's version, without what a pre-release adds.
        let package = env!("CARGO_PKG_VERSION");
        assert_eq!(package.split(['-', '+']).next(), Some(version));
        // PS3.7 Annex D.3.3.2: up to 16 characters, which leaves two digits for each number.
        assert!("DCMKIT_99.99.99".len() <= Implementation::MAX_VERSION_NAME_LEN);
        assert!(IMPLEMENTATION_VERSION_NAME.len() <= Implementation::MAX_VERSION_NAME_LEN);
    }

    #[test]
    fn invalid_identities_are_typed_errors() {
        // Covers: REQ-PARSE-0011
        let name = "VIEWER_1";
        assert_eq!(
            Implementation::new("1.02.3", name),
            Err(ImplementationError::ClassUid(UidError::LeadingZero {
                offset: 2
            }))
        );
        assert!(matches!(
            Implementation::new(&format!("1.{}", "2".repeat(63)), name),
            Err(ImplementationError::ClassUid(UidError::TooLong { len: 65 }))
        ));
        let uid = "1.2.3";
        assert_eq!(
            Implementation::new(uid, ""),
            Err(ImplementationError::VersionNameEmpty)
        );
        assert_eq!(
            Implementation::new(uid, "SEVENTEEN_CHARS_X"),
            Err(ImplementationError::VersionNameTooLong { len: 17 })
        );
        assert_eq!(
            Implementation::new(uid, "A\\B"),
            Err(ImplementationError::VersionNameCharacter {
                byte: b'\\',
                offset: 1
            })
        );
        assert_eq!(
            Implementation::new(uid, "caf\u{e9}"),
            Err(ImplementationError::VersionNameCharacter {
                byte: 0xC3,
                offset: 3
            })
        );
        assert_eq!(
            Implementation::new(uid, "TAB\t"),
            Err(ImplementationError::VersionNameCharacter {
                byte: b'\t',
                offset: 3
            })
        );
        for padded in [" LEAD", "TRAIL "] {
            assert_eq!(
                Implementation::new(uid, padded),
                Err(ImplementationError::VersionNamePadding)
            );
        }
        // Sixteen characters, inner spaces: the limits themselves are fine.
        let identity = Implementation::new(uid, "EXACTLY 16 CHARS").expect("valid");
        assert_eq!(identity.version_name(), "EXACTLY 16 CHARS");
    }

    proptest! {
        #[test]
        fn accepted_names_are_exactly_the_valid_ones(name in "[ -~]{0,20}") {
            // Covers: REQ-PARSE-0011
            let valid = (1..=16).contains(&name.len())
                && !name.contains('\\')
                && !name.starts_with(' ')
                && !name.ends_with(' ');
            let result = Implementation::new("1.2.3", &name);
            prop_assert_eq!(result.is_ok(), valid, "{:?}", name);
            if let Ok(identity) = result {
                prop_assert_eq!(identity.version_name(), name.as_str());
            }
        }
    }
}
