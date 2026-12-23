//! The DICOM JSON Model (PS3.18 Annex F, §F.2): a data set as JSON, the stable machine-readable
//! rendering beside the human-readable [`listing`](crate::object::listing).
//!
//! [`Json`] encodes a [`Dataset`] as one JSON object with an attribute object per element, keyed
//! by its tag as eight uppercase hexadecimal digits, in ascending order (§F.2.2). Each carries
//! its `vr` and, unless the element is empty (§F.2.5), its values in the JSON type PS3.18
//! Table F.2.3-1 maps the VR to, or its value field as `InlineBinary` (base64, §F.2.7), or a
//! `BulkDataURI` the caller supplies (§F.2.6). The output is compact: no whitespace between
//! tokens.
//!
//! ```
//! use dcmkit::core::Vr;
//! use dcmkit::dictionary::tags;
//! use dcmkit::object::json::Json;
//! use dcmkit::object::{DataElement, Dataset};
//!
//! let mut set = Dataset::new();
//! set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()));
//! set.insert(DataElement::bytes(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()));
//! assert_eq!(
//!     Json::dataset(&set).to_json()?,
//!     r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^JOHN"}]},"00280010":{"vr":"US","Value":[512]}}"#
//! );
//! # Ok::<(), dcmkit::object::json::JsonError>(())
//! ```
//!
//! Unlike the listing, this is a stable format, defined by the standard, and [`JsonDecoder`]
//! decodes it back into a data set: one object with [`dataset`](JsonDecoder::dataset), the array of
//! results a search returns with [`datasets`](JsonDecoder::datasets) (§F.2.1), or one result at a
//! time from an [`io::Read`] with [`read_results`](JsonDecoder::read_results).
//! Decoding is strict about the model — a text that departs from §F.2 fails with a [`DecodeError`]
//! — and the inverse of the encoding: what [`Json`] writes, non-conformant values included, decodes
//! to the same elements. Text that does not decode in its character set, or that decodes only
//! through an escape sequence of a set Specific Character Set (0008,0005) does not declare and does
//! not encode back in the declared ones, and binary values of partial length, which no `Value` can
//! carry, are written as `UN` with their value field as `InlineBinary` (PS3.18 §F.2.2, §F.2.7) and
//! come back as such, their bytes kept but not their VR; [`Json::lossless`] keeps the VR as well,
//! departing from §F.2.2, and empty trailing PN component groups, the spaces around PN components
//! and the NULs that end text values too (see [Values the model cannot
//! carry](Json#values-the-model-cannot-carry)). The exception is a sequence item encoded on its
//! own: the Specific Character Set it inherited from its enclosing data set is not part of the
//! JSON, so its text is encoded in the default repertoire when decoded, and text beyond it fails
//! with [`Malformed::Unencodable`].
//!
//! ```
//! # use dcmkit::core::Vr;
//! # use dcmkit::dictionary::tags;
//! # use dcmkit::object::json::{Json, JsonDecoder};
//! # use dcmkit::object::{DataElement, Dataset};
//! # let mut set = Dataset::new();
//! # set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()));
//! # set.insert(DataElement::bytes(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()));
//! let text = Json::dataset(&set).to_json()?;
//! assert_eq!(JsonDecoder::new().dataset(&text)?, set);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::borrow::Cow;
use std::fmt;
use std::io;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;

use crate::object::charset::{CharsetError, EncodeError, SpecificCharacterSet, initial_repertoire};
use crate::object::dataset::Dataset;
use crate::object::element::{DataElement, Value};
use crate::object::encapsulated::EncapsulatedPixelData;
use crate::object::number::{parse_decimal_string, parse_integer_string};
use crate::object::text::TextError;

mod decode;
mod reader;

pub use decode::{DecodeError, JsonDecoder, JsonKind, Malformed, ReadResults, SyntaxError};

/// Why an element could not be encoded as the DICOM JSON Model in [strict](Json::strict) mode:
/// its value does not conform to its VR in a way the JSON type of PS3.18 Table F.2.3-1 cannot
/// carry.
///
/// Leniently (the default), each of these is still encoded, as its variant describes. Where
/// the JSON type would lose bytes of the value (`InvalidText`, `UnsupportedCharacterSet`,
/// `LengthNotMultiple`, and `UndeclaredCharacterSet` with text the declared character sets
/// cannot encode), the element is written as `UN` with its value field as `InlineBinary`
/// (PS3.18 §F.2.2, §F.2.7), or with [`Json::lossless`] under its own VR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Reason {
    /// Value number `index` of a DS or IS is not a Decimal or Integer String (PS3.5
    /// Table 6.2-1), so it is no JSON number. Leniently it is encoded as a JSON string of the
    /// stored value, which §F.2.3 permits for these VRs.
    #[error("value {index} is not a number: {source}")]
    NotANumber {
        /// The zero-based value number.
        index: usize,
        /// What is wrong with it.
        source: TextError,
    },

    /// Value number `index` of an FL or FD is NaN or infinite, which a JSON number cannot
    /// represent (RFC 8259 §6). Leniently it is encoded as the string `"NaN"`, `"Infinity"` or
    /// `"-Infinity"`.
    #[error("value {index} is NaN or infinite, which no JSON number represents")]
    NotFinite {
        /// The zero-based value number.
        index: usize,
    },

    /// Value number `index` is not valid text in its character set (the data set's Specific
    /// Character Set for LO, LT, PN, SH, ST, UC and UT, the default repertoire for the other
    /// string VRs; PS3.5 §6.1.2.3). Leniently the element is written as `UN` with its value
    /// field as `InlineBinary`, which keeps the source bytes without character set translation
    /// (§F.2.2 Note), or with [`Json::lossless`] under its own VR.
    #[error("value {index} is not valid text: byte {offset} is not in the character set")]
    InvalidText {
        /// The zero-based value number.
        index: usize,
        /// The byte offset within that value.
        offset: usize,
    },

    /// Value number `index` is in a Specific Character Set this library cannot decode (see
    /// [`SpecificCharacterSet::Unsupported`]): non-ASCII bytes under an undefined term, or
    /// under several values that are not all ISO 2022 terms (`ISO_IR 100\GB18030`), or an
    /// escape sequence under several values that are not all ISO 2022
    /// terms. A value without escape sequences under such values, value 1 an ISO 2022 term, is
    /// decoded in the repertoire value 1 names (PS3.5 §6.1.2.5.3), and is not this case.
    /// Leniently the element is written as `UN` with its value field as `InlineBinary`, or with
    /// [`Json::lossless`] under its own VR.
    #[error("value {index} is in an unsupported Specific Character Set")]
    UnsupportedCharacterSet {
        /// The zero-based value number.
        index: usize,
    },

    /// Value number `index`, under ISO 2022 code extensions, has an escape sequence that
    /// designates a character set Specific Character Set (0008,0005) does not declare: the sets
    /// escape sequences switch to "shall be specified by Value 2 to Value n" (PS3.5 §6.1.2.4),
    /// and under a single value "Code Extension shall not be used" (PS3.5 §6.1.2.5.4), so that
    /// only an escape sequence for what value 1 puts in G0 or G1 is declared there. The text is
    /// then not in the character repertoire of the data set, which the JSON encoding conforms to
    /// (PS3.18 §F.2.3). This holds for an escape sequence followed by no character too, and for
    /// one whose characters a declared set also has.
    ///
    /// Decoding accepts such an escape sequence (see
    /// [`CodeExtensions`](crate::object::CodeExtensions)), and leniently the value is written as
    /// decoded if its text encodes back in the declared sets, as [`JsonDecoder`] encodes it; if
    /// not, the element is written as `UN` with its value field as `InlineBinary`, or with
    /// [`Json::lossless`] under its own VR.
    #[error(
        "value {index} has an escape sequence at byte {offset} for a character set that (0008,0005) does not declare"
    )]
    UndeclaredCharacterSet {
        /// The zero-based value number.
        index: usize,
        /// The byte offset of the escape sequence's ESC within that value.
        offset: usize,
    },

    /// Value number `index` of a PN has more than the three component groups of PS3.5 §6.2.1,
    /// which the `Alphabetic`, `Ideographic` and `Phonetic` names of §F.2.2 cannot hold.
    /// Leniently the `Phonetic` group carries the rest of the value, `=` delimiters included.
    #[error("value {index} has more than three component groups")]
    TooManyGroups {
        /// The zero-based value number.
        index: usize,
    },

    /// The value field of a binary VR is not a whole number of values (PS3.5 Table 6.2-1).
    /// Leniently the element is written as `UN` with its value field as `InlineBinary`, the
    /// partial value included, or with [`Json::lossless`] under its own VR.
    #[error("value length {length} is not a multiple of the value size {size}")]
    LengthNotMultiple {
        /// The value field's length.
        length: usize,
        /// The VR's fixed size in bytes.
        size: usize,
    },

    /// The value is of a kind the element's VR cannot hold: sequence items under a VR other
    /// than SQ or UN, a byte value under SQ, or encapsulated fragments under a VR other than
    /// OB or OW. Leniently the value is encoded for what it is: as `SQ`, as `UN` with
    /// `InlineBinary`, or as `OB` with `InlineBinary`, respectively.
    #[error("the VR cannot hold this kind of value")]
    VrMismatch,
}

/// Why [`Json::to_json`] or [`Json::write_to`] failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum JsonError {
    /// In [strict](Json::strict) mode, the element `tag` has a value that is not conformant to
    /// its VR `vr`.
    ///
    /// The message names the item it is in, if any: `(0008,1140)[0] > (0008,1155) UI: …`.
    #[error("{}{tag} {vr}: {reason}", Steps(path), vr = vr.code())]
    Value {
        /// The item that holds the element: the enclosing `(sequence tag, item index)` steps,
        /// with zero-based indices, outermost first, as [`Json::bulk_data`]'s callback gets them; empty at the top
        /// level.
        path: Vec<(Tag, usize)>,
        /// The element's tag.
        tag: Tag,
        /// The element's VR.
        vr: Vr,
        /// What is wrong with its value.
        reason: Reason,
    },

    /// The element `tag` was left unread (`dcmkit::parser::ReadOptions::defer_values_above`), and
    /// no `BulkDataURI` stands for it: there is no [`Json::bulk_data`] callback, its VR allows no
    /// `BulkDataURI` (§F.2.2), or the callback returned `None`. A value in memory would be
    /// encoded inline, but this one is not in memory, and an attribute without a value would say
    /// the element is empty (§F.2.5). This fails whether or not the encoding is
    /// [strict](Json::strict): load the value first ([`Dataset::load_deferred`]), or offer a URI.
    #[error(
        "{}{tag} {vr}: the value was left unread and no BulkDataURI stands for it",
        Steps(path),
        vr = vr.code()
    )]
    DeferredValue {
        /// The item that holds the element, as for [`JsonError::Value`].
        path: Vec<(Tag, usize)>,
        /// The element's tag.
        tag: Tag,
        /// The element's VR.
        vr: Vr,
    },

    /// Writing the output failed.
    #[error("cannot write the JSON: {0}")]
    Io(#[from] io::Error),
}

/// A path as the error message shows it: `(0008,1140)[0] > ` per step.
struct Steps<'p>(&'p [(Tag, usize)]);

impl fmt::Display for Steps<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (tag, index) in self.0 {
            write!(f, "{tag}[{index}] > ")?;
        }
        Ok(())
    }
}

/// The callback of [`Json::bulk_data`].
type BulkData<'a> = dyn Fn(&[(Tag, usize)], &DataElement<'_>) -> Option<String> + 'a;

/// A data set as the DICOM JSON Model (PS3.18 §F.2), written by [`to_json`](Self::to_json) or
/// [`write_to`](Self::write_to). [`JsonDecoder`] is the inverse: it decodes the model back into
/// data sets.
///
/// Only the data set is encoded: the model represents one (§F.2.2), so a file's File Meta
/// Information is not part of it. Group Length (gggg,0000) elements are left out at every level
/// (§F.2.2); private elements are included.
///
/// # Values
/// - **Strings** (AE, AS, CS, DA, DT, LO, LT, SH, ST, TM, UC, UI, UR, UT): one JSON string per
///   value, with its padding removed (§F.2), and for AE, CS, LO and SH also the leading spaces,
///   which PS3.5 Table 6.2-1 makes insignificant there (LO and SH "may be padded with leading
///   and/or trailing spaces"). A NUL that ends a value of a VR other than UI goes too, with the spaces
///   around it (`10.00\0` of a DS is the number `10.00`, `ACME \0` of an LO is `"ACME"`): PS3.5
///   §6.2 pads only UI with NUL, so this is a lenient reading, of a value at a time, as DCMTK,
///   pydicom and dcm4che read such text; a NUL anywhere else is text (`"X\u0000Y"`). Strict
///   mode drops it too: it is not a value the model cannot carry. Only
///   [`lossless`](Self::lossless) mode keeps it. The multi-valued VRs are split on the backslash,
///   the byte `05/12` whatever the character set makes of it (§F.2.4) — but under ISO 2022 code
///   extensions not a 05/12 inside a two-byte character (PS3.5 §6.1.2.3); LT, ST, UR and UT are
///   single-valued. Text is decoded under the data set's Specific Character Set for the VRs it
///   applies to (PS3.5 §6.1.2.3), and a sequence item without its own uses the enclosing data
///   set's (PS3.3 §C.12.1.1.2); the JSON is UTF-8 whatever the source encoding (§F.2), and
///   Specific Character Set (0008,0005) itself is kept as it was. Under several values that are
///   not all ISO 2022 terms, which this library does not decode, a value without escape
///   sequences is still decoded if value 1 is an ISO 2022 term, in the repertoire it names
///   (PS3.5 §6.1.2.5.3). An item encoded on its own keeps only the decoded character set it
///   inherited, so in that case it takes an escape-free ASCII value as ASCII. Text that does not
///   decode, or does not encode back in the declared character sets, is not written as text:
///   see [below](#values-the-model-cannot-carry).
/// - **Person names** (PN): one object per value with the non-empty component groups as the
///   strings `Alphabetic`, `Ideographic` and `Phonetic` (§F.2.2), each as written but for the
///   leading and trailing spaces of each of its components, which PS3.5 Table 6.2-1 (PN)
///   considers insignificant, as at the end of the value: ` DOE ^ JOHN = YAMADA ^TARO` is
///   `{"Alphabetic":"DOE^JOHN","Ideographic":"YAMADA^TARO"}`; spaces inside a component stay
///   (`DE LA CRUZ`), and so do the delimiters (`A ^` is `A^`). A NUL that ends the value goes
///   as for the strings. Beyond the second `=`, the phonetic group of a value of more than
///   three groups ([`Reason::TooManyGroups`]) holds the further `=` as text of a component, so
///   the spaces beside them stay (`A=B=C = D` has the `Phonetic` `C = D`). Those spaces are
///   lost, ` DOE ^JOHN` decodes as `DOE^JOHN`, except in [`lossless`](Self::lossless)
///   mode, which writes such a field whole. A group of component delimiters alone (`^`, `^^`,
///   with spaces or not) is empty too, since "the presence of component ("^") or component
///   group ("=") delimiters alone is not sufficient to satisfy non-empty requirements"
///   (PS3.5 §7.4.1) and §F.2.2 encodes "the non-empty name components": `^=B` is
///   `{"Ideographic":"B"}`, while a group with text keeps its delimiters as written (`A^`,
///   `^A`). A value whose groups are all empty (`=`, `==`, `^`, `^=^`, or spaces around `=`)
///   is an empty value, since trailing null component groups and their delimiters may be
///   omitted (PS3.5 §6.2), as is one of escape sequences alone (see [empty values](#values)).
/// - **Numbers**: DS and IS as JSON numbers (Table F.2.3-1), written from their text so that no
///   digit is lost — `+1.50E+02` as `1.50E+02`, `.5` as `0.5`; US, SS, UL, SL, FL and FD as
///   JSON numbers, a float in the shortest form that reads back as the same value. SV and UV
///   are JSON strings of the decimal integer, which §F.2.3 allows, so that no consumer that
///   reads numbers as `f64` (as JavaScript does) loses a digit beyond 2⁵³.
/// - **Attribute tags** (AT): strings of eight uppercase hexadecimal digits (§F.2.3).
/// - **Sequences** (SQ): an array of nested objects, an empty item as `{}` (§F.2.5). An element
///   of VR UN read as a sequence (undefined length, PS3.5 §6.2.2) is encoded as the SQ it is.
/// - **Binary** (OB, OD, OF, OL, OV, OW, UN): the value field as `InlineBinary`, base64 (RFC 4648
///   §4, §F.2.7), its binary values in little-endian order as the object model holds them.
///   Encapsulated Pixel Data is its Value Field as encoded (PS3.5 Annex A.4): the Basic Offset
///   Table item, an item per fragment, and the Sequence Delimitation Item.
/// - **Values left unread** ([`Value::Deferred`], [`Value::DeferredEncapsulated`]): a
///   `BulkDataURI` from [`bulk_data`](Self::bulk_data), or else [`JsonError::DeferredValue`], in
///   lenient mode too: nothing here reads the source.
/// - **Data sets read in part** ([`Dataset::unread_from`]): encoded as what was read, as a file's
///   header is meant to be. The encoding neither refuses one, as the writers of DICOM files do, nor
///   carries its mark: the text does not say that anything was left out.
/// - **Empty values**: an empty value among others is `null`; an element without any value has
///   no `Value` at all (§F.2.5). Under ISO 2022 code extensions a value of escape sequences
///   alone (`ESC - A` under `\ISO 2022 IR 100`) is empty too: escape sequences are not
///   characters (PS3.5 §6.2), and one goes in only before the first use of its character set
///   (§6.1.2.5.3), so no character set is used. The spaces before trailing escape sequences
///   are padding, as at the end of any value. A string field of padding and backslashes only holds no
///   value (PS3.5 §6.4), nor does any field whose every value is empty as above — PN values
///   included: `=`, `^`, `=\=` and `ESC - A\ESC - A` have no `Value`, as an empty field has,
///   and `=\DOE` and `^\DOE` are `[null,{"Alphabetic":"DOE"}]`. The model carries values, not
///   bytes, so this loses the bytes, in [`lossless`](Self::lossless) mode too for escape
///   sequences: such a field decodes as an empty one, an escape-only value as an empty value,
///   and an empty PN value written `=`, `==` or `^` as an empty value (`\DOE`), unless the
///   encoding is lossless.
///
/// # Non-conformant values
/// By default, the encoding never fails on a value: one that does not conform to its VR is
/// encoded as faithfully as the JSON type allows, each case as the variant of [`Reason`] for it
/// describes — a DS that is not a number as a string, for example, as §F.2.3 permits. With
/// [`strict`](Self::strict), the first such value fails the encoding with
/// [`JsonError::Value`] instead.
///
/// # Values the model cannot carry
/// The values of a string VR must be in its character repertoire (§F.2.3), as JSON strings in
/// UTF-8, and a binary VR's values are whole numbers; a value field that is neither is not
/// one `Value` can hold. By default such an element — text that does not decode in its
/// character set ([`Reason::InvalidText`], [`Reason::UnsupportedCharacterSet`]), text that
/// decodes only through the escape sequence of a set (0008,0005) does not declare and that the
/// declared sets cannot encode back, as [`JsonDecoder`] would have to
/// ([`Reason::UndeclaredCharacterSet`]; `ESC $ B ; 3`, "山", under `\ISO 2022 IR 100`), a binary
/// value field that is not a whole number of values ([`Reason::LengthNotMultiple`]) — is written as
/// `{"vr":"UN","InlineBinary":"…"}`: the base64 of its whole value field as stored (§F.2.7),
/// its padding and any partial value included. §F.2.2 allows `InlineBinary` for UN, whose source
/// bytes are kept "without character set translation", so this conforms; only the VR is lost.
/// [`JsonDecoder`] gives the element back as UN with the same value field. An element without a
/// value has none to lose, and stays without `Value` (§F.2.5). A value of a kind the VR cannot
/// hold ([`Reason::VrMismatch`]) is written for what it is, a byte value as UN in the same form.
/// Text an undeclared escape sequence leads to that the declared sets do encode (`ESC ( J abc`
/// under `\ISO 2022 IR 100`, "abc") is written as `Value`, and an escape sequence followed by no
/// character is an empty value, as any value of escape sequences alone; strict mode fails on
/// both.
///
/// With [`lossless`](Self::lossless), the same elements keep their own VR,
/// `{"vr":"LO","InlineBinary":"…"}`, and so does a text field with a value that ends with a NUL
/// (but UI), and a PN field with a value that ends with an empty component group, has a
/// component with leading or trailing spaces (other than at the end of the value), or has a
/// group of component delimiters `^` only; [`JsonDecoder`] reads them back byte for byte. That departs from §F.2.2,
/// which allows `InlineBinary` only for OB, OD, OF, OL, OV, OW and UN. Strict mode, which takes
/// precedence, fails on the reasons above with or without it, and on every escape sequence of
/// a set (0008,0005) does not declare.
///
/// A [`bulk_data`](Self::bulk_data) callback comes first, asked once per element. For an
/// element of a VR §F.2.2 lists for `BulkDataURI` whose bulk data is its value field (DS, FL,
/// FD, IS, SL, SS, SV, UL, US, UV), a URI it returns is written under the element's own VR,
/// conformant either way; only without one does the element become UN. For the others
/// (LO, PN and the like, which have no `BulkDataURI`, and LT, ST, UC and UT, whose bulk data is
/// UTF-8 that undecodable text cannot be) it is asked as for UN by default, and its URI then
/// stands under UN in place of the `InlineBinary`; in lossless mode it is not asked about them.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::json::{Json, JsonError, Reason};
/// use dcmkit::object::{DataElement, Dataset};
///
/// let mut set = Dataset::new();
/// set.insert(DataElement::bytes(tags::SLICE_THICKNESS, Vr::Ds, b"n/a ".to_vec()));
/// set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 6]));
///
/// // Lenient: the DS that is no number is a string.
/// assert_eq!(
///     Json::dataset(&set).to_json()?,
///     r#"{"00180050":{"vr":"DS","Value":["n/a"]},"7FE00010":{"vr":"OW","InlineBinary":"AAAAAAAA"}}"#
/// );
///
/// // Strict: it fails.
/// let error = Json::dataset(&set).strict().to_json().unwrap_err();
/// assert!(matches!(
///     error,
///     JsonError::Value { tag: tags::SLICE_THICKNESS, vr: Vr::Ds, reason: Reason::NotANumber { index: 0, .. }, .. }
/// ));
///
/// // Bulk data by reference: the caller decides per element.
/// let text = Json::dataset(&set)
///     .bulk_data(&|path, element| {
///         (path.is_empty() && element.value_len() > 4)
///             .then(|| "https://example.com/bulk/pixels".to_owned())
///     })
///     .to_json()?;
/// assert!(text.ends_with(r#""7FE00010":{"vr":"OW","BulkDataURI":"https://example.com/bulk/pixels"}}"#));
/// # Ok::<(), JsonError>(())
/// ```
#[derive(Clone, Copy)]
pub struct Json<'a> {
    set: &'a Dataset<'a>,
    strict: bool,
    lossless: bool,
    bulk_data: Option<&'a BulkData<'a>>,
}

impl fmt::Debug for Json<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Json")
            .field("set", self.set)
            .field("strict", &self.strict)
            .field("lossless", &self.lossless)
            .field("bulk_data", &self.bulk_data.is_some())
            .finish()
    }
}

impl<'a> Json<'a> {
    /// The DICOM JSON Model of `set`, lenient and with every bulk value inline.
    #[must_use]
    pub fn dataset(set: &'a Dataset<'a>) -> Self {
        Self {
            set,
            strict: false,
            lossless: false,
            bulk_data: None,
        }
    }

    /// Fails on the first value that does not conform to its VR, with [`JsonError::Value`],
    /// instead of encoding it leniently; see [`Reason`] for the cases.
    #[must_use]
    pub fn strict(mut self) -> Self {
        self.strict = true;
        self
    }

    /// Writes the values the model cannot carry under their own VR, so that
    /// [`JsonDecoder`] gives back their value field byte for byte; see
    /// [Values the model cannot carry](Self#values-the-model-cannot-carry).
    ///
    /// An element whose text does not decode in its character set ([`Reason::InvalidText`],
    /// [`Reason::UnsupportedCharacterSet`]) or does not encode back in it
    /// ([`Reason::UndeclaredCharacterSet`]), or whose binary value field is not a whole number of
    /// values ([`Reason::LengthNotMultiple`]) is written as `InlineBinary` (§F.2.7) of its value
    /// field as stored, under its own VR instead of the `UN` of the default. So is a PN field
    /// one of whose values, its padding trimmed, ends with an empty component group after one
    /// of its first two delimiters `=` (PS3.5 §6.2.1): the trailing empty groups that the
    /// `Value` form leaves out, `=`, `==` and `=\=` included, which by default have no `Value`
    /// at all. So is one with a component with leading or trailing spaces (` DOE^JOHN`,
    /// `DOE ^JOHN`, `A =B`), but for those at the end of the value: the `Value` form leaves
    /// them out, which PS3.5 Table 6.2-1 (PN) considers insignificant. So is one with a group
    /// of component delimiters `^` (and spaces) only (`^`, `^=B`, `A=^`): the `Value` form
    /// leaves such a group out as empty (PS3.5 §7.4.1), and by default a value of such groups
    /// only is an empty value. Beyond the second delimiter, `=` is text of the phonetic group,
    /// which the `Value` form keeps (`A=B=C=`), with the spaces beside it.
    ///
    /// So is a field of any string VR but UI with a value that ends with a NUL, its spaces
    /// aside (`ACME\0`, `10.00\0 `, `A\0\B`): by default the NUL goes as padding, which PS3.5
    /// §6.2 makes it for UI only, so lossless keeps it, under the element's own VR.
    ///
    /// Padding is not kept: the trailing spaces at the end of each value, and the leading
    /// spaces AE, CS, LO and SH drop (PS3.5 Table 6.2-1), are gone as by default. Lossless keeps
    /// every value's characters, not its padding.
    ///
    /// **This departs from PS3.18 §F.2.2**, which allows `InlineBinary` for OB, OD, OF, OL, OV,
    /// OW and UN only: a consumer that follows it to the letter rejects these attributes.
    /// [`JsonDecoder`] accepts them. Nothing else changes: a value of a kind its VR cannot hold
    /// ([`Reason::VrMismatch`]) is written as by default. In [strict](Self::strict) mode, which
    /// takes precedence, the four reasons still fail the encoding.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::json::{Json, JsonDecoder};
    /// use dcmkit::object::{DataElement, Dataset};
    ///
    /// let mut set = Dataset::new();
    /// // Not ASCII, in the default repertoire; a name with an empty last group.
    /// set.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, b"ID\xFC".to_vec()));
    /// set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^J=".to_vec()));
    ///
    /// // By default: UN for the text, and the name without its empty group.
    /// assert_eq!(
    ///     Json::dataset(&set).to_json()?,
    ///     r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^J"}]},"00100020":{"vr":"UN","InlineBinary":"SUT8"}}"#
    /// );
    ///
    /// // Lossless: each under its own VR, and back byte for byte.
    /// let text = Json::dataset(&set).lossless().to_json()?;
    /// assert_eq!(
    ///     text,
    ///     r#"{"00100010":{"vr":"PN","InlineBinary":"RE9FXko9"},"00100020":{"vr":"LO","InlineBinary":"SUT8"}}"#
    /// );
    /// assert_eq!(JsonDecoder::new().dataset(&text)?, set);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn lossless(mut self) -> Self {
        self.lossless = true;
        self
    }

    /// Lets `uri` decide which values are encoded as a `BulkDataURI` rather than inline
    /// (PS3.18 §F.2.6).
    ///
    /// `uri` is called for each non-empty element of a VR §F.2.2 allows a `BulkDataURI` for —
    /// DS, FL, FD, IS, LT, OB, OD, OF, OL, OV, OW, SL, SS, ST, SV, UC, UL, UN, US, UT and UV —
    /// with the path to the item that holds it and the element. The path is the enclosing
    /// `(sequence tag, item index)` steps, outermost first, as [`Dataset::path_mut`] takes them;
    /// it is empty at the top level. `Some(uri)` encodes the element as that `BulkDataURI`,
    /// `None` encodes its value inline as usual: `InlineBinary` for OB, OD, OF, OL, OV, OW and
    /// UN, `Value` for the others.
    ///
    /// `uri` is asked once per element, and gets the element as it is, with its own VR. An
    /// element the model cannot carry as `Value` (see
    /// [Values the model cannot carry](Self#values-the-model-cannot-carry)) is asked about under
    /// its own VR if that VR allows a `BulkDataURI` and its bulk data is the value field (DS, FL,
    /// FD, IS, SL, SS, SV, UL, US, UV): a URI is written under that VR, and `None` lets it go as
    /// `InlineBinary` under UN (lossless: its own VR). Any other such element is asked about as
    /// for UN by default, its URI written under UN; in lossless mode, under a VR without a
    /// `BulkDataURI` or of UTF-8 bulk data (LT, ST, UC, UT), it is not asked.
    ///
    /// A value left unread is offered too, of any length, and the element gives the callback the
    /// value's offset and length ([`Value::Deferred`], [`Value::DeferredEncapsulated`]). It has
    /// nothing to encode inline, so `None` for it, like a VR that allows no `BulkDataURI`, fails
    /// with [`JsonError::DeferredValue`].
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::json::Json;
    /// use dcmkit::object::{DataElement, Dataset};
    ///
    /// let mut item = Dataset::new();
    /// item.insert(DataElement::bytes(tags::LUT_DATA, Vr::Ow, vec![0; 4096]));
    /// let mut set = Dataset::new();
    /// set.insert(DataElement::sequence(tags::VOILUT_SEQUENCE, vec![item]));
    ///
    /// let text = Json::dataset(&set)
    ///     .bulk_data(&|path, element| {
    ///         (element.value_len() > 1024).then(|| format!("bulk/{}/{:?}", path.len(), path[0].1))
    ///     })
    ///     .to_json()?;
    /// assert_eq!(
    ///     text,
    ///     r#"{"00283010":{"vr":"SQ","Value":[{"00283006":{"vr":"OW","BulkDataURI":"bulk/1/0"}}]}}"#
    /// );
    /// # Ok::<(), dcmkit::object::json::JsonError>(())
    /// ```
    #[must_use]
    #[allow(
        clippy::type_complexity,
        reason = "the callback's signature, spelled out where its documentation is"
    )]
    pub fn bulk_data(
        mut self,
        uri: &'a dyn Fn(&[(Tag, usize)], &DataElement<'_>) -> Option<String>,
    ) -> Self {
        self.bulk_data = Some(uri);
        self
    }

    /// The JSON text.
    ///
    /// Fails in [strict](Self::strict) mode with [`JsonError::Value`], and in either mode with
    /// [`JsonError::DeferredValue`] for a value left unread that no `BulkDataURI` stands for.
    pub fn to_json(&self) -> Result<String, JsonError> {
        let mut text = String::new();
        self.encode(&mut text).map_err(|stop| match stop {
            Stop::Value(error) => error,
            // Writing into a `String` does not fail.
            Stop::Write => JsonError::Io(io::Error::other("formatter error")),
        })?;
        Ok(text)
    }

    /// Writes the JSON text into `out` as it is encoded, without building it in memory first.
    ///
    /// The output goes out in many small writes: wrap an unbuffered writer in an
    /// [`io::BufWriter`]. A failure on a value stops the output where the value is, so what was
    /// written before it is not a complete JSON text; use
    /// [`to_json`](Self::to_json) to get all or nothing.
    pub fn write_to(&self, out: impl io::Write) -> Result<(), JsonError> {
        let mut adapter = IoAdapter {
            inner: out,
            error: None,
        };
        let result = self.encode(&mut adapter);
        match result {
            Ok(()) => Ok(()),
            Err(Stop::Value(error)) => Err(error),
            Err(Stop::Write) => Err(JsonError::Io(
                adapter
                    .error
                    .unwrap_or_else(|| io::Error::other("formatter error")),
            )),
        }
    }

    fn encode(&self, out: &mut impl fmt::Write) -> Result<(), Stop> {
        let mut encoder = Encoder {
            out,
            strict: self.strict,
            lossless: self.lossless,
            bulk_data: self.bulk_data,
            path: Vec::new(),
        };
        let charset = self
            .set
            .get(tags::SPECIFIC_CHARACTER_SET)
            .and_then(DataElement::value_bytes)
            .map_or_else(|| Charset::known(self.set.character_set()), Charset::of);
        encoder.dataset(self.set, charset)
    }
}

/// Why encoding stopped.
enum Stop {
    /// A non-conformant value in strict mode, or a value left unread with no URI to stand for it.
    Value(JsonError),
    /// The output failed.
    Write,
}

impl From<fmt::Error> for Stop {
    fn from(_: fmt::Error) -> Self {
        Self::Write
    }
}

/// `fmt::Write` over an `io::Write`, keeping the I/O error that `fmt::Error` cannot carry.
struct IoAdapter<W> {
    inner: W,
    error: Option<io::Error>,
}

impl<W: io::Write> fmt::Write for IoAdapter<W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.inner.write_all(s.as_bytes()).map_err(|error| {
            self.error = Some(error);
            fmt::Error
        })
    }
}

/// A `fmt::Write` that discards what it is given.
struct Discard;

impl fmt::Write for Discard {
    fn write_str(&mut self, _: &str) -> fmt::Result {
        Ok(())
    }
}

/// The VRs a `BulkDataURI` may stand for (PS3.18 §F.2.2).
const fn allows_bulk_data(vr: Vr) -> bool {
    matches!(
        vr,
        Vr::Ds
            | Vr::Fl
            | Vr::Fd
            | Vr::Is
            | Vr::Lt
            | Vr::Ob
            | Vr::Od
            | Vr::Of
            | Vr::Ol
            | Vr::Ov
            | Vr::Ow
            | Vr::Sl
            | Vr::Ss
            | Vr::St
            | Vr::Sv
            | Vr::Uc
            | Vr::Ul
            | Vr::Un
            | Vr::Us
            | Vr::Ut
            | Vr::Uv
    )
}

/// The VRs whose bulk data is UTF-8 text rather than the value field (PS3.18 §F.2.2 Note; SH,
/// LO and PN have no `BulkDataURI`).
const fn utf8_bulk_data(vr: Vr) -> bool {
    matches!(vr, Vr::Lt | Vr::St | Vr::Uc | Vr::Ut)
}

/// The encoding state: the output, the options, and the path to the current item.
struct Encoder<'o, 'a, W> {
    out: &'o mut W,
    strict: bool,
    lossless: bool,
    bulk_data: Option<&'a BulkData<'a>>,
    path: Vec<(Tag, usize)>,
}

impl<W: fmt::Write> Encoder<'_, '_, W> {
    /// Fails with `reason` in strict mode; leniently, lets the caller encode the value anyway.
    fn nonconformant(&self, element: &DataElement<'_>, reason: Reason) -> Result<(), Stop> {
        if self.strict {
            Err(Stop::Value(JsonError::Value {
                path: self.path.clone(),
                tag: element.tag,
                vr: element.vr,
                reason,
            }))
        } else {
            Ok(())
        }
    }

    /// One data set as a JSON object; `charset` is the Specific Character Set its values are
    /// encoded in.
    fn dataset(&mut self, set: &Dataset<'_>, charset: Charset) -> Result<(), Stop> {
        self.out.write_char('{')?;
        let mut first = true;
        // Group Length elements are not part of the model (§F.2.2).
        for element in set.iter().filter(|element| !element.tag.is_group_length()) {
            if !first {
                self.out.write_char(',')?;
            }
            first = false;
            self.element(element, charset)?;
        }
        self.out.write_char('}')?;
        Ok(())
    }

    /// One attribute object, with its key.
    fn element(&mut self, element: &DataElement<'_>, charset: Charset) -> Result<(), Stop> {
        let tag = element.tag;
        let mut vr = self.json_vr(element)?;
        // A value field the `Value` form cannot carry goes as `InlineBinary`, under the VR this
        // decides, unless the caller's `BulkDataURI` stands for it: known before the VR is
        // written.
        let mut raw = false;
        // The callback's answer, once it has been asked.
        let mut asked: Option<Option<String>> = None;
        if let Value::Bytes(bytes) = &element.value
            && !bytes.is_empty()
            && vr == element.vr
            && let Some(raw_vr) = self.raw_form(element, bytes, charset)?
        {
            raw = true;
            if allows_bulk_data(element.vr) && !utf8_bulk_data(element.vr) {
                // A URI under the element's own VR, which §F.2.2 lists, keeps the VR: the bulk
                // data is the value field as it is.
                let uri = self.uri(element);
                vr = if uri.is_some() { element.vr } else { raw_vr };
                asked = Some(uri);
            } else {
                vr = raw_vr;
                // Bulk data of LT, ST, UC and UT is UTF-8 (§F.2.2 Note), which text that does
                // not decode cannot be: a URI may stand for it only as UN.
                if vr != Vr::Un {
                    asked = Some(None);
                }
            }
        }
        write!(
            self.out,
            "\"{:04X}{:04X}\":{{\"vr\":\"{}\"",
            tag.group,
            tag.element,
            vr.code()
        )?;
        match &element.value {
            Value::Sequence(items) => self.sequence(tag, items, charset)?,
            Value::Encapsulated(data) => {
                if !self.bulk_data_uri(element, vr)? {
                    self.out.write_str(",\"InlineBinary\":\"")?;
                    encapsulated_value_field(data, self.out)?;
                    self.out.write_char('"')?;
                }
            }
            // An empty element has no value of any kind (§F.2.5).
            Value::Bytes(bytes) if bytes.is_empty() => {}
            Value::Bytes(bytes) => {
                // The caller's URI first, for the VR written (§F.2.2 lists UN, not LO).
                let uri_written = match asked {
                    Some(Some(uri)) => {
                        self.write_uri(&uri)?;
                        true
                    }
                    Some(None) => false,
                    None => self.bulk_data_uri(element, vr)?,
                };
                if !uri_written {
                    if raw {
                        self.inline_binary(bytes)?;
                    } else {
                        self.values(element, vr, bytes, charset)?;
                    }
                }
            }
            Value::Deferred(_) | Value::DeferredEncapsulated(_) => {
                if !self.bulk_data_uri(element, vr)? {
                    return Err(Stop::Value(JsonError::DeferredValue {
                        path: self.path.clone(),
                        tag,
                        vr: element.vr,
                    }));
                }
            }
        }
        self.out.write_char('}')?;
        Ok(())
    }

    /// The VR the attribute object names: the element's, unless its value is of a kind the VR
    /// cannot hold.
    fn json_vr(&self, element: &DataElement<'_>) -> Result<Vr, Stop> {
        let vr = element.vr;
        match (&element.value, vr) {
            // UN of undefined length is a sequence in Implicit VR LE (PS3.5 §6.2.2).
            (Value::Sequence(_), Vr::Sq | Vr::Un) => Ok(Vr::Sq),
            (Value::Encapsulated(_) | Value::DeferredEncapsulated(_), Vr::Ob | Vr::Ow)
            | (Value::Bytes(_) | Value::Deferred(_), _)
                if vr != Vr::Sq =>
            {
                Ok(vr)
            }
            (Value::Sequence(_), _) => {
                self.nonconformant(element, Reason::VrMismatch)?;
                Ok(Vr::Sq)
            }
            (Value::Encapsulated(_) | Value::DeferredEncapsulated(_), _) => {
                self.nonconformant(element, Reason::VrMismatch)?;
                Ok(Vr::Ob)
            }
            (Value::Bytes(_) | Value::Deferred(_), _) => {
                self.nonconformant(element, Reason::VrMismatch)?;
                Ok(Vr::Un)
            }
        }
    }

    /// The VR to write the non-empty value field `bytes` of `element` under as `InlineBinary`,
    /// or `None` to write its values as usual.
    ///
    /// Leniently, a field the `Value` form would lose bytes of — text that does not decode in
    /// its character set or does not encode back in it, a binary field that is not a whole
    /// number of values — goes as
    /// `InlineBinary`: under `UN`, which §F.2.2 allows it for, or in lossless mode under its own
    /// VR. Strictly, those fail where the values are written, as before. In lossless mode, a
    /// text field with a value that ends with a NUL ([`drops_nul`]) goes under its own VR too,
    /// and so does a PN field the `Value` form loses bytes of — a value that ends with an empty
    /// component group, that has a component with leading or trailing spaces, or a group of
    /// `^` only.
    fn raw_form(
        &self,
        element: &DataElement<'_>,
        bytes: &[u8],
        charset: Charset,
    ) -> Result<Option<Vr>, Stop> {
        let vr = element.vr;
        if !self.strict && !carries(vr, bytes, charset) {
            return Ok(Some(if self.lossless { vr } else { Vr::Un }));
        }
        if self.lossless && is_text(vr) && drops_nuls(vr, bytes, charset) {
            // Strict mode takes precedence: the values must pass what writing them checks.
            if self.strict {
                self.check_values(element, bytes, charset)?;
            }
            return Ok(Some(vr));
        }
        if self.lossless && vr == Vr::Pn && self.groups_lose_bytes(element, bytes, charset)? {
            return Ok(Some(Vr::Pn));
        }
        Ok(None)
    }

    /// Checks the values of the non-empty field `bytes` of `element` as strict mode checks them
    /// when it writes them, writing nothing: for a field written as `InlineBinary` in lossless
    /// mode that strict mode must still fail on.
    fn check_values(
        &self,
        element: &DataElement<'_>,
        bytes: &[u8],
        charset: Charset,
    ) -> Result<(), Stop> {
        let mut discard = Discard;
        let mut dry = Encoder {
            out: &mut discard,
            strict: true,
            lossless: false,
            bulk_data: None,
            path: self.path.clone(),
        };
        dry.values(element, element.vr, bytes, charset)
    }

    /// Whether the `Value` form loses bytes of one of the values of the PN field `bytes`: one
    /// that, its padding trimmed, ends with an empty component group after a delimiter `=`
    /// (PS3.5 §6.2.1), which it drops, that has a component with leading or trailing spaces,
    /// which it drops (PS3.5 Table 6.2-1), or that has a group of component delimiters
    /// `^` (and spaces) only, which it drops as an empty group (PS3.5 §7.4.1; `^`, `^=B`,
    /// `A=^`) ([`name_groups`]). Only the first two `=` are
    /// delimiters: beyond them `=` is text of the phonetic group, which it keeps (`===`,
    /// `A=B=C=`). Every value is decoded, and in
    /// strict mode checked as [`person_name`](Self::person_name) checks it, so that strict mode
    /// fails here as it would when writing the values.
    fn groups_lose_bytes(
        &self,
        element: &DataElement<'_>,
        bytes: &[u8],
        charset: Charset,
    ) -> Result<bool, Stop> {
        let values = charset.set.split_values(Vr::Pn, bytes).unwrap_or_default();
        let mut found = false;
        for (index, value) in values.into_iter().enumerate() {
            if value.is_empty() {
                continue;
            }
            let text = self.decode(element, index, value, charset)?;
            let text = characters(Vr::Pn, &text);
            if name_groups(text)[2].contains('=') {
                self.nonconformant(element, Reason::TooManyGroups { index })?;
            }
            // Split as `name_groups` splits it: a component loses its leading and trailing
            // spaces (those at the end of the value aside, which are padding), an empty last
            // group (after one of the first two delimiters) is left out with its delimiter, and
            // a group of `^` (and spaces) only is left out with its delimiters. A `=` beyond
            // those is text of the phonetic group, written as it is.
            let mut groups = text.splitn(3, '=').peekable();
            let mut first = true;
            while let Some(group) = groups.next() {
                let last = groups.peek().is_none();
                if matches!(trimmed_components(group), Cow::Owned(_))
                    || (last && !first && group.is_empty())
                    || (group.contains('^') && delimiters_only(group))
                {
                    found = true;
                }
                first = false;
            }
        }
        Ok(found)
    }

    /// The value field `bytes` as `InlineBinary`, base64 (§F.2.7).
    fn inline_binary(&mut self, bytes: &[u8]) -> Result<(), Stop> {
        self.out.write_str(",\"InlineBinary\":\"")?;
        let mut base64 = Base64::default();
        base64.feed(bytes, self.out)?;
        base64.finish(self.out)?;
        self.out.write_char('"')?;
        Ok(())
    }

    /// Writes the `BulkDataURI` the caller chose for `element`, if any; returns whether it did.
    /// `vr` is the VR the attribute object names.
    fn bulk_data_uri(&mut self, element: &DataElement<'_>, vr: Vr) -> Result<bool, Stop> {
        if !allows_bulk_data(vr) {
            return Ok(false);
        }
        let Some(uri) = self.uri(element) else {
            return Ok(false);
        };
        self.write_uri(&uri)?;
        Ok(true)
    }

    /// The URI the caller's callback chooses for `element`, if there is a callback.
    fn uri(&self, element: &DataElement<'_>) -> Option<String> {
        self.bulk_data
            .and_then(|bulk_data| bulk_data(&self.path, element))
    }

    /// Writes `uri` as the `BulkDataURI` member.
    fn write_uri(&mut self, uri: &str) -> Result<(), Stop> {
        self.out.write_str(",\"BulkDataURI\":")?;
        write_string(self.out, uri)?;
        Ok(())
    }

    /// A sequence's items as nested objects (§F.2.2), none for an empty sequence (§F.2.5).
    fn sequence(&mut self, tag: Tag, items: &[Dataset<'_>], charset: Charset) -> Result<(), Stop> {
        if items.is_empty() {
            return Ok(());
        }
        self.out.write_str(",\"Value\":[")?;
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                self.out.write_char(',')?;
            }
            // An item's own Specific Character Set replaces the enclosing one
            // (PS3.3 §C.12.1.1.2).
            let item_charset = item
                .get(tags::SPECIFIC_CHARACTER_SET)
                .and_then(DataElement::value_bytes)
                .map_or(charset, Charset::of);
            self.path.push((tag, index));
            self.dataset(item, item_charset)?;
            self.path.pop();
        }
        self.out.write_char(']')?;
        Ok(())
    }

    /// The `Value` array or `InlineBinary` of a non-empty byte value of VR `vr`.
    fn values(
        &mut self,
        element: &DataElement<'_>,
        vr: Vr,
        bytes: &[u8],
        charset: Charset,
    ) -> Result<(), Stop> {
        match vr {
            Vr::Ae
            | Vr::As
            | Vr::Cs
            | Vr::Da
            | Vr::Dt
            | Vr::Lo
            | Vr::Lt
            | Vr::Sh
            | Vr::St
            | Vr::Tm
            | Vr::Uc
            | Vr::Ui
            | Vr::Ur
            | Vr::Ut => self.text_values(element, vr, bytes, charset, Self::string),
            Vr::Ds => self.text_values(element, vr, bytes, charset, Self::decimal),
            Vr::Is => self.text_values(element, vr, bytes, charset, Self::integer),
            Vr::Pn => self.text_values(element, vr, bytes, charset, Self::person_name),
            Vr::At => self.binary_values(element, bytes, 4, |out, value| {
                let [g0, g1, e0, e1] = value else {
                    return Err(fmt::Error);
                };
                let tag = Tag::new(
                    u16::from_le_bytes([*g0, *g1]),
                    u16::from_le_bytes([*e0, *e1]),
                );
                write!(out, "\"{:04X}{:04X}\"", tag.group, tag.element)
            }),
            Vr::Us => self.binary_values(element, bytes, 2, |out, value| {
                write!(out, "{}", u16::from_le_bytes(array(value)?))
            }),
            Vr::Ss => self.binary_values(element, bytes, 2, |out, value| {
                write!(out, "{}", i16::from_le_bytes(array(value)?))
            }),
            Vr::Ul => self.binary_values(element, bytes, 4, |out, value| {
                write!(out, "{}", u32::from_le_bytes(array(value)?))
            }),
            Vr::Sl => self.binary_values(element, bytes, 4, |out, value| {
                write!(out, "{}", i32::from_le_bytes(array(value)?))
            }),
            Vr::Uv => self.binary_values(element, bytes, 8, |out, value| {
                write!(out, "\"{}\"", u64::from_le_bytes(array(value)?))
            }),
            Vr::Sv => self.binary_values(element, bytes, 8, |out, value| {
                write!(out, "\"{}\"", i64::from_le_bytes(array(value)?))
            }),
            Vr::Fl => self.float_values(element, bytes, 4, |value| {
                let value = f32::from_le_bytes(array(value)?);
                Ok((f64::from(value), FloatText::F32(value)))
            }),
            Vr::Fd => self.float_values(element, bytes, 8, |value| {
                let value = f64::from_le_bytes(array(value)?);
                Ok((value, FloatText::F64(value)))
            }),
            // OB, OD, OF, OL, OV, OW, UN, and any VR a later edition adds: the value field as
            // base64 (§F.2.7).
            _ => self.inline_binary(bytes),
        }
    }

    /// The `Value` array of a character-string VR: each value decoded and written by `write`,
    /// an empty one as `null` (§F.2.5). None if the field holds only empty values.
    ///
    /// A value is empty if it has no characters ([`characters`]): zero length, or under ISO
    /// 2022 code extensions escape sequences alone, which are not characters (PS3.5 §6.2); for
    /// PN, also a value of empty component groups only.
    fn text_values(
        &mut self,
        element: &DataElement<'_>,
        vr: Vr,
        bytes: &[u8],
        charset: Charset,
        write: fn(&mut Self, &DataElement<'_>, usize, &str) -> Result<(), Stop>,
    ) -> Result<(), Stop> {
        let charset = if vr.uses_specific_character_set() {
            charset
        } else {
            Charset::known(SpecificCharacterSet::Default)
        };
        let values = charset.set.split_values(vr, bytes).unwrap_or_default();
        // A field of empty values only holds no value (PS3.5 §6.4), and an element without a
        // value has no `Value` (PS3.18 §F.2.5) — not `[null]`, which says one empty value (and
        // decodes to a Value Length of 0, encoded without `Value`). Splitting leaves no values
        // of a field of padding and backslashes; what decodes to no characters is found here.
        if self.only_empty_values(element, vr, &values, charset)? {
            return Ok(());
        }
        self.out.write_str(",\"Value\":[")?;
        for (index, value) in values.into_iter().enumerate() {
            if index > 0 {
                self.out.write_char(',')?;
            }
            let value = without_padding(vr, value);
            if value.is_empty() {
                self.out.write_str("null")?;
                continue;
            }
            let text = self.decode(element, index, value, charset)?;
            let text = characters(vr, &text);
            if text.is_empty() {
                // Escape sequences alone: no characters, an empty value.
                self.out.write_str("null")?;
                continue;
            }
            write(self, element, index, text)?;
        }
        self.out.write_char(']')?;
        Ok(())
    }

    /// Whether every one of the `values` of `vr` (as split) is empty as
    /// [`text_values`](Self::text_values) writes it: no characters, or for PN only empty
    /// component groups ([`name_groups`]), decoded under `charset`. A PN value whose component
    /// groups are all empty is an empty value, since trailing null groups and their delimiters
    /// may be omitted (PS3.5 §6.2): `=` is the same name as the zero-length one, and so are
    /// `^` and `^=^`, delimiters alone (PS3.5 §7.4.1).
    ///
    /// Stops at the first value that has a character; a value that cannot be decoded fails here
    /// in strict mode as it would when written, every value before it being empty.
    fn only_empty_values(
        &self,
        element: &DataElement<'_>,
        vr: Vr,
        values: &[&[u8]],
        charset: Charset,
    ) -> Result<bool, Stop> {
        for (index, &value) in values.iter().enumerate() {
            let value = without_padding(vr, value);
            if value.is_empty() {
                continue;
            }
            // Its padding trimmed, a value without escape sequences has a character.
            if vr != Vr::Pn && !value.contains(&ESC) {
                return Ok(false);
            }
            let text = self.decode(element, index, value, charset)?;
            let text = characters(vr, &text);
            let empty = if vr == Vr::Pn {
                name_groups(text).iter().all(|group| group.is_empty())
            } else {
                text.is_empty()
            };
            if !empty {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Value number `index` decoded under `charset`; leniently, with U+FFFD for what cannot be.
    /// (The lenient encoding writes a field with such a value as `InlineBinary` instead, so that
    /// replacement is not written.) Strictly, an escape sequence of a set (0008,0005) does not
    /// declare fails as well.
    fn decode<'v>(
        &self,
        element: &DataElement<'_>,
        index: usize,
        value: &'v [u8],
        charset: Charset,
    ) -> Result<Cow<'v, str>, Stop> {
        let set = value_set(value, charset);
        match set.decode(value) {
            Ok(text) => {
                // Decoding reads an escape sequence of any set it knows; the data set's
                // character repertoire is the sets (0008,0005) declares (PS3.5 §6.1.2.4,
                // §6.1.2.5.4; PS3.18 §F.2.3).
                if self.strict
                    && let SpecificCharacterSet::CodeExtensions(extensions) = set
                    && let Some(offset) = extensions.undeclared_escape(value)
                {
                    self.nonconformant(element, Reason::UndeclaredCharacterSet { index, offset })?;
                }
                Ok(text)
            }
            // Decoding reports no `Unencodable`; an offset is all either has to tell.
            Err(CharsetError::InvalidByte { offset } | CharsetError::Unencodable { offset }) => {
                self.nonconformant(element, Reason::InvalidText { index, offset })?;
                Ok(set.decode_lossy(value))
            }
            Err(CharsetError::Unsupported) => {
                self.nonconformant(element, Reason::UnsupportedCharacterSet { index })?;
                Ok(SpecificCharacterSet::Default.decode_lossy(value))
            }
        }
    }

    fn string(&mut self, _: &DataElement<'_>, _: usize, text: &str) -> Result<(), Stop> {
        Ok(write_string(self.out, text)?)
    }

    /// A DS value: a JSON number written from its text, or leniently a string.
    fn decimal(&mut self, element: &DataElement<'_>, index: usize, text: &str) -> Result<(), Stop> {
        let text = text.trim_matches(' ');
        match parse_decimal_string(text) {
            Ok(_) => Ok(write_decimal(self.out, text)?),
            Err(source) => {
                self.nonconformant(element, Reason::NotANumber { index, source })?;
                Ok(write_string(self.out, text)?)
            }
        }
    }

    /// An IS value: a JSON number, or leniently a string.
    fn integer(&mut self, element: &DataElement<'_>, index: usize, text: &str) -> Result<(), Stop> {
        let text = text.trim_matches(' ');
        match parse_integer_string(text) {
            Ok(number) => Ok(write!(self.out, "{number}")?),
            Err(source) => {
                self.nonconformant(element, Reason::NotANumber { index, source })?;
                Ok(write_string(self.out, text)?)
            }
        }
    }

    /// A PN value: an object of its non-empty component groups (§F.2.2), or `null` if all are
    /// empty; a group of component delimiters `^` only is empty ([`name_groups`]).
    fn person_name(
        &mut self,
        element: &DataElement<'_>,
        index: usize,
        text: &str,
    ) -> Result<(), Stop> {
        let [alphabetic, ideographic, phonetic] = name_groups(text);
        if phonetic.contains('=') {
            self.nonconformant(element, Reason::TooManyGroups { index })?;
        }
        let groups = [
            ("Alphabetic", alphabetic),
            ("Ideographic", ideographic),
            ("Phonetic", phonetic),
        ];
        if groups.iter().all(|(_, group)| group.is_empty()) {
            self.out.write_str("null")?;
            return Ok(());
        }
        self.out.write_char('{')?;
        let mut first = true;
        for (name, group) in groups {
            if group.is_empty() {
                continue;
            }
            if !first {
                self.out.write_char(',')?;
            }
            first = false;
            write!(self.out, "\"{name}\":")?;
            write_string(self.out, &group)?;
        }
        self.out.write_char('}')?;
        Ok(())
    }

    /// The whole values of a binary VR of `size` bytes each, written by `write`; the trailing
    /// bytes of a field that is not a multiple of `size` are non-conformant.
    fn binary_values(
        &mut self,
        element: &DataElement<'_>,
        bytes: &[u8],
        size: usize,
        write: impl Fn(&mut W, &[u8]) -> fmt::Result,
    ) -> Result<(), Stop> {
        let values = bytes.chunks_exact(size);
        if !values.remainder().is_empty() {
            self.nonconformant(
                element,
                Reason::LengthNotMultiple {
                    length: bytes.len(),
                    size,
                },
            )?;
        }
        if values.len() == 0 {
            return Ok(());
        }
        self.out.write_str(",\"Value\":[")?;
        for (index, value) in values.enumerate() {
            if index > 0 {
                self.out.write_char(',')?;
            }
            write(self.out, value)?;
        }
        self.out.write_char(']')?;
        Ok(())
    }

    /// The values of FL or FD: JSON numbers, or leniently strings for NaN and the infinities.
    fn float_values(
        &mut self,
        element: &DataElement<'_>,
        bytes: &[u8],
        size: usize,
        read: impl Fn(&[u8]) -> Result<(f64, FloatText), fmt::Error>,
    ) -> Result<(), Stop> {
        // Checked up front: the writer below cannot fail on a value in strict mode.
        for (index, value) in bytes.chunks_exact(size).enumerate() {
            let (value, _) = read(value)?;
            if !value.is_finite() {
                self.nonconformant(element, Reason::NotFinite { index })?;
            }
        }
        self.binary_values(element, bytes, size, |out, value| {
            let (_, text) = read(value)?;
            text.write(out)
        })
    }
}

/// The character set a data set's text values are encoded in.
#[derive(Clone, Copy)]
struct Charset {
    /// Its Specific Character Set.
    set: SpecificCharacterSet,
    /// For an [`Unsupported`](SpecificCharacterSet::Unsupported) one with several values, value
    /// 1 an ISO 2022 term: the repertoire value 1 names, if this library decodes it
    /// (PS3.5 §6.1.2.5.3).
    initial: Option<SpecificCharacterSet>,
}

impl Charset {
    /// The character set a Specific Character Set (0008,0005) value field names.
    fn of(value: &[u8]) -> Self {
        let set = SpecificCharacterSet::from_value(value);
        let initial = if set == SpecificCharacterSet::Unsupported {
            initial_repertoire(value)
        } else {
            None
        };
        Self { set, initial }
    }

    /// `set`, without its value field: an Unsupported one's initial repertoire is unknown.
    const fn known(set: SpecificCharacterSet) -> Self {
        Self { set, initial: None }
    }

    /// `text`, a value of `vr`, encoded in this character set as [`JsonDecoder`] encodes it, the
    /// inverse of the encoder's decoding: under an unsupported set that names an ISO 2022 term
    /// in value 1, in the repertoire value 1 names, else as ASCII.
    fn encode_value(self, vr: Vr, text: &str) -> Result<Cow<'_, [u8]>, EncodeError> {
        let set = match self.set {
            SpecificCharacterSet::Unsupported => match self.initial {
                Some(initial) => initial,
                None => SpecificCharacterSet::Default,
            },
            set => set,
        };
        set.encode_value(vr, text)
    }
}

/// The ESCAPE that starts an ISO 2022 escape sequence.
const ESC: u8 = 0x1B;

/// The character set the text `value` is decoded in, in a data set of `charset`.
fn value_set(value: &[u8], charset: Charset) -> SpecificCharacterSet {
    match charset.set {
        SpecificCharacterSet::Unsupported if !value.contains(&ESC) => match charset.initial {
            // Code extensions, but no escape sequence in this value: it is all in the
            // repertoire value 1 of (0008,0005) names, which is in effect at the start of
            // every value (PS3.5 §6.1.2.5.3) — JIS X 0201 for `ISO 2022 IR 13`, where
            // 05/12 is YEN SIGN and 07/14 OVERLINE.
            Some(initial) => initial,
            // A term the standard does not define is taken to keep ASCII as is. Anything
            // else in it is beyond this library.
            None if value.is_ascii() => SpecificCharacterSet::Default,
            None => SpecificCharacterSet::Unsupported,
        },
        set => set,
    }
}

/// The character-string VRs, whose values the encoding decodes as text (PS3.18 Table F.2.3-1).
const fn is_text(vr: Vr) -> bool {
    matches!(
        vr,
        Vr::Ae
            | Vr::As
            | Vr::Cs
            | Vr::Da
            | Vr::Ds
            | Vr::Dt
            | Vr::Is
            | Vr::Lo
            | Vr::Lt
            | Vr::Pn
            | Vr::Sh
            | Vr::St
            | Vr::Tm
            | Vr::Uc
            | Vr::Ui
            | Vr::Ur
            | Vr::Ut
    )
}

/// The size of one value of the binary VRs the encoding writes as `Value` numbers or tags
/// (PS3.5 Table 6.2-1).
const fn value_size(vr: Vr) -> Option<usize> {
    match vr {
        Vr::Us | Vr::Ss => Some(2),
        Vr::At | Vr::Ul | Vr::Sl | Vr::Fl => Some(4),
        Vr::Uv | Vr::Sv | Vr::Fd => Some(8),
        _ => None,
    }
}

/// Whether the `Value` form carries every byte of the value field `bytes` of `vr`, in a data
/// set of `charset`, as far as the encoding can tell: false for text that does not decode in
/// its character set ([`Reason::InvalidText`], [`Reason::UnsupportedCharacterSet`]) or does not
/// encode back in it as [`JsonDecoder`] encodes it ([`Reason::UndeclaredCharacterSet`]), and for
/// a binary field that is not a whole number of values ([`Reason::LengthNotMultiple`]).
///
/// Text decoding accepts the escape sequence of a set (0008,0005) does not declare, whose
/// characters the declared sets may not have. Text that decodes borrowed from its bytes is
/// ASCII or UTF-8 that those bytes encode, and is not encoded again.
fn carries(vr: Vr, bytes: &[u8], charset: Charset) -> bool {
    if let Some(size) = value_size(vr) {
        return bytes.len().is_multiple_of(size);
    }
    if !is_text(vr) {
        return true;
    }
    let charset = if vr.uses_specific_character_set() {
        charset
    } else {
        Charset::known(SpecificCharacterSet::Default)
    };
    charset
        .set
        .split_values(vr, bytes)
        .unwrap_or_default()
        .into_iter()
        .all(|value| match value_set(value, charset).decode(value) {
            Ok(Cow::Borrowed(_)) => true,
            Ok(Cow::Owned(text)) => charset.encode_value(vr, &text).is_ok(),
            Err(_) => false,
        })
}

/// Whether a value of the field `bytes` of the character-string VR `vr`, in a data set of
/// `charset`, ends with a NUL that the `Value` form drops ([`drops_nul`]).
fn drops_nuls(vr: Vr, bytes: &[u8], charset: Charset) -> bool {
    if !trailing_nuls_pad(vr) || !bytes.contains(&0) {
        return false;
    }
    let charset = if vr.uses_specific_character_set() {
        charset
    } else {
        Charset::known(SpecificCharacterSet::Default)
    };
    charset
        .set
        .split_values(vr, bytes)
        .unwrap_or_default()
        .into_iter()
        .any(|value| drops_nul(vr, value, charset))
}

/// A slice of exactly `N` bytes as an array.
fn array<const N: usize>(bytes: &[u8]) -> Result<[u8; N], fmt::Error> {
    bytes.try_into().map_err(|_| fmt::Error)
}

/// Whether the leading spaces of a value of `vr` are padding (PS3.5 Table 6.2-1): in AE and CS
/// leading and trailing spaces are "non-significant" and "not significant", and LO and SH are
/// each "a character string that may be padded with leading and/or trailing spaces". (DS and IS
/// allow them too, and drop them where they are written as numbers.)
const fn leading_spaces_pad(vr: Vr) -> bool {
    matches!(vr, Vr::Ae | Vr::Cs | Vr::Lo | Vr::Sh)
}

/// Whether trailing NULs of a value of the character-string VR `vr` are dropped as padding: of
/// every VR but UI, which pads with a NUL at the end of its field only (PS3.5 §6.2), and whose
/// values are not split by this rule.
///
/// PS3.5 §6.2 pads only UI with NUL, so a NUL at the end of a value of another VR is not
/// conformant padding. It is common, though, written by implementations that end text C-style,
/// and other toolkits drop it: the encoding reads it leniently as padding, so that `10.00\0` of
/// a DS is the number it means. It is dropped per value, with the spaces around it (`A \0 ` is
/// `A`, and `A\0\B\0` is `A` and `B`), as pydicom 3.0 reads it; DCMTK 3.7.0's `dcm2json` drops
/// only those at the end of the field (`A\0` and `B`). A NUL anywhere else is text.
/// [`Json::lossless`] keeps such NULs.
const fn trailing_nuls_pad(vr: Vr) -> bool {
    !matches!(vr, Vr::Ui)
}

/// The value `value` of `vr`, as split from its field, without the padding the split leaves:
/// the trailing NULs and the spaces around them ([`trailing_nuls_pad`]), and the leading spaces
/// of AE and CS, which are in the default repertoire. The leading spaces of LO and SH go once
/// the value is decoded ([`characters`]), so that the byte offsets of what decoding reports
/// stay those of the value as stored.
fn without_padding(vr: Vr, mut value: &[u8]) -> &[u8] {
    if trailing_nuls_pad(vr) {
        while let [rest @ .., b' ' | 0] = value {
            value = rest;
        }
    }
    if matches!(vr, Vr::Ae | Vr::Cs) {
        while let [b' ', rest @ ..] = value {
            value = rest;
        }
    }
    value
}

/// Whether the value `value` of `vr`, as split from its field, ends with a NUL that
/// [`without_padding`] drops, its spaces aside: one a lossless encoding must keep. A value with
/// escape sequences is decoded under `charset` to tell (one that does not decode is not this
/// case: its field does not go as `Value`).
fn drops_nul(vr: Vr, value: &[u8], charset: Charset) -> bool {
    if !trailing_nuls_pad(vr) {
        return false;
    }
    if !value.contains(&ESC) {
        let mut value = value;
        while let [rest @ .., b' '] = value {
            value = rest;
        }
        return value.last() == Some(&0);
    }
    value_set(value, charset)
        .decode(value)
        .is_ok_and(|text| text.trim_end_matches(' ').ends_with('\0'))
}

/// The characters of the decoded value `text` of `vr`, without the padding that its bytes may
/// still hold ([`without_padding`]). Its bytes come with their padding trimmed, but under ISO
/// 2022 code extensions escape sequences may follow the padding or come before the leading
/// spaces: they are not characters (PS3.5 §6.2, "Escape Sequences used for Code Extension
/// shall not be included in the count of characters"), so the spaces (and NULs) before
/// trailing ones end the value as well, and the spaces after leading ones start it. A value of
/// escape sequences alone has none.
fn characters(vr: Vr, text: &str) -> &str {
    let text = if trailing_nuls_pad(vr) {
        text.trim_end_matches([' ', '\0'])
    } else {
        text
    };
    if leading_spaces_pad(vr) {
        text.trim_start_matches(' ')
    } else {
        text
    }
}

/// A PN value's alphabetic, ideographic and phonetic component groups (PS3.5 §6.2.1), each
/// empty if absent; the phonetic one keeps any further `=` delimiters.
///
/// Each component of each group comes without its leading and trailing spaces
/// ([`trimmed_components`]): PS3.5 Table 6.2-1 (PN) allows them in a component and "considers
/// them insignificant" (` DOE ^ JOHN ` is `DOE^JOHN`). A group of spaces only is then empty.
/// Spaces inside a component (`DE LA CRUZ`) are kept as written.
///
/// A group of component delimiters `^` (and spaces) only is empty as well ([`delimiters_only`]):
/// its components are all null, and "the presence of component ("^") or component group ("=")
/// delimiters alone is not sufficient to satisfy non-empty requirements" (PS3.5 §7.4.1), so
/// it has none of the "non-empty name components" the model encodes (PS3.18 §F.2.2). A group
/// with text keeps its delimiters as written (`A^`, `^A`).
fn name_groups(text: &str) -> [Cow<'_, str>; 3] {
    let mut groups = text.splitn(3, '=');
    [(); 3].map(|()| {
        let group = trimmed_components(groups.next().unwrap_or_default());
        if delimiters_only(&group) {
            Cow::Borrowed("")
        } else {
            group
        }
    })
}

/// The PN component group `group` with the leading and trailing spaces of each of its
/// components, between the delimiters `^`, removed; the delimiters stay. In the phonetic group
/// of a value of more than three groups, a further `=` is text of a component (as the `Value`
/// form writes it, [`Reason::TooManyGroups`]), so the spaces beside it are not trimmed
/// (`C = D` stays).
fn trimmed_components(group: &str) -> Cow<'_, str> {
    let padded = |component: &str| component.starts_with(' ') || component.ends_with(' ');
    if !group.split('^').any(padded) {
        return Cow::Borrowed(group);
    }
    let components: Vec<&str> = group
        .split('^')
        .map(|component| component.trim_matches(' '))
        .collect();
    Cow::Owned(components.join("^"))
}

/// Whether the PN component group `group` holds component delimiters `^` and spaces only, so
/// no name component (PS3.5 §6.2, §7.4.1); true of the empty group too. A group holding a
/// further group delimiter `=` (the phonetic group of a value of more than three groups) has
/// text, the `=`.
fn delimiters_only(group: &str) -> bool {
    group.bytes().all(|byte| byte == b'^' || byte == b' ')
}

/// A float value for writing, at its own precision.
#[derive(Clone, Copy)]
enum FloatText {
    F32(f32),
    F64(f64),
}

impl FloatText {
    /// A JSON number in the shortest form that reads back as the value, in exponential
    /// notation outside `[1e-6, 1e21)`; NaN and the infinities as strings.
    fn write(&self, out: &mut impl fmt::Write) -> fmt::Result {
        let wide = match *self {
            Self::F32(value) => f64::from(value),
            Self::F64(value) => value,
        };
        if wide.is_nan() {
            return out.write_str("\"NaN\"");
        }
        if wide.is_infinite() {
            return out.write_str(if wide > 0.0 {
                "\"Infinity\""
            } else {
                "\"-Infinity\""
            });
        }
        let plain = wide == 0.0 || (1e-6..1e21).contains(&wide.abs());
        match (*self, plain) {
            (Self::F32(value), true) => write!(out, "{value}"),
            (Self::F32(value), false) => write!(out, "{value:e}"),
            (Self::F64(value), true) => write!(out, "{value}"),
            (Self::F64(value), false) => write!(out, "{value:e}"),
        }
    }
}

/// Writes a valid Decimal String (`text`, without spaces) as a JSON number with the same digits
/// (RFC 8259 §6): no `+` sign, no leading zeros, a `0` before a bare fraction, no `.` without
/// digits after it.
fn write_decimal(out: &mut impl fmt::Write, text: &str) -> fmt::Result {
    let (negative, unsigned) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at..])),
        None => (unsigned, None),
    };
    let (integer, fraction) = match mantissa.find('.') {
        Some(at) => (&mantissa[..at], &mantissa[at + 1..]),
        None => (mantissa, ""),
    };
    let integer = integer.trim_start_matches('0');
    if negative {
        out.write_char('-')?;
    }
    out.write_str(if integer.is_empty() { "0" } else { integer })?;
    if !fraction.is_empty() {
        out.write_char('.')?;
        out.write_str(fraction)?;
    }
    if let Some(exponent) = exponent {
        out.write_str(exponent)?;
    }
    Ok(())
}

/// Writes `text` as a JSON string, escaped per RFC 8259 §7: the quotation mark, the reverse
/// solidus and the control characters U+0000 to U+001F.
fn write_string(out: &mut impl fmt::Write, text: &str) -> fmt::Result {
    out.write_char('"')?;
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| c == '"' || c == '\\' || c < ' ') {
        out.write_str(&rest[..at])?;
        let c = rest[at..].chars().next().unwrap_or_default();
        match c {
            '"' => out.write_str("\\\"")?,
            '\\' => out.write_str("\\\\")?,
            '\n' => out.write_str("\\n")?,
            '\r' => out.write_str("\\r")?,
            '\t' => out.write_str("\\t")?,
            '\u{8}' => out.write_str("\\b")?,
            '\u{c}' => out.write_str("\\f")?,
            _ => write!(out, "\\u{:04x}", u32::from(c))?,
        }
        rest = &rest[at + c.len_utf8()..];
    }
    out.write_str(rest)?;
    out.write_char('"')
}

/// Writes the Value Field of encapsulated Pixel Data as encoded (PS3.5 Annex A.4, Table A.4-1)
/// in base64: the Basic Offset Table item, an item per fragment, and the Sequence Delimitation
/// Item, all little endian.
fn encapsulated_value_field(
    data: &EncapsulatedPixelData<'_>,
    out: &mut impl fmt::Write,
) -> fmt::Result {
    let mut base64 = Base64::default();
    base64.feed(&item_header(tags::ITEM, data.offset_table.len() * 4), out)?;
    for offset in &data.offset_table {
        base64.feed(&offset.to_le_bytes(), out)?;
    }
    for fragment in &data.fragments {
        base64.feed(&item_header(tags::ITEM, fragment.len()), out)?;
        base64.feed(fragment, out)?;
    }
    base64.feed(&item_header(tags::SEQUENCE_DELIMITATION_ITEM, 0), out)?;
    base64.finish(out)
}

/// The tag and length of an item or delimiter in Explicit VR Little Endian (PS3.5 §7.5).
fn item_header(tag: Tag, length: usize) -> [u8; 8] {
    // A fragment beyond 4 GiB cannot have been read from a file; one built in memory is
    // clamped.
    let length = u32::try_from(length).unwrap_or(u32::MAX);
    let mut header = [0; 8];
    header[..2].copy_from_slice(&tag.group.to_le_bytes());
    header[2..4].copy_from_slice(&tag.element.to_le_bytes());
    header[4..].copy_from_slice(&length.to_le_bytes());
    header
}

/// The base64 alphabet (RFC 4648 §4, Table 1).
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// A streaming base64 encoder (RFC 4648 §4, with padding): bytes are fed in any number of
/// pieces, and [`finish`](Self::finish) writes the final, padded quantum.
#[derive(Default)]
struct Base64 {
    /// The bytes of an incomplete 24-bit group carried over to the next piece.
    carry: [u8; 3],
    carried: usize,
}

impl Base64 {
    /// Encodes `bytes`, writing every complete 24-bit group.
    fn feed(&mut self, mut bytes: &[u8], out: &mut impl fmt::Write) -> fmt::Result {
        while self.carried > 0 {
            let Some((&byte, rest)) = bytes.split_first() else {
                return Ok(());
            };
            self.carry[self.carried] = byte;
            self.carried += 1;
            bytes = rest;
            if self.carried == 3 {
                self.carried = 0;
                out.write_str(as_str(&quantum(self.carry))?)?;
            }
        }
        let mut groups = bytes.chunks_exact(3);
        let mut buffer = [0; 4 * 256];
        let mut filled = 0;
        for group in &mut groups {
            let encoded = quantum(array(group)?);
            buffer[filled..filled + 4].copy_from_slice(&encoded);
            filled += 4;
            if filled == buffer.len() {
                out.write_str(as_str(&buffer)?)?;
                filled = 0;
            }
        }
        out.write_str(as_str(&buffer[..filled])?)?;
        let rest = groups.remainder();
        self.carry[..rest.len()].copy_from_slice(rest);
        self.carried = rest.len();
        Ok(())
    }

    /// Writes the last, incomplete group, padded with `=`.
    fn finish(self, out: &mut impl fmt::Write) -> fmt::Result {
        let mut last = [0; 3];
        last[..self.carried].copy_from_slice(&self.carry[..self.carried]);
        let mut encoded = quantum(last);
        match self.carried {
            0 => return Ok(()),
            1 => encoded[2..].copy_from_slice(b"=="),
            _ => encoded[3] = b'=',
        }
        out.write_str(as_str(&encoded)?)
    }
}

/// One 24-bit group as four base64 characters.
fn quantum([a, b, c]: [u8; 3]) -> [u8; 4] {
    let bits = u32::from_be_bytes([0, a, b, c]);
    [18, 12, 6, 0].map(|shift| BASE64[((bits >> shift) & 0x3F) as usize])
}

/// Base64 output as text; it is ASCII.
fn as_str(bytes: &[u8]) -> Result<&str, fmt::Error> {
    std::str::from_utf8(bytes).map_err(|_| fmt::Error)
}

#[cfg(test)]
mod tests;
