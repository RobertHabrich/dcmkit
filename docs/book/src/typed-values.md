# Typed values

A `Dataset` holds its `DataElement`s in ascending tag order. Each element has a tag, a VR and a
value; the value is kept as the bytes of its value field, and read as numbers, dates or names
only when asked. Standard tags are named by the constants of `dcmkit::dictionary::tags`.

## Finding an element

`get` finds an element of the data set, `item` an item of a sequence, and `get_path` an element
inside nested items, by its `TagPath` (written `(0008,1140)[0].(0008,1155)`):

```rust
# use dcmkit::dictionary::tags;
# use dcmkit::object::{Dataset, PathStep, TagPath};
# let mut dataset = Dataset::new();
# dataset.set_str(tags::PATIENT_ID, "12345")?;
# dataset
#     .push_item(tags::REFERENCED_IMAGE_SEQUENCE, Dataset::new())?
#     .set_uid(tags::REFERENCED_SOP_INSTANCE_UID, "1.2.3.4")?;
let id = dataset.get(tags::PATIENT_ID);
let first_image = dataset.item(tags::REFERENCED_IMAGE_SEQUENCE, 0);
let uid = dataset.get_path(&TagPath::new(vec![
    PathStep::item(tags::REFERENCED_IMAGE_SEQUENCE, 0),
    PathStep::element(tags::REFERENCED_SOP_INSTANCE_UID),
]));
assert!(id.is_some() && first_image.is_some() && uid.is_some());
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Getting values

The typed getters of `DataElement` read the value field as its VR says (PS3.5 §6.2), stripped of
padding and split into its values (PS3.5 §6.4):

| Getter | VRs | Gives |
|--------|-----|-------|
| `strings`, `text` | every character-string VR | the values, or the whole field, as text |
| `decimals`, `integers` | DS, IS | `f64`, `i32` |
| `dates`, `times`, `date_times` | DA, TM, DT | `Date`, `Time`, `DateTime` |
| `person_names` | PN | `PersonName`: its alphabetic, ideographic and phonetic groups |
| `as_u16s`, `as_i32s`, `as_f64s`, … | US, SL, FD, OW, … | a slice, borrowed where alignment allows |
| `as_tags` | AT | `Tag` |
| `items` | SQ | the items, each a `Dataset` |

```rust
use dcmkit::dictionary::tags;
use dcmkit::object::{Dataset, Date};

# let mut dataset = Dataset::new();
# dataset.set_strs(tags::IMAGE_TYPE, &["ORIGINAL", "PRIMARY"])?;
# dataset.set_decimals(tags::SLICE_THICKNESS, &[1.25])?;
# dataset.set_date(tags::STUDY_DATE, Date::new(2026, 11, 4)?)?;
# dataset.set_str(tags::PATIENT_NAME, "Doe^John")?;
# dataset.set_u16s(tags::ROWS, &[512])?;
let element = |tag| dataset.get(tag).ok_or("missing");

assert_eq!(element(tags::IMAGE_TYPE)?.strings()?, ["ORIGINAL", "PRIMARY"]);
assert_eq!(element(tags::SLICE_THICKNESS)?.decimals()?, [1.25]);
let [date] = element(tags::STUDY_DATE)?.dates()?[..] else { panic!("one date") };
assert_eq!((date.year(), date.month(), date.day()), (2026, 11, 4));
let names = element(tags::PATIENT_NAME)?.person_names()?;
assert_eq!(names[0].alphabetic().family(), "Doe");
assert_eq!(element(tags::ROWS)?.as_u16s()?.as_ref(), [512]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

An element the dictionary gives as `US or SS`, such as Pixel Padding Value (0028,0120), is read with
`as_i16s` where its VR is SS and with `as_u16s` where it is US, as the data set
[selects](reading.md#us-or-ss-under-implicit-vr).

A getter fails with a `ValueError` rather than guess: `NotText` when a string getter (`strings`,
`text` and their `_in` forms) meets a binary VR or a sequence, `VrMismatch` when a typed or
binary getter meets another VR than its own, `Parse` for a value that does not parse (the text is
still there through `strings`), `InvalidEncoding` for bytes that are not text in the character
set, `UnsupportedCharacterSet` for text under a Specific Character Set this library cannot
decode, `LengthNotMultiple` for a binary value field that is not a whole number of values, and
`Deferred` for a value [left unread](reading.md#reading-the-headers-only).

`Date`, `Time` and `DateTime` parse from and display as the DICOM forms
(`"20261104".parse::<Date>()`), and keep the precision the value has: a time of `"1015"` has no
seconds, rather than zero seconds.

## Character sets

The text of LO, LT, PN, SH, ST, UC and UT is encoded in the data set's Specific Character Set
(0008,0005) (PS3.5 §6.1.2; PS3.3 §C.12.1.1.2); the other string VRs are always in the default
repertoire, ASCII. `Dataset::character_set` gives the set in effect, inherited by the items of a
sequence, and the `_in` getters decode under it:

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, SpecificCharacterSet};

let mut dataset = Dataset::new();
dataset.insert(DataElement::bytes(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, &b"ISO_IR 100"[..]));
dataset.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"M\xFCller^Hans"[..]));

let charset = dataset.character_set();
assert_eq!(charset, SpecificCharacterSet::IsoIr100);
let name = dataset.get(tags::PATIENT_NAME).ok_or("missing")?;
assert_eq!(name.strings_in(charset)?, ["Müller^Hans"]);
assert!(name.strings().is_err(), "0xFC is no ASCII");
# Ok::<(), Box<dyn std::error::Error>>(())
```

`SpecificCharacterSet` covers the single-byte repertoires (`ISO_IR 100` to `ISO_IR 203`, Thai,
JIS X 0201), UTF-8 (`ISO_IR 192`), GB18030 and GBK, and the ISO 2022 code extensions
(`ISO 2022 IR …`, PS3.5 §6.1.2.5) with Japanese (JIS X 0208, 0212), Korean (KS X 1001) and
Chinese (GB 2312) multi-byte sets, switched between by escape sequences. A value it cannot
decode is `SpecificCharacterSet::Unsupported`: the text under it cannot be read, everything
else in the data set can. Encoding is the inverse, and the setters below use it:

```rust
use dcmkit::dictionary::tags;
use dcmkit::object::{Dataset, PersonName, SpecificCharacterSet};

// GB18030: Chinese, all of Unicode (PS3.5 §6.1.2.5.4).
let mut chinese = Dataset::new();
chinese.set_character_set(SpecificCharacterSet::Gb18030)?;
chinese.set_str(tags::PATIENT_NAME, "王^小东")?;
let name = chinese.get(tags::PATIENT_NAME).ok_or("missing")?;
assert_eq!(name.value_bytes(), Some(&b"\xCD\xF5^\xD0\xA1\xB6\xAB "[..]), "padded to even length");

// ISO 2022: ASCII, with JIS X 0208 by escape sequence (PS3.5 Annex H).
let japanese = SpecificCharacterSet::from_value(b"\\ISO 2022 IR 87");
let mut dataset = Dataset::new();
dataset.set_character_set(japanese)?;
dataset.set_pn(tags::PATIENT_NAME, &PersonName::parse("Yamada^Tarou=山田^太郎")?)?;
let name = dataset.get(tags::PATIENT_NAME).ok_or("missing")?;
let read = name.person_names_in(dataset.character_set())?;
assert_eq!(read[0].ideographic().family(), "山田");
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Setting values

The typed setters of `Dataset` take the VR from the dictionary, encode the value in the data
set's character set, delimit and pad it (PS3.5 §6.2, §6.4), and refuse what is not a conformant
value of the VR: nothing is truncated, replaced or repaired.

```rust
use dcmkit::dictionary::tags;
use dcmkit::object::{Dataset, SetError};

let mut dataset = Dataset::new();
dataset.set_str(tags::PATIENT_ID, "12345")?;
dataset.set_strs(tags::IMAGE_TYPE, &["ORIGINAL", "PRIMARY"])?;
dataset.set_u16s(tags::ROWS, &[512])?;
dataset.set_decimals(tags::PIXEL_SPACING, &[0.5, 0.5])?;
dataset.set_date(tags::STUDY_DATE, "20261104".parse()?)?;
dataset.set_uid(tags::STUDY_INSTANCE_UID, "1.2.3")?;
dataset
    .push_item(tags::REFERENCED_SERIES_SEQUENCE, Dataset::new())?
    .set_uid(tags::SERIES_INSTANCE_UID, "1.2.3.1")?;
dataset.set_str(tags::ACCESSION_NUMBER, "")?; // Type 2: present, empty

assert!(matches!(
    dataset.set_str(tags::STUDY_DATE, "tomorrow"),
    Err(SetError::InvalidValue { .. })
));
assert!(matches!(
    dataset.set_str(tags::PATIENT_ID, "Müller"),
    Err(SetError::Unencodable { index: 0, offset: 1 }) // the default repertoire is ASCII
));
assert!(matches!(
    dataset.set_u16s(tags::PATIENT_NAME, &[1]),
    Err(SetError::VrMismatch { .. })
));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Setting a value replaces the element, and drops the Group Length (gggg,0000) of its group if the
data set has one, since the size has changed. `remove`, `item_mut`, `insert_item`,
`replace_item` and `remove_item` edit the rest. The character set is chosen before the text it
encodes: `set_character_set` transcodes nothing already set.

`SetError` says what was refused: `NoDictionaryVr` for a tag the dictionary gives no VR (a
private tag), `VrMismatch` for a setter of another kind than the element's VR, `InvalidValue`
for a value outside the VR's repertoire or form, `ValueTooLong` past the VR's Length of Value
(PS3.5 Table 6.2-1), `Unencodable` for a character the character set lacks, and a few about
sequences and character sets.

### Building a data set in one chain

`DatasetBuilder` sets the common attributes of the SOP Common, Patient, General Study and General
Series modules by name, and keeps the first error for `build`, so that a chain needs one `?`:

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DatasetBuilder, Date, SpecificCharacterSet};

let dataset = DatasetBuilder::with_character_set(SpecificCharacterSet::IsoIr192)
    .sop_class_uid(uids::CT_IMAGE_STORAGE)
    .sop_instance_uid("1.2.826.0.1.3680043.9.9999.2")
    .patient_name("Müller^Hans")
    .patient_birth_date(Date::new(1970, 1, 2)?)
    .modality("CT")
    .str(tags::MANUFACTURER, "ACME")
    .with(|set| set.set_u16s(tags::ROWS, &[512]))
    .build()?;
assert_eq!(dataset.character_set(), SpecificCharacterSet::IsoIr192);
# Ok::<(), Box<dyn std::error::Error>>(())
```

It is a convenience, not a validator: it does not check the result against an IOD.

### Private tags and non-conformant data

For a tag the dictionary does not know, give the VR yourself: `DataElement::from_strs`,
`from_numbers` and `from_tags` validate as the setters do. Test data that must not conform takes
the raw path, which validates nothing:

```rust
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, SpecificCharacterSet};

let mut dataset = Dataset::new();
let creator = Tag::new(0x0009, 0x0010);
let private = Tag::new(0x0009, 0x1001);
let charset = dataset.character_set();
dataset.insert(DataElement::from_strs(creator, Vr::Lo, charset, &["ACME 1.0"])?);
dataset.insert(DataElement::from_strs(private, Vr::Sh, SpecificCharacterSet::Default, &["X"])?);

assert!(dataset.set_str(private, "X").is_err(), "the dictionary gives it no VR");

// Deliberately wrong: a date that is no date, as written.
dataset.insert(DataElement::bytes(tags::STUDY_DATE, Vr::Da, &b"tomorrow"[..]));
assert!(dataset.get(tags::STUDY_DATE).ok_or("missing")?.dates().is_err());
# Ok::<(), Box<dyn std::error::Error>>(())
```
