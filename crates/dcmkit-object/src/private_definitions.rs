//! The private dictionary a data set carries for itself: the Private Data Element
//! Characteristics Sequence (0008,0300) of the SOP Common Module (PS3.3 §C.12.1, Table C.12-1;
//! §C.12.1.1.7).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{PrivateDictionary, PrivateEntry, Vm, tags};

use crate::{DataElement, Dataset, trim_padding};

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
/// - Private Data Element Number of Items (0008,030B), Description (0008,030E), Encoding
///   (0008,030F) and Retrieve URI (0040,E010) are not read.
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
/// Only the top-level (0008,0300) is read, where the SOP Common Module puts it. What it holds is
/// bounded by the input: one entry, and one problem, per item at most, each holding the values of
/// its own item; a creator is held once per item of (0008,0300), not per definition.
///
/// # Examples
/// ```
/// use dcmkit_core::{Tag, Vr};
/// use dcmkit_dictionary::{PrivateDictionary, Vm, tags};
/// use dcmkit_object::{Dataset, InBandPrivateDictionary};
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
/// # Ok::<(), dcmkit_object::SetError>(())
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
    /// Where the first definition of this element is: the items of (0008,0300) and (0008,0310).
    at: (usize, usize),
    /// Whether another definition of the element differs: none of them is used then.
    conflicting: bool,
}

impl Definition {
    /// Whether `self` and `other` define the element alike: the same keyword, VR and VM. The
    /// name does not count (PS3.3 §C.12.1.1.7: the element number and the keyword are the pair
    /// that identifies an element).
    fn same(&self, other: &Self) -> bool {
        self.keyword == other.keyword && self.vr == other.vr && self.stated == other.stated
    }
}

/// A definition of the Private Data Element Characteristics Sequence (0008,0300) that an
/// [`InBandPrivateDictionary`] does not use, the standard not allowing it (PS3.3 §C.12.1.1.7).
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
    /// Multiplicity (0008,0309) or Private Data Element Value Representation (0008,030A).
    #[must_use]
    pub const fn tag(&self) -> Tag {
        self.error.tag()
    }

    /// The path of the [attribute](Self::tag) from the top level, as
    /// [`Dataset::get_path`] takes it: the `(sequence, item)` steps and the tag.
    #[must_use]
    pub fn path(&self) -> (Vec<(Tag, usize)>, Tag) {
        let mut items = vec![(
            tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
            self.characteristics_item,
        )];
        if let Some(index) = self.definition_item {
            items.push((tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, index));
        }
        (items, self.tag())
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
    /// differs from this one in its VR, VM or keyword: neither is used. The creator is the
    /// Private Creator Reference (0008,0302) of the item of (0008,0300) the problem is in.
    #[error(
        "element {offset:02X} in group {group:04X} of the block's Private Creator Reference \
         (0008,0302) is defined with another VR, VM or keyword in \
         (0008,0300)[{}]/(0008,0310)[{}]",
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
}

impl PrivateDefinitionError {
    /// The attribute that has the error.
    #[must_use]
    pub const fn tag(&self) -> Tag {
        match self {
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
/// FFFF (PS3.5 §7.8.1).
const fn is_private_group(group: u16) -> bool {
    group % 2 == 1 && !matches!(group, 0x0001 | 0x0003 | 0x0005 | 0x0007 | 0xFFFF)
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

/// What reading one definition gave.
enum Read {
    /// A usable definition of the offset.
    Defined(u8, Definition),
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
            at,
            conflicting: false,
        },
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
                Read::Defined(offset, new) => (offset, new),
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
                    if !first.same(&new) {
                        first.conflicting = true;
                        let earlier = first.at;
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
