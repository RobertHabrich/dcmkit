use std::borrow::Cow;

use dicom_core::{Tag, Vr};
use dicom_dictionary::tags;
use dicom_encoding::RawElement;

use crate::dataset::Dataset;
use crate::date_time::{Date, DateTime, Time};
use crate::encapsulated::EncapsulatedPixelData;
use crate::number::{parse_decimal_string, parse_integer_string};
use crate::person_name::PersonName;
use crate::text::{TextError, split_values, trim_padding};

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

    /// The accessor is for another VR than the element's.
    #[error("expected VR {expected}, found {actual}")]
    VrMismatch {
        /// The VR the accessor reads.
        expected: Vr,
        /// The element's VR.
        actual: Vr,
    },

    /// Value number `index` is not valid text in the element's character set.
    #[error("value {index} is not valid text")]
    InvalidEncoding {
        /// The zero-based value number.
        index: usize,
    },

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
}

/// The value of a [`DataElement`]: raw bytes, the items of a sequence, or encapsulated pixel
/// data (PS3.5 §7.1, §7.5, Annex A.4).
///
/// Bytes borrow from the buffer the data set was read from (`'a`) where the parser can arrange
/// it, and are owned where it cannot (byte-swapped binary values of a big-endian stream, or a
/// deflated data set); [`into_owned`](Self::into_owned) detaches a value from its buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        }
    }
}

/// A data element of the object model: a tag, its VR, and a [`Value`] (PS3.5 §7.1).
///
/// Unlike [`RawElement`], a sequence's items are decoded into nested [`Dataset`]s rather than
/// kept as bytes, and encapsulated pixel data into its offset table and fragments. A sequence
/// element normally has VR `SQ`; an element with VR `UN` and undefined length is also decoded as
/// a sequence (PS3.5 §6.2.2) and keeps its VR `UN`.
///
/// The lifetime `'a` is that of the buffer the value may borrow from; see [`Value`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataElement<'a> {
    /// The element tag.
    pub tag: Tag,
    /// The value representation.
    pub vr: Vr,
    /// The value.
    pub value: Value<'a>,
}

impl<'a> DataElement<'a> {
    /// Creates a data element from its tag, VR, and value.
    #[must_use]
    pub fn new(tag: Tag, vr: Vr, value: Value<'a>) -> Self {
        Self { tag, vr, value }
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
    }

    /// The raw value bytes, or `None` for a sequence or encapsulated pixel data.
    #[must_use]
    pub fn value_bytes(&self) -> Option<&[u8]> {
        match &self.value {
            Value::Bytes(bytes) => Some(bytes),
            Value::Sequence(_) | Value::Encapsulated(_) => None,
        }
    }

    /// The whole value field of a character-string VR as text, with its trailing padding
    /// stripped but not split into values (PS3.5 §6.2): `ORIGINAL\PRIMARY` for a two-valued CS.
    ///
    /// Fails with [`ValueError::NotText`] for any other VR and [`ValueError::InvalidEncoding`]
    /// if the bytes are not valid text.
    pub fn text(&self) -> Result<&str, ValueError> {
        let bytes = self
            .value_bytes()
            .ok_or(ValueError::NotText { vr: self.vr })?;
        let field = trim_padding(self.vr, bytes).ok_or(ValueError::NotText { vr: self.vr })?;
        decode_text(field, 0)
    }

    /// The individual values of a character-string VR (PS3.5 §6.4): split on the backslash for
    /// [multi-valued VRs](Vr::is_backslash_delimited), trailing padding stripped; see
    /// [`split_values`] for the rules. Empty for an empty value field.
    ///
    /// Fails with [`ValueError::NotText`] for any other VR and [`ValueError::InvalidEncoding`]
    /// if a value is not valid text.
    ///
    /// # Examples
    /// ```
    /// use dicom_core::Vr;
    /// use dicom_dictionary::tags;
    /// use dicom_object::DataElement;
    ///
    /// let element = DataElement::bytes(tags::IMAGE_TYPE, Vr::Cs, &b"ORIGINAL\\PRIMARY "[..]);
    /// assert_eq!(element.strings()?, ["ORIGINAL", "PRIMARY"]);
    /// assert_eq!(element.text()?, "ORIGINAL\\PRIMARY");
    /// # Ok::<(), dicom_object::ValueError>(())
    /// ```
    pub fn strings(&self) -> Result<Vec<&str>, ValueError> {
        self.raw_values()?
            .into_iter()
            .enumerate()
            .map(|(index, value)| decode_text(value, index))
            .collect()
    }

    /// The values of a DS element as numbers ([`parse_decimal_string`]).
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Decimal String; the text of the values is always available through
    /// [`strings`](Self::strings).
    pub fn decimals(&self) -> Result<Vec<f64>, ValueError> {
        self.parsed(Vr::Ds, parse_decimal_string)
    }

    /// The values of an IS element as integers ([`parse_integer_string`]).
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not an Integer String.
    pub fn integers(&self) -> Result<Vec<i32>, ValueError> {
        self.parsed(Vr::Is, parse_integer_string)
    }

    /// The values of a DA element as [`Date`]s.
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Date.
    pub fn dates(&self) -> Result<Vec<Date>, ValueError> {
        self.parsed(Vr::Da, str::parse)
    }

    /// The values of a TM element as [`Time`]s.
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Time.
    pub fn times(&self) -> Result<Vec<Time>, ValueError> {
        self.parsed(Vr::Tm, str::parse)
    }

    /// The values of a DT element as [`DateTime`]s.
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Date Time.
    pub fn date_times(&self) -> Result<Vec<DateTime>, ValueError> {
        self.parsed(Vr::Dt, str::parse)
    }

    /// The values of a PN element as [`PersonName`]s, borrowing from the element.
    ///
    /// Fails with [`ValueError::VrMismatch`] for any other VR and [`ValueError::Parse`] for a
    /// value that is not a Person Name.
    pub fn person_names(&self) -> Result<Vec<PersonName<'_>>, ValueError> {
        self.parsed(Vr::Pn, PersonName::parse)
    }

    /// The values of a character-string VR as bytes, split and stripped of padding.
    fn raw_values(&self) -> Result<Vec<&[u8]>, ValueError> {
        let bytes = self
            .value_bytes()
            .ok_or(ValueError::NotText { vr: self.vr })?;
        split_values(self.vr, bytes).ok_or(ValueError::NotText { vr: self.vr })
    }

    /// The values of an element of VR `vr`, each run through `parse`.
    fn parsed<'s, T>(
        &'s self,
        vr: Vr,
        parse: impl Fn(&'s str) -> Result<T, TextError>,
    ) -> Result<Vec<T>, ValueError> {
        if self.vr != vr {
            return Err(ValueError::VrMismatch {
                expected: vr,
                actual: self.vr,
            });
        }
        self.raw_values()?
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                parse(decode_text(value, index)?).map_err(|source| ValueError::Parse {
                    index,
                    vr,
                    source,
                })
            })
            .collect()
    }

    /// The sequence items, or `None` for a non-sequence value.
    #[must_use]
    pub fn items(&self) -> Option<&[Dataset<'a>]> {
        match &self.value {
            Value::Sequence(items) => Some(items),
            Value::Bytes(_) | Value::Encapsulated(_) => None,
        }
    }

    /// The encapsulated pixel data, or `None` for any other value.
    #[must_use]
    pub fn encapsulated(&self) -> Option<&EncapsulatedPixelData<'a>> {
        match &self.value {
            Value::Encapsulated(data) => Some(data),
            Value::Bytes(_) | Value::Sequence(_) => None,
        }
    }
}

/// The text of value number `index`.
///
/// Deferred (#29): decode according to Specific Character Set (0008,0005). Until then the bytes
/// must be UTF-8, which covers the default repertoire (`ISO_IR 6`) and `ISO_IR 192`.
fn decode_text(bytes: &[u8], index: usize) -> Result<&str, ValueError> {
    std::str::from_utf8(bytes).map_err(|_| ValueError::InvalidEncoding { index })
}

impl<'a> From<RawElement<'a>> for DataElement<'a> {
    fn from(raw: RawElement<'a>) -> Self {
        Self::bytes(raw.tag, raw.vr, raw.value)
    }
}

#[cfg(test)]
mod tests {
    use super::{DataElement, Value, ValueError};
    use crate::dataset::Dataset;
    use crate::date_time::{Date, Time};
    use crate::encapsulated::EncapsulatedPixelData;
    use crate::text::TextError;
    use dicom_core::Vr;
    use dicom_dictionary::tags;
    use dicom_encoding::RawElement;
    use std::borrow::Cow;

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
        assert_eq!(element.strings(), Ok(vec!["ORIGINAL", "PRIMARY"]));
        assert_eq!(element.text(), Ok("ORIGINAL\\PRIMARY"));

        let uid = DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, &b"1.2.3\0"[..]);
        assert_eq!(uid.strings(), Ok(vec!["1.2.3"]));
        assert_eq!(uid.text(), Ok("1.2.3"));

        let empty = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b""[..]);
        assert_eq!(empty.strings(), Ok(vec![]));
        assert_eq!(empty.text(), Ok(""));

        let text = DataElement::bytes(tags::IMAGE_COMMENTS, Vr::Lt, &b"a\\b "[..]);
        assert_eq!(text.strings(), Ok(vec!["a\\b"]), "LT is single-valued");
    }

    #[test]
    fn typed_accessors_parse_each_value() {
        // Covers: REQ-OBJ-0004, REQ-OBJ-0005, REQ-OBJ-0006
        let spacing = DataElement::bytes(tags::PIXEL_SPACING, Vr::Ds, &b"0.5\\0.25 "[..]);
        assert_eq!(spacing.decimals(), Ok(vec![0.5, 0.25]));
        assert_eq!(spacing.strings(), Ok(vec!["0.5", "0.25"]), "original text");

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
                expected: Vr::Is,
                actual: Vr::Us
            })
        );

        let sequence = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![]);
        assert_eq!(sequence.strings(), Err(ValueError::NotText { vr: Vr::Sq }));

        let name = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"Doe^John"[..]);
        assert_eq!(
            name.decimals(),
            Err(ValueError::VrMismatch {
                expected: Vr::Ds,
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

        // Latin-1 "Müller": not UTF-8 until Specific Character Set decoding lands (#29).
        let latin1 = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"M\xFCller"[..]);
        assert_eq!(
            latin1.strings(),
            Err(ValueError::InvalidEncoding { index: 0 })
        );
        assert_eq!(
            latin1.person_names().unwrap_err(),
            ValueError::InvalidEncoding { index: 0 }
        );
        assert_eq!(
            latin1.decimals().unwrap_err().to_string(),
            "expected VR DS, found PN"
        );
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
