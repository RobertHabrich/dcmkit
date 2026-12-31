//! The headers of a JPEG 2000 codestream (T.800 Annex A): the main header and those of the tile-parts.
//!
//! They are all read before any coded data, as they say what has to be there.

use std::ops::Range;

use crate::codecs::CodecError;
use crate::codecs::decode::count;
use crate::codecs::jpeg2000::Jpeg2000Error;
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::packed::{Packed, Segments};

/// The second bytes of the markers (T.800 Table A.2; CAP: T.814).
pub(super) mod marker {
    pub(in crate::codecs::jpeg2000) const SOC: u8 = 0x4F;
    pub(super) const CAP: u8 = 0x50;
    pub(in crate::codecs::jpeg2000) const SIZ: u8 = 0x51;
    pub(in crate::codecs::jpeg2000) const COD: u8 = 0x52;
    pub(super) const COC: u8 = 0x53;
    pub(in crate::codecs::jpeg2000) const QCD: u8 = 0x5C;
    pub(super) const QCC: u8 = 0x5D;
    pub(super) const RGN: u8 = 0x5E;
    pub(super) const POC: u8 = 0x5F;
    pub(in crate::codecs::jpeg2000) const PPM: u8 = 0x60;
    pub(in crate::codecs::jpeg2000) const PPT: u8 = 0x61;
    pub(in crate::codecs::jpeg2000) const SOT: u8 = 0x90;
    pub(in crate::codecs::jpeg2000) const SOP: u8 = 0x91;
    pub(in crate::codecs::jpeg2000) const EPH: u8 = 0x92;
    pub(in crate::codecs::jpeg2000) const SOD: u8 = 0x93;
    pub(in crate::codecs::jpeg2000) const EOC: u8 = 0xD9;
}

/// The bits of the code-block style (T.800 Table A.19), and what goes with them.
pub(super) mod modes {
    /// The bits of some coding passes are not arithmetic coded: those of the significance propagation and
    /// the magnitude refinement from the fifth bit plane on, before which there are 10 passes.
    pub(in crate::codecs::jpeg2000) const BYPASS: u8 = 0x01;
    pub(in crate::codecs::jpeg2000) const FIRST_BYPASSED: u16 = 10;
    /// Each coding pass starts with the contexts as at first.
    pub(in crate::codecs::jpeg2000) const RESET: u8 = 0x02;
    /// Each coding pass ends its segment of the data.
    pub(in crate::codecs::jpeg2000) const TERMINATE: u8 = 0x04;
    /// No context looks at the next four rows.
    pub(in crate::codecs::jpeg2000) const CAUSAL: u8 = 0x08;
    /// Each segment ends in the way of T.800 §D.4.2 or §D.6, which shows whether its data are damaged.
    pub(in crate::codecs::jpeg2000) const PREDICTABLE: u8 = 0x10;
    /// Each bit plane ends with a symbol that is known.
    pub(in crate::codecs::jpeg2000) const SEGMENTATION: u8 = 0x20;
}

/// The most decomposition levels (T.800 Table A.15).
const MOST_LEVELS: u8 = 32;

/// The numbers of resolution levels there can be: one more than decomposition levels.
const MOST_RESOLUTIONS: usize = MOST_LEVELS as usize + 1;

/// The bytes of a segment SOT with its marker, and of the marker SOD.
pub(super) const SOT_LEN: usize = 12;
pub(super) const SOD_LEN: usize = 2;

/// A marker segment, whose content is read from the front.
struct Segment<'c> {
    marker: u8,
    /// Where its marker is.
    offset: usize,
    rest: &'c [u8],
    /// Where `rest` starts.
    at: usize,
}

impl Segment<'_> {
    fn wrong_length(&self) -> Jpeg2000Error {
        Jpeg2000Error::SegmentLength {
            marker: self.marker,
            offset: count(self.offset),
        }
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], Jpeg2000Error> {
        let (taken, rest) = (self.rest)
            .split_first_chunk::<N>()
            .ok_or_else(|| self.wrong_length())?;
        self.rest = rest;
        self.at += N;
        Ok(*taken)
    }

    fn u8(&mut self) -> Result<u8, Jpeg2000Error> {
        self.take().map(u8::from_be_bytes)
    }

    fn u16(&mut self) -> Result<u16, Jpeg2000Error> {
        self.take().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Result<u32, Jpeg2000Error> {
        self.take().map(u32::from_be_bytes)
    }

    /// The number of a component, in one byte if there are fewer than 257 (T.800 §A.6.2).
    fn component(&mut self, components: usize) -> Result<u16, Jpeg2000Error> {
        let offset = self.at;
        let number = if components < 257 {
            self.u8()?.into()
        } else {
            self.u16()?
        };
        if usize::from(number) >= components {
            return Err(invalid("a component", number, offset));
        }
        Ok(number)
    }

    fn end(&self) -> Result<(), Jpeg2000Error> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(self.wrong_length())
        }
    }

    fn unexpected(&self) -> Jpeg2000Error {
        unexpected(self.marker, self.offset)
    }
}

fn invalid(parameter: &'static str, value: impl Into<u32>, offset: usize) -> Jpeg2000Error {
    Jpeg2000Error::InvalidParameter {
        parameter,
        value: value.into(),
        offset: count(offset),
    }
}

fn unexpected(marker: u8, offset: usize) -> Jpeg2000Error {
    Jpeg2000Error::UnexpectedMarker {
        marker,
        offset: count(offset),
    }
}

/// The bytes of a compressed frame up to the end of its codestream, read marker by marker.
#[derive(Clone, Copy)]
struct Markers<'c> {
    bytes: &'c [u8],
    at: usize,
    /// The bytes of the whole frame, for errors.
    len: usize,
}

impl<'c> Markers<'c> {
    fn truncated(&self) -> Jpeg2000Error {
        Jpeg2000Error::Truncated {
            codestream_len: count(self.len),
        }
    }

    /// The marker that comes next.
    fn peek(&self) -> Result<u8, Jpeg2000Error> {
        match self.bytes.get(self.at..).unwrap_or_default() {
            [] | [0xFF] => Err(self.truncated()),
            [0xFF, marker @ 0x30..=0xFE, ..] => Ok(*marker),
            _ => Err(Jpeg2000Error::NoMarker {
                offset: count(self.at),
            }),
        }
    }

    /// The segment that comes next, which starts with `marker`.
    fn segment(&mut self, marker: u8) -> Result<Segment<'c>, Jpeg2000Error> {
        let offset = self.at;
        let after = self.bytes.get(offset + 2..).unwrap_or_default();
        let (length, _) = after
            .split_first_chunk::<2>()
            .ok_or_else(|| self.truncated())?;
        // The length counts itself and not the marker.
        let length = usize::from(u16::from_be_bytes(*length));
        if length < 2 {
            return Err(Jpeg2000Error::SegmentLength {
                marker,
                offset: count(offset),
            });
        }
        let rest = after.get(2..length).ok_or_else(|| self.truncated())?;
        self.at = offset + 2 + length;
        Ok(Segment {
            marker,
            offset,
            rest,
            at: offset + 4,
        })
    }
}

/// The segment SIZ: the image, its tiles and its components (T.800 §A.5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Size {
    /// The corners of the image on the reference grid, by column and row, the second one excluded.
    pub(super) start: [u32; 2],
    pub(super) end: [u32; 2],
    /// The size of a tile, and where the first one starts.
    pub(super) tile: [u32; 2],
    pub(super) first_tile: [u32; 2],
    pub(super) components: Vec<Component>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Component {
    pub(super) precision: u8,
    pub(super) signed: bool,
    pub(super) subsampled: bool,
}

impl Size {
    fn read(segment: &mut Segment<'_>, budget: &mut Budget) -> Result<Self, CodecError> {
        const MOST_COMPONENTS: u16 = 16384;
        const MOST_TILES: u64 = 65535;
        // The capabilities: those that are not supported show by a segment or a parameter.
        segment.u16()?;
        let at = segment.at;
        let end = [segment.u32()?, segment.u32()?];
        let start = [segment.u32()?, segment.u32()?];
        let tile_at = segment.at;
        let tile = [segment.u32()?, segment.u32()?];
        let first_tile = [segment.u32()?, segment.u32()?];
        let components_at = segment.at;
        let components = segment.u16()?;
        for side in 0..2 {
            let field = 4 * side;
            if start[side] >= end[side] {
                let parameter = ["Xsiz", "Ysiz"][side];
                return Err(invalid(parameter, end[side], at + field).into());
            }
            if tile[side] == 0 {
                let parameter = ["XTsiz", "YTsiz"][side];
                return Err(invalid(parameter, tile[side], tile_at + field).into());
            }
            // The first tile has a part of the image (T.800 §B.3).
            if first_tile[side] > start[side]
                || first_tile[side].saturating_add(tile[side]) <= start[side]
            {
                let parameter = ["XTOsiz", "YTOsiz"][side];
                return Err(invalid(parameter, first_tile[side], tile_at + 8 + field).into());
            }
        }
        if !(1..=MOST_COMPONENTS).contains(&components) {
            return Err(invalid("Csiz", components, components_at).into());
        }
        let number = components;
        let mut components = budget.room(number.into())?;
        for _ in 0..number {
            let at = segment.at;
            let [bits, columns, rows] = segment.take()?;
            let precision = (bits & 0x7F) + 1;
            if precision > 38 {
                return Err(invalid("Ssiz", bits, at).into());
            }
            for (parameter, step, at) in [("XRsiz", columns, at + 1), ("YRsiz", rows, at + 2)] {
                if step == 0 {
                    return Err(invalid(parameter, step, at).into());
                }
            }
            components.push(Component {
                precision,
                signed: bits & 0x80 != 0,
                subsampled: (columns, rows) != (1, 1),
            });
        }
        segment.end()?;
        let size = Self {
            start,
            end,
            tile,
            first_tile,
            components,
        };
        let [across, down] = size.grid().map(u64::from);
        if across * down > MOST_TILES {
            return Err(invalid("XTsiz", tile[0], tile_at).into());
        }
        Ok(size)
    }

    /// The width and height in pixels.
    pub(super) fn image(&self) -> [u32; 2] {
        [0, 1].map(|side| self.end[side] - self.start[side])
    }

    /// The numbers of tiles across and down.
    pub(super) fn grid(&self) -> [u32; 2] {
        [0, 1].map(|side| (self.end[side] - self.first_tile[side]).div_ceil(self.tile[side]))
    }

    /// The number of tiles, at most 65535.
    pub(super) fn tiles(&self) -> u32 {
        let [across, down] = self.grid();
        across * down
    }
}

/// How a component is coded: the parameters `SPcod` or `SPcoc` (T.800 Table A.15).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Style {
    /// The number of decomposition levels, at most 32.
    pub(super) levels: u8,
    /// The exponents of the width and height of a code block.
    pub(super) block: [u8; 2],
    /// The code-block style.
    pub(super) modes: u8,
    pub(super) reversible: bool,
    /// The size of a precinct, by resolution level, as the segment has it: the exponent of the width in the
    /// low four bits, and that of the height above.
    pub(super) precincts: [u8; MOST_RESOLUTIONS],
}

/// The size of a precinct where none is stated: the largest one.
const WHOLE: u8 = 0xFF;

impl Style {
    /// That of the encoder: the reversible transformation, code blocks of 64 by 64, and the largest precincts.
    pub(super) const fn reversible(levels: u8) -> Self {
        Self {
            levels,
            block: [6; 2],
            modes: 0,
            reversible: true,
            precincts: [WHOLE; MOST_RESOLUTIONS],
        }
    }

    fn read(segment: &mut Segment<'_>, own_precincts: bool) -> Result<Self, Jpeg2000Error> {
        /// The bits of the style that T.814 has for its block coder.
        const HIGH_THROUGHPUT: u8 = 0xC0;
        let at = segment.at;
        let [levels, width, height, modes, transformation] = segment.take()?;
        if levels > MOST_LEVELS {
            return Err(invalid("the number of decomposition levels", levels, at));
        }
        if width > 8 || height > 8 || width + height > 8 {
            return Err(invalid("the code-block width", width, at + 1));
        }
        if modes & HIGH_THROUGHPUT != 0 {
            return Err(Jpeg2000Error::HighThroughput {
                offset: count(segment.offset),
            });
        }
        if transformation > 1 {
            return Err(Jpeg2000Error::Extension {
                offset: count(segment.offset),
            });
        }
        let mut precincts = [WHOLE; MOST_RESOLUTIONS];
        if own_precincts {
            for (level, precinct) in (0..=levels).zip(&mut precincts) {
                let at = segment.at;
                let size = segment.u8()?;
                *precinct = size;
                if level > 0 && [size & 15, size >> 4].contains(&0) {
                    return Err(invalid("a precinct size", size, at));
                }
            }
        }
        Ok(Self {
            levels,
            block: [width + 2, height + 2],
            modes,
            reversible: transformation == 1,
            precincts,
        })
    }

    /// The exponents of the width and height of a precinct of a resolution level.
    pub(super) fn precinct(&self, resolution: u8) -> [u8; 2] {
        let size = self.precincts[usize::from(resolution)];
        [size & 15, size >> 4]
    }
}

/// The order of the packets of a tile: which part of them comes first (T.800 §B.12.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    /// The layer or the resolution level first, and the position last.
    Lrcp,
    Rlcp,
    /// By the position in the image before the component, the resolution level, or both.
    Rpcl,
    Pcrl,
    Cprl,
}

impl Order {
    const ALL: [Self; 5] = [Self::Lrcp, Self::Rlcp, Self::Rpcl, Self::Pcrl, Self::Cprl];

    fn read(segment: &mut Segment<'_>) -> Result<Self, Jpeg2000Error> {
        let at = segment.at;
        let order = segment.u8()?;
        (Self::ALL.get(usize::from(order)).copied())
            .ok_or_else(|| invalid("the progression order", order, at))
    }
}

/// A part of the packets of a tile that comes in an order of its own: an entry of a segment POC (T.800
/// §A.6.6). The second of each two bounds is excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Progression {
    pub(super) resolutions: [u8; 2],
    pub(super) components: [u16; 2],
    /// Where the layers end. They start with the first that did not come before.
    pub(super) layers: u16,
    pub(super) order: Order,
}

impl Progression {
    /// The entries of the segment, of which there is one at least.
    fn read_all(
        segment: &mut Segment<'_>,
        components: usize,
        budget: &mut Budget,
    ) -> Result<Vec<Self>, CodecError> {
        let wide = components >= 257;
        let entry_len = if wide { 9 } else { 7 };
        if segment.rest.is_empty() || !segment.rest.len().is_multiple_of(entry_len) {
            return Err(segment.wrong_length().into());
        }
        let mut found = budget.room(segment.rest.len() / entry_len)?;
        while !segment.rest.is_empty() {
            let component = |segment: &mut Segment<'_>| {
                if wide {
                    segment.u16()
                } else {
                    segment.u8().map(u16::from)
                }
            };
            let first_resolution = segment.u8()?;
            let first_component = component(segment)?;
            let layers_at = segment.at;
            let layers = segment.u16()?;
            if layers == 0 {
                return Err(invalid("LYEpoc", layers, layers_at).into());
            }
            let resolutions_at = segment.at;
            let end_resolution = segment.u8()?;
            if end_resolution <= first_resolution {
                return Err(invalid("REpoc", end_resolution, resolutions_at).into());
            }
            let components_at = segment.at;
            // 0 stands for the most there can be, which one byte cannot say.
            let end_component = match component(segment)? {
                0 if wide => 16384,
                0 => 256,
                end => end,
            };
            if end_component <= first_component {
                return Err(invalid("CEpoc", end_component, components_at).into());
            }
            found.push(Self {
                resolutions: [first_resolution, end_resolution],
                components: [first_component, end_component],
                layers,
                order: Order::read(segment)?,
            });
        }
        Ok(found)
    }
}

/// The segment COD: the parameters of all components (T.800 §A.6.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Coding {
    pub(super) order: Order,
    pub(super) layers: u16,
    /// Whether the first three components are transformed together (T.800 Annex G).
    pub(super) transformed: bool,
    /// Where the byte is that says so.
    pub(super) transformed_at: usize,
    pub(super) style: Style,
}

impl Coding {
    fn read(segment: &mut Segment<'_>, components: usize) -> Result<Self, Jpeg2000Error> {
        let at = segment.at;
        let flags = segment.u8()?;
        if flags > 7 {
            return Err(invalid("Scod", flags, at));
        }
        let order = Order::read(segment)?;
        let layers = segment.u16()?;
        if layers == 0 {
            return Err(invalid("the number of layers", layers, at + 2));
        }
        let transformation = segment.u8()?;
        if transformation > 1 {
            return Err(Jpeg2000Error::Extension {
                offset: count(segment.offset),
            });
        }
        if transformation == 1 && components < 3 {
            let parameter = "the multiple component transformation";
            return Err(invalid(parameter, transformation, at + 4));
        }
        Ok(Self {
            order,
            layers,
            transformed: transformation == 1,
            transformed_at: at + 4,
            style: Style::read(segment, flags & 1 != 0)?,
        })
    }
}

/// The size of the quantization steps of a component, by subband: a segment QCD or QCC (T.800 §A.6.4,
/// §A.6.5). The steps stay in the codestream, which can have far more of them than there are subbands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Quantization<'c> {
    marker: u8,
    /// Where the marker of the segment is.
    offset: usize,
    pub(super) guard_bits: u8,
    steps: Steps<'c>,
}

/// The steps as the segment has them (T.800 Table A.28).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Steps<'c> {
    /// No quantization: only the exponents, in the high five bits (T.800 Table A.29).
    Exponents(&'c [u8]),
    /// The step of the lowest subband only, from which the others follow, if it is there.
    Derived(Option<[u8; 2]>),
    /// That of each subband.
    Stated(&'c [[u8; 2]]),
}

/// The step of a subband: its exponent, and its mantissa in parts of 2048 above 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Step {
    pub(super) exponent: i32,
    pub(super) mantissa: u16,
}

impl Step {
    fn of(bytes: [u8; 2]) -> Self {
        let step = u16::from_be_bytes(bytes);
        Self {
            exponent: (step >> 11).into(),
            mantissa: step & 0x7FF,
        }
    }
}

impl<'c> Quantization<'c> {
    fn read(segment: &mut Segment<'c>) -> Result<Self, Jpeg2000Error> {
        let style = segment.u8()?;
        let bytes = segment.rest;
        let (pairs, odd) = bytes.as_chunks::<2>();
        let steps = match style & 0x1F {
            0 => Steps::Exponents(bytes),
            1 | 2 if !odd.is_empty() => return Err(segment.wrong_length()),
            1 => Steps::Derived(pairs.first().copied()),
            2 => Steps::Stated(pairs),
            _ => {
                return Err(Jpeg2000Error::Extension {
                    offset: count(segment.offset),
                });
            }
        };
        Ok(Self {
            marker: segment.marker,
            offset: segment.offset,
            guard_bits: style >> 5,
            steps,
        })
    }

    /// The step of the subband of this number, in the order of T.800 §F.3.1: 0 is the lowest one, and
    /// three follow for each decomposition level. An error if the segment has none for it.
    pub(super) fn step(&self, subband: usize) -> Result<Step, Jpeg2000Error> {
        let step = match self.steps {
            Steps::Exponents(exponents) => exponents.get(subband).map(|exponent| Step {
                exponent: (exponent >> 3).into(),
                mantissa: 0,
            }),
            Steps::Derived(first) => first.map(Step::of).map(|first| {
                // By the decomposition level (T.800 Equation E-5).
                let above = i32::try_from(subband.saturating_sub(1) / 3).unwrap_or(i32::MAX);
                Step {
                    exponent: first.exponent - above,
                    ..first
                }
            }),
            Steps::Stated(steps) => steps.get(subband).copied().map(Step::of),
        };
        step.ok_or(Jpeg2000Error::SegmentLength {
            marker: self.marker,
            offset: count(self.offset),
        })
    }
}

/// What segments of a header say for one component each, by its number once they are
/// [sorted](Self::sort).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ByComponent<T> {
    /// With where the marker of the segment is.
    list: Vec<(u16, usize, T)>,
}

impl<T> Default for ByComponent<T> {
    fn default() -> Self {
        Self { list: Vec::new() }
    }
}

impl<T> ByComponent<T> {
    pub(super) fn get(&self, component: u16) -> Option<&T> {
        let at = self
            .list
            .binary_search_by_key(&component, |(component, ..)| *component);
        self.list.get(at.ok()?).map(|(.., of)| of)
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &T> {
        self.list.iter().map(|(.., of)| of)
    }

    /// Adds what `segment` says, which is one of an image of so many components.
    fn push(
        &mut self,
        of: (u16, usize, T),
        segment: &Segment<'_>,
        components: usize,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        if self.list.len() >= components {
            // One of them has two, now at the latest. So the list never has more than one for each.
            self.sort(segment.marker)?;
            return Err(segment.unexpected().into());
        }
        budget.push(&mut self.list, of)
    }

    /// Sorts them after the last one. An error if a component has two, which are segments of `marker`.
    fn sort(&mut self, marker: u8) -> Result<(), Jpeg2000Error> {
        self.list
            .sort_unstable_by_key(|(component, offset, _)| (*component, *offset));
        let second = self.list.windows(2).filter_map(|two| match two {
            [(one, ..), (other, offset, _)] if one == other => Some(*offset),
            _ => None,
        });
        match second.min() {
            Some(offset) => Err(unexpected(marker, offset)),
            None => Ok(()),
        }
    }
}

/// What a header, main or of a tile-part, says of how the samples are coded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Parameters<'c> {
    pub(super) coding: Option<Coding>,
    /// The segments COC, by component (T.800 §A.6.2).
    pub(super) components: ByComponent<Style>,
    /// The segment QCD, and those QCC, by component.
    pub(super) quantization: Option<Quantization<'c>>,
    pub(super) quantized_components: ByComponent<Quantization<'c>>,
    /// By how many bit planes a region of interest is shifted, by component: the segments RGN (T.800 §A.6.3).
    /// A shift by nothing is no region, also where the main header has one.
    pub(super) regions: ByComponent<u8>,
    /// The entries of the segment POC, if there is one: the order of all packets then, in place of that
    /// in COD.
    pub(super) progressions: Vec<Progression>,
}

impl<'c> Parameters<'c> {
    /// Reads `segment` if decoding needs it, and says whether it changes how the samples are coded, and
    /// not only the order of the packets.
    ///
    /// The segments can be in any order: which one counts for a component goes by what they are.
    fn read(
        &mut self,
        segment: &mut Segment<'c>,
        components: usize,
        budget: &mut Budget,
    ) -> Result<bool, CodecError> {
        let offset = count(segment.offset);
        match segment.marker {
            marker::COD => {
                if self.coding.is_some() {
                    return Err(segment.unexpected().into());
                }
                self.coding = Some(Coding::read(segment, components)?);
                segment.end()?;
            }
            marker::COC => {
                let component = segment.component(components)?;
                let at = segment.at;
                let flags = segment.u8()?;
                if flags > 1 {
                    return Err(invalid("Scoc", flags, at).into());
                }
                let style = Style::read(segment, flags == 1)?;
                segment.end()?;
                let own = &mut self.components;
                own.push(
                    (component, segment.offset, style),
                    segment,
                    components,
                    budget,
                )?;
            }
            marker::QCD => {
                if self.quantization.is_some() {
                    return Err(segment.unexpected().into());
                }
                self.quantization = Some(Quantization::read(segment)?);
            }
            marker::QCC => {
                let component = segment.component(components)?;
                let quantization = Quantization::read(segment)?;
                let own = &mut self.quantized_components;
                own.push(
                    (component, segment.offset, quantization),
                    segment,
                    components,
                    budget,
                )?;
            }
            marker::RGN => {
                let component = segment.component(components)?;
                let [style, shift] = segment.take()?;
                segment.end()?;
                // The implicit region of interest; T.801 has others.
                if style != 0 {
                    return Err(Jpeg2000Error::Extension { offset }.into());
                }
                let own = &mut self.regions;
                own.push(
                    (component, segment.offset, shift),
                    segment,
                    components,
                    budget,
                )?;
            }
            marker::POC => {
                if !self.progressions.is_empty() {
                    return Err(segment.unexpected().into());
                }
                self.progressions = Progression::read_all(segment, components, budget)?;
                return Ok(false);
            }
            // The header that has such a segment takes it by itself.
            marker::PPM | marker::PPT => return Err(segment.unexpected().into()),
            marker::CAP => {
                /// The bit for Part 15, High-Throughput JPEG 2000: the 15th from the highest.
                const HIGH_THROUGHPUT: u32 = 1 << (32 - 15);
                if segment.u32()? & HIGH_THROUGHPUT != 0 {
                    return Err(Jpeg2000Error::HighThroughput { offset }.into());
                }
                return Ok(false);
            }
            // Those of T.801 that change how samples are coded.
            0x70..=0x7F => return Err(Jpeg2000Error::Extension { offset }.into()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Is called after the last segment.
    fn finish(&mut self) -> Result<(), Jpeg2000Error> {
        self.components.sort(marker::COC)?;
        self.quantized_components.sort(marker::QCC)?;
        self.regions.sort(marker::RGN)
    }
}

/// Whether the marker is one of those without a segment that T.800 Table A.1 reserves, which mean
/// nothing to a decoder.
const fn stands_alone(marker: u8) -> bool {
    matches!(marker, 0x30..=0x3F)
}

/// Whether the marker cannot be in a header at all.
const fn delimits(marker: u8) -> bool {
    matches!(
        marker,
        marker::SOC | marker::SIZ | marker::SOP | marker::EPH | marker::EOC
    )
}

/// The main header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MainHeader<'c> {
    pub(super) size: Size,
    pub(super) coding: Coding,
    pub(super) quantization: Quantization<'c>,
    pub(super) parameters: Parameters<'c>,
    /// The segments PPM.
    packed: Segments<'c>,
    /// The codestream, and where its first tile-part starts.
    codestream: Range<usize>,
    tile_parts_at: usize,
}

impl<'c> MainHeader<'c> {
    /// The main header of the codestream at `codestream` in `bytes`.
    pub(super) fn read(
        bytes: &'c [u8],
        codestream: Range<usize>,
        budget: &mut Budget,
    ) -> Result<Self, CodecError> {
        let mut markers = Markers {
            bytes: bytes.get(..codestream.end).unwrap_or_default(),
            at: codestream.start,
            len: bytes.len(),
        };
        if markers.peek()? != marker::SOC {
            return Err(Jpeg2000Error::NoStart.into());
        }
        markers.at += 2;
        // SIZ comes first (T.800 §A.5.1).
        let at = markers.at;
        let first = markers.peek()?;
        if first != marker::SIZ {
            return Err(unexpected(first, at).into());
        }
        let size = Size::read(&mut markers.segment(first)?, budget)?;
        let mut parameters = Parameters::default();
        let mut packed = Segments::default();
        loop {
            let at = markers.at;
            let marker = markers.peek()?;
            if marker == marker::SOT {
                break;
            }
            if stands_alone(marker) {
                markers.at += 2;
                continue;
            }
            if delimits(marker) || marker == marker::SOD {
                return Err(unexpected(marker, at).into());
            }
            let mut segment = markers.segment(marker)?;
            if marker == marker::PPM {
                packed.push(marker, segment.rest, segment.at, budget)?;
                continue;
            }
            parameters.read(&mut segment, size.components.len(), budget)?;
        }
        parameters.finish()?;
        let missing = |marker| Jpeg2000Error::MissingSegment { marker };
        Ok(Self {
            size,
            quantization: parameters.quantization.ok_or(missing(marker::QCD))?,
            coding: (parameters.coding.clone()).ok_or(missing(marker::COD))?,
            parameters,
            packed,
            codestream,
            tile_parts_at: markers.at,
        })
    }

    /// The headers of all tile-parts, and what follows them.
    pub(super) fn tile_parts(
        &mut self,
        bytes: &'c [u8],
        budget: &mut Budget,
    ) -> Result<TileParts<'c>, CodecError> {
        let mut markers = Markers {
            bytes: bytes.get(..self.codestream.end).unwrap_or_default(),
            at: self.tile_parts_at,
            len: bytes.len(),
        };
        let tiles = self.size.tiles();
        let mut found = TileParts {
            tiles: budget.list(tiles as usize, Tile::default())?,
            parts: Vec::new(),
            packed: Packed::default(),
            has_end: false,
            is_open: false,
            surplus: 0,
        };
        loop {
            let next = markers.bytes.get(markers.at..).unwrap_or_default();
            match next {
                [0xFF, marker::SOT, ..] => {
                    let is_packed = !self.packed.is_empty();
                    found.read(&mut markers, self.size.components.len(), is_packed, budget)?;
                }
                [0xFF, marker::EOC, rest @ ..] => {
                    found.has_end = true;
                    found.surplus = rest.len();
                    break;
                }
                rest => {
                    found.surplus = rest.len();
                    break;
                }
            }
        }
        if !self.packed.is_empty() {
            (found.packed).add_main(&mut self.packed, &found.parts, budget)?;
        }
        found.packed.finish();
        // Whether a tile has all of its data its packets show, not the number of tile-parts it states.
        match (0..).zip(&found.tiles).find(|(_, tile)| tile.parts == 0) {
            Some((tile, _)) => Err(Jpeg2000Error::MissingTile { tile, tiles }.into()),
            None => Ok(found),
        }
    }
}

/// All tile-parts of a codestream, of which there is one at least for each tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TileParts<'c> {
    pub(super) tiles: Vec<Tile<'c>>,
    /// As they are in the codestream.
    pub(super) parts: Vec<TilePart>,
    /// The packet headers that are apart from the packets.
    pub(super) packed: Packed<'c>,
    /// Whether the marker EOC is there.
    pub(super) has_end: bool,
    /// Whether the last tile-part does not state its length, and so goes to the end.
    is_open: bool,
    /// The bytes after it, or where it should be.
    pub(super) surplus: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Tile<'c> {
    /// The number of its tile-parts.
    pub(super) parts: u16,
    /// The least and the greatest number of them that a tile-part states, if one does.
    pub(super) stated: Option<(u8, u8)>,
    /// The bytes of its data.
    pub(super) len: usize,
    /// What the header of its first tile-part says, if that is anything, with the progressions of all.
    pub(super) parameters: Option<Box<Parameters<'c>>>,
}

impl Tile<'_> {
    /// Whether a tile-part states another number of them than there is.
    pub(super) fn miscounted(&self) -> bool {
        self.stated.is_some_and(|(least, most)| {
            u16::from(least) != self.parts || u16::from(most) != self.parts
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TilePart {
    pub(super) tile: u16,
    pub(super) data: Range<usize>,
}

impl<'c> TileParts<'c> {
    /// The tile whose data end the codestream in `bytes` with a 0 that can be padding: where nothing says
    /// where the codestream ends, it could have been cut, and the 0 be there for an even length (PS3.5 Annex A.4).
    /// It could also be the last byte of all.
    pub(super) fn padded(&self, bytes: &[u8]) -> Option<u16> {
        let last = self.parts.last()?;
        let data = bytes.get(last.data.clone())?;
        (self.is_open && !self.has_end && data.last() == Some(&0)).then_some(last.tile)
    }

    /// Reads the tile-part that comes next, and goes past it (T.800 §A.4.2). `is_packed` is whether the main
    /// header has segments PPM, by which no other place has packet headers.
    fn read(
        &mut self,
        markers: &mut Markers<'c>,
        components: usize,
        is_packed: bool,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        let start = markers.at;
        let mut segment = markers.segment(marker::SOT)?;
        let at = segment.at;
        let number = segment.u16()?;
        let length = segment.u32()?;
        let [index, stated] = segment.take()?;
        segment.end()?;

        let of = self.tiles.get_mut(usize::from(number));
        let tile = of.ok_or_else(|| invalid("Isot", number, at))?;
        if u16::from(index) != tile.parts {
            return Err(invalid("TPsot", index, at + 6).into());
        }
        tile.parts += 1;
        if stated > 0 {
            let (least, most) = tile.stated.unwrap_or((stated, stated));
            tile.stated = Some((least.min(stated), most.max(stated)));
        }
        let end = match length {
            // The last tile-part goes to the end of the codestream.
            0 => None,
            length => {
                let end = usize::try_from(length)
                    .ok()
                    .and_then(|length| start.checked_add(length))
                    .filter(|end| *end <= markers.bytes.len())
                    .ok_or_else(|| markers.truncated())?;
                if end - start < SOT_LEN + SOD_LEN {
                    return Err(invalid("Psot", length, at + 2).into());
                }
                Some(end)
            }
        };
        // The header is within the tile-part.
        let mut header = Markers {
            bytes: &markers.bytes[..end.unwrap_or(markers.bytes.len())],
            ..*markers
        };
        let mut parameters = Parameters::default();
        let mut packed = Segments::default();
        loop {
            let at = header.at;
            let marker = header.peek()?;
            if marker == marker::SOD {
                break;
            }
            if stands_alone(marker) {
                header.at += 2;
                continue;
            }
            if delimits(marker) || marker == marker::SOT {
                return Err(unexpected(marker, at).into());
            }
            let mut segment = header.segment(marker)?;
            if marker == marker::PPT && !is_packed {
                packed.push(marker, segment.rest, segment.at, budget)?;
                continue;
            }
            if parameters.read(&mut segment, components, budget)? {
                // Only the order of the packets can change after the first one.
                if index > 0 {
                    return Err(unexpected(marker, at).into());
                }
            }
            // And it can only where the first one said so (T.800 §A.6.6). Otherwise it is not clear in
            // which order the packets before are.
            let of_first = tile.parameters.as_ref();
            if marker == marker::POC
                && index > 0
                && of_first.is_none_or(|first| first.progressions.is_empty())
            {
                return Err(unexpected(marker, at).into());
            }
        }
        parameters.finish()?;
        self.packed.add_tile_part(number, packed, budget)?;
        if let Some(whole) = &mut tile.parameters {
            // Only their order was read, as `index` is above 0.
            for progression in &parameters.progressions {
                budget.push(&mut whole.progressions, *progression)?;
            }
            budget.free(parameters.progressions);
        } else if parameters != Parameters::default() {
            budget.take_bytes(count(size_of::<Parameters<'_>>()))?;
            tile.parameters = Some(Box::new(parameters));
        }
        let data = header.at + SOD_LEN;
        let end = end.unwrap_or_else(|| {
            // No two bytes of coded data are a marker above FF8F (T.800 §B.10.1, §D.4.1).
            let rest = &markers.bytes[data..];
            let last = rest.windows(2).rposition(|two| two == [0xFF, marker::EOC]);
            last.map_or(markers.bytes.len(), |last| data + last)
        });
        tile.len += end - data;
        self.is_open = length == 0;
        let part = TilePart {
            tile: number,
            data: data..end,
        };
        budget.push(&mut self.parts, part)?;
        markers.at = end;
        Ok(())
    }
}
