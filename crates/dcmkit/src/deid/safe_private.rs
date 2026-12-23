use crate::core::{Tag, Vr};
use crate::dictionary::Vm;

use crate::deid::generated;

/// One row of PS3.15 Table E.3.10-1 "Safe Private Attributes": a private data element that the
/// standard lists as thought safe from identity leakage, as the Retain Safe Private Option
/// (§E.3.10) may retain it.
///
/// A private data element `(gggg,xxee)` is identified by its Private Creator, its group `gggg`
/// and its offset `ee` within the block the creator reserves; the block number `xx` is assigned
/// per data set (PS3.5 §7.8.1). Shaped like [`dictionary::PrivateEntry`].
///
/// The table is a sample the standard gives: vendors do not guarantee these attributes to be
/// safe (PS3.15 §E.3.10, Note 1).
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::deid::safe_private;
///
/// let suv = safe_private("Philips PET Private Group", 0x7053, 0x00).expect("in Table E.3.10-1");
/// assert_eq!(suv.vr(), Some(Vr::Ds));
/// assert!(suv.meaning.starts_with("SUV Factor"));
/// ```
///
/// [`dictionary::PrivateEntry`]: crate::dictionary::PrivateEntry
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SafePrivate {
    /// The Private Creator column: the value of the Private Creator element `(gggg,00xx)` that
    /// reserves the block, as the table writes it (white space collapsed), e.g.
    /// `"Philips PET Private Group"`.
    pub creator: &'static str,
    /// The group `gggg` of the Data Element column, odd, e.g. `0x7053`.
    pub group: u16,
    /// The offset `ee` of the Data Element column within the creator's block: `0x00` for
    /// `(7053,xx00)`.
    pub element: u8,
    /// The VR column: the VR(s) in the table's order, e.g. `[Vr::Ow, Vr::Ob]` for `OW/OB`. Empty
    /// where the table gives none.
    pub vrs: &'static [Vr],
    /// The VM column; `None` where the table gives none.
    pub vm: Option<Vm>,
    /// The Meaning column, white space collapsed; empty where the table gives none.
    pub meaning: &'static str,
}

impl SafePrivate {
    /// The first VR of the VR column, if it gives one.
    #[must_use]
    pub fn vr(&self) -> Option<Vr> {
        self.vrs.first().copied()
    }
}

/// Every row of PS3.15 Table E.3.10-1 "Safe Private Attributes", in the standard's order.
#[must_use]
pub fn safe_private_attributes() -> &'static [SafePrivate] {
    &generated::SAFE_PRIVATE
}

/// The row of PS3.15 Table E.3.10-1 for the private data element at offset `element` (`ee`) of
/// the block that `creator` reserves in `group` (`gggg`). `None` if the table does not list it.
///
/// `creator` is the value of the Private Creator element with its padding removed, compared
/// exactly and case-sensitively, as [`PrivateDictionary::get`] takes it; the lookup does not
/// trim it.
///
/// [`PrivateDictionary::get`]: crate::dictionary::PrivateDictionary::get
///
/// # Examples
/// ```
/// use dcmkit::deid::safe_private;
///
/// assert!(safe_private("ELSCINT1", 0x00E1, 0x21).is_some());
/// assert!(safe_private("elscint1", 0x00E1, 0x21).is_none(), "case-sensitive");
/// assert!(safe_private("ELSCINT1 ", 0x00E1, 0x21).is_none(), "the caller removes the padding");
/// ```
#[must_use]
pub fn safe_private(creator: &str, group: u16, element: u8) -> Option<&'static SafePrivate> {
    let index = generated::SAFE_PRIVATE_BY_KEY
        .binary_search_by(|&(c, g, e, _)| (c, g, e).cmp(&(creator, group, element)))
        .ok()?;
    let &(_, _, _, row) = generated::SAFE_PRIVATE_BY_KEY.get(index)?;
    generated::SAFE_PRIVATE.get(usize::from(row))
}

/// The row of PS3.15 Table E.3.10-1 for the private data element `tag` in the block that
/// `creator` reserves: [`safe_private`] with the group and offset of `tag`
/// ([`Tag::private_element_offset`]), whatever block number the data set assigned. `None` for a
/// tag that is not a private data element in a reservable block (a public tag, a Private
/// Creator element) or that the table does not list.
///
/// `creator` is taken as by [`safe_private`]: its padding removed, compared exactly.
///
/// # Examples
/// ```
/// use dcmkit::core::Tag;
/// use dcmkit::deid::safe_private_tag;
///
/// // (7053,xx00) SUV Factor, in the block 0x11 a data set reserved for the creator.
/// let creator = "Philips PET Private Group";
/// let suv = safe_private_tag(creator, Tag::new(0x7053, 0x1100)).expect("in Table E.3.10-1");
/// assert_eq!((suv.group, suv.element), (0x7053, 0x00));
/// assert!(safe_private_tag(creator, Tag::new(0x7053, 0x0011)).is_none(), "the creator element");
/// ```
#[must_use]
pub fn safe_private_tag(creator: &str, tag: Tag) -> Option<&'static SafePrivate> {
    safe_private(creator, tag.group, tag.private_element_offset()?)
}

#[cfg(test)]
mod tests {
    use crate::deid::generated::{SAFE_PRIVATE, SAFE_PRIVATE_BY_KEY};

    // Covers: REQ-DEID-0001
    #[test]
    fn the_index_is_sorted_and_names_every_row_once() {
        assert_eq!(SAFE_PRIVATE_BY_KEY.len(), SAFE_PRIVATE.len());
        assert!(
            SAFE_PRIVATE_BY_KEY
                .windows(2)
                .all(|pair| (pair[0].0, pair[0].1, pair[0].2) < (pair[1].0, pair[1].1, pair[1].2)),
            "sorted, keys unique"
        );
        let mut rows: Vec<u16> = SAFE_PRIVATE_BY_KEY.iter().map(|&(.., row)| row).collect();
        rows.sort_unstable();
        assert!(
            rows.iter()
                .copied()
                .eq(0..u16::try_from(SAFE_PRIVATE.len()).unwrap())
        );
        for &(creator, group, element, row) in &SAFE_PRIVATE_BY_KEY {
            let entry = &SAFE_PRIVATE[usize::from(row)];
            assert_eq!(
                (entry.creator, entry.group, entry.element),
                (creator, group, element)
            );
        }
    }
}
