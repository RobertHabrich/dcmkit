//! The bits of an entropy-coded segment (T.81 §B.1.1.5, §F.2.2.5).

/// The bits of the entropy-coded segment that starts at a byte of a codestream: up to the next
/// marker, a byte `FF` in it without the 0 that is stuffed after it.
#[derive(Debug)]
pub(super) struct Bits<'c> {
    codestream: &'c [u8],
    start: usize,
    /// Where the bytes are that are not in `buffer` yet.
    at: usize,
    /// The next bits, from the most significant one on, and 0 after them.
    buffer: u64,
    /// How many of `buffer` there are.
    left: u32,
}

/// Where a segment ends, and what of it was not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct End {
    /// Where the marker after it is, or the end of the codestream.
    pub(super) at: usize,
    /// The whole bytes not used: without one before the end of the codestream, which may pad it.
    pub(super) unused: usize,
}

impl<'c> Bits<'c> {
    /// The fewest bits that [`peek`](Self::peek) has, unless the segment ends.
    pub(super) const AHEAD: u32 = 32;

    pub(super) fn new(codestream: &'c [u8], at: usize) -> Self {
        Self {
            codestream,
            start: at,
            at,
            buffer: 0,
            left: 0,
        }
    }

    /// The next bits, from the most significant one on: at least [`AHEAD`](Self::AHEAD), or all
    /// there are and 0 after them.
    #[inline]
    pub(super) fn peek(&mut self) -> u64 {
        if self.left < Self::AHEAD {
            self.fill();
        }
        self.buffer
    }

    /// Whether there are `len` more bits, at most [`AHEAD`](Self::AHEAD), at the last call of
    /// [`peek`](Self::peek).
    pub(super) fn has(&self, len: u32) -> bool {
        len <= self.left
    }

    /// Goes past the next `len` bits, at most [`AHEAD`](Self::AHEAD). `false` if there are not as
    /// many: then it stays where it is.
    #[inline]
    #[must_use]
    pub(super) fn skip(&mut self, len: u32) -> bool {
        if len > self.left {
            return false;
        }
        self.buffer <<= len;
        self.left -= len;
        true
    }

    /// Whether no bits are left but such as pad the last byte: fewer than 8, all of them 1.
    pub(super) fn only_padding(&self) -> bool {
        self.left < 8 && self.buffer.leading_ones() == self.left
    }

    /// Where the next bit is, or the end of the segment: up to the last call of
    /// [`peek`](Self::peek), it is in the buffer.
    pub(super) fn position(&self) -> usize {
        self.back(self.left.div_ceil(8))
    }

    fn fill(&mut self) {
        let next = self.codestream.get(self.at..).unwrap_or_default();
        if let Some(bytes) = next.first_chunk() {
            let bytes = u64::from_be_bytes(*bytes);
            if !has_ff(bytes) {
                // At least the 4 bytes that `peek` needs, as fewer than 32 bits are left.
                let len = (64 - self.left) / 8;
                self.buffer |= (bytes >> (64 - 8 * len) << (64 - 8 * len)) >> self.left;
                self.left += 8 * len;
                self.at += len as usize;
                return;
            }
        }
        for _ in 0..(64 - self.left) / 8 {
            let next = self.codestream.get(self.at..).unwrap_or_default();
            let (byte, len) = match next {
                [0xFF, 0, ..] => (0xFF, 2),
                [] | [0xFF, ..] => return,
                [byte, ..] => (*byte, 1),
            };
            self.buffer |= u64::from(byte) << (56 - self.left);
            self.left += 8;
            self.at += len;
        }
    }

    /// Where the byte is that was put into the buffer `bytes` before the last one, at most 8.
    fn back(&self, bytes: u32) -> usize {
        (0..bytes).fold(self.at, |at, _| {
            match self.codestream.get(self.start..at) {
                Some([.., 0xFF, 0]) => at - 2,
                // As many as asked for were read.
                _ => at.saturating_sub(1),
            }
        })
    }

    /// Goes to the end of the segment.
    pub(super) fn end(self) -> End {
        let from = self.back(self.left / 8);
        let at = next_marker(self.codestream, self.at);
        let padding = usize::from(at == self.codestream.len());
        End {
            at,
            unused: (at - from).saturating_sub(padding),
        }
    }
}

/// Whether one of the bytes of `word` is `FF`.
#[inline]
fn has_ff(word: u64) -> bool {
    const ONES: u64 = 0x0101_0101_0101_0101;
    // The usual test for a byte that is 0: only that one borrows and had its top bit clear.
    let zero = !word;
    zero.wrapping_sub(ONES) & !zero & (ONES << 7) != 0
}

/// Where the next marker is in `codestream` from byte `at` on, which is in an entropy-coded segment
/// or at its end: the first `FF` without a stuffed 0 after it. If there is none, the length of the
/// codestream, also where the last byte is `FF`, which is no marker by itself.
pub(super) fn next_marker(codestream: &[u8], mut at: usize) -> usize {
    while let Some(next) = codestream.get(at..) {
        match next.iter().position(|byte| *byte == 0xFF) {
            Some(before) => match next.get(before + 1) {
                Some(0) => at += before + 2,
                Some(_) => return at + before,
                None => break,
            },
            None => break,
        }
    }
    codestream.len()
}

#[cfg(test)]
mod tests {
    use super::{Bits, End, has_ff, next_marker};

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_byte_ff_is_found_wherever_it_is() {
        for at in 0..8 {
            for other in [0x00, 0x01, 0x7F, 0x80, 0xFE] {
                let mut bytes = [other; 8];
                assert!(!has_ff(u64::from_be_bytes(bytes)));
                bytes[at] = 0xFF;
                assert!(has_ff(u64::from_be_bytes(bytes)));
            }
        }
    }

    /// Whatever the steps, the bits are those of the bytes without the stuffed ones, and the
    /// position is that of the byte the next bit is in.
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_bits_are_those_of_the_segment() {
        let segment = [
            0x12, 0xFF, 0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0xFF,
            0x00, 0xA5,
        ];
        let data: Vec<(usize, u8)> = segment
            .iter()
            .enumerate()
            .filter(|(at, byte)| **byte != 0 || *at == 0 || segment[at - 1] != 0xFF)
            .map(|(at, byte)| (at, *byte))
            .collect();
        let expected: Vec<(usize, u64)> = data
            .iter()
            .flat_map(|(at, byte)| {
                (0..8)
                    .rev()
                    .map(move |bit| (*at, u64::from(byte >> bit & 1)))
            })
            .collect();
        for tail in [
            &[][..],
            &[0xFF, 0xD9],
            &[0xFF, 0xFF, 0xD9, 0, 0, 0, 0, 0, 0],
        ] {
            let codestream = [&segment[..], tail].concat();
            for step in 1..=32 {
                let mut bits = Bits::new(&codestream, 0);
                for bit in expected.chunks_exact(step) {
                    let next = bits.peek();
                    assert_eq!(bits.position(), bit[0].0);
                    let value = bit.iter().fold(0, |value, (_, bit)| value << 1 | bit);
                    assert_eq!(next >> (64 - step), value);
                    assert!(bits.skip(step.try_into().unwrap()));
                }
                let rest = expected.len() % step;
                bits.peek();
                assert!(!bits.skip(u32::try_from(rest).unwrap() + 1));
                assert!(bits.skip(rest.try_into().unwrap()));
                assert_eq!(bits.position(), segment.len());
                let end = End {
                    at: segment.len(),
                    unused: 0,
                };
                assert_eq!(bits.end(), end);
            }
        }
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn what_is_not_used_is_counted_in_bytes_of_the_codestream() {
        let codestream = [0xAA, 0xFF, 0x00, 0xBB, 0xFF, 0x00, 0xFF, 0xD9];
        for (used, unused) in [(0, 6), (1, 5), (8, 5), (9, 3), (16, 3), (24, 2), (25, 0)] {
            let mut bits = Bits::new(&codestream, 0);
            bits.peek();
            assert!(bits.skip(used));
            assert_eq!(bits.end(), End { at: 6, unused });
        }
        // Without a marker, one byte may be the padding of the fragment.
        let mut bits = Bits::new(&codestream[..4], 0);
        bits.peek();
        assert_eq!(bits.end(), End { at: 4, unused: 3 });
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn the_next_marker_is_no_stuffed_byte() {
        assert_eq!(next_marker(&[1, 0xFF, 0, 0xFF, 0xD0], 0), 3);
        assert_eq!(next_marker(&[1, 0xFF, 0, 0xFF, 0xD0], 2), 3);
        assert_eq!(next_marker(&[1, 0xFF, 0, 0xFF], 0), 4);
        assert_eq!(next_marker(&[1, 0xFF, 0], 3), 3);
    }
}
