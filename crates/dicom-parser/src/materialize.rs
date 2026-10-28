//! Materializing a token stream into a [`Dataset`]: sequences as nested data sets (PS3.5 §7.5),
//! encapsulated Pixel Data as its offset table and fragments (PS3.5 Annex A.4).

use std::borrow::Cow;

use dicom_core::Vr;
use dicom_encoding::{ElementHeader, Length, SequenceLength};
use dicom_object::{DataElement, Dataset, EncapsulatedPixelData, SpecificCharacterSet, Value};

use crate::error::ParseError;
use crate::token::{Token, TokenReader};

/// Reads elements into a data set until the input is spent or, inside an item, until the item
/// ends. Sequences are descended into recursively; the token reader bounds the depth.
pub(crate) fn read_dataset<'a>(
    tokens: &mut TokenReader<'a>,
    in_item: Option<SpecificCharacterSet>,
) -> Result<Dataset<'a>, ParseError> {
    let mut set = in_item.map_or_else(Dataset::new, Dataset::inheriting);
    loop {
        let Some(token) = tokens.next_token()? else {
            // The reader guarantees an open item is closed before the input ends.
            return Ok(set);
        };
        match token {
            Token::Element { header, .. } if is_sequence(&header) => {
                // Items inherit this data set's Specific Character Set (PS3.3 §C.12.1.1.2);
                // (0008,0005) sorts before any sequence a data set can hold, so it is in `set`.
                let items = read_items(tokens, set.character_set())?;
                set.insert(
                    DataElement::new(header.tag, header.vr, Value::Sequence(items))
                        .with_sequence_length(Some(length_form(header.length))),
                );
            }
            Token::Element { header, .. } if header.length == Length::Undefined => {
                // The reader admits undefined length only for sequences and Pixel Data.
                let data = read_encapsulated(tokens)?;
                set.insert(DataElement::new(
                    header.tag,
                    header.vr,
                    Value::Encapsulated(data),
                ));
            }
            Token::Element { header, .. } => {
                let value = tokens.read_value_le()?;
                set.insert(DataElement::bytes(header.tag, header.vr, value));
            }
            Token::ItemEnd { .. } if in_item.is_some() => return Ok(set),
            Token::ItemStart { .. }
            | Token::ItemEnd { .. }
            | Token::SequenceEnd { .. }
            | Token::OffsetTable { .. }
            | Token::Fragment { .. } => {
                return Err(ParseError::UnexpectedToken {
                    offset: token.offset(),
                });
            }
        }
    }
}

/// Reads the offset table and fragments of encapsulated Pixel Data whose element token was just
/// yielded, up to its end (PS3.5 Annex A.4).
fn read_encapsulated<'a>(
    tokens: &mut TokenReader<'a>,
) -> Result<EncapsulatedPixelData<'a>, ParseError> {
    let mut data = EncapsulatedPixelData::default();
    loop {
        match tokens.next_token()? {
            Some(Token::OffsetTable { offset, .. }) => {
                let table = tokens.read_value()?;
                // Table A.4-1: 32-bit unsigned little-endian byte offsets, one per frame.
                if table.len() % 4 != 0 {
                    return Err(ParseError::InvalidOffsetTable { offset });
                }
                data.offset_table = table
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
            }
            Some(Token::Fragment { .. }) => {
                data.fragments.push(Cow::Borrowed(tokens.read_value()?));
            }
            Some(Token::SequenceEnd { .. }) => return Ok(data),
            Some(token) => {
                return Err(ParseError::UnexpectedToken {
                    offset: token.offset(),
                });
            }
            None => {
                return Err(ParseError::UnexpectedToken {
                    offset: tokens.position(),
                });
            }
        }
    }
}

/// Reads the items of a sequence whose element token was just yielded, up to its end. Each item
/// inherits `character_set` from the enclosing data set.
fn read_items<'a>(
    tokens: &mut TokenReader<'a>,
    character_set: SpecificCharacterSet,
) -> Result<Vec<Dataset<'a>>, ParseError> {
    let mut items = Vec::new();
    loop {
        match tokens.next_token()? {
            Some(Token::ItemStart { length, .. }) => {
                let mut item = read_dataset(tokens, Some(character_set))?;
                item.set_item_length(Some(length_form(length)));
                items.push(item);
            }
            Some(Token::SequenceEnd { .. }) => return Ok(items),
            Some(token) => {
                return Err(ParseError::UnexpectedToken {
                    offset: token.offset(),
                });
            }
            None => {
                return Err(ParseError::UnexpectedToken {
                    offset: tokens.position(),
                });
            }
        }
    }
}

/// The form a sequence or item was encoded with, as the writer's options name it.
fn length_form(length: Length) -> SequenceLength {
    match length {
        Length::Defined(_) => SequenceLength::Defined,
        Length::Undefined => SequenceLength::Undefined,
    }
}

/// Whether an element token opens a sequence: VR SQ, or UN with undefined length (PS3.5 §6.2.2).
fn is_sequence(header: &ElementHeader) -> bool {
    header.vr == Vr::Sq || (header.vr == Vr::Un && header.length == Length::Undefined)
}
