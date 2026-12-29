//! What is the same in decoding a frame for every codec.

use std::borrow::Cow;

use crate::codecs::description::nonzero;
use crate::codecs::native::clear_unused_bits;
use crate::codecs::{
    CodecError, CodestreamHeader, Contradiction, DecodeRequest, Decoded, Decoder,
    PhotometricInterpretation, PixelDescription,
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

    let (data, description, found) = decoder.decode(codestream, request)?.into_parts();
    check_size(&header, &description)?;
    check_native(&data, &description)?;
    request.limits().check_frame(len(&data))?;
    contradictions.extend(found);

    let data = clear_unused_bits(Cow::Owned(data), description.native_frame_bits()?).into_owned();
    Ok(contradictions
        .into_iter()
        .fold(Decoded::new(data, description), Decoded::with_contradiction))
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
