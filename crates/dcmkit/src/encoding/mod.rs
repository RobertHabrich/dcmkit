//! DICOM data-element encoding and decoding.
//!
//! The [user guide](https://roberthabrich.github.io/dcmkit/) shows it in use.

mod byte_order;
mod conformance;
mod deflate;
mod element;
mod error;
mod header;
mod implicit_vr;
mod length;
mod options;
mod padding;
mod reader;
mod transfer_syntax;

pub(crate) use byte_order::swap_words;
pub use byte_order::{ByteOrder, swap_value_bytes};
pub use conformance::{ConformanceWarning, WarningKind};
pub use deflate::{DeflateLevel, deflate, deflate_with, inflate};
pub(crate) use deflate::{InflateEnd, inflate_measured, inflate_part};
pub(crate) use element::{RawElement, encode_element};
pub use error::{DecodeError, EncodeError, SequenceTagProblem};
pub use header::{ElementHeader, Length};
pub(crate) use header::{
    Header, decode_element_header, decode_header, encode_element_header, encode_header,
};
pub use implicit_vr::implicit_vr;
pub use length::uses_long_length_form;
pub use options::{EncodeOptions, ReadLengths, SequenceLength};
pub(crate) use padding::padding_for;
pub(crate) use reader::ByteReader;
pub use transfer_syntax::{
    ENCAPSULATED, EncapsulatedSyntax, PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA,
    TransferSyntax,
};
