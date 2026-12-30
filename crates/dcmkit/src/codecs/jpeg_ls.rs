//! JPEG-LS (PS3.5 §8.2.3, Annex A.4.3), our own implementation of ITU-T T.87.

mod bit_writer;
mod bits;
mod coder;
mod color;
mod contexts;
mod encoder;
mod error;
mod headers;
mod lines;
mod parameters;
mod scan;

pub use encoder::JpegLsEncoder;
pub use error::JpegLsError;

use crate::codecs::decode::{allocatable, count, len, of_precision};
use crate::codecs::jpeg_ls::color::Inverse;
use crate::codecs::jpeg_ls::contexts::MOST_IN_BIT;
use crate::codecs::jpeg_ls::headers::{
    Frame, Interleave, Scan, Settings, frame_header, lines_after_first_scan, number_of_lines, size,
};
use crate::codecs::jpeg_ls::parameters::Coding;
use crate::codecs::jpeg_ls::scan::{Mode, Outcome, Pixels};
use crate::codecs::markers::{Segments, marker};
use crate::codecs::{
    CodecError, CodestreamHeader, Contradiction, DecodeRequest, Decoded, Decoder,
    PhotometricInterpretation, PixelDescription, SampleType,
};
use crate::dictionary::uids;

/// The decoder of JPEG-LS, our own implementation of ITU-T T.87 (PS3.5 §8.2.3), for two transfer
/// syntaxes:
/// - JPEG-LS Lossless, `1.2.840.10008.1.2.4.80`;
/// - JPEG-LS Near-Lossless, `1.2.840.10008.1.2.4.81`.
///
/// [`JpegLsEncoder`] is the way to the first of them.
///
/// It goes by the codestream, not by the transfer syntax, and decodes all of T.87 but mapping tables and
/// subsampled components: samples of 2 to 16 bits, scans of one component and of up to 4 that are line-
/// or sample-interleaved, with a parameter NEAR for each, preset coding parameters, restart intervals,
/// a point transform, and a size that a segment LSE or DNL states. A side of an image is at most 65535
/// all the same, as DICOM has no larger one.
///
/// # The frame
/// The size of the frame is the codestream's. The samples are the bits that were compressed, and
/// JPEG-LS does not say what they are (PS3.5 §8.2.3). So the rest of the description is the data set's,
/// but for this:
/// - A color image is always color-by-pixel, Planar Configuration (0028,0006) 0, as PS3.5 §8.2.3 asks
///   for. No color is converted: [`to_rgb`](crate::codecs::to_rgb) does that. But see below for the
///   transform of an encoder.
/// - A frame labelled `YBR_FULL_422` is returned as `YBR_FULL`, as each pixel has a sample of every
///   component, and that is reported as [`Contradiction::PhotometricInterpretation`].
/// - If the samples have fewer bits than High Bit (0028,0102) says, High Bit is that of the
///   codestream's precision, and Bits Stored (0028,0101) at most the precision.
/// - If they have more bits than Bits Stored, it depends. Where a scan is near-lossless and the samples
///   are unsigned, Bits Stored is the precision and High Bit one less, as the loss can carry a sample
///   past what it was before. Otherwise both stay, as they say which bits of the samples count, and
///   where the sign of a signed one is.
/// - Bits Allocated (0028,0100) stays unless the samples do not fit. It is then as many whole bytes as
///   they take, Bits Stored the precision, and High Bit that of the precision.
///
/// A codestream with another number of components than Samples per Pixel (0028,0002) is
/// [`JpegLsError::ComponentCount`]: nothing says what they mean then.
///
/// A lossless codestream gives the samples as they were before. In a near-lossless one, each is at most
/// NEAR away from that, and the same whoever decodes it (T.87 §A.4.4). Of a point transform, the result
/// is what the encoder was left with: the lowest bits are 0.
///
/// # A loss
/// A frame with a scan whose NEAR is above 0 is reported as compressed with a loss, as ISO 14495-1
/// ([`Decoded::loss`], PS3.3 §C.7.6.1.1.5.1), in either transfer syntax. One whose scans all have NEAR 0
/// is not.
///
/// # The color transforms of Hewlett-Packard
/// Some encoders transform the colors of an `RGB` image and say so in a segment APP8 that starts with
/// `mrfx`. Neither T.87 nor PS3.5 §8.2.3 has this, and a decoder that does not know it gives wrong
/// colors. The transforms 1, 2 and 3 are undone where three components of 8 or 16 bits are interleaved
/// in one scan and the data set labels them `RGB`, and that is reported as [`Contradiction::Other`]. In
/// any other case the segment is [`JpegLsError::ColorTransform`], unless it names the transform 0, which
/// is none. Of several segments before a scan the last one counts. One after a scan is an error too,
/// unless it repeats the transform that is undone or names 0. Other application segments are skipped,
/// that of a SPIFF header included.
///
/// # What is accepted
/// This does not follow T.87 but leaves the samples clear. It is read and reported, as
/// [`Contradiction::Other`] unless the list names another:
/// - a complete image without the marker EOI at its end;
/// - bytes after EOI, more than one of padding, and whole bytes of coded data after the last sample of a
///   scan or restart interval: [`Contradiction::Surplus`], that of all together;
/// - a byte `FF` at the end of coded data whose bits are used, without the byte that T.87 §A.1 has after
///   it;
/// - a near-lossless scan in the transfer syntax that is lossless. The other way round is permitted
///   (PS3.5 Annex A.4.3);
/// - a parameter Ah of a scan that is not 0;
/// - samples that a point transform gives more bits than the precision. In a cell that is too small they
///   are without the top bits.
///
/// Not reported are tables that no scan uses, those of JPEG included, padding bits that are not 0,
/// components in a scan in another order than in the frame header, and a restart interval that is longer
/// than the scan.
///
/// # Damaged codestreams
/// A codestream that ends too early, or in which another marker comes too early or a scan is missing, is
/// an error, unless [`with_missing_filled`](Self::with_missing_filled) asks for what there is. Bits that
/// are no code are always [`JpegLsError::InvalidCode`], and a run past the end of its line is
/// [`JpegLsError::RunTooLong`]: what follows them would be invented.
///
/// Not every damage shows. JPEG-LS has no checksum, and wrong bits that are valid codes give wrong
/// samples up to the end of the scan or restart interval.
///
/// # Memory
/// Beside the frame it returns, decoding needs two lines of the samples of a scan and about 12 KiB.
/// Without [`with_missing_filled`](Self::with_missing_filled), it allocates the frame only for a
/// codestream long enough to hold it. That is not much to ask: a run of equal samples takes a bit for up
/// to 32768 of them (T.87 §A.7.1), so each line takes a bit or two, in a sample-interleaved scan for all
/// its components together. A small codestream can be a large image, which the limit of
/// [`DecodeLimits`](crate::codecs::DecodeLimits) is for.
///
/// # Examples
/// The example of T.87 §H.3, an image of 4 by 4 pixels:
/// ```
/// use dcmkit::codecs::{CodecRegistry, ImageFrames};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let codestream = vec![
///     0xFF, 0xD8, // start of image
///     0xFF, 0xF7, 0, 11, 8, 0, 4, 0, 4, 1, 1, 0x11, 0, // 8 bits, 4 lines, 4 columns
///     0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 0, 0, // lossless, not interleaved
///     0xC0, 0x00, 0x00, 0x6C, 0x80, 0x20, 0x8E, 0x01, 0xC0, 0x00, 0x00, 0x57, 0x40, //
///     0x00, 0x00, 0x6E, 0xE6, 0x00, 0x00, 0x01, 0xBC, 0x18, 0x00, 0x00, 0x05, 0xD8, //
///     0x00, 0x00, 0x91, 0x60, //
///     0xFF, 0xD9, // end of image
/// ];
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_u16s(tags::ROWS, &[4])?;
/// image.set_u16s(tags::COLUMNS, &[4])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// image.set_u16s(tags::BITS_STORED, &[8])?;
/// image.set_u16s(tags::HIGH_BIT, &[7])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let pixels = EncapsulatedPixelData::new(vec![], vec![codestream]);
/// image.insert(DataElement::encapsulated_pixel_data(pixels));
///
/// let codecs = CodecRegistry::new();
/// let frames = ImageFrames::of(&image, uids::JPEGLS_LOSSLESS, &codecs)?;
/// assert_eq!(frames.get(0)?.data()[..8], [0, 0, 90, 74, 68, 50, 43, 205]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JpegLsDecoder {
    missing_filled: bool,
}

impl JpegLsDecoder {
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
    /// long as their markers are in sequence. Of a pixel whose colors are transformed, all samples are
    /// missing if one is.
    ///
    /// It does not apply to a frame labelled `YBR_FULL_422`: only complete components show that it is
    /// `YBR_FULL`.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, JpegLsDecoder};
    /// use dcmkit::dictionary::uids;
    ///
    /// let lenient = JpegLsDecoder::new().with_missing_filled(true);
    /// let codecs = CodecRegistry::new()
    ///     .with_decoder(uids::JPEGLS_LOSSLESS, lenient)
    ///     .with_decoder(uids::JPEGLS_NEAR_LOSSLESS, lenient);
    /// ```
    #[must_use]
    pub const fn with_missing_filled(mut self, filled: bool) -> Self {
        self.missing_filled = filled;
        self
    }
}

/// An error of the codec as the one its variant says it is in.
impl From<JpegLsError> for CodecError {
    fn from(error: JpegLsError) -> Self {
        match error {
            JpegLsError::NotJpegLs { .. }
            | JpegLsError::Subsampled { .. }
            | JpegLsError::MappingTable { .. }
            | JpegLsError::ColorTransform { .. }
            | JpegLsError::ComponentCount { .. }
            | JpegLsError::SharedSamples { .. }
            | JpegLsError::FloatingPoint
            | JpegLsError::NotPermitted { .. }
            | JpegLsError::Precision { .. } => Self::unsupported(error),
            _ => Self::malformed(error),
        }
    }
}

impl Decoder for JpegLsDecoder {
    /// The size, the number of components and the precision. Not the number of rows where a segment
    /// after the first scan states it (T.87 §C.2.2).
    fn header(&self, codestream: &[u8]) -> Result<CodestreamHeader, CodecError> {
        let mut segments = Segments::start(codestream).map_err(JpegLsError::from)?;
        let mut settings = Settings::default();
        let frame = frame_header(&mut segments, &mut settings)?;
        let size = size(segments, &settings, &frame)?;
        let header = CodestreamHeader::new()
            .with_columns(size.columns)
            .with_samples_per_pixel(components(&frame))
            .with_bits_per_sample(frame.precision.into());
        Ok(match size.lines {
            Some(lines) => header.with_rows(lines),
            None => header,
        })
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let mut segments = Segments::start(codestream).map_err(JpegLsError::from)?;
        let mut settings = Settings::default();
        let frame = frame_header(&mut segments, &mut settings)?;
        let stated = size(segments.clone(), &settings, &frame)?;
        let rows = match stated.lines {
            Some(lines) => lines,
            None => lines_after_first_scan(segments.clone())?,
        };
        let columns = stated.columns;
        let (Ok(height), Ok(width)) = (u16::try_from(rows), u16::try_from(columns)) else {
            return Err(CodecError::ImageSize { rows, columns });
        };

        let mut found = Vec::new();
        let declared = request.description();
        if stated.lines.is_none() && height != declared.rows() {
            found.push(Contradiction::Rows {
                declared: declared.rows(),
                codestream: rows,
            });
        }
        // Whether there is a loss, the scan headers say. It changes nothing of the size.
        let description = describe(&frame, (height, width), declared, false)?;
        let shared =
            *declared.photometric_interpretation() == PhotometricInterpretation::YbrFull422;
        if shared {
            found.push(Contradiction::PhotometricInterpretation {
                declared: PhotometricInterpretation::YbrFull422,
                codestream: PhotometricInterpretation::YbrFull,
            });
        }
        let fill = self.missing_filled && !shared;

        // Before anything is allocated: the library knew neither the rows that are stated after the
        // first scan nor that a frame labelled as 4:2:2 has three samples per pixel.
        let needed = description.native_frame_len()?;
        request.limits().check_frame(needed)?;
        let coded = count(codestream.len() - segments.at());
        if !fill && least_bits(&frame, rows, columns).div_ceil(8) > coded {
            return Err(JpegLsError::CannotHold {
                samples: u64::from(rows) * u64::from(columns) * u64::from(components(&frame)),
                codestream_len: len(codestream),
            }
            .into());
        }
        let mut data = vec![0; allocatable(needed, isize::MAX.unsigned_abs())?];
        // Whole bytes, as Bits Allocated is at least the precision, which is at least 2.
        let cell = usize::from(description.bits_allocated() / 8);
        let mut pixels = Pixels {
            data: &mut data,
            rows: height.into(),
            columns: width.into(),
            cell,
        };
        let labelled = declared.photometric_interpretation();
        let image = Image {
            frame: &frame,
            is_rgb: *labelled == PhotometricInterpretation::Rgb,
            fill,
        };
        let sum = image.scans(&mut segments, settings, &mut pixels)?;

        let description = describe(&frame, (height, width), declared, sum.near.is_some())?;
        found.extend(sum.contradictions(cell, frame.precision, request.transfer_syntax_uid()));
        let frame = found
            .into_iter()
            .fold(Decoded::new(data, description), Decoded::with_contradiction);
        // The samples are up to NEAR off, whichever transfer syntax the data set has (PS3.3
        // §C.7.6.1.1.5.1 has ISO 14495-1 for this).
        Ok(if sum.near.is_some() {
            frame.with_loss("ISO_14495_1")
        } else {
            frame
        })
    }
}

/// The number of components of the frame, at most 255.
fn components(frame: &Frame) -> u16 {
    u16::try_from(frame.components.len()).unwrap_or(u16::MAX)
}

/// The fewest bits that an image of `rows` lines of `columns` samples takes. Every line of a component
/// takes at least one, or two if it is longer than what a bit can stand for: what is the longest run
/// there is a code of (T.87 §A.7.1). A sample outside a run takes one as well. The components of a
/// sample-interleaved scan, at most four, share their runs (T.87 §B.3), so that these are the bits of
/// all together.
fn least_bits(frame: &Frame, rows: u32, columns: u32) -> u64 {
    const MOST_IN_SCAN: usize = 4;
    let scans = frame.components.len().div_ceil(MOST_IN_SCAN);
    u64::from(rows) * u64::from(columns.div_ceil(MOST_IN_BIT)) * count(scans)
}

/// The description of the native frame of this size that decoding `frame` gives, where the data set has
/// that of `declared`. `lossy` is whether samples can be other than they were.
fn describe(
    frame: &Frame,
    size: (u16, u16),
    declared: &PixelDescription,
    lossy: bool,
) -> Result<PixelDescription, CodecError> {
    if let SampleType::Float | SampleType::Double = declared.sample_type() {
        return Err(JpegLsError::FloatingPoint.into());
    }
    if components(frame) != declared.samples_per_pixel() {
        return Err(JpegLsError::ComponentCount {
            declared: declared.samples_per_pixel(),
            codestream: components(frame),
        }
        .into());
    }
    if let Some(offset) = frame.other_sampling {
        return Err(JpegLsError::Subsampled { offset }.into());
    }
    let interpretation = match declared.photometric_interpretation() {
        PhotometricInterpretation::YbrFull422 => PhotometricInterpretation::YbrFull,
        shared @ PhotometricInterpretation::YbrPartial422 => {
            return Err(JpegLsError::SharedSamples {
                photometric_interpretation: shared.clone(),
            }
            .into());
        }
        other => other.clone(),
    };
    let precision = frame.precision.into();
    Ok(of_precision(
        declared,
        size,
        interpretation,
        precision,
        lossy,
    )?)
}

/// What the scans of an image came to together.
#[derive(Debug, Default)]
struct Sum {
    /// Samples there are no data for.
    missing: u64,
    /// Bytes that are not used, without one after EOI.
    surplus: u64,
    no_end: bool,
    unstuffed: bool,
    over_precision: bool,
    /// The largest parameter NEAR, if one is not 0.
    near: Option<u8>,
    /// The first parameter Ah that is not 0.
    meaningless: Option<u8>,
    transform: Option<Inverse>,
}

impl Sum {
    /// Adds what the scan with this header came to.
    fn add(&mut self, scan: &Scan, outcome: Outcome) {
        self.missing += outcome.missing;
        self.surplus += outcome.surplus;
        self.unstuffed |= outcome.unstuffed;
        self.over_precision |= outcome.over_precision;
        if scan.near > 0 {
            self.near = self.near.max(Some(scan.near));
        }
        if scan.high != 0 {
            self.meaningless.get_or_insert(scan.high);
        }
    }

    /// What to report of a frame with samples of `precision` bits in cells of `cell` bytes.
    fn contradictions(
        &self,
        cell: usize,
        precision: u8,
        transfer_syntax: &str,
    ) -> impl Iterator<Item = Contradiction> {
        let lossless = transfer_syntax == uids::JPEGLS_LOSSLESS;
        let near = self.near.filter(|_| lossless).map(|near| {
            format!(
                "the codestream is near-lossless, its samples up to {near} off, and its transfer \
                 syntax is lossless"
            )
        });
        let transform = self.transform.map(|transform| {
            format!(
                "the codestream has the color transform {} of Hewlett-Packard, which T.87 does not \
                 have; it is undone",
                transform.number()
            )
        });
        let meaningless = self
            .meaningless
            .map(|high| format!("the parameter Ah of a scan is {high}, not 0"));
        let over_precision = self
            .over_precision
            .then(|| format!("samples have more bits than the precision of {precision}"));
        let unstuffed = self.unstuffed.then(|| {
            "coded data ends with the byte FF without the one that T.87 has after it".to_owned()
        });
        let no_end = self
            .no_end
            .then(|| "the codestream has no end of image (EOI)".to_owned());
        let missing = (self.missing > 0).then(|| Contradiction::Missing {
            len: self.missing * count(cell),
        });
        let surplus = (self.surplus > 0).then_some(Contradiction::Surplus { len: self.surplus });
        [
            near,
            transform,
            meaningless,
            over_precision,
            unstuffed,
            no_end,
        ]
        .into_iter()
        .flatten()
        .map(Contradiction::Other)
        .chain(missing)
        .chain(surplus)
    }
}

/// The image whose scans are decoded.
struct Image<'f> {
    frame: &'f Frame,
    /// Whether the data set labels it `RGB`.
    is_rgb: bool,
    /// Whether what is missing is no error.
    fill: bool,
}

impl Image<'_> {
    /// Decodes the scans that follow in `segments` into `pixels`, after what stated `settings`, and
    /// reads up to the end of the image. A scan that is missing, or a part of one, is an error unless
    /// it is to be filled.
    fn scans(
        &self,
        segments: &mut Segments<'_>,
        mut settings: Settings,
        pixels: &mut Pixels<'_>,
    ) -> Result<Sum, JpegLsError> {
        let codestream = segments.codestream();
        // At most 65535.
        let [rows, columns] =
            [pixels.rows, pixels.columns].map(|size| u32::try_from(size).unwrap_or(u32::MAX));
        let mut decoded = vec![false; self.frame.components.len()];
        let mut sum = Sum::default();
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
                    settings.check_size(rows, columns)?;
                    let scan = Scan::read(header, self.frame)?;
                    let first = !decoded.contains(&true);
                    for place in &scan.places {
                        if std::mem::replace(&mut decoded[*place], true) {
                            return Err(JpegLsError::RepeatedComponent {
                                component: self.frame.components[*place],
                                offset: count(marker.at),
                            });
                        }
                    }
                    let coding = settings.coding(&scan, self.frame)?;
                    let mode = Mode {
                        transform: self.transform(&settings, &scan, &coding)?,
                        restart_interval: settings.restart_interval,
                        coding,
                    };
                    sum.transform = sum.transform.or(mode.transform);
                    let of = (&scan, self.frame);
                    let outcome = scan::decode(segments, of, &mode, pixels, self.fill);
                    if first && matches!(outcome, Ok(_) | Err(JpegLsError::TooShort { .. })) {
                        // The frame header may have announced more lines than there are.
                        redefined_lines(segments, rows)?;
                    }
                    sum.add(&scan, outcome?);
                }
                _ => {
                    if settings.read(marker, segments)?.is_none() {
                        break None;
                    }
                    if let Some(transform) = &settings.transform
                        && decoded.contains(&true)
                    {
                        transform.check_after(sum.transform)?;
                    }
                }
            }
        };
        settings.check_size(rows, columns)?;

        let components = self.frame.components.iter().zip(&decoded);
        let lacking: Vec<u8> = components
            .filter_map(|(component, there)| (!there).then_some(*component))
            .collect();
        if let Some(component) = lacking.first()
            && !self.fill
        {
            return Err(match end {
                Some(at) => JpegLsError::MissingComponent {
                    component: *component,
                    offset: count(at),
                },
                None => JpegLsError::Truncated {
                    codestream_len: len(codestream),
                },
            });
        }
        sum.missing += count(lacking.len()) * u64::from(rows) * u64::from(columns);
        // Where samples are missing, that says it.
        sum.no_end = end.is_none() && sum.missing == 0;
        if end.is_some() {
            sum.surplus += count(codestream.len() - segments.at()).saturating_sub(1);
        }
        Ok(sum)
    }

    /// The color transform to undo in `scan`, if there is one: for the images that are known to be
    /// coded alike by all who write it.
    fn transform(
        &self,
        settings: &Settings,
        scan: &Scan,
        coding: &Coding,
    ) -> Result<Option<Inverse>, JpegLsError> {
        let Some(transform) = &settings.transform else {
            return Ok(None);
        };
        let precision = self.frame.precision;
        let applies = self.is_rgb
            && scan.places == [0, 1, 2]
            && scan.interleave != Interleave::None
            && self.frame.components.len() == 3
            && self.frame.vertical == 1
            && matches!(precision, 8 | 16)
            && coding.max == (1 << precision) - 1
            && scan.low == 0;
        transform.inverse(applies)
    }
}

/// Reads the DNL segment, if `segments` has come to one, which is after the first scan of an image of
/// `lines`.
fn redefined_lines(segments: &mut Segments<'_>, lines: u32) -> Result<(), JpegLsError> {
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
    if redefined != lines {
        return Err(JpegLsError::SizeRedefined {
            dimension: "the number of lines Y",
            stated: lines,
            redefined,
            offset: count(marker.at),
        });
    }
    *segments = next;
    Ok(())
}
