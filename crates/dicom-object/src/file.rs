use crate::dataset::Dataset;
use crate::file_meta::FileMeta;

/// A parsed Part-10 DICOM file: its File Meta Information and the main data set (PS3.10 §7).
///
/// Values borrow from the file's bytes (`'a`) where they can; see [`Dataset`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DicomFile<'a> {
    /// The File Meta Information (group 0002).
    pub meta: FileMeta<'a>,
    /// The main data set, encoded in the transfer syntax named by [`FileMeta::transfer_syntax`].
    pub dataset: Dataset<'a>,
}

impl<'a> DicomFile<'a> {
    /// Pairs File Meta Information with a main data set.
    #[must_use]
    pub fn new(meta: FileMeta<'a>, dataset: Dataset<'a>) -> Self {
        Self { meta, dataset }
    }

    /// Detaches the file from the buffer it was read from, copying whatever was borrowed.
    #[must_use]
    pub fn into_owned(self) -> DicomFile<'static> {
        DicomFile::new(self.meta.into_owned(), self.dataset.into_owned())
    }
}
