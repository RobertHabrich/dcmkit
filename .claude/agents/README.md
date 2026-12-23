# Agent definitions

Project-scoped sub-agents for Claude Code, one Markdown file per agent, and the protocol the main
session follows to run a task through them. They work under the same rules as everything else: the
[git workflow](../../docs/process/git-workflow.md) and the Definition of Done in
[CLAUDE.md](../../CLAUDE.md). The shape follows a workflow first used in another project, adapted
to a library that is read against the DICOM standard.

| Agent | Role |
|---|---|
| [implementer](implementer.md) | Implements one issue in its own worktree up to a green `cargo xtask check`, and commits it on the worktree's branch following its commit plan. Never pushes. |
| [reviewer](reviewer.md) | Read-only review of those commits against the issue, the cited requirements and their PS3.x sections, the ADRs, and the `CLAUDE.md` rules; ranked findings, an acceptance → test table, and a verdict that gates the push. |

The main session is the **orchestrator**. Sub-agents cannot start other agents, so the protocol
below runs in the main session; `/implement <issue>` ([skill](../skills/implement/SKILL.md))
starts it.

## Why this shape
Until now the owner reviewed and committed every change, one commit at a time. In the earlier
project the same agents caught what that review would have caught, so the owner's time goes to
decisions, and the agents do the rest:

- the implementer builds the change and commits it;
- the reviewer checks the commits before anything is pushed;
- the orchestrator verifies the findings, brings the important decisions to the owner, and reports
  the task in one summary.

## Protocol per task
The owner talks only to the main session, never to the agents. `<base>` is the commit the task
starts from, `<branch>` the issue's branch name `<type>/<issue>-<slug>`.

1. **Start.** Check that no PR of an earlier task of this session is still open and that the
   issue's dependencies are closed (or, under `/orchestrate`, that the brief says which open PR to
   start from). Run `git fetch origin`. `<base>` is `origin/main` (`git rev-parse`), or the tip of
   `<branch>` when a decision for the issue is already committed there (an ADR). Start one
   `implementer` in an isolated worktree; the brief gives the issue number, `<branch>`, `<base>` as
   a SHA, and the main checkout's conformance corpus cache as `CORPUS_DIR` (a worktree has a
   `target/` of its own, without the corpus).
2. **Implement.** The implementer works to a green `cargo xtask check`, commits per its commit
   plan, checks that every commit builds, and hands back its commits, requirement status changes,
   deviations, questions, and follow-ups.
3. **Decide.** Sort the implementer's deviations and questions. Important decisions (below) go to
   the owner with the options and a recommendation, and the task waits for the answer. The
   orchestrator decides the rest itself and lists them in the summary. An ADR change the owner
   agrees to is committed by the orchestrator on the worktree's branch, as its own
   `docs: ADR NNNN …` commit, while the implementer is idle.
4. **Review.** Start a `reviewer` on the worktree's commits (`<base>..HEAD`). The brief names
   the issue, `<base>`, the ADRs to check step by step, and the result of the implementer's
   per-commit build check. For commits the orchestrator made itself, it runs that check
   (`git rebase --exec`) first.
5. **Fix.** Verify every finding against the code; drop one that does not hold, with the reason
   (dropping a *blocking* finding is an important decision). Decisions the reviewer raises go
   through step 3. Send the fixes back to the same implementer (`SendMessage`), which folds them
   into its commits, then review again (step 4). If blocking or should-fix findings remain after
   two fix rounds, stop and bring the task to the owner.
6. **Push and PR.** With a clean review (no blocking or should-fix findings) and a green gate:
   - push from the worktree: `git push -u origin HEAD:refs/heads/<branch>`;
   - open the PR with the **summary** (below) as its body:
     `gh pr create --head <branch> --base main --body-file …` (`Closes #NN`);
   - start the Miri jobs on the branch for a change to them that the PR does not run them for
     itself, as it does for `unsafe` code and the pinned nightly
     ([git workflow](../../docs/process/git-workflow.md));
   - switch Auto-fix on, arm GitHub's auto-merge (`gh pr merge <n> --rebase --auto`), file the
     follow-ups as issues, and send the summary in chat.

   GitHub merges the PR once its required checks pass. Auto-merge is armed only after an important
   decision the summary leaves open is answered and after a Miri run the PR waits for has passed;
   an objection from the owner disarms it ([git workflow](../../docs/process/git-workflow.md)).
   Merge without rebasing onto a `main` that moved meanwhile: only a merge conflict needs a
   rebase, and that goes to the owner first ([git workflow](../../docs/process/git-workflow.md)).
7. **After merge** (at the owner's next message, or when the orchestrator next finds the PR
   merged). `git fetch origin`. Check that the branch's commits landed unchanged:
   `git range-diff <base>..HEAD <first landed>^..<last landed>` shows every commit as equal (`=`).
   Then `git worktree remove <path>` and `git branch -D <worktree branch>`: GitHub's
   rebase-and-merge writes new SHAs, so `-d` refuses. After the content check, this is covered by
   the standing authorization. CI runs again on `main` after the merge: a red run there is fixed
   first ([git workflow](../../docs/process/git-workflow.md)).

After step 6 the worktree stays the task's working copy. Auto-fix events and the owner's change
requests are handled there. The fix is made by the orchestrator, or by the implementer through
`SendMessage`; the orchestrator then runs a `reviewer` on the new commits (from the last
reviewed HEAD), re-runs the gate, pushes (`git push origin HEAD:<branch>`), and posts the round
as a PR comment. A round goes out as one push once reviewed and gated, never a push per
commit. A pushed branch is not rebased just because `main` moved, and never force-pushed: a merge
conflict that needs a rebase goes to the owner first ([git workflow](../../docs/process/git-workflow.md)).

### Important decisions
The task stops for the owner on:
- dropping a *blocking* review finding;
- a departure from an accepted ADR, or from the DICOM standard (reading or writing other than
  PS3.x says, even leniently);
- a point an ADR or the issue leaves open whose answer is hard to reverse: the shape of the public
  API (types, signatures, error variants a caller matches on, options and their defaults), a
  behavior change of existing public API, a wire or file format, a manifest schema;
- a change of scope, or of a requirement's statement, acceptance, or citation;
- a change of what the conformance corpus expects of a file (a new reasoned error, a dropped
  parity or round trip);
- a resource limit or default that bounds what untrusted input may claim;
- a dependency that neither the issue nor its ADR foresees, and any non-permissive license;
- `unsafe` code, a new nightly-only tool, or a toolchain or MSRV change;
- a request from a downstream application that the library cannot meet as asked.

The orchestrator decides everything else (private names, internal structure, test design, how the
commits are cut), and the summary lists it.

### Summary
One message, precise and short, that the owner can act on without opening the diff. It is also
the PR's body, so the record of how the change was made and reviewed stays on GitHub:

1. **PR**: link, branch, and the commits' subject lines.
2. **What it does**: the behavior added or changed, a few lines per commit or area.
3. **Requirements**: status changes, with their covering tests (`cargo xtask trace`).
4. **Decided without you**: each decision with a one-line reason.
5. **Deviations** from the issue, an ADR, or the standard, with the evidence.
6. **Review**: implemented by the `implementer` agent and reviewed by the `reviewer` agent; the
   rounds, the findings fixed, and the findings dropped and why.
7. **Verification**: the gate, and what neither it nor the PR's CI covers (the steps
   `cargo xtask check` skipped locally, such as DCMTK parity, run in CI; the long fuzz run does
   not run on a PR, and Miri only for a change to `unsafe` code or the pinned nightly).
8. **Follow-ups**: the issues filed.
9. **Next**: the next ready issue. The next task starts only when the owner asks for it.

## Not fanned out
- **Decisions** (`type:decision`, ending in an ADR) are made with the owner in the main session.
  Research inside a decision, such as reading PS3.x, DCMTK's or pydicom's behavior on a corpus
  file, or a dependency's API, may use parallel read-only agents. Once the owner accepts the ADR,
  the main session commits it on the issue's branch. That branch is either pushed and merged on its
  own, or becomes `<base>` for the implementation (step 1).
- **Spec changes** to a requirement's statement, acceptance, or citation.
- **Process changes** like this file's.

One implementer per session. Several tasks run in parallel only as separate sessions, one issue
each, started and cleaned up by `/orchestrate` ([skill](../skills/orchestrate/SKILL.md)). That
skill picks issues that don't share a module with work in flight, chooses each session's model,
and archives a session once its PR has merged.
