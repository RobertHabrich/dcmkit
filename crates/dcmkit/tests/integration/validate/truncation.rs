//! The bound on the number of findings (`ValidateOptions::max_findings`): a data set that breaches
//! a rule in each of many items gives a report of bounded size, which says it was cut short.

use dcmkit::dictionary::{tags, uids};
use dcmkit::iod::iod_for_sop_class;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{
    Report, Rule, Severity, ValidateOptions, validate, validate_against_with, validate_with,
};

/// A Basic Text SR whose content tree is `depth` items deep, with `width` more items beside each
/// item of the chain. No item has its Value Type (0040,A040), Type 1.
fn content_tree(depth: usize, width: usize) -> Dataset<'static> {
    let mut node = Dataset::new();
    for _ in 0..depth {
        let mut items = vec![node];
        items.extend((0..width).map(|_| Dataset::new()));
        node = Dataset::new();
        node.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, items));
    }
    node.set_str(tags::SOP_CLASS_UID, uids::BASIC_TEXT_SR_STORAGE)
        .expect("a UID");
    node
}

/// Asserts that `report` was cut short after `max` findings.
fn assert_truncated(report: &Report, max: usize) {
    assert_eq!(report.findings.len(), max + 1);
    let last = report.findings.last().expect("a finding");
    assert_eq!(last.rule, Rule::Truncated);
    assert_eq!(last.rule.to_string(), "V0003");
    assert_eq!(last.severity, Severity::Warning);
    assert!(last.path.is_empty());
    assert_eq!(last.module, None);
    assert_eq!(
        last.message,
        format!("report truncated after {max} findings")
    );
    let truncations = report
        .findings
        .iter()
        .filter(|f| f.rule == Rule::Truncated)
        .count();
    assert_eq!(truncations, 1);
}

#[test]
fn a_deep_and_wide_content_tree_gives_a_bounded_report() {
    // Covers: REQ-VAL-0007
    let (depth, width) = if cfg!(miri) { (8, 2) } else { (220, 40) };
    let dataset = content_tree(depth, width);

    let max = if cfg!(miri) { 50 } else { 10_000 };
    let report = validate_with(&dataset, &ValidateOptions::new().with_max_findings(max));
    assert_truncated(&report, max);
    if !cfg!(miri) {
        assert_eq!(validate(&dataset), report, "the default bound");
    }

    // Each finding holds its path, one step per level: the report is bounded by the number of
    // findings times the depth.
    let steps: usize = report.findings.iter().map(|f| f.path.steps().len()).sum();
    assert!(steps <= (max + 1) * (depth + 1), "{steps} steps");
    // The walk goes depth first: the deepest items were reached before the bound.
    let deepest = report
        .findings
        .iter()
        .map(|f| f.path.steps().len())
        .max()
        .unwrap_or_default();
    assert_eq!(deepest, depth + 1, "the deepest item's attributes");

    let small = validate_with(&dataset, &ValidateOptions::new().with_max_findings(10));
    assert_truncated(&small, 10);
    assert_eq!(
        small.findings[..10],
        report.findings[..10],
        "the first found"
    );

    let none = validate_with(&dataset, &ValidateOptions::new().with_max_findings(0));
    assert_truncated(&none, 0);
}

#[test]
fn a_finding_replaced_by_a_stricter_one_counts_once() {
    // Covers: REQ-VAL-0007
    // In the VL Whole Slide Microscopy Image IOD, Manufacturer (0008,0070) is Type 2 in the
    // General Equipment Module and Type 1 in the Enhanced General Equipment Module after it: the
    // first finding about it, V0103, is replaced by V0101 in its place.
    let iod = iod_for_sop_class(uids::VL_WHOLE_SLIDE_MICROSCOPY_IMAGE_STORAGE).expect("an IOD");
    let dataset = Dataset::new();
    let all = validate_against_with(&dataset, iod, &ValidateOptions::new());
    assert!(!all.findings.iter().any(|f| f.rule == Rule::Truncated));
    let manufacturer: Vec<_> = all
        .findings
        .iter()
        .filter(|f| f.path.to_string() == "(0008,0070)")
        .collect();
    assert_eq!(manufacturer.len(), 1, "{manufacturer:#?}");
    assert_eq!(manufacturer[0].rule, Rule::TypeOneAbsent);
    assert_eq!(
        manufacturer[0].module.map(|m| m.name),
        Some("Enhanced General Equipment Module")
    );

    // Exactly as many findings as the bound: not cut short, although more were made.
    let count = all.findings.len();
    let exact = validate_against_with(
        &dataset,
        iod,
        &ValidateOptions::new().with_max_findings(count),
    );
    assert_eq!(exact, all);

    let one_less = validate_against_with(
        &dataset,
        iod,
        &ValidateOptions::new().with_max_findings(count - 1),
    );
    assert_truncated(&one_less, count - 1);
    assert_eq!(one_less.findings[..count - 1], all.findings[..count - 1]);
}

#[test]
fn a_sop_class_finding_counts_too() {
    // Covers: REQ-VAL-0007
    let report = validate_with(
        &Dataset::new(),
        &ValidateOptions::new().with_max_findings(0),
    );
    assert_truncated(&report, 0);
    assert_eq!(report.iod, None);
}
