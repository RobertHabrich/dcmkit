//! How a tile is coded, by all headers together, and what its packets are by that alone.

use crate::codecs::decode::count;
use crate::codecs::jpeg2000::Jpeg2000Error;
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::headers::{
    Coding, MainHeader, Order, Parameters, Progression, Quantization, Style, Tile, TileParts,
};
use crate::codecs::jpeg2000::packed::{Packed, Pieces};
use crate::codecs::jpeg2000::structure::{Area, Level};

/// The steps that a resolution level of a component of a tile takes, to work out how it is cut and to put
/// it together.
const LEVEL_STEPS: u64 = 8;

/// A tile, and what the headers say of it.
#[derive(Debug, Clone, Copy)]
pub(super) struct TileCoding<'h> {
    pub(super) number: u32,
    pub(super) area: Area,
    header: &'h MainHeader<'h>,
    tile: &'h Tile<'h>,
    /// Its packet headers, if they are apart from the packets.
    pub(super) packed: Option<Pieces<'h>>,
}

impl<'h> TileCoding<'h> {
    pub(super) fn new(
        header: &'h MainHeader<'_>,
        tile: &'h Tile<'_>,
        packed: &'h Packed<'_>,
        number: u32,
    ) -> Self {
        Self {
            number,
            area: Area::of_tile(&header.size, number),
            header,
            tile,
            packed: packed.of_tile(number),
        }
    }

    fn own(&self) -> Option<&'h Parameters<'h>> {
        self.tile.parameters.as_deref()
    }

    /// How `component` is coded: by what the tile's own header says before the main one, and of either by
    /// what is for the component before what is for all (T.800 §A.6.1, §A.6.2).
    pub(super) fn style(&self, component: u16) -> &'h Style {
        let own = self.own();
        own.and_then(|own| own.components.get(component))
            .or_else(|| Some(&own?.coding.as_ref()?.style))
            .or_else(|| self.header.parameters.components.get(component))
            .unwrap_or(&self.header.coding.style)
    }

    /// How `component` is quantized, by the same order (T.800 §A.6.4, §A.6.5).
    pub(super) fn quantization(&self, component: u16) -> &'h Quantization<'h> {
        let own = self.own();
        own.and_then(|own| own.quantized_components.get(component))
            .or_else(|| own?.quantization.as_ref())
            .or_else(|| self.header.parameters.quantized_components.get(component))
            .unwrap_or(&self.header.quantization)
    }

    /// By how many bit planes the region of interest of `component` is shifted: 0 if it has none (T.800
    /// §A.6.3).
    pub(super) fn region(&self, component: u16) -> u8 {
        let own = self.own().and_then(|own| own.regions.get(component));
        let shift = own.or_else(|| self.header.parameters.regions.get(component));
        shift.copied().unwrap_or(0)
    }

    fn coding(&self) -> &'h Coding {
        let own = self.own().and_then(|own| own.coding.as_ref());
        own.unwrap_or(&self.header.coding)
    }

    pub(super) fn layers(&self) -> u16 {
        self.coding().layers
    }

    /// The order of its packets where no progressions are stated.
    pub(super) fn order(&self) -> Order {
        self.coding().order
    }

    /// The progressions stated for it: its own, or else those of the main header (T.800 §A.6.6). None if
    /// the order is that of the segment COD.
    pub(super) fn progressions(&self) -> &'h [Progression] {
        let own = self.own().map(|own| &own.progressions);
        own.filter(|own| !own.is_empty())
            .unwrap_or(&self.header.parameters.progressions)
    }

    /// Whether the first three components are transformed together, and by which wavelet transformation:
    /// the reversible one if that is `true`. An error if they do not have the same, as the multiple
    /// component transformation goes with it (T.800 §G.2, §G.3).
    pub(super) fn transformation(&self) -> Result<Option<bool>, Jpeg2000Error> {
        let coding = self.coding();
        if !coding.transformed {
            return Ok(None);
        }
        let [first, second, third] = [0, 1, 2].map(|component| self.style(component).reversible);
        if first != second || first != third {
            return Err(Jpeg2000Error::InvalidParameter {
                parameter: "the multiple component transformation",
                value: 1,
                offset: count(coding.transformed_at),
            });
        }
        Ok(Some(first))
    }

    pub(super) fn components(&self) -> u16 {
        u16::try_from(self.header.size.components.len()).unwrap_or(u16::MAX)
    }

    /// The bytes that its packet headers can have at most.
    fn headers_len(&self) -> u64 {
        count(self.packed.map_or(self.tile.len, Pieces::len))
    }

    /// The error for packet headers that end before the last of its `packets`.
    pub(super) fn missing_headers(&self, packets: u64) -> Jpeg2000Error {
        match self.packed {
            Some(pieces) => pieces.wrong(None),
            None => self.missing(packets),
        }
    }

    /// The error for data that end before the last of its `packets`.
    pub(super) fn missing(&self, packets: u64) -> Jpeg2000Error {
        Jpeg2000Error::MissingPackets {
            tile: self.number,
            packets,
            len: count(self.tile.len),
        }
    }

    /// The error for data whose last byte may not be one of them, but the last of the `packets` needs it.
    pub(super) fn missing_last(&self, packets: u64) -> Jpeg2000Error {
        Jpeg2000Error::MissingPackets {
            tile: self.number,
            packets,
            len: count(self.tile.len.saturating_sub(1)),
        }
    }

    /// The error for data that cannot be as they are.
    pub(super) fn damaged(
        &self,
        component: u16,
        resolution: u8,
        damage: &'static str,
    ) -> Jpeg2000Error {
        Jpeg2000Error::DamagedData {
            tile: self.number,
            component,
            resolution,
            damage,
        }
    }
}

/// Goes through all tiles, before any is decoded: an error if one has fewer bytes than packets, as the header
/// of each takes one at least, or if the image is cut too finely.
pub(super) fn check(
    header: &MainHeader<'_>,
    parts: &TileParts<'_>,
    budget: &mut Budget,
) -> Result<(), Jpeg2000Error> {
    let tiles = || {
        (0..)
            .zip(&parts.tiles)
            .map(|(number, tile)| TileCoding::new(header, tile, &parts.packed, number))
    };
    for coding in tiles() {
        // There is a packet of each component at least, so that no more of them are looked at below than
        // the codestream has bytes.
        let components = u64::from(coding.components());
        if coding.headers_len() < components {
            return Err(coding.missing_headers(components));
        }
    }
    for coding in tiles() {
        coding.transformation()?;
        let mut precincts = 0_u64;
        for component in 0..coding.components() {
            let style = coding.style(component);
            budget.step(LEVEL_STEPS * (u64::from(style.levels) + 1))?;
            for resolution in 0..=style.levels {
                let level = Level::of(&coding.area, style, resolution);
                precincts = precincts.saturating_add(level.precincts.len());
                budget.count_blocks(level.blocks());
            }
        }
        let packets = precincts.saturating_mul(coding.layers().into());
        if coding.headers_len() < packets {
            return Err(coding.missing_headers(packets));
        }
    }
    budget.check_blocks()
}
