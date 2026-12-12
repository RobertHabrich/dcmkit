//! The de-identification tables of `dcmkit-deid`, from PS3.15 (`cargo xtask codegen`).
//!
//! Input: `part15.xml` of the edition directory. Output:
//! `crates/dcmkit-deid/src/generated/profile_tables.rs`, `content_rules.rs` and `safe_private.rs`,
//! and `UNPARSED.md` beside them, with a section per table.
//!
//! - **Action codes** — Table E.1-1a. Its codes must be exactly the ones `dcmkit_deid::Action`
//!   has ([`CODES`]); a new or missing code is an error, since the enum has to change with it.
//! - **Rules** — Table E.1-1 (Application Level Confidentiality Profile Attributes): per row the
//!   attribute name, its tag (one tag, a repeating-group pattern such as `(60xx,3000)`, or the
//!   private attributes), Retd., In Std. Comp. IOD, the action of the Basic Profile, and the
//!   action of each option column that has one. The header must be the expected one
//!   ([`LEADING_HEADER`], [`OPTION_COLUMNS`]); a different header is an error.
//! - **Content rules** — Table E.3.4-1 (§E.3.4, the Clean Structured Content Option): the
//!   concept names of Content Items and their actions; see [`content`].
//! - **Safe private attributes** — Table E.3.10-1 (§E.3.10, the Retain Safe Private Option); see
//!   [`safe_private`].
//!
//! Nothing the generator cannot read cleanly is dropped silently: each such row or cell is a
//! [`Finding`] of `UNPARSED.md`, with what was done instead, and so is every row that is kept but
//! does not match the dictionary (a tag it does not name, a name or retired flag that differs).

mod content;
mod safe_private;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use roxmltree::{Document, Node};

use crate::standard::diff::Record;

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// PS3.15 Table E.1-1, the attributes and their actions.
const TABLE: &str = "table_E.1-1";
/// PS3.15 Table E.1-1a, the action codes.
const CODES_TABLE: &str = "table_E.1-1a";
/// The first five columns of Table E.1-1 (an `olink` reads as its target document).
const LEADING_HEADER: [&str; 5] = [
    "Attribute Name",
    "Tag",
    "Retd. (from PS3.6)",
    "In Std. Comp. IOD (from PS3.3)",
    "Basic Prof.",
];
/// The option columns of Table E.1-1 in order, each with its `dcmkit_deid::ProfileOption`
/// variant (PS3.15 §E.3).
const OPTION_COLUMNS: [(&str, &str); 10] = [
    ("Rtn. Safe Priv. Opt.", "RetainSafePrivate"),
    ("Rtn. UIDs Opt.", "RetainUids"),
    ("Rtn. Dev. Id. Opt.", "RetainDeviceIdentity"),
    ("Rtn. Inst. Id. Opt.", "RetainInstitutionIdentity"),
    ("Rtn. Pat. Chars. Opt.", "RetainPatientCharacteristics"),
    ("Rtn. Long. Full Dates Opt.", "RetainLongitudinalFullDates"),
    (
        "Rtn. Long. Modif. Dates Opt.",
        "RetainLongitudinalModifiedDates",
    ),
    ("Clean Desc. Opt.", "CleanDescriptors"),
    ("Clean Struct. Cont. Opt.", "CleanStructuredContent"),
    ("Clean Graph. Opt.", "CleanGraphics"),
];
/// The action codes of Table E.1-1a, each with its `dcmkit_deid::Action` variant.
const CODES: [(&str, &str); 11] = [
    ("D", "Dummy"),
    ("Z", "Zero"),
    ("X", "Remove"),
    ("K", "Keep"),
    ("C", "Clean"),
    ("U", "Uid"),
    ("Z/D", "ZeroOrDummy"),
    ("X/Z", "RemoveOrZero"),
    ("X/D", "RemoveOrDummy"),
    ("X/Z/D", "RemoveOrZeroOrDummy"),
    ("X/Z/U*", "RemoveOrZeroOrUid"),
];
/// How Table E.1-1 writes the row of the private attributes (PS3.5 §7.8).
const PRIVATE_TAG: &str = "(gggg,eeee) where gggg is odd";
/// A finding's row is cut to this many characters in `UNPARSED.md`.
const QUOTE_LIMIT: usize = 140;

/// What the generator needs of the dictionary, to name tags by their constants and to compare
/// the table with it.
pub(crate) struct Dictionary {
    /// Literal tag → its entry.
    pub tags: HashMap<u32, DictEntry>,
    /// Repeating-group tag (placeholders zero) and mask → its entry.
    pub repeating: HashMap<(u32, u32), DictEntry>,
}

/// One dictionary entry, as the generator needs it.
pub(crate) struct DictEntry {
    /// The `tags::` constant name; empty for an entry without a keyword.
    pub constant: String,
    /// The name, e.g. `Patient's Name`.
    pub name: String,
    pub retired: bool,
}

/// The generated files.
pub(crate) struct Output {
    /// `profile_tables.rs`.
    pub tables: String,
    /// `content_rules.rs`.
    pub content_rules: String,
    /// `safe_private.rs`.
    pub safe_private: String,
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
    let Tables {
        rules: generator,
        content,
        safe,
    } = read_tables(edition_dir, edition, dict)?;
    let tables = generator.render_tables(edition, dict)?;
    let content_rules = content.render(edition);
    let safe_private = safe.render(edition)?;

    let mut report = render_report_head(edition);
    generator.render_report(&mut report);
    content.render_report(&mut report);
    safe.render_report(&mut report);
    let summary = format!(
        "{} de-identification rules, {} content rules and {} safe private attributes; {} \
         finding(s) in UNPARSED.md",
        generator.rules.len(),
        content.rules.len(),
        safe.rows.len(),
        generator.findings.len() + content.findings.len() + safe.findings.len()
    );
    Ok(Output {
        tables,
        content_rules,
        safe_private,
        report,
        summary,
    })
}

/// What `standard diff` compares of PS3.15 Annex E, read as [`render`] reads it.
pub(crate) struct Records {
    /// Table E.1-1: per row its name, flags and actions; a changed action is a behavior change
    /// (ADR 0004).
    pub rules: Vec<Record>,
    /// Table E.3.4-1: per row its meaning, flags and actions; likewise.
    pub content: Vec<Record>,
    /// Table E.3.10-1: per row its VR, VM and meaning.
    pub safe_private: Vec<Record>,
}

/// Reads the tables of PS3.15 Annex E of `edition_dir` and returns what `standard diff`
/// compares of them.
pub(crate) fn records(
    edition_dir: &Path,
    edition: &str,
    dict: &Dictionary,
) -> Result<Records, String> {
    let tables = read_tables(edition_dir, edition, dict)?;
    Ok(Records {
        rules: tables.rules.records(),
        content: tables.content.records(),
        safe_private: tables.safe.records(),
    })
}

/// The three tables, read.
struct Tables {
    rules: Generator,
    content: content::Generator,
    safe: safe_private::Generator,
}

/// Reads Tables E.1-1, E.3.4-1 and E.3.10-1 of `part15.xml` of `edition_dir`, after checking its
/// edition and Table E.1-1a.
fn read_tables(edition_dir: &Path, edition: &str, dict: &Dictionary) -> Result<Tables, String> {
    let path = edition_dir.join("part15.xml");
    let xml = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc = Document::parse(&xml).map_err(|e| format!("{}: {e}", path.display()))?;
    let subtitle = doc
        .descendants()
        .find(|n| n.has_tag_name("subtitle"))
        .map(cell_text)
        .ok_or("part15.xml: no <subtitle>")?;
    if !subtitle.contains(edition) {
        return Err(format!(
            "part15.xml: edition mismatch: directory says {edition:?} but the subtitle is \
             {subtitle:?}"
        ));
    }
    check_codes(&find_table(&doc, CODES_TABLE)?)?;
    let table = find_table(&doc, TABLE)?;
    check_header(&header(table))?;
    let mut generator = Generator::default();
    for row in rows(table) {
        generator.read_row(&row, dict);
    }
    generator.check_unique();

    let content_table = find_table(&doc, content::TABLE)?;
    let columns = content::check_header(&header(content_table))?;
    let mut content = content::Generator::default();
    for row in rows(content_table) {
        content.read_row(&row, &columns);
    }
    content.check_unique();

    let safe_table = find_table(&doc, safe_private::TABLE)?;
    safe_private::check_header(&header(safe_table))?;
    let mut safe = safe_private::Generator::default();
    for row in rows(safe_table) {
        safe.read_row(&row);
    }
    safe.check_unique();
    Ok(Tables {
        rules: generator,
        content,
        safe,
    })
}

/// The code of Table E.1-1a whose `dcmkit_deid::Action` variant is `variant`.
fn code_of(variant: &str) -> &'static str {
    CODES
        .iter()
        .find(|(_, v)| *v == variant)
        .map_or("", |(code, _)| *code)
}

/// Adds to `record` the Basic Profile's action and each option column's, by the column's name,
/// as codes of Table E.1-1a (empty for an option without one): each a behavior field.
fn action_fields(record: Record, basic: &str, options: &[(&'static str, &'static str)]) -> Record {
    let record = record.behavior_field(LEADING_HEADER[4], code_of(basic));
    OPTION_COLUMNS
        .iter()
        .fold(record, |record, (column, option)| {
            let code = options
                .iter()
                .find(|(o, _)| o == option)
                .map_or("", |(_, action)| code_of(action));
            record.behavior_field(column, code)
        })
}

fn y_n(flag: bool) -> &'static str {
    if flag { "Y" } else { "N" }
}

// ---- Reading the tables ---------------------------------------------------------------------

fn find_table<'a, 'input>(doc: &'a Document<'input>, id: &str) -> Result<Node<'a, 'input>, String> {
    doc.descendants()
        .find(|n| n.has_tag_name("table") && n.attribute((XML_NS, "id")) == Some(id))
        .ok_or_else(|| format!("part15.xml: table {id} not found"))
}

/// The header cells of a table (its first `<thead>` row).
pub(crate) fn header(table: Node<'_, '_>) -> Vec<String> {
    table
        .descendants()
        .find(|n| n.has_tag_name("thead"))
        .and_then(|head| head.children().find(|n| n.has_tag_name("tr")))
        .map(|tr| {
            tr.children()
                .filter(|n| n.has_tag_name("th"))
                .map(cell_text)
                .collect()
        })
        .unwrap_or_default()
}

/// One body row: its cells' texts, and whether a cell spans rows or columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) cells: Vec<String>,
    pub(crate) spans: bool,
}

/// The body rows of a table.
pub(crate) fn rows(table: Node<'_, '_>) -> Vec<Row> {
    table
        .children()
        .filter(|n| n.has_tag_name("tbody"))
        .flat_map(|body| body.children().filter(|n| n.has_tag_name("tr")))
        .map(|tr| {
            let cells: Vec<Node<'_, '_>> = tr.children().filter(|n| n.has_tag_name("td")).collect();
            let spans = cells.iter().any(|cell| {
                ["rowspan", "colspan"]
                    .iter()
                    .any(|name| cell.attribute(*name).is_some_and(|v| v != "1"))
            });
            Row {
                cells: cells.into_iter().map(cell_text).collect(),
                spans,
            }
        })
        .collect()
}

/// All text under `node`, an `olink` read as the document it targets ("PS3.6"), with the
/// standard's zero-width spaces removed and whitespace collapsed.
pub(crate) fn cell_text(node: Node<'_, '_>) -> String {
    let mut raw = String::new();
    for n in node.descendants() {
        if n.is_text() {
            raw.push_str(n.text().unwrap_or_default());
        } else if n.has_tag_name("olink") {
            raw.push_str(n.attribute("targetdoc").unwrap_or_default());
        }
    }
    normalize(&raw)
}

fn normalize(raw: &str) -> String {
    raw.replace('\u{200B}', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Table E.1-1a must define exactly the codes of [`CODES`].
fn check_codes(table: &Node<'_, '_>) -> Result<(), String> {
    let mut found: Vec<String> = rows(*table)
        .into_iter()
        .filter_map(|row| row.cells.into_iter().next())
        .collect();
    let mut expected: Vec<String> = CODES.iter().map(|(code, _)| (*code).to_owned()).collect();
    found.sort();
    expected.sort();
    if found == expected {
        Ok(())
    } else {
        Err(format!(
            "part15.xml: Table E.1-1a defines the action codes {found:?}, but \
             dcmkit_deid::Action has {expected:?}; update CODES and the enum"
        ))
    }
}

/// Table E.1-1's header must be [`LEADING_HEADER`] and the [`OPTION_COLUMNS`], in that order.
fn check_header(header: &[String]) -> Result<(), String> {
    let expected: Vec<&str> = LEADING_HEADER
        .iter()
        .copied()
        .chain(OPTION_COLUMNS.iter().map(|(column, _)| *column))
        .collect();
    if header
        .iter()
        .map(String::as_str)
        .eq(expected.iter().copied())
    {
        Ok(())
    } else {
        Err(format!(
            "part15.xml: Table E.1-1 has the columns {header:?}, expected {expected:?}; update \
             the generator and dcmkit_deid::ProfileOption"
        ))
    }
}

/// The `dcmkit_deid::Action` variant of a code of Table E.1-1a.
fn action(code: &str) -> Option<&'static str> {
    CODES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, variant)| *variant)
}

fn yes_no(text: &str) -> Option<bool> {
    match text {
        "Y" => Some(true),
        "N" => Some(false),
        _ => None,
    }
}

// ---- The model the generator builds ---------------------------------------------------------

/// What a rule applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Tag(u32),
    /// A repeating-group pattern: the tag with its placeholder digits zero, and the mask of its
    /// significant digits.
    Masked(u32, u32),
    Private,
}

/// One row of Table E.1-1, as generated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    name: String,
    target: Target,
    retired: bool,
    in_iod: bool,
    /// The `Action` variant.
    basic: &'static str,
    /// `(ProfileOption variant, Action variant)` in column order.
    options: Vec<(&'static str, &'static str)>,
    /// The row as written, for findings.
    quoted: String,
}

/// Something the generator could not read cleanly, of a table whose kinds of findings are `K`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding<K> {
    pub(crate) kind: K,
    /// The row, quoted.
    pub(crate) what: String,
}

/// The kinds of findings of one table, ordered as `UNPARSED.md` lists them.
pub(crate) trait FindingKind: Copy + Ord {
    /// Whether the row is left out of the tables (rather than kept, perhaps simplified).
    fn dropped(self) -> bool;
    /// The heading of the kind in `UNPARSED.md`, which says what was done.
    fn title(self) -> &'static str;
}

/// The kinds of findings of Table E.1-1, in the order `UNPARSED.md` lists them. Each says what
/// was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    RowShape,
    RowTag,
    RowOddGroup,
    RowFlag,
    RowBasic,
    Duplicate,
    OptionCode,
    Pattern,
    TagNotInDictionary,
    NameDiffers,
    RetiredDiffers,
}

impl FindingKind for Kind {
    fn dropped(self) -> bool {
        self <= Kind::Duplicate
    }

    fn title(self) -> &'static str {
        match self {
            Kind::RowShape => {
                "Rows that do not have the table's 15 cells, or have a cell spanning rows or \
                 columns: left out"
            }
            Kind::RowTag => {
                "Rows whose Tag is neither a tag, a repeating-group pattern nor the private \
                 attributes: left out"
            }
            Kind::RowOddGroup => {
                "Rows whose Tag is a single tag of an odd (private) group: left out, the private \
                 attributes' row covers them"
            }
            Kind::RowFlag => "Rows whose Retd. or In Std. Comp. IOD is not Y or N: left out",
            Kind::RowBasic => {
                "Rows whose Basic Profile action is not a code of Table E.1-1a: left out"
            }
            Kind::Duplicate => "Rows whose Tag an earlier row already has: the first row is kept",
            Kind::OptionCode => {
                "Option cells that are not a code of Table E.1-1a: the row is kept without that \
                 option's action"
            }
            Kind::Pattern => {
                "Rows whose Tag is not one tag: kept as a repeating-group pattern (`xx` in the \
                 tag) or as the private attributes (any odd group)"
            }
            Kind::TagNotInDictionary => {
                "Tags the dictionary has no constant for (such as the command elements of PS3.7, \
                 which PS3.6 does not list): kept as a literal tag"
            }
            Kind::NameDiffers => {
                "Attribute names that differ from the dictionary's (PS3.6): kept as Table E.1-1 \
                 has them"
            }
            Kind::RetiredDiffers => {
                "Retd. flags that differ from the dictionary's (PS3.6): kept as Table E.1-1 has \
                 them"
            }
        }
    }
}

#[derive(Default)]
struct Generator {
    rules: Vec<Rule>,
    findings: Vec<Finding<Kind>>,
}

impl Generator {
    fn finding(&mut self, kind: Kind, what: String) {
        self.findings.push(Finding { kind, what });
    }

    /// Reads one body row of Table E.1-1 into a rule, or a finding.
    fn read_row(&mut self, row: &Row, dict: &Dictionary) {
        let quoted = quote(&row.cells.join(" | "));
        let cells: &[String; 15] = match row.cells.as_slice().try_into() {
            Ok(cells) if !row.spans => cells,
            _ => return self.finding(Kind::RowShape, quoted),
        };
        let [name, tag, retired, in_iod, basic, options @ ..] = cells;
        let target = if tag == PRIVATE_TAG {
            Target::Private
        } else {
            match crate::codegen::parse_tag(tag) {
                Some((value, u32::MAX)) => Target::Tag(value),
                Some((value, mask)) => Target::Masked(value, mask),
                None => return self.finding(Kind::RowTag, quoted),
            }
        };
        if let Target::Tag(value) | Target::Masked(value, _) = target
            && (value >> 16) & 1 == 1
        {
            return self.finding(Kind::RowOddGroup, quoted);
        }
        let (Some(retired), Some(in_iod)) = (yes_no(retired), yes_no(in_iod)) else {
            return self.finding(Kind::RowFlag, quoted);
        };
        let Some(basic) = action(basic) else {
            return self.finding(Kind::RowBasic, quoted);
        };
        let mut actions = Vec::new();
        for ((column, option), code) in OPTION_COLUMNS.iter().zip(options) {
            if code.is_empty() {
                continue;
            }
            match action(code) {
                Some(action) => actions.push((*option, action)),
                None => self.finding(
                    Kind::OptionCode,
                    format!("{quoted} (column {column}: {code:?})"),
                ),
            }
        }
        let known = match target {
            Target::Tag(value) => dict.tags.get(&value),
            Target::Masked(value, mask) => dict.repeating.get(&(value, mask)),
            Target::Private => None,
        };
        match (target, known) {
            (Target::Private | Target::Masked(..), _) => {
                self.finding(Kind::Pattern, quoted.clone());
            }
            (Target::Tag(_), None) => self.finding(Kind::TagNotInDictionary, quoted.clone()),
            (Target::Tag(_), Some(_)) => {}
        }
        if let Some(entry) = known {
            if entry.constant.is_empty() {
                self.finding(Kind::TagNotInDictionary, quoted.clone());
            }
            if !same_name(&entry.name, name) {
                self.finding(
                    Kind::NameDiffers,
                    format!("{name} {tag}: PS3.6 has {:?}", entry.name),
                );
            }
            if entry.retired != retired {
                self.finding(
                    Kind::RetiredDiffers,
                    format!(
                        "{name} {tag}: Retd. {}, PS3.6 {}",
                        if retired { "Y" } else { "N" },
                        if entry.retired {
                            "retired"
                        } else {
                            "not retired"
                        }
                    ),
                );
            }
        }
        self.rules.push(Rule {
            name: name.clone(),
            target,
            retired,
            in_iod,
            basic,
            options: actions,
            quoted,
        });
    }

    /// The records of [`Records::rules`], in the table's order.
    fn records(&self) -> Vec<Record> {
        self.rules
            .iter()
            .map(|rule| {
                let key = match rule.target {
                    Target::Tag(tag) => crate::codegen::fmt_pattern(tag, u32::MAX),
                    Target::Masked(tag, mask) => crate::codegen::fmt_pattern(tag, mask),
                    Target::Private => PRIVATE_TAG.to_owned(),
                };
                let record = Record::new(&key, format!("{key} {}", rule.name))
                    .retired(rule.retired)
                    .field("name", &rule.name)
                    .field(LEADING_HEADER[3], y_n(rule.in_iod));
                action_fields(record, rule.basic, &rule.options)
            })
            .collect()
    }

    /// Leaves out every rule whose target an earlier rule already has.
    fn check_unique(&mut self) {
        let mut seen = BTreeMap::new();
        let mut kept = Vec::with_capacity(self.rules.len());
        for rule in std::mem::take(&mut self.rules) {
            if seen.insert(rule.target, ()).is_some() {
                self.finding(Kind::Duplicate, rule.quoted.clone());
            } else {
                kept.push(rule);
            }
        }
        self.rules = kept;
    }

    fn render_tables(&self, edition: &str, dict: &Dictionary) -> Result<String, String> {
        let count = self.rules.len();
        if u16::try_from(count).is_err() {
            return Err(format!("{count} rules do not fit the u16 index"));
        }
        let mut used_actions: Vec<&str> = self
            .rules
            .iter()
            .flat_map(|r| std::iter::once(r.basic).chain(r.options.iter().map(|(_, a)| *a)))
            .collect();
        let mut used_options: Vec<&str> = self
            .rules
            .iter()
            .flat_map(|r| r.options.iter().map(|(o, _)| *o))
            .collect();
        used_actions.sort_unstable();
        used_actions.dedup();
        used_options.sort_unstable();
        used_options.dedup();

        let mut out = String::new();
        let _ = writeln!(
            out,
            "// @generated by `cargo xtask codegen` from standard/{edition}/part15.xml (DICOM PS3.15 {edition}).\n\
             // Do not edit; regenerate instead. What was not read cleanly is in UNPARSED.md.\n\n\
             use dcmkit_core::Tag;\n\
             use dcmkit_dictionary::tags;\n\n\
             use crate::Action::{{{}}};\n\
             use crate::ProfileOption::{{{}}};\n\
             use crate::{{Rule, Target}};\n",
            used_actions.join(", "),
            used_options.join(", "),
        );
        let _ = writeln!(
            out,
            "/// PS3.15 Table E.1-1 \"Application Level Confidentiality Profile Attributes\", in \
             the standard's order.\npub(crate) static RULES: [Rule; {count}] = ["
        );
        for rule in &self.rules {
            let options: Vec<String> = rule
                .options
                .iter()
                .map(|(option, action)| format!("({option}, {action})"))
                .collect();
            let _ = writeln!(
                out,
                "    Rule {{ name: {:?}, target: {}, retired: {}, in_standard_composite_iod: {}, \
                 basic: {}, options: &[{}] }},",
                rule.name,
                target_expr(rule.target, dict),
                rule.retired,
                rule.in_iod,
                rule.basic,
                options.join(", ")
            );
        }
        let _ = writeln!(out, "];");

        let mut tagged: Vec<(u32, usize)> = self
            .rules
            .iter()
            .enumerate()
            .filter_map(|(i, r)| match r.target {
                Target::Tag(value) => Some((value, i)),
                _ => None,
            })
            .collect();
        tagged.sort_unstable();
        let _ = writeln!(
            out,
            "\n/// The rules of a single tag, sorted by tag: the tag and the rule's index in \
             [`RULES`].\npub(crate) static BY_TAG: [(Tag, u16); {}] = [",
            tagged.len()
        );
        for (value, i) in &tagged {
            let _ = writeln!(out, "    ({}, {i}),", tag_expr(*value, dict));
        }
        let _ = writeln!(out, "];");

        let patterns: Vec<String> = self
            .rules
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r.target, Target::Masked(..)))
            .map(|(i, _)| i.to_string())
            .collect();
        let _ = writeln!(
            out,
            "\n/// The indices in [`RULES`] of the repeating-group rules, in the standard's order.\n\
             pub(crate) static PATTERNS: [u16; {}] = [{}];",
            patterns.len(),
            patterns.join(", ")
        );
        let private = self
            .rules
            .iter()
            .position(|r| r.target == Target::Private)
            .map_or_else(|| "None".to_owned(), |i| format!("Some({i})"));
        let _ = writeln!(
            out,
            "\n/// The index in [`RULES`] of the rule of the private attributes.\n\
             pub(crate) const PRIVATE: Option<u16> = {private};"
        );
        Ok(out)
    }

    /// Appends the section of Table E.1-1 to `UNPARSED.md`.
    fn render_report(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "\n## Table E.1-1, `profile_tables.rs`\n\n\
             Every row of Table E.1-1 \"Application Level Confidentiality Profile Attributes\" that\n\
             could not be read cleanly, or that does not match the dictionary."
        );
        render_findings(out, &self.findings);
    }
}

/// The head of `UNPARSED.md`, which the section of each table follows.
fn render_report_head(edition: &str) -> String {
    format!(
        "<!-- @generated by `cargo xtask codegen` from standard/{edition}/part15.xml. \
         Do not edit; regenerate instead. -->\n\n\
         # What the de-identification tables leave out or simplify\n\n\
         The rows of the PS3.15 {edition} tables that the generator could not read cleanly, with\n\
         what it did instead, one section per table and generated file. Rows are quoted cell by\n\
         cell (`|` between cells), cut at {QUOTE_LIMIT} characters.\n"
    )
}

/// Appends a table's findings to `UNPARSED.md`: those left out, then those kept, each grouped by
/// kind in the kinds' order.
pub(crate) fn render_findings<K: FindingKind>(out: &mut String, findings: &[Finding<K>]) {
    let mut kinds: Vec<K> = findings.iter().map(|f| f.kind).collect();
    kinds.sort_unstable();
    kinds.dedup();
    for (heading, dropped) in [("Left out", true), ("Kept", false)] {
        let count = findings
            .iter()
            .filter(|f| f.kind.dropped() == dropped)
            .count();
        let _ = writeln!(out, "\n### {heading} ({count})");
        for kind in kinds.iter().filter(|k| k.dropped() == dropped) {
            let of_kind: Vec<&Finding<K>> = findings.iter().filter(|f| f.kind == *kind).collect();
            let _ = writeln!(
                out,
                "\n#### {} ({})\n\n| Row |\n|---|",
                kind.title(),
                of_kind.len()
            );
            for f in of_kind {
                let _ = writeln!(out, "| {} |", escape(&f.what));
            }
        }
    }
}

/// Whether the table's name of an attribute is the dictionary's, but for case, the curly
/// apostrophe and white space (the two spell some names differently only in those).
fn same_name(dictionary: &str, table: &str) -> bool {
    let fold = |s: &str| -> String {
        s.replace('\u{2019}', "'")
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect()
    };
    fold(dictionary) == fold(table)
}

/// The Rust expression of a target.
fn target_expr(target: Target, dict: &Dictionary) -> String {
    match target {
        Target::Tag(value) => format!("Target::Tag({})", tag_expr(value, dict)),
        Target::Masked(value, mask) => {
            let tag = match dict.repeating.get(&(value, mask)) {
                Some(entry) if !entry.constant.is_empty() => format!("tags::{}", entry.constant),
                _ => literal(value),
            };
            format!(
                "Target::Masked {{ tag: {tag}, mask: {:#06X}_{:04X} }}",
                mask >> 16,
                mask & 0xFFFF
            )
        }
        Target::Private => "Target::Private".to_owned(),
    }
}

/// `tags::CONSTANT`, or `Tag::new(…)` for a tag the dictionary has no constant for.
fn tag_expr(value: u32, dict: &Dictionary) -> String {
    match dict.tags.get(&value) {
        Some(entry) if !entry.constant.is_empty() => format!("tags::{}", entry.constant),
        _ => literal(value),
    }
}

fn literal(value: u32) -> String {
    format!("Tag::new({:#06X}, {:#06X})", value >> 16, value & 0xFFFF)
}

pub(crate) fn quote(text: &str) -> String {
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
    use std::collections::HashMap;

    use roxmltree::Document;

    use super::{
        CODES_TABLE, DictEntry, Dictionary, Generator, Kind, Row, TABLE, Target, action, cell_text,
        check_codes, check_header, find_table, header, render_report_head, rows, same_name,
        target_expr,
    };

    /// A dictionary that knows Accession Number, Overlay Data and a retired Curve Data element.
    fn dictionary() -> Dictionary {
        let entry = |constant: &str, name: &str, retired| DictEntry {
            constant: constant.to_owned(),
            name: name.to_owned(),
            retired,
        };
        Dictionary {
            tags: HashMap::from([(
                0x0008_0050,
                entry("ACCESSION_NUMBER", "Accession Number", false),
            )]),
            repeating: HashMap::from([(
                (0x6000_3000, 0xFF00_FFFF),
                entry("OVERLAY_DATA", "Overlay Data", false),
            )]),
        }
    }

    fn row(cells: &[&str]) -> Row {
        let mut cells: Vec<String> = cells.iter().map(|c| (*c).to_owned()).collect();
        cells.resize(15, String::new());
        Row {
            cells,
            spans: false,
        }
    }

    #[test]
    fn the_report_head_names_the_edition() {
        let head = render_report_head("2026c");
        assert!(head.starts_with("<!-- @generated"), "{head}");
        assert!(head.contains("PS3.15 2026c tables"), "{head}");
    }

    fn kinds(generator: &Generator) -> Vec<Kind> {
        generator.findings.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn reads_a_row_with_options() {
        let mut g = Generator::default();
        let mut r = row(&["Accession Number", "(0008,0050)", "N", "Y", "Z"]);
        r.cells[6] = "K".to_owned();
        r.cells[13] = "C".to_owned();
        g.read_row(&r, &dictionary());
        assert_eq!(kinds(&g), []);
        let rule = &g.rules[0];
        assert_eq!(rule.target, Target::Tag(0x0008_0050));
        assert!(!rule.retired && rule.in_iod);
        assert_eq!(rule.basic, "Zero");
        assert_eq!(
            rule.options,
            [("RetainUids", "Keep"), ("CleanStructuredContent", "Clean")]
        );
    }

    #[test]
    fn reads_patterns_and_the_private_attributes() {
        let mut g = Generator::default();
        let dict = dictionary();
        g.read_row(&row(&["Overlay Data", "(60xx,3000)", "N", "Y", "X"]), &dict);
        g.read_row(&row(&["Curve Data", "(50xx,xxxx)", "Y", "N", "X"]), &dict);
        g.read_row(
            &row(&[
                "Private Attributes",
                "(gggg,eeee) where gggg is odd",
                "N",
                "N",
                "X",
            ]),
            &dict,
        );
        let targets: Vec<Target> = g.rules.iter().map(|r| r.target).collect();
        assert_eq!(
            targets,
            [
                Target::Masked(0x6000_3000, 0xFF00_FFFF),
                Target::Masked(0x5000_0000, 0xFF00_0000),
                Target::Private
            ]
        );
        assert_eq!(kinds(&g), [Kind::Pattern; 3]);
        assert_eq!(
            target_expr(targets[0], &dict),
            "Target::Masked { tag: tags::OVERLAY_DATA, mask: 0xFF00_FFFF }"
        );
        assert_eq!(
            target_expr(targets[1], &dict),
            "Target::Masked { tag: Tag::new(0x5000, 0x0000), mask: 0xFF00_0000 }"
        );
    }

    #[test]
    fn leaves_out_rows_it_cannot_read() {
        let mut g = Generator::default();
        let dict = dictionary();
        let short = Row {
            cells: vec!["Short".to_owned(); 4],
            spans: false,
        };
        g.read_row(&short, &dict);
        g.read_row(&row(&["Bad Tag", "(0008,005)", "N", "Y", "X"]), &dict);
        g.read_row(&row(&["Odd", "(0009,0010)", "N", "Y", "X"]), &dict);
        g.read_row(&row(&["Flag", "(0008,0050)", "?", "Y", "X"]), &dict);
        g.read_row(&row(&["Basic", "(0008,0050)", "N", "Y", "Q"]), &dict);
        let mut spanning = row(&["Span", "(0008,0050)", "N", "Y", "X"]);
        spanning.spans = true;
        g.read_row(&spanning, &dict);
        assert!(g.rules.is_empty());
        assert_eq!(
            kinds(&g),
            [
                Kind::RowShape,
                Kind::RowTag,
                Kind::RowOddGroup,
                Kind::RowFlag,
                Kind::RowBasic,
                Kind::RowShape
            ]
        );
    }

    #[test]
    fn keeps_rows_with_a_bad_option_or_that_differ_from_the_dictionary() {
        let mut g = Generator::default();
        let dict = dictionary();
        let mut r = row(&["Accession No.", "(0008,0050)", "Y", "Y", "Z"]);
        r.cells[5] = "K?".to_owned();
        g.read_row(&r, &dict);
        g.read_row(&row(&["Unknown", "(0011,0010)", "N", "N", "X"]), &dict);
        g.read_row(&row(&["Unknown", "(0012,0010)", "N", "N", "X"]), &dict);
        assert_eq!(g.rules.len(), 2);
        assert!(g.rules[0].options.is_empty());
        assert_eq!(
            kinds(&g),
            [
                Kind::OptionCode,
                Kind::NameDiffers,
                Kind::RetiredDiffers,
                Kind::RowOddGroup,
                Kind::TagNotInDictionary
            ]
        );
    }

    #[test]
    fn keeps_the_first_of_two_rows_with_one_tag() {
        let mut g = Generator::default();
        let dict = dictionary();
        g.read_row(
            &row(&["Accession Number", "(0008,0050)", "N", "Y", "Z"]),
            &dict,
        );
        g.read_row(
            &row(&["Accession Number", "(0008,0050)", "N", "Y", "X"]),
            &dict,
        );
        g.check_unique();
        assert_eq!(g.rules.len(), 1);
        assert_eq!(g.rules[0].basic, "Zero");
        assert_eq!(kinds(&g), [Kind::Duplicate]);
        let mut report = String::new();
        g.render_report(&mut report);
        assert!(report.contains("\n### Left out (1)\n"), "{report}");
        assert!(report.contains("\n### Kept (0)\n"), "{report}");
        assert!(
            report.contains("| Accession Number \\| (0008,0050)"),
            "{report}"
        );
    }

    #[test]
    fn maps_every_code() {
        assert_eq!(action("X/Z/U*"), Some("RemoveOrZeroOrUid"));
        assert_eq!(action("K"), Some("Keep"));
        assert_eq!(action("X/U"), None);
        assert_eq!(action(""), None);
    }

    #[test]
    fn names_compare_but_for_case_apostrophes_and_spaces() {
        assert!(same_name("Patient's Name", "Patient\u{2019}s name"));
        assert!(same_name(
            "Referenced SOP Instance UID",
            "Referenced SOPInstance UID"
        ));
        assert!(!same_name("Patient's Name", "Patient Name"));
    }

    /// A Table E.1-1 and E.1-1a of the given header and codes.
    fn document(header_cells: &[&str], codes: &[&str]) -> String {
        let ths: String = header_cells
            .iter()
            .map(|h| format!("<th><para><emphasis>{h}</emphasis></para></th>"))
            .collect();
        let code_rows: String = codes
            .iter()
            .map(|c| format!("<tr><td><para>{c}</para></td><td><para>meaning</para></td></tr>"))
            .collect();
        format!(
            "<book xmlns:xml=\"http://www.w3.org/XML/1998/namespace\">\
             <table xml:id=\"table_E.1-1a\"><tbody>{code_rows}</tbody></table>\
             <table xml:id=\"table_E.1-1\"><thead><tr>{ths}</tr></thead><tbody>\
             <tr><td><para>Accession\u{200B} Number</para></td><td rowspan=\"2\"/></tr>\
             </tbody></table></book>"
        )
    }

    const GOOD_HEADER: [&str; 15] = [
        "Attribute Name",
        "Tag",
        "Retd. (from <olink targetdoc=\"PS3.6\"/>)",
        "In Std. Comp. IOD (from <olink targetdoc=\"PS3.3\"/>)",
        "Basic Prof.",
        "Rtn. Safe Priv. Opt.",
        "Rtn. UIDs Opt.",
        "Rtn. Dev. Id. Opt.",
        "Rtn. Inst. Id. Opt.",
        "Rtn. Pat. Chars. Opt.",
        "Rtn. Long. Full Dates Opt.",
        "Rtn. Long. Modif. Dates Opt.",
        "Clean Desc. Opt.",
        "Clean Struct. Cont. Opt.",
        "Clean Graph. Opt.",
    ];
    const GOOD_CODES: [&str; 11] = [
        "D", "Z", "X", "K", "C", "U", "Z/D", "X/Z", "X/D", "X/Z/D", "X/Z/U*",
    ];

    #[test]
    fn checks_the_header_and_the_codes() {
        let xml = document(&GOOD_HEADER, &GOOD_CODES);
        let doc = Document::parse(&xml).unwrap();
        let table = find_table(&doc, TABLE).unwrap();
        assert_eq!(check_header(&header(table)), Ok(()));
        assert_eq!(check_codes(&find_table(&doc, CODES_TABLE).unwrap()), Ok(()));
        let body = rows(table);
        assert_eq!(body[0].cells[0], "Accession Number");
        assert!(body[0].spans);

        let mut swapped = GOOD_HEADER;
        swapped.swap(10, 11);
        let xml = document(&swapped, &GOOD_CODES[1..]);
        let doc = Document::parse(&xml).unwrap();
        assert!(check_header(&header(find_table(&doc, TABLE).unwrap())).is_err());
        assert!(check_codes(&find_table(&doc, CODES_TABLE).unwrap()).is_err());
        assert!(check_header(&header(find_table(&doc, TABLE).unwrap())[..14]).is_err());
        assert!(find_table(&doc, "table_E.1-2").is_err());
    }

    #[test]
    fn reads_an_olink_as_its_document() {
        let doc =
            Document::parse("<p>Retd. (from <olink targetdoc=\"PS3.6\"/>)\u{200B}  </p>").unwrap();
        assert_eq!(cell_text(doc.root_element()), "Retd. (from PS3.6)");
    }
}
