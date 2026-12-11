//! Value Representation and Value Multiplicity against the data dictionary (REQ-VAL-0004;
//! PS3.5 §6.2, §6.4; PS3.6 §6).
//!
//! Every data element of the data set is checked, nested sequence items included, whatever the
//! IOD lists, against what the dictionary gives for its tag:
//! - a standard data element, retired and repeating-group ones included, against its entry of
//!   PS3.6 Table 6-1, 7-1 or 8-1;
//! - a Group Length `(gggg,0000)` as UL, VM 1 (PS3.5 §7.2), in any group;
//! - a Private Creator `(gggg,0010-00FF)`, odd `gggg`, as LO, VM 1 (PS3.5 §7.8.1).
//!
//! Any other private data element has its value length checked by its encoded VR alone, when
//! that is one of AT, FD, FL, SL, SS, SV, UL, US, UV: a whole number of values
//! ([`Rule::LengthNotMultiple`], PS3.5 Table 6.2-1), and nothing else, as under Implicit VR it is
//! UN. A standard tag the dictionary does not know is not checked: there is nothing to check
//! it against, nor the VR and VM of a private data element, unless a [private
//! dictionary](crate::ValidateOptions::with_private_dictionary) is given or the data set
//! describes its private data elements itself, in a Private Data Element Characteristics
//! Sequence (0008,0300) at its top level (PS3.3 §C.12.1.1.7), which is read as an
//! [`InBandPrivateDictionary`] unless
//! [`in_band_private_dictionary`](crate::ValidateOptions::in_band_private_dictionary) is off. The
//! given dictionary wins: an element is looked up in the data set's own only where the given one
//! has no entry, and a whole entry comes from one of them. The definitions of (0008,0300) the
//! standard does not allow are reported first, as [`Rule::UnusablePrivateDefinition`], and not
//! used; so is a Private Data Element Number of Items (0008,030B) that is wrong, which leaves the
//! rest of its definition in use, but for one present in a definition of a VR other than SQ,
//! which is a Type 1C attribute present where its condition is not met: the presence rules
//! report that, as [`Rule::PresentConditionFalse`]. A dictionary entry without a VR (or without
//! a VM) has that half skipped.
//!
//! With a private dictionary, a private data element `(gggg,xxyy)` in a reservable block (PS3.5
//! §7.8.1) is looked up by the value of the Private Creator `(gggg,00xx)` of the same data set or
//! item, its padding removed, and the offset `yy`; the rules below then apply with the entry's
//! VRs and VM, [`Rule::VmMismatch`] and [`Rule::VrMismatch`] never the retired variants. An
//! element is skipped whose Private Creator is absent, has no text value, is empty or has more
//! than one value, or which the dictionary does not know. An element encoded as UN is reported
//! as [`Rule::KnownTagAsUn`] when its entry gives VRs (UN not among them) and the [transfer
//! syntax](crate::ValidateOptions::transfer_syntax) is known to be explicit VR (PS3.5 §7.1.2),
//! and is not reported otherwise: in implicit VR (PS3.5 §7.1.3) the parser can give a private
//! element no other VR, so UN says nothing about what the file's encoder wrote. The items of a
//! sequence encoded as UN, and every item nested in them, are Implicit VR whatever the transfer
//! syntax (PS3.5 §6.2.2: a UN value of undefined length remains in Implicit VR form), so a
//! private UN in them is not reported either. Its values are counted all the same, as those of
//! any known tag encoded as UN (below).
//!
//! The rules:
//! - [`Rule::VrMismatch`]: the encoded VR is none of the entry's VRs; any of "US or SS", "OB or
//!   OW" and the like is accepted. Implicit VR has no encoded VR: the parser gives such an
//!   element its dictionary VR, which never breaches this;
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
//!   [`Rule::VmMismatch`] for an entry PS3.6 marks retired. PS3.6 §6 gives the VR and VM of the
//!   retired elements that were in ACR-NEMA 1.0 and 2.0 as a recommendation only; extending that
//!   to every retired entry is a policy of this validator, not the standard's. The other rules
//!   apply to retired entries as to the others.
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

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{Entry, PrivateDictionary, Vm};
use dcmkit_object::{
    DataElement, Dataset, InBandPrivateDictionary, ItemCount, PrivateDefinitionError,
    SpecificCharacterSet, Value, split_values, trim_padding,
};

use crate::collect::Collector;
use crate::finding::{Finding, Part, PathStep, Rule, TagPath};

/// How deep in sequence items the walk goes; as the presence checks do
/// ([`presence`](crate::presence)): items nested deeper are not checked.
const MAX_DEPTH: usize = 256;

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
    /// Whether PS3.6 marks the entry retired: a mismatch is then [`Rule::RetiredMismatch`]. PS3.6
    /// §6 makes VR and VM a recommendation only for the retired elements of ACR-NEMA 1.0 and 2.0;
    /// applying that to every retired entry is this validator's policy.
    retired: bool,
    /// Whether this is a private data element described by a private dictionary: UN is then
    /// skipped silently unless the transfer syntax is known to be explicit VR.
    private: bool,
    /// The number of items a sequence allows, from the data set's own (0008,0300) (PS3.3
    /// §C.12.1.1.7.2), `None` for no check.
    items: Option<ItemCount>,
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
        let name = dcmkit_dictionary::get(tag)
            .filter(|entry| !entry.is_repeating())
            .map_or("Group Length", |entry| entry.name);
        return Some(Expected {
            name,
            vrs: UL,
            vm: Some(Vm::fixed(1)),
            source: "PS3.5 §7.2",
            un_allowed,
            retired: false,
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
            retired: false,
            private: false,
            items: None,
        });
    }
    dcmkit_dictionary::get(tag).map(|entry: &'static Entry| Expected {
        name: entry.name,
        vrs: entry.vrs,
        vm: entry.vm,
        source: "the dictionary",
        un_allowed,
        retired: entry.retired,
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
    let (entry, source, items) = if let Some(entry) = given {
        (entry, "the private dictionary", None)
    } else {
        let in_band = in_band?;
        let entry = in_band.get_tag(creator, tag)?;
        (entry, IN_BAND, in_band.item_count(creator, tag))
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
        retired: false,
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

/// Collects the findings about VRs and VMs in `dataset`, nested items included, until `found`
/// is full.
pub(crate) fn check(dataset: &Dataset<'_>, found: &mut Collector<'_>) {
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
            let (items, tag) = problem.path();
            let path: TagPath = items
                .into_iter()
                .map(|(sequence, index)| PathStep::item(sequence, index))
                .chain(std::iter::once(PathStep::element(tag)))
                .collect();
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
        found,
        path: Vec::new(),
        part: Part::Dataset,
    };
    walk.dataset(dataset);
}

/// Collects the findings about VRs and VMs in `meta`, the elements of a file's File Meta
/// Information (PS3.10 §7.1), until `found` is full: in [`Part::FileMeta`], against the data
/// dictionary alone. UN is a [`Rule::VrMismatch`] there for every tag the dictionary knows.
pub(crate) fn check_meta(meta: &Dataset<'_>, found: &mut Collector<'_>) {
    let mut walk = Walk {
        private: None,
        in_band: None,
        explicit_vr: false,
        found,
        path: Vec::new(),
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
    /// The items the walk is in, outermost first.
    path: Vec<PathStep>,
    /// The part of the file the walk is in.
    part: Part,
}

impl Walk<'_, '_, '_> {
    /// Checks every element of `dataset`, the item `self.path` leads to, and its items.
    fn dataset(&mut self, dataset: &Dataset<'_>) {
        let charset = dataset.character_set();
        for element in dataset {
            if self.found.is_truncated() {
                return;
            }
            self.element(element, dataset, charset);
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
            if expected.retired {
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
            let mismatch = if expected.retired {
                Rule::RetiredMismatch
            } else {
                Rule::VrMismatch
            };
            let message = format!(
                "{} is encoded with VR {vr}; {source} gives {}",
                what(),
                vrs(expected.vrs)
            );
            self.report(mismatch, element.tag, message);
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
        // PS3.3 §C.12.1.1.7.2: the number of items of a private sequence.
        if let (Some(allowed), Some(items)) = (expected.items, element.items())
            && !allowed.contains(items.len())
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
                     {size}, the size of one {counting_vr} value",
                    what()
                );
                self.report(Rule::LengthNotMultiple, element.tag, message);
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
        let rule = if expected.retired {
            Rule::RetiredMismatch
        } else {
            Rule::VmMismatch
        };
        self.report(rule, tag, message);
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
