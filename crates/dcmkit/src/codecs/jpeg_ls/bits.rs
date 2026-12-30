//! The bits of a coded image data segment (T.87 §A.1, §C.1.2).

use crate::codecs::markers::has_ff;

/// The bits of the coded image data segment that starts at a byte of a codestream: up to the next
/// marker, a byte `FF` in it with a byte from `80` on after it. Of a byte after any other `FF`, the
/// first bit is stuffed, and not one of them.
///
/// So a segment cannot end in a byte `FF`: one with a bit stuffed follows it. Some encoders leave that
/// out, and the byte looks like one that fills up to the marker. Where one follows the data, it is
/// given as its last byte, and [`End::unstuffed`] says whether its bits were taken.
#[derive(Debug, Clone)]
pub(super) struct Bits<'c> {
    codestream: &'c [u8],
    start: usize,
    /// Where the bytes are that are not in `buffer` yet.
    at: usize,
    /// Whether the last byte that was read is `FF`.
    after_ff: bool,
    /// The next bits, from the most significant one on, and 0 after them.
    buffer: u64,
    /// How many of `buffer` there are.
    left: u32,
}

/// Where a segment ends, and what of it was not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct End {
    /// Where the marker after it is, with the bytes that fill up to it, or the end of the codestream.
    pub(super) at: usize,
    /// The whole bytes not used: without the one that has to follow a byte `FF`, and without one
    /// before the end of the codestream, which may pad it.
    pub(super) unused: usize,
    /// Whether bits were taken of a last byte `FF` that has no byte after it.
    pub(super) unstuffed: bool,
}

impl<'c> Bits<'c> {
    /// The fewest bits that [`peek`](Self::peek) has, unless the segment ends.
    const AHEAD: u32 = 32;

    pub(super) fn new(codestream: &'c [u8], at: usize) -> Self {
        Self {
            codestream,
            start: at,
            at,
            after_ff: false,
            buffer: 0,
            left: 0,
        }
    }

    /// The next bits, from the most significant one on, and 0 after them; and how many there are: at
    /// least [`AHEAD`](Self::AHEAD), or all.
    #[inline]
    pub(super) fn peek(&mut self) -> (u64, u32) {
        if self.left < Self::AHEAD {
            self.fill();
        }
        (self.buffer, self.left)
    }

    /// As [`peek`](Self::peek), but at least 57.
    #[inline]
    pub(super) fn peek_long(&mut self) -> (u64, u32) {
        self.fill();
        (self.buffer, self.left)
    }

    /// Goes past the next `len` bits, fewer than 64 and at most as many as there were at the last
    /// peek.
    #[inline]
    pub(super) fn skip(&mut self, len: u32) {
        debug_assert!(len <= self.left);
        self.buffer <<= len;
        self.left -= len;
    }

    /// The byte that the next bit is in, or the end of the segment, at the last peek.
    pub(super) fn position(&self) -> usize {
        let (at, rest) = self.back();
        if rest > 0 { at - 1 } else { at }
    }

    #[inline]
    fn fill(&mut self) {
        let next = self.codestream.get(self.at..).unwrap_or_default();
        if let Some(bytes) = next.first_chunk()
            && !self.after_ff
        {
            let bytes = u64::from_be_bytes(*bytes);
            if !has_ff(bytes) {
                let len = (64 - self.left) / 8;
                if len > 0 {
                    self.buffer |= (bytes >> (64 - 8 * len) << (64 - 8 * len)) >> self.left;
                    self.left += 8 * len;
                    self.at += len as usize;
                }
                return;
            }
        }
        self.fill_by_byte();
    }

    fn fill_by_byte(&mut self) {
        while self.left <= 56 {
            let next = self.codestream.get(self.at..).unwrap_or_default();
            let byte = match (next, self.after_ff) {
                // The end or a marker. `FF FF` is none: the first may be data.
                ([], _) | ([0x80..=0xFF, ..], true) | ([0xFF, 0x80..=0xFE, ..], false) => return,
                ([byte, ..], _) => *byte,
            };
            let bits = if self.after_ff { 7 } else { 8 };
            self.buffer |= u64::from(byte) << (64 - bits) >> self.left;
            self.left += bits;
            self.at += 1;
            self.after_ff = byte == 0xFF;
        }
    }

    /// Where the first byte is of which no bit was used, or the end of the segment, and how many bits
    /// are left of the one before it.
    fn back(&self) -> (usize, u32) {
        let (mut at, mut left) = (self.at, self.left);
        loop {
            let bits = match self.codestream.get(self.start..at) {
                Some([.., 0xFF, _]) => 7,
                Some([_, ..]) => 8,
                // As many as are left were read.
                _ => return (at, 0),
            };
            if left < bits {
                return (at, left);
            }
            left -= bits;
            at -= 1;
        }
    }

    /// Goes to the end of the segment.
    pub(super) fn end(self) -> End {
        let (from, _) = self.back();
        let at = next_marker(self.codestream, from);
        let after_ff = from > self.start && self.codestream.get(from - 1) == Some(&0xFF);
        let required = usize::from(after_ff && from < at);
        let padding = usize::from(at == self.codestream.len());
        End {
            at,
            unused: (at - from).saturating_sub(required + padding),
            unstuffed: after_ff && from == at,
        }
    }
}

/// Where the next marker is in `codestream` from byte `at` on, which is in a coded segment or at its
/// end: the first `FF` with a byte from `80` on after it. If there is none, the length of the
/// codestream, also where the last byte is `FF`, which is no marker by itself.
pub(super) fn next_marker(codestream: &[u8], mut at: usize) -> usize {
    while let Some(next) = codestream.get(at..) {
        match next.iter().position(|byte| *byte == 0xFF) {
            Some(before) => match next.get(before + 1) {
                Some(..0x80) => at += before + 2,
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
    use super::*;

    /// Reads `lens` bits after each other, and where it ends.
    fn read(codestream: &[u8], lens: &[u32]) -> (Vec<u64>, End) {
        let mut bits = Bits::new(codestream, 0);
        let numbers = lens.iter().map(|len| {
            let (next, left) = bits.peek();
            assert!(left >= *len);
            bits.skip(*len);
            next >> (64 - len)
        });
        let numbers = numbers.collect();
        (numbers, bits.end())
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn a_bit_is_stuffed_after_a_byte_ff() {
        let (numbers, end) = read(&[0xFF, 0x7F, 0xFF, 0x00, 0xFF, 0xD9], &[15, 8, 7]);
        assert_eq!(numbers, [0x7FFF, 0xFF, 0]);
        let expected = End {
            at: 4,
            unused: 0,
            unstuffed: false,
        };
        assert_eq!(end, expected);
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn the_end_is_the_marker_after_the_data() {
        let end = |at, unused, unstuffed| End {
            at,
            unused,
            unstuffed,
        };
        // The byte after a last FF is needed, whether bits of it are or not.
        assert_eq!(read(&[0xFF, 0x00, 0xFF, 0xD9], &[8]).1, end(2, 0, false));
        // Without it, the FF is data if bits of it are taken, or else fills up to the marker.
        assert_eq!(read(&[1, 0xFF, 0xFF, 0xD9], &[9]).1, end(2, 0, true));
        assert_eq!(read(&[1, 0xFF, 0xFF, 0xD9], &[8]).1, end(1, 0, false));
        // Of the bytes left over, one before the end of the codestream may pad it.
        assert_eq!(read(&[1, 2, 3, 0xFF, 0xD9], &[3]).1, end(3, 2, false));
        assert_eq!(read(&[1, 2, 3], &[3]).1, end(3, 1, false));
        assert_eq!(read(&[], &[]).1, end(0, 0, false));
    }
}
