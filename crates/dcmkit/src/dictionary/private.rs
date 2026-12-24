//! Private data elements (PS3.5 §7.8): the hook for vendor dictionaries.
//!
//! A private data element `(gggg,xxyy)` (odd `gggg`) is identified not by its tag alone but by
//! the *creator* named in the Private Creator element `(gggg,00xx)` and its offset `yy` within
//! the block that element reserves — the block number `xx` is assigned per data set (PS3.5
//! §7.8.1). A private dictionary is therefore keyed by `(creator, group, offset)`, and the
//! library ships none: implement [`PrivateDictionary`] for a vendor's registry, or read one from
//! text in DCMTK's dictionary format with
//! [`DicPrivateDictionary`](crate::dictionary::DicPrivateDictionary), and pass it where a private
//! lookup is offered.

use crate::core::{Tag, Vr};

use crate::dictionary::Vm;

/// One private data element as a private dictionary describes it.
///
/// Borrows from the dictionary that returned it, so dictionaries can be loaded at run time.
///
/// A dictionary makes one with [`new`](Self::new) and adds what else it knows:
///
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::{PrivateDictionary, PrivateEntry, Vm};
///
/// struct Acme;
///
/// impl PrivateDictionary for Acme {
///     fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
///         match (creator, group, offset) {
///             ("ACME 1.0", 0x0009, 0x01) => Some(
///                 PrivateEntry::new(&[Vr::Lo])
///                     .with_name("Serial Number")
///                     .with_vm(Vm::fixed(1)),
///             ),
///             _ => None,
///         }
///     }
/// }
///
/// let entry = Acme.get("ACME 1.0", 0x0009, 0x01).expect("known");
/// assert_eq!((entry.name, entry.vr()), ("Serial Number", Some(Vr::Lo)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrivateEntry<'a> {
    /// A keyword-like identifier, if the dictionary has one (private elements have no official
    /// keywords). Empty otherwise.
    pub keyword: &'a str,
    /// The human-readable name. Empty if unknown.
    pub name: &'a str,
    /// The VR(s) the element carries, preferred first. Empty if unknown.
    pub vrs: &'a [Vr],
    /// The value multiplicity, if known.
    pub vm: Option<Vm>,
}

impl<'a> PrivateEntry<'a> {
    /// An entry with these VRs, preferred first, and nothing else known. `vrs` is empty if they
    /// are not known either.
    #[must_use]
    pub const fn new(vrs: &'a [Vr]) -> Self {
        Self {
            keyword: "",
            name: "",
            vrs,
            vm: None,
        }
    }

    /// This entry with a keyword-like identifier.
    #[must_use]
    pub const fn with_keyword(mut self, keyword: &'a str) -> Self {
        self.keyword = keyword;
        self
    }

    /// This entry with a human-readable name.
    #[must_use]
    pub const fn with_name(mut self, name: &'a str) -> Self {
        self.name = name;
        self
    }

    /// This entry with a value multiplicity.
    #[must_use]
    pub const fn with_vm(mut self, vm: Vm) -> Self {
        self.vm = Some(vm);
        self
    }

    /// The first (preferred) VR, if known.
    #[must_use]
    pub fn vr(&self) -> Option<Vr> {
        self.vrs.first().copied()
    }
}

/// A dictionary of private data elements, keyed by private creator (PS3.5 §7.8.1).
pub trait PrivateDictionary {
    /// Looks up the element at `offset` (`yy`) in the block that `creator` reserves in `group`
    /// (`gggg`, odd). `creator` is the value of the Private Creator element with its padding
    /// removed, e.g. `"SIEMENS CSA HEADER"`.
    fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>>;

    /// Looks up the private data element `tag` as reserved by `creator`: `None` if `tag` is not a
    /// private data element in a reservable block (see [`Tag::private_creator`]) or the
    /// dictionary does not know it.
    fn get_tag(&self, creator: &str, tag: Tag) -> Option<PrivateEntry<'_>> {
        let offset = tag.private_element_offset()?;
        self.get(creator, tag.group, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::{PrivateDictionary, PrivateEntry};
    use crate::core::{Tag, Vr};
    use crate::dictionary::Vm;

    /// A one-vendor dictionary, as an implementor would write it.
    struct AcmeDictionary;

    impl PrivateDictionary for AcmeDictionary {
        fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
            match (creator, group, offset) {
                ("ACME 1.0", 0x0009, 0x01) => Some(
                    PrivateEntry::new(&[Vr::Lo])
                        .with_keyword("AcmeSerialNumber")
                        .with_name("Serial Number")
                        .with_vm(Vm::fixed(1)),
                ),
                ("ACME 1.0", 0x0009, 0x02) => {
                    Some(PrivateEntry::new(&[Vr::Ob, Vr::Ow]).with_name("Calibration Table"))
                }
                _ => None,
            }
        }
    }

    #[test]
    fn an_entry_has_what_it_was_made_with_and_nothing_else() {
        // Covers: REQ-CORE-0002
        const BARE: PrivateEntry<'static> = PrivateEntry::new(&[Vr::Ds]);
        const FULL: PrivateEntry<'static> = BARE
            .with_keyword("AcmeDose")
            .with_name("Dose")
            .with_vm(Vm::range(1, 3));

        assert_eq!((BARE.keyword, BARE.name), ("", ""));
        assert_eq!((BARE.vrs, BARE.vm), (&[Vr::Ds][..], None));
        assert_eq!(PrivateEntry::new(&[]).vr(), None);

        assert_eq!((FULL.keyword, FULL.name), ("AcmeDose", "Dose"));
        assert_eq!((FULL.vrs, FULL.vm), (BARE.vrs, Some(Vm::range(1, 3))));
    }

    #[test]
    fn looks_up_by_creator_group_and_offset() {
        // Covers: REQ-CORE-0002
        let dict = AcmeDictionary;
        let serial = dict.get("ACME 1.0", 0x0009, 0x01).unwrap();
        assert_eq!(serial.keyword, "AcmeSerialNumber");
        assert_eq!(serial.vr(), Some(Vr::Lo));
        assert_eq!(
            dict.get("ACME 1.0", 0x0009, 0x02).unwrap().vr(),
            Some(Vr::Ob)
        );
        assert!(dict.get("ACME 1.0", 0x0009, 0x03).is_none());
        assert!(
            dict.get("ACME 2.0", 0x0009, 0x01).is_none(),
            "other creator"
        );
        assert!(dict.get("ACME 1.0", 0x0011, 0x01).is_none(), "other group");
    }

    #[test]
    fn tag_lookup_is_independent_of_the_block_number() {
        // Covers: REQ-CORE-0002
        let dict = AcmeDictionary;
        // (0009,1001) with creator in (0009,0010), or (0009,2001) with it in (0009,0020): the
        // same element.
        let in_block_10 = dict.get_tag("ACME 1.0", Tag::new(0x0009, 0x1001)).unwrap();
        let in_block_20 = dict.get_tag("ACME 1.0", Tag::new(0x0009, 0x2001)).unwrap();
        assert_eq!(in_block_10, in_block_20);
        assert_eq!(in_block_10.name, "Serial Number");

        assert!(
            dict.get_tag("ACME 1.0", Tag::new(0x0009, 0x0010)).is_none(),
            "the creator element is not in a block"
        );
        assert!(
            dict.get_tag("ACME 1.0", Tag::new(0x0008, 0x1001)).is_none(),
            "public tag"
        );
    }
}
