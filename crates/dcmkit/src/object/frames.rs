//! The frames of encapsulated Pixel Data: which fragments make up each, worked out in one place
//! for fragments that were read and for fragments left unread.

mod layout;

use std::fmt;

use crate::core::Tag;
use crate::dictionary::{self, tags};
use crate::object::element::ValueError;

pub use layout::FrameLayout;

/// The length of the tag and length of an item, which precede each fragment (PS3.5 §7.5, Table
/// 7.5-1).
const ITEM_HEADER_LEN: u64 = 8;

/// The frames of encapsulated Pixel Data (PS3.5 Annex A.4): the fragments of each, in order. `F`
/// is a fragment that was read, or the [`ByteRange`](crate::object::ByteRange) of one left unread.
///
/// Made by [`EncapsulatedPixelData::frames`](crate::object::EncapsulatedPixelData::frames) and
/// [`DeferredPixelData::frames`](crate::object::DeferredPixelData::frames), by the same rules. A
/// frame is one or more whole fragments, up to where the next frame starts, and the last frame
/// ends with the last fragment. Where frames start is told by
///
/// - the Extended Offset Table (7FE0,0001) with its lengths (7FE0,0002), if the [`FrameLayout`]
///   has them. Each frame is then one fragment, and each length is that of the fragment, or one
///   less where the fragment ends with a byte of padding (PS3.3 §C.7.6.3.1.8). The frame is the
///   whole fragment, with that byte;
/// - otherwise the Basic Offset Table, unless it is empty;
/// - otherwise the Number of Frames (0028,0008): with none, or 1, all fragments are one frame, and
///   with as many frames as there are fragments, each fragment is a frame. Any other number does
///   not settle it ([`FrameError::Unsettled`]).
///
/// What the fragments hold is not looked at here. Where there are more of them than frames,
/// [`ImageFrames`](crate::codecs::ImageFrames) goes on to look for the starts of the compressed
/// frames in them, which takes knowing the transfer syntax.
///
/// An entry of either table is the offset of the fragment a frame starts with, counted from the
/// first fragment's item tag to its item tag. The first is 0, each names a fragment after the
/// previous entry's, and there are as many as the Number of Frames, if one is given. A table that
/// breaks one of these rules is refused as a whole, with a [`FrameError`] that names it, as are an
/// Extended Offset Table and lengths that do not fit each other or the fragments.
///
/// The standard does not permit a Basic Offset Table that is not empty beside an Extended one
/// (PS3.5 Annex A.4). It is accepted where both are valid and give the same frames, and is an error
/// otherwise.
///
/// For Pixel Data left unread the caller passes the Basic Offset Table, and one that does not have
/// the recorded length is refused before any of this ([`FrameError::BasicOffsetTableLength`]).
///
/// Finding the frames walks all fragments. To go through the frames of an image, keep this rather
/// than asking for it again for each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frames<'f, F> {
    /// All fragments, those of every frame.
    fragments: &'f [F],
    /// The index of each frame's first fragment, ascending from 0, each within `fragments`.
    starts: Vec<usize>,
}

impl<'f, F> Frames<'f, F> {
    /// The frames of `fragments`, whose lengths `fragment_len` tells, by the rules above.
    pub(super) fn find(
        fragments: &'f [F],
        fragment_len: impl Fn(&F) -> u64,
        basic_offset_table: &[u32],
        layout: &FrameLayout,
    ) -> Result<Self, FrameError> {
        if fragments.is_empty() {
            return Err(FrameError::NoFragments);
        }
        let number_of_frames = layout.number_of_frames;
        let lengths = || fragments.iter().map(&fragment_len);

        let basic = if basic_offset_table.is_empty() {
            None
        } else {
            let (table, entries) = (OffsetTable::Basic, basic_offset_table);
            let starts = starts_in_table(lengths(), table, entries, number_of_frames)?;
            Some(Self { fragments, starts })
        };
        if let Some(table) = &layout.extended_offset_table {
            table.check()?;
            let (name, entries) = (OffsetTable::Extended, &table.offsets);
            let starts = starts_in_table(lengths(), name, entries, number_of_frames)?;
            let extended = Self { fragments, starts };
            extended.check_one_fragment_each(&table.lengths, fragment_len)?;
            if let Some(basic) = basic {
                extended.check_same(&table.offsets, &basic, basic_offset_table)?;
            }
            return Ok(extended);
        }
        if let Some(basic) = basic {
            return Ok(basic);
        }

        let starts = match number_of_frames {
            None | Some(1) => vec![0],
            Some(frames) if frames == fragments.len() => (0..frames).collect(),
            Some(number_of_frames) => {
                return Err(FrameError::Unsettled {
                    fragments: fragments.len(),
                    number_of_frames,
                });
            }
        };
        Ok(Self { fragments, starts })
    }

    /// The `number_of_frames` frames of `fragments` by what the fragments hold, for where
    /// [`find`](Self::find) ends in [`FrameError::Unsettled`]: each fragment that begins with the
    /// start of a codestream starts a frame. `starts` are the indexes of these, ascending.
    pub(crate) fn at_starts(
        fragments: &'f [F],
        starts: Vec<usize>,
        number_of_frames: usize,
    ) -> Result<Self, FrameError> {
        if starts.first() != Some(&0) {
            return Err(FrameError::FirstFragmentNoStart {
                fragments: fragments.len(),
                starts: starts.len(),
                number_of_frames,
            });
        }
        if starts.len() != number_of_frames {
            return Err(FrameError::CodestreamStarts {
                fragments: fragments.len(),
                starts: starts.len(),
                number_of_frames,
            });
        }
        Ok(Self { fragments, starts })
    }

    /// Checks that each of these frames, of an Extended Offset Table, is one fragment of the length
    /// the table's `lengths` give, of which there are as many as frames.
    fn check_one_fragment_each(
        &self,
        lengths: &[u64],
        fragment_len: impl Fn(&F) -> u64,
    ) -> Result<(), FrameError> {
        for (index, (frame, &length)) in self.iter().zip(lengths).enumerate() {
            let [fragment] = frame else {
                return Err(FrameError::SeveralFragments {
                    index,
                    fragments: frame.len(),
                });
            };
            let fragment = fragment_len(fragment);
            // The length does not count the byte that pads a bitstream of odd length.
            let unpadded = fragment.is_multiple_of(2) && fragment.checked_sub(1) == Some(length);
            if length != fragment && !unpadded {
                return Err(FrameError::ExtendedOffsetTableLength {
                    index,
                    length,
                    fragment,
                });
            }
        }
        Ok(())
    }

    /// Checks that these frames, those of an Extended Offset Table with the entries `offsets`, are
    /// those of the Basic Offset Table `basic_offset_table`.
    fn check_same(
        &self,
        offsets: &[u64],
        basic: &Self,
        basic_offset_table: &[u32],
    ) -> Result<(), FrameError> {
        // Every fragment starts a frame here, so where the tables differ, the basic one has skipped
        // a fragment, and never has an entry more.
        let differs = |&(index, start): &(usize, &usize)| basic.starts.get(index) != Some(start);
        match self.starts.iter().enumerate().find(differs) {
            None => Ok(()),
            Some((index, _)) => Err(FrameError::OffsetTablesDisagree {
                index,
                basic: basic_offset_table.get(index).copied(),
                extended: offsets.get(index).copied().unwrap_or_default(),
            }),
        }
    }

    /// The number of frames.
    #[must_use]
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Whether there are no frames. There is always one: fragments that make up no frame are a
    /// [`FrameError`].
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// The fragments of frame `index`, counted from 0, or `None` past the last frame.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&'f [F]> {
        let (&start, later) = self.starts.get(index..)?.split_first()?;
        let end = later.first().copied().unwrap_or(self.fragments.len());
        self.fragments.get(start..end)
    }

    /// The fragments of each frame, in order.
    pub fn iter(&self) -> impl Iterator<Item = &'f [F]> {
        // Never the default: there is a frame at every index below `len`.
        (0..self.len()).map(|index| self.get(index).unwrap_or_default())
    }
}

/// The index of the fragment each of `entries`, those of `table`, names, for fragments of these
/// lengths: the rules that hold for both tables.
fn starts_in_table<E: Copy + Into<u64>>(
    lengths: impl Iterator<Item = u64>,
    table: OffsetTable,
    entries: &[E],
    number_of_frames: Option<usize>,
) -> Result<Vec<usize>, FrameError> {
    if let Some(number_of_frames) = number_of_frames.filter(|&frames| frames != entries.len()) {
        return Err(FrameError::OffsetTableCount {
            table,
            entries: entries.len(),
            number_of_frames,
        });
    }

    // Ends before a fragment whose offset is past `u64::MAX`, which no entry can name.
    let mut offsets = lengths
        .scan(Some(0_u64), |next, length| {
            let offset = (*next)?;
            *next = offset
                .checked_add(ITEM_HEADER_LEN)
                .and_then(|value| value.checked_add(length));
            Some(offset)
        })
        .enumerate();

    // Each entry goes on from the fragment after the previous entry's, so one that repeats or goes
    // back is not found, and the walk ends.
    let mut starts = Vec::new();
    for (index, &entry) in entries.iter().enumerate() {
        let offset = entry.into();
        if index == 0 && offset != 0 {
            return Err(FrameError::OffsetTableStart { table, offset });
        }
        let (start, _) = offsets
            .find(|&(_, at)| at >= offset)
            .filter(|&(_, at)| at == offset)
            .ok_or(FrameError::OffsetTableEntry {
                table,
                index,
                offset,
            })?;
        starts.push(start);
    }
    Ok(starts)
}

/// One of the two tables that tell where the frames of encapsulated Pixel Data start, in a
/// [`FrameError`]. Its text is the table's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OffsetTable {
    /// The Basic Offset Table, the first item of the Pixel Data (PS3.5 Annex A.4).
    Basic,
    /// The Extended Offset Table (7FE0,0001) (PS3.3 §C.7.6.3.1.8).
    Extended,
}

impl fmt::Display for OffsetTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Basic => "Basic Offset Table",
            Self::Extended => "Extended Offset Table",
        })
    }
}

/// Why the frames of encapsulated Pixel Data cannot be told apart: what [`FrameLayout::of`] cannot
/// read from the data set, and what breaks the rules [`Frames`] has.
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum FrameError {
    /// The value of the attribute was left unread ([`Value::Deferred`]), as a reader that defers
    /// large values does with a long Extended Offset Table. Read it with [`DataElement::load`] and
    /// put it in the data set first.
    ///
    /// [`Value::Deferred`]: crate::object::Value::Deferred
    /// [`DataElement::load`]: crate::object::DataElement::load
    #[error(
        "the value of {} was left unread; read it with `DataElement::load` and put it in the data \
         set first",
        Named(*tag)
    )]
    Deferred {
        /// The attribute.
        tag: Tag,
    },

    /// The data set was read in part and does not hold the attribute, which may be in the rest
    /// ([`Dataset::unread_from`](crate::object::Dataset::unread_from)).
    #[error("the data set was read in part, and {} may be in the rest", Named(*tag))]
    NotReached {
        /// The attribute.
        tag: Tag,
    },

    /// The value of the attribute does not read as one of its VR, IS or OV (UV is read too): the
    /// element has another VR, a length that is no whole number of values, or text that is no value
    /// of the VR.
    #[error("{} is not valid: {source}", Named(*tag))]
    Value {
        /// The attribute.
        tag: Tag,
        /// What is wrong with it.
        source: ValueError,
    },

    /// Number of Frames (0028,0008) has more than one value.
    #[error("{} has {count} values, not one", Named(tags::NUMBER_OF_FRAMES))]
    SeveralNumbersOfFrames {
        /// How many.
        count: usize,
    },

    /// Number of Frames (0028,0008) is 0 or negative.
    #[error(
        "{} is {value}, which is no number of frames",
        Named(tags::NUMBER_OF_FRAMES)
    )]
    NumberOfFrames {
        /// The value.
        value: i32,
    },

    /// The data set has only one of Extended Offset Table (7FE0,0001) and Extended Offset Table
    /// Lengths (7FE0,0002), which is required with it and means nothing without it (PS3.3
    /// §C.7.6.3).
    #[error("{} is missing beside {}", Named(*missing), Named(*present))]
    ExtendedOffsetTableIncomplete {
        /// The attribute the data set has.
        present: Tag,
        /// The one it does not have.
        missing: Tag,
    },

    /// The Extended Offset Table has no entries, which is not permitted (PS3.3 §C.7.6.3).
    #[error("the Extended Offset Table is empty")]
    ExtendedOffsetTableEmpty,

    /// The Extended Offset Table has not as many entries as there are Extended Offset Table
    /// Lengths (7FE0,0002).
    #[error("the Extended Offset Table has {offsets} entries, but {lengths} lengths")]
    ExtendedOffsetTableLengthCount {
        /// The number of entries.
        offsets: usize,
        /// The number of lengths.
        lengths: usize,
    },

    /// The Basic Offset Table passed for Pixel Data left unread is not the one recorded there: it
    /// has another number of entries, or the recorded length is not a whole number of them. Pass
    /// what [`load_offset_table`](crate::object::DeferredPixelData::load_offset_table) returns.
    #[error(
        "{entries} entries were passed for a Basic Offset Table of {recorded} bytes, 4 for each \
         entry; pass what `load_offset_table` returns"
    )]
    BasicOffsetTableLength {
        /// The length of the table in bytes, as recorded in
        /// [`offset_table`](crate::object::DeferredPixelData::offset_table).
        recorded: u32,
        /// The number of entries passed.
        entries: usize,
    },

    /// There are no fragments, so there is no frame.
    #[error("the encapsulated Pixel Data has no fragments")]
    NoFragments,

    /// The table has not one entry for each frame of the Number of Frames (0028,0008).
    #[error("the {table} has {entries} entries for {number_of_frames} frames")]
    OffsetTableCount {
        /// The table.
        table: OffsetTable,
        /// The number of its entries.
        entries: usize,
        /// The Number of Frames given.
        number_of_frames: usize,
    },

    /// The first entry of the table is not 0, the offset of the first fragment, as it always is
    /// (PS3.5 Annex A.4, PS3.3 §C.7.6.3.1.8): the fragments before the one it names would be in no
    /// frame.
    #[error("the first entry of the {table} is {offset}, not 0")]
    OffsetTableStart {
        /// The table.
        table: OffsetTable,
        /// The entry: a byte offset from the first fragment's item tag.
        offset: u64,
    },

    /// An entry of the table is not the offset of a fragment, or not of one after the previous
    /// entry's (PS3.5 Annex A.4, PS3.3 §C.7.6.3.1.8).
    #[error(
        "entry {index} of the {table}, {offset}, is not the offset of a fragment after the \
         previous entry's"
    )]
    OffsetTableEntry {
        /// The table.
        table: OffsetTable,
        /// The position of the entry in the table, counted from 0: the frame it is for.
        index: usize,
        /// The entry: a byte offset from the first fragment's item tag.
        offset: u64,
    },

    /// By the Extended Offset Table a frame has several fragments, up to the next entry's or to the
    /// last one, where each frame is one fragment (PS3.3 §C.7.6.3.1.8).
    #[error("frame {index} has {fragments} fragments by the Extended Offset Table, not one")]
    SeveralFragments {
        /// The frame, counted from 0.
        index: usize,
        /// The number of its fragments.
        fragments: usize,
    },

    /// An Extended Offset Table Length (7FE0,0002) is neither the length of the frame's fragment
    /// nor, for a fragment of even length, one less, its last byte being padding (PS3.3 §C.7.6.3).
    #[error(
        "length {index} of the Extended Offset Table, {length}, is not that of the frame's \
         fragment, {fragment}, with or without a byte of padding"
    )]
    ExtendedOffsetTableLength {
        /// The position of the length, counted from 0: the frame it is for.
        index: usize,
        /// The length given.
        length: u64,
        /// The length of the fragment in bytes.
        fragment: u64,
    },

    /// The Pixel Data has a Basic Offset Table beside an Extended one, which the standard does not
    /// permit (PS3.5 Annex A.4), and they do not give the same frames, although each would do by
    /// itself. The Extended Offset Table has the most frames there can be, one for each fragment,
    /// so the Basic Offset Table has fewer.
    #[error(
        "the offset tables disagree on frame {index}: it is at {extended} by the Extended Offset \
         Table, and {} by the Basic Offset Table",
        at_or_nowhere(*basic)
    )]
    OffsetTablesDisagree {
        /// The first frame they disagree on, counted from 0.
        index: usize,
        /// The entry of the Basic Offset Table, or `None` where the table has ended.
        basic: Option<u32>,
        /// The entry of the Extended Offset Table.
        extended: u64,
    },

    /// There is no offset table, and there are neither as many fragments as frames nor just one
    /// frame, so the number of the fragments does not tell where each frame starts.
    ///
    /// If there are more fragments than frames, [`ImageFrames`](crate::codecs::ImageFrames) can
    /// find them all the same, by the starts of the compressed frames. It returns this if there are
    /// fewer, and for a transfer syntax whose starts it does not know
    /// ([`CodecRegistry::with_codestream_start`](crate::codecs::CodecRegistry::with_codestream_start)).
    #[error(
        "the Basic Offset Table is empty, and {fragments} fragments do not tell where each of \
         {number_of_frames} frames starts"
    )]
    Unsettled {
        /// The number of fragments.
        fragments: usize,
        /// The Number of Frames (0028,0008) given.
        number_of_frames: usize,
    },

    /// There is no offset table, and not as many fragments begin with the start of a codestream,
    /// such as the start marker of a JPEG image, as there are frames: a frame lacks its start, a
    /// fragment within a frame begins with one by accident, or the Number of Frames is wrong.
    /// Which it is cannot be told, and where two of these cancel each other out, there is no error.
    /// Only [`ImageFrames`](crate::codecs::ImageFrames) looks for these starts.
    #[error(
        "the Basic Offset Table is empty, and {starts} of the {fragments} fragments begin with the \
         start of a codestream, for {number_of_frames} frames"
    )]
    CodestreamStarts {
        /// The number of fragments.
        fragments: usize,
        /// How many of them begin with the start of a codestream, the first among them.
        starts: usize,
        /// The Number of Frames (0028,0008) given.
        number_of_frames: usize,
    },

    /// There is no offset table, and the first fragment, with which the first frame starts, does
    /// not begin with the start of a codestream, such as the start marker of a JPEG image. So the
    /// starts, however many there are, do not tell where each frame starts. The Pixel Data is
    /// damaged, or not of the transfer syntax given. Only
    /// [`ImageFrames`](crate::codecs::ImageFrames) looks for these starts.
    #[error(
        "the Basic Offset Table is empty, and the first of the {fragments} fragments does not \
         begin with the start of a codestream, as the first of {number_of_frames} frames has to; \
         {starts} of the others do"
    )]
    FirstFragmentNoStart {
        /// The number of fragments.
        fragments: usize,
        /// How many of them begin with the start of a codestream: none, or later ones.
        starts: usize,
        /// The Number of Frames (0028,0008) given.
        number_of_frames: usize,
    },
}

/// Where a frame is by an entry of a table that may have none for it.
fn at_or_nowhere(entry: Option<u32>) -> String {
    entry.map_or_else(|| "nowhere".to_owned(), |entry| format!("at {entry}"))
}

/// An attribute as messages name it: `Number of Frames (0028,0008)`.
struct Named(Tag);

impl fmt::Display for Named {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(entry) = dictionary::get(self.0) {
            write!(f, "{} ", entry.name)?;
        }
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests;
