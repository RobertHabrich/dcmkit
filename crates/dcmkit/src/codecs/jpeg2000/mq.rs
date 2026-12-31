//! The arithmetic decoder (T.800 Annex C), and the plain bits that take its place in some coding passes
//! (T.800 §D.6).

/// An estimate of the probability of a decision (T.800 Table C.2): of the less probable symbol in units of
/// 2 to the power of -16, the numbers of the estimates that come after the more and after the less
/// probable symbol, and whether the two change places after the latter.
struct Estimate(u16, u8, u8, bool);

/// T.800 Table C.2.
#[rustfmt::skip]
const ESTIMATES: [Estimate; 47] = [
    Estimate(0x5601, 1, 1, true),    Estimate(0x3401, 2, 6, false),   Estimate(0x1801, 3, 9, false),
    Estimate(0x0AC1, 4, 12, false),  Estimate(0x0521, 5, 29, false),  Estimate(0x0221, 38, 33, false),
    Estimate(0x5601, 7, 6, true),    Estimate(0x5401, 8, 14, false),  Estimate(0x4801, 9, 14, false),
    Estimate(0x3801, 10, 14, false), Estimate(0x3001, 11, 17, false), Estimate(0x2401, 12, 18, false),
    Estimate(0x1C01, 13, 20, false), Estimate(0x1601, 29, 21, false), Estimate(0x5601, 15, 14, true),
    Estimate(0x5401, 16, 14, false), Estimate(0x5101, 17, 15, false), Estimate(0x4801, 18, 16, false),
    Estimate(0x3801, 19, 17, false), Estimate(0x3401, 20, 18, false), Estimate(0x3001, 21, 19, false),
    Estimate(0x2801, 22, 19, false), Estimate(0x2401, 23, 20, false), Estimate(0x2201, 24, 21, false),
    Estimate(0x1C01, 25, 22, false), Estimate(0x1801, 26, 23, false), Estimate(0x1601, 27, 24, false),
    Estimate(0x1401, 28, 25, false), Estimate(0x1201, 29, 26, false), Estimate(0x1101, 30, 27, false),
    Estimate(0x0AC1, 31, 28, false), Estimate(0x09C1, 32, 29, false), Estimate(0x08A1, 33, 30, false),
    Estimate(0x0521, 34, 31, false), Estimate(0x0441, 35, 32, false), Estimate(0x02A1, 36, 33, false),
    Estimate(0x0221, 37, 34, false), Estimate(0x0141, 38, 35, false), Estimate(0x0111, 39, 36, false),
    Estimate(0x0085, 40, 37, false), Estimate(0x0049, 41, 38, false), Estimate(0x0025, 42, 39, false),
    Estimate(0x0015, 43, 40, false), Estimate(0x0009, 44, 41, false), Estimate(0x0005, 45, 42, false),
    Estimate(0x0001, 45, 43, false), Estimate(0x5601, 46, 46, false),
];

/// What is known of the decisions of a context: the estimate, and which symbol is the more probable one.
///
/// All that a decision takes is in one number: the probability in the upper 16 bits, the numbers of the
/// states after the more and after the less probable symbol in seven bits each from bit 8 and bit 1, and
/// that symbol in bit 0. Of these numbers, the even ones have 0 as the more probable symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct State(u32);

/// The states, two for each estimate. More than there are, so that seven bits are always one.
const STATES: [State; 128] = {
    let mut states = [State(0); 128];
    let mut at = 0;
    while at < 2 * ESTIMATES.len() {
        let Estimate(probability, after_more, after_less, changes) = ESTIMATES[at / 2];
        let symbol = (at % 2 == 1) as u32;
        let more = 2 * after_more as u32 + symbol;
        let less = 2 * after_less as u32 + (symbol ^ changes as u32);
        states[at] = State((probability as u32) << 16 | more << 8 | less << 1 | symbol);
        at += 1;
    }
    states
};

impl State {
    /// That of the estimate of this number, with 0 as the more probable symbol.
    pub(super) const fn initial(estimate: usize) -> Self {
        STATES[2 * estimate]
    }

    /// The probability where the interval is.
    #[inline]
    const fn probability(self) -> u64 {
        ((self.0 & 0xFFFF_0000) as u64) << 32
    }

    /// That probability as it is, in units of 2 to the power of -16.
    #[inline]
    pub(super) const fn estimate(self) -> u32 {
        self.0 >> 16
    }

    /// The more probable symbol.
    #[inline]
    pub(super) const fn symbol(self) -> bool {
        self.0 & 1 != 0
    }

    /// The state after the more probable symbol.
    #[inline]
    pub(super) const fn after_more(self) -> Self {
        STATES[(self.0 >> 8 & 0x7F) as usize]
    }

    /// The state after the less probable symbol.
    #[inline]
    pub(super) const fn after_less(self) -> Self {
        STATES[(self.0 >> 1 & 0x7F) as usize]
    }
}

/// The contexts of a code block (T.800 Table D.7).
pub(super) type Contexts = [State; 19];

/// What the data of a segment are followed by for a decoder, twice (T.800 §D.4.1).
const AFTER: u8 = 0xFF;

/// The most bits of its code register that an encoder leaves out where a segment ends in the predictable way
/// (T.800 §D.4.2).
const MOST_KEPT: i32 = 15;

/// Where the decisions of a coding pass come from.
pub(super) trait Decisions {
    /// The next decision, in the context of this number.
    fn decide(&mut self, context: usize) -> bool;

    /// Whether the next coefficient is negative, in the context of this number, by which `flips` says that
    /// the decision is the other way round.
    fn sign(&mut self, context: usize, flips: bool) -> bool;
}

/// The arithmetic decoder, in the software conventions of T.800 §J.1: the code register holds how far the
/// data is below the upper end of the interval, so that it is 0 for bits that are all 1, as they are after
/// the end.
///
/// The interval is in the upper 16 bits of its register, and the code register has the bits of several
/// bytes after them.
#[derive(Debug)]
pub(super) struct ArithmeticDecoder<'d> {
    contexts: &'d mut Contexts,
    data: &'d [u8],
    /// Where the bytes are that are not in the code register yet.
    at: usize,
    interval: u64,
    code: u64,
    /// How many bits of data the code register has after the upper 16. From where it has the last of all,
    /// it is [`ENDLESS`] more.
    ahead: i32,
}

/// More bits than all coding passes of a code block take, twice.
const ENDLESS: i32 = 1 << 29;

impl<'d> ArithmeticDecoder<'d> {
    /// The decoder of the data of a segment (T.800 Figure J.1).
    pub(super) fn new(contexts: &'d mut Contexts, data: &'d [u8]) -> Self {
        // The first bit of the data is the second highest of the register.
        let (code, ahead, at) = load(data, 0, 0, -15);
        Self {
            contexts,
            data,
            at,
            interval: 0x8000 << 48,
            code,
            ahead,
        }
    }

    /// Starts again with these contexts, and the same data.
    pub(super) fn reset(&mut self, contexts: Contexts) {
        *self.contexts = contexts;
    }

    /// Whether a decision may have been made by bits after the end of the data, which are only made up. Where
    /// that is not so, more data would have changed none.
    pub(super) const fn is_past_end(&self) -> bool {
        self.ahead > ENDLESS / 2 && self.ahead < ENDLESS
    }

    /// Whether the segment ends as T.800 §D.4.2 has it, once all of its decisions were made.
    ///
    /// The encoder's code register then has the lower end of the interval, C, in units of its bit 0. The
    /// procedure puts out whole bytes until all bits of it from bit 15 on are out, and no byte more. So the
    /// data are C without its lowest `kept` bits, of which there are at most 15, while there were more
    /// before the last byte. If that byte is `FF`, it is left out, and is what follows for the decoder.
    ///
    /// For the decoder, whose bits after the data are all 1, the data are the upper end of the 2 to the power
    /// of `kept` numbers that begin with them. C is one of these, and so their end is over C, but by no more
    /// than that power. The code register has how far it is below the upper end of the interval, so the
    /// interval less the code is how far it is over C.
    pub(super) fn is_terminated(&self) -> bool {
        let len = self.data.len();
        // Up to the end, only the first byte after it was read, and no marker or `FF` came before.
        if self.at != len + 1 {
            return false;
        }
        let kept = ENDLESS - self.ahead;
        let kept = if kept > MOST_KEPT {
            // The byte `FF` that was left out.
            kept - 8
        } else {
            let last = match self.data {
                [.., 0xFF, _] => 7,
                _ => 8,
            };
            // There is no first byte that had to be there where no decision was made.
            if kept + last <= MOST_KEPT {
                return false;
            }
            kept
        };
        (0..=MOST_KEPT).contains(&kept) && self.interval - self.code <= 1 << (48 + kept)
    }

    /// Makes the interval at least half of its register (T.800 Figure C.18).
    #[inline]
    fn renormalize(&mut self) {
        let shift = self.interval.leading_zeros();
        self.interval <<= shift;
        self.code <<= shift;
        self.ahead -= shift.cast_signed();
        // Enough for the next shift, of at most 15.
        if self.ahead < 16 {
            (self.code, self.ahead, self.at) = load(self.data, self.at, self.code, self.ahead);
        }
    }
}

/// Adds the bytes of `data` from `at` on to the code register after the `ahead` bits it has (T.800 Figure
/// J.3), and gives it with the number of bits it then has, and where the next byte is.
#[inline(never)]
fn load(data: &[u8], mut at: usize, mut code: u64, mut ahead: i32) -> (u64, i32, usize) {
    let mut is_after_ff = at > 0 && data.get(at - 1).copied().unwrap_or(AFTER) == 0xFF;
    while ahead <= 40 {
        let byte = data.get(at).copied().unwrap_or(AFTER);
        // Below 0 for a carry in the bit that is stuffed.
        let (bits, below) = if is_after_ff {
            if byte > 0x8F {
                // The first byte after the data was read as one of them, unless they have an `FF` before
                // that: then their last bit is not known, as the byte after can carry into it.
                let known = if at > data.len() { ahead - 8 } else { -1 };
                return (code, ENDLESS + known, at);
            }
            (7, 0x7F - i64::from(byte))
        } else {
            (8, 0xFF - i64::from(byte))
        };
        ahead += bits;
        code = code.wrapping_add_signed(below << (48 - ahead));
        at += 1;
        is_after_ff = byte == 0xFF;
    }
    (code, ahead, at)
}

impl Decisions for ArithmeticDecoder<'_> {
    /// T.800 Figure J.2, with Figures C.16 and C.17.
    #[inline]
    fn decide(&mut self, context: usize) -> bool {
        let state = self.contexts[context];
        let probability = state.probability();
        let symbol = state.symbol();
        self.interval -= probability;
        if self.code < self.interval {
            if self.interval >> 63 != 0 {
                return symbol;
            }
            let is_more = self.interval >= probability;
            self.contexts[context] = if is_more {
                state.after_more()
            } else {
                state.after_less()
            };
            self.renormalize();
            symbol == is_more
        } else {
            let is_more = self.interval < probability;
            self.code -= self.interval;
            self.interval = probability;
            self.contexts[context] = if is_more {
                state.after_more()
            } else {
                state.after_less()
            };
            self.renormalize();
            symbol == is_more
        }
    }

    #[inline]
    fn sign(&mut self, context: usize, flips: bool) -> bool {
        self.decide(context) != flips
    }
}

/// The bits of a segment that is not arithmetic coded (T.800 §D.6): of a byte after `FF`, the highest is
/// stuffed.
#[derive(Debug)]
pub(super) struct PlainBits<'d> {
    data: &'d [u8],
    at: usize,
    byte: u8,
    left: u8,
}

impl<'d> PlainBits<'d> {
    /// The bits of the data of a segment.
    pub(super) const fn new(data: &'d [u8]) -> Self {
        Self {
            data,
            at: 0,
            byte: 0,
            left: 0,
        }
    }

    /// Whether the segment ends as T.800 §D.6 has it, once all of its bits were read: the rest of the last
    /// byte is 0 and 1 in turn, and that byte is not `FF`. After one that is comes a byte more.
    pub(super) fn is_terminated(&self) -> bool {
        /// 0 and 1 in turn, from any 0 on.
        const PADDING: u8 = 0b0101_0101;
        let stuffed = |two: &[u8]| two[0] != 0xFF || two[1] < 0x80;
        if !self.data.windows(2).all(stuffed) {
            return false;
        }
        match self.data.get(self.at..) {
            Some([]) if self.left > 0 => {
                // The highest of the bits that are left is 0.
                let padding = if self.left.is_multiple_of(2) {
                    PADDING
                } else {
                    PADDING << 1
                };
                (self.byte ^ padding) & ((1 << self.left) - 1) == 0
            }
            Some([]) => self.byte != 0xFF,
            Some([last]) => self.left == 0 && self.byte == 0xFF && *last == PADDING >> 1,
            _ => false,
        }
    }
}

impl Decisions for PlainBits<'_> {
    #[inline]
    fn decide(&mut self, _: usize) -> bool {
        if self.left == 0 {
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            // After the end, all are 1.
            self.byte = self.data.get(self.at).copied().unwrap_or(0xFF);
            self.at += 1;
        }
        self.left -= 1;
        self.byte >> self.left & 1 != 0
    }

    /// The sign itself (T.800 Equation D-2).
    #[inline]
    fn sign(&mut self, context: usize, _: bool) -> bool {
        self.decide(context)
    }
}

/// The encoders of both kinds of data, for tests.
#[cfg(test)]
pub(super) mod encoder {
    use super::{ESTIMATES, Estimate};

    /// The arithmetic encoder of T.800 §C.2, with its registers and procedures by their names there.
    pub(in crate::codecs::jpeg2000) struct Encoder {
        a: u32,
        c: u32,
        ct: u32,
        /// With a byte before the first one, for a carry that never comes.
        bytes: Vec<u8>,
        states: [(usize, bool); 19],
    }

    impl Encoder {
        pub(in crate::codecs::jpeg2000) fn new() -> Self {
            let mut states = [(0, false); 19];
            (states[0].0, states[17].0, states[18].0) = (4, 3, 46);
            Self {
                a: 0x8000,
                c: 0,
                ct: 12,
                bytes: vec![0],
                states,
            }
        }

        pub(in crate::codecs::jpeg2000) fn encode(&mut self, context: usize, decision: bool) {
            let (index, more_probable) = self.states[context];
            let Estimate(probability, after_more, after_less, changes) = ESTIMATES[index];
            let qe = u32::from(probability);
            self.a -= qe;
            if decision == more_probable {
                if self.a & 0x8000 != 0 {
                    self.c += qe;
                    return;
                }
                if self.a < qe {
                    self.a = qe;
                } else {
                    self.c += qe;
                }
                self.states[context].0 = after_more.into();
            } else {
                if self.a < qe {
                    self.c += qe;
                } else {
                    self.a = qe;
                }
                self.states[context] = (after_less.into(), more_probable != changes);
            }
            while self.a & 0x8000 == 0 {
                self.a <<= 1;
                self.c <<= 1;
                self.ct -= 1;
                if self.ct == 0 {
                    self.byte_out();
                }
            }
        }

        fn byte_out(&mut self) {
            let last = self.bytes.last_mut().unwrap();
            if *last != 0xFF && self.c >= 0x800_0000 {
                *last += 1;
                self.c &= 0x7FF_FFFF;
            }
            let after = if *last == 0xFF { 20 } else { 19 };
            self.bytes.push(u8::try_from(self.c >> after).unwrap());
            self.c &= (1 << after) - 1;
            self.ct = after - 12 - 1 + u32::from(after == 19) * 2;
        }

        /// Ends the segment by FLUSH (T.800 Figure C.11), and gives its data.
        pub(in crate::codecs::jpeg2000) fn flush(&mut self) -> Vec<u8> {
            let end = self.c + self.a;
            self.c |= 0xFFFF;
            if self.c >= end {
                self.c -= 0x8000;
            }
            for _ in 0..2 {
                self.c <<= self.ct;
                self.byte_out();
            }
            self.end()
        }

        /// Ends the segment in the predictable way (T.800 §D.4.2), and gives its data.
        pub(in crate::codecs::jpeg2000) fn terminate(&mut self) -> Vec<u8> {
            let mut left = 12 - self.ct.cast_signed();
            while left > 0 {
                self.c <<= self.ct;
                self.byte_out();
                left -= self.ct.cast_signed();
            }
            self.end()
        }

        /// The data, without an `FF` at their end. What comes next is a segment of its own.
        fn end(&mut self) -> Vec<u8> {
            if self.bytes.last() == Some(&0xFF) {
                self.bytes.pop();
            }
            let states = self.states;
            let mut ended = std::mem::replace(self, Self::new());
            self.states = states;
            ended.bytes.split_off(1)
        }

        /// The contexts as at first.
        pub(in crate::codecs::jpeg2000) fn reset(&mut self) {
            self.states = Self::new().states;
        }
    }

    /// The encoder of the bits of a segment that is not arithmetic coded (T.800 §D.6).
    #[derive(Default)]
    pub(in crate::codecs::jpeg2000) struct PlainEncoder {
        bytes: Vec<u8>,
        byte: u8,
        len: u8,
    }

    impl PlainEncoder {
        pub(in crate::codecs::jpeg2000) fn put(&mut self, bit: bool) {
            self.byte = self.byte << 1 | u8::from(bit);
            self.len += 1;
            if self.len == 8 {
                let is_full = self.byte == 0xFF;
                self.bytes.push(self.byte);
                // A 0 is stuffed after `FF`.
                (self.byte, self.len) = (0, is_full.into());
            }
        }

        /// Fills the last byte with 0 and 1 in turn, and gives the data.
        pub(in crate::codecs::jpeg2000) fn terminate(mut self) -> Vec<u8> {
            let mut bit = false;
            while self.len > 0 {
                self.put(bit);
                bit = !bit;
            }
            self.bytes
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::encoder::{Encoder, PlainEncoder};
    use super::*;
    use crate::codecs::jpeg2000::contexts::INITIAL;

    /// How many decisions the tests make.
    const MANY: usize = if cfg!(miri) { 120 } else { 3000 };

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

        /// With decisions that are mostly alike in each context, so that all estimates come up.
        // Covers: REQ-CODEC-0008
        #[test]
        fn decisions_come_back_from_their_code(
            decisions in prop::collection::vec((0_usize..19, 0_u8..100), 0..MANY),
            rare in 0_u8..60,
        ) {
            let decisions: Vec<(usize, bool)> = (decisions.into_iter())
                .map(|(context, chance)| (context, (chance < rare) != (context % 2 == 0)))
                .collect();
            let mut encoder = Encoder::new();
            for (context, decision) in &decisions {
                encoder.encode(*context, *decision);
            }
            let data = encoder.flush();
            let mut contexts = INITIAL;
            let mut decoder = ArithmeticDecoder::new(&mut contexts, &data);
            for (at, (context, decision)) in decisions.iter().enumerate() {
                prop_assert_eq!(decoder.decide(*context), *decision, "decision {}", at);
            }
        }

        /// The end of the data does not end the decisions.
        // Covers: REQ-CODEC-0008
        #[test]
        fn any_data_gives_any_number_of_decisions(
            data in prop::collection::vec(any::<u8>(), 0..20),
        ) {
            let mut contexts = INITIAL;
            let mut decoder = ArithmeticDecoder::new(&mut contexts, &data);
            for at in 0..MANY {
                decoder.decide(at % 19);
                decoder.sign(at % 5 + 9, at % 2 == 0);
            }
            let mut bits = PlainBits::new(&data);
            let last = (0..200).map(|_| bits.decide(0)).last();
            prop_assert_eq!(last, Some(true));
        }
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

        /// Data that are cut short give the same decisions up to where they are known to have ended.
        // Covers: REQ-CODEC-0008
        #[test]
        fn decisions_are_right_until_the_data_have_ended(
            decisions in prop::collection::vec((0_usize..19, 0_u8..100), 1..MANY / 6),
            rare in 0_u8..60,
            part in 0.0..1.0,
        ) {
            let mut encoder = Encoder::new();
            for (context, chance) in &decisions {
                encoder.encode(*context, *chance < rare);
            }
            let whole = encoder.flush();
            #[expect(
                clippy::cast_possible_truncation, clippy::cast_precision_loss, clippy::cast_sign_loss,
                reason = "a part"
            )]
            let len = (whole.len() as f64 * part) as usize;
            for (data, is_whole) in [(&whole[..], true), (&whole[..len], false)] {
                let mut contexts = INITIAL;
                let mut decoder = ArithmeticDecoder::new(&mut contexts, data);
                let mut known = 0;
                for (context, chance) in &decisions {
                    let decision = decoder.decide(*context);
                    if decoder.is_past_end() {
                        break;
                    }
                    known += 1;
                    prop_assert_eq!(decision, *chance < rare);
                }
                // The first 8 bits are there from two bytes on, and most decisions take less than one.
                prop_assert!(known > 0 || data.len() < 3 || !is_whole);
            }
        }
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn plain_bits_leave_out_those_that_are_stuffed() {
        let mut bits = PlainBits::new(&[0b1010_0000, 0xFF, 0b0100_0001, 0b1000_0000]);
        let bits: Vec<u8> = (0..31).map(|_| bits.decide(0).into()).collect();
        let expected = "1010000011111111100000110000000";
        let expected: Vec<u8> = expected.bytes().map(|bit| bit - b'0').collect();
        assert_eq!(bits, expected);
    }

    /// Makes the decisions, each in its context, and gives whether the segment ends as it should, or `None` if
    /// one is wrong.
    fn read(data: &[u8], decisions: &[(usize, bool)]) -> Option<bool> {
        let mut contexts = INITIAL;
        let mut decoder = ArithmeticDecoder::new(&mut contexts, data);
        let right = (decisions.iter()).all(|(context, is)| decoder.decide(*context) == *is);
        right.then(|| decoder.is_terminated())
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(1024, 4))]

        /// The predictable termination is known of every segment that has it, of any length, and not of the same
        /// decisions in data that end otherwise.
        // Covers: REQ-CODEC-0008
        #[test]
        fn a_segment_that_ends_in_the_predictable_way_is_known(
            decisions in prop::collection::vec((0_usize..19, 0_u8..100), 0..MANY / 10),
            rare in 0_u8..60,
            more in any::<u8>(),
        ) {
            let decisions: Vec<(usize, bool)> = (decisions.into_iter())
                .map(|(context, chance)| (context, chance < rare))
                .collect();
            let mut encoder = Encoder::new();
            for (context, decision) in &decisions {
                encoder.encode(*context, *decision);
            }
            let data = encoder.terminate();
            prop_assert_eq!(read(&data, &decisions), Some(true));
            // With the byte `FF` that was left out, or another one, there is one more than there should be.
            let left_out = [&data[..], &[0xFF]].concat();
            prop_assert_eq!(read(&left_out, &decisions), Some(false));
            let longer = [&data[..], &[more & 0x7F, 0]].concat();
            prop_assert_ne!(read(&longer, &decisions), Some(true));
            // Other data for the same decisions, where there are some, differ in the last byte.
            if let [rest @ .., last] = &data[..] {
                for other in (0..=0xFF).filter(|other| other != last) {
                    let other = [rest, &[other]].concat();
                    prop_assert_ne!(read(&other, &decisions), Some(true));
                }
            }
        }

        // Covers: REQ-CODEC-0008
        #[test]
        fn plain_bits_that_end_in_the_predictable_way_are_known(
            bits in prop::collection::vec(prop::bool::weighted(0.8), 0..100),
        ) {
            let mut encoder = PlainEncoder::default();
            for bit in &bits { encoder.put(*bit); }
            let data = encoder.terminate();
            prop_assert_ne!(data.last(), Some(&0xFF));
            let read = |data: &[u8]| {
                let mut decoder = PlainBits::new(data);
                let right = bits.iter().all(|bit| decoder.decide(0) == *bit);
                right.then(|| decoder.is_terminated())
            };
            prop_assert_eq!(read(&data), Some(true));
            let longer = [&data[..], &[0b0101_0101]].concat();
            prop_assert_eq!(read(&longer), Some(false));
            if let [rest @ .., last] = &data[..] {
                prop_assert_ne!(read(rest), Some(true));
                for other in (0..=0xFF).filter(|other| other != last) {
                    let other = [rest, &[other]].concat();
                    prop_assert_ne!(read(&other), Some(true));
                }
            }
        }
    }
}
