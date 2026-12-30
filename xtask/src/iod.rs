//! The IOD tables of `dcmkit::iod`, from PS3.3 and PS3.4 (`cargo xtask codegen`).
//!
//! Input: `part03.xml` and `part04.xml` of the edition directory. Output:
//! `crates/dcmkit/src/iod/generated/iod_tables.rs`, and `UNPARSED.md` beside it.
//!
//! - **IODs** — every table of PS3.3 whose columns start `IE | Module | Reference | Usage`, in
//!   Annex A (the composite IODs, §A.1.3) or targeted by a SOP Class of PS3.4 (the Basic
//!   Directory IOD of §F.3). The IOD is the nearest enclosing section titled "… IOD".
//! - **Modules** — the section each IOD row references. Its attribute table is the first table
//!   with the columns `Attribute Name | Tag | Type | …` in the section itself (not in a
//!   subsection).
//! - **Macros** — every table an "Include Table …" row references (PS3.3 §5.4), read the same
//!   way; a module's table that is also included is generated once.
//! - **Attributes** — tag, type 1/1C/2/2C/3 (PS3.5 §7.4), the condition of a 1C/2C attribute
//!   (from the first sentence of its description that starts "Required", "Shall be present", …,
//!   or, where there is none, from the first of the other wordings of
//!   [`OTHER_CONDITION_STARTS`]), and the nesting of a sequence's items from the `>` prefixes
//!   (PS3.3 §5.2).
//! - **Type overrides** — the sentence of a row's description that says its Type counts instead of
//!   another module's for the same attribute (PS3.3 §C.1.2.3), in one of the wordings of
//!   [`OVERRIDES`], with the modules it names ("This type definition shall override the definition
//!   in the General Series Module", Table C.8-24). They are the module's, by the attribute's place
//!   in it. Any other sentence of a row that says ([`OVERRIDE_VERBS`]) it overrides a section, a
//!   module or a Type, and the text of a
//!   module's section that says the whole module does ([`overrides_all`]), is a finding.
//! - **Inclusions** — the table an "Include Table …" row references, with the condition the
//!   inclusion is under, if any: the words from `if` on after the table reference in the row's
//!   first cell ("if and only if Value Type (0040,A040) is NUM.", Table C.17-5), else the
//!   condition of the row's description read as an attribute's is, "Include if …" starting one
//!   too ("Required if Graphic Filled (0070,0024) equals Y.", Table C.10-5).
//! - **Rows of any attribute of a kind** — the rows of [`ANY_ROWS`], matched by their exact text
//!   (">>Any Attributes", Table C.38.2-1; "Include any Private Attributes …", Table C.19-1; …),
//!   and the forms of the key tables of §F.5 ("Any other Attribute of the Patient IE Modules";
//!   "Any other Attribute of the Section C.24.2 except …"), see [`any_row`]: what they stand
//!   for, their type (3 for a row with no Type cell) and their text.
//! - **Selections** — ">Include Record Selection Keys" (Table F.3-3): the attribute table of
//!   each subsection of the section its description refers to (§F.5), selected by the value its
//!   text gives ("Directory Record Type (0004,1430) of Value \"PATIENT\""); the tables are
//!   generated as macros.
//! - **Subheadings** — the rows of [`SUBHEADINGS`] ("BASIC CODED ENTRY ATTRIBUTES", Table 8.8-1)
//!   name no attribute and are skipped.
//! - **Usages** — M, C or U; the text after C is the condition, the text after M or U a note.
//! - **Functional groups** — every table of Annex A whose columns are `Functional Group Macro |
//!   Section | Usage` (PS3.3 §C.7.6.16, e.g. Table A.38-2) is the functional group macros of the
//!   nearest enclosing IOD: each row's macro is the first attribute table directly in the
//!   section the row references, generated as a macro; its usage is read as a module's, and the
//!   usage's text places it ("May not be used as a Shared Functional Group": per frame only;
//!   "May not be used as a Per-Frame Functional Group", "Shall be used as a Shared Functional
//!   Group": shared only). An IOD that uses a module holding functional group sequences
//!   ([`FUNCTIONAL_GROUP_SEQUENCES`]) and has no such table has the one its "… Functional Group
//!   Macros" section refers to (§A.36.4.4). The rows "Include … Functional Group Macros" in the
//!   items of those sequences stand for that list and are not rows of the module.
//! - **Value lists** — the Enumerated Values and Defined Terms of an attribute (PS3.5 §6.3): each
//!   `variablelist` of its description titled "Enumerated Values", "Defined Terms" or "Retired
//!   Defined Terms" (any case, with or without the colon, perhaps "for Value N" or "Value N …"),
//!   and each so titled directly in a section its description refers to that is the attribute's
//!   (the list's title names it by tag, or the section's title by name, or the paragraph before
//!   the list by tag). A list's value comes from its title or the paragraph before it ("Value 1
//!   shall …"). Lists that apply under a condition, add to a list elsewhere, are for another
//!   attribute, have an entry that is no value, or belong to an attribute of a VR without values
//!   to compare, are left out; so is every list in a section no description ties to an attribute.
//! - **SOP Classes** — PS3.4 Table B.5-1 (Storage), Table GG.3-1 (Non-Patient Object Storage),
//!   Table I.4-1 (Media Storage Directory Storage): each UID with the IOD its row references.
//! - **Retired SOP Classes** — PS3.4 Table B.6-1 (§B.6): each retired SOP Class with the class of
//!   Table B.5-1 that has its name, which replaces it (ADR 0003); a retired class no class of
//!   Table B.5-1 has the name of has no replacement.
//!
//! Nothing the generator cannot read cleanly is dropped silently: each such IOD table, module,
//! row or SOP Class is a [`Finding`] of `UNPARSED.md`, with what was done instead.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use roxmltree::{Document, Node, NodeId};

use crate::standard::diff::Record;

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The leading columns of an IOD's module table (PS3.3 §A.1.3).
const IOD_HEADER: [&str; 4] = ["IE", "Module", "Reference", "Usage"];
/// The columns of an IOD's functional group macro table (PS3.3 §A.1.3, §C.7.6.16).
const FUNCTIONAL_GROUP_HEADER: [&str; 3] = ["Functional Group Macro", "Section", "Usage"];
/// The functional group sequences, by the section of the module that holds them: Shared and
/// Per-Frame Functional Groups Sequence (PS3.3 §C.7.6.16), Current Frame Functional Groups
/// Sequence (§C.7.6.27), Shared Functional Groups Sequence (§C.7.6.28), Shared and Selected
/// Frame Functional Groups Sequence (§C.7.6.29). An "Include … Functional Group Macros" row in
/// their items stands for the IOD's functional group macros.
const FUNCTIONAL_GROUP_SEQUENCES: &[(&str, u32)] = &[
    ("C.7.6.16", 0x5200_9229),
    ("C.7.6.16", 0x5200_9230),
    ("C.7.6.27", 0x0006_0001),
    ("C.7.6.28", 0x5200_9229),
    ("C.7.6.29", 0x5200_9229),
    ("C.7.6.29", 0x3002_0101),
];
/// The PS3.4 tables that map a SOP Class to the PS3.3 section of its IOD.
const SOP_TABLES: &[&str] = &["table_B.5-1", "table_GG.3-1", "table_I.4-1"];
/// The PS3.4 table of the retired storage SOP Classes (§B.6), and the table of the classes that
/// replace them.
const RETIRED_SOP_TABLE: &str = "table_B.6-1";
const REPLACING_SOP_TABLE: &str = "Table B.5-1 (PS3.4)";
/// How a condition of a type 1C or 2C attribute starts (PS3.5 §7.4.2, §7.4.4).
const CONDITION_STARTS: &[&str] = &[
    "Required",
    "Shall be present",
    "Shall not be present",
    "Shall only be present",
];
/// How the condition of a type 1C or 2C attribute starts where its description words it
/// otherwise than [`CONDITION_STARTS`] has it, which are looked for first: the start of the
/// sentence, and the words that sentence holds, one of them (none: the start alone).
/// - "Either one or both of Text Object Sequence (0070,0008) or Graphic Object Sequence
///   (0070,0009) are required." (PS3.3 Table C.10-5);
/// - "Mutually exclusive with Concept Name Code Sequence (0040,A043)." (Table C.10-11);
/// - "May be present if Number of Surfaces (0066,0001) is present in the Instance referenced
///   …" (Table C.29.3-1), a condition that states no requirement;
/// - "If required by treatment delivery device, shall be present for first Item of Control
///   Point Sequence (300A,0111). …" (Tables C.8-50, C.8-57);
/// - "When the Directory Record does not reference any SOP Instance this Attribute shall not be
///   present." (Table F.3-3).
const OTHER_CONDITION_STARTS: &[(&str, &[&str])] = &[
    ("Either one or both of ", &[" are required", " is required"]),
    ("Mutually exclusive with ", &[]),
    ("May be present if ", &[]),
    (
        "If required by ",
        &["shall be present", "shall not be present"],
    ),
    (
        "When ",
        &[
            "this Attribute shall be present",
            "this Attribute shall not be present",
        ],
    ),
];
/// How the condition of an inclusion starts in the row's description (PS3.3 §5.4): as one of an
/// attribute does ("Required if Graphic Filled (0070,0024) equals Y.", Table C.10-5), or
/// "Include if …" (Table C.8.28.2-1).
const INCLUDE_CONDITION_STARTS: &[&str] = &[
    "Required",
    "Shall be present",
    "Shall not be present",
    "Shall only be present",
    "Include if",
];
/// How the paragraphs that complete a condition start ("May be present otherwise.").
const CONDITION_CONTINUATIONS: &[&str] = &[
    "May be present",
    "Otherwise may be present",
    "Shall not be present otherwise",
    "Otherwise shall not be present",
];
/// The rows that stand for no single attribute but any number of attributes of a kind, by the
/// text of their first cell without the `>`s of its nesting, matched exactly: a row worded
/// otherwise, a new edition's included, is a finding rather than read as one of these.
const ANY_ROWS: &[(&str, AnyRow)] = &[
    // PS3.3 Table C.38.2-1, the items of the Range, List of UID, Empty Value and General
    // Matching Sequences.
    ("Any Attributes", AnyRow::Any),
    (
        "Any DA, DT, or TM Attributes",
        AnyRow::Vr(&["Da", "Dt", "Tm"]),
    ),
    ("Any UI Key Attribute", AnyRow::Vr(&["Ui"])),
    // PS3.3 Table C.12.1.1.9-1, the items of the Modified Attributes Sequence.
    (
        "Any Attribute from the top level Data Set that was modified or removed.",
        AnyRow::TopLevelDataset,
    ),
    // PS3.3 Table C.19-1, §C.19.1.1.
    (
        "Include any Private Attributes that contain Raw Data information. See Section C.19.1.1 \
         for further explanation.",
        AnyRow::Private,
    ),
    // PS3.3 Table C.36.23-1, §C.36.23.1.1.
    (
        "Optionally, all other Attributes at Instance level that are part of the RT Radiation SOP \
         Instance referenced in Referenced RT Instance Sequence (300A,0631), describing the \
         delivery device. See Section C.36.23.1.1.",
        AnyRow::ReferencedInstance,
    ),
    (
        "Optionally, all other Attributes at RT Control Point level that are part of the RT \
         Radiation SOP Instance referenced in Referenced RT Instance Sequence (300A,0631). See \
         Section C.36.23.1.1.",
        AnyRow::ReferencedInstance,
    ),
];
/// The rows of an attribute table that head a group of its rows and name no attribute (PS3.3
/// Tables 8.8-1 and 8.8-1a), matched exactly: they are skipped.
const SUBHEADINGS: &[&str] = &["BASIC CODED ENTRY ATTRIBUTES", "ENHANCED ENCODING MODE"];
/// The inclusions whose attributes are those of a table the value of an attribute selects
/// (PS3.3 Table F.3-3, §F.5), matched exactly (see [`Generator::read_selection`]).
const SELECTIONS: &[&str] = &["Include Record Selection Keys"];
/// A finding's row or text is cut to this many characters in `UNPARSED.md`.
const QUOTE_LIMIT: usize = 140;
/// The wordings by which an attribute's row says that its Type counts instead of the one another
/// module gives the attribute (PS3.3 §C.1.2.3), up to the modules it names, in small letters and
/// with `#` for a Type: Tables C.8-24 and C.24-1, C.8-25b, C.11.12-1, and C.11.13-1 (the last two).
const OVERRIDES: &[&str] = &[
    "this type definition shall override the definition in the ",
    "overriding (specializing) the type # requirement on this attribute in the ",
    "the requirement in this module is type #, which overrides the type # in the ",
    "the requirement in this module is conditional and overrides the optional requirements of the ",
    "the requirements in this module are type # and a specified enumerated value, which override \
     the requirements of the ",
];

/// What the generator needs of the dictionary: the constant names of tags and UIDs.
pub(crate) struct Dictionary {
    /// Literal tag → `tags::` constant name.
    pub tags: HashMap<u32, String>,
    /// Repeating-group tag (placeholders zero) and mask → `tags::` constant name.
    pub repeating: HashMap<(u32, u32), String>,
    /// UID value → `uids::` constant name.
    pub uids: HashMap<String, String>,
    /// Tag and mask (`u32::MAX` for a literal tag) → the VRs of the tag ("US or SS": two).
    pub vrs: HashMap<(u32, u32), Vec<String>>,
}

/// How a sentence says that something overrides something else, in small letters: what
/// [`states_override`] looks for, so that a wording not in [`OVERRIDES`] is a finding. One that has
/// none of these ("in place of the Type 1 of …") is not seen.
const OVERRIDE_VERBS: &[&str] = &[
    "overrid",
    "overrul",
    "overwrit",
    "supersed",
    "take precedence",
    "takes precedence",
];

/// The generated files.
pub(crate) struct Output {
    /// `iod_tables.rs`.
    pub tables: String,
    /// `UNPARSED.md`.
    pub report: String,
    /// `dcmkit::dictionary`'s `value_types.rs`, from PS3.3 Table C.17.3-7 (see
    /// [`crate::value_type`]), which this reads as it has PS3.3 parsed.
    pub value_types: String,
    /// `dcmkit::object`'s `record_types.rs`, from PS3.3 Table F.4-1 (see [`crate::record_type`]),
    /// which this reads as it has PS3.3 parsed.
    pub record_types: String,
    /// `query_tables.rs`, the keys of the Query/Retrieve Information Models from PS3.4 §C.6 (see
    /// [`crate::query_keys`]), which this reads as it has PS3.4 parsed.
    pub query_tables: String,
    /// One line for the codegen summary.
    pub summary: String,
}

pub(crate) fn render(
    edition_dir: &Path,
    edition: &str,
    dict: &Dictionary,
) -> Result<Output, String> {
    let part03 = read(&edition_dir.join("part03.xml"))?;
    let part04 = read(&edition_dir.join("part04.xml"))?;
    let doc03 = parse(&part03, edition_dir, "part03.xml", edition)?;
    let doc04 = parse(&part04, edition_dir, "part04.xml", edition)?;
    let value_types = crate::value_type::render(&doc03, edition)?;
    let record_types = crate::record_type::render(&doc03, edition)?;
    let query_tables = crate::query_keys::render(&doc04, edition, &dict.tags)?;
    let Built {
        mut generator,
        sop_classes,
        retired,
        ..
    } = build(&doc03, &doc04, dict)?;
    let tables = generator.render_tables(edition, dict, &sop_classes, &retired)?;
    let report = generator.render_report(edition);
    let (enumerated, defined) = generator.value_list_count();
    let summary = format!(
        "{} IODs ({} with functional groups), {} modules, {} macros, {} attributes ({enumerated} \
         lists of Enumerated Values, {defined} of Defined Terms), {} SOP Classes ({} retired with a \
         replacement); {} finding(s) in UNPARSED.md",
        generator.iods.len(),
        generator
            .iods
            .iter()
            .filter(|i| i.functional_groups.is_some())
            .count(),
        generator.modules.len(),
        generator.included.len(),
        generator.attribute_count(),
        sop_classes.len(),
        retired.len(),
        generator.findings.len()
    );
    Ok(Output {
        tables,
        report,
        value_types,
        record_types,
        query_tables,
        summary,
    })
}

/// The generator, run over PS3.3 (`doc03`) and PS3.4 (`doc04`) up to the point where `codegen`
/// renders its tables, with what it read of PS3.4.
struct Built<'a, 'input> {
    generator: Generator<'a, 'input>,
    /// The rows of the SOP Class tables of PS3.4 ([`SOP_TABLES`]).
    sop_rows: Vec<SopRow>,
    /// Each SOP Class UID with the index of its IOD in the generator's IODs, sorted by UID.
    sop_classes: Vec<(String, usize)>,
    /// Each retired SOP Class UID with the UID of the class that replaces it, sorted.
    retired: Vec<(String, String)>,
}

fn build<'a, 'input>(
    doc03: &'a Document<'input>,
    doc04: &Document<'_>,
    dict: &Dictionary,
) -> Result<Built<'a, 'input>, String> {
    let mut generator = Generator::new(doc03);
    generator.vrs.clone_from(&dict.vrs);
    let sop_rows = generator.read_sop_tables(doc04)?;
    generator.read_iods(&sop_rows);
    generator.read_functional_groups();
    let sop_classes = generator.resolve_sop_classes(&sop_rows, dict);
    let retired = generator.read_retired_sop_classes(doc04, &sop_rows)?;
    generator.read_macros();
    generator.check_module_tables();
    generator.check_overrides();
    generator.check_section_lists();
    Ok(Built {
        generator,
        sop_rows,
        sop_classes,
        retired,
    })
}

/// What `standard diff` compares of PS3.3 and PS3.4, as the generator reads them.
pub(crate) struct Records {
    /// The IODs, each with its modules (IE, usage) and functional group macros (usage,
    /// placement).
    pub iods: Vec<Record>,
    /// The attribute tables of the modules and macros, each with its rows: attributes (Type,
    /// condition, value lists), inclusions (condition), rows of any attribute, selections.
    pub attributes: Vec<Record>,
    /// The SOP Classes of PS3.4 with their IODs, and the retired ones with their replacements.
    pub sop_classes: Vec<Record>,
    /// The Value Types of Table C.17.3-7 (see [`crate::value_type`]).
    pub value_types: Vec<Record>,
    /// The Directory Record Types of Table F.4-1 (see [`crate::record_type`]).
    pub record_types: Vec<Record>,
    /// The keys of the Query/Retrieve Information Models of PS3.4 §C.6 (see
    /// [`crate::query_keys`]).
    pub query_keys: Vec<Record>,
}

/// Reads PS3.3 and PS3.4 of `edition_dir` as [`render`] does, and returns what `standard diff`
/// compares of them. `names` names the attributes, by tag and mask (`u32::MAX` for a literal
/// tag); `uid_names` the UIDs of PS3.6, by value. A changed usage, Type or condition is a
/// behavior change (ADR 0004).
pub(crate) fn records(
    edition_dir: &Path,
    edition: &str,
    dict: &Dictionary,
    names: &HashMap<(u32, u32), String>,
    uid_names: &HashMap<String, String>,
) -> Result<Records, String> {
    let part03 = read(&edition_dir.join("part03.xml"))?;
    let part04 = read(&edition_dir.join("part04.xml"))?;
    let doc03 = parse(&part03, edition_dir, "part03.xml", edition)?;
    let doc04 = parse(&part04, edition_dir, "part04.xml", edition)?;
    let value_types = crate::value_type::records(&doc03)?;
    let record_types = crate::record_type::records(&doc03)?;
    let query_keys = crate::query_keys::records(&doc04)?;
    let built = build(&doc03, &doc04, dict)?;
    let generator = &built.generator;
    Ok(Records {
        iods: generator.iod_records(),
        attributes: generator.attribute_records(names),
        sop_classes: sop_class_records(&built, uid_names),
        value_types,
        record_types,
        query_keys,
    })
}

/// A usage as the standard writes it: `M`, `U`, `C - <condition>`, with the note of an `M` or
/// `U` after a dash.
fn usage_text(usage: &UsageInfo) -> String {
    match usage {
        UsageInfo::Mandatory(None) => "M".to_owned(),
        UsageInfo::Mandatory(Some(note)) => format!("M - {note}"),
        UsageInfo::UserOption(None) => "U".to_owned(),
        UsageInfo::UserOption(Some(note)) => format!("U - {note}"),
        UsageInfo::Conditional(condition) => format!("C - {condition}"),
    }
}

/// The label of a retired SOP Class `uid` of Table B.6-1: with its own PS3.6 name if PS3.6 lists
/// it, else with the name of the class that replaces it, said to be that one's.
fn retired_label(uid: &str, own_name: Option<&String>, replacing_name: &str) -> String {
    match own_name {
        Some(name) => format!("{uid} {name}"),
        None => format!("{uid} (retired, replaced by {replacing_name})"),
    }
}

/// `key`, or, if `seen` has it already, `key #2`, `key #3`, …; records `key` as seen.
fn unique_key(seen: &mut HashMap<String, usize>, key: String) -> String {
    let count = seen.entry(key.clone()).or_insert(0);
    *count += 1;
    if *count == 1 {
        key
    } else {
        format!("{key} #{count}")
    }
}

/// The SOP Class records of [`Records::sop_classes`].
fn sop_class_records(built: &Built<'_, '_>, uid_names: &HashMap<String, String>) -> Vec<Record> {
    let name_of = |uid: &str| {
        built
            .sop_rows
            .iter()
            .find(|row| row.uid == uid)
            .map_or("", |row| row.name.as_str())
    };
    let mut out: Vec<Record> = built
        .sop_classes
        .iter()
        .map(|(uid, iod)| {
            let iod = built
                .generator
                .iods
                .get(*iod)
                .map_or("", |i| i.name.as_str());
            let table = built
                .sop_rows
                .iter()
                .find(|row| row.uid == *uid)
                .map_or("", |row| row.table.as_str());
            Record::new(uid, format!("{uid} {}", name_of(uid)))
                .field("table", table)
                .behavior_field("IOD", iod)
        })
        .collect();
    out.extend(built.retired.iter().map(|(uid, replacing)| {
        Record::new(
            uid,
            retired_label(uid, uid_names.get(uid), name_of(replacing)),
        )
        .retired(true)
        .field(
            "table",
            format!(
                "Table {} (PS3.4)",
                RETIRED_SOP_TABLE.trim_start_matches("table_")
            ),
        )
        .field("replaced by", replacing)
    }));
    out.sort_by(|a, b| a.key().cmp(b.key()));
    out
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn parse<'input>(
    xml: &'input str,
    dir: &Path,
    file: &str,
    edition: &str,
) -> Result<Document<'input>, String> {
    let doc = Document::parse(xml).map_err(|e| format!("{}: {e}", dir.join(file).display()))?;
    let subtitle = doc
        .descendants()
        .find(|n| n.has_tag_name("subtitle"))
        .map(|n| normalize(&n.descendants().filter_map(|t| t.text()).collect::<String>()))
        .ok_or_else(|| format!("{file}: no <subtitle>"))?;
    if !subtitle.contains(edition) {
        return Err(format!(
            "{file}: edition mismatch: directory says {edition:?} but the subtitle is {subtitle:?}"
        ));
    }
    Ok(doc)
}

// ---- The model the generator builds ---------------------------------------------------------

/// One row of a module's or macro's table, as generated.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Attribute {
        tag: u32,
        mask: u32,
        kind: &'static str,
        condition: Option<String>,
        items: Vec<Item>,
        values: Vec<ValueList>,
        overrides: Vec<Override>,
    },
    /// An inclusion (PS3.3 §5.4).
    Include {
        /// The `xml:id` of the included table.
        id: String,
        /// The condition the inclusion is under, as the standard words it (see
        /// [`Generator::read_include`]).
        condition: Option<String>,
    },
    /// A row that stands for any number of attributes of a kind (see [`any_row`]).
    Any {
        kind: &'static str,
        of: AnyItem,
        /// The first cell without its `>`s, then, after a `'\n'`, the description cell if any.
        description: String,
    },
    /// A row whose attributes are those of the table the value of attribute `by` selects (see
    /// [`Generator::read_selection`]).
    Select {
        by: u32,
        /// Each value with the `xml:id` of its table.
        cases: Vec<(String, String)>,
    },
}

/// What kind of row of any attribute a row is, by its text (see [`any_row`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnyRow {
    Any,
    /// The VRs, as the names of the variants of `Vr`.
    Vr(&'static [&'static str]),
    TopLevelDataset,
    Private,
    /// The attributes of the instance a sequence attribute, whose tag the row's text names,
    /// references.
    ReferencedInstance,
    /// "Any other Attribute of the <IE> IE Modules", "Any Attribute of the <IE> IE Modules".
    IeModules,
    /// "Any other Attribute of the Section <label> except <Name> (gggg,eeee)".
    Module,
}

/// What attributes an [`Item::Any`] row stands for: the variants of `AnyOf`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AnyItem {
    Any,
    /// The VRs, as the names of the variants of `Vr`.
    Vr(&'static [&'static str]),
    TopLevelDataset,
    Private,
    /// The sequence attribute that references the instance.
    ReferencedInstance(u32),
    /// The Information Entity's name.
    IeModules(String),
    /// The module's section label, and the attributes excepted.
    Module {
        section: String,
        except: Vec<u32>,
    },
}

/// What a row says of the other modules whose Type for its attribute its own replaces (PS3.3
/// §C.1.2.3), see [`read_override`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Override {
    /// The section labels of the modules, e.g. `C.7.3.1`.
    sections: Vec<String>,
    /// The sentence that says so.
    text: String,
    /// The part of the sentence that says so: all of it, or a clause at its end.
    clause: String,
}

/// A list of Enumerated Values or Defined Terms of an attribute (PS3.5 §6.3), as generated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ValueList {
    /// Defined Terms (Retired Defined Terms among them), rather than Enumerated Values.
    defined: bool,
    /// The value, from 1, the list is for; `None` for every value.
    position: Option<u8>,
    terms: Vec<String>,
}

/// What a value list's title says: "Enumerated Values for Value 1:", "Defined Terms:", "Value 2
/// Enumerated Values:", "Retired Defined Terms:", "Enumerated Values if … is BINARY:".
#[derive(Debug, PartialEq, Eq)]
struct ListTitle<'t> {
    defined: bool,
    /// From a title that starts "Value N".
    position: Option<u8>,
    /// What follows the kind, without the colon: "for Value 1", "if … is BINARY", "".
    rest: &'t str,
}

/// How the values of an attribute are compared with the terms of its lists, by its VR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TermForm {
    /// A CS: the terms are codes of its repertoire.
    Code,
    /// Another character string: the terms are the values.
    Text,
    /// An integer: US, SS, UL, SL, UV, SV, IS; decimal or `nnnnH`.
    Integer,
    /// A real number: DS, FL, FD; decimal or `nnnnH`.
    Real,
}

/// An attribute table: a module's or a macro's.
struct Table {
    /// The label, e.g. `C.7-1`.
    label: String,
    /// The caption, e.g. `Patient Module Attributes`.
    caption: String,
    /// The label of the section the table is in.
    section: String,
    items: Vec<Item>,
}

struct ModuleInfo {
    /// The section label, e.g. `C.7.1.1`.
    section: String,
    name: String,
    /// The `xml:id` of its attribute table, if it has one.
    table: Option<String>,
    /// Further attribute tables directly in the section, to check that the first includes them.
    others: Vec<String>,
}

struct IodInfo {
    name: String,
    section: String,
    /// The IOD's section (the module table's, if none encloses it titled "… IOD").
    section_node: NodeId,
    table: NodeId,
    table_label: String,
    rows: Vec<ModuleRow>,
    /// The `xml:id` of its functional group macro table, its own or the one it refers to.
    functional_groups: Option<String>,
}

/// An IOD's functional group macro table (PS3.3 §C.7.6.16, e.g. Table A.38-2).
struct FunctionalGroupTable {
    /// The label, e.g. `A.38-2`.
    label: String,
    /// The caption, e.g. `Enhanced CT Image Functional Group Macros`.
    caption: String,
    rows: Vec<FunctionalGroupRow>,
}

/// One row of a functional group macro table.
struct FunctionalGroupRow {
    /// The `xml:id` of the macro's attribute table.
    table: String,
    usage: UsageInfo,
    /// The variant of `Placement`: `Any`, `Shared` or `PerFrame` (see [`placement`]).
    placement: &'static str,
}

/// The section of a functional group macro, as [`ModuleInfo`]: to check that its first table
/// includes the others.
struct MacroSection {
    section: String,
    name: String,
    table: String,
    others: Vec<String>,
}

struct ModuleRow {
    ie: String,
    /// The module's section `xml:id`.
    module: String,
    usage: UsageInfo,
}

/// A module's usage in an IOD; Mandatory and User Option with the text after the letter, if any.
enum UsageInfo {
    Mandatory(Option<String>),
    Conditional(String),
    UserOption(Option<String>),
}

/// A SOP Class row of PS3.4.
struct SopRow {
    table: String,
    name: String,
    uid: String,
    /// The `targetptr` of the PS3.3 section of its IOD.
    target: Option<String>,
}

/// Something the generator could not read cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Finding {
    kind: Kind,
    /// Where: `Table C.7-1`, `Table B.5-1 (PS3.4)`, …
    place: String,
    /// The row or item, quoted.
    what: String,
}

/// The kinds of findings, in the order `UNPARSED.md` lists them. Each says what was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    FunctionalGroupsWithoutIod,
    FunctionalGroupWithoutTable,
    FunctionalGroupsMissing,
    ModuleWithoutReference,
    ModuleWithoutTable,
    RowShape,
    RowTag,
    RowType,
    IncludeWithoutTable,
    IncludeNotAttributeTable,
    SelectionCaseUnread,
    UnderDroppedRow,
    SopUnresolved,
    SopDuplicate,
    RetiredWithoutReplacement,
    ValuesConditional,
    ValuesExtend,
    ValuesOtherAttribute,
    ValuesNotPlain,
    ValuesNotComparable,
    ValuesSectionUntied,
    ValuesSectionUnreferenced,
    UsageWithoutCondition,
    ConditionNotFound,
    OverrideUnread,
    IncludeTypeSpecialized,
    IncludeConditionInlined,
    PlacementUnread,
    FunctionalGroupsWithoutModule,
    RepeatingGroup,
    TagNotInDictionary,
    NestingSkipped,
    ModuleTableInSubsection,
    ModuleOtherTables,
    FunctionalGroupOtherTables,
    UidNotInRegistry,
}

impl Kind {
    /// Whether the item is left out of the tables (rather than kept, simplified).
    fn dropped(self) -> bool {
        self <= Kind::ValuesSectionUnreferenced
    }

    fn title(self) -> &'static str {
        match self {
            Kind::FunctionalGroupsWithoutIod => {
                "Functional group macro tables in no IOD's section: not generated"
            }
            Kind::FunctionalGroupWithoutTable => {
                "Functional group macro rows whose Section has no attribute table: left out of the \
                 IOD's functional groups"
            }
            Kind::FunctionalGroupsMissing => {
                "IODs with a module that holds functional groups but no functional group macro \
                 table: generated with no functional groups"
            }
            Kind::ModuleWithoutReference => {
                "IOD rows whose Reference is not a section: the row is left out of the IOD"
            }
            Kind::ModuleWithoutTable => {
                "Modules whose section has no attribute table: generated with no entries"
            }
            Kind::RowShape => {
                "Rows that are neither an attribute (four cells) nor an inclusion: left out"
            }
            Kind::RowTag => "Attribute rows whose Tag is not a tag: left out",
            Kind::RowType => "Attribute rows whose Type is not 1, 1C, 2, 2C or 3: left out",
            Kind::IncludeWithoutTable => "Inclusions that reference no table: left out",
            Kind::IncludeNotAttributeTable => {
                "Inclusions of a table that is not an attribute table: left out"
            }
            Kind::SelectionCaseUnread => {
                "Sections of a selection's cases (\"Include Record Selection Keys\", §F.5) with a \
                 value but no attribute table, or a table but no value: left out of the selection"
            }
            Kind::UnderDroppedRow => "Rows nested in a row that was left out: left out",
            Kind::SopUnresolved => {
                "SOP Classes whose IOD reference resolves to no single IOD table: left out"
            }
            Kind::SopDuplicate => "SOP Classes listed twice: the first row is kept",
            Kind::RetiredWithoutReplacement => {
                "Retired SOP Classes of Table B.6-1 (PS3.4) whose name no class of Table B.5-1 \
                 has: left out of the replacements, the class has none"
            }
            Kind::ValuesConditional => {
                "Value lists that apply under a condition or to one case only (\"Enumerated Values \
                 if …\", \"… when …\", \"Defined Terms for CT\"): left out"
            }
            Kind::ValuesExtend => {
                "Value lists that add to a list elsewhere (\"… plus the following\"): left out"
            }
            Kind::ValuesOtherAttribute => {
                "Value lists in an attribute's description titled for another attribute: left out"
            }
            Kind::ValuesNotPlain => {
                "Value lists with an entry that is not a value (a pattern, a range, a \
                 placeholder; for a numeric VR, not a number): the list is left out"
            }
            Kind::ValuesNotComparable => {
                "Value lists of an attribute whose VR has no values to compare (AT, SQ, OB, …, \
                 or a tag the dictionary does not know): left out"
            }
            Kind::ValuesSectionUntied => {
                "Value lists in a section an attribute's description refers to that neither the \
                 list's title, its lead paragraph nor the section's title ties to the attribute: \
                 left out"
            }
            Kind::ValuesSectionUnreferenced => {
                "Value lists in a section no attribute description of the tables refers to: \
                 left out"
            }
            Kind::UsageWithoutCondition => {
                "Usage C without a condition: kept as Conditional with an empty condition"
            }
            Kind::ConditionNotFound => {
                "Type 1C or 2C attributes whose condition was not found in the description: kept, \
                 condition None"
            }
            Kind::OverrideUnread => {
                "Attributes and modules said to override another module's in words that are not \
                 read as a Type override (of the values allowed, of the value's meaning, of every \
                 attribute of a module): kept, without a type override"
            }
            Kind::IncludeTypeSpecialized => {
                "Attribute types specialized in an inclusion's description (\"in this Module, \
                 Attribute … is Type 1C\", \"specialized to be Type …\", \"shall be Type 3\"): \
                 kept as the macro's type"
            }
            Kind::IncludeConditionInlined => {
                "Conditional inclusions inlined, because rows below them extend a sequence of the \
                 macro: the macro's rows kept in its place, the condition dropped"
            }
            Kind::PlacementUnread => {
                "Functional group macro usages that say where the macro may be used in words the \
                 generator does not read: kept, placement Any"
            }
            Kind::FunctionalGroupsWithoutModule => {
                "IODs with a functional group macro table but no module that holds functional \
                 groups: kept"
            }
            Kind::RepeatingGroup => {
                "Repeating-group attributes (`xx` in the tag): kept with the group's lowest tag, \
                 which `Attribute::matches` matches in the other groups of the range"
            }
            Kind::TagNotInDictionary => {
                "Tags the dictionary has no constant for: kept as a literal tag"
            }
            Kind::NestingSkipped => {
                "Rows nested below an inclusion (they extend the items of a sequence of the \
                 included macro): kept beside the inclusion, at its level"
            }
            Kind::ModuleTableInSubsection => {
                "Modules whose attribute table is in a subsection: that table is used"
            }
            Kind::ModuleOtherTables => {
                "Modules with further attribute tables in their section that the first does not \
                 include: only the first is used"
            }
            Kind::FunctionalGroupOtherTables => {
                "Functional group macros with further attribute tables in their section that the \
                 first does not include: only the first is used"
            }
            Kind::UidNotInRegistry => "SOP Class UIDs PS3.6 does not list: kept as a literal UID",
        }
    }
}

struct Generator<'a, 'input> {
    doc: &'a Document<'input>,
    ids: HashMap<&'a str, Node<'a, 'input>>,
    iods: Vec<IodInfo>,
    /// Module section `xml:id` → module.
    modules: BTreeMap<String, ModuleInfo>,
    /// Table `xml:id` → table, for every module's table and every included one.
    tables: BTreeMap<String, Table>,
    /// The `xml:id`s of the included tables (the macros).
    included: BTreeSet<String>,
    findings: Vec<Finding>,
    /// The tables being read, to inline only a macro that is not (see [`Generator::inline`]).
    reading: BTreeSet<String>,
    /// The VRs of the tags, as [`Dictionary::vrs`]; empty where the generator is not given them.
    vrs: HashMap<(u32, u32), Vec<String>>,
    /// The value lists in sections that an attribute's description refers to, and whether one
    /// of those attributes was tied to the list.
    section_lists: HashMap<NodeId, bool>,
    /// The value lists in sections that have a finding already: a section is referred to by
    /// many rows, its list is reported once.
    reported_lists: HashSet<NodeId>,
    /// The functional group macro tables of Annex A met by [`Generator::read_iods`].
    functional_group_nodes: Vec<NodeId>,
    /// Functional group macro table `xml:id` → its rows, for those an IOD has.
    functional_groups: BTreeMap<String, FunctionalGroupTable>,
    /// The sections of the functional group macros, each once.
    macro_sections: Vec<MacroSection>,
}

impl<'a, 'input> Generator<'a, 'input> {
    fn new(doc: &'a Document<'input>) -> Self {
        let ids = doc
            .descendants()
            .filter_map(|n| n.attribute((XML_NS, "id")).map(|id| (id, n)))
            .collect();
        Generator {
            doc,
            ids,
            iods: Vec::new(),
            modules: BTreeMap::new(),
            tables: BTreeMap::new(),
            included: BTreeSet::new(),
            findings: Vec::new(),
            reading: BTreeSet::new(),
            vrs: HashMap::new(),
            section_lists: HashMap::new(),
            reported_lists: HashSet::new(),
            functional_group_nodes: Vec::new(),
            functional_groups: BTreeMap::new(),
            macro_sections: Vec::new(),
        }
    }

    fn find(&mut self, kind: Kind, place: impl Into<String>, what: impl AsRef<str>) {
        self.findings.push(Finding {
            kind,
            place: place.into(),
            what: quote(what.as_ref()),
        });
    }

    fn attribute_count(&self) -> usize {
        fn count(items: &[Item]) -> usize {
            items
                .iter()
                .map(|i| match i {
                    Item::Attribute { items, .. } => 1 + count(items),
                    Item::Include { .. } | Item::Any { .. } | Item::Select { .. } => 0,
                })
                .sum()
        }
        self.tables.values().map(|t| count(&t.items)).sum()
    }

    /// The value lists of the tables: of Enumerated Values, of Defined Terms.
    fn value_list_count(&self) -> (usize, usize) {
        fn count(items: &[Item], out: &mut (usize, usize)) {
            for item in items {
                if let Item::Attribute { items, values, .. } = item {
                    for list in values {
                        if list.defined {
                            out.1 += 1;
                        } else {
                            out.0 += 1;
                        }
                    }
                    count(items, out);
                }
            }
        }
        let mut out = (0, 0);
        let used = self.used_tables();
        for (_, table) in self.tables.iter().filter(|(id, _)| used.contains(id)) {
            count(&table.items, &mut out);
        }
        out
    }

    /// The tables a module has or a table includes; a macro read only to be inlined is not
    /// otherwise used.
    fn used_tables(&self) -> BTreeSet<&String> {
        self.modules
            .values()
            .filter_map(|m| m.table.as_ref())
            .chain(&self.included)
            .collect()
    }

    // ---- What `standard diff` compares ----------------------------------------------------

    /// The IOD records of [`Records::iods`]: per IOD its section and table, then a record per
    /// module row and per functional group macro, each a child of the IOD's.
    fn iod_records(&self) -> Vec<Record> {
        let mut out = Vec::new();
        let mut seen = HashMap::new();
        for iod in &self.iods {
            let key = unique_key(&mut seen, iod.name.clone());
            let functional_groups = iod
                .functional_groups
                .as_ref()
                .and_then(|id| self.functional_groups.get(id))
                .map_or_else(String::new, |t| format!("Table {}", t.label));
            out.push(
                Record::new(&key, &key)
                    .field("section", &iod.section)
                    .field("table", format!("Table {}", iod.table_label))
                    .field("functional groups", functional_groups),
            );
            for row in &iod.rows {
                let (name, section) = self
                    .modules
                    .get(&row.module)
                    .map_or((row.module.as_str(), ""), |m| {
                        (m.name.as_str(), m.section.as_str())
                    });
                let child = unique_key(&mut seen, format!("{key} › {name}"));
                out.push(
                    Record::new(&child, &child)
                        .parent(&key)
                        .field("IE", &row.ie)
                        .field("section", section)
                        .behavior_field("usage", usage_text(&row.usage)),
                );
            }
            let rows = iod
                .functional_groups
                .as_ref()
                .and_then(|id| self.functional_groups.get(id))
                .map_or(&[][..], |t| t.rows.as_slice());
            for row in rows {
                let (label, caption) = self
                    .tables
                    .get(&row.table)
                    .map_or(("", row.table.as_str()), |t| {
                        (t.label.as_str(), t.caption.as_str())
                    });
                let child = unique_key(&mut seen, format!("{key} › functional group {caption}"));
                out.push(
                    Record::new(&child, &child)
                        .parent(&key)
                        .field("table", format!("Table {label}"))
                        .behavior_field("usage", usage_text(&row.usage))
                        .field("placement", row.placement),
                );
            }
        }
        out
    }

    /// The attribute table records of [`Records::attributes`]: per table its caption and
    /// section, then a record per row, each a child of its table's or its sequence's.
    fn attribute_records(&self, names: &HashMap<(u32, u32), String>) -> Vec<Record> {
        let mut out = Vec::new();
        let used = self.used_tables();
        for (_, table) in self.tables.iter().filter(|(id, _)| used.contains(id)) {
            let mut seen = HashMap::new();
            let key = format!("Table {}", table.label);
            out.push(
                Record::new(&key, format!("{key} {}", table.caption))
                    .field("caption", &table.caption)
                    .field("section", &table.section),
            );
            self.item_records(&table.items, &key, names, &mut seen, &mut out);
        }
        out
    }

    fn item_records(
        &self,
        items: &[Item],
        parent: &str,
        names: &HashMap<(u32, u32), String>,
        seen: &mut HashMap<String, usize>,
        out: &mut Vec<Record>,
    ) {
        for item in items {
            match item {
                Item::Attribute {
                    tag,
                    mask,
                    kind,
                    condition,
                    items,
                    values,
                    overrides,
                } => {
                    let tag_text = crate::codegen::fmt_pattern(*tag, *mask);
                    let key = unique_key(seen, format!("{parent} › {tag_text}"));
                    let label = match names.get(&(*tag, *mask)) {
                        Some(name) => format!("{key} {name}"),
                        None => key.clone(),
                    };
                    out.push(
                        Record::new(&key, label)
                            .parent(parent)
                            .behavior_field("Type", type_text(kind))
                            .behavior_field("condition", condition.clone().unwrap_or_default())
                            .behavior_field("values", values_text(values))
                            .behavior_field("overrides", overrides_text(overrides)),
                    );
                    self.item_records(items, &key, names, seen, out);
                }
                Item::Include { id, condition } => {
                    let label = self
                        .ids
                        .get(id.as_str())
                        .and_then(|n| n.attribute("label"))
                        .unwrap_or(id);
                    let key = unique_key(seen, format!("{parent} › Include Table {label}"));
                    out.push(
                        Record::new(&key, &key)
                            .parent(parent)
                            .behavior_field("condition", condition.clone().unwrap_or_default()),
                    );
                }
                Item::Any {
                    kind, description, ..
                } => {
                    let first = description.lines().next().unwrap_or_default();
                    let key = unique_key(seen, format!("{parent} › {first}"));
                    out.push(
                        Record::new(&key, &key)
                            .parent(parent)
                            .behavior_field("Type", type_text(kind)),
                    );
                }
                Item::Select { by, cases } => {
                    let by = crate::codegen::fmt_pattern(*by, u32::MAX);
                    let key = unique_key(seen, format!("{parent} › selection by {by}"));
                    let cases: Vec<String> = cases
                        .iter()
                        .map(|(value, id)| {
                            let label = self
                                .ids
                                .get(id.as_str())
                                .and_then(|n| n.attribute("label"))
                                .unwrap_or(id);
                            format!("{value}: Table {label}")
                        })
                        .collect();
                    out.push(
                        Record::new(&key, &key)
                            .parent(parent)
                            .field("cases", cases.join("; ")),
                    );
                }
            }
        }
    }

    // ---- Text -----------------------------------------------------------------------------

    /// The text of `node` with cross-references spelled out ("Section C.7.1.5", "Table 10-18",
    /// "PS3.16 CID 7021"), the standard's zero-width spaces removed and whitespace collapsed.
    fn text(&self, node: Node<'_, '_>) -> String {
        let mut raw = String::new();
        self.collect_text(node, &mut raw);
        normalize(&raw)
    }

    fn collect_text(&self, node: Node<'_, '_>, out: &mut String) {
        for child in node.children() {
            if child.is_text() {
                out.push_str(child.text().unwrap_or_default());
            } else if child.has_tag_name("xref") {
                out.push_str(&self.xref_label(child.attribute("linkend").unwrap_or_default()));
            } else if child.has_tag_name("olink") {
                out.push_str(&olink_label(
                    child.attribute("targetdoc").unwrap_or_default(),
                    child.attribute("targetptr").unwrap_or_default(),
                ));
            } else if child.is_element() {
                out.push(' ');
                self.collect_text(child, out);
                out.push(' ');
            }
        }
    }

    fn xref_label(&self, linkend: &str) -> String {
        let Some(target) = self.ids.get(linkend) else {
            return linkend.to_owned();
        };
        let label = target.attribute("label").unwrap_or_default();
        let kind = target.tag_name().name();
        match kind {
            "section" => format!("Section {label}"),
            "table" => format!("Table {label}"),
            "figure" => format!("Figure {label}"),
            "chapter" => format!("Chapter {label}"),
            "appendix" => format!("Annex {label}"),
            "example" => format!("Example {label}"),
            "equation" => format!("Equation {label}"),
            _ if !label.is_empty() => label.to_owned(),
            _ => linkend.to_owned(),
        }
    }

    fn header(&self, table: Node<'_, '_>) -> Vec<String> {
        table
            .children()
            .find(|n| n.has_tag_name("thead"))
            .and_then(|head| head.children().find(|n| n.has_tag_name("tr")))
            .map(|tr| {
                tr.children()
                    .filter(|n| n.has_tag_name("th") || n.has_tag_name("td"))
                    .map(|c| self.text(c))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn is_attribute_table(&self, table: Node<'_, '_>) -> bool {
        let header = self.header(table);
        header.len() >= 4 && header[1] == "Tag" && header[2] == "Type"
    }

    fn section_label(node: Node<'_, '_>) -> String {
        node.ancestors()
            .skip(1)
            .find(|n| n.has_tag_name("section"))
            .and_then(|s| s.attribute("label"))
            .unwrap_or_default()
            .to_owned()
    }

    fn title(&self, node: Node<'_, '_>) -> String {
        node.children()
            .find(|n| n.has_tag_name("title"))
            .map(|t| self.text(t))
            .unwrap_or_default()
    }

    // ---- PS3.4: the SOP Classes ---------------------------------------------------------------

    fn read_sop_tables(&mut self, doc04: &Document<'_>) -> Result<Vec<SopRow>, String> {
        let part04 = Generator::new(doc04);
        let mut rows = Vec::new();
        for id in SOP_TABLES {
            let table = part04
                .ids
                .get(id)
                .copied()
                .filter(|n| n.has_tag_name("table"))
                .ok_or_else(|| format!("part04.xml: table {id} not found"))?;
            let header = part04.header(table);
            let column = |name: &str| {
                header
                    .iter()
                    .position(|h| h.starts_with(name))
                    .ok_or_else(|| format!("part04.xml: {id} has no column {name:?}: {header:?}"))
            };
            let (name_col, uid_col, iod_col) = (
                column("SOP Class Name")?,
                column("SOP Class UID")?,
                column("IOD Specification")?,
            );
            let label = table.attribute("label").unwrap_or_default();
            for row in grid(table, header.len()) {
                let cell = |i: usize| row.get(i).copied().flatten();
                let name = cell(name_col).map(|c| part04.text(c)).unwrap_or_default();
                let uid = cell(uid_col).map(|c| part04.text(c)).unwrap_or_default();
                let target = cell(iod_col).and_then(|c| {
                    c.descendants()
                        .find(|n| {
                            n.has_tag_name("olink") && n.attribute("targetdoc") == Some("PS3.3")
                        })
                        .and_then(|n| n.attribute("targetptr"))
                        .map(str::to_owned)
                });
                rows.push(SopRow {
                    table: format!("Table {label} (PS3.4)"),
                    name,
                    uid,
                    target,
                });
            }
        }
        Ok(rows)
    }

    fn resolve_sop_classes(&mut self, rows: &[SopRow], dict: &Dictionary) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        for row in rows {
            let what = format!(
                "{} {} → {}",
                row.uid,
                row.name,
                row.target.as_deref().unwrap_or("?")
            );
            let target = row.target.as_deref().and_then(|t| self.ids.get(t).copied());
            let matches: Vec<usize> = match target {
                Some(target) => self
                    .iods
                    .iter()
                    .enumerate()
                    .filter(|(_, iod)| {
                        self.doc
                            .get_node(iod.table)
                            .is_some_and(|t| t.ancestors().any(|a| a == target))
                    })
                    .map(|(i, _)| i)
                    .collect(),
                None => Vec::new(),
            };
            let [iod] = matches.as_slice() else {
                self.find(Kind::SopUnresolved, row.table.clone(), &what);
                continue;
            };
            if !is_uid(&row.uid) {
                self.find(Kind::SopUnresolved, row.table.clone(), &what);
                continue;
            }
            if out.iter().any(|(uid, _)| *uid == row.uid) {
                self.find(Kind::SopDuplicate, row.table.clone(), &what);
                continue;
            }
            if !dict.uids.contains_key(&row.uid) {
                self.find(Kind::UidNotInRegistry, row.table.clone(), &what);
            }
            out.push((row.uid.clone(), *iod));
        }
        out.sort();
        out
    }

    /// Reads PS3.4 Table B.6-1, the retired storage SOP Classes, and pairs each with the SOP
    /// Class of Table B.5-1 (in `sop_rows`) of the same name, which replaces it (§B.6: "replaced
    /// by new Standard SOP Classes shown in Table B.5-1"). A retired class whose name no class
    /// has is a [`Kind::RetiredWithoutReplacement`] finding; a malformed table, a name two
    /// classes have, or no pairing at all fails. Returns (retired UID, replacing UID), sorted by
    /// the retired UID.
    fn read_retired_sop_classes(
        &mut self,
        doc04: &Document<'_>,
        sop_rows: &[SopRow],
    ) -> Result<Vec<(String, String)>, String> {
        let part04 = Generator::new(doc04);
        let id = RETIRED_SOP_TABLE;
        let table = part04
            .ids
            .get(id)
            .copied()
            .filter(|n| n.has_tag_name("table"))
            .ok_or_else(|| format!("part04.xml: table {id} not found"))?;
        let header = part04.header(table);
        let column = |name: &str| {
            header
                .iter()
                .position(|h| h.starts_with(name))
                .ok_or_else(|| format!("part04.xml: {id} has no column {name:?}: {header:?}"))
        };
        let (name_col, uid_col) = (column("SOP Class Name")?, column("SOP Class UID")?);
        let label = table.attribute("label").unwrap_or_default();
        let place = format!("Table {label} (PS3.4)");
        let rows: Vec<(String, String)> = grid(table, header.len())
            .into_iter()
            .map(|row| {
                let cell = |i: usize| row.get(i).copied().flatten();
                let text = |i: usize| cell(i).map(|c| part04.text(c)).unwrap_or_default();
                (text(name_col), text(uid_col))
            })
            .collect();
        let pairs = pair_retired(&rows, sop_rows)?;
        for (name, uid) in &rows {
            if !pairs.iter().any(|(retired, _)| retired == uid) {
                self.find(
                    Kind::RetiredWithoutReplacement,
                    place.clone(),
                    format!("{uid} {name}"),
                );
            }
        }
        if pairs.is_empty() {
            return Err(format!(
                "part04.xml: no retired SOP Class of {id} has the name of a class of \
                 {REPLACING_SOP_TABLE}"
            ));
        }
        Ok(pairs)
    }

    // ---- PS3.3 Annex A: the IODs ------------------------------------------------------------

    fn read_iods(&mut self, sop_rows: &[SopRow]) {
        let targets: Vec<Node<'a, 'input>> = sop_rows
            .iter()
            .filter_map(|r| r.target.as_deref())
            .filter_map(|t| self.ids.get(t).copied())
            .collect();
        let tables: Vec<Node<'a, 'input>> = self
            .doc
            .descendants()
            .filter(|n| n.has_tag_name("table"))
            .collect();
        for table in tables {
            let header = self.header(table);
            let label = table.attribute("label").unwrap_or_default().to_owned();
            let in_annex_a = label.starts_with("A.");
            let iod_section = table
                .ancestors()
                .skip(1)
                .find(|n| n.has_tag_name("section") && self.title(*n).ends_with(" IOD"));
            if header.len() >= 3 && header[..3] == FUNCTIONAL_GROUP_HEADER && in_annex_a {
                self.functional_group_nodes.push(table.id());
                continue;
            }
            if header.len() < 4 || header[..4] != IOD_HEADER {
                continue;
            }
            let targeted = targets.iter().any(|t| table.ancestors().any(|a| a == *t));
            if !in_annex_a && !targeted {
                continue;
            }
            let section = iod_section.unwrap_or_else(|| {
                table
                    .ancestors()
                    .find(|n| n.has_tag_name("section"))
                    .unwrap_or(table)
            });
            let iod = IodInfo {
                name: self.title(section),
                section: section.attribute("label").unwrap_or_default().to_owned(),
                section_node: section.id(),
                table: table.id(),
                table_label: label.clone(),
                rows: self.read_iod_rows(table, &header, &label),
                functional_groups: None,
            };
            self.iods.push(iod);
        }
    }

    fn read_iod_rows(
        &mut self,
        table: Node<'a, 'input>,
        header: &[String],
        label: &str,
    ) -> Vec<ModuleRow> {
        let place = format!("Table {label}");
        let mut rows = Vec::new();
        for row in grid(table, header.len()) {
            let cell = |i: usize| row.get(i).copied().flatten();
            let ie = cell(0).map(|c| self.text(c)).unwrap_or_default();
            let module_name = cell(1).map(|c| self.text(c)).unwrap_or_default();
            let reference = cell(2).and_then(|c| {
                c.descendants()
                    .find(|n| n.has_tag_name("xref"))
                    .and_then(|x| x.attribute("linkend"))
                    .filter(|l| self.ids.get(l).is_some_and(|n| n.has_tag_name("section")))
            });
            let usage_text = cell(3).map(|c| self.text(c)).unwrap_or_default();
            let Some(reference) = reference else {
                let what = format!("{ie} | {module_name} | {usage_text}");
                self.find(Kind::ModuleWithoutReference, place.clone(), what);
                continue;
            };
            let usage = self.parse_usage(&usage_text, &place, &module_name);
            self.add_module(reference);
            rows.push(ModuleRow {
                ie,
                module: reference.to_owned(),
                usage,
            });
        }
        rows
    }

    fn parse_usage(&mut self, text: &str, place: &str, module: &str) -> UsageInfo {
        let mut chars = text.chars();
        let letter = chars.next();
        let rest = chars
            .as_str()
            .trim_start_matches([' ', '-', '\u{2013}', '\u{2014}', ':'])
            .trim();
        let what = format!("{module}: {text}");
        match letter {
            Some('M') | Some('U') => {
                let note = (!rest.is_empty()).then(|| rest.to_owned());
                if letter == Some('M') {
                    UsageInfo::Mandatory(note)
                } else {
                    UsageInfo::UserOption(note)
                }
            }
            Some('C') => {
                if rest.is_empty() {
                    self.find(Kind::UsageWithoutCondition, place, what);
                }
                UsageInfo::Conditional(rest.to_owned())
            }
            _ => {
                // Not a usage the standard defines: read as a condition, which keeps its text.
                self.find(Kind::UsageWithoutCondition, place, what);
                UsageInfo::Conditional(text.to_owned())
            }
        }
    }

    fn add_module(&mut self, section_id: &str) {
        if self.modules.contains_key(section_id) {
            return;
        }
        let Some(section) = self.ids.get(section_id).copied() else {
            return;
        };
        let label = section.attribute("label").unwrap_or_default().to_owned();
        let name = self.title(section);
        let direct: Vec<Node<'a, 'input>> = direct_tables(section)
            .into_iter()
            .filter(|t| self.is_attribute_table(*t))
            .collect();
        let id_of = |t: &Node<'_, '_>| t.attribute((XML_NS, "id")).unwrap_or_default().to_owned();
        let (table, others) = if let Some((first, rest)) = direct.split_first() {
            (Some(id_of(first)), rest.iter().map(id_of).collect())
        } else if let Some(nested) = section
            .descendants()
            .find(|n| n.has_tag_name("table") && self.is_attribute_table(*n))
        {
            let what = format!(
                "{name}: Table {}",
                nested.attribute("label").unwrap_or_default()
            );
            self.find(
                Kind::ModuleTableInSubsection,
                format!("Section {label}"),
                what,
            );
            (Some(id_of(&nested)), Vec::new())
        } else {
            self.find(Kind::ModuleWithoutTable, format!("Section {label}"), &name);
            (None, Vec::new())
        };
        if let Some(table) = &table {
            self.read_table(table);
        }
        let paragraphs: Vec<String> = section
            .children()
            .filter(|n| !n.has_tag_name("section") && !n.has_tag_name("table"))
            .flat_map(|n| n.descendants().filter(|n| n.has_tag_name("para")))
            .map(|p| self.text(p))
            .collect();
        for sentence in paragraphs.iter().flat_map(|p| sentences(p)) {
            if overrides_all(sentence) {
                self.find(
                    Kind::OverrideUnread,
                    format!("Section {label}"),
                    format!("{name}: {sentence}"),
                );
            }
        }
        self.modules.insert(
            section_id.to_owned(),
            ModuleInfo {
                section: label,
                name,
                table,
                others,
            },
        );
    }

    // ---- PS3.3 §C.7.6.16: the functional group macros of the IODs ---------------------------

    /// Reads the functional group macro tables [`Generator::read_iods`] met, each for the IOD of
    /// the nearest enclosing section titled "… IOD"; then gives each IOD that uses a module
    /// holding functional groups and has no table the one its "… Functional Group …" section
    /// refers to (§A.36.4.4).
    fn read_functional_groups(&mut self) {
        for node in std::mem::take(&mut self.functional_group_nodes) {
            let Some(table) = self.doc.get_node(node) else {
                continue;
            };
            let label = table.attribute("label").unwrap_or_default().to_owned();
            let id = table
                .attribute((XML_NS, "id"))
                .unwrap_or_default()
                .to_owned();
            let section = table
                .ancestors()
                .skip(1)
                .find(|n| n.has_tag_name("section") && self.title(*n).ends_with(" IOD"));
            let owners: Vec<usize> = section
                .map(|s| s.attribute("label").unwrap_or_default())
                .map(|s| {
                    (0..self.iods.len())
                        .filter(|i| self.iods[*i].section == s)
                        .collect()
                })
                .unwrap_or_default();
            let caption = table
                .children()
                .find(|n| n.has_tag_name("caption"))
                .map(|c| self.text(c))
                .unwrap_or_default();
            if owners.is_empty() {
                self.find(
                    Kind::FunctionalGroupsWithoutIod,
                    format!("Table {label}"),
                    caption,
                );
                continue;
            }
            let rows = self.read_functional_group_rows(table, &label);
            self.functional_groups.insert(
                id.clone(),
                FunctionalGroupTable {
                    label,
                    caption,
                    rows,
                },
            );
            for owner in owners {
                self.iods[owner].functional_groups = Some(id.clone());
            }
        }

        for index in 0..self.iods.len() {
            let iod = &self.iods[index];
            let holds = iod.rows.iter().any(|row| {
                self.modules.get(&row.module).is_some_and(|m| {
                    FUNCTIONAL_GROUP_SEQUENCES
                        .iter()
                        .any(|(section, _)| *section == m.section)
                })
            });
            let place = format!("Table {}", iod.table_label);
            let (name, section) = (iod.name.clone(), iod.section_node);
            match (holds, iod.functional_groups.is_some()) {
                (true, false) => {
                    let referred = self.referred_functional_groups(section);
                    if referred.is_some() {
                        self.iods[index].functional_groups = referred;
                    } else {
                        self.find(Kind::FunctionalGroupsMissing, place, name);
                    }
                }
                (false, true) => self.find(Kind::FunctionalGroupsWithoutModule, place, name),
                _ => {}
            }
        }
    }

    /// The functional group macro table that a section titled "… Functional Group …" in the IOD
    /// section `section` refers to, if it is one that was read: "Table A.36-2 specifies the use
    /// of the Functional Group Macros used in the Multi-frame Functional Groups Module for the
    /// Enhanced MR Color Image IOD." (§A.36.4.4).
    fn referred_functional_groups(&self, section: NodeId) -> Option<String> {
        let section = self.doc.get_node(section)?;
        section
            .descendants()
            .filter(|n| n.has_tag_name("section") && self.title(*n).contains("Functional Group"))
            .flat_map(|s| {
                s.children()
                    .filter(|n| n.has_tag_name("para"))
                    .flat_map(|p| p.descendants().filter(|n| n.has_tag_name("xref")))
            })
            .filter_map(|x| x.attribute("linkend"))
            .find(|l| self.functional_groups.contains_key(*l))
            .map(str::to_owned)
    }

    /// The rows of the functional group macro table `table`, labelled `label`: each row's macro
    /// (the first attribute table directly in the section its Section cell references, read and
    /// generated as a macro), usage and placement.
    fn read_functional_group_rows(
        &mut self,
        table: Node<'a, 'input>,
        label: &str,
    ) -> Vec<FunctionalGroupRow> {
        let place = format!("Table {label}");
        let mut rows = Vec::new();
        for row in grid(table, FUNCTIONAL_GROUP_HEADER.len()) {
            let cell = |i: usize| row.get(i).copied().flatten();
            let name = cell(0).map(|c| self.text(c)).unwrap_or_default();
            let reference = cell(1).map(|c| self.text(c)).unwrap_or_default();
            let usage_text = cell(2).map(|c| self.text(c)).unwrap_or_default();
            let section = cell(1).and_then(|c| {
                c.descendants()
                    .filter(|n| n.has_tag_name("xref"))
                    .filter_map(|x| x.attribute("linkend"))
                    .find_map(|l| {
                        self.ids
                            .get(l)
                            .copied()
                            .filter(|n| n.has_tag_name("section"))
                    })
            });
            let tables: Vec<Node<'a, 'input>> = section
                .map(direct_tables)
                .unwrap_or_default()
                .into_iter()
                .filter(|t| self.is_attribute_table(*t))
                .collect();
            let (Some(section), Some((first, others))) = (section, tables.split_first()) else {
                let what = format!("{name} | {reference} | {usage_text}");
                self.find(Kind::FunctionalGroupWithoutTable, place.clone(), what);
                continue;
            };
            let id_of =
                |t: &Node<'_, '_>| t.attribute((XML_NS, "id")).unwrap_or_default().to_owned();
            let id = id_of(first);
            let section_label = section.attribute("label").unwrap_or_default();
            if !self
                .macro_sections
                .iter()
                .any(|s| s.section == section_label)
            {
                self.macro_sections.push(MacroSection {
                    section: section_label.to_owned(),
                    name: self.title(section),
                    table: id.clone(),
                    others: others.iter().map(id_of).collect(),
                });
            }
            self.read_table(&id);
            self.included.insert(id.clone());
            let usage = self.parse_usage(&usage_text, &place, &name);
            let placement = placement(&usage_text).unwrap_or_else(|| {
                self.find(
                    Kind::PlacementUnread,
                    place.clone(),
                    format!("{name}: {usage_text}"),
                );
                "Any"
            });
            rows.push(FunctionalGroupRow {
                table: id,
                usage,
                placement,
            });
        }
        rows
    }

    // ---- PS3.3 Annex C, Section 10, …: the attribute tables ---------------------------------

    /// Reads every table the tables read so far include, and those they include, and so on.
    fn read_macros(&mut self) {
        loop {
            let pending: Vec<String> = self
                .tables
                .values()
                .flat_map(|t| includes(&t.items))
                .filter(|id| !self.tables.contains_key(id))
                .collect();
            if pending.is_empty() {
                break;
            }
            for id in pending {
                self.read_table(&id);
            }
        }
        let included: Vec<String> = self
            .tables
            .values()
            .flat_map(|t| includes(&t.items))
            .collect();
        for id in included {
            self.included.insert(id);
        }
    }

    /// A module's further attribute tables must be included by its first (directly or through
    /// macros); otherwise their attributes are not in the module.
    fn check_module_tables(&mut self) {
        let mut missing = Vec::new();
        for module in self.modules.values() {
            let Some(first) = &module.table else {
                continue;
            };
            let reachable = self.reachable(first);
            for other in &module.others {
                if !reachable.contains(other) {
                    let label = self
                        .ids
                        .get(other.as_str())
                        .and_then(|n| n.attribute("label"))
                        .unwrap_or_default();
                    missing.push((
                        format!("Section {}", module.section),
                        format!("{}: Table {label} is not included", module.name),
                    ));
                }
            }
        }
        for (place, what) in missing {
            self.find(Kind::ModuleOtherTables, place, what);
        }
        let mut missing = Vec::new();
        for section in &self.macro_sections {
            let reachable = self.reachable(&section.table);
            for other in section.others.iter().filter(|o| !reachable.contains(o)) {
                let label = self
                    .ids
                    .get(other.as_str())
                    .and_then(|n| n.attribute("label"))
                    .unwrap_or_default();
                missing.push((
                    format!("Section {}", section.section),
                    format!("{}: Table {label} is not included", section.name),
                ));
            }
        }
        for (place, what) in missing {
            self.find(Kind::FunctionalGroupOtherTables, place, what);
        }
    }

    fn reachable(&self, from: &str) -> Vec<String> {
        let mut seen = vec![from.to_owned()];
        let mut index = 0;
        while let Some(id) = seen.get(index).cloned() {
            index += 1;
            if let Some(table) = self.tables.get(&id) {
                for next in includes(&table.items) {
                    if !seen.contains(&next) {
                        seen.push(next);
                    }
                }
            }
        }
        seen
    }

    fn read_table(&mut self, id: &str) {
        if self.tables.contains_key(id) {
            return;
        }
        let Some(table) = self.ids.get(id).copied() else {
            return;
        };
        let label = table.attribute("label").unwrap_or_default().to_owned();
        let caption = table
            .children()
            .find(|n| n.has_tag_name("caption"))
            .map(|c| self.text(c))
            .unwrap_or_default();
        let place = format!("Table {label}");
        let section = Self::section_label(table);
        self.reading.insert(id.to_owned());
        let mut rows: Vec<(usize, Option<Item>, String)> = Vec::new();
        let body_rows: Vec<Node<'a, 'input>> = table
            .children()
            .filter(|n| n.has_tag_name("tbody"))
            .flat_map(|b| b.children().filter(|n| n.has_tag_name("tr")))
            .collect();
        for tr in body_rows {
            let cells: Vec<Node<'a, 'input>> =
                tr.children().filter(|n| n.has_tag_name("td")).collect();
            let texts: Vec<String> = cells.iter().map(|c| self.text(*c)).collect();
            let row_text = texts.join(" | ");
            let first = texts.first().map(String::as_str).unwrap_or_default();
            let name = first.trim_start_matches(['>', ' ']);
            let depth = first.len() - first.trim_start_matches('>').len();
            if depth == 1 && is_functional_group_include(name) {
                // In the items of a functional group sequence, the row stands for the IOD's
                // functional group macros ([`Generator::read_functional_groups`]).
                let sequence =
                    rows.iter()
                        .rev()
                        .find(|(d, ..)| *d == 0)
                        .and_then(|row| match &row.1 {
                            Some(Item::Attribute { tag, .. }) => Some(*tag),
                            _ => None,
                        });
                if sequence.is_some_and(|tag| {
                    FUNCTIONAL_GROUP_SEQUENCES.contains(&(section.as_str(), tag))
                }) {
                    continue;
                }
            }
            if cells.len() == 1 && SUBHEADINGS.contains(&first) {
                continue;
            }
            let any = any_row(name);
            let item = if let Some(of) = any {
                self.read_any(of, name, &texts, &place, &row_text)
            } else if SELECTIONS.contains(&name) {
                self.read_selection(&cells, &place, &row_text)
            } else if is_include(name) {
                self.read_include(&cells, &texts, &place, &row_text)
            } else if cells.len() == 4 {
                self.read_attribute(&cells, &texts, &place, &row_text)
            } else {
                self.find(Kind::RowShape, place.clone(), &row_text);
                None
            };
            rows.push((depth, item, row_text));
        }
        let items = self.nest(rows, &place);
        self.reading.remove(id);
        self.tables.insert(
            id.to_owned(),
            Table {
                label,
                caption,
                section,
                items,
            },
        );
    }

    /// A row of any attribute ([`any_row`]), whose first cell without its `>`s is `name`: with a
    /// Type cell and a description (three cells), or the first cell alone, type 3 (it says the
    /// attributes may be present, and requires none).
    fn read_any(
        &mut self,
        of: AnyRow,
        name: &str,
        texts: &[String],
        place: &str,
        row_text: &str,
    ) -> Option<Item> {
        let (kind, description) = match texts {
            [_] => ("Three", name.to_owned()),
            [_, kind, description] => {
                let Some(kind) = attribute_type(kind) else {
                    self.find(Kind::RowType, place, row_text);
                    return None;
                };
                let description = if description.is_empty() {
                    name.to_owned()
                } else {
                    format!("{name}\n{description}")
                };
                (kind, description)
            }
            _ => {
                self.find(Kind::RowShape, place, row_text);
                return None;
            }
        };
        let of = match of {
            AnyRow::Any => AnyItem::Any,
            AnyRow::Vr(vrs) => AnyItem::Vr(vrs),
            AnyRow::TopLevelDataset => AnyItem::TopLevelDataset,
            AnyRow::Private => AnyItem::Private,
            AnyRow::ReferencedInstance => {
                let tags = literal_tags(name);
                let [tag] = tags.as_slice() else {
                    self.find(Kind::RowTag, place, row_text);
                    return None;
                };
                AnyItem::ReferencedInstance(*tag)
            }
            AnyRow::IeModules => {
                let ie = ie_modules(name).unwrap_or_default();
                AnyItem::IeModules(ie.to_owned())
            }
            AnyRow::Module => {
                let (section, except) = module_except(name).unwrap_or_default();
                let except = literal_tags(except);
                if except.is_empty() {
                    self.find(Kind::RowTag, place, row_text);
                    return None;
                }
                AnyItem::Module {
                    section: section.to_owned(),
                    except,
                }
            }
        };
        Some(Item::Any {
            kind,
            of,
            description,
        })
    }

    /// A row of [`SELECTIONS`]: its description refers to a section (§F.5) whose subsections
    /// each give a value of an attribute ("It is identified by a Directory Record Type
    /// (0004,1430) of Value \"PATIENT\".", §F.5.1) and the attribute table directly in them
    /// (Table F.5-1); the value selects the table. A subsection with neither (a retired type of
    /// Directory Record) gives no case; one with one of them only is a finding. The tables are
    /// generated as macros.
    fn read_selection(
        &mut self,
        cells: &[Node<'a, 'input>],
        place: &str,
        row_text: &str,
    ) -> Option<Item> {
        let section = cells.get(1..).unwrap_or_default().iter().find_map(|cell| {
            cell.descendants()
                .filter(|n| n.has_tag_name("xref"))
                .filter_map(|x| x.attribute("linkend"))
                .find_map(|l| {
                    self.ids
                        .get(l)
                        .copied()
                        .filter(|n| n.has_tag_name("section"))
                })
        });
        let Some(section) = section else {
            self.find(Kind::IncludeWithoutTable, place, row_text);
            return None;
        };
        let mut by: Option<u32> = None;
        let mut cases = Vec::new();
        let subsections: Vec<Node<'a, 'input>> = section
            .children()
            .filter(|n| n.has_tag_name("section"))
            .collect();
        for subsection in subsections {
            let label = subsection.attribute("label").unwrap_or_default();
            let selector = subsection
                .children()
                .filter(|n| n.has_tag_name("para"))
                .find_map(|p| selected_by(&self.text(p)));
            let table = direct_tables(subsection)
                .into_iter()
                .find(|t| self.is_attribute_table(*t));
            match (selector, table) {
                (None, None) => {}
                (Some((tag, value)), Some(table)) if by.is_none_or(|b| b == tag) => {
                    by = Some(tag);
                    let id = table.attribute((XML_NS, "id")).unwrap_or_default();
                    cases.push((value, id.to_owned()));
                }
                (selector, table) => {
                    let value = selector.map_or_else(
                        || "no value".to_owned(),
                        |(tag, value)| {
                            let tag = crate::codegen::fmt_pattern(tag, u32::MAX);
                            format!("{tag} of Value {value:?}")
                        },
                    );
                    let table = table.map_or_else(
                        || "no attribute table".to_owned(),
                        |t| format!("Table {}", t.attribute("label").unwrap_or_default()),
                    );
                    let what = format!("{}: {value}, {table}", self.title(subsection));
                    self.find(Kind::SelectionCaseUnread, format!("Section {label}"), what);
                }
            }
        }
        let Some(by) = by else {
            self.find(Kind::IncludeWithoutTable, place, row_text);
            return None;
        };
        Some(Item::Select { by, cases })
    }

    fn read_include(
        &mut self,
        cells: &[Node<'a, 'input>],
        texts: &[String],
        place: &str,
        row_text: &str,
    ) -> Option<Item> {
        let target = cells.first().and_then(|c| {
            c.descendants()
                .filter(|n| n.has_tag_name("xref"))
                .filter_map(|x| x.attribute("linkend"))
                .find_map(|l| self.ids.get(l).copied().filter(|n| n.has_tag_name("table")))
        });
        let Some(target) = target else {
            self.find(Kind::IncludeWithoutTable, place, row_text);
            return None;
        };
        if !self.is_attribute_table(target) {
            self.find(Kind::IncludeNotAttributeTable, place, row_text);
            return None;
        }
        let in_row = texts.first().and_then(|t| include_condition(t));
        let in_description = cells
            .get(1..)
            .unwrap_or_default()
            .iter()
            .find_map(|cell| self.condition_from(*cell, INCLUDE_CONDITION_STARTS));
        let condition = match (in_row, in_description) {
            (Some(row), Some(description)) => Some(format!("{row} {description}")),
            (row, description) => row.or(description),
        };
        if texts
            .get(1..)
            .unwrap_or_default()
            .iter()
            .any(|t| specializes_type(t))
        {
            self.find(Kind::IncludeTypeSpecialized, place, row_text);
        }
        let id = target.attribute((XML_NS, "id")).unwrap_or_default();
        Some(Item::Include {
            id: id.to_owned(),
            condition,
        })
    }

    fn read_attribute(
        &mut self,
        cells: &[Node<'a, 'input>],
        texts: &[String],
        place: &str,
        row_text: &str,
    ) -> Option<Item> {
        let Some((tag, mask)) = crate::codegen::parse_tag(&texts[1]) else {
            self.find(Kind::RowTag, place, row_text);
            return None;
        };
        let Some(kind) = attribute_type(&texts[2]) else {
            self.find(Kind::RowType, place, row_text);
            return None;
        };
        let condition = if kind.ends_with('C') {
            let condition = self.condition(cells[3]);
            if condition.is_none() {
                self.find(Kind::ConditionNotFound, place, row_text);
            }
            condition
        } else {
            None
        };
        let name = texts[0].trim_start_matches(['>', ' ']);
        let overrides = self.overrides(cells[3], name, &texts[1], place);
        let values = self.value_lists(cells[3], tag, mask, name, place);
        Some(Item::Attribute {
            tag,
            mask,
            kind,
            condition,
            items: Vec::new(),
            values,
            overrides,
        })
    }

    /// The type overrides that `description`, of the attribute `name` with the tag text `tag` in
    /// the table `place`, states ([`read_override`]). A sentence that says it overrides a section in
    /// other words is a finding.
    fn overrides(
        &mut self,
        description: Node<'_, '_>,
        name: &str,
        tag: &str,
        place: &str,
    ) -> Vec<Override> {
        let paragraphs: Vec<String> = description
            .descendants()
            .filter(|n| n.has_tag_name("para"))
            .map(|p| self.text(p))
            .collect();
        let mut out = Vec::new();
        for sentence in paragraphs.iter().flat_map(|p| sentences(p)) {
            match read_override(sentence) {
                Some(found) => out.push(found),
                None if states_override(sentence) => {
                    self.find(
                        Kind::OverrideUnread,
                        place,
                        format!("{name} {tag} | {sentence}"),
                    );
                }
                None => {}
            }
        }
        out
    }

    /// The type overrides of the attributes of `items`, whose place in the module is under the
    /// sequences `path`, each with the attribute's place.
    fn placed_overrides<'i>(
        items: &'i [Item],
        path: &[(u32, u32)],
        out: &mut Vec<(Vec<(u32, u32)>, &'i Override)>,
    ) {
        for item in items {
            if let Item::Attribute {
                tag,
                mask,
                items,
                overrides,
                ..
            } = item
            {
                let mut path = path.to_vec();
                path.push((*tag, *mask));
                out.extend(overrides.iter().map(|found| (path.clone(), found)));
                Self::placed_overrides(items, &path, out);
            }
        }
    }

    /// A type override is a module's, of modules of the tables: one in the table of a macro, or
    /// that names a section which is no module of an IOD, is a finding and is left out.
    ///
    /// The clause of one that is kept is no part of the condition of its row, and is cut from it
    /// ("Shall be present if …, overriding (specializing) the Type 1 requirement …", Table
    /// C.8-25b).
    fn check_overrides(&mut self) {
        fn retain(items: &mut [Item], keep: &dyn Fn(&Override) -> bool, out: &mut Vec<String>) {
            for item in items {
                if let Item::Attribute {
                    items,
                    overrides,
                    condition,
                    ..
                } = item
                {
                    overrides.retain(|found| {
                        let kept = keep(found);
                        if !kept {
                            out.push(found.text.clone());
                        }
                        kept
                    });
                    if let Some(condition) = condition {
                        for found in overrides.iter() {
                            *condition = condition.replace(&format!(", {}", found.clause), "");
                        }
                    }
                    retain(items, keep, out);
                }
            }
        }
        let sections: HashSet<&str> = self.modules.values().map(|m| m.section.as_str()).collect();
        let of_modules: HashSet<&String> = self
            .modules
            .values()
            .filter_map(|m| m.table.as_ref())
            .collect();
        let mut unread = Vec::new();
        for (id, table) in &mut self.tables {
            let keep = |found: &Override| {
                of_modules.contains(id)
                    && found.sections.iter().all(|s| sections.contains(s.as_str()))
            };
            let mut texts = Vec::new();
            retain(&mut table.items, &keep, &mut texts);
            unread.extend(
                texts
                    .into_iter()
                    .map(|text| (format!("Table {}", table.label), text)),
            );
        }
        for (place, what) in unread {
            self.find(Kind::OverrideUnread, place, what);
        }
    }

    // ---- Enumerated Values and Defined Terms (PS3.5 §6.3) ---------------------------------------

    /// The value lists of an attribute, `tag` with `mask`, named `name`, whose description is
    /// `description`, in the table `place`: each titled list of Enumerated Values or Defined
    /// Terms in the description, and each in a section the description refers to that is tied
    /// to the attribute ([`Generator::tied`]). The lists for the same values and of the same kind
    /// are merged, Retired Defined Terms with the Defined Terms.
    fn value_lists(
        &mut self,
        description: Node<'a, 'input>,
        tag: u32,
        mask: u32,
        name: &str,
        place: &str,
    ) -> Vec<ValueList> {
        let tag_text = crate::codegen::fmt_pattern(tag, mask);
        let what = format!("{name} {tag_text}");
        let mut lists = Vec::new();
        let own: Vec<Node<'a, 'input>> = description
            .descendants()
            .filter(|n| n.has_tag_name("variablelist"))
            .collect();
        for list in own {
            if let Some(read) = self.value_list(list, tag, mask, &tag_text, place, &what) {
                lists.push(read);
            }
        }
        let mut sections: Vec<Node<'a, 'input>> = Vec::new();
        for xref in description.descendants().filter(|n| n.has_tag_name("xref")) {
            let target = xref
                .attribute("linkend")
                .and_then(|l| self.ids.get(l).copied())
                .filter(|n| n.has_tag_name("section"));
            if let Some(section) = target
                && !sections.contains(&section)
            {
                sections.push(section);
            }
        }
        for section in sections {
            let section_place =
                format!("Section {}", section.attribute("label").unwrap_or_default());
            for list in section_lists(section) {
                if parse_list_title(&self.title(list)).is_none() {
                    continue;
                }
                let tied = self.tied(list, section, &tag_text, name);
                let entry = self.section_lists.entry(list.id()).or_insert(false);
                *entry |= tied;
                if !tied {
                    continue;
                }
                if let Some(read) =
                    self.value_list(list, tag, mask, &tag_text, &section_place, &what)
                {
                    lists.push(read);
                }
            }
        }
        merge_lists(lists)
    }

    /// The text of the paragraph right before `list`, in the same block, if there is one.
    fn lead(&self, list: Node<'_, '_>) -> Option<String> {
        list.prev_sibling_element()
            .filter(|n| n.has_tag_name("para"))
            .map(|n| self.text(n))
    }

    /// Whether the list `list` in `section`, which an attribute's description refers to, is the
    /// attribute's (`tag_text` its tag as `(gggg,eeee)`, `name` its name):
    /// - a list whose title names attributes by tag ("Enumerated Values for Photometric
    ///   Interpretation (0028,0004):") is theirs alone;
    /// - otherwise, a list in a section titled with the attribute's name ("Image Type"; "Physical
    ///   Units X Direction and Physical Units Y Direction") is the attribute's;
    /// - otherwise, a list whose lead paragraph names the attribute by tag ("The Values of Volume
    ///   Cropping Method (0070,1302) shall be selected from the following:") is.
    fn tied(&self, list: Node<'_, '_>, section: Node<'_, '_>, tag_text: &str, name: &str) -> bool {
        let title = self.title(list);
        let named = parse_list_title(&title)
            .map(|t| find_tags(list_target(t.rest)))
            .unwrap_or_default();
        if !named.is_empty() {
            return named.iter().any(|(_, _, tag)| tag == tag_text);
        }
        let section_title = self.title(section);
        if section_names(&section_title)
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name))
        {
            return true;
        }
        self.lead(list)
            .is_some_and(|lead| find_tags(&lead).iter().any(|(_, _, tag)| tag == tag_text))
    }

    /// Reads one titled value list of the attribute `tag` (`tag_text`), found in `place`; `what`
    /// names the attribute for the findings. `None` (with a finding, but for a list that is no
    /// value list) when it is not in the tables.
    fn value_list(
        &mut self,
        list: Node<'a, 'input>,
        tag: u32,
        mask: u32,
        tag_text: &str,
        place: &str,
        what: &str,
    ) -> Option<ValueList> {
        let title_text = self.title(list);
        let title = parse_list_title(&title_text)?;
        let in_section = !list.ancestors().any(|n| n.has_tag_name("td"));
        let report = |generator: &mut Self, kind: Kind, detail: &str| {
            if in_section && !generator.reported_lists.insert(list.id()) {
                return;
            }
            let shown = format!("{what} | {title_text} {detail}");
            generator.find(kind, place, shown.trim_end());
        };
        let position = match list_scope(&title, tag_text) {
            Ok(position) => position,
            Err(kind) => {
                report(self, kind, "");
                return None;
            }
        };
        let lead = self.lead(list).unwrap_or_default();
        if is_conditional_lead(&lead) {
            report(
                self,
                Kind::ValuesConditional,
                &format!("(after \"{lead}\")"),
            );
            return None;
        }
        if lead.contains("plus the following") || lead.contains("in addition to") {
            report(self, Kind::ValuesExtend, &format!("(after \"{lead}\")"));
            return None;
        }
        let position = position.or_else(|| lead_position(&lead));
        let Some(form) = self.term_form(tag, mask) else {
            report(self, Kind::ValuesNotComparable, "");
            return None;
        };
        let terms: Vec<String> = list
            .children()
            .filter(|n| n.has_tag_name("varlistentry"))
            .flat_map(|entry| entry.children().filter(|n| n.has_tag_name("term")))
            .map(|term| self.text(term))
            .collect();
        let odd: Vec<&String> = terms.iter().filter(|t| !is_plain_term(t, form)).collect();
        if !odd.is_empty() {
            let odd = odd
                .iter()
                .map(|t| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(", ");
            report(self, Kind::ValuesNotPlain, &odd);
            return None;
        }
        if terms.is_empty() {
            return None;
        }
        Some(ValueList {
            defined: title.defined,
            position,
            terms,
        })
    }

    /// How the values of `tag` compare with list terms, by its VRs; `None` for a VR without
    /// values to compare, or a tag the dictionary does not know.
    fn term_form(&self, tag: u32, mask: u32) -> Option<TermForm> {
        let vrs = self.vrs.get(&(tag, mask))?;
        let form = |vr: &str| match vr {
            "CS" => Some(TermForm::Code),
            "AE" | "AS" | "DA" | "DT" | "LO" | "LT" | "PN" | "SH" | "ST" | "TM" | "UC" | "UI"
            | "UR" | "UT" => Some(TermForm::Text),
            "US" | "SS" | "UL" | "SL" | "UV" | "SV" | "IS" => Some(TermForm::Integer),
            "DS" | "FL" | "FD" => Some(TermForm::Real),
            _ => None,
        };
        let mut forms = vrs.iter().map(|vr| form(vr));
        let first = forms.next()??;
        forms.all(|f| f == Some(first)).then_some(first)
    }

    /// Every value list in a section that an attribute's description refers to and that no
    /// such attribute was tied to, and every one in a section none refers to, is a finding.
    fn check_section_lists(&mut self) {
        let lists: Vec<Node<'a, 'input>> = self
            .doc
            .descendants()
            .filter(|n| n.has_tag_name("variablelist"))
            .filter(|n| !n.ancestors().any(|a| a.has_tag_name("td")))
            .filter(|n| n.ancestors().any(|a| a.has_tag_name("section")))
            .collect();
        for list in lists {
            let title = self.title(list);
            if parse_list_title(&title).is_none() {
                continue;
            }
            let kind = match self.section_lists.get(&list.id()) {
                Some(true) => continue,
                Some(false) => Kind::ValuesSectionUntied,
                None => Kind::ValuesSectionUnreferenced,
            };
            let section = list
                .ancestors()
                .find(|n| n.has_tag_name("section"))
                .unwrap_or(list);
            let place = format!("Section {}", section.attribute("label").unwrap_or_default());
            let lead = self
                .lead(list)
                .map(|l| format!(" (after \"{l}\")"))
                .unwrap_or_default();
            let what = format!("{} | {title}{lead}", self.title(section));
            self.find(kind, place, what);
        }
    }

    /// The condition in a description cell: from the first sentence of a paragraph that starts
    /// one of [`CONDITION_STARTS`] to the end of that paragraph, and after it, in the cell's
    /// order:
    /// - while the condition is unfinished ([`is_unfinished`]: "Required if:", "… Value 3 is",
    ///   "WHOLE BODY or"), the next paragraph, or the items of the next itemized or ordered list
    ///   ("Required if: • SOP Class UID … and • …", Table C.34.14-1; the Transfer Syntax UIDs
    ///   of Pixel Data Provider URL, Table C.7-11a), after which it ends with a full stop;
    /// - each paragraph that starts one of [`CONDITION_STARTS`] or [`CONDITION_CONTINUATIONS`]
    ///   ("May be present otherwise.").
    ///
    /// A description with no sentence of [`CONDITION_STARTS`] may word its condition otherwise: it
    /// is then read in the same way from the first sentence of [`OTHER_CONDITION_STARTS`]
    /// ([`find_other_condition_start`]).
    ///
    /// A colon right before a list of Defined Terms or Enumerated Values (a `variablelist`)
    /// introduces those, not more of the condition ("Required if … is 3D_RENDERING:", Table
    /// C.23.3-1): the condition ends there, with a full stop.
    fn condition(&self, description: Node<'_, '_>) -> Option<String> {
        self.condition_from(description, CONDITION_STARTS)
            .or_else(|| {
                self.condition_found(description, find_other_condition_start, CONDITION_STARTS)
            })
    }

    /// The condition in `description` as [`Generator::condition`] reads it, the sentence it
    /// starts with being one of `starts`.
    fn condition_from(&self, description: Node<'_, '_>, starts: &[&str]) -> Option<String> {
        self.condition_found(
            description,
            |text| find_condition_start(text, starts),
            starts,
        )
    }

    /// The condition in `description` as [`Generator::condition`] reads it, from the first
    /// paragraph where `find` finds its start, with the paragraphs after it that start one of
    /// `starts` or [`CONDITION_CONTINUATIONS`].
    fn condition_found(
        &self,
        description: Node<'_, '_>,
        find: impl Fn(&str) -> Option<usize>,
        starts: &[&str],
    ) -> Option<String> {
        let blocks: Vec<Node<'_, '_>> = description.children().filter(Node::is_element).collect();
        let (index, start) = blocks.iter().enumerate().find_map(|(i, b)| {
            b.has_tag_name("para")
                .then(|| find(&self.text(*b)).map(|s| (i, s)))
                .flatten()
        })?;
        let mut condition = self.text(blocks[index])[start..].to_owned();
        // Whether the block before was taken: an unfinished condition goes on only right after.
        let mut adjacent = true;
        for block in &blocks[index + 1..] {
            let unfinished = adjacent && is_unfinished(&condition);
            adjacent = false;
            if block.has_tag_name("para") {
                let text = self.text(*block);
                let continues = starts
                    .iter()
                    .chain(CONDITION_CONTINUATIONS)
                    .any(|c| text.starts_with(c));
                if (unfinished || continues) && !text.is_empty() {
                    condition.push(' ');
                    condition.push_str(&text);
                    adjacent = true;
                }
            } else if unfinished
                && (block.has_tag_name("itemizedlist") || block.has_tag_name("orderedlist"))
            {
                let items = block
                    .children()
                    .filter(|n| n.has_tag_name("listitem"))
                    .map(|item| self.text(item));
                for item in items {
                    let joined = condition.ends_with([':', ',', ';'])
                        || condition.ends_with(" and")
                        || condition.ends_with(" or")
                        || condition.ends_with("if");
                    condition.push_str(if joined { " " } else { "; " });
                    condition.push_str(&item);
                }
                if !condition.ends_with('.') {
                    condition.push('.');
                }
            } else if unfinished && block.has_tag_name("variablelist") && condition.ends_with(':') {
                condition.pop();
                condition.push('.');
            }
        }
        Some(condition)
    }

    /// Nests rows by their `>` depth: a row one level deeper than an attribute describes that
    /// attribute's items (PS3.3 §5.2).
    ///
    /// A row one level deeper than an inclusion extends the items of the sequence the included
    /// macro ends with: the Image Reference Macro (Table C.18.4-1) includes the Composite Object
    /// Reference Macro (Table C.18.3-1), whose Referenced SOP Sequence (0008,1199) the rows
    /// ">Referenced Frame Number" … add to, and so does the Waveform Reference Macro (Table
    /// C.18.5-1). The model has no inclusion with extra items, so there the macro is inlined:
    /// its rows take the inclusion's place, and the deeper rows go in the items of its last row.
    /// Where that cannot be done (the macro is not read, or ends with no attribute), the rows are
    /// kept beside the inclusion and listed in `UNPARSED.md`.
    fn nest(&mut self, rows: Vec<(usize, Option<Item>, String)>, place: &str) -> Vec<Item> {
        /// Where a row of depth `d + 1` goes: `open[d]`.
        #[derive(Clone, Copy)]
        enum Slot {
            /// In the items of this attribute (an index into the arena).
            Items(usize),
            /// Nowhere: the row it would be nested in was left out.
            Dropped,
            /// Beside the inclusion before it, in these items (`None`: the table's top level).
            Hoisted(Option<usize>),
        }
        // An arena of the rows that are kept: each row's item (with the items it already has,
        // for the rows of an inlined macro) and the rows nested in it.
        let mut arena: Vec<(Item, Vec<usize>)> = Vec::new();
        let mut roots: Vec<usize> = Vec::new();
        let mut open: Vec<Slot> = Vec::new();
        // The row kept last, and the items it is in.
        let mut previous: Option<(usize, Option<usize>)> = None;
        for (depth, item, row_text) in rows {
            if depth > open.len() {
                let inlined = previous
                    .filter(|(index, _)| matches!(arena[*index].0, Item::Include { .. }))
                    .and_then(|(index, parent)| {
                        let Item::Include { id, condition } = &arena[index].0 else {
                            return None;
                        };
                        let (id, conditional) = (id.clone(), condition.is_some());
                        let last = self.inline(&mut arena, &mut roots, index, parent, &id)?;
                        if conditional {
                            self.find(Kind::IncludeConditionInlined, place, &row_text);
                        }
                        Some(last)
                    });
                match inlined {
                    Some(last) if depth == open.len() + 1 => open.push(Slot::Items(last)),
                    _ => {
                        let beside = match open.len().checked_sub(1).map(|d| open[d]) {
                            None => Slot::Hoisted(None),
                            Some(Slot::Items(p)) => Slot::Hoisted(Some(p)),
                            Some(other) => other,
                        };
                        open.resize(depth, beside);
                    }
                }
            }
            open.truncate(depth);
            let parent = match depth.checked_sub(1).map(|d| open[d]) {
                None => Some(None),
                Some(Slot::Items(p)) => Some(Some(p)),
                Some(Slot::Hoisted(p)) => {
                    self.find(Kind::NestingSkipped, place, &row_text);
                    Some(p)
                }
                Some(Slot::Dropped) => None,
            };
            let Some(parent) = parent else {
                // The row this one is nested in was left out.
                if item.is_some() {
                    self.find(Kind::UnderDroppedRow, place, &row_text);
                }
                open.push(Slot::Dropped);
                continue;
            };
            let Some(item) = item else {
                open.push(Slot::Dropped);
                continue;
            };
            let is_attribute = matches!(item, Item::Attribute { .. });
            arena.push((item, Vec::new()));
            let index = arena.len() - 1;
            match parent {
                None => roots.push(index),
                Some(p) => arena[p].1.push(index),
            }
            previous = Some((index, parent));
            if is_attribute {
                open.push(Slot::Items(index));
            }
        }
        fn build(arena: &[(Item, Vec<usize>)], index: usize) -> Item {
            let (item, children) = &arena[index];
            match item {
                Item::Attribute {
                    tag,
                    mask,
                    kind,
                    condition,
                    items,
                    values,
                    overrides,
                } => Item::Attribute {
                    tag: *tag,
                    mask: *mask,
                    kind,
                    condition: condition.clone(),
                    items: items
                        .iter()
                        .cloned()
                        .chain(children.iter().map(|c| build(arena, *c)))
                        .collect(),
                    values: values.clone(),
                    overrides: overrides.clone(),
                },
                Item::Include { .. } | Item::Any { .. } | Item::Select { .. } => item.clone(),
            }
        }
        roots.iter().map(|r| build(&arena, *r)).collect()
    }

    /// Replaces the inclusion at `index` of the arena (in the items of `parent`, `None` for the
    /// top level) by the rows of the macro `id` (see [`Generator::nest`]), and returns the arena
    /// index of the last, if it is an attribute. `None`, with nothing changed, if the macro
    /// cannot be read here (it is being read: it includes itself) or ends with no attribute.
    fn inline(
        &mut self,
        arena: &mut Vec<(Item, Vec<usize>)>,
        roots: &mut Vec<usize>,
        index: usize,
        parent: Option<usize>,
        id: &str,
    ) -> Option<usize> {
        if self.reading.contains(id) {
            return None;
        }
        self.read_table(id);
        let items = self.tables.get(id)?.items.clone();
        if !matches!(items.last(), Some(Item::Attribute { .. })) {
            return None;
        }
        let first = arena.len();
        arena.extend(items.into_iter().map(|item| (item, Vec::new())));
        let inlined: Vec<usize> = (first..arena.len()).collect();
        let siblings = match parent {
            None => roots,
            Some(p) => &mut arena[p].1,
        };
        let position = siblings.iter().position(|s| *s == index)?;
        siblings.splice(position..=position, inlined);
        Some(arena.len() - 1)
    }

    // ---- Rendering ----------------------------------------------------------------------------

    fn render_tables(
        &mut self,
        edition: &str,
        dict: &Dictionary,
        sop_classes: &[(String, usize)],
        retired: &[(String, String)],
    ) -> Result<String, String> {
        // Static names, checked unique.
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for id in self.tables.keys().chain(self.modules.keys()) {
            let name = static_name(id);
            if let Some(other) = names.insert(name.clone(), id.clone()) {
                return Err(format!("{id} and {other} both map to the static {name}"));
            }
        }

        let mut tag_findings = Vec::new();
        let mut out = String::new();
        let _ = writeln!(
            out,
            "// @generated by `cargo xtask codegen` from standard/{edition}/part03.xml and part04.xml \
             (DICOM PS3.3 and PS3.4 {edition}).\n\
             // Do not edit; regenerate instead. What was not read cleanly is in UNPARSED.md.\n"
        );
        let mut body = String::new();
        let mut literal_tags = false;

        // The entries of every table a module has or a table includes (a macro read only to be
        // inlined is not otherwise used), then the macros.
        let used = self.used_tables();
        for (id, table) in self.tables.iter().filter(|(id, _)| used.contains(id)) {
            let _ = writeln!(
                body,
                "\n// Table {} \"{}\" (Section {}).\nstatic {}: [Entry; {}] = [",
                table.label,
                table.caption,
                table.section,
                entries_name(id),
                table.items.len()
            );
            for item in &table.items {
                render_item(
                    &mut body,
                    item,
                    1,
                    dict,
                    &format!("Table {}", table.label),
                    &mut tag_findings,
                    &mut literal_tags,
                );
            }
            body.push_str("];\n");
            if self.included.contains(id) {
                let name = table
                    .caption
                    .strip_suffix(" Attributes")
                    .unwrap_or(&table.caption);
                let _ = writeln!(
                    body,
                    "static {}: Macro = Macro {{ name: {:?}, section: {:?}, table: {:?}, entries: &{} }};",
                    macro_name(id),
                    name,
                    table.section,
                    table.label,
                    entries_name(id)
                );
            }
        }

        // The functional group macros of the IODs.
        for table in self.functional_groups.values() {
            let _ = writeln!(
                body,
                "\n// Table {} \"{}\".\nstatic {}: [FunctionalGroupUse; {}] = [",
                table.label,
                table.caption,
                functional_groups_name(&table.label),
                table.rows.len()
            );
            for row in &table.rows {
                let (usage, note) = render_usage(&row.usage);
                let _ = writeln!(
                    body,
                    "    FunctionalGroupUse {{ table: &{}, usage: {usage}, note: {note:?}, placement: Placement::{} }},",
                    macro_name(&row.table),
                    row.placement
                );
            }
            body.push_str("];\n");
        }

        // The modules, and the index by section.
        body.push('\n');
        let mut any_override = false;
        for (id, module) in &self.modules {
            let entries = module
                .table
                .as_ref()
                .map_or_else(|| "&[]".to_owned(), |t| format!("&{}", entries_name(t)));
            let overrides = module
                .table
                .as_ref()
                .and_then(|id| self.tables.get(id))
                .map_or_else(
                    || "&[]".to_owned(),
                    |table| {
                        render_overrides(
                            &table.items,
                            dict,
                            &format!("Table {}", table.label),
                            &mut tag_findings,
                            &mut literal_tags,
                        )
                    },
                );
            any_override |= overrides != "&[]";
            let _ = writeln!(
                body,
                "static {}: Module = Module {{ name: {:?}, section: {:?}, entries: {entries}, type_overrides: {overrides} }};",
                static_name(id),
                module.name,
                module.section
            );
        }
        let mut by_section: Vec<(&str, &str)> = self
            .modules
            .iter()
            .map(|(id, m)| (m.section.as_str(), id.as_str()))
            .collect();
        by_section.sort_unstable();
        for pair in by_section.windows(2) {
            if pair[0].0 == pair[1].0 {
                return Err(format!("two modules with section {}", pair[0].0));
            }
        }
        let _ = writeln!(
            body,
            "\n/// Every module an IOD uses, sorted by section.\npub(in crate::iod) static MODULES: [&Module; {}] = [",
            by_section.len()
        );
        for (_, id) in &by_section {
            let _ = writeln!(body, "    &{},", static_name(id));
        }
        body.push_str("];\n");

        // The IODs.
        let _ = writeln!(
            body,
            "\n/// PS3.3 Annex A (and §F.3), in the standard's order.\npub(in crate::iod) static IODS: [Iod; {}] = [",
            self.iods.len()
        );
        for iod in &self.iods {
            let _ = writeln!(
                body,
                "    // Table {}\n    Iod {{ name: {:?}, section: {:?}, modules: &[",
                iod.table_label, iod.name, iod.section
            );
            for row in &iod.rows {
                let (usage, note) = render_usage(&row.usage);
                let _ = writeln!(
                    body,
                    "        ModuleUse {{ ie: {:?}, module: &{}, usage: {usage}, note: {note:?} }},",
                    row.ie,
                    static_name(&row.module)
                );
            }
            let functional_groups = iod
                .functional_groups
                .as_ref()
                .and_then(|id| self.functional_groups.get(id))
                .map_or_else(
                    || "&[]".to_owned(),
                    |table| format!("&{}", functional_groups_name(&table.label)),
                );
            let _ = writeln!(body, "    ], functional_groups: {functional_groups} }},");
        }
        body.push_str("];\n");

        // The SOP Classes.
        let _ = writeln!(
            body,
            "\n/// PS3.4 Tables B.5-1, GG.3-1 and I.4-1: SOP Class UID → index into [`IODS`], sorted by UID.\n\
             pub(in crate::iod) static SOP_CLASSES: [(&str, u16); {}] = [",
            sop_classes.len()
        );
        for (uid, iod) in sop_classes {
            let value = dict
                .uids
                .get(uid)
                .map_or_else(|| format!("{uid:?}"), |c| format!("uids::{c}"));
            let _ = writeln!(body, "    ({value}, {iod}),");
        }
        body.push_str("];\n");

        // The retired SOP Classes and those that replace them.
        let _ = writeln!(
            body,
            "\n/// PS3.4 Table B.6-1: retired SOP Class UID → the UID of the SOP Class of Table B.5-1 \
             that replaces it, sorted by the retired UID.\n\
             pub(in crate::iod) static RETIRED_SOP_CLASSES: [(&str, &str); {}] = [",
            retired.len()
        );
        let uid_value = |uid: &String| {
            dict.uids
                .get(uid)
                .map_or_else(|| format!("{uid:?}"), |c| format!("uids::{c}"))
        };
        for (old, new) in retired {
            let _ = writeln!(body, "    ({}, {}),", uid_value(old), uid_value(new));
        }
        body.push_str("];\n");

        // The types the tables use beside those every edition has.
        let used_items = || {
            self.tables
                .iter()
                .filter(|(id, _)| used.contains(id))
                .map(|(_, table)| &table.items)
        };
        let uses = |predicate: &dyn Fn(&Item) -> bool| {
            used_items().any(|items| any_item(items, predicate))
        };
        let any = uses(&|i| matches!(i, Item::Any { .. }));
        let vr = uses(&|i| {
            matches!(
                i,
                Item::Any {
                    of: AnyItem::Vr(_),
                    ..
                }
            )
        });
        let select = uses(&|i| matches!(i, Item::Select { .. }));
        let core: Vec<&str> = [(literal_tags, "Tag"), (vr, "Vr")]
            .into_iter()
            .filter_map(|(used, name)| used.then_some(name))
            .collect();
        let core = match core.as_slice() {
            [] => String::new(),
            [one] => format!("use crate::core::{one};\n"),
            more => format!("use crate::core::{{{}}};\n", more.join(", ")),
        };
        let mut types = vec![
            "Attribute",
            "Entry",
            "FunctionalGroupUse",
            "Inclusion",
            "Iod",
            "Macro",
            "Module",
            "ModuleUse",
            "Placement",
            "Usage",
            "ValueSet",
        ];
        if any {
            types.extend(["AnyAttributes", "AnyOf"]);
        }
        if select {
            types.extend(["Selection", "SelectionCase"]);
        }
        if any_override {
            types.push("TypeOverride");
        }
        types.sort_unstable();
        let _ = writeln!(
            out,
            "{core}use crate::dictionary::{{tags, uids}};\n\
             \n\
             use crate::iod::AttributeType::{{One, OneC, Three, Two, TwoC}};\n\
             use crate::iod::ValueKind::{{Defined, Enumerated}};\n\
             use crate::iod::{{{}}};",
            types.join(", ")
        );
        out.push_str(&body);
        for (kind, place, what) in tag_findings {
            self.find(kind, place, what);
        }
        Ok(out.replace("\n\n\n", "\n\n"))
    }

    fn render_report(&self, edition: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "<!-- @generated by `cargo xtask codegen` from standard/{edition}/part03.xml and part04.xml. \
             Do not edit; regenerate instead. -->\n\n\
             # What the IOD tables leave out or simplify\n\n\
             Every IOD table, module, row, value list and SOP Class of PS3.3 and PS3.4 {edition} that the\n\
             generator of `iod_tables.rs` could not read cleanly, with what it did instead. Rows are quoted\n\
             cell by cell (`|` between cells), a value list by its attribute and title, cross-references\n\
             spelled out, cut at {QUOTE_LIMIT} characters."
        );
        let mut kinds: Vec<Kind> = self.findings.iter().map(|f| f.kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        for (heading, dropped) in [("Left out", true), ("Kept, simplified", false)] {
            let count = self
                .findings
                .iter()
                .filter(|f| f.kind.dropped() == dropped)
                .count();
            let _ = writeln!(out, "\n## {heading} ({count})");
            for kind in kinds.iter().filter(|k| k.dropped() == dropped) {
                let findings: Vec<&Finding> =
                    self.findings.iter().filter(|f| f.kind == *kind).collect();
                let _ = writeln!(
                    out,
                    "\n### {} ({})\n\n| Where | What |\n|---|---|",
                    kind.title(),
                    findings.len()
                );
                for f in findings {
                    let _ = writeln!(out, "| {} | {} |", escape(&f.place), escape(&f.what));
                }
            }
        }
        out
    }
}

/// Renders one entry at `indent` levels of four spaces.
fn render_item(
    out: &mut String,
    item: &Item,
    indent: usize,
    dict: &Dictionary,
    place: &str,
    findings: &mut Vec<(Kind, String, String)>,
    literal_tags: &mut bool,
) {
    let pad = "    ".repeat(indent);
    match item {
        Item::Include { id, condition } => {
            let _ = writeln!(
                out,
                "{pad}Entry::Include(Inclusion {{ table: &{}, condition: {condition:?} }}),",
                macro_name(id)
            );
        }
        Item::Attribute {
            tag,
            mask,
            kind,
            condition,
            items,
            values,
            overrides: _,
        } => {
            let tag = render_tag(*tag, *mask, dict, place, findings, literal_tags);
            let condition = condition
                .as_ref()
                .map_or_else(|| "None".to_owned(), |c| format!("Some({c:?})"));
            let values = render_values(values, dict);
            if items.is_empty() {
                let _ = writeln!(
                    out,
                    "{pad}Entry::Attribute(Attribute {{ tag: {tag}, kind: {kind}, condition: {condition}, items: &[], values: {values} }}),"
                );
            } else {
                let _ = writeln!(
                    out,
                    "{pad}Entry::Attribute(Attribute {{ tag: {tag}, kind: {kind}, condition: {condition}, values: {values}, items: &["
                );
                for child in items {
                    render_item(out, child, indent + 1, dict, place, findings, literal_tags);
                }
                let _ = writeln!(out, "{pad}] }}),");
            }
        }
        Item::Any {
            kind,
            of,
            description,
        } => {
            let of = match of {
                AnyItem::Any => "AnyOf::Any".to_owned(),
                AnyItem::Vr(vrs) => {
                    let vrs: Vec<String> = vrs.iter().map(|vr| format!("Vr::{vr}")).collect();
                    format!("AnyOf::Vr(&[{}])", vrs.join(", "))
                }
                AnyItem::TopLevelDataset => "AnyOf::TopLevelDataset".to_owned(),
                AnyItem::Private => "AnyOf::Private".to_owned(),
                AnyItem::ReferencedInstance(tag) => {
                    let tag = render_tag(*tag, u32::MAX, dict, place, findings, literal_tags);
                    format!("AnyOf::ReferencedInstance({tag})")
                }
                AnyItem::IeModules(ie) => format!("AnyOf::IeModules({ie:?})"),
                AnyItem::Module { section, except } => {
                    let except: Vec<String> = except
                        .iter()
                        .map(|t| render_tag(*t, u32::MAX, dict, place, findings, literal_tags))
                        .collect();
                    format!(
                        "AnyOf::Module {{ section: {section:?}, except: &[{}] }}",
                        except.join(", ")
                    )
                }
            };
            let _ = writeln!(
                out,
                "{pad}Entry::Any(AnyAttributes {{ kind: {kind}, of: {of}, description: {description:?} }}),"
            );
        }
        Item::Select { by, cases } => {
            let by = render_tag(*by, u32::MAX, dict, place, findings, literal_tags);
            let _ = writeln!(out, "{pad}Entry::Select(Selection {{ by: {by}, cases: &[");
            for (value, id) in cases {
                let _ = writeln!(
                    out,
                    "{pad}    SelectionCase {{ value: {value:?}, table: &{} }},",
                    macro_name(id)
                );
            }
            let _ = writeln!(out, "{pad}] }}),");
        }
    }
}

/// The type overrides of a module's table, whose rows are `items`, as Rust: those of
/// [`Generator::placed_overrides`].
fn render_overrides(
    items: &[Item],
    dict: &Dictionary,
    place: &str,
    findings: &mut Vec<(Kind, String, String)>,
    literal_tags: &mut bool,
) -> String {
    let mut placed = Vec::new();
    Generator::placed_overrides(items, &[], &mut placed);
    let overrides: Vec<String> = placed
        .into_iter()
        .map(|(path, found)| {
            let path: Vec<String> = path
                .into_iter()
                .map(|(tag, mask)| render_tag(tag, mask, dict, place, findings, literal_tags))
                .collect();
            format!(
                "TypeOverride {{ attribute: &[{}], modules: &{:?}, text: {:?} }}",
                path.join(", "),
                found.sections,
                found.text
            )
        })
        .collect();
    format!("&[{}]", overrides.join(", "))
}

/// A tag, `tag` with `mask` (`u32::MAX` for a literal tag), as Rust: its `tags::` constant, or a
/// `Tag::new(…)` literal (a finding) where the dictionary has none.
fn render_tag(
    tag: u32,
    mask: u32,
    dict: &Dictionary,
    place: &str,
    findings: &mut Vec<(Kind, String, String)>,
    literal_tags: &mut bool,
) -> String {
    let constant = if mask == u32::MAX {
        dict.tags.get(&tag)
    } else {
        findings.push((
            Kind::RepeatingGroup,
            place.to_owned(),
            crate::codegen::fmt_pattern(tag, mask),
        ));
        dict.repeating.get(&(tag, mask))
    };
    if let Some(c) = constant {
        format!("tags::{c}")
    } else {
        findings.push((
            Kind::TagNotInDictionary,
            place.to_owned(),
            crate::codegen::fmt_pattern(tag, mask),
        ));
        *literal_tags = true;
        format!("Tag::new(0x{:04X}, 0x{:04X})", tag >> 16, tag & 0xFFFF)
    }
}

/// Whether an item of `items`, or of their sequences' items, is one `predicate` holds for.
fn any_item(items: &[Item], predicate: &dyn Fn(&Item) -> bool) -> bool {
    items.iter().any(|item| {
        predicate(item)
            || matches!(item, Item::Attribute { items, .. } if any_item(items, predicate))
    })
}

/// A usage as Rust (`Usage::Mandatory`, `Usage::Conditional("…")`), with its note.
fn render_usage(usage: &UsageInfo) -> (String, Option<&str>) {
    match usage {
        UsageInfo::Mandatory(note) => ("Usage::Mandatory".to_owned(), note.as_deref()),
        UsageInfo::UserOption(note) => ("Usage::UserOption".to_owned(), note.as_deref()),
        UsageInfo::Conditional(c) => (format!("Usage::Conditional({c:?})"), None),
    }
}

/// The value lists of an attribute as a Rust slice: `&[]`, or `&[ValueSet { … }, …]`. A term
/// that is a UID the registry names is its `uids::` constant.
fn render_values(values: &[ValueList], dict: &Dictionary) -> String {
    if values.is_empty() {
        return "&[]".to_owned();
    }
    let lists: Vec<String> = values
        .iter()
        .map(|list| {
            let kind = if list.defined {
                "Defined"
            } else {
                "Enumerated"
            };
            let position = list
                .position
                .map_or_else(|| "None".to_owned(), |p| format!("Some({p})"));
            let terms: Vec<String> = list
                .terms
                .iter()
                .map(|t| {
                    dict.uids
                        .get(t)
                        .map_or_else(|| format!("{t:?}"), |c| format!("uids::{c}"))
                })
                .collect();
            format!(
                "ValueSet {{ kind: {kind}, position: {position}, terms: &[{}] }}",
                terms.join(", ")
            )
        })
        .collect();
    format!("&[{}]", lists.join(", "))
}

/// The type overrides of an attribute as text: their sentences; empty for none.
fn overrides_text(overrides: &[Override]) -> String {
    let texts: Vec<&str> = overrides.iter().map(|o| o.text.as_str()).collect();
    texts.join(" ")
}

/// The sentences of a paragraph: apart after a full stop with a space (that of a section's label
/// has none).
fn sentences(paragraph: &str) -> impl Iterator<Item = &str> {
    paragraph.split_inclusive(". ").map(str::trim)
}

/// Where in `sentence` a section is first named after a word that says something is overridden.
fn overridden_section(sentence: &str) -> Option<usize> {
    let verb = sentence.to_ascii_lowercase().find("overrid")?;
    let section = sentence.get(verb..)?.find("Section ")?;
    Some(verb + section)
}

/// Whether `sentence` says, in one of the [`OVERRIDE_VERBS`], that something overrides, or is
/// overridden by, what a section or a module says, or a Type.
fn states_override(sentence: &str) -> bool {
    let text = sentence.to_ascii_lowercase();
    OVERRIDE_VERBS
        .iter()
        .filter_map(|verb| text.split_once(verb))
        .any(|(_, object)| {
            object.contains("section ")
                || object.contains(" module")
                || ["type 1", "type 2", "type 3"]
                    .iter()
                    .any(|kind| object.contains(kind))
        })
}

/// The type override `sentence` states: one of [`OVERRIDES`], at its start or after a comma,
/// followed by the sections of the modules it names and nothing else.
fn read_override(sentence: &str) -> Option<Override> {
    let at = overridden_section(sentence)?;
    let (lead, named) = (sentence.get(..at)?, sentence.get(at..)?);
    // The lead as `OVERRIDES` has it. The clause's start is found from its words, as the Types are
    // not all of one length.
    let words: Vec<&str> = lead.split_inclusive(' ').collect();
    let plain = |words: &[&str]| {
        let mut text = words.concat().to_ascii_lowercase();
        for kind in ["1c", "2c", "1", "2", "3"] {
            text = text
                .replace(&format!("type {kind} "), "type # ")
                .replace(&format!("type {kind}, "), "type #, ");
        }
        text
    };
    let start = (0..words.len()).find(|&start| {
        OVERRIDES.contains(&plain(&words[start..]).as_str())
            && (start == 0 || words[start - 1].ends_with(", "))
    })?;
    let named = named.trim_end_matches('.');
    let sections = named
        .split(" and ")
        .map(|section| {
            section
                .strip_prefix("Section ")
                .filter(|label| !label.is_empty() && !label.contains([' ', ',', ';']))
                .map(str::to_owned)
        })
        .collect::<Option<Vec<String>>>()?;
    Some(Override {
        sections,
        text: sentence.to_owned(),
        clause: format!("{}{named}", words[start..].concat()),
    })
}

/// Whether `sentence`, of the text of a module's section, says that the module overrides the Types
/// of another ("Including this Module in an IOD overwrites the Type designation of the …",
/// §C.7.3.3 and §C.7.5.2).
fn overrides_all(sentence: &str) -> bool {
    let text = sentence.to_ascii_lowercase();
    (text.contains("overwrites") || text.contains("overrides")) && text.contains("type designation")
}

/// The value lists of an attribute as text: `Enumerated Values: A, B; Defined Terms for Value
/// 2: C`; empty for none.
fn values_text(values: &[ValueList]) -> String {
    values
        .iter()
        .map(|list| {
            let kind = if list.defined {
                "Defined Terms"
            } else {
                "Enumerated Values"
            };
            let position = list
                .position
                .map_or_else(String::new, |p| format!(" for Value {p}"));
            format!("{kind}{position}: {}", list.terms.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The rows of `table`'s body as a grid of `width` logical columns: a cell that spans rows or
/// columns fills each slot it covers (`None` where a row has fewer cells).
fn grid<'a, 'input>(table: Node<'a, 'input>, width: usize) -> Vec<Vec<Option<Node<'a, 'input>>>> {
    let mut carry: Vec<(usize, Option<Node<'a, 'input>>)> = vec![(0, None); width];
    let mut out = Vec::new();
    let rows = table
        .children()
        .filter(|n| n.has_tag_name("tbody"))
        .flat_map(|b| b.children().filter(|n| n.has_tag_name("tr")));
    for tr in rows {
        let mut cells = tr.children().filter(|n| n.has_tag_name("td"));
        let mut row = vec![None; width];
        let mut column = 0;
        while column < width {
            if carry[column].0 > 0 {
                carry[column].0 -= 1;
                row[column] = carry[column].1;
                column += 1;
                continue;
            }
            let Some(cell) = cells.next() else {
                break;
            };
            let span = |name: &str| {
                cell.attribute(name)
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1)
            };
            let (rowspan, colspan) = (span("rowspan"), span("colspan"));
            for c in column..(column + colspan).min(width) {
                row[c] = Some(cell);
                carry[c] = (rowspan - 1, Some(cell));
            }
            column += colspan;
        }
        out.push(row);
    }
    out
}

/// The tables directly in `section`, not in its subsections.
fn direct_tables<'a, 'input>(section: Node<'a, 'input>) -> Vec<Node<'a, 'input>> {
    let mut out = Vec::new();
    let mut stack: Vec<Node<'a, 'input>> = section.children().collect();
    stack.reverse();
    while let Some(node) = stack.pop() {
        if node.has_tag_name("section") {
            continue;
        }
        if node.has_tag_name("table") {
            out.push(node);
            continue;
        }
        let mut children: Vec<Node<'a, 'input>> = node.children().collect();
        children.reverse();
        stack.extend(children);
    }
    out
}

fn includes(items: &[Item]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::Include { id, .. } => out.push(id.clone()),
            Item::Select { cases, .. } => out.extend(cases.iter().map(|(_, id)| id.clone())),
            Item::Attribute { items, .. } => out.extend(includes(items)),
            Item::Any { .. } => {}
        }
    }
    out
}

/// Whether a condition stops mid-sentence: at a colon or comma, or after a word that needs more
/// ("is", "if", "and", …). One that merely lacks its full stop ("… is PDR. See Section
/// C.8.8.22.1", Table C.8-58) is complete: a condition runs to the end of its paragraph.
fn is_unfinished(condition: &str) -> bool {
    const OPEN_WORDS: &[&str] = &["is", "are", "if", "and", "or", "of", "equals", "the", "to"];
    condition.ends_with([':', ',', ';'])
        || condition
            .rsplit(' ')
            .next()
            .is_some_and(|word| OPEN_WORDS.contains(&word))
}

/// Whether an attribute-name cell (its `>` removed) is an inclusion: "Include Table …", but not
/// an attribute whose name starts with the word, such as "Includes Imaging Subject".
fn is_include(name: &str) -> bool {
    name == "Include" || name.starts_with("Include ")
}

/// What kind of row of any attribute a first cell without its `>`s is, if it is one: a row of
/// [`ANY_ROWS`], matched exactly, or one of the forms of the key tables of PS3.3 §F.5 (Table
/// F.5-1, …), "Any other Attribute of the <IE> IE Modules" or "Any Attribute of the <IE> IE
/// Modules" ([`ie_modules`]), "Any other Attribute of the Section <label> except <Name>
/// (gggg,eeee)" ([`module_except`]).
fn any_row(name: &str) -> Option<AnyRow> {
    if let Some((_, of)) = ANY_ROWS.iter().find(|(text, _)| *text == name) {
        return Some(*of);
    }
    if ie_modules(name).is_some() {
        return Some(AnyRow::IeModules);
    }
    module_except(name).map(|_| AnyRow::Module)
}

/// The Information Entity of "Any other Attribute of the Patient IE Modules" (`Patient`), "Any
/// Attribute of the SR Document IE Modules" (`SR Document`), PS3.3 §F.5: a name of words of
/// letters and digits.
fn ie_modules(name: &str) -> Option<&str> {
    let rest = name
        .strip_prefix("Any other Attribute of the ")
        .or_else(|| name.strip_prefix("Any Attribute of the "))?;
    let ie = rest.strip_suffix(" IE Modules")?;
    let words = ie
        .split(' ')
        .all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    (words && !ie.starts_with("Section ")).then_some(ie)
}

/// The section label and the text after "except" of "Any other Attribute of the Section C.24.2
/// except Encapsulated Document (0042,0011)" (PS3.3 Table F.5-32): `C.24.2`, `Encapsulated
/// Document (0042,0011)`. The section label is of letters, digits and dots, the text after
/// "except" ends with a tag.
fn module_except(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("Any other Attribute of the Section ")?;
    let (section, except) = rest.split_once(" except ")?;
    let label = !section.is_empty()
        && section
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.');
    (label && except.ends_with(')') && !literal_tags(except).is_empty())
        .then_some((section, except))
}

/// The tags `(gggg,eeee)` in `text` that are no repeating group.
fn literal_tags(text: &str) -> Vec<u32> {
    find_tags(text)
        .iter()
        .filter_map(|(_, _, tag)| crate::codegen::parse_tag(tag))
        .filter(|(_, mask)| *mask == u32::MAX)
        .map(|(tag, _)| tag)
        .collect()
}

/// The variant of `AttributeType` of a Type cell: `1`, `1C`, `2`, `2C` or `3` (PS3.5 §7.4).
fn attribute_type(text: &str) -> Option<&'static str> {
    Some(match text {
        "1" => "One",
        "1C" => "OneC",
        "2" => "Two",
        "2C" => "TwoC",
        "3" => "Three",
        _ => return None,
    })
}

/// The Type as the standard writes it (`1C`) of a variant of `Type` (`OneC`), as
/// [`attribute_type`] returns it.
fn type_text(kind: &str) -> &str {
    ["1", "1C", "2", "2C", "3"]
        .into_iter()
        .find(|text| attribute_type(text) == Some(kind))
        .unwrap_or(kind)
}

/// The attribute and value a paragraph says identify a case of a selection: "It is identified by
/// a Directory Record Type (0004,1430) of Value \"PATIENT\"." (PS3.3 §F.5.1) → (0004,1430),
/// `PATIENT`.
fn selected_by(paragraph: &str) -> Option<(u32, String)> {
    const PHRASE: &str = " of Value \"";
    let at = paragraph.find(PHRASE)?;
    let before = paragraph[..at].trim_end();
    let tag_text = before.get(before.len().checked_sub(11)?..)?;
    let (tag, mask) = crate::codegen::parse_tag(tag_text)?;
    let rest = &paragraph[at + PHRASE.len()..];
    let value = &rest[..rest.find('"')?];
    (mask == u32::MAX && !value.is_empty()).then(|| (tag, value.to_owned()))
}

/// Whether an attribute-name cell (its `>` removed) is an inclusion of an IOD's functional group
/// macros, which references no table: "Include one or more Functional Group Macros.", "Include
/// zero or more Functional Group Macros that are shared by all Frames. …" (PS3.3 Table
/// C.7.6.16-1).
fn is_functional_group_include(name: &str) -> bool {
    is_include(name) && name.contains(" Functional Group Macros") && !name.contains("Table ")
}

/// Where a functional group macro may be used, from its usage cell's text (PS3.3 §C.7.6.16): the
/// variant of `Placement`. `PerFrame` for "May not be used as a Shared Functional Group" or
/// "Shall not be used as a Shared Functional Group"; `Shared` for "May not be used as a
/// Per-Frame Functional Group" or "Shall be used as a Shared Functional Group"; any case, anywhere
/// in the text (in a condition too: "Required if created by conversion from a DICOM source; may
/// not be used as a Shared Functional Group", Table A.70-2). `Any` when the text says nothing of
/// it. `None` when it does in other words, or contradicts itself.
fn placement(usage: &str) -> Option<&'static str> {
    const PHRASES: &[(&str, &str)] = &[
        ("may not be used as a shared functional group", "PerFrame"),
        ("shall not be used as a shared functional group", "PerFrame"),
        ("shall be used as a per-frame functional group", "PerFrame"),
        ("may not be used as a per-frame functional group", "Shared"),
        (
            "shall not be used as a per-frame functional group",
            "Shared",
        ),
        ("shall be used as a shared functional group", "Shared"),
    ];
    let mut text = usage.to_lowercase();
    let mut found: Option<&'static str> = None;
    for (phrase, placement) in PHRASES {
        if text.contains(phrase) {
            if found.is_some_and(|f| f != *placement) {
                return None;
            }
            found = Some(placement);
            text = text.replace(phrase, "");
        }
    }
    let unread = [
        "shared functional group",
        "per-frame functional group",
        "per frame functional group",
    ]
    .iter()
    .any(|p| text.contains(p))
        || (text.contains("used as a") && text.contains("functional group"));
    (!unread).then_some(found.unwrap_or("Any"))
}

/// The condition an inclusion's first cell gives after the table reference ("Include Table
/// C.18.2-1 if and only if Value Type (0040,A040) is NUM.", PS3.3 Table C.17-5): the words from
/// `if` on, as the standard words them.
fn include_condition(cell: &str) -> Option<String> {
    let name = cell.trim_start_matches(['>', ' ']);
    let reference = name.strip_prefix("Include")?.trim_start();
    let at = reference.find(" if ")?;
    let condition = reference.get(at + 1..)?.trim();
    (!condition.is_empty()).then(|| condition.to_owned())
}

/// Whether an inclusion's description gives an attribute of the macro another type in the
/// including table, which the model has no place for: a sentence that says "in this Module" and
/// then "is Type" or "is specialized to be Type" ("in this Module, Attribute Fill Style Sequence
/// (0070,0233) is Type 1C.", PS3.3 Table C.10-5; "in this Module Attribute Performed Protocol
/// Code Sequence (0040,0260) is Type 1 …", Table C.8.26.1-1; "in this Module, Primary Anatomic
/// Structure Sequence (0008,2228) is specialized to be Type 1C; …", Table C.8.17.5-1), or one that
/// says "shall be Type" and a type ("Code Meaning (0008,0104) shall be Type 3 for historical
/// reasons.", Table C.8-5). A sentence that only restates a type ("Although … is Type 3, …") is no
/// specialization.
fn specializes_type(description: &str) -> bool {
    let in_module = description.match_indices("in this Module").any(|(at, _)| {
        let rest = description.get(at..).unwrap_or_default();
        let sentence = rest.split(". ").next().unwrap_or(rest);
        sentence.contains(" is Type ") || sentence.contains(" is specialized to be Type ")
    });
    let shall_be = description
        .match_indices("shall be Type ")
        .any(|(at, text)| {
            description
                .get(at + text.len()..)
                .is_some_and(|rest| rest.starts_with(['1', '2', '3']))
        });
    in_module || shall_be
}

/// Where the condition starts in a paragraph: at the start of a sentence that starts one of
/// `starts`.
fn find_condition_start(paragraph: &str, starts: &[&str]) -> Option<usize> {
    starts
        .iter()
        .flat_map(|start| {
            paragraph
                .match_indices(start)
                .map(|(i, _)| i)
                .filter(|&i| i == 0 || paragraph[..i].ends_with(". "))
        })
        .min()
}

/// Where a condition worded otherwise ([`OTHER_CONDITION_STARTS`]) starts in a paragraph: at the
/// start of a sentence that starts one of those forms and, up to its full stop, holds one of the
/// form's words.
fn find_other_condition_start(paragraph: &str) -> Option<usize> {
    let mut starts = std::iter::once(0).chain(paragraph.match_indices(". ").map(|(i, _)| i + 2));
    starts.find(|&i| {
        let sentence = paragraph.get(i..).unwrap_or_default();
        let sentence = sentence
            .find(". ")
            .and_then(|end| sentence.get(..end))
            .unwrap_or(sentence);
        OTHER_CONDITION_STARTS.iter().any(|(start, words)| {
            sentence.starts_with(start)
                && (words.is_empty() || words.iter().any(|w| sentence.contains(w)))
        })
    })
}

fn olink_label(doc: &str, ptr: &str) -> String {
    if ptr.is_empty() || ptr == doc {
        return doc.to_owned();
    }
    let target = if let Some(rest) = ptr.strip_prefix("table_") {
        format!("Table {rest}")
    } else if let Some(rest) = ptr.strip_prefix("sect_") {
        if rest.starts_with("CID") || rest.starts_with("TID") {
            rest.replace('_', " ")
        } else {
            format!("Section {rest}")
        }
    } else if let Some(rest) = ptr.strip_prefix("chapter_") {
        format!("Chapter {rest}")
    } else {
        ptr.to_owned()
    };
    format!("{doc} {target}")
}

/// The `variablelist`s directly in `section`: not in a subsection, nor in a table's cell.
fn section_lists<'a, 'input>(section: Node<'a, 'input>) -> Vec<Node<'a, 'input>> {
    let mut out = Vec::new();
    let mut stack: Vec<Node<'a, 'input>> = section.children().collect();
    stack.reverse();
    while let Some(node) = stack.pop() {
        if node.has_tag_name("section") || node.has_tag_name("table") {
            continue;
        }
        if node.has_tag_name("variablelist") {
            out.push(node);
            continue;
        }
        let mut children: Vec<Node<'a, 'input>> = node.children().collect();
        children.reverse();
        stack.extend(children);
    }
    out
}

/// Reads a value list's title (PS3.5 §6.3): "Enumerated Values", "Defined Terms", "Retired
/// Defined Terms", in any case, with or without the colon, perhaps after "Value N" and before
/// what the list is for. `None` for any other title.
fn parse_list_title(title: &str) -> Option<ListTitle<'_>> {
    let title = title.trim().trim_end_matches(':').trim_end();
    let lower = title.to_ascii_lowercase();
    let mut at = 0;
    let mut position = None;
    if let Some(rest) = lower.strip_prefix("value ") {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let number = rest.get(..digits)?.parse::<u8>().ok()?;
        if !rest[digits..].starts_with(' ') {
            return None;
        }
        position = Some(number);
        at = "value ".len() + digits + 1;
    }
    if lower[at..].starts_with("retired ") {
        at += "retired ".len();
    }
    let kinds = [
        ("enumerated values", false),
        ("enumerated value", false),
        ("defined terms", true),
        ("defined term", true),
    ];
    let (word, defined) = kinds
        .iter()
        .find(|(word, _)| lower[at..].starts_with(word))?;
    at += word.len();
    let rest = &title[at..];
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    Some(ListTitle {
        defined: *defined,
        position,
        rest: rest.trim(),
    })
}

/// The value a list is for, from what its title says after the kind (`title.rest`), for the
/// attribute whose tag is `tag_text`: `Ok(None)` for every value, `Ok(Some(n))` for Value n; or
/// why the list is left out: it applies under a condition or to one case only, or it is for
/// another attribute.
fn list_scope(title: &ListTitle<'_>, tag_text: &str) -> Result<Option<u8>, Kind> {
    let rest = title.rest;
    if rest.is_empty() {
        return Ok(title.position);
    }
    let conditional = ["if ", "when "].iter().any(|w| rest.starts_with(w))
        || [" if ", " when ", " is ", " = ", " not "]
            .iter()
            .any(|w| rest.contains(w));
    if conditional || title.position.is_some() {
        return Err(Kind::ValuesConditional);
    }
    let Some(target) = rest
        .strip_prefix("for ")
        .or_else(|| rest.strip_prefix("of "))
    else {
        return Err(Kind::ValuesConditional);
    };
    if let Some(n) = value_number(target) {
        return Ok(Some(n));
    }
    let tags = find_tags(target);
    let Some(&(_, end, _)) = tags.last() else {
        // "Defined Terms for CT:", "Enumerated Values for Bit 0 (lsb):".
        return Err(Kind::ValuesConditional);
    };
    if !tags.iter().any(|(_, _, tag)| tag == tag_text) {
        return Err(Kind::ValuesOtherAttribute);
    }
    let after = target[end..].trim();
    if after.is_empty() {
        return Ok(None);
    }
    value_number(after).map(Some).ok_or(Kind::ValuesConditional)
}

/// The part of what a list's title says after the kind that names what the list is for, without
/// its condition: "for Samples per Pixel (0028,0002)" of "for Samples per Pixel (0028,0002) when
/// Photometric Interpretation (0028,0004) is MONOCHROME2"; empty for "when Bits Allocated
/// (0028,0100) is 8".
fn list_target(rest: &str) -> &str {
    if rest.starts_with("if ") || rest.starts_with("when ") {
        return "";
    }
    let end = [" if ", " when "]
        .iter()
        .filter_map(|w| rest.find(w))
        .min()
        .unwrap_or(rest.len());
    &rest[..end]
}

/// `n` of a text that is "Value n" and nothing else.
fn value_number(text: &str) -> Option<u8> {
    let digits = text.strip_prefix("Value ")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The tags `(gggg,eeee)` in `text`, a space after the comma allowed, as `(start, end, tag)`
/// with the tag in upper case without the space, `x` kept for a repeating group.
fn find_tags(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    for (start, _) in text.match_indices('(') {
        let Some(end) = text[start..].find(')').map(|e| start + e + 1) else {
            continue;
        };
        let inner: String = text[start + 1..end - 1]
            .chars()
            .filter(|c| *c != ' ')
            .collect();
        let Some((group, element)) = inner.split_once(',') else {
            continue;
        };
        let is_hex = |s: &str| s.len() == 4 && s.chars().all(|c| c.is_ascii_hexdigit() || c == 'x');
        if is_hex(group) && is_hex(element) {
            let tag = format!(
                "({},{})",
                group.to_ascii_uppercase(),
                element.to_ascii_uppercase()
            )
            .replace('X', "x");
            out.push((start, end, tag));
        }
    }
    out
}

/// The attribute names a section's title gives: "Image Type"; "Physical Units X Direction and
/// Physical Units Y Direction"; "Bits Allocated, Bits Stored, and High Bit".
fn section_names(title: &str) -> Vec<&str> {
    title
        .split(", and ")
        .flat_map(|part| part.split(", "))
        .flat_map(|part| part.split(" and "))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

/// Whether a list's lead paragraph makes it apply under a condition: "When View Code Sequence
/// (0054,0220) indicates a short axis view, then the Enumerated Values are:".
fn is_conditional_lead(lead: &str) -> bool {
    (lead.starts_with("When ") || lead.starts_with("If ")) && lead.ends_with(':')
}

/// The value a list is for, from its lead paragraph: "Value 1 shall identify …"; "… uses one of
/// the following Defined Terms for Value 3:".
fn lead_position(lead: &str) -> Option<u8> {
    if let Some(rest) = lead.strip_prefix("Value ") {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if rest[digits.len()..].starts_with(' ') {
            return digits.parse().ok();
        }
    }
    let rest = lead.strip_suffix(':')?;
    let at = rest.rfind("for Value ")?;
    value_number(&rest[at + "for ".len()..])
}

/// Whether a list entry is a value of the form `form` rather than a pattern, a range or a
/// placeholder ("CS000-CS999", "ROW\R1,R2,R3, etc.", "BIN_i").
fn is_plain_term(term: &str, form: TermForm) -> bool {
    match form {
        TermForm::Integer => parse_integer_term(term).is_some(),
        TermForm::Real => parse_real_term(term).is_some(),
        TermForm::Code => {
            !term.is_empty()
                && !term
                    .bytes()
                    .any(|b| b.is_ascii_lowercase() || b == b'\\' || b == b',' || b == b'-')
        }
        TermForm::Text => !term.is_empty() && !term.contains('\\') && !term.contains(", etc"),
    }
}

/// An integer list entry: decimal with an optional sign, or hexadecimal with a trailing `H`.
fn parse_integer_term(term: &str) -> Option<i128> {
    if let Some(hex) = term.strip_suffix('H') {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return i128::from_str_radix(hex, 16).ok();
    }
    let digits = term.strip_prefix(['+', '-']).unwrap_or(term);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    term.trim_start_matches('+').parse().ok()
}

/// A real list entry: an integer entry, or a decimal number with a fraction or exponent.
fn parse_real_term(term: &str) -> Option<f64> {
    if let Some(integer) = parse_integer_term(term) {
        return Some(integer as f64);
    }
    let valid = term
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'));
    if !valid || !term.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    term.parse().ok().filter(|v: &f64| v.is_finite())
}

/// Merges the lists of the same kind for the same values, keeping the first's place and each
/// term once: "Retired Defined Terms" after "Defined Terms" (PS3.3 §C.7.3.1.1.1), a list in the
/// description and one in the section it refers to.
fn merge_lists(lists: Vec<ValueList>) -> Vec<ValueList> {
    let mut out: Vec<ValueList> = Vec::new();
    for list in lists {
        if let Some(same) = out
            .iter_mut()
            .find(|o| o.defined == list.defined && o.position == list.position)
        {
            for term in list.terms {
                if !same.terms.contains(&term) {
                    same.terms.push(term);
                }
            }
        } else {
            let mut list = list;
            let mut seen = Vec::new();
            list.terms.retain(|t| {
                let new = !seen.contains(t);
                seen.push(t.clone());
                new
            });
            out.push(list);
        }
    }
    out
}

fn normalize(raw: &str) -> String {
    raw.replace('\u{200B}', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Pairs each retired SOP Class `(name, UID)` with the UID of the SOP Class of Table B.5-1 in
/// `sop_rows` of the same name; a retired class no class has the name of is left out. Fails on a
/// retired UID that is not a UID, a retired class listed twice, or a name two classes have.
/// Sorted by the retired UID.
fn pair_retired(
    retired: &[(String, String)],
    sop_rows: &[SopRow],
) -> Result<Vec<(String, String)>, String> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for (name, uid) in retired {
        if !is_uid(uid) {
            return Err(format!(
                "part04.xml: {RETIRED_SOP_TABLE}: {uid:?} ({name}) is not a UID"
            ));
        }
        if !seen.insert(uid) {
            return Err(format!(
                "part04.xml: {RETIRED_SOP_TABLE}: {uid} listed twice"
            ));
        }
        let matches: Vec<&SopRow> = sop_rows
            .iter()
            .filter(|row| row.table == REPLACING_SOP_TABLE && row.name == *name)
            .collect();
        match matches.as_slice() {
            [] => {}
            [row] if is_uid(&row.uid) => pairs.push((uid.clone(), row.uid.clone())),
            _ => {
                return Err(format!(
                    "part04.xml: {RETIRED_SOP_TABLE}: {uid} {name}: no single SOP Class of \
                     {REPLACING_SOP_TABLE} with a UID has that name"
                ));
            }
        }
    }
    pairs.sort();
    Ok(pairs)
}

fn is_uid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .split('.')
            .all(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
}

/// `table_C.7-1` → `C_7_1`, `sect_C.7.1.1` → `C_7_1_1`.
fn ident(id: &str) -> String {
    let rest = id
        .strip_prefix("table_")
        .or_else(|| id.strip_prefix("sect_"))
        .unwrap_or(id);
    rest.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// The static of a module (`MODULE_C_7_1_1`) or of a table's entries (`ENTRIES_C_7_1`).
fn static_name(id: &str) -> String {
    if id.starts_with("sect_") {
        format!("MODULE_{}", ident(id))
    } else {
        entries_name(id)
    }
}

fn entries_name(table_id: &str) -> String {
    format!("ENTRIES_{}", ident(table_id))
}

fn macro_name(table_id: &str) -> String {
    format!("MACRO_{}", ident(table_id))
}

/// The static of an IOD's functional group macros, by the table's label: `A.38-2` →
/// `FUNCTIONAL_GROUPS_A_38_2`.
fn functional_groups_name(label: &str) -> String {
    format!("FUNCTIONAL_GROUPS_{}", ident(label))
}

fn quote(text: &str) -> String {
    let mut chars = text.chars();
    let cut: String = chars.by_ref().take(QUOTE_LIMIT).collect();
    if chars.next().is_some() {
        format!("{cut}…")
    } else {
        cut
    }
}

/// Escapes a table cell of `UNPARSED.md`.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('<', "&lt;")
        .replace('`', "\\`")
}

#[cfg(test)]
mod tests {
    use roxmltree::{Document, Node};

    use super::{
        AnyItem, AnyRow, CONDITION_STARTS, Generator, INCLUDE_CONDITION_STARTS, Item, Kind,
        ListTitle, Table, TermForm, UsageInfo, ValueList, any_row, find_condition_start,
        find_other_condition_start, find_tags, grid, ident, include_condition, includes,
        is_conditional_lead, is_functional_group_include, is_include, is_plain_term, lead_position,
        list_scope, merge_lists, olink_label, overrides_all, parse_integer_term, parse_list_title,
        parse_real_term, placement, quote, read_override, section_names, selected_by, sentences,
        specializes_type, states_override,
    };
    use super::{SopRow, pair_retired};

    fn sop_row(table: &str, name: &str, uid: &str) -> SopRow {
        SopRow {
            table: format!("Table {table} (PS3.4)"),
            name: name.to_owned(),
            uid: uid.to_owned(),
            target: None,
        }
    }

    /// A retired SOP Class is named by its own PS3.6 name, else as replaced by its replacement.
    #[test]
    fn labels_retired_sop_classes() {
        let own = "Ultrasound Image Storage (Retired)".to_owned();
        assert_eq!(
            super::retired_label("1.2.3", Some(&own), "Ultrasound Image Storage"),
            "1.2.3 Ultrasound Image Storage (Retired)"
        );
        assert_eq!(
            super::retired_label("1.2.3", None, "Ultrasound Image Storage"),
            "1.2.3 (retired, replaced by Ultrasound Image Storage)"
        );
    }

    /// PS3.4 §B.6: a retired SOP Class is replaced by the class of Table B.5-1 of its name; one
    /// no class of that table has the name of has no replacement.
    #[test]
    fn pairs_retired_sop_classes_by_name_with_table_b_5_1() {
        let rows = [
            sop_row("B.5-1", "Ultrasound Image Storage", "1.2.3.6.1"),
            sop_row("B.5-1", "Nuclear Medicine Image Storage", "1.2.3.20"),
            sop_row("GG.3-1", "Bi-plane Storage", "1.2.3.99"),
        ];
        let retired = |name: &str, uid: &str| (name.to_owned(), uid.to_owned());
        let pairs = pair_retired(
            &[
                retired("Nuclear Medicine Image Storage", "1.2.3.5"),
                retired("Ultrasound Image Storage", "1.2.3.4"),
                retired("Bi-plane Storage", "1.2.3.12.3"),
            ],
            &rows,
        )
        .expect("paired");
        assert_eq!(
            pairs,
            [
                ("1.2.3.4".to_owned(), "1.2.3.6.1".to_owned()),
                ("1.2.3.5".to_owned(), "1.2.3.20".to_owned()),
            ]
        );

        // A name two classes have, a malformed UID, a class listed twice: the generator fails.
        let twice = [
            sop_row("B.5-1", "Ultrasound Image Storage", "1.2.3.6.1"),
            sop_row("B.5-1", "Ultrasound Image Storage", "1.2.3.6.2"),
        ];
        assert!(pair_retired(&[retired("Ultrasound Image Storage", "1.2.3.4")], &twice).is_err());
        assert!(pair_retired(&[retired("Ultrasound Image Storage", "1.2.x")], &rows).is_err());
        assert!(
            pair_retired(
                &[
                    retired("Ultrasound Image Storage", "1.2.3.4"),
                    retired("Ultrasound Image Storage", "1.2.3.4"),
                ],
                &rows
            )
            .is_err()
        );
        // Listed twice with no class of Table B.5-1 of its name: fails too.
        assert!(
            pair_retired(
                &[
                    retired("Bi-plane Storage", "1.2.3.12.3"),
                    retired("Bi-plane Storage", "1.2.3.12.3"),
                ],
                &rows
            )
            .is_err()
        );
    }

    /// An unconditional inclusion of the table `id`.
    fn include(id: &str) -> Item {
        Item::Include {
            id: id.to_owned(),
            condition: None,
        }
    }

    #[test]
    fn finds_conditions_at_the_start_of_a_sentence() {
        assert_eq!(
            find_condition_start("Required if X is present.", CONDITION_STARTS),
            Some(0)
        );
        assert_eq!(
            find_condition_start("The name. Required if X is present.", CONDITION_STARTS),
            Some(10)
        );
        assert_eq!(
            find_condition_start(
                "Shall be present if Y. May be present otherwise.",
                CONDITION_STARTS
            ),
            Some(0)
        );
        assert_eq!(
            find_condition_start("Not Required here.", CONDITION_STARTS),
            None
        );
        assert_eq!(
            find_condition_start("The required Value.", CONDITION_STARTS),
            None
        );
    }

    #[test]
    fn reads_the_condition_of_an_inclusion_after_the_table_reference() {
        assert_eq!(
            include_condition(
                "Include Table C.18.2-1 if and only if Value Type (0040,A040) is NUM."
            )
            .as_deref(),
            Some("if and only if Value Type (0040,A040) is NUM.")
        );
        assert_eq!(
            include_condition(">Include Table C.11-1b if a Modality LUT is to be applied.")
                .as_deref(),
            Some("if a Modality LUT is to be applied.")
        );
        assert_eq!(include_condition(">>Include Table 10-18"), None);
        assert_eq!(include_condition("Include Table 10-18 Macro"), None);
    }

    #[test]
    fn finds_the_condition_of_an_inclusion_in_its_description() {
        let xml = r#"<td>
            <para>in this Module, Attribute Fill Style Sequence (0070,0233) is Type 1C.</para>
            <para>Required if Graphic Filled (0070,0024) equals Y.</para>
            <para>See Section C.10.5.1.3.14.</para>
        </td>"#;
        let doc = Document::parse(xml).expect("XML");
        let generator = Generator::new(&doc);
        let cell = doc.root_element();
        assert_eq!(
            generator
                .condition_from(cell, INCLUDE_CONDITION_STARTS)
                .as_deref(),
            Some("Required if Graphic Filled (0070,0024) equals Y.")
        );

        let xml = r#"<td>
            <para>Include if X (0022,1436) contains an Item.</para>
            <para>May be present otherwise.</para>
            <para>D CID 4260</para>
        </td>"#;
        let doc = Document::parse(xml).expect("XML");
        let generator = Generator::new(&doc);
        let cell = doc.root_element();
        assert_eq!(
            generator
                .condition_from(cell, INCLUDE_CONDITION_STARTS)
                .as_deref(),
            Some("Include if X (0022,1436) contains an Item. May be present otherwise.")
        );
        // An attribute's condition never starts so.
        assert_eq!(generator.condition(cell), None);

        let xml = "<td><para>Baseline CID 7021.</para></td>";
        let doc = Document::parse(xml).expect("XML");
        let generator = Generator::new(&doc);
        assert_eq!(
            generator.condition_from(doc.root_element(), INCLUDE_CONDITION_STARTS),
            None
        );
    }

    #[test]
    fn keeps_the_text_after_m_and_u() {
        let doc = Document::parse("<book/>").expect("XML");
        let mut generator = Generator::new(&doc);
        let note = |usage: UsageInfo| match usage {
            UsageInfo::Mandatory(note) | UsageInfo::UserOption(note) => note,
            UsageInfo::Conditional(_) => panic!("not M or U"),
        };
        assert_eq!(note(generator.parse_usage("M", "Table A", "X")), None);
        assert_eq!(
            note(generator.parse_usage("M - See Section A.26.5", "Table A", "X")).as_deref(),
            Some("See Section A.26.5")
        );
        assert_eq!(
            note(generator.parse_usage(
                "U - Shall not be present if the ICC Profile Module is present.",
                "Table A",
                "X"
            ))
            .as_deref(),
            Some("Shall not be present if the ICC Profile Module is present.")
        );
        assert!(generator.findings.is_empty());
    }

    #[test]
    fn tells_type_specializations_in_an_inclusions_description() {
        assert!(specializes_type(
            "in this Module, Attribute Fill Style Sequence (0070,0233) is Type 1C. Required if X."
        ));
        assert!(specializes_type(
            "in this Module, Primary Anatomic Structure Sequence (0008,2228) is specialized to be \
             Type 1C; required if …"
        ));
        assert!(specializes_type(
            "in this Module Attribute Performed Protocol Code Sequence (0040,0260) is Type 1 and \
             the Defined CID is 4254."
        ));
        assert!(specializes_type(
            "Code Meaning (0008,0104) shall be Type 3 for historical reasons."
        ));
        assert!(!specializes_type("Baseline CID 7021."));
        assert!(!specializes_type(
            "Required if Graphic Filled (0070,0024) equals Y."
        ));
        // A type restated, not specialized.
        assert!(!specializes_type(
            "Although Primary Anatomic Structure Sequence (0008,2228) is Type 3, it is important \
             that it be present."
        ));
        assert!(!specializes_type(
            "in this Module Scheduled Protocol Code Sequence (0040,0008) has the Defined CIDs \
             4250 and 4251. The Code is Type 1 there."
        ));
    }

    #[test]
    fn tells_inclusions_from_attributes_named_like_one() {
        assert!(is_include(
            "Include Table 10-18 \"Issuer of Patient ID Macro\""
        ));
        assert!(!is_include("Includes Imaging Subject"));
        assert!(!is_include("Number of Fractions Included"));
    }

    #[test]
    fn spells_out_cross_references_to_other_parts() {
        assert_eq!(olink_label("PS3.16", "sect_CID_7021"), "PS3.16 CID 7021");
        assert_eq!(olink_label("PS3.5", "sect_7.4"), "PS3.5 Section 7.4");
        assert_eq!(olink_label("PS3.6", "table_A-1"), "PS3.6 Table A-1");
        assert_eq!(olink_label("PS3.5", "PS3.5"), "PS3.5");
    }

    #[test]
    fn names_statics_after_labels() {
        assert_eq!(ident("table_C.7-1"), "C_7_1");
        assert_eq!(ident("sect_C.7.1.1"), "C_7_1_1");
        assert_eq!(ident("table_C.7-11a"), "C_7_11A");
    }

    #[test]
    fn cuts_long_quotes() {
        assert_eq!(quote("short"), "short");
        let long = "x".repeat(200);
        assert_eq!(quote(&long).chars().count(), super::QUOTE_LIMIT + 1);
    }

    fn attribute(tag: u32, items: Vec<Item>) -> Item {
        Item::Attribute {
            tag,
            mask: u32::MAX,
            kind: "One",
            condition: None,
            items,
            values: Vec::new(),
            overrides: Vec::new(),
        }
    }

    /// Rows nest by their `>` depth; a row below a left-out row is left out with it; a row below
    /// an inclusion is kept beside the inclusion; each such row is a finding.
    #[test]
    fn nests_rows_by_depth() {
        let doc = Document::parse("<book/>").expect("XML");
        let mut generator = Generator::new(&doc);
        let row = |depth: usize, item: Option<Item>| (depth, item, String::new());
        let rows = vec![
            row(0, Some(attribute(1, Vec::new()))),
            row(1, Some(attribute(2, Vec::new()))),
            row(2, Some(attribute(3, Vec::new()))),
            row(1, Some(include("table_10-18"))),
            row(0, None),
            row(1, Some(attribute(4, Vec::new()))),
            row(0, Some(include("table_8.8-1"))),
            row(1, Some(attribute(5, Vec::new()))),
            row(2, Some(attribute(6, Vec::new()))),
        ];
        let items = generator.nest(rows, "Table X");
        assert_eq!(
            items,
            vec![
                attribute(
                    1,
                    vec![
                        attribute(2, vec![attribute(3, Vec::new())]),
                        include("table_10-18"),
                    ]
                ),
                include("table_8.8-1"),
                attribute(5, vec![attribute(6, Vec::new())]),
            ]
        );
        let kinds: Vec<Kind> = generator.findings.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [Kind::UnderDroppedRow, Kind::NestingSkipped]);
    }

    /// Where a functional group macro may be used, in the wordings of PS3.3 2026e's tables; other
    /// wordings of it are not read.
    #[test]
    fn reads_the_placement_of_a_functional_group_macro() {
        let cases = [
            ("M", Some("Any")),
            ("C - Required if X is present.", Some("Any")),
            (
                "U - May be used only if Photometric Interpretation (0028,0004) is MONOCHROME2.",
                Some("Any"),
            ),
            (
                "C - Required if Derivation Image Functional Group (C.7.6.16.2.6) is not present.",
                Some("Any"),
            ),
            (
                "M - May not be used as a Shared Functional Group.",
                Some("PerFrame"),
            ),
            (
                "M - shall not be used as a Shared Functional Group",
                Some("PerFrame"),
            ),
            (
                "U - Shall not be used as a shared functional group",
                Some("PerFrame"),
            ),
            (
                "C - Required if created by conversion from a DICOM source; may not be used as a \
                 Shared Functional Group",
                Some("PerFrame"),
            ),
            (
                "C - Required if not empty. Shall not be used as a Shared Functional Group.",
                Some("PerFrame"),
            ),
            (
                "M - May not be used as a Per-Frame Functional Group. See A.59.4.1.2.",
                Some("Shared"),
            ),
            (
                "M - Shall be used as a Shared Functional Group.",
                Some("Shared"),
            ),
            (
                "M - Shall be used as a shared functional group",
                Some("Shared"),
            ),
            // Other words, or both.
            ("U - May be used as a Shared Functional Group only.", None),
            ("M - Should be used as a Per Frame Functional Group.", None),
            (
                "M - May not be used as a Shared Functional Group. Shall be used as a Shared \
                 Functional Group.",
                None,
            ),
        ];
        for (usage, expected) in cases {
            assert_eq!(placement(usage), expected, "{usage}");
        }
    }

    #[test]
    fn tells_functional_group_inclusions() {
        assert!(is_functional_group_include(
            "Include one or more Functional Group Macros."
        ));
        assert!(is_functional_group_include(
            "Include zero or more Functional Group Macros that are shared by all Frames."
        ));
        assert!(!is_functional_group_include(
            "Include Table C.7.6.16-12b \"Real World Value Mapping Item Macro\""
        ));
        assert!(!is_functional_group_include(
            "Include Record Selection Keys"
        ));
    }

    /// The table of `xml:id` `id` and label `label`, with the columns of an attribute table and
    /// `rows` as its body.
    fn attribute_table(id: &str, label: &str, rows: &str) -> String {
        format!(
            r#"<table label="{label}" xml:id="{id}"><caption>T Attributes</caption>
                <thead><tr><th>Attribute Name</th><th>Tag</th><th>Type</th>
                <th>Attribute Description</th></tr></thead><tbody>{rows}</tbody></table>"#
        )
    }

    /// In a module that holds functional group sequences, the row "Include … Functional Group
    /// Macros" in the items of one of them stands for the IOD's functional groups: it is no row
    /// of the module, and no finding. Anywhere else it stays a finding.
    #[test]
    fn skips_the_functional_group_rows_of_their_sequences() {
        let rows = r#"
            <tr><td>Shared Functional Groups Sequence</td><td>(5200,9229)</td><td>1</td>
                <td>Groups.</td></tr>
            <tr><td colspan="3">&gt;Include one or more Functional Group Macros.</td>
                <td>For each IOD …</td></tr>
            <tr><td>Instance Number</td><td>(0020,0013)</td><td>1</td><td>A number.</td></tr>
            <tr><td colspan="3">&gt;Include one or more Functional Group Macros.</td>
                <td>Not here.</td></tr>"#;
        let xml = format!(
            r#"<book xmlns:xml="http://www.w3.org/XML/1998/namespace">
                <section label="C.7.6.16" xml:id="sect_C.7.6.16"><title>M Module</title>{}</section>
                <section label="C.9" xml:id="sect_C.9"><title>N Module</title>{}</section>
            </book>"#,
            attribute_table("table_C.7.6.16-1", "C.7.6.16-1", rows),
            attribute_table("table_C.9-1", "C.9-1", rows)
        );
        let doc = Document::parse(&xml).expect("XML");
        let mut generator = Generator::new(&doc);
        generator.read_table("table_C.7.6.16-1");
        let expected = vec![
            attribute(0x5200_9229, Vec::new()),
            attribute(0x0020_0013, Vec::new()),
        ];
        assert_eq!(generator.tables["table_C.7.6.16-1"].items, expected);
        let kinds: Vec<Kind> = generator.findings.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [Kind::IncludeWithoutTable]);

        // Another module's table: both rows are findings.
        let mut generator = Generator::new(&doc);
        generator.read_table("table_C.9-1");
        assert_eq!(generator.tables["table_C.9-1"].items, expected);
        let kinds: Vec<Kind> = generator.findings.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            [Kind::IncludeWithoutTable, Kind::IncludeWithoutTable]
        );
    }

    /// A functional group macro table's rows: each macro the first attribute table of the
    /// section its row references, with its usage and placement; a row whose section has no
    /// table, and a placement in other words, are findings.
    #[test]
    fn reads_the_rows_of_a_functional_group_macro_table() {
        let sequence = r#"<tr><td>Pixel Measures Sequence</td><td>(0028,9110)</td><td>1</td>
            <td>One Item.</td></tr>"#;
        let xml = format!(
            r#"<book xmlns:xml="http://www.w3.org/XML/1998/namespace">
                <section label="A.1" xml:id="sect_A.1"><title>X IOD</title>
                    <table label="A.1-2" xml:id="table_A.1-2"><caption>X Functional Group Macros</caption>
                        <thead><tr><th>Functional Group Macro</th><th>Section</th><th>Usage</th></tr></thead>
                        <tbody>
                            <tr><td>Pixel Measures</td><td><xref linkend="sect_C.1"/></td>
                                <td>M - May not be used as a Shared Functional Group.</td></tr>
                            <tr><td>Odd</td><td><xref linkend="sect_C.1"/></td>
                                <td>U - May be used as a Shared Functional Group only.</td></tr>
                            <tr><td>Missing</td><td><xref linkend="sect_C.2"/></td><td>U</td></tr>
                        </tbody>
                    </table>
                </section>
                <section label="C.1" xml:id="sect_C.1"><title>Pixel Measures Macro</title>{}{}</section>
                <section label="C.2" xml:id="sect_C.2"><title>Nothing</title><para/></section>
            </book>"#,
            attribute_table("table_C.1-1", "C.1-1", sequence),
            attribute_table("table_C.1-2", "C.1-2", sequence)
        );
        let doc = Document::parse(&xml).expect("XML");
        let mut generator = Generator::new(&doc);
        let table = doc
            .descendants()
            .find(|n| n.attribute("label") == Some("A.1-2"))
            .expect("the table");
        let rows = generator.read_functional_group_rows(table, "A.1-2");
        let read: Vec<(&str, &str, Option<&str>)> = rows
            .iter()
            .map(|r| {
                let note = match &r.usage {
                    UsageInfo::Mandatory(note) | UsageInfo::UserOption(note) => note.as_deref(),
                    UsageInfo::Conditional(_) => None,
                };
                (r.table.as_str(), r.placement, note)
            })
            .collect();
        assert_eq!(
            read,
            [
                (
                    "table_C.1-1",
                    "PerFrame",
                    Some("May not be used as a Shared Functional Group.")
                ),
                (
                    "table_C.1-1",
                    "Any",
                    Some("May be used as a Shared Functional Group only.")
                ),
            ]
        );
        assert!(generator.included.contains("table_C.1-1"));
        assert!(generator.tables.contains_key("table_C.1-1"));
        assert!(!generator.tables.contains_key("table_C.1-2"));
        let kinds: Vec<Kind> = generator.findings.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            [Kind::PlacementUnread, Kind::FunctionalGroupWithoutTable]
        );

        // The section's second table is not included by its first: a finding.
        generator.check_module_tables();
        assert_eq!(
            generator.findings.last().map(|f| f.kind),
            Some(Kind::FunctionalGroupOtherTables)
        );
    }

    /// Each functional group macro table goes to the IOD of its section; an IOD that uses a
    /// module holding functional groups and has no table takes the one its "… Functional Group
    /// …" section refers to. A table in no IOD's section, an IOD with such a module but no table,
    /// and an IOD with a table but no such module are findings.
    #[test]
    fn gives_each_iod_its_functional_group_macros() {
        let fg_table = |label: &str| {
            format!(
                r#"<table label="{label}" xml:id="table_{label}"><caption>FG</caption>
                    <thead><tr><th>Functional Group Macro</th><th>Section</th><th>Usage</th></tr></thead>
                    <tbody><tr><td>M</td><td><xref linkend="sect_C.1"/></td><td>M</td></tr></tbody>
                </table>"#
            )
        };
        let sequence = r#"<tr><td>M Sequence</td><td>(0028,9110)</td><td>1</td>
            <td>One Item.</td></tr>"#;
        let xml = format!(
            r#"<book xmlns:xml="http://www.w3.org/XML/1998/namespace">
                <section label="A.1" xml:id="sect_A.1"><title>Own IOD</title>{}</section>
                <section label="A.2" xml:id="sect_A.2"><title>Referring IOD</title>
                    <section label="A.2.4" xml:id="sect_A.2.4"><title>Referring Functional Group Macros</title>
                        <para><xref linkend="table_A.1-2"/> specifies the use of the Functional Group Macros.</para>
                    </section>
                </section>
                <section label="A.3" xml:id="sect_A.3"><title>Missing IOD</title></section>
                <section label="A.4" xml:id="sect_A.4"><title>Moduleless IOD</title>{}</section>
                <section label="B.1" xml:id="sect_B.1"><title>Elsewhere</title>{}</section>
                <section label="C.1" xml:id="sect_C.1"><title>M Macro</title>{}</section>
            </book>"#,
            fg_table("A.1-2"),
            fg_table("A.4-2"),
            fg_table("A.9-2"),
            attribute_table("table_C.1-1", "C.1-1", sequence)
        );
        let doc = Document::parse(&xml).expect("XML");
        let mut generator = Generator::new(&doc);
        let node = |id: &str| {
            doc.descendants()
                .find(|n| n.attribute((super::XML_NS, "id")) == Some(id))
                .expect(id)
                .id()
        };
        generator.modules.insert(
            "sect_C.7.6.16".to_owned(),
            super::ModuleInfo {
                section: "C.7.6.16".to_owned(),
                name: "Multi-frame Functional Groups Module".to_owned(),
                table: None,
                others: Vec::new(),
            },
        );
        for (section, holds) in [("A.1", true), ("A.2", true), ("A.3", true), ("A.4", false)] {
            let rows = if holds {
                vec![super::ModuleRow {
                    ie: "Image".to_owned(),
                    module: "sect_C.7.6.16".to_owned(),
                    usage: UsageInfo::Mandatory(None),
                }]
            } else {
                Vec::new()
            };
            let section_node = node(&format!("sect_{section}"));
            generator.iods.push(super::IodInfo {
                name: format!("{section} IOD"),
                section: section.to_owned(),
                section_node,
                table: section_node,
                table_label: format!("{section}-1"),
                rows,
                functional_groups: None,
            });
        }
        generator.functional_group_nodes = ["table_A.1-2", "table_A.4-2", "table_A.9-2"]
            .iter()
            .map(|id| node(id))
            .collect();
        generator.read_functional_groups();

        let tables: Vec<Option<&str>> = generator
            .iods
            .iter()
            .map(|iod| iod.functional_groups.as_deref())
            .collect();
        assert_eq!(
            tables,
            [
                Some("table_A.1-2"),
                Some("table_A.1-2"),
                None,
                Some("table_A.4-2")
            ]
        );
        assert!(!generator.functional_groups.contains_key("table_A.9-2"));
        let findings: Vec<(Kind, &str)> = generator
            .findings
            .iter()
            .map(|f| (f.kind, f.place.as_str()))
            .collect();
        assert_eq!(
            findings,
            [
                (Kind::FunctionalGroupsWithoutIod, "Table A.9-2"),
                (Kind::FunctionalGroupsMissing, "Table A.3-1"),
                (Kind::FunctionalGroupsWithoutModule, "Table A.4-1"),
            ]
        );
    }

    /// A cell that spans rows fills its column in each of them.
    #[test]
    fn expands_row_spans() {
        let xml = r#"<table><tbody>
            <tr><td rowspan="2">A</td><td>1</td></tr>
            <tr><td>2</td></tr>
            <tr><td colspan="2">B</td></tr>
        </tbody></table>"#;
        let doc = Document::parse(xml).expect("XML");
        let table = doc.root_element();
        let text =
            |cell: Option<Node<'_, '_>>| cell.and_then(|c| c.text()).unwrap_or("-").to_owned();
        let rows: Vec<Vec<String>> = grid(table, 2)
            .into_iter()
            .map(|row| row.into_iter().map(text).collect())
            .collect();
        assert_eq!(rows, [["A", "1"], ["A", "2"], ["B", "B"]]);
    }

    /// The condition of a description: from its first sentence that states one, with the
    /// paragraphs that complete it, whatever stands between.
    #[test]
    fn extracts_conditions_from_descriptions() {
        let xml = "<td>\
            <para>The thing. Required if A is present.</para>\
            <para>See the Note.</para>\
            <para>Required if B is present. May be present otherwise.</para>\
            <note><para>Required if C, in a note.</para></note>\
        </td>";
        let doc = Document::parse(xml).expect("XML");
        let generator = Generator::new(&doc);
        assert_eq!(
            generator.condition(doc.root_element()).as_deref(),
            Some("Required if A is present. Required if B is present. May be present otherwise.")
        );
        let none = Document::parse("<td><para>Mutually exclusive in words of no form.</para></td>")
            .expect("XML");
        assert_eq!(generator.condition(none.root_element()), None);
    }

    /// A condition worded otherwise than "Required …" or "Shall … be present …" is read from the
    /// sentence of its form (PS3.3 Tables C.8-50, C.10-5, C.10-11, C.29.3-1, F.3-3).
    #[test]
    fn extracts_conditions_worded_otherwise() {
        let cases = [
            (
                "<td><para>Sequence that describes a text annotation.</para>\
                 <para>One or more Items shall be included in this Sequence.</para>\
                 <para>Either one or both of A (0070,0008) or B (0070,0009) are required.</para>\
                 </td>",
                "Either one or both of A (0070,0008) or B (0070,0009) are required.",
            ),
            (
                "<td><para>Text Observation Value (annotation).</para>\
                 <para>Mutually exclusive with B (0040,A043).</para></td>",
                "Mutually exclusive with B (0040,A043).",
            ),
            (
                "<td><para>3D inter-component Matching Point. May be present if A (0066,0001) is \
                 present in the Instance referenced.</para><para>See Section C.29.3.1.1.1</para>\
                 </td>",
                "May be present if A (0066,0001) is present in the Instance referenced.",
            ),
            (
                "<td><para>Table Top Pitch Angle, i.e., the rotation (degrees). If required by \
                 treatment delivery device, shall be present for first Item of C (300A,0111). \
                 See Section C.8.8.14.12.</para></td>",
                "If required by treatment delivery device, shall be present for first Item of C \
                 (300A,0111). See Section C.8.8.14.12.",
            ),
            (
                "<td><para>A File ID.</para><note><para>A note.</para></note>\
                 <para>All referenced Files shall be within the File-set. When the Directory \
                 Record does not reference any SOP Instance this Attribute shall not be \
                 present.</para></td>",
                "When the Directory Record does not reference any SOP Instance this Attribute \
                 shall not be present.",
            ),
        ];
        for (xml, expected) in cases {
            let doc = Document::parse(xml).expect("XML");
            let generator = Generator::new(&doc);
            assert_eq!(
                generator.condition(doc.root_element()).as_deref(),
                Some(expected),
                "{xml}"
            );
        }
    }

    /// A form worded otherwise is read only where its sentence holds the form's words, only for
    /// an attribute, and never in place of a condition of [`CONDITION_STARTS`].
    #[test]
    fn conditions_worded_otherwise_need_their_words_and_yield_to_the_usual_ones() {
        for paragraph in [
            "When viewing the table along the X-axis, the direction.",
            "If required by the device, the angle.",
            "Either one or both of A or B may be sent.",
            "The Value. When the plan is X shall be the Y.",
            "When X is Y, Z (0008,0016) shall be present.",
        ] {
            assert_eq!(find_other_condition_start(paragraph), None, "{paragraph}");
        }
        assert_eq!(
            find_other_condition_start("The rest. When X is Y this Attribute shall be present."),
            Some(10)
        );

        let xml = "<td><para>Mutually exclusive with B (0040,A043).</para>\
                   <para>Required if C (0040,A040) is CODE.</para></td>";
        let doc = Document::parse(xml).expect("XML");
        let generator = Generator::new(&doc);
        assert_eq!(
            generator.condition(doc.root_element()).as_deref(),
            Some("Required if C (0040,A040) is CODE.")
        );
        // An inclusion's condition does not start so.
        let xml = "<td><para>Mutually exclusive with B (0040,A043).</para></td>";
        let doc = Document::parse(xml).expect("XML");
        let generator = Generator::new(&doc);
        assert_eq!(
            generator.condition_from(doc.root_element(), INCLUDE_CONDITION_STARTS),
            None
        );
    }

    /// An unfinished condition goes on into the list or paragraph after it (Tables C.7-11a,
    /// C.34.14-1, C.36.2.2.4-1, C.8-9); a colon before Defined Terms ends it (Table C.23.3-1).
    #[test]
    fn completes_conditions_from_the_lists_and_paragraphs_after_them() {
        let cases = [
            (
                "<td><para>A URL.</para>\
                 <para>Required if the Transfer Syntax UID is:</para>\
                 <itemizedlist><listitem><para>1.2.3 (One)</para></listitem>\
                 <listitem><para>1.2.4 (Two)</para></listitem></itemizedlist>\
                 <note><para>The VR changed.</para></note></td>",
                "Required if the Transfer Syntax UID is: 1.2.3 (One); 1.2.4 (Two).",
            ),
            (
                "<td><para>Positions.</para><para>Required if</para>\
                 <itemizedlist><listitem><para>A is not 1, and</para></listitem>\
                 <listitem><para>B is not 2.</para></listitem></itemizedlist>\
                 <para>May be present otherwise.</para>\
                 <para>One or more Items shall be included in this Sequence.</para></td>",
                "Required if A is not 1, and B is not 2. May be present otherwise.",
            ),
            (
                "<td><para>Time. Required if Value 3 is:</para><para>WHOLE BODY or</para>\
                 <para>STATIC.</para><para>See the Note.</para></td>",
                "Required if Value 3 is: WHOLE BODY or STATIC.",
            ),
            (
                "<td><para>Type. Required if X is Y:</para>\
                 <variablelist><title>Defined Terms:</title><varlistentry><term>MIP</term>\
                 <listitem><para/></listitem></varlistentry></variablelist></td>",
                "Required if X is Y.",
            ),
            (
                "<td><para>Required if X is PDR. See the Note</para>\
                 <para>Unrelated text.</para><para>More text.</para></td>",
                "Required if X is PDR. See the Note",
            ),
        ];
        for (xml, expected) in cases {
            let doc = Document::parse(xml).expect("XML");
            let generator = Generator::new(&doc);
            assert_eq!(
                generator.condition(doc.root_element()).as_deref(),
                Some(expected),
                "{xml}"
            );
        }
    }

    /// Rows below an inclusion go in the items of the sequence the included macro ends with:
    /// the macro is inlined (Tables C.18.4-1, C.18.3-1).
    #[test]
    fn inlines_a_macro_whose_sequence_rows_extend() {
        let doc = Document::parse("<book/>").expect("XML");
        let mut generator = Generator::new(&doc);
        generator.tables.insert(
            "table_M".to_owned(),
            Table {
                label: "M".to_owned(),
                caption: "M Macro Attributes".to_owned(),
                section: "1".to_owned(),
                items: vec![attribute(1, vec![include("table_10-11")])],
            },
        );
        let row = |depth: usize, item: Item| (depth, Some(item), String::new());
        let rows = vec![
            row(0, include("table_M")),
            row(1, attribute(2, Vec::new())),
            row(1, attribute(3, Vec::new())),
            row(2, attribute(4, Vec::new())),
            row(0, attribute(5, Vec::new())),
        ];
        let items = generator.nest(rows, "Table X");
        assert_eq!(
            items,
            vec![
                attribute(
                    1,
                    vec![
                        include("table_10-11"),
                        attribute(2, Vec::new()),
                        attribute(3, vec![attribute(4, Vec::new())]),
                    ]
                ),
                attribute(5, Vec::new()),
            ]
        );
        assert!(generator.findings.is_empty(), "{:?}", generator.findings);
    }

    /// The titles of value lists, in their variants (PS3.5 §6.3); other titles are none.
    #[test]
    fn reads_the_titles_of_value_lists() {
        let title = |defined, position, rest| ListTitle {
            defined,
            position,
            rest,
        };
        let cases = [
            ("Enumerated Values:", Some(title(false, None, ""))),
            ("Enumerated values:", Some(title(false, None, ""))),
            ("Enumerated Values", Some(title(false, None, ""))),
            ("Defined Terms:", Some(title(true, None, ""))),
            ("Retired Defined Terms:", Some(title(true, None, ""))),
            (
                "Value 2 Enumerated Values:",
                Some(title(false, Some(2), "")),
            ),
            (
                "Enumerated Values for Value 1:",
                Some(title(false, None, "for Value 1")),
            ),
            (
                "Enumerated Values if Bits Stored = 8:",
                Some(title(false, None, "if Bits Stored = 8")),
            ),
            ("Bit Map Values for Value 4:", None),
            ("Defined Terminology", None),
            ("When facing the front of the imaging equipment:", None),
        ];
        for (text, expected) in cases {
            assert_eq!(parse_list_title(text), expected, "{text}");
        }
    }

    /// What a title says a list is for: every value, Value n, or none of this attribute's
    /// unconditionally.
    #[test]
    fn tells_what_a_list_is_for() {
        let scope = |text: &str| {
            let title = parse_list_title(text).expect("a value list");
            list_scope(&title, "(0008,0008)")
        };
        assert_eq!(scope("Defined Terms:"), Ok(None));
        assert_eq!(scope("Value 1 Enumerated Values:"), Ok(Some(1)));
        assert_eq!(scope("Enumerated Values for Value 2:"), Ok(Some(2)));
        assert_eq!(
            scope("Defined Terms for Image Type (0008,0008) Value 3:"),
            Ok(Some(3))
        );
        assert_eq!(scope("Defined Terms for Image Type (0008,0008):"), Ok(None));
        for conditional in [
            "Enumerated Values if Segmentation Type (0062,0001) is BINARY:",
            "Enumerated Values when Bits Allocated (0028,0100) is 8:",
            "Enumerated Values when Dose Type (3004,0004) = ERROR:",
            "Enumerated Values for Samples per Pixel (0028,0002) when Photometric \
             Interpretation (0028,0004) is MONOCHROME2:",
            "Defined Terms for CT:",
            "Defined Terms for Value 4 for Multi-energy CT Images:",
            "Enumerated Values for Bit 0 (lsb):",
        ] {
            assert_eq!(
                scope(conditional),
                Err(Kind::ValuesConditional),
                "{conditional}"
            );
        }
        assert_eq!(
            scope("Enumerated Values for Temporal Range Type (0040,A130):"),
            Err(Kind::ValuesOtherAttribute)
        );
    }

    #[test]
    fn finds_tags_and_names_in_titles() {
        let tags: Vec<String> = find_tags("A (0028,0004) and B (0028, 2000), C (60xx,0040)")
            .into_iter()
            .map(|(_, _, tag)| tag)
            .collect();
        assert_eq!(tags, ["(0028,0004)", "(0028,2000)", "(60xx,0040)"]);
        assert!(find_tags("Bit 0 (lsb)").is_empty());
        assert_eq!(section_names("Image Type"), ["Image Type"]);
        assert_eq!(
            section_names("Bits Allocated, Bits Stored, and High Bit"),
            ["Bits Allocated", "Bits Stored", "High Bit"]
        );
        assert_eq!(
            section_names("Physical Units X Direction and Physical Units Y Direction"),
            ["Physical Units X Direction", "Physical Units Y Direction"]
        );
    }

    /// The paragraph before a list may say which value it is for, or make it conditional.
    #[test]
    fn reads_the_lead_paragraphs_of_lists() {
        assert_eq!(
            lead_position("Value 1 shall identify the Pixel Data Characteristics"),
            Some(1)
        );
        assert_eq!(
            lead_position("… is Type 1 and uses one of the following Defined Terms for Value 3:"),
            Some(3)
        );
        assert_eq!(
            lead_position("Values 3 and 4 are required to be present."),
            None
        );
        assert_eq!(
            lead_position("Required if Value 3 of Image Type is X."),
            None
        );
        assert!(is_conditional_lead(
            "When View Code Sequence (0054,0220) indicates a short axis view, then the \
             Enumerated Values are:"
        ));
        assert!(!is_conditional_lead(
            "When present, the Value shall be one of."
        ));
    }

    /// Entries that are patterns or placeholders are not values; for a numeric VR an entry must
    /// be a number, decimal or `nnnnH`.
    #[test]
    fn tells_plain_terms_from_patterns() {
        for plain in [
            "ORIGINAL",
            "FETAL HEART",
            "MONOCHROME2",
            "ACTIVE 2D/BMODE IMAGE AREA",
        ] {
            assert!(is_plain_term(plain, TermForm::Code), "{plain}");
        }
        for pattern in [
            "CS000-CS999",
            "ROW\\R1,R2,R3, etc.",
            "BIN_i",
            "CUSTOM\\i",
            "",
        ] {
            assert!(!is_plain_term(pattern, TermForm::Code), "{pattern}");
        }
        assert!(is_plain_term("application/pdf", TermForm::Text));
        assert!(is_plain_term("1.2.840.10008.5.1.4.1.1.7.2", TermForm::Text));
        assert!(!is_plain_term("COL\\C1,C2,C3, etc.", TermForm::Text));
        assert_eq!(parse_integer_term("+1"), Some(1));
        assert_eq!(parse_integer_term("-1"), Some(-1));
        assert_eq!(parse_integer_term("0010H"), Some(16));
        assert_eq!(parse_integer_term("16"), Some(16));
        assert_eq!(parse_integer_term("H"), None);
        assert_eq!(parse_integer_term("1.0"), None);
        assert_eq!(parse_real_term("1.0"), Some(1.0));
        assert_eq!(parse_real_term("0001H"), Some(1.0));
        assert_eq!(parse_real_term("one"), None);
        assert!(is_plain_term("270", TermForm::Real));
        assert!(!is_plain_term("MONOCHROME2", TermForm::Integer));
    }

    /// Lists of one kind for the same values are one list, Retired Defined Terms after the
    /// Defined Terms.
    #[test]
    fn merges_the_lists_of_one_kind_for_the_same_values() {
        let list = |defined, position, terms: &[&str]| ValueList {
            defined,
            position,
            terms: terms.iter().map(|t| (*t).to_owned()).collect(),
        };
        let merged = merge_lists(vec![
            list(true, None, &["CT", "MR"]),
            list(false, Some(1), &["ORIGINAL"]),
            list(true, None, &["DS", "MR"]),
            list(false, Some(2), &["PRIMARY", "PRIMARY"]),
        ]);
        assert_eq!(
            merged,
            [
                list(true, None, &["CT", "MR", "DS"]),
                list(false, Some(1), &["ORIGINAL"]),
                list(false, Some(2), &["PRIMARY"]),
            ]
        );
    }

    /// The value lists of a row: those of its description, nested ones included with the value
    /// their lead paragraph names, and those of the section it refers to that are the
    /// attribute's; the others are findings.
    #[test]
    fn extracts_the_value_lists_of_a_row() {
        let xml = r#"<book xmlns:xml="http://www.w3.org/XML/1998/namespace">
            <section label="C.1.1" xml:id="sect_C.1.1"><title>Image Type</title>
                <variablelist><title>Defined Terms for Value 3:</title>
                    <varlistentry><term>AXIAL</term><listitem><para/></listitem></varlistentry>
                    <varlistentry><term>LOCALIZER</term><listitem><para/></listitem></varlistentry>
                </variablelist>
                <variablelist><title>Enumerated Values for Photometric Interpretation (0028,0004):</title>
                    <varlistentry><term>RGB</term><listitem><para/></listitem></varlistentry>
                </variablelist>
                <variablelist><title>Enumerated Values when Bits Allocated (0028,0100) is 8:</title>
                    <varlistentry><term>8</term><listitem><para/></listitem></varlistentry>
                </variablelist>
                <section label="C.1.1.1" xml:id="sect_C.1.1.1"><title>Sub</title>
                    <variablelist><title>Enumerated Values:</title>
                        <varlistentry><term>NOT_THIS</term><listitem><para/></listitem></varlistentry>
                    </variablelist>
                </section>
            </section>
            <td><para>Image identification. See <xref linkend="sect_C.1.1"/>.</para>
                <itemizedlist>
                    <listitem><para>Value 1 shall identify the data.</para>
                        <variablelist><title>Enumerated Values:</title>
                            <varlistentry><term>ORIGINAL</term><listitem><para/></listitem></varlistentry>
                            <varlistentry><term>DERIVED</term><listitem><para/></listitem></varlistentry>
                        </variablelist>
                    </listitem>
                </itemizedlist>
                <variablelist><title>Enumerated Values if Modality (0008,0060) is CT:</title>
                    <varlistentry><term>X</term><listitem><para/></listitem></varlistentry>
                </variablelist>
            </td>
        </book>"#;
        let doc = Document::parse(xml).expect("XML");
        let mut generator = Generator::new(&doc);
        generator
            .vrs
            .insert((0x0008_0008, u32::MAX), vec!["CS".to_owned()]);
        let cell = doc
            .descendants()
            .find(|n| n.has_tag_name("td"))
            .expect("a cell");
        let lists = generator.value_lists(cell, 0x0008_0008, u32::MAX, "Image Type", "Table X");
        let list = |defined, position, terms: &[&str]| ValueList {
            defined,
            position,
            terms: terms.iter().map(|t| (*t).to_owned()).collect(),
        };
        assert_eq!(
            lists,
            [
                list(false, Some(1), &["ORIGINAL", "DERIVED"]),
                list(true, Some(3), &["AXIAL", "LOCALIZER"]),
            ]
        );
        let kinds: Vec<(Kind, &str)> = generator
            .findings
            .iter()
            .map(|f| (f.kind, f.place.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (Kind::ValuesConditional, "Table X"),
                (Kind::ValuesConditional, "Section C.1.1"),
            ]
        );

        // An attribute of a VR without values to compare: its lists are left out.
        let mut generator = Generator::new(&doc);
        generator
            .vrs
            .insert((0x0008_0008, u32::MAX), vec!["SQ".to_owned()]);
        let lists = generator.value_lists(cell, 0x0008_0008, u32::MAX, "Image Type", "Table X");
        assert!(lists.is_empty());
        assert!(
            generator
                .findings
                .iter()
                .any(|f| f.kind == Kind::ValuesNotComparable)
        );
    }

    /// The rows of [`ANY_ROWS`] are read with their type (type 3 without a Type cell) and their
    /// text; a subheading is skipped; another row of the same shape stays a finding.
    #[test]
    fn reads_the_rows_that_name_no_single_attribute() {
        let rows = r#"
            <tr><td colspan="4">BASIC CODED ENTRY ATTRIBUTES</td></tr>
            <tr><td>Range Matching Sequence</td><td>(0008,0410)</td><td>3</td><td>Ranges.</td></tr>
            <tr><td colspan="2">&gt;Any DA, DT, or TM Attributes</td><td>2</td>
                <td><para>Key Attribute Values for matching.</para>
                <para>Multiple Attributes may be present.</para></td></tr>
            <tr><td colspan="4">Optionally, all other Attributes at RT Control Point level that are
                part of the RT Radiation SOP Instance referenced in Referenced RT Instance Sequence
                (300A,0631). See Section C.36.23.1.1.</td></tr>
            <tr><td colspan="2">Any Attributes of the Patient Module</td><td>3</td>
                <td/></tr>"#;
        let xml = format!(
            r#"<book xmlns:xml="http://www.w3.org/XML/1998/namespace">
                <section label="C.9" xml:id="sect_C.9"><title>N Module</title>{}</section>
            </book>"#,
            attribute_table("table_C.9-1", "C.9-1", rows)
        );
        let doc = Document::parse(&xml).expect("XML");
        let mut generator = Generator::new(&doc);
        generator.read_table("table_C.9-1");
        let mut sequence = attribute(0x0008_0410, Vec::new());
        if let Item::Attribute { kind, items, .. } = &mut sequence {
            *kind = "Three";
            items.push(Item::Any {
                kind: "Two",
                of: AnyItem::Vr(&["Da", "Dt", "Tm"]),
                description: "Any DA, DT, or TM Attributes\nKey Attribute Values for matching. \
                              Multiple Attributes may be present."
                    .to_owned(),
            });
        }
        let expected = vec![
            sequence,
            Item::Any {
                kind: "Three",
                of: AnyItem::ReferencedInstance(0x300A_0631),
                description: "Optionally, all other Attributes at RT Control Point level that \
                              are part of the RT Radiation SOP Instance referenced in Referenced \
                              RT Instance Sequence (300A,0631). See Section C.36.23.1.1."
                    .to_owned(),
            },
        ];
        assert_eq!(generator.tables["table_C.9-1"].items, expected);
        let kinds: Vec<Kind> = generator.findings.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [Kind::RowShape]);
    }

    /// A selection's cases come from the subsections of the section its description refers to:
    /// each value with the attribute table of its subsection; a subsection with neither gives no
    /// case, one with only one of them is a finding.
    #[test]
    fn reads_the_cases_of_a_selection() {
        let keys = |id: &str, label: &str| {
            attribute_table(
                id,
                label,
                "<tr><td>Patient's Name</td><td>(0010,0010)</td><td>2</td><td>N.</td></tr>",
            )
        };
        let xml = format!(
            r#"<book xmlns:xml="http://www.w3.org/XML/1998/namespace">
                {}
                <section label="F.5" xml:id="sect_F.5"><title>Records</title>
                    <section label="F.5.1" xml:id="sect_F.5.1"><title>Patient</title>
                        <para>It is identified by a Directory Record Type (0004,1430) of Value
                        "PATIENT". The table lists the Keys.</para>{}</section>
                    <section label="F.5.5" xml:id="sect_F.5.5"><title>Retired</title>
                        <para>Retired.</para></section>
                    <section label="F.5.6" xml:id="sect_F.5.6"><title>Odd</title>
                        <para>Of Value nothing.</para>{}</section>
                    <section label="F.5.7" xml:id="sect_F.5.7"><title>Study</title>
                        <para>A Directory Record Type (0004,1430) of Value "STUDY".</para>{}
                    </section>
                </section>
            </book>"#,
            attribute_table(
                "table_F.3-3",
                "F.3-3",
                r#"<tr><td colspan="3">Include Record Selection Keys</td>
                    <td>Keys defined in <xref linkend="sect_F.5"/>.</td></tr>"#
            ),
            keys("table_F.5-1", "F.5-1"),
            keys("table_F.5-6", "F.5-6"),
            keys("table_F.5-7", "F.5-7"),
        );
        let doc = Document::parse(&xml).expect("XML");
        let mut generator = Generator::new(&doc);
        generator.read_table("table_F.3-3");
        let expected = vec![Item::Select {
            by: 0x0004_1430,
            cases: vec![
                ("PATIENT".to_owned(), "table_F.5-1".to_owned()),
                ("STUDY".to_owned(), "table_F.5-7".to_owned()),
            ],
        }];
        assert_eq!(generator.tables["table_F.3-3"].items, expected);
        let findings: Vec<(Kind, &str)> = generator
            .findings
            .iter()
            .map(|f| (f.kind, f.place.as_str()))
            .collect();
        assert_eq!(findings, [(Kind::SelectionCaseUnread, "Section F.5.6")]);
        assert_eq!(
            includes(&expected),
            ["table_F.5-1".to_owned(), "table_F.5-7".to_owned()]
        );
    }

    /// A row worded otherwise than the rows of any attribute and the selections the generator
    /// knows is an inclusion that references no table, left out.
    #[test]
    fn falls_back_on_rows_worded_otherwise() {
        let rows = r#"
            <tr><td colspan="4">Include any Private Attributes that contain Raw Data. See
                Section C.19.1.1.</td></tr>
            <tr><td colspan="3">Include Record Selection Key</td>
                <td>Keys defined in <xref linkend="sect_F.5"/>.</td></tr>"#;
        let xml = format!(
            r#"<book xmlns:xml="http://www.w3.org/XML/1998/namespace">
                <section label="C.9" xml:id="sect_C.9"><title>N Module</title>{}</section>
                <section label="F.5" xml:id="sect_F.5"><title>Records</title></section>
            </book>"#,
            attribute_table("table_C.9-1", "C.9-1", rows)
        );
        let doc = Document::parse(&xml).expect("XML");
        let mut generator = Generator::new(&doc);
        generator.read_table("table_C.9-1");
        assert!(generator.tables["table_C.9-1"].items.is_empty());
        let kinds: Vec<Kind> = generator.findings.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            [Kind::IncludeWithoutTable, Kind::IncludeWithoutTable]
        );
    }

    #[test]
    fn reads_the_value_that_selects_a_case() {
        assert_eq!(
            selected_by(
                "It is identified by a Directory Record Type (0004,1430) of Value \"RT DOSE\". \
                 Table F.5-19 lists the Keys."
            ),
            Some((0x0004_1430, "RT DOSE".to_owned()))
        );
        assert_eq!(selected_by("Of Value \"X\"."), None);
        assert_eq!(selected_by("(0004,1430) of Value \"\"."), None);
        assert_eq!(selected_by("(60xx,0010) of Value \"X\"."), None);
        assert_eq!(selected_by("(0004,1430) of Value \"X"), None);
    }

    /// The rows of any attribute of the key tables of PS3.3 §F.5 are told by their form, and
    /// nothing else of a similar wording is.
    #[test]
    fn tells_the_rows_of_any_attribute_of_the_key_tables() {
        assert_eq!(
            any_row("Any other Attribute of the Patient IE Modules"),
            Some(AnyRow::IeModules)
        );
        assert_eq!(
            any_row("Any Attribute of the SR Document IE Modules"),
            Some(AnyRow::IeModules)
        );
        assert_eq!(
            super::ie_modules("Any other Attribute of the Waveform Presentation State IE Modules"),
            Some("Waveform Presentation State")
        );
        assert_eq!(
            any_row(
                "Any other Attribute of the Section C.24.2 except Encapsulated Document (0042,0011)"
            ),
            Some(AnyRow::Module)
        );
        assert_eq!(
            super::module_except(
                "Any other Attribute of the Section C.24.2 except Encapsulated Document (0042,0011)"
            ),
            Some(("C.24.2", "Encapsulated Document (0042,0011)"))
        );
        for other in [
            "Any other Attribute of the Patient IE Module",
            "Any other Attribute of the IE Modules",
            "Any other Attribute of the Patient, Study IE Modules",
            "Any other Attribute of the Section C.24.2 IE Modules",
            "Any other Attribute of the Section C.24.2",
            "Any other Attribute of the Section C.24.2 except Encapsulated Document",
            "Any Attribute",
        ] {
            assert_eq!(any_row(other), None, "{other}");
        }
    }

    /// Each wording of [`super::OVERRIDES`] is read with the modules it names; other words, and
    /// other things after the modules, are not.
    #[test]
    fn reads_the_wordings_of_type_overrides() {
        for (sentence, sections, clause) in [
            (
                "This type definition shall override the definition in the Section C.7.3.1.",
                &["C.7.3.1"][..],
                "This type definition shall override the definition in the Section C.7.3.1",
            ),
            (
                "Shall be present if Number of Frames is greater than 1, overriding (specializing) \
                 the Type 1 requirement on this Attribute in the Section C.7.6.6.",
                &["C.7.6.6"],
                "overriding (specializing) the Type 1 requirement on this Attribute in the Section \
                 C.7.6.6",
            ),
            (
                "The requirement in this Module is Type 1C, which overrides the Type 3 in the \
                 Section C.7.6.11 and Section C.7.6.15.",
                &["C.7.6.11", "C.7.6.15"],
                "The requirement in this Module is Type 1C, which overrides the Type 3 in the \
                 Section C.7.6.11 and Section C.7.6.15",
            ),
            (
                "The requirement in this Module is conditional and overrides the optional \
                 requirements of the Section C.7.6.10.",
                &["C.7.6.10"],
                "The requirement in this Module is conditional and overrides the optional \
                 requirements of the Section C.7.6.10",
            ),
            (
                "The requirements in this Module are Type 1C and a specified Enumerated Value, \
                 which override the requirements of the Section C.7.6.10.",
                &["C.7.6.10"],
                "The requirements in this Module are Type 1C and a specified Enumerated Value, \
                 which override the requirements of the Section C.7.6.10",
            ),
        ] {
            let found = read_override(sentence).expect(sentence);
            assert_eq!(found.sections, sections);
            assert_eq!(found.text, sentence);
            assert_eq!(found.clause, clause);
        }
        for sentence in [
            "The requirement in this Module is for Enumerated Values, which overrides the \
             requirements of the Section C.7.6.10.",
            "This Value shall override the Value specified in the Section C.7.6.10.",
            "This type definition shall override the definition in the Section C.7.3.1 for CT.",
            "Not so this type definition shall override the definition in the Section C.7.3.1.",
        ] {
            assert_eq!(read_override(sentence), None, "{sentence}");
            assert!(states_override(sentence), "{sentence}");
        }
        let two = "Name of operator who authorized override. See Section C.8.8.21.1.";
        assert!(!sentences(two).any(states_override));
        for sentence in [
            "This supersedes the Type 1 of this Attribute.",
            "This definition overrides the one in the General Series Module.",
            "This Type takes precedence over the Section C.7.3.1.",
        ] {
            assert!(states_override(sentence), "{sentence}");
        }
        assert!(overrides_all(
            "Including this Module in an IOD overwrites the Type designation of the Section C.7.3.1."
        ));
        assert!(!overrides_all("This value overrides the size."));
    }

    /// A row's type override is kept with it and taken out of its condition; the module has it by
    /// the attribute's place. One in a macro, or of a section that is no module, is a finding, as
    /// is a sentence of other words.
    #[test]
    fn gives_each_module_its_type_overrides() {
        let rows = |section: &str| {
            format!(
                r#"<tr><td>Mask Subtraction Sequence</td><td>(0028,6100)</td><td>1</td>
                    <td><para>Masks.</para></td></tr>
                <tr><td>&gt;Frame Increment Pointer</td><td>(0028,0009)</td><td>1C</td>
                    <td><para>A pointer. Shall be present if Number of Frames is greater than 1,
                    overriding (specializing) the Type 1 requirement on this Attribute in the
                    <xref linkend="{section}"/>.</para></td></tr>
                <tr><td>&gt;Mask Operation</td><td>(0028,6101)</td><td>1</td>
                    <td><para>This list overrides the one of <xref linkend="{section}"/>.</para>
                    </td></tr>"#
            )
        };
        let xml = format!(
            r#"<book xmlns:xml="http://www.w3.org/XML/1998/namespace">
                <section label="C.8" xml:id="sect_C.8"><title>M Module</title>{}</section>
                <section label="C.9" xml:id="sect_C.9"><title>N Module</title>{}
                    <note><para>It overwrites the Type designation of the M Module.</para></note>
                </section>
                <section label="C.10" xml:id="sect_C.10"><title>No Module of an IOD</title></section>
            </book>"#,
            attribute_table("table_C.8-1", "C.8-1", &rows("sect_C.9")),
            attribute_table("table_C.9-1", "C.9-1", &rows("sect_C.10"))
        );
        let doc = Document::parse(&xml).expect("XML");
        let mut generator = Generator::new(&doc);
        generator.add_module("sect_C.8");
        generator.add_module("sect_C.9");
        generator.check_overrides();

        let items = &generator.tables["table_C.8-1"].items;
        let [Item::Attribute { items: nested, .. }] = items.as_slice() else {
            panic!("one sequence: {items:?}");
        };
        let Some(Item::Attribute { condition, .. }) = nested.first() else {
            panic!("its rows: {nested:?}");
        };
        assert_eq!(
            condition.as_deref(),
            Some("Shall be present if Number of Frames is greater than 1.")
        );
        // The clause of an override that is left out stays in the condition.
        let rejected = format!("{:?}", generator.tables["table_C.9-1"].items);
        assert!(
            rejected.contains("greater than 1, overriding (specializing) the Type 1 requirement"),
            "{rejected}"
        );
        let mut placed = Vec::new();
        Generator::placed_overrides(items, &[], &mut placed);
        let [(path, found)] = placed.as_slice() else {
            panic!("one override: {placed:?}");
        };
        assert_eq!(
            path.as_slice(),
            [(0x0028_6100, u32::MAX), (0x0028_0009, u32::MAX)]
        );
        assert_eq!(found.sections, ["C.9"]);

        let found: Vec<(Kind, &str)> = generator
            .findings
            .iter()
            .map(|f| (f.kind, f.place.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (Kind::OverrideUnread, "Table C.8-1"),
                // Of other words, and of the whole module.
                (Kind::OverrideUnread, "Table C.9-1"),
                (Kind::OverrideUnread, "Section C.9"),
                // Of a section that is no module of an IOD.
                (Kind::OverrideUnread, "Table C.9-1"),
            ]
        );
    }
}
