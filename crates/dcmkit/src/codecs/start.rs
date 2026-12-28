//! How the codestreams of the compressed transfer syntaxes begin, by which the frames of fragments
//! without an offset table are told apart (PS3.5 Annex A.4). Nothing after the start is read: this
//! is no parser of these formats.

use crate::dictionary::uids;

/// Whether the first bytes of a fragment are the start of a codestream.
type IsStart = fn(&[u8]) -> bool;

/// The transfer syntaxes whose starts the library knows, whether or not it decodes them.
///
/// Not those with one fragment for each frame, whose number settles it: RLE Lossless (PS3.5 Annex
/// A.4.2), Encapsulated Uncompressed (PS3.5 Annex A.4.11), JPEG XL (PS3.5 Annex A.4.12) and Deflated
/// Image Frame (PS3.5 Annex A.4.13). HTJ2K has that rule too (PS3.5 Annex A.4.4) but is read
/// leniently, as its frames start like those of JPEG 2000. Nor the multi-component syntaxes of
/// JPEG 2000 Part 2, where a codestream can be of several frames.
pub(super) const STARTS: [(&str, IsStart); 11] = [
    (uids::JPEG_BASELINE8_BIT, jpeg),
    (uids::JPEG_EXTENDED12_BIT, jpeg),
    (uids::JPEG_LOSSLESS, jpeg),
    (uids::JPEG_LOSSLESS_SV1, jpeg),
    (uids::JPEGLS_LOSSLESS, jpeg),
    (uids::JPEGLS_NEAR_LOSSLESS, jpeg),
    (uids::JPEG2000_LOSSLESS, jpeg_2000),
    (uids::JPEG2000, jpeg_2000),
    (uids::HTJ2K_LOSSLESS, jpeg_2000),
    (uids::HTJ2K_LOSSLESS_RPCL, jpeg_2000),
    (uids::HTJ2K, jpeg_2000),
];

/// JPEG and JPEG-LS: the marker SOI, `FF D8`, and the `FF` that the next marker begins with. SOI can
/// have any number of bytes `FF` before it to fill up, which PS3.5 Annex A.4 advises against.
///
/// Coded data holds no SOI. In JPEG a byte `FF` in it is followed by `00`, or is that of a restart
/// marker, `D0` to `D7`; in JPEG-LS it is followed by a byte below `80`. A metadata segment can hold
/// one: that of a thumbnail.
///
/// A start that is cut before the last of these bytes is not found.
fn jpeg(start: &[u8]) -> bool {
    let fill = start.iter().take_while(|&&byte| byte == 0xFF).count();
    fill > 0
        && start
            .get(fill..)
            .is_some_and(|rest| rest.starts_with(&[0xD8, 0xFF]))
}

/// JPEG 2000 and HTJ2K: the marker SOC and that of the segment SIZ, which has to follow it. Or the
/// signature box of a JP2 file around the codestream, which PS3.5 Annex A.4.4 forbids and some files
/// have.
fn jpeg_2000(start: &[u8]) -> bool {
    const SOC_SIZ: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];
    const JP2_SIGNATURE: [u8; 12] = *b"\0\0\0\x0CjP  \r\n\x87\n";
    start.starts_with(&SOC_SIZ) || start.starts_with(&JP2_SIGNATURE)
}

#[cfg(test)]
mod tests {
    use super::{STARTS, jpeg, jpeg_2000};
    use crate::codecs::CodecRegistry;
    use crate::dictionary::uids;

    // Covers: REQ-CODEC-0004
    #[test]
    fn a_jpeg_codestream_starts_with_soi_and_a_marker() {
        for start in [
            &[0xFF, 0xD8, 0xFF][..],
            &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16],
            &[0xFF, 0xD8, 0xFF, 0xFF, 0xDB],
            &[0xFF, 0xFF, 0xD8, 0xFF],
        ] {
            assert!(jpeg(start), "{start:X?}");
        }
        for start in [
            &[][..],
            &[0xFF],
            &[0xFF, 0xD8],
            &[0xD8, 0xFF],
            &[0xFF, 0xD8, 0x00, 0xFF],
            &[0xFF, 0xD9, 0xFF, 0xD8, 0xFF],
            &[0xFF, 0xDA, 0, 8],
            &[0xFF; 32],
            // A thumbnail in the middle of a fragment.
            &[0x00, 0x10, 0xFF, 0xD8, 0xFF, 0xDB],
            &[0xFF, 0x4F, 0xFF, 0x51],
        ] {
            assert!(!jpeg(start), "{start:X?}");
        }
    }

    /// As far as the bytes that are looked at go.
    // Covers: REQ-CODEC-0004
    #[test]
    fn soi_can_follow_fill_bytes() {
        let filled = |fill: usize| {
            let mut start = vec![0xFF; fill];
            start.extend([0xD8, 0xFF, 0xDB]);
            start.truncate(CodecRegistry::CODESTREAM_START_LEN);
            start
        };
        assert!((1..=30).all(|fill| jpeg(&filled(fill))));
        assert!(!jpeg(&filled(31)));
        assert!(!jpeg(&filled(0)));
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn a_jpeg_2000_codestream_starts_with_soc_and_siz_or_in_a_jp2_file() {
        let signature = [0, 0, 0, 12, 0x6A, 0x50, 0x20, 0x20, 0x0D, 0x0A, 0x87, 0x0A];
        for start in [
            &[0xFF, 0x4F, 0xFF, 0x51][..],
            &[0xFF, 0x4F, 0xFF, 0x51, 0, 41],
            &signature,
        ] {
            assert!(jpeg_2000(start), "{start:X?}");
        }
        for start in [
            &[][..],
            &[0xFF, 0x4F],
            &[0xFF, 0x4F, 0xFF],
            &[0xFF, 0x4F, 0xFF, 0x52],
            &[0xFF, 0x4F, 0x00, 0x51],
            &[0xFF, 0xFF, 0x4F, 0xFF, 0x51],
            &[0x00, 0xFF, 0x4F, 0xFF, 0x51],
            &[0xFF, 0xD8, 0xFF, 0xE0],
            &signature[..11],
        ] {
            assert!(!jpeg_2000(start), "{start:X?}");
        }
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn the_registry_knows_these_starts_and_no_others() {
        let codecs = CodecRegistry::new();
        for (uid, _) in STARTS {
            let is_start = codecs.codestream_start(uid).expect("an entry");
            assert_ne!(
                is_start(b"\xFF\xD8\xFF"),
                is_start(b"\xFF\x4F\xFF\x51"),
                "{uid}"
            );
        }
        for uid in [
            uids::RLE_LOSSLESS,
            uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
            uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
            uids::JPEG2000MC_LOSSLESS,
            uids::JPEG2000MC,
            uids::JPEGXL_LOSSLESS,
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
        ] {
            assert!(codecs.codestream_start(uid).is_none(), "{uid}");
        }
    }
}
