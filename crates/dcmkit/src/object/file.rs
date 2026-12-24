use crate::encoding::{ConformanceWarning, TransferSyntax};

use crate::object::dataset::Dataset;
use crate::object::file_meta::FileMeta;

/// The length of the File Preamble (PS3.10 §7.1).
const PREAMBLE_LEN: usize = 128;

/// A parsed Part-10 DICOM file: its File Meta Information and the main data set (PS3.10 §7).
///
/// A bare data set without the Part-10 header, read on request, is one too: its [`origin`] says
/// so and which encoding was inferred, and its File Meta Information holds whatever group-0002
/// elements it began with plus the Transfer Syntax UID its data set was read in.
///
/// [`new`](Self::new) makes one in memory; its fields can then be set.
///
/// Values borrow from the file's bytes (`'a`) where they can; see [`Dataset`].
///
/// [`origin`]: DicomFile::origin
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DicomFile<'a> {
    /// The 128-byte File Preamble (PS3.10 §7.1): zeros unless an application gave it a use, such
    /// as a TIFF header making the file readable by both kinds of tool. Kept as read, so a
    /// pass-through writer can reproduce it; a writer zeroes it unless asked otherwise, since a
    /// preamble can make a copy of the file something other than a DICOM file.
    pub preamble: [u8; PREAMBLE_LEN],
    /// The File Meta Information (group 0002).
    pub meta: FileMeta<'a>,
    /// The main data set, encoded in the transfer syntax named by [`FileMeta::transfer_syntax`].
    pub dataset: Dataset<'a>,
    /// What the input was: a Part-10 file, or a bare data set whose encoding was inferred.
    pub origin: Origin,
    /// The departures from the encoding rules that reading accepted, in input order: empty for a
    /// conformant file, and for one built in memory. Not kept in step with later changes to the
    /// file, and ignored by the writer, which always writes conformantly.
    pub warnings: Vec<ConformanceWarning>,
}

/// What a [`DicomFile`] was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Origin {
    /// A Part-10 file: File Preamble, `DICM` magic and File Meta Information (PS3.10 §7.1). Also
    /// what a file built in memory is.
    #[default]
    Part10,
    /// A bare data set without the File Preamble and `DICM` magic, as legacy (ACR-NEMA) and
    /// non-conformant files are, read on explicit request. Its encoding was inferred from its
    /// first elements; the File Meta Information names the transfer syntax the data set was
    /// read in either way, as if the file had declared it.
    Raw {
        /// The encoding inferred from the first elements — implicit or explicit VR, and byte
        /// order — of the File Meta group the input began with, found as that of a Part-10 file
        /// is, or else of the data set.
        inferred: TransferSyntax,
        /// Whether the input began with a group-0002 File Meta group, read (in `inferred`) into
        /// [`DicomFile::meta`].
        meta_group: bool,
        /// Whether that group declared the Transfer Syntax UID (0002,0010), naming the data
        /// set's transfer syntax. If not — always so without a group — the reader added one
        /// naming the encoding it inferred for the data set, and it is not in the input.
        transfer_syntax_declared: bool,
    },
}

impl<'a> DicomFile<'a> {
    /// The length of the File Preamble (PS3.10 §7.1).
    pub const PREAMBLE_LEN: usize = PREAMBLE_LEN;

    /// Pairs File Meta Information with a main data set, with an all-zero preamble.
    #[must_use]
    pub fn new(meta: FileMeta<'a>, dataset: Dataset<'a>) -> Self {
        Self {
            preamble: [0; PREAMBLE_LEN],
            meta,
            dataset,
            origin: Origin::Part10,
            warnings: Vec::new(),
        }
    }

    /// This file with `warnings` recording what reading accepted.
    #[must_use]
    pub(crate) fn with_warnings(mut self, warnings: Vec<ConformanceWarning>) -> Self {
        self.warnings = warnings;
        self
    }

    /// This file with `origin` recording what it was read from.
    #[must_use]
    pub(crate) fn with_origin(mut self, origin: Origin) -> Self {
        self.origin = origin;
        self
    }

    /// This file with `preamble` as its File Preamble.
    #[must_use]
    pub fn with_preamble(mut self, preamble: [u8; PREAMBLE_LEN]) -> Self {
        self.preamble = preamble;
        self
    }

    /// Takes the file for whole: removes the marks a read cut short left on its File Meta
    /// Information and its data set, at any depth ([`Dataset::unread_from`]), so that a writer
    /// writes what was read, shortened as it is.
    pub fn clear_unread(&mut self) {
        self.meta.clear_unread();
        self.dataset.clear_unread();
    }

    /// Detaches the file from the buffer it was read from, copying whatever was borrowed.
    #[must_use]
    pub fn into_owned(self) -> DicomFile<'static> {
        DicomFile::new(self.meta.into_owned(), self.dataset.into_owned())
            .with_preamble(self.preamble)
            .with_origin(self.origin)
            .with_warnings(self.warnings)
    }
}
