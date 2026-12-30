//! The Identifiers of C-FIND as they travel: read from the peer within a bound, decoded in the
//! transfer syntax of their presentation context, and encoded in it.

use std::io;

use crate::core::Uid;
use crate::dictionary::tags;
use crate::encoding::{DecodeError, EncodeError, EncodeOptions, TransferSyntax, deflate};
use crate::object::Dataset;
use crate::parser::{Limits, ParseError, ReadOptions, encode_dataset, read_file_with};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Why an Identifier received from the peer is not a data set.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum IdentifierError {
    /// It is longer than the bound set for it, `max` bytes, as received or once inflated. What is
    /// left of it is skipped.
    #[error("the Identifier is longer than {max} bytes")]
    TooLong {
        /// The bound.
        max: usize,
    },

    /// It could not be read to its end: the association ended in the middle of it, which the
    /// next call on the association tells.
    #[error("the Identifier could not be read: {0}")]
    Read(#[source] io::Error),

    /// It does not decode as a data set in the transfer syntax of its presentation context
    /// (PS3.5 §7), or that transfer syntax is not one this library reads. It is decoded as the
    /// data set of a Part-10 file whose File Meta Information names that transfer syntax, and
    /// the byte offsets of the error are in that file: those in the Identifier, plus the
    /// preamble, the `DICM` prefix and that File Meta Information before it.
    #[error("the Identifier does not decode: {0}")]
    Decode(#[source] ParseError),
}

/// Reads all of `data`, at most `max` bytes.
pub(super) async fn read_bounded(
    data: &mut (impl AsyncRead + Unpin),
    max: usize,
) -> Result<Vec<u8>, IdentifierError> {
    let mut bytes = Vec::new();
    // One byte more than the bound says whether there is more.
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    data.take(limit)
        .read_to_end(&mut bytes)
        .await
        .map_err(IdentifierError::Read)?;
    if bytes.len() > max {
        return Err(IdentifierError::TooLong { max });
    }
    Ok(bytes)
}

/// Decodes `bytes`, an Identifier encoded in `transfer_syntax`, inflating it to at most `max`
/// bytes if that is a deflated one.
///
/// The bytes are read as the data set of a Part-10 file whose File Meta Information names
/// `transfer_syntax` (PS3.10 §7.1), so that they are decoded in exactly it, never in an encoding
/// inferred from them.
pub(super) fn decode(
    bytes: &[u8],
    transfer_syntax: Uid,
    max: usize,
) -> Result<Dataset<'static>, IdentifierError> {
    let file = part10(bytes, transfer_syntax);
    let options = ReadOptions::new().with_limits(Limits::new().with_max_inflated_len(max));
    match read_file_with(&file, options) {
        Ok(read) => Ok(read.dataset.into_owned()),
        Err(ParseError::Decode {
            source: DecodeError::InflatedSizeExceeded { .. },
            ..
        }) => Err(IdentifierError::TooLong { max }),
        Err(error) => Err(IdentifierError::Decode(error)),
    }
}

/// `dataset` encoded in `transfer_syntax`, deflated for a deflated one (PS3.5 Annex A.5), as the
/// Identifier of a message.
pub(super) fn encode(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
) -> Result<Vec<u8>, EncodeError> {
    let mut encoded = Vec::new();
    encode_dataset(dataset, transfer_syntax, EncodeOptions::new(), &mut encoded)?;
    if transfer_syntax.is_deflated() {
        encoded = deflate(&encoded);
        // A data set is sent at even length; a byte after the stream pads it (PS3.5 Annex A.5).
        if encoded.len() % 2 == 1 {
            encoded.push(0);
        }
    }
    Ok(encoded)
}

/// `dataset`, the encoding of a data set in `transfer_syntax`, as a Part-10 file: the File
/// Preamble, the `DICM` prefix, and a File Meta Information of its Group Length and Transfer
/// Syntax UID (0002,0010), in Explicit VR Little Endian (PS3.10 §7.1).
fn part10(dataset: &[u8], transfer_syntax: Uid) -> Vec<u8> {
    let mut file = part10_prefix(transfer_syntax, dataset.len());
    file.extend_from_slice(dataset);
    file
}

/// What [`part10`] puts before the data set: the File Preamble, the `DICM` prefix, and the File
/// Meta Information naming `transfer_syntax`, with room for a data set of `dataset_len` bytes
/// after them.
pub(in crate::services) fn part10_prefix(transfer_syntax: Uid, dataset_len: usize) -> Vec<u8> {
    let mut uid = transfer_syntax.as_str().as_bytes().to_vec();
    if uid.len() % 2 == 1 {
        uid.push(0); // UI pads with NUL (PS3.5 §6.2)
    }
    // A UID has at most 64 characters (PS3.5 §9.1).
    let uid_len = u16::try_from(uid.len()).unwrap_or(u16::MAX);
    let mut file = Vec::with_capacity((132 + 12 + 8 + uid.len()).saturating_add(dataset_len));
    file.resize(128, 0);
    file.extend_from_slice(b"DICM");
    let group_length = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    file.extend_from_slice(&group_length.group.to_le_bytes());
    file.extend_from_slice(&group_length.element.to_le_bytes());
    file.extend_from_slice(b"UL");
    file.extend_from_slice(&4_u16.to_le_bytes());
    file.extend_from_slice(&(8 + u32::from(uid_len)).to_le_bytes());
    let syntax = tags::TRANSFER_SYNTAX_UID;
    file.extend_from_slice(&syntax.group.to_le_bytes());
    file.extend_from_slice(&syntax.element.to_le_bytes());
    file.extend_from_slice(b"UI");
    file.extend_from_slice(&uid_len.to_le_bytes());
    file.extend_from_slice(&uid);
    file
}

#[cfg(test)]
mod tests {
    use crate::core::{Tag, Uid, Vr};
    use crate::dictionary::tags;
    use crate::encoding::TransferSyntax;
    use crate::object::{DataElement, Dataset};
    use proptest::prelude::*;

    use super::{IdentifierError, decode, encode, part10_prefix, read_bounded};

    const SYNTAXES: [TransferSyntax; 4] = [
        TransferSyntax::ImplicitVrLittleEndian,
        TransferSyntax::ExplicitVrLittleEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
    ];

    fn uid_of(transfer_syntax: TransferSyntax) -> Uid {
        Uid::new(transfer_syntax.uid()).expect("a UID")
    }

    /// Text keys of real dictionary tags, each with its VR.
    const TEXT_KEYS: [(Tag, Vr); 6] = [
        (tags::PATIENT_NAME, Vr::Pn),
        (tags::PATIENT_ID, Vr::Lo),
        (tags::STUDY_DESCRIPTION, Vr::Lo),
        (tags::ACCESSION_NUMBER, Vr::Sh),
        (tags::MODALITY, Vr::Cs),
        (tags::STUDY_DATE, Vr::Da),
    ];

    proptest! {
        // An Identifier encoded in a transfer syntax decodes as the same data set in it.
        #[test]
        fn what_is_encoded_decodes_as_it_was(
            syntax in 0..SYNTAXES.len(),
            values in proptest::collection::vec(("[A-Z0-9^]{0,16}", any::<bool>()), TEXT_KEYS.len()),
        ) {
            let transfer_syntax = SYNTAXES[syntax];
            let mut dataset = Dataset::new();
            dataset.insert(DataElement::bytes(tags::QUERY_RETRIEVE_LEVEL, Vr::Cs, b"STUDY ".to_vec()));
            for ((tag, vr), (value, present)) in TEXT_KEYS.iter().zip(values) {
                if present {
                    let mut value = value.into_bytes();
                    if value.len() % 2 == 1 {
                        value.push(b' ');
                    }
                    dataset.insert(DataElement::bytes(*tag, *vr, value));
                }
            }
            let encoded = encode(&dataset, transfer_syntax).expect("encoded");
            prop_assert_eq!(encoded.len() % 2, 0);
            let decoded = decode(&encoded, uid_of(transfer_syntax), 1 << 20).expect("decoded");
            prop_assert_eq!(decoded, dataset);
        }
    }

    #[test]
    fn the_prefix_is_as_long_as_storage_error_docs_say() {
        // `ConvertError::Decode` gives these lengths, to take the offsets back to the data set.
        let explicit = part10_prefix(uid_of(TransferSyntax::ExplicitVrLittleEndian), 0);
        let implicit = part10_prefix(uid_of(TransferSyntax::ImplicitVrLittleEndian), 0);
        assert_eq!((explicit.len(), implicit.len()), (172, 170));
    }

    #[test]
    fn garbage_does_not_decode_and_does_not_panic() {
        let explicit = uid_of(TransferSyntax::ExplicitVrLittleEndian);
        let garbage = [0x08, 0x00, 0x52, 0x00, b'C', b'S', 0xFF, 0x7F, b'S'];
        assert!(matches!(
            decode(&garbage, explicit, 1 << 20),
            Err(IdentifierError::Decode(_))
        ));
        let unknown = Uid::new("1.2.826.0.1.3680043.9.9999.542.1").expect("a UID");
        assert!(matches!(
            decode(&[], unknown, 1 << 20),
            Err(IdentifierError::Decode(_))
        ));
    }

    #[test]
    fn a_deflated_identifier_is_bounded_once_inflated() {
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::bytes(
            tags::STUDY_DESCRIPTION,
            Vr::Ut,
            vec![b'A'; 64 * 1024],
        ));
        let deflated = TransferSyntax::DeflatedExplicitVrLittleEndian;
        let encoded = encode(&dataset, deflated).expect("encoded");
        assert!(encoded.len() < 4096);
        assert!(matches!(
            decode(&encoded, uid_of(deflated), 4096),
            Err(IdentifierError::TooLong { max: 4096 })
        ));
        assert!(decode(&encoded, uid_of(deflated), 1 << 20).is_ok());
    }

    #[tokio::test]
    async fn reading_stops_past_the_bound() {
        let bytes = vec![0_u8; 100];
        let read = read_bounded(&mut bytes.as_slice(), 100)
            .await
            .expect("read");
        assert_eq!(read.len(), 100);
        assert!(matches!(
            read_bounded(&mut bytes.as_slice(), 99).await,
            Err(IdentifierError::TooLong { max: 99 })
        ));
    }
}
