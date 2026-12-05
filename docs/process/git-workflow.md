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
- Claude **merges on green** with `gh pr merge <n> --rebase --delete-branch`, **no further
  approval needed**: at the start of your next message Claude checks the open PR and merges it if
  all checks passed, unless that message objects or asks for changes. GitHub's own auto-merge is
  not used (see Repository setup).
  - Checks still pending: Claude says so, and merges at your following message.
  - Checks red: Claude fixes them first.
  - No new task starts while a task's PR is open.
  - **Dependabot's PRs** (action pins) merge by the same rule, after a review of the bump: each
    SHA resolves to its tag, and the release notes of a major bump are read.
- **When CI cannot run** (the month's Actions minutes are used up): Claude runs `cargo xtask check`
  and merges only with your explicit OK, naming what it could not check (a skipped step, Miri,
  Windows/macOS).
- **Commits after the push** (failing checks, also when Auto-fix woke Claude, and changes you
  request) are new commits. Each round is reviewed by the reviewer agent and passes the gate before
  it is pushed, as one push, and is posted as a PR comment. Then the PR merges on green.
- If `main` advanced since the push, Claude **merges without rebasing first**: with tasks running
  in parallel, a rebase and a fresh CI run before every merge costs time and Actions minutes for
  little gain. GitHub's rebase-and-merge replays the commits onto `main` itself. Only a **merge
  conflict** stops this: then Claude rebases the branch on `main` (`--force-with-lease`), after
  bringing the conflict to you; the resolution is reviewed, re-gated, and merges once CI is green.
  - The accepted trade-off: `main` can hold a combination of two PRs that no run tested as a whole.
    Each PR's CI already tests it merged with the `main` of its push (`pull_request` runs on the
    merge ref), and the next PR's CI and the weekly scheduled run on `main` test what landed since.
    That weekly run also catches what changes without a commit (new advisories, moved downloads).
  - A red run that comes from `main` itself, not from the PR's change, is fixed first, on its own
    branch and PR, before anything else merges.
- **Windows/macOS** run monthly and on demand, not on every PR or merge, to save billed minutes
  (`.github/workflows/cross.yml`, #109). For a platform-sensitive change (paths, file I/O, line
  endings, `cfg(windows)`/`cfg(unix)`), Claude adds the **`ci:cross`** label to the PR, which runs
  them before merge; merge then also waits for those checks.
- **Interop** (DCMTK and pydicom reading every file the corpus run writes, #43) runs in the
  `corpus` job weekly, on demand, and on PRs labelled **`ci:interop`**, which Claude adds to a PR
  touching writing, encoding, transcoding or `dcmkit conv`, when creating it (`gh pr create --label
  ci:interop`). The job reads the PR's labels when it runs, so a label given at creation is
  enough; one added later counts from the next push or re-run, as adding it starts no run.
- **Miri** runs monthly, on demand, and after `Cargo.lock` changes on `main`, never on a PR
  (`.github/workflows/hardening.yml`). For a PR that adds or changes `unsafe` code, the Miri job or
  the pinned nightly, Claude runs it on the branch (`gh workflow run hardening.yml --ref <branch>`);
  merge then also waits for it.
- After merge: the branch is deleted, the issue closed (`Closes #NN`), and `main` confirmed to hold
  the branch's changes: `git range-diff` of the branch's commits against the commits that landed
  shows no change (the files the branch changed can differ on `main` when another PR touched them
  meanwhile). The agent's worktree and its local branch are removed after that check, which covers
  the `git branch -D` that rebase-and-merge's new SHAs require.

## Guardrails (Claude will not, without asking)
- Never commit to `main` directly, never merge with failing or pending checks, never force-push a
  pushed branch except for the rebase onto `main` that resolves a merge conflict (above).
- Any other history rewrite on a pushed branch, or any other destructive git operation (beyond the
  after-merge cleanup above), is confirmed first.

## Repository setup (one-time): current state of `RobertHabrich/dcmkit`, private
- Renamed from `RobertHabrich/dicom` on 2026-12-05 (#206). GitHub redirects the old URLs, so old
  links and git remotes keep working.
- Created initialized with a README so `main` has a base; our work lands as PRs on top. No DCO /
  sign-off.
- **Merge style:** **rebase-only** (squash and merge-commit disabled) with
  **delete-branch-on-merge**.
- **Branch protection + GitHub auto-merge are NOT available** on a private repo on the free plan.
  Without branch protection there are no *required* checks, so GitHub auto-merge would not wait for
  CI; it stays off, and "merge only on green" is enforced **by convention**. If the repo moves to
  GitHub Pro (or becomes public), add real branch protection (require `check`, `test`, and
  `corpus`, the jobs of `.github/workflows/ci.yml`; linear history; no direct pushes) and arm
  GitHub auto-merge (rebase) on each PR.
