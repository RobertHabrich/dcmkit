//! What PS3.5 §8.2 allows the attributes that describe Pixel Data to say under each compressed
//! transfer syntax, for the `pixel_data` module of `dcmkit::dictionary` (`cargo xtask codegen`).
//!
//! Input: the tables of `part05.xml` that §8.2 gives per codec ([`TABLES`]), "Valid Values of Pixel
//! Data Related Attributes for … Transfer Syntaxes using Standard Photometric Interpretations":
//! Tables 8.2.1-1 (lossy JPEG), 8.2.1-2 (lossless JPEG), 8.2.2-1 (RLE), 8.2.3-1 (JPEG-LS), 8.2.4-1
//! (JPEG 2000), 8.2.14-1 (High-Throughput JPEG 2000) and 8.2.15-1 (JPEG XL). Output:
//! `crates/dcmkit/src/dictionary/generated/pixel_data_tables.rs`: one entry per transfer syntax, in
//! the order the tables first name them, with its table and the Photometric Interpretations its
//! rows allow.
//!
//! A row gives one or more Photometric Interpretations, a paragraph each, for the transfer syntax of
//! its Transfer Syntax UID column; Table 8.2.2-1 has no such column, being about RLE Lossless alone.
//! Cells span rows, so each table is first expanded to a grid ([`Grid`]) that has every cell of every
//! row. Of the other columns (Samples per Pixel, Planar Configuration, Pixel Representation, Bits
//! Allocated, Bits Stored, High Bit) nothing is read, but the grid has them.
//!
//! Nothing is dropped silently: a table or column that is missing, a table of this shape that
//! [`TABLES`] does not list, a row that does not fill the table's columns, a cell without a value, a
//! value that is no Photometric Interpretation, a UID that PS3.6 does not register as a transfer
//! syntax, and a transfer syntax in two tables are errors.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use roxmltree::{Document, Node};

use crate::codegen::constant_name;
use crate::deid::{cell_text, header};
use crate::standard::diff::Record;

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// The tables read, by label, each with the keyword of the transfer syntax it is about where it has
/// no column that says so.
pub(crate) const TABLES: [(&str, Option<&str>); 7] = [
    ("8.2.1-1", None),
    ("8.2.1-2", None),
    ("8.2.2-1", Some("RLELossless")),
    ("8.2.3-1", None),
    ("8.2.4-1", None),
    ("8.2.14-1", None),
    ("8.2.15-1", None),
];
/// The columns read.
const PHOTOMETRIC: &str = "Photometric Interpretation";
const UID: &str = "Transfer Syntax UID";

/// A transfer syntax of PS3.6 Table A-1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TransferSyntax {
    pub(crate) uid: String,
    pub(crate) keyword: String,
    pub(crate) name: String,
}

/// The generated file.
pub(crate) struct Output {
    /// `pixel_data_tables.rs`.
    pub(crate) tables: String,
    /// One line for the codegen summary.
    pub(crate) summary: String,
}

/// What the tables say of one transfer syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Constraints {
    syntax: TransferSyntax,
    /// The label of the table, e.g. `8.2.1-1`.
    table: &'static str,
    photometric: Vec<String>,
}

/// `pixel_data_tables.rs`, from `part05.xml` of `edition_dir`; `syntaxes` are the transfer syntaxes
/// of PS3.6.
pub(crate) fn render(
    edition_dir: &Path,
    edition: &str,
    syntaxes: &[TransferSyntax],
) -> Result<Output, String> {
    let constraints = read_part05(edition_dir, syntaxes)?;
    let summary = format!(
        "{} transfer syntaxes with their Photometric Interpretations",
        constraints.len()
    );
    Ok(Output {
        tables: render_tables(edition, &constraints),
        summary,
    })
}

/// The transfer syntaxes of the tables as `standard diff` compares them: what each allows is what
/// the validator refuses other values for, so a change of it is a behavior change (ADR 0004).
pub(crate) fn records(
    edition_dir: &Path,
    syntaxes: &[TransferSyntax],
) -> Result<Vec<Record>, String> {
    Ok(read_part05(edition_dir, syntaxes)?
        .into_iter()
        .map(|c| {
            Record::new(&c.syntax.uid, format!("{} {}", c.syntax.uid, c.syntax.name))
                .field("table", c.table)
                .behavior_field(PHOTOMETRIC, c.photometric.join(", "))
                .added_is_behavior("values to validate against")
        })
        .collect())
}

fn read_part05(
    edition_dir: &Path,
    syntaxes: &[TransferSyntax],
) -> Result<Vec<Constraints>, String> {
    let path = edition_dir.join("part05.xml");
    let xml = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc = Document::parse(&xml).map_err(|e| format!("{}: {e}", path.display()))?;
    read(&doc, syntaxes).map_err(|e| format!("part05.xml: {e}"))
}

/// Reads the [`TABLES`] of PS3.5 (`doc`).
fn read(doc: &Document<'_>, syntaxes: &[TransferSyntax]) -> Result<Vec<Constraints>, String> {
    // A codec added to §8.2 comes with a table of this shape.
    for table in doc.descendants().filter(|n| n.has_tag_name("table")) {
        let id = table.attribute((XML_NS, "id")).unwrap_or_default();
        if header(table).first().is_some_and(|h| h == PHOTOMETRIC)
            && !TABLES
                .iter()
                .any(|(label, _)| id == format!("table_{label}"))
        {
            return Err(format!(
                "{id}: a table of Photometric Interpretations that codegen does not read; add it to \
                 xtask/src/pixel_data.rs"
            ));
        }
    }
    let mut out: Vec<Constraints> = Vec::new();
    for (label, only) in TABLES {
        let id = format!("table_{label}");
        let table = doc
            .descendants()
            .find(|n| n.has_tag_name("table") && n.attribute((XML_NS, "id")) == Some(&id))
            .ok_or_else(|| format!("table {label} not found"))?;
        read_table(table, label, only, syntaxes, &mut out)
            .map_err(|e| format!("Table {label}: {e}"))?;
    }
    Ok(out)
}

/// Adds what `table`, labeled `label`, says to `out`; `only` is the keyword of the transfer syntax of
/// a table without a [`UID`] column.
fn read_table(
    table: Node<'_, '_>,
    label: &'static str,
    only: Option<&str>,
    syntaxes: &[TransferSyntax],
    out: &mut Vec<Constraints>,
) -> Result<(), String> {
    let grid = Grid::read(table)?;
    let photometric = grid
        .column(PHOTOMETRIC)
        .ok_or_else(|| format!("no column {PHOTOMETRIC:?}"))?;
    let uid = match (grid.column(UID), only) {
        (Some(column), None) => Some(column),
        (None, Some(_)) => None,
        (None, None) => return Err(format!("no column {UID:?}")),
        (Some(_), Some(keyword)) => {
            return Err(format!(
                "has a column {UID:?}, where the table was about {keyword} alone; update codegen"
            ));
        }
    };
    if grid.rows.is_empty() {
        return Err("no rows".to_owned());
    }
    for (index, row) in grid.rows.iter().enumerate() {
        let at = |e: String| format!("row {}: {e}", index + 1);
        let values = values(&row[photometric]).map_err(at)?;
        let named: Vec<&TransferSyntax> = match uid {
            Some(column) => {
                let uids = &row[column];
                if uids.is_empty() {
                    return Err(at(format!("no {UID}")));
                }
                uids.iter()
                    .map(|uid| {
                        syntaxes.iter().find(|s| s.uid == *uid).ok_or_else(|| {
                            at(format!("{uid:?} is no transfer syntax of PS3.6 Table A-1"))
                        })
                    })
                    .collect::<Result<_, _>>()?
            }
            None => {
                let keyword = only.unwrap_or_default();
                let syntax = syntaxes
                    .iter()
                    .find(|s| s.keyword == keyword)
                    .ok_or_else(|| format!("PS3.6 has no transfer syntax {keyword}"))?;
                vec![syntax]
            }
        };
        for syntax in named {
            add(syntax, label, &values, out).map_err(at)?;
        }
    }
    Ok(())
}

/// Adds `values` to what `out` has for `syntax`, each once.
fn add(
    syntax: &TransferSyntax,
    table: &'static str,
    values: &[String],
    out: &mut Vec<Constraints>,
) -> Result<(), String> {
    let index = match out.iter().position(|c| c.syntax == *syntax) {
        Some(index) if out[index].table == table => index,
        Some(index) => {
            return Err(format!(
                "{} is in Table {} too",
                syntax.keyword, out[index].table
            ));
        }
        None => {
            out.push(Constraints {
                syntax: syntax.clone(),
                table,
                photometric: Vec::new(),
            });
            out.len() - 1
        }
    };
    let photometric = &mut out[index].photometric;
    for value in values {
        if !photometric.contains(value) {
            photometric.push(value.clone());
        }
    }
    Ok(())
}

/// The Photometric Interpretations of a cell, a paragraph each. A value is a CS (PS3.5 §6.2) without
/// a space, as every Defined Term of PS3.3 §C.7.6.3.1.2 is but `PALETTE COLOR`: a paragraph of two
/// terms is so told from one.
fn values(cell: &Cell) -> Result<Vec<String>, String> {
    if cell.is_empty() {
        return Err(format!("no {PHOTOMETRIC}"));
    }
    for value in cell {
        let term = value
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            && value.len() <= 16;
        if !term && value != "PALETTE COLOR" {
            return Err(format!("{value:?} is no {PHOTOMETRIC}"));
        }
    }
    Ok(cell.clone())
}

/// The paragraphs of a cell, those without text left out.
type Cell = Vec<String>;

/// A table with every cell of every row, one that spans rows or columns repeated in each.
#[derive(Debug, PartialEq, Eq)]
struct Grid {
    header: Vec<String>,
    rows: Vec<Vec<Cell>>,
}

impl Grid {
    fn read(table: Node<'_, '_>) -> Result<Self, String> {
        let header = header(table);
        let width = header.len();
        let mut rows = Vec::new();
        // The cells of the rows above that go on in this one, by column: for how many rows more.
        let mut carried: Vec<Option<(Cell, usize)>> = vec![None; width];
        let body = table
            .children()
            .filter(|n| n.has_tag_name("tbody"))
            .flat_map(|body| body.children().filter(|n| n.has_tag_name("tr")));
        for (index, tr) in body.enumerate() {
            let at = |e: &str| format!("row {}: {e}", index + 1);
            let mut own = tr.children().filter(|n| n.has_tag_name("td"));
            let mut row: Vec<Cell> = Vec::with_capacity(width);
            while row.len() < width {
                let column = row.len();
                if let Some((cell, left)) = carried[column].take() {
                    if left > 1 {
                        carried[column] = Some((cell.clone(), left - 1));
                    }
                    row.push(cell);
                    continue;
                }
                let td = own.next().ok_or_else(|| at("fewer cells than columns"))?;
                let cell = paragraphs(td);
                let down = span(td, "rowspan").map_err(|e| at(&e))?;
                let across = span(td, "colspan").map_err(|e| at(&e))?;
                let free = carried
                    .get_mut(column..column.saturating_add(across))
                    .filter(|below| below.iter().all(Option::is_none))
                    .ok_or_else(|| at("a cell spans more columns than are free"))?;
                for below in free {
                    if down > 1 {
                        *below = Some((cell.clone(), down - 1));
                    }
                    row.push(cell.clone());
                }
            }
            if own.next().is_some() {
                return Err(at("more cells than columns"));
            }
            rows.push(row);
        }
        if carried.iter().any(Option::is_some) {
            return Err("a cell spans rows past the last".to_owned());
        }
        Ok(Grid { header, rows })
    }

    /// The index of the column headed `name`.
    fn column(&self, name: &str) -> Option<usize> {
        self.header.iter().position(|h| h == name)
    }
}

/// How many rows or columns a cell spans, by its attribute `name`; one if it has none.
fn span(td: Node<'_, '_>, name: &str) -> Result<usize, String> {
    td.attribute(name).map_or(Ok(1), |text| {
        text.parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("{name} {text:?}"))
    })
}

/// The paragraphs of `td`, or its text where it has none.
fn paragraphs(td: Node<'_, '_>) -> Cell {
    let paras: Vec<Node<'_, '_>> = td
        .descendants()
        .filter(|n| n.has_tag_name("para"))
        .collect();
    let texts = if paras.is_empty() {
        vec![cell_text(td)]
    } else {
        paras.into_iter().map(cell_text).collect()
    };
    texts.into_iter().filter(|text| !text.is_empty()).collect()
}

/// `pixel_data_tables.rs`.
fn render_tables(edition: &str, constraints: &[Constraints]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by `cargo xtask codegen` from standard/{edition}/part05.xml (DICOM PS3.5 {edition}).\n\
         // Do not edit; regenerate instead.\n\n\
         use crate::dictionary::pixel_data::PixelDataConstraints;\n\
         use crate::dictionary::uids;\n\n\
         /// What the tables of PS3.5 §8.2 allow under each transfer syntax they name, in their order.\n\
         pub(in crate::dictionary) static PIXEL_DATA_CONSTRAINTS: [PixelDataConstraints; {}] = [",
        constraints.len()
    );
    for c in constraints {
        let _ = writeln!(
            out,
            "    PixelDataConstraints {{ transfer_syntax: uids::{}, table: {:?}, \
             photometric_interpretations: &{:?} }},",
            constant_name(&c.syntax.keyword),
            c.table,
            c.photometric
        );
    }
    out.push_str("];\n");
    out
}

#[cfg(test)]
mod tests {
    use roxmltree::Document;

    use super::{Grid, TABLES, TransferSyntax, read, render_tables};

    const HEAD: &str = "<tr><th><para>Photometric Interpretation</para></th><th>Transfer Syntax</th>\
                        <th>Transfer Syntax UID</th><th>Samples per Pixel</th></tr>";

    fn syntaxes() -> Vec<TransferSyntax> {
        [
            ("1.2.50", "JPEGBaseline8Bit"),
            ("1.2.51", "JPEGExtended12Bit"),
            ("1.2.5", "RLELossless"),
            ("1.2.1", "One"),
            ("1.2.2", "Two"),
            ("1.2.3", "Three"),
            ("1.2.4", "Four"),
            ("1.2.6", "Six"),
        ]
        .into_iter()
        .map(|(uid, keyword)| TransferSyntax {
            uid: uid.to_owned(),
            keyword: keyword.to_owned(),
            name: keyword.to_owned(),
        })
        .collect()
    }

    /// PS3.5 with every table of [`TABLES`], the first of the body `first`.
    fn part05(first: &str) -> String {
        let mut uids = ["1.2.1", "1.2.2", "1.2.3", "1.2.4", "1.2.6"].iter();
        let tables: String = TABLES
            .iter()
            .enumerate()
            .map(|(index, (label, only))| {
                let (head, body) = if index == 0 {
                    (HEAD.to_owned(), first.to_owned())
                } else if only.is_some() {
                    (
                        "<tr><th>Photometric Interpretation</th><th>Samples per Pixel</th></tr>"
                            .to_owned(),
                        "<tr><td><para>RGB</para></td><td>3</td></tr>".to_owned(),
                    )
                } else {
                    let uid = uids.next().expect("a UID per table");
                    (
                        HEAD.to_owned(),
                        format!("<tr><td>RGB</td><td>X</td><td>{uid}</td><td>3</td></tr>"),
                    )
                };
                table(label, &head, &body)
            })
            .collect();
        format!("<book>{tables}</book>")
    }

    fn table(label: &str, head: &str, body: &str) -> String {
        format!(
            "<table xml:id=\"table_{label}\"><thead>{head}</thead><tbody>{body}</tbody></table>"
        )
    }

    /// The Photometric Interpretations read for each transfer syntax of the first table, or the
    /// error.
    fn first(body: &str) -> Result<Vec<(String, Vec<String>)>, String> {
        let xml = part05(body);
        let doc = Document::parse(&xml).unwrap();
        Ok(read(&doc, &syntaxes())?
            .into_iter()
            .filter(|c| c.table == "8.2.1-1")
            .map(|c| (c.syntax.keyword, c.photometric))
            .collect())
    }

    #[test]
    fn a_cell_may_span_rows_and_hold_several_values() {
        let read = first(
            "<tr><td rowspan=\"2\"><para>MONOCHROME1</para><para>MONOCHROME2</para></td>\
             <td>Baseline</td><td><para>1.2.\u{200B}50</para></td><td rowspan=\"2\">1</td></tr>\
             <tr><td>Extended</td><td>1.\u{200B}2.51</td></tr>\
             <tr><td><para>PALETTE COLOR</para></td><td>Extended</td><td>1.2.51</td><td>1</td></tr>\
             <tr><td><para>MONOCHROME2</para><para>RGB</para></td><td>Baseline</td><td>1.2.50</td>\
             <td>3</td></tr>",
        )
        .unwrap();
        let expected = [
            (
                "JPEGBaseline8Bit",
                vec!["MONOCHROME1", "MONOCHROME2", "RGB"],
            ),
            (
                "JPEGExtended12Bit",
                vec!["MONOCHROME1", "MONOCHROME2", "PALETTE COLOR"],
            ),
        ];
        assert_eq!(read.len(), expected.len());
        for ((keyword, values), (expected, terms)) in read.iter().zip(expected) {
            assert_eq!(keyword, expected);
            assert_eq!(*values, terms);
        }
    }

    #[test]
    fn what_cannot_be_read_is_an_error() {
        let row = "<tr><td>RGB</td><td>X</td><td>1.2.50</td><td>3</td></tr>";
        assert!(first(row).is_ok());
        for (body, why) in [
            (String::new(), "no rows"),
            (row.replace("1.2.50", "1.2.99"), "no transfer syntax"),
            (row.replace("1.2.50", ""), "no Transfer Syntax UID"),
            (row.replace("RGB", ""), "no Photometric Interpretation"),
            (
                row.replace("RGB", "RGB YBR_FULL"),
                "is no Photometric Interpretation",
            ),
            (
                row.replace("RGB", "any"),
                "is no Photometric Interpretation",
            ),
            (row.replace("<td>3</td>", ""), "fewer cells"),
            (row.replace("</tr>", "<td>1</td></tr>"), "more cells"),
            (row.replace("<td>X", "<td rowspan=\"2\">X"), "past the last"),
            (row.replace("<td>X", "<td rowspan=\"0\">X"), "rowspan"),
            (
                row.replace("<td>3", "<td colspan=\"2\">3"),
                "more columns than are free",
            ),
            // The transfer syntax of another table.
            (row.replace("1.2.50", "1.2.1"), "is in Table 8.2.1-1 too"),
        ] {
            let error = first(&body).expect_err(why);
            assert!(error.contains(why), "{why}: {error}");
        }
    }

    #[test]
    fn a_missing_table_or_column_and_a_new_table_are_errors() {
        let xml = part05("<tr><td>RGB</td><td>X</td><td>1.2.50</td><td>3</td></tr>");
        let error = |xml: &str| {
            let doc = Document::parse(xml).unwrap();
            read(&doc, &syntaxes()).expect_err("an error")
        };
        assert!(error(&xml.replace("table_8.2.4-1", "table_8.2.4-2")).contains("8.2.4-2"));
        for (label, _) in TABLES {
            let start = xml
                .find(&format!("<table xml:id=\"table_{label}\""))
                .unwrap();
            let end = start + xml[start..].find("</table>").unwrap() + "</table>".len();
            let without = format!("{}{}", &xml[..start], &xml[end..]);
            assert_eq!(error(&without), format!("table {label} not found"));
        }
        assert!(error(&xml.replace("Transfer Syntax UID", "UID")).contains("no column"));
        assert!(
            error(&xml.replacen("Photometric Interpretation", "Interpretation", 1))
                .contains("no column")
        );
        let rle = xml.replace("RLELossless", "").replace(
            "<th>Photometric Interpretation</th><th>Samples per Pixel</th>",
            "<th>Photometric Interpretation</th><th>Transfer Syntax UID</th>",
        );
        assert!(error(&rle).contains("RLELossless alone"));
    }

    #[test]
    fn the_grid_has_every_cell_of_the_other_columns_too() {
        let xml = table(
            "x",
            "<tr><th>A</th><th>B</th><th>C</th></tr>",
            "<tr><td rowspan=\"3\">1</td><td colspan=\"2\" rowspan=\"2\">2</td></tr><tr/>\
             <tr><td>3</td><td>4</td></tr>",
        );
        let doc = Document::parse(&xml).unwrap();
        let grid = Grid::read(doc.root_element()).unwrap();
        let rows: Vec<String> = grid.rows.iter().map(|r| r.concat().join(" ")).collect();
        assert_eq!(rows, ["1 2 2", "1 2 2", "1 3 4"]);
        assert_eq!(grid.column("C"), Some(2));
    }

    #[test]
    fn renders_the_transfer_syntaxes_by_their_constants() {
        let xml = part05(
            "<tr><td><para>MONOCHROME2</para><para>PALETTE COLOR</para></td><td>X</td>\
             <td>1.2.50</td><td>1</td></tr>",
        );
        let doc = Document::parse(&xml).unwrap();
        let out = render_tables("2026c", &read(&doc, &syntaxes()).unwrap());
        assert!(out.starts_with("// @generated"), "{out}");
        assert!(out.contains("[PixelDataConstraints; 7]"), "{out}");
        assert!(
            out.contains(
                "    PixelDataConstraints { transfer_syntax: uids::JPEG_BASELINE8_BIT, table: \
                 \"8.2.1-1\", photometric_interpretations: &[\"MONOCHROME2\", \"PALETTE COLOR\"] },\n"
            ),
            "{out}"
        );
        assert!(
            out.contains("uids::RLE_LOSSLESS, table: \"8.2.2-1\""),
            "{out}"
        );
    }
}
