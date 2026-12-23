//! PS3.15 Table E.3.10-1 "Safe Private Attributes" (§E.3.10, the Retain Safe Private Option),
//! into `crates/dcmkit/src/deid/generated/safe_private.rs`.
//!
//! Per row: the Data Element `(gggg,xxee)` as its group and the offset `ee` within the block its
//! Private Creator reserves (the block number `xx` is assigned per data set, PS3.5 §7.8.1), the
//! Private Creator, the VR(s) (`OW/OB` is two), the VM and the Meaning. The header must be
//! [`HEADER`]; a different header is an error. The rows are generated in the standard's order,
//! with an index sorted by (creator, group, element) for the lookup.
//!
//! A row is left out if its Data Element is not one private element (a range of elements
//! included), it has no Private Creator, or an earlier row has its key; a row whose VR, VM or
//! Meaning is missing or cannot be read is kept without it. Each is a finding of `UNPARSED.md`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::{Finding, FindingKind, Row, quote, render_findings};
use crate::codegen::{Vm, parse_vm, vm_expr, vm_text, vr_variant};
use crate::standard::diff::Record;

/// PS3.15 Table E.3.10-1, the safe private attributes.
pub(super) const TABLE: &str = "table_E.3.10-1";
/// The columns of Table E.3.10-1.
const HEADER: [&str; 5] = ["Data Element", "Private Creator", "VR", "VM", "Meaning"];
/// The VRs of PS3.5 Table 6.2-1, each a `dcmkit::core::Vr` variant.
const VRS: [&str; 34] = [
    "AE", "AS", "AT", "CS", "DA", "DS", "DT", "FD", "FL", "IS", "LO", "LT", "OB", "OD", "OF", "OL",
    "OV", "OW", "PN", "SH", "SL", "SQ", "SS", "ST", "SV", "TM", "UC", "UI", "UL", "UN", "UR", "US",
    "UT", "UV",
];
/// The odd groups that are not private groups (PS3.5 §7.1).
const NOT_PRIVATE: [u16; 5] = [0x0001, 0x0003, 0x0005, 0x0007, 0xFFFF];
/// The longest Private Creator value: it is an LO (PS3.5 §7.8.1, Table 6.2-1).
const CREATOR_LIMIT: usize = 64;

/// Table E.3.10-1's header must be [`HEADER`].
pub(super) fn check_header(header: &[String]) -> Result<(), String> {
    if header.iter().map(String::as_str).eq(HEADER) {
        Ok(())
    } else {
        Err(format!(
            "part15.xml: Table E.3.10-1 has the columns {header:?}, expected {HEADER:?}; update \
             the generator and dcmkit::deid::SafePrivate"
        ))
    }
}

/// One row of Table E.3.10-1, as generated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SafePrivate {
    creator: String,
    group: u16,
    element: u8,
    /// The VR codes, e.g. `["OW", "OB"]`.
    vrs: Vec<&'static str>,
    vm: Option<Vm>,
    meaning: String,
    /// The row as written, for findings.
    quoted: String,
}

/// The kinds of findings of Table E.3.10-1, in the order `UNPARSED.md` lists them. Each says
/// what was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    RowShape,
    Range,
    RowElement,
    NotPrivate,
    RowCreator,
    Duplicate,
    RowVr,
    NoVr,
    RowVm,
    NoVm,
    NoMeaning,
}

impl FindingKind for Kind {
    fn dropped(self) -> bool {
        self <= Kind::Duplicate
    }

    fn title(self) -> &'static str {
        match self {
            Kind::RowShape => {
                "Rows that do not have the table's 5 cells, or have a cell spanning rows or \
                 columns: left out"
            }
            Kind::Range => "Rows whose Data Element is a range of elements: left out",
            Kind::RowElement => {
                "Rows whose Data Element is not one private element `(gggg,xxee)`: left out"
            }
            Kind::NotPrivate => {
                "Rows whose group is not a private group (an odd group other than 0001, 0003, \
                 0005, 0007 and FFFF; PS3.5 §7.1): left out"
            }
            Kind::RowCreator => {
                "Rows whose Private Creator is empty or no LO value (longer than 64 characters, \
                 or with a backslash): left out"
            }
            Kind::Duplicate => {
                "Rows whose Private Creator, group and element an earlier row already has: the \
                 first row is kept"
            }
            Kind::RowVr => {
                "Rows whose VR is not one VR of PS3.5 Table 6.2-1, or several separated by `/` or \
                 `or`: kept without a VR"
            }
            Kind::NoVr => "Rows without a VR: kept without a VR",
            Kind::RowVm => "Rows whose VM cannot be read: kept without a VM",
            Kind::NoVm => "Rows without a VM: kept without a VM",
            Kind::NoMeaning => "Rows without a Meaning: kept with an empty meaning",
        }
    }
}

#[derive(Default)]
pub(super) struct Generator {
    pub(super) rows: Vec<SafePrivate>,
    pub(super) findings: Vec<Finding<Kind>>,
}

impl Generator {
    fn finding(&mut self, kind: Kind, what: String) {
        self.findings.push(Finding { kind, what });
    }

    /// Reads one body row of Table E.3.10-1 into a safe private attribute, or a finding.
    pub(super) fn read_row(&mut self, row: &Row) {
        let quoted = quote(&row.cells.join(" | "));
        let cells: &[String; 5] = match row.cells.as_slice().try_into() {
            Ok(cells) if !row.spans => cells,
            _ => return self.finding(Kind::RowShape, quoted),
        };
        let [element, creator, vr, vm, meaning] = cells;
        if element.contains('-') {
            return self.finding(Kind::Range, quoted);
        }
        let Some((group, offset)) = parse_element(element) else {
            return self.finding(Kind::RowElement, quoted);
        };
        if group & 1 == 0 || NOT_PRIVATE.contains(&group) {
            return self.finding(Kind::NotPrivate, quoted);
        }
        if creator.is_empty() || creator.chars().count() > CREATOR_LIMIT || creator.contains('\\') {
            return self.finding(Kind::RowCreator, quoted);
        }
        let vrs = if vr.is_empty() {
            self.finding(Kind::NoVr, quoted.clone());
            Vec::new()
        } else if let Some(vrs) = parse_vrs(vr) {
            vrs
        } else {
            self.finding(Kind::RowVr, quoted.clone());
            Vec::new()
        };
        let vm = match parse_vm(vm) {
            Ok(Some(vm)) => Some(vm),
            Ok(None) => {
                self.finding(Kind::NoVm, quoted.clone());
                None
            }
            Err(_) => {
                self.finding(Kind::RowVm, quoted.clone());
                None
            }
        };
        if meaning.is_empty() {
            self.finding(Kind::NoMeaning, quoted.clone());
        }
        self.rows.push(SafePrivate {
            creator: creator.clone(),
            group,
            element: offset,
            vrs,
            vm,
            meaning: meaning.clone(),
            quoted,
        });
    }

    /// Leaves out every row whose (creator, group, element) an earlier row already has.
    pub(super) fn check_unique(&mut self) {
        let mut seen = BTreeSet::new();
        let mut kept = Vec::with_capacity(self.rows.len());
        for row in std::mem::take(&mut self.rows) {
            if seen.insert((row.creator.clone(), row.group, row.element)) {
                kept.push(row);
            } else {
                self.finding(Kind::Duplicate, row.quoted.clone());
            }
        }
        self.rows = kept;
    }

    /// The records of `Records::safe_private`, in the table's order.
    pub(super) fn records(&self) -> Vec<Record> {
        self.rows
            .iter()
            .map(|row| {
                let key = format!("({:04X},xx{:02X}) {}", row.group, row.element, row.creator);
                Record::new(&key, format!("{key} {}", row.meaning))
                    .field("VR", row.vrs.join(" or "))
                    .field("VM", vm_text(row.vm))
                    .field("meaning", &row.meaning)
            })
            .collect()
    }

    /// `safe_private.rs`.
    pub(super) fn render(&self, edition: &str) -> Result<String, String> {
        let count = self.rows.len();
        if u16::try_from(count).is_err() {
            return Err(format!(
                "{count} safe private attributes do not fit the u16 index"
            ));
        }
        let mut out = String::new();
        let _ = writeln!(
            out,
            "// @generated by `cargo xtask codegen` from standard/{edition}/part15.xml (DICOM PS3.15 {edition}).\n\
             // Do not edit; regenerate instead. What was not read cleanly is in UNPARSED.md.\n"
        );
        if self.rows.iter().any(|r| !r.vrs.is_empty()) {
            let _ = writeln!(out, "use crate::core::Vr;");
        }
        if self.rows.iter().any(|r| r.vm.is_some()) {
            let _ = writeln!(out, "use crate::dictionary::Vm;");
        }
        let _ = writeln!(
            out,
            "\nuse crate::deid::SafePrivate;\n\n\
             /// PS3.15 Table E.3.10-1 \"Safe Private Attributes\", in the standard's order.\n\
             pub(in crate::deid) static SAFE_PRIVATE: [SafePrivate; {count}] = ["
        );
        for row in &self.rows {
            let vrs: Vec<String> = row.vrs.iter().map(|v| vr_variant(v)).collect();
            let _ = writeln!(
                out,
                "    SafePrivate {{ creator: {:?}, group: 0x{:04X}, element: 0x{:02X}, vrs: &[{}], \
                 vm: {}, meaning: {:?} }},",
                row.creator,
                row.group,
                row.element,
                vrs.join(", "),
                vm_expr(row.vm),
                row.meaning
            );
        }
        let _ = writeln!(out, "];");

        let mut keyed: Vec<(&str, u16, u8, usize)> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.creator.as_str(), r.group, r.element, i))
            .collect();
        keyed.sort_unstable();
        let _ = writeln!(
            out,
            "\n/// The rows of [`SAFE_PRIVATE`] sorted by private creator (byte-wise), group and \
             element: the key and the row's index.\n\
             pub(in crate::deid) static SAFE_PRIVATE_BY_KEY: [(&str, u16, u8, u16); {count}] = ["
        );
        for (creator, group, element, i) in keyed {
            let _ = writeln!(
                out,
                "    ({creator:?}, 0x{group:04X}, 0x{element:02X}, {i}),"
            );
        }
        let _ = writeln!(out, "];");
        Ok(out)
    }

    /// Appends the section of Table E.3.10-1 to `UNPARSED.md`.
    pub(super) fn render_report(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "\n## Table E.3.10-1, `safe_private.rs`\n\n\
             Every row of Table E.3.10-1 \"Safe Private Attributes\" that could not be read\n\
             cleanly, or that lacks a cell."
        );
        render_findings(out, &self.findings);
    }
}

/// Parses `(gggg,xxee)`: the group and the offset `ee` of the element within its block, the
/// block number written `xx` (or `XX`).
fn parse_element(text: &str) -> Option<(u16, u8)> {
    let inner = text.strip_prefix('(')?.strip_suffix(')')?;
    let (group, element) = inner.split_once(',')?;
    let offset = element
        .strip_prefix("xx")
        .or_else(|| element.strip_prefix("XX"))?;
    let hex =
        |digits: &str, len| digits.len() == len && digits.chars().all(|c| c.is_ascii_hexdigit());
    if !hex(group, 4) || !hex(offset, 2) {
        return None;
    }
    Some((
        u16::from_str_radix(group, 16).ok()?,
        u8::from_str_radix(offset, 16).ok()?,
    ))
}

/// `"DS"` → `["DS"]`, `"OW/OB"` and `"OW or OB"` → `["OW", "OB"]`; `None` if a part is not a VR
/// of [`VRS`].
fn parse_vrs(text: &str) -> Option<Vec<&'static str>> {
    text.split('/')
        .flat_map(|part| part.split(" or "))
        .map(|code| VRS.iter().copied().find(|vr| *vr == code.trim()))
        .collect()
}

#[cfg(test)]
mod tests {
    use roxmltree::Document;

    use super::super::{FindingKind, Row, find_table, header, rows};
    use super::{Generator, Kind, TABLE, check_header, parse_element, parse_vrs};
    use crate::codegen::Vm;

    fn row(cells: &[&str]) -> Row {
        Row {
            cells: cells.iter().map(|c| (*c).to_owned()).collect(),
            spans: false,
        }
    }

    fn kinds(generator: &Generator) -> Vec<Kind> {
        generator.findings.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn reads_a_row() {
        let mut g = Generator::default();
        g.read_row(&row(&[
            "(7053,xx00)",
            "Philips PET Private Group",
            "DS",
            "1",
            "SUV Factor",
        ]));
        g.read_row(&row(&[
            "(2001,xx7d)",
            "Philips Imaging DD 001",
            "OW/OB",
            "4-n",
            "Frame Pixel Data",
        ]));
        assert_eq!(kinds(&g), []);
        let suv = &g.rows[0];
        assert_eq!(
            (suv.creator.as_str(), suv.group, suv.element),
            ("Philips PET Private Group", 0x7053, 0x00)
        );
        assert_eq!(suv.vrs, ["DS"]);
        assert_eq!(suv.vm, Some(Vm::Fixed(1)));
        assert_eq!(suv.meaning, "SUV Factor");
        let frame = &g.rows[1];
        assert_eq!((frame.group, frame.element), (0x2001, 0x7D));
        assert_eq!(frame.vrs, ["OW", "OB"]);
        assert_eq!(frame.vm, Some(Vm::Unbounded { min: 4, step: 1 }));
    }

    #[test]
    fn keeps_rows_without_a_vr_vm_or_meaning() {
        let mut g = Generator::default();
        g.read_row(&row(&["(0119,xx11)", "SC2000", "", "1", "Stage Timer"]));
        g.read_row(&row(&["(0119,xx12)", "SC2000", "XY", "", ""]));
        g.read_row(&row(&["(0119,xx13)", "SC2000", "DS/QQ", "many", "Vector"]));
        assert_eq!(g.rows.len(), 3);
        assert!(g.rows.iter().all(|r| r.vrs.is_empty()));
        assert_eq!(g.rows[0].vm, Some(Vm::Fixed(1)));
        assert_eq!(g.rows[1].vm, None);
        assert_eq!(g.rows[1].meaning, "");
        assert_eq!(g.rows[2].vm, None);
        assert_eq!(
            kinds(&g),
            [
                Kind::NoVr,
                Kind::RowVr,
                Kind::NoVm,
                Kind::NoMeaning,
                Kind::RowVr,
                Kind::RowVm
            ]
        );
        assert!(kinds(&g).iter().all(|k| !k.dropped()));
    }

    #[test]
    fn leaves_out_rows_it_cannot_read() {
        let mut g = Generator::default();
        g.read_row(&row(&["(7053,xx00)", "Creator", "DS", "1"]));
        let mut spanning = row(&["(7053,xx00)", "Creator", "DS", "1", "SUV"]);
        spanning.spans = true;
        g.read_row(&spanning);
        g.read_row(&row(&["(0019,xx10-xx1f)", "Creator", "DS", "1", "Range"]));
        g.read_row(&row(&["(0019,1010)", "Creator", "DS", "1", "Block fixed"]));
        g.read_row(&row(&["(0018,xx10)", "Creator", "DS", "1", "Even"]));
        g.read_row(&row(&["(0007,xx10)", "Creator", "DS", "1", "Not private"]));
        g.read_row(&row(&["(0019,xx10)", "", "DS", "1", "No creator"]));
        g.read_row(&row(&["(0019,xx10)", "A\\B", "DS", "1", "Backslash"]));
        let long = "C".repeat(65);
        g.read_row(&row(&["(0019,xx10)", &long, "DS", "1", "Too long"]));
        assert!(g.rows.is_empty());
        assert_eq!(
            kinds(&g),
            [
                Kind::RowShape,
                Kind::RowShape,
                Kind::Range,
                Kind::RowElement,
                Kind::NotPrivate,
                Kind::NotPrivate,
                Kind::RowCreator,
                Kind::RowCreator,
                Kind::RowCreator
            ]
        );
        assert!(kinds(&g).iter().all(|k| k.dropped()));
    }

    #[test]
    fn keeps_the_first_of_two_rows_with_one_key() {
        let mut g = Generator::default();
        g.read_row(&row(&["(0019,xx10)", "Creator", "DS", "1", "First"]));
        g.read_row(&row(&["(0019,xx10)", "Creator", "IS", "1", "Second"]));
        g.read_row(&row(&[
            "(0019,xx10)",
            "creator",
            "IS",
            "1",
            "Other creator",
        ]));
        g.read_row(&row(&[
            "(0019,XX11)",
            "Creator",
            "IS",
            "1",
            "Other element",
        ]));
        g.check_unique();
        let meanings: Vec<&str> = g.rows.iter().map(|r| r.meaning.as_str()).collect();
        assert_eq!(meanings, ["First", "Other creator", "Other element"]);
        assert_eq!(kinds(&g), [Kind::Duplicate]);
        let mut report = String::new();
        g.render_report(&mut report);
        assert!(report.contains("## Table E.3.10-1"), "{report}");
        assert!(report.contains("\n### Left out (1)\n"), "{report}");
        assert!(
            report.contains("| (0019,xx10) \\| Creator \\| IS"),
            "{report}"
        );
    }

    #[test]
    fn renders_the_rows_and_the_sorted_index() {
        let mut g = Generator::default();
        g.read_row(&row(&[
            "(7053,xx00)",
            "Philips PET",
            "DS",
            "1",
            "SUV \"Factor\"",
        ]));
        g.read_row(&row(&["(00E1,xx21)", "ELSCINT1", "OW/OB", "1-2", "DLP"]));
        g.read_row(&row(&["(0019,xx0a)", "ELSCINT1", "", "", ""]));
        let out = g.render("2026c").unwrap();
        assert!(out.starts_with("// @generated"), "{out}");
        assert!(out.contains("use crate::core::Vr;\nuse crate::dictionary::Vm;\n"));
        assert!(out.contains(
            "    SafePrivate { creator: \"Philips PET\", group: 0x7053, element: 0x00, vrs: \
             &[Vr::Ds], vm: Some(Vm::fixed(1)), meaning: \"SUV \\\"Factor\\\"\" },\n"
        ));
        assert!(
            out.contains(
                "vrs: &[Vr::Ow, Vr::Ob], vm: Some(Vm::range(1, 2)), meaning: \"DLP\" },\n"
            )
        );
        assert!(out.contains("element: 0x0A, vrs: &[], vm: None, meaning: \"\" },\n"));
        assert!(out.contains(
            "[(&str, u16, u8, u16); 3] = [\n    (\"ELSCINT1\", 0x0019, 0x0A, 2),\n    \
             (\"ELSCINT1\", 0x00E1, 0x21, 1),\n    (\"Philips PET\", 0x7053, 0x00, 0),\n];\n"
        ));

        let mut bare = Generator::default();
        bare.read_row(&row(&["(0019,xx0a)", "ELSCINT1", "", "", ""]));
        let out = bare.render("2026c").unwrap();
        assert!(!out.contains("use crate::core::Vr;"), "{out}");
        assert!(!out.contains("use crate::dictionary::Vm;"), "{out}");
    }

    #[test]
    fn parses_private_elements() {
        assert_eq!(parse_element("(2001,xx0a)"), Some((0x2001, 0x0A)));
        assert_eq!(parse_element("(00E1,XX21)"), Some((0x00E1, 0x21)));
        assert_eq!(parse_element("(2001,100a)"), None);
        assert_eq!(parse_element("(2001,xx0)"), None);
        assert_eq!(parse_element("(2001,xx+a)"), None);
        assert_eq!(parse_element("(201,xx0a)"), None);
        assert_eq!(parse_element("2001,xx0a"), None);
        assert_eq!(parse_element("(2001xx0a)"), None);
    }

    #[test]
    fn parses_vrs() {
        assert_eq!(parse_vrs("DS"), Some(vec!["DS"]));
        assert_eq!(parse_vrs("OW/OB"), Some(vec!["OW", "OB"]));
        assert_eq!(parse_vrs("US or SS"), Some(vec!["US", "SS"]));
        assert_eq!(parse_vrs("ds"), None);
        assert_eq!(parse_vrs("OW/"), None);
    }

    fn document(header_cells: &[&str]) -> String {
        let ths: String = header_cells
            .iter()
            .map(|h| format!("<th><para><emphasis role=\"bold\">{h}</emphasis></para></th>"))
            .collect();
        format!(
            "<book xmlns:xml=\"http://www.w3.org/XML/1998/namespace\">\
             <table xml:id=\"table_E.3.10-1\"><thead><tr>{ths}</tr></thead><tbody>\
             <tr><td><para>(7053,xx00)</para></td><td><para>Philips PET\n   Private Group</para>\
             </td><td><para>DS</para></td><td><para>1</para></td><td><para>SUV</para></td></tr>\
             </tbody></table></book>"
        )
    }

    #[test]
    fn checks_the_header() {
        let good = ["Data Element", "Private Creator", "VR", "VM", "Meaning"];
        let xml = document(&good);
        let doc = Document::parse(&xml).unwrap();
        let table = find_table(&doc, TABLE).unwrap();
        assert_eq!(check_header(&header(table)), Ok(()));
        let body = rows(table);
        assert_eq!(body[0].cells[1], "Philips PET Private Group");

        let xml = document(&["Data Element", "Private Creator", "VR", "VM", "Condition"]);
        let doc = Document::parse(&xml).unwrap();
        assert!(check_header(&header(find_table(&doc, TABLE).unwrap())).is_err());
        assert!(check_header(&header(find_table(&doc, TABLE).unwrap())[..4]).is_err());
    }
}
