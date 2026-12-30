//! What the test binaries of the library share.

#[cfg(feature = "jpeg2000")]
pub(crate) mod jpeg2000;

use dcmkit::core::{Tag, Vr};
use dcmkit::encoding::TransferSyntax;

/// Appends the data element `tag` of `vr` with `value` to `out`, written by hand from the standard,
/// so that a test's input owes nothing to the library's own writer: the little-endian Explicit VR
/// form (PS3.5 §7.1.2) or, if `ts` is Implicit VR Little Endian, the Implicit VR one (PS3.5 §7.1.3).
/// A value of odd length is padded with the byte of its VR (PS3.5 §6.2).
///
/// # Panics
/// If `ts` is another transfer syntax than the two, or the value is too long for its length field.
pub(crate) fn put_element(tag: Tag, vr: Vr, value: &[u8], ts: TransferSyntax, out: &mut Vec<u8>) {
    let odd = value.len() % 2 == 1;
    let length = value.len() + usize::from(odd);
    let long = u32::try_from(length).expect("fits").to_le_bytes();
    out.extend(tag.group.to_le_bytes());
    out.extend(tag.element.to_le_bytes());
    match ts {
        TransferSyntax::ImplicitVrLittleEndian => out.extend(long),
        TransferSyntax::ExplicitVrLittleEndian => {
            out.extend(vr.code().as_bytes());
            // The VRs of Table 7.1-1: two reserved bytes and a 32-bit length.
            if matches!(
                vr,
                Vr::Ob
                    | Vr::Od
                    | Vr::Of
                    | Vr::Ol
                    | Vr::Ov
                    | Vr::Ow
                    | Vr::Sq
                    | Vr::Sv
                    | Vr::Uc
                    | Vr::Un
                    | Vr::Ur
                    | Vr::Ut
                    | Vr::Uv
            ) {
                out.extend([0, 0]);
                out.extend(long);
            } else {
                out.extend(u16::try_from(length).expect("fits").to_le_bytes());
            }
        }
        other => panic!("{other:?} is not written here"),
    }
    out.extend_from_slice(value);
    if odd {
        out.push(match vr {
            Vr::Ui | Vr::Ob | Vr::Un => 0,
            _ => b' ',
        });
    }
}
