use dicom_core::Vr;

/// Returns `true` if `vr` uses the **long length form** in Explicit VR encoding — two reserved
/// bytes followed by a 4-byte length — rather than the 2-byte short length form (PS3.5 §7.1.2).
///
/// The long-form VRs are OB, OD, OF, OL, OV, OW, SQ, UC, UN, UR, and UT.
#[must_use]
pub const fn uses_long_length_form(vr: Vr) -> bool {
    matches!(
        vr,
        Vr::Ob
            | Vr::Od
            | Vr::Of
            | Vr::Ol
            | Vr::Ov
            | Vr::Ow
            | Vr::Sq
            | Vr::Uc
            | Vr::Un
            | Vr::Ur
            | Vr::Ut
    )
}

#[cfg(test)]
mod tests {
    use super::uses_long_length_form;
    use dicom_core::Vr;

    #[test]
    fn long_form_set_matches_ps35() {
        // Covers: REQ-ENC-0002
        let long = [
            Vr::Ob,
            Vr::Od,
            Vr::Of,
            Vr::Ol,
            Vr::Ov,
            Vr::Ow,
            Vr::Sq,
            Vr::Uc,
            Vr::Un,
            Vr::Ur,
            Vr::Ut,
        ];
        for vr in Vr::ALL.iter().copied() {
            assert_eq!(
                uses_long_length_form(vr),
                long.contains(&vr),
                "{}",
                vr.code()
            );
        }
    }
}
