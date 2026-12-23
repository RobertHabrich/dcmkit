//! Golden-file tests of the DICOM JSON Model (`dcmkit::object::json`, as `dcmkit dump --format
//! json` prints it) of files the reader read: one synthetic fixture per VR family, written and read
//! back, whose JSON must equal `golden/<name>.json`.
//!
//! After an intended change of the encoding, regenerate the files with
//! `JSON_BLESS=1 cargo test -p dcmkit --test integration -- parser::json`, and review the diff.

use std::path::PathBuf;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeOptions, SequenceLength, TransferSyntax};
use dcmkit::object::json::{Json, JsonError, Reason};
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
use dcmkit::parser::{Implementation, WriteOptions, read_file, write_file};

/// Compares `actual` with the golden file `name`, or rewrites it when `JSON_BLESS` is set.
fn assert_golden(name: &str, actual: &str) {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests",
        "integration",
        "parser",
        "golden",
        &format!("{name}.json"),
    ]
    .iter()
    .collect();
    // One line, ending in a newline as `dcmkit dump --format json` prints it.
    let actual = format!("{actual}\n");
    if std::env::var_os("JSON_BLESS").is_some() {
        std::fs::write(&path, &actual).expect("writes the golden file");
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (JSON_BLESS=1 creates it)", path.display()));
    assert!(
        expected == actual,
        "{name}: the JSON differs from {}\n--- expected\n{expected}--- actual\n{actual}",
        path.display()
    );
}

fn bytes(tag: Tag, vr: Vr, value: impl Into<Vec<u8>>) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.into())
}

fn text(tag: Tag, vr: Vr, value: &str) -> DataElement<'static> {
    bytes(tag, vr, value.as_bytes())
}

/// The little-endian bytes of `values`, each `N` bytes long.
fn le<const N: usize, T: Copy>(values: &[T], to_le: fn(T) -> [u8; N]) -> Vec<u8> {
    values.iter().flat_map(|&value| to_le(value)).collect()
}

fn dataset(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    for element in elements {
        set.insert(element);
    }
    set
}

/// A data set of `elements` and the SOP Common elements the file writer names the instance by.
fn with_sop_common(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = dataset(elements);
    set.insert(text(
        tags::SOP_CLASS_UID,
        Vr::Ui,
        uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
    ));
    set.insert(text(tags::SOP_INSTANCE_UID, Vr::Ui, "1.2.3.4.5.6"));
    set
}

/// Writes `set` as a Part-10 file in `transfer_syntax` and reads it back.
fn round_trip(
    set: Dataset<'static>,
    transfer_syntax: TransferSyntax,
    encoding: EncodeOptions,
) -> DicomFile<'static> {
    let identity = Implementation::new("1.2.3.4", "GOLDEN").expect("valid identity");
    let options = WriteOptions::new()
        .with_implementation(identity)
        .with_encoding(encoding);
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
    let bytes = write_file(&file, transfer_syntax, options)
        .expect("writes")
        .bytes;
    read_file(&bytes).expect("reads back").into_owned()
}

/// The strict JSON of `set` after a round trip through Explicit VR Little Endian.
fn json(set: Dataset<'static>) -> String {
    let file = round_trip(
        set,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    Json::dataset(&file.dataset)
        .strict()
        .to_json()
        .expect("conformant")
}

#[test]
fn strings() {
    // Covers: REQ-OBJ-0013
    // The string VRs of Table F.2.3-1, multi-valued with an empty value, single-valued with a
    // backslash, under a Specific Character Set that a sequence item overrides.
    let item = dataset([
        text(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, "ISO_IR 192"),
        text(tags::INSTITUTION_NAME, Vr::Lo, "Zürich Universitätsspital"),
    ]);
    let set = with_sop_common([
        text(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, "ISO_IR 100"),
        text(tags::IMAGE_TYPE, Vr::Cs, "ORIGINAL\\\\PRIMARY"),
        text(tags::STUDY_DATE, Vr::Da, "20240229"),
        text(tags::STUDY_TIME, Vr::Tm, "120000.5"),
        text(tags::ACQUISITION_DATE_TIME, Vr::Dt, "20240229120000.5+0100"),
        text(tags::RETRIEVE_AE_TITLE, Vr::Ae, "STORESCP\\ARCHIVE"),
        text(tags::PATIENT_AGE, Vr::As, "042Y"),
        text(tags::RETRIEVE_URL, Vr::Ur, "https://pacs.example/studies/1"),
        bytes(tags::INSTITUTION_NAME, Vr::Lo, *b"Klinik K\xF6ln"),
        text(tags::STATION_NAME, Vr::Sh, "CT01"),
        text(tags::IMAGE_COMMENTS, Vr::Lt, "C:\\images\r\nline \"two\""),
        text(tags::DERIVATION_DESCRIPTION, Vr::St, "  short"),
        text(tags::STRAIN_ADDITIONAL_INFORMATION, Vr::Ut, "unlimited"),
        text(tags::LONG_CODE_VALUE, Vr::Uc, "a\\b"),
        DataElement::sequence(tags::REFERENCED_PATIENT_SEQUENCE, vec![item]),
    ]);
    assert_golden("json_strings", &json(set));
}

#[test]
fn person_names() {
    // Covers: REQ-OBJ-0013
    let set = with_sop_common([
        text(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, "ISO_IR 192"),
        text(
            tags::PATIENT_NAME,
            Vr::Pn,
            "Yamada^Tarou=山田^太郎=やまだ^たろう",
        ),
        text(tags::REFERRING_PHYSICIAN_NAME, Vr::Pn, "^Bob^^Dr."),
        text(
            tags::PERFORMING_PHYSICIAN_NAME,
            Vr::Pn,
            "Wang^XiaoDong=王^小東\\\\=Ideographic^Only",
        ),
        text(tags::OPERATORS_NAME, Vr::Pn, ""),
    ]);
    assert_golden("json_person_names", &json(set));
}

#[test]
fn numbers() {
    // Covers: REQ-OBJ-0013
    // DS and IS from their text; the binary numbers; AT as hex digits.
    let set = with_sop_common([
        text(tags::PIXEL_SPACING, Vr::Ds, " +1.50E+02\\.5\\007\\-0.0"),
        text(tags::INSTANCE_NUMBER, Vr::Is, "+0042\\\\-7"),
        bytes(tags::ROWS, Vr::Us, le(&[512_u16], u16::to_le_bytes)),
        bytes(
            tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
            Vr::Ss,
            le(&[-2_i16, 0, 16], i16::to_le_bytes),
        ),
        bytes(
            tags::SIMPLE_FRAME_LIST,
            Vr::Ul,
            le(&[1_u32, u32::MAX], u32::to_le_bytes),
        ),
        bytes(
            tags::REFERENCE_PIXEL_X0,
            Vr::Sl,
            le(&[i32::MIN], i32::to_le_bytes),
        ),
        bytes(
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            Vr::Fd,
            le(&[0.1_f64, -1e300, 2.0], f64::to_le_bytes),
        ),
        bytes(
            tags::RECOMMENDED_DISPLAY_FRAME_RATE_IN_FLOAT,
            Vr::Fl,
            le(&[0.1_f32, 1.5e-7], f32::to_le_bytes),
        ),
        bytes(
            Tag::new(0x0011, 0x1010),
            Vr::Sv,
            le(&[i64::MIN, -1], i64::to_le_bytes),
        ),
        bytes(
            Tag::new(0x0011, 0x1011),
            Vr::Uv,
            le(&[u64::MAX], u64::to_le_bytes),
        ),
        bytes(
            tags::FRAME_INCREMENT_POINTER,
            Vr::At,
            le(&[0x0018_u16, 0x1063, 0x0009, 0x10AB], u16::to_le_bytes),
        ),
        text(Tag::new(0x0011, 0x0010), Vr::Lo, "ACME 1.0"),
    ]);
    assert_golden("json_numbers", &json(set));
}

#[test]
fn binary() {
    // Covers: REQ-OBJ-0013
    // InlineBinary for every binary VR (§F.2.7); an empty element without a value (§F.2.5).
    let set = with_sop_common([
        text(Tag::new(0x0011, 0x0010), Vr::Lo, "ACME 1.0"),
        bytes(
            Tag::new(0x0011, 0x1001),
            Vr::Ob,
            *b"\xCF\x4C\x7D\x73\xCB\xFB",
        ),
        bytes(
            Tag::new(0x0011, 0x1002),
            Vr::Od,
            le(&[1.0_f64], f64::to_le_bytes),
        ),
        bytes(
            Tag::new(0x0011, 0x1003),
            Vr::Of,
            le(&[1.0_f32], f32::to_le_bytes),
        ),
        bytes(
            Tag::new(0x0011, 0x1004),
            Vr::Ol,
            le(&[7_u32], u32::to_le_bytes),
        ),
        bytes(
            Tag::new(0x0011, 0x1005),
            Vr::Ov,
            le(&[7_u64], u64::to_le_bytes),
        ),
        bytes(
            Tag::new(0x0011, 0x1006),
            Vr::Ow,
            le(&[0x1234_u16], u16::to_le_bytes),
        ),
        bytes(Tag::new(0x0011, 0x1007), Vr::Un, *b"\x01\x02\x03\x04"),
        bytes(Tag::new(0x0011, 0x1008), Vr::Ob, []),
        bytes(
            tags::PIXEL_DATA,
            Vr::Ow,
            le(&[0xABCD_u16, 0x1234], u16::to_le_bytes),
        ),
    ]);
    assert_golden("json_binary", &json(set));
}

#[test]
fn encapsulated_pixel_data() {
    // Covers: REQ-OBJ-0013
    // Its Value Field as encoded, in base64: offset table, fragment items, delimiter
    // (PS3.5 Annex A.4).
    let pixels = EncapsulatedPixelData::new(
        vec![0],
        vec![vec![0xFF, 0xD8, 0xFF, 0xE0], vec![0, 0, 0xFF, 0xD9]],
    );
    let set = with_sop_common([
        bytes(tags::ROWS, Vr::Us, le(&[8_u16], u16::to_le_bytes)),
        bytes(tags::COLUMNS, Vr::Us, le(&[8_u16], u16::to_le_bytes)),
        DataElement::encapsulated_pixel_data(pixels),
    ]);
    let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("supported");
    let file = round_trip(set, jpeg, EncodeOptions::new());
    let text = Json::dataset(&file.dataset)
        .strict()
        .to_json()
        .expect("conformant");
    assert_golden("json_encapsulated", &text);
}

#[test]
fn sequences() {
    // Covers: REQ-OBJ-0013
    // Nested items, an empty item as {}, an empty sequence without a value, and a group length
    // left out; the same in either length form (PS3.5 §7.5).
    let image = dataset([
        text(
            tags::REFERENCED_SOP_CLASS_UID,
            Vr::Ui,
            uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
        ),
        text(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, "1.2.3.4.5.6.7"),
    ]);
    let series = dataset([
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![image]),
        text(tags::SERIES_INSTANCE_UID, Vr::Ui, "1.2.3.4.5"),
    ]);
    let set = with_sop_common([
        bytes(Tag::new(0x0008, 0x0000), Vr::Ul, 0_u32.to_le_bytes()),
        DataElement::sequence(
            tags::REFERENCED_SERIES_SEQUENCE,
            vec![series, Dataset::new()],
        ),
        DataElement::sequence(tags::REQUEST_ATTRIBUTES_SEQUENCE, Vec::new()),
    ]);
    let undefined = round_trip(
        set.clone(),
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new().with_sequence_length(SequenceLength::Undefined),
    );
    let text = Json::dataset(&undefined.dataset)
        .strict()
        .to_json()
        .expect("conformant");
    assert_golden("json_sequences", &text);
    assert_eq!(text, json(set), "the length form is not encoded");
}

#[test]
fn non_conformant_values_leniently() {
    // Covers: REQ-OBJ-0013
    // Each lenient mapping: a DS and an IS that are no numbers as strings (§F.2.3), NaN and an
    // infinity as strings; a CS with a byte outside its repertoire and a UL of six bytes, which
    // no `Value` carries, as UN with their value field as InlineBinary (§F.2.2, §F.2.7).
    // Strictly, the first in tag order fails.
    let set = with_sop_common([
        text(tags::SLICE_THICKNESS, Vr::Ds, "n/a\\1.5"),
        text(tags::INSTANCE_NUMBER, Vr::Is, "1.0"),
        bytes(
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            Vr::Fd,
            le(&[f64::NAN, f64::NEG_INFINITY], f64::to_le_bytes),
        ),
        bytes(tags::BODY_PART_EXAMINED, Vr::Cs, *b"F\xFCSS"),
        bytes(
            tags::SIMPLE_FRAME_LIST,
            Vr::Ul,
            *b"\x01\x00\x00\x00\x02\x00",
        ),
    ]);
    let file = round_trip(
        set,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    let text = Json::dataset(&file.dataset).to_json().expect("lenient");
    assert_golden("json_lenient", &text);
    assert!(matches!(
        Json::dataset(&file.dataset).strict().to_json(),
        Err(JsonError::Value {
            path,
            tag: tags::SIMPLE_FRAME_LIST,
            vr: Vr::Ul,
            reason: Reason::LengthNotMultiple { length: 6, size: 4 }
        }) if path.is_empty()
    ));
}

#[test]
fn the_json_is_the_same_in_every_transfer_syntax() {
    // Covers: REQ-OBJ-0013
    // The model is of the data set, not its encoding.
    let set = with_sop_common([
        text(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, "ISO_IR 100"),
        text(tags::PATIENT_NAME, Vr::Pn, "DOE^JOHN"),
        DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset([text(
                tags::REFERENCED_SOP_INSTANCE_UID,
                Vr::Ui,
                "1.2.3.4.5.6.7",
            )])],
        ),
        bytes(tags::ROWS, Vr::Us, le(&[512_u16], u16::to_le_bytes)),
        bytes(tags::PIXEL_SPACING, Vr::Ds, *b"0.5\\0.5"),
        bytes(
            tags::PIXEL_DATA,
            Vr::Ow,
            le(&[0x1234_u16, 0xABCD], u16::to_le_bytes),
        ),
    ]);
    let explicit = json(set.clone());
    for transfer_syntax in [
        TransferSyntax::ImplicitVrLittleEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ] {
        let file = round_trip(set.clone(), transfer_syntax, EncodeOptions::new());
        let text = Json::dataset(&file.dataset)
            .strict()
            .to_json()
            .expect("conformant");
        assert_eq!(text, explicit, "{transfer_syntax:?}");
    }
}
