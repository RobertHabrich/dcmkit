use std::borrow::Cow;

use dicom_core::{Tag, Vr};
use dicom_dictionary::tags;
use dicom_encoding::RawElement;

use crate::dataset::Dataset;
use crate::encapsulated::EncapsulatedPixelData;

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

impl<'a> From<RawElement<'a>> for DataElement<'a> {
    fn from(raw: RawElement<'a>) -> Self {
        Self::bytes(raw.tag, raw.vr, raw.value)
    }
}

#[cfg(test)]
mod tests {
    use super::{DataElement, Value};
    use crate::dataset::Dataset;
    use crate::encapsulated::EncapsulatedPixelData;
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
