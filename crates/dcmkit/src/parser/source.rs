//! Where the token state machine and the file readers get their bytes: a slice, which lends them,
//! or a seekable reader, which reads what it is asked for and seeks past the rest.
//!
//! Both answer the same questions in the same way, so that a read gives the same result, the same
//! errors and the same offsets from either. Lengths are checked against [`Source::remaining`]
//! before they are acted on, by the callers.

use std::borrow::Cow;
use std::io::{self, Read, Seek, SeekFrom};

use crate::encoding::{ByteReader, DecodeError};

use crate::parser::token;

/// The longest header: tag, VR, two reserved bytes and a 4-byte length (PS3.5 §7.1.2).
const LONG_HEADER_LEN: usize = 12;
/// The length of every other header: tag and a 4-byte length, or tag, VR and a 2-byte length.
const SHORT_HEADER_LEN: usize = 8;
/// The most bytes reserved before a reader has delivered any.
const INITIAL_CAPACITY_CAP: u64 = 64 * 1024;

/// Why a source could not deliver what it was asked for.
#[derive(Debug)]
pub(in crate::parser) enum SourceError {
    /// The bytes it holds do not decode as asked.
    Decode(DecodeError),
    /// Reading or seeking failed.
    Io(io::Error),
}

/// A byte stream with a position, whose values live as long as `'a`.
///
/// Positions count from the start of the stream.
pub(in crate::parser) trait Source<'a> {
    /// What reads on from this source's position: see [`cursor`](Self::cursor).
    type Cursor<'s>: Source<'a>
    where
        Self: 's;

    /// Something to read on with from the position, as cheap to read through as this source is:
    /// a slice's own copy, a reader's reference. The position of this source is left unknown, so
    /// a caller that goes on with it moves it first.
    fn cursor(&mut self) -> Self::Cursor<'_>;

    /// The position of the next byte to be read.
    fn position(&self) -> u64;

    /// The position just past the last byte.
    fn end(&self) -> u64;

    /// The number of bytes from the position to the end.
    fn remaining(&self) -> u64 {
        self.end().saturating_sub(self.position())
    }

    /// Decodes a header at the position with `decode`, and advances past it.
    fn read_header<T>(
        &mut self,
        decode: impl Fn(&mut ByteReader<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, SourceError>;

    /// Reads `len` bytes at the position, which the caller has checked are there, and advances
    /// past them.
    fn read_value(&mut self, len: u32) -> Result<Cow<'a, [u8]>, SourceError>;

    /// Advances past `len` bytes, which the caller has checked are there, without reading them.
    fn skip(&mut self, len: u32) -> Result<(), SourceError>;

    /// Moves the position to `position`, at most the end.
    fn seek_to(&mut self, position: u64) -> io::Result<()>;

    /// Fills `buf` from the bytes at `offset`, leaving the position where it is. `false`, with
    /// nothing read, if fewer bytes than that are there.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<bool>;

    /// Reads the bytes from `start` for `len` bytes, which the caller has checked are there, and
    /// moves the position past them.
    fn read_range(&mut self, start: u64, len: u64) -> io::Result<Cow<'a, [u8]>>;
}

impl<'a, S: Source<'a>> Source<'a> for &mut S {
    type Cursor<'s>
        = S::Cursor<'s>
    where
        Self: 's;

    fn cursor(&mut self) -> Self::Cursor<'_> {
        (**self).cursor()
    }

    #[inline]
    fn position(&self) -> u64 {
        (**self).position()
    }

    #[inline]
    fn end(&self) -> u64 {
        (**self).end()
    }

    #[inline]
    fn remaining(&self) -> u64 {
        (**self).remaining()
    }

    #[inline]
    fn read_header<T>(
        &mut self,
        decode: impl Fn(&mut ByteReader<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, SourceError> {
        (**self).read_header(decode)
    }

    #[inline]
    fn read_value(&mut self, len: u32) -> Result<Cow<'a, [u8]>, SourceError> {
        (**self).read_value(len)
    }

    #[inline]
    fn skip(&mut self, len: u32) -> Result<(), SourceError> {
        (**self).skip(len)
    }

    fn seek_to(&mut self, position: u64) -> io::Result<()> {
        (**self).seek_to(position)
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<bool> {
        (**self).read_at(offset, buf)
    }

    fn read_range(&mut self, start: u64, len: u64) -> io::Result<Cow<'a, [u8]>> {
        (**self).read_range(start, len)
    }
}

/// A slice, whose values are lent out without copying them. It never fails with an I/O error.
#[derive(Debug, Clone)]
pub(in crate::parser) struct SliceSource<'a> {
    bytes: &'a [u8],
    reader: ByteReader<'a>,
}

impl<'a> SliceSource<'a> {
    pub(in crate::parser) const fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            reader: ByteReader::new(bytes),
        }
    }

    /// The number of bytes not yet read.
    pub(in crate::parser) const fn remaining_len(&self) -> usize {
        self.reader.remaining()
    }

    /// Borrows `len` bytes at the position and advances past them.
    #[inline]
    pub(in crate::parser) fn read_bytes(&mut self, len: u32) -> Result<&'a [u8], DecodeError> {
        let len = usize::try_from(len).map_err(|_| DecodeError::UnexpectedEof)?;
        self.reader.read_bytes(len)
    }
}

impl<'a> Source<'a> for SliceSource<'a> {
    type Cursor<'s>
        = Self
    where
        Self: 's;

    fn cursor(&mut self) -> Self {
        self.clone()
    }

    #[inline]
    fn position(&self) -> u64 {
        token::stream_offset(self.reader.position())
    }

    #[inline]
    fn end(&self) -> u64 {
        token::stream_offset(self.bytes.len())
    }

    #[inline]
    fn remaining(&self) -> u64 {
        token::stream_offset(self.reader.remaining())
    }

    #[inline]
    fn read_header<T>(
        &mut self,
        decode: impl Fn(&mut ByteReader<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, SourceError> {
        decode(&mut self.reader).map_err(SourceError::Decode)
    }

    #[inline]
    fn read_value(&mut self, len: u32) -> Result<Cow<'a, [u8]>, SourceError> {
        self.read_bytes(len)
            .map(Cow::Borrowed)
            .map_err(SourceError::Decode)
    }

    #[inline]
    fn skip(&mut self, len: u32) -> Result<(), SourceError> {
        self.read_bytes(len).map(drop).map_err(SourceError::Decode)
    }

    fn seek_to(&mut self, position: u64) -> io::Result<()> {
        let eof = |_| io::Error::from(io::ErrorKind::UnexpectedEof);
        let position = usize::try_from(position).map_err(|_| eof(DecodeError::UnexpectedEof))?;
        // A reader starts at its slice's start, so one over the whole slice is moved up to here.
        let mut reader = ByteReader::new(self.bytes);
        reader.read_bytes(position).map_err(eof)?;
        self.reader = reader;
        Ok(())
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<bool> {
        let bytes = usize::try_from(offset)
            .ok()
            .and_then(|offset| self.bytes.get(offset..offset.checked_add(buf.len())?));
        if let Some(bytes) = bytes {
            buf.copy_from_slice(bytes);
        }
        Ok(bytes.is_some())
    }

    fn read_range(&mut self, start: u64, len: u64) -> io::Result<Cow<'a, [u8]>> {
        let eof = || io::Error::from(io::ErrorKind::UnexpectedEof);
        self.seek_to(start)?;
        let len = usize::try_from(len).map_err(|_| eof())?;
        self.reader
            .read_bytes(len)
            .map(Cow::Borrowed)
            .map_err(|_| eof())
    }
}

/// A seekable reader: its size is taken once, when reading starts, and its bytes are read as they
/// are asked for, a header with one small read, a skip with a relative seek. Buffering is the
/// caller's choice: a `BufReader` keeps its buffer across a skip inside it, and discards it on a
/// longer one.
#[derive(Debug)]
pub(in crate::parser) struct SeekSource<'r, R> {
    reader: &'r mut R,
    /// The position reading is at, unless `desynced`.
    position: u64,
    end: u64,
    /// Whether a read or seek failed since the reader was last known to be at `position`: it may
    /// have consumed part of what it was asked for, so the next operation seeks absolutely.
    desynced: bool,
}

impl<'r, R: Read + Seek> SeekSource<'r, R> {
    /// The source `reader` is, rewound to its start. Offsets are absolute positions in it.
    pub(in crate::parser) fn new(reader: &'r mut R) -> io::Result<Self> {
        let end = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;
        Ok(Self {
            reader,
            position: 0,
            end,
            desynced: false,
        })
    }

    /// Puts the reader back at `position` if a failure left it anywhere else.
    fn resync(&mut self) -> io::Result<()> {
        if self.desynced {
            self.reader.seek(SeekFrom::Start(self.position))?;
            self.desynced = false;
        }
        Ok(())
    }

    /// Fills `buf`, however few bytes each read delivers, and advances past them. The caller has
    /// checked they are there, so a reader that ends before they are has changed since: an
    /// [`io::ErrorKind::UnexpectedEof`], not the end of the input.
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.resync()?;
        self.reader
            .read_exact(buf)
            .inspect_err(|_| self.desynced = true)?;
        self.position += token::stream_offset(buf.len());
        Ok(())
    }

    /// Moves by `distance`, keeping a caller's `BufReader` buffer where it can.
    fn seek_by(&mut self, distance: i64) -> io::Result<()> {
        self.resync()?;
        self.reader
            .seek_relative(distance)
            .inspect_err(|_| self.desynced = true)?;
        self.position = self.position.saturating_add_signed(distance);
        Ok(())
    }
}

impl<'a, R: Read + Seek> Source<'a> for SeekSource<'_, R> {
    type Cursor<'s>
        = &'s mut Self
    where
        Self: 's;

    fn cursor(&mut self) -> &mut Self {
        self
    }

    fn position(&self) -> u64 {
        self.position
    }

    fn end(&self) -> u64 {
        self.end
    }

    fn read_header<T>(
        &mut self,
        decode: impl Fn(&mut ByteReader<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, SourceError> {
        // What every header needs, or all there is. Only a long-form header needs more, which
        // shows as decoding running out of these.
        let mut buf = [0; LONG_HEADER_LEN];
        let mut filled = bounded(self.remaining(), SHORT_HEADER_LEN);
        self.fill(buf.get_mut(..filled).unwrap_or_default())
            .map_err(SourceError::Io)?;
        let mut reader = ByteReader::new(buf.get(..filled).unwrap_or_default());
        let mut decoded = decode(&mut reader);
        if matches!(decoded, Err(DecodeError::UnexpectedEof)) && self.remaining() > 0 {
            let more = bounded(self.remaining(), LONG_HEADER_LEN - filled);
            self.fill(buf.get_mut(filled..filled + more).unwrap_or_default())
                .map_err(SourceError::Io)?;
            filled += more;
            reader = ByteReader::new(buf.get(..filled).unwrap_or_default());
            decoded = decode(&mut reader);
        }
        let value = decoded.map_err(SourceError::Decode)?;
        // A header that took fewer bytes than were read leaves the rest for what follows.
        if reader.remaining() > 0 {
            let back = i64::try_from(reader.remaining()).unwrap_or_default();
            self.seek_by(-back).map_err(SourceError::Io)?;
        }
        Ok(value)
    }

    fn read_value(&mut self, len: u32) -> Result<Cow<'a, [u8]>, SourceError> {
        read_owned(self, u64::from(len))
            .map(Cow::Owned)
            .map_err(SourceError::Io)
    }

    fn skip(&mut self, len: u32) -> Result<(), SourceError> {
        self.seek_by(i64::from(len)).map_err(SourceError::Io)
    }

    fn seek_to(&mut self, position: u64) -> io::Result<()> {
        if !self.desynced {
            if position == self.position {
                return Ok(());
            }
            if let Some(distance) = position.checked_signed_diff(self.position) {
                return self.seek_by(distance);
            }
        }
        self.reader.seek(SeekFrom::Start(position))?;
        self.position = position;
        self.desynced = false;
        Ok(())
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<bool> {
        let len = token::stream_offset(buf.len());
        if offset.checked_add(len).is_none_or(|end| end > self.end) {
            return Ok(false);
        }
        let position = self.position;
        let read = self
            .seek_to(offset)
            .and_then(|()| self.fill(buf))
            .and_then(|()| self.seek_to(position));
        if read.is_err() {
            // The position stays what it was, as it does for a read that succeeds.
            self.position = position;
            self.desynced = true;
        }
        read.map(|()| true)
    }

    fn read_range(&mut self, start: u64, len: u64) -> io::Result<Cow<'a, [u8]>> {
        self.seek_to(start)?;
        read_owned(self, len).map(Cow::Owned)
    }
}

/// `count`, or as much of it as `remaining` holds.
fn bounded(remaining: u64, count: usize) -> usize {
    usize::try_from(remaining).map_or(count, |remaining| remaining.min(count))
}

/// Reads `len` bytes at the position of `source` into a buffer that grows with what the reader
/// delivers.
fn read_owned<R: Read + Seek>(source: &mut SeekSource<'_, R>, len: u64) -> io::Result<Vec<u8>> {
    source.resync()?;
    let capacity = usize::try_from(len.min(INITIAL_CAPACITY_CAP)).unwrap_or_default();
    let mut bytes = Vec::with_capacity(capacity);
    let read = (&mut *source.reader)
        .take(len)
        .read_to_end(&mut bytes)
        .inspect_err(|_| source.desynced = true)?;
    if token::stream_offset(read) < len {
        source.desynced = true;
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    source.position += len;
    Ok(bytes)
}
