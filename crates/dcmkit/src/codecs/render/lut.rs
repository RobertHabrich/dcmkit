//! A lookup table of the Modality LUT or the VOI LUT step (PS3.3 §C.11.1.1, §C.11.2.1.1), and what
//! one of a palette has in common with it.

use crate::codecs::RenderIssue;
use crate::core::{Tag, Vr};

/// The most entries a table can have, for which its descriptor has a 0.
const MAX_ENTRIES: usize = 1 << 16;

/// A lookup table: LUT Descriptor (0028,3002) and LUT Data (0028,3006).
#[derive(Debug, Clone)]
pub(super) struct Lut {
    /// The number of the item that holds it.
    index: usize,
    first: FirstValue,
    /// The number of entries by the descriptor, at least one, and how many there are in the data.
    count: usize,
    held: usize,
    /// The number of bits of an entry by the descriptor, and the one used.
    stated_bits: u16,
    bits: u16,
    /// Those entries that are there: at least one, and not more than the descriptor says.
    entries: Box<[u16]>,
}

/// What the three numbers of a descriptor say (PS3.3 §C.11.1.1.1, §C.11.2.1.1, §C.7.6.3.1.5).
#[derive(Debug, Clone, Copy)]
pub(super) struct Descriptor {
    /// The number of entries, at least one.
    pub(super) count: usize,
    pub(super) first: FirstValue,
    /// The number of bits of an entry, whether it can be one or not.
    pub(super) bits: u16,
}

impl Descriptor {
    /// The descriptor with this value, `None` if it is not three numbers.
    pub(super) fn of((vr, value): (Vr, &[u8])) -> Option<Self> {
        let signed = match vr {
            Vr::Us => false,
            Vr::Ss => true,
            _ => return None,
        };
        let ([count, first, bits], []) = value.as_chunks::<2>() else {
            return None;
        };
        let count = match u16::from_le_bytes(*count) {
            0 => MAX_ENTRIES,
            count => count.into(),
        };
        let word = u16::from_le_bytes(*first);
        Some(Self {
            count,
            first: FirstValue { word, signed },
            bits: u16::from_le_bytes(*bits),
        })
    }
}

/// The first input value that a table maps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FirstValue {
    /// Its 16 bits, as they are stored.
    word: u16,
    /// Whether the descriptor says that this is a signed number, by its VR.
    signed: bool,
}

impl FirstValue {
    /// Its 16 bits, as they are stored.
    pub(super) const fn word(self) -> u16 {
        self.word
    }

    /// The number it is for input values of the sign `sign` in `range`, from the lowest to the
    /// highest there can be, `None` for any number, to a table of `count` entries. If the VR of the
    /// descriptor says another number than the input does, the one by the VR comes with it.
    ///
    /// The first value mapped is as signed as the input, and the VR should say the same. Where it
    /// does not and that makes a difference, [`fitting_first`] decides, or else the VR.
    pub(super) fn for_input(
        self,
        count: usize,
        sign: InputSign,
        range: Option<(f64, f64)>,
    ) -> (i32, Option<i32>) {
        let read = |signed| {
            if signed {
                i32::from(self.word.cast_signed())
            } else {
                i32::from(self.word)
            }
        };
        let stated = read(self.signed);
        let by_input = read(match sign {
            InputSign::Signed => true,
            InputSign::Unsigned => false,
            InputSign::ByVr => self.signed,
        });
        if stated == by_input {
            return (stated, None);
        }
        let used = fitting_first(self.word, count, range).unwrap_or(stated);
        (used, Some(stated))
    }
}

/// Whether the values a table is applied to can be negative, which says how the first value mapped
/// by its descriptor is to be read (PS3.3 §C.11.1.1.1, §C.11.2.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InputSign {
    /// They can be: signed or floating-point samples, or what a rescale makes of them.
    Signed,
    /// They cannot: unsigned samples, or the output of a Modality LUT.
    Unsigned,
    /// They are not after a rescale, which allows either VR.
    ByVr,
}

impl Lut {
    /// The table that item `index` of a sequence holds, by the values of its descriptor and its
    /// data. `None` if there is none in them: the descriptor is not three numbers, or there is no
    /// entry.
    pub(super) fn of(index: usize, descriptor: (Vr, &[u8]), data: &[u8]) -> Option<Self> {
        let Descriptor {
            count,
            first,
            bits: stated,
        } = Descriptor::of(descriptor)?;

        let (entries, held): (Vec<u16>, usize) = if stated <= 8 && is_packed(data, count) {
            let entries = data.iter().take(count).map(|entry| u16::from(*entry));
            (entries.collect(), packed_len(data, count))
        } else {
            let (cells, _) = data.as_chunks::<2>();
            let entries = cells.iter().take(count);
            let entries = entries.map(|cell| u16::from_le_bytes(*cell));
            (entries.collect(), cells.len())
        };

        // The range of the entries is that of the bits stated, or more if there are higher ones.
        let needed = entries.iter().max()?.checked_ilog2().unwrap_or(0) + 1;
        let bits = u32::from(stated).min(u16::BITS).max(needed);
        Some(Self {
            index,
            first,
            count,
            held,
            stated_bits: stated,
            bits: u16::try_from(bits).ok()?,
            entries: entries.into(),
        })
    }

    /// The table for input values of the sign `sign` in `range`, from the lowest to the highest there
    /// can be, `None` for any number. What is wrong with it goes into `issues`, as of an item of
    /// `sequence`; it can be used all the same.
    pub(super) fn mapping(
        &self,
        sequence: Tag,
        sign: InputSign,
        range: Option<(f64, f64)>,
        issues: &mut Vec<RenderIssue>,
    ) -> Mapping<'_> {
        let index = self.index;
        if self.held != self.count {
            issues.push(RenderIssue::LutLength {
                sequence,
                index,
                stated: self.count,
                held: self.held,
            });
        }
        if self.bits != self.stated_bits {
            issues.push(RenderIssue::LutBits {
                sequence,
                index,
                stated: self.stated_bits,
                used: self.bits,
            });
        }
        let (used, stated) = self.first.for_input(self.count, sign, range);
        issues.extend(stated.map(|stated| RenderIssue::LutFirstValue {
            sequence,
            index,
            stated,
            used,
        }));
        Mapping {
            lut: self,
            first: used.into(),
        }
    }
}

/// The first value mapped by a table of `count` entries, whose 16 bits are `word`, as a signed or an
/// unsigned number, whichever fits input values in `range`, `None` for any number.
///
/// One fits if the table that starts there has an entry of its own for a value in the range. 64512 is
/// -1024 for input from -1000 to 3095, if there are more than 24 entries, and 65535 is -1 for unsigned
/// input of 12 bits. `None` if neither does.
///
/// If both do, it is the unsigned one unless the table would then run past 65535, the highest value
/// there is: 4096 entries from 64512 on are from -1024 on, and 32768 of them from 32768 on are where
/// they are. This goes for input without a range as well, that of floating-point samples. That these
/// can be negative does not tell that the table starts there, and its length can.
fn fitting_first(word: u16, count: usize, range: Option<(f64, f64)>) -> Option<i32> {
    let [signed, unsigned] = [i32::from(word.cast_signed()), i32::from(word)];
    #[expect(clippy::cast_precision_loss, reason = "it is 65536 or less")]
    let count_f64 = count as f64;
    let fits = |first: i32| {
        let start = f64::from(first);
        range.is_none_or(|(low, high)| start <= high && start + count_f64 > low)
    };
    match (fits(signed), fits(unsigned)) {
        (true, true) if usize::from(word) + count > MAX_ENTRIES => Some(signed),
        (_, true) => Some(unsigned),
        (true, false) => Some(signed),
        (false, false) => None,
    }
}

/// Whether the entries of up to 8 bits in `data`, `count` of them by the descriptor, are one after
/// the other, or, as some writers have them, each in 16 bits.
///
/// The length tells, but for a table that has too few entries of the one kind or too many of the
/// other. Then it is one of 16 bits each if the higher byte of all is 0.
pub(super) fn is_packed(data: &[u8], count: usize) -> bool {
    let (cells, rest) = data.as_chunks::<2>();
    is_whole(data, count)
        || (data.len() < count * 2
            && !(rest.is_empty() && cells.iter().all(|[_, high]| *high == 0)))
}

/// Whether `data` has the length of `count` entries of one byte, with the byte that pads an odd
/// number of them or without it.
pub(super) fn is_whole(data: &[u8], count: usize) -> bool {
    data.len() == count || data.len() == count.next_multiple_of(2)
}

/// How many entries of one byte `data` has, of which there should be `count`: without the byte that
/// pads an odd number of them.
pub(super) fn packed_len(data: &[u8], count: usize) -> usize {
    data.len() - usize::from(data.len() == count + 1 && count % 2 == 1)
}

/// A table with the first value it maps as a number.
#[derive(Debug, Clone, Copy)]
pub(super) struct Mapping<'l> {
    lut: &'l Lut,
    first: f64,
}

impl Mapping<'_> {
    /// The entry for `x`, which is a number: the first one for a value below the first mapped, the
    /// last for one beyond the end, and that of the nearest integer for a fraction.
    #[inline]
    pub(super) fn entry(&self, x: f64) -> u16 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "meant to saturate: 0 for what is below, and the highest index for what is above"
        )]
        let index = (x - self.first + 0.5) as usize;
        let index = index.min(self.lut.count - 1);
        let entry = self.lut.entries.get(index).or(self.lut.entries.last());
        entry.copied().unwrap_or_default()
    }

    /// The highest value an entry can have.
    pub(super) fn highest(&self) -> u16 {
        u16::MAX >> (16 - self.lut.bits)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_ENTRIES, fitting_first};

    #[test]
    fn a_first_value_that_fits_is_taken_if_there_is_one() {
        // Covers: REQ-CODEC-0012
        let words = [0x8000, 0x8001, 40_000, 57_344, 64_512, 65_534, 65_535];
        let counts = [1, 2, 24, 25, 4096, 25_536, 32_768, MAX_ENTRIES];
        let ends = [
            -65_536, -32_768, -2048, -1000, -1, 0, 1, 255, 3095, 32_767, 40_000, 65_535,
        ];
        for word in words {
            for count in counts {
                for (at, low) in ends.into_iter().enumerate() {
                    for high in &ends[at..] {
                        let range = Some((f64::from(low), f64::from(*high)));
                        // Whether one of the numbers mapped to an entry of its own is in the range.
                        let fits = |first: i32| {
                            let last = first + i32::try_from(count).unwrap() - 1;
                            first <= *high && last >= low
                        };
                        let [signed, unsigned] = [i32::from(word) - 65_536, i32::from(word)];
                        let past_the_end = usize::from(word) + count > MAX_ENTRIES;
                        let found = fitting_first(word, count, range);
                        let either = fits(signed) || fits(unsigned);
                        assert_eq!(found.is_some(), either, "{word} {count} {range:?}");
                        if let Some(first) = found {
                            assert!(fits(first), "{word} {count} {range:?}");
                        }
                        if fits(signed) && fits(unsigned) {
                            assert_eq!(found == Some(signed), past_the_end);
                        }
                        // Of unsigned input, a table that starts at a negative number and reaches 0
                        // always runs past the end if it is read as unsigned.
                        if low >= 0 && fits(signed) {
                            assert!(past_the_end);
                        }
                    }
                }
            }
        }
    }
}
