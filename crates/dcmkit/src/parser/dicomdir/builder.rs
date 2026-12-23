//! Building a DICOMDIR from a tree of directory records (PS3.3 Annex F, PS3.10 §8).

use std::collections::HashMap;
use std::fmt;

use crate::core::{Tag, Uid, UidGenError, Vr};
use crate::dictionary::{tags, uids};
use crate::encoding::TransferSyntax;
use crate::object::dicomdir::RecordType;
use crate::object::{DataElement, Dataset, DicomFile, FileMeta};

use super::file_id::{FileId, is_file_id_character};
use super::{Holder, Link, Links};
use crate::parser::error::WriteError;
use crate::parser::writer::{WriteOptions, Written, write_file_with};

/// The elements of a directory record that the builder writes itself, which the keys given for
/// one shall not hold (PS3.3 Table F.3-3): the offsets, the Record In-use Flag, the Directory
/// Record Type, the Referenced File ID; the offsets no record holds, which would name a position
/// the builder cannot know: those of the top-level data set, and the retired offset of a
/// multi-referenced record; and the other attributes of the top-level data set, which the builder
/// writes there: File-set ID, File-set Consistency Flag and Directory Record Sequence.
const RECORD_ELEMENTS: [Tag; 11] = [
    tags::FILE_SET_ID,
    tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
    tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
    tags::FILE_SET_CONSISTENCY_FLAG,
    tags::DIRECTORY_RECORD_SEQUENCE,
    tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD,
    tags::RECORD_IN_USE_FLAG,
    tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
    tags::DIRECTORY_RECORD_TYPE,
    tags::REFERENCED_FILE_ID,
    tags::MRDR_DIRECTORY_RECORD_OFFSET,
];

/// Record In-use Flag (0004,1410): FFFFH, the record is in use (PS3.3 Table F.3-3).
const IN_USE: u16 = 0xFFFF;
/// File-set Consistency Flag (0004,1212): 0000H, no known inconsistencies (PS3.3 Table F.3-3).
const CONSISTENT: u16 = 0x0000;
/// The longest File-set ID (PS3.10 §8.1).
const MAX_FILE_SET_ID_LEN: usize = 16;
/// The largest number of an automatic File ID component: seven decimal digits after its letter.
const MAX_COMPONENT_NUMBER: u32 = 9_999_999;

/// A directory record of a [`DirectoryBuilder`]: what [`add_root`](DirectoryBuilder::add_root)
/// and [`add_child`](DirectoryBuilder::add_child) return, to name it in later calls. Records are
/// numbered from zero in the order they were added; an id names a record only of the builder that
/// made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordId(usize);

impl RecordId {
    /// The record's number: how many records were added to its builder before it.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0
    }
}

impl fmt::Display for RecordId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "record {}", self.0)
    }
}

/// Why a [`DirectoryBuilder`] refuses a call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DirectoryError {
    /// PS3.3 Table F.4-1 does not let a record of type `child` be in the lower-level directory
    /// entity of a record of type `parent`, or, for `None`, in the root directory entity.
    #[error(
        "a {child} record may not be {} (PS3.3 Table F.4-1)",
        match parent {
            Some(parent) => format!("under a {parent} record"),
            None => "in the root directory entity".to_owned(),
        }
    )]
    NotAllowed {
        /// The type of the record it was to go under; `None` for the root directory entity.
        parent: Option<RecordType>,
        /// The type of the record refused.
        child: RecordType,
    },
    /// The id names no record of this builder.
    #[error("{record} is not a record of this directory")]
    NoSuchRecord {
        /// The id given.
        record: RecordId,
    },
    /// The keys given for a record hold an element the builder writes itself, or an offset it
    /// cannot: an offset, (0004,1200), (0004,1202), (0004,1400), (0004,1420) or the retired
    /// (0004,1504); Record In-use Flag (0004,1410); Directory Record Type (0004,1430), which the
    /// record's [`RecordType`] gives; Referenced File ID (0004,1500), which
    /// [`set_file_id`](DirectoryBuilder::set_file_id) and
    /// [`assign_file_id`](DirectoryBuilder::assign_file_id) set; or an attribute of the top-level
    /// data set, File-set ID (0004,1130), File-set Consistency Flag (0004,1212) or Directory
    /// Record Sequence (0004,1220).
    #[error("the keys of a directory record hold {tag}, which the directory writes itself")]
    ReservedElement {
        /// The element's tag.
        tag: Tag,
    },
    /// A PRIVATE record without a Private Record UID (0004,1432), which defines its type and is
    /// required of it (PS3.3 Table F.3-3).
    #[error("a PRIVATE record requires a Private Record UID (0004,1432) (PS3.3 Table F.3-3)")]
    MissingPrivateRecordUid,
    /// The File ID is that of another file of the File-set, where File IDs are unique (PS3.10
    /// §8.2) and each file is referenced by one record at most (PS3.3 Table F.3-3).
    #[error("the File ID {file_id} is already that of {record}")]
    FileIdTaken {
        /// The File ID given.
        file_id: FileId,
        /// The record that has it.
        record: RecordId,
    },
    /// The File ID names a file where the File-set has a folder, or a folder where it has a file:
    /// one of `file_id` and `other` is a leading part of the other.
    #[error("the File ID {file_id} clashes with {other}: one names a folder the other is in")]
    FileIdClash {
        /// The File ID given.
        file_id: FileId,
        /// The File ID it clashes with.
        other: FileId,
    },
    /// The record already references a file.
    #[error("{record} already references the file {file_id}")]
    FileIdAlreadySet {
        /// The record.
        record: RecordId,
        /// Its File ID.
        file_id: FileId,
    },
    /// An automatic File ID has a component per level of the record tree, and the record is
    /// deeper than the eight components a File ID has at most (PS3.10 §8.2).
    #[error(
        "{record} is at depth {depth} of the record tree, deeper than the eight components of a \
         File ID (PS3.10 §8.2)"
    )]
    TooDeep {
        /// The record.
        record: RecordId,
        /// Its depth: 1 for a record of the root directory entity.
        depth: usize,
    },
    /// Every number of an automatic File ID component in a folder is taken: ten million records of
    /// one kind under one record.
    #[error("no automatic File ID component is left for {record}")]
    NoComponentLeft {
        /// The record.
        record: RecordId,
    },
    /// A File-set ID longer than sixteen characters (PS3.10 §8.1).
    #[error("a File-set ID has at most 16 characters, not {length} (PS3.10 §8.1)")]
    FileSetIdTooLong {
        /// Its length in characters.
        length: usize,
    },
    /// A File-set ID holding a character other than `A`–`Z`, `0`–`9` and `_` (PS3.10 §8.5).
    #[error("a File-set ID holds {character:?}, which is not one of A-Z, 0-9 and _ (PS3.10 §8.5)")]
    FileSetIdCharacter {
        /// The first character not allowed.
        character: char,
    },
}

/// The kind of component an automatic File ID gives a record: its letter, and which counter of
/// the folder numbers it.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Patient,
    Study,
    Series,
    Other,
}

impl Kind {
    fn of(record_type: RecordType) -> Self {
        match record_type {
            RecordType::Patient => Self::Patient,
            RecordType::Study => Self::Study,
            RecordType::Series => Self::Series,
            _ => Self::Other,
        }
    }

    const fn letter(self) -> char {
        match self {
            Self::Patient => 'P',
            Self::Study => 'S',
            Self::Series => 'E',
            Self::Other => 'I',
        }
    }

    const fn counter(self) -> usize {
        self as usize
    }
}

/// The last number given to an automatic component of each [`Kind`], in one folder.
type Counters = [u32; 4];

/// What an automatic component is for: a folder may hold others' files, a file may not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    Folder,
    File,
}

/// One directory record of the builder.
#[derive(Debug, Clone)]
struct Node<'a> {
    record_type: RecordType,
    keys: Dataset<'a>,
    parent: Option<usize>,
    children: Vec<usize>,
    file_id: Option<FileId>,
    /// The component of the folder automatic File IDs of the records under this one are in,
    /// once one was needed.
    folder: Option<String>,
    /// The numbers given in that folder.
    counters: Counters,
}

/// Builds a DICOMDIR — a Media Storage Directory, the Basic Directory IOD of PS3.3 Annex F — from
/// a tree of directory records, and writes it with each record offset right.
///
/// Records go in one at a time, each under the root directory entity
/// ([`add_root`](Self::add_root)) or under a record added before
/// ([`add_child`](Self::add_child)); either checks against PS3.3 Table F.4-1 that a record of its
/// [`RecordType`] may be there. A record's keys are the elements given with it, written as they
/// are; the builder writes the elements that make the structure. A record that references a file
/// gets its File ID from the caller ([`set_file_id`](Self::set_file_id)) or from the builder
/// ([`assign_file_id`](Self::assign_file_id)), unique in the File-set either way. Then
/// [`write`](Self::write) writes the DICOMDIR file.
///
/// # What the builder writes
/// - The File Meta Information of PS3.10 §7.1, with Media Storage SOP Class UID (0002,0002) the
///   Media Storage Directory Storage SOP Class and Media Storage SOP Instance UID (0002,0003) the
///   File-set UID (PS3.10 §8.6, PS3.3 §F.3.2.1), in Explicit VR Little Endian, as is the data set
///   (PS3.10 §8.6).
/// - File-set ID (0004,1130), empty unless [`set_file_set_id`](Self::set_file_set_id) gives one
///   (PS3.3 Table F.3-2); File-set Consistency Flag (0004,1212), 0000H; and the offsets of the
///   first and the last record of the root directory entity, (0004,1200) and (0004,1202)
///   (PS3.3 Table F.3-3).
/// - The Directory Record Sequence (0004,1220), the records in depth-first pre-order: each record,
///   then the records under it, then the next record of its entity. Each one holds the offsets of
///   the next record of its entity (0004,1400) and of the first record under it (0004,1420), zero
///   where there is none; Record In-use Flag (0004,1410), FFFFH; Directory Record Type
///   (0004,1430); and Referenced File ID (0004,1500) if it references a file (PS3.3 Table F.3-3).
///
/// Each offset is the position of the record's Item tag in the file, counted from the first byte
/// of the File Preamble, as the file writer computes them for a DICOMDIR it rewrites
/// ([`write_file`](crate::parser::write_file)).
///
/// The keys a record needs, those of PS3.3 §F.5 for its type, the Referenced SOP Class, Instance
/// and Transfer Syntax UIDs in File (0004,1510)–(0004,1512) of a record that references a file,
/// and Specific Character Set (0008,0005) where its keys need one, are the caller's to give; the
/// builder checks only that a PRIVATE record has its Private Record UID (0004,1432).
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::Dataset;
/// use dcmkit::object::dicomdir::Directory;
/// use dcmkit::parser::dicomdir::{DirectoryBuilder, FileId, RecordType};
/// use dcmkit::parser::{WriteOptions, read_file};
///
/// let mut builder = DirectoryBuilder::new()?;
/// let mut keys = Dataset::new();
/// keys.set_str(tags::PATIENT_ID, "12345")?;
/// let patient = builder.add_root(RecordType::Patient, keys)?;
/// let study = builder.add_child(patient, RecordType::Study, Dataset::new())?;
/// let series = builder.add_child(study, RecordType::Series, Dataset::new())?;
/// let image = builder.add_child(series, RecordType::Image, Dataset::new())?;
/// assert_eq!(builder.assign_file_id(image)?.to_string(), r"P0000001\S0000001\E0000001\I0000001");
/// let report = builder.add_child(series, RecordType::SrDocument, Dataset::new())?;
/// builder.set_file_id(report, FileId::new(["REPORTS", "SR1"])?)?;
///
/// // A study is under a patient, not in the root directory entity.
/// assert!(builder.add_root(RecordType::Study, Dataset::new()).is_err());
///
/// let written = builder.write(WriteOptions::new())?;
/// let file = read_file(&written.bytes)?;
/// let directory = Directory::new(&file, written.bytes.len() as u64, None);
/// assert!(directory.is_consistent());
/// let patient = directory.roots().next().expect("the patient");
/// assert_eq!(patient.known_record_type(), Some(RecordType::Patient));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct DirectoryBuilder<'a> {
    file_set_uid: Uid,
    file_set_id: String,
    nodes: Vec<Node<'a>>,
    roots: Vec<usize>,
    /// The numbers given to automatic components in the root folder of the File-set.
    root_counters: Counters,
    /// Each File ID of the File-set, with the record that references the file.
    files: HashMap<Vec<String>, usize>,
    /// Each folder of the File-set, a leading part of a File ID, with how many File IDs it leads.
    folders: HashMap<Vec<String>, usize>,
}

impl<'a> DirectoryBuilder<'a> {
    /// An empty directory of a new File-set, whose File-set UID is generated
    /// ([`Uid::generate`], PS3.5 §B.2). A File-set UID does not change once given (PS3.10 §8.1):
    /// to write the directory of an existing File-set, use
    /// [`with_file_set_uid`](Self::with_file_set_uid).
    ///
    /// # Errors
    /// [`UidGenError`] if the operating system's random number generator fails.
    pub fn new() -> Result<Self, UidGenError> {
        Ok(Self::with_file_set_uid(Uid::generate()?))
    }

    /// An empty directory of the File-set whose File-set UID is `file_set_uid`, written as the
    /// SOP Instance UID of the DICOMDIR (PS3.10 §8.6).
    #[must_use]
    pub fn with_file_set_uid(file_set_uid: Uid) -> Self {
        Self {
            file_set_uid,
            file_set_id: String::new(),
            nodes: Vec::new(),
            roots: Vec::new(),
            root_counters: Counters::default(),
            files: HashMap::new(),
            folders: HashMap::new(),
        }
    }

    /// The File-set UID.
    #[must_use]
    pub const fn file_set_uid(&self) -> &Uid {
        &self.file_set_uid
    }

    /// Sets File-set ID (0004,1130): a label of up to sixteen characters from `A`–`Z`, `0`–`9` and
    /// `_` (PS3.10 §8.1, §8.5), written empty unless set. An empty `id` clears it.
    ///
    /// # Errors
    /// [`DirectoryError::FileSetIdCharacter`] for a character not allowed, and then
    /// [`DirectoryError::FileSetIdTooLong`] for more than sixteen.
    pub fn set_file_set_id(&mut self, id: &str) -> Result<(), DirectoryError> {
        if let Some(character) = id.chars().find(|&c| !is_file_id_character(c)) {
            return Err(DirectoryError::FileSetIdCharacter { character });
        }
        if id.len() > MAX_FILE_SET_ID_LEN {
            return Err(DirectoryError::FileSetIdTooLong { length: id.len() });
        }
        id.clone_into(&mut self.file_set_id);
        Ok(())
    }

    /// Adds a record of `record_type` with the elements of `keys` to the root directory entity,
    /// after the records added there before.
    ///
    /// # Errors
    /// - [`DirectoryError::NotAllowed`] if PS3.3 Table F.4-1 does not let the type be there:
    ///   PATIENT, HANGING PROTOCOL, PALETTE, IMPLANT, IMPLANT ASSY, IMPLANT GROUP, INVENTORY and
    ///   PRIVATE may be.
    /// - [`DirectoryError::ReservedElement`] if `keys` hold an element the builder writes.
    /// - [`DirectoryError::MissingPrivateRecordUid`] for a PRIVATE record without one.
    pub fn add_root(
        &mut self,
        record_type: RecordType,
        keys: Dataset<'a>,
    ) -> Result<RecordId, DirectoryError> {
        self.add(None, record_type, keys)
    }

    /// Adds a record of `record_type` with the elements of `keys` to the lower-level directory
    /// entity of `parent`, after the records added there before.
    ///
    /// # Errors
    /// - [`DirectoryError::NoSuchRecord`] if `parent` is not a record of this builder.
    /// - [`DirectoryError::NotAllowed`] if PS3.3 Table F.4-1 does not let the type be under a
    ///   record of `parent`'s type ([`RecordType::lower_level`]).
    /// - [`DirectoryError::ReservedElement`] if `keys` hold an element the builder writes.
    /// - [`DirectoryError::MissingPrivateRecordUid`] for a PRIVATE record without one.
    pub fn add_child(
        &mut self,
        parent: RecordId,
        record_type: RecordType,
        keys: Dataset<'a>,
    ) -> Result<RecordId, DirectoryError> {
        let parent = self.index(parent)?;
        self.add(Some(parent), record_type, keys)
    }

    fn add(
        &mut self,
        parent: Option<usize>,
        record_type: RecordType,
        keys: Dataset<'a>,
    ) -> Result<RecordId, DirectoryError> {
        let parent_type = parent
            .and_then(|parent| self.nodes.get(parent))
            .map(|node| node.record_type);
        if !record_type.may_be_under(parent_type) {
            return Err(DirectoryError::NotAllowed {
                parent: parent_type,
                child: record_type,
            });
        }
        if let Some(&tag) = RECORD_ELEMENTS.iter().find(|&&tag| keys.get(tag).is_some()) {
            return Err(DirectoryError::ReservedElement { tag });
        }
        if record_type == RecordType::Private && !has_value(&keys, tags::PRIVATE_RECORD_UID) {
            return Err(DirectoryError::MissingPrivateRecordUid);
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            record_type,
            keys,
            parent,
            children: Vec::new(),
            file_id: None,
            folder: None,
            counters: Counters::default(),
        });
        match parent.and_then(|parent| self.nodes.get_mut(parent)) {
            Some(node) => node.children.push(index),
            None => self.roots.push(index),
        }
        Ok(RecordId(index))
    }

    /// The File ID of the file `record` references, if it references one.
    #[must_use]
    pub fn file_id(&self, record: RecordId) -> Option<&FileId> {
        self.nodes.get(record.0)?.file_id.as_ref()
    }

    /// Makes `record` reference the file `file_id`, which its Referenced File ID (0004,1500) will
    /// name.
    ///
    /// File IDs are unique in a File-set (PS3.10 §8.2), and a file is referenced by one record at
    /// most (PS3.3 Table F.3-3); since a File ID is a path, none may name a folder of another
    /// either. An automatic File ID given before is checked against as any other: give your own
    /// first to keep the builder's out of their way.
    ///
    /// # Errors
    /// - [`DirectoryError::NoSuchRecord`] if `record` is not a record of this builder.
    /// - [`DirectoryError::FileIdAlreadySet`] if it references a file already.
    /// - [`DirectoryError::FileIdTaken`] if another record references `file_id`.
    /// - [`DirectoryError::FileIdClash`] if `file_id` names a folder of another File ID, or another
    ///   names a folder of it.
    pub fn set_file_id(&mut self, record: RecordId, file_id: FileId) -> Result<(), DirectoryError> {
        let index = self.unreferenced(record)?;
        self.register(index, file_id)
    }

    /// Makes `record` reference a file whose File ID the builder chooses, and returns it.
    ///
    /// The File ID mirrors the record tree: a component per level, from the root directory entity
    /// down to `record`. Each is a letter, `P` for a PATIENT record, `S` for a STUDY, `E` for a
    /// SERIES and `I` for any other type, and seven digits that number the records of that letter
    /// in their folder from 1, such as `P0000001\S0000002\E0000001\I0000014`. A number that would
    /// make a File ID equal to one given, or a folder of one given, or one given a folder of it,
    /// is skipped. A record that both references a file and has records under it that do gets one
    /// component for the file and another for their folder. PS3.10 §8.2 attaches no meaning to the
    /// components, and neither should a reader: the scheme names files, nothing more.
    ///
    /// # Errors
    /// - [`DirectoryError::NoSuchRecord`] if `record` is not a record of this builder.
    /// - [`DirectoryError::FileIdAlreadySet`] if it references a file already.
    /// - [`DirectoryError::TooDeep`] if it is deeper than eight levels, a File ID's components.
    /// - [`DirectoryError::NoComponentLeft`] if a folder on its path has used every number.
    pub fn assign_file_id(&mut self, record: RecordId) -> Result<&FileId, DirectoryError> {
        let index = self.unreferenced(record)?;
        let mut chain = Vec::new();
        let mut at = self.nodes.get(index).and_then(|node| node.parent);
        while let Some(ancestor) = at {
            chain.push(ancestor);
            at = self.nodes.get(ancestor).and_then(|node| node.parent);
        }
        chain.reverse();
        let depth = chain.len() + 1;
        if depth > FileId::MAX_COMPONENTS {
            return Err(DirectoryError::TooDeep { record, depth });
        }

        let mut path: Vec<String> = Vec::with_capacity(depth);
        for &ancestor in &chain {
            let reused = self
                .nodes
                .get(ancestor)
                .and_then(|node| node.folder.clone())
                .filter(|folder| !self.is_file(&path, folder));
            // None yet, or one that a File ID given since has taken: draw one.
            let folder = if let Some(folder) = reused {
                folder
            } else {
                let folder = self.draw(ancestor, &path, Use::Folder, record)?;
                if let Some(node) = self.nodes.get_mut(ancestor) {
                    node.folder = Some(folder.clone());
                }
                folder
            };
            path.push(folder);
        }
        let file = self.draw(index, &path, Use::File, record)?;
        path.push(file);
        self.register(index, FileId::from_valid(path))?;
        self.file_id(record)
            .ok_or(DirectoryError::NoSuchRecord { record })
    }

    /// Whether `folder` followed by `component` is a File ID of the File-set.
    fn is_file(&self, folder: &[String], component: &str) -> bool {
        let mut path = folder.to_vec();
        path.push(component.to_owned());
        self.files.contains_key(&path)
    }

    /// A new automatic component for `index` in `folder`, the folder its parent's records are in,
    /// for `purpose`, numbered by the parent's counter of its kind; `record` names it for an
    /// error.
    fn draw(
        &mut self,
        index: usize,
        folder: &[String],
        purpose: Use,
        record: RecordId,
    ) -> Result<String, DirectoryError> {
        let Some(node) = self.nodes.get(index) else {
            return Err(DirectoryError::NoSuchRecord { record });
        };
        let (kind, parent) = (Kind::of(node.record_type), node.parent);
        let counters = match parent {
            Some(parent) => self.nodes.get_mut(parent).map(|node| &mut node.counters),
            None => Some(&mut self.root_counters),
        };
        let Some(counter) = counters.and_then(|counters| counters.get_mut(kind.counter())) else {
            return Err(DirectoryError::NoSuchRecord { record });
        };
        let mut path = folder.to_vec();
        loop {
            if *counter >= MAX_COMPONENT_NUMBER {
                return Err(DirectoryError::NoComponentLeft { record });
            }
            *counter += 1;
            let component = format!("{}{:07}", kind.letter(), *counter);
            path.push(component.clone());
            let free = !self.files.contains_key(&path)
                && (purpose == Use::Folder || !self.folders.contains_key(&path));
            path.pop();
            if free {
                return Ok(component);
            }
        }
    }

    /// The index of `record`, which references no file yet.
    fn unreferenced(&self, record: RecordId) -> Result<usize, DirectoryError> {
        let index = self.index(record)?;
        match self.nodes.get(index).and_then(|node| node.file_id.clone()) {
            Some(file_id) => Err(DirectoryError::FileIdAlreadySet { record, file_id }),
            None => Ok(index),
        }
    }

    /// The index of `record` in the builder.
    fn index(&self, record: RecordId) -> Result<usize, DirectoryError> {
        if record.0 < self.nodes.len() {
            Ok(record.0)
        } else {
            Err(DirectoryError::NoSuchRecord { record })
        }
    }

    /// Checks that a record could be made to reference `file_id`
    /// ([`set_file_id`](Self::set_file_id)) without changing anything: that no record references
    /// it already, and that it names no folder of another File ID, nor another one a folder of it.
    /// What checks a record's File ID before the record is added.
    ///
    /// # Errors
    /// - [`DirectoryError::FileIdTaken`] if a record references `file_id`.
    /// - [`DirectoryError::FileIdClash`] if `file_id` names a folder of another File ID, or another
    ///   names a folder of it.
    pub(crate) fn check_file_id(&self, file_id: &FileId) -> Result<(), DirectoryError> {
        let parts = file_id.parts();
        if let Some(&holder) = self.files.get(parts) {
            return Err(DirectoryError::FileIdTaken {
                file_id: file_id.clone(),
                record: RecordId(holder),
            });
        }
        let clash = if self.folders.contains_key(parts) {
            // The least, so that the error does not depend on the order of a hash map.
            self.files
                .keys()
                .filter(|other| other.starts_with(parts))
                .min()
                .cloned()
        } else {
            (1..parts.len())
                .filter_map(|n| parts.get(..n))
                .find(|folder| self.files.contains_key(*folder))
                .map(<[String]>::to_vec)
        };
        if let Some(other) = clash {
            return Err(DirectoryError::FileIdClash {
                file_id: file_id.clone(),
                other: FileId::from_valid(other),
            });
        }
        Ok(())
    }

    /// Makes record `index` reference `file_id`, unique in the File-set and clashing with no
    /// folder.
    fn register(&mut self, index: usize, file_id: FileId) -> Result<(), DirectoryError> {
        self.check_file_id(&file_id)?;
        let parts = file_id.parts();
        for folder in (1..parts.len()).filter_map(|n| parts.get(..n)) {
            *self.folders.entry(folder.to_vec()).or_default() += 1;
        }
        self.files.insert(parts.to_vec(), index);
        if let Some(node) = self.nodes.get_mut(index) {
            node.file_id = Some(file_id);
        }
        Ok(())
    }

    /// Writes the DICOMDIR file: the File Meta Information, then the data set in Explicit VR
    /// Little Endian (PS3.10 §8.6), its records in depth-first pre-order and each offset the
    /// position of the record it names (see [what the builder writes](Self#what-the-builder-writes)).
    ///
    /// `options` are those of [`write_file`](crate::parser::write_file): the implementation
    /// identity, the sequence and item length forms, what is done with elements a stored data set
    /// shall not hold in the keys. The writer leaves out, by default, and reports such elements in
    /// [`Written::warnings`].
    ///
    /// # Errors
    /// What [`write_file`](crate::parser::write_file) refuses of the keys: values left unread, a
    /// data set read in part, a value that cannot be encoded. [`WriteError::DirectoryOffset`] if a
    /// record lands more than 4 GiB into the file, where an offset cannot name it.
    pub fn write(&self, options: WriteOptions) -> Result<Written, WriteError> {
        let (file, links) = self.to_file();
        write_file_with(
            &file,
            TransferSyntax::ExplicitVrLittleEndian,
            options,
            None,
            Some(links),
        )
    }

    /// The DICOMDIR as a file to write, with its offsets zero, and the links the offsets are to
    /// name, by the records' indices in the Directory Record Sequence.
    fn to_file(&self) -> (DicomFile<'a>, Links) {
        // Depth-first pre-order, without recursion: a tree of PRIVATE records may be deep.
        let mut order = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<usize> = self.roots.iter().rev().copied().collect();
        while let Some(index) = stack.pop() {
            order.push(index);
            if let Some(node) = self.nodes.get(index) {
                stack.extend(node.children.iter().rev());
            }
        }
        let mut position = vec![0; self.nodes.len()];
        for (at, &index) in order.iter().enumerate() {
            if let Some(slot) = position.get_mut(index) {
                *slot = at;
            }
        }
        let at = |index: usize| position.get(index).copied().unwrap_or_default();

        let mut links = Vec::new();
        let mut entity = |holder: Holder, records: &[usize]| {
            let (Some(&first), Some(&last)) = (records.first(), records.last()) else {
                return;
            };
            if holder == Holder::Root {
                links.push(Link {
                    holder,
                    tag: tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
                    target: at(first),
                });
                links.push(Link {
                    holder,
                    tag: tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
                    target: at(last),
                });
            } else {
                links.push(Link {
                    holder,
                    tag: tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
                    target: at(first),
                });
            }
            for pair in records.windows(2) {
                if let [record, next] = *pair {
                    links.push(Link {
                        holder: Holder::Record(at(record)),
                        tag: tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD,
                        target: at(next),
                    });
                }
            }
        };
        entity(Holder::Root, &self.roots);
        for (index, node) in self.nodes.iter().enumerate() {
            entity(Holder::Record(at(index)), &node.children);
        }

        let records = order
            .iter()
            .filter_map(|&index| self.nodes.get(index))
            .map(Node::to_record)
            .collect();
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::bytes(
            tags::FILE_SET_ID,
            Vr::Cs,
            code_string(&[self.file_set_id.as_str()]),
        ));
        for tag in [
            tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
            tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        ] {
            dataset.insert(offset(tag));
        }
        dataset.insert(DataElement::bytes(
            tags::FILE_SET_CONSISTENCY_FLAG,
            Vr::Us,
            CONSISTENT.to_le_bytes().to_vec(),
        ));
        dataset.insert(DataElement::sequence(
            tags::DIRECTORY_RECORD_SEQUENCE,
            records,
        ));

        let mut meta = Dataset::new();
        meta.insert(DataElement::bytes(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            Vr::Ui,
            uids::MEDIA_STORAGE_DIRECTORY_STORAGE.as_bytes().to_vec(),
        ));
        meta.insert(DataElement::bytes(
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            Vr::Ui,
            self.file_set_uid.as_bytes().to_vec(),
        ));
        (
            DicomFile::new(FileMeta::new(meta), dataset),
            Links::new(links),
        )
    }
}

impl<'a> Node<'a> {
    /// The record's item: its keys, and the elements the builder writes, its offsets zero.
    fn to_record(&self) -> Dataset<'a> {
        let mut record = self.keys.clone();
        record.set_item_offset(None);
        record.insert(offset(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD));
        record.insert(DataElement::bytes(
            tags::RECORD_IN_USE_FLAG,
            Vr::Us,
            IN_USE.to_le_bytes().to_vec(),
        ));
        record.insert(offset(
            tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
        ));
        record.insert(DataElement::bytes(
            tags::DIRECTORY_RECORD_TYPE,
            Vr::Cs,
            code_string(&[self.record_type.as_str()]),
        ));
        if let Some(file_id) = &self.file_id {
            let components: Vec<&str> = file_id.components().collect();
            record.insert(DataElement::bytes(
                tags::REFERENCED_FILE_ID,
                Vr::Cs,
                code_string(&components),
            ));
        }
        record
    }
}

/// An offset attribute of value zero, to be written anew.
fn offset(tag: Tag) -> DataElement<'static> {
    DataElement::bytes(tag, Vr::Ul, 0_u32.to_le_bytes().to_vec())
}

/// The value of a CS element of `values`: joined by backslashes, padded with a space to an even
/// length (PS3.5 §6.2, §6.4).
fn code_string(values: &[&str]) -> Vec<u8> {
    let mut value = values.join("\\").into_bytes();
    if value.len() % 2 == 1 {
        value.push(b' ');
    }
    value
}

/// Whether `dataset` holds `tag` with a value that is not only padding.
fn has_value(dataset: &Dataset<'_>, tag: Tag) -> bool {
    dataset
        .get(tag)
        .and_then(DataElement::value_bytes)
        .is_some_and(|value| value.iter().any(|&b| b != 0 && b != b' '))
}

#[cfg(test)]
mod tests;
