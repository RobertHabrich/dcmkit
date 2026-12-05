//! Conformance corpus harness (ADR 0001), run as `cargo xtask corpus <command>`.
//!
//! Commands:
//! - `fetch [FILTER]` — download every file of `corpus/manifest.toml` missing from the cache,
//!   verifying each SHA-256. The cache is `$CORPUS_DIR`, or `target/corpus` under the workspace
//!   root.
//! - `test [--parity] [--interop] [--report] [FILTER]` — check every file against its
//!   expectations: that it parses as listed — a file listed `read = "raw"` as a bare data set,
//!   which strict reading must reject — and, where listed, that it is written back byte for
//!   byte, and that a file so listed in an uncompressed transfer syntax transcodes to the others
//!   and back (REQ-PARSE-0010). `--parity` also compares our `dcmkit dump` listing with DCMTK's
//!   (`$DCMTK_DCMDUMP`, else `dcmdump` on the PATH). `--report` prints what each file actually
//!   did, for writing or reviewing manifest entries, and never fails. Every good Part-10 file is
//!   also cut short and damaged at a few offsets, and must read up to the defect with a
//!   recovering read (REQ-PARSE-0012). Every file that parses is also encoded as the DICOM JSON
//!   Model, leniently and lossless, which must succeed and give a JSON object (REQ-OBJ-0013), and
//!   decoded back to the same elements, encoding to the same text again (REQ-OBJ-0015); see
//!   `json_trip` for what is exempt. Every Part-10 file is also edited, without edits and with
//!   edits drawn from its hash, and must change only where edited (REQ-PARSE-0014; see `edit`).
//!   `--interop` keeps every file the round trip and the transcoding trips write, and a sample
//!   written as `dcmkit conv` writes, in `$INTEROP_DIR` (else `target/interop`), and has DCMTK
//!   (`dcmftest`, `dcmdump`) and pydicom (`interop.py`, with `$PYTHON`) read each at the end of
//!   the run; a rejection fails the run unless the output's original gets it too, or a tracked
//!   exemption covers it (see `interop`).
//!
//! Every run also lists the files whose wrong data-set Group Length comes back corrected, which
//! a transcoding trip cannot reproduce byte for byte.
//!
//! FILTER selects the files whose id contains it, or that list it among their features.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use dcmkit_object::listing::Listing;

mod check;
mod edit;
mod fetch;
mod interop;
mod json_trip;
mod manifest;
mod parity;
mod recover;
mod roundtrip;
mod transcode;

use check::Outcome;
use manifest::{Class, DumpExpect, Entry, JsonExpect, Manifest, ReadMode, RoundTripExpect};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = workspace_root();
    let manifest = match Manifest::load(&root.join("corpus").join("manifest.toml")) {
        Ok(manifest) => manifest,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let dir = std::env::var_os("CORPUS_DIR")
        .map_or_else(|| root.join("target").join("corpus"), PathBuf::from);

    let filter = args.iter().skip(1).find(|a| !a.starts_with("--")).cloned();
    let wanted = |entry: &Entry| {
        filter
            .as_ref()
            .is_none_or(|f| entry.id.contains(f.as_str()) || entry.features.contains(f))
    };

    match args.first().map(String::as_str) {
        Some("fetch") => match fetch::run(&manifest, &dir, wanted) {
            Ok(fetched) => {
                println!("corpus: {fetched} file(s) fetched into {}", dir.display());
                ExitCode::SUCCESS
            }
            Err(errors) => {
                eprintln!("corpus fetch failed for {} file(s):", errors.len());
                for e in errors {
                    eprintln!("  - {e}");
                }
                ExitCode::FAILURE
            }
        },
        Some("test") => {
            let interop = args.iter().any(|a| a == "--interop").then(|| Interop {
                // Absolute: the readers run in it, and in the corpus cache.
                dir: interop::absolute(
                    &std::env::var_os("INTEROP_DIR")
                        .map_or_else(|| root.join("target").join("interop"), PathBuf::from),
                ),
                tools: interop::Tools::from_env(&root),
            });
            let options = TestOptions {
                parity: args.iter().any(|a| a == "--parity"),
                report: args.iter().any(|a| a == "--report"),
                dcmdump: std::env::var("DCMTK_DCMDUMP").unwrap_or_else(|_| "dcmdump".into()),
                interop,
            };
            test(&manifest, &dir, wanted, &options)
        }
        _ => {
            eprintln!(
                "usage: cargo xtask corpus <fetch [FILTER] | test [--parity] [--interop] [--report] \
                 [FILTER]>"
            );
            ExitCode::FAILURE
        }
    }
}

fn workspace_root() -> PathBuf {
    // The harness lives at <root>/corpus/harness.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the harness is nested two levels under the workspace root")
        .to_path_buf()
}

struct TestOptions {
    parity: bool,
    report: bool,
    dcmdump: String,
    /// Where to keep the files written, and what reads them, under `--interop`.
    interop: Option<Interop>,
}

struct Interop {
    dir: PathBuf,
    tools: interop::Tools,
}

fn test(
    manifest: &Manifest,
    dir: &Path,
    wanted: impl Fn(&Entry) -> bool,
    options: &TestOptions,
) -> ExitCode {
    let entries: Vec<&Entry> = manifest.files.iter().filter(|e| wanted(e)).collect();

    let mut failures: Vec<(String, Vec<String>)> = Vec::new();
    let mut tally = Tally::default();
    let mut transcoded = TranscodeTally::default();
    let mut json = JsonTally::default();
    let mut edits = edit::Tally::default();
    let mut outputs = match &options.interop {
        Some(interop) => match interop::Outputs::new(&interop.dir) {
            Ok(outputs) => Some(outputs),
            Err(e) => {
                eprintln!("interop: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    for entry in &entries {
        let path = fetch::cached(dir, &entry.sha256);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) if fetch::sha256_hex(&bytes) == entry.sha256 => bytes,
            _ => {
                failures.push((
                    entry.id.clone(),
                    vec!["not in the cache (or corrupt): run `cargo xtask corpus fetch`".into()],
                ));
                continue;
            }
        };
        let outcome = check::read(&bytes, entry.read);
        let mut problems = if options.report {
            Vec::new()
        } else {
            check::check(entry, &bytes, &outcome)
        };
        if let Outcome::Parsed(file) = &outcome
            && !options.report
            && entry.class == Class::Good
            && entry.read == ReadMode::Part10
        {
            problems.extend(recover::check(&bytes, file, &entry.sha256));
        }
        if !options.report {
            let findings = edit::check(&bytes, &entry.sha256);
            edits.count(&findings);
            problems.extend(findings.problems);
        }
        let json_findings = match &outcome {
            Outcome::Parsed(file) => Some(json_trip::run(&file.dataset)),
            Outcome::Failed(..) => None,
        };
        if let Some(findings) = &json_findings
            && !options.report
        {
            json.count(entry, findings);
            problems.extend(findings.problems.iter().cloned());
            problems.extend(json_expectation(entry, findings));
        }

        let mut sink = interop::Sink::new(outputs.as_mut(), entry);
        let roundtrip = round_trip(entry, &outcome, &bytes, options, &mut problems, &mut sink);
        if let Some(findings) = transcode_trips(entry, &outcome, &bytes, &mut sink) {
            if options.report {
                println!("TRANSCODE\t{}\t{}", entry.id, findings.describe());
            } else {
                problems.extend(
                    findings
                        .problems
                        .iter()
                        .map(|problem| format!("transcode: {problem}")),
                );
            }
            transcoded.count(entry, &findings);
        }
        if let Outcome::Parsed(file) = &outcome {
            problems.extend(interop::dcmkit_conv(entry, file, &mut sink));
        }
        let dump = if options.parity {
            dump_parity(entry, &outcome, &path, options, &mut problems)
        } else {
            None
        };
        if options.report {
            report(
                entry,
                &outcome,
                roundtrip.as_ref(),
                dump.as_ref(),
                json_findings.as_ref(),
            );
        }
        tally.count(entry, &outcome, problems.is_empty());
        if !problems.is_empty() {
            failures.push((entry.id.clone(), problems));
        }
    }

    tally.print(entries.len());
    transcoded.print();
    if !options.report {
        json.print();
        edits.print();
    }
    let whole = entries.len() == manifest.files.len();
    if whole && !options.report {
        let vacuous = edits.vacuous();
        if !vacuous.is_empty() {
            failures.push(("edit check".into(), vacuous));
        }
    }
    if let (Some(outputs), Some(interop)) = (&outputs, &options.interop) {
        failures.extend(interop::read_all(
            outputs,
            &interop.tools,
            &interop::absolute(dir),
            whole,
            options.report,
        ));
    }
    if failures.is_empty() {
        println!("corpus OK: {} file(s)", entries.len());
        ExitCode::SUCCESS
    } else {
        eprintln!("\ncorpus failures ({}):", failures.len());
        for (id, problems) in &failures {
            eprintln!("  {id}");
            for p in problems {
                eprintln!("    - {p}");
            }
        }
        ExitCode::FAILURE
    }
}

/// What is wrong with the JSON trip's outcome against the entry's `expect.json`: every file with
/// an element the lossless encoding loses data of is listed, and a listed one that now trips
/// exactly fails until its entry is updated.
fn json_expectation(entry: &Entry, findings: &json_trip::Findings) -> Option<String> {
    let expected = match &entry.expect.json {
        None => json_trip::Outcome::Exact,
        Some(JsonExpect::Lossy { .. }) => json_trip::Outcome::Lossy,
        Some(JsonExpect::Skip { .. }) => json_trip::Outcome::Skip,
    };
    (findings.outcome() != expected).then(|| {
        format!(
            "DICOM JSON: the trip is {}, not {expected:?} as the manifest expects; set \
             expect.json from --report",
            findings.describe()
        )
    })
}

/// Writes the file back where the entry asks, or for the report (REQ-PARSE-0009). Returns the
/// outcome when it ran.
fn round_trip(
    entry: &Entry,
    outcome: &Outcome<'_>,
    bytes: &[u8],
    options: &TestOptions,
    problems: &mut Vec<String>,
    sink: &mut interop::Sink<'_>,
) -> Option<roundtrip::Outcome> {
    let Outcome::Parsed(file) = outcome else {
        return None;
    };
    // A bare data set has no Part-10 header to reproduce.
    if entry.read == ReadMode::Raw || (entry.expect.roundtrip.is_none() && !options.report) {
        return None;
    }
    let result = roundtrip::run(bytes, file, sink);
    if !options.report {
        match (&entry.expect.roundtrip, &result) {
            (Some(RoundTripExpect::Exact(_)), result) if *result != roundtrip::Outcome::Exact => {
                problems.push(format!("round trip: {}", result.describe()));
            }
            (Some(RoundTripExpect::Skip { .. }), roundtrip::Outcome::Exact) => {
                problems.push("round trip now exact: replace the skip with \"exact\"".into());
            }
            _ => {}
        }
    }
    Some(result)
}

/// Takes the file through every pair of uncompressed transfer syntaxes where the entry says it
/// writes back byte for byte (REQ-PARSE-0010).
fn transcode_trips(
    entry: &Entry,
    outcome: &Outcome<'_>,
    bytes: &[u8],
    sink: &mut interop::Sink<'_>,
) -> Option<transcode::Findings> {
    let Outcome::Parsed(file) = outcome else {
        return None;
    };
    if !matches!(entry.expect.roundtrip, Some(RoundTripExpect::Exact(_))) {
        return None;
    }
    transcode::run(bytes, file, sink)
}

/// Compares our listing with DCMTK's where the entry asks, or for the report. Returns the
/// comparison's result when it ran.
fn dump_parity(
    entry: &Entry,
    outcome: &Outcome<'_>,
    path: &Path,
    options: &TestOptions,
    problems: &mut Vec<String>,
) -> Option<Result<(), String>> {
    let Outcome::Parsed(file) = outcome else {
        return None;
    };
    if entry.expect.dump.is_none() && !options.report {
        return None;
    }
    let corrections = match entry.class {
        Class::Good => parity::Corrections::None,
        Class::Bad => parity::Corrections::Allowed,
    };
    let result = parity::dcmtk_dump(&options.dcmdump, path).and_then(|theirs| {
        // DCMTK prints text as it is stored unless told to convert it: so do we, here.
        let ours = Listing::file(file).undecoded().to_string();
        parity::compare(&ours, &theirs, corrections)
    });
    if !options.report {
        match (&entry.expect.dump, &result) {
            (Some(DumpExpect::Parity(_)), Err(diff)) => {
                problems.push(format!("dump parity: {diff}"));
            }
            (Some(DumpExpect::Skip { .. }), Ok(())) => {
                problems.push("dump parity now holds: replace the skip with \"parity\"".into());
            }
            _ => {}
        }
    }
    Some(result)
}

/// One line per file of what it did, as manifest fields.
fn report(
    entry: &Entry,
    outcome: &Outcome<'_>,
    roundtrip: Option<&roundtrip::Outcome>,
    dump: Option<&Result<(), String>>,
    json: Option<&json_trip::Findings>,
) {
    let transfer_syntax = match outcome {
        Outcome::Parsed(file) => check::transfer_syntax_keyword(file).unwrap_or("?"),
        Outcome::Failed(_, message) => message,
    };
    let dump = match dump {
        None => "-".to_owned(),
        Some(Ok(())) => "parity".to_owned(),
        Some(Err(diff)) => format!("differs: {}", diff.replace('\n', " | ")),
    };
    let roundtrip = roundtrip.map_or_else(|| "-".to_owned(), roundtrip::Outcome::describe);
    // How many conformance warnings reading accepted (REQ-ENC-0009).
    let warnings = match outcome {
        Outcome::Parsed(file) => file.warnings.len().to_string(),
        Outcome::Failed(..) => "-".to_owned(),
    };
    let json = json.map_or_else(|| "-".to_owned(), json_trip::Findings::describe);
    println!(
        "REPORT\t{}\t{}\t{transfer_syntax}\t{dump}\t{roundtrip}\t{warnings}\t{json}",
        entry.id,
        outcome.describe()
    );
}

/// What the transcoding trips came to, over all files.
#[derive(Default)]
struct TranscodeTally {
    files: usize,
    identical: usize,
    through_implicit: usize,
    refused: usize,
    /// The files whose data-set Group Lengths were wrong and come back corrected, and which.
    corrected: Vec<(String, Vec<String>)>,
}

impl TranscodeTally {
    fn count(&mut self, entry: &Entry, findings: &transcode::Findings) {
        self.files += 1;
        self.identical += findings.identical;
        self.through_implicit += findings.through_implicit;
        self.refused += findings.refused;
        if !findings.corrected_group_lengths.is_empty() {
            self.corrected
                .push((entry.id.clone(), findings.corrected_group_lengths.clone()));
        }
    }

    fn print(&self) {
        println!(
            "transcoded {} file(s) both ways: {} trip(s) byte-identical, {} through Implicit VR \
             with tags, order and values kept and the second trip byte-identical, {} refused \
             (Media Storage Directory)",
            self.files, self.identical, self.through_implicit, self.refused
        );
        if !self.corrected.is_empty() {
            println!(
                "{} file(s) had a wrong data-set Group Length, and come back with it corrected, \
                 not identical to the original:",
                self.corrected.len()
            );
            for (id, group_lengths) in &self.corrected {
                println!("  {id}: {}", group_lengths.join(", "));
            }
        }
    }
}

/// What the DICOM JSON Model trips came to, over all files.
#[derive(Default)]
struct JsonTally {
    files: usize,
    lossy: usize,
    skipped: usize,
}

impl JsonTally {
    fn count(&mut self, _: &Entry, findings: &json_trip::Findings) {
        self.files += 1;
        match findings.outcome() {
            json_trip::Outcome::Exact => {}
            json_trip::Outcome::Lossy => self.lossy += 1,
            json_trip::Outcome::Skip => self.skipped += 1,
        }
    }

    fn print(&self) {
        println!(
            "DICOM JSON Model: {} file(s) encoded and decoded back: {} exactly, {} with values \
             the lossless encoding loses (expect.json lossy), {} that decode only without them \
             (expect.json skip)",
            self.files,
            self.files - self.lossy - self.skipped,
            self.lossy,
            self.skipped
        );
    }
}

/// Counts by the categories ADR 0001 §5 derives from the transfer syntax.
#[derive(Default)]
struct Tally {
    rows: std::collections::BTreeMap<String, (usize, usize)>,
}

impl Tally {
    fn count(&mut self, entry: &Entry, outcome: &Outcome<'_>, passed: bool) {
        let category = match (entry.class, outcome) {
            (Class::Bad, _) => "known-bad".to_owned(),
            (Class::Good, Outcome::Parsed(file)) => match file.meta.transfer_syntax() {
                Some(ts) if ts.is_encapsulated() => format!("encapsulated {}", ts.uid()),
                Some(ts) if ts.is_deflated() => "deflated".to_owned(),
                Some(_) => "uncompressed".to_owned(),
                None => "unsupported transfer syntax".to_owned(),
            },
            (Class::Good, Outcome::Failed(..)) => "good, known limitation".to_owned(),
        };
        let row = self.rows.entry(category).or_default();
        row.0 += 1;
        row.1 += usize::from(passed);
    }

    fn print(&self, total: usize) {
        println!("{:<44} {:>6} {:>6}", "category", "files", "as expected");
        for (category, (files, passed)) in &self.rows {
            let name = match category.strip_prefix("encapsulated ") {
                Some(uid) => format!(
                    "encapsulated: {}",
                    dcmkit_dictionary::uid(uid).map_or(uid, |e| e.keyword)
                ),
                None => category.clone(),
            };
            println!("{name:<44} {files:>6} {passed:>6}");
        }
        println!("{:<44} {total:>6}", "total");
    }
}
