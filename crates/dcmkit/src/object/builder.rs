//! Building the common header of a new data set in one chain (REQ-OBJ-0011).

use crate::core::Tag;
use crate::dictionary::tags;

use crate::object::charset::SpecificCharacterSet;
use crate::object::dataset::Dataset;
use crate::object::date_time::{Date, Time};
use crate::object::encode::SetError;

/// Builds a new [`Dataset`] in one chain: the attributes of the SOP Common, Patient, General Study
/// and General Series modules (PS3.3) by name, and any other through [`str`](Self::str),
/// [`strs`](Self::strs) and [`with`](Self::with).
///
/// Each method is the typed setter of [`Dataset`] with its rules; the first error is kept, what
/// comes after it is skipped, and [`build`](Self::build) returns it, so that a chain needs one `?`.
///
/// The character set is given at construction, since setting one later transcodes nothing
/// ([`Dataset::set_character_set`]): a value could not otherwise be sure which set it is encoded
/// under. `with` hands over the data set itself and is the way around that, for whoever means it.
///
/// A convenience, not a validator: it does not check that the result conforms to any IOD, nor
/// whether any attribute required is there, and it generates no UIDs.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DatasetBuilder, Date, SpecificCharacterSet};
///
/// let set = DatasetBuilder::with_character_set(SpecificCharacterSet::IsoIr100)
///     .sop_class_uid(uids::CT_IMAGE_STORAGE)
///     .sop_instance_uid("1.2.3.4")
///     .patient_name("Müller^Hans")
///     .patient_id("1234")
///     .patient_birth_date(Date::new(1970, 1, 2).unwrap())
///     .patient_sex("O")
///     .study_instance_uid("1.2.3")
///     .study_date(Date::new(2026, 11, 4).unwrap())
///     .accession_number("")
///     .series_instance_uid("1.2.3.1")
///     .modality("CT")
///     .series_number(1)
///     .str(tags::MANUFACTURER, "ACME")
///     .with(|set| set.set_u16s(tags::ROWS, &[512]))
///     .build()?;
///
/// assert_eq!(set.character_set(), SpecificCharacterSet::IsoIr100);
/// assert_eq!(set.get(tags::PATIENT_NAME).unwrap().value_bytes(), Some(&b"M\xFCller^Hans "[..]));
///
/// let refused = DatasetBuilder::new().sop_instance_uid("not a UID").modality("CT").build();
/// assert!(refused.is_err());
/// # Ok::<(), dcmkit::object::SetError>(())
/// ```
#[derive(Debug, Clone, Default)]
#[must_use = "call build() for the data set, and for the first error"]
pub struct DatasetBuilder<'a> {
    /// What was set so far.
    dataset: Dataset<'a>,
    /// The first error, after which nothing more is set.
    error: Option<SetError>,
}

impl<'a> DatasetBuilder<'a> {
    /// A builder of a data set in the default repertoire, without Specific Character Set
    /// (0008,0005).
    pub fn new() -> Self {
        Self::default()
    }

    /// A builder of a data set in `charset`, which it writes to Specific Character Set (0008,0005)
    /// and encodes its charset-sensitive values under. [`SpecificCharacterSet::Unsupported`] is
    /// the error [`build`](Self::build) returns.
    pub fn with_character_set(charset: SpecificCharacterSet) -> Self {
        Self::new().with(|set| set.set_character_set(charset))
    }

    /// Runs `edit` on the data set, unless an error came before, keeping the error it returns. For
    /// what the other methods do not name: any setter, a sequence, an element of another VR.
    pub fn with(mut self, edit: impl FnOnce(&mut Dataset<'a>) -> Result<(), SetError>) -> Self {
        if self.error.is_none() {
            self.error = edit(&mut self.dataset).err();
        }
        self
    }

    /// Sets the element `tag` to one value, as [`Dataset::set_str`].
    pub fn str(self, tag: Tag, value: &str) -> Self {
        self.with(|set| set.set_str(tag, value))
    }

    /// Sets the element `tag` to `values`, as [`Dataset::set_strs`].
    pub fn strs<S: AsRef<str>>(self, tag: Tag, values: &[S]) -> Self {
        self.with(|set| set.set_strs(tag, values))
    }

    /// SOP Common: SOP Class UID (0008,0016).
    pub fn sop_class_uid(self, uid: &str) -> Self {
        self.with(|set| set.set_uid(tags::SOP_CLASS_UID, uid))
    }

    /// SOP Common: SOP Instance UID (0008,0018).
    pub fn sop_instance_uid(self, uid: &str) -> Self {
        self.with(|set| set.set_uid(tags::SOP_INSTANCE_UID, uid))
    }

    /// Patient: Patient's Name (0010,0010), the text of a PN value.
    pub fn patient_name(self, name: &str) -> Self {
        self.str(tags::PATIENT_NAME, name)
    }

    /// Patient: Patient ID (0010,0020).
    pub fn patient_id(self, id: &str) -> Self {
        self.str(tags::PATIENT_ID, id)
    }

    /// Patient: Patient's Birth Date (0010,0030).
    pub fn patient_birth_date(self, date: Date) -> Self {
        self.with(|set| set.set_date(tags::PATIENT_BIRTH_DATE, date))
    }

    /// Patient: Patient's Sex (0010,0040).
    pub fn patient_sex(self, sex: &str) -> Self {
        self.str(tags::PATIENT_SEX, sex)
    }

    /// General Study: Study Instance UID (0020,000D).
    pub fn study_instance_uid(self, uid: &str) -> Self {
        self.with(|set| set.set_uid(tags::STUDY_INSTANCE_UID, uid))
    }

    /// General Study: Study Date (0008,0020).
    pub fn study_date(self, date: Date) -> Self {
        self.with(|set| set.set_date(tags::STUDY_DATE, date))
    }

    /// General Study: Study Time (0008,0030).
    pub fn study_time(self, time: Time) -> Self {
        self.with(|set| set.set_time(tags::STUDY_TIME, time))
    }

    /// General Study: Study ID (0020,0010).
    pub fn study_id(self, id: &str) -> Self {
        self.str(tags::STUDY_ID, id)
    }

    /// General Study: Accession Number (0008,0050).
    pub fn accession_number(self, number: &str) -> Self {
        self.str(tags::ACCESSION_NUMBER, number)
    }

    /// General Series: Series Instance UID (0020,000E).
    pub fn series_instance_uid(self, uid: &str) -> Self {
        self.with(|set| set.set_uid(tags::SERIES_INSTANCE_UID, uid))
    }

    /// General Series: Modality (0008,0060).
    pub fn modality(self, modality: &str) -> Self {
        self.str(tags::MODALITY, modality)
    }

    /// General Series: Series Number (0020,0011).
    pub fn series_number(self, number: i32) -> Self {
        self.with(|set| set.set_integers(tags::SERIES_NUMBER, &[number]))
    }

    /// The data set, or the first error met on the way to it.
    pub fn build(self) -> Result<Dataset<'a>, SetError> {
        match self.error {
            None => Ok(self.dataset),
            Some(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DatasetBuilder;
    use crate::core::{Tag, Vr};
    use crate::dictionary::{tags, uids};
    use crate::object::charset::SpecificCharacterSet as Cs;
    use crate::object::date_time::{Date, Time};
    use crate::object::encode::SetError;
    use crate::object::text::TextError;

    #[test]
    fn the_named_attributes_get_their_dictionary_vrs() {
        // Covers: REQ-OBJ-0011
        let date = Date::new(2026, 11, 4).unwrap();
        let time: Time = "101010".parse().unwrap();
        let set = DatasetBuilder::with_character_set(Cs::IsoIr192)
            .sop_class_uid(uids::CT_IMAGE_STORAGE)
            .sop_instance_uid("1.2.3.4")
            .patient_name("山田^太郎")
            .patient_id("1234")
            .patient_birth_date(date)
            .patient_sex("M")
            .study_instance_uid("1.2.3")
            .study_date(date)
            .study_time(time)
            .study_id("S1")
            .accession_number("A1")
            .series_instance_uid("1.2.3.1")
            .modality("CT")
            .series_number(7)
            .build()
            .unwrap();
        assert_eq!(set.character_set(), Cs::IsoIr192);
        for (tag, vr) in [
            (tags::SOP_CLASS_UID, Vr::Ui),
            (tags::SOP_INSTANCE_UID, Vr::Ui),
            (tags::PATIENT_NAME, Vr::Pn),
            (tags::PATIENT_ID, Vr::Lo),
            (tags::PATIENT_BIRTH_DATE, Vr::Da),
            (tags::PATIENT_SEX, Vr::Cs),
            (tags::STUDY_INSTANCE_UID, Vr::Ui),
            (tags::STUDY_DATE, Vr::Da),
            (tags::STUDY_TIME, Vr::Tm),
            (tags::STUDY_ID, Vr::Sh),
            (tags::ACCESSION_NUMBER, Vr::Sh),
            (tags::SERIES_INSTANCE_UID, Vr::Ui),
            (tags::MODALITY, Vr::Cs),
            (tags::SERIES_NUMBER, Vr::Is),
        ] {
            assert_eq!(set.get(tag).map(|e| e.vr), Some(vr), "{tag}");
        }
        assert_eq!(
            set.get(tags::PATIENT_NAME)
                .unwrap()
                .person_names_in(Cs::IsoIr192)
                .unwrap()[0]
                .alphabetic()
                .family(),
            "山田"
        );
        assert_eq!(
            set.get(tags::SERIES_NUMBER).unwrap().integers(),
            Ok(vec![7])
        );
    }

    #[test]
    fn the_pass_throughs_set_what_has_no_name() {
        // Covers: REQ-OBJ-0011
        let set = DatasetBuilder::new()
            .str(tags::MANUFACTURER, "ACME")
            .strs(tags::IMAGE_TYPE, &["ORIGINAL", "PRIMARY"])
            .with(|set| set.set_u16s(tags::ROWS, &[512]))
            .build()
            .unwrap();
        assert_eq!(set.len(), 3);
        assert_eq!(set.character_set(), Cs::Default);
        assert!(set.get(tags::SPECIFIC_CHARACTER_SET).is_none());
    }

    #[test]
    fn the_first_error_is_kept_and_nothing_after_it_runs() {
        // Covers: REQ-OBJ-0011
        let result = DatasetBuilder::new()
            .patient_id("Mü")
            .sop_instance_uid("not a UID")
            .with(|_| panic!("skipped"))
            .build();
        assert_eq!(
            result,
            Err(SetError::Unencodable {
                index: 0,
                offset: 1
            })
        );
        assert_eq!(
            DatasetBuilder::new().sop_class_uid("x").build(),
            Err(SetError::InvalidValue {
                index: 0,
                vr: Vr::Ui,
                source: TextError::InvalidCharacter { offset: 0 }
            })
        );
        assert_eq!(
            DatasetBuilder::with_character_set(Cs::Unsupported).build(),
            Err(SetError::UnsupportedCharacterSet)
        );
        let private = Tag::new(0x0009, 0x1001);
        assert_eq!(
            DatasetBuilder::new().str(private, "x").build(),
            Err(SetError::NoDictionaryVr { tag: private })
        );
    }

    #[test]
    fn a_built_data_set_can_borrow_alongside() {
        // Covers: REQ-OBJ-0011
        let buffer = b"AB".to_vec();
        let set = DatasetBuilder::new()
            .with(|set| {
                set.insert(crate::object::element::DataElement::bytes(
                    tags::PATIENT_ID,
                    Vr::Lo,
                    &buffer[..],
                ));
                Ok(())
            })
            .modality("CT")
            .build()
            .unwrap();
        assert_eq!(
            set.get(tags::PATIENT_ID).unwrap().value_bytes(),
            Some(&b"AB"[..])
        );
    }
}
