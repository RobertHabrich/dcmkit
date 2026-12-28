//! Grayscale frames rendered for display (REQ-CODEC-0012): each step against values worked out
//! from the formulas of PS3.3 §C.11.1 and §C.11.2, which attributes are used, and what is said of
//! those that cannot be.

use std::io::Cursor;

use dcmkit::codecs::{
    Applied, AppliedVoi, CodecRegistry, ImageFrames, PhotometricInterpretation, PixelFormat,
    RenderError, RenderIssue, Rendered, Renderer, Voi, VoiLutFunction, Window, WindowError,
};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, Value};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_from, write_file};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

const LINEAR: VoiLutFunction = VoiLutFunction::Linear;
const EXACT: VoiLutFunction = VoiLutFunction::LinearExact;
const SIGMOID: VoiLutFunction = VoiLutFunction::Sigmoid;

/// The attributes of an image of `rows` rows of samples of `stored` bits.
fn described(stored: u16, signed: bool, (rows, columns): (usize, usize)) -> Dataset<'static> {
    let allocated = if stored == 1 {
        1
    } else {
        stored.div_ceil(8).next_power_of_two() * 8
    };
    let mut set = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, u16::try_from(rows).unwrap()),
        (tags::COLUMNS, u16::try_from(columns).unwrap()),
        (tags::BITS_ALLOCATED, allocated),
        (tags::BITS_STORED, stored),
        (tags::HIGH_BIT, stored - 1),
        (tags::PIXEL_REPRESENTATION, signed.into()),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
        .unwrap();
    set
}

/// An image of one row of these stored values.
fn image(stored: u16, signed: bool, values: &[i32]) -> Dataset<'static> {
    let mut set = described(stored, signed, (1, values.len()));
    let size = usize::from(stored.div_ceil(8).next_power_of_two());
    let bytes: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes()[..size].to_vec())
        .collect();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, bytes));
    set
}

/// An image of one row of floating-point values.
fn float_image(values: &[f32]) -> Dataset<'static> {
    let mut set = described(32, true, (1, values.len()));
    let bytes: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    set.insert(DataElement::bytes(tags::FLOAT_PIXEL_DATA, Vr::Of, bytes));
    set
}

/// `set` with other values.
fn with(mut set: Dataset<'static>, change: impl FnOnce(&mut Dataset<'static>)) -> Dataset<'static> {
    change(&mut set);
    set
}

fn set_ds(set: &mut Dataset<'_>, tag: Tag, value: &str) {
    set.insert(DataElement::bytes(tag, Vr::Ds, value.as_bytes().to_vec()));
}

fn set_window(set: &mut Dataset<'_>, center: &str, width: &str) {
    set_ds(set, tags::WINDOW_CENTER, center);
    set_ds(set, tags::WINDOW_WIDTH, width);
}

fn set_rescale(set: &mut Dataset<'_>, slope: &str, intercept: &str) {
    set_ds(set, tags::RESCALE_SLOPE, slope);
    set_ds(set, tags::RESCALE_INTERCEPT, intercept);
}

/// An item with a lookup table whose first mapped value is of the VR `vr`.
fn lut_as(vr: Vr, descriptor: [i32; 3], data: Vec<u8>) -> Dataset<'static> {
    let mut item = Dataset::new();
    let descriptor = descriptor.map(|value| [value.to_le_bytes()[0], value.to_le_bytes()[1]]);
    item.insert(DataElement::bytes(
        tags::LUT_DESCRIPTOR,
        vr,
        descriptor.concat(),
    ));
    item.insert(DataElement::bytes(tags::LUT_DATA, Vr::Ow, data));
    item
}

fn words(entries: &[u16]) -> Vec<u8> {
    entries
        .iter()
        .flat_map(|entry| entry.to_le_bytes())
        .collect()
}

fn lut(descriptor: [i32; 3], entries: &[u16]) -> Dataset<'static> {
    let vr = if descriptor[1] < 0 { Vr::Ss } else { Vr::Us };
    lut_as(vr, descriptor, words(entries))
}

fn render_frame(set: &Dataset<'_>, index: usize, voi: &Voi) -> Result<Rendered, RenderError> {
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(set, uids::EXPLICIT_VR_LITTLE_ENDIAN, &codecs).unwrap();
    let frame = frames.get(index).unwrap();
    let renderer = Renderer::of(set);
    let result = renderer.render(&frame, voi);

    // Into a buffer it is the same, and an error leaves that alone.
    let mut pixels = vec![77; frame.samples().unwrap().sample_count()];
    match (&result, renderer.render_to(&frame, voi, &mut pixels)) {
        (Ok(picture), Ok(applied)) => {
            assert_eq!(
                (picture.pixels(), picture.applied()),
                (&pixels[..], &applied)
            );
            assert_eq!(renderer.rendered_len(&frame), Ok(pixels.len()));
            assert_eq!(picture.format(), PixelFormat::Gray8);
            assert_eq!(picture.rows(), frame.description().rows());
            assert_eq!(picture.columns(), frame.description().columns());
        }
        (Err(error), Err(same)) => {
            assert_eq!(*error, same);
            assert!(
                pixels.iter().all(|pixel| *pixel == 77),
                "written on an error"
            );
        }
        (one, other) => panic!("{one:?}, and into a buffer {other:?}"),
    }
    result
}

/// The one frame of `set`, and how it was rendered.
fn rendered(set: &Dataset<'_>, voi: &Voi) -> (Vec<u8>, Applied) {
    let rendered = render_frame(set, 0, voi).unwrap();
    let applied = rendered.applied().clone();
    (rendered.into_pixels(), applied)
}

/// The pixels of the one frame of `set`, nothing being wrong with it.
#[track_caller]
fn pixels(set: &Dataset<'_>, voi: &Voi) -> Vec<u8> {
    let (pixels, applied) = rendered(set, voi);
    assert_eq!(applied.issues(), []);
    pixels
}

fn window(center: f64, width: f64, function: VoiLutFunction) -> Voi {
    Voi::Window(Window::new(center, width, function).unwrap())
}

const TO_TEN: [i32; 11] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];

#[test]
fn a_window_is_the_function_of_the_standard() {
    // Covers: REQ-CODEC-0012
    // c = 5, w = 10, for x from 0 to 10, by PS3.3 §C.11.2.1.2.1 and §C.11.2.1.3, y from 0 to 255:
    // LINEAR: y = ((x - 4.5) / 9 + 0.5) * 255 = 255 x / 9, and 255 above x = 9:
    //   0, 28.33, 56.67, 85, 113.33, 141.67, 170, 198.33, 226.67, 255, 255
    // LINEAR_EXACT: y = ((x - 5) / 10 + 0.5) * 255 = 25.5 x, and halves go up:
    //   0, 25.5, 51, 76.5, 102, 127.5, 153, 178.5, 204, 229.5, 255
    // SIGMOID: y = 255 / (1 + exp(-4 (x - 5) / 10)):
    //   30.40, 42.84, 59.03, 79.06, 102.33, 127.5, 152.67, 175.94, 195.97, 212.16, 224.60
    let expected = [
        (LINEAR, [0, 28, 57, 85, 113, 142, 170, 198, 227, 255, 255]),
        (EXACT, [0, 26, 51, 77, 102, 128, 153, 179, 204, 230, 255]),
        (SIGMOID, [30, 43, 59, 79, 102, 128, 153, 176, 196, 212, 225]),
    ];
    for (function, expected) in expected {
        // With a table for 8 bits, and without one for 16, as the frame is so small.
        for bits in [8, 16] {
            let set = image(bits, false, &TO_TEN);
            assert_eq!(
                pixels(&set, &window(5.0, 10.0, function)),
                expected,
                "{function}"
            );

            let set = with(set, |set| {
                set_window(set, "5", "10");
                set.set_str(tags::VOILUT_FUNCTION, function.as_str())
                    .unwrap();
            });
            let (pixels, applied) = rendered(&set, &Voi::Default);
            assert_eq!(pixels, expected, "{function}");
            let window = Window::new(5.0, 10.0, function).unwrap();
            let AppliedVoi::WindowAt {
                index: 0,
                window: applied,
                ..
            } = applied.voi()
            else {
                panic!("{applied:?}");
            };
            assert_eq!(*applied, window);
        }
    }
}

#[test]
fn the_examples_of_the_standard_for_a_window() {
    // Covers: REQ-CODEC-0012
    // PS3.3 §C.11.2.1.2.1, for an output from 0 to 255:
    // c = 2048, w = 4096: y = ((x - 2047.5) / 4095 + 0.5) * 255 = 255 x / 4095.
    //   x = 8: 0.498; x = 9: 0.56; x = 2048: 127.53; x = 4086: 254.44; x = 4087: 254.50 (.5018).
    let set = image(16, false, &[0, 8, 9, 2048, 4086, 4087, 4095, 5000]);
    let expected = [0, 0, 1, 128, 254, 255, 255, 255];
    assert_eq!(pixels(&set, &window(2048.0, 4096.0, LINEAR)), expected);
    // c = 2048, w = 1: 0 up to 2047.5, 255 above.
    let set = image(16, false, &[0, 2047, 2048, 5000]);
    assert_eq!(pixels(&set, &window(2048.0, 1.0, LINEAR)), [0, 0, 255, 255]);
    // c = 0, w = 100: 0 up to -50, 255 above 49, ((x + 0.5) / 99 + 0.5) * 255 = 255 (x + 50) / 99.
    //   x = -49: 2.58; x = 0: 128.79; x = 48: 252.42; x = 49: 255.
    let set = image(16, true, &[-51, -50, -49, 0, 48, 49, 50]);
    assert_eq!(
        pixels(&set, &window(0.0, 100.0, LINEAR)),
        [0, 0, 3, 129, 252, 255, 255]
    );
    // c = 0, w = 1: 0 up to -0.5, 255 above.
    let set = image(16, true, &[-1, 0, 1]);
    assert_eq!(pixels(&set, &window(0.0, 1.0, LINEAR)), [0, 255, 255]);
    // PS3.3 §C.11.2.1.3.2: 0 to 65535, a slope of 1/65535 and a window of width 1 around 0.5 is
    // the identity: 255 x / 65535 = x / 257. x = 128: 0.498; x = 129: 0.502.
    let set = with(image(16, false, &[0, 128, 129, 25700, 65535]), |set| {
        set_rescale(set, "0.00001525902189", "0");
    });
    assert_eq!(pixels(&set, &window(0.5, 1.0, EXACT)), [0, 0, 1, 100, 255]);
}

#[test]
fn a_rescale_comes_before_the_window() {
    // Covers: REQ-CODEC-0012
    // 2 x - 10 for x from 0 to 10 is -10 to 10. In a line over -10 to 10 that is 25.5 x again.
    let set = with(image(16, false, &TO_TEN), |set| {
        set_rescale(set, "2", "-10");
    });
    let expected = [0, 26, 51, 77, 102, 128, 153, 179, 204, 230, 255];
    assert_eq!(pixels(&set, &window(0.0, 20.0, EXACT)), expected);
    // Down: 10 - x.
    let set = with(image(16, false, &TO_TEN), |set| {
        set_rescale(set, "-1", "10");
    });
    let mut down = expected;
    down.reverse();
    assert_eq!(pixels(&set, &window(5.0, 10.0, EXACT)), down);
    // A DS longer than it can be, and one padded with NUL, are numbers all the same.
    let set = with(image(16, false, &TO_TEN), |set| {
        set_rescale(set, "2.00000000000000000000", "-10.0\0");
    });
    assert_eq!(pixels(&set, &window(0.0, 20.0, EXACT)), expected);
}

#[test]
fn monochrome1_is_inverted_last() {
    // Covers: REQ-CODEC-0012
    let set = with(image(16, false, &TO_TEN), |set| {
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME1")
            .unwrap();
        set_window(set, "5", "10");
    });
    // 255 less each of the values of LINEAR.
    let expected = [255, 227, 198, 170, 142, 113, 85, 57, 28, 0, 0];
    assert_eq!(pixels(&set, &Voi::Default), expected);
}

#[test]
fn a_modality_lut_maps_the_stored_values() {
    // Covers: REQ-CODEC-0012
    // PS3.3 §C.11.1.1.1: -2 is the first value mapped, by the VR SS, so -3 has the first entry as
    // well, and 1, 2 and 100 the last. The output is in the range of 16 bits, 0 to 65535, of which
    // 25700 is 100/255.
    let table = lut([4, -2, 16], &[0, 25_700, 51_400, 65_535]);
    let set = with(image(16, true, &[-3, -2, -1, 0, 1, 2, 100]), |set| {
        set.set_sequence(tags::MODALITY_LUT_SEQUENCE, vec![table.clone()])
            .unwrap();
    });
    let expected = [0, 0, 100, 200, 255, 255, 255];
    assert_eq!(pixels(&set, &Voi::FullRange), expected);
    // The window is one of its output.
    assert_eq!(
        pixels(&set, &window(25_700.0, 1.0, LINEAR)),
        [0, 0, 255, 255, 255, 255, 255]
    );

    // Floating-point samples have the entry of the nearest integer, and a full range then.
    let set = with(float_image(&[-1.6, -1.4, -0.6, 0.4, 0.6]), |set| {
        set.set_sequence(tags::MODALITY_LUT_SEQUENCE, vec![table])
            .unwrap();
    });
    assert_eq!(pixels(&set, &Voi::FullRange), [0, 100, 100, 200, 255]);
}

#[test]
fn a_table_of_65536_entries_says_0() {
    // Covers: REQ-CODEC-0012
    // Upside down: the entry for x is 65535 - x.
    let entries: Vec<u16> = (0..=u16::MAX).rev().collect();
    let set = with(image(16, false, &[0, 25_700, 65_535]), |set| {
        let table = lut([0, 0, 16], &entries);
        set.set_sequence(tags::VOILUT_SEQUENCE, vec![table])
            .unwrap();
    });
    assert_eq!(pixels(&set, &Voi::Default), [255, 155, 0]);
}

#[test]
fn a_voi_lut_maps_what_the_rescale_gives() {
    // Covers: REQ-CODEC-0012
    // The values are 0.5 x - 2 for x from 0 to 10: -2, -1.5, …, 3. The first value mapped is -1, so
    // the entries are those for -1, 0, 1 and 2; halves go up. In 8 bits an entry is its gray.
    // x:       0    1     2   3     4   5    6  7    8  9    10
    // value:   -2   -1.5  -1  -0.5  0   0.5  1  1.5  2  2.5  3
    // nearest: -2   -1    -1  0     0   1    1  2    2  3    3
    let expected = [10, 10, 10, 20, 20, 30, 30, 40, 40, 40, 40];
    let entries = [10, 20, 30, 40];
    let rescaled = with(image(16, false, &TO_TEN), |set| {
        set_rescale(set, "0.5", "-2");
    });
    // One byte for each entry, or two (PS3.3 §C.11.2.1.1).
    let bytes = lut_as(Vr::Ss, [4, -1, 8], entries.to_vec());
    let set = with(rescaled.clone(), |set| {
        let padded = lut([4, -1, 8], &entries.map(u16::from));
        set.set_sequence(tags::VOILUT_SEQUENCE, vec![bytes, padded])
            .unwrap();
    });
    assert_eq!(pixels(&set, &Voi::Default), expected);
    assert_eq!(pixels(&set, &Voi::LutAt(1)), expected);
    let (_, applied) = rendered(&set, &Voi::LutAt(1));
    assert!(matches!(applied.voi(), AppliedVoi::LutAt { index: 1, .. }));
    assert_eq!(applied.voi().window(), None);

    // An odd number of bytes has a pad, which is no entry. 12 bits: y = 255 entry / 4095.
    let odd = lut_as(Vr::Us, [3, 0, 8], vec![1, 2, 3, 0]);
    let twelve = lut([3, 0, 12], &[0, 2048, 4095]);
    let set = with(image(16, false, &[0, 1, 2, 3]), |set| {
        set.set_sequence(tags::VOILUT_SEQUENCE, vec![odd, twelve])
            .unwrap();
    });
    assert_eq!(pixels(&set, &Voi::LutAt(0)), [1, 2, 3, 3]);
    assert_eq!(pixels(&set, &Voi::LutAt(1)), [0, 128, 255, 255]);
}

#[test]
fn without_a_window_the_bits_decide() {
    // Covers: REQ-CODEC-0012
    // Up to 8 bits, the identity: all of 0 to 2^n - 1, whatever the frame has.
    assert_eq!(
        pixels(&image(8, false, &[3, 100, 200]), &Voi::Default),
        [3, 100, 200]
    );
    assert_eq!(
        pixels(&image(8, true, &[-128, 0, 127]), &Voi::Default),
        [0, 128, 255]
    );
    // 4 bits: y = 255 x / 15 = 17 x.
    assert_eq!(
        pixels(&image(4, false, &[0, 1, 15]), &Voi::Default),
        [0, 17, 255]
    );
    // One bit, of a segmentation: 1 is white also where all are.
    let mut mask = described(1, false, (2, 4));
    mask.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![0xFF, 0]));
    assert_eq!(pixels(&mask, &Voi::Default), [255; 8]);

    // Above, the values of the frame: 100 to 300 is 0 to 255, and 150 is 63.75.
    let set = image(12, false, &[100, 150, 300]);
    let (grays, applied) = rendered(&set, &Voi::Default);
    assert_eq!(grays, [0, 64, 255]);
    let over = Window::new(200.0, 200.0, EXACT).unwrap();
    assert_eq!(*applied.voi(), AppliedVoi::Values(Some(over)));
    assert_eq!(applied.voi().window(), Some(over));
    // The identity is there to ask for: y = 255 x / 4095, 6.23, 9.34 and 18.68.
    assert_eq!(pixels(&set, &Voi::FullRange), [6, 9, 19]);
    // A slope below 0 turns it round: 10 - x is -4085 to 10.
    let set = with(set, |set| set_rescale(set, "-1", "10"));
    assert_eq!(pixels(&set, &Voi::FullRange), [249, 246, 236]);
    assert_eq!(pixels(&set, &Voi::Default), [255, 191, 0]);
}

#[test]
fn a_frame_of_one_value_has_the_lowest_output() {
    // Covers: REQ-CODEC-0012
    for value in [0, 7, 65_535] {
        let set = image(16, false, &[value; 3]);
        assert_eq!(pixels(&set, &Voi::Default), [0; 3]);
        let set = with(set, |set| {
            set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME1")
                .unwrap();
        });
        assert_eq!(pixels(&set, &Voi::Default), [255; 3]);
    }
    // PS3.3 §C.11.2.1.2.1 has (x1 + x2 + 1) / 2 and x2 - x1 + 1 for the window.
    let (_, applied) = rendered(&image(16, false, &[7; 3]), &Voi::Values);
    let threshold = Window::linear(7.5, 1.0).unwrap();
    assert_eq!(applied.voi().window(), Some(threshold));
    for value in [1e-17, 0.3, 4_503_599_627_370_496.0, f32::MAX, -1e30] {
        assert_eq!(
            pixels(&float_image(&[value; 2]), &Voi::Default),
            [0; 2],
            "{value}"
        );
    }
}

#[test]
fn padding_is_black_and_not_counted() {
    // Covers: REQ-CODEC-0012
    let values = [-2000, 0, 10, 20, -2000];
    let set = with(image(16, true, &values), |set| {
        set.set_i16s(tags::PIXEL_PADDING_VALUE, &[-2000]).unwrap();
        // It is compared before this (PS3.3 §C.7.5.1.1.2).
        set_rescale(set, "1", "-1000");
    });
    assert_eq!(pixels(&set, &Voi::Default), [0, 0, 128, 255, 0]);
    // By the bits of the samples, where the VR of the attribute says something else.
    let unsigned = with(set.clone(), |set| {
        set.set_u16s(tags::PIXEL_PADDING_VALUE, &[63_536]).unwrap();
    });
    assert_eq!(pixels(&unsigned, &Voi::Default), [0, 0, 128, 255, 0]);
    // Black in MONOCHROME1 too, and above a window.
    let set = with(set, |set| {
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME1")
            .unwrap();
    });
    assert_eq!(pixels(&set, &Voi::Default), [0, 255, 127, 0, 0]);
    let set = with(image(16, false, &[0, 10, 2000]), |set| {
        set.set_u16s(tags::PIXEL_PADDING_VALUE, &[2000]).unwrap();
        set_window(set, "5", "10");
    });
    assert_eq!(pixels(&set, &Voi::Default), [0, 255, 0]);

    // A range, its ends included, in either order.
    for (value, limit) in [(3, 5), (5, 3)] {
        let set = with(image(16, false, &[2, 3, 4, 5, 6]), |set| {
            set.set_u16s(tags::PIXEL_PADDING_VALUE, &[value]).unwrap();
            set.set_u16s(tags::PIXEL_PADDING_RANGE_LIMIT, &[limit])
                .unwrap();
        });
        assert_eq!(pixels(&set, &window(0.0, 1.0, LINEAR)), [255, 0, 0, 0, 255]);
    }

    // All of it.
    let set = with(image(16, false, &[9; 4]), |set| {
        set.set_u16s(tags::PIXEL_PADDING_VALUE, &[9]).unwrap();
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME1")
            .unwrap();
    });
    for voi in [Voi::Default, Voi::FullRange, window(0.0, 1.0, LINEAR)] {
        assert_eq!(pixels(&set, &voi), [0; 4]);
    }
    let (_, applied) = rendered(&set, &Voi::Default);
    assert_eq!(*applied.voi(), AppliedVoi::Values(None));
}

#[test]
fn floating_point_samples() {
    // Covers: REQ-CODEC-0012
    let values = [
        f32::NEG_INFINITY,
        -1.0,
        0.0,
        1.0,
        f32::INFINITY,
        f32::NAN,
        99.0,
    ];
    let padded = |padding: &[f32]| {
        with(float_image(&values), |set| {
            set.set_f32s(tags::FLOAT_PIXEL_PADDING_VALUE, &padding[..1])
                .unwrap();
            set.set_f32s(tags::FLOAT_PIXEL_PADDING_RANGE_LIMIT, &padding[1..])
                .unwrap();
            // Of integers, so of no account here.
            set.set_u16s(tags::PIXEL_PADDING_VALUE, &[1]).unwrap();
        })
    };
    // Infinite values are beyond the ends, and what is no number is as padding is.
    assert_eq!(
        pixels(&padded(&[99.0, 99.0]), &Voi::Default),
        [0, 0, 128, 255, 255, 0, 0]
    );
    // PS3.3 §C.7.6.24.1: a limit can be infinite, or no number.
    let set = padded(&[1.5, f32::INFINITY]);
    assert_eq!(pixels(&set, &Voi::Default), [0, 0, 128, 255, 0, 0, 0]);
    let set = padded(&[f32::NAN, f32::NAN]);
    // Now from -1 to 99: 0 is 2.55, and 1 is 5.1.
    assert_eq!(pixels(&set, &Voi::Default), [0, 0, 3, 5, 255, 0, 255]);
    assert_eq!(
        render_frame(&set, 0, &Voi::FullRange),
        Err(RenderError::NoFullRange)
    );
    // Rescaled beyond the finite numbers, but for the 0, whose window is a threshold above it.
    let set = float_image(&[f32::MIN, 0.0, f32::MAX]);
    let set = with(set, |set| set_rescale(set, "1e270", "0"));
    assert_eq!(pixels(&set, &Voi::Values), [0, 0, 255]);

    let mut set = described(64, true, (1, 3));
    let bytes = [f64::MIN, 0.0, f64::MAX].map(f64::to_le_bytes).concat();
    set.insert(DataElement::bytes(
        tags::DOUBLE_FLOAT_PIXEL_DATA,
        Vr::Od,
        bytes,
    ));
    set.set_f64s(tags::DOUBLE_FLOAT_PIXEL_PADDING_VALUE, &[0.0])
        .unwrap();
    assert_eq!(pixels(&set, &Voi::Values), [0, 0, 255]);
}

/// `count` frames of two pixels, 0 and 10, whose functional groups are these.
fn enhanced(
    count: i32,
    shared: Dataset<'static>,
    frames: Vec<Dataset<'static>>,
) -> Dataset<'static> {
    let mut set = described(16, false, (1, 2));
    set.set_integers(tags::NUMBER_OF_FRAMES, &[count]).unwrap();
    let frame = [0, 0, 10, 0];
    let bytes = (0..count).flat_map(|_| frame).collect::<Vec<u8>>();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, bytes));
    set.set_sequence(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared])
        .unwrap();
    set.set_sequence(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames)
        .unwrap();
    set
}

/// A data set of functional groups: a rescale, a window, or both.
fn groups(rescale: Option<(&str, &str)>, window: Option<(&str, &str)>) -> Dataset<'static> {
    let mut set = Dataset::new();
    if let Some((slope, intercept)) = rescale {
        let item = with(Dataset::new(), |item| set_rescale(item, slope, intercept));
        set.set_sequence(tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE, vec![item])
            .unwrap();
    }
    if let Some((center, width)) = window {
        let item = with(Dataset::new(), |item| set_window(item, center, width));
        set.set_sequence(tags::FRAME_VOILUT_SEQUENCE, vec![item])
            .unwrap();
    }
    set
}

/// The window frame `index` was rendered with, and what was wrong.
fn window_and_issues(set: &Dataset<'_>, index: usize) -> (f64, Vec<RenderIssue>) {
    let rendered = render_frame(set, index, &Voi::Default).unwrap();
    let window = rendered.applied().voi().window().unwrap();
    (window.center(), rendered.applied().issues().to_vec())
}

#[test]
fn functional_groups_go_by_the_frame() {
    // Covers: REQ-CODEC-0012
    let own = |center| groups(None, Some((center, "10")));
    let set = enhanced(
        3,
        groups(Some(("2", "0")), None),
        vec![own("5"), own("6"), own("7")],
    );
    // One at the top level is not used.
    let set = with(set, |set| {
        set_window(set, "99", "1");
        set_rescale(set, "1", "99");
    });
    // The shared rescale doubles 10, and each frame has its own window: LINEAR_EXACT it is not.
    for (index, center) in [5.0, 6.0, 7.0].into_iter().enumerate() {
        assert_eq!(window_and_issues(&set, index), (center, vec![]));
        let picture = render_frame(&set, index, &window(20.0, 1.0, LINEAR)).unwrap();
        assert_eq!(picture.pixels(), [0, 255], "20 is above 19.5");
        let picture = render_frame(&set, index, &window(21.0, 1.0, LINEAR)).unwrap();
        assert_eq!(picture.pixels(), [0, 0], "and not above 20.5");
        let listed: Vec<_> = Renderer::of(&set)
            .windows(index)
            .map(|choice| (choice.index(), choice.window().center()))
            .collect();
        assert_eq!(listed, [(0, center)]);
    }

    // The shared window where the frame has none, and that of the image where neither has one.
    let set = enhanced(2, own("4"), vec![own("5"), Dataset::new()]);
    assert_eq!(window_and_issues(&set, 1), (4.0, vec![]));
    // The frame's where both have one, which is reported.
    let both = RenderIssue::InBothGroups {
        sequence: tags::FRAME_VOILUT_SEQUENCE,
    };
    assert_eq!(window_and_issues(&set, 0), (5.0, vec![both]));
    let twice = groups(Some(("1", "0")), None);
    let set = enhanced(1, twice.clone(), vec![twice]);
    let both = RenderIssue::InBothGroups {
        sequence: tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE,
    };
    assert_eq!(rendered(&set, &Voi::Default).1.issues(), [both]);
    let set = enhanced(1, Dataset::new(), vec![Dataset::new()]);
    let set = with(set, |set| set_window(set, "8", "10"));
    assert_eq!(window_and_issues(&set, 0), (8.0, vec![]));
    // An empty macro is none.
    let set = enhanced(1, own("4"), vec![groups(Some(("", "")), Some(("", "  ")))]);
    assert_eq!(window_and_issues(&set, 0), (4.0, vec![]));
}

#[test]
fn a_functional_group_goes_as_a_whole() {
    // Covers: REQ-CODEC-0012
    let own = |center| groups(None, Some((center, "10")));
    // The window of the frame, and not the VOI LUT of the image as well.
    let set = with(enhanced(1, Dataset::new(), vec![own("5")]), |set| {
        let table = lut([2, 0, 8], &[1, 2]);
        set.set_sequence(tags::VOILUT_SEQUENCE, vec![table])
            .unwrap();
    });
    assert_eq!(window_and_issues(&set, 0), (5.0, vec![]));
    assert_eq!(Renderer::of(&set).voi_luts(0).count(), 0);
    let error = RenderError::NoVoiLut { frame: 0, index: 0 };
    assert_eq!(render_frame(&set, 0, &Voi::LutAt(0)), Err(error));

    // That a window of the frame cannot be used does not bring the shared one back: the frame is
    // shown by its values, 0 and 10.
    let bad = groups(None, Some(("5", "0")));
    let set = enhanced(1, own("4"), vec![bad]);
    let both = RenderIssue::InBothGroups {
        sequence: tags::FRAME_VOILUT_SEQUENCE,
    };
    let none = RenderIssue::WindowsNotUsable { first: 0, count: 1 };
    let (pixels, applied) = rendered(&set, &Voi::Default);
    assert_eq!(pixels, [0, 255]);
    let over = Window::new(5.0, 10.0, EXACT).unwrap();
    assert_eq!(*applied.voi(), AppliedVoi::Values(Some(over)));
    assert_eq!(applied.issues(), [both, none]);
}

#[test]
fn functional_groups_with_several_items() {
    // Covers: REQ-CODEC-0012
    let twice = |mut set: Dataset<'static>, sequence| {
        let item = set.item(sequence, 0).unwrap().clone();
        let other = with(Dataset::new(), |set| {
            set_window(set, "77", "1");
            set_rescale(set, "77", "0");
        });
        set.set_sequence(sequence, vec![item, other]).unwrap();
        set
    };
    for sequence in [
        tags::FRAME_VOILUT_SEQUENCE,
        tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE,
    ] {
        let several = RenderIssue::SeveralItems { sequence, items: 2 };
        let one = groups(Some(("2", "0")), Some(("20", "1")));
        let set = enhanced(1, Dataset::new(), vec![twice(one, sequence)]);
        let (pixels, applied) = rendered(&set, &Voi::Default);
        assert_eq!(pixels, [0, 255], "20 is above 19.5");
        assert_eq!(applied.issues(), [several]);
    }

    // Of the shared groups, once for both, and not where the frame has both of its own.
    let sequence = tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
    let several = RenderIssue::SeveralItems { sequence, items: 2 };
    let shared = vec![
        groups(Some(("2", "0")), Some(("4", "10"))),
        groups(None, Some(("77", "10"))),
    ];
    let set = |own| {
        with(enhanced(1, Dataset::new(), vec![own]), |set| {
            set.set_sequence(sequence, shared.clone()).unwrap();
        })
    };
    assert_eq!(
        window_and_issues(&set(Dataset::new()), 0),
        (4.0, vec![several.clone()])
    );
    let (_, issues) = window_and_issues(&set(groups(Some(("1", "0")), None)), 0);
    assert!(issues.contains(&several));
    let both = groups(Some(("1", "0")), Some(("5", "10")));
    let (_, issues) = window_and_issues(&set(both), 0);
    assert!(!issues.contains(&several));
}

#[test]
fn a_frame_without_an_item_has_the_shared_groups() {
    // Covers: REQ-CODEC-0012
    let own = groups(None, Some(("5", "10")));
    let set = enhanced(2, groups(None, Some(("4", "10"))), vec![own]);
    let no_item = RenderIssue::NoFrameItem { items: 1 };
    assert_eq!(window_and_issues(&set, 1), (4.0, vec![no_item]));
    assert_eq!(Renderer::of(&set).windows(usize::MAX).count(), 1);
    // Without the sequence at all there is nothing wrong.
    let set = enhanced(2, groups(None, Some(("4", "10"))), vec![]);
    assert_eq!(window_and_issues(&set, 1), (4.0, vec![]));
}

#[test]
fn the_modality_lut_of_an_x_ray_image_can_lead_away_from_the_display() {
    // Covers: REQ-CODEC-0012
    let turned = |class: &str, relationship: &str| {
        with(image(16, false, &TO_TEN), |set| {
            set.set_uid(tags::SOP_CLASS_UID, class).unwrap();
            set.set_str(tags::PIXEL_INTENSITY_RELATIONSHIP, relationship)
                .unwrap();
            let entries: Vec<u16> = (0..=10).rev().collect();
            let table = lut([11, 0, 16], &entries);
            set.set_sequence(tags::MODALITY_LUT_SEQUENCE, vec![table])
                .unwrap();
        })
    };
    let xa = uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE;
    let xrf = uids::X_RAY_RADIOFLUOROSCOPIC_IMAGE_STORAGE;
    let planes = uids::X_RAY_ANGIOGRAPHIC_BI_PLANE_IMAGE_STORAGE;
    for (class, relationship) in [
        (xa, "LOG"),
        (xa, "DISP"),
        (xrf, "LOG"),
        (xrf, "DISP"),
        (planes, "LOG"),
        (planes, "DISP"),
    ] {
        let (pixels, applied) = rendered(&turned(class, relationship), &Voi::Values);
        assert_eq!((pixels[0], pixels[10]), (0, 255), "{class} {relationship}");
        let relationship = relationship.to_owned();
        let left_out = RenderIssue::ModalityLutNotForDisplay { relationship };
        assert_eq!(applied.issues(), [left_out]);
    }
    let dx = uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION;
    for (class, relationship) in [(xa, "LIN"), (dx, "LOG")] {
        let pixels = pixels(&turned(class, relationship), &Voi::Values);
        assert_eq!((pixels[0], pixels[10]), (255, 0), "{class} {relationship}");
    }
    // Without a LUT there is nothing to leave out.
    let set = with(turned(xa, "LOG"), |set| {
        set.remove(tags::MODALITY_LUT_SEQUENCE);
    });
    assert_eq!(pixels(&set, &Voi::Values)[10], 255);
}

/// `set` rendered by default: its pixels, and the one thing that is wrong with it.
#[track_caller]
fn with_issue(set: &Dataset<'_>) -> (Vec<u8>, RenderIssue) {
    let (pixels, applied) = rendered(set, &Voi::Default);
    let [issue] = applied.issues() else {
        panic!("{:?}", applied.issues());
    };
    assert!(
        issue.to_string().contains("(0028,"),
        "names the attribute: {issue}"
    );
    (pixels, issue.clone())
}

const PLAIN: [u8; 11] = [0, 26, 51, 77, 102, 128, 153, 179, 204, 230, 255];

#[test]
fn a_rescale_that_cannot_be_used_is_none() {
    // Covers: REQ-CODEC-0012
    let cases: [(&[(Tag, &str)], _, _); 7] = [
        (
            &[(tags::RESCALE_SLOPE, "0"), (tags::RESCALE_INTERCEPT, "5")],
            Some(0.0),
            Some(5.0),
        ),
        (
            &[(tags::RESCALE_SLOPE, "two"), (tags::RESCALE_INTERCEPT, "5")],
            None,
            Some(5.0),
        ),
        (
            &[
                (tags::RESCALE_SLOPE, "NaN"),
                (tags::RESCALE_INTERCEPT, "inf"),
            ],
            None,
            None,
        ),
        (
            &[
                (tags::RESCALE_SLOPE, "1e999"),
                (tags::RESCALE_INTERCEPT, "0"),
            ],
            None,
            Some(0.0),
        ),
        (&[(tags::RESCALE_SLOPE, "2")], Some(2.0), None),
        (&[(tags::RESCALE_INTERCEPT, "2")], None, Some(2.0)),
        (
            &[
                (tags::RESCALE_SLOPE, "2\\3"),
                (tags::RESCALE_INTERCEPT, "5"),
            ],
            None,
            Some(5.0),
        ),
    ];
    for (attributes, slope, intercept) in cases {
        let set = with(image(16, false, &TO_TEN), |set| {
            for (tag, value) in attributes {
                set_ds(set, *tag, value);
            }
        });
        let issue = RenderIssue::RescaleNotUsable { slope, intercept };
        assert_eq!(with_issue(&set), (PLAIN.to_vec(), issue));
    }
    // Empty ones are absent.
    let set = with(image(16, false, &TO_TEN), |set| set_rescale(set, "", " "));
    assert_eq!(pixels(&set, &Voi::Default), PLAIN);
}

#[test]
fn a_modality_lut_goes_before_a_rescale() {
    // Covers: REQ-CODEC-0012
    let entries: Vec<u16> = (0..=10).rev().collect();
    let turned = lut([11, 0, 16], &entries);
    let set = |items: Vec<Dataset<'static>>| {
        with(image(16, false, &TO_TEN), |set| {
            set.set_sequence(tags::MODALITY_LUT_SEQUENCE, items)
                .unwrap();
            set_rescale(set, "3", "0");
        })
    };
    let mut down = PLAIN.to_vec();
    down.reverse();
    let both = RenderIssue::ModalityLutAndRescale;
    assert_eq!(with_issue(&set(vec![turned.clone()])), (down, both));
    // One that is none leaves the rescale, which is a line as well.
    let sequence = tags::MODALITY_LUT_SEQUENCE;
    let none = RenderIssue::LutsNotUsable {
        sequence,
        first: 0,
        count: 1,
    };
    let empty = lut([11, 0, 16], &[]);
    assert_eq!(with_issue(&set(vec![empty])), (PLAIN.to_vec(), none));
    // An item with nothing in it is an absent one.
    assert_eq!(pixels(&set(vec![Dataset::new()]), &Voi::Default), PLAIN);
    // One item is allowed.
    let two = with(set(vec![turned.clone(), turned]), |set| {
        set.remove(tags::RESCALE_SLOPE);
        set.remove(tags::RESCALE_INTERCEPT);
    });
    let several = RenderIssue::SeveralItems { sequence, items: 2 };
    assert_eq!(with_issue(&two).1, several);
}

#[test]
fn the_first_usable_item_of_several_modality_luts_is_used() {
    // Covers: REQ-CODEC-0012
    let sequence = tags::MODALITY_LUT_SEQUENCE;
    let set = |items: Vec<Dataset<'static>>| {
        with(image(16, false, &[0, 1]), |set| {
            set.set_sequence(sequence, items).unwrap();
        })
    };
    let usable = lut([2, 0, 8], &[200, 100]);
    let several = |items| RenderIssue::SeveralItems { sequence, items };
    let after_empty = set(vec![Dataset::new(), usable.clone()]);
    let (_, issue) = with_issue(&after_empty);
    assert_eq!(issue, several(2));
    assert!(issue.to_string().contains("the first usable one is used"));
    // 200 and 100 are what the full range of 8 bits shows as they are.
    let (pixels, _) = rendered(&after_empty, &Voi::FullRange);
    assert_eq!(pixels, [200, 100]);

    let none = lut([2, 0, 8], &[]);
    let after_none = set(vec![Dataset::new(), none.clone(), usable, none.clone()]);
    let (pixels, applied) = rendered(&after_none, &Voi::FullRange);
    assert_eq!(pixels, [200, 100]);
    let passed = |count| RenderIssue::LutsNotUsable {
        sequence,
        first: 1,
        count,
    };
    assert_eq!(applied.issues(), [passed(1), several(4)]);
    // Without a usable one, all are counted.
    let (_, issue) = with_issue(&set(vec![Dataset::new(), none.clone(), none]));
    assert_eq!(issue, passed(2));
}

#[test]
fn windows_that_cannot_be_used_are_passed_over() {
    // Covers: REQ-CODEC-0012
    // Number 2 can be used, and 4; 5 has no width.
    let set = with(image(16, false, &TO_TEN), |set| {
        set_window(set, "5\\x\\5 \\\\6\\7", "0\\10\\ 10\\10\\12");
        let text = "zero\\text\\Lunge\u{df}\\\\\\";
        let text = text.replace('\u{df}', "\u{1}").into_bytes();
        let text: Vec<u8> = text
            .into_iter()
            .map(|b| if b == 1 { 0xDF } else { b })
            .collect();
        set.set_str(tags::SPECIFIC_CHARACTER_SET, "ISO_IR 100")
            .unwrap();
        set.insert(DataElement::bytes(
            tags::WINDOW_CENTER_WIDTH_EXPLANATION,
            Vr::Lo,
            text,
        ));
    });
    let passed = RenderIssue::WindowsNotUsable { first: 0, count: 4 };
    let expected = vec![0, 28, 57, 85, 113, 142, 170, 198, 227, 255, 255];
    assert_eq!(with_issue(&set), (expected, passed));

    let renderer = Renderer::of(&set);
    let listed: Vec<_> = renderer
        .windows(0)
        .map(|choice| {
            (
                choice.index(),
                choice.window().width(),
                choice.explanation(),
            )
        })
        .collect();
    assert_eq!(listed, [(2, 10.0, Some("Lunge\u{df}")), (4, 12.0, None)]);
    // A number is the one the file gives, and one that is asked for has nothing to pass over.
    let (_, applied) = rendered(&set, &Voi::WindowAt(4));
    assert_eq!(
        applied.voi().window(),
        Some(Window::linear(6.0, 12.0).unwrap())
    );
    assert_eq!(applied.issues(), []);
    for index in [0, 1, 3, 5, 6, usize::MAX] {
        let error = RenderError::NoWindow { frame: 0, index };
        assert_eq!(render_frame(&set, 0, &Voi::WindowAt(index)), Err(error));
    }

    // Without any that can be used, the values of the frame.
    for (center, width) in [("5", "0"), ("5", "-10"), ("5", "a"), ("5", ""), ("", "10")] {
        let set = with(image(16, false, &TO_TEN), |set| {
            set_window(set, center, width);
        });
        let none = RenderIssue::WindowsNotUsable { first: 0, count: 1 };
        assert_eq!(
            with_issue(&set),
            (PLAIN.to_vec(), none),
            "{center:?} {width:?}"
        );
    }
    // Longer than an explicit VR has room for.
    let set = with(image(16, false, &TO_TEN), |set| {
        set_window(set, &"5\\".repeat(40_000), &"9\\".repeat(40_000));
    });
    assert_eq!(
        with_issue(&set),
        (
            PLAIN.to_vec(),
            RenderIssue::WindowsNotUsable { first: 0, count: 1 }
        )
    );
}

#[test]
fn a_window_too_narrow_for_linear_is_exact() {
    // Covers: REQ-CODEC-0012
    // c = 0.5, w = 0.5 is a line from 0.25 to 0.75; x / 10: 0.3 is 0.05 * 510 = 25.5.
    let set = with(image(16, false, &TO_TEN), |set| {
        set_rescale(set, "0.1", "0");
        set_window(set, "0.5", "0.5");
    });
    let narrow = RenderIssue::WindowBelowOne {
        index: 0,
        width: 0.5,
    };
    let (pixels, issue) = with_issue(&set);
    assert_eq!(issue, narrow);
    // 0.4 is 0.15 * 510 = 76.5, 0.5 is 127.5, 0.6 is 178.5 and 0.7 is 229.5, each within an f64 of it.
    let around = [0, 0, 0, 25, 76, 127, 178, 229, 255, 255, 255];
    let near = |(pixel, low): (&u8, &u8)| (*low..=low.saturating_add(1)).contains(pixel);
    assert!(pixels.iter().zip(&around).all(near), "{pixels:?}");
    // Where the file says so, it is all right.
    let set = with(set, |set| {
        set.set_str(tags::VOILUT_FUNCTION, "LINEAR_EXACT").unwrap();
    });
    assert_eq!(self::pixels(&set, &Voi::Default), pixels);
}

#[test]
fn an_unknown_function_is_linear() {
    // Covers: REQ-CODEC-0012
    let set = with(image(16, false, &TO_TEN), |set| {
        set_window(set, "5", "10");
        set.set_str(tags::VOILUT_FUNCTION, "CUBIC").unwrap();
    });
    let unknown = RenderIssue::VoiLutFunction("CUBIC".to_owned());
    let expected = vec![0, 28, 57, 85, 113, 142, 170, 198, 227, 255, 255];
    assert_eq!(with_issue(&set), (expected, unknown));
    // It is of no account for a window of the caller.
    assert_eq!(pixels(&set, &window(5.0, 10.0, EXACT)), PLAIN);
}

#[test]
fn a_lookup_table_that_is_not_as_its_descriptor_says() {
    // Covers: REQ-CODEC-0012
    let sequence = tags::VOILUT_SEQUENCE;
    let set = |item: Dataset<'static>, signed: bool, values: &[i32]| {
        with(image(16, signed, values), |set| {
            set.set_sequence(sequence, vec![item]).unwrap();
        })
    };
    let of = |item, values: &[i32]| with_issue(&set(item, false, values));
    let (index, five) = (0, [0, 1, 2, 3, 4]);

    // Shorter: its last entry goes on. Longer: the rest is ignored.
    let length = |stated, held| RenderIssue::LutLength {
        sequence,
        index,
        stated,
        held,
    };
    let short = lut([4, 0, 16], &[0, 25_700]);
    assert_eq!(
        of(short, &five),
        (vec![0, 100, 100, 100, 100], length(4, 2))
    );
    let long = lut([2, 0, 16], &[0, 25_700, 51_400]);
    assert_eq!(of(long, &five), (vec![0, 100, 100, 100, 100], length(2, 3)));
    // Entries of 10 bits where 8 are stated: 255 x / 1023. 512 is 127.62, and 256 is 63.8.
    let bits = |stated, used| RenderIssue::LutBits {
        sequence,
        index,
        stated,
        used,
    };
    let high = lut([4, 0, 8], &[0, 256, 512, 1023]);
    assert_eq!(of(high, &five), (vec![0, 64, 128, 255, 255], bits(8, 10)));
    let none = lut([2, 0, 0], &[0, 3]);
    assert_eq!(of(none, &five[..2]), (vec![0, 255], bits(0, 2)));
    let many = lut([2, 0, 99], &[0, 65_535]);
    assert_eq!(of(many, &five[..2]), (vec![0, 255], bits(99, 16)));

    // The first value mapped is -1, and says US.
    let unsigned = lut_as(Vr::Us, [2, 0xFFFF, 8], vec![0, 200]);
    let first = RenderIssue::LutFirstValue {
        sequence,
        index,
        stated: 0xFFFF,
        used: -1,
    };
    let set = set(unsigned, true, &[-1, 0]);
    assert_eq!(with_issue(&set), (vec![0, 200], first));
}

#[test]
fn entries_of_8_bits_that_are_too_few() {
    // Covers: REQ-CODEC-0012
    let sequence = tags::VOILUT_SEQUENCE;
    let shown = |count: i32, data: Vec<u8>| {
        let set = with(image(16, false, &[0, 1, 2, 3]), |set| {
            let table = lut_as(Vr::Us, [count, 0, 8], data);
            set.set_sequence(sequence, vec![table]).unwrap();
        });
        let (pixels, applied) = rendered(&set, &Voi::Default);
        let held = match applied.issues() {
            [] => None,
            [RenderIssue::LutLength { held, .. }] => Some(*held),
            issues => panic!("{issues:?}"),
        };
        (<[u8; 4]>::try_from(pixels).unwrap(), held)
    };
    // In 16 bits each, by their higher bytes.
    let truncated = words(&[10, 20, 30]);
    assert_eq!(shown(4, truncated), ([10, 20, 30, 30], Some(3)));
    assert_eq!(shown(4, words(&[10])), ([10; 4], Some(1)));
    // One after the other: too few, or too many.
    assert_eq!(shown(4, vec![10, 20]), ([10, 20, 20, 20], Some(2)));
    assert_eq!(shown(4, vec![10, 0, 20]), ([10, 0, 20, 20], Some(3)));
    let long = vec![10, 20, 30, 40, 50, 60];
    assert_eq!(shown(4, long), ([10, 20, 30, 40], Some(6)));
    // As many as stated, whatever they are.
    assert_eq!(shown(4, vec![10, 0, 20, 0]), ([10, 0, 20, 0], None));
    assert_eq!(shown(3, vec![10, 0, 20, 0]), ([10, 0, 20, 20], None));
}

#[test]
fn the_first_value_mapped_is_as_signed_as_the_input() {
    // Covers: REQ-CODEC-0012
    // 40000 in the VR SS, -25536.
    let table = || lut_as(Vr::Ss, [3, 40_000, 8], vec![10, 20, 30]);
    let first = |sequence| RenderIssue::LutFirstValue {
        sequence,
        index: 0,
        stated: -25_536,
        used: 40_000,
    };
    let around = [39_999, 40_000, 40_001, 40_002];
    // Of unsigned stored values.
    for sequence in [tags::VOILUT_SEQUENCE, tags::MODALITY_LUT_SEQUENCE] {
        let set = with(image(16, false, &around), |set| {
            set.set_sequence(sequence, vec![table()]).unwrap();
        });
        let voi = if sequence == tags::VOILUT_SEQUENCE {
            Voi::Default
        } else {
            Voi::FullRange
        };
        let (pixels, applied) = rendered(&set, &voi);
        assert_eq!(pixels, [10, 10, 20, 30]);
        assert_eq!(applied.issues(), [first(sequence)]);
    }
    // Of the output of a Modality LUT, which is unsigned if the stored values are not.
    let set = with(image(16, true, &[-1, 0, 1, 2]), |set| {
        let modality = lut([4, -1, 16], &[39_999, 40_000, 40_001, 40_002]);
        set.set_sequence(tags::MODALITY_LUT_SEQUENCE, vec![modality])
            .unwrap();
        set.set_sequence(tags::VOILUT_SEQUENCE, vec![table()])
            .unwrap();
    });
    let unsigned = first(tags::VOILUT_SEQUENCE);
    assert_eq!(with_issue(&set), (vec![10, 10, 20, 30], unsigned));
    // After a rescale either VR can be, so it says what the number is.
    let set = with(image(16, false, &around), |set| {
        set_rescale(set, "1", "0");
        set.set_sequence(tags::VOILUT_SEQUENCE, vec![table()])
            .unwrap();
    });
    assert_eq!(pixels(&set, &Voi::Default), [30; 4]);
}

#[test]
fn a_first_value_that_the_input_cannot_have_is_kept() {
    // Covers: REQ-CODEC-0012
    let data = vec![0, 80, 160, 255];
    let kept = |sequence, first| RenderIssue::LutFirstValue {
        sequence,
        index: 0,
        stated: first,
        used: first,
    };
    // -1 in SS: 65535 is none of 12 bits, so 0 has the second entry.
    for sequence in [tags::VOILUT_SEQUENCE, tags::MODALITY_LUT_SEQUENCE] {
        let set = with(image(12, false, &[0, 1, 2]), |set| {
            let table = lut_as(Vr::Ss, [4, -1, 8], data.clone());
            set.set_sequence(sequence, vec![table]).unwrap();
        });
        let voi = if sequence == tags::VOILUT_SEQUENCE {
            Voi::Default
        } else {
            Voi::FullRange
        };
        let (pixels, applied) = rendered(&set, &voi);
        assert_eq!(pixels, [80, 160, 255]);
        assert_eq!(applied.issues(), [kept(sequence, -1)]);
        assert!(applied.issues()[0].to_string().contains("kept as it is"));
    }
    // Nor is it of the output of a Modality LUT of 8 bits.
    let sequence = tags::VOILUT_SEQUENCE;
    let set = with(image(16, false, &[0, 1, 2]), |set| {
        let modality = lut([3, 0, 8], &[0, 1, 2]);
        set.set_sequence(tags::MODALITY_LUT_SEQUENCE, vec![modality])
            .unwrap();
        let table = lut_as(Vr::Ss, [4, -1, 8], data.clone());
        set.set_sequence(sequence, vec![table]).unwrap();
    });
    assert_eq!(with_issue(&set), (vec![80, 160, 255], kept(sequence, -1)));
    // The other way: 40000 in US is -25536 for 16 signed bits, and not for 12, nor after a rescale
    // from -1000 to 64535.
    let table = || lut_as(Vr::Us, [2, 40_000, 8], vec![10, 20]);
    let voi = |set: Dataset<'static>| {
        with(set, |set| {
            set.set_sequence(sequence, vec![table()]).unwrap();
        })
    };
    let read = RenderIssue::LutFirstValue {
        sequence,
        index: 0,
        stated: 40_000,
        used: -25_536,
    };
    let set = voi(image(16, true, &[-25_536, -25_535]));
    assert_eq!(with_issue(&set), (vec![10, 20], read));
    let set = voi(image(12, true, &[0, 2047]));
    assert_eq!(with_issue(&set), (vec![10, 10], kept(sequence, 40_000)));
    let rescaled = with(image(16, false, &[41_000, 41_001]), |set| {
        set_rescale(set, "1", "-1000");
    });
    let kept = kept(sequence, 40_000);
    assert_eq!(with_issue(&voi(rescaled)), (vec![10, 20], kept));
}

#[test]
fn a_table_can_start_below_the_input() {
    // Covers: REQ-CODEC-0012
    let sequence = tags::VOILUT_SEQUENCE;
    let first = |stated, used| RenderIssue::LutFirstValue {
        sequence,
        index: 0,
        stated,
        used,
    };
    let with_table = |set: Dataset<'static>, table: Dataset<'static>| {
        with(set, |set| {
            set.set_sequence(sequence, vec![table]).unwrap();
        })
    };

    // CT from -1000 to 3095, and a table from -1024 on, in US. The entry for a stored x is number
    // x + 24, and that is its value, of 12 bits: 255 (x + 24) / 4095 is 1.49, 63.8, 126.04, 188.3,
    // and for the last entry 255.
    let ramp: Vec<u16> = (0..4096).collect();
    let table = lut_as(Vr::Us, [4096, 0xFC00, 12], words(&ramp));
    let ct = with(image(12, false, &[0, 1000, 2000, 3000, 4095]), |set| {
        set_rescale(set, "1", "-1000");
    });
    let expected = (vec![1, 64, 126, 188, 255], first(0xFC00, -1024));
    assert_eq!(with_issue(&with_table(ct, table)), expected);

    // Signed stored values of 12 bits, and a table of 4200 entries from -2100 on, up to 65535. The
    // entry for x is number x + 2100: 255 (x + 2100) / 4199 is 3.2, 66.8, 127.5(3), 188.3, 251.8.
    let ramp = (0..4200_u32).map(|at| u16::try_from(at * 65_535 / 4199).unwrap());
    let ramp: Vec<u16> = ramp.collect();
    let table = lut_as(Vr::Us, [4200, -2100, 16], words(&ramp));
    let stored = image(12, true, &[-2048, -1000, 0, 1000, 2047]);
    let expected = (vec![3, 67, 128, 188, 252], first(65_536 - 2100, -2100));
    assert_eq!(with_issue(&with_table(stored, table)), expected);

    // Ten entries from -2058 on end before -2048, the lowest value there is, and are left where the
    // VR has them. The eleventh is the one for it.
    let edge = |count: u8| {
        let entries = (1..=count).map(|entry| entry * 10).collect();
        let table = lut_as(Vr::Us, [count.into(), -2058, 8], entries);
        with_issue(&with_table(image(12, true, &[-2048, 2047]), table))
    };
    let stated = 65_536 - 2058;
    assert_eq!(edge(10), (vec![10, 10], first(stated, stated)));
    assert_eq!(edge(11), (vec![110, 110], first(stated, -2058)));
}

#[test]
fn a_first_value_that_can_be_either_goes_by_the_length_of_the_table() {
    // Covers: REQ-CODEC-0012
    let sequence = tags::VOILUT_SEQUENCE;
    // Entry number i of n is 65535 i / (n - 1), and its gray 255 i / (n - 1).
    let shown = |mut set: Dataset<'static>, vr, count: i32, first: i32| {
        let last = u32::try_from(count).unwrap() - 1;
        let ramp = (0..=last).map(|at| u16::try_from(at * 65_535 / last).unwrap());
        let table = lut_as(vr, [count, first, 16], words(&ramp.collect::<Vec<_>>()));
        set.set_sequence(sequence, vec![table]).unwrap();
        let (pixels, issue) = with_issue(&set);
        let RenderIssue::LutFirstValue { stated, used, .. } = issue else {
            panic!("{issue}");
        };
        (pixels, stated, used)
    };
    let rescaled = |values: &[i32], intercept| {
        with(image(16, false, values), |set| {
            set_rescale(set, "1", intercept);
        })
    };

    // The upper half of 16 bits, up to 65535, for -1 to 65534: x - 1 has entry x - 32769.
    // 255 / 32767 times 7231, 17231, 27231 and 32766: 56.3, 134.1, 211.9, 255.0.
    let stored = [0, 20_000, 32_769, 40_000, 50_000, 60_000, 65_535];
    assert_eq!(
        shown(rescaled(&stored, "-1"), Vr::Us, 32_768, 32_768),
        (vec![0, 0, 0, 56, 134, 212, 255], 32_768, 32_768)
    );
    // From 64512 on, 4096 entries would be too many. From -1024 on, x has entry x + 1024.
    // 255 / 4095 times 1024, 2024, 3024, 4024: 63.8, 126.0, 188.3, 250.6.
    let set = image(16, false, &[0, 1000, 2000, 3000, 4000]);
    assert_eq!(
        shown(set, Vr::Ss, 4096, -1024),
        (vec![64, 126, 188, 251, 255], -1024, -1024)
    );
    // From -1 on: entry x + 1. 255 / 4095 times 1, 1001, 2001, 3001: 0.1, 62.3, 124.6, 186.9.
    let set = image(16, false, &[0, 1000, 2000, 3000, 4094, 65_535]);
    assert_eq!(
        shown(set, Vr::Ss, 4096, -1),
        (vec![0, 62, 125, 187, 255, 255], -1, -1)
    );
    // -8192 to 4095 in US, for -1024 to 64511: x - 1024 has entry x + 7168.
    // 255 / 12287 times 7168, 8168, 9168, 11168: 148.8, 169.5(1), 190.3, 231.8.
    let stored = [0, 1000, 2000, 4000, 5119, 60_000];
    assert_eq!(
        shown(rescaled(&stored, "-1024"), Vr::Us, 12_288, -8192),
        (vec![149, 170, 190, 232, 255, 255], 57_344, -8192)
    );
    // -25536 to -5537 is none of 16 unsigned bits, so it is 40000 to 59999, the VR notwithstanding.
    // Entry x - 40000: 255 / 19999 times 10000 is 127.51.
    let set = image(16, false, &[39_999, 40_000, 50_000, 59_999]);
    assert_eq!(
        shown(set, Vr::Ss, 20_000, 40_000),
        (vec![0, 0, 128, 255], -25_536, 40_000)
    );

    // Floating-point samples can have any value. 100 entries from 40000 on are possible, and what the
    // file says: 255 / 99 times 50 is 128.8. 4096 from 64512 on are not.
    let set = float_image(&[0.0, 40_000.0, 40_050.0, 40_099.0]);
    assert_eq!(
        shown(set, Vr::Us, 100, 40_000),
        (vec![0, 0, 129, 255], 40_000, 40_000)
    );
    let set = float_image(&[-1024.0, 0.0, 1000.0, 3071.0]);
    assert_eq!(
        shown(set, Vr::Us, 4096, -1024),
        (vec![0, 64, 126, 255], 64_512, -1024)
    );
}

#[test]
fn voi_luts_that_cannot_be_used_are_passed_over() {
    // Covers: REQ-CODEC-0012
    let named = with(lut([2, 0, 8], &[0, 200]), |item| {
        item.set_str(tags::LUT_EXPLANATION, "HARD").unwrap();
    });
    let two_numbers = with(lut([2, 0, 8], &[1, 2]), |item| {
        item.set_u16s(tags::LUT_DESCRIPTOR, &[2, 0]).unwrap();
    });
    let without_data = with(lut([2, 0, 8], &[1, 2]), |item| {
        item.remove(tags::LUT_DATA);
    });
    let items = vec![Dataset::new(), two_numbers, without_data, named];
    let set = with(image(16, false, &[0, 1]), |set| {
        set.set_sequence(tags::VOILUT_SEQUENCE, items).unwrap();
    });
    let sequence = tags::VOILUT_SEQUENCE;
    let passed = RenderIssue::LutsNotUsable {
        sequence,
        first: 1,
        count: 2,
    };
    assert_eq!(with_issue(&set), (vec![0, 200], passed));
    let renderer = Renderer::of(&set);
    let listed: Vec<_> = renderer
        .voi_luts(0)
        .map(|lut| (lut.index(), lut.explanation()))
        .collect();
    assert_eq!(listed, [(3, Some("HARD"))]);
    for index in [0, 1, 2, 4] {
        let error = RenderError::NoVoiLut { frame: 0, index };
        assert_eq!(render_frame(&set, 0, &Voi::LutAt(index)), Err(error));
    }
    // A window goes first where there is one, and nothing is said of the tables.
    let set = with(set, |set| set_window(set, "1", "1"));
    assert_eq!(pixels(&set, &Voi::Default), [0, 255]);
}

#[test]
fn padding_that_cannot_be_used() {
    // Covers: REQ-CODEC-0012
    let set = |value: &[u16], limit: &[u16]| {
        with(image(16, false, &TO_TEN), |set| {
            for (tag, values) in [
                (tags::PIXEL_PADDING_VALUE, value),
                (tags::PIXEL_PADDING_RANGE_LIMIT, limit),
            ] {
                if !values.is_empty() {
                    set.set_u16s(tag, values).unwrap();
                }
            }
        })
    };
    let value = RenderIssue::PaddingNotUsable {
        tag: tags::PIXEL_PADDING_VALUE,
    };
    let limit = RenderIssue::PaddingNotUsable {
        tag: tags::PIXEL_PADDING_RANGE_LIMIT,
    };
    assert_eq!(with_issue(&set(&[1, 2], &[])), (PLAIN.to_vec(), value));
    assert_eq!(
        with_issue(&set(&[], &[10])),
        (PLAIN.to_vec(), limit.clone())
    );
    assert_eq!(
        with_issue(&set(&[0], &[1, 2])),
        (vec![0, 0, 28, 57, 85, 113, 142, 170, 198, 227, 255], limit)
    );
}

#[test]
fn padding_beyond_the_bits_stored_is_read_as_the_samples() {
    // Covers: REQ-CODEC-0012
    let set = |signed, tag, stated: u16, values: &[i32]| {
        // The cells have all their bits set as the writer has them.
        with(image(12, signed, values), |set| {
            set.set_u16s(tags::PIXEL_PADDING_VALUE, &[7]).unwrap();
            set.set_u16s(tag, &[stated]).unwrap();
        })
    };
    let value = tags::PIXEL_PADDING_VALUE;
    let beyond = |tag, stated, used| RenderIssue::PaddingBeyondBits { tag, stated, used };
    // 0xF830 has 0x830, 2096, in its lowest 12 bits, and 0x0830 is -2000 in 12 bits.
    let unsigned = set(false, value, 0xF830, &[0, 10, 0xF830]);
    let issue = beyond(value, 0xF830, 0x830);
    assert_eq!(with_issue(&unsigned), (vec![0, 255, 0], issue));
    let signed = set(true, value, 0x0830, &[0, 10, -2000]);
    let issue = beyond(value, 0x830, -2000);
    assert_eq!(with_issue(&signed), (vec![0, 255, 0], issue));
    // The limit as well: 7 to 0x809, 2057.
    let limit = tags::PIXEL_PADDING_RANGE_LIMIT;
    let range = set(false, limit, 0xF809, &[0, 2000, 3000]);
    let issue = beyond(limit, 0xF809, 0x809);
    assert_eq!(with_issue(&range), (vec![0, 0, 255], issue));
    // One that a sample can have is all right.
    for (signed, stated, sample) in [(false, 0x830, 0x830), (true, 0xF830, -2000), (true, 5, 5)] {
        let set = set(signed, value, stated, &[0, 10, sample]);
        assert_eq!(pixels(&set, &Voi::Default), [0, 255, 0]);
    }
}

#[test]
fn padding_beyond_the_bits_stored_takes_no_other_pixels() {
    // Covers: REQ-CODEC-0012
    let set = |signed, value: i32, limit: Option<i32>, values: &[i32]| {
        with(image(12, signed, values), |set| {
            let word = |value: i32| value.to_le_bytes()[..2].to_vec();
            let vr = if signed { Vr::Ss } else { Vr::Us };
            for (tag, value) in [
                (tags::PIXEL_PADDING_VALUE, Some(value)),
                (tags::PIXEL_PADDING_RANGE_LIMIT, limit),
            ] {
                if let Some(value) = value {
                    set.insert(DataElement::bytes(tag, vr, word(value)));
                }
            }
        })
    };
    let value = tags::PIXEL_PADDING_VALUE;
    let limit = tags::PIXEL_PADDING_RANGE_LIMIT;
    let beyond = |tag, stated, used| RenderIssue::PaddingBeyondBits { tag, stated, used };

    // -32768 has none of the bits of a sample but 0 in its low ones, and is not it. From -1000 to
    // 2047: 255 (x + 1000) / 3047.
    let values = [-1000, -500, 0, 40, 1000, 2047];
    let shown = vec![0, 42, 84, 87, 167, 255];
    let kept = beyond(value, -32_768, -32_768);
    assert!(kept.to_string().contains("no pixel can have it"));
    for end in [None, Some(-1001)] {
        let set = set(true, -32_768, end, &values);
        assert_eq!(with_issue(&set), (shown.clone(), kept.clone()));
    }
    // What is in the range is padding all the same: now from -500, 255 (x + 500) / 2547.
    let set_to = set(true, -32_768, Some(-501), &values);
    assert_eq!(with_issue(&set_to), (vec![0, 0, 50, 54, 150, 255], kept));
    // 5000 is 904 in its low bits. 255 x / 4000.
    let values = [0, 1000, 2000, 3000, 4000];
    let above = set(false, 4001, Some(5000), &values);
    let kept = beyond(limit, 5000, 5000);
    assert_eq!(with_issue(&above), (vec![0, 64, 128, 191, 255], kept));
    // 65535 is how 4095 is with all bits above set.
    let all = set(false, 65_535, None, &[0, 1000, 2000, 3000, 4095]);
    let read = beyond(value, 65_535, 4095);
    assert_eq!(with_issue(&all), (vec![0, 85, 170, 255, 0], read));

    // Both ends as samples are, -2000 to -1792, in either order; and not if they change places: 0 to
    // 2096 is not -2000 to 0.
    let values = [-2001, -2000, -1900, -1792, 0, 10];
    for (from, to) in [(0x830, 0x900), (0x900, 0x830)] {
        let set = set(true, from, Some(to), &values);
        let (pixels, applied) = rendered(&set, &window(-3000.0, 1.0, LINEAR));
        assert_eq!(pixels, [255, 0, 0, 0, 255, 255]);
        assert_eq!(
            applied.issues(),
            [
                beyond(value, from, from - 4096),
                beyond(limit, to, to - 4096)
            ]
        );
    }
    // Both can be the same sample, -2000 here, which is not a change of places. From -1000 to 2047:
    // 255 (x + 1000) / 3047.
    let samples = [-2000, -1000, 0, 1000, 2047];
    for (from, to) in [(-2000, 0x830), (0x830, -2000)] {
        let tag = if from == 0x830 { value } else { limit };
        let shown = vec![0, 0, 84, 167, 255];
        let set = set(true, from, Some(to), &samples);
        assert_eq!(with_issue(&set), (shown, beyond(tag, 0x830, -2000)));
    }
    let set = set(true, 0, Some(0x830), &values);
    let (pixels, applied) = rendered(&set, &window(-3000.0, 1.0, LINEAR));
    assert_eq!(pixels, [255, 255, 255, 255, 0, 0]);
    assert_eq!(applied.issues(), [beyond(limit, 0x830, 0x830)]);
}

#[test]
fn integers_of_32_bits() {
    // Covers: REQ-CODEC-0012
    let set = image(32, true, &[-1_000_000, 0, 250_000, 1_000_000]);
    // (x + 1e6) / 2e6 * 255: 127.5 and 159.375. (x - 5e5) / 1e6 + 0.5, * 255: 0 and 63.75.
    assert_eq!(pixels(&set, &Voi::Default), [0, 128, 159, 255]);
    let voi = window(500_000.0, 1_000_000.0, EXACT);
    assert_eq!(pixels(&set, &voi), [0, 0, 64, 255]);
    // 255 x / (2^32 - 1) = x / 16843009, for 2^31 and 2^32 - 1 at the end.
    let set = image(32, false, &[0, 8_421_504, 8_421_505, i32::MIN, -1]);
    assert_eq!(pixels(&set, &Voi::FullRange), [0, 0, 1, 128, 255]);
    // Signed, from -2^31: 0 is 127.50000003.
    let set = image(32, true, &[i32::MIN, 0, i32::MAX]);
    assert_eq!(pixels(&set, &Voi::FullRange), [0, 128, 255]);
}

#[test]
fn an_undefined_photometric_interpretation_is_shown_as_monochrome2() {
    // Covers: REQ-CODEC-0012
    let set = with(image(16, false, &TO_TEN), |set| {
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME")
            .unwrap();
    });
    let term = PhotometricInterpretation::Other("MONOCHROME".to_owned());
    let issue = RenderIssue::PhotometricInterpretation(term);
    assert_eq!(with_issue(&set), (PLAIN.to_vec(), issue));
}

#[test]
fn a_frame_of_color_is_not_rendered() {
    // Covers: REQ-CODEC-0012
    let palette = with(image(8, false, &TO_TEN), |set| {
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "PALETTE COLOR")
            .unwrap();
    });
    let several = |term: &str| {
        with(image(8, false, &[1, 2, 3]), |set| {
            set.set_u16s(tags::COLUMNS, &[1]).unwrap();
            set.set_u16s(tags::SAMPLES_PER_PIXEL, &[3]).unwrap();
            set.set_u16s(tags::PLANAR_CONFIGURATION, &[0]).unwrap();
            set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
        })
    };
    for (set, samples) in [(palette, 1), (several("RGB"), 3), (several("ODD"), 3)] {
        let codecs = CodecRegistry::new();
        let frames = ImageFrames::of(&set, uids::EXPLICIT_VR_LITTLE_ENDIAN, &codecs).unwrap();
        let frame = frames.get(0).unwrap();
        let renderer = Renderer::of(&set);
        let error = RenderError::NotGrayscale {
            photometric_interpretation: frame.description().photometric_interpretation().clone(),
            samples_per_pixel: samples,
        };
        assert_eq!(renderer.render(&frame, &Voi::Default), Err(error.clone()));
        assert_eq!(renderer.window_of(&frame), Err(error.clone()));
        assert_eq!(renderer.rendered_len(&frame), Err(error));
    }
}

#[test]
fn a_buffer_of_another_length_is_refused() {
    // Covers: REQ-CODEC-0012
    let set = image(16, false, &TO_TEN);
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(&set, uids::EXPLICIT_VR_LITTLE_ENDIAN, &codecs).unwrap();
    let frame = frames.get(0).unwrap();
    for actual in [0, 10, 12] {
        let mut pixels = vec![1; actual];
        let result = Renderer::of(&set).render_to(&frame, &Voi::Default, &mut pixels);
        assert_eq!(
            result,
            Err(RenderError::BufferLength {
                expected: 11,
                actual
            })
        );
        assert_eq!(pixels, vec![1; actual]);
    }
}

#[test]
fn a_window_has_numbers_that_can_be_applied() {
    // Covers: REQ-CODEC-0012
    for (center, width) in [
        (f64::NAN, 1.0),
        (0.0, f64::INFINITY),
        (f64::NEG_INFINITY, 1.0),
    ] {
        let error = Window::linear(center, width).unwrap_err();
        assert!(matches!(error, WindowError::NotFinite { .. }));
    }
    for (width, function) in [(0.99, LINEAR), (0.0, EXACT), (-1.0, SIGMOID), (0.0, LINEAR)] {
        let error = Window::new(0.0, width, function);
        assert_eq!(error, Err(WindowError::Width { width, function }));
    }
    for (width, function) in [
        (1.0, LINEAR),
        (f64::MIN_POSITIVE, EXACT),
        (f64::MAX, SIGMOID),
    ] {
        assert!(Window::new(f64::MAX, width, function).is_ok());
    }
    // Windows of any size: half of 1e308 below the center, 0 is a tenth over it. 0.6 * 255 = 153.
    let set = image(16, true, &[-1, 0, 1]);
    assert_eq!(pixels(&set, &window(-1e307, 1e308, EXACT)), [153; 3]);
    assert_eq!(pixels(&set, &window(-1e307, 1e308, LINEAR)), [153; 3]);
    assert_eq!(
        pixels(&set, &window(0.0, f64::MIN_POSITIVE, EXACT)),
        [0, 128, 255]
    );
    assert_eq!(
        pixels(&set, &window(0.0, f64::MIN_POSITIVE, SIGMOID)),
        [0, 128, 255]
    );
    assert_eq!(
        pixels(&set, &window(f64::MAX, f64::MAX, SIGMOID)),
        [5; 3],
        "255 / (1 + e^4) = 4.59"
    );
}

#[test]
fn a_window_of_one_frame_goes_for_the_others() {
    // Covers: REQ-CODEC-0012
    let mut set = described(16, false, (1, 2));
    set.set_integers(tags::NUMBER_OF_FRAMES, &[2]).unwrap();
    let bytes = words(&[0, 100, 50, 150]);
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, bytes));
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(&set, uids::EXPLICIT_VR_LITTLE_ENDIAN, &codecs).unwrap();
    let renderer = Renderer::of(&set);
    let first = renderer
        .window_of(&frames.get(0).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!((first.center(), first.width()), (50.0, 100.0));
    let picture = renderer
        .render(&frames.get(1).unwrap(), &Voi::Window(first))
        .unwrap();
    assert_eq!(picture.pixels(), [128, 255]);
}

#[test]
fn a_frame_knows_its_index() {
    // Covers: REQ-CODEC-0002, REQ-CODEC-0004
    let mut native = described(8, false, (1, 2));
    native.set_integers(tags::NUMBER_OF_FRAMES, &[2]).unwrap();
    let mut compressed = native.clone();
    native.insert(DataElement::bytes(
        tags::PIXEL_DATA,
        Vr::Ob,
        vec![1, 2, 1, 2],
    ));
    let fragments = EncapsulatedPixelData::new(vec![], vec![vec![1, 2], vec![1, 2]]);
    compressed.insert(DataElement::encapsulated_pixel_data(fragments));
    let syntax = uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;
    let codecs = CodecRegistry::new();
    for set in [&native, &compressed] {
        let frames = ImageFrames::of(set, syntax, &codecs).unwrap();
        let [first, second] = [0, 1].map(|index| frames.get(index).unwrap());
        assert_eq!((first.index(), second.index()), (0, 1));
        let loaded = frames.load(1, &mut Cursor::new([])).unwrap();
        assert_eq!(loaded, second);
        // The same pixels, but not the same frame.
        assert_eq!(first.data(), second.data());
        assert_ne!(first, second);
    }
}

/// An image with a lookup table in either step, whose first values mapped are negative, a range of
/// padding, and a window.
fn full() -> Dataset<'static> {
    let mut set = with(image(16, true, &[-300, -2, -1, 0, 1, 2]), |set| {
        set.set_i16s(tags::PIXEL_PADDING_VALUE, &[-400]).unwrap();
        set.set_i16s(tags::PIXEL_PADDING_RANGE_LIMIT, &[-200])
            .unwrap();
        let modality = lut([8, -1, 16], &[0, 1, 2, 3, 4, 5, 6, 7]);
        set.set_sequence(tags::MODALITY_LUT_SEQUENCE, vec![modality])
            .unwrap();
        let voi = lut_as(
            Vr::Us,
            [14, 0, 8],
            (1..=14).map(|entry| entry * 10).collect(),
        );
        set.set_sequence(tags::VOILUT_SEQUENCE, vec![voi]).unwrap();
    });
    set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3").unwrap();
    set
}

#[test]
fn a_file_renders_alike_in_every_encoding() {
    // Covers: REQ-CODEC-0012
    let expected = [0, 10, 10, 20, 30, 40];
    assert_eq!(pixels(&full(), &Voi::Default), expected);
    let file = DicomFile::new(FileMeta::default(), full());
    for syntax in [
        TransferSyntax::ExplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::ImplicitVrLittleEndian,
    ] {
        let bytes = write_file(&file, syntax, WriteOptions::new())
            .unwrap()
            .bytes;
        let read = read_file(&bytes).unwrap();
        assert_eq!(pixels(&read.dataset, &Voi::Default), expected, "{syntax:?}");
    }
}

#[test]
fn what_was_left_unread_is_read_from_the_source() {
    // Covers: REQ-CODEC-0012
    let file = DicomFile::new(FileMeta::default(), full());
    let bytes = write_file(
        &file,
        TransferSyntax::ExplicitVrBigEndian,
        WriteOptions::new(),
    )
    .unwrap();
    let mut source = Cursor::new(bytes.bytes);
    let options = ReadOptions::new().with_defer_values_above(12);
    let file = read_file_from(&mut source, options).unwrap();
    let codecs = CodecRegistry::new();
    let syntax = file.meta.transfer_syntax_uid().unwrap();
    let frames = ImageFrames::open(&file.dataset, syntax, &codecs, &mut source).unwrap();
    let frame = frames.load(0, &mut source).unwrap();

    let opened = Renderer::open(&file.dataset, &mut source).unwrap();
    let picture = opened.render(&frame, &Voi::Default).unwrap();
    assert_eq!(picture.pixels(), [0, 10, 10, 20, 30, 40]);
    assert_eq!(opened.voi_luts(0).count(), 1);
    assert!(Renderer::open(&file.dataset, &mut Cursor::new([])).is_err());

    // Without the source, it is an error where it is needed, and nowhere else.
    let unread = Err(RenderError::Unread {
        tag: tags::LUT_DATA,
    });
    let renderer = Renderer::of(&file.dataset);
    assert_eq!(renderer.render(&frame, &Voi::Default), unread);
    assert_eq!(renderer.voi_luts(0).count(), 0);
    let mut set = file.dataset.clone();
    set.remove(tags::MODALITY_LUT_SEQUENCE);
    let renderer = Renderer::of(&set);
    assert_eq!(renderer.render(&frame, &Voi::Default), unread);
    assert_eq!(renderer.render(&frame, &Voi::LutAt(0)), unread);
    assert!(renderer.render(&frame, &Voi::Values).is_ok());
    set_window(&mut set, "0", "1");
    assert!(Renderer::of(&set).render(&frame, &Voi::Default).is_ok());
}

/// `set` as it is read from a file with the values above `above` bytes left unread, and the file.
fn unread(set: Dataset<'static>, above: u32) -> (Dataset<'static>, Cursor<Vec<u8>>) {
    let mut set = set;
    if set.get(tags::SOP_CLASS_UID).is_none() {
        set.set_uid(tags::SOP_CLASS_UID, "1.2.3").unwrap();
    }
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3").unwrap();
    let file = DicomFile::new(FileMeta::default(), set);
    let syntax = TransferSyntax::ExplicitVrLittleEndian;
    let bytes = write_file(&file, syntax, WriteOptions::new()).unwrap();
    let mut source = Cursor::new(bytes.bytes);
    let options = ReadOptions::new().with_defer_values_above(above);
    let set = read_file_from(&mut source, options).unwrap().dataset;
    (set, source)
}

/// The one frame of `set`, by a renderer that has read what was left unread.
fn opened(set: &Dataset<'_>, source: &mut Cursor<Vec<u8>>) -> Rendered {
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(set, uids::EXPLICIT_VR_LITTLE_ENDIAN, &codecs).unwrap();
    let renderer = Renderer::open(set, source).unwrap();
    let frame = frames.get(0).unwrap();
    renderer.render(&frame, &Voi::Default).unwrap()
}

/// A value of 40 bytes, padded.
fn long(term: &str) -> Vec<u8> {
    format!("{term:40}").into_bytes()
}

#[test]
fn whether_the_modality_lut_is_for_display_can_be_unread() {
    // Covers: REQ-CODEC-0012
    let xa = uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE;
    let relationship = tags::PIXEL_INTENSITY_RELATIONSHIP;
    let set = |class: &str, term: Vec<u8>, table: bool| {
        with(image(16, false, &TO_TEN), |set| {
            set.set_uid(tags::SOP_CLASS_UID, class).unwrap();
            set.insert(DataElement::bytes(relationship, Vr::Cs, term));
            if table {
                let entries: Vec<u16> = (0..=10).rev().collect();
                let table = lut([11, 0, 16], &entries);
                set.set_sequence(tags::MODALITY_LUT_SEQUENCE, vec![table])
                    .unwrap();
            }
        })
    };
    let term = |term: &str| term.as_bytes().to_vec();
    // The UID has 28 characters, the pixels 22 bytes.
    let class = Some(tags::SOP_CLASS_UID);
    for (set, above, tag) in [
        (set(xa, term("LOG "), true), 24, class),
        (set(xa, long("LOG"), true), 24, class),
        (set(xa, long("LOG"), true), 32, Some(relationship)),
        // One of the two is enough to rule it out, and so is that there is nothing to leave out.
        (set(xa, term("LIN "), true), 24, None),
        (set(xa, vec![], true), 24, None),
        (set("1.2.3", long("LOG"), true), 24, None),
        (set(xa, long("LOG"), false), 24, None),
    ] {
        let (set, mut source) = unread(set, above);
        let error = tag.map(|tag| RenderError::Unread { tag });
        for voi in [Voi::Default, Voi::FullRange, window(5.0, 10.0, LINEAR)] {
            assert_eq!(render_frame(&set, 0, &voi).err(), error);
        }
        // With the source, what is LOG is known.
        let left_out = opened(&set, &mut source);
        assert_eq!(
            left_out.applied().issues().len(),
            usize::from(tag.is_some())
        );
    }
}

#[test]
fn what_a_window_is_can_be_unread() {
    // Covers: REQ-CODEC-0012
    let function = tags::VOILUT_FUNCTION;
    let set = |width: &str| {
        with(image(16, false, &TO_TEN), |set| {
            set_window(set, "5", width);
            set.insert(DataElement::bytes(function, Vr::Cs, long("SIGMOID")));
        })
    };
    let (sigmoid, mut source) = unread(set("10"), 24);
    let error = Err(RenderError::Unread { tag: function });
    assert_eq!(render_frame(&sigmoid, 0, &Voi::Default), error);
    assert_eq!(render_frame(&sigmoid, 0, &Voi::WindowAt(0)), error);
    assert_eq!(Renderer::of(&sigmoid).windows(0).count(), 0);
    assert_eq!(pixels(&sigmoid, &Voi::Values), PLAIN);
    let expected = [30, 43, 59, 79, 102, 128, 153, 176, 196, 212, 225];
    assert_eq!(opened(&sigmoid, &mut source).pixels(), expected);
    // It is of no account without a window that can be used.
    let (none, _) = unread(set("0"), 24);
    let passed = RenderIssue::WindowsNotUsable { first: 0, count: 1 };
    assert_eq!(with_issue(&none), (PLAIN.to_vec(), passed));

    // An explanation that was left unread is absent, and all else is there.
    let named = with(image(16, false, &TO_TEN), |set| {
        set_window(set, "5", "10");
        let tag = tags::WINDOW_CENTER_WIDTH_EXPLANATION;
        set.insert(DataElement::bytes(tag, Vr::Lo, long("BONE")));
    });
    let (named, mut source) = unread(named, 24);
    let explanation = |renderer: &Renderer| {
        let choice = renderer.windows(0).next().unwrap();
        choice.explanation().map(str::to_owned)
    };
    assert_eq!(explanation(&Renderer::of(&named)), None);
    assert!(render_frame(&named, 0, &Voi::Default).is_ok());
    let renderer = Renderer::open(&named, &mut source).unwrap();
    assert_eq!(explanation(&renderer).as_deref(), Some("BONE"));
}

#[test]
fn a_rescale_that_is_unread_beside_a_table_is_one() {
    // Covers: REQ-CODEC-0012
    let slope = tags::RESCALE_SLOPE;
    let set = |tables: Vec<Dataset<'static>>| {
        let set = with(image(16, false, &[0, 1]), |set| {
            set.set_sequence(tags::MODALITY_LUT_SEQUENCE, tables)
                .unwrap();
            set.insert(DataElement::bytes(slope, Vr::Ds, vec![b'1'; 80]));
        });
        unread(set, 24).0
    };
    let (pixels, applied) = rendered(&set(vec![lut([2, 0, 8], &[200, 100])]), &Voi::FullRange);
    assert_eq!(pixels, [200, 100]);
    assert_eq!(applied.issues(), [RenderIssue::ModalityLutAndRescale]);
    let error = Err(RenderError::Unread { tag: slope });
    assert_eq!(render_frame(&set(vec![]), 0, &Voi::Default), error);
}

/// Bytes that are likely to be something in one of the attributes, or anything.
fn value() -> impl Strategy<Value = Vec<u8>> {
    let texts = [
        "",
        " ",
        "0",
        "1",
        "-1",
        "0.5",
        "1e308",
        "-1e308",
        "1e-320",
        "40\\400",
        "0\\1\\",
        "NaN",
        "\\\\",
        "LINEAR",
        "SIGMOID",
        "LINEAR_EXACT",
        "LOG",
        "65535",
    ];
    let numbers = select(vec![
        0_u16, 1, 2, 3, 8, 12, 16, 17, 255, 0x7FFF, 0x8000, 0xFFFF,
    ]);
    prop_oneof![
        select(texts.map(|text| text.as_bytes().to_vec()).to_vec()),
        vec(numbers, 0..5).prop_map(|numbers| words(&numbers)),
        vec(any::<u8>(), 0..20),
        select(vec![f32::NAN, f32::INFINITY, 0.0, -1.5]).prop_map(|v| v.to_le_bytes().to_vec()),
        select(vec![f64::NAN, f64::INFINITY, 0.0, 1e300]).prop_map(|v| v.to_le_bytes().to_vec()),
    ]
}

/// A VR the attribute `tag` has, or now and then another.
fn vr(tag: Tag) -> impl Strategy<Value = Vr> {
    let own = dcmkit::dictionary::get(tag).unwrap().vrs.to_vec();
    prop_oneof![9 => select(own), 1 => select(vec![Vr::Un, Vr::Ds, Vr::Us, Vr::Ss, Vr::Ow])]
}

fn elements(tags: &'static [Tag]) -> impl Strategy<Value = Dataset<'static>> {
    let element = select(tags).prop_flat_map(|tag| (Just(tag), vr(tag), value()));
    vec(element, 0..tags.len() * 2).prop_map(|elements| {
        let mut set = Dataset::new();
        for (tag, vr, value) in elements {
            set.insert(DataElement::bytes(tag, vr, value));
        }
        set
    })
}

/// Any of the attributes of the first two steps, the sequences of them included.
fn steps() -> impl Strategy<Value = Dataset<'static>> {
    const NUMBERS: &[Tag] = &[
        tags::RESCALE_SLOPE,
        tags::RESCALE_INTERCEPT,
        tags::WINDOW_CENTER,
        tags::WINDOW_WIDTH,
        tags::VOILUT_FUNCTION,
        tags::WINDOW_CENTER_WIDTH_EXPLANATION,
    ];
    const TABLE: &[Tag] = &[tags::LUT_DESCRIPTOR, tags::LUT_DATA, tags::LUT_EXPLANATION];
    let items = || prop_oneof![Just(vec![]), vec(elements(TABLE), 0..3)];
    (elements(NUMBERS), items(), items()).prop_map(|(mut set, modality, voi)| {
        for (tag, items) in [
            (tags::MODALITY_LUT_SEQUENCE, modality),
            (tags::VOILUT_SEQUENCE, voi),
        ] {
            if !items.is_empty() {
                set.set_sequence(tag, items).unwrap();
            }
        }
        set
    })
}

fn functional_groups() -> impl Strategy<Value = Dataset<'static>> {
    let items = || vec(steps(), 0..3);
    (items(), items()).prop_map(|(modality, voi)| {
        let mut set = Dataset::new();
        for (tag, items) in [
            (tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE, modality),
            (tags::FRAME_VOILUT_SEQUENCE, voi),
        ] {
            if !items.is_empty() {
                set.set_sequence(tag, items).unwrap();
            }
        }
        set
    })
}

/// An image of two frames of any samples, with any attributes of rendering.
fn any_image() -> impl Strategy<Value = Dataset<'static>> {
    const TOP: &[Tag] = &[
        tags::PIXEL_PADDING_VALUE,
        tags::PIXEL_PADDING_RANGE_LIMIT,
        tags::FLOAT_PIXEL_PADDING_VALUE,
        tags::FLOAT_PIXEL_PADDING_RANGE_LIMIT,
        tags::DOUBLE_FLOAT_PIXEL_PADDING_VALUE,
        tags::DOUBLE_FLOAT_PIXEL_PADDING_RANGE_LIMIT,
        tags::PIXEL_INTENSITY_RELATIONSHIP,
        tags::SPECIFIC_CHARACTER_SET,
    ];
    let pixel_data = select(vec![
        (1, tags::PIXEL_DATA),
        (8, tags::PIXEL_DATA),
        (16, tags::PIXEL_DATA),
        (16, tags::PIXEL_DATA),
        (24, tags::PIXEL_DATA),
        (32, tags::PIXEL_DATA),
        (64, tags::PIXEL_DATA),
        (32, tags::FLOAT_PIXEL_DATA),
        (64, tags::DOUBLE_FLOAT_PIXEL_DATA),
    ]);
    let pixels = (
        pixel_data,
        any::<[prop::sample::Index; 2]>(),
        any::<bool>(),
        1..40_u16,
    )
        .prop_flat_map(|((bits, tag), cell, signed, columns)| {
            let stored = u16::try_from(cell[0].index(bits)).unwrap() + 1;
            let bits = u16::try_from(bits).unwrap();
            let high =
                stored - 1 + u16::try_from(cell[1].index((bits - stored + 1).into())).unwrap();
            let len = (usize::from(columns) * usize::from(bits) * 2).div_ceil(8);
            (
                Just((bits, stored, high, signed, columns, tag)),
                vec(any::<u8>(), len),
            )
        });
    let term = select(vec!["MONOCHROME1", "MONOCHROME2", "MONOCHROME2", "ODD"]);
    let xa = select(vec!["1.2.3", uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE]);
    let groups = || vec(functional_groups(), 0..4);
    (
        (pixels, term, xa),
        elements(TOP),
        steps(),
        groups(),
        groups(),
    )
        .prop_map(
            |(((cell, bytes), term, class), top, steps, shared, frames)| {
                let (bits, stored, high, signed, columns, tag) = cell;
                let mut set = described(8, signed, (1, columns.into()));
                for element in top.iter().chain(steps.iter()) {
                    set.insert(element.clone());
                }
                set.set_u16s(tags::BITS_ALLOCATED, &[bits]).unwrap();
                set.set_u16s(tags::BITS_STORED, &[stored]).unwrap();
                set.set_u16s(tags::HIGH_BIT, &[high]).unwrap();
                set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
                set.set_uid(tags::SOP_CLASS_UID, class).unwrap();
                set.set_integers(tags::NUMBER_OF_FRAMES, &[2]).unwrap();
                for (tag, items) in [
                    (tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, shared),
                    (tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames),
                ] {
                    if !items.is_empty() {
                        set.set_sequence(tag, items).unwrap();
                    }
                }
                let vr = dcmkit::dictionary::get(tag).unwrap().vrs[0];
                set.insert(DataElement::new(tag, vr, Value::Bytes(bytes.into())));
                set
            },
        )
}

/// The VOI LUT steps there are to ask for.
fn any_voi() -> impl Strategy<Value = Voi> {
    let number = || {
        prop_oneof![
            -1e4..1e4,
            select(vec![1e308, -1e308, 1e-310, 0.0, f64::MAX])
        ]
    };
    let function = select(vec![LINEAR, EXACT, SIGMOID]);
    prop_oneof![
        3 => Just(Voi::Default),
        1 => Just(Voi::Values),
        1 => Just(Voi::FullRange),
        1 => (0..4_usize).prop_map(Voi::WindowAt),
        1 => (0..4_usize).prop_map(Voi::LutAt),
        2 => (number(), number(), function).prop_map(|(center, width, function)| {
            Window::new(center, width.abs(), function).map_or(Voi::Default, Voi::Window)
        }),
    ]
}

proptest! {
    #![proptest_config(proptest_config(1024, 8))]

    #[test]
    fn any_attributes_render_or_give_an_error(set in any_image(), voi in any_voi()) {
        // Covers: REQ-CODEC-0012
        for index in 0..2 {
            // `render_frame` compares it with the same into a buffer.
            let rendered = render_frame(&set, index, &voi);
            let renderer = Renderer::of(&set);
            // What is listed can be asked for, and nothing else.
            for number in 0..4 {
                let listed = renderer.windows(index).any(|choice| choice.index() == number);
                let result = render_frame(&set, index, &Voi::WindowAt(number));
                prop_assert_eq!(listed, result.is_ok());
                let listed = renderer.voi_luts(index).any(|choice| choice.index() == number);
                let result = render_frame(&set, index, &Voi::LutAt(number));
                prop_assert_eq!(listed, result.is_ok());
            }
            match rendered {
                Ok(rendered) => {
                    for issue in rendered.applied().issues() {
                        prop_assert!(!issue.to_string().is_empty());
                    }
                    // The window it says it applied is what it applied.
                    if let Some(window) = rendered.applied().voi().window() {
                        let again = render_frame(&set, index, &Voi::Window(window)).unwrap();
                        prop_assert_eq!(rendered.pixels(), again.pixels());
                    }
                }
                Err(
                    RenderError::NoWindow { .. }
                    | RenderError::NoVoiLut { .. }
                    | RenderError::NoFullRange,
                ) => prop_assert!(voi != Voi::Default),
                Err(error) => prop_assert!(false, "{error}"),
            }
        }
    }

    #[test]
    fn padding_is_only_what_is_stated(
        bits in 2..16_u16,
        signed in any::<bool>(),
        value in any::<u16>(),
        limit in proptest::option::of(any::<u16>()),
        cells in vec(any::<u16>(), 1..40),
    ) {
        // Covers: REQ-CODEC-0012
        let above = 16 - bits;
        // A pixel in 16 bits, its upper ones all 0, or all its sign.
        let extended = |cell: u16| {
            let shifted = cell << above;
            [shifted >> above, (shifted.cast_signed() >> above).cast_unsigned()]
        };
        let number = |word: u16| {
            if signed { i32::from(word.cast_signed()) } else { i32::from(word) }
        };
        let cells: Vec<u16> = cells.into_iter().chain(extended(value)).collect();
        let set = with(image(16, false, &vec![0; cells.len()]), |set| {
            set.set_u16s(tags::BITS_STORED, &[bits]).unwrap();
            set.set_u16s(tags::HIGH_BIT, &[bits - 1]).unwrap();
            set.set_u16s(tags::PIXEL_REPRESENTATION, &[signed.into()]).unwrap();
            set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, words(&cells)));
            set.set_u16s(tags::PIXEL_PADDING_VALUE, &[value]).unwrap();
            if let Some(limit) = limit {
                set.set_u16s(tags::PIXEL_PADDING_RANGE_LIMIT, &[limit]).unwrap();
            }
        });
        // All that is no padding is white.
        let (pixels, applied) = rendered(&set, &window(-1e6, 1.0, LINEAR));
        let ends = [number(value), number(limit.unwrap_or(value))];
        let stated = ends[0].min(ends[1])..=ends[0].max(ends[1]);
        let own = |cell| number(extended(cell)[usize::from(signed)]);
        for (cell, pixel) in cells.iter().zip(pixels) {
            if pixel == 0 {
                let words = extended(*cell);
                prop_assert!(words.iter().any(|word| stated.contains(&number(*word))));
            } else if applied.issues().is_empty() {
                prop_assert!(!stated.contains(&own(*cell)));
            }
        }
        // Each end that no pixel can have is reported, and no other.
        let words = [Some(value), limit].into_iter().flatten();
        let beyond = words.filter(|word| own(*word) != number(*word)).count();
        prop_assert_eq!(applied.issues().len(), beyond);
    }

    #[test]
    fn a_window_keeps_the_order_of_the_values(
        mut values in vec(any::<i16>(), 2..60),
        slope in 0.001..50.0_f64,
        center in -3e4..3e4_f64,
        width in 1.0..7e4_f64,
        function in select(vec![LINEAR, EXACT, SIGMOID]),
        inverted in any::<bool>(),
    ) {
        // Covers: REQ-CODEC-0012
        values.sort_unstable();
        let values: Vec<i32> = values.into_iter().map(i32::from).collect();
        let set = with(image(16, true, &values), |set| {
            set.set_decimals(tags::RESCALE_SLOPE, &[(slope * 1e3).round() / 1e3]).unwrap();
            set.set_decimals(tags::RESCALE_INTERCEPT, &[-7.5]).unwrap();
            if inverted {
                set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME1").unwrap();
            }
        });
        let mut grays = pixels(&set, &window(center, width, function));
        if inverted {
            grays.reverse();
        }
        prop_assert!(grays.is_sorted(), "{:?}", grays);
        // From the lowest value to the highest is from one end to the other.
        let mut grays = pixels(&set, &Voi::Values);
        if inverted {
            grays.reverse();
        }
        prop_assert!(grays.is_sorted());
        if values.first() < values.last() {
            prop_assert_eq!((grays.first(), grays.last()), (Some(&0), Some(&255)));
        }
    }
}
