//! The encoder of JPEG 2000 without a loss (T.800; PS3.5 §8.2.4).
//!
//! It goes the way of the decoder back: from the samples to the coefficients ([`wavelet`](super::wavelet)),
//! from these to the data of the code blocks ([`block_encoder`](super::block_encoder)), and from these to the
//! packets ([`packet_writer`](super::packet_writer)).

use crate::codecs::decode::{allocatable, check_native, reserve};
use crate::codecs::encode::described;
use crate::codecs::jpeg2000::MOST_BITS;
use crate::codecs::jpeg2000::block_encoder::BlockEncoder;
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::headers::{SOD_LEN, SOT_LEN, Style, marker};
use crate::codecs::jpeg2000::packet_writer::{self, Block, PacketBand};
use crate::codecs::jpeg2000::samples::transform;
use crate::codecs::jpeg2000::structure::{Area, Band, Level};
use crate::codecs::jpeg2000::wavelet::{Lines, analyze};
use crate::codecs::{
    CodecError, Compression, Encoded, Encoder, FrameSamples, Jpeg2000Error,
    PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType,
};

/// The encoder of JPEG 2000 Part 1 without a loss, `1.2.840.10008.1.2.4.90`, our own implementation of ITU-T
/// T.800 (PS3.5 §8.2.4): every sample comes back. [`Jpeg2000Decoder`] is the way back.
///
/// Every [`CodecRegistry`] has it for the transfer syntax JPEG 2000 Image Compression (Lossless Only). JPEG
/// 2000 Image Compression (`.4.91`), which permits a loss, has no encoder. There is nothing to set.
///
/// # What it takes
/// Frames with Bits Stored (0028,0101) from 1 to 16 at any High Bit (0028,0102), and one of these Photometric
/// Interpretations (0028,0004), as PS3.5 Table 8.2.4-1 permits them:
/// - `MONOCHROME1` and `MONOCHROME2`, of unsigned or signed samples (Pixel Representation (0028,0103)), in
///   cells of 1, 8, 16, 24, 32 or 40 bits (Bits Allocated (0028,0100)). So the 1-bit pixels of a segmentation
///   can be encoded;
/// - `PALETTE COLOR`, of unsigned samples, in cells of 8 or 16 bits;
/// - `RGB` and `YBR_FULL`, of unsigned samples, in cells of 8, 16, 24, 32 or 40 bits, color-by-pixel or
///   color-by-plane.
///
/// Anything else is [`CodecError::Unsupported`], never a frame that is changed to fit: floating-point samples
/// are [`Jpeg2000Error::FloatingPoint`], samples of other sizes are [`Jpeg2000Error::SampleSize`], also those
/// of 17 to 38 bits, which the table permits and the decoder does not take either, and every other frame is
/// [`Jpeg2000Error::NotPermitted`]: signed color samples and indices, `YBR_FULL_422`, `YBR_PARTIAL_*`, and
/// interpretations the standard does not define. `YBR_RCT` and `YBR_ICT` are refused as well: no native frame
/// can have them (PS3.5 §8.2), so the label is wrong, and what the samples are is not known.
///
/// # What it gives
/// **Color.** An `RGB` frame is encoded with the reversible multiple component transformation (T.800 §G.2), and
/// the description of the encoded one says `YBR_RCT`, as PS3.5 §8.2.4 asks for. That goes into the data set.
/// The decoder undoes the transformation, and returns `RGB`. The other interpretations stay, `YBR_FULL` too,
/// whose components are encoded as they are.
///
/// **Samples.** The precision of the codestream is Bits Stored. A sample is the Bits Stored bits of its cell
/// that end at High Bit, and what the other bits of the cell hold does not matter (see [`FrameSamples`]). So
/// the description of an encoded frame has Bits Stored as it was, Bits Allocated 8 for up to 8 bits and else
/// 16, but 1 for a frame of 1-bit cells, High Bit one less than Bits Stored, Pixel Representation as it was,
/// and for color Planar Configuration 0. A frame in other cells comes back with the same samples in those: that
/// is what [`Encoded::description`] says, and what is to go into the data set. The compression is
/// [`Compression::Lossless`].
///
/// **The codestream.** Only integers are used, so a frame gives the same codestream on every platform. It is
/// that alone, without a JP2 file around it: one tile in one part, one layer, the reversible wavelet
/// transformation with 5 decomposition levels, or fewer if a side of the image is below 32, code blocks of 64 by
/// 64, precincts of the largest size, no optional marker, and the packets by resolution level first. Every bit
/// of the coefficients is in it.
///
/// # Memory
/// Beside the codestream, 4 bytes for each sample of a component, or of all three for `RGB`, and up to twice the
/// length of the codestream, as it is put together. Noise gets longer: to
/// about 1.1 times the bits of its samples at 8 and 16 bits stored, and to about 1.7 times at 1 bit.
///
/// For a frame of single bits, 4 bytes a sample are 32 times the frame. Decoding one takes as much, which is
/// over the default [`DecodeLimits`](crate::codecs::DecodeLimits) for one of over 500 million pixels.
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
/// let frame: Vec<u8> = (0_u8..64).flat_map(|row| [row, 2 * row, 200].repeat(64)).collect();
///
/// let syntax = uids::JPEG2000_LOSSLESS;
/// let codecs = CodecRegistry::new();
/// let encoded = codecs.encode(syntax, &frame, &description)?;
/// assert!(encoded.ratio() > 10.0);
/// assert_eq!(*encoded.compression(), Compression::Lossless);
///
/// // The transformation of the colors is a part of how the image is encoded.
/// let now = encoded.description().photometric_interpretation();
/// assert_eq!(now.as_str(), "YBR_RCT");
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, now.as_str())?;
///
/// let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
/// image.insert(DataElement::encapsulated_pixel_data(pixels));
/// let frames = ImageFrames::of(&image, syntax, &codecs)?;
/// let decoded = frames.get(0)?;
/// assert_eq!(decoded.data(), frame);
/// assert_eq!(decoded.description().photometric_interpretation().as_str(), "RGB");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// [`Jpeg2000Decoder`]: crate::codecs::Jpeg2000Decoder
/// [`CodecRegistry`]: crate::codecs::CodecRegistry
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Jpeg2000Encoder;

impl Jpeg2000Encoder {
    /// The encoder.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Encoder for Jpeg2000Encoder {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        let precision = check_permitted(description)?;
        check_native(frame, description)?;
        let samples = FrameSamples::of(frame, description).map_err(CodecError::unsupported)?;
        let image = Image {
            samples: &samples,
            description,
            precision,
            transformed: *description.photometric_interpretation()
                == PhotometricInterpretation::Rgb,
        };
        Ok(Encoded::new(
            image.codestream()?,
            image.described()?,
            Compression::Lossless,
        ))
    }

    fn is_lossy(&self) -> bool {
        false
    }
}

/// Checks that JPEG 2000 may hold a frame of `description` as it is, by PS3.5 Table 8.2.4-1, and gives its
/// Bits Stored.
fn check_permitted(description: &PixelDescription) -> Result<u8, Jpeg2000Error> {
    use PhotometricInterpretation::{Monochrome1, Monochrome2, PaletteColor, Rgb, YbrFull};
    let sample_type = description.sample_type();
    if let SampleType::Float | SampleType::Double = sample_type {
        return Err(Jpeg2000Error::FloatingPoint);
    }
    let (bits_allocated, bits_stored) = (description.bits_allocated(), description.bits_stored());
    let interpretation = description.photometric_interpretation();
    let is_unsigned = sample_type == SampleType::Unsigned;
    let (is_permitted, cells): (_, &[u16]) = match interpretation {
        Monochrome1 | Monochrome2 => (true, &[1, 8, 16, 24, 32, 40]),
        PaletteColor => (is_unsigned, &[8, 16]),
        Rgb | YbrFull => (is_unsigned, &[8, 16, 24, 32, 40]),
        _ => (false, &[]),
    };
    let samples = if let Rgb | YbrFull = interpretation {
        3
    } else {
        1
    };
    if !is_permitted || description.samples_per_pixel() != samples {
        return Err(Jpeg2000Error::NotPermitted {
            photometric_interpretation: interpretation.clone(),
            bits_stored,
            sample_type,
        });
    }
    match u8::try_from(bits_stored) {
        Ok(precision @ 1..=MOST_BITS) if cells.contains(&bits_allocated) => Ok(precision),
        _ => Err(Jpeg2000Error::SampleSize {
            photometric_interpretation: interpretation.clone(),
            bits_allocated,
            bits_stored,
        }),
    }
}

/// The most decomposition levels. More make hardly any image smaller.
const MOST_LEVELS: u8 = 5;

/// The guard bits (T.800 Equation E-2) of an image whose components have so many bits, with the one that the
/// color transformation adds.
///
/// A component of `bits` bits has values up to 2^(`bits` - 1) in magnitude: a sample less half its range, or a
/// difference of two samples of one bit less. By the exponents of T.800 Equation E-10, a coefficient then has
/// room for `bits` + G - 1 bits in the lowest subband, one more in those that are high-pass on one side, and two
/// more in those that are so on both.
///
/// How much a coefficient can be is the sum of the magnitudes of the filter that makes it of the samples, times
/// the greatest one of these. For 5 levels that is at most 2.92 in the lowest subband, 4.82 and 7.96, where two
/// guard bits have room for 4, 8 and 16. The transformation rounds each of its steps, by which a coefficient can
/// be up to 22, 33 and 50 more. From 6 bits on there is room for that in what is left. Below, there are as many
/// guard bits more as there are bits fewer, so that there is as much room as for 6.
const fn guard_bits(bits: u8) -> u8 {
    if bits < 6 { 8 - bits } else { 2 }
}

/// The pixels of a color image that are read at once.
const PIXELS: usize = 512;

/// A frame to encode.
struct Image<'f> {
    samples: &'f FrameSamples<'f>,
    description: &'f PixelDescription,
    /// Bits Stored, from 1 to 16.
    precision: u8,
    /// Whether the colors are transformed (T.800 §G.2).
    transformed: bool,
}

/// How the image is cut, which is the same for each component.
struct Cut {
    area: Area,
    /// The resolution levels, from the lowest one on.
    levels: Vec<Level>,
    /// The code blocks of a component in the levels before each one, and in all.
    first_blocks: Vec<usize>,
}

impl Cut {
    fn of(description: &PixelDescription) -> Self {
        let sides = [description.columns(), description.rows()];
        let area = Area::of_image(sides);
        let [width, height] = sides;
        // As many as leave no side below one sample.
        let levels = width.min(height).max(1).ilog2();
        let levels = u8::try_from(levels).unwrap_or(u8::MAX).min(MOST_LEVELS);
        let style = Style::reversible(levels);
        let levels = (0..=levels).map(|resolution| Level::of(&area, &style, resolution));
        let levels: Vec<Level> = levels.collect();
        let mut first_blocks = vec![0];
        let mut blocks = 0;
        for level in &levels {
            blocks += usize::try_from(level.blocks()).unwrap_or(usize::MAX);
            first_blocks.push(blocks);
        }
        Self {
            area,
            levels,
            first_blocks,
        }
    }
}

/// The code blocks of all components, in the order that they are encoded in, which is that of the packets but
/// that the resolution levels of a component follow each other, and their data.
#[derive(Default)]
struct Coded {
    blocks: Vec<Block>,
    data: Vec<u8>,
}

impl Image<'_> {
    /// The description of the encoded frame.
    fn described(&self) -> Result<PixelDescription, CodecError> {
        let mut description = described(self.description)?;
        if self.description.bits_allocated() == 1 {
            description = description.with_cell(1, 1, 0, self.description.sample_type())?;
        }
        if self.transformed {
            description = description.with_samples(
                self.description.samples_per_pixel(),
                PhotometricInterpretation::YbrRct,
                Some(PlanarConfiguration::ColorByPixel),
            )?;
        }
        Ok(description)
    }

    fn components(&self) -> u16 {
        self.description.samples_per_pixel()
    }

    /// The most bits of a component once the colors are transformed: the transformation adds one to `Y1` and
    /// `Y2` only (T.800 §G.2.1).
    const fn bits(&self) -> u8 {
        self.precision + self.transformed as u8
    }

    /// The exponent of a subband (T.800 Equation E-10). The one QCD states it for all components, so that `Y0`
    /// of a transformed image has the bit too that only `Y1` and `Y2` need.
    fn exponent(&self, band: &Band) -> u8 {
        self.bits() + u8::from(band.high[0]) + u8::from(band.high[1])
    }

    /// The most bit planes that a coefficient of a subband has (T.800 Equation E-2).
    fn most_planes(&self, band: &Band) -> u8 {
        self.exponent(band) + guard_bits(self.bits()) - 1
    }

    fn codestream(&self) -> Result<Vec<u8>, CodecError> {
        let cut = Cut::of(self.description);
        // Nothing here grows but by the size of the frame, so that only the memory there is bounds it.
        let mut budget = Budget::new(usize::MAX);
        let coded = self.coded(&cut, &mut budget)?;

        let mut packets = Vec::new();
        // The headers of the packets take a few bytes for each code block.
        reserve(
            &mut packets,
            coded.data.len() + 16 * (coded.blocks.len() + 32),
        )?;
        self.headers(&cut, &mut packets);
        let start = packets.len() - (SOT_LEN + SOD_LEN);
        for (resolution, level) in cut.levels.iter().enumerate() {
            for component in 0..usize::from(self.components()) {
                self.packets(
                    &cut,
                    (resolution, level),
                    component,
                    &coded,
                    &mut packets,
                    &mut budget,
                )?;
            }
        }
        // With a length of 0, the part goes up to the end of the codestream (T.800 §A.4.2). One that has more
        // than 32 bits is too long for a fragment, but that is not for a codec to say.
        let len = u32::try_from(packets.len() - start).unwrap_or(0);
        if let Some(to) = packets.get_mut(start + 6..start + 10) {
            to.copy_from_slice(&len.to_be_bytes());
        }
        packets.extend([0xFF, marker::EOC]);
        Ok(packets)
    }

    /// Encodes the code blocks of all components.
    fn coded(&self, cut: &Cut, budget: &mut Budget) -> Result<Coded, CodecError> {
        let sides = cut.area.sides();
        let len = allocatable(cut.area.len(), usize::MAX)?;
        let mut lines = Lines::new(sides, budget)?;
        let mut blocks = BlockEncoder::new();
        let mut coded = Coded::default();
        let of_component = cut.first_blocks.last().copied().unwrap_or(0);
        reserve(
            &mut coded.blocks,
            of_component * usize::from(self.components()),
        )?;

        // Those that are transformed together are there at once, and any others one after the other.
        let together = if self.transformed { 3 } else { 1 };
        let mut planes: Vec<Vec<i32>> = Vec::new();
        for _ in 0..together {
            planes.push(budget.list(len, 0)?);
        }
        for first in (0..usize::from(self.components())).step_by(together) {
            for (component, plane) in (first..).zip(&mut planes) {
                self.load(component, sides, plane);
            }
            if let [red, green, blue] = &mut planes[..] {
                transform([red, green, blue]);
            }
            for plane in &mut planes {
                for level in cut.levels.iter().skip(1).rev() {
                    analyze(plane, sides[0], &level.area, &mut lines);
                }
                self.code(cut, plane, &mut blocks, &mut coded)?;
            }
        }
        Ok(coded)
    }

    /// Puts the samples of a component into `plane`, the unsigned ones less half their range (T.800 §G.1.1).
    fn load(&self, component: usize, [width, height]: [usize; 2], plane: &mut [i32]) {
        let components = usize::from(self.components());
        let by_plane =
            self.description.planar_configuration() == Some(PlanarConfiguration::ColorByPlane);
        let shift = if self.description.sample_type() == SampleType::Signed {
            0
        } else {
            1 << (self.precision - 1)
        };
        if components == 1 || by_plane {
            self.samples.read_stored(component * width * height, plane);
            for sample in plane {
                *sample -= shift;
            }
            return;
        }
        let mut pixels = [0_i32; 3 * PIXELS];
        for (number, plane) in plane.chunks_mut(PIXELS).enumerate() {
            let (pixels, _) = pixels.split_at_mut(plane.len() * components);
            self.samples
                .read_stored(number * PIXELS * components, pixels);
            for (sample, pixel) in plane.iter_mut().zip(pixels.chunks_exact(components)) {
                *sample = pixel[component] - shift;
            }
        }
    }

    /// Encodes the code blocks of a component, whose coefficients are in `plane`.
    fn code(
        &self,
        cut: &Cut,
        plane: &[i32],
        encoder: &mut BlockEncoder,
        coded: &mut Coded,
    ) -> Result<(), CodecError> {
        let stride = cut.area.sides()[0];
        for level in &cut.levels {
            for precinct in level.precincts.places() {
                for band in level.bands() {
                    for cell in band.blocks_of(precinct).places() {
                        let area = band.block(cell);
                        let [column, row] = level.corner(band, &area);
                        let from = plane.get(row * stride + column..).unwrap_or_default();
                        let start = coded.data.len();
                        let mut block = Block {
                            start,
                            len: 0,
                            planes: 0,
                        };
                        if let Some(found) = encoder.encode(from, stride, area.sides(), band.high) {
                            if found.planes > self.most_planes(band) {
                                // Not possible, by what `guard_bits` says.
                                return Err(Jpeg2000Error::SampleSize {
                                    photometric_interpretation: self
                                        .description
                                        .photometric_interpretation()
                                        .clone(),
                                    bits_allocated: self.description.bits_allocated(),
                                    bits_stored: self.description.bits_stored(),
                                }
                                .into());
                            }
                            reserve(&mut coded.data, found.data.len())?;
                            coded.data.extend_from_slice(found.data);
                            block.planes = found.planes;
                            // At most a few bytes for each of 4096 coefficients.
                            block.len = u32::try_from(found.data.len()).unwrap_or(u32::MAX);
                        }
                        coded.blocks.push(block);
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds the packets of a resolution level of a component: one for each precinct.
    fn packets(
        &self,
        cut: &Cut,
        (resolution, level): (usize, &Level),
        component: usize,
        coded: &Coded,
        packets: &mut Vec<u8>,
        budget: &mut Budget,
    ) -> Result<(), CodecError> {
        let first = |level: usize| cut.first_blocks.get(level).copied().unwrap_or(0);
        let start = component * first(cut.levels.len()) + first(resolution);
        let mut blocks = coded.blocks.get(start..).unwrap_or_default();
        for precinct in level.precincts.places() {
            let mut bands = Vec::with_capacity(3);
            let mut len = 0;
            for band in level.bands() {
                let sides = band.blocks_of(precinct).sides();
                let (of_band, rest) = blocks
                    .split_at_checked(sides[0] * sides[1])
                    .unwrap_or_default();
                blocks = rest;
                len += of_band
                    .iter()
                    .map(|block| block.len as usize)
                    .sum::<usize>();
                bands.push(PacketBand {
                    // At most 512: a precinct has 2 to the power of 15 samples a side.
                    sides: sides.map(|side| u32::try_from(side).unwrap_or(u32::MAX)),
                    blocks: of_band,
                    most_planes: self.most_planes(band),
                });
            }
            reserve(packets, len)?;
            packet_writer::write(packets, &bands, &coded.data, budget)?;
        }
        Ok(())
    }

    /// The main header and that of the one tile-part, whose length is still 0 (T.800 Annex A).
    fn headers(&self, cut: &Cut, to: &mut Vec<u8>) {
        to.extend([0xFF, marker::SOC]);
        let mut segment = |marker: u8, content: &[&[u8]]| {
            let len: usize = content.iter().map(|part| part.len()).sum();
            to.extend([0xFF, marker]);
            // It counts itself, and is far from its limit.
            to.extend(u16::try_from(2 + len).unwrap_or(u16::MAX).to_be_bytes());
            to.extend(content.iter().copied().flatten());
        };
        let components = self.components();
        let is_signed = self.description.sample_type() == SampleType::Signed;
        let size = [self.description.columns(), self.description.rows()];
        let size = size.map(|side| u32::from(side).to_be_bytes()).concat();
        // The capabilities, which are those of Part 1. The image and its one tile start at 0. A component is
        // sampled at each pixel.
        let component = [(self.precision - 1) | (u8::from(is_signed) << 7), 1, 1];
        segment(
            marker::SIZ,
            &[
                &[0; 2],
                &size,
                &[0; 8],
                &size,
                &[0; 8],
                &components.to_be_bytes(),
                &component.repeat(components.into()),
            ],
        );
        // No precincts and no optional markers; the order by layer and resolution level, one layer, and the
        // color transformation; code blocks of 64 by 64, no mode, and the reversible transformation.
        let levels = u8::try_from(cut.levels.len() - 1).unwrap_or(MOST_LEVELS);
        let color = u8::from(self.transformed);
        segment(marker::COD, &[&[0, 0, 0, 1, color], &[levels, 4, 4, 0, 1]]);
        // No quantization.
        let bands = cut.levels.iter().flat_map(Level::bands);
        let exponents: Vec<u8> = bands.map(|band| self.exponent(band) << 3).collect();
        segment(marker::QCD, &[&[guard_bits(self.bits()) << 5], &exponents]);
        // The first tile, with a length that comes later, the first part of one.
        segment(marker::SOT, &[&[0, 0], &[0; 4], &[0, 1]]);
        to.extend([0xFF, marker::SOD]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The most that the coefficients of one line can be in magnitude, for samples of up to 1, in the
    /// low-pass and the high-pass subband after so many levels: the sums of the magnitudes of the filters, which
    /// are those of T.800 §F.4.8.1 without rounding, one after the other.
    fn gains(levels: usize) -> [f64; 2] {
        let filter = |before: &[f64], taps: &[f64], step: usize| -> Vec<f64> {
            let mut all = vec![0.0; before.len() + (taps.len() - 1) * step];
            for (at, tap) in taps.iter().enumerate() {
                for (one, sum) in before.iter().zip(&mut all[at * step..]) {
                    *sum += one * tap;
                }
            }
            all
        };
        let (mut low, mut high) = (vec![1.0], vec![1.0]);
        for level in 0..levels {
            high = filter(&low, &[-0.5, 1.0, -0.5], 1 << level);
            low = filter(&low, &[-0.125, 0.25, 0.75, 0.25, -0.125], 1 << level);
        }
        [low, high].map(|filter| filter.iter().map(|tap| tap.abs()).sum())
    }

    /// The bound at [`guard_bits`], for every number of levels and of bits.
    // Covers: REQ-CODEC-0008
    #[test]
    fn a_coefficient_fits_its_bit_planes() {
        // Rounding takes up to a half off a high-pass coefficient, and off a low-pass one as much and a half of
        // that. So it does by columns, and then by rows, where that is filtered as well.
        let after = |before: f64, high: usize| [1.5, 2.0][high] * before + [0.75, 0.5][high];
        let rounded = |across: usize, down: usize| after([0.75, 0.5][down], across);
        for levels in 0..=usize::from(MOST_LEVELS) {
            let gain = |levels: usize, across: usize, down: usize| {
                gains(levels)[across] * gains(levels)[down]
            };
            for [across, down] in [[0, 0], [1, 0], [0, 1], [1, 1]] {
                if levels == 0 && across + down > 0 {
                    continue;
                }
                // What rounding does in a level is filtered by those after it.
                let mut rounding = if levels > 0 {
                    rounded(across, down)
                } else {
                    0.0
                };
                for left in 1..levels {
                    rounding += rounded(0, 0) * gain(left, across, down);
                }
                let greatest = gain(levels, across, down);
                let (stated, most) = [(2.92, 22.0), (4.82, 33.0), (7.96, 50.0)][across + down];
                assert!(
                    greatest <= stated && rounding <= most,
                    "{greatest}, {rounding}"
                );
                for bits in 1..=MOST_BITS + 1 {
                    let exponent = bits + u8::try_from(across + down).unwrap();
                    let planes = exponent + guard_bits(bits) - 1;
                    let coefficient = f64::from(1_u32 << (bits - 1)) * greatest + rounding;
                    assert!(
                        coefficient < f64::from(1_u32 << planes),
                        "{bits} bits, {levels} levels, {across} {down}: {coefficient}"
                    );
                }
            }
        }
        // In three bits of a QCD segment (T.800 Table A.28).
        assert!((1..=MOST_BITS + 1).all(|bits| (2..8).contains(&guard_bits(bits))));
    }

    /// The samples of the greatest coefficients there can be: for one in the middle of each subband, those at
    /// one end of the range or the other, as the sign of the filter has them.
    // Covers: REQ-CODEC-0008
    #[test]
    fn the_greatest_coefficients_fit_their_bit_planes() {
        const SIDE: usize = 128;
        if cfg!(miri) {
            return;
        }
        let area = Area::of_image([128; 2]);
        let line = Area::of_image([128, 1]);
        let style = Style::reversible(5);
        let done = |samples: &mut [i32], one_line: bool| {
            let whole = if one_line { &line } else { &area };
            let mut lines = Lines::new([SIDE; 2], &mut Budget::new(usize::MAX)).unwrap();
            for resolution in (1..=5).rev() {
                let level = Level::of(whole, &style, resolution);
                analyze(samples, SIDE, &level.area, &mut lines);
            }
        };
        // The filter of each coefficient of a line, by what a line with one sample that is not 0 gives. The
        // number is so large that rounding does not matter.
        let filters: Vec<Vec<i32>> = (0..SIDE)
            .map(|at| {
                let mut samples = vec![0; SIDE];
                samples[at] = 1 << 24;
                // Of one row, whose columns are of one sample at an even place, which stays.
                done(&mut samples, true);
                samples
            })
            .collect();
        for bits in [1, 2, 3, 4, 5, 6, 8, 12, 16, 17] {
            for resolution in 0..=5 {
                let level = Level::of(&area, &style, resolution);
                for band in level.bands() {
                    let [column, row] = level.corner(band, &band.area);
                    let [width, height] = band.area.sides();
                    let [column, row] = [column + width / 2, row + height / 2];
                    let (least, greatest) = (-(1 << (bits - 1)), (1 << (bits - 1)) - 1);
                    for flipped in [false, true] {
                        let mut samples = Vec::new();
                        for down in &filters {
                            for across in &filters {
                                let is_up = (down[row] < 0) == (across[column] < 0);
                                samples.push(if is_up == flipped { least } else { greatest });
                            }
                        }
                        done(&mut samples, false);
                        let found = samples[row * SIDE + column].unsigned_abs();
                        let exponent = u32::from(bits) + u32::try_from(band.gain()).unwrap();
                        let planes = exponent + u32::from(guard_bits(bits)) - 1;
                        assert!(
                            found < 1 << planes,
                            "{bits} bits: {found} in {planes} planes"
                        );
                        // It is what the bound is of, and not anything small. The range of few bits is lopsided.
                        assert!(bits < 4 || found >= 1 << (bits - 1), "{bits} bits: {found}");
                    }
                }
            }
        }
    }
}
