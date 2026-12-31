//! Repository automation (`cargo xtask`).
//!
//! Commands:
//! - `codegen [--check]` — generate `dcmkit::dictionary` tables (the context groups of PS3.16,
//!   the Value Types of PS3.3 and the pixel data tables of PS3.5 §8.2 among them), `dcmkit::iod`'s IOD tables and `dcmkit::deid`'s
//!   de-identification tables from the vendored standard under `standard/`, and
//!   `dcmkit::object`'s character-set tables from the vendored Unicode mapping files. With
//!   `--check`, fails if the checked-in output is not what would be generated.
//! - `standard fetch <edition>` — vendor the parts of one edition of the standard under
//!   `standard/`, with their `SHA256SUMS` and the table of `standard/README.md` (`standard/`,
//!   ADR 0004).
//! - `standard diff <old-dir> <new-dir>` — print a Markdown summary of what changed between two
//!   vendored editions in the tables `codegen` reads, its likely behavior changes first.
//! - `trace [--check]` — build the requirement→test traceability matrix from `spec/requirements`
//!   and the `REQ-…` references in `crates/`, `tools/` and `corpus/harness/src`, and the user
//!   guide's doc tests in `docs/book`. In a Rust file every `REQ-…` id counts; in a chapter of the
//!   guide only those of a `// Covers: REQ-…` line, hidden or not, in a code block that a doc test
//!   compiles, and only if `docs/book/lib.rs` includes the chapter. With `--check`,
//!   exits non-zero if an `accepted`/`implemented` requirement has no covering reference, or a
//!   reference is undefined.
//! - `lint-tags` — fail on `Tag::new(0x…, 0x…)` literals in the code above `dcmkit::dictionary`
//!   for tags that have a generated `dcmkit::dictionary::tags` constant.
//! - `lint-uids` — likewise for `"1.2.840.10008.…"` string literals of UIDs that have a generated
//!   `dcmkit::dictionary::uids` constant.
//! - `lint-layers` — fail on a path from one layer of the library to another that the layering of
//!   `CLAUDE.md` does not put below it (`lint/layers.rs`, ADR 0009).
//! - `lint-citations` — fail on a `PS3.x` citation of a section, table or annex that the vendored
//!   edition does not have, or of another edition (`lint/citations.rs`, ADR 0004).
//! - `corpus <fetch | test | scan …>` — the conformance corpus harness (`corpus/README.md`). It lives in
//!   its own crate, `corpus-harness`, because it links the library, which `codegen`
//!   must be able to regenerate even when it does not compile; this only runs it, in the
//!   `harness` profile (`dev` with our crates optimized, its debug checks kept on), and for
//!   `test` builds the `dcmkit` binary first, which the harness runs (`dcmkit dump --raw`);
//!   `--dir`/`--local` run it on a local collection of files (`corpus/README.md`). `corpus net`
//!   builds it too, and runs `dcmkit echo`, `dcmkit listen` and `dcmkit probe` against DCMTK and
//!   pynetdicom, C-ECHO in both directions, the probe against their SCPs, skipping a peer that
//!   is not installed unless `--require-peers` is given (`corpus/README.md`, "Network interoperability").
//! - `fuzz-seeds` — regenerate the fuzzers' seed inputs (`fuzz/README.md`): those of the reader in
//!   `fuzz/seeds/` with the example `fuzz_seeds` of `dcmkit`, those of the network protocol in
//!   `fuzz/seeds-net/` with its example `net_fuzz_seeds`, JPEG codestreams in
//!   `fuzz/seeds-jpeg/` with its example `jpeg_fuzz_seeds`, and those of the targets of the codecs in
//!   `fuzz/seeds-codec/`, `fuzz/seeds-transcode/` and `fuzz/seeds-encapsulate/` with its example
//!   `codec_fuzz_seeds`: examples, for the same reason.
//! - `dist <target>` — build the `dcmkit` command for one target and pack it with the notices of
//!   everything linked into it, as a release carries it (`dist.rs`), into `target/dist/`.
//! - `lint-todo` — fail on a deferred-work marker that references no issue (`lint/todo.rs`).
//! - `check` — the local gate: every check of a pull request's CI, in one command (`check.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod charsets;
mod check;
mod cid;
mod codegen;
mod deid;
mod dist;
mod gb18030;
mod git;
mod iod;
mod lint;
mod multibyte;
#[cfg(test)]
mod packages;
mod pixel_data;
mod query_keys;
mod record_type;
mod standard;
mod value_type;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let check = args.iter().any(|a| a == "--check");
    match args.first().map(String::as_str) {
        Some("check") => check::run(&repo_root()),
        Some("trace") => run_trace(check),
        Some("codegen") => codegen::run(&repo_root(), check),
        Some("standard") => standard::run(&repo_root(), &args[1..]),
        Some("lint-tags") => lint::tags::run(&repo_root()),
        Some("lint-uids") => lint::uids::run(&repo_root()),
        Some("lint-layers") => lint::layers::run(&repo_root()),
        Some("lint-citations") => lint::citations::run(&repo_root()),
        Some("lint-todo") => lint::todo::run(&repo_root()),
        Some("corpus") => run_corpus(&args[1..]),
        Some("fuzz-seeds") => run_fuzz_seeds(),
        Some("dist") => dist::run(&repo_root(), &args[1..]),
        _ => {
            eprintln!(
                "usage: cargo xtask \
                 <check|trace|codegen|standard|lint-tags|lint-uids|lint-layers|\
                 lint-citations|lint-todo|corpus|fuzz-seeds|dist> \
                 [--check]"
            );
            ExitCode::FAILURE
        }
    }
}

/// The Cargo profile the corpus harness and the `dcmkit` binary it runs are built in: `dev` with
/// our own crates optimized and the debug checks kept on (the workspace `Cargo.toml`, #496). It
/// builds into `target/harness/`.
const HARNESS_PROFILE: &str = "harness";

/// Runs the corpus harness with `args`, in [`HARNESS_PROFILE`], passing its exit status through.
/// For `test` and `net`, builds the `dcmkit` binary first, in the same profile, so that it is
/// beside the harness's executable, where the harness runs it (`dcmkit dump --raw`, and
/// `dcmkit echo` and `dcmkit listen` against other toolkits; corpus/README.md).
fn run_corpus(args: &[String]) -> ExitCode {
    if args
        .first()
        .is_some_and(|command| command == "test" || command == "net")
    {
        let built = run_cargo(
            &[
                "build",
                "--quiet",
                "--profile",
                HARNESS_PROFILE,
                "--package",
                "dcmkit-cli",
                "--bin",
                "dcmkit",
            ],
            "the dcmkit build",
        );
        if built != ExitCode::SUCCESS {
            return built;
        }
    }
    let mut command = vec![
        "run",
        "--quiet",
        "--profile",
        HARNESS_PROFILE,
        "--package",
        "corpus-harness",
        "--",
    ];
    command.extend(args.iter().map(String::as_str));
    run_cargo(&command, "the corpus harness")
}

/// Regenerates `fuzz/seeds/` with the example `fuzz_seeds` of `dcmkit`, `fuzz/seeds-net/` with its
/// example `net_fuzz_seeds`, `fuzz/seeds-jpeg/` with its example `jpeg_fuzz_seeds`, and those of the
/// targets of the codecs with its example `codec_fuzz_seeds`.
fn run_fuzz_seeds() -> ExitCode {
    let fuzz = repo_root().join("fuzz");
    for (example, dir) in [
        ("fuzz_seeds", "seeds"),
        ("net_fuzz_seeds", "seeds-net"),
        ("jpeg_fuzz_seeds", "seeds-jpeg"),
        // Directories of its own in there, one for each target.
        ("codec_fuzz_seeds", ""),
    ] {
        let dir = fuzz.join(dir);
        let dir = dir.to_string_lossy();
        let status = run_cargo(
            &[
                "run",
                "--quiet",
                "--package",
                "dcmkit",
                // The seeds of the codecs behind a feature are made only with it.
                "--features",
                "jpeg2000",
                "--example",
                example,
                "--",
                &dir,
            ],
            "the fuzz seed generator",
        );
        if status != ExitCode::SUCCESS {
            return status;
        }
    }
    ExitCode::SUCCESS
}

/// Runs `cargo` with `args` from the repository root, passing its exit status through.
fn run_cargo(args: &[&str], what: &str) -> ExitCode {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = std::process::Command::new(cargo)
        .args(args)
        .current_dir(repo_root())
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("cannot run {what}: {e}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, Clone)]
struct Requirement {
    id: String,
    title: String,
    status: String,
}

fn run_trace(check: bool) -> ExitCode {
    let root = repo_root();
    let requirements = load_requirements(&root.join("spec").join("requirements"));
    let references = collect_references(&trace_roots(&root), &book_dir(&root));

    let defined: BTreeSet<&str> = requirements.iter().map(|r| r.id.as_str()).collect();
    let mut problems: Vec<String> = Vec::new();

    for req in &requirements {
        let count = references.get(&req.id).map_or(0, Vec::len);
        let must_cover = matches!(req.status.as_str(), "accepted" | "implemented");
        if must_cover && count == 0 {
            problems.push(format!(
                "uncovered: {} ({}) has no covering test reference",
                req.id, req.status
            ));
        }
    }
    for id in references.keys() {
        if !defined.contains(id.as_str()) {
            problems.push(format!(
                "dangling: {id} is referenced but not defined in spec/"
            ));
        }
    }

    print_matrix(&requirements, &references);

    if problems.is_empty() {
        println!("\ntraceability OK: {} requirement(s)", requirements.len());
        ExitCode::SUCCESS
    } else {
        eprintln!("\ntraceability problems ({}):", problems.len());
        for p in &problems {
            eprintln!("  - {p}");
        }
        if check {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }
}

/// The directories `trace` scans for `// Covers: REQ-…` lines: the library, the tools, the
/// corpus harness, whose checks cover requirements too, and the user guide, whose chapters are
/// doc tests.
fn trace_roots(root: &Path) -> Vec<PathBuf> {
    vec![
        root.join("crates"),
        root.join("tools"),
        root.join("corpus").join("harness").join("src"),
        book_dir(root),
    ]
}

/// The user guide's crate, `docs/book`.
fn book_dir(root: &Path) -> PathBuf {
    root.join("docs").join("book")
}

fn print_matrix(requirements: &[Requirement], references: &BTreeMap<String, Vec<PathBuf>>) {
    println!("{:<16} {:<12} {:>4}  TITLE", "REQ-ID", "STATUS", "REFS");
    for req in requirements {
        let count = references.get(&req.id).map_or(0, Vec::len);
        println!(
            "{:<16} {:<12} {count:>4}  {}",
            req.id, req.status, req.title
        );
    }
}

fn repo_root() -> PathBuf {
    // xtask lives at <root>/xtask; the workspace root is its parent.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask is nested under the workspace root")
        .to_path_buf()
}

fn load_requirements(dir: &Path) -> Vec<Requirement> {
    let mut files: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "md"))
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();

    let mut out = Vec::new();
    for file in files {
        if let Ok(text) = fs::read_to_string(&file) {
            parse_requirements(&text, &mut out);
        }
    }
    out
}

/// Parses requirement blocks of the form:
/// `## REQ-AREA-NNNN — Title` followed by `- status: <s>` bullet lines.
fn parse_requirements(text: &str, out: &mut Vec<Requirement>) {
    let mut current: Option<Requirement> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("## ") {
            if let Some(req) = current.take() {
                out.push(req);
            }
            let id = rest.split_whitespace().next().unwrap_or_default();
            if id.starts_with("REQ-") {
                let title = rest[id.len()..].trim_start_matches([' ', '—', '-']).trim();
                current = Some(Requirement {
                    id: id.to_string(),
                    title: title.to_string(),
                    status: String::new(),
                });
            }
        } else if let Some(req) = current.as_mut()
            && let Some(value) = trimmed.strip_prefix("- status:")
        {
            req.status = value.trim().to_string();
        }
    }
    if let Some(req) = current.take() {
        out.push(req);
    }
}

/// The files referencing each requirement id: the Rust files under `roots`, and the chapters of
/// the guide in `book`.
fn collect_references(roots: &[PathBuf], book: &Path) -> BTreeMap<String, Vec<PathBuf>> {
    let mut map: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let mut files = Vec::new();
    for root in roots {
        collect_rs_files(root, &mut files);
    }
    for file in files {
        if let Ok(text) = fs::read_to_string(&file) {
            for id in find_req_ids(&text) {
                map.entry(id).or_default().push(file.clone());
            }
        }
    }
    for chapter in book_chapters(book) {
        if let Ok(text) = fs::read_to_string(&chapter) {
            for id in covered_ids(&text) {
                map.entry(id).or_default().push(chapter.clone());
            }
        }
    }
    map
}

/// The chapters that are doc tests: those `lib.rs` in `book` includes, by a line
/// `#[doc = include_str!("…")]`. Another Markdown file is compiled by nothing.
fn book_chapters(book: &Path) -> Vec<PathBuf> {
    let Ok(lib) = fs::read_to_string(book.join("lib.rs")) else {
        return Vec::new();
    };
    lib.lines()
        .filter_map(|line| line.trim().strip_prefix("#[doc = include_str!(\""))
        .filter_map(|rest| rest.split('"').next())
        .map(|path| book.join(path))
        .collect()
}

/// The Rust files under `dir`, build output excluded: Cargo's `target` directories and the rendered
/// guide, `docs/book/book`.
fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") || path.ends_with("docs/book/book") {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// The ids a chapter covers: those listed right after `// Covers:`, separated by commas, on
/// a line of a code block that a doc test compiles ([`lint::markdown::compiled_lines`], which
/// returns a hidden `# ` line without its marker). Prose, headings and other blocks mention requirements without
/// covering them.
fn covered_ids(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for (_, line) in lint::markdown::compiled_lines(text) {
        let Some(list) = line.trim().strip_prefix("// Covers:") else {
            continue;
        };
        for item in list.split(',').map(str::trim) {
            let Some(id) = find_req_ids(item)
                .into_iter()
                .next()
                .filter(|id| item.starts_with(id.as_str()))
            else {
                break;
            };
            let more = id.len() == item.len();
            ids.push(id);
            if !more {
                break;
            }
        }
    }
    ids
}

/// Finds tokens shaped like `REQ-<UPPERCASE>-<digits>` in `text`.
fn find_req_ids(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut ids = Vec::new();
    let mut search_from = 0;
    while let Some(offset) = text[search_from..].find("REQ-") {
        let start = search_from + offset;
        let mut i = start + 4;
        let area_start = i;
        while i < bytes.len() && bytes[i].is_ascii_uppercase() {
            i += 1;
        }
        if i > area_start && i < bytes.len() && bytes[i] == b'-' {
            i += 1;
            let num_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i > num_start {
                ids.push(text[start..i].to_string());
            }
        }
        search_from = start + 4;
    }
    ids
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        HARNESS_PROFILE, book_chapters, book_dir, collect_references, covered_ids, find_req_ids,
        parse_requirements, repo_root, trace_roots,
    };

    /// The harness profile optimizes our crates and keeps the checks of a debug build.
    #[test]
    fn the_harness_profile_is_optimized_with_the_debug_checks() {
        let manifest = std::fs::read_to_string(repo_root().join("Cargo.toml")).unwrap();
        let header = format!("[profile.{HARNESS_PROFILE}]");
        let start = manifest
            .find(&header)
            .expect("the harness profile is defined");
        let body = &manifest[start + header.len()..];
        let section: Vec<&str> = body
            .lines()
            .map(str::trim)
            .take_while(|line| !line.starts_with('['))
            .collect();
        for setting in [
            "inherits = \"dev\"",
            "opt-level = 2",
            "debug-assertions = true",
            "overflow-checks = true",
        ] {
            assert!(section.contains(&setting), "{header} lacks `{setting}`");
        }
        // A profile builds into `target/<name>/`, and `target/corpus/` is the corpus cache.
        assert_ne!(HARNESS_PROFILE, "corpus");
    }

    #[test]
    fn trace_scans_the_corpus_harness() {
        let root = repo_root();
        let roots = trace_roots(&root);
        assert!(roots.contains(&root.join("corpus").join("harness").join("src")));
        assert!(roots.iter().all(|r| r.is_dir()));
    }

    #[test]
    fn trace_counts_the_covers_lines_of_book_chapters() {
        let root = std::env::temp_dir().join(format!("xtask-trace-book-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let book = book_dir(&root);
        let chapter = "# REQ-DOC-0001 — Heading\n\
                       \n\
                       Prose about REQ-DOC-0002.\n\
                       // Covers: REQ-DOC-0003\n\
                       \n\
                       ```text\n\
                       // Covers: REQ-DOC-0004\n\
                       ```\n\
                       ```ignore\n\
                       // Covers: REQ-DOC-0007\n\
                       ```\n\
                       ```text,no_run\n\
                       // Covers: REQ-DOC-0008\n\
                       ```\n\
                       ```rust\n\
                       # // Covers: REQ-SVC-0001\n\
                       // Covers: REQ-SVC-0002, REQ-SVC-0003\n\
                       // REQ-DOC-0005 is mentioned\n\
                       ```\n";
        let unread = "```rust\n// Covers: REQ-DOC-0006\n```\n";
        let lib = "#[doc = include_str!(\"src/chapter.md\")]\npub mod chapter {}\n\
                   // #[doc = include_str!(\"src/left-out.md\")]\n";
        for (path, text) in [
            (book.join("lib.rs"), lib),
            (book.join("src").join("chapter.md"), chapter),
            // Not included by lib.rs, the build output, and Markdown outside the guide.
            (book.join("src").join("left-out.md"), unread),
            (book.join("book").join("copy.md"), unread),
            (root.join("crates").join("a").join("README.md"), unread),
        ] {
            fs::create_dir_all(path.parent().expect("a file in a directory")).expect("a directory");
            fs::write(path, text).expect("a file");
        }
        let references = collect_references(&trace_roots(&root), &book);
        assert_eq!(
            references.keys().collect::<Vec<_>>(),
            ["REQ-SVC-0001", "REQ-SVC-0002", "REQ-SVC-0003"]
        );
        fs::remove_dir_all(&root).expect("removed");
    }

    #[test]
    fn trace_reads_the_chapters_the_guide_includes() {
        let book = book_dir(&repo_root());
        let chapters = book_chapters(&book);
        assert!(chapters.contains(&book.join("src/networking.md")));
        assert!(chapters.iter().all(|chapter| chapter.is_file()));
    }

    #[test]
    fn a_chapter_covers_only_the_ids_listed_after_covers() {
        let covers = |line: &str| covered_ids(&format!("```rust\n{line}\n```\n"));
        assert_eq!(
            covers("// Covers: REQ-A-1, REQ-B-2"),
            ["REQ-A-1", "REQ-B-2"]
        );
        assert_eq!(
            covers("// Covers: REQ-A-1 (not REQ-B-2), REQ-C-3"),
            ["REQ-A-1"]
        );
        assert!(covers("// Covers: none, unlike REQ-A-1").is_empty());
        assert!(covers("// See REQ-A-1; Covers: REQ-B-2").is_empty());
    }

    #[test]
    fn parses_id_title_and_status() {
        let text = "## REQ-ENC-0001 — Explicit VR LE\n- status: accepted\n- reference: PS3.5\n";
        let mut out = Vec::new();
        parse_requirements(text, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "REQ-ENC-0001");
        assert_eq!(out[0].title, "Explicit VR LE");
        assert_eq!(out[0].status, "accepted");
    }

    #[test]
    fn finds_references_but_not_partial_tokens() {
        let ids = find_req_ids("see REQ-PARSE-0002 and REQ- and REQ-XX (no digits)");
        assert_eq!(ids, vec!["REQ-PARSE-0002".to_string()]);
    }
}
