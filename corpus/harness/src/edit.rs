//! Minimal-change edits of every corpus file (REQ-PARSE-0014), checked by `dcmkit-edit-oracle`,
//! the oracle `crates/dcmkit/tests/integration/parser/edit_property.rs` draws edits for: an edit
//! changes only the element edited and the length fields enclosing it, by the change in size, and
//! with no edit, or an edit that changes nothing, the file comes back byte for byte. The property
//! test sees the corpus only where its cache is; this runs on every file, in CI's corpus job.
//!
//! Each Part-10 file gets the trials of [`TRIALS`], their edits drawn from its SHA-256, so the same
//! on every run. A refusal passes only where the oracle works out that the editor must refuse, and
//! for the reason it must give; a file the oracle does not take (not a Part-10 file it can lay out,
//! or one whose transfer syntax the editor does not support) is counted, not failed. A file whose
//! File Meta Information is damaged — its Group Length wrong or missing, the group in Implicit VR —
//! is laid out by the oracle itself, where the group ends, and edited like any other
//! (REQ-DEID-0005); one that names no transfer syntax is given the one the reader infers for its
//! data set. So no manifest field: every file must pass.
//!
//! The last trials edit each file as a bare data set (REQ-PARSE-0007): without its File Preamble
//! and `DICM` prefix, and without its File Meta Information or led by it, its transfer syntax
//! inferred by the editor or given to it, as drawn. A bare form whose encoding the reader does not
//! infer must be refused as the reader refuses it, and is counted so. Led by its File Meta
//! Information, damaged or not, a bare form must read as the oracle lays the file out, since the
//! reader finds the end of a bare one as it does a Part-10 file's (REQ-PARSE-0017): in Implicit VR,
//! without a Group Length, without a Transfer Syntax UID, or followed by a data set that itself
//! begins with group-0002 elements, as gdcm/IllegalGroup2ImplicitTS.dcm is, which its Group Length
//! tells apart. Only a bare form without File Meta Information whose data set begins with group
//! 0002 is not taken: the reader takes those elements for File Meta Information.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use dcmkit_edit_oracle::{Draw, Form, Outcome, Random, no_edit, run, run_many};

/// The trials each file gets, in order.
pub const TRIALS: [Trial; 8] = [
    Trial::NoEdit,
    Trial::Itself,
    Trial::Dataset,
    Trial::Injected,
    Trial::Meta,
    Trial::Several,
    Trial::Bare,
    Trial::BareMeta,
];

/// How many edits [`Trial::Several`] draws.
const SEVERAL: usize = 3;

/// One edit, or set of edits, a file gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trial {
    /// No edit at all: the file must come back byte for byte.
    NoEdit,
    /// An element of the data set, drawn, replaced by the value it has, odd lengths and
    /// unexpected VRs and all: the file must come back byte for byte. (A sequence, or Pixel Data
    /// in fragments, drawn is removed instead.)
    Itself,
    /// A random edit of the data set, at any depth: a replacement, removal or insertion.
    Dataset,
    /// The same, with non-conformant encodings injected first: an unexpected VR, an odd value
    /// length.
    Injected,
    /// A random edit of the File Meta Information: an insertion, or a replacement or removal
    /// drawn among the elements an edit of it may name only (not the Group Length, not the
    /// Transfer Syntax UID, not an element after the first with its tag), so that it finds
    /// nothing to aim at only where there are none.
    Meta,
    /// Several random edits of the data set at once, injected or not as drawn. It finds nothing
    /// to aim at only where the data set has no element an edit may name; where fewer than two of
    /// the edits go together (one encloses or equals another, or one is refused alone), each is
    /// checked alone, and the file counted apart.
    Several,
    /// A random edit of the data set of the file's bare form: without File Meta Information or
    /// led by it, its transfer syntax inferred or given, as drawn.
    Bare,
    /// A random edit of the File Meta Information of the file's bare form led by it, its
    /// transfer syntax inferred or given, as drawn.
    BareMeta,
}

impl Trial {
    /// Whether the trial draws an edit that changes the file: one that edits no file over the
    /// whole corpus checks nothing.
    fn edits(self) -> bool {
        matches!(
            self,
            Self::Dataset
                | Self::Injected
                | Self::Meta
                | Self::Several
                | Self::Bare
                | Self::BareMeta
        )
    }

    fn name(self) -> &'static str {
        match self {
            Self::NoEdit => "no edit",
            Self::Itself => "replaced by itself",
            Self::Dataset => "data set",
            Self::Injected => "injected",
            Self::Meta => "File Meta Information",
            Self::Several => "several at once",
            Self::Bare => "bare data set",
            Self::BareMeta => "bare, File Meta",
        }
    }

    /// Runs the trial on `bytes`, drawing from `random`.
    fn run(self, bytes: &[u8], random: &mut Random) -> Result<Outcome, String> {
        match self {
            Self::NoEdit => no_edit(bytes, Form::Part10),
            Self::Itself => {
                let draw = Draw {
                    kind: 3,
                    ..Draw::random(random)
                };
                run(bytes, Form::Part10, None, false, &draw)
            }
            Self::Dataset => run(bytes, Form::Part10, None, false, &Draw::random(random)),
            Self::Injected => {
                let seed = random.next_u64();
                run(
                    bytes,
                    Form::Part10,
                    Some(seed),
                    false,
                    &Draw::random(random),
                )
            }
            Self::Meta => run(bytes, Form::Part10, None, true, &Draw::random(random)),
            Self::Several => {
                let injected = (random.below(2) == 1).then(|| random.next_u64());
                let draws: Vec<Draw> = (0..SEVERAL).map(|_| Draw::random(random)).collect();
                run_many(bytes, Form::Part10, injected, false, &draws)
            }
            Self::Bare => {
                let form = Form::Bare {
                    keep_meta: random.below(2) == 1,
                    given: random.below(2) == 1,
                };
                run(bytes, form, None, false, &Draw::random(random))
            }
            Self::BareMeta => {
                let form = Form::Bare {
                    keep_meta: true,
                    given: random.below(2) == 1,
                };
                run(bytes, form, None, true, &Draw::random(random))
            }
        }
    }
}

/// What the trials of one file came to.
pub struct Findings {
    /// Each trial's outcome, where it passed.
    pub outcomes: Vec<(Trial, Outcome)>,
    /// What failed, by trial.
    pub problems: Vec<String>,
}

/// Runs every trial of [`TRIALS`] on `bytes`, drawn from `sha256`, its hash. Files that are not
/// Part-10 files are left out.
pub fn check(bytes: &[u8], sha256: &str) -> Findings {
    // Covers: REQ-PARSE-0014
    let mut findings = Findings {
        outcomes: Vec::new(),
        problems: Vec::new(),
    };
    if !dcmkit_edit_oracle::is_part10(bytes) {
        return findings;
    }
    let seed = u64::from_str_radix(sha256.get(16..32).unwrap_or("1"), 16).unwrap_or(1);
    let mut random = Random::new(seed);
    for trial in TRIALS {
        // A panic in the oracle or the editor is a failure of this file, not of the run.
        match catch_unwind(AssertUnwindSafe(|| trial.run(bytes, &mut random))) {
            Ok(Ok(outcome)) => findings.outcomes.push((trial, outcome)),
            Ok(Err(problem)) => findings
                .problems
                .push(format!("edit ({}): {problem}", trial.name())),
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("a panic");
                findings
                    .problems
                    .push(format!("edit ({}): panicked: {message}", trial.name()));
            }
        }
    }
    findings
}

/// What the trials came to, over all files: how many of each trial ended how.
#[derive(Default)]
pub struct Tally {
    files: usize,
    outcomes: BTreeMap<Trial, BTreeMap<Outcome, usize>>,
}

impl Tally {
    pub fn count(&mut self, findings: &Findings) {
        if findings.outcomes.is_empty() && findings.problems.is_empty() {
            return;
        }
        self.files += 1;
        for &(trial, outcome) in &findings.outcomes {
            *self
                .outcomes
                .entry(trial)
                .or_default()
                .entry(outcome)
                .or_default() += 1;
        }
    }

    pub fn print(&self) {
        println!(
            "edited {} Part-10 file(s), each changed only where edited (REQ-PARSE-0014):",
            self.files
        );
        for (trial, outcomes) in &self.outcomes {
            let counts: Vec<String> = outcomes
                .iter()
                .map(|(outcome, n)| format!("{n} {}", describe(*outcome)))
                .collect();
            println!("  {:<22} {}", trial.name(), counts.join(", "));
        }
    }
}

impl Tally {
    /// What is wrong with a run over the whole corpus: each trial that draws edits, yet edited no
    /// file, so that the check cannot pass by checking nothing.
    pub fn vacuous(&self) -> Vec<String> {
        TRIALS
            .into_iter()
            .filter(|trial| trial.edits())
            .filter(|trial| {
                self.outcomes
                    .get(trial)
                    .and_then(|outcomes| outcomes.get(&Outcome::Edited))
                    .is_none_or(|&n| n == 0)
            })
            .map(|trial| {
                format!(
                    "edit ({}): no file of the corpus edited, so nothing checked",
                    trial.name()
                )
            })
            .collect()
    }
}

fn describe(outcome: Outcome) -> String {
    match outcome {
        Outcome::NotTaken(reason) => format!("not taken ({reason})"),
        Outcome::NoTarget => "with nothing to aim at".into(),
        Outcome::FewTogether => "with fewer than two edits that go together".into(),
        Outcome::Unchanged => "unchanged".into(),
        Outcome::Edited => "edited".into(),
        Outcome::Refused(variant) => format!("refused ({variant})"),
        Outcome::NotChecked(reason) => format!("checked alone, not together ({reason})"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use std::collections::BTreeSet;

    use dcmkit_edit_oracle::Outcome;

    use super::{TRIALS, Tally, check};
    use crate::fetch::sha256_hex;

    /// Every trial passes on every Part-10 seed of the fuzzers, and each trial that draws edits
    /// edits at least one of them.
    #[test]
    fn every_trial_passes_on_the_seeds() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
        let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        let mut checked = 0;
        let mut edited = BTreeSet::new();
        let mut tally = Tally::default();
        for path in entries.map(|entry| entry.expect("a seed").path()) {
            let bytes = std::fs::read(&path).expect("a readable seed");
            let findings = check(&bytes, &sha256_hex(&bytes));
            assert!(
                findings.problems.is_empty(),
                "{}: {:?}",
                path.display(),
                findings.problems
            );
            if !findings.outcomes.is_empty() {
                assert_eq!(findings.outcomes.len(), TRIALS.len(), "{}", path.display());
                checked += 1;
            }
            edited.extend(
                findings
                    .outcomes
                    .iter()
                    .filter(|(_, outcome)| *outcome == Outcome::Edited)
                    .map(|&(trial, _)| trial),
            );
            tally.count(&findings);
        }
        assert!(
            checked > 0,
            "no Part-10 seeds: run `cargo xtask fuzz-seeds`"
        );
        for trial in TRIALS.into_iter().filter(|trial| trial.edits()) {
            assert!(edited.contains(&trial), "{trial:?} edits no seed");
        }
        assert_eq!(tally.vacuous(), Vec::<String>::new());
    }

    /// A run in which a trial that draws edits edited nothing fails, naming the trial.
    #[test]
    fn a_trial_that_edits_nothing_is_vacuous() {
        let problems = Tally::default().vacuous();
        assert_eq!(problems.len(), 6, "{problems:?}");
        assert!(problems[0].contains("data set"), "{problems:?}");
    }
}
