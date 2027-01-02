//! Reading Part-10 DICOM files (PS3.10 §7).
//!
//! The [user guide](https://roberthabrich.github.io/dcmkit/) shows it in use.
//!
//! [`read_file`] parses the 128-byte preamble, the `DICM` magic, the File Meta Information group,
//! and the main data set into an in-memory [`DicomFile`]. It is built on [`TokenReader`], a
//! pull-based reader that yields element headers, sequence structure, and values, and lets the
//! caller read or skip each value, so that data sets of any size can also be processed with
//! bounded memory. Sequences are materialized as nested data sets (PS3.5 §7.5) and encapsulated
//! Pixel Data as its offset table and fragments, not decoded (PS3.5 Annex A.4). The main data
//! set is decoded in the transfer syntax named by (0002,0010): Explicit and Implicit VR Little
//! Endian, the retired Explicit VR Big Endian, whose binary values are normalized to little
//! endian so the resulting [`Dataset`] is the same either way, Deflated Explicit VR Little
//! Endian, whose data set is inflated first (PS3.5 Annex A.5) — to at most
//! [`Limits::max_inflated_len`], so a "deflate bomb" fails with a typed error — and every
//! encapsulated transfer syntax of PS3.5 Annex A.4 (JPEG, JPEG-LS, JPEG 2000, RLE, MPEG/HEVC
//! video, …), whose data elements are Explicit VR Little Endian and whose Pixel Data is kept as
//! fragments. Transfer syntaxes that are not a Part-10 data set encoding (JPIP referenced,
//! real-time video, the retired MIME/XML/Papyrus encodings) are rejected with
//! [`ParseError::UnsupportedTransferSyntax`] — see [`TransferSyntax`].
//!
//! [`read_file_with`] takes [`ReadOptions`]. With [`ReadOptions::allow_raw`] it also reads a bare
//! data set lacking the Part-10 header — an ACR-NEMA file, or one written without PS3.10 —
//! inferring its encoding from its first elements and recording that in
//! [`DicomFile::origin`](crate::object::DicomFile::origin); input that does not read as a data
//! set in exactly one encoding is rejected, never guessed at.
//!
//! Implicit VR holds no VR, so the dictionary gives it, and where that says `US or SS`, PS3.3
//! selects one, mostly by Pixel Representation (0028,0103): a data set is given the one it selects
//! (REQ-PARSE-0019), so that -1 in Pixel Padding Value (0028,0120) reads as SS and -1. It is the
//! data set reader that does so, as the element that selects may come later; the header of a
//! [`Token`] says US.
//!
//! Reading is lenient about departures from the encoding rules that it can work around, such as
//! odd value lengths (PS3.5 §7.1.1) or a deflated data set whose stream of odd length lacks its
//! trailing NULL byte (PS3.5 Annex A.5): each is recorded as a
//! [`encoding::ConformanceWarning`] in
//! [`DicomFile::warnings`](crate::object::DicomFile::warnings), with its byte offset and tag, and
//! reading goes on. [`ReadOptions::strict`] makes it [`ParseError::NonConformant`] instead.
//!
//! So is a damaged File Meta Information (PS3.10 §7.1, Table 7.1-1) whose end can be found, as
//! the minimal-change edit finds it (REQ-PARSE-0017): one whose Group Length (0002,0000) is wrong
//! or missing, or which is in Implicit VR, ends at the first element of another group, and is
//! read with a warning naming the defect; a strict read refuses it with the error the group meets
//! when read as long as its Group Length says. [`ReadOptions::transfer_syntax`] gives the transfer
//! syntax of a file whose File Meta Information names none.
//!
//! Malformed input fails the read with the first defect, an error that carries its byte offset
//! and a stable [`ErrorCode`] ([`ParseError::code`]). [`read_file_recovering`] reads such input as
//! far as it is readable instead: it returns the data set decoded up to the defect, and a
//! [`Diagnostic`] for each defect — its code, byte offset, the [`TagPath`] of what was being
//! decoded, and a message — reading past a defect confined to a value whose length is known.
//!
//! Large values need not be read at all. [`ReadOptions::defer_values_above`] leaves values above
//! a threshold unread, and all of encapsulated Pixel Data, recording each one's offset and length
//! ([`Value::Deferred`](crate::object::Value::Deferred)), and [`ReadOptions::stop_before`] ends the
//! read before a given tag. Through [`read_file_from`] and [`read_file_recovering_from`], which
//! read from any [`Read`] + [`Seek`] source, the bytes are skipped, so indexing a file takes what
//! its headers take; [`Dataset::load_deferred`] and
//! [`DataElement::load`](crate::object::DataElement::load) read the values on demand.
//!
//! [`write_file`] goes the other way, writing a [`DicomFile`] as a Part-10 file in a chosen
//! transfer syntax, with a File Meta Information group it computes from the data set and an
//! implementation identity set by [`WriteOptions`]. The data
//! set inside is written by [`encode_dataset`]: sequences and their items in either length form,
//! as [`EncodeOptions`](crate::encoding::EncodeOptions) says, and encapsulated Pixel Data as its
//! offset table and fragments. Reading records what writing needs to reproduce a file — its File
//! Preamble and the length form of every sequence and item — and
//! [`WriteOptions::pass_through`] writes it all back: a conformant file read and written in the
//! same transfer syntax comes out byte for byte.
//!
//! [`edit_file`] changes a file in place of rewriting it: it replaces, removes, or inserts
//! elements ([`Edit`]) and copies every other byte as it is, adjusting only the lengths that
//! enclose an edit by its change in size (PS3.5 §7.1, §7.2, §7.5), so that a non-conformant file
//! keeps its every departure from the rules outside the edit. With [`ReadOptions::allow_raw`] it
//! edits a bare data set so too, in the transfer syntax inferred as the reader infers it or given
//! by [`EditOptions::transfer_syntax`]. [`read_for_edit`] reads a file as the edit reads it, so
//! that the edits turning it into another data set can be worked out from the two.
//!
//! [`transcode`] converts a file among the uncompressed transfer syntaxes (Implicit and Explicit
//! VR Little Endian, Explicit VR Big Endian, Deflated Explicit VR Little Endian) without touching
//! its values, and says what a trip there and back keeps (PS3.5 §7.3, §6.2.2, Annex A.1–A.3,
//! A.5); [`transcode_dataset`] converts a bare data set so, one that travels without File Meta
//! Information, such as that of a DIMSE message.
//!
//! [`encoding::ConformanceWarning`]: crate::encoding::ConformanceWarning

mod diagnostic;
pub mod dicomdir;
mod edit;
mod error;
mod header;
mod implementation;
mod materialize;
mod meta;
mod options;
mod raw;
mod source;
mod token;
pub(crate) mod transcode;
mod us_or_ss;
mod writer;

#[doc(inline)]
pub use crate::object::{PathStep, TagPath};
pub use diagnostic::{Diagnostic, ErrorCode, RecoveredFile};
pub use edit::{Edit, EditError, EditOptions, EditView, edit_file, edit_file_with, read_for_edit};
pub use error::{DirectoryOffsetProblem, EncodingPart, ParseError, TokenError, WriteError};
pub use header::{FileHeader, read_file_header_from};
pub use implementation::{
    IMPLEMENTATION_CLASS_UID, IMPLEMENTATION_VERSION_NAME, Implementation, ImplementationError,
};
pub use options::{Limits, ReadOptions};
pub use token::{Token, TokenReader};
pub use transcode::{TranscodeError, transcode, transcode_dataset};
pub use writer::{
    IdentityPolicy, IllegalElements, IllegalReason, PreamblePolicy, WriteOptions, WriteWarning,
    WriteWarningKind, Written, encode_dataset, write_file,
};

use std::borrow::Cow;
use std::io::{self, Read, Seek};

use crate::dictionary::tags;
use crate::encoding::{
    ConformanceWarning, DecodeError, TransferSyntax, WarningKind, inflate_measured,
};
use crate::object::{Dataset, DicomFile, FileMeta};

use materialize::{Stop, Stopped, Stream, StreamKind, Unread, Walk, unread_dataset};
use source::{SeekSource, SliceSource, Source};

const PREAMBLE_LEN: usize = 128;
/// Where the `DICM` magic after the File Preamble ends, and the File Meta Information starts.
const MAGIC_END: usize = PREAMBLE_LEN + 4;
/// [`MAGIC_END`] as an offset.
const META_START: u64 = 132;
/// The File Meta Information is always Explicit VR Little Endian (PS3.10 §7.1).
const META_TRANSFER_SYNTAX: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

/// Reads a Part-10 DICOM file from `bytes`.
///
/// Values borrow from `bytes` rather than being copied, so the file cannot outlive the buffer;
/// [`DicomFile::into_owned`] detaches it. Only what must be transformed is copied: binary values
/// of an Explicit VR Big Endian data set (byte-swapped to little endian) and the data set of a
/// deflated file (inflated into a buffer of its own).
///
/// Strict: input without the File Preamble and `DICM` magic is an error. Use [`read_file_with`]
/// to read bare data sets as well.
///
/// The File Meta Information is group 0002 in Explicit VR Little Endian, led by its Group Length
/// (0002,0000), which counts the bytes after its own value up to the end of the group (PS3.10
/// §7.1, Table 7.1-1). One that departs from this is read all the same, as far as its end can be
/// found, as [`edit_file`] finds it (REQ-PARSE-0017): where its Group Length is missing or not the
/// first element, or the group does not read in Explicit VR Little Endian exactly up to where it
/// says the group ends (a wrong value; a group in Implicit VR), the group ends at the first
/// element of another group, read from its start in Explicit VR Little Endian, or in Implicit VR
/// Little Endian if the first element does not read as Explicit VR. A
/// [`ConformanceWarning`] names the defect
/// ([`WarningKind::FileMetaGroupLengthMismatch`], [`WarningKind::MissingFileMetaGroupLength`],
/// [`WarningKind::FileMetaNotExplicitVrLittleEndian`]), at the start of the group. The
/// [`FileMeta`] holds the group as read, from its first element: a wrong Group Length as it is, a
/// missing one not added. (An intact group's Group Length, which only says where it ends, is not
/// in it.) A group that the input ends inside, or whose elements do not read in the encoding
/// found, is an error: the one the edit reports for it, also as the fatal diagnostic of a
/// recovering read. With [`ReadOptions::strict`] so is every damaged one: the error is the one
/// the group meets when read as long as its Group Length says, or
/// [`ParseError::MissingGroupLength`] without one.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::{TransferSyntax, WarningKind};
/// use dcmkit::object::{Dataset, DicomFile, FileMeta};
/// use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_with, write_file};
///
/// let mut dataset = Dataset::new();
/// dataset.set_uid(tags::SOP_CLASS_UID, "1.2.3")?;
/// dataset.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4")?;
/// let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset);
/// let mut bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
/// // Its File Meta Information Group Length, four bytes too small.
/// let length = u32::from_le_bytes(bytes[140..144].try_into()?);
/// bytes[140..144].copy_from_slice(&(length - 4).to_le_bytes());
///
/// let read = read_file(&bytes)?;
/// assert_eq!(read.dataset.len(), 2, "read past the damage");
/// assert!(matches!(
///     read.warnings[0].kind,
///     WarningKind::FileMetaGroupLengthMismatch { declared, .. } if declared == length - 4
/// ));
/// let strict = ReadOptions::new().with_strict(true);
/// assert!(read_file_with(&bytes, strict).is_err());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn read_file(bytes: &[u8]) -> Result<DicomFile<'_>, ParseError> {
    read_file_with(bytes, ReadOptions::new())
}

/// Reads a DICOM file from `bytes` as `options` say: like [`read_file`], and with
/// [`ReadOptions::allow_raw`] also a bare data set that lacks the Part-10 header.
///
/// Input with the `DICM` magic after its 128-byte preamble is read as a Part-10 file either way.
/// Other input, when `allow_raw` is set, is read as a bare data set: its encoding — Implicit VR
/// Little Endian, Explicit VR Little Endian or Explicit VR Big Endian — is inferred from its first
/// elements, and the result's [`origin`](DicomFile::origin) is
/// [`Origin::Raw`](crate::object::Origin::Raw), naming it. A leading group-0002 File Meta group,
/// as some such files have, becomes the File Meta Information, and a transfer syntax it names is
/// the one the data set is read in; otherwise the reader adds a Transfer Syntax UID (0002,0010)
/// naming the encoding it inferred for the data set, so that [`FileMeta::transfer_syntax`] names
/// the data set's transfer syntax whatever the input was. That group ends, and is encoded, as the
/// File Meta Information of a Part-10 file does (REQ-PARSE-0017): where its Group Length
/// (0002,0000) says, or, damaged — that Group Length wrong or missing, the group in Implicit VR —
/// at the first element of another group, read so with the same conformance warning; its
/// encoding is the one inferred.
///
/// # Errors
/// Those of [`read_file`], and, for a bare data set,
/// [`ParseError::UnrecognizedEncoding`] if its first elements do not read as a data set in
/// exactly one of the three encodings — as garbage does not in any — naming the part
/// ([`EncodingPart`]): the leading group 0002 whose end is not found, or the data set, at offset 0
/// or after that group where it names no transfer syntax; and, with
/// [`ReadOptions::strict`], [`ParseError::NonConformant`] for a damaged leading File Meta group.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::object::Origin;
/// use dcmkit::parser::{ParseError, ReadOptions, read_file, read_file_with};
///
/// // Patient's Name (0010,0010) "DOE^JOHN", Implicit VR Little Endian, with no header at all.
/// let bytes = [&[0x10, 0x00, 0x10, 0x00, 8, 0, 0, 0][..], b"DOE^JOHN"].concat();
/// assert_eq!(read_file(&bytes), Err(ParseError::Truncated { offset: 16 }));
///
/// let file = read_file_with(&bytes, ReadOptions::new().with_allow_raw(true))?;
/// let implicit = TransferSyntax::ImplicitVrLittleEndian;
/// assert!(matches!(file.origin, Origin::Raw { inferred, .. } if inferred == implicit));
/// assert_eq!(file.meta.transfer_syntax(), Some(implicit));
/// assert!(file.dataset.get(tags::PATIENT_NAME).is_some());
/// # Ok::<(), ParseError>(())
/// ```
pub fn read_file_with(bytes: &[u8], options: ReadOptions) -> Result<DicomFile<'_>, ParseError> {
    read_source(&mut SliceSource::new(bytes), options)
}

/// Reads a DICOM file from `source`, as `options` say, like [`read_file_with`]: the source is
/// rewound to its start, and without [`ReadOptions::defer_values_above`] and
/// [`ReadOptions::stop_before`] it is read to its end and gives what [`read_file_with`] gives on
/// the same bytes, errors and warnings included.
///
/// With [`ReadOptions::defer_values_above`], only headers and small values are read: larger values
/// and encapsulated Pixel Data are skipped with [`Seek::seek_relative`], recorded by the absolute
/// offset and length of their bytes in the source, and read on demand by
/// [`DataElement::load`](crate::object::DataElement::load) and [`Dataset::load_deferred`]. Each
/// header takes one small read, so wrap a file in a [`BufReader`](std::io::BufReader), which keeps
/// its buffer across a skip that stays inside it.
///
/// A longer skip discards the buffer, so with encapsulated Pixel Data each fragment may cost up to
/// one refill: with the default 8 KiB, about 8 MiB per 1000 frames, and near the whole file for
/// fragments of 8 KiB or less. To index such files, add
/// [`stop_before`](ReadOptions::stop_before) at Pixel Data (7FE0,0010), which reads none of its
/// value: it asks for the 4 tag bytes, though a `BufReader` may read ahead by up to one buffer.
///
/// The source's size is taken once at the start, and every length is checked against it before it
/// is acted on, exactly as against a slice: hostile lengths fail before anything is read or
/// allocated for them, and the File Meta Information group is read into a buffer only once its
/// end is known within the source: its declared length has passed that check, or, for a damaged
/// group, its end has been found header by header, its values skipped. A deflated data set
/// (PS3.5 Annex A.5) has no offsets to record: the rest of the source is read into a buffer and
/// inflated, as far as [`Limits::max_inflated_len`] allows, whatever the threshold. With
/// [`ReadOptions::allow_raw`], input that is no DICOM costs a probe of a few headers, however long
/// it is.
///
/// # Errors
/// Those of [`read_file_with`], and [`ParseError::Io`] if reading or seeking in the source fails.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
/// use dcmkit::parser::{ReadOptions, WriteOptions, read_file_from, write_file};
/// use std::io::{BufReader, Cursor};
///
/// let mut dataset = Dataset::new();
/// dataset.insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()));
/// dataset.insert(DataElement::bytes(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0".to_vec()));
/// dataset.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()));
/// dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![7; 1024]));
/// let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset.clone());
/// let ts = TransferSyntax::ExplicitVrLittleEndian;
/// let bytes = write_file(&file, ts, WriteOptions::new())?.bytes;
///
/// // A `File` would do as well, and in practice: `BufReader::new(File::open(path)?)`.
/// let mut source = BufReader::new(Cursor::new(bytes));
/// let options = ReadOptions::new().with_defer_values_above(256);
/// let read = read_file_from(&mut source, options)?;
///
/// let name = read.dataset.get(tags::PATIENT_NAME).expect("present");
/// assert_eq!(name.value_bytes(), Some(&b"DOE^JOHN"[..]), "read");
/// let pixels = read.dataset.get(tags::PIXEL_DATA).expect("present");
/// assert!(pixels.is_deferred());
/// assert_eq!(pixels.value_len(), 1024, "known without reading it");
///
/// assert_eq!(pixels.load(&mut source)?.value_bytes(), Some(&[7; 1024][..]));
/// assert_eq!(read.dataset.load_deferred(&mut source)?, dataset);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn read_file_from<R: Read + Seek>(
    source: &mut R,
    options: ReadOptions,
) -> Result<DicomFile<'static>, ParseError> {
    read_source(&mut open(source)?, options)
}

/// Reads a DICOM file from `source` as far as it is readable, as `options` say: what
/// [`read_file_recovering`] is to [`read_file_with`], this is to [`read_file_from`], which
/// describes how the source is read. On the same bytes it gives what [`read_file_recovering`]
/// gives, diagnostics and [`RecoveredFile::stopped_at`] included.
///
/// A failure of the source is a defect that stops reading: the result holds what was decoded so
/// far and a [`Diagnostic`] of code [`ErrorCode::Io`].
///
/// # Errors
/// Those of [`read_file_recovering`], and [`ParseError::Io`] if the source fails before the input
/// is recognized as DICOM, when there is nothing to recover.
pub fn read_file_recovering_from<R: Read + Seek>(
    source: &mut R,
    options: ReadOptions,
) -> Result<RecoveredFile<'static>, ParseError> {
    read_source_recovering(&mut open(source)?, options)
}

/// The source `reader` is, rewound to its start.
fn open<R: Read + Seek>(reader: &mut R) -> Result<SeekSource<'_, R>, ParseError> {
    SeekSource::new(reader).map_err(|error| io_error(0, &error))
}

/// [`read_file_with`] and [`read_file_from`].
fn read_source<'a, S: Source<'a>>(
    source: &mut S,
    options: ReadOptions,
) -> Result<DicomFile<'a>, ParseError> {
    let format = recognize(source, options.allow_raw)?;
    let mut decoder = Decoder::new(options, false);
    let file = decoder
        .read(source, format)
        .map_err(|stopped| stopped.stop.error)?;
    Ok(file.with_warnings(decoder.warnings))
}

/// Reads a DICOM file from `bytes` as far as it is readable, as `options` say (REQ-PARSE-0012):
/// where [`read_file_with`] fails at the first defect, this returns the file decoded up to the
/// defect that stopped it, and a [`Diagnostic`] for each defect met — its stable
/// [`ErrorCode`], byte offset, the [`TagPath`] of what was being decoded, and a message.
///
/// A defect confined to the value of an element whose length is known is read past: a Basic
/// Offset Table that is not a whole number of entries (read as empty), and, with
/// [`ReadOptions::strict`], each departure from the encoding rules (the value read as it is), a
/// damaged File Meta Information among them: one whose Group Length (0002,0000) is wrong or
/// missing, or which is in Implicit VR, read up to the first element of another group
/// (REQ-PARSE-0017). A defect that leaves the structure after it unknowable stops reading: a
/// length beyond the remaining input, a header that does not decode, items and delimiters out of
/// place, a File Meta Information group whose end cannot be found (one cut short, or whose
/// elements do not read), a transfer syntax that is missing and not given
/// ([`ReadOptions::transfer_syntax`]) or unsupported, a deflated data set that does not inflate.
/// The input after it is not guessed at, and nothing is repaired: an element whose own header or
/// value is at fault is left out, while a sequence, item or encapsulated Pixel Data that reading
/// stopped inside is kept with what was decoded of it. [`RecoveredFile::stopped_at`] records
/// where reading stopped, and the file says itself what of it may be unread
/// ([`Dataset::unread_from`], see [`RecoveredFile::file`]): [`write_file`] refuses it with
/// [`WriteError::PartlyRead`] until [`DicomFile::clear_unread`] takes it for whole.
/// [`ReadOptions::stop_before`] is no defect: reading ends there without a diagnostic, and
/// `stopped_at` stays `None`; the data set is marked all the same.
///
/// A diagnostic is located at the element, item or delimiter at fault, except that input that
/// ends too soon is located where it ends ([`ErrorCode::is_end_of_input`]): the diagnostic of a
/// truncated file is at the truncation point.
///
/// Input without a defect reads as it does with [`read_file_with`], with no diagnostics.
///
/// # Errors
/// Only when the input is not recognizably DICOM, so that there is nothing to recover: as with
/// [`read_file_with`], [`ParseError::Truncated`] or [`ParseError::MissingMagic`] for input
/// without the File Preamble and `DICM` magic, or, with [`ReadOptions::allow_raw`],
/// [`ParseError::UnrecognizedEncoding`] at offset 0 for one whose first elements do not read as
/// a data set, naming the part they belong to ([`EncodingPart`]).
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
/// use dcmkit::parser::{
///     ErrorCode, ReadOptions, TagPath, WriteOptions, read_file_recovering, write_file,
/// };
///
/// // A file whose Pixel Data is cut short, as an interrupted transfer leaves it.
/// let mut dataset = Dataset::new();
/// dataset.insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()));
/// dataset.insert(DataElement::bytes(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0".to_vec()));
/// dataset.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()));
/// dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 1024]));
/// let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset);
/// let ts = TransferSyntax::ExplicitVrLittleEndian;
/// let mut bytes = write_file(&file, ts, WriteOptions::new())?.bytes;
/// bytes.truncate(bytes.len() - 100);
///
/// let read = read_file_recovering(&bytes, ReadOptions::new())?;
/// assert!(read.file.dataset.get(tags::PATIENT_NAME).is_some(), "kept");
/// assert!(read.file.dataset.get(tags::PIXEL_DATA).is_none(), "cut short");
/// let [diagnostic] = &read.diagnostics[..] else { panic!("one defect") };
/// let cut = u64::try_from(bytes.len())?;
/// assert_eq!(diagnostic.code, ErrorCode::UnexpectedEof);
/// assert_eq!(diagnostic.offset, cut, "where the file was cut");
/// assert_eq!(diagnostic.path, TagPath::element(tags::PIXEL_DATA));
/// // Pixel Data starts 12 header bytes and 1024 - 100 value bytes before the cut.
/// assert_eq!(read.stopped_at, Some(cut - (12 + 1024 - 100)), "at Pixel Data");
/// assert_eq!(read.file.dataset.unread_from(), Some(tags::PIXEL_DATA), "from there on unread");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn read_file_recovering(
    bytes: &[u8],
    options: ReadOptions,
) -> Result<RecoveredFile<'_>, ParseError> {
    read_source_recovering(&mut SliceSource::new(bytes), options)
}

/// [`read_file_recovering`] and [`read_file_recovering_from`].
fn read_source_recovering<'a, S: Source<'a>>(
    source: &mut S,
    options: ReadOptions,
) -> Result<RecoveredFile<'a>, ParseError> {
    let format = recognize(source, options.allow_raw)?;
    let mut decoder = Decoder::new(options, true);
    let (file, stopped_at) = match decoder.read(source, format) {
        Ok(file) => (file, None),
        Err(stopped) => {
            let Stopped { partial, stop } = *stopped;
            decoder.diagnostics.push(stop.diagnostic);
            (partial, Some(stop.stopped_at))
        }
    };
    Ok(RecoveredFile {
        file: file.with_warnings(decoder.warnings),
        diagnostics: decoder.diagnostics,
        stopped_at,
    })
}

/// How input is read: as a Part-10 file, with this File Preamble, or as a bare data set: led by
/// File Meta Information that ends, in the encoding found, as [`meta::locate`] finds it, or else
/// in the encoding inferred from its first elements.
#[derive(Debug, Clone, Copy)]
enum Format {
    Part10([u8; PREAMBLE_LEN]),
    Raw(TransferSyntax),
    RawMeta(meta::MetaExtent),
}

/// Recognizes `source`, at its start, as DICOM: a Part-10 file if it has the `DICM` magic after
/// its File Preamble, and otherwise, if `allow_raw`, a bare data set. One led by group 0002 is led
/// by File Meta Information, which ends, and is encoded, as that of a Part-10 file
/// ([`meta::locate`], REQ-PARSE-0017): where its Group Length (0002,0000) says, or else, damaged,
/// at the first element of another group; one whose group 0002 has no end so found, or that is
/// not led by group 0002, is in the encoding its first elements show. Anything else is no DICOM
/// input at all. The position stays at the start.
fn recognize<'a, S: Source<'a>>(source: &mut S, allow_raw: bool) -> Result<Format, ParseError> {
    let mut head = [0; MAGIC_END];
    let whole_head = source
        .read_at(0, &mut head)
        .map_err(|error| io_error(0, &error))?;
    if whole_head && let Some((preamble, b"DICM")) = head.split_first_chunk::<PREAMBLE_LEN>() {
        Ok(Format::Part10(*preamble))
    } else if allow_raw {
        let led = meta::led_by_meta_group(source, 0)?;
        let located = if led {
            match meta::locate(source, 0) {
                Ok(extent) => Some(extent),
                // A failure of the source says nothing about the input.
                Err(error @ ParseError::Io { .. }) => return Err(error),
                Err(_) => None,
            }
        } else {
            None
        };
        source.seek_to(0).map_err(|error| io_error(0, &error))?;
        // The first elements inferred are the leading group 0002's where it leads the input.
        let part = if led {
            EncodingPart::MetaGroup
        } else {
            EncodingPart::Dataset
        };
        match located {
            Some(extent) => Ok(Format::RawMeta(extent)),
            None => raw::infer(source)?
                .map(Format::Raw)
                .ok_or(ParseError::UnrecognizedEncoding { offset: 0, part }),
        }
    } else if !whole_head {
        Err(ParseError::Truncated {
            offset: source.end(),
        })
    } else {
        Err(ParseError::MissingMagic {
            offset: token::stream_offset(PREAMBLE_LEN),
        })
    }
}

/// Reads `source`, recognized as a Part-10 file with this File Preamble: File Meta Information,
/// then the data set.
///
/// The File Meta Information ends where [`meta::locate`] finds its end, as the minimal-change edit
/// finds it. A damaged one — its Group Length (0002,0000) wrong or missing, the group in
/// Implicit VR — is read up to there with a conformance warning, or with
/// [`ReadOptions::strict`] a diagnostic of a recovering read. One whose end cannot be found fails
/// with the error [`meta::locate`] gives, as the edit does, in a lenient read and in a recovering
/// one (there as the fatal diagnostic). A strict read that does not recover, and input too short
/// for a first element header, read the group as long as its Group Length says
/// ([`read_declared_meta`]), and fail as that fails.
fn read_part10<'a, S: Source<'a>>(
    source: &mut S,
    preamble: [u8; PREAMBLE_LEN],
    decoder: &mut Decoder,
) -> Result<DicomFile<'a>, Box<Stopped<DicomFile<'a>>>> {
    let file = |meta: FileMeta<'a>, dataset| DicomFile::new(meta, dataset).with_preamble(preamble);
    let (meta, meta_end) = part10_meta(source, decoder)
        .map_err(|stopped| Box::new(stopped.map(|meta| file(meta, unread_dataset()))))?;
    let input = Stream::input(source.end());

    // Resolve the transfer syntax the data set is encoded in: the one the File Meta Information
    // names, or, where it names none, the one the caller gives.
    let given = decoder
        .transfer_syntax
        .filter(|_| names_no_transfer_syntax(&meta));
    let Some(transfer_syntax) = given.or_else(|| meta.transfer_syntax()) else {
        let error = ParseError::UnsupportedTransferSyntax {
            offset: META_START,
            uid: meta.transfer_syntax_uid().map(str::to_owned),
        };
        let path = TagPath::element(tags::TRANSFER_SYNTAX_UID);
        let stop = Stop::new(error, path, meta_end, input);
        return Err(Box::new(Stopped::new(file(meta, unread_dataset()), stop)));
    };

    // The rest of the input is the data set, from where reading the File Meta Information left
    // the source.
    match decoder.main_dataset(source, transfer_syntax) {
        Ok(dataset) => Ok(file(meta, dataset)),
        Err(stopped) => Err(Box::new(stopped.map(|dataset| file(meta, dataset)))),
    }
}

/// Reads the File Meta Information of `source`, recognized as a Part-10 file: as [`read_part10`]
/// says. Returns it, and where it ends: where the data set starts.
fn part10_meta<'a, S: Source<'a>>(
    source: &mut S,
    decoder: &mut Decoder,
) -> Result<(FileMeta<'a>, u64), Stopped<FileMeta<'a>>> {
    // Input that ends before a first header is cut short, not damaged.
    let room = source.end().saturating_sub(META_START) >= HEADER_LEN;
    let works_around = !decoder.strict || decoder.recovering;
    let located = (room && works_around).then(|| meta::locate(source, META_START));
    match located {
        Some(Ok(extent)) if let Some(damage) = extent.damage => {
            read_damaged_meta(source, extent, damage, decoder)
        }
        // A failure of the source says nothing about the input.
        Some(Err(error @ ParseError::Io { .. })) => {
            let at = error.offset();
            let stop = Stop::new(error, TagPath::default(), at, Stream::input(source.end()));
            Err(Stopped::new(FileMeta::new(unread_dataset()), stop))
        }
        // A group whose end cannot be found fails as the edit does (REQ-PARSE-0017): with the
        // error that names what cannot be read, which reading it as long as its Group Length
        // says (without knowing its encoding) would not. What that reading gets of it is kept
        // for a recovering read.
        Some(Err(error)) => {
            let input = Stream::input(source.end());
            let (partial, path) = match read_declared_meta(source, decoder) {
                Err(stopped) => (stopped.partial, stopped.stop.diagnostic.path),
                Ok(_) => (FileMeta::new(unread_dataset()), TagPath::default()),
            };
            let at = error.offset();
            Err(Stopped::new(partial, Stop::new(error, path, at, input)))
        }
        _ => read_declared_meta(source, decoder),
    }
}

/// The shortest element header: tag and a 2- or 4-byte length (PS3.5 §7.1.2, §7.1.3).
const HEADER_LEN: u64 = 8;

/// Whether the File Meta Information `meta` names no transfer syntax: it has no Transfer Syntax
/// UID (0002,0010), which it must have (PS3.10 §7.1, Table 7.1-1), or one whose value is empty
/// once its padding is removed.
fn names_no_transfer_syntax(meta: &FileMeta<'_>) -> bool {
    meta.elements()
        .get(tags::TRANSFER_SYNTAX_UID)
        .is_none_or(|element| {
            element
                .value_bytes()
                .is_some_and(|value| value.iter().all(|&byte| byte == 0 || byte == b' '))
        })
}

/// Reads the damaged File Meta Information of `source` that `extent` finds, departing from
/// PS3.10 §7.1 as `damage` says: whole, from where it starts, in the encoding found, so that it
/// holds what the input holds — a wrong Group Length (0002,0000) as it is, a missing one not
/// added. The departure is a warning, or with [`ReadOptions::strict`] a diagnostic of the
/// recovering read, which this is then. Returns it, and where it ends.
fn read_damaged_meta<'a, S: Source<'a>>(
    source: &mut S,
    extent: meta::MetaExtent,
    damage: ConformanceWarning,
    decoder: &mut Decoder,
) -> Result<(FileMeta<'a>, u64), Stopped<FileMeta<'a>>> {
    let input = Stream::input(source.end());
    decoder.meta_damage(damage, input);
    // Every length was checked against the input while the end was found.
    let meta_bytes = source
        .read_range(META_START, extent.end - META_START)
        .map_err(|error| {
            let stop = Stop::new(
                io_error(META_START, &error),
                TagPath::default(),
                META_START,
                input,
            );
            Stopped::new(FileMeta::new(unread_dataset()), stop)
        })?;
    let meta = decoder
        .buffer(
            meta_bytes,
            extent.encoding,
            META_START,
            StreamKind::MetaGroup,
        )
        .map_err(|stopped| stopped.map(FileMeta::new))?;
    Ok((FileMeta::new(meta), extent.end))
}

/// Reads the File Meta Information of `source` as long as its Group Length (0002,0000) says, as
/// PS3.10 §7.1 has it: its first element, in Explicit VR Little Endian. Returns it, without the
/// Group Length, and where it ends.
fn read_declared_meta<'a, S: Source<'a>>(
    source: &mut S,
    decoder: &mut Decoder,
) -> Result<(FileMeta<'a>, u64), Stopped<FileMeta<'a>>> {
    let no_meta = |stop| Stopped::new(FileMeta::new(unread_dataset()), stop);
    let input = Stream::input(source.end());

    // File Meta Information Group Length (0002,0000): a UL whose value is the byte count of the
    // remainder of the group.
    let mut tag_bytes = [0; 4];
    let tag_read = source.read_at(META_START, &mut tag_bytes);
    let tag_there = matches!(tag_read, Ok(true));
    let at_group_length = |error| {
        let path = if tag_there {
            TagPath::element(token::tag_of(tag_bytes, META_TRANSFER_SYNTAX.byte_order()))
        } else {
            TagPath::root()
        };
        no_meta(Stop::new(error, path, META_START, input))
    };
    tag_read.map_err(|error| at_group_length(io_error(META_START, &error)))?;
    let missing_group_length = || ParseError::MissingGroupLength { offset: META_START };
    let (group_length_tag, group_length) = meta::read_group_length(source, META_START)
        .map_err(|error| at_group_length(error.at(META_START)))?;
    if group_length_tag != tags::FILE_META_INFORMATION_GROUP_LENGTH {
        return Err(at_group_length(missing_group_length()));
    }
    let group_length = group_length.ok_or_else(|| at_group_length(missing_group_length()))?;

    // The rest of the File Meta group. A recovering read decodes as much of a group that runs
    // past the end of the input as is there.
    let meta_offset = source.position();
    let meta_end = meta_offset.saturating_add(u64::from(group_length));
    let truncated = meta_end > source.end();
    let meta_truncated = || {
        let error = ParseError::Decode {
            offset: meta_offset,
            source: DecodeError::UnexpectedEof,
        };
        Stop::new(error, TagPath::default(), input.end, input)
    };
    if truncated && !decoder.recovering {
        return Err(no_meta(meta_truncated()));
    }
    let meta_bytes = source
        .read_range(meta_offset, meta_end.min(source.end()) - meta_offset)
        .map_err(|error| {
            no_meta(Stop::new(
                io_error(meta_offset, &error),
                TagPath::default(),
                meta_offset,
                input,
            ))
        })?;
    let kind = if truncated {
        StreamKind::MetaGroupCutShort
    } else {
        StreamKind::MetaGroup
    };
    let meta = decoder
        .buffer(meta_bytes, META_TRANSFER_SYNTAX, meta_offset, kind)
        .map_err(|stopped| stopped.map(FileMeta::new))?;
    if truncated {
        return Err(Stopped::new(FileMeta::new(meta), meta_truncated()));
    }
    Ok((FileMeta::new(meta), meta_end))
}

/// Decodes one element stream leniently, as the writer's tests check their output with.
#[cfg(test)]
fn decode_dataset(
    bytes: &[u8],
    transfer_syntax: TransferSyntax,
    base_offset: usize,
) -> Result<Dataset<'_>, ParseError> {
    let base_offset = token::stream_offset(base_offset);
    Decoder::new(ReadOptions::new(), false)
        .dataset(bytes, transfer_syntax, base_offset, StreamKind::Input)
        .map_err(|stopped| stopped.stop.error)
}

/// Decodes the element streams of one file — File Meta group, data set — as [`ReadOptions`]
/// say, collecting the conformance warnings of all of them, and, when recovering, the defects
/// read past.
struct Decoder {
    strict: bool,
    /// Whether defects that can be read past are, recorded in `diagnostics`.
    recovering: bool,
    limits: Limits,
    /// What of the main data set is left unread.
    unread: Unread,
    warnings: Vec<ConformanceWarning>,
    diagnostics: Vec<Diagnostic>,
    /// The transfer syntax of the data set of a Part-10 file whose File Meta Information names
    /// none ([`ReadOptions::transfer_syntax`]).
    transfer_syntax: Option<TransferSyntax>,
}

impl Decoder {
    fn new(options: ReadOptions, recovering: bool) -> Self {
        Self {
            strict: options.strict,
            recovering,
            transfer_syntax: options.transfer_syntax,
            limits: options.limits,
            unread: Unread {
                defer_above: options.defer_values_above,
                stop_before: options.stop_before,
            },
            warnings: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Takes the departure of a damaged File Meta Information from PS3.10 §7.1, read past: a
    /// warning, or with [`ReadOptions::strict`] a diagnostic of the recovering read.
    fn meta_damage(&mut self, damage: ConformanceWarning, input: Stream) {
        if self.strict {
            let path = TagPath::element(damage.tag);
            let error = ParseError::NonConformant(damage);
            self.diagnostics.push(Diagnostic::of(&error, path, input));
        } else {
            self.warnings.push(damage);
        }
    }

    /// Reads `source`, recognized as `format`.
    fn read<'a, S: Source<'a>>(
        &mut self,
        source: &mut S,
        format: Format,
    ) -> Result<DicomFile<'a>, Box<Stopped<DicomFile<'a>>>> {
        match format {
            Format::Part10(preamble) => read_part10(source, preamble, self),
            Format::Raw(inferred) => raw::read_raw(source, inferred, None, self),
            Format::RawMeta(extent) => raw::read_raw(source, extent.encoding, Some(extent), self),
        }
    }

    /// Decodes the main data set, found at the position of `source`, in `transfer_syntax`. A
    /// deflated data set is inflated first; byte offsets in its errors and warnings then refer
    /// to positions within the inflated stream rather than the file, and since no value then has
    /// an offset in the source, every value is read. What follows the deflated stream is checked
    /// against PS3.5 Annex A.5 ([`deflate_trailer`]) once the data set has been read to its end,
    /// and a departure there is located in the file, where the stream ends.
    fn main_dataset<'a, S: Source<'a>>(
        &mut self,
        source: &mut S,
        transfer_syntax: TransferSyntax,
    ) -> Result<Dataset<'a>, Stopped<Dataset<'a>>> {
        if !transfer_syntax.is_deflated() {
            let stream = Stream::input(source.end());
            let unread = self.unread;
            return self.walk(source.cursor(), transfer_syntax, 0, stream, unread);
        }
        let base_offset = source.position();
        let input = Stream::input(source.end());
        let stop = |error: ParseError| {
            let at = error.offset();
            Stopped::new(
                unread_dataset(),
                Stop::new(error, TagPath::default(), at, input),
            )
        };
        let bytes = source
            .read_range(base_offset, source.remaining())
            .map_err(|error| stop(io_error(base_offset, &error)))?;
        let inflated =
            inflate_measured(&bytes, self.limits.max_inflated_len).map_err(|source| {
                stop(ParseError::Decode {
                    offset: base_offset,
                    source,
                })
            })?;
        // The inflated buffer lives only here, so its data set is detached into owned values.
        let stream = Stream {
            kind: StreamKind::Inflated,
            end: token::stream_offset(inflated.bytes.len()),
        };
        let unread = Unread {
            defer_above: None,
            stop_before: self.unread.stop_before,
        };
        let dataset = self
            .walk(
                SliceSource::new(&inflated.bytes),
                transfer_syntax,
                0,
                stream,
                unread,
            )
            .map(Dataset::into_owned)
            .map_err(|stopped| stopped.map(Dataset::into_owned))?;
        // A read that stops before an element looks at nothing after it (ReadOptions::stop_before),
        // and the trailing bytes come after every element.
        if unread.stop_before.is_some() {
            return Ok(dataset);
        }
        let Some(warning) = deflate_trailer(&bytes, inflated.stream_len, base_offset) else {
            return Ok(dataset);
        };
        // As a departure in the data set is taken (`materialize::Walk::take_warnings`): a strict
        // read fails at it, a strict recovering read records it as a defect read past, and a
        // lenient read of either kind as a warning. It comes after the data set's own.
        let error = ParseError::NonConformant(warning);
        match (self.strict, self.recovering) {
            (true, false) => {
                let stop = Stop::new(error, TagPath::default(), warning.offset, input);
                Err(Stopped::new(dataset, stop))
            }
            (true, true) => {
                let diagnostic = Diagnostic::of(&error, TagPath::default(), input);
                self.diagnostics.push(diagnostic);
                Ok(dataset)
            }
            (false, _) => {
                self.warnings.push(warning);
                Ok(dataset)
            }
        }
    }

    /// Decodes all of `source` from its position, in `transfer_syntax`, reading every value.
    fn stream<'a, S: Source<'a>>(
        &mut self,
        source: S,
        transfer_syntax: TransferSyntax,
    ) -> Result<Dataset<'a>, Stopped<Dataset<'a>>> {
        let stream = Stream::input(source.end());
        self.walk(source, transfer_syntax, 0, stream, Unread::default())
    }

    /// Decodes a stream that has been read into `bytes`, found at `base_offset` in the input, whole,
    /// as [`dataset`](Self::dataset) does: what borrows from the input stays borrowed.
    fn buffer<'a>(
        &mut self,
        bytes: Cow<'a, [u8]>,
        transfer_syntax: TransferSyntax,
        base_offset: u64,
        kind: StreamKind,
    ) -> Result<Dataset<'a>, Stopped<Dataset<'a>>> {
        match bytes {
            Cow::Borrowed(bytes) => self.dataset(bytes, transfer_syntax, base_offset, kind),
            Cow::Owned(bytes) => self
                .dataset(&bytes, transfer_syntax, base_offset, kind)
                .map(Dataset::into_owned)
                .map_err(|stopped| stopped.map(Dataset::into_owned)),
        }
    }

    /// Materializes a whole element stream into a [`Dataset`], token by token until the input
    /// is spent or reading stops at a defect. `base_offset` is the position of `bytes` within the
    /// file, for offsets in errors and warnings; `kind` says what the stream is.
    fn dataset<'b>(
        &mut self,
        bytes: &'b [u8],
        transfer_syntax: TransferSyntax,
        base_offset: u64,
        kind: StreamKind,
    ) -> Result<Dataset<'b>, Stopped<Dataset<'b>>> {
        let stream = Stream {
            kind,
            end: base_offset + token::stream_offset(bytes.len()),
        };
        let source = SliceSource::new(bytes);
        self.walk(
            source,
            transfer_syntax,
            base_offset,
            stream,
            Unread::default(),
        )
    }

    /// Materializes `source` from its position, which is at `base_offset` plus that in the input,
    /// leaving unread what `unread` says.
    fn walk<'a, S: Source<'a>>(
        &mut self,
        source: S,
        transfer_syntax: TransferSyntax,
        base_offset: u64,
        stream: Stream,
        unread: Unread,
    ) -> Result<Dataset<'a>, Stopped<Dataset<'a>>> {
        // A recovering read takes departures from the encoding rules for defects it reads past,
        // so its token reader never fails on one.
        let mut tokens = token::Tokens::with_base_offset(source, transfer_syntax, base_offset)
            .with_strict(self.strict && !self.recovering);
        let read_past = self.recovering.then_some(&mut self.diagnostics);
        let mut walk = Walk::new(stream, read_past, self.strict, unread);
        let set = materialize::read_dataset(&mut tokens, None, &mut walk);
        let refine = walk.read_us_or_ss();
        self.warnings.append(&mut tokens.take_warnings());
        if !refine {
            return set;
        }
        let refined = |mut set| {
            us_or_ss::refine(&mut set, !transfer_syntax.is_explicit_vr());
            set
        };
        // What a defect cut short is refined by what was read of it.
        set.map(refined).map_err(|stopped| stopped.map(refined))
    }
}

/// The departure from PS3.5 Annex A.5, if any, in what follows the `deflate` stream that takes
/// the first `stream_len` bytes of `deflated`, the data set of a file at `base_offset` in the
/// input: "If the Deflate algorithm produces an odd number of bytes then a single trailing NULL
/// byte shall be added after the last byte of the deflated bit stream." The data set is the rest
/// of the input, so a stream of odd length must be followed by exactly one NULL byte, and one of
/// even length by nothing. The warning is located where the stream ends in the input, and tagged
/// with the element that declares the deflated encoding, Transfer Syntax UID (0002,0010).
fn deflate_trailer(
    deflated: &[u8],
    stream_len: usize,
    base_offset: u64,
) -> Option<ConformanceWarning> {
    let trailer = deflated.get(stream_len..).unwrap_or_default();
    let kind = match (trailer, stream_len % 2 == 1) {
        // Conformant: an even stream alone, an odd one and its pad.
        ([], false) | ([0], true) => return None,
        ([], true) => WarningKind::MissingDeflatePad,
        _ => WarningKind::DataAfterDeflateStream {
            length: token::stream_offset(trailer.len()),
        },
    };
    let offset = base_offset.saturating_add(token::stream_offset(stream_len));
    Some(ConformanceWarning::new(
        offset,
        tags::TRANSFER_SYNTAX_UID,
        kind,
    ))
}

/// The parse error of a failure of the source, met at `offset`.
fn io_error(offset: u64, error: &io::Error) -> ParseError {
    ParseError::Io {
        offset,
        kind: error.kind(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Limits, META_TRANSFER_SYNTAX, ParseError, ReadOptions, TokenError, read_file,
        read_file_with,
    };
    use crate::core::{Tag, Vr};
    use crate::dictionary::{tags, uids};
    use crate::encoding::{
        ByteOrder, ConformanceWarning, DecodeError, RawElement, TransferSyntax, WarningKind,
        encode_element,
    };
    use crate::object::{DataElement, FrameLayout, SpecificCharacterSet, TagPath, Value};
    use proptest::prelude::*;
    use std::borrow::Cow;

    const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

    /// Builds a minimal Part-10 file: preamble + DICM + group-length element + meta + data set.
    fn build_file(meta: &[RawElement<'_>], dataset: &[RawElement<'_>]) -> Vec<u8> {
        let mut meta_buf = Vec::new();
        for element in meta {
            encode_element(element, META_TRANSFER_SYNTAX, &mut meta_buf).expect("encodes meta");
        }
        let group_length = u32::try_from(meta_buf.len()).expect("fits");
        let group_length_element = RawElement::new(
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            Vr::Ul,
            group_length.to_le_bytes().to_vec(),
        );

        let mut file = vec![0_u8; 128];
        file.extend_from_slice(b"DICM");
        encode_element(&group_length_element, META_TRANSFER_SYNTAX, &mut file)
            .expect("encodes group length");
        file.extend_from_slice(&meta_buf);
        for element in dataset {
            encode_element(element, EXPLICIT, &mut file).expect("encodes data set");
        }
        file
    }

    /// A File Meta Information group naming `uid` as the transfer syntax (NUL-padded, PS3.5 §6.2).
    fn meta_with_transfer_syntax(uid: &str) -> Vec<RawElement<'static>> {
        vec![RawElement::new(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            format!("{uid}\0").into_bytes(),
        )]
    }

    fn explicit_vr_le_meta() -> Vec<RawElement<'static>> {
        meta_with_transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN)
    }

    #[test]
    fn reads_minimal_part10_file() {
        // Covers: REQ-PARSE-0001, REQ-PARSE-0002
        let dataset = [
            RawElement::new(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()),
            RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
        ];
        let bytes = build_file(&explicit_vr_le_meta(), &dataset);

        let file = read_file(&bytes).expect("reads");
        assert_eq!(
            file.meta.transfer_syntax(),
            Some(TransferSyntax::ExplicitVrLittleEndian)
        );
        assert_eq!(file.dataset.len(), 2);
        assert_eq!(
            file.dataset.get(tags::PATIENT_NAME).map(|e| e.vr),
            Some(Vr::Pn)
        );
    }

    /// A Part-10 file whose data set holds Patient's Name "DOE", odd-length as a non-conformant
    /// producer writes it, between two even elements. Returns the file and the name's offset.
    fn odd_length_file() -> (Vec<u8>, u64) {
        let mut bytes = build_file(
            &explicit_vr_le_meta(),
            &[RawElement::new(
                tags::SOP_CLASS_UID,
                Vr::Ui,
                b"1.2.3\0".to_vec(),
            )],
        );
        let offset = u64::try_from(bytes.len()).expect("fits");
        bytes.extend_from_slice(&[0x10, 0x00, 0x10, 0x00, b'P', b'N', 3, 0]);
        bytes.extend_from_slice(b"DOE");
        encode_element(
            &RawElement::new(tags::PATIENT_ID, Vr::Lo, b"12".to_vec()),
            EXPLICIT,
            &mut bytes,
        )
        .expect("encodes");
        (bytes, offset)
    }

    #[test]
    fn odd_length_value_reads_with_exactly_one_warning() {
        // Covers: REQ-ENC-0009
        let (bytes, offset) = odd_length_file();
        let file = read_file(&bytes).expect("reads leniently");
        let name = file.dataset.get(tags::PATIENT_NAME).expect("present");
        assert_eq!(name.value_bytes(), Some(&b"DOE"[..]), "read as it is");
        assert_eq!(
            file.dataset
                .get(tags::PATIENT_ID)
                .and_then(|e| e.value_bytes()),
            Some(&b"12"[..]),
            "and the next element after it"
        );
        let warning = ConformanceWarning::new(
            offset,
            tags::PATIENT_NAME,
            WarningKind::OddLength { length: 3 },
        );
        assert_eq!(file.warnings, [warning]);
        assert_eq!(
            file.clone().into_owned().warnings,
            [warning],
            "kept when detached"
        );
    }

    #[test]
    fn strict_reading_rejects_an_odd_length_value() {
        // Covers: REQ-ENC-0009
        let (bytes, offset) = odd_length_file();
        assert_eq!(
            read_file_with(&bytes, ReadOptions::new().with_strict(true)),
            Err(ParseError::NonConformant(ConformanceWarning::new(
                offset,
                tags::PATIENT_NAME,
                WarningKind::OddLength { length: 3 }
            )))
        );
    }

    #[test]
    fn a_conformant_file_reads_without_warnings_in_either_mode() {
        // Covers: REQ-ENC-0009
        let bytes = build_file(
            &explicit_vr_le_meta(),
            &[RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE".to_vec())], // padded to "DOE "
        );
        assert!(read_file(&bytes).expect("reads").warnings.is_empty());
        assert!(read_file_with(&bytes, ReadOptions::new().with_strict(true)).is_ok());
    }

    #[test]
    fn a_bare_data_set_collects_its_warnings_too() {
        // Covers: REQ-ENC-0009, REQ-PARSE-0007
        // Implicit VR LE, no header: an even element, then an odd one at offset 18.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[0x08, 0x00, 0x05, 0x00, 10, 0, 0, 0]);
        bytes.extend_from_slice(b"ISO_IR 100");
        bytes.extend_from_slice(&[0x10, 0x00, 0x10, 0x00, 3, 0, 0, 0]);
        bytes.extend_from_slice(b"DOE");
        let raw = ReadOptions::new().with_allow_raw(true);
        let file = read_file_with(&bytes, raw).expect("reads raw");
        assert_eq!(
            file.warnings,
            [ConformanceWarning::new(
                18,
                tags::PATIENT_NAME,
                WarningKind::OddLength { length: 3 }
            )]
        );
        assert!(matches!(
            read_file_with(&bytes, raw.with_strict(true)),
            Err(ParseError::NonConformant(_))
        ));
    }

    #[test]
    fn rejects_truncated_input() {
        // Covers: REQ-PARSE-0001
        assert_eq!(
            read_file(&[0_u8; 10]),
            Err(ParseError::Truncated { offset: 10 })
        );
    }

    #[test]
    fn rejects_missing_magic() {
        // Covers: REQ-PARSE-0001
        let mut bytes = vec![0_u8; 132];
        bytes[128..132].copy_from_slice(b"XXXX");
        assert_eq!(
            read_file(&bytes),
            Err(ParseError::MissingMagic { offset: 128 })
        );
    }

    #[test]
    fn rejects_unsupported_transfer_syntax() {
        // Covers: REQ-PARSE-0003
        // JPIP Referenced: pixel data lives behind a provider URL (PS3.5 A.6), not read.
        let meta = meta_with_transfer_syntax(uids::JPIP_REFERENCED);
        let bytes = build_file(&meta, &[]);
        assert_eq!(
            read_file(&bytes),
            Err(ParseError::UnsupportedTransferSyntax {
                offset: 132,
                uid: Some(uids::JPIP_REFERENCED.to_string())
            })
        );
        // A UID that is not a transfer syntax at all.
        let meta = meta_with_transfer_syntax(uids::CT_IMAGE_STORAGE);
        assert!(matches!(
            read_file(&build_file(&meta, &[])),
            Err(ParseError::UnsupportedTransferSyntax { uid: Some(_), .. })
        ));
    }

    /// Compresses `bytes` as one raw `deflate` stream (RFC 1951), as PS3.5 Annex A.5 specifies.
    fn deflate(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    /// Where the deflated data set of a [`deflated_file`] starts.
    fn deflated_stream_start() -> u64 {
        let meta = meta_with_transfer_syntax(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN);
        u64::try_from(build_file(&meta, &[]).len()).expect("fits")
    }

    /// A Deflated Explicit VR LE file: uncompressed File Meta, deflated data set.
    fn deflated_file(dataset: &[u8]) -> Vec<u8> {
        let mut bytes = build_file(
            &meta_with_transfer_syntax(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN),
            &[],
        );
        bytes.extend_from_slice(&deflate(dataset));
        bytes
    }

    #[test]
    fn a_deflated_data_set_past_the_limit_is_a_typed_error() {
        // Covers: REQ-PARSE-0016
        // 64 KiB of Pixel Data that deflates to a few hundred bytes.
        let mut dataset = Vec::new();
        encode_element(
            &RawElement::new(tags::PIXEL_DATA, Vr::Ob, vec![0; 64 * 1024]),
            EXPLICIT,
            &mut dataset,
        )
        .expect("encodes");
        let bytes = deflated_file(&dataset);
        let limited =
            |max| ReadOptions::new().with_limits(Limits::new().with_max_inflated_len(max));

        assert_eq!(
            read_file_with(&bytes, limited(16 * 1024)),
            Err(ParseError::Decode {
                offset: deflated_stream_start(),
                source: DecodeError::InflatedSizeExceeded { limit: 16 * 1024 }
            })
        );
        let file = read_file_with(&bytes, limited(dataset.len())).expect("exactly the limit");
        assert_eq!(file.dataset.len(), 1);
        assert!(read_file(&bytes).is_ok(), "far below the default");
        assert_eq!(
            ReadOptions::default().limits.max_inflated_len,
            256 * 1024 * 1024
        );
    }

    #[test]
    fn deflated_file_reads_to_the_same_dataset_as_its_uncompressed_twin() {
        // Covers: REQ-ENC-0010
        let dataset = twin_dataset(ByteOrder::LittleEndian);
        let mut plain = build_file(&explicit_vr_le_meta(), &[]);
        plain.extend_from_slice(&dataset);
        let deflated = deflated_file(&dataset);
        assert!(
            deflated.len() < plain.len(),
            "the fixture actually compresses"
        );

        let plain_file = read_file(&plain).expect("reads uncompressed");
        let deflated_file = read_file(&deflated).expect("reads deflated");
        assert_eq!(
            deflated_file.meta.transfer_syntax(),
            Some(TransferSyntax::DeflatedExplicitVrLittleEndian)
        );
        assert_eq!(deflated_file.dataset, plain_file.dataset);
        assert_eq!(
            deflated_file
                .dataset
                .get(tags::PATIENT_NAME)
                .and_then(|e| e.value_bytes()),
            Some(&b"DOE^JOHN"[..])
        );
    }

    #[test]
    fn deflated_file_with_empty_dataset_reads_as_empty() {
        // Covers: REQ-ENC-0010
        let empty_stream = deflated_file(&[]);
        assert_eq!(
            deflate(&[]).len() % 2,
            0,
            "an even stream: conformant unpadded"
        );
        // No stream at all after the File Meta Information is read the same way.
        let no_stream = build_file(
            &meta_with_transfer_syntax(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN),
            &[],
        );
        let strict = ReadOptions::new().with_strict(true);
        for bytes in [empty_stream, no_stream] {
            let file = read_file(&bytes).expect("reads");
            assert!(file.dataset.is_empty());
            assert!(file.warnings.is_empty(), "{:?}", file.warnings);
            let strictly = read_file_with(&bytes, strict).expect("reads strictly");
            assert!(strictly.dataset.is_empty());
            let recovered = super::read_file_recovering(&bytes, strict).expect("reads");
            assert!(
                recovered.diagnostics.is_empty(),
                "{:?}",
                recovered.diagnostics
            );
            assert!(recovered.file.dataset.is_empty());
        }
    }

    #[test]
    fn truncated_or_corrupt_deflate_stream_is_a_typed_error() {
        // Covers: REQ-ENC-0010, REQ-PARSE-0003
        let dataset = twin_dataset(ByteOrder::LittleEndian);
        let file = deflated_file(&dataset);
        let stream_start = build_file(
            &meta_with_transfer_syntax(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN),
            &[],
        )
        .len();
        let truncated = &file[..stream_start + (file.len() - stream_start) / 2];
        assert_eq!(
            read_file(truncated),
            Err(ParseError::Decode {
                offset: stream_start as u64,
                source: DecodeError::TruncatedDeflateStream
            })
        );

        let mut corrupt = file[..stream_start].to_vec();
        corrupt.extend_from_slice(&[0x07, 0xFF, 0xFF, 0xFF]); // reserved block type
        assert_eq!(
            read_file(&corrupt),
            Err(ParseError::Decode {
                offset: stream_start as u64,
                source: DecodeError::CorruptDeflateStream
            })
        );

        // Not deflated at all: the plain Explicit VR LE bytes under the deflated UID.
        let mut plain_under_deflated_uid = file[..stream_start].to_vec();
        plain_under_deflated_uid.extend_from_slice(&dataset);
        assert!(matches!(
            read_file(&plain_under_deflated_uid),
            Err(ParseError::Decode {
                source: DecodeError::CorruptDeflateStream | DecodeError::TruncatedDeflateStream,
                ..
            })
        ));
    }

    #[test]
    fn errors_inside_a_deflated_dataset_report_inflated_offsets() {
        // Covers: REQ-ENC-0010
        // An Item at the top level, 8 bytes into the inflated data set.
        let mut dataset = Vec::new();
        put_element(
            ByteOrder::LittleEndian,
            tags::PATIENT_ID,
            Vr::Lo,
            b"42",
            &mut dataset,
        );
        put_tag_length(ByteOrder::LittleEndian, tags::ITEM, 0, &mut dataset);
        assert_eq!(
            read_file(&deflated_file(&dataset)),
            Err(ParseError::Token(TokenError::UnexpectedItem { offset: 10 }))
        );
    }

    /// Appends `value` in the byte order `order`.
    fn put_u16(order: ByteOrder, value: u16, out: &mut Vec<u8>) {
        out.extend_from_slice(&match order {
            ByteOrder::LittleEndian => value.to_le_bytes(),
            ByteOrder::BigEndian => value.to_be_bytes(),
        });
    }

    fn put_u32(order: ByteOrder, value: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&match order {
            ByteOrder::LittleEndian => value.to_le_bytes(),
            ByteOrder::BigEndian => value.to_be_bytes(),
        });
    }

    /// Tag plus 4-byte length in `order`: items, delimiters, and the header of an SQ or UN
    /// element once its VR and reserved bytes are written.
    fn put_tag_length(order: ByteOrder, tag: Tag, length: u32, out: &mut Vec<u8>) {
        put_u16(order, tag.group, out);
        put_u16(order, tag.element, out);
        put_u32(order, length, out);
    }

    /// Encodes one element in Explicit VR with byte order `order`. `value` is given in the
    /// library's little-endian convention and swapped on the way out for a big-endian stream.
    fn put_element(order: ByteOrder, tag: Tag, vr: Vr, value: &[u8], out: &mut Vec<u8>) {
        put_u16(order, tag.group, out);
        put_u16(order, tag.element, out);
        out.extend_from_slice(vr.code().as_bytes());
        let len = u32::try_from(value.len()).expect("fits");
        if crate::encoding::uses_long_length_form(vr) {
            out.extend_from_slice(&[0, 0]);
            put_u32(order, len, out);
        } else {
            put_u16(order, u16::try_from(len).expect("fits"), out);
        }
        let mut value = value.to_vec();
        if order == ByteOrder::BigEndian {
            crate::encoding::swap_value_bytes(vr, &mut value);
        }
        out.extend_from_slice(&value);
    }

    /// Header of a sequence-like element (SQ, or UN with undefined length): tag, VR, reserved,
    /// 4-byte length.
    fn put_sequence_header(order: ByteOrder, tag: Tag, vr: Vr, length: u32, out: &mut Vec<u8>) {
        put_u16(order, tag.group, out);
        put_u16(order, tag.element, out);
        out.extend_from_slice(vr.code().as_bytes());
        out.extend_from_slice(&[0, 0]);
        put_u32(order, length, out);
    }

    /// The same data set encoded in Explicit VR with byte order `order`: plain elements of the
    /// binary and string VRs, a defined-length sequence, an undefined-length sequence, an
    /// undefined-length UN (whose items are Implicit VR LE whatever the enclosing order,
    /// PS3.5 §6.2.2) and OW pixel data.
    fn twin_dataset(order: ByteOrder) -> Vec<u8> {
        const UNDEFINED: u32 = 0xFFFF_FFFF;
        let mut out = Vec::new();
        put_element(order, tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0", &mut out);
        put_element(order, tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN", &mut out);
        put_element(order, tags::ROWS, Vr::Us, &512_u16.to_le_bytes(), &mut out);
        put_element(
            order,
            tags::FRAME_INCREMENT_POINTER,
            Vr::At,
            &[0x18, 0x00, 0x63, 0x10],
            &mut out,
        );
        put_element(
            order,
            tags::REAL_WORLD_VALUE_SLOPE,
            Vr::Fd,
            &1.5_f64.to_le_bytes(),
            &mut out,
        );

        // Defined-length sequence with one defined-length item.
        let mut item = Vec::new();
        put_element(
            order,
            tags::COLUMNS,
            Vr::Us,
            &256_u16.to_le_bytes(),
            &mut item,
        );
        let mut seq = Vec::new();
        put_tag_length(
            order,
            tags::ITEM,
            u32::try_from(item.len()).unwrap(),
            &mut seq,
        );
        seq.extend_from_slice(&item);
        put_sequence_header(
            order,
            tags::REFERENCED_IMAGE_SEQUENCE,
            Vr::Sq,
            u32::try_from(seq.len()).unwrap(),
            &mut out,
        );
        out.extend_from_slice(&seq);

        // Undefined-length sequence with one undefined-length item.
        put_sequence_header(
            order,
            tags::SOURCE_IMAGE_SEQUENCE,
            Vr::Sq,
            UNDEFINED,
            &mut out,
        );
        put_tag_length(order, tags::ITEM, UNDEFINED, &mut out);
        put_element(
            order,
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            b"9.9\0",
            &mut out,
        );
        put_tag_length(order, tags::ITEM_DELIMITATION_ITEM, 0, &mut out);
        put_tag_length(order, tags::SEQUENCE_DELIMITATION_ITEM, 0, &mut out);

        // UN of undefined length: the element header is in `order`, its value — items and their
        // delimiters included — is Implicit VR Little Endian.
        let le = ByteOrder::LittleEndian;
        put_sequence_header(order, Tag::new(0x0009, 0x1010), Vr::Un, UNDEFINED, &mut out);
        put_tag_length(le, tags::ITEM, UNDEFINED, &mut out);
        put_tag_length(le, tags::ROWS, 2, &mut out);
        out.extend_from_slice(&64_u16.to_le_bytes());
        put_tag_length(le, tags::ITEM_DELIMITATION_ITEM, 0, &mut out);
        put_tag_length(le, tags::SEQUENCE_DELIMITATION_ITEM, 0, &mut out);

        put_element(
            order,
            tags::PIXEL_DATA,
            Vr::Ow,
            &[0x34, 0x12, 0xCD, 0xAB],
            &mut out,
        );
        out
    }

    /// Every byte value in `set`, recursively, paired with whether it is borrowed.
    fn byte_values<'s, 'a>(set: &'s crate::object::Dataset<'a>) -> Vec<(&'s Cow<'a, [u8]>, Vr)> {
        let mut out = Vec::new();
        for element in set {
            match &element.value {
                Value::Bytes(bytes) => out.push((bytes, element.vr)),
                Value::Sequence(items) => items.iter().for_each(|i| out.extend(byte_values(i))),
                Value::Encapsulated(data) => {
                    out.extend(data.fragments.iter().map(|f| (f, element.vr)));
                }
                Value::Deferred(_) | Value::DeferredEncapsulated(_) => {
                    unreachable!("nothing is deferred")
                }
            }
        }
        out
    }

    fn is_within(slice: &[u8], buffer: &[u8]) -> bool {
        let range = buffer.as_ptr_range();
        slice.is_empty()
            || (range.contains(&slice.as_ptr()) && slice.as_ptr_range().end <= range.end)
    }

    #[test]
    fn little_endian_values_borrow_from_the_input_buffer() {
        let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
        bytes.extend_from_slice(&twin_dataset(ByteOrder::LittleEndian));
        bytes.extend_from_slice(&encapsulated_pixel_data(&[], &[&[1; 6], &[2; 4]]));

        let file = read_file(&bytes).expect("reads");
        let values: Vec<_> = byte_values(file.meta.elements())
            .into_iter()
            .chain(byte_values(&file.dataset))
            .collect();
        assert!(
            values.len() > 8,
            "fixture covers meta, nested items and fragments"
        );
        for (value, vr) in values {
            assert!(
                matches!(value, Cow::Borrowed(slice) if is_within(slice, &bytes)),
                "{}: {value:?} should borrow from the input",
                vr.code()
            );
        }

        // Detaching copies everything and the input can go away.
        let owned = file.into_owned();
        drop(bytes);
        assert!(
            byte_values(&owned.dataset)
                .iter()
                .all(|(value, _)| matches!(value, Cow::Owned(_)))
        );
    }

    #[test]
    fn big_endian_copies_only_the_values_it_byte_swaps() {
        let mut be = build_file(
            &meta_with_transfer_syntax(uids::EXPLICIT_VR_BIG_ENDIAN),
            &[],
        );
        be.extend_from_slice(&twin_dataset(ByteOrder::BigEndian));

        let file = read_file(&be).expect("reads");
        let mut checked = 0;
        for element in &file.dataset {
            let values = match &element.value {
                Value::Bytes(bytes) => vec![(bytes, element.vr)],
                // Items of an SQ are encoded in the stream's byte order. Those of a UN sequence
                // are Implicit VR Little Endian whatever the stream (PS3.5 §6.2.2), so nothing in
                // them is swapped and everything is borrowed.
                Value::Sequence(items) if element.vr == Vr::Sq => {
                    items.iter().flat_map(byte_values).collect()
                }
                Value::Sequence(items) => {
                    for (value, vr) in items.iter().flat_map(byte_values) {
                        assert!(matches!(value, Cow::Borrowed(_)), "UN item {}", vr.code());
                        checked += 1;
                    }
                    continue;
                }
                Value::Encapsulated(_) => unreachable!("fixture has no encapsulated pixel data"),
                Value::Deferred(_) | Value::DeferredEncapsulated(_) => {
                    unreachable!("nothing is deferred")
                }
            };
            for (value, vr) in values {
                let mut word = [1, 2, 3, 4, 5, 6, 7, 8];
                crate::encoding::swap_value_bytes(vr, &mut word);
                let swapped = word != [1, 2, 3, 4, 5, 6, 7, 8];
                assert_eq!(
                    matches!(value, Cow::Owned(_)),
                    swapped,
                    "{}: {value:?}",
                    vr.code()
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 8,
            "fixture covers strings, binary VRs, SQ and UN items"
        );
    }

    #[test]
    fn deflated_values_are_owned() {
        let bytes = deflated_file(&twin_dataset(ByteOrder::LittleEndian));
        let file = read_file(&bytes).expect("reads");
        let values = byte_values(&file.dataset);
        assert!(!values.is_empty());
        assert!(
            values
                .iter()
                .all(|(value, _)| matches!(value, Cow::Owned(_)))
        );
    }

    #[test]
    fn big_endian_file_reads_to_the_same_dataset_as_its_little_endian_twin() {
        // Covers: REQ-ENC-0005
        let mut le = build_file(&explicit_vr_le_meta(), &[]);
        le.extend_from_slice(&twin_dataset(ByteOrder::LittleEndian));
        let mut be = build_file(
            &meta_with_transfer_syntax(uids::EXPLICIT_VR_BIG_ENDIAN),
            &[],
        );
        be.extend_from_slice(&twin_dataset(ByteOrder::BigEndian));

        let le_file = read_file(&le).expect("reads little endian");
        let be_file = read_file(&be).expect("reads big endian");
        assert_eq!(
            be_file.meta.transfer_syntax(),
            Some(TransferSyntax::ExplicitVrBigEndian)
        );
        assert_eq!(be_file.dataset, le_file.dataset);

        // The values are little endian in memory: what a typed accessor will read.
        let u16_of = |tag| {
            be_file
                .dataset
                .get(tag)
                .and_then(|e| e.value_bytes())
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
        };
        assert_eq!(u16_of(tags::ROWS), Some(512));
        assert_eq!(
            be_file
                .dataset
                .get(tags::REAL_WORLD_VALUE_SLOPE)
                .and_then(|e| e.value_bytes()),
            Some(&1.5_f64.to_le_bytes()[..])
        );
        assert_eq!(
            be_file
                .dataset
                .get(tags::PIXEL_DATA)
                .and_then(|e| e.value_bytes()),
            Some(&[0x34, 0x12, 0xCD, 0xAB][..])
        );
        let nested = be_file
            .dataset
            .get_path(&TagPath::from_element_path(
                &[(tags::REFERENCED_IMAGE_SEQUENCE, 0)],
                tags::COLUMNS,
            ))
            .and_then(|e| e.value_bytes())
            .map(|b| u16::from_le_bytes([b[0], b[1]]));
        assert_eq!(nested, Some(256), "swapped inside a big-endian item");
        let un_nested = be_file
            .dataset
            .get_path(&TagPath::from_element_path(
                &[(Tag::new(0x0009, 0x1010), 0)],
                tags::ROWS,
            ))
            .and_then(|e| e.value_bytes())
            .map(|b| u16::from_le_bytes([b[0], b[1]]));
        assert_eq!(
            un_nested,
            Some(64),
            "not swapped inside an implicit VR LE UN item"
        );
    }

    #[test]
    fn reads_implicit_vr_le_dataset() {
        // Covers: REQ-ENC-0004, REQ-PARSE-0002
        let meta = meta_with_transfer_syntax(uids::IMPLICIT_VR_LITTLE_ENDIAN);
        let mut bytes = build_file(&meta, &[]);
        // Hand-built Implicit VR LE data set: tag, 4-byte length, value — no VR field.
        for (tag, value) in [
            (tags::PATIENT_NAME, &b"DOE^JOHN"[..]),
            (Tag::new(0x0009, 0x0010), b"ACME 1.0"),
            (Tag::new(0x0009, 0x1001), &[0xDE, 0xAD]),
            (tags::PIXEL_DATA, &[0x00; 4]),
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
                .get(tags::PATIENT_NAME)
                .and_then(|el| el.value_bytes()),
            Some(&b"DOE^JOHN"[..])
        );
    }

    /// An Explicit VR LE Referenced Image Sequence (0008,1140) with two items, each holding a
    /// Referenced SOP Instance UID (0008,1155); the first item also nests a second-level
    /// sequence. `undefined` selects undefined lengths with delimiters for every level.
    fn nested_sequence(undefined: bool) -> Vec<u8> {
        fn tag_len(tag: Tag, len: u32, out: &mut Vec<u8>) {
            out.extend_from_slice(&tag.group.to_le_bytes());
            out.extend_from_slice(&tag.element.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
        }
        fn item(content: &[u8], undefined: bool, out: &mut Vec<u8>) {
            let len = if undefined {
                0xFFFF_FFFF
            } else {
                u32::try_from(content.len()).unwrap()
            };
            tag_len(tags::ITEM, len, out);
            out.extend_from_slice(content);
            if undefined {
                tag_len(tags::ITEM_DELIMITATION_ITEM, 0, out);
            }
        }
        fn sequence(tag: Tag, items: &[u8], undefined: bool, out: &mut Vec<u8>) {
            out.extend_from_slice(&tag.group.to_le_bytes());
            out.extend_from_slice(&tag.element.to_le_bytes());
            out.extend_from_slice(b"SQ\0\0");
            let len = if undefined {
                0xFFFF_FFFF
            } else {
                u32::try_from(items.len()).unwrap()
            };
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(items);
            if undefined {
                tag_len(tags::SEQUENCE_DELIMITATION_ITEM, 0, out);
            }
        }
        let uid = |text: &[u8]| {
            let mut out = Vec::new();
            encode_element(
                &RawElement::new(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, text.to_vec()),
                EXPLICIT,
                &mut out,
            )
            .expect("encodes");
            out
        };

        // Inner sequence: one item with UID "9.9\0".
        let mut inner_items = Vec::new();
        item(&uid(b"9.9\0"), undefined, &mut inner_items);
        let mut inner = Vec::new();
        sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            &inner_items,
            undefined,
            &mut inner,
        );

        // First outer item: UID "1.1\0" then the inner sequence; second: UID "2.2\0".
        let mut first = uid(b"1.1\0");
        first.extend_from_slice(&inner);
        let mut outer_items = Vec::new();
        item(&first, undefined, &mut outer_items);
        item(&uid(b"2.2\0"), undefined, &mut outer_items);
        let mut outer = Vec::new();
        sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            &outer_items,
            undefined,
            &mut outer,
        );
        outer
    }

    #[test]
    fn reads_nested_sequences_into_nested_data_sets() {
        // Covers: REQ-ENC-0006, REQ-ENC-0007, REQ-OBJ-0009
        let sq = tags::REFERENCED_IMAGE_SEQUENCE;
        let uid = tags::REFERENCED_SOP_INSTANCE_UID;
        for undefined in [false, true] {
            let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
            bytes.extend_from_slice(&nested_sequence(undefined));
            let file = read_file(&bytes).unwrap_or_else(|e| panic!("undefined={undefined}: {e}"));

            let element = file.dataset.get(sq).expect("sequence present");
            assert_eq!(element.vr, Vr::Sq);
            let items = element.items().expect("is a sequence");
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].len(), 2, "UID + nested sequence");
            assert_eq!(items[1].len(), 1);

            let value = |path: &[(Tag, usize)]| {
                file.dataset
                    .get_path(&TagPath::from_element_path(path, uid))
                    .and_then(|e| e.value_bytes())
                    .map(<[u8]>::to_vec)
            };
            assert_eq!(value(&[(sq, 0)]), Some(b"1.1\0".to_vec()));
            assert_eq!(value(&[(sq, 1)]), Some(b"2.2\0".to_vec()));
            assert_eq!(value(&[(sq, 0), (sq, 0)]), Some(b"9.9\0".to_vec()));
            assert_eq!(value(&[(sq, 1), (sq, 0)]), None);
        }
    }

    #[test]
    fn undefined_length_un_reads_as_a_sequence_keeping_vr_un() {
        // Covers: REQ-ENC-0011, REQ-OBJ-0009
        let private = Tag::new(0x0009, 0x1010);
        let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
        // (0009,1010) UN, undefined length; one undefined-length item whose content is
        // Implicit VR LE: (0010,0010) length 4 "DOE ".
        bytes.extend_from_slice(&[
            0x09, 0x00, 0x10, 0x10, b'U', b'N', 0, 0, 0xFF, 0xFF, 0xFF, 0xFF,
        ]);
        bytes.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF]);
        bytes.extend_from_slice(&[0x10, 0x00, 0x10, 0x00, 4, 0, 0, 0, b'D', b'O', b'E', b' ']);
        bytes.extend_from_slice(&[0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0]);
        bytes.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);

        let file = read_file(&bytes).expect("reads");
        let element = file.dataset.get(private).expect("present");
        assert_eq!(element.vr, Vr::Un);
        let name = file
            .dataset
            .get_path(&TagPath::from_element_path(
                &[(private, 0)],
                tags::PATIENT_NAME,
            ))
            .expect("nested element");
        assert_eq!(name.vr, Vr::Pn, "resolved from the dictionary");
        assert_eq!(name.value_bytes(), Some(&b"DOE "[..]));
    }

    #[test]
    fn malformed_sequence_structure_is_a_typed_error_with_offset() {
        // Covers: REQ-ENC-0006, REQ-PARSE-0006
        let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
        let dataset_offset = u64::try_from(bytes.len()).expect("fits");
        // An Item at the top level of the data set.
        bytes.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0]);
        assert_eq!(
            read_file(&bytes),
            Err(ParseError::Token(TokenError::UnexpectedItem {
                offset: dataset_offset
            }))
        );
    }

    /// Encapsulated Pixel Data: an undefined-length OB (7FE0,0010) with the given offset table
    /// and fragments (PS3.5 Annex A.4).
    fn encapsulated_pixel_data(offset_table: &[u32], fragments: &[&[u8]]) -> Vec<u8> {
        fn item(content: &[u8], out: &mut Vec<u8>) {
            out.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0]);
            out.extend_from_slice(&u32::try_from(content.len()).unwrap().to_le_bytes());
            out.extend_from_slice(content);
        }
        let mut out = vec![
            0xE0, 0x7F, 0x10, 0x00, b'O', b'B', 0, 0, 0xFF, 0xFF, 0xFF, 0xFF,
        ];
        let table: Vec<u8> = offset_table.iter().flat_map(|o| o.to_le_bytes()).collect();
        item(&table, &mut out);
        for fragment in fragments {
            item(fragment, &mut out);
        }
        out.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
        out
    }

    /// One fixture per supported transfer syntax: the same two elements — Patient's Name and
    /// Rows — encoded as that syntax requires, plus encapsulated Pixel Data for the encapsulated
    /// syntaxes. Each must parse to the same values.
    #[test]
    fn every_supported_transfer_syntax_reads_its_fixture() {
        // Covers: REQ-PARSE-0004
        use crate::encoding::ENCAPSULATED;

        const NAME: &[u8] = b"DOE^JOHN";
        const ROWS: u16 = 512;
        const FRAGMENTS: [&[u8]; 2] = [&[0xFF, 0xD8, 0xFF, 0xE0], &[0xFF, 0xD9, 0x00, 0x00]];

        fn explicit(order: ByteOrder) -> Vec<u8> {
            let mut out = Vec::new();
            put_element(order, tags::PATIENT_NAME, Vr::Pn, NAME, &mut out);
            put_element(order, tags::ROWS, Vr::Us, &ROWS.to_le_bytes(), &mut out);
            out
        }
        fn implicit() -> Vec<u8> {
            let mut out = Vec::new();
            for (tag, value) in [
                (tags::PATIENT_NAME, NAME),
                (tags::ROWS, &ROWS.to_le_bytes()),
            ] {
                put_tag_length(
                    ByteOrder::LittleEndian,
                    tag,
                    u32::try_from(value.len()).unwrap(),
                    &mut out,
                );
                out.extend_from_slice(value);
            }
            out
        }
        fn encapsulated() -> Vec<u8> {
            let mut out = explicit(ByteOrder::LittleEndian);
            out.extend_from_slice(&encapsulated_pixel_data(&[], &FRAGMENTS));
            out
        }

        // The matrix: (transfer syntax UID, data set bytes, expected variant).
        let mut cases: Vec<(&str, Vec<u8>, TransferSyntax)> = vec![
            (
                uids::IMPLICIT_VR_LITTLE_ENDIAN,
                implicit(),
                TransferSyntax::ImplicitVrLittleEndian,
            ),
            (
                uids::EXPLICIT_VR_LITTLE_ENDIAN,
                explicit(ByteOrder::LittleEndian),
                TransferSyntax::ExplicitVrLittleEndian,
            ),
            (
                uids::EXPLICIT_VR_BIG_ENDIAN,
                explicit(ByteOrder::BigEndian),
                TransferSyntax::ExplicitVrBigEndian,
            ),
            (
                uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
                deflate(&explicit(ByteOrder::LittleEndian)),
                TransferSyntax::DeflatedExplicitVrLittleEndian,
            ),
        ];
        for uid in ENCAPSULATED {
            cases.push((
                uid,
                encapsulated(),
                TransferSyntax::from_uid(uid).expect("listed"),
            ));
        }
        assert_eq!(cases.len(), 4 + ENCAPSULATED.len());

        for (uid, dataset, expected) in &cases {
            let mut bytes = build_file(&meta_with_transfer_syntax(uid), &[]);
            bytes.extend_from_slice(dataset);
            let file = read_file(&bytes).unwrap_or_else(|e| panic!("{uid}: {e}"));
            assert_eq!(file.meta.transfer_syntax(), Some(*expected), "{uid}");

            let name = file
                .dataset
                .get(tags::PATIENT_NAME)
                .unwrap_or_else(|| panic!("{uid}"));
            assert_eq!((name.vr, name.value_bytes()), (Vr::Pn, Some(NAME)), "{uid}");
            let rows = file
                .dataset
                .get(tags::ROWS)
                .unwrap_or_else(|| panic!("{uid}"));
            assert_eq!(rows.vr, Vr::Us, "{uid}");
            assert_eq!(
                rows.value_bytes().map(|b| u16::from_le_bytes([b[0], b[1]])),
                Some(ROWS),
                "{uid}: little endian in memory"
            );

            let pixel_data = file.dataset.get(tags::PIXEL_DATA);
            if expected.is_encapsulated() {
                let data = pixel_data
                    .and_then(|e| e.encapsulated())
                    .unwrap_or_else(|| panic!("{uid}: pixel data as fragments"));
                assert_eq!(data.fragments, FRAGMENTS.map(<[u8]>::to_vec), "{uid}");
                assert!(data.offset_table.is_empty(), "{uid}");
                assert_eq!(file.dataset.len(), 3, "{uid}");
            } else {
                assert!(pixel_data.is_none(), "{uid}");
                assert_eq!(file.dataset.len(), 2, "{uid}");
            }
        }
    }

    #[test]
    fn reads_encapsulated_pixel_data_as_offset_table_and_fragments() {
        // Covers: REQ-ENC-0008, REQ-OBJ-0010
        let pixel_data = tags::PIXEL_DATA;
        let frames: [&[u8]; 3] = [&[0xA1; 6], &[0xB2; 4], &[0xC3; 2]];
        for (table, layout) in [
            // Empty BOT, one fragment per frame.
            (&[][..], FrameLayout::new().with_number_of_frames(3)),
            (&[0, 14, 26][..], FrameLayout::new()), // populated BOT
        ] {
            let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
            bytes.extend_from_slice(&encapsulated_pixel_data(table, &frames));
            let file = read_file(&bytes).expect("reads");

            let element = file.dataset.get(pixel_data).expect("present");
            assert_eq!(element.vr, Vr::Ob);
            let data = element.encapsulated().expect("encapsulated");
            assert_eq!(data.offset_table, table);
            assert_eq!(data.fragments, frames.map(<[u8]>::to_vec));
            assert_eq!(data.frame_count(&layout), Some(3));
            assert_eq!(
                data.frame_fragments(1, &layout),
                Some(&[Cow::Borrowed(&[0xB2; 4][..])][..])
            );
        }
    }

    #[test]
    fn sequence_items_inherit_the_specific_character_set_unless_they_have_their_own() {
        // Covers: REQ-OBJ-0007 — PS3.3 §C.12.1.1.2
        const UNDEFINED: u32 = 0xFFFF_FFFF;
        let le = ByteOrder::LittleEndian;
        let mut body = Vec::new();
        put_element(
            le,
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            b"ISO_IR 100",
            &mut body,
        );
        put_element(le, tags::PATIENT_NAME, Vr::Pn, b"M\xFCller^Hans", &mut body);
        put_element(le, tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL", &mut body);

        // Item 0 inherits Latin-1; item 1 says Cyrillic; item 2 is nested inside item 1 and
        // inherits Cyrillic from it.
        put_sequence_header(
            le,
            tags::REFERENCED_STUDY_SEQUENCE,
            Vr::Sq,
            UNDEFINED,
            &mut body,
        );
        put_tag_length(le, tags::ITEM, UNDEFINED, &mut body);
        put_element(le, tags::PATIENT_ID, Vr::Lo, b"Andr\xE9", &mut body);
        put_tag_length(le, tags::ITEM_DELIMITATION_ITEM, 0, &mut body);
        put_tag_length(le, tags::ITEM, UNDEFINED, &mut body);
        put_element(
            le,
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            b"ISO_IR 144",
            &mut body,
        );
        put_element(le, tags::PATIENT_ID, Vr::Lo, b"\xB8\xD2\xD0\xDD", &mut body);
        put_sequence_header(
            le,
            tags::REFERENCED_IMAGE_SEQUENCE,
            Vr::Sq,
            UNDEFINED,
            &mut body,
        );
        put_tag_length(le, tags::ITEM, UNDEFINED, &mut body);
        put_element(le, tags::PATIENT_ID, Vr::Lo, b"\xB8\xD2\xD0\xDD", &mut body);
        put_tag_length(le, tags::ITEM_DELIMITATION_ITEM, 0, &mut body);
        put_tag_length(le, tags::SEQUENCE_DELIMITATION_ITEM, 0, &mut body);
        put_tag_length(le, tags::ITEM_DELIMITATION_ITEM, 0, &mut body);
        put_tag_length(le, tags::SEQUENCE_DELIMITATION_ITEM, 0, &mut body);

        let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
        bytes.extend_from_slice(&body);
        let file = read_file(&bytes).expect("reads");
        let set = &file.dataset;
        assert_eq!(set.character_set(), SpecificCharacterSet::IsoIr100);
        assert_eq!(
            file.meta.elements().character_set(),
            SpecificCharacterSet::Default,
            "File Meta Information is always in the default repertoire"
        );

        let name = set.get(tags::PATIENT_NAME).unwrap();
        assert_eq!(
            name.strings_in(set.character_set()).unwrap(),
            ["Müller^Hans"]
        );
        assert!(
            name.strings().is_err(),
            "the default repertoire does not cover 0xFC"
        );
        let kind = set.get(tags::IMAGE_TYPE).unwrap();
        assert_eq!(kind.strings_in(set.character_set()).unwrap(), ["ORIGINAL"]);

        let item0 = set.item(tags::REFERENCED_STUDY_SEQUENCE, 0).unwrap();
        assert_eq!(
            item0.character_set(),
            SpecificCharacterSet::IsoIr100,
            "inherited"
        );
        let id0 = item0.get(tags::PATIENT_ID).unwrap();
        assert_eq!(id0.strings_in(item0.character_set()).unwrap(), ["André"]);

        let item1 = set.item(tags::REFERENCED_STUDY_SEQUENCE, 1).unwrap();
        assert_eq!(
            item1.character_set(),
            SpecificCharacterSet::IsoIr144,
            "its own"
        );
        let id1 = item1.get(tags::PATIENT_ID).unwrap();
        assert_eq!(id1.strings_in(item1.character_set()).unwrap(), ["Иван"]);

        let nested = item1.item(tags::REFERENCED_IMAGE_SEQUENCE, 0).unwrap();
        assert_eq!(
            nested.character_set(),
            SpecificCharacterSet::IsoIr144,
            "inherited from the item, not the top level"
        );
        let id2 = nested.get(tags::PATIENT_ID).unwrap();
        assert_eq!(id2.strings_in(nested.character_set()).unwrap(), ["Иван"]);

        // Detaching keeps the context.
        let owned = file.into_owned();
        let item0 = owned
            .dataset
            .item(tags::REFERENCED_STUDY_SEQUENCE, 0)
            .unwrap();
        assert_eq!(item0.character_set(), SpecificCharacterSet::IsoIr100);
    }

    /// A file in `order` holding one element of each binary VR with the given values.
    fn numeric_file(
        order: ByteOrder,
        u16s: &[u16],
        i32s: &[i32],
        f64s: &[f64],
        tags_: &[Tag],
    ) -> Vec<u8> {
        let le = |it: &mut dyn Iterator<Item = Vec<u8>>| it.flatten().collect::<Vec<u8>>();
        let mut body = Vec::new();
        put_element(
            order,
            tags::ROWS,
            Vr::Us,
            &le(&mut u16s.iter().map(|v| v.to_le_bytes().to_vec())),
            &mut body,
        );
        put_element(
            order,
            tags::REFERENCE_PIXEL_X0,
            Vr::Sl,
            &le(&mut i32s.iter().map(|v| v.to_le_bytes().to_vec())),
            &mut body,
        );
        put_element(
            order,
            tags::REAL_WORLD_VALUE_SLOPE,
            Vr::Fd,
            &le(&mut f64s.iter().map(|v| v.to_le_bytes().to_vec())),
            &mut body,
        );
        put_element(
            order,
            tags::FRAME_INCREMENT_POINTER,
            Vr::At,
            &le(&mut tags_
                .iter()
                .map(|t| [t.group.to_le_bytes(), t.element.to_le_bytes()].concat())),
            &mut body,
        );
        put_element(
            order,
            tags::PIXEL_DATA,
            Vr::Ow,
            &le(&mut u16s.iter().map(|v| v.to_le_bytes().to_vec())),
            &mut body,
        );
        let meta = match order {
            ByteOrder::LittleEndian => explicit_vr_le_meta(),
            ByteOrder::BigEndian => meta_with_transfer_syntax(uids::EXPLICIT_VR_BIG_ENDIAN),
        };
        let mut bytes = build_file(&meta, &[]);
        bytes.extend_from_slice(&body);
        bytes
    }

    /// Valid files to damage: Explicit VR LE with sequences of both length forms and
    /// encapsulated Pixel Data, Explicit VR BE, and Implicit VR LE.
    fn damageable_files() -> Vec<Vec<u8>> {
        let mut explicit = build_file(&explicit_vr_le_meta(), &[]);
        explicit.extend_from_slice(&nested_sequence(true));
        explicit.extend_from_slice(&encapsulated_pixel_data(&[0], &[b"ab", b"cdef"]));
        let mut big_endian = build_file(
            &meta_with_transfer_syntax(uids::EXPLICIT_VR_BIG_ENDIAN),
            &[],
        );
        big_endian.extend_from_slice(&twin_dataset(ByteOrder::BigEndian));
        let mut implicit = build_file(
            &meta_with_transfer_syntax(uids::IMPLICIT_VR_LITTLE_ENDIAN),
            &[],
        );
        implicit.extend_from_slice(&[0x10, 0x00, 0x10, 0x00, 8, 0, 0, 0]);
        implicit.extend_from_slice(b"DOE^JOHN");
        vec![explicit, big_endian, implicit]
    }

    proptest! {
        #[test]
        fn errors_on_damaged_files_point_into_the_input(
            which in 0_usize..3,
            edits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..6),
            cut in any::<prop::sample::Index>(),
            truncate in any::<bool>(),
            raw in any::<bool>(),
        ) {
            // Covers: REQ-PARSE-0006
            let mut bytes = damageable_files().swap_remove(which);
            for (at, byte) in edits {
                let at = at.index(bytes.len());
                bytes[at] = byte;
            }
            if truncate {
                bytes.truncate(cut.index(bytes.len() + 1));
            }
            let options = ReadOptions::new().with_allow_raw(raw).with_strict(true);
            if let Err(error) = read_file_with(&bytes, options) {
                prop_assert!(
                    error.offset() <= u64::try_from(bytes.len()).expect("fits"),
                    "{error:?} points past the {} input bytes",
                    bytes.len()
                );
            }
        }

        #[test]
        fn binary_values_read_back_from_either_byte_order(
            u16s in proptest::collection::vec(any::<u16>(), 0..16),
            i32s in proptest::collection::vec(any::<i32>(), 0..8),
            f64s in proptest::collection::vec(any::<f64>(), 0..8),
            tag_words in proptest::collection::vec((any::<u16>(), any::<u16>()), 0..4),
        ) {
            // Covers: REQ-OBJ-0002
            let expected_tags: Vec<Tag> = tag_words.iter().map(|&(g, e)| Tag::new(g, e)).collect();
            for order in [ByteOrder::LittleEndian, ByteOrder::BigEndian] {
                let bytes = numeric_file(order, &u16s, &i32s, &f64s, &expected_tags);
                let file = read_file(&bytes).expect("reads");
                let set = &file.dataset;
                let rows = set.get(tags::ROWS).unwrap().as_u16s().unwrap();
                prop_assert_eq!(rows.as_ref(), &u16s[..]);
                let pixels = set.get(tags::PIXEL_DATA).unwrap().as_u16s().unwrap();
                prop_assert_eq!(pixels.as_ref(), &u16s[..]);
                let x0 = set.get(tags::REFERENCE_PIXEL_X0).unwrap().as_i32s().unwrap();
                prop_assert_eq!(x0.as_ref(), &i32s[..]);
                // NaN != NaN, so compare bit patterns.
                let read_bits: Vec<u64> = set.get(tags::REAL_WORLD_VALUE_SLOPE).unwrap().as_f64s().unwrap().iter().map(|v| v.to_bits()).collect();
                let want_bits: Vec<u64> = f64s.iter().map(|v| v.to_bits()).collect();
                prop_assert_eq!(read_bits, want_bits);
                prop_assert_eq!(set.get(tags::FRAME_INCREMENT_POINTER).unwrap().as_tags().unwrap(), expected_tags.clone());
            }
        }
    }

    #[test]
    fn multi_fragment_frames_follow_the_offset_table() {
        // Covers: REQ-ENC-0008, REQ-OBJ-0010
        // Two frames: the first spans two fragments (offsets 0 and 14), the second starts at 26.
        let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
        bytes.extend_from_slice(&encapsulated_pixel_data(
            &[0, 26],
            &[&[1; 6], &[2; 4], &[3; 2]],
        ));
        let file = read_file(&bytes).expect("reads");
        let data = file
            .dataset
            .get(tags::PIXEL_DATA)
            .and_then(DataElement::encapsulated)
            .expect("encapsulated");
        let layout = FrameLayout::new();
        assert_eq!(data.frame_count(&layout), Some(2));
        assert_eq!(
            data.frame_fragments(0, &layout),
            Some(&[Cow::Borrowed(&[1; 6][..]), Cow::Borrowed(&[2; 4][..])][..])
        );
        assert_eq!(
            data.frame_fragments(1, &layout),
            Some(&[Cow::Borrowed(&[3; 2][..])][..])
        );
    }

    #[test]
    fn offset_table_not_a_multiple_of_four_bytes_is_an_error() {
        // Covers: REQ-ENC-0008, REQ-PARSE-0006
        let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
        let table_offset = u64::try_from(bytes.len() + 12).expect("fits");
        bytes.extend_from_slice(&[
            0xE0, 0x7F, 0x10, 0x00, b'O', b'B', 0, 0, 0xFF, 0xFF, 0xFF, 0xFF,
        ]);
        bytes.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
        assert_eq!(
            read_file(&bytes),
            Err(ParseError::InvalidOffsetTable {
                offset: table_offset
            })
        );
    }

    /// Pads a UID to even length with a NUL (PS3.5 §6.2).
    fn ui(text: &str) -> Vec<u8> {
        let mut value = text.as_bytes().to_vec();
        if value.len() % 2 == 1 {
            value.push(0);
        }
        value
    }

    /// The File Meta Information of [`file_from_elsewhere`]: another implementation's identity,
    /// and an optional element.
    fn elsewhere_meta() -> Vec<RawElement<'static>> {
        vec![
            RawElement::new(
                tags::FILE_META_INFORMATION_VERSION,
                Vr::Ob,
                vec![0x00, 0x01],
            ),
            RawElement::new(
                tags::MEDIA_STORAGE_SOP_CLASS_UID,
                Vr::Ui,
                ui(uids::CT_IMAGE_STORAGE),
            ),
            RawElement::new(
                tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
                Vr::Ui,
                ui("1.2.3.4.5"),
            ),
            RawElement::new(
                tags::TRANSFER_SYNTAX_UID,
                Vr::Ui,
                ui(uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ),
            RawElement::new(tags::IMPLEMENTATION_CLASS_UID, Vr::Ui, ui("1.2.826.0.1.99")),
            RawElement::new(
                tags::IMPLEMENTATION_VERSION_NAME,
                Vr::Sh,
                b"OTHER_1 ".to_vec(),
            ),
            RawElement::new(
                tags::SOURCE_APPLICATION_ENTITY_TITLE,
                Vr::Ae,
                b"MODALITY".to_vec(),
            ),
        ]
    }

    /// A file as another implementation might write it: a used preamble, its own identity, and
    /// sequences whose length forms mix — an undefined-length sequence of a defined-length and an
    /// undefined-length item, a defined-length sequence holding an undefined-length item, and an
    /// undefined-length UN whose item has a defined length (PS3.5 §7.5, §6.2.2).
    fn file_from_elsewhere() -> Vec<u8> {
        const UNDEFINED: u32 = 0xFFFF_FFFF;
        let le = ByteOrder::LittleEndian;
        let mut bytes = build_file(&elsewhere_meta(), &[]);
        bytes[..4].copy_from_slice(b"II*\0"); // a TIFF header in the preamble (PS3.10 §7.1)

        let mut body = Vec::new();
        put_element(
            le,
            tags::SOP_CLASS_UID,
            Vr::Ui,
            &ui(uids::CT_IMAGE_STORAGE),
            &mut body,
        );
        put_element(
            le,
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            &ui("1.2.3.4.5"),
            &mut body,
        );

        // Undefined-length sequence: a defined-length item, then an undefined-length one.
        put_sequence_header(
            le,
            tags::REFERENCED_IMAGE_SEQUENCE,
            Vr::Sq,
            UNDEFINED,
            &mut body,
        );
        let mut item = Vec::new();
        put_element(
            le,
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            &ui("9.9"),
            &mut item,
        );
        put_tag_length(
            le,
            tags::ITEM,
            u32::try_from(item.len()).unwrap(),
            &mut body,
        );
        body.extend_from_slice(&item);
        put_tag_length(le, tags::ITEM, UNDEFINED, &mut body);
        put_element(
            le,
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            &ui("8.8"),
            &mut body,
        );
        put_tag_length(le, tags::ITEM_DELIMITATION_ITEM, 0, &mut body);
        put_tag_length(le, tags::SEQUENCE_DELIMITATION_ITEM, 0, &mut body);

        // Defined-length sequence holding one undefined-length item.
        let mut seq = Vec::new();
        put_tag_length(le, tags::ITEM, UNDEFINED, &mut seq);
        put_element(
            le,
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            &ui("7.7"),
            &mut seq,
        );
        put_tag_length(le, tags::ITEM_DELIMITATION_ITEM, 0, &mut seq);
        put_sequence_header(
            le,
            tags::SOURCE_IMAGE_SEQUENCE,
            Vr::Sq,
            u32::try_from(seq.len()).unwrap(),
            &mut body,
        );
        body.extend_from_slice(&seq);

        // UN of undefined length whose item has a defined length (Implicit VR LE inside).
        put_sequence_header(le, Tag::new(0x0009, 0x1010), Vr::Un, UNDEFINED, &mut body);
        put_tag_length(le, tags::ITEM, 10, &mut body);
        put_tag_length(le, tags::ROWS, 2, &mut body);
        body.extend_from_slice(&64_u16.to_le_bytes());
        put_tag_length(le, tags::SEQUENCE_DELIMITATION_ITEM, 0, &mut body);

        bytes.extend_from_slice(&body);
        bytes
    }

    #[test]
    fn reading_records_the_preamble_and_every_length_form() {
        // Covers: REQ-PARSE-0009
        use crate::encoding::SequenceLength::{Defined, Undefined};
        let bytes = file_from_elsewhere();
        let file = read_file(&bytes).expect("reads");
        assert_eq!(&file.preamble[..4], b"II*\0");
        assert_eq!(&file.preamble[4..], &[0; 124][..]);

        let set = &file.dataset;
        let forms = |tag| {
            let element = set.get(tag).expect("present");
            let items = element.items().expect("a sequence");
            (
                element.sequence_length(),
                items
                    .iter()
                    .map(crate::object::Dataset::item_length)
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            forms(tags::REFERENCED_IMAGE_SEQUENCE),
            (Some(Undefined), vec![Some(Defined), Some(Undefined)])
        );
        assert_eq!(
            forms(tags::SOURCE_IMAGE_SEQUENCE),
            (Some(Defined), vec![Some(Undefined)])
        );
        assert_eq!(
            forms(Tag::new(0x0009, 0x1010)),
            (Some(Undefined), vec![Some(Defined)])
        );
    }

    #[test]
    fn length_forms_are_encoding_not_content() {
        // Covers: REQ-PARSE-0009
        // The same data set read in either form compares equal, though each records its own.
        let read = |undefined| {
            let mut bytes = build_file(&explicit_vr_le_meta(), &[]);
            bytes.extend_from_slice(&nested_sequence(undefined));
            read_file(&bytes).expect("reads").into_owned()
        };
        let (defined, undefined) = (read(false), read(true));
        assert_eq!(defined.dataset, undefined.dataset);
        let form = |file: &crate::object::DicomFile<'_>| {
            file.dataset
                .get(tags::REFERENCED_IMAGE_SEQUENCE)
                .and_then(DataElement::sequence_length)
        };
        assert_ne!(form(&defined), form(&undefined));
    }

    #[test]
    fn a_file_written_back_as_read_reproduces_its_bytes() {
        // Covers: REQ-PARSE-0009
        let bytes = file_from_elsewhere();
        let file = read_file(&bytes).expect("reads");
        let written =
            crate::parser::write_file(&file, EXPLICIT, crate::parser::WriteOptions::pass_through())
                .expect("writes")
                .bytes;
        assert_eq!(written, bytes);

        // Without pass-through, each of the three things it keeps is lost.
        let default =
            crate::parser::write_file(&file, EXPLICIT, crate::parser::WriteOptions::new())
                .expect("writes")
                .bytes;
        assert_ne!(default, bytes);
        assert_eq!(&default[..128], &[0; 128][..], "preamble zeroed by default");
    }

    #[test]
    fn rejects_dataset_truncated_inside_a_value() {
        // Covers: REQ-PARSE-0005, REQ-PARSE-0006
        let dataset = [RawElement::new(
            tags::PATIENT_NAME,
            Vr::Pn,
            b"DOE^JOHN".to_vec(),
        )];
        let mut bytes = build_file(&explicit_vr_le_meta(), &dataset);
        bytes.truncate(bytes.len() - 3);
        let offset = u64::try_from(bytes.len() - (8 + 8 - 3)).expect("fits");
        assert_eq!(
            read_file(&bytes),
            Err(ParseError::Token(TokenError::Decode {
                offset,
                source: DecodeError::UnexpectedEof
            }))
        );
    }
}
