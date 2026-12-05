# Getting started

`dicom` is a correctness-first DICOM library in Rust: it reads and writes Part-10 files
(PS3.10) and bare data sets, and gives typed access to their values. Its typed setters refuse
values that do not conform, and it never repairs a value silently. It is implemented from the
standard; each rule it applies cites its part and section of PS3.x.

## The crates

The library is a stack of small crates, each depending only on those before it:

| Crate | What it holds |
|-------|---------------|
| `dcmkit-core` | Tags (`Tag`), Value Representations (`Vr`), UIDs |
| `dcmkit-dictionary` | The data dictionary of PS3.6: a constant for every tag (`tags::PATIENT_NAME`) and UID (`uids::CT_IMAGE_STORAGE`) |
| `dcmkit-encoding` | Transfer syntaxes (`TransferSyntax`), element headers, deflate (`DeflateLevel`) |
| `dcmkit-object` | The in-memory model: `Dataset`, `DataElement`, `DicomFile`; typed values, character sets, the DICOM JSON Model, DICOMDIR |
| `dcmkit-parser` | Reading and writing files: `read_file`, `write_file`, `transcode`, `edit_file` |

An application usually needs `dcmkit-parser` and `dcmkit-object`, plus `dcmkit-dictionary` for the
tag and UID constants and `dcmkit-core` for `Vr`. The crates are not published on crates.io yet;
depend on them from the repository:

```toml
[dependencies]
dcmkit-core = { git = "https://github.com/RobertHabrich/dcmkit" }
dcmkit-dictionary = { git = "https://github.com/RobertHabrich/dcmkit" }
dcmkit-encoding = { git = "https://github.com/RobertHabrich/dcmkit" }
dcmkit-object = { git = "https://github.com/RobertHabrich/dcmkit" }
dcmkit-parser = { git = "https://github.com/RobertHabrich/dcmkit" }
```

Pin a `rev` for builds that must not change under you.

## A first round trip

Build a data set, write it as a Part-10 file, read it back, and look at a value:

```rust
use dcmkit_dictionary::{tags, uids};
use dcmkit_encoding::TransferSyntax;
use dcmkit_object::{DatasetBuilder, DicomFile, FileMeta};
use dcmkit_parser::{WriteOptions, read_file, write_file};

let dataset = DatasetBuilder::new()
    .sop_class_uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
    .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
    .patient_name("Doe^John")
    .patient_id("12345")
    .build()?;
let file = DicomFile::new(FileMeta::default(), dataset);
let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?;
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
- [Error handling](errors.md): the error types, their offsets and stable codes.

The API documentation (`cargo doc --open`) has the details of every item; this guide shows how
they fit together.

## The command-line tools

The `dcmkit` command carries the tools built on the library as subcommands: `dcmkit dump` lists
a file's elements (`--format json` prints the DICOM JSON Model, `--lossless` with it keeps the VR
of values the model cannot carry, `--raw` shows text as stored rather than decoded), and
`dcmkit conv` converts a file between the uncompressed transfer syntaxes. `dcmkit help` lists
them, and `dcmkit help <command>` gives the options of one.

```text
cargo run -p dcmkit-cli -- dump path/to/file.dcm
cargo run -p dcmkit-cli -- conv --ts ExplicitVRLittleEndian in.dcm out.dcm
```
