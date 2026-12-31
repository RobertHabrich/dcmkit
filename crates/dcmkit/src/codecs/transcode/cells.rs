//! The cells of native frames: the bits that are not part of a sample, and chrominance that two
//! pixels share.

use crate::codecs::decode::reserve;
use crate::codecs::{
    CodecError, PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType,
};

/// Whether a cell of `frame`, a native one as `description` says, has something in the bits that are
/// not part of its sample: other than 0 below the sample, and other than 0 or the repeated sign of a
/// signed one above it.
pub(super) fn uses_unused_bits(frame: &[u8], description: &PixelDescription) -> bool {
    let (allocated, stored) = (description.bits_allocated(), description.bits_stored());
    if stored == allocated || !allocated.is_multiple_of(8) {
        return false;
    }
    let high = u32::from(description.high_bit());
    // `High Bit` is at least Bits Stored - 1.
    let low = (high + 1).saturating_sub(u32::from(stored));
    let signed = description.sample_type() == SampleType::Signed;
    match allocated {
        8 => {
            let masks = Masks::new(8, low, high, signed);
            frame.iter().any(|cell| masks.used((*cell).into()))
        }
        16 => {
            let masks = Masks::new(16, low, high, signed);
            let (cells, _) = frame.as_chunks::<2>();
            cells
                .iter()
                .any(|cell| masks.used(u16::from_le_bytes(*cell).into()))
        }
        _ => {
            let size = usize::from(allocated / 8);
            frame
                .chunks_exact(size)
                .any(|cell| wide_cell_uses(cell, low, high, signed))
        }
    }
}

/// The bits of a cell of 8 or 16 bits.
struct Masks {
    /// Those below the sample.
    below: u64,
    /// Those above it.
    above: u64,
    /// The sign, or 0 if there is none.
    sign: u64,
}

impl Masks {
    /// For a sample from bit `low` to bit `high` of a cell of `size` bits, at most 16.
    fn new(size: u32, low: u32, high: u32, signed: bool) -> Self {
        Self {
            below: (1 << low) - 1,
            above: ((1 << size) - 1) & (u64::MAX << (high + 1)),
            sign: if signed { 1 << high } else { 0 },
        }
    }

    /// Whether `cell` has something in the bits outside.
    fn used(&self, cell: u64) -> bool {
        let above = cell & self.above;
        cell & self.below != 0 || (above != 0 && (cell & self.sign == 0 || above != self.above))
    }
}

/// [`uses_unused_bits`] for a cell of any size, bit by bit.
fn wide_cell_uses(cell: &[u8], low: u32, high: u32, signed: bool) -> bool {
    let bits = |byte: &u8| {
        let byte = *byte;
        (0..8).map(move |bit| byte >> bit & 1 != 0)
    };
    let mut sign = false;
    let mut above = (false, false);
    for (bit, set) in (0_u32..).zip(cell.iter().flat_map(bits)) {
        if bit < low && set {
            return true;
        }
        if bit == high {
            sign = signed && set;
        }
        if bit > high {
            above = (above.0 || set, above.1 || !set);
        }
    }
    let (some_set, some_clear) = above;
    some_set && (!sign || some_clear)
}

/// `frame`, a native one of `YBR_FULL_422`, as one of `YBR_FULL`, color by pixel, with its
/// description; `None` if it is not one whose layout the standard defines.
///
/// Two pixels in a row have two luminance values and then one pair of chrominance values, which is
/// that of both (PS3.3 §C.7.6.3.1.2). The cells are copied as they are.
pub(super) fn repeat_chrominance(
    frame: &[u8],
    description: &PixelDescription,
) -> Result<Option<(Vec<u8>, PixelDescription)>, CodecError> {
    let shared = *description.photometric_interpretation() == PhotometricInterpretation::YbrFull422
        && description.planar_configuration() == Some(PlanarConfiguration::ColorByPixel)
        && description.bits_allocated().is_multiple_of(8);
    if !shared {
        return Ok(None);
    }
    let description = description.clone().with_samples(
        3,
        PhotometricInterpretation::YbrFull,
        Some(PlanarConfiguration::ColorByPixel),
    )?;
    let size = usize::from(description.bits_allocated() / 8);
    let mut full = Vec::new();
    // 6 cells of 4.
    reserve(&mut full, frame.len() / 2 * 3)?;
    for pair in frame.chunks_exact(4 * size) {
        let (luminance, chrominance) = pair.split_at(2 * size);
        for luminance in luminance.chunks_exact(size) {
            full.extend_from_slice(luminance);
            full.extend_from_slice(chrominance);
        }
    }
    Ok(Some((full, description)))
}

/// `frame`, a native one of `YBR_FULL` with three samples, color by pixel, as one color by plane, with
/// its description; `None` for any other frame, which stays as it is.
///
/// The cells are copied as they are: all of the first sample of a pixel, then those of the second
/// and the third (PS3.3 §C.7.6.3.1.3).
pub(super) fn separate_planes(
    frame: &[u8],
    description: &PixelDescription,
) -> Result<Option<(Vec<u8>, PixelDescription)>, CodecError> {
    let by_pixel = *description.photometric_interpretation() == PhotometricInterpretation::YbrFull
        && description.samples_per_pixel() == 3
        && description.planar_configuration() == Some(PlanarConfiguration::ColorByPixel)
        && description.bits_allocated().is_multiple_of(8);
    let size = usize::from(description.bits_allocated() / 8);
    if !by_pixel || size == 0 || !frame.len().is_multiple_of(3 * size) {
        return Ok(None);
    }
    let description = description.clone().with_samples(
        3,
        PhotometricInterpretation::YbrFull,
        Some(PlanarConfiguration::ColorByPlane),
    )?;
    let plane = frame.len() / 3;
    let mut planes = Vec::new();
    reserve(&mut planes, frame.len())?;
    planes.resize(frame.len(), 0);
    for (at, pixel) in frame.chunks_exact(3 * size).enumerate() {
        for (sample, cell) in pixel.chunks_exact(size).enumerate() {
            let start = sample * plane + at * size;
            if let Some(to) = planes.get_mut(start..start + size) {
                to.copy_from_slice(cell);
            }
        }
    }
    Ok(Some((planes, description)))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::dictionary::tags;
    use crate::object::Dataset;

    fn description(interpretation: &str, samples: u16) -> PixelDescription {
        let mut image = Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, samples),
            (tags::PLANAR_CONFIGURATION, 0),
            (tags::ROWS, 1),
            (tags::COLUMNS, 4),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            image.set_u16s(tag, &[value]).unwrap();
        }
        image
            .set_str(tags::PHOTOMETRIC_INTERPRETATION, interpretation)
            .unwrap();
        PixelDescription::of(&image).unwrap()
    }

    fn cell(allocated: u16, stored: u16, high: u16, signed: bool) -> PixelDescription {
        let sample_type = if signed {
            SampleType::Signed
        } else {
            SampleType::Unsigned
        };
        description("MONOCHROME2", 1)
            .with_cell(allocated, stored, high, sample_type)
            .unwrap()
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn zero_and_a_repeated_sign_are_no_use_of_the_other_bits() {
        let used = |cell: u16, description: &PixelDescription| {
            uses_unused_bits(&cell.to_le_bytes(), description)
        };
        let unsigned = cell(16, 12, 11, false);
        assert!(!used(0x0FFF, &unsigned));
        assert!(used(0x1000, &unsigned));
        assert!(used(0xFFFF, &unsigned), "an unsigned sample has no sign");
        let signed = cell(16, 12, 11, true);
        assert!(!used(0xF800, &signed));
        assert!(!used(0x0800, &signed), "nor need a sign be repeated");
        assert!(used(0xF000, &signed), "the sample is not negative");
        assert!(used(0x7800, &signed), "not all of the bits");
        let upper = cell(16, 12, 15, true);
        assert!(!used(0xFFF0, &upper));
        assert!(used(0x0001, &upper));
        let byte = cell(8, 6, 5, true);
        assert!(!uses_unused_bits(&[0xE0], &byte));
        assert!(uses_unused_bits(&[0xA0], &byte));
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(512, 4))]

        /// The two ways to look at a cell agree.
        // Covers: REQ-CODEC-0011
        #[test]
        fn cells_of_any_size_are_read_alike(
            word: u16,
            stored in 1_u16..=16,
            above in 0_u16..16,
            signed: bool,
        ) {
            let high = (stored - 1 + above).min(15);
            let bytes = word.to_le_bytes();
            let low = u32::from(high + 1 - stored);
            prop_assert_eq!(
                uses_unused_bits(&bytes, &cell(16, stored, high, signed)),
                stored < 16 && wide_cell_uses(&bytes, low, high.into(), signed)
            );
        }
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn the_samples_of_a_pixel_go_into_planes() {
        let by_pixel = description("YBR_FULL", 3);
        let frame = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let (planes, planar) = separate_planes(&frame, &by_pixel).unwrap().unwrap();
        assert_eq!(planes, [1, 4, 7, 10, 2, 5, 8, 11, 3, 6, 9, 12]);
        assert_eq!(
            planar.planar_configuration(),
            Some(PlanarConfiguration::ColorByPlane)
        );
        // Cells of 16 bits move whole.
        let wide = by_pixel
            .with_cell(16, 16, 15, SampleType::Unsigned)
            .unwrap();
        let (planes, _) = separate_planes(&frame, &wide).unwrap().unwrap();
        assert_eq!(planes, [1, 2, 7, 8, 3, 4, 9, 10, 5, 6, 11, 12]);

        let rgb = description("RGB", 3);
        assert_eq!(separate_planes(&frame, &rgb).unwrap(), None);
        let (_, by_plane) = separate_planes(&frame, &description("YBR_FULL", 3))
            .unwrap()
            .unwrap();
        assert_eq!(separate_planes(&frame, &by_plane).unwrap(), None);
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn both_pixels_get_the_chrominance_they_share() {
        let shared = description("YBR_FULL_422", 3);
        let frame = [1, 2, 100, 200, 3, 4, 110, 210];
        let (full, description) = repeat_chrominance(&frame, &shared).unwrap().unwrap();
        assert_eq!(full, [1, 100, 200, 2, 100, 200, 3, 110, 210, 4, 110, 210]);
        assert_eq!(
            description.photometric_interpretation().as_str(),
            "YBR_FULL"
        );
        assert_eq!(description.frame_len().unwrap(), 12);

        let by_plane = shared
            .with_samples(
                3,
                PhotometricInterpretation::YbrFull422,
                Some(PlanarConfiguration::ColorByPlane),
            )
            .unwrap();
        assert_eq!(repeat_chrominance(&frame, &by_plane).unwrap(), None);
    }
}
