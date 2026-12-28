//! RLE Lossless (PS3.5 §8.2.2, Annex A.4.2, Annex G).

use crate::codecs::decode::{check_native, len};
use crate::codecs::{
    CodecError, CodestreamHeader, Compression, Contradiction, DecodeRequest, Decoded, Decoder,
    Encoded, Encoder, PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType,
};

/// The codec of RLE Lossless (`1.2.840.10008.1.2.5`), our own implementation of PS3.5 Annex G.
///
/// A codestream is a header of 64 bytes and up to 15 segments: one for each byte of a cell of Bits
/// Allocated, the most significant first, of each sample of a pixel. So it holds cells of any
/// number of whole bytes, as long as these are at most 15 for a pixel, and pixels of one sample of
/// 1 bit, which take a byte each there, padded with zeros (PS3.5 Annex G.2).
///
/// # Reading
/// The description of a frame is that of the data set, its Planar Configuration (0028,0006)
/// included: the segments are always color-by-plane, and the samples are put in the order it asks
/// for. What does not follow the standard but leaves the samples clear is read:
/// - A run can go on from one row to the next.
/// - What a segment has after its last byte, more than one of padding, is ignored and reported as
///   [`Contradiction::Surplus`], that of all segments together. If a run goes over the end of the
///   segment's size, the rest of the run counts as well.
/// - Of a pixel of 1 bit, the least significant bit of its byte counts. If one of the others is not
///   0, that is reported as [`Contradiction::Other`].
/// - A frame in several fragments, which the transfer syntax does not permit (PS3.5 Annex A.4.2),
///   is put together.
/// - Bytes between the header and the first segment, and offsets of segments that are not used, are
///   ignored.
/// - A frame labelled `YBR_FULL_422`, which RLE cannot be (PS3.5 Table 8.2.2-1), but with complete
///   segments for all three samples shares no chrominance samples. It is returned as `YBR_FULL`,
///   with three samples for each pixel, and reported as
///   [`Contradiction::PhotometricInterpretation`].
///
/// A segment that ends before the frame does is [`RleLosslessError::TooShort`], unless
/// [`with_missing_filled`](Self::with_missing_filled) asks for what there is. A frame labelled
/// `YBR_RCT`, `YBR_ICT` or `YBR_PARTIAL_420`, which cannot be RLE either, is refused, as native
/// pixel data cannot have those
/// ([`PixelDescriptionError::NotNative`](crate::codecs::PixelDescriptionError::NotNative)).
///
/// # Writing
/// The codestream follows PS3.5 Annex G.3.1: no run crosses a row, and three or more equal bytes
/// are a replicate run. A frame that PS3.5 Table 8.2.2-1 does not permit is
/// [`RleLosslessError::NotPermitted`], as one of 32 bits allocated or of signed color samples. The
/// table is for the Photometric Interpretations the standard defines; with another, the frame can
/// be all that fits 15 segments.
///
/// # Memory
/// Decoding needs none beside the frame it returns. Without
/// [`with_missing_filled`](Self::with_missing_filled), it allocates the frame only for a codestream
/// long enough to hold it, at least a 64th as long.
///
/// Encoding needs that of one row, at most 64 KiB, beside the codestream. That has the header of 64
/// bytes, and in each segment at most Columns and a 128th of Columns, rounded up, for each row, and
/// one byte of padding. So it can be longer than the frame, and of pixels of 1 bit about eight times
/// as long.
///
/// Where there is no room for a frame or a codestream, the error is [`CodecError::FrameTooLarge`].
/// On a 32-bit target that is so for a decoded frame of over 2 GiB. A codestream can be refused
/// there from about 1 GiB on, as its memory at least doubles each time it grows.
///
/// # Large images of 1-bit pixels
/// [`DecodeLimits`](crate::codecs::DecodeLimits) bounds a codestream by the size of the decoded
/// frame, at twice [`max_frame_len`](crate::codecs::DecodeLimits::max_frame_len) and 1 MiB, and one
/// of 1-bit pixels that do not compress is about eight times as long as its frame. So such a frame
/// can be [`CodecError::FrameTooLarge`] although it is itself within the limit. Where that happens,
/// raise the limit: five times the length of the decoded frame is enough for whatever this codec
/// writes. With the default limit, it takes a frame of more than 60 MiB, 500 million pixels.
///
/// # Examples
/// ```
/// use dcmkit::codecs::{CodecRegistry, ImageFrames, PixelDescription};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_u16s(tags::ROWS, &[2])?;
/// image.set_u16s(tags::COLUMNS, &[100])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// image.set_u16s(tags::BITS_STORED, &[8])?;
/// image.set_u16s(tags::HIGH_BIT, &[7])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
///
/// let codecs = CodecRegistry::new();
/// let description = PixelDescription::of(&image)?;
/// let encoded = codecs.encode(uids::RLE_LOSSLESS, &[7; 200], &description)?;
/// assert_eq!(encoded.fragments()[0][64..], [157, 7, 157, 7], "each row is 100 times a 7");
///
/// let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
/// image.insert(DataElement::encapsulated_pixel_data(pixels));
/// let frames = ImageFrames::of(&image, uids::RLE_LOSSLESS, &codecs)?;
/// assert_eq!(frames.get(0)?.data(), [7; 200]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RleLossless {
    missing_filled: bool,
}

/// What [`RleLossless`] puts into a [`CodecError`]. Segments are counted from 1, as in PS3.5
/// Annex G.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RleLosslessError {
    /// The codestream ends within its header of 64 bytes: in [`CodecError::Malformed`].
    #[error("the codestream has {actual} bytes, and its header alone takes 64")]
    Header {
        /// The bytes there are.
        actual: u64,
    },

    /// The header states another number of segments than a pixel of the data set has bytes: in
    /// [`CodecError::Malformed`].
    #[error("the codestream has {actual} segments, and a pixel of the data set takes {expected}")]
    SegmentCount {
        /// Samples per Pixel (0028,0002) times the bytes of Bits Allocated (0028,0100).
        expected: u32,
        /// The number of segments by the header.
        actual: u32,
    },

    /// A segment starts within the header: in [`CodecError::Malformed`].
    #[error("segment {segment} starts at byte {offset}, within the header of 64")]
    OffsetInHeader {
        /// The segment.
        segment: u32,
        /// Its offset by the header.
        offset: u32,
    },

    /// A segment starts before the one it follows: in [`CodecError::Malformed`].
    #[error("segment {segment} starts at byte {offset}, before the one it follows at {previous}")]
    OffsetOrder {
        /// The segment.
        segment: u32,
        /// Its offset by the header.
        offset: u32,
        /// That of the segment before it.
        previous: u32,
    },

    /// A segment starts after the end of the codestream: in [`CodecError::Malformed`].
    #[error("segment {segment} starts at byte {offset} of a codestream of {codestream_len}")]
    OffsetPastEnd {
        /// The segment.
        segment: u32,
        /// Its offset by the header.
        offset: u32,
        /// The bytes of the codestream.
        codestream_len: u64,
    },

    /// A segment ends before the frame does: in [`CodecError::Malformed`].
    #[error("segment {segment} decodes to {actual} bytes, not {needed}")]
    TooShort {
        /// The first segment that does.
        segment: u32,
        /// The bytes it has to decode to: one for each pixel.
        needed: u64,
        /// The bytes it decodes to.
        actual: u64,
    },

    /// A pixel takes more bytes than there can be segments: in [`CodecError::Unsupported`].
    #[error("a pixel takes {needed} segments, and RLE has at most 15")]
    TooManySegments {
        /// Samples per Pixel (0028,0002) times the bytes of Bits Allocated (0028,0100).
        needed: u32,
    },

    /// The pixels have several samples of 1 bit: in [`CodecError::Unsupported`].
    #[error("pixels of {samples_per_pixel} samples of 1 bit are not supported")]
    SeveralBits {
        /// Samples per Pixel (0028,0002).
        samples_per_pixel: u16,
    },

    /// The frame to decode is labelled with an interpretation in which pixels share samples, and
    /// which has no counterpart where they do not: `YBR_PARTIAL_422`. In
    /// [`CodecError::Unsupported`].
    #[error("RLE cannot be {photometric_interpretation}, in which pixels share samples")]
    SharedSamples {
        /// Photometric Interpretation (0028,0004).
        photometric_interpretation: PhotometricInterpretation,
    },

    /// PS3.5 Table 8.2.2-1 does not permit the frame to encode: in [`CodecError::Unsupported`].
    #[error(
        "RLE is not permitted for {photometric_interpretation} with {bits_allocated} bits \
         allocated and {} samples (PS3.5 Table 8.2.2-1)",
        if *.sample_type == SampleType::Signed { "signed" } else { "unsigned" }
    )]
    NotPermitted {
        /// Photometric Interpretation (0028,0004).
        photometric_interpretation: PhotometricInterpretation,
        /// Bits Allocated (0028,0100).
        bits_allocated: u16,
        /// What the samples are, by Pixel Representation (0028,0103).
        sample_type: SampleType,
    },

    /// The frame to encode has floating-point samples: in [`CodecError::Unsupported`].
    #[error("floating-point pixel data cannot be encapsulated (PS3.5 Annex A.4)")]
    FloatingPoint,
}

/// The most segments there can be (PS3.5 Annex G.5).
const MAX_SEGMENTS: u32 = 15;

/// The length of the header: the number of segments, and 15 offsets (PS3.5 Annex G.5).
const HEADER_LEN: usize = 64;

/// The most bytes one byte of a segment can stand for: a replicate run is 2 bytes for up to 128.
const MAX_EXPANSION: usize = 64;

/// The longest run (PS3.5 Annex G.3.1).
const MAX_RUN: usize = 128;

impl RleLossless {
    /// The codec, for which a frame that is not complete is an error.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            missing_filled: false,
        }
    }

    /// This codec, but a frame that is not complete is decoded if `filled`: what its segments lack
    /// is 0, and reported as [`Contradiction::Missing`]. Look at the
    /// [`contradictions`](crate::codecs::ImageFrame::contradictions) of a frame then, as a frame
    /// that is lost for the most part is returned as well.
    ///
    /// It does not apply to a frame labelled `YBR_FULL_422`: only complete segments show that it is
    /// `YBR_FULL`.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, RleLossless};
    /// use dcmkit::dictionary::uids;
    ///
    /// let lenient = RleLossless::new().with_missing_filled(true);
    /// let codecs = CodecRegistry::new().with_decoder(uids::RLE_LOSSLESS, lenient);
    /// ```
    #[must_use]
    pub const fn with_missing_filled(mut self, filled: bool) -> Self {
        self.missing_filled = filled;
        self
    }
}

impl Decoder for RleLossless {
    /// Nothing: the header of an RLE codestream is about its segments only.
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        Ok(CodestreamHeader::new())
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let declared = request.description();
        let mut found = Vec::new();
        let description = match declared.photometric_interpretation() {
            PhotometricInterpretation::YbrFull422 => {
                found.push(Contradiction::PhotometricInterpretation {
                    declared: PhotometricInterpretation::YbrFull422,
                    codestream: PhotometricInterpretation::YbrFull,
                });
                declared.clone().with_samples(
                    declared.samples_per_pixel(),
                    PhotometricInterpretation::YbrFull,
                    declared.planar_configuration(),
                )?
            }
            shared @ PhotometricInterpretation::YbrPartial422 => {
                return Err(CodecError::unsupported(RleLosslessError::SharedSamples {
                    photometric_interpretation: shared.clone(),
                }));
            }
            _ => declared.clone(),
        };
        let fill = self.missing_filled && found.is_empty();

        // Before anything is allocated: with three samples per pixel, the frame can be longer than
        // the library worked out for a 4:2:2 one.
        let needed = description.native_frame_len()?;
        request.limits().check_frame(needed)?;
        let layout = Layout::of(&description).map_err(CodecError::unsupported)?;
        let segments = split(codestream, layout.segments()).map_err(CodecError::malformed)?;
        let too_short = |segment: u32, actual: usize| {
            CodecError::malformed(RleLosslessError::TooShort {
                segment,
                needed: count(layout.pixels),
                actual: count(actual),
            })
        };
        if !fill {
            for (number, segment) in (1..).zip(&segments) {
                if segment.len() < layout.pixels.div_ceil(MAX_EXPANSION) {
                    let actual = expand(segment, layout.pixels, |_, _| ()).decoded;
                    return Err(too_short(number, actual));
                }
            }
        }

        let frame_len = allocatable(needed, isize::MAX.unsigned_abs())?;
        let mut frame = vec![0; frame_len];
        let (mut missing, mut surplus) = (0, 0);
        let mut padding = 0;
        for (number, segment) in (1..).zip(&segments) {
            let expanded = match layout.cells {
                Cells::Bits => expand(segment, layout.pixels, |at, run| {
                    padding |= put_bits(&mut frame, at, run);
                }),
                Cells::Bytes(_) => {
                    let place = layout.place(number - 1);
                    expand(segment, layout.pixels, |at, run| {
                        put_bytes(&mut frame, place, at, run);
                    })
                }
            };
            surplus += expanded.surplus;
            if expanded.decoded < layout.pixels {
                if !fill {
                    return Err(too_short(number, expanded.decoded));
                }
                missing += count(match layout.cells {
                    Cells::Bits => frame_len - expanded.decoded / 8,
                    Cells::Bytes(_) => layout.pixels - expanded.decoded,
                });
            }
        }

        if padding != 0 {
            let text = "a pixel of 1 bit is not padded to its byte with 0";
            found.push(Contradiction::Other(text.to_owned()));
        }
        if missing > 0 {
            found.push(Contradiction::Missing { len: missing });
        }
        if surplus > 0 {
            found.push(Contradiction::Surplus { len: surplus });
        }
        Ok(found.into_iter().fold(
            Decoded::new(frame, description),
            Decoded::with_contradiction,
        ))
    }
}

impl Encoder for RleLossless {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        check_permitted(description).map_err(CodecError::unsupported)?;
        let layout = Layout::of(description).map_err(CodecError::unsupported)?;
        check_native(frame, description)?;

        let segments = layout.segments();
        let mut codestream = segments.to_le_bytes().to_vec();
        codestream.resize(HEADER_LEN, 0);
        let mut row_bytes = Vec::with_capacity(layout.columns);
        for segment in 0..segments {
            let start = codestream.len();
            let offset = u32::try_from(start)
                .map_err(|_| CodecError::FragmentLength { len: count(start) })?;
            // The number of segments is the first of the 16 numbers.
            let mut offsets = codestream.chunks_exact_mut(4).skip(1);
            if let Some(entry) = offsets.nth(index(segment)) {
                entry.copy_from_slice(&offset.to_le_bytes());
            }

            let place = layout.place(segment);
            // Each row at its longest, and the padding.
            let longest = layout.columns + layout.columns.div_ceil(MAX_RUN) + 1;
            for row in 0..layout.rows {
                reserve(&mut codestream, longest)?;
                let first = row * layout.columns;
                row_bytes.clear();
                match layout.cells {
                    // A pixel number fits 32 bits, as Rows and Columns are below 2^16.
                    Cells::Bits => row_bytes.extend(
                        (first..first + layout.columns).map(|at| frame[at / 8] >> (at % 8) & 1),
                    ),
                    Cells::Bytes(_) => row_bytes.extend(
                        frame[place.first + first * place.stride..]
                            .iter()
                            .step_by(place.stride)
                            .take(layout.columns),
                    ),
                }
                compress(&row_bytes, &mut codestream);
            }
            if !codestream.len().is_multiple_of(2) {
                codestream.push(0);
            }
        }
        Ok(Encoded::new(
            codestream,
            description.clone(),
            Compression::Lossless,
        ))
    }
}

/// Checks that RLE may hold a frame of `description`, by PS3.5 Table 8.2.2-1, which is about the
/// Photometric Interpretations the standard defines, and PS3.5 Annex A.4. That Bits Stored is at
/// most 16 follows from Bits Allocated, and Samples per Pixel from the interpretation.
fn check_permitted(description: &PixelDescription) -> Result<(), RleLosslessError> {
    use PhotometricInterpretation::{Monochrome1, Monochrome2, Other, PaletteColor, Rgb, YbrFull};
    let sample_type = description.sample_type();
    let signed = match sample_type {
        SampleType::Float | SampleType::Double => return Err(RleLosslessError::FloatingPoint),
        SampleType::Signed => true,
        SampleType::Unsigned => false,
    };
    let bits_allocated = description.bits_allocated();
    let permitted = match description.photometric_interpretation() {
        Monochrome1 | Monochrome2 => matches!(bits_allocated, 1 | 8 | 16),
        PaletteColor | YbrFull | Rgb => matches!(bits_allocated, 8 | 16) && !signed,
        Other(_) => true,
        _ => false,
    };
    if permitted {
        return Ok(());
    }
    Err(RleLosslessError::NotPermitted {
        photometric_interpretation: description.photometric_interpretation().clone(),
        bits_allocated,
        sample_type,
    })
}

/// How the bytes of a native frame are spread over the segments (PS3.5 Annex G.2).
struct Layout {
    rows: usize,
    columns: usize,
    /// The bytes that each segment decodes to. Below 2^32, as Rows and Columns are below 2^16.
    pixels: usize,
    samples: u32,
    cells: Cells,
    by_plane: bool,
}

#[derive(Clone, Copy)]
enum Cells {
    /// One sample of 1 bit for each pixel, packed in the frame and a byte in the segment.
    Bits,
    /// Cells of this many bytes, at least 1.
    Bytes(u32),
}

/// Where the bytes of a segment are in the frame: the first one, and how far one is from the next.
#[derive(Clone, Copy)]
struct Place {
    first: usize,
    stride: usize,
}

impl Layout {
    fn of(description: &PixelDescription) -> Result<Self, RleLosslessError> {
        let samples_per_pixel = description.samples_per_pixel();
        let cells = match (description.bits_allocated(), samples_per_pixel) {
            (1, 1) => Cells::Bits,
            (1, samples_per_pixel) => {
                return Err(RleLosslessError::SeveralBits { samples_per_pixel });
            }
            (bits, _) => Cells::Bytes(u32::from(bits / 8)),
        };
        let (rows, columns) = (description.rows().into(), description.columns().into());
        let layout = Self {
            rows,
            columns,
            pixels: rows * columns,
            samples: samples_per_pixel.into(),
            cells,
            by_plane: description.planar_configuration() == Some(PlanarConfiguration::ColorByPlane),
        };
        match layout.segments() {
            ..=MAX_SEGMENTS => Ok(layout),
            needed => Err(RleLosslessError::TooManySegments { needed }),
        }
    }

    /// The bytes of a cell, in the segments.
    fn cell(&self) -> u32 {
        match self.cells {
            Cells::Bits => 1,
            Cells::Bytes(bytes) => bytes,
        }
    }

    /// The number of segments: 16 bits by 13, so it fits.
    fn segments(&self) -> u32 {
        self.samples * self.cell()
    }

    /// Where the bytes of `segment`, counted from 0, are in a frame of cells of whole bytes, which
    /// is in memory: sample by sample, the most significant byte first, and little-endian in the
    /// frame.
    fn place(&self, segment: u32) -> Place {
        let (sample, byte) = (segment / self.cell(), segment % self.cell());
        let in_cell = index(self.cell() - 1 - byte);
        let (cell, samples, sample) = (index(self.cell()), index(self.samples), index(sample));
        if self.by_plane {
            Place {
                first: sample * self.pixels * cell + in_cell,
                stride: cell,
            }
        } else {
            Place {
                first: sample * cell + in_cell,
                stride: samples * cell,
            }
        }
    }
}

/// `small`, a number of segments or something below it, as an index.
fn index(small: u32) -> usize {
    small as usize
}

/// `len` as errors and contradictions state it: `usize` is at most 64 bits on every target Rust
/// supports.
fn count(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// `needed` bytes, if a value can have that many: at most `most`, which is `isize::MAX` on any
/// target. A vector of more panics.
fn allocatable(needed: u64, most: usize) -> Result<usize, CodecError> {
    usize::try_from(needed)
        .ok()
        .filter(|needed| *needed <= most)
        .ok_or(CodecError::FrameTooLarge {
            needed,
            limit: count(most),
        })
}

/// Makes room for `more` bytes in `codestream`, or says that there is none: its length can come to
/// more than a vector can have on a 32-bit target.
fn reserve(codestream: &mut Vec<u8>, more: usize) -> Result<(), CodecError> {
    codestream
        .try_reserve(more)
        .map_err(|_| CodecError::FrameTooLarge {
            needed: count(codestream.len()).saturating_add(count(more)),
            limit: count(codestream.capacity()),
        })
}

/// The segments of `codestream`, which has to have `expected` of them, by its header (PS3.5
/// Annex G.5). A segment ends where the next one starts, and the last one with the codestream.
fn split(codestream: &[u8], expected: u32) -> Result<Vec<&[u8]>, RleLosslessError> {
    let too_short = || RleLosslessError::Header {
        actual: len(codestream),
    };
    let header = codestream.get(..HEADER_LEN).ok_or_else(too_short)?;
    let mut numbers = header.as_chunks().0.iter().copied().map(u32::from_le_bytes);
    let actual = numbers.next().ok_or_else(too_short)?;
    if actual != expected {
        return Err(RleLosslessError::SegmentCount { expected, actual });
    }

    let mut segments = Vec::with_capacity(index(expected));
    let mut rest = codestream;
    let mut previous = 0;
    for (segment, offset) in (1..=expected).zip(numbers) {
        if index(offset) < HEADER_LEN {
            return Err(RleLosslessError::OffsetInHeader { segment, offset });
        }
        let distance = offset
            .checked_sub(previous)
            .ok_or(RleLosslessError::OffsetOrder {
                segment,
                offset,
                previous,
            })?;
        // `rest` starts at `previous`.
        let (before, from) = usize::try_from(distance)
            .ok()
            .and_then(|distance| rest.split_at_checked(distance))
            .ok_or(RleLosslessError::OffsetPastEnd {
                segment,
                offset,
                codestream_len: len(codestream),
            })?;
        if segment > 1 {
            segments.push(before);
        }
        (rest, previous) = (from, offset);
    }
    segments.push(rest);
    Ok(segments)
}

/// A run of a segment (PS3.5 Annex G.3): never empty.
#[derive(Clone, Copy)]
enum Run<'s> {
    Literal(&'s [u8]),
    Replicate { value: u8, count: usize },
}

impl Run<'_> {
    fn len(self) -> usize {
        match self {
            Self::Literal(bytes) => bytes.len(),
            Self::Replicate { count, .. } => count,
        }
    }

    /// The first `len` bytes of the run, or all if it has fewer.
    fn first(self, len: usize) -> Self {
        match self {
            Self::Literal(bytes) => Self::Literal(bytes.get(..len).unwrap_or(bytes)),
            Self::Replicate { value, count } => Self::Replicate {
                value,
                count: count.min(len),
            },
        }
    }
}

/// The runs of the segment `rest` (PS3.5 Annex G.3.2). Of a literal run that the segment ends in,
/// what is there.
struct Runs<'s> {
    rest: &'s [u8],
}

impl<'s> Iterator for Runs<'s> {
    type Item = Run<'s>;

    fn next(&mut self) -> Option<Run<'s>> {
        loop {
            let (&code, rest) = self.rest.split_first()?;
            match code {
                // -128 outputs nothing.
                0x80 => self.rest = rest,
                0..0x80 => {
                    let len = (usize::from(code) + 1).min(rest.len());
                    let (bytes, rest) = rest.split_at(len);
                    self.rest = rest;
                    return (!bytes.is_empty()).then_some(Run::Literal(bytes));
                }
                0x81.. => {
                    let Some((&value, rest)) = rest.split_first() else {
                        self.rest = rest;
                        return None;
                    };
                    self.rest = rest;
                    let count = 257 - usize::from(code);
                    return Some(Run::Replicate { value, count });
                }
            }
        }
    }
}

/// What decoding a segment came to.
struct Expanded {
    /// The bytes it gave, at most the size asked for.
    decoded: usize,
    /// How much there was beyond that size, without a byte of padding.
    surplus: u64,
}

/// Decodes `segment` to at most `size` bytes: `put` is given each run, with the number of bytes
/// before it, and never one that goes over `size`.
fn expand(segment: &[u8], size: usize, mut put: impl FnMut(usize, Run<'_>)) -> Expanded {
    let mut runs = Runs { rest: segment };
    let (mut decoded, mut over) = (0, 0);
    while decoded < size {
        let Some(run) = runs.next() else {
            break;
        };
        let fits = run.len().min(size - decoded);
        over = run.len() - fits;
        put(decoded, run.first(fits));
        decoded += fits;
    }
    Expanded {
        decoded,
        surplus: count(over + runs.rest.len().saturating_sub(1)),
    }
}

/// Puts `run` at the bytes from number `at` on of the segment whose place in `frame` is `place`.
fn put_bytes(frame: &mut [u8], place: Place, at: usize, run: Run<'_>) {
    // Within the frame: the segment has a byte for each pixel, and the run ends with it at most.
    let from = &mut frame[place.first + at * place.stride..];
    if place.stride == 1 {
        let to = &mut from[..run.len()];
        match run {
            Run::Literal(bytes) => to.copy_from_slice(bytes),
            Run::Replicate { value, .. } => to.fill(value),
        }
        return;
    }
    let to = from.iter_mut().step_by(place.stride);
    match run {
        Run::Literal(bytes) => to.zip(bytes).for_each(|(to, byte)| *to = *byte),
        Run::Replicate { value, count } => to.take(count).for_each(|to| *to = value),
    }
}

/// Puts `run`, a byte for each pixel, at the pixels from number `at` on of `frame`, which has
/// pixels of 1 bit and is 0 there. The first pixel of a byte is its least significant bit (PS3.5
/// §8.1.1). Returns the bits of the bytes that should be 0, all together.
fn put_bits(frame: &mut [u8], at: usize, run: Run<'_>) -> u8 {
    const PIXEL: u8 = 1;
    match run {
        Run::Literal(bytes) => {
            let mut all = 0;
            for (at, byte) in (at..).zip(bytes) {
                frame[at / 8] |= (byte & PIXEL) << (at % 8);
                all |= byte;
            }
            all & !PIXEL
        }
        Run::Replicate { value, count } => {
            if value & PIXEL != 0 {
                let end = at + count;
                let (first, last) = (at / 8, (end - 1) / 8);
                let from_first = u8::MAX << (at % 8);
                let to_last = u8::MAX >> (7 - (end - 1) % 8);
                if first == last {
                    frame[first] |= from_first & to_last;
                } else {
                    frame[first] |= from_first;
                    frame[first + 1..last].fill(u8::MAX);
                    frame[last] |= to_last;
                }
            }
            value & !PIXEL
        }
    }
}

/// Appends the runs of `row`, a row of a byte segment, to `codestream` (PS3.5 Annex G.3.1): equal
/// bytes as a replicate run, except two that follow a literal run, which take no more within it.
fn compress(mut row: &[u8], codestream: &mut Vec<u8>) {
    while let Some(&value) = row.first() {
        let same = row.iter().take(MAX_RUN).take_while(|byte| **byte == value);
        let equal = same.count();
        let len = if equal >= 2 {
            codestream.extend([code(257 - equal), value]);
            equal
        } else {
            // Up to the next three equal bytes, of which the first is at most byte 128 of `row`.
            let ahead = &row[..row.len().min(MAX_RUN + 2)];
            let len = ahead
                .windows(3)
                .position(|three| three[0] == three[1] && three[1] == three[2])
                .unwrap_or(ahead.len())
                .min(MAX_RUN);
            codestream.push(code(len - 1));
            codestream.extend(&row[..len]);
            len
        };
        row = &row[len..];
    }
}

/// The byte before a run: `len - 1` of a literal run, and `257 - len`, which is `1 - len` as a
/// signed byte, of a replicate run, for a `len` of at most 128 and at least 1 or 2.
#[expect(
    clippy::cast_possible_truncation,
    reason = "below 256, as the doc says"
)]
fn code(code: usize) -> u8 {
    code as u8
}

#[cfg(test)]
mod tests {
    use super::{allocatable, reserve};
    use crate::codecs::CodecError;

    /// With the limit of a 32-bit target, which no frame reaches on a 64-bit one.
    // Covers: REQ-CODEC-0005
    #[test]
    fn a_frame_over_what_a_vector_can_have_is_an_error() {
        let most = 0x7FFF_FFFF;
        assert_eq!(allocatable(0x7FFF_FFFF, most).unwrap(), most);
        for len in [0x8000_0000, 0xFFFF_FFFF, 0x1_0000_0000, u64::MAX] {
            assert!(matches!(
                allocatable(len, most),
                Err(CodecError::FrameTooLarge { needed, limit: 0x7FFF_FFFF }) if needed == len
            ));
        }
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn a_codestream_there_is_no_room_for_is_an_error() {
        let mut codestream = vec![0; 64];
        reserve(&mut codestream, 100).unwrap();
        assert!(codestream.capacity() >= 164);
        let error = reserve(&mut codestream, usize::MAX).unwrap_err();
        assert!(matches!(error, CodecError::FrameTooLarge { needed, limit } if needed > limit));
        assert_eq!(codestream.len(), 64);
    }
}
