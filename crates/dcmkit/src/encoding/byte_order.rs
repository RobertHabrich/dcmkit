use crate::core::Vr;

/// The byte ordering of a transfer syntax (PS3.5 §7.3).
///
/// Every non-retired transfer syntax is little endian; only the retired Explicit VR Big Endian
/// (PS3.5 Annex A.3) orders multi-byte binary values, tags and lengths most significant byte
/// first, and GE's private transfer syntax the value of Pixel Data alone
/// ([`TransferSyntax::value_byte_order`](crate::encoding::TransferSyntax::value_byte_order),
/// [`swap_words`]). The library
/// keeps values in **little-endian** order in memory: decoders that hand out owned bytes swap
/// big-endian input on the way in (see [`swap_value_bytes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ByteOrder {
    /// Least significant byte first.
    LittleEndian,
    /// Most significant byte first (Explicit VR Big Endian, and the Pixel Data of GE's private
    /// transfer syntax).
    BigEndian,
}

/// Reverses the byte order of every fixed-size unit of a binary-VR value in place, converting
/// between big- and little-endian encodings (PS3.5 §7.3). Values of other VRs are left as they
/// are.
///
/// The unit is the VR's word size: 2 bytes for `US`, `SS`, `OW` and `AT` (an `AT` value is a
/// group and an element number, each swapped on its own), 4 for `UL`, `SL`, `FL`, `OF`, `OL`,
/// and 8 for `FD`, `OD`, `OV`, `UV`, `SV`. Character-string VRs, `OB`, `UN` and `SQ` have no
/// byte order. A trailing partial unit — only possible in a non-conformant value whose length is
/// not a multiple of the word size — is left untouched.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::encoding::swap_value_bytes;
///
/// let mut rows = [0x02, 0x00]; // US 512, big endian
/// swap_value_bytes(Vr::Us, &mut rows);
/// assert_eq!(u16::from_le_bytes(rows), 512);
///
/// let mut name = *b"DOE^JOHN";
/// swap_value_bytes(Vr::Pn, &mut name);
/// assert_eq!(&name, b"DOE^JOHN");
/// ```
pub fn swap_value_bytes(vr: Vr, value: &mut [u8]) {
    swap_words(swap_word_size(vr), value);
}

/// Reverses the byte order of every `word_size`-byte word of `value` in place (PS3.5 §7.3), as
/// [`swap_value_bytes`] does by a VR's word size, for a value whose word size its VR does not
/// give: the Pixel Data of GE's private transfer syntax, 16-bit words whatever VR it is held as
/// ([`TransferSyntax::value_swap_size`](crate::encoding::TransferSyntax::value_swap_size)). A trailing
/// partial word is left untouched; a `word_size` of `0` or `1` changes nothing.
///
/// # Examples
/// ```
/// use dcmkit::encoding::swap_words;
///
/// let mut pixels = [1, 2, 3, 4, 5];
/// swap_words(2, &mut pixels);
/// assert_eq!(pixels, [2, 1, 4, 3, 5]);
/// ```
pub fn swap_words(word_size: usize, value: &mut [u8]) {
    if word_size > 1 {
        for word in value.chunks_exact_mut(word_size) {
            word.reverse();
        }
    }
}

/// The word size in bytes that [`swap_value_bytes`] reverses for values of `vr`: `2`, `4` or `8`
/// for the binary VRs, `1` for VRs whose values have no byte order (PS3.5 §6.2 Table 6.2-1), so
/// that `swap_word_size(vr) > 1` tells whether a byte-order conversion changes anything. A VR
/// added to a later edition is not swapped until it is listed here.
#[must_use]
pub const fn swap_word_size(vr: Vr) -> usize {
    match vr {
        Vr::Us | Vr::Ss | Vr::Ow | Vr::At => 2,
        Vr::Ul | Vr::Sl | Vr::Fl | Vr::Of | Vr::Ol => 4,
        Vr::Fd | Vr::Od | Vr::Ov | Vr::Uv | Vr::Sv => 8,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::{swap_value_bytes, swap_word_size};
    use crate::core::Vr;

    #[test]
    fn swaps_two_four_and_eight_byte_units() {
        // Covers: REQ-ENC-0005
        let mut us = [0x01, 0x02, 0x03, 0x04];
        swap_value_bytes(Vr::Us, &mut us);
        assert_eq!(us, [0x02, 0x01, 0x04, 0x03]);

        let mut at = [0x00, 0x10, 0x00, 0x20]; // (0010,0020) big endian
        swap_value_bytes(Vr::At, &mut at);
        assert_eq!(
            at,
            [0x10, 0x00, 0x20, 0x00],
            "group and element swapped separately"
        );

        let mut ul = [0x01, 0x02, 0x03, 0x04];
        swap_value_bytes(Vr::Ul, &mut ul);
        assert_eq!(ul, [0x04, 0x03, 0x02, 0x01]);

        let mut fd = 1.5_f64.to_be_bytes();
        swap_value_bytes(Vr::Fd, &mut fd);
        assert_eq!(fd, 1.5_f64.to_le_bytes());

        let mut ow = [0xAA, 0xBB, 0xCC, 0xDD];
        swap_value_bytes(Vr::Ow, &mut ow);
        assert_eq!(ow, [0xBB, 0xAA, 0xDD, 0xCC]);
    }

    #[test]
    fn leaves_strings_bytes_and_unknowns_alone() {
        // Covers: REQ-ENC-0005
        for vr in [Vr::Pn, Vr::Ui, Vr::Ob, Vr::Un, Vr::Ut, Vr::Sq] {
            let mut value = [0x01, 0x02, 0x03, 0x04];
            swap_value_bytes(vr, &mut value);
            assert_eq!(value, [0x01, 0x02, 0x03, 0x04], "{}", vr.code());
        }
    }

    #[test]
    fn trailing_partial_unit_is_untouched() {
        // Covers: REQ-ENC-0005
        let mut odd = [0x01, 0x02, 0x03, 0x04, 0x05];
        swap_value_bytes(Vr::Ul, &mut odd);
        assert_eq!(odd, [0x04, 0x03, 0x02, 0x01, 0x05]);
        let mut empty: [u8; 0] = [];
        swap_value_bytes(Vr::Us, &mut empty);
    }

    #[test]
    fn swap_is_its_own_inverse() {
        // Covers: REQ-ENC-0005
        let original: Vec<u8> = (0..16).collect();
        for vr in Vr::ALL.iter().copied() {
            let mut value = original.clone();
            swap_value_bytes(vr, &mut value);
            swap_value_bytes(vr, &mut value);
            assert_eq!(value, original, "{}", vr.code());
        }
    }

    #[test]
    fn every_vr_has_a_word_size() {
        // Covers: REQ-ENC-0005
        for vr in Vr::ALL.iter().copied() {
            assert!(matches!(swap_word_size(vr), 1 | 2 | 4 | 8), "{}", vr.code());
        }
    }
}
