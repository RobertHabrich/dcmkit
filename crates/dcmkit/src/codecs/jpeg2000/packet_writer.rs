//! Writing the packets of an image of one layer (T.800 §B.9, §B.10).

use crate::codecs::CodecError;
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::tag_tree::{Node, Shape};

/// An encoded code block, whose data are those of all of them from `start` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) start: usize,
    pub(super) len: u32,
    /// The bit planes that are coded, of which there are none if all coefficients are 0.
    pub(super) planes: u8,
}

/// What a packet has of a subband: how many code blocks across and down, these row by row, and the most bit
/// planes that a coefficient can have there.
#[derive(Debug, Clone, Copy)]
pub(super) struct PacketBand<'b> {
    pub(super) sides: [u32; 2],
    pub(super) blocks: &'b [Block],
    pub(super) most_planes: u8,
}

/// The bits of a packet header (T.800 §B.10.1): the byte after `FF` has seven, below a 0.
#[derive(Debug)]
struct HeaderBits<'w> {
    bytes: &'w mut Vec<u8>,
    byte: u8,
    /// How many bits the next byte still takes.
    left: u8,
}

impl<'w> HeaderBits<'w> {
    const fn new(bytes: &'w mut Vec<u8>) -> Self {
        Self {
            bytes,
            byte: 0,
            left: 8,
        }
    }

    fn put(&mut self, bit: bool) {
        self.left -= 1;
        self.byte |= u8::from(bit) << self.left;
        if self.left == 0 {
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            self.bytes.push(self.byte);
            self.byte = 0;
        }
    }

    /// The lowest `len` bits of `number`, from the highest one on.
    fn number(&mut self, number: u32, len: u32) {
        for at in (0..len).rev() {
            self.put(number >> at & 1 != 0);
        }
    }

    /// The number of coding passes (T.800 Table B.4), from 1 to 164.
    fn passes(&mut self, passes: u32) {
        match passes {
            ..=1 => self.number(0, 1),
            2 => self.number(0b10, 2),
            3..=5 => self.number(0b1100 | (passes - 3), 4),
            6..=36 => self.number(0b1111 << 5 | (passes - 6), 9),
            _ => self.number(0b1_1111_1111 << 7 | (passes - 37), 16),
        }
    }

    /// Ends the header at a whole byte, which is not `FF`.
    fn finish(self) {
        // After `FF`, there is a byte at any rate.
        if self.left < 8 {
            self.bytes.push(self.byte);
        }
    }
}

/// Adds a packet to `packets`: its header, and the data of its code blocks, which are parts of `data`.
///
/// The memory is that of two tag trees for each subband, and of the packet itself.
pub(super) fn write(
    packets: &mut Vec<u8>,
    bands: &[PacketBand<'_>],
    data: &[u8],
    budget: &mut Budget,
) -> Result<(), CodecError> {
    let mut bits = HeaderBits::new(packets);
    let is_there = |block: &Block| block.planes > 0;
    let has_any = (bands.iter()).any(|band| band.blocks.iter().any(is_there));
    bits.put(has_any);
    if !has_any {
        bits.finish();
        return Ok(());
    }
    for band in bands {
        let [across, down] = band.sides;
        let shape = Shape::of(across, down);
        let nodes = shape.len() as usize;
        let in_use = budget.in_use();
        // The first layer that a code block is in: the one there is, or none.
        let mut layers = budget.list(nodes, 1_u16)?;
        let mut zeros = budget.list(nodes, 0_u16)?;
        for ((layer, zero), block) in layers.iter_mut().zip(&mut zeros).zip(band.blocks) {
            *layer = u16::from(!is_there(block));
            *zero = band.most_planes.saturating_sub(block.planes).into();
        }
        shape.fill(&mut layers);
        shape.fill(&mut zeros);
        let mut layers_said = budget.list(nodes, Node::default())?;
        let mut zeros_said = budget.list(nodes, Node::default())?;
        let cells = (0..down).flat_map(|row| (0..across).map(move |column| (column, row)));
        for (block, cell) in band.blocks.iter().zip(cells) {
            shape.encode(&layers, &mut layers_said, cell, 1, |bit| bits.put(bit));
            if !is_there(block) {
                continue;
            }
            let put = |bit| bits.put(bit);
            shape.encode(&zeros, &mut zeros_said, cell, u16::MAX, put);
            let passes = 3 * u32::from(block.planes) - 2;
            bits.passes(passes);
            // The length has as many bits as this, which starts at 3, and those for the coding passes (T.800
            // Equation B-19).
            let needed = u32::BITS - block.len.leading_zeros();
            let for_passes = passes.ilog2();
            let state = needed.saturating_sub(for_passes).max(3);
            for _ in 3..state {
                bits.put(true);
            }
            bits.put(false);
            bits.number(block.len, state + for_passes);
        }
        budget.release(in_use);
    }
    bits.finish();
    for block in bands.iter().flat_map(|band| band.blocks) {
        let bytes = data.get(block.start..).unwrap_or_default();
        packets.extend_from_slice(&bytes[..bytes.len().min(block.len as usize)]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The packets of the example of T.800 §J.10.2, whose headers its Tables J.20 and J.21 have bit by bit.
    // Covers: REQ-CODEC-0008
    #[test]
    fn the_packets_of_the_example_of_the_standard_are_written() {
        let data = [0x01, 0x8F, 0x0D, 0xC8, 0x75, 0x5D, 0x0F, 0xB1, 0x76];
        let block = |start, len, planes| Block { start, len, planes };
        let (first, second) = ([block(0, 6, 6)], [block(6, 3, 3)]);
        let empty = PacketBand {
            sides: [0; 2],
            blocks: &[],
            most_planes: 10,
        };
        let one = |blocks, most_planes| PacketBand {
            sides: [1; 2],
            blocks,
            most_planes,
        };
        let (mut packets, mut budget) = (vec![], Budget::new(0));
        write(&mut packets, &[one(&first, 9)], &data, &mut budget).unwrap();
        // The image has one column, so only the subband that is high-pass by rows has coefficients.
        let bands = [empty, one(&second, 10), empty];
        write(&mut packets, &bands, &data, &mut budget).unwrap();
        let expected = [
            0xC7, 0xD4, 0x0C, 0x01, 0x8F, 0x0D, 0xC8, 0x75, 0x5D, 0xC0, 0x7C, 0x21, 0x80, 0x0F,
            0xB1, 0x76,
        ];
        assert_eq!(packets, expected);
        assert_eq!(budget.in_use(), 0);
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn a_packet_without_data_is_one_byte_of_0() {
        let block = Block {
            start: 0,
            len: 0,
            planes: 0,
        };
        let band = PacketBand {
            sides: [2, 1],
            blocks: &[block; 2],
            most_planes: 9,
        };
        let mut packets = vec![];
        write(&mut packets, &[band], &[], &mut Budget::new(0)).unwrap();
        assert_eq!(packets, [0]);
    }

    /// T.800 Table B.4.
    // Covers: REQ-CODEC-0008
    #[test]
    fn the_number_of_coding_passes_is_that_of_table_b_4() {
        for (passes, expected) in [
            (1, [0b0000_0000, 0, 0]),
            (2, [0b1000_0000, 0, 0]),
            (3, [0b1100_0000, 0, 0]),
            (5, [0b1110_0000, 0, 0]),
            (6, [0b1111_0000, 0, 0]),
            (36, [0b1111_1111, 0, 0]),
            (37, [0b1111_1111, 0b0100_0000, 0]),
            (164, [0b1111_1111, 0b0111_1111, 0b1000_0000]),
        ] {
            let mut bytes = vec![];
            let mut bits = HeaderBits::new(&mut bytes);
            bits.passes(passes);
            bits.finish();
            bytes.resize(3, 0);
            assert_eq!(bytes, expected, "{passes}");
        }
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn a_header_does_not_end_in_ff() {
        for (ones, expected) in [
            (8, &[0xFF, 0][..]),
            (15, &[0xFF, 0x7F]),
            (16, &[0xFF, 0x7F, 0x80]),
        ] {
            let mut bytes = vec![];
            let mut bits = HeaderBits::new(&mut bytes);
            for _ in 0..ones {
                bits.put(true);
            }
            bits.finish();
            assert_eq!(bytes, expected);
        }
    }
}
