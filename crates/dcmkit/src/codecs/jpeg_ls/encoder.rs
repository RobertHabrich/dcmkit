//! The encoder of JPEG-LS without a loss (T.87 Annexes A, B and D; PS3.5 §8.2.3).

use crate::codecs::decode::check_native;
use crate::codecs::encode::{check_permitted, components, described};
use crate::codecs::jpeg_ls::bit_writer::BitWriter;
use crate::codecs::jpeg_ls::coder::Coder;
use crate::codecs::jpeg_ls::contexts::RunIndex;
use crate::codecs::jpeg_ls::parameters::{Coding, Presets};
use crate::codecs::markers::marker;
use crate::codecs::writer::Writer;
use crate::codecs::{
    CodecError, Compression, Encoded, Encoder, FrameSamples, JpegLsError, PixelDescription,
    PlanarConfiguration,
};

/// The encoder of JPEG-LS without a loss, `1.2.840.10008.1.2.4.80`, our own implementation of ITU-T T.87
/// (PS3.5 §8.2.3): every sample comes back. [`JpegLsDecoder`] is the way back.
///
/// Every [`CodecRegistry`] has it for the transfer syntax JPEG-LS Lossless. JPEG-LS Near-Lossless
/// (`.4.81`), which permits a loss, has no encoder. There is nothing to set.
///
/// # What it takes
/// Frames of 8 or 16 bits allocated, with Bits Stored (0028,0101) from 2 to 16 at any High Bit
/// (0028,0102), and one of these Photometric Interpretations (0028,0004), the only ones PS3.5 Table
/// 8.2.3-1 permits:
/// - `MONOCHROME1` and `MONOCHROME2`, of unsigned or signed samples (Pixel Representation
///   (0028,0103));
/// - `PALETTE COLOR`, `RGB` and `YBR_FULL`, of unsigned samples, color-by-pixel or color-by-plane. No
///   color is converted: a sample comes back as it was.
///
/// Anything else is [`CodecError::Unsupported`], never a frame that is changed to fit: floating-point
/// samples are [`JpegLsError::FloatingPoint`], samples of other sizes than the 2 to 16 bits in cells of
/// 8 or 16 of that table are [`JpegLsError::Precision`], and every other frame is
/// [`JpegLsError::NotPermitted`]: signed color samples and indices, `YBR_FULL_422`, `YBR_PARTIAL_*`,
/// `YBR_ICT` and `YBR_RCT`, and interpretations the standard does not define.
///
/// # What it gives
/// The precision of the frame header is Bits Stored. A sample is the Bits Stored bits of its cell that
/// end at High Bit, and what the other bits of the cell hold does not matter (see [`FrameSamples`]). So
/// the description of an encoded frame has Bits Stored as it was, Bits Allocated 8 for up to 8 bits
/// and else 16, High Bit one less than Bits Stored, Pixel Representation as it was, and for color
/// Planar Configuration 0. The Photometric Interpretation stays. A frame whose High Bit is another comes
/// back with the same samples at that High Bit: that is what [`Encoded::description`] says, and
/// what is to go into the data set. A signed sample is encoded as the two's complement of its Bits
/// Stored bits, and returned so by Pixel Representation 1. The compression is [`Compression::Lossless`].
///
/// Only integers are used, so a frame gives the same codestream on every platform. It has the frame in
/// one scan, that of a color frame line-interleaved, without restart intervals and without a point
/// transform. The components of `RGB` have the identifiers `R`, `G` and `B`.
///
/// The thresholds of the contexts are the defaults of T.87 §C.2.4.1.1.1, and a context is halved after 64
/// samples. For precisions below 8 bits a segment LSE states them, as there are decoders that take
/// others for the defaults; from 8 bits on, there is none.
///
/// # Memory
/// Beside the codestream, up to twice that as it grows, three lines of the image and one more for each
/// component, and a few KiB for the contexts. The codestream of an image of noise is longer than
/// its frame, and no sample takes more than 4 times its precision, or 30 bits for one below 8.
///
/// Where there is no room for that, the error is [`CodecError::FrameTooLarge`].
///
/// # Examples
/// ```
/// use dcmkit::codecs::{CodecRegistry, Compression, ImageFrames, PixelDescription};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_u16s(tags::ROWS, &[64])?;
/// image.set_u16s(tags::COLUMNS, &[64])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
/// image.set_u16s(tags::BITS_STORED, &[12])?;
/// image.set_u16s(tags::HIGH_BIT, &[11])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let description = PixelDescription::of(&image)?;
/// let frame: Vec<u8> = (0_u16..64 * 64).flat_map(|at| (at % 4096).to_le_bytes()).collect();
///
/// let syntax = uids::JPEGLS_LOSSLESS;
/// let codecs = CodecRegistry::new();
/// let encoded = codecs.encode(syntax, &frame, &description)?;
/// assert!(encoded.ratio() > 4.0);
/// assert_eq!(*encoded.compression(), Compression::Lossless);
/// // Where the description is as it was, the data set is too.
/// assert_eq!(encoded.description(), &description);
///
/// let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
/// image.insert(DataElement::encapsulated_pixel_data(pixels));
/// let frames = ImageFrames::of(&image, syntax, &codecs)?;
/// assert_eq!(frames.get(0)?.data(), frame);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// [`JpegLsDecoder`]: crate::codecs::JpegLsDecoder
/// [`CodecRegistry`]: crate::codecs::CodecRegistry
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct JpegLsEncoder;

impl JpegLsEncoder {
    /// The encoder.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Encoder for JpegLsEncoder {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        check_permitted(description).map_err(JpegLsError::from)?;
        check_native(frame, description)?;
        let samples = FrameSamples::of(frame, description).map_err(CodecError::unsupported)?;
        let of_encoded = described(description)?;

        let bits = description.bits_stored();
        let precision = u8::try_from(bits).unwrap_or(16);
        let Ok(coding) = Coding::new(&Presets::default(), precision, 0) else {
            // Not possible: the defaults are valid for each precision there is.
            return Err(JpegLsError::Precision {
                bits_allocated: description.bits_allocated(),
                bits_stored: bits,
            }
            .into());
        };

        let components = components(description);
        let size = (description.rows(), description.columns());
        let mut writer = Writer::new();
        writer.frame_header(marker::SOF55, precision, size, components);
        if bits < 8 {
            writer.segment(marker::LSE, &stated(&coding));
        }
        // NEAR is 0. ILV is 0 for one component, and 1, line-interleaved, for several. There is no point
        // transform (T.87 §C.2.3).
        writer.scan_header(components, [0, u8::from(components.len() > 1), 0]);
        scan(writer.codestream(), &samples, description, coding)?;
        Ok(Encoded::new(
            writer.finish(),
            of_encoded,
            Compression::Lossless,
        ))
    }

    fn is_lossy(&self) -> bool {
        false
    }
}

/// The parameters of a segment LSE that states the preset coding parameters of `coding` (T.87
/// §C.2.4.1.1).
fn stated(coding: &Coding) -> Vec<u8> {
    let [first, second, third] = coding.thresholds;
    let numbers = [coding.max, first, second, third, coding.reset];
    // All fit 16 bits.
    let numbers = numbers.map(|number| u16::try_from(number).unwrap_or(u16::MAX));
    std::iter::once(1)
        .chain(numbers.into_iter().flat_map(u16::to_be_bytes))
        .collect()
}

/// A component of a scan.
#[derive(Debug, Clone)]
struct Component {
    run: RunIndex,
    /// The line above the next one, with a sample more at both ends.
    above: Vec<u16>,
}

/// Adds the one scan of the frame, of all its components, line-interleaved, to `codestream`.
fn scan(
    codestream: &mut Vec<u8>,
    samples: &FrameSamples<'_>,
    description: &PixelDescription,
    coding: Coding,
) -> Result<(), CodecError> {
    let in_frame = usize::from(description.samples_per_pixel());
    let (rows, columns) = (
        usize::from(description.rows()),
        usize::from(description.columns()),
    );
    let by_plane = description.planar_configuration() == Some(PlanarConfiguration::ColorByPlane);
    let mask = u16::MAX >> (16 - description.bits_stored());

    let mut line = vec![0; columns + 2];
    let component = Component {
        run: RunIndex::default(),
        above: line.clone(),
    };
    let mut components = vec![component; in_frame];
    // A line of pixels, whose components are taken apart from here.
    let interleaved = in_frame > 1 && !by_plane;
    let mut pixels = vec![0_u16; if interleaved { columns * in_frame } else { 0 }];

    let mut coder = Coder::new(coding);
    let mut bits = BitWriter::new(codestream);
    for row in 0..rows {
        if interleaved {
            samples.read_stored(row * pixels.len(), &mut pixels);
        }
        for (nth, component) in components.iter_mut().enumerate() {
            let to = &mut line[1..=columns];
            if interleaved {
                for (to, pixel) in to.iter_mut().zip(pixels.chunks_exact(in_frame)) {
                    *to = pixel[nth];
                }
            } else {
                samples.read_stored((nth * rows + row) * columns, to);
            }
            for sample in to {
                // Only the bits stored are the sample, whatever a signed one has above them.
                *sample &= mask;
            }
            coder.line(
                &mut bits,
                &mut component.run,
                &mut component.above,
                &mut line,
            )?;
            std::mem::swap(&mut component.above, &mut line);
        }
    }
    bits.finish();
    Ok(())
}
