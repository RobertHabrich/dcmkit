//! Color frames rendered for display (REQ-CODEC-0012): palettes, by PS3.3 §C.7.6.3.1.5 and
//! §C.7.6.3.1.6, RGB and YCbCr, by PS3.3 §C.7.6.3.1.2, against values worked out from the standard.

use std::io::Cursor;

use dcmkit::codecs::{
    Applied, CodecError, CodecRegistry, CodestreamHeader, Contradiction, DecodeRequest, Decoded,
    Decoder, FrameSamples, ImageFrame, ImageFrames, PhotometricInterpretation, PixelFormat,
    PlanarConfiguration, RenderError, RenderIssue, Rendered, Renderer, SampleError, SampleType,
    Voi, Window, to_rgb,
};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_from, write_file};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

const DESCRIPTORS: [Tag; 3] = [
    tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
    tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
    tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
];
const DATA: [Tag; 3] = [
    tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
];
const SEGMENTED: [Tag; 3] = [
    tags::SEGMENTED_RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::SEGMENTED_GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::SEGMENTED_BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
];

/// Bits Allocated and Bits Stored, the latter from the lowest bit on.
type Bits = (u16, u16);

/// An image of one row of `columns` pixels with these bytes.
fn image(
    (term, samples): (&str, u16),
    planar: u16,
    (allocated, stored): Bits,
    signed: bool,
    columns: usize,
    bytes: Vec<u8>,
) -> Dataset<'static> {
    let mut set = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples),
        (tags::PLANAR_CONFIGURATION, planar),
        (tags::ROWS, 1),
        (tags::COLUMNS, u16::try_from(columns).unwrap()),
        (tags::BITS_ALLOCATED, allocated),
        (tags::BITS_STORED, stored),
        (tags::HIGH_BIT, stored - 1),
        (tags::PIXEL_REPRESENTATION, signed.into()),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, bytes));
    set
}

/// The lowest `allocated` bits of each number.
fn cells(allocated: u16, values: &[i64]) -> Vec<u8> {
    let size = usize::from(allocated / 8);
    let bytes = values
        .iter()
        .flat_map(|value| value.to_le_bytes().into_iter().take(size));
    bytes.collect()
}

/// An image of three samples per pixel, these in the order they are stored in.
fn color(term: &str, planar: u16, bits: Bits, signed: bool, samples: &[i64]) -> Dataset<'static> {
    let shared = term == "YBR_FULL_422";
    let columns = samples.len() / if shared { 2 } else { 3 };
    let bytes = cells(bits.0, samples);
    image((term, 3), planar, bits, signed, columns, bytes)
}

fn words(entries: &[u16]) -> Vec<u8> {
    entries
        .iter()
        .flat_map(|entry| entry.to_le_bytes())
        .collect()
}

/// Gives `set` the table of one color.
fn set_table(
    set: &mut Dataset<'static>,
    color: usize,
    vr: Vr,
    descriptor: [i32; 3],
    data: Vec<u8>,
) {
    let descriptor = descriptor.map(|value| [value.to_le_bytes()[0], value.to_le_bytes()[1]]);
    let descriptor = descriptor.concat();
    set.insert(DataElement::bytes(DESCRIPTORS[color], vr, descriptor));
    set.insert(DataElement::bytes(DATA[color], Vr::Ow, data));
}

/// A `PALETTE COLOR` image of 8 or 16 bits with a descriptor for all colors, and the data of each.
fn palette(
    bits: u16,
    signed: bool,
    pixels: &[i64],
    descriptor: [i32; 3],
    tables: [Vec<u8>; 3],
) -> Dataset<'static> {
    let bytes = cells(bits, pixels);
    let term = ("PALETTE COLOR", 1);
    let mut set = image(term, 0, (bits, bits), signed, pixels.len(), bytes);
    let vr = if signed { Vr::Ss } else { Vr::Us };
    for (color, data) in tables.into_iter().enumerate() {
        set_table(&mut set, color, vr, descriptor, data);
    }
    set
}

fn frame_of<'d>(set: &'d Dataset<'_>) -> ImageFrame<'d> {
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(set, uids::EXPLICIT_VR_LITTLE_ENDIAN, &codecs).unwrap();
    frames.get(0).unwrap()
}

fn try_render(set: &Dataset<'_>) -> Result<Rendered, RenderError> {
    let frame = frame_of(set);
    let renderer = Renderer::of(set);
    let result = renderer.render(&frame, &Voi::Default);
    let pixels = usize::from(frame.description().columns());
    assert_eq!(renderer.rendered_len(&frame), Ok(pixels * 3));
    assert_eq!(renderer.window_of(&frame), Ok(None));

    // Whatever the window, and into a buffer, it is the same; an error leaves that alone.
    let window = Voi::Window(Window::linear(1.0, 1.0).unwrap());
    for voi in [
        Voi::Values,
        Voi::FullRange,
        Voi::WindowAt(7),
        Voi::LutAt(7),
        window,
    ] {
        let mut buffer = vec![77; pixels * 3];
        match (&result, renderer.render_to(&frame, &voi, &mut buffer)) {
            (Ok(picture), Ok(applied)) => {
                assert_eq!(picture.pixels(), buffer);
                assert_eq!(*picture.applied(), applied);
            }
            (Err(error), Err(same)) => {
                assert_eq!(*error, same);
                assert_eq!(buffer, vec![77; pixels * 3]);
            }
            (one, other) => panic!("{one:?}, and into a buffer {other:?}"),
        }
    }
    if let Ok(picture) = &result {
        assert_eq!(picture.format(), PixelFormat::Rgb8);
        assert_eq!(picture.format().bytes_per_pixel(), 3);
        assert_eq!(picture.applied().voi(), None);
        assert_eq!(
            (picture.rows(), usize::from(picture.columns())),
            (1, pixels)
        );
    }
    result
}

/// The pixels of the frame of `set`, and how it was rendered.
#[track_caller]
fn rendered(set: &Dataset<'_>) -> (Vec<[u8; 3]>, Applied) {
    let picture = try_render(set).unwrap();
    let applied = picture.applied().clone();
    let pixels = picture.into_pixels();
    (pixels.as_chunks::<3>().0.to_vec(), applied)
}

/// The pixels of the frame of `set`, nothing being wrong with it.
#[track_caller]
fn pixels(set: &Dataset<'_>) -> Vec<[u8; 3]> {
    let (pixels, applied) = rendered(set);
    assert_eq!(applied.issues(), []);
    pixels
}

/// The pixels of the frame of `set`, and what is wrong with it.
#[track_caller]
fn with_issues(set: &Dataset<'_>) -> (Vec<[u8; 3]>, Vec<RenderIssue>) {
    let (pixels, applied) = rendered(set);
    for issue in applied.issues() {
        assert!(!issue.to_string().is_empty());
    }
    (pixels, applied.issues().to_vec())
}

/// Three entries for each color.
const RGB: [[u8; 3]; 3] = [[10, 20, 30], [40, 50, 60], [70, 80, 90]];
/// The colors these make.
const COLORS: [[u8; 3]; 3] = [[10, 40, 70], [20, 50, 80], [30, 60, 90]];

fn each_word(with: impl Fn(u8) -> u16) -> [Vec<u8>; 3] {
    RGB.map(|entries| words(&entries.map(&with)))
}

#[test]
fn a_palette_of_8_bits() {
    // Covers: REQ-CODEC-0012
    // One byte for each entry, with the byte that pads three of them and without, and two, which
    // PS3.3 §C.7.6.3.1.5 describes as well.
    let bytes = RGB.map(|entries| entries.to_vec());
    let padded = RGB.map(|[a, b, c]| vec![a, b, c, 0]);
    for tables in [bytes, padded, each_word(u16::from)] {
        for bits in [8, 16] {
            let set = palette(bits, false, &[2, 0, 1], [3, 0, 8], tables.clone());
            assert_eq!(pixels(&set), [COLORS[2], COLORS[0], COLORS[1]]);
        }
    }
}

#[test]
fn a_palette_of_16_bits() {
    // Covers: REQ-CODEC-0012
    let image = |tables| palette(8, false, &[0, 1, 2], [3, 0, 16], tables);
    // An 8-bit value in both bytes, as PS3.3 §C.7.6.3.1.6 has it, or in the higher one. Of an entry
    // that needs 16 bits, the higher byte goes.
    for lower in [0, 1, 0xFF] {
        let tables = each_word(|entry| u16::from_be_bytes([entry, lower]));
        assert_eq!(pixels(&image(tables)), COLORS);
    }
    assert_eq!(
        pixels(&image(each_word(|entry| u16::from(entry) * 0x0101))),
        COLORS
    );

    // In the lower one, that is reported.
    let set = image(each_word(u16::from));
    let expected = (COLORS.to_vec(), vec![RenderIssue::PaletteNotScaled]);
    assert_eq!(with_issues(&set), expected);
    // Not if one entry of any color is above 255: then the others are nearly black.
    let mut tables = each_word(u16::from);
    tables[2] = words(&[70, 80, 0x5A00]);
    assert_eq!(pixels(&image(tables)), [[0; 3], [0; 3], [0, 0, 90]]);
    // One that the descriptor does not count is of no account.
    let mut tables = each_word(u16::from);
    tables[2] = words(&[70, 80, 90, 0x5A00]);
    let (colors, issues) = with_issues(&image(tables));
    assert_eq!(colors, COLORS);
    assert_eq!(issues.last(), Some(&RenderIssue::PaletteNotScaled));
    // Nor is there anything to say where all are 0.
    assert_eq!(pixels(&image(each_word(|_| 0))), [[0; 3]; 3]);
}

#[test]
fn a_palette_maps_from_its_first_value_on() {
    // Covers: REQ-CODEC-0012
    // PS3.3 §C.7.6.3.1.5: what is below has the first entry, and what is beyond the last.
    let bytes = RGB.map(|entries| entries.to_vec());
    let [low, middle, high] = COLORS;
    let expected = [low, low, middle, high, high, high];
    let set = palette(
        8,
        false,
        &[0, 100, 101, 102, 103, 255],
        [3, 100, 8],
        bytes.clone(),
    );
    assert_eq!(pixels(&set), expected);
    let set = palette(
        16,
        true,
        &[-32_768, -5, -4, -3, -2, 32_767],
        [3, -5, 8],
        bytes.clone(),
    );
    assert_eq!(pixels(&set), expected);
    let set = palette(
        16,
        false,
        &[0, 60_000, 60_001, 60_002, 60_003, 65_535],
        [3, 60_000, 8],
        bytes,
    );
    assert_eq!(pixels(&set), expected);
}

#[test]
fn a_palette_of_65536_entries_says_0() {
    // Covers: REQ-CODEC-0012
    let up: Vec<u16> = (0..=u16::MAX).collect();
    let down: Vec<u16> = up.iter().rev().copied().collect();
    let expected = [[0, 255, 0], [1, 254, 1], [255, 0, 255]];
    let wide = [&up, &down, &up].map(|entries| words(entries));
    let set = palette(16, false, &[0, 256, 65_535], [0, 0, 16], wide.clone());
    assert_eq!(pixels(&set), expected);
    // A byte for each.
    let packed = wide.map(|data| {
        data.as_chunks::<2>()
            .0
            .iter()
            .map(|[_, high]| *high)
            .collect()
    });
    let set = palette(16, false, &[0, 256, 65_535], [0, 0, 8], packed);
    assert_eq!(pixels(&set), expected);
}

#[test]
fn a_large_palette_image_is_as_a_small_one() {
    // Covers: REQ-CODEC-0012
    // More pixels than values, for which a table of all colors is made first.
    let stored: Vec<i64> = (0..300).map(|at| at % 256).collect();
    let bytes = RGB.map(|entries| entries.to_vec());
    let set = palette(8, false, &stored, [3, 100, 8], bytes.clone());
    let set_padding = |mut set: Dataset<'static>| {
        set.set_u16s(tags::PIXEL_PADDING_VALUE, &[101]).unwrap();
        set
    };
    let expected = |stored: i64| match stored {
        ..=100 => COLORS[0],
        101 => [0; 3],
        _ => COLORS[2],
    };
    let all: Vec<[u8; 3]> = stored.iter().map(|stored| expected(*stored)).collect();
    assert_eq!(pixels(&set_padding(set)), all);
    let set = palette(8, false, &stored[99..103], [3, 100, 8], bytes);
    assert_eq!(pixels(&set_padding(set)), all[99..103]);
}

#[test]
fn the_length_of_the_data_tells_the_size_of_an_entry() {
    // Covers: REQ-CODEC-0012
    let bits = |stated, used| {
        DESCRIPTORS
            .map(|tag| RenderIssue::PaletteBits { tag, stated, used })
            .to_vec()
    };
    // One byte each, though the descriptor says 16 bits, or a number there cannot be.
    for stated in [16, 12, 0] {
        for pad in [&[][..], &[0]] {
            let tables = RGB.map(|entries| [&entries, pad].concat());
            let set = palette(8, false, &[0, 1, 2], [3, 0, stated], tables);
            let stated = u16::try_from(stated).unwrap();
            assert_eq!(with_issues(&set), (COLORS.to_vec(), bits(stated, 8)));
        }
    }
    // Two each, and more than 8 bits, though the descriptor says 8, or 12.
    for stated in [8, 12] {
        let tables = each_word(|entry| u16::from(entry) * 0x0101);
        let set = palette(8, false, &[0, 1, 2], [3, 0, stated], tables);
        let stated = u16::try_from(stated).unwrap();
        assert_eq!(with_issues(&set), (COLORS.to_vec(), bits(stated, 16)));
    }

    // One entry in two bytes can be either: it is what the descriptor says.
    let one = [0x2A00, 0x2B00, 0x2C00].map(|entry| words(&[entry]));
    let set = palette(8, false, &[0, 9], [1, 0, 16], one);
    assert_eq!(pixels(&set), [[0x2A, 0x2B, 0x2C]; 2]);
    let one = [[1, 0], [2, 0], [3, 0]].map(Vec::from);
    let set = palette(8, false, &[0, 9], [1, 0, 8], one);
    assert_eq!(pixels(&set), [[1, 2, 3]; 2]);
}

#[test]
fn a_palette_with_another_number_of_entries() {
    // Covers: REQ-CODEC-0012
    let length = |stated, held| {
        DATA.map(|tag| RenderIssue::PaletteLength { tag, stated, held })
            .to_vec()
    };
    let [low, middle, high] = COLORS;
    let scaled = || each_word(|entry| u16::from(entry) << 8);
    let bytes = || RGB.map(|entries| entries.to_vec());
    let all = [0, 1, 2, 3, 9];
    // Too few: the last goes on.
    for (stated_bits, tables) in [(16, scaled()), (8, bytes()), (8, each_word(u16::from))] {
        let set = palette(8, false, &all, [7, 0, stated_bits], tables);
        let colors = vec![low, middle, high, high, high];
        assert_eq!(with_issues(&set), (colors, length(7, 3)), "{stated_bits}");
    }
    // Too many: the rest is ignored.
    let set = palette(8, false, &all, [2, 0, 16], scaled());
    let colors = vec![low, middle, middle, middle, middle];
    assert_eq!(with_issues(&set), (colors, length(2, 3)));
}

#[test]
fn each_color_has_its_own_descriptor() {
    // Covers: REQ-CODEC-0012
    let bytes = RGB.map(|entries| entries.to_vec());
    let mut set = palette(8, false, &[0, 1, 2, 3], [3, 0, 8], bytes);
    set_table(&mut set, 1, Vr::Us, [3, 1, 8], RGB[1].to_vec());
    set_table(&mut set, 2, Vr::Us, [2, 0, 16], words(&[0x4600, 0x5000]));
    let expected = vec![[10, 40, 70], [20, 40, 80], [30, 50, 80], [30, 60, 80]];
    let issues = vec![RenderIssue::PaletteDescriptorsDiffer];
    assert_eq!(with_issues(&set), (expected, issues));
}

#[test]
fn a_first_value_of_the_other_sign() {
    // Covers: REQ-CODEC-0012
    let bytes = RGB.map(|entries| entries.to_vec());
    let first = |stated, used| {
        DESCRIPTORS
            .map(|tag| RenderIssue::PaletteFirstValue { tag, stated, used })
            .to_vec()
    };
    // Signed pixels: 65534 is -2.
    let mut set = palette(8, true, &[-3, -2, -1, 0, 1], [3, -2, 8], bytes.clone());
    let [low, middle, high] = COLORS;
    let expected = vec![low, low, middle, high, high];
    assert_eq!(pixels(&set), expected);
    for (color, data) in bytes.iter().enumerate() {
        set_table(&mut set, color, Vr::Us, [3, 65_534, 8], data.clone());
    }
    assert_eq!(with_issues(&set), (expected, first(65_534, -2)));
    // Unsigned ones of 8 bits cannot have 65534, so the table starts below them.
    let mut set = palette(8, false, &[0, 1], [3, 0, 8], bytes.clone());
    for (color, data) in bytes.iter().enumerate() {
        set_table(&mut set, color, Vr::Ss, [3, -1, 8], data.clone());
    }
    assert_eq!(with_issues(&set), (vec![middle, high], first(-1, -1)));
}

#[test]
fn a_color_without_a_table_is_an_error() {
    // Covers: REQ-CODEC-0012
    let bytes = RGB.map(|entries| entries.to_vec());
    let set = palette(8, false, &[0, 1, 2], [3, 0, 8], bytes);
    let changed = |change: &dyn Fn(&mut Dataset<'static>)| {
        let mut set = set.clone();
        change(&mut set);
        try_render(&set).map(Rendered::into_pixels)
    };
    for color in 0..3 {
        let (descriptor, data) = (DESCRIPTORS[color], DATA[color]);
        let error = |tag, segmented| Err(RenderError::NoPalette { tag, segmented });
        let insert = |set: &mut Dataset<'static>, tag, vr, value: &[u8]| {
            set.insert(DataElement::bytes(tag, vr, value.to_vec()));
        };
        let result = changed(&|set| {
            set.remove(data);
        });
        assert_eq!(result, error(data, false));
        let result = changed(&|set| insert(set, data, Vr::Ow, &[]));
        assert_eq!(result, error(data, false));
        let result = changed(&|set| {
            set.remove(descriptor);
        });
        assert_eq!(result, error(descriptor, false));
        // Two numbers, and three of another VR.
        let result = changed(&|set| insert(set, descriptor, Vr::Us, &[3, 0, 0, 0]));
        assert_eq!(result, error(descriptor, false));
        let result = changed(&|set| insert(set, descriptor, Vr::Ow, &[3, 0, 0, 0, 8, 0]));
        assert_eq!(result, error(descriptor, false));

        // A segmented one instead, and beside the other, which is used.
        let segmented = |set: &mut Dataset<'static>| {
            insert(set, SEGMENTED[color], Vr::Ow, &[0, 0, 1, 0, 9, 0]);
        };
        let result = changed(&|set| {
            set.remove(data);
            segmented(set);
        });
        assert_eq!(result, error(data, true));
        assert_eq!(changed(&segmented), Ok(COLORS.concat()));
    }

    let error = |segmented| RenderError::NoPalette {
        tag: DATA[0],
        segmented,
    };
    assert_eq!(
        error(false).to_string(),
        "Red Palette Color Lookup Table Data (0028,1201) gives no lookup table for the colors"
    );
    assert!(error(true).to_string().ends_with("is not supported"));
}

#[test]
fn a_palette_frame_of_a_data_set_that_is_none_has_no_table() {
    // Covers: REQ-CODEC-0012
    let bytes = RGB.map(|entries| entries.to_vec());
    let set = palette(8, false, &[0, 1, 2], [3, 0, 8], bytes);
    let error = Err(RenderError::NoPalette {
        tag: DESCRIPTORS[0],
        segmented: false,
    });
    // The tables are there all the same.
    for term in ["MONOCHROME2", "ODD"] {
        let mut other = set.clone();
        other
            .set_str(tags::PHOTOMETRIC_INTERPRETATION, term)
            .unwrap();
        let result = Renderer::of(&other).render(&frame_of(&set), &Voi::Default);
        assert_eq!(result, error, "{term}");
    }
}

#[test]
fn padding_is_black_in_a_palette_and_nowhere_else() {
    // Covers: REQ-CODEC-0012
    let bytes = RGB.map(|entries| entries.to_vec());
    let mut set = palette(8, false, &[0, 1, 2, 3], [3, 0, 8], bytes);
    set.set_u16s(tags::PIXEL_PADDING_VALUE, &[0]).unwrap();
    let [_, middle, high] = COLORS;
    assert_eq!(pixels(&set), [[0; 3], middle, high, high]);
    set.set_u16s(tags::PIXEL_PADDING_RANGE_LIMIT, &[1]).unwrap();
    assert_eq!(pixels(&set), [[0; 3], [0; 3], high, high]);
    set.remove(tags::PIXEL_PADDING_VALUE);
    let issue = RenderIssue::PaddingNotUsable {
        tag: tags::PIXEL_PADDING_RANGE_LIMIT,
    };
    assert_eq!(
        with_issues(&set),
        (vec![COLORS[0], middle, high, high], vec![issue])
    );

    let mut set = color("RGB", 0, (8, 8), false, &[7, 7, 7, 1, 7, 2]);
    set.set_u16s(tags::PIXEL_PADDING_VALUE, &[7]).unwrap();
    assert_eq!(pixels(&set), [[7, 7, 7], [1, 7, 2]]);
}

#[test]
fn what_is_for_grayscale_has_no_effect_on_color() {
    // Covers: REQ-CODEC-0012
    let bytes = RGB.map(|entries| entries.to_vec());
    let gray = |set: &mut Dataset<'static>| {
        for (tag, value) in [
            (tags::WINDOW_CENTER, 1.0),
            (tags::WINDOW_WIDTH, 0.0),
            (tags::RESCALE_SLOPE, 0.0),
        ] {
            set.set_decimals(tag, &[value]).unwrap();
        }
        let mut lut = Dataset::new();
        lut.set_u16s(tags::LUT_DESCRIPTOR, &[1, 0, 8]).unwrap();
        lut.insert(DataElement::bytes(tags::LUT_DATA, Vr::Ow, vec![1, 0]));
        set.set_sequence(tags::VOILUT_SEQUENCE, vec![lut.clone()])
            .unwrap();
        set.set_sequence(tags::MODALITY_LUT_SEQUENCE, vec![lut])
            .unwrap();
    };
    let mut set = palette(8, false, &[0, 1, 2], [3, 0, 8], bytes.clone());
    gray(&mut set);
    assert_eq!(pixels(&set), COLORS);
    set.set_decimals(tags::WINDOW_WIDTH, &[4.0]).unwrap();
    for (term, listed) in [
        ("PALETTE COLOR", 0),
        ("RGB", 0),
        ("YBR_FULL", 0),
        ("CMYK", 0),
        ("MONOCHROME1", 1),
        ("MONOCHROME2", 1),
        ("ODD", 1),
    ] {
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
        let renderer = Renderer::of(&set);
        assert_eq!(renderer.windows(0).count(), listed, "{term}");
        assert_eq!(renderer.voi_luts(0).count(), listed, "{term}");
    }

    // And a palette has none on grayscale: it is not even read.
    let mut set = palette(8, false, &[0, 100, 255], [3, 0, 8], bytes);
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
        .unwrap();
    let picture = Renderer::of(&set).render(&frame_of(&set), &Voi::Default);
    let picture = picture.unwrap();
    assert_eq!(picture.format(), PixelFormat::Gray8);
    assert_eq!(picture.pixels(), [0, 100, 255]);
    assert!(picture.applied().issues().is_empty());
}

#[test]
fn rgb_is_scaled_from_the_range_of_its_bits() {
    // Covers: REQ-CODEC-0012
    // y = 255 x / (2^n - 1), the nearest.
    let cases: [(Bits, bool, [i64; 6], [u8; 6]); 9] = [
        // One bit.
        ((8, 1), false, [0, 1, 1, 0, 0, 1], [0, 255, 255, 0, 0, 255]),
        // 17 x.
        (
            (8, 4),
            false,
            [0, 1, 2, 7, 14, 15],
            [0, 17, 34, 119, 238, 255],
        ),
        (
            (8, 8),
            false,
            [0, 1, 127, 128, 254, 255],
            [0, 1, 127, 128, 254, 255],
        ),
        // From -128 on.
        (
            (8, 8),
            true,
            [-128, -127, -1, 0, 126, 127],
            [0, 1, 127, 128, 254, 255],
        ),
        // x / 16.0588: 0.498, 0.56, 79.58, 127.53, 254.94.
        (
            (16, 12),
            false,
            [8, 9, 1278, 2048, 4094, 4095],
            [0, 1, 80, 128, 255, 255],
        ),
        // x / 257: 0.498, 0.502, 1, 127.502, 254.502.
        (
            (16, 16),
            false,
            [128, 129, 257, 32_768, 65_407, 65_535],
            [0, 1, 1, 128, 255, 255],
        ),
        (
            (16, 16),
            true,
            [-32_768, -32_640, -32_639, 0, 32_638, 32_767],
            [0, 0, 1, 128, 254, 255],
        ),
        // x / 16843009: 0.4999999703, 0.5000000297, 1.
        (
            (32, 32),
            false,
            [0, 8_421_504, 8_421_505, 16_843_009, 1 << 31, (1 << 32) - 1],
            [0, 0, 1, 1, 128, 255],
        ),
        (
            (64, 64),
            true,
            [i64::MIN, i64::MIN + 1, -1, 0, i64::MAX - 1, i64::MAX],
            [0, 0, 127, 128, 255, 255],
        ),
    ];
    for (bits, signed, stored, expected) in cases {
        let [r1, g1, b1, r2, g2, b2] = stored;
        let [first, second] = expected.as_chunks::<3>().0 else {
            unreachable!()
        };
        let set = color("RGB", 0, bits, signed, &stored);
        assert_eq!(pixels(&set), [*first, *second], "{bits:?} {signed}");
        let set = color("RGB", 1, bits, signed, &[r1, r2, g1, g2, b1, b2]);
        assert_eq!(pixels(&set), [*first, *second], "by plane, {bits:?}");
    }
    // Pixels of 1 bit in as many: red, white and black, and what pads the byte.
    let set = image(("RGB", 3), 0, (1, 1), false, 3, vec![0b0011_1001, 0]);
    assert_eq!(pixels(&set), [[255, 0, 0], [255; 3], [0; 3]]);
}

#[test]
fn ybr_is_converted_and_then_scaled() {
    // Covers: REQ-CODEC-0012
    // By the inverse of the equations of PS3.3 §C.7.6.3.1.2. Red, 255 0 0, is Y 76.245, CB 84.98 and
    // CR 255.5; of 76 85 255:
    //   R = 76 + 1.4019876 * 127 = 254.05
    //   G = 76 + 0.3441133 * 43 - 0.7141038 * 127 = 0.106
    //   B = 76 - 1.7719781 * 43 - 0.0001346 * 127 = -0.21
    let white = [255; 3];
    let red = [254, 0, 0];
    let set = color("YBR_FULL", 0, (8, 8), false, &[255, 128, 128, 76, 85, 255]);
    assert_eq!(pixels(&set), [white, red]);
    let set = color("YBR_FULL", 1, (8, 8), false, &[255, 76, 128, 85, 128, 255]);
    assert_eq!(pixels(&set), [white, red]);
    // Y1 Y2 CB CR: both pixels have the color.
    let shared = [76, 0, 85, 255, 255, 0, 128, 128];
    let set = color("YBR_FULL_422", 0, (8, 8), false, &shared);
    // R = 0 + 178.05, G = 14.80 - 90.69 and B = -76.2.
    assert_eq!(pixels(&set), [red, [178, 0, 0], white, [0; 3]]);

    // 12 bits, with 2048 as the value without color: Y of 1000 is 255 * 1000 / 4095 = 62.27.
    let gray = [1000, 2048, 2048];
    let set = color("YBR_FULL", 0, (16, 12), false, &gray);
    assert_eq!(pixels(&set), [[62; 3]]);
    // 16 bits: R = 20000 + 1.4019876 * 10000 = 34019.88, G = 20000 - 7141.04 = 12858.96 and
    // B = 20000 - 1.35 = 19998.65; divided by 257, 132.37, 50.04 and 77.82.
    let set = color("YBR_FULL", 0, (16, 16), false, &[20_000, 32_768, 42_768]);
    assert_eq!(pixels(&set), [[132, 50, 78]]);
}

#[test]
fn a_kind_of_frame_that_is_not_shown() {
    // Covers: REQ-CODEC-0012
    let unsupported = |set: &Dataset<'static>| {
        let frame = frame_of(set);
        let description = frame.description();
        let error = RenderError::Unsupported {
            photometric_interpretation: description.photometric_interpretation().clone(),
            samples_per_pixel: description.samples_per_pixel(),
            sample_type: description.sample_type(),
            bits_stored: description.bits_stored(),
        };
        let renderer = Renderer::of(set);
        for voi in [Voi::Default, Voi::WindowAt(0)] {
            assert_eq!(renderer.render(&frame, &voi), Err(error.clone()));
        }
        assert_eq!(
            renderer.render_to(&frame, &Voi::Default, &mut []),
            Err(error.clone())
        );
        assert_eq!(renderer.window_of(&frame), Err(error.clone()));
        assert_eq!(renderer.rendered_len(&frame), Err(error.clone()));
        error.to_string()
    };
    let kinds = [
        ("HSV", 3),
        ("ARGB", 4),
        ("CMYK", 4),
        ("YBR_RCT", 3),
        ("YBR_ICT", 3),
        ("XYB", 3),
        ("ODD", 3),
        ("ODD", 2),
    ];
    for (term, samples) in kinds {
        let bytes = vec![0; usize::from(samples)];
        unsupported(&image((term, samples), 0, (8, 8), false, 1, bytes));
    }
    unsupported(&image(
        ("YBR_PARTIAL_422", 3),
        0,
        (8, 8),
        false,
        2,
        vec![0; 4],
    ));
    // YCbCr of samples that have no conversion.
    let set = color("YBR_FULL", 0, (8, 8), true, &[0; 3]);
    assert_eq!(
        unsupported(&set),
        "a frame of YBR_FULL with 3 samples per pixel, each one signed integer of 8 bits, cannot be \
         shown"
    );
    unsupported(&color("YBR_FULL", 0, (32, 17), false, &[0; 3]));
    unsupported(&color("YBR_FULL_422", 0, (32, 32), false, &[0; 4]));
    unsupported(&image(("YBR_FULL", 3), 0, (1, 1), false, 8, vec![0; 4]));
    // And floating-point samples, which have no range.
    let mut set = color("RGB", 0, (32, 32), false, &[0; 3]);
    let bytes = set.remove(tags::PIXEL_DATA).unwrap();
    let bytes = bytes.value_bytes().unwrap().to_vec();
    set.insert(DataElement::bytes(tags::FLOAT_PIXEL_DATA, Vr::Of, bytes));
    unsupported(&set);

    // One whose samples cannot be read.
    let mut set = color("YBR_FULL_422", 0, (8, 8), false, &[0; 4]);
    set.set_u16s(tags::PLANAR_CONFIGURATION, &[1]).unwrap();
    let error = SampleError::SharedByPlane {
        photometric_interpretation: PhotometricInterpretation::YbrFull422,
    };
    let result = Renderer::of(&set).render(&frame_of(&set), &Voi::Default);
    assert_eq!(result, Err(RenderError::Samples(error)));
}

#[test]
fn a_buffer_for_color_has_three_bytes_for_each_pixel() {
    // Covers: REQ-CODEC-0012
    let set = color("RGB", 0, (8, 8), false, &[1, 2, 3, 4, 5, 6]);
    let frame = frame_of(&set);
    for actual in [0, 2, 5, 7] {
        let mut pixels = vec![1; actual];
        let result = Renderer::of(&set).render_to(&frame, &Voi::Default, &mut pixels);
        let expected = 6;
        assert_eq!(result, Err(RenderError::BufferLength { expected, actual }));
        assert_eq!(pixels, vec![1; actual]);
    }
}

/// Gives the bytes of a codestream as a frame, as if a marker in it said that it is another color
/// space.
#[derive(Debug)]
struct Marked(PhotometricInterpretation);

impl Decoder for Marked {
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        Ok(CodestreamHeader::new())
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let description = request.description().clone();
        let len = usize::try_from(description.frame_len().unwrap()).unwrap();
        let declared = description.photometric_interpretation().clone();
        let marked = self.0.clone();
        Ok(Decoded::new(codestream[..len].to_vec(), description)
            .with_contradiction(Contradiction::Surplus { len: 1 })
            .with_contradiction(Contradiction::ColorSpace { declared, marked }))
    }
}

#[test]
fn a_marker_for_another_color_space_is_reported() {
    // Covers: REQ-CODEC-0012
    let mut set = color("RGB", 0, (8, 8), false, &[76, 85, 255, 0]);
    let codestream = vec![76, 85, 255, 0];
    let pixels = EncapsulatedPixelData::new(vec![], [codestream]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let syntax = "1.2.3";
    let marked = PhotometricInterpretation::YbrFull;
    let codecs = CodecRegistry::new().with_decoder(syntax, Marked(marked.clone()));
    let frames = ImageFrames::of(&set, syntax, &codecs).unwrap();
    let frame = frames.get(0).unwrap();
    let picture = Renderer::of(&set).render(&frame, &Voi::Default).unwrap();
    assert_eq!(picture.pixels(), [76, 85, 255]);
    let issue = RenderIssue::ColorSpace {
        declared: PhotometricInterpretation::Rgb,
        marked,
    };
    assert!(issue.to_string().contains("YBR_FULL"));
    assert_eq!(picture.applied().issues(), [issue]);
}

/// `set` as a file.
fn file(mut set: Dataset<'static>, syntax: TransferSyntax) -> Vec<u8> {
    set.set_uid(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3").unwrap();
    let file = DicomFile::new(FileMeta::default(), set);
    write_file(&file, syntax, WriteOptions::new())
        .unwrap()
        .bytes
}

#[test]
fn a_palette_is_alike_in_every_encoding() {
    // Covers: REQ-CODEC-0012
    // One byte for each entry is stored in words as well, so that big endian swaps them; and a data
    // set can have the entries in US.
    let bytes = RGB.map(|[a, b, c]| vec![a, b, c, 0]);
    let packed = palette(16, true, &[-1, 0, 1], [3, -1, 8], bytes);
    let mut wide = palette(
        16,
        true,
        &[-1, 0, 1],
        [3, -1, 16],
        each_word(|v| u16::from(v) << 8),
    );
    let mut in_us = wide.clone();
    for (tag, entries) in DATA.into_iter().zip(RGB) {
        let entries = entries.map(|entry| u16::from(entry) << 8);
        in_us.insert(DataElement::bytes(tag, Vr::Us, words(&entries)));
    }
    wide.set_i16s(tags::PIXEL_PADDING_VALUE, &[-9]).unwrap();
    for set in [packed, wide, in_us] {
        for syntax in [
            TransferSyntax::ExplicitVrLittleEndian,
            TransferSyntax::ExplicitVrBigEndian,
            TransferSyntax::ImplicitVrLittleEndian,
        ] {
            let bytes = file(set.clone(), syntax);
            let read = read_file(&bytes).unwrap();
            assert_eq!(pixels(&read.dataset), COLORS, "{syntax:?}");
        }
    }
}

#[test]
fn a_palette_that_was_left_unread_is_read_from_the_source() {
    // Covers: REQ-CODEC-0012
    let tables = RGB.map(|[a, b, c]| words(&[a, b, c, 0].map(|entry| u16::from(entry) << 8)));
    let set = palette(8, false, &[0, 1], [4, 0, 16], tables);
    // With the data of the tables unread, and with the descriptors as well.
    for (above, tag) in [(6, DATA[0]), (5, DESCRIPTORS[0])] {
        let mut set = set.clone();
        // This could be unread, and is of no account.
        let segmented = DataElement::bytes(SEGMENTED[0], Vr::Ow, vec![0; 90]);
        set.insert(segmented);
        let mut source = Cursor::new(file(set, TransferSyntax::ExplicitVrBigEndian));
        let options = ReadOptions::new().with_defer_values_above(above);
        let mut read = read_file_from(&mut source, options).unwrap().dataset;
        read.set_str(tags::PHOTOMETRIC_INTERPRETATION, "PALETTE COLOR")
            .unwrap();
        let frame = frame_of(&read);

        let picture = Renderer::open(&read, &mut source).unwrap();
        let picture = picture.render(&frame, &Voi::Default).unwrap();
        assert_eq!(picture.pixels(), COLORS[..2].concat());
        assert!(Renderer::open(&read, &mut Cursor::new([])).is_err());

        let renderer = Renderer::of(&read);
        let result = renderer.render(&frame, &Voi::Default);
        assert_eq!(result, Err(RenderError::Unread { tag }));
        assert_eq!(renderer.rendered_len(&frame), Ok(6));

        // One that there is no use for is not.
        read.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .unwrap();
        assert!(Renderer::open(&read, &mut Cursor::new([])).is_ok());
    }

    // Nor is a segmented one, which is told from its being there.
    let mut set = set;
    set.remove(DATA[1]);
    set.insert(DataElement::bytes(SEGMENTED[1], Vr::Ow, vec![0; 90]));
    let mut source = Cursor::new(file(set, TransferSyntax::ExplicitVrLittleEndian));
    let options = ReadOptions::new().with_defer_values_above(16);
    let read = read_file_from(&mut source, options).unwrap().dataset;
    let error = RenderError::NoPalette {
        tag: DATA[1],
        segmented: true,
    };
    for renderer in [
        Renderer::of(&read),
        Renderer::open(&read, &mut Cursor::new([])).unwrap(),
    ] {
        let result = renderer.render(&frame_of(&read), &Voi::Default);
        assert_eq!(result, Err(error.clone()));
    }
}

/// The nearest of 0 to 255 to `sample` in the range of its bits, by the definition of that.
fn nearest(sample: i64, stored: u16, signed: bool) -> u8 {
    let values = 1_i128 << stored;
    let lowest = if signed { -(values / 2) } else { 0 };
    let above = i128::from(sample) - lowest;
    (0..=255_u8)
        .min_by_key(|level| (above * 255 - i128::from(*level) * (values - 1)).abs())
        .unwrap()
}

/// Bits Allocated and Bits Stored of samples of up to `most` bits, and High Bit.
fn cell(most: u16) -> impl Strategy<Value = (u16, u16, u16)> {
    let allocated = select(vec![8_u16, 16, 24, 32, 64]);
    allocated
        .prop_flat_map(move |allocated| (Just(allocated), 1..=allocated.min(most)))
        .prop_flat_map(|(allocated, stored)| (Just(allocated), Just(stored), stored - 1..allocated))
}

/// A table of a palette with anything in it, most often one of the VR and about the length it should
/// have.
fn any_table() -> impl Strategy<Value = (Vr, Vec<u8>, Vec<u8>)> {
    let count = select(vec![0_u16, 1, 2, 3, 5, 8, 300]);
    let first = select(vec![0_u16, 1, 100, 255, 0x7FFF, 0x8000, 0xFFFE]);
    let bits = select(vec![0_u16, 8, 8, 12, 16, 16, 17, 0xFFFF]);
    let vr = select(vec![Vr::Us, Vr::Us, Vr::Ss, Vr::Ss, Vr::Ow]);
    let descriptor = prop_oneof![
        9 => (count, first, bits).prop_map(|(count, first, bits)| words(&[count, first, bits])),
        1 => vec(any::<u8>(), 0..8),
    ];
    let data = prop_oneof![
        vec(any::<u8>(), 0..20),
        vec(0..=255_u16, 0..10).prop_map(|entries| words(&entries)),
    ];
    (vr, descriptor, data)
}

/// The edges of a signed 16-bit cell, which `a_palette_is_what_the_standard_says` once let a
/// value near the first one pass (#912): 32767 is the highest, one more is -32768.
#[test]
fn a_signed_palette_ends_at_the_edges_of_its_cell() {
    let entries: [[u8; 3]; 4] = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [10, 11, 12]];
    for (first, stored, index) in [
        (
            32_719,
            [32_718, 32_719, 32_722, 32_767, -32_768],
            [0, 0, 3, 3, 0],
        ),
        (
            -32_768,
            [-32_768, -32_767, -32_766, -32_765, 32_767],
            [0, 1, 2, 3, 3],
        ),
    ] {
        let tables = [0, 1, 2].map(|color| entries.map(|entry| entry[color]).to_vec());
        let descriptor = [4, first, 8];
        let set = palette(16, true, &stored, descriptor, tables);
        let expected: Vec<[u8; 3]> = index.iter().map(|at| entries[*at]).collect();
        assert_eq!(pixels(&set), expected, "first = {first}");
    }
}

proptest! {
    #![proptest_config(proptest_config(512, 8))]

    #[test]
    fn a_palette_is_what_the_standard_says(
        (signed, bits) in (any::<bool>(), select(vec![8_u16, 16])),
        first in any::<i16>(),
        entries in vec(any::<[u8; 3]>(), 1..40),
        stored in vec(any::<i16>(), 1..300),
        form in 0..4_u8,
        near in any::<bool>(),
    ) {
        // Covers: REQ-CODEC-0012
        // A number that the pixels can have, or one near the first value.
        let read = |value: i64| match (bits, signed) {
            (8, false) => value & 0xFF,
            (8, true) => i64::from(value.to_le_bytes()[0].cast_signed()),
            (_, false) => value & 0xFFFF,
            (_, true) => i64::from(u16::try_from(value & 0xFFFF).unwrap().cast_signed()),
        };
        let first = read(first.into());
        let stored: Vec<i64> = stored
            .into_iter()
            .map(|value| read(if near { first + i64::from(value % 50) } else { value.into() }))
            .collect();
        let tables = [0, 1, 2].map(|color| {
            let entries = entries.iter().map(|entry| entry[color]);
            match form {
                0 => entries.collect(),
                1 => entries.flat_map(|entry| [entry, 0]).collect(),
                2 => entries.flat_map(|entry| [0, entry]).collect(),
                _ => entries.flat_map(|entry| [entry, entry]).collect(),
            }
        });
        let descriptor = [
            i32::try_from(entries.len()).unwrap(),
            i32::try_from(first).unwrap(),
            if form < 2 { 8 } else { 16 },
        ];
        // One entry of 8 bits in a byte, and 16 bits of which all three are below 256, are the same
        // either way.
        let set = palette(bits, signed, &stored, descriptor, tables);
        let expected: Vec<[u8; 3]> = stored
            .iter()
            .map(|value| {
                let last = i64::try_from(entries.len()).unwrap() - 1;
                entries[usize::try_from((read(*value) - first).clamp(0, last)).unwrap()]
            })
            .collect();
        prop_assert_eq!(pixels(&set), expected);
    }

    #[test]
    fn any_palette_renders_or_gives_an_error(
        tables in [any_table(), any_table(), any_table()],
        ((allocated, stored, high), signed) in (cell(64), any::<bool>()),
        pixels in vec(any::<u8>(), 8..80),
        padding in proptest::option::of(any::<u16>()),
        segmented in any::<bool>(),
    ) {
        // Covers: REQ-CODEC-0012
        let columns = pixels.len() / usize::from(allocated / 8);
        let pixels = pixels[..columns * usize::from(allocated / 8)].to_vec();
        let term = ("PALETTE COLOR", 1);
        let mut set = image(term, 0, (allocated, stored), signed, columns, pixels);
        set.set_u16s(tags::HIGH_BIT, &[high]).unwrap();
        if let Some(padding) = padding {
            set.set_u16s(tags::PIXEL_PADDING_VALUE, &[padding]).unwrap();
        }
        for (color, (vr, descriptor, data)) in tables.into_iter().enumerate() {
            set.insert(DataElement::bytes(DESCRIPTORS[color], vr, descriptor));
            set.insert(DataElement::bytes(DATA[color], Vr::Ow, data));
            if segmented {
                set.insert(DataElement::bytes(SEGMENTED[color], Vr::Ow, vec![0; 4]));
            }
        }
        match try_render(&set) {
            Ok(picture) => {
                for issue in picture.applied().issues() {
                    prop_assert!(!issue.to_string().is_empty());
                }
            }
            Err(RenderError::NoPalette { tag, segmented: found }) => {
                prop_assert!(DESCRIPTORS.contains(&tag) || DATA.contains(&tag));
                prop_assert_eq!(found, segmented);
            }
            Err(error) => prop_assert!(false, "{error}"),
        }
    }

    #[test]
    fn rgb_is_the_nearest_of_256_levels(
        ((allocated, stored, high), signed) in (cell(64), any::<bool>()),
        samples in vec(any::<i64>(), 3..200),
        by_plane in any::<bool>(),
    ) {
        // Covers: REQ-CODEC-0012
        let columns = samples.len() / 3;
        // The bits of each sample at their place, and something in the others.
        let shifted = |value: i64| value.rotate_left(u32::from(high + 1 - stored));
        let bytes: Vec<i64> = samples[..columns * 3].iter().map(|value| shifted(*value)).collect();
        let bytes = cells(allocated, &bytes);
        let mut set = image(("RGB", 3), by_plane.into(), (allocated, stored), signed, columns, bytes);
        set.set_u16s(tags::HIGH_BIT, &[high]).unwrap();
        let above = 64 - stored;
        let level = |value: i64| {
            let value = value << above;
            if signed {
                nearest(value >> above, stored, true)
            } else {
                let value = value.cast_unsigned() >> above;
                // Of 64 bits, turned into the signed one as far from the lowest.
                if stored == 64 {
                    nearest((value ^ (1 << 63)).cast_signed(), 64, true)
                } else {
                    nearest(value.cast_signed(), stored, false)
                }
            }
        };
        let expected: Vec<[u8; 3]> = (0..columns)
            .map(|at| {
                let sample = |color| if by_plane { color * columns + at } else { at * 3 + color };
                [0, 1, 2].map(|color| level(samples[sample(color)]))
            })
            .collect();
        prop_assert_eq!(pixels(&set), expected);
    }

    #[test]
    fn ybr_is_what_to_rgb_gives_scaled(
        (allocated, stored, high) in cell(16),
        bytes in vec(any::<u8>(), 24..2000),
        kind in 0..3_u8,
    ) {
        // Covers: REQ-CODEC-0012
        let (term, planar, samples) = match kind {
            0 => ("YBR_FULL", 0, 3),
            1 => ("YBR_FULL", 1, 3),
            _ => ("YBR_FULL_422", 0, 2),
        };
        let columns = bytes.len() / (samples * usize::from(allocated / 8)) / 2 * 2;
        let len = columns * samples * usize::from(allocated / 8);
        prop_assume!(columns > 0);
        let bytes = bytes[..len].to_vec();
        let mut set = image((term, 3), planar, (allocated, stored), false, columns, bytes);
        set.set_u16s(tags::HIGH_BIT, &[high]).unwrap();
        let frame = frame_of(&set);
        let (rgb, description) = to_rgb(frame.data(), frame.description()).unwrap();
        prop_assert_eq!(description.sample_type(), SampleType::Unsigned);
        let samples = FrameSamples::of(&rgb, &description).unwrap();
        let samples = samples.to_vec::<i64>(PlanarConfiguration::ColorByPixel);
        let expected: Vec<u8> = samples
            .unwrap()
            .into_iter()
            .map(|sample| nearest(sample, stored, false))
            .collect();
        prop_assert_eq!(pixels(&set).concat(), expected);
    }
}
