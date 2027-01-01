# Validation

`dcmkit::validate` checks a data set against the Information Object Definition (IOD) of its SOP
Class: the modules PS3.3 Annex A lists for it, and the attributes of each module with their type
(PS3.5 §7.4). The IOD comes from the data set's SOP Class UID (0008,0016):

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::Dataset;
use dcmkit::validate::{Rule, Severity, validate};

let mut dataset = Dataset::new();
dataset.set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
dataset.set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")?;
dataset.set_str(tags::PATIENT_ID, "")?;

let report = validate(&dataset);
assert_eq!(report.iod.map(|iod| iod.name), Some("CT Image IOD"));
for finding in &report.findings {
    if finding.severity == Severity::Error {
        println!("{finding}"); // e.g. "V0103 error (0010,0010): Patient's Name (0010,0010), …"
    }
}
// Patient ID is Type 2: present and empty is fine. Patient's Name, Type 2 too, is absent.
assert!(!report.findings.iter().any(|f| f.path.to_string() == "(0010,0020)"));
assert!(report.findings.iter().any(|f| f.rule == Rule::TypeTwoAbsent));
# Ok::<(), Box<dyn std::error::Error>>(())
```

`validate_against` takes the IOD instead, from `dcmkit::iod`. A SOP Class UID that names no IOD
of the tables gives one warning: `V0009` for a retired SOP Class of the standard, whose IOD the
pinned edition keeps only as a stub ("Retired. See PS3.3-1993"), naming the SOP Class that
replaced it per PS3.4 Table B.6-1 where there is one (`dcmkit::iod::replacement_sop_class`);
`V0002` for a private or non-storage SOP Class. Only the checks that need no IOD follow, those of
the VRs, VMs and value formats, and of the Photometric Interpretation against the transfer syntax
(below): a retired SOP Class is never validated against the IOD of its
replacement, which postdates it; `validate_against` with that IOD does so on request.

A file read from disk is validated with `validate_file`, which takes the whole `DicomFile`: when
its data set has no SOP Class UID (0008,0016), as a DICOMDIR has none, the IOD comes from the
Media Storage SOP Class UID (0002,0002) of the File Meta Information, which identifies the SOP
Class of the data set (PS3.10 §7.1). When both are there and differ, the report begins with an
error, `V0004`, about (0002,0002), and the data set is validated as its own (0008,0016) says.

`validate_file` checks the File Meta Information too: the values of its elements against the
formats of their VRs, as those of the data set (`V0301` to `V0305`, below), under the Default
Character Repertoire, since no Specific Character Set (0008,0005) applies to it; and its File
Meta Information Version (0002,0001), when present, against PS3.10 §7.1 (Table 7.1-1). That is
two bytes, `00\01` in version 1; a reader may interpret the File Meta Information as that version
when bit 0 of the second byte is set, and "All other bits shall not be checked". How the File
Meta Information was encoded is a matter of the bytes read, which the elements in memory do not
keep: `V0007` and `V0008` come from the warnings the read left in `file.warnings`
(`FileMetaNotExplicitVrLittleEndian`, `FileMetaGroupLengthMismatch`), the latter only while the
File Meta Information still holds (0002,0000) with the value the warning declares. A file built
in memory has none: the writer encodes its File Meta Information in Explicit VR Little Endian,
with a Group Length of its own:

| Rule | Severity | What |
|------|----------|------|
| `V0005` | `Error` | the File Meta Information Version (0002,0001) is not two bytes, or bit 0 of its second byte is clear: `01\00` and `00\00` are reported, `00\01` and `00\25` are not |
| `V0006` | `Error` | the file has no Part-10 header: it was read as a bare data set, without the File Preamble and DICM Prefix that PS3.10 Table 7.1-1 makes Type 1 |
| `V0007` | `Error` | the File Meta Information was read in Implicit VR Little Endian, where PS3.10 §7.1 has it "encoded using the Explicit VR Little Endian Transfer Syntax" whatever the data set's; with the empty path |
| `V0008` | `Error` | the File Meta Information Group Length (0002,0000) is not the byte count of the group after it (PS3.10 Table 7.1-1): the group, read up to the first element of another group, does not end where it says |

The elements of the File Meta Information are checked by their types in PS3.10 Table 7.1-1 as the
data set's attributes are by theirs, with the same rules and the clause `PS3.10 §7.1`: (0002,0001),
(0002,0002), (0002,0003), (0002,0010) and (0002,0012) absent are a `V0101`, present without a
value a `V0102`; Private Information (0002,0102) is required as Type 1 when Private Information
Creator UID (0002,0100) is present, and a `V0108` when it is not. The File Meta Information Group
Length (0002,0000) only says where the group ends: the reader drops it from an intact Explicit VR
group of a Part-10 file, and keeps the group whole otherwise, read damaged (a warning says how) or
at the start of a bare data set. Only there is its absence a `V0101`. Their VRs and VMs are checked against the data dictionary as the data
set's are (`V0201` to `V0205`, below): UN, which "shall not be used in the File Meta Information",
is a `V0201` for every tag the dictionary knows, and a tag (0002,xxxx) it does not know "shall be
ignored". A file without Part-10 header that does not begin with group 0002 either is a bare data
set: its `V0006` is all that is said of its File Meta Information, and the Transfer Syntax UID the
reader of a bare data set adds, naming the encoding it inferred, is never checked.

These findings, `V0004`, and a `V0002` or `V0009` about the (0002,0002) that named the IOD are in
the File Meta Information: their `part` is `Part::FileMeta`, their path relative to it, and they
come before the findings about the data set.

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::validate::{Part, Rule, validate_file};

let mut meta = Dataset::new();
meta.insert(DataElement::bytes(tags::FILE_META_INFORMATION_VERSION, Vr::Ob, &[1u8, 0][..]));
// An AE of spaces alone, which PS3.5 Table 6.2-1 forbids.
meta.insert(DataElement::bytes(tags::SOURCE_APPLICATION_ENTITY_TITLE, Vr::Ae, &b"    "[..]));
let file = DicomFile::new(FileMeta::new(meta), Dataset::new());
let report = validate_file(&file);
let in_meta: Vec<String> = report
    .findings
    .iter()
    .filter(|f| f.part == Part::FileMeta)
    .map(|f| format!("{} {}", f.rule, f.path))
    .collect();
// The Type 1 elements of PS3.10 Table 7.1-1 it lacks, too.
assert_eq!(
    in_meta,
    [
        "V0005 (0002,0001)",
        "V0101 (0002,0002)",
        "V0101 (0002,0003)",
        "V0101 (0002,0010)",
        "V0101 (0002,0012)",
        "V0303 (0002,0016)",
    ]
);
let version = &report.findings[0];
assert_eq!(version.rule, Rule::FileMetaVersion);
assert!(version.to_string().starts_with("V0005 error meta (0002,0001): "));
// The path is looked up in the part of the file the finding is in.
assert!(version.element_in(&file).is_some());
```

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{Dataset, DicomFile, FileMeta};
use dcmkit::validate::{Rule, validate_file};

let mut meta = Dataset::new();
meta.set_str(tags::MEDIA_STORAGE_SOP_CLASS_UID, uids::MEDIA_STORAGE_DIRECTORY_STORAGE)?;
let file = DicomFile::new(FileMeta::new(meta), Dataset::new());
let report = validate_file(&file);
assert_eq!(report.iod.map(|iod| iod.name), Some("Basic Directory IOD"));
assert!(!report.findings.iter().any(|f| f.rule == Rule::NoSopClass));
# Ok::<(), Box<dyn std::error::Error>>(())
```

A report holds at most 10 000 findings; `validate_with`, `validate_file_with` and
`validate_against_with` take `ValidateOptions` to set another bound. When there would be more,
the report ends with a warning, `V0003`, "report truncated after N findings", and the validation
stops there:

```rust
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::object::Dataset;
use dcmkit::validate::{Rule, ValidateOptions, validate_with};

# let mut dataset = Dataset::new();
# dataset.set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
let report = validate_with(&dataset, &ValidateOptions::new().with_max_findings(5));
assert_eq!(report.findings.len(), 6);
assert_eq!(report.findings[5].rule, Rule::Truncated);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Findings

Each finding has:

- `rule`: what is wrong, a stable identifier written `V` and four digits (`V0101`, a Type 1
  attribute is absent). Match on the rule, not on the message, whose wording may change;
- `severity`: `Error`, `Warning` or `Info`, ordered so that `severity >= Severity::Warning` picks
  the warnings and errors;
- `part`: which part of the file the finding is in, `Part::Dataset`, or `Part::FileMeta` for a
  finding of `validate_file` in the File Meta Information (PS3.10 §7.1). Its text form writes
  `meta` after the severity for the latter: `V0303 error meta (0002,0016): …`;
- `path`: the attribute concerned in that part, into nested sequence items:
  `(0008,1110)[1].(0008,1150)` is Referenced SOP Class UID in the second item of Referenced Study
  Sequence, written as DCMTK writes paths and as the parser's diagnostics do. The empty path is
  the part as a whole. `Dataset::get_path` looks a path up in a data set, `Finding::element_in` a
  finding's in a file, in the part it is in;
- `message`: a description for people;
- `clause`: the clause of the standard the rule enforces, such as `PS3.5 §7.4.1`;
- `module`: the module of the IOD whose table the requirement is in.

`Report::to_json` writes the report as JSON, for other programs:

```rust
# use dcmkit::object::Dataset;
# use dcmkit::validate::validate;
let report = validate(&Dataset::new());
assert_eq!(
    report.to_json(),
    r#"{"iod":null,"findings":[{"rule":"V0001","severity":"error","part":"dataset","path":"(0008,0016)","pathSteps":[{"tag":"00080016"}],"message":"SOP Class UID (0008,0016) is absent: no IOD to validate against","clause":"PS3.3 §C.12.1","module":null}]}"#
);
```

Every finding has its `part`, `"dataset"` or `"meta"`, so that a program reads the path in the
right one.

On files, `dcmkit validate` prints these reports, for people or as JSON, and exits with a
status that says whether any finding is an error: see [Validating from the command
line](validate-command.md).

## What is checked

The presence of attributes by type, in the modules the IOD requires (M) and in the conditional (C)
and user option (U) modules the data set holds: a Type 1 attribute absent or empty, a Type 2
attribute absent, a Type 3 sequence present without items, a Type 1C or 2C attribute present
where its condition does not hold. And the attributes the IOD does not list:

| Rule | Severity | What |
|------|----------|------|
| `V0101` | `Error` | a Type 1 attribute is absent (PS3.5 §7.4.1) |
| `V0102` | `Error` | a Type 1 attribute is present without a value: zero length, a sequence without items, padding or delimiters alone |
| `V0103` | `Error` | a Type 2 attribute is absent (PS3.5 §7.4.3) |
| `V0104` | `Info` | a Type 1C or 2C attribute, or one of a macro included under a condition, is absent and its condition was not evaluated |
| `V0105` | `Info` | a conditional module is absent and its condition was not evaluated |
| `V0106` | `Info` | a standard attribute at the top level of the data set is in no module of the IOD: a Standard Extended Attribute, which PS3.4 §B.4.1 allows a Storage SCP to keep; no breach, but worth knowing about. The message names the modules of other composite IODs (PS3.3 Annex A) that list it |
| `V0107` | `Error` | a sequence is present without items where it is Type 3: "Type 3 Data Elements may also be encoded with zero length and no Value, except for SQ Data Elements, which shall not be present with zero Items" (PS3.5 §7.4.5) |
| `V0108` | `Error` | a Type 1C or 2C attribute is present where its condition does not hold: "When the specified conditions are not met, Type 1C Data Elements shall not be included in the Data Set unless it is specified that they may be present otherwise" (PS3.5 §7.4.2; §7.4.4 of Type 2C alike) |
| `V0109` | `Error` | a data element of group 0002 is at the top level of the data set: "Data Elements with a group of 0002 shall not be used in Data Sets other than within the File Meta Information" (PS3.10 §7.1) |
| `V0110` | `Error` | a data element of group 0000, 0002 or 0006 is in a sequence item: "Data Elements with a group of 0000, 0002 and 0006 shall not be present within Sequence Items" (PS3.5 §7.5.1) |
| `V0111` | `Error` | a data element of an illegal group (0001, 0003, 0005, 0007 or FFFF) is in the data set: these odd groups are not private groups (PS3.5 §7.1), and "Elements with Tags (0001,xxxx), (0003,xxxx), (0005,xxxx), (0007,xxxx) and (FFFF,xxxx) shall not be used" (PS3.5 §7.8.1) |
| `V0112` | `Error` | Pixel Data (7FE0,0010), Float Pixel Data (7FE0,0008), Double Float Pixel Data (7FE0,0009), Waveform Data (5400,1010) or Overlay Data (60xx,3000) is in an item of a private sequence, or of a standard sequence nested at any depth in one, in a data set of a Standard Extended SOP Class: "shall not be included within a Private Sequence Item, nor within a standard Sequence Item nested directly or indirectly within a Private Sequence Item" (PS3.5 §7.8.2) |

`V0106` is reported once per attribute, whatever its type in the modules of other IODs; private
data elements, Group Lengths, item and delimitation tags, Data Set Trailing Padding (FFFC,FFFC),
tags the data dictionary does not know, data elements of group 0002 and the command elements of
group 0000 (PS3.7) are not, nor are the attributes of sequence items. A repeating-group attribute
such as Overlay Rows (6002,0010) is in the IOD when a module lists its range, (60xx,0010): the even
groups 6000 to 601E (PS3.5 §7.6), so (6020,0010) is a tag the dictionary does not know. `V0107` is
reported in the data set and in the items of the sequences the presence checks walk, when every row
that describes the sequence there is Type 3: in the Digital X-Ray Image IOD, Anatomic Region
Sequence (0008,2218) is Type 3 in the General Image Module but Type 2 in the DX Anatomy Imaged
Module, which allows it without items.

`V0109` and `V0110` are reported once per occurrence, with or without an IOD, and whatever the
tag of the group: Group Lengths such as the File Meta Information Group Length (0002,0000), tags the
data dictionary does not know and the RTV Meta Information elements included. `V0109` is about the
top level of the data set, `V0110` about sequence items at any depth: a group-0002 element in an
item is a `V0110` alone. The command elements of group 0000 and the Dynamic RTP Payload elements of
group 0006 are not reported at the top level, where PS3.3 §C.7.6.27 places the Current Frame
Functional Groups Sequence (0006,0001). The VR, VM and value of such an element are still checked
as any element's. A group-0002 element gets into a data set read from a file where the Group Length
of the File Meta Information ends the group before its last elements, which the data set then
begins with, or where a vendor nests a whole data set, its File Meta Information elements with it,
in a private sequence.

`V0111` is reported once per occurrence too, at the top level and in sequence items at any depth,
with or without an IOD: Group Lengths and the elements (gggg,0010-00FF) included, which in these
groups are no Private Creators. Such an element is neither private nor a Standard Extended
Attribute; its VR, VM and value are checked as those of a tag the data dictionary does not know.

`V0112` is reported once per bulk data element, with or without an IOD, with the path of the
element in its item. Whether the SOP Class is a Standard Extended one cannot be read from the data
set, so the rule goes by its UID: a Standard Extended SOP Class keeps the UID of the standard SOP
Class it extends, a Specialized or Private one has a UID of its own (PS3.2 §3.11, §7.3). Every
SOP Class UID the standard defines, the registry of PS3.6 naming it, counts, retired SOP Classes
included. The SOP Class UID is the data set's (0008,0016); where it has none,
`validate_file` takes the Media Storage SOP Class UID (0002,0002) of the File Meta Information;
where both are present and differ, the data set's counts. A private SOP Class UID, no SOP Class
UID, and one that was not read (a data set read in part) are not reported. Overlay Data is that of
the even groups 6000 to 601E (PS3.5 §7.6).

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Rule, Severity, validate};

let mut dataset = Dataset::new();
dataset.set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
// Anatomic Region Sequence is Type 3 in the General Image Module of the CT Image IOD.
dataset.insert(DataElement::sequence(tags::ANATOMIC_REGION_SEQUENCE, vec![]));
// Ultrasound Color Data Present is in the US Image Module, no module of the CT Image IOD.
dataset.insert(DataElement::bytes(tags::ULTRASOUND_COLOR_DATA_PRESENT, Vr::Us, vec![0, 0]));
let report = validate(&dataset);
let rule_at = |path: &str| {
    report.findings.iter().find(|f| f.path.to_string() == path).map(|f| (f.rule, f.severity))
};
assert_eq!(rule_at("(0008,2218)"), Some((Rule::TypeThreeEmptySequence, Severity::Error)));
assert_eq!(rule_at("(0028,0014)"), Some((Rule::NotInIod, Severity::Info)));
# Ok::<(), Box<dyn std::error::Error>>(())
```

The conditions of Type 1C and 2C attributes, of conditional modules, and of macro inclusions
(PS3.3 §5.4) are the standard's prose. The validator evaluates those of a form it reads, clauses
about attributes or modules, each of the forms:

- is present, is not present: "Required if Concatenation UID (0020,9161) is present.";
- is, equals, a list of values: "Required if Scan Mode (300A,0308) is MODULATED or
  MODULATED_SPEC.";
- a value of several: "Required if Image Type (0008,0008) Value 1 is ORIGINAL or MIXED.";
- is not: "Required if Segment Algorithm Type (0062,0008) is not MANUAL.";
- is present and has Value: "Required if Treatment Record Content Origin (300A,0709) is present
  and has Value USER";
- contains an Item of Coded Entry Value: "Required if Source of Corneal Size Data Code Sequence
  (0022,1036) contains an Item of Coded Entry Value (111784, DCM, …).";
- a number, of IS and DS compared as numbers and of the binary VRs (US, SL, FD, …) as read:
  "Required if Number of Wedges (300A,00D0) is non-zero.", "Required if Samples per Pixel
  (0028,0002) has a Value greater than 1.";
- a UID, its padding aside: "Required if SOP Class UID (0008,0016) is not
  "1.2.840.10008.5.1.4.1.1.4.4" (Legacy Converted MR Image Storage).";
- a tag, of an AT value: "Required if Frame Increment Pointer (0028,0009) points to Frame Time
  Vector (0018,1065).";
- a module or section of the IOD: "Required if Section C.10.5 is present.", "Required if the
  Palette Color Lookup Table Module is not present".

Clauses joined by "and" and "or" are evaluated each, and joined as three-valued logic has it: a
false clause makes an "and" false, a true one an "or" true, whatever the others: "Required if
Recorded Channel Sequence (3008,0130) is present and Brachy Treatment Type (300A,0202) is not
MANUAL or PDR.", "Required if Referenced Image Sequence (0008,1140), Referenced Stereometric
Instance Sequence (0008,1134), and Referenced Instance Sequence (0008,114A) are not present.". A
text is read whole or not at all: one with a clause of another form, as "and the conditions in
Section C.36.2.2.5.1.1 are satisfied", is not evaluated.

A clause is read on the data set or item the condition is in when the table of that level lists
the attribute, whether or not the data set or item holds it. A condition in a sequence item
about an attribute the item's table does not list but the IOD's modules list at their top
level, as SOP Class UID (0008,0016) or the Primary Anatomic Structure Sequence (0008,2228) of the
Intra-Oral Image Module (PS3.3 Table C.8-76), reads it at the top level of the data set; about
any other attribute, it is not known. "within the … Sequence" (true when an item holds it),
"in the … Module" and "at the image level" name where it is.

When the Palette Color Lookup Table Module (PS3.3 §C.7.9) is present, its conditions for Red,
Green and Blue Palette Color Lookup Table Data (0028,1201-1203) take precedence over the Image
Pixel Module's, as §C.7.9 says: an image with segmented palettes (0028,1221-1223) alone is not
short of them.

An attribute that several modules of the IOD list has the strictest of its Types, "unless explicitly
stated by the Attribute description" (PS3.3 §C.1.2.3). Where a module's row says that its Type
overrides another module's, the other's does not count, in an IOD that has both. So a Secondary
Capture image without Modality (0008,0060), or with an empty one, conforms: it is Type 1 in the
General Series Module, but Type 3 in the SC Equipment Module, which overrides that (PS3.3 §C.8.6.1).
And a multi-frame Secondary Capture image needs Frame Increment Pointer (0028,0009) only where
Number of Frames is greater than 1 (§C.8.6.3); with one frame its condition does not hold, and the
attribute present is a `V0108`. The Multi-frame Module's text requires the pointer "Even if only a
single Frame is present" (§C.7.6.6.1.2), but the row of the more specific SC module says that it
overrides that requirement, and wins. In a grayscale presentation state, Recommended Viewing Mode
(0028,1090) without a Mask Subtraction Sequence (0028,6100) is a `V0108` in the same way (§C.11.13).
`Module::type_overrides` of `dcmkit::iod` lists these rows, each with
the sentence of the standard that says so.

A Type 1C or 2C attribute whose condition holds is required as a Type 1 or 2 one (PS3.5 §7.4.2,
§7.4.4), and a conditional module whose condition holds as a mandatory one (PS3.3 §A.1.3.2): an
absent one is an error by the types of its attributes. One whose condition does not hold is not
required. Where the condition is of another form, or depends on what is not known (an absent
attribute, a value that is no code, an attribute of another level), an absent conditional
attribute or module is reported with severity `Info`, as an unverified condition. About half of
the attribute conditions and a third of the module conditions of the tables are of a form the
validator reads; most others are prose ("Required if contrast media was used in this image.").

A Type 1C or 2C attribute that is present where its condition does not hold "shall not be
included" (PS3.5 §7.4.2, §7.4.4), and is a `V0108`: Inversion Time (0018,0082), "Required if
Scanning Sequence (0018,0020) has Values of IR.", in an MR image of Scanning Sequence SE, the
standard's own example; or Rescale Intercept (0028,1052), "Required if Modality LUT Sequence
(0028,3000) is not present. Shall not be present otherwise.", beside a Modality LUT Sequence.
Only a condition of a form the validator reads, and false, is so reported; one that says the
attribute "May be present otherwise" never is, and one that says where else it may be present
only where that is false too: a Plan Overview Sequence (300C,0116), "Required if Dose Summation
Type (3004,000A) is PLAN_OVERVIEW. May be present if Dose Summation Type (3004,000A) is PLAN,
MULTI_PLAN or RECORD.", is reported in an RT Dose of type BEAM, and not in one of type PLAN (the
tables also word this "Otherwise may be present if …" and "May be present otherwise only if …"). A
condition that states no ban is not reported either: "Either one or both of Text Object Sequence
(0070,0008) or Graphic Object Sequence (0070,0009) are required." allows both, and "May be present
if …" alone requires nothing. A condition not read ("Required if the Patient is a non-human organism.", or the tables' "Maybe be
present otherwise" and "May be present otherwise unless …") says nothing, and a present
attribute under it is no finding. Nor does a condition on the value of an attribute that is
present without one: a Type 2 attribute of zero length has a value that "is unknown" (PS3.5
§7.4.3), which may be the one the condition names, so a Table Vertical Increment (0018,1135),
"Required if Table Motion is DYNAMIC.", is no finding beside an empty Table Motion (0018,1134),
nor an Inversion Time beside an empty Scanning Sequence (itself a `V0102`). An attribute that
several rows of the IOD's modules describe in the same data set or item is reported only when
every one of them forbids it there: a Type 1, 2 or 3 row allows it, and so does a conditional row
whose condition holds, is not known, or allows it otherwise. At the top level of the data set,
those are the rows of every module of the IOD that lists the attribute at its top level, whether
the module is otherwise in the data set or not: a policy of the validator, as the attribute may
be all the instance holds of that module. A Source Image Sequence (0008,2112) of an original
ophthalmic photograph, which the Ophthalmic Photography Image Module requires of derived images
only, is so no finding, as the General Reference Module (U) lists it as Type 3. A Type 1C
attribute so forbidden and empty is a `V0108`, not a `V0102`: it should not be there at all.
Attributes of a macro included under a condition not known, or that may be present otherwise, are
checked by their own conditions all the same.

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::Dataset;
use dcmkit::validate::{Rule, validate};

let mut dataset = Dataset::new();
dataset.set_str(tags::SOP_CLASS_UID, uids::MR_IMAGE_STORAGE)?;
dataset.set_str(tags::SCANNING_SEQUENCE, "SE")?;
dataset.set_str(tags::INVERSION_TIME, "300")?;
let report = validate(&dataset);
let inversion = report
    .findings
    .iter()
    .find(|f| f.path.to_string() == "(0018,0082)")
    .map(|f| f.rule);
assert_eq!(inversion, Some(Rule::PresentConditionFalse));
# Ok::<(), Box<dyn std::error::Error>>(())
```

A few texts are read as a whole. In a DICOMDIR, a Directory Record "references a SOP Instance"
(PS3.3 Table F.3-3) when any of Referenced File ID (0004,1500) and Referenced SOP Class, SOP
Instance and Transfer Syntax UID in File (0004,1510-1512) is present: each of the others is then
required, and one of the four is not required where the other three are absent. Referenced
Related General SOP Class UID in File (0004,151A) is not required of a record that references
nothing; of one that does, it depends on the referenced file, and stays an unverified condition.

The control points of a beam state many attributes "for first Item of Control Point Sequence
(300A,0111), or if Gantry Angle changes during Beam" (PS3.3 Tables C.8-50, C.8.8.25-1, and, as
"Control Point 0 of …, or if … changes during beam administration", C.8-57 and C.8.8.26-1). Such an
attribute is required at the first control point. At the others it is required when it changes
during the beam, which the validator reads from the values the control points state of it: two
that differ are a change, and the attribute is then required at every control point; all the same,
or stated at one control point at most, are none. "All parameters that change at any control point
of a given beam shall be specified explicitly at all control points (including those preceding the
change)", and in the static delivery of the same section "Control Point 1: Cumulative Meterset
Weight = 1, no other parameters defined" (PS3.3 §C.8.8.14.5): an attribute absent from a later
control point has not changed, and a value some writers repeat unchanged at every control point
states no change either. Such a repeated value is then present where its condition does not hold,
a `V0108`, as the standard reads; where the first control point (Control Point 0, where the
condition names it) does not state the attribute, whether it changes is not known, and a later
one that does is no finding. Numbers compare as numbers by their VR (a Gantry Angle of "0" and
one of "0.0" are the same), character strings without their padding, sequences item by item but for
Group Lengths and private elements; where a value cannot be read or compared, and no two that can
differ, the absent attribute stays an unverified condition. The Ion tables name "Control Point
Sequence" without a tag: it is the item's own sequence, Ion Control Point Sequence (300A,03A8) or
Ion Control Point Delivery Sequence (3008,0041). In the delivered control points of a treatment
record, "Control Point 0" is the one whose Referenced Control Point Index (300C,00F0), which
"Uniquely identifies Control Point specified by Control Point Index (300A,0112)", is 0: a delivery
resumed from a later control point has none, and its first delivered control point does not
require the attribute by that clause; one without a readable index leaves it an unverified
condition. Conditions with more clauses beside the change ("…, and KVP (0018,0060) is not
present") are not read.

In an RT Plan, Table Top Pitch Angle (300A,0140), Table Top Pitch Rotation Direction (300A,0142),
Table Top Roll Angle (300A,0144) and Table Top Roll Rotation Direction (300A,0146) are required
"if required by treatment delivery device" at the first control point of a beam, and at the others
if they change during the beam (PS3.3 Table C.8-50). The device is not in the data set, but the
beam's Control Point Sequence (300A,0111) is: an attribute present at one of its control points
states that the device requires it, so it is required at the first. Whether it changes during the
beam is read as above, from the values stated: differing, it is required at every control point;
otherwise not at the subsequent ones. Absent from all of them, it stays an unverified condition at
the first. An RT Beams Treatment Record's delivered control points, the Control Point Delivery
Sequence (3008,0040) of a delivered beam, read the same (PS3.3 Table C.8-57, whose texts name the
sequence without its tag, and §C.8.8.21.1); each table's text is read only in the sequence that
table puts it in.

Macro inclusions read the same forms: "if and only if Value Type (0040,A040) is CODE." in the
Document Content Macro of a Structured Report (PS3.3 Table C.17-5), the by-value inclusion of that
macro in a content item (Table C.17-6), and "Required if Graphic Filled (0070,0024) equals Y."
(Table C.10-5), say. A macro whose condition does not hold is not checked, unless the condition
says it may be present otherwise, when its present attributes are; so a CODE content item is
checked against the Code macro, and not against the macros of the other value types. A macro
whose condition is not known, as of a content item without a Value Type, has its absent
attributes reported as unverified conditions, quoting the condition, and its present ones
checked. The Image Pixel Description Macro, with Rows (0028,0010) and the like, is required
unless the data set is STOW-RS metadata whose compressed pixel data is apart (Table C.7-11a): by a
policy of the validator, a data set it validates never is.

Of a data set read in part, validation judges what was read. The parser marks such a data set, and
each sequence item reading was cut short in, with the tag from which on its content may be unread
(`Dataset::unread_from`, see [Reading files](reading.md#the-recovering-read)): the header of a
file, read with `ReadOptions::new().with_stop_before(tags::PIXEL_DATA)`, and what a recovering
read got of a damaged file. At each level, an attribute absent at or after that tag is unread
rather than absent, and not reported; a sequence there that was read may have more items, so that
it has none, or too few, is not reported either. A condition that what was not read decides is not
known: what it is the condition of, if absent, is a `V0104` or `V0105`, for information, and a
`V0105` says of a module that it "is absent or was not read" where that is so. Everything that was
read is checked as any other: the attributes before the tag, present or absent, and the items of a
sequence read in part. So the missing Pixel Data of a header is no `V0101`, although the Image
Pixel Module makes it Type 1C, "Required if Pixel Data Provider URL (0028,7FE0) is not present."
(PS3.3 Table C.7-11a).

A header that has no mark, because another library read it, has no Pixel Data as far as validation
can tell. `ValidateOptions::new().with_stopped_before(tags::PIXEL_DATA)` says where its reading
stopped, for the top level of the data set. With both a mark and the option, the lower tag counts.

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::DatasetBuilder;
use dcmkit::validate::{ValidateOptions, validate_with};

let header = DatasetBuilder::new()
    .sop_class_uid(uids::CT_IMAGE_STORAGE)
    .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
    .build()?;
let options = ValidateOptions::new().with_stopped_before(tags::PIXEL_DATA);
let report = validate_with(&header, &options);
assert!(report.findings.iter().all(|f| f.path.to_string() != "(7FE0,0010)"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

The Value Representation (VR) and Value Multiplicity (VM) of every data element, nested sequence
items included, against the data dictionary of PS3.6 (and, for a stray command element, PS3.7
Annex E), whatever the IOD lists:

| Rule | Severity | What |
|------|----------|------|
| `V0201` | `Error` | the encoded VR is none the dictionary gives; of "US or SS", "OB or OW" and the like any one is accepted here (but see `V0208`); against a private dictionary the caller gives, `V0209` |
| `V0202` | `Error` | the number of values is outside the dictionary's VM, such as one value of Image Type (0008,0008), VM 2-n. Beside a `V0201`, only where the encoded VR counts values as the dictionary's does (both text split at backslashes, or both binary of one value size, such as SS for US) and the counts under either agree; of a known tag encoded as UN, counted as a value of the dictionary's VR. The message then names the VR counted by. Against a private dictionary the caller gives, `V0209` |
| `V0203` | `Error` | a binary value is no whole number of values, such as 3 bytes of a US; also for a private data element no dictionary describes, whose encoded VR is AT, FD, FL, SL, SS, SV, UL, US or UV (explicit VR only: under Implicit VR it is UN, which is not checked); and of a known tag encoded as UN, by the size of one value of its dictionary VR (`V0209` where that is the entry of a private dictionary the caller gives) |
| `V0204` | `Info` | a known tag is encoded as UN, which PS3.5 §6.2.2 allows. Its value is in Implicit VR Little Endian whatever the transfer syntax (§6.2.2), so it is read as a value of the dictionary VR, where the entry's VRs all count values alike (not "US or OW", say), and checked by `V0203` and `V0202` (`V0209` against a given private dictionary) |
| `V0205` | `Warning` | the VR or the VM of a retired element differs from the dictionary's; it takes the place of `V0201` and `V0202` for them. PS3.6 §6 gives the VR and VM of the retired elements that were in ACR-NEMA 1.0 and 2.0 as a recommendation only; extending that to every retired element is a policy of the validator, not the standard's |
| `V0206` | `Error` | a definition of the data set's Private Data Element Characteristics Sequence (0008,0300) that the standard does not allow (PS3.3 §C.12.1.1.7): a group that is not private, an element number above FF, an unknown VR, a value multiplicity of no form §C.12.1.1.7.1 gives, or a second definition of the same element that differs from the first in its VR, VM, keyword or, where both state one, number of items (one that differs in its name alone is no conflict, the first kept). It is not used. Also a Private Data Element Number of Items (0008,030B) that is wrong: absent or empty for a sequence, which Table C.12-1 requires it of; of more than two values, or a maximum other than 0 below the minimum (§C.12.1.1.7.2). The definition is then used without a number of items. One present in a definition of another VR, whose condition in the SOP Common Module (PS3.3 Table C.12-1) is then false, is a `V0108`, which the presence checks report |
| `V0207` | `Error` | a private sequence has a number of items outside the Private Data Element Number of Items (0008,030B) of its definition in the data set's (0008,0300) (PS3.3 §C.12.1.1.7.2): one value, exactly that many items; two, the minimum and the maximum, 0 for no bound. Not checked where a given private dictionary describes the element, its entry winning whole |
| `V0208` | `Error` | of an entry of several VRs, the encoded VR is not the one the standard selects by another attribute or by the encoding, where it says so in so many words: Pixel Data (7FE0,0010) is OB if encapsulated, as the top-level Pixel Data of an encapsulated transfer syntax always is (PS3.5 §A.4), and OW where Bits Allocated (0028,0100) is above 8 (§A.2); Waveform Data (5400,1010) is OB where Waveform Bits Allocated (5400,1004) is 8 and OW otherwise, and Channel Minimum and Maximum Value and Waveform Padding Value take its VR (PS3.5 §8.3); Pixel Representation (0028,0103) selects US (0) or SS (1) for Pixel Padding Value and Range Limit, Histogram First and Last Bin Value, Zero Velocity Pixel Value, Real World Value First and Last Value Mapped (SS for floating-point pixel data), and the LUT Descriptor (0028,3002) of a Modality LUT Sequence; a Presentation LUT's LUT Descriptor is US, and a VOI LUT's goes by what is applied before the VOI LUT, as [below](#the-lut-descriptor-of-a-voi-lut) (PS3.3 Annex C). Each selecting attribute is taken from the nearest data set or item holding it; where it has no valid value, or the reading stopped before it and it may be unread, nothing is selected. Not checked for any element inside a private sequence, at any depth, standard sequences nested in its items included: the standard elements there use the VRs PS3.6 defines, and their semantics and the definition of their attribute values are implementation dependent (PS3.5 §7.8.2), so nothing selects a VR, as with the Pixel Data of GE's vendor-compressed private icon (0009,1110); `V0201` still applies there. Palette Color LUT Descriptors and Smallest and Largest Pixel Values are not checked: PS3.3 states no rule that selects their VR. Only where the transfer syntax is known to be explicit VR, outside the items of a sequence encoded as UN |
| `V0209` | `Warning` | a private data element's VR or VM differs from the entry of a private dictionary the caller gives; it takes the place of `V0201` and `V0202` for them, and of `V0203` where the values are counted by the entry's VR, the element being encoded as UN (a binary value of the encoded VR that is no whole number of values stays `V0203`). PS3.5 §7.8.1 leaves private data elements to the implementer that reserved their block, and such a dictionary is a third party's description of what some products write, no part of the standard: that its mismatches are warnings is a policy of the validator. A mismatch against the data set's own (0008,0300) stays `V0201` to `V0203` |
| `V0210` | `Error` | at the top level of a data set in an encapsulated transfer syntax, Pixel Data (7FE0,0010) that is not in Encapsulated Format, "shall be Encapsulated Format if present in the top-level Data Set", of undefined length (PS3.5 §A.4); or Float Pixel Data (7FE0,0008) or Double Float Pixel Data (7FE0,0009), which these transfer syntaxes shall not be used with (§A.4, §8.2, where they are native). One rule, four messages: native Pixel Data, Pixel Data with no bytes, the same written as a sequence of items of a defined length (named so where the value begins with an item tag), and Float or Double Float Pixel Data. Encapsulated Uncompressed Explicit VR Little Endian is encapsulated, Deflated Explicit VR Little Endian is not. Only where the transfer syntax is known, never for Pixel Data in a sequence item (an icon). The form is a fault apart from the VR of the same element (`V0208`), which may be reported beside it |

A Group Length (gggg,0000) is checked as UL and a Private Creator (gggg,0010-00FF) as LO, each
with one value; UN is a `V0201` for a Private Creator and in the File Meta Information, where
PS3.5 §6.2.2 forbids it. Other private data elements are checked only with a private dictionary
(`ValidateOptions::with_private_dictionary`), resolved through the Private Creator of their
block in the same data set or item, and then as standard ones, but for the rule a mismatch is
reported as (`V0209`); without it, or where it does not
know an element, they are not checked for VR and VM, nor are standard tags the dictionary does not know; but the value length of one encoded as AT, FD, FL, SL, SS, SV, UL, US or UV (PS3.5 Table 6.2-1) is, as a whole number of values (`V0203`). A
private dictionary is any implementation of `dcmkit::dictionary::PrivateDictionary`, which describes
an element with `PrivateEntry::new(vrs)`, `with_name` and `with_vm`;
`DicPrivateDictionary` reads one from text in DCMTK's dictionary format (`.dic`), which
[`dcmkit validate --private-dictionary`](validate-command.md#private-dictionaries) takes. A data
set may also describe its private data elements itself, in the Private Data Element
Characteristics Sequence (0008,0300) of the SOP Common Module (PS3.3 §C.12.1.1.7): the validator
reads its top-level one as a private dictionary, `dcmkit::object::InBandPrivateDictionary`, and
checks with it the private data elements at any depth, unless
`ValidateOptions::with_in_band_private_dictionary(false)` turns that off. A given private
dictionary wins: the data set's own is looked up only for an element the given one has no entry
for. The number of items of a private sequence is checked against the Private Data Element Number
of Items (0008,030B) of the data set's own definition of it, which a given dictionary does not
state (`V0207`). The
values of text are counted under the Specific Character Set in effect,
so that a backslash byte inside a two-byte character of ISO 2022 or GB18030 is no delimiter; an
empty value has no VM to check, that being the business of the presence rules. In a data set read
in Implicit VR there is no encoded VR to compare: the parser gives each element its dictionary VR.

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Rule, validate};

let mut dataset = Dataset::new();
dataset.insert(DataElement::bytes(tags::IMAGE_TYPE, Vr::Cs, &b"ORIGINAL"[..]));
let report = validate(&dataset);
let finding = report.findings.iter().find(|f| f.rule == Rule::VmMismatch).expect("found");
assert_eq!(
    finding.message,
    "Image Type (0008,0008) has 1 value; the dictionary gives VM 2-n"
);
```

With a private dictionary read from DCMTK's format, a private element of another VR than its
entry gives is found, as a `V0209` warning:

```rust
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::DicPrivateDictionary;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Rule, Severity, ValidateOptions, validate_with};

let dictionary =
    DicPrivateDictionary::parse("(0009,\"ACME 1.0\",01)\tUS\tAcmeCount\t1\tPrivateTag\n")?;
let mut dataset = Dataset::new();
// The Private Creator of the block (0009,10xx), and (0009,1001) in it.
dataset.insert(DataElement::bytes(Tag::new(0x0009, 0x0010), Vr::Lo, &b"ACME 1.0"[..]));
dataset.insert(DataElement::bytes(Tag::new(0x0009, 0x1001), Vr::Ss, &[1u8, 0][..]));
let options = ValidateOptions::new().with_private_dictionary(&dictionary);
let report = validate_with(&dataset, &options);
assert!(report.findings.iter().any(|f| {
    f.rule == Rule::PrivateDictionaryMismatch && f.severity == Severity::Warning
}));
# Ok::<(), dcmkit::dictionary::DicError>(())
```

The value of every data element, nested sequence items included, against the format of the VR
it is encoded with (PS3.5 §6.2 Table 6.2-1, §6.1.2, §9.1), whatever the IOD lists:

| Rule | Severity | What |
|------|----------|------|
| `V0301` | `Error` | a value is longer than its VR allows: in bytes for AE, AS, CS, DA, DS, DT, IS, TM and UI; in characters for SH, LO, ST, LT and PN (64 per component group, its `=` delimiter included, PS3.5 §6.2.1.2), decoded under the Specific Character Set. Trailing spaces are padding and do not count |
| `V0302` | `Error` | a character outside the VR's repertoire, such as a lower-case letter in a CS or a space in a UI; for the VRs that use the Specific Character Set, a byte it does not define, an escape sequence to a set (0008,0005) does not declare, or a control character (LT, ST and UT allow TAB, LF, FF and CR) |
| `V0303` | `Error` | a value not of its VR's grammar: a DA that is no date of the calendar, a TM, DT, DS, IS or AS out of its form or range, a UI component that is empty or has a leading zero (PS3.5 §9.1), a PN of more than three component groups or five components, an AE of spaces alone, a UR with a leading or embedded space, or a `%` not followed by two hexadecimal digits |
| `V0304` | `Warning` | an ACR-NEMA form: a DA written `YYYY.MM.DD`, a TM `HH:MM:SS`, or NULL padding on a VR other than UI. PS3.5 says these are not compliant; a warning is the validator's policy, since they are common in older objects and read unambiguously. The value is otherwise checked as if it were in the standard's form |
| `V0305` | `Info` | text under a Specific Character Set the library does not decode, or which may be unread in a data set read in part (and the value is not in the Default Character Repertoire), whose characters and length are not checked |

Each value of a multi-valued element is checked; an element gets one finding per rule, about the
first value that breaches it. `validate_file` checks the elements of the File Meta Information so
too, under the Default Character Repertoire, and reports them in `Part::FileMeta` (above). UN,
binary values, sequences, and values the parser left unread have no format to check, but for a
Private Creator (gggg,0010–00FF) encoded as UN, which is checked as LO: PS3.5 §6.2.2 says UN is
not used for Private Creator elements, whose VR is LO. Spaces before and after a DS or IS are allowed.

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Rule, Severity, validate};

let mut dataset = Dataset::new();
dataset.insert(DataElement::bytes(tags::STUDY_DATE, Vr::Da, &b"19930230"[..]));
dataset.insert(DataElement::bytes(tags::STUDY_TIME, Vr::Tm, &b"17:46:41"[..]));
let report = validate(&dataset);
let date = report.findings.iter().find(|f| f.rule == Rule::MalformedValue).expect("found");
assert_eq!(
    date.message,
    "Study Date (0008,0020): the DA value \"19930230\" is no valid DA: day is out of range"
);
let time = report.findings.iter().find(|f| f.rule == Rule::LegacyForm).expect("found");
assert_eq!(time.severity, Severity::Warning);
```

A Type 1 attribute whose value is padding alone, value delimiters (`\`) alone, or for a PN
component and component group delimiters (`^`, `=`) alone has no value, as the notes of PS3.5
§7.4.1 say: it is a `V0102`, as an empty one is.

The value of each attribute of the IOD's modules against the Enumerated Values and Defined Terms
its module or macro gives it in PS3.3 (PS3.5 §6.3), along the modules the presence checks walk,
nested sequence items included; without an IOD there is nothing to check them against:

| Rule | Severity | What |
|------|----------|------|
| `V0401` | `Error` | a value is none of the Enumerated Values for its position, "the only Values allowed" |
| `V0402` | `Warning` | a value is none of the Defined Terms for its position; implementers may add to those, so another value is not invalid, but worth knowing about |

The lists are generated from PS3.3 with the IOD tables (`dcmkit::iod`, `Attribute::values`): those
in an attribute's description and those in the section it refers to, such as the Defined Terms
of Modality (0008,0060) in §C.7.3.1.1.1, each for every value or for one ("Enumerated Values for
Value 1" of Image Type). Lists that apply under a condition ("Enumerated Values if Segmentation
Type (0062,0001) is BINARY") are not in the tables, nor checked; `UNPARSED.md` of the `dcmkit::iod`
module lists them. Each value of a multi-valued element is compared with the lists for its
position: a character string exactly, case included, without its padding (for an AE, CS, LO or
SH its leading spaces too, PS3.5 Table 6.2-1); a number by its value, so that a DS `1.0` is the Enumerated Value
`1` and a US `0` the Enumerated Value `0000H`. An empty value is not checked. An attribute that
several modules of the IOD list is checked against the lists of each, and the message names the
module or macro whose list a value breaks; an element gets one finding per rule, about the first
value that breaches it.

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::iod::iod_for_sop_class;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Rule, Severity, validate_against};

let ct = iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("an IOD");
let mut dataset = Dataset::new();
dataset.insert(DataElement::bytes(tags::IMAGE_TYPE, Vr::Cs, &b"ORIGINAL\\PRIMARY\\SPIRAL"[..]));
let report = validate_against(&dataset, ct);
let finding = report.findings.iter().find(|f| f.rule == Rule::NotDefinedTerm).expect("found");
assert_eq!(finding.severity, Severity::Warning);
assert_eq!(
    finding.message,
    "Image Type (0008,0008): value 3 \"SPIRAL\" is none of the Defined Terms for Value 3 of the \
     CT Image Module (PS3.3 §C.8.2.1): AXIAL, LOCALIZER"
);
```

The Photometric Interpretation (0028,0004) depends on the transfer syntax too, and the value
lists do not say so. It is checked with or without an IOD, in the data set and in each sequence item that
holds Pixel Data (7FE0,0010), such as an icon:

| Rule | Severity | What |
|------|----------|------|
| `V0403` | `Error` | a standard value that PS3.5 §8.2 does not allow for the transfer syntax: for JPEG, RLE, JPEG-LS, JPEG 2000, HTJ2K and JPEG XL by the codec's table there, for video `YBR_PARTIAL_420` (MPEG2 also `MONOCHROME2`), for native Pixel Data anything but `YBR_RCT`, `YBR_ICT` and `YBR_PARTIAL_420` |
| `V0404` | `Error` | an ultrasound image (the US Image Module) with more than one Sample per Pixel has a standard value that PS3.3 §C.8.5.6.1.2 does not allow for the transfer syntax: `YBR_FULL_422` for lossy JPEG, `YBR_RCT` or `YBR_ICT` for JPEG 2000, `YBR_PARTIAL_420` for video, `RGB` for the rest, and `YBR_FULL` where it, or Table C.8-23, has that |

So `YBR_FULL` under JPEG Baseline, which many encoders write, is a `V0403`: the table has `YBR_FULL_422`
and `RGB`. For ultrasound the standard contradicts itself: the sentence of §C.8.5.6.1.2 names
`YBR_FULL` for RLE alone, but Table C.8-23 (§C.8.5.6.1.16) gives its Planar Configuration for
uncompressed, lossless JPEG, lossless JPEG-LS and reversible JPEG 2000 images too. The validator
reports only what neither allows.

The transfer syntax is that of the File Meta Information for `validate_file`, and otherwise the one
you give with `ValidateOptions::with_transfer_syntax`; without one, only
native Pixel Data is checked, by `V0403`. With one, a header read without its Pixel Data is checked too; a
data set that has none is not. A private
or misspelled value is a `V0402`, not a `V0403`. Transfer syntaxes the standard gives no values for are
not checked: the retired JPEG processes, JPEG 2000 Part 2, Encapsulated Uncompressed and Deflated Image Frame. Nor
does the validator look into the compressed frames: it does not tell whether their colors are what
the value says.

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::Dataset;
use dcmkit::validate::{Rule, ValidateOptions, validate_with};

let mut header = Dataset::new();
header.set_str(tags::PHOTOMETRIC_INTERPRETATION, "YBR_FULL")?;
let options = ValidateOptions::new()
    .with_transfer_syntax(TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("known"))
    .with_stopped_before(tags::PIXEL_DATA);
let report = validate_with(&header, &options);
let finding = report
    .findings
    .iter()
    .find(|f| f.rule == Rule::PhotometricNotForTransferSyntax)
    .expect("found");
assert_eq!(
    finding.message,
    "Photometric Interpretation (0028,0004) \"YBR_FULL\" is not allowed under JPEG Baseline \
     (Process 1): PS3.5 Table 8.2.1-1 allows MONOCHROME1, MONOCHROME2, YBR_FULL_422, RGB"
);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Two policies of the validator, not rules of the standard, keep false findings out. A conditional
or user option module counts as present only by an attribute no other module of the IOD lists,
and is otherwise checked neither for its attributes nor for their lists: the Image Pixel, the
Floating Point and the Double Floating Point Image Pixel Modules share Rows (0028,0010) and Bits
Allocated (0028,0100), and only the one whose pixel data is there applies. A conditional module
whose condition holds is checked all the same. That leaves a few user option modules unchecked,
presence and lists, where every attribute of theirs is another module's too: the X-Ray Filtration
Module in the DX, MG and IO IODs, and the Enhanced Contrast/Bolus Module in the Legacy Converted
Enhanced CT and MR Image IODs. And an attribute that two macros of unknown condition describe in the same
data set or item, as the 2D and the 3D Spatial Coordinates Macros both describe Graphic Type
(0070,0023) in an SR content item without a Value Type, is reported only if its value breaches
the lists of each: one of them may be the one that applies.

By the presence checks, an attribute that several modules of the IOD list is reported once, with
the strictest finding (the most serious; of equal severities, Type 1 before Type 2). That the
strictest Type counts is the standard's rule (PS3.3 §C.1.2.3, see above for the overrides);
reporting it once is a policy of the validator. The VR and VM checks report apart from it:
an element can carry a presence finding and a `V02xx` finding both.

### The LUT Descriptor of a VOI LUT

`V0208` reports the LUT Descriptor (0028,3002) of a VOI LUT Sequence by the rule the reader applies to
[Implicit VR](reading.md#us-or-ss-under-implicit-vr) (PS3.3 §C.11.2.1.1), but only where the VR is
certain, and the message names what decides it:

- by Pixel Representation (0028,0103), where no Modality LUT or rescaling comes before the VOI LUT;
- US after a Modality LUT (§C.11.1.1.1);
- SS after a rescaling to Hounsfield Units, Rescale Type (0028,1054) `HU`, or one whose output can be
  negative for the stored values that Bits Stored (0028,0101) and Pixel Representation allow; US after
  any other. An output of exactly 0 is not negative. Without Bits Stored or Pixel Representation, only
  where the answer is the same whatever they are: an intercept below 0 always gives SS;
- in functional groups by the Pixel Value Transformation of the frame, or else the shared one
  (§C.7.6.16.2.9). For a VOI LUT that all frames share, SS if the output of any frame can be negative,
  US if that of none can.

It reports nothing where that is not certain:

- an attribute it goes by is absent, has no valid value or may be unread; of Rescale Slope and
  Intercept, one is missing or empty;
- a CT image (§C.8.2.1) has no Rescale Type, and its rescaled values are never negative. The type is
  required there only "if the Rescale Type is not HU", so that its absence may mean Hounsfield Units,
  which are always signed. The same holds where the SOP Class is absent or none of the standard's;
- a presentation state has a Variable Modality LUT Sequence (0028,3001) (§C.11.35). Which images its
  items and the VOI LUT are for is not matched, so only SS is reported: where an item has an output
  that can be negative, and the VOI LUT is for all images, its item of the Softcopy VOI LUT Sequence
  (0028,3110) having no Referenced Image Sequence (0008,1140);
- a VOI LUT is outside the functional groups of a data set that has Pixel Value Transformations;
- a Modality LUT and a rescaling stand side by side, or a Pixel Value Transformation is both shared and
  the frame's, which the standard forbids, and they give different VRs;
- there is a Mask Subtraction Sequence (0028,6100), in an image or a presentation state, and the rules
  above give US. The subtraction comes between the Modality LUT and the VOI LUT, and its result is
  signed (PS3.4 §N.2.1.2), so that SS is not reported as wrong. Where they give SS, US still is;
- a VOI LUT is in a Modified Attributes Sequence (0400,0550). An item has only what one change replaced
  or removed (§C.12.1.1.9), so that neither it nor the data set as it is now tells what came before the
  VOI LUT then.
