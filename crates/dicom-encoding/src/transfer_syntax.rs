use dicom_dictionary::uids;

use crate::byte_order::ByteOrder;

/// A supported DICOM transfer syntax (PS3.5 §10, Annex A).
///
/// The UIDs come from the dictionary's UID registry (PS3.6 Table A-1, [`dicom_dictionary::uids`]);
/// this enum names the subset the library can decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TransferSyntax {
    /// Implicit VR Little Endian — [`uids::IMPLICIT_VR_LITTLE_ENDIAN`] (PS3.5 Annex A.1). The
    /// default transfer syntax every conforming implementation must support (PS3.5 §10.1).
    ImplicitVrLittleEndian,
    /// Explicit VR Little Endian — [`uids::EXPLICIT_VR_LITTLE_ENDIAN`] (PS3.5 Annex A.2).
    ExplicitVrLittleEndian,
    /// Explicit VR Big Endian — [`uids::EXPLICIT_VR_BIG_ENDIAN`] (PS3.5 Annex A.3). **Retired**
    /// since 2006, still found in legacy archives; supported for reading only. Tags, lengths and
    /// binary values are big endian on the wire; decoders normalize values to little endian.
    ExplicitVrBigEndian,
    /// Deflated Explicit VR Little Endian — [`uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN`] (PS3.5
    /// Annex A.5): the whole data set after the File Meta Information is one raw `deflate`
    /// stream (RFC 1951) of Explicit VR Little Endian bytes. Element decoders see the inflated
    /// bytes and treat this syntax exactly as Explicit VR Little Endian; inflating is the file
    /// reader's job (see [`inflate`](crate::inflate)).
    DeflatedExplicitVrLittleEndian,
}

impl TransferSyntax {
    /// Returns the transfer syntax identified by `uid`, or `None` if it is not supported.
    ///
    /// Trailing null or space padding (as UIDs are encoded to an even length) is ignored.
    #[must_use]
    pub fn from_uid(uid: &str) -> Option<Self> {
        match uid.trim_end_matches(['\0', ' ']) {
            uids::IMPLICIT_VR_LITTLE_ENDIAN => Some(Self::ImplicitVrLittleEndian),
            uids::EXPLICIT_VR_LITTLE_ENDIAN => Some(Self::ExplicitVrLittleEndian),
            uids::EXPLICIT_VR_BIG_ENDIAN => Some(Self::ExplicitVrBigEndian),
            uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN => Some(Self::DeflatedExplicitVrLittleEndian),
            _ => None,
        }
    }

    /// Returns the UID of this transfer syntax.
    #[must_use]
    pub const fn uid(self) -> &'static str {
        match self {
            Self::ImplicitVrLittleEndian => uids::IMPLICIT_VR_LITTLE_ENDIAN,
            Self::ExplicitVrLittleEndian => uids::EXPLICIT_VR_LITTLE_ENDIAN,
            Self::ExplicitVrBigEndian => uids::EXPLICIT_VR_BIG_ENDIAN,
            Self::DeflatedExplicitVrLittleEndian => uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
        }
    }

    /// Returns `true` if element headers carry a VR field (PS3.5 §7.1.2), `false` if the VR is
    /// implicit and must be resolved from the data dictionary (PS3.5 §7.1.3).
    #[must_use]
    pub const fn is_explicit_vr(self) -> bool {
        match self {
            Self::ImplicitVrLittleEndian => false,
            Self::ExplicitVrLittleEndian
            | Self::ExplicitVrBigEndian
            | Self::DeflatedExplicitVrLittleEndian => true,
        }
    }

    /// The byte order of tags, lengths and binary values on the wire (PS3.5 §7.3).
    #[must_use]
    pub const fn byte_order(self) -> ByteOrder {
        match self {
            Self::ImplicitVrLittleEndian
            | Self::ExplicitVrLittleEndian
            | Self::DeflatedExplicitVrLittleEndian => ByteOrder::LittleEndian,
            Self::ExplicitVrBigEndian => ByteOrder::BigEndian,
        }
    }

    /// Returns `true` if the data set is a `deflate` stream that must be inflated before its
    /// elements can be decoded (PS3.5 Annex A.5).
    #[must_use]
    pub const fn is_deflated(self) -> bool {
        matches!(self, Self::DeflatedExplicitVrLittleEndian)
    }

    /// Returns `true` if this transfer syntax is retired by the standard and supported for
    /// reading legacy data only.
    #[must_use]
    pub const fn is_retired(self) -> bool {
        matches!(self, Self::ExplicitVrBigEndian)
    }
}

#[cfg(test)]
mod tests {
    use super::TransferSyntax;
    use crate::byte_order::ByteOrder;
    use dicom_dictionary::{transfer_syntax, uids};

    /// Every variant, for exhaustive checks (the enum is `#[non_exhaustive]`).
    const ALL: [TransferSyntax; 4] = [
        TransferSyntax::ImplicitVrLittleEndian,
        TransferSyntax::ExplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ];

    #[test]
    fn explicit_vr_le_uid_round_trip() {
        // Covers: REQ-ENC-0003
        let ts = TransferSyntax::from_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)
            .expect("explicit VR LE is supported");
        assert_eq!(ts, TransferSyntax::ExplicitVrLittleEndian);
        assert_eq!(ts.uid(), uids::EXPLICIT_VR_LITTLE_ENDIAN);
        assert!(ts.is_explicit_vr());
    }

    #[test]
    fn implicit_vr_le_uid_round_trip() {
        // Covers: REQ-ENC-0004
        let ts = TransferSyntax::from_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)
            .expect("implicit VR LE is supported");
        assert_eq!(ts, TransferSyntax::ImplicitVrLittleEndian);
        assert_eq!(ts.uid(), uids::IMPLICIT_VR_LITTLE_ENDIAN);
        assert!(!ts.is_explicit_vr());
    }

    #[test]
    fn explicit_vr_be_uid_round_trip() {
        // Covers: REQ-ENC-0005
        let ts = TransferSyntax::from_uid(uids::EXPLICIT_VR_BIG_ENDIAN)
            .expect("explicit VR BE is supported for reading");
        assert_eq!(ts, TransferSyntax::ExplicitVrBigEndian);
        assert_eq!(ts.uid(), uids::EXPLICIT_VR_BIG_ENDIAN);
        assert!(ts.is_explicit_vr());
        assert_eq!(ts.byte_order(), ByteOrder::BigEndian);
        assert!(ts.is_retired());
    }

    #[test]
    fn little_endian_syntaxes_are_little_endian_and_current() {
        // Covers: REQ-ENC-0003, REQ-ENC-0004, REQ-ENC-0010
        for ts in [
            TransferSyntax::ImplicitVrLittleEndian,
            TransferSyntax::ExplicitVrLittleEndian,
            TransferSyntax::DeflatedExplicitVrLittleEndian,
        ] {
            assert_eq!(ts.byte_order(), ByteOrder::LittleEndian);
            assert!(!ts.is_retired());
        }
        assert!(ALL.iter().filter(|ts| ts.is_deflated()).count() == 1);
    }

    #[test]
    fn deflated_explicit_vr_le_uid_round_trip() {
        // Covers: REQ-ENC-0010
        let ts = TransferSyntax::from_uid(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN)
            .expect("deflated explicit VR LE is supported");
        assert_eq!(ts, TransferSyntax::DeflatedExplicitVrLittleEndian);
        assert_eq!(ts.uid(), uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN);
        assert!(ts.is_deflated());
        assert!(ts.is_explicit_vr(), "the inflated bytes are Explicit VR LE");
        assert!(!TransferSyntax::ExplicitVrLittleEndian.is_deflated());
    }

    #[test]
    fn every_variant_is_a_registered_transfer_syntax() {
        // Covers: REQ-DICT-0004, REQ-ENC-0003, REQ-ENC-0004, REQ-ENC-0005
        for ts in ALL {
            let entry = transfer_syntax(ts.uid())
                .unwrap_or_else(|| panic!("{ts:?} is not a registered transfer syntax"));
            assert_eq!(entry.retired, ts.is_retired(), "{ts:?}");
            assert_eq!(TransferSyntax::from_uid(entry.value), Some(ts));
        }
    }

    #[test]
    fn accepts_even_length_null_padding() {
        // Covers: REQ-ENC-0003
        assert_eq!(
            TransferSyntax::from_uid(&format!("{}\0", uids::EXPLICIT_VR_LITTLE_ENDIAN)),
            Some(TransferSyntax::ExplicitVrLittleEndian)
        );
        assert_eq!(
            TransferSyntax::from_uid(&format!("{} ", uids::IMPLICIT_VR_LITTLE_ENDIAN)),
            Some(TransferSyntax::ImplicitVrLittleEndian)
        );
    }

    #[test]
    fn unsupported_uid_is_none() {
        // The encapsulated (compressed pixel data) syntaxes are not supported yet (#24).
        assert_eq!(TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT), None);
        assert_eq!(TransferSyntax::from_uid(uids::RLE_LOSSLESS), None);
        // A prefix of a supported UID is not a supported UID.
        assert_eq!(TransferSyntax::from_uid("1.2.840.10008.1"), None);
    }
}
