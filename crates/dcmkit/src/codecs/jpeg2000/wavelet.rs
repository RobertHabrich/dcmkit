//! The inverse wavelet transformations (T.800 Annex F): the reversible one of integers, and the
//! irreversible one. And the forward one that is reversible, for the encoder.
//!
//! The coefficients of a component of a tile are in one array of its size. Before a decomposition level is
//! undone, the low-pass subband is in the upper left corner of the part that the result takes, the one
//! that is high-pass by columns to the right of it, and the other two below. So the result is in place, as
//! is that of the way back.

use crate::codecs::CodecError;
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::structure::{Area, low_and_high};

/// A coefficient, or one of each of several columns, which are transformed at once.
pub(super) trait Coefficients<T>: Copy + Default {
    /// `f` of each.
    fn each(self, f: impl Fn(T) -> T) -> Self;

    /// `f` of each and the ones before and after it.
    fn between(self, before: Self, after: Self, f: impl Fn(T, T, T) -> T) -> Self;
}

/// A number that a wavelet transformation is defined on.
pub(super) trait Number: Copy + Default + Coefficients<Self> {
    /// Undoes the transformation of a line (T.800 §F.3.6), of two samples or more.
    fn synthesize<C: Coefficients<Self>>(line: &mut Line<C>);

    /// The sample of a line that has only this one, where that is high-pass.
    ///
    /// T.800 §F.3.6 halves it and does not say how to round. A complete reversible codestream always has an
    /// even number here, as the transformation doubled the sample (T.800 §F.4.6). One cut to fewer layers
    /// lacks the last bits of its coefficients and can have an odd one. This rounds down. Another
    /// decoder can round up, and so make somewhat other samples, but only of such a codestream.
    fn half(self) -> Self;
}

impl Coefficients<Self> for i32 {
    #[inline]
    fn each(self, f: impl Fn(Self) -> Self) -> Self {
        f(self)
    }

    #[inline]
    fn between(self, before: Self, after: Self, f: impl Fn(Self, Self, Self) -> Self) -> Self {
        f(self, before, after)
    }
}

impl Coefficients<Self> for f32 {
    #[inline]
    fn each(self, f: impl Fn(Self) -> Self) -> Self {
        f(self)
    }

    #[inline]
    fn between(self, before: Self, after: Self, f: impl Fn(Self, Self, Self) -> Self) -> Self {
        f(self, before, after)
    }
}

/// The columns that are transformed at once.
const COLUMNS: usize = 16;

impl<T: Copy + Default> Coefficients<T> for [T; COLUMNS] {
    #[inline]
    fn each(self, f: impl Fn(T) -> T) -> Self {
        self.map(f)
    }

    #[inline]
    fn between(mut self, before: Self, after: Self, f: impl Fn(T, T, T) -> T) -> Self {
        for ((one, before), after) in self.iter_mut().zip(before).zip(after) {
            *one = f(*one, before, after);
        }
        self
    }
}

impl Number for i32 {
    /// T.800 Equations F-5 and F-6. The numbers wrap around, which they do only in a codestream that is
    /// damaged: the coefficients of samples of 16 bits have few more.
    fn synthesize<C: Coefficients<Self>>(line: &mut Line<C>) {
        line.lift_low(|one, before, after| {
            one.wrapping_sub(before.wrapping_add(after).wrapping_add(2) >> 2)
        });
        line.lift_high(|one, before, after| one.wrapping_add(before.wrapping_add(after) >> 1));
    }

    fn half(self) -> Self {
        self >> 1
    }
}

impl Number for f32 {
    /// T.800 Equation F-7, with the parameters of its Table F.4.
    fn synthesize<C: Coefficients<Self>>(line: &mut Line<C>) {
        const ALPHA: f32 = -1.586_134_3;
        const BETA: f32 = -0.052_980_12;
        const GAMMA: f32 = 0.882_911_1;
        const DELTA: f32 = 0.443_506_85;
        const K: f32 = 1.230_174_1;
        line.scale(K, 1.0 / K);
        line.lift_low(|one, before, after| one - DELTA * (before + after));
        line.lift_high(|one, before, after| one - GAMMA * (before + after));
        line.lift_low(|one, before, after| one - BETA * (before + after));
        line.lift_high(|one, before, after| one - ALPHA * (before + after));
    }

    fn half(self) -> Self {
        self / 2.0
    }
}

/// A row, or some columns, of coefficients: the low-pass and the high-pass ones apart. There is one more
/// before the first and after the last of each, for those beyond the ends.
#[derive(Debug, Default)]
pub(super) struct Line<C> {
    low: Vec<C>,
    high: Vec<C>,
    /// How many there are of each, without those beyond the ends.
    lens: [usize; 2],
    /// Whether the first one is high-pass: the first index is odd.
    starts_high: bool,
}

impl<C: Copy + Default> Line<C> {
    /// One that has room for `len` coefficients.
    fn new(len: usize, budget: &mut Budget) -> Result<Self, CodecError> {
        let half = len / 2 + 3;
        Ok(Self {
            low: budget.list(half, C::default())?,
            high: budget.list(half, C::default())?,
            lens: [0; 2],
            starts_high: false,
        })
    }

    fn start(&mut self, lens: [usize; 2], starts_high: bool) {
        self.lens = lens;
        self.starts_high = starts_high;
    }

    /// The low-pass and the high-pass coefficients, for writing them.
    fn parts(&mut self) -> [&mut [C]; 2] {
        let [low, high] = self.lens;
        [&mut self.low[1..=low], &mut self.high[1..=high]]
    }
}

/// Repeats the first and the last of `len` coefficients beyond the ends. That is the periodic symmetric
/// extension (T.800 §F.3.7), as far as the next step looks: around either end, the neighbor beyond is of
/// the same kind as the one before it.
fn extend<C: Copy>(coefficients: &mut [C], len: usize) {
    coefficients[0] = coefficients[1];
    coefficients[len + 1] = coefficients[len];
}

impl<C: Copy> Line<C> {
    /// Changes each low-pass coefficient by itself and the high-pass ones before and after it.
    #[inline]
    fn lift_low<T>(&mut self, f: impl Fn(T, T, T) -> T + Copy)
    where
        C: Coefficients<T>,
    {
        let [low, high] = self.lens;
        extend(&mut self.high, high);
        let first = usize::from(self.starts_high);
        lift(&mut self.low[1..=low], &self.high[first..], f);
    }

    /// Changes each high-pass coefficient by itself and the low-pass ones before and after it.
    #[inline]
    fn lift_high<T>(&mut self, f: impl Fn(T, T, T) -> T + Copy)
    where
        C: Coefficients<T>,
    {
        let [low, high] = self.lens;
        extend(&mut self.low, low);
        let first = usize::from(!self.starts_high);
        lift(&mut self.high[1..=high], &self.low[first..], f);
    }

    #[inline]
    fn scale(&mut self, by_low: f32, by_high: f32)
    where
        C: Coefficients<f32>,
    {
        let [low, high] = self.lens;
        for one in &mut self.low[1..=low] {
            *one = one.each(|one| one * by_low);
        }
        for one in &mut self.high[1..=high] {
            *one = one.each(|one| one * by_high);
        }
    }
}

/// Changes each of `ones` by itself and two of `others`: those of the same number, and the one after.
#[inline]
fn lift<T, C: Coefficients<T>>(ones: &mut [C], others: &[C], f: impl Fn(T, T, T) -> T + Copy) {
    let len = ones.len();
    let (before, after) = (&others[..len], &others[1..=len]);
    for ((one, before), after) in ones.iter_mut().zip(before).zip(after) {
        *one = one.between(*before, *after, f);
    }
}

/// The memory of [`undo`], for a component of a tile.
pub(super) struct Lines<T> {
    row: Line<T>,
    columns: Line<[T; COLUMNS]>,
}

impl<T: Number> Lines<T> {
    /// That for a tile of this width and height.
    pub(super) fn new(
        [width, height]: [usize; 2],
        budget: &mut Budget,
    ) -> Result<Self, CodecError> {
        Ok(Self {
            row: Line::new(width, budget)?,
            columns: Line::new(height, budget)?,
        })
    }
}

/// Undoes a decomposition level (T.800 §F.3.2): makes `area` of a resolution level of the four subbands in
/// its place in `coefficients`, whose rows are of `stride`.
pub(super) fn undo<T: Number>(
    coefficients: &mut [T],
    stride: usize,
    area: &Area,
    lines: &mut Lines<T>,
) {
    let [width, height] = area.sides();
    if width == 0 || height == 0 {
        return;
    }
    let [columns, rows] = area.0;
    // By rows first, and then by columns: the order counts for the rounding of the reversible one.
    let lens = low_and_high(columns);
    let starts_high = !columns[0].is_multiple_of(2);
    for row in coefficients.chunks_mut(stride).take(height) {
        let row = &mut row[..width];
        if width == 1 {
            if starts_high {
                row[0] = row[0].half();
            }
            continue;
        }
        let line = &mut lines.row;
        line.start(lens, starts_high);
        let [low, high] = line.parts();
        let (from_low, from_high) = row.split_at(lens[0]);
        low.copy_from_slice(from_low);
        high.copy_from_slice(from_high);
        T::synthesize(line);
        let [low, high] = line.parts();
        interleave(low, high, starts_high, row);
    }

    let lens = low_and_high(rows);
    let starts_high = !rows[0].is_multiple_of(2);
    if height == 1 {
        if starts_high {
            for one in &mut coefficients[..width] {
                *one = one.half();
            }
        }
        return;
    }
    for first in (0..width).step_by(COLUMNS) {
        let number = COLUMNS.min(width - first);
        let line = &mut lines.columns;
        line.start(lens, starts_high);
        let [low, high] = line.parts();
        let from = coefficients[first..].chunks(stride);
        for (to, from) in low.iter_mut().chain(high).zip(from) {
            copy_columns(&from[..number], to);
        }
        T::synthesize(line);
        let [low, high] = line.parts();
        let mut to = coefficients[first..].chunks_mut(stride);
        let (one, other) = if starts_high {
            (high, low)
        } else {
            (low, high)
        };
        let mut other = other.iter();
        for one in one {
            for from in [Some(&*one), other.next()].into_iter().flatten() {
                if let Some(to) = to.next() {
                    to[..number].copy_from_slice(&from[..number]);
                }
            }
        }
    }
}

/// Does a decomposition level of the reversible transformation (T.800 §F.4.2, §F.4.8.1), the way back from
/// [`undo`]: makes the four subbands of `area` of a resolution level in its place in `samples`, whose rows are
/// of `stride`.
///
/// The numbers are far from 32 bits, by the bound at `guard_bits` in `encoder`.
pub(super) fn analyze(samples: &mut [i32], stride: usize, area: &Area, lines: &mut Lines<i32>) {
    let [width, height] = area.sides();
    if width == 0 || height == 0 {
        return;
    }
    let [columns, rows] = area.0;
    // By columns first, and then by rows: the other way round than `undo`.
    let lens = low_and_high(rows);
    let starts_high = !rows[0].is_multiple_of(2);
    if height == 1 {
        if starts_high {
            for one in &mut samples[..width] {
                *one = one.wrapping_mul(2);
            }
        }
    } else {
        for first in (0..width).step_by(COLUMNS) {
            let number = COLUMNS.min(width - first);
            let line = &mut lines.columns;
            line.start(lens, starts_high);
            let [low, high] = line.parts();
            let (one, other) = if starts_high {
                (high, low)
            } else {
                (low, high)
            };
            let mut from = samples[first..].chunks(stride);
            let mut other = other.iter_mut();
            for one in one {
                for to in [Some(one), other.next()].into_iter().flatten() {
                    if let Some(from) = from.next() {
                        copy_columns(&from[..number], to);
                    }
                }
            }
            analyze_line(line);
            let [low, high] = line.parts();
            let to = samples[first..].chunks_mut(stride);
            for (from, to) in low.iter().chain(&*high).zip(to) {
                to[..number].copy_from_slice(&from[..number]);
            }
        }
    }

    let lens = low_and_high(columns);
    let starts_high = !columns[0].is_multiple_of(2);
    for row in samples.chunks_mut(stride).take(height) {
        let row = &mut row[..width];
        if width == 1 {
            if starts_high {
                row[0] = row[0].wrapping_mul(2);
            }
            continue;
        }
        let line = &mut lines.row;
        line.start(lens, starts_high);
        let [low, high] = line.parts();
        separate(row, starts_high, low, high);
        analyze_line(line);
        let [low, high] = line.parts();
        let (to_low, to_high) = row.split_at_mut(lens[0]);
        to_low.copy_from_slice(low);
        to_high.copy_from_slice(high);
    }
}

/// T.800 Equations F-9 and F-10, for a line of two samples or more: those at even places are in its low-pass
/// part, and the others in its high-pass part.
fn analyze_line<C: Coefficients<i32>>(line: &mut Line<C>) {
    line.lift_high(|one, before, after| one.wrapping_sub(before.wrapping_add(after) >> 1));
    line.lift_low(|one, before, after| {
        one.wrapping_add(before.wrapping_add(after).wrapping_add(2) >> 2)
    });
}

/// Takes the samples of `row` in turn into the low-pass and the high-pass ones, the way back from
/// [`interleave`].
fn separate(row: &[i32], starts_high: bool, low: &mut [i32], high: &mut [i32]) {
    let (one, other) = if starts_high {
        (high, low)
    } else {
        (low, high)
    };
    let (pairs, last) = row.as_chunks::<2>();
    for ((pair, one), other) in pairs.iter().zip(&mut *one).zip(other) {
        [*one, *other] = *pair;
    }
    if let ([last], Some(one)) = (last, one.last_mut()) {
        *one = *last;
    }
}

#[inline]
fn copy_columns<T: Copy>(from: &[T], to: &mut [T; COLUMNS]) {
    if let Some(from) = from.first_chunk() {
        *to = *from;
    } else {
        to[..from.len()].copy_from_slice(from);
    }
}

/// Puts the low-pass and the high-pass samples in turn into `row`.
fn interleave<T: Copy>(low: &[T], high: &[T], starts_high: bool, row: &mut [T]) {
    let (one, other) = if starts_high {
        (high, low)
    } else {
        (low, high)
    };
    let (pairs, last) = row.as_chunks_mut::<2>();
    for ((pair, one), other) in pairs.iter_mut().zip(one).zip(other) {
        *pair = [*one, *other];
    }
    if let ([last], Some(one)) = (last, one.last()) {
        *last = *one;
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// The index in a line from `start` to `end` that stands for `at`, by the periodic symmetric extension
    /// (T.800 Equation F-4).
    fn mirrored(at: i64, start: i64, end: i64) -> usize {
        let period = 2 * (end - start - 1);
        let place = (at - start).rem_euclid(period);
        usize::try_from(place.min(period - place)).unwrap()
    }

    /// Changes the samples whose index is odd, or even, by their neighbors.
    fn step<T: Copy>(line: &mut [T], start: i64, odd: i64, f: impl Fn(T, T, T) -> T) {
        let end = start + i64::try_from(line.len()).unwrap();
        let before = line.to_vec();
        for at in (start..end).filter(|at| at.rem_euclid(2) == odd) {
            let of = |at| before[mirrored(at, start, end)];
            line[mirrored(at, start, end)] = f(of(at), of(at - 1), of(at + 1));
        }
    }

    trait Analysis: Number {
        /// The wavelet transformation of a line that starts at this index (T.800 §F.4.8), its result still
        /// in the places of the samples.
        fn analyze(line: &mut [Self], start: i64);
    }

    impl Analysis for i32 {
        fn analyze(line: &mut [Self], start: i64) {
            if let [one] = line {
                *one <<= start % 2;
                return;
            }
            step(line, start, 1, |one, before, after| {
                one - (before + after).div_euclid(2)
            });
            step(line, start, 0, |one, before, after| {
                one + (before + after + 2).div_euclid(4)
            });
        }
    }

    impl Analysis for f32 {
        fn analyze(line: &mut [Self], start: i64) {
            if let [one] = line {
                *one *= if start % 2 == 0 { 1.0 } else { 2.0 };
                return;
            }
            for (odd, factor) in [
                (1, -1.586_134_3),
                (0, -0.052_980_12),
                (1, 0.882_911_1),
                (0, 0.443_506_85),
            ] {
                step(line, start, odd, |one, before, after| {
                    one + factor * (before + after)
                });
            }
            let k = 1.230_174_1;
            for (at, one) in (start..).zip(line) {
                *one *= if at % 2 == 0 { 1.0 / k } else { k };
            }
        }
    }

    /// The samples of an area, transformed by columns and then by rows (T.800 §F.4.2), and put into the
    /// places of the four subbands.
    fn analyzed<T: Analysis>(samples: &[T], area: &Area) -> Vec<T> {
        let [width, height] = area.sides();
        let start = area.0.map(|[start, _]| i64::try_from(start).unwrap());
        let mut rows: Vec<Vec<T>> = samples.chunks(width).map(<[T]>::to_vec).collect();
        for column in 0..width {
            let mut line: Vec<T> = rows.iter().map(|row| row[column]).collect();
            T::analyze(&mut line, start[1]);
            for (row, one) in rows.iter_mut().zip(line) {
                row[column] = one;
            }
        }
        for row in &mut rows {
            T::analyze(row, start[0]);
        }
        let order = |start: i64, len: usize| {
            let is_odd = move |at: &usize| (start % 2 == 1) != (at % 2 == 1);
            let of = move |odd| (0..len).filter(move |at| is_odd(at) == odd);
            of(false).chain(of(true))
        };
        order(start[1], height)
            .flat_map(|row| order(start[0], width).map(move |column| (row, column)))
            .map(|(row, column)| rows[row][column])
            .collect()
    }

    /// An area of up to 40 by 40 at any place, and samples of 16 bits in it.
    fn images() -> impl Strategy<Value = (Area, Vec<i32>)> {
        let most: u64 = if cfg!(miri) { 10 } else { 40 };
        let side = move || (0_u64..9, 1..most).prop_map(|(start, len)| [start, start + len]);
        [side(), side()].prop_flat_map(|sides| {
            let area = Area(sides);
            let len = usize::try_from(area.len()).unwrap();
            let samples = prop::collection::vec(-32768_i32..32768, len);
            (Just(area), samples)
        })
    }

    /// Undoes a level in an array with rows longer than those of the area.
    fn undone<T: Number>(coefficients: &[T], area: &Area) -> Vec<T> {
        const MORE: usize = 3;
        let [width, _] = area.sides();
        let mut wide: Vec<T> = (coefficients.chunks(width))
            .flat_map(|row| row.iter().copied().chain([T::default(); MORE]))
            .collect();
        let mut lines = Lines::new(area.sides(), &mut Budget::new(0)).unwrap();
        undo(&mut wide, width + MORE, area, &mut lines);
        let rows = wide.chunks(width + MORE);
        rows.flat_map(|row| row[..width].to_vec()).collect()
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 2))]

        // Covers: REQ-CODEC-0008
        #[test]
        fn the_reversible_transformation_is_undone_exactly((area, samples) in images()) {
            prop_assert_eq!(undone(&analyzed(&samples, &area), &area), samples);
        }

        /// The encoder's transformation against the one that these tests have, in rows longer than the area.
        // Covers: REQ-CODEC-0008
        #[test]
        fn a_level_is_done_as_the_standard_has_it((area, samples) in images()) {
            const MORE: usize = 3;
            let [width, _] = area.sides();
            let wide = |rows: &[i32]| -> Vec<i32> {
                (rows.chunks(width)).flat_map(|row| [row, &[7; MORE]].concat()).collect()
            };
            let mut ours = wide(&samples);
            let mut lines = Lines::new(area.sides(), &mut Budget::new(0)).unwrap();
            analyze(&mut ours, width + MORE, &area, &mut lines);
            prop_assert_eq!(ours, wide(&analyzed(&samples, &area)));
        }

        // Covers: REQ-CODEC-0008
        #[test]
        fn the_irreversible_transformation_is_undone_but_for_rounding((area, samples) in images()) {
            #[expect(clippy::cast_precision_loss, reason = "of 16 bits")]
            let samples: Vec<f32> = samples.into_iter().map(|sample| sample as f32).collect();
            for (one, other) in undone(&analyzed(&samples, &area), &area).iter().zip(&samples) {
                prop_assert!((one - other).abs() < 0.1, "{one} for {other}");
            }
        }
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn damaged_coefficients_wrap_around() {
        let area = Area([[0, 5], [1, 6]]);
        for value in [i32::MAX, i32::MIN] {
            undone(&[value; 25], &area);
        }
        undone(&[f32::MAX; 25], &area);
    }
}
