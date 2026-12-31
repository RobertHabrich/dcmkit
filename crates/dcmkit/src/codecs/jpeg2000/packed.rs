//! Packet headers that are not with their packets, but together in segments PPM of the main header, or PPT of
//! the tile-parts (T.800 §A.7.4, §A.7.5).
//!
//! They stay in the codestream, in as many pieces as they are in, until a tile is decoded.

use std::borrow::Cow;

use crate::codecs::CodecError;
use crate::codecs::decode::count;
use crate::codecs::jpeg2000::Jpeg2000Error;
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::headers::{TilePart, marker};

/// A segment PPM or PPT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Segment<'c> {
    /// Its number among those of the header, and where that is.
    index: u8,
    at: usize,
    content: &'c [u8],
}

/// The segments of a header, PPM of the main one or PPT of a tile-part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Segments<'c> {
    list: Vec<Segment<'c>>,
}

/// The bytes from the start of a segment to its number: the marker and the length.
const BEFORE_INDEX: usize = 4;

/// The error for the segment whose number is at `at`: what it has is not what its header or the packets
/// need.
fn wrong_length(marker: u8, at: usize) -> Jpeg2000Error {
    Jpeg2000Error::SegmentLength {
        marker,
        offset: count(at - BEFORE_INDEX),
    }
}

impl<'c> Segments<'c> {
    pub(super) const fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Adds a segment of this content, which is at `at`.
    pub(super) fn push(
        &mut self,
        marker: u8,
        content: &'c [u8],
        at: usize,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        let Some((&index, content)) = content.split_first() else {
            return Err(wrong_length(marker, at).into());
        };
        // There are 256 numbers, so that no list is longer.
        if self.list.len() > usize::from(u8::MAX) {
            self.sort(marker)?;
        }
        budget.push(&mut self.list, Segment { index, at, content })
    }

    /// Puts them in the order of their numbers, which count from 0. An error if one is there twice, or not
    /// at all.
    fn sort(&mut self, marker: u8) -> Result<(), Jpeg2000Error> {
        self.list
            .sort_unstable_by_key(|segment| (segment.index, segment.at));
        let wrong =
            (self.list.iter().enumerate()).find(|(at, segment)| usize::from(segment.index) != *at);
        match wrong {
            Some((_, segment)) => Err(Jpeg2000Error::InvalidParameter {
                parameter: if marker == marker::PPM {
                    "Zppm"
                } else {
                    "Zppt"
                },
                value: segment.index.into(),
                offset: count(segment.at),
            }),
            None => Ok(()),
        }
    }
}

/// A piece of the packet headers of a tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Piece<'c> {
    tile: u16,
    /// Its place among all pieces.
    number: u32,
    bytes: &'c [u8],
    /// The marker of its segment, and where its number is.
    marker: u8,
    at: usize,
}

/// The packet headers of all tiles that have them apart from their packets. A tile that has a piece has all of
/// them here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Packed<'c> {
    pieces: Vec<Piece<'c>>,
}

impl<'c> Packed<'c> {
    fn push(
        &mut self,
        tile: u16,
        (marker, at): (u8, usize),
        bytes: &'c [u8],
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        let number = u32::try_from(self.pieces.len()).map_err(|_| budget.too_many())?;
        let piece = Piece {
            tile,
            number,
            bytes,
            marker,
            at,
        };
        budget.push(&mut self.pieces, piece)
    }

    /// Adds the segments PPT of the next tile-part, one of `tile`, and frees their list.
    pub(super) fn add_tile_part(
        &mut self,
        tile: u16,
        mut segments: Segments<'c>,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        segments.sort(marker::PPT)?;
        for segment in &segments.list {
            self.push(tile, (marker::PPT, segment.at), segment.content, budget)?;
        }
        budget.free(segments.list);
        Ok(())
    }

    /// Adds the segments PPM. One after the other, they have for each of the tile-parts, in the order of the
    /// codestream, how many bytes of packet headers it has, in four bytes, and these. Both can go over the
    /// end of a segment. An error if they have more or less than that.
    pub(super) fn add_main(
        &mut self,
        segments: &mut Segments<'c>,
        parts: &[TilePart],
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        segments.sort(marker::PPM)?;
        let mut rest = segments.list.iter().copied().peekable();
        let last = segments.list.last().map_or(BEFORE_INDEX, |last| last.at);
        // The next bytes, at most `most`, and where their segment has its number.
        let mut next = |most: usize| {
            while rest.next_if(|segment| segment.content.is_empty()).is_some() {}
            let segment = rest.peek_mut()?;
            let len = segment.content.len().min(most);
            let (bytes, after) = segment.content.split_at(len);
            segment.content = after;
            Some((bytes, segment.at))
        };
        let short = || wrong_length(marker::PPM, last);
        for part in parts {
            let mut len = 0_u32;
            let mut at = last;
            for _ in 0..size_of::<u32>() {
                let (byte, segment) = next(1).ok_or_else(short)?;
                len = byte
                    .iter()
                    .fold(len, |len, byte| len << 8 | u32::from(*byte));
                at = segment;
            }
            let mut left = usize::try_from(len).unwrap_or(usize::MAX);
            if left == 0 {
                // Its place is known all the same.
                self.push(part.tile, (marker::PPM, at), &[], budget)?;
            }
            while left > 0 {
                let (bytes, at) = next(left).ok_or_else(short)?;
                left -= bytes.len();
                self.push(part.tile, (marker::PPM, at), bytes, budget)?;
            }
        }
        match next(1) {
            Some((_, at)) => Err(wrong_length(marker::PPM, at).into()),
            None => Ok(()),
        }
    }

    /// Is called once all are there: puts those of a tile together, in their order.
    pub(super) fn finish(&mut self) {
        self.pieces
            .sort_unstable_by_key(|piece| (piece.tile, piece.number));
    }

    /// The pieces of a tile, if it has its packet headers here.
    pub(super) fn of_tile(&self, tile: u32) -> Option<Pieces<'_>> {
        let start = self
            .pieces
            .partition_point(|piece| u32::from(piece.tile) < tile);
        let pieces = self.pieces.get(start..).unwrap_or_default();
        let end = pieces.partition_point(|piece| u32::from(piece.tile) == tile);
        let pieces = Pieces(&pieces[..end]);
        (!pieces.0.is_empty()).then_some(pieces)
    }
}

/// The pieces of the packet headers of a tile, one at least.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pieces<'h>(&'h [Piece<'h>]);

impl<'h> Pieces<'h> {
    /// The bytes of all.
    pub(super) fn len(self) -> usize {
        self.0.iter().map(|piece| piece.bytes.len()).sum()
    }

    /// They as one.
    pub(super) fn joined(self, budget: &mut Budget) -> Result<Cow<'h, [u8]>, CodecError> {
        if let [piece] = self.0 {
            return Ok(Cow::Borrowed(piece.bytes));
        }
        let mut all = budget.room(self.len())?;
        for piece in self.0 {
            all.extend_from_slice(piece.bytes);
        }
        Ok(Cow::Owned(all))
    }

    /// The error for packet headers that end before the last packet, in the last segment, or that have more
    /// than those of all packets, by the segment that has the byte at `end`, the first that is left over.
    pub(super) fn wrong(self, end: Option<usize>) -> Jpeg2000Error {
        let mut before = 0;
        let of_end = self.0.iter().find(|piece| {
            before += piece.bytes.len();
            end.is_some_and(|end| end < before)
        });
        let piece = of_end.or(self.0.last());
        piece.map_or(Jpeg2000Error::NoStart, |piece| {
            wrong_length(piece.marker, piece.at)
        })
    }
}
