//! The validation categories (the exit criterion of roadmap 0.3): every file the recovering read
//! takes is validated against the IOD of its SOP Class (`dcmkit::validate::validate_file`), and is
//! either known-good — no finding of severity warning or error — or known-bad, the rules of its
//! findings of those severities exactly the ones its entry's `expect.validate` lists, with those
//! of `expect.validate_false`: rules whose findings on the file are false, a known fault of the
//! validator tracked by an issue. A file whose findings are all of the latter is known-good but
//! for tracked false findings, and counted apart. A finding of severity info is not counted: an
//! unverified condition is no violation.
//!
//! Each file is read as `dcmkit::validate`'s corpus test reads it
//! (`tests/integration/validate/corpus.rs`), whatever its `read` mode: by
//! `read_file_recovering_from`, a bare data set accepted, long values left unread. A file the read
//! refuses has no category, and neither key; one whose strict read fails may well have one, since
//! the recovering read keeps what it read up to the defect.
//!
//! The lists of that test (`corpus-vr-vm.tsv`, `corpus-values.tsv`, `corpus-enums.tsv`) vouch
//! for each VR, VM, value-format and enumerated-value finding, element by element, with a
//! reason; this gate is file by file and covers every rule, the presence rules included, so that
//! a rule appearing on a file, or going from it, is a reviewed change of the manifest.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;

use dcmkit::parser::{ReadOptions, read_file_recovering_from};
use dcmkit::validate::{Finding, Part, Severity, TagPath, validate_file};

use crate::manifest::{Entry, ValidateFalse};

/// How many of a file's unexpected findings a failure lists.
const SHOWN: usize = 5;

/// What validating the corpus came to.
#[derive(Default)]
pub struct Run {
    good: usize,
    bad: usize,
    /// The files whose every finding that counts is one `expect.validate_false` lists.
    tracked: usize,
    /// The issues of the tracked false findings met.
    issues: BTreeSet<u32>,
    not_read: usize,
    /// The files with a finding of severity warning or error under each rule.
    files_by_rule: BTreeMap<String, usize>,
}

/// What validating one file found.
pub enum Outcome {
    /// The recovering read refused it, for this reason.
    NotRead(String),
    /// The rules of its findings of severity warning or error, and those findings.
    Validated(BTreeSet<String>, Vec<Finding>),
}

/// The rules `entry` lists as false findings, `expect.validate_false`.
fn false_rules(entry: &Entry) -> BTreeSet<&str> {
    entry
        .expect
        .validate_false
        .iter()
        .flat_map(|tracked| &tracked.rules)
        .map(String::as_str)
        .collect()
}

/// `rules` as a TOML array of strings.
fn array<'r>(rules: impl IntoIterator<Item = &'r str>) -> String {
    let quoted: Vec<String> = rules
        .into_iter()
        .map(|rule| format!("\"{rule}\""))
        .collect();
    format!("[{}]", quoted.join(", "))
}

impl Outcome {
    /// For `--report`: as `expect.validate` would be written, beside the rules of the found ones
    /// the entry lists in `expect.validate_false`; `good` without either; or why there is none.
    pub fn describe(&self, entry: &Entry) -> String {
        let rules = match self {
            Outcome::NotRead(reason) => return format!("not read: {reason}"),
            Outcome::Validated(rules, _) if rules.is_empty() => return "good".to_owned(),
            Outcome::Validated(rules, _) => rules,
        };
        let tracked = false_rules(entry);
        let (false_found, genuine): (Vec<&str>, Vec<&str>) = rules
            .iter()
            .map(String::as_str)
            .partition(|rule| tracked.contains(rule));
        let issue = entry
            .expect
            .validate_false
            .as_ref()
            .and_then(|tracked| tracked.issue);
        match (genuine.is_empty(), false_found.is_empty()) {
            (false, true) => format!("validate = {}", array(genuine)),
            (true, _) => format!(
                "good but for tracked false findings: validate_false.rules = {} (#{})",
                array(false_found),
                issue.unwrap_or_default()
            ),
            (false, false) => format!(
                "validate = {}; validate_false.rules = {} (#{})",
                array(genuine),
                array(false_found),
                issue.unwrap_or_default()
            ),
        }
    }
}

/// A finding as a local collection's groups list it (`local`): its rule and where, the index of
/// every sequence item folded to `[n]`, so that the same attribute in any item is one finding,
/// and the keyword of the data element named, where the dictionary has it. A finding about the
/// data set as a whole names the module it is about instead, where there is one. A finding in
/// the File Meta Information has `meta` before its path, as its text form writes it, so that it
/// is never one with a finding about the data set: `V0101 meta (0002,0010) TransferSyntaxUID`,
/// and `V0006 meta` for the File Meta Information as a whole.
pub fn folded(finding: &Finding) -> String {
    fold(
        &finding.rule.to_string(),
        finding.part,
        &finding.path,
        finding.module.map(|module| module.name),
    )
}

fn fold(rule: &str, part: Part, path: &TagPath, module: Option<&str>) -> String {
    let steps = path.steps();
    let Some(last) = steps.last() else {
        return match (part, module) {
            (Part::FileMeta, _) => format!("{rule} meta"),
            (_, Some(module)) => format!("{rule} data set, {module}"),
            (_, None) => format!("{rule} data set"),
        };
    };
    let mut text = match part {
        Part::FileMeta => format!("{rule} meta "),
        _ => format!("{rule} "),
    };
    for (index, step) in steps.iter().enumerate() {
        if index > 0 {
            text.push('.');
        }
        text.push_str(&step.tag.to_string());
        if step.item.is_some() {
            text.push_str("[n]");
        }
    }
    if last.item.is_none()
        && let Some(entry) = dcmkit::dictionary::get(last.tag).filter(|e| !e.keyword.is_empty())
    {
        text.push(' ');
        text.push_str(entry.keyword);
    }
    text
}

/// How `dcmkit::validate`'s corpus test reads a file: a bare data set accepted, long values left
/// unread.
pub fn options() -> ReadOptions {
    ReadOptions::new()
        .with_allow_raw(true)
        .with_defer_values_above(64 * 1024)
}

/// Validates `bytes` as `dcmkit::validate`'s corpus test does.
pub fn run(bytes: &[u8]) -> Outcome {
    // Covers: REQ-VAL-0003, REQ-VAL-0004, REQ-VAL-0005, REQ-VAL-0006, REQ-VAL-0007
    let read = match read_file_recovering_from(&mut Cursor::new(bytes), options()) {
        Ok(read) => read,
        Err(error) => return Outcome::NotRead(error.to_string()),
    };
    let findings: Vec<Finding> = validate_file(&read.file)
        .findings
        .into_iter()
        .filter(|finding| finding.severity >= Severity::Warning)
        .collect();
    let rules = findings
        .iter()
        .map(|finding| finding.rule.to_string())
        .collect();
    Outcome::Validated(rules, findings)
}

impl Run {
    /// Counts `outcome`, and returns what is wrong with it against the entry's `expect.validate`
    /// and `expect.validate_false`.
    pub fn check(&mut self, entry: &Entry, outcome: &Outcome) -> Vec<String> {
        let genuine: BTreeSet<&str> = entry
            .expect
            .validate
            .iter()
            .flatten()
            .map(String::as_str)
            .collect();
        let tracked = false_rules(entry);
        let (rules, findings) = match outcome {
            Outcome::NotRead(reason) => {
                self.not_read += 1;
                return if genuine.is_empty() && tracked.is_empty() {
                    Vec::new()
                } else {
                    vec![format!(
                        "validation: the recovering read refuses the file ({reason}), so it has \
                         no category: remove expect.validate and expect.validate_false"
                    )]
                };
            }
            Outcome::Validated(rules, findings) => (rules, findings),
        };
        let found: BTreeSet<&str> = rules.iter().map(String::as_str).collect();
        if found.is_empty() {
            self.good += 1;
        } else if found.is_subset(&tracked) {
            self.tracked += 1;
        } else {
            self.bad += 1;
        }
        if let Some(ValidateFalse {
            issue: Some(issue), ..
        }) = &entry.expect.validate_false
        {
            self.issues.insert(*issue);
        }
        for rule in rules {
            *self.files_by_rule.entry(rule.clone()).or_default() += 1;
        }
        let expected: BTreeSet<&str> = genuine.union(&tracked).copied().collect();
        if found == expected {
            return Vec::new();
        }
        let appeared: Vec<&str> = found.difference(&expected).copied().collect();
        let gone_genuine: Vec<&str> = genuine.difference(&found).copied().collect();
        let gone_tracked: Vec<&str> = tracked.difference(&found).copied().collect();
        let mut changes = Vec::new();
        if !appeared.is_empty() {
            changes.push(if expected.is_empty() {
                format!(
                    "known-good, but has findings of severity warning or error under {}",
                    appeared.join(", ")
                )
            } else {
                format!("{} found, not listed", appeared.join(", "))
            });
        }
        if !gone_genuine.is_empty() {
            changes.push(format!(
                "{} listed in expect.validate, not found",
                gone_genuine.join(", ")
            ));
        }
        if !gone_tracked.is_empty() {
            changes.push(format!(
                "{} listed in expect.validate_false, not found: the false findings are gone, \
                 remove them",
                gone_tracked.join(", ")
            ));
        }
        let mut problem = format!("validation: {}", changes.join("; "));
        let new: Vec<&Finding> = findings
            .iter()
            .filter(|finding| appeared.contains(&finding.rule.to_string().as_str()))
            .collect();
        for finding in new.iter().take(SHOWN) {
            problem.push_str(&format!("\n      {finding}"));
        }
        if new.len() > SHOWN {
            problem.push_str(&format!("\n      ... {} more", new.len() - SHOWN));
        }
        problem.push_str(
            "\n      set expect.validate (expect.validate_false for findings a tracked fault of the \
             validator makes) from --report once the findings are right",
        );
        vec![problem]
    }

    /// The counts of the run.
    pub fn print(&self) {
        let rules: Vec<String> = self
            .files_by_rule
            .iter()
            .map(|(rule, files)| format!("{rule} {files}"))
            .collect();
        let issues: Vec<String> = self
            .issues
            .iter()
            .map(|issue| format!("#{issue}"))
            .collect();
        println!(
            "validated {} file(s) read by the recovering read: {} known-good, {} known-bad \
             (expect.validate), {} known-good but for tracked false findings (expect.validate_false: \
             {}); {} not read; files by rule (warning or error): {}",
            self.good + self.bad + self.tracked,
            self.good,
            self.bad,
            self.tracked,
            if issues.is_empty() {
                "none".into()
            } else {
                issues.join(", ")
            },
            self.not_read,
            if rules.is_empty() {
                "none".into()
            } else {
                rules.join(", ")
            }
        );
    }

    /// What is wrong with a run over the whole corpus: no known-good or no known-bad file, so
    /// one of the categories is checked by nothing.
    pub fn vacuous(&self) -> Vec<String> {
        if self.good == 0 || self.bad == 0 {
            vec![format!(
                "validation: {} known-good and {} known-bad file(s): each category needs one",
                self.good, self.bad
            )]
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Outcome, Run};
    use crate::manifest::{Class, Entry, Expect, ParseExpect, ReadMode, ValidateFalse};

    fn entry(validate: Option<&[&str]>) -> Entry {
        Entry {
            id: "s/a.dcm".to_owned(),
            source: "s".to_owned(),
            path: "a.dcm".to_owned(),
            sha256: String::new(),
            class: Class::Good,
            read: ReadMode::Part10,
            transfer_syntax: None,
            features: Vec::new(),
            note: None,
            expect: Expect {
                parse: ParseExpect::Error {
                    error: "X".to_owned(),
                    issue: None,
                },
                dump: None,
                roundtrip: None,
                json: None,
                dcm2json: None,
                validate: validate.map(|rules| rules.iter().map(|&r| r.to_owned()).collect()),
                validate_false: None,
                deid: None,
                fileset: None,
                pixels: None,
            },
            reviewed: true,
        }
    }

    /// `entry(validate)` with `rules` as false findings tracked by #274.
    fn tracked(validate: Option<&[&str]>, rules: &[&str]) -> Entry {
        let mut entry = entry(validate);
        entry.expect.validate_false = Some(ValidateFalse {
            rules: rules.iter().map(|&r| r.to_owned()).collect(),
            issue: Some(274),
            why: "why".to_owned(),
        });
        entry
    }

    fn validated(rules: &[&str]) -> Outcome {
        let rules: BTreeSet<String> = rules.iter().map(|&r| r.to_owned()).collect();
        Outcome::Validated(rules, Vec::new())
    }

    #[test]
    fn a_file_is_in_the_category_its_entry_says_or_fails() {
        let mut run = Run::default();
        assert!(run.check(&entry(None), &validated(&[])).is_empty());
        let bad = &["V0101", "V0402"];
        assert!(run.check(&entry(Some(bad)), &validated(bad)).is_empty());
        assert_eq!(run.vacuous(), Vec::<String>::new());

        let problems = run.check(&entry(None), &validated(&["V0103"]));
        assert!(problems[0].contains("known-good, but"), "{problems:?}");
        let problems = run.check(&entry(Some(bad)), &validated(&["V0101", "V0301"]));
        assert!(
            problems[0].contains("V0301 found, not listed; V0402 listed in expect.validate"),
            "{problems:?}"
        );
        let problems = run.check(&entry(Some(bad)), &validated(&[]));
        assert!(
            problems[0].contains("V0101, V0402 listed in expect.validate, not found"),
            "{problems:?}"
        );
        assert_eq!((run.good, run.bad, run.tracked), (2, 3, 0));
    }

    #[test]
    fn tracked_false_findings_are_expected_and_counted_apart() {
        let mut run = Run::default();
        // Only false findings: known-good but for them.
        assert!(
            run.check(&tracked(None, &["V0001"]), &validated(&["V0001"]))
                .is_empty()
        );
        // False findings beside genuine ones: known-bad.
        let both = tracked(Some(&["V0302"]), &["V0001"]);
        assert!(run.check(&both, &validated(&["V0001", "V0302"])).is_empty());
        assert_eq!((run.good, run.bad, run.tracked), (0, 1, 1));
        assert_eq!(run.issues.iter().copied().collect::<Vec<_>>(), [274]);

        // A false finding that goes is reported as such: the fault is fixed.
        let problems = run.check(&both, &validated(&["V0302"]));
        assert!(
            problems[0].contains("V0001 listed in expect.validate_false, not found"),
            "{problems:?}"
        );
        // A genuine one that goes too, apart.
        let problems = run.check(&both, &validated(&["V0001"]));
        assert!(
            problems[0].contains("V0302 listed in expect.validate, not found"),
            "{problems:?}"
        );
        // And a rule that appears is found, not listed, in either.
        let problems = run.check(&both, &validated(&["V0001", "V0101", "V0302"]));
        assert!(
            problems[0].contains("V0101 found, not listed"),
            "{problems:?}"
        );
    }

    #[test]
    fn a_file_the_read_refuses_has_no_category() {
        let mut run = Run::default();
        let refused = Outcome::NotRead("why".into());
        assert!(run.check(&entry(None), &refused).is_empty());
        let problems = run.check(&entry(Some(&["V0101"])), &refused);
        assert!(
            problems[0].contains("remove expect.validate"),
            "{problems:?}"
        );
        let problems = run.check(&tracked(None, &["V0001"]), &refused);
        assert!(
            problems[0].contains("expect.validate_false"),
            "{problems:?}"
        );
        assert_eq!(run.not_read, 3);
        assert_eq!(run.vacuous().len(), 1, "no category checked");
    }

    #[test]
    fn a_finding_folds_its_item_indices_and_names_its_element() {
        use dcmkit::core::Tag;
        use dcmkit::dictionary::tags;
        use dcmkit::validate::{Part, PathStep, TagPath};

        let nested = |item: usize| {
            TagPath::new(vec![
                PathStep::item(tags::CONTENT_SEQUENCE, item),
                PathStep::item(tags::CONCEPT_NAME_CODE_SEQUENCE, 0),
                PathStep::element(tags::CODE_VALUE),
            ])
        };
        let folded = super::fold("V0301", Part::Dataset, &nested(0), None);
        assert_eq!(
            folded,
            "V0301 (0040,A730)[n].(0040,A043)[n].(0008,0100) CodeValue"
        );
        assert_eq!(
            super::fold("V0301", Part::Dataset, &nested(7), None),
            folded
        );
        // An item as a whole names no element; a private tag has no keyword.
        let item = TagPath::new(vec![PathStep::item(tags::CONTENT_SEQUENCE, 3)]);
        assert_eq!(
            super::fold("V0102", Part::Dataset, &item, None),
            "V0102 (0040,A730)[n]"
        );
        let private = TagPath::element(Tag::new(0x0009, 0x1001));
        assert_eq!(
            super::fold("V0201", Part::Dataset, &private, None),
            "V0201 (0009,1001)"
        );
        // The data set as a whole: the module, where there is one.
        assert_eq!(
            super::fold(
                "V0104",
                Part::Dataset,
                &TagPath::root(),
                Some("Patient Module")
            ),
            "V0104 data set, Patient Module"
        );
        assert_eq!(
            super::fold("V0001", Part::Dataset, &TagPath::root(), None),
            "V0001 data set"
        );
    }

    #[test]
    fn a_finding_in_the_file_meta_folds_apart_from_the_data_set() {
        use dcmkit::dictionary::tags;
        use dcmkit::validate::{Part, TagPath};

        let path = TagPath::element(tags::TRANSFER_SYNTAX_UID);
        assert_eq!(
            super::fold("V0101", Part::FileMeta, &path, None),
            "V0101 meta (0002,0010) TransferSyntaxUID"
        );
        assert_eq!(
            super::fold("V0101", Part::Dataset, &path, None),
            "V0101 (0002,0010) TransferSyntaxUID"
        );
        // The File Meta Information as a whole.
        assert_eq!(
            super::fold("V0006", Part::FileMeta, &TagPath::root(), None),
            "V0006 meta"
        );
    }

    #[test]
    fn the_report_writes_the_entry() {
        let plain = entry(None);
        assert_eq!(validated(&[]).describe(&plain), "good");
        assert_eq!(
            validated(&["V0402", "V0101"]).describe(&plain),
            r#"validate = ["V0101", "V0402"]"#
        );
        assert_eq!(Outcome::NotRead("x".into()).describe(&plain), "not read: x");
        let both = tracked(None, &["V0001"]);
        assert_eq!(
            validated(&["V0001"]).describe(&both),
            r#"good but for tracked false findings: validate_false.rules = ["V0001"] (#274)"#
        );
        assert_eq!(
            validated(&["V0001", "V0302"]).describe(&both),
            r#"validate = ["V0302"]; validate_false.rules = ["V0001"] (#274)"#
        );
    }
}
