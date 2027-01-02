use crate::core::{Tag, Uid, Vr};
use crate::dictionary::{tags, uids};

use crate::encoding::byte_order::{ByteOrder, swap_word_size};

/// The UID of GE's private transfer syntax "Implicit VR Little Endian with big-endian Pixel
/// Data", [`TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData`].
///
/// PS3.5 §10 lets an organization define private transfer syntaxes, which NEMA does not register.
/// This one is under GE's UID root (1.2.840.113619) and declared by files of GE equipment; no
/// PS3.x part defines it, and PS3.6 Table A-1 does not list it. Its encoding is the one such
/// files have, and other toolkits read them so (DCMTK names it "Private GE Little Endian Implicit
/// with big endian pixel data"). It is the one private transfer syntax the library reads and
/// writes, so that such files can be read, edited, and converted to a standard one.
pub const PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA: &str = "1.2.840.113619.5.2";

/// The encapsulated transfer syntaxes (PS3.5 Annex A.4): Explicit VR Little Endian data elements
/// with the Pixel Data encapsulated as fragments of an encoded bit stream. Which encoding the
/// fragments hold is the transfer syntax's identity; the codecs of `dcmkit::codecs` decode some.
///
/// Every entry is an [`ENCAPSULATED`] transfer syntax of Annex A.4 — the JPEG family (A.4.1),
/// RLE (A.4.2), JPEG-LS (A.4.3), JPEG 2000 with High-Throughput JPEG 2000 (A.4.4), MPEG-2 /
/// MPEG-4 / HEVC video (A.4.5–A.4.10), Encapsulated Uncompressed (A.4.11), JPEG XL (A.4.12) and
/// Deflated Image Frame Compression (A.4.13) — including the retired JPEG processes, which read
/// like any other fragments.
pub const ENCAPSULATED: &[&str] = &[
    uids::JPEG_BASELINE8_BIT,
    uids::JPEG_EXTENDED12_BIT,
    uids::JPEG_EXTENDED35,
    uids::JPEG_SPECTRAL_SELECTION_NON_HIERARCHICAL68,
    uids::JPEG_SPECTRAL_SELECTION_NON_HIERARCHICAL79,
    uids::JPEG_FULL_PROGRESSION_NON_HIERARCHICAL1012,
    uids::JPEG_FULL_PROGRESSION_NON_HIERARCHICAL1113,
    uids::JPEG_LOSSLESS,
    uids::JPEG_LOSSLESS_NON_HIERARCHICAL15,
    uids::JPEG_EXTENDED_HIERARCHICAL1618,
    uids::JPEG_EXTENDED_HIERARCHICAL1719,
    uids::JPEG_SPECTRAL_SELECTION_HIERARCHICAL2022,
    uids::JPEG_SPECTRAL_SELECTION_HIERARCHICAL2123,
    uids::JPEG_FULL_PROGRESSION_HIERARCHICAL2426,
    uids::JPEG_FULL_PROGRESSION_HIERARCHICAL2527,
    uids::JPEG_LOSSLESS_HIERARCHICAL28,
    uids::JPEG_LOSSLESS_HIERARCHICAL29,
    uids::JPEG_LOSSLESS_SV1,
    uids::JPEGLS_LOSSLESS,
    uids::JPEGLS_NEAR_LOSSLESS,
    uids::JPEG2000_LOSSLESS,
    uids::JPEG2000,
    uids::JPEG2000MC_LOSSLESS,
    uids::JPEG2000MC,
    uids::MPEG2MPML,
    uids::MPEG2MPMLF,
    uids::MPEG2MPHL,
    uids::MPEG2MPHLF,
    uids::MPEG4HP41,
    uids::MPEG4HP41F,
    uids::MPEG4HP41BD,
    uids::MPEG4HP41BDF,
    uids::MPEG4HP422D,
    uids::MPEG4HP422DF,
    uids::MPEG4HP423D,
    uids::MPEG4HP423DF,
    uids::MPEG4HP42STEREO,
    uids::MPEG4HP42STEREOF,
    uids::HEVCMP51,
    uids::HEVCM10P51,
    uids::JPEGXL_LOSSLESS,
    uids::JPEGXLJPEG_RECOMPRESSION,
    uids::JPEGXL,
    uids::HTJ2K_LOSSLESS,
    uids::HTJ2K_LOSSLESS_RPCL,
    uids::HTJ2K,
    uids::RLE_LOSSLESS,
    uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
    uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
];

/// A supported DICOM transfer syntax (PS3.5 §10, Annex A).
///
/// The UIDs come from the dictionary's UID registry (PS3.6 Table A-1, [`dictionary::uids`]);
/// this enum names the subset the library can decode: the four uncompressed syntaxes by name,
/// and the encapsulated family of Annex A.4 as [`Encapsulated`](Self::Encapsulated). One private
/// transfer syntax (PS3.5 §10) is supported besides them, as legacy files have it:
/// [`PrivateGeImplicitVrLittleEndianBigEndianPixelData`](Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData). Not
/// readable, and rejected by [`from_uid`](Self::from_uid): the JPIP referenced syntaxes (Annex
/// A.6, pixel data fetched from a provider URL), the SMPTE ST 2110 real-time video syntaxes
/// (PS3.22, not a file encoding), and the retired MIME, XML and Papyrus 3 encodings.
///
/// [`dictionary::uids`]: crate::dictionary::uids
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TransferSyntax {
    /// Implicit VR Little Endian — [`uids::IMPLICIT_VR_LITTLE_ENDIAN`] (PS3.5 Annex A.1). The
    /// default transfer syntax every conforming implementation must support (PS3.5 §10.1).
    ImplicitVrLittleEndian,
    /// Explicit VR Little Endian — [`uids::EXPLICIT_VR_LITTLE_ENDIAN`] (PS3.5 Annex A.2).
    ExplicitVrLittleEndian,
    /// Explicit VR Big Endian — [`uids::EXPLICIT_VR_BIG_ENDIAN`] (PS3.5 Annex A.3). **Retired**
    /// since 2006, still found in legacy archives. Tags, lengths and binary values are big endian
    /// on the wire; decoders normalize values to little endian, and encoders swap them back.
    ExplicitVrBigEndian,
    /// Deflated Explicit VR Little Endian — [`uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN`] (PS3.5
    /// Annex A.5): the whole data set after the File Meta Information is one raw `deflate`
    /// stream (RFC 1951) of Explicit VR Little Endian bytes. Element decoders see the inflated
    /// bytes and treat this syntax exactly as Explicit VR Little Endian; inflating is the file
    /// reader's job (see [`inflate`](crate::encoding::inflate)).
    DeflatedExplicitVrLittleEndian,
    /// GE's private Implicit VR Little Endian with big-endian Pixel Data —
    /// [`PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA`], a private transfer syntax
    /// (PS3.5 §10) that no part of the standard defines. Sometimes called "Implicit VR Big Endian",
    /// which it is not: the data set is Implicit VR Little Endian (PS3.5 §7.1.3, Annex A.1), tags,
    /// lengths and values alike, except that the value of every Pixel Data (7FE0,0010), at any
    /// depth (an Icon Image Sequence's too), is OW of big-endian 16-bit words, whatever its Bits
    /// Allocated: 8-bit pixels are stored in byte pairs swapped. The one exception is a Pixel Data
    /// inside an undefined-length sequence of unknown VR, whose items are Implicit VR Little
    /// Endian through and through (PS3.5 §6.2.2) and so not swapped. Decoders normalize that
    /// value to little endian, as they do Explicit VR Big Endian values, and encoders swap it
    /// back, by 16-bit words whatever VR it is held as
    /// ([`value_byte_order`](Self::value_byte_order)).
    PrivateGeImplicitVrLittleEndianBigEndianPixelData,
    /// One of the encapsulated transfer syntaxes of PS3.5 Annex A.4 (see [`ENCAPSULATED`]):
    /// data elements are Explicit VR Little Endian and the Pixel Data (7FE0,0010) is encoded as
    /// fragments of a compressed — or, for two of them, uncompressed or deflated — bit stream,
    /// read as an offset table and fragments; `dcmkit::codecs` decodes them. `uid` says which encoding
    /// the fragments hold, e.g. [`uids::JPEG_BASELINE8_BIT`] or [`uids::RLE_LOSSLESS`].
    Encapsulated {
        /// The transfer syntax UID, one of [`ENCAPSULATED`] (a `'static` value from the
        /// registry).
        uid: &'static str,
    },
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
            PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA => {
                Some(Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData)
            }
            other => ENCAPSULATED
                .iter()
                .find(|known| **known == other)
                .map(|known| Self::Encapsulated { uid: known }),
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
            Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData => {
                PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA
            }
            Self::Encapsulated { uid } => uid,
        }
    }

    /// Returns `true` if element headers carry a VR field (PS3.5 §7.1.2), `false` if the VR is
    /// implicit and must be resolved from the data dictionary (PS3.5 §7.1.3).
    #[must_use]
    pub const fn is_explicit_vr(self) -> bool {
        match self {
            Self::ImplicitVrLittleEndian
            | Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData => false,
            Self::ExplicitVrLittleEndian
            | Self::ExplicitVrBigEndian
            | Self::DeflatedExplicitVrLittleEndian
            | Self::Encapsulated { .. } => true,
        }
    }

    /// The byte order of tags, lengths and binary values on the wire (PS3.5 §7.3), the value of
    /// Pixel Data (7FE0,0010) aside: see [`value_byte_order`](Self::value_byte_order).
    #[must_use]
    pub const fn byte_order(self) -> ByteOrder {
        match self {
            Self::ImplicitVrLittleEndian
            | Self::ExplicitVrLittleEndian
            | Self::DeflatedExplicitVrLittleEndian
            | Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData
            | Self::Encapsulated { .. } => ByteOrder::LittleEndian,
            Self::ExplicitVrBigEndian => ByteOrder::BigEndian,
        }
    }

    /// The byte order of the value of the data element `tag` on the wire, which a binary VR's
    /// value is swapped from on decoding and to on encoding (PS3.5 §7.3):
    /// [`byte_order`](Self::byte_order), except that the value of Pixel Data (7FE0,0010) is big
    /// endian under
    /// [`PrivateGeImplicitVrLittleEndianBigEndianPixelData`](Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData).
    /// That Pixel Data is swapped by 16-bit words whatever its VR; every other value by the word
    /// size of its VR, as [`swap_value_bytes`](crate::encoding::swap_value_bytes) does.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::encoding::{ByteOrder, TransferSyntax};
    ///
    /// let ge = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;
    /// assert_eq!(ge.value_byte_order(tags::PIXEL_DATA), ByteOrder::BigEndian);
    /// assert_eq!(ge.value_byte_order(tags::ROWS), ByteOrder::LittleEndian);
    /// ```
    #[must_use]
    pub const fn value_byte_order(self, tag: Tag) -> ByteOrder {
        if is_pixel_data(tag)
            && matches!(
                self,
                Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData
            )
        {
            ByteOrder::BigEndian
        } else {
            self.byte_order()
        }
    }

    /// The word size in bytes whose byte order is reversed between the wire and the
    /// little-endian value in memory of the data element `tag` held as `vr` (PS3.5 §7.3), `1`
    /// if none is: the VR's [`swap_word_size`] where [`value_byte_order`](Self::value_byte_order)
    /// is big endian, except that the value of Pixel Data (7FE0,0010) under
    /// [`PrivateGeImplicitVrLittleEndianBigEndianPixelData`](Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData)
    /// is 16-bit words whatever VR it is held as, OB and UN included, so `2`. A trailing partial
    /// word is left as it is ([`swap_words`](crate::encoding::swap_words)).
    #[must_use]
    pub(crate) const fn value_swap_size(self, tag: Tag, vr: Vr) -> usize {
        match self.value_byte_order(tag) {
            ByteOrder::LittleEndian => 1,
            ByteOrder::BigEndian
                if is_pixel_data(tag)
                    && matches!(
                        self,
                        Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData
                    ) =>
            {
                2
            }
            ByteOrder::BigEndian => swap_word_size(vr),
        }
    }

    /// Returns `true` if the Pixel Data is encapsulated as fragments of an encoded bit stream
    /// (PS3.5 Annex A.4) rather than stored as native pixel values.
    #[must_use]
    pub const fn is_encapsulated(self) -> bool {
        matches!(self, Self::Encapsulated { .. })
    }

    /// Returns `true` if the data set is a `deflate` stream that must be inflated before its
    /// elements can be decoded (PS3.5 Annex A.5).
    #[must_use]
    pub const fn is_deflated(self) -> bool {
        matches!(self, Self::DeflatedExplicitVrLittleEndian)
    }

    /// Returns `true` if this transfer syntax is retired by the standard (PS3.6 Table A-1) and
    /// supported for reading legacy data only. A private one is never retired: the standard
    /// does not list it.
    #[must_use]
    pub fn is_retired(self) -> bool {
        crate::dictionary::uid(self.uid()).is_some_and(|entry| entry.retired)
    }

    /// Returns `true` if this is a private transfer syntax (PS3.5 §10), which PS3.6 Table A-1 does
    /// not register:
    /// [`PrivateGeImplicitVrLittleEndianBigEndianPixelData`](Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData).
    #[must_use]
    pub const fn is_private(self) -> bool {
        matches!(
            self,
            Self::PrivateGeImplicitVrLittleEndianBigEndianPixelData
        )
    }
}

/// Whether `tag` is Pixel Data (7FE0,0010); `Tag`'s `==` is not usable in a `const fn`.
const fn is_pixel_data(tag: Tag) -> bool {
    tag.group == tags::PIXEL_DATA.group && tag.element == tags::PIXEL_DATA.element
}

/// The transfer syntax UID, as [`uid`](TransferSyntax::uid) gives it: a function that takes a
/// transfer syntax as `impl AsRef<str>` accepts the enum as well as the UID in text.
impl AsRef<str> for TransferSyntax {
    fn as_ref(&self) -> &str {
        self.uid()
    }
}

/// The transfer syntax UID as a [`Uid`], for what takes one, such as
/// `with_transfer_syntaxes` of a Storage or Query/Retrieve SCP.
///
/// It cannot fail: every value is one of the named variants or an
/// [`Encapsulated`](TransferSyntax::Encapsulated) whose UID [`from_uid`](TransferSyntax::from_uid)
/// took from [`ENCAPSULATED`], a list of registry UIDs, each a valid UID (PS3.5 §9.1).
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::encoding::TransferSyntax;
///
/// let uid = Uid::from(TransferSyntax::ExplicitVrLittleEndian);
/// assert_eq!(uid.as_str(), TransferSyntax::ExplicitVrLittleEndian.uid());
///
/// // The transfer syntaxes a service is given, as the `Uid`s it takes.
/// let preferred: Vec<Uid> = [
///     TransferSyntax::ExplicitVrLittleEndian,
///     TransferSyntax::ImplicitVrLittleEndian,
/// ]
/// .into_iter()
/// .map(Uid::from)
/// .collect();
/// assert_eq!(preferred.len(), 2);
/// ```
impl From<TransferSyntax> for Uid {
    fn from(transfer_syntax: TransferSyntax) -> Self {
        match Uid::new(transfer_syntax.uid()) {
            Ok(uid) => uid,
            // `Encapsulated { uid }` is built from `ENCAPSULATED` only (`from_uid`), and the
            // test `every_transfer_syntax_is_a_uid` checks each UID of it.
            Err(_) => unreachable!("a transfer syntax UID of the registry is a valid UID"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ENCAPSULATED, PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA, TransferSyntax,
    };
    use crate::core::{Tag, Uid, Vr};
    use crate::dictionary::{tags, transfer_syntax, uids};
    use crate::encoding::byte_order::ByteOrder;

    const GE: TransferSyntax = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;

    /// The uncompressed variants; the encapsulated ones are enumerated from [`ENCAPSULATED`].
    const UNCOMPRESSED: [TransferSyntax; 4] = [
        TransferSyntax::ImplicitVrLittleEndian,
        TransferSyntax::ExplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ];

    /// Every supported transfer syntax the registry (PS3.6 Table A-1) lists: all but the private
    /// one.
    fn all() -> Vec<TransferSyntax> {
        UNCOMPRESSED
            .into_iter()
            .chain(
                ENCAPSULATED
                    .iter()
                    .map(|uid| TransferSyntax::Encapsulated { uid }),
            )
            .collect()
    }

    /// Registered transfer syntaxes the library deliberately does not read, each with why.
    const UNSUPPORTED: &[(&str, &str)] = &[
        (
            uids::JPIP_REFERENCED,
            "pixel data fetched from a provider URL (PS3.5 A.6)",
        ),
        (
            uids::JPIP_REFERENCED_DEFLATE,
            "JPIP referenced, deflated data set (PS3.5 A.6)",
        ),
        (
            uids::JPIPHTJ2K_REFERENCED,
            "JPIP referenced, HTJ2K (PS3.5 A.6)",
        ),
        (
            uids::JPIPHTJ2K_REFERENCED_DEFLATE,
            "JPIP referenced, HTJ2K, deflated (PS3.5 A.6)",
        ),
        (
            uids::SMPTEST211020_UNCOMPRESSED_PROGRESSIVE_ACTIVE_VIDEO,
            "real-time video, not a file encoding (PS3.22)",
        ),
        (
            uids::SMPTEST211020_UNCOMPRESSED_INTERLACED_ACTIVE_VIDEO,
            "real-time video, not a file encoding (PS3.22)",
        ),
        (
            uids::SMPTEST211030PCM_DIGITAL_AUDIO,
            "real-time audio, not a file encoding (PS3.22)",
        ),
        (
            uids::RFC2557MIME_ENCAPSULATION,
            "retired MIME encoding, not a binary data set",
        ),
        (
            uids::XML_ENCODING,
            "retired XML encoding, not a binary data set",
        ),
        (
            uids::PAPYRUS3_IMPLICIT_VR_LITTLE_ENDIAN,
            "retired Papyrus 3 private format",
        ),
    ];

    #[test]
    fn every_transfer_syntax_is_a_uid() {
        // Covers: REQ-ENC-0003
        let mut known = all();
        known.push(GE);
        for syntax in known {
            let uid = Uid::from(syntax);
            assert_eq!(uid.as_str(), syntax.uid(), "{syntax:?}");
            assert_eq!(TransferSyntax::from_uid(uid.as_str()), Some(syntax));
        }
    }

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
            assert!(!ts.is_encapsulated());
        }
        assert!(all().iter().filter(|ts| ts.is_deflated()).count() == 1);
    }

    #[test]
    fn encapsulated_syntaxes_are_explicit_vr_le_with_fragments() {
        // Covers: REQ-PARSE-0004
        let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("supported");
        assert_eq!(
            jpeg,
            TransferSyntax::Encapsulated {
                uid: uids::JPEG_BASELINE8_BIT
            }
        );
        assert_eq!(jpeg.uid(), uids::JPEG_BASELINE8_BIT);
        assert!(jpeg.is_encapsulated());
        assert!(jpeg.is_explicit_vr());
        assert_eq!(jpeg.byte_order(), ByteOrder::LittleEndian);
        assert!(!jpeg.is_deflated());
        assert!(!jpeg.is_retired());
        assert!(
            TransferSyntax::from_uid(uids::JPEG_EXTENDED35)
                .expect("retired JPEG process 3 & 5 still reads")
                .is_retired()
        );
        assert_eq!(
            TransferSyntax::from_uid(&format!("{}\0", uids::RLE_LOSSLESS)),
            Some(TransferSyntax::Encapsulated {
                uid: uids::RLE_LOSSLESS
            }),
            "padding is trimmed for encapsulated syntaxes too"
        );
        assert_eq!(ENCAPSULATED.len(), 49);
        let mut sorted = ENCAPSULATED.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ENCAPSULATED.len(), "no duplicates");
    }

    #[test]
    fn every_registered_transfer_syntax_is_classified() {
        // Covers: REQ-PARSE-0004
        // Each transfer syntax of the registry is either supported or listed as deliberately
        // unsupported, so an edition bump that adds one fails here until it is classified.
        for entry in crate::dictionary::transfer_syntaxes() {
            let supported = TransferSyntax::from_uid(entry.value).is_some();
            let unsupported = UNSUPPORTED.iter().any(|(uid, _)| *uid == entry.value);
            assert!(
                supported ^ unsupported,
                "{} ({}) is {}",
                entry.keyword,
                entry.value,
                if supported {
                    "both supported and listed as unsupported"
                } else {
                    "neither supported nor listed as unsupported"
                }
            );
        }
        for (uid, _) in UNSUPPORTED {
            assert_eq!(TransferSyntax::from_uid(uid), None, "{uid}");
        }
    }

    #[test]
    fn private_ge_syntax_is_implicit_vr_le_with_big_endian_pixel_data() {
        // Covers: REQ-ENC-0017
        let ts =
            TransferSyntax::from_uid(PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA)
                .expect("supported");
        assert_eq!(ts, GE);
        assert_eq!(
            ts.uid(),
            PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA
        );
        assert_eq!(
            TransferSyntax::from_uid(&format!(
                "{PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA} "
            )),
            Some(GE),
            "padding is trimmed"
        );
        assert!(!ts.is_explicit_vr());
        assert_eq!(ts.byte_order(), ByteOrder::LittleEndian);
        assert_eq!(ts.value_byte_order(tags::PIXEL_DATA), ByteOrder::BigEndian);
        for tag in [
            tags::ROWS,
            tags::OVERLAY_DATA,
            tags::WAVEFORM_DATA,
            tags::FLOAT_PIXEL_DATA,
            Tag::new(0x7FE1, 0x0010),
        ] {
            assert_eq!(ts.value_byte_order(tag), ByteOrder::LittleEndian, "{tag}");
        }
        assert!(ts.is_private());
        assert!(!ts.is_retired());
        assert!(!ts.is_encapsulated());
        assert!(!ts.is_deflated());
        assert!(
            crate::dictionary::uid(ts.uid()).is_none(),
            "a private UID, not in the registry"
        );
    }

    #[test]
    fn pixel_data_is_in_the_byte_order_of_the_syntax_but_for_the_private_one() {
        // Covers: REQ-ENC-0017
        for ts in all() {
            assert_eq!(ts.value_byte_order(tags::PIXEL_DATA), ts.byte_order());
            assert_eq!(ts.value_byte_order(tags::PATIENT_NAME), ts.byte_order());
            assert!(!ts.is_private(), "{ts:?}");
        }
    }

    #[test]
    fn a_value_is_swapped_by_the_word_of_its_vr_but_for_the_private_pixel_data() {
        // Covers: REQ-ENC-0017
        let ge = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;
        assert_eq!(ge.value_swap_size(tags::PIXEL_DATA, Vr::Ob), 2);
        assert_eq!(ge.value_swap_size(tags::ROWS, Vr::Us), 1);
        let big = TransferSyntax::ExplicitVrBigEndian;
        assert_eq!(big.value_swap_size(tags::PIXEL_DATA, Vr::Ob), 1);
        assert_eq!(big.value_swap_size(tags::ROWS, Vr::Us), 2);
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
        // Covers: REQ-DICT-0004, REQ-ENC-0003, REQ-ENC-0004, REQ-ENC-0005, REQ-PARSE-0004
        for ts in all() {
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
        assert_eq!(TransferSyntax::from_uid(uids::JPIP_REFERENCED), None);
        assert_eq!(TransferSyntax::from_uid(uids::XML_ENCODING), None);
        assert_eq!(
            TransferSyntax::from_uid(uids::CT_IMAGE_STORAGE),
            None,
            "not a transfer syntax"
        );
        // A prefix of a supported UID is not a supported UID.
        assert_eq!(TransferSyntax::from_uid("1.2.840.10008.1"), None);
    }
}
