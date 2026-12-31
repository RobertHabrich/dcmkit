//! The contexts of the decisions on a coefficient, by its neighbors (T.800 §D.3).

use crate::codecs::jpeg2000::mq::{Contexts, State};

/// Where the contexts for each kind of decision start: those of T.800 Table D.1 are 0 to 8, those of Table
/// D.3 are 9 to 13, and those of Table D.4 are 14 to 16.
const REFINEMENT: u8 = 14;
/// Whether any of four coefficients is significant.
pub(super) const RUN: usize = 17;
/// Two bits that say which one, and the segmentation symbol.
pub(super) const UNIFORM: usize = 18;

/// The contexts as they start (T.800 Table D.7).
pub(super) const INITIAL: Contexts = {
    let mut contexts = [State::initial(0); 19];
    contexts[0] = State::initial(4);
    contexts[RUN] = State::initial(3);
    contexts[UNIFORM] = State::initial(46);
    contexts
};

/// The context of whether a coefficient is significant, by which ones are of the three rows of three
/// around it, from the left of the row above on: bit 4 is its own.
pub(super) type Significance = [u8; 512];

/// Those of the subbands that are low-pass by columns, of the one that is high-pass by columns only, and
/// of the one that is high-pass by both (T.800 Table D.1).
const LOW_BY_COLUMNS: Significance = significance(Kind::Low);
const HIGH_BY_COLUMNS: Significance = significance(Kind::High);
const HIGH_BY_BOTH: Significance = significance(Kind::Both);

/// Those of a subband that is high-pass or not, by columns and by rows.
pub(super) const fn significance_of(high: [bool; 2]) -> &'static Significance {
    match high {
        [false, _] => &LOW_BY_COLUMNS,
        [true, false] => &HIGH_BY_COLUMNS,
        [true, true] => &HIGH_BY_BOTH,
    }
}

/// The context of the refinement of a coefficient by whether it was refined before, and whether one
/// around it is significant (T.800 Table D.4).
#[inline]
pub(super) const fn refinement(was_refined: bool, has_neighbor: bool) -> usize {
    let context = if was_refined {
        2
    } else if has_neighbor {
        1
    } else {
        0
    };
    REFINEMENT as usize + context
}

#[derive(Clone, Copy)]
enum Kind {
    Low,
    High,
    Both,
}

const fn significance(kind: Kind) -> Significance {
    let mut contexts = [0; 512];
    let mut around = 0;
    while around < 512 {
        let mut at = 0;
        let (mut across, mut down, mut diagonal) = (0, 0, 0);
        while at < 9 {
            let bit = if around >> at & 1 == 1 { 1 } else { 0 };
            match at {
                3 | 5 => across += bit,
                1 | 7 => down += bit,
                4 => {}
                _ => diagonal += bit,
            }
            at += 1;
        }
        contexts[around] = match kind {
            Kind::Low => by_side(across, down, diagonal),
            Kind::High => by_side(down, across, diagonal),
            Kind::Both => match (diagonal, across + down) {
                (3.., _) => 8,
                (2, 1..) => 7,
                (2, _) => 6,
                (1, 2..) => 5,
                (1, 1) => 4,
                (1, _) => 3,
                (_, 2..) => 2,
                (_, sides) => sides,
            },
        };
        around += 1;
    }
    contexts
}

/// The first two columns of T.800 Table D.1, which are the same but for the direction that counts first.
const fn by_side(first: u8, second: u8, diagonal: u8) -> u8 {
    match (first, second, diagonal) {
        (2.., _, _) => 8,
        (1, 1.., _) => 7,
        (1, _, 1..) => 6,
        (1, _, _) => 5,
        (_, 2.., _) => 4,
        (_, 1, _) => 3,
        (_, _, 2..) => 2,
        (_, _, diagonal) => diagonal,
    }
}

/// The context of the sign of a coefficient (T.800 §D.3.2), by the neighbors on its left and right and
/// those above and below, in this order from bit 0 on: which ones are significant, and from bit 4 on,
/// which ones are negative. The highest bit is whether the decision is the other way round.
pub(super) const SIGN: [u8; 256] = {
    let mut contexts = [0; 256];
    let mut around = 0;
    while around < 256 {
        let across = contribution(around, 0) + contribution(around, 1);
        let down = contribution(around, 2) + contribution(around, 3);
        // T.800 Table D.3, whose second half is the first with all signs the other way round.
        let (context, flips) = match (across, down) {
            (1.., 1..) => (13, false),
            (1.., 0) => (12, false),
            (1.., _) => (11, false),
            (0, 1..) => (10, false),
            (0, 0) => (9, false),
            (0, _) => (10, true),
            (_, 1..) => (11, true),
            (_, 0) => (12, true),
            _ => (13, true),
        };
        contexts[around] = context | (flips as u8) << 7;
        around += 1;
    }
    contexts
};

/// What a neighbor adds to a side: 1 or -1 by its sign if it is significant. Two of the same sign count as
/// one, and two of different signs as none (T.800 Table D.2).
const fn contribution(around: usize, neighbor: usize) -> i8 {
    match (around >> neighbor & 1, around >> (neighbor + 4) & 1) {
        (0, _) => 0,
        (_, 0) => 1,
        _ => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T.800 Table D.1, by the numbers of significant neighbors on the left and right, above and below, and
    /// at the corners.
    // Covers: REQ-CODEC-0008
    #[test]
    fn the_contexts_of_significance_are_those_of_table_d_1() {
        // Rows from the top: the left and right, the ones above and below, the corners.
        let around = |across: usize, down: usize, corners: usize| {
            let sides = [[0, 1 << 3, 1 << 3 | 1 << 5], [0, 1 << 1, 1 << 1 | 1 << 7]];
            let corners = [0, 1, 1 | 1 << 2, 1 | 1 << 2 | 1 << 6, 0b1_0100_0101][corners];
            sides[0][across] | sides[1][down] | corners
        };
        for across in 0..3 {
            for down in 0..3 {
                for corners in 0..5 {
                    let low = match (across, down, corners) {
                        (2, _, _) => 8,
                        (1, 1 | 2, _) => 7,
                        (1, 0, 1..) => 6,
                        (1, 0, 0) => 5,
                        (0, 2, _) => 4,
                        (0, 1, _) => 3,
                        (0, 0, 2..) => 2,
                        (_, _, corners) => corners,
                    };
                    let both = match (corners, across + down) {
                        (3 | 4, _) => 8,
                        (2, 0) => 6,
                        (2, _) => 7,
                        (1, 0) => 3,
                        (1, 1) => 4,
                        (1, _) => 5,
                        (_, sides) => sides.min(2),
                    };
                    for own in [0, 1 << 4] {
                        let of = |table: &Significance, at: usize| usize::from(table[at | own]);
                        assert_eq!(of(&LOW_BY_COLUMNS, around(across, down, corners)), low);
                        assert_eq!(of(&HIGH_BY_COLUMNS, around(down, across, corners)), low);
                        assert_eq!(of(&HIGH_BY_BOTH, around(across, down, corners)), both);
                    }
                }
            }
        }
    }

    /// T.800 Tables D.2 and D.3.
    // Covers: REQ-CODEC-0008
    #[test]
    fn the_contexts_of_the_sign_are_those_of_table_d_3() {
        // One neighbor on the left and one above, positive, negative or not significant.
        for (across, down, context, flips) in [
            (1, 1, 13, false),
            (1, 0, 12, false),
            (1, -1, 11, false),
            (0, 1, 10, false),
            (0, 0, 9, false),
            (0, -1, 10, true),
            (-1, 1, 11, true),
            (-1, 0, 12, true),
            (-1, -1, 13, true),
        ] {
            let bits = |sum: i32, at: usize| match sum {
                0 => vec![0, 1 << at | 1 << (at + 1) | 1 << (at + 4)],
                1 => vec![1 << at, 1 << (at + 1), 1 << at | 1 << (at + 1)],
                _ => vec![1 << at | 1 << (at + 4), 0b11 << at | 0b11 << (at + 4)],
            };
            for across in bits(across, 0) {
                for down in bits(down, 2) {
                    let found = SIGN[across | down];
                    assert_eq!((found & 0x7F, found >> 7 != 0), (context, flips));
                }
            }
        }
    }
}
