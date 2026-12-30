//! Writing the bits of a coded image data segment (T.87 §A.1).

use crate::codecs::CodecError;
use crate::codecs::decode::reserve;
use crate::codecs::markers::has_ff;

/// The bits of a coded image data segment, added to a codestream from a whole byte on. After each byte
/// `FF` a bit 0 is stuffed, which makes the byte after it none that a marker could have.
#[derive(Debug)]
pub(super) struct BitWriter<'c> {
    codestream: &'c mut Vec<u8>,
    /// The bits that are not in the codestream yet are the lowest ones, the last of them the least
    /// significant.
    buffer: u64,
    /// How many there are: below 32 between two calls.
    held: u32,
    /// Whether the last byte that was written is `FF`.
    after_ff: bool,
}

impl<'c> BitWriter<'c> {
    /// The most bits that go into it at once.
    pub(super) const MOST: u32 = 32;

    pub(super) fn new(codestream: &'c mut Vec<u8>) -> Self {
        Self {
            codestream,
            buffer: 0,
            held: 0,
            after_ff: false,
        }
    }

    /// Makes room for `bits` more, and all that comes with them, so that adding them allocates
    /// nothing.
    pub(super) fn reserve(&mut self, bits: usize) -> Result<(), CodecError> {
        // A byte has at least 7 of them. Those held take 5 more at most.
        reserve(self.codestream, bits / 7 + 8)
    }

    /// Adds the `len` lowest bits of `bits`, whose others are 0, the most significant first: at most
    /// [`MOST`](Self::MOST).
    #[inline]
    pub(super) fn put(&mut self, bits: u32, len: u32) {
        debug_assert!(len <= Self::MOST && u64::from(bits) >> len == 0);
        self.buffer = self.buffer << len | u64::from(bits);
        self.held += len;
        if self.held >= 32 {
            self.write();
        }
    }

    /// Adds `len` bits 0.
    pub(super) fn zeros(&mut self, mut len: u32) {
        while len > Self::MOST {
            self.put(0, Self::MOST);
            len -= Self::MOST;
        }
        self.put(0, len);
    }

    /// Writes the bits held, 32 to 63, but for fewer than 32.
    #[inline]
    fn write(&mut self) {
        let next = self.buffer >> (self.held - 32) & u64::from(u32::MAX);
        if self.after_ff || has_ff(next) {
            self.write_by_byte();
        } else {
            self.held -= 32;
            let [_, _, _, _, bytes @ ..] = next.to_be_bytes();
            self.codestream.extend(bytes);
        }
    }

    fn write_by_byte(&mut self) {
        loop {
            // The first bit after a byte `FF` is stuffed.
            let len = if self.after_ff { 7 } else { 8 };
            if self.held < len {
                return;
            }
            self.held -= len;
            self.byte(self.buffer >> self.held, len);
        }
    }

    /// Writes a byte of the `len` lowest of `bits`.
    fn byte(&mut self, bits: u64, len: u32) {
        let [byte, ..] = (bits & ((1 << len) - 1)).to_le_bytes();
        self.codestream.push(byte);
        self.after_ff = byte == 0xFF;
    }

    /// Ends the segment: the last byte is filled up with bits 0, and is not `FF`, as one that is has the
    /// stuffed bit after it, and so another byte.
    pub(super) fn finish(mut self) {
        self.write_by_byte();
        if self.held > 0 || self.after_ff {
            let len = if self.after_ff { 7 } else { 8 };
            self.byte(self.buffer << (len - self.held), len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BitWriter;

    fn written(numbers: &[(u32, u32)]) -> Vec<u8> {
        let mut codestream = vec![0xFF];
        let mut bits = BitWriter::new(&mut codestream);
        bits.reserve(numbers.iter().map(|(_, len)| *len as usize).sum())
            .unwrap();
        for (number, len) in numbers {
            bits.put(*number, *len);
        }
        bits.finish();
        codestream.split_off(1)
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn a_bit_is_stuffed_after_each_byte_ff() {
        // By hand: 16 bits 1 are FF, a 0 and seven, a last one and seven that pad.
        assert_eq!(written(&[(0xFFFF, 16)]), [0xFF, 0x7F, 0x80]);
        // Wherever they are, in the bits of a word and across two.
        assert_eq!(
            written(&[(0x0102_03FF, 32), (0x8000_0000, 32)]),
            [1, 2, 3, 0xFF, 0x40, 0, 0, 0, 0]
        );
        assert_eq!(written(&[(1, 4), (0x0FF0_0000, 32)]), [0x10, 0xFF, 0, 0, 0]);
        // The bytes before the segment are not its own.
        assert_eq!(written(&[(0x80, 8)]), [0x80]);
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn a_last_byte_ff_has_one_after_it() {
        assert_eq!(written(&[(0xFF, 8)]), [0xFF, 0]);
        assert_eq!(written(&[(0x01FF, 16)]), [1, 0xFF, 0]);
        assert_eq!(written(&[(0x7F, 7)]), [0xFE]);
        assert_eq!(written(&[]), [0_u8; 0]);
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn zeros_can_be_more_than_go_at_once() {
        let mut codestream = Vec::new();
        let mut bits = BitWriter::new(&mut codestream);
        bits.zeros(0);
        bits.zeros(47);
        bits.put(1, 1);
        bits.zeros(64);
        bits.put(1, 1);
        bits.finish();
        let mut expected = [0; 15];
        expected[5] = 1;
        expected[14] = 0x80;
        assert_eq!(codestream, expected);
    }
}
