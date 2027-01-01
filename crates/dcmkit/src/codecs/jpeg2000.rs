//! JPEG 2000 (PS3.5 §8.2.4, Annex A.4.4), by ITU-T T.800.
//!
//! The headers are read first, all of them ([`headers`]). They say how the image is cut
//! ([`structure`]) and coded ([`coding`]), and so whether decoding it is within the limits ([`budget`]).
//! Then each tile is decoded ([`tile`]): its packets are read in their order ([`progression`]), and say
//! which data belong to which code block ([`packets`], [`packed`], [`tag_tree`]). From these come the coefficients
//! ([`block`], [`flags`], [`contexts`], [`mq`]), and from the coefficients the samples ([`wavelet`], [`samples`]).
//!
//! The way back, without a loss, is in [`encoder`].

mod block;
mod block_encoder;
mod boxes;
mod budget;
mod coding;
mod contexts;
mod encoder;
mod error;
mod flags;
mod headers;
mod mq;
mod mq_encoder;
mod packed;
mod packet_writer;
mod packets;
mod progression;
mod samples;
mod structure;
mod tag_tree;
mod tile;
mod wavelet;

pub use encoder::Jpeg2000Encoder;
pub use error::Jpeg2000Error;

use crate::codecs::decode::{allocatable, count, of_precision, reserve};
use crate::codecs::jpeg2000::budget::Budget;
use crate::codecs::jpeg2000::coding::TileCoding;
use crate::codecs::jpeg2000::headers::{MainHeader, Size, TileParts};
use crate::codecs::jpeg2000::samples::Frame;
use crate::codecs::{
    CodecError, CodestreamHeader, Contradiction, DecodeRequest, Decoded, Decoder,
    PhotometricInterpretation, PixelDescription, SampleType,
};
use crate::dictionary::uids;

/// The decoder of JPEG 2000 Part 1 (ITU-T T.800, PS3.5 §8.2.4), for two transfer syntaxes:
/// - JPEG 2000 Image Compression (Lossless Only), `1.2.840.10008.1.2.4.90`;
/// - JPEG 2000 Image Compression, `1.2.840.10008.1.2.4.91`.
///
/// It goes by the codestream, not by the transfer syntax, and decodes images of components of 1 to 16
/// bits, all of the same precision and sign, with any number of tiles, tile-parts, layers and resolution
/// levels, and either wavelet transformation. The packet headers can be with the packets or apart from them
/// (the segments PPM and PPT, T.800 §A.7.4 and §A.7.5), and a component can have a region of interest at any
/// shift (T.800 Annex H). Not decoded are High-Throughput JPEG 2000, extensions of Part 2, and subsampled
/// components.
///
/// # The frame
/// The size of the frame is the codestream's, at most 65535 a side. A color image is always
/// color-by-pixel, Planar Configuration (0028,0006) 0.
///
/// **Samples.** They are the bits that were compressed; none is changed. They are signed if the codestream
/// or Pixel Representation (0028,0103) says so. PS3.5 §8.2.4 has the codestream alone decide, but there are
/// images of signed samples in codestreams that say unsigned, whose values would be wrong by that. A
/// difference is reported as [`Contradiction::Signed`].
///
/// Bits Stored (0028,0101) and High Bit (0028,0102) follow the precision of the codestream:
/// - If the samples have fewer bits than High Bit says, High Bit is that of the precision, and Bits Stored
///   at most the precision.
/// - If they have more bits than Bits Stored, both stay, as they say which bits count. But Bits Stored is
///   the precision, and High Bit one less, where only the codestream says that the samples are signed, as
///   their sign is there; and where they are unsigned and can be other than before, as a loss can carry one
///   past what it was. That is so of an irreversible codestream, and of any in the transfer syntax that
///   permits a loss, as a reversible one that was cut short does not say so.
/// - Bits Allocated (0028,0100) stays unless the samples do not fit. It is then as many whole bytes as
///   they take, Bits Stored the precision, and High Bit that of the precision.
///
/// **Color.** Where the codestream has a multiple component transformation, that is undone, and the frame
/// is `RGB`, whatever Photometric Interpretation (0028,0004) says. Otherwise the components are what that
/// says, but for a frame labelled `YBR_RCT` or `YBR_ICT`: these transformations are not there, so it is
/// `RGB`. A frame labelled `YBR_FULL_422` is returned as `YBR_FULL`, as each pixel has a sample of every
/// component. Each difference is reported as [`Contradiction::PhotometricInterpretation`]; the codestream is
/// `YBR_RCT` or `YBR_ICT` there if it has the transformation.
///
/// A codestream with another number of components than Samples per Pixel (0028,0002) is
/// [`Jpeg2000Error::ComponentCount`]: nothing says what they mean then.
///
/// # A loss
/// A codestream with the irreversible wavelet transformation (9/7), and so with the irreversible color
/// transformation, in any component of any tile, is reported as compressed with a loss, as ISO 15444-1
/// ([`Decoded::loss`], PS3.3 §C.7.6.1.1.5.1), in either transfer syntax. What counts is what each tile and
/// component uses: a tile or component can override the main header (T.800 §A.6.1, §A.6.2), and one
/// irreversible among reversible ones is enough. One with the reversible transformation only is reported as
/// none. That is a limit: such a codestream may have been cut to a target size, leaving out layers of
/// code-block data, and that is a loss too, but nothing in it says so. A decoder cannot tell it from a
/// lossless one, and a guess could mark a lossless image as lossy, so the loss is not reported.
///
/// # What is accepted
/// This does not follow the standard but leaves the samples clear. It is read and reported, as
/// [`Contradiction::Other`] unless the list names another:
/// - a JP2 file around the codestream, which PS3.5 §8.2.4 does not permit. The first codestream in it is
///   decoded and everything else ignored, a palette or a color space included;
/// - a complete image without the marker EOC at its end, unless its last byte could be padding (see below);
/// - bytes after EOC, more than one of padding, and data of a tile after its last packet:
///   [`Contradiction::Surplus`], that of all together. Those after the box of the codestream in a JP2 file
///   are not counted. If it is data of a tile, the packets before may not be what they were meant to be
///   either;
/// - a tile with more or fewer tile-parts than they state. If data are missing then, that is an error;
/// - an irreversible codestream in the transfer syntax that is lossless only.
///
/// Segments that decoding does not need are skipped, whatever is in them.
///
/// # Damaged codestreams
/// There is no way to ask for a part of an image. Any of its data missing is an error: a tile, the end of
/// a tile-part, or a packet. A tile that has all its packets is complete, however many tile-parts the
/// codestream states.
///
/// A codestream that was cut to an odd length is padded with a 0 (PS3.5 Annex A.4), which could be taken for what is
/// missing. So [`Jpeg2000Error::MissingPackets`] is also the error for a codestream without EOC whose last
/// tile-part does not state its length, if its last byte is a 0 that a packet needs. Such a codestream can be a
/// complete image all the same: nothing in it tells.
///
/// Where the length is stated, one cut remains that is not told: exactly one byte before the end that is
/// stated, with the 0 in its place. That codestream is decoded, with one wrong byte in it, and only its
/// missing EOC is reported, as a [`Contradiction`].
///
/// Damage that shows in the coded data is an error as well, [`Jpeg2000Error::DamagedData`]: a packet header
/// that states what cannot be, data of a code block that end in `FF`, as none do (T.800 §B.10.7), or one of
/// the two signs that an encoder can put into the data of the code blocks:
/// - A wrong segmentation symbol, one of which is then after each bit plane (T.800 §D.5). Such a symbol counts
///   only where the decoder has not read past the data of its segment, as some encoders end these a little
///   early in an image that lost some.
/// - A segment that does not end in the predictable way that the code-block style then states (T.800 §D.4.2,
///   and §D.6 for bits that are not arithmetic coded). That finds most damage in arithmetic-coded data, but
///   not all: other data can end right by chance. Of damage in bits that are not arithmetic coded it finds
///   only the lesser part, as only the padding and the stuffed bits show it. It is not known where the last
///   segment of a code block should end if it could have more coding passes, as the encoder may have ended it
///   there, or left the passes after them out. So that is not checked, unless each coding pass is a segment
///   of its own.
///
/// The numbers in the segments SOP are not checked, nor that there are the markers EPH that the header states.
///
/// Not every damage shows. JPEG 2000 has no checksum, and wrong bits can be valid ones, which give wrong
/// samples in the code block they are in and, by the wavelet transformation, around it.
///
/// # Precision
/// A reversible codestream gives the samples that were compressed. T.800 leaves the arithmetic of an
/// irreversible one open. This takes numbers of 32 bits (`f32`), and of a coefficient whose last bits are
/// not there the middle of what it can be. What other decoders make of the same codestream can differ by 1,
/// and by a few units in samples of 15 or 16 bits.
///
/// # Memory
/// Beside the frame it returns, decoding takes 4 bytes for each sample of a tile, of one component, or of
/// three if these were transformed together, and somewhat more for each precinct, code block, layer and
/// packet of the tile. That can be far more than the image: a codestream says how finely the image is cut.
/// Where it comes to over 8 times
/// [`DecodeLimits::max_frame_len`](crate::codecs::DecodeLimits::max_frame_len) and 1 MiB more, decoding
/// ends with [`CodecError::FrameTooLarge`], with this limit in it, before that is allocated. An image cut
/// as is usual reaches that only where its samples have one bit each and the frame is over a quarter of its
/// own limit. What is kept of the headers counts too, which is little but in a codestream with many tiles
/// that each have parameters of their own.
///
/// # Time
/// Decoding takes a time that goes with the samples and the bytes of the codestream. But a codestream of a
/// few hundred bytes can state so many tiles, layers or progressions that there is far more to look for
/// than to decode. That is counted, and over 16 steps for each sample and 1048576 more it is
/// [`Jpeg2000Error::TooManySteps`]. That is about as long as decoding the image takes otherwise. An image
/// cut as is usual is far below that. One with precincts or tiles of 2 by 2 samples is as well, in any
/// order. One with code blocks of 4 by 4 samples comes to it with about 60 layers, and of 8 by 8 with 250.
///
/// An image with more than one code block for 256 samples and 262144 more is
/// [`Jpeg2000Error::TooManyBlocks`], before anything is decoded. Code blocks of 16 by 16 samples or larger,
/// which are the usual ones, do not come to that unless the tiles or precincts are small too, nor does an
/// image of up to 4 million samples in blocks of 4 by 4.
///
/// The bit planes of the coefficients are not counted, as T.800 bounds them: there are at most 37. But a
/// region of interest adds as many as its shift says, up to 255. With a shift that large, decoding takes 10 to
/// 16 times as long as it does for an ordinary image of 8 bits, and the codestream can be small. A region
/// shifted no further than it needs to be at most doubles the bit planes.
///
/// # Threads
/// Nothing is shared between frames, so several threads can decode one each at the same time. A frame is
/// decoded on one.
///
/// # Examples
/// An image of 4 by 4 pixels, all of the value 128, as its codestream has no data of any code block:
/// ```
/// use dcmkit::codecs::{CodecRegistry, ImageFrames};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let codestream = vec![
///     0xFF, 0x4F, // start of codestream
///     0xFF, 0x51, 0, 41, 0, 0, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, // 4 by 4
///     0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 7, 1, 1, // one tile, 8 bits
///     0xFF, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1, // one layer, no decomposition, reversible
///     0xFF, 0x5C, 0, 4, 0x40, 0x40, // no quantization
///     0xFF, 0x90, 0, 10, 0, 0, 0, 0, 0, 15, 0, 1, // the one part of the tile
///     0xFF, 0x93, 0, // its data: an empty packet
///     0xFF, 0xD9, // end of codestream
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
/// let frames = ImageFrames::of(&image, uids::JPEG2000_LOSSLESS, &codecs)?;
/// assert_eq!(frames.get(0)?.data(), [128; 16]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Jpeg2000Decoder;

impl Jpeg2000Decoder {
    /// The decoder.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// The most bits of a sample that are decoded and encoded, as many as DICOM has for JPEG 2000 in practice.
const MOST_BITS: u8 = 16;

impl Decoder for Jpeg2000Decoder {
    /// The size, the number of components, the precision and the sign of the first one, and the color
    /// transformation by the main header, where there is one.
    fn header(&self, codestream: &[u8]) -> Result<CodestreamHeader, CodecError> {
        let header = MainHeader::read(
            codestream,
            boxes::codestream(codestream)?,
            &mut Budget::new(usize::MAX),
        )?;
        let [columns, rows] = header.size.image();
        let stated = CodestreamHeader::new()
            .with_rows(rows)
            .with_columns(columns)
            .with_samples_per_pixel(components(&header.size));
        let stated = match header.size.components.first() {
            Some(first) => stated
                .with_bits_per_sample(first.precision.into())
                .with_signed(first.signed),
            None => stated,
        };
        Ok(if header.coding.transformed {
            stated.with_photometric_interpretation(transformation(header.coding.style.reversible))
        } else {
            stated
        })
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let place = boxes::codestream(codestream)?;
        let wrapped = place.start > 0;
        let limits = request.limits();
        let mut budget = Budget::new(limits.max_frame_len);
        let mut header = MainHeader::read(codestream, place, &mut budget)?;
        let [columns, rows] = header.size.image();
        let (Ok(height), Ok(width)) = (u16::try_from(rows), u16::try_from(columns)) else {
            return Err(CodecError::ImageSize { rows, columns });
        };
        let declared = request.description();
        // Before the tiles are looked at, by the main header alone. What a tile says of its own changes
        // nothing of the size.
        check(&header.size, declared)?;

        let parts = header.tile_parts(codestream, &mut budget)?;
        let coded = Coded::of(&header, &parts);
        if coded.transformed && components(&header.size) != 3 {
            return Err(Jpeg2000Error::ColorTransform {
                components: components(&header.size),
            }
            .into());
        }
        let lossy = !coded.reversible || request.transfer_syntax_uid() == uids::JPEG2000;
        let interpretation = interpretation(declared, coded.transformed)?;
        let description = describe(
            &header.size,
            declared,
            (height, width),
            interpretation,
            lossy,
        )?;
        // The library did not know that a frame labelled as 4:2:2 has three samples per pixel.
        let needed = description.native_frame_len()?;
        limits.check_frame(needed)?;

        let samples = u64::from(height) * u64::from(width) * u64::from(components(&header.size));
        budget.set_samples(samples);
        coding::check(&header, &parts, &mut budget)?;

        let mut data = Vec::new();
        let len = allocatable(needed, isize::MAX.unsigned_abs())?;
        reserve(&mut data, len)?;
        data.resize(len, 0);
        let mut frame = Frame {
            data: &mut data,
            width: width.into(),
            components: header.size.components.len(),
            allocated: description.bits_allocated(),
            precision: header
                .size
                .components
                .first()
                .map_or(0, |first| first.precision),
            signed: header
                .size
                .components
                .first()
                .is_some_and(|first| first.signed),
        };
        let unread = tile::decode(codestream, &header, &parts, &mut frame, &mut budget)?;

        let found = contradictions(&header, &parts, &coded, wrapped, unread, request);
        let frame = found
            .into_iter()
            .fold(Decoded::new(data, description), Decoded::with_contradiction);
        // The irreversible wavelet transformation (and with it the irreversible color transformation)
        // rounds, in either transfer syntax; PS3.3 §C.7.6.1.1.5.1 has ISO 15444-1 for this.
        Ok(if coded.reversible {
            frame
        } else {
            frame.with_loss("ISO_15444_1")
        })
    }
}

/// The number of components, at most 16384.
fn components(size: &Size) -> u16 {
    u16::try_from(size.components.len()).unwrap_or(u16::MAX)
}

/// The Photometric Interpretation of a codestream with a multiple component transformation (T.800
/// Annex G; PS3.5 §8.2.4).
const fn transformation(reversible: bool) -> PhotometricInterpretation {
    if reversible {
        PhotometricInterpretation::YbrRct
    } else {
        PhotometricInterpretation::YbrIct
    }
}

/// How the tiles are coded, by all headers together.
struct Coded {
    /// Whether a tile has a multiple component transformation.
    transformed: bool,
    /// Whether all components of all tiles have the reversible wavelet transformation.
    reversible: bool,
}

impl Coded {
    fn of(header: &MainHeader<'_>, parts: &TileParts<'_>) -> Self {
        let own = || (parts.tiles.iter()).filter_map(|tile| tile.parameters.as_deref());
        // Every tile can have its own parameters, and the main header those of none.
        let main = (parts.tiles.iter()).any(|tile| {
            let own = tile.parameters.as_deref();
            own.is_none_or(|own| own.coding.is_none())
        });
        let transformed = (main && header.coding.transformed)
            || own().any(|own| own.coding.as_ref().is_some_and(|coding| coding.transformed));
        // What each tile uses for each component, the tile's own headers before the main one (T.800
        // §A.6.1, §A.6.2): one that a tile overrides does not count.
        let components = u16::try_from(header.size.components.len()).unwrap_or(u16::MAX);
        let irreversible = (0..).zip(&parts.tiles).any(|(number, tile)| {
            let coding = TileCoding::new(header, tile, &parts.packed, number);
            (0..components).any(|component| !coding.style(component).reversible)
        });
        Self {
            transformed,
            reversible: !irreversible,
        }
    }
}

/// Checks that the components are ones that are decoded, for a data set with the description `declared`.
fn check(size: &Size, declared: &PixelDescription) -> Result<(), Jpeg2000Error> {
    if let SampleType::Float | SampleType::Double = declared.sample_type() {
        return Err(Jpeg2000Error::FloatingPoint);
    }
    if components(size) != declared.samples_per_pixel() {
        return Err(Jpeg2000Error::ComponentCount {
            declared: declared.samples_per_pixel(),
            codestream: components(size),
        });
    }
    let first = size.components.first();
    for (number, component) in (0..).zip(&size.components) {
        if component.subsampled {
            return Err(Jpeg2000Error::Subsampled { component: number });
        }
        if component.precision > MOST_BITS {
            return Err(Jpeg2000Error::Precision {
                precision: component.precision,
            });
        }
        if first != Some(component) {
            return Err(Jpeg2000Error::DifferingComponents { component: number });
        }
    }
    Ok(())
}

/// What the samples of the decoded frame mean.
fn interpretation(
    declared: &PixelDescription,
    transformed: bool,
) -> Result<PhotometricInterpretation, Jpeg2000Error> {
    if transformed {
        return Ok(PhotometricInterpretation::Rgb);
    }
    match declared.photometric_interpretation() {
        PhotometricInterpretation::YbrRct | PhotometricInterpretation::YbrIct => {
            Ok(PhotometricInterpretation::Rgb)
        }
        PhotometricInterpretation::YbrFull422 => Ok(PhotometricInterpretation::YbrFull),
        shared @ PhotometricInterpretation::YbrPartial422 => Err(Jpeg2000Error::SharedSamples {
            photometric_interpretation: shared.clone(),
        }),
        other => Ok(other.clone()),
    }
}

/// The description of the native frame, where the data set has that of `declared`. `lossy` is whether
/// samples can be other than they were.
fn describe(
    size: &Size,
    declared: &PixelDescription,
    frame: (u16, u16),
    interpretation: PhotometricInterpretation,
    lossy: bool,
) -> Result<PixelDescription, CodecError> {
    let (precision, signed) =
        (size.components.first()).map_or((0, false), |first| (first.precision, first.signed));
    // Of samples that only the codestream says are signed, the sign is at its precision.
    let all_count = lossy || signed;
    let description = of_precision(declared, frame, interpretation, precision.into(), all_count)?;
    if !signed {
        return Ok(description);
    }
    let (allocated, stored) = (description.bits_allocated(), description.bits_stored());
    let high_bit = description.high_bit();
    Ok(description.with_cell(allocated, stored, high_bit, SampleType::Signed)?)
}

/// What to report of a frame beside what [`Decoder::header`] stated. `unread` are the bytes of the data of
/// the tiles that no packet took.
fn contradictions(
    header: &MainHeader<'_>,
    parts: &TileParts<'_>,
    coded: &Coded,
    wrapped: bool,
    unread: u64,
    request: &DecodeRequest<'_>,
) -> Vec<Contradiction> {
    let mut found = Vec::new();
    let declared = request.description().photometric_interpretation();
    let codestream = if coded.transformed {
        // Where the main header has it, the library compared it.
        (!header.coding.transformed).then(|| transformation(coded.reversible))
    } else {
        match declared {
            PhotometricInterpretation::YbrRct | PhotometricInterpretation::YbrIct => {
                Some(PhotometricInterpretation::Rgb)
            }
            PhotometricInterpretation::YbrFull422 => Some(PhotometricInterpretation::YbrFull),
            _ => None,
        }
    };
    if let Some(codestream) = codestream.filter(|codestream| codestream != declared) {
        found.push(Contradiction::PhotometricInterpretation {
            declared: declared.clone(),
            codestream,
        });
    }
    if wrapped {
        found.push(Contradiction::Other(
            "the codestream is in a JP2 file, of which the rest is ignored".to_owned(),
        ));
    }
    if !coded.reversible && request.transfer_syntax_uid() == uids::JPEG2000_LOSSLESS {
        found.push(Contradiction::Other(
            "the codestream is irreversible, and its transfer syntax is lossless".to_owned(),
        ));
    }
    let miscounted = parts.tiles.iter().filter(|tile| tile.miscounted()).count();
    if miscounted > 0 {
        found.push(Contradiction::Other(format!(
            "tiles with another number of tile-parts than the codestream states: {miscounted}; all that \
             are there are decoded"
        )));
    }
    if !parts.has_end {
        found.push(Contradiction::Other(
            "the codestream has no end (EOC)".to_owned(),
        ));
    }
    let surplus = count(parts.surplus).saturating_sub(1) + unread;
    if surplus > 0 {
        found.push(Contradiction::Surplus { len: surplus });
    }
    found
}
