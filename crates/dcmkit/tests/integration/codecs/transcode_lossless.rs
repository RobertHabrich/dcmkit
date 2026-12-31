//! Lossless transcoding gives every sample back, whatever the layout, and changes nothing else
//! (REQ-CODEC-0011).

use dcmkit::codecs::{CodecError, ImageTranscodeError, PhotometricInterpretation, Transcoder};
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, Value};
use dcmkit::parser::{WriteOptions, read_file, transcode};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;

use super::transcoded_images::{
    EXPLICIT, IMPLICIT, J2K_LOSSLESS, LOSSLESS, LOSSLESS_SV1, LS_LOSSLESS, Layout, RLE,
    UNCOMPRESSED, describe, descriptions, file, image, samples,
};

fn layouts() -> impl Strategy<Value = Layout> {
    let interpretations = prop_oneof![
        Just(("MONOCHROME1", 1)),
        Just(("MONOCHROME2", 1)),
        Just(("PALETTE COLOR", 1)),
        Just(("RGB", 3)),
        Just(("YBR_FULL", 3)),
        Just(("YBR_FULL_422", 3)),
    ];
    let cells = prop_oneof![Just(1_u16), Just(8), Just(16), Just(32)];
    (
        interpretations,
        cells,
        1_u16..=32,
        0_u16..32,
        1_u16..6,
        1_u16..6,
        0_u16..2,
        any::<bool>(),
    )
        .prop_map(
            |(
                (interpretation, samples),
                allocated,
                stored,
                above,
                rows,
                columns,
                planar,
                signed,
            )| {
                let stored = stored.min(allocated);
                let shared = interpretation == "YBR_FULL_422";
                Layout {
                    interpretation,
                    samples,
                    planar: if shared { 0 } else { planar },
                    rows,
                    columns: if shared { columns * 2 } else { columns },
                    allocated,
                    stored,
                    high: (stored - 1 + above).min(allocated - 1),
                    signed: signed && samples == 1 && interpretation != "PALETTE COLOR",
                }
            },
        )
}

/// Whether the target can hold an image as `layout` has it: PS3.5 Tables 8.2.1-2, 8.2.2-1, 8.2.3-1 and
/// 8.2.4-1, §A.4.11.
fn holds(target: TransferSyntax, layout: Layout) -> bool {
    match target {
        RLE => {
            layout.allocated <= 16
                && (layout.allocated > 1 || layout.interpretation.starts_with("MONOCHROME"))
        }
        UNCOMPRESSED => true,
        J2K_LOSSLESS => {
            layout.stored <= 16
                && match layout.interpretation {
                    "MONOCHROME1" | "MONOCHROME2" => true,
                    "PALETTE COLOR" => matches!(layout.allocated, 8 | 16),
                    _ => layout.allocated > 1,
                }
        }
        _ => matches!(layout.allocated, 8 | 16) && layout.stored >= 2,
    }
}

/// `dataset` without what describes the pixel data and holds it.
fn without_pixels(dataset: &Dataset<'_>) -> Dataset<'static> {
    let mut rest = dataset.clone().into_owned();
    for element in &describe(super::transcoded_images::GRAY) {
        rest.remove(element.tag);
    }
    rest.remove(tags::PLANAR_CONFIGURATION);
    rest.remove(tags::PIXEL_DATA);
    rest
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    // Covers: REQ-CODEC-0011
    #[test]
    fn a_lossless_trip_gives_the_samples_back(
        layout in layouts(),
        frames in 1_i32..4,
        noise in vec(any::<u8>(), 256),
        from in prop_oneof![
            Just(EXPLICIT),
            Just(IMPLICIT),
            Just(TransferSyntax::ExplicitVrBigEndian),
            Just(TransferSyntax::DeflatedExplicitVrLittleEndian),
        ],
        target in prop_oneof![
            Just(RLE),
            Just(LOSSLESS),
            Just(LOSSLESS_SV1),
            Just(LS_LOSSLESS),
            Just(J2K_LOSSLESS),
            Just(UNCOMPRESSED),
        ],
    ) {
        let samples_stored = if layout.interpretation == "YBR_FULL_422" { 2 } else { layout.samples };
        let bits = usize::from(layout.rows) * usize::from(layout.columns)
            * usize::from(samples_stored) * usize::from(layout.allocated)
            * usize::try_from(frames).unwrap();
        let mut pixels: Vec<u8> = noise.iter().copied().cycle().take(bits.div_ceil(8)).collect();
        if !bits.is_multiple_of(8) {
            *pixels.last_mut().unwrap() &= (1 << (bits % 8)) - 1;
        }
        if !pixels.len().is_multiple_of(2) {
            pixels.push(0);
        }

        // The file as it would be read.
        let options = WriteOptions::pass_through();
        let native = transcode(&file(EXPLICIT, image(layout, frames, pixels)), from, options);
        let native = native.unwrap().bytes;
        let native = read_file(&native).unwrap();
        let transcoder = Transcoder::default().with_write_options(options);

        let result = transcoder.transcode(&native, target);
        if !holds(target, layout) {
            let refused = matches!(
                &result,
                Err(ImageTranscodeError::Encode { frame: 0, source: CodecError::Unsupported(_) })
            );
            prop_assert!(refused, "{:?}", result);
            return Ok(());
        }
        let result = result.unwrap();
        prop_assert_eq!(result.sop_instance_uid, None);
        let encoded = read_file(&result.bytes).unwrap();
        prop_assert_eq!(encoded.meta.transfer_syntax(), Some(target));
        prop_assert_eq!(samples(&encoded), samples(&native));
        // The image is what it was, but that none but Encapsulated Uncompressed can hold YBR_FULL_422.
        let mut expected = descriptions(&native);
        for (.., interpretation, _, _) in &mut expected {
            if *interpretation == PhotometricInterpretation::YbrFull422 && target != UNCOMPRESSED {
                *interpretation = PhotometricInterpretation::YbrFull;
            }
        }
        prop_assert_eq!(descriptions(&encoded), expected.clone());
        prop_assert_eq!(without_pixels(&encoded.dataset), without_pixels(&native.dataset));
        let pixels = encoded.dataset.get(tags::PIXEL_DATA).unwrap();
        let Value::Encapsulated(data) = &pixels.value else { panic!("not encapsulated") };
        prop_assert_eq!(data.fragments.len(), usize::try_from(frames).unwrap());
        prop_assert_eq!(data.offset_table.len(), data.fragments.len());
        prop_assert_eq!(pixels.vr, Vr::Ob);

        let back = transcoder.transcode(&encoded, from).unwrap();
        prop_assert_eq!(back.sop_instance_uid, None);
        let back = read_file(&back.bytes).unwrap();
        prop_assert_eq!(samples(&back), samples(&native));
        prop_assert_eq!(descriptions(&back), expected.clone());
        prop_assert_eq!(without_pixels(&back.dataset), without_pixels(&native.dataset));
        if matches!(target, RLE | UNCOMPRESSED) && layout.interpretation != "YBR_FULL_422" {
            // Those keep the cells as they are, so that the data set is the same altogether.
            prop_assert_eq!(&back.dataset, &native.dataset);
        }

        // And from one compressed transfer syntax to another.
        let other = match target {
            LOSSLESS => LS_LOSSLESS,
            LS_LOSSLESS => J2K_LOSSLESS,
            _ => LOSSLESS,
        };
        if let Ok(other) = transcoder.transcode(&encoded, other) {
            let other = read_file(&other.bytes).unwrap();
            prop_assert_eq!(samples(&other), samples(&native));
            for (.., interpretation, _, _) in &mut expected {
                if *interpretation == PhotometricInterpretation::YbrFull422 {
                    *interpretation = PhotometricInterpretation::YbrFull;
                }
            }
            prop_assert_eq!(descriptions(&other), expected);
        } else {
            prop_assert!(!holds(other, layout));
        }
    }

    /// Whatever a file holds, there is a result that can be read or an error.
    // Covers: REQ-CODEC-0011
    #[test]
    fn a_damaged_file_does_no_harm(
        damage in vec((any::<prop::sample::Index>(), any::<u8>()), 1..6),
        source in prop_oneof![
            Just(RLE),
            Just(LOSSLESS_SV1),
            Just(LS_LOSSLESS),
            Just(J2K_LOSSLESS),
            Just(EXPLICIT),
        ],
        target in prop_oneof![
            Just(RLE),
            Just(LOSSLESS_SV1),
            Just(LS_LOSSLESS),
            Just(J2K_LOSSLESS),
            Just(EXPLICIT),
            Just(IMPLICIT),
        ],
    ) {
        let layout = Layout { rows: 4, columns: 4, ..super::transcoded_images::GRAY12 };
        let mut set = image(layout, 2, (0..64).collect());
        let mut icon = describe(layout);
        icon.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 32]));
        set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
        let transcoder = Transcoder::default();
        let mut bytes = transcoder.transcode(&file(EXPLICIT, set), source).unwrap().bytes;
        for (at, byte) in damage {
            let at = 132 + at.index(bytes.len() - 132);
            bytes[at] = byte;
        }
        if let Ok(file) = read_file(&bytes)
            && let Ok(result) = transcoder.transcode(&file, target)
        {
            prop_assert!(read_file(&result.bytes).is_ok());
        }
    }
}
