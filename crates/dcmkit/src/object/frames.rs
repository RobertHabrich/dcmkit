//! The frames of encapsulated Pixel Data: which fragments make up each, worked out in one place
//! for fragments that were read and for fragments left unread.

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
/// - the Basic Offset Table, unless it is empty: each entry is the offset of the fragment a frame
///   starts with, counted from the first fragment's item tag to its item tag. An entry that is not
///   the offset of a fragment after the previous entry's makes the whole table unusable
///   ([`FrameError::BasicOffsetTableEntry`]). The table counts, whatever the Number of Frames.
///   Its first entry is always 0 (PS3.5 Annex A.4); in a file where it names a later fragment
///   instead, the fragments before that one are in no frame;
/// - otherwise the value of Number of Frames (0028,0008): with none, or 1, all fragments are one
///   frame, and with as many frames as there are fragments, each fragment is a frame. Any other
///   number does not settle it ([`FrameError::Unsettled`]).
///
/// For Pixel Data left unread the caller passes the table, and one that does not have the recorded
/// length is refused before any of this ([`FrameError::BasicOffsetTableLength`]).
///
/// Finding the frames walks all fragments once. To go through the frames of an image, keep this
/// rather than asking for it again for each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frames<'f, F> {
    /// All fragments, those of every frame.
    fragments: &'f [F],
    /// The index of each frame's first fragment, ascending, each within `fragments`.
    starts: Vec<usize>,
}

impl<'f, F> Frames<'f, F> {
    /// The frames of `fragments`, whose lengths `fragment_len` tells, by the rules above.
    pub(super) fn find(
        fragments: &'f [F],
        fragment_len: impl Fn(&F) -> u64,
        offset_table: &[u32],
        number_of_frames: Option<usize>,
    ) -> Result<Self, FrameError> {
        if fragments.is_empty() {
            return Err(FrameError::NoFragments);
        }
        let starts = if offset_table.is_empty() {
            match number_of_frames {
                None | Some(1) => vec![0],
                Some(frames) if frames == fragments.len() => (0..frames).collect(),
                Some(number_of_frames) => {
                    return Err(FrameError::Unsettled {
                        fragments: fragments.len(),
                        number_of_frames,
                    });
                }
            }
        } else {
            starts_in_table(fragments.iter().map(fragment_len), offset_table)?
        };
        Ok(Self { fragments, starts })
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

/// The index of the fragment each entry of a Basic Offset Table names, for fragments of these
/// lengths.
fn starts_in_table(
    lengths: impl Iterator<Item = u64>,
    offset_table: &[u32],
) -> Result<Vec<usize>, FrameError> {
    // Past `u32::MAX` no entry reaches, so an offset that saturates is never one that is looked
    // for.
    let mut offsets = lengths
        .scan(0_u64, |next, length| {
            let offset = *next;
            *next = offset
                .saturating_add(ITEM_HEADER_LEN)
                .saturating_add(length);
            Some(offset)
        })
        .enumerate();

    // Each entry goes on from the fragment after the previous entry's, so one that repeats or goes
    // back is not found, and the walk ends.
    let mut starts = Vec::new();
    for (index, &offset) in offset_table.iter().enumerate() {
        let wanted = u64::from(offset);
        let (start, _) = offsets
            .find(|&(_, at)| at >= wanted)
            .filter(|&(_, at)| at == wanted)
            .ok_or(FrameError::BasicOffsetTableEntry { index, offset })?;
        starts.push(start);
    }
    Ok(starts)
}

/// Why the frames of encapsulated Pixel Data cannot be told apart; [`Frames`] has the rules.
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum FrameError {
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

    /// An entry of the Basic Offset Table is not the offset of a fragment, or not of one after the
    /// previous entry's (PS3.5 Annex A.4).
    #[error(
        "entry {index} of the Basic Offset Table, {offset}, is not the offset of a fragment after \
         the previous entry's"
    )]
    BasicOffsetTableEntry {
        /// The position of the entry in the table, counted from 0: the frame it is for.
        index: usize,
        /// The entry: a byte offset from the first fragment's item tag.
        offset: u32,
    },

    /// The Basic Offset Table is empty, and there are neither as many fragments as frames nor
    /// just one frame, so the fragments do not tell where each frame starts.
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
}

#[cfg(test)]
mod tests;
