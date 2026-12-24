/// A DICOM Value Representation (VR): the data type of an attribute's value (PS3.5 §6.2).
///
/// Every VR of PS3.5 Table 6.2-1. Use [`Vr::code`] for the two-letter code and [`Vr::from_code`]
/// to parse one. The per-VR properties of the table — character repertoire, length of value and
/// padding — are [`Vr::repertoire`], [`Vr::value_length`] and [`Vr::padding`].
///
/// # Examples
/// ```
/// use dcmkit::core::{CharacterRepertoire, ValueLength, Vr};
///
/// assert_eq!(Vr::Pn.code(), "PN");
/// assert_eq!(Vr::from_code(*b"UI"), Some(Vr::Ui));
/// assert_eq!(Vr::from_code(*b"ZZ"), None);
///
/// assert_eq!(Vr::Pn.repertoire(), CharacterRepertoire::SpecificCharacterSet);
/// assert!(Vr::Pn.uses_specific_character_set());
/// assert_eq!(Vr::Pn.value_length(), ValueLength::MaxChars(64));
/// assert_eq!(Vr::Pn.padding(), Some(b' '));
///
/// assert_eq!(Vr::Ui.padding(), Some(0));
/// assert_eq!(Vr::Us.value_length(), ValueLength::Fixed(2));
/// assert_eq!(Vr::Us.padding(), None);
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

    /// The class of character repertoire the values of this VR are drawn from (PS3.5 Table 6.2-1,
    /// "Character Repertoire").
    #[must_use]
    pub const fn repertoire(self) -> CharacterRepertoire {
        match self {
            // Binary values and sequences: "not applicable".
            Vr::At
            | Vr::Fd
            | Vr::Fl
            | Vr::Ob
            | Vr::Od
            | Vr::Of
            | Vr::Ol
            | Vr::Ov
            | Vr::Ow
            | Vr::Sl
            | Vr::Sq
            | Vr::Ss
            | Vr::Sv
            | Vr::Ul
            | Vr::Un
            | Vr::Us
            | Vr::Uv => CharacterRepertoire::NotApplicable,
            // "… of Default Character Repertoire" (a fixed subset of it).
            Vr::Ae
            | Vr::As
            | Vr::Cs
            | Vr::Da
            | Vr::Ds
            | Vr::Dt
            | Vr::Is
            | Vr::Tm
            | Vr::Ui
            | Vr::Ur => CharacterRepertoire::Default,
            // "Default Character Repertoire and/or as defined by (0008,0005)".
            Vr::Lo | Vr::Lt | Vr::Pn | Vr::Sh | Vr::St | Vr::Uc | Vr::Ut => {
                CharacterRepertoire::SpecificCharacterSet
            }
        }
    }

    /// Returns `true` if a value field of this VR holds multiple values separated by BACKSLASH
    /// (`5CH`) (PS3.5 §6.4): the character-string VRs other than LT, ST, UR and UT, which always
    /// have a Value Multiplicity of one and may contain the backslash as data. Binary VRs
    /// concatenate their fixed-length values without a delimiter, and are `false` here too.
    #[must_use]
    pub const fn is_backslash_delimited(self) -> bool {
        match self.repertoire() {
            CharacterRepertoire::NotApplicable => false,
            CharacterRepertoire::Default | CharacterRepertoire::SpecificCharacterSet => {
                !matches!(self, Vr::Lt | Vr::St | Vr::Ur | Vr::Ut)
            }
        }
    }

    /// Returns `true` if values of this VR are decoded under Specific Character Set (0008,0005)
    /// — that is, [`Vr::repertoire`] is [`CharacterRepertoire::SpecificCharacterSet`]
    /// (PS3.5 §6.1.2.3): LO, LT, PN, SH, ST, UC and UT.
    #[must_use]
    pub const fn uses_specific_character_set(self) -> bool {
        matches!(self.repertoire(), CharacterRepertoire::SpecificCharacterSet)
    }

    /// The length constraint on a single value of this VR (PS3.5 Table 6.2-1, "Length of Value").
    ///
    /// The maxima of DA, DT and TM are those of ordinary values; a Query with Range Matching
    /// (PS3.4 §C.2.2.2.5) allows 18, 54 and 28 bytes respectively. PN's maximum applies per
    /// component group.
    #[must_use]
    #[allow(
        clippy::match_same_arms,
        reason = "one arm per table row, in the table's order"
    )]
    pub const fn value_length(self) -> ValueLength {
        match self {
            Vr::Ae => ValueLength::MaxBytes(16),
            Vr::As => ValueLength::Fixed(4),
            Vr::At => ValueLength::Fixed(4),
            Vr::Cs => ValueLength::MaxBytes(16),
            Vr::Da => ValueLength::Fixed(8),
            Vr::Ds => ValueLength::MaxBytes(16),
            Vr::Dt => ValueLength::MaxBytes(26),
            Vr::Fd => ValueLength::Fixed(8),
            Vr::Fl => ValueLength::Fixed(4),
            Vr::Is => ValueLength::MaxBytes(12),
            Vr::Lo => ValueLength::MaxChars(64),
            Vr::Lt => ValueLength::MaxChars(10240),
            Vr::Ob => ValueLength::MaxBytes(u32::MAX - 1),
            Vr::Od => ValueLength::MaxBytes(u32::MAX - 7),
            Vr::Of => ValueLength::MaxBytes(u32::MAX - 3),
            Vr::Ol => ValueLength::MaxBytes(u32::MAX - 3),
            Vr::Ov => ValueLength::MaxBytes(u32::MAX - 7),
            Vr::Ow => ValueLength::MaxBytes(u32::MAX - 1),
            Vr::Pn => ValueLength::MaxChars(64),
            Vr::Sh => ValueLength::MaxChars(16),
            Vr::Sl => ValueLength::Fixed(4),
            Vr::Sq => ValueLength::MaxBytes(u32::MAX - 1),
            Vr::Ss => ValueLength::Fixed(2),
            Vr::St => ValueLength::MaxChars(1024),
            Vr::Sv => ValueLength::Fixed(8),
            Vr::Tm => ValueLength::MaxBytes(14),
            Vr::Uc => ValueLength::MaxBytes(u32::MAX - 1),
            Vr::Ui => ValueLength::MaxBytes(64),
            Vr::Ul => ValueLength::Fixed(4),
            Vr::Un => ValueLength::Any,
            Vr::Ur => ValueLength::MaxBytes(u32::MAX - 1),
            Vr::Us => ValueLength::Fixed(2),
            Vr::Ut => ValueLength::MaxBytes(u32::MAX - 1),
            Vr::Uv => ValueLength::Fixed(8),
        }
    }

    /// The byte that pads an odd-length value field to even length (PS3.5 §6.2): SPACE (`20H`)
    /// for character-string VRs, NULL (`00H`) for UI and OB, and `None` for VRs whose values are
    /// even-length by construction (fixed-size binary VRs, the word streams OW/OL/OV/OF/OD, and SQ).
    ///
    /// The standard names no padding byte for UN; as an octet stream whose encoding is unknown
    /// (PS3.5 §6.2.2) it is padded like OB, with NULL.
    #[must_use]
    pub const fn padding(self) -> Option<u8> {
        match self.repertoire() {
            CharacterRepertoire::Default | CharacterRepertoire::SpecificCharacterSet => {
                if matches!(self, Vr::Ui) {
                    Some(0x00)
                } else {
                    Some(b' ')
                }
            }
            CharacterRepertoire::NotApplicable => match self {
                Vr::Ob | Vr::Un => Some(0x00),
                _ => None,
            },
        }
    }
}

/// Formats the two-letter code, e.g. `PN`.
impl core::fmt::Display for Vr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.code())
    }
}

/// The class of character repertoire a VR's values are drawn from (PS3.5 §6.1, Table 6.2-1).
///
/// Only the class is modelled; the per-VR subsets of the Default Character Repertoire (digits for
/// DA, uppercase and `_` for CS, …) and the control characters each VR excludes are documented in
/// Table 6.2-1 and are the concern of value validation, not of the VR itself.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum CharacterRepertoire {
    /// Not a character string: binary values and sequences.
    NotApplicable,
    /// The Default Character Repertoire (PS3.5 §6.1.2.1) or a fixed subset of it, unaffected by
    /// Specific Character Set (0008,0005).
    Default,
    /// The Default Character Repertoire and/or the repertoire(s) selected by Specific Character
    /// Set (0008,0005) (PS3.5 §6.1.2.3).
    SpecificCharacterSet,
}

/// The length constraint on a single value of a VR (PS3.5 Table 6.2-1, "Length of Value").
///
/// The unit follows the table: bytes, except for the VRs whose repertoire Specific Character Set
/// can extend, where the standard specifies characters "because the mapping from a character to
/// the number of bytes used for that character's encoding may be dependent on the character set
/// used" (PS3.5 §6.1.2.3).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum ValueLength {
    /// Exactly this many bytes.
    Fixed(u32),
    /// At most this many bytes.
    MaxBytes(u32),
    /// At most this many characters.
    MaxChars(u32),
    /// "Any length valid for any of the other DICOM Value Representations" (UN).
    Any,
}

#[cfg(test)]
mod tests {
    use super::{CharacterRepertoire, ValueLength, Vr};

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

    #[test]
    fn every_vr_of_the_current_edition_is_defined() {
        // Covers: REQ-CORE-0001
        let expected = [
            "AE", "AS", "AT", "CS", "DA", "DS", "DT", "FD", "FL", "IS", "LO", "LT", "OB", "OD",
            "OF", "OL", "OV", "OW", "PN", "SH", "SL", "SQ", "SS", "ST", "SV", "TM", "UC", "UI",
            "UL", "UN", "UR", "US", "UT", "UV",
        ];
        let actual: Vec<&str> = Vr::ALL.iter().map(|v| v.code()).collect();
        assert_eq!(actual, expected);
    }

    /// PS3.5 2026e Table 6.2-1, transcribed row by row: (VR, repertoire, length, padding).
    #[test]
    fn property_table_matches_ps35_table_6_2_1() {
        // Covers: REQ-CORE-0001
        use CharacterRepertoire::{Default, NotApplicable, SpecificCharacterSet};
        use ValueLength::{Any, Fixed, MaxBytes, MaxChars};
        const SPACE: Option<u8> = Some(b' ');
        const NULL: Option<u8> = Some(0x00);
        let table = [
            (Vr::Ae, Default, MaxBytes(16), SPACE),
            (Vr::As, Default, Fixed(4), SPACE),
            (Vr::At, NotApplicable, Fixed(4), None),
            (Vr::Cs, Default, MaxBytes(16), SPACE),
            (Vr::Da, Default, Fixed(8), SPACE),
            (Vr::Ds, Default, MaxBytes(16), SPACE),
            (Vr::Dt, Default, MaxBytes(26), SPACE),
            (Vr::Fd, NotApplicable, Fixed(8), None),
            (Vr::Fl, NotApplicable, Fixed(4), None),
            (Vr::Is, Default, MaxBytes(12), SPACE),
            (Vr::Lo, SpecificCharacterSet, MaxChars(64), SPACE),
            (Vr::Lt, SpecificCharacterSet, MaxChars(10240), SPACE),
            (Vr::Ob, NotApplicable, MaxBytes(0xFFFF_FFFE), NULL),
            (Vr::Od, NotApplicable, MaxBytes(0xFFFF_FFF8), None),
            (Vr::Of, NotApplicable, MaxBytes(0xFFFF_FFFC), None),
            (Vr::Ol, NotApplicable, MaxBytes(0xFFFF_FFFC), None),
            (Vr::Ov, NotApplicable, MaxBytes(0xFFFF_FFF8), None),
            (Vr::Ow, NotApplicable, MaxBytes(0xFFFF_FFFE), None),
            (Vr::Pn, SpecificCharacterSet, MaxChars(64), SPACE),
            (Vr::Sh, SpecificCharacterSet, MaxChars(16), SPACE),
            (Vr::Sl, NotApplicable, Fixed(4), None),
            (Vr::Sq, NotApplicable, MaxBytes(0xFFFF_FFFE), None),
            (Vr::Ss, NotApplicable, Fixed(2), None),
            (Vr::St, SpecificCharacterSet, MaxChars(1024), SPACE),
            (Vr::Sv, NotApplicable, Fixed(8), None),
            (Vr::Tm, Default, MaxBytes(14), SPACE),
            (Vr::Uc, SpecificCharacterSet, MaxBytes(0xFFFF_FFFE), SPACE),
            (Vr::Ui, Default, MaxBytes(64), NULL),
            (Vr::Ul, NotApplicable, Fixed(4), None),
            (Vr::Un, NotApplicable, Any, NULL),
            (Vr::Ur, Default, MaxBytes(0xFFFF_FFFE), SPACE),
            (Vr::Us, NotApplicable, Fixed(2), None),
            (Vr::Ut, SpecificCharacterSet, MaxBytes(0xFFFF_FFFE), SPACE),
            (Vr::Uv, NotApplicable, Fixed(8), None),
        ];
        assert_eq!(table.len(), Vr::ALL.len(), "one row per VR");
        for (vr, repertoire, length, padding) in table {
            let code = vr.code();
            assert_eq!(vr.repertoire(), repertoire, "{code} repertoire");
            assert_eq!(vr.value_length(), length, "{code} length of value");
            assert_eq!(vr.padding(), padding, "{code} padding");
        }
    }

    #[test]
    fn specific_character_set_applies_exactly_to_the_extensible_string_vrs() {
        // Covers: REQ-CORE-0001
        let sensitive: Vec<Vr> = Vr::ALL
            .iter()
            .copied()
            .filter(|vr| vr.uses_specific_character_set())
            .collect();
        assert_eq!(
            sensitive,
            [Vr::Lo, Vr::Lt, Vr::Pn, Vr::Sh, Vr::St, Vr::Uc, Vr::Ut]
        );
        for vr in Vr::ALL {
            assert_eq!(
                vr.uses_specific_character_set(),
                vr.repertoire() == CharacterRepertoire::SpecificCharacterSet
            );
        }
    }

    #[test]
    fn backslash_delimited_is_every_string_vr_but_the_four_single_valued_ones() {
        // Covers: REQ-CORE-0001
        let delimited: Vec<Vr> = Vr::ALL
            .iter()
            .copied()
            .filter(|vr| vr.is_backslash_delimited())
            .collect();
        assert_eq!(
            delimited,
            [
                Vr::Ae,
                Vr::As,
                Vr::Cs,
                Vr::Da,
                Vr::Ds,
                Vr::Dt,
                Vr::Is,
                Vr::Lo,
                Vr::Pn,
                Vr::Sh,
                Vr::Tm,
                Vr::Uc,
                Vr::Ui,
            ]
        );
    }

    #[test]
    fn display_is_the_code() {
        assert_eq!(Vr::Pn.to_string(), "PN");
        assert_eq!(format!("{}", Vr::Ob), "OB");
    }

    #[test]
    fn property_invariants_hold_across_the_table() {
        // Covers: REQ-CORE-0001
        for &vr in Vr::ALL {
            let code = vr.code();
            let is_string = vr.repertoire() != CharacterRepertoire::NotApplicable;
            // §6.2: character strings pad with SPACE, except UI with NULL.
            match vr.padding() {
                Some(b' ') => assert!(is_string, "{code}: SPACE padding on a non-string"),
                Some(0x00) => assert!(
                    matches!(vr, Vr::Ui | Vr::Ob | Vr::Un),
                    "{code}: NULL padding only for UI, OB and UN"
                ),
                Some(other) => panic!("{code}: unexpected padding byte {other:#04x}"),
                None => assert!(!is_string, "{code}: strings always have a padding byte"),
            }
            // Fixed-size values and word streams are even-length, so they need no padding.
            if let ValueLength::Fixed(n) = vr.value_length() {
                assert_eq!(n % 2, 0, "{code}: fixed size is even");
                assert!(!is_string || vr.padding().is_some());
            }
            // Character maxima are only for the VRs whose repertoire can be extended.
            if let ValueLength::MaxChars(_) = vr.value_length() {
                assert!(
                    vr.uses_specific_character_set(),
                    "{code}: MaxChars implies Specific Character Set"
                );
            }
            // Maximum byte lengths of the long-form VRs fit an even 32-bit length field.
            if let ValueLength::MaxBytes(n) = vr.value_length() {
                assert!(n < u32::MAX && n % 2 == 0, "{code}: {n:#x}");
            }
        }
    }
}
