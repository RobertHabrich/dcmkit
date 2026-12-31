//! Value Representation and Value Multiplicity against the data dictionary (REQ-VAL-0004;
//! PS3.5 §6.2, §6.4; PS3.6 §6; PS3.7 Annex E).
//!
//! Every data element of the data set is checked, nested sequence items included, whatever the
//! IOD lists, against what the dictionary gives for its tag:
//! - a standard data element, retired and repeating-group ones included, against its entry of
//!   PS3.6 Table 6-1, 7-1, 8-1 or 9-1, and a command element that strayed into the data set
//!   against its entry of PS3.7 Table E.1-1 or E.2-1;
//! - a Group Length `(gggg,0000)` as UL, VM 1 (PS3.5 §7.2), in any group;
//! - a Private Creator `(gggg,0010-00FF)` of a private group, as LO, VM 1 (PS3.5 §7.8.1).
//!
//! Any other private data element has its value length checked by its encoded VR alone, when
//! that is one of AT, FD, FL, SL, SS, SV, UL, US, UV: a whole number of values
//! ([`Rule::LengthNotMultiple`], PS3.5 Table 6.2-1), and nothing else, as under Implicit VR it is
//! UN. A standard tag the dictionary does not know is not checked: there is nothing to check
//! it against, nor the VR and VM of a private data element, unless a [private
//! dictionary](crate::validate::ValidateOptions::with_private_dictionary) is given or the data set
//! describes its private data elements itself, in a Private Data Element Characteristics
//! Sequence (0008,0300) at its top level (PS3.3 §C.12.1.1.7), which is read as an
//! [`InBandPrivateDictionary`] unless
//! [`in_band_private_dictionary`](crate::validate::ValidateOptions::in_band_private_dictionary) is
//! off. The given dictionary wins: an element is looked up in the data set's own only where the
//! given one has no entry, and a whole entry comes from one of them. The definitions of (0008,0300)
//! the standard does not allow are reported first, as [`Rule::UnusablePrivateDefinition`], and not
//! used; so is a Private Data Element Number of Items (0008,030B) that is wrong, which leaves the
//! rest of its definition in use, but for one present in a definition of a VR other than SQ, which
//! is a Type 1C attribute present where its condition is not met: the presence rules report that,
//! as [`Rule::PresentConditionFalse`]. A dictionary entry without a VR (or without a VM) has that
//! half skipped.
//!
//! With a private dictionary, a private data element `(gggg,xxyy)` in a reservable block (PS3.5
//! §7.8.1) is looked up by the value of the Private Creator `(gggg,00xx)` of the same data set or
//! item, its padding removed, and the offset `yy`; the rules below then apply with the entry's
//! VRs and VM, never [`Rule::RetiredMismatch`]. A mismatch against an entry of the given
//! dictionary is a [`Rule::PrivateDictionaryMismatch`] (below); against one of the data set's
//! own (0008,0300), the rule a standard element's would be. An element is skipped whose Private
//! Creator is absent, has no text value, is empty or has more than one value, or which the
//! dictionary does not know. An element encoded as UN is reported as [`Rule::KnownTagAsUn`] when
//! its entry gives VRs (UN not among them) and the [transfer
//! syntax](crate::validate::ValidateOptions::transfer_syntax) is known to be explicit VR (PS3.5
//! §7.1.2), and is not reported otherwise: in implicit VR (PS3.5 §7.1.3) the parser can give a
//! private element no other VR, so UN says nothing about what the file's encoder wrote. The items
//! of a sequence encoded as UN, and every item nested in them, are Implicit VR whatever the
//! transfer syntax (PS3.5 §6.2.2: a UN value of undefined length remains in Implicit VR form), so a
//! private UN in them is not reported either. Its values are counted all the same, as those of any
//! known tag encoded as UN (below).
//!
//! The rules:
//! - [`Rule::VrMismatch`]: the encoded VR is none of the entry's VRs; any of "US or SS", "OB or
//!   OW" and the like is accepted here. Implicit VR has no encoded VR: the parser gives such an
//!   element its dictionary VR, which never breaches this;
//! - [`Rule::VrNotSelected`]: of a standard entry of several VRs, the encoded VR is not the one the
//!   standard selects by another attribute or by the encoding of the value, where it states that
//!   selection: Pixel Data (7FE0,0010) by its encapsulation (at the top level, by the transfer
//!   syntax, where it is known) and Bits Allocated (0028,0100) (PS3.5 §A.2, §A.4), Waveform Data
//!   (5400,1010) by Waveform Bits Allocated (5400,1004) and its channel limits and padding by the
//!   Waveform Data (PS3.5 §8.3), and the "US or SS" entries PS3.3 makes follow Pixel Representation
//!   (0028,0103), or for the LUT Descriptor (0028,3002) of a Presentation LUT, always US. Each
//!   attribute that selects is taken from the nearest data set or item that holds it, from the
//!   element's own outwards; where it has no valid value, nothing is selected. Checked only where
//!   the transfer syntax is known to be explicit VR, and not in the items of a sequence encoded as
//!   UN, as for the private UN above. Not for any element inside a private sequence, at any depth
//!   (standard sequences nested in its items included): there the semantics and the definition of
//!   their attribute values are implementation dependent (PS3.5 §7.8.2), so nothing selects a
//!   VR; [`Rule::VrMismatch`] still applies, the VRs being those PS3.6 defines;
//! - [`Rule::PixelDataNotEncapsulated`]: at the top level of a data set known to be in an
//!   encapsulated transfer syntax, Pixel Data (7FE0,0010) that is not in Encapsulated Format (PS3.5
//!   §A.4), or Float or Double Float Pixel Data. Of the form, not of the VR: it is reported beside a
//!   [`Rule::VrNotSelected`] for the same element if both hold, the faults being two;
//! - [`Rule::KnownTagAsUn`]: a known tag encoded as UN, which PS3.5 §6.2.2 allows. Not for a
//!   Private Creator or an element of group 0002, which §6.2.2 forbids UN: those are
//!   [`Rule::VrMismatch`]. Its value is in Implicit VR Little Endian whatever the transfer
//!   syntax (§6.2.2), so that it is read as a value of the entry's VR, where the entry's VRs all
//!   count their values the same way (below): a binary value is checked for
//!   [`Rule::LengthNotMultiple`] by the size of one value of that VR, and the values are counted
//!   by it for [`Rule::VmMismatch`];
//! - [`Rule::LengthNotMultiple`]: the value of a binary VR of fixed-size values is not a whole
//!   number of them; its VM is not checked then;
//! - [`Rule::VmMismatch`]: the number of values is outside the entry's VM. For an element that
//!   breaches [`Rule::VrMismatch`], only where its encoded VR counts values as the entry's VR
//!   does, both splitting text at backslashes or both binary of one value size, and the counts
//!   under either agree: they are then counted by the entry's VR. Otherwise its values would be
//!   counted by a VR the VM is not for, and are not;
//! - [`Rule::ItemCountMismatch`]: a private element encoded as SQ, described by the data set's
//!   own (0008,0300) and not by the given dictionary, has a number of items outside the Private
//!   Data Element Number of Items (0008,030B) of its definition (PS3.3 §C.12.1.1.7.2); not
//!   checked for an element that breaches [`Rule::VrMismatch`];
//! - [`Rule::RetiredMismatch`], a warning, in the place of [`Rule::VrMismatch`] and
//!   [`Rule::VmMismatch`] for an entry the dictionary marks retired. PS3.6 §6 gives the VR and VM
//!   of the retired elements that were in ACR-NEMA 1.0 and 2.0 as a recommendation only; extending
//!   that to every retired entry is a policy of this validator, not the standard's. The other rules
//!   apply to retired entries as to the others;
//! - [`Rule::PrivateDictionaryMismatch`], a warning, in the place of [`Rule::VrMismatch`] and
//!   [`Rule::VmMismatch`] for an entry of the private dictionary the caller gives, and of
//!   [`Rule::LengthNotMultiple`] where the values are counted by the entry's VR, the element
//!   being encoded as UN. Such a dictionary is no part of the standard (PS3.5 §7.8.1): that its
//!   mismatches are warnings is a policy of this validator. A binary value of the encoded VR
//!   that is no whole number of values stays [`Rule::LengthNotMultiple`].
//!
//! Counting values (PS3.5 §6.4):
//! - the character-string VRs other than LT, ST, UR and UT: the values between backslashes,
//!   padding stripped, split under the Specific Character Set in effect for the data set or item
//!   (inherited into items, PS3.3 §C.12.1.1.2), so that a 05/12 inside a two-byte character of an
//!   ISO 2022 code extension or GB18030 is no delimiter. When the value cannot be decoded under
//!   it (an unsupported character set, a byte it does not define), every 05/12 counts;
//! - LT, ST, UR, UT: one value;
//! - AT, FD, FL, SL, SS, SV, UL, US, UV: the length over the size of one value;
//! - OB, OD, OF, OL, OV, OW, SQ, UN, and encapsulated Pixel Data: one value.
//!
//! A value of zero length, or of delimiters alone, has no values and is not checked: whether it
//! may be empty is the business of the presence checks (PS3.5 §7.4). A value left unread
//! (deferred) is counted from its length if its VR is binary, and not counted if it is text.

use crate::core::{Tag, Vr};
use crate::dictionary::{Entry, PrivateDictionary, Vm, tags};
use crate::object::{
    DataElement, Dataset, InBandPrivateDictionary, ItemCount, PrivateDefinitionError,
    SpecificCharacterSet, Value, split_values, trim_padding,
};

use crate::object::{PathStep, TagPath};
use crate::validate::collect::Collector;
use crate::validate::finding::{Finding, Part, Rule};
use crate::validate::unread;

/// How deep in sequence items the walk goes; as the presence checks do
/// ([`presence`](crate::validate::presence)): items nested deeper are not checked.
const MAX_DEPTH: usize = 256;

/// The bytes of an item tag (FFFE,E000) at the start of a value, in little endian (PS3.5 §7.5).
const ITEM_TAG: [u8; 4] = [0xFE, 0xFF, 0x00, 0xE0];

/// The message of a native Pixel Data value of `length` bytes in an encapsulated transfer syntax.
fn native_message(length: u64) -> String {
    format!(
        "Pixel Data (7FE0,0010) is native, a value of {length} bytes, in an encapsulated transfer \
         syntax; at the top level it shall be in Encapsulated Format (PS3.5 §A.4)"
    )
}

/// The message of a Pixel Data value of length zero in an encapsulated transfer syntax.
fn no_bytes_message() -> String {
    "Pixel Data (7FE0,0010) has no bytes, a value of length zero, in an encapsulated transfer \
     syntax; at the top level it shall be in Encapsulated Format, of undefined length (PS3.5 §A.4)"
        .to_owned()
}

/// What the dictionary or the standard says of a tag, for these checks.
struct Expected<'e> {
    /// The name to describe the element by, empty for none.
    name: &'e str,
    /// The VRs allowed, empty for no check.
    vrs: &'e [Vr],
    /// The VM, `None` for no check.
    vm: Option<Vm>,
    /// Who gives `vrs` and `vm`, for the messages: `"the dictionary"`, or a clause.
    source: &'static str,
    /// Whether UN may stand for the VR (PS3.5 §6.2.2): not for a Private Creator, nor for an
    /// element of the File Meta Information, group 0002.
    un_allowed: bool,
    /// Who gives `vrs` and `vm`, which decides the rule a mismatch is reported as.
    authority: Authority,
    /// Whether this is a private data element described by a private dictionary: UN is then
    /// skipped silently unless the transfer syntax is known to be explicit VR.
    private: bool,
    /// The number of items a sequence allows, from the data set's own (0008,0300) (PS3.3
    /// §C.12.1.1.7.2), `None` for no check.
    items: Option<ItemCount>,
}

/// Who gives the VRs and VM an element is checked against, which decides the rule a mismatch is
/// reported as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Authority {
    /// The standard, or the data set's own Private Data Element Characteristics Sequence
    /// (0008,0300), its implementer's statement (PS3.3 §C.12.1.1.7): [`Rule::VrMismatch`],
    /// [`Rule::VmMismatch`] and [`Rule::LengthNotMultiple`].
    Normative,
    /// An entry the dictionary marks retired: a VR or VM mismatch is a [`Rule::RetiredMismatch`].
    /// PS3.6 §6 makes VR and VM a recommendation only for the retired elements of ACR-NEMA 1.0 and
    /// 2.0; applying that to every retired entry is this validator's policy.
    Retired,
    /// An entry of the private dictionary the caller gives, no part of the standard (PS3.5
    /// §7.8.1): a VR or VM mismatch, and a value no whole number of values of the entry's VR, is
    /// a [`Rule::PrivateDictionaryMismatch`], by this validator's policy.
    GivenDictionary,
}

impl Authority {
    /// The rule to report a VR or VM mismatch as, `rule` being [`Rule::VrMismatch`] or
    /// [`Rule::VmMismatch`].
    const fn mismatch(self, rule: Rule) -> Rule {
        match self {
            Self::Normative => rule,
            Self::Retired => Rule::RetiredMismatch,
            Self::GivenDictionary => Rule::PrivateDictionaryMismatch,
        }
    }

    /// The rule to report a value as that is no whole number of values of the entry's VR,
    /// counted by it rather than by the encoded VR (an element encoded as UN, PS3.5 §6.2.2).
    const fn counted_length(self) -> Rule {
        match self {
            Self::Normative | Self::Retired => Rule::LengthNotMultiple,
            Self::GivenDictionary => Rule::PrivateDictionaryMismatch,
        }
    }
}

/// The Group Length VR, as a slice.
const UL: &[Vr] = &[Vr::Ul];
/// The Private Creator VR, as a slice.
const LO: &[Vr] = &[Vr::Lo];

/// What `tag` is checked against, or `None` for a tag that is not checked.
fn expected(tag: Tag) -> Option<Expected<'static>> {
    let un_allowed = tag.group != 0x0002;
    if tag.is_group_length() {
        // PS3.5 §7.2: UL, VM 1, in standard and private groups alike. Checked before the
        // dictionary, whose repeating-group entries such as (1000,xxx0) would match otherwise.
        let name = crate::dictionary::get(tag)
            .filter(|entry| !entry.is_repeating())
            .map_or("Group Length", |entry| entry.name);
        return Some(Expected {
            name,
            vrs: UL,
            vm: Some(Vm::fixed(1)),
            source: "PS3.5 §7.2",
            un_allowed,
            authority: Authority::Normative,
            private: false,
            items: None,
        });
    }
    if tag.is_private() {
        // PS3.5 §7.8.1: LO, VM 1, and never UN (§6.2.2). Other private data elements are their
        // creator's business.
        return tag.is_private_creator().then_some(Expected {
            name: "Private Creator",
            vrs: LO,
            vm: Some(Vm::fixed(1)),
            source: "PS3.5 §7.8.1",
            un_allowed: false,
            authority: Authority::Normative,
            private: false,
            items: None,
        });
    }
    crate::dictionary::get(tag).map(|entry: &'static Entry| Expected {
        name: entry.name,
        vrs: entry.vrs,
        vm: entry.vm,
        source: "the dictionary",
        un_allowed,
        authority: if entry.retired {
            Authority::Retired
        } else {
            Authority::Normative
        },
        private: false,
        items: None,
    })
}

/// The source of an entry of the data set's own Private Data Element Characteristics Sequence,
/// for the messages.
const IN_BAND: &str = "the Private Data Element Characteristics Sequence (0008,0300)";

/// What the private data element `tag` of `dataset` is checked against, by `given`, the private
/// dictionary the options give, or where it has no entry for it, by `in_band`, the data set's
/// own: `None` where `tag` is no private data element in a reservable block, its Private
/// Creator is absent or unreadable, or neither dictionary knows it.
fn private_expected<'e>(
    given: Option<&'e dyn PrivateDictionary>,
    in_band: Option<&'e InBandPrivateDictionary>,
    dataset: &Dataset<'_>,
    tag: Tag,
) -> Option<Expected<'e>> {
    // PS3.5 §7.8.1: the creator of the block is the value of (gggg,00xx), in this data set.
    let creator = dataset.get(tag.private_creator()?)?;
    let bytes = creator.value_bytes()?;
    let bytes = trim_padding(Vr::Lo, bytes).unwrap_or(bytes);
    let creator = std::str::from_utf8(bytes).ok()?;
    // Empty, or several values (a Private Creator has VM 1): no creator to look up.
    if creator.is_empty() || creator.contains('\\') {
        return None;
    }
    // A whole entry from one dictionary: the given one wins, and states no number of items.
    let given = given.and_then(|given| given.get_tag(creator, tag));
    let (entry, source, authority, items) = if let Some(entry) = given {
        (
            entry,
            "the given private dictionary",
            Authority::GivenDictionary,
            None,
        )
    } else {
        let in_band = in_band?;
        let entry = in_band.get_tag(creator, tag)?;
        (
            entry,
            IN_BAND,
            Authority::Normative,
            in_band.item_count(creator, tag),
        )
    };
    Some(Expected {
        name: if entry.name.is_empty() {
            entry.keyword
        } else {
            entry.name
        },
        vrs: entry.vrs,
        vm: entry.vm,
        source,
        un_allowed: true,
        authority,
        private: true,
        items,
    })
}

/// How the values of a VR are counted (PS3.5 §6.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counting {
    /// Between backslashes: the character-string VRs other than LT, ST, UR and UT.
    Text,
    /// The length over the size of one value: AT, FD, FL, SL, SS, SV, UL, US, UV.
    Fixed(u64),
    /// One value whatever the length: every other VR.
    One,
}

/// How the values of `vr` are counted.
const fn counting(vr: Vr) -> Counting {
    if vr.is_backslash_delimited() {
        return Counting::Text;
    }
    match vr {
        Vr::At | Vr::Fd | Vr::Fl | Vr::Sl | Vr::Ss | Vr::Sv | Vr::Ul | Vr::Us | Vr::Uv => {
            match unit(vr) {
                Some(size) => Counting::Fixed(size),
                None => Counting::One,
            }
        }
        _ => Counting::One,
    }
}

/// The VR to count the values of an entry of the VRs `vrs` by, when its values can be counted
/// whichever of them was meant: the first, if every one counts its values the same way, between
/// backslashes or by a value size they share ("US or SS"), and `None` otherwise ("US or OW") or
/// where each value field is one value (OB, LT, SQ and the like).
fn counting_vr(vrs: &[Vr]) -> Option<Vr> {
    let (&first, rest) = vrs.split_first()?;
    let how = counting(first);
    (how != Counting::One && rest.iter().all(|&vr| counting(vr) == how)).then_some(first)
}

/// Whether `count` items are more than `allowed` has.
fn exceeds(allowed: ItemCount, count: usize) -> bool {
    let count = u64::try_from(count).unwrap_or(u64::MAX);
    allowed.max.is_some_and(|max| count > u64::from(max))
}

/// What a data set or item holds of an attribute that selects a VR, of one US value unless
/// said otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Selector<T = u16> {
    /// The attribute is absent: an enclosing data set's may apply.
    #[default]
    Absent,
    /// The attribute is present without one US value (empty, several values, or left unread),
    /// or not known to be absent, as an attribute the data set does not hold that may be unread
    /// ([`unread`]): it selects nothing, and hides any enclosing data set's.
    Invalid,
    /// The attribute's value.
    Value(T),
}

/// What a data set or item holds of the attributes that select one VR of a multi-VR entry
/// ([`Rule::VrNotSelected`]).
#[derive(Debug, Clone, Copy, Default)]
struct Selectors {
    /// Pixel Representation (0028,0103).
    pixel_representation: Selector,
    /// Bits Allocated (0028,0100).
    bits_allocated: Selector,
    /// Waveform Bits Allocated (5400,1004).
    waveform_bits_allocated: Selector,
    /// The VR Waveform Data (5400,1010) is encoded with.
    waveform_data: Selector<Vr>,
    /// Float Pixel Data (7FE0,0008) or Double Float Pixel Data (7FE0,0009), whichever is
    /// present.
    float_pixel_data: Selector<Tag>,
    /// A Modality LUT Sequence (0028,3000), Rescale Slope (0028,1053), Rescale Intercept
    /// (0028,1052), or functional groups, which may hold either, whichever is present first.
    modality_transform: Selector<Tag>,
}

impl Selectors {
    /// What `dataset` itself holds, where an attribute it does not hold at or after
    /// `unread_from`, the tag from which on it may be unread, if any, is not known to be absent.
    fn of(dataset: &Dataset<'_>, unread_from: Option<Tag>) -> Self {
        // An attribute `dataset` does not hold: absent, or not known to be where it may be unread.
        let missing = |tag: Tag| unread::reaches(unread_from, tag);
        // The first of `candidates` present, else not known where one may be unread.
        let any_of = |candidates: &[Tag]| {
            candidates
                .iter()
                .copied()
                .find(|&tag| dataset.get(tag).is_some())
                .map_or_else(
                    || missing_selector(candidates.iter().any(|&tag| missing(tag))),
                    Selector::Value,
                )
        };
        let us =
            |tag: Tag| us_value(dataset, tag).unwrap_or_else(|| missing_selector(missing(tag)));
        Self {
            pixel_representation: us(tags::PIXEL_REPRESENTATION),
            bits_allocated: us(tags::BITS_ALLOCATED),
            waveform_bits_allocated: us(tags::WAVEFORM_BITS_ALLOCATED),
            waveform_data: dataset.get(tags::WAVEFORM_DATA).map_or_else(
                || missing_selector(missing(tags::WAVEFORM_DATA)),
                |element| Selector::Value(element.vr),
            ),
            float_pixel_data: any_of(&[tags::FLOAT_PIXEL_DATA, tags::DOUBLE_FLOAT_PIXEL_DATA]),
            modality_transform: any_of(&[
                tags::MODALITY_LUT_SEQUENCE,
                tags::RESCALE_SLOPE,
                tags::RESCALE_INTERCEPT,
                tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
                tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            ]),
        }
    }
}

/// What a data set holds of an attribute it does not hold: [`Selector::Invalid`] where it may
/// be unread, [`Selector::Absent`] otherwise.
const fn missing_selector<T>(unread: bool) -> Selector<T> {
    if unread {
        Selector::Invalid
    } else {
        Selector::Absent
    }
}

/// What `dataset` holds of the attribute `tag`, of one US value: [`Selector::Invalid`] where its
/// value is not two bytes; `None` where `dataset` does not hold it.
fn us_value(dataset: &Dataset<'_>, tag: Tag) -> Option<Selector> {
    let element = dataset.get(tag)?;
    Some(
        element
            .value_bytes()
            .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
            .map_or(Selector::Invalid, |bytes| {
                Selector::Value(u16::from_le_bytes(bytes))
            }),
    )
}

/// The VR the standard selects for an element, and why.
struct Selected {
    /// The VR selected.
    vr: Vr,
    /// What selects it, for the message: e.g. `"Pixel Representation (0028,0103) of 1 selects
    /// SS"`.
    why: String,
    /// The clause that says so.
    clause: &'static str,
}

/// Collects the findings about VRs and VMs in `dataset`, nested items included, until `found`
/// is full.
pub(in crate::validate) fn check(dataset: &Dataset<'_>, found: &mut Collector<'_>) {
    let in_band = found
        .in_band_private_dictionary()
        .then(|| InBandPrivateDictionary::from_dataset(dataset));
    if let Some(in_band) = &in_band {
        for problem in in_band.problems() {
            // A number of items in a definition that is no sequence's is a Type 1C attribute
            // present where its condition is not met: the presence rules report it
            // (`Rule::PresentConditionFalse`, PS3.5 §7.4.2), along the SOP Common Module.
            if matches!(
                problem.error,
                PrivateDefinitionError::ItemCountNotSequence { .. }
            ) {
                continue;
            }
            let path = problem.path();
            let message = if problem.error.drops_definition() {
                format!("{}: the definition is not used", problem.error)
            } else {
                format!(
                    "{}: the definition is used without a number of items",
                    problem.error
                )
            };
            found.push(Finding::new(Rule::UnusablePrivateDefinition, path, message));
            if found.is_truncated() {
                return;
            }
        }
    }
    let in_band = in_band.as_ref().filter(|in_band| !in_band.is_empty());
    let mut walk = Walk {
        private: found.private_dictionary(),
        in_band,
        explicit_vr: found.is_explicit_vr(),
        encapsulated: found.is_encapsulated(),
        found,
        path: Vec::new(),
        levels: Vec::new(),
        part: Part::Dataset,
    };
    walk.dataset(dataset);
}

/// Collects the findings about VRs and VMs in `meta`, the elements of a file's File Meta
/// Information (PS3.10 §7.1), until `found` is full: in [`Part::FileMeta`], against the data
/// dictionary alone. UN is a [`Rule::VrMismatch`] there for every tag the dictionary knows.
pub(in crate::validate) fn check_meta(meta: &Dataset<'_>, found: &mut Collector<'_>) {
    let mut walk = Walk {
        private: None,
        in_band: None,
        explicit_vr: false,
        encapsulated: None,
        found,
        path: Vec::new(),
        levels: Vec::new(),
        part: Part::FileMeta,
    };
    walk.dataset(meta);
}

/// The walk over a data set's tree of items.
struct Walk<'f, 'c, 'i> {
    found: &'f mut Collector<'c>,
    /// The private dictionary to check private elements against, if any.
    private: Option<&'c dyn PrivateDictionary>,
    /// The data set's own private dictionary, from its (0008,0300), if it is read and not empty:
    /// looked up where `private` has no entry.
    in_band: Option<&'i InBandPrivateDictionary>,
    /// Whether the data set is known to be encoded with explicit VRs: a private element encoded
    /// as UN is then checked.
    explicit_vr: bool,
    /// Whether the transfer syntax is known to be encapsulated (PS3.5 §A.4), so that the
    /// top-level Pixel Data is encapsulated, whatever form the parser read its value in; `None`
    /// where the transfer syntax is not known.
    encapsulated: Option<bool>,
    /// The items the walk is in, outermost first.
    path: Vec<PathStep>,
    /// What the data set and each item the walk is in hold of the attributes that select a VR,
    /// the data set first: one more than `path`.
    levels: Vec<Selectors>,
    /// The part of the file the walk is in.
    part: Part,
}

impl Walk<'_, '_, '_> {
    /// Checks every element of `dataset`, the item `self.path` leads to, and its items.
    fn dataset(&mut self, dataset: &Dataset<'_>) {
        // The tag the options give is of the top level only (PS3.5 §7.1); an item read in part has
        // its own mark.
        let unread_from = if self.levels.is_empty() && self.part == Part::Dataset {
            self.found.unread_from(dataset)
        } else {
            dataset.unread_from()
        };
        self.levels.push(Selectors::of(dataset, unread_from));
        self.elements(dataset);
        self.levels.pop();
    }

    /// Checks every element of `dataset`, the item `self.path` leads to, and its items, with
    /// `self.levels` holding what it selects by.
    fn elements(&mut self, dataset: &Dataset<'_>) {
        let charset = dataset.character_set();
        for element in dataset {
            if self.found.is_truncated() {
                return;
            }
            self.element(element, dataset, charset);
            self.pixel_data_form(element);
            let Some(items) = element.items() else {
                continue;
            };
            if self.path.len() >= MAX_DEPTH {
                continue;
            }
            // PS3.5 §6.2.2: the items of a UN sequence of undefined length remain in Implicit VR,
            // nested sequences included, whatever the transfer syntax.
            let explicit_vr = self.explicit_vr;
            if element.vr == Vr::Un {
                self.explicit_vr = false;
            }
            for (index, item) in items.iter().enumerate() {
                if self.found.is_truncated() {
                    break;
                }
                self.path.push(PathStep::item(element.tag, index));
                self.dataset(item);
                self.path.pop();
            }
            self.explicit_vr = explicit_vr;
            if self.found.is_truncated() {
                return;
            }
        }
    }

    /// Reports [`Rule::PixelDataNotEncapsulated`] for `element` if it is a top-level element of a
    /// data set known to be in an encapsulated transfer syntax that PS3.5 §A.4 does not allow
    /// there, once: Pixel Data (7FE0,0010) that is not in Encapsulated Format (a value of bytes,
    /// read from a defined length, which names a sequence of items if it begins with an item tag),
    /// or Float Pixel Data (7FE0,0008) or Double Float Pixel Data (7FE0,0009), which are native
    /// whatever the transfer syntax (§8.2). A value of length zero is reported too: it has no
    /// bytes, so it is not in Encapsulated Format either. A value whose bytes are not read is
    /// looked at by its defined length alone.
    fn pixel_data_form(&mut self, element: &DataElement<'_>) {
        if !self.path.is_empty() || self.part != Part::Dataset || self.encapsulated != Some(true) {
            return;
        }
        let tag = element.tag;
        if tag == tags::FLOAT_PIXEL_DATA || tag == tags::DOUBLE_FLOAT_PIXEL_DATA {
            let name = if tag == tags::FLOAT_PIXEL_DATA {
                "Float Pixel Data"
            } else {
                "Double Float Pixel Data"
            };
            let message = format!(
                "{name} {tag} is in a data set of an encapsulated transfer syntax, which shall not \
                 be used where Float Pixel Data or Double Float Pixel Data is present (PS3.5 §A.4, \
                 §8.2)"
            );
            self.report(Rule::PixelDataNotEncapsulated, tag, message);
            return;
        }
        if tag != tags::PIXEL_DATA {
            return;
        }
        let message = match &element.value {
            // No bytes: not Encapsulated Format, which is a sequence of items of undefined length.
            Value::Bytes(bytes) if bytes.is_empty() => no_bytes_message(),
            // A defined-length sequence of items: the form of Encapsulated Format with a length
            // where "the length shall be undefined".
            Value::Bytes(bytes) if bytes.starts_with(&ITEM_TAG) => format!(
                "Pixel Data (7FE0,0010) is a sequence of items of defined length ({} bytes) in an \
                 encapsulated transfer syntax; at the top level it shall be in Encapsulated \
                 Format, of undefined length (PS3.5 §A.4)",
                bytes.len()
            ),
            Value::Bytes(_) => native_message(element.value_len()),
            // Left unread, a value of a defined length: the reader keeps an undefined length as
            // `DeferredEncapsulated`, so this is not Encapsulated Format, whatever its bytes are.
            Value::Deferred(_) if element.value_len() > 0 => format!(
                "Pixel Data (7FE0,0010) is not in Encapsulated Format, a value of {} bytes, in an \
                 encapsulated transfer syntax; at the top level it shall be in Encapsulated \
                 Format, of undefined length (PS3.5 §A.4)",
                element.value_len()
            ),
            Value::Deferred(_) => no_bytes_message(),
            Value::Encapsulated(_) | Value::DeferredEncapsulated(_) | Value::Sequence(_) => return,
        };
        self.report(Rule::PixelDataNotEncapsulated, tag, message);
    }

    /// Checks one element of `dataset`, which or whose item has the character set `charset`.
    fn element(
        &mut self,
        element: &DataElement<'_>,
        dataset: &Dataset<'_>,
        charset: SpecificCharacterSet,
    ) {
        let expected = expected(element.tag).or_else(|| {
            if self.private.is_none() && self.in_band.is_none() {
                return None;
            }
            private_expected(self.private, self.in_band, dataset, element.tag)
        });
        let Some(expected) = expected else {
            self.unknown_length(element);
            return;
        };
        let vr = element.vr;
        let vr_mismatch = !expected.vrs.is_empty() && !expected.vrs.contains(&vr);
        // A private element encoded as UN where its entry gives no VR other than UN: nothing to
        // compare it with, nor to count its values by.
        if expected.private && vr == Vr::Un && !vr_mismatch {
            return;
        }
        // The element's name and tag, built only for a finding.
        let what = || {
            let what = describe(expected.name, element.tag);
            if expected.authority == Authority::Retired {
                format!("{what}, retired,")
            } else {
                what
            }
        };
        let source = expected.source;
        if vr_mismatch && vr == Vr::Un && expected.un_allowed {
            self.un(element, &expected, charset, &what);
            return;
        }
        if vr_mismatch {
            let mismatch = expected.authority.mismatch(Rule::VrMismatch);
            let message = format!(
                "{} is encoded with VR {vr}; {source} gives {}",
                what(),
                vrs(expected.vrs)
            );
            self.report(mismatch, element.tag, message);
        } else if vr != Vr::Un
            && self.explicit_vr
            && self.part == Part::Dataset
            && !expected.private
            && !element.tag.is_private()
            && !self.in_private_sequence()
            && let Some(selected) = self.selected(element)
            && selected.vr != vr
        {
            let message = format!(
                "{} is encoded with VR {vr}; {} ({})",
                what(),
                selected.why,
                selected.clause
            );
            self.report(Rule::VrNotSelected, element.tag, message);
        }
        if let Some(size) = unit(vr)
            && !matches!(
                element.value,
                Value::Encapsulated(_) | Value::DeferredEncapsulated(_)
            )
        {
            let length = element.value_len();
            if !length.is_multiple_of(size) {
                let message = format!(
                    "{} has a value length of {length}, not a multiple of {size}, the size of \
                     one {vr} value",
                    what()
                );
                self.report(Rule::LengthNotMultiple, element.tag, message);
                return;
            }
        }
        if vr_mismatch {
            self.mismatched_vm(element, &expected, charset, &what);
            return;
        }
        // PS3.3 §C.12.1.1.7.2: the number of items of a private sequence. One read in part may have
        // more than it holds: too few is not known, too many is.
        if let (Some(allowed), Some(items)) = (expected.items, element.items())
            && !allowed.contains(items.len())
            && (!unread::is_partial(dataset, element) || exceeds(allowed, items.len()))
        {
            let count = items.len();
            let noun = if count == 1 { "item" } else { "items" };
            let message = format!(
                "{} has {count} {noun}; {source} gives a Private Data Element Number of Items \
                 (0008,030B) of {allowed}",
                what()
            );
            self.report(Rule::ItemCountMismatch, element.tag, message);
        }
        let Some(vm) = expected.vm else {
            return;
        };
        let Some(count) = count_as(element, vr, charset) else {
            return;
        };
        self.vm(element.tag, count, vm, None, &expected, &what);
    }

    /// Checks the VM of `element`, encoded with a VR `expected` does not give, of a data set or
    /// item whose character set is `charset`, `what` naming it. Its values are counted by the
    /// entry's VR only where both VRs count values the same way, and then only where the counts
    /// under either agree: a VM is for the VR its entry gives. A UN value, of an element that may
    /// not be UN, is read as values of the entry's VR, as any UN value is.
    fn mismatched_vm(
        &mut self,
        element: &DataElement<'_>,
        expected: &Expected<'_>,
        charset: SpecificCharacterSet,
        what: &dyn Fn() -> String,
    ) {
        let Some(counting_vr) = counting_vr(expected.vrs) else {
            return;
        };
        // UN where the VR is known otherwise, as a Private Creator's LO (PS3.5 §7.8.1) or an
        // element of group 0002: its value is read as one of that VR, as for any UN (§6.2.2).
        if element.vr == Vr::Un {
            self.un_values(element, expected, counting_vr, charset, what);
            return;
        }
        let Some(vm) = expected.vm else {
            return;
        };
        if counting(element.vr) != counting(counting_vr) {
            return;
        }
        if let (Some(count), Some(encoded)) = (
            count_as(element, counting_vr, charset),
            count_as(element, element.vr, charset),
        ) && count == encoded
        {
            self.vm(element.tag, count, vm, Some(counting_vr), expected, what);
        }
    }

    /// Checks `element`, encoded as UN where `expected` gives other VRs (PS3.5 §6.2.2), of a
    /// data set or item whose character set is `charset`, `what` naming it: reports it as
    /// [`Rule::KnownTagAsUn`], but for a private element where the transfer syntax is not known
    /// to be explicit VR, and counts its values by the entry's VR. Its value is in Implicit VR
    /// Little Endian whatever the transfer syntax (§6.2.2), so that a text value is split as one
    /// of that VR, and a binary value is a whole number of values of its size.
    fn un(
        &mut self,
        element: &DataElement<'_>,
        expected: &Expected<'_>,
        charset: SpecificCharacterSet,
        what: &dyn Fn() -> String,
    ) {
        let counting_vr = counting_vr(expected.vrs);
        // Under Implicit VR (PS3.5 §7.1.3) the parser can give a private element no VR but UN,
        // which so says nothing of what the encoder wrote: no finding of the VR, but its values
        // are counted all the same.
        if !expected.private || self.explicit_vr {
            let checked = counting_vr.map_or_else(
                || "its value is not checked".to_owned(),
                |vr| format!("its values are counted as {vr}"),
            );
            let message = format!(
                "{} is encoded with VR UN; {} gives {}: {checked}",
                what(),
                expected.source,
                vrs(expected.vrs)
            );
            self.report(Rule::KnownTagAsUn, element.tag, message);
        }
        if let Some(counting_vr) = counting_vr {
            self.un_values(element, expected, counting_vr, charset, what);
        }
    }

    /// Checks the value of `element`, encoded as UN, as values of `counting_vr`, the VR
    /// `expected` gives, of a data set or item whose character set is `charset`, `what` naming
    /// it: its value is in Implicit VR Little Endian whatever the transfer syntax (PS3.5
    /// §6.2.2).
    fn un_values(
        &mut self,
        element: &DataElement<'_>,
        expected: &Expected<'_>,
        counting_vr: Vr,
        charset: SpecificCharacterSet,
        what: &dyn Fn() -> String,
    ) {
        if let Counting::Fixed(size) = counting(counting_vr) {
            let length = element.value_len();
            if element.items().is_none() && !length.is_multiple_of(size) {
                let message = format!(
                    "{}, encoded with VR UN, has a value length of {length}, not a multiple of \
                     {size}, the size of one {counting_vr} value, the VR {} gives",
                    what(),
                    expected.source
                );
                self.report(expected.authority.counted_length(), element.tag, message);
                return;
            }
        }
        let Some(vm) = expected.vm else {
            return;
        };
        if element.items().is_some() {
            return;
        }
        let Some(count) = count_as(element, counting_vr, charset) else {
            return;
        };
        self.vm(element.tag, count, vm, Some(counting_vr), expected, what);
    }

    /// Reports the element `tag`, `what` naming it, which has `count` values counted as `as_vr`
    /// where that is not its encoded VR, if that is outside `vm`, the VM `expected` gives.
    fn vm(
        &mut self,
        tag: Tag,
        count: usize,
        vm: Vm,
        as_vr: Option<Vr>,
        expected: &Expected<'_>,
        what: &dyn Fn() -> String,
    ) {
        if count == 0 || vm.contains(count) {
            return;
        }
        let values = if count == 1 { "value" } else { "values" };
        let counted = as_vr.map_or_else(String::new, |vr| format!(", counted as {vr}"));
        let message = format!(
            "{} has {count} {values}{counted}; {} gives VM {vm}",
            what(),
            expected.source
        );
        self.report(expected.authority.mismatch(Rule::VmMismatch), tag, message);
    }

    /// Whether the element is inside an item of a private sequence, at any depth: its VR is then
    /// not selected by anything the standard says (PS3.5 §7.8.2: the standard elements there use
    /// the VRs PS3.6 defines, and their semantics and the definition of their attribute values
    /// are implementation dependent).
    fn in_private_sequence(&self) -> bool {
        self.path.iter().any(|step| step.tag.is_private())
    }

    /// The VR the standard selects for `element`, a standard data element of the item the walk
    /// is in, of a multi-VR entry, by another attribute of the data set or the encoding of its
    /// value, where it does so in so many words; `None` where it does not, or where the
    /// attribute that selects it is absent or has no valid value. Each is looked up in the
    /// nearest data set or item that holds it, from the element's own outwards.
    fn selected(&self, element: &DataElement<'_>) -> Option<Selected> {
        let tag = element.tag;
        if tag == tags::PIXEL_DATA
            || tag == tags::WAVEFORM_DATA
            || tag == tags::CHANNEL_MINIMUM_VALUE
            || tag == tags::CHANNEL_MAXIMUM_VALUE
            || tag == tags::WAVEFORM_PADDING_VALUE
        {
            self.selected_ob_or_ow(element)
        } else {
            self.selected_us_or_ss(tag)
        }
    }

    /// The VR, OB or OW, the standard selects for `element`, Pixel Data (7FE0,0010), Waveform
    /// Data (5400,1010), or one of the elements encoded with the VR of Waveform Data.
    fn selected_ob_or_ow(&self, element: &DataElement<'_>) -> Option<Selected> {
        let tag = element.tag;
        if tag == tags::PIXEL_DATA {
            // PS3.5 §A.4: "It shall be Encapsulated Format if present in the top-level Data Set",
            // and so OB, whatever form its value was read in (a defined-length sequence of
            // fragments reads as bytes).
            if self.path.is_empty() && self.encapsulated == Some(true) {
                return Some(Selected {
                    vr: Vr::Ob,
                    why: "the top-level Pixel Data of an encapsulated transfer syntax has VR OB"
                        .to_owned(),
                    clause: "PS3.5 §A.4",
                });
            }
            // Elsewhere, and where the transfer syntax is not known, by the form of its value:
            // encapsulated, OB (§A.4); native, as in Explicit VR Little Endian (§A.2): OW where
            // Bits Allocated is above 8, OB or OW otherwise.
            if matches!(
                element.value,
                Value::Encapsulated(_) | Value::DeferredEncapsulated(_)
            ) {
                return Some(Selected {
                    vr: Vr::Ob,
                    why: "encapsulated Pixel Data has VR OB".to_owned(),
                    clause: "PS3.5 §A.4",
                });
            }
            let bits = self.nearest(|level| level.bits_allocated)?;
            return (bits > 8).then(|| Selected {
                vr: Vr::Ow,
                why: format!("Bits Allocated (0028,0100) of {bits} selects OW"),
                clause: "PS3.5 §A.2",
            });
        }
        if tag == tags::WAVEFORM_DATA {
            // PS3.5 §8.3: OW; OB where Waveform Bits Allocated is 8, with an explicit VR.
            let bits = self.nearest(|level| level.waveform_bits_allocated)?;
            let vr = if bits == 8 { Vr::Ob } else { Vr::Ow };
            return Some(Selected {
                vr,
                why: format!("Waveform Bits Allocated (5400,1004) of {bits} selects {vr}"),
                clause: "PS3.5 §8.3",
            });
        }
        // PS3.5 §8.3: Channel Minimum and Maximum Value and Waveform Padding Value are "encoded
        // with the same VR as Waveform Data".
        let Selector::Value(vr @ (Vr::Ob | Vr::Ow)) = self
            .levels
            .iter()
            .rev()
            .map(|level| level.waveform_data)
            .find(|selector| *selector != Selector::Absent)?
        else {
            return None;
        };
        Some(Selected {
            vr,
            why: format!("the Waveform Data (5400,1010) it goes with is encoded with VR {vr}"),
            clause: "PS3.5 §8.3",
        })
    }

    /// The VR, US or SS, the standard selects for the element `tag`, of the item the walk is in.
    fn selected_us_or_ss(&self, tag: Tag) -> Option<Selected> {
        if tag == tags::PIXEL_PADDING_VALUE {
            return self.by_pixel_representation("PS3.3 §C.7.5.1");
        }
        if tag == tags::PIXEL_PADDING_RANGE_LIMIT {
            return self.by_pixel_representation("PS3.3 §C.7.6.3");
        }
        if tag == tags::HISTOGRAM_FIRST_BIN_VALUE || tag == tags::HISTOGRAM_LAST_BIN_VALUE {
            return self.by_pixel_representation("PS3.3 §C.11.5");
        }
        if tag == tags::ZERO_VELOCITY_PIXEL_VALUE {
            return self.by_pixel_representation("PS3.3 §C.7.6.16.2.24.3");
        }
        if tag == tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED
            || tag == tags::REAL_WORLD_VALUE_LAST_VALUE_MAPPED
        {
            // PS3.3 §C.7.6.16.2.11.1.2: by Pixel Representation for integer pixel data, SS for
            // floating point pixel data.
            const CLAUSE: &str = "PS3.3 §C.7.6.16.2.11.1.2";
            let float = self
                .levels
                .iter()
                .find_map(|level| match level.float_pixel_data {
                    Selector::Value(tag) => Some(tag),
                    Selector::Absent | Selector::Invalid => None,
                });
            if let Some(float) = float {
                let name = if float == tags::FLOAT_PIXEL_DATA {
                    "Float Pixel Data"
                } else {
                    "Double Float Pixel Data"
                };
                return Some(Selected {
                    vr: Vr::Ss,
                    why: format!("{name} {float} selects SS"),
                    clause: CLAUSE,
                });
            }
            // Floating point pixel data that may be unread: not known to be integer.
            if self
                .levels
                .iter()
                .any(|level| level.float_pixel_data == Selector::Invalid)
            {
                return None;
            }
            return self.by_pixel_representation(CLAUSE);
        }
        if tag != tags::LUT_DESCRIPTOR {
            return None;
        }
        let sequence = self.path.last()?.tag;
        if sequence == tags::MODALITY_LUT_SEQUENCE {
            return self.by_pixel_representation("PS3.3 §C.11.1.1.1");
        }
        if sequence == tags::PRESENTATION_LUT_SEQUENCE {
            return Some(Selected {
                vr: Vr::Us,
                why: "in the Presentation LUT Sequence (2050,0010) it is always US".to_owned(),
                clause: "PS3.3 §C.11.4.1, §C.11.6.1.1",
            });
        }
        // PS3.3 §C.11.2.1.1: as Pixel Representation selects where no Modality LUT or Rescale
        // Slope and Intercept is specified; otherwise by whether their output may be signed,
        // which is not checked. Only for the VOI LUT Sequence of the data set, which has
        // neither, nor functional groups that could hold them.
        if sequence == tags::VOILUT_SEQUENCE
            && self.path.len() == 1
            && self
                .levels
                .first()
                .is_some_and(|top| top.modality_transform == Selector::Absent)
        {
            return self.by_pixel_representation("PS3.3 §C.11.2.1.1");
        }
        None
    }

    /// The VR Pixel Representation (0028,0103) selects, US for 0 and SS for 1, as `clause` says.
    fn by_pixel_representation(&self, clause: &'static str) -> Option<Selected> {
        let representation = self.nearest(|level| level.pixel_representation)?;
        let vr = match representation {
            0 => Vr::Us,
            1 => Vr::Ss,
            _ => return None,
        };
        Some(Selected {
            vr,
            why: format!("Pixel Representation (0028,0103) of {representation} selects {vr}"),
            clause,
        })
    }

    /// The value of the attribute `of` gives, in the nearest data set or item that holds it,
    /// from the one the walk is in outwards: `None` where none holds it, or the nearest has no
    /// valid value.
    fn nearest(&self, of: impl Fn(&Selectors) -> Selector) -> Option<u16> {
        match self
            .levels
            .iter()
            .rev()
            .map(of)
            .find(|selector| *selector != Selector::Absent)?
        {
            Selector::Value(value) => Some(value),
            Selector::Absent | Selector::Invalid => None,
        }
    }

    /// Checks the value length of a private data element no dictionary describes, by its encoded
    /// VR alone: a binary VR of fixed-size values (PS3.5 Table 6.2-1) has a whole number of them.
    /// Nothing else is known of it: no VR, no VM. A standard tag the dictionary does not know, and
    /// an element encoded as UN (all private elements in Implicit VR, PS3.5 §7.1.3), are not
    /// checked.
    fn unknown_length(&mut self, element: &DataElement<'_>) {
        let vr = element.vr;
        if !element.tag.is_private()
            || !matches!(
                vr,
                Vr::At | Vr::Fd | Vr::Fl | Vr::Sl | Vr::Ss | Vr::Sv | Vr::Ul | Vr::Us | Vr::Uv
            )
            || matches!(
                element.value,
                Value::Encapsulated(_) | Value::DeferredEncapsulated(_)
            )
        {
            return;
        }
        let Some(size) = unit(vr) else {
            return;
        };
        let length = element.value_len();
        if !length.is_multiple_of(size) {
            let message = format!(
                "{} has a value length of {length}, not a multiple of {size}, the size of one \
                 {vr} value",
                element.tag
            );
            self.report(Rule::LengthNotMultiple, element.tag, message);
        }
    }

    /// Adds a finding of `rule` about the element `tag` of the item the walk is in.
    fn report(&mut self, rule: Rule, tag: Tag, message: String) {
        let path: TagPath = self
            .path
            .iter()
            .copied()
            .chain(std::iter::once(PathStep::element(tag)))
            .collect();
        self.found
            .push(Finding::new(rule, path, message).in_part(self.part));
    }
}

/// `name` and `tag`, e.g. `"Rows (0028,0010)"`, or the tag alone.
fn describe(name: &str, tag: Tag) -> String {
    if name.is_empty() {
        tag.to_string()
    } else {
        format!("{name} {tag}")
    }
}

/// The VRs as the standard writes them: `"US"`, `"US or SS"`, `"US or SS or OW"`.
fn vrs(vrs: &[Vr]) -> String {
    vrs.iter()
        .map(|vr| vr.code())
        .collect::<Vec<_>>()
        .join(" or ")
}

/// The size in bytes of one value of a binary VR of fixed-size values (PS3.5 Table 6.2-1), or
/// of the unit the value of an OD, OF, OL, OV or OW is a stream of; `None` for any other VR.
const fn unit(vr: Vr) -> Option<u64> {
    match vr {
        Vr::Ss | Vr::Us | Vr::Ow => Some(2),
        Vr::At | Vr::Fl | Vr::Sl | Vr::Ul | Vr::Of | Vr::Ol => Some(4),
        Vr::Fd | Vr::Sv | Vr::Uv | Vr::Od | Vr::Ov => Some(8),
        _ => None,
    }
}

/// The number of values of `element` (PS3.5 §6.4) counted as values of `vr`, its encoded VR or
/// the one its dictionary entry gives, whose value is a whole number of them if `vr` is binary,
/// in a data set or item whose character set is `charset`; `None` for a text value left unread.
fn count_as(element: &DataElement<'_>, vr: Vr, charset: SpecificCharacterSet) -> Option<usize> {
    if element.value_len() == 0 {
        return Some(0);
    }
    match counting(vr) {
        Counting::Fixed(size) => usize::try_from(element.value_len() / size).ok(),
        // LT, ST, UR, UT, and the VRs of no character repertoire: one value, which is not empty
        // since the length is not zero; for a text VR, unless it is padding alone.
        Counting::One => match element
            .value_bytes()
            .and_then(|bytes| trim_padding(vr, bytes))
        {
            Some([]) => Some(0),
            _ => Some(1),
        },
        Counting::Text => {
            let bytes = element.value_bytes()?;
            // Bytes that are ASCII without an ESC can hold no multi-byte character in any
            // character set: every 05/12 there is a delimiter.
            let plain = bytes.iter().all(|&byte| byte < 0x80 && byte != 0x1B);
            if !plain {
                // Decoded as a value of `vr`, which decides whether the character set applies.
                let values = if vr == element.vr {
                    element.strings_in(charset).map(|values| values.len())
                } else {
                    DataElement::bytes(element.tag, vr, bytes)
                        .strings_in(charset)
                        .map(|values| values.len())
                };
                if let Ok(count) = values {
                    return Some(count);
                }
            }
            split_values(vr, bytes).map(|values| values.len())
        }
    }
}
