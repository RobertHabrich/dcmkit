//! What is asked of the crate `jxl`, which decodes the codestream: what its header says, and the samples
//! of its one image. Its panics are caught, and its errors become ours.

use std::panic::{AssertUnwindSafe, catch_unwind};

use jxl::api::{
    Event, JxlBitDepth, JxlColorProfile, JxlColorType, JxlDataFormat, JxlDecoder,
    JxlDecoderOptions, JxlOutputBuffer, JxlParallelRunner, JxlParallelRunnerFun, JxlPixelFormat,
    Orientation,
};
use jxl::error::Error;

use crate::codecs::decode::{allocatable, count, reserve};
use crate::codecs::{CodecError, JpegXlError};

/// The most pixels a frame of a codestream may have.
///
/// `jxl` 0.8 does not limit its memory to what a caller sets, so this is a number of its own, whatever
/// the limit of the caller.
// Deferred (#990): decode larger frames, once `jxl` bounds its memory by a limit of the caller.
pub(super) const MAX_PIXELS: u64 = 29_000_000;

/// How many frames may be decoded for one image, itself included. The others are not shown: parts that it
/// repeats, and coarser images of it.
pub(super) const MAX_FRAMES: u32 = 8;

/// How many pixels more than the image a frame may have that is a part of it: one with the parts that it
/// repeats can be larger than a small image.
const MORE_PIXELS: u64 = 1 << 20;

/// What the header of a codestream says.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a field of the header by itself"
)]
pub(super) struct Info {
    /// The size once the orientation is applied.
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) is_gray: bool,
    /// The channels that are of no color.
    pub(super) extra_channels: u16,
    pub(super) precision: u32,
    pub(super) is_float: bool,
    /// Whether the codestream is in the color space XYB, which only a lossy one is.
    pub(super) is_xyb: bool,
    pub(super) has_icc_profile: bool,
    pub(super) orientation: Orientation,
}

impl Info {
    /// The components of the color: 1 or 3.
    pub(super) const fn colors(&self) -> u16 {
        if self.is_gray { 1 } else { 3 }
    }

    pub(super) fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// The samples of the image, color by pixel, as [`image`] was asked for them.
#[derive(Debug)]
pub(super) enum Samples {
    /// Of which 1 stands for the greatest unsigned sample of the precision. They can be negative, and
    /// over 1.
    Relative(Vec<f32>),
    /// Unsigned ones of the precision.
    Unsigned(Vec<u16>),
}

/// Runs `decode`, which calls `jxl`, and makes a panic of it an error. The panic hook is not changed, so
/// it says on the standard error what the application has it say.
fn guarded<T>(decode: impl FnOnce() -> Result<T, CodecError>) -> Result<T, CodecError> {
    // Nothing that `decode` changes is used after a panic: the decoder and its buffers are its own.
    catch_unwind(AssertUnwindSafe(decode)).unwrap_or_else(|_| Err(JpegXlError::Panicked.into()))
}

/// What the header of `codestream` says. Nothing is decoded but the ICC profile that can be in it.
pub(super) fn info(codestream: &[u8]) -> Result<Info, CodecError> {
    guarded(|| start(codestream, None).map(|(_, _, info)| info))
}

/// The samples of the one image of `codestream`, whose header says `info`; and how many bytes of the
/// codestream that took.
pub(super) fn image(codestream: &[u8], info: &Info) -> Result<(Samples, u64), CodecError> {
    guarded(|| {
        // An ICC profile makes `jxl` give samples in XYB as light, not as they are shown, if it is
        // asked for floating-point numbers. They are lossy, so nothing is lost by whole numbers.
        if info.is_xyb && info.has_icc_profile {
            let format = JxlDataFormat::U16 {
                endianness: jxl::api::Endianness::native(),
                bit_depth: u8::try_from(info.precision).unwrap_or(16),
            };
            let (samples, used) = decode::<u16>(codestream, info, format)?;
            Ok((Samples::Unsigned(samples), used))
        } else {
            let (samples, used) = decode::<f32>(codestream, info, JxlDataFormat::f32())?;
            Ok((Samples::Relative(samples), used))
        }
    })
}

/// A decoder that has read the header of `codestream`, and what is left of that. No frame may have more
/// than `most` pixels.
fn start(codestream: &[u8], most: Option<u64>) -> Result<(JxlDecoder, &[u8], Info), CodecError> {
    let mut options = JxlDecoderOptions::default();
    options.adjust_orientation = true;
    // It counts the samples of at least three channels, and refuses as many as it is.
    options.sample_limit = most.map(|most| usize::try_from(most * 3 + 1).unwrap_or(usize::MAX));
    let mut decoder = JxlDecoder::new(options);
    let mut rest = codestream;
    match decoder.process(&mut rest, None, None) {
        Ok(Event::BasicInfo) => {}
        Ok(_) => return Err(truncated(codestream)),
        Err(error) => return Err(converted(&error, codestream, most)),
    }
    let (Some(basic), Some(format)) = (decoder.basic_info(), decoder.current_pixel_format()) else {
        return Err(truncated(codestream));
    };
    let side = |pixels: usize| u32::try_from(pixels).unwrap_or(u32::MAX);
    let info = Info {
        width: side(basic.size.0),
        height: side(basic.size.1),
        is_gray: format.color_type.is_grayscale(),
        extra_channels: u16::try_from(basic.extra_channels.len()).unwrap_or(u16::MAX),
        precision: basic.bit_depth.bits_per_sample(),
        is_float: matches!(basic.bit_depth, JxlBitDepth::Float { .. }),
        is_xyb: !basic.uses_original_profile,
        has_icc_profile: matches!(
            decoder.embedded_color_profile(),
            Some(JxlColorProfile::Icc(_))
        ),
        orientation: basic.orientation,
    };
    Ok((decoder, rest, info))
}

/// The samples in `format`, which is one of `T`.
fn decode<T: bytemuck::Pod>(
    codestream: &[u8],
    info: &Info,
    format: JxlDataFormat,
) -> Result<(Vec<T>, u64), CodecError> {
    let most = MAX_PIXELS.min(info.pixels() + MORE_PIXELS);
    let (mut decoder, mut rest, _) = start(codestream, Some(most))?;
    let failed = |error: &Error| converted(error, codestream, Some(most));
    decoder
        .set_pixel_format(JxlPixelFormat {
            color_type: if info.is_gray {
                JxlColorType::Grayscale
            } else {
                JxlColorType::Rgb
            },
            color_data_format: Some(format),
            extra_channel_format: vec![None; info.extra_channels.into()],
        })
        .map_err(|error| failed(&error))?;

    let mut frames = Frames::default();
    let mut samples: Vec<T> = Vec::new();
    // A frame that is not shown is decoded on the way to the one that is, whose header this stops at.
    match decoder.process(&mut rest, None, Some(&mut frames)) {
        Ok(Event::FrameHeader) => {}
        Ok(_) => return Err(truncated(codestream)),
        Err(error) => return Err(frames.error().unwrap_or_else(|| failed(&error))),
    }
    let bytes = info.pixels() * u64::from(info.colors()) * count(size_of::<T>());
    let len = allocatable(bytes, isize::MAX.unsigned_abs())? / size_of::<T>();
    let (Ok(rows), true) = (usize::try_from(info.height), len > 0) else {
        return Err(truncated(codestream));
    };
    reserve(&mut samples, len)?;
    samples.resize(len, T::zeroed());
    let buffer = bytemuck::cast_slice_mut(&mut samples);
    let row = buffer.len() / rows;
    let mut buffers = [JxlOutputBuffer::new(buffer, rows, row)];
    match decoder.process(&mut rest, Some(&mut buffers), Some(&mut frames)) {
        Ok(Event::FrameComplete {
            has_more_frames: false,
        }) => {}
        Ok(Event::FrameComplete { .. }) => return Err(JpegXlError::SeveralImages.into()),
        Ok(_) => return Err(truncated(codestream)),
        Err(error) => return Err(frames.error().unwrap_or_else(|| failed(&error))),
    }
    let used = decoder.file_length().unwrap_or(count(codestream.len()));
    Ok((samples, used))
}

/// Runs the tasks of `jxl` on this thread, and counts the frames by them: `jxl` renders each frame in one
/// call, the only one in which it says how many threads are of use.
#[derive(Debug, Default)]
struct Frames {
    started: u32,
}

impl Frames {
    /// Why `jxl` was stopped, if it was.
    fn error(&self) -> Option<CodecError> {
        (self.started > MAX_FRAMES).then(|| JpegXlError::TooManyFrames { limit: MAX_FRAMES }.into())
    }
}

impl JxlParallelRunner for Frames {
    fn run(&mut self, num: usize, fun: &JxlParallelRunnerFun<'_>) -> Result<(), Error> {
        (0..num).try_for_each(fun)
    }

    fn num_threads(&self) -> usize {
        1
    }

    fn run_ordered(
        &mut self,
        num: usize,
        max_threads: Option<usize>,
        fun: &JxlParallelRunnerFun<'_>,
    ) -> Result<(), Error> {
        if max_threads.is_some() {
            self.started = self.started.saturating_add(1);
            if self.started > MAX_FRAMES {
                return Err(Error::ApiUsageError("too many frames"));
            }
        }
        self.run(num, fun)
    }
}

fn truncated(codestream: &[u8]) -> CodecError {
    JpegXlError::Truncated {
        codestream_len: count(codestream.len()),
    }
    .into()
}

/// What an error of `jxl` is for a caller. `most` are the pixels that a frame may have.
fn converted(error: &Error, codestream: &[u8], most: Option<u64>) -> CodecError {
    match error {
        Error::ImageSizeTooLarge(width, height) => JpegXlError::TooManyPixels {
            pixels: count(*width).saturating_mul(count(*height)),
            limit: most.unwrap_or(MAX_PIXELS),
        }
        .into(),
        Error::LevelLimitExceeded { .. } => JpegXlError::TooComplex {
            detail: error.to_string(),
        }
        .into(),
        Error::OutOfBounds(_) => truncated(codestream),
        Error::OutOfMemory(_) | Error::ImageOutOfMemory(..) => JpegXlError::OutOfMemory.into(),
        _ => JpegXlError::Damaged {
            detail: error.to_string(),
        }
        .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Frames, MAX_FRAMES, converted, guarded};
    use crate::codecs::{CodecError, JpegXlError};
    use jxl::api::JxlParallelRunner;
    use jxl::error::Error;

    /// Made here, as no codestream is known that makes `jxl` panic.
    // Covers: REQ-CODEC-0009
    #[test]
    fn a_panic_is_an_error() {
        let error = guarded(|| -> Result<(), CodecError> { panic!("made by this test") });
        let Err(CodecError::Malformed(error)) = error else {
            panic!("{error:?}");
        };
        assert_eq!(error.downcast_ref(), Some(&JpegXlError::Panicked));
        assert_eq!(guarded(|| Ok(1)).unwrap(), 1);
        let limit = || Err::<(), _>(CodecError::unsupported("as it is"));
        assert!(matches!(guarded(limit), Err(CodecError::Unsupported(_))));
    }

    /// The codestream can be a good one.
    // Covers: REQ-CODEC-0009
    #[test]
    fn no_room_in_memory_is_not_damage() {
        let no_room = Vec::<u8>::new().try_reserve(usize::MAX).unwrap_err();
        for error in [Error::OutOfMemory(no_room), Error::ImageOutOfMemory(1, 1)] {
            let CodecError::Unsupported(error) = converted(&error, &[], None) else {
                panic!("{error}");
            };
            assert_eq!(error.downcast_ref(), Some(&JpegXlError::OutOfMemory));
        }
    }

    // Covers: REQ-CODEC-0009
    #[test]
    fn only_rendering_counts_as_a_frame() {
        let mut frames = Frames::default();
        for _ in 0..MAX_FRAMES {
            frames.run_ordered(3, None, &|_| Ok(())).unwrap();
            frames.run_ordered(3, Some(1), &|_| Ok(())).unwrap();
        }
        assert!(frames.error().is_none());
        assert!(frames.run_ordered(1, Some(1), &|_| Ok(())).is_err());
        assert!(frames.error().is_some());
    }
}
