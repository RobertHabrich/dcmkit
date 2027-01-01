use std::borrow::Cow;
use std::io::{self, Read, Seek};

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::encoding::{ByteOrder, RawElement, SequenceLength, swap_value_bytes};

use crate::object::charset::{CharsetError, SpecificCharacterSet};
use crate::object::dataset::Dataset;
use crate::object::date_time::{Date, DateTime, Time};
use crate::object::deferred::{DeferredPixelData, DeferredValue};
use crate::object::encapsulated::EncapsulatedPixelData;
use crate::object::number::{parse_decimal_string, parse_integer_string};
use crate::object::numeric::{self, LeValue};
use crate::object::person_name::PersonName;
use crate::object::text::{TextError, trim_padding};

/// Why a typed accessor of [`DataElement`] could not produce its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ValueError {
    /// The element holds no character string: a binary VR, a sequence, or encapsulated pixel
    /// data.
    #[error("VR {vr} holds no character string")]
    NotText {
        /// The element's VR.
        vr: Vr,
    },

    /// The accessor is for other VRs than the element's.
    #[error("expected VR {}, found {actual}", expected_vrs(expected))]
    VrMismatch {
        /// The VRs the accessor reads.
        expected: &'static [Vr],
        /// The element's VR.
        actual: Vr,
    },

    /// The value field of a binary VR is not a whole number of values: its length is not a
    /// multiple of the VR's fixed size (PS3.5 Table 6.2-1).
    #[error("value length {length} is not a multiple of the {vr} value size {size}")]
    LengthNotMultiple {
        /// The element's VR.
        vr: Vr,
        /// The value field's length.
        length: usize,
        /// The VR's fixed size in bytes.
        size: usize,
    },

    /// Value number `index` is not valid text in the character set it was decoded under: a byte
    /// the repertoire does not define, a non-ASCII byte under the default repertoire, or
    /// malformed UTF-8.
    #[error("value {index} is not valid text: byte {offset} is not in the character set")]
    InvalidEncoding {
        /// The zero-based value number.
        index: usize,
        /// The byte offset within that value.
        offset: usize,
    },

    /// The element is charset-sensitive and the data set's Specific Character Set is one this
    /// library cannot decode (see [`SpecificCharacterSet::Unsupported`]).
    #[error("the Specific Character Set is not supported")]
    UnsupportedCharacterSet,

    /// Value number `index` does not parse as a value of the element's VR.
    #[error("value {index} is not a valid {vr} value: {source}")]
    Parse {
        /// The zero-based value number.
        index: usize,
        /// The element's VR.
        vr: Vr,
        /// What is wrong with it.
        source: TextError,
    },

    /// The value was left unread ([`Value::Deferred`], [`Value::DeferredEncapsulated`]): load it
    /// with [`DataElement::load`] first. Every typed accessor reports this for such an element,
    /// whatever its VR.
    #[error("the value was left unread; load it first")]
    Deferred,
}

/// The value of a [`DataElement`]: raw bytes, the items of a sequence, encapsulated pixel data
/// (PS3.5 §7.1, §7.5, Annex A.4), or where in its source a value left unread is.
///
/// Bytes borrow from the buffer the data set was read from (`'a`) where the parser can arrange
/// it, and are owned where it cannot (byte-swapped binary values of a big-endian stream, or a
/// deflated data set); [`into_owned`](Self::into_owned) detaches a value from its buffer.
///
/// A reader may come to leave values in other forms than these, so a `match` needs a `_` arm. It
/// should report the element as one it cannot handle, not take it for an empty or absent one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Value<'a> {
    /// The value field as encoded, in little-endian byte order: the parser swaps the binary
    /// values of an Explicit VR Big Endian stream on the way in (PS3.5 §7.3). Typed
    /// interpretation is by VR, at a higher layer.
    Bytes(Cow<'a, [u8]>),
    /// The items of a sequence, in order; each is a nested data set (PS3.5 §7.5.1).
    Sequence(Vec<Dataset<'a>>),
    /// Encapsulated Pixel Data: the offset table and compressed fragments of an undefined-length
    /// (7FE0,0010) (PS3.5 Annex A.4).
    Encapsulated(EncapsulatedPixelData<'a>),
    /// A value left unread (`dcmkit::parser::ReadOptions::defer_values_above`): where it is in its
    /// source. [`DataElement::load`] reads it.
    Deferred(DeferredValue),
    /// Encapsulated Pixel Data left unread: where its offset table and fragments are in its
    /// source. [`DataElement::load`] reads them.
    DeferredEncapsulated(DeferredPixelData),
}

impl Value<'_> {
    /// Detaches the value from the buffer it borrows from, copying whatever was borrowed.
    #[must_use]
    pub fn into_owned(self) -> Value<'static> {
        match self {
            Value::Bytes(bytes) => Value::Bytes(Cow::Owned(bytes.into_owned())),
            Value::Sequence(items) => {
                Value::Sequence(items.into_iter().map(Dataset::into_owned).collect())
            }
            Value::Encapsulated(data) => Value::Encapsulated(data.into_owned()),
            Value::Deferred(deferred) => Value::Deferred(deferred),
            Value::DeferredEncapsulated(deferred) => Value::DeferredEncapsulated(deferred),
        }
    }
}

/// A data element of the object model: a tag, its VR, and a [`Value`] (PS3.5 §7.1).
///
/// A sequence's items are decoded into nested [`Dataset`]s, not kept as bytes, and encapsulated
/// pixel data into its offset table and fragments. A sequence element normally has VR `SQ`; an
/// element with VR `UN` and undefined length is also decoded as a sequence (PS3.5 §6.2.2) and
/// keeps its VR `UN`.
///
/// The lifetime `'a` is that of the buffer the value may borrow from; see [`Value`].
///
/// A sequence element read from a file also records the length form it was encoded with
/// ([`sequence_length`](Self::sequence_length)), so that a writer can reproduce it. That is a
/// fact about the encoding, not the data: equality compares tag, VR and value only.
#[derive(Debug, Clone, Eq)]
pub struct DataElement<'a> {
    /// The element tag.
    pub tag: Tag,
    /// The value representation.
    pub vr: Vr,
    /// The value.
    pub value: Value<'a>,
    /// For a sequence read from a stream: whether its length was defined or undefined.
    sequence_length: Option<SequenceLength>,
}

impl PartialEq for DataElement<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.tag == other.tag && self.vr == other.vr && self.value == other.value
    }
}

impl<'a> DataElement<'a> {
    /// Creates a data element from its tag, VR, and value.
    #[must_use]
    pub fn new(tag: Tag, vr: Vr, value: Value<'a>) -> Self {
        Self {
            tag,
            vr,
            value,
            sequence_length: None,
        }
    }

    /// The length form this sequence element was read with (PS3.5 §7.5.2), or `None` if it is
    /// not a sequence read from a stream.
    #[must_use]
    pub fn sequence_length(&self) -> Option<SequenceLength> {
        self.sequence_length
    }

    /// This element, recording the length form its sequence was read with; the parser calls
    /// this, and a writer that keeps read lengths reproduces it.
    #[must_use]
    pub fn with_sequence_length(mut self, form: Option<SequenceLength>) -> Self {
        self.sequence_length = form;
        self
    }

    /// Creates a data element with a raw byte value — borrowed (`&[u8]`) or owned (`Vec<u8>`).
    #[must_use]
    pub fn bytes(tag: Tag, vr: Vr, value: impl Into<Cow<'a, [u8]>>) -> Self {
        Self::new(tag, vr, Value::Bytes(value.into()))
    }

    /// Creates a sequence element with VR `SQ` and the given items.
    #[must_use]
    pub fn sequence(tag: Tag, items: Vec<Dataset<'a>>) -> Self {
        Self::new(tag, Vr::Sq, Value::Sequence(items))
    }

    /// Creates an encapsulated Pixel Data (7FE0,0010) element with VR `OB` (PS3.5 Annex A.4).
    #[must_use]
    pub fn encapsulated_pixel_data(data: EncapsulatedPixelData<'a>) -> Self {
        Self::new(tags::PIXEL_DATA, Vr::Ob, Value::Encapsulated(data))
    }

    /// Detaches the element from the buffer it borrows from, copying whatever was borrowed.
    #[must_use]
    pub fn into_owned(self) -> DataElement<'static> {
        DataElement::new(self.tag, self.vr, self.value.into_owned())
            .with_sequence_length(self.sequence_length)
    }

    /// Whether this element's own value was left unread ([`Value::Deferred`],
    /// [`Value::DeferredEncapsulated`]). A sequence never is, whatever its items hold.
    #[must_use]
    pub const fn is_deferred(&self) -> bool {
        matches!(
            self.value,
            Value::Deferred(_) | Value::DeferredEncapsulated(_)
        )
    }

    /// This element with any value left unread, at any depth inside it, read from `source`: the
    /// element an eager read gives. The source is the one the element was read from, and values
    /// already in memory are copied.
    ///
    /// A value encoded big endian is converted to little endian by its VR (PS3.5 §7.3,
    /// [`swap_value_bytes`]); an offset table and fragments are byte runs and stay as they are.
    /// Nothing is cached: each call reads the source again.
    ///
    /// # Errors
    /// Whatever `source` fails with, and [`io::ErrorKind::UnexpectedEof`] if it ends before a
    /// value does, as a file that changed since it was read may.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::encoding::ByteOrder;
    /// use dcmkit::object::{ByteRange, DataElement, DeferredValue, Value};
    /// use std::io::Cursor;
    ///
    /// let range = ByteRange { offset: 0, length: 4 };
    /// let deferred = Value::Deferred(DeferredValue::new(range, ByteOrder::BigEndian));
    /// let element = DataElement::new(tags::LUT_DATA, Vr::Ow, deferred);
    /// assert!(element.is_deferred());
    /// assert_eq!(element.value_len(), 4);
    /// assert_eq!(element.value_bytes(), None);
    ///
    /// let loaded = element.load(&mut Cursor::new([0x12, 0x34, 0x56, 0x78]))?;
    /// assert_eq!(loaded.as_u16s().unwrap().as_ref(), [0x1234, 0x5678]);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn load(&self, source: &mut (impl Read + Seek)) -> io::Result<DataElement<'static>> {
        let value = match &self.value {
            Value::Deferred(deferred) => {
                let mut bytes = deferred.range.read_from(source)?;
                if deferred.byte_order == ByteOrder::BigEndian {
                    swap_value_bytes(self.vr, &mut bytes);
                }
                Value::Bytes(Cow::Owned(bytes))
            }
            Value::DeferredEncapsulated(deferred) => Value::Encapsulated(deferred.load(source)?),
            Value::Sequence(items) => Value::Sequence(
                items
                    .iter()
                    .map(|item| item.load_deferred(source))
                    .collect::<io::Result<_>>()?,
            ),
            value => value.clone().into_owned(),
        };
        Ok(DataElement::new(self.tag, self.vr, value).with_sequence_length(self.sequence_length))
    }

    /// The number of bytes in the value: the value field's length for a byte value, the sum
    /// of the fragment lengths for encapsulated Pixel Data (the offset table and item headers
    /// not counted), and 0 for a sequence, whose items are data sets rather than bytes. A value
    /// left unread counts the same, from its ranges.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{DataElement, EncapsulatedPixelData};
    ///
    /// let rows = DataElement::bytes(tags::ROWS, Vr::Us, &[0x00, 0x02][..]);
    /// assert_eq!(rows.value_len(), 2);
    /// let pixels = EncapsulatedPixelData::new(vec![0], vec![vec![0; 6], vec![0; 4]]);
    /// assert_eq!(DataElement::encapsulated_pixel_data(pixels).value_len(), 10);
    /// assert_eq!(DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![]).value_len(), 0);
    /// ```
    #[must_use]
    pub fn value_len(&self) -> u64 {
        // `usize` is at most 64 bits on every target Rust supports.
        let len = |bytes: &[u8]| u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        match &self.value {
            Value::Bytes(bytes) => len(bytes),
            Value::Sequence(_) => 0,
            Value::Encapsulated(data) => data
                .fragments
                .iter()
                .map(|fragment| len(fragment))
                .fold(0, u64::saturating_add),
            Value::Deferred(deferred) => u64::from(deferred.range.length),
            Value::DeferredEncapsulated(deferred) => deferred
                .fragments
                .iter()
                .map(|fragment| u64::from(fragment.length))
                .fold(0, u64::saturating_add),
        }
    }

    /// Whether the element has no value: its value field is empty, or, of a character string, only
    /// padding, NULs included (PS3.5 §6.2). Some writers pad with NUL what PS3.5 §6.2 pads with a
    /// space, so NULs count as padding for every VR padded with a space, and spaces for a UI.
    ///
    /// The VR is not asked of a field that is empty: that holds whatever it is. An element whose
    /// value is not held as bytes (a sequence, or one left unread) has a value.
    pub(crate) fn has_no_value(&self) -> bool {
        self.value_bytes().is_some_and(|bytes| {
            trim_padding(self.vr, bytes).unwrap_or(bytes).is_empty()
                || (self.vr.padding() == Some(b' ') && bytes.iter().all(|b| matches!(b, b' ' | 0)))
        })
    }

    /// The raw value bytes, or `None` for a sequence, encapsulated pixel data, or a value left
    /// unread.
    #[must_use]
    pub fn value_bytes(&self) -> Option<&[u8]> {
        match &self.value {
            Value::Bytes(bytes) => Some(bytes),
            Value::Sequence(_)
            | Value::Encapsulated(_)
            | Value::Deferred(_)
            | Value::DeferredEncapsulated(_) => None,
        }
    }

    /// The whole value field of a character-string VR as text, with its trailing padding
    /// stripped but not split into values (PS3.5 §6.2): `ORIGINAL\PRIMARY` for a two-valued CS.
    ///
    /// Decoded under the default repertoire; use [`text_in`](Self::text_in) with the data set's
    /// [`character_set`](Dataset::character_set) for LO, LT, PN, SH, ST, UC and UT.
    ///
    /// Fails with [`ValueError::NotText`] for any other VR, [`ValueError::InvalidEncoding`] if
    /// the bytes are not valid text, and [`ValueError::Deferred`] for a value left unread.
    pub fn text(&self) -> Result<Cow<'_, str>, ValueError> {
        self.text_in(SpecificCharacterSet::Default)
    }

    /// [`text`](Self::text) decoded under `charset` — the data set's
    /// [`character_set`](Dataset::character_set) — when the VR is one Specific Character Set
    /// applies to (PS3.5 §6.1.2.3); for any other VR `charset` is ignored and the default
    /// repertoire applies. Borrows when the bytes already are the text. Under
    /// [`CodeExtensions`](crate::object::CodeExtensions) each value of a multi-valued VR starts in
    /// value 1's character set again, as PS3.5 §6.1.2.5.3 has it.
    pub fn text_in(&self, charset: SpecificCharacterSet) -> Result<Cow<'_, str>, ValueError> {
        self.check_loaded()?;
        let bytes = self
            .value_bytes()
            .ok_or(ValueError::NotText { vr: self.vr })?;
        let field = trim_padding(self.vr, bytes).ok_or(ValueError::NotText { vr: self.vr })?;
        self.charset_for(charset)
            .decode_field(self.vr, field)
            .map_err(|error| decode_error(error, 0))
    }

    /// The individual values of a character-string VR (PS3.5 §6.4): split on the backslash for
    /// [multi-valued VRs](Vr::is_backslash_delimited), trailing padding stripped; see
    /// [`split_values`](crate::object::split_values) for the rules. Empty for an empty value field.
    ///
    /// Decoded under the default repertoire; use [`strings_in`](Self::strings_in) with the data
    /// set's [`character_set`](Dataset::character_set) for LO, LT, PN, SH, ST, UC and UT.
    ///
    /// Fails with [`ValueError::NotText`] for any other VR, [`ValueError::InvalidEncoding`] if a
    /// value is not valid text, and [`ValueError::Deferred`] for a value left unread.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::DataElement;
    ///
    /// let element = DataElement::bytes(tags::IMAGE_TYPE, Vr::Cs, &b"ORIGINAL\\PRIMARY "[..]);
    /// assert_eq!(element.strings()?, ["ORIGINAL", "PRIMARY"]);
    /// assert_eq!(element.text()?, "ORIGINAL\\PRIMARY");
    /// # Ok::<(), dcmkit::object::ValueError>(())
    /// ```
    pub fn strings(&self) -> Result<Vec<Cow<'_, str>>, ValueError> {
        self.strings_in(SpecificCharacterSet::Default)
    }

    /// [`strings`](Self::strings) decoded under `charset` for the charset-sensitive VRs, as
    /// [`text_in`](Self::text_in) describes. Each value is decoded on its own, as the standard's
    /// code-extension rules require (PS3.5 §6.1.2.5.3); under
    /// [`CodeExtensions`](crate::object::CodeExtensions) the field is split only at a 05/12 of a
    /// single-byte set in G0, not at one inside a two-byte character (PS3.5 §6.1.2.3).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{DataElement, SpecificCharacterSet};
    ///
    /// let latin1 = SpecificCharacterSet::from_value(b"ISO_IR 100");
    /// let name = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"M\xFCller^Hans"[..]);
    /// assert_eq!(name.strings_in(latin1)?, ["Müller^Hans"]);
    /// assert!(name.strings().is_err(), "0xFC is not in the default repertoire");
    ///
    /// // A CS is never charset-decoded (PS3.5 §6.1.2.3), whatever the data set says.
    /// let kind = DataElement::bytes(tags::IMAGE_TYPE, Vr::Cs, &b"\xFC"[..]);
    /// assert!(kind.strings_in(latin1).is_err());
    /// # Ok::<(), dcmkit::object::ValueError>(())
    /// ```
    pub fn strings_in(
        &self,
        charset: SpecificCharacterSet,
    ) -> Result<Vec<Cow<'_, str>>, ValueError> {
        let charset = self.charset_for(charset);
        self.raw_values(charset)?
            .into_iter()
            .enumerate()
            .map(|(index, value)| decode_text(value, index, charset))
            .collect()
    }

    /// The values of a DS element as numbers ([`parse_decimal_string`]).
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Decimal String; the text of the values is always available through
    /// [`strings`](Self::strings).
    pub fn decimals(&self) -> Result<Vec<f64>, ValueError> {
        self.parsed(&[Vr::Ds], parse_decimal_string)
    }

    /// The values of an IS element as integers ([`parse_integer_string`]).
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not an Integer String.
    pub fn integers(&self) -> Result<Vec<i32>, ValueError> {
        self.parsed(&[Vr::Is], parse_integer_string)
    }

    /// The values of a DA element as [`Date`]s.
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Date.
    pub fn dates(&self) -> Result<Vec<Date>, ValueError> {
        self.parsed(&[Vr::Da], str::parse)
    }

    /// The values of a TM element as [`Time`]s.
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Time.
    pub fn times(&self) -> Result<Vec<Time>, ValueError> {
        self.parsed(&[Vr::Tm], str::parse)
    }

    /// The values of a DT element as [`DateTime`]s.
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Date Time.
    pub fn date_times(&self) -> Result<Vec<DateTime>, ValueError> {
        self.parsed(&[Vr::Dt], str::parse)
    }

    /// The values of a PN element as [`PersonName`]s, borrowing from the element, decoded under
    /// the default repertoire; use [`person_names_in`](Self::person_names_in) with the data
    /// set's [`character_set`](Dataset::character_set).
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Person Name.
    pub fn person_names(&self) -> Result<Vec<PersonName<'_>>, ValueError> {
        self.person_names_in(SpecificCharacterSet::Default)
    }

    /// [`person_names`](Self::person_names) decoded under `charset`, as
    /// [`text_in`](Self::text_in) describes.
    pub fn person_names_in(
        &self,
        charset: SpecificCharacterSet,
    ) -> Result<Vec<PersonName<'_>>, ValueError> {
        self.parsed_in(&[Vr::Pn], charset, PersonName::parse)
    }

    /// The values of a character-string VR as bytes, split and stripped of padding; `charset`
    /// is the one they are decoded under, whose code extensions may have a 05/12 inside a
    /// character.
    fn raw_values(&self, charset: SpecificCharacterSet) -> Result<Vec<&[u8]>, ValueError> {
        self.check_loaded()?;
        let bytes = self
            .value_bytes()
            .ok_or(ValueError::NotText { vr: self.vr })?;
        charset
            .split_values(self.vr, bytes)
            .ok_or(ValueError::NotText { vr: self.vr })
    }

    /// The values of an element of the charset-insensitive VR `expected`, each run through
    /// `parse`.
    fn parsed<'s, T>(
        &'s self,
        expected: &'static [Vr],
        parse: impl Fn(&'s str) -> Result<T, TextError>,
    ) -> Result<Vec<T>, ValueError> {
        self.parsed_in(expected, SpecificCharacterSet::Default, |text| match text {
            Cow::Borrowed(text) => parse(text),
            // Never reached: a charset-insensitive VR is decoded as ASCII, which borrows.
            Cow::Owned(_) => Err(TextError::InvalidFormat),
        })
    }

    /// The values of an element whose VR is `expected`, decoded under `charset` if the VR is
    /// charset-sensitive, each run through `parse`.
    fn parsed_in<'s, T>(
        &'s self,
        expected: &'static [Vr],
        charset: SpecificCharacterSet,
        parse: impl Fn(Cow<'s, str>) -> Result<T, TextError>,
    ) -> Result<Vec<T>, ValueError> {
        self.check_loaded()?;
        let vr = self.vr;
        if !expected.contains(&vr) {
            return Err(ValueError::VrMismatch {
                expected,
                actual: vr,
            });
        }
        let charset = self.charset_for(charset);
        self.raw_values(charset)?
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                parse(decode_text(value, index, charset)?).map_err(|source| ValueError::Parse {
                    index,
                    vr,
                    source,
                })
            })
            .collect()
    }

    /// Fails with [`ValueError::Deferred`] for a value left unread.
    const fn check_loaded(&self) -> Result<(), ValueError> {
        if self.is_deferred() {
            Err(ValueError::Deferred)
        } else {
            Ok(())
        }
    }

    /// `charset` if this element's VR is one Specific Character Set applies to, otherwise the
    /// default repertoire (PS3.5 §6.1.2.3).
    fn charset_for(&self, charset: SpecificCharacterSet) -> SpecificCharacterSet {
        if self.vr.uses_specific_character_set() {
            charset
        } else {
            SpecificCharacterSet::Default
        }
    }

    /// The sequence items, or `None` for a non-sequence value.
    #[must_use]
    pub fn items(&self) -> Option<&[Dataset<'a>]> {
        match &self.value {
            Value::Sequence(items) => Some(items),
            _ => None,
        }
    }

    /// The encapsulated pixel data, or `None` for any other value.
    #[must_use]
    pub fn encapsulated(&self) -> Option<&EncapsulatedPixelData<'a>> {
        match &self.value {
            Value::Encapsulated(data) => Some(data),
            _ => None,
        }
    }

    /// The values of a US or OW element as `u16`s.
    ///
    /// The value field is the values in little-endian order whatever transfer syntax the data
    /// set came from (PS3.5 §7.3; the parser normalizes big-endian streams), so this borrows
    /// the field as a `[u16]` when it is 2-byte aligned on a little-endian host and copies the
    /// values out otherwise — an even-length OW Pixel Data is normally borrowed.
    ///
    /// An element the dictionary gives as `US or SS`, such as Smallest Image Pixel Value
    /// (0028,0106), is SS where its values are signed, also when it was read from Implicit VR,
    /// which holds no VR (REQ-PARSE-0019): look at its VR, and read it with
    /// [`as_i16s`](Self::as_i16s) then.
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR,
    /// [`ValueError::LengthNotMultiple`] for an odd-length field, and [`ValueError::Deferred`] for
    /// a value left unread.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::DataElement;
    ///
    /// let rows = DataElement::bytes(tags::ROWS, Vr::Us, &[0x00, 0x02][..]);
    /// assert_eq!(rows.as_u16s()?.first(), Some(&512));
    /// assert!(rows.as_f64s().is_err(), "US, not FD");
    /// # Ok::<(), dcmkit::object::ValueError>(())
    /// ```
    pub fn as_u16s(&self) -> Result<Cow<'_, [u16]>, ValueError> {
        self.numeric(u16::VRS)
    }

    /// The values of an SS element as `i16`s; see [`as_u16s`](Self::as_u16s) for the rules.
    ///
    /// Of the three values of a LUT Descriptor (0028,3002), or of a Palette Color Lookup Table
    /// Descriptor such as (0028,1101), the first and the third are unsigned whatever the VR (PS3.5
    /// Annex A.1): cast those `as u16`. A table of 40000 entries has -25536 there.
    pub fn as_i16s(&self) -> Result<Cow<'_, [i16]>, ValueError> {
        self.numeric(i16::VRS)
    }

    /// The values of a UL or OL element as `u32`s; see [`as_u16s`](Self::as_u16s) for the rules.
    pub fn as_u32s(&self) -> Result<Cow<'_, [u32]>, ValueError> {
        self.numeric(u32::VRS)
    }

    /// The values of an SL element as `i32`s; see [`as_u16s`](Self::as_u16s) for the rules.
    pub fn as_i32s(&self) -> Result<Cow<'_, [i32]>, ValueError> {
        self.numeric(i32::VRS)
    }

    /// The values of a UV or OV element as `u64`s; see [`as_u16s`](Self::as_u16s) for the rules.
    pub fn as_u64s(&self) -> Result<Cow<'_, [u64]>, ValueError> {
        self.numeric(u64::VRS)
    }

    /// The values of an SV element as `i64`s; see [`as_u16s`](Self::as_u16s) for the rules.
    pub fn as_i64s(&self) -> Result<Cow<'_, [i64]>, ValueError> {
        self.numeric(i64::VRS)
    }

    /// The values of an FL or OF element as `f32`s; see [`as_u16s`](Self::as_u16s) for the
    /// rules. Every bit pattern is permitted, including NaN and infinities (PS3.5 Table 6.2-1).
    pub fn as_f32s(&self) -> Result<Cow<'_, [f32]>, ValueError> {
        self.numeric(f32::VRS)
    }

    /// The values of an FD or OD element as `f64`s; see [`as_u16s`](Self::as_u16s) for the
    /// rules. Every bit pattern is permitted, including NaN and infinities (PS3.5 Table 6.2-1).
    pub fn as_f64s(&self) -> Result<Cow<'_, [f64]>, ValueError> {
        self.numeric(f64::VRS)
    }

    /// The values of an AT element as [`Tag`]s: each is a `(group, element)` pair of `u16`s
    /// (PS3.5 Table 6.2-1).
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and
    /// [`ValueError::LengthNotMultiple`] for a field that is not a multiple of 4 bytes.
    pub fn as_tags(&self) -> Result<Vec<Tag>, ValueError> {
        let halves = self.numeric::<u16>(&[Vr::At])?;
        if !halves.len().is_multiple_of(2) {
            return Err(ValueError::LengthNotMultiple {
                vr: self.vr,
                length: halves.len() * 2,
                size: 4,
            });
        }
        Ok(halves
            .chunks_exact(2)
            .map(|pair| Tag::new(pair[0], pair[1]))
            .collect())
    }

    /// The value field of an element whose VR is one of `vrs` as little-endian `T`s.
    fn numeric<T: LeValue>(&self, vrs: &'static [Vr]) -> Result<Cow<'_, [T]>, ValueError> {
        self.check_loaded()?;
        let bytes = match &self.value {
            Value::Bytes(bytes) if vrs.contains(&self.vr) => bytes,
            _ => {
                return Err(ValueError::VrMismatch {
                    expected: vrs,
                    actual: self.vr,
                });
            }
        };
        numeric::values(bytes).ok_or(ValueError::LengthNotMultiple {
            vr: self.vr,
            length: bytes.len(),
            size: size_of::<T>(),
        })
    }
}

/// `US`, `US or OW`, … for error messages.
pub(in crate::object) fn expected_vrs(vrs: &[Vr]) -> String {
    vrs.iter()
        .map(|vr| vr.code())
        .collect::<Vec<_>>()
        .join(" or ")
}

/// The text of value number `index` under `charset`.
fn decode_text(
    bytes: &[u8],
    index: usize,
    charset: SpecificCharacterSet,
) -> Result<Cow<'_, str>, ValueError> {
    charset
        .decode(bytes)
        .map_err(|error| decode_error(error, index))
}

/// The error of value number `index` that decoding failed on with `error`.
const fn decode_error(error: CharsetError, index: usize) -> ValueError {
    match error {
        CharsetError::Unsupported => ValueError::UnsupportedCharacterSet,
        // Decoding reports no `Unencodable`; an offset is all either has to tell.
        CharsetError::InvalidByte { offset } | CharsetError::Unencodable { offset } => {
            ValueError::InvalidEncoding { index, offset }
        }
    }
}

impl<'a> From<RawElement<'a>> for DataElement<'a> {
    fn from(raw: RawElement<'a>) -> Self {
        Self::bytes(raw.tag, raw.vr, raw.value)
    }
}

#[cfg(test)]
mod tests {
    use super::{DataElement, Value, ValueError};
    use crate::core::Vr;
    use crate::dictionary::tags;
    use crate::encoding::{ByteOrder, RawElement, SequenceLength};
    use crate::object::charset::SpecificCharacterSet;
    use crate::object::dataset::Dataset;
    use crate::object::date_time::{Date, Time};
    use crate::object::deferred::{ByteRange, DeferredPixelData, DeferredValue};
    use crate::object::encapsulated::EncapsulatedPixelData;
    use crate::object::text::TextError;
    use std::borrow::Cow;
    use std::io::{Cursor, ErrorKind};

    #[test]
    fn encapsulated_pixel_data_exposes_its_fragments() {
        // Covers: REQ-OBJ-0010
        let data = EncapsulatedPixelData::new(vec![], vec![vec![1, 2], vec![3, 4]]);
        let element = DataElement::encapsulated_pixel_data(data.clone());
        assert_eq!((element.tag, element.vr), (tags::PIXEL_DATA, Vr::Ob));
        assert_eq!(element.encapsulated(), Some(&data));
        assert_eq!(element.value_bytes(), None);
        assert_eq!(element.items(), None);
    }

    #[test]
    fn value_len_counts_the_bytes_of_the_value() {
        // Covers: REQ-OBJ-0013
        assert_eq!(
            DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"DOE^JOHN"[..]).value_len(),
            8
        );
        assert_eq!(
            DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b""[..]).value_len(),
            0
        );
        let data = EncapsulatedPixelData::new(vec![0, 12], vec![vec![1; 3], vec![2; 5]]);
        assert_eq!(DataElement::encapsulated_pixel_data(data).value_len(), 8);
        assert_eq!(
            DataElement::encapsulated_pixel_data(EncapsulatedPixelData::default()).value_len(),
            0
        );
        let item = Dataset::new();
        assert_eq!(
            DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]).value_len(),
            0
        );
    }

    #[test]
    fn raw_element_converts_to_a_bytes_value() {
        // Covers: REQ-OBJ-0001
        let raw = RawElement::new(tags::PATIENT_NAME, Vr::Pn, &b"DOE^JOHN"[..]);
        let element = DataElement::from(raw);
        assert_eq!(element.tag, tags::PATIENT_NAME);
        assert_eq!(element.vr, Vr::Pn);
        assert_eq!(element.value_bytes(), Some(&b"DOE^JOHN"[..]));
        assert_eq!(element.items(), None);
    }

    #[test]
    fn strings_split_and_strip_while_text_keeps_the_field() {
        // Covers: REQ-OBJ-0003
        let element = DataElement::bytes(tags::IMAGE_TYPE, Vr::Cs, &b"ORIGINAL\\PRIMARY "[..]);
        assert_eq!(element.strings().unwrap(), ["ORIGINAL", "PRIMARY"]);
        assert_eq!(element.text().unwrap(), "ORIGINAL\\PRIMARY");

        let uid = DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, &b"1.2.3\0"[..]);
        assert_eq!(uid.strings().unwrap(), ["1.2.3"]);
        assert_eq!(uid.text().unwrap(), "1.2.3");

        let empty = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b""[..]);
        assert!(empty.strings().unwrap().is_empty());
        assert_eq!(empty.text().unwrap(), "");

        let text = DataElement::bytes(tags::IMAGE_COMMENTS, Vr::Lt, &b"a\\b "[..]);
        assert_eq!(text.strings().unwrap(), ["a\\b"], "LT is single-valued");
    }

    #[test]
    fn typed_accessors_parse_each_value() {
        // Covers: REQ-OBJ-0004, REQ-OBJ-0005, REQ-OBJ-0006
        let spacing = DataElement::bytes(tags::PIXEL_SPACING, Vr::Ds, &b"0.5\\0.25 "[..]);
        assert_eq!(spacing.decimals(), Ok(vec![0.5, 0.25]));
        assert_eq!(spacing.strings().unwrap(), ["0.5", "0.25"], "original text");

        let number = DataElement::bytes(tags::INSTANCE_NUMBER, Vr::Is, &b"-7 "[..]);
        assert_eq!(number.integers(), Ok(vec![-7]));

        let date = DataElement::bytes(tags::STUDY_DATE, Vr::Da, &b"19930822"[..]);
        assert_eq!(date.dates(), Ok(vec![Date::new(1993, 8, 22).unwrap()]));

        let time = DataElement::bytes(tags::STUDY_TIME, Vr::Tm, &b"1010 "[..]);
        assert_eq!(
            time.times(),
            Ok(vec![Time::new(10, Some(10), None, None).unwrap()])
        );

        let stamp = DataElement::bytes(tags::ACQUISITION_DATE_TIME, Vr::Dt, &b"2007-0500 "[..]);
        assert_eq!(
            stamp.date_times().map(|v| v[0].to_string()),
            Ok("2007-0500".to_owned())
        );

        let name = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"Doe^John\\Roe^Jane "[..]);
        let names = name.person_names().unwrap();
        assert_eq!(names.len(), 2);
        assert_eq!(names[1].alphabetic().given(), "Jane");
    }

    #[test]
    fn typed_accessors_report_what_went_wrong() {
        // Covers: REQ-OBJ-0003, REQ-OBJ-0004
        let rows = DataElement::bytes(tags::ROWS, Vr::Us, &b"\x00\x02"[..]);
        assert_eq!(rows.strings(), Err(ValueError::NotText { vr: Vr::Us }));
        assert_eq!(rows.text(), Err(ValueError::NotText { vr: Vr::Us }));
        assert_eq!(
            rows.integers(),
            Err(ValueError::VrMismatch {
                expected: &[Vr::Is],
                actual: Vr::Us
            })
        );

        let sequence = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![]);
        assert_eq!(sequence.strings(), Err(ValueError::NotText { vr: Vr::Sq }));

        let name = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"Doe^John"[..]);
        assert_eq!(
            name.decimals(),
            Err(ValueError::VrMismatch {
                expected: &[Vr::Ds],
                actual: Vr::Pn
            })
        );

        let spacing = DataElement::bytes(tags::PIXEL_SPACING, Vr::Ds, &b"0.5\\abc"[..]);
        assert_eq!(
            spacing.decimals(),
            Err(ValueError::Parse {
                index: 1,
                vr: Vr::Ds,
                source: TextError::InvalidCharacter { offset: 0 }
            })
        );

        // Latin-1 "Müller" is not in the default repertoire.
        let latin1 = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"M\xFCller"[..]);
        assert_eq!(
            latin1.strings(),
            Err(ValueError::InvalidEncoding {
                index: 0,
                offset: 1
            })
        );
        assert_eq!(
            latin1.person_names().unwrap_err(),
            ValueError::InvalidEncoding {
                index: 0,
                offset: 1
            }
        );
        assert_eq!(
            latin1.decimals().unwrap_err().to_string(),
            "expected VR DS, found PN"
        );
        assert_eq!(
            latin1.strings_in(SpecificCharacterSet::Unsupported),
            Err(ValueError::UnsupportedCharacterSet)
        );
    }

    #[test]
    fn numeric_accessors_read_each_binary_vr() {
        // Covers: REQ-OBJ-0002
        let rows = DataElement::bytes(tags::ROWS, Vr::Us, &[0x00, 0x02, 0x01, 0x00][..]);
        assert_eq!(rows.as_u16s().unwrap().as_ref(), [512, 1]);
        let pixels = DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, &[0xFF, 0x0F, 0x00, 0x80][..]);
        assert_eq!(
            pixels.as_u16s().unwrap().as_ref(),
            [0x0FFF, 0x8000],
            "OW reads as u16 too"
        );
        let signed =
            DataElement::bytes(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Ss, &[0xFE, 0xFF][..]);
        assert_eq!(signed.as_i16s().unwrap().as_ref(), [-2]);
        let length = DataElement::bytes(
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            Vr::Ul,
            &[0xC8, 0, 0, 0][..],
        );
        assert_eq!(length.as_u32s().unwrap().as_ref(), [200]);
        let other_long = DataElement::bytes(
            tags::LONG_PRIMITIVE_POINT_INDEX_LIST,
            Vr::Ol,
            &[1, 0, 0, 0, 2, 0, 0, 0][..],
        );
        assert_eq!(other_long.as_u32s().unwrap().as_ref(), [1, 2]);
        let sl = DataElement::bytes(
            tags::REFERENCE_PIXEL_X0,
            Vr::Sl,
            (-7_i32).to_le_bytes().to_vec(),
        );
        assert_eq!(sl.as_i32s().unwrap().as_ref(), [-7]);
        let uv = DataElement::bytes(
            tags::EXTENDED_OFFSET_TABLE,
            Vr::Ov,
            u64::MAX.to_le_bytes().to_vec(),
        );
        assert_eq!(uv.as_u64s().unwrap().as_ref(), [u64::MAX]);
        let sv = DataElement::bytes(
            tags::SELECTOR_SV_VALUE,
            Vr::Sv,
            i64::MIN.to_le_bytes().to_vec(),
        );
        assert_eq!(sv.as_i64s().unwrap().as_ref(), [i64::MIN]);
        let fl = DataElement::bytes(
            tags::SELECTOR_FL_VALUE,
            Vr::Fl,
            f32::INFINITY.to_le_bytes().to_vec(),
        );
        assert_eq!(fl.as_f32s().unwrap().as_ref(), [f32::INFINITY]);
        let fd = DataElement::bytes(
            tags::REAL_WORLD_VALUE_SLOPE,
            Vr::Fd,
            1.5_f64.to_le_bytes().to_vec(),
        );
        assert_eq!(fd.as_f64s().unwrap().as_ref(), [1.5]);
        let od = DataElement::bytes(tags::VOLUMETRIC_CURVE_UP_DIRECTIONS, Vr::Od, &[0; 16][..]);
        assert_eq!(od.as_f64s().unwrap().as_ref(), [0.0, 0.0]);
        let nan = DataElement::bytes(
            tags::SELECTOR_FD_VALUE,
            Vr::Fd,
            f64::NAN.to_le_bytes().to_vec(),
        );
        assert!(
            nan.as_f64s().unwrap()[0].is_nan(),
            "NaN is a permitted value"
        );

        // AT: (0018,1063) then (0028,0010), each as two little-endian u16s.
        let at = DataElement::bytes(
            tags::FRAME_INCREMENT_POINTER,
            Vr::At,
            &[0x18, 0x00, 0x63, 0x10, 0x28, 0x00, 0x10, 0x00][..],
        );
        assert_eq!(at.as_tags().unwrap(), [tags::FRAME_TIME, tags::ROWS]);
        let empty = DataElement::bytes(tags::ROWS, Vr::Us, &[][..]);
        assert!(empty.as_u16s().unwrap().is_empty());
    }

    #[test]
    fn numeric_accessors_reject_other_vrs_and_ragged_lengths() {
        // Covers: REQ-OBJ-0002
        let rows = DataElement::bytes(tags::ROWS, Vr::Us, &[0x00, 0x02][..]);
        assert_eq!(
            rows.as_i16s(),
            Err(ValueError::VrMismatch {
                expected: &[Vr::Ss],
                actual: Vr::Us
            })
        );
        assert_eq!(
            rows.as_f64s().unwrap_err().to_string(),
            "expected VR FD or OD, found US"
        );
        let name = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"Doe"[..]);
        assert!(matches!(name.as_u16s(), Err(ValueError::VrMismatch { .. })));
        let sequence = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![]);
        assert!(matches!(
            sequence.as_u32s(),
            Err(ValueError::VrMismatch { .. })
        ));
        let encapsulated = DataElement::encapsulated_pixel_data(EncapsulatedPixelData::new(
            vec![],
            vec![vec![1, 2]],
        ));
        assert!(matches!(
            encapsulated.as_u16s(),
            Err(ValueError::VrMismatch { .. })
        ));

        let ragged = DataElement::bytes(tags::ROWS, Vr::Us, &[0x00, 0x02, 0x01][..]);
        assert_eq!(
            ragged.as_u16s(),
            Err(ValueError::LengthNotMultiple {
                vr: Vr::Us,
                length: 3,
                size: 2
            })
        );
        let ragged_fd = DataElement::bytes(tags::REAL_WORLD_VALUE_SLOPE, Vr::Fd, &[0; 12][..]);
        assert!(matches!(
            ragged_fd.as_f64s(),
            Err(ValueError::LengthNotMultiple {
                size: 8,
                length: 12,
                ..
            })
        ));
        let half_tag = DataElement::bytes(tags::FRAME_INCREMENT_POINTER, Vr::At, &[0x18, 0x00][..]);
        assert_eq!(
            half_tag.as_tags(),
            Err(ValueError::LengthNotMultiple {
                vr: Vr::At,
                length: 2,
                size: 4
            })
        );
    }

    #[test]
    fn charset_applies_to_the_sensitive_vrs_only() {
        // Covers: REQ-OBJ-0007
        let latin1 = SpecificCharacterSet::IsoIr100;
        let name = DataElement::bytes(
            tags::PATIENT_NAME,
            Vr::Pn,
            &b"M\xFCller^Hans\\Andr\xE9 "[..],
        );
        assert_eq!(name.strings_in(latin1).unwrap(), ["Müller^Hans", "André"]);
        assert_eq!(name.text_in(latin1).unwrap(), "Müller^Hans\\André");
        let names = name.person_names_in(latin1).unwrap();
        assert_eq!(names[0].alphabetic().family(), "Müller");
        assert_eq!(names[1].alphabetic().family(), "André");
        assert!(name.strings().is_err(), "default repertoire is ASCII");

        // A CS with the same byte is never charset-decoded, whatever the data set says.
        let code = DataElement::bytes(tags::IMAGE_TYPE, Vr::Cs, &b"\xFC"[..]);
        assert_eq!(
            code.strings_in(latin1),
            Err(ValueError::InvalidEncoding {
                index: 0,
                offset: 0
            })
        );
        // Nor an AE, DS, UI, …
        for (vr, tag) in [
            (Vr::Ae, tags::STATION_AE_TITLE),
            (Vr::Ds, tags::PIXEL_SPACING),
            (Vr::Ui, tags::SOP_CLASS_UID),
            (Vr::Ur, tags::RETRIEVE_URL),
        ] {
            let element = DataElement::bytes(tag, vr, &b"\xFC"[..]);
            assert!(element.strings_in(latin1).is_err(), "{vr}");
        }
        // But LO, SH, ST, LT, UT, UC are.
        for (vr, tag) in [
            (Vr::Lo, tags::MANUFACTURER),
            (Vr::Sh, tags::ACCESSION_NUMBER),
            (Vr::St, tags::INSTITUTION_ADDRESS),
            (Vr::Lt, tags::IMAGE_COMMENTS),
            (Vr::Ut, tags::TEXT_VALUE),
            (Vr::Uc, tags::LONG_CODE_VALUE),
        ] {
            let element = DataElement::bytes(tag, vr, &b"\xFC"[..]);
            assert_eq!(element.strings_in(latin1).unwrap(), ["ü"], "{vr}");
        }

        // UTF-8 values borrow.
        let utf8 = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, "山田^太郎".as_bytes());
        let values = utf8.strings_in(SpecificCharacterSet::IsoIr192).unwrap();
        assert!(matches!(values[0], Cow::Borrowed("山田^太郎")));
    }

    #[test]
    fn into_owned_detaches_every_kind_of_value_from_its_buffer() {
        let buffer = b"DOE^JOHN\x01\x02\x03\x04".to_vec();
        let owned = {
            let mut item = Dataset::new();
            item.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &buffer[..8]));
            let sequence = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]);
            let fragments = EncapsulatedPixelData::new(vec![], vec![&buffer[8..10], &buffer[10..]]);
            let pixel_data = DataElement::encapsulated_pixel_data(fragments);
            let name = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &buffer[..8]);
            assert!(matches!(name.value, Value::Bytes(Cow::Borrowed(_))));
            (
                name.into_owned(),
                sequence.into_owned(),
                pixel_data.into_owned(),
            )
        };
        drop(buffer);

        let (name, sequence, pixel_data): (
            DataElement<'static>,
            DataElement<'static>,
            DataElement<'static>,
        ) = owned;
        assert!(matches!(name.value, Value::Bytes(Cow::Owned(_))));
        assert_eq!(name.value_bytes(), Some(&b"DOE^JOHN"[..]));
        let nested = sequence.items().unwrap()[0]
            .get(tags::PATIENT_NAME)
            .unwrap();
        assert_eq!(nested.value_bytes(), Some(&b"DOE^JOHN"[..]));
        assert!(matches!(nested.value, Value::Bytes(Cow::Owned(_))));
        let fragments = &pixel_data.encapsulated().unwrap().fragments;
        assert_eq!(fragments, &[vec![1, 2], vec![3, 4]]);
        assert!(fragments.iter().all(|f| matches!(f, Cow::Owned(_))));
    }

    /// A little-endian deferred value at `offset`, `length` bytes.
    fn deferred(tag: crate::core::Tag, vr: Vr, offset: u64, length: u32) -> DataElement<'static> {
        let range = ByteRange { offset, length };
        let byte_order = ByteOrder::LittleEndian;
        DataElement::new(
            tag,
            vr,
            Value::Deferred(DeferredValue { range, byte_order }),
        )
    }

    #[test]
    fn a_deferred_value_has_a_length_and_no_bytes_and_every_typed_accessor_says_so() {
        // Covers: REQ-PARSE-0013
        let element = deferred(tags::PATIENT_NAME, Vr::Pn, 8, 6);
        assert!(element.is_deferred());
        assert_eq!(element.value_len(), 6);
        assert_eq!(element.value_bytes(), None);
        assert_eq!(element.items(), None);
        assert_eq!(element.encapsulated(), None);
        assert_eq!(element.clone().into_owned(), element);

        let error = Err::<(), _>(ValueError::Deferred);
        assert_eq!(element.text().map(drop), error);
        assert_eq!(element.strings().map(drop), error);
        assert_eq!(element.person_names().map(drop), error);
        assert_eq!(element.decimals().map(drop), error, "whatever the VR");
        assert_eq!(element.dates().map(drop), error);
        let binary = deferred(tags::ROWS, Vr::Us, 8, 2);
        assert_eq!(binary.as_u16s().map(drop), error);
        assert_eq!(binary.as_f64s().map(drop), error, "whatever the VR");
        assert_eq!(binary.as_tags().map(drop), error);
        assert_eq!(binary.text().map(drop), error);

        let pixels = DataElement::new(
            tags::PIXEL_DATA,
            Vr::Ob,
            Value::DeferredEncapsulated(DeferredPixelData {
                offset_table: ByteRange::default(),
                fragments: vec![
                    ByteRange {
                        offset: 0,
                        length: 6,
                    },
                    ByteRange {
                        offset: 14,
                        length: 4,
                    },
                ],
            }),
        );
        assert!(pixels.is_deferred());
        assert_eq!(pixels.value_len(), 10, "the fragments, as for Encapsulated");
        assert_eq!(pixels.encapsulated(), None);
        assert_eq!(pixels.as_u16s().map(drop), error);
        assert_eq!(pixels.clone().into_owned(), pixels);

        assert_eq!(
            ValueError::Deferred.to_string(),
            "the value was left unread; load it first"
        );
        let sequence = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![]);
        assert!(!sequence.is_deferred(), "only for its own value");
    }

    #[test]
    fn loading_preserves_what_an_eager_read_records_and_swaps_only_big_endian_values() {
        // Covers: REQ-PARSE-0013
        let mut source = Cursor::new(vec![0x12, 0x34, 0x56, 0x78, b'I', b'D']);
        let name = deferred(tags::PATIENT_ID, Vr::Lo, 4, 2);
        let mut swapped = deferred(tags::LUT_DATA, Vr::Ow, 0, 4);
        if let Value::Deferred(value) = &mut swapped.value {
            value.byte_order = ByteOrder::BigEndian;
        }
        let mut item = Dataset::inheriting(SpecificCharacterSet::IsoIr100);
        item.insert(name);
        item.insert(swapped);
        item.set_item_length(Some(SequenceLength::Undefined));
        item.set_item_offset(Some(1234));
        let sequence = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item])
            .with_sequence_length(Some(SequenceLength::Defined));
        let mut set = Dataset::new();
        set.insert(sequence);
        set.insert(DataElement::bytes(tags::ROWS, Vr::Us, &[1_u8, 0][..]));
        // An item inherits the set of the data set that holds it.
        set.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            &b"ISO_IR 100"[..],
        ));

        let loaded = set.load_deferred(&mut source).expect("loads");
        assert!(matches!(
            loaded.get(tags::ROWS).expect("copied").value,
            Value::Bytes(Cow::Owned(_))
        ));
        let sequence = loaded.get(tags::REFERENCED_IMAGE_SEQUENCE).expect("kept");
        assert_eq!(sequence.sequence_length(), Some(SequenceLength::Defined));
        let item = &sequence.items().expect("items")[0];
        assert_eq!(item.item_length(), Some(SequenceLength::Undefined));
        assert_eq!(item.item_offset(), Some(1234));
        assert_eq!(item.character_set(), SpecificCharacterSet::IsoIr100);
        assert_eq!(
            item.get(tags::PATIENT_ID).and_then(|e| e.value_bytes()),
            Some(&b"ID"[..])
        );
        assert_eq!(
            item.get(tags::LUT_DATA).and_then(|e| e.value_bytes()),
            Some(&[0x34, 0x12, 0x78, 0x56][..]),
            "swapped by its VR"
        );

        let gone = deferred(tags::LUT_DATA, Vr::Ow, 4, 4);
        assert_eq!(
            gone.load(&mut source).unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn sequence_exposes_its_items() {
        // Covers: REQ-OBJ-0009
        let mut item = Dataset::new();
        item.insert(DataElement::bytes(
            tags::REFERENCED_SOP_CLASS_UID,
            Vr::Ui,
            b"1.2\0".to_vec(),
        ));
        let element = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item.clone()]);
        assert_eq!(element.vr, Vr::Sq);
        assert_eq!(element.items(), Some(&[item][..]));
        assert_eq!(element.value_bytes(), None);
        assert!(matches!(element.value, Value::Sequence(ref items) if items.len() == 1));
    }
}
