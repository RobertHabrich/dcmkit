---
name: orchestrate
description: Keep N issues of the DICOM library in flight at once (default 2), each in its own Claude Code session that runs /implement. Picks the next ready issues that don't conflict with running work, starts a session per issue on a model chosen for it, reports each result once its PR merges, and archives the finished session. Use when the owner asks to orchestrate, to run tasks in parallel, or to "keep N sessions going".
argument-hint: "[number of simultaneous sessions, default 2]"
---

Act as the **orchestrator** across sessions. You start and watch sessions; you don't implement,
review or push anything yourself. Each session runs one issue end to end with `/implement`
(`.claude/agents/README.md`, "Protocol per task"), which stays the source of truth for a task.
This skill adds what runs above it: which issues, how many at once, on which model, and the
clean-up after the merge.

`N` = `$ARGUMENTS` if it is a positive integer, else 2. The owner's invocation is the standing
authorization for this run to start sessions for ready issues, and to archive a session once its
PR has merged and its work is verified on `main`. It does not authorize anything else: decisions
stay with the owner.

## 1. Take stock (at the start and at every wake)
- `git fetch origin`. Open PRs: `gh pr list --state open`. Recently merged:
  `gh pr list --state merged --limit 10`.
- Your linked sessions: `list_sessions {"linked": true}`. A session counts as **in flight** until
  its PR has merged (or it was stopped). `needs_input` (or a note saying it waits on the owner)
  means it waits for the owner. A note quotes only the start of its report, so read the whole
  report (`get_session` / `list_events`). Then show the owner each question in full here: its
  options, their trade-offs and the session's recommendation, with a link to the session. The
  owner answers in that session. Never answer, stop or message it in the owner's place.
- Free slots = `N` − in flight. Fill them (step 2), then report (step 5).

## 2. Pick the next issues
Candidates: `gh issue list --state open --limit 200 --json number,title,milestone,labels`.
1. **Ready:** not `type:decision` (those are made with the owner, see the README "Not fanned
   out"; list a blocking one in the report instead). Every `Depends on: #NN` is closed, or its PR
   is open with auto-merge armed. In that case the brief says to start from `main` once that PR
   has merged, or to rebase onto it before pushing.
2. **Order:** the lowest milestone first (the roadmap's next version, `docs/roadmap.md`), and
   Backlog after every numbered milestone. Within
   it, prefer the issue a finished session's summary named as **Next**, then follow-ups of work
   that just merged (its context is fresh), then the lowest number.
3. **No conflict:** a candidate must not share a module of `dcmkit` (`crates/dcmkit/src/<module>/`
   and its tests), or another crate, with a task in flight. Read the issue's scope and `area:*`
   labels to see which modules and files it touches. An issue that goes through all of `dcmkit`
   runs with no other library task. Files several modules feed (`CHANGELOG.md`,
   `corpus/manifest.toml`, `crates/dcmkit/tests/integration/**/*.tsv`, `spec/`, and the module
   lists `crates/dcmkit/src/lib.rs` and `crates/dcmkit/tests/integration/main.rs`) are acceptable
   when the entries differ. The brief then names the other task and says to change only its own
   entries and to rebase before pushing. Two issues that both need the same evaluator, parser
   path or generated table wait in line instead.

Read each chosen issue (`gh issue view <n>`) before writing its brief. Skip an issue whose scope is
too vague to implement without a decision, and tell the owner.

## 3. Choose the model
A session runs on at most your own model and effort (`start_session` ignores anything higher).
The `implementer` and `reviewer` agents inherit the session's model (`model: inherit`).
- **Default:** `model: "claude-sonnet-5-5"`, `effort: "medium"`. Use it for follow-ups with a
  settled design, tests, corpus expectations, small CLI or doc work, and mechanical generation.
- **Your own model** (or a higher effort) when the issue:
  - starts with an owner decision or a public-API shape;
  - is read closely against the standard (new rules from PS3.3/PS3.5 tables, condition grammar);
  - touches the parser's untrusted-input paths, `unsafe`, or a resource limit;
  - spans several modules of `dcmkit`, or several crates;
  - or is a retry after a session needed more than two fix rounds.
- Say in the brief and in the report which model each session got and why, in one line.
- **Escalating a running session:** when a Sonnet session reports a third fix round or is stuck,
  propose `set_session_model` to your model to the owner. A more expensive model needs the
  owner's yes.

## 4. Start a session
`start_session` with `initiation: "user_asked"`, `context: "fresh"`, `use_worktree: true`,
`wake_when_done: true`, `name: "implement-<n>"`, the model and effort from step 3, and:
- **prompt:** `Run /implement <n> for the dcmkit repository (#<n>, "<title>").` Then: what done
  looks like (PR open against `main`, auto-merge armed, owner's summary). The modules and
  files to stay inside. Each task in flight, by issue and area, as a file it must not touch. Any
  open PR to start from or rebase onto. And: important decisions go to the owner with options and
  a recommendation, per the README (the owner prefers the long-term design over a workaround).
- **background:** that this is a parallel run with N slots, what just merged that this issue
  builds on, and the decisions already taken that it depends on.

Before the call, give a bold title line and one sentence. With two or more at once, mark a
chapter first.

**When the app refuses the start.** The app may refuse a start on a turn that an automated event
began (a session's note, CI), not the owner. Then propose the same session with
`initiation: "own_initiative"`, the same prompt and background. Tell the owner that one click on
the card, or "start #<n>", fills the slot. On the owner's word, start it with
`proposal_id` and `wake_when_done: true`. Never work around the refusal.

## 5. Report and clean up after a merge
At every wake, check each in-flight PR: `gh pr view <pr> --json state,mergedAt,mergeCommit`.
For each one **merged**:
1. **Verify.** The task's session ran the README's step 7 (range-diff, agent worktree and branch
   removed). Check it rather than trust the note. `git fetch origin`. The issue is closed. The
   agent's worktree is gone from `git worktree list`. If the session left that step undone,
   message it (`SendMessage`) to finish, and come back on its next note.
2. **Summarize** in chat, one block per task: the PR link and its commits' subjects, what it does
   in two or three lines, the owner's decisions, deviations, follow-ups filed, the model it ran
   on, and its review rounds. Take these from the PR body (`gh pr view <pr> --json body`), which
   is the task's summary. Don't restate it in full.
3. **Archive** the session: `archive_session` with `reason: "PR #<pr> merged"`. That removes its
   app worktree. Then delete the session's own local branch (`claude/…`) only if
   `git log origin/main..<branch>` is empty. Otherwise keep it and say why. Never archive a
   session whose PR is still open, that is working, or that waits for the owner.
4. Fill the freed slot (step 2).

A PR that closed **unmerged**, or a session that `failed`: report it, don't restart it, and ask
the owner.

Each report ends with a short status table: slot, issue, session link, model, state (working /
needs you / PR open / merged), PR link. Then list the next ready issues, so the owner sees what
comes next.

## 6. Merge heartbeat
A session's note arrives only when its turn ends, and that is when it opens the PR. The merge
comes later and sends nobody an event, so nothing wakes you and nothing wakes the session for
its step 7. This heartbeat closes that gap, and it is the one allowed poll.
- Before you end a turn, if any PR of a linked session is open (or merged and its session has not
  yet reported step 7), have one wake-up scheduled: `CronCreate` with `recurring: false`, about
  15 to 20 minutes ahead, on a minute that is not :00 or :30, and a prompt that says: "/orchestrate
  heartbeat: run step 1 and step 5 only, start nothing new unless a slot is free." Keep its job id
  and `CronDelete` it when you schedule the next one, so at most one is pending.
- At a heartbeat wake, run step 1 and step 5. A merged PR whose session has not reported step 7:
  `SendMessage` it to run step 7, then archive it once it reports. Fill free slots (step 2).
  Reschedule per the rule above. Say nothing to the owner when nothing changed.
- Schedule none when nothing is in flight. Jobs are session-only: they are gone when this
  session ends, and the owner's next message starts you from step 1 again.

## Rules
- Never poll CI: that is the sessions' job (Auto-fix). Notes from sessions and the owner's
  messages wake you, with one exception: the **merge heartbeat** (step 6).
- Never merge, push, approve, or answer a session's question yourself.
- Don't start more than `N`, and don't start an issue another session (linked or not) already
  holds. A branch or open PR naming the issue means it is taken.
- A note from a session is its report, not proof. Check the PR or the branch before you tell the
  owner something is done.
