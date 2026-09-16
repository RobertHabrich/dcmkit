//! Reading Part-10 DICOM files (PS3.10 §7).
//!
//! [`read_file`] parses the 128-byte preamble, the `DICM` magic, the File Meta Information group,
//! and the main data set into an in-memory [`DicomFile`]. It is built on [`TokenReader`], a
//! pull-based reader that yields element headers and lets the caller read or skip each value, so
//! that data sets of any size can also be processed with bounded memory. The main data set is
//! decoded in the transfer syntax named by (0002,0010); the little-endian explicit and implicit VR
//! syntaxes are supported, others are rejected with [`ParseError::UnsupportedTransferSyntax`].

mod error;
mod token;

pub use error::ParseError;
pub use token::{Token, TokenReader};

use dicom_core::Tag;
use dicom_encoding::{ByteReader, DataElement, TransferSyntax, decode_element};
use dicom_object::{DataSet, DicomFile, FileMeta};

const PREAMBLE_LEN: usize = 128;
const GROUP_LENGTH_TAG: Tag = Tag::new(0x0002, 0x0000);
/// The File Meta Information is always Explicit VR Little Endian (PS3.10 §7.1).
const META_TRANSFER_SYNTAX: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

/// Reads a Part-10 DICOM file from `bytes`.
pub fn read_file(bytes: &[u8]) -> Result<DicomFile, ParseError> {
    let mut reader = ByteReader::new(bytes);

    // Preamble + "DICM" magic (PS3.10 §7.1).
    reader
        .read_bytes(PREAMBLE_LEN)
        .map_err(|_| ParseError::Truncated)?;
    let magic = reader.read_bytes(4).map_err(|_| ParseError::Truncated)?;
    if magic != b"DICM" {
        return Err(ParseError::MissingMagic);
    }

    // File Meta Information Group Length (0002,0000): a UL whose value is the byte count of the
    // remainder of the group.
    let group_length_element = decode_element(&mut reader, META_TRANSFER_SYNTAX)?;
    if group_length_element.tag != GROUP_LENGTH_TAG {
        return Err(ParseError::MissingGroupLength);
    }
    let group_length = u32_le(&group_length_element.value).ok_or(ParseError::MissingGroupLength)?;
    let group_length = usize::try_from(group_length).map_err(|_| ParseError::MissingGroupLength)?;

    // The rest of the File Meta group.
    let meta_offset = reader.position();
    let meta_bytes = reader.read_bytes(group_length)?;
    let meta = FileMeta::new(decode_dataset(
        meta_bytes,
        META_TRANSFER_SYNTAX,
        meta_offset,
    )?);

    // Resolve the transfer syntax the data set is encoded in.
    let Some(transfer_syntax) = meta.transfer_syntax() else {
        return Err(ParseError::UnsupportedTransferSyntax(
            meta.transfer_syntax_uid().map(str::to_owned),
        ));
    };

    // Main data set.
    let dataset_offset = reader.position();
    let dataset_bytes = reader.read_bytes(reader.remaining())?;
    let dataset = decode_dataset(dataset_bytes, transfer_syntax, dataset_offset)?;

    Ok(DicomFile::new(meta, dataset))
}

/// Materializes a whole element stream into a [`DataSet`], token by token until the input is
/// spent. `base_offset` is the position of `bytes` within the file, for offsets in errors.
fn decode_dataset(
    bytes: &[u8],
    transfer_syntax: TransferSyntax,
    base_offset: usize,
) -> Result<DataSet, ParseError> {
    let mut tokens =
        TokenReader::with_base_offset(bytes, transfer_syntax, token::stream_offset(base_offset));
    let mut set = DataSet::new();
    while let Some(token) = tokens.next_token()? {
        match token {
            Token::Element { header, .. } => {
                let value = tokens.read_value()?.to_vec();
                set.insert(DataElement::new(header.tag, header.vr, value));
            }
            Token::ItemStart { .. }
            | Token::ItemEnd { .. }
            | Token::SequenceEnd { .. }
            | Token::Fragment { .. } => {
                return Err(ParseError::UnexpectedToken {
                    offset: token.offset(),
                });
            }
        }
    }
    Ok(set)
}

fn u32_le(value: &[u8]) -> Option<u32> {
    let bytes: [u8; 4] = value.get(0..4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::{ParseError, read_file};
    use dicom_core::{Tag, Vr};
    use dicom_encoding::{DataElement, DecodeError, TransferSyntax, encode_element};

    /// Builds a minimal Part-10 file: preamble + DICM + group-length element + meta + data set.
    fn build_file(meta: &[DataElement], dataset: &[DataElement]) -> Vec<u8> {
        let mut meta_buf = Vec::new();
        for element in meta {
            encode_element(element, &mut meta_buf).expect("encodes meta");
        }
        let group_length = u32::try_from(meta_buf.len()).expect("fits");
        let group_length_element = DataElement::new(
            Tag::new(0x0002, 0x0000),
            Vr::Ul,
            group_length.to_le_bytes().to_vec(),
        );

        let mut file = vec![0_u8; 128];
        file.extend_from_slice(b"DICM");
        encode_element(&group_length_element, &mut file).expect("encodes group length");
        file.extend_from_slice(&meta_buf);
        for element in dataset {
            encode_element(element, &mut file).expect("encodes data set");
        }
        file
    }

    fn explicit_vr_le_meta() -> Vec<DataElement> {
        vec![DataElement::new(
            Tag::new(0x0002, 0x0010),
            Vr::Ui,
            b"1.2.840.10008.1.2.1\0".to_vec(),
        )]
    }

    #[test]
    fn reads_minimal_part10_file() {
        // Covers: REQ-PARSE-0001, REQ-PARSE-0002
        let dataset = [
            DataElement::new(Tag::new(0x0008, 0x0016), Vr::Ui, b"1.2.3\0".to_vec()),
            DataElement::new(Tag::new(0x0010, 0x0010), Vr::Pn, b"DOE^JOHN".to_vec()),
        ];
        let bytes = build_file(&explicit_vr_le_meta(), &dataset);

        let file = read_file(&bytes).expect("reads");
        assert_eq!(
            file.meta.transfer_syntax(),
            Some(TransferSyntax::ExplicitVrLittleEndian)
        );
        assert_eq!(file.dataset.len(), 2);
        assert_eq!(
            file.dataset.get(Tag::new(0x0010, 0x0010)).map(|e| e.vr),
            Some(Vr::Pn)
        );
    }

    #[test]
    fn rejects_truncated_input() {
        // Covers: REQ-PARSE-0001
        assert_eq!(read_file(&[0_u8; 10]), Err(ParseError::Truncated));
    }

    #[test]
    fn rejects_missing_magic() {
        // Covers: REQ-PARSE-0001
        let mut bytes = vec![0_u8; 132];
        bytes[128..132].copy_from_slice(b"XXXX");
        assert_eq!(read_file(&bytes), Err(ParseError::MissingMagic));
    }

    #[test]
    fn rejects_unsupported_transfer_syntax() {
        // Covers: REQ-PARSE-0003
        let meta = [DataElement::new(
            Tag::new(0x0002, 0x0010),
            Vr::Ui,
            b"1.2.840.10008.1.2.2\0".to_vec(), // Explicit VR Big Endian — not supported yet (#19)
        )];
        let bytes = build_file(&meta, &[]);
        assert_eq!(
            read_file(&bytes),
            Err(ParseError::UnsupportedTransferSyntax(Some(
                "1.2.840.10008.1.2.2".to_string()
            )))
        );
    }

    #[test]
    fn reads_implicit_vr_le_data_set() {
        // Covers: REQ-ENC-0004, REQ-PARSE-0002
        let meta = [DataElement::new(
            Tag::new(0x0002, 0x0010),
            Vr::Ui,
            b"1.2.840.10008.1.2\0".to_vec(),
        )];
        let mut bytes = build_file(&meta, &[]);
        // Hand-built Implicit VR LE data set: tag, 4-byte length, value — no VR field.
        for (tag, value) in [
            (Tag::new(0x0010, 0x0010), &b"DOE^JOHN"[..]),
            (Tag::new(0x0009, 0x0010), b"ACME 1.0"),
            (Tag::new(0x0009, 0x1001), &[0xDE, 0xAD]),
            (Tag::new(0x7FE0, 0x0010), &[0x00; 4]),
        ] {
            bytes.extend_from_slice(&tag.group.to_le_bytes());
            bytes.extend_from_slice(&tag.element.to_le_bytes());
            bytes.extend_from_slice(&u32::try_from(value.len()).expect("fits").to_le_bytes());
            bytes.extend_from_slice(value);
        }

        let file = read_file(&bytes).expect("reads");
        assert_eq!(
            file.meta.transfer_syntax(),
            Some(TransferSyntax::ImplicitVrLittleEndian)
        );
        let vr = |g, e| file.dataset.get(Tag::new(g, e)).map(|el| el.vr);
        assert_eq!(vr(0x0010, 0x0010), Some(Vr::Pn));
        assert_eq!(vr(0x0009, 0x0010), Some(Vr::Lo), "private creator");
        assert_eq!(vr(0x0009, 0x1001), Some(Vr::Un), "unknown private tag");
        assert_eq!(vr(0x7FE0, 0x0010), Some(Vr::Ow), "OB or OW resolves to OW");
        assert_eq!(
            file.dataset
                .get(Tag::new(0x0010, 0x0010))
                .map(|el| &el.value[..]),
            Some(&b"DOE^JOHN"[..])
        );
    }

    #[test]
    fn rejects_data_set_truncated_inside_a_value() {
        // Covers: REQ-PARSE-0005, REQ-PARSE-0006
        let dataset = [DataElement::new(
            Tag::new(0x0010, 0x0010),
            Vr::Pn,
            b"DOE^JOHN".to_vec(),
        )];
        let mut bytes = build_file(&explicit_vr_le_meta(), &dataset);
        bytes.truncate(bytes.len() - 3);
        assert_eq!(
            read_file(&bytes),
            Err(ParseError::Decode(DecodeError::UnexpectedEof))
        );
    }
}
