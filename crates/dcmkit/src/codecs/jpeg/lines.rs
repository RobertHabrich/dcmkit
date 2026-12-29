//! The components of a frame to encode, some lines of the image at a time (T.81 §A.1.1, §A.2.4).

use crate::codecs::{FrameSamples, PixelDescription, PlanarConfiguration};

/// How the samples of a frame are stored, and what a component is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stored {
    /// One sample for each pixel.
    Single,
    /// Three samples of a pixel after each other.
    ByPixel,
    /// All first samples, all second, and all third ones.
    ByPlane,
    /// Two Y of two pixels, and the CB and the CR they share (PS3.3 §C.7.6.3.1.2).
    Shared,
}

/// A frame of samples of 8 bits.
pub(super) struct Lines<'f> {
    samples: FrameSamples<'f>,
    stored: Stored,
    rows: usize,
    columns: usize,
    /// What a pixel is made before it is encoded, if anything.
    convert: Option<fn([u8; 3]) -> [u8; 3]>,
    /// The samples of a line as they are stored.
    line: Vec<u8>,
}

/// Some lines of every component, each with a sample for every pixel, and the last pixel of a line
/// and the last line of the image repeated beyond the image.
pub(super) struct Strip {
    /// The lines of the first component, then those of the next.
    samples: Vec<u8>,
    /// The samples of a line, and the lines.
    width: usize,
    height: usize,
}

impl<'f> Lines<'f> {
    /// The frame `samples`, which are of 8 bits and unsigned, as `description` says. `shared` is
    /// whether two pixels share their chrominance samples in it.
    pub(super) fn new(
        samples: FrameSamples<'f>,
        description: &PixelDescription,
        shared: bool,
        convert: Option<fn([u8; 3]) -> [u8; 3]>,
    ) -> Self {
        let stored = match description.planar_configuration() {
            None => Stored::Single,
            Some(_) if shared => Stored::Shared,
            Some(PlanarConfiguration::ColorByPixel) => Stored::ByPixel,
            Some(PlanarConfiguration::ColorByPlane) => Stored::ByPlane,
        };
        let columns = usize::from(description.columns());
        let in_line = match stored {
            Stored::Single | Stored::ByPlane => 0,
            Stored::ByPixel => 3 * columns,
            Stored::Shared => 2 * columns,
        };
        Self {
            samples,
            stored,
            rows: description.rows().into(),
            columns,
            convert,
            line: vec![0; in_line],
        }
    }

    /// The lines of the image from number `first` on, which is one, as many as `strip` has.
    pub(super) fn read(&mut self, first: usize, strip: &mut Strip) {
        let (width, height) = (strip.width, strip.height);
        for at in 0..height {
            let row = first + at;
            if row >= self.rows {
                // There is a line before it, as the first one is in the image.
                for plane in strip.samples.chunks_exact_mut(width * height) {
                    plane.copy_within((at - 1) * width..at * width, at * width);
                }
                continue;
            }
            let mut planes = strip.samples.chunks_exact_mut(width * height);
            let mut line = || {
                let plane = planes.next().unwrap_or_default();
                plane.get_mut(at * width..).unwrap_or_default()
            };
            if self.stored == Stored::Single {
                let line = line();
                self.samples
                    .read_stored(row * self.columns, &mut line[..self.columns]);
                repeat_last(line, self.columns, width);
                continue;
            }
            let mut lines = [line(), line(), line()];
            self.read_color(row, &mut lines);
            for line in lines {
                repeat_last(line, self.columns, width);
            }
        }
    }

    /// The three samples of each pixel of the line `row` into the start of `lines`.
    fn read_color(&mut self, row: usize, lines: &mut [&mut [u8]; 3]) {
        let columns = self.columns;
        let [first, second, third] = lines.each_mut().map(|line| &mut line[..columns]);
        match self.stored {
            Stored::Single => {}
            Stored::ByPlane => {
                for (plane, line) in [&mut *first, &mut *second, &mut *third]
                    .into_iter()
                    .enumerate()
                {
                    self.samples
                        .read_stored((plane * self.rows + row) * columns, line);
                }
            }
            Stored::ByPixel => {
                self.samples.read_stored(row * columns * 3, &mut self.line);
                let to = first.iter_mut().zip(&mut *second).zip(&mut *third);
                for (((one, two), three), pixel) in to.zip(self.line.as_chunks::<3>().0) {
                    [*one, *two, *three] = *pixel;
                }
            }
            Stored::Shared => {
                self.samples.read_stored(row * columns * 2, &mut self.line);
                let pairs = first.as_chunks_mut::<2>().0.iter_mut();
                let pairs = pairs
                    .zip(second.as_chunks_mut::<2>().0)
                    .zip(third.as_chunks_mut::<2>().0);
                for (((y, cb), cr), four) in pairs.zip(self.line.as_chunks::<4>().0) {
                    let [one, two, blue, red] = *four;
                    (*y, *cb, *cr) = ([one, two], [blue; 2], [red; 2]);
                }
            }
        }
        if let Some(convert) = self.convert {
            for ((one, two), three) in first.iter_mut().zip(second).zip(third) {
                [*one, *two, *three] = convert([*one, *two, *three]);
            }
        }
    }
}

/// Fills `line` from `columns`, not 0, to `width` with the sample before.
fn repeat_last(line: &mut [u8], columns: usize, width: usize) {
    let last = line[columns - 1];
    line[columns..width].fill(last);
}

impl Strip {
    /// Room for `height` lines of `width` samples of each of `components`.
    pub(super) fn new(components: usize, width: usize, height: usize) -> Self {
        Self {
            samples: vec![0; components * width * height],
            width,
            height,
        }
    }

    /// The block number `column` in the line `line` of blocks of `component`, in which each sample is
    /// for `covered` pixels, across and down: their sum, half the range taken away from each.
    #[inline]
    pub(super) fn block(
        &self,
        component: usize,
        (column, line): (usize, usize),
        (across, down): (usize, usize),
    ) -> [i32; 64] {
        let mut block = [0; 64];
        let first = component * self.height + line * 8 * down;
        for (y, samples) in block.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            for part in 0..down {
                let start = (first + y * down + part) * self.width + column * 8 * across;
                let line = &self.samples[start..start + 8 * across];
                if across == 1 {
                    for (sum, sample) in samples.iter_mut().zip(line) {
                        *sum += i32::from(*sample) - 128;
                    }
                } else {
                    for (sum, covered) in samples.iter_mut().zip(line.chunks_exact(across)) {
                        *sum += covered
                            .iter()
                            .map(|sample| i32::from(*sample) - 128)
                            .sum::<i32>();
                    }
                }
            }
        }
        block
    }
}
