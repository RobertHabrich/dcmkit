//! How much Pixel Data a conversion makes, and native Pixel Data as it is made.

use std::borrow::Cow;

use crate::codecs::decode::{count, len};

/// The most bytes a value of defined length has: an even number below the undefined length (PS3.5
/// §7.1.1).
pub(super) const MAX_VALUE_LEN: u64 = 0xFFFF_FFFE;

/// Why Pixel Data cannot be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Excess {
    /// It is over the limit.
    Limit { needed: u64, limit: u64 },
    /// There is no memory for it.
    Memory { needed: u64 },
}

/// What a conversion may still make of Pixel Data, all of it together.
#[derive(Debug)]
pub(super) struct Budget {
    limit: u64,
    used: u64,
}

impl Budget {
    pub(super) const fn new(limit: u64) -> Self {
        Self { limit, used: 0 }
    }

    /// Whether `more` bytes are within the limit.
    pub(super) const fn check(&self, more: u64) -> Result<(), Excess> {
        let needed = self.used.saturating_add(more);
        if needed > self.limit {
            return Err(Excess::Limit {
                needed,
                limit: self.limit,
            });
        }
        Ok(())
    }

    /// [`check`](Self::check) for a native value, which has a limit of its own.
    pub(super) const fn check_value(&self, more: u64) -> Result<(), Excess> {
        if more > MAX_VALUE_LEN {
            return Err(Excess::Limit {
                needed: more,
                limit: MAX_VALUE_LEN,
            });
        }
        self.check(more)
    }

    /// Takes `more` bytes.
    pub(super) const fn take(&mut self, more: u64) -> Result<(), Excess> {
        if let Err(excess) = self.check(more) {
            return Err(excess);
        }
        self.used = self.used.saturating_add(more);
        Ok(())
    }
}

/// The length of a native value of `frames` frames of `frame_bits` each, which follow each other
/// without a gap (PS3.5 §8.1.1), padded to an even number of bytes; saturating.
pub(super) fn native_value_len(frame_bits: u64, frames: usize) -> u64 {
    let bits = u128::from(frame_bits) * u128::from(count(frames));
    u64::try_from(bits.div_ceil(8).next_multiple_of(2)).unwrap_or(u64::MAX)
}

/// The value of native Pixel Data, made frame by frame.
#[derive(Debug, Default)]
pub(super) struct NativeValue {
    bytes: Vec<u8>,
    bits: u64,
    /// The length it will have, with its padding.
    len: usize,
}

impl NativeValue {
    /// A value that will have `len` bytes.
    pub(super) fn new(len: u64) -> Result<Self, Excess> {
        Ok(Self {
            bytes: Vec::new(),
            bits: 0,
            len: usize::try_from(len).map_err(|_| Excess::Memory { needed: len })?,
        })
    }

    /// Adds a frame of `frame_bits`, in as few bytes as they need, with 0 in the bits it does not
    /// use.
    pub(super) fn push(&mut self, frame: &[u8], frame_bits: u64) -> Result<(), Excess> {
        self.reserve(frame.len())?;
        // Below 8.
        let shift = self.bits % 8;
        if shift == 0 {
            self.bytes.extend_from_slice(frame);
        } else {
            for byte in frame {
                if let Some(last) = self.bytes.last_mut() {
                    *last |= byte << shift;
                }
                self.bytes.push(byte >> (8 - shift));
            }
        }
        self.bits = self.bits.saturating_add(frame_bits);
        // A frame that ends within the byte it was shifted to leaves an empty one.
        let used = usize::try_from(self.bits.div_ceil(8)).unwrap_or(usize::MAX);
        self.bytes.truncate(used);
        Ok(())
    }

    /// The value, padded to an even length.
    pub(super) fn finish(mut self) -> Result<Vec<u8>, Excess> {
        if !self.bytes.len().is_multiple_of(2) {
            self.reserve(1)?;
            self.bytes.push(0);
        }
        Ok(self.bytes)
    }

    /// Makes room for `more` bytes: twice what there is, since the frames to come need it, but no
    /// more than the whole value takes. So what a hostile image claims takes no memory before its
    /// frames decode.
    fn reserve(&mut self, more: usize) -> Result<(), Excess> {
        let needed = self.bytes.len().saturating_add(more);
        if needed <= self.bytes.capacity() {
            return Ok(());
        }
        let room = (self.bytes.capacity().saturating_mul(2))
            .min(self.len)
            .max(needed);
        let additional = room - self.bytes.len();
        reserve(&mut self.bytes, additional)
    }
}

/// What Pixel Data holds in fragments: the encoded frames, one fragment each.
#[derive(Debug)]
pub(super) struct Fragments {
    /// The bytes of each.
    frames: Vec<Cow<'static, [u8]>>,
    /// The length of each frame without its padding.
    lengths: Vec<u64>,
    /// How many frames there will be.
    total: usize,
}

impl Fragments {
    /// What a frame takes beside its bytes, at the most of what it takes while the frames are encoded
    /// and what it takes while the result is written, halved, as a limit is for half of what is in
    /// use.
    ///
    /// - While they are encoded, the list of fragments and that of lengths grow. One that does is
    ///   there twice, with room for up to two entries for each frame in the new one: 3 · 24 and 3 · 8
    ///   bytes. The memory of a fragment has a header of its own, or a least size: 32.
    /// - While it is written, the lists have an entry for each frame, 24 + 8, and there are the offset
    ///   tables, 8 + 8 + 8 at most, the 32 of the fragment, and what the writer reserves for one beside
    ///   its bytes and its own entry in the tables, 24 + 16.
    ///
    /// Either is within 144.
    pub(super) const OVERHEAD: u64 = 72;

    /// For the fragments of `total` frames, which take no memory before they are there.
    pub(super) const fn new(total: usize) -> Self {
        Self {
            frames: Vec::new(),
            lengths: Vec::new(),
            total,
        }
    }

    /// The least that all frames take, whatever is in them.
    pub(super) fn least_len(&self) -> u64 {
        count(self.total).saturating_mul(Self::OVERHEAD)
    }

    /// Adds the fragment of a frame, and the length of the frame without its padding.
    pub(super) fn push(
        &mut self,
        budget: &mut Budget,
        mut fragment: Vec<u8>,
        length: u64,
    ) -> Result<(), Excess> {
        budget.take(len(&fragment).saturating_add(Self::OVERHEAD))?;
        make_room(&mut self.frames, self.total)?;
        make_room(&mut self.lengths, self.total)?;
        // An encoder makes room for the worst case, and all fragments are kept.
        fragment.shrink_to_fit();
        self.frames.push(Cow::Owned(fragment));
        self.lengths.push(length);
        Ok(())
    }

    /// The fragments, and the length of each frame.
    pub(super) fn into_parts(self) -> (Vec<Cow<'static, [u8]>>, Vec<u64>) {
        (self.frames, self.lengths)
    }
}

/// Makes room in `list` for one more: twice what there is, but no more than for `total`.
fn make_room<T>(list: &mut Vec<T>, total: usize) -> Result<(), Excess> {
    if list.len() < list.capacity() {
        return Ok(());
    }
    let room = (list.capacity().saturating_mul(2))
        .clamp(4, total.max(4))
        .max(list.len() + 1);
    reserve(list, room - list.len())
}

/// Makes room in `list` for `more`, and no more than that.
pub(super) fn reserve<T>(list: &mut Vec<T>, more: usize) -> Result<(), Excess> {
    list.try_reserve_exact(more).map_err(|_| {
        let entries = count(list.len().saturating_add(more));
        Excess::Memory {
            needed: entries.saturating_mul(count(size_of::<T>())),
        }
    })
}

#[cfg(test)]
mod tests {
    use proptest::collection::vec;
    use proptest::prelude::*;

    use super::*;

    // Covers: REQ-CODEC-0011
    #[test]
    fn a_budget_is_one_for_all() {
        let mut budget = Budget::new(10);
        budget.take(6).unwrap();
        let excess = Excess::Limit {
            needed: 11,
            limit: 10,
        };
        assert_eq!(budget.check(5), Err(excess));
        assert_eq!(budget.take(5), Err(excess));
        budget.take(4).unwrap();
        assert!(budget.take(1).is_err());

        let budget = Budget::new(u64::MAX);
        assert!(budget.check_value(MAX_VALUE_LEN).is_ok());
        assert_eq!(
            budget.check_value(MAX_VALUE_LEN + 1),
            Err(Excess::Limit {
                needed: 0xFFFF_FFFF,
                limit: MAX_VALUE_LEN
            })
        );
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn the_length_of_a_value_counts_bits_and_pads_once() {
        assert_eq!(native_value_len(9, 1), 2);
        assert_eq!(
            native_value_len(9, 2),
            4,
            "18 bits are 3 bytes, and 1 of padding"
        );
        assert_eq!(native_value_len(24, 1), 4);
        assert_eq!(native_value_len(u64::MAX, usize::MAX), u64::MAX);
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

        // Covers: REQ-CODEC-0011
        #[test]
        fn frames_of_bits_follow_each_other_without_a_gap(
            frame_bits in 1_u64..40,
            frames in vec(any::<u64>(), 1..12),
        ) {
            let mut value =
                NativeValue::new(native_value_len(frame_bits, frames.len())).unwrap();
            let mut bits = Vec::new();
            for frame in &frames {
                let frame = frame & ((1 << frame_bits) - 1);
                bits.extend((0..frame_bits).map(|bit| frame >> bit & 1));
                let bytes = usize::try_from(frame_bits.div_ceil(8)).unwrap();
                value.push(&frame.to_le_bytes()[..bytes], frame_bits).unwrap();
            }
            let bytes = value.finish().unwrap();
            prop_assert_eq!(count(bytes.len()), native_value_len(frame_bits, frames.len()));
            bits.resize(bytes.len() * 8, 0);
            let packed = bytes.iter().flat_map(|byte| (0..8).map(move |bit| u64::from(byte >> bit & 1)));
            prop_assert!(packed.eq(bits));
        }
    }
}
