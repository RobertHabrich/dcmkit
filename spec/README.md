# Requirements & Traceability

Standard-anchored requirements for the library. See
[docs/process/requirements-and-tasks.md](../docs/process/requirements-and-tasks.md) for how these
relate to tasks.

## Format
Each requirement is a Markdown block under `spec/requirements/<area>.md`:

```
## REQ-<AREA>-<NNNN> — <title>
- status: draft | accepted | implemented
- reference: PS3.<part> §<section>
- statement: The … shall …
```

- **AREA** ∈ `CORE`, `ENC`, `PARSE`, `OBJ`, `NET`, `SVC`, `TOOL`, `DOC`.
- **status**: `draft` (not yet built — coverage optional), `accepted`/`implemented` (must be covered
  by at least one test).

## Traceability
Tests reference a requirement by mentioning its id, conventionally in a `// Covers: REQ-…` comment:

```rust
// Covers: REQ-ENC-0001
#[test]
fn decodes_explicit_vr_le_element() { /* … */ }
```

`cargo xtask trace` builds the requirement→reference matrix; `cargo xtask trace --check` (run in CI)
fails if an `accepted`/`implemented` requirement has no covering reference, or a referenced id is
not defined here.
