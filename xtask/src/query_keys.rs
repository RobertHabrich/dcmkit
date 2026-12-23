//! The keys of the Query/Retrieve Information Models of `dcmkit::iod`'s `query` module, from PS3.4
//! (`cargo xtask codegen`).
//!
//! Input: the tables of PS3.4 §C.6 (`part04.xml`) that list the Unique, Required and Optional
//! Keys of each level ([`LEVELS`]): Tables C.6-1 to C.6-4 of the Patient Root model and Table
//! C.6-5 of the study level of the Study Root model, whose series and image levels are "the
//! same as" those of Patient Root. The sections of those two levels must say so by a reference
//! to the sections that hold Tables C.6-3 and C.6-4; that is checked, not assumed. The rows
//! "Include Table C.6-2a/b …" are expanded in place from those tables ([`MACROS`]).
//!
//! Output: `crates/dcmkit/src/iod/generated/query_tables.rs`: one static per table, and
//! `LEVEL_KEYS`, one `LevelKeys` per level of each model.
//!
//! Each row is `Attribute Name | Tag | Type` (`Usage` in the included tables), its nesting the
//! count of `>` before the name; the Type is `U`, `R`, `O`, or `OC - <condition>` (an Optional
//! Key, the condition not kept). The last row of a level's table, "All other Attributes at …
//! Level", names no tag and is skipped. Any other row, an unknown Type, a tag the dictionary does
//! not name, a nesting that skips a level, and a tag that is a top-level key of two levels of a
//! model are errors.

use std::collections::HashMap;
use std::fmt::Write as _;

use roxmltree::{Document, Node};

use crate::deid::cell_text;
use crate::standard::diff::Record;

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// Each level of each model: the `Model` and `Level` variants, the table that lists its keys, and
/// the section that defines them, which holds that table or refers to the section that does.
pub(crate) const LEVELS: [(&str, &str, &str, &str); 7] = [
    ("PatientRoot", "Patient", "C.6-1", "C.6.1.1.2"),
    ("PatientRoot", "Study", "C.6-2", "C.6.1.1.3"),
    ("PatientRoot", "Series", "C.6-3", "C.6.1.1.4"),
    ("PatientRoot", "Image", "C.6-4", "C.6.1.1.5"),
    ("StudyRoot", "Study", "C.6-5", "C.6.2.1.2"),
    ("StudyRoot", "Series", "C.6-3", "C.6.2.1.3"),
    ("StudyRoot", "Image", "C.6-4", "C.6.2.1.4"),
];
/// The tables the level tables include, by label.
const MACROS: [&str; 2] = ["C.6-2a", "C.6-2b"];
/// The columns of a level's table.
const LEVEL_HEADER: [&str; 3] = ["Attribute Name", "Tag", "Type"];
/// The columns of an included table.
const MACRO_HEADER: [&str; 3] = ["Attribute Name", "Tag", "Usage"];
/// How the row that stands for the level's other attributes begins.
const ALL_OTHER: &str = "All other Attributes at ";

/// A key as read, its items nested.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    tag: u32,
    /// The `KeyType` variant.
    kind: &'static str,
    items: Vec<Key>,
}

/// One row of a table, before nesting.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Key {
        depth: usize,
        tag: u32,
        kind: &'static str,
    },
    Include {
        depth: usize,
        table: String,
    },
}

/// The keys of every table of [`LEVELS`], by label, in the order of first use.
struct Tables {
    tables: Vec<(String, Vec<Key>)>,
}

/// `query_tables.rs`, from PS3.4 (`doc`, already checked to be of `edition`); `tags` names the
/// tags by their `tags::` constants.
pub(crate) fn render(
    doc: &Document<'_>,
    edition: &str,
    tags: &HashMap<u32, String>,
) -> Result<String, String> {
    let tables = read(doc)?;
    render_tables(edition, &tables, tags)
}

/// The keys of PS3.4 (`doc`) as `standard diff` compares them: one record per level of each model,
/// and one per key under it, with its type, whose change changes what a query is refused for.
pub(crate) fn records(doc: &Document<'_>) -> Result<Vec<Record>, String> {
    let tables = read(doc)?;
    let mut records = Vec::new();
    for (model, level, table, section) in LEVELS {
        let level_key = format!("{model} {level}");
        records.push(
            Record::new(&level_key, &level_key)
                .field("table", table)
                .field("section", section),
        );
        if let Some(keys) = tables.get(table) {
            push_records(&mut records, &level_key, keys);
        }
    }
    Ok(records)
}

/// The records of `keys`, each named after the record of `parent`, and those of their items.
fn push_records(records: &mut Vec<Record>, parent: &str, keys: &[Key]) {
    for key in keys {
        let name = format!("{parent} › {}", fmt_tag(key.tag));
        records.push(
            Record::new(&name, &name)
                .parent(parent)
                .behavior_field("type", key.kind)
                .added_is_behavior("a new key"),
        );
        push_records(records, &name, &key.items);
    }
}

impl Tables {
    fn get(&self, label: &str) -> Option<&[Key]> {
        self.tables
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, keys)| keys.as_slice())
    }
}

/// Reads the tables of [`LEVELS`], their inclusions expanded, and checks the sections of
/// [`LEVELS`] and that no tag is a top-level key of two levels of one model.
fn read(doc: &Document<'_>) -> Result<Tables, String> {
    let mut macros: HashMap<String, Vec<Row>> = HashMap::new();
    for label in MACROS {
        macros.insert(
            label.to_owned(),
            read_rows(find_table(doc, label)?, &MACRO_HEADER)?,
        );
    }
    let mut tables: Vec<(String, Vec<Key>)> = Vec::new();
    for (_, _, label, section) in LEVELS {
        check_section(doc, section, label)?;
        if tables.iter().any(|(l, _)| l == label) {
            continue;
        }
        let rows = read_rows(find_table(doc, label)?, &LEVEL_HEADER)?;
        let rows = expand(&rows, &macros, 0)?;
        tables.push((label.to_owned(), nest(&rows, label)?));
    }
    let tables = Tables { tables };
    for model in ["PatientRoot", "StudyRoot"] {
        let mut seen: HashMap<u32, &str> = HashMap::new();
        for (_, level, label, _) in LEVELS.iter().filter(|l| l.0 == model) {
            for key in tables.get(label).unwrap_or_default() {
                if let Some(other) = seen.insert(key.tag, level) {
                    return Err(format!(
                        "part04.xml: {} is a key of the {other} and the {level} level of {model}",
                        fmt_tag(key.tag)
                    ));
                }
            }
        }
    }
    Ok(tables)
}

fn find_table<'a, 'input>(
    doc: &'a Document<'input>,
    label: &str,
) -> Result<Node<'a, 'input>, String> {
    let id = format!("table_{label}");
    doc.descendants()
        .find(|n| n.has_tag_name("table") && n.attribute((XML_NS, "id")) == Some(id.as_str()))
        .ok_or_else(|| format!("part04.xml: table {label} not found"))
}

fn find_section<'a, 'input>(
    doc: &'a Document<'input>,
    label: &str,
) -> Result<Node<'a, 'input>, String> {
    let id = format!("sect_{label}");
    doc.descendants()
        .find(|n| n.has_tag_name("section") && n.attribute((XML_NS, "id")) == Some(id.as_str()))
        .ok_or_else(|| format!("part04.xml: section {label} not found"))
}

/// Section `section` must hold Table `table`, or refer to a section that does.
fn check_section(doc: &Document<'_>, section: &str, table: &str) -> Result<(), String> {
    let id = format!("table_{table}");
    let holds = |node: Node<'_, '_>| {
        node.descendants()
            .any(|n| n.has_tag_name("table") && n.attribute((XML_NS, "id")) == Some(id.as_str()))
    };
    let node = find_section(doc, section)?;
    if holds(node) {
        return Ok(());
    }
    let refers = node
        .descendants()
        .filter(|n| n.has_tag_name("xref"))
        .filter_map(|n| n.attribute("linkend")?.strip_prefix("sect_"))
        .any(|target| find_section(doc, target).is_ok_and(holds));
    if refers {
        Ok(())
    } else {
        Err(format!(
            "part04.xml: section {section} neither holds Table {table} nor refers to the section \
             that does; update LEVELS"
        ))
    }
}

/// The rows of `table`, whose header must be `header`.
fn read_rows(table: Node<'_, '_>, header: &[&str; 3]) -> Result<Vec<Row>, String> {
    let label = table.attribute("label").unwrap_or_default();
    let found: Vec<String> = table
        .descendants()
        .find(|n| n.has_tag_name("thead"))
        .and_then(|head| head.children().find(|n| n.has_tag_name("tr")))
        .map(|tr| {
            tr.children()
                .filter(|n| n.has_tag_name("th"))
                .map(cell_text)
                .collect()
        })
        .unwrap_or_default();
    if !found.iter().map(String::as_str).eq(header.iter().copied()) {
        return Err(format!(
            "part04.xml: Table {label} has the columns {found:?}, expected {header:?}; update the \
             generator"
        ));
    }
    let mut rows = Vec::new();
    let trs = table
        .children()
        .filter(|n| n.has_tag_name("tbody"))
        .flat_map(|body| body.children().filter(|n| n.has_tag_name("tr")));
    for tr in trs {
        let cells: Vec<Node<'_, '_>> = tr.children().filter(|n| n.has_tag_name("td")).collect();
        let texts: Vec<String> = cells.iter().copied().map(cell_text).collect();
        match texts.as_slice() {
            [text] => {
                let depth = text.chars().take_while(|&c| c == '>').count();
                let target = cells[0]
                    .descendants()
                    .find(|n| n.has_tag_name("xref"))
                    .and_then(|n| n.attribute("linkend")?.strip_prefix("table_"));
                match target {
                    Some(target) if text[depth..].starts_with("Include") => {
                        rows.push(Row::Include {
                            depth,
                            table: target.to_owned(),
                        });
                    }
                    _ => {
                        return Err(format!(
                            "part04.xml: Table {label} has a row the generator cannot read: \
                             {text:?}"
                        ));
                    }
                }
            }
            [name, tag, kind] => {
                if name.starts_with(ALL_OTHER) && tag.is_empty() {
                    continue;
                }
                let depth = name.chars().take_while(|&c| c == '>').count();
                let tag = match crate::codegen::parse_tag(tag) {
                    Some((tag, u32::MAX)) => tag,
                    _ => {
                        return Err(format!(
                            "part04.xml: Table {label} has a row without a tag: {texts:?}"
                        ));
                    }
                };
                rows.push(Row::Key {
                    depth,
                    tag,
                    kind: key_type(kind).ok_or_else(|| {
                        format!("part04.xml: Table {label} has a row of unknown type: {texts:?}")
                    })?,
                });
            }
            _ => {
                return Err(format!(
                    "part04.xml: Table {label} has a row of {} cells: {texts:?}",
                    texts.len()
                ));
            }
        }
    }
    Ok(rows)
}

/// The `KeyType` variant of a Type or Usage cell.
fn key_type(cell: &str) -> Option<&'static str> {
    match cell {
        "U" => Some("Unique"),
        "R" => Some("Required"),
        "O" => Some("Optional"),
        _ if cell.starts_with("OC - ") => Some("Optional"),
        _ => None,
    }
}

/// `rows` with each inclusion replaced by the included table's rows, at its depth; `nesting`
/// bounds inclusions within inclusions.
fn expand(
    rows: &[Row],
    macros: &HashMap<String, Vec<Row>>,
    nesting: usize,
) -> Result<Vec<Row>, String> {
    if nesting > MACROS.len() {
        return Err("part04.xml: the included tables include each other".to_owned());
    }
    let mut out = Vec::new();
    for row in rows {
        match row {
            Row::Key { .. } => out.push(row.clone()),
            Row::Include { depth, table } => {
                let included = macros.get(table).ok_or_else(|| {
                    format!("part04.xml: Table {table} is included, which MACROS does not name")
                })?;
                for inner in expand(included, macros, nesting + 1)? {
                    out.push(match inner {
                        Row::Key {
                            depth: d,
                            tag,
                            kind,
                        } => Row::Key {
                            depth: d + depth,
                            tag,
                            kind,
                        },
                        Row::Include { .. } => unreachable!("expanded above"),
                    });
                }
            }
        }
    }
    Ok(out)
}

/// The keys of `rows` (inclusions expanded), each sequence holding the rows of one more `>`
/// after it.
fn nest(rows: &[Row], label: &str) -> Result<Vec<Key>, String> {
    let mut stack: Vec<Vec<Key>> = vec![Vec::new()];
    for row in rows {
        let Row::Key { depth, tag, kind } = *row else {
            return Err(format!(
                "part04.xml: Table {label}: an inclusion was not expanded"
            ));
        };
        if depth >= stack.len() {
            return Err(format!(
                "part04.xml: Table {label}: {} is nested deeper than the row before it allows",
                fmt_tag(tag)
            ));
        }
        while stack.len() > depth + 1 {
            close(&mut stack);
        }
        stack
            .last_mut()
            .expect("the stack has the top level")
            .push(Key {
                tag,
                kind,
                items: Vec::new(),
            });
        stack.push(Vec::new());
    }
    while stack.len() > 1 {
        close(&mut stack);
    }
    Ok(stack.pop().unwrap_or_default())
}

/// Moves the innermost list of items into the key it belongs to.
fn close(stack: &mut Vec<Vec<Key>>) {
    let items = stack.pop().unwrap_or_default();
    if let Some(key) = stack.last_mut().and_then(|keys| keys.last_mut()) {
        key.items = items;
    }
}

fn fmt_tag(tag: u32) -> String {
    format!("({:04X},{:04X})", tag >> 16, tag & 0xFFFF)
}

/// The static that holds the keys of Table `label`.
fn static_name(label: &str) -> String {
    format!("KEYS_{}", label.replace(['.', '-'], "_"))
}

fn render_tables(
    edition: &str,
    tables: &Tables,
    tags: &HashMap<u32, String>,
) -> Result<String, String> {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by `cargo xtask codegen` from standard/{edition}/part04.xml (DICOM PS3.4 {edition}).\n\
         // Do not edit; regenerate instead.\n\n\
         use crate::dictionary::tags;\n\n\
         use crate::iod::query::KeyType::{{Optional, Required, Unique}};\n\
         use crate::iod::query::Level::{{Image, Patient, Series, Study}};\n\
         use crate::iod::query::Model::{{PatientRoot, StudyRoot}};\n\
         use crate::iod::query::{{KeyAttribute, LevelKeys}};\n"
    );
    for (label, keys) in &tables.tables {
        let _ = writeln!(
            out,
            "// Table {label}.\nstatic {}: [KeyAttribute; {}] = [",
            static_name(label),
            keys.len()
        );
        render_keys(&mut out, keys, 1, tags)?;
        let _ = writeln!(out, "];\n");
    }
    let _ = writeln!(
        out,
        "/// The keys of each level of each model.\npub(in crate::iod) static LEVEL_KEYS: [LevelKeys; {}] = [",
        LEVELS.len()
    );
    for (model, level, label, section) in LEVELS {
        let _ = writeln!(
            out,
            "    LevelKeys {{ model: {model}, level: {level}, section: \"{section}\", table: \"{label}\", keys: &{} }},",
            static_name(label)
        );
    }
    let _ = writeln!(out, "];");
    Ok(out)
}

fn render_keys(
    out: &mut String,
    keys: &[Key],
    indent: usize,
    tags: &HashMap<u32, String>,
) -> Result<(), String> {
    let pad = "    ".repeat(indent);
    for key in keys {
        let constant = tags.get(&key.tag).ok_or_else(|| {
            format!(
                "part04.xml: {} is a key the dictionary does not name",
                fmt_tag(key.tag)
            )
        })?;
        if key.items.is_empty() {
            let _ = writeln!(
                out,
                "{pad}KeyAttribute {{ tag: tags::{constant}, kind: {}, items: &[] }},",
                key.kind
            );
        } else {
            let _ = writeln!(
                out,
                "{pad}KeyAttribute {{ tag: tags::{constant}, kind: {}, items: &[",
                key.kind
            );
            render_keys(out, &key.items, indent + 1, tags)?;
            let _ = writeln!(out, "{pad}] }},");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(depth: usize, tag: u32) -> Row {
        Row::Key {
            depth,
            tag,
            kind: "Optional",
        }
    }

    #[test]
    fn nests_rows_by_their_depth() {
        let rows = [key(0, 1), key(1, 2), key(2, 3), key(1, 4), key(0, 5)];
        let keys = nest(&rows, "T").expect("nests");
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].items.len(), 2);
        assert_eq!(keys[0].items[0].items[0].tag, 3);
        assert_eq!(keys[1].tag, 5);
    }

    #[test]
    fn a_row_nested_too_deep_is_an_error() {
        assert!(nest(&[key(0, 1), key(2, 2)], "T").is_err());
        assert!(nest(&[key(1, 1)], "T").is_err());
    }

    #[test]
    fn expands_inclusions_at_their_depth() {
        let mut macros = HashMap::new();
        macros.insert("M".to_owned(), vec![key(0, 7), key(1, 8)]);
        let rows = [
            key(0, 1),
            Row::Include {
                depth: 1,
                table: "M".to_owned(),
            },
        ];
        let expanded = expand(&rows, &macros, 0).expect("expands");
        assert_eq!(expanded, [key(0, 1), key(1, 7), key(2, 8)]);
        let unknown = [Row::Include {
            depth: 0,
            table: "X".to_owned(),
        }];
        assert!(expand(&unknown, &macros, 0).is_err());
    }

    #[test]
    fn reads_the_types() {
        assert_eq!(key_type("U"), Some("Unique"));
        assert_eq!(key_type("R"), Some("Required"));
        assert_eq!(key_type("O"), Some("Optional"));
        assert_eq!(key_type("OC - May be present only if …"), Some("Optional"));
        assert_eq!(key_type("M"), None);
    }
}
