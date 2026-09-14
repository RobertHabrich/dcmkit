use crate::data_set::DataSet;
use crate::file_meta::FileMeta;

/// A parsed Part-10 DICOM file: its File Meta Information and the main data set (PS3.10 §7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DicomFile {
    /// The File Meta Information (group 0002).
    pub meta: FileMeta,
    /// The main data set, encoded in the transfer syntax named by [`FileMeta::transfer_syntax`].
    pub dataset: DataSet,
}

impl DicomFile {
    /// Pairs File Meta Information with a main data set.
    #[must_use]
    pub fn new(meta: FileMeta, dataset: DataSet) -> Self {
        Self { meta, dataset }
    }
}
