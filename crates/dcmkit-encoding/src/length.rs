use dcmkit_core::Vr;

/// Returns `true` if `vr` uses the **long length form** in Explicit VR encoding — two reserved
/// bytes (0000H) followed by a 32-bit Value Length — rather than the 16-bit short form (PS3.5
/// §7.1.2, Tables 7.1-1 and 7.1-2).
///
/// PS3.5 §7.1.2 lists the VRs of the short form: AE, AS, AT, CS, DA, DS, DT, FL, FD, IS, LO, LT,
/// PN, SH, SL, SS, ST, TM, UI, UL and US. All other VRs use the long form: OB, OD, OF, OL, OV, OW,
/// SQ, SV, UC, UN, UR, UT and UV in the 2026c edition, and any VR a later edition adds (PS3.5
/// §6.2), so the function names the short form and answers `true` for everything else.
#[must_use]
pub const fn uses_long_length_form(vr: Vr) -> bool {
    !matches!(
        vr,
        Vr::Ae
            | Vr::As
            | Vr::At
            | Vr::Cs
            | Vr::Da
            | Vr::Ds
            | Vr::Dt
            | Vr::Fl
            | Vr::Fd
            | Vr::Is
            | Vr::Lo
            | Vr::Lt
            | Vr::Pn
            | Vr::Sh
            | Vr::Sl
            | Vr::Ss
            | Vr::St
            | Vr::Tm
            | Vr::Ui
            | Vr::Ul
            | Vr::Us
    )
}

#[cfg(test)]
mod tests {
    use super::uses_long_length_form;
    use dcmkit_core::Vr;

    /// The VRs PS3.5 §7.1.2 lists for the 16-bit Value Length Field (Table 7.1-2).
    const SHORT: [Vr; 21] = [
        Vr::Ae,
        Vr::As,
        Vr::At,
        Vr::Cs,
        Vr::Da,
        Vr::Ds,
        Vr::Dt,
        Vr::Fl,
        Vr::Fd,
        Vr::Is,
        Vr::Lo,
        Vr::Lt,
        Vr::Pn,
        Vr::Sh,
        Vr::Sl,
        Vr::Ss,
        Vr::St,
        Vr::Tm,
        Vr::Ui,
        Vr::Ul,
        Vr::Us,
    ];

    /// "All other VRs" of PS3.5 §7.1.2 in the 2026c edition: reserved bytes and a 32-bit Value
    /// Length Field (Table 7.1-1).
    const LONG: [Vr; 13] = [
        Vr::Ob,
        Vr::Od,
        Vr::Of,
        Vr::Ol,
        Vr::Ov,
        Vr::Ow,
        Vr::Sq,
        Vr::Sv,
        Vr::Uc,
        Vr::Un,
        Vr::Ur,
        Vr::Ut,
        Vr::Uv,
    ];

    #[test]
    fn long_form_set_matches_ps35() {
        // Covers: REQ-ENC-0002
        for vr in Vr::ALL.iter().copied() {
            // A VR added to `Vr` fails here until it is placed in one of the two sets.
            assert_ne!(
                SHORT.contains(&vr),
                LONG.contains(&vr),
                "{} is in neither set or in both",
                vr.code()
            );
            assert_eq!(
                uses_long_length_form(vr),
                LONG.contains(&vr),
                "{}",
                vr.code()
            );
        }
        assert_eq!(SHORT.len() + LONG.len(), Vr::ALL.len());
    }
}
