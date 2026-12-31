//! What is the same in encoding a frame without loss as JPEG Lossless and as JPEG-LS: which frames
//! PS3.5 permits, how the encoded one is described, which JPEG 2000 has too, and the identifiers of its
//! components.

use crate::codecs::writer::Component;
use crate::codecs::{
    PhotometricInterpretation, PixelDescription, PixelDescriptionError, PlanarConfiguration,
    SampleType,
};

/// Why a frame cannot be encoded: each codec has the same variants in an error of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Refused {
    /// The samples are floating-point numbers.
    FloatingPoint,
    /// Bits Stored are not from 2 to 16, or Bits Allocated not 8 or 16.
    Precision {
        bits_allocated: u16,
        bits_stored: u16,
    },
    /// The standard does not permit the interpretation, or not with samples of this type.
    NotPermitted {
        photometric_interpretation: PhotometricInterpretation,
        bits_stored: u16,
        sample_type: SampleType,
    },
}

/// Checks that the lossless transfer syntaxes of both may hold a frame of `description` as it is, by PS3.5
/// Table 8.2.1-2 and Table 8.2.3-1, which permit the same, and for the precision by T.81 §B.2.2, as only
/// the second table leaves 1 bit out.
pub(super) fn check_permitted(description: &PixelDescription) -> Result<(), Refused> {
    use PhotometricInterpretation::{Monochrome1, Monochrome2, PaletteColor, Rgb, YbrFull};
    let sample_type = description.sample_type();
    if let SampleType::Float | SampleType::Double = sample_type {
        return Err(Refused::FloatingPoint);
    }
    let (bits_allocated, bits_stored) = (description.bits_allocated(), description.bits_stored());
    if !matches!(bits_allocated, 8 | 16) || !(2..=16).contains(&bits_stored) {
        return Err(Refused::Precision {
            bits_allocated,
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
    Err(Refused::NotPermitted {
        photometric_interpretation: interpretation.clone(),
        bits_stored,
        sample_type,
    })
}

/// The description of a frame of `description` once it is encoded: a codestream has only the Bits
/// Stored of a sample, which are the low bits of the smallest cell for them, and no planes.
pub(super) fn described(
    description: &PixelDescription,
) -> Result<PixelDescription, PixelDescriptionError> {
    let bits = description.bits_stored();
    let allocated = if bits <= 8 { 8 } else { 16 };
    description
        .clone()
        .with_samples(
            description.samples_per_pixel(),
            description.photometric_interpretation().clone(),
            Some(PlanarConfiguration::ColorByPixel),
        )?
        .with_cell(allocated, bits, bits - 1, description.sample_type())
}

/// The components of a frame of `description`, which [`check_permitted`] permits.
pub(super) fn components(description: &PixelDescription) -> &'static [Component] {
    let rgb = *description.photometric_interpretation() == PhotometricInterpretation::Rgb;
    match (description.samples_per_pixel(), rgb) {
        (1, _) => &GRAY,
        (_, true) => &RGB,
        _ => &YBR,
    }
}

const fn component(identifier: u8) -> Component {
    // Tq of the frame header and Ta of the scan header are 0 in a lossless process (T.81 Table B.2,
    // Table B.3). Td could be any of 0 to 3: all components sharing the table 0 is a choice. In JPEG-LS,
    // 0 is no mapping table (T.87 §C.2.3).
    Component {
        identifier,
        sampling: (1, 1),
        destination: 0,
    }
}

const GRAY: [Component; 1] = [component(1)];
const YBR: [Component; 3] = [component(1), component(2), component(3)];
const RGB: [Component; 3] = [component(b'R'), component(b'G'), component(b'B')];
