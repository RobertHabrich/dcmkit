//! In which order the packets of a tile come (T.800 §B.12).

use crate::codecs::CodecError;
use crate::codecs::decode::count;
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::coding::TileCoding;
use crate::codecs::jpeg2000::headers::{Order, Progression};
use crate::codecs::jpeg2000::packets::{Packets, Place, Source};

/// A precinct in a progression.
#[derive(Debug, Clone, Copy)]
struct Stop {
    /// Its row and column on the reference grid, as an order by position comes to it.
    row: u32,
    column: u32,
    place: Place,
}

/// Reads the packets of the tile from its `data`, in the order that `coding` says, and gives how many
/// bytes they take. `headers` are their headers, if these are apart. An error if a packet is missing, or if
/// there is more in `headers`.
pub(super) fn read<'h>(
    packets: &mut Packets<'h>,
    coding: &TileCoding<'h>,
    data: &[u8],
    headers: Option<&[u8]>,
    budget: &mut Budget,
) -> Result<usize, CodecError> {
    let mut reader = Reader {
        packets,
        coding,
        source: Source {
            data,
            at: 0,
            headers,
            header_at: 0,
        },
        budget,
    };
    let progressions = coding.progressions();
    if progressions.is_empty() {
        reader.go_through(&Progression {
            resolutions: [0, u8::MAX],
            components: [0, u16::MAX],
            layers: u16::MAX,
            order: coding.order(),
        })?;
    }
    for progression in progressions {
        if reader.packets.left == 0 {
            break;
        }
        reader.go_through(progression)?;
    }
    if reader.packets.left > 0 {
        // Some are in none of the progressions.
        return Err(coding.missing_headers(reader.packets.all).into());
    }
    let source = reader.source;
    if let Some(pieces) = coding.packed
        && source.has_headers_left()
    {
        return Err(pieces.wrong(Some(source.header_at)).into());
    }
    Ok(source.at)
}

struct Reader<'t, 'h> {
    packets: &'t mut Packets<'h>,
    coding: &'t TileCoding<'h>,
    source: Source<'t>,
    budget: &'t mut Budget,
}

impl Reader<'_, '_> {
    /// Reads the packets within the bounds of `progression` that did not come before.
    fn go_through(&mut self, progression: &Progression) -> Result<(), CodecError> {
        let end = progression.layers.min(self.coding.layers());
        let mut stops = self.stops(progression, end)?;
        // Those of a component and resolution level are in the order of their precincts, by which none of
        // them has a place before another's.
        match progression.order {
            Order::Lrcp | Order::Rlcp => {}
            Order::Rpcl => stops.sort_unstable_by_key(|stop| {
                (
                    stop.place.resolution,
                    stop.row,
                    stop.column,
                    stop.place.component,
                )
            }),
            Order::Pcrl => stops.sort_unstable_by_key(|stop| {
                (
                    stop.row,
                    stop.column,
                    stop.place.component,
                    stop.place.resolution,
                )
            }),
            Order::Cprl => stops.sort_unstable_by_key(|stop| {
                (
                    stop.place.component,
                    stop.row,
                    stop.column,
                    stop.place.resolution,
                )
            }),
        }
        match progression.order {
            Order::Lrcp => self.by_layer(&stops, end)?,
            Order::Rlcp => {
                for level in
                    stops.chunk_by(|one, next| one.place.resolution == next.place.resolution)
                {
                    self.by_layer(level, end)?;
                }
            }
            Order::Rpcl | Order::Pcrl | Order::Cprl => {
                for stop in &stops {
                    for _ in self.next_layer(stop)..end {
                        self.read(stop)?;
                    }
                }
            }
        }
        self.budget.free(stops);
        Ok(())
    }

    /// The precincts within the bounds of `progression` that have packets left up to layer `end`: by
    /// component, resolution level and precinct, or for the orders that begin with the layer or the
    /// resolution level, by that before the component.
    fn stops(&mut self, progression: &Progression, end: u16) -> Result<Vec<Stop>, CodecError> {
        let mut stops = self.budget.room(0)?;
        let [first, last] = progression.components;
        let components = first..last.min(self.coding.components());
        // Before anything is done for them, as a codestream can have thousands of progressions for each of
        // thousands of tiles, all without a packet.
        self.budget.step(1 + count(components.len()))?;
        let levels = |component: u16| self.packets.components[usize::from(component)].levels;
        let most = components.clone().map(levels).max().unwrap_or(0);
        let [first, last] = progression.resolutions;
        for resolution in first..last.min(most) {
            for component in components.clone() {
                self.budget.step(1)?;
                if resolution >= levels(component) {
                    continue;
                }
                let (level, first) = self.packets.level(component, resolution);
                let [columns, rows] = level.precincts.0;
                let cells = (rows[0]..rows[1])
                    .flat_map(|row| (columns[0]..columns[1]).map(move |column| [column, row]));
                for (precinct, cell) in (first..).zip(cells) {
                    if self.packets.precincts[precinct as usize].next_layer >= end {
                        self.budget.step(1)?;
                        continue;
                    }
                    // Within the image, whose sides are of 32 bits.
                    let position = level.position(&self.coding.area, cell);
                    let [column, row] =
                        position.map(|place| u32::try_from(place).unwrap_or(u32::MAX));
                    let place = Place {
                        component,
                        resolution,
                        precinct,
                    };
                    self.budget.push(&mut stops, Stop { row, column, place })?;
                }
            }
        }
        Ok(stops)
    }

    fn next_layer(&self, stop: &Stop) -> u16 {
        self.packets.precincts[stop.place.precinct as usize].next_layer
    }

    /// Goes through these precincts once for each layer before `end`.
    fn by_layer(&mut self, stops: &[Stop], end: u16) -> Result<(), CodecError> {
        let first = stops.iter().map(|stop| self.next_layer(stop)).min();
        for layer in first.unwrap_or(end)..end {
            for stop in stops {
                if self.next_layer(stop) == layer {
                    self.read(stop)?;
                } else {
                    // It came in a progression before.
                    self.budget.step(1)?;
                }
            }
        }
        Ok(())
    }

    fn read(&mut self, stop: &Stop) -> Result<(), CodecError> {
        (self.packets).read(self.coding, stop.place, &mut self.source, self.budget)
    }
}
