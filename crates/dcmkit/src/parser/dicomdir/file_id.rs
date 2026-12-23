//! File IDs: the names of the files of a File-set (PS3.10 §8.2, §8.5, §8.6).

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

/// The File ID of a file of a File-set: one to eight components, each one to eight characters from
/// `A`–`Z`, `0`–`9` and `_` (PS3.10 §8.2, §8.5), such as `SUBDIR1\SUBDIR2\ABCDEFGH`. The
/// components are a path, the last one naming the file and the others the folders it is in;
/// a directory record names its file by them in Referenced File ID (0004,1500)
/// (PS3.3 Table F.3-3).
///
/// `DICOMDIR` is the File ID of the DICOMDIR file itself, of one component, in every File-set
/// (PS3.10 §8.6): no other file has it, nor is any in a folder of that name, so `FileId` refuses
/// both. That File IDs are unique in their File-set, and that none names a folder of another,
/// is the business of the File-set's [`DirectoryBuilder`](super::DirectoryBuilder).
///
/// Its text form ([`Display`](fmt::Display), [`FromStr`]) joins the components with backslashes,
/// as the multiple values of Referenced File ID are (PS3.5 §6.4); [`to_path`](Self::to_path)
/// joins them into a relative path of the platform's.
///
/// # Examples
/// ```
/// use dcmkit::parser::dicomdir::{FileId, FileIdError};
///
/// let id = FileId::new(["SUBDIR1", "SUBDIR2", "ABCDEFGH"])?;
/// assert_eq!(id.to_string(), r"SUBDIR1\SUBDIR2\ABCDEFGH");
/// assert_eq!(id, r"SUBDIR1\SUBDIR2\ABCDEFGH".parse()?);
/// assert_eq!(id.components().last(), Some("ABCDEFGH"));
///
/// assert_eq!(FileId::new(["image.dcm"]), Err(FileIdError::InvalidCharacter { component: 0, character: 'i' }));
/// assert_eq!(FileId::new(["DICOMDIR"]), Err(FileIdError::Reserved));
/// # Ok::<(), FileIdError>(())
/// ```
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId {
    components: Vec<String>,
}

/// Why a [`FileId`] cannot be made of the components given (PS3.10 §8.2, §8.5, §8.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FileIdError {
    /// No component: a File ID has one to eight.
    #[error("a File ID has one to eight components, not none (PS3.10 §8.2)")]
    NoComponent,
    /// More than eight components.
    #[error("a File ID has one to eight components, not {count} (PS3.10 §8.2)")]
    TooManyComponents {
        /// How many there are.
        count: usize,
    },
    /// An empty component: each has one to eight characters.
    #[error("component {component} of the File ID is empty (PS3.10 §8.2)")]
    EmptyComponent {
        /// The index of the component, from zero.
        component: usize,
    },
    /// A component of more than eight characters.
    #[error(
        "component {component} of the File ID has {length} characters, more than eight \
         (PS3.10 §8.2)"
    )]
    ComponentTooLong {
        /// The index of the component, from zero.
        component: usize,
        /// Its length in characters.
        length: usize,
    },
    /// A character other than `A`–`Z`, `0`–`9` and `_`: lowercase letters, spaces, dots and
    /// separators included (PS3.10 §8.5).
    #[error(
        "component {component} of the File ID holds {character:?}, which is not one of A-Z, 0-9 \
         and _ (PS3.10 §8.5)"
    )]
    InvalidCharacter {
        /// The index of the component, from zero.
        component: usize,
        /// The first character not allowed.
        character: char,
    },
    /// `DICOMDIR`, the File ID of the DICOMDIR file (PS3.10 §8.6), or a File ID in a folder of that
    /// name, which the DICOMDIR file is.
    #[error("DICOMDIR is the File ID of the DICOMDIR file and no folder of others (PS3.10 §8.6)")]
    Reserved,
}

impl FileId {
    /// The most components a File ID has (PS3.10 §8.2).
    pub const MAX_COMPONENTS: usize = 8;
    /// The most characters a component has (PS3.10 §8.2).
    pub const MAX_COMPONENT_LEN: usize = 8;
    /// The File ID of the DICOMDIR file, which no other file has (PS3.10 §8.6).
    pub const DICOMDIR: &'static str = "DICOMDIR";

    /// The File ID of `components`, in order: the folders, then the file.
    ///
    /// # Errors
    /// The first rule of PS3.10 §8.2, §8.5 and §8.6 the components break, as a [`FileIdError`]: the
    /// count of components, then each component in order (empty, a character not allowed, too
    /// long), then the reserved name `DICOMDIR`.
    pub fn new<I>(components: I) -> Result<Self, FileIdError>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let mut components = components.into_iter();
        let mut checked = Vec::new();
        while let Some(component) = components.next() {
            let index = checked.len();
            if index == Self::MAX_COMPONENTS {
                // Count the rest without keeping them.
                let count = index + 1 + components.count();
                return Err(FileIdError::TooManyComponents { count });
            }
            checked.push(check_component(index, component.as_ref())?.to_owned());
        }
        match checked.first().map(String::as_str) {
            None => return Err(FileIdError::NoComponent),
            Some(Self::DICOMDIR) => return Err(FileIdError::Reserved),
            Some(_) => {}
        }
        Ok(Self {
            components: checked,
        })
    }

    /// A File ID known to be valid: components made by the builder.
    pub(in crate::parser) fn from_valid(components: Vec<String>) -> Self {
        debug_assert!(Self::new(&components).is_ok(), "{components:?}");
        Self { components }
    }

    /// The components, the folders first and the file last.
    pub fn components(&self) -> impl ExactSizeIterator<Item = &str> + DoubleEndedIterator {
        self.components.iter().map(String::as_str)
    }

    /// The components, as owned by the File ID.
    pub(in crate::parser) fn parts(&self) -> &[String] {
        &self.components
    }

    /// The path of the file relative to the root of its File-set, the components joined by the
    /// platform's separator: where to put the file the File ID names, beside the DICOMDIR file.
    #[must_use]
    pub fn to_path(&self) -> PathBuf {
        self.components.iter().collect()
    }
}

/// `component`, the one at `index`, if it is one to eight characters from `A`–`Z`, `0`–`9` and `_`
/// (PS3.10 §8.2, §8.5).
fn check_component(index: usize, component: &str) -> Result<&str, FileIdError> {
    if component.is_empty() {
        return Err(FileIdError::EmptyComponent { component: index });
    }
    if let Some(character) = component.chars().find(|&c| !is_file_id_character(c)) {
        return Err(FileIdError::InvalidCharacter {
            component: index,
            character,
        });
    }
    // Every character allowed is one byte long.
    if component.len() > FileId::MAX_COMPONENT_LEN {
        return Err(FileIdError::ComponentTooLong {
            component: index,
            length: component.len(),
        });
    }
    Ok(component)
}

/// Whether `c` may be in a File ID or a File-set ID: `A`–`Z`, `0`–`9` or `_` (PS3.10 §8.5).
pub(in crate::parser) const fn is_file_id_character(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'
}

impl fmt::Display for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.components.join("\\"))
    }
}

impl fmt::Debug for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileId({self})")
    }
}

impl FromStr for FileId {
    type Err = FileIdError;

    /// The File ID of `text`, its components separated by backslashes.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(text.split('\\'))
    }
}

#[cfg(test)]
mod tests {
    use super::{FileId, FileIdError};

    #[test]
    fn a_file_id_has_one_to_eight_components_of_one_to_eight_characters() {
        // Covers: REQ-PARSE-0015
        let longest = ["ABCDEFGH"; 8];
        assert_eq!(FileId::new(longest).expect("valid").components().len(), 8);
        assert!(FileId::new(["A_0", "Z9"]).is_ok());
        assert_eq!(
            FileId::new(["A"; 10]),
            Err(FileIdError::TooManyComponents { count: 10 })
        );
        assert_eq!(
            FileId::new(Vec::<&str>::new()),
            Err(FileIdError::NoComponent)
        );
        assert_eq!(
            FileId::new(["A", ""]),
            Err(FileIdError::EmptyComponent { component: 1 })
        );
        assert_eq!(
            FileId::new(["ABCDEFGHI"]),
            Err(FileIdError::ComponentTooLong {
                component: 0,
                length: 9
            })
        );
    }

    #[test]
    fn a_file_id_holds_only_uppercase_letters_digits_and_underscores() {
        // Covers: REQ-PARSE-0015
        for (component, character) in [
            ("abc", 'a'),
            ("A B", ' '),
            ("A.DCM", '.'),
            ("A/B", '/'),
            ("A\\B", '\\'),
            ("É", 'É'),
            ("A-B", '-'),
        ] {
            assert_eq!(
                FileId::new([component]),
                Err(FileIdError::InvalidCharacter {
                    component: 0,
                    character
                }),
                "{component:?}"
            );
        }
        // A multi-byte character is one character, which is refused before the length counts.
        assert_eq!(
            FileId::new(["ÄÄÄÄÄ"]),
            Err(FileIdError::InvalidCharacter {
                component: 0,
                character: 'Ä'
            })
        );
    }

    #[test]
    fn dicomdir_is_reserved_at_the_top_only() {
        // Covers: REQ-PARSE-0015
        assert_eq!(FileId::new(["DICOMDIR"]), Err(FileIdError::Reserved));
        assert_eq!(FileId::new(["DICOMDIR", "A"]), Err(FileIdError::Reserved));
        assert!(FileId::new(["A", "DICOMDIR"]).is_ok());
        assert!(FileId::new(["DICOMDI"]).is_ok());
    }

    #[test]
    fn the_text_form_joins_the_components_with_backslashes() {
        let id: FileId = r"P0000001\S0000001".parse().expect("valid");
        assert_eq!(id.to_string(), r"P0000001\S0000001");
        assert_eq!(format!("{id:?}"), r"FileId(P0000001\S0000001)");
        assert_eq!(
            id.to_path(),
            std::path::Path::new("P0000001").join("S0000001")
        );
        assert_eq!(
            "".parse::<FileId>(),
            Err(FileIdError::EmptyComponent { component: 0 })
        );
    }
}
