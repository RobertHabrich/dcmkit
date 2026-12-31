//! What decoding a codestream may take, counted where it is taken.
//!
//! The codestream says how finely an image is cut into tiles, precincts, code blocks and layers, and in
//! which order their packets come, whatever the size of the image. So a few hundred bytes can ask for
//! gigabytes of structures, or for minutes of looking for packets that are not there. Each allocation
//! goes through here, before it is made, and so does all work that neither the samples nor the bytes of
//! the codestream account for.

use crate::codecs::CodecError;
use crate::codecs::decode::count;
use crate::codecs::jpeg2000::Jpeg2000Error;

/// How many times the largest frame decoding may take beside it, and how many bytes more, so that a
/// small limit leaves room for the structures that every image takes.
const FRAMES: u64 = 8;
const MORE_BYTES: u64 = 1024 * 1024;

/// The steps that looking for packets and code blocks may take for each sample of the image. One takes
/// about 2 to 4 ns. So they all take less than decoding a sample of an image that was compressed without
/// a loss.
const STEPS_PER_SAMPLE: u64 = 16;
/// Those that every image may take, however small: up to 4 ms.
const LEAST_STEPS: u64 = 1 << 20;

/// The samples for each code block of an image, at least, beyond [`LEAST_BLOCKS`]: those of a block of 16
/// by 16. Few bytes can ask for many coding passes over each block, whose cost is more than that of its
/// samples if these are few.
const SAMPLES_PER_BLOCK: u64 = 256;
/// The code blocks that every image may have, however small: 4 million samples in blocks of 4 by 4.
const LEAST_BLOCKS: u64 = 1 << 18;
/// The most that any image may have, so that their numbers and those of their nodes in the tag trees are
/// of 32 bits. It takes an image of 2^36 samples less 2^26 to come to more by the two limits above, as 16
/// components of 65535 a side have: a frame of 8 GiB with one bit a sample, and of 64 GiB with eight.
const MOST_BLOCKS: u64 = 1 << 28;

/// What is left of what an image may take.
#[derive(Debug)]
pub(super) struct Budget {
    samples: u64,
    steps: u64,
    most_steps: u64,
    blocks: u64,
    bytes: u64,
    most_bytes: u64,
}

impl Budget {
    /// That of an image with this limit on the size of a frame, whose samples are not known yet.
    pub(super) fn new(max_frame_len: usize) -> Self {
        Self {
            samples: 0,
            steps: 0,
            most_steps: LEAST_STEPS,
            blocks: 0,
            bytes: 0,
            most_bytes: count(max_frame_len)
                .saturating_mul(FRAMES)
                .saturating_add(MORE_BYTES),
        }
    }

    /// Says how many samples the image has, in all components.
    pub(super) fn set_samples(&mut self, samples: u64) {
        self.samples = samples;
        self.most_steps = samples
            .saturating_mul(STEPS_PER_SAMPLE)
            .saturating_add(LEAST_STEPS);
    }

    /// Takes `steps`.
    pub(super) fn step(&mut self, steps: u64) -> Result<(), Jpeg2000Error> {
        self.steps = self.steps.saturating_add(steps);
        if self.steps > self.most_steps {
            return Err(Jpeg2000Error::TooManySteps {
                steps: self.steps,
                limit: self.most_steps,
            });
        }
        Ok(())
    }

    /// Counts `blocks` more code blocks of the image. Once all are counted,
    /// [`check_blocks`](Self::check_blocks) says whether they are too many.
    pub(super) fn count_blocks(&mut self, blocks: u64) {
        self.blocks = self.blocks.saturating_add(blocks);
    }

    pub(super) fn check_blocks(&self) -> Result<(), Jpeg2000Error> {
        let limit = (self.samples / SAMPLES_PER_BLOCK + LEAST_BLOCKS).min(MOST_BLOCKS);
        if self.blocks > limit {
            return Err(Jpeg2000Error::TooManyBlocks {
                blocks: self.blocks,
                limit,
            });
        }
        Ok(())
    }

    /// The bytes in use, for [`release`](Self::release).
    pub(super) const fn in_use(&self) -> u64 {
        self.bytes
    }

    /// Everything that was allocated since `in_use` bytes were in use is not any more.
    pub(super) const fn release(&mut self, in_use: u64) {
        self.bytes = in_use;
    }

    /// Frees a list that this gave.
    pub(super) fn free<T>(&mut self, list: Vec<T>) {
        self.bytes -= count(list.capacity()).saturating_mul(count(size_of::<T>()));
        drop(list);
    }

    /// Takes room for `len` values of `T`.
    fn take<T>(&mut self, len: usize) -> Result<(), CodecError> {
        self.take_bytes(count(len).saturating_mul(count(size_of::<T>())))
    }

    /// Takes `more` bytes.
    pub(super) fn take_bytes(&mut self, more: u64) -> Result<(), CodecError> {
        let needed = self.bytes.saturating_add(more);
        if needed > self.most_bytes {
            return Err(CodecError::FrameTooLarge {
                needed,
                limit: self.most_bytes,
            });
        }
        self.bytes = needed;
        Ok(())
    }

    /// Makes room for `len` values more in `list`, whose bytes were taken: what is allowed may still be
    /// more than there is.
    fn make_room<T>(&self, list: &mut Vec<T>, len: usize) -> Result<(), CodecError> {
        list.try_reserve_exact(len)
            .map_err(|_| CodecError::FrameTooLarge {
                needed: self.bytes,
                limit: self.bytes - count(len).saturating_mul(count(size_of::<T>())),
            })
    }

    /// An empty list with room for `len` values.
    pub(super) fn room<T>(&mut self, len: usize) -> Result<Vec<T>, CodecError> {
        let mut list = Vec::new();
        self.take::<T>(len)?;
        self.make_room(&mut list, len)?;
        Ok(list)
    }

    /// A list of `len` values.
    pub(super) fn list<T: Clone>(&mut self, len: usize, value: T) -> Result<Vec<T>, CodecError> {
        let mut list = self.room(len)?;
        list.resize(len, value);
        Ok(list)
    }

    /// Makes `list`, which this gave, an empty one with room for `len` values at least.
    pub(super) fn clear<T>(&mut self, list: &mut Vec<T>, len: usize) -> Result<(), CodecError> {
        list.clear();
        if list.capacity() < len {
            // The two are not there at the same time.
            self.free(std::mem::take(list));
            *list = self.room(len)?;
        }
        Ok(())
    }

    /// Appends `value` to a list that this gave.
    #[inline]
    pub(super) fn push<T>(&mut self, list: &mut Vec<T>, value: T) -> Result<(), CodecError> {
        if list.len() == list.capacity() {
            self.grow(list)?;
        }
        list.push(value);
        Ok(())
    }

    /// The error for a list of more values than can be numbered.
    pub(super) const fn too_many(&self) -> CodecError {
        CodecError::FrameTooLarge {
            needed: u64::MAX,
            limit: self.most_bytes,
        }
    }

    #[cold]
    fn grow<T>(&mut self, list: &mut Vec<T>) -> Result<(), CodecError> {
        let before = list.capacity();
        // Both are there while the values are moved.
        let after = before.saturating_mul(2).max(4);
        self.take::<T>(after)?;
        self.make_room(list, after - list.len())?;
        self.bytes -= count(before).saturating_mul(count(size_of::<T>()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: REQ-CODEC-0004
    #[test]
    fn everything_is_taken_before_it_is_there() {
        let mut budget = Budget::new(0);
        let most = budget.most_bytes;
        let list = budget.list(1000, 7_u32).unwrap();
        assert_eq!((list.len(), budget.in_use()), (1000, 4000));
        let error = budget.room::<u64>(1 << 20).unwrap_err();
        assert!(matches!(
            error,
            CodecError::FrameTooLarge { needed, limit } if needed == 4000 + (8 << 20) && limit == most
        ));
        assert_eq!(budget.in_use(), 4000);
        assert!(budget.room::<u64>(usize::MAX).is_err());

        let mut grown = Vec::new();
        for value in 0..100_u16 {
            budget.push(&mut grown, value).unwrap();
        }
        assert_eq!(grown, (0..100).collect::<Vec<_>>());
        assert_eq!(budget.in_use(), 4000 + 2 * 128);
        budget.release(0);
        assert_eq!(budget.in_use(), 0);
        let mut grown = Vec::new();
        let error = (0..).find_map(|_| budget.push(&mut grown, [0_u64; 512]).err());
        assert!(matches!(error, Some(CodecError::FrameTooLarge { .. })));
        // Half of the budget, as the last step would have the list twice.
        assert_eq!(grown.len() * 4096, 1 << 19);
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn steps_and_blocks_go_with_the_samples() {
        let mut budget = Budget::new(1);
        budget.set_samples(256);
        budget.step(1 << 20).unwrap();
        budget.step(16 * 256).unwrap();
        let limit = (1 << 20) + 16 * 256;
        assert_eq!(
            budget.step(1),
            Err(Jpeg2000Error::TooManySteps {
                steps: limit + 1,
                limit
            })
        );
        budget.count_blocks((1 << 18) + 1);
        budget.check_blocks().unwrap();
        budget.count_blocks(1);
        let limit = (1 << 18) + 1;
        assert_eq!(
            budget.check_blocks(),
            Err(Jpeg2000Error::TooManyBlocks {
                blocks: limit + 1,
                limit
            })
        );
    }
}
