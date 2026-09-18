use std::collections::BTreeMap;
use std::collections::btree_map::Values;

use dicom_core::Tag;

use crate::element::DataElement;

/// An in-memory DICOM data set: data elements keyed by tag and iterated in ascending tag order
/// (PS3.5 §7.1).
///
/// Sequence items are data sets too, nested inside a [`DataElement`] with a
/// [`Value::Sequence`](crate::Value::Sequence) value; [`item`](Self::item) and
/// [`get_path`](Self::get_path) reach into them.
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

    /// Returns item number `index` (zero-based) of the sequence element `tag`, if the element is
    /// present, is a sequence, and has that many items.
    ///
    /// # Examples
    /// ```
    /// use dicom_core::{Tag, Vr};
    /// use dicom_object::{DataElement, DataSet};
    ///
    /// let referenced_series = Tag::new(0x0008, 0x1115);
    /// let series_uid = Tag::new(0x0020, 0x000E);
    ///
    /// let mut item = DataSet::new();
    /// item.insert(DataElement::bytes(series_uid, Vr::Ui, b"1.2.3\0".to_vec()));
    /// let mut set = DataSet::new();
    /// set.insert(DataElement::sequence(referenced_series, vec![item]));
    ///
    /// let uid = set.item(referenced_series, 0).and_then(|item| item.get(series_uid));
    /// assert_eq!(uid.and_then(|e| e.value_bytes()), Some(&b"1.2.3\0"[..]));
    /// assert!(set.item(referenced_series, 1).is_none());
    /// ```
    #[must_use]
    pub fn item(&self, tag: Tag, index: usize) -> Option<&DataSet> {
        self.get(tag)?.items()?.get(index)
    }

    /// Returns the element `tag` inside the nested item reached by following `path`: each step
    /// `(sequence_tag, item_index)` descends into one item of one sequence (PS3.5 §7.5).
    ///
    /// An empty `path` is the same as [`get`](Self::get).
    ///
    /// # Examples
    /// ```
    /// use dicom_core::{Tag, Vr};
    /// use dicom_object::{DataElement, DataSet};
    ///
    /// let referenced_series = Tag::new(0x0008, 0x1115);
    /// let referenced_instance = Tag::new(0x0008, 0x114A);
    /// let referenced_sop_instance = Tag::new(0x0008, 0x1155);
    ///
    /// let mut instance = DataSet::new();
    /// instance.insert(DataElement::bytes(referenced_sop_instance, Vr::Ui, b"1.2.3\0".to_vec()));
    /// let mut series = DataSet::new();
    /// series.insert(DataElement::sequence(referenced_instance, vec![DataSet::new(), instance]));
    /// let mut set = DataSet::new();
    /// set.insert(DataElement::sequence(referenced_series, vec![series]));
    ///
    /// let uid = set.get_path(&[(referenced_series, 0), (referenced_instance, 1)], referenced_sop_instance);
    /// assert_eq!(uid.and_then(|e| e.value_bytes()), Some(&b"1.2.3\0"[..]));
    /// assert!(set.get_path(&[(referenced_series, 0), (referenced_instance, 0)], referenced_sop_instance).is_none());
    /// ```
    #[must_use]
    pub fn get_path(&self, path: &[(Tag, usize)], tag: Tag) -> Option<&DataElement> {
        path.iter()
            .try_fold(self, |set, &(sequence, index)| set.item(sequence, index))?
            .get(tag)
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
    use crate::element::DataElement;
    use dicom_core::{Tag, Vr};

    #[test]
    fn iterates_in_ascending_tag_order_regardless_of_insertion_order() {
        // Covers: REQ-OBJ-0001
        let mut set = DataSet::new();
        set.insert(DataElement::bytes(
            Tag::new(0x0010, 0x0010),
            Vr::Pn,
            Vec::new(),
        ));
        set.insert(DataElement::bytes(
            Tag::new(0x0008, 0x0018),
            Vr::Ui,
            Vec::new(),
        ));
        set.insert(DataElement::bytes(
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
            set.insert(DataElement::bytes(tag, Vr::Ui, vec![1, 2]))
                .is_none()
        );
        let previous = set.insert(DataElement::bytes(tag, Vr::Ui, vec![3, 4]));
        assert_eq!(
            previous.and_then(|e| e.value_bytes().map(<[u8]>::to_vec)),
            Some(vec![1, 2])
        );
        assert_eq!(set.len(), 1);
    }

    /// Referenced Series Sequence > Referenced Instance Sequence > Referenced SOP Instance UID.
    fn nested_fixture() -> DataSet {
        let mut instance = DataSet::new();
        instance.insert(DataElement::bytes(
            Tag::new(0x0008, 0x1155),
            Vr::Ui,
            b"1.2.3\0".to_vec(),
        ));
        let mut series = DataSet::new();
        series.insert(DataElement::sequence(
            Tag::new(0x0008, 0x114A),
            vec![DataSet::new(), instance],
        ));
        let mut set = DataSet::new();
        set.insert(DataElement::sequence(
            Tag::new(0x0008, 0x1115),
            vec![series],
        ));
        set
    }

    #[test]
    fn item_reaches_into_a_sequence() {
        // Covers: REQ-OBJ-0009
        let set = nested_fixture();
        let series = set.item(Tag::new(0x0008, 0x1115), 0).expect("first item");
        assert_eq!(series.len(), 1);
        assert!(
            set.item(Tag::new(0x0008, 0x1115), 1).is_none(),
            "no second item"
        );
        assert!(
            set.item(Tag::new(0x0008, 0x1155), 0).is_none(),
            "absent tag"
        );

        let instances = Tag::new(0x0008, 0x114A);
        assert!(series.item(instances, 0).expect("empty item").is_empty());
        assert_eq!(series.item(instances, 1).map(DataSet::len), Some(1));

        // Not a sequence: no items.
        let mut flat = DataSet::new();
        flat.insert(DataElement::bytes(
            Tag::new(0x0010, 0x0010),
            Vr::Pn,
            Vec::new(),
        ));
        assert!(flat.item(Tag::new(0x0010, 0x0010), 0).is_none());
    }

    #[test]
    fn get_path_follows_tag_and_index_steps() {
        // Covers: REQ-OBJ-0009
        let set = nested_fixture();
        let path = [(Tag::new(0x0008, 0x1115), 0), (Tag::new(0x0008, 0x114A), 1)];
        let uid = set
            .get_path(&path, Tag::new(0x0008, 0x1155))
            .expect("found");
        assert_eq!(uid.value_bytes(), Some(&b"1.2.3\0"[..]));

        // Wrong item, wrong index, wrong tag: all None.
        let wrong_item = [(Tag::new(0x0008, 0x1115), 0), (Tag::new(0x0008, 0x114A), 0)];
        assert!(
            set.get_path(&wrong_item, Tag::new(0x0008, 0x1155))
                .is_none()
        );
        let wrong_index = [(Tag::new(0x0008, 0x1115), 7)];
        assert!(
            set.get_path(&wrong_index, Tag::new(0x0008, 0x114A))
                .is_none()
        );
        assert!(set.get_path(&path, Tag::new(0x0010, 0x0010)).is_none());

        // Empty path is a plain lookup.
        assert_eq!(
            set.get_path(&[], Tag::new(0x0008, 0x1115)),
            set.get(Tag::new(0x0008, 0x1115))
        );
    }
}
