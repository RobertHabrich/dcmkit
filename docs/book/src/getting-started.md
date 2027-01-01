# Getting started

`dcmkit` is a correctness-first DICOM library in Rust: it reads and writes Part-10 files
(PS3.10) and bare data sets, and gives typed access to their values. Its typed setters refuse
values that do not conform, and it never repairs a value silently. It is implemented from the
standard; each rule it applies cites its part and section of PS3.x.

## The modules

The library is one crate, `dcmkit`. Each layer of it is a module, which uses only layers below it:

| Module | What it holds |
|--------|---------------|
| `dcmkit::core` | Tags (`Tag`), Value Representations (`Vr`), UIDs |
| `dcmkit::dictionary` | The data dictionary of PS3.6, with the command elements of PS3.7: a constant for every tag (`tags::PATIENT_NAME`) and UID (`uids::CT_IMAGE_STORAGE`); the context groups of PS3.16 the library uses (`cid::DEIDENTIFICATION_METHOD`); the Value Types of SR Content Items (`sr::ValueType`) |
| `dcmkit::encoding` | Transfer syntaxes (`TransferSyntax`), element headers, deflate (`DeflateLevel`) |
| `dcmkit::object` | The in-memory model: `Dataset`, `DataElement`, `DicomFile`; typed values, character sets, the DICOM JSON Model, DICOMDIR |
| `dcmkit::parser` | Reading and writing files: `read_file`, `write_file`, `transcode`, `edit_file`, `read_for_edit` |
| `dcmkit::codecs` | What the pixel data of an image is, by the attributes that describe it, checked: its size, how its samples are stored and what they mean, and the size of a frame (`PixelDescription`, `PhotometricInterpretation`); the frames of uncompressed Pixel Data, in memory or left unread (`NativeFrames`), and those of any image (`ImageFrames`), compressed ones decoded by the codec for their transfer syntax: so far those of RLE Lossless, JPEG Baseline, Extended and Lossless, JPEG-LS, Deflated Image Frame Compression, JPEG 2000, with the feature `jpeg-xl` JPEG XL, and Encapsulated Uncompressed, or one of your own (`CodecRegistry`, `Decoder`, `Encoder`), and frames encoded as RLE Lossless (`RleLossless`), JPEG Baseline (`JpegBaselineEncoder`), JPEG Lossless (`JpegLosslessEncoder`), JPEG-LS Lossless (`JpegLsEncoder`) and JPEG 2000 Lossless (`Jpeg2000Encoder`); or as they are stored, which takes no codec; the samples of a frame as numbers of the type you want, color by pixel or by plane (`FrameSamples`); YCbCr converted to RGB (`to_rgb`); a frame, in gray or in color, as the 8-bit picture a screen shows, one of grayscale with a window of the data set or yours (`Renderer`); files and data sets transcoded to and from compressed transfer syntaxes (`Transcoder`); a JPEG file made a DICOM instance as it is (`JpegEncapsulator`) |
| `dcmkit::iod` | The IODs of PS3.3 with their modules and attributes, the IOD of each storage SOP Class (`iod_for_sop_class`), and the levels and keys of the Query/Retrieve Information Models (`query`) |
| `dcmkit::validate` | Validation of a data set or file against the IOD of its SOP Class (`validate`, `validate_file`), with findings by rule, severity and tag path, as JSON too |
| `dcmkit::query` | Queries of the Query/Retrieve Service Class without the network: the Patient and Study Root models and their levels (`Model`, `Level`), typed matching keys read from and written to Identifiers (`Query`, `Key`, `Matching`), and a matcher that applies a query to a data set and builds the response (`Query::matches`, `Query::response`) |
| `dcmkit::deid` | De-identification by PS3.15's Basic Application Level Confidentiality Profile and its options, except the two that alter pixel data (`Deidentifier`, `Profile`), in memory or through the minimal-change edit, which keeps a file's defects (`deidentify_bytes`), with replacements consistent across a run (`Mapping`); the actions per attribute (`action_for`) and per SR concept name (`content_rules_for`), and the safe private attributes (`safe_private_tag`) |
| `dcmkit::fileset` | File-sets: the directory records of a DICOMDIR filled from the instances of a set of files, by the record types and keys of PS3.3 Annex F (`FileSetBuilder`), and the record type of each SOP Class (`record_type_for_sop_class`) |
| `dcmkit::net` | The network protocol of PS3.7 and PS3.8: the PDUs, the negotiation of associations, the Upper Layer state machine, the DIMSE-C command sets and their fragments, without any I/O; with the feature `tokio`, associations over tokio as requestor and acceptor (`association::Association`), and a server of many at once (`server::Server`) |
| `dcmkit::services` | With the feature `tokio` only: the service classes of PS3.4 over those associations, as SCU and SCP; the frame of an SCP (`scp::Scp`, with its `Service`, `AcceptancePolicy` and `ContextSelector` hooks), the Verification Service Class, C-ECHO (`verification::echo`, `verification::Verification`), and the Storage Service Class as SCU, which sends stored data sets unchanged (`storage::Instance`, `storage::store`, `storage::StoreScu`), and as SCP, which gives received instances to an asynchronous handler (`storage::Storage`, `storage::StoreHandler`), by default one that writes Part-10 files (`storage::Directory`); C-FIND of the Query/Retrieve Service Class as SCU, which streams the matches (`query_retrieve::find`, `query_retrieve::FindRun`), and as SCP, which gives typed queries to an asynchronous handler (`query_retrieve::Find`, `query_retrieve::FindHandler`), by default one that matches records in memory (`query_retrieve::Records`); C-MOVE as SCU, which streams the progress of the sub-operations (`query_retrieve::move_to`, `query_retrieve::MoveRun`), and as SCP, which sends the instances an asynchronous handler names to the destination an AE registry resolves (`query_retrieve::Move`, `query_retrieve::RetrieveHandler`, `query_retrieve::AeRegistry`); C-GET as SCU, which takes the instances on the same association (`query_retrieve::get`, `query_retrieve::GetRun`), and as SCP (`query_retrieve::Get`) |

Add it to a project:

```sh
cargo add dcmkit                    # files
cargo add dcmkit --features tokio   # and the network
```

Three features, all off by default, bring a dependency each: `tokio`, for associations and the
service classes, `jpeg-xl`, for [images in JPEG XL](reading.md#images-in-jpeg-xl), and `jiff`, for
conversions to and from that crate's date-time types. The
[API docs](https://docs.rs/dcmkit) describe every item this guide
names. `dcmkit` needs Rust 1.95 or later; a release that needs a newer one says so in the changelog,
and does not count as breaking for it.

Before 1.0 a release may break the API; the
[changelog](https://github.com/RobertHabrich/dcmkit/blob/main/CHANGELOG.md) lists each break. This
guide is that of the repository's `main` branch, which can be ahead of the latest release.

## A first round trip

Build a data set, write it as a Part-10 file, read it back, and look at a value:

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};

let dataset = DatasetBuilder::new()
    .sop_class_uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
    .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
    .patient_name("Doe^John")
    .patient_id("12345")
    .build()?;
let file = DicomFile::new(FileMeta::default(), dataset);
let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
let path = std::env::temp_dir().join(format!("dcmkit-book-{}-start.dcm", std::process::id()));
std::fs::write(&path, &bytes)?;

let bytes = std::fs::read(&path)?;
let file = read_file(&bytes)?;
let name = file.dataset.get(tags::PATIENT_NAME).expect("written above");
assert_eq!(name.strings()?, ["Doe^John"]);
# std::fs::remove_file(&path)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

The rest of this guide takes those steps one at a time:

- [Reading files](reading.md): the normal, lenient read; strict reading; the recovering read of
  a damaged file; reading the headers only; a DICOMDIR's directory.
- [Typed values](typed-values.md): getting values as numbers, dates and names; character sets;
  setting values, and what the setters refuse.
- [Writing and transcoding](writing.md): `write_file` and its options, converting between
  transfer syntaxes, and editing a file without rewriting it.
- [The DICOM JSON Model](json.md): encoding and decoding PS3.18 Annex F.
- [Validation](validation.md): checking a data set against the IOD of its SOP Class, and the
  findings.
- [Validating from the command line](validate-command.md): `dcmkit validate`, its text and
  JSON output, and its exit status.
- [De-identification](deidentification.md): the Basic Profile of PS3.15 and its options, on a data
  set, a file and many files in one run, and what is left for you to check.
- [Querying](query.md): reading the Identifier of a C-FIND request as a query, building one,
  matching a data set and building the response.
- [Checking a connection from the command line](echo-listen-commands.md): `dcmkit echo` and
  `dcmkit listen`, C-ECHO as SCU and SCP, their output and exit statuses.
- [Probing a peer from the command line](probe-command.md): `dcmkit probe`, which presentation
  contexts and negotiation items a peer accepts, its report and exit status.
- [Storing from the command line](store-command.md): `dcmkit store` and the Storage SCP of
  `dcmkit listen`, C-STORE as SCU and SCP, their output and exit statuses.
- [Querying and retrieving from the command line](query-retrieve-commands.md): `dcmkit find`,
  `dcmkit move` and `dcmkit get`, C-FIND, C-MOVE and C-GET as SCU, their output and exit
  statuses.
- [Networking: the storage workflow](networking.md): the map of the network part for an
  application that replaces DCMTK's storage tools: a Storage SCP with a handler of your own, the
  Storage SCU, C-FIND and C-GET into a directory, the hooks, and the application's identity.
- [Writing an SCP](writing-an-scp.md): the frame of an SCP, `dcmkit::services::scp`: a C-ECHO
  SCP with the defaults, the acceptance policy, the context selector, a service of your own that
  honors C-CANCEL, and what the frame refuses.
- [Query/Retrieve services](query-retrieve-services.md): `dcmkit::services::query_retrieve`:
  C-FIND as SCU and as SCP over records in memory or a handler of your own, C-MOVE and how its
  Move Destination is resolved, C-GET, and cancelling each.
- [Error handling](errors.md): the error types, their offsets and stable codes.

The API documentation (`cargo doc --open`) has the details of every item; this guide shows how
they fit together.

## In the browser

`dcmkit` builds for `wasm32-unknown-unknown`, every codec included (`--features jpeg-xl`); CI
builds it so on every change. The one thing a page needs besides is a source of randomness, which
that target does not have by itself. `dcmkit` asks for it only to make a new UID: `Uid::generate`
and `UidGenerator::generate`, and what calls them, namely the default mapping of
[de-identification](deidentification.md) (UIDs and the date shift), the new UIDs of transcoding to a lossy syntax and of
`JpegEncapsulator`, and the File-set UID of a new DICOMDIR. Reading, writing, validating, decoding and
rendering need none. Without one, those calls return a `UidGenError` at run time, and the build
itself fails in `getrandom` (version 0.4) until you choose a source.

`dcmkit` does not choose it for you: the feature that uses the browser's `Crypto.getRandomValues`
pulls in `wasm-bindgen`, assumes a JavaScript host, and is meant for the final package only, not
for a library. In the crate that becomes the WebAssembly module, the application, turn it on:

```toml
[dependencies]
dcmkit = { version = "0.5", features = ["jpeg-xl"] }
getrandom = { version = "0.4", features = ["wasm_js"] }
```

On `wasm32-unknown-unknown` that feature alone is enough with `getrandom` 0.4; no `--cfg` flag is
needed (`getrandom` 0.3, which `dcmkit` does not use, asked for one). A crate that
runs outside a browser, in a WASI runtime, say, leaves the feature off.

CI builds `dcmkit` alone, which is not linked and so needs no implementation. It picks
`getrandom`'s opt-in backend `unsupported` for that one build, with
`RUSTFLAGS='--cfg getrandom_backend="unsupported"'`, so that the build does not have to add
`wasm-bindgen` to the lock file. Do not use it in a module that runs: every UID would fail.

## The command-line tools

The `dcmkit` command carries the tools built on the library as subcommands: `dcmkit dump` lists
a file's elements (`--format json` prints the DICOM JSON Model, `--lossless` with it keeps the VR
of values the model cannot carry, `--raw` shows text as stored rather than decoded), and
`dcmkit conv` converts a file between transfer syntaxes, compressing or decompressing its images where
it has to ([Compressing and decompressing the images of a
file](writing.md#compressing-and-decompressing-the-images-of-a-file)) (or, with `--from json`,
writes one from the DICOM JSON Model), and `dcmkit validate`
validates files against the IOD of their SOP Class ([Validating from the command
line](validate-command.md)); `dcmkit echo` checks that a DICOM application entity answers a
C-ECHO, and `dcmkit listen` answers C-ECHO requests ([Checking a connection from the command
line](echo-listen-commands.md)); `dcmkit probe` tells which presentation contexts and negotiation
items a DICOM application entity accepts ([Probing a peer from the command
line](probe-command.md)); `dcmkit store` sends files to one by C-STORE, and `dcmkit listen
--output-dir` stores what it receives ([Storing from the command line](store-command.md));
`dcmkit find` queries one by C-FIND, `dcmkit move` has it send what a query selects to an AE
title by C-MOVE, and `dcmkit get` retrieves that by C-GET into a directory ([Querying and
retrieving from the command line](query-retrieve-commands.md)).
`dcmkit encapsulate` makes a DICOM file of a JPEG file ([With dcmkit
encapsulate](writing.md#with-dcmkit-encapsulate)).
`dcmkit help` lists them, and `dcmkit help <command>` gives the
options of one.

```text
dcmkit dump path/to/file.dcm
dcmkit conv --ts ExplicitVRLittleEndian in.dcm out.dcm
dcmkit validate --format json a.dcm b.dcm
```

### Installing the command

With Rust, build it from crates.io, where it is a package of its own:

```sh
cargo install --locked dcmkit-cli
```

Without, download the archive for your system from the
[latest release](https://github.com/RobertHabrich/dcmkit/releases/latest) and unpack it. It holds
one directory with the command, a single file that needs no installation, its README and the
licenses.

| Archive | Runs on |
|---------|---------|
| `dcmkit-<version>-x86_64-pc-windows-msvc.zip` | Windows 10 or later, x64 |
| `dcmkit-<version>-aarch64-apple-darwin.tar.gz` | macOS 11 or later, Apple silicon |
| `dcmkit-<version>-x86_64-apple-darwin.tar.gz` | macOS 10.12 or later, Intel |
| `dcmkit-<version>-x86_64-unknown-linux-musl.tar.gz` | Linux of any distribution, x86-64 |
| `dcmkit-<version>-aarch64-unknown-linux-musl.tar.gz` | Linux of any distribution, ARM64 |

`SHA256SUMS`, beside the archives, shows whether a download is complete. In the directory of the
downloads, on Linux:

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

On macOS, compare the output of `shasum -a 256 <archive>` with the line in the file, and in
PowerShell that of `Get-FileHash <archive>` (capital or small letters make no difference).

Each file also has an attestation, a signed record that this repository's release workflow built it.
The [GitHub CLI](https://cli.github.com/) checks it:

```sh
gh attestation verify <archive> -R RobertHabrich/dcmkit --signer-workflow RobertHabrich/dcmkit/.github/workflows/release.yml --source-ref refs/heads/main
```

The command is not signed with a certificate of Apple or Microsoft, so macOS and Windows may warn
about it, or refuse to start it, when a browser downloaded it. Once you have checked the archive,
remove the mark the browser left, in the unpacked directory: on macOS with
`xattr -d com.apple.quarantine dcmkit`, on Windows with `Unblock-File dcmkit.exe`.
