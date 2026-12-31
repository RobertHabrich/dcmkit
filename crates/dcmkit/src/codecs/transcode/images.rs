//! The images of a data set and its items, decoded and encoded frame by frame.

use std::borrow::Cow;
use std::io::{Read, Seek};

use crate::codecs::decode::{count, len};
use crate::codecs::{
    CodecError, CodecRegistry, Compression, DecodeLimits, ImageFrame, ImageFrameError, ImageFrames,
    ImageTranscodeError, NativeFrames, PhotometricInterpretation, PixelDescription, TranscodeIssue,
};
use crate::dictionary::{tags, uids};
use crate::encoding::TransferSyntax;
use crate::object::{DataElement, Dataset, PathStep, TagPath, Value};

use super::attributes::{check_overlays, describe, path_to, set_native};
use super::budget::{Budget, Excess, Fragments, NativeValue, native_value_len};
use super::cells::{repeat_chrominance, separate_planes, uses_unused_bits};
use super::derivation::{check_method, is_marked, state_loss};
use super::issues::Issues;
use super::no_source;

/// The image of a data set or an item, whose frames are got one at a time.
#[derive(Debug)]
pub(super) struct Image<'d, 's, S> {
    frames: ImageFrames<'d>,
    source: Option<&'s mut S>,
    path: TagPath,
}

impl<'d, S: Read + Seek> Image<'d, '_, S> {
    pub(super) fn len(&self) -> usize {
        self.frames.len()
    }

    /// What the attributes of the data set say of it.
    pub(super) const fn declared(&self) -> &PixelDescription {
        self.frames.description()
    }

    fn get(&mut self, index: usize) -> Result<ImageFrame<'d>, ImageTranscodeError> {
        match &mut self.source {
            Some(source) => self.frames.load(index, source),
            None => self.frames.get(index),
        }
        .map_err(|source| self.failed(source))
    }

    fn failed(&self, source: ImageFrameError) -> ImageTranscodeError {
        ImageTranscodeError::Image {
            path: self.path.clone(),
            source,
        }
    }

    pub(super) fn exceeds(&self, excess: Excess) -> ImageTranscodeError {
        let path = self.path.clone();
        match excess {
            Excess::Limit { needed, limit } => ImageTranscodeError::TooLarge {
                path,
                needed,
                limit,
            },
            Excess::Memory { needed } => ImageTranscodeError::OutOfMemory { path, needed },
        }
    }

    /// Without a frame, there is no image. The frames of Pixel Data are at least one.
    fn empty(&self) -> ImageTranscodeError {
        self.failed(ImageFrameError::NoSuchFrame {
            index: 0,
            number_of_frames: self.len(),
        })
    }
}

/// An image as native Pixel Data has it.
pub(super) struct Native {
    pub(super) value: Vec<u8>,
    pub(super) description: PixelDescription,
    /// The length of all frames, without padding.
    pub(super) decoded_len: u64,
    /// The method of the loss that the decoder reported of the first frame it did of, if any.
    pub(super) loss: Option<String>,
}

/// An image as a compressed transfer syntax has it.
pub(super) struct Encoded {
    pub(super) fragments: Vec<Cow<'static, [u8]>>,
    /// The length of each frame without its padding.
    pub(super) lengths: Vec<u64>,
    pub(super) description: PixelDescription,
    pub(super) compression: Compression,
    /// The length of all frames as they were encoded.
    pub(super) native_len: u64,
    /// The length of all frames as they were in the source, decoded.
    pub(super) decoded_len: u64,
    /// The method of the loss that the decoder reported of the first frame it did of, if any.
    pub(super) loss: Option<String>,
}

/// The conversion of the images of one data set.
pub(super) struct Work<'c> {
    codecs: &'c CodecRegistry,
    limits: DecodeLimits,
    from: TransferSyntax,
    budget: Budget,
    pub(super) issues: Issues,
}

impl<'c> Work<'c> {
    /// Conversion from `from` with `codecs`, within `limits`, to at most `max_pixel_data_len` bytes.
    pub(super) fn new(
        codecs: &'c CodecRegistry,
        limits: DecodeLimits,
        from: TransferSyntax,
        max_pixel_data_len: u64,
    ) -> Self {
        Self {
            codecs,
            limits,
            from,
            budget: Budget::new(max_pixel_data_len),
            issues: Issues::default(),
        }
    }

    /// Finds the frames of the Pixel Data of `dataset`, which is at `path`.
    pub(super) fn open<'d, 's, S: Read + Seek>(
        &mut self,
        dataset: &'d Dataset<'_>,
        mut source: Option<&'s mut S>,
        path: TagPath,
    ) -> Result<Image<'d, 's, S>, ImageTranscodeError> {
        let uid = self.from.uid();
        let frames = match &mut source {
            Some(source) => ImageFrames::open(dataset, uid, self.codecs, source),
            None => ImageFrames::of(dataset, uid, self.codecs),
        };
        let failed = |source| ImageTranscodeError::Image {
            path: path.clone(),
            source,
        };
        let frames = frames.map_err(failed)?.with_limits(self.limits);
        if !self.from.is_encapsulated() {
            let native = NativeFrames::of(dataset).map_err(|error| failed(error.into()))?;
            let len = native.surplus_len();
            if len > 0 {
                self.issues.add(TranscodeIssue::SurplusDropped { len });
            }
        }
        Ok(Image {
            frames,
            source,
            path,
        })
    }

    /// Decodes the compressed images in the items of `dataset`, at any depth, to native ones. `items`
    /// lead to `dataset`.
    pub(super) fn items(
        &mut self,
        dataset: &mut Dataset<'_>,
        items: &mut Vec<PathStep>,
    ) -> Result<(), ImageTranscodeError> {
        for element in dataset.elements_mut() {
            let Value::Sequence(inner) = &mut element.value else {
                continue;
            };
            for (index, item) in inner.iter_mut().enumerate() {
                items.push(PathStep::item(element.tag, index));
                self.items(item, items)?;
                let is_compressed = item
                    .get(tags::PIXEL_DATA)
                    .is_some_and(|element| element.encapsulated().is_some());
                if is_compressed {
                    let path = path_to(items, tags::PIXEL_DATA);
                    let mut image = self.open(item, no_source(), path)?;
                    let native = self.decode(&mut image)?;
                    let (declared, frames) = (image.declared().clone(), image.len());
                    describe(item, &declared, &native.description, frames, items)?;
                    set_native(item, &native.description, native.value);
                }
                items.pop();
            }
        }
        Ok(())
    }

    /// Decodes every frame of `image`.
    pub(super) fn decode<S: Read + Seek>(
        &mut self,
        image: &mut Image<'_, '_, S>,
    ) -> Result<Native, ImageTranscodeError> {
        let number = image.len();
        // By the attributes, which say it before anything is decoded. Compressed frames can have a form
        // that native ones do not; then the first one says it.
        if let Ok(bits) = image.declared().native_frame_bits() {
            let checked = self.budget.check_value(native_value_len(bits, number));
            checked.map_err(|excess| image.exceeds(excess))?;
        }

        let mut decoded_len = 0_u64;
        let mut loss = None;
        let mut made: Option<(NativeValue, PixelDescription, u64)> = None;
        for index in 0..number {
            let frame = image.get(index)?;
            self.issues
                .contradictions(&image.path, index, frame.contradictions());
            decoded_len = decoded_len.saturating_add(len(frame.data()));
            reported(&mut loss, &frame);
            let (value, bits) = if let Some((value, description, bits)) = &mut made {
                if description != frame.description() {
                    return Err(ImageTranscodeError::FramesDiffer {
                        path: image.path.clone(),
                        frame: index,
                    });
                }
                (value, *bits)
            } else {
                let description = frame.description().clone();
                let bits = description.native_frame_bits();
                // The frame was checked against it.
                let bits =
                    bits.map_err(|error| image.failed(ImageFrameError::Description(error)))?;
                let len = native_value_len(bits, number);
                let value = self
                    .budget
                    .check_value(len)
                    .and_then(|()| self.budget.take(len))
                    .and_then(|()| NativeValue::new(len));
                let value = value.map_err(|excess| image.exceeds(excess))?;
                let (value, _, bits) = made.insert((value, description, bits));
                (value, *bits)
            };
            let pushed = value.push(frame.data(), bits);
            pushed.map_err(|excess| image.exceeds(excess))?;
        }
        let (value, description, _) = made.ok_or_else(|| image.empty())?;
        let value = value.finish().map_err(|excess| image.exceeds(excess))?;
        Ok(Native {
            value,
            description,
            decoded_len,
            loss,
        })
    }

    /// Encodes every frame of `image`, that of `dataset`, for `to`. `ultrasound` says that it is an
    /// ultrasound image of more than one sample per pixel.
    pub(super) fn encode<S: Read + Seek>(
        &mut self,
        image: &mut Image<'_, '_, S>,
        dataset: &Dataset<'_>,
        to: TransferSyntax,
        ultrasound: bool,
    ) -> Result<Encoded, ImageTranscodeError> {
        let uid = to.uid();
        let keeps = self
            .codecs
            .encoder(uid)
            .is_some_and(|encoder| encoder.keeps_unused_bits());
        // An ultrasound image of YBR_FULL is color by plane under RLE Lossless, which is the one case
        // where PS3.3 Table C.8-23 asks for 1; the RLE segments are planes anyway (PS3.5 Annex G.2).
        let planes = ultrasound && uid == uids::RLE_LOSSLESS;
        let mut fragments = Fragments::new(image.len());
        // Before anything is encoded.
        let checked = self.budget.check(fragments.least_len());
        checked.map_err(|excess| image.exceeds(excess))?;
        let (mut native_len, mut decoded_len) = (0_u64, 0_u64);
        let mut repeated = false;
        let mut loss = None;
        let mut first: Option<(PixelDescription, Compression)> = None;
        for index in 0..image.len() {
            let frame = image.get(index)?;
            self.issues
                .contradictions(&image.path, index, frame.contradictions());
            decoded_len = decoded_len.saturating_add(len(frame.data()));
            reported(&mut loss, &frame);

            let failed = |source| ImageTranscodeError::Encode {
                frame: index,
                source,
            };
            let (data, description) = if planes
                && let Some(planar) =
                    separate_planes(frame.data(), frame.description()).map_err(failed)?
            {
                (Cow::Owned(planar.0), Cow::Owned(planar.1))
            } else {
                (
                    Cow::Borrowed(frame.data()),
                    Cow::Borrowed(frame.description()),
                )
            };
            let mut encoded = self.codecs.encode(uid, &data, &description);
            let mut taken = count(frame.data().len());
            if let Err(CodecError::Unsupported(_)) = &encoded
                && *frame.description().photometric_interpretation()
                    == PhotometricInterpretation::YbrFull422
                && let Some(mut shared) =
                    repeat_chrominance(frame.data(), frame.description()).map_err(failed)?
            {
                if planes
                    && let Some(planar) = separate_planes(&shared.0, &shared.1).map_err(failed)?
                {
                    shared = planar;
                }
                let (full, description) = shared;
                if let Ok(other) = self.codecs.encode(uid, &full, &description) {
                    encoded = Ok(other);
                    taken = len(&full);
                    repeated = true;
                }
            }
            let encoded = encoded.map_err(failed)?;
            native_len = native_len.saturating_add(taken);

            if !keeps && uses_unused_bits(frame.data(), frame.description()) {
                self.issues.unused_bits(index);
            }
            if let Some((description, compression)) = &first {
                if description != encoded.description() || compression != encoded.compression() {
                    return Err(ImageTranscodeError::FramesDiffer {
                        path: image.path.clone(),
                        frame: index,
                    });
                }
            } else {
                let (description, compression) =
                    (encoded.description().clone(), encoded.compression().clone());
                let lossless = compression == Compression::Lossless;
                check_overlays(dataset, frame.description(), &description, keeps, lossless)?;
                first = Some((description, compression));
            }
            let length = encoded.codestream_len();
            // The library makes one fragment for each frame.
            let fragment = encoded.into_fragments().pop().unwrap_or_default();
            let pushed = fragments.push(&mut self.budget, fragment, length);
            pushed.map_err(|excess| image.exceeds(excess))?;
        }
        if repeated {
            self.issues.add(TranscodeIssue::ChrominanceRepeated);
        }
        let (description, compression) = first.ok_or_else(|| image.empty())?;
        let (fragments, lengths) = fragments.into_parts();
        Ok(Encoded {
            fragments,
            lengths,
            description,
            compression,
            native_len,
            decoded_len,
            loss,
        })
    }

    /// Makes `result` say that its image was compressed by `method`, which lost something, if it does
    /// not. `decoded_len` is the length of the image, decoded, and `source` has it compressed.
    ///
    /// # Errors
    /// [`ImageTranscodeError::LossyMethod`] if `method` is not one that Lossy Image Compression Method
    /// (0028,2114) can have, and the result does not say that already.
    pub(super) fn state_loss(
        &mut self,
        result: &mut Dataset<'_>,
        method: &str,
        decoded_len: u64,
        source: &Dataset<'_>,
    ) -> Result<(), ImageTranscodeError> {
        if is_marked(result) {
            return Ok(());
        }
        check_method(method)?;
        let compressed = source.get(tags::PIXEL_DATA);
        let compressed = compressed.map_or(0, DataElement::value_len);
        state_loss(result, method, ratio(decoded_len, compressed));
        self.issues.add(TranscodeIssue::LossNotStated);
        Ok(())
    }
}

/// Keeps the method of the loss that `frame` has, unless one is kept already.
fn reported(loss: &mut Option<String>, frame: &ImageFrame<'_>) {
    if loss.is_none() {
        *loss = frame.loss().map(str::to_owned);
    }
}

/// How many times longer a native image is than the compressed one (PS3.3 §C.7.6.1.1.5.2). Neither is
/// empty where there is a frame.
#[expect(
    clippy::cast_precision_loss,
    reason = "exact below 2^53 bytes, and a ratio is an estimate"
)]
pub(in crate::codecs) fn ratio(native: u64, compressed: u64) -> f64 {
    native as f64 / compressed.max(1) as f64
}
