//! In-memory DICOM object model.
//!
//! [`Dataset`] holds [`DataElement`]s keyed and iterated in ascending tag order; a sequence
//! element's [`Value`] holds its items as nested data sets (PS3.5 §7.5), and encapsulated Pixel
//! Data its offset table and fragments as [`EncapsulatedPixelData`] (PS3.5 Annex A.4).
//! [`FileMeta`] is the group-0002 File Meta Information; [`DicomFile`] pairs the two (PS3.10 §7).
//!
//! Every type carries the lifetime `'a` of the buffer its values may borrow from: the parser
//! borrows values straight out of the file's bytes instead of copying them, and copies only what
//! it must (byte-swapped binary values, deflated data sets). Call `into_owned()` on any of them
//! to get a `'static` copy that outlives the buffer.

mod dataset;
mod element;
mod encapsulated;
mod file;
mod file_meta;

pub use dataset::Dataset;
pub use element::{DataElement, Value};
pub use encapsulated::EncapsulatedPixelData;
pub use file::DicomFile;
pub use file_meta::FileMeta;
