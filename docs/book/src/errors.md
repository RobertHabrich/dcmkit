# Error handling

Every fallible function returns a typed error enum, and none panics on its input: DICOM files
come from outside, and a malformed one is an error to report, not a bug. The enums implement
`std::error::Error`, so `?` into `Box<dyn Error>` or an error type of your own works as usual.
They are `#[non_exhaustive]`: a `match` needs a wildcard arm, and a new variant in a later version
does not break it.

## The errors at a glance

| Error | From | What it says |
|-------|------|--------------|
| `ParseError` | `read_file` and the other reads | where reading failed, and why |
| `Diagnostic` | `read_file_recovering` | each defect of a file read as far as it is readable |
| `ConformanceWarning` | a lenient read, in `file.warnings` | a departure from the encoding rules that was read past |
| `ValueError` | the typed getters of `DataElement` | why a value cannot be had as that type |
| `SetError` | the typed setters of `Dataset` | why a value was refused |
| `WriteError` | `write_file` | why a file cannot be written |
| `TranscodeError` | `transcode` | why a file cannot be converted |
| `ImageTranscodeError` | `Transcoder` | why an image cannot be transcoded, and in which frame; or that it would be with a loss, which was not allowed |
| `EncapsulateJpegError` | `JpegEncapsulator` | why a JPEG file cannot become a DICOM instance, or which attribute contradicts it |
| `EditError` | `edit_file`, `edit_file_with` | which edit cannot be applied, and why |
| `JsonError`, `json::DecodeError` | `Json`, `JsonDecoder` | which attribute failed to encode or decode, and where in the JSON text |
| `DirectoryDiagnostic` | `dicomdir::Directory` | what does not hold together in a DICOMDIR's directory |

## Reading errors: offsets and stable codes

A `ParseError` carries the byte offset in the input where it was detected (`offset()`), and a
stable `ErrorCode` (`code()`). A code never changes its meaning and a number is never reused, so
a code stored today, in a database of test files say, means the same to a later version. Its
text form is `P` and four digits: `P00xx` the file as a whole (PS3.10 §7.1) and the source it
is read from (`Io`, `P0006`), `P01xx` decoding a header or value (PS3.5 §7.1, Annex A.5),
`P02xx` the structure of sequences, items and encapsulated Pixel Data (PS3.5 §7.5, Annex A.4),
and `P03xx` departures from the encoding rules that only strict reading reports. Those of a
damaged File Meta Information, `P0304`–`P0306`, only a strict recovering read reports, as a
diagnostic; a strict read that does not recover refuses such a file with the error it meets
reading the group as long as its Group Length says, a `P00xx` or `P01xx` code.

```rust
use dcmkit::parser::{ErrorCode, ParseError, read_file};

let not_dicom = vec![0_u8; 200];
match read_file(&not_dicom) {
    Err(ParseError::MissingMagic { offset }) => assert_eq!(offset, 128),
    Err(other) => panic!("unexpected: {other}"),
    Ok(_) => panic!("not a DICOM file"),
}

let error = read_file(&not_dicom).unwrap_err();
assert_eq!(error.code(), ErrorCode::MissingMagic);
assert_eq!(error.code().to_string(), "P0002");
assert_eq!(ErrorCode::from_number(2), Some(ErrorCode::MissingMagic));
println!("{error}"); // missing 'DICM' magic at byte offset 128, after the 128-byte preamble
```

A recovering read reports the same codes in its `Diagnostic`s, with the path of the element
being decoded (`(0008,1140)[1].(0008,1155)`), and a DICOMDIR's directory reports its own, `D`
and four digits (`dicomdir::DirectoryCode`). Match on the code, not on the message, whose
wording may change.

## Strict, lenient, recovering

What counts as an error is the caller's choice:

| Read | A departure from the encoding rules (odd length, …) | A defect of the structure |
|------|------|------|
| `read_file` (lenient) | a `ConformanceWarning` in `file.warnings`, read past | `Err(ParseError)` |
| strict (`ReadOptions::with_strict(true)`) | `Err(ParseError::NonConformant)` | `Err(ParseError)` |
| `read_file_recovering` | a `ConformanceWarning` in `read.file.warnings`, or with `strict` a `Diagnostic`; read past either way | a `Diagnostic`, and what was read before it is kept |

A validator wants strict reading, an archive that must take in what modalities send the lenient
one, and a tool for broken files the recovering one.

## Values and setters

The getters and setters say what is wrong with the value rather than guess:

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, SetError, ValueError};

let element = DataElement::bytes(tags::SLICE_THICKNESS, Vr::Ds, &b"n/a "[..]);
assert!(matches!(element.decimals(), Err(ValueError::Parse { index: 0, .. })));
assert_eq!(element.strings()?, ["n/a"], "the text is still there");

let mut dataset = Dataset::new();
match dataset.set_str(tags::PATIENT_ID, &"X".repeat(65)) {
    Err(SetError::ValueTooLong { len, max, .. }) => assert_eq!((len, max), (65, 64)),
    other => panic!("unexpected: {other:?}"),
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Writing

`write_file` refuses what it cannot write conformantly: a data set without SOP Class or Instance
UID (`WriteError::MissingSopClassUid`, `MissingSopInstanceUid`), a file read in part, by a
[recovering read](reading.md#the-recovering-read) that stopped or one that
[stopped before a tag](reading.md#reading-the-headers-only) (`PartlyRead`: `file.clear_unread()`
first, if what was read is what is meant), a value left unread by a
[deferred read](reading.md#reading-the-headers-only) (`DeferredValue`: load it first), a
DICOMDIR in any transfer syntax but Explicit VR Little Endian (`DirectoryTransferSyntax`) or with
a record offset that names no directory record read (`DirectoryOffset`, see
[A DICOMDIR's directory](reading.md#a-dicomdirs-directory)), and a value the encoder cannot
encode, such as one too long for its length field (`Encode`).
`transcode` adds what it will not convert, and `edit_file` names the edit it cannot apply
(`EditError::NotFound`, `VrMismatch`, `Conflicting`, …); either way the result is the error
alone, never a partial file.

```rust
use dcmkit::dictionary::tags;
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{Dataset, DicomFile, FileMeta};
use dcmkit::parser::{WriteError, WriteOptions, write_file};

let mut dataset = Dataset::new();
dataset.set_str(tags::PATIENT_ID, "12345")?;
let file = DicomFile::new(FileMeta::default(), dataset);
let error = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new());
assert_eq!(error, Err(WriteError::MissingSopClassUid));
# Ok::<(), Box<dyn std::error::Error>>(())
```
