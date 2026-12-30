//! The color transforms of an encoder by Hewlett-Packard. Neither T.87 nor PS3.5 §8.2.3 has them: the
//! codestream names one in an application data segment, and the samples are without meaning unless it
//! is undone.

use crate::codecs::JpegLsError;
use crate::codecs::decode::count;
use crate::codecs::markers::Marker;

/// The color transform that a codestream says its components are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ColorTransform {
    /// Its number, if the segment has the form that is known.
    number: Option<u8>,
    /// Where the marker is.
    at: usize,
}

/// A transform that can be undone: of three samples of a pixel, modulo the numbers they can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Inverse {
    First,
    Second,
    Third,
}

impl ColorTransform {
    /// That of the segment APP8 of `marker`, if its parameters are those of one: `mrfx`, and a byte.
    pub(super) fn read(marker: Marker, parameters: &[u8]) -> Option<Self> {
        let number = parameters.strip_prefix(b"mrfx")?;
        Some(Self {
            number: match number {
                [number] => Some(*number),
                _ => None,
            },
            at: marker.at,
        })
    }

    /// How to undo it, `None` if it changes nothing. An error if it is not known, or `applies` is not
    /// so for the image.
    pub(super) fn inverse(&self, applies: bool) -> Result<Option<Inverse>, JpegLsError> {
        match self.number {
            Some(0) => Ok(None),
            Some(1) if applies => Ok(Some(Inverse::First)),
            Some(2) if applies => Ok(Some(Inverse::Second)),
            Some(3) if applies => Ok(Some(Inverse::Third)),
            _ => Err(JpegLsError::ColorTransform {
                offset: count(self.at),
            }),
        }
    }

    /// Checks that it says nothing new after a scan whose samples had `undone` undone: it is that one,
    /// or changes nothing. An error if not, as the samples are decoded without it.
    pub(super) fn check_after(&self, undone: Option<Inverse>) -> Result<(), JpegLsError> {
        let same = undone.is_some_and(|undone| self.number == Some(undone.number()));
        self.inverse(same).map(drop)
    }
}

impl Inverse {
    pub(super) fn number(self) -> u8 {
        match self {
            Self::First => 1,
            Self::Second => 2,
            Self::Third => 3,
        }
    }

    /// Undoes it for the `pixels`, of three samples of `precision` bits each in cells of `cell` bytes,
    /// little-endian: 8 bits in one or more, or 16 in two or more.
    pub(super) fn undo(self, pixels: &mut [u8], cell: usize, precision: u8) {
        let half = 1 << (precision - 1);
        if cell == 1 {
            for pixel in pixels.as_chunks_mut::<3>().0 {
                let samples = self.apply(pixel.map(i32::from), half);
                *pixel = samples.map(|sample| sample.to_le_bytes()[0]);
            }
            return;
        }
        for pixel in pixels.chunks_exact_mut(3 * cell) {
            let mut of = [0; 3];
            for (sample, bytes) in of.iter_mut().zip(pixel.chunks_exact(cell)) {
                *sample = i32::from(u16::from_le_bytes([bytes[0], bytes[1]]));
            }
            let samples = self.apply(of, half);
            for (sample, bytes) in samples.into_iter().zip(pixel.chunks_exact_mut(cell)) {
                bytes[..2].copy_from_slice(&sample.to_le_bytes()[..2]);
            }
        }
    }

    /// Red, green and blue of the samples `a`, `b` and `c`, modulo twice `half`, which is half as many
    /// as the numbers a sample can be.
    #[inline]
    fn apply(self, [a, b, c]: [i32; 3], half: i32) -> [i32; 3] {
        let all = 2 * half - 1;
        match self {
            Self::First => [(a + b - half) & all, b, (c + b - half) & all],
            Self::Second => {
                let red = (a + b - half) & all;
                [red, b, (c + ((red + b) >> 1) - half) & all]
            }
            Self::Third => {
                let green = (a - ((b + c) >> 2) + half / 2) & all;
                [(c + green - half) & all, green, (b + green - half) & all]
            }
        }
    }
}
