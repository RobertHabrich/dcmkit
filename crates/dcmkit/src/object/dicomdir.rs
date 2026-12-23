//! The directory of a DICOMDIR as a tree of records (PS3.3 Annex F, PS3.10 §8): [`Directory`].
//!
//! A DICOMDIR's Basic Directory IOD holds its directory records as the items of the Directory
//! Record Sequence (0004,1220), and links them by byte offsets (PS3.3 §F.3.2.2, Table F.3-3):
//! Offset of the First Directory Record of the Root Directory Entity (0004,1200) names the first
//! record of the top level, each record's Offset of the Next Directory Record (0004,1400) the
//! next record of the same level, and its Offset of Referenced Lower-Level Directory Entity
//! (0004,1420) the first record of the level below it. Each offset is the position of the
//! record's Item tag counted from the first byte of the file, File Preamble and `DICM` prefix
//! included; zero means "none". The model follows them to a tree, using the offset at which the
//! reader found each item ([`Dataset::item_offset`]).
//!
//! A directory that does not hold together is no failure: what does not resolve is reported as a
//! [`DirectoryDiagnostic`] and left out, and the rest of the tree is built all the same.

use std::collections::HashMap;
use std::fmt;

use crate::core::{Tag, Vr};
use crate::dictionary::tags::{
    DIRECTORY_RECORD_SEQUENCE, DIRECTORY_RECORD_TYPE,
    OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
    OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
    OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
    OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, REFERENCED_FILE_ID, REFERENCED_SOP_CLASS_UID_IN_FILE,
    REFERENCED_SOP_INSTANCE_UID_IN_FILE, REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE,
};
use crate::dictionary::uids;

use crate::object::dataset::Dataset;
use crate::object::element::Value;
use crate::object::file::DicomFile;
use crate::object::text::{split_values, trim_padding};

pub use crate::object::generated::record_types::RecordType;

impl RecordType {
    /// Whether PS3.3 Table F.4-1 lets a record of this type be in the lower-level directory entity
    /// of a record of type `parent`, or, for `None`, in the root directory entity.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::dicomdir::RecordType;
    ///
    /// assert!(RecordType::Study.may_be_under(Some(RecordType::Patient)));
    /// assert!(!RecordType::Study.may_be_under(None), "a study is under a patient");
    /// assert!(RecordType::Series.may_be_under(Some(RecordType::Private)));
    /// ```
    #[must_use]
    pub fn may_be_under(self, parent: Option<Self>) -> bool {
        parent
            .map_or(Self::ROOT_ENTITY, Self::lower_level)
            .contains(&self)
    }
}

impl fmt::Display for RecordType {
    /// The Defined Term, such as `RT DOSE`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The stable code of a defect of a DICOMDIR's directory: what a [`DirectoryDiagnostic`]
/// reports.
///
/// Every code has a number that does not change: a code is never renumbered and a number is
/// never reused. Its text form ([`Display`](fmt::Display)) is `D` and the number in four digits,
/// such as `D0104`; [`DirectoryCode::from_number`] maps a number back. The hundreds group the
/// codes: `D00xx` the directory as a whole, `D01xx` an offset that does not link to a record, and
/// `D02xx` a record no offset links to.
///
/// # Examples
/// ```
/// use dcmkit::object::dicomdir::DirectoryCode;
///
/// assert_eq!(DirectoryCode::Cycle.to_string(), "D0105");
/// assert_eq!(DirectoryCode::from_number(105), Some(DirectoryCode::Cycle));
/// assert_eq!(DirectoryCode::from_number(4), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[repr(u16)]
pub enum DirectoryCode {
    /// The data set has no Directory Record Sequence (0004,1220), or one that is not a sequence:
    /// the tree is empty.
    NoRecordSequence = 1,
    /// The data set is not in Explicit VR Little Endian, which PS3.10 §8.6 requires of a
    /// DICOMDIR. The offsets are followed anyway; in a deflated data set (PS3.5 Annex A.5) the
    /// items' positions are in the inflated stream, so they resolve only by accident.
    NotExplicitVrLittleEndian = 2,
    /// Directory records that were not read from a stream, and so have no
    /// [offset](Dataset::item_offset) any link could name: built in memory, or moved there. When
    /// no record has one, nothing is followed.
    OffsetsUnknown = 3,

    /// An offset that is Type 1 (PS3.3 Table F.3-3) is absent, is not one 4-byte UL value, or was
    /// left unread (a deferred value, as `ReadOptions::with_defer_values_above` of `dcmkit::parser`
    /// below 4 leaves it): the link is dropped.
    InvalidOffset = 101,
    /// An offset at or past the end of the file, in a file read to its end: the link is dropped.
    OffsetOutsideFile = 102,
    /// An offset at or past where a recovering read stopped, whether inside the file or past its
    /// end: the link is dropped. Reading stops where a file was cut short, and an offset past the
    /// cut may well have named a record before the cut was made, so this takes precedence over
    /// [`OffsetOutsideFile`](Self::OffsetOutsideFile).
    OffsetBeyondReadData = 103,
    /// An offset inside what was read at which no directory record starts: the link is dropped.
    OffsetNotAtRecord = 104,
    /// An offset naming a record of a directory entity the walk is still inside — the root
    /// entity, the lower-level entity of an ancestor, or an earlier record of the chain being
    /// followed — so that following it would loop: the link is dropped.
    Cycle = 105,
    /// An offset naming a record already in the tree elsewhere, which would put it there twice:
    /// the link is dropped.
    MultiplyReferenced = 106,
    /// Offset of the Last Directory Record of the Root Directory Entity (0004,1202) does not name
    /// the last record of the top level as the links reach it (zero when there is none).
    LastRecordMismatch = 107,

    /// A directory record that no link reaches: one diagnostic per record.
    Unreachable = 201,
}

impl DirectoryCode {
    /// Every code, in the order of their numbers.
    pub const ALL: &'static [Self] = &[
        Self::NoRecordSequence,
        Self::NotExplicitVrLittleEndian,
        Self::OffsetsUnknown,
        Self::InvalidOffset,
        Self::OffsetOutsideFile,
        Self::OffsetBeyondReadData,
        Self::OffsetNotAtRecord,
        Self::Cycle,
        Self::MultiplyReferenced,
        Self::LastRecordMismatch,
        Self::Unreachable,
    ];

    /// The code's number, which never changes.
    #[must_use]
    pub const fn number(self) -> u16 {
        self as u16
    }

    /// The code numbered `number`, if there is one.
    #[must_use]
    pub fn from_number(number: u16) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|code| code.number() == number)
    }
}

impl fmt::Display for DirectoryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "D{:04}", self.number())
    }
}

/// A defect of a DICOMDIR's directory, found by [`Directory::new`]: what it is, which offset
/// attribute of which record it concerns, and the offset that attribute holds.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DirectoryDiagnostic {
    /// What is wrong.
    pub code: DirectoryCode,
    /// The offset of the record concerned: the one holding the offset at fault, or, for
    /// [`DirectoryCode::Unreachable`], the record no link reaches. `None` for the top-level data
    /// set, whose (0004,1200) and (0004,1202) name the root records, and for the codes about the
    /// directory as a whole.
    pub record: Option<u64>,
    /// The offset attribute at fault: (0004,1200), (0004,1202), (0004,1400) or (0004,1420).
    pub pointer: Option<Tag>,
    /// The offset that attribute holds, where it holds one.
    pub target: Option<u64>,
    /// A description for people. Its wording may change; the `code` is what to match on.
    pub message: String,
}

impl fmt::Display for DirectoryDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// One directory record in the [`Directory`] arena.
#[derive(Debug)]
struct Node<'d, 'a> {
    dataset: &'d Dataset<'a>,
    offset: Option<u64>,
    placed: bool,
    parent: Option<usize>,
    first_child: Option<usize>,
    next_sibling: Option<usize>,
    /// While the walk is inside this record's lower-level entity.
    descending: bool,
}

/// The directory of a DICOMDIR as a tree of [`Record`]s (PS3.3 Annex F), built by following the
/// offsets that link its directory records, and what in it does not hold together.
///
/// It borrows the [`DicomFile`] it is built from; call [`DicomFile::into_owned`] first to keep it
/// beyond the buffer the file was read from. The records are the items of the Directory Record
/// Sequence (0004,1220), each placed where the first link to reach it puts it: under the root
/// ([`roots`](Self::roots)) or under the record whose (0004,1420) starts its level
/// ([`Record::children`]), in the order the (0004,1400) links chain them.
///
/// Building it never fails. A link that cannot be followed — absent, past the end of the file or
/// of what was read, at no record, looping back, or naming a record already placed — is dropped
/// with a [`DirectoryDiagnostic`], and the walk goes on with the other links; a record that no
/// link reaches is kept, and reported. The walk is iterative and visits each record at most once,
/// so neither the depth nor the size of a hostile directory can exhaust the stack or the time.
///
/// The offsets name positions in the file, which the reader records on each item
/// ([`Dataset::item_offset`]). A directory written anew whose sequence or items change length
/// has offsets that no longer name its records, unless the writer recomputes them; the model
/// reports such a file as it finds it.
///
/// # Examples
/// The offsets of a file read by `dcmkit::parser` are where its items are; here they are set by
/// hand.
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::dicomdir::Directory;
/// use dcmkit::object::{Dataset, DicomFile, FileMeta};
///
/// // A patient record at offset 400, with one study record at 600 below it.
/// let mut patient = Dataset::new();
/// patient.set_str(tags::DIRECTORY_RECORD_TYPE, "PATIENT")?;
/// patient.set_u32s(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, &[0])?;
/// patient.set_u32s(tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY, &[600])?;
/// patient.set_item_offset(Some(400));
/// let mut study = Dataset::new();
/// study.set_str(tags::DIRECTORY_RECORD_TYPE, "STUDY")?;
/// study.set_u32s(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, &[0])?;
/// study.set_u32s(tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY, &[0])?;
/// study.set_item_offset(Some(600));
///
/// let mut dataset = Dataset::new();
/// dataset.set_u32s(tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY, &[400])?;
/// dataset.set_u32s(tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY, &[400])?;
/// dataset.insert(dcmkit::object::DataElement::sequence(
///     tags::DIRECTORY_RECORD_SEQUENCE,
///     vec![patient, study],
/// ));
/// let mut meta = Dataset::new();
/// meta.set_uid(tags::TRANSFER_SYNTAX_UID, dcmkit::dictionary::uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
/// let file = DicomFile::new(FileMeta::new(meta), dataset);
///
/// let directory = Directory::new(&file, 800, None);
/// assert!(directory.is_consistent());
/// let [patient] = directory.roots().collect::<Vec<_>>()[..] else { panic!("one patient") };
/// assert_eq!(patient.record_type(), Some("PATIENT"));
/// let study = patient.children().next().expect("a study");
/// assert_eq!((study.offset(), study.record_type()), (600, Some("STUDY")));
/// assert_eq!(study.parent().map(|p| p.offset()), Some(400));
/// # Ok::<(), dcmkit::object::SetError>(())
/// ```
#[derive(Debug)]
pub struct Directory<'d, 'a> {
    nodes: Vec<Node<'d, 'a>>,
    first_root: Option<usize>,
    diagnostics: Vec<DirectoryDiagnostic>,
}

impl<'d, 'a> Directory<'d, 'a> {
    /// The directory of `file`, a DICOMDIR: its records linked into a tree, with a diagnostic for
    /// each defect met. Never fails.
    ///
    /// `file_len` is the length of the input the file was read from, which decides whether an
    /// offset is outside the file ([`DirectoryCode::OffsetOutsideFile`]). `stopped_at` is where a
    /// recovering read stopped (`RecoveredFile::stopped_at` of `dcmkit::parser`): an offset past it
    /// is [`DirectoryCode::OffsetBeyondReadData`] rather than at no record. For a bare data set
    /// read without the File Preamble the offsets are compared with positions in the input all
    /// the same; one that names no item there is [`DirectoryCode::OffsetNotAtRecord`].
    ///
    /// The offsets are read from the records' values, so read the file with them: an offset left
    /// unread, as a threshold for deferred values below 4 bytes leaves it, is
    /// [`DirectoryCode::InvalidOffset`].
    #[must_use]
    pub fn new(file: &'d DicomFile<'a>, file_len: u64, stopped_at: Option<u64>) -> Self {
        let mut builder = Builder {
            nodes: Vec::new(),
            by_offset: HashMap::new(),
            file_len,
            stopped_at,
            first_root: None,
            diagnostics: Vec::new(),
        };
        builder.build(file);
        Directory {
            nodes: builder.nodes,
            first_root: builder.first_root,
            diagnostics: builder.diagnostics,
        }
    }

    /// The records of the root directory entity, in the order their links chain them.
    pub fn roots(&self) -> impl Iterator<Item = Record<'_, 'd, 'a>> {
        self.chain(self.first_root)
    }

    /// Every directory record, in the order of the Directory Record Sequence: those in the tree
    /// and those no link reaches.
    pub fn records(&self) -> impl Iterator<Item = Record<'_, 'd, 'a>> {
        (0..self.nodes.len()).map(|index| self.record(index))
    }

    /// The directory records no link reaches, in the order of the Directory Record Sequence.
    pub fn unreachable(&self) -> impl Iterator<Item = Record<'_, 'd, 'a>> {
        self.records().filter(|record| !record.node().placed)
    }

    /// The defects met: those of the directory as a whole first, then those of the links in the
    /// order they were followed, then the unreachable records in sequence order.
    #[must_use]
    pub fn diagnostics(&self) -> &[DirectoryDiagnostic] {
        &self.diagnostics
    }

    /// Whether the directory holds together: no diagnostics, every record in the tree once.
    #[must_use]
    pub fn is_consistent(&self) -> bool {
        self.diagnostics.is_empty()
    }

    fn record(&self, index: usize) -> Record<'_, 'd, 'a> {
        Record {
            directory: self,
            index,
        }
    }

    /// The records of the chain starting at `first`, in order.
    fn chain(&self, first: Option<usize>) -> impl Iterator<Item = Record<'_, 'd, 'a>> {
        std::iter::successors(first, |&index| self.nodes[index].next_sibling)
            .map(|index| self.record(index))
    }
}

/// A directory record of a [`Directory`]: where it is, its elements, and where it is in the
/// tree. A small handle, copied freely.
#[derive(Clone, Copy)]
pub struct Record<'r, 'd, 'a> {
    directory: &'r Directory<'d, 'a>,
    index: usize,
}

impl fmt::Debug for Record<'_, '_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record")
            .field("offset", &self.offset())
            .field("record_type", &self.record_type())
            .finish_non_exhaustive()
    }
}

impl<'r, 'd, 'a> Record<'r, 'd, 'a> {
    fn node(&self) -> &'r Node<'d, 'a> {
        &self.directory.nodes[self.index]
    }

    /// The byte offset of the record's Item tag in the file: what the links name. Zero, which no
    /// link can name, for a record that was not read from a stream
    /// ([`DirectoryCode::OffsetsUnknown`]).
    #[must_use]
    pub fn offset(&self) -> u64 {
        self.node().offset.unwrap_or(0)
    }

    /// The record's elements, all of them: the directory elements, the record selection keys,
    /// any private ones.
    #[must_use]
    pub fn dataset(&self) -> &'d Dataset<'a> {
        self.node().dataset
    }

    /// Directory Record Type (0004,1430), such as `PATIENT`, `STUDY`, `SERIES` or `IMAGE`
    /// (PS3.3 §F.3.2.2), without its padding; `None` if absent, unread, or not text.
    #[must_use]
    pub fn record_type(&self) -> Option<&'d str> {
        let value = trim_padding(Vr::Cs, self.bytes(DIRECTORY_RECORD_TYPE)?)?;
        std::str::from_utf8(trim_leading_spaces(value)).ok()
    }

    /// Directory Record Type (0004,1430) as one of the types of PS3.3 Table F.4-1; `None` if it is
    /// absent, unread or not text, as for [`record_type`](Self::record_type), and for a retired
    /// or unknown type, whose text `record_type` still gives.
    #[must_use]
    pub fn known_record_type(&self) -> Option<RecordType> {
        RecordType::from_code(self.record_type()?)
    }

    /// Referenced File ID (0004,1500): the components of the path of the file the record
    /// references, relative to the DICOMDIR's directory (PS3.10 §8.5), without their padding.
    /// `None` if absent, empty, unread, or not text.
    #[must_use]
    pub fn referenced_file_id(&self) -> Option<Vec<&'d str>> {
        let components = split_values(Vr::Cs, self.bytes(REFERENCED_FILE_ID)?)?;
        if components.is_empty() {
            return None;
        }
        components
            .into_iter()
            .map(|component| std::str::from_utf8(trim_leading_spaces(component)).ok())
            .collect()
    }

    /// Referenced SOP Class UID in File (0004,1510), without its padding.
    #[must_use]
    pub fn referenced_sop_class_uid(&self) -> Option<&'d str> {
        self.uid(REFERENCED_SOP_CLASS_UID_IN_FILE)
    }

    /// Referenced SOP Instance UID in File (0004,1511), without its padding.
    #[must_use]
    pub fn referenced_sop_instance_uid(&self) -> Option<&'d str> {
        self.uid(REFERENCED_SOP_INSTANCE_UID_IN_FILE)
    }

    /// Referenced Transfer Syntax UID in File (0004,1512), without its padding.
    #[must_use]
    pub fn referenced_transfer_syntax_uid(&self) -> Option<&'d str> {
        self.uid(REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE)
    }

    /// The records of the lower-level directory entity this record references, in the order
    /// their links chain them.
    pub fn children(&self) -> impl Iterator<Item = Record<'r, 'd, 'a>> + use<'r, 'd, 'a> {
        self.directory.chain(self.node().first_child)
    }

    /// The record whose lower-level directory entity this record is in; `None` for a root
    /// record, and for one no link reaches.
    #[must_use]
    pub fn parent(&self) -> Option<Record<'r, 'd, 'a>> {
        self.node().parent.map(|index| self.directory.record(index))
    }

    /// The value bytes of the element `tag`, if it has them.
    fn bytes(&self, tag: Tag) -> Option<&'d [u8]> {
        self.dataset().get(tag)?.value_bytes()
    }

    /// The UID value of the element `tag`, trimmed as UI is padded.
    fn uid(&self, tag: Tag) -> Option<&'d str> {
        std::str::from_utf8(trim_padding(Vr::Ui, self.bytes(tag)?)?).ok()
    }
}

/// `value` without leading spaces, which are insignificant in CS (PS3.5 Table 6.2-1).
fn trim_leading_spaces(value: &[u8]) -> &[u8] {
    let start = value.iter().position(|&b| b != b' ').unwrap_or(value.len());
    value.get(start..).unwrap_or_default()
}

/// What a link resolves to.
enum Link {
    /// Nothing: zero, or a link dropped with a diagnostic.
    None,
    /// The record with this index, not yet placed.
    Record(usize),
}

/// The state of [`Directory::new`].
struct Builder<'d, 'a> {
    nodes: Vec<Node<'d, 'a>>,
    by_offset: HashMap<u64, usize>,
    file_len: u64,
    stopped_at: Option<u64>,
    first_root: Option<usize>,
    diagnostics: Vec<DirectoryDiagnostic>,
}

/// One directory entity being walked: whose lower level it is (`None` for the root), and the
/// record of it placed last.
struct Frame {
    owner: Option<usize>,
    current: usize,
    /// Whether `current`'s own lower level has been walked.
    descended: bool,
}

impl<'d, 'a> Builder<'d, 'a> {
    fn build(&mut self, file: &'d DicomFile<'a>) {
        let dataset = &file.dataset;
        let transfer_syntax = file.meta.transfer_syntax_uid();
        if transfer_syntax != Some(uids::EXPLICIT_VR_LITTLE_ENDIAN) {
            let named = transfer_syntax.map_or_else(
                || "no transfer syntax".to_owned(),
                |uid| format!("transfer syntax {uid}"),
            );
            let deflated = if transfer_syntax == Some(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN) {
                "; its items' positions are in the inflated stream, which the offsets do not name"
            } else {
                ""
            };
            self.whole(
                DirectoryCode::NotExplicitVrLittleEndian,
                format!(
                    "the file declares {named}, not Explicit VR Little Endian, which a DICOMDIR \
                     is in (PS3.10 §8.6){deflated}"
                ),
            );
        }

        let items = match dataset.get(DIRECTORY_RECORD_SEQUENCE).map(|e| &e.value) {
            Some(Value::Sequence(items)) => items,
            Some(_) => {
                self.whole(
                    DirectoryCode::NoRecordSequence,
                    format!(
                        "Directory Record Sequence {DIRECTORY_RECORD_SEQUENCE} is not a sequence"
                    ),
                );
                return;
            }
            None => {
                self.whole(
                    DirectoryCode::NoRecordSequence,
                    format!(
                        "the data set has no Directory Record Sequence {DIRECTORY_RECORD_SEQUENCE}"
                    ),
                );
                return;
            }
        };
        let mut unknown = 0_usize;
        for (index, item) in items.iter().enumerate() {
            let offset = item.item_offset();
            match offset {
                Some(offset) => {
                    self.by_offset.entry(offset).or_insert(index);
                }
                None => unknown += 1,
            }
            self.nodes.push(Node {
                dataset: item,
                offset,
                placed: false,
                parent: None,
                first_child: None,
                next_sibling: None,
                descending: false,
            });
        }
        if unknown > 0 {
            let all = unknown == items.len();
            self.whole(
                DirectoryCode::OffsetsUnknown,
                format!(
                    "{unknown} of the {} directory records were not read from a stream and have \
                     no offset a link could name{}",
                    items.len(),
                    if all { ": no link is followed" } else { "" }
                ),
            );
            if all {
                return;
            }
        }

        self.walk(dataset);
        self.check_last_root(dataset);
        for node in &self.nodes {
            if let (false, Some(offset)) = (node.placed, node.offset) {
                self.diagnostics.push(DirectoryDiagnostic {
                    code: DirectoryCode::Unreachable,
                    record: Some(offset),
                    pointer: None,
                    target: None,
                    message: format!(
                        "no link reaches the directory record at byte offset {offset}"
                    ),
                });
            }
        }
    }

    /// Walks the links depth first, without recursion: each record placed, then its lower
    /// level, then the next record of its level.
    fn walk(&mut self, dataset: &'d Dataset<'a>) {
        let first = self.link(
            None,
            dataset,
            OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        );
        let Link::Record(first) = first else {
            return;
        };
        self.place(first, None, None);
        let mut stack = vec![Frame {
            owner: None,
            current: first,
            descended: false,
        }];
        while let Some(frame) = stack.last_mut() {
            let current = frame.current;
            let record = self.nodes[current].dataset;
            if !frame.descended {
                frame.descended = true;
                self.nodes[current].descending = true;
                let lower = OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY;
                if let Link::Record(child) = self.link(Some(current), record, lower) {
                    self.place(child, Some(current), None);
                    stack.push(Frame {
                        owner: Some(current),
                        current: child,
                        descended: false,
                    });
                    continue;
                }
                self.nodes[current].descending = false;
            }
            let owner = frame.owner;
            match self.link(Some(current), record, OFFSET_OF_THE_NEXT_DIRECTORY_RECORD) {
                Link::Record(next) => {
                    self.place(next, owner, Some(current));
                    if let Some(frame) = stack.last_mut() {
                        frame.current = next;
                        frame.descended = false;
                    }
                }
                Link::None => {
                    stack.pop();
                    if let Some(owner) = owner {
                        self.nodes[owner].descending = false;
                    }
                }
            }
        }
    }

    /// Puts record `index` into the entity of `owner`, after `previous`, or first.
    fn place(&mut self, index: usize, owner: Option<usize>, previous: Option<usize>) {
        let node = &mut self.nodes[index];
        node.placed = true;
        node.parent = owner;
        match (previous, owner) {
            (Some(previous), _) => self.nodes[previous].next_sibling = Some(index),
            (None, Some(owner)) => self.nodes[owner].first_child = Some(index),
            (None, None) => self.first_root = Some(index),
        }
    }

    /// Follows the offset attribute `pointer` of `holder` (`None`: the top-level data set, whose
    /// elements `dataset` holds) to a record not yet placed, or reports why it cannot.
    fn link(&mut self, holder: Option<usize>, dataset: &Dataset<'_>, pointer: Tag) -> Link {
        let record = holder.and_then(|index| self.nodes[index].offset);
        let target = match offset_value(dataset, pointer) {
            Ok(0) => return Link::None,
            Ok(target) => target,
            Err(why) => {
                self.link_diagnostic(
                    DirectoryCode::InvalidOffset,
                    record,
                    pointer,
                    None,
                    format!("{}: {why}", attribute(pointer, record)),
                );
                return Link::None;
            }
        };
        let (code, problem) = if let Some(stopped_at) = self.stopped_at.filter(|&at| target >= at) {
            (
                DirectoryCode::OffsetBeyondReadData,
                format!("past where reading stopped, at byte offset {stopped_at}"),
            )
        } else if target >= self.file_len {
            (
                DirectoryCode::OffsetOutsideFile,
                format!("past the end of the file, {} bytes long", self.file_len),
            )
        } else if let Some(&index) = self.by_offset.get(&target) {
            let node = &self.nodes[index];
            if !node.placed {
                return Link::Record(index);
            }
            // Depth first, every placed record of an entity being walked comes before the
            // record being walked: on the path to it.
            let on_path = node.parent.is_none_or(|owner| self.nodes[owner].descending);
            if on_path {
                (
                    DirectoryCode::Cycle,
                    "a record on the path to it, which would loop".to_owned(),
                )
            } else {
                let place = node
                    .parent
                    .and_then(|owner| self.nodes[owner].offset)
                    .map_or_else(
                        || "the root".to_owned(),
                        |owner| format!("the record at byte offset {owner}"),
                    );
                (
                    DirectoryCode::MultiplyReferenced,
                    format!("a record already placed under {place}"),
                )
            }
        } else {
            (
                DirectoryCode::OffsetNotAtRecord,
                "where no directory record starts".to_owned(),
            )
        };
        let message = format!(
            "{} names byte offset {target}, {problem}: the link is dropped",
            attribute(pointer, record)
        );
        self.link_diagnostic(code, record, pointer, Some(target), message);
        Link::None
    }

    /// Checks (0004,1202) against the last record of the root entity as the links reach it.
    fn check_last_root(&mut self, dataset: &Dataset<'_>) {
        let pointer = OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
        let last = std::iter::successors(self.first_root, |&index| self.nodes[index].next_sibling)
            .last()
            .and_then(|index| self.nodes[index].offset)
            .unwrap_or(0);
        match offset_value(dataset, pointer) {
            Ok(value) if value == last => {}
            Ok(value) => {
                let reached = if last == 0 {
                    "the links reach no root record".to_owned()
                } else {
                    format!("the last root record the links reach is at byte offset {last}")
                };
                self.link_diagnostic(
                    DirectoryCode::LastRecordMismatch,
                    None,
                    pointer,
                    Some(value),
                    format!(
                        "{} names byte offset {value}, but {reached}",
                        attribute(pointer, None)
                    ),
                );
            }
            Err(why) => self.link_diagnostic(
                DirectoryCode::InvalidOffset,
                None,
                pointer,
                None,
                format!("{}: {why}", attribute(pointer, None)),
            ),
        }
    }

    /// Reports a defect of the directory as a whole.
    fn whole(&mut self, code: DirectoryCode, message: String) {
        self.diagnostics.push(DirectoryDiagnostic {
            code,
            record: None,
            pointer: None,
            target: None,
            message,
        });
    }

    fn link_diagnostic(
        &mut self,
        code: DirectoryCode,
        record: Option<u64>,
        pointer: Tag,
        target: Option<u64>,
        message: String,
    ) {
        self.diagnostics.push(DirectoryDiagnostic {
            code,
            record,
            pointer: Some(pointer),
            target,
            message,
        });
    }
}

/// The value of the offset attribute `pointer` of `dataset`: one 4-byte UL value, little endian
/// as a DICOMDIR is (PS3.10 §8.6) and as a data set holds its values, or why it is not.
fn offset_value(dataset: &Dataset<'_>, pointer: Tag) -> Result<u64, &'static str> {
    let element = dataset.get(pointer).ok_or("absent")?;
    if element.vr != Vr::Ul {
        return Err("not of VR UL");
    }
    match &element.value {
        Value::Bytes(bytes) => <[u8; 4]>::try_from(&bytes[..])
            .map(|value| u64::from(u32::from_le_bytes(value)))
            .map_err(|_| "not one 4-byte value"),
        Value::Deferred(_) | Value::DeferredEncapsulated(_) => Err("left unread"),
        Value::Sequence(_) | Value::Encapsulated(_) => Err("not one 4-byte value"),
    }
}

/// The offset attribute `pointer` of the record at `record`, or of the top-level data set, for a
/// message.
fn attribute(pointer: Tag, record: Option<u64>) -> String {
    let name = match pointer {
        OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY => {
            "Offset of the First Directory Record of the Root Directory Entity"
        }
        OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY => {
            "Offset of the Last Directory Record of the Root Directory Entity"
        }
        OFFSET_OF_THE_NEXT_DIRECTORY_RECORD => "Offset of the Next Directory Record",
        _ => "Offset of Referenced Lower-Level Directory Entity",
    };
    match record {
        Some(offset) => format!("{name} {pointer} of the record at byte offset {offset}"),
        None => format!("{name} {pointer} of the data set"),
    }
}

#[cfg(test)]
mod tests;
