//! Where the frames of encapsulated Pixel Data start (PS3.5 Annex A.4, PS3.3 §C.7.6.3.1.8).

use std::borrow::Cow;

use crate::codecs::decode::{count, len};

use super::budget::{Excess, reserve};

/// The length of the header of an item (PS3.5 §7.5).
const ITEM_HEADER: u64 = 8;

/// The offset table of Pixel Data with one fragment for each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Tables {
    /// The entries of the Basic Offset Table, one for each frame.
    Basic(Vec<u32>),
    /// Those of the Extended Offset Table (7FE0,0001), where one does not fit 32 bits. The basic one
    /// is empty then.
    Extended(Vec<u64>),
}

impl Tables {
    /// The tables for frames whose fragments have these lengths, each an even number.
    pub(super) fn of(
        fragments: impl ExactSizeIterator<Item = u64> + Clone,
    ) -> Result<Self, Excess> {
        let number = fragments.len();
        let offsets = fragments.scan(0_u64, |next, length| {
            let offset = *next;
            *next = next.saturating_add(ITEM_HEADER).saturating_add(length);
            Some(offset)
        });
        // They ascend.
        let last = offsets.clone().last().unwrap_or(0);
        if u32::try_from(last).is_ok() {
            let mut basic = Vec::new();
            reserve(&mut basic, number)?;
            basic.extend(offsets.filter_map(|offset| u32::try_from(offset).ok()));
            return Ok(Self::Basic(basic));
        }
        let mut extended = Vec::new();
        reserve(&mut extended, number)?;
        extended.extend(offsets);
        Ok(Self::Extended(extended))
    }

    /// The tables for `fragments`.
    pub(super) fn for_fragments(fragments: &[Cow<'_, [u8]>]) -> Result<Self, Excess> {
        Self::of(fragments.iter().map(|fragment| len(fragment)))
    }
}

/// The value of Encapsulated Pixel Data Value Total Length (7FE0,0003): the length of the fragments
/// together, without the padding of the last. `lengths` are those of the frames without padding.
pub(super) fn total_length(fragments: &[Cow<'_, [u8]>], lengths: &[u64]) -> u64 {
    let all = fragments
        .iter()
        .fold(0, |sum: u64, fragment| sum.saturating_add(len(fragment)));
    let padding = fragments
        .last()
        .zip(lengths.last())
        .map_or(0, |(fragment, length)| {
            count(fragment.len()).saturating_sub(*length)
        });
    all.saturating_sub(padding)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: REQ-CODEC-0011
    #[test]
    fn an_offset_counts_the_item_headers() {
        assert_eq!(Tables::of([10].into_iter()), Ok(Tables::Basic(vec![0])));
        assert_eq!(
            Tables::of([10, 2, 4].into_iter()),
            Ok(Tables::Basic(vec![0, 18, 28]))
        );
    }

    /// Without the 4 GiB it takes to get there.
    // Covers: REQ-CODEC-0011
    #[test]
    fn the_extended_table_is_for_offsets_beyond_32_bits() {
        let last = u64::from(u32::MAX) - 7;
        assert_eq!(
            Tables::of([last - 1, 2].into_iter()),
            Ok(Tables::Basic(vec![0, u32::MAX]))
        );
        assert_eq!(
            Tables::of([last, 2, 2].into_iter()),
            Ok(Tables::Extended(vec![0, 0x1_0000_0000, 0x1_0000_000A]))
        );
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn the_total_length_leaves_out_the_padding_of_the_last_fragment_alone() {
        let fragments = [vec![0; 4].into(), vec![0; 6].into()];
        assert_eq!(total_length(&fragments, &[3, 5]), 9);
        assert_eq!(total_length(&fragments, &[3, 6]), 10);
        assert_eq!(total_length(&[], &[]), 0);
    }
}
