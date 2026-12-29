//! Converting a file between the uncompressed transfer syntaxes without touching its values
//! (PS3.5 §7.3, §6.2.2, Annex A.1–A.3, A.5).

use crate::core::{Tag, Vr};
use crate::encoding::{TransferSyntax, implicit_vr};
use crate::object::{Dataset, DicomFile, Value};

use crate::parser::error::WriteError;
use crate::parser::writer::{
    Transcoding, WriteOptions, Written, check_bare_directory_syntax, check_directory_syntax,
    check_parts, check_writable, file_meta, write_dataset_with, write_file_with,
};

/// Why [`transcode`] refused a file, or [`transcode_dataset`] a data set. All of these but
/// [`Write`](Self::Write) are found before anything is encoded, as are a value left unread, a
/// value under a sequence tag that Implicit VR cannot carry, and a missing SOP UID; a value too
/// long that is not written as UN (see [`transcode`]), or one of odd length, is found when encoding
/// reaches it. Either way the result is the error
/// alone.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TranscodeError {
    /// The file's File Meta Information names no transfer syntax this library knows: there is no
    /// telling what its data set was read from.
    #[error("the File Meta Information names no known transfer syntax to transcode from")]
    NoSourceTransferSyntax,

    /// The source or the target is an encapsulated transfer syntax (PS3.5 Annex A.4). Converting
    /// to or from one means compressing or decompressing Pixel Data, which is not done here:
    /// [`Transcoder`](crate::codecs::Transcoder) does it.
    #[error("transfer syntax {uid} is encapsulated; transcoding takes uncompressed ones only")]
    EncapsulatedTransferSyntax {
        /// The UID of the transfer syntax at fault.
        uid: &'static str,
    },

    /// An element at some depth holds fragments, though the file declares an uncompressed
    /// transfer syntax. They could only be converted by decompressing them.
    #[error("{tag} holds fragments under an uncompressed transfer syntax")]
    EncapsulatedPixelData {
        /// The element's tag.
        tag: Tag,
    },

    /// A sequence under `tag` would have to be written in an Implicit VR frame, where the
    /// dictionary gives `tag` a VR that holds no items, so a reader could not read it back
    /// (PS3.5 §7.1.3, §7.5).
    #[error("sequence {tag} cannot be encoded in Implicit VR: the dictionary gives it VR {vr}")]
    SequenceUnderValueTag {
        /// The element's tag.
        tag: Tag,
        /// The VR code the dictionary gives it.
        vr: &'static str,
    },

    /// What [`write_file`](crate::parser::write_file) refuses: a value left unread, a missing SOP
    /// UID, a Media Storage Directory in a transfer syntax other than Explicit VR Little Endian or
    /// with an offset that names no record, and a value too long for a 16-bit explicit length where
    /// [`transcode`] does not write it as UN.
    #[error(transparent)]
    Write(#[from] WriteError),
}

/// Converts `file`, read from the transfer syntax its File Meta Information names, to the
/// uncompressed transfer syntax `to`, as a Part-10 file (PS3.5 §7.3, §6.2.2, §10, Annex A.1–A.3,
/// A.5).
///
/// [`Transcoder`](crate::codecs::Transcoder) converts between compressed transfer syntaxes too, and
/// decodes and encodes the Pixel Data. For uncompressed ones it does what this does.
///
/// The values do not change. Byte order follows the target: binary VRs, OW Pixel Data included, are
/// swapped for Explicit VR Big Endian, and strings, OB and UN never (PS3.5 §7.3, §6.2.2). The
/// Transfer Syntax UID (0002,0010) and the rest of the File Meta Information are the writer's, as
/// in [`write_file`](crate::parser::write_file), and `options` means what it means there:
/// [`WriteOptions::pass_through`] keeps the preamble, the identity and each sequence's length form,
/// the default stamps this library's identity on what is, after all, a new encoding, and leaves
/// out the elements a stored data set shall not hold, reported in [`Written::warnings`]
/// ([`IllegalElements`](crate::parser::IllegalElements)).
///
/// What a transcode does that [`write_file`](crate::parser::write_file), which writes what the
/// model says, does not:
///
/// - **Group Length.** A data-set Group Length (gggg,0000) where present, at any depth, private
///   groups too, is recomputed in the target encoding, since it counts encoded bytes; none is ever
///   added (PS3.5 §7.2). That is a 4-byte value whose VR is UL or UN, or any 4-byte value in an
///   Implicit VR frame, where the VR is gone and a reader takes it as UL. Its VR stays, and so does
///   its byte order: the frame's, but a UN's is little endian in any target (PS3.5 §6.2.2). Under
///   another VR in an explicit frame, or of another length, it stays as it is.
/// - **VRs from Implicit VR.** A data set read from Implicit VR Little Endian has the VRs the
///   dictionary gives it (PS3.5 Annex A.1), and of `US or SS` the one PS3.3 selects, as
///   [`read_file`](crate::parser::read_file) gives it (REQ-PARSE-0019). For an explicit target, an
///   element of such an entry that is US all the same, in a data set built or changed by the
///   caller, takes SS by the same rule. For the descriptor of a VOI LUT that rule has limits:
///   Pixel Representation (0028,0103) decides where the rescaling before it cannot be evaluated,
///   as Rescale Slope and Intercept are not both there and valid, or as Bits Stored (0028,0101) is
///   missing and the intercept is not below 0; and beside a Variable Modality LUT Sequence
///   (0028,3001) it is SS if any item gives SS, whichever images the item references.
///
///   An element whose entry lists several VRs and whose value exceeds 65534 bytes takes one with a
///   long length form, as LUT Data does OW.
/// - **UN for a long value from Implicit VR.** Implicit VR has a 32-bit length for every value, and
///   Explicit VR a 16-bit one for many VRs. A value read from Implicit VR that is longer than 65534
///   bytes, and whose entry lists no VR with a long length form, is written with VR UN for an
///   explicit target, as PS3.5 §6.2.2 says: a long list of US, AT or DS, for example. Its bytes are
///   unchanged, padded as its own VR pads them, and little endian in Explicit VR Big Endian too.
///   Each is reported in [`Written::warnings`] as
///   [`WriteWarningKind::Relabelled`](crate::parser::WriteWarningKind::Relabelled), with the VR it
///   had. Back in Implicit VR it has that VR again. [`write_file`](crate::parser::write_file) and
///   the other writers refuse such a value, as does a transcode from an explicit source: §6.2.2
///   allows UN for a standard element that was encoded in Implicit VR before, and they write the
///   VR the data set says.
/// - **Sequences into Implicit VR.** A sequence whose tag the dictionary does not resolve to SQ,
///   such as a private one, takes an undefined length even under
///   [`ReadLengths::Keep`](crate::encoding::ReadLengths::Keep), so that it reads back as items of
///   a UN rather than as an opaque value (PS3.5 §6.2.2).
///
/// A UN stays UN, its bytes unswapped, its items Implicit VR Little Endian in any target. `to` the
/// source's own syntax goes the same way, so it recomputes Group Lengths too.
///
/// # A Media Storage Directory
/// A DICOMDIR is in Explicit VR Little Endian (PS3.10 §8.6), so that is the only target a file is
/// converted to whose data set holds a Directory Record Sequence (0004,1220), or whose File Meta
/// Information names the Media Storage Directory Storage SOP Class. Its record offsets are written
/// anew, as [`write_file`](crate::parser::write_file) writes them: each names the record it named
/// in the source, at the position the record now has.
///
/// # What a round trip keeps
/// With [`WriteOptions::pass_through`], for a conformant file that writes back byte for byte
/// ([`write_file`](crate::parser::write_file), REQ-PARSE-0009), converting from A to B and back to
/// A reproduces its bytes if A is Implicit VR Little Endian or neither A nor B is; Deflated
/// Explicit VR Little Endian is compared inflated, since the compressed stream is the compressor's
/// choice (PS3.5 Annex A.5). A Group Length that was wrong comes back corrected.
///
/// Implicit VR holds no VR, so an explicit-VR file taken through it and back keeps tags, order and
/// value bytes at every depth, and may change only the VRs Implicit VR cannot recover (a private
/// VR to UN, OB Pixel Data to OW, US or SS to the one PS3.3 selects), the header width and
/// sequence length form that follow from them; from the second trip on it is byte-identical.
///
/// # Errors
/// - [`TranscodeError::NoSourceTransferSyntax`] if `file.meta` names no known transfer syntax.
/// - [`TranscodeError::EncapsulatedTransferSyntax`] if the source or `to` is encapsulated, and
///   [`TranscodeError::EncapsulatedPixelData`] for fragments at any depth under an uncompressed
///   source: decompressing is not done here.
/// - [`WriteError::DirectoryTransferSyntax`], in [`TranscodeError::Write`], before anything is
///   encoded, for a Media Storage Directory and a `to` other than Explicit VR Little Endian; and
///   [`WriteError::DirectoryOffset`] for one of its offsets the writer cannot carry into the file,
///   as for [`write_file`](crate::parser::write_file). Before anything is encoded:
///   [`NotOneUl`](crate::parser::DirectoryOffsetProblem::NotOneUl), not one 4-byte UL value;
///   [`NamesNoRecord`](crate::parser::DirectoryOffsetProblem::NamesNoRecord), no record was read
///   where it points;
///   [`NamesSeveralRecords`](crate::parser::DirectoryOffsetProblem::NamesSeveralRecords), copies of
///   one record read all say they were read there. After encoding:
///   [`BeyondFourGib`](crate::parser::DirectoryOffsetProblem::BeyondFourGib), the record it names
///   is written past what a 4-byte offset can hold.
/// - [`TranscodeError::SequenceUnderValueTag`] for a sequence that Implicit VR could not carry,
///   and
///   [`EncodeError::ValueUnderSequenceTag`](crate::encoding::EncodeError::ValueUnderSequenceTag),
///   in [`WriteError::Encode`] in [`TranscodeError::Write`], before anything is encoded, for the
///   other way round: a value of bytes under a tag the dictionary gives SQ, landing in an Implicit
///   VR frame — the target's data set, or the items of a UN in any target — that is not a UN or SQ
///   whose bytes are items in Implicit VR Little Endian, as
///   [`encode_dataset`](crate::parser::encode_dataset) says. A UN of such items is written as it
///   is, and reads back from Implicit VR as the sequence.
/// - [`TranscodeError::Write`] for the rest. A value left unread is
///   [`WriteError::DeferredValue`]: call
///   [`Dataset::load_deferred`](crate::object::Dataset::load_deferred) first, as for
///   [`write_file`](crate::parser::write_file). A value too long for the 16-bit length of its VR is
///   [`WriteError::Encode`] where it is not written as UN: if the source is an explicit VR transfer
///   syntax, and, from Implicit VR, for a Private Creator Data Element and an element of group 0002
///   kept in the data set, which shall not be UN (PS3.5 §6.2.2), and for a VR set by the caller in
///   place of the long-form one the dictionary lists.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
/// use dcmkit::parser::{WriteOptions, read_file, transcode, write_file};
///
/// let mut set = Dataset::new();
/// set.insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, &b"1.2.3\0"[..]));
/// set.insert(DataElement::bytes(tags::SOP_INSTANCE_UID, Vr::Ui, &b"1.2.3.4\0"[..]));
/// set.insert(DataElement::bytes(tags::ROWS, Vr::Us, &[0x00, 0x02][..]));
/// let implicit = write_file(
///     &DicomFile::new(FileMeta::default(), set),
///     TransferSyntax::ImplicitVrLittleEndian,
///     WriteOptions::new(),
/// )?
/// .bytes;
///
/// // To big endian, where Rows is swapped, and back, byte for byte.
/// let options = WriteOptions::pass_through();
/// let file = read_file(&implicit)?;
/// let big = transcode(&file, TransferSyntax::ExplicitVrBigEndian, options)?.bytes;
/// assert!(big.ends_with(&[0x00, 0x28, 0x00, 0x10, b'U', b'S', 0, 2, 0x02, 0x00]));
///
/// let file = read_file(&big)?;
/// assert_eq!(file.meta.transfer_syntax(), Some(TransferSyntax::ExplicitVrBigEndian));
/// let back = transcode(&file, TransferSyntax::ImplicitVrLittleEndian, options)?;
/// assert_eq!(back.bytes, implicit);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn transcode(
    file: &DicomFile<'_>,
    to: TransferSyntax,
    options: WriteOptions,
) -> Result<Written, TranscodeError> {
    let from = file
        .meta
        .transfer_syntax()
        .ok_or(TranscodeError::NoSourceTransferSyntax)?;
    check_uncompressed(&file.dataset, from, to)?;
    check_directory_syntax(file, to)?;
    check_sequences(&file.dataset, to)?;
    Ok(write_file_with(
        file,
        to,
        options,
        Some(Transcoding::new(from)),
        None,
    )?)
}

/// Converts `dataset`, read from the uncompressed transfer syntax `from`, to the uncompressed
/// transfer syntax `to`, as a bare data set: what [`transcode`] writes after the File Meta
/// Information of a file, for a data set that travels without one, such as the data set of a
/// DIMSE message (PS3.7 §6.3.1), whose presentation context names its transfer syntax (PS3.5
/// §7.3, §6.2.2, Annex A.1–A.3, A.5).
///
/// For a compressed `from` or `to`, there is
/// [`Transcoder::transcode_dataset`](crate::codecs::Transcoder::transcode_dataset).
///
/// The values do not change, and the data set is encoded as [`transcode`] encodes it: byte order
/// follows `to`, a data-set Group Length is recomputed, a data set read from Implicit VR Little
/// Endian has the VRs the dictionary gives it (UN for a private or unknown tag, as the read gave
/// it), US or SS as PS3.3 selects it (REQ-PARSE-0019), and a value too long for the short form of
/// the VR it was read as another its entry lists with a long length form, or else UN, reported in
/// [`Written::warnings`] (PS3.5 §6.2.2); a sequence written into Implicit VR whose tag does not
/// resolve to SQ takes an undefined length. What a trip there and back keeps is what it keeps for
/// [`transcode`].
///
/// Of `options`, the encoding ([`WriteOptions::encoding`]), the elements a stored data set shall
/// not hold ([`WriteOptions::illegal_elements`]: left out by default, and reported in
/// [`Written::warnings`], as [`transcode`] has them) and the deflate level
/// ([`WriteOptions::deflate_level`]) count; the File Preamble and the implementation identity
/// have no place in a bare data set, and are ignored. [`WriteOptions::pass_through`] keeps every
/// element and each sequence's length form: right for sending a stored data set on.
///
/// Unlike [`encode_dataset`](crate::parser::encode_dataset), which writes a data set's encoding,
/// this gives the data set as `to` has it: deflated for Deflated Explicit VR Little Endian, one raw
/// `deflate` stream padded with a NULL byte to an even length, as [`transcode`] deflates the data
/// set of a file (PS3.5 Annex A.5). `from` deflated is a data set read from one, already inflated.
///
/// # What a bare data set leaves out
/// There is no File Preamble and no File Meta Information, so neither is checked or written.
///
/// # A Media Storage Directory
/// A data set holding a Directory Record Sequence (0004,1220) is a DICOMDIR's, which is in
/// Explicit VR Little Endian (PS3.10 §8.6): that is the only target it is converted to, as for
/// [`transcode`]. Its record offsets are positions in a file (PS3.3 Table F.3-3), which a bare
/// data set cannot know, so they are written as they are, as
/// [`encode_dataset`](crate::parser::encode_dataset) writes them; [`transcode`] writes those of a
/// DICOMDIR file anew.
///
/// # Errors
/// What [`transcode`] refuses but for what concerns a file alone, found before anything is
/// encoded unless said otherwise:
/// - [`TranscodeError::EncapsulatedTransferSyntax`] if `from` or `to` is encapsulated, and
///   [`TranscodeError::EncapsulatedPixelData`] for fragments at any depth, read or left unread.
/// - [`WriteError::DirectoryTransferSyntax`], in [`TranscodeError::Write`], for a data set holding
///   a Directory Record Sequence and a `to` other than Explicit VR Little Endian.
/// - [`TranscodeError::SequenceUnderValueTag`] for a sequence that Implicit VR could not carry.
/// - In [`TranscodeError::Write`]: [`WriteError::PartlyRead`] for a data set, or an item at any
///   depth, read in part; [`WriteError::DeferredValue`] for a value left unread;
///   [`WriteError::Encode`] with
///   [`EncodeError::ValueUnderSequenceTag`](crate::encoding::EncodeError::ValueUnderSequenceTag)
///   for a value of bytes under a sequence tag that an Implicit VR frame cannot carry; and, once
///   encoding reaches it, [`WriteError::Encode`] for a value too long for the 16-bit length of its
///   VR where [`transcode`] does not write it as UN, or of odd length with no padding byte.
///
/// [`TranscodeError::NoSourceTransferSyntax`] never comes from here: `from` names the source.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::{EncodeOptions, TransferSyntax};
/// use dcmkit::object::{DataElement, Dataset};
/// use dcmkit::parser::{WriteOptions, encode_dataset, transcode_dataset};
///
/// // Signed pixels, and a US or SS element built as US: from Implicit VR, it is SS.
/// let mut set = Dataset::new();
/// set.insert(DataElement::bytes(tags::PIXEL_REPRESENTATION, Vr::Us, &[1, 0][..]));
/// set.insert(DataElement::bytes(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Us, &[0xFF, 0xFF][..]));
/// let implicit = TransferSyntax::ImplicitVrLittleEndian;
/// let explicit = TransferSyntax::ExplicitVrLittleEndian;
///
/// let options = WriteOptions::pass_through();
/// let converted = transcode_dataset(&set, implicit, explicit, options)?;
/// assert!(converted.bytes.ends_with(&[0x28, 0x00, 0x06, 0x01, b'S', b'S', 2, 0, 0xFF, 0xFF]));
///
/// // And back: Implicit VR holds no VR, so the stored bytes come back.
/// let mut read = set.clone();
/// read.insert(DataElement::bytes(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Ss, &[0xFF, 0xFF][..]));
/// let back = transcode_dataset(&read, explicit, implicit, options)?;
/// let mut stored = Vec::new();
/// encode_dataset(&set, implicit, EncodeOptions::new(), &mut stored)?;
/// assert_eq!(back.bytes, stored);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn transcode_dataset(
    dataset: &Dataset<'_>,
    from: TransferSyntax,
    to: TransferSyntax,
    options: WriteOptions,
) -> Result<Written, TranscodeError> {
    check_uncompressed(dataset, from, to)?;
    check_bare_directory_syntax(dataset, to)?;
    check_sequences(dataset, to)?;
    Ok(write_dataset_with(
        dataset,
        to,
        options,
        Transcoding::new(from),
    )?)
}

/// What refuses `file`, read from another transfer syntax, to be written in `to` with `options`,
/// before its Pixel Data is converted, which it is given without: a file read in part, a value left
/// unread, a missing SOP UID, a Media Storage Directory, and a sequence or a value that `to` cannot
/// carry. For [`Transcoder`](crate::codecs::Transcoder), which converts compressed Pixel Data.
pub(crate) fn check_file(
    file: &DicomFile<'_>,
    to: TransferSyntax,
    options: WriteOptions,
) -> Result<(), TranscodeError> {
    check_directory_syntax(file, to)?;
    check_sequences(&file.dataset, to)?;
    check_writable(file, to)?;
    file_meta(file, to, options)?;
    Ok(())
}

/// [`check_file`] for a bare data set.
pub(crate) fn check_dataset(
    dataset: &Dataset<'_>,
    to: TransferSyntax,
) -> Result<(), TranscodeError> {
    check_bare_directory_syntax(dataset, to)?;
    check_sequences(dataset, to)?;
    Ok(check_parts(&[dataset], to)?)
}

/// [`transcode`] of `file`, read from `from`, for any `from` and `to`: its Pixel Data is already as
/// `to` has it.
///
/// # Errors
/// Those of [`transcode`], but [`TranscodeError::EncapsulatedPixelData`] only for fragments in an
/// uncompressed `to`.
pub(crate) fn write_converted_file(
    file: &DicomFile<'_>,
    from: TransferSyntax,
    to: TransferSyntax,
    options: WriteOptions,
) -> Result<Written, TranscodeError> {
    check_fragments(&file.dataset, to)?;
    check_directory_syntax(file, to)?;
    check_sequences(&file.dataset, to)?;
    let transcoding = Some(Transcoding::new(from));
    Ok(write_file_with(file, to, options, transcoding, None)?)
}

/// [`write_converted_file`] for a bare data set, as [`transcode_dataset`] writes one.
pub(crate) fn write_converted_dataset(
    dataset: &Dataset<'_>,
    from: TransferSyntax,
    to: TransferSyntax,
    options: WriteOptions,
) -> Result<Written, TranscodeError> {
    check_fragments(dataset, to)?;
    check_bare_directory_syntax(dataset, to)?;
    check_sequences(dataset, to)?;
    let transcoding = Transcoding::new(from);
    Ok(write_dataset_with(dataset, to, options, transcoding)?)
}

/// Refuses fragments at any depth of `dataset` in a `syntax` that is not encapsulated.
pub(crate) fn check_fragments(
    dataset: &Dataset<'_>,
    syntax: TransferSyntax,
) -> Result<(), TranscodeError> {
    match first_with_fragments(dataset) {
        Some(tag) if !syntax.is_encapsulated() => {
            Err(TranscodeError::EncapsulatedPixelData { tag })
        }
        _ => Ok(()),
    }
}

/// Refuses an encapsulated `from` or `to`, and fragments at any depth of `dataset`: decompressing
/// is not done here.
fn check_uncompressed(
    dataset: &Dataset<'_>,
    from: TransferSyntax,
    to: TransferSyntax,
) -> Result<(), TranscodeError> {
    for syntax in [from, to] {
        if syntax.is_encapsulated() {
            return Err(TranscodeError::EncapsulatedTransferSyntax { uid: syntax.uid() });
        }
    }
    match first_with_fragments(dataset) {
        Some(tag) => Err(TranscodeError::EncapsulatedPixelData { tag }),
        None => Ok(()),
    }
}

/// Refuses a sequence of `dataset` that an Implicit VR frame in `to` could not carry.
fn check_sequences(dataset: &Dataset<'_>, to: TransferSyntax) -> Result<(), TranscodeError> {
    match first_unreadable_sequence(dataset, !to.is_explicit_vr()) {
        Some((tag, vr)) => Err(TranscodeError::SequenceUnderValueTag { tag, vr: vr.code() }),
        None => Ok(()),
    }
}

/// The tag of the first element of `dataset`, in depth-first order, that holds fragments, read or
/// left unread.
fn first_with_fragments(dataset: &Dataset<'_>) -> Option<Tag> {
    dataset.iter().find_map(|element| match &element.value {
        Value::Encapsulated(_) | Value::DeferredEncapsulated(_) => Some(element.tag),
        Value::Sequence(items) => items.iter().find_map(first_with_fragments),
        Value::Bytes(_) | Value::Deferred(_) => None,
    })
}

/// The first sequence of `dataset`, in depth-first order, that lands in an Implicit VR frame under
/// a tag the dictionary gives a VR holding no items, with that VR. `implicit` says whether
/// `dataset` itself is written in such a frame; the items of a UN always are (PS3.5 §6.2.2).
///
/// A reader would take a defined-length one for an opaque value, and fail on an undefined-length
/// one: only SQ and UN may have items there (PS3.5 §7.1.3).
fn first_unreadable_sequence(dataset: &Dataset<'_>, implicit: bool) -> Option<(Tag, Vr)> {
    dataset.iter().find_map(|element| {
        let Value::Sequence(items) = &element.value else {
            return None;
        };
        let resolved = implicit_vr(element.tag);
        if implicit && !matches!(resolved, Vr::Sq | Vr::Un) {
            return Some((element.tag, resolved));
        }
        let implicit = implicit || element.vr == Vr::Un;
        items
            .iter()
            .find_map(|item| first_unreadable_sequence(item, implicit))
    })
}
