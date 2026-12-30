//! What a codestream says otherwise than the data set it is in.

use std::fmt;

use crate::codecs::{CodestreamHeader, PhotometricInterpretation, PixelDescription, SampleType};

/// A difference between the attributes of a data set and the compressed frame in it. The frame is
/// decoded as the codestream says (PS3.5 §8.2.1), but for its color space
/// ([`ColorSpace`](Self::ColorSpace)), and the difference is reported beside it, never refused.
///
/// A Planar Configuration (0028,0006) that decoding changes is none: the attribute is not meaningful
/// where compressing reorders the samples (PS3.3 §C.7.6.3.1.3).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Contradiction {
    /// The codestream has another height than Rows (0028,0010).
    Rows {
        /// Rows.
        declared: u16,
        /// The height by the codestream.
        codestream: u32,
    },
    /// The codestream has another width than Columns (0028,0011).
    Columns {
        /// Columns.
        declared: u16,
        /// The width by the codestream.
        codestream: u32,
    },
    /// The codestream has another number of components than Samples per Pixel (0028,0002).
    SamplesPerPixel {
        /// Samples per Pixel.
        declared: u16,
        /// The number of components by the codestream.
        codestream: u16,
    },
    /// The codestream has samples of another precision than Bits Stored (0028,0101).
    BitsStored {
        /// Bits Stored.
        declared: u16,
        /// The precision by the codestream.
        codestream: u16,
    },
    /// The codestream has signed samples where the data set does not, by Pixel Representation
    /// (0028,0103), or unsigned ones where it does.
    Signed {
        /// What the samples are by the data set.
        declared: SampleType,
        /// Whether they are signed by the codestream.
        codestream: bool,
    },
    /// The codestream has samples of another meaning than Photometric Interpretation (0028,0004).
    PhotometricInterpretation {
        /// Photometric Interpretation.
        declared: PhotometricInterpretation,
        /// What the samples mean by the codestream.
        codestream: PhotometricInterpretation,
    },
    /// The codestream has marker segments that say its components are of another color space than
    /// Photometric Interpretation (0028,0004), as an Adobe or a JFIF segment in JPEG can. The frame is
    /// as the data set declares it all the same: PS3.5 §8.2.1 has the color space taken from the
    /// attribute, and advises against the JFIF segment. If the markers are right, the colors of the
    /// frame are wrong; decoded again with the attribute set to `marked`, they are not.
    ColorSpace {
        /// Photometric Interpretation, which the description of the frame follows.
        declared: PhotometricInterpretation,
        /// What the marker segments say.
        marked: PhotometricInterpretation,
    },
    /// The codestream ends before the frame does, or a part of it before its part of the frame. The
    /// bytes that are missing are 0 in the frame. A codec gives this only if it was asked to, as
    /// [`RleLossless::with_missing_filled`](crate::codecs::RleLossless::with_missing_filled),
    /// [`DeflatedImageFrame::with_missing_filled`](crate::codecs::DeflatedImageFrame::with_missing_filled),
    /// [`JpegDecoder::with_missing_filled`](crate::codecs::JpegDecoder::with_missing_filled) and
    /// [`JpegLsDecoder::with_missing_filled`](crate::codecs::JpegLsDecoder::with_missing_filled) do;
    /// otherwise such a codestream is an error.
    Missing {
        /// How many bytes of the frame, one of which only some pixels are missing included.
        len: u64,
    },
    /// Bytes follow the frame, or a part of it that the codestream holds by itself, more than the
    /// one that can pad it to an even length. They are ignored.
    Surplus {
        /// How many, without that one.
        len: u64,
    },
    /// Another one, in the words of the codec that found it.
    Other(String),
}

impl Contradiction {
    /// Where `header` states something else than `declared`, by the order of its fields.
    pub(super) fn between(header: &CodestreamHeader, declared: &PixelDescription) -> Vec<Self> {
        let CodestreamHeader {
            rows,
            columns,
            samples_per_pixel,
            bits_per_sample,
            signed,
            photometric_interpretation,
        } = header;
        let rows = rows
            .filter(|rows| *rows != u32::from(declared.rows()))
            .map(|codestream| Self::Rows {
                declared: declared.rows(),
                codestream,
            });
        let columns = columns
            .filter(|columns| *columns != u32::from(declared.columns()))
            .map(|codestream| Self::Columns {
                declared: declared.columns(),
                codestream,
            });
        let samples_per_pixel = samples_per_pixel
            .filter(|samples| *samples != declared.samples_per_pixel())
            .map(|codestream| Self::SamplesPerPixel {
                declared: declared.samples_per_pixel(),
                codestream,
            });
        let bits_stored = bits_per_sample
            .filter(|bits| *bits != declared.bits_stored())
            .map(|codestream| Self::BitsStored {
                declared: declared.bits_stored(),
                codestream,
            });
        let signed = signed
            .filter(|signed| {
                let stated = if *signed {
                    SampleType::Signed
                } else {
                    SampleType::Unsigned
                };
                stated != declared.sample_type()
            })
            .map(|codestream| Self::Signed {
                declared: declared.sample_type(),
                codestream,
            });
        let photometric_interpretation = photometric_interpretation
            .as_ref()
            .filter(|stated| *stated != declared.photometric_interpretation())
            .map(|codestream| Self::PhotometricInterpretation {
                declared: declared.photometric_interpretation().clone(),
                codestream: codestream.clone(),
            });
        [
            rows,
            columns,
            samples_per_pixel,
            bits_stored,
            signed,
            photometric_interpretation,
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

impl fmt::Display for Contradiction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rows {
                declared,
                codestream,
            } => write!(
                f,
                "the codestream has {codestream} rows, and Rows (0028,0010) is {declared}"
            ),
            Self::Columns {
                declared,
                codestream,
            } => write!(
                f,
                "the codestream has {codestream} columns, and Columns (0028,0011) is {declared}"
            ),
            Self::SamplesPerPixel {
                declared,
                codestream,
            } => write!(
                f,
                "the codestream has {codestream} samples per pixel, and Samples per Pixel \
                 (0028,0002) is {declared}"
            ),
            Self::BitsStored {
                declared,
                codestream,
            } => write!(
                f,
                "the codestream has samples of {codestream} bits, and Bits Stored (0028,0101) is \
                 {declared}"
            ),
            Self::Signed {
                declared,
                codestream,
            } => {
                let codestream = if *codestream { "signed" } else { "unsigned" };
                let declared = match declared {
                    SampleType::Unsigned => "unsigned",
                    SampleType::Signed => "signed",
                    SampleType::Float | SampleType::Double => "floating-point",
                };
                write!(
                    f,
                    "the codestream has {codestream} samples, and the data set declares \
                     {declared} ones"
                )
            }
            Self::PhotometricInterpretation {
                declared,
                codestream,
            } => write!(
                f,
                "the codestream is {codestream}, and Photometric Interpretation (0028,0004) is \
                 {declared}"
            ),
            Self::ColorSpace { declared, marked } => write!(
                f,
                "a marker of the codestream says {marked}, and the frame is {declared} by \
                 Photometric Interpretation (0028,0004)"
            ),
            Self::Missing { len } => {
                write!(f, "{len} bytes of the frame are missing, and 0 in it")
            }
            Self::Surplus { len } => write!(f, "{len} bytes too many follow the frame"),
            Self::Other(text) => f.write_str(text),
        }
    }
}
