//! The coefficients of a code block, encoded bit plane by bit plane (T.800 Annex D).

use crate::codecs::jpeg2000::contexts::{self, INITIAL, RUN, Significance, UNIFORM};
use crate::codecs::jpeg2000::flags::{
    self, AROUND, AROUND_ALL, DECODED, EACH, REFINED, SIGNIFICANT, STRIPE,
};
use crate::codecs::jpeg2000::mq::Contexts;
use crate::codecs::jpeg2000::mq_encoder::ArithmeticEncoder;

/// The sign of a coefficient, beside its magnitude.
const NEGATIVE: u32 = 1 << 31;

/// The encoder of code blocks, with its memory, which each one uses again: the words of [`flags`], one for each
/// column of each stripe, with a column on either side and a stripe above and below; the coefficients, by stripe,
/// and in it by column; and the data.
#[derive(Debug)]
pub(super) struct BlockEncoder {
    flags: Vec<u32>,
    coefficients: Vec<u32>,
    contexts: Contexts,
    data: Vec<u8>,
}

/// An encoded code block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Encoded<'b> {
    /// Its bit planes from the highest one on that is not 0 in all coefficients.
    pub(super) planes: u8,
    /// The data of all their coding passes, in one segment.
    pub(super) data: &'b [u8],
}

impl BlockEncoder {
    pub(super) const fn new() -> Self {
        Self {
            flags: Vec::new(),
            coefficients: Vec::new(),
            contexts: INITIAL,
            data: Vec::new(),
        }
    }

    /// Encodes the code block of this width and height, the first of whose coefficients is the first of `from`,
    /// whose rows are of `stride`. `high` says whether its subband is high-pass, by columns and by rows. None
    /// if all coefficients are 0.
    pub(super) fn encode(
        &mut self,
        from: &[i32],
        stride: usize,
        [width, height]: [usize; 2],
        high: [bool; 2],
    ) -> Option<Encoded<'_>> {
        let stripes = height.div_ceil(STRIPE);
        self.coefficients.clear();
        self.coefficients.resize(width * stripes * STRIPE, 0);
        let mut all = 0;
        let to = self.coefficients.chunks_exact_mut(width * STRIPE);
        for ((stripe, to), from) in to.enumerate().zip(from.chunks(stride * STRIPE)) {
            let rows = STRIPE.min(height - STRIPE * stripe);
            for (row, from) in from.chunks(stride).take(rows).enumerate() {
                for (column, coefficient) in to.as_chunks_mut::<STRIPE>().0.iter_mut().zip(from) {
                    let magnitude = coefficient.unsigned_abs();
                    all |= magnitude;
                    column[row] = magnitude | coefficient.cast_unsigned() & NEGATIVE;
                }
            }
        }
        let planes = u32::BITS - all.leading_zeros();
        let highest = planes.checked_sub(1)?;

        self.flags.clear();
        self.flags.resize((width + 2) * (stripes + 2), 0);
        let mut passes = Passes {
            width,
            height,
            significance: contexts::significance_of(high),
            flags: &mut self.flags,
            coefficients: &self.coefficients,
        };
        let mut encoder = ArithmeticEncoder::new(&mut self.contexts, &mut self.data);
        // The first bit plane has a cleanup pass only (T.800 §D.3).
        encoder = passes.clean_up(highest, encoder);
        for plane in (0..highest).rev() {
            encoder = passes.propagate(plane, encoder);
            encoder = passes.refine(plane, encoder);
            encoder = passes.clean_up(plane, encoder);
        }
        Some(Encoded {
            // At most 32.
            planes: planes.to_le_bytes()[0],
            data: encoder.finish(),
        })
    }
}

/// The coding passes over a code block, in the form that the decoder has them in (`block`). The encoder is
/// passed on, and not borrowed, so that it is in registers in between.
struct Passes<'b> {
    width: usize,
    height: usize,
    significance: &'static Significance,
    flags: &'b mut [u32],
    coefficients: &'b [u32],
}

/// The bit of `plane` of a coefficient.
#[inline]
const fn bit(coefficient: u32, plane: u32) -> bool {
    coefficient >> plane & 1 != 0
}

impl Passes<'_> {
    /// The significance propagation pass (T.800 §D.3.1).
    fn propagate<'e>(
        &mut self,
        plane: u32,
        mut encoder: ArithmeticEncoder<'e>,
    ) -> ArithmeticEncoder<'e> {
        let stride = self.width + 2;
        let stripes = self.coefficients.chunks_exact(STRIPE * self.width);
        for (stripe, coefficients) in stripes.enumerate() {
            let rows = STRIPE.min(self.height - STRIPE * stripe);
            let first = (stripe + 1) * stride + 1;
            for (at, column) in (first..).zip(coefficients.as_chunks::<STRIPE>().0) {
                let mut word = self.flags[at];
                if word & AROUND_ALL == 0 || (word / SIGNIFICANT) & EACH == EACH {
                    continue;
                }
                for (row, coefficient) in column[..rows].iter().enumerate() {
                    let own = word >> (3 * row);
                    if own & SIGNIFICANT != 0 || own & AROUND == 0 {
                        continue;
                    }
                    let context = self.significance[(own & AROUND) as usize];
                    let is_significant = bit(*coefficient, plane);
                    encoder.encode(context.into(), is_significant);
                    if is_significant {
                        let cell = [at, stride, row];
                        appear(self.flags, cell, &mut word, *coefficient, &mut encoder);
                    }
                    word |= DECODED << (3 * row);
                }
                self.flags[at] = word;
            }
        }
        encoder
    }

    /// The magnitude refinement pass (T.800 §D.3.3).
    fn refine<'e>(
        &mut self,
        plane: u32,
        mut encoder: ArithmeticEncoder<'e>,
    ) -> ArithmeticEncoder<'e> {
        let stride = self.width + 2;
        let stripes = self.coefficients.chunks_exact(STRIPE * self.width);
        for (stripe, coefficients) in stripes.enumerate() {
            let first = (stripe + 1) * stride + 1;
            for (at, column) in (first..).zip(coefficients.as_chunks::<STRIPE>().0) {
                let mut word = self.flags[at];
                // Those that the pass before did not encode.
                let due = (word / SIGNIFICANT) & !(word / DECODED) & EACH;
                if due == 0 {
                    continue;
                }
                for (row, coefficient) in column.iter().enumerate() {
                    if due >> (3 * row) & 1 == 0 {
                        continue;
                    }
                    let own = word >> (3 * row);
                    let has_neighbor = own & (AROUND ^ SIGNIFICANT) != 0;
                    let context = contexts::refinement(own & REFINED != 0, has_neighbor);
                    encoder.encode(context, bit(*coefficient, plane));
                    word |= REFINED << (3 * row);
                }
                self.flags[at] = word;
            }
        }
        encoder
    }

    /// The cleanup pass (T.800 §D.3.4).
    fn clean_up<'e>(
        &mut self,
        plane: u32,
        mut encoder: ArithmeticEncoder<'e>,
    ) -> ArithmeticEncoder<'e> {
        let stride = self.width + 2;
        let stripes = self.coefficients.chunks_exact(STRIPE * self.width);
        for (stripe, coefficients) in stripes.enumerate() {
            let rows = STRIPE.min(self.height - STRIPE * stripe);
            let first = (stripe + 1) * stride + 1;
            for (at, column) in (first..).zip(coefficients.as_chunks::<STRIPE>().0) {
                let mut word = self.flags[at];
                let mut row = 0;
                if word & AROUND_ALL == 0 && rows == STRIPE {
                    let found = column.iter().position(|one| bit(*one, plane));
                    encoder.encode(RUN, found.is_some());
                    let Some(found) = found else {
                        continue;
                    };
                    encoder.encode(UNIFORM, found & 2 != 0);
                    encoder.encode(UNIFORM, found & 1 != 0);
                    let cell = [at, stride, found];
                    appear(self.flags, cell, &mut word, column[found], &mut encoder);
                    row = found + 1;
                }
                for (row, coefficient) in (row..).zip(&column[row..rows]) {
                    let own = word >> (3 * row);
                    if own & (SIGNIFICANT | DECODED) != 0 {
                        continue;
                    }
                    let context = self.significance[(own & AROUND) as usize];
                    let is_significant = bit(*coefficient, plane);
                    encoder.encode(context.into(), is_significant);
                    if is_significant {
                        let cell = [at, stride, row];
                        appear(self.flags, cell, &mut word, *coefficient, &mut encoder);
                    }
                }
                self.flags[at] = word & !(DECODED * EACH);
            }
        }
        encoder
    }
}

/// Encodes the sign of a coefficient that is significant from now on (T.800 §D.3.2), and tells its neighbors
/// ([`flags::appear`]).
#[inline]
fn appear(
    flags: &mut [u32],
    cell: [usize; 3],
    word: &mut u32,
    coefficient: u32,
    encoder: &mut ArithmeticEncoder<'_>,
) {
    let is_negative = coefficient & NEGATIVE != 0;
    let (context, flips) = flags::sign(flags, cell, *word);
    encoder.encode(context, is_negative != flips);
    flags::appear(flags, cell, word, u32::MAX, is_negative);
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::codecs::jpeg2000::block::{BlockDecoder, Shape};
    use crate::codecs::jpeg2000::samples::store;

    /// The coefficients that the decoder makes of a code block of `most` bit planes.
    fn decoded(encoded: Encoded<'_>, sides: [usize; 2], high: [bool; 2], most: u8) -> Vec<i32> {
        let [width, height] = sides;
        let shape = Shape {
            width,
            height,
            high,
            modes: 0,
            planes: encoded.planes.into(),
            most,
            region: 0,
        };
        let passes = 3 * u16::from(encoded.planes) - 2;
        let mut decoder = BlockDecoder::default();
        let pieces = std::iter::once((encoded.data, passes));
        let words = decoder.decode(&shape, pieces, &mut vec![]).unwrap();
        let mut coefficients = vec![0; width * height];
        store(words, sides, 0.5, &mut coefficients, width).unwrap();
        coefficients
    }

    /// The first code block of the example of T.800 §J.10, with its data in Table J.22, but for the last byte: the
    /// example ends the segment in another way than T.800 §C.2.9 does.
    // Covers: REQ-CODEC-0008
    #[test]
    fn the_example_of_the_standard_is_encoded() {
        let coefficients = [-26, -22, -30, -32, -19];
        for data in [
            [0x01, 0x8F, 0x0D, 0xC8, 0x75, 0x5D],
            [0x01, 0x8F, 0x0D, 0xC8, 0x75, 0x7F],
        ] {
            let block = Encoded {
                planes: 6,
                data: &data,
            };
            assert_eq!(decoded(block, [1, 5], [false; 2], 9), coefficients);
            let mut encoder = BlockEncoder::new();
            let ours = encoder.encode(&coefficients, 1, [1, 5], [false; 2]);
            if data[5] == 0x7F {
                assert_eq!(ours, Some(block));
            }
        }
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn a_block_of_zeros_has_no_data() {
        let mut encoder = BlockEncoder::new();
        assert_eq!(encoder.encode(&[0; 12], 4, [3, 3], [true, false]), None);
        // The memory is that of the block before.
        let one = [0, 0, 0, 0, 0, 1];
        let block = encoder.encode(&one, 3, [3, 2], [false; 2]).unwrap();
        assert_eq!(block.planes, 1);
        assert_eq!(decoded(block, [3, 2], [false; 2], 1), one);
        assert_eq!(encoder.encode(&[0; 6], 3, [3, 2], [false; 2]), None);
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 2))]

        // Covers: REQ-CODEC-0008
        #[test]
        fn coefficients_come_back_from_their_data(
            (sides, coefficients) in (1_usize..=64, 1_usize..=64).prop_flat_map(|(width, height)| {
                let (width, height) = if cfg!(miri) { (width / 8 + 1, height / 8 + 1) } else { (width, height) };
                // Of few bits, of many, and mostly 0.
                let coefficient = prop_oneof![
                    12 => Just(0),
                    4 => -3_i32..=3,
                    2 => -300_i32..=300,
                    1 => -0xF_FFFF_i32..=0xF_FFFF,
                ];
                let all = prop::collection::vec(coefficient, width * height);
                (Just([width, height]), all)
            }),
            high in any::<[bool; 2]>(),
            more in 0_usize..3,
        ) {
            let [width, _] = sides;
            // In rows that are longer than those of the code block.
            let rows = coefficients.chunks(width);
            let wide: Vec<i32> = rows.flat_map(|row| [row, &vec![9; more]].concat()).collect();
            let mut encoder = BlockEncoder::new();
            match encoder.encode(&wide, width + more, sides, high) {
                None => prop_assert!(coefficients.iter().all(|one| *one == 0)),
                Some(encoded) => {
                    prop_assert_ne!(encoded.data.last(), Some(&0xFF));
                    prop_assert_eq!(decoded(encoded, sides, high, 20), coefficients);
                }
            }
        }
    }
}
