//! The markers of a JPEG codestream and the segments they start (T.81 §B.1.1).

use crate::codecs::JpegError;
use crate::codecs::decode::count;
use crate::codecs::jpeg::bits::next_marker;

/// The second bytes of the markers (T.81 Table B.1).
pub(super) mod marker {
    pub(in crate::codecs::jpeg) const TEM: u8 = 0x01;
    /// Baseline DCT.
    pub(in crate::codecs::jpeg) const SOF0: u8 = 0xC0;
    /// Extended sequential DCT, Huffman coding.
    pub(in crate::codecs::jpeg) const SOF1: u8 = 0xC1;
    /// Lossless (sequential), Huffman coding.
    pub(in crate::codecs::jpeg) const SOF3: u8 = 0xC3;
    pub(in crate::codecs::jpeg) const DHT: u8 = 0xC4;
    pub(in crate::codecs::jpeg) const RST0: u8 = 0xD0;
    pub(in crate::codecs::jpeg) const RST7: u8 = 0xD7;
    pub(in crate::codecs::jpeg) const SOI: u8 = 0xD8;
    pub(in crate::codecs::jpeg) const EOI: u8 = 0xD9;
    pub(in crate::codecs::jpeg) const SOS: u8 = 0xDA;
    pub(in crate::codecs::jpeg) const DQT: u8 = 0xDB;
    pub(in crate::codecs::jpeg) const DNL: u8 = 0xDC;
    pub(in crate::codecs::jpeg) const DRI: u8 = 0xDD;
    pub(in crate::codecs::jpeg) const APP0: u8 = 0xE0;
    pub(in crate::codecs::jpeg) const APP1: u8 = 0xE1;
    pub(in crate::codecs::jpeg) const APP2: u8 = 0xE2;
    pub(in crate::codecs::jpeg) const APP14: u8 = 0xEE;
    pub(in crate::codecs::jpeg) const APP15: u8 = 0xEF;
    pub(in crate::codecs::jpeg) const COM: u8 = 0xFE;
}

/// A marker, by its second byte, and where its first one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Marker {
    pub(super) code: u8,
    pub(super) at: usize,
}

impl Marker {
    /// The number of a restart marker, `None` for any other.
    pub(super) fn restart(self) -> Option<u8> {
        (marker::RST0..=marker::RST7)
            .contains(&self.code)
            .then(|| self.code - marker::RST0)
    }

    /// The error for this marker where it cannot be.
    pub(super) fn unexpected(self) -> JpegError {
        JpegError::UnexpectedMarker {
            marker: self.code,
            offset: count(self.at),
        }
    }
}

/// A codestream, read marker by marker.
#[derive(Debug, Clone)]
pub(super) struct Segments<'c> {
    codestream: &'c [u8],
    /// The bytes read, at most all.
    at: usize,
}

impl<'c> Segments<'c> {
    /// The codestream after its marker SOI.
    pub(super) fn start(codestream: &'c [u8]) -> Result<Self, JpegError> {
        let mut segments = Self { codestream, at: 0 };
        match segments.marker() {
            Ok(Some(marker)) if marker.code == marker::SOI => Ok(segments),
            _ => Err(JpegError::NoStart),
        }
    }

    pub(super) fn codestream(&self) -> &'c [u8] {
        self.codestream
    }

    /// The bytes read so far.
    pub(super) fn at(&self) -> usize {
        self.at
    }

    /// Goes to the byte `at`, which is there, or the end.
    pub(super) fn go_to(&mut self, at: usize) {
        self.at = at;
    }

    /// The next marker, which any number of bytes `FF` can precede (T.81 §B.1.1.2); `None` if the
    /// codestream ends before it does.
    pub(super) fn marker(&mut self) -> Result<Option<Marker>, JpegError> {
        let rest = self.codestream.get(self.at..).unwrap_or_default();
        let fill = rest.iter().take_while(|byte| **byte == 0xFF).count();
        let Some(&code) = rest.get(fill) else {
            self.at = self.codestream.len();
            return Ok(None);
        };
        if fill == 0 || code == 0 {
            return Err(JpegError::NoMarker {
                offset: count(self.at),
            });
        }
        let at = self.at + fill - 1;
        self.at = at + 2;
        Ok(Some(Marker { code, at }))
    }

    /// The parameters of the segment that `marker`, the one just read, starts; `None` if the
    /// codestream ends before they do.
    pub(super) fn segment(&mut self, marker: Marker) -> Result<Option<Parameters<'c>>, JpegError> {
        let rest = self.codestream.get(self.at..).unwrap_or_default();
        let Some((length, rest)) = rest.split_first_chunk() else {
            return Ok(None);
        };
        let wrong = JpegError::SegmentLength {
            marker: marker.code,
            offset: count(marker.at),
        };
        // The length counts its own two bytes.
        let len = usize::from(u16::from_be_bytes(*length))
            .checked_sub(2)
            .ok_or(wrong)?;
        let Some(rest) = rest.get(..len) else {
            return Ok(None);
        };
        let at = self.at + 2;
        self.at = at + len;
        Ok(Some(Parameters { marker, rest, at }))
    }
}

impl Segments<'_> {
    /// Reads the restart marker with this `number`, `false` if there is something else that ends the
    /// scan.
    pub(super) fn restart(&mut self, number: u8) -> Result<bool, JpegError> {
        let before = self.at;
        match self.marker()? {
            Some(marker) if marker.restart() == Some(number) => Ok(true),
            Some(marker) if let Some(found) = marker.restart() => Err(JpegError::RestartOrder {
                expected: number,
                found,
                offset: count(marker.at),
            }),
            _ => {
                self.at = before;
                Ok(false)
            }
        }
    }

    /// Skips the restart intervals that follow the last one of a scan, and returns their bytes.
    pub(super) fn skip_intervals(&mut self) -> usize {
        let start = self.at;
        loop {
            let end = self.at;
            match self.marker() {
                Ok(Some(marker)) if marker.restart().is_some() => {
                    self.at = next_marker(self.codestream, self.at);
                }
                _ => {
                    self.at = end;
                    return end - start;
                }
            }
        }
    }
}

/// What is left of the parameters of a segment.
#[derive(Debug)]
pub(super) struct Parameters<'c> {
    marker: Marker,
    rest: &'c [u8],
    /// Where `rest` is in the codestream.
    at: usize,
}

impl<'c> Parameters<'c> {
    /// Where the next one is in the codestream.
    pub(super) fn at(&self) -> usize {
        self.at
    }

    /// What is left of them.
    pub(super) fn rest(&self) -> &'c [u8] {
        self.rest
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    fn wrong_length(&self) -> JpegError {
        JpegError::SegmentLength {
            marker: self.marker.code,
            offset: count(self.marker.at),
        }
    }

    /// The next `len` bytes.
    pub(super) fn bytes(&mut self, len: usize) -> Result<&'c [u8], JpegError> {
        let (bytes, rest) = self
            .rest
            .split_at_checked(len)
            .ok_or_else(|| self.wrong_length())?;
        self.rest = rest;
        self.at += len;
        Ok(bytes)
    }

    /// The next `N` bytes.
    pub(super) fn array<const N: usize>(&mut self) -> Result<[u8; N], JpegError> {
        let bytes = self.bytes(N)?;
        bytes.try_into().map_err(|_| self.wrong_length())
    }

    /// The next byte, which is the parameter `name` and in `allowed`.
    pub(super) fn byte(
        &mut self,
        name: &'static str,
        allowed: std::ops::RangeInclusive<u8>,
    ) -> Result<u8, JpegError> {
        let at = self.at;
        let [value] = self.array()?;
        check(name, value, &allowed, at)
    }

    /// The next two parameters, of 4 bits each, the second of which is `name` and in `allowed`.
    pub(super) fn nibbles(
        &mut self,
        name: &'static str,
        allowed: std::ops::RangeInclusive<u8>,
    ) -> Result<(u8, u8), JpegError> {
        let at = self.at;
        let [both] = self.array()?;
        Ok((both >> 4, check(name, both & 0xF, &allowed, at)?))
    }

    /// The next two bytes, which are one number.
    pub(super) fn number(&mut self) -> Result<u16, JpegError> {
        self.array().map(u16::from_be_bytes)
    }

    /// Checks that there are no more.
    pub(super) fn end(self) -> Result<(), JpegError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(self.wrong_length())
        }
    }
}

/// `value` if it is one that `parameter`, at byte `at`, can have.
pub(super) fn check(
    parameter: &'static str,
    value: u8,
    allowed: &std::ops::RangeInclusive<u8>,
    at: usize,
) -> Result<u8, JpegError> {
    if allowed.contains(&value) {
        return Ok(value);
    }
    Err(JpegError::InvalidParameter {
        parameter,
        value: value.into(),
        offset: count(at),
    })
}
