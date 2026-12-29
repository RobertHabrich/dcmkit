//! What becomes of the samples of a frame, one by one, and how all of them are gone through.

use crate::codecs::{FrameSamples, Sample, SampleType, Window};

use super::attributes::Padding;
use super::lut::Mapping;

/// The steps up to the values a VOI LUT is applied to.
#[derive(Debug, Clone, Copy)]
pub(super) struct Input<'r> {
    pub(super) padding: Padding,
    pub(super) modality: Modality<'r>,
}

/// The Modality LUT step.
#[derive(Debug, Clone, Copy)]
pub(super) enum Modality<'r> {
    Identity,
    /// Both are finite, and the slope is not 0.
    Rescale {
        slope: f64,
        intercept: f64,
    },
    Lut(Mapping<'r>),
}

/// The VOI LUT step.
#[derive(Debug, Clone, Copy)]
pub(super) enum Display<'r> {
    /// There is no pixel to show, so what it would be is of no account.
    Nothing,
    Window(Window),
    Lut(Mapping<'r>),
}

/// All that is done to a stored value.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pipeline<'r> {
    pub(super) input: Input<'r>,
    pub(super) display: Display<'r>,
    /// Whether the lowest output is white: `MONOCHROME1`.
    pub(super) inverted: bool,
}

/// The gray of padding.
const BLACK: u8 = 0;

impl Input<'_> {
    /// The value for a VOI LUT that a stored one becomes, `None` for padding and for what is no
    /// number. It can be infinite.
    #[inline]
    fn value(&self, stored: f64) -> Option<f64> {
        if stored.is_nan() || self.padding.holds(stored) {
            return None;
        }
        Some(match self.modality {
            Modality::Identity => stored,
            // No NaN comes of it: the slope is not 0 and the intercept finite.
            Modality::Rescale { slope, intercept } => stored * slope + intercept,
            Modality::Lut(lut) => lut.entry(stored).into(),
        })
    }

    /// The values that the lowest and the highest sample of a kind become, the lower one first and
    /// both finite, whether a frame has them or not. `None` for floating-point samples that no
    /// lookup table is applied to.
    pub(super) fn range(
        &self,
        (sample_type, bits_stored): (SampleType, u16),
    ) -> Option<(f64, f64)> {
        let (slope, intercept) = match self.modality {
            Modality::Lut(lut) => return Some((0.0, lut.highest().into())),
            Modality::Identity => (1.0, 0.0),
            Modality::Rescale { slope, intercept } => (slope, intercept),
        };
        let power = power_of_two;
        let (low, high) = match sample_type {
            SampleType::Unsigned => (0.0, power(bits_stored) - 1.0),
            SampleType::Signed => (-power(bits_stored - 1), power(bits_stored - 1) - 1.0),
            SampleType::Float | SampleType::Double => return None,
        };
        let [one, other] =
            [low, high].map(|end| (end * slope + intercept).clamp(f64::MIN, f64::MAX));
        Some((one.min(other), one.max(other)))
    }

    /// The lowest and the highest finite value of the frame, without its padding. `None` if there
    /// is none.
    pub(super) fn extent(&self, samples: &FrameSamples<'_>) -> Option<(f64, f64)> {
        let extent = match Table::of(samples) {
            Some(table) => self.extent_with(table, samples),
            None => self.extent_each(samples),
        };
        (extent.low <= extent.high).then_some((extent.low, extent.high))
    }

    /// [`extent`](Self::extent) by the values that a table says the frame has.
    fn extent_with(&self, table: Table, samples: &FrameSamples<'_>) -> Extent {
        let mut extent = Extent::NONE;
        let present = table.present(samples);
        for (stored, index) in table.values() {
            if present.get(index) == Some(&1) {
                extent.add(self.value(stored));
            }
        }
        extent
    }

    /// [`extent`](Self::extent) by the value of each pixel.
    fn extent_each(&self, samples: &FrameSamples<'_>) -> Extent {
        let mut extent = Extent::NONE;
        each_block(samples, |block: &[f64]| {
            for stored in block {
                extent.add(self.value(*stored));
            }
        });
        extent
    }
}

/// The lowest and the highest of the values added.
#[derive(Debug, PartialEq)]
struct Extent {
    low: f64,
    high: f64,
}

impl Extent {
    const NONE: Self = Self {
        low: f64::INFINITY,
        high: f64::NEG_INFINITY,
    };

    #[inline]
    fn add(&mut self, value: Option<f64>) {
        if let Some(value) = value.filter(|value| value.is_finite()) {
            self.low = self.low.min(value);
            self.high = self.high.max(value);
        }
    }
}

impl Pipeline<'_> {
    /// The gray of a pixel with this stored value: the nearest one, and the lighter of two that are
    /// as near, before the inversion of `MONOCHROME1`.
    #[inline]
    fn gray(&self, stored: f64) -> u8 {
        let Some(value) = self.input.value(stored) else {
            return BLACK;
        };
        let output = match &self.display {
            Display::Nothing => return BLACK,
            Display::Window(window) => window.output(value),
            Display::Lut(lut) => f64::from(lut.entry(value)) * 255.0 / f64::from(lut.highest()),
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "from 0.5 to 255.5, and meant to cut the fraction off"
        )]
        let gray = (output + 0.5) as u8;
        if self.inverted { u8::MAX - gray } else { gray }
    }

    /// The grays of the frame, into `out`, which has a place for each sample.
    pub(super) fn render(&self, samples: &FrameSamples<'_>, out: &mut [u8]) {
        show(samples, out, |stored| self.gray(stored));
    }
}

/// What `shown` makes of each stored value of the frame, its gray or its color, into `out`, which has
/// a place for each sample.
pub(super) fn show<O: Copy + Default>(
    samples: &FrameSamples<'_>,
    out: &mut [O],
    shown: impl Fn(f64) -> O,
) {
    match Table::of(samples) {
        Some(table) => show_with(table, samples, out, shown),
        None => show_each(samples, out, shown),
    }
}

/// [`show`] with a table of what is shown for each value there can be.
fn show_with<O: Copy + Default>(
    table: Table,
    samples: &FrameSamples<'_>,
    out: &mut [O],
    shown: impl Fn(f64) -> O,
) {
    let mut all = vec![O::default(); table.width.len()];
    for (stored, index) in table.values() {
        if let Some(place) = all.get_mut(index) {
            *place = shown(stored);
        }
    }
    match table.width {
        Width::Byte => look_up::<u8, O, 0x100>(samples, &all, out),
        Width::Word => look_up::<u16, O, 0x1_0000>(samples, &all, out),
    }
}

/// [`show`] with each pixel worked out for itself.
fn show_each<O>(samples: &FrameSamples<'_>, out: &mut [O], shown: impl Fn(f64) -> O) {
    let mut places = out.iter_mut();
    each_block(samples, |block: &[f64]| {
        for (stored, place) in block.iter().zip(&mut places) {
            *place = shown(*stored);
        }
    });
}

/// A table with a place for each value that a sample of up to 16 bits can have.
///
/// The place of a value is its bits, those of its two's complement if it is negative, as an unsigned
/// integer of the width.
#[derive(Debug, Clone, Copy)]
struct Table {
    width: Width,
    /// The lowest and the highest value.
    low: i32,
    high: i32,
}

/// How many bits the index into a [`Table`] has: 8 or 16.
#[derive(Debug, Clone, Copy)]
enum Width {
    Byte,
    Word,
}

impl Width {
    const fn len(self) -> usize {
        match self {
            Self::Byte => 0x100,
            Self::Word => 0x1_0000,
        }
    }
}

impl Table {
    /// The table for `samples`, if they have so few bits and there are more of them than values,
    /// for which alone it is less work.
    fn of(samples: &FrameSamples<'_>) -> Option<Self> {
        let table = Self::for_kind(samples.kind())?;
        let values = usize::try_from(table.high - table.low).ok()?;
        (samples.sample_count() > values).then_some(table)
    }

    /// The table for samples of a kind, if there can be one.
    fn for_kind((sample_type, bits_stored): (SampleType, u16)) -> Option<Self> {
        let width = match bits_stored {
            ..=8 => Width::Byte,
            9..=16 => Width::Word,
            _ => return None,
        };
        let (low, high) = match sample_type {
            SampleType::Unsigned => (0, (1 << bits_stored) - 1),
            SampleType::Signed => (-(1 << (bits_stored - 1)), (1 << (bits_stored - 1)) - 1),
            SampleType::Float | SampleType::Double => return None,
        };
        Some(Self { width, low, high })
    }

    /// Each value with its place.
    fn values(self) -> impl Iterator<Item = (f64, usize)> {
        (self.low..=self.high).map(move |value| {
            #[expect(clippy::cast_sign_loss, reason = "the bits are what is asked for")]
            let index = value as usize & (self.width.len() - 1);
            (f64::from(value), index)
        })
    }

    /// The table that has a 1 for each value the frame has.
    fn present(self, samples: &FrameSamples<'_>) -> Vec<u8> {
        let mut present = vec![0; self.width.len()];
        match self.width {
            Width::Byte => mark::<u8, 0x100>(samples, &mut present),
            Width::Word => mark::<u16, 0x1_0000>(samples, &mut present),
        }
        present
    }
}

/// What is shown for each sample out of `all`, which has `N` places, one for each `T`.
fn look_up<T: Sample + Into<usize>, O: Copy, const N: usize>(
    samples: &FrameSamples<'_>,
    all: &[O],
    out: &mut [O],
) {
    // That the length is known spares a check for each pixel.
    let Some(all) = all.first_chunk::<N>() else {
        return;
    };
    let mut places = out.chunks_mut(BLOCK);
    each_block(samples, |block: &[T]| {
        for (stored, place) in block.iter().zip(places.next().unwrap_or_default()) {
            let index: usize = (*stored).into();
            *place = all[index % N];
        }
    });
}

/// Puts a 1 into `present`, which has `N` places, one for each `T`, for each sample.
fn mark<T: Sample + Into<usize>, const N: usize>(samples: &FrameSamples<'_>, present: &mut [u8]) {
    let Some(present) = present.first_chunk_mut::<N>() else {
        return;
    };
    each_block(samples, |block: &[T]| {
        for stored in block {
            let index: usize = (*stored).into();
            present[index % N] = 1;
        }
    });
}

/// How many samples are read at once: a multiple of 8, for whole bytes of 1-bit cells.
const BLOCK: usize = 2048;

/// Calls `with` with the samples of the frame, so many at a time and the rest last.
fn each_block<T: Sample>(samples: &FrameSamples<'_>, mut with: impl FnMut(&[T])) {
    let mut block = [T::zeroed(); BLOCK];
    let count = samples.sample_count();
    for start in (0..count).step_by(BLOCK) {
        let (block, _) = block.split_at_mut(BLOCK.min(count - start));
        samples.read_stored(start, block);
        with(block);
    }
}

/// `2` to the `exponent`, exactly: the bits of the number, not `powi`, whose precision Rust leaves
/// open (and Miri varies by a few ULP on purpose). Beyond what an `f64` holds, infinity.
fn power_of_two(exponent: u16) -> f64 {
    if exponent > 1023 {
        f64::INFINITY
    } else {
        f64::from_bits((1023 + u64::from(exponent)) << 52)
    }
}

#[cfg(test)]
mod tests;
