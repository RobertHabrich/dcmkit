# dcmkit

A correctness-first DICOM library in Rust, implemented from the standard.

- **Files:** read and write Part-10 files and bare data sets in the uncompressed transfer syntaxes
  (Implicit VR, Explicit VR Little and Big Endian, deflated), and convert between them. A file that
  cannot be decoded is an error with the byte offset of the defect; the recovering read returns what
  it can still decode instead, with a diagnostic for each defect.
- **Values:** typed access and setters, the character sets of DICOM, the DICOM JSON Model.
- **Edits** that change single elements and copy the rest of the file byte for byte, except the
  lengths that enclose a change (a deflated data set is inflated, edited and deflated again).
- **Validation** against the IOD of the SOP Class, with findings by rule, severity and tag path.
- **De-identification** by the Basic Application Level Confidentiality Profile of PS3.15 and its
  options, except the two that alter pixel data.
- **DICOMDIRs:** read as a tree of records, and written from a set of files.
- **Network,** with the feature `tokio`: C-ECHO, C-STORE, C-FIND, C-MOVE and C-GET as SCU and SCP,
  with your own async handlers.
- **Images:** the frames of uncompressed Pixel Data, of RLE Lossless, JPEG, JPEG-LS, JPEG 2000,
  Deflated Image Frame Compression and, with the feature `jpeg-xl`, JPEG XL are decoded, and rendered for
  display; no other compression yet. Encoded are RLE Lossless, JPEG Baseline, JPEG Lossless, JPEG-LS
  Lossless and JPEG 2000 Lossless.

Before 1.0 a release may break the API; the
[changelog](https://github.com/RobertHabrich/dcmkit/blob/main/CHANGELOG.md) lists each break.

## Use

```sh
cargo add dcmkit                    # files
cargo add dcmkit --features tokio   # and the network
```

| Feature | Brings |
|---------|--------|
| `tokio` | Associations over tokio, a server of them, and the service classes (`dcmkit::services`) |
| `jpeg-xl` | Decoding of images in JPEG XL (`dcmkit::codecs`), whose memory [no limit bounds](https://docs.rs/dcmkit/latest/dcmkit/codecs/struct.JpegXlDecoder.html#memory) yet |
| `jiff` | Conversions between DICOM dates and times and the types of the `jiff` crate |

All are off by default. Rust 1.95 or later is needed; a release that needs a newer one says so in
the changelog, and does not count as breaking for it.

`dcmkit` builds for `wasm32-unknown-unknown`, with every codec. A crate that becomes a WebAssembly
module for a browser and makes UIDs needs `getrandom = { version = "0.4", features = ["wasm_js"] }`
of its own: the library leaves that choice to the final package. The
[guide](https://roberthabrich.github.io/dcmkit/getting-started.html#in-the-browser) has the details.

```rust
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dataset = DatasetBuilder::new()
        .sop_class_uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
        .patient_name("Doe^John")
        .build()?;
    let file = DicomFile::new(FileMeta::default(), dataset);
    let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;

    let file = read_file(&bytes)?;
    let name = file.dataset.get(tags::PATIENT_NAME).expect("written above");
    assert_eq!(name.strings()?, ["Doe^John"]);
    Ok(())
}
```

The [user guide](https://roberthabrich.github.io/dcmkit/) goes on from there. The command
`dcmkit`, for the same work without writing code, is the package
[`dcmkit-cli`](https://crates.io/crates/dcmkit-cli).

## License

The code is licensed under either of Apache-2.0 or MIT, at your option; the character set tables are
made from data under the Unicode License v3 and the BSD 3-Clause License. The tables also quote the
DICOM Standard, which is copyright NEMA and which these licenses do not cover: see
[`THIRD-PARTY.md`](https://github.com/RobertHabrich/dcmkit/blob/main/crates/dcmkit/THIRD-PARTY.md).

DICOM® is the registered trademark of the National Electrical Manufacturers Association for its
standards publications relating to digital communications of medical information.
