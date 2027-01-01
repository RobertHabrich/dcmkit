//! Pixel Data at the top level of an encapsulated transfer syntax that is not in Encapsulated
//! Format, and Float or Double Float Pixel Data there (`V0210`; PS3.5 §A.4, §8.2), on data sets and
//! files built in memory, and what the library makes of an image.

use dcmkit::codecs::{CodecRegistry, JpegEncapsulator, Transcoder};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{ByteOrder, ENCAPSULATED, TransferSyntax};
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, DicomFile,
    EncapsulatedPixelData, FileMeta, Value,
};
use dcmkit::parser::{WriteOptions, read_file, write_file};
use dcmkit::validate::{Finding, Rule, Severity, ValidateOptions, validate_file, validate_with};

/// The V0210 findings of validating `dataset` as read in the transfer syntax of `uid`, if any.
fn form_in(dataset: &Dataset<'_>, uid: Option<&str>) -> Vec<Finding> {
    let options = match uid {
        Some(uid) => {
            ValidateOptions::new().with_transfer_syntax(TransferSyntax::from_uid(uid).unwrap())
        }
        None => ValidateOptions::new(),
    };
    validate_with(dataset, &options)
        .findings
        .into_iter()
        .filter(|finding| finding.rule == Rule::PixelDataNotEncapsulated)
        .collect()
}

/// The V0210 findings of `dataset` as read in JPEG Lossless, an encapsulated transfer syntax.
fn form(dataset: &Dataset<'_>) -> Vec<Finding> {
    form_in(dataset, Some(uids::JPEG_LOSSLESS_SV1))
}

/// A data set of `elements`.
fn dataset(elements: Vec<DataElement<'static>>) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    for element in elements {
        dataset.insert(element);
    }
    dataset
}

/// Pixel Data of `vr` holding `value`.
fn pixel_data(vr: Vr, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tags::PIXEL_DATA, vr, value.to_vec())
}

/// A value of Pixel Data written as a sequence of items of a defined length: an item tag, a length
/// of 4 and four bytes (PS3.5 §7.5, Table A.4-1).
fn items() -> Vec<u8> {
    [
        &[0xFE, 0xFF, 0x00, 0xE0][..],
        &4u32.to_le_bytes(),
        &[1, 2, 3, 4],
    ]
    .concat()
}

/// Pixel Data in Encapsulated Format.
fn fragments() -> DataElement<'static> {
    DataElement::encapsulated_pixel_data(EncapsulatedPixelData::new(vec![0], vec![vec![0; 4]]))
}

#[test]
fn the_rule_is_an_error_with_its_clause() {
    // Covers: REQ-VAL-0010
    assert_eq!(Rule::PixelDataNotEncapsulated.to_string(), "V0210");
    assert_eq!(Rule::from_number(210), Some(Rule::PixelDataNotEncapsulated));
    assert_eq!(Rule::PixelDataNotEncapsulated.severity(), Severity::Error);
    assert_eq!(Rule::PixelDataNotEncapsulated.clause(), "PS3.5 §A.4, §8.2");
}

#[test]
fn native_pixel_data_is_reported_once_with_its_length() {
    // Covers: REQ-VAL-0010
    let found = form(&dataset(vec![pixel_data(Vr::Ob, &[0; 8])]));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].severity, Severity::Error);
    assert_eq!(found[0].path.to_string(), "(7FE0,0010)");
    assert_eq!(
        found[0].message,
        "Pixel Data (7FE0,0010) is native, a value of 8 bytes, in an encapsulated transfer \
         syntax; at the top level it shall be in Encapsulated Format (PS3.5 §A.4)"
    );
}

#[test]
fn a_defined_length_sequence_of_items_is_named_as_such() {
    // Covers: REQ-VAL-0010
    let found = form(&dataset(vec![pixel_data(Vr::Ob, &items())]));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0].message,
        "Pixel Data (7FE0,0010) is a sequence of items of defined length (12 bytes) in an \
         encapsulated transfer syntax; at the top level it shall be in Encapsulated Format, of \
         undefined length (PS3.5 §A.4)"
    );
}

#[test]
fn float_and_double_float_pixel_data_are_reported() {
    // Covers: REQ-VAL-0010
    for (tag, name) in [
        (tags::FLOAT_PIXEL_DATA, "Float Pixel Data (7FE0,0008)"),
        (
            tags::DOUBLE_FLOAT_PIXEL_DATA,
            "Double Float Pixel Data (7FE0,0009)",
        ),
    ] {
        let vr = if tag == tags::FLOAT_PIXEL_DATA {
            Vr::Of
        } else {
            Vr::Od
        };
        let found = form(&dataset(vec![DataElement::bytes(tag, vr, vec![0; 8])]));
        assert_eq!(found.len(), 1, "{name}: {found:#?}");
        assert_eq!(found[0].path.to_string(), tag.to_string());
        assert_eq!(
            found[0].message,
            format!(
                "{name} is in a data set of an encapsulated transfer syntax, which shall not be \
                 used where Float Pixel Data or Double Float Pixel Data is present (PS3.5 §A.4, \
                 §8.2)"
            )
        );
        // Under a native one they are what the standard says.
        for uid in [
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
        ] {
            let native = dataset(vec![DataElement::bytes(tag, vr, vec![0; 8])]);
            assert!(form_in(&native, Some(uid)).is_empty(), "{uid}");
        }
    }
    // Each element is one finding, Pixel Data beside them its own.
    let all = dataset(vec![
        pixel_data(Vr::Ob, &[0; 8]),
        DataElement::bytes(tags::FLOAT_PIXEL_DATA, Vr::Of, vec![0; 8]),
        DataElement::bytes(tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od, vec![0; 8]),
    ]);
    assert_eq!(form(&all).len(), 3);
}

#[test]
fn pixel_data_in_fragments_is_not_reported() {
    // Covers: REQ-VAL-0010
    assert!(form(&dataset(vec![fragments()])).is_empty());
}

#[test]
fn encapsulated_uncompressed_is_encapsulated_and_deflated_is_not() {
    // Covers: REQ-VAL-0010
    let native = dataset(vec![pixel_data(Vr::Ob, &[0; 8])]);
    for uid in [
        uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
        uids::JPEG_BASELINE8_BIT,
        uids::RLE_LOSSLESS,
        uids::JPEG2000,
    ] {
        assert_eq!(form_in(&native, Some(uid)).len(), 1, "{uid}");
    }
    for uid in [
        uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        assert!(form_in(&native, Some(uid)).is_empty(), "{uid}");
    }
}

#[test]
fn nothing_is_reported_without_a_known_transfer_syntax() {
    // Covers: REQ-VAL-0010
    let native = dataset(vec![pixel_data(Vr::Ob, &[0; 8])]);
    assert!(form_in(&native, None).is_empty());
    let float = dataset(vec![DataElement::bytes(
        tags::FLOAT_PIXEL_DATA,
        Vr::Of,
        vec![0; 8],
    )]);
    assert!(form_in(&float, None).is_empty());
}

#[test]
fn pixel_data_in_an_item_may_be_native() {
    // Covers: REQ-VAL-0010
    // PS3.5 §A.4: the top-level Data Set only; an icon is native.
    let mut icon = Dataset::new();
    icon.insert(pixel_data(Vr::Ob, &[0; 8]));
    icon.insert(DataElement::bytes(
        tags::FLOAT_PIXEL_DATA,
        Vr::Of,
        vec![0; 8],
    ));
    let mut top = Dataset::new();
    top.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    top.insert(fragments());
    assert!(form(&top).is_empty());
}

#[test]
fn a_value_without_bytes_and_a_value_left_unread_are_reported_by_what_is_known() {
    // Covers: REQ-VAL-0010
    // No bytes: not Encapsulated Format either.
    let no_bytes = |found: Vec<Finding>| {
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(found[0].message.contains("has no bytes"), "{found:#?}");
    };
    no_bytes(form(&dataset(vec![pixel_data(Vr::Ob, &[])])));
    let deferred = |length: u32| {
        let range = ByteRange { offset: 0, length };
        let value = DeferredValue::new(range, ByteOrder::LittleEndian);
        DataElement::new(tags::PIXEL_DATA, Vr::Ob, Value::Deferred(value))
    };
    // Left unread with no length: no bytes.
    no_bytes(form(&dataset(vec![deferred(0)])));
    // Left unread with a length: not Encapsulated Format, which has an undefined length.
    let found = form(&dataset(vec![deferred(8)]));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(
        found[0]
            .message
            .contains("is not in Encapsulated Format, a value of 8 bytes")
    );
    // Unread Float and Double Float Pixel Data are there all the same.
    for tag in [tags::FLOAT_PIXEL_DATA, tags::DOUBLE_FLOAT_PIXEL_DATA] {
        let range = ByteRange {
            offset: 0,
            length: 8,
        };
        let value = DeferredValue::new(range, ByteOrder::LittleEndian);
        let unread = DataElement::new(tag, Vr::Of, Value::Deferred(value));
        assert_eq!(form(&dataset(vec![unread])).len(), 1, "{tag}");
    }
    // Unread fragments (an undefined length) are Encapsulated Format.
    let mut fragments = Dataset::new();
    fragments.insert(DataElement::new(
        tags::PIXEL_DATA,
        Vr::Ob,
        Value::DeferredEncapsulated(DeferredPixelData::new(
            ByteRange::default(),
            vec![ByteRange {
                offset: 8,
                length: 8,
            }],
        )),
    ));
    assert!(form(&fragments).is_empty());
    // Pixel Data absent, as where the reading stopped before it: nothing.
    let header = dataset(vec![DataElement::bytes(
        tags::BITS_ALLOCATED,
        Vr::Us,
        vec![8, 0],
    )]);
    let options = ValidateOptions::new()
        .with_transfer_syntax(TransferSyntax::from_uid(uids::JPEG_LOSSLESS_SV1).unwrap())
        .with_stopped_before(tags::PIXEL_DATA);
    assert!(
        validate_with(&header, &options)
            .findings
            .iter()
            .all(|finding| finding.rule != Rule::PixelDataNotEncapsulated)
    );
}

#[test]
fn one_element_is_one_finding_beside_the_vr_rules() {
    // Covers: REQ-VAL-0010
    // OW native Pixel Data under an encapsulated syntax: its VR (V0208) and its form (V0210) are
    // two faults, each reported once.
    let set = dataset(vec![pixel_data(Vr::Ow, &[0; 8])]);
    let options = ValidateOptions::new()
        .with_transfer_syntax(TransferSyntax::from_uid(uids::JPEG_LOSSLESS_SV1).unwrap());
    let report = validate_with(&set, &options);
    let count = |rule| {
        report
            .findings
            .iter()
            .filter(|finding| finding.rule == rule)
            .count()
    };
    assert_eq!(count(Rule::VrNotSelected), 1);
    assert_eq!(count(Rule::PixelDataNotEncapsulated), 1);
    // OB native: only the form.
    let report = validate_with(&dataset(vec![pixel_data(Vr::Ob, &[0; 8])]), &options);
    assert!(
        report
            .findings
            .iter()
            .all(|f| f.rule != Rule::VrNotSelected)
    );
}

#[test]
fn validate_file_takes_the_transfer_syntax_from_the_meta() {
    // Covers: REQ-VAL-0010
    let file = |uid: &str| {
        let mut meta = Dataset::new();
        meta.set_str(tags::TRANSFER_SYNTAX_UID, uid)
            .expect("a UID is a valid UI value");
        DicomFile::new(
            FileMeta::new(meta),
            dataset(vec![pixel_data(Vr::Ob, &[0; 8])]),
        )
    };
    let count = |file: &DicomFile<'_>| {
        validate_file(file)
            .findings
            .iter()
            .filter(|finding| finding.rule == Rule::PixelDataNotEncapsulated)
            .count()
    };
    assert_eq!(count(&file(uids::JPEG_LOSSLESS_SV1)), 1);
    assert_eq!(count(&file(uids::EXPLICIT_VR_LITTLE_ENDIAN)), 0);
}

/// A native image of 8 bits, gray or color.
fn image(sop_class: &str, samples: u16) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_str(tags::SOP_CLASS_UID, sop_class).unwrap();
    set.set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")
        .unwrap();
    set.set_str(
        tags::PHOTOMETRIC_INTERPRETATION,
        if samples == 1 { "MONOCHROME2" } else { "RGB" },
    )
    .unwrap();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples),
        (tags::ROWS, 16),
        (tags::COLUMNS, 16),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    if samples > 1 {
        set.set_u16s(tags::PLANAR_CONFIGURATION, &[0]).unwrap();
    }
    let pixels = (0..16 * 16 * usize::from(samples))
        .map(|index| u8::try_from(index % 251).unwrap())
        .collect::<Vec<_>>();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, pixels));
    set
}

/// The V0210 findings of the file `bytes` is, as text.
fn findings(bytes: &[u8]) -> Vec<String> {
    let file = read_file(bytes).expect("reads");
    validate_file(&file)
        .findings
        .iter()
        .filter(|finding| finding.rule == Rule::PixelDataNotEncapsulated)
        .map(Finding::to_string)
        .collect()
}

#[test]
fn what_the_library_encapsulates_is_in_encapsulated_format() {
    // Covers: REQ-VAL-0010
    let registry = CodecRegistry::new();
    let targets: Vec<TransferSyntax> = [
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
        uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
    ]
    .into_iter()
    .chain(
        ENCAPSULATED
            .iter()
            .copied()
            .filter(|uid| registry.is_lossy(uid).is_some()),
    )
    .map(|uid| TransferSyntax::from_uid(uid).unwrap())
    .collect();
    assert!(targets.len() > 4, "{targets:?}");
    let mut checked_encapsulated = 0;
    for samples in [1, 3] {
        let file = DicomFile::new(
            FileMeta::default(),
            image(uids::SECONDARY_CAPTURE_IMAGE_STORAGE, samples),
        );
        let native = write_file(
            &file,
            TransferSyntax::ExplicitVrLittleEndian,
            WriteOptions::new(),
        )
        .unwrap()
        .bytes;
        assert!(findings(&native).is_empty());
        for &target in &targets {
            let source = read_file(&native).unwrap();
            let transcoder = Transcoder::default().with_lossy(true);
            let Ok(once) = transcoder.transcode(&source, target) else {
                continue;
            };
            checked_encapsulated += usize::from(target.is_encapsulated());
            assert_eq!(findings(&once.bytes), [""; 0], "{target:?} {samples}");
            // A JPEG file encapsulated by the library.
            if target.is_encapsulated() && target.uid() == uids::JPEG_LOSSLESS_SV1 {
                let file = read_file(&once.bytes).unwrap();
                let mut jpeg = file
                    .dataset
                    .get(tags::PIXEL_DATA)
                    .unwrap()
                    .encapsulated()
                    .unwrap()
                    .fragments
                    .concat();
                while jpeg.last() == Some(&0) {
                    jpeg.pop();
                }
                let made = JpegEncapsulator::new().encapsulate(&jpeg).unwrap();
                let bytes = write_file(&made.file, target, WriteOptions::new())
                    .unwrap()
                    .bytes;
                assert_eq!(findings(&bytes), [""; 0], "encapsulated JPEG {samples}");
            }
        }
    }
    assert!(checked_encapsulated >= 6, "{checked_encapsulated}");
}

#[test]
fn only_pixel_data_and_its_float_forms_are_looked_at() {
    // Covers: REQ-VAL-0010
    let other = Tag::new(0x7FE0, 0x0011);
    let set = dataset(vec![DataElement::bytes(other, Vr::Ob, vec![0; 8])]);
    assert!(form(&set).is_empty());
}
