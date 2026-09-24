use crate::dataset::Dataset;
use crate::file_meta::FileMeta;

/// The length of the File Preamble (PS3.10 §7.1).
const PREAMBLE_LEN: usize = 128;

/// A parsed Part-10 DICOM file: its File Meta Information and the main data set (PS3.10 §7).
///
/// Values borrow from the file's bytes (`'a`) where they can; see [`Dataset`].
#[derive(Debug, Clone, PartialEq, Eq)]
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
        }
    }

    /// This file with `preamble` as its File Preamble.
    #[must_use]
    pub fn with_preamble(mut self, preamble: [u8; PREAMBLE_LEN]) -> Self {
        self.preamble = preamble;
        self
    }

    /// Detaches the file from the buffer it was read from, copying whatever was borrowed.
    #[must_use]
    pub fn into_owned(self) -> DicomFile<'static> {
        DicomFile::new(self.meta.into_owned(), self.dataset.into_owned())
            .with_preamble(self.preamble)
    }
}
