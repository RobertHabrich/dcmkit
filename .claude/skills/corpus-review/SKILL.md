---
name: corpus-review
description: Add to or update the manifest of a local collection of real-world DICOM files (corpus/README.md, "A local collection"): scan for new files, then review each draft entry against the DICOM standard instead of trusting what the library does today. Use when the owner asks to add files to, review, or refresh the local collection's manifest.
argument-hint: [folder; default $DCMKIT_LOCAL_CORPUS]
---

Review the local collection's manifest in $ARGUMENTS (else `$DCMKIT_LOCAL_CORPUS`). The folder and
its manifest live outside the repository and never enter it.

## Data handling (public repository)
- Values, names, paths, UIDs and notes from the collection go only into that folder's
  `manifest.toml`. Never into the repo, a commit, an issue, a PR, or a memory file.
- A fault is described structurally ("undefined-length SQ inside an OB item"). Filing it as an
  issue is outward-facing: show the owner the text first and file only on their yes. The fix
  comes with a small synthetic fixture that reproduces it.

## Steps
1. **Scan.** `cargo xtask corpus scan --dir <folder>` appends drafts (`reviewed = false`) for
   files the manifest does not list. It never rewrites an existing entry. Note the files it
   reports as "not drafted" (transfer syntax the harness cannot name): they need a hand-written
   entry.
2. **Run.** `cargo xtask corpus test --dir <folder>` for the verdict, and `--report` beside it for
   what each check saw per file. `--report` alone does not hold the checks to the expectations
   (README, "A local collection"), so its "corpus OK" hides failures, a draft's included (a
   de-identification refusal, say): the run without it is the
   one that says what fails. Failures of reviewed entries are changes since the last review (the
   library or the file changed): treat them as entries to review again, not as noise. Failures
   of drafts are part of their review.
3. **Review each entry** with `reviewed = false` (and each one that now fails). A draft records
   what the library does today, which may be the bug. For every `expect.*` the draft carries:
   - Read what the file actually contains (`dcmdump`-style output from the library's own tools,
     `--only` to narrow the checks) and find the rule in the vendored standard under
     `standard/` (PS3.5 encoding, PS3.6 dictionary, PS3.10 file format, PS3.3 IODs).
   - Decide whether the file conforms. Conformant and read exactly: `class = "good"`. A genuine
     deviation of the file: `class = "bad"`, with a `note` that cites the PS3.x section. A
     deviation by the library (rejects or mangles a conformant file, or accepts a non-conformant
     one without a finding): the library is at fault. Record the expectation the standard asks
     for, not the one the library meets, with `issue = N` once an issue exists.
   - Write the `note`: why the file is here, or what is wrong with it, with the PS3.x citation.
     Never leave the draft's "draft: …" reasons in place: each `skip`/`lossy` says why, per the
     README's field table.
   - Set no `issue = N` that does not exist. Collect the library faults, show the owner the
     structural descriptions, and file them on a yes.
4. **Finish an entry** by deleting its `reviewed = false`. Edit only the entries under review; keep
   `path` and `sha256` as scan wrote them.
5. **Re-run** `cargo xtask corpus test --dir <folder>`: the reviewed entries pass, nothing is
   left unreviewed unless on purpose.
6. **Report** counts only: entries reviewed, class split, faults found (structural one-liners),
   issues filed. No file values.

Rules that need the owner: a conformance judgment you cannot settle from the standard's text
(ask, with the cited sections), and filing any issue.
