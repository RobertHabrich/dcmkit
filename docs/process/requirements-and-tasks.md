# Requirements & Tasks

Two layers: durable **requirements** (the *what/why*, anchored in the DICOM standard) and
disposable **tasks** (the *how/when*, the execution units).

## Requirements — the "what"
- The normative statements the library must satisfy. Live in `spec/`. Reviewed for **correctness
  against the standard**, and long-lived.
- **ID:** `REQ-<AREA>-<NNNN>`. AREA ∈ `CORE`, `DICT`, `ENC`, `PARSE`, `OBJ`, `VAL`, `NET`, `SVC`,
  `CODEC`, `DEID`, `WEB`, `TOOL`, `DOC`.
- **Fields:** title; statement ("… shall …"); **PS3.x citation(s)**; rationale; acceptance
  criteria; status (`draft` | `accepted` | `implemented`); **milestone** (the
  [roadmap](../roadmap.md) version it is scheduled for); links to covering tests.
- **Traceability:** tests cite `REQ-IDs`; `xtask` generates a traceability matrix; CI fails on an
  `accepted` requirement with no covering test. Changes to a requirement are deliberate and reviewed.

## Tasks — the "how/when"
- **One task = one branch = one PR.** Tracked as a GitHub issue (task ID = issue number).
- **Fields:** goal; in/out of scope; the `REQ-IDs` it implements or advances (may be partial, may
  be several, may be **none** for infra); commit plan; acceptance (which tests + DoD).
- **Sizing:** one coherent capability, reviewable in a single sitting. Split anything larger.
- **Not everything needs a requirement.** Infra / CI / scaffolding are `chore` / `ci` tasks with no
  `REQ` link (e.g. the workspace bring-up and the CI pipeline).

## Relationship
Requirements span multiple tasks (implemented incrementally); a task cites the requirements it
advances. Requirements are stable and standard-derived; tasks are disposable wrappers around a
unit of change.

## Task lifecycle → "Done"
1. Task defined (issue) with scope and linked requirements.
2. Branch created; implementation done; commit plan prepared.
3. Committed by the implementer agent and reviewed by the reviewer agent, per
   [git-workflow.md](git-workflow.md) and [the agents README](../../.claude/agents/README.md).
4. Pushed, PR opened, **CI green, merged** (rebase-and-merge).
5. Traceability updated; DoD satisfied; issue closed; branch deleted.

## Planning horizon
The [roadmap](../roadmap.md) fixes the milestones. Requirements and issues are written for the
next two milestones in full; the following ones (through MVP) get one epic issue each plus `draft`
requirements for the load-bearing behaviors; anything later is roadmap text only until it comes
into range.

## Rollout (decided: lightweight now, formalize with the DICOM work)
- **Now (bring-up):** GitHub issues serve as tasks. No formal `spec/` requirements for infra work.
- **When the standard-behavioral code begins (`dcmkit::encoding`, `dcmkit::parser`):** stand up the
  `spec/` requirement format and the `xtask` traceability gate, and start tracing behavioral
  changes from that point.
