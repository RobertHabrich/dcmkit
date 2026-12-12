# ADR 0004 — Following the DICOM standard's editions

- **Status:** accepted
- **Date:** 2026-12-12
- **Issue:** #506 · **Follow-ups:** #507 (`xtask standard fetch`), #508 (`xtask standard diff`),
  #509 (`xtask lint-citations`), #510 (edition watcher)

## Context

The DICOM standard changes continuously. NEMA publishes about five editions a year (`2026a` …
`2026e`). Each one folds in the supplements and correction proposals (CPs) that reached Final
Text since the previous edition and lists them. Between editions, supplements pass through drafts
and Public Comment and can still change.

The library already pins one edition: the DocBook XML of the parts it generates from or cites is
vendored under `standard/<edition>/`, with `SHA256SUMS` checked in CI. `cargo xtask codegen`
generates the dictionary, UID, IOD, context-group and de-identification tables from it, and
`dcmkit_dictionary::EDITION` names it. [`standard/README.md`](../../standard/README.md) describes
a bump. What is missing is a policy for *when* and *how* the pinned edition moves, plus the
tooling to make that cheap and safe:

- Nothing tells us that a new edition is out.
- Fetching is manual. The parts of `2026c` were fetched on different dates, and `codegen` checks
  only `part06.xml`'s subtitle against the directory name.
- A bump's review is a diff of generated code, which shows *that* tables changed but not
  *what that means*: a new VR or a changed condition looks like any other line.
- Code, docs and `spec/` cite about 260 PS3.x sections, tables and annexes. Their numbers can move
  between editions, and nothing notices.

## Decision

1. **The unit of change is the edition bump.** The library follows published editions only.
   Draft and Public Comment supplements are not vendored, and nothing is overlaid on the vendored
   sources. Final Text that hasn't reached an edition yet waits for the next one, which is weeks
   to months away. A user who needs a new tag before then adds it at run time (private and in-band
   dictionaries, #423 and #433).
2. **One edition is vendored at a time, all from that edition.** A bump is one PR that replaces
   every vendored part with that edition's own files, checks each document's subtitle, updates
   `SHA256SUMS` and the README table, and runs `cargo xtask codegen` (#507). The files come from
   the edition's folder (`/medical/dicom/<edition>/`). NEMA fills that folder only once a newer
   edition is out, and serves the newest one under `/current/` alone. So only when the edition's
   folder answers 404 is a file taken from `/current/`, and only if its subtitle names the
   requested edition (amended in #507; `SHA256SUMS` pins the bytes either way).
3. **The review text of a bump is a summary of what changed** in the tables the library uses:
   elements, UIDs, IODs and conditions, context groups, de-identification tables (#508). The
   generated-code diff is the proof behind it.
4. **Each change is tabular or a behavior change.**
   - *Tabular* changes are new or changed table rows that the existing code already handles:
     new tags, UIDs, IODs, modules or codes, new attributes of an existing module with their
     conditions, and changed keywords or names. Codegen absorbs them and they merge with the bump.
   - *Behavior changes* need code or a decision: a new VR, a new transfer syntax, a changed VR or
     VM of an existing tag, a changed condition, a new encoding rule. Each one gets its own issue
     and, where it adds or changes a requirement, its own REQ-ID. A bump never folds one in
     silently: the bump either lands with the tables and leaves the old behavior in place, or
     waits for that issue. A behavior change that codegen absorbs in full, needing no code and
     changing no corpus expectation (a changed VM or Type the existing checks already read), lands
     with the bump instead: the bump names it in its summary and closes its issue (amended in
     #521).
5. **Retired items stay in the tables, marked retired,** because old data must still read. What
   the validator says about them is decided per rule (ADR 0002, ADR 0003, V0205).
6. **Citations are checked against the pinned edition** (`cargo xtask lint-citations`, #509). A
   bump fixes the citations it moved in the same PR.
7. **Cadence:** at least one bump per library release, and every edition when it's cheap. A
   scheduled monthly job opens the bump issue when a new edition is out (#510). It runs monthly,
   not weekly, because of the shared Actions minutes.
8. **Version numbers and release notes:** the CHANGELOG and the conformance statement name the
   edition each release was built from. Added table entries are additive (the generated enums are
   `#[non_exhaustive]`). A behavior change is called out in the CHANGELOG and follows semver as
   any other change would.
9. **Interop after a bump:** the parity jobs against DCMTK, pydicom and dciodvfy run on the bump
   PR (`ci:interop`). Their dictionaries lag behind the standard, so a difference caused only by
   that lag gets an exemption that names the edition and is removed once the peer catches up.

## Consequences

- At any commit, the library's behavior refers to exactly one edition, and that edition is
  visible in code (`EDITION`), in generated headers, and in the release notes.
- A bump is mostly mechanical (fetch, codegen, summary, citation check). The reviewer's attention
  goes to the behavior changes the summary flags.
- Users who need a feature from a supplement that's still in draft wait for an edition, or use the
  run-time dictionaries. This is deliberate: draft text changes, and the library would have to
  carry both readings.
- Four tooling issues (#507–#510) carry the work. Until they land, a bump follows
  `standard/README.md` by hand, under the same rules.

## Alternatives rejected

- **Track supplements individually, as overlays on the vendored edition.** This would give
  earlier access, but it means patching DocBook or keeping a second source of truth, and
  revisiting each overlay when its supplement changes or reaches an edition. The edition cadence
  makes the gain small.
- **Vendor several editions and pick one at run time.** Validation against an older edition is
  rarely what users want, and the tables would multiply in size. Old data is already handled by
  keeping retired items (point 5).
- **Fetch from `/current/` in CI at build time.** Builds would stop being reproducible, and a
  network failure would break CI.
- **Bump on every edition, automatically, with no review.** Behavior changes would land with no
  issue or REQ-ID, which the requirements process forbids.
