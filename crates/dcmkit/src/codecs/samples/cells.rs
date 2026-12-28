//! The cells of a native frame, read in the order they are stored in (PS3.5 §8.1.1, §8.2).

use crate::codecs::{PixelDescription, SampleType};

use super::sample::Sample;

/// The cells of a frame, each of which holds a sample of at most 64 bits.
#[derive(Debug, Clone, Copy)]
pub(super) struct Cells<'a> {
    bytes: &'a [u8],
    bits_allocated: u16,
    /// 1 to 64.
    bits_stored: u16,
    high_bit: u16,
    sample_type: SampleType,
}

impl<'a> Cells<'a> {
    /// The cells of `bytes` by `description`, whose Bits Stored are at most 64.
    pub(super) const fn new(bytes: &'a [u8], description: &PixelDescription) -> Self {
        Self {
            bytes,
            bits_allocated: description.bits_allocated(),
            bits_stored: description.bits_stored(),
            high_bit: description.high_bit(),
            sample_type: description.sample_type(),
        }
    }

    pub(super) const fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    pub(super) const fn bits_allocated(&self) -> u16 {
        self.bits_allocated
    }

    pub(super) const fn bits_stored(&self) -> u16 {
        self.bits_stored
    }

    pub(super) const fn sample_type(&self) -> SampleType {
        self.sample_type
    }

    /// Reads the samples from number `start` on into `out`. They must be there, and `T` must hold
    /// their values.
    pub(super) fn read<T: Sample>(&self, start: usize, out: &mut [T]) {
        let signed = match self.sample_type {
            SampleType::Unsigned => false,
            SampleType::Signed => true,
            SampleType::Float => {
                return each(self.from(start, 4), out, |bytes| {
                    T::from_f32(f32::from_le_bytes(bytes))
                });
            }
            SampleType::Double => {
                return each(self.from(start, 8), out, |bytes| {
                    T::from_f64(f64::from_le_bytes(bytes))
                });
            }
        };
        match self.bits_allocated {
            1 => self.read_bits(start, out, signed),
            8 => self.read_words(start, out, signed, u8::from_le_bytes),
            16 => self.read_words(start, out, signed, u16::from_le_bytes),
            24 => self.read_words(start, out, signed, |[a, b, c]| {
                u32::from_le_bytes([a, b, c, 0])
            }),
            32 => self.read_words(start, out, signed, u32::from_le_bytes),
            64 => self.read_words(start, out, signed, u64::from_le_bytes),
            _ => self.read_wide(start, out, signed),
        }
    }

    /// The bytes from cell `start` on, for cells of `size` bytes.
    fn from(&self, start: usize, size: usize) -> &'a [u8] {
        self.bytes.get(start * size..).unwrap_or_default()
    }

    /// [`read`](Self::read) for cells of 1 bit, the first of a byte its least significant.
    fn read_bits<T: Sample>(&self, start: usize, out: &mut [T], signed: bool) {
        let bit = |byte: u8, index: usize| {
            let bit = (byte >> index) & 1;
            // Of a two's complement integer of one bit, that is the sign.
            if signed {
                T::from_i8(-i8::from(bit != 0))
            } else {
                T::from_u8(bit)
            }
        };
        let mut bytes = self.bytes.get(start / 8..).unwrap_or_default();
        let within = start % 8;
        let mut rest = out;
        if within != 0
            && let Some((first, after)) = bytes.split_first()
        {
            let (head, tail) = rest.split_at_mut(rest.len().min(8 - within));
            for (index, sample) in head.iter_mut().enumerate() {
                *sample = bit(*first, within + index);
            }
            (bytes, rest) = (after, tail);
        }
        for (samples, byte) in rest.chunks_mut(8).zip(bytes) {
            for (index, sample) in samples.iter_mut().enumerate() {
                *sample = bit(*byte, index);
            }
        }
    }

    /// [`read`](Self::read) for cells of `N` bytes that `load` makes a word of.
    fn read_words<const N: usize, W: Word, T: Sample>(
        &self,
        start: usize,
        out: &mut [T],
        signed: bool,
        load: impl Fn([u8; N]) -> W,
    ) {
        let bytes = self.from(start, N);
        let shifts = Shifts::of::<W>(self.high_bit, self.bits_stored);
        match (signed, shifts.is_none()) {
            (false, true) => each(bytes, out, |cell| load(cell).unsigned()),
            (false, false) => each(bytes, out, |cell| load(cell).shifted(shifts).unsigned()),
            (true, true) => each(bytes, out, |cell| load(cell).signed()),
            (true, false) => each(bytes, out, |cell| {
                load(cell).shifted_signed(shifts).signed()
            }),
        }
    }

    /// [`read`](Self::read) for cells of any number of whole bytes.
    fn read_wide<T: Sample>(&self, start: usize, out: &mut [T], signed: bool) {
        let size = usize::from(self.bits_allocated / 8);
        let low_bit = self.high_bit + 1 - self.bits_stored;
        // The bytes the sample is in: at most 9.
        let (first, last) = (usize::from(low_bit / 8), usize::from(self.high_bit / 8));
        let shifts = Shifts::of::<u64>(self.bits_stored - 1, self.bits_stored);
        for (cell, sample) in self.from(start, size).chunks_exact(size).zip(out) {
            let bytes = cell.get(first..=last).unwrap_or_default();
            let word = bytes
                .iter()
                .rev()
                .fold(0_u128, |word, byte| (word << 8) | u128::from(*byte));
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the sample is in the lower 64 bits; what is above is not of it"
            )]
            let word = (word >> (low_bit % 8)) as u64;
            *sample = if signed {
                word.shifted_signed(shifts).signed()
            } else {
                word.shifted(shifts).unsigned()
            };
        }
    }

    /// Whether each cell, read as an integer of its own size, or as a floating-point number, is
    /// the sample: whether the bits that are not stored are 0, or, of signed samples, all like the
    /// sign. They can be anything (PS3.5 §8.1.1).
    pub(super) fn are_samples(&self) -> bool {
        if self.bits_stored == self.bits_allocated {
            return true;
        }
        if self.high_bit != self.bits_stored - 1 {
            return false;
        }
        match self.bits_allocated {
            8 => self.are_clean(u8::from_le_bytes),
            16 => self.are_clean(u16::from_le_bytes),
            32 => self.are_clean(u32::from_le_bytes),
            64 => self.are_clean(u64::from_le_bytes),
            _ => false,
        }
    }

    fn are_clean<const N: usize, W: Word>(&self, load: impl Fn([u8; N]) -> W) -> bool {
        // So many at a time, that one that is not ends it early.
        const CHUNK: usize = 1024;
        let shifts = Shifts::of::<W>(self.high_bit, self.bits_stored);
        let signed = self.sample_type == SampleType::Signed;
        let (cells, _) = self.bytes.as_chunks();
        cells.chunks(CHUNK).all(|cells| {
            let words = cells.iter().map(|cell| load(*cell));
            let stray = if signed {
                words.fold(W::ZERO, |stray, word| {
                    stray | (word ^ word.shifted_signed(shifts))
                })
            } else {
                words.fold(W::ZERO, |stray, word| stray | (word ^ word.shifted(shifts)))
            };
            stray == W::ZERO
        })
    }
}

/// Each sample of `out` from its cell of `N` bytes.
fn each<const N: usize, T>(bytes: &[u8], out: &mut [T], sample: impl Fn([u8; N]) -> T) {
    let (cells, _) = bytes.as_chunks();
    for (cell, out) in cells.iter().zip(out) {
        *out = sample(*cell);
    }
}

/// How a sample is cut out of its cell: shifted up, so that its High Bit is the top one of the
/// word, and then down, so that its lowest one is bit 0.
#[derive(Debug, Clone, Copy)]
struct Shifts {
    up: u32,
    down: u32,
}

impl Shifts {
    /// For `bits_stored`, not 0, that end at `high_bit`, within the word.
    fn of<W: Word>(high_bit: u16, bits_stored: u16) -> Self {
        Self {
            up: W::BITS - 1 - u32::from(high_bit),
            down: W::BITS - u32::from(bits_stored),
        }
    }

    /// Whether the sample is the whole word.
    const fn is_none(self) -> bool {
        self.up == 0 && self.down == 0
    }
}

/// An unsigned integer that holds a cell.
trait Word:
    Copy + PartialEq + std::ops::BitOr<Output = Self> + std::ops::BitXor<Output = Self>
{
    const BITS: u32;
    const ZERO: Self;

    /// The sample alone, 0 above it.
    fn shifted(self, shifts: Shifts) -> Self;
    /// The sample alone, its sign above it.
    fn shifted_signed(self, shifts: Shifts) -> Self;
    /// This number.
    fn unsigned<T: Sample>(self) -> T;
    /// The two's complement number of these bits.
    fn signed<T: Sample>(self) -> T;
}

macro_rules! word {
    ($($t:ident $from:ident $from_signed:ident),*) => {$(
        impl Word for $t {
            const BITS: u32 = $t::BITS;
            const ZERO: Self = 0;

            #[inline]
            fn shifted(self, shifts: Shifts) -> Self {
                (self << shifts.up) >> shifts.down
            }

            #[inline]
            fn shifted_signed(self, shifts: Shifts) -> Self {
                ((self << shifts.up).cast_signed() >> shifts.down).cast_unsigned()
            }

            #[inline]
            fn unsigned<T: Sample>(self) -> T {
                T::$from(self)
            }

            #[inline]
            fn signed<T: Sample>(self) -> T {
                T::$from_signed(self.cast_signed())
            }
        }
    )*};
}
word!(u8 from_u8 from_i8, u16 from_u16 from_i16, u32 from_u32 from_i32, u64 from_u64 from_i64);
