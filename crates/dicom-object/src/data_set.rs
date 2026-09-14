use std::collections::BTreeMap;
use std::collections::btree_map::Values;

use dicom_core::Tag;
use dicom_encoding::DataElement;

/// An in-memory DICOM data set: data elements keyed by tag and iterated in ascending tag order
/// (PS3.5 §7.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataSet {
    elements: BTreeMap<Tag, DataElement>,
}

impl DataSet {
    /// Creates an empty data set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts `element`, returning the previous element with the same tag, if any.
    pub fn insert(&mut self, element: DataElement) -> Option<DataElement> {
        self.elements.insert(element.tag, element)
    }

    /// Returns the element with `tag`, if present.
    #[must_use]
    pub fn get(&self, tag: Tag) -> Option<&DataElement> {
        self.elements.get(&tag)
    }

    /// The number of elements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.elements.len()
    }

    /// Returns `true` if the data set has no elements.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }

    /// Iterates the elements in ascending tag order.
    pub fn iter(&self) -> Values<'_, Tag, DataElement> {
        self.elements.values()
    }
}

impl<'a> IntoIterator for &'a DataSet {
    type Item = &'a DataElement;
    type IntoIter = Values<'a, Tag, DataElement>;

    fn into_iter(self) -> Self::IntoIter {
        self.elements.values()
    }
}

#[cfg(test)]
mod tests {
    use super::DataSet;
    use dicom_core::{Tag, Vr};
    use dicom_encoding::DataElement;

    #[test]
    fn iterates_in_ascending_tag_order_regardless_of_insertion_order() {
        // Covers: REQ-OBJ-0001
        let mut set = DataSet::new();
        set.insert(DataElement::new(
            Tag::new(0x0010, 0x0010),
            Vr::Pn,
            Vec::new(),
        ));
        set.insert(DataElement::new(
            Tag::new(0x0008, 0x0018),
            Vr::Ui,
            Vec::new(),
        ));
        set.insert(DataElement::new(
            Tag::new(0x0008, 0x0016),
            Vr::Ui,
            Vec::new(),
        ));

        let tags: Vec<Tag> = set.iter().map(|e| e.tag).collect();
        assert_eq!(
            tags,
            vec![
                Tag::new(0x0008, 0x0016),
                Tag::new(0x0008, 0x0018),
                Tag::new(0x0010, 0x0010),
            ]
        );
    }

    #[test]
    fn insert_replaces_same_tag() {
        // Covers: REQ-OBJ-0001
        let tag = Tag::new(0x0008, 0x0018);
        let mut set = DataSet::new();
        assert!(
            set.insert(DataElement::new(tag, Vr::Ui, vec![1, 2]))
                .is_none()
        );
        let previous = set.insert(DataElement::new(tag, Vr::Ui, vec![3, 4]));
        assert_eq!(previous.map(|e| e.value), Some(vec![1, 2]));
        assert_eq!(set.len(), 1);
    }
}
