//! Decoding the DICOM JSON Model (PS3.18 §F.2) back into a data set: [`JsonDecoder`], the inverse
//! of [`Json`](super::Json).

use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::io;
use std::iter::FusedIterator;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;

use super::reader::{Captured, Position, Reader, Slice, Source, Stream};
use super::{Charset, Steps, allows_bulk_data};
use crate::object::charset::{EncodeError, SpecificCharacterSet};
use crate::object::dataset::Dataset;
use crate::object::element::{DataElement, Value};
use crate::object::encapsulated::EncapsulatedPixelData;

/// The kind of a JSON value (RFC 8259 §3), as [`Malformed::WrongType`] reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the kinds of value JSON has (RFC 8259 §3)"
)]
pub enum JsonKind {
    /// An object, `{…}`.
    Object,
    /// An array, `[…]`.
    Array,
    /// A string, `"…"`.
    String,
    /// A number.
    Number,
    /// `true` or `false`.
    Boolean,
    /// `null`.
    Null,
}

impl fmt::Display for JsonKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Object => "an object",
            Self::Array => "an array",
            Self::String => "a string",
            Self::Number => "a number",
            Self::Boolean => "a boolean",
            Self::Null => "null",
        })
    }
}

/// Why the text is not JSON (RFC 8259), as [`DecodeError::Syntax`] reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum SyntaxError {
    /// The text ends inside a value, or before one.
    #[error("unexpected end of the text")]
    UnexpectedEnd,
    /// A character that cannot come where it is: no value starts with it, it is not the
    /// delimiter that must come next, or it follows the top-level value.
    #[error("unexpected character {found:?}")]
    Unexpected {
        /// The character.
        found: char,
    },
    /// A reverse solidus in a string that does not start one of the escapes of §7.
    #[error("invalid escape sequence")]
    InvalidEscape,
    /// A `\u` escape of a UTF-16 surrogate that is not one half of a pair, which no character is.
    #[error("unpaired surrogate escape")]
    LoneSurrogate,
    /// A number that does not follow the grammar of §6.
    #[error("invalid number")]
    InvalidNumber,
    /// A control character (U+0000 to U+001F) in a string, which must be escaped there (§7).
    #[error("unescaped control character in a string")]
    ControlCharacter,
    /// Bytes that are not UTF-8, which JSON text exchanged between systems is encoded in (§8.1;
    /// RFC 3629 §4). Only text [read](JsonDecoder::read_dataset) from an [`io::Read`] can have
    /// them; the position is that of the character they begin.
    #[error("bytes that are not UTF-8")]
    InvalidUtf8,
}

/// How a JSON text departs from the DICOM JSON Model (PS3.18 §F.2), as [`DecodeError::Invalid`]
/// reports it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Malformed {
    /// A JSON value of a type the model does not have there: a data set or item that is no
    /// object, a `Value` that is no array, or a value of a type PS3.18 Table F.2.3-1 does not map
    /// its VR to.
    ///
    /// `at` names the member, `index` the value within `Value` if it is one: `Value` and `Some(2)`
    /// is the third value, `Alphabetic` and `Some(0)` that group of the first person name, and `$`
    /// is the JSON text itself, `Some(1)` its second data set.
    #[error("{}: expected {expected}, found {found}", Location(at, *index))]
    WrongType {
        /// The member the value is.
        at: &'static str,
        /// The zero-based index of the value in its array, if it is in one.
        index: Option<usize>,
        /// What the model has there.
        expected: &'static str,
        /// What the text has.
        found: JsonKind,
    },

    /// A key of a data set object that is not a tag as eight uppercase hexadecimal digits
    /// (§F.2.2).
    #[error("the key {key:?} is not a tag as eight uppercase hexadecimal digits")]
    BadKey {
        /// The key.
        key: String,
    },

    /// The same tag twice in one data set.
    #[error("the attribute appears more than once")]
    DuplicateKey,

    /// A tag that comes after a greater one: attribute objects "shall be ordered by their
    /// property name in ascending lexicographic order" (§F.2.2).
    #[error("the attribute comes after {previous}: the keys are not in ascending order")]
    KeyOrder {
        /// The tag before it.
        previous: Tag,
    },

    /// A Group Length (gggg,0000) attribute, which "shall not be included" (§F.2.2).
    #[error("a Group Length attribute, which the model leaves out")]
    GroupLength,

    /// A key of group FFFE: the Item, Item Delimitation and Sequence Delimitation tags
    /// (PS3.5 §7.5) structure an encoding and are no attributes, and as one an attribute would
    /// make a writer emit a delimiter.
    #[error("an item or delimitation tag, which is no attribute")]
    ItemTag,

    /// An attribute object without `vr`.
    #[error("the attribute object has no vr")]
    MissingVr,

    /// A `vr` that names no VR of PS3.5 Table 6.2-1.
    #[error("{vr:?} is not a VR")]
    UnknownVr {
        /// The string the text has.
        vr: String,
    },

    /// A member of an attribute object other than `vr`, `Value`, `InlineBinary` and
    /// `BulkDataURI` (§F.2.2).
    #[error("the attribute object has an unknown member {name:?}")]
    UnknownMember {
        /// The member's name.
        name: String,
    },

    /// The same member twice in an attribute object or a person name object.
    #[error("the member {name:?} appears more than once")]
    DuplicateMember {
        /// The member's name.
        name: String,
    },

    /// More than one of `Value`, `InlineBinary` and `BulkDataURI`; an attribute has "at most
    /// one" (§F.2.2).
    #[error("more than one of Value, InlineBinary and BulkDataURI")]
    ConflictingValues,

    /// An empty `Value` array or `InlineBinary` string: an attribute without a value has none of
    /// the members (§F.2.5).
    #[error("an empty {member}: an attribute without a value has none")]
    EmptyValue {
        /// `Value` or `InlineBinary`.
        member: &'static str,
    },

    /// A member the attribute's VR does not have: `Value` for OB, OD, OF, OL, OV, OW and UN,
    /// `InlineBinary` for SQ, or `BulkDataURI` for one §F.2.2 does not list. (`InlineBinary`
    /// under the other VRs is accepted, beyond §F.2.2: it is what
    /// [`Json::lossless`](super::Json::lossless) writes.)
    #[error("{member} is not allowed for VR {vr}")]
    NotAllowed {
        /// The member.
        member: &'static str,
        /// The attribute's VR.
        vr: Vr,
    },

    /// An `InlineBinary` that is not base64 with padding (RFC 4648 §4): a character outside the
    /// alphabet, a length that is not a multiple of four, padding before the end, or pad bits that
    /// are not zero.
    #[error("InlineBinary is not padded base64 at character {offset}")]
    Base64 {
        /// The offset of the first character in error, or the length of a text whose length is
        /// wrong.
        offset: usize,
    },

    /// A value of US, SS, UL, SL, SV or UV that is not an integer: a number with a fraction or
    /// an exponent, or for SV and UV a string that is not a decimal integer.
    #[error("value {index} is not an integer")]
    NotAnInteger {
        /// The zero-based index of the value.
        index: usize,
    },

    /// A value outside the range of its binary VR: an integer that does not fit, or an FL or FD
    /// number too large for the type to be finite.
    #[error("value {index} is out of range for the VR")]
    OutOfRange {
        /// The zero-based index of the value.
        index: usize,
    },

    /// The bytes a resolver returned for a `BulkDataURI` of LT, ST, UC or UT are not UTF-8, which
    /// bulk data of the character-set-dependent VRs is in (§F.2.2 Note).
    #[error("the bulk data is not UTF-8: byte {offset} is invalid")]
    BulkDataNotUtf8 {
        /// The offset of the first invalid byte.
        offset: usize,
    },

    /// An AT value that is not a tag as eight uppercase hexadecimal digits (§F.2.3).
    #[error("value {index} is not a tag as eight uppercase hexadecimal digits")]
    BadAttributeTag {
        /// The zero-based index of the value.
        index: usize,
    },

    /// A member of a person name object other than `Alphabetic`, `Ideographic` and `Phonetic`
    /// (§F.2.2).
    #[error("value {index} has an unknown component group {name:?}")]
    UnknownPersonNameGroup {
        /// The zero-based index of the value.
        index: usize,
        /// The member's name.
        name: String,
    },

    /// An `Alphabetic` or `Ideographic` group holding the group delimiter `=` (PS3.5 §6.2.1),
    /// which would move the groups after it. (`Phonetic` may hold it: the encoder writes a name
    /// of more than three groups so.)
    #[error("value {index} has the group delimiter '=' in its Alphabetic or Ideographic group")]
    GroupDelimiter {
        /// The zero-based index of the value.
        index: usize,
    },

    /// A value of a multi-valued string VR that holds the value delimiter 05/12 — the backslash,
    /// or the yen sign under `ISO_IR 13` — which would split it in two (§F.2.4; PS3.5 §6.4).
    #[error("value {index} holds the value delimiter 05/12")]
    Backslash {
        /// The zero-based index of the value.
        index: usize,
    },

    /// More than one value for LT, ST, UR or UT, which have one (PS3.5 §6.4).
    #[error("{count} values for a single-valued VR")]
    NotSingleValued {
        /// The number of values.
        count: usize,
    },

    /// Text that the character set of its value cannot encode: the data set's Specific Character
    /// Set (0008,0005) for LO, LT, PN, SH, ST, UC and UT, the default repertoire for the others.
    #[error("value {index} has a character at byte {offset} that its character set cannot encode")]
    Unencodable {
        /// The zero-based index of the value.
        index: usize,
        /// The byte offset of the character in the value's UTF-8 text.
        offset: usize,
    },

    /// A sequence nested deeper than [`JsonDecoder::MAX_DEPTH`].
    #[error("sequences nested deeper than {}", JsonDecoder::MAX_DEPTH)]
    TooDeep,
}

/// Where in the model a [`Malformed::WrongType`] is, as JSON members and indices.
struct Location(&'static str, Option<usize>);

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self(at @ ("Value" | "$"), Some(index)) => write!(f, "{at}[{index}]"),
            Self(at, Some(index)) => write!(f, "Value[{index}].{at}"),
            Self(at, None) => f.write_str(at),
        }
    }
}

/// A tag as the start of an error message, `(0008,1155): `, or nothing.
struct TagPrefix(Option<Tag>);

impl fmt::Display for TagPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(tag) => write!(f, "{tag}: "),
            None => Ok(()),
        }
    }
}

/// What a [`JsonDecoder::bulk_data`] resolver returns when it fails.
type ResolverError = Box<dyn Error + Send + Sync>;

/// The resolver of [`JsonDecoder::bulk_data`].
type Resolver<'r> = dyn Fn(&[(Tag, usize)], Tag, Vr, &str) -> Result<Vec<u8>, ResolverError> + 'r;

/// Why [`JsonDecoder::dataset`], [`JsonDecoder::datasets`], [`JsonDecoder::read_dataset`],
/// [`JsonDecoder::read_datasets`] or [`JsonDecoder::read_results`] failed.
///
/// The messages name the result the problem is in, for [`datasets`](JsonDecoder::datasets),
/// [`read_datasets`](JsonDecoder::read_datasets) and [`read_results`](JsonDecoder::read_results),
/// and the item, as
/// [`JsonError`](super::JsonError)'s do, and end with the place in the text:
/// `$[2] > (0008,1140)[0] > (0008,1155): … at line 1, column 63`.
///
/// The place of a problem of the model is that of the JSON value at fault, where it starts: the
/// value in `Value` at the index the reason names, the `vr` string, a member's value of the
/// wrong type, the string of an `InlineBinary` or a `BulkDataURI`, the `Value` array that is
/// empty or has more values than its VR, the item nested too deep. A problem of an attribute or a
/// member itself — a key that is no tag or out of order, a missing `vr`, an unknown, repeated or
/// conflicting member — is at the opening quote of its key. Text found not to encode once the
/// data set is complete is at the value the reason names, wherever in the text the Specific
/// Character Set (0008,0005) is, and a value read again after the `vr` that came after it is at
/// its own place: the place is always where the value is written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// The text is not JSON (RFC 8259).
    #[error("not JSON at line {line}, column {column}: {reason}")]
    Syntax {
        /// The line, from 1.
        line: usize,
        /// The column, from 1, in characters.
        column: usize,
        /// What is wrong there.
        reason: SyntaxError,
    },

    /// The text is JSON, but not the DICOM JSON Model (PS3.18 §F.2).
    #[error(
        "{}{}{}{reason} at line {line}, column {column}",
        ResultPrefix(*result),
        Steps(path),
        TagPrefix(*tag)
    )]
    Invalid {
        /// The zero-based index of the data set the problem is in, among the results of
        /// [`datasets`](JsonDecoder::datasets), [`read_datasets`](JsonDecoder::read_datasets) or
        /// [`read_results`](JsonDecoder::read_results); `None` for [`dataset`](JsonDecoder::dataset) and
        /// [`read_dataset`](JsonDecoder::read_dataset), and for a problem of the array itself.
        result: Option<usize>,
        /// The item the problem is in: the enclosing `(sequence tag, item index)` steps, with
        /// zero-based indices, outermost first, as the [resolver](JsonDecoder::bulk_data) gets
        /// them; empty at the top level.
        path: Vec<(Tag, usize)>,
        /// The attribute the problem is in, or `None` for a problem of the data set itself, such
        /// as a key that is no tag.
        tag: Option<Tag>,
        /// What is wrong.
        reason: Malformed,
        /// The line of the problem in the text, from 1 (see [above](DecodeError)).
        line: usize,
        /// The column of the problem in the text, from 1, in characters.
        column: usize,
    },

    /// The [resolver](JsonDecoder::bulk_data) failed for a `BulkDataURI`.
    #[error(
        "{}{}{tag}: cannot resolve the BulkDataURI {uri:?} at line {line}, column {column}: {source}",
        ResultPrefix(*result),
        Steps(path)
    )]
    BulkData {
        /// The result the attribute is in, as for [`DecodeError::Invalid`].
        result: Option<usize>,
        /// The item the attribute is in, as for [`DecodeError::Invalid`].
        path: Vec<(Tag, usize)>,
        /// The attribute.
        tag: Tag,
        /// The URI.
        uri: String,
        /// The resolver's error.
        source: ResolverError,
        /// The line of the URI's string in the text, from 1.
        line: usize,
        /// The column of the URI's string in the text, from 1, in characters.
        column: usize,
    },

    /// A `BulkDataURI`, and no [resolver](JsonDecoder::bulk_data) to get its value with.
    #[error(
        "{}{}{tag}: no resolver for the BulkDataURI {uri:?} at line {line}, column {column}",
        ResultPrefix(*result),
        Steps(path)
    )]
    UnresolvedBulkData {
        /// The result the attribute is in, as for [`DecodeError::Invalid`].
        result: Option<usize>,
        /// The item the attribute is in, as for [`DecodeError::Invalid`].
        path: Vec<(Tag, usize)>,
        /// The attribute.
        tag: Tag,
        /// The URI.
        uri: String,
        /// The line of the URI's string in the text, from 1.
        line: usize,
        /// The column of the URI's string in the text, from 1, in characters.
        column: usize,
    },

    /// Reading the text failed: the error of the [`io::Read`] given to
    /// [`JsonDecoder::read_dataset`], [`JsonDecoder::read_datasets`] or
    /// [`JsonDecoder::read_results`].
    #[error("cannot read the JSON text: {0}")]
    Io(#[from] io::Error),
}

impl DecodeError {
    /// The error, as one in result `index` of an array of data sets: a problem of the model or
    /// of a `BulkDataURI` gets the index; a syntax or I/O error, which no result has, is as is.
    fn in_result(mut self, index: usize) -> Self {
        if let Self::Invalid { result, .. }
        | Self::BulkData { result, .. }
        | Self::UnresolvedBulkData { result, .. } = &mut self
        {
            *result = Some(index);
        }
        self
    }
}

/// The result an error is in as the start of its message, `$[2] > `, or nothing.
struct ResultPrefix(Option<usize>);

impl fmt::Display for ResultPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(index) => write!(f, "$[{index}] > "),
            None => Ok(()),
        }
    }
}

/// Decodes the DICOM JSON Model (PS3.18 §F.2) into data sets: the inverse of [`Json`](super::Json).
///
/// [`dataset`](Self::dataset) decodes a JSON object, one data set; [`datasets`](Self::datasets)
/// the array of them that a search returns (§F.2.1). Both decode text held whole, which strings
/// are borrowed from while the data sets are built; [`read_dataset`](Self::read_dataset) and
/// [`read_datasets`](Self::read_datasets) decode the same from an [`io::Read`], with a buffer of a
/// fixed size, and do not hold the text whole; [`read_results`](Self::read_results) decodes the
/// results of the array one at a time, and does not hold them all.
///
/// # Values
/// Each attribute becomes the data element of its tag and `vr`, with the value field its values
/// are encoded in (PS3.5 §6.2), built as is: whether a value conforms to its VR's format — a date
/// that is no date, a UI with letters — is validation's concern, not the decoding's, and what the
/// encoder writes of such a value comes back.
/// - **Strings**: the values joined with the backslash, each `null` or `""` an empty value, and
///   the field padded to even length (a space, NUL for UI). Text of LO, LT, PN, SH, ST, UC and UT
///   is encoded in the data set's Specific Character Set (0008,0005) as the JSON has it, which
///   records the source encoding (§F.2.2), or in an item without its own in the enclosing data
///   set's (PS3.3 §C.12.1.1.2); the other VRs in the default repertoire. Under ISO 2022 code
///   extensions ([`CodeExtensions`](crate::object::CodeExtensions)) text is encoded with the escape
///   sequences that type describes, PN's resets at `^` and `=` included. Under several values
///   that are not all ISO 2022 terms, text is encoded in the repertoire value 1 names if it is
///   an ISO 2022 term, as the encoder decodes it, and else must be ASCII. Text the set cannot
///   encode is [`Malformed::Unencodable`]: nothing is replaced. (The encoder writes no such text:
///   what it cannot decode it writes as `InlineBinary`, below.) LT, ST, UR and UT have one
///   value, which may hold a backslash; in the others a value holding a character encoded as the
///   delimiter 05/12 is [`Malformed::Backslash`] (§F.2.4).
/// - **Person names** (PN): the component groups joined with `=`, the empty ones at the end left
///   out; `null` or `{}` is an empty value. A group is taken as written: `{"Alphabetic":"^"}`,
///   which the encoder does not write (a group of component delimiters alone is empty to it,
///   PS3.5 §7.4.1), decodes as `^`.
/// - **Numbers**: DS and IS as the number's text as written (no digit is lost to a conversion),
///   or as the string. US, SS, UL and SL must be integers in their range; SV and UV integers,
///   as JSON numbers or strings, in the full 64-bit range. FL and FD are the nearest value of the
///   type, and the strings `"NaN"`, `"Infinity"` and `"-Infinity"` that the encoder writes for
///   what no JSON number is; which NaN a value was is not recorded, so it comes back as the
///   type's default NaN.
/// - **Attribute tags** (AT): eight uppercase hexadecimal digits each.
/// - **Sequences** (SQ): an item per object, `{}` an empty item.
/// - **Binary** (OB, OD, OF, OL, OV, OW, UN): `InlineBinary` decoded from base64, little endian as
///   the object model holds them. A Pixel Data (7FE0,0010) of OB or OW whose bytes are an item
///   stream as encapsulated Pixel Data is encoded (PS3.5 Annex A.4) — a Basic Offset Table item
///   whose length is a multiple of four, fragment items of defined length, and a Sequence
///   Delimitation Item of length zero that ends the bytes — is
///   [`Value::Encapsulated`], the form the encoder writes it in; any other is native.
/// - **`InlineBinary` under any other VR but SQ**: the value field, as is — no character set
///   translation, no padding added. §F.2.2 allows `InlineBinary` only for the binary VRs; this
///   departs from it to be the inverse of [`Json::lossless`](super::Json::lossless), which
///   writes text that does not decode, binary values of partial length, text with a value that
///   ends with a NUL (but UI), and PN values with an empty last component group, a component
///   with leading or trailing spaces, or a group of component delimiters `^` only so, under
///   their own VR. Under SQ it is
///   [`Malformed::NotAllowed`].
/// - **`BulkDataURI`**: the bytes the [resolver](Self::bulk_data) returns, taken like
///   `InlineBinary` for the binary VRs (UN too: its source bytes are kept, §F.2.2 Note); for LT,
///   ST, UC and UT as UTF-8 text (§F.2.2 Note), encoded like the strings of `Value`; and as the
///   value field, already encoded, for the others (DS, FL, FD, IS, SL, SS, SV, UL, US, UV).
///
/// Group Length (gggg,0000) is not in the model, and not in what is decoded (§F.2.2); a writer
/// computes it where it is wanted.
///
/// # Strictness
/// A text that departs from §F.2 fails with [`DecodeError::Invalid`] — see [`Malformed`] for the
/// cases — and one that is not JSON with [`DecodeError::Syntax`], both at a line and column of the
/// text ([`DecodeError`] says which). Of the problems of structure and type, the first in the
/// text is reported; text that the character set cannot encode, and a value holding the
/// delimiter, are found when the data set holding them is complete. The forms the encoder writes
/// for values the model cannot hold are accepted, so that what it encodes decodes back: DS and
/// IS as strings (Table F.2.3-1 permits them), FL and FD as the strings for NaN and the
/// infinities (which the table does not), a `Phonetic` group holding `=` for a name of more than
/// three groups, the VR it writes for a value of a kind the element's VR cannot hold, and
/// `InlineBinary` under a VR other than the binary ones (which §F.2.2 does not allow).
/// Sequences may nest [`MAX_DEPTH`](Self::MAX_DEPTH) deep; the reading itself does not recurse
/// on anything but them, however deep the JSON nests.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::json::{DecodeError, JsonDecoder, Malformed};
///
/// let set = JsonDecoder::new().dataset(
///     r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^JOHN"}]},"00280010":{"vr":"US","Value":[512]}}"#,
/// )?;
/// assert_eq!(set.get(tags::PATIENT_NAME).and_then(|e| e.value_bytes()), Some(&b"DOE^JOHN"[..]));
/// assert_eq!(set.get(tags::ROWS).unwrap().as_u16s()?.as_ref(), [512]);
///
/// // Not the model: a US value out of range.
/// let error = JsonDecoder::new().dataset(r#"{"00280010":{"vr":"US","Value":[70000]}}"#).unwrap_err();
/// assert!(matches!(
///     error,
///     DecodeError::Invalid {
///         tag: Some(tags::ROWS),
///         reason: Malformed::OutOfRange { index: 0 },
///         line: 1,
///         column: 33,
///         ..
///     }
/// ));
/// assert_eq!(
///     error.to_string(),
///     "(0028,0010): value 0 is out of range for the VR at line 1, column 33"
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Default)]
pub struct JsonDecoder<'r> {
    bulk_data: Option<&'r Resolver<'r>>,
}

impl fmt::Debug for JsonDecoder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonDecoder")
            .field("bulk_data", &self.bulk_data.is_some())
            .finish()
    }
}

impl<'r> JsonDecoder<'r> {
    /// How deep sequences may nest: 128, the depth `dcmkit::parser::TokenReader::MAX_DEPTH`
    /// allows a binary data set (256 levels, a sequence and its item one each). Deeper is
    /// [`Malformed::TooDeep`]. The bound keeps the decoding's stack, and that of whatever walks
    /// the data set it returns, bounded on hostile input.
    pub const MAX_DEPTH: usize = 128;

    /// A decoder without a `BulkDataURI` resolver: a `BulkDataURI` fails with
    /// [`DecodeError::UnresolvedBulkData`].
    #[must_use]
    pub const fn new() -> Self {
        Self { bulk_data: None }
    }

    /// Resolves each `BulkDataURI` with `resolver` (PS3.18 §F.2.6), called with the path to the
    /// item that holds the attribute (the enclosing `(sequence tag, item index)` steps,
    /// outermost first, as [`Json::bulk_data`](super::Json::bulk_data) gives them; empty at the
    /// top level), its tag, its VR, and the URI.
    ///
    /// It returns the value field: binary values in little-endian order, as `InlineBinary` would
    /// carry them, and DS and IS text in the default repertoire. Text of LT, ST, UC and UT is
    /// UTF-8 instead (§F.2.2 Note; SH, LO and PN have no `BulkDataURI`): it is encoded in the data
    /// set's Specific Character Set as the strings of `Value` are, so bytes that are not UTF-8 are
    /// [`Malformed::BulkDataNotUtf8`] and a character the set lacks is
    /// [`Malformed::Unencodable`]; a UC is split into values on the backslash. (The encoder's
    /// [`Json::bulk_data`](super::Json::bulk_data) hands over the element as it is, in its own
    /// character set: whoever serves the bulk data converts it.) An error of the resolver fails the
    /// decoding with [`DecodeError::BulkData`].
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::json::JsonDecoder;
    ///
    /// let text = r#"{"7FE00010":{"vr":"OW","BulkDataURI":"https://example.com/bulk/pixels"}}"#;
    /// let set = JsonDecoder::new()
    ///     .bulk_data(&|path, tag, vr, uri| {
    ///         assert_eq!((path, tag, vr), (&[][..], tags::PIXEL_DATA, Vr::Ow));
    ///         match uri {
    ///             "https://example.com/bulk/pixels" => Ok(vec![0; 6]),
    ///             _ => Err("not found".into()),
    ///         }
    ///     })
    ///     .dataset(text)?;
    /// assert_eq!(set.get(tags::PIXEL_DATA).and_then(|e| e.value_bytes()), Some(&[0; 6][..]));
    /// # Ok::<(), dcmkit::object::json::DecodeError>(())
    /// ```
    #[must_use]
    #[allow(
        clippy::type_complexity,
        reason = "the resolver's signature, spelled out where its documentation is"
    )]
    pub fn bulk_data(
        mut self,
        resolver: &'r dyn Fn(
            &[(Tag, usize)],
            Tag,
            Vr,
            &str,
        ) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>>,
    ) -> Self {
        self.bulk_data = Some(resolver);
        self
    }

    /// Decodes `text`, a JSON object, into the data set it represents (§F.2.2).
    pub fn dataset(&self, text: &str) -> Result<Dataset<'static>, DecodeError> {
        self.decode_dataset(Slice::new(text))
    }

    /// Decodes the JSON object `reader` reads into the data set it represents (§F.2.2), as
    /// [`dataset`](Self::dataset) does, and with the same errors; the bytes must be UTF-8
    /// (RFC 8259 §8.1), else they are [`SyntaxError::InvalidUtf8`], and an error of `reader` is
    /// [`DecodeError::Io`].
    ///
    /// The text is not held whole: it is read through a buffer of a fixed size (`reader` need
    /// not be buffered), and what is held of it is one string or number at a time, but for an
    /// `InlineBinary`, which is decoded from base64 as it is read, and for a value member that
    /// comes before the `vr` of its attribute, which is kept as it is written until the `vr`
    /// says how to read it. The data set it decodes to is held whole. The reading stops at the
    /// first error, and at the end of the value but for the whitespace after it: the rest is read
    /// to the end, to check there is no more. To bound how much is read, give a reader that ends
    /// there, such as [`Read::take`](io::Read::take): what is beyond the bound is then the end of
    /// the text, [`SyntaxError::UnexpectedEnd`] if it cuts the value short.
    ///
    /// # Examples
    /// ```
    /// use std::io::Read;
    ///
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::json::{DecodeError, JsonDecoder, SyntaxError};
    ///
    /// let text = br#"{"00280010":{"vr":"US","Value":[512]}}"#;
    /// let set = JsonDecoder::new().read_dataset(&text[..])?;
    /// assert_eq!(set.get(tags::ROWS).unwrap().as_u16s()?.as_ref(), [512]);
    ///
    /// // At most 16 bytes: the text is cut short.
    /// let error = JsonDecoder::new().read_dataset((&text[..]).take(16)).unwrap_err();
    /// assert!(matches!(error, DecodeError::Syntax { reason: SyntaxError::UnexpectedEnd, .. }));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn read_dataset<R: io::Read>(
        &self,
        mut reader: R,
    ) -> Result<Dataset<'static>, DecodeError> {
        self.decode_dataset(Stream::new(&mut reader as &mut dyn io::Read))
    }

    fn decode_dataset<'t, S: Source<'t>>(
        &self,
        source: S,
    ) -> Result<Dataset<'static>, DecodeError> {
        let mut decoding = Decoding::new(Reader::new(source)?, self.bulk_data);
        decoding.expect_object("$", None)?;
        let elements = decoding.dataset()?;
        decoding.reader.finish()?;
        finish(
            elements,
            Charset::known(SpecificCharacterSet::Default),
            &mut Vec::new(),
        )
    }

    /// Decodes `text`, a JSON array of objects, into the data sets they represent, in order: the
    /// multiple results of a search (§F.2.1).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::json::JsonDecoder;
    ///
    /// let sets = JsonDecoder::new().datasets(
    ///     r#"[{"0020000D":{"vr":"UI","Value":["1.2.3"]}},{"0020000D":{"vr":"UI","Value":["1.2.4"]}}]"#,
    /// )?;
    /// assert_eq!(sets.len(), 2);
    /// assert_eq!(
    ///     sets[1].get(tags::STUDY_INSTANCE_UID).and_then(|e| e.value_bytes()),
    ///     Some(&b"1.2.4\0"[..])
    /// );
    /// # Ok::<(), dcmkit::object::json::DecodeError>(())
    /// ```
    pub fn datasets(&self, text: &str) -> Result<Vec<Dataset<'static>>, DecodeError> {
        self.decode_datasets(Slice::new(text))
    }

    /// Decodes the JSON array of objects `reader` reads into the data sets they represent, in
    /// order (§F.2.1), as [`datasets`](Self::datasets) does, and with the same errors; it reads
    /// as [`read_dataset`](Self::read_dataset) does. The data sets are held whole: to hold one
    /// at a time, take them from [`read_results`](Self::read_results), which this collects.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::json::JsonDecoder;
    ///
    /// let text = br#"[{"0020000D":{"vr":"UI","Value":["1.2.3"]}},{}]"#;
    /// let sets = JsonDecoder::new().read_datasets(&text[..])?;
    /// assert_eq!(sets.len(), 2);
    /// # Ok::<(), dcmkit::object::json::DecodeError>(())
    /// ```
    pub fn read_datasets<R: io::Read>(
        &self,
        mut reader: R,
    ) -> Result<Vec<Dataset<'static>>, DecodeError> {
        self.read_results(&mut reader as &mut dyn io::Read)
            .collect()
    }

    /// The data sets of the JSON array of objects `reader` reads, the multiple results of a
    /// search (PS3.18 §F.2.1), decoded one at a time as the iterator is advanced: each item is
    /// the next result, or the error that ends the reading. It reads as
    /// [`read_dataset`](Self::read_dataset) does, and holds the data set of one result at a
    /// time, so that a large search response is decoded without holding all its results; nothing
    /// is read before the first call to [`next`](Iterator::next). Collected, the results are those
    /// of [`read_datasets`](Self::read_datasets) and [`datasets`](Self::datasets), and the first
    /// error is theirs; text held whole is read with `text.as_bytes()`.
    ///
    /// The first call reads the opening `[`, and fails if the text is no array: with
    /// [`Malformed::WrongType`] if it is JSON, or with [`DecodeError::Syntax`] if it is not, in
    /// no result (`result` is `None`), as for the array's other problems.
    /// A problem of the model in a result, or of its `BulkDataURI`, names it in `result`, from 0.
    /// The closing `]` ends the iteration once nothing but whitespace is found to follow it; else
    /// the error of the text that follows is the last item. An error is the last item: the
    /// reading stops there, and the iterator returns `None` from then on, without trying to read
    /// the results after a bad one.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::json::{DecodeError, JsonDecoder, Malformed};
    ///
    /// let text = br#"[{"0020000D":{"vr":"UI","Value":["1.2.3"]}},{"0020000D":{"vr":"UI","Value":["1.2.4"]}}]"#;
    /// let mut uids = Vec::new();
    /// for result in JsonDecoder::new().read_results(&text[..]) {
    ///     let set = result?;
    ///     uids.push(set.get(tags::STUDY_INSTANCE_UID).ok_or("missing")?.strings()?.concat());
    /// }
    /// assert_eq!(uids, ["1.2.3", "1.2.4"]);
    ///
    /// // The second result is not the model, a US value out of range: the reading stops there.
    /// let text = br#"[{},{"00280010":{"vr":"US","Value":[70000]}},{}]"#;
    /// let mut results = JsonDecoder::new().read_results(&text[..]);
    /// assert!(results.next().ok_or("no result")?.is_ok());
    /// assert!(matches!(
    ///     results.next(),
    ///     Some(Err(DecodeError::Invalid {
    ///         result: Some(1),
    ///         reason: Malformed::OutOfRange { index: 0 },
    ///         ..
    ///     }))
    /// ));
    /// assert!(results.next().is_none());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn read_results<R: io::Read>(&self, reader: R) -> ReadResults<'r, R> {
        ReadResults(Results::new(Stream::new(reader), self.bulk_data))
    }

    fn decode_datasets<'t, S: Source<'t>>(
        &self,
        source: S,
    ) -> Result<Vec<Dataset<'static>>, DecodeError> {
        Results::new(source, self.bulk_data).collect()
    }
}

/// The data sets of the results of a search (PS3.18 §F.2.1), decoded from an [`io::Read`] one at
/// a time: what [`JsonDecoder::read_results`] returns.
///
/// Each item is the next result's data set, or the error that ends the reading, after which
/// there are no more.
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct ReadResults<'r, R>(Results<'r, Stream<R>>);

impl<R: io::Read> Iterator for ReadResults<'_, R> {
    type Item = Result<Dataset<'static>, DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}

impl<R: io::Read> FusedIterator for ReadResults<'_, R> {}

impl<R> fmt::Debug for ReadResults<'_, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadResults")
            .field("bulk_data", &self.0.bulk_data.is_some())
            .finish_non_exhaustive()
    }
}

/// The reading of the results of a search, an array of data sets (§F.2.1), from any source: one
/// data set per call to [`next`](Iterator::next), until the end of the array or an error.
struct Results<'r, S> {
    bulk_data: Option<&'r Resolver<'r>>,
    state: ResultsState<'r, S>,
}

/// Where the reading of [`Results`] is.
enum ResultsState<'r, S> {
    /// Nothing is read.
    Start(S),
    /// Within the array: `first` is `true` before its first value, and `index` is the index of
    /// the next result.
    Array {
        decoding: Decoding<'r, S>,
        first: bool,
        index: usize,
    },
    /// At the end of the array, or after an error.
    Done,
}

impl<'t, 'r, S: Source<'t>> Results<'r, S> {
    const fn new(source: S, bulk_data: Option<&'r Resolver<'r>>) -> Self {
        Self {
            bulk_data,
            state: ResultsState::Start(source),
        }
    }

    /// Reads the next result: its data set, or `None` at the end of the array, with nothing but
    /// whitespace after it. The state is [`Done`](ResultsState::Done) unless a data set is
    /// returned, so that nothing is read after the end or an error.
    fn read_next(&mut self) -> Result<Option<Dataset<'static>>, DecodeError> {
        let (mut decoding, mut first, index) =
            match std::mem::replace(&mut self.state, ResultsState::Done) {
                ResultsState::Done => return Ok(None),
                ResultsState::Start(source) => (self.open(source)?, true, 0),
                ResultsState::Array {
                    decoding,
                    first,
                    index,
                } => (decoding, first, index),
            };
        if !decoding.reader.next_item(&mut first)? {
            decoding.reader.finish()?;
            return Ok(None);
        }
        let set = decoding
            .expect_object("$", Some(index))
            .and_then(|()| decoding.dataset())
            .and_then(|elements| {
                finish(
                    elements,
                    Charset::known(SpecificCharacterSet::Default),
                    &mut Vec::new(),
                )
            })
            .map_err(|error| error.in_result(index))?;
        // A long string of this result is not held across the next ones.
        decoding.reader.bound_scratch();
        self.state = ResultsState::Array {
            decoding,
            first,
            index: index.saturating_add(1),
        };
        Ok(Some(set))
    }

    /// Starts reading `source`, and reads the `[` that opens the array.
    fn open(&self, source: S) -> Result<Decoding<'r, S>, DecodeError> {
        let mut decoding = Decoding::new(Reader::new(source)?, self.bulk_data);
        let found = decoding.reader.peek()?;
        if found != JsonKind::Array {
            let at = decoding.reader.position()?;
            return Err(decoding.invalid(at, None, wrong_type("$", None, "an array", found)));
        }
        decoding.reader.begin_array()?;
        Ok(decoding)
    }
}

impl<'t, S: Source<'t>> Iterator for Results<'_, S> {
    type Item = Result<Dataset<'static>, DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.read_next().transpose()
    }
}

const fn wrong_type(
    at: &'static str,
    index: Option<usize>,
    expected: &'static str,
    found: JsonKind,
) -> Malformed {
    Malformed::WrongType {
        at,
        index,
        expected,
        found,
    }
}

/// An attribute as read, before its text is encoded: that needs the data set's Specific
/// Character Set, which may come after it (an item of (0004,1220) comes before (0008,0005)).
struct Pending<'t> {
    tag: Tag,
    vr: Vr,
    value: PendingValue<'t>,
}

enum PendingValue<'t> {
    /// No value (§F.2.5).
    Empty,
    /// The values of a string VR, `None` for an empty one, each with its place in the text, for
    /// the errors of encoding it.
    Text(Vec<(Option<Cow<'t, str>>, Position)>),
    /// The value field.
    Bytes(Vec<u8>),
    /// The items of a sequence.
    Items(Vec<Vec<Pending<'t>>>),
    /// Encapsulated Pixel Data.
    Encapsulated(EncapsulatedPixelData<'static>),
}

/// The error `reason` of attribute `tag` (or of the data set, if `None`) at `at`, in the item at
/// `path`.
fn invalid(
    path: &[(Tag, usize)],
    at: Position,
    tag: Option<Tag>,
    reason: Malformed,
) -> DecodeError {
    DecodeError::Invalid {
        result: None,
        path: path.to_vec(),
        tag,
        reason,
        line: at.line,
        column: at.column,
    }
}

/// The members of an attribute object that hold its value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Member {
    Value,
    InlineBinary,
    BulkDataUri,
}

impl Member {
    const fn name(self) -> &'static str {
        match self {
            Self::Value => "Value",
            Self::InlineBinary => "InlineBinary",
            Self::BulkDataUri => "BulkDataURI",
        }
    }
}

/// The members of an attribute object read so far; `C` is what the source captures.
struct Scan<'t, C> {
    /// Before the first member.
    first: bool,
    vr: Option<Vr>,
    /// The value member, read, or skipped because it came before `vr`.
    value: Option<(Member, Slot<'t, C>)>,
}

/// A value member as [`Scan`] has it.
enum Slot<'t, C> {
    /// Read.
    Read(PendingValue<'t>),
    /// Skipped, and captured to read once the VR is known.
    At(Captured<C>),
}

/// The VRs whose value is `InlineBinary` and never `Value` (§F.2.2).
const fn is_binary(vr: Vr) -> bool {
    matches!(
        vr,
        Vr::Ob | Vr::Od | Vr::Of | Vr::Ol | Vr::Ov | Vr::Ow | Vr::Un
    )
}

/// The reading state: the reader of the text, the resolver, and the path to the current item.
struct Decoding<'r, S> {
    reader: Reader<S>,
    bulk_data: Option<&'r Resolver<'r>>,
    path: Vec<(Tag, usize)>,
}

impl<'t, 'r, S: Source<'t>> Decoding<'r, S> {
    const fn new(reader: Reader<S>, bulk_data: Option<&'r Resolver<'r>>) -> Self {
        Self {
            reader,
            bulk_data,
            path: Vec::new(),
        }
    }

    /// The error `reason` of attribute `tag` (or of the data set, if `None`) at `at`.
    fn invalid(&self, at: Position, tag: Option<Tag>, reason: Malformed) -> DecodeError {
        invalid(&self.path, at, tag, reason)
    }

    /// Fails unless an object comes next: a data set or item at `at`, `index`.
    fn expect_object(&mut self, at: &'static str, index: Option<usize>) -> Result<(), DecodeError> {
        let found = self.reader.peek()?;
        if found == JsonKind::Object {
            Ok(())
        } else {
            let place = self.reader.position()?;
            Err(self.invalid(place, None, wrong_type(at, index, "an object", found)))
        }
    }

    /// Fails unless a value of `kind` comes next, at the member `at` of attribute `tag`; returns
    /// where it starts.
    fn expect(
        &mut self,
        tag: Tag,
        at: &'static str,
        index: Option<usize>,
        kind: JsonKind,
    ) -> Result<Position, DecodeError> {
        let found = self.reader.peek()?;
        let place = self.reader.position()?;
        if found == kind {
            Ok(place)
        } else {
            let expected = match kind {
                JsonKind::Object => "an object",
                JsonKind::Array => "an array",
                JsonKind::String => "a string",
                JsonKind::Number => "a number",
                JsonKind::Boolean => "a boolean",
                JsonKind::Null => "null",
            };
            Err(self.invalid(place, Some(tag), wrong_type(at, index, expected, found)))
        }
    }

    // The reading recurses through `dataset`, `attribute`, `value` and `sequence` once per
    // sequence level; everything else they do is in functions of their own, so that the frames
    // that pile up stay small.

    /// A data set object, which comes next: its attributes, keyed by tag in ascending order
    /// (§F.2.2).
    fn dataset(&mut self) -> Result<Vec<Pending<'t>>, DecodeError> {
        self.reader.begin_object()?;
        let mut elements: Vec<Pending<'t>> = Vec::new();
        let mut first = true;
        while let Some((tag, key)) = self.next_tag(&mut first, elements.last().map(|e| e.tag))? {
            let element = self.attribute(tag, key)?;
            elements.push(element);
        }
        Ok(elements)
    }

    /// The tag of the next attribute of a data set object, after `previous`, with the place of
    /// its key, or `None` at its end.
    fn next_tag(
        &mut self,
        first: &mut bool,
        previous: Option<Tag>,
    ) -> Result<Option<(Tag, Position)>, DecodeError> {
        let tag = |key: &str| parse_tag(key).ok_or_else(|| key.to_owned());
        let Some((tag, at)) = self.reader.next_key(first, tag)? else {
            return Ok(None);
        };
        let tag = tag.map_err(|key| self.invalid(at, None, Malformed::BadKey { key }))?;
        if let Some(previous) = previous {
            if tag == previous {
                return Err(self.invalid(at, Some(tag), Malformed::DuplicateKey));
            }
            if tag < previous {
                return Err(self.invalid(at, Some(tag), Malformed::KeyOrder { previous }));
            }
        }
        if tag.is_group_length() {
            return Err(self.invalid(at, Some(tag), Malformed::GroupLength));
        }
        if tag.group == tags::ITEM.group {
            return Err(self.invalid(at, Some(tag), Malformed::ItemTag));
        }
        let found = self.reader.peek()?;
        if found != JsonKind::Object {
            let place = self.reader.position()?;
            return Err(self.invalid(
                place,
                Some(tag),
                wrong_type("attribute", None, "an attribute object", found),
            ));
        }
        self.reader.begin_object()?;
        Ok(Some((tag, at)))
    }

    /// The attribute object of `tag`, whose key is at `key`, after its `{`.
    fn attribute(&mut self, tag: Tag, key: Position) -> Result<Pending<'t>, DecodeError> {
        let mut scan = Scan {
            first: true,
            vr: None,
            value: None,
        };
        while let Some((member, vr)) = self.next_member(tag, &mut scan)? {
            let value = self.value(tag, vr, member)?;
            scan.value = Some((member, Slot::Read(value)));
        }
        let vr = scan
            .vr
            .ok_or_else(|| self.invalid(key, Some(tag), Malformed::MissingVr))?;
        let value = match scan.value {
            Some((_, Slot::Read(value))) => value,
            Some((member, Slot::At(captured))) => {
                self.reader.replay(captured);
                let value = self.value(tag, vr, member);
                self.reader.end_replay();
                value?
            }
            None if vr == Vr::Sq => PendingValue::Items(Vec::new()),
            None => PendingValue::Empty,
        };
        Ok(Pending { tag, vr, value })
    }

    /// Reads the members of the attribute object of `tag` up to the next value member that can
    /// be read now, which comes next, and returns it with the VR; or to the end, returning `None`.
    /// A value member before `vr` is skipped, and recorded in `scan` to come back to.
    fn next_member(
        &mut self,
        tag: Tag,
        scan: &mut Scan<'t, S::Captured>,
    ) -> Result<Option<(Member, Vr)>, DecodeError> {
        // The value member a name is, `None` for `vr`, or the name if it is no member.
        let member = |name: &str| match name {
            "vr" => Ok(None),
            "Value" => Ok(Some(Member::Value)),
            "InlineBinary" => Ok(Some(Member::InlineBinary)),
            "BulkDataURI" => Ok(Some(Member::BulkDataUri)),
            _ => Err(name.to_owned()),
        };
        while let Some((name, at)) = self.reader.next_key(&mut scan.first, member)? {
            let member = match name {
                Ok(None) => {
                    if scan.vr.is_some() {
                        return Err(self.duplicate_member(at, tag, "vr"));
                    }
                    scan.vr = Some(self.vr(tag)?);
                    continue;
                }
                Ok(Some(member)) => member,
                Err(name) => {
                    return Err(self.invalid(at, Some(tag), Malformed::UnknownMember { name }));
                }
            };
            match &scan.value {
                Some((seen, _)) if *seen == member => {
                    return Err(self.duplicate_member(at, tag, member.name()));
                }
                Some(_) => return Err(self.invalid(at, Some(tag), Malformed::ConflictingValues)),
                None => {}
            }
            if let Some(vr) = scan.vr {
                return Ok(Some((member, vr)));
            }
            let captured = self.reader.capture_value()?;
            scan.value = Some((member, Slot::At(captured)));
        }
        Ok(None)
    }

    /// The `vr` of attribute `tag`, which comes next.
    fn vr(&mut self, tag: Tag) -> Result<Vr, DecodeError> {
        let at = self.expect(tag, "vr", None, JsonKind::String)?;
        let vr = |code: &str| {
            <[u8; 2]>::try_from(code.as_bytes())
                .ok()
                .and_then(Vr::from_code)
                .ok_or_else(|| code.to_owned())
        };
        self.reader
            .string_in(vr)?
            .map_err(|vr| self.invalid(at, Some(tag), Malformed::UnknownVr { vr }))
    }

    fn duplicate_member(&self, at: Position, tag: Tag, name: &str) -> DecodeError {
        self.invalid(
            at,
            Some(tag),
            Malformed::DuplicateMember {
                name: name.to_owned(),
            },
        )
    }

    /// The value member `member` of attribute `tag` of VR `vr`, which comes next.
    fn value(&mut self, tag: Tag, vr: Vr, member: Member) -> Result<PendingValue<'t>, DecodeError> {
        if member == Member::Value && vr == Vr::Sq {
            self.sequence(tag)
        } else {
            self.leaf_value(tag, vr, member)
        }
    }

    /// The `Value` array of sequence `tag`, which comes next: an item per object.
    fn sequence(&mut self, tag: Tag) -> Result<PendingValue<'t>, DecodeError> {
        let at = self.expect(tag, "Value", None, JsonKind::Array)?;
        self.reader.begin_array()?;
        let mut items = Vec::new();
        let mut first = true;
        while self.next_item_object(tag, &mut first, items.len())? {
            let item = self.dataset()?;
            self.path.pop();
            items.push(item);
        }
        if items.is_empty() {
            return Err(self.invalid(at, Some(tag), Malformed::EmptyValue { member: "Value" }));
        }
        Ok(PendingValue::Items(items))
    }

    /// Reads up to item `index` of sequence `tag` and enters it, returning `true`; or reads the
    /// end of the array and returns `false`.
    fn next_item_object(
        &mut self,
        tag: Tag,
        first: &mut bool,
        index: usize,
    ) -> Result<bool, DecodeError> {
        if !self.reader.next_item(first)? {
            return Ok(false);
        }
        let found = self.reader.peek()?;
        let at = self.reader.position()?;
        if found != JsonKind::Object {
            return Err(self.invalid(
                at,
                Some(tag),
                wrong_type("Value", Some(index), "an item object", found),
            ));
        }
        if self.path.len() >= JsonDecoder::MAX_DEPTH {
            return Err(self.invalid(at, Some(tag), Malformed::TooDeep));
        }
        self.path.push((tag, index));
        Ok(true)
    }

    /// A value member other than the `Value` of a sequence, which comes next.
    fn leaf_value(
        &mut self,
        tag: Tag,
        vr: Vr,
        member: Member,
    ) -> Result<PendingValue<'t>, DecodeError> {
        let allowed = match member {
            Member::Value => !is_binary(vr),
            // Beyond §F.2.2's binary VRs: the form `Json::lossless` writes. Never SQ, whose
            // value is items.
            Member::InlineBinary => vr != Vr::Sq,
            Member::BulkDataUri => allows_bulk_data(vr),
        };
        if !allowed {
            let at = self.reader.position()?;
            return Err(self.invalid(
                at,
                Some(tag),
                Malformed::NotAllowed {
                    member: member.name(),
                    vr,
                },
            ));
        }
        match member {
            Member::Value => self.values(tag, vr),
            Member::InlineBinary => {
                let at = self.expect(tag, "InlineBinary", None, JsonKind::String)?;
                // Decoded as it is read: the text is not held.
                let mut base64 = Base64::default();
                self.reader.string_with(&mut |text| base64.push(text))?;
                if base64.length == 0 {
                    return Err(self.invalid(
                        at,
                        Some(tag),
                        Malformed::EmptyValue {
                            member: "InlineBinary",
                        },
                    ));
                }
                let bytes = base64
                    .finish()
                    .map_err(|offset| self.invalid(at, Some(tag), Malformed::Base64 { offset }))?;
                Ok(binary(tag, vr, bytes))
            }
            Member::BulkDataUri => {
                let at = self.expect(tag, "BulkDataURI", None, JsonKind::String)?;
                let uri = self.reader.string()?.into_owned();
                let Some(resolver) = self.bulk_data else {
                    return Err(DecodeError::UnresolvedBulkData {
                        result: None,
                        path: self.path.clone(),
                        tag,
                        uri,
                        line: at.line,
                        column: at.column,
                    });
                };
                match resolver(&self.path, tag, vr, &uri) {
                    Ok(bytes) if is_binary(vr) => Ok(binary(tag, vr, bytes)),
                    Ok(bytes) if vr.uses_specific_character_set() => {
                        self.bulk_text(at, tag, vr, bytes)
                    }
                    Ok(bytes) => Ok(PendingValue::Bytes(bytes)),
                    Err(source) => Err(DecodeError::BulkData {
                        result: None,
                        path: self.path.clone(),
                        tag,
                        uri,
                        source,
                        line: at.line,
                        column: at.column,
                    }),
                }
            }
        }
    }

    /// The bulk data of a character-set-dependent VR: UTF-8 (§F.2.2 Note), whose values are
    /// encoded in the data set's character set as those of `Value` are. A multi-valued VR's are
    /// split on the backslash, as in a value field. `at` is the place of the `BulkDataURI`, which
    /// the values have for their errors.
    fn bulk_text(
        &self,
        at: Position,
        tag: Tag,
        vr: Vr,
        bytes: Vec<u8>,
    ) -> Result<PendingValue<'t>, DecodeError> {
        let text = String::from_utf8(bytes).map_err(|error| {
            self.invalid(
                at,
                Some(tag),
                Malformed::BulkDataNotUtf8 {
                    offset: error.utf8_error().valid_up_to(),
                },
            )
        })?;
        let values = if vr.is_backslash_delimited() {
            text.split('\\')
                .map(|value| (Some(Cow::Owned(value.to_owned())), at))
                .collect()
        } else {
            vec![(Some(Cow::Owned(text)), at)]
        };
        Ok(PendingValue::Text(values))
    }

    /// The `Value` array of attribute `tag` of VR `vr`, neither binary nor SQ, which comes next.
    fn values(&mut self, tag: Tag, vr: Vr) -> Result<PendingValue<'t>, DecodeError> {
        let array = self.expect(tag, "Value", None, JsonKind::Array)?;
        self.reader.begin_array()?;
        let value = match vr {
            Vr::Pn => self.texts(array, tag, vr, Self::person_name)?,
            Vr::Ds | Vr::Is => {
                self.texts(array, tag, vr, |decoding, tag, index, at| {
                    match decoding.reader.peek()? {
                        JsonKind::Number => Ok(Some(decoding.reader.number()?)),
                        JsonKind::String => Ok(Some(decoding.reader.string()?)),
                        JsonKind::Null => decoding.reader.literal().map(|_| None),
                        found => Err(decoding.invalid(
                            at,
                            Some(tag),
                            wrong_type("Value", Some(index), "a number, a string or null", found),
                        )),
                    }
                })?
            }
            Vr::At => self.binary_values(|decoding, index, at, out| {
                decoding.expect(tag, "Value", Some(index), JsonKind::String)?;
                let parsed = decoding.reader.string_in(parse_tag)?.ok_or_else(|| {
                    decoding.invalid(at, Some(tag), Malformed::BadAttributeTag { index })
                })?;
                out.extend_from_slice(&parsed.group.to_le_bytes());
                out.extend_from_slice(&parsed.element.to_le_bytes());
                Ok(())
            })?,
            Vr::Us => self.integer_values(tag, false, |value, out| {
                out.extend_from_slice(&u16::try_from(value).ok()?.to_le_bytes());
                Some(())
            })?,
            Vr::Ss => self.integer_values(tag, false, |value, out| {
                out.extend_from_slice(&i16::try_from(value).ok()?.to_le_bytes());
                Some(())
            })?,
            Vr::Ul => self.integer_values(tag, false, |value, out| {
                out.extend_from_slice(&u32::try_from(value).ok()?.to_le_bytes());
                Some(())
            })?,
            Vr::Sl => self.integer_values(tag, false, |value, out| {
                out.extend_from_slice(&i32::try_from(value).ok()?.to_le_bytes());
                Some(())
            })?,
            Vr::Uv => self.integer_values(tag, true, |value, out| {
                out.extend_from_slice(&u64::try_from(value).ok()?.to_le_bytes());
                Some(())
            })?,
            Vr::Sv => self.integer_values(tag, true, |value, out| {
                out.extend_from_slice(&i64::try_from(value).ok()?.to_le_bytes());
                Some(())
            })?,
            Vr::Fl => self.float_values(tag, |lexeme, out| {
                let value = match lexeme {
                    Float::Number(text) => text.parse::<f32>().ok().filter(|v| v.is_finite())?,
                    Float::NaN => f32::NAN,
                    Float::Infinity => f32::INFINITY,
                    Float::NegativeInfinity => f32::NEG_INFINITY,
                };
                out.extend_from_slice(&value.to_le_bytes());
                Some(())
            })?,
            Vr::Fd => self.float_values(tag, |lexeme, out| {
                let value = match lexeme {
                    Float::Number(text) => text.parse::<f64>().ok().filter(|v| v.is_finite())?,
                    Float::NaN => f64::NAN,
                    Float::Infinity => f64::INFINITY,
                    Float::NegativeInfinity => f64::NEG_INFINITY,
                };
                out.extend_from_slice(&value.to_le_bytes());
                Some(())
            })?,
            // AE, AS, CS, DA, DT, LO, LT, SH, ST, TM, UC, UI, UR, UT, and any string VR a later
            // edition adds.
            _ => self.texts(array, tag, vr, |decoding, tag, index, at| {
                match decoding.reader.peek()? {
                    JsonKind::String => Ok(Some(decoding.reader.string()?)),
                    JsonKind::Null => decoding.reader.literal().map(|_| None),
                    found => Err(decoding.invalid(
                        at,
                        Some(tag),
                        wrong_type("Value", Some(index), "a string or null", found),
                    )),
                }
            })?,
        };
        value.ok_or_else(|| {
            self.invalid(array, Some(tag), Malformed::EmptyValue { member: "Value" })
        })
    }

    /// The values of a string VR in the `Value` array at `array`, each read by `read`, which gets
    /// its index and place; `None` if there are none.
    fn texts(
        &mut self,
        array: Position,
        tag: Tag,
        vr: Vr,
        read: impl Fn(&mut Self, Tag, usize, Position) -> Result<Option<Cow<'t, str>>, DecodeError>,
    ) -> Result<Option<PendingValue<'t>>, DecodeError> {
        let mut values = Vec::new();
        let mut first = true;
        while self.reader.next_item(&mut first)? {
            let at = self.reader.position()?;
            let value = read(self, tag, values.len(), at)?;
            values.push((value, at));
        }
        if values.len() > 1 && matches!(vr, Vr::Lt | Vr::St | Vr::Ur | Vr::Ut) {
            return Err(self.invalid(
                array,
                Some(tag),
                Malformed::NotSingleValued {
                    count: values.len(),
                },
            ));
        }
        Ok((!values.is_empty()).then_some(PendingValue::Text(values)))
    }

    /// A PN value at `at`: an object of component groups, or `null`.
    fn person_name(
        &mut self,
        tag: Tag,
        index: usize,
        at: Position,
    ) -> Result<Option<Cow<'t, str>>, DecodeError> {
        const GROUPS: [&str; 3] = ["Alphabetic", "Ideographic", "Phonetic"];
        match self.reader.peek()? {
            JsonKind::Null => return self.reader.literal().map(|_| None),
            JsonKind::Object => {}
            found => {
                return Err(self.invalid(
                    at,
                    Some(tag),
                    wrong_type("Value", Some(index), "a person name object or null", found),
                ));
            }
        }
        self.reader.begin_object()?;
        let mut groups: [Option<Cow<'t, str>>; 3] = [None, None, None];
        let mut first = true;
        let group = |name: &str| {
            GROUPS
                .iter()
                .position(|known| *known == name)
                .ok_or_else(|| name.to_owned())
        };
        while let Some((group, key)) = self.reader.next_key(&mut first, group)? {
            let group = group.map_err(|name| {
                self.invalid(
                    key,
                    Some(tag),
                    Malformed::UnknownPersonNameGroup { index, name },
                )
            })?;
            let name = GROUPS.get(group).copied().unwrap_or_default();
            if groups.get(group).is_some_and(Option::is_some) {
                return Err(self.duplicate_member(key, tag, name));
            }
            let place = self.expect(tag, name, Some(index), JsonKind::String)?;
            let text = self.reader.string()?;
            // Only the last group may hold more: what the encoder writes for more than three.
            if group < 2 && text.contains('=') {
                return Err(self.invalid(place, Some(tag), Malformed::GroupDelimiter { index }));
            }
            if let Some(slot) = groups.get_mut(group) {
                *slot = Some(text);
            }
        }
        let filled = groups
            .iter()
            .rposition(|group| group.as_deref().is_some_and(|text| !text.is_empty()));
        Ok(match filled {
            None => None,
            Some(0) => groups[0].take(),
            Some(last) => Some(Cow::Owned(
                groups
                    .iter()
                    .take(last + 1)
                    .map(|group| group.as_deref().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join("="),
            )),
        })
    }

    /// The values of a fixed-size binary VR, each appended to the value field by `read`, which
    /// gets its index and place; `None` if there are none.
    fn binary_values(
        &mut self,
        read: impl Fn(&mut Self, usize, Position, &mut Vec<u8>) -> Result<(), DecodeError>,
    ) -> Result<Option<PendingValue<'t>>, DecodeError> {
        let mut field = Vec::new();
        let mut first = true;
        let mut index = 0;
        while self.reader.next_item(&mut first)? {
            let at = self.reader.position()?;
            read(self, index, at, &mut field)?;
            index += 1;
        }
        Ok((index > 0).then_some(PendingValue::Bytes(field)))
    }

    /// The values of US, SS, UL, SL (JSON numbers), or SV and UV (`strings` too), each appended
    /// by `write`, which returns `None` if it is out of range.
    fn integer_values(
        &mut self,
        tag: Tag,
        strings: bool,
        write: impl Fn(i128, &mut Vec<u8>) -> Option<()>,
    ) -> Result<Option<PendingValue<'t>>, DecodeError> {
        self.binary_values(|decoding, index, at, out| {
            let found = decoding.reader.peek()?;
            let value = match found {
                JsonKind::Number => decoding.reader.number_in(parse_integer)?,
                JsonKind::String if strings => decoding.reader.string_in(parse_integer)?,
                found => {
                    let expected = if strings {
                        "a number or a string"
                    } else {
                        "a number"
                    };
                    return Err(decoding.invalid(
                        at,
                        Some(tag),
                        wrong_type("Value", Some(index), expected, found),
                    ));
                }
            };
            let value = value.map_err(|reason| {
                decoding.invalid(
                    at,
                    Some(tag),
                    match reason {
                        IntegerError::NotAnInteger => Malformed::NotAnInteger { index },
                        IntegerError::OutOfRange => Malformed::OutOfRange { index },
                    },
                )
            })?;
            write(value, out)
                .ok_or_else(|| decoding.invalid(at, Some(tag), Malformed::OutOfRange { index }))
        })
    }

    /// The values of FL or FD, each appended by `write`, which returns `None` if it is not
    /// finite in the type.
    fn float_values(
        &mut self,
        tag: Tag,
        write: impl Fn(Float<'_>, &mut Vec<u8>) -> Option<()>,
    ) -> Result<Option<PendingValue<'t>>, DecodeError> {
        self.binary_values(|decoding, index, at, out| {
            let wrong = |decoding: &Self, found| {
                decoding.invalid(
                    at,
                    Some(tag),
                    wrong_type(
                        "Value",
                        Some(index),
                        r#"a number, or "NaN", "Infinity" or "-Infinity""#,
                        found,
                    ),
                )
            };
            let written = match decoding.reader.peek()? {
                JsonKind::Number => decoding
                    .reader
                    .number_in(|number| write(Float::Number(number), out))?,
                JsonKind::String => {
                    let float = decoding.reader.string_in(|text| match text {
                        "NaN" => Some(Float::NaN),
                        "Infinity" => Some(Float::Infinity),
                        "-Infinity" => Some(Float::NegativeInfinity),
                        _ => None,
                    })?;
                    let float = float.ok_or_else(|| wrong(decoding, JsonKind::String))?;
                    write(float, out)
                }
                found => return Err(wrong(decoding, found)),
            };
            written.ok_or_else(|| decoding.invalid(at, Some(tag), Malformed::OutOfRange { index }))
        })
    }
}

/// An FL or FD value as the text has it.
enum Float<'a> {
    /// A JSON number's lexeme.
    Number(&'a str),
    NaN,
    Infinity,
    NegativeInfinity,
}

enum IntegerError {
    NotAnInteger,
    OutOfRange,
}

/// A decimal integer, `-?[0-9]+`, without conversion through a float.
fn parse_integer(text: &str) -> Result<i128, IntegerError> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(IntegerError::NotAnInteger);
    }
    // Only digits: the parse fails on overflow alone.
    text.parse().map_err(|_| IntegerError::OutOfRange)
}

/// A tag as eight uppercase hexadecimal digits (§F.2.2, §F.2.3).
fn parse_tag(text: &str) -> Option<Tag> {
    if text.len() != 8
        || !text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'A'..=b'F'))
    {
        return None;
    }
    let number = u32::from_str_radix(text, 16).ok()?;
    let [g0, g1, e0, e1] = number.to_be_bytes();
    Some(Tag::new(
        u16::from_be_bytes([g0, g1]),
        u16::from_be_bytes([e0, e1]),
    ))
}

/// The value of a binary VR from its value field: encapsulated if it is Pixel Data encoded so.
fn binary<'t>(tag: Tag, vr: Vr, bytes: Vec<u8>) -> PendingValue<'t> {
    if tag == tags::PIXEL_DATA
        && matches!(vr, Vr::Ob | Vr::Ow)
        && let Some(data) = encapsulated(&bytes)
    {
        return PendingValue::Encapsulated(data);
    }
    PendingValue::Bytes(bytes)
}

/// The item tag and length at the start of `bytes`, and the rest (PS3.5 §7.5, little endian).
fn item_header(bytes: &[u8]) -> Option<(Tag, u32, &[u8])> {
    let (header, rest) = bytes.split_first_chunk::<8>()?;
    let [g0, g1, e0, e1, l0, l1, l2, l3] = *header;
    let tag = Tag::new(u16::from_le_bytes([g0, g1]), u16::from_le_bytes([e0, e1]));
    Some((tag, u32::from_le_bytes([l0, l1, l2, l3]), rest))
}

/// `bytes` as the Value Field of encapsulated Pixel Data (PS3.5 Annex A.4, Table A.4-1), if
/// they are one: a Basic Offset Table item whose length is a multiple of four, items of defined
/// length, and a Sequence Delimitation Item of length zero that ends them.
fn encapsulated(bytes: &[u8]) -> Option<EncapsulatedPixelData<'static>> {
    let (tag, length, rest) = item_header(bytes)?;
    let length = usize::try_from(length).ok()?;
    if tag != tags::ITEM || length % 4 != 0 {
        return None;
    }
    let (table, mut rest) = rest.split_at_checked(length)?;
    let offset_table = table
        .chunks_exact(4)
        .map(|offset| offset.try_into().map(u32::from_le_bytes))
        .collect::<Result<Vec<u32>, _>>()
        .ok()?;
    let mut fragments = Vec::new();
    loop {
        let (tag, length, after) = item_header(rest)?;
        if tag == tags::SEQUENCE_DELIMITATION_ITEM {
            return (length == 0 && after.is_empty())
                .then(|| EncapsulatedPixelData::new(offset_table, fragments));
        }
        if tag != tags::ITEM || length == u32::MAX {
            return None;
        }
        let (fragment, after) = after.split_at_checked(usize::try_from(length).ok()?)?;
        fragments.push(fragment.to_vec());
        rest = after;
    }
}

/// The value of one base64 character (RFC 4648 §4, Table 1).
const fn sextet(c: u8) -> Option<u8> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

/// Decodes base64 with padding (RFC 4648 §4) as its text comes, in pieces: its length a
/// multiple of four, `=` only at the end of the last quantum, and the bits padding fills zero
/// (§3.5). [`finish`](Self::finish) fails with the offset of the first character in error, or the
/// length if that is wrong.
#[derive(Default)]
struct Base64 {
    /// The characters of the quantum being read.
    quantum: [u8; 4],
    filled: usize,
    /// The last complete quantum, not yet decoded: whether it is the last one, which may be
    /// padded, is known when the text goes on or ends.
    held: Option<[u8; 4]>,
    /// The bytes of text so far.
    length: usize,
    /// The first character in error.
    error: Option<usize>,
    out: Vec<u8>,
}

impl Base64 {
    /// Takes the next piece of the text.
    fn push(&mut self, text: &[u8]) {
        if self.error.is_some() {
            self.length += text.len();
            return;
        }
        let mut rest = text;
        // Up to the start of a quantum, a character at a time.
        while self.filled != 0 {
            let Some((&c, tail)) = rest.split_first() else {
                return;
            };
            self.push_bytes(&[c]);
            rest = tail;
        }
        // Whole quanta at once, but for the last, which is held as `push_bytes` would hold it.
        if self.error.is_none() && rest.len() >= 4 {
            let (whole, tail) = rest.split_at(rest.len() / 4 * 4);
            let (body, last) = whole.split_at(whole.len() - 4);
            if let Some(held) = self.held.take() {
                self.decode(held, self.length - 4, false);
            }
            self.out.reserve(whole.len() / 4 * 3);
            for (i, quantum) in body.chunks_exact(4).enumerate() {
                if self.error.is_some() {
                    break;
                }
                if let Ok(quantum) = quantum.try_into() {
                    self.decode(quantum, self.length + 4 * i, false);
                }
            }
            if self.error.is_none()
                && let Ok(last) = last.try_into()
            {
                self.held = Some(last);
            }
            self.length += whole.len();
            rest = tail;
        }
        self.push_bytes(rest);
    }

    /// Takes the next piece of the text a character at a time.
    fn push_bytes(&mut self, text: &[u8]) {
        for &c in text {
            if self.error.is_none() {
                if self.filled == 0
                    && let Some(held) = self.held.take()
                {
                    // The text goes on: `held` is not the last quantum.
                    self.decode(held, self.length - 4, false);
                }
                if let Some(slot) = self.quantum.get_mut(self.filled) {
                    *slot = c;
                }
                self.filled += 1;
                if self.filled == 4 {
                    self.held = Some(self.quantum);
                    self.filled = 0;
                }
            }
            self.length += 1;
        }
    }

    /// Decodes the quantum that starts at `start`, appending its bytes, or records its error.
    fn decode(&mut self, quantum: [u8; 4], start: usize, last: bool) {
        let mut bits = 0_u32;
        let mut padding = 0;
        for (i, c) in quantum.into_iter().enumerate() {
            let value = if c == b'=' && last && i >= 2 {
                padding += 1;
                0
            } else if padding > 0 {
                self.error = Some(start + i);
                return;
            } else if let Some(value) = sextet(c) {
                u32::from(value)
            } else {
                self.error = Some(start + i);
                return;
            };
            bits = (bits << 6) | value;
        }
        let [_, a, b, c] = bits.to_be_bytes();
        match padding {
            0 => self.out.extend_from_slice(&[a, b, c]),
            1 if c == 0 => self.out.extend_from_slice(&[a, b]),
            2 if b == 0 && c == 0 => self.out.push(a),
            // Pad bits that are not zero: the character before the padding is in error.
            _ => self.error = Some(start + 3 - padding),
        }
    }

    /// The decoded bytes, once the text has ended.
    fn finish(mut self) -> Result<Vec<u8>, usize> {
        if !self.length.is_multiple_of(4) {
            return Err(self.length);
        }
        if self.error.is_none()
            && let Some(held) = self.held.take()
        {
            self.decode(held, self.length - 4, true);
        }
        match self.error {
            Some(offset) => Err(offset),
            None => Ok(self.out),
        }
    }
}

/// Builds the data set from its attributes as read, encoding their text in `inherited`, the
/// enclosing data set's character set, unless it has its own. `path` is the item's.
fn finish(
    elements: Vec<Pending<'_>>,
    inherited: Charset,
    path: &mut Vec<(Tag, usize)>,
) -> Result<Dataset<'static>, DecodeError> {
    // As the encoder takes it: a data set's own (0008,0005) replaces the enclosing one
    // (PS3.3 §C.12.1.1.2), whatever its VR.
    let mut charset = inherited;
    if let Some(own) = elements
        .iter()
        .find(|element| element.tag == tags::SPECIFIC_CHARACTER_SET)
    {
        match &own.value {
            PendingValue::Empty => charset = Charset::of(b""),
            PendingValue::Bytes(bytes) => charset = Charset::of(bytes),
            PendingValue::Text(values) => {
                charset = Charset::of(&text_field(own.vr, values, inherited, path, own.tag)?);
            }
            PendingValue::Items(_) | PendingValue::Encapsulated(_) => {}
        }
    }
    let mut set = Dataset::new();
    for Pending { tag, vr, value } in elements {
        let value = match value {
            PendingValue::Empty => Value::Bytes(Cow::Borrowed(&[])),
            PendingValue::Text(values) => {
                Value::Bytes(Cow::Owned(text_field(vr, &values, charset, path, tag)?))
            }
            PendingValue::Bytes(bytes) => Value::Bytes(Cow::Owned(bytes)),
            PendingValue::Encapsulated(data) => Value::Encapsulated(data),
            PendingValue::Items(items) => {
                let mut sets = Vec::with_capacity(items.len());
                for (index, item) in items.into_iter().enumerate() {
                    path.push((tag, index));
                    sets.push(finish(item, charset, path)?);
                    path.pop();
                }
                Value::Sequence(sets)
            }
        };
        set.insert(DataElement::new(tag, vr, value));
    }
    Ok(set)
}

/// The value field of a string VR: the values encoded, delimited and padded (PS3.5 §6.2, §6.4).
fn text_field(
    vr: Vr,
    values: &[(Option<Cow<'_, str>>, Position)],
    charset: Charset,
    path: &[(Tag, usize)],
    tag: Tag,
) -> Result<Vec<u8>, DecodeError> {
    let charset = if vr.uses_specific_character_set() {
        charset
    } else {
        Charset::known(SpecificCharacterSet::Default)
    };
    let delimited = vr.is_backslash_delimited();
    let mut field = Vec::new();
    for (index, (value, at)) in values.iter().enumerate() {
        if index > 0 {
            field.push(b'\\');
        }
        let Some(text) = value else {
            continue;
        };
        let fail = |reason| invalid(path, *at, Some(tag), reason);
        if delimited && text.contains('\\') {
            return Err(fail(Malformed::Backslash { index }));
        }
        // The yen sign of JIS X 0201 is 05/12 too.
        let bytes = charset
            .encode_value(vr, text)
            .map_err(|error| match error {
                EncodeError::Delimiter { .. } => fail(Malformed::Backslash { index }),
                EncodeError::Unencodable { offset } => {
                    fail(Malformed::Unencodable { index, offset })
                }
                EncodeError::Unsupported => fail(Malformed::Unencodable { index, offset: 0 }),
            })?;
        field.extend_from_slice(&bytes);
    }
    if field.len() % 2 == 1 {
        field.push(vr.padding().unwrap_or(b' '));
    }
    Ok(field)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod stream_tests;

#[cfg(test)]
mod position_tests;

#[cfg(test)]
mod results_tests;
