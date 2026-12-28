//! Minimal-change editing of a Part-10 file, or of a bare data set without the Part-10 header:
//! replacing, removing and inserting data elements without re-encoding anything else
//! (REQ-PARSE-0014; PS3.5 §7.1, §7.2, §7.5; PS3.10 §7.1).
//!
//! [`edit_file`] works on the bytes, not on the object model: a lenient pass of the token reader
//! finds where each element, item and length field is, and the output is the input with the
//! edited spans replaced and the length fields enclosing them adjusted by the change in size.
//! A bare data set ([`ReadOptions::allow_raw`]) is recognized as the reader recognizes it, its
//! transfer syntax inferred from its first elements or given by [`EditOptions::transfer_syntax`].
//! A Part-10 file whose File Meta Information is damaged — its Group Length wrong or missing, the
//! group in Implicit VR — is edited as far as the end of the group can be found (REQ-DEID-0005).

use std::cmp::Reverse;
use std::collections::BTreeMap;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::encoding::{
    ByteOrder, DecodeError, DeflateLevel, EncodeError, EncodeOptions, Length, RawElement,
    ReadLengths, SequenceLength, TransferSyntax, encode_element, inflate, swap_words,
    uses_long_length_form,
};
use crate::object::{DataElement, Dataset, FileMeta, Value};

use crate::parser::error::{EncodingPart, ParseError, TokenError};
use crate::parser::source::{SliceSource, Source};
use crate::parser::token::{self, Token, Tokens};
use crate::parser::us_or_ss::is_us_or_ss;
use crate::parser::writer::{
    IllegalReason, WriteWarning, WriteWarningKind, Written, append_deflated, encode_dataset_at,
};
use crate::parser::{
    Format, MAGIC_END, META_START, PREAMBLE_LEN, PathStep, ReadOptions, TagPath, meta, raw,
    recognize,
};

mod view;

pub use view::{EditView, read_for_edit};

/// The bytes of a length field enclosing a change: of a sequence, an item, or a Group Length's
/// value. Every one is four bytes wide (PS3.5 §7.1.2, §7.5, Table 7.5-3).
const LENGTH_FIELD: usize = 4;
/// The largest value a 4-byte length field may hold; `0xFFFFFFFF` means undefined (PS3.5 §7.1.1).
const MAX_DEFINED_LENGTH: i64 = 0xFFFF_FFFE;
/// The size of an Item Delimitation Item or Sequence Delimitation Item: tag and a zero length
/// (PS3.5 §7.5, Table 7.5-3).
const DELIMITER_LEN: u64 = 8;
/// The group of the File Meta Information (PS3.10 §7.1).
const META_GROUP: u16 = 0x0002;

/// One change for [`edit_file`]: replace, remove or insert a data element, in the main data set
/// or in the File Meta Information.
///
/// A path names the element, or for an insertion the data set, as [`TagPath`] writes it:
/// `(0008,1140)[1].(0008,1155)` is Referenced SOP Instance UID (0008,1155) in the second item of
/// Referenced Image Sequence (0008,1140). Items count from zero. The empty path is the top-level
/// data set.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::DataElement;
/// use dcmkit::parser::{Edit, TagPath};
///
/// let name = TagPath::element(tags::PATIENT_NAME);
/// let anonymous = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"ANONYMOUS"[..]);
/// let edits = [
///     Edit::replace(name, anonymous),
///     Edit::remove(TagPath::element(tags::PATIENT_BIRTH_DATE)),
///     Edit::insert(
///         TagPath::default(),
///         DataElement::bytes(tags::PATIENT_IDENTITY_REMOVED, Vr::Cs, &b"YES "[..]),
///     ),
/// ];
/// assert_eq!(edits.len(), 3);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit<'a> {
    part: Part,
    path: TagPath,
    operation: Operation<'a>,
}

/// Which element stream of the file an edit applies to, in file order: the File Meta
/// Information ends where the data set starts, so at that offset the meta comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Meta,
    Dataset,
}

/// What an edit does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Operation<'a> {
    Replace(DataElement<'a>),
    Remove,
    Insert(DataElement<'a>),
}

impl<'a> Edit<'a> {
    /// Replaces the value of the element at `path`, which ends in `element`'s tag, in the main
    /// data set.
    ///
    /// The element's header stays as it is — tag, VR and the width of its length field — and only
    /// its length and value are written anew, where `element.vr` is the VR the element was read
    /// with (for Implicit VR, the one the dictionary gives, [`implicit_vr`]). A value equal to the
    /// one read leaves the element's bytes as they are; any other is encoded as the writer
    /// encodes it, padded to even length (PS3.5 §6.2, §7.1). Under Explicit VR, a plain value
    /// may come with another VR: the element is then written anew whole, its header included,
    /// with the length field of that VR (PS3.5 §7.1.2), such as a UID read as CS rewritten as
    /// UI. Under Implicit VR, whose header holds no VR, another VR is refused with
    /// [`EditError::VrMismatch`], as it is for a sequence or encapsulated Pixel Data, and for a
    /// replacement of VR SQ, whose value is items, not bytes. A sequence can be replaced by
    /// another (an empty one, say), and encapsulated Pixel Data by other fragments; the length
    /// form of the element is kept.
    ///
    /// Under Implicit VR, an element the dictionary gives as `US or SS` takes a replacement of
    /// either VR: the bytes are the same, and the element reads back with the one that the edited
    /// data set selects (REQ-PARSE-0019).
    ///
    /// [`implicit_vr`]: crate::encoding::implicit_vr
    #[must_use]
    pub const fn replace(path: TagPath, element: DataElement<'a>) -> Self {
        Self::new(Part::Dataset, path, Operation::Replace(element))
    }

    /// Removes the element at `path` from the main data set, with its whole value: the items of a
    /// sequence, the fragments of encapsulated Pixel Data.
    #[must_use]
    pub const fn remove(path: TagPath) -> Self {
        Self::new(Part::Dataset, path, Operation::Remove)
    }

    /// Inserts `element` into the data set at `path` of the main data set: the empty path for
    /// the top level, a path ending in an item for a nested data set.
    ///
    /// The element goes before the first element whose tag is greater, or at the end of the data
    /// set if there is none (PS3.5 §7.1), encoded as the writer encodes it in the data set's
    /// transfer syntax. An element with the same tag must not be there already, and none of group
    /// 0002, which belongs to the File Meta Information alone (PS3.10 §7.1): that is refused
    /// with [`EditError::InvalidPath`].
    #[must_use]
    pub const fn insert(path: TagPath, element: DataElement<'a>) -> Self {
        Self::new(Part::Dataset, path, Operation::Insert(element))
    }

    /// [`replace`](Self::replace) in the File Meta Information (PS3.10 §7.1).
    #[must_use]
    pub const fn replace_meta(path: TagPath, element: DataElement<'a>) -> Self {
        Self::new(Part::Meta, path, Operation::Replace(element))
    }

    /// [`remove`](Self::remove) in the File Meta Information (PS3.10 §7.1).
    #[must_use]
    pub const fn remove_meta(path: TagPath) -> Self {
        Self::new(Part::Meta, path, Operation::Remove)
    }

    /// [`insert`](Self::insert) into the File Meta Information (PS3.10 §7.1). Only an element of
    /// group 0002 goes there: any other is refused with [`EditError::InvalidPath`].
    #[must_use]
    pub const fn insert_meta(path: TagPath, element: DataElement<'a>) -> Self {
        Self::new(Part::Meta, path, Operation::Insert(element))
    }

    const fn new(part: Part, path: TagPath, operation: Operation<'a>) -> Self {
        Self {
            part,
            path,
            operation,
        }
    }

    /// The path the edit names: the element replaced or removed, or the data set inserted into.
    #[must_use]
    pub const fn path(&self) -> &TagPath {
        &self.path
    }

    /// Whether the edit applies to the File Meta Information rather than the main data set.
    #[must_use]
    pub const fn is_meta(&self) -> bool {
        matches!(self.part, Part::Meta)
    }
}

/// Why [`edit_file`] refused its edits. Nothing is written when it fails: an edit that cannot
/// keep every byte outside it as it was is refused as a whole, with the path of the edit.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EditError {
    /// The path names no element, item, or data set the file has; for an edit of the File Meta
    /// Information of a bare data set, also that it begins with no group-0002 elements to edit.
    #[error("no element at {path}")]
    NotFound {
        /// The edit's path.
        path: TagPath,
    },

    /// An element with the tag inserted is already in the data set.
    #[error("{tag} is already present in the data set at '{path}'")]
    AlreadyPresent {
        /// The path of the data set inserted into.
        path: TagPath,
        /// The tag inserted.
        tag: Tag,
    },

    /// The replacement's VR is not the one the element was read with, and the header cannot
    /// take another: under Implicit VR (US and SS aside, where the dictionary gives both), for a
    /// sequence or encapsulated Pixel Data, or for a
    /// replacement of VR SQ holding bytes.
    #[error("{path} was read with VR {read}, the replacement has VR {given}")]
    VrMismatch {
        /// The edit's path.
        path: TagPath,
        /// The VR read: the header's, or under Implicit VR the one the reader assigns.
        read: Vr,
        /// The replacement's VR.
        given: Vr,
    },

    /// The replacement is not the kind of value the element holds, which its header keeps: a
    /// sequence for a plain value or the other way round, encapsulated Pixel Data for native, or
    /// items for a UN of defined length, which has no items (PS3.5 §6.2.2, Annex A.4).
    #[error("{path} cannot hold the replacement's kind of value under the header it has")]
    ValueKindMismatch {
        /// The edit's path.
        path: TagPath,
    },

    /// Two edits name the same element, or one lies inside an element another replaces or
    /// removes, or two insert the same tag into the same data set.
    #[error("the edit at {path} conflicts with another edit")]
    Conflicting {
        /// The path of the later of the two edits.
        path: TagPath,
    },

    /// The new value does not fit the element's length field: more than 65534 bytes under a VR
    /// of the short form (PS3.5 §7.1.2), or more than a 4-byte field can express.
    #[error("the value for {path} is too long for its length field")]
    ValueTooLong {
        /// The edit's path.
        path: TagPath,
    },

    /// The writer cannot encode the new element, for a reason other than its length.
    #[error("cannot encode the element for {path}: {source}")]
    Unencodable {
        /// The edit's path.
        path: TagPath,
        /// What the encoder refused.
        source: EncodeError,
    },

    /// A length field enclosing the edit — of a sequence, an item, or a Group Length — would
    /// leave the range `0..=0xFFFFFFFE` adjusted by the change in size.
    #[error("the edit at {path} takes the length field at byte offset {offset} out of range")]
    LengthOverflow {
        /// The edit's path.
        path: TagPath,
        /// Where the length field is.
        offset: u64,
    },

    /// A Group Length (gggg,0000) of a group the edit changes is not a 4-byte UL, so it cannot be
    /// adjusted by the change in size (PS3.5 §7.2).
    #[error("the Group Length at byte offset {offset}, which {path} changes, is not a 4-byte UL")]
    UnreadableGroupLength {
        /// The edit's path.
        path: TagPath,
        /// Where the Group Length element starts.
        offset: u64,
    },

    /// The element, or the place an insertion goes, lies past the defect where the input stops
    /// being readable: its bytes are copied as they are, and cannot be edited.
    #[error("{path} lies past the defect at byte offset {offset}")]
    BeyondDefect {
        /// The edit's path.
        path: TagPath,
        /// Where the defect is: in the file, or for a deflated data set in the inflated stream.
        offset: u64,
    },

    /// The path goes through an element that holds no items: a plain value, such as a UN of
    /// defined length, or encapsulated Pixel Data, whose items are fragments.
    #[error("{path} goes through an element that has no items")]
    NotAnItem {
        /// The edit's path.
        path: TagPath,
    },

    /// The path is not of the form the edit needs: every step going into an item but, for a
    /// replacement or removal, the last, which names the element — the replacement's own tag;
    /// for an insertion, every step going into an item, or none. Also an insertion into the File
    /// Meta Information of an element outside group 0002, or into the main data set of one inside
    /// it.
    #[error("'{path}' is not a path the edit can take")]
    InvalidPath {
        /// The edit's path.
        path: TagPath,
    },

    /// The edit would change File Meta Information Group Length (0002,0000) or Transfer Syntax
    /// UID (0002,0010), which say how the rest of the file is encoded: an edit changes no
    /// encoding (PS3.10 §7.1).
    #[error("{path} describes the file's encoding and cannot be edited")]
    ProtectedElement {
        /// The edit's path.
        path: TagPath,
    },

    /// The edits of a bare data set ([`ReadOptions::allow_raw`]) would leave output from which
    /// the reader infers another encoding than from the input (PS3.5 §7; PS3.10 §7.1;
    /// REQ-PARSE-0007, REQ-PARSE-0014): read back, it would not be the data set edited.
    ///
    /// Nothing declares the encoding of a bare data set: the reader infers it from its first
    /// elements, up to eight of them, as [`read_file_with`](crate::parser::read_file_with) does. An
    /// edit among them — an insertion, a removal, or a replacement that changes a value's length —
    /// can make them read as well in another encoding, in none, or in another one only. The output
    /// is therefore laid out again as the input was, and each part whose encoding is inferred is
    /// compared:
    ///
    /// - the first elements, at offset 0: the leading group-0002 elements where there are some,
    ///   else the data set's own. Where the input inferred an encoding for them, the output must
    ///   infer the same. Giving the transfer syntax ([`EditOptions::transfer_syntax`]) does not
    ///   exempt them where they infer one; where they infer none and it is given, the output may
    ///   infer none or the one given, never another. The output must also be laid out as the input
    ///   was: a bare data set still, not a Part-10 file, led by group-0002 elements only if the
    ///   input was, and those ending where the edit put their end; else the encoding of the first
    ///   part counts as changed.
    /// - the data set after leading group-0002 elements, at the offset where it starts, where its
    ///   encoding is inferred: where they name no transfer syntax and none is given. Its output
    ///   must be read in the encoding inferred for the input's.
    ///
    /// A Part-10 file declares its transfer syntax, and never fails so; nor does a deflated data
    /// set (PS3.5 Annex A.5), whose encoding is named or given, never inferred: only what comes
    /// before it is compared.
    #[error(
        "the edit changes the encoding the reader infers for the {part} at byte offset \
         {offset}: {was:?} before, {now:?} after"
    )]
    EncodingChanged {
        /// Where the part starts in the input: 0 for the first elements, else where the data set
        /// after leading group-0002 elements starts.
        offset: u64,
        /// Which part it is: [`EncodingPart::MetaGroup`] for first elements that are leading
        /// group-0002 elements, else [`EncodingPart::Dataset`], at offset 0 for a data set no
        /// such elements lead, else where they end.
        part: EncodingPart,
        /// The encoding the reader infers for the part of the input; `None` for first elements
        /// that infer none, whose transfer syntax is given.
        was: Option<TransferSyntax>,
        /// The encoding the reader would infer for it from the output, or for the data set the
        /// one its group-0002 elements now name; `None` if it would infer none, or the output is
        /// no longer laid out as the input was (see above).
        now: Option<TransferSyntax>,
    },

    /// The input is not a Part-10 file whose File Meta Information reads to its end, as
    /// [`edit_file`] finds it, and whose transfer syntax is named or given, nor, with
    /// [`ReadOptions::allow_raw`], a bare data set whose transfer syntax is inferred or given and
    /// whose leading group-0002 elements, if any, read; or its deflated data set does not inflate
    /// within [`Limits::max_inflated_len`](crate::parser::Limits::max_inflated_len). A Part-10 file
    /// whose File Meta Information names a transfer syntax the library does not support, or names
    /// none and is given none, is [`ParseError::UnsupportedTransferSyntax`]. Without `allow_raw`,
    /// input lacking the File Preamble and `DICM` magic is [`ParseError::MissingMagic`] or
    /// [`ParseError::Truncated`]; with it, a bare data set whose encoding does not infer, and is
    /// not given, is [`ParseError::UnrecognizedEncoding`], as
    /// [`read_file_with`](crate::parser::read_file_with) fails on it.
    #[error(transparent)]
    Read(#[from] ParseError),
}

/// Applies `edits` to the Part-10 file `bytes`, changing nothing else (REQ-PARSE-0014).
///
/// The output is the input with the bytes of each edited element replaced, removed, or inserted,
/// and every length field enclosing an edit adjusted by the change in size: the length of each
/// enclosing sequence and item that has a defined one, and the Group Length (gggg,0000) of the
/// group concerned in each enclosing data set if there is one — (0002,0000) for an edit of the
/// File Meta Information (PS3.5 §7.2, §7.5; PS3.10 §7.1). Lengths are adjusted, never recomputed:
/// a wrong one stays exactly as wrong. Undefined lengths stay undefined, and no Group Length is
/// created. Everything else is copied, so departures from the encoding rules elsewhere — odd
/// value lengths, unexpected VRs — come out as they went in, and with no edits the output is the
/// input. Edits must name distinct elements; those that share an enclosing sequence or item add
/// up in its length.
///
/// An edit of a Group Length element itself is the caller's to get right: it is written as
/// given, and not adjusted for other edits in its group.
///
/// The data set is read as the lenient read reads it ([`ReadOptions::strict`] does not apply),
/// and as far as it is readable: where the token stream stops at a defect — a truncation, a
/// length past the end of the input — the bytes from there on are copied as they are. An edit
/// before the defect is applied, with the length fields enclosing it adjusted, whether or not the
/// sequence or item they belong to ends before the defect; an edit past it is refused with
/// [`EditError::BeyondDefect`].
///
/// A deflated data set (PS3.5 Annex A.5) is inflated, as far as
/// [`Limits::max_inflated_len`](crate::parser::Limits::max_inflated_len) of `options` allows,
/// edited, and deflated again: the inflated stream is what is kept byte for byte, while the
/// compressed bytes are the compressor's, with a NULL byte after a stream of odd length as
/// [`write_file`](crate::parser::write_file) writes it. Without edits of the data set, its
/// compressed bytes are copied as they are, with or without such a pad. Offsets in errors about a
/// deflated data set are positions in the inflated stream. A deflated stream that does not inflate
/// — corrupt, cut short, or past the limit — is refused as a whole with [`EditError::Read`] rather
/// than edited up to a defect: once anything in it changes, none of its compressed bytes can be
/// kept.
///
/// The File Preamble, and any part of the File Meta Information not edited, are copied as they
/// are.
///
/// Elements a stored data set shall not hold ([`IllegalReason`]) — of group 0002, of the command
/// group 0000, of the groups 0001, 0003, 0005, 0007 and FFFF (PS3.10 §7.1; PS3.5 §7.1, §7.5.1) —
/// are kept where no edit removes them, as everything is kept: each left in the data set of the
/// output, at any depth, is reported as [`WriteWarningKind::Kept`] in [`Written::warnings`], with
/// its path in the output, as far as the data set reads leniently; a deflated data set without
/// edits that does not inflate within
/// [`Limits::max_inflated_len`](crate::parser::Limits::max_inflated_len), copied unseen, has none
/// reported. An element inside one is not reported on its own.
/// [`write_file`](crate::parser::write_file) leaves them out by default.
///
/// The File Meta Information is group 0002 in Explicit VR Little Endian, its Group Length
/// (0002,0000) first, counting the bytes of the group after its own value (PS3.10 §7.1,
/// Table 7.1-1); the data set starts where that says the group ends. A File Meta Information
/// that departs from this is edited all the same, as far as its end can be found, so that a
/// damaged file can be de-identified rather than repaired (REQ-DEID-0005): where its Group Length
/// is missing or not the first element, or the elements after it do not read in Explicit VR Little
/// Endian exactly up to where it says the group ends (a wrong value; a group in Implicit VR), the
/// group ends at the first element of another group — read from its start in Explicit VR Little
/// Endian, or in Implicit VR Little Endian if the first element does not read as Explicit VR.
/// That is where the reader finds its end too (REQ-PARSE-0017). Its defects are kept: a wrong
/// Group Length is adjusted by the change in size like any other, and stays exactly as wrong; a
/// missing one is not created; an element inserted into one in Implicit VR is encoded in Implicit
/// VR. A group-0002 element that does not read in the encoding found, or runs past the end of the
/// input, is refused with [`EditError::Read`], as is a group that runs to the end of the input
/// though its Group Length says it goes on, and a File Meta Information that names a transfer
/// syntax the library does not support. One that names none, or names it with an empty value, is
/// refused with [`ParseError::UnsupportedTransferSyntax`] unless [`edit_file_with`] gives it
/// ([`EditOptions::transfer_syntax`]). The end of a damaged File Meta Information before a
/// deflated data set is where its group-0002 elements stop, which the compressed bytes can mislead
/// where they happen to begin as a group-0002 tag would.
///
/// With [`ReadOptions::allow_raw`], input without the File Preamble and `DICM` magic is edited as
/// a bare data set (PS3.5 §7; PS3.10 §7.1), with the same guarantees, recognized as
/// [`read_file_with`](crate::parser::read_file_with) recognizes it: its encoding is inferred from
/// its first elements, and must be Implicit VR Little Endian, Explicit VR Little Endian or Explicit
/// VR Big Endian, exactly one of them, or the input is refused with
/// [`ParseError::UnrecognizedEncoding`]. Leading group-0002 elements, as some such files have, are
/// its File Meta Information, which the `*_meta` edits edit; without them those edits are refused
/// with [`EditError::NotFound`]. It ends, and is encoded, as a Part-10 file's does, damaged or not
/// (above), and only where no end is found so, at the first element of another group, in the
/// encoding inferred for them. The data set after them is in the transfer syntax their Transfer
/// Syntax UID (0002,0010) names, else in the one inferred from its own first elements, as the
/// reader reads it. [`edit_file_with`] can give the transfer syntax where nothing names it
/// ([`EditOptions::transfer_syntax`]). An edit of the first elements can change what the reader
/// infers from them, so the output is laid out again as the input was: where the reader would infer
/// another encoding for its first elements, or for the data set after leading group-0002 elements
/// where that is inferred, than for the input's — or, where the input's infer none and the transfer
/// syntax is given, one other than the given — the edit is refused with
/// [`EditError::EncodingChanged`] (REQ-PARSE-0007). Input with the `DICM` magic is a Part-10 file
/// either way, and edited as one.
///
/// An edited deflated data set is compressed at [`DeflateLevel::DEFAULT`];
/// [`edit_file_with`] takes the level.
///
/// # Errors
/// An [`EditError`] naming the first edit that cannot be applied as asked, or
/// [`EditError::Read`] if the input is not a Part-10 file readable up to its data set, as above,
/// nor with [`ReadOptions::allow_raw`] a bare data set whose encoding is recognized; for a bare
/// data set, [`EditError::EncodingChanged`] if the output would not infer as the input does.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
/// use dcmkit::parser::{
///     Edit, ReadOptions, TagPath, WriteOptions, edit_file, read_file, write_file,
/// };
///
/// let mut dataset = Dataset::new();
/// dataset.insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, &b"1.2.3\0"[..]));
/// dataset.insert(DataElement::bytes(tags::SOP_INSTANCE_UID, Vr::Ui, &b"1.2.3.4\0"[..]));
/// dataset.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"DOE^JOHN"[..]));
/// let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset);
/// let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
///
/// let name = TagPath::element(tags::PATIENT_NAME);
/// let edit = Edit::replace(name, DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"ANON"[..]));
/// let edited = edit_file(&bytes, &[edit], &ReadOptions::new())?.bytes;
///
/// assert_eq!(edited.len(), bytes.len() - 4);
/// let read = read_file(&edited)?;
/// let value = read.dataset.get(tags::PATIENT_NAME).and_then(DataElement::value_bytes);
/// assert_eq!(value, Some(&b"ANON"[..]));
/// assert_eq!(edit_file(&bytes, &[], &ReadOptions::new())?.bytes, bytes, "nothing to change");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn edit_file(
    bytes: &[u8],
    edits: &[Edit<'_>],
    options: &ReadOptions,
) -> Result<Written, EditError> {
    edit_file_with(bytes, edits, options, &EditOptions::new())
}

/// How [`edit_file_with`] reads a bare data set and writes what it changes.
///
/// # Examples
/// ```
/// use dcmkit::encoding::{DeflateLevel, TransferSyntax};
/// use dcmkit::parser::EditOptions;
///
/// let options = EditOptions::new().with_deflate_level(DeflateLevel::BEST);
/// assert_eq!(options.deflate_level, DeflateLevel::BEST);
/// assert_eq!(EditOptions::default().deflate_level, DeflateLevel::DEFAULT);
///
/// let implicit = TransferSyntax::ImplicitVrLittleEndian;
/// let options = EditOptions::new().with_transfer_syntax(implicit);
/// assert_eq!(options.transfer_syntax, Some(implicit));
/// assert_eq!(EditOptions::default().transfer_syntax, None, "inferred");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditOptions {
    /// How hard an edited deflated data set is compressed again (PS3.5 Annex A.5); ignored for
    /// every other transfer syntax, and when no edit is of the data set, as its compressed bytes
    /// are then copied as they are. Any level reads back to the same data set. Default:
    /// [`DeflateLevel::DEFAULT`], 6.
    pub deflate_level: DeflateLevel,
    /// The transfer syntax of a bare data set ([`ReadOptions::allow_raw`]) where nothing in the
    /// input names one: the data set is taken to be in it, even where its first elements read as
    /// well in another encoding, or in none. Default: `None`, the encoding is inferred from the
    /// first elements as [`read_file_with`](crate::parser::read_file_with) infers it.
    ///
    /// Of a Part-10 file, with or without `allow_raw`, it is the transfer syntax of the data set
    /// where the File Meta Information names none: it has no Transfer Syntax UID (0002,0010),
    /// which it must have (PS3.10 §7.1, Table 7.1-1), or one with an empty value. Without it such
    /// a file is refused with [`ParseError::UnsupportedTransferSyntax`]. It is ignored for a
    /// Part-10 file whose File Meta Information names a transfer syntax, supported or not.
    ///
    /// Leading group-0002 elements are still read in the encoding inferred for them, if one is,
    /// and the data set after them is in the transfer syntax their Transfer Syntax UID
    /// (0002,0010) names, if it names one: this one is used where it names none, and where the
    /// first elements infer no encoding, for them too. A deflated one (PS3.5 Annex A.5) has the
    /// whole data set after any such elements inflated, as far as
    /// [`Limits::max_inflated_len`](crate::parser::Limits::max_inflated_len) allows, edited, and
    /// deflated again at [`deflate_level`](Self::deflate_level), a bare one or the data set of a
    /// Part-10 file alike.
    ///
    /// Giving it does not exempt the edit of a bare data set from the check that the reader
    /// infers from the output what it infers from the input ([`EditError::EncodingChanged`]):
    /// first elements that infer an encoding must still infer it, and those that infer none may
    /// come to infer this one, never another. The data set after leading group-0002 elements
    /// that name none is in this one, and not compared.
    pub transfer_syntax: Option<TransferSyntax>,
}

impl EditOptions {
    /// The defaults, usable in a `const` context: an edited deflated data set is compressed at
    /// [`DeflateLevel::DEFAULT`], as [`edit_file`] compresses it, and the transfer syntax of a
    /// bare data set is inferred.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            deflate_level: DeflateLevel::DEFAULT,
            transfer_syntax: None,
        }
    }

    /// These options compressing an edited deflated data set at `deflate_level`.
    #[must_use]
    pub const fn with_deflate_level(mut self, deflate_level: DeflateLevel) -> Self {
        self.deflate_level = deflate_level;
        self
    }

    /// These options taking a data set whose transfer syntax nothing names to be in
    /// `transfer_syntax`: a bare one, or that of a Part-10 file whose File Meta Information names
    /// none (see [`transfer_syntax`](Self::transfer_syntax)).
    #[must_use]
    pub const fn with_transfer_syntax(mut self, transfer_syntax: TransferSyntax) -> Self {
        self.transfer_syntax = Some(transfer_syntax);
        self
    }
}

impl Default for EditOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// Applies `edits` to the Part-10 file or bare data set `bytes` as [`edit_file`] does, reading a
/// bare data set and writing what it changes as `options` says (REQ-PARSE-0014).
///
/// `read` is to reading what `options` of [`edit_file`] is: its
/// [`Limits::max_inflated_len`](crate::parser::Limits::max_inflated_len) bounds the inflated data
/// set, and its [`allow_raw`](ReadOptions::allow_raw) has a bare data set edited; its
/// [`transfer_syntax`](ReadOptions::transfer_syntax) does not apply to the edit, whose own is
/// [`EditOptions::transfer_syntax`]. An edited deflated data set (PS3.5 Annex A.5) is compressed
/// again at [`EditOptions::deflate_level`], with a NULL byte after a stream of odd length; with no
/// edit of the data set its compressed bytes are copied as they are, whatever the level. A bare
/// data set whose transfer syntax nothing in it names is taken to be in
/// [`EditOptions::transfer_syntax`] if that is given, instead of the one inferred; so is the data
/// set of a Part-10 file whose File Meta Information names none, instead of being refused. With
/// [`EditOptions::new`] the output is [`edit_file`]'s, byte for byte. The edit of a bare data set
/// is refused with [`EditError::EncodingChanged`] where the reader would infer another encoding
/// from the output than from the input, given transfer syntax or not, as [`edit_file`] says.
///
/// # Errors
/// As [`edit_file`]: an [`EditError`] naming the first edit that cannot be applied as asked, or
/// [`EditError::Read`] if the input is not a Part-10 file readable up to its data set, as
/// [`edit_file`] reads it, its transfer syntax named or given, nor with
/// [`ReadOptions::allow_raw`] a bare data set whose encoding is given or recognized.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::{DeflateLevel, EncodeOptions, TransferSyntax};
/// use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
/// use dcmkit::parser::{
///     Edit, EditError, EditOptions, ParseError, ReadOptions, TagPath, WriteOptions,
///     edit_file_with, encode_dataset, read_file, write_file,
/// };
///
/// let mut dataset = Dataset::new();
/// dataset.insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, &b"1.2.3\0"[..]));
/// dataset.insert(DataElement::bytes(tags::SOP_INSTANCE_UID, Vr::Ui, &b"1.2.3.4\0"[..]));
/// dataset.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"DOE^JOHN"[..]));
/// let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset);
/// let deflated = TransferSyntax::DeflatedExplicitVrLittleEndian;
/// let bytes = write_file(&file, deflated, WriteOptions::new())?.bytes;
///
/// let name = TagPath::element(tags::PATIENT_NAME);
/// let edit = Edit::replace(name, DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"ANON"[..]));
/// let stored = EditOptions::new().with_deflate_level(DeflateLevel::NONE);
/// let edited = edit_file_with(&bytes, &[edit], &ReadOptions::new(), &stored)?.bytes;
///
/// let read = read_file(&edited)?;
/// let value = read.dataset.get(tags::PATIENT_NAME).and_then(DataElement::value_bytes);
/// assert_eq!(value, Some(&b"ANON"[..]));
///
/// // A bare data set of two empty values, which read as well byte-swapped: its encoding does
/// // not infer, and is given.
/// let mut bare = Dataset::new();
/// bare.insert(DataElement::bytes(tags::STUDY_DATE, Vr::Da, &b""[..]));
/// bare.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b""[..]));
/// let explicit = TransferSyntax::ExplicitVrLittleEndian;
/// let mut bytes = Vec::new();
/// encode_dataset(&bare, explicit, EncodeOptions::new(), &mut bytes)?;
/// let raw = ReadOptions::new().with_allow_raw(true);
/// let name = TagPath::element(tags::PATIENT_NAME);
/// let edit = Edit::replace(name, DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"ANON"[..]));
/// let refused = edit_file_with(&bytes, &[edit.clone()], &raw, &EditOptions::new());
/// assert!(matches!(refused, Err(EditError::Read(ParseError::UnrecognizedEncoding { .. }))));
///
/// let given = EditOptions::new().with_transfer_syntax(explicit);
/// let edited = edit_file_with(&bytes, &[edit], &raw, &given)?.bytes;
/// assert_eq!(edited.len(), bytes.len() + 4);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn edit_file_with(
    bytes: &[u8],
    edits: &[Edit<'_>],
    read: &ReadOptions,
    options: &EditOptions,
) -> Result<Written, EditError> {
    let layout = Layout::read(bytes, read, options)?;
    let meta = layout.meta_tree(bytes)?;
    let transfer_syntax = layout.transfer_syntax(bytes, meta.as_ref())?;
    let (edited, meta_change, warnings) = edit_laid_out(
        bytes,
        &layout,
        meta.as_ref(),
        transfer_syntax,
        edits,
        read,
        options,
    )?;
    // Without edits the output is the input, which infers as it does.
    if !edits.is_empty() {
        let input = Laid {
            layout: &layout,
            meta: meta.as_ref(),
            transfer_syntax,
        };
        check_inference(bytes, &input, &edited, meta_change, read, options)?;
    }
    Ok(Written::new(edited, warnings))
}

/// Applies `edits` to `bytes`, laid out as `layout` with the File Meta Information `meta` and
/// the data set in `transfer_syntax`, as [`edit_file_with`] does; the change in size of the File
/// Meta Information; and the elements a stored data set shall not hold left in the output's data
/// set, as [`WriteWarningKind::Kept`].
fn edit_laid_out(
    bytes: &[u8],
    layout: &Layout,
    meta: Option<&Tree>,
    transfer_syntax: TransferSyntax,
    edits: &[Edit<'_>],
    read: &ReadOptions,
    options: &EditOptions,
) -> Result<(Vec<u8>, i64, Vec<WriteWarning>), EditError> {
    let (meta_edits, dataset_edits): (Vec<&Edit<'_>>, Vec<&Edit<'_>>) =
        edits.iter().partition(|edit| edit.is_meta());
    for edit in &meta_edits {
        if let Some(PathStep { tag, .. }) = edit.path.steps().first()
            && (*tag == tags::FILE_META_INFORMATION_GROUP_LENGTH
                || *tag == tags::TRANSFER_SYNTAX_UID)
        {
            return Err(EditError::ProtectedElement {
                path: edit.path.clone(),
            });
        }
        // Only group 0002 belongs there (PS3.10 §7.1): no other is put in.
        if let Operation::Insert(element) = &edit.operation
            && element.tag.group != META_GROUP
        {
            return Err(EditError::InvalidPath {
                path: edit.path.clone(),
            });
        }
    }
    // Group 0002 is the File Meta Information's, and goes nowhere else (PS3.10 §7.1).
    for edit in &dataset_edits {
        if let Operation::Insert(element) = &edit.operation
            && element.tag.group == META_GROUP
        {
            return Err(EditError::InvalidPath {
                path: edit.path.clone(),
            });
        }
    }
    let mut patches = match (meta, meta_edits.first()) {
        (Some(meta), _) => plan(bytes, meta, &meta_edits)?,
        (None, None) => Vec::new(),
        // A bare data set that begins with no group-0002 elements has no File Meta Information.
        (None, Some(edit)) => {
            return Err(EditError::NotFound {
                path: edit.path.clone(),
            });
        }
    };
    let meta_change = patches
        .iter()
        .map(|patch| signed(stream_offset(patch.bytes.len())) - signed(patch.len))
        .sum();

    let dataset_bytes = slice(bytes, layout.meta_end, stream_offset(bytes.len()))?;
    if dataset_edits.is_empty() {
        // The data set is the input's, as it is.
        let kept = if transfer_syntax.is_deflated() {
            // A stream that does not inflate is copied unseen, as the edit copies it.
            let inflated = inflate(dataset_bytes, read.limits.max_inflated_len).unwrap_or_default();
            kept_illegal(&inflated, transfer_syntax)
        } else {
            kept_illegal(dataset_bytes, transfer_syntax)
        };
        return Ok((apply(bytes, patches)?, meta_change, kept));
    }
    if transfer_syntax.is_deflated() {
        let inflated = inflate(dataset_bytes, read.limits.max_inflated_len).map_err(|source| {
            ParseError::Decode {
                offset: layout.meta_end,
                source,
            }
        })?;
        let tree = Tree::parse(&inflated, 0, transfer_syntax);
        let edited = apply(&inflated, plan(&inflated, &tree, &dataset_edits)?)?;
        let head = slice(bytes, 0, layout.meta_end)?;
        let mut out = apply(head, patches)?;
        // The stream records no level to keep; the edited data set takes the caller's.
        append_deflated(&edited, options.deflate_level, &mut out);
        return Ok((out, meta_change, kept_illegal(&edited, transfer_syntax)));
    }
    let tree = Tree::parse(dataset_bytes, layout.meta_end, transfer_syntax);
    patches.extend(plan(bytes, &tree, &dataset_edits)?);
    let out = apply(bytes, patches)?;
    // The data set starts where the edited File Meta Information ends.
    let start = layout.meta_end.saturating_add_signed(meta_change);
    let kept = kept_illegal(
        slice(&out, start, stream_offset(out.len()))?,
        transfer_syntax,
    );
    Ok((out, meta_change, kept))
}

/// The elements a stored data set shall not hold ([`IllegalReason`]) in the data set `stream`,
/// in `transfer_syntax`, at any depth, as far as it reads, each as [`WriteWarningKind::Kept`]
/// with its path; not those inside one.
fn kept_illegal(stream: &[u8], transfer_syntax: TransferSyntax) -> Vec<WriteWarning> {
    let tree = Tree::parse(stream, 0, transfer_syntax);
    let mut warnings = Vec::new();
    tree.top.kept_illegal(&mut Vec::new(), &mut warnings);
    warnings
}

/// An input as [`edit_file_with`] lays it out: where its parts are, its File Meta Information,
/// and the transfer syntax of its data set.
struct Laid<'l> {
    layout: &'l Layout,
    meta: Option<&'l Tree>,
    transfer_syntax: TransferSyntax,
}

/// Refuses `edited`, the edit of the bare data set `bytes` laid out as `input`, with
/// [`EditError::EncodingChanged`] if the reader would infer another encoding for a part of it than
/// for that part of the input (REQ-PARSE-0007, REQ-PARSE-0014); `meta_change` is the change in
/// size of its leading group-0002 elements. A Part-10 file infers nothing, and passes.
///
/// The output is laid out again exactly as the input was, with the same `read` and `options`, and
/// compared part by part:
///
/// - the first elements: the leading group-0002 elements where there are some, else the data
///   set's own first elements. Where the input inferred an encoding for them, the output must
///   infer the same; where it inferred none, its transfer syntax being given, the output may infer
///   none or the one given, never another. The output must also be laid out alike: a bare data
///   set still (not a Part-10 file), led by group-0002 elements exactly where the input was, and
///   those ending where the edit put their end. Otherwise the encoding of the first part changed.
/// - the data set after leading group-0002 elements, where it is inferred: where they name no
///   transfer syntax and none is given. The output's must be in the one inferred for the input's,
///   as its own first elements show it or, where there are none, as the group's do.
///
/// A deflated data set is never inferred (PS3.5 Annex A.5): where nothing comes before it, all
/// of the input is the compressed stream, and there is nothing to compare.
fn check_inference(
    bytes: &[u8],
    input: &Laid<'_>,
    edited: &[u8],
    meta_change: i64,
    read: &ReadOptions,
    options: &EditOptions,
) -> Result<(), EditError> {
    let layout = input.layout;
    let Kind::Bare { inferred, given } = layout.kind else {
        return Ok(());
    };
    if layout.meta.is_none() && input.transfer_syntax.is_deflated() {
        return Ok(());
    }
    let changed = |offset, part, was, now| EditError::EncodingChanged {
        offset,
        part,
        was,
        now,
    };
    // The first elements are the leading group-0002 elements where there are some.
    let first = if layout.meta.is_some() {
        EncodingPart::MetaGroup
    } else {
        EncodingPart::Dataset
    };

    // The first elements: laid out alike, and in the encoding inferred for the input's.
    let meta_end = u64::try_from(signed(layout.meta_end) + meta_change).ok();
    let output = Layout::read(edited, read, options).ok().and_then(|output| {
        let meta = output.meta_tree(edited).ok()?;
        Some((output, meta))
    });
    let now = match &output {
        Some((
            Layout {
                kind: Kind::Bare { inferred, .. },
                ..
            },
            _,
        )) => *inferred,
        _ => None,
    };
    let alike = output.as_ref().is_some_and(|(output, _)| {
        matches!(output.kind, Kind::Bare { .. })
            && output.meta.is_some() == layout.meta.is_some()
            && Some(output.meta_end) == meta_end
    });
    let kept = match inferred {
        Some(was) => now == Some(was),
        None => now.is_none() || now == given,
    };
    let Some((output, output_meta)) = output.filter(|_| alike && kept) else {
        return Err(changed(0, first, inferred, now));
    };

    // The data set after leading group-0002 elements, where it is inferred.
    let named = input
        .meta
        .and_then(|meta| bare_transfer_syntax_uid(bytes, meta))
        .is_some();
    if layout.meta.is_none() || named || given.is_some() {
        return Ok(());
    }
    let now = output.transfer_syntax(edited, output_meta.as_ref()).ok();
    if now != Some(input.transfer_syntax) {
        return Err(changed(
            layout.meta_end,
            EncodingPart::Dataset,
            Some(input.transfer_syntax),
            now,
        ));
    }
    Ok(())
}

/// Where the parts of a Part-10 file, or of a bare data set, are.
struct Layout {
    /// Where the File Meta Information starts, and the encoding it is in: of a Part-10 file
    /// (PS3.10 §7.1), or the leading group-0002 elements of a bare data set. `None` for a bare
    /// data set without them.
    meta: Option<(u64, TransferSyntax)>,
    /// The offset of the first byte after the File Meta Information: where the data set starts.
    meta_end: u64,
    /// What the input is.
    kind: Kind,
}

/// What [`Layout`] found the input to be.
#[derive(Clone, Copy)]
enum Kind {
    /// A Part-10 file.
    Part10 {
        /// The caller's transfer syntax ([`EditOptions::transfer_syntax`]), for a File Meta
        /// Information that names none.
        given: Option<TransferSyntax>,
    },
    /// A bare data set (REQ-PARSE-0007).
    Bare {
        /// The encoding inferred from its first elements, if one is.
        inferred: Option<TransferSyntax>,
        /// The caller's transfer syntax ([`EditOptions::transfer_syntax`]).
        given: Option<TransferSyntax>,
    },
}

impl Layout {
    /// Lays out `bytes`: as a Part-10 file, and with [`ReadOptions::allow_raw`] of `read` input
    /// without the `DICM` magic as a bare data set, failing as
    /// [`read_file_with`](crate::parser::read_file_with) does on input that is neither. A transfer
    /// syntax given by `options` stands in for one that does not infer.
    fn read(bytes: &[u8], read: &ReadOptions, options: &EditOptions) -> Result<Self, ParseError> {
        let given = options.transfer_syntax;
        if !read.allow_raw {
            return Self::part10(bytes, given);
        }
        let (inferred, located) = match recognize(&mut SliceSource::new(bytes), true) {
            Ok(Format::Part10(_)) => return Self::part10(bytes, given),
            Ok(Format::Raw(inferred)) => (Some(inferred), None),
            // Led by File Meta Information found as a Part-10 file's is, as the reader finds it.
            Ok(Format::RawMeta(extent)) => (Some(extent.encoding), Some(extent.end)),
            Err(ParseError::UnrecognizedEncoding { .. }) if given.is_some() => (None, None),
            Err(error) => return Err(error),
        };
        // The first elements are in the encoding inferred, else in the one given; of a deflated
        // one, nothing before the data set is readable (PS3.5 Annex A.5).
        let first = inferred.or_else(|| given.filter(|ts| !ts.is_deflated()));
        let meta_end = match (located, first) {
            (Some(end), _) => end,
            (None, Some(first)) => raw::meta_group_len(&mut SliceSource::new(bytes), first)?,
            (None, None) => 0,
        };
        Ok(Self {
            meta: first.filter(|_| meta_end > 0).map(|first| (0, first)),
            meta_end,
            kind: Kind::Bare { inferred, given },
        })
    }

    /// Finds the File Meta Information of the Part-10 file `bytes` (PS3.10 §7.1), failing as
    /// [`read_file`](crate::parser::read_file) does on input without the File Preamble and `DICM`
    /// prefix.
    ///
    /// The File Meta Information is group 0002 in Explicit VR Little Endian, led by its Group
    /// Length (0002,0000), which counts the bytes after its own value up to the end of the group
    /// (PS3.10 §7.1, Table 7.1-1). Where that holds — the Group Length is the first element, and
    /// the group reads as Explicit VR Little Endian exactly up to where it says it ends — the
    /// group ends there, whatever it holds. Where it does not, the File Meta Information is
    /// damaged, and ends where group 0002 does: at the first element of another group, read from
    /// the start in Explicit VR Little Endian, or in Implicit VR Little Endian if the first element
    /// does not read as Explicit VR (its VR is no VR). A Group Length that is there but wrong is
    /// kept, as is the encoding found. A group-0002 element that does not read in that encoding,
    /// or runs past the end of the input, is refused with the error where reading stopped, as is
    /// a group cut short: one that runs to the end of the input though its Group Length says it
    /// goes on, refused with [`DecodeError::UnexpectedEof`] where the Group Length's value ends.
    fn part10(bytes: &[u8], given: Option<TransferSyntax>) -> Result<Self, ParseError> {
        let Some(head) = bytes.get(..MAGIC_END) else {
            return Err(ParseError::Truncated {
                offset: stream_offset(bytes.len()),
            });
        };
        if head.get(PREAMBLE_LEN..) != Some(&b"DICM"[..]) {
            return Err(ParseError::MissingMagic {
                offset: stream_offset(PREAMBLE_LEN),
            });
        }
        // As the reader finds it.
        let extent = meta::locate(&mut SliceSource::new(bytes), META_START)?;
        Ok(Self {
            meta: Some((META_START, extent.encoding)),
            meta_end: extent.end,
            kind: Kind::Part10 { given },
        })
    }

    /// The File Meta Information of `bytes`, parsed, if there is one: it must read to its end.
    fn meta_tree(&self, bytes: &[u8]) -> Result<Option<Tree>, ParseError> {
        let Some((start, transfer_syntax)) = self.meta else {
            return Ok(None);
        };
        let meta_bytes = slice(bytes, start, self.meta_end)?;
        let meta = Tree::parse(meta_bytes, start, transfer_syntax);
        if let Some((_, error)) = meta.defect {
            return Err(error.into());
        }
        Ok(Some(meta))
    }

    /// The transfer syntax of the data set of `bytes`, whose File Meta Information is `meta`.
    ///
    /// A Part-10 file's is the one its File Meta Information names, else the one given. A bare
    /// data set's is, as [`read_file_with`](crate::parser::read_file_with) reads it, the one its
    /// leading group-0002 elements name; else the one given; else, where there are no such elements
    /// or nothing after them, the one inferred from the first elements; else the one inferred from
    /// the data set's own first elements.
    fn transfer_syntax(
        &self,
        bytes: &[u8],
        meta: Option<&Tree>,
    ) -> Result<TransferSyntax, ParseError> {
        let (inferred, given) = match self.kind {
            Kind::Part10 { given } => {
                let uid = meta.and_then(|meta| part10_transfer_syntax_uid(bytes, meta));
                // One the File Meta Information does not name, or names as empty, can be given.
                if let (None | Some(""), Some(given)) = (uid.as_deref(), given) {
                    return Ok(given);
                }
                return uid.as_deref().and_then(TransferSyntax::from_uid).ok_or(
                    ParseError::UnsupportedTransferSyntax {
                        offset: META_START,
                        uid,
                    },
                );
            }
            Kind::Bare { inferred, given } => (inferred, given),
        };
        if let Some(uid) = meta.and_then(|meta| bare_transfer_syntax_uid(bytes, meta)) {
            // As the reader reports it, at the start of the group (PS3.10 §7.1).
            return TransferSyntax::from_uid(&uid).ok_or(ParseError::UnsupportedTransferSyntax {
                offset: 0,
                uid: Some(uid),
            });
        }
        if let Some(given) = given {
            return Ok(given);
        }
        let unrecognized = ParseError::UnrecognizedEncoding {
            offset: self.meta_end,
            part: EncodingPart::Dataset,
        };
        if self.meta_end == 0 || self.meta_end == stream_offset(bytes.len()) {
            return inferred.ok_or(unrecognized);
        }
        let mut source = SliceSource::new(bytes);
        source
            .seek_to(self.meta_end)
            .map_err(|_| unrecognized.clone())?;
        raw::infer(&mut source)?.ok_or(unrecognized)
    }
}

/// Transfer Syntax UID (0002,0010) in the File Meta Information `meta` of `bytes`, and its value.
fn transfer_syntax_uid_element<'b, 't>(
    bytes: &'b [u8],
    meta: &'t Tree,
) -> Option<(&'t Node, &'b [u8])> {
    let node = meta.top.get(tags::TRANSFER_SYNTAX_UID)?;
    Some((node, slice(bytes, node.value_start, node.end?).ok()?))
}

/// The Transfer Syntax UID (0002,0010) a Part-10 file's File Meta Information `meta` of `bytes`
/// holds, its trailing NUL and space padding removed.
fn part10_transfer_syntax_uid(bytes: &[u8], meta: &Tree) -> Option<String> {
    let (_, value) = transfer_syntax_uid_element(bytes, meta)?;
    let end = value
        .iter()
        .rposition(|&b| b != 0 && b != b' ')
        .map_or(0, |last| last + 1);
    Some(String::from_utf8_lossy(value.get(..end).unwrap_or_default()).into_owned())
}

/// The Transfer Syntax UID (0002,0010) the leading group-0002 elements `meta` of the bare data set
/// `bytes` hold, if any: read as the reader reads it into [`FileMeta::transfer_syntax_uid`], so
/// that a value that is no UID text names none, as it does for
/// [`read_file_with`](crate::parser::read_file_with).
fn bare_transfer_syntax_uid(bytes: &[u8], meta: &Tree) -> Option<String> {
    let (node, value) = transfer_syntax_uid_element(bytes, meta)?;
    // A sequence or fragments hold no value the reader takes for text.
    if !matches!(node.content, Content::Value) {
        return None;
    }
    let mut elements = Dataset::new();
    elements.insert(DataElement::bytes(tags::TRANSFER_SYNTAX_UID, Vr::Ui, value));
    FileMeta::new(elements)
        .transfer_syntax_uid()
        .map(str::to_owned)
}

/// An element stream as far as it reads: its data sets, elements and items, with where each one
/// is in the input.
struct Tree {
    top: Set,
    /// Where the stream stopped being readable, and why; `None` if it reads to its end.
    defect: Option<(u64, TokenError)>,
}

/// A data set: the top level of a stream, or the content of an item.
struct Set {
    /// The transfer syntax its elements are encoded in (PS3.5 §7.5.3; §6.2.2 inside a UN).
    transfer_syntax: TransferSyntax,
    elements: Vec<Node>,
    /// Where an element appended to it goes: the end of the stream, of a defined-length item's
    /// content, or the offset of an Item Delimitation Item. `None` if the set is cut short by
    /// the defect.
    end: Option<u64>,
}

/// A data element.
struct Node {
    tag: Tag,
    /// The VR read: the header's, or the one the reader assigns under Implicit VR.
    vr: Vr,
    /// Where its tag is.
    start: u64,
    /// Where its value starts: the first byte after the header.
    value_start: u64,
    length: Length,
    /// The first byte after the element, delimitation item included; `None` if cut short by the
    /// defect.
    end: Option<u64>,
    content: Content,
}

/// What an element holds.
enum Content {
    /// A plain value of defined length.
    Value,
    /// The items of a sequence: an SQ, or a UN of undefined length (PS3.5 §6.2.2).
    Items(Vec<ItemNode>),
    /// The offset table and fragments of encapsulated Pixel Data (PS3.5 Annex A.4).
    Fragments,
}

/// An item of a sequence.
struct ItemNode {
    /// Where its tag is.
    start: u64,
    length: Length,
    set: Set,
}

/// An open sequence, item, or encapsulated Pixel Data, while a stream is parsed.
enum Frame {
    Sequence(Node),
    Item(ItemNode),
    PixelData(Node),
}

impl Tree {
    /// Parses `stream`, found at `base` in the input, in `transfer_syntax`, as leniently as the
    /// lenient read does, until its end or the first defect.
    fn parse(stream: &[u8], base: u64, transfer_syntax: TransferSyntax) -> Self {
        let mut top = Set::new(transfer_syntax);
        let mut stack: Vec<Frame> = Vec::new();
        let mut tokens = Tokens::with_base_offset(SliceSource::new(stream), transfer_syntax, base);
        let defect = loop {
            if let Err(error) = tokens.skip_value() {
                break Some((tokens.position(), error));
            }
            let at = tokens.position();
            let frame_syntax = tokens.current_transfer_syntax();
            let token = match tokens.next_token() {
                Ok(Some(token)) => token,
                Ok(None) => {
                    top.end = Some(at);
                    break None;
                }
                Err(error) => break Some((at, error)),
            };
            match token {
                Token::Element { offset, header } => {
                    let value_start = tokens.position();
                    let mut node = Node {
                        tag: header.tag,
                        vr: header.vr,
                        start: offset,
                        value_start,
                        length: header.length,
                        end: None,
                        content: Content::Value,
                    };
                    // As the token reader tells sequences, values and pixel data apart.
                    match (header.vr, header.length) {
                        (Vr::Sq, _) | (Vr::Un, Length::Undefined) => {
                            node.content = Content::Items(Vec::new());
                            stack.push(Frame::Sequence(node));
                        }
                        (_, Length::Defined(length)) => {
                            node.end = Some(value_start + u64::from(length));
                            current_set(&mut top, &mut stack).elements.push(node);
                        }
                        (_, Length::Undefined) => {
                            node.content = Content::Fragments;
                            stack.push(Frame::PixelData(node));
                        }
                    }
                }
                Token::ItemStart { offset, length } => stack.push(Frame::Item(ItemNode {
                    start: offset,
                    length,
                    set: Set::new(frame_syntax),
                })),
                Token::ItemEnd { offset } => {
                    if let Some(Frame::Item(mut item)) = stack.pop() {
                        item.set.end = Some(offset);
                        push_item(&mut stack, item);
                    }
                }
                Token::SequenceEnd { offset } => {
                    if let Some(Frame::Sequence(mut node) | Frame::PixelData(mut node)) =
                        stack.pop()
                    {
                        node.end = Some(match node.length {
                            Length::Defined(_) => offset,
                            Length::Undefined => offset + DELIMITER_LEN,
                        });
                        current_set(&mut top, &mut stack).elements.push(node);
                    }
                }
                Token::OffsetTable { .. } | Token::Fragment { .. } => {}
            }
        };
        // What the defect cut short is kept, open: its ends are unknown.
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Item(item) => push_item(&mut stack, item),
                Frame::Sequence(node) | Frame::PixelData(node) => {
                    current_set(&mut top, &mut stack).elements.push(node);
                }
            }
        }
        Self { top, defect }
    }

    /// Where the stream stops being readable, if it does.
    fn defect_offset(&self) -> Option<u64> {
        self.defect.as_ref().map(|(offset, _)| *offset)
    }
}

impl Set {
    const fn new(transfer_syntax: TransferSyntax) -> Self {
        Self {
            transfer_syntax,
            elements: Vec::new(),
            end: None,
        }
    }

    /// The first element with `tag`.
    fn get(&self, tag: Tag) -> Option<&Node> {
        self.elements.iter().find(|node| node.tag == tag)
    }

    /// Adds to `warnings` a [`WriteWarningKind::Kept`] for each element of this data set or item,
    /// at `path`, that a stored data set shall not hold, and for each such element in its items
    /// at any depth, depth first; not for those inside one.
    fn kept_illegal(&self, path: &mut Vec<PathStep>, warnings: &mut Vec<WriteWarning>) {
        for node in &self.elements {
            if let Some(reason) = IllegalReason::of(node.tag) {
                path.push(PathStep::element(node.tag));
                let kind = WriteWarningKind::Kept(reason);
                warnings.push(WriteWarning::new(TagPath::new(path.clone()), kind));
                path.pop();
            } else if let Content::Items(items) = &node.content {
                for (index, item) in items.iter().enumerate() {
                    path.push(PathStep::item(node.tag, index));
                    item.set.kept_illegal(path, warnings);
                    path.pop();
                }
            }
        }
    }
}

/// The data set elements go into while parsing: the innermost open item's, or the top level.
fn current_set<'s>(top: &'s mut Set, stack: &'s mut [Frame]) -> &'s mut Set {
    match stack.last_mut() {
        Some(Frame::Item(item)) => &mut item.set,
        _ => top,
    }
}

/// Adds a closed or cut-short `item` to the sequence it is in.
fn push_item(stack: &mut [Frame], item: ItemNode) {
    if let Some(Frame::Sequence(Node {
        content: Content::Items(items),
        ..
    })) = stack.last_mut()
    {
        items.push(item);
    }
}

/// One enclosing level of an edit: a sequence and the item of it the edit is in.
struct Level<'t> {
    /// The data set holding the sequence.
    set: &'t Set,
    sequence: &'t Node,
    item: &'t ItemNode,
}

/// An edit found in the tree.
struct Located<'t, 'e> {
    edit: &'e Edit<'e>,
    /// The enclosing sequences and items, outermost first.
    levels: Vec<Level<'t>>,
    /// The data set the edit is in.
    set: &'t Set,
    action: Action<'t, 'e>,
}

/// What a located edit does.
enum Action<'t, 'e> {
    Replace(&'t Node, &'e DataElement<'e>),
    Remove(&'t Node),
    Insert {
        element: &'e DataElement<'e>,
        /// Where it goes.
        at: u64,
    },
}

impl Located<'_, '_> {
    /// The offsets of the enclosing sequences and items, outermost first, and of the element
    /// replaced or removed: one chain prefixes another if the edit it belongs to encloses the
    /// other's.
    fn chain(&self) -> Vec<u64> {
        let mut chain: Vec<u64> = self
            .levels
            .iter()
            .flat_map(|level| [level.sequence.start, level.item.start])
            .collect();
        match self.action {
            Action::Replace(node, _) | Action::Remove(node) => chain.push(node.start),
            Action::Insert { .. } => {}
        }
        chain
    }

    /// The element the edit replaces or removes.
    fn target(&self) -> Option<&Node> {
        match self.action {
            Action::Replace(node, _) | Action::Remove(node) => Some(node),
            Action::Insert { .. } => None,
        }
    }
}

/// A run of input bytes to replace with others.
struct Patch {
    at: u64,
    len: u64,
    bytes: Vec<u8>,
    /// The tag of an element inserted: inserted elements at the same offset go in tag order,
    /// before what is replaced there.
    inserted: Option<Tag>,
    /// How deep the data set inserted into is. A defined-length item ends where what follows it
    /// starts, so an insertion at the end of an item and one into the data set around it can
    /// share an offset: the deeper goes first, inside the item.
    depth: usize,
    /// The stream it belongs to: an insertion at the end of the File Meta Information and one at
    /// the start of the data set share an offset, and go in in that order.
    part: Part,
    path: TagPath,
}

/// A length field enclosing one or more edits, and how much they change it by.
struct Adjustment {
    order: ByteOrder,
    delta: i64,
    path: TagPath,
}

/// Locates `edits` in `tree`, over `bytes`, and works out the patches that apply them.
fn plan(bytes: &[u8], tree: &Tree, edits: &[&Edit<'_>]) -> Result<Vec<Patch>, EditError> {
    let located = edits
        .iter()
        .map(|edit| locate(tree, edit))
        .collect::<Result<Vec<_>, _>>()?;
    check_conflicts(&located)?;

    // A Group Length the caller edits is the caller's to get right.
    let edited: Vec<u64> = located
        .iter()
        .filter_map(|located| located.target().map(|node| node.start))
        .collect();
    let mut patches = Vec::new();
    let mut adjustments: BTreeMap<u64, Adjustment> = BTreeMap::new();
    for located in &located {
        let Some(patch) = patch_for(bytes, located)? else {
            continue;
        };
        let delta = signed(stream_offset(patch.bytes.len())) - signed(patch.len);
        patches.push(patch);
        if delta != 0 {
            enclosing_fields(located, &edited, delta, &mut adjustments)?;
        }
    }
    for (offset, adjustment) in adjustments {
        patches.push(adjusted(bytes, offset, adjustment)?);
    }
    // One call plans the edits of one stream.
    if let Some(edit) = edits.first() {
        for patch in &mut patches {
            patch.part = edit.part;
        }
    }
    Ok(patches)
}

/// How many frames enclose the data set `located` is in, as the reader counts them: a sequence
/// and its item one each.
fn frames(located: &Located<'_, '_>) -> usize {
    2 * located.levels.len()
}

/// The patch that applies `located` to `bytes`, or `None` if it changes nothing.
fn patch_for(bytes: &[u8], located: &Located<'_, '_>) -> Result<Option<Patch>, EditError> {
    let edit_path = &located.edit.path;
    Ok(match located.action {
        Action::Replace(node, element) => {
            let depth = frames(located);
            return replacement(bytes, located.set, node, element, edit_path, depth);
        }
        Action::Remove(node) => Some(Patch {
            at: node.start,
            len: node.end.unwrap_or(node.start) - node.start,
            bytes: Vec::new(),
            inserted: None,
            depth: 0,
            part: located.edit.part,
            path: edit_path.clone(),
        }),
        Action::Insert { element, at } => Some(Patch {
            at,
            len: 0,
            bytes: encode_new(
                element,
                located.set.transfer_syntax,
                edit_path,
                frames(located),
            )?,
            inserted: Some(element.tag),
            depth: located.levels.len(),
            part: located.edit.part,
            path: edit_path.clone(),
        }),
    })
}

/// Adds `delta` to each length field enclosing `located`: the Group Length of the group
/// concerned in each enclosing data set, and each defined length of an enclosing sequence or
/// item (PS3.5 §7.2, §7.5).
fn enclosing_fields(
    located: &Located<'_, '_>,
    edited: &[u64],
    delta: i64,
    adjustments: &mut BTreeMap<u64, Adjustment>,
) -> Result<(), EditError> {
    let edit_path = &located.edit.path;
    let mut adjust = |offset: u64, order: ByteOrder| {
        adjustments
            .entry(offset)
            .and_modify(|adjustment| adjustment.delta += delta)
            .or_insert_with(|| Adjustment {
                order,
                delta,
                path: edit_path.clone(),
            });
    };
    let tag = match located.action {
        Action::Replace(node, _) | Action::Remove(node) => node.tag,
        Action::Insert { element, .. } => element.tag,
    };
    // The File Meta Information is bounded by (0002,0000), whatever else it holds.
    let meta = located.edit.is_meta();
    let concerned = |tag: Tag, top: bool| {
        if meta && top {
            (META_GROUP, tag == tags::FILE_META_INFORMATION_GROUP_LENGTH)
        } else {
            (tag.group, tag.is_group_length())
        }
    };
    let top = located.levels.is_empty();
    if let Some(offset) = group_length_field(located.set, concerned(tag, top), edited, edit_path)? {
        adjust(offset, located.set.transfer_syntax.byte_order());
    }
    for (depth, level) in located.levels.iter().enumerate() {
        let sequence = level.sequence;
        let order = level.set.transfer_syntax.byte_order();
        let group = concerned(sequence.tag, depth == 0);
        if let Some(offset) = group_length_field(level.set, group, edited, edit_path)? {
            adjust(offset, order);
        }
        if sequence.length.defined().is_some() {
            // SQ and UN have the long form, and every Implicit VR length is four bytes.
            adjust(sequence.value_start - stream_offset(LENGTH_FIELD), order);
        }
        if level.item.length.defined().is_some() {
            // An item's header is its tag and a 4-byte length (PS3.5 Table 7.5-3).
            adjust(
                level.item.start + 4,
                level.item.set.transfer_syntax.byte_order(),
            );
        }
    }
    Ok(())
}

/// The patch that rewrites the length field at `offset` of `bytes` as `adjustment` says.
fn adjusted(bytes: &[u8], offset: u64, adjustment: Adjustment) -> Result<Patch, EditError> {
    let field = field_at(bytes, offset)?;
    let value = match adjustment.order {
        ByteOrder::LittleEndian => u32::from_le_bytes(field),
        ByteOrder::BigEndian => u32::from_be_bytes(field),
    };
    let overflow = || EditError::LengthOverflow {
        path: adjustment.path.clone(),
        offset,
    };
    let value = i64::from(value) + adjustment.delta;
    if !(0..=MAX_DEFINED_LENGTH).contains(&value) {
        return Err(overflow());
    }
    let value = u32::try_from(value).map_err(|_| overflow())?;
    let field = match adjustment.order {
        ByteOrder::LittleEndian => value.to_le_bytes(),
        ByteOrder::BigEndian => value.to_be_bytes(),
    };
    Ok(Patch {
        at: offset,
        len: stream_offset(LENGTH_FIELD),
        bytes: field.to_vec(),
        inserted: None,
        depth: 0,
        part: Part::Dataset,
        path: adjustment.path,
    })
}

/// Finds `edit` in `tree`.
fn locate<'t, 'e>(tree: &'t Tree, edit: &'e Edit<'e>) -> Result<Located<'t, 'e>, EditError> {
    let path = &edit.path;
    let invalid = || EditError::InvalidPath { path: path.clone() };
    let not_found = || EditError::NotFound { path: path.clone() };
    let beyond = || EditError::BeyondDefect {
        path: path.clone(),
        offset: tree.defect_offset().unwrap_or_default(),
    };
    let steps = path.steps();
    let (set_steps, last) = match edit.operation {
        Operation::Insert(_) => (steps, None),
        Operation::Replace(_) | Operation::Remove => match steps.split_last() {
            Some((PathStep { tag, item: None }, init)) => (init, Some(*tag)),
            _ => return Err(invalid()),
        },
    };

    let mut set = &tree.top;
    let mut levels = Vec::new();
    for step in set_steps {
        let PathStep {
            tag,
            item: Some(index),
        } = step
        else {
            return Err(invalid());
        };
        let Some(sequence) = set.get(*tag) else {
            return Err(if set.end.is_none() {
                beyond()
            } else {
                not_found()
            });
        };
        let Content::Items(items) = &sequence.content else {
            return Err(EditError::NotAnItem { path: path.clone() });
        };
        let Some(item) = items.get(*index) else {
            return Err(if sequence.end.is_none() {
                beyond()
            } else {
                not_found()
            });
        };
        levels.push(Level {
            set,
            sequence,
            item,
        });
        set = &item.set;
    }

    let action = match (&edit.operation, last) {
        (Operation::Replace(element), Some(tag)) if element.tag != tag => return Err(invalid()),
        (Operation::Replace(element), Some(tag)) => {
            Action::Replace(found(set, tag, beyond, not_found)?, element)
        }
        (Operation::Remove, Some(tag)) => Action::Remove(found(set, tag, beyond, not_found)?),
        (Operation::Insert(element), _) => {
            if set.get(element.tag).is_some() {
                return Err(EditError::AlreadyPresent {
                    path: path.clone(),
                    tag: element.tag,
                });
            }
            let at = match set.elements.iter().find(|node| node.tag > element.tag) {
                Some(next) => next.start,
                None => set.end.ok_or_else(beyond)?,
            };
            Action::Insert { element, at }
        }
        (Operation::Replace(_) | Operation::Remove, None) => return Err(invalid()),
    };
    Ok(Located {
        edit,
        levels,
        set,
        action,
    })
}

/// The element `tag` of `set`, whole.
fn found(
    set: &Set,
    tag: Tag,
    beyond: impl Fn() -> EditError,
    not_found: impl Fn() -> EditError,
) -> Result<&Node, EditError> {
    match set.get(tag) {
        Some(node) if node.end.is_some() => Ok(node),
        Some(_) => Err(beyond()),
        None if set.end.is_none() => Err(beyond()),
        None => Err(not_found()),
    }
}

/// Refuses edits that name the same element, lie inside one another, or insert the same tag into
/// the same data set.
fn check_conflicts(located: &[Located<'_, '_>]) -> Result<(), EditError> {
    let chains: Vec<Vec<u64>> = located.iter().map(Located::chain).collect();
    for (later, (edit, chain)) in located.iter().zip(&chains).enumerate() {
        for (earlier, earlier_chain) in located.iter().zip(&chains).take(later) {
            let conflict = match (&edit.action, &earlier.action) {
                (
                    Action::Insert { element, .. },
                    Action::Insert {
                        element: earlier_element,
                        ..
                    },
                ) => chain == earlier_chain && element.tag == earlier_element.tag,
                // An insertion conflicts with replacing or removing what encloses it.
                (Action::Insert { .. }, _) => chain.starts_with(earlier_chain),
                (_, Action::Insert { .. }) => earlier_chain.starts_with(chain),
                _ => chain.starts_with(earlier_chain) || earlier_chain.starts_with(chain),
            };
            if conflict {
                return Err(EditError::Conflicting {
                    path: edit.edit.path.clone(),
                });
            }
        }
    }
    Ok(())
}

/// The offset of the value of the Group Length of `group` in `set`, if it has one to adjust: not
/// when the element edited is that Group Length (`is_self`), nor when an edit replaces or removes
/// it.
fn group_length_field(
    set: &Set,
    (group, is_self): (u16, bool),
    edited: &[u64],
    path: &TagPath,
) -> Result<Option<u64>, EditError> {
    if is_self {
        return Ok(None);
    }
    let Some(node) = set.get(Tag::new(group, 0)) else {
        return Ok(None);
    };
    if edited.contains(&node.start) {
        return Ok(None);
    }
    if node.vr != Vr::Ul || node.length != Length::Defined(4) {
        return Err(EditError::UnreadableGroupLength {
            path: path.clone(),
            offset: node.start,
        });
    }
    Ok(Some(node.value_start))
}

/// The patch that replaces `node` of `set` with `element`, or `None` if `element` holds the value
/// read. The header stays; its length field and the value are written anew. Under Explicit VR, a
/// plain value of another VR is written as a new element whole, header included. Under Implicit VR,
/// US and SS are the same VR for an element that may have either: the header holds none.
fn replacement(
    bytes: &[u8],
    set: &Set,
    node: &Node,
    element: &DataElement<'_>,
    path: &TagPath,
    depth: usize,
) -> Result<Option<Patch>, EditError> {
    let either = |vr| matches!(vr, Vr::Us | Vr::Ss);
    let same_header = element.vr == node.vr
        || (!set.transfer_syntax.is_explicit_vr()
            && either(node.vr)
            && either(element.vr)
            && is_us_or_ss(node.tag));
    if !same_header {
        return rewritten(set, node, element, path).map(Some);
    }
    let transfer_syntax = set.transfer_syntax;
    let kind_mismatch = || EditError::ValueKindMismatch { path: path.clone() };
    let end = node.end.unwrap_or(node.value_start);
    // The header the writer writes for this VR: the one read, as the VR is the same.
    let explicit = transfer_syntax.is_explicit_vr();
    let (header_len, field_len): (usize, usize) = match (explicit, uses_long_length_form(node.vr)) {
        (true, true) => (12, 4),
        (true, false) => (8, 2),
        (false, _) => (8, 4),
    };
    let encoded = match (&node.content, &element.value) {
        (Content::Value, Value::Bytes(value)) => {
            let mut read = slice(bytes, node.value_start, end)?.to_vec();
            swap_words(
                transfer_syntax.value_swap_size(node.tag, node.vr),
                &mut read,
            );
            if read == value.as_ref() {
                return Ok(None);
            }
            let mut out = Vec::new();
            encode_element(
                &RawElement::new(element.tag, element.vr, value.as_ref()),
                transfer_syntax,
                &mut out,
            )
            .map_err(|source| encode_error(source, path))?;
            out
        }
        (Content::Items(_), Value::Sequence(_)) | (Content::Fragments, Value::Encapsulated(_)) => {
            let form = match node.length {
                Length::Defined(_) => SequenceLength::Defined,
                Length::Undefined => SequenceLength::Undefined,
            };
            let element = element.clone().with_sequence_length(Some(form));
            let options = EncodeOptions::new()
                .with_sequence_length(form)
                .with_read_lengths(ReadLengths::Keep);
            let out = encode_alone(element, transfer_syntax, options, path, depth)?;
            let field = out.get(header_len - LENGTH_FIELD..header_len);
            let undefined = field == Some(&[0xFF; LENGTH_FIELD][..]);
            if undefined != (node.length == Length::Undefined) {
                return Err(kind_mismatch());
            }
            out
        }
        (_, Value::Deferred(_) | Value::DeferredEncapsulated(_)) => {
            return Err(EditError::Unencodable {
                path: path.clone(),
                source: EncodeError::DeferredValue { tag: element.tag },
            });
        }
        _ => return Err(kind_mismatch()),
    };
    // An undefined length stays as it is: only what follows it changes.
    let (at, keep) = match node.length {
        Length::Defined(_) => (
            node.value_start - stream_offset(field_len),
            header_len - field_len,
        ),
        Length::Undefined => (node.value_start, header_len),
    };
    let replacement = encoded.get(keep..).unwrap_or_default().to_vec();
    Ok(Some(Patch {
        at,
        len: end - at,
        bytes: replacement,
        inserted: None,
        depth: 0,
        part: Part::Dataset,
        path: path.clone(),
    }))
}

/// The patch that replaces `node` of `set` with `element`, a plain value of another VR: the
/// element written anew whole, its header included, as the VR is in it (PS3.5 §7.1.2).
/// Refused with [`EditError::VrMismatch`] under Implicit VR, whose header holds no VR, as the
/// element would read back with the VR the reader assigns (PS3.5 §7.1.3); for anything but a
/// plain value; and for VR SQ, whose value is items (PS3.5 §7.5), not bytes.
fn rewritten(
    set: &Set,
    node: &Node,
    element: &DataElement<'_>,
    path: &TagPath,
) -> Result<Patch, EditError> {
    let transfer_syntax = set.transfer_syntax;
    let mismatch = || EditError::VrMismatch {
        path: path.clone(),
        read: node.vr,
        given: element.vr,
    };
    let (Content::Value, Value::Bytes(value), true, false) = (
        &node.content,
        &element.value,
        transfer_syntax.is_explicit_vr(),
        element.vr == Vr::Sq,
    ) else {
        return Err(mismatch());
    };
    let end = node.end.unwrap_or(node.value_start);
    let mut encoded = Vec::new();
    encode_element(
        &RawElement::new(element.tag, element.vr, value.as_ref()),
        transfer_syntax,
        &mut encoded,
    )
    .map_err(|source| encode_error(source, path))?;
    Ok(Patch {
        at: node.start,
        len: end - node.start,
        bytes: encoded,
        inserted: None,
        depth: 0,
        part: Part::Dataset,
        path: path.clone(),
    })
}

/// Encodes a new `element` whole in `transfer_syntax`, as the writer would, for a data set that
/// `depth` frames enclose.
fn encode_new(
    element: &DataElement<'_>,
    transfer_syntax: TransferSyntax,
    path: &TagPath,
    depth: usize,
) -> Result<Vec<u8>, EditError> {
    let options = EncodeOptions::new().with_read_lengths(ReadLengths::Keep);
    encode_alone(element.clone(), transfer_syntax, options, path, depth)
}

/// Encodes `element` as the only element of a data set that `depth` frames enclose in the
/// stream, so that a value under a sequence tag is held to the reader's nesting limit where it
/// lands ([`encode_dataset`](crate::parser::encode_dataset)).
fn encode_alone(
    element: DataElement<'_>,
    transfer_syntax: TransferSyntax,
    options: EncodeOptions,
    path: &TagPath,
    depth: usize,
) -> Result<Vec<u8>, EditError> {
    let mut alone = Dataset::new();
    alone.insert_as_read(element);
    let mut out = Vec::new();
    encode_dataset_at(&alone, transfer_syntax, options, &mut out, depth)
        .map_err(|source| encode_error(source, path))?;
    Ok(out)
}

/// The edit error of the encoder's `error`.
fn encode_error(error: EncodeError, path: &TagPath) -> EditError {
    match error {
        EncodeError::ValueTooLong { .. } => EditError::ValueTooLong { path: path.clone() },
        source => EditError::Unencodable {
            path: path.clone(),
            source,
        },
    }
}

/// Writes `bytes` with `patches` applied.
fn apply(bytes: &[u8], mut patches: Vec<Patch>) -> Result<Vec<u8>, EditError> {
    patches.sort_by_key(|patch| {
        (
            patch.at,
            patch.len != 0,
            patch.part,
            Reverse(patch.depth),
            patch.inserted,
        )
    });
    let growth: usize = patches.iter().map(|patch| patch.bytes.len()).sum();
    let mut out = Vec::with_capacity(bytes.len().saturating_add(growth));
    let mut cursor = 0;
    for patch in patches {
        // Edits that do not conflict never touch the same bytes; refuse rather than garble.
        if patch.at < cursor {
            return Err(EditError::Conflicting { path: patch.path });
        }
        out.extend_from_slice(slice(bytes, cursor, patch.at)?);
        out.extend_from_slice(&patch.bytes);
        cursor = patch.at + patch.len;
    }
    out.extend_from_slice(slice(bytes, cursor, stream_offset(bytes.len()))?);
    Ok(out)
}

/// The bytes of `bytes` from `start` to `end`, offsets that come from parsing it.
fn slice(bytes: &[u8], start: u64, end: u64) -> Result<&[u8], ParseError> {
    let range = usize::try_from(start).ok().zip(usize::try_from(end).ok());
    range
        .and_then(|(start, end)| bytes.get(start..end))
        .ok_or(ParseError::Decode {
            offset: start,
            source: DecodeError::UnexpectedEof,
        })
}

/// The four bytes of the length field at `offset`.
fn field_at(bytes: &[u8], offset: u64) -> Result<[u8; LENGTH_FIELD], ParseError> {
    let field = slice(bytes, offset, offset + stream_offset(LENGTH_FIELD))?;
    field.try_into().map_err(|_| ParseError::Decode {
        offset,
        source: DecodeError::UnexpectedEof,
    })
}

/// Widens a slice position to a stream offset.
fn stream_offset(position: usize) -> u64 {
    token::stream_offset(position)
}

/// A byte count as a signed change in size; no input comes near `i64::MAX` bytes.
fn signed(count: u64) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}
