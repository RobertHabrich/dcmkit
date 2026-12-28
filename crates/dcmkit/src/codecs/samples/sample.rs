//! The number types a sample can be given as, and which of them holds the values of which samples.

use crate::codecs::SampleType;

/// A number a sample can be given as: `u8`, `i8`, `u16`, `i16`, `u32`, `i32`, `u64`, `i64`, `f32`
/// or `f64`, for [`FrameSamples::to_vec`] and [`FrameSamples::copy_to`]. Sealed.
///
/// [`FrameSamples::to_vec`]: crate::codecs::FrameSamples::to_vec
/// [`FrameSamples::copy_to`]: crate::codecs::FrameSamples::copy_to
pub trait Sample: Number {}

/// What a number type holds exactly.
#[derive(Debug, Clone, Copy)]
#[allow(unreachable_pub, reason = "in the seal of a public trait")]
pub enum Range {
    /// Unsigned integers of up to so many bits.
    Unsigned(u16),
    /// Two's complement integers of up to so many bits.
    Signed(u16),
    /// Integers up to 2 to the power of this, positive and negative: the bits of the significand.
    /// All of a floating-point number with no more of them.
    Float(u16),
}

impl Range {
    /// Whether every sample of `bits_stored` bits is exactly one of these numbers.
    pub(super) const fn holds(self, sample_type: SampleType, bits_stored: u16) -> bool {
        match (self, sample_type) {
            (Self::Unsigned(bits) | Self::Float(bits), SampleType::Unsigned)
            | (Self::Signed(bits), SampleType::Signed) => bits_stored <= bits,
            // One bit is the sign.
            (Self::Signed(bits), SampleType::Unsigned) => bits_stored < bits,
            // From -2^(n-1), a power of two, to 2^(n-1) - 1: the magnitude has a bit less.
            (Self::Float(bits), SampleType::Signed) => bits_stored - 1 <= bits,
            (Self::Float(_), SampleType::Float) => true,
            (Self::Float(bits), SampleType::Double) => bits >= DOUBLE_SIGNIFICAND,
            (Self::Unsigned(_), SampleType::Signed)
            | (Self::Unsigned(_) | Self::Signed(_), SampleType::Float | SampleType::Double) => {
                false
            }
        }
    }
}

/// The bits of the significand of an `f32`, the leading one that is not stored included.
const SINGLE_SIGNIFICAND: u16 = 24;
/// Those of an `f64`.
const DOUBLE_SIGNIFICAND: u16 = 53;

/// The conversions to a [`Sample`]. `pub` only to seal it: this module is private, so no other
/// crate can name or implement it.
///
/// Each is `as`, so it gives the same number only for one that the type holds. Which samples a
/// type is used for is checked once for the frame ([`Range::holds`]), not for each of them.
#[allow(unreachable_pub, reason = "the seal of a public trait")]
pub trait Number: bytemuck::Pod {
    /// The name of the type.
    const NAME: &'static str;
    /// What it holds.
    const RANGE: Range;

    fn from_u8(value: u8) -> Self;
    fn from_u16(value: u16) -> Self;
    fn from_u32(value: u32) -> Self;
    fn from_u64(value: u64) -> Self;
    fn from_i8(value: i8) -> Self;
    fn from_i16(value: i16) -> Self;
    fn from_i32(value: i32) -> Self;
    fn from_i64(value: i64) -> Self;
    fn from_f32(value: f32) -> Self;
    fn from_f64(value: f64) -> Self;
}

macro_rules! sample {
    ($($t:ident: $range:expr),* $(,)?) => {$(
        impl Sample for $t {}

        impl Number for $t {
            const NAME: &'static str = stringify!($t);
            const RANGE: Range = $range;

            sample!(@from $t: from_u8 u8, from_u16 u16, from_u32 u32, from_u64 u64);
            sample!(@from $t: from_i8 i8, from_i16 i16, from_i32 i32, from_i64 i64);
            sample!(@from $t: from_f32 f32, from_f64 f64);
        }
    )*};
    (@from $t:ident: $($name:ident $from:ident),*) => {$(
        #[allow(
            clippy::cast_lossless,
            clippy::cast_possible_truncation,
            clippy::cast_possible_wrap,
            clippy::cast_precision_loss,
            clippy::cast_sign_loss,
            clippy::unnecessary_cast,
            trivial_numeric_casts,
            reason = "one text for every pair of types; `Range::holds` says which lose nothing"
        )]
        #[inline]
        fn $name(value: $from) -> Self {
            value as $t
        }
    )*};
}
sample!(
    u8: Range::Unsigned(8),
    i8: Range::Signed(8),
    u16: Range::Unsigned(16),
    i16: Range::Signed(16),
    u32: Range::Unsigned(32),
    i32: Range::Signed(32),
    u64: Range::Unsigned(64),
    i64: Range::Signed(64),
    f32: Range::Float(SINGLE_SIGNIFICAND),
    f64: Range::Float(DOUBLE_SIGNIFICAND),
);
