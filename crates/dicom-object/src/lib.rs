//! In-memory DICOM object model.
//!
//! [`DataSet`] holds [`DataElement`]s keyed and iterated in ascending tag order; a sequence
//! element's [`Value`] holds its items as nested data sets (PS3.5 §7.5). [`FileMeta`] is the
//! group-0002 File Meta Information; [`DicomFile`] pairs the two (PS3.10 §7).

mod data_set;
mod element;
mod file;
mod file_meta;

pub use data_set::DataSet;
pub use element::{DataElement, Value};
pub use file::DicomFile;
pub use file_meta::FileMeta;
