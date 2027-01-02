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
    /// read as an offset table and fragments; `dcmkit::codecs` decodes them. [`uid`](Self::uid) says which encoding
    /// the fragments hold, e.g. [`uids::JPEG_BASELINE8_BIT`] or [`uids::RLE_LOSSLESS`].
    ///
    /// The payload is an [`EncapsulatedSyntax`], which only this module builds: from
    /// [`from_uid`](Self::from_uid) or a constant such as [`TransferSyntax::RLE_LOSSLESS`]. No
    /// value of this variant holds a UID that is not in [`ENCAPSULATED`], and none can be
    /// changed into one.
    Encapsulated(EncapsulatedSyntax),
}

/// The payload of [`TransferSyntax::Encapsulated`]: the UID of one of the encapsulated transfer
/// syntaxes of PS3.5 Annex A.4, one of [`ENCAPSULATED`].
///
/// Its field is private and no public function builds one from text, so every value holds a
/// registry UID, a valid one (PS3.5 §9.1), and safe code cannot change that; the way to get one
/// is [`TransferSyntax::from_uid`] or a constant such as [`TransferSyntax::RLE_LOSSLESS`].
/// [`uid`](Self::uid) reads it back.
///
/// Its UID cannot be replaced, nor can a value be built from text:
/// ```compile_fail
/// use dcmkit::encoding::{EncapsulatedSyntax, TransferSyntax};
///
/// let syntax = EncapsulatedSyntax("not a uid");
/// ```
/// ```compile_fail
/// use dcmkit::encoding::TransferSyntax;
///
/// let mut syntax = TransferSyntax::RLE_LOSSLESS;
/// if let TransferSyntax::Encapsulated(inner) = &mut syntax {
///     inner.0 = "not a uid";
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EncapsulatedSyntax(&'static str);

impl EncapsulatedSyntax {
    /// The transfer syntax UID, one of [`ENCAPSULATED`] (a `'static` value from the registry).
    #[must_use]
    pub const fn uid(self) -> &'static str {
        self.0
    }

    /// The payload for `uid`, which a test may make up: nothing else builds one but the constants
    /// and [`TransferSyntax::from_uid`].
    #[cfg(test)]
    #[allow(
        dead_code,
        reason = "only the tests of the services, which need features, use it"
    )]
    pub(crate) const fn new(uid: &'static str) -> Self {
        Self(uid)
    }
}

// The encapsulated transfer syntaxes (PS3.5 Annex A.4) by their registry keywords, the names of
// `uids`; each is the value `TransferSyntax::from_uid` gives for that UID, and these are the
// ones `ENCAPSULATED` lists (a test checks it).
impl TransferSyntax {
    /// `1.2.840.10008.1.2.4.50` JPEG Baseline (Process 1): Default Transfer Syntax for Lossy JPEG 8 Bit Image Compression (PS3.6 Table A-1).
    pub const JPEG_BASELINE8_BIT: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_BASELINE8_BIT));
    /// `1.2.840.10008.1.2.4.51` JPEG Extended (Process 2 & 4): Default Transfer Syntax for Lossy JPEG 12 Bit Image Compression (Process 4 only) (PS3.6 Table A-1).
    pub const JPEG_EXTENDED12_BIT: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_EXTENDED12_BIT));
    /// `1.2.840.10008.1.2.4.52` JPEG Extended (Process 3 & 5) (Retired) (PS3.6 Table A-1).
    pub const JPEG_EXTENDED35: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_EXTENDED35));
    /// `1.2.840.10008.1.2.4.53` JPEG Spectral Selection, Non-Hierarchical (Process 6 & 8) (Retired) (PS3.6 Table A-1).
    pub const JPEG_SPECTRAL_SELECTION_NON_HIERARCHICAL68: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(
            uids::JPEG_SPECTRAL_SELECTION_NON_HIERARCHICAL68,
        ));
    /// `1.2.840.10008.1.2.4.54` JPEG Spectral Selection, Non-Hierarchical (Process 7 & 9) (Retired) (PS3.6 Table A-1).
    pub const JPEG_SPECTRAL_SELECTION_NON_HIERARCHICAL79: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(
            uids::JPEG_SPECTRAL_SELECTION_NON_HIERARCHICAL79,
        ));
    /// `1.2.840.10008.1.2.4.55` JPEG Full Progression, Non-Hierarchical (Process 10 & 12) (Retired) (PS3.6 Table A-1).
    pub const JPEG_FULL_PROGRESSION_NON_HIERARCHICAL1012: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(
            uids::JPEG_FULL_PROGRESSION_NON_HIERARCHICAL1012,
        ));
    /// `1.2.840.10008.1.2.4.56` JPEG Full Progression, Non-Hierarchical (Process 11 & 13) (Retired) (PS3.6 Table A-1).
    pub const JPEG_FULL_PROGRESSION_NON_HIERARCHICAL1113: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(
            uids::JPEG_FULL_PROGRESSION_NON_HIERARCHICAL1113,
        ));
    /// `1.2.840.10008.1.2.4.57` JPEG Lossless, Non-Hierarchical (Process 14) (PS3.6 Table A-1).
    pub const JPEG_LOSSLESS: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_LOSSLESS));
    /// `1.2.840.10008.1.2.4.58` JPEG Lossless, Non-Hierarchical (Process 15) (Retired) (PS3.6 Table A-1).
    pub const JPEG_LOSSLESS_NON_HIERARCHICAL15: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_LOSSLESS_NON_HIERARCHICAL15));
    /// `1.2.840.10008.1.2.4.59` JPEG Extended, Hierarchical (Process 16 & 18) (Retired) (PS3.6 Table A-1).
    pub const JPEG_EXTENDED_HIERARCHICAL1618: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_EXTENDED_HIERARCHICAL1618));
    /// `1.2.840.10008.1.2.4.60` JPEG Extended, Hierarchical (Process 17 & 19) (Retired) (PS3.6 Table A-1).
    pub const JPEG_EXTENDED_HIERARCHICAL1719: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_EXTENDED_HIERARCHICAL1719));
    /// `1.2.840.10008.1.2.4.61` JPEG Spectral Selection, Hierarchical (Process 20 & 22) (Retired) (PS3.6 Table A-1).
    pub const JPEG_SPECTRAL_SELECTION_HIERARCHICAL2022: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(
            uids::JPEG_SPECTRAL_SELECTION_HIERARCHICAL2022,
        ));
    /// `1.2.840.10008.1.2.4.62` JPEG Spectral Selection, Hierarchical (Process 21 & 23) (Retired) (PS3.6 Table A-1).
    pub const JPEG_SPECTRAL_SELECTION_HIERARCHICAL2123: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(
            uids::JPEG_SPECTRAL_SELECTION_HIERARCHICAL2123,
        ));
    /// `1.2.840.10008.1.2.4.63` JPEG Full Progression, Hierarchical (Process 24 & 26) (Retired) (PS3.6 Table A-1).
    pub const JPEG_FULL_PROGRESSION_HIERARCHICAL2426: TransferSyntax = TransferSyntax::Encapsulated(
        EncapsulatedSyntax(uids::JPEG_FULL_PROGRESSION_HIERARCHICAL2426),
    );
    /// `1.2.840.10008.1.2.4.64` JPEG Full Progression, Hierarchical (Process 25 & 27) (Retired) (PS3.6 Table A-1).
    pub const JPEG_FULL_PROGRESSION_HIERARCHICAL2527: TransferSyntax = TransferSyntax::Encapsulated(
        EncapsulatedSyntax(uids::JPEG_FULL_PROGRESSION_HIERARCHICAL2527),
    );
    /// `1.2.840.10008.1.2.4.65` JPEG Lossless, Hierarchical (Process 28) (Retired) (PS3.6 Table A-1).
    pub const JPEG_LOSSLESS_HIERARCHICAL28: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_LOSSLESS_HIERARCHICAL28));
    /// `1.2.840.10008.1.2.4.66` JPEG Lossless, Hierarchical (Process 29) (Retired) (PS3.6 Table A-1).
    pub const JPEG_LOSSLESS_HIERARCHICAL29: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_LOSSLESS_HIERARCHICAL29));
    /// `1.2.840.10008.1.2.4.70` JPEG Lossless, Non-Hierarchical, First-Order Prediction (Process 14 [Selection Value 1]): Default Transfer Syntax for Lossless JPEG Image Compression (PS3.6 Table A-1).
    pub const JPEG_LOSSLESS_SV1: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG_LOSSLESS_SV1));
    /// `1.2.840.10008.1.2.4.80` JPEG-LS Lossless Image Compression (PS3.6 Table A-1).
    pub const JPEGLS_LOSSLESS: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEGLS_LOSSLESS));
    /// `1.2.840.10008.1.2.4.81` JPEG-LS Lossy (Near-Lossless) Image Compression (PS3.6 Table A-1).
    pub const JPEGLS_NEAR_LOSSLESS: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEGLS_NEAR_LOSSLESS));
    /// `1.2.840.10008.1.2.4.90` JPEG 2000 Image Compression (Lossless Only) (PS3.6 Table A-1).
    pub const JPEG2000_LOSSLESS: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG2000_LOSSLESS));
    /// `1.2.840.10008.1.2.4.91` JPEG 2000 Image Compression (PS3.6 Table A-1).
    pub const JPEG2000: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG2000));
    /// `1.2.840.10008.1.2.4.92` JPEG 2000 Part 2 Multi-component Image Compression (Lossless Only) (PS3.6 Table A-1).
    pub const JPEG2000MC_LOSSLESS: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG2000MC_LOSSLESS));
    /// `1.2.840.10008.1.2.4.93` JPEG 2000 Part 2 Multi-component Image Compression (PS3.6 Table A-1).
    pub const JPEG2000MC: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEG2000MC));
    /// `1.2.840.10008.1.2.4.100` MPEG2 Main Profile / Main Level (PS3.6 Table A-1).
    pub const MPEG2MPML: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG2MPML));
    /// `1.2.840.10008.1.2.4.100.1` Fragmentable MPEG2 Main Profile / Main Level (PS3.6 Table A-1).
    pub const MPEG2MPMLF: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG2MPMLF));
    /// `1.2.840.10008.1.2.4.101` MPEG2 Main Profile / High Level (PS3.6 Table A-1).
    pub const MPEG2MPHL: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG2MPHL));
    /// `1.2.840.10008.1.2.4.101.1` Fragmentable MPEG2 Main Profile / High Level (PS3.6 Table A-1).
    pub const MPEG2MPHLF: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG2MPHLF));
    /// `1.2.840.10008.1.2.4.102` MPEG-4 AVC/H.264 High Profile / Level 4.1 (PS3.6 Table A-1).
    pub const MPEG4HP41: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP41));
    /// `1.2.840.10008.1.2.4.102.1` Fragmentable MPEG-4 AVC/H.264 High Profile / Level 4.1 (PS3.6 Table A-1).
    pub const MPEG4HP41F: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP41F));
    /// `1.2.840.10008.1.2.4.103` MPEG-4 AVC/H.264 BD-compatible High Profile / Level 4.1 (PS3.6 Table A-1).
    pub const MPEG4HP41BD: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP41BD));
    /// `1.2.840.10008.1.2.4.103.1` Fragmentable MPEG-4 AVC/H.264 BD-compatible High Profile / Level 4.1 (PS3.6 Table A-1).
    pub const MPEG4HP41BDF: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP41BDF));
    /// `1.2.840.10008.1.2.4.104` MPEG-4 AVC/H.264 High Profile / Level 4.2 For 2D Video (PS3.6 Table A-1).
    pub const MPEG4HP422D: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP422D));
    /// `1.2.840.10008.1.2.4.104.1` Fragmentable MPEG-4 AVC/H.264 High Profile / Level 4.2 For 2D Video (PS3.6 Table A-1).
    pub const MPEG4HP422DF: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP422DF));
    /// `1.2.840.10008.1.2.4.105` MPEG-4 AVC/H.264 High Profile / Level 4.2 For 3D Video (PS3.6 Table A-1).
    pub const MPEG4HP423D: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP423D));
    /// `1.2.840.10008.1.2.4.105.1` Fragmentable MPEG-4 AVC/H.264 High Profile / Level 4.2 For 3D Video (PS3.6 Table A-1).
    pub const MPEG4HP423DF: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP423DF));
    /// `1.2.840.10008.1.2.4.106` MPEG-4 AVC/H.264 Stereo High Profile / Level 4.2 (PS3.6 Table A-1).
    pub const MPEG4HP42STEREO: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP42STEREO));
    /// `1.2.840.10008.1.2.4.106.1` Fragmentable MPEG-4 AVC/H.264 Stereo High Profile / Level 4.2 (PS3.6 Table A-1).
    pub const MPEG4HP42STEREOF: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::MPEG4HP42STEREOF));
    /// `1.2.840.10008.1.2.4.107` HEVC/H.265 Main Profile / Level 5.1 (PS3.6 Table A-1).
    pub const HEVCMP51: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::HEVCMP51));
    /// `1.2.840.10008.1.2.4.108` HEVC/H.265 Main 10 Profile / Level 5.1 (PS3.6 Table A-1).
    pub const HEVCM10P51: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::HEVCM10P51));
    /// `1.2.840.10008.1.2.4.110` JPEG XL Lossless (PS3.6 Table A-1).
    pub const JPEGXL_LOSSLESS: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEGXL_LOSSLESS));
    /// `1.2.840.10008.1.2.4.111` JPEG XL JPEG Recompression (PS3.6 Table A-1).
    pub const JPEGXLJPEG_RECOMPRESSION: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEGXLJPEG_RECOMPRESSION));
    /// `1.2.840.10008.1.2.4.112` JPEG XL (PS3.6 Table A-1).
    pub const JPEGXL: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::JPEGXL));
    /// `1.2.840.10008.1.2.4.201` High-Throughput JPEG 2000 Image Compression (Lossless Only) (PS3.6 Table A-1).
    pub const HTJ2K_LOSSLESS: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::HTJ2K_LOSSLESS));
    /// `1.2.840.10008.1.2.4.202` High-Throughput JPEG 2000 with RPCL Options Image Compression (Lossless Only) (PS3.6 Table A-1).
    pub const HTJ2K_LOSSLESS_RPCL: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::HTJ2K_LOSSLESS_RPCL));
    /// `1.2.840.10008.1.2.4.203` High-Throughput JPEG 2000 Image Compression (PS3.6 Table A-1).
    pub const HTJ2K: TransferSyntax = TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::HTJ2K));
    /// `1.2.840.10008.1.2.5` RLE Lossless (PS3.6 Table A-1).
    pub const RLE_LOSSLESS: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::RLE_LOSSLESS));
    /// `1.2.840.10008.1.2.1.98` Encapsulated Uncompressed Explicit VR Little Endian (PS3.6 Table A-1).
    pub const ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(
            uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
        ));
    /// `1.2.840.10008.1.2.8.1` Deflated Image Frame Compression (PS3.6 Table A-1).
    pub const DEFLATED_IMAGE_FRAME_COMPRESSION: TransferSyntax =
        TransferSyntax::Encapsulated(EncapsulatedSyntax(uids::DEFLATED_IMAGE_FRAME_COMPRESSION));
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
                .map(|known| Self::Encapsulated(EncapsulatedSyntax(known))),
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
            Self::Encapsulated(syntax) => syntax.uid(),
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
            | Self::Encapsulated(_) => true,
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
            | Self::Encapsulated(_) => ByteOrder::LittleEndian,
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
        matches!(self, Self::Encapsulated(_))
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
            // An `EncapsulatedSyntax` is built from `ENCAPSULATED` only, its field is private,
            // and the test `every_transfer_syntax_is_a_uid` checks each UID of that list.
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
                    .map(|uid| TransferSyntax::from_uid(uid).expect("a listed transfer syntax")),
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

    /// Every constant of `TransferSyntax`, for the test below.
    const CONSTANTS: &[TransferSyntax] = &[
        TransferSyntax::JPEG_BASELINE8_BIT,
        TransferSyntax::JPEG_EXTENDED12_BIT,
        TransferSyntax::JPEG_EXTENDED35,
        TransferSyntax::JPEG_SPECTRAL_SELECTION_NON_HIERARCHICAL68,
        TransferSyntax::JPEG_SPECTRAL_SELECTION_NON_HIERARCHICAL79,
        TransferSyntax::JPEG_FULL_PROGRESSION_NON_HIERARCHICAL1012,
        TransferSyntax::JPEG_FULL_PROGRESSION_NON_HIERARCHICAL1113,
        TransferSyntax::JPEG_LOSSLESS,
        TransferSyntax::JPEG_LOSSLESS_NON_HIERARCHICAL15,
        TransferSyntax::JPEG_EXTENDED_HIERARCHICAL1618,
        TransferSyntax::JPEG_EXTENDED_HIERARCHICAL1719,
        TransferSyntax::JPEG_SPECTRAL_SELECTION_HIERARCHICAL2022,
        TransferSyntax::JPEG_SPECTRAL_SELECTION_HIERARCHICAL2123,
        TransferSyntax::JPEG_FULL_PROGRESSION_HIERARCHICAL2426,
        TransferSyntax::JPEG_FULL_PROGRESSION_HIERARCHICAL2527,
        TransferSyntax::JPEG_LOSSLESS_HIERARCHICAL28,
        TransferSyntax::JPEG_LOSSLESS_HIERARCHICAL29,
        TransferSyntax::JPEG_LOSSLESS_SV1,
        TransferSyntax::JPEGLS_LOSSLESS,
        TransferSyntax::JPEGLS_NEAR_LOSSLESS,
        TransferSyntax::JPEG2000_LOSSLESS,
        TransferSyntax::JPEG2000,
        TransferSyntax::JPEG2000MC_LOSSLESS,
        TransferSyntax::JPEG2000MC,
        TransferSyntax::MPEG2MPML,
        TransferSyntax::MPEG2MPMLF,
        TransferSyntax::MPEG2MPHL,
        TransferSyntax::MPEG2MPHLF,
        TransferSyntax::MPEG4HP41,
        TransferSyntax::MPEG4HP41F,
        TransferSyntax::MPEG4HP41BD,
        TransferSyntax::MPEG4HP41BDF,
        TransferSyntax::MPEG4HP422D,
        TransferSyntax::MPEG4HP422DF,
        TransferSyntax::MPEG4HP423D,
        TransferSyntax::MPEG4HP423DF,
        TransferSyntax::MPEG4HP42STEREO,
        TransferSyntax::MPEG4HP42STEREOF,
        TransferSyntax::HEVCMP51,
        TransferSyntax::HEVCM10P51,
        TransferSyntax::JPEGXL_LOSSLESS,
        TransferSyntax::JPEGXLJPEG_RECOMPRESSION,
        TransferSyntax::JPEGXL,
        TransferSyntax::HTJ2K_LOSSLESS,
        TransferSyntax::HTJ2K_LOSSLESS_RPCL,
        TransferSyntax::HTJ2K,
        TransferSyntax::RLE_LOSSLESS,
        TransferSyntax::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
        TransferSyntax::DEFLATED_IMAGE_FRAME_COMPRESSION,
    ];

    #[test]
    fn the_constants_are_the_encapsulated_transfer_syntaxes() {
        // Covers: REQ-ENC-0003
        assert_eq!(CONSTANTS.len(), ENCAPSULATED.len());
        for (constant, uid) in CONSTANTS.iter().zip(ENCAPSULATED) {
            assert_eq!(constant.uid(), *uid);
            assert_eq!(TransferSyntax::from_uid(uid), Some(*constant));
        }
    }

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
        assert_eq!(jpeg, TransferSyntax::JPEG_BASELINE8_BIT);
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
            Some(TransferSyntax::RLE_LOSSLESS),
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
