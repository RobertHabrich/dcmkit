//! JPEG XL (PS3.5 §8.2.15, Annex A.4.12), by the crate `jxl`, with the feature `jpeg-xl`.
//!
//! The codestream is taken out of its container ([`container`]), decoded by `jxl` ([`engine`]), and its
//! samples are put into the cells of the frame ([`samples`]).

mod container;
mod engine;
mod error;
mod samples;

pub use error::JpegXlError;

use crate::codecs::decode::{allocatable, of_precision, reserve};
use crate::codecs::jpeg_xl::engine::{Info, MAX_FRAMES, MAX_PIXELS};
use crate::codecs::jpeg_xl::samples::Loss;
use crate::codecs::{
    CodecError, CodestreamHeader, Contradiction, DecodeRequest, Decoded, Decoder,
    PhotometricInterpretation, PixelDescription, SampleType,
};
use crate::dictionary::uids;

/// The decoder of JPEG XL (ISO/IEC 18181-1, PS3.5 §8.2.15), for three transfer syntaxes:
/// - JPEG XL Lossless, `1.2.840.10008.1.2.4.110`;
/// - JPEG XL JPEG Recompression, `1.2.840.10008.1.2.4.111`;
/// - JPEG XL, `1.2.840.10008.1.2.4.112`.
///
/// It needs the feature `jpeg-xl` of `dcmkit`, which is off by default, and brings the crate `jxl`. That
/// decodes; this makes a DICOM frame of it.
///
/// It goes by the codestream, not by the transfer syntax, and decodes grayscale and color images of 1 to 16
/// bits a sample, lossless or not, by themselves or in the container of JPEG XL. Not decoded are samples of
/// more bits, of which DICOM permits up to 24, floating-point samples, and images with more channels than
/// those of their color, as an alpha channel.
///
/// # The frame
/// The size of the frame is the codestream's. If that says that the image is turned or mirrored, it is
/// returned upright, and a [`Contradiction::Other`] tells so.
///
/// **Color.** A color image is always `RGB`, color-by-pixel, whatever Photometric Interpretation
/// (0028,0004) says: `jxl` undoes each color transformation, also that of a JPEG image in YCbCr and that of
/// XYB. For a codestream in XYB, a label other than `XYB` is a
/// [`Contradiction::PhotometricInterpretation`]. One that is not is accepted as `RGB`, `YBR_RCT` and
/// `YBR_FULL_422`, as it does not show here which it is; any other label is reported. A grayscale image
/// keeps its label.
///
/// An ICC profile in the codestream does not change lossless samples, which are in its color space, as they
/// were compressed. For a codestream in XYB, `jxl` needs a profile to be one of the color spaces that JPEG XL
/// can name, and gives sRGB otherwise. So the samples are not in the color space of such a profile, which a
/// [`Contradiction::Other`] tells.
///
/// **Samples.** They are those that were compressed, exactly, if the image is lossless. A codestream does
/// not say that its samples are signed, as it can hold negative numbers in any case, and there are two ways
/// to write signed samples into it: as the negative numbers they are, or as the unsigned numbers of the same
/// bits. So it is the samples that tell:
/// - If Pixel Representation (0028,0103) says signed, and there are no negative numbers but some above the
///   greatest signed one, they are taken by their bits.
/// - If it says unsigned, and a grayscale image has negative numbers, the frame is of signed samples.
///
/// Each is reported as [`Contradiction::Signed`]. Whole numbers that fit neither, or negative ones in a color
/// image, are [`JpegXlError::SampleRange`].
///
/// Where the codestream shows a loss, or its samples are no whole numbers, a loss can have carried a sample
/// past its range, and it is moved to the end of that instead:
/// - If Pixel Representation says signed, they are taken by their bits if the greatest is above three
///   quarters of the greatest unsigned number, and none is below 0 by more than an eighth of the numbers
///   that the bits can hold. Otherwise they are signed as they are. So signed samples that were stored by
///   their bits are not told if all of them are near the least signed number, or not negative: what is above
///   the greatest signed number is then lost. A [`Contradiction::Other`] tells where that is by more than a
///   64th of the numbers, which a strong loss alone can cause too.
/// - If it says unsigned, they are. Samples below 0 are set to 0 without a report, as a loss alone causes
///   them in a dark image. So the negative samples of a lossy image that is wrongly declared unsigned are
///   lost.
///
/// Under JPEG XL JPEG Recompression, whole numbers that are past the unsigned range by at most a 16th of it
/// are the rounding of JPEG, and moved as well if Pixel Representation says unsigned.
///
/// XYB itself holds negative samples only to about a twentieth of the greatest unsigned number: an encoder
/// has cut what was below that, and nothing tells it here.
///
/// Bits Stored (0028,0101), High Bit (0028,0102) and Bits Allocated (0028,0100) follow the precision of the
/// codestream as they do for JPEG 2000 ([`Jpeg2000Decoder`](crate::codecs::Jpeg2000Decoder)).
///
/// # A loss
/// What is certain is reported ([`Decoded::loss`], PS3.3 §C.7.6.1.1.5.1):
/// - `ISO_10918_1` for an image made from a JPEG file: each one of JPEG XL JPEG Recompression, and in the
///   others one whose container has what it takes to get that file back (the box `jbrd`);
/// - `ISO_18181_1` for a codestream in the color space XYB, which is how encoders usually write lossy images.
///
/// A codestream can lose something without XYB too; this is not reported: no loss reported is no proof that
/// there was none.
///
/// # What is accepted
/// This does not follow the standard but leaves the samples clear. It is read and reported, as
/// [`Contradiction::Other`] unless the list names another:
/// - a codestream that lost something in the transfer syntax that is lossless only;
/// - bytes after the codestream or its container, more than one of padding: [`Contradiction::Surplus`].
///
/// # Damaged codestreams
/// There is no way to ask for a part of an image: a codestream that ends early is
/// [`JpegXlError::Truncated`]. JPEG XL has checks in its coded data, but no checksum of the samples, so not
/// every damage shows.
///
/// # Memory
/// **Decoding JPEG XL is not within the limits of the caller.** `jxl` 0.8 does not bound its memory by a limit
/// that it is given, and can take far more than those of the caller; where the memory is not there, the
/// process ends. Until `jxl` can be given a limit, which
/// [issue 990](https://github.com/RobertHabrich/dcmkit/issues/990) tracks, this holds instead:
/// - A frame of more than [`MAX_PIXELS`](Self::MAX_PIXELS) pixels is [`JpegXlError::TooManyPixels`], before
///   any pixel is decoded, whatever
///   [`DecodeLimits::max_frame_len`](crate::codecs::DecodeLimits::max_frame_len) is. That counts for each
///   frame that the codestream has for its image, also for one that is not shown.
/// - The frame that is returned is within `max_frame_len`, as it is for every codec.
///
/// An ordinary image takes 4 bytes for each sample beside the frame, up to 7 bytes for each pixel, and some
/// megabytes however small it is. A
/// service that decodes what it cannot trust should do so where the operating system limits the memory, in a
/// process of its own, or leave the feature off.
///
/// # Time
/// A codestream can have more frames than the image that is shown, whose parts it uses. More than 8 with
/// the image are [`JpegXlError::TooManyFrames`], and one that is over a million pixels larger than the image
/// is refused.
///
/// # A panic
/// A panic in `jxl` is caught and is [`JpegXlError::Panicked`]. The panic hook stays as it is, so a message
/// goes to the standard error unless the application has a hook of its own. Nothing can be caught where a
/// panic ends the process or the instance: with `panic = "abort"`, and in WebAssembly.
///
/// # Speed
/// `jxl` is used without the instructions for several samples at once (SIMD), as these take `unsafe` code.
/// An application turns them on for itself by depending on `jxl` 0.8 with the feature `all-simd`. Lossy
/// images decoded 2.1 to 2.5 times as fast with it where this was measured, and lossless ones no faster.
///
/// # Threads
/// Nothing is shared between frames, so several threads can decode one each at the same time. A frame is
/// decoded on one.
///
/// # Examples
/// An image of 2 by 2 pixels:
/// ```
/// use dcmkit::codecs::{CodecRegistry, ImageFrames};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let codestream = vec![
///     0xFF, 0x0A, 0x08, 0x10, 0x10, 0x14, 0x17, 0x02, 0x08, 0x00, 0x01, 0x00,
///     0x28, 0x00, 0x4B, 0x18, 0x8B, 0x15, 0x42, 0xA9, 0xD8, 0x49, 0x29, 0x32,
/// ];
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_u16s(tags::ROWS, &[2])?;
/// image.set_u16s(tags::COLUMNS, &[2])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// image.set_u16s(tags::BITS_STORED, &[8])?;
/// image.set_u16s(tags::HIGH_BIT, &[7])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let pixels = EncapsulatedPixelData::new(vec![], vec![codestream]);
/// image.insert(DataElement::encapsulated_pixel_data(pixels));
///
/// let codecs = CodecRegistry::new();
/// let frames = ImageFrames::of(&image, uids::JPEGXL_LOSSLESS, &codecs)?;
/// assert_eq!(frames.get(0)?.data(), [10, 20, 30, 40]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct JpegXlDecoder;

impl JpegXlDecoder {
    /// The most pixels that a frame of a codestream may have: 29 million. It is not a limit of JPEG XL, but
    /// stands in for one on [memory](Self#memory), and can change or go once `jxl` has that.
    pub const MAX_PIXELS: u64 = MAX_PIXELS;

    /// The decoder.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// The most bits of a sample that are decoded, as many as `jxl` gives as whole numbers.
// Deferred (#991): samples of 17 to 24 bits, which PS3.5 Table 8.2.15-1 permits.
const MOST_BITS: u32 = 16;

impl Decoder for JpegXlDecoder {
    /// The size once the image is upright, the number of components, those of no color included, the
    /// precision, and `XYB` where a color image is in it.
    fn header(&self, codestream: &[u8]) -> Result<CodestreamHeader, CodecError> {
        let info = engine::info(&container::open(codestream)?.codestream)?;
        let stated = CodestreamHeader::new()
            .with_rows(info.height)
            .with_columns(info.width)
            .with_samples_per_pixel(components(&info))
            .with_bits_per_sample(u16::try_from(info.precision).unwrap_or(u16::MAX));
        Ok(if info.is_xyb && !info.is_gray {
            stated.with_photometric_interpretation(PhotometricInterpretation::Xyb)
        } else {
            stated
        })
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let contents = container::open(codestream)?;
        let info = engine::info(&contents.codestream)?;
        let declared = request.description();
        check(&info, declared)?;
        let (rows, columns) = (info.height, info.width);
        let (Ok(height), Ok(width)) = (u16::try_from(rows), u16::try_from(columns)) else {
            return Err(CodecError::ImageSize { rows, columns });
        };
        let interpretation = if info.is_gray {
            declared.photometric_interpretation().clone()
        } else {
            PhotometricInterpretation::Rgb
        };
        let loss = if request.transfer_syntax_uid() == uids::JPEGXLJPEG_RECOMPRESSION {
            Some(OF_JPEG)
        } else if info.is_xyb {
            Some("ISO_18181_1")
        } else {
            contents.is_jpeg.then_some(OF_JPEG)
        };
        let may_be_lossy = loss.is_some() || request.transfer_syntax_uid() != uids::JPEGXL_LOSSLESS;
        let describe = |signed_by_samples: bool| -> Result<PixelDescription, CodecError> {
            // Of samples that only the codestream shows to be signed, the sign is at its precision.
            let description = of_precision(
                declared,
                (height, width),
                interpretation.clone(),
                u16::try_from(info.precision).unwrap_or(u16::MAX),
                may_be_lossy || signed_by_samples,
            )?;
            if !signed_by_samples {
                return Ok(description);
            }
            let (allocated, stored) = (description.bits_allocated(), description.bits_stored());
            let high_bit = description.high_bit();
            Ok(description.with_cell(allocated, stored, high_bit, SampleType::Signed)?)
        };
        // Whether the samples are signed does not change the length of the frame.
        let needed = describe(false)?.native_frame_len()?;
        request.limits().check_frame(needed)?;

        let (samples, used) = engine::image(&contents.codestream, &info)?;
        let signed = declared.sample_type() == SampleType::Signed;
        // The transfer syntax alone proves little of the samples, so what the codestream shows goes first.
        let known = if info.is_xyb || contents.is_jpeg {
            Loss::Shown
        } else if request.transfer_syntax_uid() == uids::JPEGXLJPEG_RECOMPRESSION {
            Loss::OfJpeg
        } else {
            Loss::Unknown
        };
        let meaning = samples.meaning(info.precision, signed, info.is_gray, known)?;
        let description = describe(meaning.signed && !signed)?;
        let mut data = Vec::new();
        let len = allocatable(needed, isize::MAX.unsigned_abs())?;
        reserve(&mut data, len)?;
        data.resize(len, 0);
        samples.store(
            info.precision,
            meaning,
            description.bits_allocated(),
            &mut data,
        );

        let mut found = contradictions(&info, declared);
        if meaning.contradicts {
            found.push(Contradiction::Signed {
                declared: declared.sample_type(),
                codestream: !signed,
            });
        }
        found.extend(meaning.cut().map(Contradiction::Other));
        if loss.is_some() && request.transfer_syntax_uid() == uids::JPEGXL_LOSSLESS {
            found.push(Contradiction::Other(
                "the image was compressed with a loss, and its transfer syntax is lossless"
                    .to_owned(),
            ));
        }
        let after = crate::codecs::decode::len(&contents.codestream).saturating_sub(used);
        let surplus = (after + contents.surplus).saturating_sub(1);
        if surplus > 0 {
            found.push(Contradiction::Surplus { len: surplus });
        }
        let frame =
            (found.into_iter()).fold(Decoded::new(data, description), Decoded::with_contradiction);
        Ok(match loss {
            Some(method) => frame.with_loss(method),
            None => frame,
        })
    }
}

/// The method of the loss of a JPEG image (PS3.3 §C.7.6.1.1.5.1).
const OF_JPEG: &str = "ISO_10918_1";

/// The number of components, those of no color included.
const fn components(info: &Info) -> u16 {
    info.colors().saturating_add(info.extra_channels)
}

/// Checks that the image is one that is decoded, for a data set with the description `declared`.
fn check(info: &Info, declared: &PixelDescription) -> Result<(), JpegXlError> {
    let is_float = matches!(
        declared.sample_type(),
        SampleType::Float | SampleType::Double
    );
    if info.is_float || is_float {
        return Err(JpegXlError::FloatingPoint);
    }
    if !(1..=MOST_BITS).contains(&info.precision) {
        return Err(JpegXlError::Precision {
            precision: info.precision,
        });
    }
    if components(info) != declared.samples_per_pixel() {
        return Err(JpegXlError::ComponentCount {
            declared: declared.samples_per_pixel(),
            codestream: components(info),
        });
    }
    if info.extra_channels > 0 {
        return Err(JpegXlError::ExtraChannels {
            number: info.extra_channels,
        });
    }
    if info.is_xyb && info.has_icc_profile && declared.sample_type() == SampleType::Signed {
        return Err(JpegXlError::SignedWithProfile);
    }
    if info.pixels() > MAX_PIXELS {
        return Err(JpegXlError::TooManyPixels {
            pixels: info.pixels(),
            limit: MAX_PIXELS,
        });
    }
    Ok(())
}

/// What the header of the codestream says otherwise than the data set, beside what [`Decoder::header`]
/// states.
fn contradictions(info: &Info, declared: &PixelDescription) -> Vec<Contradiction> {
    use PhotometricInterpretation as Label;

    let mut found = Vec::new();
    let label = declared.photometric_interpretation();
    let fits = match label {
        // A value that the standard does not define can mean anything.
        Label::Other(_)
        | Label::Monochrome1
        | Label::Monochrome2
        | Label::Rgb
        | Label::YbrRct
        | Label::YbrFull422 => true,
        // The library compared it.
        _ => info.is_xyb && !info.is_gray,
    };
    if !fits {
        found.push(Contradiction::Other(format!(
            "the codestream of JPEG XL is not {label}, which Photometric Interpretation (0028,0004) is"
        )));
    }
    if info.is_xyb && info.has_icc_profile {
        found.push(Contradiction::Other(
            "the samples are in sRGB, not in the color space of the ICC profile of the codestream"
                .to_owned(),
        ));
    }
    let turned = match info.orientation {
        jxl::api::Orientation::Identity => return found,
        jxl::api::Orientation::FlipHorizontal => "mirrored left to right",
        jxl::api::Orientation::Rotate180 => "turned by 180 degrees",
        jxl::api::Orientation::FlipVertical => "mirrored top to bottom",
        jxl::api::Orientation::Transpose => "mirrored at the diagonal from the top left",
        jxl::api::Orientation::Rotate90Cw => "turned by 90 degrees clockwise",
        jxl::api::Orientation::AntiTranspose => "mirrored at the diagonal from the top right",
        jxl::api::Orientation::Rotate90Ccw => "turned by 90 degrees counterclockwise",
    };
    found.push(Contradiction::Other(format!(
        "the codestream says that the image is to be {turned}, and so it is in the frame"
    )));
    found
}

const _: () = assert!(MAX_FRAMES == 8, "the documentation says so");
