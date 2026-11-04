//! Where the token state machine and the file readers get their bytes: a slice, which lends them.

use std::borrow::Cow;
use std::io;

use dicom_encoding::{ByteReader, DecodeError};

use crate::token;

/// Why a source could not deliver what it was asked for.
#[derive(Debug)]
pub(crate) enum SourceError {
    /// The bytes it holds do not decode as asked.
    Decode(DecodeError),
    /// Reading or seeking failed.
    Io(io::Error),
}

/// A byte stream with a position, whose values live as long as `'a`.
///
/// Positions count from the start of the stream.
pub(crate) trait Source<'a> {
    /// What reads on from this source's position: see [`cursor`](Self::cursor).
    type Cursor<'s>: Source<'a>
    where
        Self: 's;

    /// Something to read on with from the position, as cheap to read through as this source is:
    /// a slice's own copy. The position of this source is left unknown, so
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
pub(crate) struct SliceSource<'a> {
    bytes: &'a [u8],
    reader: ByteReader<'a>,
}

impl<'a> SliceSource<'a> {
    pub(crate) const fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            reader: ByteReader::new(bytes),
        }
    }

    /// The number of bytes not yet read.
    pub(crate) const fn remaining_len(&self) -> usize {
        self.reader.remaining()
    }

    /// Borrows `len` bytes at the position and advances past them.
    #[inline]
    pub(crate) fn read_bytes(&mut self, len: u32) -> Result<&'a [u8], DecodeError> {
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
