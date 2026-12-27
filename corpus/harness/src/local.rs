//! A local collection of real-world files, outside the repository (#358): the same checks, the
//! same manifest schema and the same report as the public corpus, on a folder the owner collects
//! files into. Run by hand, never by CI.
//!
//! - `test --dir PATH` (or `--local`, for `$DCMKIT_LOCAL_CORPUS`) reads `PATH/manifest.toml`, whose
//!   `path`s are relative to `PATH` and which has no sources, and checks every file it lists, in
//!   parallel. A file whose SHA-256 is no longer the listed one is reported as changed, not
//!   checked. Entries not yet reviewed (`reviewed = false`) are listed apart from pass and fail.
//! - `scan --dir PATH` finds the files the manifest does not list, whatever their extension and
//!   whether or not they are Part-10 files, and appends a draft entry for each new content,
//!   `reviewed = false`, recording what the library does with it today. It never rewrites what
//!   the manifest holds: a second scan finds nothing to add.
//! - `test --unreviewed` checks the drafts alone; `--groups` (`--groups-all`) groups the drafts
//!   (every entry) checked by top folder, class, transfer syntax and `expect`, with the
//!   validation findings of each group; `review --select GLOB --note TEXT` finishes the drafts
//!   the glob selects, writing the note (and `--class`) and removing `reviewed = false`.
//!
//! The collection, its manifest, and what they hold stay out of the repository: see
//! `corpus/README.md`, "A local collection".

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Read as _;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use sha2::{Digest, Sha256};

use crate::check::{self, Outcome};
use crate::interop::Sink;
use crate::manifest::{Class, Entry, Expect, Manifest, ParseExpect, ReadMode, SCHEMA};
use crate::{
    Checks, Cli, State, Step, Tally, TestOptions, check_entry, deid, fetch, json_trip, pixels,
    roundtrip, validate,
};

mod groups;
mod review;

pub use review::review;

/// The environment variable that names the collection's folder when `--local` is given.
pub const ENV: &str = "DCMKIT_LOCAL_CORPUS";

/// The manifest's name, at the folder's root.
pub const MANIFEST: &str = "manifest.toml";

/// The collection's folder: `--dir`, else `$DCMKIT_LOCAL_CORPUS`.
pub fn dir(cli: &Cli) -> Result<PathBuf, String> {
    let dir = match &cli.dir {
        Some(dir) => dir.clone(),
        None => std::env::var_os(ENV).map(PathBuf::from).ok_or_else(|| {
            format!("a local collection needs `--dir PATH`, or ${ENV} with `--local`")
        })?,
    };
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!("{} is not a folder", dir.display()))
    }
}

/// How many files are checked at once: `--jobs`, else the machine's parallelism.
fn jobs(cli: &Cli) -> usize {
    cli.jobs
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, std::num::NonZero::get))
}

/// Maps `f` over `items` on up to `jobs` threads, and returns the results in the order of
/// `items`, one for each: an item no worker did (a thread that would not start, a poisoned lock)
/// is done on the calling thread. A panic of `f` is the caller's to catch.
fn par_map<T: Sync, R: Send>(items: &[T], jobs: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    par_map_limited(items, jobs, usize::MAX, f)
}

/// [`par_map`] where at most `spawnable` threads start, to test what happens when one cannot.
fn par_map_limited<T: Sync, R: Send>(
    items: &[T],
    jobs: usize,
    spawnable: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<R>>> = Mutex::new(items.iter().map(|_| None).collect());
    let workers = jobs.clamp(1, items.len().max(1));
    std::thread::scope(|scope| {
        for started in 0..workers {
            if started >= spawnable {
                break;
            }
            // Reading is recursive; the main thread's stack is not the measure of a worker's.
            let worker = std::thread::Builder::new()
                .stack_size(64 * 1024 * 1024)
                .spawn_scoped(scope, || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else { break };
                        let result = f(item);
                        let mut results = results.lock().unwrap_or_else(PoisonError::into_inner);
                        results[index] = Some(result);
                    }
                });
            if worker.is_err() {
                break;
            }
        }
    });
    let slots = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    // Whatever no worker did, here: never a short result.
    slots
        .into_iter()
        .zip(items)
        .map(|(slot, item)| slot.unwrap_or_else(|| f(item)))
        .collect()
}

/// `f`, with a panic turned into a message.
fn guarded<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|panic| {
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("a panic");
        format!("panicked: {message}")
    })
}

/// SHA-256 of the file at `path`, read in pieces.
fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// What checking one entry came to.
struct FileResult {
    problems: Vec<String>,
    lines: Vec<String>,
    /// What each check made of the file, for `--readable`.
    trace: Vec<Step>,
    /// Of the file, where it read.
    transfer_syntax: Option<String>,
    /// Absent where the file could not be checked: unreadable, or changed.
    tally: Option<Tally>,
    /// The validation findings of severity warning or error, folded, for `--groups`.
    findings: BTreeSet<String>,
}

fn check_one(dir: &Path, entry: &Entry, options: &TestOptions, checks: &Checks) -> FileResult {
    let unchecked = |problem: String| FileResult {
        problems: vec![problem],
        lines: Vec::new(),
        trace: Vec::new(),
        transfer_syntax: None,
        tally: None,
        findings: BTreeSet::new(),
    };
    let path = dir.join(&entry.path);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) => return unchecked(format!("cannot read the file: {e}")),
    };
    let actual = fetch::sha256_hex(&bytes);
    if actual != entry.sha256 {
        return unchecked(format!(
            "the file is not the one listed (sha256 {actual}, the manifest has {}): replaced \
             or changed; not checked",
            entry.sha256
        ));
    }
    let mut state = State {
        record: true,
        ..State::default()
    };
    let mut lines = Vec::new();
    let problems = guarded(|| {
        check_entry(
            entry, &path, &bytes, options, checks, &mut state, None, &mut lines,
        )
    })
    .unwrap_or_else(|panic| vec![panic]);
    let trace = std::mem::take(&mut state.trace);
    let transfer_syntax = state.transfer_syntax.take();
    let findings = std::mem::take(&mut state.findings);
    FileResult {
        problems,
        lines,
        trace,
        transfer_syntax,
        tally: Some(state.into_tally()),
        findings,
    }
}

/// What a run on a local collection came to.
struct Run {
    /// Whether the run checked the drafts alone (`--unreviewed`).
    drafts_only: bool,
    checked: usize,
    failures: Vec<(String, Vec<String>)>,
    unreviewed: Vec<String>,
    /// The report's lines, under `--report`, in the manifest's order.
    lines: Vec<String>,
    /// Every entry checked, in the manifest's order, for `--readable`.
    details: Vec<Detail>,
}

/// What a run found of one file, as the readable report shows it.
struct Detail {
    id: String,
    class: Class,
    reviewed: bool,
    /// The manifest's `note`.
    note: Option<String>,
    transfer_syntax: Option<String>,
    /// All the problems of the file, which the checks' steps divide, or alone where it could not
    /// be checked (unreadable, changed).
    problems: Vec<String>,
    steps: Vec<Step>,
    /// The validation findings of severity warning or error, folded (`validate::folded`).
    findings: BTreeSet<String>,
}

/// Checks the entries of `manifest` that the command line selects, in parallel: those the filter
/// takes, and only the drafts under `--unreviewed`.
fn run(
    dir: &Path,
    manifest: &Manifest,
    cli: &Cli,
    options: &TestOptions,
    checks: &Checks,
) -> (Run, Tally) {
    let drafts_only = cli.flag("--unreviewed");
    let entries: Vec<&Entry> = manifest
        .files
        .iter()
        .filter(|e| cli.wanted(e) && !(drafts_only && e.reviewed))
        .collect();
    let results = par_map(&entries, jobs(cli), |entry| {
        check_one(dir, entry, options, checks)
    });
    let mut tally = Tally::default();
    let mut run = Run {
        drafts_only,
        checked: entries.len(),
        failures: Vec::new(),
        lines: Vec::new(),
        details: Vec::new(),
        unreviewed: entries
            .iter()
            .filter(|entry| !entry.reviewed)
            .map(|entry| entry.id.clone())
            .collect(),
    };
    for (entry, result) in entries.iter().zip(results) {
        run.lines.extend(result.lines);
        run.details.push(Detail {
            id: entry.id.clone(),
            class: entry.class,
            reviewed: entry.reviewed,
            note: entry.note.clone(),
            transfer_syntax: result.transfer_syntax,
            problems: result.problems.clone(),
            steps: result.trace,
            findings: result.findings,
        });
        if let Some(files) = result.tally {
            tally.merge(files);
        }
        if !result.problems.is_empty() {
            run.failures.push((entry.id.clone(), result.problems));
        }
    }
    (run, tally)
}

/// `test` on a local collection.
pub fn test(dir: &Path, cli: &Cli, options: &TestOptions, checks: &Checks) -> ExitCode {
    let (text, manifest) = match Manifest::load_local(&dir.join(MANIFEST)) {
        Ok(loaded) => loaded,
        Err(e) => {
            eprintln!("{e}\nrun `cargo xtask corpus scan` to start one");
            return ExitCode::FAILURE;
        }
    };
    let (run, tally) = run(dir, &manifest, cli, options, checks);
    // The summary first; the detail of each file only on request (--report).
    println!("{}", summary(&run, manifest.files.len()));
    tally.print(run.checked);
    if !run.lines.is_empty() {
        println!(
            "
per file:"
        );
        for line in &run.lines {
            println!("{line}");
        }
        println!();
    }
    // `--report` does not compare with the manifest, so what `--readable` shows of a report run
    // comes from a second, comparing pass.
    let second = (cli.flag("--readable") && options.report)
        .then(|| self::run(dir, &manifest, cli, &options.comparing(), checks).0);
    let readable = cli.flag("--readable").then(|| Readable {
        details: &second.as_ref().unwrap_or(&run).details,
        all: options.report,
    });
    let grouped = if cli.flag("--groups") || cli.flag("--groups-all") {
        match groups::expects(&text) {
            Ok(expects) => Some(groups::report(
                &manifest,
                &expects,
                &run.details,
                cli.flag("--groups-all"),
                options.report,
            )),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    conclude(
        &run,
        Ending {
            groups: grouped,
            readable,
        },
        options.report,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    )
}

/// The run's first line: what it checked, and of a run of the drafts alone, that it is one.
fn summary(run: &Run, listed: usize) -> String {
    if run.drafts_only {
        format!(
            "local collection, drafts only (--unreviewed): {} entries not yet reviewed checked, {} \
             failed; the other {} of the {listed} entries, reviewed or filtered out, not checked: \
             a run without --unreviewed is the verdict",
            run.checked,
            run.failures.len(),
            listed - run.checked
        )
    } else {
        format!(
            "local collection: {} of {listed} entries checked, {} failed, {} not yet reviewed",
            run.checked,
            run.failures.len(),
            run.unreviewed.len()
        )
    }
}

/// What a run ends with, after the verdict: the groups, then the readable report, each where
/// asked for.
struct Ending<'a> {
    groups: Option<String>,
    readable: Option<Readable<'a>>,
}

/// What the readable report lists.
struct Readable<'a> {
    details: &'a [Detail],
    /// Every file with its checks, not only counts of those that passed (`--readable --report`).
    all: bool,
}

/// The end of a run: the entries not yet reviewed, the failures and the verdict, and last the
/// readable report, so that it is what is left on the screen.
fn conclude(
    run: &Run,
    ending: Ending<'_>,
    report: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> ExitCode {
    // Nothing to do where a stream is gone: the verdict is the exit status.
    let _ = write_conclusion(run, ending, report, out, err);
    if run.failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn write_conclusion(
    run: &Run,
    ending: Ending<'_>,
    report: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> std::io::Result<()> {
    if !run.unreviewed.is_empty() {
        writeln!(
            out,
            "{} entries not yet reviewed (reviewed = false): their expectations record what the \
             library did when they were scanned, not what the standard says; review each against \
             PS3.x, set `class`, write a `note`, file genuine faults and link them with \
             `issue = N`, then remove the key (`--unreviewed --groups` groups them, `corpus \
             review --select GLOB` finishes a group)",
            run.unreviewed.len()
        )?;
        let shown = if report { run.unreviewed.len() } else { 10 };
        for id in run.unreviewed.iter().take(shown) {
            writeln!(out, "  {id}")?;
        }
        if run.unreviewed.len() > shown {
            writeln!(
                out,
                "  ... {} more (--report lists them all)",
                run.unreviewed.len() - shown
            )?;
        }
    }
    if run.failures.is_empty() && run.drafts_only {
        writeln!(
            out,
            "corpus OK: {} draft(s) (--unreviewed: the reviewed entries were not checked)",
            run.checked
        )?;
    } else if run.failures.is_empty() {
        writeln!(out, "corpus OK: {} file(s)", run.checked)?;
    } else {
        writeln!(err, "\ncorpus failures ({}):", run.failures.len())?;
        for (id, problems) in &run.failures {
            writeln!(err, "  {id}")?;
            for problem in problems {
                writeln!(err, "    - {problem}")?;
            }
        }
    }
    // Both streams are flushed first, so that the sections are last wherever they go.
    err.flush()?;
    out.flush()?;
    if let Some(groups) = &ending.groups {
        write!(out, "{groups}")?;
    }
    if let Some(readable) = ending.readable {
        write!(out, "{}", readable_report(readable.details, readable.all))?;
    }
    out.flush()?;
    Ok(())
}

/// How many characters of one problem the readable report shows.
const PROBLEM_WIDTH: usize = 240;

/// `text` on one line, cut to `limit` characters.
fn short(text: &str, limit: usize) -> String {
    let line = text
        .split('\n')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" | ");
    if line.chars().count() <= limit {
        return line;
    }
    let mut cut: String = line.chars().take(limit).collect();
    cut.push_str("...");
    cut
}

/// The files of a run, those that need attention first: failures, then those not yet reviewed
/// (labeled checks for each), then those that passed, as counts by transfer syntax, or each with
/// its checks where `all`.
fn readable_report(details: &[Detail], all: bool) -> String {
    let failed: Vec<&Detail> = details.iter().filter(|d| !d.problems.is_empty()).collect();
    let unreviewed: Vec<&Detail> = details
        .iter()
        .filter(|d| d.problems.is_empty() && !d.reviewed)
        .collect();
    let passed: Vec<&Detail> = details
        .iter()
        .filter(|d| d.problems.is_empty() && d.reviewed)
        .collect();
    let mut text = format!(
        "\n=== readable report: {} file(s): {} failed, {} not yet reviewed, {} passed ===\n",
        details.len(),
        failed.len(),
        unreviewed.len(),
        passed.len()
    );
    for (label, group) in [("FAILED", &failed), ("NOT YET REVIEWED", &unreviewed)] {
        for detail in group {
            file_block(&mut text, label, detail);
        }
    }
    if all {
        for detail in &passed {
            file_block(&mut text, "PASSED", detail);
        }
    } else if !passed.is_empty() {
        let mut by_syntax: BTreeMap<&str, usize> = BTreeMap::new();
        for detail in &passed {
            *by_syntax
                .entry(detail.transfer_syntax.as_deref().unwrap_or("not read"))
                .or_default() += 1;
        }
        let _ = writeln!(
            text,
            "\nPASSED: {} file(s), every check as the manifest expects (--report lists them):",
            passed.len()
        );
        for (syntax, count) in by_syntax {
            let _ = writeln!(text, "  {count:>6}  {syntax}");
        }
    }
    text
}

/// One file: its id, class and transfer syntax, the note, then a line for each check.
fn file_block(text: &mut String, label: &str, detail: &Detail) {
    let class = match detail.class {
        Class::Good => "good",
        Class::Bad => "bad",
    };
    let _ = writeln!(
        text,
        "\n{label}  {}\n  class {class}, transfer syntax {}",
        detail.id,
        detail
            .transfer_syntax
            .as_deref()
            .unwrap_or("none (not read)")
    );
    if let Some(note) = detail.note.as_deref().filter(|_| label != "PASSED") {
        let _ = writeln!(text, "  note: {}", short(note, PROBLEM_WIDTH));
    }
    if detail.steps.is_empty() {
        // Not checked: unreadable or changed.
        for problem in &detail.problems {
            let _ = writeln!(text, "  {:<18} {}", "file", short(problem, PROBLEM_WIDTH));
        }
    }
    for step in &detail.steps {
        match step.problems.as_slice() {
            [] => {
                let ok = if step.recorded {
                    "ok (as recorded)"
                } else {
                    "ok"
                };
                let _ = match &step.detail {
                    Some(detail) => writeln!(
                        text,
                        "  {:<18} {ok}: {}",
                        step.check,
                        short(detail, PROBLEM_WIDTH)
                    ),
                    None => writeln!(text, "  {:<18} {ok}", step.check),
                };
            }
            problems => {
                for (index, problem) in problems.iter().enumerate() {
                    let label = if index == 0 { step.check } else { "" };
                    let _ = writeln!(
                        text,
                        "  {label:<18} FAILED: {}",
                        short(problem, PROBLEM_WIDTH)
                    );
                }
            }
        }
    }
    // Problems no step claims (a panic, say) are not lost.
    let claimed: usize = detail.steps.iter().map(|s| s.problems.len()).sum();
    if !detail.steps.is_empty() {
        for problem in detail.problems.iter().skip(claimed) {
            let _ = writeln!(
                text,
                "  {:<18} FAILED: {}",
                "other",
                short(problem, PROBLEM_WIDTH)
            );
        }
    }
}

/// What a scan found.
#[derive(Debug, Default, PartialEq, Eq)]
struct Scanned {
    /// The ids of the entries appended.
    added: Vec<String>,
    /// Files whose content is listed already, or came earlier in this scan: the file, and the
    /// path that holds that content.
    duplicates: Vec<(String, String)>,
    /// Files no draft could be made of, and why.
    skipped: Vec<(String, String)>,
}

/// The files under `dir`, as paths relative to it with `/`, sorted, but for the manifest at the
/// root. Links are not followed. Anything unreadable or not UTF-8 goes into `skipped`.
fn walk(dir: &Path, relative: &str, files: &mut Vec<String>, skipped: &mut Vec<(String, String)>) {
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(e) => {
            skipped.push((relative.to_owned(), format!("cannot list the folder: {e}")));
            return;
        }
    };
    let mut names: Vec<_> = listing.filter_map(Result::ok).collect();
    names.sort_by_key(std::fs::DirEntry::file_name);
    for item in names {
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            skipped.push((
                format!("{relative}<name not UTF-8>"),
                "the name is not UTF-8".to_owned(),
            ));
            continue;
        };
        let rel = format!("{relative}{name}");
        match item.file_type() {
            Ok(kind) if kind.is_dir() => {
                walk(&item.path(), &format!("{rel}/"), files, skipped);
            }
            Ok(kind) if kind.is_file() && rel != MANIFEST => files.push(rel),
            Ok(kind) if kind.is_symlink() => {
                skipped.push((rel, "a link, which a scan does not follow".to_owned()));
            }
            _ => {}
        }
    }
}

/// `scan`: appends a draft entry for each file of `dir` the manifest does not list.
pub fn scan(dir: &Path, cli: &Cli, checks: &Checks) -> ExitCode {
    match scan_dir(dir, jobs(cli), checks) {
        Ok(scanned) => {
            for (file, twin) in &scanned.duplicates {
                println!("duplicate: {file} has the content of {twin}; not added");
            }
            for (file, why) in &scanned.skipped {
                println!("not drafted: {file}: {why}");
            }
            println!(
                "scan: {} draft(s) appended to {MANIFEST} (reviewed = false), {} duplicate(s), {} \
                 not drafted",
                scanned.added.len(),
                scanned.duplicates.len(),
                scanned.skipped.len()
            );
            if !scanned.added.is_empty() {
                println!(
                    "review each against PS3.x, then remove `reviewed = false`: `cargo xtask \
                     corpus test --local --unreviewed --groups` groups the entries not yet \
                     reviewed, and `cargo xtask corpus review --local --select GLOB --note TEXT` \
                     finishes a group"
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// A path as the manifest spells it: `/` between components.
fn normalized(path: &str) -> String {
    path.replace('\\', "/")
}

/// The manifest at `path` as text and parsed, or an empty one where there is none.
fn read_manifest(path: &Path) -> Result<(String, Manifest), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => format!("schema = {SCHEMA}\n"),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let manifest = Manifest::parse(&text, true).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((text, manifest))
}

/// The paths a manifest lists, and its contents by SHA-256 with the path that holds each.
fn listed(manifest: &Manifest) -> (BTreeSet<String>, BTreeMap<String, String>) {
    let paths = manifest.files.iter().map(|e| normalized(&e.path)).collect();
    let content = manifest
        .files
        .iter()
        .map(|e| (e.sha256.clone(), normalized(&e.path)))
        .collect();
    (paths, content)
}

fn scan_dir(dir: &Path, jobs: usize, checks: &Checks) -> Result<Scanned, String> {
    scan_dir_with(dir, jobs, checks, || {})
}

/// [`scan_dir`], calling `before_write` once the drafts are made and before the manifest is read
/// again to be appended to.
fn scan_dir_with(
    dir: &Path,
    jobs: usize,
    checks: &Checks,
    before_write: impl FnOnce(),
) -> Result<Scanned, String> {
    let manifest_path = dir.join(MANIFEST);
    let (_, manifest) = read_manifest(&manifest_path)?;
    let mut scanned = Scanned::default();
    let mut files = Vec::new();
    walk(dir, "", &mut files, &mut scanned.skipped);

    let (paths, mut content) = listed(&manifest);
    let unlisted: Vec<String> = files.into_iter().filter(|f| !paths.contains(f)).collect();
    let hashes = par_map(&unlisted, jobs, |file| sha256_file(&dir.join(file)));
    let mut new = Vec::new();
    for (file, hash) in unlisted.into_iter().zip(hashes) {
        match hash {
            Err(e) => scanned
                .skipped
                .push((file, format!("cannot read the file: {e}"))),
            Ok(hash) => match content.get(&hash) {
                Some(twin) => scanned.duplicates.push((file, twin.clone())),
                None => {
                    content.insert(hash.clone(), file.clone());
                    new.push((file, hash));
                }
            },
        }
    }

    let drafts = par_map(&new, jobs, |(file, hash)| {
        guarded(|| draft(dir, file, hash, checks)).and_then(|drafted| drafted)
    });
    before_write();
    // The manifest may have been edited meanwhile (a review takes a while): append to what it
    // holds now, after the same checks against it, and replace it in one step.
    let (mut text, current) = read_manifest(&manifest_path)?;
    let (paths, mut content) = listed(&current);
    if !text.ends_with('\n') {
        text.push('\n');
    }
    for ((file, hash), drafted) in new.into_iter().zip(drafts) {
        if paths.contains(&file) {
            scanned
                .skipped
                .push((file, "listed in the manifest meanwhile".to_owned()));
            continue;
        }
        if let Some(twin) = content.get(&hash) {
            scanned.duplicates.push((file, twin.clone()));
            continue;
        }
        match drafted {
            Ok(toml) => {
                text.push('\n');
                text.push_str(&toml);
                content.insert(hash, file.clone());
                scanned.added.push(file);
            }
            Err(why) => scanned.skipped.push((file, why)),
        }
    }
    if scanned.added.is_empty() {
        return Ok(scanned);
    }
    // What is written must be a manifest the test reads: the existing entries are untouched, so
    // this finds a fault of the drafts.
    Manifest::parse(&text, true)
        .map_err(|e| format!("the drafts make an invalid manifest: {e}"))?;
    replace_manifest(dir, &text)?;
    Ok(scanned)
}

/// Replaces the manifest of `dir` with `text` in one step: written beside it, then renamed over
/// it, so that a reader sees the old manifest or the new one, never a part.
fn replace_manifest(dir: &Path, text: &str) -> Result<(), String> {
    let manifest_path = dir.join(MANIFEST);
    let temporary = dir.join(format!("{MANIFEST}.tmp"));
    std::fs::write(&temporary, text)
        .and_then(|()| std::fs::rename(&temporary, &manifest_path))
        .map_err(|e| format!("cannot write {}: {e}", manifest_path.display()))
}

/// `value` as a TOML basic string.
fn quoted(value: &str) -> String {
    toml::Value::String(value.to_owned()).to_string()
}

/// A draft entry for the file `file` of `dir`, whose SHA-256 is `sha256`: what the library does
/// with it now, as expectations. Where a check is not selected, its key is left out.
fn draft(dir: &Path, file: &str, sha256: &str, checks: &Checks) -> Result<String, String> {
    let bytes = std::fs::read(dir.join(file)).map_err(|e| format!("cannot read the file: {e}"))?;
    // A file that is no Part-10 file may be a bare data set.
    let mut read = ReadMode::Part10;
    let mut outcome = check::read(&bytes, read);
    if matches!(outcome, Outcome::Failed(..)) {
        let raw = check::read(&bytes, ReadMode::Raw);
        if matches!(raw, Outcome::Parsed(_)) {
            outcome = raw;
            read = ReadMode::Raw;
        }
    }
    let mut text = String::new();
    let _ = writeln!(text, "[[file]]");
    let _ = writeln!(text, "id = {}", quoted(file));
    let _ = writeln!(text, "path = {}", quoted(file));
    let _ = writeln!(text, "sha256 = {}", quoted(sha256));
    let mut expect = Vec::new();
    match &outcome {
        Outcome::Failed(name, _) => {
            let _ = writeln!(text, "class = \"bad\"");
            expect.push(format!("parse = {{ error = {} }}", quoted(name)));
        }
        Outcome::Parsed(parsed) => {
            let keyword = check::transfer_syntax_keyword(parsed).ok_or(
                "reads, but under a transfer syntax the harness cannot name: write its entry by \
                 hand",
            )?;
            let good = read == ReadMode::Part10 && parsed.warnings.is_empty();
            let _ = writeln!(text, "class = \"{}\"", if good { "good" } else { "bad" });
            if read == ReadMode::Raw {
                let _ = writeln!(text, "read = \"raw\"");
            }
            let _ = writeln!(text, "transfer_syntax = {}", quoted(keyword));
            expect.push("parse = \"ok\"".to_owned());
            if read == ReadMode::Part10 && checks.has("roundtrip") {
                let entry = scratch_entry(file, sha256);
                let mut sink = Sink::new(None, &entry);
                expect.push(match roundtrip::run(&bytes, parsed, &mut sink).0 {
                    roundtrip::Outcome::Exact => "roundtrip = \"exact\"".to_owned(),
                    _ => "roundtrip = { skip = \"draft: writing it back does not reproduce the \
                          file\" }"
                        .to_owned(),
                });
            }
            if checks.has("json") {
                let findings = json_trip::run(&parsed.dataset);
                match findings.outcome() {
                    json_trip::Outcome::Exact => {}
                    json_trip::Outcome::Lossy => expect.push(format!(
                        "json = {{ lossy = {} }}",
                        quoted(&format!("draft: {}", findings.exempt.join("; ")))
                    )),
                    json_trip::Outcome::Skip => expect.push(format!(
                        "json = {{ skip = {} }}",
                        quoted(&format!(
                            "draft: decoding fails: {}",
                            findings.failed_on_exempt.as_deref().unwrap_or_default()
                        ))
                    )),
                }
            }
            if checks.has("pixels")
                && let Some((failure, why)) = pixels::run(parsed, &bytes, read).draft()
            {
                expect.push(format!(
                    "pixels = {{ error = {}, why = {} }}",
                    quoted(failure.name()),
                    quoted(&format!("draft: {why}"))
                ));
            }
        }
    }
    if checks.has("validate")
        && let validate::Outcome::Validated(rules, _) = validate::run(&bytes)
        && !rules.is_empty()
    {
        let rules: Vec<String> = rules.iter().map(|rule| quoted(rule)).collect();
        expect.push(format!("validate = [{}]", rules.join(", ")));
    }
    if checks.has("deid")
        && let Some((Some(refused), why)) = deid::refusal(&bytes, read == ReadMode::Raw)
    {
        expect.push(format!(
            "deid = {{ refused = {}, why = {} }}",
            quoted(refused.name()),
            quoted(&format!("draft: {why}"))
        ));
    }
    let _ = writeln!(text, "reviewed = false");
    let _ = writeln!(text, "expect = {{ {} }}", expect.join(", "));
    Ok(text)
}

/// An entry that holds only what a sink asks of one.
fn scratch_entry(id: &str, sha256: &str) -> Entry {
    Entry {
        id: id.to_owned(),
        source: String::new(),
        path: id.to_owned(),
        sha256: sha256.to_owned(),
        class: Class::Bad,
        read: ReadMode::Part10,
        transfer_syntax: None,
        features: Vec::new(),
        note: None,
        expect: Expect {
            parse: ParseExpect::Error {
                error: String::new(),
                issue: None,
            },
            dump: None,
            roundtrip: None,
            json: None,
            dcm2json: None,
            validate: None,
            validate_false: None,
            deid: None,
            fileset: None,
            pixels: None,
        },
        reviewed: false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use dcmkit::core::Vr;
    use dcmkit::dictionary::{tags, uids};
    use dcmkit::encoding::TransferSyntax;
    use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
    use dcmkit::parser::{WriteOptions, write_file};

    use super::{MANIFEST, Scanned, run, scan_dir};
    use crate::manifest::Manifest;
    use crate::{Checks, Cli, TestOptions};

    /// A folder under the system's temporary one, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("dcmkit-local-corpus-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("a temporary folder");
            Folder(path)
        }

        fn write(&self, name: &str, bytes: &[u8]) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
            std::fs::write(path, bytes).expect("a file");
        }

        fn manifest(&self) -> String {
            std::fs::read_to_string(self.0.join(MANIFEST)).unwrap_or_default()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn instance(patient: &str) -> Dataset<'static> {
        let mut set = Dataset::new();
        set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
            .expect("uid");
        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.358.1")
            .expect("uid");
        set.set_str(tags::PATIENT_NAME, patient).expect("name");
        set.set_str(tags::MODALITY, "CT").expect("modality");
        set.insert(DataElement::bytes(
            tags::ROWS,
            Vr::Us,
            2u16.to_le_bytes().to_vec(),
        ));
        set
    }

    fn part10(patient: &str) -> Vec<u8> {
        let file = DicomFile::new(FileMeta::new(Dataset::new()), instance(patient));
        write_file(
            &file,
            TransferSyntax::ExplicitVrLittleEndian,
            WriteOptions::new(),
        )
        .expect("a file")
        .bytes
    }

    /// The same data set, without File Meta Information: a bare data set.
    fn bare(patient: &str) -> Vec<u8> {
        let bytes = part10(patient);
        let file = dcmkit::parser::read_file(&bytes).expect("reads");
        let mut out = Vec::new();
        dcmkit::parser::encode_dataset(
            &file.dataset,
            TransferSyntax::ExplicitVrLittleEndian,
            dcmkit::encoding::EncodeOptions::new(),
            &mut out,
        )
        .expect("encodes");
        out
    }

    fn options() -> TestOptions {
        TestOptions {
            parity: false,
            report: false,
            dcmdump: String::new(),
            dcm2json: String::new(),
            dcmkit: PathBuf::new(),
            interop: None,
            dciodvfy: None,
        }
    }

    /// Every check that needs no other program.
    fn checks() -> Checks {
        Checks::parse(Some(
            "parse,recover,edit,deid,pixels,json,roundtrip,transcode,validate",
        ))
        .expect("checks")
    }

    fn cli(args: &[&str]) -> Cli {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        Cli::parse(&args).expect("arguments")
    }

    /// A folder with new, duplicate and non-Part-10 files, in a subfolder as well.
    fn collection(name: &str) -> Folder {
        let folder = Folder::new(name);
        folder.write("a.dcm", &part10("Doe^A"));
        folder.write("sub/b.noextension", &part10("Doe^B"));
        folder.write("sub/copy-of-a", &part10("Doe^A"));
        folder.write("c.raw", &bare("Doe^C"));
        folder.write("notes.txt", b"this is not a DICOM file at all");
        folder
    }

    fn files(manifest: &Manifest) -> Vec<(&str, bool)> {
        manifest
            .files
            .iter()
            .map(|e| (e.path.as_str(), e.reviewed))
            .collect()
    }

    #[test]
    fn scan_drafts_new_files_once_and_a_second_scan_is_a_no_op() {
        let folder = collection("scan");
        let scanned = scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        assert_eq!(
            scanned.added,
            ["a.dcm", "c.raw", "notes.txt", "sub/b.noextension"]
        );
        assert_eq!(
            scanned.duplicates,
            [("sub/copy-of-a".to_owned(), "a.dcm".to_owned())]
        );
        let text = folder.manifest();
        let manifest = Manifest::parse(&text, true).expect("a valid local manifest");
        assert_eq!(
            files(&manifest),
            [
                ("a.dcm", false),
                ("c.raw", false),
                ("notes.txt", false),
                ("sub/b.noextension", false)
            ]
        );
        let by_path = |path: &str| {
            manifest
                .files
                .iter()
                .find(|e| e.path == path)
                .expect("listed")
        };
        assert_eq!(by_path("c.raw").read, crate::manifest::ReadMode::Raw);
        assert_eq!(by_path("notes.txt").class, crate::manifest::Class::Bad);
        assert!(text.contains("reviewed = false"));

        let again = scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        assert!(again.added.is_empty(), "{again:?}");
        assert_eq!(again.duplicates.len(), 1);
        assert_eq!(folder.manifest(), text, "the manifest is not touched");
    }

    #[test]
    fn scan_appends_and_never_rewrites_a_reviewed_entry() {
        let folder = collection("append");
        scan_dir(&folder.0, 1, &Checks::parse(None).expect("all")).expect("scans");
        // Review one entry by hand, and add a file.
        let reviewed =
            folder
                .manifest()
                .replacen("reviewed = false", "note = \"checked by hand\"", 1);
        std::fs::write(folder.0.join(MANIFEST), &reviewed).expect("written");
        folder.write("later.dcm", &part10("Doe^Later"));
        let scanned = scan_dir(&folder.0, 1, &Checks::parse(None).expect("all")).expect("scans");
        assert_eq!(scanned.added, ["later.dcm"]);
        let text = folder.manifest();
        assert!(text.starts_with(&reviewed), "only appended to");
        assert!(text.contains("checked by hand"));
    }

    #[test]
    fn a_draft_manifest_passes_and_lists_the_entries_not_yet_reviewed() {
        let folder = collection("pass");
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let manifest = Manifest::parse(&folder.manifest(), true).expect("valid");
        let (run, tally) = run(
            &folder.0,
            &manifest,
            &cli(&["test", "--local"]),
            &options(),
            &checks(),
        );
        assert_eq!(run.failures, Vec::<(String, Vec<String>)>::new());
        assert_eq!(run.checked, 4);
        assert_eq!(run.unreviewed.len(), 4, "listed apart from pass and fail");
        drop(tally);

        // Reviewed: no longer listed.
        let reviewed = folder.manifest().replace("reviewed = false\n", "");
        let manifest = Manifest::parse(&reviewed, true).expect("valid");
        let (run, _) = run_again(&folder.0, &manifest);
        assert!(run.unreviewed.is_empty());
        assert!(run.failures.is_empty());
    }

    fn run_again(dir: &Path, manifest: &Manifest) -> (super::Run, crate::Tally) {
        run(
            dir,
            manifest,
            &cli(&["test", "--local"]),
            &options(),
            &checks(),
        )
    }

    /// A DICOMDIR: a file of Media Storage Directory Storage (PS3.10 §7.1), whose data set holds
    /// a Directory Record Sequence (0004,1220) of the Basic Directory IOD (PS3.3 §F.3).
    fn dicomdir() -> Vec<u8> {
        let mut meta = Dataset::new();
        meta.set_uid(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            uids::MEDIA_STORAGE_DIRECTORY_STORAGE,
        )
        .expect("uid");
        meta.set_uid(
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            "1.2.826.0.1.3680043.2.1125.388.1",
        )
        .expect("uid");
        let mut set = Dataset::new();
        set.set_str(tags::FILE_SET_ID, "SET1").expect("id");
        set.set_sequence(tags::DIRECTORY_RECORD_SEQUENCE, Vec::new())
            .expect("sequence");
        let file = DicomFile::new(FileMeta::new(meta), set);
        write_file(
            &file,
            TransferSyntax::ExplicitVrLittleEndian,
            WriteOptions::new(),
        )
        .expect("a file")
        .bytes
    }

    /// `scan` drafts the refusal of a file the de-identification refuses, which then passes as
    /// listed; unlisted it fails, and a file listed as refused that is de-identified fails too.
    #[test]
    fn an_expected_refusal_is_drafted_and_checked() {
        let folder = collection("refusal");
        folder.write("DICOMDIR", &dicomdir());
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let text = folder.manifest().replace("reviewed = false\n", "");
        assert!(
            text.contains("deid = { refused = \"Directory\", why = \"draft: "),
            "{text}"
        );
        let manifest = Manifest::parse(&text, true).expect("valid");
        let (run, _) = run_again(&folder.0, &manifest);
        assert_eq!(run.failures, Vec::<(String, Vec<String>)>::new());

        let mut manifest = Manifest::parse(&text, true).expect("valid");
        let index = |manifest: &Manifest, path: &str| {
            manifest
                .files
                .iter()
                .position(|entry| entry.path == path)
                .expect("listed")
        };
        let directory = index(&manifest, "DICOMDIR");
        let refusal = manifest.files[directory].expect.deid.take();
        let file = index(&manifest, "a.dcm");
        manifest.files[file].expect.deid = refusal;
        let (run, _) = run_again(&folder.0, &manifest);
        let failed = |id: &str, problem: &str| {
            run.failures
                .iter()
                .any(|(failed, problems)| failed == id && problems[0].contains(problem))
        };
        assert!(
            failed("DICOMDIR", "refused, not as listed"),
            "{:?}",
            run.failures
        );
        assert!(
            failed("a.dcm", "listed as refused (Directory), yet de-identified"),
            "{:?}",
            run.failures
        );
        assert_eq!(run.failures.len(), 2, "{:?}", run.failures);
    }

    #[test]
    fn a_changed_file_and_an_unmet_expectation_fail() {
        let folder = collection("fail");
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let text = folder.manifest();

        // A file replaced by another.
        folder.write("a.dcm", &part10("Doe^Other"));
        let manifest = Manifest::parse(&text, true).expect("valid");
        let (run, _) = run_again(&folder.0, &manifest);
        assert_eq!(run.failures.len(), 1, "{:?}", run.failures);
        assert_eq!(run.failures[0].0, "a.dcm");
        assert!(
            run.failures[0].1[0].contains("not the one listed"),
            "{:?}",
            run.failures
        );
        folder.write("a.dcm", &part10("Doe^A"));

        // An expectation the file does not meet.
        let wrong = text.replacen("error = \"", "error = \"Bogus", 1);
        assert_ne!(wrong, text, "the junk file fails to read");
        let manifest = Manifest::parse(&wrong, true).expect("valid");
        let (run, _) = run_again(&folder.0, &manifest);
        assert_eq!(run.failures.len(), 1, "{:?}", run.failures);
        assert_eq!(run.failures[0].0, "notes.txt");
        assert!(
            run.failures[0]
                .1
                .iter()
                .any(|p| p.contains("parse: expected error Bogus"))
        );

        // A file that is gone.
        std::fs::remove_file(folder.0.join("notes.txt")).expect("removed");
        let manifest = Manifest::parse(&text, true).expect("valid");
        let (run, _) = run_again(&folder.0, &manifest);
        assert!(
            run.failures
                .iter()
                .any(|(id, p)| id == "notes.txt" && p[0].contains("cannot read")),
            "{:?}",
            run.failures
        );
    }

    /// A collection with one failing file, one not yet reviewed and two that pass.
    fn mixed(name: &str) -> (Folder, super::Run) {
        let folder = collection(name);
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let wrong = folder
            .manifest()
            .replacen("error = \"", "error = \"Bogus", 1);
        let mut manifest = Manifest::parse(&wrong, true).expect("valid");
        for entry in &mut manifest.files {
            if entry.path != "sub/b.noextension" {
                entry.reviewed = true;
            }
            if entry.path == "notes.txt" {
                entry.note = Some("a note\nover two lines".to_owned());
            }
        }
        let (run, _) = run_again(&folder.0, &manifest);
        (folder, run)
    }

    /// What `conclude` writes, the two streams into one, in the order written.
    fn concluded(run: &super::Run, readable: Option<super::Readable<'_>>) -> String {
        struct Both<'a>(&'a std::cell::RefCell<Vec<u8>>);
        impl std::io::Write for Both<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.borrow_mut().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buffer = std::cell::RefCell::new(Vec::new());
        let ending = super::Ending {
            groups: None,
            readable,
        };
        super::conclude(run, ending, false, &mut Both(&buffer), &mut Both(&buffer));
        String::from_utf8(buffer.into_inner()).expect("text")
    }

    #[test]
    fn the_readable_report_ends_the_run_with_failures_first_and_labeled_checks() {
        let (_folder, run) = mixed("readable");
        let text = concluded(
            &run,
            Some(super::Readable {
                details: &run.details,
                all: false,
            }),
        );
        let at = |needle: &str| {
            text.find(needle)
                .unwrap_or_else(|| panic!("{needle:?} in {text}"))
        };
        // After the failures, which come after the not-yet-reviewed list.
        assert!(at("not yet reviewed (reviewed = false)") < at("corpus failures (1)"));
        assert!(at("corpus failures (1)") < at("=== readable report: 4 file(s)"));
        let failed = at("FAILED  notes.txt");
        let unreviewed = at("NOT YET REVIEWED  sub/b.noextension");
        let passed = at("PASSED: 2 file(s)");
        assert!(at("=== readable report") < failed && failed < unreviewed && unreviewed < passed);
        // Labeled checks, with what was expected, for the failing file.
        let block = &text[failed..unreviewed];
        assert!(
            block.contains("FAILED: parse: expected error Bogus"),
            "{block}"
        );
        assert!(block.contains("validate"), "{block}");
        // And for the one to review.
        let block = &text[unreviewed..passed];
        assert!(
            block.contains("class good, transfer syntax ExplicitVRLittleEndian"),
            "{block}"
        );
        assert!(block.contains("parse") && block.contains("ok: reads, 0 conformance warnings"));
        assert!(
            block.contains("round trip") && block.contains("DICOM JSON"),
            "{block}"
        );
        // Passed files are counts by transfer syntax, not blocks.
        assert!(text[passed..].contains("ExplicitVRLittleEndian"), "{text}");
        assert!(!text.contains("PASSED  a.dcm"));
        // Without the option, the output is the same but for the appended section.
        let plain = concluded(&run, None);
        assert!(!plain.contains("readable report"));
        assert_eq!(
            text.strip_prefix(plain.as_str())
                .map(|rest| rest.starts_with("\n=== readable report")),
            Some(true)
        );
    }

    #[test]
    fn the_readable_report_lists_every_file_when_asked_and_shortens_what_is_long() {
        let (_folder, run) = mixed("readable-all");
        let text = super::readable_report(&run.details, true);
        assert!(text.contains("PASSED  a.dcm"), "{text}");
        assert!(text.contains("note: a note | over two lines"), "{text}");
        assert!(text.contains("PASSED  c.raw"), "{text}");
        assert!(text.contains("FAILED  notes.txt"), "{text}");
        assert!(!text.contains("every check as the manifest expects"));
        let long = super::short(&"é\nx".repeat(400), 20);
        assert_eq!(long.chars().count(), 23, "{long}");
        assert!(long.ends_with("..."));
    }

    #[test]
    fn a_state_that_does_not_record_keeps_no_steps() {
        let folder = collection("no-trace");
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let manifest = Manifest::parse(&folder.manifest(), true).expect("valid");
        let entry = &manifest.files[0];
        let path = folder.0.join(&entry.path);
        let bytes = std::fs::read(&path).expect("read");
        let mut state = crate::State::default();
        crate::check_entry(
            entry,
            &path,
            &bytes,
            &options(),
            &checks(),
            &mut state,
            None,
            &mut Vec::new(),
        );
        assert!(state.trace.is_empty());
    }

    /// `scan` drafts the error of a file whose image has no description, which then passes as
    /// listed; unlisted it fails.
    #[test]
    fn an_image_without_a_description_is_drafted_and_checked() {
        let folder = Folder::new("pixels");
        folder.write("described.dcm", &part10("Doe^A"));
        let mut set = instance("Doe^B");
        set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 4]));
        let file = DicomFile::new(FileMeta::default(), set);
        let syntax = TransferSyntax::ExplicitVrLittleEndian;
        let bytes = write_file(&file, syntax, WriteOptions::new()).expect("a file");
        folder.write("image.dcm", &bytes.bytes);
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");

        let text = folder.manifest();
        let draft = "pixels = { error = \"Missing\", why = \"draft: data set: Missing: ";
        assert_eq!(text.matches("pixels = {").count(), 1, "{text}");
        assert!(text.contains(draft), "{text}");
        let mut manifest = Manifest::parse(&text, true).expect("valid");
        let (run, _) = run_again(&folder.0, &manifest);
        assert_eq!(run.failures, Vec::<(String, Vec<String>)>::new());

        for entry in &mut manifest.files {
            entry.expect.pixels = None;
        }
        let (run, _) = run_again(&folder.0, &manifest);
        assert_eq!(run.failures.len(), 1, "{:?}", run.failures);
        assert_eq!(run.failures[0].0, "image.dcm");
        assert!(run.failures[0].1[0].starts_with("pixels: an image fails"));
    }

    #[test]
    fn a_file_that_could_not_be_checked_is_shown_with_its_reason() {
        let folder = collection("readable-changed");
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let manifest = Manifest::parse(&folder.manifest(), true).expect("valid");
        folder.write("a.dcm", &part10("Doe^Other"));
        let (run, _) = run_again(&folder.0, &manifest);
        let text = super::readable_report(&run.details, false);
        assert!(text.contains("FAILED  a.dcm"), "{text}");
        assert!(
            text.contains("file  ") && text.contains("not the one listed"),
            "{text}"
        );
    }

    #[test]
    fn only_limits_the_run_to_the_checks_named() {
        let folder = collection("only");
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        // A validation expectation the first entry does not meet: a rule it has, left out.
        let text = folder.manifest();
        let wrong = text.replacen(
            "validate = [\"V0101\", \"V0103\"]",
            "validate = [\"V0101\"]",
            1,
        );
        assert_ne!(wrong, text, "the draft lists rules to drop");
        let manifest = Manifest::parse(&wrong, true).expect("valid");
        let only = |names: &str| {
            let checks = Checks::parse(Some(names)).expect("checks");
            run(
                &folder.0,
                &manifest,
                &cli(&["test", "--local"]),
                &options(),
                &checks,
            )
            .0
        };
        assert!(only("parse").failures.is_empty());
        assert!(only("parse,json,roundtrip").failures.is_empty());
        let failed = only("validate").failures;
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].1[0].contains("validation"), "{failed:?}");
        // A filter selects files, as in the public corpus.
        let (run, _) = run(
            &folder.0,
            &manifest,
            &cli(&["test", "--local", "c.raw"]),
            &options(),
            &Checks::parse(None).expect("all"),
        );
        assert_eq!(run.checked, 1);
    }

    #[test]
    fn a_local_manifest_has_no_sources_and_stays_in_its_folder() {
        let entry = |path: &str| {
            format!(
                "schema = 9\n[[file]]\nid = \"x\"\npath = {path}\nsha256 = \"{}\"\nclass = \"bad\"\n\
                 expect = {{ parse = {{ error = \"MissingMagic\" }} }}\n",
                "a".repeat(64)
            )
        };
        assert!(Manifest::parse(&entry("\"x\""), true).is_ok());
        for path in ["\"../x\"", "\"/x\"", "\"a/../x\"", "\"\""] {
            let err = Manifest::parse(&entry(path), true).unwrap_err();
            assert!(err.contains("path must be relative"), "{path}: {err}");
        }
        let with_source = format!(
            "{}[sources.s]\nurl = \"u\"\nterms = \"t\"\n",
            "schema = 9\n"
        );
        assert!(Manifest::parse(&with_source, true).is_err());
        // The public manifest takes no draft.
        let draft = entry("\"x\"").replace("class", "reviewed = false\nclass");
        assert!(Manifest::parse(&draft, false).is_err());
        assert!(Manifest::parse(&draft, true).is_ok());
    }

    #[test]
    fn a_scan_of_an_empty_folder_writes_nothing() {
        let folder = Folder::new("empty");
        let scanned = scan_dir(&folder.0, 1, &Checks::parse(None).expect("all")).expect("scans");
        assert_eq!(scanned, Scanned::default());
        assert!(!folder.0.join(MANIFEST).exists());
    }

    #[test]
    fn scan_keeps_an_edit_made_while_it_runs() {
        let folder = collection("race");
        let all = Checks::parse(None).expect("all");
        let scanned = super::scan_dir_with(&folder.0, 2, &all, || {
            // A review of the manifest, begun after the scan read it.
            let path = folder.0.join(MANIFEST);
            std::fs::write(&path, "schema = 9\n# edited meanwhile\n").expect("written");
        })
        .expect("scans");
        assert_eq!(scanned.added.len(), 4);
        let text = folder.manifest();
        assert!(
            text.starts_with("schema = 9\n# edited meanwhile\n"),
            "{text}"
        );
        assert!(!folder.0.join("manifest.toml.tmp").exists());
        let again = scan_dir(&folder.0, 2, &all).expect("scans");
        assert!(again.added.is_empty());
    }

    #[test]
    fn scan_against_a_manifest_that_gained_the_content_adds_it_once() {
        let folder = collection("race2");
        let all = Checks::parse(None).expect("all");
        // The entry of a.dcm, written under another path while the scan runs.
        let first = Folder::new("race2-first");
        first.write("a.dcm", &part10("Doe^A"));
        scan_dir(&first.0, 1, &all).expect("scans");
        let hand_written = first.manifest().replace("a.dcm", "elsewhere.dcm");
        let scanned = super::scan_dir_with(&folder.0, 2, &all, || {
            std::fs::write(folder.0.join(MANIFEST), &hand_written).expect("written");
        })
        .expect("scans");
        assert!(!scanned.added.contains(&"a.dcm".to_owned()), "{scanned:?}");
        assert!(
            scanned
                .duplicates
                .iter()
                .any(|(f, twin)| f == "a.dcm" && twin == "elsewhere.dcm"),
            "{scanned:?}"
        );
        Manifest::parse(&folder.manifest(), true).expect("valid");
    }

    #[test]
    fn scan_with_only_drafts_just_those_checks() {
        let folder = collection("scan-only");
        scan_dir(&folder.0, 2, &Checks::parse(Some("parse")).expect("parse")).expect("scans");
        let text = folder.manifest();
        assert!(text.contains("parse = \"ok\""));
        for key in ["roundtrip", "json", "validate = ["] {
            assert!(!text.contains(key), "{key} in {text}");
        }
        Manifest::parse(&text, true).expect("valid");
    }

    #[test]
    fn only_and_report_print_the_lines_of_the_checks_run() {
        let folder = collection("only-report");
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let manifest = Manifest::parse(&folder.manifest(), true).expect("valid");
        let reporting = TestOptions {
            report: true,
            ..options()
        };
        let checks = Checks::parse(Some("parse,validate")).expect("checks");
        let (run, _) = run(
            &folder.0,
            &manifest,
            &cli(&["test", "--local"]),
            &reporting,
            &checks,
        );
        assert!(run.failures.is_empty(), "{:?}", run.failures);
        let count = |prefix: &str| run.lines.iter().filter(|l| l.starts_with(prefix)).count();
        assert_eq!(
            (count("REPORT"), count("VALIDATE"), count("TRANSCODE")),
            (4, 4, 0)
        );

        // The same through the file function, as the public run calls it.
        let entry = &manifest.files[0];
        let mut state = crate::State::default();
        let mut lines = Vec::new();
        let path = folder.0.join(&entry.path);
        let bytes = std::fs::read(&path).expect("read");
        let problems = crate::check_entry(
            entry,
            &path,
            &bytes,
            &options(),
            &Checks::parse(Some("transcode")).expect("checks"),
            &mut state,
            None,
            &mut lines,
        );
        assert!(
            problems.is_empty() && lines.is_empty(),
            "{problems:?} {lines:?}"
        );
    }

    #[test]
    fn par_map_never_loses_a_result() {
        let items: Vec<usize> = (0..50).collect();
        let doubled: Vec<usize> = items.iter().map(|n| n * 2).collect();
        // No thread can start, or only some: the rest is done on the calling thread.
        for spawnable in [0, 1, 3, usize::MAX] {
            assert_eq!(
                super::par_map_limited(&items, 4, spawnable, |n| n * 2),
                doubled
            );
        }
    }

    #[test]
    fn par_map_keeps_the_order() {
        let items: Vec<usize> = (0..200).collect();
        assert_eq!(
            super::par_map(&items, 8, |n| n * 2),
            items.iter().map(|n| n * 2).collect::<Vec<_>>()
        );
        assert!(super::par_map(&Vec::<usize>::new(), 4, |n| *n).is_empty());
    }

    /// The collection, drafted, with a second file in `sub` like the first, and every entry but
    /// `sub/b.noextension` and `sub/d.dcm` reviewed.
    fn half_reviewed(name: &str) -> (Folder, String) {
        let folder = collection(name);
        folder.write("sub/d.dcm", &part10("Doe^D"));
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let mut text = String::new();
        let mut draft = false;
        for line in folder.manifest().lines() {
            if let Some(id) = line.strip_prefix("id = ") {
                draft = id.starts_with("\"sub/b") || id.starts_with("\"sub/d");
            }
            if line == "reviewed = false" && !draft {
                continue;
            }
            text.push_str(line);
            text.push('\n');
        }
        std::fs::write(folder.0.join(MANIFEST), &text).expect("written");
        (folder, text)
    }

    #[test]
    fn unreviewed_checks_the_drafts_alone_and_says_so() {
        let (folder, text) = half_reviewed("unreviewed");
        let manifest = Manifest::parse(&text, true).expect("valid");
        let all = checks();
        let drafts = cli(&["test", "--local", "--unreviewed"]);
        let (run, _) = run(&folder.0, &manifest, &drafts, &options(), &all);
        assert_eq!(run.checked, 2);
        assert!(
            run.drafts_only && run.failures.is_empty(),
            "{:?}",
            run.failures
        );
        let ids: Vec<&str> = run.details.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["sub/b.noextension", "sub/d.dcm"]);
        let summary = super::summary(&run, manifest.files.len());
        assert!(
            summary.contains("drafts only (--unreviewed): 2 entries not yet reviewed checked")
                && summary.contains("the other 3 of the 5 entries")
                && summary.contains("a run without --unreviewed is the verdict"),
            "{summary}"
        );
        let text = concluded(&run, None);
        assert!(
            text.contains("corpus OK: 2 draft(s) (--unreviewed: the reviewed entries were not"),
            "{text}"
        );
        // With a filter, the drafts it takes.
        let filtered = cli(&["test", "--local", "--unreviewed", "sub/d"]);
        assert_eq!(run_with(&folder.0, &manifest, &filtered).checked, 1);
        // Without the option, every entry, and the summary as before.
        let (every, _) = run_again(&folder.0, &manifest);
        assert_eq!(every.checked, 5);
        assert!(
            super::summary(&every, 5).starts_with("local collection: 5 of 5 entries checked"),
            "{}",
            super::summary(&every, 5)
        );
    }

    fn run_with(dir: &Path, manifest: &Manifest, cli: &Cli) -> super::Run {
        run(dir, manifest, cli, &options(), &checks()).0
    }

    #[test]
    fn groups_gather_the_drafts_by_folder_class_syntax_and_expect_with_their_findings() {
        let (folder, text) = half_reviewed("groups");
        let manifest = Manifest::parse(&text, true).expect("valid");
        let (run, _) = run_again(&folder.0, &manifest);
        let expects = super::groups::expects(&text).expect("expects");
        let drafts = super::groups::report(&manifest, &expects, &run.details, false, false);
        // The two drafts, alike, are one group, with the findings of both files counted.
        assert!(
            drafts.contains("=== groups: 2 entries not yet reviewed, in 1 group(s) ==="),
            "{drafts}"
        );
        assert!(
            drafts.contains("GROUP 1  2 file(s), e.g. sub/b.noextension"),
            "{drafts}"
        );
        assert!(
            drafts.contains(
                "not yet reviewed, folder sub, class good, transfer syntax ExplicitVRLittleEndian"
            ),
            "{drafts}"
        );
        assert!(
            drafts.contains("  expect = { parse = \"ok\", roundtrip = \"exact\""),
            "{drafts}"
        );
        assert!(
            drafts.contains("validate = [\"V0101\", \"V0103\"] }"),
            "{drafts}"
        );
        let findings: Vec<&str> = drafts
            .lines()
            .filter(|line| line.starts_with("         2  V0"))
            .collect();
        assert!(!findings.is_empty(), "{drafts}");
        assert!(
            findings.iter().all(|line| line.contains(" (")),
            "each with where: {findings:?}"
        );
        assert!(drafts.contains("cargo xtask corpus review"), "{drafts}");
        assert!(!drafts.contains("a.dcm") && !drafts.contains("notes.txt"));

        // Every entry checked: the reviewed ones after the drafts, each in a group of its own.
        let every = super::groups::report(&manifest, &expects, &run.details, true, false);
        assert!(
            every.contains("=== groups: 5 entries checked, in 4 group(s) ==="),
            "{every}"
        );
        let draft = every.find("GROUP 1  2 file(s)").expect("drafts first");
        let reviewed = every
            .find("  reviewed, folder (none: at the root)")
            .expect("reviewed");
        assert!(draft < reviewed, "{every}");
        assert!(
            every.contains("class bad, transfer syntax (none)"),
            "{every}"
        );
        assert!(every.contains("findings: none of severity warning or error"));

        // A failing file is counted in its group.
        folder.write("sub/d.dcm", &part10("Doe^Changed"));
        let (run, _) = run_again(&folder.0, &manifest);
        let failing = super::groups::report(&manifest, &expects, &run.details, false, false);
        assert!(
            failing.contains("GROUP 1  2 file(s), 1 failed"),
            "{failing}"
        );
    }

    #[test]
    fn groups_read_the_expect_table_as_written_whatever_its_spacing() {
        let entry = |id: &str, expect: &str| {
            format!(
                "[[file]]\nid = \"{id}\"\npath = \"{id}\"\nsha256 = \"{}\"\nclass = \"bad\"\n\
                 expect = {expect}\n",
                id.repeat(64)
            )
        };
        let text = format!(
            "schema = 9\n{}{}{}",
            entry("a", "{ parse = { error = \"MissingMagic\" } }"),
            entry("b", "{parse={error=\"MissingMagic\"}}"),
            entry("c", "{ parse = { error = \"Other\" } }"),
        );
        Manifest::parse(&text, true).expect("valid");
        let expects = super::groups::expects(&text).expect("expects");
        assert_eq!(expects["a"], expects["b"]);
        assert_ne!(expects["a"], expects["c"]);
        assert!(expects["a"].contains("MissingMagic"), "{}", expects["a"]);
        // The end of the run shows the groups, then the readable report.
        let folder = collection("groups-ending");
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let manifest = Manifest::parse(&folder.manifest(), true).expect("valid");
        let (run, _) = run_again(&folder.0, &manifest);
        let expects = super::groups::expects(&folder.manifest()).expect("expects");
        let groups = super::groups::report(&manifest, &expects, &run.details, false, false);
        let mut out = Vec::new();
        let ending = super::Ending {
            groups: Some(groups),
            readable: Some(super::Readable {
                details: &run.details,
                all: false,
            }),
        };
        super::conclude(&run, ending, false, &mut out, &mut Vec::new());
        let out = String::from_utf8(out).expect("text");
        let verdict = out.find("corpus OK").expect("verdict");
        let groups = out.find("=== groups:").expect("groups");
        let readable = out.find("=== readable report").expect("readable");
        assert!(verdict < groups && groups < readable, "{out}");
    }

    fn asked<'a>(select: &'a str, note: &'a str) -> super::review::Asked<'a> {
        super::review::Asked {
            select,
            note,
            class: None,
            force: false,
        }
    }

    #[test]
    fn review_finishes_the_drafts_a_glob_selects_and_nothing_else() {
        let (folder, before) = half_reviewed("review");
        let note = "a \"quoted\" note, a \\ backslash,\nand a second line";
        let reviewed = super::review::review_dir(
            &folder.0,
            &super::review::Asked {
                class: Some(crate::manifest::Class::Bad),
                ..asked("sub/**", note)
            },
        )
        .expect("reviews");
        assert_eq!(reviewed.finished, ["sub/b.noextension", "sub/d.dcm"]);
        assert_eq!(reviewed.reviewed_matched, 0);
        let after = folder.manifest();
        let manifest = Manifest::parse(&after, true).expect("valid");
        let old = Manifest::parse(&before, true).expect("valid");
        for (new, old) in manifest.files.iter().zip(&old.files) {
            assert_eq!((&new.path, &new.sha256), (&old.path, &old.sha256));
            if new.path.starts_with("sub/") {
                assert!(new.reviewed, "{}", new.id);
                assert_eq!(new.note.as_deref(), Some(note));
                assert_eq!(new.class, crate::manifest::Class::Bad);
            } else {
                assert_eq!(format!("{new:?}"), format!("{old:?}"));
            }
        }
        // Text edits only: the lines gone are the drafts' marks and classes, the lines new
        // their notes and classes; nothing else of the text moves.
        let gone: Vec<&str> = before.lines().filter(|l| !after.contains(*l)).collect();
        assert!(
            gone.iter()
                .all(|l| *l == "reviewed = false" || *l == "class = \"good\""),
            "{gone:?}"
        );
        assert!(!after.contains("reviewed = false"), "{after}");
        assert!(!folder.0.join("manifest.toml.tmp").exists());

        // Nothing left to finish: a clear failure, nothing written.
        let err = super::review::review_dir(&folder.0, &asked("sub/**", "again")).unwrap_err();
        assert!(
            err.contains("matches no entry not yet reviewed")
                && err.contains("it matches 2 reviewed one(s)"),
            "{err}"
        );
        let err = super::review::review_dir(&folder.0, &asked("nothing/*", "x")).unwrap_err();
        assert!(err.contains("matches no entry"), "{err}");
        assert_eq!(folder.manifest(), after);
    }

    #[test]
    fn review_refuses_a_noted_draft_unless_forced_and_leaves_reviewed_entries_alone() {
        let (folder, _) = half_reviewed("review-force");
        // One draft has a note already, and a reviewed entry matches as well.
        let text = folder
            .manifest()
            .replacen(
                "id = \"sub/d.dcm\"",
                "id = \"sub/d.dcm\"\nnote = 'first look'",
                1,
            )
            .replacen("id = \"a.dcm\"", "id = \"a.dcm\"\nnote = \"kept\"", 1);
        std::fs::write(folder.0.join(MANIFEST), &text).expect("written");
        let err = super::review::review_dir(&folder.0, &asked("**/*d*", "group note")).unwrap_err();
        assert!(
            err.contains("1 selected entry has a note already") && err.contains("sub/d.dcm"),
            "{err}"
        );
        assert_eq!(folder.manifest(), text, "nothing written");

        let forced = super::review::review_dir(
            &folder.0,
            &super::review::Asked {
                force: true,
                ..asked("**/*d*", "group note")
            },
        )
        .expect("reviews");
        // a.dcm matches by its name too, but is reviewed: untouched.
        assert_eq!(forced.finished, ["sub/d.dcm"]);
        assert_eq!(forced.reviewed_matched, 1);
        let after = folder.manifest();
        let manifest = Manifest::parse(&after, true).expect("valid");
        let by_id = |id: &str| manifest.files.iter().find(|e| e.id == id).expect("listed");
        assert_eq!(by_id("sub/d.dcm").note.as_deref(), Some("group note"));
        assert!(by_id("sub/d.dcm").reviewed);
        assert_eq!(by_id("a.dcm").note.as_deref(), Some("kept"));
        assert!(!by_id("sub/b.noextension").reviewed, "not selected");
        assert!(!after.contains("first look"));
    }

    #[test]
    fn review_refuses_what_would_make_an_invalid_manifest() {
        let folder = collection("review-invalid");
        scan_dir(&folder.0, 2, &Checks::parse(None).expect("all")).expect("scans");
        let text = folder.manifest();
        // A good file that does not read needs an issue: the class cannot be set alone.
        let err = super::review::review_dir(
            &folder.0,
            &super::review::Asked {
                class: Some(crate::manifest::Class::Good),
                ..asked("notes.txt", "x")
            },
        )
        .unwrap_err();
        assert!(err.contains("would make an invalid manifest"), "{err}");
        let err = super::review::review_dir(&folder.0, &asked("*", " ")).unwrap_err();
        assert!(err.contains("--note is empty"), "{err}");
        // A comment on the draft mark's line goes with the line.
        let commented = text.replacen("reviewed = false\n", "", 1).replacen(
            "expect = {",
            "reviewed = false # still to do\nexpect = {",
            1,
        );
        std::fs::write(folder.0.join(MANIFEST), &commented).expect("written");
        super::review::review_dir(&folder.0, &asked("a.dcm", "x")).expect("a comment is fine");
        assert_eq!(
            folder.manifest(),
            text.replacen("reviewed = false\n", "", 1).replacen(
                "expect = {",
                "note = \"x\"\nexpect = {",
                1,
            )
        );
    }

    #[test]
    fn review_leaves_a_draft_mark_inside_an_inline_table_to_a_person() {
        let folder = Folder::new("review-inline");
        let hash = "a".repeat(64);
        let text = format!(
            "schema = 9\nfile = [\n  {{ id = \"x\", path = \"x\", sha256 = \"{hash}\", class = \"bad\", \
             reviewed = false, expect = {{ parse = {{ error = \"MissingMagic\" }} }} }},\n]\n"
        );
        Manifest::parse(&text, true).expect("valid");
        std::fs::write(folder.0.join(MANIFEST), &text).expect("written");
        let err = super::review::review_dir(&folder.0, &asked("x", "a note")).unwrap_err();
        assert!(
            err.contains("x: its `reviewed = false` is not a line of its own"),
            "{err}"
        );
        assert_eq!(folder.manifest(), text, "nothing written");
    }

    #[test]
    fn review_keeps_the_line_endings_of_a_crlf_manifest() {
        let (folder, lf) = half_reviewed("review-crlf");
        // One draft with a note already, one without: both edits, on CRLF lines.
        let lf = lf.replacen(
            "id = \"sub/d.dcm\"",
            "id = \"sub/d.dcm\"\nnote = \"old\"",
            1,
        );
        let crlf = lf.replace('\n', "\r\n");
        std::fs::write(folder.0.join(MANIFEST), &crlf).expect("written");
        let reviewed = super::review::review_dir(
            &folder.0,
            &super::review::Asked {
                class: Some(crate::manifest::Class::Bad),
                force: true,
                ..asked("sub/*", "group note")
            },
        )
        .expect("reviews");
        assert_eq!(reviewed.finished, ["sub/b.noextension", "sub/d.dcm"]);
        let after = folder.manifest();
        assert!(!after.contains("reviewed = false"), "{after}");
        assert_eq!(
            after.matches('\n').count(),
            after.matches("\r\n").count(),
            "every line ends in CRLF: {after:?}"
        );
        // Two draft marks gone, one replaced by the note: one line fewer.
        assert_eq!(after.lines().count(), crlf.lines().count() - 1);
        let before = Manifest::parse(&crlf, true).expect("valid");
        let manifest = Manifest::parse(&after, true).expect("valid");
        for (new, old) in manifest.files.iter().zip(&before.files) {
            if new.path.starts_with("sub/") {
                assert!(new.reviewed && new.class == crate::manifest::Class::Bad);
                assert_eq!(new.note.as_deref(), Some("group note"));
                assert_eq!(
                    format!("{:?}", (&new.path, &new.sha256, &new.expect)),
                    format!("{:?}", (&old.path, &old.sha256, &old.expect))
                );
            } else {
                assert_eq!(format!("{new:?}"), format!("{old:?}"));
            }
        }
    }

    #[test]
    fn review_takes_only_its_own_options() {
        let parsed = cli(&[
            "review", "--dir", "x", "--select", "a/**", "--note", "n", "--class", "bad", "--force",
        ]);
        assert_eq!(parsed.select.as_deref(), Some("a/**"));
        assert_eq!(parsed.note.as_deref(), Some("n"));
        assert_eq!(parsed.class, Some(crate::manifest::Class::Bad));
        assert!(parsed.flag("--force") && crate::local_misuse(&parsed).is_none());
        for (args, expected) in [
            (
                &["review", "--dir", "x", "--note", "n"][..],
                "needs --select",
            ),
            (
                &[
                    "review", "--dir", "x", "--select", "a", "--note", "n", "--report",
                ],
                "review takes no --report",
            ),
            (
                &["review", "--dir", "x", "--select", "a", "--note", "n", "a"],
                "not a filter",
            ),
            (
                &["test", "--dir", "x", "--note", "n"],
                "test takes no --note",
            ),
            (&["scan", "--dir", "x", "--force"], "scan takes no --force"),
        ] {
            let problem = crate::local_misuse(&cli(args)).unwrap_or_default();
            assert!(problem.contains(expected), "{args:?}: {problem}");
        }
        for option in [&["--select", "a"][..], &["--note", "n"], &["--force"]] {
            let args: Vec<&str> = ["test"].iter().chain(option).copied().collect();
            let problem = crate::public_misuse(&cli(&args)).unwrap_or_default();
            assert!(problem.contains("is for a local collection"), "{args:?}");
        }
        let args: Vec<String> = ["review", "--class", "ugly"]
            .iter()
            .map(|a| (*a).to_owned())
            .collect();
        assert!(Cli::parse(&args).is_err());
    }

    #[test]
    fn options_of_a_local_command_are_checked() {
        for (args, expected) in [
            (
                &["scan", "--dir", "x", "--groups"][..],
                "scan takes no --groups",
            ),
            (
                &["scan", "--dir", "x", "--unreviewed"],
                "scan takes no --unreviewed",
            ),
            (
                &["test", "--dir", "x", "--interop"],
                "test takes no --interop",
            ),
            (
                &["test", "--dir", "x", "--groups", "--groups-all"],
                "give one",
            ),
        ] {
            let problem = crate::local_misuse(&cli(args)).unwrap_or_default();
            assert!(problem.contains(expected), "{args:?}: {problem}");
        }
        assert!(
            crate::local_misuse(&cli(&["test", "--dir", "x", "--unreviewed", "--groups"]))
                .is_none()
        );
        // The public corpus takes none of a local run's own options.
        for option in ["--readable", "--unreviewed", "--groups", "--groups-all"] {
            let problem = crate::public_misuse(&cli(&["test", option])).unwrap_or_default();
            assert!(
                problem == format!("{option} is for a local collection (--dir PATH or --local)"),
                "{option}: {problem}"
            );
        }
        assert!(crate::public_misuse(&cli(&["test", "--parity", "--report", "x"])).is_none());
    }
}
