//! What is wrong with the attributes a frame is rendered by, and why one is not rendered.

use std::fmt;

use crate::codecs::error::sample_kind;
use crate::codecs::{PhotometricInterpretation, SampleError, SampleType};
use crate::core::Tag;
use crate::dictionary::tags;
use crate::object::Named;

/// Something in the data set that contradicts the standard or another attribute, or cannot be used,
/// and that bears on how a frame is rendered. The frame is rendered all the same, in the way each
/// variant says; an application may want to show that it was.
///
/// Items and values are counted from 0 here, as everywhere in the library.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RenderIssue {
    /// Photometric Interpretation (0028,0004) is one the standard does not define, such as
    /// `MONOCHROME`, for an image of one sample per pixel. The frame is shown as `MONOCHROME2`.
    PhotometricInterpretation(PhotometricInterpretation),
    /// The Per-Frame Functional Groups Sequence (5200,9230) has no item for the frame. What all
    /// frames share is used, or else what the data set itself has.
    NoFrameItem {
        /// How many items it has.
        items: usize,
    },
    /// The frame has this functional group of its own, and all frames share one, which PS3.3
    /// §C.7.6.16.1.1 forbids. That of the frame is used.
    InBothGroups {
        /// Pixel Value Transformation Sequence (0028,9145) or Frame VOI LUT Sequence (0028,9132).
        sequence: Tag,
    },
    /// The sequence can have one item, and has more. The first is used, or of the Modality LUT Sequence
    /// (0028,3000) the first whose lookup table can be.
    SeveralItems {
        /// The sequence.
        sequence: Tag,
        /// How many items it has.
        items: usize,
    },
    /// There is a usable Modality LUT and a rescale as well, which PS3.3 §C.11.1 forbids. The LUT is
    /// used.
    ModalityLutAndRescale,
    /// The Rescale Slope (0028,1053) is 0, or it or the Rescale Intercept (0028,1052) is missing or
    /// not one finite number. The stored values are not rescaled.
    RescaleNotUsable {
        /// Rescale Slope, `None` if it is missing or not one number.
        slope: Option<f64>,
        /// Rescale Intercept, `None` if it is missing or not one number.
        intercept: Option<f64>,
    },
    /// The image is an X-Ray angiographic or radiofluoroscopic one whose Pixel Intensity
    /// Relationship (0028,1040) is `LOG` or `DISP`. Its Modality LUT or rescale leads back to the
    /// intensity of the X-Rays (PS3.3 §C.8.7.1.1.2), which is not what is to be displayed (PS3.4
    /// §N.2.1.2), so it is not applied.
    ModalityLutNotForDisplay {
        /// Pixel Intensity Relationship.
        relationship: String,
    },
    /// Windows that are none: a Window Center (0028,1050) or a Window Width (0028,1051) that is not
    /// a finite number or has no counterpart, or a width of 0 or less. They are passed over.
    WindowsNotUsable {
        /// The first of them.
        first: usize,
        /// How many there are.
        count: usize,
    },
    /// The width of the window that is applied is below 1, which `LINEAR` does not have (PS3.3
    /// §C.11.2.1.2.1). It is applied with `LINEAR_EXACT`.
    WindowBelowOne {
        /// The window.
        index: usize,
        /// Its width.
        width: f64,
    },
    /// VOI LUT Function (0028,1056) is none this library knows. The window is applied with `LINEAR`.
    VoiLutFunction(String),
    /// Lookup tables that are none: one without a LUT Descriptor (0028,3002) of three numbers, or
    /// without an entry in LUT Data (0028,3006). They are passed over; without another Modality LUT,
    /// there is the rescale.
    LutsNotUsable {
        /// Modality LUT Sequence (0028,3000) or VOI LUT Sequence (0028,3010).
        sequence: Tag,
        /// The first of them.
        first: usize,
        /// How many there are.
        count: usize,
    },
    /// LUT Data (0028,3006) has another number of entries than the LUT Descriptor (0028,3002) says.
    /// If it has fewer, its last entry goes for the rest; what is beyond the number stated is
    /// ignored.
    LutLength {
        /// Modality LUT Sequence (0028,3000) or VOI LUT Sequence (0028,3010).
        sequence: Tag,
        /// The item of it.
        index: usize,
        /// The number of entries by the descriptor, 65536 where that has a 0.
        stated: usize,
        /// The number of entries there are.
        held: usize,
    },
    /// The LUT Descriptor (0028,3002) gives the entries a number of bits that they do not have: one
    /// that the highest entry does not fit, 0, or more than 16. The output is scaled by the range of
    /// the bits used.
    LutBits {
        /// Modality LUT Sequence (0028,3000) or VOI LUT Sequence (0028,3010).
        sequence: Tag,
        /// The item of it.
        index: usize,
        /// The number of bits by the descriptor.
        stated: u16,
        /// The number used: that of the highest entry, or 16.
        used: u16,
    },
    /// The first value mapped by the LUT Descriptor (0028,3002) is another number by the VR of the
    /// descriptor than by the values it maps (PS3.3 §C.11.1.1.1, §C.11.2.1.1): one above 32767 in US,
    /// where they can be negative, or a negative one in SS, where they are unsigned stored values or
    /// the output of a Modality LUT.
    ///
    /// It is read as the one of the two numbers from which on the table has entries for values there
    /// can be. If both are, it is the unsigned one, unless the table would then run past 65535; if
    /// neither is, it is that of the VR. Where that comes to what the VR has, `used` is the same as
    /// `stated`.
    LutFirstValue {
        /// Modality LUT Sequence (0028,3000) or VOI LUT Sequence (0028,3010).
        sequence: Tag,
        /// The item of it.
        index: usize,
        /// The value by the VR.
        stated: i32,
        /// The value used.
        used: i32,
    },
    /// An attribute of the pixel padding is not one number of its VR, or it is a Pixel Padding Range
    /// Limit (0028,0121) without a Pixel Padding Value (0028,0120), or one of their floating-point
    /// counterparts. It is ignored: without the value there is no padding, and without the limit the
    /// value alone is.
    PaddingNotUsable {
        /// The attribute.
        tag: Tag,
    },
    /// Pixel Padding Value (0028,0120) or Pixel Padding Range Limit (0028,0121) is a value that a
    /// sample of the image cannot have, by Bits Stored (0028,0101).
    ///
    /// If the bits above those stored only extend these, all 0 or all the sign, it is read as a sample
    /// is, by the lowest Bits Stored bits: 65535 is 4095 for unsigned samples of 12 bits. For a range,
    /// that takes that it goes for both ends, where they are not values of a sample already, and that
    /// they do not change places. Otherwise the number stated is kept, `used` is the same as `stated`,
    /// and no sample has it: a value alone is that of no pixel then, and a range has those that are
    /// between its ends.
    PaddingBeyondBits {
        /// The attribute.
        tag: Tag,
        /// Its value, signed if the samples are.
        stated: i32,
        /// The value used.
        used: i32,
    },
    /// The codestream of the frame has marker segments that say its samples are of another color space
    /// than Photometric Interpretation (0028,0004)
    /// ([`Contradiction::ColorSpace`](crate::codecs::Contradiction::ColorSpace)). It is shown by
    /// Photometric Interpretation; if the markers are right, the colors are wrong.
    ColorSpace {
        /// Photometric Interpretation.
        declared: PhotometricInterpretation,
        /// What the marker segments say.
        marked: PhotometricInterpretation,
    },
    /// The descriptors of the three Palette Color Lookup Tables, (0028,1101) to (0028,1103), are not
    /// the same, as PS3.3 §C.7.6.3.1.5 has them. Each color is read by its own.
    PaletteDescriptorsDiffer,
    /// The data of a Palette Color Lookup Table has another number of entries than its descriptor
    /// says. If it has fewer, its last entry goes for the rest; what is beyond the number stated is
    /// ignored.
    PaletteLength {
        /// The data, such as Red Palette Color Lookup Table Data (0028,1201).
        tag: Tag,
        /// The number of entries by the descriptor, 65536 where that has a 0.
        stated: usize,
        /// The number of entries there are.
        held: usize,
    },
    /// The descriptor of a Palette Color Lookup Table gives the entries a number of bits that they do
    /// not have by the length of the data, or by the highest of them. Those used are 8, one byte for
    /// each entry, or 16, of which the higher 8 are shown.
    ///
    /// Entries of 8 bits in 16 each, which PS3.3 §C.7.6.3.1.5 describes, are not reported.
    PaletteBits {
        /// The descriptor, such as Red Palette Color Lookup Table Descriptor (0028,1101).
        tag: Tag,
        /// The number of bits by the descriptor.
        stated: u16,
        /// The number used: 8 or 16.
        used: u16,
    },
    /// The entries of the Palette Color Lookup Tables have 16 bits, and none of the three colors has
    /// one above 255: they are not scaled to the whole range, as PS3.3 §C.7.6.3.1.6 asks. They are
    /// taken for the intensities in 8 bits. Otherwise the image would be black.
    PaletteNotScaled,
    /// The first value mapped by the descriptor of a Palette Color Lookup Table is another number by
    /// its VR than by the pixels, which are signed or not by Pixel Representation (0028,0103) (PS3.3
    /// §C.7.6.3.1.5). It is read as [`LutFirstValue`](Self::LutFirstValue) says.
    PaletteFirstValue {
        /// The descriptor, such as Red Palette Color Lookup Table Descriptor (0028,1101).
        tag: Tag,
        /// The value by the VR.
        stated: i32,
        /// The value used.
        used: i32,
    },
}

impl fmt::Display for RenderIssue {
    #[expect(clippy::too_many_lines, reason = "one text after the other")]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PhotometricInterpretation(term) => write!(
                f,
                "{} is {term}, which is not defined; shown as MONOCHROME2",
                Named(tags::PHOTOMETRIC_INTERPRETATION)
            ),
            Self::NoFrameItem { items } => write!(
                f,
                "{} has {items} items, and none for the frame",
                Named(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
            ),
            Self::InBothGroups { sequence } => write!(
                f,
                "{} is both in {} and in {}; that of the frame is used",
                Named(*sequence),
                Named(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE),
                Named(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
            ),
            Self::SeveralItems { sequence, items } => write!(
                f,
                "{} has {items} items where one is allowed; the first {}is used",
                Named(*sequence),
                if *sequence == tags::MODALITY_LUT_SEQUENCE {
                    "usable one "
                } else {
                    ""
                }
            ),
            Self::ModalityLutAndRescale => write!(
                f,
                "there is both {} and a rescale; the LUT is used",
                Named(tags::MODALITY_LUT_SEQUENCE)
            ),
            Self::RescaleNotUsable { slope, intercept } => {
                let number = |number: &Option<f64>| {
                    number.map_or_else(|| "not one number".to_owned(), |number| number.to_string())
                };
                write!(
                    f,
                    "{} is {} and {} is {}; the values are not rescaled",
                    Named(tags::RESCALE_SLOPE),
                    number(slope),
                    Named(tags::RESCALE_INTERCEPT),
                    number(intercept)
                )
            }
            Self::ModalityLutNotForDisplay { relationship } => write!(
                f,
                "{} is {relationship}, so the Modality LUT or the rescale is not for display, and \
                 not applied",
                Named(tags::PIXEL_INTENSITY_RELATIONSHIP)
            ),
            Self::WindowsNotUsable { first, count } => write!(
                f,
                "{count} of the windows of {} and {}, the first of them number {first}, counted \
                 from 0, cannot be used",
                Named(tags::WINDOW_CENTER),
                Named(tags::WINDOW_WIDTH)
            ),
            Self::WindowBelowOne { index, width } => write!(
                f,
                "{} number {index}, counted from 0, is {width}, too narrow for LINEAR; applied \
                 with LINEAR_EXACT",
                Named(tags::WINDOW_WIDTH)
            ),
            Self::VoiLutFunction(code) => write!(
                f,
                "{} is {code:?}, which is not known; LINEAR is used",
                Named(tags::VOILUT_FUNCTION)
            ),
            Self::LutsNotUsable {
                sequence,
                first,
                count,
            } => write!(
                f,
                "{count} of the items of {}, the first of them number {first}, counted from 0, \
                 hold no lookup table",
                Named(*sequence)
            ),
            Self::LutLength {
                sequence,
                index,
                stated,
                held,
            } => write!(
                f,
                "the lookup table of {}, item {index}, counted from 0, has {held} entries, and its \
                 descriptor says {stated}",
                Named(*sequence)
            ),
            Self::LutBits {
                sequence,
                index,
                stated,
                used,
            } => write!(
                f,
                "the lookup table of {}, item {index}, counted from 0, does not have entries of \
                 {stated} bits as its descriptor says; {used} are used",
                Named(*sequence)
            ),
            Self::LutFirstValue {
                sequence,
                index,
                stated,
                used,
            } if stated == used => write!(
                f,
                "the first value mapped by {}, item {index}, counted from 0, is {stated} by its \
                 VR, which is not the one for the values it is applied to; kept as it is, as the \
                 other number does not fit them better",
                Named(*sequence)
            ),
            Self::LutFirstValue {
                sequence,
                index,
                stated,
                used,
            } => write!(
                f,
                "the first value mapped by {}, item {index}, counted from 0, is {stated} by its \
                 VR; read as {used}, which fits the values it is applied to better",
                Named(*sequence)
            ),
            Self::PaddingNotUsable { tag } => {
                write!(f, "{} cannot be used, and is ignored", Named(*tag))
            }
            Self::PaddingBeyondBits { tag, stated, used } if stated == used => write!(
                f,
                "{} is {stated}, which is beyond {}; kept as it is, though no pixel can have it",
                Named(*tag),
                Named(tags::BITS_STORED)
            ),
            Self::PaddingBeyondBits { tag, stated, used } => write!(
                f,
                "{} is {stated}, which is beyond {}; read as {used}, by its lowest bits",
                Named(*tag),
                Named(tags::BITS_STORED)
            ),
            Self::ColorSpace { declared, marked } => write!(
                f,
                "a marker of the codestream says {marked}, and the frame is shown as {declared}, by \
                 {}; its colors can be wrong",
                Named(tags::PHOTOMETRIC_INTERPRETATION)
            ),
            Self::PaletteDescriptorsDiffer => f.write_str(
                "the descriptors of the red, green and blue Palette Color Lookup Tables are not the \
                 same; each color is read by its own",
            ),
            Self::PaletteLength { tag, stated, held } => write!(
                f,
                "{} has {held} entries, and its descriptor says {stated}",
                Named(*tag)
            ),
            Self::PaletteBits { tag, stated, used } => write!(
                f,
                "{} says entries of {stated} bits, and they are read as {used} bits",
                Named(*tag)
            ),
            Self::PaletteNotScaled => f.write_str(
                "the Palette Color Lookup Tables have entries of 16 bits and none above 255; shown \
                 as intensities in 8 bits",
            ),
            Self::PaletteFirstValue { tag, stated, used } if stated == used => write!(
                f,
                "the first value mapped by {} is {stated} by its VR, which is not the one for the \
                 pixels; kept as it is, as the other number does not fit them better",
                Named(*tag)
            ),
            Self::PaletteFirstValue { tag, stated, used } => write!(
                f,
                "the first value mapped by {} is {stated} by its VR; read as {used}, which fits the \
                 pixels better",
                Named(*tag)
            ),
        }
    }
}

/// Why a [`Renderer`](crate::codecs::Renderer) does not render a frame: it is of a kind that is not
/// shown, or what it takes or what was asked for is not there.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    /// The library does not show frames of this kind. It shows one sample per pixel in
    /// `MONOCHROME1`, `MONOCHROME2`, `PALETTE COLOR` or a Photometric Interpretation (0028,0004) that
    /// the standard does not define, integers in `RGB`, and unsigned ones of up to 16 bits, in cells
    /// of whole bytes, in `YBR_FULL` and `YBR_FULL_422`.
    #[error(
        "a frame of {photometric_interpretation} with {samples_per_pixel} samples per pixel, each \
         one {}, cannot be shown",
        sample_kind(*sample_type, *bits_stored)
    )]
    Unsupported {
        /// Photometric Interpretation.
        photometric_interpretation: PhotometricInterpretation,
        /// Samples per Pixel (0028,0002).
        samples_per_pixel: u16,
        /// What the samples are.
        sample_type: SampleType,
        /// Bits Stored (0028,0101).
        bits_stored: u16,
    },

    /// The frame is one of `PALETTE COLOR`, and the data set has no lookup table that can be used for
    /// one of the three colors: a descriptor of three numbers, and data with an entry (PS3.3
    /// §C.7.6.3.1.5, §C.7.6.3.1.6). It is also given, with the red descriptor, where only the frame
    /// is one of `PALETTE COLOR` by its own description and the data set is not: its tables are not read
    /// then.
    #[error(
        "{} gives no lookup table for the colors{}",
        Named(*tag),
        if *segmented { "; there is a segmented one, which is not supported" } else { "" }
    )]
    NoPalette {
        /// The attribute that is missing or cannot be used: a descriptor, such as Red Palette Color
        /// Lookup Table Descriptor (0028,1101), or data, such as Red Palette Color Lookup Table Data
        /// (0028,1201).
        tag: Tag,
        /// Whether the color has a segmented table instead, such as Segmented Red Palette Color
        /// Lookup Table Data (0028,1221), which the library does not read.
        segmented: bool,
    },

    /// The frame has no samples that can be read as numbers.
    #[error(transparent)]
    Samples(#[from] SampleError),

    /// The buffer does not have the length of the rendered frame
    /// ([`Renderer::rendered_len`](crate::codecs::Renderer::rendered_len)).
    #[error("the buffer has {actual} bytes, and the rendered frame takes {expected}")]
    BufferLength {
        /// The bytes the rendered frame takes.
        expected: usize,
        /// The length of the buffer.
        actual: usize,
    },

    /// The data set has no window of this number for the frame, or not one that can be used
    /// ([`Renderer::windows`](crate::codecs::Renderer::windows)).
    #[error("there is no usable window {index}, counted from 0, for frame {frame}, counted from 0")]
    NoWindow {
        /// The frame.
        frame: usize,
        /// The window asked for.
        index: usize,
    },

    /// The data set has no VOI LUT of this number for the frame, or not one that can be used
    /// ([`Renderer::voi_luts`](crate::codecs::Renderer::voi_luts)).
    #[error(
        "there is no usable VOI LUT {index}, counted from 0, for frame {frame}, counted from 0"
    )]
    NoVoiLut {
        /// The frame.
        frame: usize,
        /// The VOI LUT asked for.
        index: usize,
    },

    /// The full range was asked for of floating-point samples, whose range is that of all the
    /// numbers there are. After a Modality LUT there is one.
    #[error("floating-point samples have no full range to show")]
    NoFullRange,

    /// The value was left unread
    /// ([`ReadOptions::defer_values_above`](crate::parser::ReadOptions::defer_values_above)), and
    /// the frame is rendered by it: use [`Renderer::open`](crate::codecs::Renderer::open).
    #[error("{} was left unread; use `Renderer::open`", Named(*tag))]
    Unread {
        /// The attribute.
        tag: Tag,
    },
}
