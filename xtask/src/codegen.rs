//! `cargo xtask codegen [--check]` — generate Rust tables from the vendored DICOM standard.
//!
//! Input: the single edition directory under `standard/` (e.g. `standard/2026e/part06.xml`), each
//! of whose parts must have a subtitle naming it and the edition (see [`crate::standard`]).
//! Output, under `crates/dcmkit/src/dictionary/generated/`:
//! - `data_elements.rs` / `tags.rs` — PS3.6 Tables 6-1 (data elements), 7-1 (File Meta
//!   Information elements), 8-1 (directory structuring elements) and 9-1 (Dynamic RTP Payload
//!   elements), PS3.7 Tables E.1-1 (command fields) and E.2-1 (retired command fields) from
//!   `part07.xml`, and one `Tag` constant per keyword.
//! - `uid_registry.rs` / `uids.rs` — PS3.6 Table A-1 (UID values), and one `&str` constant per
//!   keyword.
//!
//! Also `crates/dcmkit/src/object/generated/charset_tables.rs` from the Unicode mapping files under
//! `standard/unicode-mappings/` (see [`crate::charsets`]), `multibyte_tables.rs` beside it from
//! those and the WHATWG index under `standard/whatwg-encoding/` (see [`crate::multibyte`]), and
//! `gb18030_tables.rs` from the WHATWG indexes (see [`crate::gb18030`]).
//!
//! And `crates/dcmkit/src/iod/generated/iod_tables.rs`, with `UNPARSED.md` beside it, from PS3.3
//! and PS3.4 (`part03.xml`, `part04.xml`; see [`crate::iod`]).
//!
//! And `crates/dcmkit/src/iod/generated/query_tables.rs`, the keys of the Query/Retrieve
//! Information Models, from PS3.4 Tables C.6-1 to C.6-5 (`part04.xml`; see [`crate::query_keys`]).
//!
//! And `crates/dcmkit/src/deid/generated/profile_tables.rs`, `content_rules.rs` and
//! `safe_private.rs`, with `UNPARSED.md` beside them, from PS3.15 Tables E.1-1, E.3.4-1 and
//! E.3.10-1 (`part15.xml`; see [`crate::deid`]).
//!
//! And `crates/dcmkit/src/dictionary/generated/value_types.rs`, the Value Types of SR Content
//! Items, from PS3.3 Table C.17.3-7 (`part03.xml`; see [`crate::value_type`]).
//!
//! And `crates/dcmkit/src/object/generated/record_types.rs`, the Directory Record Types of a
//! DICOMDIR, from PS3.3 Table F.4-1 (`part03.xml`; see [`crate::record_type`]).
//!
//! And `crates/dcmkit/src/dictionary/generated/context_groups.rs`, with `UNPARSED.md` beside it,
//! from the context groups of PS3.16 the library uses (`part16.xml`; see [`crate::cid`]).
//!
//! And `crates/dcmkit/src/dictionary/generated/pixel_data_tables.rs`, the Photometric Interpretations
//! each compressed transfer syntax allows, from the tables of PS3.5 §8.2 (`part05.xml`; see
//! [`crate::pixel_data`]).
//!
//! With `--check`, the files are regenerated in memory and compared to the checked-in ones; a
//! difference is an error (CI proves the tables are current).

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use roxmltree::{Document, Node};

use crate::pixel_data::TransferSyntax;
use crate::standard::diff::Record;

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// The DocBook tables to extract, in order. All share the column layout
/// `Tag | Name | Keyword | VR | VM | [note]`.
const ELEMENT_TABLES: &[&str] = &["table_6-1", "table_7-1", "table_8-1", "table_9-1"];
/// The tables of PS3.7 Annex E, which list the command elements (group 0000), and whether the
/// elements of the table are retired: that follows from the table alone (Table E.2-1 "Retired
/// Command Fields"). Both begin with the columns of [`COMMAND_HEADER`].
const COMMAND_TABLES: &[(&str, bool)] = &[("table_E.1-1", false), ("table_E.2-1", true)];
/// The first columns of the [`COMMAND_TABLES`]. Table E.1-1 has a sixth, `Description of Field`,
/// where those of PS3.6 have their note: it is prose, not a note that could say `RET`.
const COMMAND_HEADER: [&str; 5] = ["Tag", "Message Field", "Keyword", "VR", "VM"];
/// PS3.6 Annex A, Table A-1: `UID Value | UID Name | UID Keyword | UID Type | Part`.
const UID_TABLE: &str = "table_A-1";

pub(crate) fn run(root: &Path, check: bool) -> ExitCode {
    match generate(root, check) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("codegen: {e}");
            ExitCode::FAILURE
        }
    }
}

fn generate(root: &Path, check: bool) -> Result<(), String> {
    let edition_dir = find_edition_dir(&root.join("standard"))?;
    let edition = edition_dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("edition directory name is not UTF-8")?
        .to_owned();
    crate::standard::check_subtitles(&edition_dir, &edition)?;
    let Part06 {
        mut literal,
        repeating,
        uids,
    } = read_part06(&edition_dir)?;
    literal.extend(read_command_elements(&edition_dir)?.0);
    sort_unique(&mut literal)?;

    let generated = |module: &str| {
        root.join("crates")
            .join("dcmkit")
            .join("src")
            .join(module)
            .join("generated")
    };
    let generated_dir = generated("dictionary");
    let object_dir = generated("object");
    let charset_tables = crate::charsets::render(&root.join("standard").join("unicode-mappings"))?;
    let multibyte_tables = crate::multibyte::render(&root.join("standard"))?;
    let gb18030_tables = crate::gb18030::render(&root.join("standard"))?;
    let iod = crate::iod::render(
        &edition_dir,
        &edition,
        &iod_dictionary(&literal, &repeating, &uids),
    )?;
    let iod_dir = generated("iod");
    let deid = crate::deid::render(
        &edition_dir,
        &edition,
        &deid_dictionary(&literal, &repeating),
    )?;
    let cid = crate::cid::render(&edition_dir, &edition)?;
    let pixel_data = crate::pixel_data::render(&edition_dir, &edition, &transfer_syntaxes(&uids))?;
    let deid_dir = generated("deid");
    let outputs = [
        (
            generated_dir.join("data_elements.rs"),
            render(&edition, &literal, &repeating),
        ),
        (
            generated_dir.join("tags.rs"),
            render_tags(&edition, &literal, &repeating)?,
        ),
        (
            generated_dir.join("uid_registry.rs"),
            render_uid_registry(&edition, &uids)?,
        ),
        (
            generated_dir.join("uids.rs"),
            render_uid_constants(&edition, &uids)?,
        ),
        (object_dir.join("charset_tables.rs"), charset_tables),
        (object_dir.join("multibyte_tables.rs"), multibyte_tables),
        (object_dir.join("gb18030_tables.rs"), gb18030_tables),
        (object_dir.join("record_types.rs"), iod.record_types),
        (iod_dir.join("iod_tables.rs"), iod.tables),
        (iod_dir.join("UNPARSED.md"), iod.report),
        (iod_dir.join("query_tables.rs"), iod.query_tables),
        (generated_dir.join("value_types.rs"), iod.value_types),
        (generated_dir.join("context_groups.rs"), cid.tables),
        (generated_dir.join("UNPARSED.md"), cid.report),
        (
            generated_dir.join("pixel_data_tables.rs"),
            pixel_data.tables,
        ),
        (deid_dir.join("profile_tables.rs"), deid.tables),
        (deid_dir.join("content_rules.rs"), deid.content_rules),
        (deid_dir.join("safe_private.rs"), deid.safe_private),
        (deid_dir.join("UNPARSED.md"), deid.report),
    ];

    for (target, output) in &outputs {
        write_or_check(target, output, check)?;
    }
    println!(
        "codegen {}: {} + {} elements, {} UIDs, edition {edition}; {} single-byte and {} \
         multi-byte character-set tables, and GB18030's; {}; {}; {}; {}",
        if check { "OK" } else { "done" },
        literal.len(),
        repeating.len(),
        uids.len(),
        crate::charsets::TABLE_COUNT,
        crate::multibyte::TABLE_COUNT,
        iod.summary,
        deid.summary,
        cid.summary,
        pixel_data.summary,
    );
    Ok(())
}

/// What `codegen` reads of PS3.6: the data elements of [`ELEMENT_TABLES`] and the UIDs of
/// [`UID_TABLE`].
pub(crate) struct Part06 {
    /// The literal tags, sorted by tag, each once.
    literal: Vec<Element>,
    /// The repeating-group entries (tags with `x` placeholders), sorted by their zeroed tag.
    repeating: Vec<Element>,
    /// The UIDs, sorted by value, each once.
    uids: Vec<Uid>,
}

/// Reads `part06.xml` of `edition_dir`: its element tables and its UID table, checked as
/// `codegen` checks them (a malformed row, a duplicate tag or UID is an error).
pub(crate) fn read_part06(edition_dir: &Path) -> Result<Part06, String> {
    let part06 = edition_dir.join("part06.xml");
    let xml = fs::read_to_string(&part06).map_err(|e| format!("{}: {e}", part06.display()))?;
    let doc = Document::parse(&xml).map_err(|e| format!("{}: {e}", part06.display()))?;

    let mut entries = Vec::new();
    for table_id in ELEMENT_TABLES {
        let table = find_table(&doc, table_id)?;
        for row in table_rows(table) {
            entries.push(parse_element_row(&row, table_id)?);
        }
    }
    // Literal tags form the sorted lookup table; repeating-group patterns (with `x` placeholders)
    // are kept apart because their zeroed forms can collide with literal tags, e.g. (0028,04x0)
    // vs the retired (0028,0400).
    let (mut repeating, mut literal): (Vec<Element>, Vec<Element>) =
        entries.into_iter().partition(|e| e.mask != u32::MAX);
    sort_unique(&mut literal)?;
    repeating.sort_by_key(|e| e.tag);

    let mut uids = Vec::new();
    for row in table_rows(find_table(&doc, UID_TABLE)?) {
        uids.push(parse_uid_row(&row)?);
    }
    uids.sort_by(|a, b| a.value.cmp(&b.value));
    for pair in uids.windows(2) {
        if pair[0].value == pair[1].value {
            return Err(format!("duplicate UID {}", pair[0].value));
        }
    }
    Ok(Part06 {
        literal,
        repeating,
        uids,
    })
}

/// Sorts `literal` by tag. A tag met twice is an error.
fn sort_unique(literal: &mut [Element]) -> Result<(), String> {
    literal.sort_by_key(|e| e.tag);
    for pair in literal.windows(2) {
        if pair[0].tag == pair[1].tag {
            return Err(format!(
                "duplicate tag {} ({:?} / {:?})",
                fmt_tag(pair[0].tag),
                pair[0].keyword,
                pair[1].keyword
            ));
        }
    }
    Ok(())
}

/// What `codegen` reads of PS3.7: the command elements of [`COMMAND_TABLES`], sorted by tag, each
/// once.
#[derive(Debug)]
pub(crate) struct CommandElements(Vec<Element>);

impl CommandElements {
    /// The command elements as `standard diff` compares them, like the data elements of PS3.6
    /// ([`Part06::element_records`]).
    pub(crate) fn records(&self) -> Vec<Record> {
        self.0.iter().map(element_record).collect()
    }
}

/// Reads the command elements from `part07.xml` of `edition_dir`. A table that is missing or of
/// other columns, a row that is no command element, and a duplicate tag are errors.
pub(crate) fn read_command_elements(edition_dir: &Path) -> Result<CommandElements, String> {
    let part07 = edition_dir.join("part07.xml");
    let xml = fs::read_to_string(&part07).map_err(|e| format!("{}: {e}", part07.display()))?;
    command_elements(&xml).map_err(|e| format!("{}: {e}", part07.display()))
}

/// The command elements of `xml`, the text of PS3.7.
fn command_elements(xml: &str) -> Result<CommandElements, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut elements = Vec::new();
    for &(table_id, retired) in COMMAND_TABLES {
        let table = find_table(&doc, table_id)?;
        let header: Vec<String> = table
            .descendants()
            .filter(|n| n.has_tag_name("th"))
            .map(text_of)
            .collect();
        if !header.starts_with(&COMMAND_HEADER.map(str::to_owned)) {
            return Err(format!(
                "{table_id}: has the columns {header:?}, expected {COMMAND_HEADER:?} first; \
                 update codegen"
            ));
        }
        let rows = table_rows(table);
        if rows.is_empty() {
            return Err(format!("{table_id}: has no rows"));
        }
        for row in rows {
            elements.push(parse_command_row(&row, table_id, retired)?);
        }
    }
    sort_unique(&mut elements)?;
    Ok(CommandElements(elements))
}

/// The command element of a row of one of the [`COMMAND_TABLES`]: a literal tag of group 0000
/// with a name, a keyword, one VR and a VM, as PS3.7 gives every one of them.
fn parse_command_row(
    cells: &[String],
    table_id: &'static str,
    retired: bool,
) -> Result<Element, String> {
    // The cells past the VM are no note (see `COMMAND_HEADER`).
    let fields = cells.get(..COMMAND_HEADER.len()).unwrap_or(cells);
    let element = Element {
        retired,
        ..parse_element_row(fields, table_id)?
    };
    if element.mask != u32::MAX
        || element.tag >> 16 != 0
        || element.name.is_empty()
        || element.keyword.is_empty()
        || element.vrs.len() != 1
        || element.vm.is_none()
    {
        return Err(format!("{table_id}: not a command element: {fields:?}"));
    }
    Ok(element)
}

/// `e` as `standard diff` compares it: its table, name, keyword, VR and VM; VR and VM changes are
/// behavior changes (ADR 0004).
fn element_record(e: &Element) -> Record {
    let tag = fmt_pattern(e.tag, e.mask);
    let label = if e.keyword.is_empty() {
        format!("{tag} {}", e.name)
    } else {
        format!("{tag} {}", e.keyword)
    };
    Record::new(tag, label)
        .retired(e.retired)
        .field("table", e.table.trim_start_matches("table_"))
        .field("name", &e.name)
        .field("keyword", &e.keyword)
        .behavior_field("VR", e.vrs.join(" or "))
        .behavior_field("VM", vm_text(e.vm))
}

impl Part06 {
    /// The dictionary the IOD tables need (see [`iod_dictionary`]).
    pub(crate) fn iod_dictionary(&self) -> crate::iod::Dictionary {
        iod_dictionary(&self.literal, &self.repeating, &self.uids)
    }

    /// The dictionary the de-identification tables need (see [`deid_dictionary`]).
    pub(crate) fn deid_dictionary(&self) -> crate::deid::Dictionary {
        deid_dictionary(&self.literal, &self.repeating)
    }

    /// The transfer syntaxes, for the pixel data tables (see [`crate::pixel_data`]).
    pub(crate) fn transfer_syntaxes(&self) -> Vec<TransferSyntax> {
        transfer_syntaxes(&self.uids)
    }

    /// The name of each tag and repeating-group pattern, by tag and mask (`u32::MAX` for a
    /// literal tag): to name the attributes of the IOD tables in `standard diff`.
    pub(crate) fn names(&self) -> HashMap<(u32, u32), String> {
        self.literal
            .iter()
            .chain(&self.repeating)
            .map(|e| ((e.tag, e.mask), e.name.clone()))
            .collect()
    }

    /// The name of each UID, by value: to name the retired SOP Classes in `standard diff`.
    pub(crate) fn uid_names(&self) -> HashMap<String, String> {
        self.uids
            .iter()
            .map(|u| (u.value.clone(), u.name.clone()))
            .collect()
    }

    /// The data elements as `standard diff` compares them: one record per tag or pattern (see
    /// [`element_record`]).
    pub(crate) fn element_records(&self) -> Vec<Record> {
        let mut entries: Vec<&Element> = self.literal.iter().chain(&self.repeating).collect();
        entries.sort_by_key(|e| (e.tag, e.mask));
        entries.into_iter().map(element_record).collect()
    }

    /// The VRs the data elements have, one record each: a new one is a behavior change (ADR
    /// 0004), as `dcmkit::core::Vr` has no variant for it.
    pub(crate) fn vr_records(&self) -> Vec<Record> {
        let vrs: BTreeSet<&str> = self
            .literal
            .iter()
            .chain(&self.repeating)
            .flat_map(|e| e.vrs.iter().map(String::as_str))
            .collect();
        vrs.into_iter()
            .map(|vr| Record::new(vr, vr).added_is_behavior("a new VR"))
            .collect()
    }

    /// The UIDs as `standard diff` compares them: one record per UID, with its name, keyword and
    /// type as the UID Type column writes it. A new transfer syntax is a behavior change (ADR
    /// 0004), and so is a changed type: it changes `UidEntry::kind` and what the `UidEntry`
    /// predicates cover (`is_transfer_syntax`, `is_sop_class`, `is_storage_sop_class`, ...;
    /// ADR 0006).
    pub(crate) fn uid_records(&self) -> Vec<Record> {
        self.uids
            .iter()
            .map(|u| {
                let record = Record::new(&u.value, format!("{} {}", u.value, u.name))
                    .retired(u.retired)
                    .field("name", &u.name)
                    .field("keyword", &u.keyword)
                    .behavior_field("type", u.kind_name());
                if u.kind_variant() == "TransferSyntax" {
                    record.added_is_behavior("a new transfer syntax")
                } else {
                    record
                }
            })
            .collect()
    }
}

/// A VM as PS3.6 writes it: `1`, `1-3`, `1-n`, `2-2n`; empty for none.
pub(crate) fn vm_text(vm: Option<Vm>) -> String {
    match vm {
        None => String::new(),
        Some(Vm::Fixed(n)) => n.to_string(),
        Some(Vm::Range(a, b)) => format!("{a}-{b}"),
        Some(Vm::Unbounded { min, step: 1 }) => format!("{min}-n"),
        Some(Vm::Unbounded { min, step }) => format!("{min}-{step}n"),
    }
}

/// The transfer syntaxes of `uids`.
fn transfer_syntaxes(uids: &[Uid]) -> Vec<TransferSyntax> {
    uids.iter()
        .filter(|u| u.kind_variant() == "TransferSyntax")
        .map(|u| TransferSyntax {
            uid: u.value.clone(),
            keyword: u.keyword.clone(),
            name: u.name.clone(),
        })
        .collect()
}

/// The dictionary's constant names, for the IOD tables to name tags and UIDs by them.
fn iod_dictionary(
    literal: &[Element],
    repeating: &[Element],
    uids: &[Uid],
) -> crate::iod::Dictionary {
    let named = |e: &&Element| !e.keyword.is_empty();
    crate::iod::Dictionary {
        tags: literal
            .iter()
            .filter(named)
            .map(|e| (e.tag, constant_name(&e.keyword)))
            .collect(),
        repeating: repeating
            .iter()
            .filter(named)
            .map(|e| ((e.tag, e.mask), constant_name(&e.keyword)))
            .collect(),
        uids: uids
            .iter()
            .filter(|u| !u.keyword.is_empty())
            .map(|u| (u.value.clone(), constant_name(&u.keyword)))
            .collect(),
        vrs: literal
            .iter()
            .chain(repeating)
            .map(|e| ((e.tag, e.mask), e.vrs.clone()))
            .collect(),
    }
}

/// The dictionary's constant names, names and retired flags, for the de-identification tables to
/// name tags by them and to compare Table E.1-1 with them.
fn deid_dictionary(literal: &[Element], repeating: &[Element]) -> crate::deid::Dictionary {
    let entry = |e: &Element| crate::deid::DictEntry {
        constant: if e.keyword.is_empty() {
            String::new()
        } else {
            constant_name(&e.keyword)
        },
        name: e.name.clone(),
        retired: e.retired,
    };
    crate::deid::Dictionary {
        tags: literal.iter().map(|e| (e.tag, entry(e))).collect(),
        repeating: repeating
            .iter()
            .map(|e| ((e.tag, e.mask), entry(e)))
            .collect(),
    }
}

/// Writes `output` to `target`, or with `check` compares it to what is there.
fn write_or_check(target: &Path, output: &str, check: bool) -> Result<(), String> {
    if check {
        let current = fs::read_to_string(target).unwrap_or_default();
        if current != output {
            return Err(format!(
                "{} is out of date; run `cargo xtask codegen`",
                target.display()
            ));
        }
    } else {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::write(target, output).map_err(|e| format!("{}: {e}", target.display()))?;
        println!("wrote {}", target.display());
    }
    Ok(())
}

/// Exactly one edition directory — one holding `part06.xml` — must exist under `standard/`.
/// Other directories there (the Unicode mapping files) are not editions.
pub(crate) fn find_edition_dir(standard: &Path) -> Result<PathBuf, String> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(standard)
        .map_err(|e| format!("{}: {e}", standard.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("part06.xml").is_file())
        .collect();
    dirs.sort();
    match dirs.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err("no edition directory under standard/".to_owned()),
        many => Err(format!(
            "expected exactly one edition under standard/, found {}",
            many.len()
        )),
    }
}

fn find_table<'a, 'input>(doc: &'a Document<'input>, id: &str) -> Result<Node<'a, 'input>, String> {
    doc.descendants()
        .find(|n| n.has_tag_name("table") && n.attribute((XML_NS, "id")) == Some(id))
        .ok_or_else(|| format!("table {id} not found"))
}

/// The body rows of a table as their cell texts (header rows in `<thead>` are skipped).
fn table_rows<'a, 'input>(table: Node<'a, 'input>) -> Vec<Vec<String>> {
    table
        .descendants()
        .filter(|n| n.has_tag_name("tbody"))
        .flat_map(|body| body.children().filter(|n| n.has_tag_name("tr")))
        .map(|tr| {
            tr.children()
                .filter(|n| n.has_tag_name("td"))
                .map(text_of)
                .collect()
        })
        .collect()
}

/// All text under `node`, with the standard's zero-width spaces removed and whitespace
/// collapsed.
fn text_of(node: Node<'_, '_>) -> String {
    let raw: String = node
        .descendants()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect();
    raw.replace('\u{200B}', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Element {
    /// `(group << 16) | element` with placeholder digits as zero.
    tag: u32,
    /// Significant-digit mask: `0xFFFF_FFFF` for a literal tag.
    mask: u32,
    /// The `xml:id` of the table it is from, one of [`ELEMENT_TABLES`] or [`COMMAND_TABLES`].
    table: &'static str,
    name: String,
    keyword: String,
    vrs: Vec<String>,
    vm: Option<Vm>,
    retired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Vm {
    Fixed(u32),
    Range(u32, u32),
    Unbounded { min: u32, step: u32 },
}

fn parse_element_row(cells: &[String], table_id: &'static str) -> Result<Element, String> {
    // A few rows omit the trailing note column; anything shorter is not an element row.
    let [tag, name, keyword, vr, vm, rest @ ..] = cells else {
        return Err(format!(
            "{table_id}: row with {} cells: {cells:?}",
            cells.len()
        ));
    };
    let (tag, mask) = parse_tag(tag).ok_or_else(|| format!("{table_id}: bad tag {tag:?}"))?;
    let vrs = parse_vrs(vr);
    let vm = parse_vm(vm).map_err(|e| format!("{table_id}: {}: {e}", fmt_tag(tag)))?;
    let note = rest.first().map(String::as_str).unwrap_or_default();
    Ok(Element {
        tag,
        mask,
        table: table_id,
        name: name.clone(),
        keyword: keyword.clone(),
        vrs,
        vm,
        retired: note.starts_with("RET"),
    })
}

/// Parses `(gggg,eeee)`; `x`/`X` digits are placeholders and clear their nibble in the mask.
pub(crate) fn parse_tag(text: &str) -> Option<(u32, u32)> {
    let inner = text.strip_prefix('(')?.strip_suffix(')')?;
    let (group, element) = inner.split_once(',')?;
    if group.len() != 4 || element.len() != 4 {
        return None;
    }
    let mut value = 0u32;
    let mut mask = 0u32;
    for c in group.chars().chain(element.chars()) {
        value <<= 4;
        mask <<= 4;
        match c {
            'x' | 'X' => {}
            _ => {
                value |= c.to_digit(16)?;
                mask |= 0xF;
            }
        }
    }
    Some((value, mask))
}

/// `"US or SS"` → `["US", "SS"]`; `""` and `"See Note"` → none.
fn parse_vrs(text: &str) -> Vec<String> {
    text.split(" or ")
        .map(str::trim)
        .filter(|s| s.len() == 2 && s.chars().all(|c| c.is_ascii_uppercase()))
        .map(str::to_owned)
        .collect()
}

/// Parses the VM column: `1`, `1-n`, `1-3`, `2-2n`, … Empty → `None`. The two entries written
/// `1-n or 1` are read as `1-n` (the alternative is already contained in it).
pub(crate) fn parse_vm(text: &str) -> Result<Option<Vm>, String> {
    let text = text.trim_end_matches(" or 1").trim();
    if text.is_empty() {
        return Ok(None);
    }
    let bad = || format!("bad VM {text:?}");
    let Some((min, max)) = text.split_once('-') else {
        return text.parse().map(Vm::Fixed).map(Some).map_err(|_| bad());
    };
    let min: u32 = min.parse().map_err(|_| bad())?;
    if let Some(step) = max.strip_suffix('n') {
        let step = if step.is_empty() {
            1
        } else {
            step.parse().map_err(|_| bad())?
        };
        Ok(Some(Vm::Unbounded { min, step }))
    } else {
        let max: u32 = max.parse().map_err(|_| bad())?;
        Ok(Some(Vm::Range(min, max)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Uid {
    value: String,
    name: String,
    keyword: String,
    /// Index into [`UID_TYPES`].
    kind: usize,
    retired: bool,
}

impl Uid {
    /// The `UID Type` column as written, e.g. `"SOP Class"`.
    fn kind_name(&self) -> &'static str {
        UID_TYPES[self.kind].0
    }

    /// The `dcmkit::dictionary::UidType` variant, e.g. `"SopClass"`.
    fn kind_variant(&self) -> &'static str {
        UID_TYPES[self.kind].1
    }
}

/// The `UID Type` column values and their `dcmkit::dictionary::UidType` variants, in the enum's
/// declaration order (which also orders the blocks of `uids.rs`). A value missing here is a
/// codegen error, so that an edition bump surfaces a new type instead of silently dropping it.
const UID_TYPES: &[(&str, &str)] = &[
    ("Transfer Syntax", "TransferSyntax"),
    ("SOP Class", "SopClass"),
    ("Storage SOP Class", "StorageSopClass"),
    ("Image Storage SOP Class", "ImageStorageSopClass"),
    ("Meta SOP Class", "MetaSopClass"),
    ("Well-known SOP Instance", "WellKnownSopInstance"),
    ("Service Class", "ServiceClass"),
    ("Application Context Name", "ApplicationContextName"),
    ("Coding Scheme", "CodingScheme"),
    ("DICOM UIDs as a Coding Scheme", "DicomUidsAsCodingScheme"),
    ("Application Hosting Model", "ApplicationHostingModel"),
    ("Mapping Resource", "MappingResource"),
    ("LDAP OID", "LdapOid"),
    (
        "Synchronization Frame of Reference",
        "SynchronizationFrameOfReference",
    ),
];

fn parse_uid_row(cells: &[String]) -> Result<Uid, String> {
    // The trailing `Part` column is a cross-reference we do not need.
    let [value, name, keyword, kind, ..] = cells else {
        return Err(format!(
            "{UID_TABLE}: row with {} cells: {cells:?}",
            cells.len()
        ));
    };
    if !is_valid_uid(value) {
        return Err(format!("{UID_TABLE}: bad UID value {value:?}"));
    }
    let kind = UID_TYPES
        .iter()
        .position(|(name, _)| name == kind)
        .ok_or_else(|| format!("{UID_TABLE}: {value}: unknown UID type {kind:?}"))?;
    Ok(Uid {
        value: value.clone(),
        name: name.clone(),
        keyword: keyword.clone(),
        kind,
        // Table A-1 has no note column; retirement is recorded in the name (and by setting the
        // value in italics).
        retired: name.ends_with("(Retired)"),
    })
}

/// A UID is dot-separated decimal components without leading zeros, at most 64 characters
/// (PS3.5 §9.1).
fn is_valid_uid(value: &str) -> bool {
    value.len() <= 64
        && value.split('.').all(|component| {
            !component.is_empty()
                && component.bytes().all(|b| b.is_ascii_digit())
                && (component == "0" || !component.starts_with('0'))
        })
}

fn fmt_tag(tag: u32) -> String {
    format!("({:04X},{:04X})", tag >> 16, tag & 0xFFFF)
}

/// The Rust expression of an `Option<dcmkit::dictionary::Vm>`.
pub(crate) fn vm_expr(vm: Option<Vm>) -> String {
    match vm {
        None => "None".to_owned(),
        Some(Vm::Fixed(n)) => format!("Some(Vm::fixed({n}))"),
        Some(Vm::Range(a, b)) => format!("Some(Vm::range({a}, {b}))"),
        Some(Vm::Unbounded { min, step }) => format!("Some(Vm::unbounded({min}, {step}))"),
    }
}

pub(crate) fn vr_variant(code: &str) -> String {
    let mut chars = code.chars();
    let first = chars.next().unwrap_or_default();
    format!("Vr::{}{}", first, chars.as_str().to_ascii_lowercase())
}

fn render(edition: &str, literal: &[Element], repeating: &[Element]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by `cargo xtask codegen` from standard/{edition}/part06.xml and part07.xml (DICOM PS3.6\n\
         // and PS3.7 {edition}). Do not edit; regenerate instead.\n\
         \n\
         use crate::core::{{Tag, Vr}};\n\
         \n\
         use crate::dictionary::{{Entry, Vm}};\n\
         \n\
         /// The edition of the DICOM standard the tables were generated from, e.g. `\"{edition}\"`.\n\
         pub const EDITION: &str = \"{edition}\";\n\
         \n\
         /// PS3.6 Tables 6-1, 7-1, 8-1 and 9-1, and the command elements of PS3.7 Tables E.1-1 and\n\
         /// E.2-1 — literal tags, sorted by tag.\n\
         pub(in crate::dictionary) static DATA_ELEMENTS: [Entry; {}] = [",
        literal.len()
    );
    render_entries(&mut out, literal);
    out.push_str("];\n\n");

    let _ = writeln!(
        out,
        "/// Repeating-group entries (tags with `x` placeholders, PS3.5 §7.6), sorted by their zeroed tag.\n\
         pub(in crate::dictionary) static REPEATING_ELEMENTS: [Entry; {}] = [",
        repeating.len()
    );
    render_entries(&mut out, repeating);
    out.push_str("];\n\n");

    let mut index: Vec<(&str, usize)> = literal
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.keyword.is_empty())
        .map(|(i, e)| (e.keyword.as_str(), i))
        .collect();
    index.sort();
    let _ = writeln!(
        out,
        "/// Keyword → index into [`DATA_ELEMENTS`], sorted by keyword; entries without a keyword are omitted.\n\
         pub(in crate::dictionary) static KEYWORD_INDEX: [(&str, u16); {}] = [",
        index.len()
    );
    for (keyword, i) in index {
        let _ = writeln!(out, "    ({keyword:?}, {i}),");
    }
    out.push_str("];\n");
    out
}

fn render_entries(out: &mut String, entries: &[Element]) {
    for e in entries {
        let vrs = e
            .vrs
            .iter()
            .map(|v| vr_variant(v))
            .collect::<Vec<_>>()
            .join(", ");
        let vm = vm_expr(e.vm);
        let _ = writeln!(
            out,
            "    Entry {{ tag: Tag::new(0x{:04X}, 0x{:04X}), tag_mask: 0x{:04X}_{:04X}, keyword: {:?}, name: {:?}, vrs: &[{vrs}], vm: {vm}, retired: {} }},",
            e.tag >> 16,
            e.tag & 0xFFFF,
            e.mask >> 16,
            e.mask & 0xFFFF,
            e.keyword,
            e.name,
            e.retired
        );
    }
}

/// Renders `tags.rs`: one `Tag` constant per keyword, named in `UPPER_SNAKE_CASE`.
fn render_tags(
    edition: &str,
    literal: &[Element],
    repeating: &[Element],
) -> Result<String, String> {
    let mut consts: Vec<(String, &Element)> = literal
        .iter()
        .chain(repeating)
        .filter(|e| !e.keyword.is_empty())
        .map(|e| (constant_name(&e.keyword), e))
        .collect();
    consts.sort_by(|a, b| a.0.cmp(&b.0));
    for pair in consts.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(format!(
                "keywords {:?} and {:?} both map to constant {}",
                pair[0].1.keyword, pair[1].1.keyword, pair[0].0
            ));
        }
    }
    for (name, e) in &consts {
        if !is_valid_identifier(name) {
            return Err(format!(
                "keyword {:?} yields invalid constant name {name:?}",
                e.keyword
            ));
        }
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by `cargo xtask codegen` from standard/{edition}/part06.xml and part07.xml (DICOM PS3.6\n\
         // and PS3.7 {edition}). Do not edit; regenerate instead.\n\
         \n\
         // Element names are quoted from the standard; their casing is not Rust identifiers.\n\
         #![allow(clippy::doc_markdown)]\n\
         \n\
         use crate::core::Tag;\n"
    );
    for (name, e) in &consts {
        let vr = if e.vrs.is_empty() {
            "no VR".to_owned()
        } else {
            e.vrs.join(" or ")
        };
        let vm = match e.vm {
            None => String::new(),
            Some(Vm::Fixed(n)) => format!(", VM {n}"),
            Some(Vm::Range(a, b)) => format!(", VM {a}-{b}"),
            Some(Vm::Unbounded { min, step: 1 }) => format!(", VM {min}-n"),
            Some(Vm::Unbounded { min, step }) => format!(", VM {min}-{step}n"),
        };
        let retired = if e.retired { " Retired." } else { "" };
        let repeating = if e.mask == u32::MAX {
            String::new()
        } else {
            format!(
                " Repeating group `{}`; this constant is its lowest tag.",
                fmt_pattern(e.tag, e.mask)
            )
        };
        let _ = writeln!(
            out,
            "/// `{}` {} — {vr}{vm}.{retired}{repeating}\npub const {name}: Tag = Tag::new(0x{:04X}, 0x{:04X});",
            fmt_tag(e.tag),
            e.name,
            e.tag >> 16,
            e.tag & 0xFFFF
        );
    }

    let _ = writeln!(
        out,
        "\n/// Every constant above, in the same (name) order, for consistency tests.\n\
         #[cfg(test)]\n\
         pub(in crate::dictionary) static ALL: [(&str, Tag); {}] = [",
        consts.len()
    );
    for (name, e) in &consts {
        let _ = writeln!(out, "    ({:?}, {name}),", e.keyword);
    }
    out.push_str("];\n");
    Ok(out)
}

/// Renders `uid_registry.rs`: the UID table sorted by value, plus a keyword index.
fn render_uid_registry(edition: &str, uids: &[Uid]) -> Result<String, String> {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by `cargo xtask codegen` from standard/{edition}/part06.xml (DICOM PS3.6 {edition}).\n\
         // Do not edit; regenerate instead.\n\
         \n\
         use crate::dictionary::{{UidEntry, UidType}};\n\
         \n\
         /// PS3.6 Table A-1, sorted by UID value.\n\
         pub(in crate::dictionary) static UIDS: [UidEntry; {}] = [",
        uids.len()
    );
    for u in uids {
        let _ = writeln!(
            out,
            "    UidEntry {{ value: {:?}, name: {:?}, keyword: {:?}, kind: UidType::{}, retired: {} }},",
            u.value,
            u.name,
            u.keyword,
            u.kind_variant(),
            u.retired
        );
    }
    out.push_str("];\n\n");

    let mut index: Vec<(&str, usize)> = uids
        .iter()
        .enumerate()
        .filter(|(_, u)| !u.keyword.is_empty())
        .map(|(i, u)| (u.keyword.as_str(), i))
        .collect();
    index.sort();
    for pair in index.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(format!(
                "UID keyword {:?} is used by {} and {}",
                pair[0].0, uids[pair[0].1].value, uids[pair[1].1].value
            ));
        }
    }
    let _ = writeln!(
        out,
        "/// Keyword → index into [`UIDS`], sorted by keyword; entries without a keyword are omitted.\n\
         pub(in crate::dictionary) static UID_KEYWORD_INDEX: [(&str, u16); {}] = [",
        index.len()
    );
    for (keyword, i) in index {
        let _ = writeln!(out, "    ({keyword:?}, {i}),");
    }
    out.push_str("];\n");
    Ok(out)
}

/// Renders `uids.rs`: one `&str` constant per UID keyword, named in `UPPER_SNAKE_CASE`, in one
/// block per UID type (in [`UID_TYPES`] order), alphabetical within a block.
fn render_uid_constants(edition: &str, uids: &[Uid]) -> Result<String, String> {
    let mut consts: Vec<(String, &Uid)> = uids
        .iter()
        .filter(|u| !u.keyword.is_empty())
        .map(|u| (constant_name(&u.keyword), u))
        .collect();
    consts.sort_by(|a, b| (a.1.kind, &a.0).cmp(&(b.1.kind, &b.0)));
    let mut by_name: Vec<&str> = consts.iter().map(|(name, _)| name.as_str()).collect();
    by_name.sort_unstable();
    for pair in by_name.windows(2) {
        if pair[0] == pair[1] {
            let same: Vec<&str> = consts
                .iter()
                .filter(|(name, _)| name == pair[0])
                .map(|(_, u)| u.keyword.as_str())
                .collect();
            return Err(format!(
                "UID keywords {same:?} all map to constant {}",
                pair[0]
            ));
        }
    }
    for (name, u) in &consts {
        if !is_valid_identifier(name) {
            return Err(format!(
                "UID keyword {:?} yields invalid constant name {name:?}",
                u.keyword
            ));
        }
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by `cargo xtask codegen` from standard/{edition}/part06.xml (DICOM PS3.6 {edition}).\n\
         // Do not edit; regenerate instead.\n\
         //\n\
         // One block per UID type, alphabetical within a block.\n\
         \n\
         // UID names are quoted from the standard; their casing is not Rust identifiers.\n\
         #![allow(clippy::doc_markdown)]"
    );
    let mut current_kind = None;
    for (name, u) in &consts {
        if current_kind != Some(u.kind) {
            current_kind = Some(u.kind);
            let count = consts.iter().filter(|(_, o)| o.kind == u.kind).count();
            let _ = writeln!(out, "\n// ---- {} ({count}) ----\n", u.kind_name());
        }
        let retired = if u.retired { " Retired." } else { "" };
        let _ = writeln!(
            out,
            "/// `{}` {} — {}.{retired}\npub const {name}: &str = {:?};",
            u.value,
            u.name,
            u.kind_name(),
            u.value
        );
    }

    let _ = writeln!(
        out,
        "\n/// Every constant above, in the same order, for consistency tests.\n\
         #[cfg(test)]\n\
         pub(in crate::dictionary) static ALL: [(&str, &str); {}] = [",
        consts.len()
    );
    for (name, u) in &consts {
        let _ = writeln!(out, "    ({:?}, {name}),", u.keyword);
    }
    out.push_str("];\n");
    Ok(out)
}

/// `(gggg,eeee)` with `x` for the placeholder digits of `mask`.
pub(crate) fn fmt_pattern(tag: u32, mask: u32) -> String {
    let digits: String = (0..8)
        .rev()
        .map(|i| {
            let shift = i * 4;
            if (mask >> shift) & 0xF == 0 {
                'x'
            } else {
                char::from_digit((tag >> shift) & 0xF, 16)
                    .unwrap_or('?')
                    .to_ascii_uppercase()
            }
        })
        .collect();
    format!("({},{})", &digits[..4], &digits[4..])
}

/// `PatientName` → `PATIENT_NAME`, `SOPClassUID` → `SOP_CLASS_UID`,
/// `RTROIObservationsSequence` → `RTROI_OBSERVATIONS_SEQUENCE` (acronym runs stay joined),
/// `HTJ2KLossless` → `HTJ2K_LOSSLESS` (a digit inside an acronym run does not split it).
///
/// A word boundary is inserted before an uppercase letter that follows a lowercase letter, and
/// before an uppercase letter that starts a new word: one that follows a digit or an uppercase
/// run and is itself followed by a lowercase letter.
pub(crate) fn constant_name(keyword: &str) -> String {
    let chars: Vec<char> = keyword.chars().collect();
    let mut out = String::with_capacity(keyword.len() + 8);
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 && c.is_ascii_uppercase() {
            let prev = chars[i - 1];
            let next_is_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if prev.is_ascii_lowercase()
                || ((prev.is_ascii_digit() || prev.is_ascii_uppercase()) && next_is_lower)
            {
                out.push('_');
            }
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}

fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::{
        Element, Vm, command_elements, constant_name, fmt_pattern, is_valid_uid, parse_tag,
        parse_uid_row, parse_vm, parse_vrs, render_tags, sort_unique,
    };

    /// The whole generator, run over the vendored standard in memory, reproduces the checked-in
    /// tables: what `cargo xtask codegen --check` proves in CI, here also under the coverage run,
    /// which otherwise sees the table readers only through their unit tests.
    #[test]
    fn regenerating_reproduces_the_checked_in_tables() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives in the workspace root");
        assert_eq!(super::generate(root, true), Ok(()));
    }

    const SAMPLE_E1: &str = "<tr><td>(0000,0901)</td><td>Offending Element</td>\
        <td>OffendingElement</td><td>AT</td><td>1-n</td><td>RET is how it begins.</td></tr>";
    const SAMPLE_E2: &str = "<tr><td>(0000,0200)</td><td>Initiator</td><td>Initiator</td>\
        <td>AE</td><td>1</td></tr>";

    /// A PS3.7 with the given rows in Tables E.1-1 and E.2-1.
    fn part07(current: &str, retired: &str) -> String {
        let th = "<th>Tag</th><th>Message Field</th><th>Keyword</th><th>VR</th><th>VM</th>";
        format!(
            "<book><table xml:id=\"table_E.1-1\"><thead><tr>{th}<th>Description of Field</th></tr>\
             </thead><tbody>{current}</tbody></table><table xml:id=\"table_E.2-1\"><thead><tr>{th}\
             </tr></thead><tbody>{retired}</tbody></table></book>"
        )
    }

    #[test]
    fn the_table_alone_says_whether_a_command_element_is_retired() {
        let elements = command_elements(&part07(SAMPLE_E1, SAMPLE_E2))
            .expect("read")
            .0;
        let [initiator, offending] = elements.as_slice() else {
            panic!("{elements:?}");
        };
        assert_eq!(
            (initiator.tag, initiator.keyword.as_str()),
            (0x0000_0200, "Initiator")
        );
        assert!(
            initiator.retired,
            "of Table E.2-1, which has no sixth column"
        );
        assert_eq!(offending.tag, 0x0000_0901);
        assert_eq!(offending.name, "Offending Element");
        assert_eq!(offending.vrs, ["AT"]);
        assert_eq!(offending.vm, Some(Vm::Unbounded { min: 1, step: 1 }));
        assert!(!offending.retired, "a description is not a RET note");
    }

    #[test]
    fn a_malformed_command_table_is_an_error() {
        let error = |xml: &str| command_elements(xml).expect_err("malformed");
        let good = part07(SAMPLE_E1, SAMPLE_E2);

        let no_table = good.replace("table_E.2-1", "table_E.3-1");
        assert_eq!(error(&no_table), "table table_E.2-1 not found");
        let no_rows = part07(SAMPLE_E1, "");
        assert_eq!(error(&no_rows), "table_E.2-1: has no rows");
        let other_columns = good.replacen("<th>VR</th><th>VM</th>", "<th>VM</th><th>VR</th>", 1);
        assert!(error(&other_columns).starts_with("table_E.1-1: has the columns"));
        command_elements("<book>").expect_err("not well-formed");

        for (from, to) in [
            ("(0000,0901)", "(0008,0901)"),
            ("(0000,0901)", "(0000,09x1)"),
            ("(0000,0901)", "0000,0901"),
            ("<td>Offending Element</td>", "<td/>"),
            ("<td>OffendingElement</td>", "<td/>"),
            ("<td>AT</td>", "<td>See Note</td>"),
            ("<td>AT</td>", "<td>US or SS</td>"),
            ("<td>1-n</td>", "<td/>"),
            ("<td>1-n</td>", "<td>many</td>"),
            ("<td>AT</td><td>1-n</td><td>RET is how it begins.</td>", ""),
        ] {
            assert!(SAMPLE_E1.contains(from), "{from}");
            let message = error(&part07(&SAMPLE_E1.replace(from, to), SAMPLE_E2));
            assert!(message.starts_with("table_E.1-1: "), "{from}: {message}");
        }

        let twice = part07(SAMPLE_E1, &SAMPLE_E2.replace("(0000,0200)", "(0000,0901)"));
        assert!(error(&twice).starts_with("duplicate tag (0000,0901)"));
    }

    #[test]
    fn command_and_data_elements_share_one_namespace() {
        let commands = || {
            command_elements(&part07(SAMPLE_E1, SAMPLE_E2))
                .expect("read")
                .0
        };
        let data = |tag: u32, keyword: &str| Element {
            tag,
            keyword: keyword.to_owned(),
            table: "table_6-1",
            ..commands().remove(0)
        };
        let merged = |element: Element| {
            let mut all = commands();
            all.push(element);
            sort_unique(&mut all).and_then(|()| render_tags("2026a", &all, &[]))
        };
        let rendered = merged(data(0x0008_0005, "SpecificCharacterSet")).expect("no clash");
        assert!(rendered.contains("pub const OFFENDING_ELEMENT: Tag = Tag::new(0x0000, 0x0901);"));
        let tag = merged(data(0x0000_0901, "Other")).expect_err("a tag listed twice");
        assert!(tag.starts_with("duplicate tag (0000,0901)"), "{tag}");
        let keyword = merged(data(0x0008_0005, "Initiator")).expect_err("a keyword used twice");
        assert!(
            keyword.contains("both map to constant INITIATOR"),
            "{keyword}"
        );
    }

    #[test]
    fn parses_literal_and_placeholder_tags() {
        assert_eq!(parse_tag("(0010,0010)"), Some((0x0010_0010, 0xFFFF_FFFF)));
        assert_eq!(parse_tag("(60xx,3000)"), Some((0x6000_3000, 0xFF00_FFFF)));
        assert_eq!(parse_tag("(0028,04x0)"), Some((0x0028_0400, 0xFFFF_FF0F)));
        assert_eq!(parse_tag("(1010,xxxx)"), Some((0x1010_0000, 0xFFFF_0000)));
        assert_eq!(parse_tag("0010,0010"), None);
        assert_eq!(parse_tag("(0010,001)"), None);
    }

    #[test]
    fn parses_vr_column_forms() {
        assert_eq!(parse_vrs("PN"), vec!["PN"]);
        assert_eq!(parse_vrs("US or SS or OW"), vec!["US", "SS", "OW"]);
        assert!(parse_vrs("See Note").is_empty());
        assert!(parse_vrs("").is_empty());
    }

    #[test]
    fn derives_constant_names_from_keywords() {
        assert_eq!(constant_name("PatientName"), "PATIENT_NAME");
        assert_eq!(constant_name("PatientID"), "PATIENT_ID");
        assert_eq!(constant_name("SOPClassUID"), "SOP_CLASS_UID");
        assert_eq!(
            constant_name("RTROIObservationsSequence"),
            "RTROI_OBSERVATIONS_SEQUENCE"
        );
        assert_eq!(constant_name("XRayTubeCurrent"), "X_RAY_TUBE_CURRENT");
        assert_eq!(
            constant_name("ThreeDRenderingType"),
            "THREE_D_RENDERING_TYPE"
        );
        assert_eq!(constant_name("Item"), "ITEM");
        assert_eq!(constant_name("SelectorAEValue"), "SELECTOR_AE_VALUE");
        assert_eq!(constant_name("ExposureInmAs"), "EXPOSURE_INM_AS");
        assert_eq!(
            constant_name("XRay3DAcquisitionSequence"),
            "X_RAY3D_ACQUISITION_SEQUENCE"
        );
        // UID keywords.
        assert_eq!(constant_name("CTImageStorage"), "CT_IMAGE_STORAGE");
        assert_eq!(constant_name("JPEGBaseline8Bit"), "JPEG_BASELINE8_BIT");
        assert_eq!(constant_name("JPEG2000Lossless"), "JPEG2000_LOSSLESS");
        assert_eq!(constant_name("HTJ2KLossless"), "HTJ2K_LOSSLESS");
        assert_eq!(constant_name("MPEG4HP41F"), "MPEG4HP41F");
        assert_eq!(constant_name("dicomDeviceName"), "DICOM_DEVICE_NAME");
        assert_eq!(constant_name("ITIS_TSN"), "ITIS_TSN");
    }

    #[test]
    fn parses_uid_rows_and_retirement() {
        let row = |cells: &[&str]| cells.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
        let ts = parse_uid_row(&row(&[
            "1.2.840.10008.1.2.2",
            "Explicit VR Big Endian (Retired)",
            "ExplicitVRBigEndian",
            "Transfer Syntax",
            "PS3.5",
        ]))
        .unwrap();
        assert_eq!(ts.kind_variant(), "TransferSyntax");
        assert_eq!(ts.kind_name(), "Transfer Syntax");
        assert!(ts.retired);
        assert_eq!(ts.name, "Explicit VR Big Endian (Retired)");

        let sop = parse_uid_row(&row(&[
            "1.2.840.10008.1.1",
            "Verification SOP Class",
            "Verification",
            "SOP Class",
            "PS3.4",
        ]))
        .unwrap();
        assert_eq!(sop.kind_variant(), "SopClass");
        assert!(!sop.retired);
        // PS3.6 2026e types the storage SOP Classes apart (ADR 0006): each value is its own
        // variant, written back as the standard writes it.
        for (storage, variant) in [
            ("Storage SOP Class", "StorageSopClass"),
            ("Image Storage SOP Class", "ImageStorageSopClass"),
        ] {
            let parsed = parse_uid_row(&row(&["1.2.3", "X", "X", storage, "PS3.4"])).unwrap();
            assert_eq!(parsed.kind_variant(), variant);
            assert_eq!(parsed.kind_name(), storage);
            assert!(parsed.kind > sop.kind, "{storage}");
        }

        assert!(parse_uid_row(&row(&["1.2.3", "X", "X", "Made-up Type", ""])).is_err());
        assert!(parse_uid_row(&row(&["1.2.03", "X", "X", "SOP Class", ""])).is_err());
        assert!(parse_uid_row(&row(&["1.2.3", "X", "X"])).is_err());
        let ldap = parse_uid_row(&row(&["1.2.3", "X", "dicomX", "LDAP OID", ""])).unwrap();
        assert_eq!(ldap.kind_variant(), "LdapOid");
        assert!(ldap.kind > sop.kind, "blocks follow UID_TYPES order");
    }

    #[test]
    fn validates_uid_syntax() {
        assert!(is_valid_uid("1.2.840.10008.1.2"));
        assert!(is_valid_uid("1.0.2"));
        assert!(!is_valid_uid("1.2.02"), "leading zero");
        assert!(!is_valid_uid("1..2"), "empty component");
        assert!(!is_valid_uid("1.2."), "trailing dot");
        assert!(!is_valid_uid("1.2.a"), "non-digit");
        assert!(!is_valid_uid(&"1.".repeat(33)), "longer than 64 characters");
    }

    #[test]
    fn formats_placeholder_patterns() {
        assert_eq!(fmt_pattern(0x6000_3000, 0xFF00_FFFF), "(60xx,3000)");
        assert_eq!(fmt_pattern(0x0028_0400, 0xFFFF_FF0F), "(0028,04x0)");
        assert_eq!(fmt_pattern(0x0010_0010, 0xFFFF_FFFF), "(0010,0010)");
    }

    #[test]
    fn parses_vm_column_forms() {
        assert_eq!(parse_vm("1"), Ok(Some(Vm::Fixed(1))));
        assert_eq!(parse_vm("1-3"), Ok(Some(Vm::Range(1, 3))));
        assert_eq!(parse_vm("1-n"), Ok(Some(Vm::Unbounded { min: 1, step: 1 })));
        assert_eq!(
            parse_vm("2-2n"),
            Ok(Some(Vm::Unbounded { min: 2, step: 2 }))
        );
        assert_eq!(
            parse_vm("1-n or 1"),
            Ok(Some(Vm::Unbounded { min: 1, step: 1 }))
        );
        assert_eq!(parse_vm(""), Ok(None));
        assert!(parse_vm("lots").is_err());
    }
}
