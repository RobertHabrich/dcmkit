//! Every file of the conformance corpus cache, `$CORPUS_DIR` or else `target/corpus` of this
//! checkout, that reads as DICOM validates without a panic, and its report writes valid JSON
//! whose findings agree with the report's; each VR, VM or value-format finding names an element
//! the file holds, in the part it names: the data set or the File Meta Information, and so does
//! each finding in the File Meta Information but about an absent element or the missing Part-10
//! header. The VR and VM
//! findings of severity error or warning are those `corpus-vr-vm.tsv` lists, file by file, the
//! value-format findings of severity error or warning those `corpus-values.tsv` lists, and the
//! Enumerated Value, Defined Term and Photometric Interpretation findings (`V04xx`) those
//! `corpus-enums.tsv` lists. Without a cache the
//! test says so on stderr and passes.
//!
//! The lists vouch for findings element by element; `cargo xtask corpus test` checks, file by
//! file and over every rule, that each file read as here is known-good or reports the rules its
//! manifest entry lists (`expect.validate`, corpus/README.md "Validation categories").

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use dcmkit::parser::{ReadOptions, read_file_recovering_from};
use dcmkit::validate::{Finding, Part, Rule, Severity, validate_file};

/// A finding as `corpus-vr-vm.tsv`, `corpus-values.tsv` and `corpus-enums.tsv` list it: the
/// file's name, the rule, the path.
type Expected = (String, String, String);

/// The findings the list `name`, whose text is `list`, holds.
fn expected(name: &str, list: &str) -> BTreeSet<Expected> {
    let mut expected = BTreeSet::new();
    for (number, line) in list.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [file, rule, path, reason] = fields[..] else {
            panic!("{name}:{}: not four TAB-separated fields", number + 1);
        };
        assert!(
            !reason.trim().is_empty(),
            "{name}:{}: no reason",
            number + 1
        );
        let entry = (file.to_owned(), rule.to_owned(), path.to_owned());
        assert!(
            expected.insert(entry),
            "{name}:{}: listed twice",
            number + 1
        );
    }
    expected
}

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
    // Covers: REQ-VAL-0003, REQ-VAL-0004, REQ-VAL-0005, REQ-VAL-0006, REQ-VAL-0007, REQ-VAL-0008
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
    let expected_vr_vm = expected("corpus-vr-vm.tsv", include_str!("corpus-vr-vm.tsv"));
    let expected_values = expected("corpus-values.tsv", include_str!("corpus-values.tsv"));
    let expected_enums = expected("corpus-enums.tsv", include_str!("corpus-enums.tsv"));
    let mut found_vr_vm: BTreeSet<Expected> = BTreeSet::new();
    let mut found_values: BTreeSet<Expected> = BTreeSet::new();
    let mut found_enums: BTreeSet<Expected> = BTreeSet::new();
    let mut names: BTreeSet<String> = BTreeSet::new();
    for path in &paths {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        names.insert(name.clone());
        let file = File::open(path).expect("readable");
        // Long values are left unread: presence needs their lengths only, and so does the VM of
        // a binary value. The VM and format of text are checked from its values, which are
        // rarely longer.
        let options = ReadOptions::new()
            .with_allow_raw(true)
            .with_defer_values_above(64 * 1024);
        let Ok(read) = read_file_recovering_from(&mut BufReader::new(file), options) else {
            not_dicom += 1;
            continue;
        };
        let report = validate_file(&read.file);
        if report.iod.is_some() {
            with_iod += 1;
        } else {
            without_iod += 1;
        }
        for finding in &report.findings {
            *by_rule.entry(finding.rule.to_string()).or_default() += 1;
            if names_an_element(finding) {
                assert!(
                    finding.element_in(&read.file).is_some(),
                    "{}: {finding}",
                    path.display()
                );
            }
            let found = match finding.rule.number() {
                200..300 => &mut found_vr_vm,
                300..400 => &mut found_values,
                400..500 => &mut found_enums,
                _ => continue,
            };
            // A VR, VM, value-format or enumerated-value finding is about an element that is
            // there, in the part of the file it names.
            assert!(
                finding.element_in(&read.file).is_some(),
                "{}: {finding}",
                path.display()
            );
            if finding.severity >= Severity::Warning {
                found.insert((name.clone(), finding.rule.to_string(), listed_path(finding)));
            }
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
    let vr_vm = differences("corpus-vr-vm.tsv", &expected_vr_vm, &found_vr_vm, &names);
    let values = differences("corpus-values.tsv", &expected_values, &found_values, &names);
    let enums = differences("corpus-enums.tsv", &expected_enums, &found_enums, &names);
    assert!(
        vr_vm.is_empty() && values.is_empty() && enums.is_empty(),
        "the findings differ from the lists\n{vr_vm}{values}{enums}"
    );
}

/// Whether `finding` is about an element the file holds, in the part it names. A finding in the
/// File Meta Information (V0004, V0005, V0008, V0002 or V0009 about (0002,0002), the presence of its
/// elements, their VRs, VMs and value formats) is, but for an absent one (V0101) and those about
/// the File Meta Information as a whole: the missing Part-10 header (V0006) and its encoding
/// (V0007); so is a group-0002 element in the data set (V0109), and one of group 0000, 0002 or
/// 0006 in a sequence item (V0110), and one of an illegal group anywhere (V0111).
fn names_an_element(finding: &Finding) -> bool {
    (finding.part == Part::FileMeta
        && !matches!(
            finding.rule,
            Rule::TypeOneAbsent | Rule::NoPart10Header | Rule::FileMetaNotExplicitVrLittleEndian
        ))
        || matches!(
            finding.rule,
            Rule::FileMetaElementInDataset | Rule::ForbiddenGroupInItem | Rule::IllegalGroup
        )
}

/// The path of `finding` as the lists write it: its tag path, after `meta ` for a finding in the
/// File Meta Information, as the finding's text form writes it.
fn listed_path(finding: &Finding) -> String {
    match finding.part {
        Part::FileMeta => format!("meta {}", finding.path),
        _ => finding.path.to_string(),
    }
}

/// How `found`, findings of the corpus files `names`, differ from those `expected` (the list
/// `list`) holds for these files, empty if they do not: a partial cache is checked for the
/// files it holds.
fn differences(
    list: &str,
    expected: &BTreeSet<Expected>,
    found: &BTreeSet<Expected>,
    names: &BTreeSet<String>,
) -> String {
    let listed: BTreeSet<&Expected> = expected
        .iter()
        .filter(|(file, _, _)| names.contains(file))
        .collect();
    let line = |(file, rule, path): &Expected| format!("  {file}\t{rule}\t{path}");
    let unexpected: Vec<String> = found
        .iter()
        .filter(|entry| !listed.contains(entry))
        .map(line)
        .collect();
    let missing: Vec<String> = listed
        .iter()
        .filter(|entry| !found.contains(**entry))
        .map(|entry| line(entry))
        .collect();
    if !unexpected.is_empty() || !missing.is_empty() {
        return format!(
            "tests/{list}:\nfound, not listed ({}):\n{}\nlisted, not found ({}):\n{}\n",
            unexpected.len(),
            unexpected.join("\n"),
            missing.len(),
            missing.join("\n")
        );
    }
    eprintln!(
        "{} finding(s), as tests/{list} lists; {} listed for files not in the cache",
        listed.len(),
        expected.len() - listed.len()
    );
    String::new()
}
