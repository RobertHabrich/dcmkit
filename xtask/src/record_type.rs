//! The `RecordType` enum of `dcmkit::object`'s `dicomdir` module, from PS3.3 (`cargo xtask
//! codegen`).
//!
//! Input: Table F.4-1 "Relationship Between Directory Records" of PS3.3 §F.4 (`part03.xml`): one
//! row per Directory Record Type (0004,1430), with the section defining it and the types that may
//! be included in its lower-level directory entity, and a first row for the root directory entity.
//! Output: `crates/dcmkit/src/object/generated/record_types.rs`: the enum, one variant per row in
//! the table's order, and its `ALL`, `ROOT_ENTITY`, `from_code`, `as_str` and `lower_level`.
//!
//! A variant's name is its Defined Term in upper camel case (`RT DOSE`: `RtDose`). A list names
//! types by their Defined Terms, separated by commas; the PRIVATE row adds "(any of the above as
//! privately defined)" ([`ANY`]), which makes its lower level take every type. A list naming a
//! type that has no row of its own, a type defined twice, or a header other than [`HEADER`] is an
//! error.

use std::fmt::Write as _;

use roxmltree::{Document, Node};

use crate::deid::{header, rows};
use crate::standard::diff::Record;

/// PS3.3 Table F.4-1, the relationship between directory records.
const TABLE: &str = "table_F.4-1";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// The columns of Table F.4-1.
const HEADER: [&str; 3] = [
    "Directory Record Type",
    "Section",
    "Directory Record Types that may be included in the next lower-level directory Entity",
];
/// The first cell of the row of the root directory entity.
const ROOT: &str = "(Root Directory Entity)";
/// What the PRIVATE row's list adds to the types it names: every type may be in its lower level.
const ANY: &str = "(any of the above as privately defined)";

/// One row of Table F.4-1 but the root's, as generated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordType {
    code: String,
    variant: String,
    /// The section defining the type, such as `F.5.1`; empty where the row names none.
    section: String,
    /// The types of its lower level, by their Defined Terms; `None` for every type ([`ANY`]).
    lower: Option<Vec<String>>,
}

/// Table F.4-1 as read: the types of the root directory entity, and each record type's row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Table {
    root: Vec<String>,
    types: Vec<RecordType>,
}

/// `record_types.rs`, from PS3.3 (`doc`, already checked to be of `edition`).
pub(crate) fn render(doc: &Document<'_>, edition: &str) -> Result<String, String> {
    Ok(render_types(edition, &read(find(doc)?)?))
}

/// The record types of PS3.3 (`doc`) as `standard diff` compares them: one record per row of
/// Table F.4-1, read as [`render`] reads it, with the types its lower level may hold, whose change
/// changes what the DICOMDIR writer accepts.
pub(crate) fn records(doc: &Document<'_>) -> Result<Vec<Record>, String> {
    let table = read(find(doc)?)?;
    let root = Record::new(ROOT, ROOT).behavior_field("lower level", table.root.join(", "));
    Ok(std::iter::once(root)
        .chain(table.types.into_iter().map(|t| {
            let lower = t
                .lower
                .map_or_else(|| ANY.to_owned(), |types| types.join(", "));
            Record::new(&t.code, &t.code)
                .behavior_field("lower level", lower)
                .added_is_behavior("a new Directory Record Type")
        }))
        .collect())
}

fn find<'a, 'input>(doc: &'a Document<'input>) -> Result<Node<'a, 'input>, String> {
    doc.descendants()
        .find(|n| n.has_tag_name("table") && n.attribute((XML_NS, "id")) == Some(TABLE))
        .ok_or_else(|| format!("part03.xml: table {TABLE} not found"))
}

/// The section a cell of the Section column names: the target of its `xref`, `sect_F.5.1` read as
/// `F.5.1`; empty if it has none.
fn section(cell: Node<'_, '_>) -> String {
    cell.descendants()
        .find(|n| n.has_tag_name("xref"))
        .and_then(|xref| xref.attribute("linkend"))
        .and_then(|target| target.strip_prefix("sect_"))
        .unwrap_or_default()
        .to_owned()
}

/// The rows of Table F.4-1: the root's first, then one per record type, each list naming only
/// types that have a row.
fn read(table: Node<'_, '_>) -> Result<Table, String> {
    let found = header(table);
    if !found.iter().map(String::as_str).eq(HEADER) {
        return Err(format!(
            "part03.xml: Table F.4-1 has the columns {found:?}, expected {HEADER:?}; update the \
             generator"
        ));
    }
    // The Section column is a cross reference, which `rows` reads as no text.
    let sections: Vec<String> = table
        .children()
        .filter(|n| n.has_tag_name("tbody"))
        .flat_map(|body| body.children().filter(|n| n.has_tag_name("tr")))
        .map(|tr| {
            tr.children()
                .filter(|n| n.has_tag_name("td"))
                .nth(1)
                .map(section)
                .unwrap_or_default()
        })
        .collect();
    let mut root = None;
    let mut types: Vec<RecordType> = Vec::new();
    for (row, section) in rows(table).into_iter().zip(sections) {
        let [code, _, lower] = row.cells.as_slice() else {
            return Err(format!(
                "part03.xml: Table F.4-1 has a row of {} cells: {:?}",
                row.cells.len(),
                row.cells
            ));
        };
        if row.spans {
            return Err(format!(
                "part03.xml: Table F.4-1 has a row with a spanning cell: {:?}",
                row.cells
            ));
        }
        let mut listed = Vec::new();
        let mut any = false;
        for item in lower.split(", ").filter(|_| !lower.is_empty()) {
            if item == ANY {
                any = true;
            } else if !item.is_empty() && !listed.iter().any(|l| l == item) {
                listed.push(item.to_owned());
            } else {
                return Err(format!(
                    "part03.xml: Table F.4-1 lists {item:?} for {code:?} empty or twice: {lower:?}"
                ));
            }
        }
        if code == ROOT {
            if root.is_some() || any {
                return Err(format!(
                    "part03.xml: Table F.4-1 has an unexpected root row: {:?}",
                    row.cells
                ));
            }
            root = Some(listed);
            continue;
        }
        if types.iter().any(|t| t.code == *code) {
            return Err(format!(
                "part03.xml: Table F.4-1 defines the Directory Record Type {code:?} twice"
            ));
        }
        let variant = variant(code)?;
        types.push(RecordType {
            code: code.clone(),
            variant,
            section,
            lower: (!any).then_some(listed),
        });
    }
    let root = root.ok_or("part03.xml: Table F.4-1 has no row for the root directory entity")?;
    let lists = std::iter::once((ROOT, &root)).chain(
        types
            .iter()
            .filter_map(|t| t.lower.as_ref().map(|lower| (t.code.as_str(), lower))),
    );
    for (owner, lower) in lists {
        if let Some(unknown) = lower.iter().find(|l| !types.iter().any(|t| t.code == **l)) {
            return Err(format!(
                "part03.xml: Table F.4-1 lists {unknown:?} under {owner:?}, but has no row for it"
            ));
        }
    }
    Ok(Table { root, types })
}

/// The Rust name of the Defined Term `code`: its words in upper camel case.
fn variant(code: &str) -> Result<String, String> {
    let mut name = String::new();
    for word in code.split(' ') {
        let mut chars = word.chars();
        let Some(first) = chars.next() else {
            return Err(format!("part03.xml: Table F.4-1 has the odd type {code:?}"));
        };
        if !word
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return Err(format!("part03.xml: Table F.4-1 has the odd type {code:?}"));
        }
        name.push(first);
        name.extend(chars.map(|c| c.to_ascii_lowercase()));
    }
    Ok(name)
}

/// A list of types as a Rust slice expression.
fn slice(codes: &[String], types: &[RecordType]) -> String {
    let names: Vec<String> = codes
        .iter()
        .filter_map(|code| types.iter().find(|t| t.code == *code))
        .map(|t| format!("RecordType::{}", t.variant))
        .collect();
    format!("&[{}]", names.join(", "))
}

fn render_types(edition: &str, table: &Table) -> String {
    let types = &table.types;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by `cargo xtask codegen` from standard/{edition}/part03.xml (DICOM PS3.3 {edition}).\n\
         // Do not edit; regenerate instead.\n\n\
         /// A Directory Record Type (0004,1430) of a DICOMDIR: the kind of a directory record, one \
         of the types of\n\
         /// PS3.3 §F.4, Table F.4-1 \"Relationship Between Directory Records\" (PS3.3 {edition}).\n\
         ///\n\
         /// The retired types are not among them. A Directory Record Type is a Code String; \
         [`RecordType::from_code`]\n\
         /// reads it and [`RecordType::as_str`] writes it. [`RecordType::ROOT_ENTITY`] and \
         [`RecordType::lower_level`]\n\
         /// say which types the root directory entity and each type's lower-level directory \
         entity may hold.\n\
         ///\n\
         /// # Examples\n\
         /// ```\n\
         /// use dcmkit::object::dicomdir::RecordType;\n\
         ///\n\
         /// assert_eq!(RecordType::from_code(\"RT DOSE\"), Some(RecordType::RtDose));\n\
         /// assert_eq!(RecordType::Patient.as_str(), \"PATIENT\");\n\
         /// assert!(RecordType::Patient.lower_level().contains(&RecordType::Study));\n\
         /// assert_eq!(RecordType::from_code(\"VISIT\"), None, \"retired\");\n\
         /// ```\n\
         #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]\n\
         #[non_exhaustive]\n\
         pub enum RecordType {{"
    );
    for t in types {
        let defined = if t.section.is_empty() {
            String::new()
        } else {
            format!(", defined in PS3.3 §{}", t.section)
        };
        let _ = writeln!(out, "    /// `{}`{defined}.", t.code);
        let _ = writeln!(out, "    {},", t.variant);
    }
    let all = types
        .iter()
        .map(|t| format!("RecordType::{}", t.variant))
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(
        out,
        "}}\n\n\
         impl RecordType {{\n    \
         /// Every Directory Record Type, in the order of Table F.4-1.\n    \
         pub const ALL: &'static [RecordType] = &[{all}];\n\n    \
         /// The types the root directory entity may hold, in the order of Table F.4-1.\n    \
         pub const ROOT_ENTITY: &'static [RecordType] = {};\n\n    \
         /// The type of the Code String `code` as Table F.4-1 writes it, e.g. `\"RT DOSE\"`, \
         compared exactly and\n    \
         /// case-sensitively; `None` for any other string, a retired type's included. A value \
         read from a data set\n    \
         /// has its padding removed first (PS3.5 §6.2, CS).\n    \
         #[must_use]\n    \
         pub fn from_code(code: &str) -> Option<RecordType> {{\n        \
         match code {{",
        slice(&table.root, types)
    );
    for t in types {
        let _ = writeln!(
            out,
            "            {:?} => Some(RecordType::{}),",
            t.code, t.variant
        );
    }
    let _ = writeln!(
        out,
        "            _ => None,\n        \
         }}\n    \
         }}\n\n    \
         /// The Code String of this type as Table F.4-1 writes it, e.g. `\"RT DOSE\"`.\n    \
         #[must_use]\n    \
         pub const fn as_str(self) -> &'static str {{\n        \
         match self {{"
    );
    for t in types {
        let _ = writeln!(
            out,
            "            RecordType::{} => {:?},",
            t.variant, t.code
        );
    }
    let _ = writeln!(
        out,
        "        }}\n    }}\n\n    \
         /// The types the lower-level directory entity of a record of this type may hold, in the \
         order of\n    \
         /// Table F.4-1: [`ALL`](Self::ALL) for a type whose row admits any type as privately \
         defined.\n    \
         #[must_use]\n    \
         #[allow(clippy::match_same_arms, reason = \"one arm per row of Table F.4-1\")]\n    \
         pub const fn lower_level(self) -> &'static [RecordType] {{\n        \
         match self {{"
    );
    for t in types {
        let lower = t
            .lower
            .as_ref()
            .map_or_else(|| "RecordType::ALL".to_owned(), |l| slice(l, types));
        let _ = writeln!(out, "            RecordType::{} => {lower},", t.variant);
    }
    let _ = writeln!(out, "        }}\n    }}\n}}");
    out
}

#[cfg(test)]
mod tests {
    use roxmltree::Document;

    use super::{ANY, HEADER, ROOT, TABLE, read, render_types, variant};

    /// A Table F.4-1 of the given header and rows (type, section, lower level).
    fn document(header: &[&str], rows: &[(&str, &str, &str)]) -> String {
        let ths: String = header
            .iter()
            .map(|h| format!("<th><para>{h}</para></th>"))
            .collect();
        let trs: String = rows
            .iter()
            .map(|(code, section, lower)| {
                let section = if section.is_empty() {
                    "<para/>".to_owned()
                } else {
                    format!("<para><xref linkend=\"sect_{section}\"/></para>")
                };
                format!(
                    "<tr><td><para>{code}</para></td><td>{section}</td><td><para>{lower}</para>\
                     </td></tr>"
                )
            })
            .collect();
        format!(
            "<book xmlns:xml=\"http://www.w3.org/XML/1998/namespace\">\
             <table xml:id=\"{TABLE}\"><thead><tr>{ths}</tr></thead><tbody>{trs}</tbody></table>\
             </book>"
        )
    }

    fn read_doc(rows: &[(&str, &str, &str)]) -> Result<super::Table, String> {
        let xml = document(&HEADER, rows);
        let doc = Document::parse(&xml).unwrap();
        read(doc.root_element().first_element_child().unwrap())
    }

    const PRIVATE_LOWER: &str = "PRIVATE, (any of the above as privately defined)";

    #[test]
    fn reads_the_table_and_renders_the_enum() {
        let table = read_doc(&[
            (ROOT, "", "PATIENT, PRIVATE"),
            ("PATIENT", "F.5.1", "RT DOSE, PRIVATE"),
            ("RT DOSE", "F.5.2", "PRIVATE"),
            ("PRIVATE", "F.6.1", PRIVATE_LOWER),
        ])
        .unwrap();
        assert_eq!(table.root, ["PATIENT", "PRIVATE"]);
        assert_eq!(table.types[1].variant, "RtDose");
        assert_eq!(table.types[1].section, "F.5.2");
        assert_eq!(table.types[2].lower, None);
        let out = render_types("2026c", &table);
        assert!(out.starts_with("// @generated"), "{out}");
        assert!(
            out.contains("    /// `RT DOSE`, defined in PS3.3 §F.5.2.\n    RtDose,\n"),
            "{out}"
        );
        assert!(out.contains("            \"RT DOSE\" => Some(RecordType::RtDose),\n"));
        assert!(out.contains("            RecordType::RtDose => \"RT DOSE\",\n"));
        assert!(out.contains(
            "pub const ROOT_ENTITY: &'static [RecordType] = &[RecordType::Patient, \
             RecordType::Private];"
        ));
        assert!(out.contains(
            "            RecordType::Patient => &[RecordType::RtDose, RecordType::Private],\n"
        ));
        assert!(out.contains("            RecordType::Private => RecordType::ALL,\n"));
    }

    #[test]
    fn an_unknown_repeated_or_odd_type_is_an_error() {
        let unknown = read_doc(&[(ROOT, "", "PATIENT"), ("STUDY", "F.5.2", "PRIVATE")]);
        assert!(unknown.unwrap_err().contains("\"PATIENT\""));
        let twice = read_doc(&[
            (ROOT, "", "PATIENT"),
            ("PATIENT", "F.5.1", "PATIENT"),
            ("PATIENT", "F.5.1", ""),
        ]);
        assert!(twice.unwrap_err().contains("twice"));
        let no_root = read_doc(&[("PATIENT", "F.5.1", "PATIENT")]);
        assert!(no_root.unwrap_err().contains("root"));
        assert!(variant("RT dose").is_err());
        assert_eq!(variant("KEY OBJECT DOC").unwrap(), "KeyObjectDoc");
        assert!(ANY.starts_with('('));
    }
}
