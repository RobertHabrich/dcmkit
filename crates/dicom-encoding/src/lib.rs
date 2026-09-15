//! DICOM data-element encoding and decoding.

mod element;
mod error;
mod header;
mod length;
mod reader;
mod transfer_syntax;

pub use element::{DataElement, decode_element, encode_element};
pub use error::{DecodeError, EncodeError};
pub use header::{ElementHeader, Length, decode_element_header};
pub use length::uses_long_length_form;
pub use reader::ByteReader;
pub use transfer_syntax::TransferSyntax;
