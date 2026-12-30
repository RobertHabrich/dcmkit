//! JPEG 2000 codestreams without coded data of any code block, written by hand from T.800 Annex A: how an
//! image is cut is all that such a one says, and all its samples are the middle of their range.

/// An image and how it is cut.
#[derive(Debug, Clone)]
pub(crate) struct Cut {
    pub(crate) size: [u32; 2],
    /// Where the image starts on the reference grid.
    pub(crate) start: [u32; 2],
    pub(crate) tile: [u32; 2],
    /// Where the first tile starts.
    pub(crate) first_tile: [u32; 2],
    pub(crate) components: u16,
    pub(crate) coding: Coding,
    /// Segments for the main header beside SIZ, COD and QCD.
    pub(crate) more: Vec<Vec<u8>>,
    /// The bytes of data of each tile, all 0: each one is a packet without anything.
    pub(crate) data_len: usize,
}

/// The parameters of a segment COD.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Coding {
    pub(crate) layers: u16,
    pub(crate) levels: u8,
    /// The exponents of the sides of a code block, from 2, less that.
    pub(crate) block: u8,
    pub(crate) modes: u8,
    /// The exponents of the sides of each precinct.
    pub(crate) precinct: Option<u8>,
}

impl Cut {
    /// An image of one tile, one component and one layer, with code blocks of 64 by 64 samples, without
    /// a wavelet transformation or precincts.
    pub(crate) fn new(width: u32, height: u32) -> Self {
        Self {
            size: [width, height],
            start: [0; 2],
            tile: [width, height],
            first_tile: [0; 2],
            components: 1,
            coding: Coding {
                layers: 1,
                levels: 0,
                block: 4,
                modes: 0,
                precinct: None,
            },
            more: vec![],
            data_len: 1,
        }
    }

    pub(crate) fn tiles(&self) -> u32 {
        let across = |side: usize| {
            let end = self.start[side] + self.size[side];
            (end - self.first_tile[side]).div_ceil(self.tile[side])
        };
        across(0) * across(1)
    }

    pub(crate) fn main_header(&self) -> Vec<u8> {
        let end = [0, 1].map(|side| self.start[side] + self.size[side]);
        let mut size = vec![0, 0];
        for pair in [end, self.start, self.tile, self.first_tile] {
            size.extend(pair.into_iter().flat_map(u32::to_be_bytes));
        }
        size.extend(self.components.to_be_bytes());
        size.extend([7, 1, 1].repeat(self.components.into()));
        let steps = vec![0x40; 1 + 3 * usize::from(self.coding.levels)];
        [
            vec![0xFF, 0x4F],
            segment(0x51, &size),
            self.coding.segment(),
            segment(0x5C, &[&[0x40], &steps[..]].concat()),
            self.more.concat(),
        ]
        .concat()
    }

    /// The codestream, with one tile-part for each tile.
    pub(crate) fn codestream(&self) -> Vec<u8> {
        let mut all = self.main_header();
        for tile in 0..self.tiles() {
            let tile = u16::try_from(tile).unwrap();
            all.extend(tile_part(tile, (0, 1), &[], &vec![0; self.data_len]));
        }
        all.extend([0xFF, 0xD9]);
        all
    }
}

impl Coding {
    /// The segment COD, for a layer-resolution-component-position progression.
    pub(crate) fn segment(self) -> Vec<u8> {
        let mut parameters = vec![u8::from(self.precinct.is_some()), 0];
        parameters.extend(self.layers.to_be_bytes());
        parameters.push(0);
        parameters.extend(self.style());
        segment(0x52, &parameters)
    }

    /// The segment COC for `component`, one of fewer than 257.
    pub(crate) fn of_component(self, component: u8) -> Vec<u8> {
        let own = u8::from(self.precinct.is_some());
        segment(0x53, &[&[component, own], &self.style()[..]].concat())
    }

    fn style(self) -> Vec<u8> {
        let mut style = vec![self.levels, self.block, self.block, self.modes, 1];
        if let Some(precinct) = self.precinct {
            let levels = usize::from(self.levels) + 1;
            style.extend(vec![precinct << 4 | precinct; levels]);
        }
        style
    }
}

/// A marker segment.
pub(crate) fn segment(marker: u8, parameters: &[u8]) -> Vec<u8> {
    let length = u16::try_from(parameters.len() + 2).unwrap().to_be_bytes();
    [&[0xFF, marker], &length[..], parameters].concat()
}

/// A tile-part of `tile`, that of a number among as many as it states, with these segments in its header.
pub(crate) fn tile_part(tile: u16, (index, of): (u8, u8), header: &[u8], data: &[u8]) -> Vec<u8> {
    let length = u32::try_from(14 + header.len() + data.len()).unwrap();
    let mut parameters = tile.to_be_bytes().to_vec();
    parameters.extend(length.to_be_bytes());
    parameters.extend([index, of]);
    [&segment(0x90, &parameters), header, &[0xFF, 0x93], data].concat()
}
