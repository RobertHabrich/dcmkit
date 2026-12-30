# Roadmap — 0.x → MVP → 1.0

The path from the current vertical slice to a stable release. Each milestone has a **theme**, a
**scope**, and **exit criteria**; the exit criteria are the definition of "the milestone is done",
not the issue list. Milestones map 1:1 to GitHub milestones; the work inside each is decomposed
into issues (one task = one branch = one PR, see
[process/requirements-and-tasks.md](process/requirements-and-tasks.md)). Behavioral scope is
anchored in `spec/` requirements; this document is the narrative on top of them.

**Cadence:** milestones are sized in tasks, not dates. A milestone ships when its exit criteria
hold on `main`, and is tagged `vX.Y.0`.

**Versioning:** one library crate, `dcmkit`, and the command, `dcmkit-cli`, are published from 0.5
on ([ADR 0009](decisions/0009-one-library-crate.md)), with the same version until 1.0. Pre-1.0
releases may break the public API; each break is called out in the
[changelog](../CHANGELOG.md).

**Detail policy:** the next two milestones are fully decomposed into issues with requirements; the
following three (through MVP) have one epic issue each plus `draft` requirements for the
load-bearing behaviors; everything after MVP is narrative only and is decomposed when it comes
into range.

## Where we are (2026-12-27)

| Milestone | State |
|---|---|
| 0.1 — Read anything uncompressed | done: exit criteria hold on `main`; GitHub milestone closed 2026-11-04, tagged `v0.1.0` |
| 0.2 — Write and round-trip | done: exit criteria hold on `main`; GitHub milestone closed 2026-12-09, tagged `v0.2.0` |
| 0.3 — Validate and de-identify | done: exit criteria hold on `main`; GitHub milestone closed 2026-12-15, tagged `v0.3.0` |
| 0.4 — Network foundation | done: exit criteria hold on `main`; GitHub milestone closed 2026-12-17, tagged `v0.4.0` |
| 0.5 — Storage services (MVP) | published on crates.io 2026-12-25; 0.5.1 of 2026-12-26 is the first release with prebuilt binaries and closes a gap in de-identification; GitHub milestone open for #218 and the epic #49 |
| 0.6 — Pixel data and codecs | started (#679): the module `codecs` describes pixel data and gives the frames of uncompressed Pixel Data, gives the samples of a frame as numbers, renders grayscale and color frames for display, and has the codec interface with the codecs of Encapsulated Uncompressed and RLE Lossless, the decoders of JPEG Baseline, Extended and Lossless, of JPEG-LS, of Deflated Image Frame Compression and, with a feature, of JPEG 2000, and the encoders of JPEG Baseline, JPEG Lossless and JPEG-LS Lossless, converts YCbCr to RGB, transcodes files and data sets to and from these transfer syntaxes, also while sending them, and makes a DICOM instance from a JPEG file; no other compression is decoded yet |
| 0.7 – 1.0 | not started; 0.7 (#835) decomposed into issues, 0.8 – 1.0 issues as they came up |

Tags: `v0.1.0`, `v0.2.0`, `v0.3.0` and `v0.4.0` mark the commits that completed them.
`dcmkit` and `dcmkit-cli` are on crates.io from 0.5.0 on
([process/releasing.md](process/releasing.md)).

Requirements: 100 implemented, 9 accepted (the 0.0 slice, traced to tests like the implemented ones),
and 15 draft (codecs for 0.6; the
browser tools and `deidentify` for 0.7; TLS and the conformance statement for 1.0). The library reads and writes the
uncompressed transfer syntaxes, edits values in place, encodes and decodes the DICOM JSON Model,
reads and writes DICOMDIRs, validates against the IOD tables of PS3.3, and de-identifies by the
Basic Profile of PS3.15; over the DICOM Upper Layer it negotiates associations and offers C-ECHO,
C-STORE, C-FIND, C-MOVE and C-GET as SCU and SCP. One `dcmkit` CLI offers `dump`, `conv`,
`validate`, `echo`, `probe`, `store`, `find`, `move`, `get` and `listen`.

## Definitions

### MVP = 0.5
> A Rust developer can replace DCMTK for the storage workflow.

Concretely: read and write every **uncompressed** transfer syntax; validate files against their
IOD; run **C-ECHO / C-STORE / C-FIND / C-MOVE / C-GET** as SCU and SCP on tokio, with SCP behavior
supplied through async traits (the `DcmScu` extensibility fix) and batteries-included defaults;
and drive each of those from one `dcmkit` CLI (`dump`, `conv`, `validate`, `echo`, `store`, `find`,
`move`, `get`, `listen` as SCP, and `probe` for association checks). Pixel data is accessible
as raw frames/fragments only — no codecs. No browser tools. The API is still pre-1.0.

Pillar coverage at MVP: **library** usable for file + network; **verification tools** usable for
files (validator) and for peers (echo/probe/interop tests); **utility tools** native-only.

### 1.0
MVP plus **codecs** (0.6) and **browser tools phase 1** (0.7), hardened (0.8), and:

- **API stability:** the public API of `dcmkit` is semver-stable, at version 1.0.0. Tools and web
  apps are versioned with the workspace but make no API promise.
- **Conformance:** a published Conformance Statement (PS3.2) listing supported SOP classes, transfer
  syntaxes, roles, and negotiation behavior — generated from the same tables the code uses.
- **Assurance in CI:** conformance corpus, interop stage against reference peers, fuzz smoke, Miri
  on `unsafe`, coverage at its ratcheted target.
- **Documentation:** every public item documented; an mdBook guide covering read/write, validate,
  SCU/SCP with custom handlers, and the browser tools.

## Driving use cases

Beyond the standard itself, priorities come from one demanding workload: storing, searching, and
serving test files for the verification of medical products. Most of them are DICOM, including
deliberately corrupt files, at a scale of tens of millions of files. That workload tests the API
against real use and sets the order of the work.

**Rule:** a use case enters the library only as a standard-anchored requirement that makes sense
to any user of the library: no application-specific hook or API.

| Use case | Library requirement | Milestone |
|---|---|---|
| Ingest corrupt files, recording where and why | `REQ-PARSE-0012` recovering read | 0.1 |
| Index millions of files without reading pixel data | `REQ-PARSE-0013` deferred bulk values | 0.1 |
| Show a file's dump in a web UI | `REQ-OBJ-0012` data set rendering | 0.1 |
| Store and search metadata | `REQ-OBJ-0013` DICOM JSON Model encoding; `REQ-OBJ-0015` decoding | 0.1, 0.2 |
| Keep media sets, flag stale DICOMDIRs | `REQ-OBJ-0014` DICOMDIR directory model | 0.2 |
| De-identify without repairing defects | `REQ-PARSE-0014`; `REQ-DEID-0001…0005` | 0.2, 0.3 |
| Flag files by validation findings | `REQ-VAL-0007` (existing) | 0.3 |
| Send test data to products as stored, non-conformant content included | `REQ-SVC-0007` | 0.5 |
| Serve query/retrieve from an application's own database | `REQ-SVC-0003…0006` (existing) | 0.5 |
| Media-ready export | `REQ-PARSE-0015` DICOMDIR writing | 0.5 |
| Image preview | codecs (0.6) | 0.6 |

## Milestones

### 0.1 — Read anything uncompressed
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/1) · **Status: done** (closed 2026-11-04)

**Theme:** a parser that handles real-world uncompressed files correctly, fast, and without panics.

**Scope**
- `dcmkit::dictionary`: data elements, repeating groups, File Meta/Directory elements, and the UID
  registry generated from the **vendored, edition-pinned PS3.6 DocBook XML** (`REQ-DICT-*`).
- Transfer syntaxes: Implicit VR Little Endian, Explicit VR Big Endian (read-only until 0.2, legacy),
  Deflated Explicit VR Little Endian; data-set decoding driven by (0002,0010)
  (`REQ-ENC-0004/0005/0010`, `REQ-PARSE-0004`).
- Sequences and items with defined and undefined length, nested data sets, UN-with-undefined-length
  (`REQ-ENC-0006/0007/0011`, `REQ-OBJ-0009`).
- Encapsulated pixel data parsed as offset table + fragments (`REQ-ENC-0008`, `REQ-OBJ-0010`).
- Typed value access: numeric VRs, multi-valued strings, DS/IS, DA/TM/DT, PN; Specific Character
  Set for ISO_IR 6/100/192 (`REQ-OBJ-0002…0007`).
- Streaming element reader; lenient odd-length values; raw data sets without a Part-10 header;
  errors carry byte offsets (`REQ-PARSE-0005/0006/0007`, `REQ-ENC-0009`).
- Zero-copy values (#10); parser fuzz target (#4); CI hardening (#2, #3, #7).
- Conformance corpus: source decision + CI harness; `dcmkit dump` parity with DCMTK.
- `dcmkit dump`: all supported transfer syntaxes, nested sequences, dictionary names (`REQ-TOOL-0002`).
- For the driving use cases: recovering read with located diagnostics, deferred reading of bulk
  values, and data-set rendering as a library API that `dcmkit dump` uses (`REQ-PARSE-0012/0013`,
  `REQ-OBJ-0012`); the DICOM JSON Model as its stable machine-readable form, also as
  `dcmkit dump --format json` (`REQ-OBJ-0013`).

**Exit criteria**
- Every uncompressed file in the corpus parses; `dcmkit dump` output matches DCMTK's `dcmdump`
  (after normalization) on that corpus.
- A recovering read of a conformant corpus file truncated or corrupted at a random offset returns
  the data set up to the defect and a diagnostic located at it (property-tested).
- Fuzz smoke run on the parser is clean; no `unwrap`/`panic` reachable from input.
- Coverage gate active and ratcheted at least once.

### 0.2 — Write and round-trip
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/2) · **Status: done** (closed 2026-12-09)

**Theme:** the library is a producer as well as a consumer; round-trips are byte-exact.

**Scope**
- Encoding of Implicit VR LE, sequences (defined/undefined), value padding per VR, deflate
  (`REQ-ENC-0012…0015`).
- Part-10 writer with correct File Meta Information (`REQ-PARSE-0008`); byte-exact round-trip
  (`REQ-PARSE-0009`); transcoding among uncompressed transfer syntaxes incl. byte-order conversion
  of binary VRs (`REQ-PARSE-0010`), which makes the retired Explicit VR Big Endian a write target
  (`REQ-ENC-0016`).
- `Dataset` mutation/builder API with typed setters (`REQ-OBJ-0011`); UID generation
  (`REQ-CORE-0004`); ISO 2022 multi-character-set support (`REQ-OBJ-0008`).
- `dcmkit conv` CLI (`REQ-TOOL-0003`).
- Docs: mdBook guide with the read/write chapters, built in CI and published to GitHub Pages
  with the API docs (#216); deploying the WASM tools there (#6) moved to 0.7.
- DICOM JSON Model decoding (`REQ-OBJ-0015`); DICOMDIR directory model (`REQ-OBJ-0014`);
  minimal-change value edit (`REQ-PARSE-0014`).

**Exit criteria**
- Read→write in the same transfer syntax reproduces the original bytes for conformant corpus files
  (property-tested).
- DCMTK and pydicom read every file we write; transcoded files validate against the originals.
- Data set → JSON Model → data set is lossless over the corpus (property-tested).
- Editing one value of a corpus file changes only that value and the lengths enclosing it, also
  for inputs with non-conformant encodings (property-tested).

### 0.3 — Validate and de-identify
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/3) · **Status: done** (closed 2026-12-15)

**Theme:** the file-side verification tool, and de-identification that keeps test data intact.

**Scope**
- IOD/module/attribute tables generated from vendored PS3.3; SOP Class → IOD mapping from PS3.4
  (`REQ-VAL-0001/0002`).
- Validator: attribute types 1/1C/2/2C/3, VR/VM against the dictionary, per-VR value format rules,
  enumerated values; structured findings with rule id, severity, tag path, and citation
  (`REQ-VAL-0003…0007`).
- `dcmkit validate` with human and JSON output (`REQ-TOOL-0004`).
- De-identification: profile tables generated from vendored PS3.15, the Basic Profile with its
  attribute-level options, consistent replacement through a replaceable mapping, the method
  recorded in the data set, and defect preservation through the minimal-change edit
  (`REQ-DEID-0001…0005`).

**Exit criteria**
- The known-bad corpus is flagged with the expected findings; zero false positives on the
  known-good corpus.
- Every validation rule is itself traced to the PS3.3/PS3.5 clause it enforces.
- De-identified corpus files contain no original value of an attribute the selected profile
  removes or replaces, keep every relationship between instances, and keep every defect outside
  the changed attributes.

### 0.4 — Network foundation
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/4) · **Status: done** (closed 2026-12-17)

**Theme:** a correct, async DICOM Upper Layer.

**Scope**
- `dcmkit::net`: PDU codec, association negotiation items, UL state machine with ARTIM timer,
  DIMSE-C message codec, PDV fragmentation/reassembly, tokio-based association handling
  (`REQ-NET-0001…0006`).
- Verification SOP Class (C-ECHO) SCU and SCP (`REQ-SVC-0001`); `dcmkit echo`, and C-ECHO in
  `dcmkit listen` (`REQ-TOOL-0005`).
- Interop CI stage against DCMTK and pynetdicom (#5). Async traits as decided in
  [ADR 0007](decisions/0007-async-traits.md).

**Exit criteria**
- C-ECHO succeeds in both directions against DCMTK and pynetdicom in CI.
- Reject, abort, release-collision, and ARTIM-timeout paths have tests driven by the state table.

### 0.5 — Storage services (MVP)
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/5)

**Theme:** the storage workflow, end to end, extensible by trait.

**Scope**
- `dcmkit::services`: Storage (C-STORE), Query/Retrieve (C-FIND, C-MOVE, C-GET) SCU and SCP with
  the standard information models; SCP behavior as async traits with default implementations;
  association-acceptance and presentation-context policies as hooks (`REQ-SVC-0002…0006`).
- `dcmkit store`, `find`, `move`, `get`, Storage SCP in `dcmkit listen`; `dcmkit probe`
  (`REQ-TOOL-0006/0007`).
- Storage SCU sends stored data sets unchanged (`REQ-SVC-0007`); DICOMDIR writing
  (`REQ-PARSE-0015`).

**Exit criteria**
- Store / find / move / get interoperate with DCMTK and Orthanc in CI, both roles.
- A custom C-STORE handler (e.g. write-to-directory with a rename policy) is a few lines and is
  the worked example in the guide.
- A non-conformant corpus file sent as stored arrives at the receiving SCP with a byte-identical
  data set.
- DCMTK reads the DICOMDIRs we write, and our directory model reports no diagnostics for them.
- `dcmkit` and `dcmkit-cli` are on crates.io, laid out as ADR 0009 decides, and the GitHub release
  carries prebuilt `dcmkit` binaries.

### 0.6 — Pixel data and codecs
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/6)

**Theme:** images, not just bytes.

**Scope**
- `dcmkit::codecs` ([ADR 0008](decisions/0008-codec-strategy.md),
  [ADR 0009](decisions/0009-one-library-crate.md),
  [ADR 0013](decisions/0013-jpeg-2000-of-our-own.md)): the pixel description of the
  Image Pixel Module, frames of native Pixel Data (loaded or deferred), samples and planes
  (`REQ-CODEC-0001…0003`); frame boundaries from the Extended Offset Table (`REQ-OBJ-0010`).
- A public codec interface with a registry by transfer syntax (`REQ-CODEC-0004`). Decoding of
  RLE, JPEG (Baseline, Extended 12-bit, Lossless), JPEG-LS, JPEG 2000 with HTJ2K, JPEG XL, and
  Deflated Image Frame; encoding of RLE, JPEG Lossless SV1, JPEG-LS lossless, JPEG 2000
  lossless and JPEG Baseline (`REQ-CODEC-0005…0010`). All are our own but JPEG
  XL and Deflate, which come from pure-Rust crates (JPEG 2000 too, until our decoder replaces it);
  no C, and every codec builds for WASM.
- Compressed transcoding and `dcmkit conv` to and from compressed syntaxes (`REQ-CODEC-0011`,
  `REQ-TOOL-0003`).
- Transcoding while sending, as the caller opts in: the Storage SCU and
  `dcmkit store --transfer-syntaxes` (`REQ-SVC-0008`, `REQ-TOOL-0012`).
- `dcmkit encapsulate`: a JPEG image into a DICOM file without re-encoding (`REQ-CODEC-0013`,
  `REQ-TOOL-0010`).
- Rendering a frame for display (Modality LUT, VOI LUT or window, palette, YBR) and
  `dcmkit render` to PNG, for the image preview use case (`REQ-CODEC-0012`, `REQ-TOOL-0011`).

**Exit criteria**
- The codec corpus decodes exactly as DCMTK or GDCM decode it for every lossless transfer
  syntax, and within the tolerance stated per syntax for lossy ones.
- What we encode, DCMTK, GDCM and pydicom decode back to the same samples (lossless syntaxes).
- `dcmkit encapsulate` output passes `dcmkit validate`.
- The fuzz target for codestreams runs clean; `dcmkit` with every codec builds for
  wasm32-unknown-unknown.

### 0.7 — Browser tools, phase 1
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/7)

**Theme:** client-side, PHI never leaves the machine.

**Scope** ([ADR 0010](decisions/0010-browser-tools.md))
- `dcmkit deidentify`: the library's de-identification as a command, for many files at once
  (`REQ-TOOL-0013`), and the yardstick for its browser page.
- `dcmkit-wasm`: the library bound to JavaScript with `wasm-bindgen`, unpublished for now.
- `web/`: one React and TypeScript app at `/tools/` on GitHub Pages, with a page each for the dump,
  validation, JPEG to DICOM, the image preview and de-identification
  (`REQ-WEB-0001…0003`, `REQ-WEB-0006/0007`). Files are read and processed in a Web Worker.
- Nothing of a file leaves the machine: a Content Security Policy that binds the worker too, and
  tests that hold it (`REQ-WEB-0004`).

**Exit criteria**
- The tools are deployed on GitHub Pages.
- The corpus passes in the browser with results identical to the native tools (`REQ-WEB-0005`).
- With the page loaded and the network cut, every tool works; no request carries anything of a file.

### 0.8 — Harden and polish
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/8)

**Theme:** the last pre-1.0 pass.

Criterion benchmarks with regression tracking; committed fuzz corpus; Miri on all `unsafe`;
public-API review (naming, `#[non_exhaustive]`, error types, feature flags); mdBook guide complete;
draft Conformance Statement; Storage Commitment and MPPS if MVP users need them. Exit: coverage at
target, every `unsafe` reviewed, API audit signed off.

### 1.0 — Stable
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/9)

See [Definitions](#10). Ships when the 0.8 exit criteria hold and the API audit finds nothing
left to break.

## Backlog
[GitHub milestone](https://github.com/RobertHabrich/dcmkit/milestone/10)

Not a version: refinements of shipped features (deeper validation rules, de-identification
options, parser and CLI extras) that no exit criterion or driving use case needs yet. Every open
issue has a milestone; one that fits no version's theme goes here. An issue moves into a numbered
milestone when a use case or the roadmap needs it. Backlog is picked after every numbered
milestone.

## Deferred beyond 1.0
`dcmkit-ffi` (C ABI) — added when C++ interop is actually needed. Browser tools phase 2 (local
backend driving real associations from the browser). DICOM over TLS (`REQ-NET-0007`) lands when
the first network user needs it, no later than 1.0 if that user exists.
