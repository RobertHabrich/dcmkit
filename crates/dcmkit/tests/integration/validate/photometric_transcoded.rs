//! What the library makes of an image has a Photometric Interpretation that its new transfer syntax
//! allows (REQ-VAL-0009): [`Transcoder`] to every transfer syntax there is an encoder for, and to the
//! uncompressed ones, and [`JpegEncapsulator`], ultrasound images among them.

use dcmkit::codecs::{CodecRegistry, JpegEncapsulator, Transcoder};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{ENCAPSULATED, TransferSyntax};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};
use dcmkit::validate::{Finding, validate_file};

const ROWS: u16 = 16;
const COLUMNS: u16 = 16;

/// The V0403 and V0404 findings of the file `bytes` is, as text.
fn findings(bytes: &[u8]) -> Vec<String> {
    let file = read_file(bytes).expect("reads");
    validate_file(&file)
        .findings
        .iter()
        .filter(|finding| matches!(finding.rule.number(), 403 | 404))
        .map(Finding::to_string)
        .collect()
}

/// The transfer syntaxes the library can write an image in.
fn targets() -> Vec<TransferSyntax> {
    let registry = CodecRegistry::new();
    let known = |uid: &str| TransferSyntax::from_uid(uid).expect("known");
    [
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_BIG_ENDIAN,
        uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
    ]
    .into_iter()
    .chain(
        ENCAPSULATED
            .iter()
            .copied()
            .filter(|uid| registry.is_lossy(uid).is_some()),
    )
    .map(known)
    .collect()
}

/// A native image of 8 bits, its samples a ramp.
fn image(sop_class: &str, photometric: &str) -> Dataset<'static> {
    let samples: u16 = match photometric {
        "MONOCHROME1" | "MONOCHROME2" | "PALETTE COLOR" => 1,
        _ => 3,
    };
    let mut set = Dataset::new();
    set.set_str(tags::SOP_CLASS_UID, sop_class).unwrap();
    set.set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")
        .unwrap();
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, photometric)
        .unwrap();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples),
        (tags::ROWS, ROWS),
        (tags::COLUMNS, COLUMNS),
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
    // Two samples a pixel, of the three, where the chrominance is halved (PS3.3 §C.7.6.3.1.2).
    let stored = if photometric == "YBR_FULL_422" {
        2
    } else {
        usize::from(samples)
    };
    let pixels = (0..usize::from(ROWS) * usize::from(COLUMNS) * stored)
        .map(|index| u8::try_from(index % 251).unwrap())
        .collect::<Vec<_>>();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, pixels));
    set
}

fn written(set: Dataset<'static>, syntax: TransferSyntax) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::default(), set);
    write_file(&file, syntax, WriteOptions::new())
        .expect("writes")
        .bytes
}

#[test]
fn transcoding_makes_no_photometric_interpretation_the_target_does_not_allow() {
    // Covers: REQ-VAL-0009, REQ-CODEC-0011
    let targets = targets();
    let is_target = |uid: &str| targets.iter().any(|target| target.uid() == uid);
    for uid in [
        uids::RLE_LOSSLESS,
        uids::JPEG_BASELINE8_BIT,
        uids::JPEG_LOSSLESS,
        uids::JPEG_LOSSLESS_SV1,
        uids::JPEGLS_LOSSLESS,
        uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
    ] {
        assert!(is_target(uid), "{uid} has an encoder");
    }
    let transcoder = Transcoder::default().with_lossy(true);
    let mut breaches = Vec::new();
    // By source value, SOP Class and target: what was written, to see that color was.
    let mut color_to_baseline = 0;
    for sop_class in [
        uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
        uids::ULTRASOUND_IMAGE_STORAGE,
    ] {
        for photometric in [
            "MONOCHROME1",
            "MONOCHROME2",
            "RGB",
            "YBR_FULL",
            "YBR_FULL_422",
        ] {
            let native = written(
                image(sop_class, photometric),
                TransferSyntax::ExplicitVrLittleEndian,
            );
            for &first in &targets {
                let source = read_file(&native).unwrap();
                let case = format!("{sop_class} {photometric} to {first:?}");
                let once = transcoder
                    .transcode(&source, first)
                    .unwrap_or_else(|error| panic!("{case}: {error}"));
                // A source that breaches a rule is no fault of the transcoder's where it keeps the
                // value.
                let sound = findings(&native).is_empty();
                for finding in findings(&once.bytes) {
                    if sound {
                        breaches.push(format!("{case}: {finding}"));
                    }
                }
                color_to_baseline += usize::from(
                    first.uid() == uids::JPEG_BASELINE8_BIT && !photometric.starts_with("MONO"),
                );
                if !findings(&once.bytes).is_empty() {
                    continue;
                }
                // And from there to every other.
                let source = read_file(&once.bytes).unwrap();
                for &second in &targets {
                    if let Ok(twice) = transcoder.transcode(&source, second) {
                        for finding in findings(&twice.bytes) {
                            breaches.push(format!("{case} to {second:?}: {finding}"));
                        }
                    }
                }
            }
        }
    }
    assert!(breaches.is_empty(), "{}", breaches.join("\n"));
    assert!(color_to_baseline >= 4, "{color_to_baseline}");
}

#[test]
fn an_encapsulated_jpeg_has_a_photometric_interpretation_its_transfer_syntax_allows() {
    // Covers: REQ-VAL-0009, REQ-CODEC-0013
    for (uid, photometric) in [
        (uids::JPEG_BASELINE8_BIT, "RGB"),
        (uids::JPEG_BASELINE8_BIT, "MONOCHROME2"),
        (uids::JPEG_LOSSLESS_SV1, "RGB"),
        (uids::JPEG_LOSSLESS_SV1, "YBR_FULL"),
        (uids::JPEG_LOSSLESS_SV1, "MONOCHROME2"),
    ] {
        let set = image(uids::SECONDARY_CAPTURE_IMAGE_STORAGE, photometric);
        let native = written(set, TransferSyntax::ExplicitVrLittleEndian);
        let source = read_file(&native).unwrap();
        let target = TransferSyntax::from_uid(uid).unwrap();
        let transcoder = Transcoder::default().with_lossy(true);
        let compressed = transcoder.transcode(&source, target).unwrap();
        let file = read_file(&compressed.bytes).unwrap();
        let pixels = file.dataset.get(tags::PIXEL_DATA).unwrap();
        let mut jpeg = pixels.encapsulated().unwrap().fragments.concat();
        while jpeg.last() == Some(&0) {
            jpeg.pop();
        }
        let made = JpegEncapsulator::new().encapsulate(&jpeg).unwrap();
        let bytes = write_file(&made.file, target, WriteOptions::new())
            .unwrap()
            .bytes;
        assert_eq!(findings(&bytes), [""; 0], "{uid}: {photometric}");
    }
}
