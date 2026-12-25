# De-identification

`dcmkit::deid` makes a de-identified copy of a data set or file by the Basic Application Level
Confidentiality Profile of PS3.15 (§E.2) and its options (§E.3): it removes, empties or replaces
the attributes that PS3.15 Table E.1-1 lists, at any depth, and records that it did.

That lowers the risk that a patient is recognized; it does not rule it out. The standard says so
itself: conformance to the profile "does not necessarily guarantee confidentiality", and "It is
the responsibility of the de-identifier to ensure that all identifying information is removed"
(PS3.15 §E.1.1). Text burned into the image, for one, stays. Read
[What the library does not do](#what-the-library-does-not-do) before a file leaves your hands.

## De-identifying a data set

A `Deidentifier` applies a `Profile` to data sets, in place. `Profile::BASIC` is the profile
without options:

```rust
use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{Deidentifier, Profile};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};

let mut dataset = Dataset::new();
dataset.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
dataset.set_uid(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1.2")?;
dataset.set_str(tags::MODALITY, "CT")?;
dataset.set_str(tags::PATIENT_NAME, "Doe^John")?;
dataset.set_str(tags::PATIENT_ID, "PAT-0001")?;
dataset.set_str(tags::PATIENT_AGE, "042Y")?;
dataset.set_str(tags::STUDY_DATE, "20240301")?;
dataset.set_str(tags::STUDY_DESCRIPTION, "CT chest, Mr. Doe")?;
// A private block: its creator, and an element in it.
dataset.insert(DataElement::bytes(Tag::new(0x0009, 0x0010), Vr::Lo, &b"ACME 1.1"[..]));
dataset.insert(DataElement::bytes(Tag::new(0x0009, 0x1001), Vr::Lo, &b"Doe "[..]));

let mut deidentifier = Deidentifier::new(Profile::BASIC);
deidentifier.deidentify(&mut dataset)?;

let text = |tag| -> Option<Vec<String>> {
    let values = dataset.get(tag)?.strings().ok()?;
    Some(values.iter().map(ToString::to_string).collect())
};
// Emptied: a CT image has to have these attributes, but they may be empty.
assert_eq!(dataset.get(tags::PATIENT_NAME).ok_or("missing")?.value_len(), 0);
assert_eq!(dataset.get(tags::STUDY_DATE).ok_or("missing")?.value_len(), 0);
// Removed.
assert!(dataset.get(tags::PATIENT_AGE).is_none());
assert!(dataset.get(tags::STUDY_DESCRIPTION).is_none());
assert!(!dataset.iter().any(|element| element.tag.is_private()));
// Replaced.
assert_eq!(text(tags::PATIENT_ID), Some(vec!["DEID1".into()]));
assert_ne!(text(tags::STUDY_INSTANCE_UID), Some(vec!["1.2.826.0.1.3680043.9.9999.1.2".into()]));
// Kept, and recorded.
assert_eq!(text(tags::MODALITY), Some(vec!["CT".into()]));
assert_eq!(text(tags::PATIENT_IDENTITY_REMOVED), Some(vec!["YES".into()]));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Each attribute of Table E.1-1 has an action code (PS3.15 Table E.1-1a):

| Code | What happens |
|------|--------------|
| `X` | the attribute is removed, a sequence with all its items |
| `Z` | it is emptied; Patient ID (0010,0020) gets a dummy instead, so that the instances of one patient stay together |
| `D` | it gets a dummy: a made-up text such as `DEID7`, a fixed date or number (`19000101`, `0`), or a new UID |
| `U` | each UID is replaced by a new one; class UIDs are not listed, nor are [some that name instances](#what-the-library-does-not-do) |
| `K` | it is kept; a kept sequence has its items de-identified |
| `C` | it is cleaned; only options give this code, see [below](#cleaning-needs-your-code) |

Many rows combine codes, such as `X/Z/D`: the attribute is removed unless the IOD of the data
set's SOP Class needs it, empty (Type 2) or with a value (Type 1). Private attributes are removed,
as are elements that have no place in a stored data set, such as those of group 0002.
**An attribute the table does not list is kept as it is**, except in a sequence whose action is
`D`: there it gets a dummy too, unless it is a number, a UID, a tag or a code string (VR CS); a
Code Value (0008,0100), an SH, gets one. `action_for` tells the action of a tag:

```rust
use dcmkit::deid::{Action, Options, action_for};
use dcmkit::dictionary::tags;

assert_eq!(action_for(tags::PATIENT_NAME, Options::NONE), Some(Action::Zero));
assert_eq!(action_for(tags::INSTITUTION_NAME, Options::NONE), Some(Action::RemoveOrZeroOrDummy));
assert_eq!(action_for(tags::MODALITY, Options::NONE), None, "not listed: kept");
```

When `deidentify` returns an error, the data set may be **de-identified in part: discard it**.

## Options

The Basic Profile removes much that a study may need. The options of PS3.15 §E.3 keep or clean
some of it; an option overrides the Basic Profile for the attributes it names. `Profile::new`
takes a set of them:

```rust
use dcmkit::deid::{Deidentifier, Options, Profile, ProfileError, ProfileOption};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;

let options = Options::NONE
    .with(ProfileOption::RetainPatientCharacteristics)
    .with(ProfileOption::RetainLongitudinalModifiedDates);
let mut deidentifier = Deidentifier::new(Profile::new(options)?);

let mut dataset = Dataset::new();
dataset.set_str(tags::PATIENT_ID, "PAT-0001")?;
dataset.set_str(tags::PATIENT_AGE, "042Y")?;
dataset.set_str(tags::STUDY_DATE, "20240301")?;
dataset.set_str(tags::STUDY_TIME, "101500")?;
deidentifier.deidentify(&mut dataset)?;
assert_eq!(dataset.get(tags::PATIENT_AGE).ok_or("missing")?.strings()?, ["042Y"]);
// The date is moved, by the same number of days for all of this patient's dates.
let date = dataset.get(tags::STUDY_DATE).ok_or("missing")?.strings()?;
assert!(date[0].as_ref() <= "20230302", "at least 365 days back");
assert_eq!(dataset.get(tags::STUDY_TIME).ok_or("missing")?.strings()?, ["101500"]);

// Dates cannot be both kept and moved.
let both = options.with(ProfileOption::RetainLongitudinalFullDates);
assert!(matches!(Profile::new(both), Err(ProfileError::ConflictingOptions(..))));
# Ok::<(), Box<dyn std::error::Error>>(())
```

| `ProfileOption` | PS3.15 | What it does |
|-----------------|--------|--------------|
| `RetainSafePrivate` | §E.3.10 | keeps the private attributes of Table E.3.10-1, with their Private Creators; all others are still removed |
| `RetainUids` | §E.3.9 | keeps the UIDs, except Digital Signature UID (0400,0100) and, but for a few Content Items, UID (0040,A124): the copy then has the same SOP Instance UID as its original |
| `RetainDeviceIdentity` | §E.3.8 | keeps what names the device, such as Station Name and Device Serial Number |
| `RetainInstitutionIdentity` | §E.3.11 | keeps the institution's name, address and department |
| `RetainPatientCharacteristics` | §E.3.7 | keeps age, sex, height, weight and the like |
| `RetainLongitudinalFullDates` | §E.3.6 | keeps the dates and times it lists as they are; Patient's Birth Date (0010,0030) is not one, and is still emptied |
| `RetainLongitudinalModifiedDates` | §E.3.6 | moves dates by a number of whole days, one per patient, so that the time between two studies stays; times of day are kept |
| `CleanDescriptors` | §E.3.5 | cleans descriptions and comments instead of removing them |
| `CleanStructuredContent` | §E.3.4 | goes through a structured report item by item, instead of replacing its text |
| `CleanGraphics` | §E.3.3 | cleans Overlay Data and Overlay Comments instead of removing them; graphic annotations as [below](#cleaning-needs-your-code) |

`Profile::new` refuses one combination, the two options for dates, which PS3.15 §E.3.6 makes
mutually exclusive. Every other set is accepted. The two options of the standard that change
pixel data, Clean Pixel Data (§E.3.1) and Clean Recognizable Visual Features (§E.3.2), are not
supported and have no `ProfileOption`.

An option that retains information raises the risk of recognition (PS3.15 §E.1.1). What it keeps
is kept as it is; nothing looks into the value.

### Cleaning needs your code

To clean a text is to keep what is useful in it and drop what identifies, and the library cannot
tell the two apart. It asks `Mapping::clean`, which by default gives no answer, and then applies
the action of the Basic Profile. So **`CleanDescriptors` and `CleanGraphics` alone change nothing
but the record** of the method; a `Mapping` of your own makes them useful. This one keeps a Study
Description only if it is on a list of known ones:

```rust
use dcmkit::core::{Tag, Uid, Vr};
use dcmkit::deid::{
    Deidentifier, Mapping, MappingError, MemoryMapping, Options, Profile, ProfileOption,
};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;

struct KnownDescriptions(MemoryMapping);

impl Mapping for KnownDescriptions {
    fn clean(&mut self, tag: Tag, _: Vr, value: &[u8]) -> Result<Option<String>, MappingError> {
        const KNOWN: [&str; 2] = ["CT chest", "CT abdomen"];
        let known = KNOWN.into_iter().find(|known| known.as_bytes() == value);
        Ok(known.filter(|_| tag == tags::STUDY_DESCRIPTION).map(str::to_owned))
    }
    // The rest as the default does it.
    fn uid(&mut self, original: &str) -> Result<Uid, MappingError> {
        self.0.uid(original)
    }
    fn dummy(&mut self, vr: Vr, original: &[u8]) -> Result<String, MappingError> {
        self.0.dummy(vr, original)
    }
    fn date_shift(&mut self, patient_id: &[u8]) -> Result<i32, MappingError> {
        self.0.date_shift(patient_id)
    }
}

let profile = Profile::new(Options::NONE.with(ProfileOption::CleanDescriptors))?;
let mut deidentifier =
    Deidentifier::with_mapping(profile, KnownDescriptions(MemoryMapping::new()));
let mut described = |text: &str| -> Result<Option<String>, Box<dyn std::error::Error>> {
    let mut dataset = Dataset::new();
    dataset.set_str(tags::STUDY_DESCRIPTION, text)?;
    deidentifier.deidentify(&mut dataset)?;
    let description = dataset.get(tags::STUDY_DESCRIPTION);
    Ok(description.map(|e| e.strings()).transpose()?.map(|values| values[0].to_string()))
};
assert_eq!(described("CT chest")?.as_deref(), Some("CT chest"));
assert_eq!(described("CT chest, Mr. Doe")?, None, "removed, as by the Basic Profile");
# Ok::<(), Box<dyn std::error::Error>>(())
```

`clean` is asked for values, not for sequences: a Graphic Annotation Sequence (0070,0001) gets the
Basic Profile's action with `CleanGraphics` too
([#294](https://github.com/RobertHabrich/dcmkit/issues/294)). A few attributes of
`RetainDeviceIdentity` and `RetainPatientCharacteristics` are to be cleaned rather than kept, such
as Station AE Title (0008,0055) and Allergies (0010,2110); without an answer they go as well.

## De-identifying a file

A file holds more than its data set: a 128-byte preamble, which may hold anything, and the File
Meta Information, which can name the systems the file came from. Two methods handle all of it.
`deidentify_bytes` takes the bytes of a file and returns those of the copy:

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
use dcmkit::deid::{Deidentifier, Profile};
use dcmkit::dictionary::tags;
use dcmkit::parser::{EditOptions, ReadOptions, read_file};

# let dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
#     .patient_name("Doe^John")
#     .build()?;
# let file = DicomFile::new(FileMeta::default(), dataset);
# let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
let mut deidentifier = Deidentifier::new(Profile::BASIC);
let copy = deidentifier.deidentify_bytes(&bytes, &ReadOptions::new(), &EditOptions::new())?;

let file = read_file(&copy)?;
assert_eq!(file.dataset.get(tags::PATIENT_NAME).ok_or("missing")?.value_len(), 0);
// Name the copy by its new SOP Instance UID, not after the original.
let uid = file.dataset.get(tags::SOP_INSTANCE_UID).ok_or("missing")?.strings()?;
let name = format!("{}.dcm", uid[0]);
assert!(name.starts_with("2.25."));
# Ok::<(), Box<dyn std::error::Error>>(())
```

`deidentify_file` takes a `DicomFile` already read, changes it in memory, and leaves writing it to
you:

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
use dcmkit::deid::{Deidentifier, Profile};
use dcmkit::dictionary::tags;
use dcmkit::encoding::TransferSyntax;
use dcmkit::parser::{WriteOptions, read_file, write_file};

# let dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
#     .build()?;
# let mut file = DicomFile::new(FileMeta::default(), dataset);
# file.preamble[..8].copy_from_slice(b"Doe^John");
# let explicit = TransferSyntax::ExplicitVrLittleEndian;
# let bytes = write_file(&file, explicit, WriteOptions::pass_through())?.bytes;
let mut file = read_file(&bytes)?;
assert_eq!(&file.preamble[..8], b"Doe^John");
Deidentifier::new(Profile::BASIC).deidentify_file(&mut file)?;
assert_eq!(file.preamble, [0; 128]);

let copy = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
// The File Meta Information names the new instance.
let copy = read_file(&copy)?;
let in_meta = copy.meta.elements().get(tags::MEDIA_STORAGE_SOP_INSTANCE_UID).ok_or("missing")?;
let in_dataset = copy.dataset.get(tags::SOP_INSTANCE_UID).ok_or("missing")?;
assert_eq!(in_meta.strings()?, in_dataset.strings()?);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Both zero the preamble and keep of the File Meta Information only its version, the SOP Class and
Instance UIDs and the transfer syntax, with this library as the implementation. They differ in
the rest of the file:

- **`deidentify_bytes`** changes only what the profile changes and copies every other byte, as
  [`edit_file`](writing.md#editing-a-file-without-rewriting-it) does. Take it for files from
  elsewhere: a defect of the original is still in the copy, and what cannot be read to its end is
  refused. A deflated data set is compressed anew.
- **`deidentify_file`** followed by `write_file` writes the whole file anew. Take it where the file
  is changed or converted anyway. `deidentify` alone is for a data set that is in no file: it
  leaves a file's preamble and File Meta Information as they are.

### What is refused

`deidentify_bytes` returns the whole copy or an error, never a file de-identified in part. After an
error from `deidentify_file` the `DicomFile` may be just that, with the preamble and File Meta
Information of the original: discard it.

| `DeidError` | Why | What to do |
|-------------|-----|------------|
| `Directory` | the file is a DICOMDIR, which repeats the names and IDs of the files it lists | leave it out, and [build a new one](dicomdir.md) from the copies |
| `Unreadable` | reading stops at a defect, such as a truncation, and what follows is not seen | get an intact file, or keep only what can be read, as below |
| `Unrepresented` | an element is there twice in one data set, and only one of the two would be seen | `read_file` and `deidentify_file`: the file written holds the last of them only |
| `Edit` | the input is no DICOM file, its transfer syntax is not supported or not named, or a replacement does not fit | see the `EditError`; `ReadOptions::with_allow_raw` admits a bare data set, `EditOptions::with_transfer_syntax` names the transfer syntax |
| `Deferred` | a value was [left unread](reading.md#reading-the-headers-only) and its action needs it; not from `deidentify_bytes`, which reads all | `Dataset::load_deferred` first |
| `NotASequence` | an earlier De-identification Method Code Sequence (0012,0064) was not read as items | inspect the file |
| `Mapping`, `Set` | the `Mapping` failed, or gave a value the element cannot hold | correct the `Mapping` |

`deidentify` and `deidentify_file` give the same errors but `Unreadable`, `Unrepresented` and
`Edit`, which are about bytes. A file cut short, for which a new transfer is not to be had, can be
read as far as it goes ([The recovering read](reading.md#the-recovering-read)):

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, FileMeta};
use dcmkit::deid::{DeidError, Deidentifier, Profile};
use dcmkit::parser::{EditOptions, ReadOptions, WriteOptions, read_file_recovering, write_file};

# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
#     .patient_name("Doe^John")
#     .build()?;
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 1024]));
# let file = DicomFile::new(FileMeta::default(), dataset);
# let explicit = TransferSyntax::ExplicitVrLittleEndian;
# let mut bytes = write_file(&file, explicit, WriteOptions::new())?.bytes;
# bytes.truncate(bytes.len() - 100);
let mut deidentifier = Deidentifier::new(Profile::BASIC);
let refused = deidentifier.deidentify_bytes(&bytes, &ReadOptions::new(), &EditOptions::new());
assert!(matches!(refused, Err(DeidError::Unreadable { .. })));

let mut file = read_file_recovering(&bytes, ReadOptions::new())?.file;
deidentifier.deidentify_file(&mut file)?;
file.clear_unread(); // The copy ends where reading stopped, here without its Pixel Data.
let copy = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
# let copy = dcmkit::parser::read_file(&copy)?;
# assert!(copy.dataset.get(tags::PIXEL_DATA).is_none());
# assert_eq!(copy.dataset.get(tags::PATIENT_NAME).ok_or("missing")?.value_len(), 0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Several files in one run

The files of a study refer to each other by UID, and a patient's files share a Patient ID. To
keep them together, give all of them to one `Deidentifier`. It draws replacements from its
`Mapping`, which gives the same one each time it is asked for the same original. That holds for the
UIDs the table lists; a reference in [another attribute](#what-the-library-does-not-do) still
names the original.

```rust
use dcmkit::deid::{Deidentifier, Profile};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;

let image = |study: &str, patient: &str| -> Result<Dataset<'static>, Box<dyn std::error::Error>> {
    let mut dataset = Dataset::new();
    dataset.set_uid(tags::STUDY_INSTANCE_UID, study)?;
    dataset.set_str(tags::PATIENT_ID, patient)?;
    Ok(dataset)
};
let text = |dataset: &Dataset<'_>, tag| -> Result<String, Box<dyn std::error::Error>> {
    Ok(dataset.get(tag).ok_or("missing")?.strings()?[0].to_string())
};

let mut run = Deidentifier::new(Profile::BASIC);
let mut first = image("1.2.826.0.1.3680043.9.9999.1.2", "PAT-0001")?;
let mut second = first.clone();
run.deidentify(&mut first)?;
run.deidentify(&mut second)?;
let study = text(&first, tags::STUDY_INSTANCE_UID)?;
assert_eq!(text(&second, tags::STUDY_INSTANCE_UID)?, study, "one study still");
assert_eq!(text(&first, tags::PATIENT_ID)?, "DEID1");

// Another run knows nothing of the first: the same study gets another UID ...
let mut other_run = Deidentifier::new(Profile::BASIC);
let mut again = image("1.2.826.0.1.3680043.9.9999.1.2", "PAT-0001")?;
other_run.deidentify(&mut again)?;
assert_ne!(text(&again, tags::STUDY_INSTANCE_UID)?, study);
// ... and another patient can get the same dummy ID.
let mut other_run = Deidentifier::new(Profile::BASIC);
let mut other_patient = image("1.2.826.0.1.3680043.9.9999.7.1", "PAT-0002")?;
other_run.deidentify(&mut other_patient)?;
assert_eq!(text(&other_patient, tags::PATIENT_ID)?, "DEID1");

// The mapping of a run can go on in a `Deidentifier` made later.
let mut continued = Deidentifier::with_mapping(Profile::BASIC, run.into_mapping());
let mut third = image("1.2.826.0.1.3680043.9.9999.1.2", "PAT-0001")?;
continued.deidentify(&mut third)?;
assert_eq!(text(&third, tags::STUDY_INSTANCE_UID)?, study);
# Ok::<(), Box<dyn std::error::Error>>(())
```

The default, `MemoryMapping`, replaces a UID by a random one (`2.25.…`), a text by `DEID` and a
number counted up from 1 across the run, and moves a patient's dates back by a random number of
days, from 365 to 3650. Two things follow from its counting from 1:

- **Do not merge the output of two runs** that each had a new `MemoryMapping`: their `DEID1` are
  different patients.
- To de-identify files of one patient on different days, the mapping has to outlive the process.
  `MemoryMapping` cannot be saved yet
  ([#297](https://github.com/RobertHabrich/dcmkit/issues/297)); implement `Mapping` over a store of
  your own, such as a database, with the four methods shown
  [above](#cleaning-needs-your-code).

Texts are mapped by VR and value: the same text gets one dummy as an LO and another as an SH. A
patient is a Patient ID (0010,0020), nothing else: the same ID from two hospitals becomes one
patient, a patient with two IDs becomes two, and all files without an ID share one date shift.

**The mapping leads back from each copy to its original.** Whoever has it can undo the
replacements, so keep it as carefully as the originals, or drop it when the run is done. The
`{:?}` output of a `MemoryMapping`, and of a `Deidentifier` that holds one, prints the original
values: keep it out of logs.

## How the method is recorded

Every data set de-identified says so (PS3.15 §E.1.1, PS3.3 §C.7.1.1): Patient Identity Removed
(0012,0062) is `YES`, and the profile and each option selected are named in De-identification
Method (0012,0063), as text, and in De-identification Method Code Sequence (0012,0064), by the
codes of PS3.16 CID 7050. Longitudinal Temporal Information Modified (0028,0303) is `REMOVED`, or
with an option for dates `UNMODIFIED` or `MODIFIED`:

```rust
use dcmkit::deid::{Deidentifier, Options, Profile, ProfileOption};
use dcmkit::dictionary::tags;
use dcmkit::object::{Dataset, Value};

let mut dataset = Dataset::new();
dataset.set_str(tags::PATIENT_NAME, "Doe^John")?;
let profile = Profile::new(Options::NONE.with(ProfileOption::RetainUids))?;
Deidentifier::new(profile).deidentify(&mut dataset)?;

assert_eq!(
    dataset.get(tags::DEIDENTIFICATION_METHOD).ok_or("missing")?.strings()?,
    ["Basic Application Confidentiality Profile", "Retain UIDs Option"]
);
let sequence = dataset.get(tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE).ok_or("missing")?;
let Value::Sequence(items) = &sequence.value else { panic!("a sequence") };
let mut codes = Vec::new();
for item in items {
    codes.push(item.get(tags::CODE_VALUE).ok_or("missing")?.strings()?[0].to_string());
}
assert_eq!(codes, ["113100", "113110"]);
let dates = dataset.get(tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED).ok_or("missing")?;
assert_eq!(dates.strings()?, ["REMOVED"]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

What an earlier de-identification recorded stays, before the new entries. The record names what
was selected, not what was found: a Clean option is recorded even if there was nothing to clean,
or no `Mapping` to clean it.

`YES` is a strong statement. PS3.3 §C.7.1.1 defines it as "The true identity of the Patient has
been removed from the Attributes and the Pixel Data", and the library, which sets it, has not
looked at the Pixel Data. Whether it holds is for you to check.

## What the library does not do

**Pixel data is never looked at.** It is copied as it is, compressed or not:

- Text burned into the image stays, such as the name and date in the corner of an ultrasound
  image. So does anything a compressed image carries in its own header.
- Faces stay recognizable: a photograph, or a head CT or MR from which a face can be rendered
  (PS3.15 §E.3.2).
- An Icon Image Sequence (0088,0200), Overlay Data (60xx,3000) and Overlay Comments (60xx,4000)
  are removed. An overlay in unused bits of the Pixel Data, as old files have it, stays, and so do
  the free texts Overlay Description (60xx,0022) and Overlay Label (60xx,1500).
- A waveform is kept, recorded speech included.
- Nothing warns of what stays. Burned In Annotation (0028,0301) and Recognizable Visual Features
  (0028,0302) are neither used nor changed; and where they are absent, the image "may or may not"
  have them (PS3.3 §C.7.6.1).

```rust
use dcmkit::core::Vr;
use dcmkit::deid::{Deidentifier, Profile};
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset};

let mut dataset = Dataset::new();
dataset.set_str(tags::BURNED_IN_ANNOTATION, "YES")?;
let pixels = DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 64]);
dataset.insert(pixels.clone());
Deidentifier::new(Profile::BASIC).deidentify(&mut dataset)?;

// No error, and the image, with the text in it, is as it was.
assert_eq!(dataset.get(tags::PIXEL_DATA), Some(&pixels));
assert_eq!(dataset.get(tags::BURNED_IN_ANNOTATION).ok_or("missing")?.strings()?, ["YES"]);
assert_eq!(dataset.get(tags::PATIENT_IDENTITY_REMOVED).ok_or("missing")?.strings()?, ["YES"]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

**Attributes the table does not list are kept**, whatever they hold, and nothing warns of them:

- Dates of birth and death: Patient's Birth Date and Patient's Death Date in Alternative Calendar
  (0010,0033) and (0010,0034).
- UIDs that name original instances, such as SOP Instance UID of Concatenation Source (0020,0242)
  and Multi-frame Source SOP Instance UID (0008,1167). They lead back to the original, and no
  longer match the copies.
- Free text and links, such as Document Title (0042,0010), RT Image Description (3002,0004),
  Segment Description (0062,0006) and Retrieve URL (0008,1190).
- Attributes this edition of the standard does not know. One that is a sequence encoded as UN does
  not have its items gone through.

List what is left, look at it, and remove what should not go out, from items too:

```rust
use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{Deidentifier, Options, Profile, action_for};
use dcmkit::dictionary::{self, tags, uids};
use dcmkit::object::{Dataset, Value};

/// The texts, and the UIDs the standard does not register, that Table E.1-1 does not list.
fn unlisted(dataset: &Dataset<'_>, found: &mut Vec<Tag>) {
    for element in dataset.iter() {
        let suspect = match (&element.value, element.vr) {
            (Value::Sequence(items), _) => {
                items.iter().for_each(|item| unlisted(item, found));
                false
            }
            (_, Vr::Ui) => !element.strings().is_ok_and(|values| {
                values.iter().all(|value| dictionary::uid(value).is_some())
            }),
            (_, vr) => matches!(
                vr,
                Vr::Lo | Vr::Lt | Vr::Pn | Vr::Sh | Vr::St | Vr::Uc | Vr::Un | Vr::Ur | Vr::Ut
            ),
        };
        if suspect && action_for(element.tag, Options::NONE).is_none() {
            found.push(element.tag);
        }
    }
}

/// Removes `tag` from `dataset` and its items.
fn remove(dataset: &mut Dataset<'_>, tag: Tag) {
    dataset.remove(tag);
    let held: Vec<Tag> = dataset.iter().map(|element| element.tag).collect();
    for sequence in held {
        let mut index = 0;
        while let Some(item) = dataset.item_mut(sequence, index) {
            remove(item, tag);
            index += 1;
        }
    }
}

let mut dataset = Dataset::new();
dataset.set_uid(tags::SOP_CLASS_UID, uids::SEGMENTATION_STORAGE)?;
dataset.set_str(tags::PATIENT_BIRTH_DATE_IN_ALTERNATIVE_CALENDAR, "Showa 45-01-02")?;
let source = "1.2.826.0.1.3680043.9.9999.1";
dataset.set_uid(tags::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE, source)?;
dataset
    .push_item(tags::SEGMENT_SEQUENCE, Dataset::new())?
    .set_str(tags::SEGMENT_DESCRIPTION, "Liver of Mr. Doe")?;
Deidentifier::new(Profile::BASIC).deidentify(&mut dataset)?;

let mut found = Vec::new();
unlisted(&dataset, &mut found);
let left = [
    tags::PATIENT_BIRTH_DATE_IN_ALTERNATIVE_CALENDAR,
    tags::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE,
    tags::SEGMENT_DESCRIPTION,
];
assert!(left.iter().all(|tag| found.contains(tag)));
assert!(!found.contains(&tags::SOP_CLASS_UID), "a UID of the standard");
for tag in left {
    remove(&mut dataset, tag);
}
found.clear();
unlisted(&dataset, &mut found);
assert!(!left.iter().any(|tag| found.contains(tag)));
# Ok::<(), Box<dyn std::error::Error>>(())
```

**The options leave work to you:**

- Free text is cleaned only by a `Mapping` of your own ([above](#cleaning-needs-your-code)).
- With `CleanStructuredContent`, a Content Item whose concept name is not in PS3.15 Table E.3.4-1
  keeps its text, names in it included: Finding (121071, DCM) is in the table, Impression
  (121073, DCM) is not, nor is any private code. Without the option all text of a report's
  Content Items is replaced by dummies. Retired concept codes, such as those of SNOMED-RT, are not
  recognized either ([#316](https://github.com/RobertHabrich/dcmkit/issues/316)).
- `RetainSafePrivate` goes by Table E.3.10-1 alone, a sample whose entries "Vendors do not
  guarantee" to be safe (PS3.15 §E.3.10). What a file itself declares safe, in its Private Data
  Element Characteristics Sequence (0008,0300), is not taken into account, and the values kept are
  not checked.
- `RetainLongitudinalModifiedDates` moves the dates the table lists; times of day stay. An original
  date left beside a moved one gives away the shift, and with it all dates of the patient: look for
  one in unlisted attributes, free text, private attributes kept, and UIDs with a time stamp.

**What is around the file is yours:**

- File names and directory names, which often hold a name or an ID. The library names no file.
- An old DICOMDIR among the copies: it has to go (PS3.15 §E.1.1).
- The mapping, logs, and any list of which copy came from which original.

**And also:**

- The original is not put into the copy in encrypted form, and there is no function to re-identify
  it. An Encrypted Attributes Sequence (0400,0500) (PS3.15 §E.1.1) the input has is kept.
- An encapsulated document, such as a PDF, is not cleaned but replaced by two zero bytes: the copy
  has no document. Digital signatures are removed.
- The copy is not checked against its IOD. For a SOP Class the library has no IOD for, such as a
  private one, it cannot know which attributes are needed: those of a combined code are removed,
  or emptied for `Z/D`. [`validate_file`](validation.md) tells what a copy lacks.
- An application that claims conformance to the profile has to describe in its Conformance
  Statement what it does, cleaning included (PS3.15 §E.1.3). That is not written for you.
- There is no `dcmkit` command for de-identification yet
  ([#851](https://github.com/RobertHabrich/dcmkit/issues/851)).

So look at the copies, images included, before you pass them on. PS3.15 §E.1.1 also points out that
national and local regulations may ask for more than the profile does; the library does not tell
whether a copy meets them.
