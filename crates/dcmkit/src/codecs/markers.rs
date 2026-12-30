//! The markers of a JPEG or JPEG-LS codestream and the segments they start (T.81 §B.1.1, which T.87
//! Annex C takes over). How markers are told from entropy-coded data differs, and is not here.

use crate::codecs::decode::count;

/// What is wrong with the markers and segments of a codestream, whichever codec reads it: each has the
/// same variants in an error of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SyntaxError {
    /// There is no marker SOI at the start.
    NoStart,
    /// There is something else where a marker should be.
    NoMarker { offset: u64 },
    /// A marker is where it cannot be.
    UnexpectedMarker { marker: u8, offset: u64 },
    /// A segment does not have the length its content takes.
    SegmentLength { marker: u8, offset: u64 },
    /// A parameter has a value it cannot have.
    InvalidParameter {
        parameter: &'static str,
        value: u16,
        offset: u64,
    },
    /// The restart markers are not in sequence.
    RestartOrder {
        expected: u8,
        found: u8,
        offset: u64,
    },
}

/// The second bytes of the markers (T.81 Table B.1, T.87 §C.1.1).
pub(super) mod marker {
    pub(in crate::codecs) const TEM: u8 = 0x01;
    /// Baseline DCT.
    pub(in crate::codecs) const SOF0: u8 = 0xC0;
    /// Extended sequential DCT, Huffman coding.
    pub(in crate::codecs) const SOF1: u8 = 0xC1;
    /// Lossless (sequential), Huffman coding.
    pub(in crate::codecs) const SOF3: u8 = 0xC3;
    pub(in crate::codecs) const DHT: u8 = 0xC4;
    /// Arithmetic coding.
    pub(in crate::codecs) const DAC: u8 = 0xCC;
    pub(in crate::codecs) const RST0: u8 = 0xD0;
    pub(in crate::codecs) const RST7: u8 = 0xD7;
    pub(in crate::codecs) const SOI: u8 = 0xD8;
    pub(in crate::codecs) const EOI: u8 = 0xD9;
    pub(in crate::codecs) const SOS: u8 = 0xDA;
    pub(in crate::codecs) const DQT: u8 = 0xDB;
    pub(in crate::codecs) const DNL: u8 = 0xDC;
    pub(in crate::codecs) const DRI: u8 = 0xDD;
    pub(in crate::codecs) const APP0: u8 = 0xE0;
    pub(in crate::codecs) const APP1: u8 = 0xE1;
    pub(in crate::codecs) const APP2: u8 = 0xE2;
    pub(in crate::codecs) const APP8: u8 = 0xE8;
    pub(in crate::codecs) const APP14: u8 = 0xEE;
    pub(in crate::codecs) const APP15: u8 = 0xEF;
    pub(in crate::codecs) const COM: u8 = 0xFE;
    /// The frame header of JPEG-LS (SOF55).
    pub(in crate::codecs) const SOF55: u8 = 0xF7;
    /// Preset parameters of JPEG-LS.
    pub(in crate::codecs) const LSE: u8 = 0xF8;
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
    pub(super) fn unexpected(self) -> SyntaxError {
        SyntaxError::UnexpectedMarker {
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
    pub(super) fn start(codestream: &'c [u8]) -> Result<Self, SyntaxError> {
        let mut segments = Self { codestream, at: 0 };
        match segments.marker() {
            Ok(Some(marker)) if marker.code == marker::SOI => Ok(segments),
            _ => Err(SyntaxError::NoStart),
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
    pub(super) fn marker(&mut self) -> Result<Option<Marker>, SyntaxError> {
        let rest = self.codestream.get(self.at..).unwrap_or_default();
        let fill = rest.iter().take_while(|byte| **byte == 0xFF).count();
        let Some(&code) = rest.get(fill) else {
            self.at = self.codestream.len();
            return Ok(None);
        };
        if fill == 0 || code == 0 {
            return Err(SyntaxError::NoMarker {
                offset: count(self.at),
            });
        }
        let at = self.at + fill - 1;
        self.at = at + 2;
        Ok(Some(Marker { code, at }))
    }

    /// The parameters of the segment that `marker`, the one just read, starts; `None` if the
    /// codestream ends before they do.
    pub(super) fn segment(
        &mut self,
        marker: Marker,
    ) -> Result<Option<Parameters<'c>>, SyntaxError> {
        let rest = self.codestream.get(self.at..).unwrap_or_default();
        let Some((length, rest)) = rest.split_first_chunk() else {
            return Ok(None);
        };
        let wrong = SyntaxError::SegmentLength {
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
    pub(super) fn restart(&mut self, number: u8) -> Result<bool, SyntaxError> {
        let before = self.at;
        match self.marker()? {
            Some(marker) if marker.restart() == Some(number) => Ok(true),
            Some(marker) if let Some(found) = marker.restart() => Err(SyntaxError::RestartOrder {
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

    /// Skips the restart intervals that follow the last one of a scan, and returns their bytes. Where
    /// the marker after an interval is, `next_marker` finds in the codestream from a byte on.
    pub(super) fn skip_intervals(&mut self, next_marker: impl Fn(&[u8], usize) -> usize) -> usize {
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

    fn wrong_length(&self) -> SyntaxError {
        SyntaxError::SegmentLength {
            marker: self.marker.code,
            offset: count(self.marker.at),
        }
    }

    /// The next `len` bytes.
    pub(super) fn bytes(&mut self, len: usize) -> Result<&'c [u8], SyntaxError> {
        let (bytes, rest) = self
            .rest
            .split_at_checked(len)
            .ok_or_else(|| self.wrong_length())?;
        self.rest = rest;
        self.at += len;
        Ok(bytes)
    }

    /// The next `N` bytes.
    pub(super) fn array<const N: usize>(&mut self) -> Result<[u8; N], SyntaxError> {
        let bytes = self.bytes(N)?;
        bytes.try_into().map_err(|_| self.wrong_length())
    }

    /// The next byte, which is the parameter `name` and in `allowed`.
    pub(super) fn byte(
        &mut self,
        name: &'static str,
        allowed: std::ops::RangeInclusive<u8>,
    ) -> Result<u8, SyntaxError> {
        let at = self.at;
        let [value] = self.array()?;
        check(name, value, &allowed, at)
    }

    /// The next two parameters, of 4 bits each, the second of which is `name` and in `allowed`.
    pub(super) fn nibbles(
        &mut self,
        name: &'static str,
        allowed: std::ops::RangeInclusive<u8>,
    ) -> Result<(u8, u8), SyntaxError> {
        let at = self.at;
        let [both] = self.array()?;
        Ok((both >> 4, check(name, both & 0xF, &allowed, at)?))
    }

    /// The next two bytes, which are one number.
    pub(super) fn number(&mut self) -> Result<u16, SyntaxError> {
        self.array().map(u16::from_be_bytes)
    }

    /// Checks that there are no more.
    pub(super) fn end(self) -> Result<(), SyntaxError> {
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
) -> Result<u8, SyntaxError> {
    if allowed.contains(&value) {
        return Ok(value);
    }
    Err(SyntaxError::InvalidParameter {
        parameter,
        value: value.into(),
        offset: count(at),
    })
}

/// Whether one of the bytes of `word` is `FF`, with which a marker starts.
#[inline]
pub(super) fn has_ff(word: u64) -> bool {
    const ONES: u64 = 0x0101_0101_0101_0101;
    // The usual test for a byte that is 0: only that one borrows and had its top bit clear.
    let zero = !word;
    zero.wrapping_sub(ONES) & !zero & (ONES << 7) != 0
}

#[cfg(test)]
mod tests {
    use super::has_ff;

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_byte_ff_is_found_wherever_it_is() {
        for at in 0..8 {
            for other in [0x00, 0x01, 0x7F, 0x80, 0xFE] {
                let mut bytes = [other; 8];
                assert!(!has_ff(u64::from_be_bytes(bytes)));
                bytes[at] = 0xFF;
                assert!(has_ff(u64::from_be_bytes(bytes)));
            }
        }
    }
}
