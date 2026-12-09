---
name: implement
description: Run one GitHub issue of the DICOM library end to end through the agents (implementer, reviewer, fix rounds) up to the open PR and the owner's summary. Use when the owner names an issue to implement ("implement #25", "next"). Not for decision issues (ADRs), which are made with the owner in the main session.
argument-hint: <issue number, or "next">
---

Act as the orchestrator for issue $ARGUMENTS. Follow "Protocol per task" in
`.claude/agents/README.md` step by step. That file is the source of truth; this skill only starts
it.

- First, if an earlier task's PR of this session is still open, finish it (merge on green, or
  fix it) before starting. PRs of tasks that other sessions run in parallel (`/orchestrate`) are
  theirs: stay out of the files their brief names.
- For "next", or no number, take the issue the last summary proposed. Without one, take the
  lowest-milestone open issue whose dependencies are closed (Backlog comes after every numbered
  milestone), and name it before starting.
- A `type:decision` issue does not go through the agents: work out the ADR with the owner here.
- Stop for the owner only on the important decisions the README lists. Settle everything else
  and list it in the summary.
- The owner does not commit or review the diff. Commits come from the implementer, and pushes,
  the PR, and the merge on green follow `docs/process/git-workflow.md`.
- Run `cargo xtask check` before every push, and push each reviewed round once; trigger Miri only
  as the git workflow says.
- End with the summary in the README's format, as the open PR's body and in chat.
