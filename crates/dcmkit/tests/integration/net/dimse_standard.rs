//! The status codes and Command Fields against the standard's own text: PS3.7 Annex C and Table
//! E.1-1, read from the vendored edition.

// Parsing the whole part is slow under Miri, and there is no `unsafe` here for it to check.
// `dimse_layout.rs` has the limits of the status classes, and runs under it.
#![cfg(not(miri))]

use std::collections::BTreeMap;
use std::path::Path;

use dcmkit::dictionary::EDITION;
use dcmkit::net::dimse::{CommandField, Status, StatusClass};
use roxmltree::{Document, Node};

const DOCBOOK: &str = "http://docbook.org/ns/docbook";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// The status types of PS3.7 Annex C with a code of their own, and the constants for them.
const FIXED: [(&str, Status); 24] = [
    ("Success", Status::SUCCESS),
    ("Cancel", Status::CANCEL),
    ("Attribute List warning", Status::ATTRIBUTE_LIST_WARNING),
    (
        "Attribute Value out of range",
        Status::ATTRIBUTE_VALUE_OUT_OF_RANGE,
    ),
    (
        "Refused: SOP Class not supported",
        Status::SOP_CLASS_NOT_SUPPORTED,
    ),
    ("Class-Instance conflict", Status::CLASS_INSTANCE_CONFLICT),
    ("Duplicate SOP Instance", Status::DUPLICATE_SOP_INSTANCE),
    ("Duplicate invocation", Status::DUPLICATE_INVOCATION),
    ("Invalid argument value", Status::INVALID_ARGUMENT_VALUE),
    ("Invalid Attribute Value", Status::INVALID_ATTRIBUTE_VALUE),
    ("Invalid SOP Instance", Status::INVALID_SOP_INSTANCE),
    ("Missing Attribute", Status::MISSING_ATTRIBUTE),
    ("Missing Attribute Value", Status::MISSING_ATTRIBUTE_VALUE),
    ("Mistyped argument", Status::MISTYPED_ARGUMENT),
    ("No such argument", Status::NO_SUCH_ARGUMENT),
    ("No such Attribute", Status::NO_SUCH_ATTRIBUTE),
    ("No such Event Type", Status::NO_SUCH_EVENT_TYPE),
    ("No such SOP Instance", Status::NO_SUCH_SOP_INSTANCE),
    ("No such SOP Class", Status::NO_SUCH_SOP_CLASS),
    ("Processing Failure", Status::PROCESSING_FAILURE),
    ("Resource limitation", Status::RESOURCE_LIMITATION),
    ("Unrecognized operation", Status::UNRECOGNIZED_OPERATION),
    ("No such Action Type", Status::NO_SUCH_ACTION_TYPE),
    ("Refused: Not authorized", Status::NOT_AUTHORIZED),
];

/// PS3.7 as it is vendored.
fn part07() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../standard")
        .join(EDITION)
        .join("part07.xml");
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The element with this `xml:id`.
fn by_id<'a, 'i>(document: &'a Document<'i>, id: &str) -> Node<'a, 'i> {
    document
        .descendants()
        .find(|node| node.attribute((XML, "id")) == Some(id))
        .unwrap_or_else(|| panic!("no {id}"))
}

/// The descendants of `node` with this name.
fn all<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.descendants()
        .filter(move |node| node.has_tag_name((DOCBOOK, name)))
}

/// The text of a node, its whitespace normalized.
fn text(node: Node<'_, '_>) -> String {
    let all: String = node
        .descendants()
        .filter(Node::is_text)
        .filter_map(|text| text.text())
        .collect();
    all.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The texts of the cells of a row.
fn cells(row: Node<'_, '_>) -> Vec<String> {
    row.children().filter(Node::is_element).map(text).collect()
}

/// The number in a text such as `0122H`.
fn hexadecimal(text: &str) -> Option<u16> {
    let digits = text.strip_suffix('H')?;
    (digits.len() == 4)
        .then(|| u16::from_str_radix(digits, 16).ok())
        .flatten()
}

/// Whether `code` is one of the `alternatives`, such as `0001 or Bxxx`. An `x` stands for any
/// digit.
fn is_one_of(code: u16, alternatives: &str, separator: &str) -> bool {
    let digits = format!("{code:04X}");
    alternatives.split(separator).any(|pattern| {
        assert_eq!(pattern.len(), 4, "{pattern:?}");
        std::iter::zip(pattern.chars(), digits.chars()).all(|(p, d)| p == 'x' || p == d)
    })
}

/// Whether `code` is in a cell of the table of Status Classes.
fn in_class(code: u16, cell: &str) -> bool {
    let Some((before, rest)) = cell.split_once(" (except ") else {
        return is_one_of(code, cell, " or ");
    };
    let (except, after) = rest.split_once(") or ").expect("more after the exception");
    (is_one_of(code, before, " or ") && !is_one_of(code, except, " and "))
        || is_one_of(code, after, " or ")
}

// Covers: REQ-NET-0004
#[test]
fn every_code_has_the_class_of_the_table() {
    let xml = part07();
    let document = Document::parse(&xml).expect("well-formed XML");
    // The first table of the annex, before its sections.
    let table: Vec<(StatusClass, String)> = all(by_id(&document, "chapter_C"), "tr")
        .map(cells)
        .take_while(|cells| cells.len() == 2)
        .map(|cells| {
            let class = match cells[0].as_str() {
                "Success" => StatusClass::Success,
                "Warning" => StatusClass::Warning,
                "Failure" => StatusClass::Failure,
                "Cancel" => StatusClass::Cancel,
                "Pending" => StatusClass::Pending,
                other => panic!("unknown class {other:?}"),
            };
            (class, cells[1].replace("FF00 and FF01", "FF00 or FF01"))
        })
        .collect();
    assert_eq!(table.len(), 5);

    for code in 0..=u16::MAX {
        let classes: Vec<StatusClass> = table
            .iter()
            .filter(|(_, codes)| in_class(code, codes))
            .map(|(class, _)| *class)
            .collect();
        let class = Status::from_code(code).class();
        match classes[..] {
            [] => assert_eq!(class, StatusClass::Unassigned, "{code:04X}"),
            [expected] => assert_eq!(class, expected, "{code:04X}"),
            _ => panic!("{code:04X} has classes {classes:?}"),
        }
    }
}

// Covers: REQ-NET-0004
// Every status type that has a code of its own has a constant, and no other.
#[test]
fn every_fixed_code_has_a_constant() {
    let xml = part07();
    let document = Document::parse(&xml).expect("well-formed XML");
    let mut fixed = BTreeMap::new();
    for section in all(by_id(&document, "chapter_C"), "section") {
        // The sections of a class contain those of its status types.
        if all(section, "section").count() > 1 {
            continue;
        }
        let title = text(all(section, "title").next().expect("a title"));
        let status = all(section, "tr")
            .map(cells)
            .find(|cells| cells[0] == "Status")
            .expect("a Status field");
        let description = status.last().expect("a description");
        if let Some((_, code)) = description.split_once("shall be set to ") {
            let code = hexadecimal(code.trim_end_matches('.')).expect("a code");
            assert_eq!(fixed.insert(title, code), None);
        }
    }
    let constants: BTreeMap<String, u16> = FIXED
        .iter()
        .map(|(title, status)| ((*title).to_owned(), status.code()))
        .collect();
    assert_eq!(constants, fixed);
}

// Covers: REQ-NET-0004
#[test]
fn every_command_field_has_its_name() {
    let xml = part07();
    let document = Document::parse(&xml).expect("well-formed XML");
    let row = all(by_id(&document, "table_E.1-1"), "tr")
        .map(cells)
        .find(|cells| cells[1] == "Command Field")
        .expect("a row for the Command Field");
    let words: Vec<&str> = row.last().expect("a description").split(' ').collect();
    let named: BTreeMap<u16, &str> = words
        .windows(2)
        .filter_map(|pair| Some((hexadecimal(pair[0])?, pair[1])))
        .collect();
    assert_eq!(named.len(), 23);

    for code in 0..=u16::MAX {
        let field = CommandField::from_code(code);
        assert_eq!(field.name(), named.get(&code).copied(), "{code:04X}");
        assert_eq!(field.code(), code);
        assert_eq!(field.is_response(), code >= 0x8000);
    }
    assert!(
        named
            .values()
            .all(|name| name.ends_with("-RQ") || name.ends_with("-RSP"))
    );
}
