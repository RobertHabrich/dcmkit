//! PS3.15 Table E.3.4-1 "Application Level Confidentiality Profile Clean Structured Content
//! Option Content Item Concept Name Codes" (§E.3.4), into
//! `crates/dcmkit/src/deid/generated/content_rules.rs`.
//!
//! Per row: the concept name (Code Meaning, Code Value, Coding Scheme Designator), the Value Type
//! of the Content Item (PS3.3 §C.17.3.2.1), Retd., In Std. Tpl., the action of the Basic Profile,
//! and the action of each option column that has one, as Table E.1-1 has them. The header must
//! be [`LEADING_HEADER`] followed by option columns of Table E.1-1 ([`super::OPTION_COLUMNS`]);
//! a different header is an error. The rows are generated in the standard's order, and once more
//! sorted by (coding scheme designator, code value) for the lookup.
//!
//! A Coding Scheme Designator cell of the form `CSD [CSV]`, as `NCDR [2.0b]`, is the designator
//! with its Coding Scheme Version (0008,0103), as PS3.16 §6.1 writes them: it is split into the
//! two ([`split_scheme`]), and the designator alone is the key.
//!
//! A concept name may have several rows, one per Value Type (with actions of their own): the key
//! of a row is (coding scheme designator, code value, Value Type). A row is left out if it does
//! not have the header's cells, its code value or coding scheme designator is empty (or has a
//! bracket that is not one `[CSV]` after it), its Value
//! Type is not one of PS3.3 Table C.17.3-7, a flag is not Y or N, its Basic Profile action is not
//! a code of Table E.1-1a, or an earlier row has its key; an option cell that is not a code is
//! dropped from its row, and a row without a Code Meaning is kept with an empty one. Each is a
//! finding of `UNPARSED.md`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::{
    Finding, FindingKind, OPTION_COLUMNS, Row, action, action_fields, quote, render_findings, y_n,
    yes_no,
};
use crate::standard::diff::Record;
use crate::value_type::VARIANTS as VALUE_TYPES;

/// PS3.15 Table E.3.4-1, the concept names of the Clean Structured Content Option.
pub(super) const TABLE: &str = "table_E.3.4-1";
/// The first seven columns of Table E.3.4-1 (an `olink` reads as its target document).
const LEADING_HEADER: [&str; 7] = [
    "Code Meaning",
    "Code Value",
    "Coding Scheme Designator",
    "Value Type",
    "Retd. (from PS3.16)",
    "In Std. Tpl. (from PS3.16)",
    "Basic Prof.",
];

/// Table E.3.4-1's header must be [`LEADING_HEADER`] followed by option columns of Table E.1-1,
/// in Table E.1-1's order, each once: their `dcmkit::deid::ProfileOption` variants.
pub(super) fn check_header(header: &[String]) -> Result<Vec<(&'static str, &'static str)>, String> {
    let error = || {
        format!(
            "part15.xml: Table E.3.4-1 has the columns {header:?}, expected {LEADING_HEADER:?} \
             and option columns of Table E.1-1; update the generator"
        )
    };
    let (leading, options) = header
        .split_at_checked(LEADING_HEADER.len())
        .ok_or_else(error)?;
    if !leading.iter().map(String::as_str).eq(LEADING_HEADER) {
        return Err(error());
    }
    let mut columns = Vec::with_capacity(options.len());
    let mut last = None;
    for column in options {
        let position = OPTION_COLUMNS
            .iter()
            .position(|(name, _)| name == column)
            .ok_or_else(error)?;
        if last.is_some_and(|last| position <= last) {
            return Err(error());
        }
        last = Some(position);
        columns.push(OPTION_COLUMNS[position]);
    }
    Ok(columns)
}

/// One row of Table E.3.4-1, as generated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ContentRule {
    meaning: String,
    value: String,
    scheme: String,
    /// The Coding Scheme Version, from `CSD [CSV]`.
    version: Option<String>,
    /// The `ValueType` variant.
    value_type: &'static str,
    retired: bool,
    in_template: bool,
    /// The `Action` variant.
    basic: &'static str,
    /// `(ProfileOption variant, Action variant)` in column order.
    options: Vec<(&'static str, &'static str)>,
    /// The row as written, for findings.
    quoted: String,
}

/// The kinds of findings of Table E.3.4-1, in the order `UNPARSED.md` lists them. Each says what
/// was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    RowShape,
    RowCode,
    RowScheme,
    RowValueType,
    RowFlag,
    RowBasic,
    Duplicate,
    OptionCode,
    NoMeaning,
}

impl FindingKind for Kind {
    fn dropped(self) -> bool {
        self <= Kind::Duplicate
    }

    fn title(self) -> &'static str {
        match self {
            Kind::RowShape => {
                "Rows that do not have a cell per column of the header, or have a cell spanning \
                 rows or columns: left out"
            }
            Kind::RowCode => "Rows without a Code Value or Coding Scheme Designator: left out",
            Kind::RowScheme => {
                "Rows whose Coding Scheme Designator has a bracket but is not `CSD [CSV]`, a \
                 designator and its version (PS3.16 §6.1): left out"
            }
            Kind::RowValueType => {
                "Rows whose Value Type is not one of PS3.3 Table C.17.3-7: left out"
            }
            Kind::RowFlag => "Rows whose Retd. or In Std. Tpl. is not Y or N: left out",
            Kind::RowBasic => {
                "Rows whose Basic Profile action is not a code of Table E.1-1a: left out"
            }
            Kind::Duplicate => {
                "Rows whose Coding Scheme Designator, Code Value and Value Type an earlier row \
                 already has: the first row is kept"
            }
            Kind::OptionCode => {
                "Option cells that are not a code of Table E.1-1a: the row is kept without that \
                 option's action"
            }
            Kind::NoMeaning => "Rows without a Code Meaning: kept with an empty meaning",
        }
    }
}

#[derive(Default)]
pub(super) struct Generator {
    pub(super) rules: Vec<ContentRule>,
    pub(super) findings: Vec<Finding<Kind>>,
}

impl Generator {
    fn finding(&mut self, kind: Kind, what: String) {
        self.findings.push(Finding { kind, what });
    }

    /// Reads one body row of Table E.3.4-1, whose option columns are `columns` (as
    /// [`check_header`] returns them), into a rule, or a finding.
    pub(super) fn read_row(&mut self, row: &Row, columns: &[(&'static str, &'static str)]) {
        let quoted = quote(&row.cells.join(" | "));
        if row.spans || row.cells.len() != LEADING_HEADER.len() + columns.len() {
            return self.finding(Kind::RowShape, quoted);
        }
        let (leading, options) = row.cells.split_at(LEADING_HEADER.len());
        let [
            meaning,
            value,
            scheme,
            value_type,
            retired,
            in_template,
            basic,
        ] = leading
        else {
            return self.finding(Kind::RowShape, quoted);
        };
        if value.is_empty() || scheme.is_empty() {
            return self.finding(Kind::RowCode, quoted);
        }
        let Some((scheme, version)) = split_scheme(scheme) else {
            return self.finding(Kind::RowScheme, quoted);
        };
        let Some(&(_, value_type)) = VALUE_TYPES.iter().find(|(code, _)| code == value_type) else {
            return self.finding(Kind::RowValueType, quoted);
        };
        let (Some(retired), Some(in_template)) = (yes_no(retired), yes_no(in_template)) else {
            return self.finding(Kind::RowFlag, quoted);
        };
        let Some(basic) = action(basic) else {
            return self.finding(Kind::RowBasic, quoted);
        };
        let mut actions = Vec::new();
        for ((column, option), code) in columns.iter().zip(options) {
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
        if meaning.is_empty() {
            self.finding(Kind::NoMeaning, quoted.clone());
        }
        self.rules.push(ContentRule {
            meaning: meaning.clone(),
            value: value.clone(),
            scheme: scheme.to_owned(),
            version: version.map(str::to_owned),
            value_type,
            retired,
            in_template,
            basic,
            options: actions,
            quoted,
        });
    }

    /// Leaves out every rule whose (scheme, value, Value Type) an earlier rule already has.
    pub(super) fn check_unique(&mut self) {
        let mut seen = BTreeSet::new();
        let mut kept = Vec::with_capacity(self.rules.len());
        for rule in std::mem::take(&mut self.rules) {
            if seen.insert((rule.scheme.clone(), rule.value.clone(), rule.value_type)) {
                kept.push(rule);
            } else {
                self.finding(Kind::Duplicate, rule.quoted.clone());
            }
        }
        self.rules = kept;
    }

    /// The records of `Records::content`, in the table's order.
    pub(super) fn records(&self) -> Vec<Record> {
        self.rules
            .iter()
            .map(|rule| {
                let code = VALUE_TYPES
                    .iter()
                    .find(|(_, variant)| *variant == rule.value_type)
                    .map_or(rule.value_type, |(code, _)| *code);
                let key = format!("({}, {}) {code}", rule.scheme, rule.value);
                let record = Record::new(&key, format!("{key} {}", rule.meaning))
                    .retired(rule.retired)
                    .field("meaning", &rule.meaning)
                    .field("version", rule.version.clone().unwrap_or_default())
                    .field(LEADING_HEADER[5], y_n(rule.in_template));
                action_fields(record, rule.basic, &rule.options)
            })
            .collect()
    }

    /// `content_rules.rs`.
    pub(super) fn render(&self, edition: &str) -> String {
        let count = self.rules.len();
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
             use crate::dictionary::cid::Code;\n\
             use crate::dictionary::sr::ValueType;\n"
        );
        if !used_actions.is_empty() {
            let _ = writeln!(
                out,
                "use crate::deid::Action::{{{}}};",
                used_actions.join(", ")
            );
        }
        if !used_options.is_empty() {
            let _ = writeln!(
                out,
                "use crate::deid::ProfileOption::{{{}}};",
                used_options.join(", ")
            );
        }
        let _ = writeln!(
            out,
            "use crate::deid::ContentRule;\n\n\
             /// PS3.15 Table E.3.4-1 \"Application Level Confidentiality Profile Clean Structured \
             Content Option Content Item Concept Name Codes\", in the standard's order.\n\
             pub(in crate::deid) static CONTENT_RULES: [ContentRule; {count}] = ["
        );
        for rule in &self.rules {
            render_rule(&mut out, rule);
        }
        let _ = writeln!(out, "];");

        let mut sorted: Vec<&ContentRule> = self.rules.iter().collect();
        // Stable: the rows of one concept stay in the standard's order.
        sorted.sort_by(|a, b| (&a.scheme, &a.value).cmp(&(&b.scheme, &b.value)));
        let _ = writeln!(
            out,
            "\n/// The rows of [`CONTENT_RULES`] sorted by coding scheme designator and code value \
             (byte-wise), the rows of one concept in the standard's order.\n\
             pub(in crate::deid) static CONTENT_RULES_BY_CODE: [ContentRule; {count}] = ["
        );
        for rule in sorted {
            render_rule(&mut out, rule);
        }
        let _ = writeln!(out, "];");
        out
    }

    /// Appends the section of Table E.3.4-1 to `UNPARSED.md`.
    pub(super) fn render_report(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "\n## Table E.3.4-1, `content_rules.rs`\n\n\
             Every row of Table E.3.4-1 \"Application Level Confidentiality Profile Clean\n\
             Structured Content Option Content Item Concept Name Codes\" that could not be read\n\
             cleanly, or that lacks a cell."
        );
        render_findings(out, &self.findings);
    }
}

/// Splits a Coding Scheme Designator cell into the designator and its Coding Scheme Version:
/// `NCDR [2.0b]` → `("NCDR", Some("2.0b"))` (PS3.16 §6.1), `DCM` → `("DCM", None)`. `None` for a
/// cell with a bracket that is not one non-empty `[CSV]` after a non-empty designator, separated
/// by one space.
fn split_scheme(cell: &str) -> Option<(&str, Option<&str>)> {
    let brackets = ['[', ']'];
    let Some((scheme, rest)) = cell.split_once(" [") else {
        return (!cell.contains(brackets)).then_some((cell, None));
    };
    let version = rest.strip_suffix(']')?;
    let plain = |s: &str| !s.is_empty() && !s.contains(brackets) && s.trim() == s;
    (plain(scheme) && plain(version)).then_some((scheme, Some(version)))
}

/// Appends a rule's Rust expression to `content_rules.rs`.
fn render_rule(out: &mut String, rule: &ContentRule) {
    let version = rule
        .version
        .as_ref()
        .map(|v| format!(".with_scheme_version({v:?})"))
        .unwrap_or_default();
    let options: Vec<String> = rule
        .options
        .iter()
        .map(|(option, action)| format!("({option}, {action})"))
        .collect();
    let _ = writeln!(
        out,
        "    ContentRule {{ code: Code::new({:?}, {:?}, {:?}){version}, value_type: ValueType::{}, \
             retired: {}, in_standard_template: {}, basic: {}, options: &[{}] }},",
        rule.scheme,
        rule.value,
        rule.meaning,
        rule.value_type,
        rule.retired,
        rule.in_template,
        rule.basic,
        options.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use roxmltree::Document;

    use super::super::{FindingKind, Row, find_table, header, rows};
    use super::{Generator, Kind, TABLE, check_header, split_scheme};

    /// The option columns of the pinned edition's Table E.3.4-1.
    const COLUMNS: [(&str, &str); 7] = [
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
    ];

    fn row(cells: &[&str]) -> Row {
        let mut cells: Vec<String> = cells.iter().map(|c| (*c).to_owned()).collect();
        cells.resize(14, String::new());
        Row {
            cells,
            spans: false,
        }
    }

    fn kinds(generator: &Generator) -> Vec<Kind> {
        generator.findings.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn reads_a_row_with_options() {
        let mut g = Generator::default();
        let mut r = row(&["Content Date", "111018", "DCM", "DATE", "N", "Y", "X/D"]);
        r.cells[11] = "K".to_owned();
        r.cells[12] = "C".to_owned();
        g.read_row(&r, &COLUMNS);
        assert_eq!(kinds(&g), []);
        let rule = &g.rules[0];
        assert_eq!(
            (
                rule.scheme.as_str(),
                rule.value.as_str(),
                rule.meaning.as_str()
            ),
            ("DCM", "111018", "Content Date")
        );
        assert_eq!(rule.value_type, "Date");
        assert!(!rule.retired && rule.in_template);
        assert_eq!(rule.basic, "RemoveOrDummy");
        assert_eq!(
            rule.options,
            [
                ("RetainLongitudinalFullDates", "Keep"),
                ("RetainLongitudinalModifiedDates", "Clean")
            ]
        );
    }

    #[test]
    fn leaves_out_rows_it_cannot_read() {
        let mut g = Generator::default();
        g.read_row(
            &Row {
                cells: vec!["Short".to_owned(); 7],
                spans: false,
            },
            &COLUMNS,
        );
        let mut spanning = row(&["Span", "1", "DCM", "TEXT", "N", "Y", "X"]);
        spanning.spans = true;
        g.read_row(&spanning, &COLUMNS);
        g.read_row(
            &row(&["No value", "", "DCM", "TEXT", "N", "Y", "X"]),
            &COLUMNS,
        );
        g.read_row(
            &row(&["No scheme", "1", "", "TEXT", "N", "Y", "X"]),
            &COLUMNS,
        );
        g.read_row(
            &row(&["Bad bracket", "1", "NCDR [2.0b", "TEXT", "N", "Y", "X"]),
            &COLUMNS,
        );
        g.read_row(
            &row(&["Bad type", "1", "DCM", "Text", "N", "Y", "X"]),
            &COLUMNS,
        );
        g.read_row(&row(&["Flag", "1", "DCM", "TEXT", "N", "?", "X"]), &COLUMNS);
        g.read_row(
            &row(&["Basic", "1", "DCM", "TEXT", "N", "Y", "Q"]),
            &COLUMNS,
        );
        assert!(g.rules.is_empty());
        assert_eq!(
            kinds(&g),
            [
                Kind::RowShape,
                Kind::RowShape,
                Kind::RowCode,
                Kind::RowCode,
                Kind::RowScheme,
                Kind::RowValueType,
                Kind::RowFlag,
                Kind::RowBasic
            ]
        );
        assert!(kinds(&g).iter().all(|k| k.dropped()));
    }

    #[test]
    fn keeps_rows_with_a_bad_option_or_no_meaning() {
        let mut g = Generator::default();
        let mut r = row(&["Comment", "121106", "DCM", "TEXT", "N", "Y", "X"]);
        r.cells[13] = "C?".to_owned();
        g.read_row(&r, &COLUMNS);
        g.read_row(
            &row(&["", "121107", "DCM", "TEXT", "N", "Y", "X"]),
            &COLUMNS,
        );
        assert_eq!(g.rules.len(), 2);
        assert!(g.rules[0].options.is_empty());
        assert_eq!(g.rules[1].meaning, "");
        assert_eq!(kinds(&g), [Kind::OptionCode, Kind::NoMeaning]);
        assert!(kinds(&g).iter().all(|k| !k.dropped()));
    }

    #[test]
    fn a_concept_has_a_row_per_value_type() {
        let mut g = Generator::default();
        let rows = [
            ["Clinical Report", "371524004", "SCT", "COMPOSITE"],
            ["Clinical Report", "371524004", "SCT", "TEXT"],
            ["Clinical Report", "371524004", "SCT", "TEXT"],
            ["Clinical Report", "371524004", "LN", "TEXT"],
        ];
        for [meaning, value, scheme, value_type] in rows {
            g.read_row(
                &row(&[meaning, value, scheme, value_type, "N", "Y", "X"]),
                &COLUMNS,
            );
        }
        g.check_unique();
        let kept: Vec<(&str, &str)> = g
            .rules
            .iter()
            .map(|r| (r.scheme.as_str(), r.value_type))
            .collect();
        assert_eq!(
            kept,
            [("SCT", "Composite"), ("SCT", "Text"), ("LN", "Text")]
        );
        assert_eq!(kinds(&g), [Kind::Duplicate]);
        let mut report = String::new();
        g.render_report(&mut report);
        assert!(report.contains("## Table E.3.4-1"), "{report}");
        assert!(report.contains("\n### Left out (1)\n"), "{report}");
    }

    #[test]
    fn splits_a_versioned_designator() {
        let mut g = Generator::default();
        g.read_row(
            &row(&[
                "Admission DateTime",
                "15",
                "NCDR [2.0b]",
                "DATETIME",
                "N",
                "Y",
                "X",
            ]),
            &COLUMNS,
        );
        assert_eq!(kinds(&g), []);
        assert_eq!(g.rules[0].scheme, "NCDR");
        assert_eq!(g.rules[0].version.as_deref(), Some("2.0b"));
        let out = g.render("2026c");
        assert!(
            out.contains(
                "code: Code::new(\"NCDR\", \"15\", \"Admission DateTime\")\
                 .with_scheme_version(\"2.0b\"), value_type: ValueType::DateTime,"
            ),
            "{out}"
        );
    }

    #[test]
    fn splits_designators_and_versions() {
        assert_eq!(split_scheme("DCM"), Some(("DCM", None)));
        assert_eq!(split_scheme("NCDR [2.0b]"), Some(("NCDR", Some("2.0b"))));
        assert_eq!(split_scheme("BI [4.0]"), Some(("BI", Some("4.0"))));
        for bad in [
            "NCDR [2.0b",
            "NCDR 2.0b]",
            "NCDR [2.0b] x",
            "NCDR []",
            " [2.0b]",
            "NCDR  [2.0b]",
            "NCDR [[2.0b]]",
            "NCDR[2.0b]",
        ] {
            assert_eq!(split_scheme(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn renders_the_rows_and_the_sorted_copy() {
        let mut g = Generator::default();
        let mut uid = row(&["Subject UID", "121028", "DCM", "UIDREF", "N", "Y", "X"]);
        uid.cells[7] = "K".to_owned();
        g.read_row(&uid, &COLUMNS);
        g.read_row(
            &row(&["EDD", "11778-8", "LN", "DATE", "N", "Y", "X"]),
            &COLUMNS,
        );
        g.read_row(
            &row(&["Report \"A\"", "121028", "DCM", "TEXT", "Y", "N", "D"]),
            &COLUMNS,
        );
        let out = g.render("2026c");
        assert!(out.starts_with("// @generated"), "{out}");
        assert!(
            out.contains("use crate::deid::Action::{Dummy, Keep, Remove};\n"),
            "{out}"
        );
        assert!(
            out.contains("use crate::deid::ProfileOption::{RetainUids};\n"),
            "{out}"
        );
        let uid_row = "    ContentRule { code: Code::new(\"DCM\", \"121028\", \"Subject UID\"), \
                       value_type: ValueType::UidRef, retired: false, in_standard_template: true, \
                       basic: Remove, options: &[(RetainUids, Keep)] },\n";
        let text_row = "    ContentRule { code: Code::new(\"DCM\", \"121028\", \"Report \\\"A\\\"\"), \
                        value_type: ValueType::Text, retired: true, in_standard_template: false, \
                        basic: Dummy, options: &[] },\n";
        let edd_row = "    ContentRule { code: Code::new(\"LN\", \"11778-8\", \"EDD\"), value_type: \
                       ValueType::Date, retired: false, in_standard_template: true, basic: Remove, \
                       options: &[] },\n";
        assert!(
            out.contains(&format!(
                "[ContentRule; 3] = [\n{uid_row}{edd_row}{text_row}];\n"
            )),
            "{out}"
        );
        assert!(
            out.contains(&format!(
                "CONTENT_RULES_BY_CODE: [ContentRule; 3] = [\n{uid_row}{text_row}{edd_row}];\n"
            )),
            "{out}"
        );
    }

    fn document(header_cells: &[&str]) -> String {
        let ths: String = header_cells
            .iter()
            .map(|h| format!("<th><para><emphasis role=\"bold\">{h}</emphasis></para></th>"))
            .collect();
        format!(
            "<book xmlns:xml=\"http://www.w3.org/XML/1998/namespace\">\
             <table xml:id=\"table_E.3.4-1\"><thead><tr>{ths}</tr></thead><tbody>\
             <tr><td><para>Accession\n   Number</para></td><td/></tr>\
             </tbody></table></book>"
        )
    }

    const LEADING: [&str; 7] = [
        "Code Meaning",
        "Code Value",
        "Coding Scheme Designator",
        "Value Type",
        "Retd. (from <olink targetdoc=\"PS3.16\" targetptr=\"PS3.16\"/>)",
        "In Std. Tpl. (from <olink targetdoc=\"PS3.16\"/>)",
        "Basic Prof.",
    ];

    fn check(header_cells: &[&str]) -> Result<Vec<(&'static str, &'static str)>, String> {
        let xml = document(header_cells);
        let doc = Document::parse(&xml).unwrap();
        check_header(&header(find_table(&doc, TABLE).unwrap()))
    }

    #[test]
    fn checks_the_header() {
        let mut good: Vec<&str> = LEADING.to_vec();
        good.extend(COLUMNS.iter().map(|(column, _)| *column));
        assert_eq!(check(&good), Ok(COLUMNS.to_vec()));
        let xml = document(&good);
        let doc = Document::parse(&xml).unwrap();
        let body = rows(find_table(&doc, TABLE).unwrap());
        assert_eq!(body[0].cells, ["Accession Number", ""]);

        assert_eq!(check(&LEADING), Ok(Vec::new()), "no option column");
        let mut swapped = good.clone();
        swapped.swap(7, 8);
        assert!(check(&swapped).is_err(), "out of Table E.1-1's order");
        let mut repeated = good.clone();
        repeated[8] = repeated[7];
        assert!(check(&repeated).is_err(), "a column twice");
        let mut unknown = good.clone();
        unknown[13] = "Clean Pixel Opt.";
        assert!(check(&unknown).is_err(), "not a column of Table E.1-1");
        assert!(check(&LEADING[..6]).is_err(), "too short");
        let mut renamed = good;
        renamed[3] = "Type";
        assert!(check(&renamed).is_err());
    }
}
