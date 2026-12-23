use crate::core::Vr;

use crate::encoding::error::EncodeError;

/// The padding byte an encoder must append to a value of `vr` that is `value_length` bytes long,
/// or `None` if the value is already even and needs none (PS3.5 §6.2 Table 6.2-1, §7.1).
///
/// Every data element's value field is of even length; a value whose significant bytes are an odd
/// count is padded with the byte its VR's row of Table 6.2-1 names — a trailing SPACE (`20H`) for
/// the character-string VRs, a trailing NULL (`00H`) for UI and OB (and, by the same reading of an
/// octet stream of unknown encoding, UN). The padding is not part of the value: a decoder strips
/// it when it interprets the bytes.
///
/// # Errors
/// [`EncodeError::OddLengthValue`] if `value_length` is odd and [`Vr::padding`] names no padding
/// byte for `vr` — the fixed-size binary VRs, the word-and-wider streams OW, OL, OV, OF and OD,
/// and SQ, whose values are even by construction. An odd length there is a malformed value, not
/// something to round up.
pub(crate) fn padding_for(vr: Vr, value_length: usize) -> Result<Option<u8>, EncodeError> {
    if value_length.is_multiple_of(2) {
        return Ok(None);
    }
    vr.padding().map(Some).ok_or(EncodeError::OddLengthValue {
        vr: vr.code(),
        length: value_length,
    })
}

#[cfg(test)]
mod tests {
    use super::padding_for;
    use crate::core::Vr;
    use crate::encoding::error::EncodeError;

    #[test]
    fn even_values_are_never_padded() {
        // Covers: REQ-ENC-0014
        for vr in Vr::ALL.iter().copied() {
            assert_eq!(padding_for(vr, 0), Ok(None), "{}", vr.code());
            assert_eq!(padding_for(vr, 8), Ok(None), "{}", vr.code());
        }
    }

    #[test]
    fn odd_values_take_the_padding_byte_of_their_vr() {
        // Covers: REQ-ENC-0014
        // The NULL-padded VRs of Table 6.2-1, plus UN as an octet stream (PS3.5 §6.2.2).
        for vr in [Vr::Ui, Vr::Ob, Vr::Un] {
            assert_eq!(padding_for(vr, 5), Ok(Some(0x00)), "{}", vr.code());
        }
        // The character-string VRs pad with SPACE.
        for vr in [
            Vr::Ae,
            Vr::As,
            Vr::Cs,
            Vr::Da,
            Vr::Ds,
            Vr::Dt,
            Vr::Is,
            Vr::Lo,
            Vr::Lt,
            Vr::Pn,
            Vr::Sh,
            Vr::St,
            Vr::Tm,
            Vr::Uc,
            Vr::Ur,
            Vr::Ut,
        ] {
            assert_eq!(padding_for(vr, 5), Ok(Some(b' ')), "{}", vr.code());
        }
    }

    #[test]
    fn odd_value_of_a_vr_without_padding_is_an_error() {
        // Covers: REQ-ENC-0014
        for vr in [
            Vr::Us,
            Vr::Ss,
            Vr::Ul,
            Vr::At,
            Vr::Fd,
            Vr::Ow,
            Vr::Of,
            Vr::Sq,
        ] {
            assert_eq!(
                padding_for(vr, 7),
                Err(EncodeError::OddLengthValue {
                    vr: vr.code(),
                    length: 7,
                }),
                "{}",
                vr.code()
            );
        }
    }

    #[test]
    fn padding_agrees_with_the_vr_table() {
        // Covers: REQ-ENC-0014
        for vr in Vr::ALL.iter().copied() {
            assert_eq!(
                padding_for(vr, 1).ok().flatten(),
                vr.padding(),
                "{}",
                vr.code()
            );
        }
    }
}
