//! JPEG (PS3.5 §8.2.1, Annex A.4.1), our own implementation of ITU-T T.81: so far the lossless
//! process 14.

mod bits;
mod error;
mod headers;
mod huffman;
mod lossless;
mod segments;

pub use error::JpegError;

use crate::codecs::decode::{allocatable, count, len};
use crate::codecs::jpeg::headers::{
    Frame, Scan, Tables, frame_header, lines_after_first_scan, number_of_lines,
};
use crate::codecs::jpeg::lossless::Pixels;
use crate::codecs::jpeg::segments::{Segments, marker};
use crate::codecs::{
    CodecError, CodestreamHeader, Contradiction, DecodeRequest, Decoded, Decoder,
    PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType,
};
use crate::dictionary::uids;

/// The decoder of JPEG, our own implementation of ITU-T T.81 (PS3.5 §8.2.1), for the transfer
/// syntaxes JPEG Lossless, Non-Hierarchical (Process 14), `1.2.840.10008.1.2.4.57`, and JPEG
/// Lossless, Non-Hierarchical, First-Order Prediction (Process 14, Selection Value 1),
/// `1.2.840.10008.1.2.4.70`.
///
/// It goes by the frame header of the codestream, not by the transfer syntax. It decodes the
/// lossless process with Huffman coding: every selection value, samples of 2 to 16 bits, any point
/// transform, up to 255 components, together in a scan or not, and restart intervals. A codestream
/// of another process, such as JPEG Baseline, is [`JpegError::Process`].
///
/// # The frame
/// Of a point transform, the result is what the encoder was left with: the lowest bits are 0. That
/// is the only loss, and one the encoder chose.
///
/// The size of the frame is the codestream's. The samples are the bits that were compressed, and
/// JPEG does not say what they are (PS3.5 §8.2.1). So the rest of the description is the data set's,
/// but for this:
/// - A color image is always color-by-pixel, Planar Configuration (0028,0006) 0, as PS3.5 §8.2.1
///   asks for.
/// - If the samples have fewer bits than High Bit (0028,0102) says, High Bit is that of the
///   codestream's precision, and Bits Stored (0028,0101) at most the precision. If the samples have
///   more, both stay, as they say which bits of the samples count, and where the sign of a signed
///   one is: many images have 12 bits stored, and were compressed with a precision of 16.
/// - Bits Allocated (0028,0100) stays unless the samples do not fit. It is then as many whole bytes
///   as they take, Bits Stored the precision, and High Bit that of the precision: samples of 12 bits
///   in cells declared as 8, 8 and 7 are returned as 16, 12 and 11.
/// - A frame labelled `YBR_FULL_422`, which a lossless codestream cannot be (PS3.5 Table 8.2.1-2),
///   but with complete components shares no chrominance samples. It is returned as `YBR_FULL`, and
///   reported as [`Contradiction::PhotometricInterpretation`].
///
/// A codestream with another number of components than Samples per Pixel (0028,0002) is
/// [`JpegError::ComponentCount`]: nothing says what they mean then. The marker segments of JFIF and
/// Adobe, which may, are not consulted, as PS3.5 §8.2.1 advises against.
///
/// # What is accepted
/// This does not follow T.81 but leaves the samples clear. It is read and reported, as
/// [`Contradiction::Other`] unless the list names another:
/// - a complete image without the marker EOI at its end;
/// - bytes after EOI, more than one of padding, and whole bytes of entropy-coded data after the
///   last sample of a scan or restart interval: [`Contradiction::Surplus`], that of all together;
/// - a selection value other than 1 in the transfer syntax that is for 1;
/// - parameters of a scan that have no meaning in a lossless process and are not 0;
/// - samples of more bits than the precision, as an encoder that extends the sign of a sample makes
///   them. They are as they were compressed, and in a cell that is too small without the top bits;
/// - the 16 bits `7FFF` (hexadecimal) after the code for a difference of 32768, where T.81 §H.1.2.2
///   has none, a known fault of some encoders. A scan is always read by T.81 first. Only if there
///   is no code for some bits then, or data is left unused before the next marker, the scan is read
///   once more without those bits. That is taken only if they follow every such code and the rest is
///   used exactly. So a codestream that follows T.81 is never read this way, whether it is complete
///   or was cut off. Data left where the codestream ends without a marker does not count, as a marker
///   that was cut off and the padding of the fragment look the same. An image with the fault for
///   which the data ends too early by T.81 is an error, as nothing tells it reliably from one that
///   was cut off;
/// - a scan that can be read exactly in both ways. Nothing in it tells which was meant. The samples
///   are those by T.81, and wrong if the encoder has the fault.
///
/// Not reported are Huffman tables that no lossless scan uses, a restart interval that is not of
/// whole rows but longer than the scan, components in a scan in another order than in the frame
/// header, a scan of several components with more than 10 samples in an MCU, which T.81 §B.2.3 does
/// not permit, and the lack of samples that only complete the last MCU and are beyond the image.
///
/// # Damaged codestreams
/// A codestream that ends too early, or in which another marker comes too early or a scan is missing,
/// is an error, unless [`with_missing_filled`](Self::with_missing_filled) asks for what there is.
/// Bits that are no Huffman code are always [`JpegError::InvalidCode`]: what follows them would be
/// invented.
///
/// Not every damage shows. JPEG has no checksum, and wrong bits that are valid codes give wrong
/// samples.
///
/// # Memory
/// Beside the frame it returns, decoding needs a few lines of samples of 16 bits, at most 3 MiB, and
/// 8 KiB for each of up to 4 Huffman tables. Without
/// [`with_missing_filled`](Self::with_missing_filled), it allocates the frame only for a codestream
/// long enough to hold it, at a bit for each sample.
///
/// # Examples
/// An image of 2 by 2 pixels, each of which differs from its prediction by 0:
/// ```
/// use dcmkit::codecs::{CodecRegistry, ImageFrames};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let codestream = vec![
///     0xFF, 0xD8, // start of image
///     0xFF, 0xC3, 0, 11, 8, 0, 2, 0, 2, 1, 1, 0x11, 0, // 8 bits, 2 lines, 2 columns
///     0xFF, 0xC4, 0, 20, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0 is a 0
///     0xFF, 0xDA, 0, 8, 1, 1, 0, 1, 0, 0, // selection value 1
///     0b0000_1111, // four differences, padded with 1
///     0xFF, 0xD9, // end of image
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
/// let frames = ImageFrames::of(&image, uids::JPEG_LOSSLESS_SV1, &codecs)?;
/// assert_eq!(frames.get(0)?.data(), [128; 4], "the first prediction is half the range");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JpegDecoder {
    missing_filled: bool,
}

impl JpegDecoder {
    /// The decoder, for which a frame that is not complete is an error.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            missing_filled: false,
        }
    }

    /// This decoder, but a frame that is not complete is decoded if `filled`: the samples it lacks
    /// are 0, and reported as [`Contradiction::Missing`]. Look at the
    /// [`contradictions`](crate::codecs::ImageFrame::contradictions) of a frame then, as a frame
    /// that is lost for the most part, or all of it but its header, is returned as well.
    ///
    /// Where the image has restart intervals, those after one that ends too early are decoded, as
    /// long as their markers are in sequence.
    ///
    /// It does not apply to a frame labelled `YBR_FULL_422`: only complete components show that it
    /// is `YBR_FULL`.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, JpegDecoder};
    /// use dcmkit::dictionary::uids;
    ///
    /// let lenient = JpegDecoder::new().with_missing_filled(true);
    /// let codecs = CodecRegistry::new()
    ///     .with_decoder(uids::JPEG_LOSSLESS, lenient)
    ///     .with_decoder(uids::JPEG_LOSSLESS_SV1, lenient);
    /// ```
    #[must_use]
    pub const fn with_missing_filled(mut self, filled: bool) -> Self {
        self.missing_filled = filled;
        self
    }
}

/// An error of the codec as the one its variant says it is in.
impl From<JpegError> for CodecError {
    fn from(error: JpegError) -> Self {
        match error {
            JpegError::Process { .. }
            | JpegError::Subsampled { .. }
            | JpegError::LinesRedefined { .. }
            | JpegError::ComponentCount { .. }
            | JpegError::SharedSamples { .. }
            | JpegError::FloatingPoint => Self::unsupported(error),
            _ => Self::malformed(error),
        }
    }
}

impl Decoder for JpegDecoder {
    /// The size, the number of components and the precision. Not the number of rows where the frame
    /// header leaves it to the end of the first scan (T.81 §B.2.5).
    fn header(&self, codestream: &[u8]) -> Result<CodestreamHeader, CodecError> {
        let mut segments = Segments::start(codestream)?;
        let frame = frame_header(&mut segments, &mut Tables::default())?;
        let header = CodestreamHeader::new()
            .with_columns(frame.columns.into())
            .with_samples_per_pixel(components(&frame))
            .with_bits_per_sample(frame.precision.into());
        Ok(match frame.lines {
            Some(lines) => header.with_rows(lines.into()),
            None => header,
        })
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let mut segments = Segments::start(codestream)?;
        let mut tables = Tables::default();
        let frame = frame_header(&mut segments, &mut tables)?;

        let mut found = Vec::new();
        let rows = match frame.lines {
            Some(lines) => lines,
            None => lines_after_first_scan(segments.clone())?,
        };
        let declared = request.description();
        if frame.lines.is_none() && rows != declared.rows() {
            found.push(Contradiction::Rows {
                declared: declared.rows(),
                codestream: rows.into(),
            });
        }
        let description = describe(&frame, rows, declared)?;
        let shared =
            *declared.photometric_interpretation() == PhotometricInterpretation::YbrFull422;
        if shared {
            found.push(Contradiction::PhotometricInterpretation {
                declared: PhotometricInterpretation::YbrFull422,
                codestream: PhotometricInterpretation::YbrFull,
            });
        }
        let fill = self.missing_filled && !shared;

        // Before anything is allocated: the library knew neither the rows of a DNL segment nor
        // that a 4:2:2 frame has three samples per pixel.
        let needed = description.native_frame_len()?;
        request.limits().check_frame(needed)?;
        let samples = u64::from(rows) * u64::from(frame.columns) * u64::from(components(&frame));
        if !fill && samples.div_ceil(8) > count(codestream.len() - segments.at()) {
            return Err(JpegError::CannotHold {
                samples,
                codestream_len: len(codestream),
            }
            .into());
        }
        let mut data = vec![0; allocatable(needed, isize::MAX.unsigned_abs())?];
        // Whole bytes, as Bits Allocated is at least the precision, which is at least 2.
        let cell = usize::from(description.bits_allocated() / 8);
        let mut pixels = Pixels {
            data: &mut data,
            rows: rows.into(),
            cell,
        };
        let sum = scans(&mut segments, &mut tables, &frame, &mut pixels, fill)?;

        found.extend(sum.contradictions(cell, frame.precision, request.transfer_syntax_uid()));
        Ok(found
            .into_iter()
            .fold(Decoded::new(data, description), Decoded::with_contradiction))
    }
}

/// The number of components of the frame, at most 255.
fn components(frame: &Frame) -> u16 {
    u16::try_from(frame.components.len()).unwrap_or(u16::MAX)
}

/// The description of the native frame of `rows` lines that decoding `frame` gives, where the data
/// set has that of `declared`.
fn describe(
    frame: &Frame,
    rows: u16,
    declared: &PixelDescription,
) -> Result<PixelDescription, CodecError> {
    let sample_type = declared.sample_type();
    if let SampleType::Float | SampleType::Double = sample_type {
        return Err(JpegError::FloatingPoint.into());
    }
    if components(frame) != declared.samples_per_pixel() {
        return Err(JpegError::ComponentCount {
            declared: declared.samples_per_pixel(),
            codestream: components(frame),
        }
        .into());
    }
    let mut components = frame.components.iter();
    let first = components.next().map(|component| component.sampling);
    if let Some(other) = components.find(|component| Some(component.sampling) != first) {
        return Err(JpegError::Subsampled {
            offset: other.sampling_at,
        }
        .into());
    }
    let interpretation = match declared.photometric_interpretation() {
        PhotometricInterpretation::YbrFull422 => PhotometricInterpretation::YbrFull,
        shared @ PhotometricInterpretation::YbrPartial422 => {
            return Err(JpegError::SharedSamples {
                photometric_interpretation: shared.clone(),
            }
            .into());
        }
        other => other.clone(),
    };

    let precision = u16::from(frame.precision);
    let (allocated, stored) = (declared.bits_allocated(), declared.bits_stored());
    let (allocated, stored, high_bit) = if precision > allocated {
        (precision.next_multiple_of(8), precision, precision - 1)
    } else if declared.high_bit() < precision {
        (allocated, stored, declared.high_bit())
    } else {
        (allocated, stored.min(precision), precision - 1)
    };
    Ok(declared
        .clone()
        .with_size(rows, frame.columns)?
        .with_samples(
            declared.samples_per_pixel(),
            interpretation,
            Some(PlanarConfiguration::ColorByPixel),
        )?
        .with_cell(allocated, stored, high_bit, sample_type)?)
}

/// What the scans of an image came to together.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is something found, and reported, by itself"
)]
struct Sum {
    /// Samples there are no data for.
    missing: u64,
    /// Bytes that are not used, without one after EOI.
    surplus: u64,
    no_end: bool,
    extra_bits: bool,
    ambiguous: bool,
    over_precision: bool,
    /// The first selection value that is not 1.
    predictor: Option<u8>,
    /// The first parameters Se and Ah that are not both 0.
    meaningless: Option<(u8, u8)>,
}

impl Sum {
    /// What to report of a frame with cells of `cell` bytes.
    fn contradictions(
        &self,
        cell: usize,
        precision: u8,
        transfer_syntax: &str,
    ) -> impl Iterator<Item = Contradiction> {
        let first_order = transfer_syntax == uids::JPEG_LOSSLESS_SV1;
        let predictor = self.predictor.filter(|_| first_order).map(|predictor| {
            format!("the codestream has the selection value {predictor}, and its transfer syntax is for 1")
        });
        let meaningless = self.meaningless.map(|(end, high)| {
            format!("the parameters Se and Ah of a lossless scan are {end} and {high}, not 0")
        });
        let extra_bits = self.extra_bits.then(|| {
            "16 bits follow the code for a difference of 32768, which T.81 does not have; they \
             are left out"
                .to_owned()
        });
        let ambiguous = self.ambiguous.then(|| {
            "the codestream can also be read with 16 bits left out after the code for a difference \
             of 32768; it is read by T.81"
                .to_owned()
        });
        let over_precision = self
            .over_precision
            .then(|| format!("samples have more bits than the precision of {precision}"));
        let no_end = self
            .no_end
            .then(|| "the codestream has no end of image (EOI)".to_owned());
        let missing = (self.missing > 0).then(|| Contradiction::Missing {
            len: self.missing * count(cell),
        });
        let surplus = (self.surplus > 0).then_some(Contradiction::Surplus { len: self.surplus });
        [
            predictor,
            meaningless,
            extra_bits,
            ambiguous,
            over_precision,
            no_end,
        ]
        .into_iter()
        .flatten()
        .map(Contradiction::Other)
        .chain(missing)
        .chain(surplus)
    }
}

/// Decodes the scans of `frame`, which follow in `segments`, into `pixels`, and reads up to the end
/// of the image. A scan that is missing, or a part of one, is an error unless `fill`ed.
fn scans(
    segments: &mut Segments<'_>,
    tables: &mut Tables,
    frame: &Frame,
    pixels: &mut Pixels<'_>,
    fill: bool,
) -> Result<Sum, JpegError> {
    let codestream = segments.codestream();
    let mut decoded = vec![false; frame.components.len()];
    let mut sum = Sum::default();
    let mut scans = 0_u32;
    // Where EOI is, `None` if the codestream ends without.
    let end = loop {
        let Some(marker) = segments.marker()? else {
            break None;
        };
        match marker.code {
            marker::EOI => break Some(marker.at),
            marker::SOS => {
                let Some(header) = segments.segment(marker)? else {
                    break None;
                };
                let scan = Scan::read(header, frame)?;
                for (place, _) in &scan.components {
                    if std::mem::replace(&mut decoded[*place], true) {
                        return Err(JpegError::RepeatedComponent {
                            component: frame.components[*place].id,
                            offset: count(marker.at),
                        });
                    }
                }
                let read = (frame, &*tables);
                let outcome = lossless::decode(segments, (&scan, marker.at), read, pixels, fill);
                scans += 1;
                let outcome = match outcome {
                    // The frame header may have announced more lines than there are.
                    Err(short @ JpegError::TooShort { .. }) if scans == 1 => {
                        redefined_lines(segments, frame)?;
                        return Err(short);
                    }
                    outcome => outcome?,
                };
                sum.missing += outcome.missing;
                sum.surplus += outcome.surplus;
                sum.extra_bits |= outcome.extra_bits;
                sum.ambiguous |= outcome.ambiguous;
                sum.over_precision |= outcome.over_precision;
                if scan.predictor != 1 {
                    sum.predictor.get_or_insert(scan.predictor);
                }
                if scan.meaningless != (0, 0) {
                    sum.meaningless.get_or_insert(scan.meaningless);
                }
                if scans == 1 {
                    redefined_lines(segments, frame)?;
                }
            }
            _ => {
                if tables.read(marker, segments)?.is_none() {
                    break None;
                }
            }
        }
    };

    let mut lacking = frame
        .components
        .iter()
        .zip(&decoded)
        .filter(|(_, there)| !**there);
    let complete = sum.missing == 0;
    let first = lacking.next().map(|(component, _)| component.id);
    if let Some(component) = first {
        if !fill {
            return Err(match end {
                Some(at) => JpegError::MissingComponent {
                    component,
                    offset: count(at),
                },
                None => JpegError::Truncated {
                    codestream_len: len(codestream),
                },
            });
        }
        sum.missing += count(1 + lacking.count()) * count(pixels.rows) * u64::from(frame.columns);
    }
    // Where samples are missing, that says it.
    sum.no_end = end.is_none() && complete && first.is_none();
    if end.is_some() {
        sum.surplus += count(codestream.len() - segments.at()).saturating_sub(1);
    }
    Ok(sum)
}

/// Reads the DNL segment, if `segments` has come to one, which is after the first scan.
fn redefined_lines(segments: &mut Segments<'_>, frame: &Frame) -> Result<(), JpegError> {
    let mut next = segments.clone();
    let Ok(Some(marker)) = next.marker() else {
        return Ok(());
    };
    if marker.code != marker::DNL {
        return Ok(());
    }
    let Some(parameters) = next.segment(marker)? else {
        return Ok(());
    };
    let redefined = number_of_lines(parameters)?;
    // One that has to be there was read before.
    if let Some(lines) = frame.lines
        && lines != redefined
    {
        return Err(JpegError::LinesRedefined {
            lines,
            redefined,
            offset: count(marker.at),
        });
    }
    *segments = next;
    Ok(())
}
