//! What is wrong with the attributes a frame is rendered by, and why one is not rendered.

use std::fmt;

use crate::codecs::error::Named;
use crate::codecs::{PhotometricInterpretation, SampleError};
use crate::core::Tag;
use crate::dictionary::tags;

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
        }
    }
}

/// Why a [`Renderer`](crate::codecs::Renderer) does not render a frame: it is not one of
/// grayscale, or what was asked for is not there.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    /// The frame is not a grayscale one: by its Photometric Interpretation (0028,0004) it is one of
    /// color, `PALETTE COLOR` included, or it has several samples per pixel. The library does not
    /// render these yet.
    #[error(
        "a frame of {photometric_interpretation} with {samples_per_pixel} samples per pixel is not \
         grayscale"
    )]
    NotGrayscale {
        /// Photometric Interpretation.
        photometric_interpretation: PhotometricInterpretation,
        /// Samples per Pixel (0028,0002).
        samples_per_pixel: u16,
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
