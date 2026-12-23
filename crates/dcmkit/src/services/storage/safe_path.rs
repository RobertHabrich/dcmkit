//! A relative path that cannot leave the directory it is joined to: what a naming policy of the
//! Storage SCP's default handler gives.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

/// A relative path that stays inside the directory it is joined to, on every platform: what a
/// [`Naming`](super::Naming) policy names a received instance's file with.
///
/// What names a file comes from a peer, and is untrusted: a SOP Instance UID, an AE title, or any
/// other value of a command or an association. So every component of a `SafePath` is checked
/// when it is made, the same way on every platform:
///
/// - it is not empty, and not `.` or `..`;
/// - it holds no separator (`/`, `\`), no `:` (a drive on Windows, an alternate data stream on
///   NTFS), no control character (NUL included), and none of `<`, `>`, `"`, `|`, `?`, `*`, which
///   Windows does not allow in a name;
/// - it is no name Windows reserves for a device, in any case and with any extension: `CON`,
///   `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM0` to `COM9` and `LPT0` to `LPT9`, and those
///   two with `¹`, `²` or `³` (`nul.txt` and `Com1 .dcm` are refused too);
/// - it does not end with a dot or a space, which Windows drops;
/// - it is at most [`MAX_COMPONENT_LEN`](Self::MAX_COMPONENT_LEN) bytes long.
///
/// And the whole path is at most [`MAX_LEN`](Self::MAX_LEN) bytes long. So a path that is
/// accepted, joined to a directory, names something in that directory or below it, and has only
/// normal components there: no root, no prefix, no parent.
///
/// It keeps paths inside the directory, not apart from each other: on a file system that ignores
/// case, and on Windows with its short 8.3 names, two different components can name the same
/// entry (`A.dcm` and `a.dcm`; `LONGNA~1.DCM` and the long name it abbreviates).
///
/// ```
/// use dcmkit::services::storage::SafePath;
///
/// let path = SafePath::new("ACME/1.2.3.dcm")?;
/// assert_eq!(path.components().collect::<Vec<_>>(), ["ACME", "1.2.3.dcm"]);
/// assert_eq!(path.file_name(), "1.2.3.dcm");
///
/// for hostile in ["../etc/passwd", "/etc/passwd", "C:\\x", "\\\\server\\share", "CON.dcm", ""] {
///     assert!(SafePath::new(hostile).is_err(), "{hostile:?}");
/// }
/// # Ok::<(), dcmkit::services::storage::SafePathError>(())
/// ```
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SafePath {
    /// The components, joined with `/`.
    path: String,
}

impl SafePath {
    /// The longest component, in bytes of UTF-8: what the common file systems allow in a name
    /// (255 bytes, or 255 UTF-16 code units, which are never more than the bytes of UTF-8).
    pub const MAX_COMPONENT_LEN: usize = 255;

    /// The longest path, in bytes of UTF-8, its `/` separators included. Joined to a directory,
    /// it stays within what the file systems of the common platforms accept.
    pub const MAX_LEN: usize = 1024;

    /// The path in `path`, whose components are separated by `/`.
    ///
    /// # Errors
    ///
    /// [`SafePathError`] for a path or a component that is not safe: see [`SafePath`]. A
    /// leading `/`, which would make the path absolute, is an empty component.
    pub fn new(path: &str) -> Result<Self, SafePathError> {
        Self::from_components(path.split('/'))
    }

    /// The path of `components`, in order: a `/` in one of them is refused, as every separator
    /// is.
    ///
    /// ```
    /// use dcmkit::services::storage::{SafePath, SafePathError};
    ///
    /// let path = SafePath::from_components(["STORE_SCU", "1.2.3.dcm"])?;
    /// assert_eq!(path.as_str(), "STORE_SCU/1.2.3.dcm");
    /// // An AE title may hold a `/`: it cannot become two components.
    /// assert!(SafePath::from_components(["../x", "1.2.3.dcm"]).is_err());
    /// # Ok::<(), SafePathError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`SafePathError`] for no component, or one that is not safe: see [`SafePath`].
    pub fn from_components<I, S>(components: I) -> Result<Self, SafePathError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut path = String::new();
        for component in components {
            let component = component.as_ref();
            check_component(component)?;
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(component);
            if path.len() > Self::MAX_LEN {
                return Err(SafePathError::TooLong { len: path.len() });
            }
        }
        if path.is_empty() {
            return Err(SafePathError::Empty);
        }
        Ok(Self { path })
    }

    /// The components, in order.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.path.split('/')
    }

    /// The last component: the name of the file.
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.path
            .rsplit_once('/')
            .map_or(self.path.as_str(), |(_, name)| name)
    }

    /// This path, with its last component, the name of the file, replaced by `file_name`.
    ///
    /// # Errors
    ///
    /// [`SafePathError`] if `file_name` is not a safe component, or the path gets too long.
    pub fn with_file_name(&self, file_name: &str) -> Result<Self, SafePathError> {
        let parent = self.path.rsplit_once('/').map(|(parent, _)| parent);
        Self::from_components(
            parent
                .into_iter()
                .flat_map(|parent| parent.split('/'))
                .chain([file_name]),
        )
    }

    /// The components, joined with `/`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.path
    }

    /// The relative path of the platform, its components joined with its separator.
    #[must_use]
    pub fn to_path_buf(&self) -> PathBuf {
        self.components().collect()
    }
}

impl fmt::Display for SafePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.path)
    }
}

impl fmt::Debug for SafePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SafePath").field(&self.path).finish()
    }
}

impl FromStr for SafePath {
    type Err = SafePathError;

    fn from_str(path: &str) -> Result<Self, Self::Err> {
        Self::new(path)
    }
}

impl TryFrom<&str> for SafePath {
    type Error = SafePathError;

    fn try_from(path: &str) -> Result<Self, Self::Error> {
        Self::new(path)
    }
}

/// Why a path is not a [`SafePath`]. A component that a variant names is given escaped, as
/// `Debug` shows a string, and cut at 64 characters.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SafePathError {
    /// The path has no component.
    #[error("the path is empty")]
    Empty,

    /// A component is empty: two separators in a row, or one at the start, which would make the
    /// path absolute, or at the end.
    #[error("the path has an empty component")]
    EmptyComponent,

    /// A component is `.` or `..`.
    #[error("the path has the component {component:?}")]
    DotComponent {
        /// The component.
        component: String,
    },

    /// A component holds a character no name may hold: a separator, a `:`, a control
    /// character, or one of `<>"|?*`.
    #[error("the component {component:?} holds the character {character:?} at byte {offset}")]
    Character {
        /// The component.
        component: String,
        /// The character.
        character: char,
        /// Where it is in the component, in bytes.
        offset: usize,
    },

    /// A component is a name Windows reserves for a device, such as `CON` or `nul.txt`.
    #[error("the component {component:?} is a reserved device name")]
    ReservedName {
        /// The component.
        component: String,
    },

    /// A component ends with a dot or a space.
    #[error("the component {component:?} ends with a dot or a space")]
    TrailingDotOrSpace {
        /// The component.
        component: String,
    },

    /// A component is longer than [`SafePath::MAX_COMPONENT_LEN`] bytes.
    #[error(
        "a component is {len} bytes long, more than {}",
        SafePath::MAX_COMPONENT_LEN
    )]
    ComponentTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// The path is longer than [`SafePath::MAX_LEN`] bytes.
    #[error("the path is more than {} bytes long", SafePath::MAX_LEN)]
    TooLong {
        /// Its length in bytes, as far as it was counted.
        len: usize,
    },
}

/// The characters, besides the control characters, that no component may hold.
const FORBIDDEN: [char; 9] = ['/', '\\', ':', '<', '>', '"', '|', '?', '*'];

/// The names Windows reserves for devices, besides `COMn` and `LPTn`.
const RESERVED: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// `component`, cut short to be named in an error.
fn shown(component: &str) -> String {
    component.chars().take(64).collect()
}

/// Checks one component of a [`SafePath`].
fn check_component(component: &str) -> Result<(), SafePathError> {
    if component.is_empty() {
        return Err(SafePathError::EmptyComponent);
    }
    if component.len() > SafePath::MAX_COMPONENT_LEN {
        return Err(SafePathError::ComponentTooLong {
            len: component.len(),
        });
    }
    if component == "." || component == ".." {
        return Err(SafePathError::DotComponent {
            component: component.to_owned(),
        });
    }
    if let Some((offset, character)) = component
        .char_indices()
        .find(|&(_, c)| c.is_control() || FORBIDDEN.contains(&c))
    {
        return Err(SafePathError::Character {
            component: shown(component),
            character,
            offset,
        });
    }
    if component.ends_with(['.', ' ']) {
        return Err(SafePathError::TrailingDotOrSpace {
            component: shown(component),
        });
    }
    if is_reserved(component) {
        return Err(SafePathError::ReservedName {
            component: shown(component),
        });
    }
    Ok(())
}

/// Whether `component` is a device name Windows reserves: the part before its first dot,
/// without the spaces that end it, in any case.
fn is_reserved(component: &str) -> bool {
    let stem = component
        .split_once('.')
        .map_or(component, |(stem, _)| stem)
        .trim_end_matches(' ');
    if RESERVED.iter().any(|name| stem.eq_ignore_ascii_case(name)) {
        return true;
    }
    let mut chars = stem.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let numbered = prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT");
    let rest: Vec<char> = chars.collect();
    numbered && matches!(rest[..], ['0'..='9' | '¹' | '²' | '³'])
}

#[cfg(test)]
mod tests {
    use std::path::{Component, Path};

    use proptest::prelude::*;

    use super::{SafePath, SafePathError};

    // Covers: REQ-SVC-0002
    #[test]
    fn hostile_paths_are_refused() {
        let refused = [
            "",
            "/",
            "a//b",
            "a/",
            "/etc/x",
            "..",
            "../x",
            "a/../../x",
            ".",
            "./x",
            "C:\\x",
            "C:x",
            "c:/x",
            "\\\\server\\share",
            "\\\\?\\C:\\x",
            "a\\b",
            "a\0b",
            "a\nb",
            "a\u{7F}",
            "a\u{85}",
            "x.dcm.",
            "x.dcm ",
            "CON",
            "con.dcm",
            "Nul.tar.gz",
            "AUX .dcm",
            "dir/PRN",
            "COM1",
            "lpt9.txt",
            "COM¹",
            "LPT³.dcm",
            "CONIN$",
            "conout$.x",
            "a<b",
            "a>b",
            "a\"b",
            "a|b",
            "a?b",
            "a*b",
            "x:stream",
        ];
        for path in refused {
            assert!(SafePath::new(path).is_err(), "{path:?} accepted");
        }
        let long = "1".repeat(SafePath::MAX_COMPONENT_LEN + 1);
        assert_eq!(
            SafePath::new(&long),
            Err(SafePathError::ComponentTooLong {
                len: SafePath::MAX_COMPONENT_LEN + 1
            })
        );
        let deep = vec!["a".repeat(200); 6].join("/");
        assert!(matches!(
            SafePath::new(&deep),
            Err(SafePathError::TooLong { .. })
        ));
        assert_eq!(SafePath::new("a//b"), Err(SafePathError::EmptyComponent));
        assert_eq!(
            SafePath::new("a\\b"),
            Err(SafePathError::Character {
                component: "a\\b".to_owned(),
                character: '\\',
                offset: 1,
            })
        );
    }

    #[test]
    fn ordinary_names_are_accepted() {
        let accepted = [
            "1.2.826.0.1.3680043.9.9999.541.1.dcm",
            "ACME/STUDY/1.2.3.dcm",
            ".hidden",
            "...x",
            "CONSOLE",
            "COM10",
            "LPT",
            "con_1.dcm",
            "Grüße.dcm",
            " leading space",
            "a b",
        ];
        for path in accepted {
            let safe = SafePath::new(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
            assert_eq!(safe.as_str(), path);
            assert_eq!(safe.to_string(), path);
        }
        let max = "1".repeat(SafePath::MAX_COMPONENT_LEN);
        assert!(SafePath::new(&max).is_ok());
    }

    #[test]
    fn the_file_name_is_the_last_component_and_can_be_replaced() {
        let path = SafePath::new("a/b/c.dcm").expect("safe");
        assert_eq!(path.file_name(), "c.dcm");
        let other = path.with_file_name("c-1.dcm").expect("safe");
        assert_eq!(other.as_str(), "a/b/c-1.dcm");
        assert!(path.with_file_name("..").is_err());
        assert!(path.with_file_name("x/y").is_err());
        let flat = SafePath::new("c.dcm").expect("safe");
        assert_eq!(flat.file_name(), "c.dcm");
        assert_eq!(flat.with_file_name("d").expect("safe").as_str(), "d");
        assert_eq!(
            SafePath::from_components(std::iter::empty::<&str>()),
            Err(SafePathError::Empty)
        );
    }

    /// Pieces of paths, hostile and not, to be put together.
    fn piece() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("..".to_owned()),
            Just(".".to_owned()),
            Just("/".to_owned()),
            Just("\\".to_owned()),
            Just("C:".to_owned()),
            Just("\\\\server\\share".to_owned()),
            Just("CON".to_owned()),
            Just("nul.txt".to_owned()),
            Just(" ".to_owned()),
            Just("\0".to_owned()),
            Just("1.2.3".to_owned()),
            Just(".dcm".to_owned()),
            "[a-zA-Z0-9._ -]{1,12}",
            any::<String>(),
        ]
    }

    proptest! {
        // Covers: REQ-SVC-0002
        #[test]
        fn an_accepted_path_stays_under_the_directory(
            pieces in prop::collection::vec(piece(), 0..10)
        ) {
            let path = pieces.concat();
            if let Ok(safe) = SafePath::new(&path) {
                let base = Path::new("base").join("dir");
                let joined = base.join(safe.to_path_buf());
                prop_assert!(joined.starts_with(&base), "{joined:?}");
                let below = joined.strip_prefix(&base).expect("under the directory");
                prop_assert!(below.components().count() >= 1);
                for component in below.components() {
                    prop_assert!(
                        matches!(component, Component::Normal(_)),
                        "{component:?} in {joined:?}"
                    );
                }
                prop_assert_eq!(below.components().count(), safe.components().count());
                prop_assert!(safe.as_str().len() <= SafePath::MAX_LEN);
                for component in safe.components() {
                    prop_assert!(component.len() <= SafePath::MAX_COMPONENT_LEN);
                    prop_assert!(SafePath::new(component).is_ok());
                }
            }
        }
    }
}
