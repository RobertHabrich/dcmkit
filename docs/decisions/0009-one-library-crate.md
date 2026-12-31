# ADR 0009 — One published library crate, `dcmkit`: today's crates become its modules

- **Status:** accepted
- **Date:** 2026-12-23
- **Issue:** #812 · **Requirement:** none
- **Changes:** [ADR 0008](0008-codec-strategy.md), point 5
- **Changed by:** [ADR 0013](0013-jpeg-2000-of-our-own.md) (point 4: without the feature `jpeg2000`)

## Context

0.5 is the first release for crates.io. The library is twelve crates behind `dcmkit`, a crate that
only re-exports them; the `dcmkit` command is a package of its own, `dcmkit-cli`. Nothing is
published yet, so the layout can still change at no cost to anyone.

- **crates.io ties the two layouts together.** Every non-dev dependency of a published crate must
  be published too, so uploading `dcmkit` as it is means uploading all twelve crates behind it.
  Cargo has no way to publish a workspace as one crate.
- **A published name stays.** Its owner can delete it within 72 hours, or later only if no other
  crate depends on it and it has few downloads ([policy](https://crates.io/policies)). `dcmkit`
  would depend on all twelve.
- **At 1.0 every published library crate is a semver promise.** An item that one crate needs from
  another must be `pub`. By a rough count, 62 of the 322 public items of the seven lower crates are
  used by other crates of the library but appear in neither the guide nor the CLI.
- **The split saves users no dependency.** Reading and writing files takes the same 14 third-party
  crates with `dcmkit-parser` alone and with `dcmkit`. Only `tokio` and `jiff` add any, and both
  are features already.
- **Practice.** tokio (0.2) and tower (0.4) merged their sub-crates into one crate with features.
  arrow, clap and serde split for build time, each behind an unchanged main crate. `image` is one
  crate with a feature per format. dicom-rs publishes its sub-crates, and its users mostly depend
  on those rather than on the parent.

The merge was tried on `main` (3bb08a6) before this record was written: a script made each crate a
module of the same name. The library compiled without a change to its logic, and 2154 of its 2155
tests passed; the other one asserts that `dcmkit-services` is a crate. Single runs on one Windows
machine with 16 logical CPUs, in seconds:

| | Twelve crates | One crate | One crate, tests combined |
|---|---|---|---|
| Clean `cargo build -p dcmkit` | 9.2 | 12.9 | |
| Clean `cargo check --workspace` | 14.4 | 17.5 | |
| Clean `cargo build --workspace` | 22.4 | 28.5 | |
| `cargo check` after an edit in object / validate / services | 1.4 / 0.7 / 0.7 | 2.6 / 2.4 / 2.4 | 2.4 / 2.4 / 2.3 |
| Rebuilding the tests after the same edit | 23.2 / 8.8 / 7.8 | 23.2 / 25.7 / 24.1 | 10.9 / 10.6 / 10.8 |

"Tests combined" puts the library's integration tests into one binary, except the two that need
their own.

## Decision

1. **Two packages go to crates.io:** the library `dcmkit`, and `dcmkit-cli` with the `dcmkit`
   command. Both carry the workspace version, starting with 0.5.0.
2. **The twelve crates become modules of `dcmkit`** under the names the facade gives them today
   (`dcmkit::object`, `dcmkit::parser`, …). The paths the guide teaches stay valid; the
   `dcmkit-*` library packages disappear from the workspace.
3. **A Cargo feature exists only where it switches a third-party dependency**, and none is on by
   default: `tokio` and `jiff` now. There is no feature per module, as it would switch off no
   dependency and add combinations to test. CI checks the crate with no feature, with each one
   alone, and with all.
4. *(Changed by [ADR 0013](0013-jpeg-2000-of-our-own.md), point 3: JPEG 2000 is our own and has no
   feature; `jpeg-xl` is the only one.)*
   **The pixel codecs of 0.6 are the module `dcmkit::codecs`**, not the crate `dcmkit-codecs`. The
   Storage SCU transcodes while it sends (REQ-SVC-0008), so `services` needs the codecs, and the
   codecs need the parser: as a crate above `dcmkit` they could be neither used nor re-exported by
   it, because Cargo refuses the cycle. By point 3, our own codecs (RLE, JPEG, JPEG-LS) and
   Deflated Image Frame, whose `flate2` the library already needs, have no feature. `jpeg2000`
   and `jpeg-xl` are features, because `openjp2` and `jxl` come with them. A codec missing for
   this reason is a typed error that names the feature. The rest of ADR 0008 stands.
5. **The layering stays a rule, and a lint enforces it:** `cargo xtask lint-layers`, in
   `cargo xtask check` and CI, refuses a path from a module to one the layering in `CLAUDE.md` does
   not put below it. What is `pub(crate)` in a crate today becomes `pub(in crate::<module>)`, so
   the walls between the crates remain. `pub(crate)` then means shared inside the library on
   purpose.
6. **The library's integration tests are one binary**, apart from those that need a process or a
   manifest check of their own.
7. **Another published crate needs one of these reasons:**
   - it is a different kind of artifact: a binary, a proc macro, the WASM binding (`dcmkit-wasm`,
     0.7), the C ABI (`dcmkit-ffi`, after 1.0);
   - independent crates implement our traits and must survive a breaking release of `dcmkit`, which
     a small crate with those traits would give them;
   - a measured gain in build time. Such a crate goes below `dcmkit`, which re-exports it.
8. **The 1.0 promise covers the public API of `dcmkit`** and of any library crate added under
   point 7. The command makes no API promise.
9. **Order:** the lint first, against the twelve crates; then the merge, in one PR while no other
   is open; then narrowing the items that were public only for another crate; then the first
   publish. Each GitHub release carries prebuilt `dcmkit` binaries (#218).

## Consequences

- Users see one crate, one documentation site and one changelog, and depend on one name.
- A clean build of `dcmkit` takes about 4 seconds longer, and an application that would have used
  `dcmkit-parser` alone compiles the modules it does not call.
- With the tests combined, rebuilding them takes about 11 seconds after any edit. That is half of
  today's time for the lower layers and 2 to 3 seconds more for the validator and the services.
- The compiler sees the library as a whole. Matches on our own `#[non_exhaustive]` enums are
  checked for completeness; the trial found 12 wildcard arms that become unnecessary, and
  that would hide a new variant today.
- The merge rewrites about 2,500 paths in 320 files, and touches the code generation, the tag and
  UID lints (which exempt by crate directory), the Miri job (which excludes tests by package), the
  fuzz crate, the corpus harness and the README. Applications that use a `dcmkit-*` crate from git
  change their dependency and their paths, which the changelog lists under "Breaking".
- Two new crates fit the crates.io [limit](https://crates.io/docs/rate-limits) of five at once.
  Fourteen would take about 90 minutes. The first publish of each needs an API token; trusted
  publishing is set up after it.
- Splitting out a lower layer later does not break users, as `dcmkit` re-exports it. Splitting out
  an upper one, such as the codecs, does, unless `dcmkit` becomes a facade again. Point 4 is
  therefore meant to last.

## Alternatives rejected

- **Publish the twelve crates and the facade:** no rewrite, and faster checks, but thirteen semver
  promises at 1.0, the shared internals among them, and twelve names that cannot be withdrawn.
- **Publish them marked as internal**, as rust-analyzer and uv do: those are tools with no stable
  library on top. Here `dcmkit` re-exports whole crates, so their items are its API whatever the
  label says.
- **`dcmkit-codecs` as a crate beside `dcmkit`** (ADR 0008 as written, without the re-export): it
  could stay below 1.0 for longer, and could be folded in later without breaking anyone. But an
  application that shows an image would need two dependencies, and the Storage SCU could transcode
  only through a hook that the application fills.
- **A crate for `core` and the generated tables:** the only split with a build-time case. The trial
  shows no need for it, and point 7 allows it later.
