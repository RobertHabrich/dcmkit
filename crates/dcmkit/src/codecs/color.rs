//! The conversion of a color frame to RGB (PS3.3 §C.7.6.3.1.2).

use std::borrow::Cow;

use crate::codecs::{
    ColorError, FrameSamples, PhotometricInterpretation, PixelDescription, PlanarConfiguration,
    SampleError, SampleType, SampleValues,
};

/// `frame`, the bytes of a native color frame as `description` says, in RGB, and the description that
/// holds for it. The frame can be from anywhere: one that [`ImageFrames`] gives, decoded or native, or
/// your own.
///
/// - `RGB` comes back as it is, borrowed, with its description.
/// - `YBR_FULL` and `YBR_FULL_422` are converted. The result is always color-by-pixel, Planar
///   Configuration (0028,0006) 0, in cells as they were: Bits Allocated (0028,0100), Bits Stored
///   (0028,0101) and High Bit (0028,0102) stay. The bits of a cell that hold no sample are 0.
///
/// Of `YBR_FULL_422`, both pixels get the CB and the CR they share, as
/// [`FrameSamples`](FrameSamples#shared-chrominance) gives them. A [`JpegDecoder`] never returns it:
/// it has interpolated the chrominance already. Nor does a
/// [`JpegLsDecoder`](crate::codecs::JpegLsDecoder), whose pixels share no samples.
///
/// # The conversion
/// PS3.3 §C.7.6.3.1.2 gives the equations from RGB to YCbCr, for 8 bits. This is their exact inverse,
/// rounded to the nearest integer and limited to the range of the samples:
/// ```text
/// R = Y - 0.0000368 (CB - half) + 1.4019876 (CR - half)
/// G = Y - 0.3441133 (CB - half) - 0.7141038 (CR - half)
/// B = Y + 1.7719781 (CB - half) - 0.0001346 (CR - half)
/// ```
/// with 128 as `half`, the value without color, and for another number of Bits Stored 2 to the power
/// of one less than that. JFIF has these factors without the rounding in the equations of PS3.3:
/// 1.402, 0.344136, 0.714136 and 1.772, and 0 for the other two. For 8 bits, that makes a difference
/// in fewer than 1 of 100 pixels, of 1.
///
/// Only integers are used, so the result is the same on every platform.
///
/// # Errors
/// - [`ColorError::Samples`] if `frame` is not one of this description, or cannot be read, as
///   [`FrameSamples::of`] has it: such as with the wrong length, also of an RGB one, or
///   `YBR_FULL_422` with Planar Configuration 1;
/// - [`ColorError::PhotometricInterpretation`] for any other Photometric Interpretation (0028,0004);
/// - [`ColorError::Cell`] for `YBR_FULL` and `YBR_FULL_422` with samples that are not unsigned
///   integers of up to 16 bits in cells of whole bytes.
///
/// # Examples
/// Two pixels, black and red. What a frame gives as `data` and `description`, this takes:
/// ```
/// use dcmkit::codecs::{PhotometricInterpretation, PixelDescription, to_rgb};
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::Dataset;
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[3])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "YBR_FULL")?;
/// image.set_u16s(tags::PLANAR_CONFIGURATION, &[0])?;
/// image.set_u16s(tags::ROWS, &[1])?;
/// image.set_u16s(tags::COLUMNS, &[2])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// image.set_u16s(tags::BITS_STORED, &[8])?;
/// image.set_u16s(tags::HIGH_BIT, &[7])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let description = PixelDescription::of(&image)?;
///
/// let (rgb, description) = to_rgb(&[0, 128, 128, 76, 85, 255], &description)?;
/// assert_eq!(*rgb, [0, 0, 0, 254, 0, 0]);
/// assert_eq!(*description.photometric_interpretation(), PhotometricInterpretation::Rgb);
///
/// // Once more: it is RGB already.
/// let (same, _) = to_rgb(&rgb, &description)?;
/// assert_eq!(same, rgb);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// [`ImageFrames`]: crate::codecs::ImageFrames
/// [`JpegDecoder`]: crate::codecs::JpegDecoder
pub fn to_rgb<'f>(
    frame: &'f [u8],
    description: &PixelDescription,
) -> Result<(Cow<'f, [u8]>, PixelDescription), ColorError> {
    use PhotometricInterpretation::{Rgb, YbrFull, YbrFull422};
    let interpretation = description.photometric_interpretation();
    if !matches!(interpretation, Rgb | YbrFull | YbrFull422) {
        return Err(ColorError::PhotometricInterpretation {
            photometric_interpretation: interpretation.clone(),
        });
    }
    let samples = FrameSamples::of(frame, description)?;
    if *interpretation == Rgb {
        return Ok((Cow::Borrowed(frame), description.clone()));
    }

    let not_these = ColorError::Cell {
        sample_type: description.sample_type(),
        bits_allocated: description.bits_allocated(),
        bits_stored: description.bits_stored(),
    };
    let whole_bytes = description.bits_allocated() >= 8;
    if description.sample_type() != SampleType::Unsigned || !whole_bytes {
        return Err(not_these);
    }
    let rgb = description
        .clone()
        .with_samples(3, Rgb, Some(PlanarConfiguration::ColorByPixel))
        .map_err(SampleError::from)?;
    let cells = Cells {
        size: usize::from(description.bits_allocated() / 8),
        // Not negative, as Bits Stored end at High Bit.
        shift: description.high_bit() + 1 - description.bits_stored(),
        half: 1 << (description.bits_stored() - 1).min(62),
    };
    let data = match samples.values(PlanarConfiguration::ColorByPixel) {
        SampleValues::U8(samples) => cells.converted(&samples)?,
        SampleValues::U16(samples) => cells.converted(&samples)?,
        _ => return Err(not_these),
    };
    Ok((Cow::Owned(data), rgb))
}

/// How the samples of the result are stored.
#[derive(Clone, Copy)]
struct Cells {
    /// The bytes of a cell, not 0.
    size: usize,
    /// The bits of a cell below the sample.
    shift: u16,
    /// Half of the numbers a sample can be.
    half: i64,
}

impl Cells {
    /// The pixels of the samples Y, CB and CR in turn.
    fn converted<T: Copy + Into<i64>>(self, samples: &[T]) -> Result<Vec<u8>, SampleError> {
        let most = isize::MAX.unsigned_abs();
        let len = samples.len().checked_mul(self.size);
        // More than the bytes of the frame only where chrominance was shared.
        let len = len
            .filter(|len| *len <= most)
            .ok_or(SampleError::TooLarge {
                samples: samples.len() as u64,
                sample_size: self.size,
            })?;
        let mut data = vec![0; len];
        let pixels = samples.as_chunks::<3>().0.iter();
        let pixels = pixels.map(|pixel| pixel_of(pixel.map(Into::into), self.half));
        if (self.size, self.shift) == (1, 0) {
            for (to, pixel) in data.as_chunks_mut::<3>().0.iter_mut().zip(pixels) {
                *to = pixel.map(|sample| {
                    let [sample, ..] = sample.to_le_bytes();
                    sample
                });
            }
            return Ok(data);
        }
        for (to, sample) in data.chunks_exact_mut(self.size).zip(pixels.flatten()) {
            // A sample of up to 16 bits can be anywhere in a cell, which can be of any size.
            let first = usize::from(self.shift / 8);
            let bytes = (u64::from(sample) << (self.shift % 8)).to_le_bytes();
            for (to, byte) in to.iter_mut().skip(first).zip(bytes) {
                *to = byte;
            }
        }
        Ok(data)
    }
}

/// What the factors of the inverse are divided by.
///
/// The matrix of the equations of PS3.3 §C.7.6.3.1.2, times 10000, is
///
/// ```text
///  2990  5870  1140
/// -1687 -3313  5000
///  5000 -4187  -813
/// ```
///
/// Its inverse is made of its cofactors, divided by its determinant. Here both are divided by what
/// they have in common, and the factor of Y is 1 in each line. As this number is odd, no result is in
/// the middle between two integers.
const DIVISOR: i64 = 23_628_469;
/// The factors of CB and CR for red, green and blue, times [`DIVISOR`].
const FACTORS: [[i64; 2]; 3] = [
    [-870, 33_126_820],
    [-8_130_870, -16_873_180],
    [41_869_130, -3_180],
];

/// The equations of PS3.3 §C.7.6.3.1.2 for Y, CB and CR, times 10000: the factors of red, green and
/// blue, without the 128 that is added to CB and CR.
const EQUATIONS: [[i32; 3]; 3] = [
    [2990, 5870, 1140],
    [-1687, -3313, 5000],
    [5000, -4187, -813],
];

/// Y, CB and CR of a pixel of red, green and blue, in 8 bits, by the equations of PS3.3
/// §C.7.6.3.1.2: rounded to the nearest integer, up from the middle, and limited to 255, which the
/// brightest blue and red are 0.5 above.
#[inline]
pub(super) fn ybr_of(rgb: [u8; 3]) -> [u8; 3] {
    let [red, green, blue] = rgb.map(i32::from);
    let [y, cb, cr] = EQUATIONS;
    let rounded = |[of_red, of_green, of_blue]: [i32; 3], half: i32| {
        let exact = of_red * red + of_green * green + of_blue * blue + half * 10_000;
        // From 0.5 on, and to 256.
        let [rounded, ..] = ((exact + 5000).cast_unsigned() / 10_000)
            .min(255)
            .to_le_bytes();
        rounded
    };
    [rounded(y, 0), rounded(cb, 128), rounded(cr, 128)]
}

/// Red, green and blue of a pixel, from 0 to 2 · `half` - 1.
#[inline]
pub(super) fn pixel_of([y, cb, cr]: [i64; 3], half: i64) -> [u16; 3] {
    let (cb, cr) = (cb - half, cr - half);
    FACTORS.map(|[blue, red]| {
        // Of samples of 16 bits, less than 2^42.
        let exact = y * DIVISOR + cb * blue + cr * red;
        // Limited before it is divided, which is faster for a number without a sign.
        let exact = exact.clamp(0, (2 * half - 1) * DIVISOR).cast_unsigned();
        let divisor = DIVISOR.cast_unsigned();
        #[expect(clippy::cast_possible_truncation, reason = "at most 2 · half - 1")]
        let rounded = ((exact + divisor / 2) / divisor) as u16;
        rounded
    })
}

#[cfg(test)]
mod tests {
    use super::{DIVISOR, EQUATIONS, FACTORS, pixel_of, ybr_of};

    // Covers: REQ-CODEC-0006
    #[test]
    fn the_factors_are_the_inverse_of_the_equations() {
        for (at, equation) in EQUATIONS.iter().enumerate() {
            // The product of the two matrices, for Y, CB and CR.
            let equation = equation.map(i64::from);
            let of_y: i64 = equation.iter().sum();
            assert_eq!(of_y, if at == 0 { 10_000 } else { 0 });
            for chrominance in 0..2 {
                let product: i64 = equation
                    .iter()
                    .zip(FACTORS)
                    .map(|(own, factors)| own * factors[chrominance])
                    .sum();
                let expected = if at == chrominance + 1 { 10_000 } else { 0 };
                assert_eq!(product, expected * DIVISOR);
            }
        }
    }

    /// Against the equations as PS3.3 §C.7.6.3.1.2 prints them.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_color_is_converted_by_the_equations() {
        let step = if cfg!(miri) { 51 } else { 5 };
        let numbers = || (0..=255_u8).step_by(step);
        for red in numbers() {
            for (green, blue) in
                numbers().flat_map(|green| numbers().map(move |blue| (green, blue)))
            {
                let [r, g, b] = [red, green, blue].map(f64::from);
                let exact = [
                    0.2990 * r + 0.5870 * g + 0.1140 * b,
                    -0.1687 * r - 0.3313 * g + 0.5000 * b + 128.0,
                    0.5000 * r - 0.4187 * g - 0.0813 * b + 128.0,
                ];
                for (is, exact) in ybr_of([red, green, blue]).into_iter().zip(exact) {
                    let away = (f64::from(is) - exact.min(255.0)).abs();
                    assert!(away < 0.500_001, "{red} {green} {blue}: {is} for {exact}");
                }
            }
        }
        assert_eq!(ybr_of([0, 0, 255]), [29, 255, 107], "255.5 limited");
        assert_eq!(ybr_of([255, 0, 0]), [76, 85, 255]);
        assert_eq!(ybr_of([0, 0, 250])[0], 29, "28.5, and up from the middle");
    }

    /// The nearest integers to what the inverse gives, by the definition of that.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_pixel_is_rounded_to_the_nearest() {
        let step = if cfg!(miri) { 51 } else { 5 };
        for half in [128, 2048, 32768] {
            let numbers = || {
                (0..=255)
                    .step_by(step)
                    .map(|part| part * (2 * half - 1) / 255)
            };
            for y in numbers() {
                for (cb, cr) in numbers().flat_map(|cb| numbers().map(move |cr| (cb, cr))) {
                    for (is, [blue, red]) in pixel_of([y, cb, cr], half).into_iter().zip(FACTORS) {
                        let is = i64::from(is);
                        let exact = y * DIVISOR + (cb - half) * blue + (cr - half) * red;
                        let near = 2 * (exact - is * DIVISOR).abs() < DIVISOR;
                        let below = is == 0 && exact < 0;
                        let above = is == 2 * half - 1 && exact > is * DIVISOR;
                        assert!(near || below || above, "{y} {cb} {cr}");
                    }
                }
            }
        }
    }
}
