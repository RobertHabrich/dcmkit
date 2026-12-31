//! The coefficients of a code block, decoded bit plane by bit plane (T.800 Annex D).

use crate::codecs::jpeg2000::contexts::{
    self, HIGH_BY_BOTH, HIGH_BY_COLUMNS, LOW_BY_COLUMNS, RUN, SIGN, Significance, UNIFORM,
};
use crate::codecs::jpeg2000::headers::modes;
use crate::codecs::jpeg2000::mq::{ArithmeticDecoder, Decisions, PlainBits};
use crate::codecs::jpeg2000::packets::passes_to_end;

// What is known of four coefficients in a column, a part of a stripe, is in one word, with all that their
// contexts take but for the signs of their neighbors on the left and right:
// - bits 0 to 17: which coefficients are significant, of the six rows of three around and with the four:
//   three bits for each row from the one above on, from left to right;
// - for each of the four, 3 bits after those of the one before: from bit 18 its sign, from bit 19 whether
//   the significance propagation pass of this bit plane decoded it, and from bit 20 whether a magnitude
//   refinement pass did so in any bit plane;
// - bit 30 and bit 31: the sign of the coefficient below the four, and of the one above.
const AROUND_ALL: u32 = 0x3_FFFF;
/// The nine coefficients around the first of the four, and that one. For the next one they are 3 bits up.
const AROUND: u32 = 0x1FF;
const SIGNIFICANT: u32 = 1 << 4;
const NEGATIVE: u32 = 1 << 18;
const DECODED: u32 = 1 << 19;
const REFINED: u32 = 1 << 20;
const BELOW_NEGATIVE: u32 = 1 << 30;
const ABOVE_NEGATIVE: u32 = 1 << 31;
/// The first bit of all four, for a flag of each.
const EACH: u32 = 0o1111;

/// The rows of a stripe (T.800 §D.1).
const STRIPE: usize = 4;

/// The magnitude of a coefficient and its sign, in the highest bit. The bit of bit plane 0 is bit 1, and
/// below the last bit that was decoded is one more that is 1, so that the magnitude is in the middle of what
/// it can be: the reconstruction parameter r of T.800 §E.1.1.2 is 1/2.
pub(super) trait Magnitude: Copy + Default {
    /// Of a coefficient whose highest bit is in `plane`.
    fn first(plane: u32, is_negative: bool) -> Self;

    /// With the bit of `plane`, the one after the last.
    fn refined(self, plane: u32, bit: bool) -> Self;

    /// Of a coefficient whose bits so far do not count, and of whose magnitude the lowest `planes` ones follow.
    fn waiting(planes: u32, is_negative: bool) -> Self;

    /// Whether none of the bits that were decoded is 1.
    fn is_zero(self) -> bool;
}

macro_rules! magnitude {
    ($word:ty) => {
        impl Magnitude for $word {
            #[inline]
            fn first(plane: u32, is_negative: bool) -> Self {
                3 << plane | Self::from(is_negative) << (Self::BITS - 1)
            }

            #[inline]
            fn refined(self, plane: u32, bit: bool) -> Self {
                // The bit in the middle is where that of this plane comes.
                self ^ (Self::from(!bit) << 1 | 1) << plane
            }

            #[inline]
            fn waiting(planes: u32, is_negative: bool) -> Self {
                1 << planes | Self::from(is_negative) << (Self::BITS - 1)
            }

            #[inline]
            fn is_zero(self) -> bool {
                // One bit is that in the middle.
                (self << 1).count_ones() < 2
            }
        }
    };
}

magnitude!(u32);
magnitude!(u64);

/// The most bit planes that a magnitude of 32 bits has.
const MOST_PLANES: u16 = 30;

/// What a code block is, beside its data.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shape {
    pub(super) width: usize,
    pub(super) height: usize,
    /// Whether its subband is high-pass, by columns and by rows.
    pub(super) high: [bool; 2],
    /// The code-block style.
    pub(super) modes: u8,
    /// Its bit planes, without those that are 0 in all coefficients: with those by which the region of
    /// interest is shifted.
    pub(super) planes: u16,
    /// The most bit planes that a coefficient has once that is undone.
    pub(super) most: u8,
    /// By how many bit planes the region of interest is shifted: 0 if there is none.
    pub(super) region: u8,
}

impl Shape {
    /// The bit planes below this one are those of the background (T.800 §H.1).
    fn background(&self) -> u16 {
        self.region.min(self.most).into()
    }

    /// Whether all of the bit planes are those of the background, so that nothing of a region has to be
    /// told from it. It is so without a region, too.
    fn is_plain(&self) -> bool {
        self.region == 0 || self.planes <= self.background()
    }

    /// The most bit planes that a decoded coefficient has.
    fn kept(&self) -> u16 {
        if self.is_plain() {
            self.planes
        } else {
            // Those of the region, once it is shifted down.
            let of_region = self.planes.saturating_sub(self.region.into());
            of_region.max(self.background())
        }
    }
}

/// The decoder of code blocks, with its memory, which each one uses again.
#[derive(Debug, Default)]
pub(super) struct BlockDecoder {
    /// A word for each column of each stripe, with a column on either side and a stripe above and below.
    flags: Vec<u32>,
    /// The magnitudes, by stripe, and in it by column: in the order that they are decoded in. Those of a
    /// code block with too many bit planes for the first are in the second.
    narrow: Vec<u32>,
    wide: Vec<u64>,
    /// The magnitudes of a region of interest, while those of the background are decoded.
    narrow_region: Vec<u32>,
    wide_region: Vec<u64>,
}

/// The coefficients of a code block, by stripe, and in it by column.
#[derive(Debug, Clone, Copy)]
pub(super) enum Coefficients<'b> {
    Narrow(&'b [u32]),
    Wide(&'b [u64]),
}

/// The most bytes that a [`BlockDecoder`] keeps: a code block has at most 4096 coefficients, and 1024 a side.
/// These are the bytes without a region of interest, and [`REGION_BYTES`] those that one takes beside them.
pub(super) const MOST_BYTES: usize = 4096 * 12 + 4 * 1026 * 6;
pub(super) const REGION_BYTES: usize = 4096 * 12;

impl BlockDecoder {
    /// Decodes the code block with this shape and these pieces of data, each with its number of coding
    /// passes: no more than its bit planes have. An error if they are damaged.
    ///
    /// The pieces of a segment that has several are put together in `joined`, which has room for them.
    pub(super) fn decode<'d>(
        &mut self,
        shape: &Shape,
        pieces: impl Iterator<Item = (&'d [u8], u16)>,
        joined: &mut Vec<u8>,
    ) -> Result<Coefficients<'_>, &'static str> {
        let stripes = shape.height.div_ceil(STRIPE);
        self.flags.clear();
        self.flags.resize((shape.width + 2) * (stripes + 2), 0);
        let flags = &mut self.flags;
        let number = shape.width * stripes * STRIPE;
        if shape.kept() <= MOST_PLANES {
            self.narrow.clear();
            self.narrow.resize(number, 0);
            let mut passes = Passes::new(shape, flags, &mut self.narrow, &mut self.narrow_region);
            decode_segments(shape, &mut passes, pieces, joined)?;
            passes.finish();
            Ok(Coefficients::Narrow(&self.narrow))
        } else {
            self.wide.clear();
            self.wide.resize(number, 0);
            let mut passes = Passes::new(shape, flags, &mut self.wide, &mut self.wide_region);
            decode_segments(shape, &mut passes, pieces, joined)?;
            passes.finish();
            Ok(Coefficients::Wide(&self.wide))
        }
    }
}

/// Decodes all coding passes, segment by segment (T.800 §D.4).
fn decode_segments<'d, M: Magnitude>(
    shape: &Shape,
    passes: &mut Passes<'_, M>,
    pieces: impl Iterator<Item = (&'d [u8], u16)>,
    joined: &mut Vec<u8>,
) -> Result<(), &'static str> {
    let mut contexts = contexts::INITIAL;
    let mut pieces = pieces.peekable();
    let mut done = 0_u16;
    while let Some((mut data, number)) = pieces.next() {
        // A piece never goes over the end of a segment.
        let end = done.saturating_add(passes_to_end(shape.modes, done));
        let first = done;
        done += number;
        if done < end && pieces.peek().is_some() {
            joined.clear();
            joined.extend_from_slice(data);
            while let Some((bytes, number)) = pieces.next_if(|_| done < end) {
                joined.extend_from_slice(bytes);
                done += number;
            }
            data = joined;
        }
        // Whether the encoder ended the segment here. Where the last one can go on, it is not known if it
        // did, or if the passes after these were left out.
        let is_whole = done == end || done == most_passes(shape.planes);
        let is_checked = is_whole && shape.modes & modes::PREDICTABLE != 0;
        if is_plain(shape, first) {
            let mut bits = PlainBits::new(data);
            for pass in (first..done).map(|number| Pass::of(shape, number)) {
                bits = passes.decode(pass, bits);
            }
            if is_checked && !bits.is_terminated() {
                return Err(WRONG_END);
            }
            continue;
        }
        let mut decoder = ArithmeticDecoder::new(&mut contexts, data);
        for pass in (first..done).map(|number| Pass::of(shape, number)) {
            decoder = passes.decode(pass, decoder);
            if pass.kind == Kind::Cleanup && shape.modes & modes::SEGMENTATION != 0 {
                let symbol =
                    (0..4).fold(0, |bits, _| bits << 1 | u8::from(decoder.decide(UNIFORM)));
                // Some encoders end the data of a layer a little before the last symbol of it, by which
                // no more than that shows.
                if symbol != SEGMENTATION_SYMBOL && !decoder.is_past_end() {
                    return Err("a code block has a wrong segmentation symbol");
                }
            }
            if shape.modes & modes::RESET != 0 {
                decoder.reset(contexts::INITIAL);
            }
        }
        if is_checked && !decoder.is_terminated() {
            return Err(WRONG_END);
        }
    }
    Ok(())
}

const WRONG_END: &str = "a code block has data that do not end in the predictable way";

/// The coding passes of so many bit planes, at least one (T.800 §D.3).
const fn most_passes(planes: u16) -> u16 {
    (3 * planes).saturating_sub(2)
}

/// Whether the segment that starts with the pass of this number is not arithmetic coded (T.800 Table D.9).
fn is_plain(shape: &Shape, first: u16) -> bool {
    shape.modes & modes::BYPASS != 0
        && first >= modes::FIRST_BYPASSED
        && Pass::of(shape, first).kind != Kind::Cleanup
}

/// T.800 §D.5.
const SEGMENTATION_SYMBOL: u8 = 0b1010;

/// A coding pass over a bit plane.
#[derive(Debug, Clone, Copy)]
struct Pass {
    kind: Kind,
    /// The bit plane, 0 for the lowest.
    plane: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Propagation,
    Refinement,
    Cleanup,
}

impl Pass {
    /// That of this number: the first bit plane has a cleanup pass only (T.800 §D.3).
    fn of(shape: &Shape, number: u16) -> Self {
        let kind = match number % 3 {
            0 => Kind::Cleanup,
            1 => Kind::Propagation,
            _ => Kind::Refinement,
        };
        let above = number.div_ceil(3);
        Self {
            kind,
            // There are no more passes than planes for them, which `packets` saw.
            plane: shape.planes.saturating_sub(above + 1).into(),
        }
    }
}

/// The coding passes of a code block.
struct Passes<'b, M> {
    width: usize,
    height: usize,
    significance: &'static Significance,
    /// What of a stripe the one above it can see: nothing in the vertically causal mode (T.800 §D.7).
    above: u32,
    flags: &'b mut [u32],
    magnitudes: &'b mut [M],
    region: Option<Region<'b, M>>,
}

/// A region of interest, and how far its code block is (T.800 §H.1). It is shifted so far up that its
/// coefficients have a bit that is 1 in the highest bit planes, as many as there are without a shift, and
/// those of the background have none there. The first are decoded, and put aside. Then come the others, in the
/// lowest bit planes, and between the two may be some that count for neither.
struct Region<'b, M> {
    shift: u32,
    /// The bit planes of the background.
    background: u32,
    state: State,
    /// The magnitudes of the region once it is over. None if it has no bit plane.
    magnitudes: &'b mut Vec<M>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    InRegion,
    Between,
    InBackground,
}

impl<'b, M: Magnitude> Passes<'b, M> {
    /// The first coding pass is the next. `region` is for the coefficients of a region.
    fn new(
        shape: &Shape,
        flags: &'b mut [u32],
        magnitudes: &'b mut [M],
        region: &'b mut Vec<M>,
    ) -> Self {
        region.clear();
        Self {
            width: shape.width,
            height: shape.height,
            significance: match shape.high {
                [false, _] => &LOW_BY_COLUMNS,
                [true, false] => &HIGH_BY_COLUMNS,
                [true, true] => &HIGH_BY_BOTH,
            },
            above: if shape.modes & modes::CAUSAL == 0 {
                u32::MAX
            } else {
                0
            },
            flags,
            magnitudes,
            region: (!shape.is_plain()).then(|| Region {
                shift: shape.region.into(),
                background: shape.background().into(),
                state: State::InRegion,
                magnitudes: region,
            }),
        }
    }

    /// Where the bits of `plane`, that of the next pass, are in a magnitude: a region is shifted down.
    fn place(&mut self, plane: u32) -> u32 {
        let Some(region) = &mut self.region else {
            return plane;
        };
        if plane >= region.shift {
            return plane - region.shift;
        }
        if region.state == State::InRegion {
            region.state = State::Between;
            region.magnitudes.reserve_exact(self.magnitudes.len());
            region.magnitudes.extend_from_slice(self.magnitudes);
        }
        if plane >= region.background {
            // These go.
            return 0;
        }
        if region.state == State::Between {
            region.state = State::InBackground;
            // What is significant by now is so to the contexts, but its magnitude starts here.
            let stride = self.width + 2;
            let stripes = self.magnitudes.chunks_exact_mut(STRIPE * self.width);
            for (magnitudes, flags) in stripes.zip(self.flags.chunks_exact(stride).skip(1)) {
                let columns = magnitudes.as_chunks_mut::<STRIPE>().0;
                for (column, word) in columns.iter_mut().zip(&flags[1..]) {
                    for (row, magnitude) in column.iter_mut().enumerate() {
                        let own = word >> (3 * row);
                        *magnitude = if own & SIGNIFICANT == 0 {
                            M::default()
                        } else {
                            M::waiting(region.background, own & NEGATIVE != 0)
                        };
                    }
                }
            }
        }
        plane
    }

    /// Is called after the last pass: puts a region of interest and the background together.
    fn finish(self) {
        let Some(region) = self.region else {
            return;
        };
        if region.state == State::InRegion {
            return;
        }
        for (magnitude, of_region) in self.magnitudes.iter_mut().zip(region.magnitudes) {
            if !of_region.is_zero() {
                *magnitude = *of_region;
            } else if region.state == State::Between || magnitude.is_zero() {
                *magnitude = M::default();
            }
        }
    }

    /// Decodes a pass. The decoder is passed on, and not borrowed, so that it is in registers in between.
    fn decode<D: Decisions>(&mut self, pass: Pass, decoder: D) -> D {
        let place = self.place(pass.plane);
        match pass.kind {
            Kind::Propagation => self.propagate(place, decoder),
            Kind::Refinement => self.refine(place, decoder),
            Kind::Cleanup => self.clean_up(place, decoder),
        }
    }

    /// The significance propagation pass (T.800 §D.3.1).
    fn propagate<D: Decisions>(&mut self, plane: u32, mut decoder: D) -> D {
        let stride = self.width + 2;
        for (stripe, magnitudes) in (0..).zip(self.magnitudes.chunks_exact_mut(STRIPE * self.width))
        {
            let rows = STRIPE.min(self.height - STRIPE * stripe);
            let first = (stripe + 1) * stride + 1;
            for (at, column) in (first..).zip(magnitudes.as_chunks_mut::<STRIPE>().0) {
                let mut word = self.flags[at];
                if word & AROUND_ALL == 0 || (word / SIGNIFICANT) & EACH == EACH {
                    continue;
                }
                for (row, magnitude) in column[..rows].iter_mut().enumerate() {
                    let own = word >> (3 * row);
                    if own & SIGNIFICANT != 0 || own & AROUND == 0 {
                        continue;
                    }
                    let context = self.significance[(own & AROUND) as usize];
                    if decoder.decide(context.into()) {
                        let cell = [at, stride, row];
                        let negative =
                            appear(self.flags, cell, &mut word, self.above, &mut decoder);
                        *magnitude = M::first(plane, negative);
                    }
                    word |= DECODED << (3 * row);
                }
                self.flags[at] = word;
            }
        }
        decoder
    }

    /// The magnitude refinement pass (T.800 §D.3.3).
    fn refine<D: Decisions>(&mut self, plane: u32, mut decoder: D) -> D {
        let stride = self.width + 2;
        for (stripe, magnitudes) in (0..).zip(self.magnitudes.chunks_exact_mut(STRIPE * self.width))
        {
            let first = (stripe + 1) * stride + 1;
            for (at, column) in (first..).zip(magnitudes.as_chunks_mut::<STRIPE>().0) {
                let mut word = self.flags[at];
                // Those that the pass before did not decode.
                let due = (word / SIGNIFICANT) & !(word / DECODED) & EACH;
                if due == 0 {
                    continue;
                }
                for (row, magnitude) in column.iter_mut().enumerate() {
                    if due >> (3 * row) & 1 == 0 {
                        continue;
                    }
                    let own = word >> (3 * row);
                    let has_neighbor = own & (AROUND ^ SIGNIFICANT) != 0;
                    let context = contexts::refinement(own & REFINED != 0, has_neighbor);
                    *magnitude = magnitude.refined(plane, decoder.decide(context));
                    word |= REFINED << (3 * row);
                }
                self.flags[at] = word;
            }
        }
        decoder
    }

    /// The cleanup pass (T.800 §D.3.4).
    fn clean_up<D: Decisions>(&mut self, plane: u32, mut decoder: D) -> D {
        let stride = self.width + 2;
        for (stripe, magnitudes) in (0..).zip(self.magnitudes.chunks_exact_mut(STRIPE * self.width))
        {
            let rows = STRIPE.min(self.height - STRIPE * stripe);
            let first = (stripe + 1) * stride + 1;
            for (at, column) in (first..).zip(magnitudes.as_chunks_mut::<STRIPE>().0) {
                let mut word = self.flags[at];
                let mut row = 0;
                if word & AROUND_ALL == 0 && rows == STRIPE {
                    if !decoder.decide(RUN) {
                        continue;
                    }
                    row = usize::from(decoder.decide(UNIFORM)) << 1;
                    row |= usize::from(decoder.decide(UNIFORM));
                    let cell = [at, stride, row];
                    let negative = appear(self.flags, cell, &mut word, self.above, &mut decoder);
                    column[row] = M::first(plane, negative);
                    row += 1;
                }
                for (row, magnitude) in (row..).zip(&mut column[row..rows]) {
                    let own = word >> (3 * row);
                    if own & (SIGNIFICANT | DECODED) != 0 {
                        continue;
                    }
                    let context = self.significance[(own & AROUND) as usize];
                    if decoder.decide(context.into()) {
                        let cell = [at, stride, row];
                        let negative =
                            appear(self.flags, cell, &mut word, self.above, &mut decoder);
                        *magnitude = M::first(plane, negative);
                    }
                }
                self.flags[at] = word & !(DECODED * EACH);
            }
        }
        decoder
    }
}

/// Decodes the sign of a coefficient that is significant from now on (T.800 §D.3.2), gives whether it is
/// negative, and tells its neighbors: it is in this row of the four of `word`, which is at `at` in `flags`.
/// `word` is written back by the caller.
#[inline]
fn appear<D: Decisions>(
    flags: &mut [u32],
    [at, stride, row]: [usize; 3],
    word: &mut u32,
    above: u32,
    decoder: &mut D,
) -> bool {
    let shift = 3 * row;
    let own = *word >> shift;
    let negative = |word: u32| word >> shift & NEGATIVE;
    let above_negative = if row == 0 {
        *word / ABOVE_NEGATIVE
    } else {
        own >> 15 & 1
    };
    // In the order of `SIGN`.
    let around = own >> 3 & 1
        | own >> 5 << 1 & 2
        | own >> 1 << 2 & 4
        | own >> 7 << 3 & 8
        | negative(flags[at - 1]) >> 18 << 4
        | negative(flags[at + 1]) >> 18 << 5
        | above_negative << 6
        | (own >> 21 & 1) << 7;
    let entry = SIGN[around as usize];
    let is_negative = decoder.sign((entry & 0x7F).into(), entry & 0x80 != 0);

    let sign = u32::from(is_negative);
    *word |= (SIGNIFICANT | (NEGATIVE * sign)) << shift;
    flags[at - 1] |= SIGNIFICANT << 1 << shift;
    flags[at + 1] |= SIGNIFICANT >> 1 << shift;
    if row == 0 {
        // The last row that the stripe above sees.
        let last = 1 << 16;
        flags[at - stride - 1] |= last << 1 & above;
        flags[at - stride] |= (last | (BELOW_NEGATIVE * sign)) & above;
        flags[at - stride + 1] |= last >> 1 & above;
    }
    if row == STRIPE - 1 {
        // The first row that the stripe below sees.
        flags[at + stride - 1] |= 1 << 2;
        flags[at + stride] |= (1 << 1) | (ABOVE_NEGATIVE * sign);
        flags[at + stride + 1] |= 1;
    }
    is_negative
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::codecs::jpeg2000::mq::encoder::{Encoder, PlainEncoder};

    /// Makes up decisions, and encodes them.
    struct Author<'e, E> {
        encoder: &'e mut E,
        random: &'e mut u64,
        /// How often a decision is 1, of 256.
        rare: u8,
    }

    impl<E> Author<'_, E> {
        fn next(&mut self) -> bool {
            *self.random ^= *self.random << 13;
            *self.random ^= *self.random >> 7;
            *self.random ^= *self.random << 17;
            (*self.random >> 20).to_le_bytes()[0] < self.rare
        }
    }

    impl Decisions for Author<'_, Encoder> {
        fn decide(&mut self, context: usize) -> bool {
            let decision = self.next();
            self.encoder.encode(context, decision);
            decision
        }

        fn sign(&mut self, context: usize, flips: bool) -> bool {
            self.decide(context) != flips
        }
    }

    impl Decisions for Author<'_, PlainEncoder> {
        fn decide(&mut self, _: usize) -> bool {
            let bit = self.next();
            self.encoder.put(bit);
            bit
        }

        fn sign(&mut self, context: usize, _: bool) -> bool {
            self.decide(context)
        }
    }

    /// A code block of random coefficients: the data of its segments, each ended in the predictable way, with
    /// their numbers of coding passes, and the magnitudes. `rare` gives for each bit plane how often a decision
    /// is 1, of 256.
    fn written<M: Magnitude>(
        shape: &Shape,
        passes: u16,
        seed: u64,
        rare: impl Fn(u32) -> u8,
    ) -> (Vec<(Vec<u8>, u16)>, Vec<M>) {
        let stripes = shape.height.div_ceil(STRIPE);
        let mut flags = vec![0; (shape.width + 2) * (stripes + 2)];
        let mut magnitudes = vec![M::default(); shape.width * stripes * STRIPE];
        let mut region = vec![];
        let mut to = Passes::new(shape, &mut flags, &mut magnitudes, &mut region);
        let (mut encoder, mut random) = (Encoder::new(), seed | 1);
        let random = &mut random;
        let mut segments = vec![];
        let mut done = 0;
        while done < passes {
            let number = passes_to_end(shape.modes, done).min(passes - done);
            let all = (done..done + number).map(|number| Pass::of(shape, number));
            let data = if is_plain(shape, done) {
                let mut encoder = PlainEncoder::default();
                for pass in all {
                    let encoder = &mut encoder;
                    to.decode(
                        pass,
                        Author {
                            encoder,
                            random,
                            rare: rare(pass.plane),
                        },
                    );
                }
                encoder.terminate()
            } else {
                for pass in all {
                    let encoder = &mut encoder;
                    to.decode(
                        pass,
                        Author {
                            encoder,
                            random,
                            rare: rare(pass.plane),
                        },
                    );
                    if pass.kind == Kind::Cleanup && shape.modes & modes::SEGMENTATION != 0 {
                        for bit in [true, false, true, false] {
                            encoder.encode(UNIFORM, bit);
                        }
                    }
                    if shape.modes & modes::RESET != 0 {
                        encoder.reset();
                    }
                }
                encoder.terminate()
            };
            segments.push((data, number));
            done += number;
        }
        (segments, magnitudes)
    }

    fn decoded(shape: &Shape, segments: &[(Vec<u8>, u16)]) -> Result<Vec<u32>, &'static str> {
        let pieces = segments.iter().map(|(data, number)| (&data[..], *number));
        match BlockDecoder::default().decode(shape, pieces, &mut vec![])? {
            Coefficients::Narrow(words) => Ok(words.to_vec()),
            Coefficients::Wide(_) => unreachable!("few bit planes"),
        }
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(512, 4))]

        /// Data that end in the predictable way are decoded, whatever else the code-block style says.
        // Covers: REQ-CODEC-0008
        #[test]
        fn data_that_end_in_the_predictable_way_are_not_damaged(
            (width, height) in (1_usize..12, 1_usize..12),
            high in any::<[bool; 2]>(),
            modes in (0_u8..64).prop_map(|modes| modes | modes::PREDICTABLE),
            (planes, passes) in (1_u16..=12)
                .prop_flat_map(|planes| (Just(planes), 1..=most_passes(planes))),
            (seed, rare) in (any::<u64>(), 1_u8..=255),
        ) {
            let shape = Shape { width, height, high, modes, planes, most: 12, region: 0 };
            for passes in [passes, most_passes(planes)] {
                let (segments, magnitudes) = written(&shape, passes, seed, |_| rare);
                prop_assert_eq!(decoded(&shape, &segments), Ok(magnitudes));
            }
        }
    }

    /// Of a segment that is whole, almost every change shows, and otherwise none does, as nothing says where it
    /// should end.
    // Covers: REQ-CODEC-0008
    #[test]
    fn changed_data_do_not_end_in_the_predictable_way() {
        let bypass = modes::BYPASS;
        let (seeds, side, places) = if cfg!(miri) { (1, 8, 1) } else { (40, 16, 8) };
        // With the coding passes, the segment that is changed, arithmetic coded or plain bits, and how many of
        // ten changes show. A plain bit does only if the pass then has another number of them.
        for (name, modes, passes, changed, least) in [
            ("the whole block", 0, most_passes(8), 0, 9),
            ("up to the bypass", bypass, most_passes(8), 0, 9),
            ("plain bits", bypass, most_passes(8), 1, 6),
            ("a pass", modes::TERMINATE, 9, 8, 8),
            ("a pass of plain bits", modes::TERMINATE | bypass, 12, 11, 6),
            ("a segment that can go on", 0, most_passes(8) - 1, 0, 0),
        ] {
            let shape = Shape {
                width: side,
                height: side,
                high: [false; 2],
                modes: modes | modes::PREDICTABLE,
                planes: 8,
                most: 8,
                region: 0,
            };
            let (mut found, mut all) = (0, 0);
            for seed in 1..=seeds {
                let (segments, _) =
                    written::<u32>(&shape, passes, seed * 0x1234_5678_9ABC, |_| 100);
                let data = &segments[changed].0;
                assert!(data.len() > 2, "{name}");
                for at in (0..data.len()).step_by(1 + data.len() / places) {
                    let mut flipped = data.clone();
                    flipped[at] ^= 1 << (seed % 7);
                    let mut shorter = data.clone();
                    shorter.remove(at);
                    let mut longer = data.clone();
                    longer.insert(at, 0x35);
                    for other in [flipped, shorter, longer] {
                        let mut segments = segments.clone();
                        segments[changed].0 = other;
                        all += 1;
                        found += u32::from(decoded(&shape, &segments) == Err(WRONG_END));
                    }
                }
            }
            assert!(
                cfg!(miri) || 10 * found >= least * all,
                "{name}: {found} of {all}"
            );
            assert!(found == 0 || least > 0, "{name}: {found} of {all}");
        }
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

        /// Any data give coefficients, or an error for a segmentation symbol. They do not depend on what
        /// was decoded before, nor on how the data of a segment are cut into pieces, and those with more
        /// bit planes than 32 bits hold are the same but for the planes below.
        // Covers: REQ-CODEC-0008
        #[test]
        fn the_coefficients_are_those_of_the_data(
            (width, height) in (1_usize..20, 1_usize..20),
            high in any::<[bool; 2]>(),
            // Random data do not end in the predictable way.
            modes in (0_u8..64).prop_map(|modes| modes & !modes::PREDICTABLE),
            planes in 1_u16..=12,
            passes in 0.0..1.0_f32,
            data in prop::collection::vec(any::<u8>(), 0..200),
            before in prop::collection::vec(any::<u8>(), 0..100),
        ) {
            let most = 3 * planes - 2;
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a part")]
            let passes = 1 + (f32::from(most - 1) * passes) as u16;
            let shape = Shape { width, height, high, modes, planes, most: 12, region: 0 };
            // A piece for each segment, with some bytes each.
            let mut pieces = vec![];
            let (mut done, mut rest) = (0, &data[..]);
            while done < passes {
                let number = passes_to_end(modes, done).min(passes - done);
                let len = if done + number == passes { rest.len() } else { rest.len().min(7) };
                let (bytes, after) = rest.split_at(len);
                pieces.push((bytes, number));
                (done, rest) = (done + number, after);
            }
            // The same, but each segment of several passes in two pieces.
            let cut = pieces.iter().flat_map(|(bytes, number)| {
                let (first, second) = bytes.split_at(bytes.len() / 2);
                [(first, number / 2), (second, number - number / 2)]
            });

            let mut decoder = BlockDecoder::default();
            let narrow = decoder.decode(&shape, pieces.iter().copied(), &mut vec![]).map(|found| match found {
                Coefficients::Narrow(words) => words.to_vec(),
                Coefficients::Wide(_) => vec![],
            });
            if modes & modes::SEGMENTATION == 0 {
                prop_assert_eq!(narrow.as_ref().map(Vec::len), Ok(width * height.div_ceil(4) * 4));
            }
            let other = Shape { width: 20, height: 5, planes: 30, modes: 0, ..shape };
            decoder.decode(&other, [(&before[..], 40)].into_iter(), &mut vec![]).unwrap();
            let again = decoder.decode(&shape, cut, &mut vec![]).map(|found| match found {
                Coefficients::Narrow(words) => words.to_vec(),
                Coefficients::Wide(_) => vec![],
            });
            prop_assert_eq!(&again, &narrow);

            let deep = Shape { planes: planes + 25, ..shape };
            let wide = decoder.decode(&deep, pieces.iter().copied(), &mut vec![]).map(|found| match found {
                Coefficients::Narrow(_) => vec![],
                Coefficients::Wide(words) => words.to_vec(),
            });
            let expected = narrow.map(|words| {
                let word = |word: u32| u64::from(word >> 31) << 63 | u64::from(word << 1 >> 1) << 25;
                words.into_iter().map(word).collect::<Vec<_>>()
            });
            if planes + 25 > MOST_PLANES {
                prop_assert_eq!(wide, expected);
            }
        }
    }

    /// All bits of a coefficient, of any number of bit planes.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    struct Whole {
        bits: [u64; 5],
        /// The last bit plane that was decoded.
        last: u32,
        is_negative: bool,
    }

    impl Whole {
        fn bit(&self, plane: u32) -> bool {
            self.bits[plane as usize / 64] >> (plane % 64) & 1 == 1
        }
    }

    impl Magnitude for Whole {
        fn first(plane: u32, is_negative: bool) -> Self {
            let none = Self {
                is_negative,
                ..Self::default()
            };
            none.refined(plane, true)
        }

        fn refined(mut self, plane: u32, bit: bool) -> Self {
            self.bits[plane as usize / 64] |= u64::from(bit) << (plane % 64);
            Self {
                last: plane,
                ..self
            }
        }

        fn waiting(_: u32, _: bool) -> Self {
            unreachable!("no region")
        }

        fn is_zero(self) -> bool {
            self.bits == [0; 5]
        }
    }

    /// What T.800 §H.1 makes, step by step, of a coefficient whose subband has `most` bit planes, and as many
    /// more as `shift` says: its magnitude, with a bit more that is in the middle of what is missing.
    fn unshifted(whole: &Whole, most: u32, shift: u32) -> (u64, bool) {
        let all = most + shift;
        let decoded = all - whole.last;
        // The most significant bit is the first.
        let msb = |number: u32| number <= decoded && whole.bit(all - number);
        let (bits, decoded): (Vec<bool>, u32) = if decoded < most {
            ((1..=most).map(msb).collect(), decoded)
        } else if (1..=most).any(msb) {
            ((1..=most).map(msb).collect(), most)
        } else {
            let bits = (1..=most).map(|number| msb(number + shift));
            (bits.collect(), decoded.saturating_sub(shift))
        };
        let magnitude = bits.iter().fold(0, |all, bit| all << 1 | u64::from(*bit));
        if magnitude == 0 {
            (0, false)
        } else {
            (magnitude << 1 | 1 << (most - decoded), whole.is_negative)
        }
    }

    /// The magnitudes and whether they are negative.
    fn with_region(shape: &Shape, segments: &[(Vec<u8>, u16)]) -> Vec<(u64, bool)> {
        let pieces = segments.iter().map(|(data, number)| (&data[..], *number));
        let mut decoder = BlockDecoder::default();
        match decoder.decode(shape, pieces, &mut vec![]).unwrap() {
            Coefficients::Narrow(words) => (words.iter())
                .map(|word| ((word << 1 >> 1).into(), word >> 31 == 1))
                .collect(),
            Coefficients::Wide(words) => (words.iter())
                .map(|word| (word << 1 >> 1, word >> 63 == 1))
                .collect(),
        }
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(1024, 4))]

        /// A code block with any shift, coefficients of the region and of the background, some with bits between
        /// those of the two, and any coding passes left out, comes to what T.800 §H.1 says of its bits.
        // Covers: REQ-CODEC-0008
        #[test]
        fn a_region_of_interest_is_told_from_the_background(
            (width, height) in (1_usize..10, 1_usize..10),
            high in any::<[bool; 2]>(),
            modes in 0_u8..64,
            (most, region) in (0_u8..=37, prop_oneof![1_u8..=40, 1_u8..=255]),
            planes in 0.0..=1.0_f32,
            passes in prop_oneof![Just(1.0_f32), 0.0..=1.0_f32],
            seed in any::<u64>(),
            (in_region, between, below) in (0_u8..12, 0_u8..3, any::<u8>()),
        ) {
            let part = |of: f32, all: u16| {
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a part")]
                let part = (of * f32::from(all - 1)) as u16;
                1 + part
            };
            let modes = modes | modes::PREDICTABLE;
            let planes = part(planes, u16::from(most) + u16::from(region));
            let passes = part(passes, most_passes(planes));
            let shape = Shape { width, height, high, modes, planes, most, region };
            let plain = Shape { region: 0, ..shape };
            let (most, shift) = (u32::from(most), u32::from(region));
            let (segments, whole) = written::<Whole>(&plain, passes, seed, |plane| {
                if plane >= shift {
                    in_region
                } else if plane >= most {
                    between
                } else {
                    below
                }
            });
            let expected: Vec<_> = whole.iter().map(|whole| unshifted(whole, most, shift)).collect();
            prop_assert_eq!(with_region(&shape, &segments), expected);
        }
    }

    /// Encodes the bits of the only coefficient of a code block, which is negative.
    struct Coefficient<'e> {
        encoder: &'e mut Encoder,
        bits: &'e mut dyn Iterator<Item = bool>,
    }

    impl Decisions for Coefficient<'_> {
        fn decide(&mut self, context: usize) -> bool {
            let bit = self.bits.next().unwrap();
            self.encoder.encode(context, bit);
            bit
        }

        fn sign(&mut self, context: usize, flips: bool) -> bool {
            self.encoder.encode(context, !flips);
            true
        }
    }

    /// With a shift by the bit planes there are, or fewer, or more than a magnitude has, one coefficient is of
    /// the region, and one of the background has its highest bit right below: each in the middle of what its
    /// own missing bits can make of it.
    // Covers: REQ-CODEC-0008
    #[test]
    #[expect(
        clippy::unusual_byte_groupings,
        reason = "the magnitude, and what is below it"
    )]
    fn a_region_and_the_background_end_each_in_their_own_middle() {
        // The bits of both as T.800 §H.1 counts them, and what comes of them: twice the magnitude, and the
        // middle.
        for (most, shift, bits, last, expected) in [
            // The lowest bit of the region, and all bits of the background.
            (4_u32, 4_u32, &[4][..], 0, 0b0001_1),
            (4, 4, &[3], 0, 0b1000_1),
            (4, 4, &[3, 1], 1, 0b101_10),
            // A region that is not all there, and one with bits below it, which are not of it.
            (4, 4, &[7, 5], 5, 0b101_10),
            (4, 4, &[6, 1], 0, 0b0100_1),
            // Bits of neither.
            (4, 9, &[8, 4], 0, 0),
            (4, 9, &[8, 2], 2, 0b01_100),
            (4, 9, &[8], 5, 0),
            // A shift by less than would keep the two apart.
            (4, 2, &[1], 0, 0b0010_1),
            (4, 2, &[2, 0], 0, 0b0001_1),
            (4, 255, &[255, 254], 0, 0b0001_1),
            (4, 255, &[3, 0], 0, 0b1001_1),
        ] {
            let mut whole = Whole::first(bits[0], true);
            for plane in (last..bits[0]).rev() {
                whole = whole.refined(plane, bits.contains(&plane));
            }
            let name = format!("{bits:?} of {most} and {shift}");
            let is_negative = expected != 0;
            let expected = (expected, is_negative);
            assert_eq!(unshifted(&whole, most, shift), expected, "{name}");

            let shape = Shape {
                width: 1,
                height: 1,
                high: [false; 2],
                modes: 0,
                planes: u16::try_from(bits[0] + 1).unwrap(),
                most: most.try_into().unwrap(),
                region: shift.try_into().unwrap(),
            };
            let plain = Shape { region: 0, ..shape };
            let (mut flags, mut words) = ([0; 9], [Whole::default(); STRIPE]);
            let mut region = vec![];
            let mut to = Passes::new(&plain, &mut flags, &mut words, &mut region);
            let mut encoder = Encoder::new();
            let mut all = (last..=bits[0]).rev().map(|plane| bits.contains(&plane));
            let passes = most_passes(u16::try_from(bits[0] - last + 1).unwrap());
            for number in 0..passes {
                let next = Coefficient {
                    encoder: &mut encoder,
                    bits: &mut all,
                };
                to.decode(Pass::of(&plain, number), next);
            }
            assert_eq!(words[0], whole, "{name}");
            let segments = [(encoder.terminate(), passes)];
            assert_eq!(with_region(&shape, &segments)[0], expected, "{name}");
        }
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn a_magnitude_is_in_the_middle_of_what_it_can_be() {
        // Bit plane 3 is bit 4. Of 1???, the middle is 11??, and each further bit halves the rest.
        let first = u32::first(3, true);
        assert_eq!(first, 1 << 31 | 0b1_1000);
        assert_eq!(first.refined(2, true), 1 << 31 | 0b1_1100);
        assert_eq!(first.refined(2, false), 1 << 31 | 0b1_0100);
        let last = first.refined(2, false).refined(1, true).refined(0, true);
        assert_eq!(last, 1 << 31 | 0b1_0111);
        assert_eq!(u64::first(36, false).refined(35, true), 0b111 << 35);
    }
}
