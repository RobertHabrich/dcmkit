# De-identification

`dcmkit::deid` makes a de-identified copy of a data set or file by the Basic Application Level
Confidentiality Profile of PS3.15 (§E.2) and its options (§E.3): it removes, empties or replaces
the attributes that PS3.15 Table E.1-1 lists, and others that identify as much, at any depth, and
records that it did.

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
| `U` | each UID is replaced by a new one; class UIDs are not listed |
| `K` | it is kept; a kept sequence has its items de-identified |
| `C` | it is cleaned; only options give this code, see [below](#cleaning-needs-your-code) |

Many rows combine codes, such as `X/Z/D`: the attribute is removed unless the IOD of the data
set's SOP Class needs it, empty (Type 2) or with a value (Type 1). Private attributes are removed,
as are elements that have no place in a stored data set, such as those of group 0002.
`action_for` tells the action of a tag:

```rust
use dcmkit::deid::{Action, Options, action_for};
use dcmkit::dictionary::tags;

assert_eq!(action_for(tags::PATIENT_NAME, Options::NONE), Some(Action::Zero));
assert_eq!(action_for(tags::INSTITUTION_NAME, Options::NONE), Some(Action::RemoveOrZeroOrDummy));
assert_eq!(action_for(tags::MODALITY, Options::NONE), None, "not listed");
```

### Beyond the standard's table

Table E.1-1 leaves out attributes that identify a patient or lead back to the original, such as
Patient's Birth Date in Alternative Calendar (0010,0033) and SOP Instance UID of Concatenation
Source (0020,0242). "The Attributes listed […] may not be sufficient to guarantee confidentiality
of patient identity", says the standard (PS3.15 §E.1.1). So the library has a second table, its own.
Each row names an attribute and its **counterpart**, the attribute of Table E.1-1 it is treated as,
under every option too. In the table are dates, UIDs of instances, links, names of persons,
organizations and single devices, and the labels, descriptions and comments users write. A
Selector UI Value (0072,007F) is treated as the UID of an instance, so UIDs the standard registers,
such as a class UID, are replaced in it too.

`additional_rules` lists the rows, `additional_rule_for` finds one:

```rust
use dcmkit::deid::{Action, Deidentifier, Options, Profile, additional_rule_for, action_for};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;

let rule = additional_rule_for(tags::SEGMENT_LABEL).ok_or("in the library's table")?;
assert_eq!(rule.counterpart.name, "Annotation Group Label");
assert_eq!(rule.action(Options::NONE), Action::Dummy);
assert_eq!(action_for(tags::SEGMENT_LABEL, Options::NONE), None, "not in the standard's");

let mut dataset = Dataset::new();
dataset.set_str(tags::PATIENT_BIRTH_DATE_IN_ALTERNATIVE_CALENDAR, "Showa 45-01-02")?;
dataset.set_str(tags::SEGMENT_LABEL, "Liver of Mr. Doe")?;
let mut by_table_only = dataset.clone();
Deidentifier::new(Profile::BASIC).deidentify(&mut dataset)?;
let date = dataset.get(tags::PATIENT_BIRTH_DATE_IN_ALTERNATIVE_CALENDAR).ok_or("missing")?;
assert_eq!(date.value_len(), 0);
assert_eq!(dataset.get(tags::SEGMENT_LABEL).ok_or("missing")?.strings()?, ["DEID1"]);

// By the standard's table alone.
Deidentifier::new(Profile::BASIC.table_only()).deidentify(&mut by_table_only)?;
let label = by_table_only.get(tags::SEGMENT_LABEL).ok_or("missing")?;
assert_eq!(label.strings()?, ["Liver of Mr. Doe"]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

A label such as the "Liver" of a Segment Label (0062,0005) is replaced too, whatever it says; the
coded meaning beside it stays. To keep labels, [clean them](#cleaning-needs-your-code).

**An attribute this edition of the standard does not know is removed** (`dictionary::EDITION`):
nothing can be said of what it holds. Any other attribute in neither table is **kept as it is**,
except in a sequence whose action is `D`: there it gets a dummy too, unless it is a number, a UID, a
tag or a code string (VR CS); a Code Value (0008,0100), an SH, gets one.

`Profile::table_only` switches both off, the second table and the removal of unknown attributes. It
is for who needs exactly the standard's table, and
[leaves more to look for](#what-the-library-does-not-do).

When `deidentify` returns an error, the data set may be **de-identified in part: discard it**.

## Options

The Basic Profile removes much that a study may need. The options of PS3.15 §E.3 keep or clean
some of it; an option overrides the Basic Profile for the attributes it names. `Profile::new`
takes a set of them. An option acts on an attribute of the library's own table as on its
counterpart:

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
| `RetainUids` | §E.3.9 | keeps the UIDs, except Digital Signature UID (0400,0100) and, but for a few Content Items, UID (0040,A124): the copy then has the same SOP Instance UID as its original; links such as Retrieve URL (0008,1190) are replaced all the same |
| `RetainDeviceIdentity` | §E.3.8 | keeps what names the device, such as Station Name and Device Serial Number |
| `RetainInstitutionIdentity` | §E.3.11 | keeps the institution's name, address and department |
| `RetainPatientCharacteristics` | §E.3.7 | keeps age, sex, height, weight and the like |
| `RetainLongitudinalFullDates` | §E.3.6 | keeps the dates and times it lists as they are; Patient's Birth Date (0010,0030) is not one, and is still emptied |
| `RetainLongitudinalModifiedDates` | §E.3.6 | moves dates by a number of whole days, one per patient, so that the time between two studies stays; times of day are kept |
| `CleanDescriptors` | §E.3.5 | cleans descriptions and comments instead of removing them |
| `CleanStructuredContent` | §E.3.4 | goes through a structured report item by item, instead of replacing its text |
| `CleanGraphics` | §E.3.3 | cleans Overlay Data, Overlay Comments, Overlay Description and Overlay Label instead of removing them; graphic annotations as [below](#cleaning-needs-your-code) |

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
but the record** of the method; a `Mapping` of your own makes them useful. It is asked about the
whole value of an attribute, and only for an attribute of the
[library's own table](#beyond-the-standards-table) with several values about each. This one keeps a Study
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
// The copy ends where reading stopped, here without its Pixel Data. Its De-identification Method
// says `dcmkit: pixel data not examined` all the same: read in part, it may have had some.
file.clear_unread();
let copy = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
# let copy = dcmkit::parser::read_file(&copy)?;
# assert!(copy.dataset.get(tags::PIXEL_DATA).is_none());
# assert_eq!(copy.dataset.get(tags::PATIENT_NAME).ok_or("missing")?.value_len(), 0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Several files in one run

The files of a study refer to each other by UID, and a patient's files share a Patient ID. To
keep them together, give all of them to one `Deidentifier`. It draws replacements from its
`Mapping`, which gives the same one each time it is asked for the same original, whichever
attribute holds it.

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
codes of PS3.16 CID 7050. One more value of De-identification Method, without a code, says that the
[library's own table](#beyond-the-standards-table) was applied, and of which edition of the
standard; `Profile::table_only` leaves it out. Where the copy holds pixel data, a last value says
`dcmkit: pixel data not examined`, whatever the profile. Longitudinal Temporal Information Modified
(0028,0303) is `REMOVED`, or with an option for dates `UNMODIFIED` or `MODIFIED`:

```rust
use dcmkit::core::Vr;
use dcmkit::deid::{Deidentifier, Options, Profile, ProfileOption};
use dcmkit::dictionary::{EDITION, tags};
use dcmkit::object::{DataElement, Dataset, Value};

let mut dataset = Dataset::new();
dataset.set_str(tags::PATIENT_NAME, "Doe^John")?;
dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 64]));
let profile = Profile::new(Options::NONE.with(ProfileOption::RetainUids))?;
Deidentifier::new(profile).deidentify(&mut dataset)?;

assert_eq!(
    dataset.get(tags::DEIDENTIFICATION_METHOD).ok_or("missing")?.strings()?,
    [
        "Basic Application Confidentiality Profile",
        "Retain UIDs Option",
        &format!("dcmkit additional attributes, DICOM {EDITION}"),
        "dcmkit: pixel data not examined",
    ]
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
been removed from the Attributes and the Pixel Data", and PS3.15 §E.1.1 requires it of every
de-identifier. The library sets it without having looked at the pixel data, and
`dcmkit: pixel data not examined` is how the copy says so. The value is there for pixel data at any
depth, also where the file itself declares that nothing is burned in, and for a data set read only
in part, which may have some. A program that reads only Patient Identity Removed does not see that.
Whether `YES` holds for the image is for you to check.

## What the library does not do

**Pixel data is never looked at.** It is copied as it is, compressed or not:

- Text burned into the image stays, such as the name and date in the corner of an ultrasound
  image. So does anything a compressed image carries in its own header.
- Faces stay recognizable: a photograph, or a head CT or MR from which a face can be rendered
  (PS3.15 §E.3.2).
- An Icon Image Sequence (0088,0200) and Overlay Data (60xx,3000) are removed, with the texts of an
  overlay. An overlay in unused bits of the Pixel Data, as old files have it, stays.
- A waveform is kept, recorded speech included.
- There is no error or warning. The copy says `dcmkit: pixel data not examined`
  ([above](#how-the-method-is-recorded)), and nothing more.
- It says so for Pixel Data (7FE0,0010), Float Pixel Data (7FE0,0008) and Double Float Pixel Data
  (7FE0,0009) only. Image data elsewhere is not looked at either, and **nothing reports it**:
  - in a private element that `RetainSafePrivate` keeps, such as Frame Pixel Data (2001,xx7D) of
    `Philips Imaging DD 001`, or Acoustic Image and Footer Data (7FD1,xx01) of
    `SIEMENS Ultrasound SC2000`;
  - in the retired Variable Pixel Data (7Fxx,0010), which every profile keeps, except inside a
    sequence whose action is `D`;
  - in a value that was not read as items, where one is kept, such as an unknown attribute of VR UN
    with `Profile::table_only`.

**Which images to look at,** `PixelDataDeclaration` helps to tell: whether a data set holds pixel
data, and what it declares in Burned In Annotation (0028,0301) and Recognizable Visual Features
(0028,0302), each `Some(true)` for `YES`, `Some(false)` for `NO`, or `None`. `None` is not "no":
where the attribute is absent, the image "may or may not" have such content (PS3.3 §C.7.6.1), and
most files declare nothing. So look at every image that does not declare both `NO`. A `NO` is the
file's claim, which the library does not check. And a data set said to hold no pixel data can still
have image data in one of the other places just named: with `RetainSafePrivate`, or in old files,
look for it yourself. De-identification changes neither attribute, so you can ask the original or
the copy:

```rust
use dcmkit::core::Vr;
use dcmkit::deid::{Deidentifier, PixelDataDeclaration, Profile};
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset};

/// Whether someone has to look at the image.
fn to_look_at(dataset: &Dataset<'_>) -> bool {
    let declared = PixelDataDeclaration::of(dataset);
    let both_no = declared.burned_in_annotation == Some(false)
        && declared.recognizable_visual_features == Some(false);
    declared.present && !both_no
}

let mut dataset = Dataset::new();
let pixels = DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 64]);
dataset.insert(pixels.clone());
Deidentifier::new(Profile::BASIC).deidentify(&mut dataset)?;

// No error, and the image, with any text in it, is as it was.
assert_eq!(dataset.get(tags::PIXEL_DATA), Some(&pixels));
assert_eq!(dataset.get(tags::PATIENT_IDENTITY_REMOVED).ok_or("missing")?.strings()?, ["YES"]);
let method = dataset.get(tags::DEIDENTIFICATION_METHOD).ok_or("missing")?.strings()?;
assert_eq!(method.last().ok_or("empty")?, "dcmkit: pixel data not examined");

// It says nothing of what is in the image: look at it.
assert_eq!(PixelDataDeclaration::of(&dataset).burned_in_annotation, None);
assert!(to_look_at(&dataset));
// One `NO` is not enough: a face may still be recognizable.
dataset.set_str(tags::BURNED_IN_ANNOTATION, "NO")?;
assert!(to_look_at(&dataset));
dataset.set_str(tags::RECOGNIZABLE_VISUAL_FEATURES, "NO")?;
assert!(!to_look_at(&dataset), "if you trust what the file declares");
# Ok::<(), Box<dyn std::error::Error>>(())
```

**An attribute neither table lists is kept**, whatever it holds, and nothing warns of it. Each one
that could hold a text, a date, a UID or a link was reviewed, and kept because by its definition it
does not identify the patient or the instance:

- the maker and model of a device, its settings, techniques and algorithms, such as Manufacturer
  (0008,0070) and Convolution Kernel (0018,1210);
- names of drugs, and the species, breed or strain of an animal;
- the texts of protocols, templates and hanging protocols, which are made for any patient;
- codes with their meaning, and explanations of values, such as Window Center & Width Explanation
  (0028,1055).

What a writer puts there against the definition stays, such as a name in a Code Meaning (0008,0104).
Code strings (VR CS) and numbers were not reviewed: Content Label (0070,0080), which a user
can choose, stays. And the review may have erred. So list the texts that are left and look at them:

```rust
use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{Deidentifier, Options, Profile, action_for, additional_action_for};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, Value};

/// The texts neither table lists, items included.
fn unlisted(dataset: &Dataset<'_>, found: &mut Vec<(Tag, String)>) {
    for element in dataset.iter() {
        if let Value::Sequence(items) = &element.value {
            items.iter().for_each(|item| unlisted(item, found));
        }
        let text = matches!(
            element.vr,
            Vr::Cs | Vr::Lo | Vr::Lt | Vr::Pn | Vr::Sh | Vr::St | Vr::Uc | Vr::Ur | Vr::Ut | Vr::Un
        );
        let listed = action_for(element.tag, Options::NONE)
            .or_else(|| additional_action_for(element.tag, Options::NONE));
        if text && listed.is_none() {
            let text = match element.strings_in(dataset.character_set()) {
                Ok(values) => values.join("\\"),
                // No text of the character set, or of unknown VR (UN): its bytes.
                Err(_) => {
                    String::from_utf8_lossy(element.value_bytes().unwrap_or_default()).into_owned()
                }
            };
            found.push((element.tag, text));
        }
    }
}

let mut dataset = Dataset::new();
dataset.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
dataset.set_str(tags::MANUFACTURER, "ACME")?;
dataset.set_str(tags::STUDY_DESCRIPTION, "CT chest, Mr. Doe")?;
let unknown = DataElement::bytes(tags::CONVOLUTION_KERNEL, Vr::Un, b"B30, Doe".to_vec());
dataset.insert(unknown);
dataset
    .push_item(tags::ANATOMIC_REGION_SEQUENCE, Dataset::new())?
    .set_str(tags::CODE_MEANING, "Chest of Mr. Doe")?; // no meaning of a code
Deidentifier::new(Profile::BASIC).deidentify(&mut dataset)?;

let mut found = Vec::new();
unlisted(&dataset, &mut found);
assert!(found.contains(&(tags::MANUFACTURER, "ACME".into())));
assert!(found.contains(&(tags::CODE_MEANING, "Chest of Mr. Doe".into())));
assert!(found.contains(&(tags::CONVOLUTION_KERNEL, "B30, Doe".into())));
assert!(!found.iter().any(|(tag, _)| *tag == tags::STUDY_DESCRIPTION), "removed");
// Look, and remove what should not go out.
dataset.remove(tags::CONVOLUTION_KERNEL);
if let Some(item) = dataset.item_mut(tags::ANATOMIC_REGION_SEQUENCE, 0) {
    item.remove(tags::CODE_MEANING);
}
found.clear();
unlisted(&dataset, &mut found);
assert!(!found.iter().any(|(_, text)| text.contains("Doe")));
# Ok::<(), Box<dyn std::error::Error>>(())
```

With `Profile::table_only` the attributes of the [library's own table](#beyond-the-standards-table)
stay too, and those this edition of the standard does not know: finding them is then up to you.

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
- `RetainLongitudinalModifiedDates` moves the dates either table gives to this option; times of day
  stay. An original date left beside a moved one gives away the shift, and with it all dates of the
  patient: look for one in free text, private attributes kept, and UIDs with a time stamp.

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
