//! The encoder of JPEG Baseline (T.81 process 1, §F.1; PS3.5 §8.2.1).

use crate::codecs::color::ybr_of;
use crate::codecs::decode::check_native;
use crate::codecs::jpeg::dct::{END_OF_BLOCK, SIXTEEN_ZEROS, ZIGZAG};
use crate::codecs::jpeg::fdct::quantized;
use crate::codecs::jpeg::lines::{Lines, Strip};
use crate::codecs::jpeg::quantization;
use crate::codecs::jpeg::writer::Symbols;
use crate::codecs::markers::marker;
use crate::codecs::writer::{Component, Writer};
use crate::codecs::{
    CodecError, Compression, Encoded, Encoder, FrameSamples, JpegError, PhotometricInterpretation,
    PixelDescription, PlanarConfiguration, SampleType, to_rgb,
};

/// The encoder of JPEG Baseline (Process 1), `1.2.840.10008.1.2.4.50`, our own implementation of ITU-T
/// T.81 (PS3.5 §8.2.1), for samples of 8 bits. It is lossy. [`JpegDecoder`] is the way back.
///
/// Every [`CodecRegistry`] has it with the quality 90 and [`JpegColor::Ybr422`]. For other settings,
/// register one with those.
///
/// # What it takes
/// Frames of unsigned samples with 8 Bits Stored (0028,0101), in cells of any size and at any High Bit
/// (0028,0102) there, color-by-pixel or color-by-plane, with one of these Photometric Interpretations
/// (0028,0004):
/// - `MONOCHROME1` and `MONOCHROME2`, which stay as they are;
/// - `RGB`, `YBR_FULL` and `YBR_FULL_422`, of which [`JpegColor`] says what they become.
///
/// Floating-point samples are [`JpegError::FloatingPoint`], and any other frame is
/// [`JpegError::NotPermitted`], both in [`CodecError::Unsupported`]. That is so for `PALETTE COLOR`, whose
/// samples are indices and must not change, and for samples of fewer than 8 bits. The standard has only
/// 8 for this transfer syntax (PS3.5 Table 8.2.1-1).
/// `YBR_FULL_422` with Planar Configuration (0028,0006) 1, whose layout the standard does not define, is
/// [`SampleError::SharedByPlane`], in [`CodecError::Unsupported`] too.
///
/// # What it gives
/// The description of an encoded frame has 8 Bits Allocated, 8 Bits Stored, High Bit 7, and for color
/// Planar Configuration 0. The compression is [`Compression::Lossy`] with the method `ISO_10918_1` (PS3.3
/// §C.7.6.1.1.5.1), and [`EncodedFrame::ratio`] the ratio, by the native frame as it was given: in cells
/// of 16 bits, it counts twice as long as in those of 8.
///
/// Only integers are used, so a frame gives the same codestream on every platform. It has the frame in
/// one scan, without restart intervals and without the marker segments of JFIF, which PS3.5 §8.2.1
/// recommends to leave out, and of Adobe. The components of `RGB` have the identifiers `R`, `G` and `B`,
/// so that decoders that guess the color space do not take them for YCbCr.
///
/// The Huffman tables are made for each frame, which takes nothing from the image and makes the
/// codestream shorter than those that T.81 has as examples.
///
/// # Memory
/// Beside the codestream, 4 bytes for each coefficient that is not 0 after quantization, up to twice
/// that as the memory grows, and at most 10 MiB for some lines of the image. For photographs that is about the
/// length of a frame of 8-bit cells. For noise at the quality 100, where hardly a coefficient is 0, it
/// is 4 times that, and up to 8 as it grows. A frame in YCbCr that is encoded as [`JpegColor::Rgb`] is
/// converted as a whole first, to one with as many cells as it has samples.
///
/// Where there is no room for that, the error is [`CodecError::FrameTooLarge`].
///
/// # Examples
/// ```
/// use dcmkit::codecs::{
///     CodecRegistry, Compression, ImageFrames, JpegBaselineEncoder, JpegColor, PixelDescription,
/// };
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[3])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "RGB")?;
/// image.set_u16s(tags::PLANAR_CONFIGURATION, &[0])?;
/// image.set_u16s(tags::ROWS, &[64])?;
/// image.set_u16s(tags::COLUMNS, &[64])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// image.set_u16s(tags::BITS_STORED, &[8])?;
/// image.set_u16s(tags::HIGH_BIT, &[7])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let description = PixelDescription::of(&image)?;
/// let frame = [200, 120, 80].repeat(64 * 64);
///
/// let syntax = uids::JPEG_BASELINE8_BIT;
/// let encoder = JpegBaselineEncoder::new().with_quality(80)?.with_color(JpegColor::Ybr420);
/// let codecs = CodecRegistry::new().with_encoder(syntax, encoder);
/// let encoded = codecs.encode(syntax, &frame, &description)?;
/// assert!(encoded.ratio() > 10.0);
/// assert_eq!(*encoded.compression(), Compression::Lossy { method: "ISO_10918_1".into() });
///
/// // The attributes that describe the pixel data are those of the encoded frame now.
/// let interpretation = encoded.description().photometric_interpretation();
/// assert_eq!(interpretation.as_str(), "YBR_FULL_422");
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, interpretation.as_str())?;
/// let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
/// image.insert(DataElement::encapsulated_pixel_data(pixels));
///
/// let frames = ImageFrames::of(&image, syntax, &codecs)?;
/// let frame = frames.get(0)?;
/// assert_eq!(frame.description().photometric_interpretation().as_str(), "YBR_FULL");
/// assert_eq!(frame.data().len(), 64 * 64 * 3);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// [`JpegDecoder`]: crate::codecs::JpegDecoder
/// [`CodecRegistry`]: crate::codecs::CodecRegistry
/// [`EncodedFrame::ratio`]: crate::codecs::EncodedFrame::ratio
/// [`SampleError::SharedByPlane`]: crate::codecs::SampleError::SharedByPlane
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegBaselineEncoder {
    /// From 1 to 100.
    quality: u8,
    color: JpegColor,
}

/// What a [`JpegBaselineEncoder`] makes of a color frame. A grayscale one is not affected.
///
/// PS3.5 Table 8.2.1-1 permits `YBR_FULL_422` and `RGB` for JPEG Baseline, and not `YBR_FULL`. So there
/// is no YCbCr with chrominance for every pixel ("4:4:4"): [`Rgb`](Self::Rgb) is the way to keep the
/// color at full resolution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum JpegColor {
    /// YCbCr, two pixels of a row sharing their chrominance ("4:2:2"), which is what
    /// `YBR_FULL_422`, the Photometric Interpretation (0028,0004) of the result, says.
    ///
    /// `RGB` is converted by the equations of PS3.3 §C.7.6.3.1.2. `YBR_FULL` and `YBR_FULL_422` are
    /// encoded as they are, without a way through RGB. The chrominance is the mean of that of the two
    /// pixels.
    ///
    /// The samples of a native `YBR_FULL_422` frame are those of the first of two pixels, and in JPEG
    /// they are taken as in the middle between the two (PS3.3 §C.7.6.3.1.2). They are not
    /// resampled for that, so the chrominance is shown half a pixel to the right.
    #[default]
    Ybr422,
    /// YCbCr, four pixels in a square sharing their chrominance ("4:2:0"), for a shorter codestream.
    /// Else it is as [`Ybr422`](Self::Ybr422).
    ///
    /// The Photometric Interpretation of the result is `YBR_FULL_422` here too: there is no other term
    /// for it, and PS3.3 §C.7.6.3.1.2 calls that use of it inaccurate, but harmless.
    Ybr420,
    /// Red, green and blue, each at full resolution. The Photometric Interpretation of the result is
    /// `RGB`.
    ///
    /// It keeps the color best and gives the longest codestream, as nothing is made of what the three
    /// have in common (PS3.5 §8.2.1). `YBR_FULL` and `YBR_FULL_422` are converted as
    /// [`to_rgb`] does it.
    Rgb,
}

impl Default for JpegBaselineEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl JpegBaselineEncoder {
    /// The encoder with the quality 90 and [`JpegColor::Ybr422`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            quality: 90,
            color: JpegColor::Ybr422,
        }
    }

    /// This encoder with `quality`, from 1, the shortest codestream, to 100, the least loss.
    ///
    /// It is on the scale that most encoders of JPEG have: at 50, the quantization tables are the
    /// examples of T.81 §K.1. Below that, their elements are multiplied by 50 / `quality`, above by
    /// (100 - `quality`) / 50, so that at 100 they are all 1. That still is not lossless.
    ///
    /// Which quality is good enough for an image is not for the standard to say (PS3.5 §8.2.1), nor for
    /// this library.
    ///
    /// # Errors
    /// [`JpegError::Quality`] for any other number.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{JpegBaselineEncoder, JpegError};
    ///
    /// assert!(JpegBaselineEncoder::new().with_quality(100).is_ok());
    /// let error = JpegBaselineEncoder::new().with_quality(0).unwrap_err();
    /// assert_eq!(error, JpegError::Quality { quality: 0 });
    /// ```
    pub const fn with_quality(self, quality: u8) -> Result<Self, JpegError> {
        match quality {
            1..=100 => Ok(Self { quality, ..self }),
            _ => Err(JpegError::Quality { quality }),
        }
    }

    /// This encoder making `color` of a color frame.
    #[must_use]
    pub const fn with_color(self, color: JpegColor) -> Self {
        Self { color, ..self }
    }
}

/// Lossy Image Compression Method (0028,2114) of JPEG (PS3.3 §C.7.6.1.1.5.1).
const METHOD: &str = "ISO_10918_1";

impl Encoder for JpegBaselineEncoder {
    /// Quantizing the transform coefficients discards information (PS3.3 §C.7.6.1.1.5).
    fn is_lossy(&self) -> bool {
        true
    }

    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        use PhotometricInterpretation::{Rgb, YbrFull422};
        check_permitted(description).map_err(CodecError::unsupported)?;
        check_native(frame, description)?;
        let samples = FrameSamples::of(frame, description).map_err(CodecError::unsupported)?;

        let color = description.samples_per_pixel() > 1;
        let from = description.photometric_interpretation();
        let (interpretation, components) = match self.color {
            _ if !color => (from.clone(), &GRAY[..]),
            JpegColor::Ybr422 => (YbrFull422, &YBR_422[..]),
            JpegColor::Ybr420 => (YbrFull422, &YBR_420[..]),
            JpegColor::Rgb => (Rgb, &RGB[..]),
        };
        let of_encoded = description
            .clone()
            .with_samples(
                description.samples_per_pixel(),
                interpretation.clone(),
                Some(PlanarConfiguration::ColorByPixel),
            )?
            .with_cell(8, 8, 7, SampleType::Unsigned)?;

        let codestream = if interpretation == Rgb && *from != Rgb {
            let (rgb, of_rgb) = to_rgb(frame, description).map_err(CodecError::unsupported)?;
            let samples = FrameSamples::of(&rgb, &of_rgb).map_err(CodecError::unsupported)?;
            let lines = Lines::new(samples, &of_rgb, false, None);
            self.codestream(lines, &of_rgb, components)?
        } else {
            let convert = (*from == Rgb && interpretation != Rgb).then_some(ybr_of as fn(_) -> _);
            let lines = Lines::new(samples, description, *from == YbrFull422, convert);
            self.codestream(lines, description, components)?
        };
        let method = METHOD.into();
        Ok(Encoded::new(
            codestream,
            of_encoded,
            Compression::Lossy { method },
        ))
    }
}

/// Checks that JPEG Baseline may hold a frame of `description`, as it is or converted, by PS3.5 Table
/// 8.2.1-1.
fn check_permitted(description: &PixelDescription) -> Result<(), JpegError> {
    use PhotometricInterpretation::{Monochrome1, Monochrome2, Rgb, YbrFull, YbrFull422};
    let sample_type = description.sample_type();
    if let SampleType::Float | SampleType::Double = sample_type {
        return Err(JpegError::FloatingPoint);
    }
    let bits_stored = description.bits_stored();
    let interpretation = description.photometric_interpretation();
    let known = matches!(
        interpretation,
        Monochrome1 | Monochrome2 | Rgb | YbrFull | YbrFull422
    );
    if known && sample_type == SampleType::Unsigned && bits_stored == 8 {
        return Ok(());
    }
    Err(JpegError::NotPermitted {
        photometric_interpretation: interpretation.clone(),
        bits_stored,
        sample_type,
    })
}

const fn component(identifier: u8, sampling: (u8, u8), destination: u8) -> Component {
    Component {
        identifier,
        sampling,
        destination,
    }
}

// The components of each kind of image. The destination of the tables is 0 for luminance, which red,
// green and blue are taken as, and 1 for chrominance.
const GRAY: [Component; 1] = [component(1, (1, 1), 0)];
const YBR_422: [Component; 3] = [
    component(1, (2, 1), 0),
    component(2, (1, 1), 1),
    component(3, (1, 1), 1),
];
const YBR_420: [Component; 3] = [
    component(1, (2, 2), 0),
    component(2, (1, 1), 1),
    component(3, (1, 1), 1),
];
const RGB: [Component; 3] = [
    component(b'R', (1, 1), 0),
    component(b'G', (1, 1), 0),
    component(b'B', (1, 1), 0),
];

/// The Huffman tables there are: for DC and AC coefficients at the destination 0, then at 1.
const TABLES: usize = 4;

impl JpegBaselineEncoder {
    /// The codestream of the frame `lines` of the size `description` says, as `components`.
    fn codestream(
        self,
        lines: Lines<'_>,
        description: &PixelDescription,
        components: &[Component],
    ) -> Result<Vec<u8>, CodecError> {
        let size = (description.rows(), description.columns());
        let quantization = quantization::tables(self.quality);
        let symbols = symbols(lines, size, components, &quantization)?;
        let tables = symbols.tables();

        let mut writer = Writer::new();
        let last = components.iter().map(|component| component.destination);
        let last = last.max().unwrap_or(0);
        for (destination, table) in (0..=last).zip(&quantization) {
            writer.quantization_table(destination, ZIGZAG.map(|place| table[usize::from(place)]));
        }
        writer.frame_header(marker::SOF0, 8, size, components);
        for (destination, tables) in (0..=last).zip(tables.as_chunks::<2>().0) {
            for (class, table) in (0..).zip(tables) {
                writer.huffman_table(class, destination, table);
            }
        }
        // Ss, Se, and Ah and Al (T.81 Table B.3).
        writer.scan_header(components, [0, 63, 0]);
        writer.entropy_coded(&symbols, &tables)?;
        Ok(writer.finish())
    }
}

/// What the scan of all `components` has codes for (T.81 §A.2.3, §F.1.2).
fn symbols(
    mut lines: Lines<'_>,
    (rows, columns): (u16, u16),
    components: &[Component],
    quantization: &[[u8; 64]; 2],
) -> Result<Symbols<TABLES>, CodecError> {
    // The first component has a sample for each pixel in every case.
    let largest = components.first().map_or((1, 1), |first| first.sampling);
    let (across, down) = (usize::from(largest.0), usize::from(largest.1));
    let units = usize::from(columns).div_ceil(8 * across);
    let mut strip = Strip::new(components.len(), units * 8 * across, 8 * down);
    let blocks: usize = components
        .iter()
        .map(|component| usize::from(component.sampling.0 * component.sampling.1))
        .sum();

    let mut symbols = Symbols::new();
    let mut before = [0; 3];
    for first in (0..usize::from(rows)).step_by(8 * down) {
        lines.read(first, &mut strip);
        // A symbol for each coefficient at most: one that is 0 has none of its own, and the last one
        // has none after it.
        symbols.reserve(units * blocks * 64)?;
        for unit in 0..units {
            for ((number, component), before) in components.iter().enumerate().zip(&mut before) {
                let (horizontal, vertical) = component.sampling;
                let covered = (largest.0 / horizontal, largest.1 / vertical);
                let table = &quantization[usize::from(component.destination)];
                let (horizontal, vertical) = (usize::from(horizontal), usize::from(vertical));
                for line in 0..vertical {
                    for column in 0..horizontal {
                        let place = (unit * horizontal + column, line);
                        let each = (covered.0.into(), covered.1.into());
                        let samples = strip.block(number, place, each);
                        let block = quantized(&samples, covered.0 * covered.1, table);
                        add_block(&block, *before, component.destination, &mut symbols);
                        *before = block[0];
                    }
                }
            }
        }
    }
    Ok(symbols)
}

/// The symbols of a block after one of the same component with the DC coefficient `before` (T.81
/// §F.1.2.1, §F.1.2.2).
#[inline]
fn add_block(block: &[i32; 64], before: i32, destination: u8, symbols: &mut Symbols<TABLES>) {
    let (dc, ac) = (2 * destination, 2 * destination + 1);
    symbols.push_number(dc, 0, block[0] - before);
    let mut zeros = 0;
    for place in &ZIGZAG[1..] {
        let coefficient = block[usize::from(*place)];
        if coefficient == 0 {
            zeros += 1;
            continue;
        }
        while zeros > 15 {
            symbols.push(ac, SIXTEEN_ZEROS);
            zeros -= 16;
        }
        symbols.push_number(ac, zeros, coefficient);
        zeros = 0;
    }
    if zeros > 0 {
        symbols.push(ac, END_OF_BLOCK);
    }
}
