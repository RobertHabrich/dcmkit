# Requirements & Traceability

Standard-anchored requirements for the library. See
[docs/process/requirements-and-tasks.md](../docs/process/requirements-and-tasks.md) for how these
relate to tasks.

## Format
Each requirement is a Markdown block under `spec/requirements/<area>.md`:

```
## REQ-<AREA>-<NNNN> — <title>
- status: draft | accepted | implemented
- milestone: <roadmap version, e.g. 0.1>
- reference: PS3.<part> §<section>
- statement: The … shall …
```

- **AREA** ∈ `CORE`, `DICT`, `ENC`, `PARSE`, `OBJ`, `VAL`, `NET`, `SVC`, `CODEC`, `DEID`, `WEB`,
  `TOOL`, `DOC` — one file per area under `spec/requirements/`.
- **status**: `draft` (not yet built — coverage optional), `accepted`/`implemented` (must be covered
  by at least one test). A requirement is written as `draft` when its milestone is planned and
  promoted to `implemented` by the task that lands it with its covering tests.
- **milestone**: the [roadmap](../docs/roadmap.md) version the requirement is scheduled for
  (`0.0` = the initial vertical slice). Informational; `xtask` ignores it.

## Traceability
Tests reference a requirement by mentioning its id, conventionally in a `// Covers: REQ-…` comment:

```rust
// Covers: REQ-ENC-0001
#[test]
fn decodes_explicit_vr_le_element() { /* … */ }
```

In the user guide (`docs/book`), only the ids listed after `// Covers:` count, on a line of a
compiled Rust code block of a chapter that `docs/book/lib.rs` includes.

`cargo xtask trace` builds the requirement→reference matrix; `cargo xtask trace --check` (run in CI)
fails if an `accepted`/`implemented` requirement has no covering reference, or a referenced id is
not defined here.
