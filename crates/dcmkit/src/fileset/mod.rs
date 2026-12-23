//! DICOM File-sets: the directory records of a DICOMDIR filled from the instances of a set of
//! files (PS3.3 Annex F, PS3.10 §8).
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::fileset`.
//!
//! A [`FileSetBuilder`] takes the files of a File-set one at a time, each with the File ID it has
//! there, and files each under the PATIENT, STUDY and SERIES records it belongs to: by Patient ID
//! (0010,0020), Study Instance UID (0020,000D) and Series Instance UID (0020,000E). Each instance
//! gets a record of the type its SOP Class calls for ([`record_type_for_sop_class`], PS3.3
//! §F.5), with the keys of that type's table taken from the instance, and the Referenced File ID
//! (0004,1500), Referenced SOP Class UID in File (0004,1510), Referenced SOP Instance UID in File
//! (0004,1511) and Referenced Transfer Syntax UID in File (0004,1512) that reference the file
//! (PS3.3 Table F.3-3). Then [`FileSetBuilder::finish`] gives the [`DirectoryBuilder`] of
//! `dcmkit-parser` that writes the DICOMDIR.
//!
//! Nothing is invented: an instance that lacks a Type 1 key, whose SOP Class has no record type,
//! or that contradicts an instance filed before is refused with an [`InstanceError`], and adds
//! no record at all. The files are only read, and only their headers: they are neither changed
//! nor moved, and the File IDs are the caller's.
//!
//! # Examples
//! ```
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::encoding::TransferSyntax;
//! use dcmkit::fileset::FileSetBuilder;
//! use dcmkit::object::dicomdir::{Directory, RecordType};
//! use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
//! use dcmkit::parser::dicomdir::FileId;
//! use dcmkit::parser::{WriteOptions, read_file, write_file};
//!
//! let mut dataset = DatasetBuilder::new()
//!     .sop_class_uid(uids::CT_IMAGE_STORAGE)
//!     .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1.1")
//!     .patient_name("Doe^John")
//!     .build()?;
//! for (tag, value) in [
//!     (tags::PATIENT_ID, "12345"),
//!     (tags::STUDY_DATE, "20240301"),
//!     (tags::STUDY_TIME, "120000"),
//!     (tags::STUDY_ID, "1"),
//!     (tags::MODALITY, "CT"),
//!     (tags::SERIES_NUMBER, "1"),
//!     (tags::INSTANCE_NUMBER, "1"),
//! ] {
//!     dataset.set_str(tag, value)?;
//! }
//! dataset.set_uid(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1.2")?;
//! dataset.set_uid(tags::SERIES_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1.3")?;
//! // The File Meta Information as a written file has it.
//! let file = DicomFile::new(FileMeta::default(), dataset);
//! let ts = TransferSyntax::ExplicitVrLittleEndian;
//! let file = read_file(&write_file(&file, ts, WriteOptions::new())?.bytes)?.into_owned();
//!
//! let mut file_set = FileSetBuilder::new()?;
//! let image = file_set.add_file(FileId::new(["CT", "IMG1"])?, &file)?;
//! assert_eq!(file_set.directory().file_id(image).map(ToString::to_string), Some(r"CT\IMG1".into()));
//!
//! let written = file_set.finish().write(WriteOptions::new())?;
//! let dicomdir = read_file(&written.bytes)?;
//! let directory = Directory::new(&dicomdir, written.bytes.len() as u64, None);
//! assert!(directory.diagnostics().is_empty());
//! let patient = directory.roots().next().expect("the patient");
//! assert_eq!(patient.known_record_type(), Some(RecordType::Patient));
//! let image = directory.records().find(|r| r.known_record_type() == Some(RecordType::Image));
//! assert_eq!(image.and_then(|r| r.referenced_file_id()), Some(vec!["CT", "IMG1"]));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod keys;
mod record_type;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use crate::core::{Tag, Uid, UidGenError, Vr};
use crate::dictionary::tags;
use crate::object::dicomdir::RecordType;
use crate::object::{DataElement, Dataset, DicomFile};
use crate::parser::dicomdir::{DirectoryBuilder, DirectoryError, FileId, RecordId};
use crate::parser::{ParseError, ReadOptions, read_file_from};

pub use record_type::{record_type_for_iod, record_type_for_sop_class};

use keys::{Loader, detach, first_unread_offset, has_unread, is_empty, record_keys, trim};

/// Values longer than this are not read by [`FileSetBuilder::add_path`] unless a key needs them:
/// a header is what it reads, and a large value before Pixel Data, a waveform's or an
/// encapsulated document's, is no key.
const DEFER_ABOVE: u32 = 4096;

/// Why a [`FileSetBuilder`] refuses an instance. A refused instance adds nothing to the File-set.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InstanceError {
    /// The File Meta Information lacks, or has empty, Media Storage SOP Class UID (0002,0002),
    /// Media Storage SOP Instance UID (0002,0003) or Transfer Syntax UID (0002,0010): what the
    /// record references the file by, in (0004,1510), (0004,1511) and (0004,1512) (PS3.3 Table
    /// F.3-3, PS3.10 §7.1).
    #[error(
        "the File Meta Information has no {tag}, by which a directory record references the file \
         (PS3.3 Table F.3-3)"
    )]
    NoFileMeta {
        /// The first of the three that is missing.
        tag: Tag,
    },
    /// No Directory Record Type references instances of the SOP Class: its IOD is one that no
    /// type of PS3.3 Table F.4-1 is for, or none is known for it, as for a retired or a private
    /// SOP Class ([`record_type_for_sop_class`]).
    #[error("no Directory Record Type references an instance of the SOP Class {sop_class}")]
    NoRecordType {
        /// The Media Storage SOP Class UID (0002,0002), without its padding.
        sop_class: String,
    },
    /// The instance lacks a Type 1 key of a record it needs, or has it empty (PS3.3 §F.5): of its
    /// own record, or of the PATIENT, STUDY or SERIES record it is the first instance of.
    /// Patient ID (0010,0020), Study Instance UID (0020,000D) and Series Instance UID
    /// (0020,000E), which file it, are keys of those records.
    #[error("a {record_type} record requires {tag}, which the instance lacks or has empty")]
    MissingKey {
        /// The type of the record.
        record_type: RecordType,
        /// The key's tag.
        tag: Tag,
    },
    /// A key's value was not read, so the instance cannot give it: the value was left unread
    /// ([`ReadOptions::defer_values_above`]) in a file given to
    /// [`add_file`](FileSetBuilder::add_file), or the data set was read in part before the key
    /// ([`Dataset::unread_from`]), whether it has the key or not.
    #[error("the instance's {tag} was not read")]
    Unread {
        /// The key's tag.
        tag: Tag,
    },
    /// The instance contradicts the File-set: its Media Storage SOP Instance UID (0002,0003) is
    /// that of an instance added before; its Study Instance UID (0020,000D) is that of a study
    /// filed under another Patient ID (0010,0020); or its Series Instance UID (0020,000E) that of
    /// a series of another study.
    #[error("the instance's {tag} contradicts an instance added before")]
    Conflict {
        /// The attribute whose value contradicts: (0002,0003), (0020,000D) or (0020,000E).
        tag: Tag,
    },
    /// The directory refuses the record: the File ID is that of another file, or clashes with
    /// one ([`DirectoryError::FileIdTaken`], [`DirectoryError::FileIdClash`]), or PS3.3 Table
    /// F.4-1 places the record type nowhere an instance can be: SURFACE SCAN, which the table
    /// lets be under no SERIES record ([`DirectoryError::NotAllowed`]).
    #[error(transparent)]
    Directory(DirectoryError),
    /// The file could not be read ([`add_path`](FileSetBuilder::add_path)).
    #[error("the file could not be read: {0}")]
    Read(ParseError),
}

/// A record of the PATIENT, STUDY or SERIES level for an instance: one filed before, or one to
/// add with these keys.
#[derive(Debug)]
enum Level {
    Filed(RecordId),
    New(Dataset<'static>),
}

/// Where an instance's record goes.
#[derive(Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "one per instance added, built once and moved once"
)]
enum Place {
    /// In the root directory entity: a type that PS3.3 Table F.4-1 allows there (HANGING
    /// PROTOCOL, PALETTE, IMPLANT, IMPLANT ASSY, IMPLANT GROUP, INVENTORY), whose IODs have no
    /// patient.
    Root,
    /// Under a SERIES record, under its STUDY, under its PATIENT, each with the value that files
    /// the instance under it: Patient ID, Study Instance UID, Series Instance UID.
    Series {
        patient: (Vec<u8>, Level),
        study: (Vec<u8>, Level),
        series: (Vec<u8>, Level),
    },
}

/// Everything adding an instance does, worked out before anything is done.
#[derive(Debug)]
struct Plan {
    record_type: RecordType,
    sop_instance_uid: Vec<u8>,
    place: Place,
    keys: Dataset<'static>,
}

/// Builds the directory of a File-set from its files: a PATIENT, STUDY and SERIES record for each
/// patient, study and series, and a record for each instance under them, its keys taken from the
/// instance by PS3.3 §F.5 (see the [crate documentation](crate)).
///
/// Each record of the PATIENT, STUDY and SERIES level takes its keys from the first instance filed
/// under it; those of later instances are not compared with them. An instance of a type that
/// PS3.3 Table F.4-1 lets be in the root directory entity, which has no patient (a Hanging
/// Protocol, a Color Palette, an implant template, an Inventory), goes there.
///
/// A record's keys follow the key table of its type (Tables F.5-1 to F.5-49): a Type 1 key the
/// instance lacks, or has empty, refuses the instance ([`InstanceError::MissingKey`]); a Type 2
/// key it lacks is written empty; a key of Type 1C, 2C or 3 is copied when the instance has it;
/// the rows that admit any other attribute of the Information Entity's modules are not taken up,
/// nor is an icon image (PS3.3 §F.7). Values are copied as read, with the instance's Specific
/// Character Set (0008,0005) in each record whose keys use a character beyond the default
/// repertoire, and in no other (PS3.5 §7.4.2). A record references its file
/// by the File ID given and by the Media Storage SOP Class UID (0002,0002), Media Storage SOP
/// Instance UID (0002,0003) and Transfer Syntax UID (0002,0010) of the File Meta Information,
/// all four set together.
///
/// [`finish`](Self::finish) gives the [`DirectoryBuilder`], to add more records to and
/// [`write`](DirectoryBuilder::write) the DICOMDIR with.
#[derive(Debug, Clone)]
pub struct FileSetBuilder {
    directory: DirectoryBuilder<'static>,
    /// Each PATIENT record, by Patient ID (0010,0020) without its padding.
    patients: HashMap<Vec<u8>, RecordId>,
    /// Each STUDY record, by Study Instance UID (0020,000D), with the Patient ID of its patient.
    studies: HashMap<Vec<u8>, (Vec<u8>, RecordId)>,
    /// Each SERIES record, by Series Instance UID (0020,000E), with the Study Instance UID of its
    /// study.
    series: HashMap<Vec<u8>, (Vec<u8>, RecordId)>,
    /// The Media Storage SOP Instance UID (0002,0003) of each instance added.
    instances: HashSet<Vec<u8>>,
}

impl FileSetBuilder {
    /// An empty File-set, whose File-set UID is generated ([`DirectoryBuilder::new`]).
    ///
    /// # Errors
    /// [`UidGenError`] if the operating system's random number generator fails.
    pub fn new() -> Result<Self, UidGenError> {
        Ok(Self::with_directory(DirectoryBuilder::new()?))
    }

    /// An empty File-set whose File-set UID is `file_set_uid`
    /// ([`DirectoryBuilder::with_file_set_uid`]).
    #[must_use]
    pub fn with_file_set_uid(file_set_uid: Uid) -> Self {
        Self::with_directory(DirectoryBuilder::with_file_set_uid(file_set_uid))
    }

    fn with_directory(directory: DirectoryBuilder<'static>) -> Self {
        Self {
            directory,
            patients: HashMap::new(),
            studies: HashMap::new(),
            series: HashMap::new(),
            instances: HashSet::new(),
        }
    }

    /// The directory built so far: the records added, their File IDs, the File-set UID.
    #[must_use]
    pub const fn directory(&self) -> &DirectoryBuilder<'static> {
        &self.directory
    }

    /// The directory, to add other records to ([`DirectoryBuilder::add_root`],
    /// [`DirectoryBuilder::add_child`]), set its File-set ID, and
    /// [`write`](DirectoryBuilder::write) it.
    #[must_use]
    pub fn finish(self) -> DirectoryBuilder<'static> {
        self.directory
    }

    /// Adds the instance `file`, whose File ID in the File-set is `file_id`, and returns its
    /// record, filed under the PATIENT, STUDY and SERIES records of its Patient ID, Study
    /// Instance UID and Series Instance UID, which are added where they are new.
    ///
    /// `file` needs the values of its keys read: a file read with
    /// [`ReadOptions::stop_before`] Pixel Data (7FE0,0010) has every key, which come before it,
    /// but one whose key values were left unread ([`ReadOptions::defer_values_above`]) is
    /// refused. [`add_path`](Self::add_path) reads a file as it needs.
    ///
    /// # Errors
    /// An [`InstanceError`], having added nothing:
    /// - [`NoFileMeta`](InstanceError::NoFileMeta) if `file`'s File Meta Information lacks one
    ///   of the UIDs the record references it by;
    /// - [`NoRecordType`](InstanceError::NoRecordType) if no record type references instances of
    ///   its SOP Class;
    /// - [`Directory`](InstanceError::Directory) if PS3.3 Table F.4-1 places its record type
    ///   nowhere, or if `file_id` is another file's or clashes with one;
    /// - [`Conflict`](InstanceError::Conflict) if it was added before, or contradicts how an
    ///   instance added before filed its study or series;
    /// - [`MissingKey`](InstanceError::MissingKey) if it lacks a Type 1 key of a record it needs;
    /// - [`Unread`](InstanceError::Unread) if the value of a key was not read.
    pub fn add_file(
        &mut self,
        file_id: FileId,
        file: &DicomFile<'_>,
    ) -> Result<RecordId, InstanceError> {
        let mut load = |element: &DataElement<'_>| {
            if has_unread(element) {
                Err(InstanceError::Unread { tag: element.tag })
            } else {
                Ok(detach(element))
            }
        };
        self.add(file_id, file, &mut load)
    }

    /// Reads the header of the file whose File ID is `file_id` in the File-set rooted at the
    /// folder `root`, and adds its instance as [`add_file`](Self::add_file) does.
    ///
    /// The file is the path of `root` followed by the components of `file_id`. It is read up to
    /// its Pixel Data (7FE0,0010) ([`ReadOptions::stop_before`]), values longer than a few
    /// kilobytes left unread ([`ReadOptions::defer_values_above`]) unless they are keys, which are
    /// then read on their own; the file is not changed.
    ///
    /// # Errors
    /// [`InstanceError::Read`] if the file cannot be opened (a [`ParseError::Io`] at offset 0,
    /// nothing having been read) or read as a Part-10 file
    /// ([`read_file_from`]), and those of [`add_file`](Self::add_file).
    pub fn add_path(&mut self, root: &Path, file_id: FileId) -> Result<RecordId, InstanceError> {
        let path = file_id
            .components()
            .fold(root.to_path_buf(), |path, component| path.join(component));
        // Offset 0: the file did not open, so nothing of it was read.
        let mut source = BufReader::new(File::open(&path).map_err(|error| {
            InstanceError::Read(ParseError::Io {
                offset: 0,
                kind: error.kind(),
                message: error.to_string(),
            })
        })?);
        let options = ReadOptions::new()
            .with_stop_before(tags::PIXEL_DATA)
            .with_defer_values_above(DEFER_ABOVE);
        let file = read_file_from(&mut source, options).map_err(InstanceError::Read)?;
        let mut load = |element: &DataElement<'_>| load_from(&mut source, element);
        self.add(file_id, &file, &mut load)
    }

    /// Adds the instance `file`, each value copied into a record by `load`.
    fn add(
        &mut self,
        file_id: FileId,
        file: &DicomFile<'_>,
        load: &mut Loader<'_>,
    ) -> Result<RecordId, InstanceError> {
        let plan = self.plan(&file_id, file, load)?;
        self.apply(plan, file_id).map_err(InstanceError::Directory)
    }

    /// Works out what adding `file` under `file_id` does, or why it is refused, changing nothing.
    fn plan(
        &self,
        file_id: &FileId,
        file: &DicomFile<'_>,
        load: &mut Loader<'_>,
    ) -> Result<Plan, InstanceError> {
        let meta = file.meta.elements();
        let [sop_class, sop_instance, transfer_syntax] = [
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            tags::TRANSFER_SYNTAX_UID,
        ]
        .map(|tag| {
            meta.get(tag)
                .and_then(DataElement::value_bytes)
                .map(trim)
                .filter(|value| !value.is_empty())
                .ok_or(InstanceError::NoFileMeta { tag })
        });
        let (sop_class, sop_instance, transfer_syntax) =
            (sop_class?, sop_instance?, transfer_syntax?);

        let sop_class_text = String::from_utf8_lossy(sop_class);
        let record_type = record_type_for_sop_class(&sop_class_text).ok_or_else(|| {
            InstanceError::NoRecordType {
                sop_class: sop_class_text.clone().into_owned(),
            }
        })?;
        let at_root = record_type.may_be_under(None);
        if !at_root && !record_type.may_be_under(Some(RecordType::Series)) {
            return Err(InstanceError::Directory(DirectoryError::NotAllowed {
                parent: Some(RecordType::Series),
                child: record_type,
            }));
        }
        if self.instances.contains(sop_instance) {
            return Err(InstanceError::Conflict {
                tag: tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            });
        }
        self.directory
            .check_file_id(file_id)
            .map_err(InstanceError::Directory)?;

        let dataset = &file.dataset;
        let place = if at_root {
            Place::Root
        } else {
            self.place(dataset, load)?
        };
        let mut keys = record_keys(record_type, dataset, load)?;
        for (tag, value) in [
            (tags::REFERENCED_SOP_CLASS_UID_IN_FILE, sop_class),
            (tags::REFERENCED_SOP_INSTANCE_UID_IN_FILE, sop_instance),
            (
                tags::REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE,
                transfer_syntax,
            ),
        ] {
            keys.insert(uid_element(tag, value));
        }
        Ok(Plan {
            record_type,
            sop_instance_uid: sop_instance.to_vec(),
            place,
            keys,
        })
    }

    /// The PATIENT, STUDY and SERIES records the instance of `dataset` goes under, filed or new.
    fn place(&self, dataset: &Dataset<'_>, load: &mut Loader<'_>) -> Result<Place, InstanceError> {
        let patient_id = grouping(dataset, RecordType::Patient, tags::PATIENT_ID, load)?;
        let study_uid = grouping(dataset, RecordType::Study, tags::STUDY_INSTANCE_UID, load)?;
        let series_uid = grouping(dataset, RecordType::Series, tags::SERIES_INSTANCE_UID, load)?;
        let (patient_id, study_uid, series_uid) = (&*patient_id, &*study_uid, &*series_uid);

        let study = match self.studies.get(study_uid) {
            Some((patient, _)) if patient.as_slice() != patient_id => {
                return Err(InstanceError::Conflict {
                    tag: tags::STUDY_INSTANCE_UID,
                });
            }
            Some(&(_, record)) => Some(record),
            None => None,
        };
        let series = match self.series.get(series_uid) {
            Some((study, _)) if study.as_slice() != study_uid => {
                return Err(InstanceError::Conflict {
                    tag: tags::SERIES_INSTANCE_UID,
                });
            }
            Some(&(_, record)) => Some(record),
            None => None,
        };

        let mut level = |record: Option<RecordId>, record_type: RecordType, value: &[u8]| {
            let level = match record {
                Some(record) => Level::Filed(record),
                None => Level::New(record_keys(record_type, dataset, load)?),
            };
            Ok::<_, InstanceError>((value.to_vec(), level))
        };
        let patient = level(
            self.patients.get(patient_id).copied(),
            RecordType::Patient,
            patient_id,
        )?;
        let study = level(study, RecordType::Study, study_uid)?;
        let series = level(series, RecordType::Series, series_uid)?;
        Ok(Place::Series {
            patient,
            study,
            series,
        })
    }

    /// Does what `plan` says, the instance's record referencing `file_id`. The plan was checked:
    /// the builder refuses nothing of it.
    fn apply(&mut self, plan: Plan, file_id: FileId) -> Result<RecordId, DirectoryError> {
        let parent = match plan.place {
            Place::Root => None,
            Place::Series {
                patient: (patient_id, patient),
                study: (study_uid, study),
                series: (series_uid, series),
            } => {
                let patient = match patient {
                    Level::Filed(record) => record,
                    Level::New(keys) => {
                        let record = self.directory.add_root(RecordType::Patient, keys)?;
                        self.patients.insert(patient_id.clone(), record);
                        record
                    }
                };
                let study = match study {
                    Level::Filed(record) => record,
                    Level::New(keys) => {
                        let record = self.directory.add_child(patient, RecordType::Study, keys)?;
                        self.studies.insert(study_uid.clone(), (patient_id, record));
                        record
                    }
                };
                let series = match series {
                    Level::Filed(record) => record,
                    Level::New(keys) => {
                        let record = self.directory.add_child(study, RecordType::Series, keys)?;
                        self.series.insert(series_uid, (study_uid, record));
                        record
                    }
                };
                Some(series)
            }
        };
        let record = match parent {
            None => self.directory.add_root(plan.record_type, plan.keys)?,
            Some(series) => self
                .directory
                .add_child(series, plan.record_type, plan.keys)?,
        };
        self.directory.set_file_id(record, file_id)?;
        self.instances.insert(plan.sop_instance_uid);
        Ok(record)
    }
}

/// The value of `tag`, a Type 1 key of a `record_type` record that files the instance under it,
/// without its padding; a value left unread is read with `load`.
fn grouping(
    dataset: &Dataset<'_>,
    record_type: RecordType,
    tag: Tag,
    load: &mut Loader<'_>,
) -> Result<Vec<u8>, InstanceError> {
    let loaded;
    let element = match dataset.get(tag) {
        Some(element) if element.is_deferred() => {
            loaded = load(element)?;
            Some(&loaded)
        }
        element => element,
    };
    match element {
        Some(element) if !is_empty(element) => {
            Ok(element.value_bytes().map(trim).unwrap_or_default().to_vec())
        }
        None if dataset.unread_from().is_some_and(|from| tag >= from) => {
            Err(InstanceError::Unread { tag })
        }
        _ => Err(InstanceError::MissingKey { record_type, tag }),
    }
}

/// A UI element of `tag` with the UID `value`, padded to an even length with a NUL (PS3.5 §6.2).
fn uid_element(tag: Tag, value: &[u8]) -> DataElement<'static> {
    let mut bytes = value.to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    DataElement::bytes(tag, Vr::Ui, bytes)
}

/// An owned copy of `element` with whatever of it was left unread read from `source`, the file it
/// was read from.
fn load_from<R: Read + Seek>(
    source: &mut R,
    element: &DataElement<'_>,
) -> Result<DataElement<'static>, InstanceError> {
    if !has_unread(element) {
        return Ok(detach(element));
    }
    let mut holder = Dataset::new();
    holder.insert(detach(element));
    let loaded = holder.load_deferred(source).map_err(|error| {
        InstanceError::Read(ParseError::Io {
            // Where loading started: the first value left unread, which `has_unread` found.
            offset: first_unread_offset(element).unwrap_or_default(),
            kind: error.kind(),
            message: error.to_string(),
        })
    })?;
    loaded
        .get(element.tag)
        .map(detach)
        .ok_or(InstanceError::Unread { tag: element.tag })
}

#[cfg(test)]
mod tests;
