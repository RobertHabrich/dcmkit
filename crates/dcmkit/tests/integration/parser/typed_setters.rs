//! The typed setters of the object model against the reader and writer (REQ-OBJ-0011): what a
//! setter stores encodes, decodes and reads back as what was set, in Explicit and Implicit VR, at
//! the top level and inside items; and editing what was read writes a file that holds together.

use std::borrow::Cow;
use std::io::Cursor;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{entries, tags};
use dcmkit::encoding::{EncodeOptions, ReadLengths, SequenceLength, TransferSyntax};
use dcmkit::object::{
    DataElement, Dataset, Date, DateTime, DicomFile, FileMeta, Fraction, NameComponents,
    PersonName, SpecificCharacterSet, Time, UtcOffset, Value, format_decimal_string,
    parse_decimal_string,
};
use dcmkit::parser::{
    ReadOptions, WriteOptions, encode_dataset, read_file, read_file_with, write_file,
};
use proptest::prelude::*;
use proptest::string::string_regex;

use crate::common::put_element;

const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const SEQUENCE: Tag = tags::REFERENCED_IMAGE_SEQUENCE;

/// A Part-10 file around the encoded data set: only what reading needs of the File Meta group.
fn part10(dataset: &[u8], syntax: TransferSyntax) -> Vec<u8> {
    let mut group = Vec::new();
    let uid = syntax.uid().as_bytes();
    put_element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid, EXPLICIT, &mut group);
    let length = u32::try_from(group.len()).expect("fits").to_le_bytes();
    let mut file = vec![0; 128];
    file.extend_from_slice(b"DICM");
    let tag = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    put_element(tag, Vr::Ul, &length, EXPLICIT, &mut file);
    file.extend_from_slice(&group);
    file.extend_from_slice(dataset);
    file
}

/// `set` through [`encode_dataset`] and the reader.
fn through_the_wire(set: &Dataset<'_>, syntax: TransferSyntax) -> Dataset<'static> {
    let mut encoded = Vec::new();
    encode_dataset(set, syntax, EncodeOptions::new(), &mut encoded).expect("encodes");
    let file = part10(&encoded, syntax);
    read_file(&file).expect("reads back").dataset.into_owned()
}

/// The dictionary's tags whose VRs are `vrs`, but for those with a role of their own in a stream.
fn tags_with(vrs: &[Vr]) -> Vec<Tag> {
    entries()
        .iter()
        .filter(|entry| entry.vrs == vrs)
        .map(|entry| entry.tag)
        .filter(|tag| tag.group >= 0x0008 && !tag.is_group_length())
        .filter(|&tag| tag != tags::SPECIFIC_CHARACTER_SET)
        .collect()
}

/// The dictionary's tags whose only VR is `vr`.
fn tags_of(vr: Vr) -> Vec<Tag> {
    tags_with(&[vr])
}

/// A dictionary tag whose only VR is `vr`.
fn tag_of(vr: Vr) -> impl Strategy<Value = Tag> {
    prop::sample::select(tags_of(vr))
}

fn syntax() -> impl Strategy<Value = TransferSyntax> {
    prop_oneof![Just(EXPLICIT), Just(IMPLICIT)]
}

/// Runs `set` on a new data set in `charset`, or on an item of one, and the result through the
/// wire: the data set that `set` set something in, as read, for the reader's account of it.
fn set_and_read(
    charset: SpecificCharacterSet,
    syntax: TransferSyntax,
    nested: bool,
    set: impl FnOnce(&mut Dataset<'static>),
) -> Dataset<'static> {
    let mut top = Dataset::new();
    top.set_character_set(charset).expect("supported");
    if nested {
        let item = top.push_item(SEQUENCE, Dataset::new()).expect("a sequence");
        set(item);
    } else {
        set(&mut top);
    }
    let mut read = through_the_wire(&top, syntax);
    if nested {
        read = read.item(SEQUENCE, 0).expect("the item").clone();
    }
    read
}

/// The value field the text values should encode to: encoded under `charset`, delimited, padded.
fn field_of(vr: Vr, charset: SpecificCharacterSet, values: &[String]) -> Vec<u8> {
    let charset = if vr.uses_specific_character_set() {
        charset
    } else {
        SpecificCharacterSet::Default
    };
    if values.iter().all(String::is_empty) {
        return Vec::new();
    }
    let encoded: Vec<Vec<u8>> = values
        .iter()
        .map(|value| charset.encode(value).expect("encodable").into_owned())
        .collect();
    let mut field = encoded.join(&b'\\');
    if field.len() % 2 == 1 {
        field.push(vr.padding().expect("a string VR"));
    }
    field
}

/// A character set, and a regex class of characters it has, for any VR that takes it.
fn charset_class() -> impl Strategy<Value = (SpecificCharacterSet, &'static str)> {
    use SpecificCharacterSet as Cs;
    prop::sample::select(vec![
        (Cs::Default, "[a-zA-Z0-9.,]"),
        (Cs::IsoIr100, "[a-zA-Z0-9äöüßéÅ]"),
        (Cs::IsoIr101, "[a-zA-Z0-9ŁóźĄ]"),
        (Cs::IsoIr109, "[a-zA-Z0-9ħĦĉ]"),
        (Cs::IsoIr110, "[a-zA-Z0-9āĀ]"),
        (Cs::IsoIr144, "[a-zA-Z0-9Ивная]"),
        (Cs::IsoIr127, "[a-zA-Z0-9\u{628}\u{62A}]"),
        (Cs::IsoIr126, "[a-zA-Z0-9αλζ]"),
        (Cs::IsoIr138, "[a-zA-Z0-9\u{5D0}\u{5D1}]"),
        (Cs::IsoIr148, "[a-zA-Z0-9ğş]"),
        (Cs::IsoIr203, "[a-zA-Z0-9€œ]"),
        (Cs::IsoIr166, "[a-zA-Z0-9กข]"),
        (Cs::IsoIr13, "[a-zA-Z0-9ｱｲ‾]"),
        (Cs::IsoIr192, "[a-zA-Z0-9äéßЯ山田太郎€]"),
    ])
}

/// `count` values of `class`, each of at most `max` characters: some empty, some with leading
/// spaces, which survive, and spaces inside, but none ending in one.
fn values_of(
    class: &str,
    max: usize,
    count: std::ops::RangeInclusive<usize>,
) -> impl Strategy<Value = Vec<String>> {
    let pattern = format!(" {{0,2}}{class}(({class}| ){{0,{}}}{class})?", max - 4);
    let value = string_regex(&pattern).expect("a regex");
    prop::collection::vec(prop_oneof![1 => Just(String::new()), 5 => value], count)
}

/// A character set, and a few values in it.
fn values_in_a_set(max: usize) -> impl Strategy<Value = (SpecificCharacterSet, Vec<String>)> {
    charset_class()
        .prop_flat_map(move |(charset, class)| (Just(charset), values_of(class, max, 1..=3)))
}

macro_rules! numeric_round_trips {
    ($($name:ident: $setter:ident, $getter:ident, $t:ty, $vr:expr, $values:expr;)*) => {
        proptest! {$(
            #[test]
            fn $name(
                tag in tag_of($vr),
                values in prop::collection::vec($values, 0..8),
                syntax in syntax(),
                nested in any::<bool>(),
            ) {
                // Covers: REQ-OBJ-0011
                let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
                    set.$setter(tag, &values).expect("sets");
                });
                let element = read.get(tag).expect("read back");
                prop_assert_eq!(element.vr, $vr);
                let got = element.$getter().expect("reads as it was set");
                prop_assert_eq!(got.len(), values.len());
                let bits = |values: &[$t]| values
                    .iter()
                    .flat_map(|value| value.to_le_bytes())
                    .collect::<Vec<u8>>();
                prop_assert_eq!(bits(&got), bits(&values));
                prop_assert_eq!(element.value_bytes(), Some(&bits(&values)[..]));
            }
        )*}
    };
}

numeric_round_trips! {
    u16s_round_trip_us: set_u16s, as_u16s, u16, Vr::Us, any::<u16>();
    u16s_round_trip_ow: set_u16s, as_u16s, u16, Vr::Ow, any::<u16>();
    i16s_round_trip: set_i16s, as_i16s, i16, Vr::Ss, any::<i16>();
    u32s_round_trip_ul: set_u32s, as_u32s, u32, Vr::Ul, any::<u32>();
    u32s_round_trip_ol: set_u32s, as_u32s, u32, Vr::Ol, any::<u32>();
    i32s_round_trip: set_i32s, as_i32s, i32, Vr::Sl, any::<i32>();
    u64s_round_trip_uv: set_u64s, as_u64s, u64, Vr::Uv, any::<u64>();
    u64s_round_trip_ov: set_u64s, as_u64s, u64, Vr::Ov, any::<u64>();
    i64s_round_trip: set_i64s, as_i64s, i64, Vr::Sv, any::<i64>();
    f32s_round_trip_fl: set_f32s, as_f32s, f32, Vr::Fl, any::<f32>();
    f32s_round_trip_of: set_f32s, as_f32s, f32, Vr::Of, any::<f32>();
    f64s_round_trip_fd: set_f64s, as_f64s, f64, Vr::Fd, any::<f64>();
    f64s_round_trip_od: set_f64s, as_f64s, f64, Vr::Od, any::<f64>();
}

/// Reads the values set through `set_strs` back and compares them, and the raw field.
fn check_strs(
    tag: Tag,
    vr: Vr,
    charset: SpecificCharacterSet,
    values: &[String],
    syntax: TransferSyntax,
    nested: bool,
) -> Result<(), TestCaseError> {
    let read = set_and_read(charset, syntax, nested, |set| {
        set.set_strs(tag, values).expect("sets");
    });
    let element = read.get(tag).expect("read back");
    prop_assert_eq!(element.vr, vr);
    prop_assert_eq!(read.character_set(), charset, "the item inherits it");
    let got = element.strings_in(read.character_set()).expect("reads");
    let got: Vec<String> = got.into_iter().map(Cow::into_owned).collect();
    if values.iter().all(String::is_empty) {
        prop_assert!(got.is_empty(), "an empty field: {:?}", got);
    } else {
        prop_assert_eq!(&got, values);
    }
    let field = element.value_bytes().expect("bytes");
    prop_assert_eq!(field, &field_of(vr, charset, values)[..]);
    prop_assert_eq!(field.len() % 2, 0);
    Ok(())
}

proptest! {
    #[test]
    fn charset_sensitive_strings_round_trip_in_each_character_set(
        (vr, tag, (charset, values)) in prop::sample::select(vec![
            (Vr::Lo, 64),
            (Vr::Sh, 16),
            (Vr::Uc, 80),
            (Vr::Pn, 60),
        ])
        .prop_flat_map(|(vr, max)| (Just(vr), tag_of(vr), values_in_a_set(max))),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        check_strs(tag, vr, charset, &values, syntax, nested)?;
    }

    #[test]
    fn long_text_round_trips_with_what_only_it_may_hold(
        tag in prop_oneof![tag_of(Vr::Lt), tag_of(Vr::St), tag_of(Vr::Ut)],
        value in "[a-zA-Z0-9äöü\\\\\t\n\r\u{c}]([a-zA-Z0-9äöü \\\\\t\n\r\u{c}]{0,200}[a-zA-Z0-9äöü\\\\\n])?",
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let vr = dcmkit::dictionary::get(tag).and_then(dcmkit::dictionary::Entry::vr).expect("a VR");
        check_strs(tag, vr, SpecificCharacterSet::IsoIr100, &[value], syntax, nested)?;
    }

    #[test]
    fn what_delimits_a_person_name_is_plain_text_elsewhere(
        (vr, tag, values) in prop::sample::select(vec![(Vr::Lo, 64), (Vr::Sh, 16), (Vr::Uc, 80)])
            .prop_flat_map(|(vr, max)| (Just(vr), tag_of(vr), values_of("[a-z^=]", max, 1..=3))),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        check_strs(tag, vr, SpecificCharacterSet::Default, &values, syntax, nested)?;
    }

    #[test]
    fn yen_and_overline_round_trip_in_long_text_under_iso_ir_13(
        tag in prop_oneof![tag_of(Vr::Lt), tag_of(Vr::St), tag_of(Vr::Ut)],
        value in "[a-zA-Zｱｲ¥‾\t\n\r\u{c}]([a-zA-Zｱｲ¥‾ \t\n\r\u{c}]{0,100}[a-zA-Zｱ¥‾\n])?",
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let vr = dcmkit::dictionary::get(tag).and_then(dcmkit::dictionary::Entry::vr).expect("a VR");
        check_strs(tag, vr, SpecificCharacterSet::IsoIr13, &[value], syntax, nested)?;
    }

    #[test]
    fn a_us_or_ss_element_takes_the_vr_of_the_setter_under_explicit_vr(
        tag in prop::sample::select(tags_with(&[Vr::Us, Vr::Ss])),
        unsigned in prop::collection::vec(any::<u16>(), 0..4),
        signed in prop::collection::vec(any::<i16>(), 0..4),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, EXPLICIT, nested, |set| {
            set.set_u16s(tag, &unsigned).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        prop_assert_eq!(element.vr, Vr::Us);
        prop_assert_eq!(element.as_u16s().expect("US").to_vec(), unsigned);
        let read = set_and_read(SpecificCharacterSet::Default, EXPLICIT, nested, |set| {
            set.set_i16s(tag, &signed).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        prop_assert_eq!(element.vr, Vr::Ss);
        prop_assert_eq!(element.as_i16s().expect("SS").to_vec(), signed);
    }

    #[test]
    fn an_ob_or_ow_element_takes_ow(
        tag in prop::sample::select(tags_with(&[Vr::Ob, Vr::Ow])),
        values in prop::collection::vec(any::<u16>(), 0..8),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_u16s(tag, &values).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        prop_assert_eq!(element.vr, Vr::Ow);
        prop_assert_eq!(element.as_u16s().expect("OW").to_vec(), values);
    }

    #[test]
    fn default_repertoire_strings_round_trip_whatever_the_set(
        (vr, values, tag) in prop_oneof![
            values_of("[A-Z0-9_]", 16, 1..=4).prop_map(|v| (Vr::Cs, v)),
            values_of("[a-zA-Z0-9]", 16, 1..=4).prop_map(|v| (Vr::Ae, v)),
            prop::collection::vec("[0-9]{3}[DWMY]", 1..=3).prop_map(|v| (Vr::As, v)),
            "[a-z]{1,8}://[a-z0-9/.?=&\\\\]{1,60}".prop_map(|v| (Vr::Ur, vec![v])),
        ]
        .prop_flat_map(|(vr, values)| (Just(vr), Just(values), tag_of(vr))),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        check_strs(tag, vr, SpecificCharacterSet::IsoIr100, &values, syntax, nested)?;
    }

    #[test]
    fn decimals_read_back_as_the_form_a_ds_holds(
        tag in tag_of(Vr::Ds),
        values in prop::collection::vec(any::<f64>().prop_filter("finite", |v| v.is_finite()), 0..5),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_decimals(tag, &values).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        let expected: Vec<u64> = values
            .iter()
            .map(|&value| {
                let form = format_decimal_string(value).expect("finite");
                parse_decimal_string(&form).expect("parses").to_bits()
            })
            .collect();
        let got: Vec<u64> = element.decimals().expect("DS").iter().map(|v| v.to_bits()).collect();
        prop_assert_eq!(got, expected);
        prop_assert_eq!(element.value_len() % 2, 0);
    }

    #[test]
    fn integers_round_trip(
        tag in tag_of(Vr::Is),
        values in prop::collection::vec(any::<i32>(), 0..5),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_integers(tag, &values).expect("sets");
        });
        prop_assert_eq!(read.get(tag).expect("read back").integers(), Ok(values));
    }

    #[test]
    fn dates_round_trip(
        tag in tag_of(Vr::Da),
        values in prop::collection::vec(date(), 1..4),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_dates(tag, &values).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        prop_assert_eq!(element.dates(), Ok(values));
        prop_assert_eq!(element.value_len() % 2, 0);
    }

    #[test]
    fn a_single_date_round_trips(
        tag in tag_of(Vr::Da),
        value in date(),
        syntax in syntax(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, false, |set| {
            set.set_date(tag, value).expect("sets");
        });
        prop_assert_eq!(read.get(tag).expect("read back").dates(), Ok(vec![value]));
    }

    #[test]
    fn times_round_trip_with_their_precision(
        tag in tag_of(Vr::Tm),
        values in prop::collection::vec(time(), 1..4),
        single in time(),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_times(tag, &values).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        prop_assert_eq!(element.times(), Ok(values));
        prop_assert_eq!(element.value_len() % 2, 0);
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_time(tag, single).expect("sets");
        });
        prop_assert_eq!(read.get(tag).expect("read back").times(), Ok(vec![single]));
    }

    #[test]
    fn date_times_round_trip_with_their_precision(
        tag in tag_of(Vr::Dt),
        values in prop::collection::vec(date_time(), 1..4),
        single in date_time(),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_date_times(tag, &values).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        prop_assert_eq!(element.date_times(), Ok(values));
        prop_assert_eq!(element.value_len() % 2, 0);
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_date_time(tag, single).expect("sets");
        });
        prop_assert_eq!(read.get(tag).expect("read back").date_times(), Ok(vec![single]));
    }

    #[test]
    fn person_names_round_trip_in_each_character_set(
        tag in tag_of(Vr::Pn),
        (charset, names) in charset_class()
            .prop_flat_map(|(charset, class)| (Just(charset), names_of(class))),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(charset, syntax, nested, |set| {
            set.set_pns(tag, &names).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        let got = element.person_names_in(read.character_set()).expect("PN");
        if names.iter().all(PersonName::is_empty) {
            prop_assert!(got.is_empty(), "an empty field: {:?}", got);
        } else {
            prop_assert_eq!(got, names.clone());
        }
        if let Some(single) = names.iter().find(|name| !name.is_empty()) {
            let read = set_and_read(charset, syntax, nested, |set| {
                set.set_pn(tag, single).expect("sets");
            });
            let got = read.get(tag).expect("read back").person_names_in(read.character_set());
            prop_assert_eq!(got.expect("PN"), std::slice::from_ref(single));
        }
    }

    #[test]
    fn uids_round_trip_padded_with_nul(
        tag in tag_of(Vr::Ui),
        values in prop::collection::vec("[1-2](\\.[1-9][0-9]{0,8}){1,5}", 1..4),
        single in "[1-2](\\.[1-9][0-9]{0,8}){1,5}",
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_uids(tag, &values).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        prop_assert_eq!(element.strings().expect("text"), values.clone());
        let field = field_of(Vr::Ui, SpecificCharacterSet::Default, &values);
        prop_assert_eq!(element.value_bytes(), Some(&field[..]));
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_uid(tag, &single).expect("sets");
        });
        let got = read.get(tag).expect("read back").strings().expect("text");
        prop_assert_eq!(got, vec![single]);
    }

    #[test]
    fn tags_round_trip(
        tag in tag_of(Vr::At),
        values in prop::collection::vec(prop::sample::select(tags_of(Vr::Us)), 0..5),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::Default, syntax, nested, |set| {
            set.set_tags(tag, &values).expect("sets");
        });
        prop_assert_eq!(read.get(tag).expect("read back").as_tags(), Ok(values));
    }

    #[test]
    fn sequences_round_trip_at_any_depth(
        tag in tag_of(Vr::Sq),
        inner in tag_of(Vr::Sq),
        rows in prop::collection::vec(any::<u16>(), 0..4),
        syntax in syntax(),
        nested in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0011
        let read = set_and_read(SpecificCharacterSet::IsoIr100, syntax, nested, |set| {
            let items = rows
                .iter()
                .map(|&value| {
                    // What is set in an item is encoded under the set it has by then, so it is
                    // made in a data set of that one.
                    let mut around = Dataset::new();
                    around.set_character_set(SpecificCharacterSet::IsoIr100).expect("sets");
                    let item = around.push_item(tag, Dataset::new()).expect("a sequence");
                    item.set_u16s(tags::ROWS, &[value]).expect("sets");
                    let leaf = item.push_item(inner, Dataset::new()).expect("a sequence");
                    leaf.set_str(tags::PATIENT_ID, "Müller").expect("Latin-1");
                    around.remove_item(tag, 0).expect("the item")
                })
                .collect();
            set.set_sequence(tag, items).expect("sets");
        });
        let element = read.get(tag).expect("read back");
        prop_assert_eq!(element.vr, Vr::Sq);
        let items = element.items().expect("items");
        prop_assert_eq!(items.len(), rows.len());
        for (item, &value) in items.iter().zip(&rows) {
            let got = item.get(tags::ROWS).expect("read back").as_u16s().expect("US").to_vec();
            prop_assert_eq!(got, vec![value]);
            let leaf = item.item(inner, 0).expect("the leaf");
            prop_assert_eq!(leaf.character_set(), SpecificCharacterSet::IsoIr100);
            let id = leaf.get(tags::PATIENT_ID).expect("read back");
            prop_assert_eq!(id.strings_in(leaf.character_set()).expect("text"), ["Müller"]);
        }
    }
}

fn date() -> impl Strategy<Value = Date> {
    (0..=9999_u16, 1..=12_u8, 1..=28_u8).prop_map(|(y, m, d)| Date::new(y, m, d).expect("a date"))
}

fn fraction() -> impl Strategy<Value = Fraction> {
    (1..=6_u8)
        .prop_flat_map(|digits| (Just(digits), 0..10_u32.pow(u32::from(digits))))
        .prop_map(|(digits, value)| Fraction::new(digits, value).expect("a fraction"))
}

/// A time of day of any precision: `(minute, second, fraction)`, each present only with the former.
fn clock() -> impl Strategy<Value = (Option<u8>, Option<u8>, Option<Fraction>)> {
    prop_oneof![
        Just((None, None, None)),
        (0..60_u8).prop_map(|m| (Some(m), None, None)),
        (0..60_u8, 0..=60_u8).prop_map(|(m, s)| (Some(m), Some(s), None)),
        (0..60_u8, 0..=60_u8, fraction()).prop_map(|(m, s, f)| (Some(m), Some(s), Some(f))),
    ]
}

fn time() -> impl Strategy<Value = Time> {
    (0..24_u8, clock()).prop_map(|(h, (m, s, f))| Time::new(h, m, s, f).expect("a time"))
}

fn offset() -> impl Strategy<Value = Option<UtcOffset>> {
    prop::option::of(
        (-720..=840_i16).prop_map(|minutes| UtcOffset::from_minutes(minutes).expect("an offset")),
    )
}

fn date_time() -> impl Strategy<Value = DateTime> {
    let down_to_the_day =
        (0..=9999_u16, 1..=12_u8, 1..=28_u8).prop_map(|(y, m, d)| (y, Some(m), Some(d)));
    prop_oneof![
        (0..=9999_u16, offset()).prop_map(|(y, o)| {
            DateTime::new(y, None, None, None, None, None, None, o).expect("a year")
        }),
        (0..=9999_u16, 1..=12_u8, offset()).prop_map(|(y, m, o)| {
            DateTime::new(y, Some(m), None, None, None, None, None, o).expect("a month")
        }),
        (down_to_the_day, prop::option::of(0..24_u8), offset()).prop_map(|((y, m, d), h, o)| {
            DateTime::new(y, m, d, h, None, None, None, o).expect("a day or hour")
        }),
        (
            (0..=9999_u16, 1..=12_u8, 1..=28_u8),
            0..24_u8,
            clock(),
            offset()
        )
            .prop_map(|((y, mo, d), h, (mi, s, f), o)| {
                DateTime::new(y, Some(mo), Some(d), Some(h), mi, s, f, o).expect("a full stamp")
            }),
    ]
}

/// One to three names of the regex class `class`, some of them empty.
fn names_of(class: &str) -> impl Strategy<Value = Vec<PersonName<'static>>> {
    let pattern = format!("({class}{{1,6}})?");
    let component = || string_regex(&pattern).expect("a regex");
    let group = || {
        [
            component(),
            component(),
            component(),
            component(),
            component(),
        ]
    };
    let name = [group(), group(), group()].prop_map(|groups| {
        let [first, second, third] = groups
            .map(|[a, b, c, d, e]| NameComponents::new(a, b, c, d, e).expect("no delimiters"));
        PersonName::new(first, second, third)
    });
    prop::collection::vec(
        prop_oneof![1 => Just(PersonName::default()), 3 => name],
        1..=3,
    )
}

// ---- Editing what was read ----

fn bytes_element(tag: Tag, vr: Vr, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.to_vec())
}

fn file_of(set: Dataset<'_>) -> DicomFile<'_> {
    DicomFile::new(FileMeta::new(Dataset::new()), set)
}

/// A data set with what an edit must account for: a character set, Group Lengths, sequences of both
/// length forms holding items of both, and a value to leave unread.
fn sample() -> Dataset<'static> {
    let mut defined = Dataset::new();
    defined.insert(bytes_element(tags::ROWS, Vr::Us, &[1, 0]));
    defined.set_item_length(Some(SequenceLength::Defined));
    let mut undefined = Dataset::new();
    undefined.insert(bytes_element(tags::PATIENT_ID, Vr::Lo, b"M\xFCller"));
    undefined.set_item_length(Some(SequenceLength::Undefined));

    let mut set = Dataset::new();
    set.insert(bytes_element(Tag::new(0x0008, 0), Vr::Ul, &[0; 4]));
    set.insert(bytes_element(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        b"ISO_IR 100",
    ));
    set.insert(bytes_element(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0"));
    set.insert(bytes_element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0"));
    set.insert(
        DataElement::sequence(SEQUENCE, vec![defined, undefined])
            .with_sequence_length(Some(SequenceLength::Defined)),
    );
    set.insert(
        DataElement::sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![Dataset::new()])
            .with_sequence_length(Some(SequenceLength::Undefined)),
    );
    set.insert(bytes_element(Tag::new(0x0010, 0), Vr::Ul, &[20, 0, 0, 0]));
    set.insert(bytes_element(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"M\xFCller^Hans ",
    ));
    set.insert(bytes_element(tags::PATIENT_ID, Vr::Lo, b"1234"));
    set.insert(bytes_element(Tag::new(0x0028, 0), Vr::Ul, &[10, 0, 0, 0]));
    set.insert(bytes_element(tags::ROWS, Vr::Us, &[0, 2]));
    set.insert(bytes_element(tags::PIXEL_DATA, Vr::Ow, &[0x5A; 64]));
    set
}

fn sample_file() -> Vec<u8> {
    write_file(&file_of(sample()), EXPLICIT, WriteOptions::pass_through())
        .expect("writes")
        .bytes
}

/// The same edit, whichever way the data set was read.
fn edit(set: &mut Dataset<'_>) {
    set.set_str(tags::PATIENT_NAME, "Müller^Hans-Peter")
        .expect("Latin-1");
    set.set_u16s(tags::ROWS, &[1024]).expect("sets");
    let item = set.item_mut(SEQUENCE, 1).expect("the item");
    item.set_str(tags::PATIENT_ID, "Mü")
        .expect("inherited Latin-1");
    set.push_item(tags::REFERENCED_SERIES_SEQUENCE, Dataset::new())
        .expect("a sequence")
        .set_uid(tags::SERIES_INSTANCE_UID, "1.2.3")
        .expect("sets");
}

#[test]
fn an_edit_on_a_borrowing_read_stores_owned_values_next_to_borrowed_ones() {
    // Covers: REQ-OBJ-0011
    let bytes = sample_file();
    let mut file = read_file(&bytes).expect("reads");
    edit(&mut file.dataset);

    let value = |tag| &file.dataset.get(tag).expect("there").value;
    assert!(matches!(
        value(tags::PATIENT_NAME),
        Value::Bytes(Cow::Owned(_))
    ));
    assert!(matches!(
        value(tags::SOP_CLASS_UID),
        Value::Bytes(Cow::Borrowed(_))
    ));
    assert!(matches!(
        value(tags::PIXEL_DATA),
        Value::Bytes(Cow::Borrowed(_))
    ));

    let written = write_file(&file, EXPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    let again = read_file(&written).expect("reads back");
    assert_eq!(again.dataset, file.dataset);
}

#[test]
fn a_file_edited_writes_no_stale_group_length() {
    // Covers: REQ-OBJ-0011
    let bytes = sample_file();
    let untouched = read_file(&bytes).expect("reads");
    for group in [0x0008, 0x0010, 0x0028] {
        assert!(
            untouched.dataset.get(Tag::new(group, 0)).is_some(),
            "the fixture has ({group:04X},0000)"
        );
    }
    let same = write_file(&untouched, EXPLICIT, WriteOptions::pass_through())
        .expect("writes")
        .bytes;
    assert_eq!(same, bytes, "unedited, it stays");

    let mut file = read_file(&bytes).expect("reads");
    file.dataset
        .set_str(tags::PATIENT_NAME, "Doe^John")
        .expect("sets");
    let written = write_file(&file, EXPLICIT, WriteOptions::pass_through())
        .expect("writes")
        .bytes;
    let again = read_file(&written).expect("reads back");
    assert!(
        again.dataset.get(Tag::new(0x0010, 0)).is_none(),
        "the group edited"
    );
    assert!(
        again.dataset.get(Tag::new(0x0008, 0)).is_some(),
        "another group"
    );
    assert!(
        again.dataset.get(Tag::new(0x0028, 0)).is_some(),
        "another group"
    );

    // An edit deep down changes the size of the group that holds the sequence.
    let mut file = read_file(&bytes).expect("reads");
    file.dataset
        .path_mut(&[(SEQUENCE, 0)])
        .expect("the item")
        .set_u16s(tags::ROWS, &[1, 2, 3])
        .expect("sets");
    let written = write_file(&file, EXPLICIT, WriteOptions::pass_through())
        .expect("writes")
        .bytes;
    let again = read_file(&written).expect("reads back");
    assert!(
        again.dataset.get(Tag::new(0x0008, 0)).is_none(),
        "above the edit"
    );
    assert!(
        again.dataset.get(Tag::new(0x0010, 0)).is_some(),
        "elsewhere"
    );
}

#[test]
fn length_forms_recorded_stay_and_defined_lengths_are_computed_anew() {
    // Covers: REQ-OBJ-0011
    let bytes = sample_file();
    let mut file = read_file(&bytes).expect("reads");
    let item = file
        .dataset
        .item_mut(SEQUENCE, 0)
        .expect("defined-length item");
    item.set_u16s(tags::ROWS, &[1, 2, 3, 4, 5, 6, 7, 8])
        .expect("sets");
    let item = file
        .dataset
        .item_mut(SEQUENCE, 1)
        .expect("undefined-length item");
    item.set_str(tags::PATIENT_ID, "something longer than before")
        .expect("sets");

    let options = EncodeOptions::new().with_read_lengths(ReadLengths::Keep);
    let mut encoded = Vec::new();
    encode_dataset(&file.dataset, EXPLICIT, options, &mut encoded).expect("encodes");
    let wrapped = part10(&encoded, EXPLICIT);
    let again = read_file(&wrapped).expect("the lengths hold").dataset;

    assert_eq!(again, file.dataset, "and everything after them reads");
    let sequence = again.get(SEQUENCE).expect("there");
    assert_eq!(sequence.sequence_length(), Some(SequenceLength::Defined));
    let items = sequence.items().expect("items");
    assert_eq!(items[0].item_length(), Some(SequenceLength::Defined));
    assert_eq!(items[1].item_length(), Some(SequenceLength::Undefined));
    assert_eq!(
        again
            .get(tags::REFERENCED_SERIES_SEQUENCE)
            .and_then(DataElement::sequence_length),
        Some(SequenceLength::Undefined)
    );

    // A new sequence takes the writer's form.
    let mut file = read_file(&bytes).expect("reads");
    file.dataset
        .set_sequence(SEQUENCE, vec![Dataset::new()])
        .expect("sets");
    let mut encoded = Vec::new();
    let options = options.with_sequence_length(SequenceLength::Undefined);
    encode_dataset(&file.dataset, EXPLICIT, options, &mut encoded).expect("encodes");
    let wrapped = part10(&encoded, EXPLICIT);
    let again = read_file(&wrapped).expect("reads back").dataset;
    let sequence = again.get(SEQUENCE).expect("there");
    assert_eq!(sequence.sequence_length(), Some(SequenceLength::Undefined));
    assert_eq!(
        sequence.items().expect("items")[0].item_length(),
        Some(SequenceLength::Undefined)
    );
}

#[test]
fn a_deferred_read_edited_and_loaded_is_an_eager_read_with_the_same_edit() {
    // Covers: REQ-OBJ-0011
    let bytes = sample_file();

    let mut eager = read_file(&bytes).expect("reads");
    edit(&mut eager.dataset);
    let eagerly = write_file(&eager, EXPLICIT, WriteOptions::pass_through())
        .expect("writes")
        .bytes;

    let options = ReadOptions::new().with_defer_values_above(8);
    let mut deferred = read_file_with(&bytes, options).expect("reads");
    assert!(
        deferred
            .dataset
            .get(tags::PIXEL_DATA)
            .expect("there")
            .is_deferred()
    );
    assert!(
        deferred
            .dataset
            .get(tags::PATIENT_NAME)
            .expect("there")
            .is_deferred()
    );
    edit(&mut deferred.dataset);
    assert!(
        !deferred
            .dataset
            .get(tags::PATIENT_NAME)
            .expect("there")
            .is_deferred()
    );

    let dataset = deferred
        .dataset
        .load_deferred(&mut Cursor::new(&bytes))
        .expect("the ranges still hold");
    let loaded = DicomFile::new(deferred.meta, dataset);
    let lazily = write_file(&loaded, EXPLICIT, WriteOptions::pass_through())
        .expect("writes")
        .bytes;
    assert_eq!(lazily, eagerly);
}

#[test]
fn the_raw_path_takes_anything_and_it_survives_encoding() {
    // Covers: REQ-OBJ-0011
    let invalid: &[(Tag, Vr, &[u8])] = &[
        (tags::STUDY_DATE, Vr::Da, b"not a date"),
        (tags::PIXEL_SPACING, Vr::Ds, b"1,5\\\xFF\x00xx"),
        (tags::SOP_CLASS_UID, Vr::Ui, b"\x7F\x01\\..."),
        (tags::IMAGE_TYPE, Vr::Cs, b"lower\\case\x1B\x1B"),
        (tags::PATIENT_AGE, Vr::As, b"12345Q"),
        (tags::PATIENT_NAME, Vr::Pn, b"a^b^c^d^e^f^g=h=i=j=k\xFF"),
        (tags::PATIENT_ID, Vr::Lo, &[b'x'; 66]),
        (tags::ROWS, Vr::Ds, b"wrong VR"),
    ];
    let mut set = Dataset::new();
    for &(tag, vr, value) in invalid {
        set.insert(DataElement::bytes(tag, vr, value));
    }
    let read = through_the_wire(&set, EXPLICIT);
    for &(tag, vr, value) in invalid {
        let element = read.get(tag).expect("there");
        assert_eq!(element.vr, vr, "{tag}");
        assert_eq!(element.value_bytes(), Some(value), "{tag}");
    }
}

#[test]
fn a_repeated_character_set_leaves_items_read_with_the_set_in_force_then() {
    // Covers: REQ-OBJ-0011, REQ-PARSE-0006
    // Out of order, which reading takes: ISO_IR 100, a sequence, ISO_IR 144.
    let mut item = Dataset::new();
    item.insert(bytes_element(tags::PATIENT_ID, Vr::Lo, b"\xE9 "));
    let mut stream = Vec::new();
    let mut first = Dataset::new();
    first.insert(bytes_element(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        b"ISO_IR 100",
    ));
    first.insert(DataElement::sequence(SEQUENCE, vec![item]));
    encode_dataset(&first, EXPLICIT, EncodeOptions::new(), &mut stream).expect("encodes");
    let again = tags::SPECIFIC_CHARACTER_SET;
    put_element(again, Vr::Cs, b"ISO_IR 144", EXPLICIT, &mut stream);

    let file = part10(&stream, EXPLICIT);
    let read = read_file(&file).expect("reads").dataset;
    assert_eq!(
        read.character_set(),
        SpecificCharacterSet::IsoIr144,
        "the last one"
    );
    let item = read.item(SEQUENCE, 0).expect("the item");
    assert_eq!(item.character_set(), SpecificCharacterSet::IsoIr100);

    // An edit afterwards brings the item in step, even to the set the data set already reports.
    let mut read = read;
    read.set_character_set(SpecificCharacterSet::IsoIr144)
        .expect("sets");
    let item = read.item(SEQUENCE, 0).expect("the item");
    assert_eq!(item.character_set(), SpecificCharacterSet::IsoIr144);
}

#[test]
fn a_character_set_with_vr_sq_walks_no_items_when_read() {
    // Covers: REQ-OBJ-0011, REQ-PARSE-0006
    // ISO_IR 100, a sequence, and (0008,0005) again as a sequence, which holds no set: a walk
    // would take the item to what the data set now reports.
    let mut first = Dataset::new();
    first.insert(bytes_element(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        b"ISO_IR 100",
    ));
    first.insert(DataElement::sequence(SEQUENCE, vec![Dataset::new()]));
    let mut stream = Vec::new();
    encode_dataset(&first, EXPLICIT, EncodeOptions::new(), &mut stream).expect("encodes");
    let mut second = Dataset::new();
    second.insert(DataElement::sequence(tags::SPECIFIC_CHARACTER_SET, vec![]));
    encode_dataset(&second, EXPLICIT, EncodeOptions::new(), &mut stream).expect("encodes");

    let file = part10(&stream, EXPLICIT);
    let read = read_file(&file).expect("reads").dataset;
    let element = read.get(tags::SPECIFIC_CHARACTER_SET).expect("there");
    assert_eq!(element.vr, Vr::Sq);
    assert_eq!(read.character_set(), SpecificCharacterSet::Default);
    let item = read.item(SEQUENCE, 0).expect("the item");
    assert_eq!(item.character_set(), SpecificCharacterSet::IsoIr100);
}

#[test]
fn signed_values_on_a_us_or_ss_element_read_back_signed() {
    // Covers: REQ-OBJ-0011, REQ-PARSE-0019
    // Implicit VR carries no VR: the reader takes the one Pixel Representation selects.
    let mut set = Dataset::new();
    set.set_u16s(tags::PIXEL_REPRESENTATION, &[1])
        .expect("sets");
    set.set_i16s(tags::SMALLEST_IMAGE_PIXEL_VALUE, &[-1])
        .expect("sets");
    assert_eq!(
        set.get(tags::SMALLEST_IMAGE_PIXEL_VALUE).expect("set").vr,
        Vr::Ss
    );
    for syntax in [IMPLICIT, EXPLICIT] {
        let read = through_the_wire(&set, syntax);
        assert_eq!(read, set, "{syntax:?}");
        let element = read
            .get(tags::SMALLEST_IMAGE_PIXEL_VALUE)
            .expect("read back");
        assert_eq!(element.as_i16s().expect("SS").as_ref(), [-1], "{syntax:?}");
    }

    // Without one, it can only give US, the bit pattern kept.
    set.remove(tags::PIXEL_REPRESENTATION);
    let read = through_the_wire(&set, IMPLICIT);
    let element = read
        .get(tags::SMALLEST_IMAGE_PIXEL_VALUE)
        .expect("read back");
    assert_eq!(element.as_u16s().expect("US").as_ref(), [65535]);
}
