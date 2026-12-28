//! Values a reader left unread (REQ-PARSE-0013): where each one is in its source, so that it can
//! be read on demand.

use std::io::{self, Read, Seek, SeekFrom};

use crate::encoding::ByteOrder;

use crate::object::encapsulated::EncapsulatedPixelData;
use crate::object::frames::{FrameError, FrameLayout, Frames};

/// The most bytes [`ByteRange::read_from`] reserves before the source has delivered any: a length
/// may be stale or hostile, so memory follows what the source actually holds.
const INITIAL_CAPACITY_CAP: u32 = 64 * 1024;

/// Where a value left unread is in its source: the offset of the value's first byte, not of its
/// header, and its length in bytes.
///
/// # Examples
/// ```
/// use dcmkit::object::ByteRange;
/// use std::io::Cursor;
///
/// let range = ByteRange { offset: 2, length: 3 };
/// assert_eq!(range.read_from(&mut Cursor::new(b"abcdef"))?, b"cde");
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a range is where it starts and how long it is"
)]
pub struct ByteRange {
    /// The offset of the value's first byte in the source.
    pub offset: u64,
    /// The value's length in bytes.
    pub length: u32,
}

impl ByteRange {
    /// Reads these bytes from `source`, as they are encoded. An empty range does not touch the
    /// source.
    ///
    /// Memory grows with what the source delivers, not with [`length`](Self::length) alone.
    ///
    /// # Errors
    /// Whatever `source` fails with, and [`io::ErrorKind::UnexpectedEof`] if it ends before the
    /// range does, as a file that changed since it was read may.
    pub fn read_from(&self, source: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
        if self.length == 0 {
            return Ok(Vec::new());
        }
        source.seek(SeekFrom::Start(self.offset))?;
        let capacity = self.length.min(INITIAL_CAPACITY_CAP);
        let mut bytes = Vec::with_capacity(usize::try_from(capacity).unwrap_or_default());
        source
            .by_ref()
            .take(u64::from(self.length))
            .read_to_end(&mut bytes)?;
        if u32::try_from(bytes.len()) != Ok(self.length) {
            return Err(self.cut_short());
        }
        Ok(bytes)
    }

    /// The error of a source that ends within these bytes.
    fn cut_short(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "the source ends before the {} bytes at byte offset {}",
                self.length, self.offset
            ),
        )
    }
}

/// A value left unread: where it is, and the byte order it is encoded in there, which is that of
/// the data set or item that holds it (PS3.5 §7.3, §6.2.2).
///
/// [`DataElement::load`](crate::object::DataElement::load) reads it and converts it to the
/// little-endian byte order the object model holds values in.
///
/// A reader makes these. An application that keeps them, in an index of its files say, stores the
/// fields and makes the value again with [`new`](Self::new).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeferredValue {
    /// Where the value is in the source.
    pub range: ByteRange,
    /// The byte order the value is encoded in.
    pub byte_order: ByteOrder,
}

impl DeferredValue {
    /// The value at `range`, encoded in `byte_order`.
    #[must_use]
    pub const fn new(range: ByteRange, byte_order: ByteOrder) -> Self {
        Self { range, byte_order }
    }
}

/// Encapsulated Pixel Data left unread (PS3.5 Annex A.4): where its Basic Offset Table and each
/// of its fragments are. These are byte runs, never byte-swapped. A reader makes these, or
/// [`new`](Self::new) from the ranges.
///
/// # Examples
/// ```
/// use dcmkit::object::{ByteRange, DeferredPixelData};
/// use std::io::Cursor;
///
/// let source = [14_u32.to_le_bytes().as_slice(), &[0xA1, 0xA2]].concat();
/// let deferred = DeferredPixelData::new(
///     ByteRange { offset: 0, length: 4 },
///     vec![ByteRange { offset: 4, length: 2 }],
/// );
/// let mut source = Cursor::new(source);
/// assert_eq!(deferred.load_offset_table(&mut source)?, [14]);
/// assert_eq!(deferred.load(&mut source)?.fragments, [vec![0xA1, 0xA2]]);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeferredPixelData {
    /// Where the Basic Offset Table's bytes are. Empty for an empty table, and for one that is
    /// not a whole number of entries, which reading takes as empty.
    pub offset_table: ByteRange,
    /// Where each fragment's bytes are, in order.
    pub fragments: Vec<ByteRange>,
}

impl DeferredPixelData {
    /// The Basic Offset Table at `offset_table`, and the fragments at `fragments`, in order.
    #[must_use]
    pub const fn new(offset_table: ByteRange, fragments: Vec<ByteRange>) -> Self {
        Self {
            offset_table,
            fragments,
        }
    }

    /// Reads the Basic Offset Table from `source`: 32-bit little-endian byte offsets, one per
    /// frame (PS3.5 Annex A.4, Table A.4-1).
    ///
    /// # Errors
    /// Those of [`ByteRange::read_from`], and [`io::ErrorKind::InvalidData`] for a range that is
    /// not a whole number of entries, which no reader records.
    pub fn load_offset_table(&self, source: &mut (impl Read + Seek)) -> io::Result<Vec<u32>> {
        if !self.offset_table.length.is_multiple_of(4) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a Basic Offset Table is a whole number of 32-bit entries",
            ));
        }
        let table = self.offset_table.read_from(source)?;
        Ok(table
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }

    /// Where the fragments of every frame are, by the rules [`Frames`] states, so that a frame can
    /// be read without the others. Nothing is read for it.
    ///
    /// `offset_table` is what [`load_offset_table`](Self::load_offset_table) returned. `layout` is
    /// what the data set that holds this Pixel Data says of its frames: [`FrameLayout::of`] reads
    /// it. The frames are those that [`EncapsulatedPixelData::frames`] finds once everything is
    /// loaded.
    ///
    /// # Errors
    /// [`FrameError::BasicOffsetTableLength`] when `offset_table` does not have the length
    /// recorded in [`offset_table`](Self::offset_table), as when it was not loaded, and the other
    /// [`FrameError`]s when the frame boundaries cannot be determined, or the offset tables
    /// contradict the standard, the fragments, the Number of Frames or each other.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::{ByteRange, DeferredPixelData, FrameLayout};
    /// use std::io::Cursor;
    ///
    /// // A Basic Offset Table of two frames, and three fragments, each after its item's tag and
    /// // length: the first frame has two of them.
    /// let mut source = Vec::new();
    /// for item in [&[0, 0, 0, 0, 20, 0, 0, 0][..], &[1, 2], &[3, 4], &[5, 6]] {
    ///     source.extend([0xFE, 0xFF, 0x00, 0xE0, item.len() as u8, 0, 0, 0]);
    ///     source.extend(item);
    /// }
    /// let mut source = Cursor::new(source);
    /// // What a reader records of it:
    /// let pixels = DeferredPixelData::new(
    ///     ByteRange { offset: 8, length: 8 },
    ///     [24, 34, 44].map(|offset| ByteRange { offset, length: 2 }).to_vec(),
    /// );
    ///
    /// let offset_table = pixels.load_offset_table(&mut source)?;
    /// let frames = pixels.frames(&offset_table, &FrameLayout::new())?;
    /// assert_eq!(frames.len(), 2);
    ///
    /// let mut frame = Vec::new();
    /// for fragment in frames.get(0).expect("there are two frames") {
    ///     frame.extend(fragment.read_from(&mut source)?);
    /// }
    /// assert_eq!(frame, [1, 2, 3, 4]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn frames(
        &self,
        offset_table: &[u32],
        layout: &FrameLayout,
    ) -> Result<Frames<'_, ByteRange>, FrameError> {
        let recorded = self.offset_table.length;
        let whole_entries = recorded.is_multiple_of(4);
        if !whole_entries || u64::try_from(offset_table.len()) != Ok(u64::from(recorded / 4)) {
            return Err(FrameError::BasicOffsetTableLength {
                recorded,
                entries: offset_table.len(),
            });
        }
        Frames::find(
            &self.fragments,
            |fragment| u64::from(fragment.length),
            offset_table,
            layout,
        )
    }

    /// Reads the first `N` bytes of each fragment from `source`, all of a shorter one, and returns
    /// the indexes of the fragments that `is_start` says yes to, ascending.
    ///
    /// Between two fragments this moves by the distance, which lets a buffered source keep what it
    /// has: many small fragments are read once, not a buffer for each. The ranges may be in any
    /// order and anywhere.
    pub(crate) fn find_starts<const N: usize>(
        &self,
        source: &mut (impl Read + Seek),
        is_start: impl Fn(&[u8]) -> bool,
    ) -> io::Result<Vec<usize>> {
        let mut buffer = [0; N];
        let mut starts = Vec::new();
        // Where the source is, once this has moved it.
        let mut position = None;
        for (index, fragment) in self.fragments.iter().enumerate() {
            let len = usize::try_from(fragment.length).map_or(N, |length| length.min(N));
            // `len` is at most `N`, so this is never the default.
            let start = buffer.get_mut(..len).unwrap_or_default();
            if !start.is_empty() {
                match position.and_then(|position| distance(position, fragment.offset)) {
                    Some(distance) => source.seek_relative(distance)?,
                    None => {
                        source.seek(SeekFrom::Start(fragment.offset))?;
                    }
                }
                source
                    .read_exact(start)
                    .map_err(|error| match error.kind() {
                        io::ErrorKind::UnexpectedEof => fragment.cut_short(),
                        _ => error,
                    })?;
                position = u64::try_from(len)
                    .ok()
                    .and_then(|len| fragment.offset.checked_add(len));
            }
            if is_start(start) {
                starts.push(index);
            }
        }
        Ok(starts)
    }

    /// Reads the offset table and every fragment from `source`: the value an eager read gives.
    ///
    /// # Errors
    /// Those of [`load_offset_table`](Self::load_offset_table) and [`ByteRange::read_from`].
    pub fn load(
        &self,
        source: &mut (impl Read + Seek),
    ) -> io::Result<EncapsulatedPixelData<'static>> {
        let offset_table = self.load_offset_table(source)?;
        let fragments = self
            .fragments
            .iter()
            .map(|fragment| fragment.read_from(source))
            .collect::<io::Result<Vec<_>>>()?;
        Ok(EncapsulatedPixelData::new(offset_table, fragments))
    }
}

/// How far `to` is from `from`, unless it is too far to say.
fn distance(from: u64, to: u64) -> Option<i64> {
    let distance = i64::try_from(from.abs_diff(to)).ok()?;
    Some(if to < from { -distance } else { distance })
}

#[cfg(test)]
mod tests {
    use super::{ByteRange, DeferredPixelData, DeferredValue};
    use crate::encoding::ByteOrder;
    use std::io::{self, Cursor, Read, Seek, SeekFrom};

    #[test]
    fn a_range_reads_exactly_its_bytes_or_fails() {
        // Covers: REQ-PARSE-0013
        let mut source = Cursor::new(vec![1, 2, 3, 4]);
        let read = |offset, length, source: &mut Cursor<Vec<u8>>| {
            ByteRange { offset, length }.read_from(source)
        };
        assert_eq!(read(1, 2, &mut source).unwrap(), [2, 3]);
        assert_eq!(read(3, 1, &mut source).unwrap(), [4]);
        assert_eq!(read(99, 0, &mut source).unwrap(), [0_u8; 0], "empty");
        assert_eq!(
            read(3, 2, &mut source).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            read(99, 1, &mut source).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn deferred_values_are_made_again_from_what_was_kept_of_them() {
        // Covers: REQ-PARSE-0013
        const RANGE: ByteRange = ByteRange {
            offset: 2,
            length: 4,
        };
        const VALUE: DeferredValue = DeferredValue::new(RANGE, ByteOrder::BigEndian);
        assert_eq!(
            (VALUE.range, VALUE.byte_order),
            (RANGE, ByteOrder::BigEndian)
        );

        let fragments = vec![
            ByteRange {
                offset: 6,
                length: 2,
            },
            ByteRange {
                offset: 0,
                length: 2,
            },
        ];
        let pixels = DeferredPixelData::new(RANGE, fragments.clone());
        assert_eq!(
            (pixels.offset_table, &pixels.fragments),
            (RANGE, &fragments)
        );
        let mut source = Cursor::new(vec![1, 2, 0, 0, 0, 0, 7, 8]);
        let loaded = pixels.load(&mut source).unwrap();
        assert_eq!(loaded.offset_table, [0]);
        assert_eq!(
            loaded.fragments,
            [vec![7, 8], vec![1, 2]],
            "in the order given"
        );
    }

    /// A source that holds a few bytes behind any length: what a hostile length meets.
    struct Short(Cursor<Vec<u8>>);

    impl Read for Short {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            // Filling a buffer of the announced length would show as a huge request.
            assert!(buf.len() <= 16 * 1024 * 1024, "asked for {}", buf.len());
            self.0.read(buf)
        }
    }

    impl Seek for Short {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.0.seek(pos)
        }
    }

    #[test]
    fn a_hostile_length_claims_no_memory_the_source_does_not_deliver() {
        // Covers: REQ-PARSE-0013, REQ-PARSE-0006
        let range = ByteRange {
            offset: 0,
            length: u32::MAX,
        };
        let error = range
            .read_from(&mut Short(Cursor::new(vec![0; 16])))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn an_offset_table_range_of_broken_length_is_refused() {
        // Covers: REQ-PARSE-0013
        let deferred = DeferredPixelData::new(
            ByteRange {
                offset: 0,
                length: 3,
            },
            vec![],
        );
        let error = deferred
            .load_offset_table(&mut Cursor::new(vec![0; 3]))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
