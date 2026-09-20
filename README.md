# dicom

Modern, correctness-first DICOM library and tooling in Rust.

Pillars: **correctness** (tests + static analysis), **performance**, and **ergonomics** (simple
defaults, extensible internals). The project is in early bring-up — see the
[roadmap](docs/roadmap.md), the working agreement in [`CLAUDE.md`](CLAUDE.md), the process docs
under [`docs/process/`](docs/process/), and the standard-anchored requirements under
[`spec/`](spec/).

## Workspace layout

| Path | Contents |
|------|----------|
| `crates/dicom-core` | Primitives: data-element tags, Value Representations and UIDs |
| `crates/dicom-dictionary` | Data dictionary (PS3.6) generated from the vendored standard |
| `crates/dicom-encoding` | Transfer syntaxes and Explicit VR Little Endian element codec |
| `crates/dicom-object` | In-memory model: data sets, file meta, files |
| `crates/dicom-parser` | Reading Part-10 DICOM files |
| `tools/dcmdump` | CLI that prints the elements of a DICOM file |
| `xtask` | Repository automation (table codegen, requirement/test traceability) |
| `standard/` | Vendored, edition-pinned DocBook XML of the DICOM standard (codegen input) |

## Prerequisites

- **Rust** via [rustup](https://rustup.rs/). The toolchain is pinned in
  [`rust-toolchain.toml`](rust-toolchain.toml), so the correct version (and the `rustfmt`, `clippy`,
  and `llvm-tools` components) is installed automatically the first time you run `cargo`.
- **git**.

No other system dependencies are required.

## Build & test

```bash
# Build every crate and tool.
cargo build --workspace

# Run all tests (unit, integration, and doctests).
cargo test --workspace
```

## Checks (what CI enforces)

```bash
# Formatting.
cargo fmt --all --check

# Lints (warnings are errors).
cargo clippy --all-targets --all-features -- -D warnings

# Requirement → test traceability (fails on an uncovered accepted requirement).
cargo xtask trace          # print the matrix
cargo xtask trace --check  # gate

# Dictionary tables generated from standard/ (fails if the checked-in tables are stale).
cargo xtask codegen          # regenerate
cargo xtask codegen --check  # gate

# Dependency licenses and advisories (requires cargo-deny: `cargo install cargo-deny`).
cargo deny check
```

## Try it

`dcmdump` prints the File Meta Information and data set of a Part-10 DICOM file:

```bash
cargo run -p dcmdump -- path/to/file.dcm
```

Supported transfer syntaxes: Explicit VR Little Endian and Implicit VR Little Endian; other
transfer syntaxes are reported as unsupported. Sequences (defined and undefined length, nested)
are listed with their items; encapsulated pixel data is summarized as its offset table and
fragments (the compressed bit stream is not decoded).

## License

Dual-licensed under either [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
