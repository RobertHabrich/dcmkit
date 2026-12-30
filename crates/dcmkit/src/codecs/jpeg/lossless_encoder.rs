//! The encoder of JPEG Lossless, Process 14 with selection value 1 (T.81 Annex H; PS3.5 §8.2.1).

use crate::codecs::decode::check_native;
use crate::codecs::jpeg::segments::marker;
use crate::codecs::jpeg::writer::{Component, Symbols, Writer};
use crate::codecs::{
    CodecError, Compression, Encoded, Encoder, FrameSamples, JpegError, PhotometricInterpretation,
    PixelDescription, PlanarConfiguration, SampleType,
};

/// The encoder of JPEG Lossless, Process 14 with selection value 1 (first-order prediction),
/// `1.2.840.10008.1.2.4.70`, our own implementation of ITU-T T.81 (PS3.5 §8.2.1). It is lossless: every
/// sample comes back. [`JpegDecoder`] is the way back.
///
/// Every [`CodecRegistry`] has it, for two transfer syntaxes: JPEG Lossless, Non-Hierarchical,
/// First-Order Prediction (`.4.70`), and JPEG Lossless, Non-Hierarchical (Process 14, `.4.57`), which
/// permits any selection value, the first among them. There is nothing to set: the codestream
/// is the same for both.
///
/// # What it takes
/// Frames of 8 or 16 bits allocated, with Bits Stored (0028,0101) from 2 to 16 at any High Bit
/// (0028,0102), and one of these Photometric Interpretations (0028,0004), the only ones PS3.5 Table
/// 8.2.1-2 permits for the lossless syntaxes:
/// - `MONOCHROME1` and `MONOCHROME2`, of unsigned or signed samples (Pixel Representation
///   (0028,0103));
/// - `PALETTE COLOR`, `RGB` and `YBR_FULL`, of unsigned samples, color-by-pixel or color-by-plane. No
///   color is converted: a sample comes back as it was.
///
/// Anything else is [`CodecError::Unsupported`], never a frame that is changed to fit: floating-point
/// samples are [`JpegError::FloatingPoint`], samples of other sizes than the precisions of 2 to 16 bits
/// in cells of 8 or 16 that T.81 §B.2.2 has are [`JpegError::Precision`] (1 bit is one of them, though
/// the table of the standard has it), and every other frame is [`JpegError::NotPermitted`]: signed
/// color samples and indices, `YBR_FULL_422`, `YBR_PARTIAL_*`, `YBR_ICT` and `YBR_RCT`, and
/// interpretations the standard does not define.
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
/// one scan, without restart intervals, and without the marker segments of JFIF or Adobe, which PS3.5
/// §8.2.1 recommends to leave out. The components of `RGB` have the identifiers `R`, `G` and `B`.
///
/// Each sample is predicted by the one to its left, and the first of a line by that above it; the very
/// first by half the range (T.81 §H.1.2.1, Table H.1). The differences are taken modulo 2^16, which
/// includes the difference 32768 with the category 16, that has no extra bits (T.81 §H.1.2.2).
///
/// The Huffman table is made for each frame, which takes nothing from the image and makes the
/// codestream shorter than that of T.81 Table K.3, which is for precisions of 8 bits and has no code
/// for the category 16. All components of a color frame share it.
///
/// # Memory
/// Beside the codestream, 4 bytes for each sample, up to twice that as the memory grows, and the
/// samples of two lines of the image. That is twice the length of a frame of 16-bit cells, or 4 times
/// that of one of 8, and where the codestream is as long as the frame, it takes its share as well.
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
/// let syntax = uids::JPEG_LOSSLESS_SV1;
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
/// [`JpegDecoder`]: crate::codecs::JpegDecoder
/// [`CodecRegistry`]: crate::codecs::CodecRegistry
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct JpegLosslessEncoder;

impl JpegLosslessEncoder {
    /// The encoder.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Encoder for JpegLosslessEncoder {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        check_permitted(description).map_err(CodecError::unsupported)?;
        check_native(frame, description)?;
        let samples = FrameSamples::of(frame, description).map_err(CodecError::unsupported)?;

        let bits = description.bits_stored();
        let allocated = if bits <= 8 { 8 } else { 16 };
        let of_encoded = description
            .clone()
            .with_samples(
                description.samples_per_pixel(),
                description.photometric_interpretation().clone(),
                Some(PlanarConfiguration::ColorByPixel),
            )?
            .with_cell(allocated, bits, bits - 1, description.sample_type())?;

        let in_frame = description.samples_per_pixel();
        let rgb = *description.photometric_interpretation() == PhotometricInterpretation::Rgb;
        let components: &[Component] = match (in_frame, rgb) {
            (1, _) => &GRAY,
            (_, true) => &RGB,
            _ => &YBR,
        };
        let size = (description.rows(), description.columns());
        let symbols = symbols(&samples, description, bits)?;
        let tables = symbols.tables();

        let mut writer = Writer::new();
        writer.frame_header(
            marker::SOF3,
            u8::try_from(bits).unwrap_or(16),
            size,
            components,
        );
        writer.huffman_table(0, 0, &tables[0]);
        // Ss is the selection value, Se is 0, and Ah and Al are 0, no point transform (T.81 Table B.3).
        writer.scan_header(components, [1, 0, 0]);
        writer.entropy_coded(&symbols, &tables)?;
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

/// Checks that the lossless syntaxes may hold a frame of `description` as it is, by PS3.5 Table
/// 8.2.1-2, and T.81 §B.2.2 for the precision.
fn check_permitted(description: &PixelDescription) -> Result<(), JpegError> {
    use PhotometricInterpretation::{Monochrome1, Monochrome2, PaletteColor, Rgb, YbrFull};
    let sample_type = description.sample_type();
    if let SampleType::Float | SampleType::Double = sample_type {
        return Err(JpegError::FloatingPoint);
    }
    let (allocated, bits_stored) = (description.bits_allocated(), description.bits_stored());
    if !matches!(allocated, 8 | 16) || !(2..=16).contains(&bits_stored) {
        return Err(JpegError::Precision {
            bits_allocated: allocated,
            bits_stored,
        });
    }
    let interpretation = description.photometric_interpretation();
    let permitted = match interpretation {
        Monochrome1 | Monochrome2 => description.samples_per_pixel() == 1,
        PaletteColor => description.samples_per_pixel() == 1 && sample_type == SampleType::Unsigned,
        Rgb | YbrFull => {
            description.samples_per_pixel() == 3 && sample_type == SampleType::Unsigned
        }
        _ => false,
    };
    if permitted {
        return Ok(());
    }
    Err(JpegError::NotPermitted {
        photometric_interpretation: interpretation.clone(),
        bits_stored,
        sample_type,
    })
}

const fn component(identifier: u8) -> Component {
    // Tq of the frame header and Ta of the scan header are 0 in a lossless process (T.81 Table B.2,
    // Table B.3). Td could be any of 0 to 3: all components sharing the table 0 is a choice.
    Component {
        identifier,
        sampling: (1, 1),
        destination: 0,
    }
}

const GRAY: [Component; 1] = [component(1)];
const YBR: [Component; 3] = [component(1), component(2), component(3)];
const RGB: [Component; 3] = [component(b'R'), component(b'G'), component(b'B')];

/// The category of each difference of the scan, in the one Huffman table (T.81 §H.1.2.2).
fn symbols(
    samples: &FrameSamples<'_>,
    description: &PixelDescription,
    bits: u16,
) -> Result<Symbols<1>, CodecError> {
    let components = usize::from(description.samples_per_pixel());
    let (rows, columns) = (
        usize::from(description.rows()),
        usize::from(description.columns()),
    );
    let by_plane = description.planar_configuration() == Some(PlanarConfiguration::ColorByPlane);
    let mask = u16::MAX >> (16 - bits);

    // Half the range predicts the first sample of the first line, and so the line "above" it (T.81
    // §H.1.2.1).
    let mut above = vec![1_u16 << (bits - 1); columns * components];
    let mut line = vec![0_u16; columns * components];
    let mut plane = vec![0_u16; if by_plane { columns } else { 0 }];
    let mut symbols = Symbols::new();
    for row in 0..rows {
        if by_plane {
            for component in 0..components {
                samples.read_stored((component * rows + row) * columns, &mut plane);
                let to = line.iter_mut().skip(component).step_by(components);
                for (to, sample) in to.zip(&plane) {
                    *to = *sample;
                }
            }
        } else {
            samples.read_stored(row * columns * components, &mut line);
        }
        symbols.reserve(line.len())?;
        for sample in &mut line {
            // Only the bits stored are the sample, whatever a signed one has above them.
            *sample &= mask;
        }
        for (at, sample) in line.iter().enumerate() {
            // The sample to the left, Ra, or for the first of a line the one above it, Rb (T.81
            // Table H.1, selection value 1).
            let prediction = if at >= components {
                line[at - components]
            } else {
                above[at]
            };
            let difference = i16::from_le_bytes(sample.wrapping_sub(prediction).to_le_bytes());
            symbols.push_number(0, 0, difference.into());
        }
        std::mem::swap(&mut above, &mut line);
    }
    Ok(symbols)
}
