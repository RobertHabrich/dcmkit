# Git & Pull-Request Workflow

How we work with the repository. Split of responsibility: **Claude implements, reviews, and
commits through agents; you take the important decisions and get one summary per task; Claude
handles push/PR/merge under the standing rules below.**

## Principles
- **Claude authors the commits**, through the agent workflow in
  [.claude/agents/README.md](../../.claude/agents/README.md). An implementer commits, and a
  reviewer checks the commits before they are pushed. You are asked for important decisions as
  they come up, and you get the task's summary with its PR.
- **Every change lands via a short-lived branch + GitHub Pull Request (PR).** No direct pushes to
  `main`; checks must pass before merge.
- **Linear history.** Merges use **rebase-and-merge** (GitHub), so the commits land as they are.
  **No squash**: it would discard the per-commit structure.

## Branching
- **One task = one GitHub issue = one branch = one PR.** Branch name: `<type>/<issue>-<slug>`,
  e.g. `feat/12-explicit-vr-le-parser`, `ci/2-pin-actions`.
- The implementer's worktree starts at the freshly fetched `origin/main` (or the issue's branch,
  when an ADR is committed there first). Its branch is pushed under the issue's branch name.
  Delete the branch after merge.

## 1. Implementation and review (agents)
- The implementer implements as much of the task as makes sense, **ignoring commit boundaries
  while coding**, and keeps a **commit plan**: an ordered list of logical commits.
- The **Definition of Done** (see `CLAUDE.md`) must be green before committing:
  `cargo xtask check` runs it with the rest of a PR's CI checks (`xtask/src/check.rs`), and names
  any step it had to skip. The implementer then commits per the plan, each commit building.
- The reviewer reviews the commits. Until the branch is pushed, fixes are folded into the
  commits they belong to.
- **Decision tasks** (ADRs) are worked out with you in the main session. Claude commits the ADR on
  the issue's branch once you accept it.

**Commit messages:** [Conventional Commits](https://www.conventionalcommits.org), **no trailers**
(no co-author line), authored under the owner's git identity from git config, never overridden.
Types: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `chore`, `ci`, `build`. Scope =
crate/area, e.g. `feat(parser): decode explicit-VR little-endian`.

## 2. Push / CI / merge (Claude drives, standing authorization)
- Once the review is clean and the gate green, Claude **pushes the branch and opens the PR**. Its
  body is the task's **summary** (format in the
  [agents README](../../.claude/agents/README.md#summary): `Closes #NN`, `REQ-IDs`, the agent
  review, test notes), and you get the same summary in chat.
- Claude switches on the desktop app's **Auto-fix** for every PR it opens: the app wakes Claude
  on CI failures, merge conflicts, and review comments. Claude does not poll CI.
- Claude **merges on green** through GitHub's **auto-merge**, **no further approval needed**: it
  arms it with `gh pr merge <n> --rebase --auto` when it opens the PR, and GitHub merges the PR
  (rebase-and-merge, the branch deleted) the moment every required check passes. Claude does not
  wait or poll for that.
  - **Not armed** while the summary leaves an important decision open for you, nor for a PR that
    waits for a Miri run (below), which is not a required check: Claude arms it once you answered,
    or once Miri passed.
  - **Your objection** stops it: a message that objects or asks for changes makes Claude disarm
    it first (`gh pr merge <n> --disable-auto`), and arm it again once the change is pushed and
    you agree.
  - Checks red: auto-merge waits, and Claude fixes them first (Auto-fix wakes it).
  - A session starts no new task while its own task's PR is open; at the start of your next
    message Claude checks whether it merged and finishes the after-merge steps below. Tasks run
    in parallel only as separate sessions under `/orchestrate`
    ([skill](../../.claude/skills/orchestrate/SKILL.md)), which keeps them to files that don't
    overlap.
  - **Dependabot's PRs** (action pins) merge by the same rule, after a review of the bump: each
    SHA resolves to its tag, and the release notes of a major bump are read; then Claude arms
    auto-merge on them.
- **Commits after the push** (failing checks, also when Auto-fix woke Claude, and changes you
  request) are new commits. Each round is reviewed by the reviewer agent and passes the gate before
  it is pushed, as one push, and is posted as a PR comment. Then the PR merges on green.
- If `main` advanced since the push, Claude **merges without rebasing first**: with tasks running
  in parallel, a rebase and a fresh CI run before every merge costs time for little gain. GitHub's
  rebase-and-merge replays the commits onto `main` itself. Only a **merge conflict** stops this:
  then Claude rebases the branch on `main` (`--force-with-lease`), after bringing the conflict to
  you; the resolution is reviewed, re-gated, and merges once CI is green.
  - Auto-merge does the same: the branch protection does not require a branch to be up to date
    with `main`, so GitHub merges it as it is, and stops only on a conflict.
  - The accepted trade-off: `main` can hold, for the length of a CI run, a combination of two PRs
    that no PR's run tested as a whole. Each PR's CI already tests it merged with the `main` of its
    push (`pull_request` runs on the merge ref), and CI runs again on every push to `main`, which
    tests what landed. A weekly scheduled run on `main` catches what changes without a commit (new
    advisories, moved downloads).
  - A red run that comes from `main` itself, not from the PR's change, is fixed first, on its own
    branch and PR, before anything else merges.
- **Every PR runs all of CI**, in parallel, with nothing behind a label (#214): the static checks,
  the tests with coverage and the conformance corpus with DCMTK parity and interop
  (`.github/workflows/ci.yml`), and the tests on Windows, macOS on Intel and on ARM64, and ARM64
  Linux (`cross.yml`). The macOS ARM64 leg, `test (macos-latest)`, is not a required check: its
  pool of free runners sometimes has none to give, and the job then fails without running a step
  (#405). It still runs everywhere the others do, and a real failure there is fixed as any red
  run is. `ci.yml` and `cross.yml` each check all workflow files with `actionlint`, as
  `cargo xtask check` does where it is installed: a file GitHub cannot read starts none of its jobs,
  so its required checks stay missing, and the other workflow says why (#822). A PR touching the
  fuzz targets also gets a short fuzz run (`hardening.yml`).
- **Miri** runs monthly, on demand, after `Cargo.lock` changes on `main`, and on a PR that changes
  a Rust file holding `unsafe` code or the pinned nightly (`.github/workflows/hardening.yml`). For a
  PR that changes the Miri jobs otherwise, Claude runs them on the branch (`gh workflow run
  hardening.yml --ref <branch>`). For all these PRs, merge also waits for Miri.
  The unit tests on a 32-bit target (#896, the `i686` job of the same workflow) start with the
  Miri jobs, but not after a push to `main`.
- A **new edition of the standard** is looked for monthly and on demand
  (`.github/workflows/edition.yml`), which opens the issue "Bump the standard to <edition>"
  ([ADR 0004](../decisions/0004-standard-editions.md)).
- Every push to `main` publishes the user guide and the API docs on GitHub Pages
  (`.github/workflows/pages.yml`, https://roberthabrich.github.io/dcmkit/); a PR's `check` job
  builds both the same way, so a PR that breaks them fails before it merges.
- After merge: the branch is deleted, the issue closed (`Closes #NN`), and `main` confirmed to hold
  the branch's changes: `git range-diff` of the branch's commits against the commits that landed
  shows no change (the files the branch changed can differ on `main` when another PR touched them
  meanwhile). The agent's worktree and its local branch are removed after that check, which covers
  the `git branch -D` that rebase-and-merge's new SHAs require.

## Releases
[releasing.md](releasing.md): the release PR, the workflow that publishes it
(`.github/workflows/release.yml`, which also builds the release on a PR that changes what it is
built with), the approval that only the owner gives, and what cannot be undone.

## Faults found in a local collection of real files
The owner may keep a collection of real-world files outside the repository and run the corpus
harness on it by hand (`cargo xtask corpus test --local`, `corpus/README.md`, "A local
collection"). The repository is public, so what came from those files stays out of it:

- The collection and its manifest never enter the repository, nor does anything copied from a
  file: values, names, identifiers, UIDs, paths, hashes.
- An issue, a PR, a commit message, a code comment and a test describes a fault by its structure
  ("an undefined-length sequence inside an OB item"), never with a value, a name or a path from a
  file.
- The fix comes with a small **synthetic fixture** that reproduces the fault, committed to the
  repository (a test, or a corpus-like seed). That makes it a regression test in CI without the
  original file.
- A manifest entry that links a fault (`issue = N`) lives in the local manifest only.
- Local runs are manual, never part of `cargo xtask check` or CI.

## Guardrails (Claude will not, without asking)
- Never commit to `main` directly, never merge with failing or pending checks, never force-push a
  pushed branch except for the rebase onto `main` that resolves a merge conflict (above).
- Any other history rewrite on a pushed branch, or any other destructive git operation (beyond the
  after-merge cleanup above), is confirmed first.

## Repository setup (one-time): current state of `RobertHabrich/dcmkit`, public
- Renamed from `RobertHabrich/dicom` on 2026-12-05 (#206). GitHub redirects the old URLs, so old
  links and git remotes keep working.
- Created initialized with a README so `main` has a base; our work lands as PRs on top. No DCO /
  sign-off.
- **Merge style:** **rebase-only** (squash and merge-commit disabled) with
  **delete-branch-on-merge**. Auto-merge is allowed, and Claude arms it on its PRs (section 2).
- **Branch protection on `main`:** changes land through a PR; the checks of
  `.github/workflows/ci.yml` and `cross.yml` are required, all but `test (macos-latest)` (#405);
  linear history, no force pushes or deletions, administrators included.
- **Security:** secret scanning with push protection, Dependabot alerts, and private
  vulnerability reporting are on.
- **Actions:** a public repository runs GitHub's standard runners free of charge, Windows, macOS
  and ARM64 Linux included, so CI is not rationed (#214).
- **Pages:** served from GitHub Actions (Settings > Pages > Source: "GitHub Actions"), deployed
  by `.github/workflows/pages.yml` into the `github-pages` environment; no branch holds the site
  (#216).
- **Releases:** the environment `release`, trusted publishing on crates.io, and immutable releases,
  as [releasing.md](releasing.md#setup-one-time) lists them (#218).
