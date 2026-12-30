# CLAUDE.md — Modern DICOM Library

Concise working agreement for Claude Code on this project. Keep this file lean; put role- and
task-specific detail in linked playbooks under `docs/process/` (added over time).

## What this is
A greenfield, correctness-first DICOM library in Rust, with verification and utility tools.
Pillars: **1) correctness** (tests + static analysis), **2) performance**, **3) ergonomics**
(simple defaults, trait-based extension). Full rationale and stack: see the planning doc.

## Ground rules
- **Language:** Rust, edition 2024, pinned toolchain (`rust-toolchain.toml`). No nightly-only features.
  The one exception is `cfg_attr(docsrs, feature(doc_cfg))`, which only docs.rs sees.
- **Clean-room:** implement from the DICOM standard (PS3.x). Do **not** copy code from DCMTK or
  `dicom-rs`; they are reference/interop peers only. Cite the PS3.x part/section in code and specs.
- **Licenses:** dependencies must be permissive (MIT/Apache/BSD/ISC/Zlib). `cargo deny check` gates this.
- **Public API is documented:** `missing_docs` is a warning that CI denies. Every public item gets a doc comment.
- **Unsafe is exceptional:** justify each `unsafe` block with a `// SAFETY:` comment; it must pass Miri.
- **Public repository:** never name or link the owner's private projects or repositories here (code,
  docs, commits, issues, PRs); describe a need by its use case instead.

## Definition of Done (per change)
1. `cargo fmt --check` clean.
2. `cargo clippy --all-targets -- -D warnings` clean.
3. Tests pass (`cargo test` / `cargo nextest run`); new behavior has tests (prefer `proptest` for
   round-trip/invariant properties).
4. New/changed public API is documented.
5. `cargo deny check` passes for any new dependency.
6. If the change implements a requirement, its `spec/` entry and traceability link are updated.
7. A change that users of the library or the `dcmkit` tool would notice (API, behavior, output) has
   an entry under "Unreleased" in `CHANGELOG.md`, a break under "Breaking".

`cargo xtask check` runs 1–3 and 5 with the rest of a PR's CI checks, in one command.

## Conventions
- Errors: typed error enums (`thiserror`), never `unwrap()`/`panic!` on parser input (untrusted).
- Parsing: prefer zero-copy (borrow from the input buffer) where it doesn't hurt clarity.
- Naming: the data-set concept is one word in code (`Dataset`, `dataset`, `read_dataset`), as in
  DCMTK/pydicom; prose keeps the standard's spelling "data set" (PS3.5 §7).
- Tags: standard tags are `dcmkit::dictionary::tags::KEYWORD`, never a local constant or a
  `Tag::new(0x…, 0x…)` literal (`cargo xtask lint-tags` gates this). `Tag::new` is for tags the
  dictionary does not name: private tags, deliberately unknown tags, arbitrary group lengths.
- UIDs: standard UIDs are `dcmkit::dictionary::uids::KEYWORD`, never a `"1.2.840.10008.…"` string
  literal (`cargo xtask lint-uids` gates this). Literals are for UIDs the registry does not name:
  instance UIDs, private/made-up UIDs in tests.
- Growth: a public enum, or a struct whose fields are all public, is `#[non_exhaustive]` unless the
  standard or logic closes it; then it says why, in an `#[expect(clippy::exhaustive_…, reason = "…")]`
  (clippy gates this in `dcmkit`). A struct that users build and that is `#[non_exhaustive]` has a
  constructor, and a `with_*` or a public field for the rest.
- Citations: cite the standard as `PS3.x §…`, `PS3.x Table …` or `PS3.x Annex …`; each must
  resolve in the vendored edition (`cargo xtask lint-citations` gates this, ADR 0004). Citations
  of parts not vendored are not checked.
- Keep the modules of `dcmkit` focused; respect their layering (each uses only those before it):
  core → dictionary → encoding → object → parser → net → services, and core → dictionary → iod
  (the PS3.3/PS3.4 tables) beside them; parser and iod → codecs (pixel data, ADR 0008) → services;
  object and iod → validate (the validator) and → query (the Query/Retrieve models and matcher,
  PS3.4 Annex C), and query → services; parser and iod → deid (de-identification, PS3.15) and →
  fileset (DICOMDIRs, PS3.3 Annex F). `cargo xtask lint-layers` gates this in `crates/dcmkit/src/`
  (ADR 0009).

## Deferred work — no bare TODOs
Deferred work is tracked as a **GitHub issue** (the backlog), never as a rotting `// TODO`. Where a
code site genuinely needs a pointer, use a terse `// Deferred (#NN): …` that references the issue.
CI fails on any `TODO`/`FIXME`/`XXX` lacking a `#NN` reference; `clippy::todo`/`unimplemented` (warn,
denied in CI) keep unfinished stubs out of `main`.

## Process
- **Roadmap:** [docs/roadmap.md](docs/roadmap.md) — versioned milestones 0.1 → 0.5 (MVP) → 1.0
  with exit criteria; GitHub milestones mirror it.
- **Git & merge workflow:** [docs/process/git-workflow.md](docs/process/git-workflow.md) — Claude
  implements, reviews, and commits through agents, and asks you only for important decisions; you
  get one summary per task with its PR, which Claude merges on green (rebase-and-merge).
- **Agents:** [.claude/agents/README.md](.claude/agents/README.md) — the orchestrator's protocol
  per task (`/implement <issue>`), what counts as an important decision, the summary's format.
- **Requirements & tasks:** [docs/process/requirements-and-tasks.md](docs/process/requirements-and-tasks.md)
  — `REQ-IDs` in `spec/` (the standard-anchored "what") vs. GitHub-issue tasks (one branch/PR each).

## Repo map
- `crates/dcmkit` — the library, a module per layer; `crates/dcmkit-*` — helpers of its tests.
- `tools/` — native CLIs. `spec/` — requirements + traceability.
- `docs/` — mdBook guide + conformance statement. `xtask/` — codegen and local quality gate.
