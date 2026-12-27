//! Photometric Interpretation (0028,0004), typed (PS3.3 §C.7.6.3.1.2).

use std::fmt;

/// What the samples of a pixel mean: the value of Photometric Interpretation (0028,0004) (PS3.3
/// §C.7.6.3.1.2).
///
/// There is a variant for each Defined Term, the retired ones included. The standard permits other
/// values, whose meaning it does not define; [`Other`](Self::Other) keeps one as it was read. A
/// term that a later edition of the standard defines gets a variant of its own then, and is no
/// longer `Other`: compare the text of a value ([`as_str`](Self::as_str)) rather than match on
/// `Other` for a term this version does not know.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PhotometricInterpretation {
    /// `MONOCHROME1`: one sample, the minimum displayed as white.
    Monochrome1,
    /// `MONOCHROME2`: one sample, the minimum displayed as black.
    Monochrome2,
    /// `PALETTE COLOR`: one sample, an index into the Palette Color Lookup Tables.
    PaletteColor,
    /// `RGB`: red, green and blue.
    Rgb,
    /// `HSV`: hue, saturation and value. Retired (PS3.3-2001).
    Hsv,
    /// `ARGB`: RGB with an alpha sample. Retired (PS3.3-2001).
    Argb,
    /// `CMYK`: cyan, magenta, yellow and black. Retired (PS3.3-2001).
    Cmyk,
    /// `YBR_FULL`: luminance and two chrominances, over the full range of the sample.
    YbrFull,
    /// `YBR_FULL_422`: as `YBR_FULL`, two pixels of a row sharing their chrominance samples.
    YbrFull422,
    /// `YBR_PARTIAL_422`: as `YBR_FULL_422`, over a part of the sample's range. Retired
    /// (PS3.3-2017b).
    YbrPartial422,
    /// `YBR_PARTIAL_420`: over a part of the range, four pixels in a square sharing their
    /// chrominance samples. For encapsulated pixel data only.
    YbrPartial420,
    /// `YBR_ICT`: the irreversible color transformation of JPEG 2000. For encapsulated pixel data
    /// only.
    YbrIct,
    /// `YBR_RCT`: the reversible color transformation of JPEG 2000. For encapsulated pixel data
    /// only.
    YbrRct,
    /// `XYB`: the color space of JPEG XL modeled on human vision.
    Xyb,
    /// A value the standard does not define, as it was read, without the spaces around it and the
    /// NULs that end it, which [`from_code`](Self::from_code) drops as padding.
    ///
    /// [`from_code`](Self::from_code) never gives this for one of the terms above, so a value
    /// built with one of them by hand is not equal to the one read.
    Other(String),
}

impl PhotometricInterpretation {
    /// The interpretation `code` names. The spaces around a CS value are insignificant (PS3.5
    /// Table 6.2-1) and are dropped, and so are NULs at its end, among the spaces there or not: a
    /// lenient reading, of writers that pad with NUL what PS3.5 §6.2 pads with a space. Everything
    /// else counts, the case of the letters and a NUL elsewhere included.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::PhotometricInterpretation;
    ///
    /// let palette = PhotometricInterpretation::from_code("PALETTE COLOR ");
    /// assert_eq!(palette, PhotometricInterpretation::PaletteColor);
    /// let padded = PhotometricInterpretation::from_code("MONOCHROME2\0");
    /// assert_eq!(padded, PhotometricInterpretation::Monochrome2);
    /// let other = PhotometricInterpretation::from_code("MONOCHROME");
    /// assert_eq!(other, PhotometricInterpretation::Other("MONOCHROME".to_owned()));
    /// assert_eq!(other.as_str(), "MONOCHROME");
    /// ```
    #[must_use]
    pub fn from_code(code: &str) -> Self {
        match without_padding(code).trim_start_matches(' ') {
            "MONOCHROME1" => Self::Monochrome1,
            "MONOCHROME2" => Self::Monochrome2,
            "PALETTE COLOR" => Self::PaletteColor,
            "RGB" => Self::Rgb,
            "HSV" => Self::Hsv,
            "ARGB" => Self::Argb,
            "CMYK" => Self::Cmyk,
            "YBR_FULL" => Self::YbrFull,
            "YBR_FULL_422" => Self::YbrFull422,
            "YBR_PARTIAL_422" => Self::YbrPartial422,
            "YBR_PARTIAL_420" => Self::YbrPartial420,
            "YBR_ICT" => Self::YbrIct,
            "YBR_RCT" => Self::YbrRct,
            "XYB" => Self::Xyb,
            other => Self::Other(other.to_owned()),
        }
    }

    /// The value as the attribute holds it: the Defined Term, or the text of
    /// [`Other`](Self::Other).
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Monochrome1 => "MONOCHROME1",
            Self::Monochrome2 => "MONOCHROME2",
            Self::PaletteColor => "PALETTE COLOR",
            Self::Rgb => "RGB",
            Self::Hsv => "HSV",
            Self::Argb => "ARGB",
            Self::Cmyk => "CMYK",
            Self::YbrFull => "YBR_FULL",
            Self::YbrFull422 => "YBR_FULL_422",
            Self::YbrPartial422 => "YBR_PARTIAL_422",
            Self::YbrPartial420 => "YBR_PARTIAL_420",
            Self::YbrIct => "YBR_ICT",
            Self::YbrRct => "YBR_RCT",
            Self::Xyb => "XYB",
            Self::Other(code) => code,
        }
    }

    /// The Samples per Pixel (0028,0002) the interpretation goes with (PS3.3 §C.7.6.3.1.1,
    /// §C.7.6.3.1.2; of the retired terms, PS3.3-2001); `None` for one the standard does not
    /// define.
    pub(in crate::codecs) const fn samples_per_pixel(&self) -> Option<u16> {
        match self {
            Self::Monochrome1 | Self::Monochrome2 | Self::PaletteColor => Some(1),
            Self::Rgb
            | Self::Hsv
            | Self::YbrFull
            | Self::YbrFull422
            | Self::YbrPartial422
            | Self::YbrPartial420
            | Self::YbrIct
            | Self::YbrRct
            | Self::Xyb => Some(3),
            Self::Argb | Self::Cmyk => Some(4),
            Self::Other(_) => None,
        }
    }
}

/// `text` without the padding at its end: spaces, and NULs, with which some writers pad although
/// PS3.5 §6.2 pads only a UI with them.
pub(in crate::codecs) fn without_padding(text: &str) -> &str {
    text.trim_end_matches([' ', '\0'])
}

/// The value as the attribute holds it ([`as_str`](PhotometricInterpretation::as_str)).
impl fmt::Display for PhotometricInterpretation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
