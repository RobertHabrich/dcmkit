//! The decoder of JPEG: the sequential DCT processes 1, 2 and 4 (REQ-CODEC-0006, ITU-T T.81). The
//! codestreams are from an encoder for these tests, or by hand, and the samples they should give from
//! the formulas of T.81 in floating-point numbers, both apart from the library.

use std::f64::consts::PI;

use dcmkit::codecs::{
    CodecError, Contradiction, DecodeLimits, DecodeRequest, Decoder, JpegDecoder, JpegError,
    PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::Dataset;
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::jpeg::{NO_END, Outcome, check_any, decode_as, dht, error, image, other, stream};
use super::jpeg_dct_encoder::{self as dct, Component, DctEncoder, zigzag};
use super::jpeg_encoder::{Encoder, entropy_coded, segment};

const SUBSAMPLED: [(usize, usize); 3] = [(2, 2), (1, 1), (1, 1)];
const FULL: [(usize, usize); 3] = [(1, 1); 3];

/// The attributes of the image `encoder` has.
fn image_of(encoder: &DctEncoder) -> Dataset<'static> {
    let number = |number: usize| u16::try_from(number).unwrap();
    image(
        number(encoder.components.len()),
        (number(encoder.height), number(encoder.width)),
        number(encoder.precision.next_multiple_of(8)),
        number(encoder.precision),
    )
}

fn labelled(encoder: &DctEncoder, term: &str) -> Dataset<'static> {
    let mut set = image_of(encoder);
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set
}

fn decode(set: &Dataset<'static>, stream: &[u8]) -> Outcome {
    decode_as(uids::JPEG_EXTENDED12_BIT, JpegDecoder::new(), set, stream)
}

fn decode_filled(set: &Dataset<'static>, stream: &[u8]) -> Outcome {
    let decoder = JpegDecoder::new().with_missing_filled(true);
    decode_as(uids::JPEG_EXTENDED12_BIT, decoder, set, stream)
}

/// The frame of a codestream in which nothing is wrong.
fn decoded(set: &Dataset<'static>, stream: &[u8]) -> Vec<u8> {
    let (data, description, found) = decode(set, stream).unwrap();
    assert_eq!(description, PixelDescription::of(set).unwrap());
    assert_eq!(found, []);
    data
}

/// What is wrong with the codestream, however lenient the codec is.
fn malformed(set: &Dataset<'static>, stream: &[u8]) -> JpegError {
    let (strict, malformed) = error(decode(set, stream));
    assert!(malformed, "{strict:?}");
    assert_eq!(error(decode_filled(set, stream)), (strict.clone(), true));
    strict
}

fn offset(at: usize) -> u64 {
    u64::try_from(at).unwrap()
}

/// Where the first marker with this second byte is.
fn find(stream: &[u8], marker: u8) -> usize {
    let mut two = stream.windows(2);
    two.position(|two| two == [0xFF, marker]).unwrap()
}

/// The least and the largest sample a decoder may give for each of a component: the same but where
/// the formula of T.81 §A.3.3 is so near the middle of two that it does not tell.
fn plane(encoder: &DctEncoder, component: usize) -> Vec<[i64; 2]> {
    let Component {
        blocks,
        quantization,
        ..
    } = &encoder.components[component];
    let half = 1_i64 << (encoder.precision - 1);
    let blocks: Vec<[[i64; 2]; 64]> = blocks
        .iter()
        .map(|block| {
            std::array::from_fn(|at| {
                let terms = (0..64).filter(|place| block[*place] != 0).map(|place| {
                    let wave = |at: usize, frequency: usize| {
                        let factor = if frequency == 0 { 0.5_f64.sqrt() } else { 1.0 };
                        let angle = u32::try_from((2 * at + 1) * frequency).unwrap();
                        factor * (f64::from(angle) * PI / 16.0).cos()
                    };
                    let value = f64::from(block[place]) * f64::from(quantization[place]);
                    value * wave(at % 8, place % 8) * wave(at / 8, place / 8) / 4.0
                });
                let exact: f64 = terms.sum();
                [-0.01, 0.01].map(|error| {
                    #[expect(clippy::cast_possible_truncation, reason = "far below 2^63")]
                    let rounded = (exact + 0.5 + error).floor() as i64;
                    (rounded + half).clamp(0, 2 * half - 1)
                })
            })
        })
        .collect();
    let ((width, height), (across, _)) = (encoder.size(component), encoder.grid(component));
    (0..width * height)
        .map(|at| {
            let (x, y) = (at % width, at / width);
            blocks[y / 8 * across + x / 8][y % 8 * 8 + x % 8]
        })
        .collect()
}

/// The part of each of `samples` that is in the pixel `at`, in one direction, by the distance between
/// their middles, for `own` samples in `all` pixels: in parts of 2 · `all`, which is what they add
/// up to. Beyond the middle of the first and the last sample, it is that one.
fn parts(at: usize, own: usize, all: usize, samples: usize) -> Vec<(usize, i64)> {
    let whole = i64::try_from(2 * all).unwrap();
    let middle = i64::try_from((2 * at + 1) * own).unwrap() - whole / 2;
    let last = i64::try_from(samples - 1).unwrap() * whole;
    let middle = middle.clamp(0, last);
    (0..samples)
        .map(|sample| {
            let distance = (i64::try_from(sample).unwrap() * whole - middle).abs();
            (sample, (whole - distance).max(0))
        })
        .filter(|(_, part)| *part > 0)
        .collect()
}

/// The least and the largest value of each sample of the frame, color by pixel.
fn frame(encoder: &DctEncoder) -> Vec<[i64; 2]> {
    let count = encoder.components.len();
    let mut frame = vec![[0; 2]; encoder.width * encoder.height * count];
    let largest = encoder.largest();
    for component in 0..count {
        let samples = plane(encoder, component);
        let (width, height) = encoder.size(component);
        let own = encoder.components[component].sampling;
        for (at, pixel) in frame.chunks_mut(count).enumerate() {
            let across = parts(at % encoder.width, own.0, largest.0, width);
            let down = parts(at / encoder.width, own.1, largest.1, height);
            let whole = i64::try_from(4 * largest.0 * largest.1).unwrap();
            pixel[component] = [0, 1].map(|end| {
                let sum = down.iter().flat_map(|(line, down)| {
                    let line = &samples[line * width..];
                    let line = across
                        .iter()
                        .map(move |(at, across)| line[*at][end] * across);
                    line.map(move |sample| sample * down)
                });
                let sum: i64 = sum.sum();
                // From the middle down in the even columns, or the odd ones where lines share samples.
                let middle = 2 * sum.rem_euclid(whole) == whole;
                let down = (at % encoder.width).is_multiple_of(2) == (own.1 == largest.1);
                if middle && down {
                    sum.div_euclid(whole)
                } else {
                    (2 * sum + whole).div_euclid(2 * whole)
                }
            });
        }
    }
    frame
}

/// The samples in cells of `cell` bytes.
fn samples(data: &[u8], cell: usize) -> Vec<i64> {
    let sample = |bytes: &[u8]| {
        let bytes = bytes.iter().rev();
        bytes.fold(0, |sample, byte| sample << 8 | i64::from(*byte))
    };
    data.chunks(cell).map(sample).collect()
}

fn assert_frame(data: &[u8], cell: usize, encoder: &DctEncoder) {
    let (ours, expected) = (samples(data, cell), frame(encoder));
    assert_eq!(ours.len(), expected.len());
    for (at, (ours, [least, most])) in ours.iter().zip(expected).enumerate() {
        assert!(
            (least..=most).contains(ours),
            "sample {at}: {ours}, not {least}"
        );
    }
}

/// By hand, all of it: two blocks, of which the first is 128 + 16 / 8, and the second has a DC
/// coefficient of 16 - 24 = -8 and the one after it 2 · 9.
// Covers: REQ-CODEC-0006
#[test]
fn a_block_is_what_its_codes_say() {
    let set = image(1, (8, 16), 8, 8);
    let mut quantization = vec![0];
    quantization.extend((0..64).map(|nth| 8 + nth));
    let codestream = stream(&[
        &segment(0xDB, &quantization),
        // DC: 0 for the category 2. AC: 0 for the end of the block, 10 for the category 2.
        &dht(0x00, &[(1, 2)]),
        &dht(0x10, &[(1, 0), (2, 2)]),
        &segment(0xC0, &[8, 0, 8, 0, 16, 1, 1, 0x11, 0]),
        &segment(0xDA, &[1, 1, 0, 0, 63, 0]),
        // 0 10, 0; 0 00, 10 10, 0; padding.
        &[0b0100_0001, 0b0100_1111],
    ]);
    let set_16 = {
        let mut set = set.clone();
        set.set_u16s(tags::BITS_ALLOCATED, &[16]).unwrap();
        set
    };
    // -8 / 8, and 18 / 4 · √½ · cos((2x + 1) π / 16) of 3.12, 2.65, 1.77 and 0.62 and back.
    let line = [130, 130, 129, 128, 126, 125, 124, 124];
    let expected: Vec<u8> = [[130; 8], line].concat().repeat(8);
    assert_eq!(decoded(&set, &codestream), expected);
    let wide: Vec<u8> = expected.iter().flat_map(|sample| [*sample, 0]).collect();
    assert_eq!(decoded(&set_16, &codestream), wide);
    let header = JpegDecoder::new().header(&codestream).unwrap();
    assert_eq!((header.rows, header.columns), (Some(8), Some(16)));
    assert_eq!(
        (header.samples_per_pixel, header.bits_per_sample),
        (Some(1), Some(8))
    );
}

/// By hand: a chrominance sample for two pixels, in the middle between them. 141.5 and 119.5 are in
/// odd columns, and go up; 136.5 and 114.5 are in even ones, and go down.
// Covers: REQ-CODEC-0006
#[test]
fn chrominance_is_on_the_line_between_its_samples() {
    let mut encoder = dct::image(8, (16, 8), &[(2, 1), (1, 1), (1, 1)]);
    for component in &mut encoder.components {
        component.quantization = [16; 64];
        component.blocks = vec![[0; 64]; component.blocks.len()];
    }
    // One wave along the line: 128 + 160 / 4 · √½ · cos((2x + 1) π / 16).
    encoder.components[1].blocks[0][1] = 10;
    let data = decoded(&image_of(&encoder), &encoder.encode());
    let row: Vec<u8> = data[..48].iter().skip(1).step_by(3).copied().collect();
    // Of the samples 156, 152, 144, 134, 122, 112, 104 and 100.
    let expected = [
        156, 155, 153, 150, 146, 142, 136, 131, 125, 120, 114, 110, 106, 103, 101, 100,
    ];
    assert_eq!(row, expected);
    assert_frame(&data, 1, &encoder);
}

/// Rounding does not make a component larger or smaller: of the values that are in the middle of two,
/// about as many go up as down.
// Covers: REQ-CODEC-0006
#[test]
fn the_middle_of_two_values_is_up_and_down_as_often() {
    for sampling in [(2, 1), (2, 2), (1, 2), (4, 1)] {
        let encoder = dct::image(8, (64, 64), &[sampling, (1, 1)]);
        let data = samples(&decoded(&image_of(&encoder), &encoder.encode()), 1);
        let plane = plane(&encoder, 1);
        let (width, height) = encoder.size(1);
        let whole = i64::try_from(4 * sampling.0 * sampling.1).unwrap();
        let (mut off, mut middles) = (0, 0);
        for (at, ours) in data.iter().skip(1).step_by(2).enumerate() {
            let across = parts(at % 64, 1, sampling.0, width);
            let down = parts(at / 64, 1, sampling.1, height);
            let sum: i64 = down
                .iter()
                .flat_map(|(line, down)| {
                    let line = &plane[line * width..];
                    across
                        .iter()
                        .map(move |(at, part)| line[*at][0] * part * down)
                })
                .sum();
            if 2 * sum.rem_euclid(whole) == whole {
                middles += 1;
                off += (ours * whole - sum).signum();
            }
        }
        assert!(middles > 100, "{sampling:?}: {middles}");
        assert!(off.abs() * 4 < middles, "{sampling:?}: {off} of {middles}");
    }
}

/// Every pair of factors for the first and the other components, which are up to 4 in a direction.
// Covers: REQ-CODEC-0006
#[test]
fn every_sampling_factor_is_undone() {
    let factors: Vec<(usize, usize)> = (1..=4).flat_map(|h| (1..=4).map(move |v| (h, v))).collect();
    let step = if cfg!(miri) { 37 } else { 1 };
    let pairs = factors
        .iter()
        .flat_map(|first| factors.iter().map(move |second| (*first, *second)));
    for (first, second) in pairs.step_by(step) {
        // Under Miri the larger image is a smaller one that is still beyond a block in both ways.
        let larger = if cfg!(miri) { (19, 11) } else { (37, 19) };
        for (width, height) in [larger, (1, 1)] {
            let mut encoder = dct::image(8, (width, height), &[first, second]);
            let interleaved = decoded(&image_of(&encoder), &encoder.encode());
            assert_frame(&interleaved, 1, &encoder);
            // The same with a scan for each component, which has no blocks beyond it.
            encoder.scans = vec![vec![1], vec![0]];
            assert_eq!(decoded(&image_of(&encoder), &encoder.encode()), interleaved);
        }
    }
}

/// Any image and way to compress it, with coefficients that images have.
fn encoder() -> impl Strategy<Value = DctEncoder> {
    let factor = prop_oneof![4 => 1_usize..=2, 1 => 3_usize..=4];
    let size = prop_oneof![(1_usize..40, 1_usize..40), (1_usize..80, 1_usize..9)];
    let components = vec(
        ((factor.clone(), factor), prop::option::of(0_usize..200)),
        1..=5,
    );
    let codes = (components, any::<u8>(), any::<bool>(), any::<bool>());
    let options = (0_usize..5, any::<bool>(), any::<bool>(), any::<bool>());
    (any::<bool>(), size, codes, options, any::<u32>()).prop_map(
        |(deep, (width, height), codes, options, seed)| {
            let (components, scan_bits, in_scans, full) = codes;
            let (restart_interval, lines_after_scan, wide_quantization, extended) = options;
            let precision = if deep { 12 } else { 8 };
            let sampling: Vec<(usize, usize)> = components
                .iter()
                .map(|component| if full { (1, 1) } else { component.0 })
                .collect();
            let mut state = seed;
            let mut random = move |below: u32| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (state >> 8) % below
            };
            let mut encoder = dct::image(precision, (width, height), &sampling);
            for (component, (_, codes_from)) in encoder.components.iter_mut().zip(&components) {
                component.codes_from = *codes_from;
                component.quantization = std::array::from_fn(|_| match random(8) {
                    0 if wide_quantization => u16::try_from(1 + random(2000)).unwrap(),
                    _ => u16::try_from(1 + random(20)).unwrap(),
                });
                let largest = (1 << (precision + 2)) - 1;
                for block in &mut component.blocks {
                    *block = [0; 64];
                    let many = [0, 1, 4, 64][random(4) as usize];
                    for nth in 0..=many {
                        let place = if nth == 0 { 0 } else { random(64) as usize };
                        let most = largest / i32::from(component.quantization[place]);
                        // Mostly small ones.
                        let most = if random(5) == 0 { most } else { most / 32 };
                        let most = u32::try_from(most).unwrap();
                        let value = i32::try_from(random(2 * most + 1)).unwrap();
                        block[place] = value - i32::try_from(most).unwrap();
                    }
                }
            }
            let count = encoder.components.len();
            encoder.scans = vec![vec![]];
            for component in 0..count {
                let last = encoder.scans.last_mut().unwrap();
                if !last.is_empty() && (last.len() == 4 || scan_bits >> component & 1 == 1) {
                    encoder.scans.push(vec![]);
                }
                encoder.scans.last_mut().unwrap().push(component);
            }
            DctEncoder {
                baseline: precision == 8 && !extended,
                restart_interval,
                lines_after_scan,
                tables_in_scans: in_scans || count > 4,
                wide_quantization,
                ..encoder
            }
        },
    )
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    // Covers: REQ-CODEC-0006
    #[test]
    fn what_was_encoded_is_decoded(encoder in encoder(), more_bytes in 0_u16..3) {
        let mut set = image_of(&encoder);
        let precision = u16::try_from(encoder.precision).unwrap();
        let allocated = precision.next_multiple_of(8) + 8 * more_bytes;
        set.set_u16s(tags::BITS_ALLOCATED, &[allocated]).unwrap();
        let data = decoded(&set, &encoder.encode());
        assert_frame(&data, usize::from(allocated / 8), &encoder);
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_damaged_codestream_is_a_frame_or_an_error(
        encoder in encoder(),
        changes in vec((any::<Index>(), any::<u8>()), 0..6),
        markers in vec((any::<Index>(), 0xC0_u8..), 0..2),
        removed in prop::option::of((any::<Index>(), 1_usize..9)),
        keep in prop::option::of(any::<Index>()),
    ) {
        let mut stream = encoder.encode();
        for (at, value) in changes {
            let at = at.index(stream.len());
            stream[at] = value;
        }
        for (at, marker) in markers {
            let at = at.index(stream.len());
            stream.splice(at..at, [0xFF, marker]);
        }
        if let Some((at, count)) = removed {
            let at = at.index(stream.len());
            stream.drain(at..stream.len().min(at + count));
        }
        if let Some(keep) = keep {
            stream.truncate(keep.index(stream.len() + 1));
        }
        check_any(&image_of(&encoder), &stream)?;
    }

    /// Noise after right headers, with tables in which most bits are codes, of the largest numbers
    /// and quantizers there are.
    // Covers: REQ-CODEC-0006
    #[test]
    fn arbitrary_bytes_are_a_frame_or_an_error(
        noise in vec(prop_oneof![4 => any::<u8>(), 1 => select(vec![0, 0xFF, 0xD0])], 0..200),
        deep in any::<bool>(),
    ) {
        let mut encoder = dct::image(if deep { 12 } else { 8 }, (20, 20), &SUBSAMPLED);
        encoder.wide_quantization = true;
        encoder.restart_interval = 3;
        for component in &mut encoder.components {
            component.quantization = [u16::MAX; 64];
        }
        let mut stream = encoder.encode();
        stream.truncate(find(&stream, 0xDA) + 14);
        stream.extend(noise);
        check_any(&image_of(&encoder), &stream)?;
    }
}

/// Differences that add up beyond any number, times the largest quantizer: the ends of the range, and
/// no overflow.
// Covers: REQ-CODEC-0006
#[test]
fn the_largest_numbers_are_limited() {
    let mut encoder = dct::image(12, (8, 64), &[(1, 1)]);
    encoder.wide_quantization = true;
    let component = &mut encoder.components[0];
    component.quantization = [u16::MAX; 64];
    // The differences are -32767, 32767, 32767, 32767 and then as many the other way.
    let means = [-32767, 0, 32767, 65534, 32767, 0, -32767, -65534];
    for (block, mean) in component.blocks.iter_mut().zip(means) {
        *block = [0; 64];
        block[0] = mean;
    }
    let data = decoded(&image_of(&encoder), &encoder.encode());
    // The fourth is limited to 32767 again, from where the next ones start.
    let expected = [0, 2048, 4095, 4095, 2048, 0, 0, 0];
    let first: Vec<i64> = samples(&data, 2).chunks(64).map(|block| block[0]).collect();
    assert_eq!(first, expected);

    // Every coefficient the largest there is, of either sign.
    for sign in [1, -1] {
        encoder.components[0].blocks = vec![[sign * 16383; 64]; 8];
        encoder.components[0].blocks[0][0] = 0;
        let (data, _, found) = decode(&image_of(&encoder), &encoder.encode()).unwrap();
        assert_eq!(found, []);
        let first = samples(&data, 2)[0];
        assert_eq!(first, if sign == 1 { 4095 } else { 0 });
    }
}

/// Cut off after any byte, each sample is right or 0, and those that are 0 are counted: at the size
/// of the frame, where the sampling factors are undone.
// Covers: REQ-CODEC-0006
#[test]
fn a_codestream_cut_off_anywhere_has_the_blocks_up_to_there() {
    let size = if cfg!(miri) { (9, 9) } else { (37, 21) };
    let subsampled = dct::image(8, size, &SUBSAMPLED);
    let apart = DctEncoder {
        scans: vec![vec![0], vec![1], vec![2]],
        ..dct::image(8, size, &[(3, 1), (2, 1), (1, 2)])
    };
    for encoder in [dct::image(12, size, &[(1, 1)]), subsampled, apart] {
        let set = image_of(&encoder);
        let cell = encoder.precision.div_ceil(8);
        let stream = encoder.encode();
        let expected = decoded(&set, &stream);
        assert!(samples(&expected, cell).iter().all(|sample| *sample != 0));
        let mut last = expected.len();
        // Under Miri every 7th length and the last three: each cut is a decode or two, and what is checked of one
        // does not depend on the others but for the count of missing bytes, which only falls.
        let stride = if cfg!(miri) { 7 } else { 1 };
        for len in (0..stream.len()).filter(|len| len % stride == 0 || *len + 3 > stream.len()) {
            let cut = &stream[..len];
            // The last blocks of an MCU can be beyond the image, and the last bits be missing.
            if let Ok((data, _, found)) = decode(&set, cut) {
                assert_eq!((data, found), (expected.clone(), vec![other(NO_END)]));
                assert_eq!(decode_filled(&set, cut).unwrap().0, expected);
                continue;
            }
            let (strict, malformed) = error(decode(&set, cut));
            assert!(malformed);
            let Ok((data, _, found)) = decode_filled(&set, cut) else {
                assert!(len < find(&stream, 0xDA));
                continue;
            };
            let incomplete = matches!(
                strict,
                JpegError::TooShort { .. }
                    | JpegError::Truncated { .. }
                    | JpegError::CannotHold { .. }
            );
            assert!(incomplete, "{strict:?}");
            let missing = match found[..] {
                [Contradiction::Missing { len }] => usize::try_from(len).unwrap(),
                _ => panic!("{found:?}"),
            };
            assert!(missing <= last && missing > 0, "never fewer with more data");
            last = missing;
            let zero = data.chunks(cell).zip(expected.chunks(cell));
            let zero = zero.filter(|(data, expected)| data != expected);
            let zero: Vec<_> = zero.map(|(data, _)| data).collect();
            assert!(zero.iter().all(|data| data.iter().all(|byte| *byte == 0)));
            assert_eq!(zero.len() * cell, missing);
        }
    }
}

/// Which samples are missing with a block, exactly: of a subsampled component those next to its own
/// too, for which one of it would be needed.
// Covers: REQ-CODEC-0006
#[test]
fn a_missing_block_is_0_with_what_is_made_from_it() {
    let encoder = DctEncoder {
        restart_interval: 1,
        ..dct::image(8, (32, 32), &SUBSAMPLED)
    };
    let set = image_of(&encoder);
    let stream = encoder.encode();
    let expected = decoded(&set, &stream);
    // Without the data of the second of the four MCUs, at the upper right.
    let (first, second) = (find(&stream, 0xD0), find(&stream, 0xD1));
    let without = [&stream[..first + 2], &stream[second..]].concat();
    let (strict, _) = error(decode(&set, &without));
    let of_scan = 32 * 32 + 2 * 16 * 16;
    let expected_error = JpegError::TooShort {
        offset: offset(first + 2),
        needed: of_scan,
        actual: of_scan / 4,
    };
    assert_eq!(strict, expected_error);
    let (data, _, found) = decode_filled(&set, &without).unwrap();
    let mut missing = 0;
    for (at, (data, expected)) in data.chunks(3).zip(expected.chunks(3)).enumerate() {
        let (x, y) = (at % 32, at / 32);
        let y_missing = x >= 16 && y < 16;
        // The pixel before the middle of the first sample of the block, and that after the last one.
        let c_missing = x >= 15 && y < 17;
        let expected = [
            if y_missing { 0 } else { expected[0] },
            if c_missing { 0 } else { expected[1] },
            if c_missing { 0 } else { expected[2] },
        ];
        missing += u64::from(y_missing) + 2 * u64::from(c_missing);
        assert_eq!(data, expected, "{x} {y}");
    }
    assert_eq!(found, [Contradiction::Missing { len: missing }]);

    // The markers out of sequence.
    let mut wrong = stream.clone();
    wrong[second + 1] = 0xD3;
    let expected = JpegError::RestartOrder {
        expected: 1,
        found: 3,
        offset: offset(second),
    };
    assert_eq!(malformed(&set, &wrong), expected);

    // Without a scan, a component is missing as a whole.
    let encoder = DctEncoder {
        scans: vec![vec![0], vec![2]],
        ..dct::image(8, (9, 5), &SUBSAMPLED)
    };
    let set = image_of(&encoder);
    let stream = encoder.encode();
    let expected = JpegError::MissingComponent {
        component: 2,
        offset: offset(stream.len() - 2),
    };
    assert_eq!(error(decode(&set, &stream)), (expected, true));
    let (data, _, found) = decode_filled(&set, &stream).unwrap();
    assert!(
        data.chunks(3)
            .all(|pixel| pixel[0] != 0 && pixel[1] == 0 && pixel[2] != 0)
    );
    assert_eq!(found, [Contradiction::Missing { len: 45 }]);
}

/// The tables in force at a scan are those defined last before it.
// Covers: REQ-CODEC-0006
#[test]
fn each_scan_has_its_own_tables() {
    let mut encoder = dct::image(8, (30, 9), &FULL);
    encoder.scans = vec![vec![2], vec![0, 1]];
    encoder.tables_in_scans = true;
    for (component, quantizer) in encoder.components.iter_mut().zip([3, 9, 27]) {
        component.quantization = [quantizer; 64];
        component.codes_from = Some(quantizer.into());
    }
    let data = decoded(&image_of(&encoder), &encoder.encode());
    assert_frame(&data, 1, &encoder);
}

/// The frame of a color image has every sample, whatever the label says of sharing them.
// Covers: REQ-CODEC-0006
#[test]
fn a_frame_labelled_as_4_2_2_is_ybr_full() {
    let contradiction = Contradiction::PhotometricInterpretation {
        declared: PhotometricInterpretation::YbrFull422,
        codestream: PhotometricInterpretation::YbrFull,
    };
    for (sampling, complete) in [
        (FULL, true),
        ([(2, 2); 3], true),
        ([(2, 1), (1, 1), (1, 1)], false),
        (SUBSAMPLED, false),
        ([(1, 2), (1, 1), (1, 1)], false),
    ] {
        // An odd width, which a native frame of 4:2:2 cannot have.
        let encoder = dct::image(8, (9, 9), &sampling);
        let mut set = labelled(&encoder, "YBR_FULL_422");
        set.set_u16s(tags::PLANAR_CONFIGURATION, &[1]).unwrap();
        for result in [
            decode(&set, &encoder.encode()),
            decode_filled(&set, &encoder.encode()),
        ] {
            let (data, description, found) = result.unwrap();
            assert_frame(&data, 1, &encoder);
            assert_eq!(
                description.photometric_interpretation().as_str(),
                "YBR_FULL"
            );
            let planar = description.planar_configuration();
            assert_eq!(planar, Some(PlanarConfiguration::ColorByPixel));
            assert_eq!(
                found,
                Vec::from_iter(complete.then(|| contradiction.clone()))
            );
        }
        for term in ["YBR_FULL", "RGB"] {
            decoded(&labelled(&encoder, term), &encoder.encode());
        }
        // Whether something is missing does not matter for this.
        let stream = encoder.encode();
        let (_, _, found) = decode_filled(&set, &stream[..stream.len() - 6]).unwrap();
        assert!(matches!(found.last(), Some(Contradiction::Missing { .. })));
    }

    let encoder = dct::image(8, (9, 9), &SUBSAMPLED);
    let (refused, malformed) = error(decode(
        &labelled(&encoder, "YBR_PARTIAL_422"),
        &encoder.encode(),
    ));
    assert!(!malformed && matches!(refused, JpegError::SharedSamples { .. }));
    for term in ["YBR_PARTIAL_420", "YBR_ICT", "YBR_RCT"] {
        let refused = decode(&labelled(&encoder, term), &encoder.encode());
        assert!(matches!(refused, Err(CodecError::Description(_))), "{term}");
    }
    let gray = image(1, (9, 9), 8, 8);
    let expected = JpegError::ComponentCount {
        declared: 1,
        codestream: 3,
    };
    assert_eq!(error(decode(&gray, &encoder.encode())), (expected, false));
}

/// What the markers say of the color space is reported if it contradicts the label, for the lossless
/// process as well, and never followed.
// Covers: REQ-CODEC-0006
#[test]
fn markers_that_contradict_the_color_space_are_reported() {
    use PhotometricInterpretation::{Rgb, YbrFull, YbrFull422};
    let jfif = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    let adobe = |transform: u8| segment(0xEE, &[b"Adobe\0\x64\0\0\0\0", &[transform][..]].concat());
    let encoder = dct::image(8, (9, 9), &SUBSAMPLED);
    let planes = vec![vec![1, 2, 3, 4]; 3];
    let lossless = Encoder::new(8, 2, 2, planes).encode();
    let lossless_set = image(3, (2, 2), 8, 8);
    for (markers, marked) in [
        (vec![], None),
        (jfif.clone(), Some(YbrFull)),
        (adobe(1), Some(YbrFull)),
        (adobe(0), Some(Rgb)),
        (adobe(2), None),
        // That of Adobe counts, in either order, and of two the first.
        ([jfif.clone(), adobe(0)].concat(), Some(Rgb)),
        ([adobe(0), jfif.clone()].concat(), Some(Rgb)),
        ([adobe(1), adobe(0)].concat(), Some(YbrFull)),
        // Other data of applications, and an Adobe segment that is too short.
        (segment(0xE0, b"JFXX\0\x10"), None),
        (segment(0xEE, b"Adobe\0\x64\0\0"), None),
        (segment(0xE1, b"JFIF\0"), None),
    ] {
        for term in [Rgb, YbrFull, YbrFull422] {
            for (stream, set) in [
                (encoder.encode(), image_of(&encoder)),
                (lossless.clone(), lossless_set.clone()),
            ] {
                let mut set = set;
                set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term.as_str())
                    .unwrap();
                let uid = if stream == lossless {
                    uids::JPEG_LOSSLESS
                } else {
                    uids::JPEG_BASELINE8_BIT
                };
                let decode =
                    |stream: &[u8]| decode_as(uid, JpegDecoder::new(), &set, stream).unwrap();
                let without = decode(&stream);
                let with = decode(&[&stream[..2], &markers, &stream[2..]].concat());
                assert_eq!((&with.0, &with.1), (&without.0, &without.1));
                let is_rgb = term == Rgb;
                // Encoders of the lossless process write that of JFIF for RGB too.
                let counts = uid != uids::JPEG_LOSSLESS || markers != jfif;
                let marked = marked.clone().filter(|_| counts);
                let differs = marked.filter(|marked| (*marked == Rgb) != is_rgb);
                let found = differs.map(|marked| Contradiction::ColorSpace {
                    declared: term.clone(),
                    marked,
                });
                let before = without.2.clone().into_iter();
                assert_eq!(
                    with.2,
                    before.chain(found).collect::<Vec<_>>(),
                    "{markers:?}"
                );
            }
        }
    }
    let text = Contradiction::ColorSpace {
        declared: Rgb,
        marked: YbrFull,
    };
    let expected = "a marker of the codestream says YBR_FULL, and the frame is RGB by Photometric \
                    Interpretation (0028,0004)";
    assert_eq!(text.to_string(), expected);
    // One component has no color.
    let gray = dct::image(8, (9, 9), &[(1, 1)]);
    let stream = gray.encode();
    decoded(
        &image_of(&gray),
        &[&stream[..2], &jfif, &stream[2..]].concat(),
    );
}

/// Bits allocated, stored and High Bit by the data set, and what of a precision the frame has, for
/// unsigned and for signed samples.
// Covers: REQ-CODEC-0006
#[test]
fn the_description_follows_a_precision_above_bits_stored() {
    for (precision, cell, unsigned, signed) in [
        (12, (16, 12, 11), (16, 12, 11), (16, 12, 11)),
        // The loss can carry a sample over the 10 bits.
        (12, (16, 10, 9), (16, 12, 11), (16, 10, 9)),
        (12, (16, 10, 13), (16, 12, 11), (16, 10, 11)),
        (8, (8, 7, 6), (8, 8, 7), (8, 7, 6)),
        (12, (24, 1, 0), (24, 12, 11), (24, 1, 0)),
        // More bits than allocated.
        (12, (8, 8, 7), (16, 12, 11), (16, 12, 11)),
        // Fewer than stored.
        (8, (16, 12, 11), (16, 8, 7), (16, 8, 7)),
        (12, (16, 16, 15), (16, 12, 11), (16, 12, 11)),
    ] {
        let encoder = dct::image(precision, (9, 9), &[(1, 1)]);
        for (sign, expected) in [(0, unsigned), (1, signed)] {
            let mut set = image_of(&encoder);
            for (tag, value) in [
                (tags::BITS_ALLOCATED, cell.0),
                (tags::BITS_STORED, cell.1),
                (tags::HIGH_BIT, cell.2),
                (tags::PIXEL_REPRESENTATION, sign),
            ] {
                set.set_u16s(tag, &[value]).unwrap();
            }
            let (data, description, found) = decode(&set, &encoder.encode()).unwrap();
            assert_frame(&data, usize::from(expected.0) / 8, &encoder);
            let is = (
                description.bits_allocated(),
                description.bits_stored(),
                description.high_bit(),
            );
            assert_eq!(is, expected, "{precision} {cell:?} {sign}");
            let signed = description.sample_type() == SampleType::Signed;
            assert_eq!(signed, sign == 1);
            let codestream = u16::try_from(precision).unwrap();
            let bits_stored = Contradiction::BitsStored {
                declared: cell.1,
                codestream,
            };
            assert_eq!(
                found,
                Vec::from_iter((cell.1 != codestream).then_some(bits_stored))
            );
        }
    }
}

/// The process is that of the frame header, and reported if the transfer syntax is for another.
// Covers: REQ-CODEC-0006
#[test]
fn a_process_of_another_transfer_syntax_is_decoded_and_reported() {
    let baseline = dct::image(8, (9, 9), &[(1, 1)]);
    let extended = DctEncoder {
        baseline: false,
        ..baseline.clone()
    };
    let lossless = Encoder::new(8, 9, 9, vec![vec![7; 81]]);
    let set = image_of(&baseline);
    let names = ["JPEG Baseline", "extended sequential JPEG", "lossless JPEG"];
    let streams = [baseline.encode(), extended.encode(), lossless.encode()];
    for (uid, own, right) in [
        (uids::JPEG_BASELINE8_BIT, 0, &[0][..]),
        (uids::JPEG_EXTENDED12_BIT, 1, &[0, 1]),
        (uids::JPEG_LOSSLESS, 2, &[2]),
        (uids::JPEG_LOSSLESS_SV1, 2, &[2]),
        ("1.2.826.0.1.3680043.9.9999.7", 0, &[0, 1, 2]),
    ] {
        for (process, stream) in streams.iter().enumerate() {
            let (data, _, found) = decode_as(uid, JpegDecoder::new(), &set, stream).unwrap();
            if process < 2 {
                assert_frame(&data, 1, &baseline);
            }
            let text = format!(
                "the codestream is {}, and its transfer syntax is for {}",
                names[process], names[own]
            );
            let reported = !right.contains(&process);
            assert_eq!(
                found,
                Vec::from_iter(reported.then(|| other(&text))),
                "{uid}"
            );
        }
    }
}

/// Before anything is allocated, for the three samples a pixel that the frame has, by the frame header
/// and by a DNL segment.
// Covers: REQ-CODEC-0004, REQ-CODEC-0006
#[test]
fn a_frame_that_is_too_large_or_cannot_be_there_is_refused() {
    let encoder = dct::image(8, (8, 6), &SUBSAMPLED);
    let later = DctEncoder {
        lines_after_scan: true,
        ..encoder.clone()
    };
    let set = labelled(&encoder, "YBR_FULL_422");
    let mut fewer_rows = set.clone();
    fewer_rows.set_u16s(tags::ROWS, &[1]).unwrap();
    for (set, encoder) in [(set, &encoder), (fewer_rows, &later)] {
        let description = PixelDescription::of(&set).unwrap();
        for (limit, fits) in [(144, true), (143, false)] {
            let limits = DecodeLimits::new().with_max_frame_len(limit);
            let request =
                DecodeRequest::new(&description, uids::JPEG_BASELINE8_BIT).with_limits(limits);
            match JpegDecoder::new().decode(&encoder.encode(), &request) {
                Ok(frame) if fits => assert_eq!(frame.data().len(), 144),
                Err(CodecError::FrameTooLarge {
                    needed: 144,
                    limit: 143,
                }) if !fits => {}
                other => panic!("{other:?}"),
            }
        }
    }

    // Two bits for each block of the image: 32 by 32 of the first component and 16 by 16 of the
    // others are 384 bytes.
    let mut quantization = vec![0];
    quantization.extend([1; 64]);
    let scan = segment(0xDA, &[3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);
    let headers = [
        segment(0xDB, &quantization),
        dht(0x00, &[(1, 0)]),
        dht(0x10, &[(1, 0)]),
        segment(
            0xC0,
            &[8, 1, 0, 1, 0, 3, 1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0],
        ),
        scan.clone(),
    ]
    .concat();
    let set = image(3, (256, 256), 8, 8);
    let enough = stream(&[&headers, &[0; 384]]);
    assert_eq!(decoded(&set, &enough), vec![128; 256 * 256 * 3]);
    // One less, of which the header of the scan and the marker EOI are a part, as the frame header is
    // all that was read then.
    let less = stream(&[&headers, &vec![0; 383 - scan.len() - 2]]);
    let expected = JpegError::CannotHold {
        samples: 256 * 256 * 3 / 2,
        codestream_len: offset(less.len()),
    };
    assert_eq!(error(decode(&set, &less)), (expected, true));
}

/// Changes one byte of a codestream, and expects the fault to be named with its place.
// Covers: REQ-CODEC-0006
#[test]
fn a_fault_in_the_headers_is_an_error() {
    let encoder = dct::image(8, (9, 9), &[(1, 1)]);
    let set = image_of(&encoder);
    let right = encoder.encode();
    decoded(&set, &right);
    let quantization = find(&right, 0xDB);
    let huffman = find(&right, 0xC4);
    let frame = find(&right, 0xC0);
    let scan = find(&right, 0xDA);
    // After the marker, the length, class and destination, and the numbers of codes: the table for DC
    // coefficients has 12 values, and that for AC coefficients follows.
    let ac = huffman + 4 + 17 + 12;
    for (at, value, parameter, named) in [
        (
            quantization + 4,
            0x04,
            "the quantization table destination Tq",
            4,
        ),
        (
            quantization + 4,
            0x20,
            "the precision Pq of a quantization table",
            2,
        ),
        (quantization + 7, 0, "the quantization table element Q", 0),
        (frame + 4, 12, "the precision P", 12),
        (frame + 4, 7, "the precision P", 7),
        (frame + 12, 4, "the quantization table destination Tq", 4),
        (scan + 6, 0x04, "the Huffman table destination Ta", 4),
        (scan + 6, 0x40, "the Huffman table destination Td", 4),
    ] {
        let mut stream = right.clone();
        stream[at] = value;
        let expected = JpegError::InvalidParameter {
            parameter,
            value: named,
            offset: offset(at),
        };
        assert_eq!(malformed(&set, &stream), expected);
    }
    // 255 codes of 1 bit in the table for AC coefficients, of which there can be 2.
    let mut codes = right.clone();
    codes[ac + 1] = 162;
    codes[ac + 8] = 0;
    let expected = JpegError::HuffmanTable { offset: offset(ac) };
    assert_eq!(malformed(&set, &codes), expected);
    // Tables that are not there.
    let mut missing = right.clone();
    missing[scan + 6] = 0x01;
    let expected = JpegError::NoHuffmanTable {
        class: 1,
        destination: 1,
        offset: offset(scan),
    };
    assert_eq!(malformed(&set, &missing), expected);
    let mut missing = right.clone();
    missing[quantization + 4] = 1;
    let expected = JpegError::NoQuantizationTable {
        destination: 0,
        offset: offset(scan),
    };
    assert_eq!(malformed(&set, &missing), expected);
    // A DQT segment that ends within a table.
    let mut short = right.clone();
    short.drain(quantization + 40..quantization + 41);
    short[quantization + 3] -= 1;
    let expected = JpegError::SegmentLength {
        marker: 0xDB,
        offset: offset(quantization),
    };
    assert_eq!(malformed(&set, &short), expected);
    // Extended has two precisions.
    let mut extended = right.clone();
    (extended[frame + 1], extended[frame + 4]) = (0xC1, 10);
    let expected = JpegError::InvalidParameter {
        parameter: "the precision P",
        value: 10,
        offset: offset(frame + 4),
    };
    assert_eq!(malformed(&set, &extended), expected);

    // None of these matters to a scan that does not use the table, nor to the lossless process.
    let faults = [
        segment(0xDB, &[&[1][..], &[0; 64]].concat()),
        segment(0xC4, &[&[0x13, 255][..], &[0; 15], &[0; 255]].concat()),
        segment(0xC4, &[&[0x03, 1][..], &[0; 15], &[200]].concat()),
    ]
    .concat();
    decoded(&set, &[&right[..2], &faults, &right[2..]].concat());
    let lossless = Encoder::new(8, 9, 9, vec![vec![7; 81]]).encode();
    let broken = segment(0xDB, &[0x77]);
    let with = [&lossless[..2], &faults, &broken, &lossless[2..]].concat();
    let uid = uids::JPEG_LOSSLESS;
    let (data, _, found) = decode_as(uid, JpegDecoder::new(), &set, &with).unwrap();
    assert_eq!((data, found), (vec![7; 81], vec![]));
}

/// Codes of the table that no block can have, wherever they are, and bits that are none.
// Covers: REQ-CODEC-0006
#[test]
#[expect(clippy::too_many_lines, reason = "a table of codestreams")]
fn codes_that_no_block_can_have_are_errors_at_their_byte() {
    let set = image(1, (8, 8), 8, 8);
    let deep = image(1, (8, 8), 16, 12);
    let mut quantization = vec![0];
    quantization.extend([1; 64]);
    let headers = |marker: u8, precision: u8| {
        [
            segment(0xDB, &quantization),
            // DC: 0 for 0, 100 for 11, 101 for 12, 110 for 15, 1110 for 16.
            dht(0x00, &[(1, 0), (3, 11), (3, 12), (3, 15), (4, 16)]),
            // AC: 00 for the end, 01 for 16 zeros, 100 for 15 zeros and a 1, and with 8 bits each
            // from 10100000 on: 5 zeros and no number, and the categories 10, 11, 14 and 15.
            dht(
                0x10,
                &[
                    (2, 0),
                    (2, 0xF0),
                    (3, 0xF1),
                    (8, 0x50),
                    (8, 10),
                    (8, 11),
                    (8, 14),
                    (8, 15),
                ],
            ),
            segment(marker, &[precision, 0, 8, 0, 8, 1, 1, 0x11, 0]),
            segment(0xDA, &[1, 1, 0, 0, 63, 0]),
        ]
        .concat()
    };
    let (shallow, extended) = (headers(0xC0, 8), headers(0xC1, 12));
    let start = 2 + shallow.len();
    let coefficient = |at: usize| JpegError::InvalidCoefficient {
        offset: offset(start + at),
    };
    let code = |at: usize| JpegError::InvalidCode {
        offset: offset(start + at),
    };
    for (data, eight, twelve) in [
        // 16 zeros three times leave 15 coefficients, so not 15 zeros and a number.
        (&[0b0010_1010, 0b0111_1111][..], None, None),
        (
            &[0b0010_1011, 0b0010_0111, 0, 0],
            Some(coefficient(0)),
            Some(coefficient(0)),
        ),
        (
            &[0b0010_1010, 0b1000_0000, 0, 0],
            Some(coefficient(0)),
            Some(coefficient(0)),
        ),
        // 15 zeros and a number three times leave as many.
        (
            &[0b0100_1100, 0b1100_1100, 0b1001_1111],
            Some(coefficient(1)),
            Some(coefficient(1)),
        ),
        // 5 zeros and no number.
        (
            &[0b0101_0000, 0b0000_0000, 0, 0],
            Some(coefficient(0)),
            Some(coefficient(0)),
        ),
        // The categories of AC coefficients: 10 with the number 1023, 11, 14 and 15.
        (&[0b0101_0000, 0b1111_1111, 0, 0b1110_0111], None, None),
        (
            &[0b0101_0001, 0b0111_1111, 0b1111_0011, 0],
            Some(coefficient(0)),
            None,
        ),
        (
            &[0b0101_0001, 0b1111_1111, 0, 0b1111_1110, 0b0111_1111],
            Some(coefficient(0)),
            None,
        ),
        (
            &[0b0101_0010, 0b0011_1111, 0, 0, 0, 0],
            Some(coefficient(0)),
            Some(coefficient(0)),
        ),
        // Those of DC coefficients: 11, 12, 15 and 16.
        (&[0b1001_1111, 0b1111_1100, 0], None, None),
        (&[0b1011_1111, 0b1111_1110, 0], Some(coefficient(0)), None),
        (
            &[0b1101_0000, 0b0000_0000, 0b0000_1111],
            Some(coefficient(0)),
            None,
        ),
        (
            &[0b1110_0000, 0, 0, 0],
            Some(coefficient(0)),
            Some(coefficient(0)),
        ),
        // Bits that are no code, in the place of a DC and of an AC coefficient.
        (&[0b1111_0000, 0, 0, 0], Some(code(0)), Some(code(0))),
        (&[0b0110_0000, 0, 0, 0], Some(code(0)), Some(code(0))),
    ] {
        for (headers, set, expected) in [(&shallow, &set, eight), (&extended, &deep, twelve)] {
            let stream = stream(&[headers, data]);
            match expected {
                Some(expected) => assert_eq!(malformed(set, &stream), expected, "{data:?}"),
                None => {
                    decode(set, &stream).unwrap();
                }
            }
        }
    }
    // A code that is cut is no fault of its own: 01, then 10100 of 10100001.
    let cut = stream(&[&shallow, &[0b0011_0100]]);
    let (strict, _) = error(decode(&set, &cut));
    let expected = JpegError::TooShort {
        offset: offset(start + 1),
        needed: 64,
        actual: 0,
    };
    assert_eq!(strict, expected);
    let (data, _, found) = decode_filled(&set, &cut).unwrap();
    assert_eq!(
        (data, found),
        (vec![0; 64], vec![Contradiction::Missing { len: 64 }])
    );
}

/// The code for 16 zeros as the last of a block, in two of three blocks: the third has the code for
/// its end, and is read from the right bit.
// Covers: REQ-CODEC-0006
#[test]
fn sixteen_zeros_at_the_end_of_a_block_complete_it() {
    let set = image(1, (8, 24), 8, 8);
    let mut quantization = vec![0];
    quantization.extend([8; 64]);
    let headers = [
        segment(0xDB, &quantization),
        // DC: 0 for the category 2.
        dht(0x00, &[(1, 2)]),
        // AC: 00 for the end, 01 for 16 zeros, 100 for 14 zeros and a 1, 101 for 15 and a 1, 110 for
        // a number of the category 2.
        dht(0x10, &[(2, 0), (2, 0xF0), (3, 0xE1), (3, 0xF1), (3, 0x02)]),
        segment(0xC0, &[8, 0, 8, 0, 24, 1, 1, 0x11, 0]),
        segment(0xDA, &[1, 1, 0, 0, 63, 0]),
    ]
    .concat();
    let start = 2 + headers.len();
    let decode_bits = |blocks: &[&str]| {
        let bits: Vec<bool> = blocks.concat().chars().map(|bit| bit == '1').collect();
        stream(&[&headers, &entropy_coded(&bits)])
    };
    let mean = "010";
    // A 1 at the 15th place after the DC coefficient, and 3 times 16 zeros.
    let first = [mean, "1001", "01", "01", "01"].concat();
    let ended = [mean, "1001", "00"].concat();
    // A 2 at the first place, a 1 at the 32nd and at the 47th, and 16 zeros.
    let second = [mean, "11010", "01", "1001", "1001", "01"].concat();
    let right = [mean, "11010", "01", "1001", "1001", "00"].concat();
    let last = [mean, "00"].concat();

    let expected = decoded(&set, &decode_bits(&[&ended, &right, &last]));
    // Of the means 2, 4 and 6 times 8 / 8; the last block has no other coefficient.
    assert_eq!(expected[16..24], [134; 8]);
    assert_ne!(expected[..8], [130; 8]);
    let zeros = other(
        "a block ends with the code for 16 zeros (ZRL), where T.81 has that for its end (EOB)",
    );
    for blocks in [
        [&first, &second, &last],
        [&first, &right, &last],
        [&ended, &second, &last],
    ] {
        let (data, _, found) = decode(&set, &decode_bits(&blocks.map(String::as_str))).unwrap();
        assert_eq!((data, found), (expected.clone(), vec![zeros.clone()]));
    }
    // As the very last code of the scan.
    let same = decoded(&set, &decode_bits(&[&right, &last, &ended]));
    let (data, _, found) = decode(&set, &decode_bits(&[&right, &last, &first])).unwrap();
    assert_eq!((data, found), (same, vec![zeros]));

    // One coefficient further, one of the 16 is past the block: a 1 at the 16th place.
    let past = [mean, "1011", "01", "01", "01"].concat();
    let expected = JpegError::InvalidCoefficient {
        offset: offset(start + 1),
    };
    assert_eq!(
        malformed(&set, &decode_bits(&[&past, &last, &last])),
        expected
    );
}

/// A code that would complete the block, but is cut, does not.
// Covers: REQ-CODEC-0006
#[test]
fn sixteen_zeros_that_are_cut_off_do_not_complete_a_block() {
    let set = image(1, (8, 8), 8, 8);
    let mut quantization = vec![0];
    quantization.extend([8; 64]);
    let headers = [
        segment(0xDB, &quantization),
        // DC: 0 for the category 2.
        dht(0x00, &[(1, 2)]),
        // AC: 10 for 14 zeros and a 1, and 11 with 14 times 0 for 16 zeros.
        dht(0x10, &[(1, 0), (2, 0xE1), (16, 0xF0)]),
        segment(0xC0, &[8, 0, 8, 0, 8, 1, 1, 0x11, 0]),
        segment(0xDA, &[1, 1, 0, 0, 63, 0]),
    ]
    .concat();
    let block = ["010", "101", &"1100000000000000".repeat(3)].concat();
    let bits: Vec<bool> = block.chars().map(|bit| bit == '1').collect();
    let whole = stream(&[&headers, &entropy_coded(&bits)]);
    assert!(decode(&set, &whole).is_ok());

    // Without EOI and the last byte, which has 6 of the 16 bits of the last code.
    let cut = &whole[..whole.len() - 3];
    let (error, _) = error(decode(&set, cut));
    assert!(matches!(error, JpegError::TooShort { .. }), "{error}");
    let (data, _, found) = decode_filled(&set, cut).unwrap();
    assert_eq!(
        (data, found),
        (vec![0; 64], vec![Contradiction::Missing { len: 64 }])
    );
}

// Covers: REQ-CODEC-0006
#[test]
fn what_does_not_follow_t_81_but_is_clear_is_read_and_reported() {
    let encoder = dct::image(8, (9, 9), &[(1, 1)]);
    let set = image_of(&encoder);
    let right = encoder.encode();
    let expected = decoded(&set, &right);
    let of = |stream: &[u8]| {
        let (data, _, found) = decode(&set, stream).unwrap();
        assert_eq!(data, expected);
        found
    };
    let parameters = DctEncoder {
        parameters: [1, 5, 0x21],
        ..encoder.clone()
    };
    let text = "the parameters Ss, Se, Ah and Al of a sequential DCT scan are 1, 5, 2 and 1, not 0, \
                63, 0 and 0";
    assert_eq!(of(&parameters.encode()), [other(text)]);

    let (before, end) = right.split_at(right.len() - 2);
    assert_eq!(of(before), [other(NO_END)]);
    let surplus = of(&[before, &[0x12, 0xFF, 0x00], end, &[0, 0]].concat());
    assert_eq!(surplus, [Contradiction::Surplus { len: 4 }]);
    let surplus = of(&[before, &[0xFF, 0xD0, 0x12, 0xFF, 0xD1], end].concat());
    assert_eq!(surplus, [Contradiction::Surplus { len: 5 }]);
}

/// The number of lines after the first scan, also where the frame header has another one.
// Covers: REQ-CODEC-0006
#[test]
fn the_number_of_lines_can_follow_the_first_scan() {
    let encoder = DctEncoder {
        lines_after_scan: true,
        scans: vec![vec![0], vec![1, 2]],
        ..dct::image(8, (17, 19), &SUBSAMPLED)
    };
    let set = image_of(&encoder);
    let stream = encoder.encode();
    assert_frame(&decoded(&set, &stream), 1, &encoder);
    let mut both = stream.clone();
    let frame = find(&stream, 0xC0);
    both[frame + 6] = 24;
    let expected = JpegError::LinesRedefined {
        lines: 24,
        redefined: 19,
        offset: offset(find(&stream, 0xDC)),
    };
    let mut set = set.clone();
    set.set_u16s(tags::ROWS, &[24]).unwrap();
    // 19 and 24 lines have the same blocks.
    assert_eq!(error(decode(&set, &both)), (expected, false));
}

// Covers: REQ-CODEC-0006
#[test]
fn the_order_of_the_coefficients_is_that_of_figure_a_6() {
    // Its first and last ones, and the turn at the lower left.
    let order = zigzag();
    assert_eq!(order[..10], [0, 1, 8, 16, 9, 2, 3, 10, 17, 24]);
    assert_eq!(order[28..36], [7, 14, 21, 28, 35, 42, 49, 56]);
    assert_eq!(order[56..], [53, 60, 61, 54, 47, 55, 62, 63]);
}
