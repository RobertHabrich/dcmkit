//! Encoding an in-memory data set back to a byte stream (PS3.5 §7.1, §7.5, Annex A.4), and a
//! whole Part-10 file around one (PS3.10 §7.1).

use std::borrow::Cow;
use std::fmt;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::encoding::{
    ByteOrder, DeflateLevel, ElementHeader, EncodeError, EncodeOptions, Header, Length, RawElement,
    ReadLengths, SequenceLength, SequenceTagProblem, TransferSyntax, deflate_with, encode_element,
    encode_element_header, encode_header, implicit_vr, padding_for, uses_long_length_form,
};
use crate::object::us_or_ss::Selectors;
use crate::object::{
    DataElement, Dataset, DicomFile, EncapsulatedPixelData, PathStep, TagPath, Value,
};

use crate::parser::dicomdir::{Holder, Links, Placement, is_media_storage_directory, offset_value};
use crate::parser::error::WriteError;
use crate::parser::implementation::Implementation;
use crate::parser::token::check_implicit_items;
use crate::parser::{META_TRANSFER_SYNTAX, PREAMBLE_LEN};

/// The width of the 4-byte length field an item or a long-form element header ends with.
const LENGTH_FIELD: usize = 4;

/// File Meta Information Version (0002,0001): OB 00H 01H, version 1 (PS3.10 Table 7.1-1).
const FILE_META_VERSION: [u8; 2] = [0x00, 0x01];

/// The command group, reserved for DIMSE commands (PS3.5 §7.1).
const COMMAND_GROUP: u16 = 0x0000;
/// The group of the File Meta Information (PS3.10 §7.1).
const META_GROUP: u16 = 0x0002;

/// The longest value a short-form VR can hold: its 16-bit length field is even (PS3.5 §7.1.1).
const MAX_SHORT_FORM_VALUE: usize = 65534;

/// The group-0002 elements [`write_file`] always computes rather than carries over.
const COMPUTED_META: [Tag; 5] = [
    tags::FILE_META_INFORMATION_GROUP_LENGTH,
    tags::FILE_META_INFORMATION_VERSION,
    tags::MEDIA_STORAGE_SOP_CLASS_UID,
    tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
    tags::TRANSFER_SYNTAX_UID,
];

/// How [`write_file`] writes a file: the data set's encoding choices, and the implementation
/// identity it declares.
///
/// The default identity is this library's. An application with its own conformance statement
/// declares its own, once, as a `const` — see [Declaring your application's identity][declaring].
///
/// [declaring]: Implementation#declaring-your-applications-identity
///
/// # Examples
/// ```
/// use dcmkit::encoding::{EncodeOptions, SequenceLength};
/// use dcmkit::parser::{IdentityPolicy, Implementation, WriteOptions};
///
/// let options = WriteOptions::new()
///     .with_encoding(EncodeOptions::new().with_sequence_length(SequenceLength::Undefined))
///     .with_implementation(Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?)
///     .with_identity(IdentityPolicy::Stamp);
/// assert_eq!(options.implementation.version_name(), "ACME_2.1");
/// assert_eq!(WriteOptions::default().implementation, Implementation::LIBRARY);
/// # Ok::<(), dcmkit::parser::ImplementationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteOptions {
    /// How the data set is encoded: see [`EncodeOptions`].
    pub encoding: EncodeOptions,
    /// The identity written into (0002,0012)/(0002,0013), unless `identity` preserves the
    /// input's.
    pub implementation: Implementation,
    /// Whose identity the file declares.
    pub identity: IdentityPolicy,
    /// What the 128-byte File Preamble holds.
    pub preamble: PreamblePolicy,
    /// How hard the data set of a [`TransferSyntax::DeflatedExplicitVrLittleEndian`] file is
    /// compressed (PS3.5 Annex A.5); ignored for every other transfer syntax. Any level reads back
    /// to the same data set. Default: [`DeflateLevel::DEFAULT`], 6.
    pub deflate_level: DeflateLevel,
    /// What becomes of the elements a stored data set shall not hold ([`IllegalReason`]), at any
    /// depth. Default: [`IllegalElements::Drop`].
    pub illegal_elements: IllegalElements,
}

impl WriteOptions {
    /// The defaults, usable in a `const` context: default encoding, this library's identity,
    /// stamped, a zero File Preamble, and the elements a stored data set shall not hold left
    /// out ([`IllegalElements::Drop`]).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            encoding: EncodeOptions::new(),
            implementation: Implementation::LIBRARY,
            identity: IdentityPolicy::Stamp,
            preamble: PreamblePolicy::Zero,
            deflate_level: DeflateLevel::DEFAULT,
            illegal_elements: IllegalElements::Drop,
        }
    }

    /// Options that write a file back as it was read: its File Preamble, its implementation
    /// identity, each sequence and item in the length form it was read with, and the elements a
    /// stored data set shall not hold ([`IllegalElements::Keep`]). Read in a transfer syntax this
    /// library writes, and written back in the same one, a conformant file comes out byte for byte
    /// (REQ-PARSE-0009).
    #[must_use]
    pub const fn pass_through() -> Self {
        Self::new()
            .with_encoding(EncodeOptions::new().with_read_lengths(ReadLengths::Keep))
            .with_identity(IdentityPolicy::Preserve)
            .with_preamble(PreamblePolicy::Preserve)
            .with_illegal_elements(IllegalElements::Keep)
    }

    /// These options with `illegal_elements` deciding what becomes of the elements a stored data
    /// set shall not hold.
    #[must_use]
    pub const fn with_illegal_elements(mut self, illegal_elements: IllegalElements) -> Self {
        self.illegal_elements = illegal_elements;
        self
    }

    /// These options with `preamble` deciding what the File Preamble holds.
    #[must_use]
    pub const fn with_preamble(mut self, preamble: PreamblePolicy) -> Self {
        self.preamble = preamble;
        self
    }

    /// These options with the data set encoded as `encoding` says.
    #[must_use]
    pub const fn with_encoding(mut self, encoding: EncodeOptions) -> Self {
        self.encoding = encoding;
        self
    }

    /// These options declaring `implementation`.
    #[must_use]
    pub const fn with_implementation(mut self, implementation: Implementation) -> Self {
        self.implementation = implementation;
        self
    }

    /// These options with `identity` deciding whose identity the file declares.
    #[must_use]
    pub const fn with_identity(mut self, identity: IdentityPolicy) -> Self {
        self.identity = identity;
        self
    }

    /// These options compressing a deflated data set at `deflate_level`.
    #[must_use]
    pub const fn with_deflate_level(mut self, deflate_level: DeflateLevel) -> Self {
        self.deflate_level = deflate_level;
        self
    }
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// What a written file's 128-byte File Preamble holds (PS3.10 §7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PreamblePolicy {
    /// Zeros, as PS3.10 asks when the preamble is not used — whatever the input held. The safe
    /// default: a preamble can make a copy of the file readable as something else, such as a TIFF
    /// image or a Windows executable.
    #[default]
    Zero,
    /// The input's [`DicomFile::preamble`], as it was read. Right for a tool that passes files
    /// through unchanged.
    Preserve,
}

/// Whose implementation identity a written file declares in (0002,0012)/(0002,0013)
/// (PS3.10 §7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum IdentityPolicy {
    /// The writer's: [`WriteOptions::implementation`] replaces whatever the input declares.
    /// Right for an application that creates or changes the file.
    #[default]
    Stamp,
    /// The input's: when `file.meta` has an Implementation Class UID, it and the Implementation
    /// Version Name — or its absence — are kept byte for byte; only a file without one is
    /// stamped with [`WriteOptions::implementation`]. Right for a tool that passes files through
    /// unchanged, such as a byte-exact round trip.
    Preserve,
}

/// What [`write_file`] does with an element that a stored data set shall not hold
/// ([`IllegalReason`]): one of group 0002, which belongs in the File Meta Information alone
/// (PS3.10 §7.1); of the command group 0000, which belongs in a DIMSE command (PS3.5 §7.1); or of
/// the groups 0001, 0003, 0005, 0007 and FFFF, which shall not be used (PS3.5 §7.1, §7.5.1).
/// Either way the writer reports each one in [`Written::warnings`].
///
/// The File Meta Information is not concerned: the writer writes only its group-0002 elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum IllegalElements {
    /// Leave each out of the written data set, at the top level and in every item at any depth,
    /// with what it holds; reported as [`WriteWarningKind::Dropped`]. The default: the output
    /// conforms where the input did not.
    #[default]
    Drop,
    /// Write each as it is; reported as [`WriteWarningKind::Kept`]. Right for a tool that passes
    /// files through unchanged ([`WriteOptions::pass_through`]).
    Keep,
}

/// Why an element is one a stored data set shall not hold, at the top level or in an item.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::parser::IllegalReason;
///
/// let reason = IllegalReason::of(tags::TRANSFER_SYNTAX_UID);
/// assert_eq!(reason, Some(IllegalReason::FileMetaGroup));
/// assert_eq!(IllegalReason::of(tags::COMMAND_FIELD), Some(IllegalReason::CommandGroup));
/// assert_eq!(IllegalReason::of(tags::PATIENT_NAME), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum IllegalReason {
    /// An element of group 0002: the File Meta Information's alone, never in a data set
    /// (PS3.10 §7.1), nor in an item (PS3.5 §7.5.1).
    FileMetaGroup,
    /// An element of the command group 0000, reserved for DIMSE commands (PS3.5 §7.1), never in an
    /// item (PS3.5 §7.5.1); a stored data set is not a command.
    CommandGroup,
    /// An element of the groups 0001, 0003, 0005, 0007 and FFFF, neither standard nor private,
    /// which shall not be used (PS3.5 §7.1, §7.5.1; [`Tag::is_illegal_group`]).
    IllegalGroup,
}

impl IllegalReason {
    /// Why an element tagged `tag` is one a stored data set shall not hold, or `None` if it may
    /// hold it. Group Length elements (gggg,0000) of other groups may be held.
    #[must_use]
    pub const fn of(tag: Tag) -> Option<Self> {
        match tag.group {
            COMMAND_GROUP => Some(Self::CommandGroup),
            META_GROUP => Some(Self::FileMetaGroup),
            _ if tag.is_illegal_group() => Some(Self::IllegalGroup),
            _ => None,
        }
    }
}

impl fmt::Display for IllegalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::FileMetaGroup => {
                "group 0002 belongs in the File Meta Information alone (PS3.10 §7.1)"
            }
            Self::CommandGroup => "the command group 0000 belongs in a DIMSE command (PS3.5 §7.1)",
            Self::IllegalGroup => {
                "groups 0001, 0003, 0005, 0007 and FFFF shall not be used (PS3.5 §7.1)"
            }
        })
    }
}

/// What the writer did that the caller may want to know, at a place in the data set.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteWarning {
    /// The element it concerns, in the data set as given (not the File Meta Information).
    pub path: TagPath,
    /// What was done.
    pub kind: WriteWarningKind,
}

impl WriteWarning {
    /// A warning of `kind` about the element at `path`.
    pub(in crate::parser) const fn new(path: TagPath, kind: WriteWarningKind) -> Self {
        Self { path, kind }
    }
}

impl fmt::Display for WriteWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.kind)
    }
}

/// The kinds of [`WriteWarning`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteWarningKind {
    /// An element a stored data set shall not hold was left out, with what it holds
    /// ([`IllegalElements::Drop`]).
    Dropped(IllegalReason),
    /// An element a stored data set shall not hold was written as it is
    /// ([`IllegalElements::Keep`], or a minimal-change edit, which changes nothing it is not
    /// asked to).
    Kept(IllegalReason),
    /// An element of a data set read from Implicit VR was written with VR UN in an explicit VR
    /// transfer syntax, since its value is longer than the 65534 bytes the 16-bit length field of
    /// its VR can hold there, and the dictionary lists no VR for it with a 32-bit one (PS3.5
    /// §6.2.2). The value is unchanged, and little endian in any transfer syntax. Only
    /// [`transcode`](crate::parser::transcode) and
    /// [`transcode_dataset`](crate::parser::transcode_dataset) do this.
    Relabelled {
        /// The VR it would have been written with.
        vr: Vr,
    },
}

impl fmt::Display for WriteWarningKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dropped(reason) => write!(f, "dropped: {reason}"),
            Self::Kept(reason) => write!(f, "kept: {reason}"),
            Self::Relabelled { vr } => write!(
                f,
                "relabelled: VR {vr} written as UN, its value being longer than \
                 {MAX_SHORT_FORM_VALUE} bytes (PS3.5 §6.2.2)"
            ),
        }
    }
}

/// A file written: its bytes, and what the writer has to say about them.
///
/// # Examples
/// ```
/// use dcmkit::core::{Tag, Vr};
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
/// use dcmkit::parser::{IllegalReason, WriteOptions, WriteWarningKind, read_file, write_file};
///
/// let mut set = Dataset::new();
/// set.insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, &b"1.2.3\0"[..]));
/// set.insert(DataElement::bytes(tags::SOP_INSTANCE_UID, Vr::Ui, &b"1.2.3.4\0"[..]));
/// set.insert(DataElement::bytes(Tag::new(0x0003, 0x0010), Vr::Lo, &b"ODD "[..]));
/// let file = DicomFile::new(FileMeta::default(), set);
///
/// let written = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?;
/// let [warning] = &written.warnings[..] else { panic!("one warning") };
/// assert_eq!(warning.kind, WriteWarningKind::Dropped(IllegalReason::IllegalGroup));
/// assert_eq!(warning.path.to_string(), "(0003,0010)");
/// assert!(read_file(&written.bytes)?.dataset.get(Tag::new(0x0003, 0x0010)).is_none());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Written {
    /// The bytes written.
    pub bytes: Vec<u8>,
    /// What the writer did that the caller may want to know, in the order of the data set,
    /// depth first.
    pub warnings: Vec<WriteWarning>,
}

impl Written {
    /// `bytes`, written with `warnings`.
    pub(in crate::parser) const fn new(bytes: Vec<u8>, warnings: Vec<WriteWarning>) -> Self {
        Self { bytes, warnings }
    }
}

/// Writes `file` as a Part-10 file with its data set in `transfer_syntax` (PS3.10 §7.1).
///
/// The output is a 128-byte zero preamble, the `DICM` magic, the File Meta Information in
/// Explicit VR Little Endian, and the data set encoded by [`encode_dataset`] with
/// `options.encoding` — deflated for [`TransferSyntax::DeflatedExplicitVrLittleEndian`]
/// (PS3.5 Annex A.5): one raw `deflate` stream, followed by a single NULL byte if the stream has
/// an odd number of bytes, so that the file is of even length.
///
/// The writer owns the File Meta Information elements whose values follow from what it writes
/// (PS3.10 Table 7.1-1): the group length (0002,0000), computed from the encoded group; the
/// version (0002,0001); the Media Storage SOP Class and Instance UIDs (0002,0002)/(0002,0003),
/// copied from the data set's SOP Class and Instance UIDs — or, for a data set that has none,
/// such as a DICOMDIR's, kept from `file.meta`; and the Transfer Syntax UID
/// (0002,0010), `transfer_syntax`. Whatever `file.meta` holds for these is replaced. The
/// implementation identity (0002,0012)/(0002,0013) is decided by `options.identity`. The other
/// group-0002 elements of `file.meta` — the optional Source Application Entity Title and the
/// like — are carried over as they are. The File Preamble is zeros unless `options.preamble`
/// preserves the input's.
///
/// # What a stored data set shall not hold
/// Elements of group 0002, of the command group 0000, and of the groups 0001, 0003, 0005, 0007
/// and FFFF ([`IllegalReason`]) have no place in the data set of a file (PS3.10 §7.1; PS3.5 §7.1,
/// §7.5.1), though some files hold them. With [`IllegalElements::Drop`], the default, each is left
/// out, at the top level and in every item at any depth, with whatever it holds; with
/// [`IllegalElements::Keep`] ([`WriteOptions::pass_through`]) it is written as it is. Either way
/// each one is reported in [`Written::warnings`], with its path in `file.dataset`. The Group Length
/// (gggg,0000) of any other group is not one of them. A Group Length of the data set is written
/// as it is ([`transcode`](crate::parser::transcode) recomputes it): what is dropped is in groups
/// of its own, which no other group's Group Length counts.
///
/// # A Media Storage Directory
/// A DICOMDIR — a data set holding a Directory Record Sequence (0004,1220), or a `file.meta`
/// naming the Media Storage Directory Storage SOP Class — is written in Explicit VR Little Endian
/// only (PS3.10 §8.6). Its records are linked by byte offsets, positions in the file counted from
/// the first byte of the File Preamble (PS3.3 §F.3.2.2, Table F.3-3), which any change of length
/// before a record moves, the File Meta Information's included. So the writer writes each offset
/// anew: (0004,1200) and (0004,1202) of the data set, (0004,1400) and (0004,1420) of each record.
/// A non-zero offset names the record that was read at that position
/// ([`Dataset::item_offset`]), and is written as the position of that record's Item tag in the
/// output; zero stays zero. Each is a 4-byte UL value, so writing it moves nothing else: a file
/// read and written back unchanged with [`WriteOptions::pass_through`] keeps its bytes, and a
/// link that pointed at the wrong record still points at that record.
///
/// The positions an offset is matched against are those the records were read at, so the records
/// must all come from one read: a record taken from another file keeps that file's position,
/// which an offset of this one names only by accident.
///
/// # Errors
/// - [`WriteError::MissingSopClassUid`] / [`WriteError::MissingSopInstanceUid`] if neither the
///   data set nor `file.meta` has the UID.
/// - [`WriteError::DirectoryTransferSyntax`] for a Media Storage Directory and a
///   `transfer_syntax` other than Explicit VR Little Endian, before anything is encoded.
/// - [`WriteError::DirectoryOffset`] for an offset of a Media Storage Directory the writer cannot
///   carry into the file, with its
///   [`DirectoryOffsetProblem`](crate::parser::DirectoryOffsetProblem). Before anything is encoded:
///   [`NotOneUl`](crate::parser::DirectoryOffsetProblem::NotOneUl), not one 4-byte UL value;
///   [`NamesNoRecord`](crate::parser::DirectoryOffsetProblem::NamesNoRecord), no record was read
///   where it points — broken in the input, or the record replaced by one built in memory, which
///   has no position; and
///   [`NamesSeveralRecords`](crate::parser::DirectoryOffsetProblem::NamesSeveralRecords), copies of
///   one record read, made in memory, all say they were read there. After encoding:
///   [`BeyondFourGib`](crate::parser::DirectoryOffsetProblem::BeyondFourGib), the record it names
///   is written past what a 4-byte offset can hold.
/// - [`WriteError::Encode`] for anything [`encode_dataset`] rejects. Of these,
///   [`EncodeError::ValueUnderSequenceTag`] is found before anything is encoded: a value of bytes
///   under a tag the dictionary gives SQ, in an Implicit VR frame, that is not a UN or SQ whose
///   bytes are items in Implicit VR Little Endian (see [`encode_dataset`]).
/// - [`WriteError::DeferredValue`] if a value of the data set or `file.meta`, at any depth, was
///   left unread, before anything is encoded: nothing is silently dropped.
/// - [`WriteError::PartlyRead`] if the data set or `file.meta`, or an item in either at any depth,
///   was read in part ([`Dataset::unread_from`]): by a recovering read that stopped at a defect,
///   or a read that stopped before a tag. `file.clear_unread()`
///   ([`DicomFile::clear_unread`]) first has what was read written, shortened as it is.
pub fn write_file(
    file: &DicomFile<'_>,
    transfer_syntax: TransferSyntax,
    options: WriteOptions,
) -> Result<Written, WriteError> {
    write_file_with(file, transfer_syntax, options, None, None)
}

/// [`write_file`], with the data set encoded as a transcode asks if `transcoding` says so, and,
/// with `links`, the offsets of a Media Storage Directory written as those say rather than as
/// [`Links::resolve`] finds them: for a directory built in memory, whose records were not read.
pub(in crate::parser) fn write_file_with(
    file: &DicomFile<'_>,
    transfer_syntax: TransferSyntax,
    options: WriteOptions,
    transcoding: Option<Transcoding>,
    links: Option<Links>,
) -> Result<Written, WriteError> {
    check_writable(file, transfer_syntax)?;
    let directory = check_directory_syntax(file, transfer_syntax)?;
    let links = match links {
        Some(links) => Some(links),
        None if directory => Some(Links::resolve(&file.dataset)?),
        None => None,
    };
    let meta = file_meta(file, transfer_syntax, options)?;

    let mut group = Vec::new();
    encode_dataset(
        &meta,
        META_TRANSFER_SYNTAX,
        EncodeOptions::new(),
        &mut group,
    )?;
    let group_length = u32::try_from(group.len()).map_err(|_| EncodeError::ValueTooLong {
        vr: Vr::Ul.code(),
        length: group.len(),
    })?;

    let mut out = match options.preamble {
        PreamblePolicy::Zero => vec![0; PREAMBLE_LEN],
        PreamblePolicy::Preserve => file.preamble.to_vec(),
    };
    out.extend_from_slice(b"DICM");
    let group_length = group_length.to_le_bytes();
    let group_length = RawElement::new(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        &group_length[..],
    );
    encode_element(&group_length, META_TRANSFER_SYNTAX, &mut out)?;
    out.extend_from_slice(&group);

    let encoder = Encoder {
        options: options.encoding,
        transcoding,
        drop_illegal: options.illegal_elements == IllegalElements::Drop,
    };
    if transfer_syntax.is_deflated() {
        let mut dataset = Vec::new();
        reserve(&mut dataset, &file.dataset)?;
        encode_elements(&file.dataset, transfer_syntax, encoder, &mut dataset, None)?;
        append_deflated(&dataset, options.deflate_level, &mut out);
    } else {
        reserve(&mut out, &file.dataset)?;
        append_dataset(&file.dataset, transfer_syntax, encoder, links, &mut out)?;
    }
    let warnings = write_warnings(&file.dataset, transfer_syntax, encoder);
    Ok(Written::new(out, warnings))
}

/// The File Meta Information [`write_file`] writes for `file` in `transfer_syntax` with `options`,
/// but for its Group Length (PS3.10 §7.1, Table 7.1-1).
pub(in crate::parser) fn file_meta<'f>(
    file: &'f DicomFile<'_>,
    transfer_syntax: TransferSyntax,
    options: WriteOptions,
) -> Result<Dataset<'f>, WriteError> {
    // A Media Storage Directory (DICOMDIR) has no SOP Common Module, so its data set names no
    // SOP Instance (PS3.3 Annex F): the File Meta Information is where its UIDs live.
    let meta = file.meta.elements();
    let sop_class = sop_uid(&file.dataset, tags::SOP_CLASS_UID)
        .or_else(|| sop_uid(meta, tags::MEDIA_STORAGE_SOP_CLASS_UID))
        .ok_or(WriteError::MissingSopClassUid)?;
    let sop_instance = sop_uid(&file.dataset, tags::SOP_INSTANCE_UID)
        .or_else(|| sop_uid(meta, tags::MEDIA_STORAGE_SOP_INSTANCE_UID))
        .ok_or(WriteError::MissingSopInstanceUid)?;

    // Keep the input's identity only as a pair: a class UID with another implementation's
    // version name would misidentify both.
    let preserve = options.identity == IdentityPolicy::Preserve
        && file
            .meta
            .elements()
            .get(tags::IMPLEMENTATION_CLASS_UID)
            .is_some();
    let mut meta = Dataset::new();
    for element in file.meta.elements() {
        let identity = matches!(
            element.tag,
            tags::IMPLEMENTATION_CLASS_UID | tags::IMPLEMENTATION_VERSION_NAME
        );
        if element.tag.group == META_GROUP
            && !COMPUTED_META.contains(&element.tag)
            && (preserve || !identity)
        {
            meta.insert(element.clone());
        }
    }
    let computed = [
        (
            tags::FILE_META_INFORMATION_VERSION,
            Vr::Ob,
            &FILE_META_VERSION[..],
        ),
        (tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, sop_class),
        (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::Ui, sop_instance),
        (
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            transfer_syntax.uid().as_bytes(),
        ),
    ];
    for (tag, vr, value) in computed {
        meta.insert(DataElement::bytes(tag, vr, value));
    }
    if !preserve {
        let identity = options.implementation;
        meta.insert(DataElement::bytes(
            tags::IMPLEMENTATION_CLASS_UID,
            Vr::Ui,
            identity.class_uid().as_bytes().to_vec(),
        ));
        meta.insert(DataElement::bytes(
            tags::IMPLEMENTATION_VERSION_NAME,
            Vr::Sh,
            identity.version_name().as_bytes().to_vec(),
        ));
    }
    Ok(meta)
}

/// What the caller may want to know of writing `dataset` in `transfer_syntax` with `encoder`, in
/// the order of the data set, depth first: a [`WriteWarningKind::Dropped`] or
/// [`WriteWarningKind::Kept`] for each element, at any depth, that a stored data set shall not
/// hold, and a [`WriteWarningKind::Relabelled`] for each one written as UN for its length.
fn write_warnings(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    encoder: Encoder,
) -> Vec<WriteWarning> {
    let mut warnings = Vec::new();
    add_write_warnings(
        dataset,
        transfer_syntax,
        encoder,
        false,
        &mut Vec::new(),
        &mut warnings,
    );
    warnings
}

/// Adds to `warnings` those of [`write_warnings`] for `dataset`, the data set or item at `path`,
/// written in `transfer_syntax`. `within_illegal` says that it is inside an element that a stored
/// data set shall not hold and that is kept: those inside one go where it goes, and are not
/// reported again as such.
fn add_write_warnings(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    encoder: Encoder,
    within_illegal: bool,
    path: &mut Vec<PathStep>,
    warnings: &mut Vec<WriteWarning>,
) {
    let encoder = encoder.entering(dataset);
    for element in dataset {
        let warning = |path: &[PathStep], kind| {
            let path = [path, &[PathStep::element(element.tag)]].concat();
            WriteWarning::new(TagPath::new(path), kind)
        };
        let illegal = IllegalReason::of(element.tag);
        if let Some(reason) = illegal {
            if encoder.drop_illegal {
                warnings.push(warning(path, WriteWarningKind::Dropped(reason)));
                continue;
            }
            if !within_illegal {
                warnings.push(warning(path, WriteWarningKind::Kept(reason)));
            }
        }
        match &element.value {
            Value::Bytes(bytes) => {
                let vr = encoder.vr_to_write(element.tag, element.vr, bytes.len());
                if encoder.relabels(element.tag, vr, bytes.len(), transfer_syntax) {
                    warnings.push(warning(path, WriteWarningKind::Relabelled { vr }));
                }
            }
            Value::Sequence(items) => {
                for (index, item) in items.iter().enumerate() {
                    path.push(PathStep::item(element.tag, index));
                    add_write_warnings(
                        item,
                        item_syntax(element.vr, transfer_syntax),
                        encoder.within(element.tag),
                        within_illegal || illegal.is_some(),
                        path,
                        warnings,
                    );
                    path.pop();
                }
            }
            Value::Encapsulated(_) | Value::Deferred(_) | Value::DeferredEncapsulated(_) => {}
        }
    }
}

/// Appends `dataset` to `out`, the file so far, in `transfer_syntax`, which is not deflated; with
/// `links`, those of a Media Storage Directory, written anew.
fn append_dataset(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    encoder: Encoder,
    links: Option<Links>,
    out: &mut Vec<u8>,
) -> Result<(), WriteError> {
    let Some(links) = links else {
        return Ok(encode_elements(
            dataset,
            transfer_syntax,
            encoder,
            out,
            None,
        )?);
    };
    // Encoded straight into the file, so the positions the encoder records are positions in the
    // file, counted from the first byte of the File Preamble, as the offsets are (PS3.3 Table
    // F.3-3); a directory is never deflated.
    let mut placement = Placement::default();
    let marks = Marks {
        placement: &mut placement,
        holder: Holder::Root,
    };
    encode_elements(dataset, transfer_syntax, encoder, out, Some(marks))?;
    links.patch(&placement, out)
}

/// Whether `file` is a Media Storage Directory (DICOMDIR), which is written in `transfer_syntax`
/// only if that is Explicit VR Little Endian (PS3.10 §8.6).
///
/// # Errors
/// [`WriteError::DirectoryTransferSyntax`] for a directory and another transfer syntax.
pub(in crate::parser) fn check_directory_syntax(
    file: &DicomFile<'_>,
    transfer_syntax: TransferSyntax,
) -> Result<bool, WriteError> {
    let directory = is_media_storage_directory(file);
    refuse_directory_syntax(directory, transfer_syntax)?;
    Ok(directory)
}

/// [`check_directory_syntax`] for a bare data set, which has no File Meta Information to name the
/// Media Storage Directory Storage SOP Class: `dataset` is a directory if it holds a Directory
/// Record Sequence (0004,1220), and is then written in Explicit VR Little Endian only (PS3.10
/// §8.6).
///
/// # Errors
/// [`WriteError::DirectoryTransferSyntax`] for a directory and another transfer syntax.
pub(in crate::parser) fn check_bare_directory_syntax(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
) -> Result<(), WriteError> {
    let directory = dataset.get(tags::DIRECTORY_RECORD_SEQUENCE).is_some();
    refuse_directory_syntax(directory, transfer_syntax)
}

/// Refuses a `directory` in a `transfer_syntax` other than Explicit VR Little Endian.
fn refuse_directory_syntax(
    directory: bool,
    transfer_syntax: TransferSyntax,
) -> Result<(), WriteError> {
    if directory && transfer_syntax != TransferSyntax::ExplicitVrLittleEndian {
        return Err(WriteError::DirectoryTransferSyntax {
            uid: transfer_syntax.uid(),
        });
    }
    Ok(())
}

/// Appends to `out` the deflated data set of a Deflated Explicit VR Little Endian file: the raw
/// `deflate` stream (RFC 1951) of `dataset`, the data set encoded as Explicit VR Little Endian,
/// compressed at `level` and followed by a single trailing NULL byte if the stream has an odd
/// number of bytes, as PS3.5 Annex A.5 requires. The pad comes after the end of the stream, so
/// inflating ignores it.
pub(in crate::parser) fn append_deflated(dataset: &[u8], level: DeflateLevel, out: &mut Vec<u8>) {
    let stream = deflate_with(dataset, level);
    out.extend_from_slice(&stream);
    if stream.len() % 2 == 1 {
        out.push(0);
    }
}

/// What refuses `file`, to be written in `transfer_syntax`, up front, before anything is encoded.
/// The File Meta Information is Explicit VR Little Endian, which [`encode_dataset`] checks.
pub(in crate::parser) fn check_writable(
    file: &DicomFile<'_>,
    transfer_syntax: TransferSyntax,
) -> Result<(), WriteError> {
    check_parts(&[file.meta.elements(), &file.dataset], transfer_syntax)
}

/// What refuses `parts`, to be written, up front, before anything is encoded: a part, or an item
/// in one, read in part, then a value left unread, then a value under a sequence tag that the
/// last part, the data set, in `transfer_syntax`, cannot carry.
pub(in crate::parser) fn check_parts(
    parts: &[&Dataset<'_>],
    transfer_syntax: TransferSyntax,
) -> Result<(), WriteError> {
    if let Some(from) = parts.iter().find_map(|part| first_unread(part)) {
        return Err(WriteError::PartlyRead { from });
    }
    if let Some(tag) = parts.iter().find_map(|part| first_deferred(part)) {
        return Err(WriteError::DeferredValue { tag });
    }
    let implicit = !transfer_syntax.is_explicit_vr();
    match parts
        .last()
        .and_then(|dataset| first_value_under_sequence_tag(dataset, implicit, 0))
    {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

/// `dataset`, read from the transfer syntax `transcoding` names, written bare in `transfer_syntax`
/// as [`transcode`](crate::parser::transcode) writes the data set of a file: with
/// `options.encoding`, the elements a stored data set shall not hold as `options.illegal_elements`
/// says, and deflated at `options.deflate_level` for a deflated `transfer_syntax`, padded to an
/// even length (PS3.5 Annex A.5). No File Preamble, no File Meta Information, and the offsets of a
/// Media Storage Directory written as they are.
pub(in crate::parser) fn write_dataset_with(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    options: WriteOptions,
    transcoding: Transcoding,
) -> Result<Written, WriteError> {
    check_parts(&[dataset], transfer_syntax)?;
    let encoder = Encoder {
        options: options.encoding,
        transcoding: Some(transcoding),
        drop_illegal: options.illegal_elements == IllegalElements::Drop,
    };
    let mut out = Vec::new();
    if transfer_syntax.is_deflated() {
        let mut plain = Vec::new();
        reserve(&mut plain, dataset)?;
        encode_elements(dataset, transfer_syntax, encoder, &mut plain, None)?;
        append_deflated(&plain, options.deflate_level, &mut out);
    } else {
        reserve(&mut out, dataset)?;
        encode_elements(dataset, transfer_syntax, encoder, &mut out, None)?;
    }
    let warnings = write_warnings(dataset, transfer_syntax, encoder);
    Ok(Written::new(out, warnings))
}

/// Reserves in `out` what `dataset` takes at most, so that a lack of memory for it is an error, and `out`
/// does not grow, which can take twice as much, while it is written.
///
/// # Errors
/// [`WriteError::OutOfMemory`].
fn reserve(out: &mut Vec<u8>, dataset: &Dataset<'_>) -> Result<(), WriteError> {
    let needed = most_encoded_len(dataset);
    usize::try_from(needed)
        .ok()
        .and_then(|more| out.try_reserve(more).ok())
        .ok_or(WriteError::OutOfMemory { needed })
}

/// The most bytes that `dataset` takes in any transfer syntax, before it is deflated: the values, and
/// for each element, item and fragment more than its header, delimiter and padding have together
/// (PS3.5 §7.1, §7.5, Annex A.4).
fn most_encoded_len(dataset: &Dataset<'_>) -> u64 {
    const AROUND_ELEMENT: usize = 32;
    const AROUND_ITEM: usize = 24;
    dataset.iter().fold(0, |sum, element| {
        let items = element.items().unwrap_or_default();
        let pixels = element.encapsulated().map_or(0, |pixels| {
            AROUND_ITEM * pixels.fragments.len() + size_of_val(pixels.offset_table.as_slice())
        });
        let around = AROUND_ELEMENT + AROUND_ITEM * items.len() + pixels;
        items
            .iter()
            .map(most_encoded_len)
            .fold(sum, u64::saturating_add)
            .saturating_add(element.value_len())
            .saturating_add(u64::try_from(around).unwrap_or(u64::MAX))
    })
}

/// The value of the UID element `tag` of `dataset` with its padding trimmed, or `None` if it is
/// absent, not a plain value, or empty. The writer pads it again (PS3.5 §6.2).
pub(in crate::parser) fn sop_uid<'s>(dataset: &'s Dataset<'_>, tag: Tag) -> Option<&'s [u8]> {
    let value = dataset.get(tag)?.value_bytes()?;
    let end = value
        .iter()
        .rposition(|&b| b != 0 && b != b' ')
        .map_or(0, |last| last + 1);
    Some(&value[..end]).filter(|uid| !uid.is_empty())
}

/// Encodes `dataset` in `transfer_syntax`, appending to `out`. Inverse of the decoding side of
/// [`read_file`](crate::parser::read_file).
///
/// Elements are written in ascending tag order, as [`Dataset`] iterates them (PS3.5 §7.1).
/// Sequences are descended into recursively and their items written in either length form,
/// as `options` says; encapsulated Pixel Data is written back as its offset table and fragments
/// (PS3.5 Annex A.4). A data set holds its values little endian; they are written so, except that
/// Explicit VR Big Endian has the values of binary VRs swapped (PS3.5 §7.3, Annex A.3), and GE's
/// private transfer syntax the values of Pixel Data
/// ([`TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData`]). An odd-length value
/// is padded per its VR (PS3.5 §6.2).
///
/// A UN element holding items stays Implicit VR Little Endian from its first item through its
/// Sequence Delimitation Item, whatever the transfer syntax: only its own header is in the outer
/// one (PS3.5 §6.2.2). Encapsulated Pixel Data keeps its Basic Offset Table little endian and its
/// fragments as they are, under Explicit VR Big Endian too, as the reader takes them (PS3.5
/// Table A.4-1): not a combination any standard transfer syntax names, but one that reads back.
///
/// This writes a bare data set: the Part-10 preamble and File Meta Information are the file
/// writer's business, and a deflated transfer syntax names the encoding of the bytes produced
/// here, which the file writer deflates (PS3.5 Annex A.5). So are the record offsets of a
/// Media Storage Directory (DICOMDIR): they are positions in the file (PS3.3 Table F.3-3), which
/// a bare data set cannot know, and are written here as they are; [`write_file`] writes them
/// anew. Every element is written, those of the command group 0000 included, which a DIMSE
/// command set is made of (PS3.7 §6.3): leaving out what a stored data set shall not hold is
/// [`write_file`]'s business too ([`IllegalElements`]).
///
/// # A value under a sequence tag
/// In an Implicit VR frame — the data set itself in an Implicit VR transfer syntax, or the items
/// of a UN sequence at any depth in any — the header holds no VR, and a reader takes an element
/// whose tag the dictionary gives SQ for a sequence, parsing its value as items (PS3.5 §7.1.3,
/// §7.5). A value of bytes under such a tag is written there only if it reads back as it is: its
/// VR is UN, or SQ, and its bytes are zero or more items in Implicit VR Little Endian, the form
/// PS3.5 §6.2.2 lets a reader that knows the VR assume, filling exactly its length, readable
/// within [`TokenReader::MAX_DEPTH`](crate::parser::TokenReader::MAX_DEPTH) frames counted, as the
/// reader counts them, from the root of `dataset`: each enclosing sequence and item, the element's
/// own sequence, and those its bytes open. It then reads back as that sequence, where `dataset` is
/// read from the root of a stream. A value of any other VR, such as OB or LO, contradicts the
/// dictionary (PS3.6) and cannot be carried without its VR, so it is refused, as are bytes that are
/// not such items. An Explicit VR frame carries the VR, and writes any of them as it is.
///
/// # Errors
/// [`EncodeError::ValueTooLong`] for a value too long for its length field,
/// [`EncodeError::OddLengthValue`] for one of odd length whose VR has no padding byte,
/// [`EncodeError::NotASequenceVr`] for an element that holds items under a VR that cannot carry
/// them, and [`EncodeError::ValueTooLong`] for a sequence or item whose encoded content exceeds
/// 4 GiB. A value left unread, at any depth, is
/// [`EncodeError::DeferredValue`] before anything is appended to `out`, and so is a data set, or an
/// item at any depth, that was read in part ([`Dataset::unread_from`]) an
/// [`EncodeError::PartlyRead`]: [`Dataset::clear_unread`] first has it encoded as it is. After
/// those, also before anything is appended, a value under a sequence tag that an Implicit VR
/// frame cannot carry (above) is [`EncodeError::ValueUnderSequenceTag`], with its
/// [`SequenceTagProblem`]: [`NotSequenceVr`](SequenceTagProblem::NotSequenceVr) for a VR other
/// than SQ or UN, [`NotItems`](SequenceTagProblem::NotItems) for bytes that are not items, with
/// the offset in the value where the reader failed.
pub fn encode_dataset(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    options: EncodeOptions,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    encode_dataset_at(dataset, transfer_syntax, options, out, 0)
}

/// [`encode_dataset`], for a data set that goes where `depth` frames — sequences and items —
/// enclose it in the stream, as an edit's does: the limit on nesting a value under a sequence tag
/// is checked against counts from the root of the stream.
pub(in crate::parser) fn encode_dataset_at(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    options: EncodeOptions,
    out: &mut Vec<u8>,
    depth: usize,
) -> Result<(), EncodeError> {
    if let Some(from) = first_unread(dataset) {
        return Err(EncodeError::PartlyRead { from });
    }
    if let Some(tag) = first_deferred(dataset) {
        return Err(EncodeError::DeferredValue { tag });
    }
    let implicit = !transfer_syntax.is_explicit_vr();
    if let Some(error) = first_value_under_sequence_tag(dataset, implicit, depth) {
        return Err(error);
    }
    let encoder = Encoder {
        options,
        transcoding: None,
        drop_illegal: false,
    };
    encode_elements(dataset, transfer_syntax, encoder, out, None)
}

/// The mark of `dataset`, or else of the first item in it, in depth-first order, that was read in
/// part ([`Dataset::unread_from`]).
fn first_unread(dataset: &Dataset<'_>) -> Option<Tag> {
    dataset.unread_from().or_else(|| {
        dataset
            .iter()
            .filter_map(DataElement::items)
            .flatten()
            .find_map(first_unread)
    })
}

/// The tag of the first element of `dataset`, in depth-first order, whose value was left unread.
fn first_deferred(dataset: &Dataset<'_>) -> Option<Tag> {
    dataset.iter().find_map(|element| match &element.value {
        Value::Deferred(_) | Value::DeferredEncapsulated(_) => Some(element.tag),
        Value::Sequence(items) => items.iter().find_map(first_deferred),
        Value::Bytes(_) | Value::Encapsulated(_) => None,
    })
}

/// The refusal of the first element of `dataset`, in depth-first order, whose value of bytes would
/// land in an Implicit VR frame under a tag the dictionary gives SQ, and not read back as it is
/// there: see [`EncodeError::ValueUnderSequenceTag`]. `implicit` says whether `dataset` itself is
/// written in such a frame; the items of a UN always are (PS3.5 §6.2.2). `depth` frames enclose
/// `dataset` in the stream: a reader counts a sequence and each of its items as one each.
fn first_value_under_sequence_tag(
    dataset: &Dataset<'_>,
    implicit: bool,
    depth: usize,
) -> Option<EncodeError> {
    dataset.iter().find_map(|element| match &element.value {
        Value::Bytes(bytes) if implicit && implicit_vr(element.tag) == Vr::Sq => {
            check_value_under_sequence_tag(element.tag, element.vr, bytes, depth).err()
        }
        Value::Sequence(items) => {
            let implicit = implicit || element.vr == Vr::Un;
            items
                .iter()
                .find_map(|item| first_value_under_sequence_tag(item, implicit, depth + 2))
        }
        Value::Bytes(_)
        | Value::Encapsulated(_)
        | Value::Deferred(_)
        | Value::DeferredEncapsulated(_) => None,
    })
}

/// Checks that `value`, of an element `tag` of VR `vr` written in an Implicit VR frame where the
/// dictionary gives `tag` VR SQ, reads back as it is: `vr` is SQ or UN, and `value`, as written
/// with its padding, is items in Implicit VR Little Endian (PS3.5 §6.2.2, §7.1.3, §7.5), within
/// the reader's nesting limit counting the `depth` frames enclosing the element.
///
/// # Errors
/// [`EncodeError::ValueUnderSequenceTag`] if it does not; [`EncodeError::OddLengthValue`] or
/// [`EncodeError::ValueTooLong`] for a value the encoder could not write under any tag.
fn check_value_under_sequence_tag(
    tag: Tag,
    vr: Vr,
    value: &[u8],
    depth: usize,
) -> Result<(), EncodeError> {
    let refused = |problem| EncodeError::ValueUnderSequenceTag {
        tag,
        vr: vr.code(),
        problem,
    };
    if !matches!(vr, Vr::Sq | Vr::Un) {
        return Err(refused(SequenceTagProblem::NotSequenceVr));
    }
    // What is written is the value and its padding, if any, in a length field short of the
    // undefined length.
    let pad = padding_for(vr, value.len())?;
    let written = value.len() + usize::from(pad.is_some());
    if u32::try_from(written).map_or(true, |length| length == u32::MAX) {
        return Err(EncodeError::ValueTooLong {
            vr: vr.code(),
            length: written,
        });
    }
    let checked = match pad {
        // Odd lengths are rare enough, and invalid besides (PS3.5 §7.1.1), to copy for.
        Some(pad) => check_implicit_items(&[value, &[pad]].concat(), depth),
        None => check_implicit_items(value, depth),
    };
    checked.map_err(|error| {
        refused(SequenceTagProblem::NotItems {
            offset: error.offset(),
            reason: error.to_string(),
        })
    })
}

/// What a transcode asks of the data set's encoding beyond what the model says. [`write_file`]
/// and [`encode_dataset`] write what the model says, and ask none of it.
///
/// - A data-set Group Length (gggg,0000) is encoding metadata, recomputed in the encoding written,
///   whether it is UL or UN (PS3.5 §7.2).
/// - In an Implicit VR frame, a sequence whose tag does not resolve to SQ is written with an
///   undefined length, the shape that reads back as items of a UN rather than as an opaque value
///   (PS3.5 §6.2.2, §7.1.3).
/// - The VRs a read of an Implicit VR data set could not know are refined from what else it holds,
///   when `implicit_source` says that is where the data set came from: see
///   [`Encoder::vr_to_write`].
/// - From the same source, a value too long for the 16-bit length its VR has in an Explicit VR
///   frame is written there as UN (PS3.5 §6.2.2): see [`Encoder::relabels`].
#[derive(Debug, Clone, Copy)]
pub(in crate::parser) struct Transcoding {
    /// Whether the data set was read from Implicit VR Little Endian.
    implicit_source: bool,
    /// What selects US or SS in the data set or item being encoded.
    selectors: Selectors,
}

impl Transcoding {
    /// Transcoding a data set read from `source`.
    pub(in crate::parser) fn new(source: TransferSyntax) -> Self {
        Self {
            implicit_source: !source.is_explicit_vr(),
            selectors: Selectors::default(),
        }
    }
}

/// How a data set is encoded, passed down the recursion.
#[derive(Debug, Clone, Copy)]
struct Encoder {
    options: EncodeOptions,
    transcoding: Option<Transcoding>,
    /// Whether the elements a stored data set shall not hold ([`IllegalReason`]) are left out,
    /// at any depth.
    drop_illegal: bool,
}

impl Encoder {
    /// This encoder for the elements of `dataset`, nested in what it has encoded so far.
    fn entering(mut self, dataset: &Dataset<'_>) -> Self {
        if let Some(transcoding) = &mut self.transcoding
            && transcoding.implicit_source
        {
            transcoding.selectors = transcoding.selectors.entering(dataset);
        }
        self
    }

    /// This encoder for the items of the sequence `tag`, before [`entering`](Self::entering) one.
    fn within(mut self, tag: Tag) -> Self {
        if let Some(transcoding) = &mut self.transcoding {
            transcoding.selectors = transcoding.selectors.within(tag);
        }
        self
    }

    /// The VR to write for a value of `length` bytes read as `vr`: `vr`, unless this is a
    /// transcode of an Implicit VR data set, and `vr` is what the read gave for want of anything
    /// to go on ([`implicit_vr`]), and the dictionary lists others.
    ///
    /// - `US or SS` takes the one PS3.3 selects ([`Selectors::vr`]). The reader has done so
    ///   already; this is for a data set that came from elsewhere, or was changed since.
    /// - Any other entry of several VRs, for a value too long for the short form of the one it was
    ///   read as, takes the first it lists with a long length form: LUT Data as OW (PS3.5 Annex
    ///   A.1, §7.1.2).
    ///
    /// The value's bytes are the same under any of them, and their word size too.
    fn vr_to_write(self, tag: Tag, vr: Vr, length: usize) -> Vr {
        let Some(transcoding) = self.transcoding else {
            return vr;
        };
        if !transcoding.implicit_source || vr != implicit_vr(tag) {
            return vr;
        }
        match crate::dictionary::get(tag).map(|entry| entry.vrs) {
            Some([Vr::Us, Vr::Ss]) => transcoding.selectors.vr(tag),
            Some(vrs) if vrs.len() > 1 && length > MAX_SHORT_FORM_VALUE => {
                if uses_long_length_form(vr) {
                    vr
                } else {
                    let long = vrs.iter().copied().find(|&vr| uses_long_length_form(vr));
                    long.unwrap_or(vr)
                }
            }
            _ => vr,
        }
    }

    /// Whether a value of `length` bytes, to be written as `vr` ([`Self::vr_to_write`]) in a frame
    /// of `transfer_syntax`, is written as UN instead: in a transcode of an Implicit VR data set,
    /// where the frame is Explicit VR, `vr` has a 16-bit length there that cannot hold the value,
    /// and the dictionary lists no VR with a 32-bit one (PS3.5 §6.2.2).
    ///
    /// UN shall not be used for a Private Creator Data Element, nor for one of group 0002 (PS3.5
    /// §6.2.2): those are left to be refused as too long.
    fn relabels(self, tag: Tag, vr: Vr, length: usize, transfer_syntax: TransferSyntax) -> bool {
        // The limit is even, so an odd length exceeds it if and only if the padded one does.
        length > MAX_SHORT_FORM_VALUE
            && self
                .transcoding
                .is_some_and(|transcoding| transcoding.implicit_source)
            && transfer_syntax.is_explicit_vr()
            && !uses_long_length_form(vr)
            && !tag.is_private_creator()
            && tag.group != META_GROUP
            && !crate::dictionary::get(tag)
                .is_some_and(|entry| entry.vrs.iter().any(|&vr| uses_long_length_form(vr)))
    }

    /// Whether a sequence element `tag` written in `transfer_syntax` has to take an undefined
    /// length to read back as items: see [`Transcoding`].
    fn closes_by_delimiter(self, tag: Tag, transfer_syntax: TransferSyntax) -> bool {
        self.transcoding.is_some()
            && !transfer_syntax.is_explicit_vr()
            && implicit_vr(tag) != Vr::Sq
    }
}

/// A Group Length (gggg,0000) just written, to be filled in when its group ends.
///
/// Elements are written in ascending tag order, so it comes first in its group, and what it counts
/// is everything written from there until an element of another group, or the data set's end.
#[derive(Debug, Clone, Copy)]
struct GroupLength {
    group: u16,
    /// Offset of the 4-byte value in the output.
    value_at: usize,
    order: ByteOrder,
}

impl GroupLength {
    /// Writes the byte count of everything appended since (PS3.5 §7.2).
    fn finish(self, out: &mut [u8]) -> Result<(), EncodeError> {
        let content = out.len() - (self.value_at + LENGTH_FIELD);
        let length = u32::try_from(content).map_err(|_| EncodeError::ValueTooLong {
            vr: Vr::Ul.code(),
            length: content,
        })?;
        out[self.value_at..self.value_at + LENGTH_FIELD]
            .copy_from_slice(&length_bytes(length, self.order));
        Ok(())
    }
}

/// `length` as the four bytes of a field in byte order `order`.
const fn length_bytes(length: u32, order: ByteOrder) -> [u8; LENGTH_FIELD] {
    match order {
        ByteOrder::LittleEndian => length.to_le_bytes(),
        ByteOrder::BigEndian => length.to_be_bytes(),
    }
}

/// What the encoder records of a Media Storage Directory while it encodes the elements of a
/// `holder` that has offsets: the top-level data set, or one of its directory records.
struct Marks<'p> {
    placement: &'p mut Placement,
    holder: Holder,
}

/// Encodes the elements of `dataset`, none of whose values was left unread. With `marks`, it
/// records where the offsets `dataset` holds have their value, and, for the top-level data set,
/// where each item of its Directory Record Sequence goes.
fn encode_elements(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    encoder: Encoder,
    out: &mut Vec<u8>,
    mut marks: Option<Marks<'_>>,
) -> Result<(), EncodeError> {
    let encoder = encoder.entering(dataset);
    let mut open_group: Option<GroupLength> = None;
    for element in dataset {
        if encoder.drop_illegal && IllegalReason::of(element.tag).is_some() {
            continue;
        }
        if let Some(group_length) = open_group.filter(|open| open.group != element.tag.group) {
            group_length.finish(out)?;
            open_group = None;
        }
        match &element.value {
            Value::Bytes(bytes) => {
                let vr = encoder.vr_to_write(element.tag, element.vr, bytes.len());
                if encoder.relabels(element.tag, vr, bytes.len(), transfer_syntax) {
                    encode_as_un(element.tag, vr, bytes, transfer_syntax, out)?;
                } else {
                    encode_element(
                        &RawElement::new(element.tag, vr, &bytes[..]),
                        transfer_syntax,
                        out,
                    )?;
                }
                // A 4-byte value ends the element, in any transfer syntax.
                if let Some(marks) = &mut marks
                    && marks.holder.has_offset(element.tag)
                    && offset_value(element).is_some()
                {
                    let value_at = out.len() - LENGTH_FIELD;
                    marks
                        .placement
                        .values
                        .insert((marks.holder, element.tag), value_at);
                }
                // A 4-byte value is a Group Length to fill in if its VR is UL or UN, or if the frame
                // is Implicit VR, where the VR is gone and a reader takes it as UL. Any other stays
                // as it is. A UN's value is little endian under Explicit VR Big Endian too (PS3.5
                // §6.2.2).
                if encoder.transcoding.is_some()
                    && element.tag.is_group_length()
                    && bytes.len() == LENGTH_FIELD
                    && (matches!(vr, Vr::Ul | Vr::Un) || !transfer_syntax.is_explicit_vr())
                {
                    open_group = Some(GroupLength {
                        group: element.tag.group,
                        value_at: out.len() - LENGTH_FIELD,
                        order: match vr {
                            Vr::Un => ByteOrder::LittleEndian,
                            _ => transfer_syntax.byte_order(),
                        },
                    });
                }
            }
            Value::Sequence(items) => encode_sequence(
                element.tag,
                element.vr,
                form(element.sequence_length(), encoder.options),
                items,
                transfer_syntax,
                encoder,
                out,
                marks
                    .as_mut()
                    .filter(|marks| {
                        marks.holder == Holder::Root
                            && element.tag == tags::DIRECTORY_RECORD_SEQUENCE
                    })
                    .map(|marks| &mut *marks.placement),
            )?,
            Value::Encapsulated(data) => {
                encode_encapsulated(element.tag, element.vr, data, transfer_syntax, out)?;
            }
            // Checked before the first element is encoded; never reached, and not dropped if it
            // were.
            Value::Deferred(_) | Value::DeferredEncapsulated(_) => {
                return Err(EncodeError::DeferredValue { tag: element.tag });
            }
        }
    }
    match open_group {
        Some(group_length) => group_length.finish(out),
        None => Ok(()),
    }
}

/// Encodes `value`, of VR `vr`, as an element `tag` of VR UN, its bytes as they are, little endian
/// in any transfer syntax (PS3.5 §6.2.2). An odd-length value is padded as `vr` pads it, not with
/// UN's NUL, so that it is what an Implicit VR data set would hold.
///
/// # Errors
/// [`EncodeError::OddLengthValue`] if `value` is of odd length and `vr` has no padding byte.
fn encode_as_un(
    tag: Tag,
    vr: Vr,
    value: &[u8],
    transfer_syntax: TransferSyntax,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    let value = match padding_for(vr, value.len())? {
        // Odd lengths are rare enough, and invalid besides (PS3.5 §7.1.1), to copy for.
        Some(pad) => Cow::Owned([value, &[pad]].concat()),
        None => Cow::Borrowed(value),
    };
    encode_element(&RawElement::new(tag, Vr::Un, value), transfer_syntax, out)
}

/// The transfer syntax the items of a sequence of VR `vr`, in a frame of `transfer_syntax`, are
/// written in: Implicit VR Little Endian for a UN (PS3.5 §6.2.2), else that of the frame.
fn item_syntax(vr: Vr, transfer_syntax: TransferSyntax) -> TransferSyntax {
    match vr {
        Vr::Un => TransferSyntax::ImplicitVrLittleEndian,
        _ => transfer_syntax,
    }
}

/// The form to write a sequence or item in: the one it was read with, if `options` keep read
/// lengths and it records one, else `options.sequence_length`.
fn form(read: Option<SequenceLength>, options: EncodeOptions) -> SequenceLength {
    match (options.read_lengths, read) {
        (ReadLengths::Keep, Some(read)) => read,
        _ => options.sequence_length,
    }
}

/// Encodes a sequence element in `length_form`, and its items (PS3.5 §7.5.1, §7.5.2).
///
/// An element with VR UN that holds items is a sequence whose items are Implicit VR Little Endian
/// and which has no defined-length form (PS3.5 §6.2.2), so it is written with an undefined length
/// whatever `length_form` says — the shape a reader turns back into the same items. Each item is
/// written in its own form: see [`form`].
///
/// The items of a UN sequence are its frame: a reader decodes its Sequence Delimitation Item in
/// Implicit VR Little Endian too, whatever the outer transfer syntax, and only the UN's own header
/// is in that one.
///
/// With `records`, the sequence is a Directory Record Sequence, and where each item and each
/// offset it holds go is recorded there.
#[allow(
    clippy::too_many_arguments,
    reason = "the recursion's state, passed down unchanged"
)]
fn encode_sequence(
    tag: Tag,
    vr: Vr,
    length_form: SequenceLength,
    items: &[Dataset<'_>],
    transfer_syntax: TransferSyntax,
    encoder: Encoder,
    out: &mut Vec<u8>,
    mut records: Option<&mut Placement>,
) -> Result<(), EncodeError> {
    let options = encoder.options;
    let encoder = encoder.within(tag);
    let item_syntax = item_syntax(vr, transfer_syntax);
    let length_form = match vr {
        Vr::Sq if encoder.closes_by_delimiter(tag, transfer_syntax) => SequenceLength::Undefined,
        Vr::Sq => length_form,
        Vr::Un => SequenceLength::Undefined,
        other => return Err(EncodeError::NotASequenceVr { vr: other.code() }),
    };
    // An item of a UN sequence has no form but the one it was read with, or undefined: the
    // sequence's own form is not an option for it.
    let item_default = match vr {
        Vr::Un => SequenceLength::Undefined,
        _ => length_form,
    };
    let item_form = |item: &Dataset<'_>| match options.read_lengths {
        ReadLengths::Keep => item.item_length().unwrap_or(item_default),
        ReadLengths::Ignore => item_default,
    };
    // The item's Item tag is the first thing written for it.
    let mut encode_items = |out: &mut Vec<u8>| -> Result<(), EncodeError> {
        for (index, item) in items.iter().enumerate() {
            let marks = records.as_deref_mut().map(|placement| {
                placement.records.push(out.len());
                Marks {
                    placement,
                    holder: Holder::Record(index),
                }
            });
            encode_item(item, item_syntax, encoder, item_form(item), out, marks)?;
        }
        Ok(())
    };

    match length_form {
        SequenceLength::Undefined => {
            encode_element_header(&undefined(tag, vr), transfer_syntax, out)?;
            encode_items(out)?;
            encode_header(&Header::SequenceDelimiter, item_syntax, out)?;
        }
        SequenceLength::Defined => {
            // SQ uses the long length form in every transfer syntax, so the length field is the
            // last four bytes of the header: write a placeholder and fill it in once the content
            // is encoded, rather than encoding the items into a buffer of their own.
            encode_element_header(&defined(tag, vr, 0), transfer_syntax, out)?;
            let content = backpatch_from(out, transfer_syntax);
            encode_items(out)?;
            content.finish(vr, out)?;
        }
    }
    Ok(())
}

/// Encodes one sequence item and the nested data set it holds (PS3.5 §7.5.1), recording in
/// `marks` where the offsets of a directory record go.
fn encode_item(
    item: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    encoder: Encoder,
    length_form: SequenceLength,
    out: &mut Vec<u8>,
    marks: Option<Marks<'_>>,
) -> Result<(), EncodeError> {
    match length_form {
        SequenceLength::Undefined => {
            encode_header(&Header::Item(Length::Undefined), transfer_syntax, out)?;
            encode_elements(item, transfer_syntax, encoder, out, marks)?;
            encode_header(&Header::ItemDelimiter, transfer_syntax, out)?;
        }
        SequenceLength::Defined => {
            // An item header is tag plus a 4-byte length in every transfer syntax (Table 7.5-3).
            encode_header(&Header::Item(Length::Defined(0)), transfer_syntax, out)?;
            let content = backpatch_from(out, transfer_syntax);
            encode_elements(item, transfer_syntax, encoder, out, marks)?;
            // An item is not an element, so no VR names its limit; SQ names the field it shares.
            content.finish(Vr::Sq, out)?;
        }
    }
    Ok(())
}

/// Encodes encapsulated Pixel Data: an undefined-length element holding a Basic Offset Table item
/// and one item per fragment, closed by a Sequence Delimitation Item (PS3.5 Annex A.4,
/// Tables A.4-1 and A.4-2).
fn encode_encapsulated(
    tag: Tag,
    vr: Vr,
    data: &EncapsulatedPixelData<'_>,
    transfer_syntax: TransferSyntax,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    encode_element_header(&undefined(tag, vr), transfer_syntax, out)?;

    // Basic Offset Table: 32-bit little-endian byte offsets, one per frame, or an empty item.
    // Little endian under Explicit VR Big Endian too: Table A.4-1 says so, and the reader takes it
    // so, with the item headers around it in the outer byte order.
    let table_length = length_of(vr, data.offset_table.len() * 4)?;
    encode_header(
        &Header::Item(Length::Defined(table_length)),
        transfer_syntax,
        out,
    )?;
    for offset in &data.offset_table {
        out.extend_from_slice(&offset.to_le_bytes());
    }

    for fragment in &data.fragments {
        // A fragment is an octet stream and is padded to even length like OB (PS3.5 §7.1).
        let pad = padding_for(Vr::Ob, fragment.len())?;
        let length = length_of(vr, fragment.len() + usize::from(pad.is_some()))?;
        encode_header(&Header::Item(Length::Defined(length)), transfer_syntax, out)?;
        out.extend_from_slice(fragment);
        out.extend(pad);
    }

    encode_header(&Header::SequenceDelimiter, transfer_syntax, out)
}

/// A header whose length field is defined.
const fn defined(tag: Tag, vr: Vr, length: u32) -> ElementHeader {
    ElementHeader {
        tag,
        vr,
        length: Length::Defined(length),
    }
}

/// A header whose length field is undefined, closed by a delimitation item.
const fn undefined(tag: Tag, vr: Vr) -> ElementHeader {
    ElementHeader {
        tag,
        vr,
        length: Length::Undefined,
    }
}

/// `length` as a length field, or [`EncodeError::ValueTooLong`] if it does not fit one.
fn length_of(vr: Vr, length: usize) -> Result<u32, EncodeError> {
    u32::try_from(length).map_err(|_| EncodeError::ValueTooLong {
        vr: vr.code(),
        length,
    })
}

/// A length field written as a placeholder, to be filled in once its content is encoded.
struct Backpatch {
    /// Offset of the 4-byte length field in the output.
    length_at: usize,
    /// The byte order of the header it is in.
    order: ByteOrder,
}

/// Records the placeholder length field the last four bytes of `out` hold, of a header encoded in
/// `transfer_syntax`, and where its content begins.
fn backpatch_from(out: &[u8], transfer_syntax: TransferSyntax) -> Backpatch {
    Backpatch {
        length_at: out.len() - LENGTH_FIELD,
        order: transfer_syntax.byte_order(),
    }
}

impl Backpatch {
    /// Writes the byte count of everything appended since into the placeholder.
    fn finish(self, vr: Vr, out: &mut [u8]) -> Result<(), EncodeError> {
        let content = out.len() - (self.length_at + LENGTH_FIELD);
        let length = u32::try_from(content).map_err(|_| EncodeError::ValueTooLong {
            vr: vr.code(),
            length: content,
        })?;
        if length == u32::MAX {
            // A reader would take the filled-in field for an undefined length (PS3.5 §7.1.3).
            return Err(EncodeError::ValueTooLong {
                vr: vr.code(),
                length: content,
            });
        }
        out[self.length_at..self.length_at + LENGTH_FIELD]
            .copy_from_slice(&length_bytes(length, self.order));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        IdentityPolicy, PreamblePolicy, WriteOptions, encode_dataset, most_encoded_len, write_file,
    };
    use crate::core::{Tag, Vr};
    use crate::dictionary::{tags, uids};
    use crate::encoding::{
        DeflateLevel, EncodeError, EncodeOptions, ReadLengths, SequenceLength, TransferSyntax,
        implicit_vr,
    };
    use crate::object::{
        ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, DicomFile,
        EncapsulatedPixelData, FileMeta, Value,
    };
    use crate::parser::{
        IMPLEMENTATION_CLASS_UID, IMPLEMENTATION_VERSION_NAME, Implementation, WriteError,
        decode_dataset, read_file,
    };
    use proptest::prelude::*;

    const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
    const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
    const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;

    const DEFINED: EncodeOptions = EncodeOptions::new();
    const UNDEFINED: EncodeOptions =
        EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);

    fn encode(
        set: &Dataset<'_>,
        ts: TransferSyntax,
        options: EncodeOptions,
    ) -> Result<Vec<u8>, EncodeError> {
        let mut out = Vec::new();
        encode_dataset(set, ts, options, &mut out)?;
        Ok(out)
    }

    /// Encodes and reads back, which must reproduce the data set.
    fn round_trip(set: &Dataset<'static>, ts: TransferSyntax, options: EncodeOptions) {
        let bytes = encode(set, ts, options).expect("encodes");
        let decoded = decode_dataset(&bytes, ts, 0).expect("decodes").into_owned();
        assert_eq!(&decoded, set, "{ts:?} / {:?}", options.sequence_length);
    }

    fn dataset(elements: Vec<DataElement<'static>>) -> Dataset<'static> {
        let mut set = Dataset::new();
        for element in elements {
            set.insert(element);
        }
        set
    }

    fn patient_name() -> DataElement<'static> {
        DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec())
    }

    #[test]
    fn defined_sequence_length_counts_the_encoded_items() {
        // Covers: REQ-ENC-0013
        let item = dataset(vec![patient_name()]);
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![item],
        )]);
        let bytes = encode(&set, EXPLICIT, DEFINED).expect("encodes");

        // (0008,1140) SQ, two reserved bytes, then the 4-byte length of the item bytes.
        assert_eq!(&bytes[4..6], b"SQ");
        let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(
            length,
            bytes.len() - 12,
            "the length spans exactly the items"
        );
        // Item header (8) + the PN element (8 + 8); no delimiters in the defined form.
        assert_eq!(length, 8 + 16);
        assert!(!bytes.ends_with(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]));
        round_trip(&set, EXPLICIT, DEFINED);
    }

    #[test]
    fn undefined_sequence_length_uses_delimitation_items() {
        // Covers: REQ-ENC-0013
        let item = dataset(vec![patient_name()]);
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![item],
        )]);
        let bytes = encode(&set, EXPLICIT, UNDEFINED).expect("encodes");

        assert_eq!(&bytes[8..12], &0xFFFF_FFFF_u32.to_le_bytes(), "sequence");
        assert_eq!(&bytes[12..16], &[0xFE, 0xFF, 0x00, 0xE0], "item tag");
        assert_eq!(&bytes[16..20], &0xFFFF_FFFF_u32.to_le_bytes(), "item");
        // ... the PN element ... then an item delimiter and a sequence delimiter, both empty.
        assert_eq!(
            &bytes[bytes.len() - 16..],
            &[
                0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0, // Item Delimitation Item
                0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0, // Sequence Delimitation Item
            ]
        );
        round_trip(&set, EXPLICIT, UNDEFINED);
    }

    #[test]
    fn both_length_forms_read_back_as_the_same_data_set() {
        // Covers: REQ-ENC-0013
        let set = dataset(vec![
            patient_name(),
            DataElement::sequence(
                tags::REFERENCED_IMAGE_SEQUENCE,
                vec![
                    dataset(vec![DataElement::bytes(
                        tags::REFERENCED_SOP_INSTANCE_UID,
                        Vr::Ui,
                        b"1.2.3\0".to_vec(),
                    )]),
                    dataset(vec![]),
                ],
            ),
        ]);
        for ts in [EXPLICIT, IMPLICIT] {
            let defined = encode(&set, ts, DEFINED).expect("encodes");
            let undefined = encode(&set, ts, UNDEFINED).expect("encodes");
            assert_ne!(defined, undefined, "the two forms differ on the wire");
            round_trip(&set, ts, DEFINED);
            round_trip(&set, ts, UNDEFINED);
        }
    }

    #[test]
    fn empty_sequence_round_trips_in_both_forms() {
        // Covers: REQ-ENC-0013
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![],
        )]);
        for ts in [EXPLICIT, IMPLICIT] {
            for options in [DEFINED, UNDEFINED] {
                round_trip(&set, ts, options);
            }
        }
        // A defined-length empty sequence is a bare header with a zero length.
        assert_eq!(
            encode(&set, EXPLICIT, DEFINED).expect("encodes"),
            [0x08, 0x00, 0x40, 0x11, b'S', b'Q', 0x00, 0x00, 0, 0, 0, 0]
        );
    }

    #[test]
    fn nested_sequences_round_trip() {
        // Covers: REQ-ENC-0013
        // Referenced Image Sequence > item > Referenced Series Sequence > item > UID.
        let inner = DataElement::sequence(
            tags::REFERENCED_SERIES_SEQUENCE,
            vec![dataset(vec![DataElement::bytes(
                tags::REFERENCED_SOP_INSTANCE_UID,
                Vr::Ui,
                b"9.9\0".to_vec(),
            )])],
        );
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset(vec![patient_name(), inner])],
        )]);
        for ts in [EXPLICIT, IMPLICIT] {
            for options in [DEFINED, UNDEFINED] {
                round_trip(&set, ts, options);
            }
        }
    }

    #[test]
    fn nested_defined_lengths_include_the_inner_sequence() {
        // Covers: REQ-ENC-0013
        // The outer length must span the inner sequence's header and content, not just its own
        // elements: a backpatched length that ignored the recursion would come out short.
        let inner_items = vec![dataset(vec![DataElement::bytes(
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            b"9.9\0".to_vec(),
        )])];
        let inner = DataElement::sequence(tags::REFERENCED_SERIES_SEQUENCE, inner_items);
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset(vec![inner])],
        )]);
        let bytes = encode(&set, EXPLICIT, DEFINED).expect("encodes");

        let outer_length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(outer_length, bytes.len() - 12);
        // outer item header (8) + inner SQ header (12) + inner item header (8) + UID (8 + 4).
        assert_eq!(outer_length, 8 + 12 + 8 + 12);
    }

    #[test]
    fn un_with_items_is_written_undefined_with_implicit_vr_items() {
        // Covers: REQ-ENC-0013, REQ-ENC-0011
        // PS3.5 §6.2.2: a UN of undefined length is a sequence whose items are Implicit VR LE.
        // It has no defined-length form, so the Defined option does not apply to it.
        let tag = Tag::new(0x0009, 0x1010);
        let item = dataset(vec![patient_name()]);
        let set = dataset(vec![DataElement::new(
            tag,
            Vr::Un,
            Value::Sequence(vec![item]),
        )]);

        for options in [DEFINED, UNDEFINED] {
            let bytes = encode(&set, EXPLICIT, options).expect("encodes");
            assert_eq!(&bytes[4..6], b"UN");
            assert_eq!(
                &bytes[8..12],
                &0xFFFF_FFFF_u32.to_le_bytes(),
                "always undefined"
            );
            // UN header (12) + item header (8), then the item's PN element: under Implicit VR
            // LE it is tag and a 4-byte length, with no VR field.
            assert_eq!(&bytes[12..16], &[0xFE, 0xFF, 0x00, 0xE0], "item tag");
            assert_eq!(&bytes[20..24], &[0x10, 0x00, 0x10, 0x00], "(0010,0010)");
            assert_eq!(
                &bytes[24..28],
                &8_u32.to_le_bytes(),
                "implicit length field"
            );
            assert_eq!(&bytes[28..36], b"DOE^JOHN");
            round_trip(&set, EXPLICIT, options);
        }
    }

    #[test]
    fn sequence_items_under_a_vr_that_cannot_hold_them_are_rejected() {
        // Covers: REQ-ENC-0013
        let set = dataset(vec![DataElement::new(
            tags::PATIENT_NAME,
            Vr::Pn,
            Value::Sequence(vec![dataset(vec![])]),
        )]);
        assert_eq!(
            encode(&set, EXPLICIT, DEFINED),
            Err(EncodeError::NotASequenceVr { vr: "PN" })
        );
    }

    #[test]
    fn big_endian_sequences_read_back_in_both_forms() {
        // Covers: REQ-ENC-0016, REQ-ENC-0013
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset(vec![
                patient_name(),
                DataElement::bytes(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
            ])],
        )]);
        round_trip(&set, BIG_ENDIAN, DEFINED);
        round_trip(&set, BIG_ENDIAN, UNDEFINED);

        // Tag, "SQ", reserved, then the length backpatched big endian: an item header (8), the
        // PN element (8 + 8), the US element (8 + 2).
        let bytes = encode(&set, BIG_ENDIAN, DEFINED).expect("encodes");
        assert_eq!(
            bytes[..20],
            [
                0x00, 0x08, 0x11, 0x40, b'S', b'Q', 0, 0, 0, 0, 0, 34, // sequence
                0xFF, 0xFE, 0xE0, 0x00, 0, 0, 0, 26, // item
            ]
        );
        // ... and the item's value is swapped by VR.
        assert_eq!(
            bytes[bytes.len() - 10..],
            [0x00, 0x28, 0x00, 0x10, b'U', b'S', 0, 2, 0x02, 0x00]
        );
    }

    #[test]
    fn a_un_sequence_is_little_endian_inside_a_big_endian_stream() {
        // Covers: REQ-ENC-0016, REQ-ENC-0011
        // PS3.5 §6.2.2: the header is in the outer syntax; the items, and what closes them, are
        // Implicit VR Little Endian. The reader closes the frame in the frame's encoding.
        let item = dataset(vec![DataElement::bytes(
            tags::ROWS,
            Vr::Us,
            512_u16.to_le_bytes().to_vec(),
        )]);
        let set = dataset(vec![DataElement::new(
            Tag::new(0x0009, 0x1010),
            Vr::Un,
            Value::Sequence(vec![item]),
        )]);
        let expected: &[u8] = &[
            0x00, 0x09, 0x10, 0x10, b'U', b'N', 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, // big endian
            0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF, // item, undefined
            0x28, 0x00, 0x10, 0x00, 2, 0, 0, 0, 0x00, 0x02, // (0028,0010), implicit, 512
            0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0, // Item Delimitation Item
            0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0, // Sequence Delimitation Item
        ];
        assert_eq!(
            encode(&set, BIG_ENDIAN, UNDEFINED).expect("encodes"),
            expected
        );
        round_trip(&set, BIG_ENDIAN, UNDEFINED);
        round_trip(&set, BIG_ENDIAN, DEFINED);

        // What follows it is back in the outer syntax.
        let mut two = set.clone();
        two.insert(patient_name());
        round_trip(&two, BIG_ENDIAN, UNDEFINED);
    }

    #[test]
    fn big_endian_encapsulated_pixel_data_reads_back() {
        // Covers: REQ-ENC-0016
        // Headers big endian; the table little endian and the fragments as they are, which is
        // what the reader takes them as.
        let data = EncapsulatedPixelData::new(vec![0, 8], [vec![0xAB, 0xCD], vec![0xEF; 4]]);
        let set = dataset(vec![DataElement::encapsulated_pixel_data(data)]);
        let bytes = encode(&set, BIG_ENDIAN, DEFINED).expect("encodes");
        let expected: &[u8] = &[
            0x7F, 0xE0, 0x00, 0x10, b'O', b'B', 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, //
            0xFF, 0xFE, 0xE0, 0x00, 0, 0, 0, 8, 0, 0, 0, 0, 8, 0, 0, 0, // table
            0xFF, 0xFE, 0xE0, 0x00, 0, 0, 0, 2, 0xAB, 0xCD, // fragment
            0xFF, 0xFE, 0xE0, 0x00, 0, 0, 0, 4, 0xEF, 0xEF, 0xEF, 0xEF, // fragment
            0xFF, 0xFE, 0xE0, 0xDD, 0, 0, 0, 0,
        ];
        assert_eq!(bytes, expected);
        round_trip(&set, BIG_ENDIAN, DEFINED);

        // And as a whole file, through the plain writer.
        let file = instance(vec![DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(vec![0], [vec![0xAB, 0xCD]]),
        )]);
        let written = write_file(&file, BIG_ENDIAN, file_options(DEFINED))
            .expect("writes")
            .bytes;
        let read = read_file(&written).expect("re-parses");
        assert_eq!(read.meta.transfer_syntax(), Some(BIG_ENDIAN));
        assert_eq!(read.dataset, file.dataset);
    }

    #[test]
    fn encapsulated_pixel_data_round_trips_as_offset_table_and_fragments() {
        // Covers: REQ-ENC-0008
        let ts = TransferSyntax::from_uid(crate::dictionary::uids::JPEG_BASELINE8_BIT)
            .expect("registered");
        let data = EncapsulatedPixelData::new(vec![0, 8], [vec![0xAB; 4], vec![0xCD; 2]]);
        let set = dataset(vec![DataElement::encapsulated_pixel_data(data)]);

        let bytes = encode(&set, ts, DEFINED).expect("encodes");
        assert_eq!(&bytes[4..6], b"OB");
        assert_eq!(&bytes[8..12], &0xFFFF_FFFF_u32.to_le_bytes(), "undefined");
        assert_eq!(
            &bytes[12..16],
            &[0xFE, 0xFF, 0x00, 0xE0],
            "offset table item"
        );
        assert_eq!(&bytes[16..20], &8_u32.to_le_bytes(), "two 32-bit offsets");
        assert_eq!(
            &bytes[bytes.len() - 8..],
            &[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0],
            "closed by a Sequence Delimitation Item"
        );
        round_trip(&set, ts, DEFINED);
    }

    /// A data set of `depth` nesting levels, each item holding one element and, above the last
    /// level, one more sequence.
    fn nested(depth: usize) -> Dataset<'static> {
        let mut set = dataset(vec![patient_name()]);
        for _ in 0..depth {
            set = dataset(vec![DataElement::sequence(
                tags::REFERENCED_IMAGE_SEQUENCE,
                vec![set],
            )]);
        }
        set
    }

    #[test]
    fn deep_nesting_round_trips() {
        // Covers: REQ-ENC-0013
        let set = nested(24);
        for options in [DEFINED, UNDEFINED] {
            round_trip(&set, EXPLICIT, options);
        }
    }

    /// An arbitrary element value: even-length bytes, so padding does not change it.
    fn value_bytes() -> impl Strategy<Value = Vec<u8>> {
        proptest::collection::vec(any::<u8>(), 0..16).prop_map(|mut v| {
            if v.len() % 2 == 1 {
                v.push(0);
            }
            v
        })
    }

    /// Dictionary tags spanning the short and long length forms and both padding rules. Taking
    /// the VR from the dictionary is what lets a generated element survive an implicit-VR round
    /// trip, which does not write the VR (PS3.5 §7.1.3).
    const LEAF_TAGS: &[Tag] = &[
        tags::SPECIFIC_CHARACTER_SET,     // CS, short form, SPACE-padded
        tags::SOP_CLASS_UID,              // UI, short form, NULL-padded
        tags::STUDY_DATE,                 // DA, short form
        tags::PATIENT_NAME,               // PN, short form
        tags::SLICE_THICKNESS,            // DS, short form
        tags::FRAME_INCREMENT_POINTER,    // AT, short form
        tags::ROWS,                       // US, short form
        tags::COLUMNS,                    // US, short form
        tags::SMALLEST_IMAGE_PIXEL_VALUE, // US or SS, resolved to US
        tags::REAL_WORLD_VALUE_SLOPE,     // FD, short form
        tags::SELECTOR_SV_VALUE,          // SV, long form
        tags::SELECTOR_UV_VALUE,          // UV, long form
        tags::PIXEL_DATA,                 // OW, long form
    ];

    /// An arbitrary non-sequence element drawn from [`LEAF_TAGS`].
    fn leaf_element() -> impl Strategy<Value = DataElement<'static>> {
        (prop::sample::select(LEAF_TAGS), value_bytes()).prop_map(|(tag, value)| {
            let vr = implicit_vr(tag);
            assert!(vr != Vr::Sq && vr != Vr::Un, "{tag} is not a leaf");
            DataElement::bytes(tag, vr, value)
        })
    }

    /// An arbitrary data set, nested up to three sequence levels deep.
    fn arbitrary_dataset() -> impl Strategy<Value = Dataset<'static>> {
        let leaves = proptest::collection::vec(leaf_element(), 0..4).prop_map(dataset);
        leaves.prop_recursive(3, 16, 2, |inner| {
            (
                proptest::collection::vec(leaf_element(), 0..3),
                proptest::collection::vec(inner, 0..3),
            )
                .prop_map(|(elements, items)| {
                    let mut set = dataset(elements);
                    set.insert(DataElement::sequence(
                        tags::REFERENCED_IMAGE_SEQUENCE,
                        items,
                    ));
                    set
                })
        })
    }

    proptest! {
        #[test]
        fn nested_data_sets_round_trip_in_both_forms_and_both_transfer_syntaxes(
            // Covers: REQ-ENC-0013
            set in arbitrary_dataset(),
        ) {
            for ts in [EXPLICIT, IMPLICIT, BIG_ENDIAN] {
                for options in [DEFINED, UNDEFINED] {
                    let mut bytes = Vec::new();
                    encode_dataset(&set, ts, options, &mut bytes).expect("encodes");
                    let decoded = decode_dataset(&bytes, ts, 0).expect("decodes");
                    prop_assert_eq!(&decoded, &set);
                }
            }
        }

        #[test]
        fn the_two_length_forms_agree_on_what_they_mean(
            // Covers: REQ-ENC-0013
            set in arbitrary_dataset(),
        ) {
            // Different bytes, same data set: the length form is a matter of encoding only.
            let defined = {
                let mut out = Vec::new();
                encode_dataset(&set, EXPLICIT, DEFINED, &mut out).expect("encodes");
                out
            };
            let undefined = {
                let mut out = Vec::new();
                encode_dataset(&set, EXPLICIT, UNDEFINED, &mut out).expect("encodes");
                out
            };
            prop_assert_eq!(
                decode_dataset(&defined, EXPLICIT, 0).expect("decodes"),
                decode_dataset(&undefined, EXPLICIT, 0).expect("decodes")
            );
        }
    }

    // --- Part-10 files ---------------------------------------------------------------------

    /// File options that encode the data set as `encoding` says, with the default identity.
    fn file_options(encoding: EncodeOptions) -> WriteOptions {
        WriteOptions::new().with_encoding(encoding)
    }

    const SOP_CLASS: &str = "1.2.840.99.1";
    const SOP_INSTANCE: &str = "1.2.840.99.1.2.3";
    const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;

    /// `set` with the SOP Class and Instance UIDs the File Meta Information copies.
    fn with_sop_uids(mut set: Dataset<'static>) -> Dataset<'static> {
        for (tag, uid) in [
            (tags::SOP_CLASS_UID, SOP_CLASS),
            (tags::SOP_INSTANCE_UID, SOP_INSTANCE),
        ] {
            let mut value = uid.as_bytes().to_vec();
            if value.len() % 2 == 1 {
                value.push(0);
            }
            set.insert(DataElement::bytes(tag, Vr::Ui, value));
        }
        set
    }

    fn instance(elements: Vec<DataElement<'static>>) -> DicomFile<'static> {
        DicomFile::new(FileMeta::default(), with_sop_uids(dataset(elements)))
    }

    /// The value of the File Meta element `tag` of a written file, as read back.
    fn meta_value(file: &DicomFile<'_>, tag: Tag) -> Vec<u8> {
        file.meta
            .elements()
            .get(tag)
            .and_then(DataElement::value_bytes)
            .unwrap_or_else(|| panic!("{tag} present"))
            .to_vec()
    }

    /// `text` padded to even length with `pad`, as it is on the wire (PS3.5 §6.2).
    fn padded(text: &str, pad: u8) -> Vec<u8> {
        let mut value = text.as_bytes().to_vec();
        if value.len() % 2 == 1 {
            value.push(pad);
        }
        value
    }

    #[test]
    fn written_file_has_preamble_magic_and_reads_back() {
        // Covers: REQ-PARSE-0008
        let file = instance(vec![patient_name()]);
        let bytes = write_file(&file, EXPLICIT, file_options(DEFINED))
            .expect("writes")
            .bytes;
        assert_eq!(&bytes[..128], &[0; 128], "zero preamble");
        assert_eq!(&bytes[128..132], b"DICM");

        let read = read_file(&bytes).expect("re-parses");
        assert_eq!(read.dataset, file.dataset);
        assert_eq!(read.meta.transfer_syntax(), Some(EXPLICIT));
    }

    #[test]
    fn file_meta_fields_are_written_as_table_7_1_1_requires() {
        // Covers: REQ-PARSE-0008
        let file = instance(vec![patient_name()]);
        let bytes = write_file(&file, IMPLICIT, file_options(DEFINED))
            .expect("writes")
            .bytes;
        let read = read_file(&bytes).expect("re-parses");

        // (0002,0000) UL, Explicit VR LE: tag, "UL", 2-byte length 4, then the value — the byte
        // count from the end of this element to the first byte of the data set.
        assert_eq!(
            &bytes[132..140],
            &[0x02, 0x00, 0x00, 0x00, b'U', b'L', 4, 0]
        );
        let group_length = u32::from_le_bytes(bytes[140..144].try_into().unwrap()) as usize;
        let mut dataset = Vec::new();
        encode_dataset(&file.dataset, IMPLICIT, DEFINED, &mut dataset).expect("encodes");
        assert_eq!(144 + group_length, bytes.len() - dataset.len());
        assert_eq!(&bytes[144 + group_length..], &dataset[..]);

        assert_eq!(
            meta_value(&read, tags::FILE_META_INFORMATION_VERSION),
            [0x00, 0x01]
        );
        assert_eq!(
            meta_value(&read, tags::MEDIA_STORAGE_SOP_CLASS_UID),
            padded(SOP_CLASS, 0)
        );
        assert_eq!(
            meta_value(&read, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
            padded(SOP_INSTANCE, 0)
        );
        assert_eq!(
            meta_value(&read, tags::TRANSFER_SYNTAX_UID),
            padded(uids::IMPLICIT_VR_LITTLE_ENDIAN, 0)
        );
        assert_eq!(
            meta_value(&read, tags::IMPLEMENTATION_CLASS_UID),
            padded(IMPLEMENTATION_CLASS_UID, 0)
        );
        assert_eq!(
            meta_value(&read, tags::IMPLEMENTATION_VERSION_NAME),
            padded(IMPLEMENTATION_VERSION_NAME, b' ')
        );
        let vrs: Vec<_> = read.meta.elements().iter().map(|e| (e.tag, e.vr)).collect();
        assert_eq!(
            vrs,
            [
                (tags::FILE_META_INFORMATION_VERSION, Vr::Ob),
                (tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui),
                (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::Ui),
                (tags::TRANSFER_SYNTAX_UID, Vr::Ui),
                (tags::IMPLEMENTATION_CLASS_UID, Vr::Ui),
                (tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh),
            ],
            "exactly the required elements, in tag order"
        );
    }

    #[test]
    fn sop_uids_are_copied_without_their_padding_and_padded_again() {
        // Covers: REQ-PARSE-0008
        // A SOP Instance UID space-padded in the data set (wrong for UI, but seen in the wild)
        // is NUL-padded in the File Meta Information.
        let mut file = instance(vec![]);
        file.dataset.insert(DataElement::bytes(
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3 ".to_vec(),
        ));
        let bytes = write_file(&file, EXPLICIT, file_options(DEFINED))
            .expect("writes")
            .bytes;
        let read = read_file(&bytes).expect("re-parses");
        assert_eq!(
            meta_value(&read, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
            b"1.2.3\0"
        );
    }

    #[test]
    fn missing_sop_uids_are_typed_errors() {
        // Covers: REQ-PARSE-0008
        let without = |tag| {
            let mut kept = Dataset::new();
            for element in &with_sop_uids(dataset(vec![patient_name()])) {
                if element.tag != tag {
                    kept.insert(element.clone());
                }
            }
            DicomFile::new(FileMeta::default(), kept)
        };
        assert_eq!(
            write_file(
                &without(tags::SOP_CLASS_UID),
                EXPLICIT,
                file_options(DEFINED)
            ),
            Err(WriteError::MissingSopClassUid)
        );
        assert_eq!(
            write_file(
                &without(tags::SOP_INSTANCE_UID),
                EXPLICIT,
                file_options(DEFINED)
            ),
            Err(WriteError::MissingSopInstanceUid)
        );

        // Present but empty, or only padding: still nothing to copy into a Type 1 element.
        for value in [&b""[..], b"\0\0", b"  "] {
            let mut file = instance(vec![]);
            file.dataset
                .insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, value));
            assert_eq!(
                write_file(&file, EXPLICIT, file_options(DEFINED)),
                Err(WriteError::MissingSopClassUid),
                "{value:?}"
            );
        }

        // Present, but holding items rather than a value.
        let mut file = instance(vec![]);
        file.dataset.insert(DataElement::new(
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            Value::Sequence(vec![]),
        ));
        assert_eq!(
            write_file(&file, EXPLICIT, file_options(DEFINED)),
            Err(WriteError::MissingSopInstanceUid)
        );
    }

    #[test]
    fn computed_meta_replaces_the_input_and_optional_elements_are_kept() {
        // Covers: REQ-PARSE-0008
        let mut meta = Dataset::new();
        for (tag, vr, value) in [
            // Stale values the writer must not trust: a wrong group length, a transfer syntax
            // other than the one written, someone else's implementation identity.
            (
                tags::FILE_META_INFORMATION_GROUP_LENGTH,
                Vr::Ul,
                &[7, 0, 0, 0][..],
            ),
            (
                tags::TRANSFER_SYNTAX_UID,
                Vr::Ui,
                uids::EXPLICIT_VR_BIG_ENDIAN.as_bytes(),
            ),
            (tags::IMPLEMENTATION_CLASS_UID, Vr::Ui, b"1.2.3.4\0"),
            (tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"OTHER 1 "),
            // Optional, and not the writer's to decide.
            (tags::SOURCE_APPLICATION_ENTITY_TITLE, Vr::Ae, b"MODALITY"),
        ] {
            meta.insert(DataElement::bytes(tag, vr, value));
        }
        // Not group 0002 at all, so not File Meta Information.
        meta.insert(patient_name());
        let file = DicomFile::new(FileMeta::new(meta), with_sop_uids(Dataset::new()));

        let bytes = write_file(&file, IMPLICIT, file_options(DEFINED))
            .expect("writes")
            .bytes;
        let read = read_file(&bytes).expect("re-parses");
        assert_eq!(read.meta.transfer_syntax(), Some(IMPLICIT));
        assert_eq!(
            meta_value(&read, tags::IMPLEMENTATION_CLASS_UID),
            padded(IMPLEMENTATION_CLASS_UID, 0)
        );
        assert_eq!(
            meta_value(&read, tags::IMPLEMENTATION_VERSION_NAME),
            padded(IMPLEMENTATION_VERSION_NAME, b' ')
        );
        assert_eq!(
            meta_value(&read, tags::SOURCE_APPLICATION_ENTITY_TITLE),
            b"MODALITY"
        );
        assert!(read.meta.elements().get(tags::PATIENT_NAME).is_none());
        assert!(read.dataset.get(tags::PATIENT_NAME).is_none());
    }

    /// A file whose File Meta Information declares another implementation's identity, as
    /// read from disk: odd-length values already padded, the version name with its trailing
    /// space.
    fn file_from_elsewhere(version_name: Option<&'static [u8]>) -> DicomFile<'static> {
        let mut meta = Dataset::new();
        meta.insert(DataElement::bytes(
            tags::IMPLEMENTATION_CLASS_UID,
            Vr::Ui,
            &b"1.2.3.4\0"[..],
        ));
        if let Some(name) = version_name {
            meta.insert(DataElement::bytes(
                tags::IMPLEMENTATION_VERSION_NAME,
                Vr::Sh,
                name,
            ));
        }
        DicomFile::new(
            FileMeta::new(meta),
            with_sop_uids(dataset(vec![patient_name()])),
        )
    }

    /// The raw bytes of `tag`'s value in a written file's File Meta Information, or `None`.
    fn written_meta(bytes: &[u8], tag: Tag) -> Option<Vec<u8>> {
        let read = read_file(bytes).expect("re-parses");
        read.meta
            .elements()
            .get(tag)
            .and_then(DataElement::value_bytes)
            .map(<[u8]>::to_vec)
    }

    #[test]
    fn a_caller_supplied_identity_is_written() {
        // Covers: REQ-PARSE-0011
        let ours = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1").expect("valid");
        let options = WriteOptions::new().with_implementation(ours);
        for input in [instance(vec![]), file_from_elsewhere(Some(b"OTHER 1 "))] {
            let bytes = write_file(&input, EXPLICIT, options).expect("writes").bytes;
            assert_eq!(
                written_meta(&bytes, tags::IMPLEMENTATION_CLASS_UID),
                Some(padded("1.2.826.0.1.3680043.9.9999", 0))
            );
            assert_eq!(
                written_meta(&bytes, tags::IMPLEMENTATION_VERSION_NAME),
                Some(b"ACME_2.1".to_vec())
            );
        }
    }

    #[test]
    fn the_default_identity_is_the_library_s() {
        // Covers: REQ-PARSE-0011
        assert_eq!(
            WriteOptions::default().implementation,
            Implementation::LIBRARY
        );
        assert_eq!(WriteOptions::default().identity, IdentityPolicy::Stamp);
        let bytes = write_file(
            &file_from_elsewhere(Some(b"OTHER 1 ")),
            EXPLICIT,
            WriteOptions::new(),
        )
        .expect("writes")
        .bytes;
        assert_eq!(
            written_meta(&bytes, tags::IMPLEMENTATION_CLASS_UID),
            Some(padded(IMPLEMENTATION_CLASS_UID, 0))
        );
        assert_eq!(
            written_meta(&bytes, tags::IMPLEMENTATION_VERSION_NAME),
            Some(padded(IMPLEMENTATION_VERSION_NAME, b' '))
        );
    }

    #[test]
    fn preserve_keeps_the_input_identity_byte_for_byte() {
        // Covers: REQ-PARSE-0011
        let preserve = WriteOptions::new().with_identity(IdentityPolicy::Preserve);
        let input = file_from_elsewhere(Some(b"OTHER 1 "));
        let bytes = write_file(&input, EXPLICIT, preserve)
            .expect("writes")
            .bytes;
        assert_eq!(
            written_meta(&bytes, tags::IMPLEMENTATION_CLASS_UID),
            Some(b"1.2.3.4\0".to_vec())
        );
        assert_eq!(
            written_meta(&bytes, tags::IMPLEMENTATION_VERSION_NAME),
            Some(b"OTHER 1 ".to_vec())
        );
        // The whole group re-reads to the input's elements plus what the writer computes.
        let read = read_file(&bytes).expect("re-parses");
        for element in input.meta.elements() {
            assert_eq!(read.meta.elements().get(element.tag), Some(element));
        }
    }

    #[test]
    fn preserve_keeps_an_absent_version_name_absent() {
        // Covers: REQ-PARSE-0011
        // (0002,0013) is Type 3: the input's class UID must not be paired with our name.
        let preserve = WriteOptions::new().with_identity(IdentityPolicy::Preserve);
        let bytes = write_file(&file_from_elsewhere(None), EXPLICIT, preserve)
            .expect("writes")
            .bytes;
        assert_eq!(
            written_meta(&bytes, tags::IMPLEMENTATION_CLASS_UID),
            Some(b"1.2.3.4\0".to_vec())
        );
        assert_eq!(
            written_meta(&bytes, tags::IMPLEMENTATION_VERSION_NAME),
            None
        );
    }

    #[test]
    fn preserve_stamps_a_file_that_declares_no_identity() {
        // Covers: REQ-PARSE-0011
        // A file built in memory has no File Meta Information yet; (0002,0012) is Type 1.
        let ours = Implementation::new("1.2.3.99", "ACME_2.1").expect("valid");
        let options = WriteOptions::new()
            .with_identity(IdentityPolicy::Preserve)
            .with_implementation(ours);
        let bytes = write_file(&instance(vec![]), EXPLICIT, options)
            .expect("writes")
            .bytes;
        assert_eq!(
            written_meta(&bytes, tags::IMPLEMENTATION_CLASS_UID),
            Some(b"1.2.3.99".to_vec())
        );
        assert_eq!(
            written_meta(&bytes, tags::IMPLEMENTATION_VERSION_NAME),
            Some(b"ACME_2.1".to_vec())
        );
    }

    #[test]
    fn preserve_still_computes_the_rest_of_the_group() {
        // Covers: REQ-PARSE-0011, REQ-PARSE-0008
        // The transfer syntax and SOP UIDs follow the file written, whatever the input says.
        let mut input = file_from_elsewhere(Some(b"OTHER 1 "));
        let mut meta = input.meta.elements().clone();
        meta.insert(DataElement::bytes(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            padded(uids::EXPLICIT_VR_LITTLE_ENDIAN, 0),
        ));
        meta.insert(DataElement::bytes(
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            Vr::Ui,
            &b"9.9\0"[..],
        ));
        input.meta = FileMeta::new(meta);
        let preserve = WriteOptions::new().with_identity(IdentityPolicy::Preserve);
        let bytes = write_file(&input, IMPLICIT, preserve)
            .expect("writes")
            .bytes;
        let read = read_file(&bytes).expect("re-parses");
        assert_eq!(read.meta.transfer_syntax(), Some(IMPLICIT));
        assert_eq!(
            meta_value(&read, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
            padded(SOP_INSTANCE, 0)
        );
    }

    #[test]
    fn every_writable_transfer_syntax_round_trips_through_a_file() {
        // Covers: REQ-PARSE-0008
        let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("registered");
        let pixels = EncapsulatedPixelData::new(vec![0], [vec![0xFF, 0xD8, 0xFF, 0xD9]]);
        let sequence = DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset(vec![patient_name()])],
        );
        for (ts, file) in [
            (IMPLICIT, instance(vec![patient_name(), sequence.clone()])),
            (EXPLICIT, instance(vec![patient_name(), sequence.clone()])),
            (DEFLATED, instance(vec![patient_name(), sequence.clone()])),
            (BIG_ENDIAN, instance(vec![patient_name(), sequence.clone()])),
            (
                jpeg,
                instance(vec![
                    sequence.clone(),
                    DataElement::encapsulated_pixel_data(pixels.clone()),
                ]),
            ),
        ] {
            for options in [DEFINED, UNDEFINED] {
                let bytes = write_file(&file, ts, file_options(options))
                    .expect("writes")
                    .bytes;
                let read = read_file(&bytes).unwrap_or_else(|e| panic!("{ts:?}: {e}"));
                assert_eq!(read.meta.transfer_syntax(), Some(ts));
                assert_eq!(read.dataset, file.dataset, "{ts:?}");
            }
        }
    }

    #[test]
    fn deflated_file_carries_the_deflated_explicit_vr_data_set() {
        // Covers: REQ-ENC-0015, REQ-PARSE-0008, REQ-ENC-0010
        // Enough repetition that deflating visibly shrinks it.
        let items = (0..32).map(|_| dataset(vec![patient_name()])).collect();
        let file = instance(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            items,
        )]);
        let deflated = write_file(&file, DEFLATED, file_options(DEFINED))
            .expect("writes")
            .bytes;
        let plain = write_file(&file, EXPLICIT, file_options(DEFINED))
            .expect("writes")
            .bytes;
        assert!(deflated.len() < plain.len());

        // The File Meta Information stays uncompressed: its group reads as plain bytes and names
        // the deflated transfer syntax (PS3.5 Annex A.5).
        let meta_end = 144 + u32::from_le_bytes(deflated[140..144].try_into().unwrap()) as usize;
        let transfer_syntax = padded(DEFLATED.uid(), 0);
        assert!(
            deflated[144..meta_end]
                .windows(transfer_syntax.len())
                .any(|w| w == transfer_syntax),
            "the Transfer Syntax UID is readable in the uncompressed group"
        );

        // Past the File Meta Information, the rest is the deflated Explicit VR LE data set.
        let mut explicit = Vec::new();
        encode_dataset(&file.dataset, EXPLICIT, DEFINED, &mut explicit).expect("encodes");
        assert_eq!(
            crate::encoding::inflate(&deflated[meta_end..], usize::MAX).expect("inflates"),
            explicit
        );
    }

    #[test]
    fn the_deflate_level_changes_the_stream_and_not_the_data_set() {
        // Covers: REQ-ENC-0015
        let items = (0..32).map(|_| dataset(vec![patient_name()])).collect();
        let file = instance(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            items,
        )]);
        let at = |level| {
            let level = DeflateLevel::new(level).expect("in range");
            let options = file_options(DEFINED).with_deflate_level(level);
            write_file(&file, DEFLATED, options).expect("writes").bytes
        };
        let (stored, best) = (at(0), at(9));
        assert!(best.len() < stored.len());
        for bytes in [&stored, &best] {
            assert_eq!(read_file(bytes).expect("reads back").dataset, file.dataset);
        }

        // The default is level 6, what deflated files were always written with, and the level
        // means nothing to the other transfer syntaxes.
        assert_eq!(WriteOptions::new().deflate_level, DeflateLevel::DEFAULT);
        assert_eq!(
            write_file(&file, DEFLATED, file_options(DEFINED))
                .expect("writes")
                .bytes,
            at(6)
        );
        let explicit = |level| {
            let level = DeflateLevel::new(level).expect("in range");
            let options = file_options(DEFINED).with_deflate_level(level);
            write_file(&file, EXPLICIT, options).expect("writes").bytes
        };
        assert_eq!(explicit(0), explicit(9));
    }

    #[test]
    fn a_big_endian_file_has_its_file_meta_little_endian() {
        // Covers: REQ-ENC-0016, REQ-PARSE-0008
        // PS3.10 §7.1: the File Meta Information is Explicit VR Little Endian whatever follows.
        let file = instance(vec![patient_name()]);
        let bytes = write_file(&file, BIG_ENDIAN, file_options(DEFINED))
            .expect("writes")
            .bytes;
        assert_eq!(
            &bytes[132..140],
            &[0x02, 0x00, 0x00, 0x00, b'U', b'L', 4, 0],
        );
        let read = read_file(&bytes).expect("re-parses");
        assert_eq!(read.meta.transfer_syntax(), Some(BIG_ENDIAN));
        assert_eq!(read.dataset, file.dataset);
        let mut body = Vec::new();
        encode_dataset(&file.dataset, BIG_ENDIAN, DEFINED, &mut body).expect("encodes");
        assert!(bytes.ends_with(&body));
        assert_eq!(
            &body[..4],
            &[0x00, 0x08, 0x00, 0x16],
            "SOP Class UID, big endian"
        );
    }

    #[test]
    fn plain_writing_leaves_a_group_length_as_the_model_says() {
        // Covers: REQ-PARSE-0009
        // Recomputing one is a transcode's business: here 7 is what the model says.
        let group_length = Tag::new(0x0010, 0x0000);
        let set = dataset(vec![
            DataElement::bytes(group_length, Vr::Ul, 7_u32.to_le_bytes().to_vec()),
            patient_name(),
        ]);
        for ts in [EXPLICIT, IMPLICIT] {
            let bytes = encode(&set, ts, DEFINED).expect("encodes");
            let read = decode_dataset(&bytes, ts, 0).expect("decodes");
            assert_eq!(
                read.get(group_length).and_then(DataElement::value_bytes),
                Some(&7_u32.to_le_bytes()[..])
            );
        }
    }

    /// `set` with every sequence and item recording a length form, taken from `forms` in turn
    /// (cycling) as the walk goes depth-first; `next` counts the forms used so far.
    fn with_forms(
        set: &Dataset<'static>,
        forms: &[SequenceLength],
        next: &mut usize,
    ) -> Dataset<'static> {
        let mut out = Dataset::new();
        for element in set {
            let element = match &element.value {
                Value::Sequence(items) => {
                    let form = forms[*next % forms.len()];
                    *next += 1;
                    let items = items
                        .iter()
                        .map(|item| {
                            let mut item = with_forms(item, forms, next);
                            item.set_item_length(Some(forms[*next % forms.len()]));
                            *next += 1;
                            item
                        })
                        .collect();
                    DataElement::new(element.tag, element.vr, Value::Sequence(items))
                        .with_sequence_length(Some(form))
                }
                _ => element.clone(),
            };
            out.insert(element);
        }
        out
    }

    const KEEP: EncodeOptions = EncodeOptions::new().with_read_lengths(ReadLengths::Keep);

    #[test]
    fn kept_read_lengths_override_the_uniform_form_and_ignored_ones_do_not() {
        // Covers: REQ-PARSE-0009, REQ-ENC-0013
        let item = {
            let mut item = dataset(vec![patient_name()]);
            item.set_item_length(Some(SequenceLength::Defined));
            item
        };
        let set = dataset(vec![
            DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item])
                .with_sequence_length(Some(SequenceLength::Undefined)),
        ]);
        // Kept: an undefined-length sequence holding a defined-length item, whatever the
        // uniform form says.
        for uniform in [SequenceLength::Defined, SequenceLength::Undefined] {
            let bytes =
                encode(&set, EXPLICIT, KEEP.with_sequence_length(uniform)).expect("encodes");
            assert_eq!(
                &bytes[8..12],
                &0xFFFF_FFFF_u32.to_le_bytes(),
                "sequence undefined"
            );
            assert_eq!(
                &bytes[16..20],
                &16_u32.to_le_bytes(),
                "item defined: the PN element"
            );
            assert!(bytes.ends_with(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]));
            assert!(
                !bytes.windows(4).any(|w| w == [0xFE, 0xFF, 0x0D, 0xE0]),
                "no item delimiter"
            );
        }
        // Ignored (the default): every sequence and item in the uniform form.
        let bytes = encode(&set, EXPLICIT, DEFINED).expect("encodes");
        assert_eq!(&bytes[8..12], &24_u32.to_le_bytes(), "sequence defined");
        // A sequence built in memory records nothing and takes the uniform form either way.
        let built = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset(vec![patient_name()])],
        )]);
        assert_eq!(
            encode(&built, EXPLICIT, KEEP),
            encode(&built, EXPLICIT, DEFINED)
        );
    }

    #[test]
    fn a_defined_length_sequence_counts_its_undefined_length_items() {
        // Covers: REQ-PARSE-0009, REQ-ENC-0013
        let mut item = dataset(vec![patient_name()]);
        item.set_item_length(Some(SequenceLength::Undefined));
        let set = dataset(vec![
            DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item])
                .with_sequence_length(Some(SequenceLength::Defined)),
        ]);
        let bytes = encode(&set, EXPLICIT, KEEP).expect("encodes");
        // Item header (8) + PN element (16) + Item Delimitation Item (8).
        assert_eq!(&bytes[8..12], &32_u32.to_le_bytes());
        assert_eq!(bytes.len(), 12 + 32);
        round_trip(&set, EXPLICIT, KEEP);
    }

    #[test]
    fn a_file_without_a_sop_instance_takes_its_uids_from_the_file_meta() {
        // Covers: REQ-PARSE-0008
        // A DICOMDIR's data set has no SOP Common Module (PS3.3 Annex F).
        let mut meta = Dataset::new();
        meta.insert(DataElement::bytes(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            Vr::Ui,
            padded(uids::MEDIA_STORAGE_DIRECTORY_STORAGE, 0),
        ));
        meta.insert(DataElement::bytes(
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            Vr::Ui,
            padded("1.2.3.99", 0),
        ));
        let directory = dataset(vec![DataElement::bytes(
            tags::FILE_SET_ID,
            Vr::Cs,
            b"DISK1 ".to_vec(),
        )]);
        let file = DicomFile::new(FileMeta::new(meta), directory);
        let bytes = write_file(&file, EXPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        assert_eq!(
            written_meta(&bytes, tags::MEDIA_STORAGE_SOP_CLASS_UID),
            Some(padded(uids::MEDIA_STORAGE_DIRECTORY_STORAGE, 0))
        );
        assert_eq!(
            written_meta(&bytes, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
            Some(padded("1.2.3.99", 0))
        );
        // The data set's own UIDs win where both exist.
        let mut both = instance(vec![]);
        both.meta = file.meta.clone();
        let bytes = write_file(&both, EXPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        assert_eq!(
            written_meta(&bytes, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
            Some(padded(SOP_INSTANCE, 0))
        );
    }

    #[test]
    fn the_preamble_is_zeroed_unless_preserved() {
        // Covers: REQ-PARSE-0009, REQ-PARSE-0008
        let mut preamble = [0; 128];
        preamble[..4].copy_from_slice(b"MZ\x90\0"); // what a PE executable begins with
        let file = instance(vec![patient_name()]).with_preamble(preamble);
        let zeroed = write_file(&file, EXPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        assert_eq!(&zeroed[..128], &[0; 128][..]);
        let kept = write_file(
            &file,
            EXPLICIT,
            WriteOptions::new().with_preamble(PreamblePolicy::Preserve),
        )
        .expect("writes")
        .bytes;
        assert_eq!(&kept[..128], &preamble[..]);
        assert_eq!(read_file(&kept).expect("re-parses").preamble, preamble);
    }

    proptest! {
        #[test]
        fn kept_length_forms_survive_a_write_and_read(
            // Covers: REQ-PARSE-0009
            set in arbitrary_dataset(),
            forms in proptest::collection::vec(
                prop::sample::select(&[SequenceLength::Defined, SequenceLength::Undefined][..]),
                1..8,
            ),
        ) {
            let set = with_forms(&set, &forms, &mut 0);
            for ts in [EXPLICIT, IMPLICIT] {
                let bytes = encode(&set, ts, KEEP).expect("encodes");
                let decoded = decode_dataset(&bytes, ts, 0).expect("decodes");
                // Read back, the forms are the ones written: writing again is byte-identical.
                prop_assert_eq!(&decoded, &set);
                prop_assert_eq!(encode(&decoded, ts, KEEP).expect("encodes"), bytes);
            }
        }
    }

    proptest! {
        #[test]
        fn written_files_read_back_to_the_same_data_set(
            // Covers: REQ-PARSE-0008, REQ-ENC-0015
            set in arbitrary_dataset(),
        ) {
            let file = DicomFile::new(FileMeta::default(), with_sop_uids(set));
            for ts in [EXPLICIT, IMPLICIT, DEFLATED] {
                for options in [DEFINED, UNDEFINED] {
                    let bytes = write_file(&file, ts, file_options(options)).expect("writes").bytes;
                    if ts == DEFLATED {
                        // An odd stream is padded with a NULL byte (PS3.5 Annex A.5).
                        prop_assert_eq!(bytes.len() % 2, 0);
                    }
                    let read = read_file(&bytes).expect("re-parses");
                    prop_assert_eq!(read.meta.transfer_syntax(), Some(ts));
                    prop_assert_eq!(&read.dataset, &file.dataset);
                }
            }
        }
    }

    /// A file with a SOP Class and Instance UID and `element` nested `depth` items deep.
    fn file_holding(element: DataElement<'static>, depth: usize) -> DicomFile<'static> {
        let mut nested = element;
        for _ in 0..depth {
            let mut item = Dataset::new();
            item.insert(nested);
            nested = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]);
        }
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            b"1.2\0\0".to_vec(),
        ));
        set.insert(DataElement::bytes(
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.3\0\0".to_vec(),
        ));
        set.insert(nested);
        DicomFile::new(FileMeta::new(Dataset::new()), set)
    }

    #[test]
    fn a_deferred_value_at_any_depth_is_refused_before_anything_is_written() {
        // Covers: REQ-PARSE-0013
        let range = ByteRange {
            offset: 10,
            length: 4,
        };
        let deferred = DataElement::new(
            tags::LUT_DATA,
            Vr::Ow,
            Value::Deferred(DeferredValue {
                range,
                byte_order: crate::encoding::ByteOrder::LittleEndian,
            }),
        );
        let pixels = DataElement::new(
            tags::PIXEL_DATA,
            Vr::Ob,
            Value::DeferredEncapsulated(DeferredPixelData {
                offset_table: ByteRange::default(),
                fragments: vec![range],
            }),
        );
        for (element, tag) in [(deferred, tags::LUT_DATA), (pixels, tags::PIXEL_DATA)] {
            for depth in [0, 1, 3] {
                let file = file_holding(element.clone(), depth);
                assert_eq!(
                    write_file(&file, EXPLICIT, WriteOptions::new()),
                    Err(WriteError::DeferredValue { tag }),
                    "depth {depth}"
                );
                let mut out = vec![0xAB];
                assert_eq!(
                    encode_dataset(&file.dataset, EXPLICIT, EncodeOptions::new(), &mut out),
                    Err(EncodeError::DeferredValue { tag }),
                    "depth {depth}"
                );
                assert_eq!(out, [0xAB], "nothing written");
            }
        }

        // In the File Meta Information, of a data set with nothing left unread.
        let mut meta = Dataset::new();
        meta.insert(DataElement::new(
            tags::SOURCE_APPLICATION_ENTITY_TITLE,
            Vr::Ae,
            Value::Deferred(DeferredValue {
                range,
                byte_order: crate::encoding::ByteOrder::LittleEndian,
            }),
        ));
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            b"1.2  ".to_vec(),
        ));
        set.insert(DataElement::bytes(
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.3  ".to_vec(),
        ));
        assert_eq!(
            write_file(
                &DicomFile::new(FileMeta::new(meta), set),
                EXPLICIT,
                WriteOptions::new()
            ),
            Err(WriteError::DeferredValue {
                tag: tags::SOURCE_APPLICATION_ENTITY_TITLE
            })
        );
    }

    /// What is reserved is enough, whatever the header, delimiter and padding of each part.
    #[test]
    fn a_data_set_takes_no_more_than_is_reserved() {
        let mut dataset = Dataset::new();
        for _ in 0..3 {
            let mut item = Dataset::new();
            item.insert(DataElement::bytes(tags::ICC_PROFILE, Vr::Ob, vec![1]));
            let inner =
                DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![Dataset::new()]);
            item.insert(inner);
            let items = dataset.get(tags::SOURCE_IMAGE_SEQUENCE);
            let items = items.and_then(DataElement::items).unwrap_or_default();
            let items = [items, &[item]].concat();
            dataset.insert(DataElement::sequence(tags::SOURCE_IMAGE_SEQUENCE, items));
        }
        let fragments = vec![vec![1_u8]; 9];
        let pixels = EncapsulatedPixelData::new((0..9).map(|n| 10 * n).collect(), fragments);
        let mut compressed = dataset.clone();
        compressed.insert(DataElement::encapsulated_pixel_data(pixels));

        let rle = TransferSyntax::Encapsulated {
            uid: uids::RLE_LOSSLESS,
        };
        for length in [SequenceLength::Defined, SequenceLength::Undefined] {
            let options = EncodeOptions::new().with_sequence_length(length);
            for (dataset, syntax) in [
                (&dataset, EXPLICIT),
                (&dataset, TransferSyntax::ImplicitVrLittleEndian),
                (&compressed, rle),
            ] {
                let mut written = Vec::new();
                encode_dataset(dataset, syntax, options, &mut written).unwrap();
                let most = most_encoded_len(dataset);
                assert!(written.len() as u64 <= most, "{syntax:?}, {length:?}");
            }
        }
    }
}
