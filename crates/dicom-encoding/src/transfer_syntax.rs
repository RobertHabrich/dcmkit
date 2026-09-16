/// A supported DICOM transfer syntax (PS3.5 §10, Annex A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TransferSyntax {
    /// Implicit VR Little Endian — UID `1.2.840.10008.1.2` (PS3.5 Annex A.1). The default
    /// transfer syntax every conforming implementation must support (PS3.5 §10.1).
    ImplicitVrLittleEndian,
    /// Explicit VR Little Endian — UID `1.2.840.10008.1.2.1` (PS3.5 Annex A.2).
    ExplicitVrLittleEndian,
}

impl TransferSyntax {
    /// The UID of Implicit VR Little Endian.
    pub const IMPLICIT_VR_LITTLE_ENDIAN_UID: &'static str = "1.2.840.10008.1.2";

    /// The UID of Explicit VR Little Endian.
    pub const EXPLICIT_VR_LITTLE_ENDIAN_UID: &'static str = "1.2.840.10008.1.2.1";

    /// Returns the transfer syntax identified by `uid`, or `None` if it is not supported.
    ///
    /// Trailing null or space padding (as UIDs are encoded to an even length) is ignored.
    #[must_use]
    pub fn from_uid(uid: &str) -> Option<Self> {
        match uid.trim_end_matches(['\0', ' ']) {
            Self::IMPLICIT_VR_LITTLE_ENDIAN_UID => Some(Self::ImplicitVrLittleEndian),
            Self::EXPLICIT_VR_LITTLE_ENDIAN_UID => Some(Self::ExplicitVrLittleEndian),
            _ => None,
        }
    }

    /// Returns the UID string of this transfer syntax.
    #[must_use]
    pub const fn uid(self) -> &'static str {
        match self {
            Self::ImplicitVrLittleEndian => Self::IMPLICIT_VR_LITTLE_ENDIAN_UID,
            Self::ExplicitVrLittleEndian => Self::EXPLICIT_VR_LITTLE_ENDIAN_UID,
        }
    }

    /// Returns `true` if element headers carry a VR field (PS3.5 §7.1.2), `false` if the VR is
    /// implicit and must be resolved from the data dictionary (PS3.5 §7.1.3).
    #[must_use]
    pub const fn is_explicit_vr(self) -> bool {
        match self {
            Self::ImplicitVrLittleEndian => false,
            Self::ExplicitVrLittleEndian => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TransferSyntax;

    #[test]
    fn explicit_vr_le_uid_round_trip() {
        // Covers: REQ-ENC-0003
        let ts =
            TransferSyntax::from_uid("1.2.840.10008.1.2.1").expect("explicit VR LE is supported");
        assert_eq!(ts, TransferSyntax::ExplicitVrLittleEndian);
        assert_eq!(ts.uid(), TransferSyntax::EXPLICIT_VR_LITTLE_ENDIAN_UID);
        assert!(ts.is_explicit_vr());
    }

    #[test]
    fn implicit_vr_le_uid_round_trip() {
        // Covers: REQ-ENC-0004
        let ts =
            TransferSyntax::from_uid("1.2.840.10008.1.2").expect("implicit VR LE is supported");
        assert_eq!(ts, TransferSyntax::ImplicitVrLittleEndian);
        assert_eq!(ts.uid(), TransferSyntax::IMPLICIT_VR_LITTLE_ENDIAN_UID);
        assert!(!ts.is_explicit_vr());
    }

    #[test]
    fn accepts_even_length_null_padding() {
        // Covers: REQ-ENC-0003
        assert_eq!(
            TransferSyntax::from_uid("1.2.840.10008.1.2.1\0"),
            Some(TransferSyntax::ExplicitVrLittleEndian)
        );
        assert_eq!(
            TransferSyntax::from_uid("1.2.840.10008.1.2 "),
            Some(TransferSyntax::ImplicitVrLittleEndian)
        );
    }

    #[test]
    fn unsupported_uid_is_none() {
        // Explicit VR Big Endian (#19) and Deflated Explicit VR LE (#22) are not supported yet.
        assert_eq!(TransferSyntax::from_uid("1.2.840.10008.1.2.2"), None);
        assert_eq!(TransferSyntax::from_uid("1.2.840.10008.1.2.1.99"), None);
        // A prefix of a supported UID is not a supported UID.
        assert_eq!(TransferSyntax::from_uid("1.2.840.10008.1"), None);
    }
}
