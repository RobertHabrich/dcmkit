//! The context groups of `dcmkit::dictionary`'s `cid` module, from PS3.16 (`cargo xtask codegen`).
//!
//! Input: `part16.xml` of the edition directory. Output:
//! `crates/dcmkit/src/dictionary/generated/context_groups.rs`, and `UNPARSED.md` beside it.
//!
//! The generator reads any context group of PS3.16 Annex B (§B.1, "Context Groups"); it emits
//! only those of [`CIDS`], the ones the library uses. Per group, from its section
//! `sect_CID_<n>`: the title, and the Keyword, Type, Version and UID of its variable list; and
//! from its table `table_CID_<n>` the Coding Scheme Designator, Code Value and Code Meaning of
//! every row (other columns, such as a SNOMED or UMLS identifier, are not generated). A group
//! whose section, table, title, keyword, type, version or UID is missing or cannot be read, or
//! whose table lacks one of the three columns, is an error: the listed groups are a few, and each
//! is generated whole or not at all.
//!
//! Nothing the generator cannot read cleanly is dropped silently: a row it leaves out (an
//! `Include CID …` row, whose codes are another group's and are not expanded; a row of another
//! shape; a row whose designator carries a version, `CSD [CSV]` (PS3.16 §6.1), which is not
//! split, as no generated group has one; a code an earlier row has) is a finding of `UNPARSED.md`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use roxmltree::{Document, Node};

use crate::codegen::constant_name;
use crate::deid::{Finding, FindingKind, Row, cell_text, header, quote, render_findings, rows};
use crate::standard::diff::Record;

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// The context groups generated, by CID number, ascending.
pub(crate) const CIDS: &[u32] = &[
    // De-identification Method: the codes of the profile and options of PS3.15 Annex E, for
    // De-identification Method Code Sequence (0012,0064).
    7050,
];
/// The columns read from a group's table; others are ignored.
const SCHEME: &str = "Coding Scheme Designator";
const VALUE: &str = "Code Value";
const MEANING: &str = "Code Meaning";

/// The generated files.
pub(crate) struct Output {
    /// `context_groups.rs`.
    pub tables: String,
    /// `UNPARSED.md`.
    pub report: String,
    /// One line for the codegen summary.
    pub summary: String,
}

pub(crate) fn render(edition_dir: &Path, edition: &str) -> Result<Output, String> {
    let groups = read_groups(edition_dir, edition)?;
    let tables = render_tables(edition, &groups)?;
    let report = render_report(edition, &groups);
    let codes: usize = groups.iter().map(|g| g.codes.len()).sum();
    let findings: usize = groups.iter().map(|g| g.findings.len()).sum();
    let summary = format!(
        "{} context group(s) with {codes} code(s); {findings} finding(s) in UNPARSED.md",
        groups.len()
    );
    Ok(Output {
        tables,
        report,
        summary,
    })
}

/// The context groups of [`CIDS`] as `standard diff` compares them, read as [`render`] reads
/// them: per group its name, keyword, type, version and UID, then a record per code, a child of
/// the group's.
pub(crate) fn records(edition_dir: &Path, edition: &str) -> Result<Vec<Record>, String> {
    let mut out = Vec::new();
    for group in read_groups(edition_dir, edition)? {
        let key = format!("CID {}", group.cid);
        out.push(
            Record::new(&key, format!("{key} {}", group.name))
                .field("name", &group.name)
                .field("keyword", &group.keyword)
                .field("type", group.group_type)
                .field("version", &group.version)
                .field("UID", &group.uid),
        );
        for code in &group.codes {
            let child = format!("{key} › ({}, {})", code.scheme, code.value);
            out.push(
                Record::new(&child, format!("{child} {}", code.meaning))
                    .parent(&key)
                    .field("meaning", &code.meaning),
            );
        }
    }
    Ok(out)
}

/// Reads the groups of [`CIDS`] from `part16.xml` of `edition_dir`.
fn read_groups(edition_dir: &Path, edition: &str) -> Result<Vec<Group>, String> {
    let path = edition_dir.join("part16.xml");
    let xml = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc = Document::parse(&xml).map_err(|e| format!("{}: {e}", path.display()))?;
    let subtitle = doc
        .descendants()
        .find(|n| n.has_tag_name("subtitle"))
        .map(cell_text)
        .ok_or("part16.xml: no <subtitle>")?;
    if !subtitle.contains(edition) {
        return Err(format!(
            "part16.xml: edition mismatch: directory says {edition:?} but the subtitle is \
             {subtitle:?}"
        ));
    }
    let mut groups = Vec::with_capacity(CIDS.len());
    for &cid in CIDS {
        groups.push(read_group(&doc, cid)?);
    }
    Ok(groups)
}

/// One context group, as generated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Group {
    cid: u32,
    /// The section title, e.g. `De-identification Method`.
    name: String,
    keyword: String,
    /// The `ContextGroupType` variant.
    group_type: &'static str,
    version: String,
    uid: String,
    codes: Vec<Code>,
    findings: Vec<Finding<Kind>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Code {
    scheme: String,
    value: String,
    meaning: String,
}

/// The kinds of findings of a group's table, in the order `UNPARSED.md` lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Include,
    RowShape,
    EmptyCell,
    Versioned,
    Duplicate,
}

impl FindingKind for Kind {
    fn dropped(self) -> bool {
        true
    }

    fn title(self) -> &'static str {
        match self {
            Kind::Include => {
                "Rows that include another context group: left out, the included group's codes \
                 are not expanded"
            }
            Kind::RowShape => {
                "Rows that do not have a cell per column, or have a cell spanning rows or \
                 columns: left out"
            }
            Kind::EmptyCell => {
                "Rows whose Coding Scheme Designator, Code Value or Code Meaning is empty: left out"
            }
            Kind::Versioned => {
                "Rows whose Coding Scheme Designator carries a Coding Scheme Version, as `NCDR \
                 [2.0b]` (PS3.16 §6.1), which this generator does not split: left out"
            }
            Kind::Duplicate => {
                "Rows whose Coding Scheme Designator and Code Value an earlier row already has: \
                 the first row is kept"
            }
        }
    }
}

/// Reads the context group `cid` from its section and table.
fn read_group(doc: &Document<'_>, cid: u32) -> Result<Group, String> {
    let section_id = format!("sect_CID_{cid}");
    let section = doc
        .descendants()
        .find(|n| n.has_tag_name("section") && n.attribute((XML_NS, "id")) == Some(&section_id))
        .ok_or_else(|| format!("part16.xml: section {section_id} not found"))?;
    let name = section
        .children()
        .find(|n| n.has_tag_name("title"))
        .map(cell_text)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("part16.xml: CID {cid} has no title"))?;
    let field = |term: &str| -> Result<String, String> {
        variable(section, term)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("part16.xml: CID {cid} has no {term:?}"))
    };
    let keyword = field("Keyword:")?;
    if keyword.is_empty() || !keyword.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!(
            "part16.xml: CID {cid} has the keyword {keyword:?}, not an identifier"
        ));
    }
    let group_type = parse_type(&field("Type:")?)
        .ok_or_else(|| format!("part16.xml: CID {cid} has an unknown type"))?;
    let version = field("Version:")?;
    let uid = field("UID:")?;
    if !is_uid(&uid) {
        return Err(format!("part16.xml: CID {cid} has the UID {uid:?}"));
    }
    let table_id = format!("table_CID_{cid}");
    let table = section
        .descendants()
        .find(|n| n.has_tag_name("table") && n.attribute((XML_NS, "id")) == Some(&table_id))
        .ok_or_else(|| format!("part16.xml: table {table_id} not found"))?;
    let columns = columns(&header(table)).ok_or_else(|| {
        format!("part16.xml: CID {cid}'s table lacks {SCHEME:?}, {VALUE:?} or {MEANING:?}")
    })?;
    let mut group = Group {
        cid,
        name,
        keyword,
        group_type,
        version,
        uid,
        codes: Vec::new(),
        findings: Vec::new(),
    };
    let width = header(table).len();
    for row in rows(table) {
        group.read_row(&row, width, columns);
    }
    Ok(group)
}

/// The value of the variable list entry whose term is `term` (e.g. `"UID:"`) of a section.
fn variable(section: Node<'_, '_>, term: &str) -> Option<String> {
    section
        .children()
        .filter(|n| n.has_tag_name("variablelist"))
        .flat_map(|list| list.children().filter(|n| n.has_tag_name("varlistentry")))
        .find(|entry| {
            entry
                .children()
                .find(|n| n.has_tag_name("term"))
                .is_some_and(|t| cell_text(t) == term)
        })
        .and_then(|entry| entry.children().find(|n| n.has_tag_name("listitem")))
        .map(cell_text)
}

/// `Extensible` → `Extensible`, `Non-Extensible` (any case) → `NonExtensible`.
fn parse_type(text: &str) -> Option<&'static str> {
    match text.to_ascii_lowercase().as_str() {
        "extensible" => Some("Extensible"),
        "non-extensible" => Some("NonExtensible"),
        _ => None,
    }
}

/// Whether `text` is a UID: dot-separated numbers, at most 64 characters (PS3.5 §9.1).
fn is_uid(text: &str) -> bool {
    text.len() <= 64
        && text.split('.').all(|part| {
            !part.is_empty()
                && part.chars().all(|c| c.is_ascii_digit())
                && (part == "0" || !part.starts_with('0'))
        })
}

/// The indices of the Coding Scheme Designator, Code Value and Code Meaning columns.
fn columns(header: &[String]) -> Option<(usize, usize, usize)> {
    let at = |name: &str| header.iter().position(|h| h == name);
    Some((at(SCHEME)?, at(VALUE)?, at(MEANING)?))
}

impl Group {
    fn finding(&mut self, kind: Kind, what: String) {
        self.findings.push(Finding { kind, what });
    }

    /// Reads one body row of the group's table into a code, or a finding.
    fn read_row(
        &mut self,
        row: &Row,
        width: usize,
        (scheme, value, meaning): (usize, usize, usize),
    ) {
        let quoted = quote(&row.cells.join(" | "));
        // "Include CID n", the reference an `xref` without text.
        if row
            .cells
            .first()
            .is_some_and(|c| c == "Include" || c.starts_with("Include "))
        {
            return self.finding(Kind::Include, quoted);
        }
        if row.spans || row.cells.len() != width {
            return self.finding(Kind::RowShape, quoted);
        }
        let cell = |i: usize| row.cells.get(i).cloned().unwrap_or_default();
        let code = Code {
            scheme: cell(scheme),
            value: cell(value),
            meaning: cell(meaning),
        };
        if code.scheme.is_empty() || code.value.is_empty() || code.meaning.is_empty() {
            return self.finding(Kind::EmptyCell, quoted);
        }
        // No generated group has a versioned designator: one is reported rather than kept whole.
        if code.scheme.contains(['[', ']']) {
            return self.finding(Kind::Versioned, quoted);
        }
        if self
            .codes
            .iter()
            .any(|c| c.scheme == code.scheme && c.value == code.value)
        {
            return self.finding(Kind::Duplicate, quoted);
        }
        self.codes.push(code);
    }
}

/// `context_groups.rs`.
fn render_tables(edition: &str, groups: &[Group]) -> Result<String, String> {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by `cargo xtask codegen` from standard/{edition}/part16.xml (DICOM PS3.16 {edition}).\n\
         // Do not edit; regenerate instead. What was not read cleanly is in UNPARSED.md.\n\n\
         use crate::dictionary::cid::{{Code, ContextGroup, ContextGroupType}};"
    );
    let mut names = BTreeSet::new();
    for group in groups {
        let constant = constant_name(&group.keyword);
        if !names.insert(constant.clone()) {
            return Err(format!("two context groups are named {constant}"));
        }
        let _ = writeln!(
            out,
            "\n/// CID {} \"{}\" (PS3.16 {edition}), {} codes.\n\
             pub static {constant}: ContextGroup = ContextGroup {{\n    \
             cid: {},\n    keyword: {:?},\n    name: {:?},\n    uid: {:?},\n    \
             group_type: ContextGroupType::{},\n    version: {:?},\n    codes: &[",
            group.cid,
            group.name,
            group.codes.len(),
            group.cid,
            group.keyword,
            group.name,
            group.uid,
            group.group_type,
            group.version,
        );
        for code in &group.codes {
            let _ = writeln!(
                out,
                "        Code {{ scheme: {:?}, scheme_version: None, value: {:?}, meaning: {:?} }},",
                code.scheme, code.value, code.meaning
            );
        }
        let _ = writeln!(out, "    ],\n}};");
    }
    let mut sorted: Vec<&Group> = groups.iter().collect();
    sorted.sort_by_key(|g| g.cid);
    let _ = writeln!(
        out,
        "\n/// Every generated context group, by CID number ascending, for the tests over all of them.\n\
         #[cfg(test)]\n\
         pub(in crate::dictionary) static CONTEXT_GROUPS: [&ContextGroup; {}] = [{}];",
        sorted.len(),
        sorted
            .iter()
            .map(|g| format!("&{}", constant_name(&g.keyword)))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(out)
}

/// `UNPARSED.md`: a section per group.
fn render_report(edition: &str, groups: &[Group]) -> String {
    let mut out = format!(
        "<!-- @generated by `cargo xtask codegen` from standard/{edition}/part16.xml. \
         Do not edit; regenerate instead. -->\n\n\
         # What the context groups leave out\n\n\
         The rows of the PS3.16 {edition} context group tables that the generator could not read\n\
         cleanly, with what it did instead, one section per context group of\n\
         `context_groups.rs`. Rows are quoted cell by cell (`|` between cells), cut at 140\n\
         characters.\n"
    );
    for group in groups {
        let _ = writeln!(out, "\n## CID {} \"{}\"", group.cid, group.name);
        render_findings(&mut out, &group.findings);
    }
    out
}

#[cfg(test)]
mod tests {
    use roxmltree::Document;

    use super::{Kind, columns, is_uid, parse_type, read_group, render_report, render_tables};

    fn document(rows: &str) -> String {
        format!(
            "<book xmlns:xml=\"http://www.w3.org/XML/1998/namespace\">\
             <section xml:id=\"sect_CID_7050\"><title>De-identification\n Method</title>\
             <variablelist>\
             <varlistentry><term><emphasis>Keyword:</emphasis></term><listitem><para>\
             <emphasis>DeidentificationMethod</emphasis></para></listitem></varlistentry>\
             <varlistentry><term><emphasis>Type:</emphasis></term><listitem><para>Extensible\
             </para></listitem></varlistentry>\
             <varlistentry><term><emphasis>Version:</emphasis></term><listitem><para>20170914\
             </para></listitem></varlistentry>\
             <varlistentry><term><emphasis>UID:</emphasis></term><listitem><para>\
             1.2.840.10008.6.1.925</para></listitem></varlistentry>\
             </variablelist>\
             <table xml:id=\"table_CID_7050\"><thead><tr><th>Coding Scheme Designator</th>\
             <th>Code Value</th><th>Code Meaning</th></tr></thead><tbody>{rows}</tbody></table>\
             </section></book>"
        )
    }

    fn tr(cells: &[&str]) -> String {
        let tds: String = cells
            .iter()
            .map(|c| format!("<td><para>{c}</para></td>"))
            .collect();
        format!("<tr>{tds}</tr>")
    }

    #[test]
    fn reads_a_group() {
        let rows = [
            tr(&[
                "DCM",
                "<link>113100</link>",
                "Basic Application Confidentiality Profile",
            ]),
            "<tr><td colspan=\"3\"><para><emphasis>Include <xref linkend=\"sect_CID_1\"/>\
             </emphasis></para></td></tr>"
                .to_owned(),
            tr(&["DCM", "113101"]),
            tr(&["DCM", "", "No value"]),
            tr(&["NCDR [2.0b]", "15", "Admission DateTime"]),
            tr(&["DCM", "113100", "Again"]),
            tr(&["DCM", "113101", "Clean Pixel Data Option"]),
        ]
        .concat();
        let xml = document(&rows);
        let doc = Document::parse(&xml).unwrap();
        let group = read_group(&doc, 7050).unwrap();
        assert_eq!(group.name, "De-identification Method");
        assert_eq!(group.keyword, "DeidentificationMethod");
        assert_eq!(group.group_type, "Extensible");
        assert_eq!(group.version, "20170914");
        assert_eq!(group.uid, "1.2.840.10008.6.1.925");
        let values: Vec<&str> = group.codes.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(values, ["113100", "113101"]);
        let kinds: Vec<Kind> = group.findings.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Include,
                Kind::RowShape,
                Kind::EmptyCell,
                Kind::Versioned,
                Kind::Duplicate
            ]
        );

        let out = render_tables("2026c", std::slice::from_ref(&group)).unwrap();
        assert!(out.starts_with("// @generated"), "{out}");
        assert!(out.contains("pub static DEIDENTIFICATION_METHOD: ContextGroup = ContextGroup {"));
        assert!(out.contains(
            "        Code { scheme: \"DCM\", scheme_version: None, value: \"113100\", meaning: \"Basic Application \
             Confidentiality Profile\" },\n"
        ));
        assert!(out.contains("group_type: ContextGroupType::Extensible,"));
        assert!(out.contains(
            "#[cfg(test)]\npub(in crate::dictionary) static CONTEXT_GROUPS: [&ContextGroup; 1] = [&DEIDENTIFICATION_METHOD];"
        ));
        let report = render_report("2026c", &[group]);
        assert!(
            report.contains("## CID 7050 \"De-identification Method\""),
            "{report}"
        );
        assert!(report.contains("### Left out (5)"), "{report}");
    }

    #[test]
    fn a_group_it_cannot_read_is_an_error() {
        let xml = document(&tr(&["DCM", "1", "A"]));
        let doc = Document::parse(&xml).unwrap();
        assert!(read_group(&doc, 7051).is_err(), "no such section");
        let xml = xml.replace("Extensible", "Open");
        let doc = Document::parse(&xml).unwrap();
        assert!(read_group(&doc, 7050).is_err(), "unknown type");
        let xml = document("").replace("<th>Code Meaning</th>", "<th>Meaning</th>");
        let doc = Document::parse(&xml).unwrap();
        assert!(read_group(&doc, 7050).is_err(), "a column missing");
    }

    #[test]
    fn reads_types_uids_and_columns() {
        assert_eq!(parse_type("Extensible"), Some("Extensible"));
        assert_eq!(parse_type("Non-extensible"), Some("NonExtensible"));
        assert_eq!(parse_type("Non-Extensible"), Some("NonExtensible"));
        assert_eq!(parse_type("Closed"), None);
        assert!(is_uid("1.2.840.10008.6.1.925"));
        assert!(!is_uid("1.2.x"));
        assert!(!is_uid("1..2"));
        assert!(!is_uid("1.02"));
        let header: Vec<String> = [
            "Coding Scheme Designator",
            "Code Value",
            "SNOMED-RT ID",
            "Code Meaning",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert_eq!(columns(&header), Some((0, 1, 3)));
        assert_eq!(columns(&header[..2]), None);
    }
}
