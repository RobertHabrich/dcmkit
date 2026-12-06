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
of the tables (a retired, private or non-storage SOP Class) gives one warning, `V0002`, and
nothing else is checked.

A report holds at most 10 000 findings; `validate_with` and `validate_against_with` take
`ValidateOptions` to set another bound. When there would be more, the report ends with a warning,
`V0003`, "report truncated after N findings", and the validation stops there:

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
- `path`: the attribute concerned, into nested sequence items: `(0008,1110)[1]/(0008,1150)` is
  Referenced SOP Class UID in the second item of Referenced Study Sequence. The empty path is the
  data set as a whole;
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
    r#"{"iod":null,"findings":[{"rule":"V0001","severity":"error","path":"(0008,0016)","pathSteps":[{"tag":"00080016"}],"message":"SOP Class UID (0008,0016) is absent: no IOD to validate against","clause":"PS3.3 §C.12.1","module":null}]}"#
);
```

## What is checked

The presence of attributes by type, in the modules the IOD requires (M) and in the conditional (C)
and user option (U) modules the data set holds: a Type 1 attribute absent or empty, a Type 2
attribute absent. The conditions of Type 1C and 2C attributes and of conditional modules are the
standard's prose and are not evaluated yet: an absent conditional attribute or module is reported
with severity `Info`, as an unverified condition. Value Representations, value formats and
enumerated values are not checked yet.

An attribute that several modules of the IOD list is reported once, with the strictest finding
(the most serious; of equal severities, Type 1 before Type 2). That is a policy of the validator,
not a rule of the standard.

A known limitation: the IOD tables have lost the condition of a macro inclusion whose condition
is written in its own row, such as "Include Table C.18.2-1 … if and only if Value Type (0040,A040)
is CODE" in PS3.3 Table C.17-5. The attributes of such a macro are checked as if it were always
included, so each content item of a Structured Report gets false findings for the attributes of
the value types it is not, Concept Code Sequence (0040,A168) as Type 1 among them. Modelling those
conditions is issue #248.
