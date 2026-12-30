//! JPEG files as DICOM instances (REQ-CODEC-0013). The files are from the encoders for these tests,
//! which are apart from the library.

use std::borrow::Cow;

use dcmkit::codecs::{
    CodecRegistry, Contradiction, EncapsulateJpegError, EncapsulateJpegIssue, EncapsulatedJpeg,
    ImageFrames, JpegDecoder, JpegEncapsulator, JpegError, JpegMetadata, PhotometricInterpretation,
};
use dcmkit::core::{Tag, UidGenerator, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::ByteOrder;
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredValue, DicomFile, EncapsulatedPixelData,
    SpecificCharacterSet, Value, ValueError,
};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_from, write_file};
use dcmkit::validate::{Severity, validate_file};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::jpeg::{decode_as, image};
use super::jpeg_dct_encoder::{image as waves, seeds as dct_seeds};
use super::jpeg_encoder::{Encoder, seeds, segment};

const FULL: [(usize, usize); 3] = [(1, 1); 3];
const S422: [(usize, usize); 3] = [(2, 1), (1, 1), (1, 1)];
const S420: [(usize, usize); 3] = [(2, 2), (1, 1), (1, 1)];

const SV1: &str = uids::JPEG_LOSSLESS_SV1;

const JFIF: &[u8] = b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0";
const ADOBE_RGB: &[u8] = b"Adobe\0\x64\0\0\0\0\0";
const ADOBE_YCC: &[u8] = b"Adobe\0\x64\0\0\0\0\x01";

fn jfif() -> Vec<u8> {
    segment(0xE0, JFIF)
}

/// `stream` with `segments` after SOI.
fn with(stream: &[u8], segments: &[Vec<u8>]) -> Vec<u8> {
    [&stream[..2], &segments.concat(), &stream[2..]].concat()
}

fn gray() -> Vec<u8> {
    waves(8, (18, 11), &[(1, 1)]).encode()
}

fn color(sampling: &[(usize, usize)]) -> Vec<u8> {
    waves(8, (21, 18), sampling).encode()
}

fn lossless(precision: u32, components: usize, selection_value: usize) -> Vec<u8> {
    let plane = |factor: usize| {
        let samples = (0..24).map(|at| at * at * (2 * factor + 3) % (1 << precision));
        samples
            .map(|sample| u16::try_from(sample).unwrap())
            .collect()
    };
    let planes = (0..components).map(plane).collect();
    Encoder {
        selection_value,
        ..Encoder::new(precision, 6, 4, planes)
    }
    .encode()
}

fn made(jpeg: &[u8]) -> EncapsulatedJpeg<'_> {
    JpegEncapsulator::new().encapsulate(jpeg).unwrap()
}

fn made_with<'a>(jpeg: &'a [u8], attributes: Dataset<'a>) -> EncapsulatedJpeg<'a> {
    let encapsulator = JpegEncapsulator::new().with_attributes(attributes);
    encapsulator.encapsulate(jpeg).unwrap()
}

fn refused(jpeg: &[u8]) -> JpegError {
    match JpegEncapsulator::new().encapsulate(jpeg) {
        Err(EncapsulateJpegError::Jpeg(error)) => error,
        other => panic!("{other:?}"),
    }
}

/// The attribute that `attributes` contradict the file with.
fn contradicted(jpeg: &[u8], attributes: Dataset<'_>) -> Tag {
    match JpegEncapsulator::new()
        .with_attributes(attributes)
        .encapsulate(jpeg)
    {
        Err(EncapsulateJpegError::Contradicts { tag, .. }) => tag,
        other => panic!("{other:?}"),
    }
}

fn text(set: &Dataset<'_>, tag: Tag) -> String {
    let element = set.get(tag).unwrap_or_else(|| panic!("{tag}"));
    element.strings_in(set.character_set()).unwrap().join("\\")
}

fn number(set: &Dataset<'_>, tag: Tag) -> u16 {
    set.get(tag).unwrap().as_u16s().unwrap()[0]
}

fn texts(values: &[(Tag, &str)]) -> Dataset<'static> {
    let mut set = Dataset::new();
    for (tag, value) in values {
        set.set_strs(*tag, &value.split('\\').collect::<Vec<_>>())
            .unwrap();
    }
    set
}

fn numbers(values: &[(Tag, u16)]) -> Dataset<'static> {
    let mut set = Dataset::new();
    for (tag, value) in values {
        set.set_u16s(*tag, &[*value]).unwrap();
    }
    set
}

fn fragment<'f>(file: &'f DicomFile<'_>) -> &'f [u8] {
    let data = file
        .dataset
        .get(tags::PIXEL_DATA)
        .unwrap()
        .encapsulated()
        .unwrap();
    assert_eq!(
        (data.offset_table.as_slice(), data.fragments.len()),
        (&[0][..], 1)
    );
    &data.fragments[0]
}

/// The file written and read, after checking that the validator finds no error before and after.
fn round_trip(file: &DicomFile<'_>) -> DicomFile<'static> {
    let syntax = file.meta.transfer_syntax().unwrap();
    let written = write_file(file, syntax, WriteOptions::new()).unwrap();
    assert_eq!(written.warnings, []);
    let read = read_file(&written.bytes).unwrap().into_owned();
    for file in [file, &read] {
        // Which takes minutes.
        if cfg!(miri) {
            break;
        }
        let report = validate_file(file);
        let errors = report.findings.iter();
        let errors = errors.filter(|finding| finding.severity == Severity::Error);
        let errors: Vec<String> = errors.map(ToString::to_string).collect();
        assert_eq!(errors, <[&str; 0]>::default());
    }
    read
}

/// The frame of `file`, and what decoding it reports.
fn frame(file: &DicomFile<'_>) -> (Vec<u8>, Vec<Contradiction>) {
    let codecs = CodecRegistry::new();
    let uid = file.meta.transfer_syntax_uid().unwrap();
    let frames = ImageFrames::of(&file.dataset, uid, &codecs).unwrap();
    assert_eq!(frames.len(), 1);
    let frame = frames.get(0).unwrap();
    (frame.data().to_vec(), frame.contradictions().to_vec())
}

/// The kinds of image that can be encapsulated: the file, its transfer syntax and Photometric
/// Interpretation, its samples per pixel, bits allocated and bits stored, and its size.
type Expected = (&'static str, &'static str, [u16; 3], (u16, u16));

fn kinds() -> Vec<(&'static str, Vec<u8>, Expected)> {
    const BASELINE: &str = uids::JPEG_BASELINE8_BIT;
    const EXTENDED: &str = uids::JPEG_EXTENDED12_BIT;
    const GRAY: &str = "MONOCHROME2";
    let extended_8 = {
        let mut encoder = waves(8, (18, 11), &[(1, 1)]);
        encoder.baseline = false;
        encoder.encode()
    };
    let small = (4, 6);
    vec![
        ("gray", gray(), (BASELINE, GRAY, [1, 8, 8], (11, 18))),
        (
            "4:4:4",
            with(&color(&FULL), &[jfif()]),
            (BASELINE, "YBR_FULL_422", [3, 8, 8], (18, 21)),
        ),
        (
            "4:2:2",
            with(&color(&S422), &[jfif()]),
            (BASELINE, "YBR_FULL_422", [3, 8, 8], (18, 21)),
        ),
        (
            "4:2:0",
            with(&color(&S420), &[jfif()]),
            (BASELINE, "YBR_FULL_422", [3, 8, 8], (18, 21)),
        ),
        (
            "RGB",
            with(&color(&FULL), &[segment(0xEE, ADOBE_RGB)]),
            (BASELINE, "RGB", [3, 8, 8], (18, 21)),
        ),
        (
            "extended 8",
            extended_8,
            (EXTENDED, GRAY, [1, 8, 8], (11, 18)),
        ),
        (
            "extended 12",
            waves(12, (18, 11), &[(1, 1)]).encode(),
            (EXTENDED, GRAY, [1, 16, 12], (11, 18)),
        ),
        ("SV1 8", lossless(8, 1, 1), (SV1, GRAY, [1, 8, 8], small)),
        ("SV1 5", lossless(5, 1, 1), (SV1, GRAY, [1, 8, 5], small)),
        (
            "SV1 16",
            lossless(16, 1, 1),
            (SV1, GRAY, [1, 16, 16], small),
        ),
        (
            "SV1 color",
            lossless(8, 3, 1),
            (SV1, "RGB", [3, 8, 8], small),
        ),
        (
            "SV6 12",
            lossless(12, 1, 6),
            (uids::JPEG_LOSSLESS, GRAY, [1, 16, 12], small),
        ),
        (
            "SV4 color",
            lossless(8, 3, 4),
            (uids::JPEG_LOSSLESS, "RGB", [3, 8, 8], small),
        ),
    ]
}

/// Patient and study, beside much that is not to be taken.
fn other_image() -> Dataset<'static> {
    let mut set = texts(&[
        (tags::SPECIFIC_CHARACTER_SET, "ISO_IR 100"),
        (tags::IMAGE_TYPE, "ORIGINAL\\PRIMARY"),
        (tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE),
        (tags::SOP_INSTANCE_UID, "1.2.3.1"),
        (tags::STUDY_DATE, "20260102"),
        (tags::SERIES_DATE, "20260103"),
        (tags::CONTENT_DATE, "20260104"),
        (tags::STUDY_TIME, "1201"),
        (tags::ACCESSION_NUMBER, "A1"),
        (tags::MODALITY, "CT"),
        (tags::MANUFACTURER, "ACME"),
        (tags::INSTITUTION_NAME, "Clinic"),
        (tags::REFERRING_PHYSICIAN_NAME, "Doe^Jane"),
        (tags::STUDY_DESCRIPTION, "Thorax"),
        (tags::SERIES_DESCRIPTION, "Axial"),
        (tags::PATIENT_NAME, "Müller^Hans"),
        (tags::PATIENT_ID, "4711"),
        (tags::PATIENT_BIRTH_DATE, "19700102"),
        (tags::PATIENT_SEX, "M"),
        (tags::PATIENT_WEIGHT, "80"),
        (tags::KVP, "120"),
        (tags::STUDY_INSTANCE_UID, "1.2.3.2"),
        (tags::SERIES_INSTANCE_UID, "1.2.3.3"),
        (tags::STUDY_ID, "S1"),
        (tags::TIMEZONE_OFFSET_FROM_UTC, "+0100"),
        // Of that instance, not of the patient.
        (tags::PATIENT_IDENTITY_REMOVED, "YES"),
        (tags::DEIDENTIFICATION_METHOD, "by hand"),
        (tags::SERIES_NUMBER, "7"),
        (tags::INSTANCE_NUMBER, "8"),
        (tags::FRAME_OF_REFERENCE_UID, "1.2.3.4"),
        (tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME1"),
        (tags::PIXEL_SPACING, "0.5\\0.5"),
        (tags::CLINICAL_TRIAL_SPONSOR_NAME, "Sponsor"),
        (tags::CLINICAL_TRIAL_PROTOCOL_ID, "P1"),
        (tags::CLINICAL_TRIAL_PROTOCOL_NAME, "Protocol"),
        (tags::CLINICAL_TRIAL_SITE_ID, "C1"),
        (tags::CLINICAL_TRIAL_SITE_NAME, "Site"),
        (tags::CLINICAL_TRIAL_SUBJECT_ID, "T1"),
        (tags::CLINICAL_TRIAL_TIME_POINT_ID, "T2"),
    ]);
    for (tag, value) in [
        (tags::ROWS, 512),
        (tags::COLUMNS, 512),
        (tags::SAMPLES_PER_PIXEL, 3),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    let private = [
        (Tag::new(0x0011, 0x0010), &b"ACME"[..]),
        (Tag::new(0x0011, 0x1001), b"secret"),
        // Of the group of the patient, and unknown to the dictionary.
        (Tag::new(0x0010, 0x7777), b"unknown"),
    ];
    let mut study = texts(&[
        (tags::REFERENCED_SOP_CLASS_UID, "1.2.3"),
        (tags::REFERENCED_SOP_INSTANCE_UID, "1.2.4"),
        (tags::SERIES_DESCRIPTION, "in an item"),
    ]);
    for (tag, value) in private {
        for set in [&mut set, &mut study] {
            set.insert(DataElement::bytes(tag, Vr::Lo, value));
        }
    }
    set.push_item(tags::REFERENCED_STUDY_SEQUENCE, study)
        .unwrap();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 8]));
    set
}

/// The acceptance: every kind without an attribute, with some, and with patient and study of another
/// image. The frame has the samples of the file.
// Covers: REQ-CODEC-0013
#[test]
fn every_kind_is_an_instance_that_validates_and_decodes() {
    let other = other_image();
    let given = texts(&[(tags::PATIENT_ID, "9"), (tags::MODALITY, "XC")]);
    for (name, jpeg, (uid, term, [samples, allocated, stored], size)) in kinds() {
        let plain = JpegEncapsulator::new();
        let encapsulators = [
            plain.clone(),
            plain.clone().with_attributes(given.clone()),
            plain.with_patient_and_study_of(&other),
        ];
        let count = if cfg!(miri) { 1 } else { encapsulators.len() };
        for encapsulator in encapsulators.into_iter().skip(3 - count) {
            let made = encapsulator.encapsulate(&jpeg).unwrap();
            assert_eq!(fragment(&made.file), jpeg, "{name}");
            assert_eq!(made.file.meta.transfer_syntax_uid(), Some(uid), "{name}");
            let read = round_trip(&made.file);
            for file in [&made.file, &read] {
                let set = &file.dataset;
                assert_eq!(text(set, tags::PHOTOMETRIC_INTERPRETATION), term, "{name}");
                assert_eq!(
                    text(set, tags::SOP_CLASS_UID),
                    uids::SECONDARY_CAPTURE_IMAGE_STORAGE
                );
                assert_eq!(text(set, tags::CONVERSION_TYPE), "WSD");
                for (tag, expected) in [
                    (tags::SAMPLES_PER_PIXEL, samples),
                    (tags::ROWS, size.0),
                    (tags::COLUMNS, size.1),
                    (tags::BITS_ALLOCATED, allocated),
                    (tags::BITS_STORED, stored),
                    (tags::HIGH_BIT, stored - 1),
                    (tags::PIXEL_REPRESENTATION, 0),
                ] {
                    assert_eq!(number(set, tag), expected, "{name}: {tag}");
                }
                let planar = set.get(tags::PLANAR_CONFIGURATION).is_some();
                assert_eq!(planar, samples == 3, "{name}");

                let mut by_hand = image(samples, size, allocated, stored);
                let native = if term == "YBR_FULL_422" {
                    "YBR_FULL"
                } else {
                    term
                };
                by_hand
                    .set_str(tags::PHOTOMETRIC_INTERPRETATION, native)
                    .unwrap();
                let (expected, _, found) =
                    decode_as(uid, JpegDecoder::new(), &by_hand, &jpeg).unwrap();
                assert_eq!(found, [], "{name}");
                let (data, found) = frame(file);
                assert_eq!(data, expected, "{name}");
                // The label that the standard has for it is that of another subsampling.
                let label = Contradiction::PhotometricInterpretation {
                    declared: PhotometricInterpretation::YbrFull422,
                    codestream: PhotometricInterpretation::YbrFull,
                };
                let expected = if name == "4:4:4" { vec![label] } else { vec![] };
                assert_eq!(found, expected, "{name}");
            }
        }
    }
}

/// By hand: the samples of a lossless image are those that were compressed.
// Covers: REQ-CODEC-0013
#[test]
fn the_samples_are_those_that_were_compressed() {
    let samples = [1000_u16, 0, 4095, 17];
    let jpeg = Encoder::new(12, 2, 2, vec![samples.to_vec()]).encode();
    let read = round_trip(&made(&jpeg).file);
    let bytes: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    assert_eq!(frame(&read), (bytes, vec![]));
}

// Covers: REQ-CODEC-0013
#[test]
fn the_uids_are_new_and_under_the_root_asked_for() {
    let jpeg = gray();
    let uids = |file: &EncapsulatedJpeg<'_>| {
        [
            tags::SOP_INSTANCE_UID,
            tags::STUDY_INSTANCE_UID,
            tags::SERIES_INSTANCE_UID,
        ]
        .map(|tag| text(&file.file.dataset, tag))
    };
    let encapsulator = JpegEncapsulator::new();
    let mut all = [
        uids(&encapsulator.encapsulate(&jpeg).unwrap()),
        uids(&encapsulator.encapsulate(&jpeg).unwrap()),
    ]
    .concat();
    assert!(all.iter().all(|uid| uid.starts_with("2.25.")));
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 6);

    let generator = UidGenerator::new("1.2.3.4").unwrap();
    let made = JpegEncapsulator::new()
        .with_uid_generator(generator)
        .with_attributes(texts(&[
            (tags::STUDY_INSTANCE_UID, "1.2.9"),
            (tags::SERIES_INSTANCE_UID, ""),
        ]))
        .encapsulate(&jpeg)
        .unwrap();
    let [instance, study, series] = uids(&made);
    assert!(instance.starts_with("1.2.3.4.") && series.starts_with("1.2.3.4."));
    assert_eq!(study, "1.2.9");
    assert_eq!(made.issues, []);
}

/// The list is written by hand, so that it does not come from the tables that the library goes by.
// Covers: REQ-CODEC-0013
#[test]
fn of_another_image_only_patient_and_study_are_taken() {
    let other = other_image();
    let jpeg = gray();
    let made = JpegEncapsulator::new()
        .with_patient_and_study_of(&other)
        .encapsulate(&jpeg)
        .unwrap();
    assert_eq!(made.issues, []);
    let set = &made.file.dataset;
    let taken = [
        tags::SPECIFIC_CHARACTER_SET,
        tags::STUDY_DATE,
        tags::STUDY_TIME,
        tags::ACCESSION_NUMBER,
        tags::REFERRING_PHYSICIAN_NAME,
        tags::STUDY_DESCRIPTION,
        tags::PATIENT_NAME,
        tags::PATIENT_ID,
        tags::PATIENT_BIRTH_DATE,
        tags::PATIENT_SEX,
        tags::PATIENT_WEIGHT,
        tags::CLINICAL_TRIAL_SPONSOR_NAME,
        tags::CLINICAL_TRIAL_PROTOCOL_ID,
        tags::CLINICAL_TRIAL_PROTOCOL_NAME,
        tags::CLINICAL_TRIAL_SITE_ID,
        tags::CLINICAL_TRIAL_SITE_NAME,
        tags::CLINICAL_TRIAL_SUBJECT_ID,
        tags::CLINICAL_TRIAL_TIME_POINT_ID,
        tags::STUDY_INSTANCE_UID,
        tags::STUDY_ID,
        tags::TIMEZONE_OFFSET_FROM_UTC,
    ];
    for tag in taken {
        assert_eq!(set.get(tag), other.get(tag), "{tag}");
    }
    let own = [
        tags::SOP_CLASS_UID,
        tags::SOP_INSTANCE_UID,
        tags::CONVERSION_TYPE,
        tags::SERIES_INSTANCE_UID,
        tags::SERIES_NUMBER,
        tags::INSTANCE_NUMBER,
        tags::PATIENT_ORIENTATION,
        tags::SAMPLES_PER_PIXEL,
        tags::PHOTOMETRIC_INTERPRETATION,
        tags::ROWS,
        tags::COLUMNS,
        tags::BITS_ALLOCATED,
        tags::BITS_STORED,
        tags::HIGH_BIT,
        tags::PIXEL_REPRESENTATION,
        tags::LOSSY_IMAGE_COMPRESSION,
        tags::LOSSY_IMAGE_COMPRESSION_RATIO,
        tags::LOSSY_IMAGE_COMPRESSION_METHOD,
        tags::PIXEL_DATA,
    ];
    let mut expected = [&taken[..], &own, &[tags::REFERENCED_STUDY_SEQUENCE]].concat();
    expected.sort();
    let there: Vec<Tag> = set.iter().map(|element| element.tag).collect();
    assert_eq!(there, expected);
    for tag in own {
        assert_ne!(set.get(tag), other.get(tag), "{tag}");
    }
    let item = set.item(tags::REFERENCED_STUDY_SEQUENCE, 0).unwrap();
    let there: Vec<Tag> = item.iter().map(|element| element.tag).collect();
    let study = [
        tags::REFERENCED_SOP_CLASS_UID,
        tags::REFERENCED_SOP_INSTANCE_UID,
    ];
    assert_eq!(there, study);
}

/// The attributes given win, and an empty UID is none.
// Covers: REQ-CODEC-0013
#[test]
fn what_is_given_wins_over_the_other_image() {
    let other = other_image();
    let jpeg = gray();
    let given = texts(&[
        (tags::PATIENT_NAME, ""),
        (tags::PATIENT_ID, "4711"),
        (tags::PATIENT_WEIGHT, "81"),
        (tags::STUDY_INSTANCE_UID, ""),
    ]);
    let encapsulator = JpegEncapsulator::new().with_patient_and_study_of(&other);
    let made = encapsulator
        .with_attributes(given)
        .encapsulate(&jpeg)
        .unwrap();
    let set = &made.file.dataset;
    assert_eq!(text(set, tags::PATIENT_NAME), "");
    assert_eq!(text(set, tags::PATIENT_ID), "4711");
    assert_eq!(text(set, tags::PATIENT_WEIGHT), "81");
    assert_eq!(text(set, tags::PATIENT_SEX), "M");
    assert_eq!(text(set, tags::STUDY_INSTANCE_UID), "1.2.3.2");

    let mut without = other_image();
    without.remove(tags::STUDY_INSTANCE_UID);
    let encapsulator = JpegEncapsulator::new().with_patient_and_study_of(&without);
    let made = encapsulator.encapsulate(&jpeg).unwrap();
    assert_eq!(made.issues, [EncapsulateJpegIssue::NewStudy]);
    round_trip(&made.file);
}

/// What the instance has of `tag` with the data set `source` and the attributes `given`, or the tag that
/// they have different values of.
fn common(source: &Dataset<'_>, given: Dataset<'_>, tag: Tag) -> Result<String, Tag> {
    let jpeg = gray();
    let encapsulator = JpegEncapsulator::new().with_patient_and_study_of(source);
    match encapsulator.with_attributes(given).encapsulate(&jpeg) {
        Ok(made) => Ok(text(&round_trip(&made.file).dataset, tag)),
        Err(EncapsulateJpegError::SourcesDiffer { tag }) => Err(tag),
        other => panic!("{other:?}"),
    }
}

// Covers: REQ-CODEC-0013
#[test]
fn two_patients_or_studies_are_not_mixed() {
    let study = tags::STUDY_INSTANCE_UID;
    for (tag, one, other) in [
        (tags::PATIENT_ID, "4711", "4712"),
        (tags::ISSUER_OF_PATIENT_ID, "Clinic A", "Clinic B"),
        (study, "1.2.3.2", "1.2.3.20"),
        (tags::TIMEZONE_OFFSET_FROM_UTC, "+0100", "+0200"),
        // PS3.3 does not permit the first one, and it is not said to be the same.
        (tags::TIMEZONE_OFFSET_FROM_UTC, "-0000", "+0000"),
    ] {
        for (source, given) in [(one, other), (other, one)] {
            let source = texts(&[(tag, source)]);
            assert_eq!(common(&source, texts(&[(tag, given)]), tag), Err(tag));
        }
    }
    // The same identifier from two issuers is that of two patients.
    let (id, issuer) = (tags::PATIENT_ID, tags::ISSUER_OF_PATIENT_ID);
    let of = |by: &str| texts(&[(id, "4711"), (issuer, by)]);
    assert_eq!(common(&of("A"), of("B"), id), Err(issuer));
    assert_eq!(common(&of("A"), of("A"), issuer).unwrap(), "A");
    assert_eq!(
        common(&of("A"), texts(&[(id, "4711")]), issuer).unwrap(),
        "A"
    );
    let error = EncapsulateJpegError::SourcesDiffer { tag: study };
    assert_eq!(
        error.to_string(),
        "Study Instance UID (0020,000D) has another value in the attributes given than in the data \
         set to take the patient and study from"
    );
}

/// A value that is the same however it is written, and one that only one of the two has.
// Covers: REQ-CODEC-0013
#[test]
fn the_same_patient_study_and_timezone_are_no_conflict() {
    for (tag, vr, value, padded) in [
        (tags::PATIENT_ID, Vr::Lo, "4711", &b" 4711  "[..]),
        (
            tags::ISSUER_OF_PATIENT_ID,
            Vr::Lo,
            "Clinic A",
            b"Clinic A  ",
        ),
        (tags::STUDY_INSTANCE_UID, Vr::Ui, "1.2.3.2", b"1.2.3.2\0"),
        (tags::TIMEZONE_OFFSET_FROM_UTC, Vr::Sh, "+0100", b"+0100 "),
    ] {
        let set = |bytes: &'static [u8]| {
            let mut set = Dataset::new();
            set.insert(DataElement::bytes(tag, vr, bytes));
            set
        };
        let plain = texts(&[(tag, value)]);
        for (source, given) in [(&plain, &set(padded)), (&set(padded), &plain)] {
            let found = common(source, given.clone(), tag).unwrap();
            assert_eq!(found.trim_matches([' ', '\0']), value);
        }
        for none in [Dataset::new(), set(b""), set(b"  ")] {
            assert_eq!(common(&none, plain.clone(), tag).unwrap(), value);
            let found = common(&plain, none.clone(), tag).unwrap();
            // An empty one of these is one that is not to be there.
            let of_patient = matches!(tag, tags::PATIENT_ID | tags::ISSUER_OF_PATIENT_ID);
            let kept = !of_patient || none.is_empty();
            assert_eq!(found.trim(), if kept { value } else { "" }, "{tag}");
        }
    }
}

/// The issuer of the Patient ID in the qualifiers: a universal identifier, its type, and a local one.
fn issued(id: &[u8], kind: &str, local: &str) -> Dataset<'static> {
    let mut item = Dataset::new();
    for (tag, vr, value) in [
        (tags::LOCAL_NAMESPACE_ENTITY_ID, Vr::Ut, local.as_bytes()),
        (tags::UNIVERSAL_ENTITY_ID, Vr::Ut, id),
        (tags::UNIVERSAL_ENTITY_ID_TYPE, Vr::Cs, kind.as_bytes()),
    ] {
        if !value.is_empty() {
            item.insert(DataElement::bytes(tag, vr, value.to_vec()));
        }
    }
    let mut set = Dataset::new();
    let sequence = tags::ISSUER_OF_PATIENT_ID_QUALIFIERS_SEQUENCE;
    set.insert(DataElement::sequence(sequence, vec![item]));
    set
}

/// The error of [`JpegEncapsulator`] for the data set `source` and the attributes `given`, if any.
fn refusal(source: &Dataset<'_>, given: &Dataset<'_>) -> Option<EncapsulateJpegError> {
    let jpeg = gray();
    let encapsulator = JpegEncapsulator::new().with_patient_and_study_of(source);
    encapsulator
        .with_attributes(given.clone())
        .encapsulate(&jpeg)
        .err()
}

/// PS3.3 §10.14: a Universal Entity ID, and what kind of identifier it is.
// Covers: REQ-CODEC-0013
#[test]
fn two_issuers_by_their_universal_identifier_are_not_mixed() {
    let sequence = tags::ISSUER_OF_PATIENT_ID_QUALIFIERS_SEQUENCE;
    let one = issued(b"1.2.3", "ISO", "");
    let both_ways = |other: &Dataset<'_>| [refusal(&one, other), refusal(other, &one)];
    for other in [
        issued(b"1.2.4", "ISO", ""),
        issued(b"1.2.3", "DNS", ""),
        issued(b"1.2.4", "", ""),
    ] {
        for error in both_ways(&other) {
            assert!(matches!(
                error,
                Some(EncapsulateJpegError::SourcesDiffer { tag }) if tag == sequence
            ));
        }
    }
    let mut empty = Dataset::new();
    empty.set_sequence(sequence, vec![]).unwrap();
    for other in [
        one.clone(),
        issued(b"1.2.3 ", "ISO ", "A"),
        // What only one of the two has.
        issued(b"1.2.3", "", ""),
        issued(b"", "DNS", ""),
        issued(b"  ", "DNS", "A"),
        // Which cannot be read, and need not be.
        issued(b"", "\u{D9}", "A"),
        empty,
        Dataset::new(),
    ] {
        for error in both_ways(&other) {
            assert!(error.is_none(), "{error:?}");
        }
    }
    // Two that cannot be compared.
    let unreadable = issued(b"\xD9", "ISO", "");
    for error in both_ways(&unreadable) {
        assert!(matches!(
            error,
            Some(EncapsulateJpegError::Text { tag, .. }) if tag == tags::UNIVERSAL_ENTITY_ID
        ));
    }
    assert!(refusal(&unreadable, &unreadable).is_none());
    // Unknown sets, which the item inherits, are the same by their name.
    let inherited = |term: &'static [u8]| {
        let mut set = unreadable.clone();
        let charset = tags::SPECIFIC_CHARACTER_SET;
        set.insert(DataElement::bytes(charset, Vr::Cs, term));
        set
    };
    let unknown = inherited(b"ISO_IR 999");
    assert!(refusal(&unknown, &unknown).is_none());
    assert!(matches!(
        refusal(&unknown, &inherited(b"ISO_IR 998")),
        Some(EncapsulateJpegError::Text { tag, .. }) if tag == tags::UNIVERSAL_ENTITY_ID
    ));
    // The character set of the item counts.
    let named = |term: &'static [u8], id: &[u8]| {
        let mut set = issued(id, "ISO", "");
        let item = set.item_mut(sequence, 0).unwrap();
        item.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            term,
        ));
        set
    };
    let (latin, greek) = (named(b"ISO_IR 100", b"\xD9"), named(b"ISO_IR 126", b"\xD9"));
    assert!(refusal(&latin, &named(b"ISO_IR 192", "Ù".as_bytes())).is_none());
    assert!(matches!(
        refusal(&latin, &greek),
        Some(EncapsulateJpegError::SourcesDiffer { tag }) if tag == sequence
    ));

    let mut unread = one.clone();
    let item = unread.item_mut(sequence, 0).unwrap();
    item.set_unread_from(Some(tags::UNIVERSAL_ENTITY_ID));
    assert!(matches!(
        refusal(&unread, &one),
        Some(EncapsulateJpegError::Unread { tag }) if tag == tags::UNIVERSAL_ENTITY_ID
    ));
}

/// With nothing to compare it with, a value is not read, and is copied as any other.
// Covers: REQ-CODEC-0013
#[test]
fn a_value_that_cannot_be_read_is_compared_only_with_another() {
    for (tag, vr) in [
        (tags::PATIENT_ID, Vr::Lo),
        (tags::ISSUER_OF_PATIENT_ID, Vr::Lo),
        (tags::STUDY_INSTANCE_UID, Vr::Ui),
        (tags::TIMEZONE_OFFSET_FROM_UTC, Vr::Sh),
    ]
    .into_iter()
    .take(if cfg!(miri) { 1 } else { 4 })
    {
        let set = |vr: Vr, value: &'static [u8]| {
            let mut set = Dataset::new();
            set.insert(DataElement::bytes(tag, vr, value));
            set
        };
        let mut unknown = set(vr, b"\xD9");
        let charset = tags::SPECIFIC_CHARACTER_SET;
        unknown.insert(DataElement::bytes(charset, Vr::Cs, &b"ISO_IR 999"[..]));
        let jpeg = gray();
        for one in [
            set(vr, b"\xD9"),
            unknown,
            set(Vr::Un, b"\xD9"),
            set(Vr::Un, b"12"),
        ] {
            for none in [
                Dataset::new(),
                set(vr, b""),
                set(vr, b"  "),
                set(vr, b"\0\0"),
                set(Vr::Un, b" \0"),
            ] {
                // Of a patient, an empty value given is one that is not to be there.
                let of_patient = matches!(tag, tags::PATIENT_ID | tags::ISSUER_OF_PATIENT_ID);
                for (source, given) in [(&one, &none), (&none, &one)] {
                    let encapsulator = JpegEncapsulator::new().with_patient_and_study_of(source);
                    let encapsulator = encapsulator.with_attributes(given.clone());
                    let made = encapsulator.encapsulate(&jpeg).unwrap();
                    let expected = if of_patient && !given.is_empty() {
                        given
                    } else {
                        &one
                    };
                    assert_eq!(made.file.dataset.get(tag), expected.get(tag), "{tag}");
                }
            }
        }
        // Both have one: it is compared, with the VR that the dictionary has for UN.
        let known = set(vr, b"12");
        for (source, given) in [
            (set(Vr::Un, b"12 "), &known),
            (known.clone(), &set(Vr::Un, b"12")),
        ] {
            assert!(refusal(&source, given).is_none(), "{tag}");
        }
        for (source, given) in [(&set(Vr::Un, b"13"), &known), (&known, &set(Vr::Un, b"13"))] {
            let error = refusal(source, given);
            assert!(matches!(
                error,
                Some(EncapsulateJpegError::SourcesDiffer { tag: found }) if found == tag
            ));
        }
        for vr in [vr, Vr::Un] {
            let unreadable = set(vr, b"\xD9");
            for (source, given) in [(&unreadable, &known), (&known, &unreadable)] {
                let error = refusal(source, given);
                assert!(matches!(
                    error,
                    Some(EncapsulateJpegError::Text { tag: found, .. }) if found == tag
                ));
            }
        }
    }
}

/// They say what was done to the other image.
// Covers: REQ-CODEC-0013
#[test]
fn whether_the_other_image_was_de_identified_is_not_taken() {
    let removed = tags::PATIENT_IDENTITY_REMOVED;
    let method = tags::DEIDENTIFICATION_METHOD;
    let codes = tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE;
    let mut stated = texts(&[(removed, "YES"), (method, "by hand")]);
    let code = texts(&[
        (tags::CODE_VALUE, "113100"),
        (tags::CODING_SCHEME_DESIGNATOR, "DCM"),
        (
            tags::CODE_MEANING,
            "Basic Application Confidentiality Profile",
        ),
    ]);
    stated.push_item(codes, code).unwrap();
    let jpeg = gray();
    let plain = JpegEncapsulator::new();
    let taken = plain.clone().with_patient_and_study_of(&stated);
    let given = plain.with_attributes(stated.clone());
    for (encapsulator, there) in [(taken, false), (given, true)] {
        let file = round_trip(&encapsulator.encapsulate(&jpeg).unwrap().file);
        for tag in [removed, method, codes] {
            assert_eq!(file.dataset.get(tag).is_some(), there, "{tag}");
        }
    }
}

/// A file that was read without its larger values, or in part.
// Covers: REQ-CODEC-0013
#[test]
fn what_was_left_unread_is_an_error_where_it_is_asked_for() {
    let jpeg = gray();
    let source = round_trip(&made_with(&jpeg, texts(&[(tags::PATIENT_ID, "123456789")])).file);
    let syntax = source.meta.transfer_syntax().unwrap();
    let bytes = write_file(&source, syntax, WriteOptions::new())
        .unwrap()
        .bytes;
    let of = |other: &Dataset<'_>| {
        let encapsulator = JpegEncapsulator::new().with_patient_and_study_of(other);
        encapsulator
            .encapsulate(&jpeg)
            .map(|made| text(&made.file.dataset, tags::PATIENT_ID))
    };
    let unread = |result: Result<String, EncapsulateJpegError>| match result {
        Err(EncapsulateJpegError::Unread { tag }) => tag,
        other => panic!("{other:?}"),
    };

    // Pixel Data that was left unread does not matter.
    let read = |above: u32| {
        let options = ReadOptions::new().with_defer_values_above(above);
        read_file_from(&mut std::io::Cursor::new(&bytes), options)
            .unwrap()
            .dataset
    };
    assert_eq!(of(&read(100)).unwrap(), "123456789");
    assert_eq!(
        unread(of(&read(2))),
        tags::STUDY_INSTANCE_UID.min(tags::PATIENT_ID)
    );

    let mut header = source.dataset.clone();
    header.set_unread_from(Some(tags::PIXEL_DATA));
    assert_eq!(of(&header).unwrap(), "123456789");
    header.set_unread_from(Some(tags::PATIENT_SEX));
    assert_eq!(unread(of(&header)), tags::PATIENT_SEX);

    let mut given = Dataset::new();
    given.set_unread_from(Some(tags::PIXEL_DATA));
    let given = JpegEncapsulator::new()
        .with_attributes(given)
        .encapsulate(&jpeg);
    assert_eq!(unread(given.map(|_| String::new())), tags::PIXEL_DATA);
}

/// Of each attribute that the file states, its value may be given, and no other.
// Covers: REQ-CODEC-0013
#[test]
fn what_the_file_states_cannot_be_given_otherwise() {
    let jpeg = with(&color(&S420), &[jfif()]);
    let right = [
        (tags::SAMPLES_PER_PIXEL, 3),
        (tags::PLANAR_CONFIGURATION, 0),
        (tags::ROWS, 18),
        (tags::COLUMNS, 21),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
        (tags::PIXEL_REPRESENTATION, 0),
    ];
    round_trip(&made_with(&jpeg, numbers(&right)).file);
    for (tag, value) in right {
        for wrong in [value + 1, value.wrapping_sub(1)] {
            assert_eq!(contradicted(&jpeg, numbers(&[(tag, wrong)])), tag);
        }
        // An empty value is none, and one that is no number is wrong.
        let empty = DataElement::bytes(tag, Vr::Us, vec![]);
        let mut set = Dataset::new();
        set.insert(empty);
        assert_eq!(number(&made_with(&jpeg, set).file.dataset, tag), value);
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(tag, Vr::Lo, &b"18"[..]));
        assert_eq!(contradicted(&jpeg, set), tag);
    }

    let right = [
        (tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
        (tags::PHOTOMETRIC_INTERPRETATION, "YBR_FULL_422"),
        (tags::NUMBER_OF_FRAMES, "1"),
        (tags::LOSSY_IMAGE_COMPRESSION, "01"),
        (tags::LOSSY_IMAGE_COMPRESSION_METHOD, "ISO_10918_1"),
    ];
    made_with(&jpeg, texts(&right));
    for (tag, wrong) in [
        (tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE),
        (tags::PHOTOMETRIC_INTERPRETATION, "YBR_FULL"),
        (tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2"),
        (tags::PHOTOMETRIC_INTERPRETATION, "RGB\\RGB"),
        (tags::NUMBER_OF_FRAMES, "2"),
        (tags::LOSSY_IMAGE_COMPRESSION, "00"),
        (tags::LOSSY_IMAGE_COMPRESSION_METHOD, "ISO_14495_1"),
        (
            tags::LOSSY_IMAGE_COMPRESSION_METHOD,
            "ISO_10918_1\\ISO_14495_1",
        ),
    ] {
        assert_eq!(contradicted(&jpeg, texts(&[(tag, wrong)])), tag);
    }
    let of_gray = numbers(&[(tags::PLANAR_CONFIGURATION, 0)]);
    assert_eq!(contradicted(&gray(), of_gray), tags::PLANAR_CONFIGURATION);

    let error = JpegEncapsulator::new()
        .with_attributes(numbers(&[(tags::ROWS, 100)]))
        .encapsulate(&jpeg)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Rows (0028,0010) is given another value than it can have for this file: 18"
    );
}

/// What the file does not state may be one of the values of PS3.5 Tables 8.2.1-1 and 8.2.1-2.
// Covers: REQ-CODEC-0013
#[test]
fn what_the_file_cannot_state_may_be_what_the_standard_permits() {
    let term = tags::PHOTOMETRIC_INTERPRETATION;
    let all = [
        "MONOCHROME1",
        "MONOCHROME2",
        "PALETTE COLOR",
        "RGB",
        "YBR_FULL",
        "YBR_FULL_422",
        "YBR_ICT",
        "OTHER",
    ];
    for (jpeg, permitted) in [
        (gray(), &all[..2]),
        (waves(12, (8, 8), &[(1, 1)]).encode(), &all[..2]),
        (lossless(8, 1, 1), &all[..3]),
        (lossless(8, 3, 1), &all[3..5]),
        (color(&FULL), &["RGB", "YBR_FULL_422"]),
    ] {
        for value in all {
            let given = texts(&[(term, value)]);
            if permitted.contains(&value) {
                let made = made_with(&jpeg, given);
                assert_eq!(text(&made.file.dataset, term), value);
                assert_eq!(made.issues, []);
            } else {
                assert_eq!(contradicted(&jpeg, given), term, "{value}");
            }
        }
    }

    // 12 bits that were compressed as 16, and signed.
    let deep = lossless(16, 1, 1);
    let signed = [(tags::BITS_STORED, 12), (tags::PIXEL_REPRESENTATION, 1)];
    let made = made_with(&deep, numbers(&signed));
    let set = &made.file.dataset;
    let cell = [tags::BITS_ALLOCATED, tags::BITS_STORED, tags::HIGH_BIT];
    assert_eq!(cell.map(|tag| number(set, tag)), [16, 12, 11]);
    round_trip(&made.file);
    for (tag, value) in [
        (tags::BITS_STORED, 0),
        (tags::BITS_STORED, 17),
        (tags::HIGH_BIT, 11),
        (tags::PIXEL_REPRESENTATION, 2),
    ] {
        assert_eq!(contradicted(&deep, numbers(&[(tag, value)])), tag);
    }
    let signed = numbers(&[(tags::PIXEL_REPRESENTATION, 1)]);
    let of_color = contradicted(&lossless(8, 3, 1), signed.clone());
    assert_eq!(of_color, tags::PIXEL_REPRESENTATION);
    let mut palette = signed;
    palette.set_str(term, "PALETTE COLOR").unwrap();
    assert_eq!(contradicted(&deep, palette), tags::PIXEL_REPRESENTATION);
}

// Covers: REQ-CODEC-0013
#[test]
fn some_attributes_cannot_be_given_at_all() {
    let jpeg = gray();
    let refused = |tag: Tag, vr: Vr, value: &'static [u8]| {
        let mut given = Dataset::new();
        given.insert(DataElement::bytes(tag, vr, value));
        match JpegEncapsulator::new()
            .with_attributes(given)
            .encapsulate(&jpeg)
        {
            Err(EncapsulateJpegError::NotAccepted { tag: found }) => assert_eq!(found, tag),
            other => panic!("{tag}: {other:?}"),
        }
    };
    refused(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2");
    refused(tags::TRANSFER_SYNTAX_UID, Vr::Ui, b"1.2");
    refused(tags::FILE_META_INFORMATION_GROUP_LENGTH, Vr::Ul, &[0; 4]);
    refused(tags::COMMAND_FIELD, Vr::Us, &[0; 2]);
    refused(Tag::new(0x0003, 0x0010), Vr::Lo, b"x");
    refused(tags::PIXEL_DATA, Vr::Ob, &[0; 2]);
    refused(tags::FLOAT_PIXEL_DATA, Vr::Of, &[0; 4]);
    refused(tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od, &[0; 8]);
    refused(tags::EXTENDED_OFFSET_TABLE, Vr::Ov, &[0; 8]);
    refused(tags::EXTENDED_OFFSET_TABLE_LENGTHS, Vr::Ov, &[0; 8]);
    refused(
        tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
        Vr::Uv,
        &[0; 8],
    );
    refused(tags::PIXEL_DATA_PROVIDER_URL, Vr::Ur, b"http://x");
    let mut given = Dataset::new();
    let pixels = EncapsulatedPixelData::new(vec![], [&jpeg[..]]);
    given.insert(DataElement::encapsulated_pixel_data(pixels));
    let result = JpegEncapsulator::new()
        .with_attributes(given)
        .encapsulate(&jpeg);
    assert!(matches!(
        result,
        Err(EncapsulateJpegError::NotAccepted { tag }) if tag == tags::PIXEL_DATA
    ));

    // What is empty is none. Group Lengths would be wrong, also in an item.
    let mut given = texts(&[(tags::SOP_INSTANCE_UID, ""), (tags::PATIENT_ID, "1")]);
    let length = |group| DataElement::bytes(Tag::new(group, 0), Vr::Ul, vec![4, 0, 0, 0]);
    given.insert(length(0x0010));
    let mut item = texts(&[(tags::STUDY_INSTANCE_UID, "1.2")]);
    item.insert(length(0x0020));
    // An attribute of your own is taken.
    let own = Tag::new(0x0011, 0x1001);
    given.insert(DataElement::bytes(
        Tag::new(0x0011, 0x0010),
        Vr::Lo,
        &b"ACME"[..],
    ));
    given.insert(DataElement::bytes(own, Vr::Lo, &b"mine"[..]));
    given
        .set_sequence(tags::REQUEST_ATTRIBUTES_SEQUENCE, vec![])
        .unwrap();
    let sequence = DataElement::sequence(tags::REQUEST_ATTRIBUTES_SEQUENCE, vec![item]);
    given.insert(sequence);
    let made = made_with(&jpeg, given);
    let set = &made.file.dataset;
    assert!(text(set, tags::SOP_INSTANCE_UID).starts_with("2.25."));
    assert_eq!(text(set, own), "mine");
    assert!(set.iter().all(|element| !element.tag.is_group_length()));
    let item = set.item(tags::REQUEST_ATTRIBUTES_SEQUENCE, 0).unwrap();
    assert_eq!(item.len(), 1);
    round_trip(&made.file);
}

/// The first of what the file says that counts.
// Covers: REQ-CODEC-0013
#[test]
fn the_color_space_is_what_the_file_says_or_is_assumed() {
    let adobe = |parameters| segment(0xEE, parameters);
    let rgb_ids = |jpeg: &[u8], frame: u8| {
        // In the frame and the scan headers, 1, 2 and 3.
        let mut jpeg = jpeg.to_vec();
        for (marker, first, each) in [(frame, 10, 3), (0xDA, 5, 2)] {
            let at = jpeg
                .windows(2)
                .position(|two| two == [0xFF, marker])
                .unwrap();
            for (nth, id) in (0..).zip(*b"RGB") {
                assert_eq!(usize::from(jpeg[at + first + each * nth]), nth + 1);
                jpeg[at + first + each * nth] = id;
            }
        }
        jpeg
    };
    let (dct, exact) = (color(&FULL), lossless(8, 3, 1));
    let (dct_ids, exact_ids) = (rgb_ids(&dct, 0xC0), rgb_ids(&exact, 0xC3));
    let (ycc, full) = ("YBR_FULL_422", "YBR_FULL");
    for (jpeg, segments, expected, assumed) in [
        (&dct, vec![], ycc, true),
        (&dct, vec![jfif()], ycc, false),
        (&dct, vec![adobe(ADOBE_YCC)], ycc, false),
        (&dct, vec![adobe(ADOBE_RGB)], "RGB", false),
        (&dct, vec![jfif(), adobe(ADOBE_RGB)], "RGB", false),
        (&dct_ids, vec![], "RGB", false),
        (&dct_ids, vec![jfif()], ycc, false),
        (&dct_ids, vec![adobe(ADOBE_YCC)], ycc, false),
        // Of four components.
        (&dct, vec![adobe(b"Adobe\0\x64\0\0\0\0\x02")], ycc, true),
        (&exact, vec![], "RGB", true),
        // It says nothing of a lossless image.
        (&exact, vec![jfif()], "RGB", true),
        (&exact, vec![adobe(ADOBE_RGB)], "RGB", false),
        (&exact, vec![adobe(ADOBE_YCC)], full, false),
        (&exact_ids, vec![], "RGB", false),
        (&exact_ids, vec![jfif()], "RGB", false),
    ] {
        let jpeg = with(jpeg, &segments);
        let made = made(&jpeg);
        let term = text(&made.file.dataset, tags::PHOTOMETRIC_INTERPRETATION);
        assert_eq!(term, expected, "{segments:?}");
        let issue = EncapsulateJpegIssue::ColorSpaceAssumed {
            photometric_interpretation: PhotometricInterpretation::from_code(expected),
        };
        let issues = if assumed { vec![issue] } else { vec![] };
        assert_eq!(made.issues, issues, "{segments:?}");
    }

    // The caller is right, and is told.
    let jpeg = with(&dct, &[adobe(ADOBE_YCC)]);
    let made = made_with(&jpeg, texts(&[(tags::PHOTOMETRIC_INTERPRETATION, "RGB")]));
    assert_eq!(
        text(&made.file.dataset, tags::PHOTOMETRIC_INTERPRETATION),
        "RGB"
    );
    assert_eq!(
        made.issues,
        [EncapsulateJpegIssue::ColorSpaceContradicted {
            given: PhotometricInterpretation::Rgb,
            marked: PhotometricInterpretation::YbrFull422,
        }]
    );
}

// Covers: REQ-CODEC-0013
#[test]
fn a_loss_is_stated_with_its_method_and_measured_ratio() {
    let loss = [
        tags::LOSSY_IMAGE_COMPRESSION,
        tags::LOSSY_IMAGE_COMPRESSION_METHOD,
        tags::LOSSY_IMAGE_COMPRESSION_RATIO,
    ];
    let mut jpeg = waves(12, (18, 11), &[(1, 1)]).encode();
    let ratio = 18.0 * 11.0 * 2.0 / f64::from(u32::try_from(jpeg.len()).unwrap());
    // What is left out does not count.
    jpeg.extend([0; 1000]);
    let made = made(&jpeg);
    let set = &made.file.dataset;
    assert_eq!(text(set, loss[0]), "01");
    assert_eq!(text(set, loss[1]), "ISO_10918_1");
    let stated = set.get(loss[2]).unwrap().decimals().unwrap();
    assert!(
        (stated[0] / ratio - 1.0).abs() < 0.001,
        "{stated:?} {ratio}"
    );

    // Of an earlier loss, and a ratio that the caller knows better.
    let given = texts(&[(loss[1], "ISO_14495_1\\ISO_10918_1"), (loss[2], "3\\10")]);
    let made = made_with(&jpeg, given);
    let set = &made.file.dataset;
    assert_eq!(
        loss.map(|tag| text(set, tag)),
        ["01", "ISO_14495_1\\ISO_10918_1", "3\\10"]
    );

    let jpeg = lossless(8, 1, 1);
    let without = self::made(&jpeg);
    for tag in [&loss[..], &[tags::IMAGE_TYPE, tags::MODALITY]].concat() {
        assert!(without.file.dataset.get(tag).is_none(), "{tag}");
    }
    let made = made_with(&jpeg, texts(&[(loss[0], "00")]));
    assert_eq!(text(&made.file.dataset, loss[0]), "00");
}

fn exif(orientation: u8) -> Vec<u8> {
    let mut parameters = b"Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
    parameters.extend([orientation, 0, 0, 0, 0, 0, 0]);
    segment(0xE1, &parameters)
}

/// What is metadata goes as whole segments with the fill bytes before them, wherever they are; the rest
/// stays byte for byte.
// Covers: REQ-CODEC-0013
#[test]
fn metadata_is_kept_or_removed_and_reported() {
    let mut encoder = waves(8, (21, 18), &S420);
    encoder.scans = vec![vec![0], vec![1], vec![2]];
    encoder.tables_in_scans = true;
    encoder.restart_interval = 2;
    let plain = encoder.encode();
    let icc = segment(0xE2, b"ICC_PROFILE\0\x01\x01profile");
    let stays = [
        jfif(),
        // A fill byte before what stays.
        [vec![0xFF], segment(0xEE, ADOBE_YCC)].concat(),
        icc,
    ];
    let goes = [
        exif(6),
        segment(0xE1, b"http://ns.adobe.com/xap/1.0/\0<x/>"),
        segment(0xE1, b"http://ns.adobe.com/xmp/extension/\0..."),
        segment(0xED, b"Photoshop 3.0\0"),
        segment(0xFE, b"taken at 52.5 N 13.4 E"),
        // The thumbnail of a JFIF extension, a multi-picture index, and unknown data.
        segment(0xE0, b"JFXX\0\x10"),
        segment(0xE2, b"MPF\0"),
        segment(0xE2, b"ICC_PROFILE\0\x01"),
        segment(0xEB, b"HDR"),
        segment(0xEE, b"Ad"),
        segment(0xE5, b""),
    ];
    // Before the frame header, and between two scans.
    let marker = |code: u8| {
        let mut all = plain
            .windows(2)
            .enumerate()
            .filter(move |(_, two)| *two == [0xFF, code]);
        move || all.next().unwrap().0
    };
    let mut tables = marker(0xDB);
    let (_, second) = (tables(), tables());
    let build = |goes: &[Vec<u8>]| {
        let mut before = vec![stays[0].clone()];
        before.extend(
            goes.iter()
                .flat_map(|one| [one.clone(), vec![0xFF, 0xFF], one.clone()]),
        );
        before.extend(stays[1..].iter().cloned());
        [
            &plain[..2],
            &before.concat(),
            &plain[2..second],
            &[0xFF; 3],
            &goes.concat(),
            &plain[second..plain.len()],
        ]
        .concat()
    };
    let (jpeg, clean) = (build(&goes), build(&[]));
    // The three bytes that fill go with the segment after them.
    let clean = {
        let at = clean.len() - (plain.len() - second) - 3;
        [&clean[..at], &clean[at + 3..]].concat()
    };
    let removed = u64::try_from(jpeg.len() - clean.len()).unwrap();
    let orientation = EncapsulateJpegIssue::Orientation { value: 6 };

    let kept = made(&jpeg);
    assert_eq!(fragment(&kept.file), jpeg);
    let expected = [
        EncapsulateJpegIssue::MetadataKept { len: removed },
        orientation.clone(),
    ];
    assert_eq!(kept.issues, expected);

    let encapsulator = JpegEncapsulator::new().with_metadata(JpegMetadata::Removed);
    let without = encapsulator.encapsulate(&jpeg).unwrap();
    assert_eq!(fragment(&without.file), clean);
    let expected = [
        EncapsulateJpegIssue::MetadataRemoved { len: removed },
        orientation,
    ];
    assert_eq!(without.issues, expected);
    assert_eq!(frame(&round_trip(&without.file)), frame(&kept.file));

    let again = encapsulator.encapsulate(&clean).unwrap();
    assert_eq!(again.issues, []);
    let data = again
        .file
        .dataset
        .get(tags::PIXEL_DATA)
        .unwrap()
        .encapsulated()
        .unwrap();
    assert!(matches!(data.fragments[0], Cow::Borrowed(_)), "no copy");
    // An upright picture is not reported as such.
    let upright = with(&gray(), &[exif(1)]);
    assert_eq!(made(&upright).issues.len(), 1);
}

// Covers: REQ-CODEC-0013
#[test]
fn a_thumbnail_in_the_jfif_segment_is_reported() {
    let mut parameters = JFIF.to_vec();
    let sized = |parameters: &mut Vec<u8>, size: [u8; 2]| {
        parameters.truncate(12);
        parameters.extend(size);
        parameters.extend(vec![7; 3 * usize::from(size[0]) * usize::from(size[1])]);
        with(&gray(), &[segment(0xE0, parameters)])
    };
    let jpeg = sized(&mut parameters, [2, 3]);
    for metadata in [JpegMetadata::Kept, JpegMetadata::Removed] {
        let encapsulator = JpegEncapsulator::new().with_metadata(metadata);
        let made = encapsulator.encapsulate(&jpeg).unwrap();
        assert_eq!(made.issues, [EncapsulateJpegIssue::ThumbnailKept]);
        assert_eq!(fragment(&made.file), jpeg);
    }
    for none in [[0, 0], [0, 5], [5, 0]] {
        assert_eq!(made(&sized(&mut parameters, none)).issues, []);
    }
}

// Covers: REQ-CODEC-0013
#[test]
fn bytes_after_the_end_are_left_out() {
    let jpeg = gray();
    for more in [&[0][..], &[0xFF, 0xD8, 0xFF, 0xD9], b"\0\0\0\x18ftypmp42"] {
        let longer = [&jpeg, more].concat();
        let made = made(&longer);
        assert_eq!(fragment(&made.file), jpeg);
        let len = u64::try_from(more.len()).unwrap();
        assert_eq!(made.issues, [EncapsulateJpegIssue::BytesAfterEnd { len }]);
    }
}

/// The issues and the codestream with metadata kept, then with it removed.
fn both(jpeg: &[u8]) -> [(Vec<EncapsulateJpegIssue>, Vec<u8>, String); 2] {
    [JpegMetadata::Kept, JpegMetadata::Removed].map(|metadata| {
        let encapsulator = JpegEncapsulator::new().with_metadata(metadata);
        let made = encapsulator.encapsulate(jpeg).unwrap();
        let (_, found) = frame(&made.file);
        let contradicts = |found: &Contradiction| matches!(found, Contradiction::ColorSpace { .. });
        assert!(!found.iter().any(contradicts), "{found:?}");
        let term = text(&made.file.dataset, tags::PHOTOMETRIC_INTERPRETATION);
        (made.issues.clone(), fragment(&made.file).to_vec(), term)
    })
}

/// Segments of JFIF and Adobe that hold more than they have to, or come again.
// Covers: REQ-CODEC-0013
#[test]
fn what_hides_in_a_segment_that_is_kept_is_metadata() {
    let thumbnail = [&b"JFIF\0\x01\x02\0\0\x01\0\x01\x01\x01"[..], b"rgb"].concat();
    let text = |start: &[u8]| [start, b"52.5 N"].concat();
    let dct = color(&S420);
    for (stays, goes) in [
        (vec![], vec![segment(0xE0, &text(JFIF))]),
        (vec![jfif()], vec![segment(0xE0, &thumbnail)]),
        (vec![jfif()], vec![jfif()]),
        (vec![jfif()], vec![segment(0xEE, &text(ADOBE_YCC))]),
        (vec![jfif()], vec![segment(0xEE, b"AdobeSecret")]),
        (
            vec![segment(0xEE, ADOBE_RGB)],
            vec![segment(0xEE, ADOBE_YCC)],
        ),
        (
            vec![segment(0xEE, ADOBE_YCC)],
            vec![segment(0xE0, &text(&thumbnail))],
        ),
    ] {
        let jpeg = with(&dct, &[&stays[..], &goes].concat());
        let len = u64::try_from(goes.concat().len()).unwrap();
        let [kept, removed] = both(&jpeg);
        assert_eq!(
            kept.0,
            [EncapsulateJpegIssue::MetadataKept { len }],
            "{goes:?}"
        );
        assert_eq!(kept.1, jpeg);
        assert!(
            removed
                .0
                .contains(&EncapsulateJpegIssue::MetadataRemoved { len }),
            "{goes:?}"
        );
        assert_eq!(removed.1, with(&dct, &stays), "{goes:?}");
        assert_eq!(removed.2, kept.2);
    }
}

/// One that is as it has to be, and says the same of the colors, stays in place of an odd one before it.
// Covers: REQ-CODEC-0013
#[test]
fn a_right_segment_after_an_odd_one_stays_in_its_place() {
    let odd = |code: u8, start: &[u8]| segment(code, &[start, b"52.5 N"].concat());
    let wide = segment(0xE0, b"JFIF\0\x01\x02\0\0\x02\0\x01\0\0");
    let dct = color(&FULL);
    for (first, second) in [
        (odd(0xEE, ADOBE_RGB), segment(0xEE, ADOBE_RGB)),
        (odd(0xEE, ADOBE_YCC), segment(0xEE, ADOBE_YCC)),
        (odd(0xE0, JFIF), wide.clone()),
    ] {
        let len = u64::try_from(first.len()).unwrap();
        let [kept, removed] = both(&with(&dct, &[first, second.clone()]));
        assert_eq!(kept.0, [EncapsulateJpegIssue::MetadataKept { len }]);
        assert_eq!(removed.0, [EncapsulateJpegIssue::MetadataRemoved { len }]);
        assert_eq!(removed.1, with(&dct, &[second]));
        assert_eq!(removed.2, kept.2);
    }
    // Its densities count, too.
    let jpeg = with(&dct, &[odd(0xE0, JFIF), wide]);
    assert_eq!(
        text(&made(&jpeg).file.dataset, tags::PIXEL_ASPECT_RATIO),
        "2\\1"
    );

    // One that says something else does not.
    let (first, second) = (odd(0xEE, ADOBE_RGB), segment(0xEE, ADOBE_YCC));
    let len = u64::try_from(first.len()).unwrap();
    let jpeg = with(&dct, &[first, second]);
    let [_, removed] = both(&jpeg);
    assert_eq!(removed.0, [EncapsulateJpegIssue::MetadataKept { len }]);
    assert_eq!((removed.1, &*removed.2), (jpeg, "RGB"));
}

/// Such a segment stays if the colors would be others without it, and this is reported. Metadata
/// around it goes.
// Covers: REQ-CODEC-0013
#[test]
fn a_segment_that_decides_the_colors_stays() {
    let long = |start: &[u8]| [start, b"52.5 N"].concat();
    let adobe = |start: &[u8]| segment(0xEE, &long(start));
    let comment = || segment(0xFE, b"home");
    let (dct, exact) = (color(&FULL), lossless(8, 3, 1));
    let odd_jfif = segment(0xE0, &long(JFIF));
    let undecided = b"Adobe\0\x64\0\0\0\0\x02";
    for (jpeg, other, decides, term) in [
        // YCbCr would be usual, or said by JFIF or by another one of Adobe.
        (&dct, vec![], adobe(ADOBE_RGB), "RGB"),
        (&dct, vec![jfif()], adobe(ADOBE_RGB), "RGB"),
        // Without it, JFIF would say what now is open.
        (&dct, vec![jfif()], adobe(undecided), "YBR_FULL_422"),
        (&exact, vec![], adobe(ADOBE_YCC), "YBR_FULL"),
    ] {
        let jpeg = |before: &[Vec<u8>]| with(jpeg, &[before, &other].concat());
        let file = jpeg(&[comment(), decides.clone(), comment()]);
        let [kept, removed] = both(&file);
        let len = |segments: &[Vec<u8>]| u64::try_from(segments.concat().len()).unwrap();
        let (gone, stays) = (
            len(&[comment(), comment()]),
            len(std::slice::from_ref(&decides)),
        );
        let all = EncapsulateJpegIssue::MetadataKept { len: gone + stays };
        assert_eq!(kept.0[0], all);
        assert_eq!(
            removed.0[..2],
            [
                EncapsulateJpegIssue::MetadataRemoved { len: gone },
                EncapsulateJpegIssue::MetadataKept { len: stays },
            ]
        );
        assert_eq!(removed.1, jpeg(&[decides]));
        assert_eq!((&*kept.2, &*removed.2), (term, term));
    }

    // The identifiers would say RGB. Where Adobe decides, that of JFIF goes.
    let mut named = dct.clone();
    for (marker, first, each) in [(0xC0, 10, 3), (0xDA, 5, 2)] {
        let at = named
            .windows(2)
            .position(|two| two == [0xFF, marker])
            .unwrap();
        for (nth, id) in (0..).zip(*b"RGB") {
            named[at + first + each * nth] = id;
        }
    }
    let [_, removed] = both(&with(&named, std::slice::from_ref(&odd_jfif)));
    assert_eq!(
        (removed.1, &*removed.2),
        (
            with(&named, std::slice::from_ref(&odd_jfif)),
            "YBR_FULL_422"
        )
    );
    let [_, removed] = both(&with(&named, &[odd_jfif.clone(), adobe(ADOBE_YCC)]));
    assert_eq!(removed.1, with(&named, &[adobe(ADOBE_YCC)]));

    // Gray has no color space.
    let [_, removed] = both(&with(&gray(), &[odd_jfif, adobe(ADOBE_RGB), comment()]));
    assert_eq!(removed.1, gray());
}

// Covers: REQ-CODEC-0013
#[test]
fn only_the_first_exif_data_counts() {
    for (first, second, expected) in [(6, 3, Some(6)), (1, 6, None), (0, 6, None)] {
        let jpeg = with(&gray(), &[exif(first), exif(second)]);
        let expected = expected.map(|value| EncapsulateJpegIssue::Orientation { value });
        assert_eq!(made(&jpeg).issues.get(1), expected.as_ref());
    }
}

/// An empty value counts as none, and is not in the instance.
// Covers: REQ-CODEC-0013
#[test]
fn an_empty_value_of_what_cannot_be_given_is_left_out() {
    let mut given = Dataset::new();
    let gone = [
        (tags::EXTENDED_OFFSET_TABLE, Vr::Ov),
        (tags::EXTENDED_OFFSET_TABLE_LENGTHS, Vr::Ov),
        (tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH, Vr::Uv),
        (tags::FLOAT_PIXEL_DATA, Vr::Of),
        (tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od),
        (tags::PIXEL_DATA_PROVIDER_URL, Vr::Ur),
        (tags::PIXEL_ASPECT_RATIO, Vr::Is),
        (tags::SPECIFIC_CHARACTER_SET, Vr::Cs),
    ];
    for (tag, vr) in gone {
        given.insert(DataElement::bytes(tag, vr, vec![]));
    }
    let jpeg = gray();
    let file = round_trip(&made_with(&jpeg, given).file);
    for (tag, _) in gone {
        assert!(file.dataset.get(tag).is_none(), "{tag}");
    }
    assert!(!fragment(&file).is_empty());
}

// Covers: REQ-CODEC-0013
#[test]
fn an_item_cannot_have_what_no_data_set_can() {
    let jpeg = gray();
    for (tag, vr) in [
        (tags::TRANSFER_SYNTAX_UID, Vr::Ui),
        (tags::COMMAND_FIELD, Vr::Us),
        (Tag::new(0x0003, 0x0010), Vr::Lo),
    ] {
        let mut inner = Dataset::new();
        inner.insert(DataElement::bytes(tag, vr, vec![]));
        for depth in 0..3 {
            let mut given = Dataset::new();
            given.insert(DataElement::sequence(
                tags::REQUEST_ATTRIBUTES_SEQUENCE,
                vec![Dataset::new(), inner],
            ));
            inner = given.clone();
            let encapsulator = JpegEncapsulator::new().with_attributes(given);
            match encapsulator.encapsulate(&jpeg) {
                Err(EncapsulateJpegError::NotAccepted { tag: found }) => assert_eq!(found, tag),
                other => panic!("{depth}: {other:?}"),
            }
        }
    }
}

/// An item that was read in part, and a character set that was left unread.
// Covers: REQ-CODEC-0013
#[test]
fn an_unread_item_or_character_set_is_an_error() {
    let jpeg = gray();
    let mut item = texts(&[(tags::REFERENCED_SOP_CLASS_UID, "1.2.3")]);
    item.set_unread_from(Some(tags::REFERENCED_SOP_INSTANCE_UID));
    let mut in_part = Dataset::new();
    in_part.insert(DataElement::sequence(
        tags::REFERENCED_STUDY_SEQUENCE,
        vec![item],
    ));

    let mut unnamed = Dataset::new();
    let range = ByteRange {
        offset: 400,
        length: 10,
    };
    let value = Value::Deferred(DeferredValue::new(range, ByteOrder::LittleEndian));
    unnamed.insert(DataElement::new(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        value,
    ));

    for (set, expected) in [
        (&in_part, tags::REFERENCED_SOP_INSTANCE_UID),
        (&unnamed, tags::SPECIFIC_CHARACTER_SET),
    ] {
        let plain = JpegEncapsulator::new();
        for encapsulator in [
            plain.clone().with_attributes(set.clone()),
            plain.with_patient_and_study_of(set),
        ] {
            match encapsulator.encapsulate(&jpeg) {
                Err(EncapsulateJpegError::Unread { tag }) => assert_eq!(tag, expected),
                other => panic!("{other:?}"),
            }
        }
    }
}

/// An attribute that the standard has only in an item of an item is not taken from the item.
// Covers: REQ-CODEC-0013
#[test]
fn an_attribute_of_a_deeper_item_is_not_taken_from_another() {
    let entity = texts(&[(tags::UNIVERSAL_ENTITY_ID, "right")]);
    let mut item = texts(&[
        (tags::PATIENT_ID, "2"),
        (tags::UNIVERSAL_ENTITY_ID, "wrong"),
    ]);
    item.push_item(
        tags::ISSUER_OF_PATIENT_ID_QUALIFIERS_SEQUENCE,
        entity.clone(),
    )
    .unwrap();
    let mut other = Dataset::new();
    other
        .push_item(tags::OTHER_PATIENT_I_DS_SEQUENCE, item)
        .unwrap();
    let jpeg = gray();
    let encapsulator = JpegEncapsulator::new().with_patient_and_study_of(&other);
    let made = encapsulator.encapsulate(&jpeg).unwrap();
    let item = made
        .file
        .dataset
        .item(tags::OTHER_PATIENT_I_DS_SEQUENCE, 0)
        .unwrap();
    assert!(item.get(tags::UNIVERSAL_ENTITY_ID).is_none());
    let there = item
        .item(tags::ISSUER_OF_PATIENT_ID_QUALIFIERS_SEQUENCE, 0)
        .unwrap();
    assert_eq!(*there, entity);
}

/// The height of a pixel, then its width (PS3.3 §C.7.6.3.1.7).
// Covers: REQ-CODEC-0013
#[test]
fn pixels_that_are_not_square_have_their_aspect_ratio() {
    let with_densities = |unit: u8, across: u16, down: u16| {
        let mut parameters = b"JFIF\0\x01\x02".to_vec();
        parameters.push(unit);
        parameters.extend(
            [across, down]
                .iter()
                .flat_map(|density| density.to_be_bytes()),
        );
        parameters.extend([0, 0]);
        with(&gray(), &[segment(0xE0, &parameters)])
    };
    let ratio = tags::PIXEL_ASPECT_RATIO;
    for (jpeg, expected) in [
        // Twice as many pixels to an inch of a line as of a column: half as wide as high.
        (with_densities(1, 200, 100), Some("2\\1")),
        (with_densities(2, 100, 200), Some("1\\2")),
        (with_densities(0, 12, 10), Some("6\\5")),
        (with_densities(1, 65535, 1), Some("65535\\1")),
        (with_densities(1, 72, 72), None),
        (with_densities(0, 0, 0), None),
        (with_densities(1, 0, 72), None),
        (with_densities(1, 72, 0), None),
        // Too short to state one.
        (
            with(&gray(), &[segment(0xE0, b"JFIF\0\x01\x02\x01\0\x02\0")]),
            None,
        ),
        (gray(), None),
    ] {
        let made = made(&jpeg);
        let stated = made
            .file
            .dataset
            .get(ratio)
            .map(|_| text(&made.file.dataset, ratio));
        assert_eq!(stated.as_deref(), expected);
        round_trip(&made.file);
    }

    let jpeg = with_densities(1, 200, 100);
    let given = made_with(&jpeg, texts(&[(ratio, "4\\2")]));
    assert_eq!(text(&given.file.dataset, ratio), "4\\2");
    for wrong in ["1\\2", "2", "0\\0", "-2\\-1"] {
        assert_eq!(
            contradicted(&jpeg, texts(&[(ratio, wrong)])),
            ratio,
            "{wrong}"
        );
    }
    // A spacing says it, and what the file does not say may be given.
    let spacing = texts(&[(tags::NOMINAL_SCANNED_PIXEL_SPACING, "0.2\\0.1")]);
    assert!(made_with(&jpeg, spacing).file.dataset.get(ratio).is_none());
    made_with(&with(&gray(), &[jfif()]), texts(&[(ratio, "2\\1")]));
}

// Covers: REQ-CODEC-0013
#[test]
fn an_icc_profile_given_is_the_one_in_the_file() {
    // In two parts, the second one first.
    let parts = [
        jfif(),
        segment(0xE2, b"ICC_PROFILE\0\x02\x02file"),
        segment(0xE2, b"ICC_PROFILE\0\x01\x02pro"),
    ];
    let jpeg = with(&color(&S420), &parts);
    let given = |profile: &'static [u8]| {
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(tags::ICC_PROFILE, Vr::Ob, profile));
        set
    };
    assert!(made(&jpeg).file.dataset.get(tags::ICC_PROFILE).is_none());
    assert_eq!(made(&jpeg).issues, []);
    for right in [&b"profile"[..], b"profile\0"] {
        let made = made_with(&jpeg, given(right));
        assert!(made.file.dataset.get(tags::ICC_PROFILE).is_some());
    }
    for wrong in [
        &b"filepro"[..],
        b"profil",
        b"profile\0\0",
        b"profile1",
        b"\0",
    ] {
        assert_eq!(contradicted(&jpeg, given(wrong)), tags::ICC_PROFILE);
    }
    // Without one in the file, nothing contradicts it.
    made_with(&with(&color(&S420), &[jfif()]), given(b"any"));
}

// Covers: REQ-CODEC-0013
#[test]
fn a_file_of_another_kind_is_refused() {
    let jpeg = gray();
    let at = jpeg.windows(2).position(|two| two == [0xFF, 0xC0]).unwrap();
    for (marker, name) in [
        (0xC2, "progressive JPEG"),
        (0xC5, "hierarchical JPEG"),
        (0xC9, "extended sequential JPEG with arithmetic coding"),
        (0xCA, "progressive JPEG with arithmetic coding"),
        (0xCB, "lossless JPEG with arithmetic coding"),
        (0xDE, "hierarchical JPEG"),
        (0xF7, "JPEG-LS"),
    ] {
        let mut other = jpeg.clone();
        other[at + 1] = marker;
        let offset = u64::try_from(at).unwrap();
        let error = refused(&other);
        assert_eq!(error, JpegError::Process { marker, offset });
        let text = EncapsulateJpegError::from(error).to_string();
        assert!(text.contains(name), "{text}");
    }
    for no_jpeg in [&b""[..], b"\x89PNG\r\n\x1A\n", b"GIF89a", b"\xFF", b"DICM"] {
        assert_eq!(refused(no_jpeg), JpegError::NoStart);
    }
    assert!(matches!(
        refused(b"\xFF\xD8\xFF\xD9"),
        JpegError::UnexpectedMarker {
            marker: 0xD9,
            offset: 2
        }
    ));

    let components = |jpeg: &[u8]| match JpegEncapsulator::new().encapsulate(jpeg) {
        Err(EncapsulateJpegError::Components { components }) => components,
        other => panic!("{other:?}"),
    };
    assert_eq!(components(&waves(8, (9, 9), &[(1, 1); 2]).encode()), 2);
    assert_eq!(components(&waves(8, (9, 9), &[(1, 1); 4]).encode()), 4);
    assert_eq!(components(&lossless(8, 4, 1)), 4);

    let mut extended = waves(8, (9, 9), &FULL);
    extended.baseline = false;
    assert!(matches!(
        JpegEncapsulator::new().encapsulate(&extended.encode()),
        Err(EncapsulateJpegError::ExtendedColor)
    ));

    let mut subsampled = lossless(8, 3, 1);
    let at = subsampled
        .windows(2)
        .position(|two| two == [0xFF, 0xC3])
        .unwrap();
    subsampled[at + 11] = 0x21;
    // More data than an MCU of two samples can need is there.
    let offset = u64::try_from(at + 14).unwrap();
    assert_eq!(refused(&subsampled), JpegError::Subsampled { offset });
}

/// Wherever a file was cut off, it is refused as that, whatever the decoder would make of it.
// Covers: REQ-CODEC-0013
#[test]
fn a_file_cut_off_anywhere_is_refused() {
    let mut in_scans = waves(8, (9, 9), &S420);
    in_scans.scans = vec![vec![0], vec![1, 2]];
    in_scans.restart_interval = 1;
    let mut lines_after = waves(8, (9, 9), &[(1, 1)]);
    lines_after.lines_after_scan = true;
    let files = [
        with(&waves(8, (9, 9), &[(1, 1)]).encode(), &[exif(3)]),
        in_scans.encode(),
        lines_after.encode(),
        lossless(8, 3, 1),
    ];
    for jpeg in files {
        made(&jpeg);
        for len in (0..jpeg.len()).step_by(if cfg!(miri) { 61 } else { 1 }) {
            let codestream_len = u64::try_from(len).unwrap();
            let error = refused(&jpeg[..len]);
            let cut = if len < 2 {
                error == JpegError::NoStart
            } else {
                error == JpegError::NoFrameHeader { codestream_len }
                    || error == JpegError::Truncated { codestream_len }
                    || error == JpegError::NoEnd { codestream_len }
            };
            assert!(cut, "{len} of {}: {error:?}", jpeg.len());
        }
    }
}

/// What the structure of a file shows without decoding it.
// Covers: REQ-CODEC-0013
#[test]
fn a_file_that_cannot_be_decoded_is_refused() {
    let jpeg = gray();
    let find = |code: u8| jpeg.windows(2).position(|two| two == [0xFF, code]).unwrap();
    let (tables, huffman, frame, scan) = (find(0xDB), find(0xC4), find(0xC0), find(0xDA));
    let without = |from: usize, to: usize| [&jpeg[..from], &jpeg[to..]].concat();
    assert!(matches!(
        refused(&without(tables, huffman)),
        JpegError::NoQuantizationTable { destination: 0, .. }
    ));
    assert!(matches!(
        refused(&without(huffman, frame)),
        JpegError::NoHuffmanTable {
            class: 0,
            destination: 0,
            ..
        }
    ));
    assert!(matches!(
        refused(&without(scan, jpeg.len() - 2)),
        JpegError::MissingComponent { component: 1, .. }
    ));
    let twice = [&jpeg[..jpeg.len() - 2], &jpeg[scan..]].concat();
    assert!(matches!(
        refused(&twice),
        JpegError::RepeatedComponent { component: 1, .. }
    ));
    let two_frames = [&jpeg[..scan], &jpeg[frame..]].concat();
    assert!(matches!(
        refused(&two_frames),
        JpegError::UnexpectedMarker { marker: 0xC0, .. }
    ));

    // It claims to be larger than it can be, and nothing is allocated for that.
    let mut large = jpeg.clone();
    large[frame + 5..frame + 9].fill(0xFF);
    assert!(matches!(
        refused(&large),
        JpegError::CannotHold {
            samples: 4_294_836_225,
            ..
        }
    ));
    let mut no_lines = jpeg.clone();
    no_lines[frame + 5..frame + 7].fill(0);
    assert_eq!(refused(&no_lines), JpegError::NoNumberOfLines);

    let mut other_lines = waves(8, (18, 11), &[(1, 1)]);
    other_lines.lines_after_scan = true;
    let mut other_lines = other_lines.encode();
    other_lines[frame + 6] = 12;
    assert!(matches!(
        refused(&other_lines),
        JpegError::LinesRedefined {
            lines: 12,
            redefined: 11,
            ..
        }
    ));

    let exact = lossless(8, 1, 1);
    let at = exact
        .windows(2)
        .position(|two| two == [0xFF, 0xDA])
        .unwrap();
    let interval = [&exact[..at], &segment(0xDD, &[0, 4]), &exact[at..]].concat();
    assert!(matches!(
        refused(&interval),
        JpegError::RestartInterval {
            interval: 4,
            row: 6,
            ..
        }
    ));
}

/// The number of lines that only follows the first scan.
// Covers: REQ-CODEC-0013
#[test]
fn the_number_of_lines_after_the_first_scan_is_resolved() {
    let mut dct = waves(8, (18, 11), &[(1, 1)]);
    dct.lines_after_scan = true;
    let jpeg = dct.encode();
    let read = round_trip(&made(&jpeg).file);
    assert_eq!(number(&read.dataset, tags::ROWS), 11);
    let given = numbers(&[(tags::ROWS, 11)]);
    assert_eq!(
        number(&made_with(&jpeg, given).file.dataset, tags::ROWS),
        11
    );
    assert_eq!(frame(&read), frame(&made(&gray()).file));
}

/// One scan with another selection value makes it the general transfer syntax.
// Covers: REQ-CODEC-0013
#[test]
fn every_scan_has_to_have_the_selection_value_1_for_its_transfer_syntax() {
    let planes = vec![(0..24).collect(), (24..48).collect(), (48..72).collect()];
    let mut encoder = Encoder::new(8, 6, 4, planes);
    encoder.scans = vec![vec![0], vec![1], vec![2]];
    let mut jpeg = encoder.encode();
    assert_eq!(made(&jpeg).file.meta.transfer_syntax_uid(), Some(SV1));
    let last = jpeg
        .windows(2)
        .rposition(|two| two == [0xFF, 0xDA])
        .unwrap();
    // After the length, the number of components, and one of them.
    assert_eq!(jpeg[last + 7], 1);
    jpeg[last + 7] = 2;
    let made = made(&jpeg);
    assert_eq!(
        made.file.meta.transfer_syntax_uid(),
        Some(uids::JPEG_LOSSLESS)
    );
}

mod character_sets {
    use super::*;

    const NAME: Tag = tags::PATIENT_NAME;
    const COMMENTS: Tag = tags::PATIENT_COMMENTS;
    const SEQUENCE: Tag = tags::OTHER_PATIENT_I_DS_SEQUENCE;
    const REQUEST: Tag = tags::REQUEST_ATTRIBUTES_SEQUENCE;
    const REASON: Tag = tags::REASON_FOR_THE_REQUESTED_PROCEDURE;

    fn set_in(charset: SpecificCharacterSet, values: &[(Tag, &str)]) -> Dataset<'static> {
        let mut set = Dataset::new();
        set.set_character_set(charset).unwrap();
        for (tag, value) in values {
            set.set_str(*tag, value).unwrap();
        }
        set
    }

    fn with_item(
        mut set: Dataset<'static>,
        sequence: Tag,
        tag: Tag,
        value: &str,
    ) -> Dataset<'static> {
        let item = set.push_item(sequence, Dataset::new()).unwrap();
        item.set_str(tag, value).unwrap();
        if sequence == SEQUENCE {
            item.set_str(tags::TYPE_OF_PATIENT_ID, "TEXT").unwrap();
        }
        set
    }

    fn merged<'a>(
        source: &'a Dataset<'a>,
        given: Dataset<'a>,
        jpeg: &'a [u8],
    ) -> Result<DicomFile<'a>, EncapsulateJpegError> {
        let encapsulator = JpegEncapsulator::new().with_patient_and_study_of(source);
        Ok(encapsulator.with_attributes(given).encapsulate(jpeg)?.file)
    }

    fn declared(file: &DicomFile<'_>) -> Option<String> {
        let set = &file.dataset;
        set.get(tags::SPECIFIC_CHARACTER_SET)
            .map(|_| text(set, tags::SPECIFIC_CHARACTER_SET))
    }

    use SpecificCharacterSet as Set;

    // Covers: REQ-CODEC-0013
    #[test]
    fn texts_in_two_sets_are_converted_to_unicode() {
        let jpeg = gray();
        let greek = [(COMMENTS, "Ωμέγα"), (tags::PATIENT_ID, "Ψ1")];
        for (own, name) in [
            (Set::IsoIr100, "Müller^Jörg"),
            (
                Set::from_value(b"\\ISO 2022 IR 87"),
                "Yamada^Tarou=山田^太郎=やまだ^たろう",
            ),
            (Set::Gb18030, "王^小东"),
            // Its bytes are ASCII, and mean something else.
            (Set::IsoIr13, "ﾔﾏﾀﾞ^ﾀﾛｳ"),
        ] {
            let source = with_item(
                set_in(Set::IsoIr126, &greek),
                SEQUENCE,
                tags::PATIENT_ID,
                "Σ2",
            );
            let given = with_item(set_in(own, &[(NAME, name)]), REQUEST, REASON, name);
            let file = round_trip(&merged(&source, given, &jpeg).unwrap());
            let set = &file.dataset;
            assert_eq!(declared(&file).as_deref(), Some("ISO_IR 192"));
            assert_eq!(text(set, NAME), name);
            assert_eq!(text(set, COMMENTS), "Ωμέγα");
            assert_eq!(text(set, tags::PATIENT_ID), "Ψ1");
            assert_eq!(text(set.item(SEQUENCE, 0).unwrap(), tags::PATIENT_ID), "Σ2");
            assert_eq!(text(set.item(REQUEST, 0).unwrap(), REASON), name);
        }
    }

    /// Only an item has a text that depends on the set.
    // Covers: REQ-CODEC-0013
    #[test]
    fn a_text_in_an_item_counts() {
        let jpeg = gray();
        let source = with_item(set_in(Set::IsoIr100, &[]), SEQUENCE, tags::PATIENT_ID, "Ü");
        let given = set_in(Set::IsoIr126, &[(NAME, "Ω")]);
        let file = round_trip(&merged(&source, given, &jpeg).unwrap());
        assert_eq!(declared(&file).as_deref(), Some("ISO_IR 192"));
        let item = file.dataset.item(SEQUENCE, 0).unwrap();
        assert_eq!(text(item, tags::PATIENT_ID), "Ü");
        assert_eq!(text(&file.dataset, NAME), "Ω");
    }

    // Covers: REQ-CODEC-0013
    #[test]
    fn bytes_stay_where_one_set_reads_them_all() {
        let jpeg = gray();
        let latin = set_in(Set::IsoIr100, &[(COMMENTS, "schläft")]);
        let ascii = [(NAME, "Doe^John")];
        for (source, given, expected) in [
            // Both the same.
            (
                latin.clone(),
                set_in(Set::IsoIr100, &[(NAME, "Ü")]),
                Some("ISO_IR 100"),
            ),
            // One has ASCII only, declared as something else or not at all.
            (
                latin.clone(),
                set_in(Set::Default, &ascii),
                Some("ISO_IR 100"),
            ),
            (
                latin.clone(),
                set_in(Set::IsoIr192, &ascii),
                Some("ISO_IR 100"),
            ),
            (
                latin.clone(),
                set_in(Set::IsoIr13, &ascii),
                Some("ISO_IR 100"),
            ),
            (
                set_in(Set::Default, &[(COMMENTS, "a")]),
                set_in(Set::IsoIr126, &[(NAME, "Ω")]),
                Some("ISO_IR 126"),
            ),
            (
                set_in(Set::IsoIr100, &[(COMMENTS, "a")]),
                set_in(Set::Default, &ascii),
                Some("ISO_IR 100"),
            ),
            (
                set_in(Set::Default, &[(COMMENTS, "a")]),
                set_in(Set::Default, &ascii),
                None,
            ),
        ] {
            let file = round_trip(&merged(&source, given.clone(), &jpeg).unwrap());
            assert_eq!(declared(&file).as_deref(), expected);
            for (part, tag) in [(&source, COMMENTS), (&given, NAME)] {
                let bytes =
                    |set: &Dataset<'_>| set.get(tag).unwrap().value_bytes().unwrap().to_vec();
                assert_eq!(bytes(&file.dataset), bytes(part), "{tag}");
            }
        }
    }

    /// In ISO-IR 13 the bytes 5C and 7E are a yen sign and an overline.
    // Covers: REQ-CODEC-0013
    #[test]
    fn bytes_that_are_ascii_can_mean_something_else() {
        let jpeg = gray();
        let source = set_in(Set::IsoIr13, &[(COMMENTS, "¥100‾")]);
        assert!(
            source
                .get(COMMENTS)
                .unwrap()
                .value_bytes()
                .unwrap()
                .is_ascii()
        );
        let given = set_in(Set::Default, &[(tags::STUDY_COMMENTS, "a~b")]);
        let file = round_trip(&merged(&source, given, &jpeg).unwrap());
        assert_eq!(declared(&file).as_deref(), Some("ISO_IR 192"));
        assert_eq!(text(&file.dataset, COMMENTS), "¥100‾");
        assert_eq!(text(&file.dataset, tags::STUDY_COMMENTS), "a~b");
    }

    /// A character set given alone is that of the texts given, which are none.
    // Covers: REQ-CODEC-0013
    #[test]
    fn a_set_given_does_not_relabel_the_other_texts() {
        let jpeg = gray();
        let source = set_in(Set::IsoIr100, &[(NAME, "Müller")]);
        for given in [Set::IsoIr192, Set::IsoIr126] {
            let file = round_trip(&merged(&source, set_in(given, &[]), &jpeg).unwrap());
            assert_eq!(declared(&file).as_deref(), Some("ISO_IR 100"));
            assert_eq!(text(&file.dataset, NAME), "Müller");
        }
        // Without another data set it is what the instance says.
        let made = made_with(&jpeg, set_in(Set::IsoIr192, &[]));
        assert_eq!(declared(&made.file).as_deref(), Some("ISO_IR 192"));
    }

    /// An item with a set of its own keeps it, and its bytes, also where all else is converted.
    // Covers: REQ-CODEC-0013
    #[test]
    fn an_item_with_its_own_set_stays_as_it_is() {
        let jpeg = gray();
        let mut source = set_in(Set::IsoIr100, &[(COMMENTS, "schläft")]);
        let item = set_in(
            Set::IsoIr144,
            &[
                (tags::PATIENT_ID, "Жук"),
                (tags::TYPE_OF_PATIENT_ID, "TEXT"),
            ],
        );
        source.push_item(SEQUENCE, item.clone()).unwrap();
        for (name, expected) in [("Ω", "ISO_IR 192"), ("O", "ISO_IR 100")] {
            let given = set_in(Set::IsoIr126, &[(NAME, name)]);
            let file = round_trip(&merged(&source, given, &jpeg).unwrap());
            assert_eq!(declared(&file).as_deref(), Some(expected));
            assert_eq!(text(&file.dataset, COMMENTS), "schläft");
            let there = file.dataset.item(SEQUENCE, 0).unwrap();
            assert_eq!(there.character_set(), Set::IsoIr144);
            assert_eq!(text(there, tags::PATIENT_ID), "Жук");
            let bytes = |set: &Dataset<'_>| {
                let element = set.get(tags::PATIENT_ID).unwrap();
                element.value_bytes().unwrap().trim_ascii_end().to_vec()
            };
            assert_eq!(bytes(there), bytes(&item));
        }
    }

    /// The Patient ID is compared as it reads, not by its bytes.
    // Covers: REQ-CODEC-0013
    #[test]
    fn one_patient_id_can_be_in_two_sets() {
        let id = tags::PATIENT_ID;
        let (latin, unicode) = (Set::IsoIr100, Set::IsoIr192);
        for (one, other) in [(latin, unicode), (unicode, latin)] {
            let source = set_in(one, &[(id, "Ü1")]);
            assert_eq!(
                common(&source, set_in(other, &[(id, "Ü1")]), id).unwrap(),
                "Ü1"
            );
            assert_eq!(common(&source, set_in(other, &[(id, "Ä1")]), id), Err(id));
        }
        // The same byte is another letter.
        let raw = |set: Set| {
            let mut set = set_in(set, &[]);
            set.insert(DataElement::bytes(id, Vr::Lo, &b"\xD9"[..]));
            set
        };
        assert_eq!(common(&raw(Set::IsoIr100), raw(Set::IsoIr126), id), Err(id));

        // One that cannot be read is the same if its bytes and its set are.
        let jpeg = gray();
        let undeclared = raw(Set::Default);
        let file = merged(&undeclared, undeclared.clone(), &jpeg).unwrap();
        assert_eq!(file.dataset.get(id), undeclared.get(id));
        for (source, given) in [
            (undeclared.clone(), set_in(latin, &[(id, "1")])),
            (set_in(latin, &[(id, "1")]), undeclared),
        ] {
            let result = merged(&source, given, &jpeg);
            assert!(matches!(result, Err(EncapsulateJpegError::Text { tag, .. }) if tag == id));
        }
    }

    /// The library knows neither, and cannot tell that both are the same but by the name.
    // Covers: REQ-CODEC-0013
    #[test]
    fn unknown_sets_are_the_same_if_they_have_the_same_name() {
        let jpeg = gray();
        let unknown = |term: &'static [u8], tag: Tag| {
            let mut set = Dataset::new();
            set.insert(DataElement::bytes(
                tags::SPECIFIC_CHARACTER_SET,
                Vr::Cs,
                term,
            ));
            set.insert(DataElement::bytes(tag, Vr::Lo, &b"\xC4\xD6"[..]));
            assert!(!set.character_set().is_supported());
            set
        };
        let source = unknown(b"ISO_IR 999", COMMENTS);
        let file = merged(&source, unknown(b"ISO_IR 999", NAME), &jpeg).unwrap();
        assert_eq!(file.dataset.get(COMMENTS), source.get(COMMENTS));
        let charset = tags::SPECIFIC_CHARACTER_SET;
        assert_eq!(file.dataset.get(charset), source.get(charset));
        let result = merged(&source, unknown(b"ISO_IR 998", NAME), &jpeg);
        assert!(
            matches!(result, Err(EncapsulateJpegError::Text { .. })),
            "{result:?}"
        );
    }

    /// An empty character set is that of the default repertoire, as none is.
    // Covers: REQ-CODEC-0013
    #[test]
    fn an_empty_set_is_the_default_one() {
        let jpeg = gray();
        let empty = |tag: Tag, value: &'static [u8]| {
            let mut set = Dataset::new();
            for value in [&b""[..], b"  "] {
                set.insert(DataElement::bytes(
                    tags::SPECIFIC_CHARACTER_SET,
                    Vr::Cs,
                    value,
                ));
                assert_eq!(set.character_set(), Set::Default);
            }
            let vr = if tag == NAME { Vr::Pn } else { Vr::Lt };
            set.insert(DataElement::bytes(tag, vr, value));
            set
        };
        // Beside Latin text, both ways.
        let latin = set_in(Set::IsoIr100, &[(COMMENTS, "schläft")]);
        let file = round_trip(&merged(&latin, empty(NAME, b"Doe"), &jpeg).unwrap());
        assert_eq!(declared(&file).as_deref(), Some("ISO_IR 100"));
        assert_eq!(text(&file.dataset, COMMENTS), "schläft");
        // Alone, and with a byte that it does not have: it is not read as something else.
        let source = empty(COMMENTS, b"\xE4");
        let file = merged(&source, empty(NAME, b"Doe"), &jpeg).unwrap();
        assert_eq!(declared(&file), None);
        assert_eq!(file.dataset.character_set(), Set::Default);
        assert_eq!(file.dataset.get(COMMENTS), source.get(COMMENTS));
        let result = merged(&source, set_in(Set::IsoIr100, &[(NAME, "Ü")]), &jpeg);
        assert!(matches!(
            result,
            Err(EncapsulateJpegError::Text { tag: COMMENTS, .. })
        ));
    }

    // Covers: REQ-CODEC-0013
    #[test]
    fn a_text_that_cannot_be_read_is_an_error_only_where_it_is_converted() {
        let jpeg = gray();
        let mut undeclared = set_in(Set::Default, &[]);
        undeclared.insert(DataElement::bytes(NAME, Vr::Pn, &b"M\xFCller"[..]));
        let mut unsupported = undeclared.clone();
        let term = DataElement::bytes(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, &b"ISO_IR 999"[..]);
        unsupported.insert(term);

        for source in [&undeclared, &unsupported] {
            let given = set_in(Set::IsoIr126, &[(COMMENTS, "Ω")]);
            match merged(source, given, &jpeg) {
                Err(EncapsulateJpegError::Text { tag, source }) => {
                    assert_eq!(tag, NAME);
                    assert!(matches!(
                        source,
                        ValueError::InvalidEncoding { .. } | ValueError::UnsupportedCharacterSet
                    ));
                }
                other => panic!("{other:?}"),
            }
            // Nothing is converted for what has no text, and the validator is to find it.
            let given = texts(&[(tags::STUDY_DATE, "20260101")]);
            let file = merged(source, given, &jpeg).unwrap();
            assert_eq!(file.dataset.get(NAME), source.get(NAME));
            assert_eq!(file.dataset.character_set(), source.character_set());
        }
        let file = merged(&undeclared, set_in(Set::Default, &[(COMMENTS, "a")]), &jpeg).unwrap();
        assert!(
            cfg!(miri)
                || validate_file(&file).findings.iter().any(|finding| {
                    finding.severity >= Severity::Warning
                        && finding.path.to_string().contains("(0010,0010)")
                })
        );
    }
}

/// Checks what holds of any bytes: there is a file that the writer takes, or an error; and what decodes
/// has the same samples in it.
fn check_any(jpeg: &[u8]) {
    for metadata in [JpegMetadata::Kept, JpegMetadata::Removed] {
        let encapsulator = JpegEncapsulator::new().with_metadata(metadata);
        let Ok(made) = encapsulator.encapsulate(jpeg) else {
            continue;
        };
        let codestream = fragment(&made.file);
        assert!(codestream.len() <= jpeg.len() && codestream.ends_with(&[0xFF, 0xD9]));
        let again = encapsulator.encapsulate(codestream).unwrap();
        assert_eq!(fragment(&again.file), codestream);
        let syntax = made.file.meta.transfer_syntax().unwrap();
        let written = write_file(&made.file, syntax, WriteOptions::new()).unwrap();
        let read = read_file(&written.bytes).unwrap();
        assert!(fragment(&read).starts_with(codestream));
    }
}

/// The seeds of the decoder's tests, each as it is and with every byte of its headers changed.
fn samples() -> Vec<Vec<u8>> {
    let marked = with(&color(&S420), &[jfif(), exif(6), segment(0xFE, b"comment")]);
    let seeds = [seeds(), dct_seeds()].concat();
    let mut all: Vec<Vec<u8>> = seeds.into_iter().map(|(_, stream)| stream).collect();
    all.push(marked);
    all
}

/// What the decoder takes is not refused, but for what the standard does not permit.
// Covers: REQ-CODEC-0013
#[test]
fn the_seeds_of_the_decoder_are_taken_or_refused_as_they_should() {
    for (name, stream) in [seeds(), dct_seeds()].concat() {
        check_any(&stream);
        let taken = JpegEncapsulator::new().encapsulate(&stream);
        let refused = name.contains("early") || name.contains("two-components");
        assert_eq!(taken.is_err(), refused, "{name}: {taken:?}");
    }
}

proptest! {
    #![proptest_config(proptest_config(256, 4))]

    // Covers: REQ-CODEC-0013
    #[test]
    fn any_bytes_are_taken_or_refused(
        bytes in vec(prop_oneof![3 => any::<u8>(), 2 => Just(0xFF), 1 => select(vec![0xD8, 0xD9, 0xDA, 0xC0, 0xE1])], 0..200),
        start in any::<bool>(),
    ) {
        let bytes = if start { [&[0xFF, 0xD8], &bytes[..]].concat() } else { bytes };
        check_any(&bytes);
    }

    // Covers: REQ-CODEC-0013
    #[test]
    fn a_damaged_file_is_taken_or_refused(
        jpeg in select(samples()),
        damage in vec((any::<Index>(), any::<u8>()), 1..4),
        cut in proptest::option::weighted(0.2, any::<Index>()),
        repeated in proptest::option::weighted(0.2, (any::<Index>(), any::<Index>())),
    ) {
        let mut jpeg = jpeg;
        for (at, byte) in damage {
            let at = at.index(jpeg.len());
            jpeg[at] = byte;
        }
        if let Some((one, other)) = repeated {
            let (one, other) = (one.index(jpeg.len()), other.index(jpeg.len()));
            let part = jpeg[one.min(other)..one.max(other)].to_vec();
            jpeg.splice(one..one, part);
        }
        if let Some(cut) = cut {
            jpeg.truncate(cut.index(jpeg.len()));
        }
        check_any(&jpeg);
    }

    /// Any Exif data, with a right start in most cases.
    // Covers: REQ-CODEC-0013
    #[test]
    fn any_exif_data_is_no_error(
        start in select(vec![&b"MM\0\x2A\0\0\0\x08"[..], b"II\x2A\0\x08\0\0\0", b"II\x2A\0", b""]),
        rest in vec(prop_oneof![any::<u8>(), select(vec![0_u8, 1, 3, 6, 0x12, 0xFF])], 0..60),
    ) {
        let jpeg = with(&gray(), &[segment(0xE1, &[b"Exif\0\0", start, &rest].concat())]);
        let made = made(&jpeg);
        let kept = matches!(made.issues[0], EncapsulateJpegIssue::MetadataKept { .. });
        prop_assert!(kept);
        for issue in &made.issues[1..] {
            let turned = matches!(issue, EncapsulateJpegIssue::Orientation { value: 2..=8 });
            prop_assert!(turned);
        }
    }
}
