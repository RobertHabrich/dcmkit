# dcmkit

Modern, correctness-first DICOM library and tooling in Rust.

Pillars: **correctness** (tests + static analysis), **performance**, and **ergonomics** (simple
defaults, extensible internals). Before 1.0 a release may break the API — see the
[roadmap](docs/roadmap.md), the working agreement in [`CLAUDE.md`](CLAUDE.md), the process docs
under [`docs/process/`](docs/process/), and the standard-anchored requirements under
[`spec/`](spec/).

## Workspace layout

| Path | Contents |
|------|----------|
| `crates/dcmkit` | The library, one crate; the directories below are its modules (`dcmkit::parser`, `dcmkit::object`, …) |
| `crates/dcmkit/src/core` | Primitives: data-element tags, Value Representations and UIDs |
| `crates/dcmkit/src/dictionary` | Data dictionary (PS3.6), the command elements of PS3.7, the context groups of PS3.16 the library uses (`cid`) and the Value Types of SR Content Items (`sr`, PS3.3), generated from the vendored standard |
| `crates/dcmkit/src/encoding` | Transfer syntaxes and Explicit VR Little Endian element codec |
| `crates/dcmkit/src/object` | In-memory model: data sets, file meta, files; their human-readable listing and DICOM JSON Model |
| `crates/dcmkit/src/parser` | Reading Part-10 DICOM files |
| `crates/dcmkit/src/codecs` | Pixel data: what the pixel data of an image is, by the attributes that describe it, checked (size, how samples are stored and what they mean, size of a frame), and the frames of uncompressed Pixel Data, in memory or left unread; the frames of any image through the codec for its transfer syntax, so far those of RLE Lossless, JPEG Baseline, Extended and Lossless, JPEG-LS, Deflated Image Frame Compression, JPEG 2000, with the feature `jpeg-xl` JPEG XL, and Encapsulated Uncompressed, or one of your own; frames encoded as RLE Lossless, JPEG Baseline, JPEG Lossless, JPEG-LS Lossless and JPEG 2000 Lossless; the samples of a frame as numbers, color by pixel or by plane; YCbCr converted to RGB; frames, grayscale and color, rendered for display; whole files and data sets transcoded to and from the compressed transfer syntaxes |
| `crates/dcmkit/src/iod` | IOD, module and macro tables (PS3.3), SOP Class → IOD mapping and the keys of the Query/Retrieve Information Models (PS3.4), generated from the vendored standard |
| `crates/dcmkit/src/query` | Queries of the Query/Retrieve Service Class (PS3.4 Annex C) without the network: the Patient and Study Root models with the keys of each level, typed matching keys read from and written to Identifiers, and an in-memory matcher |
| `crates/dcmkit/src/validate` | Validation of a data set against the IOD of its SOP Class (PS3.3, PS3.5 §7.4), with findings by rule, severity and tag path, as JSON too |
| `crates/dcmkit/src/deid` | De-identification of data sets by the Basic Application Level Confidentiality Profile and its attribute-level options (PS3.15 Annex E), with replacements consistent across a run and the method recorded (CID 7050); a table of the library's own for attributes the standard's does not list; the profile's actions (Table E.1-1), the concept names of the Clean Structured Content Option (Table E.3.4-1) and the safe private attributes (Table E.3.10-1), generated from the vendored standard |
| `crates/dcmkit/src/fileset` | File-sets (PS3.10 §8, PS3.3 Annex F): the directory records of a DICOMDIR filled from the instances of a set of files, each instance filed under its patient, study and series with the record type and keys PS3.3 §F.5 gives its SOP Class |
| `crates/dcmkit/src/net` | Network protocol (PS3.7, PS3.8): PDUs, association negotiation, the Upper Layer state machine, DIMSE-C command sets and their fragments, without any I/O; with the feature `tokio`, associations over tokio as requestor and acceptor, and a server of many at once |
| `crates/dcmkit/src/services` | Service classes (PS3.4) over those associations, as SCU and SCP: the Verification Service Class (C-ECHO); always on tokio, so only with the feature `tokio` |
| `crates/dcmkit-edit-oracle`, `crates/dcmkit-test-support` | Helpers of the tests, never published |
| `tools/dcmkit-cli` | The `dcmkit` CLI: `dcmkit dump` prints the elements of a DICOM file, `dcmkit conv` converts one between transfer syntaxes, compressed ones too, or writes one from the DICOM JSON Model, `dcmkit validate` validates files against the IOD of their SOP Class, `dcmkit echo` checks that a DICOM application entity answers a C-ECHO, `dcmkit listen` answers C-ECHO requests as a Verification SCP and with `--output-dir` stores what it receives, `dcmkit probe` tells which presentation contexts and negotiation items a DICOM application entity accepts, `dcmkit store` sends files to one by C-STORE, `dcmkit find` queries one by C-FIND, `dcmkit move` and `dcmkit get` retrieve from one by C-MOVE and C-GET |
| `docs/book` | The user guide, an mdBook (`mdbook build docs/book`) whose examples run as doc tests |
| `xtask` | Repository automation (table codegen, requirement/test traceability) |
| `standard/` | Vendored, edition-pinned DocBook XML of the DICOM standard (codegen input) |

To use the library, `cargo add dcmkit`, with the feature `tokio` for the network, `jpeg-xl` for
images in JPEG XL and `jiff` for conversions to that crate's date-time types; all are off by default. `dcmkit` also builds for `wasm32-unknown-unknown`; a page that makes UIDs needs
`getrandom`'s feature `wasm_js` in its own crate ([the guide](https://roberthabrich.github.io/dcmkit/getting-started.html#in-the-browser) says why). To use the command,
`cargo install --locked dcmkit-cli`, or
[download it built](https://roberthabrich.github.io/dcmkit/getting-started.html#installing-the-command)
for Windows, macOS or Linux. The [user guide](https://roberthabrich.github.io/dcmkit/) starts from
there (its source is [`docs/book`](docs/book/)), and the
[API docs](https://roberthabrich.github.io/dcmkit/api/dcmkit/) document every public item; both
are published from `main` on each merge.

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
cargo test --workspace --all-features
```

The property tests (`proptest`) run a fixed number of cases per property, which keeps the CI run
time. `PROPTEST_CASES` raises it for a soak run, for every property test of the workspace at once
(they take their configuration from `dcmkit-test-support`, an unpublished dev-only crate):

```bash
# 5000 cases per property instead of the 48 to 1024 the tests default to.
PROPTEST_CASES=5000 cargo test --workspace --all-features
PROPTEST_CASES=20000 cargo test -p dcmkit -- object::json
```

Under Miri the tests' own small counts always apply and the variable is ignored
(`.github/workflows/hardening.yml` sets it to 4 for the same reason).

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

# The workflow files (requires actionlint, https://github.com/rhysd/actionlint, the version that
# .github/scripts/check-workflows.sh pins).
actionlint -shellcheck= -pyflakes=

# The packages of crates.io, put together as a publish does it; nothing is uploaded.
cargo publish --workspace --dry-run
```

## Try it

`cargo install --locked dcmkit-cli` installs the `dcmkit` command, and each
[release](https://github.com/RobertHabrich/dcmkit/releases/latest) has it built for five targets; in a
clone of this repository, `cargo run -p dcmkit-cli --` runs it.

`dcmkit dump` prints the File Meta Information and data set of a DICOM file, one line per element
with its tag, VR, dictionary keyword, value length and a value preview:

```bash
dcmkit dump path/to/file.dcm
dcmkit dump --strict path/to/file.dcm   # fail on non-conformant encoding
dcmkit dump --raw path/to/file.dcm      # text as stored, not decoded
dcmkit dump --format json path/to/file.dcm
dcmkit dump --format json --lossless path/to/file.dcm   # keep the VR of values JSON cannot carry
```

```text
(0008,1140) SQ ReferencedImageSequence      (1 item)
  > item 0
    (0008,1155) UI ReferencedSOPInstanceUID     #14     [1.2.3.4.5.6.7]
(0009,0010) LO PrivateCreator               #8      [ACME 1.0]
(0009,1001) SH <private>                    #6      [SECRET]
(7FE0,0010) OB PixelData                    (encapsulated: 2 fragments, 10 bytes, offset table with 1 entry)
  > offset table #4 [0]
  > fragment 0 #6
  > fragment 1 #4
```

It reads Implicit VR Little Endian, Explicit VR Little and Big Endian, Deflated Explicit VR Little
Endian and the encapsulated transfer syntaxes, and a bare data set without the Part-10 header.
Sequences (defined and undefined length, nested) are listed with their items; private tags are
marked `PrivateCreator` or `<private>`, and tags the dictionary does not know `<unknown>`;
encapsulated Pixel Data is listed as its offset table and fragments (the compressed bit stream is
not decoded). Departures from the encoding rules that reading tolerates, such as odd value
lengths, are reported on stderr; `--strict` fails on them instead. Text is shown decoded in the
data set's Specific Character Set: the single-byte repertoires, UTF-8, GB18030 and GBK, and the
ISO 2022 code extensions with Japanese (JIS X 0201, 0208, 0212), Korean (KS X 1001) and Chinese
(GB 2312) text (PS3.5 §6.1.2.5); text under a term the standard does not define is shown as its
bytes. `--raw` shows all text as stored instead, its bytes read as UTF-8 with U+FFFD for those
that are not: the form DCMTK's `dcmdump` prints without `+U8`, which writes such bytes unchanged.
The listing is for people to read, not a stable format to parse; it is library API,
`dcmkit::object::listing::Listing`, so that other tools render a file exactly as `dcmkit dump` does.

`dcmkit dump --format json` prints the data set instead as the DICOM JSON Model (PS3.18 Annex F), the
stable machine-readable form, on one line:

```json
{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^JOHN"}]},"00280010":{"vr":"US","Value":[512]},"7FE00010":{"vr":"OW","InlineBinary":"NBLNqw=="}}
```

Values that do not conform to their VR are still encoded, as faithfully as the model allows (a DS
that is no number as a string, for example); with `--strict` they fail instead. Text that does not
decode in its character set and binary values of partial length, which no JSON value carries,
are written as VR `UN` with their bytes as `InlineBinary` (PS3.18 §F.2.2). The encoding is
library API too, `dcmkit::object::json::Json`, with bulk data inline as `InlineBinary` by default
or replaced by a `BulkDataURI` the caller chooses per element, and a `lossless()` option that
keeps the VR of those elements as well, and empty trailing person name groups, at the cost of a
departure from §F.2.2. `dcmkit dump --format json --lossless` prints that form; with `--strict`,
which takes precedence, those values still fail.

`dcmkit::object::json::JsonDecoder` reads the model back: one object into a data set, or the
array of results a DICOMweb search returns into several, with each `BulkDataURI` fetched through
a resolver the caller supplies. Text is encoded back in the Specific Character Set the JSON
declares. Decoding is strict about the model (keys in ascending order, each value of the JSON
type its VR maps to, integers in range, padded base64) and fails with an error naming the
attribute and the item it is in; it accepts `InlineBinary` under any VR but SQ, as `lossless()`
writes it. What the encoder writes, non-conformant values included, decodes to the same elements
(those written as `UN` as UN, with their bytes), with one exception: a sequence item encoded on
its own does not carry the character set it inherited, so its text is encoded back in the
default repertoire, and text beyond it fails the decoding.

```rust
let text = Json::dataset(&file.dataset).to_json()?;
let set = JsonDecoder::new().dataset(&text)?;
```

`dcmkit conv` converts a DICOM file to another transfer syntax — Implicit VR Little
Endian, Explicit VR Little or Big Endian, or Deflated Explicit VR Little Endian — named by keyword
(in any case) or UID, or GE's private one (1.2.840.113619.5.2: Implicit VR Little Endian with
big-endian Pixel Data), which has no keyword and is named by UID — and writes it as a Part-10
file with a File Meta Information group:

```bash
dcmkit conv --ts ExplicitVRLittleEndian in.dcm out.dcm
dcmkit conv --ts 1.2.840.10008.1.2.1.99 in.dcm out.dcm   # deflated, by UID
dcmkit conv --ts 1.2.840.113619.5.2 in.dcm out.dcm   # GE's private syntax, UID only
dcmkit conv --raw dataset.bin out.dcm   # a bare data set, in its inferred encoding
dcmkit conv --sequence-length undefined in.dcm out.dcm
dcmkit conv --ts DeflatedExplicitVRLittleEndian --deflate-level 9 in.dcm out.dcm
```

The values do not change; binary values are swapped for big endian, and Group Lengths are
recomputed (`dcmkit::parser::transcode`). Elements of the groups 0000, 0002, 0001, 0003, 0005,
0007 and FFFF found in the data set, at any depth, which a stored data set shall not hold, are left
out, with a warning for each. A value from Implicit VR too long for the 16-bit length of its VR in
Explicit VR is written with VR UN there (PS3.5 §6.2.2), also with a warning. Without `--ts` the file
keeps its transfer syntax.
Sequences and items are written with defined lengths unless `--sequence-length undefined` asks for
delimiters, or `keep` for the form each was read with. `--deflate-level` (0 to 9, 6 by default)
sets how hard a deflated data set is compressed; any level reads back the same, and it changes
nothing for the other targets. The new file declares this library as its
implementation and has a zero File Preamble. A bare data set is read only with `--raw`; the
Pixel Data is decoded or encoded where the transfer syntax asks for it. Nothing is written
when reading or converting fails.

It also compresses, to the transfer syntaxes the library has an encoder for: Encapsulated
Uncompressed, RLE Lossless, JPEG Lossless, JPEG-LS Lossless, JPEG 2000 Lossless and JPEG Baseline, and
reads compressed files, those in JPEG Extended, JPEG-LS Near-Lossless, JPEG 2000, JPEG XL and Deflated Image Frame Compression too:

```bash
dcmkit conv --ts RLELossless in.dcm out.dcm
dcmkit conv --ts ExplicitVRLittleEndian compressed.dcm native.dcm
dcmkit conv --ts JPEGBaseline8Bit --allow-lossy --jpeg-quality 85 in.dcm out.dcm
```

JPEG Baseline is lossy, so it needs `--allow-lossy`; its result is a new instance, with a new SOP
Instance UID unless `--lossy-uid keep` is given (which departs from PS3.3 §C.7.6.1.1.5). A file
already in the target transfer syntax keeps its frames, and a lossy image converted to a lossless
syntax is decoded exactly. A target without an encoder, or one that cannot hold the image, is exit
status 2 with the reason and no file.

A large file is not read into memory whole: the frames of its Pixel Data are read, converted and
dropped one at a time, so converting a big multi-frame image to a compressed syntax needs about
what the result takes, twice, not the file as well. The Pixel Data of the result, as the library
limits it to 2 GiB, and the finished file are still in memory, as is Pixel Data that stays as it is
(between uncompressed transfer syntaxes); input that cannot seek, such as a pipe, is read whole.

Images in JPEG XL are the exception to every limit on memory, in `dcmkit render` and `dcmkit store
--transfer-syntaxes` too: the decoder does not bound its memory, which can be far more than the image
takes. Images of more than 29 million pixels are refused. Where files from strangers are converted, limit the memory of the process
([#990](https://github.com/RobertHabrich/dcmkit/issues/990)).

`dcmkit conv --from json` writes a Part-10 file from a DICOM JSON Model document (PS3.18 Annex F)
instead, the inverse of `dcmkit dump --format json`: a JSON object, or an array of exactly one.

```bash
dcmkit dump --format json in.dcm > in.json
dcmkit conv --from json --ts ImplicitVRLittleEndian in.json out.dcm
dcmkit conv --from json --bulk-data-dir bulk/ in.json out.dcm
```

Its group 0002 attributes go into the File Meta Information, which the writer completes as for
any file (PS3.10 §7.1). The transfer syntax is the one `--ts` names, else the document's Transfer
Syntax UID (0002,0010), else Explicit VR Little Endian. An encapsulated transfer syntax, such as
`JPEGBaseline8Bit`, is written only when the document's Pixel Data is encapsulated, and an
uncompressed one only when it is not: nothing is compressed or decompressed. A `BulkDataURI` that
is a relative reference or a `file:` URI is read from a local file, the whole file being the value,
resolved against the document's directory or `--bulk-data-dir`; a file outside that directory,
after `..` and symbolic links, is refused unless `--bulk-data-anywhere`, so that a document from
elsewhere cannot copy local files such as keys into the file written. Other schemes (`http`,
`https`), hosts and network shares are refused even then: only local files are read.

`dcmkit validate` validates files against the IOD of their SOP Class (`dcmkit::validate`): the
presence of attributes by type, the VR, VM and format of each value, the Enumerated Values
and Defined Terms of the IOD's modules, and the Photometric Interpretation against the transfer
syntax. It prints per file the findings by rule, severity and tag
path, or with `--format json` one JSON array of the reports, and exits with 1 when any finding is
an error or a file cannot be read. `--private-dictionary FILE` checks private data elements too,
against a private dictionary in DCMTK's `.dic` format:

```bash
dcmkit validate path/to/file.dcm
dcmkit validate --format json --max-findings 100 a.dcm b.dcm
dcmkit validate --private-dictionary vendor.dic path/to/file.dcm
```

## Reading metadata without the bulk values

`dcmkit::parser::read_file_from` reads from any `Read + Seek` source, such as a `BufReader<File>`,
and `ReadOptions` keep it to the headers, so that indexing a file costs its header size, not its
file size:

```rust
let options = ReadOptions::new()
    .with_defer_values_above(4096) // larger values and encapsulated fragments are skipped
    .with_stop_before(tags::PIXEL_DATA); // and nothing from Pixel Data on is looked at
let mut source = BufReader::new(File::open(path)?);
let file = read_file_from(&mut source, options)?;
// Later, what was left unread: one element, or the whole data set.
let loaded = file.dataset.load_deferred(&mut source)?;
```

A data set that a read stopped in knows from which tag on it is unread (`Dataset::unread_from`),
as one does that a recovering read got of a damaged file: validation does not take what was not
read for absent, and the writer refuses it unless `file.clear_unread()` says that it is meant as it
is.

A value left unread records its offset and length in the source, and loads to what an eager read
gives. A deflated data set has no offsets in the source, so its values are read whatever the
threshold.

## Building and editing a data set

The typed setters of `dcmkit::object::Dataset` take the VR from the dictionary, delimit and pad the
value, and refuse what is not a conformant value of the VR; nothing is truncated or repaired:

```rust
let mut set = DatasetBuilder::with_character_set(SpecificCharacterSet::IsoIr100)
    .sop_class_uid(uids::CT_IMAGE_STORAGE)
    .sop_instance_uid("1.2.3.4")
    .patient_name("Müller^Hans")
    .build()?;
set.set_u16s(tags::ROWS, &[512])?;
set.set_date(tags::STUDY_DATE, "20261104".parse()?)?;
set.push_item(tags::REFERENCED_SERIES_SEQUENCE, Dataset::new())?
    .set_uid(tags::SERIES_INSTANCE_UID, "1.2.3")?;
set.set_str(tags::STUDY_DATE, "tomorrow").unwrap_err(); // InvalidValue
```

Editing what was read works the same, next to values that still borrow from the file, and the
Group Length of a group edited goes rather than being written wrong. Test data that must not
conform takes the raw path, which validates nothing:
`set.insert(DataElement::bytes(tag, vr, bytes))`.

## Editing a file without touching the rest

`dcmkit::parser::edit_file` replaces, removes, or inserts elements of a Part-10 file at any depth
and leaves every other byte as it was — a deliberately broken test file stays broken everywhere
but in the edit. Only the lengths enclosing an edit change, by its change in size: those of
defined-length sequences and items, and a Group Length of the group concerned where there is one.

```rust
let at = TagPath::element;
let anonymous = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"ANONYMOUS "[..]);
let removed = DataElement::bytes(tags::PATIENT_IDENTITY_REMOVED, Vr::Cs, &b"YES "[..]);
let edits = [
    Edit::replace(at(tags::PATIENT_NAME), anonymous),
    Edit::remove(at(tags::PATIENT_BIRTH_DATE)),
    Edit::insert(TagPath::default(), removed), // the top-level data set
];
let edited = edit_file(&bytes, &edits, &ReadOptions::new())?.bytes;
```

A replacement keeps the element's header and must have the VR it was read with. A damaged file is
edited up to its first defect and copied from there; a deflated data set is edited inflated and
deflated again. What cannot be edited so is refused with an `EditError`.

## Reading a DICOMDIR's directory

`dcmkit::object::dicomdir::Directory` follows the offsets that link a DICOMDIR's directory records
(PS3.3 Annex F) into a tree — patients, their studies, series and instances — with each record's
type, Referenced File ID, and referenced SOP Class, SOP Instance and Transfer Syntax UIDs, and
all its other elements. A directory that does not hold together is reported, not refused: each
offset outside the file, past where a recovering read stopped, at no record, looping back, or
naming a record already placed is dropped with a numbered diagnostic (`D0101`…), and each record
no offset reaches is kept and reported, while the rest of the tree is built all the same.

```rust
let read = read_file_recovering(&bytes, ReadOptions::new())?;
let directory = Directory::new(&read.file, bytes.len() as u64, read.stopped_at);
for patient in directory.roots() {
    for study in patient.children() { /* … */ }
}
for diagnostic in directory.diagnostics() {
    eprintln!("{diagnostic}"); // e.g. D0104: … names byte offset 2316, where no directory record starts
}
```

The offsets name positions in the file, which the reader records for every sequence item
(`Dataset::item_offset`). Writing a DICOMDIR again with other sequence or item lengths moves its
records without updating them, and its directory then reports offsets at no record.

## License

Dual-licensed under either [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option. The
library's character set tables are made from data under the Unicode License v3 and the BSD 3-Clause
License, and its tables quote the DICOM Standard, which is copyright NEMA and which these licenses
do not cover: see [`THIRD-PARTY.md`](crates/dcmkit/THIRD-PARTY.md).
