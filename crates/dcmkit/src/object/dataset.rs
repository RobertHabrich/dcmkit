use std::collections::BTreeMap;
use std::collections::btree_map::Values;
use std::io::{self, Read, Seek};

use crate::core::Tag;
use crate::dictionary::tags;
use crate::encoding::SequenceLength;

use crate::object::charset::SpecificCharacterSet;
use crate::object::element::{DataElement, Value};
use crate::object::tag_path::TagPath;

mod mutate;

/// An in-memory DICOM data set: data elements keyed by tag and iterated in ascending tag order
/// (PS3.5 §7.1).
///
/// Sequence items are data sets too, nested inside a [`DataElement`] with a
/// [`Value::Sequence`](crate::object::Value::Sequence) value; [`item`](Self::item) and
/// [`get_path`](Self::get_path) reach into them.
///
/// Values borrow from the buffer the data set was read from where they can (see
/// [`Value`](crate::object::Value)); the lifetime `'a` is that buffer's. A `Dataset<'static>` owns
/// all its values — [`into_owned`](Self::into_owned) produces one, and so does building a data set
/// from owned values.
///
/// A data set knows its [`character_set`](Self::character_set): its own Specific Character Set
/// (0008,0005), or, for a sequence item without one, the enclosing data set's
/// (PS3.3 §C.12.1.1.2). The inherited part is context, which the data set that holds an item keeps
/// in step ([`insert`](Self::insert), [`set_character_set`](Self::set_character_set)); equality
/// compares the elements only.
///
/// A sequence item read from a file also records the length form it was encoded with
/// ([`item_length`](Self::item_length)), so that a writer can reproduce it, and where it was
/// ([`item_offset`](Self::item_offset)), which the offsets of a DICOMDIR name (PS3.3 §F.3.2.2).
/// Those are facts about the encoding, not the data, and equality ignores them too.
///
/// A data set that a read cut short, or that holds an item one did, knows from which tag on its
/// content may be unread ([`unread_from`](Self::unread_from)). Equality ignores that as well.
///
/// [`set_str`](Self::set_str) and the other typed setters build and edit a data set;
/// [`DatasetBuilder`](crate::object::DatasetBuilder) does so in one chain.
#[derive(Debug, Clone, Default, Eq)]
pub struct Dataset<'a> {
    elements: BTreeMap<Tag, DataElement<'a>>,
    /// What [`declared_character_set`] gives for the (0008,0005) in `elements`, `None` without
    /// one. Whatever puts that element in or takes it out keeps this in step.
    ///
    /// Kept because the set is asked for once per sequence, and interpreting a value takes time
    /// linear in its length, which in input can be anything (REQ-PARSE-0006).
    own_character_set: Option<SpecificCharacterSet>,
    /// The Specific Character Set of the enclosing data set, for an item without its own.
    inherited_character_set: SpecificCharacterSet,
    /// For a sequence item read from a stream: whether its length was defined or undefined.
    item_length: Option<SequenceLength>,
    /// For a sequence item read from a stream: the byte offset of its Item tag in the input.
    item_offset: Option<u64>,
    /// For a data set read in part: the tag from which on its elements may be unread.
    unread_from: Option<Tag>,
}

impl PartialEq for Dataset<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.elements == other.elements
    }
}

/// The character set `element`, a Specific Character Set (0008,0005), declares, whatever its VR:
/// `None` if it holds no value bytes to tell, being left unread or a sequence.
fn declared_character_set(element: &DataElement<'_>) -> Option<SpecificCharacterSet> {
    element.value_bytes().map(SpecificCharacterSet::from_value)
}

impl<'a> Dataset<'a> {
    /// Creates an empty data set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an empty sequence item whose values, unless it carries its own Specific Character
    /// Set (0008,0005), are encoded in `character_set` — that of the enclosing data set
    /// (PS3.3 §C.12.1.1.2). Inserted into a data set, it takes the set of that one instead.
    #[must_use]
    pub(crate) fn inheriting(character_set: SpecificCharacterSet) -> Self {
        Self {
            elements: BTreeMap::new(),
            own_character_set: None,
            inherited_character_set: character_set,
            item_length: None,
            item_offset: None,
            unread_from: None,
        }
    }

    /// The length form this sequence item was read with (PS3.5 §7.5.1), or `None` for a data
    /// set that was not read as an item — built in memory, or a top-level data set.
    #[must_use]
    pub fn item_length(&self) -> Option<SequenceLength> {
        self.item_length
    }

    /// Records the length form this item was read with; the parser calls this, and a writer
    /// that keeps read lengths reproduces it.
    pub fn set_item_length(&mut self, form: Option<SequenceLength>) {
        self.item_length = form;
    }

    /// The byte offset in the input of the Item tag (FFFE,E000) this sequence item was read from
    /// (PS3.5 §7.5.1), or `None` for a data set that was not read as an item.
    ///
    /// For a Part-10 file this is the position in the file, counted from the first byte of the
    /// File Preamble: what the offsets of a DICOMDIR name (PS3.3 §F.3.2.2), which
    /// [`Directory`](crate::object::dicomdir::Directory) follows. For a bare data set it is the
    /// position in the input; for an item of a deflated data set (PS3.5 Annex A.5), the position in
    /// the inflated stream. Only where the item was read: a writer puts it wherever its options
    /// place it.
    #[must_use]
    pub fn item_offset(&self) -> Option<u64> {
        self.item_offset
    }

    /// Records where this item was read; the parser calls this.
    pub(crate) fn set_item_offset(&mut self, offset: Option<u64>) {
        self.item_offset = offset;
    }

    /// The tag from which on this data set's content may be unread, or `None` for one read whole,
    /// or built in memory.
    ///
    /// The parser marks a data set so where reading it ended before its end: at a defect a
    /// recovering read stopped at, or before the tag a read was asked to stop at. It marks every
    /// level the read was cut short at: an item reading stopped inside, and each data set or item
    /// around it, whose mark is then the tag of the sequence reading stopped inside. Of this data
    /// set, not of the items in it, the mark says:
    /// - an attribute before the tag that the data set does not hold was not in the input;
    /// - one at or after the tag that the data set does not hold may have been, unread;
    /// - a sequence or encapsulated Pixel Data at or after the tag that the data set does hold may
    ///   lack items or fragments at its end. A value is never cut: an element is held with all of
    ///   its value or not at all.
    ///
    /// It relies on the order PS3.5 §7.1 gives the elements of a data set, ascending by tag, for
    /// what was not read. Where those read are not in that order the rest may be anything, and
    /// the mark is the lowest tag there is, (0000,0000). After a defect it is inferred from damaged
    /// input, so it can be wrong where bytes that are no element happened to decode as one.
    ///
    /// Changing the data set leaves the mark as it is, since what was not read is still missing;
    /// [`clone`](Clone::clone), [`into_owned`](Self::into_owned) and
    /// [`load_deferred`](Self::load_deferred), which reads values and no further elements, keep
    /// it. It belongs to the data set that holds an element, so a sequence taken out of one does
    /// not carry it, though a marked item does. A writer refuses a data set with a mark at any
    /// depth, as what it writes would pass for the whole; [`clear_unread`](Self::clear_unread) is
    /// how to say that it is meant.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::Dataset;
    ///
    /// // The data set of a file read up to Pixel Data (7FE0,0010), as the parser marks it.
    /// let mut header = Dataset::new();
    /// header.set_str(tags::PATIENT_ID, "12345")?;
    /// header.set_unread_from(Some(tags::PIXEL_DATA));
    ///
    /// let may_be_unread =
    ///     |tag| header.get(tag).is_none() && header.unread_from().is_some_and(|from| tag >= from);
    /// assert!(may_be_unread(tags::PIXEL_DATA), "not known to be absent");
    /// assert!(!may_be_unread(tags::PATIENT_NAME), "absent");
    /// # Ok::<(), dcmkit::object::SetError>(())
    /// ```
    #[must_use]
    pub fn unread_from(&self) -> Option<Tag> {
        self.unread_from
    }

    /// Records the tag from which on this data set's content may be unread
    /// ([`unread_from`](Self::unread_from)), or with `None` that it is whole; its items keep
    /// their own marks. The parser calls this.
    pub fn set_unread_from(&mut self, tag: Option<Tag>) {
        self.unread_from = tag;
    }

    /// Takes this data set and every item in it, at any depth, for whole: removes the marks of a
    /// read cut short ([`unread_from`](Self::unread_from)).
    ///
    /// For a caller who wants what was read written as it is, shortened, or who has completed it.
    /// [`DicomFile::clear_unread`](crate::object::DicomFile::clear_unread) does so for a whole
    /// file.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::Dataset;
    ///
    /// let mut item = Dataset::new();
    /// item.set_unread_from(Some(tags::REFERENCED_SOP_INSTANCE_UID));
    /// let mut set = Dataset::new();
    /// set.push_item(tags::REFERENCED_IMAGE_SEQUENCE, item)?;
    /// set.set_unread_from(Some(tags::REFERENCED_IMAGE_SEQUENCE));
    ///
    /// set.clear_unread();
    /// assert_eq!(set.unread_from(), None);
    /// let item = set.item(tags::REFERENCED_IMAGE_SEQUENCE, 0);
    /// assert_eq!(item.and_then(Dataset::unread_from), None);
    /// # Ok::<(), dcmkit::object::SetError>(())
    /// ```
    pub fn clear_unread(&mut self) {
        self.unread_from = None;
        for element in self.elements.values_mut() {
            if let Value::Sequence(items) = &mut element.value {
                items.iter_mut().for_each(Self::clear_unread);
            }
        }
    }

    /// The Specific Character Set the charset-sensitive string values of this data set are
    /// encoded in: its own (0008,0005) if present, else the one it
    /// inherits from the data set it is an item of — the default repertoire for a top-level data set.
    ///
    /// Pass it to [`DataElement::strings_in`], [`DataElement::text_in`] and
    /// [`DataElement::person_names_in`].
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{DataElement, Dataset, SpecificCharacterSet};
    ///
    /// let mut set = Dataset::new();
    /// assert_eq!(set.character_set(), SpecificCharacterSet::Default);
    /// set.insert(DataElement::bytes(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, &b"ISO_IR 100"[..]));
    /// set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"M\xFCller^Hans"[..]));
    /// assert_eq!(set.character_set(), SpecificCharacterSet::IsoIr100);
    ///
    /// let name = set.get(tags::PATIENT_NAME).unwrap();
    /// assert_eq!(name.strings_in(set.character_set())?, ["Müller^Hans"]);
    /// # Ok::<(), dcmkit::object::ValueError>(())
    /// ```
    #[must_use]
    pub fn character_set(&self) -> SpecificCharacterSet {
        self.own_character_set
            .unwrap_or(self.inherited_character_set)
    }

    /// Inserts `element`, returning the previous element with the same tag, if any. It validates
    /// nothing, and takes any bytes under any VR: the way to build what must not conform.
    ///
    /// The items of a sequence inserted now inherit this data set's character set; a Specific
    /// Character Set (0008,0005) inserted passes itself on to the items already here
    /// (PS3.3 §C.12.1.1.2). Each walk stops at an item already in step.
    ///
    /// Unlike the [typed setters](Self::set_str), this leaves the Group Length (gggg,0000) of the
    /// element's group alone: what is inserted may be what was read, and a reader gets that one
    /// from its stream too. A caller who edits with this inserts or removes the length as well.
    pub fn insert(&mut self, element: DataElement<'a>) -> Option<DataElement<'a>> {
        let tag = element.tag;
        let holds_items = matches!(element.value, Value::Sequence(_));
        let previous = self.insert_as_read(element);
        if tag == tags::SPECIFIC_CHARACTER_SET {
            self.sync_items();
        } else if holds_items {
            let character_set = self.character_set();
            if let Some(DataElement {
                value: Value::Sequence(items),
                ..
            }) = self.elements.get_mut(&tag)
            {
                for item in items {
                    item.inherit(character_set);
                }
            }
        }
        previous
    }

    /// Stores `element` read from a stream, touching no item: otherwise as
    /// [`insert`](Self::insert). The parser calls this for every element.
    ///
    /// The items of a stream are built with the set in force where they are read, and keep it, so
    /// a sequence has nothing to bring in step. Nor does a (0008,0005) that comes after one: input
    /// can repeat that tag at will, under any VR and with values that differ, and going through
    /// everything read so far each time would let a few megabytes claim hours (REQ-PARSE-0006).
    pub(crate) fn insert_as_read(&mut self, element: DataElement<'a>) -> Option<DataElement<'a>> {
        if element.tag == tags::SPECIFIC_CHARACTER_SET {
            self.own_character_set = declared_character_set(&element);
        }
        self.elements.insert(element.tag, element)
    }

    /// Takes `character_set` as the enclosing data set's, passing on what that changes for the
    /// items inside. An item already in step has everything inside it in step too: each `insert`
    /// saw to that.
    fn inherit(&mut self, character_set: SpecificCharacterSet) {
        if self.inherited_character_set == character_set {
            return;
        }
        let before = self.character_set();
        self.inherited_character_set = character_set;
        // An item with a set of its own passes that on, which has not changed.
        if self.character_set() != before {
            self.sync_items();
        }
    }

    /// Brings every item of this data set in step with its character set.
    fn sync_items(&mut self) {
        let character_set = self.character_set();
        for element in self.elements.values_mut() {
            if let Value::Sequence(items) = &mut element.value {
                for item in items {
                    item.inherit(character_set);
                }
            }
        }
    }

    /// Returns the element with `tag`, if present.
    #[must_use]
    pub fn get(&self, tag: Tag) -> Option<&DataElement<'a>> {
        self.elements.get(&tag)
    }

    /// Detaches the data set from the buffer it borrows from, copying whatever was borrowed.
    #[must_use]
    pub fn into_owned(self) -> Dataset<'static> {
        Dataset {
            elements: self
                .elements
                .into_iter()
                .map(|(tag, element)| (tag, element.into_owned()))
                .collect(),
            own_character_set: self.own_character_set,
            inherited_character_set: self.inherited_character_set,
            item_length: self.item_length,
            item_offset: self.item_offset,
            unread_from: self.unread_from,
        }
    }

    /// This data set with every value left unread, at any depth, read from `source`, the one it
    /// was read from: the data set an eager read gives, down to the length forms and inherited
    /// character sets, so that writing it gives the same bytes. See [`DataElement::load`].
    ///
    /// # Errors
    /// Those of [`DataElement::load`].
    pub fn load_deferred(&self, source: &mut (impl Read + Seek)) -> io::Result<Dataset<'static>> {
        let mut loaded = Dataset {
            elements: self
                .elements
                .iter()
                .map(|(tag, element)| Ok((*tag, element.load(source)?)))
                .collect::<io::Result<_>>()?,
            own_character_set: self.own_character_set,
            inherited_character_set: self.inherited_character_set,
            item_length: self.item_length,
            item_offset: self.item_offset,
            unread_from: self.unread_from,
        };
        // A set left unread said nothing, to the items either; now it can.
        if self
            .get(tags::SPECIFIC_CHARACTER_SET)
            .is_some_and(DataElement::is_deferred)
        {
            loaded.own_character_set = loaded
                .get(tags::SPECIFIC_CHARACTER_SET)
                .and_then(declared_character_set);
            loaded.sync_items();
        }
        Ok(loaded)
    }

    /// Returns item number `index` (zero-based) of the sequence element `tag`, if the element is
    /// present, is a sequence, and has that many items.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags::{REFERENCED_SERIES_SEQUENCE, SERIES_INSTANCE_UID};
    /// use dcmkit::object::{DataElement, Dataset};
    ///
    /// let mut item = Dataset::new();
    /// item.insert(DataElement::bytes(SERIES_INSTANCE_UID, Vr::Ui, b"1.2.3\0".to_vec()));
    /// let mut set = Dataset::new();
    /// set.insert(DataElement::sequence(REFERENCED_SERIES_SEQUENCE, vec![item]));
    ///
    /// let uid = set
    ///     .item(REFERENCED_SERIES_SEQUENCE, 0)
    ///     .and_then(|item| item.get(SERIES_INSTANCE_UID));
    /// assert_eq!(uid.and_then(|e| e.value_bytes()), Some(&b"1.2.3\0"[..]));
    /// assert!(set.item(REFERENCED_SERIES_SEQUENCE, 1).is_none());
    /// ```
    #[must_use]
    pub fn item(&self, tag: Tag, index: usize) -> Option<&Dataset<'a>> {
        self.get(tag)?.items()?.get(index)
    }

    /// Returns the data element `path` names: each step but the last descends into one item of
    /// one sequence (PS3.5 §7.5), and the last names the element in the item reached.
    ///
    /// `None` when the element is not there, and for a path that names no data element (see
    /// [`TagPath::element_path`]): the empty path, one that names an item as a whole, or one with
    /// an inner step that goes into no item. A path of one step is the same as [`get`](Self::get).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags::{
    ///     REFERENCED_INSTANCE_SEQUENCE, REFERENCED_SERIES_SEQUENCE, REFERENCED_SOP_INSTANCE_UID,
    /// };
    /// use dcmkit::object::{DataElement, Dataset, PathStep, TagPath};
    ///
    /// let mut instance = Dataset::new();
    /// instance.insert(DataElement::bytes(REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"1.2.3\0".to_vec()));
    /// let mut series = Dataset::new();
    /// series.insert(DataElement::sequence(REFERENCED_INSTANCE_SEQUENCE, vec![Dataset::new(), instance]));
    /// let mut set = Dataset::new();
    /// set.insert(DataElement::sequence(REFERENCED_SERIES_SEQUENCE, vec![series]));
    ///
    /// let path = TagPath::new(vec![
    ///     PathStep::item(REFERENCED_SERIES_SEQUENCE, 0),
    ///     PathStep::item(REFERENCED_INSTANCE_SEQUENCE, 1),
    ///     PathStep::element(REFERENCED_SOP_INSTANCE_UID),
    /// ]);
    /// let uid = set.get_path(&path);
    /// assert_eq!(uid.and_then(|e| e.value_bytes()), Some(&b"1.2.3\0"[..]));
    /// let empty_item = TagPath::new(vec![
    ///     PathStep::item(REFERENCED_SERIES_SEQUENCE, 0),
    ///     PathStep::item(REFERENCED_INSTANCE_SEQUENCE, 0),
    ///     PathStep::element(REFERENCED_SOP_INSTANCE_UID),
    /// ]);
    /// assert!(set.get_path(&empty_item).is_none());
    /// ```
    ///
    /// [`TagPath::element_path`]: crate::object::TagPath::element_path
    #[must_use]
    pub fn get_path(&self, path: &TagPath) -> Option<&DataElement<'a>> {
        let (last, inner) = path.steps().split_last()?;
        if last.item.is_some() {
            return None;
        }
        inner
            .iter()
            .try_fold(self, |set, step| set.item(step.tag, step.item?))?
            .get(last.tag)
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

    /// The elements in ascending tag order, to change their VRs and what their items hold; not
    /// their tags, which they are kept by, nor the value of Specific Character Set (0008,0005).
    pub(crate) fn elements_mut(&mut self) -> impl Iterator<Item = &mut DataElement<'a>> {
        self.elements.values_mut()
    }

    /// Iterates the elements in ascending tag order.
    pub fn iter(&self) -> Values<'_, Tag, DataElement<'a>> {
        self.elements.values()
    }
}

impl<'s, 'a> IntoIterator for &'s Dataset<'a> {
    type Item = &'s DataElement<'a>;
    type IntoIter = Values<'s, Tag, DataElement<'a>>;

    fn into_iter(self) -> Self::IntoIter {
        self.elements.values()
    }
}

#[cfg(test)]
mod tests {
    use super::Dataset;
    use crate::core::{Tag, Vr};
    use crate::dictionary::tags;
    use crate::encoding::ByteOrder;
    use crate::object::charset::SpecificCharacterSet;
    use crate::object::deferred::{ByteRange, DeferredValue};
    use crate::object::element::{DataElement, Value};
    use crate::object::tag_path::{PathStep, TagPath};
    use proptest::prelude::*;
    use std::io::Cursor;

    #[test]
    fn iterates_in_ascending_tag_order_regardless_of_insertion_order() {
        // Covers: REQ-OBJ-0001
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, Vec::new()));
        set.insert(DataElement::bytes(
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            Vec::new(),
        ));
        set.insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, Vec::new()));

        let tags: Vec<Tag> = set.iter().map(|e| e.tag).collect();
        assert_eq!(
            tags,
            vec![
                tags::SOP_CLASS_UID,
                tags::SOP_INSTANCE_UID,
                tags::PATIENT_NAME,
            ]
        );
    }

    #[test]
    fn an_unread_mark_is_kept_by_copies_and_ignored_by_equality() {
        let mut read = Dataset::new();
        read.set_str(tags::PATIENT_ID, "12345").expect("sets");
        let whole = read.clone();
        assert_eq!(whole.unread_from(), None, "built in memory");
        read.set_unread_from(Some(tags::PIXEL_DATA));

        assert_eq!(read, whole);
        assert_eq!(read.clone().unread_from(), Some(tags::PIXEL_DATA));
        let loaded = read
            .load_deferred(&mut std::io::Cursor::new(Vec::new()))
            .expect("nothing to load");
        assert_eq!(loaded.unread_from(), Some(tags::PIXEL_DATA));
        // What was not read is still missing after a change.
        read.remove(tags::PATIENT_ID);
        read.set_u16s(tags::ROWS, &[1]).expect("sets");
        assert_eq!(read.into_owned().unread_from(), Some(tags::PIXEL_DATA));
    }

    #[test]
    fn clearing_removes_the_marks_of_every_level() {
        let sequence = tags::REFERENCED_IMAGE_SEQUENCE;
        let marked = || {
            let mut set = Dataset::new();
            set.set_unread_from(Some(tags::PIXEL_DATA));
            set
        };
        let mut middle = marked();
        middle.push_item(sequence, marked()).expect("pushes");
        let mut top = Dataset::new();
        top.push_item(sequence, Dataset::new()).expect("pushes");
        top.push_item(sequence, middle).expect("pushes");
        assert_eq!(top.unread_from(), None, "a level has its own mark only");

        top.clear_unread();
        let middle = top.item(sequence, 1).expect("there");
        assert_eq!(middle.unread_from(), None);
        let inner = middle.item(sequence, 0).expect("there");
        assert_eq!(inner.unread_from(), None);
    }

    #[test]
    fn an_item_offset_is_kept_by_copies_and_ignored_by_equality() {
        // Covers: REQ-OBJ-0014
        let mut read = Dataset::new();
        read.insert(DataElement::bytes(tags::ROWS, Vr::Us, vec![1, 0]));
        let mut built = read.clone();
        read.set_item_offset(Some(342));
        assert_eq!(read.item_offset(), Some(342));
        assert_eq!(built.item_offset(), None, "built in memory");
        assert_eq!(read, built, "a fact about the encoding, not the data");
        assert_eq!(read.clone().item_offset(), Some(342));
        assert_eq!(read.into_owned().item_offset(), Some(342));
        built.set_item_offset(Some(7));
        built.set_item_offset(None);
        assert_eq!(built.item_offset(), None);
    }

    #[test]
    fn character_set_is_own_element_or_inherited() {
        // Covers: REQ-OBJ-0007
        let top = Dataset::new();
        assert_eq!(top.character_set(), SpecificCharacterSet::Default);

        let mut item = Dataset::inheriting(SpecificCharacterSet::IsoIr100);
        assert_eq!(item.character_set(), SpecificCharacterSet::IsoIr100);
        item.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            &b"ISO_IR 144"[..],
        ));
        assert_eq!(
            item.character_set(),
            SpecificCharacterSet::IsoIr144,
            "own element wins"
        );
        assert_eq!(
            item.clone().into_owned().character_set(),
            SpecificCharacterSet::IsoIr144
        );

        let mut empty_value = Dataset::inheriting(SpecificCharacterSet::IsoIr100);
        empty_value.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            &b""[..],
        ));
        assert_eq!(
            empty_value.character_set(),
            SpecificCharacterSet::Default,
            "an empty (0008,0005) means the default repertoire, not inheritance"
        );

        // Equality is over the elements; the inherited set is context.
        assert_eq!(
            Dataset::inheriting(SpecificCharacterSet::IsoIr100),
            Dataset::new()
        );
    }

    #[test]
    fn insert_replaces_same_tag() {
        // Covers: REQ-OBJ-0001
        let tag = tags::SOP_INSTANCE_UID;
        let mut set = Dataset::new();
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
    fn nested_fixture() -> Dataset<'static> {
        let mut instance = Dataset::new();
        instance.insert(DataElement::bytes(
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3\0".to_vec(),
        ));
        let mut series = Dataset::new();
        series.insert(DataElement::sequence(
            tags::REFERENCED_INSTANCE_SEQUENCE,
            vec![Dataset::new(), instance],
        ));
        let mut set = Dataset::new();
        set.insert(DataElement::sequence(
            tags::REFERENCED_SERIES_SEQUENCE,
            vec![series],
        ));
        set
    }

    #[test]
    fn item_reaches_into_a_sequence() {
        // Covers: REQ-OBJ-0009
        let set = nested_fixture();
        let series = set
            .item(tags::REFERENCED_SERIES_SEQUENCE, 0)
            .expect("first item");
        assert_eq!(series.len(), 1);
        assert!(
            set.item(tags::REFERENCED_SERIES_SEQUENCE, 1).is_none(),
            "no second item"
        );
        assert!(
            set.item(tags::REFERENCED_SOP_INSTANCE_UID, 0).is_none(),
            "absent tag"
        );

        let instances = tags::REFERENCED_INSTANCE_SEQUENCE;
        assert!(series.item(instances, 0).expect("empty item").is_empty());
        assert_eq!(series.item(instances, 1).map(Dataset::len), Some(1));

        // Not a sequence: no items.
        let mut flat = Dataset::new();
        flat.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, Vec::new()));
        assert!(flat.item(tags::PATIENT_NAME, 0).is_none());
    }

    #[test]
    fn get_path_follows_tag_and_index_steps() {
        // Covers: REQ-OBJ-0009
        let set = nested_fixture();
        let path = |series: usize, instance: usize, tag: Tag| {
            TagPath::new(vec![
                PathStep::item(tags::REFERENCED_SERIES_SEQUENCE, series),
                PathStep::item(tags::REFERENCED_INSTANCE_SEQUENCE, instance),
                PathStep::element(tag),
            ])
        };
        let uid = set
            .get_path(&path(0, 1, tags::REFERENCED_SOP_INSTANCE_UID))
            .expect("found");
        assert_eq!(uid.value_bytes(), Some(&b"1.2.3\0"[..]));

        // Wrong item, wrong index, wrong tag: all None.
        assert!(
            set.get_path(&path(0, 0, tags::REFERENCED_SOP_INSTANCE_UID))
                .is_none()
        );
        let wrong_index = TagPath::new(vec![
            PathStep::item(tags::REFERENCED_SERIES_SEQUENCE, 7),
            PathStep::element(tags::REFERENCED_INSTANCE_SEQUENCE),
        ]);
        assert!(set.get_path(&wrong_index).is_none());
        assert!(set.get_path(&path(0, 1, tags::PATIENT_NAME)).is_none());

        // A path of one step is a plain lookup.
        assert_eq!(
            set.get_path(&TagPath::element(tags::REFERENCED_SERIES_SEQUENCE)),
            set.get(tags::REFERENCED_SERIES_SEQUENCE)
        );
    }

    #[test]
    fn get_path_finds_nothing_for_a_path_that_names_no_element() {
        // Covers: REQ-OBJ-0009
        let set = nested_fixture();
        assert!(set.get_path(&TagPath::root()).is_none(), "the data set");
        let item = TagPath::new(vec![PathStep::item(tags::REFERENCED_SERIES_SEQUENCE, 0)]);
        assert!(set.get_path(&item).is_none(), "an item");
        let gap = TagPath::new(vec![
            PathStep::element(tags::REFERENCED_SERIES_SEQUENCE),
            PathStep::element(tags::REFERENCED_INSTANCE_SEQUENCE),
        ]);
        assert!(set.get_path(&gap).is_none(), "an inner step into no item");
    }

    /// Values of (0008,0005): one term, several, none, and what names no set.
    const CHARACTER_SETS: [&[u8]; 8] = [
        b"ISO_IR 100",
        b"ISO_IR 192",
        b"GB18030 ",
        b"\\ISO 2022 IR 87",
        b"",
        b"\\\\",
        b"ISO_IR 999",
        b"\xFF\x00",
    ];

    /// The value of an element, one of [`CHARACTER_SETS`] by index.
    #[derive(Debug, Clone)]
    enum Stored {
        Bytes(usize),
        /// Left unread: its bytes are in [`source`].
        Deferred(usize),
        /// A sequence of one item, which has it as its own (0008,0005).
        Sequence(usize),
    }

    impl Stored {
        fn element(&self, tag: Tag) -> DataElement<'static> {
            match *self {
                Self::Bytes(index) => DataElement::bytes(tag, Vr::Cs, CHARACTER_SETS[index]),
                Self::Deferred(index) => {
                    let before: usize = CHARACTER_SETS[..index].iter().map(|set| set.len()).sum();
                    let range = ByteRange {
                        offset: u64::try_from(before).unwrap(),
                        length: u32::try_from(CHARACTER_SETS[index].len()).unwrap(),
                    };
                    let byte_order = ByteOrder::LittleEndian;
                    let value = Value::Deferred(DeferredValue { range, byte_order });
                    DataElement::new(tag, Vr::Cs, value)
                }
                Self::Sequence(index) => {
                    let mut item = Dataset::new();
                    item.insert(Self::Bytes(index).element(tags::SPECIFIC_CHARACTER_SET));
                    DataElement::sequence(tag, vec![item])
                }
            }
        }
    }

    /// What the deferred values of [`Stored`] are read from.
    fn source() -> Cursor<Vec<u8>> {
        Cursor::new(CHARACTER_SETS.concat())
    }

    /// A change of a data set.
    #[derive(Debug, Clone)]
    enum Change {
        Insert(Tag, Stored),
        InsertAsRead(Tag, Stored),
        Remove(Tag),
        SetCharacterSet(usize),
        PushItem(Option<usize>),
        ReplaceItem(Option<usize>),
        RemoveItem,
        LoadDeferred,
        IntoOwned,
        Clone,
    }

    const SEQUENCE: Tag = tags::REFERENCED_IMAGE_SEQUENCE;

    /// A new item, with the set of that index of its own if there is one.
    fn new_item(own: Option<usize>) -> Dataset<'static> {
        let mut item = Dataset::new();
        if let Some(index) = own {
            item.insert(Stored::Bytes(index).element(tags::SPECIFIC_CHARACTER_SET));
        }
        item
    }

    impl Change {
        /// Makes the change; one that is refused changes nothing.
        fn apply(&self, set: &mut Dataset<'static>) {
            match self {
                Self::Insert(tag, stored) => {
                    set.insert(stored.element(*tag));
                }
                Self::InsertAsRead(tag, stored) => {
                    set.insert_as_read(stored.element(*tag));
                }
                Self::Remove(tag) => {
                    set.remove(*tag);
                }
                Self::SetCharacterSet(index) => {
                    let charset = SpecificCharacterSet::from_value(CHARACTER_SETS[*index]);
                    let _ = set.set_character_set(charset);
                }
                Self::PushItem(own) => {
                    let _ = set.push_item(SEQUENCE, new_item(*own));
                }
                Self::ReplaceItem(own) => {
                    let _ = set.replace_item(SEQUENCE, 0, new_item(*own));
                }
                Self::RemoveItem => {
                    let _ = set.remove_item(SEQUENCE, 0);
                }
                Self::LoadDeferred => *set = set.load_deferred(&mut source()).unwrap(),
                Self::IntoOwned => *set = std::mem::take(set).into_owned(),
                Self::Clone => *set = set.clone(),
            }
        }
    }

    /// Asserts that `set` and the items in it know the character set that interpreting their
    /// (0008,0005) afresh gives, or without value bytes there the inherited one.
    fn assert_character_sets_in_step(set: &Dataset<'_>) {
        let fresh = set
            .get(tags::SPECIFIC_CHARACTER_SET)
            .and_then(DataElement::value_bytes)
            .map_or(
                set.inherited_character_set,
                SpecificCharacterSet::from_value,
            );
        assert_eq!(set.character_set(), fresh, "{set:?}");
        for item in set.iter().filter_map(DataElement::items).flatten() {
            assert_character_sets_in_step(item);
        }
    }

    #[test]
    fn the_character_set_follows_each_change_of_its_element() {
        // Covers: REQ-OBJ-0007, REQ-PARSE-0006
        const CHARSET: Tag = tags::SPECIFIC_CHARACTER_SET;
        let (latin1, utf8) = (
            SpecificCharacterSet::IsoIr100,
            SpecificCharacterSet::IsoIr192,
        );
        let inherited = SpecificCharacterSet::IsoIr144;
        let steps = [
            (Change::Insert(CHARSET, Stored::Bytes(0)), latin1),
            (Change::InsertAsRead(CHARSET, Stored::Bytes(1)), utf8),
            (
                Change::InsertAsRead(CHARSET, Stored::Sequence(0)),
                inherited,
            ),
            (Change::SetCharacterSet(0), latin1),
            (Change::Clone, latin1),
            (Change::IntoOwned, latin1),
            (
                Change::InsertAsRead(CHARSET, Stored::Deferred(1)),
                inherited,
            ),
            (Change::Clone, inherited),
            (Change::LoadDeferred, utf8),
            (Change::LoadDeferred, utf8),
            (Change::Remove(tags::PATIENT_ID), utf8),
            (Change::Remove(CHARSET), inherited),
        ];
        let mut set = Dataset::inheriting(inherited);
        for (step, expected) in steps {
            step.apply(&mut set);
            assert_eq!(set.character_set(), expected, "{step:?}");
            assert_character_sets_in_step(&set);
        }
    }

    fn any_stored() -> impl Strategy<Value = Stored> {
        (0..CHARACTER_SETS.len(), 0..3).prop_map(|(index, kind)| match kind {
            0 => Stored::Bytes(index),
            1 => Stored::Deferred(index),
            _ => Stored::Sequence(index),
        })
    }

    fn any_change() -> impl Strategy<Value = Change> {
        let tag = || {
            prop_oneof![
                3 => Just(tags::SPECIFIC_CHARACTER_SET),
                1 => Just(SEQUENCE),
                1 => Just(tags::PATIENT_ID),
            ]
        };
        let own = || proptest::option::of(0..CHARACTER_SETS.len());
        prop_oneof![
            3 => (tag(), any_stored()).prop_map(|(tag, stored)| Change::Insert(tag, stored)),
            3 => (tag(), any_stored()).prop_map(|(tag, stored)| Change::InsertAsRead(tag, stored)),
            2 => tag().prop_map(Change::Remove),
            2 => (0..CHARACTER_SETS.len()).prop_map(Change::SetCharacterSet),
            2 => own().prop_map(Change::PushItem),
            1 => own().prop_map(Change::ReplaceItem),
            1 => Just(Change::RemoveItem),
            2 => Just(Change::LoadDeferred),
            1 => Just(Change::IntoOwned),
            1 => Just(Change::Clone),
        ]
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 8))]

        /// Whatever is done to a data set, or to an item in it, what it keeps of its (0008,0005)
        /// is what the element says.
        #[test]
        fn the_character_set_is_the_one_its_element_declares_after_any_changes(
            changes in proptest::collection::vec((any_change(), any::<bool>()), 1..24),
        ) {
            // Covers: REQ-OBJ-0007, REQ-PARSE-0006
            let mut set = Dataset::inheriting(SpecificCharacterSet::IsoIr144);
            for (change, in_item) in changes {
                match set.item_mut(SEQUENCE, 0) {
                    Some(item) if in_item => change.apply(item),
                    _ => change.apply(&mut set),
                }
                assert_character_sets_in_step(&set);
            }
        }
    }
}
