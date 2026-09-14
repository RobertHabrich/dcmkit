//! In-memory DICOM object model.
//!
//! [`DataSet`] holds data elements keyed and iterated in ascending tag order; [`FileMeta`] is the
//! group-0002 File Meta Information; [`DicomFile`] pairs the two (PS3.10 §7).

mod data_set;
mod file;
mod file_meta;

pub use data_set::DataSet;
pub use file::DicomFile;
pub use file_meta::FileMeta;
