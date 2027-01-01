use std::borrow::Cow;

use dcmkit_test_support::proptest_config;
use proptest::prelude::*;
use proptest::sample::select;

use super::{FrameSamples, Sample, SampleValues, in_memory};
use crate::codecs::PhotometricInterpretation::{
    self, Monochrome2, Other, Rgb, YbrFull422, YbrIct, YbrPartial420, YbrPartial422, YbrRct,
};
use crate::codecs::PlanarConfiguration::{self, ColorByPixel, ColorByPlane};
use crate::codecs::{
    CodecRegistry, ImageFrames, PixelDescription, PixelDescriptionError, SampleError, SampleType,
};
use crate::core::Vr;
use crate::dictionary::{tags, uids};
use crate::object::{DataElement, Dataset};

const ORDERS: [PlanarConfiguration; 2] = [ColorByPixel, ColorByPlane];

/// How a sample is in its cell.
#[derive(Debug, Clone, Copy)]
struct Cell {
    allocated: u16,
    stored: u16,
    high: u16,
    signed: bool,
}

impl Cell {
    const fn new(allocated: u16, stored: u16, high: u16, signed: bool) -> Self {
        Self {
            allocated,
            stored,
            high,
            signed,
        }
    }

    /// Cells whose samples start at bit 0.
    const fn low(allocated: u16, stored: u16, signed: bool) -> Self {
        Self::new(allocated, stored, stored - 1, signed)
    }

    /// The smallest and the largest value.
    fn range(self) -> (i128, i128) {
        if self.signed {
            let half = 1_i128 << (self.stored - 1);
            (-half, half - 1)
        } else {
            (0, (1_i128 << self.stored) - 1)
        }
    }

    /// The value that the lower Bits Stored of `bits` are.
    fn value(self, bits: u64) -> i128 {
        let (low, high) = self.range();
        low + i128::from(bits) % (high - low + 1)
    }

    fn sample_type(self) -> SampleType {
        if self.signed {
            SampleType::Signed
        } else {
            SampleType::Unsigned
        }
    }
}

/// `rows` by `columns` pixels of `samples` samples each.
fn describe(
    (rows, columns): (u16, u16),
    samples: u16,
    term: PhotometricInterpretation,
    order: PlanarConfiguration,
    cell: Cell,
) -> PixelDescription {
    let mut set = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, rows),
        (tags::COLUMNS, columns),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
        .unwrap();
    PixelDescription::of(&set)
        .unwrap()
        .with_samples(samples, term, Some(order))
        .unwrap()
        .with_cell(cell.allocated, cell.stored, cell.high, cell.sample_type())
        .unwrap()
}

/// One row of `count` pixels of one sample.
fn row(count: usize, cell: Cell) -> PixelDescription {
    let columns = u16::try_from(count).unwrap();
    describe((1, columns), 1, Monochrome2, ColorByPixel, cell)
}

/// Writes `values` into cells bit by bit, as PS3.5 §8.2 says: "the least significant bit of each
/// Pixel Cell is encoded in the least significant bit of the encoded word or byte, immediately
/// followed by the next most significant bit", and the next cell right after. Bit `high` of a cell
/// is the high order bit of the sample (PS3.5 §8.1.1), and the bits that are not of it are `junk`'s.
fn write(values: &[i128], cell: Cell, mut junk: impl FnMut() -> bool) -> Vec<u8> {
    let allocated = usize::from(cell.allocated);
    let mut bytes = vec![0_u8; (values.len() * allocated).div_ceil(8)];
    let low = usize::from(cell.high + 1 - cell.stored);
    for (index, value) in values.iter().enumerate() {
        for bit in 0..allocated {
            let is_set = if (low..=usize::from(cell.high)).contains(&bit) {
                (value >> (bit - low)) & 1 == 1
            } else {
                junk()
            };
            let at = index * allocated + bit;
            bytes[at / 8] |= u8::from(is_set) << (at % 8);
        }
    }
    bytes
}

/// A sequence of bits that depends on nothing but `seed`, not 0.
fn bits_of(mut seed: u64) -> impl FnMut() -> u64 {
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    }
}

/// The integers of `values` and whether they are borrowed.
fn integers(values: &SampleValues<'_>) -> (Vec<i128>, bool) {
    #[expect(clippy::ptr_arg, reason = "which of the two it is, is asked for")]
    fn of<T: Copy + Into<i128>>(values: &Cow<'_, [T]>) -> (Vec<i128>, bool) {
        (
            values.iter().map(|value| (*value).into()).collect(),
            matches!(values, Cow::Borrowed(_)),
        )
    }
    match values {
        SampleValues::U8(values) => of(values),
        SampleValues::I8(values) => of(values),
        SampleValues::U16(values) => of(values),
        SampleValues::I16(values) => of(values),
        SampleValues::U32(values) => of(values),
        SampleValues::I32(values) => of(values),
        SampleValues::U64(values) => of(values),
        SampleValues::I64(values) => of(values),
        SampleValues::F32(_) | SampleValues::F64(_) => panic!("not integers"),
    }
}

/// Checks that `to_vec` and `copy_to` give `expected` as `T`, or refuse a type that does not hold
/// the smallest and the largest value of `cell`; whether it does is what `back` says, the exact
/// value of a `T`.
fn check_as<T: Sample + PartialEq + std::fmt::Debug>(
    samples: &FrameSamples<'_>,
    order: PlanarConfiguration,
    cell: Cell,
    expected: &[i128],
    from: impl Fn(i128) -> T,
    back: impl Fn(T) -> i128,
) {
    let (low, high) = cell.range();
    // `high - 1` as well: a float that is one bit short holds one of the two, the even one.
    let holds = [low, high, high - 1]
        .into_iter()
        .all(|value| value < low || back(from(value)) == value);
    let mut buffer = vec![from(1); expected.len()];
    if holds {
        let expected: Vec<T> = expected.iter().map(|value| from(*value)).collect();
        assert_eq!(samples.to_vec::<T>(order).unwrap(), expected, "{cell:?}");
        samples.copy_to(order, &mut buffer).unwrap();
        assert_eq!(buffer, expected, "{cell:?}");
    } else {
        let error = SampleError::Type {
            name: std::any::type_name::<T>(),
            sample_type: cell.sample_type(),
            bits_stored: cell.stored,
        };
        assert_eq!(samples.to_vec::<T>(order), Err(error.clone()), "{cell:?}");
        assert_eq!(samples.copy_to(order, &mut buffer), Err(error), "{cell:?}");
        assert!(buffer.iter().all(|value| *value == from(1)), "untouched");
    }
}

/// Checks that each of the ways gives `expected`, in every type.
#[expect(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "the casts are what decides whether the type holds the value"
)]
fn check(samples: &FrameSamples<'_>, order: PlanarConfiguration, cell: Cell, expected: &[i128]) {
    assert_eq!(samples.sample_count(), expected.len());
    let values = samples.values(order);
    assert_eq!(values.len(), expected.len());
    assert_eq!(integers(&values).0, expected, "{cell:?}");
    let width = match values {
        SampleValues::U8(_) | SampleValues::I8(_) => 8,
        SampleValues::U16(_) | SampleValues::I16(_) => 16,
        SampleValues::U32(_) | SampleValues::I32(_) => 32,
        _ => 64,
    };
    assert!(cell.stored <= width, "{cell:?}");
    assert!(width == 8 || cell.stored > width / 2, "{cell:?}");

    macro_rules! check_as {
        ($($t:ty),*) => {$(
            check_as::<$t>(samples, order, cell, expected, |v| v as $t, |v| v as i128);
        )*};
    }
    check_as!(u8, i8, u16, i16, u32, i32, u64, i64, f32, f64);
}

/// Every Bits Stored and High Bit there is in cells of `allocated` bits, signed and not.
///
/// Miri takes too long for all of them, so there those of 8 bits or less stay whole (the cells of
/// `u8` and `i8`), and of the wider ones every 13th of 16 bits and every 121st of more goes
/// through, and the cell that fills the allocated bits, in both signs.
fn cells(allocated: u16) -> impl Iterator<Item = Cell> {
    let sparse = cfg!(miri) && allocated > 8;
    let stride = if allocated <= 16 { 13 } else { 121 };
    (1..=allocated.min(64))
        .flat_map(move |stored| (stored - 1..allocated).map(move |high| (stored, high)))
        .flat_map(move |(stored, high)| {
            [false, true].map(|signed| Cell::new(allocated, stored, high, signed))
        })
        .enumerate()
        .filter(move |(at, cell)| {
            !sparse
                || at % stride == 0
                || (cell.stored == allocated.min(64) && cell.high == allocated - 1)
        })
        .map(|(_, cell)| cell)
}

#[test]
fn every_cell_gives_the_samples_written_into_it() {
    // Covers: REQ-CODEC-0003
    let mut bits = bits_of(0x0123_4567_89AB_CDEF);
    for allocated in [1, 8, 16, 24, 32, 40, 64, 72, 128] {
        for cell in cells(allocated) {
            let (low, high) = cell.range();
            let mut values = vec![low, high, 0, high, low];
            values.extend((0..6).map(|_| cell.value(bits())));
            let description = row(values.len(), cell);
            // The unused bits as one or the other alone, and mixed.
            let zeros = write(&values, cell, || false);
            let ones = write(&values, cell, || true);
            let mixed = write(&values, cell, || bits() % 2 == 1);
            for bytes in [zeros, ones, mixed] {
                let samples = FrameSamples::of(&bytes, &description).unwrap();
                check(&samples, ColorByPixel, cell, &values);
                assert_eq!(samples.values(ColorByPixel), samples.values(ColorByPlane));
            }
        }
    }
}

#[test]
fn a_frame_of_one_sample_is_that_sample_alone() {
    // Covers: REQ-CODEC-0003
    // Of 1 bit, there are as many bytes as samples, and seven bits more.
    for allocated in [1, 8, 16, 24, 32, 40, 64, 72, 128] {
        for cell in cells(allocated) {
            let (low, high) = cell.range();
            let description = row(1, cell);
            for value in [low, high] {
                let mut bytes = write(&[value], cell, || true);
                if allocated == 1 {
                    bytes[0] |= 0b1111_1110;
                }
                let samples = FrameSamples::of(&bytes, &description).unwrap();
                check(&samples, ColorByPixel, cell, &[value]);
            }
        }
    }
}

#[test]
fn a_type_goes_up_to_the_last_bit_it_holds() {
    // Covers: REQ-CODEC-0003
    fn accepts<T: Sample>(stored: u16, signed: bool) -> bool {
        let description = row(1, Cell::low(64, stored, signed));
        let samples = FrameSamples::of(&[0; 8], &description).unwrap();
        samples.to_vec::<T>(ColorByPixel).is_ok()
    }
    /// The most bits stored it accepts, all below included, unsigned and signed.
    fn most<T: Sample>() -> [usize; 2] {
        [false, true].map(|signed| {
            let accepted: Vec<bool> = (1..=64).map(|bits| accepts::<T>(bits, signed)).collect();
            assert!(accepted.is_sorted_by(|a, b| a >= b), "all up to one");
            accepted.iter().filter(|accepted| **accepted).count()
        })
    }
    assert_eq!(most::<u8>(), [8, 0]);
    assert_eq!(most::<i8>(), [7, 8]);
    assert_eq!(most::<u16>(), [16, 0]);
    assert_eq!(most::<i16>(), [15, 16]);
    assert_eq!(most::<u32>(), [32, 0]);
    assert_eq!(most::<i32>(), [31, 32]);
    assert_eq!(most::<u64>(), [64, 0]);
    assert_eq!(most::<i64>(), [63, 64]);
    assert_eq!(most::<f32>(), [24, 25]);
    assert_eq!(most::<f64>(), [53, 54]);

    // The extremes of the last ones that go into a float, and what the next would lose.
    let cell = Cell::low(32, 25, true);
    let bytes = write(&[-(1 << 24), (1 << 24) - 1], cell, || true);
    let description = row(2, cell);
    let samples = FrameSamples::of(&bytes, &description).unwrap();
    let exact = [-16_777_216.0, 16_777_215.0];
    assert_eq!(samples.to_vec::<f32>(ColorByPixel).unwrap(), exact);
    let next = i128::from((1_u32 << 24) + 1);
    let cell = Cell::low(32, 25, false);
    let bytes = write(&[next], cell, || false);
    let description = row(1, cell);
    let samples = FrameSamples::of(&bytes, &description).unwrap();
    assert_eq!(
        samples.to_vec::<f32>(ColorByPixel).unwrap_err().to_string(),
        "not every unsigned integer of 25 bits fits `f32`"
    );
    assert_eq!(samples.to_vec::<f64>(ColorByPixel).unwrap(), [16_777_217.0]);
}

#[test]
fn floating_point_samples_keep_their_bits() {
    // Covers: REQ-CODEC-0003
    let base = row(6, Cell::low(8, 8, false));
    // A quiet and a signaling NaN with a payload, among others.
    let singles = [
        0x3FC0_0000,
        0x7FC1_2345,
        0xFFA1_2345,
        0x8000_0000,
        1,
        0x7F80_0000,
    ];
    let bytes: Vec<u8> = singles
        .iter()
        .flat_map(|bits: &u32| bits.to_le_bytes())
        .collect();
    let description = base.clone().with_cell(32, 0, 0, SampleType::Float).unwrap();
    let samples = FrameSamples::of(&bytes, &description).unwrap();
    let SampleValues::F32(values) = samples.values(ColorByPixel) else {
        panic!("not f32");
    };
    let bits = |values: &[f32]| -> Vec<u32> { values.iter().map(|v| v.to_bits()).collect() };
    assert_eq!(bits(&values), singles);
    assert_eq!(bits(&samples.to_vec(ColorByPixel).unwrap()), singles);
    let doubles = samples.to_vec::<f64>(ColorByPixel).unwrap();
    assert_eq!(doubles[0].to_bits(), 1.5_f64.to_bits());
    assert!(doubles[1].is_nan() && doubles[2].is_nan());
    assert_eq!(doubles[3].to_bits(), (-0.0_f64).to_bits());
    // Exact: Miri perturbs `powi` by a few ULP, so the smallest subnormal `f32` is not computed.
    assert_eq!(doubles[4].to_bits(), f64::from(f32::from_bits(1)).to_bits());
    assert_eq!(doubles[5].to_bits(), f64::INFINITY.to_bits());
    assert_eq!(
        samples.to_vec::<i64>(ColorByPixel).unwrap_err().to_string(),
        "not every floating-point number of 32 bits fits `i64`"
    );

    let double_bits = [
        0x7FF0_0000_0000_0001,
        0xFFF8_0000_0000_1234,
        0x8000_0000_0000_0000,
        1.1_f64.to_bits(),
        1,
        0,
    ];
    let bytes: Vec<u8> = double_bits
        .iter()
        .flat_map(|bits: &u64| bits.to_le_bytes())
        .collect();
    let description = base.with_cell(64, 0, 0, SampleType::Double).unwrap();
    let samples = FrameSamples::of(&bytes, &description).unwrap();
    let SampleValues::F64(values) = samples.values(ColorByPixel) else {
        panic!("not f64");
    };
    let bits = |values: &[f64]| -> Vec<u64> { values.iter().map(|v| v.to_bits()).collect() };
    assert_eq!(bits(&values), double_bits);
    assert_eq!(bits(&samples.to_vec(ColorByPixel).unwrap()), double_bits);
    let narrower = samples.to_vec::<f32>(ColorByPixel);
    assert!(matches!(
        narrower,
        Err(SampleError::Type { name: "f32", .. })
    ));
}

#[test]
fn samples_are_borrowed_where_the_bytes_are_them() {
    // Covers: REQ-CODEC-0003
    fn is_borrowed(bytes: &[u8], cell: Cell) -> bool {
        let count = bytes.len() * 8 / usize::from(cell.allocated);
        let description = row(count, cell);
        let samples = FrameSamples::of(bytes, &description).unwrap();
        integers(&samples.values(ColorByPlane)).1
    }
    let little = cfg!(target_endian = "little");
    // More than what is looked at for unused bits at once. Aligned for every type.
    let mut words = vec![0_u64; 512];
    let zeros: &mut [u8] = bytemuck::cast_slice_mut(&mut words);

    for (allocated, stored) in [
        (8, 8),
        (8, 5),
        (16, 16),
        (16, 12),
        (32, 32),
        (32, 20),
        (64, 40),
    ] {
        for signed in [false, true] {
            let cell = Cell::low(allocated, stored, signed);
            assert_eq!(
                is_borrowed(zeros, cell),
                little || allocated == 8,
                "{cell:?}"
            );
            if allocated > 8 {
                assert!(!is_borrowed(&zeros[1..=8], cell), "not aligned: {cell:?}");
            }
        }
    }
    // A narrower type holds them, or they are not at the bottom of the cell.
    assert!(!is_borrowed(zeros, Cell::low(16, 8, false)));
    assert!(!is_borrowed(zeros, Cell::new(16, 12, 15, false)));
    assert!(!is_borrowed(&zeros[..24], Cell::low(24, 24, false)));

    // One stray bit in the last cell.
    let last = zeros.len() - 1;
    zeros[last] = 0x10;
    assert!(!is_borrowed(zeros, Cell::low(16, 12, false)));
    assert!(!is_borrowed(zeros, Cell::low(16, 12, true)));
    // The sign extended is what a signed sample is, and not an unsigned one.
    zeros[last] = 0xF8;
    assert!(!is_borrowed(zeros, Cell::low(16, 12, false)));
    assert_eq!(is_borrowed(zeros, Cell::low(16, 12, true)), little);
    zeros[last] = 0xF0;
    assert!(
        !is_borrowed(zeros, Cell::low(16, 12, true)),
        "a sign that is not the sample's"
    );
}

#[test]
fn samples_in_another_order_are_copied() {
    // Covers: REQ-CODEC-0003
    let cell = Cell::low(8, 8, false);
    let bytes = [1, 2, 3, 4, 5, 6];
    for stored in ORDERS {
        let description = describe((1, 2), 3, Rgb, stored, cell);
        let samples = FrameSamples::of(&bytes, &description).unwrap();
        for order in ORDERS {
            let borrowed = matches!(samples.values(order), SampleValues::U8(Cow::Borrowed(_)));
            assert_eq!(borrowed, stored == order);
        }
    }
}

#[test]
fn every_sample_of_a_large_frame_is_in_its_place() {
    // Covers: REQ-CODEC-0003
    // More pixels than 16 bits count, and each sample another value: its own number.
    let side: u16 = if cfg!(miri) { 24 } else { 300 };
    let pixels = u32::from(side) * u32::from(side);
    let cell = Cell::low(32, 32, false);
    for samples in [3_u16, 4] {
        let planes = u32::from(samples);
        let numbers: Vec<u32> = (0..pixels * planes).collect();
        let bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        let term = Other("PRIVATE".to_owned());
        for stored in ORDERS {
            let description = describe((side, side), samples, term.clone(), stored, cell);
            let frame = FrameSamples::of(&bytes, &description).unwrap();
            for order in ORDERS {
                let expected: Vec<u32> = match (stored, order) {
                    (ColorByPixel, ColorByPlane) => (0..planes)
                        .flat_map(|plane| (0..pixels).map(move |pixel| pixel * planes + plane))
                        .collect(),
                    (ColorByPlane, ColorByPixel) => (0..pixels)
                        .flat_map(|pixel| (0..planes).map(move |plane| plane * pixels + pixel))
                        .collect(),
                    _ => numbers.clone(),
                };
                let is_right = frame.to_vec::<u32>(order).unwrap() == expected;
                assert!(is_right, "{samples} samples, {stored:?} as {order:?}");
            }
        }
    }
}

#[test]
fn chrominance_is_given_for_both_pixels_that_share_it() {
    // Covers: REQ-CODEC-0003
    // Two rows of four pixels: Y1 Y2 CB1 CR1, Y3 Y4 CB3 CR3.
    #[rustfmt::skip]
    let stored: [i128; 16] = [
        1, 2, 101, 201,  3, 4, 103, 203,
        5, 6, 105, 205,  7, 8, 107, 207,
    ];
    #[rustfmt::skip]
    let by_pixel = [
        1, 101, 201,  2, 101, 201,  3, 103, 203,  4, 103, 203,
        5, 105, 205,  6, 105, 205,  7, 107, 207,  8, 107, 207,
    ];
    #[rustfmt::skip]
    let by_plane = [
        1, 2, 3, 4, 5, 6, 7, 8,
        101, 101, 103, 103, 105, 105, 107, 107,
        201, 201, 203, 203, 205, 205, 207, 207,
    ];
    for term in [YbrFull422, YbrPartial422] {
        for cell in [
            Cell::low(8, 8, false),
            Cell::new(16, 10, 13, false),
            Cell::low(24, 9, true),
        ] {
            let bytes = write(&stored, cell, || true);
            let description = describe((2, 4), 3, term.clone(), ColorByPixel, cell);
            let samples = FrameSamples::of(&bytes, &description).unwrap();
            check(&samples, ColorByPixel, cell, &by_pixel);
            check(&samples, ColorByPlane, cell, &by_plane);
        }
    }
}

#[test]
fn interpretations_of_compressed_pixel_data_are_three_samples() {
    // Covers: REQ-CODEC-0003
    for term in [YbrRct, YbrIct] {
        let description = describe((1, 2), 3, term, ColorByPixel, Cell::low(8, 8, false));
        let samples = FrameSamples::of(&[1, 2, 3, 4, 5, 6], &description).unwrap();
        let planes = samples.to_vec::<u8>(ColorByPlane).unwrap();
        assert_eq!(planes, [1, 4, 2, 5, 3, 6]);
    }
}

#[test]
fn a_frame_without_samples_is_an_error_that_says_why() {
    // Covers: REQ-CODEC-0003
    let cell = Cell::low(8, 8, false);
    let error = |bytes: &[u8], description: &PixelDescription| {
        FrameSamples::of(bytes, description).unwrap_err()
    };

    let description = describe((2, 2), 3, YbrPartial420, ColorByPixel, cell);
    let no_size = |photometric_interpretation, columns| {
        SampleError::Description(PixelDescriptionError::NoNativeSize {
            photometric_interpretation,
            columns,
        })
    };
    assert_eq!(error(&[0; 8], &description), no_size(YbrPartial420, 2));
    let description = describe((2, 3), 3, YbrFull422, ColorByPixel, cell);
    assert_eq!(error(&[0; 12], &description), no_size(YbrFull422, 3));

    for (term, message) in [
        (
            YbrFull422,
            "where the samples of Photometric Interpretation (0028,0004) YBR_FULL_422 are is not \
             defined for Planar Configuration (0028,0006) 1",
        ),
        (
            YbrPartial422,
            "where the samples of Photometric Interpretation (0028,0004) YBR_PARTIAL_422 are is \
             not defined for Planar Configuration (0028,0006) 1",
        ),
    ] {
        let description = describe((1, 2), 3, term.clone(), ColorByPlane, cell);
        assert_eq!(description.frame_len(), Ok(4), "the bytes can be had");
        let error = error(&[0; 4], &description);
        assert_eq!(error.to_string(), message);
        let photometric_interpretation = term;
        let expected = SampleError::SharedByPlane {
            photometric_interpretation,
        };
        assert_eq!(error, expected);
    }

    let description = row(1, Cell::low(128, 65, false));
    assert_eq!(
        error(&[0; 16], &description),
        SampleError::BitsStored { bits_stored: 65 }
    );

    let description = row(3, Cell::low(16, 12, false));
    for actual in [0, 5, 7, 8] {
        let expected = SampleError::WrongLength {
            expected: 6,
            actual,
        };
        let bytes = vec![0; usize::try_from(actual).unwrap()];
        assert_eq!(error(&bytes, &description), expected);
    }
    let description = row(9, Cell::low(1, 1, false));
    assert!(matches!(
        error(&[0; 9], &description),
        SampleError::WrongLength { expected: 2, .. }
    ));
}

#[test]
fn a_buffer_has_a_place_for_each_sample() {
    // Covers: REQ-CODEC-0003
    let description = row(3, Cell::low(8, 8, false));
    let samples = FrameSamples::of(&[1, 2, 3], &description).unwrap();
    for actual in [0, 2, 4] {
        let mut buffer = vec![9_u8; actual];
        let error = samples.copy_to(ColorByPixel, &mut buffer).unwrap_err();
        assert_eq!(
            error,
            SampleError::BufferLength {
                expected: 3,
                actual
            }
        );
        assert_eq!(buffer, vec![9; actual]);
    }
}

#[test]
fn more_samples_than_fit_into_memory_are_an_error() {
    // Covers: REQ-CODEC-0003
    // What `isize::MAX` is on a 32-bit target, where a `Vec` of more bytes panics.
    let max = u64::from(i32::MAX.unsigned_abs());
    assert_eq!(in_memory(max, 1, max), Ok(2_147_483_647));
    assert_eq!(in_memory(max / 8, 8, max), Ok(268_435_455));
    for (samples, sample_size) in [
        (max + 1, 1),
        (max / 8 + 1, 8),
        // The product, or the number itself, does not fit 32 bits, and here not 64 bits.
        (65_535 * 65_535, 1),
        (1 << 32, 4),
        (u64::MAX, 8),
    ] {
        let error = SampleError::TooLarge {
            samples,
            sample_size,
        };
        assert_eq!(in_memory(samples, sample_size, max), Err(error));
    }
}

/// On a 64-bit target it would allocate them.
#[test]
#[cfg(target_pointer_width = "32")]
fn more_samples_than_an_allocation_can_have_are_an_error() {
    // Covers: REQ-CODEC-0003
    // 32 MB of cells, whose samples take more than 2 GiB as `f64`.
    let cell = Cell::low(1, 1, false);
    let description = describe((16_384, 16_385), 1, Monochrome2, ColorByPixel, cell);
    let bytes = vec![0; 16_384 * 16_385 / 8];
    let samples = FrameSamples::of(&bytes, &description).unwrap();
    let error = SampleError::TooLarge {
        samples: 16_384 * 16_385,
        sample_size: 8,
    };
    assert_eq!(samples.to_vec::<f64>(ColorByPixel), Err(error));
}

/// On a 64-bit target it would allocate them: 2 GiB of samples, of a frame of 256 MiB.
#[test]
#[cfg(target_pointer_width = "32")]
fn more_samples_than_a_frame_can_have_are_an_error() {
    // Covers: REQ-CODEC-0003
    // Cells of 1 bit, whose samples take one byte each. The pixels are more than `isize::MAX`
    // of them, or, with 3 samples each, only the samples are.
    let cell = Cell::low(1, 1, false);
    for (rows, columns, per_pixel, term, pixels) in [
        (
            65_535_u16,
            32_769_u16,
            1_u16,
            Monochrome2,
            65_535 * 32_769_u64,
        ),
        (26_880, 26_880, 3, Rgb, 26_880 * 26_880),
    ] {
        let description = describe((rows, columns), per_pixel, term, ColorByPixel, cell);
        let samples = pixels * u64::from(per_pixel);
        let bytes = vec![0; usize::try_from(samples.div_ceil(8)).unwrap()];
        // The number that does not fit is that of the pixels if they do not, else of the samples.
        let too_many = if per_pixel == 1 { pixels } else { samples };
        let error = SampleError::TooLarge {
            samples: too_many,
            sample_size: 1,
        };
        assert_eq!(FrameSamples::of(&bytes, &description).err(), Some(error));
    }
}

#[test]
fn a_frame_of_an_image_has_samples() {
    // Covers: REQ-CODEC-0003
    let mut image = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, 3),
        (tags::COLUMNS, 3),
        (tags::BITS_ALLOCATED, 1),
        (tags::BITS_STORED, 1),
        (tags::HIGH_BIT, 0),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        image.set_u16s(tag, &[value]).unwrap();
    }
    image
        .set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
        .unwrap();
    image.set_integers(tags::NUMBER_OF_FRAMES, &[2]).unwrap();
    let pixels = vec![0b1111_1111, 0b0000_0011, 0b0000_0010, 0];
    image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, pixels));

    let syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN;
    let frames = ImageFrames::of(&image, syntax, &CodecRegistry::new()).unwrap();
    let second = frames.get(1).unwrap();
    let samples = second.samples().unwrap();
    let values = SampleValues::U8(vec![1, 0, 0, 0, 0, 0, 0, 0, 1].into());
    assert_eq!(samples.values(ColorByPixel), values);
    assert!(!values.is_empty());
}

/// A cell of one of the sizes, with its samples anywhere.
fn any_cell() -> impl Strategy<Value = Cell> {
    select(vec![1_u16, 8, 16, 24, 32, 40, 64, 72, 128])
        .prop_flat_map(|allocated| (Just(allocated), 1..=allocated.min(64)))
        .prop_flat_map(|(allocated, stored)| {
            (
                Just(allocated),
                Just(stored),
                stored - 1..allocated,
                any::<bool>(),
            )
        })
        .prop_map(|(allocated, stored, high, signed)| Cell::new(allocated, stored, high, signed))
}

/// Rows and columns: of a few pixels, and of more than are read at once.
fn any_size() -> impl Strategy<Value = (u16, u16)> {
    let most: u16 = if cfg!(miri) { 8 } else { 60 };
    (1..=most, 1..=most)
}

proptest! {
    #![proptest_config(proptest_config(256, 4))]

    #[test]
    fn either_order_gives_the_samples_whatever_the_stored_one(
        cell in any_cell(),
        size in any_size(),
        samples in select(vec![1_u16, 2, 3, 4, 5, 2000]),
        stored in select(ORDERS.to_vec()),
        seed in 1_u64..,
    ) {
        // Covers: REQ-CODEC-0003
        // More samples per pixel than are read at once, of a few pixels.
        let size = if samples == 2000 { (1, size.1 % 4 + 1) } else { size };
        let term = if samples == 3 { Rgb } else { Other("PRIVATE".to_owned()) };
        let description = describe(size, samples, term, stored, cell);
        let (planes, pixels) = (usize::from(samples), usize::from(size.0) * usize::from(size.1));
        let mut bits = bits_of(seed);
        let by_plane: Vec<Vec<i128>> = (0..planes)
            .map(|_| (0..pixels).map(|_| cell.value(bits())).collect())
            .collect();
        let by_pixel: Vec<i128> = (0..pixels)
            .flat_map(|pixel| by_plane.iter().map(move |plane| plane[pixel]))
            .collect();
        let by_plane = by_plane.concat();

        let values = if stored == ColorByPixel { &by_pixel } else { &by_plane };
        let bytes = write(values, cell, || bits() % 2 == 1);
        let frame = FrameSamples::of(&bytes, &description).unwrap();
        check(&frame, ColorByPixel, cell, &by_pixel);
        check(&frame, ColorByPlane, cell, &by_plane);
    }

    #[test]
    fn shared_chrominance_goes_to_its_two_pixels(
        cell in any_cell(),
        size in any_size(),
        seed in 1_u64..,
    ) {
        // Covers: REQ-CODEC-0003
        let size = (size.0, size.1 * 2);
        let description = describe(size, 3, YbrFull422, ColorByPixel, cell);
        let pixels = usize::from(size.0) * usize::from(size.1);
        let mut bits = bits_of(seed);
        let stored: Vec<i128> = (0..pixels * 2).map(|_| cell.value(bits())).collect();
        let by_pixel: Vec<i128> = (0..pixels)
            .flat_map(|pixel| {
                let pair = pixel / 2 * 4;
                [pair + pixel % 2, pair + 2, pair + 3].map(|at| stored[at])
            })
            .collect();
        let by_plane: Vec<i128> = (0..3)
            .flat_map(|plane| by_pixel.iter().skip(plane).step_by(3).copied())
            .collect();

        let bytes = write(&stored, cell, || bits() % 2 == 1);
        let frame = FrameSamples::of(&bytes, &description).unwrap();
        check(&frame, ColorByPixel, cell, &by_pixel);
        check(&frame, ColorByPlane, cell, &by_plane);
    }
}
