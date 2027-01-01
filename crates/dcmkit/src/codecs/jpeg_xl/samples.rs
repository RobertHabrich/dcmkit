//! From what `jxl` gives to the samples of the frame: whole numbers, signed or not, in cells.

use crate::codecs::JpegXlError;
use crate::codecs::jpeg_xl::engine::Samples;

/// How far from a whole number a sample may be that is one, by the rounding of `f32`: a sample of 16 bits
/// divided by the greatest one, and multiplied by it, is at most a third of this off.
const ROUNDING: f32 = 1.0 / 64.0;

/// What the samples of an image are, by the precision of its codestream and by what the data set says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Meaning {
    /// Whether the samples of the frame are signed.
    pub(super) signed: bool,
    /// Whether the codestream says otherwise than Pixel Representation (0028,0103).
    pub(super) contradicts: bool,
    /// The least and the greatest number that a sample is made to be.
    least: i32,
    most: i32,
    /// Whether the numbers are unsigned ones with the bits of the signed samples.
    wraps: bool,
    /// The greatest sample, if there are others far above it, which are set to it.
    cut: Option<i32>,
}

impl Meaning {
    /// What is to be said of samples that are cut, if there are such.
    pub(super) fn cut(&self) -> Option<String> {
        let most = self.cut?;
        Some(format!(
            "the codestream has samples far above {most}, which were set to {most}"
        ))
    }
}

/// What is known of a loss before the samples are looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Loss {
    /// The codestream or its container shows one.
    Shown,
    /// Only the transfer syntax says that the image was made from a JPEG file.
    OfJpeg,
    Unknown,
}

/// The range of the samples, as whole numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Range {
    least: i32,
    most: i32,
    /// Whether all are whole numbers.
    whole: bool,
}

impl Samples {
    fn range(&self, precision: u32) -> Range {
        match self {
            Self::Unsigned(samples) => Range {
                least: samples.iter().copied().min().unwrap_or(0).into(),
                most: samples.iter().copied().max().unwrap_or(0).into(),
                whole: false,
            },
            Self::Relative(samples) => {
                let unit = unit(precision);
                let mut range = Range {
                    least: i32::MAX,
                    most: i32::MIN,
                    whole: true,
                };
                for sample in samples {
                    let sample = sample * unit;
                    let nearest = rounded(sample);
                    range.least = range.least.min(nearest);
                    range.most = range.most.max(nearest);
                    #[expect(clippy::cast_precision_loss, reason = "of a whole `f32`")]
                    let off = (sample - nearest as f32).abs();
                    // Nor is what is not a number.
                    range.whole &= off <= ROUNDING;
                }
                range
            }
        }
    }

    /// What the samples are, for a data set that declares them as signed or not.
    pub(super) fn meaning(
        &self,
        precision: u32,
        declared_signed: bool,
        is_gray: bool,
        loss: Loss,
    ) -> Result<Meaning, JpegXlError> {
        let range = self.range(precision);
        let greatest = (1_i32 << precision) - 1;
        let greatest_signed = greatest >> 1;
        let least_signed = -greatest_signed - 1;
        let unsigned = Meaning {
            signed: false,
            contradicts: false,
            least: 0,
            most: greatest,
            wraps: false,
            cut: None,
        };
        let signed = Meaning {
            signed: true,
            contradicts: false,
            least: least_signed,
            most: greatest_signed,
            wraps: false,
            cut: None,
        };
        let wrapped = Meaning {
            signed: true,
            contradicts: true,
            least: 0,
            most: greatest,
            wraps: true,
            cut: None,
        };
        if loss == Loss::Shown || !range.whole {
            // A loss takes samples of an unsigned image below 0, and dark ones are not signed by that.
            return Ok(if declared_signed {
                lossy_signed(range, signed, wrapped)
            } else {
                unsigned
            });
        }
        // An even image comes from JPEG in whole numbers, which its rounding takes past the range too.
        let rounding = (greatest + 1) / 16;
        if loss == Loss::OfJpeg
            && !declared_signed
            && range.least >= -rounding
            && range.most <= greatest + rounding
        {
            return Ok(unsigned);
        }
        let fits = |meaning: Meaning| range.least >= meaning.least && range.most <= meaning.most;
        let error = JpegXlError::SampleRange {
            least: range.least.into(),
            most: range.most.into(),
            precision,
        };
        match (range.least < 0, declared_signed) {
            (true, _) if !is_gray || !fits(signed) => Err(error),
            (true, _) => Ok(Meaning {
                contradicts: !declared_signed,
                ..signed
            }),
            (false, true) if fits(signed) => Ok(signed),
            (false, true) if fits(wrapped) => Ok(wrapped),
            (false, false) if fits(unsigned) => Ok(unsigned),
            (false, _) => Err(error),
        }
    }

    /// Puts the samples into `cells`, little-endian, of `allocated` bits, 1 or whole bytes, which are 0.
    /// A signed sample fills its cell with its sign.
    pub(super) fn store(&self, precision: u32, meaning: Meaning, allocated: u16, cells: &mut [u8]) {
        match self {
            Self::Unsigned(samples) => {
                let samples = samples.iter().map(|sample| i32::from(*sample));
                store(samples, precision, meaning, allocated, cells);
            }
            Self::Relative(samples) => {
                let unit = unit(precision);
                let samples = samples.iter().map(|sample| rounded(sample * unit));
                store(samples, precision, meaning, allocated, cells);
            }
        }
    }
}

/// What the samples of a data set that declares them as signed are where there can be a loss, which carries
/// some past their range.
fn lossy_signed(range: Range, signed: Meaning, wrapped: Meaning) -> Meaning {
    let count = wrapped.most + 1;
    // Signed samples by their bits are at both ends of the unsigned range, where a loss takes them a little
    // below 0. No loss takes one from the signed range to the last quarter of the unsigned one.
    let at_the_end = i64::from(range.most) * 4 > i64::from(wrapped.most) * 3;
    if at_the_end && range.least >= -(count / 8).max(1) {
        return wrapped;
    }
    let is_cut = range.most > signed.most + (count / 64).max(1);
    Meaning {
        cut: is_cut.then_some(signed.most),
        ..signed
    }
}

/// The greatest unsigned sample.
#[expect(clippy::cast_precision_loss, reason = "at most 16 bits")]
fn unit(precision: u32) -> f32 {
    ((1_u32 << precision) - 1) as f32
}

/// The nearest whole number, 0 for what is not a number.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a number that does not fit is the last that does"
)]
fn rounded(sample: f32) -> i32 {
    sample.round() as i32
}

fn store(
    samples: impl Iterator<Item = i32>,
    precision: u32,
    meaning: Meaning,
    allocated: u16,
    cells: &mut [u8],
) {
    let sign = i32::from(meaning.wraps) << (precision - 1);
    let samples = samples.map(|sample| {
        let sample = sample.clamp(meaning.least, meaning.most);
        // The bit of the sign counts negative: with it, the number is 2 to the power of the precision less.
        sample - ((sample & sign) << 1)
    });
    match allocated {
        1 => {
            for (at, sample) in samples.enumerate() {
                if let Some(cell) = cells.get_mut(at / 8) {
                    *cell |= u8::from(sample & 1 != 0) << (at % 8);
                }
            }
        }
        8 => {
            for (cell, sample) in cells.iter_mut().zip(samples) {
                [*cell, ..] = sample.to_le_bytes();
            }
        }
        _ => {
            let size = usize::from(allocated / 8).max(1);
            for (cell, sample) in cells.chunks_exact_mut(size).zip(samples) {
                cell.fill(if sample < 0 { 0xFF } else { 0 });
                for (to, byte) in cell.iter_mut().zip(sample.to_le_bytes()) {
                    *to = byte;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Loss, Meaning, Samples};
    use crate::codecs::JpegXlError;

    fn relative(samples: &[f32], precision: u32) -> Samples {
        let unit = super::unit(precision);
        Samples::Relative(samples.iter().map(|sample| sample / unit).collect())
    }

    fn stored(samples: &Samples, precision: u32, meaning: Meaning) -> Vec<i16> {
        let Samples::Relative(all) = samples else {
            panic!("not these");
        };
        let mut cells = vec![0; all.len() * 2];
        samples.store(precision, meaning, 16, &mut cells);
        let cells = cells.as_chunks::<2>().0;
        cells.iter().map(|cell| i16::from_le_bytes(*cell)).collect()
    }

    // Covers: REQ-CODEC-0009
    #[test]
    fn what_is_not_whole_is_cut_to_the_range() {
        let samples = relative(&[-3.4, 0.4, 254.6, 259.0], 8);
        let meaning = samples.meaning(8, false, true, Loss::Unknown).unwrap();
        assert!(!meaning.signed && !meaning.contradicts);
        assert_eq!(stored(&samples, 8, meaning), [0, 0, 255, 255]);

        let samples = relative(&[-130.2, -1.0, 0.0, 129.0], 8);
        let meaning = samples.meaning(8, true, true, Loss::Unknown).unwrap();
        assert!(meaning.signed && !meaning.contradicts);
        assert_eq!(stored(&samples, 8, meaning), [-128, -1, 0, 127]);

        // Signed samples by their bits, one of them a little below 0.
        let samples = relative(&[-1.2, 127.0, 128.0, 255.0, 256.3], 8);
        let meaning = samples.meaning(8, true, true, Loss::Unknown).unwrap();
        assert!(meaning.signed && meaning.contradicts);
        assert_eq!(stored(&samples, 8, meaning), [0, 127, -128, -1, -1]);
    }

    /// Whole numbers too, where the loss is known.
    // Covers: REQ-CODEC-0009
    #[test]
    fn a_known_loss_cuts_whole_numbers_too() {
        let samples = relative(&[-1.0, 256.0], 8);
        let meaning = samples.meaning(8, false, false, Loss::Shown).unwrap();
        assert_eq!(stored(&samples, 8, meaning), [0, 255]);
        let expected = JpegXlError::SampleRange {
            least: -1,
            most: 256,
            precision: 8,
        };
        for signed in [false, true] {
            let error = samples.meaning(8, signed, true, Loss::Unknown).unwrap_err();
            assert_eq!(error, expected);
        }
    }

    /// As they are, or by their bits where one is above 3071.25. What is lost by that is told.
    // Covers: REQ-CODEC-0009
    #[test]
    fn lossy_signed_samples_are_taken_by_the_greatest() {
        let above = "the codestream has samples far above 2047, which were set to 2047";
        for (samples, expected, by_bits, is_told) in [
            (&[0.0, 2111.0][..], &[0, 2047][..], false, false),
            (&[-9.0, 2112.0], &[-9, 2047], false, true),
            (&[-9.0, 3071.0], &[-9, 2047], false, true),
            (&[-9.0, 2047.0, 3072.0], &[0, 2047, -1024], true, false),
            (&[-512.0, 3072.0], &[0, -1024], true, false),
            (&[-513.0, 3072.0], &[-513, 2047], false, true),
        ] {
            let samples = relative(samples, 12);
            for is_gray in [false, true] {
                let meaning = samples.meaning(12, true, is_gray, Loss::Shown).unwrap();
                assert!(meaning.signed);
                assert_eq!(meaning.contradicts, by_bits, "{expected:?}");
                assert_eq!(meaning.cut().as_deref(), is_told.then_some(above));
                assert_eq!(stored(&samples, 12, meaning), expected);
            }
        }
    }

    /// However far below 0 the loss takes them.
    // Covers: REQ-CODEC-0009
    #[test]
    fn lossy_unsigned_samples_stay_unsigned() {
        let samples = relative(&[-1000.0, 9.0, 4200.0], 12);
        for is_gray in [false, true] {
            let meaning = samples.meaning(12, false, is_gray, Loss::Shown).unwrap();
            assert!(!meaning.signed && !meaning.contradicts);
            assert_eq!(meaning.cut(), None);
            assert_eq!(stored(&samples, 12, meaning), [0, 9, 4095]);
        }
    }

    /// By a 16th of the range and no more, and only for unsigned samples, as JPEG has no others.
    // Covers: REQ-CODEC-0009
    #[test]
    fn whole_samples_of_jpeg_are_cut_by_its_rounding() {
        let meaning = |samples: &[f32], signed, is_gray, loss| {
            relative(samples, 8).meaning(8, signed, is_gray, loss)
        };
        for is_gray in [false, true] {
            let samples = [-16.0, 271.0];
            let unsigned = meaning(&samples, false, is_gray, Loss::OfJpeg).unwrap();
            assert!(!unsigned.signed && unsigned.cut().is_none());
            assert_eq!(stored(&relative(&samples, 8), 8, unsigned), [0, 255]);
            for (samples, signed, loss) in [
                (samples, false, Loss::Unknown),
                (samples, true, Loss::OfJpeg),
                ([-17.0, 200.0], false, Loss::OfJpeg),
                ([0.0, 272.0], false, Loss::OfJpeg),
            ] {
                let error = meaning(&samples, signed, is_gray, loss).unwrap_err();
                assert!(matches!(error, JpegXlError::SampleRange { .. }), "{error}");
            }
        }
        let signed = meaning(&[-17.0, 100.0], false, true, Loss::OfJpeg).unwrap();
        assert!(signed.signed && signed.contradicts);
    }

    /// Where a step is a large part of the range: one past it is still cut, and the last one by its bits.
    // Covers: REQ-CODEC-0009
    #[test]
    fn signed_samples_of_few_bits_are_told_apart() {
        for (precision, most, by_bits) in [
            (1, 0.0, false),
            (1, 1.0, true),
            (2, 2.0, false),
            (2, 3.0, true),
            (3, 5.0, false),
            (3, 6.0, true),
            (4, 11.0, false),
            (4, 12.0, true),
        ] {
            let samples = relative(&[-1.0, 0.0, most], precision);
            let meaning = samples.meaning(precision, true, true, Loss::Shown).unwrap();
            assert_eq!(meaning.contradicts, by_bits, "{precision} {most}");
            #[expect(clippy::cast_possible_truncation, reason = "a small whole number")]
            let most = most as i16;
            let expected = if by_bits {
                [0, 0, most - (1 << precision)]
            } else {
                [-1, 0, most.min((1 << (precision - 1)) - 1)]
            };
            assert_eq!(
                stored(&samples, precision, meaning),
                expected,
                "{precision}"
            );
        }
    }

    // Covers: REQ-CODEC-0009
    #[test]
    fn what_is_no_number_is_0() {
        let samples = Samples::Relative(vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1.0]);
        let meaning = samples.meaning(12, false, true, Loss::Unknown).unwrap();
        assert_eq!(stored(&samples, 12, meaning), [0, 4095, 0, 4095]);
    }

    // Covers: REQ-CODEC-0009
    #[test]
    fn a_cell_of_any_size_is_filled() {
        let samples = relative(&[-2.0, 1.0], 8);
        let meaning = samples.meaning(8, true, true, Loss::Unknown).unwrap();
        for (allocated, expected) in [
            (8, vec![0xFE, 1]),
            (24, vec![0xFE, 0xFF, 0xFF, 1, 0, 0]),
            (64, [(-2_i64).to_le_bytes(), 1_i64.to_le_bytes()].concat()),
        ] {
            let mut cells = vec![0; expected.len()];
            samples.store(8, meaning, allocated, &mut cells);
            assert_eq!(cells, expected, "{allocated}");
        }
    }
}
