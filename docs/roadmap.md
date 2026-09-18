# Roadmap — 0.x → MVP → 1.0

The path from the current vertical slice to a stable release. Each milestone has a **theme**, a
**scope**, and **exit criteria**; the exit criteria are the definition of "the milestone is done",
not the issue list. Milestones map 1:1 to GitHub milestones; the work inside each is decomposed
into issues (one task = one branch = one PR, see
[process/requirements-and-tasks.md](process/requirements-and-tasks.md)). Behavioral scope is
anchored in `spec/` requirements; this document is the narrative on top of them.

**Cadence:** milestones are sized in tasks, not dates. A milestone ships when its exit criteria
hold on `main`, and is tagged `vX.Y.0`.

**Versioning:** every workspace crate carries the same version (lockstep) until 1.0. Pre-1.0
releases may break the public API; each break is called out in the changelog.

**Detail policy:** the next two milestones are fully decomposed into issues with requirements; the
following three (through MVP) have one epic issue each plus `draft` requirements for the
load-bearing behaviors; everything after MVP is narrative only and is decomposed when it comes
into range.

## Where we are (0.0)

Landed: workspace, CI, and the requirement→test traceability gate; a vertical slice that reads
Part-10 **Explicit VR Little Endian** files end-to-end (`dicom-core`, `dicom-encoding`,
`dicom-object`, `dicom-parser`, `tools/dcmdump`) with defined lengths only, owned values, no
dictionary, no sequences, no typed values, and no writer. Eight traced requirements.

## Definitions

### MVP = 0.5
> A Rust developer can replace DCMTK for the storage workflow.

Concretely: read and write every **uncompressed** transfer syntax; validate files against their
IOD; run **C-ECHO / C-STORE / C-FIND / C-MOVE / C-GET** as SCU and SCP on tokio, with SCP behavior
supplied through async traits (the `DcmScu` extensibility fix) and batteries-included defaults;
and drive each of those from a CLI (`dcmdump`, `dcmconv`, `dcmvalidate`, `echoscu/scp`,
`storescu/scp`, `findscu`, `movescu`, plus an association probe). Pixel data is accessible as
raw frames/fragments only — no codecs. No browser tools. The API is still pre-1.0.

Pillar coverage at MVP: **library** usable for file + network; **verification tools** usable for
files (validator) and for peers (echo/probe/interop tests); **utility tools** native-only.

### 1.0
MVP plus **codecs** (0.6) and **browser tools phase 1** (0.7), hardened (0.8), and:

- **API stability:** the public API of every library crate (`crates/*`) is semver-stable; the
  workspace version is 1.0.0 for all of them. Tools and web apps are versioned with the workspace
  but make no API promise.
- **Conformance:** a published Conformance Statement (PS3.2) listing supported SOP classes, transfer
  syntaxes, roles, and negotiation behavior — generated from the same tables the code uses.
- **Assurance in CI:** conformance corpus, interop stage against reference peers, fuzz smoke, Miri
  on `unsafe`, coverage at its ratcheted target.
- **Documentation:** every public item documented; an mdBook guide covering read/write, validate,
  SCU/SCP with custom handlers, and the browser tools.

## Milestones

### 0.1 — Read anything uncompressed
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/1)

**Theme:** a parser that handles real-world uncompressed files correctly, fast, and without panics.

**Scope**
- `dicom-dictionary`: data elements, repeating groups, File Meta/Directory elements, and the UID
  registry generated from the **vendored, edition-pinned PS3.6 DocBook XML** (`REQ-DICT-*`).
- Transfer syntaxes: Implicit VR Little Endian, Explicit VR Big Endian (read-only, legacy),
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
- Conformance corpus: source decision + CI harness; `dcmdump` parity with DCMTK.
- `dcmdump`: all supported transfer syntaxes, nested sequences, dictionary names (`REQ-TOOL-0002`).

**Exit criteria**
- Every uncompressed file in the corpus parses; `dcmdump` output matches DCMTK's `dcmdump`
  (after normalization) on that corpus.
- Fuzz smoke run on the parser is clean; no `unwrap`/`panic` reachable from input.
- Coverage gate active and ratcheted at least once.

### 0.2 — Write and round-trip
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/2)

**Theme:** the library is a producer as well as a consumer; round-trips are byte-exact.

**Scope**
- Encoding of Implicit VR LE, sequences (defined/undefined), value padding per VR, deflate
  (`REQ-ENC-0012…0015`).
- Part-10 writer with correct File Meta Information (`REQ-PARSE-0008`); byte-exact round-trip
  (`REQ-PARSE-0009`); transcoding among uncompressed transfer syntaxes incl. byte-order conversion
  of binary VRs (`REQ-PARSE-0010`).
- `Dataset` mutation/builder API with typed setters (`REQ-OBJ-0011`); UID generation
  (`REQ-CORE-0004`); ISO 2022 multi-character-set support (`REQ-OBJ-0008`).
- `dcmconv` CLI (`REQ-TOOL-0003`).
- Docs: mdBook skeleton with the read/write guide; docs CI stage + Pages (#6).

**Exit criteria**
- Read→write in the same transfer syntax reproduces the original bytes for conformant corpus files
  (property-tested).
- DCMTK and pydicom read every file we write; transcoded files validate against the originals.

### 0.3 — Validate
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/3)

**Theme:** the file-side verification tool.

**Scope**
- IOD/module/attribute tables generated from vendored PS3.3; SOP Class → IOD mapping from PS3.4
  (`REQ-VAL-0001/0002`).
- Validator: attribute types 1/1C/2/2C/3, VR/VM against the dictionary, per-VR value format rules,
  enumerated values; structured findings with rule id, severity, tag path, and citation
  (`REQ-VAL-0003…0007`).
- `dcmvalidate` CLI with human and JSON output (`REQ-TOOL-0004`).

**Exit criteria**
- The known-bad corpus is flagged with the expected findings; zero false positives on the
  known-good corpus.
- Every validation rule is itself traced to the PS3.3/PS3.5 clause it enforces.

### 0.4 — Network foundation
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/4)

**Theme:** a correct, async DICOM Upper Layer.

**Scope**
- `dicom-net`: PDU codec, association negotiation items, UL state machine with ARTIM timer,
  DIMSE-C message codec, PDV fragmentation/reassembly, tokio-based association handling
  (`REQ-NET-0001…0006`).
- Verification SOP Class (C-ECHO) SCU and SCP (`REQ-SVC-0001`); `echoscu`/`echoscp`
  (`REQ-TOOL-0005`).
- Interop CI stage against DCMTK and pynetdicom (#5). Decision: async-trait strategy.

**Exit criteria**
- C-ECHO succeeds in both directions against DCMTK and pynetdicom in CI.
- Reject, abort, release-collision, and ARTIM-timeout paths have tests driven by the state table.

### 0.5 — Storage services (MVP)
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/5)

**Theme:** the storage workflow, end to end, extensible by trait.

**Scope**
- `dicom-services`: Storage (C-STORE), Query/Retrieve (C-FIND, C-MOVE, C-GET) SCU and SCP with
  the standard information models; SCP behavior as async traits with default implementations;
  association-acceptance and presentation-context policies as hooks (`REQ-SVC-0002…0006`).
- `storescu`, `storescp`, `findscu`, `movescu`; association probe tool (`REQ-TOOL-0006/0007`).

**Exit criteria**
- Store / find / move / get interoperate with DCMTK and Orthanc in CI, both roles.
- A custom C-STORE handler (e.g. write-to-directory with a rename policy) is a few lines and is
  the worked example in the guide.

### 0.6 — Pixel data and codecs
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/6)

**Theme:** images, not just bytes.

`dicom-codecs`: frame and plane access for native pixel data (photometric interpretation,
planar configuration, bits allocated/stored, multi-frame); RLE Lossless in pure Rust;
JPEG (baseline, lossless), JPEG-LS, and JPEG 2000 per the **codec strategy decision** (wrap
permissive C libraries vs pure Rust; WASM feasibility is a criterion). `jpg2dcm` and compressed
transcoding. Exit: the codec corpus decodes bit-exact against DCMTK/GDCM; `jpg2dcm` output passes
`dcmvalidate`.

### 0.7 — Browser tools, phase 1
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/7)

**Theme:** client-side, PHI never leaves the machine.

`dicom-wasm` (wasm-bindgen), `web/` React + TS apps for dump, validate, and JPEG→DICOM, heavy work
in a Web Worker, static-hosted on GitHub Pages. Exit: deployed; the corpus passes in-browser with
results identical to the native tools.

### 0.8 — Harden and polish
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/8)

**Theme:** the last pre-1.0 pass.

Criterion benchmarks with regression tracking; committed fuzz corpus; Miri on all `unsafe`;
public-API review (naming, `#[non_exhaustive]`, error types, feature flags); mdBook guide complete;
draft Conformance Statement; Storage Commitment and MPPS if MVP users need them. Exit: coverage at
target, every `unsafe` reviewed, API audit signed off.

### 1.0 — Stable
[GitHub milestone](https://github.com/RobertHabrich/dicom/milestone/9)

See [Definitions](#10). Ships when the 0.8 exit criteria hold and the API audit finds nothing
left to break.

## Deferred beyond 1.0
`dicom-ffi` (C ABI) — added when C++ interop is actually needed. Browser tools phase 2 (local
backend driving real associations from the browser). DICOM over TLS (`REQ-NET-0007`) lands when
the first network user needs it, no later than 1.0 if that user exists.
