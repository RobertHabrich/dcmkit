# Writing a DICOMDIR

A DICOMDIR is the index of a File-set: the files of a medium such as a CD or a USB stick, each
named by a File ID, and one file, `DICOMDIR`, that lists them as a tree of directory records,
patients, studies, series and instances (PS3.3 Annex F, PS3.10 §8). [Reading files](reading.md#a-dicomdirs-directory)
shows how to read one. Two layers write one:

- `dcmkit::parser::dicomdir::DirectoryBuilder` builds the directory from records you give it,
  names the files they reference, and writes the DICOMDIR;
- `dcmkit::fileset::FileSetBuilder` sits on top of it and fills the records from the instances
  themselves.

Neither moves or copies a file: the files of the File-set are yours to put where their File IDs
say. A DICOMDIR is always written in Explicit VR Little Endian (PS3.10 §8.6).

## File IDs

A `FileId` names a file by its path from the root of the File-set: one to eight components, each
of one to eight characters from `A` to `Z`, `0` to `9` and `_` (PS3.10 §8.2, §8.5). The text form
joins the components with backslashes, as the Referenced File ID (0004,1500) does (PS3.3 Table
F.3-3). `DICOMDIR` is the name of the directory file itself and no other file's (PS3.10 §8.6).

```rust
use dcmkit::parser::dicomdir::{FileId, FileIdError};

let id = FileId::new(["SUBDIR1", "IMG00001"])?;
assert_eq!(id.to_string(), r"SUBDIR1\IMG00001");
assert_eq!(id, r"SUBDIR1\IMG00001".parse()?);
// `to_path` joins the components with the platform's separator.
assert_eq!(id.to_path().components().count(), 2);

// What a medium's file names may not hold is refused with a `FileIdError`.
assert_eq!(
    FileId::new(["image.dcm"]),
    Err(FileIdError::InvalidCharacter { component: 0, character: 'i' })
);
assert_eq!(FileId::new(["DICOMDIR"]), Err(FileIdError::Reserved));
# Ok::<(), FileIdError>(())
```

## Records by hand

`DirectoryBuilder::new` starts an empty File-set with a generated File-set UID (use
`with_file_set_uid` for an existing one, whose UID never changes, PS3.10 §8.1);
`set_file_set_id` gives it a label of up to sixteen characters. `add_root` and `add_child` add a
record of a `RecordType` with its keys, a `Dataset` of the attributes of that type's table
(PS3.3 §F.5), and return a `RecordId` that names it in later calls. PS3.3 Table F.4-1 says which
type may be under which: a study under a patient, not in the root directory entity.

The builder writes the elements that make the records a directory itself: the offsets that link
the records, the Record In-use Flag, the Directory Record Type and the Referenced File ID. Keys
that hold them are refused. A record that references a file gets its File ID from `set_file_id`,
or from `assign_file_id`, which picks a name that mirrors the record tree, such as
`P0000001\S0000001\E0000001\I0000001`. Each File ID is unique in the File-set and none names a
folder of another (PS3.10 §8.2).

```rust
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;
use dcmkit::object::dicomdir::{Directory, RecordType};
use dcmkit::parser::dicomdir::{DirectoryBuilder, DirectoryError, FileId};
use dcmkit::parser::{WriteOptions, read_file};

let mut builder = DirectoryBuilder::new()?;
builder.set_file_set_id("DEMO_SET")?;

let mut keys = Dataset::new();
keys.set_str(tags::PATIENT_ID, "12345")?;
let patient = builder.add_root(RecordType::Patient, keys)?;
let study = builder.add_child(patient, RecordType::Study, Dataset::new())?;
let series = builder.add_child(study, RecordType::Series, Dataset::new())?;
let image = builder.add_child(series, RecordType::Image, Dataset::new())?;
let report = builder.add_child(series, RecordType::SrDocument, Dataset::new())?;

// Name one file yourself, and let the builder name the other.
builder.set_file_id(report, FileId::new(["REPORTS", "SR1"])?)?;
let assigned = builder.assign_file_id(image)?.to_string();
assert_eq!(assigned, r"P0000001\S0000001\E0000001\I0000001");

// The rules of PS3.3 Table F.4-1 and PS3.10 §8.2 are errors, not repairs.
assert!(matches!(
    builder.add_root(RecordType::Study, Dataset::new()),
    Err(DirectoryError::NotAllowed { .. })
));
assert!(matches!(
    builder.set_file_id(patient, FileId::new(["REPORTS", "SR1"])?),
    Err(DirectoryError::FileIdTaken { .. })
));

let written = builder.write(WriteOptions::new())?;
let dicomdir = read_file(&written.bytes)?;
let directory = Directory::new(&dicomdir, written.bytes.len() as u64, None);
assert!(directory.is_consistent());
assert_eq!(directory.records().count(), 5);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`write` returns a `Written`, as `write_file` does (see [Writing and transcoding](writing.md)): the
`bytes` of the DICOMDIR, to store as the file `DICOMDIR` in the root of the File-set, and the
`warnings`. The records link each other by the positions where they are written, which the
writer works out (PS3.3 Table F.3-3); you never set an offset.

## Records from the instances

Filling the keys of each record by hand means knowing the key table of every record type
(PS3.3 §F.5). `FileSetBuilder` does it from the files. For each instance it gets with its File
ID, it

- files it under the PATIENT, STUDY and SERIES records of its Patient ID (0010,0020), Study
  Instance UID (0020,000D) and Series Instance UID (0020,000E), adding those that are new;
- adds a record of the type its SOP Class calls for (`record_type_for_sop_class`, PS3.3 §F.5),
  with the keys of that type's table: a Type 2 key it lacks is written empty, one of Type 1C, 2C
  or 3 is copied when it has it;
- sets the Referenced File ID, and the Referenced SOP Class UID in File (0004,1510), Referenced
  SOP Instance UID in File (0004,1511) and Referenced Transfer Syntax UID in File (0004,1512)
  from the File Meta Information.

`add_file` takes a file already read; `add_path` takes the root folder of the File-set and the
File ID, reads the header of the file there up to its Pixel Data and leaves long values unread
unless a key needs them, so a large File-set is not read into memory. Nothing is invented: an
instance that lacks a Type 1 key, such as the Patient ID, is refused with an `InstanceError` and
adds no record.

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::fileset::{FileSetBuilder, InstanceError};
use dcmkit::object::dicomdir::{Directory, RecordType};
use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
use dcmkit::parser::dicomdir::FileId;
use dcmkit::parser::{WriteOptions, read_file, write_file};

// A File-set's file, as it is on the medium: a Part-10 file at `root/CT/IMG1`.
let dataset = |number: &str| -> Result<_, Box<dyn std::error::Error>> {
    let mut dataset = DatasetBuilder::new()
        .sop_class_uid(uids::CT_IMAGE_STORAGE)
        .sop_instance_uid(&format!("1.2.826.0.1.3680043.9.9999.1.1.{number}"))
        .patient_name("Doe^John")
        .build()?;
    for (tag, value) in [
        (tags::PATIENT_ID, "12345"),
        (tags::STUDY_DATE, "20240301"),
        (tags::STUDY_TIME, "120000"),
        (tags::STUDY_ID, "1"),
        (tags::MODALITY, "CT"),
        (tags::SERIES_NUMBER, "1"),
        (tags::INSTANCE_NUMBER, number),
    ] {
        dataset.set_str(tag, value)?;
    }
    dataset.set_uid(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1.2")?;
    dataset.set_uid(tags::SERIES_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1.3")?;
    Ok(dataset)
};
let root = std::env::temp_dir().join(format!("dcmkit-book-{}-fileset", std::process::id()));
std::fs::create_dir_all(root.join("CT"))?;
for number in ["1", "2"] {
    let file = DicomFile::new(FileMeta::default(), dataset(number)?);
    let written = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?;
    std::fs::write(root.join("CT").join(format!("IMG{number}")), written.bytes)?;
}

// Add each file by its File ID; the studies and series are filed from the instances.
let mut file_set = FileSetBuilder::new()?;
let first = file_set.add_path(&root, FileId::new(["CT", "IMG1"])?)?;
file_set.add_path(&root, FileId::new(["CT", "IMG2"])?)?;
assert_eq!(file_set.directory().file_id(first).map(ToString::to_string), Some(r"CT\IMG1".into()));

// An instance added twice contradicts the File-set and adds nothing.
assert!(matches!(
    file_set.add_path(&root, FileId::new(["CT", "IMG1"])?),
    Err(InstanceError::Conflict { .. })
));

// `finish` gives the `DirectoryBuilder`: more records, the File-set ID, and `write`.
let mut directory = file_set.finish();
directory.set_file_set_id("CT_STUDY")?;
let written = directory.write(WriteOptions::new())?;
std::fs::write(root.join("DICOMDIR"), &written.bytes)?;

let dicomdir = read_file(&written.bytes)?;
let tree = Directory::new(&dicomdir, written.bytes.len() as u64, None);
assert!(tree.diagnostics().is_empty());
// One PATIENT, STUDY and SERIES record, and an IMAGE record for each file.
assert_eq!(tree.records().count(), 5);
let images = tree.records().filter(|r| r.known_record_type() == Some(RecordType::Image));
assert_eq!(images.count(), 2);
# std::fs::remove_dir_all(&root)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

Each record of the PATIENT, STUDY and SERIES level takes its keys from the first instance filed
under it; later instances are not compared with them, but one that contradicts how an earlier
filed its study or series (`InstanceError::Conflict`), or that is a SOP Instance already added,
is refused. The instances' other attributes, and icon images (PS3.3 §F.7), are not taken into the
records.

## Current limits

- Retired SOP Classes have no record type yet and are refused with
  `InstanceError::NoRecordType`; filing them under the type of their successor is
  [#646](https://github.com/RobertHabrich/dcmkit/issues/646).
- An instance whose patient, study or series keys differ from those of the record it is filed
  under is not reported ([#645](https://github.com/RobertHabrich/dcmkit/issues/645)).
- A Type 1 key an instance lacks is never filled in
  ([#647](https://github.com/RobertHabrich/dcmkit/issues/647)).
- Copying files into a File-set layout, and a command to write a DICOMDIR, are not there yet
  ([#648](https://github.com/RobertHabrich/dcmkit/issues/648)); icon images are not filled
  ([#649](https://github.com/RobertHabrich/dcmkit/issues/649)).
