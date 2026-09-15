//! Reading Part-10 DICOM files (PS3.10 §7).
//!
//! [`read_file`] parses the 128-byte preamble, the `DICM` magic, the File Meta Information group,
//! and the main data set. Slice 1 supports Explicit VR Little Endian data sets; other transfer
//! syntaxes are rejected with [`ParseError::UnsupportedTransferSyntax`].

mod error;

pub use error::ParseError;

use dicom_core::Tag;
use dicom_encoding::{ByteReader, DecodeError, decode_element};
use dicom_object::{DataSet, DicomFile, FileMeta};

const PREAMBLE_LEN: usize = 128;
const GROUP_LENGTH_TAG: Tag = Tag::new(0x0002, 0x0000);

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
    let group_length_element = decode_element(&mut reader)?;
    if group_length_element.tag != GROUP_LENGTH_TAG {
        return Err(ParseError::MissingGroupLength);
    }
    let group_length = u32_le(&group_length_element.value).ok_or(ParseError::MissingGroupLength)?;
    let group_length = usize::try_from(group_length).map_err(|_| ParseError::MissingGroupLength)?;

    // The rest of the File Meta group, always Explicit VR Little Endian.
    let meta_bytes = reader.read_bytes(group_length)?;
    let meta = FileMeta::new(decode_dataset(meta_bytes)?);

    // Resolve the transfer syntax the data set is encoded in.
    let Some(_transfer_syntax) = meta.transfer_syntax() else {
        return Err(ParseError::UnsupportedTransferSyntax(
            meta.transfer_syntax_uid().map(str::to_owned),
        ));
    };

    // Main data set (Explicit VR Little Endian for slice 1).
    let remaining = reader.remaining();
    let dataset_bytes = reader.read_bytes(remaining)?;
    let dataset = decode_dataset(dataset_bytes)?;

    Ok(DicomFile::new(meta, dataset))
}

/// Decodes a whole element stream into a [`DataSet`], element by element until the input is spent.
fn decode_dataset(bytes: &[u8]) -> Result<DataSet, DecodeError> {
    let mut reader = ByteReader::new(bytes);
    let mut set = DataSet::new();
    while !reader.is_empty() {
        set.insert(decode_element(&mut reader)?);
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
    use dicom_encoding::{DataElement, TransferSyntax, encode_element};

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
            b"1.2.840.10008.1.2\0".to_vec(), // Implicit VR LE — not supported in slice 1
        )];
        let bytes = build_file(&meta, &[]);
        assert_eq!(
            read_file(&bytes),
            Err(ParseError::UnsupportedTransferSyntax(Some(
                "1.2.840.10008.1.2".to_string()
            )))
        );
    }
}
