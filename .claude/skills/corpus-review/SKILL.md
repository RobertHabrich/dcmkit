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
2. **Group the drafts.** `cargo xtask corpus test --dir <folder> --unreviewed --groups` checks
   the drafts alone (fast) and ends with them grouped by top folder, class, transfer syntax and
   `expect` as written: per group a count, the failures, one example id, and the validation
   findings (warning or error) as rule plus element path, item indices folded to `[n]`, with the
   number of files having each (`--report` lists every finding, not 30). Review a group, not a
   file: the example and the findings say what its files have in common. Re-run it as you go.
   Its "corpus OK" covers the drafts only; failures of drafts are part of their review.
3. **Review each group** (and each entry that now fails). A draft records what the library does
   today, which may be the bug. For every `expect.*` the group's drafts carry:
   - Read what an example file actually contains (`dcmdump`-style output from the library's own
     tools, `--only` to narrow the checks) and find the rule in the vendored standard under
     `standard/` (PS3.5 encoding, PS3.6 dictionary, PS3.10 file format, PS3.3 IODs). Where the
     findings or failures of a group differ between its files, split it (a narrower glob) or look
     at the files apart.
   - Decide whether the files conform. Conformant and read exactly: `class = "good"`. A genuine
     deviation of the file: `class = "bad"`, with a `note` that cites the PS3.x section. A
     deviation by the library (rejects or mangles a conformant file, or accepts a non-conformant
     one without a finding): the library is at fault. Record the expectation the standard asks
     for, not the one the library meets, with `issue = N` once an issue exists.
   - A file the de-identification refuses carries a drafted `deid = { refused = "…", why =
     "draft: …" }`. Keep it where the refusal is right (a DICOMDIR is rebuilt from the
     de-identified files, PS3.15 §E.1.1; reading stops at a defect, so the rest is unseen), its
     `why` saying so; where the file could be de-identified, the refusal is a library fault:
     `issue = N`.
   - Never leave the draft's "draft: …" reasons in place: each `skip`/`lossy`, and `deid`'s `why`,
     says why, per the README's field table. Those, `issue = N` and any other `expect` change are
     edits by hand, before the group is finished.
   - Set no `issue = N` that does not exist. Collect the library faults, show the owner the
     structural descriptions, and file them on a yes.
4. **Finish a group** with `cargo xtask corpus review --dir <folder> --select '<glob>' --note
   '<why the files are here or what is wrong, with the PS3.x citation>' [--class good|bad]`. It
   writes the note (and class) and removes `reviewed = false` on every draft whose id or path the
   glob matches (`*`, `?` within a folder, `**` across folders), and nothing else; reviewed
   entries are never touched. It refuses, writing nothing, a draft that has a note already
   (`--force` replaces it) and a glob that matches no draft. Check that the count it prints is
   the group's. A single entry is finished the same way, its path as the glob.
5. **Verdict.** `cargo xtask corpus test --dir <folder>`, without `--unreviewed`: a library change
   can break an entry reviewed earlier, so only the full run says what fails. `--report` beside
   it shows what each check saw per file, but `--report` alone does not hold the checks to the
   expectations (README, "A local collection"), so its "corpus OK" hides failures, a draft's
   included (a de-identification refusal, say): the run without it is the one that says what
   fails. Failures of reviewed entries are changes since the last review (the library or the file
   changed): treat them as entries to review again, not as noise. Nothing is left unreviewed
   unless on purpose.
6. **Report** counts only: entries reviewed, groups, class split, faults found (structural
   one-liners), issues filed. No file values.

Rules that need the owner: a conformance judgment you cannot settle from the standard's text
(ask, with the cited sections), and filing any issue.
