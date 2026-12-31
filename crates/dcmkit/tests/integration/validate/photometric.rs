//! The Photometric Interpretation the transfer syntax allows (REQ-VAL-0009; `V0403`, PS3.5 §8.2), and
//! the US Image Module (`V0404`, PS3.3 §C.8.5.6.1.2), on data sets and files built in memory. What is
//! allowed is stated here from the standard's text, not taken from the library's tables.

use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{ByteOrder, ENCAPSULATED, TransferSyntax};
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredValue, DicomFile, EncapsulatedPixelData, FileMeta,
    Value,
};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file_with, write_file};
use dcmkit::validate::{
    Finding, Rule, Severity, ValidateOptions, validate_file, validate_file_with, validate_with,
};
use proptest::prelude::*;

/// The Defined Terms of PS3.3 §C.7.6.3.1.2, the retired ones included.
const TERMS: [&str; 14] = [
    "MONOCHROME1",
    "MONOCHROME2",
    "PALETTE COLOR",
    "RGB",
    "HSV",
    "ARGB",
    "CMYK",
    "YBR_FULL",
    "YBR_FULL_422",
    "YBR_PARTIAL_422",
    "YBR_PARTIAL_420",
    "YBR_ICT",
    "YBR_RCT",
    "XYB",
];

const GRAY: &[&str] = &["MONOCHROME1", "MONOCHROME2"];
const LOSSLESS: &[&str] = &["PALETTE COLOR", "RGB", "YBR_FULL"];
const JPEG_2000_LOSSLESS: &[&str] = &["PALETTE COLOR", "RGB", "YBR_FULL", "YBR_RCT"];
const JPEG_2000: &[&str] = &["RGB", "YBR_FULL", "YBR_RCT", "YBR_ICT"];
const VIDEO: &[&str] = &["YBR_PARTIAL_420"];
const MPEG2: &[&str] = &["YBR_PARTIAL_420", "MONOCHROME2"];

/// What PS3.5 §8.2 allows under each encapsulated transfer syntax it speaks of.
const ALLOWED: [(&str, &[&[&str]]); 31] = [
    // Table 8.2.1-1.
    (uids::JPEG_BASELINE8_BIT, &[GRAY, &["YBR_FULL_422", "RGB"]]),
    (uids::JPEG_EXTENDED12_BIT, &[GRAY]),
    // Table 8.2.1-2.
    (uids::JPEG_LOSSLESS, &[GRAY, LOSSLESS]),
    (uids::JPEG_LOSSLESS_SV1, &[GRAY, LOSSLESS]),
    // Table 8.2.2-1.
    (uids::RLE_LOSSLESS, &[GRAY, LOSSLESS]),
    // Table 8.2.3-1.
    (uids::JPEGLS_LOSSLESS, &[GRAY, LOSSLESS]),
    (uids::JPEGLS_NEAR_LOSSLESS, &[GRAY, &["RGB", "YBR_FULL"]]),
    // Table 8.2.4-1.
    (uids::JPEG2000_LOSSLESS, &[GRAY, JPEG_2000_LOSSLESS]),
    (uids::JPEG2000, &[GRAY, JPEG_2000]),
    // Table 8.2.14-1.
    (uids::HTJ2K_LOSSLESS, &[GRAY, JPEG_2000_LOSSLESS]),
    (uids::HTJ2K_LOSSLESS_RPCL, &[GRAY, JPEG_2000_LOSSLESS]),
    (uids::HTJ2K, &[GRAY, JPEG_2000]),
    // Table 8.2.15-1.
    (uids::JPEGXL_LOSSLESS, &[GRAY, &["XYB", "YBR_RCT", "RGB"]]),
    (uids::JPEGXL, &[GRAY, &["XYB", "YBR_RCT", "RGB"]]),
    (
        uids::JPEGXLJPEG_RECOMPRESSION,
        &[&["MONOCHROME2", "YBR_FULL_422", "XYB", "RGB"]],
    ),
    // §8.2.5 and §8.2.6, by Table 8.2.5-1.
    (uids::MPEG2MPML, &[MPEG2]),
    (uids::MPEG2MPMLF, &[MPEG2]),
    (uids::MPEG2MPHL, &[MPEG2]),
    (uids::MPEG2MPHLF, &[MPEG2]),
    // §8.2.7.
    (uids::MPEG4HP41, &[VIDEO]),
    (uids::MPEG4HP41F, &[VIDEO]),
    (uids::MPEG4HP41BD, &[VIDEO]),
    (uids::MPEG4HP41BDF, &[VIDEO]),
    // §8.2.8.
    (uids::MPEG4HP422D, &[VIDEO]),
    (uids::MPEG4HP422DF, &[VIDEO]),
    (uids::MPEG4HP423D, &[VIDEO]),
    (uids::MPEG4HP423DF, &[VIDEO]),
    // §8.2.9.
    (uids::MPEG4HP42STEREO, &[VIDEO]),
    (uids::MPEG4HP42STEREOF, &[VIDEO]),
    // §8.2.10 and §8.2.11.
    (uids::HEVCMP51, &[VIDEO]),
    (uids::HEVCM10P51, &[VIDEO]),
];

const NATIVE: [TransferSyntax; 5] = [
    TransferSyntax::ImplicitVrLittleEndian,
    TransferSyntax::ExplicitVrLittleEndian,
    TransferSyntax::ExplicitVrBigEndian,
    TransferSyntax::DeflatedExplicitVrLittleEndian,
    TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData,
];

fn syntax(uid: &str) -> TransferSyntax {
    TransferSyntax::from_uid(uid).expect("a transfer syntax the library knows")
}

fn fragments() -> DataElement<'static> {
    DataElement::encapsulated_pixel_data(EncapsulatedPixelData::new(vec![0], vec![vec![0; 4]]))
}

fn bytes() -> DataElement<'static> {
    DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![0; 4])
}

/// A data set or item of `photometric`, and of `pixel_data` if any.
fn image(photometric: &str, pixel_data: Option<DataElement<'static>>) -> Dataset<'static> {
    let mut image = Dataset::new();
    image
        .set_str(tags::PHOTOMETRIC_INTERPRETATION, photometric)
        .expect("a CS");
    if let Some(pixel_data) = pixel_data {
        image.insert(pixel_data);
    }
    image
}

/// The image of `photometric` with Pixel Data as `syntax` has it.
fn image_in(photometric: &str, syntax: TransferSyntax) -> Dataset<'static> {
    let pixel_data = if syntax.is_encapsulated() {
        fragments()
    } else {
        bytes()
    };
    image(photometric, Some(pixel_data))
}

/// `dataset` with `item` as its icon.
fn with_icon(mut dataset: Dataset<'static>, item: Dataset<'static>) -> Dataset<'static> {
    dataset.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![item]));
    dataset
}

/// The V0403 and V0404 findings of `findings`.
fn photometric(findings: Vec<Finding>) -> Vec<Finding> {
    findings
        .into_iter()
        .filter(|finding| matches!(finding.rule.number(), 403 | 404))
        .collect()
}

/// The V0403 and V0404 findings of `dataset` under `syntax`.
fn found(dataset: &Dataset<'_>, syntax: Option<TransferSyntax>) -> Vec<Finding> {
    let mut options = ValidateOptions::new();
    options.transfer_syntax = syntax;
    photometric(validate_with(dataset, &options).findings)
}

/// Their rules.
fn rules(dataset: &Dataset<'_>, syntax: Option<TransferSyntax>) -> Vec<u16> {
    found(dataset, syntax)
        .iter()
        .map(|finding| finding.rule.number())
        .collect()
}

#[test]
fn the_rules_are_errors_with_their_clauses() {
    // Covers: REQ-VAL-0009, REQ-VAL-0007
    for (rule, text, clause) in [
        (Rule::PhotometricNotForTransferSyntax, "V0403", "PS3.5 §8.2"),
        (
            Rule::PhotometricNotForUltrasound,
            "V0404",
            "PS3.3 §C.8.5.6.1.2",
        ),
    ] {
        assert_eq!(rule.to_string(), text);
        assert_eq!(rule.severity(), Severity::Error);
        assert_eq!(rule.clause(), clause);
        assert!(Rule::ALL.contains(&rule));
    }
}

#[test]
fn each_transfer_syntax_allows_the_values_of_its_table_and_no_other_standard_one() {
    // Covers: REQ-VAL-0009
    for (uid, allowed) in ALLOWED {
        let allowed = allowed.concat();
        for term in TERMS {
            let expected: &[u16] = if allowed.contains(&term) { &[] } else { &[403] };
            let syntax = syntax(uid);
            assert_eq!(
                rules(&image_in(term, syntax), Some(syntax)),
                expected,
                "{uid}: {term}"
            );
        }
    }
}

#[test]
fn a_transfer_syntax_the_standard_gives_no_values_for_allows_any() {
    // Covers: REQ-VAL-0009
    let without: Vec<&str> = ENCAPSULATED
        .iter()
        .copied()
        .filter(|uid| ALLOWED.iter().all(|(known, _)| known != uid))
        .collect();
    assert_eq!(without.len() + ALLOWED.len(), ENCAPSULATED.len());
    for uid in [
        uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
        uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
        uids::JPEG_EXTENDED35,
        uids::JPEG2000MC,
    ] {
        assert!(without.contains(&uid), "{uid}");
    }
    for uid in without {
        for term in TERMS {
            let dataset = image_in(term, syntax(uid));
            assert!(
                found(&dataset, Some(syntax(uid))).is_empty(),
                "{uid}: {term}"
            );
        }
    }
}

#[test]
fn native_pixel_data_allows_all_but_three() {
    // Covers: REQ-VAL-0009
    for syntax in NATIVE {
        for term in TERMS {
            let forbidden = ["YBR_RCT", "YBR_ICT", "YBR_PARTIAL_420"].contains(&term);
            let expected: &[u16] = if forbidden { &[403] } else { &[] };
            assert_eq!(
                rules(&image_in(term, syntax), Some(syntax)),
                expected,
                "{syntax:?}: {term}"
            );
        }
    }
}

#[test]
fn the_message_names_the_value_the_transfer_syntax_and_what_is_allowed() {
    // Covers: REQ-VAL-0009, REQ-VAL-0007
    let message = |term: &str, syntax: TransferSyntax| {
        let found = found(&image_in(term, syntax), Some(syntax));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path.to_string(), "(0028,0004)");
        assert_eq!(found[0].module, None);
        found[0].message.clone()
    };
    assert_eq!(
        message("YBR_FULL", syntax(uids::JPEG_BASELINE8_BIT)),
        "Photometric Interpretation (0028,0004) \"YBR_FULL\" is not allowed under JPEG Baseline \
         (Process 1): PS3.5 Table 8.2.1-1 allows MONOCHROME1, MONOCHROME2, YBR_FULL_422, RGB"
    );
    assert_eq!(
        message("RGB", syntax(uids::HEVCMP51)),
        "Photometric Interpretation (0028,0004) \"RGB\" is not allowed under HEVC/H.265 Main \
         Profile / Level 5.1: PS3.5 §8.2.10 allows YBR_PARTIAL_420"
    );
    assert_eq!(
        message("YBR_ICT", TransferSyntax::ImplicitVrLittleEndian),
        "Photometric Interpretation (0028,0004) \"YBR_ICT\" is not allowed for native Pixel Data \
         (Implicit VR Little Endian): PS3.5 §8.2 allows any value but YBR_RCT, YBR_ICT, \
         YBR_PARTIAL_420"
    );
}

#[test]
fn an_item_is_checked_by_the_form_of_its_own_pixel_data() {
    // Covers: REQ-VAL-0009
    let jpeg = Some(syntax(uids::JPEG_BASELINE8_BIT));
    let nested = |item: Dataset<'static>| with_icon(image("RGB", Some(fragments())), item);
    // Fragments: the transfer syntax's table.
    let forbidden = nested(image("YBR_FULL", Some(fragments())));
    let findings = found(&forbidden, jpeg);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0].rule, Rule::PhotometricNotForTransferSyntax);
    assert_eq!(findings[0].path.to_string(), "(0088,0200)[0].(0028,0004)");
    assert!(found(&nested(image("YBR_FULL_422", Some(fragments()))), jpeg).is_empty());
    // Native, under the same transfer syntax: the native rule.
    assert!(found(&nested(image("YBR_FULL", Some(bytes()))), jpeg).is_empty());
    assert!(found(&nested(image("PALETTE COLOR", Some(bytes()))), jpeg).is_empty());
    let native = nested(image("YBR_RCT", Some(bytes())));
    let findings = found(&native, jpeg);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert!(
        findings[0]
            .message
            .contains("is not allowed for native Pixel Data: PS3.5 §8.2"),
        "{}",
        findings[0].message
    );
    // An item without Pixel Data is not checked, nor what an unknown transfer syntax encodes.
    assert!(found(&nested(image("YBR_RCT", None)), jpeg).is_empty());
    let icon = |form: DataElement<'static>| with_icon(Dataset::new(), image("YBR_RCT", Some(form)));
    assert_eq!(rules(&icon(bytes()), None), [403]);
    assert!(rules(&icon(fragments()), None).is_empty());
    // Deeper.
    let deeper = with_icon(Dataset::new(), icon(bytes()));
    assert_eq!(
        found(&deeper, None)[0].path.to_string(),
        "(0088,0200)[0].(0088,0200)[0].(0028,0004)"
    );
}

#[test]
fn without_a_transfer_syntax_only_native_pixel_data_is_checked() {
    // Covers: REQ-VAL-0009
    for term in TERMS {
        let forbidden = ["YBR_RCT", "YBR_ICT", "YBR_PARTIAL_420"].contains(&term);
        let expected: &[u16] = if forbidden { &[403] } else { &[] };
        assert_eq!(rules(&image(term, Some(bytes())), None), expected, "{term}");
        // What fragments may be, the transfer syntax would say.
        assert!(found(&image(term, Some(fragments())), None).is_empty());
    }
    let native = image("YBR_RCT", Some(bytes()));
    assert_eq!(
        found(&native, None)[0].message,
        "Photometric Interpretation (0028,0004) \"YBR_RCT\" is not allowed for native Pixel Data: \
         PS3.5 §8.2 allows any value but YBR_RCT, YBR_ICT, YBR_PARTIAL_420"
    );
    // The form of Pixel Data that was not read is not known.
    let header = ValidateOptions::new().with_stopped_before(tags::PIXEL_DATA);
    let report = validate_with(&image("YBR_RCT", None), &header);
    assert!(photometric(report.findings).is_empty());
}

#[test]
fn a_bare_data_set_in_native_pixel_data_is_checked() {
    // Covers: REQ-VAL-0009
    for (term, expected) in [("YBR_RCT", 1), ("RGB", 0)] {
        let bare = DicomFile::new(FileMeta::default(), image(term, Some(bytes())));
        assert_eq!(bare.meta.transfer_syntax(), None);
        assert_eq!(photometric(validate_file(&bare).findings).len(), expected);
    }
}

#[test]
fn a_data_set_without_pixel_data_is_not_checked() {
    // Covers: REQ-VAL-0009
    assert!(found(&image("YBR_ICT", None), None).is_empty());
    for uid in [uids::JPEG_BASELINE8_BIT, uids::EXPLICIT_VR_LITTLE_ENDIAN] {
        assert!(found(&image("YBR_ICT", None), Some(syntax(uid))).is_empty());
    }
}

#[test]
fn at_the_top_level_the_transfer_syntax_says_the_form() {
    // Covers: REQ-VAL-0009
    // PS3.5 §A.4: a data set's own Pixel Data is encapsulated in an encapsulated transfer syntax. A
    // defined-length sequence of fragments reads as bytes.
    let jpeg = Some(syntax(uids::JPEG_BASELINE8_BIT));
    assert_eq!(rules(&image("YBR_FULL", Some(bytes())), jpeg), [403]);
}

#[test]
fn a_header_is_checked_by_its_transfer_syntax() {
    // Covers: REQ-VAL-0009
    let syntax = syntax(uids::JPEG_BASELINE8_BIT);
    // One that another library read.
    let options = ValidateOptions::new()
        .with_transfer_syntax(syntax)
        .with_stopped_before(tags::PIXEL_DATA);
    let header = image("YBR_FULL", None);
    let findings = photometric(validate_with(&header, &options).findings);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    let allowed = image("YBR_FULL_422", None);
    assert!(photometric(validate_with(&allowed, &options).findings).is_empty());

    // One the parser marked, its transfer syntax that of its File Meta Information.
    let mut image = image("YBR_FULL", Some(fragments()));
    image
        .set_str(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .unwrap();
    image
        .set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")
        .unwrap();
    let file = DicomFile::new(FileMeta::default(), image);
    let bytes = write_file(&file, syntax, WriteOptions::new())
        .expect("writes")
        .bytes;
    for options in [
        ReadOptions::new(),
        ReadOptions::new().with_stop_before(tags::PIXEL_DATA),
    ] {
        let read = read_file_with(&bytes, options).expect("reads");
        assert_eq!(photometric(validate_file(&read).findings).len(), 1);
        // A transfer syntax of the options wins.
        let lossless = ValidateOptions::new()
            .with_transfer_syntax(TransferSyntax::from_uid(uids::JPEG_LOSSLESS_SV1).unwrap());
        assert!(photometric(validate_file_with(&read, &lossless).findings).is_empty());
    }
}

#[test]
fn a_value_that_is_not_the_standards_is_not_judged() {
    // Covers: REQ-VAL-0009
    let jpeg = Some(syntax(uids::JPEG_BASELINE8_BIT));
    let with_value = |vr: Vr, value: &[u8]| {
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::bytes(
            tags::PHOTOMETRIC_INTERPRETATION,
            vr,
            value.to_vec(),
        ));
        dataset.insert(fragments());
        dataset
    };
    for value in [
        &b""[..],
        b"  ",
        b"ACME_COLOR",
        b"YBR_FUL",
        b"ybr_full",
        b"YBR_FULL\\YBR_FULL",
        b"\xFF\xFE",
    ] {
        assert!(
            rules(&with_value(Vr::Cs, value), jpeg).is_empty(),
            "{value:?}"
        );
    }
    assert!(rules(&with_value(Vr::Un, b"YBR_FULL"), jpeg).is_empty());
    // The padding is no part of the value.
    for value in [&b"YBR_FULL"[..], b" YBR_FULL ", b"YBR_FULL\0\0"] {
        assert_eq!(rules(&with_value(Vr::Cs, value), jpeg), [403], "{value:?}");
    }
    // A misspelled value is a V0402 where there is an IOD.
    let mut dataset = with_value(Vr::Cs, b"YBR_FUL");
    dataset
        .set_str(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .unwrap();
    let options = ValidateOptions::new().with_transfer_syntax(syntax(uids::JPEG_BASELINE8_BIT));
    let report = validate_with(&dataset, &options);
    assert!(
        report
            .findings
            .iter()
            .any(|finding| finding.rule == Rule::NotDefinedTerm)
    );
}

#[test]
fn an_unread_value_counts_as_there() {
    // Covers: REQ-VAL-0009
    let deferred = |tag, vr| {
        let range = ByteRange {
            offset: 0,
            length: 8,
        };
        let value = DeferredValue::new(range, ByteOrder::LittleEndian);
        DataElement::new(tag, vr, Value::Deferred(value))
    };
    // Pixel Data left unread is there.
    let native = image("YBR_RCT", Some(deferred(tags::PIXEL_DATA, Vr::Ob)));
    let explicit = Some(TransferSyntax::ExplicitVrLittleEndian);
    assert_eq!(rules(&native, explicit), [403]);
    assert_eq!(rules(&native, None), [403]);
    assert_eq!(rules(&with_icon(Dataset::new(), native), None), [403]);
    // A Photometric Interpretation left unread is not known.
    let mut unread = image("YBR_RCT", Some(bytes()));
    unread.insert(deferred(tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs));
    assert!(rules(&unread, explicit).is_empty());
}

/// An ultrasound image of `samples` Samples per Pixel.
fn ultrasound(
    photometric: &str,
    samples: Option<u16>,
    sop_class: &str,
    syntax: TransferSyntax,
) -> Dataset<'static> {
    let mut image = image_in(photometric, syntax);
    image.set_str(tags::SOP_CLASS_UID, sop_class).unwrap();
    if let Some(samples) = samples {
        image.set_u16s(tags::SAMPLES_PER_PIXEL, &[samples]).unwrap();
    }
    image
}

/// Whether V0404 is reported of the ultrasound image.
fn not_for_ultrasound(photometric: &str, samples: Option<u16>, syntax: TransferSyntax) -> bool {
    let dataset = ultrasound(photometric, samples, uids::ULTRASOUND_IMAGE_STORAGE, syntax);
    rules(&dataset, Some(syntax)).contains(&404)
}

/// What PS3.3 §C.8.5.6.1.2 allows a color ultrasound image, `YBR_FULL` where Table C.8-23 has it too.
fn ultrasound_allows(uid: &str) -> Option<&'static [&'static str]> {
    Some(match uid {
        uids::RLE_LOSSLESS
        | uids::JPEG_LOSSLESS
        | uids::JPEG_LOSSLESS_SV1
        | uids::JPEGLS_LOSSLESS
        | uids::DEFLATED_IMAGE_FRAME_COMPRESSION
        | uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN => &["RGB", "YBR_FULL"],
        uids::JPEG_BASELINE8_BIT | uids::JPEG_EXTENDED12_BIT => &["YBR_FULL_422"],
        uids::JPEG2000_LOSSLESS | uids::HTJ2K_LOSSLESS | uids::HTJ2K_LOSSLESS_RPCL => {
            &["YBR_RCT", "YBR_FULL"]
        }
        uids::JPEG2000 | uids::HTJ2K => &["YBR_RCT", "YBR_ICT", "YBR_FULL"],
        uid if uid.starts_with(uids::MPEG2MPML)
            || uid.starts_with(uids::MPEG2MPHL)
            || ALLOWED.contains(&(uid, &[VIDEO])) =>
        {
            VIDEO
        }
        _ => return None,
    })
}

#[test]
fn a_color_ultrasound_image_has_the_value_of_its_transfer_syntax() {
    // Covers: REQ-VAL-0009
    let encapsulated = ENCAPSULATED
        .iter()
        .map(|uid| (syntax(uid), ultrasound_allows(uid)));
    let native = NATIVE.map(|syntax| (syntax, Some(&["RGB", "YBR_FULL"][..])));
    let mut checked = 0;
    for (syntax, allowed) in encapsulated.chain(native) {
        checked += usize::from(allowed.is_some());
        for term in TERMS {
            let expected = allowed.is_some_and(|allowed| !allowed.contains(&term));
            assert_eq!(
                not_for_ultrasound(term, Some(3), syntax),
                expected,
                "{syntax:?}: {term}"
            );
        }
    }
    // The 13 stated above, 16 of video, 5 native.
    assert_eq!(checked, 13 + 16 + 5);
}

#[test]
fn the_ultrasound_rule_needs_the_module_several_samples_and_a_transfer_syntax() {
    // Covers: REQ-VAL-0009
    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    // The module, which the multi-frame IOD has too.
    let of = |sop_class: &str| {
        let dataset = ultrasound("YBR_FULL_422", Some(3), sop_class, explicit);
        found(&dataset, Some(explicit))
    };
    for sop_class in [
        uids::ULTRASOUND_IMAGE_STORAGE,
        uids::ULTRASOUND_MULTI_FRAME_IMAGE_STORAGE,
    ] {
        let findings = of(sop_class);
        assert_eq!(findings.len(), 1, "{findings:#?}");
        let finding = &findings[0];
        assert_eq!(finding.rule, Rule::PhotometricNotForUltrasound);
        assert_eq!(finding.path.to_string(), "(0028,0004)");
        assert_eq!(finding.module.map(|module| module.section), Some("C.8.5.6"));
        assert_eq!(
            finding.message,
            "Photometric Interpretation (0028,0004) \"YBR_FULL_422\" is not allowed in an \
             ultrasound image of 3 Samples per Pixel (0028,0002) under Explicit VR Little Endian: \
             PS3.3 §C.8.5.6.1.2 with Table C.8-23 allows RGB, YBR_FULL"
        );
    }
    assert!(of(uids::SECONDARY_CAPTURE_IMAGE_STORAGE).is_empty());
    // Several samples.
    assert!(!not_for_ultrasound("MONOCHROME2", Some(1), explicit));
    assert!(!not_for_ultrasound("YBR_FULL_422", Some(1), explicit));
    assert!(!not_for_ultrasound("YBR_FULL_422", None, explicit));
    // A transfer syntax, Pixel Data, and the top level.
    let color = |syntax| {
        ultrasound(
            "YBR_FULL_422",
            Some(3),
            uids::ULTRASOUND_IMAGE_STORAGE,
            syntax,
        )
    };
    assert!(found(&color(explicit), None).is_empty());
    let mut without = color(explicit);
    without.remove(tags::PIXEL_DATA);
    assert!(found(&without, Some(explicit)).is_empty());
    let header = ValidateOptions::new()
        .with_transfer_syntax(explicit)
        .with_stopped_before(tags::PIXEL_DATA);
    assert_eq!(
        photometric(validate_with(&without, &header).findings).len(),
        1
    );
    let mut icon = image("YBR_FULL_422", Some(bytes()));
    icon.set_u16s(tags::SAMPLES_PER_PIXEL, &[3]).unwrap();
    let rgb = ultrasound("RGB", Some(3), uids::ULTRASOUND_IMAGE_STORAGE, explicit);
    assert!(found(&with_icon(rgb, icon), Some(explicit)).is_empty());
}

#[test]
fn both_rules_may_report_one_value() {
    // Covers: REQ-VAL-0009
    let extended = syntax(uids::JPEG_EXTENDED12_BIT);
    let dataset = ultrasound(
        "YBR_FULL",
        Some(3),
        uids::ULTRASOUND_IMAGE_STORAGE,
        extended,
    );
    assert_eq!(rules(&dataset, Some(extended)), [403, 404]);
}

#[test]
fn both_rules_respect_the_bound_on_findings() {
    // Covers: REQ-VAL-0009
    let extended = syntax(uids::JPEG_EXTENDED12_BIT);
    let us = uids::ULTRASOUND_IMAGE_STORAGE;
    let icon = image("YBR_FULL", Some(fragments()));
    let dataset = with_icon(ultrasound("YBR_FULL", Some(3), us, extended), icon);
    let options = ValidateOptions::new().with_transfer_syntax(extended);
    let all = validate_with(&dataset, &options).findings;
    // The two of the image, then the icon's, are the last found.
    let before = all.len() - 3;
    let last: Vec<u16> = all[before..].iter().map(|f| f.rule.number()).collect();
    assert_eq!(last, [403, 404, 403]);
    for kept in 0..=3 {
        let options = options.with_max_findings(before + kept);
        let findings = validate_with(&dataset, &options).findings;
        let truncated = findings
            .iter()
            .any(|finding| finding.rule == Rule::Truncated);
        assert_eq!(truncated, kept < 3, "{kept}");
        let found: Vec<u16> = photometric(findings)
            .iter()
            .map(|finding| finding.rule.number())
            .collect();
        assert_eq!(found, last[..kept]);
    }
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 8))]

    /// A value of no standard term gives no finding, whatever the transfer syntax and wherever the
    /// Pixel Data is; and validation never panics on it.
    #[test]
    fn no_other_value_is_reported(
        value in proptest::collection::vec(any::<u8>(), 0..24),
        index in 0..ENCAPSULATED.len(),
        nested in any::<bool>(),
        encapsulated in any::<bool>(),
    ) {
        // Covers: REQ-VAL-0009
        let text = String::from_utf8_lossy(&value).into_owned();
        prop_assume!(!TERMS.contains(&text.trim_matches(['\0', ' '])));
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::bytes(tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs, value));
        dataset.insert(if encapsulated { fragments() } else { bytes() });
        let dataset = if nested { with_icon(Dataset::new(), dataset) } else { dataset };
        prop_assert!(found(&dataset, Some(syntax(ENCAPSULATED[index]))).is_empty());
    }
}
