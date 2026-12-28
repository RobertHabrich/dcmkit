//! Editing a data set: elements and items, and the typed setters (REQ-OBJ-0011).
//!
//! An edit keeps two things about the data set true that its elements alone do not: every item
//! inherits the character set of the data set that holds it, and no Group Length (gggg,0000) read
//! from a stream states the size of a group that changed.

use std::collections::btree_map::Entry;

use crate::core::{Tag, Vr};
use crate::dictionary::tags::SPECIFIC_CHARACTER_SET;

use super::Dataset;
use crate::object::charset::SpecificCharacterSet;
use crate::object::date_time::{Date, DateTime, Time};
use crate::object::element::{DataElement, Value};
use crate::object::encode::{NumericValue, SetError, TEXT_VRS, dictionary_vr};
use crate::object::number::format_decimal_string;
use crate::object::person_name::PersonName;
use crate::object::text::TextError;

/// What the sequence setters encode.
const SEQUENCE: &[Vr] = &[Vr::Sq];

/// # Editing
///
/// [`insert`](Self::insert) stores an element as it is; [`DataElement::bytes`] and the like make
/// it. The rest validate and account for the edit. The typed setters take the VR from the
/// dictionary, the first of the entry's VRs in the standard's order that the setter can encode
/// (`set_u16s` gives US on a `US or SS` element, and `set_i16s` SS), whatever VR an element they
/// replace had. For a private tag, or another VR, make the element with
/// [`DataElement::from_strs`], [`from_numbers`](DataElement::from_numbers) or
/// [`from_tags`](DataElement::from_tags) and insert it.
///
/// A setter stores an owned value next to values that still borrow from the buffer, `'a`
/// unchanged, and replaces a value left unread without touching its source; the ranges of other
/// values stay valid, and [`load_deferred`](Self::load_deferred) gives the edited data set.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::{Dataset, Date, SetError};
///
/// let mut set = Dataset::new();
/// set.set_character_set(dcmkit::object::SpecificCharacterSet::IsoIr100)?;
/// set.set_str(tags::PATIENT_NAME, "Müller^Hans")?;
/// set.set_date(tags::STUDY_DATE, Date::new(2026, 11, 4).unwrap())?;
/// set.set_u16s(tags::ROWS, &[512])?;
/// set.push_item(tags::REFERENCED_SERIES_SEQUENCE, Dataset::new())?
///     .set_uid(tags::SERIES_INSTANCE_UID, "1.2.3")?;
///
/// let name = set.get(tags::PATIENT_NAME).unwrap();
/// assert_eq!(name.value_bytes(), Some(&b"M\xFCller^Hans "[..]), "encoded, and padded");
/// assert!(matches!(set.set_str(tags::STUDY_DATE, "tomorrow"), Err(SetError::InvalidValue { .. })));
/// assert!(matches!(set.set_u16s(tags::PATIENT_NAME, &[1]), Err(SetError::VrMismatch { .. })));
/// # Ok::<(), SetError>(())
/// ```
///
/// Typed setters refuse what is not a conformant value. Test data that must not conform is built
/// with the raw path, which validates nothing, and which the writer carries as it is:
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::{DataElement, Dataset};
///
/// let mut set = Dataset::new();
/// assert!(set.set_str(tags::STUDY_DATE, "not a date").is_err());
/// set.insert(DataElement::bytes(tags::STUDY_DATE, Vr::Da, &b"not a date"[..]));
/// assert!(set.get(tags::STUDY_DATE).unwrap().dates().is_err());
/// ```
impl<'a> Dataset<'a> {
    /// Removes the element with `tag`, returning it, and with it the Group Length (gggg,0000) of
    /// its group, since that no longer holds (see [`set_str`](Self::set_str)). Removing Specific
    /// Character Set (0008,0005) takes the items back to the set this data set inherits.
    pub fn remove(&mut self, tag: Tag) -> Option<DataElement<'a>> {
        let removed = self.elements.remove(&tag)?;
        self.forget_group_length(tag);
        if tag == SPECIFIC_CHARACTER_SET {
            self.own_character_set = None;
            self.sync_items();
        }
        Some(removed)
    }

    /// Returns item number `index` (zero-based) of the sequence element `tag`, to edit, if the
    /// element is present, is a sequence (VR SQ, or UN read as one per PS3.5 §6.2.2, which keeps
    /// its VR), and has that many items.
    ///
    /// The item's edits change the size of the enclosing group, so this removes that group's
    /// Group Length (gggg,0000) whether anything is then edited or not. The length forms the
    /// sequence and item were read with stay, and the writer computes defined lengths.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::Dataset;
    ///
    /// let mut set = Dataset::new();
    /// set.push_item(tags::REFERENCED_IMAGE_SEQUENCE, Dataset::new())?;
    /// set.item_mut(tags::REFERENCED_IMAGE_SEQUENCE, 0)
    ///     .expect("just pushed")
    ///     .set_uid(tags::REFERENCED_SOP_INSTANCE_UID, "1.2.3")?;
    /// assert!(set.item_mut(tags::REFERENCED_IMAGE_SEQUENCE, 1).is_none());
    /// # Ok::<(), dcmkit::object::SetError>(())
    /// ```
    pub fn item_mut(&mut self, tag: Tag, index: usize) -> Option<&mut Dataset<'a>> {
        self.item(tag, index)?;
        self.forget_group_length(tag);
        match &mut self.elements.get_mut(&tag)?.value {
            Value::Sequence(items) => items.get_mut(index),
            _ => None,
        }
    }

    /// Returns the nested item reached by following `path`, to edit: each step
    /// `(sequence_tag, item_index)` descends as [`item_mut`](Self::item_mut) does, removing the
    /// Group Length of each group descended through. An empty `path` is this data set. A path that
    /// leads nowhere changes nothing.
    ///
    /// There is no `get_mut` returning a `&mut DataElement`: the element's public `tag` field is
    /// the key it is stored under, and writing to it would break the order everything relies on.
    /// To change an element, set or [`insert`](Self::insert) it; to go deeper, use this.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags::{
    ///     PATIENT_ID, REFERENCED_INSTANCE_SEQUENCE, REFERENCED_SERIES_SEQUENCE,
    /// };
    /// use dcmkit::object::{Dataset, TagPath};
    ///
    /// let mut set = Dataset::new();
    /// set.push_item(REFERENCED_SERIES_SEQUENCE, Dataset::new())?
    ///     .push_item(REFERENCED_INSTANCE_SEQUENCE, Dataset::new())?;
    ///
    /// let path = [(REFERENCED_SERIES_SEQUENCE, 0), (REFERENCED_INSTANCE_SEQUENCE, 0)];
    /// set.path_mut(&path).expect("there").set_str(PATIENT_ID, "1234")?;
    /// assert!(set.get_path(&TagPath::from_element_path(&path, PATIENT_ID)).is_some());
    /// # Ok::<(), dcmkit::object::SetError>(())
    /// ```
    pub fn path_mut(&mut self, path: &[(Tag, usize)]) -> Option<&mut Dataset<'a>> {
        path.iter()
            .try_fold(&*self, |set, &(sequence, index)| set.item(sequence, index))?;
        path.iter().try_fold(self, |set, &(sequence, index)| {
            set.item_mut(sequence, index)
        })
    }

    /// Appends `item` to the sequence element `tag`, returning it, to go on editing. The sequence
    /// is created if absent and the dictionary says the tag is one; it may also be a UN sequence
    /// read per PS3.5 §6.2.2, which keeps its VR.
    ///
    /// The item now inherits this data set's character set (PS3.3 §C.12.1.1.2), and the group's
    /// Group Length (gggg,0000) goes. What it already holds is not transcoded: set text on the
    /// item returned, not before.
    ///
    /// # Errors
    /// [`SetError::NotASequence`] if the element is present with another value, and for an absent
    /// one [`SetError::NoDictionaryVr`] or [`SetError::VrMismatch`].
    pub fn push_item(&mut self, tag: Tag, item: Dataset<'a>) -> Result<&mut Dataset<'a>, SetError> {
        let index = self.item_count(tag)?;
        self.insert_item(tag, index, item)
    }

    /// Inserts `item` before item number `index` of the sequence element `tag`, or after the last
    /// if `index` is their number, returning it; otherwise as [`push_item`](Self::push_item).
    ///
    /// # Errors
    /// Those of [`push_item`](Self::push_item), and [`SetError::ItemOutOfRange`] if `index` is
    /// beyond the end. An absent sequence has no items.
    pub fn insert_item(
        &mut self,
        tag: Tag,
        index: usize,
        mut item: Dataset<'a>,
    ) -> Result<&mut Dataset<'a>, SetError> {
        let len = self.item_count(tag)?;
        if index > len {
            return Err(SetError::ItemOutOfRange { tag, index, len });
        }
        if let Entry::Vacant(vacant) = self.elements.entry(tag) {
            dictionary_vr(tag, SEQUENCE)?;
            vacant.insert(DataElement::sequence(tag, Vec::new()));
        }
        item.inherit(self.character_set());
        self.forget_group_length(tag);
        let items = self.items_mut(tag)?;
        items.insert(index, item);
        items
            .get_mut(index)
            .ok_or(SetError::ItemOutOfRange { tag, index, len })
    }

    /// Replaces item number `index` of the sequence element `tag` with `item`, returning the one
    /// replaced. The item now inherits this data set's character set, and the group's Group
    /// Length (gggg,0000) goes.
    ///
    /// # Errors
    /// [`SetError::NotASequence`] if the element is present with another value, and
    /// [`SetError::ItemOutOfRange`] if it has no such item. An absent sequence has no items.
    pub fn replace_item(
        &mut self,
        tag: Tag,
        index: usize,
        mut item: Dataset<'a>,
    ) -> Result<Dataset<'a>, SetError> {
        let len = self.item_count(tag)?;
        if index >= len {
            return Err(SetError::ItemOutOfRange { tag, index, len });
        }
        item.inherit(self.character_set());
        self.forget_group_length(tag);
        let items = self.items_mut(tag)?;
        Ok(std::mem::replace(&mut items[index], item))
    }

    /// Removes item number `index` of the sequence element `tag`, returning it; a sequence left
    /// without items stays, empty. The group's Group Length (gggg,0000) goes.
    ///
    /// # Errors
    /// As [`replace_item`](Self::replace_item).
    pub fn remove_item(&mut self, tag: Tag, index: usize) -> Result<Dataset<'a>, SetError> {
        let len = self.item_count(tag)?;
        if index >= len {
            return Err(SetError::ItemOutOfRange { tag, index, len });
        }
        self.forget_group_length(tag);
        Ok(self.items_mut(tag)?.remove(index))
    }

    /// Sets the element `tag`, of a character-string VR in the dictionary, to one value; see
    /// [`set_strs`](Self::set_strs), whose rules are these.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::Dataset;
    ///
    /// let mut set = Dataset::new();
    /// set.set_str(tags::PATIENT_ID, "1234")?;
    /// set.set_str(tags::STUDY_DATE, "")?; // a Type 2 element: present, empty
    /// assert_eq!(set.get(tags::STUDY_DATE).unwrap().value_len(), 0);
    /// assert!(set.set_str(tags::PATIENT_ID, "a\\b").is_err(), "two values: use set_strs");
    /// # Ok::<(), dcmkit::object::SetError>(())
    /// ```
    pub fn set_str(&mut self, tag: Tag, value: &str) -> Result<(), SetError> {
        self.set_strs(tag, &[value])
    }

    /// Sets the element `tag`, of a character-string VR in the dictionary, to `values`: encoded
    /// under this data set's [`character_set`](Self::character_set) if the VR is one Specific
    /// Character Set applies to (LO, LT, PN, SH, ST, UC, UT), delimited by `\`, and padded to even
    /// length, as [`Vr::padding`] says.
    ///
    /// Nothing is truncated, replaced or repaired. Each value is refused, unless it is:
    /// - no longer than the VR's Length of Value ([`Vr::value_length`]): counted in characters
    ///   where that is the unit, per component group for PN;
    /// - free of `\` in a [delimited](Vr::is_backslash_delimited) VR, on the encoded bytes too,
    ///   since `¥` under `ISO_IR 13` is that byte;
    /// - free of control characters, but for TAB, LF, FF and CR in LT, ST and UT, and within the
    ///   VR's repertoire: ASCII for AE, UR and the like, upper case, digits, space and underscore
    ///   for CS;
    /// - well-formed where the VR has a form: AS, DA, DS, DT, IS, PN, TM, UI; UR holds no spaces
    ///   but for trailing ones.
    ///
    /// Value multiplicity is not validated: an IOD may narrow the dictionary's, and which applies
    /// is not known here. LT, ST, UR and UT hold one value whatever is asked, since they have no
    /// delimiter (PS3.5 §6.4).
    ///
    /// No values, or values that are all empty, give a zero-length value, which is what a Type 2
    /// element needs; that takes no character set. An empty value among others stays, as
    /// [`split_values`](crate::object::split_values) reads it, in a VR with a form too:
    /// [`strings`](DataElement::strings) reads it back empty, and a typed accessor such as
    /// [`decimals`](DataElement::decimals) reports it as
    /// [`ValueError::Parse`](crate::object::ValueError).
    ///
    /// A value of only spaces is refused for AE, AS, DA, DS, DT, IS, TM and UI. In any other VR it
    /// is stored as given: a field that is not empty and reads as no values.
    ///
    /// Padding is not significant: trailing spaces do not survive setting and getting again.
    ///
    /// The Group Length (gggg,0000) of the element's group, if the data set has one, goes: the
    /// writer carries a read one over as it is, and the size has changed. So do all setters.
    ///
    /// # Errors
    /// - [`SetError::NoDictionaryVr`] and [`SetError::VrMismatch`] for the tag.
    /// - [`SetError::InvalidValue`], [`SetError::ValueTooLong`] for a value, as above.
    /// - [`SetError::Unencodable`] for a character the character set does not have; under a
    ///   single `ISO 2022 IR …` term, one value 1's sets do not have without an escape sequence,
    ///   since a single value allows no Code Extension (PS3.5 §6.1.2.5.4).
    /// - [`SetError::UnsupportedCharacterSet`] if that is one this library cannot encode.
    /// - [`SetError::Deferred`] if (0008,0005) was left unread.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{Dataset, SetError};
    ///
    /// let mut set = Dataset::new();
    /// set.set_strs(tags::IMAGE_TYPE, &["ORIGINAL", "PRIMARY"])?;
    /// assert_eq!(set.get(tags::IMAGE_TYPE).unwrap().value_bytes(), Some(&b"ORIGINAL\\PRIMARY"[..]));
    /// assert!(matches!(
    ///     set.set_strs(tags::IMAGE_TYPE, &["original"]),
    ///     Err(SetError::InvalidValue { .. })
    /// ));
    /// assert_eq!(
    ///     set.set_str(tags::PATIENT_ID, "Müller"),
    ///     Err(SetError::Unencodable { index: 0, offset: 1 }),
    ///     "the default repertoire is ASCII"
    /// );
    /// # Ok::<(), SetError>(())
    /// ```
    pub fn set_strs<S: AsRef<str>>(&mut self, tag: Tag, values: &[S]) -> Result<(), SetError> {
        self.set_text(tag, TEXT_VRS, values)
    }

    /// Sets the element `tag`, of VR US or OW in the dictionary, to `values`; an empty slice gives
    /// a zero-length value. On a `US or SS` or `OB or OW` element the VR is US or OW.
    ///
    /// # Errors
    /// [`SetError::NoDictionaryVr`] and [`SetError::VrMismatch`] for the tag.
    pub fn set_u16s(&mut self, tag: Tag, values: &[u16]) -> Result<(), SetError> {
        self.set_numbers(tag, values)
    }

    /// Sets the element `tag`, of VR SS in the dictionary, to `values`; see
    /// [`set_u16s`](Self::set_u16s). On a `US or SS` element the VR is SS.
    ///
    /// Implicit VR carries no VR: a reader gives a `US or SS` element in it the one the data set
    /// selects, which is SS where Pixel Representation (0028,0103) is 1, a few attributes aside
    /// ([`read_file`](crate::parser::read_file)). So set that too, or -1 reads back as US, 65535.
    ///
    /// # Errors
    /// As [`set_u16s`](Self::set_u16s).
    pub fn set_i16s(&mut self, tag: Tag, values: &[i16]) -> Result<(), SetError> {
        self.set_numbers(tag, values)
    }

    /// Sets the element `tag`, of VR UL or OL in the dictionary, to `values`; see
    /// [`set_u16s`](Self::set_u16s).
    ///
    /// # Errors
    /// As [`set_u16s`](Self::set_u16s).
    pub fn set_u32s(&mut self, tag: Tag, values: &[u32]) -> Result<(), SetError> {
        self.set_numbers(tag, values)
    }

    /// Sets the element `tag`, of VR SL in the dictionary, to `values`; see
    /// [`set_u16s`](Self::set_u16s).
    ///
    /// # Errors
    /// As [`set_u16s`](Self::set_u16s).
    pub fn set_i32s(&mut self, tag: Tag, values: &[i32]) -> Result<(), SetError> {
        self.set_numbers(tag, values)
    }

    /// Sets the element `tag`, of VR UV or OV in the dictionary, to `values`; see
    /// [`set_u16s`](Self::set_u16s).
    ///
    /// # Errors
    /// As [`set_u16s`](Self::set_u16s).
    pub fn set_u64s(&mut self, tag: Tag, values: &[u64]) -> Result<(), SetError> {
        self.set_numbers(tag, values)
    }

    /// Sets the element `tag`, of VR SV in the dictionary, to `values`; see
    /// [`set_u16s`](Self::set_u16s).
    ///
    /// # Errors
    /// As [`set_u16s`](Self::set_u16s).
    pub fn set_i64s(&mut self, tag: Tag, values: &[i64]) -> Result<(), SetError> {
        self.set_numbers(tag, values)
    }

    /// Sets the element `tag`, of VR FL or OF in the dictionary, to `values`; see
    /// [`set_u16s`](Self::set_u16s). Every bit pattern is a value, NaN and infinities too.
    ///
    /// # Errors
    /// As [`set_u16s`](Self::set_u16s).
    pub fn set_f32s(&mut self, tag: Tag, values: &[f32]) -> Result<(), SetError> {
        self.set_numbers(tag, values)
    }

    /// Sets the element `tag`, of VR FD or OD in the dictionary, to `values`; see
    /// [`set_u16s`](Self::set_u16s). Every bit pattern is a value, NaN and infinities too.
    ///
    /// # Errors
    /// As [`set_u16s`](Self::set_u16s).
    pub fn set_f64s(&mut self, tag: Tag, values: &[f64]) -> Result<(), SetError> {
        self.set_numbers(tag, values)
    }

    /// Sets the element `tag`, of VR AT in the dictionary, to `values`.
    ///
    /// # Errors
    /// As [`set_u16s`](Self::set_u16s).
    pub fn set_tags(&mut self, tag: Tag, values: &[Tag]) -> Result<(), SetError> {
        let vr = dictionary_vr(tag, &[Vr::At])?;
        self.store(DataElement::from_tags(tag, vr, values)?);
        Ok(())
    }

    /// Sets the element `tag`, of VR DS in the dictionary, to `values`, each in the closest form
    /// a DS holds in its 16 characters ([`format_decimal_string`]): a value may read back rounded.
    ///
    /// # Errors
    /// [`SetError::NoDictionaryVr`] and [`SetError::VrMismatch`] for the tag, and
    /// [`SetError::InvalidValue`] with [`TextError::OutOfRange`] for a value that is not finite.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{Dataset, SetError};
    ///
    /// let mut set = Dataset::new();
    /// set.set_decimals(tags::PIXEL_SPACING, &[0.5, 0.25])?;
    /// assert_eq!(set.get(tags::PIXEL_SPACING).unwrap().decimals(), Ok(vec![0.5, 0.25]));
    /// assert!(set.set_decimals(tags::PIXEL_SPACING, &[f64::NAN]).is_err());
    /// # Ok::<(), SetError>(())
    /// ```
    pub fn set_decimals(&mut self, tag: Tag, values: &[f64]) -> Result<(), SetError> {
        let vr = dictionary_vr(tag, &[Vr::Ds])?;
        let values = values
            .iter()
            .enumerate()
            .map(|(index, &value)| {
                format_decimal_string(value).ok_or(SetError::InvalidValue {
                    index,
                    vr,
                    source: TextError::OutOfRange,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.set_text(tag, &[Vr::Ds], &values)
    }

    /// Sets the element `tag`, of VR IS in the dictionary, to `values`.
    ///
    /// # Errors
    /// [`SetError::NoDictionaryVr`] and [`SetError::VrMismatch`] for the tag.
    pub fn set_integers(&mut self, tag: Tag, values: &[i32]) -> Result<(), SetError> {
        self.set_shown(tag, &[Vr::Is], values)
    }

    /// Sets the element `tag`, of VR DA in the dictionary, to `date`.
    ///
    /// # Errors
    /// [`SetError::NoDictionaryVr`] and [`SetError::VrMismatch`] for the tag.
    pub fn set_date(&mut self, tag: Tag, date: Date) -> Result<(), SetError> {
        self.set_dates(tag, &[date])
    }

    /// Sets the element `tag`, of VR DA in the dictionary, to `values`.
    ///
    /// # Errors
    /// As [`set_date`](Self::set_date).
    pub fn set_dates(&mut self, tag: Tag, values: &[Date]) -> Result<(), SetError> {
        self.set_shown(tag, &[Vr::Da], values)
    }

    /// Sets the element `tag`, of VR TM in the dictionary, to `time`, with the precision it has.
    ///
    /// # Errors
    /// As [`set_date`](Self::set_date).
    pub fn set_time(&mut self, tag: Tag, time: Time) -> Result<(), SetError> {
        self.set_times(tag, &[time])
    }

    /// Sets the element `tag`, of VR TM in the dictionary, to `values`.
    ///
    /// # Errors
    /// As [`set_date`](Self::set_date).
    pub fn set_times(&mut self, tag: Tag, values: &[Time]) -> Result<(), SetError> {
        self.set_shown(tag, &[Vr::Tm], values)
    }

    /// Sets the element `tag`, of VR DT in the dictionary, to `date_time`, with the precision it
    /// has.
    ///
    /// # Errors
    /// As [`set_date`](Self::set_date).
    pub fn set_date_time(&mut self, tag: Tag, date_time: DateTime) -> Result<(), SetError> {
        self.set_date_times(tag, &[date_time])
    }

    /// Sets the element `tag`, of VR DT in the dictionary, to `values`.
    ///
    /// # Errors
    /// As [`set_date`](Self::set_date).
    pub fn set_date_times(&mut self, tag: Tag, values: &[DateTime]) -> Result<(), SetError> {
        self.set_shown(tag, &[Vr::Dt], values)
    }

    /// Sets the element `tag`, of VR PN in the dictionary, to `name`, encoded under this data
    /// set's [`character_set`](Self::character_set). A [`PersonName`] may hold what no PN value
    /// can, such as a backslash or a group of 65 characters, which is refused.
    ///
    /// # Errors
    /// As [`set_strs`](Self::set_strs).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{Dataset, PersonName};
    ///
    /// let mut set = Dataset::new();
    /// set.set_pn(tags::PATIENT_NAME, &PersonName::parse("Doe^John")?)?;
    /// let names = set.get(tags::PATIENT_NAME).unwrap().person_names()?;
    /// assert_eq!(names[0].alphabetic().given(), "John");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_pn(&mut self, tag: Tag, name: &PersonName<'_>) -> Result<(), SetError> {
        self.set_shown(tag, &[Vr::Pn], std::slice::from_ref(name))
    }

    /// Sets the element `tag`, of VR PN in the dictionary, to `values`; see
    /// [`set_pn`](Self::set_pn).
    ///
    /// # Errors
    /// As [`set_strs`](Self::set_strs).
    pub fn set_pns(&mut self, tag: Tag, values: &[PersonName<'_>]) -> Result<(), SetError> {
        self.set_shown(tag, &[Vr::Pn], values)
    }

    /// Sets the element `tag`, of VR UI in the dictionary, to `uid`, checked against PS3.5 §9.1 and
    /// padded with NUL.
    ///
    /// # Errors
    /// As [`set_strs`](Self::set_strs).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::{tags, uids};
    /// use dcmkit::object::Dataset;
    ///
    /// let mut set = Dataset::new();
    /// set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
    /// assert_eq!(set.get(tags::SOP_CLASS_UID).unwrap().strings()?, [uids::CT_IMAGE_STORAGE]);
    /// assert!(set.set_uid(tags::SOP_INSTANCE_UID, "1.02").is_err(), "a leading zero");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_uid(&mut self, tag: Tag, uid: &str) -> Result<(), SetError> {
        self.set_uids(tag, &[uid])
    }

    /// Sets the element `tag`, of VR UI in the dictionary, to `values`; see
    /// [`set_uid`](Self::set_uid).
    ///
    /// # Errors
    /// As [`set_strs`](Self::set_strs).
    pub fn set_uids<S: AsRef<str>>(&mut self, tag: Tag, values: &[S]) -> Result<(), SetError> {
        self.set_text(tag, &[Vr::Ui], values)
    }

    /// Sets the element `tag`, of VR SQ in the dictionary, to a new sequence of `items`, each of
    /// which now inherits this data set's character set; what they hold is not transcoded. An
    /// item made with [`new`](Self::new) takes text in the default repertoire only, unless it is
    /// given a Specific Character Set of its own
    /// ([`set_character_set`](Self::set_character_set)): add an item that needs more with
    /// [`push_item`](Self::push_item), and set its text on the item that returns. Neither the
    /// sequence nor these items record a length form, whatever they were read with: the writer's
    /// options decide. Nor do the items keep the [offset](Self::item_offset) they were read at.
    ///
    /// # Errors
    /// [`SetError::NoDictionaryVr`] and [`SetError::VrMismatch`] for the tag.
    pub fn set_sequence(&mut self, tag: Tag, mut items: Vec<Dataset<'a>>) -> Result<(), SetError> {
        let vr = dictionary_vr(tag, SEQUENCE)?;
        for item in &mut items {
            item.item_length = None;
            item.item_offset = None;
        }
        self.store(DataElement::new(tag, vr, Value::Sequence(items)));
        Ok(())
    }

    /// Sets Specific Character Set (0008,0005) to `charset`, and with it what later setters encode
    /// in and what this data set's items inherit (PS3.3 §C.12.1.1.2).
    ///
    /// This **never transcodes**: the values already here keep their bytes, and now read under the
    /// new set. Set the character set first. [`DatasetBuilder`](crate::object::DatasetBuilder)
    /// fixes it at construction for this reason.
    ///
    /// [`SpecificCharacterSet::Default`] removes the element, as absent means the default
    /// repertoire; in an item that inherits another set, it leaves the element empty instead,
    /// which means the same and does not inherit.
    ///
    /// # Errors
    /// [`SetError::UnsupportedCharacterSet`] for [`SpecificCharacterSet::Unsupported`], which has
    /// no term to write. [`SpecificCharacterSet::CodeExtensions`] writes its
    /// [terms](crate::object::CodeExtensions::terms), value 1 first.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{Dataset, SpecificCharacterSet};
    ///
    /// let mut set = Dataset::new();
    /// set.set_character_set(SpecificCharacterSet::IsoIr192)?;
    /// let item = set.push_item(tags::REFERENCED_IMAGE_SEQUENCE, Dataset::new())?;
    /// assert_eq!(item.character_set(), SpecificCharacterSet::IsoIr192);
    /// item.set_str(tags::PATIENT_ID, "山田")?;
    ///
    /// set.set_character_set(SpecificCharacterSet::IsoIr100)?;
    /// let item = set.item(tags::REFERENCED_IMAGE_SEQUENCE, 0).unwrap();
    /// assert_eq!(item.character_set(), SpecificCharacterSet::IsoIr100);
    /// assert_eq!(
    ///     item.get(tags::PATIENT_ID).unwrap().value_bytes(),
    ///     Some("山田".as_bytes()),
    ///     "still the UTF-8 bytes"
    /// );
    /// # Ok::<(), dcmkit::object::SetError>(())
    /// ```
    pub fn set_character_set(&mut self, charset: SpecificCharacterSet) -> Result<(), SetError> {
        if !charset.is_supported() {
            return Err(SetError::UnsupportedCharacterSet);
        }
        if let SpecificCharacterSet::CodeExtensions(extensions) = charset {
            let terms: Vec<&str> = extensions.terms().collect();
            return self.set_strs(SPECIFIC_CHARACTER_SET, &terms);
        }
        match charset.term() {
            Some(term) => self.set_str(SPECIFIC_CHARACTER_SET, term),
            None if self.inherited_character_set == SpecificCharacterSet::Default => {
                self.remove(SPECIFIC_CHARACTER_SET);
                self.sync_items();
                Ok(())
            }
            None => self.set_str(SPECIFIC_CHARACTER_SET, ""),
        }
    }

    /// Sets the element `tag` to `values`, shown as their text.
    fn set_shown<T: ToString>(
        &mut self,
        tag: Tag,
        encodes: &'static [Vr],
        values: &[T],
    ) -> Result<(), SetError> {
        let values: Vec<String> = values.iter().map(ToString::to_string).collect();
        self.set_text(tag, encodes, &values)
    }

    /// Sets the element `tag`, whose dictionary VR is to be one of `encodes`, to text.
    fn set_text<S: AsRef<str>>(
        &mut self,
        tag: Tag,
        encodes: &'static [Vr],
        values: &[S],
    ) -> Result<(), SetError> {
        let vr = dictionary_vr(tag, encodes)?;
        // Only a charset-sensitive value needs to know the set, for what is unread or unsupported,
        // and an empty field has no value to encode.
        let has_text = values.iter().any(|value| !value.as_ref().is_empty());
        let charset = if vr.uses_specific_character_set() && has_text {
            if self
                .get(SPECIFIC_CHARACTER_SET)
                .is_some_and(DataElement::is_deferred)
            {
                return Err(SetError::Deferred);
            }
            self.character_set()
        } else {
            SpecificCharacterSet::Default
        };
        self.store(DataElement::from_strs(tag, vr, charset, values)?);
        Ok(())
    }

    /// Sets the element `tag`, whose dictionary VR is to be one that holds `T`, to `values`.
    fn set_numbers<T: NumericValue>(&mut self, tag: Tag, values: &[T]) -> Result<(), SetError> {
        let vr = dictionary_vr(tag, T::VRS)?;
        self.store(DataElement::from_numbers(tag, vr, values)?);
        Ok(())
    }

    /// Stores what a setter made, in place of what was there.
    fn store(&mut self, element: DataElement<'a>) {
        self.forget_group_length(element.tag);
        self.insert(element);
    }

    /// Removes the Group Length (gggg,0000) of `tag`'s group, as an edit makes it wrong, unless
    /// `tag` is that element. The writer would carry it over verbatim.
    fn forget_group_length(&mut self, tag: Tag) {
        if !tag.is_group_length() {
            self.elements.remove(&Tag::new(tag.group, 0));
        }
    }

    /// The number of items of the sequence element `tag`: none if absent.
    fn item_count(&self, tag: Tag) -> Result<usize, SetError> {
        match self.get(tag) {
            None => Ok(0),
            Some(element) => element
                .items()
                .map(<[_]>::len)
                .ok_or(SetError::NotASequence { tag }),
        }
    }

    /// The items of the sequence element `tag`.
    fn items_mut(&mut self, tag: Tag) -> Result<&mut Vec<Dataset<'a>>, SetError> {
        match self
            .elements
            .get_mut(&tag)
            .map(|element| &mut element.value)
        {
            Some(Value::Sequence(items)) => Ok(items),
            _ => Err(SetError::NotASequence { tag }),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::core::{Tag, Vr};
    use crate::dictionary::tags;
    use crate::encoding::{ByteOrder, SequenceLength};
    use crate::object::charset::SpecificCharacterSet as Cs;
    use crate::object::dataset::Dataset;
    use crate::object::date_time::{Date, DateTime, Time};
    use crate::object::deferred::{ByteRange, DeferredValue};
    use crate::object::element::{DataElement, Value};
    use crate::object::encode::{SetError, TEXT_VRS};
    use crate::object::person_name::PersonName;
    use crate::object::tag_path::TagPath;
    use crate::object::text::TextError;
    use std::borrow::Cow;
    use std::io::Cursor;

    const PRIVATE: Tag = Tag::new(0x0009, 0x1001);
    const SEQUENCE: Tag = tags::REFERENCED_IMAGE_SEQUENCE;
    const NESTED: Tag = tags::REFERENCED_INSTANCE_SEQUENCE;

    fn charset_element(term: &'static str) -> DataElement<'static> {
        DataElement::bytes(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, term.as_bytes())
    }

    /// A data set with `count` empty items in [`SEQUENCE`].
    fn with_items(count: usize) -> Dataset<'static> {
        let mut set = Dataset::new();
        let items = (0..count)
            .map(|index| {
                let mut item = Dataset::new();
                item.set_integers(tags::INSTANCE_NUMBER, &[i32::try_from(index).unwrap()])
                    .unwrap();
                item
            })
            .collect();
        set.set_sequence(SEQUENCE, items).unwrap();
        set
    }

    fn numbers(set: &Dataset<'_>) -> Vec<i32> {
        set.get(SEQUENCE)
            .and_then(DataElement::items)
            .unwrap()
            .iter()
            .map(|item| item.get(tags::INSTANCE_NUMBER).unwrap().integers().unwrap()[0])
            .collect()
    }

    fn deferred(tag: Tag, vr: Vr, offset: u64, length: u32) -> DataElement<'static> {
        DataElement::new(
            tag,
            vr,
            Value::Deferred(DeferredValue {
                range: ByteRange { offset, length },
                byte_order: ByteOrder::LittleEndian,
            }),
        )
    }

    #[test]
    fn setters_take_the_vr_from_the_dictionary() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.set_u16s(tags::SMALLEST_IMAGE_PIXEL_VALUE, &[1])
            .unwrap();
        assert_eq!(
            set.get(tags::SMALLEST_IMAGE_PIXEL_VALUE).unwrap().vr,
            Vr::Us
        );
        set.set_i16s(tags::SMALLEST_IMAGE_PIXEL_VALUE, &[-1])
            .unwrap();
        assert_eq!(
            set.get(tags::SMALLEST_IMAGE_PIXEL_VALUE).unwrap().vr,
            Vr::Ss,
            "the setter decides, among the entry's"
        );
        set.set_u16s(tags::PIXEL_DATA, &[1]).unwrap();
        assert_eq!(set.get(tags::PIXEL_DATA).unwrap().vr, Vr::Ow, "OB or OW");

        // The dictionary's, even if the element replaced had another.
        set.insert(DataElement::bytes(tags::ROWS, Vr::Un, &[0_u8, 1][..]));
        set.set_u16s(tags::ROWS, &[2]).unwrap();
        assert_eq!(set.get(tags::ROWS).unwrap().vr, Vr::Us);

        // A repeating group resolves through its pattern.
        let overlay_rows = Tag::new(0x6002, 0x0010);
        set.set_u16s(overlay_rows, &[8]).unwrap();
        assert_eq!(set.get(overlay_rows).unwrap().vr, Vr::Us);
    }

    #[test]
    fn a_tag_without_a_fitting_vr_is_refused() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        assert_eq!(
            set.set_str(PRIVATE, "x"),
            Err(SetError::NoDictionaryVr { tag: PRIVATE })
        );
        assert_eq!(
            set.set_u16s(tags::ITEM, &[1]),
            Err(SetError::NoDictionaryVr { tag: tags::ITEM }),
            "an entry with no VR"
        );
        assert_eq!(
            set.set_str(tags::ROWS, "1"),
            Err(SetError::VrMismatch {
                tag: tags::ROWS,
                vrs: &[Vr::Us],
                encodes: TEXT_VRS
            })
        );
        assert_eq!(
            set.set_i16s(tags::ROWS, &[1]),
            Err(SetError::VrMismatch {
                tag: tags::ROWS,
                vrs: &[Vr::Us],
                encodes: &[Vr::Ss]
            })
        );
        assert!(matches!(
            set.set_sequence(tags::ROWS, vec![]),
            Err(SetError::VrMismatch { .. })
        ));
        assert_eq!(
            set.set_sequence(PRIVATE, vec![]),
            Err(SetError::NoDictionaryVr { tag: PRIVATE })
        );
        assert!(set.is_empty(), "nothing was stored");
    }

    #[test]
    fn binary_setters_store_what_their_accessors_read() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.set_u16s(tags::ROWS, &[512, 1]).unwrap();
        assert_eq!(
            set.get(tags::ROWS).unwrap().as_u16s().unwrap().as_ref(),
            [512, 1]
        );
        set.set_i16s(tags::TAG_ANGLE_SECOND_AXIS, &[-2]).unwrap();
        assert_eq!(
            set.get(tags::TAG_ANGLE_SECOND_AXIS)
                .unwrap()
                .as_i16s()
                .unwrap()
                .as_ref(),
            [-2]
        );
        set.set_u32s(tags::SIMPLE_FRAME_LIST, &[7]).unwrap();
        assert_eq!(
            set.get(tags::SIMPLE_FRAME_LIST)
                .unwrap()
                .as_u32s()
                .unwrap()
                .as_ref(),
            [7]
        );
        set.set_i32s(tags::REFERENCE_PIXEL_X0, &[-7]).unwrap();
        assert_eq!(
            set.get(tags::REFERENCE_PIXEL_X0)
                .unwrap()
                .as_i32s()
                .unwrap()
                .as_ref(),
            [-7]
        );
        set.set_u64s(tags::EXTENDED_OFFSET_TABLE, &[9]).unwrap();
        assert_eq!(
            set.get(tags::EXTENDED_OFFSET_TABLE)
                .unwrap()
                .as_u64s()
                .unwrap()
                .as_ref(),
            [9]
        );
        set.set_i64s(tags::SELECTOR_SV_VALUE, &[-9]).unwrap();
        assert_eq!(
            set.get(tags::SELECTOR_SV_VALUE)
                .unwrap()
                .as_i64s()
                .unwrap()
                .as_ref(),
            [-9]
        );
        set.set_f32s(tags::SELECTOR_FL_VALUE, &[1.5]).unwrap();
        assert_eq!(
            set.get(tags::SELECTOR_FL_VALUE)
                .unwrap()
                .as_f32s()
                .unwrap()
                .as_ref(),
            [1.5]
        );
        set.set_f64s(tags::SELECTOR_FD_VALUE, &[2.5]).unwrap();
        assert_eq!(
            set.get(tags::SELECTOR_FD_VALUE)
                .unwrap()
                .as_f64s()
                .unwrap()
                .as_ref(),
            [2.5]
        );
        set.set_tags(tags::FRAME_INCREMENT_POINTER, &[tags::FRAME_TIME])
            .unwrap();
        assert_eq!(
            set.get(tags::FRAME_INCREMENT_POINTER)
                .unwrap()
                .as_tags()
                .unwrap(),
            [tags::FRAME_TIME]
        );
        set.set_decimals(tags::PIXEL_SPACING, &[0.5, 0.25]).unwrap();
        assert_eq!(
            set.get(tags::PIXEL_SPACING).unwrap().decimals(),
            Ok(vec![0.5, 0.25])
        );
        set.set_integers(tags::INSTANCE_NUMBER, &[-3]).unwrap();
        assert_eq!(
            set.get(tags::INSTANCE_NUMBER).unwrap().integers(),
            Ok(vec![-3])
        );
    }

    #[test]
    fn date_and_time_setters_store_what_their_accessors_read() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        let date = Date::new(2026, 11, 4).unwrap();
        set.set_date(tags::STUDY_DATE, date).unwrap();
        assert_eq!(set.get(tags::STUDY_DATE).unwrap().dates(), Ok(vec![date]));
        set.set_dates(tags::CALIBRATION_DATE, &[date, date])
            .unwrap();
        assert_eq!(
            set.get(tags::CALIBRATION_DATE).unwrap().dates(),
            Ok(vec![date, date])
        );
        let time: Time = "1010".parse().unwrap();
        set.set_time(tags::STUDY_TIME, time).unwrap();
        assert_eq!(set.get(tags::STUDY_TIME).unwrap().times(), Ok(vec![time]));
        set.set_times(tags::CALIBRATION_TIME, &[time]).unwrap();
        assert_eq!(
            set.get(tags::CALIBRATION_TIME).unwrap().times(),
            Ok(vec![time])
        );
        let stamp: DateTime = "20071231235960.5-0500".parse().unwrap();
        set.set_date_time(tags::ACQUISITION_DATE_TIME, stamp)
            .unwrap();
        assert_eq!(
            set.get(tags::ACQUISITION_DATE_TIME).unwrap().date_times(),
            Ok(vec![stamp])
        );
        set.set_date_times(tags::ACQUISITION_DATE_TIME, &[])
            .unwrap();
        assert_eq!(set.get(tags::ACQUISITION_DATE_TIME).unwrap().value_len(), 0);
    }

    #[test]
    fn name_uid_and_number_string_setters_store_what_their_accessors_read() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        let name = PersonName::parse("Doe^John=山田").unwrap();
        set.set_character_set(Cs::IsoIr192).unwrap();
        set.set_pn(tags::PATIENT_NAME, &name).unwrap();
        assert_eq!(
            set.get(tags::PATIENT_NAME)
                .unwrap()
                .person_names_in(Cs::IsoIr192)
                .unwrap(),
            std::slice::from_ref(&name)
        );
        set.set_pns(tags::OTHER_PATIENT_NAMES, &[name.clone(), name])
            .unwrap();
        assert_eq!(
            set.get(tags::OTHER_PATIENT_NAMES)
                .unwrap()
                .strings_in(Cs::IsoIr192)
                .unwrap()
                .len(),
            2
        );

        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3").unwrap();
        assert_eq!(
            set.get(tags::SOP_INSTANCE_UID).unwrap().value_bytes(),
            Some(&b"1.2.3\0"[..])
        );
        set.set_uids(tags::RELATED_GENERAL_SOP_CLASS_UID, &["1.2", "1.2.3"])
            .unwrap();
        assert_eq!(
            set.get(tags::RELATED_GENERAL_SOP_CLASS_UID)
                .unwrap()
                .strings()
                .unwrap(),
            ["1.2", "1.2.3"]
        );
        assert_eq!(
            set.set_uid(tags::PATIENT_NAME, "1.2"),
            Err(SetError::VrMismatch {
                tag: tags::PATIENT_NAME,
                vrs: &[Vr::Pn],
                encodes: &[Vr::Ui]
            }),
            "a typed setter encodes its own VR, where set_str would have taken it"
        );
        assert_eq!(
            set.set_decimals(tags::PIXEL_SPACING, &[1.0, f64::INFINITY]),
            Err(SetError::InvalidValue {
                index: 1,
                vr: Vr::Ds,
                source: TextError::OutOfRange
            })
        );
    }

    #[test]
    fn a_person_name_a_pn_value_cannot_hold_is_refused() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        let delimiter = PersonName::parse("a\\b").unwrap();
        assert_eq!(
            set.set_pn(tags::PATIENT_NAME, &delimiter),
            Err(SetError::InvalidValue {
                index: 0,
                vr: Vr::Pn,
                source: TextError::InvalidCharacter { offset: 1 }
            })
        );
        let long = "a".repeat(65);
        assert_eq!(
            set.set_pn(
                tags::PATIENT_NAME,
                &PersonName::parse(long.as_str()).unwrap()
            ),
            Err(SetError::ValueTooLong {
                index: 0,
                vr: Vr::Pn,
                len: 65,
                max: 64
            })
        );
    }

    #[test]
    fn strings_encode_under_the_data_sets_character_set_only_if_the_vr_takes_it() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        assert_eq!(
            set.set_str(tags::PATIENT_ID, "Mü"),
            Err(SetError::Unencodable {
                index: 0,
                offset: 1
            })
        );
        set.set_character_set(Cs::IsoIr100).unwrap();
        set.set_str(tags::PATIENT_ID, "Mü").unwrap();
        assert_eq!(
            set.get(tags::PATIENT_ID).unwrap().value_bytes(),
            Some(&b"M\xFC"[..])
        );
        assert_eq!(
            set.set_str(tags::PATIENT_ID, "山"),
            Err(SetError::Unencodable {
                index: 0,
                offset: 0
            })
        );
        assert_eq!(
            set.get(tags::PATIENT_ID).unwrap().value_bytes(),
            Some(&b"M\xFC"[..]),
            "kept"
        );

        let mut unsupported = Dataset::new();
        unsupported.insert(charset_element("ISO_IR 999"));
        assert_eq!(
            unsupported.set_str(tags::PATIENT_ID, "a"),
            Err(SetError::UnsupportedCharacterSet)
        );
        unsupported.set_uid(tags::SOP_CLASS_UID, "1.2").unwrap();
        unsupported.set_str(tags::MODALITY, "CT").unwrap();
        unsupported.set_str(tags::PATIENT_ID, "").unwrap();
    }

    #[test]
    fn a_character_set_left_unread_stops_only_the_setters_that_need_it() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.insert(deferred(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, 0, 10));
        assert_eq!(set.set_str(tags::PATIENT_ID, "a"), Err(SetError::Deferred));
        assert_eq!(
            set.set_pn(tags::PATIENT_NAME, &PersonName::parse("a").unwrap()),
            Err(SetError::Deferred)
        );
        assert!(set.get(tags::PATIENT_ID).is_none());
        set.set_str(tags::MODALITY, "CT").unwrap();
        set.set_uid(tags::SOP_CLASS_UID, "1.2").unwrap();
        assert_eq!(set.character_set(), Cs::Default, "keeps its behavior");

        // An empty field needs no character set, unread or unsupported alike.
        set.set_str(tags::PATIENT_ID, "").unwrap();
        assert_eq!(
            set.get(tags::PATIENT_ID).map(DataElement::value_len),
            Some(0)
        );
        set.set_pn(tags::PATIENT_NAME, &PersonName::default())
            .unwrap();

        set.set_character_set(Cs::IsoIr100).unwrap();
        set.set_str(tags::PATIENT_ID, "é").unwrap();
    }

    #[test]
    fn setting_the_character_set_writes_its_term_and_transcodes_nothing() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.set_character_set(Cs::IsoIr100).unwrap();
        assert_eq!(
            set.get(tags::SPECIFIC_CHARACTER_SET).unwrap().value_bytes(),
            Some(&b"ISO_IR 100"[..])
        );
        assert_eq!(
            set.set_character_set(Cs::Unsupported),
            Err(SetError::UnsupportedCharacterSet)
        );
        set.set_str(tags::PATIENT_ID, "é").unwrap();
        set.set_character_set(Cs::IsoIr144).unwrap();
        assert_eq!(
            set.get(tags::PATIENT_ID).unwrap().value_bytes(),
            Some(&b"\xE9 "[..])
        );

        set.set_character_set(Cs::Default).unwrap();
        assert!(
            set.get(tags::SPECIFIC_CHARACTER_SET).is_none(),
            "absent is the default"
        );

        // An item that inherits another set can only say so with an empty element.
        let mut item = Dataset::inheriting(Cs::IsoIr100);
        item.set_character_set(Cs::Default).unwrap();
        assert_eq!(
            item.get(tags::SPECIFIC_CHARACTER_SET)
                .map(DataElement::value_len),
            Some(0)
        );
        assert_eq!(item.character_set(), Cs::Default);
    }

    #[test]
    fn remove_returns_the_element() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.set_u16s(tags::ROWS, &[1]).unwrap();
        assert_eq!(set.remove(tags::ROWS).map(|e| e.vr), Some(Vr::Us));
        assert_eq!(set.remove(tags::ROWS), None);
        assert!(set.is_empty());
    }

    #[test]
    fn items_are_added_replaced_and_removed_in_order() {
        // Covers: REQ-OBJ-0011
        let number = |value: i32| {
            let mut item = Dataset::new();
            item.set_integers(tags::INSTANCE_NUMBER, &[value]).unwrap();
            item
        };
        let mut set = Dataset::new();
        set.push_item(SEQUENCE, number(1)).unwrap();
        assert_eq!(
            set.get(SEQUENCE).unwrap().vr,
            Vr::Sq,
            "created by the dictionary"
        );
        set.push_item(SEQUENCE, number(3)).unwrap();
        set.insert_item(SEQUENCE, 1, number(2)).unwrap();
        set.insert_item(SEQUENCE, 3, number(4)).unwrap();
        assert_eq!(numbers(&set), [1, 2, 3, 4]);

        let replaced = set.replace_item(SEQUENCE, 1, number(20)).unwrap();
        assert_eq!(
            replaced.get(tags::INSTANCE_NUMBER).unwrap().integers(),
            Ok(vec![2])
        );
        assert_eq!(numbers(&set), [1, 20, 3, 4]);
        let removed = set.remove_item(SEQUENCE, 0).unwrap();
        assert_eq!(
            removed.get(tags::INSTANCE_NUMBER).unwrap().integers(),
            Ok(vec![1])
        );
        assert_eq!(numbers(&set), [20, 3, 4]);

        // The returned item is the one in the sequence.
        set.insert_item(SEQUENCE, 1, number(0))
            .unwrap()
            .set_integers(tags::INSTANCE_NUMBER, &[10])
            .unwrap();
        assert_eq!(numbers(&set), [20, 10, 3, 4]);
    }

    #[test]
    fn item_methods_refuse_what_is_no_sequence_or_no_item() {
        // Covers: REQ-OBJ-0011
        let mut set = with_items(1);
        let out_of_range = |index, len| {
            Err::<(), _>(SetError::ItemOutOfRange {
                tag: SEQUENCE,
                index,
                len,
            })
        };
        assert_eq!(
            set.insert_item(SEQUENCE, 2, Dataset::new()).map(drop),
            out_of_range(2, 1)
        );
        assert_eq!(
            set.replace_item(SEQUENCE, 1, Dataset::new()).map(drop),
            out_of_range(1, 1)
        );
        assert_eq!(set.remove_item(SEQUENCE, 1).map(drop), out_of_range(1, 1));
        assert_eq!(numbers(&set), [0]);

        // Absent: no items, and not created by a failure.
        let mut empty = Dataset::new();
        assert_eq!(
            empty.replace_item(SEQUENCE, 0, Dataset::new()).map(drop),
            out_of_range(0, 0)
        );
        assert_eq!(empty.remove_item(SEQUENCE, 0).map(drop), out_of_range(0, 0));
        assert_eq!(
            empty.insert_item(SEQUENCE, 1, Dataset::new()).map(drop),
            out_of_range(1, 0)
        );
        assert!(empty.is_empty());
        assert_eq!(
            empty.push_item(PRIVATE, Dataset::new()).map(drop),
            Err(SetError::NoDictionaryVr { tag: PRIVATE })
        );
        assert!(matches!(
            empty.push_item(tags::ROWS, Dataset::new()).map(drop),
            Err(SetError::VrMismatch { .. })
        ));
        assert!(empty.is_empty());

        // Present and no sequence.
        let mut flat = Dataset::new();
        flat.set_u16s(tags::ROWS, &[1]).unwrap();
        let not_a_sequence = Err::<(), _>(SetError::NotASequence { tag: tags::ROWS });
        assert_eq!(
            flat.push_item(tags::ROWS, Dataset::new()).map(drop),
            not_a_sequence
        );
        assert_eq!(
            flat.insert_item(tags::ROWS, 0, Dataset::new()).map(drop),
            not_a_sequence
        );
        assert_eq!(
            flat.replace_item(tags::ROWS, 0, Dataset::new()).map(drop),
            not_a_sequence
        );
        assert_eq!(flat.remove_item(tags::ROWS, 0).map(drop), not_a_sequence);
        assert!(flat.item_mut(tags::ROWS, 0).is_none());
    }

    #[test]
    fn a_un_sequence_is_a_sequence_and_keeps_its_vr() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.insert(DataElement::new(PRIVATE, Vr::Un, Value::Sequence(vec![])));
        set.push_item(PRIVATE, Dataset::new())
            .unwrap()
            .set_u16s(tags::ROWS, &[1])
            .unwrap();
        assert!(set.item_mut(PRIVATE, 0).is_some());
        assert_eq!(set.get(PRIVATE).unwrap().vr, Vr::Un);
        assert_eq!(set.remove_item(PRIVATE, 0).unwrap().len(), 1);
        assert_eq!(set.get(PRIVATE).unwrap().vr, Vr::Un);
    }

    #[test]
    fn nested_items_are_reached_mutably() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.push_item(SEQUENCE, Dataset::new())
            .unwrap()
            .push_item(NESTED, Dataset::new())
            .unwrap();

        // An empty path is the data set itself.
        set.path_mut(&[])
            .unwrap()
            .set_u16s(tags::ROWS, &[1])
            .unwrap();
        assert!(set.get(tags::ROWS).is_some());
        let path = [(SEQUENCE, 0), (NESTED, 0)];
        set.path_mut(&path)
            .unwrap()
            .set_str(tags::PATIENT_ID, "x")
            .unwrap();
        assert!(
            set.get_path(&TagPath::from_element_path(&path, tags::PATIENT_ID))
                .is_some()
        );
        assert!(set.path_mut(&[(SEQUENCE, 1)]).is_none());
        assert!(set.path_mut(&[(SEQUENCE, 0), (NESTED, 1)]).is_none());
        assert!(set.path_mut(&[(tags::ROWS, 0)]).is_none());
    }

    #[test]
    fn items_inherit_the_set_of_what_holds_them() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.set_character_set(Cs::IsoIr100).unwrap();

        // Whichever way an item gets in.
        assert_eq!(
            set.push_item(SEQUENCE, Dataset::inheriting(Cs::IsoIr144))
                .unwrap()
                .character_set(),
            Cs::IsoIr100
        );
        assert_eq!(
            set.insert_item(SEQUENCE, 0, Dataset::new())
                .unwrap()
                .character_set(),
            Cs::IsoIr100
        );
        set.replace_item(SEQUENCE, 0, Dataset::inheriting(Cs::IsoIr192))
            .unwrap();
        assert_eq!(set.item(SEQUENCE, 0).unwrap().character_set(), Cs::IsoIr100);
        set.set_sequence(NESTED, vec![Dataset::inheriting(Cs::IsoIr192)])
            .unwrap();
        assert_eq!(set.item(NESTED, 0).unwrap().character_set(), Cs::IsoIr100);
        set.insert(DataElement::sequence(
            tags::REFERENCED_SERIES_SEQUENCE,
            vec![Dataset::new()],
        ));
        assert_eq!(
            set.item(tags::REFERENCED_SERIES_SEQUENCE, 0)
                .unwrap()
                .character_set(),
            Cs::IsoIr100
        );

        // And after the fact: raw insert, setter, removal.
        set.insert(charset_element("ISO_IR 144"));
        assert_eq!(set.item(SEQUENCE, 1).unwrap().character_set(), Cs::IsoIr144);
        set.set_str(tags::SPECIFIC_CHARACTER_SET, "ISO_IR 192")
            .unwrap();
        assert_eq!(set.item(SEQUENCE, 1).unwrap().character_set(), Cs::IsoIr192);
        set.remove(tags::SPECIFIC_CHARACTER_SET);
        assert_eq!(set.item(SEQUENCE, 1).unwrap().character_set(), Cs::Default);
    }

    #[test]
    fn the_walk_goes_through_items_without_a_set_and_stops_at_one_that_has_its_own() {
        // Covers: REQ-OBJ-0011
        let tree = |own: Option<&'static str>| {
            let mut leaf_parent = Dataset::new();
            if let Some(term) = own {
                leaf_parent.insert(charset_element(term));
            }
            leaf_parent.push_item(NESTED, Dataset::new()).unwrap();
            let mut set = Dataset::new();
            set.push_item(SEQUENCE, leaf_parent).unwrap();
            set
        };
        // The sets of item (SEQUENCE, 0) and of its item (NESTED, 0).
        let leaf = |set: &Dataset<'static>| {
            let middle = set.item(SEQUENCE, 0).unwrap();
            (
                middle.character_set(),
                middle.item(NESTED, 0).unwrap().character_set(),
            )
        };

        let mut through = tree(None);
        through.set_character_set(Cs::IsoIr100).unwrap();
        assert_eq!(leaf(&through), (Cs::IsoIr100, Cs::IsoIr100));

        let mut own = tree(Some("ISO_IR 144"));
        assert_eq!(leaf(&own), (Cs::IsoIr144, Cs::IsoIr144));
        own.set_character_set(Cs::IsoIr100).unwrap();
        assert_eq!(
            leaf(&own),
            (Cs::IsoIr144, Cs::IsoIr144),
            "an item with its own set passes that on"
        );
        // Its own set removed, it and what it holds go back to the enclosing one.
        own.item_mut(SEQUENCE, 0)
            .unwrap()
            .remove(tags::SPECIFIC_CHARACTER_SET);
        assert_eq!(leaf(&own), (Cs::IsoIr100, Cs::IsoIr100));
    }

    #[test]
    fn a_character_set_loaded_reaches_the_items() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.insert(deferred(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, 0, 10));
        set.push_item(SEQUENCE, Dataset::new())
            .unwrap()
            .push_item(NESTED, Dataset::new())
            .unwrap();
        assert_eq!(set.item(SEQUENCE, 0).unwrap().character_set(), Cs::Default);

        let loaded = set
            .load_deferred(&mut Cursor::new(b"ISO_IR 100".to_vec()))
            .unwrap();
        assert_eq!(loaded.character_set(), Cs::IsoIr100);
        let item = loaded.item(SEQUENCE, 0).unwrap();
        assert_eq!(item.character_set(), Cs::IsoIr100);
        assert_eq!(item.item(NESTED, 0).unwrap().character_set(), Cs::IsoIr100);
    }

    #[test]
    fn inserting_as_read_leaves_the_items_with_the_set_they_were_read_under() {
        // Covers: REQ-OBJ-0011
        let mut set = Dataset::new();
        set.insert_as_read(charset_element("ISO_IR 100"));
        set.insert(DataElement::sequence(
            SEQUENCE,
            vec![Dataset::inheriting(Cs::IsoIr100)],
        ));
        set.insert_as_read(charset_element("ISO_IR 144"));
        assert_eq!(set.character_set(), Cs::IsoIr144);
        assert_eq!(set.item(SEQUENCE, 0).unwrap().character_set(), Cs::IsoIr100);
    }

    /// The Group Length of the group edited in the tests of it, and of another.
    const LENGTH: Tag = Tag::new(tags::PATIENT_ID.group, 0);
    const OTHER_LENGTH: Tag = Tag::new(tags::ROWS.group, 0);

    /// A data set with both Group Lengths, a value, and a sequence with an item in the first group.
    fn with_group_lengths() -> Dataset<'static> {
        let mut set = Dataset::new();
        for tag in [LENGTH, OTHER_LENGTH] {
            set.insert(DataElement::bytes(tag, Vr::Ul, &[8_u8, 0, 0, 0][..]));
        }
        set.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, &b"ab"[..]));
        set.insert(DataElement::sequence(
            tags::OTHER_PATIENT_I_DS_SEQUENCE,
            vec![Dataset::new()],
        ));
        set
    }

    #[test]
    fn editing_removes_the_group_length_of_the_group_it_touches() {
        // Covers: REQ-OBJ-0011
        let check = |edit: &dyn Fn(&mut Dataset<'static>), gone: bool, what: &str| {
            let mut set = with_group_lengths();
            edit(&mut set);
            assert_eq!(set.get(LENGTH).is_none(), gone, "{what}");
            assert!(set.get(OTHER_LENGTH).is_some(), "{what}: another group's");
        };

        // A raw insert stores what it is given, as a reader needs.
        check(
            &|set| {
                set.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, &b"cd"[..]));
            },
            false,
            "insert",
        );
        check(
            &|set| set.set_str(tags::PATIENT_ID, "cd").unwrap(),
            true,
            "set_str",
        );
        check(&|set| drop(set.remove(tags::PATIENT_ID)), true, "remove");
        check(
            &|set| drop(set.remove(tags::PATIENT_NAME)),
            false,
            "remove of nothing",
        );
        let sequence = tags::OTHER_PATIENT_I_DS_SEQUENCE;
        check(
            &|set| {
                set.item_mut(sequence, 0);
            },
            true,
            "item_mut",
        );
        check(
            &|set| {
                set.item_mut(sequence, 1);
            },
            false,
            "item_mut of nothing",
        );
        check(
            &|set| {
                set.path_mut(&[(sequence, 0)]);
            },
            true,
            "path_mut",
        );
        check(
            &|set| {
                set.path_mut(&[(sequence, 1)]);
            },
            false,
            "path_mut of nothing",
        );
        check(
            &|set| drop(set.push_item(sequence, Dataset::new())),
            true,
            "push_item",
        );
        check(
            &|set| drop(set.insert_item(sequence, 0, Dataset::new())),
            true,
            "insert_item",
        );
        check(
            &|set| drop(set.replace_item(sequence, 0, Dataset::new())),
            true,
            "replace_item",
        );
        check(
            &|set| drop(set.remove_item(sequence, 0)),
            true,
            "remove_item",
        );
        check(
            &|set| set.set_sequence(sequence, vec![]).unwrap(),
            true,
            "set_sequence",
        );
        check(
            &|set| drop(set.remove_item(sequence, 1)),
            false,
            "remove_item of nothing",
        );
    }

    #[test]
    fn descending_removes_the_group_length_of_each_group_descended_through() {
        // Covers: REQ-OBJ-0011
        let inner_length = Tag::new(tags::REFERENCED_IMAGE_SEQUENCE.group, 0);
        let mut set = with_group_lengths();
        let inner = set.item_mut(tags::OTHER_PATIENT_I_DS_SEQUENCE, 0).unwrap();
        inner
            .push_item(tags::REFERENCED_IMAGE_SEQUENCE, Dataset::new())
            .unwrap();
        for tag in [inner_length, OTHER_LENGTH] {
            inner.insert(DataElement::bytes(tag, Vr::Ul, &[8_u8, 0, 0, 0][..]));
        }
        set.insert(DataElement::bytes(LENGTH, Vr::Ul, &[8_u8, 0, 0, 0][..]));

        let path = [
            (tags::OTHER_PATIENT_I_DS_SEQUENCE, 0),
            (tags::REFERENCED_IMAGE_SEQUENCE, 0),
        ];
        set.path_mut(&path).unwrap();
        assert!(set.get(LENGTH).is_none());
        assert!(set.get(OTHER_LENGTH).is_some());
        let inner = set.item(tags::OTHER_PATIENT_I_DS_SEQUENCE, 0).unwrap();
        assert!(inner.get(inner_length).is_none());
        assert!(inner.get(OTHER_LENGTH).is_some());
    }

    #[test]
    fn touching_a_group_length_itself_touches_nothing_else_of_the_group() {
        // Covers: REQ-OBJ-0011
        let mut set = with_group_lengths();
        assert!(set.remove(LENGTH).is_some());
        assert!(set.get(tags::PATIENT_ID).is_some());
        assert!(set.get(LENGTH).is_none());
    }

    #[test]
    fn a_setter_replaces_a_deferred_value_and_a_borrowed_one_next_to_others() {
        // Covers: REQ-OBJ-0011
        let buffer = b"AB".to_vec();
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, &buffer[..]));
        set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &buffer[..]));
        set.insert(deferred(tags::LUT_DATA, Vr::Ow, 0, 2));
        set.insert(deferred(tags::PIXEL_DATA, Vr::Ow, 0, 2));

        set.set_str(tags::PATIENT_ID, "CD").unwrap();
        assert!(matches!(
            set.get(tags::PATIENT_ID).unwrap().value,
            Value::Bytes(Cow::Owned(_))
        ));
        assert!(matches!(
            set.get(tags::PATIENT_NAME).unwrap().value,
            Value::Bytes(Cow::Borrowed(_))
        ));
        set.set_u16s(tags::LUT_DATA, &[7]).unwrap();
        assert!(!set.get(tags::LUT_DATA).unwrap().is_deferred());

        let loaded = set.load_deferred(&mut Cursor::new(vec![1_u8, 0])).unwrap();
        assert_eq!(
            loaded
                .get(tags::LUT_DATA)
                .unwrap()
                .as_u16s()
                .unwrap()
                .as_ref(),
            [7]
        );
        assert_eq!(
            loaded
                .get(tags::PIXEL_DATA)
                .unwrap()
                .as_u16s()
                .unwrap()
                .as_ref(),
            [1]
        );
    }

    #[test]
    fn a_new_sequence_records_no_length_form_and_an_edit_keeps_the_one_recorded() {
        // Covers: REQ-OBJ-0011
        let mut read = Dataset::new();
        read.set_item_length(Some(SequenceLength::Undefined));
        read.set_item_offset(Some(300));
        let mut set = Dataset::new();
        set.insert(
            DataElement::sequence(SEQUENCE, vec![read.clone()])
                .with_sequence_length(Some(SequenceLength::Defined)),
        );

        set.item_mut(SEQUENCE, 0)
            .unwrap()
            .set_u16s(tags::ROWS, &[1])
            .unwrap();
        set.push_item(SEQUENCE, Dataset::new()).unwrap();
        let element = set.get(SEQUENCE).unwrap();
        assert_eq!(element.sequence_length(), Some(SequenceLength::Defined));
        assert_eq!(
            element.items().unwrap()[0].item_length(),
            Some(SequenceLength::Undefined)
        );
        assert_eq!(element.items().unwrap()[0].item_offset(), Some(300));

        set.set_sequence(SEQUENCE, vec![read]).unwrap();
        let element = set.get(SEQUENCE).unwrap();
        assert_eq!(element.sequence_length(), None);
        assert_eq!(element.items().unwrap()[0].item_length(), None);
        assert_eq!(element.items().unwrap()[0].item_offset(), None);
    }

    /// What each setter family encodes, for the dictionary walk below, and running it with no
    /// values, which leaves only the tag to refuse.
    #[allow(clippy::type_complexity, reason = "a table of setters")]
    const FAMILIES: &[(
        &[Vr],
        fn(&mut Dataset<'static>, Tag) -> Result<(), SetError>,
    )] = &[
        (TEXT_VRS, |set, tag| set.set_strs::<&str>(tag, &[])),
        (&[Vr::Us, Vr::Ow], |set, tag| set.set_u16s(tag, &[])),
        (&[Vr::Ss], |set, tag| set.set_i16s(tag, &[])),
        (&[Vr::Ul, Vr::Ol], |set, tag| set.set_u32s(tag, &[])),
        (&[Vr::Sl], |set, tag| set.set_i32s(tag, &[])),
        (&[Vr::Uv, Vr::Ov], |set, tag| set.set_u64s(tag, &[])),
        (&[Vr::Sv], |set, tag| set.set_i64s(tag, &[])),
        (&[Vr::Fl, Vr::Of], |set, tag| set.set_f32s(tag, &[])),
        (&[Vr::Fd, Vr::Od], |set, tag| set.set_f64s(tag, &[])),
        (&[Vr::At], |set, tag| set.set_tags(tag, &[])),
        (&[Vr::Ds], |set, tag| set.set_decimals(tag, &[])),
        (&[Vr::Is], |set, tag| set.set_integers(tag, &[])),
        (&[Vr::Da], |set, tag| set.set_dates(tag, &[])),
        (&[Vr::Tm], |set, tag| set.set_times(tag, &[])),
        (&[Vr::Dt], |set, tag| set.set_date_times(tag, &[])),
        (&[Vr::Pn], |set, tag| set.set_pns(tag, &[])),
        (&[Vr::Ui], |set, tag| set.set_uids::<&str>(tag, &[])),
        (&[Vr::Sq], |set, tag| set.set_sequence(tag, vec![])),
    ];

    #[test]
    fn every_dictionary_entry_defaults_to_its_first_vr_a_setter_can_encode() {
        // Covers: REQ-OBJ-0011
        let dictionary = crate::dictionary::entries();
        assert!(dictionary.len() > 4000, "the whole dictionary");
        // Each entry is a few maps' worth of work, which Miri takes its time over.
        let step = if cfg!(miri) { 53 } else { 1 };
        let listed = dictionary
            .iter()
            .chain(crate::dictionary::repeating_entries());
        for listed in listed.step_by(step) {
            // What the lookup says of a repeating entry's tag: patterns can overlap.
            let entry = crate::dictionary::get(listed.tag).expect("listed");
            for &(encodes, set_nothing) in FAMILIES {
                let mut set = Dataset::new();
                let result = set_nothing(&mut set, entry.tag);
                let expected = entry.vrs.iter().find(|vr| encodes.contains(vr));
                match (result, expected) {
                    (Ok(()), Some(&vr)) => {
                        assert_eq!(set.get(entry.tag).map(|e| e.vr), Some(vr), "{}", entry.tag);
                    }
                    (Err(SetError::NoDictionaryVr { tag }), None) => {
                        assert_eq!(tag, entry.tag);
                        assert!(entry.vrs.is_empty(), "{tag}");
                    }
                    (
                        Err(SetError::VrMismatch {
                            tag,
                            vrs,
                            encodes: said,
                        }),
                        None,
                    ) => {
                        assert_eq!((tag, vrs, said), (entry.tag, entry.vrs, encodes));
                        assert!(!entry.vrs.is_empty(), "{tag}");
                    }
                    other => panic!("{}: {other:?}", entry.tag),
                }
            }
        }
    }

    #[test]
    fn every_error_says_what_is_wrong() {
        // Covers: REQ-OBJ-0011
        assert_eq!(
            SetError::NoDictionaryVr { tag: PRIVATE }.to_string(),
            "the dictionary gives no VR for (0009,1001)"
        );
        assert_eq!(
            SetError::InvalidValue {
                index: 1,
                vr: Vr::Da,
                source: TextError::InvalidFormat
            }
            .to_string(),
            "value 1 is not a valid DA value: value is not well-formed"
        );
        assert_eq!(
            SetError::Unencodable {
                index: 0,
                offset: 2
            }
            .to_string(),
            "value 0 has a character at offset 2 the character set cannot encode"
        );
        assert_eq!(
            SetError::UnsupportedCharacterSet.to_string(),
            "the Specific Character Set is not supported"
        );
        assert_eq!(
            SetError::Deferred.to_string(),
            "the Specific Character Set was left unread; load it first"
        );
        assert_eq!(
            SetError::ValueTooLong {
                index: 0,
                vr: Vr::Sh,
                len: 17,
                max: 16
            }
            .to_string(),
            "value 0 is 17 long, more than the 16 that SH allows"
        );
        assert_eq!(
            SetError::NotASequence { tag: tags::ROWS }.to_string(),
            "(0028,0010) is not a sequence"
        );
        assert_eq!(
            SetError::ItemOutOfRange {
                tag: tags::ROWS,
                index: 3,
                len: 1
            }
            .to_string(),
            "(0028,0010) has 1 items, no index 3"
        );
    }
}
