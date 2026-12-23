use crate::encoding::byte_order::ByteOrder;
use crate::encoding::error::DecodeError;

/// A forward-only cursor over a byte slice, with primitive reads in either byte order.
///
/// Reads borrow from the underlying slice (zero-copy); running out of input yields
/// [`DecodeError::UnexpectedEof`] rather than panicking.
#[derive(Debug, Clone)]
pub struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    /// Creates a reader positioned at the start of `data`.
    #[must_use]
    pub const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// The current byte offset from the start of the input.
    #[must_use]
    pub const fn position(&self) -> usize {
        self.pos
    }

    /// The number of bytes not yet consumed.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    /// Returns `true` if all input has been consumed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    /// Consumes and returns the next `n` bytes, or [`DecodeError::UnexpectedEof`] if fewer remain.
    pub fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::UnexpectedEof)?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or(DecodeError::UnexpectedEof)?;
        self.pos = end;
        Ok(slice)
    }

    /// Consumes and returns the next little-endian `u16`.
    pub fn read_u16(&mut self) -> Result<u16, DecodeError> {
        self.read_u16_with(ByteOrder::LittleEndian)
    }

    /// Consumes and returns the next little-endian `u32`.
    pub fn read_u32(&mut self) -> Result<u32, DecodeError> {
        self.read_u32_with(ByteOrder::LittleEndian)
    }

    /// Consumes and returns the next `u16` in the given byte order.
    pub fn read_u16_with(&mut self, order: ByteOrder) -> Result<u16, DecodeError> {
        let b = self.read_bytes(2)?;
        let bytes = [b[0], b[1]];
        Ok(match order {
            ByteOrder::LittleEndian => u16::from_le_bytes(bytes),
            ByteOrder::BigEndian => u16::from_be_bytes(bytes),
        })
    }

    /// Consumes and returns the next `u32` in the given byte order.
    pub fn read_u32_with(&mut self, order: ByteOrder) -> Result<u32, DecodeError> {
        let b = self.read_bytes(4)?;
        let bytes = [b[0], b[1], b[2], b[3]];
        Ok(match order {
            ByteOrder::LittleEndian => u32::from_le_bytes(bytes),
            ByteOrder::BigEndian => u32::from_be_bytes(bytes),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ByteReader;
    use crate::encoding::byte_order::ByteOrder;
    use crate::encoding::error::DecodeError;

    #[test]
    fn reads_primitives_in_either_byte_order() {
        // Covers: REQ-ENC-0005
        let bytes = [0x12, 0x34, 0x12, 0x34, 0x56, 0x78];
        let mut le = ByteReader::new(&bytes);
        assert_eq!(le.read_u16_with(ByteOrder::LittleEndian), Ok(0x3412));
        assert_eq!(le.read_u32_with(ByteOrder::LittleEndian), Ok(0x7856_3412));
        let mut be = ByteReader::new(&bytes);
        assert_eq!(be.read_u16_with(ByteOrder::BigEndian), Ok(0x1234));
        assert_eq!(be.read_u32_with(ByteOrder::BigEndian), Ok(0x1234_5678));
        assert_eq!(
            be.read_u16_with(ByteOrder::BigEndian),
            Err(DecodeError::UnexpectedEof)
        );
    }
}
