//! What is the same in decoding a frame for every codec.

use std::borrow::Cow;

use crate::codecs::description::nonzero;
use crate::codecs::native::clear_unused_bits;
use crate::codecs::{
    CodecError, CodestreamHeader, Contradiction, DecodeRequest, Decoded, Decoder,
    PhotometricInterpretation, PixelDescription, PixelDescriptionError, PlanarConfiguration,
    SampleType,
};
use crate::dictionary::tags;

/// Decodes `codestream` with `decoder`, by the steps [`Decoder`] lists after the first.
pub(super) fn decode_frame(
    decoder: &dyn Decoder,
    codestream: &[u8],
    request: &DecodeRequest<'_>,
) -> Result<Decoded, CodecError> {
    let header = decoder.header(codestream)?;
    let mut contradictions = Contradiction::between(&header, request.description());
    request
        .limits()
        .check_frame(expected_len(&header, request.description())?)?;

    let mut frame = decoder.decode(codestream, request)?;
    let loss = frame.take_loss();
    let (data, description, found) = frame.into_parts();
    check_size(&header, &description)?;
    check_native(&data, &description)?;
    request.limits().check_frame(len(&data))?;
    contradictions.extend(found);

    let data = clear_unused_bits(Cow::Owned(data), description.native_frame_bits()?).into_owned();
    let frame = contradictions
        .into_iter()
        .fold(Decoded::new(data, description), Decoded::with_contradiction);
    Ok(match loss {
        Some(method) => frame.with_loss(method),
        None => frame,
    })
}

/// The description of the native frame that decoding a codestream of JPEG, JPEG-LS or JPEG 2000 gives,
/// where the data set has that of `declared`: color-by-pixel, of `precision` bits a sample, from 1 to 16.
///
/// The samples are the bits that were compressed, and what they are only the data set says. If they are
/// unsigned and `all_count`, as a loss can carry one past what it was, Bits Stored is at least the
/// precision.
pub(super) fn of_precision(
    declared: &PixelDescription,
    (rows, columns): (u16, u16),
    interpretation: PhotometricInterpretation,
    precision: u16,
    all_count: bool,
) -> Result<PixelDescription, PixelDescriptionError> {
    let sample_type = declared.sample_type();
    let (allocated, stored) = (declared.bits_allocated(), declared.bits_stored());
    let (allocated, stored, high_bit) = if precision > allocated {
        (precision.next_multiple_of(8), precision, precision - 1)
    } else if all_count && sample_type == SampleType::Unsigned && precision > stored {
        (allocated, precision, precision - 1)
    } else if declared.high_bit() < precision {
        (allocated, stored, declared.high_bit())
    } else {
        (allocated, stored.min(precision), precision - 1)
    };
    declared
        .clone()
        .with_size(rows, columns)?
        .with_samples(
            declared.samples_per_pixel(),
            interpretation,
            Some(PlanarConfiguration::ColorByPixel),
        )?
        .with_cell(allocated, stored, high_bit, sample_type)
}

/// Checks that a frame of `description` has the size `header` states, as far as it states one.
fn check_size(header: &CodestreamHeader, description: &PixelDescription) -> Result<(), CodecError> {
    let (rows, columns) = (description.rows(), description.columns());
    let differs = |stated: Option<u32>, returned: u16| {
        stated.is_some_and(|stated| stated != u32::from(returned))
    };
    if differs(header.rows, rows) || differs(header.columns, columns) {
        return Err(CodecError::SizeMismatch {
            stated_rows: header.rows,
            stated_columns: header.columns,
            rows,
            columns,
        });
    }
    Ok(())
}

/// Checks that `frame` is one of native pixel data, as `description` says.
pub(super) fn check_native(frame: &[u8], description: &PixelDescription) -> Result<(), CodecError> {
    let expected = description.native_frame_len()?;
    let actual = len(frame);
    if actual != expected {
        return Err(CodecError::WrongLength { expected, actual });
    }
    Ok(())
}

/// The length of `bytes`, as [`count`] gives it.
pub(super) fn len(bytes: &[u8]) -> u64 {
    count(bytes.len())
}

/// `len` as errors and contradictions state it: `usize` is at most 64 bits on every target Rust
/// supports.
pub(super) fn count(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// `needed` bytes, if a value can have that many: at most `most`, which is `isize::MAX` on any
/// target. A vector of more panics.
pub(super) fn allocatable(needed: u64, most: usize) -> Result<usize, CodecError> {
    usize::try_from(needed)
        .ok()
        .filter(|needed| *needed <= most)
        .ok_or(CodecError::FrameTooLarge {
            needed,
            limit: count(most),
        })
}

/// Makes room for `more` items in `all`, or says that there is none: what an encoder makes can
/// come to more than a vector can have on a 32-bit target, or than the memory there is.
pub(super) fn reserve<T>(all: &mut Vec<T>, more: usize) -> Result<(), CodecError> {
    all.try_reserve(more).map_err(|_| {
        let bytes = |number: usize| count(number).saturating_mul(count(size_of::<T>()));
        CodecError::FrameTooLarge {
            needed: bytes(all.len()).saturating_add(bytes(more)),
            limit: bytes(all.capacity()),
        }
    })
}

/// The bytes of the frame that decoding a codestream with this header gives, taking what the header
/// does not state from `declared`.
fn expected_len(header: &CodestreamHeader, declared: &PixelDescription) -> Result<u64, CodecError> {
    let rows = header.rows.unwrap_or(declared.rows().into());
    let columns = header.columns.unwrap_or(declared.columns().into());
    let (Ok(height), Ok(width)) = (u16::try_from(rows), u16::try_from(columns)) else {
        return Err(CodecError::ImageSize { rows, columns });
    };
    let height = nonzero(tags::ROWS, height)?;
    let width = nonzero(tags::COLUMNS, width)?;
    let samples = header
        .samples_per_pixel
        .unwrap_or(declared.samples_per_pixel());
    let samples = nonzero(tags::SAMPLES_PER_PIXEL, samples)?;
    let bits = header.bits_per_sample.unwrap_or(declared.bits_stored());
    let bits = nonzero(tags::BITS_STORED, bits)?;

    // The cells the data set declares, unless the samples do not fit them.
    let cell = if bits <= declared.bits_allocated() {
        u64::from(declared.bits_allocated())
    } else {
        u64::from(bits).next_multiple_of(8)
    };
    let interpretation = header
        .photometric_interpretation
        .as_ref()
        .unwrap_or(declared.photometric_interpretation());
    let shared = matches!(
        interpretation,
        PhotometricInterpretation::YbrFull422 | PhotometricInterpretation::YbrPartial422
    );
    let samples = if shared && samples == 3 && width.is_multiple_of(2) {
        2
    } else {
        u64::from(samples)
    };
    // Three factors below 2^16 and one of at most 2^16, so the product is below 2^64.
    Ok((u64::from(height) * u64::from(width) * samples * cell).div_ceil(8))
}

/// Puts `samples` into the cells `to` of `cell` bytes, which are 0 or have the same samples,
/// little-endian. A sample that does not fit its cell loses its top bits.
pub(super) fn put_cells<'c>(
    samples: impl Iterator<Item = &'c u16>,
    to: impl Iterator<Item = &'c mut [u8]>,
    shift: u8,
    cell: usize,
) {
    if cell == 1 {
        for (sample, to) in samples.zip(to) {
            [to[0], _] = (sample << shift).to_le_bytes();
        }
    } else {
        for (sample, to) in samples.zip(to) {
            to[..2].copy_from_slice(&(sample << shift).to_le_bytes());
        }
    }
}
