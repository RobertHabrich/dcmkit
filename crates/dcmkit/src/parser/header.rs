//! The header of a file, read without its data set: what a sender needs to send the data set as
//! it is stored.

use std::io::{Read, Seek};

use crate::encoding::ConformanceWarning;
use crate::object::{DicomFile, FileMeta, Origin};

use crate::parser::raw::read_raw_header;
use crate::parser::{Decoder, Format, ParseError, ReadOptions, open, part10_meta, recognize};

/// The header of a DICOM file, without its data set: what [`read_file_header_from`] gives.
///
/// The File Meta Information names how the data set is encoded, and `dataset_start` says where
/// it starts, so the data set can be taken as it is stored, from there to the end of the file:
/// sent as its bytes, for example, without decoding and encoding it again.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileHeader {
    /// The File Preamble of a Part-10 file; all zeros for a bare data set, as
    /// [`DicomFile::preamble`] has it.
    pub preamble: [u8; DicomFile::PREAMBLE_LEN],
    /// The File Meta Information, as [`read_file_from`](crate::parser::read_file_from) gives it for
    /// the same file: a damaged group as it was read, and for a bare data set that names no
    /// transfer syntax, the Transfer Syntax UID (0002,0010) the reader adds.
    pub meta: FileMeta<'static>,
    /// Whether the file is a Part-10 file or a bare data set, as
    /// [`read_file_from`](crate::parser::read_file_from) gives it for the same file.
    pub origin: Origin,
    /// The absolute byte offset in the source where the data set starts, which runs to the end of
    /// the source: right after the File Meta Information. 0 for a bare data set without a leading
    /// group 0002.
    pub dataset_start: u64,
    /// What reading the File Meta Information accepted that departs from the standard, such as a
    /// wrong File Meta Information Group Length (0002,0000).
    pub warnings: Vec<ConformanceWarning>,
}

/// Reads the header of a DICOM file from `source`, as `options` say: its File Preamble, File Meta
/// Information, and where its data set starts, but none of the data set.
///
/// The source is rewound to its start, and the File Meta Information is found and read as
/// [`read_file_from`](crate::parser::read_file_from) finds and reads it: a damaged one (its Group
/// Length (0002,0000) wrong or missing, the group in Implicit VR, REQ-PARSE-0017) up to the first
/// element of another group, with a warning, and with [`ReadOptions::allow_raw`] a bare data set
/// too, whose leading group 0002, if it has one, is its File Meta Information. Of the options, only
/// [`allow_raw`](ReadOptions::allow_raw), [`strict`](ReadOptions::strict) and the
/// [`limits`](ReadOptions::limits) are of use here.
///
/// The transfer syntax the File Meta Information names is not resolved: one the library cannot
/// decode, such as a private one, is no error, as the data set is not read. Of a bare data set
/// without one, the first elements of the data set are read to infer its encoding, as the reader
/// does, which then names it in the [`meta`](FileHeader::meta).
///
/// # Errors
/// Those [`read_file_from`](crate::parser::read_file_from) meets in the File Meta Information:
/// [`ParseError::MissingMagic`] or [`ParseError::Truncated`] for input that is not a Part-10 file
/// (without [`allow_raw`](ReadOptions::allow_raw)), a group whose end cannot be found or whose
/// elements do not read, [`ParseError::UnrecognizedEncoding`] for a bare data set whose encoding
/// does not infer, and [`ParseError::Io`] if reading or seeking in the source fails.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::object::{Dataset, DicomFile, FileMeta, Origin};
/// use dcmkit::parser::{ReadOptions, WriteOptions, read_file_header_from, write_file};
/// use std::io::Cursor;
///
/// let mut dataset = Dataset::new();
/// dataset.set_uid(tags::SOP_CLASS_UID, "1.2.3")?;
/// dataset.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4")?;
/// let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset);
/// let ts = TransferSyntax::ExplicitVrLittleEndian;
/// let mut bytes = write_file(&file, ts, WriteOptions::new())?.bytes;
/// let encoded = bytes.len();
/// // A private transfer syntax, which the reader cannot decode, in place of the one written
/// // (both are 19 characters long and padded alike).
/// let explicit = ts.uid().as_bytes();
/// let at = bytes.windows(explicit.len()).position(|w| w == explicit).expect("written");
/// bytes[at..at + explicit.len()].copy_from_slice(b"1.2.826.0.1.3680043");
///
/// let header = read_file_header_from(&mut Cursor::new(&bytes), ReadOptions::new())?;
/// assert_eq!(header.origin, Origin::Part10);
/// assert_eq!(header.meta.transfer_syntax_uid(), Some("1.2.826.0.1.3680043"));
/// // The data set is the rest of the file: its two elements, each a header of 8 bytes and a
/// // value of 6 (padded) and 8 bytes.
/// let start = usize::try_from(header.dataset_start)?;
/// assert_eq!(encoded - start, 8 + 6 + 8 + 8);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn read_file_header_from<R: Read + Seek>(
    source: &mut R,
    options: ReadOptions,
) -> Result<FileHeader, ParseError> {
    let mut source = open(source)?;
    let format = recognize(&mut source, options.allow_raw)?;
    let mut decoder = Decoder::new(options, false);
    let (preamble, meta, origin, dataset_start) = match format {
        Format::Part10(preamble) => {
            let (meta, end) =
                part10_meta(&mut source, &mut decoder).map_err(|stopped| stopped.stop.error)?;
            (preamble, meta, Origin::Part10, end)
        }
        Format::Raw(inferred) => {
            let (meta, origin, end) = read_raw_header(&mut source, inferred, None, &mut decoder)?;
            ([0; DicomFile::PREAMBLE_LEN], meta, origin, end)
        }
        Format::RawMeta(extent) => {
            let (meta, origin, end) =
                read_raw_header(&mut source, extent.encoding, Some(extent), &mut decoder)?;
            ([0; DicomFile::PREAMBLE_LEN], meta, origin, end)
        }
    };
    Ok(FileHeader {
        preamble,
        meta,
        origin,
        dataset_start,
        warnings: decoder.warnings,
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Seek, SeekFrom};

    use crate::dictionary::tags;
    use crate::encoding::{TransferSyntax, WarningKind};
    use crate::object::{Dataset, DicomFile, FileMeta, Origin};

    use super::{FileHeader, read_file_header_from};
    use crate::parser::{ParseError, ReadOptions, WriteOptions, read_file_from, write_file};

    /// A Part-10 file in `transfer_syntax`, and the length of its data set.
    fn part10(transfer_syntax: TransferSyntax) -> (Vec<u8>, usize) {
        let mut dataset = Dataset::new();
        dataset
            .set_uid(tags::SOP_CLASS_UID, "1.2.3")
            .expect("a UID");
        dataset
            .set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4")
            .expect("a UID");
        dataset
            .set_str(tags::PATIENT_NAME, "DOE^JOHN")
            .expect("a name");
        let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset.clone());
        let bytes = write_file(&file, transfer_syntax, WriteOptions::new())
            .expect("written")
            .bytes;
        let mut encoded = Vec::new();
        crate::parser::encode_dataset(
            &dataset,
            transfer_syntax,
            crate::encoding::EncodeOptions::new(),
            &mut encoded,
        )
        .expect("encoded");
        assert!(bytes.ends_with(&encoded), "the data set ends the file");
        (bytes, encoded.len())
    }

    fn header(bytes: &[u8], options: ReadOptions) -> Result<FileHeader, ParseError> {
        let mut source = Cursor::new(bytes);
        // Rewound to the start, wherever the source is.
        source.seek(SeekFrom::End(0)).expect("seekable");
        read_file_header_from(&mut source, options)
    }

    /// What the header says matches what the reader reads of the same bytes.
    fn agrees_with_the_reader(header: &FileHeader, bytes: &[u8], options: ReadOptions) {
        let file = read_file_from(&mut Cursor::new(bytes), options).expect("readable");
        assert_eq!(header.meta, file.meta);
        assert_eq!(header.origin, file.origin);
        assert_eq!(header.preamble, file.preamble);
        assert_eq!(header.warnings, file.warnings);
    }

    #[test]
    fn an_intact_file_meta_information_ends_where_its_group_length_says() {
        let (bytes, dataset_len) = part10(TransferSyntax::ExplicitVrLittleEndian);
        let header = header(&bytes, ReadOptions::new()).expect("a header");
        assert_eq!(header.dataset_start, (bytes.len() - dataset_len) as u64);
        assert!(header.warnings.is_empty());
        agrees_with_the_reader(&header, &bytes, ReadOptions::new());
    }

    // Covers: REQ-PARSE-0017
    #[test]
    fn a_wrong_group_length_is_read_past_as_the_reader_does() {
        let (mut bytes, dataset_len) = part10(TransferSyntax::ImplicitVrLittleEndian);
        let length = u32::from_le_bytes(bytes[140..144].try_into().expect("4 bytes"));
        bytes[140..144].copy_from_slice(&(length - 4).to_le_bytes());
        let header = header(&bytes, ReadOptions::new()).expect("a header");
        assert_eq!(header.dataset_start, (bytes.len() - dataset_len) as u64);
        assert!(matches!(
            header.warnings[..],
            [warning] if matches!(
                warning.kind,
                WarningKind::FileMetaGroupLengthMismatch { declared, .. } if declared == length - 4
            )
        ));
        agrees_with_the_reader(&header, &bytes, ReadOptions::new());

        let strict = ReadOptions::new().with_strict(true);
        assert!(super::read_file_header_from(&mut Cursor::new(&bytes), strict).is_err());
    }

    #[test]
    fn a_transfer_syntax_the_library_cannot_decode_is_no_error() {
        let (mut bytes, dataset_len) = part10(TransferSyntax::ExplicitVrLittleEndian);
        let explicit = TransferSyntax::ExplicitVrLittleEndian.uid().as_bytes();
        let at = bytes
            .windows(explicit.len())
            .position(|window| window == explicit)
            .expect("written");
        bytes[at..at + explicit.len()].copy_from_slice(b"1.2.826.0.1.3680043");
        assert!(read_file_from(&mut Cursor::new(&bytes), ReadOptions::new()).is_err());

        let header = header(&bytes, ReadOptions::new()).expect("a header");
        assert_eq!(
            header.meta.transfer_syntax_uid(),
            Some("1.2.826.0.1.3680043")
        );
        assert_eq!(header.dataset_start, (bytes.len() - dataset_len) as u64);
    }

    // Covers: REQ-PARSE-0007
    #[test]
    fn a_bare_data_set_led_by_group_0002_has_it_for_its_file_meta_information() {
        let (bytes, dataset_len) = part10(TransferSyntax::ExplicitVrLittleEndian);
        let bare = &bytes[132..];
        assert!(matches!(
            header(bare, ReadOptions::new()),
            Err(ParseError::MissingMagic { .. })
        ));

        let raw = ReadOptions::new().with_allow_raw(true);
        let header = header(bare, raw).expect("a header");
        assert_eq!(header.dataset_start, (bare.len() - dataset_len) as u64);
        assert_eq!(
            header.origin,
            Origin::Raw {
                inferred: TransferSyntax::ExplicitVrLittleEndian,
                meta_group: true,
                transfer_syntax_declared: true,
            }
        );
        assert_eq!(header.preamble, [0; DicomFile::PREAMBLE_LEN]);
        agrees_with_the_reader(&header, bare, raw);
    }

    // Covers: REQ-PARSE-0007
    #[test]
    fn a_bare_data_set_without_group_0002_starts_at_0_and_names_the_encoding_inferred() {
        let (bytes, dataset_len) = part10(TransferSyntax::ImplicitVrLittleEndian);
        let bare = &bytes[bytes.len() - dataset_len..];
        let raw = ReadOptions::new().with_allow_raw(true);
        let header = header(bare, raw).expect("a header");
        assert_eq!(header.dataset_start, 0);
        assert_eq!(
            header.meta.transfer_syntax(),
            Some(TransferSyntax::ImplicitVrLittleEndian)
        );
        assert!(matches!(
            header.origin,
            Origin::Raw {
                meta_group: false,
                transfer_syntax_declared: false,
                ..
            }
        ));
        agrees_with_the_reader(&header, bare, raw);
    }
}
