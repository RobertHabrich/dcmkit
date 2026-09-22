//! The binary VRs (PS3.5 Table 6.2-1) as typed slices.
//!
//! Values in the object model are always little endian (the parser swaps a big-endian stream's
//! binary values on the way in, PS3.5 §7.3), so a value field is the concatenation of its values
//! in `to_le_bytes` form. On a little-endian host that is also the in-memory layout of a `[T]`,
//! and a field that happens to be suitably aligned is borrowed as one; otherwise the values are
//! copied out with `from_le_bytes`.

use std::borrow::Cow;

use bytemuck::Pod;

/// A numeric type a binary VR is made of: fixed size, read from little-endian bytes.
pub(crate) trait LeValue: Pod {
    /// Reads one value from exactly `size_of::<Self>()` bytes.
    fn from_le(bytes: &[u8]) -> Self;
}

macro_rules! le_value {
    ($($t:ty),*) => {$(
        impl LeValue for $t {
            fn from_le(bytes: &[u8]) -> Self {
                <$t>::from_le_bytes(bytes.try_into().expect("chunks_exact yields size_of bytes"))
            }
        }
    )*};
}
le_value!(u16, i16, u32, i32, u64, i64, f32, f64);

/// The values in a little-endian value field, or `None` if its length is not a multiple of
/// `size_of::<T>()`.
///
/// Borrows when the host is little endian and `bytes` is aligned for `T`; copies otherwise.
pub(crate) fn values<T: LeValue>(bytes: &[u8]) -> Option<Cow<'_, [T]>> {
    let size = size_of::<T>();
    if !bytes.len().is_multiple_of(size) {
        return None;
    }
    #[cfg(target_endian = "little")]
    if let Ok(slice) = bytemuck::try_cast_slice::<u8, T>(bytes) {
        return Some(Cow::Borrowed(slice));
    }
    Some(Cow::Owned(
        bytes.chunks_exact(size).map(T::from_le).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::values;
    use std::borrow::Cow;

    /// An 8-byte-aligned buffer, so that offsets into it have known alignment.
    fn aligned(bytes: &[u8]) -> Vec<u64> {
        let mut words = vec![0_u64; bytes.len().div_ceil(8)];
        bytemuck::cast_slice_mut::<u64, u8>(&mut words)[..bytes.len()].copy_from_slice(bytes);
        words
    }

    #[test]
    fn reads_little_endian_values_of_every_width() {
        // Covers: REQ-OBJ-0002
        assert_eq!(
            values::<u16>(&[0x34, 0x12, 0xFF, 0xFF]).unwrap().as_ref(),
            [0x1234, 0xFFFF]
        );
        assert_eq!(values::<i16>(&[0xFF, 0xFF]).unwrap().as_ref(), [-1]);
        assert_eq!(
            values::<u32>(&[0x78, 0x56, 0x34, 0x12]).unwrap().as_ref(),
            [0x1234_5678]
        );
        assert_eq!(
            values::<i32>(&[0xFF, 0xFF, 0xFF, 0x7F]).unwrap().as_ref(),
            [i32::MAX]
        );
        assert_eq!(
            values::<u64>(&[1, 0, 0, 0, 0, 0, 0, 0]).unwrap().as_ref(),
            [1]
        );
        assert_eq!(values::<i64>(&[0xFF; 8]).unwrap().as_ref(), [-1]);
        assert_eq!(
            values::<f32>(&1.5_f32.to_le_bytes()).unwrap().as_ref(),
            [1.5]
        );
        assert_eq!(
            values::<f64>(&(-2.25_f64).to_le_bytes()).unwrap().as_ref(),
            [-2.25]
        );
        assert!(values::<u16>(&[]).unwrap().is_empty());
    }

    #[test]
    fn length_must_be_a_multiple_of_the_size() {
        // Covers: REQ-OBJ-0002
        assert!(values::<u16>(&[1]).is_none());
        assert!(values::<u32>(&[1, 2, 3, 4, 5, 6]).is_none());
        assert!(values::<f64>(&[0; 12]).is_none());
    }

    #[test]
    fn borrows_when_aligned_and_copies_otherwise() {
        // Covers: REQ-OBJ-0002
        let words = aligned(&[0, 1, 0, 2, 0, 3, 0, 4, 0, 5]);
        let bytes = &bytemuck::cast_slice::<u64, u8>(&words)[..10];
        let at_zero = values::<u16>(&bytes[..4]).unwrap();
        let at_one = values::<u16>(&bytes[1..5]).unwrap();
        assert_eq!(at_zero.as_ref(), [0x0100, 0x0200]);
        assert_eq!(at_one.as_ref(), [0x0001, 0x0002]);
        if cfg!(target_endian = "little") {
            assert!(matches!(at_zero, Cow::Borrowed(_)), "2-aligned: borrowed");
            assert!(matches!(
                values::<u32>(&bytes[..8]).unwrap(),
                Cow::Borrowed(_)
            ));
            assert!(
                matches!(values::<u32>(&bytes[2..6]).unwrap(), Cow::Owned(_)),
                "2-aligned is not enough for u32"
            );
        } else {
            assert!(
                matches!(at_zero, Cow::Owned(_)),
                "big-endian host: always copied"
            );
        }
        assert!(matches!(at_one, Cow::Owned(_)), "odd offset: copied");
    }
}
