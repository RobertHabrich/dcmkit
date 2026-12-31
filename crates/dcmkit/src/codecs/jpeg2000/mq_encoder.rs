//! The arithmetic encoder (T.800 §C.2).

use crate::codecs::jpeg2000::contexts::INITIAL;
use crate::codecs::jpeg2000::mq::Contexts;

/// The arithmetic encoder of a code block, whose data are one segment.
///
/// The registers are those of T.800 §C.2.1: the interval in the lower 16 bits of its own, and the code
/// register with 16 bits for the lower end of the interval, three spacer bits, the byte that comes next, and a
/// bit for the carry.
#[derive(Debug)]
pub(super) struct ArithmeticEncoder<'e> {
    contexts: &'e mut Contexts,
    /// The data so far, after a byte that is none of them: a carry can go into the last byte, and never
    /// comes to the first.
    bytes: &'e mut Vec<u8>,
    interval: u32,
    code: u32,
    /// By how many bits the code register is shifted until its next byte is out: at least 1.
    left: u32,
}

/// Where the carry is in the code register.
const CARRY: u32 = 1 << 27;

impl<'e> ArithmeticEncoder<'e> {
    /// The encoder of a segment (T.800 Figure C.10), with the contexts as at first. What was in the two is
    /// written over.
    pub(super) fn new(contexts: &'e mut Contexts, bytes: &'e mut Vec<u8>) -> Self {
        *contexts = INITIAL;
        bytes.clear();
        bytes.push(0);
        Self {
            contexts,
            bytes,
            interval: 0x8000,
            code: 0,
            left: 12,
        }
    }

    /// Encodes a decision in the context of this number (T.800 Figures C.3 to C.7).
    #[inline]
    pub(super) fn encode(&mut self, context: usize, decision: bool) {
        let state = self.contexts[context];
        let probability = state.estimate();
        // It stays above 0: the interval is at least 0x8000, and no probability is over 0x5601.
        self.interval -= probability;
        let is_more = decision == state.symbol();
        if is_more && self.interval & 0x8000 != 0 {
            self.code += probability;
            return;
        }
        // The less probable symbol has the lower part of the interval, unless that is the larger one.
        if is_more == (self.interval < probability) {
            self.interval = probability;
        } else {
            self.code += probability;
        }
        self.contexts[context] = if is_more {
            state.after_more()
        } else {
            state.after_less()
        };
        self.renormalize();
    }

    /// Makes the interval at least half of its register (T.800 Figure C.8).
    #[inline]
    fn renormalize(&mut self) {
        let mut shift = self.interval.leading_zeros() - 16;
        self.interval <<= shift;
        while shift >= self.left {
            self.code <<= self.left;
            shift -= self.left;
            self.put();
        }
        self.code <<= shift;
        self.left -= shift;
    }

    /// Puts out the next byte (T.800 Figure C.9). After `FF`, it has one bit less, for a carry.
    fn put(&mut self) {
        let Some(last) = self.bytes.last_mut() else {
            return;
        };
        if *last != 0xFF && self.code & CARRY != 0 {
            *last += 1;
            self.code ^= CARRY;
        }
        let (below, left) = if *last == 0xFF { (20, 7) } else { (19, 8) };
        let [byte, ..] = (self.code >> below).to_le_bytes();
        self.bytes.push(byte);
        self.code &= (1 << below) - 1;
        self.left = left;
    }

    /// Ends the segment (T.800 Figures C.11 and C.12), and gives its data. They do not end in `FF`, which is
    /// what the decoder has after them.
    pub(super) fn finish(mut self) -> &'e [u8] {
        let end = self.code + self.interval;
        self.code |= 0xFFFF;
        if self.code >= end {
            self.code -= 0x8000;
        }
        for _ in 0..2 {
            self.code <<= self.left;
            self.put();
        }
        match self.bytes.as_slice() {
            [_, data @ .., 0xFF] | [_, data @ ..] => data,
            [] => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::codecs::jpeg2000::mq::encoder::Encoder;
    use crate::codecs::jpeg2000::mq::{ArithmeticDecoder, Decisions as _};

    const MANY: usize = if cfg!(miri) { 120 } else { 3000 };

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

        /// The data are those of the encoder that the tests of the decoder have, which goes by the figures of
        /// the standard step by step, and give the decisions back. Rare ones in each context make all
        /// estimates come up.
        // Covers: REQ-CODEC-0008
        #[test]
        fn decisions_are_encoded_as_the_standard_has_it(
            decisions in prop::collection::vec((0_usize..19, 0_u8..100), 0..MANY),
            rare in 0_u8..60,
        ) {
            let decisions = (decisions.into_iter())
                .map(|(context, chance)| (context, (chance < rare) != (context % 2 == 0)));
            let decisions: Vec<(usize, bool)> = decisions.collect();
            let mut expected = Encoder::new();
            let (mut contexts, mut bytes) = (INITIAL, vec![1, 2, 3]);
            let mut encoder = ArithmeticEncoder::new(&mut contexts, &mut bytes);
            for (context, decision) in &decisions {
                expected.encode(*context, *decision);
                encoder.encode(*context, *decision);
            }
            let data = encoder.finish();
            prop_assert_ne!(data.last(), Some(&0xFF));
            prop_assert_eq!(data, expected.flush());

            let mut contexts = INITIAL;
            let mut decoder = ArithmeticDecoder::new(&mut contexts, data);
            for (context, decision) in &decisions {
                prop_assert_eq!(decoder.decide(*context), *decision);
            }
        }
    }
}
