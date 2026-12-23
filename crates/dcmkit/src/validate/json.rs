//! The JSON form of a [`Report`] (RFC 8259), written by hand: the library takes no serialization
//! dependency for a handful of fixed shapes.

use std::fmt::Write as _;

use crate::object::TagPath;
use crate::validate::finding::Finding;
use crate::validate::report::Report;

/// Appends `value` to `out` as a JSON string: quoted, with `"`, `\` and the control characters
/// escaped (RFC 8259 §7). Everything else is written as it is, in UTF-8.
pub(in crate::validate) fn string(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                // Writing to a `String` cannot fail.
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Appends `{"name":…,"section":…}`.
fn named_section(out: &mut String, name: &str, section: &str) {
    out.push_str("{\"name\":");
    string(out, name);
    out.push_str(",\"section\":");
    string(out, section);
    out.push('}');
}

/// Appends the steps of `path` as an array of `{"tag":"GGGGEEEE"}` objects, with `"item"` on
/// the steps that go into an item. The tags are written as the DICOM JSON Model writes them
/// (PS3.18 §F.2.1.1).
fn path_steps(out: &mut String, path: &TagPath) {
    out.push('[');
    for (index, step) in path.steps().iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"tag\":\"{:04X}{:04X}\"",
            step.tag.group, step.tag.element
        );
        if let Some(item) = step.item {
            let _ = write!(out, ",\"item\":{item}");
        }
        out.push('}');
    }
    out.push(']');
}

/// Appends `finding` as a JSON object.
pub(in crate::validate) fn finding(out: &mut String, finding: &Finding) {
    out.push_str("{\"rule\":");
    string(out, &finding.rule.to_string());
    out.push_str(",\"severity\":");
    string(out, finding.severity.as_str());
    out.push_str(",\"part\":");
    string(out, finding.part.as_str());
    out.push_str(",\"path\":");
    string(out, &finding.path.to_string());
    out.push_str(",\"pathSteps\":");
    path_steps(out, &finding.path);
    out.push_str(",\"message\":");
    string(out, &finding.message);
    out.push_str(",\"clause\":");
    string(out, finding.clause);
    out.push_str(",\"module\":");
    match finding.module {
        Some(module) => named_section(out, module.name, module.section),
        None => out.push_str("null"),
    }
    out.push('}');
}

/// Appends `report` as a JSON object.
pub(in crate::validate) fn report(out: &mut String, report: &Report) {
    out.push_str("{\"iod\":");
    match report.iod {
        Some(iod) => named_section(out, iod.name, iod.section),
        None => out.push_str("null"),
    }
    out.push_str(",\"findings\":[");
    for (index, found) in report.findings.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        finding(out, found);
    }
    out.push_str("]}");
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

        /// Any string survives the trip through the writer and a JSON parser.
        #[test]
        fn strings_parse_back(value in any::<String>()) {
            // Covers: REQ-VAL-0007
            let mut out = String::new();
            super::string(&mut out, &value);
            let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
            prop_assert_eq!(parsed.as_str(), Some(value.as_str()));
        }
    }

    #[test]
    fn control_characters_are_escaped() {
        // Covers: REQ-VAL-0007
        let mut out = String::new();
        super::string(&mut out, "a\"b\\c\nd\u{1}e\u{7f}§");
        assert_eq!(out, "\"a\\\"b\\\\c\\nd\\u0001e\u{7f}§\"");
    }
}
