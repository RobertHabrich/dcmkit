//! The packets of a tile (T.800 §B.9, §B.10): what each one has of which code blocks.
//!
//! This is apart from what the data of a code block mean, but for one thing: which coding passes end a
//! segment of it, as each segment has its length in the packet header ([`passes_to_end`]).

use crate::codecs::CodecError;
use crate::codecs::jpeg2000::Jpeg2000Error;
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::coding::TileCoding;
use crate::codecs::jpeg2000::headers::{Quantization, marker, modes};
use crate::codecs::jpeg2000::structure::{Area, Level};
use crate::codecs::jpeg2000::tag_tree::{Node, Shape};

/// The steps that a code block takes in a packet that has anything: the way to it in the tag tree.
const BLOCK_STEPS: u64 = 4;

/// The number of no piece.
const NONE: u32 = u32::MAX;

/// A code block, and what the packets so far have of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Block {
    /// The first and the last of its pieces of data.
    first: u32,
    last: u32,
    /// All its coding passes: at most 874. None if no packet has any of it.
    pub(super) passes: u16,
    /// The bits of the length of a piece, less those for its number of coding passes (T.800 §B.10.7.1), which
    /// are at most 33, in the lowest six bits, and the zero bit planes, at most 291, above: an image has many
    /// code blocks.
    others: u16,
}

impl Block {
    const EMPTY: Self = Self {
        first: NONE,
        last: NONE,
        passes: 0,
        others: 3,
    };

    const fn length_bits(&self) -> u16 {
        self.others & 0x3F
    }

    /// The bit planes that are 0 in all of its coefficients, and not coded.
    pub(super) const fn zero_planes(&self) -> u16 {
        self.others >> 6
    }
}

/// A piece of the data of a code block: what one packet has of one segment of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    /// Where its bytes start in the data of the tile.
    start: usize,
    len: u32,
    next: u32,
    passes: u16,
}

/// A precinct (T.800 §B.6): the code blocks whose data come together in its packets, one for each layer.
#[derive(Debug, Clone, Copy)]
pub(super) struct Precinct {
    /// The layer of the packet that comes next.
    pub(super) next_layer: u16,
    /// What it has of each subband of the resolution level.
    bands: [PrecinctBand; 3],
}

#[derive(Debug, Clone, Copy, Default)]
struct PrecinctBand {
    /// The number of the first of its code blocks, and how many there are across and down.
    first_block: u32,
    blocks: [u32; 2],
    /// The first node of its two tag trees, one after the other.
    first_node: u32,
}

/// A component of a tile.
#[derive(Debug, Clone, Copy)]
pub(super) struct Component<'h> {
    first_level: u32,
    /// The number of its resolution levels.
    pub(super) levels: u8,
    modes: u8,
    /// By how many bit planes its region of interest is shifted.
    region: u8,
    quantization: &'h Quantization<'h>,
}

/// How a component of a tile is cut, and what its packets have.
#[derive(Debug)]
pub(super) struct Packets<'h> {
    pub(super) components: Vec<Component<'h>>,
    /// All resolution levels of all components, each with the number of its first precinct.
    levels: Vec<(Level, u32)>,
    pub(super) precincts: Vec<Precinct>,
    blocks: Vec<Block>,
    nodes: Vec<Node>,
    pieces: Vec<Piece>,
    /// How many packets there are in all, and how many were not read yet.
    pub(super) all: u64,
    pub(super) left: u64,
}

/// Where the packets of a tile are read from.
#[derive(Debug, Clone, Copy)]
pub(super) struct Source<'d> {
    /// The data of the tile, and where the next packet starts.
    pub(super) data: &'d [u8],
    pub(super) at: usize,
    /// The packet headers, if these are apart, and where the next one starts.
    pub(super) headers: Option<&'d [u8]>,
    pub(super) header_at: usize,
}

impl Source<'_> {
    pub(super) fn has_headers_left(&self) -> bool {
        (self.headers).is_some_and(|headers| self.header_at < headers.len())
    }
}

/// What is wrong with a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The data ends within its header.
    MissingHeader,
    /// The data ends within what follows that.
    Missing,
    /// It cannot be as it is.
    Damaged(&'static str),
}

/// Where a packet belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) component: u16,
    pub(super) resolution: u8,
    /// The number of its precinct in the tile.
    pub(super) precinct: u32,
}

/// How many coding passes come up to the next that ends a segment, that one counted, where `done` came
/// before (T.800 Tables D.8 and D.9).
pub(super) const fn passes_to_end(style: u8, done: u16) -> u16 {
    if style & modes::TERMINATE != 0 {
        return 1;
    }
    if style & modes::BYPASS == 0 {
        return u16::MAX;
    }
    match done {
        0..modes::FIRST_BYPASSED => modes::FIRST_BYPASSED - done,
        // The significance propagation and the magnitude refinement pass end together, and the cleanup
        // pass on its own.
        _ if done % 3 == modes::FIRST_BYPASSED % 3 => 2,
        _ => 1,
    }
}

impl<'h> Packets<'h> {
    /// The tile without any of its data.
    pub(super) fn new(coding: &TileCoding<'h>, budget: &mut Budget) -> Result<Self, CodecError> {
        let number = usize::from(coding.components());
        let mut components = budget.room(number)?;
        let mut found = 0;
        for component in 0..coding.components() {
            let style = coding.style(component);
            components.push(Component {
                first_level: found,
                levels: style.levels + 1,
                modes: style.modes,
                region: coding.region(component),
                quantization: coding.quantization(component),
            });
            found += u32::from(style.levels) + 1;
        }
        let mut levels = budget.room(found as usize)?;
        let mut precincts = 0;
        for component in 0..coding.components() {
            let style = coding.style(component);
            for resolution in 0..=style.levels {
                let level = Level::of(&coding.area, style, resolution);
                levels.push((level, u32::try_from(precincts).unwrap_or(u32::MAX)));
                // At most as many as the tile has bytes, as `coding::check` saw.
                precincts += level.precincts.len();
            }
        }
        if precincts > u32::MAX.into() {
            return Err(budget.too_many());
        }
        let mut packets = Self {
            components,
            levels,
            precincts: budget.room(usize::try_from(precincts).unwrap_or(usize::MAX))?,
            blocks: Vec::new(),
            nodes: Vec::new(),
            pieces: Vec::new(),
            all: precincts * u64::from(coding.layers()),
            left: precincts * u64::from(coding.layers()),
        };
        packets.cut(budget)?;
        Ok(packets)
    }

    /// Fills the lists of precincts, code blocks and nodes of tag trees.
    fn cut(&mut self, budget: &mut Budget) -> Result<(), CodecError> {
        let (mut blocks, mut nodes) = (0_u32, 0_u32);
        for (level, _) in &self.levels {
            let [columns, rows] = level.precincts.0;
            for row in rows[0]..rows[1] {
                for column in columns[0]..columns[1] {
                    let mut precinct = Precinct {
                        next_layer: 0,
                        bands: [PrecinctBand::default(); 3],
                    };
                    for (band, part) in level.bands().iter().zip(&mut precinct.bands) {
                        let [across, down] = band
                            .blocks_of([column, row])
                            .sides()
                            // At most 8192: a precinct has 2 to the power of 15 samples a side.
                            .map(|side| u32::try_from(side).unwrap_or(u32::MAX));
                        *part = PrecinctBand {
                            first_block: blocks,
                            blocks: [across, down],
                            first_node: nodes,
                        };
                        // The budget has a limit on the number of all blocks, which `coding::check`
                        // held them against, and a tree has at most 13 nodes more than twice as many.
                        blocks += across * down;
                        nodes += 2 * Shape::of(across, down).len();
                    }
                    self.precincts.push(precinct);
                }
            }
        }
        self.blocks = budget.list(blocks as usize, Block::EMPTY)?;
        self.nodes = budget.list(nodes as usize, Node::default())?;
        Ok(())
    }

    /// The resolution level `resolution` of `component`, and the number of its first precinct.
    pub(super) fn level(&self, component: u16, resolution: u8) -> (&Level, u32) {
        let first = self.components[usize::from(component)].first_level as usize;
        let (level, precinct) = &self.levels[first + usize::from(resolution)];
        (level, *precinct)
    }

    /// Reads the packet that comes next, that of the next layer of its precinct, and goes past it.
    pub(super) fn read(
        &mut self,
        coding: &TileCoding<'_>,
        place: Place,
        source: &mut Source<'_>,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        let result = self.read_packet(place, source, budget);
        self.left -= 1;
        result.map_err(|trouble| match trouble {
            Trouble::Limit(error) => error,
            Trouble::Fault(Fault::MissingHeader) => coding.missing_headers(self.all).into(),
            Trouble::Fault(Fault::Missing) => coding.missing(self.all).into(),
            Trouble::Fault(Fault::Damaged(damage)) => coding
                .damaged(place.component, place.resolution, damage)
                .into(),
        })
    }

    fn read_packet(
        &mut self,
        place: Place,
        source: &mut Source<'_>,
        budget: &mut Budget,
    ) -> Result<(), Trouble> {
        /// The marker EPH (T.800 §A.8.2), and the start of the segment SOP: its marker and its length.
        /// The number of the packet follows (T.800 §A.8.1).
        const EPH: [u8; 2] = [0xFF, marker::EPH];
        const SOP: [u8; 4] = [0xFF, marker::SOP, 0, 4];
        const SOP_LEN: usize = 6;
        let of_packet = self.pieces.len();
        // Either is taken wherever it is, whatever the headers say. A packet header and the data of a code
        // block cannot start so: a byte after FF is below 90 in both.
        let starts_with = |data: &[u8], at: usize, marker: &[u8]| {
            data.get(at..).is_some_and(|rest| rest.starts_with(marker))
        };
        let Source {
            data,
            at,
            headers,
            header_at,
        } = source;
        // SOP is with the data, and EPH with the header, if these are apart.
        let rest = data.get(*at..).unwrap_or_default();
        // With the header elsewhere, what is left of a segment SOP that was cut could be taken for data. It may
        // have a 0 of padding after it.
        let is_whole = rest.len() >= SOP_LEN && rest.starts_with(&SOP);
        let is_cut =
            headers.is_some() && !is_whole && (rest == [0xFF] || rest.starts_with(&SOP[..2]));
        if starts_with(data, *at, &SOP) && !is_cut {
            *at += SOP_LEN;
        }
        let (of_header, header_at) = match headers {
            Some(headers) => (*headers, header_at),
            None => (*data, &mut *at),
        };
        let mut bits = HeaderBits::new(of_header.get(*header_at..).unwrap_or_default());
        self.read_header(place, &mut bits, budget)?;
        *header_at += bits.end()?;
        if starts_with(of_header, *header_at, &EPH) {
            *header_at += EPH.len();
        }
        // The data of the code blocks follow in the order of the header.
        let pieces = &mut self.pieces[of_packet..];
        if is_cut && pieces.iter().any(|piece| piece.len > 0) {
            return Err(Fault::Missing.into());
        }
        let mut of_block = *at;
        for piece in pieces {
            piece.start = *at;
            let end = at.checked_add(piece.len as usize);
            *at = end.filter(|end| *end <= data.len()).ok_or(Fault::Missing)?;
            // The last one of a code block. What a packet has of one does not end in `FF` (T.800 §B.10.7):
            // that is damage, or the first byte of a marker whose other one was cut off.
            if piece.next == NONE {
                if data[of_block..*at].last() == Some(&0xFF) {
                    return Err(
                        Fault::Damaged("what a packet has of a code block ends in FF").into(),
                    );
                }
                of_block = *at;
            }
        }
        Ok(())
    }

    /// Reads the header of the packet (T.800 §B.10.8), and adds what it has to its code blocks.
    fn read_header(
        &mut self,
        place: Place,
        bits: &mut HeaderBits<'_>,
        budget: &mut Budget,
    ) -> Result<(), Trouble> {
        let component = self.components[usize::from(place.component)];
        let level = &self.levels[component.first_level as usize + usize::from(place.resolution)].0;
        let precinct = &mut self.precincts[place.precinct as usize];
        let layer = precinct.next_layer;
        precinct.next_layer += 1;
        if !bits.bit()? {
            return Ok(());
        }
        for (band, part) in level.bands().iter().zip(&precinct.bands) {
            let [across, down] = part.blocks;
            let number = across * down;
            if number == 0 {
                continue;
            }
            budget.step(BLOCK_STEPS * u64::from(number))?;
            let shape = Shape::of(across, down);
            let nodes = &mut self.nodes[part.first_node as usize..][..2 * shape.len() as usize];
            let (inclusion, planes) = nodes.split_at_mut(shape.len() as usize);
            let blocks = &mut self.blocks[part.first_block as usize..][..number as usize];
            let cells = (0..down).flat_map(|row| (0..across).map(move |column| (column, row)));
            for (block, at) in blocks.iter_mut().zip(cells) {
                let is_first = block.passes == 0;
                let is_included = if is_first {
                    // The number of the first layer that has any of it.
                    let first = shape.decode(inclusion, at, layer + 1, || bits.bit())?;
                    first.is_some()
                } else {
                    bits.bit()?
                };
                if !is_included {
                    continue;
                }
                let most = most_planes(component.quantization, band.number(place.resolution))?;
                // Those of a region of interest are above (T.800 Equation H-3): at most 292 then.
                let most = u16::from(most) + u16::from(component.region);
                if is_first {
                    let zero = shape.decode(planes, at, most, || bits.bit())?;
                    let zero = zero.ok_or(Fault::Damaged(
                        "a code block has as many bit planes of 0 as its subband can have",
                    ))?;
                    block.others |= zero << 6;
                }
                let more = u16::from(bits.passes()?);
                let all = block.passes.checked_add(more);
                // The first bit plane has one coding pass, and each other one three (T.800 §D.3).
                let planes = most - block.zero_planes();
                block.passes = all
                    .filter(|all| *all <= 3 * planes - 2)
                    .ok_or(Fault::Damaged(
                        "a code block has more coding passes than its bit planes can have",
                    ))?;
                read_lengths(block, more, component.modes, bits, &mut self.pieces, budget)?;
            }
        }
        Ok(())
    }

    /// The code blocks of the subband `band` of a resolution level that have any data, with the samples of
    /// each: those of `precinct`, which is in this column and row.
    pub(super) fn blocks(
        &self,
        level: &Level,
        precinct: u32,
        cell: [u64; 2],
        band: usize,
    ) -> impl Iterator<Item = (&Block, Area)> {
        let part = self.precincts[precinct as usize].bands[band];
        let band = level.bands()[band];
        let [columns, rows] = band.blocks_of(cell).0;
        let cells = (rows[0]..rows[1])
            .flat_map(move |row| (columns[0]..columns[1]).map(move |column| [column, row]));
        self.blocks[part.first_block as usize..]
            .iter()
            .zip(cells)
            .filter(|(block, _)| block.passes > 0)
            .map(move |(block, cell)| (block, band.block(cell)))
    }

    /// The pieces of the data of a code block, `data` being that of the tile: the bytes of each, and its
    /// number of coding passes.
    pub(super) fn pieces<'d>(
        &self,
        block: &Block,
        data: &'d [u8],
    ) -> impl Iterator<Item = (&'d [u8], u16)> {
        let piece = |number: u32| self.pieces.get(number as usize);
        std::iter::successors(piece(block.first), move |last| piece(last.next)).map(|piece| {
            // `read` saw that they are there.
            let bytes = data.get(piece.start..).unwrap_or_default();
            (&bytes[..bytes.len().min(piece.len as usize)], piece.passes)
        })
    }
}

/// The most bit planes that a coefficient of this subband has (T.800 Equation E-2): at most 37.
pub(super) fn most_planes(
    quantization: &Quantization<'_>,
    subband: usize,
) -> Result<u8, Jpeg2000Error> {
    let step = quantization.step(subband)?;
    let planes = i32::from(quantization.guard_bits) + step.exponent - 1;
    Ok(u8::try_from(planes.max(0)).unwrap_or(u8::MAX))
}

/// Reads the lengths of what the packet has of `block`, which is `more` coding passes, already counted in
/// it (T.800 §B.10.7).
fn read_lengths(
    block: &mut Block,
    mut more: u16,
    modes: u8,
    bits: &mut HeaderBits<'_>,
    pieces: &mut Vec<Piece>,
    budget: &mut Budget,
) -> Result<(), Trouble> {
    const TOO_LONG: Fault = Fault::Damaged("a code block has a length of more than 32 bits");
    while bits.bit()? {
        block.others += 1;
        if block.length_bits() > 32 {
            return Err(TOO_LONG.into());
        }
    }
    let mut done = block.passes - more;
    while more > 0 {
        let passes = more.min(passes_to_end(modes, done));
        let len = u32::from(block.length_bits()) + passes.ilog2();
        if len > 32 {
            return Err(TOO_LONG.into());
        }
        let len = bits.number(len)?;
        let number = u32::try_from(pieces.len())
            .ok()
            .filter(|number| *number != NONE);
        let number = number.ok_or_else(|| budget.too_many())?;
        let piece = Piece {
            start: 0,
            len,
            next: NONE,
            passes,
        };
        budget.push(pieces, piece)?;
        match pieces.get_mut(block.last as usize) {
            Some(last) => last.next = number,
            None => block.first = number,
        }
        block.last = number;
        done += passes;
        more -= passes;
    }
    Ok(())
}

/// Why a packet header cannot be read on: by what it has, or by what it asks for.
enum Trouble {
    Fault(Fault),
    Limit(CodecError),
}

impl From<Fault> for Trouble {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

impl From<CodecError> for Trouble {
    fn from(error: CodecError) -> Self {
        Self::Limit(error)
    }
}

impl From<Jpeg2000Error> for Trouble {
    fn from(error: Jpeg2000Error) -> Self {
        Self::Limit(error.into())
    }
}

/// The bits of a packet header (T.800 §B.10.1): of a byte after `FF`, the highest is stuffed.
struct HeaderBits<'d> {
    data: &'d [u8],
    at: usize,
    byte: u8,
    /// How many bits of `byte` were not read yet.
    left: u8,
}

impl<'d> HeaderBits<'d> {
    const fn new(data: &'d [u8]) -> Self {
        Self {
            data,
            at: 0,
            byte: 0,
            left: 0,
        }
    }

    #[inline]
    fn bit(&mut self) -> Result<bool, Fault> {
        if self.left == 0 {
            self.load()?;
        }
        self.left -= 1;
        Ok(self.byte >> self.left & 1 != 0)
    }

    fn load(&mut self) -> Result<(), Fault> {
        let is_stuffed = self.byte == 0xFF;
        self.byte = *self.data.get(self.at).ok_or(Fault::MissingHeader)?;
        self.at += 1;
        self.left = 8;
        if is_stuffed {
            if self.byte & 0x80 != 0 {
                return Err(Fault::Damaged("a packet header has a marker in it"));
            }
            self.left = 7;
        }
        Ok(())
    }

    /// The next `len` bits, at most 32, as a number.
    fn number(&mut self, len: u32) -> Result<u32, Fault> {
        (0..len).try_fold(0, |number, _| Ok(number << 1 | u32::from(self.bit()?)))
    }

    /// The number of coding passes that a packet has of a code block (T.800 Table B.4): 1 to 164.
    fn passes(&mut self) -> Result<u8, Fault> {
        let mut number = |len| {
            self.number(len)
                .map(|bits| u8::try_from(bits).unwrap_or(u8::MAX))
        };
        for (len, least) in [(1, 1), (1, 2), (2, 3), (5, 6)] {
            let bits = number(len)?;
            if bits + 1 < 1 << len {
                return Ok(least + bits);
            }
        }
        Ok(37 + number(7)?)
    }

    /// Ends the header, and gives how many bytes it has. Its last byte is never `FF`: one with a bit
    /// stuffed follows that.
    fn end(mut self) -> Result<usize, Fault> {
        if self.byte == 0xFF {
            self.load()?;
        }
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: REQ-CODEC-0008
    #[test]
    fn segments_end_where_the_style_says() {
        let ends = |style| {
            let mut done = 0;
            let mut ends = Vec::new();
            while done < 20 {
                done += passes_to_end(style, done).min(20 - done);
                ends.push(done);
            }
            ends
        };
        assert_eq!(ends(0), [20]);
        assert_eq!(ends(!(modes::BYPASS | modes::TERMINATE)), [20]);
        // T.800 Table D.9, whose fifth bit plane starts after 10 passes.
        assert_eq!(ends(modes::BYPASS), [10, 12, 13, 15, 16, 18, 19, 20]);
        let each: Vec<u16> = (1..=20).collect();
        assert_eq!(ends(modes::TERMINATE), each);
        assert_eq!(ends(modes::TERMINATE | modes::BYPASS), each);
    }

    /// The bytes that hold these bits, 1 or 0, as T.800 §B.10.1 has them.
    fn packed(bits: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut bits = bits.bytes().filter(|bit| *bit != b' ').peekable();
        while bits.peek().is_some() {
            let stuffed = bytes.last() == Some(&0xFF);
            let len = if stuffed { 7 } else { 8 };
            let byte = (0..len).fold(0, |byte, _| byte << 1 | u8::from(bits.next() == Some(b'1')));
            bytes.push(byte);
        }
        bytes
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn the_number_of_coding_passes_is_that_of_table_b_4() {
        for (code, passes) in [
            ("0", 1),
            ("10", 2),
            ("1100", 3),
            ("1101", 4),
            ("1110", 5),
            ("1111 00000", 6),
            ("1111 11110", 36),
            ("1111 11111 0000000", 37),
            ("1111 11111 1111111", 164),
        ] {
            let bytes = packed(&format!("{code} 1010"));
            let mut bits = HeaderBits::new(&bytes);
            assert_eq!(bits.passes(), Ok(passes), "{code}");
            assert_eq!(bits.number(4), Ok(0b1010), "{code}");
        }
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn a_header_ends_with_a_whole_byte_that_is_not_ff() {
        let mut bits = HeaderBits::new(&[0xFF, 0x7F, 0xFF]);
        assert_eq!(bits.number(15), Ok(0x7FFF));
        assert_eq!(bits.end(), Ok(2));
        let mut bits = HeaderBits::new(&[0xFF, 0x00, 0x12]);
        assert_eq!(bits.number(8), Ok(0xFF));
        assert_eq!(bits.end(), Ok(2));
        let mut bits = HeaderBits::new(&[0xFF]);
        assert_eq!(bits.number(8), Ok(0xFF));
        assert_eq!(bits.end(), Err(Fault::MissingHeader));
        let mut bits = HeaderBits::new(&[0xFF, 0x91]);
        assert!(matches!(bits.number(9), Err(Fault::Damaged(_))));
    }
}
