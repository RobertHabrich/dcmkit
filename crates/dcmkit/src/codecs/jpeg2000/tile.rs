//! The tiles of a codestream, decoded one after the other into the frame.

use std::borrow::Cow;

use crate::codecs::CodecError;
use crate::codecs::decode::count;
use crate::codecs::jpeg2000::block::{BlockDecoder, MOST_BYTES, REGION_BYTES, Shape};
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::coding::TileCoding;
use crate::codecs::jpeg2000::headers::{MainHeader, Parameters, TilePart, TileParts};
use crate::codecs::jpeg2000::packets::{Packets, most_planes};
use crate::codecs::jpeg2000::progression;
use crate::codecs::jpeg2000::samples::{Frame, Sample, store, untransform};
use crate::codecs::jpeg2000::structure::{Area, Band};
use crate::codecs::jpeg2000::wavelet::{Lines, low_and_high, undo};

/// Decodes all tiles of the codestream in `bytes` into `frame`, whose bytes are 0, and gives the number of
/// bytes of their data that no packet took. `coding::check` has seen the headers.
pub(super) fn decode(
    bytes: &[u8],
    header: &MainHeader<'_>,
    parts: &TileParts<'_>,
    frame: &mut Frame<'_>,
    budget: &mut Budget,
) -> Result<u64, CodecError> {
    let mut of_tiles: Vec<&TilePart> = budget.room(parts.parts.len())?;
    of_tiles.extend(&parts.parts);
    // Those of a tile stay in their order. There is one of each tile at least.
    of_tiles.sort_unstable_by_key(|part| (part.tile, part.data.start));
    budget.take_bytes(count(MOST_BYTES))?;
    let own = parts
        .tiles
        .iter()
        .filter_map(|tile| tile.parameters.as_deref());
    let has_region = |all: &Parameters<'_>| all.regions.values().any(|shift| *shift > 0);
    if has_region(&header.parameters) || own.into_iter().any(has_region) {
        budget.take_bytes(count(REGION_BYTES))?;
    }
    let mut decoder = BlockDecoder::default();
    let mut surplus = 0;
    let padded = parts.padded(bytes).map(u32::from);
    let packed = &parts.packed;
    let of_tiles = of_tiles.chunk_by(|one, next| one.tile == next.tile);
    for ((number, tile), parts) in (0..).zip(&parts.tiles).zip(of_tiles) {
        let in_use = budget.in_use();
        let data = joined(bytes, parts, tile.len, budget)?;
        let coding = TileCoding::new(header, tile, packed, number);
        let mut packets = Packets::new(&coding, budget)?;
        let headers = coding.packed.map(|pieces| pieces.joined(budget));
        let headers = headers.transpose()?;
        let read = progression::read(&mut packets, &coding, &data, headers.as_deref(), budget)?;
        if padded == Some(number) && read == data.len() {
            // A packet took the 0. It may stand for a byte that is missing, or for more: as a packet header,
            // it says that there are no data.
            return Err(coding.missing_last(packets.all).into());
        }
        surplus += count(data.len() - read);
        let mut tile = TileDecoder {
            coding,
            packets,
            data: &data,
            precision: header
                .size
                .components
                .first()
                .map_or(0, |first| first.precision),
            decoder: &mut decoder,
            joined: Vec::new(),
        };
        tile.decode(header, frame, budget)?;
        budget.release(in_use);
    }
    Ok(surplus)
}

/// The data of all tile-parts of a tile as one, as a packet can go over the end of one.
fn joined<'c>(
    bytes: &'c [u8],
    parts: &[&TilePart],
    len: usize,
    budget: &mut Budget,
) -> Result<Cow<'c, [u8]>, CodecError> {
    // `TileParts` has them within the bytes.
    let of = |part: &TilePart| bytes.get(part.data.clone()).unwrap_or_default();
    if let [part] = parts {
        return Ok(Cow::Borrowed(of(part)));
    }
    let mut data = budget.room(len)?;
    for part in parts {
        data.extend_from_slice(of(part));
    }
    Ok(Cow::Owned(data))
}

/// The planes that components are decoded in, which the next ones use again, by the kind of number.
#[derive(Default)]
struct Planes<T> {
    planes: Vec<Vec<T>>,
    lines: Option<Lines<T>>,
}

struct TileDecoder<'t, 'h> {
    coding: TileCoding<'h>,
    packets: Packets<'h>,
    data: &'t [u8],
    precision: u8,
    decoder: &'t mut BlockDecoder,
    /// The data of a code block that has them in several packets.
    joined: Vec<u8>,
}

impl TileDecoder<'_, '_> {
    /// Decodes all components.
    fn decode(
        &mut self,
        header: &MainHeader<'_>,
        frame: &mut Frame<'_>,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        let (mut whole, mut real) = (Planes::<i32>::default(), Planes::<f32>::default());
        let together = self.coding.transformation()?.map_or(1, |_| 3);
        let mut first = 0;
        while first < self.coding.components() {
            // The first three are transformed together, and any others are not.
            let number = if first == 0 { together } else { 1 };
            if self.coding.style(first).reversible {
                self.decode_group(first, number, &mut whole, header, frame, budget)?;
            } else {
                self.decode_group(first, number, &mut real, header, frame, budget)?;
            }
            first += number;
        }
        Ok(())
    }

    /// Decodes `number` components from `first` on, and puts their samples into the frame.
    fn decode_group<T: Sample>(
        &mut self,
        first: u16,
        number: u16,
        planes: &mut Planes<T>,
        header: &MainHeader<'_>,
        frame: &mut Frame<'_>,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        let area = self.coding.area;
        let sides = area.sides();
        let lines = match &mut planes.lines {
            Some(lines) => lines,
            lines => lines.insert(Lines::new(sides, budget)?),
        };
        let len = usize::try_from(area.len()).unwrap_or(usize::MAX);
        for (at, component) in (first..first + number).enumerate() {
            if let Some(plane) = planes.planes.get_mut(at) {
                plane.fill(T::default());
            } else {
                planes.planes.push(budget.list(len, T::default())?);
            }
            self.decode_component(component, &mut planes.planes[at], lines, budget)?;
        }
        let used = &mut planes.planes[..number.into()];
        if number == 3 {
            untransform(used);
        }
        let in_frame = Area([0, 1].map(|side| {
            let start = u64::from(header.size.start[side]);
            area.0[side].map(|end| end - start)
        }));
        for (component, plane) in (usize::from(first)..).zip(used) {
            frame.put(component, &in_frame, plane);
        }
        Ok(())
    }

    /// Decodes a component into `plane`, which is 0 all over: each resolution level from the one below it.
    fn decode_component<T: Sample>(
        &mut self,
        component: u16,
        plane: &mut [T],
        lines: &mut Lines<T>,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        let stride = self.coding.area.sides()[0];
        let style = self.coding.style(component);
        let region = self.coding.region(component);
        for resolution in 0..=style.levels {
            let (level, first) = self.packets.level(component, resolution);
            let [columns, rows] = level.precincts.0;
            for (number, band) in level.bands().iter().enumerate() {
                if band.area.is_empty() {
                    continue;
                }
                // Where the subband is: after the low-pass one by columns, by rows, or both.
                let start = [0, 1].map(|side| {
                    if band.high[side] {
                        low_and_high(level.area.0[side])[0]
                    } else {
                        0
                    }
                });
                let mut step = None;
                let cells = (rows[0]..rows[1])
                    .flat_map(|row| (columns[0]..columns[1]).map(move |column| [column, row]));
                for (precinct, cell) in (first..).zip(cells) {
                    for (block, area) in self.packets.blocks(level, precinct, cell, number) {
                        let (planes, half) = match step {
                            Some(step) => step,
                            // An error only where there is data that takes it.
                            None => *step.insert(self.step(component, resolution, band)?),
                        };
                        let shape = Shape {
                            width: area.sides()[0],
                            height: area.sides()[1],
                            high: band.high,
                            modes: style.modes,
                            planes: u16::from(planes) + u16::from(region) - block.zero_planes(),
                            most: planes,
                            region,
                        };
                        let corner = [0, 1].map(|side| {
                            let offset = area.0[side][0] - band.area.0[side][0];
                            start[side] + usize::try_from(offset).unwrap_or(usize::MAX)
                        });
                        let pieces = || self.packets.pieces(block, self.data);
                        if pieces().nth(1).is_some() {
                            let len = pieces().map(|(bytes, _)| bytes.len()).sum();
                            budget.clear(&mut self.joined, len)?;
                        }
                        let decoded = self.decoder.decode(&shape, pieces(), &mut self.joined);
                        let stored = decoded.and_then(|coefficients| {
                            let to = &mut plane[corner[1] * stride + corner[0]..];
                            store(coefficients, area.sides(), half, to, stride)
                                .ok_or("a coefficient has more than 31 bits")
                        });
                        stored
                            .map_err(|damage| self.coding.damaged(component, resolution, damage))?;
                    }
                }
            }
            if resolution > 0 {
                undo(plane, stride, &level.area, lines);
            }
        }
        Ok(())
    }

    /// The most bit planes of the coefficients of a subband, and half its quantization step.
    fn step(&self, component: u16, resolution: u8, band: &Band) -> Result<(u8, f32), CodecError> {
        let quantization = self.coding.quantization(component);
        let subband = band.number(resolution);
        let step = quantization.step(subband)?;
        // T.800 Equation E-3, by the nominal range of the subband (Equation E-4).
        let range = i32::from(self.precision) + band.gain();
        let size = 2_f32.powi(range - step.exponent) * (1.0 + f32::from(step.mantissa) / 2048.0);
        Ok((most_planes(quantization, subband)?, size / 2.0))
    }
}
