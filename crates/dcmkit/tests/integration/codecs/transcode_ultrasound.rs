//! The Planar Configuration of an ultrasound image of `YBR_FULL` in a transcoded file: 1 under RLE
//! Lossless, 0 under the other lossless compressions (PS3.3 Table C.8-23, §C.8.5.6.1.16), and pixels
//! that every layout gives back (REQ-CODEC-0011).

use dcmkit::codecs::{
    CodecRegistry, ImageFrames, PhotometricInterpretation, PlanarConfiguration, Transcoder,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{Dataset, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file};
use dcmkit::validate::{Rule, validate_file};

use super::transcoded_images::{
    BASELINE, EXPLICIT, GRAY, LOSSLESS, LOSSLESS_SV1, LS_LOSSLESS, Layout, RLE, UNCOMPRESSED, file,
    image, number, samples,
};

const YBR: Layout = Layout {
    interpretation: "YBR_FULL",
    samples: 3,
    planar: 0,
    rows: 3,
    columns: 5,
    ..GRAY
};

/// Samples that differ from each other, `len` bytes of them.
fn noise(len: usize) -> Vec<u8> {
    (0..len)
        .map(|at| u8::try_from(at * 37 % 251).unwrap_or(0))
        .collect()
}

/// An ultrasound image as `layout` has it, with its pixel data in the layout it asks for.
fn ultrasound(layout: Layout, frames: i32) -> Dataset<'static> {
    let cells = usize::from(layout.allocated / 8);
    let len = usize::from(layout.rows) * usize::from(layout.columns) * 3 * cells;
    let all = noise(len * usize::try_from(frames).unwrap());
    let mut dataset = image(layout, frames, all);
    dataset
        .set_str(tags::SOP_CLASS_UID, uids::ULTRASOUND_IMAGE_STORAGE)
        .unwrap();
    dataset
}

fn planar(file: &DicomFile<'_>) -> u16 {
    number(&file.dataset, tags::PLANAR_CONFIGURATION)
}

fn convert(file: &DicomFile<'_>, to: TransferSyntax) -> DicomFile<'static> {
    let options = WriteOptions::pass_through();
    let result = Transcoder::default()
        .with_write_options(options)
        .with_lossy(true)
        .transcode(file, to)
        .unwrap();
    read_file(&result.bytes).unwrap().into_owned()
}

/// What the frames of `file` are described as by its attributes.
fn described(file: &DicomFile<'_>) -> (Option<PlanarConfiguration>, PhotometricInterpretation) {
    let uid = file.meta.transfer_syntax().unwrap().uid();
    let frames = ImageFrames::of(&file.dataset, uid, &CodecRegistry::new()).unwrap();
    let description = frames.description();
    (
        description.planar_configuration(),
        description.photometric_interpretation().clone(),
    )
}

// Covers: REQ-CODEC-0011
#[test]
fn an_ultrasound_image_is_by_plane_under_rle() {
    for (layout, frames) in [
        (YBR, 1),
        (YBR, 3),
        (
            Layout {
                allocated: 16,
                stored: 16,
                high: 15,
                ..YBR
            },
            2,
        ),
        (
            Layout {
                allocated: 16,
                stored: 12,
                high: 11,
                ..YBR
            },
            1,
        ),
    ] {
        for from in [
            EXPLICIT,
            TransferSyntax::ImplicitVrLittleEndian,
            LOSSLESS,
            LS_LOSSLESS,
        ] {
            let native = file(EXPLICIT, ultrasound(layout, frames));
            let native = if from == EXPLICIT {
                native
            } else {
                convert(&native, from)
            };
            let rle = convert(&native, RLE);
            assert_eq!(planar(&rle), 1, "{layout:?} from {from:?}");
            assert_eq!(
                described(&rle),
                (
                    Some(PlanarConfiguration::ColorByPlane),
                    PhotometricInterpretation::YbrFull
                )
            );
            assert_eq!(samples(&rle), samples(&native));

            // The pixels are the same when read again, in any layout.
            let back = convert(&rle, EXPLICIT);
            assert_eq!(samples(&back), samples(&native));
            assert_eq!(
                number(&back.dataset, tags::PLANAR_CONFIGURATION) == 1,
                described(&back).0 == Some(PlanarConfiguration::ColorByPlane),
                "the attribute says what the pixel data is"
            );
            // And what is by plane stays by plane, to the compressions that are by pixel.
            for to in [LOSSLESS, LOSSLESS_SV1, LS_LOSSLESS] {
                let other = convert(&rle, to);
                assert_eq!(planar(&other), 0);
                assert_eq!(samples(&other), samples(&native));
            }
        }
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn the_rle_codestream_is_made_of_planes() {
    let layout = Layout {
        rows: 1,
        columns: 4,
        ..YBR
    };
    let pixels = [10, 20, 30, 10, 20, 30, 10, 20, 30, 10, 20, 30];
    let mut dataset = ultrasound(layout, 1);
    dataset.insert(dcmkit::object::DataElement::bytes(
        tags::PIXEL_DATA,
        dcmkit::core::Vr::Ob,
        pixels.to_vec(),
    ));
    let rle = convert(&file(EXPLICIT, dataset), RLE);
    let fragment = &rle
        .dataset
        .get(tags::PIXEL_DATA)
        .unwrap()
        .encapsulated()
        .unwrap()
        .fragments[0];
    // The header says that there are 3 segments, and the first is the first plane: 4 equal bytes
    // are one replicate run of -3 and the byte (PS3.5 Annex G.3.1), where a pixel by pixel segment
    // would have had 10, 20, 30 and 10 in it.
    assert_eq!(fragment[0], 3);
    let first = u32::from_le_bytes(fragment[4..8].try_into().unwrap()) as usize;
    assert_eq!(&fragment[first..first + 2], &[0xFD, 10]);
}

// Covers: REQ-CODEC-0011
#[test]
fn a_shared_chrominance_is_repeated_into_planes() {
    // A YBR_FULL_422 image: 2 pixels have 2 luminance values and one pair of chrominance values.
    let layout = Layout {
        interpretation: "YBR_FULL_422",
        rows: 1,
        columns: 2,
        ..YBR
    };
    let dataset = {
        let mut dataset = ultrasound(layout, 1);
        dataset.insert(dcmkit::object::DataElement::bytes(
            tags::PIXEL_DATA,
            dcmkit::core::Vr::Ob,
            vec![1, 2, 100, 200],
        ));
        dataset
    };
    let native = file(EXPLICIT, dataset);
    let rle = convert(&native, RLE);
    assert_eq!(planar(&rle), 1);
    assert_eq!(
        described(&rle),
        (
            Some(PlanarConfiguration::ColorByPlane),
            PhotometricInterpretation::YbrFull
        )
    );
    assert_eq!(samples(&rle), [[1, 100, 200, 2, 100, 200]]);

    // From a JPEG image, as an ultrasound one comes.
    let full = file(EXPLICIT, ultrasound(YBR, 1));
    let jpeg = convert(&full, BASELINE);
    let rle = convert(&jpeg, RLE);
    assert_eq!(planar(&rle), 1);
    assert_eq!(samples(&rle), samples(&jpeg));
    let back = convert(&rle, EXPLICIT);
    assert_eq!(samples(&back), samples(&jpeg));
}

// Covers: REQ-CODEC-0011
#[test]
fn an_ultrasound_image_by_plane_is_by_pixel_under_the_other_lossless_compressions() {
    for frames in [1, 2] {
        let by_plane = Layout { planar: 1, ..YBR };
        let native = file(EXPLICIT, ultrasound(by_plane, frames));
        assert_eq!(planar(&native), 1);
        for to in [LOSSLESS, LOSSLESS_SV1, LS_LOSSLESS] {
            let result = convert(&native, to);
            assert_eq!(planar(&result), 0, "{to:?}");
            assert_eq!(samples(&result), samples(&native));
            assert_eq!(
                described(&result).0,
                Some(PlanarConfiguration::ColorByPixel)
            );
        }
        // Uncompressed ones are either; the attribute says what the pixel data is.
        for to in [
            UNCOMPRESSED,
            EXPLICIT,
            TransferSyntax::ImplicitVrLittleEndian,
        ] {
            let result = convert(&native, to);
            assert_eq!(samples(&result), samples(&native));
            assert_eq!(
                number(&result.dataset, tags::PLANAR_CONFIGURATION) == 1,
                described(&result).0 == Some(PlanarConfiguration::ColorByPlane)
            );
        }
        // RLE is by plane, as it was.
        let rle = convert(&native, RLE);
        assert_eq!(planar(&rle), 1);
        assert_eq!(samples(&rle), samples(&native));
        for to in [LOSSLESS, LOSSLESS_SV1, LS_LOSSLESS, EXPLICIT] {
            let result = convert(&rle, to);
            assert_eq!(samples(&result), samples(&native));
            if to != EXPLICIT {
                assert_eq!(planar(&result), 0);
            }
        }
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn what_is_not_an_ultrasound_image_keeps_the_order_it_has() {
    // RLE allows both (PS3.5 Table 8.2.2-1).
    for (class, interpretation) in [
        (uids::SECONDARY_CAPTURE_IMAGE_STORAGE, "YBR_FULL"),
        (uids::ULTRASOUND_IMAGE_STORAGE, "RGB"),
    ] {
        let layout = Layout {
            interpretation,
            ..YBR
        };
        let mut dataset = ultrasound(layout, 1);
        dataset.set_str(tags::SOP_CLASS_UID, class).unwrap();
        let native = file(EXPLICIT, dataset);
        let rle = convert(&native, RLE);
        assert_eq!(planar(&rle), 0, "{class} {interpretation}");
        assert_eq!(samples(&rle), samples(&native));
    }
    // A monochrome ultrasound image has no Planar Configuration.
    let mut dataset = image(GRAY, 1, noise(8));
    dataset
        .set_str(tags::SOP_CLASS_UID, uids::ULTRASOUND_IMAGE_STORAGE)
        .unwrap();
    let rle = convert(&file(EXPLICIT, dataset), RLE);
    assert!(rle.dataset.get(tags::PLANAR_CONFIGURATION).is_none());
}

/// A file of an ultrasound image of `layout`, with the SOP Class UID of the data set and the Media
/// Storage SOP Class UID of the File Meta Information as given, each missing if `None`.
fn classed(layout: Layout, class: Option<&str>, media: Option<&str>) -> DicomFile<'static> {
    let mut dataset = ultrasound(layout, 1);
    match class {
        Some(uid) => dataset.set_str(tags::SOP_CLASS_UID, uid).unwrap(),
        None => {
            dataset.remove(tags::SOP_CLASS_UID);
        }
    }
    let mut meta = Dataset::new();
    meta.set_str(tags::TRANSFER_SYNTAX_UID, EXPLICIT.uid())
        .unwrap();
    if let Some(uid) = media {
        meta.set_str(tags::MEDIA_STORAGE_SOP_CLASS_UID, uid)
            .unwrap();
    }
    DicomFile::new(FileMeta::new(meta), dataset)
}

/// The transcoder decides what an ultrasound image is as the validator does with its rule V0404
/// (`validate::photometric`): the IOD of the SOP Class has the US Image Module, and there is more than
/// one sample per pixel. (A file with no SOP Class UID in its data set cannot be written as a Part-10
/// file, so the Media Storage SOP Class UID that the validator falls back on is tested where it is
/// read, in the unit tests of the transcoder.)
// Covers: REQ-CODEC-0011
#[test]
#[cfg_attr(miri, ignore = "one validation takes minutes under Miri (#580)")]
fn an_ultrasound_image_is_what_the_validator_says() {
    let classes = [
        uids::ULTRASOUND_IMAGE_STORAGE,
        uids::ULTRASOUND_MULTI_FRAME_IMAGE_STORAGE,
        uids::ULTRASOUND_IMAGE_STORAGE_RETIRED,
        uids::ULTRASOUND_MULTI_FRAME_IMAGE_STORAGE_RETIRED,
        uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
        uids::MULTI_FRAME_TRUE_COLOR_SECONDARY_CAPTURE_IMAGE_STORAGE,
        uids::VL_ENDOSCOPIC_IMAGE_STORAGE,
        uids::ENHANCED_US_VOLUME_STORAGE,
    ];
    let mut seen = 0;
    for class in classes {
        // What the validator says of the same image, in a layout that no ultrasound image may
        // have under an uncompressed syntax: it says so only of one it takes as ultrasound.
        let shared = Layout {
            interpretation: "YBR_FULL_422",
            columns: 6,
            ..YBR
        };
        let validated = validate_file(&classed(shared, Some(class), Some(class)));
        let by_validator = validated
            .findings
            .iter()
            .any(|finding| finding.rule == Rule::PhotometricNotForUltrasound);
        let rle = convert(&classed(YBR, Some(class), Some(class)), RLE);
        assert_eq!(planar(&rle) == 1, by_validator, "{class}");
        seen += usize::from(by_validator);
    }
    assert!(seen >= 2, "ultrasound SOP Classes were among them");
}
