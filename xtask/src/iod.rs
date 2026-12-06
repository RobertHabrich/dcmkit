//! The IOD tables of `dcmkit-iod`, from PS3.3 and PS3.4 (`cargo xtask codegen`).
//!
//! Input: `part03.xml` and `part04.xml` of the edition directory. Output:
//! `crates/dcmkit-iod/src/generated/iod_tables.rs`, and `UNPARSED.md` beside it.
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
//!   (from the first sentence of its description that starts "Required", "Shall be present", …),
//!   and the nesting of a sequence's items from the `>` prefixes (PS3.3 §5.2).
//! - **SOP Classes** — PS3.4 Table B.5-1 (Storage), Table GG.3-1 (Non-Patient Object Storage),
//!   Table I.4-1 (Media Storage Directory Storage): each UID with the IOD its row references.
//!
//! Nothing the generator cannot read cleanly is dropped silently: each such IOD table, module,
//! row or SOP Class is a [`Finding`] of `UNPARSED.md`, with what was done instead.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use roxmltree::{Document, Node, NodeId};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The leading columns of an IOD's module table (PS3.3 §A.1.3).
const IOD_HEADER: [&str; 4] = ["IE", "Module", "Reference", "Usage"];
/// The columns of an IOD's functional group macro table (PS3.3 §A.1.3), which the model has no
/// place for.
const FUNCTIONAL_GROUP_HEADER: [&str; 3] = ["Functional Group Macro", "Section", "Usage"];
/// The PS3.4 tables that map a SOP Class to the PS3.3 section of its IOD.
const SOP_TABLES: &[&str] = &["table_B.5-1", "table_GG.3-1", "table_I.4-1"];
/// How a condition of a type 1C or 2C attribute starts (PS3.5 §7.4.2, §7.4.4).
const CONDITION_STARTS: &[&str] = &[
    "Required",
    "Shall be present",
    "Shall not be present",
    "Shall only be present",
];
/// How the paragraphs that complete a condition start ("May be present otherwise.").
const CONDITION_CONTINUATIONS: &[&str] = &[
    "May be present",
    "Otherwise may be present",
    "Shall not be present otherwise",
    "Otherwise shall not be present",
];
/// A finding's row or text is cut to this many characters in `UNPARSED.md`.
const QUOTE_LIMIT: usize = 140;

/// What the generator needs of the dictionary: the constant names of tags and UIDs.
pub(crate) struct Dictionary {
    /// Literal tag → `tags::` constant name.
    pub tags: HashMap<u32, String>,
    /// Repeating-group tag (placeholders zero) and mask → `tags::` constant name.
    pub repeating: HashMap<(u32, u32), String>,
    /// UID value → `uids::` constant name.
    pub uids: HashMap<String, String>,
}

/// The generated files.
pub(crate) struct Output {
    /// `iod_tables.rs`.
    pub tables: String,
    /// `UNPARSED.md`.
    pub report: String,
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
    let mut generator = Generator::new(&doc03);
    let sop_rows = generator.read_sop_tables(&doc04)?;
    generator.read_iods(&sop_rows);
    let sop_classes = generator.resolve_sop_classes(&sop_rows, dict);
    generator.read_macros();
    generator.check_module_tables();
    let tables = generator.render_tables(edition, dict, &sop_classes)?;
    let report = generator.render_report(edition);
    let summary = format!(
        "{} IODs, {} modules, {} macros, {} attributes, {} SOP Classes; {} finding(s) in UNPARSED.md",
        generator.iods.len(),
        generator.modules.len(),
        generator.included.len(),
        generator.attribute_count(),
        sop_classes.len(),
        generator.findings.len()
    );
    Ok(Output {
        tables,
        report,
        summary,
    })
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
    },
    /// The `xml:id` of the included table.
    Include(String),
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
    table: NodeId,
    table_label: String,
    rows: Vec<ModuleRow>,
}

struct ModuleRow {
    ie: String,
    /// The module's section `xml:id`.
    module: String,
    usage: UsageInfo,
}

enum UsageInfo {
    Mandatory,
    Conditional(String),
    UserOption,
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
    FunctionalGroups,
    ModuleWithoutReference,
    ModuleWithoutTable,
    RowShape,
    RowTag,
    RowType,
    IncludeWithoutTable,
    IncludeNotAttributeTable,
    UnderDroppedRow,
    SopUnresolved,
    SopDuplicate,
    UsageText,
    UsageWithoutCondition,
    ConditionNotFound,
    ConditionUnfinished,
    IncludeCondition,
    RepeatingGroup,
    TagNotInDictionary,
    NestingSkipped,
    ModuleTableInSubsection,
    ModuleOtherTables,
    UidNotInRegistry,
}

impl Kind {
    /// Whether the item is left out of the tables (rather than kept, simplified).
    fn dropped(self) -> bool {
        self <= Kind::SopDuplicate
    }

    fn title(self) -> &'static str {
        match self {
            Kind::FunctionalGroups => {
                "Functional group macro tables of IODs: not generated, the model has no place for them"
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
            Kind::IncludeWithoutTable => {
                "Inclusions that reference no table (\"Include … Functional Group Macros\"): left out"
            }
            Kind::IncludeNotAttributeTable => {
                "Inclusions of a table that is not an attribute table: left out"
            }
            Kind::UnderDroppedRow => "Rows nested in a row that was left out: left out",
            Kind::SopUnresolved => {
                "SOP Classes whose IOD reference resolves to no single IOD table: left out"
            }
            Kind::SopDuplicate => "SOP Classes listed twice: the first row is kept",
            Kind::UsageText => {
                "Usage M or U with further text: kept as Mandatory or User Option, the text dropped"
            }
            Kind::UsageWithoutCondition => {
                "Usage C without a condition: kept as Conditional with an empty condition"
            }
            Kind::ConditionNotFound => {
                "Type 1C or 2C attributes whose condition was not found in the description: kept, \
                 condition None"
            }
            Kind::ConditionUnfinished => {
                "Conditions that do not end with a full stop, and may be cut off: kept as read"
            }
            Kind::IncludeCondition => {
                "Inclusions with a condition of their own: kept as an inclusion, the condition dropped"
            }
            Kind::RepeatingGroup => {
                "Repeating-group attributes (`xx` in the tag): kept with the group's lowest tag"
            }
            Kind::TagNotInDictionary => {
                "Tags the dictionary has no constant for (PS3.6 Table 9-1, not generated by the \
                 dictionary): kept as a literal tag"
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
                    Item::Include(_) => 0,
                })
                .sum()
        }
        self.tables.values().map(|t| count(&t.items)).sum()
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
                let iod = iod_section.map(|s| self.title(s)).unwrap_or_default();
                self.find(Kind::FunctionalGroups, format!("Table {label}"), iod);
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
                table: table.id(),
                table_label: label.clone(),
                rows: self.read_iod_rows(table, &header, &label),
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
                if !rest.is_empty() {
                    self.find(Kind::UsageText, place, what);
                }
                if letter == Some('M') {
                    UsageInfo::Mandatory
                } else {
                    UsageInfo::UserOption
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
            let item = if is_include(name) {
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
                section: Self::section_label(table),
                items,
            },
        );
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
        if texts
            .iter()
            .skip(1)
            .any(|t| find_condition_start(t).is_some())
        {
            self.find(Kind::IncludeCondition, place, row_text);
        }
        let id = target.attribute((XML_NS, "id")).unwrap_or_default();
        Some(Item::Include(id.to_owned()))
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
        let kind = match texts[2].as_str() {
            "1" => "One",
            "1C" => "OneC",
            "2" => "Two",
            "2C" => "TwoC",
            "3" => "Three",
            _ => {
                self.find(Kind::RowType, place, row_text);
                return None;
            }
        };
        let condition = if kind.ends_with('C') {
            let condition = self.condition(cells[3]);
            match &condition {
                None => self.find(Kind::ConditionNotFound, place, row_text),
                Some(c) if !c.ends_with('.') => {
                    let what = format!("{} | {c}", texts[0]);
                    self.find(Kind::ConditionUnfinished, place, what);
                }
                Some(_) => {}
            }
            condition
        } else {
            None
        };
        Some(Item::Attribute {
            tag,
            mask,
            kind,
            condition,
            items: Vec::new(),
        })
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
    /// A colon right before a list of Defined Terms or Enumerated Values (a `variablelist`)
    /// introduces those, not more of the condition ("Required if … is 3D_RENDERING:", Table
    /// C.23.3-1): the condition ends there, with a full stop.
    fn condition(&self, description: Node<'_, '_>) -> Option<String> {
        let blocks: Vec<Node<'_, '_>> = description.children().filter(Node::is_element).collect();
        let (index, start) = blocks.iter().enumerate().find_map(|(i, b)| {
            b.has_tag_name("para")
                .then(|| find_condition_start(&self.text(*b)).map(|s| (i, s)))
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
                let continues = CONDITION_STARTS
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
                    .filter(|(index, _)| matches!(arena[*index].0, Item::Include(_)))
                    .and_then(|(index, parent)| {
                        let Item::Include(id) = &arena[index].0 else {
                            return None;
                        };
                        let id = id.clone();
                        self.inline(&mut arena, &mut roots, index, parent, &id)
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
                },
                Item::Include(id) => Item::Include(id.clone()),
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
        let used: BTreeSet<&String> = self
            .modules
            .values()
            .filter_map(|m| m.table.as_ref())
            .chain(&self.included)
            .collect();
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

        // The modules, and the index by section.
        body.push('\n');
        for (id, module) in &self.modules {
            let entries = module
                .table
                .as_ref()
                .map_or_else(|| "&[]".to_owned(), |t| format!("&{}", entries_name(t)));
            let _ = writeln!(
                body,
                "static {}: Module = Module {{ name: {:?}, section: {:?}, entries: {entries} }};",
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
            "\n/// Every module an IOD uses, sorted by section.\npub(crate) static MODULES: [&Module; {}] = [",
            by_section.len()
        );
        for (_, id) in &by_section {
            let _ = writeln!(body, "    &{},", static_name(id));
        }
        body.push_str("];\n");

        // The IODs.
        let _ = writeln!(
            body,
            "\n/// PS3.3 Annex A (and §F.3), in the standard's order.\npub(crate) static IODS: [Iod; {}] = [",
            self.iods.len()
        );
        for iod in &self.iods {
            let _ = writeln!(
                body,
                "    // Table {}\n    Iod {{ name: {:?}, section: {:?}, modules: &[",
                iod.table_label, iod.name, iod.section
            );
            for row in &iod.rows {
                let usage = match &row.usage {
                    UsageInfo::Mandatory => "Usage::Mandatory".to_owned(),
                    UsageInfo::UserOption => "Usage::UserOption".to_owned(),
                    UsageInfo::Conditional(c) => format!("Usage::Conditional({c:?})"),
                };
                let _ = writeln!(
                    body,
                    "        ModuleUse {{ ie: {:?}, module: &{}, usage: {usage} }},",
                    row.ie,
                    static_name(&row.module)
                );
            }
            body.push_str("    ] },\n");
        }
        body.push_str("];\n");

        // The SOP Classes.
        let _ = writeln!(
            body,
            "\n/// PS3.4 Tables B.5-1, GG.3-1 and I.4-1: SOP Class UID → index into [`IODS`], sorted by UID.\n\
             pub(crate) static SOP_CLASSES: [(&str, u16); {}] = [",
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

        let _ = writeln!(
            out,
            "{}use dcmkit_dictionary::{{tags, uids}};\n\
             \n\
             use crate::AttributeType::{{One, OneC, Three, Two, TwoC}};\n\
             use crate::{{Attribute, Entry, Iod, Macro, Module, ModuleUse, Usage}};",
            if literal_tags {
                "use dcmkit_core::Tag;\n"
            } else {
                ""
            }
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
             Every IOD table, module, row and SOP Class of PS3.3 and PS3.4 {edition} that the generator of\n\
             `iod_tables.rs` could not read cleanly, with what it did instead. Rows are quoted cell by\n\
             cell (`|` between cells), cross-references spelled out, cut at {QUOTE_LIMIT} characters."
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
        Item::Include(id) => {
            let _ = writeln!(out, "{pad}Entry::Include(&{}),", macro_name(id));
        }
        Item::Attribute {
            tag,
            mask,
            kind,
            condition,
            items,
        } => {
            let constant = if *mask == u32::MAX {
                dict.tags.get(tag)
            } else {
                findings.push((
                    Kind::RepeatingGroup,
                    place.to_owned(),
                    crate::codegen::fmt_pattern(*tag, *mask),
                ));
                dict.repeating.get(&(*tag, *mask))
            };
            let tag = if let Some(c) = constant {
                format!("tags::{c}")
            } else {
                findings.push((
                    Kind::TagNotInDictionary,
                    place.to_owned(),
                    crate::codegen::fmt_pattern(*tag, *mask),
                ));
                *literal_tags = true;
                format!("Tag::new(0x{:04X}, 0x{:04X})", tag >> 16, tag & 0xFFFF)
            };
            let condition = condition
                .as_ref()
                .map_or_else(|| "None".to_owned(), |c| format!("Some({c:?})"));
            if items.is_empty() {
                let _ = writeln!(
                    out,
                    "{pad}Entry::Attribute(Attribute {{ tag: {tag}, kind: {kind}, condition: {condition}, items: &[] }}),"
                );
            } else {
                let _ = writeln!(
                    out,
                    "{pad}Entry::Attribute(Attribute {{ tag: {tag}, kind: {kind}, condition: {condition}, items: &["
                );
                for child in items {
                    render_item(out, child, indent + 1, dict, place, findings, literal_tags);
                }
                let _ = writeln!(out, "{pad}] }}),");
            }
        }
    }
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
            Item::Include(id) => out.push(id.clone()),
            Item::Attribute { items, .. } => out.extend(includes(items)),
        }
    }
    out
}

/// Whether a condition stops mid-sentence: at a colon or comma, or after a word that needs more
/// ("is", "if", "and", …). One that merely lacks its full stop ("… is PDR. See Section
/// C.8.8.22.1") is complete; [`Kind::ConditionUnfinished`] lists it.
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

/// Where the condition starts in a paragraph: at the start of a sentence that starts one of
/// [`CONDITION_STARTS`].
fn find_condition_start(paragraph: &str) -> Option<usize> {
    CONDITION_STARTS
        .iter()
        .flat_map(|start| {
            paragraph
                .match_indices(start)
                .map(|(i, _)| i)
                .filter(|&i| i == 0 || paragraph[..i].ends_with(". "))
        })
        .min()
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

fn normalize(raw: &str) -> String {
    raw.replace('\u{200B}', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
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
        Generator, Item, Kind, Table, find_condition_start, grid, ident, is_include, olink_label,
        quote,
    };

    #[test]
    fn finds_conditions_at_the_start_of_a_sentence() {
        assert_eq!(find_condition_start("Required if X is present."), Some(0));
        assert_eq!(
            find_condition_start("The name. Required if X is present."),
            Some(10)
        );
        assert_eq!(
            find_condition_start("Shall be present if Y. May be present otherwise."),
            Some(0)
        );
        assert_eq!(find_condition_start("Not Required here."), None);
        assert_eq!(find_condition_start("The required Value."), None);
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
            row(1, Some(Item::Include("table_10-18".to_owned()))),
            row(0, None),
            row(1, Some(attribute(4, Vec::new()))),
            row(0, Some(Item::Include("table_8.8-1".to_owned()))),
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
                        Item::Include("table_10-18".to_owned()),
                    ]
                ),
                Item::Include("table_8.8-1".to_owned()),
                attribute(5, vec![attribute(6, Vec::new())]),
            ]
        );
        let kinds: Vec<Kind> = generator.findings.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [Kind::UnderDroppedRow, Kind::NestingSkipped]);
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
        let none =
            Document::parse("<td><para>Mutually exclusive with X.</para></td>").expect("XML");
        assert_eq!(generator.condition(none.root_element()), None);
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
                items: vec![attribute(1, vec![Item::Include("table_10-11".to_owned())])],
            },
        );
        let row = |depth: usize, item: Item| (depth, Some(item), String::new());
        let rows = vec![
            row(0, Item::Include("table_M".to_owned())),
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
                        Item::Include("table_10-11".to_owned()),
                        attribute(2, Vec::new()),
                        attribute(3, vec![attribute(4, Vec::new())]),
                    ]
                ),
                attribute(5, Vec::new()),
            ]
        );
        assert!(generator.findings.is_empty(), "{:?}", generator.findings);
    }
}
