//! The coding passes' knowledge of a code block: which of its coefficients are significant, and what they
//! tell each other (T.800 §D.3). The encoder and the decoder keep the same.

use crate::codecs::jpeg2000::contexts::SIGN;

// What is known of four coefficients in a column, a part of a stripe, is in one word, with all that their
// contexts take but for the signs of their neighbors on the left and right:
// - bits 0 to 17: which coefficients are significant, of the six rows of three around and with the four:
//   three bits for each row from the one above on, from left to right;
// - for each of the four, 3 bits after those of the one before: from bit 18 its sign, from bit 19 whether
//   the significance propagation pass of this bit plane decoded it, and from bit 20 whether a magnitude
//   refinement pass did so in any bit plane;
// - bit 30 and bit 31: the sign of the coefficient below the four, and of the one above.
pub(super) const AROUND_ALL: u32 = 0x3_FFFF;
/// The nine coefficients around the first of the four, and that one. For the next one they are 3 bits up.
pub(super) const AROUND: u32 = 0x1FF;
pub(super) const SIGNIFICANT: u32 = 1 << 4;
pub(super) const NEGATIVE: u32 = 1 << 18;
pub(super) const DECODED: u32 = 1 << 19;
pub(super) const REFINED: u32 = 1 << 20;
const BELOW_NEGATIVE: u32 = 1 << 30;
const ABOVE_NEGATIVE: u32 = 1 << 31;
/// The first bit of all four, for a flag of each.
pub(super) const EACH: u32 = 0o1111;

/// The rows of a stripe (T.800 §D.1).
pub(super) const STRIPE: usize = 4;

/// The context of the sign of a coefficient (T.800 §D.3.2), and whether the decision is the other way round:
/// it is in the row `row` of the four of `word`, which is at `at` in `flags`, whose rows are of `stride`.
#[inline]
pub(super) fn sign(flags: &[u32], [at, _, row]: [usize; 3], word: u32) -> (usize, bool) {
    let shift = 3 * row;
    let own = word >> shift;
    let negative = |word: u32| word >> shift & NEGATIVE;
    let above_negative = if row == 0 {
        word / ABOVE_NEGATIVE
    } else {
        own >> 15 & 1
    };
    // In the order of `SIGN`.
    let around = own >> 3 & 1
        | own >> 5 << 1 & 2
        | own >> 1 << 2 & 4
        | own >> 7 << 3 & 8
        | negative(flags[at - 1]) >> 18 << 4
        | negative(flags[at + 1]) >> 18 << 5
        | above_negative << 6
        | (own >> 21 & 1) << 7;
    let entry = SIGN[around as usize];
    ((entry & 0x7F).into(), entry & 0x80 != 0)
}

/// Makes the coefficient that [`sign`] is given significant, and tells its neighbors. `word` is written back
/// by the caller, and `above` is what the stripe above can see of this one.
#[inline]
pub(super) fn appear(
    flags: &mut [u32],
    [at, stride, row]: [usize; 3],
    word: &mut u32,
    above: u32,
    is_negative: bool,
) {
    let shift = 3 * row;
    let sign = u32::from(is_negative);
    *word |= (SIGNIFICANT | (NEGATIVE * sign)) << shift;
    flags[at - 1] |= SIGNIFICANT << 1 << shift;
    flags[at + 1] |= SIGNIFICANT >> 1 << shift;
    if row == 0 {
        // The last row that the stripe above sees.
        let last = 1 << 16;
        flags[at - stride - 1] |= last << 1 & above;
        flags[at - stride] |= (last | (BELOW_NEGATIVE * sign)) & above;
        flags[at - stride + 1] |= last >> 1 & above;
    }
    if row == STRIPE - 1 {
        // The first row that the stripe below sees.
        flags[at + stride - 1] |= 1 << 2;
        flags[at + stride] |= (1 << 1) | (ABOVE_NEGATIVE * sign);
        flags[at + stride + 1] |= 1;
    }
}
