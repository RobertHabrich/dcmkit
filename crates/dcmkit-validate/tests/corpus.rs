//! Every file of the conformance corpus cache, `$CORPUS_DIR` or else `target/corpus` of this
//! checkout, that reads as DICOM validates without a panic, and its report writes valid JSON
//! whose findings agree with the report's. Without a cache the test says so on stderr and passes.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use dcmkit_parser::{ReadOptions, read_file_recovering_from};
use dcmkit_validate::validate;

/// The corpus cache, if there is one.
fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    dir.is_dir().then_some(dir)
}

#[test]
fn every_corpus_file_validates() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    if cfg!(miri) {
        return;
    }
    let Some(dir) = corpus_dir() else {
        eprintln!("no corpus cache: no corpus file validated");
        return;
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("listable")
        .map(|entry| entry.expect("listed").path())
        .filter(|path| path.is_file())
        .collect();
    paths.sort();

    let (mut with_iod, mut without_iod, mut not_dicom) = (0, 0, 0);
    let mut by_rule: BTreeMap<String, usize> = BTreeMap::new();
    for path in &paths {
        let file = File::open(path).expect("readable");
        // Values the checks do not read are left unread: presence needs their lengths only.
        let options = ReadOptions::new()
            .with_allow_raw(true)
            .with_defer_values_above(256);
        let Ok(read) = read_file_recovering_from(&mut BufReader::new(file), options) else {
            not_dicom += 1;
            continue;
        };
        let report = validate(&read.file.dataset);
        if report.iod.is_some() {
            with_iod += 1;
        } else {
            without_iod += 1;
        }
        for finding in &report.findings {
            *by_rule.entry(finding.rule.to_string()).or_default() += 1;
        }
        let json: serde_json::Value = serde_json::from_str(&report.to_json())
            .unwrap_or_else(|e| panic!("{}: invalid JSON: {e}", path.display()));
        assert_eq!(
            json["findings"].as_array().map(Vec::len),
            Some(report.findings.len()),
            "{}",
            path.display()
        );
    }
    eprintln!(
        "{} corpus file(s): {with_iod} validated against the IOD of their SOP Class, \
         {without_iod} without one, {not_dicom} not read as DICOM; findings by rule: {by_rule:?}",
        paths.len()
    );
    assert!(
        with_iod > 0 || paths.is_empty(),
        "no corpus file has an IOD"
    );
}
