//! The samples of a frame in RGB or YCbCr as red, green and blue in 8 bits.

use crate::codecs::color::pixel_of;
use crate::codecs::{
    FrameSamples, PhotometricInterpretation, PixelDescription, PlanarConfiguration, Sample,
    SampleType,
};

/// How the pixels of a frame of three samples each become red, green and blue.
#[derive(Debug, Clone, Copy)]
pub(super) struct Color {
    /// Whether the samples are Y, CB and CR rather than red, green and blue.
    ybr: bool,
    layout: Layout,
}

/// Where the three samples of a pixel are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    ByPixel,
    ByPlane,
    /// Two Y, and the CB and the CR of both pixels (PS3.3 §C.7.6.3.1.2).
    Shared,
}

impl Color {
    /// How to show frames of this description, `None` if they are not in RGB or in YCbCr, or not of
    /// samples that have a range: those that [`to_rgb`](crate::codecs::to_rgb) converts, and integers
    /// of RGB.
    pub(super) fn of(description: &PixelDescription) -> Option<Self> {
        use PhotometricInterpretation::{Rgb, YbrFull, YbrFull422};

        let interpretation = description.photometric_interpretation();
        let sample_type = description.sample_type();
        let shown = match interpretation {
            Rgb => matches!(sample_type, SampleType::Unsigned | SampleType::Signed),
            YbrFull | YbrFull422 => {
                sample_type == SampleType::Unsigned
                    && description.bits_stored() <= 16
                    && description.bits_allocated() >= 8
            }
            _ => false,
        };
        let layout = match (interpretation, description.planar_configuration()) {
            (YbrFull422, _) => Layout::Shared,
            (_, Some(PlanarConfiguration::ColorByPlane)) => Layout::ByPlane,
            _ => Layout::ByPixel,
        };
        (shown && description.samples_per_pixel() == 3).then_some(Self {
            ybr: *interpretation != Rgb,
            layout,
        })
    }

    /// The pixels of the frame, into `out`, which has a place for each sample.
    pub(super) fn render(self, samples: &FrameSamples<'_>, out: &mut [u8]) {
        match samples.kind() {
            (SampleType::Unsigned, 8) if !self.ybr && self.layout == Layout::ByPixel => {
                samples.read_stored(0, out);
            }
            (_, ..=8) => self.render_as::<u8>(samples, out),
            (_, 9..=16) => self.render_as::<u16>(samples, out),
            _ => self.render_as::<u64>(samples, out),
        }
    }

    /// [`render`](Self::render) for samples whose bits `T` has.
    fn render_as<T: Sample + Into<u64>>(self, samples: &FrameSamples<'_>, out: &mut [u8]) {
        let levels = Levels::of(samples);
        let (out, _) = out.as_chunks_mut::<3>();
        if self.ybr {
            let half = 1 << (samples.kind().1 - 1).min(62);
            each_pixel(samples, self.layout, out, |pixel: [T; 3]| {
                let pixel = pixel.map(|sample| sample.into().cast_signed());
                pixel_of(pixel, half).map(|sample| levels.level(sample.into()))
            });
        } else {
            each_pixel(samples, self.layout, out, |pixel: [T; 3]| {
                pixel.map(|sample| levels.level(sample.into()))
            });
        }
    }
}

/// The intensities in 8 bits of samples: the range that Bits Stored (0028,0101) permits as 0 to 255,
/// and of the values between the nearest one.
struct Levels {
    /// The bits of a sample.
    mask: u64,
    /// The one of them that is the sign, if there is one.
    sign: u64,
    /// The intensity of each value, by its bits, if that is less work.
    table: Vec<u8>,
}

impl Levels {
    fn of(samples: &FrameSamples<'_>) -> Self {
        let (sample_type, bits_stored) = samples.kind();
        let mask = u64::MAX >> 64_u16.saturating_sub(bits_stored).min(63);
        let sign = if sample_type == SampleType::Signed {
            mask ^ (mask >> 1)
        } else {
            0
        };
        let mut levels = Self {
            mask,
            sign,
            table: Vec::new(),
        };
        if bits_stored <= 16 && samples.sample_count() as u64 > mask {
            levels.table = (0..=mask).map(|bits| levels.exact(bits)).collect();
        }
        levels
    }

    /// The intensity of the sample with these bits, those above Bits Stored being of no account.
    #[inline]
    fn level(&self, bits: u64) -> u8 {
        let bits = bits & self.mask;
        let index = usize::try_from(bits).ok();
        let level = index.and_then(|index| self.table.get(index));
        level.copied().unwrap_or_else(|| self.exact(bits))
    }

    /// [`level`](Self::level), worked out.
    fn exact(&self, bits: u64) -> u8 {
        // How far it is above the lowest value: with the sign turned round, that is its bits.
        let above = bits ^ self.sign;
        let highest = self.mask;
        // There is no value halfway between two, as `highest` is odd.
        #[expect(clippy::cast_possible_truncation, reason = "at most 255")]
        let level = if let Ok(highest) = u32::try_from(highest) {
            let highest = u64::from(highest);
            ((above * 510 + highest) / (highest * 2)) as u8
        } else {
            let (above, highest) = (u128::from(above), u128::from(highest));
            ((above * 510 + highest) / (highest * 2)) as u8
        };
        level
    }
}

/// How many pixels are read at once: a multiple of 8, for whole bytes of 1-bit cells, and of 2, for
/// shared chrominance.
const PIXELS: usize = 1024;

/// What `shown` makes of each pixel of the frame, into `out`, which has a place for each.
fn each_pixel<T: Sample>(
    samples: &FrameSamples<'_>,
    layout: Layout,
    out: &mut [[u8; 3]],
    shown: impl Fn([T; 3]) -> [u8; 3],
) {
    let plane = out.len();
    let mut pixels = [[T::zeroed(); 3]; PIXELS];
    let mut planes = [[T::zeroed(); PIXELS]; 3];
    let mut pairs = [[T::zeroed(); 4]; PIXELS / 2];
    for (index, out) in out.chunks_mut(PIXELS).enumerate() {
        let start = index * PIXELS;
        let (pixels, _) = pixels.split_at_mut(out.len());
        match layout {
            Layout::ByPixel => samples.read_stored(start * 3, pixels.as_flattened_mut()),
            Layout::ByPlane => {
                for (number, cells) in planes.iter_mut().enumerate() {
                    let (cells, _) = cells.split_at_mut(out.len());
                    samples.read_stored(number * plane + start, cells);
                }
                let [first, second, third] = &planes;
                for (((pixel, a), b), c) in pixels.iter_mut().zip(first).zip(second).zip(third) {
                    *pixel = [*a, *b, *c];
                }
            }
            Layout::Shared => {
                let (pairs, _) = pairs.split_at_mut(out.len() / 2);
                samples.read_stored(start * 2, pairs.as_flattened_mut());
                for (two, [y1, y2, cb, cr]) in pixels.as_chunks_mut::<2>().0.iter_mut().zip(pairs) {
                    *two = [[*y1, *cb, *cr], [*y2, *cb, *cr]];
                }
            }
        }
        for (place, pixel) in out.iter_mut().zip(pixels) {
            *place = shown(*pixel);
        }
    }
}
