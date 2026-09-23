# ADR 0001 — Conformance test corpus: sources, admission, distribution, manifest

- **Status:** accepted
- **Date:** 2026-09-23
- **Issue:** #30 · **Follow-ups:** #31 (harness + `dcmdump` parity), #37 (byte-exact round trip)

## Context

Synthetic fixtures prove what we thought of; real files prove what we did not. The roadmap
leans on a shared corpus of real DICOM files at every milestone: 0.1 "every uncompressed file
parses" and `dcmdump` parity with DCMTK, 0.2 byte-exact read→write, 0.3 validator findings on a
known-bad set, 0.6 bit-exact codecs, 0.7 the same corpus in the browser. That needs one agreed
answer to: which files, on what terms, how they reach CI and developers, and how each file's
expected behavior is recorded.

The candidate sets and what their publishers state:

| Source                            | Where it is pinned                                                                                            | Terms as published                                                                                                                                                                                                                                                                                        |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| pydicom `test_files`              | `github.com/pydicom/pydicom`, commit                                                                          | Repo MIT "except for portions outlined"; the files are third-party samples credited file by file in `README.txt` (NEMA WG04, GDCM, dclunie, TCIA, IHE MESA, …); the README states the author believes there is no restriction on using them this way, and that real-looking names were binary-edited out. |
| pydicom-data                      | `github.com/pydicom/pydicom-data`, commit                                                                     | Repo MIT, but the data are the same third-party samples; the MIT grant is the packager's, not the images' authors'.                                                                                                                                                                                       |
| NEMA WG04 (compression test set)  | mirror `github.com/robyoung/dicom-test-files` (`data/WG04`, zstd-compressed), commit                          | No explicit terms found. The NEMA URL (`medical.nema.org/…/DataSets/WG04/`) redirected to a 404 when this was written, so the set is fetched through a mirror. The mirror's MIT license explicitly excludes the DICOM files.                                                                              |
| dclunie.com character-set samples | `http://www.dclunie.com/images/charset/charsettests.20070405.tar.bz2` — versioned file name, unversioned host | No explicit terms found; published as test images.                                                                                                                                                                                                                                                        |
| GDCM `gdcmData`                   | `github.com/malaterre/gdcmdata` (the GDCM author's mirror of the SourceForge repo), commit                    | No license file in the data repository; GDCM itself is BSD-3, and pydicom ships GDCM-derived files under that BSD-3 text.                                                                                                                                                                                 |

None of these sets carries clinical data knowingly: each was published as test material and
de-identified or synthesized by its publisher.

## Decision

### 1. Sources

The corpus starts with all five sources above. Each gets a manifest `source` entry pinned to an
immutable revision (a git commit, or a versioned file name plus content hash). Sources may be
added later by the same rules; none is special-cased in code.

### 2. Admission (licensing and PHI)

A file may enter the corpus if and only if:

- it comes from a **public sample set its publisher released for testing** — never clinical data,
  never files shared privately, never files we produced from patient data;
- its **source entry records provenance and terms** as the publisher states them, including
  "no explicit terms" where that is the case;
- it is identified by **SHA-256**, so what we test is exactly what was admitted.

Because of §3 we never redistribute a corpus file; the upstream terms govern the publisher's
distribution, and our use is fetching for testing. If a file is ever found to contain PHI, its
entry is removed in its own PR, the cache is invalidated by the manifest change, and the
publisher is told.

### 3. Distribution: fetch, never vendor

- Files are **not committed** to this repository (no git LFS) and are **never packaged** into a
  crate or a release artifact.
- `cargo xtask corpus fetch` downloads each listed file from its pinned source, unpacks it if
  needed (zstd, tar.bz2 — decoders are xtask-only dependencies, subject to `cargo deny`),
  verifies the SHA-256, and stores it **content-addressed** under `target/corpus/<sha256>`.
  Only listed files are fetched, never whole repositories (gdcmdata alone is ~177 MB).
- A hash mismatch or a missing file is a hard error. Nothing is silently skipped: a file that is
  expected but absent fails the corpus job.
- CI runs the corpus in its own job (`corpus`, per #31), with the cache keyed on the hash of the
  manifest. CI never uploads corpus files as artifacts; failure output names the file and the
  first differing line only.
- Plain `cargo test` stays hermetic and offline; the corpus is an opt-in harness
  (`cargo xtask corpus test`), which keeps TOML/HTTP dependencies out of the library crates.
- Link rot: a source may list `mirrors`, tried in order; since files are addressed by hash, any
  mirror serving the same bytes is equivalent.

### 4. Manifest format

One file, `corpus/manifest.toml`, reviewed like code. TOML because the ecosystem already reads
it and it diffs and comments well. `schema` versions the format; unknown keys are an error, so
a typo cannot silently disable an expectation.

```toml
schema = 1

[sources.pydicom]
repo   = "https://github.com/pydicom/pydicom"
commit = "<40 hex>"                       # immutable revision
url    = "https://raw.githubusercontent.com/pydicom/pydicom/{commit}/src/pydicom/data/test_files/{path}"
terms  = "MIT repo; files are third-party samples credited in README.txt, author states no known restriction"

[sources.dclunie-charset]
url       = "http://www.dclunie.com/images/charset/{path}"
archive   = { path = "charsettests.20070405.tar.bz2", sha256 = "<64 hex>" }
terms     = "No explicit terms; published by D. Clunie as character-set test images"
mirrors   = []

[[file]]
id     = "pydicom/CT_small.dcm"           # unique, stable; used in reports
source = "pydicom"
path   = "CT_small.dcm"                   # within the source (or archive member)
sha256 = "<64 hex>"                       # of the file itself, after unpacking
class  = "good"                           # "good" | "bad"
transfer_syntax = "ExplicitVRLittleEndian" # UID keyword (PS3.6 Table A-1); omit for no-meta files
features = ["undefined-length-sq"]        # free-form, for selecting subsets

[file.expect]                             # one key per harness; absent = not asserted
parse     = "ok"                          # or { error = "MissingMagic" }
dump      = "parity"                      # or { skip = "why" }
roundtrip = "exact"                       # or { skip = "why" }  — #37

[[file]]
id     = "pydicom/no_meta.dcm"
source = "pydicom"
path   = "no_meta.dcm"
sha256 = "<64 hex>"
class  = "bad"
[file.expect]
parse = { error = "MissingMagic" }
```

### 5. Categorization

- **Known-good / known-bad** is the `class` field. A *bad* file must name the error it is
  expected to produce; "fails somehow" is not an expectation.
- **Per transfer syntax and per codec** is *derived* from `transfer_syntax`, not stored twice:
  uncompressed = Implicit/Explicit VR LE, Explicit VR BE; deflated; encapsulated, with the codec
  the transfer syntax names. The harness cross-checks that reading the file reports the declared
  transfer syntax, so the category cannot drift from the file.
- **Every exception is explicit**: a `{ skip = "why" }` entry states its reason and shows up in
  the report, which keeps each harness's exception list visible and reviewable.
- Later harnesses (validator findings in 0.3, codec bit-exactness in 0.6) add their own
  `expect` keys with a `schema` bump.

## Consequences

- The corpus job needs the network on a cold cache; a pinned host going away breaks it until a
  mirror is added. Content hashes make that a one-line fix and make any mirror trustworthy.
- We depend on upstream terms we cannot improve on: three of five sources state none. Admission
  records that honestly per source rather than claiming a license the publisher never gave.
- xtask gains TOML, HTTP, zstd and tar/bzip2 dependencies; library crates gain none.
- The manifest is the single source of truth for expected behavior, so every parser change that
  alters the outcome for a real file shows up as a reviewed manifest diff.

## Alternatives considered

- **Vendor via git LFS.** Hermetic and immune to link rot, but makes this repository a
  redistributor of files whose terms are mostly unstated, and bloats clones and LFS quota.
  Rejected.
- **Only explicitly licensed files** (GDCM BSD-3, dcmqi BSD-3, pydicom's own files). Legally
  tidiest, but drops the WG04 reference and codec set and the character-set samples — the files
  every other DICOM implementation is measured against. Rejected in favour of recorded
  provenance and never redistributing.
- **Depend on the `dicom-test-files` crate.** Convenient, but it is a peer project's packaging
  choice (and redistributes the files); our manifest pins the same bytes by hash without
  depending on it.
- **Per-file JSON sidecars or directory-based categories.** Scatter expectations across many
  files and encode categories in paths that can drift from the content. A single manifest with
  derived categories is easier to review.
