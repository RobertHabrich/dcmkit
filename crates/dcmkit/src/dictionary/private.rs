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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

impl PrivateEntry<'_> {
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

/// The private dictionary that knows nothing — the default where a [`PrivateDictionary`] is
/// optional.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoPrivateDictionary;

impl PrivateDictionary for NoPrivateDictionary {
    fn get(&self, _creator: &str, _group: u16, _offset: u8) -> Option<PrivateEntry<'_>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{NoPrivateDictionary, PrivateDictionary, PrivateEntry};
    use crate::core::{Tag, Vr};
    use crate::dictionary::Vm;

    /// A one-vendor dictionary, as an implementor would write it.
    struct AcmeDictionary;

    impl PrivateDictionary for AcmeDictionary {
        fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
            match (creator, group, offset) {
                ("ACME 1.0", 0x0009, 0x01) => Some(PrivateEntry {
                    keyword: "AcmeSerialNumber",
                    name: "Serial Number",
                    vrs: &[Vr::Lo],
                    vm: Some(Vm::fixed(1)),
                }),
                ("ACME 1.0", 0x0009, 0x02) => Some(PrivateEntry {
                    keyword: "",
                    name: "Calibration Table",
                    vrs: &[Vr::Ob, Vr::Ow],
                    vm: None,
                }),
                _ => None,
            }
        }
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

    #[test]
    fn the_empty_dictionary_knows_nothing() {
        // Covers: REQ-CORE-0002
        assert!(NoPrivateDictionary.get("ACME 1.0", 0x0009, 0x01).is_none());
        assert!(
            NoPrivateDictionary
                .get_tag("ACME 1.0", Tag::new(0x0009, 0x1001))
                .is_none()
        );
    }
}
