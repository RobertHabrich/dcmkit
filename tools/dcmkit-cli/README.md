# dcmkit-cli

The `dcmkit` command: work with DICOM files, and with DICOM nodes on the network. It is built on
the library [`dcmkit`](https://crates.io/crates/dcmkit).

```sh
cargo install --locked dcmkit-cli
```

Without Rust, take the built command for Windows, macOS or Linux from the
[latest release](https://github.com/RobertHabrich/dcmkit/releases/latest). The user guide tells
[what each file runs on and how to check it](https://roberthabrich.github.io/dcmkit/getting-started.html#installing-the-command).

| Command | What it does |
|---------|--------------|
| `dcmkit dump` | Prints the elements of a file, as a listing or as the DICOM JSON Model |
| `dcmkit conv` | Converts a file between transfer syntaxes, compressed ones too, or writes one from JSON |
| `dcmkit render` | Writes a frame of an image as a PNG picture, with the window or VOI LUT you choose |
| `dcmkit encapsulate` | Makes a DICOM file of a JPEG file, its codestream as it is |
| `dcmkit validate` | Validates files against the IOD of their SOP Class |
| `dcmkit echo` | Checks that a node answers a C-ECHO |
| `dcmkit probe` | Tells which presentation contexts and negotiation items a node accepts |
| `dcmkit store` | Sends files and directories by C-STORE |
| `dcmkit find` | Queries a node by C-FIND |
| `dcmkit move` | Has a node send what a query selects to an AE title, by C-MOVE |
| `dcmkit get` | Retrieves what a query selects by C-GET |
| `dcmkit listen` | Answers C-ECHO, and stores what it receives with `--output-dir` |

```sh
dcmkit dump image.dcm
dcmkit validate --format json image.dcm
dcmkit render --frame 2 image.dcm frame2.png
dcmkit encapsulate --modality XC --patient-study-of earlier.dcm photo.jpg photo.dcm
dcmkit echo --called-ae ARCHIVE pacs.example.org 104
dcmkit store --called-ae ARCHIVE pacs.example.org 104 study/
dcmkit store --transfer-syntaxes JPEGLosslessSV1,ExplicitVRLittleEndian pacs.example.org 104 study/
dcmkit listen --output-dir received --bind 127.0.0.1 11112
```

`dcmkit help <command>` lists the options of a command, and the
[user guide](https://roberthabrich.github.io/dcmkit/) describes the network commands and
`validate` in full. Compressed images are listed, sent and stored as they are. `dcmkit conv`
converts them, and `dcmkit store --transfer-syntaxes` does so where the peer does not accept them.

Images in JPEG XL are decoded too, without a bound on the memory of their decoder, which can be far more than
the image takes ([#990](https://github.com/RobertHabrich/dcmkit/issues/990)). Limit the memory of the process where
`conv`, `render` or `store --transfer-syntaxes` work on files from strangers.

The network commands speak plain DICOM, without TLS. `dcmkit listen` without `--bind` listens on
every interface of the machine.

## License

The code of this package is licensed under either of Apache-2.0 or MIT, at your option. The built
command contains the library `dcmkit`, whose license is
`(MIT OR Apache-2.0) AND Unicode-3.0 AND BSD-3-Clause`, and whose tables quote the DICOM Standard,
which is copyright NEMA and which these licenses do not cover. Who passes the binary on passes on
the notices too: see
[`THIRD-PARTY.md`](https://github.com/RobertHabrich/dcmkit/blob/main/crates/dcmkit/THIRD-PARTY.md).

DICOM® is the registered trademark of the National Electrical Manufacturers Association for its
standards publications relating to digital communications of medical information.
