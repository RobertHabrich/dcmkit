# Validating from the command line

`dcmkit validate` validates DICOM files against the Information Object Definition (IOD) of their
SOP Class and prints what it finds. It is the library's validation, `dcmkit::validate`, on files:
the [Validation](validation.md) chapter describes the checks, the rules and their severities.

```text
dcmkit validate [--format text|json] [--max-findings N] [--private-dictionary FILE]...
                [--no-in-band-private-dictionary] [--header-only] [--] <file>...
```

```bash
cargo run -p dcmkit-cli -- validate path/to/file.dcm
cargo run -p dcmkit-cli -- validate --format json a.dcm b.dcm
cargo run -p dcmkit-cli -- validate --max-findings 100 path/to/file.dcm
cargo run -p dcmkit-cli -- validate --private-dictionary vendor.dic path/to/file.dcm
cargo run -p dcmkit-cli -- validate --header-only path/to/file.dcm
```

Each file is read as `dcmkit dump` reads it: a Part-10 file in any supported transfer syntax, or
a bare data set without the Part-10 header, whose encoding is inferred. Reading is lenient:
departures from the encoding rules that reading accepts, such as an odd value length, are printed
on stderr as warnings, each after the file's path, and the data set is validated still. Its SOP
Class UID (0008,0016) names the IOD (PS3.3 Annex A); when the data set has none, as a DICOMDIR
has none, the Media Storage SOP Class UID (0002,0002) of the File Meta Information names it
(PS3.10 §7.1), and when both are there and differ, the error `V0004` says so and (0008,0016)
names the IOD. A file whose SOP Class names none gets the checks that need no IOD, those of the
VRs, VMs and value formats. The elements of the File Meta Information are checked too, by their
types in PS3.10 Table 7.1-1, their VRs and VMs and the formats of their values, and its File Meta
Information Version (0002,0001) against PS3.10 §7.1 (`V0005`); a file without Part-10 header, a
bare data set, is an error (`V0006`), and so are a File Meta Information read in Implicit VR
Little Endian (`V0007`) and a File Meta Information Group Length (0002,0000) the group does not
end at (`V0008`), which the read warnings on stderr say too; see [Validation](validation.md).

## Text

By default, for each file, a line with its path and the IOD with its section of PS3.3, a line per
finding (its rule, severity, `meta` for a finding in the File Meta Information, tag path and
message), and a line counting the findings by severity;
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
[{"file":"private.dcm","report":{"iod":null,"findings":[{"rule":"V0002","severity":"warning","part":"dataset","path":"(0008,0016)","pathSteps":[{"tag":"00080016"}],"message":"SOP Class UID (0008,0016) 1.2.826.0.1.3680043.9.9999.77 is no SOP Class of the standard: no IOD of PS3.3 <edition> to validate against","clause":"PS3.4 §B.5","module":null}]}},{"file":"missing.dcm","error":"cannot read: No such file or directory (os error 2)"}]
```

A path that is not valid Unicode is written with U+FFFD in place of what is not. Match on a
finding's `rule` and `severity`, not on its `message`, whose wording may change.

## Bounding the report

A report holds at most 10 000 findings per file, then the warning `V0003`, "report truncated
after 10000 findings", when the file has more; the validation of that file stops there.
`--max-findings N`, a positive integer, sets another bound: a report cut short holds N findings
and then the `V0003` warning, "report truncated after N findings".

## Private dictionaries

Private data elements (PS3.5 §7.8) are not in the standard's dictionary, so their VR and VM are
checked only where a private dictionary describes them: one given with `--private-dictionary`, or
the file's own description of them (below). `--private-dictionary FILE` reads a private
dictionary, and the VR and VM of the private data elements it describes are then checked as those
of standard ones are (see [Validation](validation.md)), but that a VR or VM mismatch against it
is a `V0209` warning, not an error: such a dictionary is a third party's description of what some
products write, no part of the standard. Each element is found through the Private Creator that
reserves its block (PS3.5 §7.8.1).

The file is in DCMTK's data dictionary format, the `.dic` files of that toolkit, an interchange
format rather than the standard's: a line per element of tab-separated fields Tag, VR, Name, VM
and an optional Version, and comment lines starting with `#`. A Tag names the creator, as in
`(0009,"ACME 1.0",01)` — the element at offset `01` of whichever block `ACME 1.0` reserves in
group 0009 — or `(0009,"ACME 1.0",1101)` — the element (0009,1101) alone. Lines of public data
elements, without a creator, are skipped, so a dictionary that mixes both can be given as it is.
`dcmkit::dictionary::DicPrivateDictionary` describes the format in full: the ranges of groups and
elements, and DCMTK's pseudo-VRs such as `xs` (US or SS) and `ox` (OB or OW).

```text
# Tag	VR	Name	VM	Version
(0009,"ACME 1.0",01)	US	AcmeCount	1	PrivateTag
(0009,"ACME 1.0",02)	LO	AcmeName	1-n	PrivateTag
```

The option may be given more than once: the files are read in the order given into one
dictionary, an entry of a later file replacing that of an earlier one for the same element, so
that a file of corrections can follow a vendor's dictionary. A dictionary that cannot be read, or
holds a line that is no comment and no entry of the format, stops the command before any file is
validated, with exit status 2 and a message naming the file and the line:

```text
dcmkit validate: private dictionary vendor.dic: line 12: unknown VR "QQ"
```

A file may describe its own private data elements: the SOP Common Module has the Private Data
Element Characteristics Sequence (0008,0300) for that (PS3.3 §C.12.1.1.7), an item per block,
named by its group and Private Creator, with a definition per element of its VR, VM, keyword and
name, and, for a sequence, its number of items. The command reads it, and checks the private
data elements it describes, at any depth of the data set, as those of a `--private-dictionary`
file are, but that a mismatch is an error, `V0201` to `V0203`, the description being the file's
own statement; and the number of items of a private sequence against its definition's Private Data
Element Number of Items (0008,030B) (PS3.3 §C.12.1.1.7.2), as `V0207`, an error. Where both
describe an element, the `--private-dictionary` entry wins, as a whole, and the number of items,
which a `.dic` file does not give, is not checked. Private Data Element (0008,0308) is read as the
element's offset within its block, the low byte of its tag. A definition the standard does not
allow, such as one with an unknown VR, a value multiplicity of no form §C.12.1.1.7.1 gives, or
one that gives an element defined before another VR, VM, number of items or keyword, is
reported as `V0206`, an error, at the attribute in error, and is not used; a Private Data Element
Number of Items (0008,030B) that is wrong (absent for a sequence, or of a form §C.12.1.1.7.2 does
not give) is reported as `V0206` too, and the definition used without it; present for another
VR, it is a Type 1C attribute present where its condition does not hold, `V0108`, which the
presence checks report:

```text
  V0206 error (0008,0300)[0].(0008,0310)[1].(0008,030A): Private Data Element Value Representation (0008,030A) "QQ" is no VR: the definition is not used
```

`--no-in-band-private-dictionary` turns this off: the file's (0008,0300) then describes nothing,
and its definitions are not checked by `V0206`, nor private sequences by `V0207` (the other rules
check the sequence as any other).

## Headers only

`--header-only` reads each file up to Pixel Data (7FE0,0010), its header, as
`ReadOptions::new().with_stop_before(tags::PIXEL_DATA)` reads it, and validates that header
without judging Pixel Data (`ValidateOptions::with_stopped_before`, see
[Validation](validation.md)): a top-level attribute at or after Pixel Data is unread, not reported
absent, and a condition that tests one is not known, `V0104` or `V0105` for information. Without
it, a header without Pixel Data is in an image IOD an error, `V0101`, the Image Pixel Module
making Pixel Data Type 1C, "Required if Pixel Data Provider URL (0028,7FE0) is not present."
(PS3.3 Table C.7-11a).

## Files that cannot be read

A file that cannot be read, because it is not there or is no DICOM data the library reads, is
reported, and the remaining files are validated still: with the text output as a line
`<path>: error: <message>` on stderr, with JSON as its `error` entry.

## Exit status

| Status | When |
|--------|------|
| 0 | every file was read, and no finding is an error; warnings and info do not count |
| 1 | a finding of some file is an error, or some file could not be read |
| 2 | a usage error: no file, an unknown option, a `--format` other than `text` or `json`, a `--max-findings` that is no positive integer, a `--private-dictionary` without a file; or a private dictionary that cannot be read |

A script can so gate on the exit status alone, and read the JSON for the details.

## Options, file names and a closed stdout

`--` ends the options: what follows are file names, also those that start with `-`, as in
`dcmkit validate -- -odd-name.dcm`. Where an option takes a value, `--` is that value
(`--format --` is an unknown format).

When stdout is closed, as in `dcmkit validate *.dcm | head`, the command prints nothing more, but
still reads and validates the remaining files, and its exit status is the one the files give. A
write error of any other kind, such as a full disk, is reported on stderr as
`dcmkit validate: cannot write to stdout: <error>`, and the exit status is 1.
