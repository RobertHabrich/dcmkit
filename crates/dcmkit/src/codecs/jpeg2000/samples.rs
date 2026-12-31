//! From wavelet coefficients to the samples of the frame: the quantization (T.800 Annex E), the multiple
//! component transformations and the level shift (T.800 Annex G), and the cells of the frame.

use crate::codecs::jpeg2000::block::Coefficients;
use crate::codecs::jpeg2000::structure::Area;
use crate::codecs::jpeg2000::wavelet::Number;

/// A number that the coefficients and the samples of a component are, by its wavelet transformation.
pub(super) trait Sample: Number {
    /// The coefficient with this magnitude and sign, as a code block has them, in steps of twice `half`.
    fn narrow(word: u32, half: f32) -> Self;

    /// The same of one with many bit planes. None if it is beyond what a coefficient can be.
    fn wide(word: u64, half: f32) -> Option<Self>;

    /// Undoes the multiple component transformation of a pixel.
    fn untransform(pixel: [Self; 3]) -> [Self; 3];

    /// The whole number that is nearest, within a range below 2 to the power of 22.
    fn whole(self, least: i32, most: i32) -> i32;
}

impl Sample for i32 {
    /// The bit below the last bit plane goes: a coefficient that is all there is exact.
    #[inline]
    fn narrow(word: u32, _: f32) -> Self {
        let magnitude = (word << 1 >> 2).cast_signed();
        let sign = word.cast_signed() >> 31;
        (magnitude ^ sign) - sign
    }

    #[inline]
    fn wide(word: u64, _: f32) -> Option<Self> {
        let magnitude = Self::try_from(word << 1 >> 2).ok()?;
        Some(if word >> 63 == 0 {
            magnitude
        } else {
            -magnitude
        })
    }

    /// T.800 Equations G-6 to G-8. The numbers wrap around in a codestream that is damaged only.
    #[inline]
    fn untransform([luma, blue, red]: [Self; 3]) -> [Self; 3] {
        let green = luma.wrapping_sub(blue.wrapping_add(red) >> 2);
        [red.wrapping_add(green), green, blue.wrapping_add(green)]
    }

    #[inline]
    fn whole(self, least: i32, most: i32) -> i32 {
        self.max(least).min(most)
    }
}

impl Sample for f32 {
    #[inline]
    fn narrow(word: u32, half: f32) -> Self {
        #[expect(clippy::cast_precision_loss, reason = "far finer than a sample")]
        let magnitude = (word & !(1 << 31)).cast_signed() as Self * half;
        // The sign bit has the same place.
        Self::from_bits(magnitude.to_bits() | word & 1 << 31)
    }

    #[inline]
    fn wide(word: u64, half: f32) -> Option<Self> {
        #[expect(clippy::cast_precision_loss, reason = "far finer than a sample")]
        let magnitude = (word << 1 >> 1) as Self * half;
        Some(if word >> 63 == 0 {
            magnitude
        } else {
            -magnitude
        })
    }

    /// T.800 Equations G-12 to G-14.
    #[inline]
    fn untransform([luma, blue, red]: [Self; 3]) -> [Self; 3] {
        [
            luma + 1.402 * red,
            luma - 0.344_13 * blue - 0.714_14 * red,
            luma + 1.772 * blue,
        ]
    }

    #[inline]
    fn whole(self, least: i32, most: i32) -> i32 {
        /// So large that a sum with it has no bits for a fraction, and is rounded.
        const WHOLE: f32 = 12_582_912.0;
        #[expect(clippy::cast_precision_loss, reason = "of at most 22 bits")]
        let (least, most) = (least as Self, most as Self);
        // In this order, a sample that is not a number is the least.
        let sum = self.max(least).min(most) + WHOLE;
        sum.to_bits().cast_signed() - WHOLE.to_bits().cast_signed()
    }
}

/// Puts the coefficients of a code block of `width` columns into their places, the first of which is the
/// first of `to`, whose rows are of `stride`. None if one is beyond what it can be.
pub(super) fn store<T: Sample>(
    coefficients: Coefficients<'_>,
    [width, height]: [usize; 2],
    half: f32,
    to: &mut [T],
    stride: usize,
) -> Option<()> {
    // The rows of each stripe that are in the block: the last one can have fewer than four.
    let rows = (0..height).step_by(4).map(|first| 4.min(height - first));
    let stripes = rows.zip(to.chunks_mut(4 * stride));
    match coefficients {
        Coefficients::Narrow(words) => {
            for (words, (rows, to)) in words.chunks_exact(4 * width).zip(stripes) {
                for (row, to) in to.chunks_mut(stride).take(rows).enumerate() {
                    for (to, column) in to[..width].iter_mut().zip(words.as_chunks::<4>().0) {
                        *to = T::narrow(column[row], half);
                    }
                }
            }
        }
        Coefficients::Wide(words) => {
            for (words, (rows, to)) in words.chunks_exact(4 * width).zip(stripes) {
                for (row, to) in to.chunks_mut(stride).take(rows).enumerate() {
                    for (to, column) in to[..width].iter_mut().zip(words.as_chunks::<4>().0) {
                        *to = T::wide(column[row], half)?;
                    }
                }
            }
        }
    }
    Some(())
}

/// Undoes the multiple component transformation of the first three components.
pub(super) fn untransform<T: Sample>(planes: &mut [Vec<T>]) {
    let [first, second, third] = planes else {
        return;
    };
    for ((first, second), third) in first.iter_mut().zip(second).zip(third) {
        [*first, *second, *third] = T::untransform([*first, *second, *third]);
    }
}

/// Does the reversible multiple component transformation of red, green and blue, level-shifted (T.800
/// Equations G-3 to G-5), the way back from [`untransform`].
pub(super) fn transform([red, green, blue]: [&mut [i32]; 3]) {
    for ((first, second), third) in red.iter_mut().zip(green).zip(blue) {
        let (red, green, blue) = (*first, *second, *third);
        // Of samples of 16 bits, so that none overflows.
        [*first, *second, *third] = [(red + 2 * green + blue) >> 2, blue - green, red - green];
    }
}

/// The frame, color by pixel, and how its samples are.
pub(super) struct Frame<'f> {
    pub(super) data: &'f mut [u8],
    /// Its columns.
    pub(super) width: usize,
    /// Its samples for each pixel.
    pub(super) components: usize,
    /// The bits of a cell.
    pub(super) allocated: u16,
    /// The bits of a sample, at most 16, and whether it can be negative.
    pub(super) precision: u8,
    pub(super) signed: bool,
}

impl Frame<'_> {
    /// Puts the samples of a component of a tile into their cells, little-endian: `area` is where the tile
    /// is in the frame. A sample beyond its precision is the least or the greatest it can be. One that does
    /// not fit its cell loses its top bits, and a signed one has its sign in all bits above it.
    pub(super) fn put<T: Sample>(&mut self, component: usize, area: &Area, samples: &[T]) {
        let [width, height] = area.sides();
        if width == 0 || height == 0 {
            return;
        }
        let [columns, rows] = area
            .0
            .map(|[start, _]| usize::try_from(start).unwrap_or(usize::MAX));
        let middle = 1 << (self.precision.clamp(1, 16) - 1);
        // An unsigned sample was coded with that much less (T.800 §G.1.2).
        let shift = if self.signed { 0 } else { middle };
        let of = |sample: &T| sample.whole(-middle, middle - 1) + shift;
        for (row, samples) in samples.chunks_exact(width).take(height).enumerate() {
            let first = ((rows + row) * self.width + columns) * self.components + component;
            if self.allocated == 1 {
                for (pixel, sample) in samples.iter().enumerate() {
                    let bit = first + pixel * self.components;
                    if let Some(byte) = self.data.get_mut(bit / 8) {
                        *byte |= u8::from(of(sample) & 1 != 0) << (bit % 8);
                    }
                }
                continue;
            }
            let cell = usize::from(self.allocated / 8);
            let step = cell * self.components;
            let to = self.data.get_mut(first * cell..).unwrap_or_default();
            match (cell, step) {
                (1, 1) => {
                    for (to, sample) in to.iter_mut().zip(samples) {
                        [*to, ..] = of(sample).to_le_bytes();
                    }
                }
                (1, 3) => {
                    for (to, sample) in to.chunks_mut(3).zip(samples) {
                        [to[0], ..] = of(sample).to_le_bytes();
                    }
                }
                (2, 2) => {
                    for (to, sample) in to.as_chunks_mut::<2>().0.iter_mut().zip(samples) {
                        [to[0], to[1], ..] = of(sample).to_le_bytes();
                    }
                }
                _ => {
                    for (to, sample) in to.chunks_mut(step).zip(samples) {
                        let sample = of(sample);
                        let above = if sample < 0 { 0xFF } else { 0 };
                        let bytes = sample.to_le_bytes().into_iter();
                        let bytes = bytes.chain(std::iter::repeat(above));
                        for (to, byte) in to[..cell].iter_mut().zip(bytes) {
                            *to = byte;
                        }
                    }
                }
            }
        }
    }
}
