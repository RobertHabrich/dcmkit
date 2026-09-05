/// A DICOM Value Representation (VR): the data type of an attribute's value (PS3.5 §6.2).
///
/// Includes the binary/text VRs defined by the standard. Use [`Vr::code`] for the two-letter
/// code and [`Vr::from_code`] to parse one.
///
/// # Examples
/// ```
/// use dicom_core::Vr;
///
/// assert_eq!(Vr::Pn.code(), "PN");
/// assert_eq!(Vr::from_code(*b"UI"), Some(Vr::Ui));
/// assert_eq!(Vr::from_code(*b"ZZ"), None);
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum Vr {
    /// Application Entity.
    Ae,
    /// Age String.
    As,
    /// Attribute Tag.
    At,
    /// Code String.
    Cs,
    /// Date.
    Da,
    /// Decimal String.
    Ds,
    /// Date Time.
    Dt,
    /// Floating Point Double.
    Fd,
    /// Floating Point Single.
    Fl,
    /// Integer String.
    Is,
    /// Long String.
    Lo,
    /// Long Text.
    Lt,
    /// Other Byte.
    Ob,
    /// Other Double.
    Od,
    /// Other Float.
    Of,
    /// Other Long.
    Ol,
    /// Other Very Long.
    Ov,
    /// Other Word.
    Ow,
    /// Person Name.
    Pn,
    /// Short String.
    Sh,
    /// Signed Long.
    Sl,
    /// Sequence of Items.
    Sq,
    /// Signed Short.
    Ss,
    /// Short Text.
    St,
    /// Signed Very Long.
    Sv,
    /// Time.
    Tm,
    /// Unlimited Characters.
    Uc,
    /// Unique Identifier (UID).
    Ui,
    /// Unsigned Long.
    Ul,
    /// Unknown.
    Un,
    /// Universal Resource Identifier / Locator (URI/URL).
    Ur,
    /// Unsigned Short.
    Us,
    /// Unlimited Text.
    Ut,
    /// Unsigned Very Long.
    Uv,
}

impl Vr {
    /// Every VR variant, for iteration and exhaustiveness testing.
    pub const ALL: &'static [Vr] = &[
        Vr::Ae,
        Vr::As,
        Vr::At,
        Vr::Cs,
        Vr::Da,
        Vr::Ds,
        Vr::Dt,
        Vr::Fd,
        Vr::Fl,
        Vr::Is,
        Vr::Lo,
        Vr::Lt,
        Vr::Ob,
        Vr::Od,
        Vr::Of,
        Vr::Ol,
        Vr::Ov,
        Vr::Ow,
        Vr::Pn,
        Vr::Sh,
        Vr::Sl,
        Vr::Sq,
        Vr::Ss,
        Vr::St,
        Vr::Sv,
        Vr::Tm,
        Vr::Uc,
        Vr::Ui,
        Vr::Ul,
        Vr::Un,
        Vr::Ur,
        Vr::Us,
        Vr::Ut,
        Vr::Uv,
    ];

    /// Returns the two-letter code for this VR, e.g. `"PN"`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Vr::Ae => "AE",
            Vr::As => "AS",
            Vr::At => "AT",
            Vr::Cs => "CS",
            Vr::Da => "DA",
            Vr::Ds => "DS",
            Vr::Dt => "DT",
            Vr::Fd => "FD",
            Vr::Fl => "FL",
            Vr::Is => "IS",
            Vr::Lo => "LO",
            Vr::Lt => "LT",
            Vr::Ob => "OB",
            Vr::Od => "OD",
            Vr::Of => "OF",
            Vr::Ol => "OL",
            Vr::Ov => "OV",
            Vr::Ow => "OW",
            Vr::Pn => "PN",
            Vr::Sh => "SH",
            Vr::Sl => "SL",
            Vr::Sq => "SQ",
            Vr::Ss => "SS",
            Vr::St => "ST",
            Vr::Sv => "SV",
            Vr::Tm => "TM",
            Vr::Uc => "UC",
            Vr::Ui => "UI",
            Vr::Ul => "UL",
            Vr::Un => "UN",
            Vr::Ur => "UR",
            Vr::Us => "US",
            Vr::Ut => "UT",
            Vr::Uv => "UV",
        }
    }

    /// Parses a VR from its two-letter code, returning `None` if it is not a known VR.
    #[must_use]
    pub const fn from_code(code: [u8; 2]) -> Option<Vr> {
        let vr = match &code {
            b"AE" => Vr::Ae,
            b"AS" => Vr::As,
            b"AT" => Vr::At,
            b"CS" => Vr::Cs,
            b"DA" => Vr::Da,
            b"DS" => Vr::Ds,
            b"DT" => Vr::Dt,
            b"FD" => Vr::Fd,
            b"FL" => Vr::Fl,
            b"IS" => Vr::Is,
            b"LO" => Vr::Lo,
            b"LT" => Vr::Lt,
            b"OB" => Vr::Ob,
            b"OD" => Vr::Od,
            b"OF" => Vr::Of,
            b"OL" => Vr::Ol,
            b"OV" => Vr::Ov,
            b"OW" => Vr::Ow,
            b"PN" => Vr::Pn,
            b"SH" => Vr::Sh,
            b"SL" => Vr::Sl,
            b"SQ" => Vr::Sq,
            b"SS" => Vr::Ss,
            b"ST" => Vr::St,
            b"SV" => Vr::Sv,
            b"TM" => Vr::Tm,
            b"UC" => Vr::Uc,
            b"UI" => Vr::Ui,
            b"UL" => Vr::Ul,
            b"UN" => Vr::Un,
            b"UR" => Vr::Ur,
            b"US" => Vr::Us,
            b"UT" => Vr::Ut,
            b"UV" => Vr::Uv,
            _ => return None,
        };
        Some(vr)
    }
}

#[cfg(test)]
mod tests {
    use super::Vr;

    #[test]
    fn code_from_code_round_trip_for_all_vrs() {
        for &vr in Vr::ALL {
            let code = vr.code();
            let bytes: [u8; 2] = code.as_bytes().try_into().expect("VR codes are two bytes");
            assert_eq!(
                Vr::from_code(bytes),
                Some(vr),
                "round trip failed for {code}"
            );
        }
    }

    #[test]
    fn all_contains_every_distinct_code() {
        let mut codes: Vec<&str> = Vr::ALL.iter().map(|v| v.code()).collect();
        codes.sort_unstable();
        let distinct = codes.len();
        codes.dedup();
        assert_eq!(codes.len(), distinct, "duplicate VR codes in ALL");
    }

    #[test]
    fn unknown_code_is_none() {
        assert_eq!(Vr::from_code(*b"ZZ"), None);
        assert_eq!(Vr::from_code(*b"  "), None);
    }
}
