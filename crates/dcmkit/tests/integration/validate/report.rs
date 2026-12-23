//! Finding the IOD from the SOP Class UID, and the JSON form of a report (REQ-VAL-0007).

use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Finding, Report, Rule, Severity, TagPath, validate};

/// A data set whose SOP Class UID is the element `sop_class`.
fn with_sop_class(sop_class: Option<DataElement<'static>>) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")
        .expect("a UID");
    if let Some(element) = sop_class {
        dataset.insert(element);
    }
    dataset
}

/// The one finding of `report`, which has no IOD, but for those about value formats (V03xx),
/// which an unreadable SOP Class UID may have too.
fn only_finding(report: &Report) -> &Finding {
    assert_eq!(report.iod, None);
    let found: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|finding| !(300..400).contains(&finding.rule.number()))
        .collect();
    assert_eq!(found.len(), 1, "{:#?}", report.findings);
    found[0]
}

#[test]
fn a_data_set_without_a_readable_sop_class_has_no_iod() {
    // Covers: REQ-VAL-0007
    let uid = |bytes: &[u8]| {
        Some(DataElement::bytes(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            bytes.to_vec(),
        ))
    };
    for (element, problem) in [
        (None, "is absent"),
        (uid(b""), "is empty"),
        (uid(b"\0\0"), "is empty"),
        (uid(&[0xFF, 0x00]), "is not text"),
        (
            Some(DataElement::sequence(tags::SOP_CLASS_UID, vec![])),
            "holds no value",
        ),
    ] {
        let sequence = element.as_ref().is_some_and(|e| e.vr == Vr::Sq);
        let mut report = validate(&with_sop_class(element));
        if sequence {
            // A UI encoded as SQ is a VR mismatch too, which the checks without an IOD find.
            let mismatch = report.findings.pop().expect("two findings");
            assert_eq!(mismatch.rule, Rule::VrMismatch);
            assert_eq!(mismatch.path, TagPath::element(tags::SOP_CLASS_UID));
        }
        let finding = only_finding(&report);
        assert_eq!(finding.rule, Rule::NoSopClass);
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(finding.clause, "PS3.3 §C.12.1");
        assert_eq!(finding.path, TagPath::element(tags::SOP_CLASS_UID));
        assert_eq!(finding.module, None);
        assert!(
            finding.message.contains(problem),
            "{problem}: {}",
            finding.message
        );
    }
}

#[test]
fn a_sop_class_without_an_iod_is_reported() {
    // Covers: REQ-VAL-0007
    let uid = |value: &str| {
        Some(DataElement::bytes(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            value.as_bytes().to_vec(),
        ))
    };
    for (value, what) in [
        (
            "1.2.826.0.1.3680043.9.9999.3\0",
            "no SOP Class of the standard",
        ),
        (uids::VERIFICATION, "stores no composite IOD"),
    ] {
        let report = validate(&with_sop_class(uid(value)));
        let finding = only_finding(&report);
        assert_eq!(finding.rule, Rule::UnknownSopClass);
        assert_eq!(finding.severity, Severity::Warning);
        assert_eq!(finding.clause, "PS3.4 §B.5");
        assert_eq!(finding.path, TagPath::element(tags::SOP_CLASS_UID));
        assert!(
            finding.message.contains(what),
            "{what}: {}",
            finding.message
        );
        assert!(
            finding.message.contains(value.trim_end_matches('\0')),
            "{}",
            finding.message
        );
    }
}

#[test]
fn the_sop_class_uid_padding_is_ignored() {
    // Covers: REQ-VAL-0007
    let mut padded = uids::CT_IMAGE_STORAGE.as_bytes().to_vec();
    if padded.len() % 2 == 1 {
        padded.push(0);
    }
    let element = DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, padded);
    let report = validate(&with_sop_class(Some(element)));
    assert_eq!(report.iod.map(|iod| iod.name), Some("CT Image IOD"));
}

#[test]
fn a_report_writes_json_with_every_field() {
    // Covers: REQ-VAL-0007
    let mut item = Dataset::new();
    item.set_str(tags::REFERENCED_SOP_INSTANCE_UID, "1.2.3")
        .expect("a UID");
    let mut dataset = with_sop_class(Some(DataElement::bytes(
        tags::SOP_CLASS_UID,
        Vr::Ui,
        uids::CT_IMAGE_STORAGE.as_bytes().to_vec(),
    )));
    dataset.insert(DataElement::sequence(
        tags::REFERENCED_STUDY_SEQUENCE,
        vec![Dataset::new(), item],
    ));
    let report = validate(&dataset);
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).expect("valid JSON");

    assert_eq!(json["iod"]["name"], "CT Image IOD");
    assert_eq!(json["iod"]["section"], "A.3");
    let findings = json["findings"].as_array().expect("an array");
    assert_eq!(findings.len(), report.findings.len());
    for (written, finding) in findings.iter().zip(&report.findings) {
        assert_eq!(written["rule"], finding.rule.to_string());
        assert_eq!(written["severity"], finding.severity.as_str());
        assert_eq!(written["path"], finding.path.to_string());
        assert_eq!(written["message"], finding.message.as_str());
        assert_eq!(written["clause"], finding.clause);
        let module = finding.module.expect("every presence finding has one");
        assert_eq!(written["module"]["name"], module.name);
        assert_eq!(written["module"]["section"], module.section);
        let steps = written["pathSteps"].as_array().expect("an array");
        assert_eq!(steps.len(), finding.path.steps().len());
    }

    let nested = findings
        .iter()
        .find(|f| f["path"] == "(0008,1110)[1].(0008,1150)")
        .expect("Referenced SOP Class UID is Type 1 in the item");
    assert_eq!(nested["rule"], "V0101");
    assert_eq!(nested["severity"], "error");
    assert_eq!(nested["clause"], "PS3.5 §7.4.1");
    assert_eq!(
        nested["pathSteps"],
        serde_json::json!([{"tag": "00081110", "item": 1}, {"tag": "00081150"}])
    );
    let module = findings
        .iter()
        .find(|f| f["rule"] == "V0105")
        .expect("a Conditional module is absent");
    assert_eq!(module["path"], "");
    assert_eq!(module["pathSteps"], serde_json::json!([]));
    assert_eq!(module["severity"], "info");
}

#[test]
fn a_report_without_an_iod_writes_null() {
    // Covers: REQ-VAL-0007
    let report = validate(&Dataset::new());
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).expect("valid JSON");
    assert_eq!(json["iod"], serde_json::Value::Null);
    assert_eq!(json["findings"][0]["rule"], "V0001");
    assert_eq!(json["findings"][0]["module"], serde_json::Value::Null);
    assert_eq!(
        json["findings"][0]["pathSteps"],
        serde_json::json!([{"tag": "00080016"}])
    );
}

#[test]
fn a_finding_displays_rule_severity_path_and_message() {
    // Covers: REQ-VAL-0007
    let report = validate(&Dataset::new());
    assert_eq!(
        report.findings[0].to_string(),
        "V0001 error (0008,0016): SOP Class UID (0008,0016) is absent: no IOD to validate against"
    );
}

#[test]
fn a_retired_sop_class_is_reported_with_its_replacement() {
    // Covers: REQ-VAL-0002
    // PS3.4 Table B.6-1: replaced by the class of Table B.5-1 of the same name; Hardcopy Color
    // Image Storage is retired too, but not in that table: no replacement.
    let ultrasound = format!(
        "SOP Class UID (0008,0016) {} is the retired SOP Class Ultrasound Image Storage \
         (Retired), replaced by Ultrasound Image Storage {} (PS3.4 Table B.6-1): no IOD of \
         PS3.3 {} to validate against",
        uids::ULTRASOUND_IMAGE_STORAGE_RETIRED,
        uids::ULTRASOUND_IMAGE_STORAGE,
        dcmkit::dictionary::EDITION
    );
    let hardcopy = format!(
        "SOP Class UID (0008,0016) {} is the retired SOP Class Hardcopy Color Image Storage SOP \
         Class (Retired): no IOD of PS3.3 {} to validate against",
        uids::HARDCOPY_COLOR_IMAGE_STORAGE,
        dcmkit::dictionary::EDITION
    );
    for (uid, message) in [
        (uids::ULTRASOUND_IMAGE_STORAGE_RETIRED, ultrasound),
        (uids::HARDCOPY_COLOR_IMAGE_STORAGE, hardcopy),
    ] {
        let element = DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, uid.as_bytes().to_vec());
        let report = validate(&with_sop_class(Some(element)));
        // Never validated against the replacement's IOD.
        let finding = only_finding(&report);
        assert_eq!(finding.rule, Rule::RetiredSopClass);
        assert_eq!(finding.rule.to_string(), "V0009");
        assert_eq!(finding.severity, Severity::Warning);
        assert_eq!(finding.clause, "PS3.4 §B.6");
        assert_eq!(finding.path, TagPath::element(tags::SOP_CLASS_UID));
        assert_eq!(finding.message, message);
    }
}
