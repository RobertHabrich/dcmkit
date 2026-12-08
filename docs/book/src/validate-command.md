# Validating from the command line

`dcmkit validate` validates DICOM files against the Information Object Definition (IOD) of their
SOP Class and prints what it finds. It is the library's validation, `dcmkit::validate`, on files:
the [Validation](validation.md) chapter describes the checks, the rules and their severities.

```text
dcmkit validate [--format text|json] [--max-findings N] <file>...
```

```bash
cargo run -p dcmkit-cli -- validate path/to/file.dcm
cargo run -p dcmkit-cli -- validate --format json a.dcm b.dcm
cargo run -p dcmkit-cli -- validate --max-findings 100 path/to/file.dcm
```

Each file is read as `dcmkit dump` reads it: a Part-10 file in any supported transfer syntax, or
a bare data set without the Part-10 header, whose encoding is inferred. Reading is lenient:
departures from the encoding rules that reading accepts, such as an odd value length, are printed
on stderr as warnings, each after the file's path, and the data set is validated still. Its SOP
Class UID (0008,0016) names the IOD (PS3.3 Annex A); when the data set has none, as a DICOMDIR
has none, the Media Storage SOP Class UID (0002,0002) of the File Meta Information names it
(PS3.10 §7.1), and when both are there and differ, the error `V0004` says so and (0008,0016)
names the IOD. A file whose SOP Class names none gets the checks that need no IOD, those of the
VRs, VMs and value formats.

## Text

By default, for each file, a line with its path and the IOD with its section of PS3.3, a line per
finding (its rule, severity, tag path and message), and a line counting the findings by severity;
a blank line separates the files. An illustration, with findings left out (`…`), the counts as
`<n>`, and the edition of PS3.3 the library carries as `<edition>`:

```text
ct.dcm: CT Image IOD (PS3.3 §A.3)
  V0103 error (0010,0010): Patient's Name (0010,0010), Type 2 in the Patient Module, is absent
  V0104 info (0010,0035): Patient's Alternative Calendar (0010,0035), Type 1C in the Patient Module, is absent; its condition was not evaluated: …
  V0101 error (0020,000D): Study Instance UID (0020,000D), Type 1 in the General Study Module, is absent
  …
<n> errors, <n> warnings, <n> info

private.dcm: no IOD to validate against
  V0002 warning (0008,0016): SOP Class UID (0008,0016) 1.2.826.0.1.3680043.9.9999.77 is no SOP Class of the standard: no IOD of PS3.3 <edition> to validate against
0 errors, 1 warning, 0 info
```

The text is for people to read, not a stable format to parse: its layout and the messages may
change. A program reads the JSON.

## JSON

`--format json` prints one JSON array on one line, with an object per file in the order the files
were given, an array even for one file. A file that was read and validated has its report, as
`Report::to_json` writes it (see [Findings](validation.md#findings)); a file that could not be
read has the error instead. Here, as above, `<edition>` stands for the edition of PS3.3, and the
text after `cannot read: ` is the operating system's message, which varies with the system and
its language:

```json
[{"file":"private.dcm","report":{"iod":null,"findings":[{"rule":"V0002","severity":"warning","path":"(0008,0016)","pathSteps":[{"tag":"00080016"}],"message":"SOP Class UID (0008,0016) 1.2.826.0.1.3680043.9.9999.77 is no SOP Class of the standard: no IOD of PS3.3 <edition> to validate against","clause":"PS3.4 §B.5","module":null}]}},{"file":"missing.dcm","error":"cannot read: No such file or directory (os error 2)"}]
```

A path that is not valid Unicode is written with U+FFFD in place of what is not. Match on a
finding's `rule` and `severity`, not on its `message`, whose wording may change.

## Bounding the report

A report holds at most 10 000 findings per file, then the warning `V0003`, "report truncated
after 10000 findings", when the file has more; the validation of that file stops there.
`--max-findings N`, a positive integer, sets another bound: a report cut short holds N findings
and then the `V0003` warning, "report truncated after N findings".

## Files that cannot be read

A file that cannot be read, because it is not there or is no DICOM data the library reads, is
reported, and the remaining files are validated still: with the text output as a line
`<path>: error: <message>` on stderr, with JSON as its `error` entry.

## Exit status

| Status | When |
|--------|------|
| 0 | every file was read, and no finding is an error; warnings and info do not count |
| 1 | a finding of some file is an error, or some file could not be read |
| 2 | a usage error: no file, an unknown option, a `--format` other than `text` or `json`, a `--max-findings` that is no positive integer |

A script can so gate on the exit status alone, and read the JSON for the details.
