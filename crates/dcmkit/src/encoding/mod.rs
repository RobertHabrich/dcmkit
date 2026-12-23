//! DICOM data-element encoding and decoding.
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::encoding`; the [user guide](https://roberthabrich.github.io/dcmkit/) shows it in use.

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

pub use byte_order::{ByteOrder, swap_value_bytes, swap_word_size, swap_words};
pub use conformance::{ConformanceWarning, WarningKind};
pub use deflate::{DeflateLevel, Inflated, deflate, deflate_with, inflate, inflate_measured};
pub use element::{RawElement, decode_element, encode_element};
pub use error::{DecodeError, EncodeError, SequenceTagProblem};
pub use header::{
    ElementHeader, Header, Length, decode_element_header, decode_header, encode_element_header,
    encode_header,
};
pub use implicit_vr::implicit_vr;
pub use length::uses_long_length_form;
pub use options::{EncodeOptions, ReadLengths, SequenceLength};
pub use padding::padding_for;
pub use reader::ByteReader;
pub use transfer_syntax::{
    ENCAPSULATED, PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA, TransferSyntax,
};
