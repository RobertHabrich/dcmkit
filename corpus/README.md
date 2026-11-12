# Conformance corpus

Real DICOM files from public sample sets, used to check the library against what exists in the
wild. The decision behind it — which sources, on what terms, how files are distributed — is
[ADR 0001](../docs/decisions/0001-conformance-corpus.md). This directory holds the manifest and
the harness; the files themselves are never committed.

## Running it

```sh
cargo xtask corpus fetch              # download what is missing (~510 MB the first time)
cargo xtask corpus test               # parse checks, byte-exact round trips, transcoding, recovering reads, JSON
cargo xtask corpus test --parity      # plus dcmdump parity with DCMTK
cargo xtask corpus test wg04/REF      # only files whose id contains "wg04/REF"
cargo xtask corpus test charset       # ... or that list the feature "charset"
cargo xtask corpus test --report      # print what each file actually did, warnings counted; never fails
```

- **Cache:** files are stored by SHA-256 under `target/corpus/`, or `$CORPUS_DIR` if set.
  `fetch` needs `curl` and `tar` on the PATH (both ship with Linux, macOS and Windows 10+).
- **DCMTK:** `--parity` runs `dcmdump` from the PATH, or `$DCMTK_DCMDUMP`. Expectations are
  calibrated against **DCMTK 3.7.0**, the official OFFIS build that CI uses, with the public
  data dictionary only — no private dictionary, which the library does not have either (a
  private dictionary makes DCMTK parse some private elements as sequences). The Windows build
  has exactly that built in; on Linux, set `DCMDICTPATH` to its `share/dcmtk-3.7.0/dicom.dic`.
  Another version or dictionary may print differently.

## The manifest

[`manifest.toml`](manifest.toml) lists every file, grouped by source. Each source is pinned to
an immutable revision and records the publisher's terms. Each file has:

| Field | Meaning |
|---|---|
| `id` | `<source>/<path>`, unique; used in every report |
| `path` | within the source; a `.zst` path is zstd-compressed upstream and unpacked on fetch; for an archive source, the archive member |
| `sha256` | of the file as tested, after unpacking; the same content is listed only once |
| `class` | `good` — conformant, every harness should succeed; `bad` — knowingly non-conformant |
| `read` | `"part10"` (the default) — strict `read_file`; `"raw"` — no Part-10 header: read with `ReadOptions::allow_raw`, the encoding inferred (REQ-PARSE-0007) |
| `transfer_syntax` | keyword (PS3.6 Table A-1) the file must declare; required when it parses |
| `features` | free-form tags for selecting subsets |
| `note` | why the file is here, or what is wrong with it |
| `expect.parse` | `"ok"`, or `{ error = "<variant path>", issue = N }` |
| `expect.dump` | `"parity"`, or `{ skip = "why", issue = N }`; absent for files that do not parse |
| `expect.roundtrip` | `"exact"`, or `{ skip = "why", issue = N }`; absent for files that do not parse |
| `expect.json` | absent — the DICOM JSON Model trip is exact; `{ lossy = "why" }` — it holds but for values the lenient encoding loses; `{ skip = "why", issue = N }` — decoding fails on such a value; absent for files that do not parse |

Rules the harness enforces on the manifest itself: unknown keys are errors; a `good` file that
fails to parse must reference the issue tracking it; every skip says why; a `read = "raw"` file
has no `roundtrip` expectation, since there is no Part-10 header to reproduce. A raw file must
also be rejected by strict `read_file`, and, when it parses, read as a bare data set. A skip is checked
anyway: when parity or the round trip starts to hold, the run fails until the skip is replaced
with `"parity"` or `"exact"`.

Error names are the variant path of `dicom_parser::ParseError`, down through any error it wraps:
`MissingMagic`, `UnrecognizedEncoding`, `Token.UnexpectedItem`, `Token.Decode.UnexpectedEof`.

Categories by transfer syntax and codec are not stored: they follow from `transfer_syntax`, and
the harness checks that each file really declares it. Under an encapsulated transfer syntax, a
good file's Pixel Data must read as fragments.

### Adding a file

1. Add the entry with `class`, `transfer_syntax` and `expect.parse = "ok"`, and its SHA-256
   (`sha256sum`, after unpacking a `.zst`).
2. `cargo xtask corpus fetch <id>` — the hash check confirms the pin.
3. `cargo xtask corpus test --parity --report <id>` shows what the file actually does; set
   `expect` from it, and class the file `bad` (with a `note`) if the difference is the file's
   fault.

## Byte-exact round trip

`roundtrip = "exact"` means: read, then written back with `WriteOptions::pass_through()` in the
transfer syntax it was read in, the file reproduces its bytes (REQ-PARSE-0009). Pass-through
keeps what reading records: the File Preamble, the implementation identity, and the length form
of every sequence and item. Under Deflated Explicit VR Little Endian the compressed stream is the
compressor's choice, so everything up to the data set must match and the data set must match
once inflated.

Every good file round-trips exactly but three, all in Explicit VR Big Endian, whose File Meta
Information the writer computes otherwise: two whose Media Storage SOP Instance UID is not their
data set's, and one whose File Meta Information Version is `00H 00H`. The other skips are bad
files, which the writer writes conformantly and so not byte for byte.

## Transcoding

Every file listed `roundtrip = "exact"` in one of the four uncompressed transfer syntaxes (Implicit
and Explicit VR Little Endian, Explicit VR Big Endian, Deflated Explicit VR Little Endian) is also
taken with `transcode` and `WriteOptions::pass_through()` to each of the other three and back
(REQ-PARSE-0010). No manifest field: every eligible file must pass.

- The baseline is the file transcoded to its own syntax, which recomputes any data-set Group
  Length. It must be the original, or differ from it in the values of wrong Group Lengths and
  nothing else. A wrong one cannot come back as it was: every run lists these files with each Group
  Length corrected, so that none passes silently.
- A file in Implicit VR, and a trip that does not go through Implicit VR, must reproduce the
  baseline byte for byte, a deflated data set compared inflated.
- An explicit-VR file through Implicit VR must keep tags, order and value bytes at every depth, and
  be byte-identical from the second trip on. A VR may change only to what the reader assigns with
  none to go on (`implicit_vr`). Coming out of Implicit VR into an explicit syntax, it may also take
  one of `transcode`'s two refinements: SS for a dictionary `US or SS` by the nearest enclosing Pixel
  Representation, and the long-form VR a multi-VR entry lists for a value over 65534 bytes.
- A file holding a Directory Record Sequence, or whose File Meta Information names the Media
  Storage Directory Storage SOP Class, must be refused any other syntax: its offsets are byte
  offsets.
- Group Lengths are measured, not taken from the writer: a walk over the token reader's offsets
  finds what the rest of each group takes at its depth, in the frame's byte order. The baseline and
  each output must be right by it, and a Group Length may differ from the original's only where
  the same walk finds the original's wrong; anything else fails the run, so the list cannot grow
  unnoticed.

## Recovering reads of damaged copies

Every good Part-10 file whose data set is not deflated is also cut short at four offsets in its
data set and, separately, has one byte damaged at four others — offsets drawn from its SHA-256,
so the same on every run — and each copy is read with `read_file_recovering` (REQ-PARSE-0012).
A copy cut short must read up to the cut, with one diagnostic, located at the cut, unless the
cut falls between two top-level elements, which leaves a shorter conformant file. A damaged copy
must keep every top-level element before the damaged one, find no defect before it, and agree
with `read_file`: no diagnostic if that reads it, and the first diagnostic of that one's error
if not. A deflated data set is inflated as a whole before it is read, so it is not read in part
and is left out. No manifest field: every eligible file must pass.

## DICOM JSON Model

Every file that parses is also encoded as the DICOM JSON Model (REQ-OBJ-0013), leniently, as
`dcmdump --format json` prints it, and decoded back (REQ-OBJ-0015). The encoding must succeed
and give a JSON object; the decoded data set must hold the same elements — the same tags and
VRs (a UN read as a sequence comes back as SQ), and the values as the model carries them: string
values without padding, AE and CS without leading spaces, DS and IS numbers by their digits, PN
without empty groups at the end, FL and FD bit for bit but for which NaN, everything else byte for
byte — and encode to the same text again.

Some values the lenient encoding cannot carry: text that does not decode in its character set
(written with U+FFFD, or text with escape sequences under a Specific Character Set that is not
all ISO 2022 terms, read as ASCII), a binary value of partial length, a value
of a kind its VR cannot hold. A file with such an element states it in `expect.json`:
`{ lossy = "why" }` when the trip holds but for those values, which are not compared;
`{ skip = "why" }` when decoding fails on one (U+FFFD that the declared character set cannot
encode) — the trip is then checked again without them, and must hold. A file without
`expect.json` must trip exactly; an outcome other than the one listed fails the run, in either
direction, until the entry is set from `--report`, whose last column is the trip.

## dcmdump parity: normalization rules

Both listings — ours from `dicom_object::listing::Listing`, as `dcmdump` prints it but with text
`undecoded()` (as stored, read as UTF-8, as DCMTK prints it without `+U8`), DCMTK's from
`dcmdump -q +L -Un` — are reduced to records of *(path, tag, VR, body)*, where the path names the
enclosing sequence items and the body is a value's length and, for textual VRs, its text; a
sequence's item count; or encapsulated
Pixel Data's fragment count, total bytes and offset-table entries. Records are compared in order;
the first difference is reported with both sides.

What is ignored, because it is presentation rather than content:

- The keyword columns of both listings: DCMTK's dictionary is of another edition, and names
  private tags from its private dictionary where ours marks them `<private>`. Our fragment list
  (`> offset table`, `> fragment N` lines), which the summary on the Pixel Data line states.
- DCMTK's section headers, `# Used TransferSyntax`, and the `#  offset=$…` comments it prints
  inside a DICOMDIR; its VM column; its item and delimitation lines, whose
  information is in the item count; defined versus undefined lengths of sequences and items.
- File Meta Information Group Length (0002,0000), which our listing omits: it describes the
  encoding, which reading consumes.
- Trailing spaces and NULs of text values, which the tools trim differently, and CRs; a text
  value spanning several lines (both tools print CR/LF as they are) is joined back into one.
- Binary values are compared by length only; neither tool's rendering of numbers is compared.
- Case of hexadecimal tags.

Where the two may name a VR differently for the same bytes:

- DCMTK's internal VRs: `XS` matches US or SS, `OX` OB or OW, `??` (no VR known) UN, `UP` (its
  "unsigned pointer" in a DICOMDIR) UL, and `LT` for LUT Data matches US or OW where the
  dictionary does not list LT for the element.
- An element the dictionary gives several VRs ("US or SS") may resolve to either under Implicit
  VR: DCMTK decides from other elements, we take the first.
- A private element we read as UN under Implicit VR may be typed by DCMTK's private dictionary.

In each of these the length must still agree.

**Only for `bad` files**, because they exist to allow for DCMTK *repairing* non-conformant
data as it loads it; in a `good` file they are reported as differences:

- DCMTK pads an odd-length value (PS3.5 §7.1.1) or fragment to even length.
- DCMTK removes spaces from inside a UID (PS3.5 §9.1).
