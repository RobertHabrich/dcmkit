//! In-memory DICOM object model.
//!
//! The [user guide](https://roberthabrich.github.io/dcmkit/) shows it in use.
//!
//! [`Dataset`] holds [`DataElement`]s keyed and iterated in ascending tag order; a sequence
//! element's [`Value`] holds its items as nested data sets (PS3.5 §7.5), and encapsulated Pixel
//! Data its offset table and fragments as [`EncapsulatedPixelData`] (PS3.5 Annex A.4).
//! [`FileMeta`] is the group-0002 File Meta Information; [`DicomFile`] pairs the two (PS3.10 §7)
//! and records its [`Origin`]: a Part-10 file, or a bare data set whose encoding was inferred.
//!
//! Character-string values are read through the typed accessors of [`DataElement`] —
//! [`strings`](DataElement::strings), [`decimals`](DataElement::decimals),
//! [`dates`](DataElement::dates), [`person_names`](DataElement::person_names), … — built on the
//! value types [`Date`], [`Time`], [`DateTime`] and [`PersonName`] and the parsers
//! [`parse_decimal_string`] and [`parse_integer_string`], which are usable on their own. The
//! charset-sensitive VRs (LO, LT, PN, SH, ST, UC, UT) are decoded under the data set's
//! [`SpecificCharacterSet`] through the `_in` variants: `element.strings_in(set.character_set())`.
//! The binary VRs are read as typed slices — [`as_u16s`](DataElement::as_u16s),
//! [`as_f64s`](DataElement::as_f64s), [`as_tags`](DataElement::as_tags), … — borrowed from the
//! value field where its alignment allows.
//!
//! [`listing::Listing`] renders a file or data set as the human-readable listing `dcmkit dump`
//! prints, one line per element; [`json::Json`] encodes a data set as the DICOM JSON Model
//! (PS3.18 Annex F), the stable machine-readable form, and [`json::JsonDecoder`] decodes it back.
//!
//! [`TagPath`] names where something is in a data set's tree of sequences and items, as the
//! parser's diagnostics and the validator's findings report it, written as DCMTK writes paths:
//! `(0040,A730)[2].(0008,0100)`. [`Dataset::get_path`] looks up the data element one names.
//!
//! [`dicomdir::Directory`] is the directory of a DICOMDIR as a tree of records, built by following
//! the offsets that link them (PS3.3 Annex F), with a diagnostic for each link that does not
//! resolve and each record no link reaches; it uses the position the reader records for each
//! sequence item ([`Dataset::item_offset`]).
//!
//! [`InBandPrivateDictionary`] reads the description of its own private data elements that a data
//! set may carry, the Private Data Element Characteristics Sequence (0008,0300) of the SOP Common
//! Module (PS3.3 §C.12.1.1.7), as a `dcmkit::dictionary::PrivateDictionary`, and records the
//! definitions it cannot use as [`PrivateDefinitionProblem`]s.
//!
//! Every type carries the lifetime `'a` of the buffer its values may borrow from: the parser
//! borrows values straight out of the file's bytes instead of copying them, and copies only what
//! it must (byte-swapped binary values, deflated data sets). Call `into_owned()` on any of them
//! to get a `'static` copy that outlives the buffer.
//!
//! A reader may also leave a value unread, recording where it is in its source
//! ([`Value::Deferred`], [`Value::DeferredEncapsulated`], [`ByteRange`]); [`DataElement::load`] and
//! [`Dataset::load_deferred`] read such values on demand.
//!
//! [`Frames`] tells which fragments of encapsulated Pixel Data make up each frame, of
//! [`EncapsulatedPixelData`] and of the [`DeferredPixelData`] a reader leaves unread, whose frames
//! can so be read one at a time. [`FrameLayout`] is what the rest of the data set says of where they
//! are: the Number of Frames and the Extended Offset Table.
//!
//! A data set is built and edited through the typed setters of [`Dataset`] —
//! [`set_str`](Dataset::set_str), [`set_u16s`](Dataset::set_u16s), [`set_date`](Dataset::set_date),
//! [`set_pn`](Dataset::set_pn), [`set_uid`](Dataset::set_uid), [`push_item`](Dataset::push_item),
//! … — which take the VR from the dictionary, refuse with a [`SetError`] what is not a conformant
//! value of it, and delimit and pad the value field (PS3.5 §6.2, §6.4); [`DataElement::from_strs`]
//! and its siblings do the same for a VR of the caller's choosing. [`DatasetBuilder`] sets the
//! common header in one chain. [`Dataset::insert`] with [`DataElement::bytes`] stays the raw path,
//! which validates nothing, for data that is meant not to conform.
//!
//! # Features
//!
//! Off by default; without it the library has no date-time dependency.
//!
//! - `jiff`: conversions between [`Date`], [`Time`], [`DateTime`] and the
//!   [`jiff`](https://docs.rs/jiff/1) crate's `civil::Date`, `civil::Time`, `civil::DateTime` and
//!   `ZonedDateTime`, for calendar arithmetic and time-zone work. Into jiff through `From` /
//!   `TryFrom`, back through `TryFrom<jiff::civil::Date>`, `Time::from_jiff`,
//!   `DateTime::from_jiff` and `DateTime::from_jiff_zoned` at an explicit [`TimePrecision`] or
//!   [`DateTimePrecision`]. A conversion that cannot keep the value fails with a
//!   [`DateTimeConversionError`]; the lossy ones (missing parts zero-filled, lower parts
//!   truncated) say so where they are documented.

mod builder;
mod charset;
mod dataset;
mod date_time;
mod deferred;
pub mod dicomdir;
mod element;
mod encapsulated;
mod encode;
mod file;
mod file_meta;
mod frames;
mod generated;
pub mod json;
pub mod listing;
mod named;
mod number;
mod number_of_frames;
mod numeric;
mod person_name;
mod private_definitions;
mod tag_path;
mod text;
pub(crate) mod us_or_ss;

pub use builder::DatasetBuilder;
pub use charset::{CharsetError, CodeExtensions, SpecificCharacterSet};
pub use dataset::Dataset;
pub use date_time::{
    Date, DateTime, DateTimeConversionError, DateTimePrecision, Fraction, Time, TimePrecision,
    UtcOffset,
};
pub use deferred::{ByteRange, DeferredPixelData, DeferredValue};
pub use element::{DataElement, Value, ValueError};
pub use encapsulated::EncapsulatedPixelData;
pub use encode::{NumericValue, SetError};
pub use file::{DicomFile, Origin};
pub use file_meta::FileMeta;
pub use frames::{FrameError, FrameLayout, Frames, OffsetTable};
pub(crate) use named::Named;
pub use number::{format_decimal_string, parse_decimal_string, parse_integer_string};
pub(crate) use number_of_frames::{NumberOfFramesError, number_of_frames};
pub use person_name::{NameComponents, PersonName};
pub use private_definitions::{
    InBandPrivateDictionary, ItemCount, PrivateDefinitionError, PrivateDefinitionProblem,
};
pub use tag_path::{PathStep, TagPath};
pub use text::{TextError, split_values, trim_padding};
