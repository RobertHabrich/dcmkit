//! The private dictionary a data set carries for itself: the Private Data Element
//! Characteristics Sequence (0008,0300) of the SOP Common Module (PS3.3 §C.12.1, Table C.12-1;
//! §C.12.1.1.7).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use crate::core::{Tag, Vr};
use crate::dictionary::{PrivateDictionary, PrivateEntry, Vm, tags};

use crate::object::{DataElement, Dataset, PathStep, TagPath, trim_padding};

/// A [`PrivateDictionary`] read from the Private Data Element Characteristics Sequence
/// (0008,0300) of a data set: the description of its own private data elements that the SOP
/// Common Module lets a SOP Instance carry (PS3.3 §C.12.1, Table C.12-1; §C.12.1.1.7).
///
/// Each item of (0008,0300) names a block by its Private Group Reference (0008,0301), an odd
/// group, and its Private Creator Reference (0008,0302), the value of the Private Creator that
/// reserves it; each item of its Private Data Element Definition Sequence (0008,0310) describes
/// one element of that block. Of each such definition:
///
/// - Private Data Element (0008,0308) is the element's offset `yy` within the block, the low byte
///   of its tag `(gggg,xxyy)`. The standard calls it "the last two digits of the Data Element
///   Tag", and then "the Value of xx in (gggg,00xx)", the place of the block number in the
///   Private Creator's own tag; the reading here is the one the first half and the element's name
///   ("Element Number used to identify the Data Element within the reserved block") give, the one
///   a [`PrivateDictionary`] is keyed by (PS3.5 §7.8.1): the offset, whatever block a data set
///   assigns the creator. A number above `FF` is no offset and so a problem.
/// - Private Data Element Value Representation (0008,030A) is a VR of the standard, the entry's
///   [`vrs`](PrivateEntry::vrs). A definition of VR UN gives neither VRs nor VM: the value of an
///   element whose VR is unknown cannot be counted.
/// - Private Data Element Value Multiplicity (0008,0309) is read as §C.12.1.1.7.1 says: one value
///   `n`, exactly `n` values; two or three, the minimum, the maximum (`0` for no bound) and the
///   stride, the step between the allowed counts, `1` when left out. A [`Vm`] expresses the
///   counts `min, min + stride, …` exactly when there is no bound and `min` is a multiple of the
///   stride (`3,0,3` is `3-3n`); otherwise the stride is dropped, and the entry's VM is the range
///   from `min` to the maximum, or with no bound, which accepts every count the definition does
///   and some more: a value is never reported against a VM stricter than the definition's.
/// - Private Data Element Keyword (0008,030D) is the entry's [`keyword`](PrivateEntry::keyword),
///   Private Data Element Name (0008,030C) its [`name`](PrivateEntry::name), decoded under the
///   Specific Character Set in effect for the item (or, where that fails, read as UTF-8, what is
///   not UTF-8 replaced by U+FFFD).
/// - Private Data Element Number of Items (0008,030B) of a definition of VR SQ is the entry's
///   [`item_count`](Self::item_count), read as §C.12.1.1.7.2 says: one value `n`, exactly `n`
///   items (`0` among them: a sequence that is always empty); two, the minimum and the maximum,
///   `0` for no bound. It is not part of a [`PrivateEntry`]; what is wrong with it leaves the
///   definition's VR and VM in use, without a number of items (see below).
/// - Private Data Element Description (0008,030E), Encoding (0008,030F) and Retrieve URI
///   (0040,E010) are not read.
///
/// The creator is matched as a Private Creator value is read for a lookup: the bytes of its value
/// with the trailing spaces of its padding removed, as UTF-8 text, case included.
///
/// # What is skipped
///
/// A definition is skipped, silently, when one of the attributes the entry needs is absent,
/// empty, or not readable as the VR and VM of its dictionary entry: US for (0008,0301) and
/// (0008,0308), UL for (0008,0309), CS for (0008,030A), LO for (0008,0302), UC for (0008,030C)
/// and (0008,030D), each with one value (a character string with a backslash has several), and
/// (0008,0309) with at least one. All of them are Type 1, so the presence and VR/VM checks of a
/// validator report those. A Private Creator Reference that is not UTF-8 text is skipped too.
///
/// A definition the standard does not allow is skipped and recorded as a
/// [`PrivateDefinitionProblem`] ([`problems`](Self::problems)): a Private Group Reference that is
/// not a group of private data elements (an even group, or 0001, 0003, 0005, 0007 or FFFF, PS3.5
/// §7.8.1; the definitions of the item are all skipped then), an element number above `FF`, an
/// unknown VR, a value multiplicity of no form §C.12.1.1.7.1 gives, and a second definition of
/// the same creator, group and offset that differs from the first in its VR, VM or keyword: all
/// definitions of that element are skipped then, there being no telling which is right.
/// Definitions that differ in their name alone are one, the first: §C.12.1.1.7 makes the element
/// number and the keyword the pair that identifies an element.
///
/// The Private Data Element Number of Items (0008,030B) is a problem too, but one that leaves the
/// definition in use, with no number of items: absent or empty in a definition of VR SQ, of which
/// Table C.12-1 requires it ("Required if the Value of Private Data Element Value Representation
/// (0008,030A) is SQ", Type 1C); of more than two values, or a maximum other than 0 below the
/// minimum (§C.12.1.1.7.2); present in a definition of another VR, where PS3.5 §7.4.4 says a
/// Type 1C data element "shall not be included" when its condition is not met, a definition of
/// VR UN among them (the condition read as it is written: the VR is UN, not SQ). A value that is
/// not readable as UL is no number of items, silently. Two definitions of the same element that
/// both state a number of items and differ in it conflict as above, the problem naming the
/// definition the number of items held came from; one that states none takes the number of items
/// of another that does.
///
/// Only the top-level (0008,0300) is read, where the SOP Common Module puts it. What it holds is
/// bounded by the input: one entry, and two problems, per item at most (one of its Private Data
/// Element Number of Items, one of anything else), each holding the values of its own item; a
/// creator is held once per item of (0008,0300), not per definition.
///
/// # Examples
/// ```
/// use dcmkit::core::{Tag, Vr};
/// use dcmkit::dictionary::{PrivateDictionary, Vm, tags};
/// use dcmkit::object::{Dataset, InBandPrivateDictionary};
///
/// // (0009,xx01) of "ACME 1.0": US, VM 1-n.
/// let mut definition = Dataset::new();
/// definition.set_u16s(tags::PRIVATE_DATA_ELEMENT, &[0x01])?;
/// definition.set_u32s(tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY, &[1, 0])?;
/// definition.set_str(tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION, "US")?;
/// definition.set_str(tags::PRIVATE_DATA_ELEMENT_KEYWORD, "AcmeCount")?;
/// definition.set_str(tags::PRIVATE_DATA_ELEMENT_NAME, "Acme Count")?;
///
/// let mut block = Dataset::new();
/// block.set_u16s(tags::PRIVATE_GROUP_REFERENCE, &[0x0009])?;
/// block.set_str(tags::PRIVATE_CREATOR_REFERENCE, "ACME 1.0")?;
/// block.set_sequence(tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, vec![definition])?;
///
/// let mut dataset = Dataset::new();
/// dataset.set_sequence(tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, vec![block])?;
///
/// let dictionary = InBandPrivateDictionary::from_dataset(&dataset);
/// assert!(dictionary.problems().is_empty());
/// let count = dictionary.get_tag("ACME 1.0", Tag::new(0x0009, 0x1001)).expect("defined");
/// assert_eq!(count.keyword, "AcmeCount");
/// assert_eq!(count.name, "Acme Count");
/// assert_eq!(count.vrs, [Vr::Us]);
/// assert_eq!(count.vm, Some(Vm::unbounded(1, 1)));
/// assert_eq!(dictionary.item_count("ACME 1.0", Tag::new(0x0009, 0x1001)), None, "no sequence");
/// # Ok::<(), dcmkit::object::SetError>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct InBandPrivateDictionary {
    /// The usable definitions, by creator, then by group and offset.
    creators: HashMap<Box<str>, HashMap<(u16, u8), Definition>>,
    /// The definitions skipped as the standard does not allow them, in the order of the items.
    problems: Vec<PrivateDefinitionProblem>,
}

/// One definition as held.
#[derive(Debug, Clone)]
struct Definition {
    keyword: Box<str>,
    name: Box<str>,
    /// The VR, `None` for UN.
    vr: Option<Vr>,
    /// The value multiplicity as an entry gives it.
    vm: Option<Vm>,
    /// The value multiplicity as the definition states it, `(min, max, stride)` with `max` 0 for
    /// no bound: what two definitions are compared by.
    stated: (u32, u32, u32),
    /// The number of items, of a sequence whose definition states a usable one.
    items: Option<ItemCount>,
    /// Where the first definition of this element is: the items of (0008,0300) and (0008,0310).
    at: (usize, usize),
    /// Where the definition `items` came from, which may be a later one than `at`: the items of
    /// (0008,0300) and (0008,0310).
    items_at: (usize, usize),
    /// Whether another definition of the element differs: none of them is used then.
    conflicting: bool,
}

impl Definition {
    /// Whether `self` and `other` define the element alike: the same keyword, VR and VM, and,
    /// where both state one, the same number of items. The name does not count (PS3.3
    /// §C.12.1.1.7: the element number and the keyword are the pair that identifies an element).
    fn same(&self, other: &Self) -> bool {
        self.same_but_items(other) && self.same_items(other)
    }

    /// Whether `self` and `other` have the same keyword, VR and VM.
    fn same_but_items(&self, other: &Self) -> bool {
        self.keyword == other.keyword && self.vr == other.vr && self.stated == other.stated
    }

    /// Whether `self` and `other` state the same number of items, or one of them states none.
    fn same_items(&self, other: &Self) -> bool {
        match (self.items, other.items) {
            (Some(one), Some(other)) => one == other,
            _ => true,
        }
    }
}

/// The number of items a private sequence allows, as the Private Data Element Number of Items
/// (0008,030B) of its definition states it (PS3.3 §C.12.1.1.7.2): exactly one number, or a
/// minimum and a maximum, open-ended or not.
///
/// # Examples
/// ```
/// use dcmkit::object::ItemCount;
///
/// // (0008,030B) of 1\0: one item or more.
/// let count = ItemCount { min: 1, max: None };
/// assert!(!count.contains(0));
/// assert!(count.contains(7));
/// assert_eq!(count.to_string(), "1-n");
/// assert_eq!(ItemCount::exact(2).to_string(), "2");
/// assert_eq!(ItemCount { min: 1, max: Some(3) }.to_string(), "1-3");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the attribute states a minimum and a maximum, or one number for both (PS3.3 §C.12.1.1.7.2)"
)]
pub struct ItemCount {
    /// The fewest items allowed.
    pub min: u32,
    /// The most items allowed, `None` for no bound (a maximum of 0 in (0008,030B)). Not below
    /// [`min`](Self::min) in a count read from a definition; one built with a maximum below the
    /// minimum [contains](Self::contains) no count.
    pub max: Option<u32>,
}

impl ItemCount {
    /// Exactly `count` items.
    #[must_use]
    pub const fn exact(count: u32) -> Self {
        Self {
            min: count,
            max: Some(count),
        }
    }

    /// Whether `count` items are allowed: from [`min`](Self::min) to [`max`](Self::max). None
    /// are when the maximum is below the minimum.
    #[must_use]
    pub fn contains(self, count: usize) -> bool {
        // Compared as u64, which holds every u32 and, on the platforms Rust supports, usize.
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        count >= u64::from(self.min) && self.max.is_none_or(|max| count <= u64::from(max))
    }
}

impl std::fmt::Display for ItemCount {
    /// The count as PS3.6 writes a value multiplicity: `2`, `1-3`, `1-n`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.max {
            Some(max) if max == self.min => write!(f, "{max}"),
            Some(max) => write!(f, "{}-{max}", self.min),
            None => write!(f, "{}-n", self.min),
        }
    }
}

/// A definition of the Private Data Element Characteristics Sequence (0008,0300) that an
/// [`InBandPrivateDictionary`] does not use, the standard not allowing it (PS3.3 §C.12.1.1.7),
/// or whose number of items it does not use ([`PrivateDefinitionError::drops_definition`]).
///
/// It is located by the item of (0008,0300) and, for a problem of one definition, the item of
/// its Private Data Element Definition Sequence (0008,0310) it is in, and the
/// [attribute](Self::tag) that has the problem.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrivateDefinitionProblem {
    /// The index, from zero, of the item of (0008,0300).
    pub characteristics_item: usize,
    /// The index, from zero, of the item of its (0008,0310), or `None` for a problem of the
    /// (0008,0300) item as a whole: its Private Group Reference (0008,0301).
    pub definition_item: Option<usize>,
    /// What is wrong.
    pub error: PrivateDefinitionError,
}

impl PrivateDefinitionProblem {
    /// The attribute that has the problem, in the item the problem is located in: Private Group
    /// Reference (0008,0301), Private Data Element (0008,0308), Private Data Element Value
    /// Multiplicity (0008,0309), Private Data Element Value Representation (0008,030A) or
    /// Private Data Element Number of Items (0008,030B).
    #[must_use]
    pub const fn tag(&self) -> Tag {
        self.error.tag()
    }

    /// The path of the [attribute](Self::tag) from the top level, which
    /// [`Dataset::get_path`](crate::object::Dataset::get_path) looks up.
    #[must_use]
    pub fn path(&self) -> TagPath {
        let mut path = TagPath::new(vec![PathStep::item(
            tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
            self.characteristics_item,
        )]);
        if let Some(index) = self.definition_item {
            path.push(PathStep::item(
                tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE,
                index,
            ));
        }
        path.push(PathStep::element(self.tag()));
        path
    }
}

/// What is wrong with a [`PrivateDefinitionProblem`]'s definition (PS3.3 §C.12.1.1.7).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PrivateDefinitionError {
    /// The Private Group Reference (0008,0301) is no group of private data elements: an even
    /// group, or 0001, 0003, 0005, 0007 or FFFF (PS3.5 §7.8.1). The item's definitions are all
    /// skipped.
    #[error(
        "Private Group Reference (0008,0301) {group:04X} is no group of private data elements \
         (PS3.5 §7.8.1)"
    )]
    NotPrivateGroup {
        /// The group the item names.
        group: u16,
    },
    /// The Private Data Element (0008,0308) is above `FF`: no offset within a block.
    #[error(
        "Private Data Element (0008,0308) {element:04X} is no element number within a block, \
         00 to FF"
    )]
    ElementNumberTooLarge {
        /// The number the definition gives.
        element: u16,
    },
    /// The Private Data Element Value Representation (0008,030A) is no VR of the standard.
    #[error("Private Data Element Value Representation (0008,030A) {code:?} is no VR")]
    UnknownVr {
        /// The value, its padding removed.
        code: String,
    },
    /// The Private Data Element Value Multiplicity (0008,0309) has more than three values.
    #[error(
        "Private Data Element Value Multiplicity (0008,0309) has {count} values, not one to \
         three (PS3.3 §C.12.1.1.7.1)"
    )]
    VmValueCount {
        /// The number of values.
        count: usize,
    },
    /// The Private Data Element Value Multiplicity (0008,0309) is the single value 0: no fixed
    /// multiplicity.
    #[error(
        "Private Data Element Value Multiplicity (0008,0309) is 0, no fixed multiplicity \
         (PS3.3 §C.12.1.1.7.1)"
    )]
    ZeroVm,
    /// The stride, the third value of Private Data Element Value Multiplicity (0008,0309), is 0,
    /// which PS3.3 §C.12.1.1.7.1 does not permit.
    #[error(
        "the stride of Private Data Element Value Multiplicity (0008,0309) is 0, which is not \
         permitted (PS3.3 §C.12.1.1.7.1)"
    )]
    ZeroStride,
    /// The maximum of Private Data Element Value Multiplicity (0008,0309), not 0, is below its
    /// minimum.
    #[error(
        "Private Data Element Value Multiplicity (0008,0309) has a maximum {max} below its \
         minimum {min}"
    )]
    MaxBelowMin {
        /// The minimum, the first value.
        min: u32,
        /// The maximum, the second value.
        max: u32,
    },
    /// The Private Data Element Value Multiplicity (0008,0309) of a sequence is not 1, as PS3.3
    /// §C.12.1.1.7.1 requires of VR SQ.
    #[error(
        "Private Data Element Value Multiplicity (0008,0309) of a sequence is not 1 (PS3.3 \
         §C.12.1.1.7.1)"
    )]
    SequenceVmNotOne,
    /// Another definition of the same creator, group and offset, earlier in the sequence,
    /// differs from this one in its VR, VM, keyword or, where both state one, number of items:
    /// neither is used. The creator is the Private Creator Reference (0008,0302) of the item of
    /// (0008,0300) the problem is in.
    #[error(
        "element {offset:02X} in group {group:04X} of the block's Private Creator Reference \
         (0008,0302) is defined with another VR, VM, number of items or keyword in \
         (0008,0300)[{}].(0008,0310)[{}]",
        earlier.0,
        earlier.1
    )]
    Conflicting {
        /// The Private Group Reference (0008,0301).
        group: u16,
        /// The Private Data Element (0008,0308), the offset.
        offset: u8,
        /// Where the first definition of the element is: the index of its item of (0008,0300)
        /// and that of its item of (0008,0310).
        earlier: (usize, usize),
    },
    /// A definition of VR SQ has no Private Data Element Number of Items (0008,030B), or one
    /// with no value: Table C.12-1 of PS3.3 requires it, Type 1C, "if the Value of Private Data
    /// Element Value Representation (0008,030A) is SQ". The definition is used, with no number
    /// of items.
    #[error(
        "Private Data Element Number of Items (0008,030B) is absent or empty, which PS3.3 \
         Table C.12-1 requires of a sequence"
    )]
    MissingItemCount,
    /// The Private Data Element Number of Items (0008,030B) has more than two values (PS3.3
    /// §C.12.1.1.7.2). The definition is used, with no number of items.
    #[error(
        "Private Data Element Number of Items (0008,030B) has {count} values, not one or two \
         (PS3.3 §C.12.1.1.7.2)"
    )]
    ItemCountValueCount {
        /// The number of values.
        count: usize,
    },
    /// The maximum of Private Data Element Number of Items (0008,030B), not 0, is below its
    /// minimum (PS3.3 §C.12.1.1.7.2). The definition is used, with no number of items.
    #[error(
        "Private Data Element Number of Items (0008,030B) has a maximum {max} below its \
         minimum {min}"
    )]
    ItemCountMaxBelowMin {
        /// The minimum, the first value.
        min: u32,
        /// The maximum, the second value.
        max: u32,
    },
    /// A definition of a VR other than SQ has a Private Data Element Number of Items
    /// (0008,030B): a Type 1C attribute whose condition, a Value Representation of SQ, is not met
    /// "shall not be included" (PS3.5 §7.4.4; PS3.3 Table C.12-1). A definition of VR UN is one
    /// of these, the condition read as it is written. The definition is used, the number of items
    /// ignored.
    #[error(
        "Private Data Element Number of Items (0008,030B) is present in a definition of VR {vr}, \
         not SQ (PS3.5 §7.4.4)"
    )]
    ItemCountNotSequence {
        /// The definition's Private Data Element Value Representation (0008,030A).
        vr: Vr,
    },
}

impl PrivateDefinitionError {
    /// Whether the definition is not used at all: `true` but for the problems of its Private
    /// Data Element Number of Items (0008,030B), which leave its VR and VM in use, without a
    /// number of items.
    #[must_use]
    pub const fn drops_definition(&self) -> bool {
        !matches!(
            self,
            Self::MissingItemCount
                | Self::ItemCountValueCount { .. }
                | Self::ItemCountMaxBelowMin { .. }
                | Self::ItemCountNotSequence { .. }
        )
    }

    /// The attribute that has the error.
    #[must_use]
    pub const fn tag(&self) -> Tag {
        match self {
            Self::MissingItemCount
            | Self::ItemCountValueCount { .. }
            | Self::ItemCountMaxBelowMin { .. }
            | Self::ItemCountNotSequence { .. } => tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS,
            Self::NotPrivateGroup { .. } => tags::PRIVATE_GROUP_REFERENCE,
            Self::ElementNumberTooLarge { .. } | Self::Conflicting { .. } => {
                tags::PRIVATE_DATA_ELEMENT
            }
            Self::UnknownVr { .. } => tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION,
            Self::VmValueCount { .. }
            | Self::ZeroVm
            | Self::ZeroStride
            | Self::MaxBelowMin { .. }
            | Self::SequenceVmNotOne => tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY,
        }
    }
}

/// The value of the US element `tag` of `item`, if it is one with one value.
fn single_u16(item: &Dataset<'_>, tag: Tag) -> Option<u16> {
    let element = item.get(tag).filter(|element| element.vr == Vr::Us)?;
    match element.as_u16s().ok()?.as_ref() {
        &[value] => Some(value),
        _ => None,
    }
}

/// The text of the character-string element `tag` of `item`, padding removed, if it has one
/// value that is not empty (no backslash, which would delimit several): decoded under the item's
/// character set, or failing that as UTF-8 with replacement characters.
fn text(item: &Dataset<'_>, tag: Tag, vr: Vr) -> Option<String> {
    let element: &DataElement<'_> = item.get(tag).filter(|element| element.vr == vr)?;
    let bytes = element.value_bytes()?;
    let bytes = trim_padding(vr, bytes)?;
    if bytes.is_empty() {
        return None;
    }
    let text = element.text_in(item.character_set()).map_or_else(
        |_| String::from_utf8_lossy(bytes).into_owned(),
        std::borrow::Cow::into_owned,
    );
    (!text.contains('\\')).then_some(text)
}

/// The Private Creator Reference (0008,0302) of `item`: its bytes without trailing spaces, as
/// UTF-8 text with one value that is not empty.
fn creator<'i>(item: &'i Dataset<'_>) -> Option<&'i str> {
    let element = item
        .get(tags::PRIVATE_CREATOR_REFERENCE)
        .filter(|element| element.vr == Vr::Lo)?;
    let bytes = element.value_bytes()?;
    let bytes = trim_padding(Vr::Lo, bytes).unwrap_or(bytes);
    let creator = std::str::from_utf8(bytes).ok()?;
    (!creator.is_empty() && !creator.contains('\\')).then_some(creator)
}

/// Whether `group` holds private data elements: odd, and none of 0001, 0003, 0005, 0007 and
/// FFFF (PS3.5 §7.1, PS3.5 §7.8.1; [`Tag::is_private`]).
const fn is_private_group(group: u16) -> bool {
    Tag::new(group, 0x0000).is_private()
}

/// The value multiplicity the values of a Private Data Element Value Multiplicity (0008,0309)
/// state, as `(min, max, stride)` with `max` 0 for no bound, and the [`Vm`] that accepts every
/// count it allows (PS3.3 §C.12.1.1.7.1).
///
/// # Errors
/// What makes the values no multiplicity: more than three values, a single 0, a stride of 0, a
/// maximum other than 0 below the minimum. `values` is not empty.
fn multiplicity(values: &[u32]) -> Result<((u32, u32, u32), Vm), PrivateDefinitionError> {
    let (min, max, stride) = match *values {
        [0] => return Err(PrivateDefinitionError::ZeroVm),
        [n] => return Ok(((n, n, 1), Vm::fixed(n))),
        [min, max] => (min, max, 1),
        [min, max, stride] => (min, max, stride),
        _ => {
            return Err(PrivateDefinitionError::VmValueCount {
                count: values.len(),
            });
        }
    };
    if stride == 0 {
        return Err(PrivateDefinitionError::ZeroStride);
    }
    if max == 0 {
        // No upper bound: `min, min + stride, …`, which `min-kn` is when `min` is a multiple of
        // the stride; otherwise every count from `min` on, a looser VM.
        let step = if min.is_multiple_of(stride) {
            stride
        } else {
            1
        };
        return Ok(((min, 0, stride), Vm::unbounded(min, step)));
    }
    if max < min {
        return Err(PrivateDefinitionError::MaxBelowMin { min, max });
    }
    if max == min {
        // One count allowed: the stride does not matter.
        return Ok(((min, max, 1), Vm::fixed(min)));
    }
    // A bounded range in steps of a stride has no `Vm`: the range alone, a looser VM.
    Ok(((min, max, stride), Vm::range(min, max)))
}

/// The number of items the values of a Private Data Element Number of Items (0008,030B) state
/// (PS3.3 §C.12.1.1.7.2): one value `n`, exactly `n`; two, the minimum and the maximum, 0 for no
/// bound.
///
/// # Errors
/// What makes the values no number of items: more than two values, a maximum other than 0 below
/// the minimum. `values` is not empty.
fn item_count(values: &[u32]) -> Result<ItemCount, PrivateDefinitionError> {
    match *values {
        [count] => Ok(ItemCount::exact(count)),
        [min, 0] => Ok(ItemCount { min, max: None }),
        [min, max] if max < min => Err(PrivateDefinitionError::ItemCountMaxBelowMin { min, max }),
        [min, max] => Ok(ItemCount {
            min,
            max: Some(max),
        }),
        _ => Err(PrivateDefinitionError::ItemCountValueCount {
            count: values.len(),
        }),
    }
}

/// The number of items the Private Data Element Number of Items (0008,030B) of `item`, a
/// definition of VR `vr`, gives, and what is wrong with it: required for SQ (PS3.3 Table C.12-1,
/// Type 1C), not to be included otherwise (PS3.5 §7.4.4). A value that is not one of UL is no
/// number of items, and no problem here: the VR/VM checks report it. Nor is one absent from an item
/// read in part that may hold it unread ([`Dataset::unread_from`]).
fn items_of(item: &Dataset<'_>, vr: Vr) -> (Option<ItemCount>, Option<PrivateDefinitionError>) {
    let element = item.get(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS);
    if vr != Vr::Sq {
        let problem = element.map(|_| PrivateDefinitionError::ItemCountNotSequence { vr });
        return (None, problem);
    }
    let unread = item
        .unread_from()
        .is_some_and(|from| tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS >= from);
    if element.is_none() && unread {
        return (None, None);
    }
    let Some(element) = element.filter(|element| element.value_len() > 0) else {
        return (None, Some(PrivateDefinitionError::MissingItemCount));
    };
    if element.vr != Vr::Ul {
        return (None, None);
    }
    let Ok(values) = element.as_u32s() else {
        return (None, None);
    };
    if values.is_empty() {
        return (None, Some(PrivateDefinitionError::MissingItemCount));
    }
    match item_count(&values) {
        Ok(count) => (Some(count), None),
        Err(error) => (None, Some(error)),
    }
}

/// What reading one definition gave.
enum Read {
    /// A usable definition of the offset, and what is wrong with its number of items, which
    /// leaves it in use.
    Defined(u8, Definition, Option<PrivateDefinitionError>),
    /// A definition the standard does not allow.
    Problem(PrivateDefinitionError),
    /// An attribute is absent, empty or unreadable.
    Skipped,
}

/// Reads the definition `item`, item `at.1` of the (0008,0310) of item `at.0` of (0008,0300).
fn definition(item: &Dataset<'_>, at: (usize, usize)) -> Read {
    let Some(element) = single_u16(item, tags::PRIVATE_DATA_ELEMENT) else {
        return Read::Skipped;
    };
    let Ok(offset) = u8::try_from(element) else {
        return Read::Problem(PrivateDefinitionError::ElementNumberTooLarge { element });
    };
    let Some(code) = item
        .get(tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION)
        .filter(|element| element.vr == Vr::Cs)
        .and_then(DataElement::value_bytes)
    else {
        return Read::Skipped;
    };
    // CS: leading and trailing spaces are not significant (PS3.5 Table 6.2-1).
    let code = code.trim_ascii();
    // Empty, or several values (a backslash delimits them; the VR/VM checks report a VM other
    // than 1): no VR to read.
    if code.is_empty() || code.contains(&b'\\') {
        return Read::Skipped;
    }
    let vr = match code {
        &[first, second] => Vr::from_code([first, second]),
        _ => None,
    };
    let Some(vr) = vr else {
        return Read::Problem(PrivateDefinitionError::UnknownVr {
            code: String::from_utf8_lossy(code).into_owned(),
        });
    };
    let values = item
        .get(tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY)
        .filter(|element| element.vr == Vr::Ul)
        .and_then(|element| element.as_u32s().ok());
    let Some(values) = values.filter(|values| !values.is_empty()) else {
        return Read::Skipped;
    };
    let (stated, vm) = match multiplicity(&values) {
        Ok(found) => found,
        Err(error) => return Read::Problem(error),
    };
    // PS3.3 §C.12.1.1.7.1: "For a Private Data Element Value Representation (0008,030A) of SQ,
    // the multiplicity shall be 1".
    if vr == Vr::Sq && vm != Vm::fixed(1) {
        return Read::Problem(PrivateDefinitionError::SequenceVmNotOne);
    }
    let Some(keyword) = text(item, tags::PRIVATE_DATA_ELEMENT_KEYWORD, Vr::Uc) else {
        return Read::Skipped;
    };
    let Some(name) = text(item, tags::PRIVATE_DATA_ELEMENT_NAME, Vr::Uc) else {
        return Read::Skipped;
    };
    let (items, items_problem) = items_of(item, vr);
    // UN: the VR is not known, and a value of unknown VR cannot be counted.
    let (vr, vm) = if vr == Vr::Un {
        (None, None)
    } else {
        (Some(vr), Some(vm))
    };
    Read::Defined(
        offset,
        Definition {
            keyword: keyword.into(),
            name: name.into(),
            vr,
            vm,
            stated,
            items,
            at,
            items_at: at,
            conflicting: false,
        },
        items_problem,
    )
}

impl InBandPrivateDictionary {
    /// The dictionary that the Private Data Element Characteristics Sequence (0008,0300) of
    /// `dataset`'s top level gives; empty, with no problems, when there is none.
    #[must_use]
    pub fn from_dataset(dataset: &Dataset<'_>) -> Self {
        let mut dictionary = Self::default();
        let Some(blocks) = dataset
            .get(tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE)
            .and_then(DataElement::items)
        else {
            return dictionary;
        };
        for (block_index, block) in blocks.iter().enumerate() {
            dictionary.block(block, block_index);
        }
        // A definition that another contradicts is not used.
        for definitions in dictionary.creators.values_mut() {
            definitions.retain(|_, definition| !definition.conflicting);
        }
        dictionary
            .creators
            .retain(|_, definitions| !definitions.is_empty());
        dictionary
    }

    /// Reads the item `block`, item `block_index` of (0008,0300).
    fn block(&mut self, block: &Dataset<'_>, block_index: usize) {
        let Some(group) = single_u16(block, tags::PRIVATE_GROUP_REFERENCE) else {
            return;
        };
        if !is_private_group(group) {
            self.problems.push(PrivateDefinitionProblem {
                characteristics_item: block_index,
                definition_item: None,
                error: PrivateDefinitionError::NotPrivateGroup { group },
            });
            return;
        }
        let Some(creator) = creator(block) else {
            return;
        };
        let Some(items) = block
            .get(tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE)
            .and_then(DataElement::items)
        else {
            return;
        };
        // The creator is copied once per item of (0008,0300), when it is new, not per
        // definition: what the dictionary holds stays within the size of the input.
        if !self.creators.contains_key(creator) {
            self.creators.insert(creator.into(), HashMap::new());
        }
        let Some(definitions) = self.creators.get_mut(creator) else {
            return;
        };
        for (item_index, item) in items.iter().enumerate() {
            let at = (block_index, item_index);
            let problem = |error| PrivateDefinitionProblem {
                characteristics_item: block_index,
                definition_item: Some(item_index),
                error,
            };
            let (offset, new) = match definition(item, at) {
                Read::Defined(offset, new, items_problem) => {
                    if let Some(error) = items_problem {
                        self.problems.push(problem(error));
                    }
                    (offset, new)
                }
                Read::Problem(error) => {
                    self.problems.push(problem(error));
                    continue;
                }
                Read::Skipped => continue,
            };
            match definitions.entry((group, offset)) {
                Entry::Vacant(vacant) => {
                    vacant.insert(new);
                }
                Entry::Occupied(mut occupied) => {
                    let first = occupied.get_mut();
                    if first.same(&new) {
                        // A number of items the first does not state, another may.
                        if first.items.is_none() && new.items.is_some() {
                            first.items = new.items;
                            first.items_at = new.at;
                        }
                    } else {
                        first.conflicting = true;
                        // Of a number of items alone: the definition it came from.
                        let earlier = if first.same_but_items(&new) {
                            first.items_at
                        } else {
                            first.at
                        };
                        self.problems
                            .push(problem(PrivateDefinitionError::Conflicting {
                                group,
                                offset,
                                earlier,
                            }));
                    }
                }
            }
        }
    }

    /// The definitions skipped as the standard does not allow them, in the order of their items.
    #[must_use]
    pub fn problems(&self) -> &[PrivateDefinitionProblem] {
        &self.problems
    }

    /// The number of items the private sequence `tag`, as reserved by `creator`, allows: the
    /// Private Data Element Number of Items (0008,030B) of its definition (PS3.3
    /// §C.12.1.1.7.2). `None` if `tag` is not a private data element in a reservable block (see
    /// [`Tag::private_creator`]), the dictionary does not know it, or its definition states no
    /// usable number of items (of a VR other than SQ, or one of the
    /// [`problems`](Self::problems)). Looked up as [`get_tag`](PrivateDictionary::get_tag) does.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Tag;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{Dataset, InBandPrivateDictionary, ItemCount};
    ///
    /// // (0009,xx02) of "ACME 1.0": a sequence of one to three items.
    /// let mut definition = Dataset::new();
    /// definition.set_u16s(tags::PRIVATE_DATA_ELEMENT, &[0x02])?;
    /// definition.set_u32s(tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY, &[1])?;
    /// definition.set_str(tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION, "SQ")?;
    /// definition.set_u32s(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, &[1, 3])?;
    /// definition.set_str(tags::PRIVATE_DATA_ELEMENT_KEYWORD, "AcmeSteps")?;
    /// definition.set_str(tags::PRIVATE_DATA_ELEMENT_NAME, "Acme Steps")?;
    ///
    /// let mut block = Dataset::new();
    /// block.set_u16s(tags::PRIVATE_GROUP_REFERENCE, &[0x0009])?;
    /// block.set_str(tags::PRIVATE_CREATOR_REFERENCE, "ACME 1.0")?;
    /// block.set_sequence(tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, vec![definition])?;
    ///
    /// let mut dataset = Dataset::new();
    /// dataset.set_sequence(tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, vec![block])?;
    ///
    /// let dictionary = InBandPrivateDictionary::from_dataset(&dataset);
    /// let steps = dictionary.item_count("ACME 1.0", Tag::new(0x0009, 0x1002));
    /// assert_eq!(steps, Some(ItemCount { min: 1, max: Some(3) }));
    /// assert!(steps.is_some_and(|steps| steps.contains(2) && !steps.contains(4)));
    /// // Any block the creator is given, but no other creator, group or offset.
    /// assert!(dictionary.item_count("ACME 1.0", Tag::new(0x0009, 0x4202)).is_some());
    /// assert!(dictionary.item_count("OTHER", Tag::new(0x0009, 0x1002)).is_none());
    /// assert!(dictionary.item_count("ACME 1.0", Tag::new(0x0009, 0x1003)).is_none());
    /// assert!(dictionary.item_count("ACME 1.0", Tag::new(0x0009, 0x0010)).is_none());
    /// # Ok::<(), dcmkit::object::SetError>(())
    /// ```
    #[must_use]
    pub fn item_count(&self, creator: &str, tag: Tag) -> Option<ItemCount> {
        let offset = tag.private_element_offset()?;
        self.creators.get(creator)?.get(&(tag.group, offset))?.items
    }

    /// The number of private data elements defined, each creator, group and offset once.
    #[must_use]
    pub fn len(&self) -> usize {
        self.creators.values().map(HashMap::len).sum()
    }

    /// Whether no private data element is defined.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.creators.is_empty()
    }
}

impl PrivateDictionary for InBandPrivateDictionary {
    fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
        let definition = self.creators.get(creator)?.get(&(group, offset))?;
        Some(PrivateEntry {
            keyword: &definition.keyword,
            name: &definition.name,
            vrs: definition.vr.as_slice(),
            vm: definition.vm,
        })
    }
}

#[cfg(test)]
mod tests;
