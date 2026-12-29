//! Huffman tables made for the data to encode (T.81 §K.2, Annex C).

use std::cmp::Reverse;

/// A Huffman table to encode with: the code of each value that the data has, as short as such codes
/// can be on the whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CodeTable {
    /// The codes of each length from 1 to 16.
    counts: [u8; 16],
    /// The values in the order of their codes.
    values: Vec<u8>,
    /// The code of each value, in the lowest bits, and its length, which is 0 for one without a code.
    codes: [(u16, u8); 256],
}

/// The longest code there can be (T.81 Annex C).
const LONGEST: usize = 16;

/// A value beyond those there are, as rare as one can be, so that there is a code more than the data
/// needs. The last of the longest codes, which would be that of 1-bits only (T.81 §K.2, Annex C), is
/// left out for it.
const RESERVED: u16 = 256;

impl CodeTable {
    /// The table for data that has each value as often as `frequencies` says. One that it does not
    /// have at all gets no code.
    pub(super) fn of(frequencies: &[u64; 256]) -> Self {
        let lengths = lengths(frequencies);

        // The shortest first, and of the same length the lowest: with the frequency, that is the
        // order in which the longer codes are to go to the rarer values, also after `limited`.
        let mut order: Vec<(usize, u8)> = (0..=u8::MAX)
            .zip(lengths)
            .filter(|(_, length)| *length > 0)
            .map(|(value, length)| (length, value))
            .collect();
        order.sort_unstable();
        let values: Vec<u8> = order.into_iter().map(|(_, value)| value).collect();

        let mut of_length = [0; 257];
        for length in lengths {
            of_length[length] += 1;
        }
        of_length[0] = 0;
        let counts = limited(of_length);

        let mut codes = [(0, 0); 256];
        let mut rest = values.iter();
        let mut code = 0_u32;
        for (length, count) in (1..).zip(counts) {
            code *= 2;
            for value in rest.by_ref().take(count.into()) {
                #[expect(clippy::cast_possible_truncation, reason = "of at most 16 bits")]
                let bits = code as u16;
                codes[usize::from(*value)] = (bits, length);
                code += 1;
            }
        }
        Self {
            counts,
            values,
            codes,
        }
    }

    /// The code of `value` in the lowest bits, and its length: 0 if the data the table was made for
    /// does not have the value.
    #[inline]
    pub(super) fn code(&self, value: u8) -> (u16, u8) {
        self.codes[usize::from(value)]
    }

    /// The number of codes of each length from 1 to 16.
    pub(super) fn counts(&self) -> [u8; 16] {
        self.counts
    }

    /// The values in the order of their codes.
    pub(super) fn values(&self) -> &[u8] {
        &self.values
    }
}

/// The length of the code of each value by Huffman's procedure, that of [`RESERVED`] last: up to 256,
/// and 0 for a value that is not there.
///
/// The two groups of values that are the rarest are made one, each of their codes a bit longer, until
/// one group is left. Of groups that are as rare, the one whose first value is the highest is taken
/// first. [`RESERVED`] is taken at the start, as nothing is rarer, but a value taken with others later
/// can get a longer code than it. Only the order of the values and the number of codes of each length
/// are taken from this, so [`RESERVED`] need not have one of the longest.
fn lengths(frequencies: &[u64; 256]) -> [usize; 257] {
    let there = (0..RESERVED)
        .zip(frequencies)
        .filter(|(_, frequency)| **frequency > 0)
        .map(|(value, frequency)| (*frequency, value));
    let mut groups: Vec<(u64, Vec<u16>)> = there
        .chain([(1, RESERVED)])
        .map(|(frequency, value)| (frequency, vec![value]))
        .collect();
    let mut lengths = [0; 257];
    loop {
        let rarest = |groups: &[(u64, Vec<u16>)]| {
            let places = groups.iter().enumerate();
            places
                .min_by_key(|(_, (frequency, values))| (*frequency, Reverse(values.first())))
                .map(|(place, _)| place)
        };
        let Some(first) = rarest(&groups) else {
            return lengths;
        };
        let (one, mut values) = groups.swap_remove(first);
        let Some(second) = rarest(&groups) else {
            return lengths;
        };
        let (other, more) = groups.swap_remove(second);
        values.extend(more);
        for value in &values {
            lengths[usize::from(*value)] += 1;
        }
        groups.push((one.saturating_add(other), values));
    }
}

/// The number of codes of each length from 1 to 16, from that of each up to 256, [`RESERVED`]
/// counted there and not here (T.81 §K.2).
///
/// Two codes that are too long differ in their last bit only. One of them takes the place of what
/// they have in common, a bit shorter. For the other, a code that is shorter still is made two, a bit
/// longer each: one for the value that had it, one for this.
fn limited(mut of_length: [usize; 257]) -> [u8; 16] {
    for length in (LONGEST + 1..of_length.len()).rev() {
        while of_length[length] > 0 {
            let shorter = (1..length - 1)
                .rev()
                .find(|shorter| of_length[*shorter] > 0);
            // There is one: codes that are all of the same two lengths are at most 9 bits long.
            let Some(shorter) = shorter else { break };
            of_length[length] = of_length[length].saturating_sub(2);
            of_length[length - 1] += 1;
            of_length[shorter + 1] += 2;
            of_length[shorter] -= 1;
        }
    }
    // The last code, of 1-bits only.
    if let Some(longest) = of_length[1..=LONGEST]
        .iter_mut()
        .rev()
        .find(|count| **count > 0)
    {
        *longest -= 1;
    }
    // At most 255 of a length: 256 of one length are all codes of 8 bits, or need shorter ones.
    std::array::from_fn(|at| u8::try_from(of_length[at + 1]).unwrap_or(u8::MAX))
}

#[cfg(test)]
mod tests {
    use dcmkit_test_support::proptest_config;
    use proptest::collection::vec;
    use proptest::prelude::*;

    use super::CodeTable;
    use crate::codecs::jpeg::huffman::HuffmanTable;

    fn table(frequencies: &[(u8, u64)]) -> CodeTable {
        let mut all = [0; 256];
        for (value, frequency) in frequencies {
            all[usize::from(*value)] = *frequency;
        }
        CodeTable::of(&all)
    }

    /// Checks what T.81 Annex C asks of a table: a code for each value there is and for no other, of
    /// at most 16 bits, none of 1-bits only, and as the reader of the decoder has them. Returns the
    /// bits that the data takes.
    fn check(frequencies: &[u64; 256]) -> u64 {
        let table = CodeTable::of(frequencies);
        let read = HuffmanTable::new(table.counts(), table.values()).expect("codes there can be");
        let mut bits = 0;
        let mut there = 0;
        for code in read.codes() {
            let (own, length) = table.code(code.value);
            assert_eq!(length, code.length);
            assert_eq!(u32::from(own) << (16 - length), code.bits);
            assert_ne!(u32::from(own), (1 << length) - 1, "1-bits only");
            let frequency = frequencies[usize::from(code.value)];
            assert!(frequency > 0);
            bits += frequency * u64::from(length);
            there += 1;
        }
        assert_eq!(
            there,
            frequencies.iter().filter(|count| **count > 0).count()
        );
        bits
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_table_can_have_one_value_or_none() {
        let one = table(&[(7, 1_000_000)]);
        assert_eq!((one.code(7), one.code(8)), ((0, 1), (0, 0)));
        assert_eq!(
            one.counts(),
            [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(one.values(), [7]);
        let none = table(&[]);
        assert_eq!((none.counts(), none.values()), ([0; 16], &[][..]));
    }

    /// By hand: with the reserved one, 1 and 2 make 3, with 3 6, with 6 12, and 12 are left.
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_rarer_a_value_the_longer_its_code() {
        let table = table(&[(4, 2), (3, 3), (9, 6), (1, 12)]);
        let codes = [1, 9, 3, 4].map(|value| table.code(value));
        assert_eq!(codes, [(0b0, 1), (0b10, 2), (0b110, 3), (0b1110, 4)]);
        assert_eq!(table.values(), [1, 9, 3, 4]);
    }

    /// Frequencies as the numbers of Fibonacci give the longest codes, here of up to 40 bits without
    /// the limit.
    // Covers: REQ-CODEC-0006
    #[test]
    fn no_code_is_longer_than_16_bits() {
        let mut frequencies = [0; 256];
        let (mut one, mut two) = (1, 1);
        for frequency in frequencies.iter_mut().take(40) {
            *frequency = one;
            (one, two) = (two, one + two);
        }
        check(&frequencies);
        let table = CodeTable::of(&frequencies);
        assert_eq!(
            table.code(39).1,
            2,
            "the most frequent, 1 without the limit"
        );
        assert!(table.counts()[15] > 0);
        // And as many codes as there can be.
        check(&[1; 256]);
        check(&std::array::from_fn(|at| 1 << (at / 5).min(40)));
    }

    /// The 17 categories of a lossless process, 0 to 16 (T.81 Table H.2), in every shape of their
    /// frequencies: with those that give the longest codes, no code is over 16 bits or of 1-bits only.
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_17_categories_of_a_lossless_process_have_codes() {
        for shape in 0..4_u32 {
            let mut frequencies = [0; 256];
            let (mut one, mut two) = (1_u64, 1_u64);
            for (value, frequency) in frequencies.iter_mut().take(17).enumerate() {
                *frequency = match shape {
                    0 => 1,
                    1 => 1 << value,
                    2 => 1_u64 << (16 - value),
                    _ => {
                        (one, two) = (two, one + two);
                        one
                    }
                };
            }
            check(&frequencies);
            let table = CodeTable::of(&frequencies);
            assert_eq!(table.values().len(), 17);
            assert!((0..=16).all(|value| table.code(value).1 > 0));
        }
        // The extremes: the rarest, 16, has one of the longest codes, and not of 1-bits only.
        let mut frequencies = [0; 256];
        for (value, frequency) in frequencies.iter_mut().take(17).enumerate() {
            *frequency = 1 << (2 * (16 - value));
        }
        check(&frequencies);
        let table = CodeTable::of(&frequencies);
        let (code, length) = table.code(16);
        assert!(length <= 16 && u32::from(code) != (1 << length) - 1);
    }

    proptest! {
        #![proptest_config(proptest_config(64, 4))]

        /// Codes of 8 bits for all are what every table could do, but for the reserved one, and no
        /// code can be shorter than the entropy.
        // Covers: REQ-CODEC-0006
        #[test]
        fn a_table_is_valid_and_short(
            some in vec((any::<u8>(), 0_u32..34), 0..256),
        ) {
            let mut frequencies = [0; 256];
            for (value, shift) in some {
                frequencies[usize::from(value)] = 1 << shift;
            }
            let bits = check(&frequencies);
            let all: u64 = frequencies.iter().sum();
            prop_assert!(bits <= 9 * all);
            #[expect(clippy::cast_precision_loss, reason = "far below 2^53")]
            let entropy: f64 = frequencies
                .iter()
                .filter(|frequency| **frequency > 0)
                .map(|frequency| *frequency as f64 * (all as f64 / *frequency as f64).log2())
                .sum();
            #[expect(clippy::cast_precision_loss, reason = "far below 2^53")]
            let bits = bits as f64;
            prop_assert!(bits >= entropy * 0.999_999);
        }
    }
}
