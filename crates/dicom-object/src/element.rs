use dicom_core::{Tag, Vr};
use dicom_dictionary::tags;
use dicom_encoding::RawElement;

use crate::dataset::Dataset;
use crate::encapsulated::EncapsulatedPixelData;

/// The value of a [`DataElement`]: raw bytes, the items of a sequence, or encapsulated pixel
/// data (PS3.5 §7.1, §7.5, Annex A.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// The value field as encoded, in little-endian byte order: the parser swaps the binary
    /// values of an Explicit VR Big Endian stream on the way in (PS3.5 §7.3). Typed
    /// interpretation is by VR, at a higher layer.
    Bytes(Vec<u8>),
    /// The items of a sequence, in order; each is a nested data set (PS3.5 §7.5.1).
    Sequence(Vec<Dataset>),
    /// Encapsulated Pixel Data: the offset table and compressed fragments of an undefined-length
    /// (7FE0,0010) (PS3.5 Annex A.4).
    Encapsulated(EncapsulatedPixelData),
}

/// A data element of the object model: a tag, its VR, and a [`Value`] (PS3.5 §7.1).
///
/// Unlike [`RawElement`], a sequence's items are decoded into nested [`Dataset`]s rather than
/// kept as bytes, and encapsulated pixel data into its offset table and fragments. A sequence
/// element normally has VR `SQ`; an element with VR `UN` and undefined length is also decoded as
/// a sequence (PS3.5 §6.2.2) and keeps its VR `UN`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataElement {
    /// The element tag.
    pub tag: Tag,
    /// The value representation.
    pub vr: Vr,
    /// The value.
    pub value: Value,
}

impl DataElement {
    /// Creates a data element from its tag, VR, and value.
    #[must_use]
    pub fn new(tag: Tag, vr: Vr, value: Value) -> Self {
        Self { tag, vr, value }
    }

    /// Creates a data element with a raw byte value.
    #[must_use]
    pub fn bytes(tag: Tag, vr: Vr, value: Vec<u8>) -> Self {
        Self::new(tag, vr, Value::Bytes(value))
    }

    /// Creates a sequence element with VR `SQ` and the given items.
    #[must_use]
    pub fn sequence(tag: Tag, items: Vec<Dataset>) -> Self {
        Self::new(tag, Vr::Sq, Value::Sequence(items))
    }

    /// Creates an encapsulated Pixel Data (7FE0,0010) element with VR `OB` (PS3.5 Annex A.4).
    #[must_use]
    pub fn encapsulated_pixel_data(data: EncapsulatedPixelData) -> Self {
        Self::new(tags::PIXEL_DATA, Vr::Ob, Value::Encapsulated(data))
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
    pub fn items(&self) -> Option<&[Dataset]> {
        match &self.value {
            Value::Sequence(items) => Some(items),
            Value::Bytes(_) | Value::Encapsulated(_) => None,
        }
    }

    /// The encapsulated pixel data, or `None` for any other value.
    #[must_use]
    pub fn encapsulated(&self) -> Option<&EncapsulatedPixelData> {
        match &self.value {
            Value::Encapsulated(data) => Some(data),
            Value::Bytes(_) | Value::Sequence(_) => None,
        }
    }
}

impl From<RawElement> for DataElement {
    fn from(raw: RawElement) -> Self {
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
        let raw = RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec());
        let element = DataElement::from(raw);
        assert_eq!(element.tag, tags::PATIENT_NAME);
        assert_eq!(element.vr, Vr::Pn);
        assert_eq!(element.value_bytes(), Some(&b"DOE^JOHN"[..]));
        assert_eq!(element.items(), None);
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
