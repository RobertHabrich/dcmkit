# Git & Pull-Request Workflow

How we work with the repository. Split of responsibility: **Claude prepares; you own every
commit; Claude handles push/PR/merge under the standing rules below.**

## Principles
- **You author every commit.** Claude never runs `git commit` — it stages changes and proposes a
  message; you commit (in the VS Code Source Control UI or via CLI).
- **Every change lands via a short-lived branch + GitHub Pull Request (PR).** `main` is protected:
  no direct pushes, required status checks must pass before merge.
- **Linear history.** Merges use **rebase-and-merge** (GitHub) — your curated commits land as-is.
  **No squash** (it would discard the per-commit structure you built).

## Branching
- **One branch per task.** Name: `<type>/<issue>-<slug>` — e.g. `feat/12-explicit-vr-le-parser`,
  `chore/3-github-ci`.
- Branch from an up-to-date `main`. Delete the branch after merge.

## 1. Implementation phase (Claude)
- Claude implements as much of the task as makes sense, **ignoring commit boundaries while coding**.
- Claude maintains a **commit plan**: an ordered list of logical commits (the paths/hunks each
  covers + a proposed Conventional Commit message), kept current as work proceeds.
- The **Definition of Done** (see `CLAUDE.md`) must be green before review: `fmt --check`,
  `clippy -D warnings`, tests, public-API docs, `cargo deny check`. `cargo xtask check` runs these
  with the rest of a PR's CI checks (`xtask/src/check.rs`), and names any it had to skip.
- Optional quality gate: Claude runs `/code-review` on the working diff and addresses findings
  before handing over.

## 2. Commit phase (you drive, one commit at a time)
For each commit in the plan, in order:
1. Claude stages exactly its paths/hunks (`git add <paths>`, or a prepared patch via
   `git apply --cached`). Staged files appear under **Staged Changes** in VS Code.
2. Claude gives a high-level description of the change and the proposed message.
3. You review the staged diff in VS Code, adjust the code directly or give feedback in chat
   (Claude revises and re-stages), then **commit**.

**Commit messages:** [Conventional Commits](https://www.conventionalcommits.org), **no trailers**
(no co-author line). Types: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `chore`, `ci`,
`build`. Scope = crate/area, e.g. `feat(parser): decode explicit-VR little-endian`.

## 3. Push / CI / merge (Claude drives — standing authorization)
- Once all of a task's commits exist, Claude **pushes the branch and opens the PR** (body:
  summary, linked issue and any `REQ-IDs`, test notes).
- Claude **watches the checks and merges on green** — `gh pr merge <n> --rebase --delete-branch`,
  **no further approval needed** (your standing rule: "merge once CI is green"). GitHub's own
  auto-merge is unavailable on the free private plan (see Repository setup), so this is done
  manually rather than armed ahead of time.
- **When CI cannot run** (the month's Actions minutes are used up): Claude runs `cargo xtask check`
  and merges only with your explicit OK, naming what it could not check (a skipped step, Miri,
  Windows/macOS).
- **Failing checks:** Claude diagnoses, prepares follow-up fix commits (same commit-phase process —
  you commit), re-pushes; then re-checks and merges on green. **No force-push** to a branch under
  review unless you ask.
- If `main` advanced, Claude **rebases the branch on `main`** before merge to keep history linear,
  and merges only once CI is green on the rebased branch: CI does not run again on `main` after a
  merge (#109), so the tree that lands must be the tree that was tested. A weekly scheduled run on
  `main` catches what changes without a commit (new advisories, moved downloads).
- **Windows/macOS** run monthly and on demand, not on every PR or merge, to save billed minutes
  (`.github/workflows/cross.yml`, #109). For a platform-sensitive change (paths, file I/O, line
  endings, `cfg(windows)`/`cfg(unix)`), Claude adds the **`ci:cross`** label to the PR, which runs
  them before merge; merge then also waits for those checks.
- **Miri** runs monthly, on demand, and after `Cargo.lock` changes on `main`, never on a PR
  (`.github/workflows/hardening.yml`). For a PR that adds or changes `unsafe` code, the Miri job or
  the pinned nightly, Claude runs it on the branch (`gh workflow run hardening.yml --ref <branch>`);
  merge then also waits for it.
- After merge: delete the branch, close the issue, and confirm `main` holds the tested tree.

## Guardrails (Claude will not, without asking)
- Never `git commit`, never merge with failing/pending checks, never force-push a branch under review.
- Any history rewrite on a shared/pushed branch, or any destructive git operation, is confirmed first.

## Repository setup (one-time) — current state: `RobertHabrich/dicom`, private
- Created initialized with a README so `main` has a base; our work lands as PRs on top. (No DCO /
  sign-off is used on this project.)
- **Merge style:** repo is set **rebase-only** (squash and merge-commit disabled) with
  **delete-branch-on-merge** — so history stays linear and branches self-clean.
- **Branch protection + GitHub auto-merge are NOT available** on a private repo on the free plan
  (they need GitHub Pro or a public repo). So `main` is not GitHub-enforced-protected; the
  "merge only on green" rule is enforced **by convention** (Claude never merges with failing/pending
  checks). If the repo is upgraded to Pro or made public, add real branch protection (require
  `check`/`test`/`corpus`, linear history, no direct pushes) and switch to GitHub auto-merge.

## Until the GitHub repository exists
Push / PR / merge steps are deferred. Locally we still branch per task and prepare commits the same
way; landing to `main` happens once the remote and CI exist.
