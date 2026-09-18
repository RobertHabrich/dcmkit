//! DICOM data-element encoding and decoding.

mod element;
mod error;
mod header;
mod implicit_vr;
mod length;
mod reader;
mod transfer_syntax;

pub use element::{RawElement, decode_element, encode_element};
pub use error::{DecodeError, EncodeError};
pub use header::{ElementHeader, Header, Length, decode_element_header, decode_header};
pub use implicit_vr::implicit_vr;
pub use length::uses_long_length_form;
pub use reader::ByteReader;
pub use transfer_syntax::TransferSyntax;
