/// A supported DICOM transfer syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TransferSyntax {
    /// Explicit VR Little Endian — UID `1.2.840.10008.1.2.1`.
    ExplicitVrLittleEndian,
}

impl TransferSyntax {
    /// The UID of Explicit VR Little Endian.
    pub const EXPLICIT_VR_LITTLE_ENDIAN_UID: &'static str = "1.2.840.10008.1.2.1";

    /// Returns the transfer syntax identified by `uid`, or `None` if it is not supported.
    ///
    /// Trailing null or space padding (as UIDs are encoded to an even length) is ignored.
    #[must_use]
    pub fn from_uid(uid: &str) -> Option<Self> {
        match uid.trim_end_matches(['\0', ' ']) {
            Self::EXPLICIT_VR_LITTLE_ENDIAN_UID => Some(Self::ExplicitVrLittleEndian),
            _ => None,
        }
    }

    /// Returns the UID string of this transfer syntax.
    #[must_use]
    pub const fn uid(self) -> &'static str {
        match self {
            Self::ExplicitVrLittleEndian => Self::EXPLICIT_VR_LITTLE_ENDIAN_UID,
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
    }

    #[test]
    fn accepts_even_length_null_padding() {
        // Covers: REQ-ENC-0003
        assert_eq!(
            TransferSyntax::from_uid("1.2.840.10008.1.2.1\0"),
            Some(TransferSyntax::ExplicitVrLittleEndian)
        );
    }

    #[test]
    fn unsupported_uid_is_none() {
        // Implicit VR LE is not supported in slice 1.
        assert_eq!(TransferSyntax::from_uid("1.2.840.10008.1.2"), None);
    }
}
