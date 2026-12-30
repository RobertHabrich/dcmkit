//! Attribute presence by type (REQ-VAL-0003, PS3.5 §7.4) in the modules of an IOD (PS3.3 §A.1.3).
//!
//! Which modules are checked:
//! - a Mandatory module always (PS3.3 §A.1.3.1);
//! - a Conditional or User Option module when it is present (§A.1.3.2, §A.1.3.3);
//! - an absent Conditional module whose condition holds on the data set
//!   ([`condition`](crate::validate::condition) reads a few forms of it), which is then Mandatory
//!   (§A.1.3.2): its absent attributes are reported by their types, the message quoting the
//!   module's condition. One whose condition does not hold is not reported; one whose condition
//!   is not known is reported as [`Rule::UnverifiedModuleCondition`]. An absent User Option
//!   module is not reported.
//!
//! A Conditional or User Option module **counts as present** when at least one of its top-level
//! attributes (macro inclusions expanded, outside any sequence item) is in the data set and no
//! other module of the same IOD lists that attribute at its top level too. An attribute two
//! modules share says nothing about which of them is there: one of the General Image Module's
//! that a modality module repeats, or Rows (0028,0010) and Bits Allocated (0028,0100), which the
//! Image Pixel, the Floating Point and the Double Floating Point Image Pixel Modules all list,
//! each Conditional on the kind of pixels in the Parametric Map IOD (PS3.3 Table A.75-1), only
//! one of them applying. A module all of whose top-level attributes other modules list too thus
//! never counts as present. This is a policy of this validator, which does not evaluate most
//! conditions (PS3.3 §A.1.3.2): it keeps a module the data set does not hold from being checked.
//!
//! In a checked module, by type (PS3.5 §7.4):
//! - Type 1 absent: [`Rule::TypeOneAbsent`]; present without a value: [`Rule::TypeOneEmpty`].
//!   Without a value is zero length, a sequence without an item, and, as the notes of §7.4.1
//!   have it, a character string of padding alone, of value delimiters (`\`) alone, or a PN of
//!   component and component group delimiters (`^`, `=`) and spaces alone;
//! - Type 2 absent: [`Rule::TypeTwoAbsent`];
//! - Type 1C and 2C absent: by what the attribute's condition
//!   ([`iod::Attribute::condition`]) gives on the data set or item the attribute is in: it
//!   holds, [`Rule::TypeOneAbsent`] and [`Rule::TypeTwoAbsent`], as Type 1 and 2 (§7.4.2,
//!   §7.4.4); it does not, nothing; it is not known, [`Rule::UnverifiedCondition`]. A Type 1C
//!   present without a value: [`Rule::TypeOneEmpty`], since a Type 1C attribute, when present,
//!   needs a value (§7.4.2);
//! - Type 1C and 2C present: where its condition forbids it
//!   ([`condition::Condition::forbids_presence`]: read, false, and not "May be present
//!   otherwise", nor "May be present if …" where that is not known to be false, nor of a form
//!   that states no ban), [`Rule::PresentConditionFalse`], in the
//!   place of a [`Rule::TypeOneEmpty`] (§7.4.2, §7.4.4: it "shall not be included"); where it
//!   holds, is not known or allows it otherwise, nothing. Such an attribute is reported once
//!   every module is walked, when every row that describes it in that data set or item, of any
//!   module, forbids it: a Type 1, 2 or 3 row, or a conditional one that does not forbid it,
//!   allows it. The most permissive row wins, as presence is allowed by any row that allows it;
//!   the Image Pixel Module's rows of the palette data that yield to the Palette Color Lookup
//!   Table Module (below) forbid nothing. In a sequence item, the rows are those the walk meets.
//!   At the top level of the data set, they are the top-level rows (macro inclusions expanded)
//!   of every module of the IOD, whatever its usage, whether it counts as present or not, and
//!   whatever the condition of the inclusion a row is under: a policy of this validator, as an
//!   attribute that a module not otherwise in the data set allows may be all of that module the
//!   instance holds, as a Source Image Sequence (0008,2112) is of the General Reference Module
//!   (U). A present attribute of a macro that "May be present otherwise" whose condition does
//!   not hold (below) is checked by this rule on the same path as one under an inclusion whose
//!   condition is not known: the tests of the latter cover the former, which has no test of its
//!   own;
//! - Type 3: nothing; but for a sequence present without items, which PS3.5 §7.4.5 forbids:
//!   [`Rule::TypeThreeEmptySequence`], when every row the walk meets that describes the sequence
//!   in that data set or item, of any module, is Type 3 or forbids it (above). A Type 2 or 2C
//!   row allows it, and a Type 1 or 1C row makes it a [`Rule::TypeOneEmpty`]. Such a sequence is
//!   reported once every module is walked, unless every row forbids it, a
//!   [`Rule::PresentConditionFalse`].
//!
//! A standard attribute at the top level of the data set that no module of the IOD lists at its
//! top level, macro inclusions expanded and repeating groups matched in any group of their
//! range, is a Standard Extended Attribute (PS3.4 §B.4.1), which the standard allows:
//! [`Rule::NotInIod`], for information, once per attribute, the message naming the modules of
//! other composite IODs that list it. Private data elements, Group Lengths, item and delimitation
//! tags, Data Set Trailing Padding (FFFC,FFFC), tags the data dictionary does not know, data
//! elements of group 0002, which may not be in the data set at all
//! ([`Rule::FileMetaElementInDataset`], PS3.10 §7.1), and the command elements of group 0000,
//! which are of a DIMSE message's Command Set (PS3.7 §6.3) and so no attributes, are not
//! reported; nor are the attributes of sequence items.
//!
//! The items of a sequence that is present are checked against the rows of the table that
//! describe them, recursively, whatever the sequence's own type (§7.4.6).
//!
//! A macro a table includes under a condition (PS3.3 §5.4; [`iod::Inclusion::condition`])
//! is checked by what the condition gives on the data set or item the inclusion is in
//! ([`condition`](crate::validate::condition) reads its few forms):
//! - it holds: the macro is checked as any other;
//! - it does not hold: the macro is skipped, its attributes' presence and values alike. A macro
//!   present although its condition does not hold is not reported. But for a condition that says
//!   the macro "May be present otherwise", or "May be present if …" where that holds: then the
//!   macro's absent attributes are not reported, and its present ones are checked as any other.
//!   So they are where it is not known whether that holds, their values as under an inclusion of
//!   unknown condition (below). No inclusion of the 2026e tables has such a second condition;
//! - it is not known: an absent attribute of the macro of Type 1, 1C, 2 or 2C is reported as
//!   [`Rule::UnverifiedCondition`], quoting the inclusion's condition; a present one is checked as
//!   any other, a Type 1 without a value being [`Rule::TypeOneEmpty`], and so are the items of a
//!   sequence that is present.
//!
//! Of nested conditional inclusions, one whose condition does not hold skips what it includes;
//! otherwise one whose condition is not known makes what it includes uncertain. Under such an
//! inclusion, a Type 1C or 2C attribute whose own condition does not hold is not reported when
//! it is absent, and is a [`Rule::PresentConditionFalse`] when it is present, as in a macro that
//! may be present otherwise: present attributes there are checked as any other. A
//! content item of a Structured Report is so checked against the Document Content Macro (PS3.3
//! Table C.17-5) when it is by-value, and against the macro of its Value Type (0040,A040) alone.
//!
//! A row whose description says that its Type counts instead of another module's
//! ([`iod::TypeOverride`], PS3.3 §C.1.2.3) replaces that module's row for the attribute, in an IOD
//! that has both and where the module of the overriding row is checked: the row overridden
//! requires nothing, forbids nothing and allows nothing, while its value lists and the rows of its
//! items are checked as any other. The rows of PS3.3 2026e that say so:
//! - Modality (0008,0060), Type 3 in the SC Equipment Module (§C.8.6.1), instead of Type 1 in the
//!   General Series Module: a Secondary Capture image without it, or with an empty one, conforms.
//!   Type 1 in the Encapsulated Document Series Module (§C.24.1), instead of the SC Equipment
//!   Module's Type 3: an Encapsulated PDF or CDA needs it;
//! - Frame Increment Pointer (0028,0009), Type 1C in the SC Multi-frame Image Module (§C.8.6.3),
//!   "Shall be present if Number of Frames is greater than 1", instead of Type 1 in the Multi-frame
//!   Module: a multi-frame Secondary Capture image of one frame has none. One that has it is a
//!   [`Rule::PresentConditionFalse`], as of any Type 1C attribute. The Multi-frame Module's text
//!   says otherwise, "Even if only a single Frame is present, Frame Increment Pointer (0028,0009)
//!   is still required to be present" (§C.7.6.6.1.2); that explains the requirement that the SC
//!   row, of the more specific module, says it overrides, so the SC row wins;
//! - Shutter Presentation Value (0018,1622) and Shutter Presentation Color `CIELab` Value
//!   (0018,1624), Type 1C in the Presentation State Shutter Module (§C.11.12), and Contrast Frame
//!   Averaging (0028,6112) and Recommended Viewing Mode (0028,1090), Type 1C in the Presentation
//!   State Mask Module (§C.11.13), instead of Types 3 and 2 in the shutter and mask modules. So a
//!   Recommended Viewing Mode without a Mask Subtraction Sequence (0028,6100) is a
//!   [`Rule::PresentConditionFalse`]. The three others are not reported so:
//!   the Bitmap Display Shutter Module (§C.7.6.15), Type 1 and not overridden, allows Shutter
//!   Presentation Value, and the conditions of the other two are of no form read.
//!
//! What else PS3.3 says to override is not read, and is listed in the tables' `UNPARSED.md`: the
//! values an attribute may have, what its value means, and the Types of the General Series and
//! General Equipment Modules that their enhanced modules (§C.7.3.3, §C.7.5.2) make Type 1, which
//! the strictest finding (below) gives.
//!
//! An attribute some modules of the IOD list more than once (the same attribute in two modules,
//! or one sequence whose items two modules describe) has the strictest of its Types, "the lowest
//! Type value" (PS3.3 §C.1.2.3), but for the overrides above. It is reported once per path, by a
//! policy of this validator: the strictest finding wins (the most serious, and of equal severities
//! the rule with the lowest number, Type 1 before Type 2), in the place of the first finding about
//! the attribute. A present conditional attribute is the exception
//! (above): it is a [`Rule::PresentConditionFalse`] only when every row forbids it, the most
//! permissive row winning.
//!
//! The walk checks the values of the attributes it meets against their rows' Enumerated Values and
//! Defined Terms too ([`enumerated`](crate::validate::enumerated), REQ-VAL-0006), once the walk of
//! the module is done: an attribute that rows under inclusions of unknown condition describe in the
//! same data set or item is one of alternatives, whose value need be in the lists of one of those
//! rows only (see [`Walk::flush_values`]). A Conditional or User Option module that holds only
//! attributes other modules of the IOD list too does not count as present (above), so neither its
//! presence nor its values are checked, unless it is Conditional and its condition holds. Beyond
//! those that share all with Mandatory modules, five module uses are so left unchecked, presence
//! and lists: the X-Ray Filtration Module (U) in the DX, MG and IO IODs; and the Enhanced
//! Contrast/Bolus Module (U) in the Legacy Converted Enhanced CT and MR Image IODs. The RT Beams
//! and RT Ion Beams Salvage Record Modules (C) of the RT Beams and RT Ion Beams Treatment Record
//! IODs, "Required if Treatment Record Content Origin (300A,0709) is present and has Value USER"
//! (PS3.3 Tables A.29.3-1, A.50-1), are checked when their condition holds.
//!
//! A condition, of an attribute, an inclusion or a module, is evaluated on the data set or item
//! it is in for an attribute it tests that is one of that level's: a row of the item's table,
//! macros expanded, or at the top level of a module of the IOD. An attribute at the top level of
//! a module of the IOD that a condition in an item tests, and is not one of the item's, is read
//! at the top level of the data set. Otherwise it is not known: an attribute of another level is
//! not in the data set or item, and its absence there says nothing. A condition about a module
//! of the IOD ("Required if Section C.10.5 is present") is about its presence: a Mandatory module
//! is present; a Conditional or User Option one is when it counts as present (above), is absent
//! when it does not but one of its top-level attributes is its own alone, and is not known
//! otherwise ([`condition`] has the forms read and the levels).
//!
//! When the Palette Color Lookup Table Module (PS3.3 §C.7.9) is present in the data set (as a
//! module condition reads its presence, above), its conditions for Red, Green and Blue Palette
//! Color Lookup Table Data (0028,1201-1203) take precedence over the Image Pixel Module's
//! (§C.7.9, first paragraph; §C.7.6.3). A policy of this validator then counts those three as
//! not required by the Image Pixel Module, no finding, rather than as not known, which would
//! report them twice; the Palette Color Lookup Table Module's own rows are checked as any other.
//! An image with segmented palettes (0028,1221-1223) alone is so not short of them.
//!
//! Of a data set read in part, what was not read is not absent ([`unread`]). Each level tells
//! from which tag on it may be unread by its mark ([`Dataset::unread_from`]); the top level also
//! by the tag the options say the reading stopped before
//! ([`ValidateOptions::stopped_before`](crate::validate::ValidateOptions::stopped_before)), the
//! lower of the two counting:
//! - an attribute at or after that tag that the level does not hold may be unread: its absence is
//!   not reported, whatever its type, and a condition that tests it is not known ([`condition`]
//!   has it at its levels);
//! - a sequence or encapsulated Pixel Data at or after a level's mark that the level does hold may
//!   have more items or fragments: that it has none is not reported, nor is what depends on how
//!   many it has. The items read, and every other element held, are checked as any other;
//! - a Conditional or User Option module one of whose own top-level attributes may be unread is not
//!   known to be absent, as a module condition reads it. What such a module's rows would allow,
//!   were it there, is not reported: [`Rule::TypeThreeEmptySequence`], and in items
//!   [`Rule::PresentConditionFalse`];
//! - where what was not read decides whether a macro is included ([`Truth::CutShort`]), its rows
//!   may not be those of what is there: no element is reported by them for what it holds.
//!
//! A repeating-group attribute, such as Overlay Rows `(60xx,0010)` (PS3.5 §7.6), is checked in
//! every group of the range that the data set holds an element of: a module of such attributes is
//! checked once per overlay. The range is the even groups 6000 to 601E (PS3.5 §7.6,
//! [`iod::Attribute::matches`]): an element of group 6020 is no overlay's.
//!
//! [`iod::Attribute::condition`]: crate::iod::Attribute::condition
//! [`iod::Inclusion::condition`]: crate::iod::Inclusion::condition
//! [`iod::Attribute::matches`]: crate::iod::Attribute::matches
//! [`iod::TypeOverride`]: crate::iod::TypeOverride

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::OnceLock;

use crate::core::{CharacterRepertoire, Tag, Vr};
use crate::dictionary::tags;
use crate::iod::{
    Attribute, AttributeType, Entry, Inclusion, Iod, Macro, Module, ModuleUse, Usage, ValueSet,
};
use crate::object::{DataElement, Dataset, split_values};

use crate::object::{PathStep, TagPath};
use crate::validate::collect::{AttributeKey, Collector};
use crate::validate::condition::{
    self, Context, FrameGroups, ItemPosition, ModuleRef, Modules, SequenceItems, Truth,
};
use crate::validate::enumerated::{self, Breach};
use crate::validate::finding::{Finding, Rule};
use crate::validate::{placement, unread};

/// How deep in sequence items the walk goes: as deep as the parser reads
/// (`dcmkit::parser::TokenReader::MAX_DEPTH`). Items nested deeper, which only a data set built in
/// memory can have, are not checked, so that the walk's recursion stays bounded.
const MAX_DEPTH: usize = 256;

/// The section of the Image Pixel Module (PS3.3 §C.7.6.3).
const IMAGE_PIXEL_MODULE: &str = "C.7.6.3";

/// The section of the Palette Color Lookup Table Module (PS3.3 §C.7.9), whose conditions for
/// [`PALETTE_DATA`] take precedence over the Image Pixel Module's when it is present.
const PALETTE_MODULE: &str = "C.7.9";

/// Red, Green and Blue Palette Color Lookup Table Data (PS3.3 §C.7.9).
const PALETTE_DATA: [Tag; 3] = [
    tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
];

/// Collects the findings about attribute and module presence in `dataset` against `iod`, until
/// `found` is full.
pub(in crate::validate) fn check(
    dataset: &Dataset<'_>,
    iod: &'static Iod,
    found: &mut Collector<'_>,
) {
    let listed = listed_by_modules(iod);
    let unread_from = found.unread_from(dataset);
    let modules = IodModules {
        iod,
        listed: &listed,
        root: dataset,
        unread_from,
    };
    let overridden = modules.overridden();
    let mut levels = HashMap::new();
    let mut empty = EmptySequences::default();
    let mut present = PresentAttributes::default();
    // The modules not walked that may be there all the same, unread.
    let mut unseen: Vec<&'static Module> = Vec::new();
    for row in iod.modules {
        if found.is_truncated() {
            return;
        }
        let module = row.module;
        let mut required_by = None;
        match row.usage {
            Usage::Mandatory => {}
            Usage::Conditional(condition) => {
                if !is_present(module, &listed, dataset) {
                    match modules.condition(condition) {
                        Truth::True => required_by = Some(condition),
                        Truth::False => {
                            if modules.may_be_there(module) {
                                unseen.push(module);
                            }
                            continue;
                        }
                        condition_holds @ (Truth::Unknown | Truth::CutShort) => {
                            let may_be_there = modules.may_be_there(module);
                            if may_be_there || condition_holds == Truth::CutShort {
                                unseen.push(module);
                            }
                            found.push(unverified(iod, module, condition, may_be_there));
                            continue;
                        }
                    }
                }
            }
            Usage::UserOption => {
                if !is_present(module, &listed, dataset) {
                    if modules.may_be_there(module) {
                        unseen.push(module);
                    }
                    continue;
                }
            }
        }
        for delta in group_deltas(module, dataset) {
            let mut walk = Walk {
                found: &mut *found,
                module,
                required_by,
                listed: &listed,
                root: dataset,
                modules: &modules,
                overridden: &overridden,
                levels: &mut levels,
                empty: &mut empty,
                present: &mut present,
                items: Vec::new(),
                pending: Vec::new(),
            };
            let scope = Scope {
                delta,
                from: None,
                uncertain: None,
                cut_short: false,
                optional: false,
                level: None,
            };
            walk.entries(module.entries, dataset, scope, &mut Vec::new());
            walk.flush_values();
        }
    }
    // Whether a row of a module not walked, which may be there unread, may describe what is at
    // `path`: it lists the attribute the path starts with.
    let unseen: HashSet<Tag> = unseen.into_iter().flat_map(top_level).collect();
    let may_be_described = |path: &[PathStep]| {
        path.first()
            .is_some_and(|step| unseen.contains(&listed_tag(step.tag)))
    };
    let forbidden = present.report(found, &may_be_described);
    empty.report(found, &forbidden, &may_be_described);
    outside(dataset, iod, &listed, found);
}

/// How many modules of `iod` list each attribute at their top level.
fn listed_by_modules(iod: &Iod) -> HashMap<Tag, usize> {
    let mut listed: HashMap<Tag, usize> = HashMap::new();
    for row in iod.modules {
        let tags: HashSet<Tag> = top_level(row.module).collect();
        for tag in tags {
            *listed.entry(tag).or_default() += 1;
        }
    }
    listed
}

/// The finding about `module`, a Conditional module of `iod` that does not count as present, whose
/// `condition` was not evaluated; it `may_be_there`, unread ([`IodModules::may_be_there`]).
fn unverified(iod: &Iod, module: &'static Module, condition: &str, may_be_there: bool) -> Finding {
    let absent = if may_be_there {
        "is absent or was not read"
    } else {
        "is absent"
    };
    let message = format!(
        "The {} (PS3.3 §{}), Conditional in the {}, {absent}; its condition was not evaluated: \
         {condition}",
        module.name, module.section, iod.name
    );
    Finding::new(Rule::UnverifiedModuleCondition, TagPath::root(), message).in_module(module)
}

/// The present sequences without items the walk met, by attribute, to report as
/// [`Rule::TypeThreeEmptySequence`] once every module is walked: only then is it known whether
/// every row that describes one at its level is Type 3.
#[derive(Default)]
struct EmptySequences {
    /// The sequences in the order first met.
    list: Vec<EmptySequence>,
    /// The index in `list` of each attribute's.
    by_key: HashMap<AttributeKey, usize>,
}

/// A present sequence without items, and the rows that describe it.
struct EmptySequence {
    key: AttributeKey,
    tag: Tag,
    /// The module and row of the first Type 3 row met, if any.
    row: Option<(&'static Module, &'static Attribute)>,
    path: Vec<PathStep>,
    /// Whether every row met that describes it is Type 3, or forbids it
    /// ([`Rule::PresentConditionFalse`]).
    all_type_three: bool,
}

impl EmptySequences {
    /// Reports the sequences all of whose rows met are Type 3 (PS3.5 §7.4.5), or forbid them,
    /// but for those `forbidden`, reported as [`Rule::PresentConditionFalse`]: there at all,
    /// whatever their items, and those at a path a row of a module not walked
    /// `may_describe`, which may allow them.
    fn report(
        self,
        found: &mut Collector<'_>,
        forbidden: &HashSet<AttributeKey>,
        may_describe: &dyn Fn(&[PathStep]) -> bool,
    ) {
        for sequence in self.list {
            if found.is_truncated() {
                return;
            }
            if !sequence.all_type_three
                || forbidden.contains(&sequence.key)
                || may_describe(&sequence.path)
            {
                continue;
            }
            let EmptySequence {
                key,
                tag,
                row: Some((module, attribute)),
                path,
                ..
            } = sequence
            else {
                continue;
            };
            found.attribute(
                key,
                Rule::TypeThreeEmptySequence,
                module,
                || {
                    format!(
                        "{}, Type {} in the {}, is a sequence without items: a Type 3 sequence \
                         may be absent, but not present with zero items",
                        describe(tag),
                        attribute.kind,
                        module.name
                    )
                },
                || path.into_iter().collect(),
            );
        }
    }
}

/// The present attributes the walk met that a row forbids, to report as
/// [`Rule::PresentConditionFalse`] once every module is walked: only then is it known whether
/// every row that describes one at its level forbids it.
#[derive(Default)]
struct PresentAttributes {
    /// The attributes a row forbids, in the order first met.
    list: Vec<Forbidden>,
    /// By the address of the data set or item an attribute is in, and its tag: the index in
    /// `list` of the attribute while every row met forbids it, `None` once a row allows it.
    /// Noted only of an attribute a row forbids, or that a conditional row of some table
    /// describes ([`may_be_forbidden`]): no row can forbid any other.
    by_place: HashMap<(usize, Tag), Option<usize>>,
}

/// A present attribute that the first row met that describes it forbids.
struct Forbidden {
    key: AttributeKey,
    tag: Tag,
    /// The module and row of the first row met that forbids it.
    module: &'static Module,
    attribute: &'static Attribute,
    path: Vec<PathStep>,
    /// Whether a row met allows it.
    allowed: bool,
}

impl PresentAttributes {
    /// Reports the attributes every row met forbids (PS3.5 §7.4.2, §7.4.4), and gives their
    /// keys; but for those in items at a path a row of a module not walked `may_describe`, which
    /// may allow them (at the top level, every module's rows were asked:
    /// [`Walk::allowed_at_top_level`]).
    fn report(
        self,
        found: &mut Collector<'_>,
        may_describe: &dyn Fn(&[PathStep]) -> bool,
    ) -> HashSet<AttributeKey> {
        let mut reported = HashSet::new();
        for forbidden in self.list {
            if found.is_truncated() {
                break;
            }
            if forbidden.allowed || (forbidden.path.len() > 1 && may_describe(&forbidden.path)) {
                continue;
            }
            let Forbidden {
                key,
                tag,
                module,
                attribute,
                path,
                ..
            } = forbidden;
            reported.insert(key);
            found.attribute(
                key,
                Rule::PresentConditionFalse,
                module,
                || {
                    let (clause, kind) = if attribute.kind == AttributeType::OneC {
                        ("§7.4.2", "1C")
                    } else {
                        ("§7.4.4", "2C")
                    };
                    format!(
                        "{}, Type {} in the {}, is present, but its condition does not hold: {}; \
                         a Type {kind} attribute whose condition is not met shall not be \
                         included (PS3.5 {clause})",
                        describe(tag),
                        attribute.kind,
                        module.name,
                        attribute.condition.unwrap_or_default()
                    )
                },
                || path.into_iter().collect(),
            );
        }
        reported
    }
}

/// Reports each standard attribute at the top level of `dataset` that no module of `iod` lists
/// at its top level, `listed` holding those the modules list ([`Rule::NotInIod`], PS3.4
/// §B.4.1).
///
/// Not reported: private data elements, Private Creators included (PS3.5 §7.8); Group Lengths
/// (PS3.5 §7.2); item and delimitation tags, group FFFE (PS3.5 §7.5); Data Set Trailing Padding
/// (FFFC,FFFC), the padding of a file rather than an attribute of a module; data elements of
/// group 0002, which PS3.10 §7.1 keeps out of the data set ([`Rule::FileMetaElementInDataset`]);
/// command elements, group 0000, which belong to a Command Set (PS3.7 §6.3) and are no attributes;
/// and tags the data dictionary does not know. A repeating-group attribute, such as Overlay Rows
/// `(6002,0010)`, is listed when its group's lowest tag is (PS3.5 §7.6).
fn outside(
    dataset: &Dataset<'_>,
    iod: &'static Iod,
    listed: &HashMap<Tag, usize>,
    found: &mut Collector<'_>,
) {
    for element in dataset {
        if found.is_truncated() {
            return;
        }
        let tag = element.tag;
        if tag.is_private()
            || tag.is_group_length()
            || tag.group == ITEM_GROUP
            || tag.group == placement::META_GROUP
            || tag.group == placement::COMMAND_GROUP
            || tag == tags::DATA_SET_TRAILING_PADDING
        {
            continue;
        }
        let Some(entry) = crate::dictionary::get(tag) else {
            continue;
        };
        let listed_as = listed_tag(tag);
        if listed.contains_key(&listed_as) {
            continue;
        }
        let elsewhere = match modules_listing(listed_as) {
            [] => {
                "no module of a composite IOD (PS3.3 Annex A) lists it at its top level".to_owned()
            }
            modules => {
                let mut names: Vec<String> = modules
                    .iter()
                    .take(MODULES_NAMED)
                    .map(|module| format!("the {} (PS3.3 §{})", module.name, module.section))
                    .collect();
                let more = modules.len().saturating_sub(MODULES_NAMED);
                if more > 0 {
                    names.push(format!(
                        "{more} more module{}",
                        if more == 1 { "" } else { "s" }
                    ));
                }
                let last = names.pop().unwrap_or_default();
                let names = if names.is_empty() {
                    last
                } else {
                    format!("{} and {last}", names.join(", "))
                };
                let verb = if modules.len() == 1 { "lists" } else { "list" };
                format!("of the modules of composite IODs (PS3.3 Annex A), {names} {verb} it")
            }
        };
        let retired = if entry.retired { ", retired," } else { "" };
        let message = format!(
            "{}{retired} is in no module of the {}: a Standard Extended Attribute; {elsewhere}",
            describe(tag),
            iod.name
        );
        found.push(Finding::new(Rule::NotInIod, TagPath::element(tag), message));
    }
}

/// The group of the item and delimitation tags (PS3.5 §7.5).
const ITEM_GROUP: u16 = 0xFFFE;

/// How many of the modules that list an attribute a [`Rule::NotInIod`] message names.
const MODULES_NAMED: usize = 3;

/// The modules of the tables, those of the composite IODs of PS3.3 Annex A
/// ([`iod::iods`]), that list `tag` at their top level (macro inclusions expanded), in the
/// order of the IODs and of their module tables. The other modules of PS3.3, such as those of
/// patients, visits and procedures (§C.2–§C.4) or of printing (§C.13), are not in the tables.
///
/// [`iod::iods`]: crate::iod::iods
fn modules_listing(tag: Tag) -> &'static [&'static Module] {
    static INDEX: OnceLock<HashMap<Tag, Vec<&'static Module>>> = OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let mut index: HashMap<Tag, Vec<&'static Module>> = HashMap::new();
        let mut seen: HashSet<&'static str> = HashSet::new();
        for iod in crate::iod::iods() {
            for row in iod.modules {
                let module = row.module;
                if !seen.insert(module.section) {
                    continue;
                }
                let tags: HashSet<Tag> = top_level(module).collect();
                for tag in tags {
                    index.entry(tag).or_default().push(module);
                }
            }
        }
        index
    });
    index.get(&tag).map_or(&[], Vec::as_slice)
}

/// The rows of the modules of an IOD whose Type a row of another module replaces
/// ([`crate::iod::TypeOverride`]), each by its module's section and its place in the module.
type Overridden = HashSet<(&'static str, &'static [Tag])>;

/// The walk of one module's table over a data set, whose elements borrow for `'d`.
struct Walk<'f, 'd, 'a, 'c> {
    found: &'f mut Collector<'c>,
    module: &'static Module,
    /// The condition of the Conditional module, when the module is walked because its condition
    /// holds although the data set does not hold it.
    required_by: Option<&'static str>,
    /// How many modules of the IOD list each attribute at their top level.
    listed: &'f HashMap<Tag, usize>,
    /// The top level of the data set.
    root: &'d Dataset<'a>,
    /// The IOD's modules in the data set.
    modules: &'f IodModules<'f, 'd, 'a>,
    /// The rows whose Type another module's replaces.
    overridden: &'f Overridden,
    /// The attributes of the levels of sequence items met, by the address and length of the
    /// rows of the level ([`level_tags`]).
    levels: &'f mut HashMap<(usize, usize), HashSet<Tag>>,
    /// The present sequences without items met, of every module walked.
    empty: &'f mut EmptySequences,
    /// The present attributes met, of every module walked, and the rows that forbid them.
    present: &'f mut PresentAttributes,
    /// The items the walk is in, outermost first: the sequence's tag, the item's index, the
    /// sequence's items, which the walk of each of its items shares, and the item's number in the
    /// collector once a finding, or a sequence without items, needed it.
    items: Vec<(Tag, usize, Rc<SequenceItems<'d, 'a>>, Option<u32>)>,
    /// The elements met whose rows have value lists, checked once the walk is done.
    pending: Vec<Pending<'d, 'a>>,
}

/// An element of the data set that a row with value lists describes.
struct Pending<'d, 'a> {
    key: AttributeKey,
    tag: Tag,
    element: &'d DataElement<'a>,
    lists: &'static [ValueSet],
    /// The macro whose row it is, `None` for the module's.
    from: Option<&'static Macro>,
    /// Whether the row is under an inclusion whose condition is not known.
    uncertain: bool,
    /// Whether it is under one that depends on what may be unread ([`Scope::cut_short`]).
    cut_short: bool,
    path: Vec<PathStep>,
}

impl<'d, 'a> Walk<'_, 'd, 'a, '_> {
    /// Checks `dataset`, the item that `self.items` leads to, against `entries`, the rows of
    /// `scope`; `included` holds the macros being expanded at this level, whose inclusion inside
    /// themselves is skipped.
    ///
    /// The condition of an inclusion is evaluated on `dataset` ([`Walk::truth`]): the macro of
    /// one that does not hold is skipped, its attributes' presence and values alike, unless the
    /// condition says the macro may be present otherwise, when its rows are checked as optional;
    /// the rows of one that is not known are checked as uncertain ([`attribute`](Self::attribute)),
    /// and so are those of every inclusion inside them ([`Scope::included`]).
    fn entries(
        &mut self,
        entries: &'static [Entry],
        dataset: &'d Dataset<'a>,
        scope: Scope,
        included: &mut Vec<&'static Macro>,
    ) {
        for entry in entries {
            if self.found.is_truncated() {
                return;
            }
            match entry {
                Entry::Attribute(attribute) => {
                    self.attribute(attribute, dataset, scope);
                }
                Entry::Include(inclusion) => {
                    let table = inclusion.table;
                    if included.contains(&table) {
                        continue;
                    }
                    let (holds, otherwise) = match inclusion.condition {
                        Some(condition) => self.truth(condition, dataset, scope.level, None),
                        None => (Truth::True, Truth::True),
                    };
                    let Some(inner) = scope.included(inclusion, holds, otherwise) else {
                        continue;
                    };
                    included.push(table);
                    self.entries(table.entries, dataset, inner, included);
                    included.pop();
                }
                // The rows that name no single attribute (`Entry::Any`, `Entry::Select`) are not
                // checked.
                _ => {}
            }
        }
    }

    /// What `condition` gives on `dataset`, the data set or item of the level `level` (`None`:
    /// the top level), and whether what it is about may be present where it does not hold
    /// ([`truth`]). An attribute it tests is read on `dataset` when it is one of the level's: of
    /// the item's rows, or at the top level of a module of the IOD; otherwise at the top level of
    /// the data set when it is at the top level of a module of the IOD. `row` is the tag of the
    /// attribute whose condition it is, `None` for an inclusion's.
    fn truth(
        &mut self,
        condition: &str,
        dataset: &Dataset<'_>,
        level: Option<&'static [Entry]>,
        row: Option<Tag>,
    ) -> (Truth, Truth) {
        self.in_context(dataset, level, row, |context| truth(condition, context))
    }

    /// Whether `condition`, of the attribute `row` present in `dataset`, the data set or item of
    /// the level `level`, forbids it there ([`condition::Condition::forbids_presence`], PS3.5
    /// §7.4.2, §7.4.4): true only where the condition is read and says so; never where it is not
    /// read, which says nothing.
    fn forbids(
        &mut self,
        condition: &str,
        dataset: &Dataset<'_>,
        level: Option<&'static [Entry]>,
        row: Tag,
    ) -> Truth {
        let Some(read) = condition::read(condition) else {
            return Truth::Unknown;
        };
        self.in_context(dataset, level, Some(row), |context| {
            read.forbids_presence(context)
        })
    }

    /// What `evaluate` gives in the context of a condition on `dataset`, the data set or item of
    /// the level `level` (`None`: the top level), of the attribute `row` (`None` for an
    /// inclusion's): see [`Walk::truth`].
    fn in_context<R>(
        &mut self,
        dataset: &Dataset<'_>,
        level: Option<&'static [Entry]>,
        row: Option<Tag>,
        evaluate: impl FnOnce(&Context<'_, '_>) -> R,
    ) -> R {
        let listed = self.listed;
        let is_top_level = |tag| listed.contains_key(&tag);
        // The walk is in the item that `dataset` is when it has a level of rows.
        let item =
            self.items
                .last()
                .filter(|_| level.is_some())
                .map(|(sequence, index, items, _)| ItemPosition {
                    sequence: *sequence,
                    index: *index,
                    items,
                });
        // Deferred (#375): the Functional Groups rows have no items yet, so the frame context is
        // not reached by the walk.
        let frame = self
            .items
            .first()
            .filter(|_| level.is_some())
            .and_then(|&(sequence, index, _, _)| frame_groups(self.root, sequence, index));
        let tags = level.map(|rows| {
            &*self
                .levels
                .entry((rows.as_ptr().addr(), rows.len()))
                .or_insert_with(|| level_tags(rows))
        });
        let is_of_level = |tag| tags.map_or_else(|| is_top_level(tag), |tags| tags.contains(&tag));
        let context = Context {
            here: dataset,
            is_of_level: &is_of_level,
            root: self.root,
            is_top_level: &is_top_level,
            modules: self.modules,
            named: &|name| match tags {
                Some(tags) => only_named(name, tags.iter().copied()),
                None => only_named(name, listed.keys().copied()),
            },
            item,
            frame,
            row,
            forbidding: false,
            stopped_before: self.modules.unread_from,
        };
        evaluate(&context)
    }

    /// Whether `tag`, a row of the Image Pixel Module at the top level, is one of the Palette
    /// Color Lookup Table Data whose conditions the Palette Color Lookup Table Module's take
    /// precedence over, that module being present (PS3.3 §C.7.9; see the module documentation):
    /// [`Truth::CutShort`] where that module may be unread.
    fn yields_to_palette_module(&self, tag: Tag) -> Truth {
        if self.module.section != IMAGE_PIXEL_MODULE
            || !self.items.is_empty()
            || !PALETTE_DATA.contains(&tag)
        {
            return Truth::False;
        }
        self.modules.present(ModuleRef::Section(PALETTE_MODULE))
    }

    /// Whether the attribute `tag`, absent from `dataset`, the data set or item the walk is in,
    /// may be there unread: by its mark, or at the top level by the tag the options give
    /// ([`IodModules::is_unread`]). Its absence is then not known.
    fn is_unread(&self, dataset: &Dataset<'_>, tag: Tag) -> bool {
        unread::may_hold(dataset, tag) || (self.items.is_empty() && self.modules.is_unread(tag))
    }

    /// What the condition of `attribute`, a row of `scope`, gives for the attribute `tag` of
    /// `dataset`: absent, whether it is required there ([`Walk::truth`]); present, whether it is
    /// forbidden there ([`Walk::forbids`]); for the other of the two, that nothing says so.
    fn conditions(
        &mut self,
        attribute: &'static Attribute,
        tag: Tag,
        dataset: &Dataset<'_>,
        scope: Scope,
    ) -> (Truth, Truth) {
        let element = dataset.get(tag);
        let yields = self.yields_to_palette_module(tag);
        let own = match (
            element,
            attribute.kind.is_conditional(),
            attribute.condition,
        ) {
            (None, true, _) if yields == Truth::True => Truth::False,
            (None, true, Some(condition)) => {
                let own = self
                    .truth(condition, dataset, scope.level, Some(attribute.tag))
                    .0;
                // Not required where the palette module is there, which may be unread.
                if yields == Truth::CutShort {
                    own.and(yields)
                } else {
                    own
                }
            }
            _ => Truth::Unknown,
        };
        // Present, a Type 1C or 2C attribute whose condition forbids it here; the Palette Color
        // Lookup Table Module's rows of the palette data take precedence over the Image Pixel
        // Module's, which so forbid nothing.
        let forbids = match (
            element,
            attribute.kind.is_conditional(),
            attribute.condition,
        ) {
            (Some(_), true, _) if yields == Truth::CutShort => Truth::CutShort,
            (Some(_), true, Some(condition)) if yields != Truth::True => {
                self.forbids(condition, dataset, scope.level, attribute.tag)
            }
            _ => Truth::False,
        };
        (own, forbids)
    }

    /// Whether the Type of the row of the attribute `tag`, as the tables give it, where the walk is,
    /// does not count, a row of another module replacing it.
    fn is_overridden(&self, tag: Tag) -> bool {
        !self.overridden.is_empty() && {
            let path: Vec<Tag> = self
                .items
                .iter()
                .map(|&(sequence, ..)| sequence)
                .chain(std::iter::once(tag))
                .collect();
            self.overridden
                .contains(&(self.module.section, path.as_slice()))
        }
    }

    /// Whether one module of the IOD alone describes the attribute `tag` where the walk is: lists it
    /// at its top level, or there the outermost sequence the walk is in. Empty, a Type 1C attribute
    /// of which it may be unread whether its condition forbids it is then at fault either way
    /// ([`Rule::TypeOneEmpty`] or [`Rule::PresentConditionFalse`]); otherwise a row of another
    /// module may allow it.
    fn is_described_once(&self, tag: Tag) -> bool {
        let outermost = self.items.first().map_or(tag, |&(sequence, ..)| sequence);
        self.listed.get(&listed_tag(outermost)) == Some(&1)
    }

    /// Checks one attribute of `dataset`, a row of `scope`: its presence, its values against
    /// the row's value lists, and the items of the sequence it is, if it is one.
    ///
    /// Absent, a Type 1C or 2C attribute is required as Type 1 or 2 when its condition holds
    /// ([`Walk::truth`]), and not when it does not; when it is not known, the attribute is an
    /// unverified condition. Under an inclusion whose condition is not known (`scope.uncertain`),
    /// an absent attribute is an unverified condition whatever its type, but for Type 3 and a
    /// conditional one whose own condition does not hold; in an optional macro
    /// (`scope.optional`), an absent attribute is no finding, nor is one that may be unread
    /// ([`Walk::is_unread`]), nor one whose Type another module's row replaces
    /// ([`Walk::is_overridden`]). Present, it is checked as any other, but that a sequence read in
    /// part has no item is no finding ([`unread::is_partial`]), nor is what depends on a condition
    /// that what was not read decides ([`Truth::CutShort`]): a Type 1C or 2C one whose own condition
    /// forbids it ([`Walk::forbids`]) is noted, to be reported if no other row allows it
    /// ([`Walk::present`]).
    fn attribute(&mut self, attribute: &'static Attribute, dataset: &'d Dataset<'a>, scope: Scope) {
        let tag = in_group(attribute.tag, scope.delta);
        let element = dataset.get(tag);
        let uncertain = scope.uncertain;
        let partial = element.is_some_and(|element| unread::is_partial(dataset, element));
        let (own, forbids) = self.conditions(attribute, tag, dataset, scope);
        // A row that may not apply, for what was not read, forbids nothing.
        let forbidden = forbids == Truth::True && !scope.cut_short;
        let overridden = self.is_overridden(attribute.tag);
        let rule = match (attribute.kind, element) {
            _ if overridden => None,
            (_, None) if scope.optional || self.is_unread(dataset, tag) => None,
            (AttributeType::OneC | AttributeType::TwoC, None) if own == Truth::False => None,
            (AttributeType::One, None) if uncertain.is_none() => Some(Rule::TypeOneAbsent),
            (AttributeType::Two, None) if uncertain.is_none() => Some(Rule::TypeTwoAbsent),
            (AttributeType::OneC, None) if uncertain.is_none() && own == Truth::True => {
                Some(Rule::TypeOneAbsent)
            }
            (AttributeType::TwoC, None) if uncertain.is_none() && own == Truth::True => {
                Some(Rule::TypeTwoAbsent)
            }
            (
                AttributeType::One | AttributeType::OneC | AttributeType::Two | AttributeType::TwoC,
                None,
            ) => Some(Rule::UnverifiedCondition),
            // A Type 1C attribute its condition forbids is reported for being there at all
            // (`Rule::PresentConditionFalse`), unless another row allows it.
            (AttributeType::One | AttributeType::OneC, Some(element))
                if !forbidden
                    && (forbids != Truth::CutShort || self.is_described_once(tag))
                    && !scope.cut_short
                    && !partial
                    && is_empty(element) =>
            {
                Some(Rule::TypeOneEmpty)
            }
            _ => None,
        };
        if let Some(rule) = rule {
            let key = (self.item_number(), tag);
            let module = self.module;
            let required_by = self.required_by.filter(|_| self.items.is_empty());
            let items = &self.items;
            let why = Why {
                uncertain,
                own,
                required_by,
            };
            self.found.attribute(
                key,
                rule,
                module,
                || message(module, rule, attribute, tag, element, why),
                || {
                    items
                        .iter()
                        .map(|&(sequence, index, _, _)| PathStep::item(sequence, index))
                        .chain(std::iter::once(PathStep::element(tag)))
                        .collect()
                },
            );
        }

        if let Some(element) = element {
            self.values(attribute, tag, element, scope);
            if !overridden {
                self.present(attribute, dataset, tag, forbidden);
            }
            if !overridden && !partial && element.items().is_some_and(<[_]>::is_empty) {
                self.empty_sequence(attribute, tag, forbidden, scope.cut_short);
            }
        }

        let Some(sequence) = element.and_then(DataElement::items) else {
            return;
        };
        if attribute.items.is_empty() || self.items.len() >= MAX_DEPTH {
            return;
        }
        let shared = Rc::new(SequenceItems::new(sequence, partial));
        for (index, item) in sequence.iter().enumerate() {
            if self.found.is_truncated() {
                return;
            }
            self.items.push((tag, index, Rc::clone(&shared), None));
            // Repeating groups are top-level; macros expanded around the sequence start over in
            // its items, where a recursive macro (the content tree of an SR) goes on. An item of
            // a sequence that is there is checked whatever the inclusion the sequence is in.
            let inner = Scope {
                delta: 0,
                from: scope.from,
                uncertain: None,
                cut_short: false,
                optional: false,
                level: Some(attribute.items),
            };
            self.entries(attribute.items, item, inner, &mut Vec::new());
            self.items.pop();
        }
    }

    /// Notes the sequence `tag`, present without items, that the row `attribute` describes, to
    /// report once every module is walked if every row met that describes it is Type 3
    /// ([`EmptySequences::report`]).
    /// A row that forbids the sequence (`forbidden`, [`Rule::PresentConditionFalse`]) allows no
    /// empty one either, and counts as Type 3 here. One that may not apply, for what was not read
    /// (`cut_short`, [`Scope::cut_short`]), may allow it, but is no ground to report it.
    fn empty_sequence(
        &mut self,
        attribute: &'static Attribute,
        tag: Tag,
        forbidden: bool,
        cut_short: bool,
    ) {
        let key = (self.item_number(), tag);
        let type_three = forbidden || attribute.kind == AttributeType::Three;
        let row = (attribute.kind == AttributeType::Three && !cut_short)
            .then_some((self.module, attribute));
        let empty = &mut *self.empty;
        if let Some(sequence) = empty
            .by_key
            .get(&key)
            .and_then(|&index| empty.list.get_mut(index))
        {
            sequence.all_type_three &= type_three;
            sequence.row = sequence.row.or(row);
            return;
        }
        let path = self
            .items
            .iter()
            .map(|&(sequence, index, _, _)| PathStep::item(sequence, index))
            .chain(std::iter::once(PathStep::element(tag)))
            .collect();
        empty.by_key.insert(key, empty.list.len());
        empty.list.push(EmptySequence {
            key,
            tag,
            row,
            path,
            all_type_three: type_three,
        });
    }

    /// Notes the attribute `tag`, present in `dataset`, that the row `attribute` describes, and
    /// whether the row forbids it there (`forbidden`, [`Walk::forbids`]), to report once every
    /// module is walked if every row that describes it at its level forbids it
    /// ([`PresentAttributes::report`]).
    ///
    /// A row that allows it is noted only where a row met before forbids it, or a conditional
    /// row of some table describes it ([`may_be_forbidden`]): of an attribute no row can forbid,
    /// nothing is noted. At the top level of the data set, every module of the IOD may allow it
    /// ([`Walk::allowed_at_top_level`]), whether the walk visits the module or not.
    fn present(
        &mut self,
        attribute: &'static Attribute,
        dataset: &Dataset<'_>,
        tag: Tag,
        forbidden: bool,
    ) {
        let place = (std::ptr::from_ref(dataset).addr(), tag);
        if !forbidden {
            if may_be_forbidden(attribute.tag) {
                let present = &mut *self.present;
                if let Some(Some(index)) = present.by_place.insert(place, None)
                    && let Some(forbidden) = present.list.get_mut(index)
                {
                    forbidden.allowed = true;
                }
            }
            return;
        }
        // Allowed by a row met before, or noted already.
        if self.present.by_place.contains_key(&place) {
            return;
        }
        if self.items.is_empty() && self.allowed_at_top_level(tag) {
            self.present.by_place.insert(place, None);
            return;
        }
        let key = (self.item_number(), tag);
        let present = &mut *self.present;
        let path = self
            .items
            .iter()
            .map(|&(sequence, index, _, _)| PathStep::item(sequence, index))
            .chain(std::iter::once(PathStep::element(tag)))
            .collect();
        present.by_place.insert(place, Some(present.list.len()));
        present.list.push(Forbidden {
            key,
            tag,
            module: self.module,
            attribute,
            path,
            allowed: false,
        });
    }

    /// Whether a row at the top level of a module of the IOD allows the attribute `tag` at the top
    /// level of the data set, macro inclusions expanded, whatever the module's usage and whether
    /// it counts as present: a Type 1, 2 or 3 row, or a Type 1C or 2C one whose condition does not
    /// forbid it there ([`Walk::forbids`]; the Image Pixel Module's rows of the palette data that
    /// yield to the Palette Color Lookup Table Module forbid nothing), but for a row whose Type
    /// another module's replaces. A policy of this validator:
    /// the module of a row that allows the attribute may be the one it is there for, though the
    /// data set holds nothing else of it.
    fn allowed_at_top_level(&mut self, tag: Tag) -> bool {
        let iod = self.modules.iod;
        let root = self.root;
        let palette = PALETTE_DATA.contains(&tag)
            && matches!(
                self.modules.present(ModuleRef::Section(PALETTE_MODULE)),
                Truth::True | Truth::CutShort
            );
        for row in iod.modules {
            for attribute in top_level_attributes(row.module).filter(|row| row.matches(tag)) {
                if self
                    .overridden
                    .contains(&(row.module.section, [attribute.tag].as_slice()))
                {
                    continue;
                }
                let allows = match (attribute.kind.is_conditional(), attribute.condition) {
                    (true, Some(_)) if palette && row.module.section == IMAGE_PIXEL_MODULE => true,
                    (true, Some(condition)) => {
                        self.forbids(condition, root, None, attribute.tag) != Truth::True
                    }
                    _ => true,
                };
                if allows {
                    return true;
                }
            }
        }
        false
    }

    /// Keeps `element`, the attribute `attribute` at `tag`, a row of `scope`, to check its
    /// values against the row's lists once the walk is done ([`flush_values`](Self::flush_values)).
    fn values(
        &mut self,
        attribute: &'static Attribute,
        tag: Tag,
        element: &'d DataElement<'a>,
        scope: Scope,
    ) {
        if attribute.values.is_empty() {
            return;
        }
        let key = (self.item_number(), tag);
        let path = self
            .items
            .iter()
            .map(|&(sequence, index, _, _)| PathStep::item(sequence, index))
            .chain(std::iter::once(PathStep::element(tag)))
            .collect();
        self.pending.push(Pending {
            key,
            tag,
            element,
            lists: attribute.values,
            from: scope.from,
            uncertain: scope.uncertain.is_some(),
            cut_short: scope.cut_short,
            path,
        });
    }

    /// Checks the values of the elements kept by [`values`](Self::values) (REQ-VAL-0006).
    ///
    /// A row the walk met under inclusions that hold applies: each rule its lists' breach is
    /// reported. Rows under an inclusion whose condition is not known may not apply, and may be
    /// alternatives, one of which does: of the macros of the value types of an SR content item
    /// whose Value Type (0040,A040) is not known (PS3.3 Table C.17-5), the 2D and the 3D Spatial
    /// Coordinates Macros both describe Graphic Type (0070,0023). Of an element that such rows
    /// describe in the same data set or item, a rule is reported only if the values breach it
    /// against the lists of each, about the first; and about none of those that what was not read
    /// decides ([`Scope::cut_short`]), which alone are no ground to report it.
    fn flush_values(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        // The rows of each element, grouped in one pass, in the order the elements were met.
        let mut groups: Vec<(AttributeKey, Vec<&Pending<'_, '_>>)> = Vec::new();
        let mut by_key: HashMap<AttributeKey, usize> = HashMap::new();
        for entry in &pending {
            let index = *by_key.entry(entry.key).or_insert_with(|| {
                groups.push((entry.key, Vec::new()));
                groups.len() - 1
            });
            if let Some((_, rows)) = groups.get_mut(index) {
                rows.push(entry);
            }
        }
        for (key, rows) in groups {
            let (uncertain, certain): (Vec<&Pending<'_, '_>>, Vec<&Pending<'_, '_>>) =
                rows.into_iter().partition(|row| row.uncertain);
            for row in certain {
                for breach in self.breaches(row) {
                    self.report(key, row, &breach);
                }
            }
            let Some(about) = uncertain.iter().position(|row| !row.cut_short) else {
                continue;
            };
            let breaches: Vec<Vec<Breach>> =
                uncertain.iter().map(|row| self.breaches(row)).collect();
            let (Some(first), Some(row)) = (breaches.get(about), uncertain.get(about)) else {
                continue;
            };
            for breach in first {
                if breaches
                    .iter()
                    .all(|other| other.iter().any(|b| b.rule == breach.rule))
                {
                    self.report(key, row, breach);
                }
            }
        }
    }

    /// The breaches of the values of `row`'s element of its lists.
    fn breaches(&self, row: &Pending<'_, '_>) -> Vec<Breach> {
        let owner = match row.from {
            Some(table) => format!("the {} (PS3.3 Table {})", table.name, table.table),
            None => format!("the {} (PS3.3 §{})", self.module.name, self.module.section),
        };
        enumerated::breaches(row.tag, row.element, row.lists, &owner)
    }

    /// Reports `breach`, of the element of `row` at `key`.
    fn report(&mut self, key: AttributeKey, row: &Pending<'_, '_>, breach: &Breach) {
        let what = describe(row.tag);
        self.found.value(
            key,
            breach.rule,
            self.module,
            || match breach.count {
                0 | 1 => format!("{what}: {}", breach.message),
                2 => format!("{what}: {}; and 1 more value", breach.message),
                more => format!("{what}: {}; and {} more values", breach.message, more - 1),
            },
            || row.path.iter().copied().collect(),
        );
    }

    /// The collector's number of the item the walk is in, `None` at the top level: each item of
    /// the chain is numbered once, the first time a finding, or a sequence without items, is in
    /// it or below it.
    fn item_number(&mut self) -> Option<u32> {
        let mut parent = None;
        for (sequence, index, _, number) in &mut self.items {
            let item = *number.get_or_insert_with(|| self.found.item(parent, *sequence, *index));
            parent = Some(item);
        }
        parent
    }
}

/// The functional groups of the frame an item of the top-level sequence `sequence`, at `index`,
/// is of, if `sequence` is the Shared or the Per-Frame Functional Groups Sequence (PS3.3
/// §C.7.6.16.1.1): the frame's own item of the per-frame sequence, and the one item of the shared
/// sequence, where it has one. `None` too where the shared sequence, or an item more of it, may be
/// unread.
fn frame_groups<'d, 'a>(
    root: &'d Dataset<'a>,
    sequence: Tag,
    index: usize,
) -> Option<FrameGroups<'d, 'a>> {
    let shared = root.get(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE);
    let cut_short = shared.map_or_else(
        || unread::may_hold(root, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE),
        |element| unread::is_partial(root, element),
    );
    if cut_short {
        return None;
    }
    let shared = match shared.and_then(DataElement::items) {
        Some([item]) => Some(item),
        _ => None,
    };
    match sequence {
        tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE => Some(FrameGroups {
            per_frame: None,
            shared,
        }),
        tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE => Some(FrameGroups {
            per_frame: Some(
                root.get(sequence)
                    .and_then(DataElement::items)
                    .and_then(|items| items.get(index))?,
            ),
            shared,
        }),
        _ => None,
    }
}

/// Where the walk is in a module's table.
#[derive(Debug, Clone, Copy)]
struct Scope {
    /// What is added to the group of repeating-group attributes.
    delta: u16,
    /// The macro whose rows these are, `None` for the module's.
    from: Option<&'static Macro>,
    /// The innermost inclusion around the rows of which it is not known whether its condition
    /// holds, or, where it does not, whether its macro may be present all the same, if any.
    uncertain: Option<&'static Inclusion>,
    /// Whether an inclusion around the rows is not known to apply because what decides it may be
    /// unread ([`Truth::CutShort`]): the whole data set may tell that the rows do not apply.
    cut_short: bool,
    /// Whether the rows are of a macro whose condition does not hold, but that may be present
    /// otherwise, or may for all that is known: an absent attribute of it is no finding.
    optional: bool,
    /// The rows of the sequence items the rows are in, `None` at the top level.
    level: Option<&'static [Entry]>,
}

impl Scope {
    /// The scope of the rows of the macro that `inclusion`, one of these rows, includes: `holds`
    /// is what its condition gives, and `otherwise` whether the macro may be present where that
    /// is false ([`truth`]). `None` where it may not, its rows then not being checked. Where the
    /// condition does not hold, an absent attribute of the macro is no finding; and where it is
    /// not known whether the macro may be there all the same, its rows are uncertain, as they may
    /// not be those of what is there.
    fn included(
        self,
        inclusion: &'static Inclusion,
        holds: Truth,
        otherwise: Truth,
    ) -> Option<Self> {
        let (optional, uncertain) = match (holds, otherwise) {
            (Truth::True, _) => (false, false),
            (Truth::False, Truth::False) => return None,
            (Truth::False, Truth::True) => (true, false),
            (Truth::False, Truth::Unknown | Truth::CutShort) => (true, true),
            (Truth::Unknown | Truth::CutShort, _) => (false, true),
        };
        Some(Self {
            from: Some(inclusion.table),
            cut_short: self.cut_short
                || holds == Truth::CutShort
                || (holds == Truth::False && otherwise == Truth::CutShort),
            optional: self.optional || optional,
            uncertain: if uncertain {
                Some(inclusion)
            } else {
                self.uncertain
            },
            ..self
        })
    }
}

/// Why an attribute's absence is reported, for its message.
#[derive(Debug, Clone, Copy)]
struct Why {
    /// The inclusion around the attribute whose condition is not known, if any.
    uncertain: Option<&'static Inclusion>,
    /// What the attribute's own condition gave, unknown for one without.
    own: Truth,
    /// The condition of the Conditional module the attribute is at the top level of, when the
    /// module is checked because its condition holds.
    required_by: Option<&'static str>,
}

/// What `condition` gives in `context`, and whether what it is about may be present where it does
/// not hold ([`condition::Condition::may_be_present_otherwise`]), by its text
/// ([`condition::read`]): unknown when it is of no form the evaluator reads,
/// or an attribute it tests is of no level the context knows, so that an attribute of another
/// level, which the data set or item does not hold, is not taken for absent.
fn truth(condition: &str, context: &Context<'_, '_>) -> (Truth, Truth) {
    match condition::read(condition) {
        Some(read) => (
            read.evaluate(context),
            read.may_be_present_otherwise(context),
        ),
        None => (Truth::Unknown, Truth::Unknown),
    }
}

/// The modules of an IOD in a data set, as conditions name them ([`Modules`]).
struct IodModules<'x, 'd, 'a> {
    iod: &'static Iod,
    /// How many modules of the IOD list each attribute at their top level.
    listed: &'x HashMap<Tag, usize>,
    /// The top level of the data set.
    root: &'d Dataset<'a>,
    /// The tag from which on the top level of the data set may be unread, if any
    /// ([`unread::top_level`]).
    unread_from: Option<Tag>,
}

impl IodModules<'_, '_, '_> {
    /// What `condition`, of a Conditional module of the IOD, gives on the data set.
    fn condition(&self, condition: &str) -> Truth {
        let is_top_level = |tag| self.listed.contains_key(&tag);
        let context = Context {
            here: self.root,
            is_of_level: &is_top_level,
            root: self.root,
            is_top_level: &is_top_level,
            modules: self,
            named: &|name| only_named(name, self.listed.keys().copied()),
            item: None,
            frame: None,
            row: None,
            forbidding: false,
            stopped_before: self.unread_from,
        };
        truth(condition, &context).0
    }

    /// The rows whose Type a row of another module of the IOD replaces, that other module being
    /// checked: Mandatory, present ([`is_present`]), or Conditional with a condition that holds. A
    /// module that is not checked, or not known to be, replaces nothing: its rows are not asked.
    fn overridden(&self) -> Overridden {
        let mut overridden = Overridden::new();
        for row in self.iod.modules {
            let module = row.module;
            if module.type_overrides.is_empty() {
                continue;
            }
            let is_checked = match row.usage {
                Usage::Mandatory => true,
                Usage::UserOption => is_present(module, self.listed, self.root),
                Usage::Conditional(condition) => {
                    is_present(module, self.listed, self.root)
                        || self.condition(condition) == Truth::True
                }
            };
            if is_checked {
                overridden.extend(module.type_overrides.iter().flat_map(|found| {
                    found
                        .modules
                        .iter()
                        .map(|&section| (section, found.attribute))
                }));
            }
        }
        overridden
    }

    /// Whether the attribute `tag`, absent from the top level of the data set, may be there
    /// unread: it is at or after the tag from which on that may be.
    fn is_unread(&self, tag: Tag) -> bool {
        unread::reaches(self.unread_from, tag)
    }

    /// Whether the attribute `attribute`, a row at the top level of a module, may be in the data
    /// set unread. A repeating-group attribute (PS3.5 §7.6) is taken at the highest tag its
    /// pattern may stand for, the digits `xx` of its group or element all ones: an upper bound
    /// of its range, which errs towards not known.
    fn may_be_unread(&self, attribute: &Attribute) -> bool {
        let tag = attribute.tag;
        let highest = if is_repeating(tag) {
            Tag::new(tag.group | 0x00FF, tag.element | 0x00FF)
        } else {
            tag
        };
        self.is_unread(highest)
    }

    /// Whether `module`, which does not count as present ([`is_present`]), may be there unread: an
    /// attribute of those it alone lists may be, or, where it has none of its own, any it lists.
    fn may_be_there(&self, module: &'static Module) -> bool {
        let mut own = top_level_attributes(module)
            .filter(|attribute| self.listed.get(&attribute.tag) == Some(&1))
            .peekable();
        if own.peek().is_some() {
            own.any(|attribute| self.may_be_unread(attribute))
        } else {
            top_level_attributes(module).any(|attribute| self.may_be_unread(attribute))
        }
    }

    /// The IOD's row of `module`: by section, or by name, whatever the case of its letters.
    fn find(&self, module: ModuleRef<'_>) -> Option<&'static ModuleUse> {
        self.iod.modules.iter().find(|row| match module {
            ModuleRef::Section(section) => row.module.section == section,
            ModuleRef::Name(name) => row.module.name.eq_ignore_ascii_case(name),
        })
    }
}

impl Modules for IodModules<'_, '_, '_> {
    /// A Mandatory module is present; a Conditional or User Option one is when it counts as
    /// present ([`is_present`]), and is absent when one of its top-level attributes is its own
    /// alone, unless one such may be in the data set unread ([`IodModules::may_be_unread`]),
    /// [`Truth::CutShort`]; otherwise, and for a module the IOD does
    /// not have, it is not known.
    fn present(&self, module: ModuleRef<'_>) -> Truth {
        let Some(row) = self.find(module) else {
            return Truth::Unknown;
        };
        if row.usage == Usage::Mandatory || is_present(row.module, self.listed, self.root) {
            return Truth::True;
        }
        let mut own = top_level_attributes(row.module)
            .filter(|attribute| self.listed.get(&attribute.tag) == Some(&1))
            .peekable();
        if own.peek().is_none() {
            return Truth::Unknown;
        }
        if own.any(|attribute| self.may_be_unread(attribute)) {
            Truth::CutShort
        } else {
            Truth::False
        }
    }

    fn lists(&self, module: ModuleRef<'_>, tag: Tag) -> bool {
        self.find(module)
            .is_some_and(|row| top_level(row.module).any(|listed| listed == tag))
    }
}

/// The attributes of the level whose rows are `rows`: those rows', with macro inclusions
/// expanded, but not those of sequence items.
fn level_tags(rows: &'static [Entry]) -> HashSet<Tag> {
    fn walk(rows: &'static [Entry], seen: &mut Vec<&'static Macro>, tags: &mut HashSet<Tag>) {
        for row in rows {
            match row {
                Entry::Attribute(attribute) => {
                    tags.insert(attribute.tag);
                }
                Entry::Include(inclusion) if !seen.contains(&inclusion.table) => {
                    seen.push(inclusion.table);
                    walk(inclusion.table.entries, seen, tags);
                }
                // An inclusion met before; the rows that name no single attribute
                // (`Entry::Any`, `Entry::Select`) name no tag of the level.
                _ => {}
            }
        }
    }
    let mut tags = HashSet::new();
    walk(rows, &mut Vec::new(), &mut tags);
    tags
}

/// The tag of the one of `tags` whose name in the data dictionary is `name`, for a condition that
/// names an attribute without its tag: `None` if none is, or more than one. An attribute of a
/// repeating group (the overlays `60xx`, PS3.5 §7.6) is never the one: its group is not known.
fn only_named(name: &str, tags: impl Iterator<Item = Tag>) -> Option<Tag> {
    let mut named = tags.filter(|&tag| {
        crate::dictionary::get(tag).is_some_and(|e| !e.is_repeating() && e.name == name)
    });
    let first = named.next()?;
    named.next().is_none().then_some(first)
}

/// The message of a finding of `rule` about `attribute` of `module`, at `tag`.
fn message(
    module: &Module,
    rule: Rule,
    attribute: &Attribute,
    tag: Tag,
    element: Option<&DataElement<'_>>,
    why: Why,
) -> String {
    let what = format!(
        "{}, Type {} in the {},",
        describe(tag),
        attribute.kind,
        module.name
    );
    match rule {
        Rule::TypeOneEmpty => {
            let empty = element
                .and_then(emptiness)
                .unwrap_or("is present without a value");
            if attribute.kind == AttributeType::OneC {
                format!("{what} {empty}: a Type 1C attribute, when present, needs a value")
            } else {
                format!("{what} {empty}")
            }
        }
        Rule::UnverifiedCondition => match (why.uncertain, attribute.condition) {
            (Some(inclusion), own) => {
                let table = inclusion.table;
                let condition = inclusion.condition.unwrap_or_default();
                let own = own.map_or_else(String::new, |own| match why.own {
                    Truth::True => format!(" Its own condition holds: {own}"),
                    _ => format!(" Its own condition was not evaluated: {own}"),
                });
                format!(
                    "{what} is absent; the {} (PS3.3 Table {}) is included under a condition \
                     not known to hold: {condition}{own}",
                    table.name, table.table
                )
            }
            (None, Some(condition)) => {
                format!("{what} is absent; its condition was not evaluated: {condition}")
            }
            (None, None) => format!(
                "{what} is absent; its condition, which the tables do not give, was not \
                 evaluated"
            ),
        },
        _ => {
            let own = attribute
                .condition
                .filter(|_| why.own == Truth::True)
                .map_or_else(String::new, |own| format!("; its condition holds: {own}"));
            let module = why.required_by.map_or_else(String::new, |condition| {
                format!("; the module is required, its condition holding: {condition}")
            });
            format!("{what} is absent{own}{module}")
        }
    }
}

/// The attribute's name and tag, e.g. `"Patient's Name (0010,0010)"`, or the tag alone.
fn describe(tag: Tag) -> String {
    match crate::dictionary::get(tag).filter(|entry| !entry.name.is_empty()) {
        Some(entry) => format!("{} {tag}", entry.name),
        None => tag.to_string(),
    }
}

/// Whether a present element has no value ([`emptiness`]).
fn is_empty(element: &DataElement<'_>) -> bool {
    emptiness(element).is_some()
}

/// How a present element has no value, for a message, or `None` if it has one (PS3.5 §7.4.1
/// and its notes): zero length; a sequence without items; or a character string of padding
/// alone, of value delimiters (`\`) alone, or, for a PN, of component and component group
/// delimiters (`^`, `=`) and spaces alone. The length of a value left unread counts, its bytes
/// not being known.
///
/// Padding is what [`split_values`] strips: trailing SPACEs, and for UI NULL. NULL at the end of
/// a value field of another VR counts as padding too: an ACR-NEMA form the value checks report
/// as [`Rule::LegacyForm`] and otherwise treat as the standard's.
pub(in crate::validate) fn emptiness(element: &DataElement<'_>) -> Option<&'static str> {
    if let Some(items) = element.items() {
        return items.is_empty().then_some("is a sequence without items");
    }
    if element.value_len() == 0 {
        return Some("is present with zero length");
    }
    let vr = element.vr;
    let bytes = element.value_bytes()?;
    if vr.repertoire() == CharacterRepertoire::NotApplicable {
        return None;
    }
    let end = bytes
        .iter()
        .rposition(|&byte| byte != 0 && byte != b' ')
        .map_or(0, |at| at + 1);
    let field = bytes.get(..end).unwrap_or(bytes);
    let values = split_values(vr, field)?;
    if values.is_empty() {
        return Some(if field.contains(&b'\\') {
            "has value delimiters (\\) alone, which is no value (PS3.5 §6.4)"
        } else {
            "has padding alone, which is no value"
        });
    }
    // Delimiters and spaces are ASCII, which is the same in every character set: a value of
    // them alone has no byte of a multi-byte character.
    let delimiters_alone =
        |value: &[u8]| value.iter().all(|&byte| matches!(byte, b'^' | b'=' | b' '));
    (vr == Vr::Pn && values.iter().all(|value| delimiters_alone(value)))
        .then_some("has PN component and component group delimiters (^, =) alone, which is no name")
}

/// Whether `tag` is the lowest tag of a repeating group, as the tables give such an attribute
/// (`(6000,0010)` for Overlay Rows `(60xx,0010)`).
fn is_repeating(tag: Tag) -> bool {
    crate::dictionary::get(tag).is_some_and(|entry| entry.is_repeating() && entry.tag == tag)
}

/// The tag the tables list the attribute `tag` by: for one of a repeating group the group's lowest
/// (`(6000,0010)` for `(6002,0010)`), else its own.
fn listed_tag(tag: Tag) -> Tag {
    crate::dictionary::get(tag)
        .filter(|entry| entry.is_repeating())
        .map_or(tag, |entry| entry.tag)
}

/// `tag` moved `delta` groups up if it is the lowest tag of a repeating group, else `tag`.
fn in_group(tag: Tag, delta: u16) -> Tag {
    if delta == 0 || !is_repeating(tag) {
        return tag;
    }
    tag.group
        .checked_add(delta)
        .map_or(tag, |group| Tag::new(group, tag.element))
}

/// The group offsets to check the module at: one per repeating group of its attributes that the
/// data set holds an element of, e.g. `0` and `2` for overlays in groups 6000 and 6002; `0` alone
/// for a module without repeating-group attributes, or none of them present.
fn group_deltas(module: &'static Module, dataset: &Dataset<'_>) -> BTreeSet<u16> {
    let patterns: Vec<&'static Attribute> = module
        .flatten()
        .filter(|flat| flat.depth == 0 && is_repeating(flat.attribute.tag))
        .map(|flat| flat.attribute)
        .collect();
    let mut deltas: BTreeSet<u16> = if patterns.is_empty() {
        BTreeSet::new()
    } else {
        dataset
            .iter()
            .filter_map(|element| {
                patterns
                    .iter()
                    .find(|attribute| attribute.matches(element.tag))
                    .map(|attribute| element.tag.group.wrapping_sub(attribute.tag.group))
            })
            .collect()
    };
    if deltas.is_empty() {
        deltas.insert(0);
    }
    deltas
}

/// The tags of the attributes at the top level of `module`, macro inclusions expanded.
fn top_level(module: &'static Module) -> impl Iterator<Item = Tag> {
    top_level_attributes(module).map(|attribute| attribute.tag)
}

/// Whether a Type 1C or 2C row with a condition, of any table of the IODs, describes the
/// attribute `tag` (a repeating-group attribute by its tag as the tables list it): a row of a
/// module or macro, of the items of a sequence, or of a macro a value selects. Only such an
/// attribute can a row forbid ([`Walk::present`]). The tables are read once.
fn may_be_forbidden(tag: Tag) -> bool {
    static TAGS: OnceLock<HashSet<Tag>> = OnceLock::new();
    TAGS.get_or_init(|| {
        let mut tags = HashSet::new();
        let mut seen = HashSet::new();
        for iod in crate::iod::iods() {
            for row in iod.modules {
                conditional_rows(row.module.entries, &mut seen, &mut tags);
            }
        }
        tags
    })
    .contains(&tag)
}

/// Adds to `tags` the tags of the Type 1C and 2C rows with a condition of the table `entries`,
/// its inclusions, items and selections included: each table once, `seen` holding the addresses
/// of those read, so that a macro that includes itself ends.
fn conditional_rows(entries: &'static [Entry], seen: &mut HashSet<usize>, tags: &mut HashSet<Tag>) {
    if entries.is_empty() || !seen.insert(entries.as_ptr().addr()) {
        return;
    }
    for entry in entries {
        match entry {
            Entry::Attribute(attribute) => {
                if attribute.kind.is_conditional() && attribute.condition.is_some() {
                    tags.insert(attribute.tag);
                }
                conditional_rows(attribute.items, seen, tags);
            }
            Entry::Include(inclusion) => conditional_rows(inclusion.table.entries, seen, tags),
            Entry::Select(selection) => {
                for case in selection.cases {
                    conditional_rows(case.table.entries, seen, tags);
                }
            }
            _ => {}
        }
    }
}

/// The attributes at the top level of `module`, macro inclusions expanded.
fn top_level_attributes(module: &'static Module) -> impl Iterator<Item = &'static Attribute> {
    module
        .flatten()
        .filter(|flat| flat.depth == 0)
        .map(|flat| flat.attribute)
}

/// Whether `dataset` holds `attribute`: for a repeating-group attribute, in any group of its
/// range ([`Attribute::matches`]).
fn holds(dataset: &Dataset<'_>, attribute: &Attribute) -> bool {
    if is_repeating(attribute.tag) {
        dataset.iter().any(|element| attribute.matches(element.tag))
    } else {
        dataset.get(attribute.tag).is_some()
    }
}

/// Whether the module counts as present in `dataset` (see the module documentation):
/// `listed` holds how many modules of the IOD list each attribute at their top level: the module
/// counts by the attributes it alone lists.
fn is_present(
    module: &'static Module,
    listed: &HashMap<Tag, usize>,
    dataset: &Dataset<'_>,
) -> bool {
    top_level_attributes(module)
        .filter(|attribute| listed.get(&attribute.tag) == Some(&1))
        .any(|attribute| holds(dataset, attribute))
}

#[cfg(test)]
mod tests {
    use crate::dictionary::tags;

    use super::*;

    /// What `condition` gives on `dataset`, at the top level of the CT Image IOD, which lists
    /// Modality (0008,0060) there, if `known`; or else on a level that lists no attribute, in an
    /// IOD that lists none at its top level.
    fn on_ct(condition: &str, dataset: &Dataset<'_>, known: bool) -> (Truth, Truth) {
        on_ct_read_before(condition, dataset, known, None)
    }

    /// [`on_ct`], the reading of `dataset` having stopped before `stopped_before`, if given.
    fn on_ct_read_before(
        condition: &str,
        dataset: &Dataset<'_>,
        known: bool,
        stopped_before: Option<Tag>,
    ) -> (Truth, Truth) {
        let iod = crate::iod::iod_for_sop_class(crate::dictionary::uids::CT_IMAGE_STORAGE)
            .expect("the CT Image IOD");
        let listed = listed_by_modules(iod);
        let modules = IodModules {
            iod,
            listed: &listed,
            root: dataset,
            unread_from: stopped_before,
        };
        let is_top_level = |tag| known && listed.contains_key(&tag);
        let context = Context {
            here: dataset,
            is_of_level: &is_top_level,
            root: dataset,
            is_top_level: &is_top_level,
            modules: &modules,
            named: &|name| only_named(name, listed.keys().copied().filter(|_| known)),
            item: None,
            frame: None,
            row: None,
            forbidding: false,
            stopped_before,
        };
        truth(condition, &context)
    }

    #[test]
    fn a_condition_on_an_attribute_the_reading_stopped_before_is_unknown() {
        // Covers: REQ-VAL-0003
        let condition = "Required if Modality (0008,0060) is not present.";
        let empty = Dataset::new();
        let read_before =
            |dataset: &Dataset<'_>, tag| on_ct_read_before(condition, dataset, true, Some(tag)).0;
        assert_eq!(on_ct(condition, &empty, true).0, Truth::True);
        // At or after the tag the reading stopped before, absent: it may be there unread.
        assert_eq!(read_before(&empty, tags::MODALITY), Truth::CutShort);
        assert_eq!(read_before(&empty, tags::SOP_CLASS_UID), Truth::CutShort);
        // Before it: read, and absent.
        assert_eq!(read_before(&empty, tags::MODALITIES_IN_STUDY), Truth::True);
        // Present at or after it: read all the same.
        let mut modality = Dataset::new();
        modality.insert(DataElement::bytes(tags::MODALITY, Vr::Cs, b"CT".to_vec()));
        assert_eq!(read_before(&modality, tags::MODALITY), Truth::False);
    }

    #[test]
    fn a_module_of_attributes_the_reading_stopped_before_is_not_known_absent() {
        // Covers: REQ-VAL-0003
        // The Contrast/Bolus Module (C.7.6.4) of the CT Image IOD has attributes of its own
        // alone, of group 0018.
        let condition = "Required if Section C.7.6.4 is present.";
        let empty = Dataset::new();
        let read_before = |tag| on_ct_read_before(condition, &empty, true, Some(tag)).0;
        assert_eq!(on_ct(condition, &empty, true).0, Truth::False);
        assert_eq!(read_before(tags::CONTRAST_BOLUS_AGENT), Truth::CutShort);
        assert_eq!(read_before(tags::PATIENT_NAME), Truth::CutShort);
        // Every attribute of its own read: absent.
        assert_eq!(read_before(tags::PIXEL_DATA), Truth::False);
        // The Overlay Plane Module (C.9.2), a User Option of the CT Image IOD, has attributes of
        // repeating groups alone (60xx, PS3.5 §7.6): stopped before the lowest of the range, an
        // overlay of any group may be unread; stopped after the whole range, none is.
        let overlay = "Required if Section C.9.2 is present.";
        let overlay_read_before = |tag| on_ct_read_before(overlay, &empty, true, Some(tag)).0;
        assert_eq!(on_ct(overlay, &empty, true).0, Truth::False);
        assert_eq!(overlay_read_before(tags::OVERLAY_ROWS), Truth::CutShort);
        // Stopped inside the range, above the tables' lowest tag: an overlay of group 6002 may
        // still be unread.
        assert_eq!(
            overlay_read_before(Tag::new(0x6002, 0x0010)),
            Truth::CutShort
        );
        assert_eq!(overlay_read_before(tags::PIXEL_DATA), Truth::False);
        // Present before the tag: present.
        let mut bolus = Dataset::new();
        bolus.insert(DataElement::bytes(
            tags::CONTRAST_BOLUS_AGENT,
            Vr::Lo,
            b"IODINE".to_vec(),
        ));
        assert_eq!(
            on_ct_read_before(condition, &bolus, true, Some(tags::PIXEL_DATA)).0,
            Truth::True
        );
    }

    #[test]
    fn a_name_without_a_tag_is_the_one_attribute_of_the_level_of_that_name() {
        // Covers: REQ-VAL-0003
        let level = [tags::MODALITY, tags::ROWS, tags::COLUMNS];
        assert_eq!(
            only_named("Modality", level.into_iter()),
            Some(tags::MODALITY)
        );
        // None of the level.
        assert_eq!(only_named("Number of Frames", level.into_iter()), None);
        assert_eq!(only_named("", level.into_iter()), None);
        // Another case, or part of a name, is another name.
        assert_eq!(only_named("modality", level.into_iter()), None);
        assert_eq!(only_named("Row", level.into_iter()), None);
        // Two attributes of the level of one name: the overlays' data, (6000,3000) and
        // (6002,3000), both Overlay Data (PS3.5 §7.6).
        let overlays = [tags::OVERLAY_DATA, Tag::new(0x6002, 0x3000), tags::ROWS];
        assert_eq!(only_named("Overlay Data", overlays.into_iter()), None);
        assert_eq!(only_named("Rows", overlays.into_iter()), Some(tags::ROWS));
        // One alone of a repeating group is not the one either: it may be of another group.
        assert_eq!(
            only_named("Overlay Data", [tags::OVERLAY_DATA, tags::ROWS].into_iter()),
            None
        );
    }

    #[test]
    fn a_macro_of_a_second_condition_may_be_present_where_that_holds() {
        // Covers: REQ-VAL-0003
        // No inclusion of the tables has a second condition: a made-up text, and an inclusion
        // of the tables in the place of its own.
        let condition = "Required if Modality (0008,0060) is CT. May be present if Modality \
                         (0008,0060) is MR and Patient ID (0010,0020) is PHANTOM.";
        let on = |modality: &[u8], id: Option<&[u8]>| {
            let mut dataset = Dataset::new();
            dataset.insert(DataElement::bytes(
                tags::MODALITY,
                Vr::Cs,
                modality.to_vec(),
            ));
            if let Some(id) = id {
                dataset.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, id.to_vec()));
            }
            on_ct(condition, &dataset, true)
        };
        let (yes, no, unknown) = (Truth::True, Truth::False, Truth::Unknown);
        assert_eq!(on(b"CT", None), (yes, no));
        assert_eq!(on(b"MR", None), (no, unknown));
        assert_eq!(on(b"US", None), (no, no));
        assert_eq!(on(b"MR", Some(b"PHANTOM ")), (no, yes));
        // Empty, it may be any (PS3.5 §7.4.3): the macro is not known to be out of place.
        assert_eq!(on(b"MR", Some(b"")), (no, unknown));

        let inclusion = crate::iod::iods()
            .iter()
            .flat_map(|iod| iod.modules)
            .flat_map(|row| row.module.entries)
            .find_map(|entry| match entry {
                Entry::Include(inclusion) => Some(inclusion),
                _ => None,
            })
            .expect("an inclusion");
        let top = Scope {
            delta: 0,
            from: None,
            uncertain: None,
            cut_short: false,
            optional: false,
            level: None,
        };
        let included = |holds, otherwise| {
            top.included(inclusion, holds, otherwise)
                .map(|scope| (scope.optional, scope.uncertain.is_some()))
        };
        for otherwise in [yes, no, unknown] {
            assert_eq!(included(yes, otherwise), Some((false, false)));
            assert_eq!(included(unknown, otherwise), Some((false, true)));
        }
        assert_eq!(included(no, no), None);
        assert_eq!(included(no, yes), Some((true, false)));
        assert_eq!(included(no, unknown), Some((true, true)));
    }

    #[test]
    fn a_condition_on_an_attribute_of_another_level_is_unknown() {
        // An attribute the level does not list, nor the IOD at its top level, may be in a data
        // set or item the condition is not evaluated on: its absence here says nothing.
        let condition =
            "Required if Modality (0008,0060) is not present. May be present otherwise.";
        let empty = Dataset::new();
        assert_eq!(on_ct(condition, &empty, true), (Truth::True, Truth::True));
        assert_eq!(
            on_ct(condition, &empty, false),
            (Truth::Unknown, Truth::True)
        );
        assert_eq!(
            on_ct("Required if a Modality LUT is applied.", &empty, true),
            (Truth::Unknown, Truth::Unknown)
        );
    }

    #[test]
    fn a_module_condition_reads_the_presence_of_the_module() {
        // Covers: REQ-VAL-0003
        // The CT Image IOD (PS3.3 Table A.3-1): the General Image Module is Mandatory, the
        // Contrast/Bolus Module (C.7.6.4) Conditional, with attributes of its own alone.
        let empty = Dataset::new();
        let present = |condition: &str, dataset: &Dataset<'_>| on_ct(condition, dataset, true).0;
        assert_eq!(
            present("Required if the General Image Module is present.", &empty),
            Truth::True
        );
        assert_eq!(
            present("Required if Section C.7.6.4 is present.", &empty),
            Truth::False
        );
        let mut bolus = Dataset::new();
        bolus.insert(DataElement::bytes(
            tags::CONTRAST_BOLUS_AGENT,
            Vr::Lo,
            b"IODINE".to_vec(),
        ));
        assert_eq!(
            present("Required if Section C.7.6.4 is present.", &bolus),
            Truth::True
        );
        assert_eq!(
            present(
                "Required if the Contrast/Bolus Module is not present.",
                &bolus
            ),
            Truth::False
        );
        // A module the IOD does not have: not known.
        assert_eq!(
            present(
                "Required if the Graphic Annotation Module is present.",
                &empty
            ),
            Truth::Unknown
        );
    }

    #[test]
    fn a_level_lists_the_attributes_of_its_macros_but_not_of_its_items() {
        // PS3.3 Table C.17-6 (Document Relationship Macro), the rows of an item of Content
        // Sequence (0040,A730): Referenced Content Item Identifier (0040,DB73) is its own row,
        // Value Type (0040,A040) one of the Document Content Macro (Table C.17-5) it includes,
        // and Code Value (0008,0100) a row of the items of Concept Name Code Sequence (0040,A043).
        let module =
            crate::iod::module_by_section("C.17.3").expect("the SR Document Content Module");
        let content = module
            .flatten()
            .find(|flat| flat.attribute.tag == tags::CONTENT_SEQUENCE)
            .expect("Content Sequence");
        let level = level_tags(content.attribute.items);
        assert!(level.contains(&tags::REFERENCED_CONTENT_ITEM_IDENTIFIER));
        assert!(level.contains(&tags::VALUE_TYPE));
        assert!(!level.contains(&tags::CODE_VALUE));
    }

    #[test]
    fn the_groups_of_a_frame_are_its_per_frame_item_and_the_shared_item() {
        // Covers: REQ-VAL-0003
        let mut shared = Dataset::new();
        shared.insert(DataElement::bytes(tags::ROWS, Vr::Us, vec![1, 0]));
        let mut first = Dataset::new();
        first.insert(DataElement::bytes(tags::COLUMNS, Vr::Us, vec![2, 0]));
        let mut root = Dataset::new();
        root.insert(DataElement::sequence(
            tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![shared],
        ));
        root.insert(DataElement::sequence(
            tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![first, Dataset::new()],
        ));
        // An item of the per-frame sequence: its own, and the shared one.
        let second = frame_groups(&root, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, 1)
            .expect("the groups of the second frame");
        assert_eq!(second.per_frame.map(Dataset::len), Some(0));
        assert!(
            second
                .shared
                .is_some_and(|item| item.get(tags::ROWS).is_some())
        );
        let first = frame_groups(&root, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, 0)
            .expect("the groups of the first frame");
        assert!(
            first
                .per_frame
                .is_some_and(|item| item.get(tags::COLUMNS).is_some())
        );
        // An item of the shared sequence: every frame's, no frame's own.
        let every = frame_groups(&root, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, 0)
            .expect("the shared groups");
        assert!(every.per_frame.is_none() && every.shared.is_some());
        // A frame the sequence has no item for, or another sequence: no groups of a frame.
        assert!(frame_groups(&root, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, 2).is_none());
        assert!(frame_groups(&root, tags::CONTENT_SEQUENCE, 0).is_none());
        // A shared sequence of more than one item has no shared item to read.
        let mut several = Dataset::new();
        several.insert(DataElement::sequence(
            tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![Dataset::new(), Dataset::new()],
        ));
        let groups = frame_groups(&several, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, 0)
            .expect("the shared groups");
        assert!(groups.shared.is_none());
    }
}

#[cfg(test)]
mod type_override_tests {
    use crate::core::{Tag, Vr};
    use crate::dictionary::tags;
    use crate::iod::{
        Attribute, AttributeType, Entry, Iod, Module, ModuleUse, TypeOverride, Usage,
    };
    use crate::object::{DataElement, Dataset};
    use crate::validate::ValidateOptions;
    use crate::validate::collect::Collector;
    use crate::validate::finding::Rule;

    use super::check;

    const fn row(tag: Tag, kind: AttributeType, items: &'static [Entry]) -> Entry {
        Entry::Attribute(Attribute {
            tag,
            kind,
            condition: None,
            items,
            values: &[],
        })
    }

    const fn module_use(module: &'static Module, usage: Usage) -> ModuleUse {
        ModuleUse {
            ie: "Image",
            module,
            usage,
            note: None,
        }
    }

    /// The module overridden: a Type 1 sequence, with a Type 1 attribute in its items.
    static OVERRIDDEN: Module = Module {
        name: "Overridden Module",
        section: "C.1",
        entries: &[row(
            tags::MASK_SUBTRACTION_SEQUENCE,
            AttributeType::One,
            &[row(tags::MASK_OPERATION, AttributeType::One, &[])],
        )],
        type_overrides: &[],
    };

    /// The module that overrides both, with an attribute of its own.
    static OVERRIDING: Module = Module {
        name: "Overriding Module",
        section: "C.2",
        entries: &[
            row(
                tags::MASK_SUBTRACTION_SEQUENCE,
                AttributeType::Three,
                &[row(tags::MASK_OPERATION, AttributeType::Three, &[])],
            ),
            row(tags::RECOMMENDED_VIEWING_MODE, AttributeType::Three, &[]),
        ],
        type_overrides: &[
            TypeOverride {
                attribute: &[tags::MASK_SUBTRACTION_SEQUENCE],
                modules: &["C.1"],
                text: "",
            },
            TypeOverride {
                attribute: &[tags::MASK_SUBTRACTION_SEQUENCE, tags::MASK_OPERATION],
                modules: &["C.1"],
                text: "",
            },
        ],
    };

    /// An IOD of both modules, the overriding one optional.
    static OPTIONAL: Iod = Iod {
        name: "Optional IOD",
        section: "A.1",
        modules: &[
            module_use(&OVERRIDDEN, Usage::Mandatory),
            module_use(&OVERRIDING, Usage::UserOption),
        ],
        functional_groups: &[],
    };

    /// An IOD of both, the overriding one required where the attribute it alone lists is absent.
    static CONDITIONAL: Iod = Iod {
        name: "Conditional IOD",
        section: "A.2",
        modules: &[
            module_use(&OVERRIDDEN, Usage::Mandatory),
            module_use(
                &OVERRIDING,
                Usage::Conditional("Required if Recommended Viewing Mode (0028,1090) is absent"),
            ),
        ],
        functional_groups: &[],
    };

    /// The rules and paths of the presence findings of `dataset` against `iod`.
    fn findings(dataset: &Dataset<'_>, iod: &'static Iod) -> Vec<(Rule, String)> {
        let options = ValidateOptions::default();
        let mut found = Collector::new(options);
        check(dataset, iod, &mut found);
        found
            .into_findings()
            .into_iter()
            .map(|finding| (finding.rule, finding.path.to_string()))
            .collect()
    }

    /// A module that is not checked overrides nothing; one that is does, at the top level and in
    /// items.
    #[test]
    fn a_module_overrides_types_only_where_it_is_checked() {
        // Covers: REQ-VAL-0003
        let sequence = "(0028,6100)".to_owned();
        let nested = "(0028,6100)[0].(0028,6101)".to_owned();
        let mut empty = Dataset::new();
        let mut item = Dataset::new();
        item.insert(DataElement::sequence(
            tags::MASK_SUBTRACTION_SEQUENCE,
            vec![Dataset::new()],
        ));
        assert_eq!(
            findings(&empty, &OPTIONAL),
            [(Rule::TypeOneAbsent, sequence.clone())]
        );
        assert_eq!(findings(&item, &OPTIONAL), [(Rule::TypeOneAbsent, nested)]);
        // Required by its condition, though the data set holds nothing of it.
        assert_eq!(findings(&empty, &CONDITIONAL), []);

        // Present, by the attribute that it alone lists.
        for dataset in [&mut empty, &mut item] {
            dataset.insert(DataElement::bytes(
                tags::RECOMMENDED_VIEWING_MODE,
                Vr::Cs,
                b"SUB ".to_vec(),
            ));
            assert_eq!(findings(dataset, &OPTIONAL), []);
            assert_eq!(findings(dataset, &CONDITIONAL), []);
        }

        // The Type that counts is 3: the sequence may be absent, but not without items.
        empty.insert(DataElement::sequence(
            tags::MASK_SUBTRACTION_SEQUENCE,
            Vec::new(),
        ));
        assert_eq!(
            findings(&empty, &OPTIONAL),
            [(Rule::TypeThreeEmptySequence, sequence)]
        );
    }
}
