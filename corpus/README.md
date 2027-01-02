# Conformance corpus

Real DICOM files from public sample sets, used to check the library against what exists in the
wild. The decision behind it — which sources, on what terms, how files are distributed — is
[ADR 0001](../docs/decisions/0001-conformance-corpus.md). This directory holds the manifest and
the harness; the files themselves are never committed.

## Running it

```sh
cargo xtask corpus fetch              # download what is missing (~510 MB the first time)
cargo xtask corpus test               # parse checks, byte-exact round trips, transcoding, recovering reads, JSON, edits, de-identification, validation categories, pixel data, `dcmkit dump --raw`
cargo xtask corpus test --parity      # plus parity with DCMTK: `dcmkit dump`, text as stored and decoded, and the DICOM JSON Model
cargo xtask corpus test --interop     # plus DCMTK and pydicom reading every file the run writes
cargo xtask corpus test --dciodvfy    # plus the validator's value-format, enumerated-value, VR/VM and Pixel Data findings against dciodvfy
cargo xtask corpus test wg04/REF      # only files whose id contains "wg04/REF"
cargo xtask corpus test charset       # ... or that list the feature "charset"
cargo xtask corpus test --report      # print what each file actually did, warnings counted; never fails
cargo xtask corpus test --only parse,json   # only those checks (see "Choosing checks")
cargo xtask corpus net                # C-ECHO and dcmkit probe against DCMTK and pynetdicom (no corpus file needed)
```

The same harness runs on a collection of your own files outside the repository: see
[A local collection](#a-local-collection).

- **Cache:** files are stored by SHA-256 under `target/corpus/`, or `$CORPUS_DIR` if set.
  `fetch` needs `curl` and `tar` on the PATH (both ship with Linux, macOS and Windows 10+).
- **Build:** `cargo xtask corpus` builds the harness in the `harness` profile of the workspace
  `Cargo.toml`, into `target/harness/`: `dev` with our own crates optimized too, several times
  faster over the corpus, and with debug assertions and overflow checks kept on, so that the run
  still trips what a debug build trips (#496).
- **DCMTK:** `--parity` runs `dcmdump` from the PATH, or `$DCMTK_DCMDUMP`, as it is and with
  `+U8`, which needs a build with character set conversion (`char-conv` in `dcmdump --version`).
  Expectations are calibrated against **DCMTK 3.7.0**, the official OFFIS build that CI uses, with the public
  data dictionary only — no private dictionary, which the library does not have either (a
  private dictionary makes DCMTK parse some private elements as sequences). The Windows build
  has exactly that built in; on Linux, set `DCMDICTPATH` to its `share/dcmtk-3.7.0/dicom.dic`.
  Likewise the tables of its character set conversion: built into the Windows build, read by the
  Linux build from `esdb/` and `csmapper/` under `/usr/local/share/dcmtk-3.7.0/` unless
  `DCMICONVPATH` names the directory that holds them, its `share/dcmtk-3.7.0` wherever it was
  unpacked. Without them `dcmdump +U8` refuses every file ("Cannot open character encoding").
  Another version or dictionary may print differently. `--parity` also runs `dcm2json` of the same
  DCMTK, which reads the same dictionary and tables: `$DCMTK_DCM2JSON`, else the one beside
  `$DCMTK_DCMDUMP`, else from the PATH. `cargo xtask check` passes `--parity` only where it
  finds both, and otherwise names the skipped step and where it looked.
- **dciodvfy:** `--dciodvfy` runs dicom3tools' `dciodvfy` from `$DCIODVFY`, else from the PATH,
  and is skipped with a message where it does not start; `cargo xtask check` passes it only
  where it finds it. See [Validator findings: parity with
  dciodvfy](#validator-findings-parity-with-dciodvfy).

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
| `transfer_syntax` | keyword (PS3.6 Table A-1) the file must declare, or the UID of a private one the library supports (PS3.5 §10); required when it parses |
| `features` | free-form tags for selecting subsets |
| `note` | why the file is here, or what is wrong with it |
| `reviewed` | local collections only: `false` marks a draft that `scan` wrote and nobody has reviewed ([A local collection](#a-local-collection)); absent: reviewed |
| `expect.parse` | `"ok"`, or `{ error = "<variant path>", issue = N }` |
| `expect.dump` | `"parity"`, or `{ skip = "why", issue = N }`; absent for files that do not parse |
| `expect.roundtrip` | `"exact"`, or `{ skip = "why", issue = N }`; absent for files that do not parse |
| `expect.json` | absent — the DICOM JSON Model trip is exact; `{ lossy = "why" }` — it holds but for values the lenient encoding loses; `{ skip = "why", issue = N }` — decoding fails on such a value; absent for files that do not parse |
| `expect.dcm2json` | absent — the DICOM JSON Model is at parity with DCMTK's `dcm2json` (checked under `--parity`); `{ skip = "why", issue = N }` — known not to be; absent for files that do not parse |
| `expect.validate` | absent — known-good for validation: no finding of severity warning or error, or a file the recovering read refuses; `["V0101", "V0402"]` — known-bad: the rules its findings of those severities are under, sorted, each once (see [Validation categories](#validation-categories)) |
| `expect.validate_false` | absent — no false finding; `{ rules = ["V0001"], issue = N, why = "…" }` — rules whose findings of those severities on the file are false, a fault of the validator the issue tracks; expected beside `expect.validate`'s |
| `expect.deid` | absent — the de-identification takes the file, except that a local file known not to read is then not de-identified at all (see [A local collection](#a-local-collection)); `{ refused = "Directory", why = "…", issue = N }` — both runs refuse it with this `DeidError` variant (`Directory`, `Unreadable`, `Unrepresented`, `Edit(Read)`, `Edit`, `Mapping`, `Deferred`, `NotASequence`, `Set`), for the reason given; `issue` where the refusal is a fault of the library being tracked (see [De-identification](#de-identification)) |
| `expect.fileset` | public corpus only: absent — the file is filed in its source's File-set, or taken out as the same instance as a file before it; `{ refused = "MissingKey", why = "…" }` — the File-set builder refuses it with this `InstanceError` variant (`NoFileMeta`, `NoRecordType`, `MissingKey`, `Unread`, `Conflict`, `Directory`, `Read`), for the reason given, which describes the file's structure, never its values; only on a file that parses as a Part-10 file (see [File-sets](#file-sets)) |
| `expect.pixels` | absent — every data set of the file that holds pixel data, at any depth, has a pixel description and, if native or in a transfer syntax the library has a decoder for, all its frames; `{ error = "Missing", why = "…" }` — one or more do not, each for this variant of `PixelDescriptionError` (`Missing`, `Unread`, `Value`, `SeveralPixelData`, `BitsAllocated`, `BitsStored`, `HighBit`, `SamplesPerPixel`, `TooLarge`, `NoNativeSize`), `NativeFrameError` (`Sequence`, `Truncated`) or `CodecError` (`Malformed`), for the reason given, which names the attributes at fault or the lengths; only on a file that parses (see [Pixel data](#pixel-data)) |

Two top-level tables beside the entries state what the comparison of decoded frames with DCMTK's
and GDCM's takes (under `--interop`, see [Decoded frames](#decoded-frames)):
`[decoded_tolerance.<transfer syntax keyword>]`, each with `max_abs` and `mse`, how far the decoded
samples may be from the reference decoders' for that transfer syntax; and `[decoded."<file id>"]`,
with a key `dcmtk`, `gdcm` or `ours`, for a file whose image a decoder is known not to decode as
the library does. Its value is `{ outcome = "refuses", why = "…" }` (the decoder fails; `ours` is
the library's own decoder, for which nothing is compared), or
`{ outcome = "differs", nature = "samples", max_abs = N, why = "…" }` (it decodes other samples,
whose largest absolute difference seen is N, which may not grow), or
`{ outcome = "differs", nature = "layout", why = "…" }` (its output is not samples of our shape),
or, only for a file in a lossy transfer syntax, `{ outcome = "exact", why = "…" }` (every sample is
the library's, which the tolerance does not ask for). Absent: they agree within the tolerance, and
for a lossy transfer syntax not exactly. The tolerance of a lossless transfer syntax must be
`max_abs = 0` and `mse = 0.0`; the manifest is refused otherwise.

`schema` at the top of the manifest is the version of the `expect` keys, 9 since `expect.pixels`;
the harness reads that one only. The two tables are optional additions that leave a manifest of
schema 9 valid, so they did not bump it. A local collection's manifest written before
`expect.pixels` needs the number changed, and the key on the files the check then names.

Rules the harness enforces on the manifest itself: unknown keys are errors; a `good` file that fails
to parse must reference the issue tracking it; every skip says why; a `read = "raw"` file has no
`roundtrip` expectation, since there is no Part-10 header to reproduce; an `expect.validate` list,
and an `expect.validate_false.rules` one, is not empty, is sorted, names each rule once, and names
rules of `dcmkit::validate::Rule` only; the two share no rule; and `expect.validate_false`
references its issue and says why; an `expect.deid` names a refusal of that list and says why, and
so does an `expect.fileset`, on a file that parses as a Part-10 file, and an `expect.pixels`, which
names an error of its list, on a file that parses. A raw file must also be rejected by strict
`read_file`, and, when it parses, read as a bare data set. A skip is checked anyway: when parity or
the round trip starts to hold, the run fails until the skip is replaced with `"parity"` or
`"exact"`, or, for `dcm2json`, removed.

Error names are the variant path of `dcmkit::parser::ParseError`, down through any error it wraps:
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

## Choosing checks

`--only parse,json` runs only the named checks, in both modes, for example to repeat the one a fault
was found by. The checks are `parse` (the parse expectation, the transfer syntax, the fragments),
`recover` (recovering reads of damaged copies), `edit`, `deid`, `fileset`, `pixels` (the pixel
descriptions, the native frames and the decoded ones), `render` (the [frames as
pictures](#rendered-frames)), `decoded` (with `--interop`, the decoded
frames against DCMTK's and GDCM's), `originals` (the decoded frames against the [uncompressed
originals](#uncompressed-originals), of the public corpus only), `encoded` (the [images encoded as JPEG
Baseline](#encoded-frames)), `refragment` (the [frames without an offset
table](#frames-without-an-offset-table), of the public corpus only), `transcode-images` (the [images
transcoded](#transcoded-images) to compressed transfer syntaxes and back), `json` (the DICOM JSON Model
trip and its `expect.json`), `roundtrip`, `transcode`, `validate`, `dump` (`dcmkit dump --raw`, and with `--parity` the listing
against `dcmdump`), `dcm2json` (with `--parity`) and `dciodvfy` (with `--dciodvfy`). A run of fewer
than all of them reports only those, and does not make the findings about the corpus as a whole (a
check that checked nothing, an exemption that excused no file), which only a run of every check on
every file can; so `--only` never makes the run pass or fail on those. Unknown names are an error.
In a scan it limits which expectations the drafts record (`parse` is always recorded).

## A local collection

The public corpus holds what others chose to publish and the fixtures what we designed. Files from
production systems are where the unknown failures are, and a collection of them — however many,
however odd — is checked with the same harness: same manifest schema, same checks, same report,
on a folder outside the repository. It is **manual only**: never in `cargo xtask check` or CI.

```sh
export DCMKIT_LOCAL_CORPUS=/path/to/collection
cargo xtask corpus scan --local               # draft entries for the files the manifest lacks
cargo xtask corpus test --local --unreviewed --groups   # the drafts alone, grouped
cargo xtask corpus review --local --select 'ct/**' --note 'why' --class good   # finish a group
cargo xtask corpus test --local               # check what the manifest lists: the verdict
cargo xtask corpus test --dir /other/folder --only parse,validate --jobs 4 --report
```

`--dir PATH` names the folder; `--local` takes `$DCMKIT_LOCAL_CORPUS` instead. Either makes the
run a local one: `$DCMKIT_LOCAL_CORPUS` alone does not, so setting it never changes what a plain
`cargo xtask corpus test` checks. A local run takes `--parity`, `--dciodvfy` (each file
compared, without the run's counts and the check of its exemptions), `--report`, `--readable`,
`--unreviewed`, `--groups` or `--groups-all`, `--only`,
`--jobs N` (how many files are checked at once; default: the machine's parallelism) and a filter as the
public corpus does; `--interop` is for the public corpus only, and `fetch` is not a local command.
A file is read whole into memory by the worker that checks it, and the checks hold copies of
it, so `--jobs` bounds the memory a run needs: about `N` times the largest files. A scan appends
to the manifest as it is on disk when it finishes, replacing it in one step, so a review begun
meanwhile is kept; it takes no `--parity`, `--interop`, `--dciodvfy`, `--report` or an option of `test` or
`review`.
Files are checked on threads of one process, each with its own state, so UID relations across
files, which the public corpus's de-identification run checks, are not checked in a local one;
what is checked of one file (its de-identification included) is.

**The manifest** is `manifest.toml` at the folder's root, with the schema and the entries of
[The manifest](#the-manifest), but no `[sources]`; each entry has no `source`, its `path` is
relative to the folder (no `..`), its `id` is conventionally that path, and its `sha256` is kept
and checked: a file replaced since it was reviewed is reported as changed and not checked. Two
more rules differ: an entry may carry `reviewed = false` (see below), which the public manifest
refuses, and a file known not to read (`expect.parse` an error) is not given to the
de-identification, which would only refuse it, unless its entry states the refusal
(`expect.deid`), which is then checked. Any other file the de-identification must refuse, a
DICOMDIR say, records it as a public entry does: `expect.deid = { refused = "Directory", why =
"…" }`.

**`scan`** walks the folder, any extension, in subfolders, with no regard to whether a file is a
Part-10 file, a DICOMDIR or a bare data set; it does not follow links and skips the manifest. Each
file whose path the manifest does not list is hashed; a content that is listed already, or that an
earlier file of the scan has, is reported as a duplicate and added once. For each new content it
reads the file as `read_file`, else as a bare data set, runs the checks in report mode and
**appends** a draft entry: `class` (`good` only for a Part-10 file read without a conformance
warning), the transfer syntax, `parse`, `roundtrip`, `json`, `validate`, for a file the
de-identification by the Basic Profile refuses, `deid`, and for one with an image that has no
description or not all its frames, `pixels`, as the library behaves, and `reviewed = false`. Nothing
the manifest holds is rewritten, a reviewed entry included, so running it again finds nothing to
add. Expectations that need DCMTK (`dump`, `dcm2json`) are left out; set them from a `--parity
--report` run if wanted. A file whose transfer syntax the harness cannot name is listed as not
drafted, to be written by hand.

**Review, not snapshot.** A draft records what the library does today, which may be a bug.
Review each against PS3.x: set `class`, write a `note`, file a genuine fault as an issue
(described structurally: see below) and link its entry with `issue = N`, then remove
`reviewed = false`. Every `test` lists the entries not yet reviewed, apart from the pass/fail
count; they do not fail the run.

**Review by group.** Drafts come in patterns (one scanner, one export, one fault), so a large
collection is reviewed a group at a time:

1. `scan`, as above.
2. `test --unreviewed --groups` while reviewing. **`--unreviewed`** checks the drafts alone (those
   the filter takes, if one is given); its summary and its "corpus OK" say that only drafts were
   checked, since a library change can break an entry reviewed earlier. **`--groups`** adds a
   section after the verdict that groups the drafts the run checked by the top folder of their
   path, `class`, `transfer_syntax` and the `expect` table as written (the same keys and values,
   however spaced), the largest first, each with its count, how many of its files failed, one
   example id, and the validation findings of severity warning or error its files have: the rule
   and the element path, with every sequence item index folded to `[n]` and the keyword of the
   element named (a finding about the data set as a whole names its module instead), each with
   the number of files that have it. The findings are those the run's `validate` check made, so
   `--only` without `validate` shows none; a group lists 30 findings, `--report` all of them.
   **`--groups-all`** groups every entry the run checked instead, the drafts first.
3. **`review --select GLOB --note TEXT [--class good|bad] [--force]`** once a group is reviewed. On
   every entry not yet reviewed whose `id` or `path` the glob matches, it writes `note` (and
   `class`, where given) and removes `reviewed = false`; it never touches a reviewed entry, nor
   any other key (`path` and `sha256` included). It refuses, writing nothing, if a selected entry
   has a note already (`--force` replaces it), if the glob matches no entry not yet reviewed, or if
   the result would be no valid manifest (a `good` file that does not read needs an `issue`, which
   is written by hand), or if an entry's `reviewed = false` shares its line with other keys (an
   inline table), which is left to a person. The glob matches the whole id or path: `*` any
   characters but `/`, `?` one but `/`; a `**` that is a whole segment matches any characters,
   `/` included, at the end, and `**/` any number of whole folders; any other `**` is a `*`, as in
   gitignore; everything else stands for itself. The manifest is edited in place, its layout and
   comments kept, but for a comment on the `reviewed = false` line, which goes with the line; it
   is replaced in one step as a scan does. It prints how many entries it finished.
4. A full `test`, without `--unreviewed`, is the verdict.

**`test`** prints a summary first (entries checked and failed, files by category, entries not yet
reviewed) and, under `--report`, the per-file lines after it; failures are listed with their
problems at the end, and the exit status is non-zero if there are any. A panic of the library on a
file is reported as that file's failure. The summary's category table is the public one; the
per-check summaries and the checks of the corpus as a whole are the public run's.

**`--readable`** (local runs only) adds a section **at the very end** of the output, after the
summary, the entries not yet reviewed and the failures, so that what needs attention is what is
left on the screen. Per file it gives the id, class and transfer syntax, the manifest's `note`
(for a file that needs attention), and one labeled line for each check that ran (parse,
recovering read, edit, de-identification, validate, pixel data, DICOM JSON, round trip,
transcode, and with `--parity` the DCMTK comparisons): `ok`, with what the check saw, or
`FAILED:` and what differs from the manifest's expectation. Long details are put on one line and cut. Files that fail come
first, then those not yet reviewed, then the files that passed as counts by transfer syntax.
A check that passes because the manifest records what it saw (a round-trip `skip`) reads
`ok (as recorded)`. `--report` is unchanged, line for line, and its lines stay for scripts; but it
compares nothing, so `--readable --report` prints them and then **runs the checks a second time**
(roughly doubling the run time), comparing, for the readable section, which then lists every file
that passed with its checks too. The first run decides the exit status, and its "corpus OK" can
therefore precede `FAILED` blocks that the comparing pass shows. The section is output only: it
never changes the exit status.

### Data handling

The repository is public; the collection is not. The collection and its manifest never enter the
repository (they may hold identifying paths and notes). Issues, PRs and commits describe a fault
by its structure, never by values, names or paths from a file; the fault is fixed with a small
synthetic fixture that reproduces it, which is committed and so becomes a regression test in CI
without the original file. See [docs/process/git-workflow.md](../docs/process/git-workflow.md),
"Faults found in a local collection of real files".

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
  none to go on: `implicit_vr`, or SS for a dictionary `US or SS` where the nearest enclosing Pixel
  Representation is 1, or for the LUT Descriptor of a VOI LUT and Real World Value First and Last
  Value Mapped, which PS3.3 selects otherwise (REQ-PARSE-0019).
  Coming out of Implicit VR into an explicit syntax, it may also take one of `transcode`'s two
  refinements for a value over 65534 bytes: the long-form VR a multi-VR entry lists, or UN where
  the entry lists none (PS3.5 §6.2.2).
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

## Minimal-change edits

Every Part-10 file is also edited with `edit_file` (REQ-PARSE-0014) and checked by the oracle of
`crates/dcmkit/tests/integration/parser/edit_property.rs`, which lives in
`crates/dcmkit-edit-oracle` for both to use. The oracle does not trust the editor: it walks input
and output with the token reader, works out which length fields enclose each edit — Group Lengths,
defined lengths of sequences and items — and compares the bytes; a deflated data set is compared
inflated. Each file gets six trials, their edits drawn from its SHA-256, so the same on every run:

- no edit: the file comes back byte for byte;
- an element of the data set replaced by the value it has, odd lengths and unexpected VRs and
  all: byte for byte again (a sequence or fragmented Pixel Data drawn is removed instead);
- a random edit of the data set — a replacement, removal or insertion, at any depth;
- the same on the file with non-conformant encodings injected first: an unexpected VR, an odd
  value length;
- a random edit of the File Meta Information;
- three random edits of the data set at once, injected or not as drawn: each length they share
  changes by the sum of theirs.

An edit must change the edited element and its enclosing lengths, by exactly the change in size,
and nothing else. A refusal passes only where the oracle works out that the editor must refuse,
and for the reason it must give: the element is already there, the place lies past a defect, a
Group Length to adjust is not a 4-byte UL, a length would leave its range; or, without edits,
the file does not read as a Part-10 file up to its data set (and `read_file` must reject it too).
A file the other trials do not take — no File Meta Information the oracle can lay out, or one the
editor refuses whatever the edit, both of which the no-edit trial has checked; nothing to inject
into — is counted, not failed; so are several edits whose sum the oracle cannot work out (a Group
Length to adjust is not a 4-byte UL), which are checked one by one but not made together. No
manifest field: every file must pass. The summary counts each trial's outcomes, and a run over the
whole corpus in which a trial that draws edits (all but the first two) edits no file fails, naming
the trial, so that the check cannot pass by checking nothing.

## De-identification

Every file is also de-identified through the minimal-change edit (`Deidentifier::deidentify_bytes`,
REQ-DEID-0005), in two runs across the whole corpus, each one `Deidentifier` with a mapping of its
own: by the Basic Profile, and by the Basic Profile with the Clean Structured Content Option
(PS3.15 §E.3.4), which keeps the content trees of a Content Sequence, an Acquisition Context
Sequence and a Specimen Preparation Sequence and cleans them Content Item by Content Item (a file
listed `read = "raw"` as a bare data set; one whose File Meta Information names no transfer syntax
given the one the reader infers, as for the edits). Of each output:

- the edit oracle (`changes`) finds it to be the input with only some elements removed,
  replaced or inserted and the lengths enclosing them adjusted, every other byte, defects
  included, as it was; and those elements are exactly the ones the in-memory path
  (`deidentify_file`, run after the edit with the same mapping, so the same replacements)
  changes, with the values it gives, File Meta Information included, Group Lengths aside;
- by PS3.15 Table E.1-1 and, for what it does not list, the library's own table
  (`additional_rule_for`, since #861), input and output read anew (`read_file_recovering`): no
  element whose action under the run's options is `X` remains at any depth, private elements
  included, and none whose action replaces or empties it (`U`, `Z`, `D`, `C`, or a combined code) holds its
  original value; under the option, the three sequences it cleans are gone through item by item;
- with the option, by PS3.15 Table E.3.4-1 alone (`content_rules_for`, not the cleaner's code):
  no Content Item of those trees whose concept name and Value Type the table lists with an
  action other than `K` keeps its original value — under `X` it is gone, under another action
  it is gone or its value differs; a run that keeps no Content Item the table does not list with
  its value where the Basic Profile alone, run in memory beside it as a reference, does not keep
  it fails, so that the option cannot pass untried (under the Basic Profile a Content Sequence
  is `D`: its items stay, coded and numeric values such as a SCOORD's Graphic Data with them);
- no original value of a removed or replaced attribute — of a character-string VR, UI or UN,
  4 bytes or more without padding — is a value the edit wrote, nor is left among the other values
  of the output unless a kept attribute held it too (De-identification Method and its Code
  Sequence aside, which a de-identification appends to);
- De-identification Method ends with `dcmkit: pixel data not examined`, added once, exactly where
  the output holds Pixel Data, Float Pixel Data or Double Float Pixel Data at any depth, as a walk
  of the check's own finds them (REQ-DEID-0004); `PixelDataDeclaration` finds pixel data in the
  output just there, and the same Burned In Annotation and Recognizable Visual Features in input
  and output. A run that de-identifies no file with pixel data, or none without, fails, so that
  neither case can pass untried;
- across the corpus, each UID replaced maps to one replacement and no two to the same, so that
  relationships between instances survive.

Where Content Items were removed, the items left are paired with their originals in order, by
their Relationship Type, Value Type and concept name, which no row of Table E.1-1 changes.

A refusal passes only for a file whose manifest entry states it, `expect.deid = { refused =
"<DeidError variant>", why = "…" }`, in both runs, the public corpus and a local collection alike.
In the public corpus they are the DICOMDIRs, which are rebuilt from the de-identified files
rather than de-identified (PS3.15 §E.1.1); files that reading stops in at a defect, whose rest
the edit would copy unseen; and files the edit does not take (a bare data set whose encoding does
not infer, or is no encoding of PS3.5). A refusal by another variant fails, and so does a listed
file that is de-identified, so the manifest stays current.

## Validation categories

Every file is also validated against the IOD of its SOP Class (`dcmkit::validate::validate_file`,
REQ-VAL-0002 to REQ-VAL-0009), that of its SOP Class UID (0008,0016), or of the Media Storage SOP
Class UID (0002,0002) of its File Meta Information where the data set has none, as a DICOMDIR
has none (PS3.10 §7.1): the exit criterion of roadmap 0.3, that the known-bad files are
flagged with the expected findings and the known-good ones have none.

- **What is read:** each file as `dcmkit::validate`'s corpus test
  (`tests/integration/validate/corpus.rs`) reads it, whatever its `read` mode:
  `read_file_recovering_from`, a bare data set accepted (`allow_raw`), values over 64 KiB left
  unread. A file whose strict read fails is validated too if the recovering read keeps what it read
  up to the defect; a file the recovering read refuses has no category, and an `expect.validate` or
  `expect.validate_false` on it fails the run.
- **Threshold:** a finding of severity warning or error counts; one of severity info (an
  unverified condition, a known tag encoded as UN, text under a character set the library does
  not decode) does not, as in the lists of that test.
- **Known-good**, no `expect.validate`: no finding counts. One that does is a false positive
  and fails the run.
- **Known-bad**, `expect.validate = [...]`: the rules of the findings that count must be exactly
  the ones listed. A rule appearing or going fails the run until the manifest is changed: a
  change of expectation is a reviewed change of the manifest.
- **Tracked false findings**, `expect.validate_false`: where a known fault of the validator,
  tracked by an issue, makes findings on a file that are wrong, their rules are listed apart
  from the genuine ones, with the issue and why. The rules of the findings that count must be
  exactly those of both keys; when the fault is fixed and its findings go, the run fails, saying
  so, until they are removed. A file whose findings are all tracked false ones is known-good but
  for them, and counted apart. Today no file has any.

`--report` prints each file's rules as the keys are written: `VALIDATE <id> validate = [...]`,
with `; validate_false.rules = [...] (#N)` for the found rules the entry lists as false;
`good but for tracked false findings: ...`; `good`; or `not read: why`.

The category is a file's, and independent of its `class`, which is about reading: a good file
may be a fragment that is no complete instance of its IOD, and a bad one may validate cleanly.
The summary counts the known-good, known-bad, known-good-but-for-tracked-false-findings (with
their issues) and unread files, and the files under each rule; a
run over the whole corpus with no known-good or no known-bad file fails, so that neither category
is checked by nothing.

The lists of `dcmkit::validate`'s corpus test (`corpus-vr-vm.tsv`, `corpus-values.tsv`,
`corpus-enums.tsv`) stay: they vouch for each VR, VM, value-format and enumerated-value finding,
element by element, each with the reason it is right. This gate is file by file, over every rule,
the presence rules (V01xx) and the IOD lookup (V00xx) included, which no list vouches for.

## Pixel data

Every data set of a file that parses, the items of its sequences at any depth included, that holds
Pixel Data, Float Pixel Data or Double Float Pixel Data is given to
`dcmkit::codecs::PixelDescription::of` (REQ-CODEC-0001), which describes it from its own
attributes: an icon apart from the image it is of. If it was not read as fragments, its frames are
read as well, with `dcmkit::codecs::NativeFrames` (REQ-CODEC-0002). If it was, and the library has a
decoder for the transfer syntax of the file, they are decoded, with `dcmkit::codecs::ImageFrames`
(REQ-CODEC-0005); an image without a decoder is skipped, and counted.

- Each must have a description, and each native or decoded one all its frames, unless the file's entry states
  the error, `expect.pixels = { error = "<variant>", why = "…" }`, a variant of
  `PixelDescriptionError`, `NativeFrameError`, `FrameError` or `CodecError`. A failure that is not stated fails
  the run, and so does an entry whose file has no such failure any more, or no pixel data.
- The key names one variant. Where several images of a file fail, each must fail with that one; one
  that fails otherwise fails the run, so that it is not hidden behind the other. A file whose images
  fail in different ways therefore cannot be stated, and `scan` drafts the first. No file of the
  public corpus is one.
- The key does not say which images, or how many. The limit of that: an image that starts or stops
  failing with the stated variant, beside another that fails with it, is not noticed.
- The output names each image that fails, `data set` or `item (0088,0200)[0]`, with the variant and
  the error's text; `--report` prints a line per file, `PIXELS <id>`, with how many images are
  described, how many are native, how many are encapsulated and decoded, the frames of both, how
  many are skipped, and the bytes after the last frame.
- In the public corpus the files stated are ACR-NEMA data sets and damaged files without Samples per
  Pixel and Photometric Interpretation; one file without Samples per Pixel alone, and one whose
  icon lacks it, the image itself being described; compressed images whose Bits Allocated is not a
  multiple of 8; and one whose Number of Frames is no number. Some have the class `good`, which is
  about reading.
- Every frame of a native image is taken from the file read into memory, and from the file read a
  second time with every value above 64 bytes left unread. The two must be equal, and be the bits of
  the whole value at the place the attributes give, which the check works out and compares by
  itself. Pixel data above 64 bytes that the second read did not leave unread fails the run, but
  for a deflated data set, no value of which can be.
- A frame must be `Truncated` exactly where the value is too short for it, and so must the last one
  be then; those between are not asked for. Bytes after the last frame are accepted and listed in
  the output, without the one that pads an odd length.
- In the public corpus three files are stated `Truncated`. Two have an icon in a private sequence
  that is a JPEG stream, although the transfer syntax is a native one. The third has encapsulated
  Pixel Data with a defined length, which is read as one value, and so taken as native. One image
  has bytes after its last frame.
- Every frame of an encapsulated image with a decoder is decoded from both reads, with the codecs of
  `CodecRegistry::new()`, and must be equal, its description and what it contradicts in the
  attributes included. What it contradicts is listed in the output and does not fail the run. The
  pixels are compared with DCMTK's and GDCM's under `--interop` ([Decoded
  frames](#decoded-frames)).
- In the public corpus one file is stated `Malformed`: an RLE image that lacks its last pixel. One
  is stated `OffsetTableCount`: a JPEG Lossless image of 4 frames whose Basic Offset Table has 5
  entries. One is stated `Unsupported`: a JPEG Baseline image of 3 components whose data set declares
  one sample per pixel.
- A run over the whole corpus fails that meets no image with a description, none that fails, no
  native one left unread, none of those in big-endian words, no frame that starts within a byte, no
  truncated one, no image with bytes after the last frame, or no decoded frame, so that none of these
  is checked by nothing.

## Rendered frames

Every image that `ImageFrames` gives the frames of, icons in sequences included, is rendered with
`dcmkit::codecs::Renderer` (REQ-CODEC-0012): its first frame, the one in the middle and the last. One
of grayscale is by default, over the values of the frame, and with each window and VOI LUT the
renderer lists for it; one of color once, as a window has no effect on it. An error fails the run; no
entry states one, since what is wrong with the attributes of an image is to be reported beside its
picture. What the pixels should be is left to the unit tests, and a frame that cannot be had to [the
pixel data](#pixel-data).

The exception is a `PALETTE COLOR` image that has only segmented palettes, which the library does not
read: `RenderError::NoPalette` with `segmented`. In the public corpus these are three copies of one
image, `gdcm-US-ALOKA-16.dcm` of both `pydicom-data` and `gdcm`, and `gdcm-US-ALOKA-16_big.dcm`. They
are listed in `harness/src/render.rs`, and the run fails if one of them does not give this error, or
if another file does. In a local collection it is counted and accepted.

The output says how many grayscale images were shown by a window, a VOI LUT, their values or their
full range, how many of color there were of each Photometric Interpretation, and how many have
segmented palettes. A run over the whole corpus fails where no image met one of the four, or was of
`PALETTE COLOR`, `RGB`, `YBR_FULL` or `YBR_FULL_422`. `--report` prints a line per file,
`RENDER <id>`, with what the renderer reported.

## Encoded frames

Every native image that JPEG Baseline can hold, unsigned samples of 8 bits in grayscale, RGB or YCbCr,
icons in sequences included, is encoded with `dcmkit::codecs::JpegBaselineEncoder` (REQ-CODEC-0006,
`harness/src/encoded.rs`): its first frame, the one in the middle and the last, color as each
`JpegColor`. Two things are checked:

- **Against the original**, in every run, at the qualities 90 (the default) and 100. The bound is what
  the format permits, not a number that was seen: quantization by an element Q of the table changes a
  coefficient by at most Q/2, and the transform is orthonormal, so the squares of the errors in a
  block of 8 by 8 samples add up to at most ΣQ²/4, and the decoder rounds each sample by 1/2 more,
  shared chrominance twice, after the inverse transform and after the interpolation; the conversion
  from RGB rounds by 1/2 before. Where the chrominance is shared, the original is brought to
  the lower resolution and back, in floating-point numbers and apart from the library, and the sum
  counts 2.5 times for each direction, by the weights of the interpolation. Each block has to be
  within it, by the tables in the codestream, which at the quality 100 must be all 1. The largest
  errors seen are 70% of the bound at 90 and 48% at 100.
- **Against DCMTK and GDCM**, with `--interop`, at the quality 90, for the file's own image: each
  encoded frame is written as a Secondary Capture image, and what `dcmdjpeg` and GDCM decode must be
  within `[decoded_tolerance.JPEGBaseline8Bit]` of what the library decodes, as for the [decoded
  frames](#decoded-frames). Either peer is used without the other; one that is missing is named, and
  fails the run where `CI` is set.

The output has a line for each kind of image, with the ratios, the largest part of the bound and the
largest differences from the peers; `--report` prints one per file, `ENCODED <id>`. A run over the
whole corpus that encodes no image as one of the four kinds fails.

### JPEG Lossless, JPEG-LS and JPEG 2000

The same images are also encoded with `dcmkit::codecs::JpegLosslessEncoder` as JPEG Lossless, selection
value 1, `1.2.840.10008.1.2.4.70` (REQ-CODEC-0006), with `JpegLsEncoder` as JPEG-LS Lossless,
`1.2.840.10008.1.2.4.80` (REQ-CODEC-0007), and with `Jpeg2000Encoder` as JPEG 2000 Lossless Only,
`1.2.840.10008.1.2.4.90` (REQ-CODEC-0008), all in `harness/src/encoded/lossless.rs`, wherever PS3.5
Table 8.2.1-2 and Table 8.2.3-1 permit it, which are the same: grayscale of signed or unsigned samples, and unsigned `PALETTE COLOR`,
`RGB` and `YBR_FULL`, of 2 to 16 bits stored in cells of 8 or 16; and Table 8.2.4-1 for JPEG 2000, which has
1 bit stored as well, and cells of 24, 32 and 40, and for grayscale of 1. The first frame, the one in the
middle and the last are encoded. There is no tolerance, as nothing is lost:

- **The library's decoder** must give back every sample of the original, in every run.
- **DCMTK and GDCM**, with `--interop`, for the file's own image: each frame is written as a Secondary
  Capture image, with the palette of the original, and what `dcmdjpeg` or `dcmdjpls` and GDCM decode
  must be the same samples. They are compared as numbers (`FrameSamples`), not as bytes: of a signed sample of
  fewer bits than its cell, the bits above are not the sample (PS3.5 §8.1.1), and DCMTK leaves
  them as the codestream has them, where GDCM fills them with the sign. DCMTK has no decoder of JPEG
  2000, so GDCM is the one peer there. It refuses the frames in cells of 1 bit, as it does the corpus's
  own; a refusal that is a known limit of the peer ([below](#decoding-what-the-library-encodes)) does not
  fail the run, and the line of the codec counts it with the reason.
- **What it cannot hold** (signed color, floating point, and but for JPEG 2000 32-bit cells and 1 bit stored) is checked to be
  refused by the encoder, as a typed `CodecError::Unsupported`, instead of changed. Whether a frame
  can be held is decided in the harness from the standard.

The output has a line for each codec, with the frames by kind and the Bits Stored met, the ratios, and how many
frames each peer decoded exactly. A run over the whole corpus fails if it met no grayscale, color,
signed samples, samples in a wider cell or of more than 8 bits, nor an image to refuse.

## Transcoded images

Every file that parses is transcoded with `dcmkit::codecs::Transcoder` to each transfer syntax the
library has an encoder for (`TARGETS`: Encapsulated Uncompressed, RLE Lossless, JPEG Lossless `.57` and
`.70`, JPEG-LS Lossless, JPEG 2000 Lossless, and JPEG Baseline), from whatever transfer syntax it is in, and the result to
Explicit VR Little Endian, all frames of it (REQ-CODEC-0011, `harness/src/transcode_image.rs`). A target that is the
file's own transfer syntax is left out. A test fails if the default codec registry encodes a transfer
syntax that is not in `TARGETS`, so that a new encoder gets its row, and the row of
`pixel_parity::SYNTAXES` that names the peers that decode it.

- **Every result** must decode to as many frames as the source, with attributes that nothing in the
  codestreams contradicts, and have every other element as it was, at any depth. Each frame must be
  described as in the source (size, samples per pixel, Bits Stored, sign, Photometric Interpretation),
  but for what the target asks for: `YBR_FULL_422` in JPEG Baseline for color, `YBR_FULL` elsewhere for
  that one, and for JPEG, JPEG-LS and JPEG 2000 the smallest cell the samples fit, but single bits stay so in
  JPEG 2000. Of `RGB` in JPEG 2000 the attributes say `YBR_RCT`, and the decoded frames are `RGB`. A compressed icon keeps its samples and
  description too.
- **Lossless:** every sample is the number it was, in the result and back in native form, and the SOP
  Instance UID stays. So do Lossy Image Compression, its Ratio and its Method, unless the source is
  always lossy and does not say so. An image whose samples cannot be read as numbers is counted by
  itself.
- **By the peers,** with `--interop`: DCMTK, GDCM and pydicom decode each result where they have a decoder
  for its transfer syntax ([below](#decoding-what-the-library-encodes)).
- **Lossy:** Lossy Image Compression is 01, with as many methods as ratios, the last for this
  compression; Image Type says `DERIVED`; the SOP Instance UID is a new one, in the File Meta
  Information too; and the last item of Source Image Sequence names the original. Back in native form
  it must have the samples the compressed one decodes to.
- **Without a result,** the reason must be the one the harness works out from the file and from PS3.5
  Tables 8.2.1-1, 8.2.1-2, 8.2.2-1, 8.2.3-1 and 8.2.4-1: no pixel data, a DICOMDIR, no decoder, a frame that cannot be
  had, an image the target cannot hold. The output counts each. A file without SOP UIDs must be refused
  for that, and is then given some, so that its image is checked too.

A run over the whole corpus fails if a target got no image, or if it met no compressed icon, native
`YBR_FULL_422`, loss that was not stated, corrected attribute, or image to refuse. `--report` prints a
line per file, `IMAGES <id>`, which has what each peer decoded of it.

## Frames without an offset table

Several frames in more fragments than frames and without an offset table are told apart by where the
codestreams start (#685; REQ-CODEC-0004, PS3.5 Annex A.4). No file of the public corpus has this
layout, so `harness/src/refragment.rs` makes it from those with several compressed frames:

- **What:** every file whose own Pixel Data has several frames in a transfer syntax whose starts the
  library knows (JPEG, JPEG-LS, JPEG 2000, HTJ2K), and whose frames are known, by an offset table or
  as one fragment each. Each frame is cut into several fragments of even length, the Basic Offset
  Table is emptied, and an Extended Offset Table removed. No file is changed, and no entry says
  anything about it.
- **The cuts:** an even one, two or three fragments of about the same length by turns, and an awkward
  one, where frames have one, two, three and six fragments by turns, some of 2 bytes, the last
  among them.
- **What must hold:** `dcmkit::codecs::ImageFrames` gives the compressed frames of the original, byte
  for byte, from memory and from the image written to a file and read with its fragments left unread;
  and with one more in Number of Frames, the error that names how many starts there are
  (`FrameError::CodestreamStarts`). A frame of odd length is compared with its padding.
- **Peers,** under `--interop`, on the even cut: DCMTK's `dcmdjpeg` (JPEG) and `dcmdjpls` (JPEG-LS),
  beside `$DCMTK_DCMDUMP`, must decode it to the pixels they decode the original to. For JPEG 2000,
  which DCMTK has no decoder for, pydicom's `generate_frames`, given the Number of Frames, must
  find the original's frames ([`harness/pydicom_frames.py`](harness/pydicom_frames.py), `$PYTHON`). A
  decoder that refuses the original fails the run too, for whatever reason, as it then says nothing of
  the cut; no exception is recorded, as none is needed. The awkward cut is not for them: `dcmdjpeg`
  and `dcmdjpls` refuse some images with fragments of a few bytes, and pydicom goes by the end marker,
  which a small last fragment splits or isolates. Without a peer the rest runs and the output says
  what is missing; where `CI` is set, that fails the run.
- **In the public corpus** these are 10 files with 448 frames: 2 JPEG Baseline, 4 JPEG Lossless SV1, 1
  JPEG-LS Lossless and 3 JPEG 2000 Lossless. The output says how many per transfer syntax. The other
  syntaxes have unit tests alone. A run over the whole corpus that meets no such file fails, and so
  does one with the peers in which `dcmdjpeg`, `dcmdjpls` or pydicom read none as the original.
- **What it cannot show:** the starts are compared with the Number of Frames by their number alone, so
  a file in which two faults cancel each other out is read as if it were right: a frame without its
  start, a fragment within a frame that begins with one by accident, a wrong Number of Frames. The
  unit tests pin that.
- `--report` prints a line per file, `REFRAGMENT <id>`.

## DICOM JSON Model

Every file that parses is also encoded as the DICOM JSON Model (REQ-OBJ-0013), leniently and
lossless (`Json::lossless`), and decoded back (REQ-OBJ-0015). The encoding must succeed and give
a JSON object; the decoded data set must hold the same elements — the same tags and VRs (a UN
read as a sequence comes back as SQ), and the values as the model carries them: string values
without padding (by default a NUL that ends a value of a VR other than UI too), AE, CS, LO and
SH without leading spaces, DS and IS numbers by their digits, PN without the spaces around its
components and without empty groups at the end, FL and FD bit for bit but for which NaN,
everything else byte for byte — and encode to the same text again.

Lossless, text that does not decode in its character set and a binary value of partial length
are `InlineBinary` under their own VR, and come back byte for byte, as do text with a NUL that
ends a value and a PN value the `Value` form loses bytes of. The one value it cannot
carry is of a kind its VR cannot hold. A file with such an element states it in `expect.json`:
`{ lossy = "why" }` when the trip holds but for those values, which are not compared;
`{ skip = "why" }` when decoding fails on one — the trip is then checked again without them,
and must hold. A file without `expect.json` must trip exactly; an outcome other than the one
listed fails the run, in either direction, until the entry is set from `--report`, whose last
column is the trip.

The default encoding, as `dcmkit dump --format json` prints it, writes the elements of text that
does not decode and of partial binary values as `UN` with their value field as `InlineBinary`
(PS3.18 §F.2.2): it must decode, give each of them back under its tag with the same bytes and
the other elements as above, and encode to the same text again, whatever `expect.json` says.

## File-sets

The files of each source are also gathered into one File-set (`dcmkit::fileset::FileSetBuilder`,
REQ-PARSE-0015), and its DICOMDIR written: the exit criterion of roadmap 0.5 for DICOMDIR
writing, on real instances rather than made-up ones.

- **Members:** the source's files that parse as Part-10 files (`expect.parse = "ok"`, not
  `read = "raw"`), in manifest order. Each is linked, else copied, into
  `target/corpus-fileset/<source>/` under the File ID `F0000001`, `F0000002` and so on, and added
  with `add_path`, which reads up to the Pixel Data; the folder is removed afterwards.
- **One instance once:** a file whose Media Storage SOP Instance UID (0002,0003) is that of a
  member before it in manifest order is taken out before building, and counted: the corpus holds
  some instances in several encodings, and a File-set references an instance once. Which file
  stays depends on the manifest's order only.
- **Refusals:** a member the builder refuses passes only if its entry states it, `expect.fileset
  = { refused = "<InstanceError variant>", why = "…" }`. In the public corpus they are files
  without a key a record requires as Type 1 (Patient ID, Study Date, Study ID most often), files
  whose File Meta Information lacks the UIDs a record references the file by, and instances of a
  SOP Class no Directory Record Type references (retired and private SOP Classes, DICOMDIRs). A
  refusal by another variant, an unlisted one, a listed file that is filed, and a listed file
  taken out as a duplicate each fail, so the manifest stays current; `--report` prints a
  `FILESET` line per member instead.
- **The DICOMDIR:** written for each source with a filed member, under a File-set UID fixed per
  source so that each run writes the same bytes, and read back by the directory model
  (`dcmkit::object::dicomdir::Directory`), which must report no diagnostic. Under `--interop` it
  joins the outputs that DCMTK and pydicom read ([Interoperability](#interoperability)).
- **A selection** (`FILTER`) builds the File-set of each source it selects a file of whole, so
  that duplicates do not depend on it, and checks the selected files and the DICOMDIR.

## Interoperability

With `--interop`, other toolkits read the files this library writes (#43): independent evidence
that the output is conformant, beyond our own reader agreeing with our writer.

- **What is written:** every file the round trip writes, for every entry it runs on, and every
  file the transcoding trips write: the baseline, each output in another syntax, and each one
  written back and again. And, as `dcmkit conv` writes, for the files that transcode and whose
  SHA-256 starts with `0` (about one in sixteen, the same on every run): to Deflated Explicit VR
  Little Endian at each deflate level 0–9, and to each uncompressed syntax with undefined sequence
  and item lengths. These go through the library calls `dcmkit conv` makes (`transcode` with
  `WriteOptions::new()`), not the binary. And the DICOMDIR of each source's File-set
  ([File-sets](#file-sets)), written from many files and so without one original: a rejection
  of it is never inherited.
- **Where:** `target/interop/` under the workspace, or `$INTEROP_DIR`; about 1 GB for the whole
  corpus. Outputs are stored by SHA-256 (`<sha256>.dcm`), each with every entry and trip that
  wrote it, so identical outputs are read once and reported with all their origins. A run first
  removes the outputs of the one before, and leaves its own for inspection.
- **What reads them,** once each, at the end of the run:
  - DCMTK's `dcmftest` must answer `yes` (a DICOM Part-10 file);
  - DCMTK's `dcmdump +fo +M -Ep -E -dc` must parse the whole file: as a Part-10 file only, every
    value loaded, stopping at a parse error, with no automatic data correction. A failing exit or
    an `E:` or `F:` log line rejects the file; a `W:` line is a warning;
  - pydicom, with [`harness/interop.py`](harness/interop.py): `dcmread` at default settings, then
    every element of the File Meta Information and the data set, at every depth, converted to
    its value (Pixel Data stays bytes; no numpy). An exception rejects the file; a Python
    warning, or a warning pydicom logs, is a warning.
- **Outcome:** a rejected output fails the run, listed with each tool's message and every origin.
  No file is excused by name; a rejection does not fail the run in two cases only:
  - **inherited:** the output's corpus original gets the same rejection from the same tool (the
    message compared without the file's name and pydicom's file positions; a bare exit status
    only when the tool's other rejections of the output are inherited). A file written back as it
    was keeps its defects. Only a rejected output's original is read.
  - **an exemption** in `harness/src/interop.rs`: a tool's known fault, matched on the tool and a
    condition of the output, with the issue that tracks it. #176: pydicom on an Explicit VR Big
    Endian output holding a UN whose value is items, which stay Implicit VR Little Endian in any
    transfer syntax (PS3.5 §6.2.2) and which pydicom reads big-endian. #177: pydicom's length
    error on a private element of an output that went through Implicit VR, where its private
    dictionary supplies a VR the value does not fit. A run over the whole corpus in which an
    exemption excuses nothing fails, so that a fixed tool forces its removal.

  The summary line counts the outputs, the distinct ones, those rejected, inherited and exempt,
  and those with warnings. `--report` lists each as an `INTEROP` line and never fails.
- **Tools:** DCMTK as for `--parity` — `$DCMTK_DCMDUMP`, else `dcmdump` on the PATH — and
  `dcmftest` from `$DCMTK_DCMFTEST`, else beside `$DCMTK_DCMDUMP`, else on the PATH. Python from
  `$PYTHON`, else `python3` or `python`, with pydicom 3.0.2 as CI pins it, and python-gdcm 3.2.6
  for the [decoded frames](#decoded-frames) and [what the library encodes](#decoding-what-the-library-encodes):
  `pip install --require-hashes --only-binary :all: -r corpus/interop-requirements.txt`, in a
  virtual environment. `cargo xtask check` passes `--interop` when it finds DCMTK's `dcmftest` and
  pydicom; the decoded frames also need DCMTK's decoders beside `dcmdump` and GDCM, and are skipped,
  named, without them.
- **How the peers run:** the three checks that start a peer for each file, the
  [decoded frames](#decoded-frames), [what the library encodes](#decoding-what-the-library-encodes)
  and the [transcoded images](#transcoded-images), are done for several files at once, before the
  other checks go through the files one after the other: `main.rs` (`precompute_peer_stages`) gives
  each of as many worker threads as the machine has cores a file at a time, which it reads, decodes,
  encodes and transcodes, and whose peers it runs, keeping only the findings, so that the images
  of no more files than workers are in memory. The findings, counts, report lines and failures are
  the same, and in the order of the manifest, whatever order the workers finish in. The processes
  of the peers at once are limited to the machine's cores too (`interop::peer_process`), however many
  files and comparisons are under way. A panic of a check of a file is a problem of that file.
  The names of the files the peers work on come from the SHA-256 of the entry, so files done at
  once do not share one.
- **CI** runs it in every run of the `corpus` job (`.github/workflows/ci.yml`).

### Decoded frames

`--interop` also compares the frames the library decodes with those of DCMTK's and GDCM's decoders
(#687; REQ-CODEC-0004, REQ-CODEC-0005, ADR 0008 decision 6), `harness/src/pixel_parity.rs`:

- **What:** every encapsulated image of the corpus, the file's own Pixel Data (not an icon in a
  sequence), that the library has a decoder for, every frame of it. The samples are compared as
  integers, whatever the layout of the colour planes: the largest absolute difference and the mean
  of the squares of the differences, over all frames, must be within the tolerance
  `[decoded_tolerance.<keyword>]` of the manifest states for the transfer syntax, which is exact
  (0, 0) for a lossless one.
- **The library's side** decodes with `pixel_parity::registry()`, the codecs of the library but RLE
  Lossless filling what a frame lacks (`RleLossless::with_missing_filled`): one corpus file lacks
  its last byte, and the library refuses it by default.
- **The peers:** DCMTK with the decoder of the transfer syntax's row in `pixel_parity::SYNTAXES`
  (`dcmdrle` for RLE Lossless, `dcmdjpeg` for JPEG, colour conversion off, `dcmdjpls` for JPEG-LS;
  none for JPEG 2000), beside `$DCMTK_DCMDUMP`, to an Explicit VR Little Endian file whose Pixel Data is read back; GDCM
  with [`harness/gdcm_decode.py`](harness/gdcm_decode.py), the `python-gdcm` wheel in the Python of
  `$PYTHON`, which changes the transfer syntax to Explicit VR Little Endian as `gdcmconv --raw`
  does and writes the bytes. Adding a codec adds its row, its tolerance, and, where the comparison
  needs it, its settings in `registry()`.
- **Outcome:** an image whose samples are beyond the tolerance, a peer that refuses it, or an image
  the library cannot decode fails the run, unless the file's `[decoded."<file id>"]` table states
  exactly that (`outcome = "differs"`, `"refuses"`) with its reason. For a lossy transfer syntax,
  one whose samples are all the same is stated too (`"exact"`), and a match that is lost, or is not
  stated, fails: a change of the library's rounding, which the tolerance would hide, shows. A
  difference is stated with its nature (`samples` or `layout`) and, for samples, the largest
  difference seen: another nature or a larger difference fails. A statement that no longer holds
  fails the run until it is removed, so that a fix of the library or of a peer is noticed. An image
  one peer cannot decode is compared with the other; one that neither decodes states both. A
  transfer syntax with a decoder and no row in `SYNTAXES` or no tolerance fails the run. A run over
  the whole corpus that compares no image fails it.
- **In the public corpus** the 44 RLE Lossless files are exact against DCMTK but for two 1-bit
  images, which `dcmdrle` refuses, and exact against GDCM but for those two, which it aborts on,
  one more it aborts on (a 32-bit dose image of a single frame), and four colour images of 16 and
  32 bits allocated, whose samples GDCM returns with their bytes in the wrong places. The file
  that lacks its last byte is exact against both, with the library filling it. The two 1-bit images
  have the same images uncompressed, their `original`, and every frame is that (#892).
- Of the 44 **JPEG Lossless** files the library decodes 42, all exact against DCMTK and GDCM but
  for two. In one, the encoder wrote 16 bits too many after the code for a difference of 32768:
  GDCM refuses it, and DCMTK agrees with the library, given its option for such images
  (`--workaround-cornell`). In the other, the codestream has 8 bits a sample and the data set 16 bits
  allocated: both peers return cells of 8 bits, with the same values. The two the library does not
  decode have a Basic Offset Table with an entry too many, and 12 bits allocated.
- Of the 20 **JPEG Baseline** and 18 **JPEG Extended** files the library decodes 34. T.81 does not
  say how the inverse transform is rounded, nor how fewer chrominance samples become as many as
  there are pixels, so the tolerance is not 0: the samples of a Baseline image may be 2 from the
  peers', with a mean squared error of 0.06, those of an Extended one 1, with 0.04 (#690). The
  largest seen against DCMTK are 1 and 0.012, and 1 and 0.035. GDCM is within the tolerance too, in
  all but one: of 8 pixels that the loss carried to 1024, above the 10 Bits Stored, it makes 0. It
  refuses one more, for a Huffman table it calls bogus. Three small images are exact against both.
  The four the library does not decode declare one sample per pixel for three components, lack the
  attributes that describe an image (two), and have 12 bits allocated.
- Of the **JPEG-LS** files, 22 Lossless and 18 Near-Lossless, the library decodes all, every one
  exact against DCMTK and GDCM but for three (#693). The loss of a near-lossless image is in its
  codestream, and T.87 §A.4.4 says what each sample decodes to, so the tolerance is 0 for both. Two
  images both peers refuse: one of 7 bits a sample, for which they work out other default thresholds
  than T.87 has below 8 bits, and one whose coded data is padded with bits of 1 instead of 0. For
  one of signed samples of 15 bits, GDCM fills the bit above with the sign as it changes the transfer
  syntax.
- Of the 37 **JPEG 2000 Lossless Only** and 27 **JPEG 2000** files the library decodes 62. DCMTK has no
  decoder of it that is free. GDCM's, OpenJPEG, has the same samples in 35 of them, all whose codestream
  is reversible, and in the 23 irreversible ones samples that are at most 1 from the library's, as T.800
  leaves the arithmetic to the decoder; the largest mean squared error is 0.016, and the tolerance of
  `JPEG2000` 1 and 0.02 (#951). Two differ: an image whose codestream says
  that the samples are unsigned and the data set that they are signed, as which the library reads them,
  the 13 bits of each sample the same; and one with 8 bits a sample in the codestream and 16 allocated, of
  which GDCM returns cells of 8 bits, with the same values. Two of 1 bit a sample abort GDCM (SIGABRT, nothing on its stderr); the corpus
  has the same images uncompressed, their `original`, and every frame is that. The two the library does
  not decode have a header that other bytes overwrote, and 65535 bits allocated.
- **An `original`** in the `[decoded."<file id>"]` table is the id of another file of the corpus, with the
  same image uncompressed. It is checked by [`originals`](#uncompressed-originals), not by this step.
- **Needs:** DCMTK's `dcmdrle`, `dcmdjpeg` and `dcmdjpls` beside `dcmdump`, and a Python that imports `gdcm`.
  Without them `--interop` runs the rest and prints that the comparison is skipped; where `CI` is
  set, as it is in GitHub Actions, that fails the run. The step is part of
  `corpus test --parity --interop`, run by the `corpus` job in every run.

### Uncompressed originals

An image of which the corpus has the uncompressed file it was made from names it as its `original`, in
its `[decoded."<file id>"]` table of the manifest; that is the one source of the pairs. The six today
are the two images in Deflated Image Frame Compression (#688; REQ-CODEC-0010), the two of JPEG 2000 and the
two of RLE Lossless (#892), each with `pydicom-data/liver.dcm` or `liver_nonbyte_aligned.dcm`: three
frames of 1-bit pixels, those of the second pair ending within a byte, and an odd number of bytes. For
Deflated Image Frame there is no peer (DCMTK 3.7.0's tools say the transfer syntax is not supported,
pydicom 3.0.2 has no decoder for it, and GDCM 3.2.6 cannot change the transfer syntax to Explicit VR Little Endian; each tried on an
image of the corpus), and for the 1-bit JPEG 2000 and RLE Lossless images GDCM aborts (SIGABRT, with
nothing on its stderr), and `dcmdrle` refuses the RLE ones, so `harness/src/originals.rs` compares them:

- **What must hold:** as many frames, the same description and the same bytes, and no contradiction
  between the codestreams and the data set. A file of a pair that is missing, in the manifest or the
  cache, fails the run, and so does a pair of which no frame was compared.
- **The original is native:** the manifest's validation, at load and so in every run, rejects an
  `original` that declares an encapsulated transfer syntax (by the library's own list, PS3.5 Annex A.4)
  or none at all, as it could not tell. The check of the file itself stays in `originals.rs`.
- **When:** in every run, without `--interop` or any peer, that selects a file of the pair. `--report`
  prints a line for each pair, `ORIGINAL <id>`. `--interop` has no second check of it, and its summary
  of the [decoded frames](#decoded-frames) counts only what a peer decodes or the library refuses.

### Decoding what the library encodes

`--interop` also has the other toolkits decode what the library encodes (#700; REQ-CODEC-0011,
REQ-CODEC-0006, ADR 0008 decision 6), `harness/src/transcode_peers.rs`, as part of the check of the
[transcoded images](#transcoded-images):

- **What:** every result of transcoding a corpus image (every target of that check, all frames) is
  written to a file under `target/corpus-transcoded/` and decoded by each peer that the table
  `pixel_parity::SYNTAXES` says decodes its transfer syntax, in a process of its own, the peers of a file
  at once. DCMTK is `dcmdrle`, `dcmdjpls` or `dcmdjpeg`, the last with no conversion of color, as for the decoded frames but
  without `+wc`: T.81 §H.1.2.2 has no 16 bits after the code for a difference of 32768, the library's
  encoder writes none, and with the option DCMTK decodes a 16-bit image of it wrongly (shown on
  `gdcm/JPEGLS_CharLS_10742.dcm` taken to JPEG Lossless: GDCM and DCMTK without the option agree with
  the source, DCMTK with it differs by up to 47034). GDCM is `gdcm_decode.py`, as before. pydicom is
  [`harness/pydicom_decode.py`](harness/pydicom_decode.py): its own RLE decoder, asked for the raw bytes,
  which needs no NumPy. pydicom's JPEG decoders are plugins (Pillow, pylibjpeg, GDCM); with the pinned
  packages only GDCM is there, and that is the other peer, so pydicom is not asked for JPEG, JPEG-LS or JPEG 2000. For
  JPEG 2000, GDCM is the only peer.
- **Compared with:** the samples of the source image, as the numbers they are (the bits of a cell that
  are not the sample do not count, PS3.5 §8.1.1: DCMTK leaves them as the codestream has them, GDCM
  fills a signed sample's with its sign), whatever the layout of the color planes, for a lossless
  transfer syntax: exact. For JPEG Baseline, with what the library decodes from the result, within
  `[decoded_tolerance.JPEGBaseline8Bit]`: T.81 leaves the rounding of the inverse transform and the
  interpolation of subsampled chrominance to the decoder (#690), and the library's Baseline color is
  `YBR_FULL_422`. In the public corpus the largest difference of any sample of 105 images is 1, with a
  mean squared error of 0.02 at most, against both DCMTK and GDCM, within the 2 and 0.06 of the manifest.
- **Unsupported pairs are listed, not failed:** the summary has a line for each peer and transfer
  syntax, with its counts, and says `no decoder` where the table says the peer has none. In the
  public corpus that is Encapsulated Uncompressed, for all three: DCMTK 3.7.0's tools say the transfer
  syntax is not supported, GDCM 3.2.6 cannot read the file, and pydicom 3.0.2 has no pixel data decoder
  for it (each tried on an image the library wrote); pydicom for the syntaxes of JPEG, JPEG-LS and JPEG 2000, and DCMTK for JPEG 2000, as above. The
  images a peer cannot decode for a limit of its own are listed with the reason, never by file:
  RLE with 1-bit cells, as a refusal (`dcmdrle`; GDCM aborts; pydicom refuses); GDCM's RLE of a color image of 16 or
  32 bits, whose bytes it puts in the wrong places (samples that differ), as for the corpus's own RLE images; GDCM's RLE of a
  frame of an odd number of bytes ("cannot change the transfer syntax", which DCMTK's own `dcmcrle`
  output of the same 3 by 3 image gets too); an image of fewer than 8 bits stored in cells of 8, on which
  GDCM aborts in any transfer syntax, native too; JPEG-LS of 2 to 5 bits a sample, whose parameters
  DCMTK's `dcmdjpls` does not support, though T.87 §4.3.2 has precisions from 2 bits on (no image of the
  public corpus has so few); JPEG 2000 of 1-bit cells, which GDCM refuses with a message about its Bits Allocated and Bits
  Stored (the two 1-bit images of the corpus that the library did not write it aborts on instead, with
  no message; the cause there is not known to be the same; any other refusal of such an image fails
  the run); and pydicom's refusal of a
  Photometric Interpretation that is not a defined term.
- **Outcome:** any other refusal of an image the library encoded, and any difference beyond the
  tolerance, fails the run. A run over the whole corpus fails if a pair that the table says decodes a
  transfer syntax compared no image, and if a peer is missing where `CI` is set (otherwise it is named
  and skipped).
- **Adding an encoder:** its transfer syntax goes into `TARGETS` (`transcode_image.rs`) and into
  `pixel_parity::SYNTAXES` with the peers that decode it and `[decoded_tolerance.<keyword>]`; the test
  `every_encoder_of_the_library_is_a_target_with_its_peers_named` fails until it does.
- **Cost:** about 1900 results are decoded, each by up to three processes; a run of the transcoded
  images with `--interop` took 160 s on a Windows machine, 37 s of it without the peers, before JPEG-LS
  and JPEG 2000 were among the targets.

## Network interoperability

`cargo xtask corpus net` runs the `dcmkit` binary's `echo`, `listen` and `probe` against other
toolkits, C-ECHO in both directions (#5): the exit test of roadmap 0.4, REQ-SVC-0001 and
REQ-TOOL-0005 at work against peers we did not write, and `dcmkit probe` against their SCPs
(#658, REQ-TOOL-0007); and the storage services ([below](#the-storage-services), #550).
Its C-ECHO and probe cases need no corpus file; it builds `dcmkit` and the harness in the
`harness` profile, as `test` does.

- **The cases** (`harness/src/net.rs`, `CASES`), each named `<peer>-<role>-<act>`, the role the
  peer's:
  - the peer as the SCP, `dcmkit echo` calling it: a C-ECHO answered with Success and the
    association released (`echo`); a rejection, by `storescp --refuse` (`refused`,
    rejected-permanent, service-user, no-reason-given), or by `dcmrecv --aetitle` or
    pynetdicom's SCP called with a wrong AE title (`wrong-called-ae`,
    called-AE-title-not-recognized); an abort, by pynetdicom's SCP on the C-ECHO request
    (`abort`);
  - the peer as the SCU, calling `dcmkit listen --require-called-ae`: a C-ECHO and the release
    (`echo`); a call to a wrong AE title, which `dcmkit listen` rejects (`wrong-called-ae`); an
    abort after the response, by `echoscu --abort` or pynetdicom's `abort()` (`abort`).

  - `dcmkit probe --format json` against the peer's SCP, which is configured for what the probe
    must find (`<peer>-scp-probe-<act>`): `probe-storage`, `--storage --each-transfer-syntax`
    (every Storage SOP Class of the registry, one context per transfer syntax, so more than 256
    contexts in several associations), against an SCP that accepts four of them in Implicit and
    Explicit VR Little Endian and no JPEG Baseline; `probe-roles`, `--role` proposals of
    `both`, `both`, `scu` and `scp` for four SOP Classes, which the SCP grants as proposed,
    narrows to the SCP role, grants the SCP role only (so refuses the proposed SCU role), and
    does not answer (PS3.7 Annex D.3.3.4); `probe-user-identity`, a JSON Web Token with a
    request for a positive response (`--jwt-file --positive-response`, PS3.7 Annex D.3.3.7),
    which pynetdicom answers; `probe-user-ignored`, a user name and passcode with the same
    request, which no peer here answers (DCMTK's `dcmrecv`, pynetdicom without a handler: the
    association is accepted, `server_response` is `false`); `probe-contexts-file`,
    `--contexts-file` with a file of a comment, a blank line, an indented comment and four
    contexts (one by UID, one with a transfer syntax by UID, one for a SOP Class the peer does not
    know, one with a transfer syntax by keyword), of which the peer accepts two, so that the
    report is asserted to hold the Verification SOP Class and then the file's contexts in order,
    each with its result; `probe-extended`, `--extended` for two SOP Classes (PS3.7 Annex
    D.3.3.5), which the peer answers for one, with other information than proposed: the report's
    `extended` is that one answer, and the peer saw both items; `probe-common-extended`,
    `--common-extended` for two SOP Classes, one with two related general SOP Classes (PS3.7 Annex
    D.3.3.6), of which the report holds no answer, so that it is asserted only to complete, and
    pynetdicom's `EVT_SOP_COMMON` handler to see the items proposed; `probe-async`, `--async 4:2`
    (PS3.7 Annex D.3.3.3), which pynetdicom answers with a window of 1 and 1 (its own, whatever
    its handler returns: the report's `asynchronous_operations`) and DCMTK does not answer at all
    (the key is absent); `probe-refused` (`storescp --refuse`) and `probe-wrong-called-ae`
    (`dcmrecv --aetitle`, pynetdicom's `require_called_aet`), `--storage --each-transfer-syntax`
    against an SCP that rejects every request: a rejection is the peer's answer, not a failure of
    the probe, so every association is tried and reported `rejected` with its A-ASSOCIATE-RJ
    result, source and reason (PS3.8 §9.3.4), the C-ECHO is `not-accepted`, no context was
    negotiated, the exit status is 0, and the peer's log shows as many refused associations as the
    report holds; `probe-aborted` (pynetdicom's SCP aborting at the C-ECHO, PS3.8 §9.3.8), where
    the probe stops: exit status 4, `aborted`, the C-ECHO `failed`, the first association
    `aborted` with the abort's source, the others `not-tried` with their contexts
    `not-negotiated` and no message, and the peer sees one association only (#549 D4). DCMTK's
    SCPs read an association configuration file the harness writes
    (`storescp --config-file`: the contexts, transfer syntaxes, role selection and extended
    negotiation answers it accepts, the `[[ExtendedNegotiation]]` section of DCMTK's
    `asconfig.txt`); pynetdicom's takes them as `net_peer.py scp --context`,
    `--extended-answer UID=HEX`, `--async-ops` and `--common-extended` arguments.

  What a peer cannot do is no case, and every run lists it: no DCMTK SCP aborts a C-ECHO
  (`storescp` aborts only around a C-STORE), and none answers a user identity (`storescp` and
  `dcmrecv` have no user identity negotiation). Where two peers answer one proposal differently
  within the standard, each is judged by its own answer: for a SOP Class proposed with an SCU
  role that the SCP grants no role of, DCMTK accepts the context with both roles refused
  (`scu` and `scp` `false`), pynetdicom rejects the context (`user-rejection`) and gives no
  role.

  DCMTK's `+v` dump of the association request shows the contexts and the SOP Class Extended
  Negotiation items proposed, and the answers; it shows neither the Asynchronous Operations
  Window nor the SOP Class Common Extended Negotiation items, which it ignores (nothing of
  either in its dump, also with `--debug`). So `dcmtk-scp-probe-async` and
  `dcmtk-scp-probe-common-extended` assert only what `dcmkit probe` reports (completed, the
  window absent) and that DCMTK accepted and released the association, not that it saw the items.
- **What is judged:** both sides. For a probe, `dcmkit probe`'s exit status (0, but for the rejecting
  and aborting peers above) and report
  against what the peer is configured to accept (every association accepted, with the peer's
  Maximum Length of 32768 and its implementation; each context with the result the
  configuration gives it, the transfer syntax chosen one proposed and accepted; 128 contexts
  to each association but the last; the C-ECHO answered; the roles and the server response as
  above), and the peer's own log or events against what the probe proposed: the number of
  associations, the roles proposed (DCMTK's `+v` dump, pynetdicom's `requested` event), the user
  identity (the `dcmrecv` dump, pynetdicom's `user_identity` event), the contexts proposed (the
  dump, the `requested` event), the SOP Class Extended Negotiation (the dump of the request and
  of the acceptance, the `extended` event), the Asynchronous Operations Window (`async_ops`) and
  the SOP Class Common Extended Negotiation (`common_extended`).
  For `dcmkit echo`: its exit status (0, 3 rejected, 4 aborted) and its
  `--format json` object (`result`, the accepted context and `status`, `rejection`, `abort`);
  the events `dcmkit listen --format json` prints (`opened`, `echo`, `ended` with `peer_released`
  or `peer_aborted`, `rejected` with its `rejection`); the peer's exit status and log
  (`echoscu`, `storescp`, `dcmrecv`), or its JSON output (`net_peer.py`). A DCMTK SCP's log is
  judged from its second "Association Received" on: the first is the connection the harness
  made to see it listen.
- **Processes:** each side runs as its own process, bound to and calling 127.0.0.1 (but for
  `storescp` and `dcmrecv`, which have no option to bind one address and listen on every
  interface, at a free port the harness picks, then waits until it accepts connections; started
  again on another port, up to three times, if it exits before it listens). `dcmkit listen` and
  pynetdicom's SCP listen at a port the system chooses, and print it first. Each process has a
  timeout (60 s for an SCU, 20 s to listen, 10 s for the server to log the end of the
  association); a process that hangs is killed and fails the case. `dcmkit listen` is stopped
  with SIGINT on Unix, and must then exit with status 0 after its `shutdown` event; on Windows it
  is killed.
- **Logs:** the standard output and error of every process of a case (`<program>.out`,
  `<program>.err`), and its commands and verdict (`case.txt`), are kept in
  `target/net-interop/<case>/`, or under `$NET_INTEROP_DIR`; a run clears the directories of the
  cases it runs first. `cargo xtask corpus net FILTER` runs the cases whose name contains FILTER,
  such as `pynetdicom` or `scu-abort`.
- **Peers:** DCMTK 3.7.0, the build of `--parity`: `echoscu`, `storescp` and `dcmrecv` from
  `$DCMTK_ECHOSCU`, `$DCMTK_STORESCP` and `$DCMTK_DCMRECV`, else beside `$DCMTK_DCMDUMP`, else
  on the PATH (its Linux build with `DCMDICTPATH` set, as for `--parity`). pynetdicom 3.0.4, run
  by the Python of `--interop` (`$PYTHON`, else `python3` or `python`) through
  [`harness/net_peer.py`](harness/net_peer.py), installed with pydicom, pinned by hash:
  `pip install --require-hashes --only-binary :all: -r corpus/interop-requirements.txt`.
- **Skips:** a peer that is not there (a DCMTK tool that does not start, a Python that does not
  import pynetdicom) has its cases skipped, and the run says which and why. With
  `--require-peers` a missing peer fails the run instead. `cargo xtask check` runs `corpus net`
  when it finds one peer at least, and names a missing one among its skipped steps.
- **CI** runs it with `--require-peers` in every run of the `corpus` job
  (`.github/workflows/ci.yml`), after the corpus run, and uploads the logs as the
  `net-interop-logs` artifact when that step fails, which a hang does after 10 minutes.

### The storage services

`cargo xtask corpus net` runs C-STORE, C-FIND, C-MOVE and C-GET too, each with `dcmkit` as the
SCU and as the SCP, against DCMTK and Orthanc (#550): the exit test of roadmap 0.5,
REQ-SVC-0002 to REQ-SVC-0005 and REQ-SVC-0007 at work against peers we did not write. Its SCP for
C-FIND, C-MOVE and C-GET is the example of `dcmkit`,
[`query_retrieve_scp`](../crates/dcmkit/examples/query_retrieve_scp.rs), which serves a
directory of files on the query model's in-memory matcher; the harness builds it with Cargo into
its own target directory and profile (or runs `$DCMKIT_QR_SCP`). `dcmkit listen --output-dir` is
the Storage SCP.

- **The files:** five corpus files, read from the corpus cache and checked against their hash
  (`harness/src/net/services.rs`, `AS_STORED` and `ARCHIVE`): the archive, a CT and a Secondary
  Capture in Explicit VR Little Endian and an MR in Implicit VR Little Endian, three patients and
  studies; and two non-conformant files that `dcmkit store` sends as stored, `pydicom/badVR.dcm`
  (an element with an invalid VR) and `pydicom/rtplan.dcm` (a Media Storage SOP Instance UID that
  differs from the data set's SOP Instance UID).
- **The cases** (`harness/src/net/services.rs`, `CASES`), named as above, the role the peer's:
  - `dcmtk-scp-store`: `dcmkit store` sends the two non-conformant files to `storescp +B`, which
    writes each data set as it receives it (`--bit-preserving`): the data set of each file it
    writes is the one stored, byte for byte (roadmap 0.5, exit criterion 3), and `dcmkit store`
    reports each instance stored with the SOP Class, SOP Instance and transfer syntax of its File
    Meta Information (REQ-SVC-0007).
  - `dcmtk-scu-store`: `storescu` sends the archive to `dcmkit listen`.
  - `dcmtk-scp-find`, `-move`, `-get`: `dcmkit find`, `move` and `get` against `dcmqrscp`, whose
    database `dcmqridx` fills with the archive. The C-MOVE's destination is `dcmkit listen`, in
    `dcmqrscp`'s host table. A STUDY query of the Study Root model: `find` asks for every Study
    Instance UID, `move` and `get` for the archive's three by a list of UIDs (PS3.4 §C.2.2.2.2).
  - `dcmtk-scu-find`, `-move`, `-get`: `findscu --extract`, `movescu` and `getscu` against the
    example. `movescu +B` receives the C-MOVE as `+B` writes it, so the example, which sends files
    as stored, is held to the byte-identical data set too. `getscu` proposes Implicit and
    Explicit VR Little Endian for each Storage SOP Class; the example accepts Explicit, and sends
    the MR converted, its elements and values those stored (#750).
  - `dcmtk-scu-get-as-stored`, `pynetdicom-scu-get-as-stored`: the same C-GET against the example
    with `--as-stored`: the MR, stored in Implicit VR Little Endian, has no context it can go on,
    so its sub-operation fails, and the final response is a Warning (B000) with its Failed SOP
    Instance UID List (#750). `getscu` does not read the Identifier of that final response, so its
    release meets the P-DATA that carries it and it aborts the association; its exit status is
    still 0. That release is not judged.
  - `pynetdicom-scu-get`: pynetdicom's C-GET SCU (`net_peer.py get`, one context per Storage SOP
    Class with both uncompressed little-endian transfer syntaxes and the SCP role) against the
    example (#750).
  - `orthanc-scp-store`, `-find`, `-move`, `-get`: `dcmkit store` sends the archive to Orthanc,
    and `dcmkit find`, `move` and `get` ask Orthanc, which holds the archive (stored through its
    REST API, `POST /instances`), as they ask `dcmqrscp`; the C-MOVE to `dcmkit listen`, a
    modality of Orthanc's configuration. What Orthanc holds is read back from its REST API
    (`/instances?expand`).
  - `orthanc-scu-store`, `-find`, `-move`, `-get`: Orthanc's SCUs, driven by its REST API: it
    sends the archive to `dcmkit listen` (`/modalities/{id}/store`), and asks the example for its
    studies (`/modalities/{id}/query`), to move them to Orthanc itself, which the example knows as
    a destination (`/modalities/{id}/move`), and to get them (`/modalities/{id}/get`); then holds
    the archive's three instances.

  `dcmkit get` runs with its default contexts, one per Storage SOP Class with both uncompressed
  little-endian transfer syntaxes. The SCP is to choose Explicit VR Little Endian, so it converts
  the MR; a file that arrives in another transfer syntax fails the case.
- **What is judged:** each `dcmkit` command's exit status and its `--format json` summary
  (`success`, its counts, matches and status, no failed instance) and events (each instance
  stored, each match's Study Instance UID); each DCMTK SCU's exit status and the lines it logs
  (its responses, the final status, the numbers of sub-operations); pynetdicom's `result`; the
  events of `dcmkit listen` (every instance stored with Success, called by the peer's AE title,
  written to a file of its own) and how it ends; and what arrived: a file for every instance
  wanted and none other, its data set the one stored byte for byte where it went as stored, or
  with the same elements, VRs and values where the SCP converted it. That comparison does not
  look at a VR where the stored one is UN; nor, where the file was stored in Implicit VR, which
  carries no VR, where the one that arrived is UN or the dictionary gives the element more than
  one VR (`US or SS`), which its reader chose; nor at Data Set Trailing Padding (FFFC,FFFC),
  which `dcmqrscp` drops (PS3.10 §7.2).
- **Not run**, and every run lists it (`LEFT_OUT`):
  - pynetdicom as the SCP of any service, or as the SCU of C-STORE, C-FIND or C-MOVE: an extra
    peer, run where #5 runs it; #550 asks for DCMTK and Orthanc. Its C-GET SCU runs, for #750.
  - The byte-identical data set through Orthanc: Orthanc writes what it receives through DCMTK's
    encoder, not as it received it, so that check runs against `storescp +B` and `movescu +B`.
  - Orthanc's C-GET SCU against the example with `--as-stored`: #750 asks it of `getscu` and
    pynetdicom.
  - `dcmqrscp` as a Storage SCP: `storescp` is DCMTK's Storage SCP here, the one that writes what
    it receives as received.
- **Peers:** DCMTK's `storescp`, `storescu`, `findscu`, `movescu`, `getscu`, `dcmqrscp` and
  `dcmqridx`, from `$DCMTK_<TOOL>` (`$DCMTK_FINDSCU`, …), else beside `$DCMTK_DCMDUMP`, else on
  the PATH. Orthanc 1.13.1 as the Docker image `jodogne/orthanc`, pinned by digest
  (`ORTHANC_IMAGE` in `harness/src/net/services.rs`; `$ORTHANC_IMAGE` runs another), the
  official image of the Orthanc project with Orthanc's core and no plugins: each case runs a
  container of its own on the host's network, configured by a JSON file the harness writes (its
  AE title and ports, the modalities it calls, C-FIND, C-MOVE and C-GET answered whoever calls,
  the REST API on the loopback interface), pulled when it is not there. The host's network makes
  it Linux only: elsewhere its cases are skipped unless `$ORTHANC_IMAGE` is set. Orthanc runs as
  a process of its own, in its container, and none of its code is in the library.
- **Skips:** a missing peer, the example that does not build, or a corpus file not in the cache
  skips the cases that need it, and the run says why; with `--require-peers` it fails the run.
- **Time:** the cases run several at once (4 to 8, `$NET_INTEROP_JOBS`), the C-ECHO and probe
  cases first: the whole run takes seconds once the image is pulled.
- **Ports:** each case has ports of its own. A server told where to listen gets one of 20000 to
  31999 that no other case, and no other run on the machine, is given
  (`harness/src/net/ports.rs`); the others listen at port 0.

## `dcmkit dump` parity: normalization rules

Both listings — ours from `dcmkit::object::listing::Listing`, as `dcmkit dump` prints it but
with text `undecoded()` (as stored, read as UTF-8, as DCMTK prints it without `+U8`), DCMTK's from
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
- An element the dictionary gives several VRs ("OB or OW") may resolve to either under Implicit
  VR: we take the one PS3.5 Annex A.1 says, or the first. Not so "US or SS": where DCMTK decides
  (`XS` if not), it goes by Pixel Representation as we do, and US against SS is a difference, except
  for LUT Descriptor and Real World Value First and Last Value Mapped, which we decide by the rules
  PS3.3 has for them.
- A private element we read as UN under Implicit VR may be typed by DCMTK's private dictionary.

In each of these the length must still agree.

**Only for `bad` files**, because they exist to allow for DCMTK *repairing* non-conformant
data as it loads it; in a `good` file they are reported as differences:

- DCMTK pads an odd-length value (PS3.5 §7.1.1) or fragment to even length.
- DCMTK removes spaces from inside a UID (PS3.5 §9.1).

## Decoded text: parity with `dcmdump +U8`

The comparison above checks the text as stored. `--parity` also checks it decoded (#170): the
listing as `dcmkit dump` prints it by default, each LO, LT, PN, SH, ST, UC and UT value decoded
under its data set's Specific Character Set (PS3.5 §6.1.2.3), against DCMTK's
`dcmdump -ll error +L -Un +U8`, which converts every such value to UTF-8. It runs on every file
whose undecoded listing is at parity, `dump = "parity"` or a skip that has started to hold, and
leaves to that comparison what it has compared. No manifest field: every such file must pass.

- Every file, not only those that declare a character set: a file without one is in the default
  repertoire, ISO-IR 6 (PS3.5 §6.1.2.2), and bytes it does not define are a disagreement to
  find there as anywhere.
- The rules of the undecoded comparison apply, and two more: Specific Character Set (0008,0005)
  is not compared, as `dcmdump +U8` rewrites it as `ISO_IR 192`, the set it converted to; and a
  value whose text the character set governs is compared by its text, not its length, as
  `dcmdump +U8` gives the length of the value converted to UTF-8.
- `dcmdump +U8` converts all of a file or none of it. Where it refuses, the file is exempt if
  DCMTK's reason is one of the two below, and our decoded listing is the undecoded one, so that
  no text we decode goes unchecked; anything else fails the run. Each run lists the files each
  exemption excused, and a run over the whole corpus fails on an exemption that excused none.
  - *Unsupported character set* (`Cannot select source character set`): DCMTK 3.7.0 does not
    convert from a single `ISO 2022 IR 100`, an 8-bit code that PS3.5 §6.1.2.5.4 allows without
    code extensions and that we decode; from `ISO IR 100`, no defined term, which we do not
    decode either; nor from a Specific Character Set of VR UN, whose bytes it takes for
    numbers. Only where the file's text is all ASCII, the same in any of these sets: that we
    decode nothing is then right, not merely the same as stored. The corpus file in a single
    `ISO 2022 IR 100` holds ASCII only, so our decoding of that set is not checked against
    DCMTK.
  - *Bytes the character set does not define* (`Cannot convert character encoding`): in the
    corpus, bytes above 0x7F in a data set without Specific Character Set. We show such a value
    as its bytes read as UTF-8, as undecoded.

DCMTK 3.7.0 maps two characters of GB 2312 (ISO 2022 IR 58) otherwise than we do: 0xA1A4 to
U+30FB KATAKANA MIDDLE DOT and 0xA1AA to U+2015 HORIZONTAL BAR, where our table, from the WHATWG
Encoding Standard's index, has U+00B7 MIDDLE DOT and U+2014 EM DASH. No corpus file holds GB 2312
text; one that does will report them. JIS X 0208 0x2140 is U+FF3C FULLWIDTH REVERSE SOLIDUS in
both.

## DICOM JSON Model: parity with `dcm2json`

`--parity` also compares the DICOM JSON Model of every file that parses (REQ-OBJ-0013), as
`dcmkit dump --format json` writes it (`Json::dataset`, the default encoding), with DCMTK's
`dcm2json -ll error -fc`: compact, binary values as `InlineBinary`, IS and DS as numbers where
they are valid (its defaults), the File Meta Information left out on both sides (#124). Both
are parsed and compared as JSON values, attribute by attribute and item by item; the first
difference is reported with its path (each enclosing sequence's tag and item index) and both
attributes. Rules in `harness/src/json_parity.rs`.

- **Encapsulated Pixel Data:** `dcm2json` has no inline form for it ("JSON InlineBinary encoding
  not supported for compressed pixel data"), and its bulk-data mode (`+b`) does not finish on
  every corpus file. A file whose top-level Pixel Data (7FE0,0010) is encapsulated is therefore
  given to it as a temporary copy cut at the offset where that element starts, as the token
  reader finds it in the data set (from its start in a bare data set read raw), and our JSON is
  compared without Pixel Data and every top-level element after it, which the cut removes
  (Data Set Trailing Padding (FFFC,FFFC), a private group). Pixel Data itself is not compared.
  A file with encapsulated Pixel Data inside a sequence item cannot be cut so, and is skipped.

What is not compared, because the tools write the same fact differently:

- The value of Specific Character Set (0008,0005), at every level: `dcm2json` converts the
  text to UTF-8 and rewrites it as `ISO_IR 192`. Its presence is compared.
- How a number is written: numbers are compared by value, `10.00` as `10`; FL by its 32-bit
  value, as `dcm2json` writes nine significant digits and we the fewest that give it back.
- An element without a value in `dcm2json`'s JSON, in whichever form: `"Value":[null]` (all
  values `null`), `"Value":[]`, `""`, a PN object without groups, `"InlineBinary":""`, a
  sequence's `"Value":[]`. REQ-OBJ-0013 writes no `Value` then (PS3.18 §F.2.5), and these are
  equivalences for `dcm2json`'s side only: on ours, such a form is a difference, as is an
  empty PN component group, and only a value or group the rules here empty (a PN group of
  trailing `^` alone) counts as empty; a `null` beside such a value is empty too.
- Trailing component delimiters `^` of each PN component group, trimmed on both sides:
  `dcm2json` drops them, we keep them (#163, #182). A group left empty is no group.
- The VR of an element the dictionary gives several ("US or SS", "US or OW", "OB or OW"), which
  each tool resolves otherwise under Implicit VR: in a data set read in Implicit VR (its
  transfer syntax, or the one inferred for a bare data set), and in the items of a UN of
  undefined length, which are Implicit VR in any transfer syntax (PS3.5 §6.2.2), such an
  element is compared by the bytes of its value field, our numbers encoded little endian against its `InlineBinary`
  (PS3.18 §F.2.7), or both encoded where both are numbers. But our US against its SS is a difference
  for "US or SS", with the exceptions of the dump comparison: `dcm2json` writes US where it has not
  decided, and SS only by Pixel Representation. In Explicit VR, or for a VR the
  dictionary does not list for the element, a different VR is a difference.

Differences between the editions of the two data dictionaries are not normalized: an element
one of them lacks, or gives another VR, shows as a difference. None showed up.

**Only for `bad` files**, as in the dump comparison: spaces DCMTK removed from inside a UID, and
an odd-length binary value DCMTK padded by one zero byte.

A file `dcm2json` refuses is a difference, unless the refusal is one of two exemptions, matched
on DCMTK's reason, never on a file, and only where a condition of the file holds. Each run lists
the files each exemption excused, and a run over the whole corpus fails on an exemption that
excused none.

- *Unsupported character set* (`Cannot select source character set`): as for `dcmdump +U8`
  above, DCMTK 3.7.0 does not convert from the file's Specific Character Set. Only where every
  value of a text VR is ASCII, at every depth.
- *Text beyond the default repertoire* (`SpecificCharacterSet (0008,0005) element absent`):
  a value holds bytes beyond ISO-IR 6 in a data set without Specific Character Set (PS3.5
  §6.1.2.2). Only where our JSON writes at least one value of a text VR as `UN` with its bytes
  as `InlineBinary` (PS3.18 §F.2.2), which is how REQ-OBJ-0013 writes text it does not decode.

Any other refusal, and any difference these rules do not cover, is a skip in the manifest
(`expect.dcm2json`), with the reason: a file DCMTK cannot read, a value `dcm2json` cannot
write, encapsulated Pixel Data in a sequence item.

## Validator findings: parity with `dciodvfy`

`--dciodvfy` compares the validator's findings on every file the recovering read takes, read as
in [Validation categories](#validation-categories), with those of `dciodvfy -new`, the validator
of David Clunie's dicom3tools (#291, #974). These kinds of finding are compared, element by
element; the others, presence among them, are not:

- **Value formats** (REQ-VAL-0005): our V0301 to V0304 of severity warning or error (not V0305,
  information) against dciodvfy's `Value invalid for this VR` and `Value dubious for this VR`.
- **Enumerated Values and Defined Terms** (REQ-VAL-0006, REQ-VAL-0009): our V0401 and V0402, and
  V0403 and V0404, the Photometric Interpretation by the transfer syntax, against its `Unrecognized
  enumerated value` and `Unrecognized defined term`.
- **VRs** (REQ-VAL-0004): our V0201, and V0205 where it is about the VR, against its `Explicit
  value representation doesn't match data dictionary`.
- **Value multiplicities** (REQ-VAL-0004): our V0202, and V0205 where it is about the VM, against
  its `Bad attribute Value Multiplicity = … Required by Dictionary` (the line `… for Type … -
  Module=` that follows restates it and is not a finding of its own).
- **Value lengths** (REQ-VAL-0004): our V0203 against its `Value length does not match value
  representation`.
- **The VR of Pixel Data** (REQ-VAL-0004): our V0208 on Pixel Data (7FE0,0010) against its `Value
  Representation for encapsulated compressed PixelData is not Other Byte` and `Invalid Value
  Representation - VR = OB, … Bits Allocated = 16 exceeds 8`.
- **The form of Pixel Data** (REQ-VAL-0010): our V0210 on Pixel Data against its `Specification
  of fixed value length for PixelData element in top level Dataset is illegal in encapsulated
  transfer syntax`, which it prints for a value of length zero too.

Of V0201 to V0210, each was tried on the corpus and on files made for the purpose; what
`dciodvfy -new` printed is all that is known of it:

| Rule | Compared | Why not, or the limit |
|------|----------|-----------------------|
| V0201 | yes | for private elements it holds to a table of its own (exempted, below) |
| V0202 | yes | it checks a VM only for attributes of the IOD's modules (`Module=`); on any other it prints `Attribute is not present in standard DICOM IOD`: a V0202 of ours there would fail the file until judged |
| V0203 | yes | |
| V0204 | no | information, and dciodvfy has no message for a known tag encoded as UN |
| V0205 | yes | with V0201 (the VR) and V0202 (the VM) |
| V0206 | no | it reads (0008,0300) as any sequence and checks none of its definitions |
| V0207 | no | it checks no item count of a private sequence against a definition |
| V0208 | Pixel Data only | for Waveform Data it prints only OB where Waveform Bits Allocated is above 8 (not OW at 8); none of the VRs Pixel Representation selects (Pixel Padding Value, the LUT Descriptor, …), which it takes as "US or SS" either way |
| V0209 | no | needs a private dictionary the caller gives; the harness gives none |
| V0210 | Pixel Data only | it prints nothing of Float Pixel Data and Double Float Pixel Data under an encapsulated transfer syntax |

A finding is keyed by its kind and the path of its element: tags and item indices from zero, an
element of group 0002 at the top level being one of the File Meta Information. dciodvfy numbers
items from one, puts the number of the value after the last tag (dropped), and may print one
line per bad character, often twice: the lines of one key are one finding. A path is read tag by
tag, a private creator in quotes included, never split on `/` (a creator may hold one). Severity
is not compared: dciodvfy calls an error what this validator's policy calls a warning (the
ACR-NEMA forms, NULL padding).

The comparison is per element, and that is its limit: it says that both sides find something
wrong with a value of the element, not that they find the same thing. Which value is at fault is
not compared (dciodvfy's value numbers are dropped), nor which of V0301 to V0304 we report: a
key both sides have is one agreement, whatever our rules there. A key only we have is classified
finding by finding, so that an exemption excuses it only if it excuses each of our rules there.

A finding of one side only fails the file unless an exemption explains it. The exemptions are in
`harness/src/dciodvfy.rs`, each with its reason and the clause of PS3 it rests on, and matched on
what either side read or said (the message, the attribute, the IOD, the value), never on a file,
so that a new corpus file is classified by them too. The summary counts the agreements and what
each exemption excused; `--report` prints for each file (`DCIODVFY <id>`) what agreed, what was
excused by which exemption, and what differs. A run over every file fails on an exemption that
excused nothing, so that fixing a gap of ours forces removing its exemption.

- **Not seen by dciodvfy:** it crashed before it named an element (the file is not compared):
  a failed assertion, in the form of Cygwin (`assertion "…" failed`) or glibc (`Assertion `…'
  failed.`), or an end by a signal or with a status of 128 and up; it stopped
  reading the data set (`Dicom dataset read failed`), and our finding is at or after the
  top-level element the error line before names, or about an element it reports missing; it
  found no IOD (`Information Object Not found`: no SOP Class UID in the data set), where we take
  the File Meta Information's, for enumerated values.
- **Not seen by us:** our read stopped, and the element is not in what it kept: at a delimiter
  with a non-zero length (#491), or at another defect of the input; a standard sequence encoded
  as UN, whose items dciodvfy reads (#492); in Implicit VR, the items of a private element we
  hold as UN, which dciodvfy reads as a sequence (#493, about one of undefined length, which can
  only be a sequence); otherwise a private element we hold as UN, read without a VR, or an
  element in its items (we read with the public dictionary, dciodvfy with its own private one,
  which gives LO to some binary values, or SQ: the Linux build, whose length arithmetic differs,
  goes on into the items of a GEIIS sequence the Cygwin one stops at, and names the sequence
  without its creator, so the match is on what we read, not on dciodvfy's path).
- **dciodvfy and the VRs, VMs and Pixel Data:**
  - a Private Creator encoded as UN, which it reads as LO (PS3.5 §6.2.2: "The UN VR shall not be
    used for Private Creator Data Elements");
  - a private element's VR, which it takes from its own table of private attributes (PS3.5
    §7.8.1 gives none; we check one only against a private dictionary, V0209, or the data set's
    own, V0201);
  - the values of an element counted under a VR it should not have, where we report the VR
    (PS3.5 §6.4);
  - the VR of defined-length Pixel Data in an encapsulated transfer syntax, which it takes for
    native whereas §A.4 makes it OB;
  - V0208 inside private sequences, at any depth, which we do not report on purpose (PS3.5
    §7.8.2: the standard elements there use the VRs PS3.6 defines, and their semantics and the
    definition of their attribute values are implementation dependent, so nothing selects a VR).
    On made-up files it reports the VR of Pixel Data there; for the two GE files with a
    compressed icon in (0009,1110) it prints nothing.
- **dciodvfy's own rules:** a PN without `^` as a "Retired Person Name form" (the PN row of
  PS3.5 Table 6.2-1: "Trailing null components and their delimiters may be omitted"; PS3.5 has no
  retired form); a UID "0" (PS3.5 §9.1 allows a
  single-digit 0 component); an element of group 0005 read as a Private Creator of VR LO (group
  0005 is no private group, PS3.5 §7.1, so its encoded VR stands); breaches of ours that all lie
  in a value's trailing run of NULs, spaces, CRs and LFs of more than one byte, which dicom3tools
  drops as it reads (a single trailing NULL or SPACE it keeps, and dciodvfy flags); a DA
  or DT whose month or day is off the calendar, which dciodvfy does not check; lists PS3.3 2026e
  does not give or does not apply there: Coding Scheme Designator (§8.2), CT Image Type value 4
  outside multi-energy CT (§C.8.2.1.1.1), a zero-length optional Image Type value
  (§C.7.6.1.1.2), Number of Frames in an IOD without the Multi-frame Module (we report V0106),
  the Rescale Type of a derived Enhanced CT frame (§C.8.15.3.10), native YBR_FULL_422 outside
  ultrasound (§C.7.6.3.1.2); and lists it does not hold to or holds otherwise: Exposure Modulation
  Type, Patient Position, a Planar Configuration present against its condition.
- **Our gaps, each tracked:** lists given as tables (#488), Body Part Examined by reference to
  PS3.16 Annex L (#489), constraints in prose (#490), the NM Frame
  Increment Pointer (#305, #303).

**Installing dciodvfy.** CI builds it from the pinned upstream source snapshot of dicom3tools
(`.github/workflows/dciodvfy.yml`, weekly, on demand, and on a PR that changes what it
compares). On Windows, unpack the `winexe` zip of the same snapshot,
`dicom3tools_winexe_1.00.snapshot.20261125045859.zip` from
<https://www.dclunie.com/dicom3tools/workinprogress/>, under `target/tools` with the Cygwin
DLLs it ships beside the executables, and point `DCIODVFY` at it:

```sh
export DCIODVFY=$PWD/target/tools/dicom3tools-20261125/dciodvfy.exe
cargo xtask corpus test --dciodvfy --only dciodvfy
```

On Linux or macOS, build it as the workflow does, or put a `dciodvfy` on the PATH; another
version may report otherwise.

## `dcmkit dump --raw`

The comparisons with DCMTK check the library's listing; `dcmkit dump`, the command, is checked
too (#195). Every file that parses is listed by the `dcmkit` binary with `dump --raw`, which
must print `Listing::undecoded()` byte for byte: text as stored, its bytes read as UTF-8, U+FFFD
for what is not. It needs no DCMTK, and runs with or without `--parity`. Where the undecoded
listing is at parity with `dcmdump`, `--raw` therefore agrees with DCMTK as far as that
comparison goes — ASCII, ISO 2022 and UTF-8 text alike — but for bytes that are no UTF-8, which
`dcmdump` writes unchanged. `cargo xtask corpus test` builds the binary first, in the harness's
profile (`harness`), beside the harness's executable, where the harness looks for it; `$DCMKIT`
names another.

A run over the whole corpus fails unless the command ran on a file in `ISO_IR 100` with text
beyond ASCII (U+FFFD in its listing) and on one in ISO 2022 code extensions with an escape
sequence in its text (PS3.5 §6.1.2.5), so that the check cannot pass on ASCII alone. Each run
lists the files of both kinds it covered. No manifest field: every file that parses must pass.
