//! The Palette Color Lookup Tables of an image (PS3.3 §C.7.6.3.1.5, §C.7.6.3.1.6).

use std::borrow::Cow;

use crate::codecs::{RenderIssue, SampleType};
use crate::core::Tag;
use crate::dictionary::tags;

use super::attributes::Padding;
use super::lut::{Descriptor, FirstValue, is_packed, is_whole, packed_len};
use super::pixels::{Input, Modality};
use super::stored_sign;

/// The attributes of the table of one color.
#[derive(Debug, Clone, Copy)]
pub(super) struct Color {
    pub(super) descriptor: Tag,
    pub(super) data: Tag,
    pub(super) segmented_data: Tag,
}

/// Red, green and blue.
pub(super) const COLORS: [Color; 3] = [
    Color {
        descriptor: tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
        data: tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        segmented_data: tags::SEGMENTED_RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    },
    Color {
        descriptor: tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
        data: tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        segmented_data: tags::SEGMENTED_GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    },
    Color {
        descriptor: tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
        data: tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        segmented_data: tags::SEGMENTED_BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    },
];

/// The table of one color as the data set has it, which holds an entry.
#[derive(Debug)]
pub(super) struct Stored<'d> {
    descriptor: Descriptor,
    data: Cow<'d, [u8]>,
    /// Whether each entry has 16 bits, by the length of the data.
    wide: bool,
}

impl<'d> Stored<'d> {
    /// The table of this data, `None` if there is no entry in it.
    pub(super) fn of(descriptor: Descriptor, data: Cow<'d, [u8]>) -> Option<Self> {
        let count = descriptor.count;
        // The length tells, whatever the number of bits stated. Two bytes for one entry are what
        // either kind has, and a length that neither has does not tell; then it is that number.
        let packed = if is_whole(&data, count) && data.len() != count * 2 {
            true
        } else {
            descriptor.bits <= 8 && is_packed(&data, count)
        };
        let table = Self {
            descriptor,
            data,
            wide: !packed,
        };
        (table.held() > 0).then_some(table)
    }

    /// How many entries there are.
    fn held(&self) -> usize {
        if self.wide {
            self.data.len() / 2
        } else {
            packed_len(&self.data, self.descriptor.count)
        }
    }

    /// Those of the entries that the descriptor counts.
    fn entries(&self) -> impl Iterator<Item = u16> {
        let (words, bytes) = if self.wide {
            (self.data.as_chunks::<2>().0, &[][..])
        } else {
            (&[][..], &self.data[..])
        };
        let words = words.iter().map(|word| u16::from_le_bytes(*word));
        words
            .chain(bytes.iter().map(|byte| u16::from(*byte)))
            .take(self.descriptor.count)
    }

    /// Whether no entry is above the highest of 8 bits.
    fn is_low(&self) -> bool {
        self.entries().all(|entry| entry <= u8::MAX.into())
    }

    /// How many bits the entries have: 16, or 8, also of those that PS3.3 §C.7.6.3.1.5 describes, with
    /// 8 bits by the descriptor and each in 16.
    fn bits(&self) -> u16 {
        if self.wide && !(self.descriptor.bits == 8 && self.is_low()) {
            16
        } else {
            8
        }
    }
}

/// The three tables of an image, in 8 bits.
#[derive(Debug, Clone)]
pub(super) struct Palette {
    tables: [Table; 3],
    /// What is wrong with them, whatever the pixels are.
    issues: Box<[RenderIssue]>,
}

/// The table of one color.
#[derive(Debug, Clone)]
struct Table {
    first: FirstValue,
    /// The number of entries by the descriptor.
    count: usize,
    /// Those entries that are there: at least one, and not more than the descriptor says.
    entries: Box<[u8]>,
}

impl Palette {
    /// The tables of red, green and blue.
    pub(super) fn of(stored: &[Stored<'_>; 3]) -> Self {
        let mut issues = Vec::new();
        let [red, green, blue] = stored.each_ref().map(|table| {
            let Descriptor { count, first, bits } = table.descriptor;
            (count, first.word(), bits)
        });
        if red != green || red != blue {
            issues.push(RenderIssue::PaletteDescriptorsDiffer);
        }
        for (color, table) in COLORS.iter().zip(stored) {
            let (stated, held) = (table.descriptor.count, table.held());
            if stated != held {
                issues.push(RenderIssue::PaletteLength {
                    tag: color.data,
                    stated,
                    held,
                });
            }
            let (stated, used) = (table.descriptor.bits, table.bits());
            if stated != used {
                issues.push(RenderIssue::PaletteBits {
                    tag: color.descriptor,
                    stated,
                    used,
                });
            }
        }

        // Entries of 16 bits of which none needs more than 8.
        let low = stored.iter().all(Stored::is_low);
        let mut unscaled = stored.iter().filter(|table| table.bits() == 16);
        if low && unscaled.any(|table| table.entries().any(|entry| entry > 0)) {
            issues.push(RenderIssue::PaletteNotScaled);
        }
        Self {
            tables: stored.each_ref().map(|table| {
                let as_they_are = low || table.bits() == 8;
                let entries = table.entries().map(|entry| {
                    let [lower, higher] = entry.to_le_bytes();
                    if as_they_are { lower } else { higher }
                });
                Table {
                    first: table.descriptor.first,
                    count: table.descriptor.count,
                    entries: entries.collect(),
                }
            }),
            issues: issues.into(),
        }
    }

    /// The colors of samples of a kind, those that are `padding` black. What is wrong with the tables
    /// goes into `issues`.
    pub(super) fn colors(
        &self,
        kind: (SampleType, u16),
        padding: Padding,
        issues: &mut Vec<RenderIssue>,
    ) -> Colors<'_> {
        issues.extend_from_slice(&self.issues);
        let stored = Input {
            padding,
            modality: Modality::Identity,
        };
        let range = stored.range(kind);
        let mut firsts = self.tables.iter().zip(COLORS).map(|(table, color)| {
            let sign = stored_sign(kind.0);
            let (used, stated) = table.first.for_input(table.count, sign, range);
            issues.extend(stated.map(|stated| RenderIssue::PaletteFirstValue {
                tag: color.descriptor,
                stated,
                used,
            }));
            f64::from(used)
        });
        Colors {
            padding,
            tables: self
                .tables
                .each_ref()
                .map(|table| (&table.entries[..], firsts.next().unwrap_or_default())),
        }
    }
}

/// The colors of stored values.
#[derive(Debug, Clone, Copy)]
pub(super) struct Colors<'p> {
    padding: Padding,
    /// The entries for each color, and the first value they map.
    tables: [(&'p [u8], f64); 3],
}

impl Colors<'_> {
    /// Red, green and blue of a pixel with this stored value: of the first entry for one below the
    /// first mapped, and of the last for one beyond the end. Black for padding, and for what is no
    /// number.
    #[inline]
    pub(super) fn color(&self, stored: f64) -> [u8; 3] {
        if stored.is_nan() || self.padding.holds(stored) {
            return [0; 3];
        }
        self.tables.map(|(entries, first)| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "meant to saturate: 0 for what is below, and the highest index for what is \
                          above"
            )]
            let index = (stored - first + 0.5) as usize;
            let entry = entries.get(index).or(entries.last());
            entry.copied().unwrap_or_default()
        })
    }
}
