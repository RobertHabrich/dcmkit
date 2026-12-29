use dcmkit_test_support::proptest_config;
use proptest::prelude::*;
use proptest::sample::select;

use super::{Display, Input, Modality, Pipeline, Table, show_each, show_with};
use crate::codecs::render::attributes::{Attributes, Padding};
use crate::codecs::render::lut::{InputSign, Lut};
use crate::codecs::{FrameSamples, PixelDescription, SampleType, VoiLutFunction, Window};
use crate::core::Vr;
use crate::dictionary::tags;
use crate::object::Dataset;

/// A cell of 8 or 16 bits with a sample in it.
fn cell() -> impl Strategy<Value = (u16, u16, u16, bool)> {
    let bits = select(vec![8_u16, 16]);
    bits.prop_flat_map(|allocated| (Just(allocated), 1..=allocated, any::<bool>()))
        .prop_flat_map(|(allocated, stored, signed)| {
            let high = stored - 1..allocated;
            (Just(allocated), Just(stored), high, Just(signed))
        })
}

fn describe(
    (allocated, stored, high, signed): (u16, u16, u16, bool),
    pixels: usize,
) -> PixelDescription {
    let mut set = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, 1),
        (tags::COLUMNS, u16::try_from(pixels).unwrap()),
        (tags::BITS_ALLOCATED, allocated),
        (tags::BITS_STORED, stored),
        (tags::HIGH_BIT, high),
        (tags::PIXEL_REPRESENTATION, signed.into()),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME1")
        .unwrap();
    PixelDescription::of(&set).unwrap()
}

/// The padding from `value` to `limit`.
fn padding(value: u16, limit: u16, kind: (SampleType, u16)) -> Padding {
    let mut set = Dataset::new();
    set.set_u16s(tags::PIXEL_PADDING_VALUE, &[value]).unwrap();
    set.set_u16s(tags::PIXEL_PADDING_RANGE_LIMIT, &[limit])
        .unwrap();
    let attributes = Attributes::of(&set, None::<&mut std::io::Empty>).unwrap();
    attributes.padding(kind, &mut Vec::new()).unwrap()
}

fn table(first: u16, entries: [u16; 5]) -> Lut {
    let descriptor = [5, first, 16].map(u16::to_le_bytes).concat();
    let data = entries.map(u16::to_le_bytes).concat();
    Lut::of(0, (Vr::Us, &descriptor), &data).unwrap()
}

proptest! {
    #![proptest_config(proptest_config(256, 4))]

    // Which of the two is used is by the size of the frame, and must not be seen.
    #[test]
    fn a_table_gives_what_each_value_does(
        cell in cell(),
        frame in prop::collection::vec(any::<u8>(), 600),
        limits in any::<(u16, u16)>(),
        (first, entries) in any::<(u16, [u16; 5])>(),
        (step, display) in (0..3, 0..3),
        (slope, intercept) in (-9.0..9.0_f64, -1e3..1e3_f64),
        (center, width) in (-4e4..4e4_f64, 1.0..9e4_f64),
        function in select(vec![
            VoiLutFunction::Linear,
            VoiLutFunction::LinearExact,
            VoiLutFunction::Sigmoid,
        ]),
        inverted in any::<bool>(),
    ) {
        // Covers: REQ-CODEC-0012
        let description = describe(cell, frame.len() / usize::from(cell.0 / 8));
        let samples = FrameSamples::of(&frame, &description).unwrap();
        let lut = table(first, entries);
        let sign = if cell.3 { InputSign::Signed } else { InputSign::Unsigned };
        let mapping = lut.mapping(tags::VOILUT_SEQUENCE, sign, None, &mut Vec::new());
        let input = Input {
            padding: padding(limits.0, limits.1, samples.kind()),
            modality: match step {
                0 => Modality::Identity,
                1 => Modality::Rescale { slope: slope + 0.01, intercept },
                _ => Modality::Lut(mapping),
            },
        };
        let display = match display {
            0 => Display::Nothing,
            1 => Display::Window(Window::new(center, width, function).unwrap()),
            _ => Display::Lut(mapping),
        };
        let pipeline = Pipeline { input, display, inverted };

        let mut each = vec![1; samples.sample_count()];
        show_each(&samples, &mut each, |stored| pipeline.gray(stored));
        let mut by_table = vec![2; samples.sample_count()];
        let table = Table::for_kind(samples.kind()).unwrap();
        show_with(table, &samples, &mut by_table, |stored| pipeline.gray(stored));
        prop_assert_eq!(each, by_table);

        prop_assert_eq!(
            input.extent_each(&samples),
            input.extent_with(table, &samples)
        );
    }
}

#[test]
fn a_table_is_for_a_frame_with_more_pixels_than_values() {
    // Covers: REQ-CODEC-0012
    for (pixels, stored, expected) in [(4096, 12, true), (4095, 12, false), (2, 1, true)] {
        let description = describe((16, stored, stored - 1, true), pixels);
        let frame = vec![0; pixels * 2];
        let samples = FrameSamples::of(&frame, &description).unwrap();
        assert_eq!(Table::of(&samples).is_some(), expected);
    }
}
