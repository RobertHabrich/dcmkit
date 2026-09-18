use dicom_core::{Tag, Vr};
use dicom_encoding::RawElement;

use crate::data_set::DataSet;

/// The value of a [`DataElement`]: raw bytes, or the items of a sequence (PS3.5 §7.1, §7.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// The value field exactly as encoded. Typed interpretation is by VR, at a higher layer.
    Bytes(Vec<u8>),
    /// The items of a sequence, in order; each is a nested data set (PS3.5 §7.5.1).
    Sequence(Vec<DataSet>),
}

/// A data element of the object model: a tag, its VR, and a [`Value`] (PS3.5 §7.1).
///
/// Unlike [`RawElement`], a sequence's items are decoded into nested [`DataSet`]s rather than
/// kept as bytes. A sequence element normally has VR `SQ`; an element with VR `UN` and undefined
/// length is also decoded as a sequence (PS3.5 §6.2.2) and keeps its VR `UN`.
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
    pub fn sequence(tag: Tag, items: Vec<DataSet>) -> Self {
        Self::new(tag, Vr::Sq, Value::Sequence(items))
    }

    /// The raw value bytes, or `None` for a sequence.
    #[must_use]
    pub fn value_bytes(&self) -> Option<&[u8]> {
        match &self.value {
            Value::Bytes(bytes) => Some(bytes),
            Value::Sequence(_) => None,
        }
    }

    /// The sequence items, or `None` for a non-sequence value.
    #[must_use]
    pub fn items(&self) -> Option<&[DataSet]> {
        match &self.value {
            Value::Sequence(items) => Some(items),
            Value::Bytes(_) => None,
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
    use crate::data_set::DataSet;
    use dicom_core::{Tag, Vr};
    use dicom_encoding::RawElement;

    #[test]
    fn raw_element_converts_to_a_bytes_value() {
        // Covers: REQ-OBJ-0001
        let raw = RawElement::new(Tag::new(0x0010, 0x0010), Vr::Pn, b"DOE^JOHN".to_vec());
        let element = DataElement::from(raw);
        assert_eq!(element.tag, Tag::new(0x0010, 0x0010));
        assert_eq!(element.vr, Vr::Pn);
        assert_eq!(element.value_bytes(), Some(&b"DOE^JOHN"[..]));
        assert_eq!(element.items(), None);
    }

    #[test]
    fn sequence_exposes_its_items() {
        // Covers: REQ-OBJ-0009
        let mut item = DataSet::new();
        item.insert(DataElement::bytes(
            Tag::new(0x0008, 0x1150),
            Vr::Ui,
            b"1.2\0".to_vec(),
        ));
        let element = DataElement::sequence(Tag::new(0x0008, 0x1140), vec![item.clone()]);
        assert_eq!(element.vr, Vr::Sq);
        assert_eq!(element.items(), Some(&[item][..]));
        assert_eq!(element.value_bytes(), None);
        assert!(matches!(element.value, Value::Sequence(ref items) if items.len() == 1));
    }
}
