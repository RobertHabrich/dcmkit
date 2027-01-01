# Reading files

`dcmkit::parser` reads a DICOM file into a `DicomFile` (`dcmkit::object`): its 128-byte File
Preamble, its File Meta Information (group 0002, `file.meta`), the main data set
(`file.dataset`), and what reading noticed on the way (PS3.10 §7). Sequences become nested data
sets, and encapsulated Pixel Data its offset table and fragments, never decoded.

## The normal read

`read_file` takes the bytes of a Part-10 file:

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DatasetBuilder, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
# let dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .patient_name("Doe^John")
#     .build()?;
# let written = DicomFile::new(FileMeta::default(), dataset);
# let bytes = write_file(&written, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
use dcmkit::object::DicomFile;
use dcmkit::parser::read_file;

let file = read_file(&bytes)?;
assert_eq!(file.meta.transfer_syntax(), Some(TransferSyntax::ExplicitVrLittleEndian));
for element in file.dataset.iter() {
    println!("{} {} {} bytes", element.tag, element.vr, element.value_len());
}

// Values borrow from `bytes`; `into_owned` detaches the file from the buffer.
let owned: DicomFile<'static> = file.into_owned();
# drop(owned);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Values borrow from the input instead of being copied, so a file read from a slice cannot outlive
it; only what must be transformed is copied (the binary values of a big-endian data set, a
deflated data set). Implicit and Explicit VR Little Endian, the retired Explicit VR Big Endian and
Deflated Explicit VR Little Endian are read, and so are the encapsulated (compressed) transfer
syntaxes of PS3.5 Annex A.4, whose Pixel Data stays compressed. The others are refused with
`ParseError::UnsupportedTransferSyntax`: JPIP referenced (Annex A.6, pixel data fetched from a
provider), real-time video (PS3.22, not a file encoding), and the retired MIME, XML and Papyrus 3
encodings. One private transfer syntax is read too, GE's, described next.

## GE's private transfer syntax

Some GE scanners write files in a transfer syntax of their own, 1.2.840.113619.5.2, which no part
of the standard defines. The data set is Implicit VR Little Endian, except that the value of
Pixel Data (7FE0,0010) is big-endian 16-bit words, whatever VR it is held as: only the pixels
are big endian. It is
`TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData`, and its UID, which is not
in PS3.6 and so not a `uids` constant, is
`dcmkit::encoding::PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA`.

It needs nothing from the caller. Reading swaps the Pixel Data value to little endian, like every
other value in memory, deferred values included; writing, `transcode` and `edit_file` swap it
back (a trailing odd byte stays as it is). A Pixel Data inside an undefined-length sequence of
unknown VR is the one exception: its items are Implicit VR Little Endian (PS3.5 §6.2.2), so
it is not swapped.

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::encoding::{PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA, TransferSyntax};
use dcmkit::parser::read_file;

# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
// Two pixels, 1 and 2, as little-endian words in memory.
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1, 0, 2, 0]));
# let file = DicomFile::new(FileMeta::default(), dataset);
let ge = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;
# let bytes = write_file(&file, ge, WriteOptions::new())?.bytes;
// On the wire they are big endian: the file ends with them swapped.
assert!(bytes.ends_with(&[0, 1, 0, 2]));

let file = read_file(&bytes)?;
assert_eq!(file.meta.transfer_syntax(), Some(ge));
assert_eq!(
    file.meta.transfer_syntax_uid(),
    Some(PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA)
);
let pixels = file.dataset.get(tags::PIXEL_DATA).ok_or("missing")?;
assert_eq!(pixels.as_u16s()?.to_vec(), [1, 2]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## US or SS under Implicit VR

Implicit VR holds no VR, so the dictionary gives it. For some elements that is `US or SS`: Pixel
Padding Value (0028,0120), Smallest Image Pixel Value (0028,0106), the LUT descriptors. The reader
gives each the one PS3.3 selects, so that a signed value reads as signed:

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::encoding::TransferSyntax;
use dcmkit::parser::read_file;

# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
# dataset.set_u16s(tags::PIXEL_REPRESENTATION, &[1])?;
# dataset.set_i16s(tags::PIXEL_PADDING_VALUE, &[-2000])?;
# let file = DicomFile::new(FileMeta::default(), dataset);
# let implicit = TransferSyntax::ImplicitVrLittleEndian;
# let bytes = write_file(&file, implicit, WriteOptions::new())?.bytes;
// In Implicit VR Little Endian, with a Pixel Representation of 1: signed pixels.
let file = read_file(&bytes)?;
let padding = file.dataset.get(tags::PIXEL_PADDING_VALUE).ok_or("no padding")?;
assert_eq!(padding.vr, Vr::Ss);
assert_eq!(padding.as_i16s()?.as_ref(), [-2000]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

It is SS where Pixel Representation (0028,0103) is 1, in the same data set or item, or else in the
nearest one around it that has it, and US otherwise. PS3.3 has other rules for three attributes:

- Real World Value First and Last Value Mapped (0040,9216) and (0040,9211) are SS where the pixel
  data is floating point (§C.7.6.16.2.11.1.2).
- The LUT Descriptor (0028,3002) of a Presentation LUT is US (§C.11.4.1).
- The LUT Descriptor of a VOI LUT is US after a Modality LUT. After a Rescale Slope and Intercept it
  is SS if the Rescale Type is `HU`, or if rescaling can give a value below 0, and US if not
  (§C.11.2.1.1).

What comes before a VOI LUT is the Modality LUT or rescaling of its own data set or item, or else of
the nearest one around it that has one, and in two cases that of an item beside it:

- In an enhanced image, the Pixel Value Transformation of the same frame, or else the one all frames
  share (§C.7.6.16.2.9). A VOI LUT that all frames share, where each has its own transformation, is
  SS if it is for any frame.
- In a presentation state with a Variable Modality LUT Sequence (0028,3001), SS if any item of it
  gives SS, and US if none does but one is a Modality LUT or a rescaling that can be evaluated
  (§C.11.35), whatever rescaling the data set itself has. The images its items reference are not
  matched with those of the VOI LUT.

Where a rescaling cannot be evaluated, Pixel Representation decides as if there were none: where
Rescale Slope and Intercept are not both there and valid, or where Bits Stored (0028,0101) is
missing, as it mostly is in a presentation state, and the intercept is not below 0. With an
intercept below 0 it is SS without Bits Stored too, as a stored 0 gives a value below 0.

The first and third values of a LUT descriptor are unsigned whatever its VR (PS3.5 Annex A.1). The
value's bytes do not change, and an element that was encoded with a VR keeps it. A read that
[stops](#reading-the-headers-only) before Pixel Representation gives US.

## Lenient and strict

Reading is lenient about departures from the encoding rules that it can work around, such as a
value of odd length (PS3.5 §7.1.1), or a deflated data set whose stream is not followed by
exactly what PS3.5 Annex A.5 asks for — a single NULL byte after a stream of odd length, nothing
after one of even length — located where the stream ends in the file: each becomes a
`ConformanceWarning` in `file.warnings`, with its byte offset and tag, and reading goes on.
`ReadOptions::with_strict(true)` makes each one an error instead:

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
# // A file whose last element, Patient ID "ABC", has the odd length 3: written as "ABC " with
# // length 4, then the length patched and the padding cut off.
# let dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .patient_id("ABC")
#     .build()?;
# let file = DicomFile::new(FileMeta::default(), dataset);
# let mut bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
# assert!(bytes.ends_with(b"LO\x04\x00ABC "));
# let at = bytes.len() - 6;
# bytes[at] = 3;
# bytes.pop();
use dcmkit::parser::{ParseError, ReadOptions, read_file, read_file_with};

let file = read_file(&bytes)?;
assert_eq!(file.warnings.len(), 1);
println!("{}", file.warnings[0]); // (0010,0020) at byte offset …: odd value length 3 (PS3.5 §7.1.1)

let strict = ReadOptions::new().with_strict(true);
assert!(matches!(read_file_with(&bytes, strict), Err(ParseError::NonConformant(_))));
# Ok::<(), Box<dyn std::error::Error>>(())
```

`read_file_with` takes `ReadOptions`. Besides `strict`, `with_allow_raw(true)` also reads a bare
data set without the Part-10 header, an ACR-NEMA file for instance: its encoding is inferred
from its first elements and recorded in `file.origin` (`Origin::Raw`), and input that does not
read as a data set in exactly one encoding is refused, never guessed at. A bare data set led by
group 0002 is read in the transfer syntax that group declares, as described next.

## A damaged File Meta Information

The File Meta Information is group 0002 in Explicit VR Little Endian, led by its Group Length
(0002,0000), which says where the group ends (PS3.10 §7.1, Table 7.1-1). Files in the wild break
this: a Group Length that is wrong or missing, a group written in Implicit VR. Such a file is
read as far as the end of its group can be found, as `edit_file` finds it: where the Group Length
does not end the group, the group ends at the first element of another group. A
`ConformanceWarning` names the defect — `FileMetaGroupLengthMismatch`,
`MissingFileMetaGroupLength` or `FileMetaNotExplicitVrLittleEndian` — and `file.meta` holds the
group as read, nothing repaired. A strict read refuses the file with the error the group meets
when read as long as its Group Length says, `ParseError::MissingGroupLength` without one; a
strict recovering read reports the defect as a diagnostic (`P0304`–`P0306`) and reads on.

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
# let dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
# let file = DicomFile::new(FileMeta::default(), dataset);
# let mut bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
// A Group Length two bytes too small, as some writers leave it.
let length = u32::from_le_bytes(bytes[140..144].try_into()?);
bytes[140..144].copy_from_slice(&(length - 2).to_le_bytes());

use dcmkit::encoding::WarningKind;
use dcmkit::parser::{ReadOptions, read_file, read_file_with};

let file = read_file(&bytes)?;
assert!(matches!(file.warnings[0].kind, WarningKind::FileMetaGroupLengthMismatch { .. }));
assert!(read_file_with(&bytes, ReadOptions::new().with_strict(true)).is_err());
# Ok::<(), Box<dyn std::error::Error>>(())
```

A File Meta Information without a Transfer Syntax UID (0002,0010), or with an empty one, leaves
the encoding of the data set unknown: such a file is refused with
`ParseError::UnsupportedTransferSyntax`, unless `ReadOptions::with_transfer_syntax` gives the
transfer syntax to read it in. The File Meta Information stays as read.

A bare data set that starts with a File Meta Information, without the preamble and `DICM`, gets
the same treatment under `with_allow_raw(true)`: the end of its leading group 0002 is found as
for a Part-10 file (the Group Length, else the first element of another group), the data set is
read in the transfer syntax the group declares, and the same warnings report a damaged group (as
diagnostics `P0304`–`P0306` in a strict recovering read). A strict read that does not recover refuses a
damaged group with `ParseError::NonConformant`, where a Part-10 file gets the error its group
meets. `edit_file_with` finds the group's end the same
way.

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
# let dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
# let file = DicomFile::new(FileMeta::default(), dataset);
# let part10 = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
// The file without its preamble and `DICM`, with a Group Length two bytes too small.
let mut bare = part10[132..].to_vec();
let length = u32::from_le_bytes(bare[8..12].try_into()?);
bare[8..12].copy_from_slice(&(length - 2).to_le_bytes());

use dcmkit::encoding::WarningKind;
use dcmkit::parser::{ParseError, ReadOptions, read_file_with};

let raw = ReadOptions::new().with_allow_raw(true);
let file = read_file_with(&bare, raw)?;
assert_eq!(file.meta.transfer_syntax(), Some(TransferSyntax::ExplicitVrLittleEndian));
assert!(matches!(file.warnings[0].kind, WarningKind::FileMetaGroupLengthMismatch { .. }));
assert!(matches!(
    read_file_with(&bare, raw.with_strict(true)),
    Err(ParseError::NonConformant(_))
));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## The recovering read

A malformed file fails `read_file` at its first defect. `read_file_recovering` reads it as far as
it is readable instead: it returns the data set decoded up to the defect that stopped it, and a
`Diagnostic` for each defect met, with a stable code, the byte offset, and the path of what was
being decoded. A defect confined to one value whose length is known is read past; one that
leaves the structure after it unknowable stops the read, and nothing after it is guessed at.

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .patient_name("Doe^John")
#     .build()?;
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 1024]));
# let file = DicomFile::new(FileMeta::default(), dataset);
# let mut bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
// A file cut short inside its Pixel Data, as an interrupted transfer leaves it.
bytes.truncate(bytes.len() - 100);

use dcmkit::parser::{ErrorCode, ReadOptions, read_file, read_file_recovering};

assert!(read_file(&bytes).is_err());
let read = read_file_recovering(&bytes, ReadOptions::new())?;
assert!(read.file.dataset.get(tags::PATIENT_NAME).is_some(), "what precedes the cut");
assert!(read.file.dataset.get(tags::PIXEL_DATA).is_none(), "the element cut short");
for diagnostic in &read.diagnostics {
    println!("{diagnostic}"); // P0101 (7FE0,0010): the input ends at byte offset …
}
assert_eq!(read.diagnostics[0].code, ErrorCode::UnexpectedEof);
assert!(read.stopped_at.is_some(), "where reading stopped");
# Ok::<(), Box<dyn std::error::Error>>(())
```

What was read of a file cut short is not the whole of it, and says so: the data set, and each
sequence item reading stopped inside, knows the tag from which on its content may be unread
(`unread_from`). Validation goes by it, and the writer refuses such a file
(`WriteError::PartlyRead`), since what it wrote would pass for the whole. To write what was read,
shortened as it is, clear the marks first:

```rust
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::core::Vr;
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{ReadOptions, read_file_recovering};
# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 1024]));
# let file = DicomFile::new(FileMeta::default(), dataset);
# let mut bytes = dcmkit::parser::write_file(
#     &file,
#     TransferSyntax::ExplicitVrLittleEndian,
#     dcmkit::parser::WriteOptions::new(),
# )?.bytes;
# bytes.truncate(bytes.len() - 100);
use dcmkit::parser::{WriteError, WriteOptions, write_file};

let mut file = read_file_recovering(&bytes, ReadOptions::new())?.file;
assert_eq!(file.dataset.unread_from(), Some(tags::PIXEL_DATA));

let syntax = TransferSyntax::ExplicitVrLittleEndian;
let refused = write_file(&file, syntax, WriteOptions::new());
assert_eq!(refused, Err(WriteError::PartlyRead { from: tags::PIXEL_DATA }));

file.clear_unread(); // what was read is what is meant
let shortened = write_file(&file, syntax, WriteOptions::new())?.bytes;
# assert!(shortened.len() < bytes.len());
# Ok::<(), Box<dyn std::error::Error>>(())
```

The only error of a recovering read is input that is not recognizably DICOM at all, where there is nothing to recover.
With `strict`, a recovering read reports each departure from the encoding rules as a diagnostic
too, and reads on. The codes are listed under [Error handling](errors.md).

## Reading the headers only

To index files by their metadata, reading their Pixel Data is wasted work. `read_file_from`
reads from any `Read + Seek` source, such as a `BufReader<File>`, and two options keep it to the
headers: `with_defer_values_above(n)` leaves every value longer than `n` bytes, and all of
encapsulated Pixel Data, unread, recording where it is (`Value::Deferred`, and
`Value::DeferredEncapsulated` for encapsulated Pixel Data), except a few short ones that the rest
depends on, which the documentation of `ReadOptions::defer_values_above` lists; and
`with_stop_before(tag)` ends the read before the first top-level element at or past `tag`.

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .patient_name("Doe^John")
#     .build()?;
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![7; 64 * 1024]));
# let file = DicomFile::new(FileMeta::default(), dataset);
# let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
# let path = std::env::temp_dir().join(format!("dcmkit-book-{}-index.dcm", std::process::id()));
# std::fs::write(&path, &bytes)?;
use std::fs::File;
use std::io::BufReader;

use dcmkit::dictionary::tags;
use dcmkit::parser::{ReadOptions, read_file_from};

let mut source = BufReader::new(File::open(&path)?);
let options = ReadOptions::new().with_defer_values_above(4096);
let file = read_file_from(&mut source, options)?;

let pixels = file.dataset.get(tags::PIXEL_DATA).expect("present");
assert!(pixels.is_deferred());
assert_eq!(pixels.value_len(), 64 * 1024, "its length is known without reading it");

// Later, what was left unread: one element, or the whole data set.
let loaded = pixels.load(&mut source)?;
assert_eq!(loaded.value_bytes().map(<[u8]>::len), Some(64 * 1024));
let complete = file.dataset.load_deferred(&mut source)?;
assert!(!complete.get(tags::PIXEL_DATA).expect("present").is_deferred());

// Nothing of Pixel Data but its tag is read:
let headers = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
let file = read_file_from(&mut source, headers)?;
assert!(file.dataset.get(tags::PIXEL_DATA).is_none());
assert_eq!(file.dataset.unread_from(), Some(tags::PIXEL_DATA), "unread, not absent");
# drop(source);
# std::fs::remove_file(&path)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

Encapsulated Pixel Data left unread can be read one frame at a time. `frames` tells where the
fragments of each frame are, from the Extended Offset Table (7FE0,0001) with its lengths
(PS3.3 §C.7.6.3.1.8), or from the Basic Offset Table, or from Number of Frames (0028,0008) where
there is neither (PS3.5 Annex A.4). `FrameLayout::of` reads the first and the last of these from the
data set that holds the Pixel Data:

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, EncapsulatedPixelData, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::MULTI_FRAME_TRUE_COLOR_SECONDARY_CAPTURE_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
# dataset.set_str(tags::NUMBER_OF_FRAMES, "3")?;
# let fragments = vec![vec![1; 1000], vec![2; 1000], vec![3; 1000], vec![4; 1000]];
# dataset.insert(DataElement::encapsulated_pixel_data(EncapsulatedPixelData::new(
#     vec![0, 1008, 3024],
#     fragments,
# )));
# let file = DicomFile::new(FileMeta::default(), dataset);
# let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("registered");
# let bytes = write_file(&file, jpeg, WriteOptions::new())?.bytes;
# let mut source = std::io::Cursor::new(bytes);
use dcmkit::dictionary::tags;
use dcmkit::object::{FrameLayout, Value};
use dcmkit::parser::{ReadOptions, read_file_from};

let options = ReadOptions::new().with_defer_values_above(4096);
let mut file = read_file_from(&mut source, options)?;

// An Extended Offset Table of more than 512 frames is above 4096 bytes, and left unread too.
for tag in [tags::EXTENDED_OFFSET_TABLE, tags::EXTENDED_OFFSET_TABLE_LENGTHS] {
    if let Some(table) = file.dataset.get(tag) {
        let table = table.load(&mut source)?;
        file.dataset.insert(table);
    }
}
let layout = FrameLayout::of(&file.dataset)?;

let pixels = file.dataset.get(tags::PIXEL_DATA).expect("present");
let Value::DeferredEncapsulated(pixels) = &pixels.value else {
    panic!("not encapsulated");
};

let offset_table = pixels.load_offset_table(&mut source)?;
let frames = pixels.frames(&offset_table, &layout)?;
assert_eq!(frames.len(), 3);

// The second frame, and nothing of the others. Its fragments, joined, are its compressed image.
let mut frame = Vec::new();
for fragment in frames.get(1).expect("there are three") {
    frame.extend(fragment.read_from(&mut source)?);
}
assert_eq!(frame.len(), 2000);
# assert_eq!(frame, [[2; 1000], [3; 1000]].concat());
# Ok::<(), Box<dyn std::error::Error>>(())
```

A data set without a Number of Frames is fine: without a table, all fragments are then one frame.
A value that is damaged, 0 or negative is not taken for that: `FrameLayout::of` returns a
`FrameError`. It does so as well for an Extended Offset Table that was left unread and not loaded,
and for one without its lengths.

Where the frames cannot be told apart, as with four fragments, an empty table and three frames,
`frames` returns a `FrameError` that says why. A table that contradicts the standard, the fragments
or the Number of Frames is refused in the same way, not used as far as it goes, and so are two
tables that give different frames. A Basic Offset Table that is not as long as the one in the file,
because it was not loaded, say, is an error too. `EncapsulatedPixelData::frames` finds the frames of
Pixel Data that was read, by the same rules.

`dcmkit::codecs::ImageFrames` goes one step further, as it knows the transfer syntax. Where there are
more fragments than frames and no table, it looks for the start of a codestream, such as the start
marker of a JPEG image, in the first 32 bytes of each fragment: in JPEG, JPEG-LS, JPEG 2000 and HTJ2K,
and in the transfer syntaxes an application adds with `CodecRegistry::with_codestream_start`. If there
are not as many starts as frames, or the first fragment is none, that is an error as well, not a
guess. Only the numbers are compared, so two faults that cancel each other out go undetected: a frame
without its start, a fragment within a frame that happens to begin with one, or a wrong Number of
Frames. `load_compressed` reads one frame as it is stored, and needs no decoder:

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, EncapsulatedPixelData, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
# use dcmkit::dictionary::tags;
# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::MULTI_FRAME_TRUE_COLOR_SECONDARY_CAPTURE_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 1),
#     (tags::ROWS, 512),
#     (tags::COLUMNS, 512),
#     (tags::BITS_ALLOCATED, 8),
#     (tags::BITS_STORED, 8),
#     (tags::HIGH_BIT, 7),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
# dataset.set_str(tags::NUMBER_OF_FRAMES, "2")?;
# let start = [&[0xFF, 0xD8, 0xFF, 0xDB][..], &[0; 996]].concat();
# let fragments = vec![start.clone(), vec![1; 1000], start, vec![2; 500]];
# let pixels = EncapsulatedPixelData::new(vec![], fragments);
# dataset.insert(DataElement::encapsulated_pixel_data(pixels));
# let file = DicomFile::new(FileMeta::default(), dataset);
# let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("registered");
# let bytes = write_file(&file, jpeg, WriteOptions::new())?.bytes;
# let mut source = std::io::Cursor::new(bytes);
use dcmkit::codecs::{CodecRegistry, ImageFrames};
use dcmkit::parser::{ReadOptions, read_file_from};

let options = ReadOptions::new().with_defer_values_above(4096);
let file = read_file_from(&mut source, options)?;

// Two JPEG frames in four fragments, without an offset table. `open` reads what tells them apart.
let syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
let codecs = CodecRegistry::new();
let frames = ImageFrames::open(&file.dataset, syntax, &codecs, &mut source)?;
assert_eq!(frames.len(), 2);
let second = frames.load_compressed(1, &mut source)?;
assert_eq!(second.len(), 1500);
# Ok::<(), Box<dyn std::error::Error>>(())
```

A data set that a read stopped in is marked like one a defect cut short
([above](#the-recovering-read)): it validates without its Pixel Data being missed, and is not
written unless `file.clear_unread()` says that the header alone is meant.

A deflated data set has no offsets in the source, so it is inflated and read whatever the
threshold. `read_file_recovering_from` is the recovering read of a source.

## The pixels of an image

`ImageFrames` gives each frame as bytes, and a compressed one decoded if there is a codec for it.
`samples` reads those bytes as numbers: of each cell the Bits Stored that end at High Bit, signed or
not by Pixel Representation, whatever the other bits hold.

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::uids;
# use dcmkit::object::{DataElement, Dataset};
# let mut dataset = Dataset::new();
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 1),
#     (tags::ROWS, 1),
#     (tags::COLUMNS, 3),
#     (tags::BITS_ALLOCATED, 16),
#     (tags::BITS_STORED, 12),
#     (tags::HIGH_BIT, 11),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
# let pixels = vec![0x01, 0x00, 0xFF, 0x0F, 0x10, 0x00];
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, pixels));
# let syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN;
use dcmkit::codecs::{CodecRegistry, ImageFrames, PlanarConfiguration, SampleValues};
use dcmkit::dictionary::tags;

let order = PlanarConfiguration::ColorByPixel;
let codecs = CodecRegistry::new();
let frames = ImageFrames::of(&dataset, syntax, &codecs)?;
let frame = frames.get(0)?;
let samples = frame.samples()?;

// In one type for nearly every image. An `f64` also takes unsigned samples of 32 bits, and
// floating-point ones.
let values: Vec<i32> = samples.to_vec(order)?;
assert_eq!(values, [1, 4095, 16]);

// Into a buffer that the next frame can use again.
let mut buffer = vec![0.0_f32; samples.sample_count()];
samples.copy_to(order, &mut buffer)?;
assert_eq!(buffer, [1.0, 4095.0, 16.0]);

// In the narrowest type, without a copy where the bytes of the frame permit it.
if let SampleValues::U16(values) = samples.values(order) {
    assert_eq!(values.iter().max(), Some(&4095));
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

`to_vec` and `copy_to` take any number type that holds every value there can be by the attributes,
and return a `SampleError` for one that does not: 12 bits fit an `i16`, 16 unsigned ones do not, and
an `f32` holds integers of up to 24 bits. The samples of a color image come color by pixel or color
by plane, as you ask, whatever its Planar Configuration. In `YBR_FULL_422`, where two pixels share
their CB and CR, both get them, so the samples mean what those of `YBR_FULL` do. No conversion to RGB
is made, and no rescale or window applied.

The numbers can take much more memory than the frame, 64 times as much for pixels of 1 bit in an
`f64`, and nothing limits that. `sample_count` says how many there are before any is read.

A JPEG Baseline image, such as of ultrasound, is nearly always in YCbCr, and decoded it still is:
`YBR_FULL` by its description. `to_rgb` converts the bytes of such a frame, compressed or not, and
returns the description of the result, which `FrameSamples::of` takes. An `RGB` frame comes back as
it is, without a copy; a grayscale one is a `ColorError`.

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::object::{DataElement, Dataset};
# let mut dataset = Dataset::new();
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 3),
#     (tags::PLANAR_CONFIGURATION, 0),
#     (tags::ROWS, 1),
#     (tags::COLUMNS, 2),
#     (tags::BITS_ALLOCATED, 8),
#     (tags::BITS_STORED, 8),
#     (tags::HIGH_BIT, 7),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "YBR_FULL")?;
# let pixels = vec![255, 128, 128, 76, 85, 255];
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, pixels));
# let syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN;
use dcmkit::codecs::{CodecRegistry, ImageFrames, to_rgb};

let codecs = CodecRegistry::new();
let frames = ImageFrames::of(&dataset, syntax, &codecs)?;
let frame = frames.get(0)?;

// A white pixel and a red one.
let (rgb, description) = to_rgb(frame.data(), frame.description())?;
assert_eq!(*rgb, [255, 255, 255, 254, 0, 0]);
assert_eq!(description.photometric_interpretation().as_str(), "RGB");
# Ok::<(), Box<dyn std::error::Error>>(())
```

Some JPEG files declare `RGB` and hold YCbCr. The library follows the attribute, as the standard
asks, and where a marker of the codestream says otherwise, `frame.contradictions()` has a
`Contradiction::ColorSpace`. To go by the marker, correct Photometric Interpretation in the data set
and decode again.

### Images in JPEG 2000

Images in the two transfer syntaxes of JPEG 2000 Part 1 are decoded as any other. Some of it is peculiar to
them:

- **A cut or damaged codestream is an error.** No part of an image is made up. A codestream that states
  neither its end (EOC) nor the length of its last tile-part is also refused if it needs a last byte of 0,
  as that may be the padding of one that was cut. It can be a complete image all the same. One cut is not
  told: where the length is stated and exactly its last byte is missing, with padding in its place. Then
  `frame.contradictions()` has only the missing EOC.
- **Color comes as `RGB`** where the codestream says that its colors were transformed, whatever
  Photometric Interpretation says, and as the data set declares it otherwise.
- **Samples are signed if the codestream or Pixel Representation says so.** The standard has the
  codestream decide, but there are images where only the attribute is right. The bits are the same in
  either case, and `frame.contradictions()` tells.
- **A wrong number of tile-parts is not an error** if all of the data is there. `frame.contradictions()`
  tells.
- **Memory** beside the frame is at most 8 times the limit on a frame
  (`DecodeLimits::with_max_frame_len`) and 1 MiB, what is kept of the headers included. A codestream that
  would take more is refused where it comes to that. An image cut as is usual takes 4 bytes for each
  sample.
- **Time** is bounded as well: a small codestream can state such an order of its packets, or so many code
  blocks and layers, that looking for them takes far longer than decoding does. That is
  `Jpeg2000Error::TooManySteps`. A large image cut into code blocks of fewer than 16 by 16 samples is
  `Jpeg2000Error::TooManyBlocks`. No limit changes either, and an image cut as is usual is below both.
  How far a region of interest is shifted is not limited: with the largest shift there is, 255, decoding
  takes 10 to 16 times as long as for an ordinary image of 8 bits.
- **An image of 15 or 16 bits with a loss** can differ from what other decoders make of it by a few units,
  as the standard leaves the precision of the arithmetic open.

High-Throughput JPEG 2000 and subsampled components are not decoded. Frames are encoded in JPEG 2000
[without a loss](writing.md#compressing-a-frame-as-jpeg-2000) only.

### Images in JPEG XL

JPEG XL is decoded with the feature `jpeg-xl`:

```sh
cargo add dcmkit --features jpeg-xl
```

Every `CodecRegistry` then has the decoder for its three transfer syntaxes, and nothing else changes. Without
the feature, a frame in one of them is an error that names it:

```rust
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
# let mut dataset = Dataset::new();
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 1),
#     (tags::ROWS, 1),
#     (tags::COLUMNS, 2),
#     (tags::BITS_ALLOCATED, 8),
#     (tags::BITS_STORED, 8),
#     (tags::HIGH_BIT, 7),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
# let pixels = EncapsulatedPixelData::new(vec![], [vec![0xFF, 0x0A]]);
# dataset.insert(DataElement::encapsulated_pixel_data(pixels));
use dcmkit::codecs::{CodecError, CodecRegistry, ImageFrameError, ImageFrames};

let codecs = CodecRegistry::new();
let frames = ImageFrames::of(&dataset, uids::JPEGXL, &codecs)?;
if let Err(ImageFrameError::Codec { source, .. }) = frames.get(0) {
    match source {
        CodecError::NoDecoder { feature, .. } => assert_eq!(feature, Some("jpeg-xl")),
        damaged => println!("{damaged}"),
    }
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

- **Memory is not within your limits.** The crate that decodes, `jxl`, does not bound its memory by a limit
  it is given, and can take far more than your limits. Until it does
  ([#990](https://github.com/RobertHabrich/dcmkit/issues/990)), a frame of more than 29 million pixels is
  refused with `JpegXlError::TooManyPixels`, whatever `DecodeLimits` says. The frame you get is within
  `DecodeLimits::with_max_frame_len` as for every codec. A service that takes files from strangers should
  decode in a process whose memory the operating system limits, or leave the feature off.
- **Color always comes as `RGB`,** whatever Photometric Interpretation says, and the description of the
  frame says so.
- **Samples have up to 16 bits.** More, floating-point samples, alpha channels and animations are errors.
- **An image is returned upright** where the codestream says that it is turned or mirrored, so Rows and
  Columns can be swapped. `frame.contradictions()` tells.
- **Signed samples** are told by the samples themselves, as the codestream does not say that they are
  signed. `frame.contradictions()` tells where that is not what Pixel Representation says, and where
  signed samples of a lossy image were far above the range and were cut to it, which a strong loss can cause
  too. In a lossy image that is declared unsigned, samples below 0 are set to 0 without a report, as loss
  alone causes them: if the declaration is wrong, the negative samples are lost. The documentation of
  `JpegXlDecoder` has the rules.
- **A loss is reported where it is certain** (`ImageFrame::loss`): for an image made from a JPEG file, and for
  one in the color space XYB, as encoders usually write lossy images. Another loss is not reported: no
  loss reported is no proof that there was none.
- **A cut or damaged codestream is an error.** No part of an image is made up.
- **A panic in `jxl`** is caught and is `JpegXlError::Panicked`. That does not work where a panic ends the
  process (`panic = "abort"`), nor in WebAssembly.

JPEG XL is not encoded.

## Showing an image

`Renderer` turns a frame into the 8-bit picture a screen shows. Make one per image and keep it. It
holds what it needs of the data set, the windows of every frame of a multi-frame image included.

A grayscale frame is one byte per pixel, 0 black and 255 white, by the steps of PS3.4 §N.2.1: the
Modality LUT or rescale, then a window or VOI LUT, then the inversion that `MONOCHROME1` asks for.

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::object::{DataElement, Dataset};
# let mut dataset = Dataset::new();
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 1),
#     (tags::ROWS, 1),
#     (tags::COLUMNS, 4),
#     (tags::BITS_ALLOCATED, 16),
#     (tags::BITS_STORED, 16),
#     (tags::HIGH_BIT, 15),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
# dataset.set_str(tags::NUMBER_OF_FRAMES, "2")?;
# dataset.set_decimals(tags::RESCALE_SLOPE, &[1.0])?;
# dataset.set_decimals(tags::RESCALE_INTERCEPT, &[-1024.0])?;
# dataset.set_decimals(tags::WINDOW_CENTER, &[40.0, 500.0])?;
# dataset.set_decimals(tags::WINDOW_WIDTH, &[400.0, 2000.0])?;
# let pixels = [24_u16, 1024, 1124, 2024, 24, 1064, 1124, 3024];
# let pixels = pixels.map(u16::to_le_bytes).concat();
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, pixels));
# let syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN;
use dcmkit::codecs::{AppliedVoi, CodecRegistry, ImageFrames, Renderer, Voi, Window};

let codecs = CodecRegistry::new();
let frames = ImageFrames::of(&dataset, syntax, &codecs)?;
let renderer = Renderer::of(&dataset);

// The first frame, with the first window of the data set.
let frame = frames.get(0)?;
let picture = renderer.render(&frame, &Voi::Default)?;
assert_eq!((picture.rows(), picture.columns()), (1, 4));
assert_eq!(picture.pixels(), [0, 102, 166, 255]);

// Scrolling: the next frame, into the same buffer.
let mut pixels = picture.into_pixels();
let frame = frames.get(1)?;
renderer.render_to(&frame, &Voi::Default, &mut pixels)?;
assert_eq!(pixels, [0, 128, 166, 255]);

// The windows a user can choose from, by the names the data set gives them.
for window in renderer.windows(frame.index()) {
    println!("{}: {}", window.index(), window.explanation().unwrap_or("no name"));
}
let applied = renderer.render_to(&frame, &Voi::WindowAt(1), &mut pixels)?;
assert_eq!(pixels, [0, 69, 77, 255]);

// Dragging: start with the window that is shown, and make another each time. A frame shown by a
// VOI LUT has none, nor does one that is all padding.
let shown = applied.voi().and_then(AppliedVoi::window).ok_or("not shown by a window")?;
assert_eq!((shown.center(), shown.width()), (500.0, 2000.0));
let dragged = Window::new(shown.center() + 10.0, shown.width() + 50.0, shown.function())?;
let applied = renderer.render_to(&frame, &Voi::Window(dragged), &mut pixels)?;
assert_eq!(applied.voi().and_then(AppliedVoi::window), Some(dragged));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Keep the `ImageFrame` while its window changes: getting it again decodes it again. A new window
takes one pass over the pixels.

`Voi::Default` is the first usable window of the data set for the frame, or else its first usable
VOI LUT. An image that has neither is shown over its full range if it has up to 8 bits stored, and
over the values of the frame, the lowest black and the highest white, if it has more or has
floating-point samples. The standard would have the full range there too, which leaves a CT image
nearly even gray. The values differ from frame to frame, so scrolling through such an image can
flicker; to avoid that, use the window of one frame for all of them, which `window_of` gives. Take a
frame with content, such as the one in the middle: the window of a frame whose pixels all have the
same value is a threshold, which makes the others black and white.

A pixel with the Pixel Padding Value, or in the Pixel Padding Range, is black, in `MONOCHROME1` too,
and does not count among the values.

A color frame is three bytes per pixel, red, green and blue. The same call renders it, and the
`format` of the picture tells which of the two it is:

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::object::{DataElement, Dataset};
# let mut dataset = Dataset::new();
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 1),
#     (tags::ROWS, 1),
#     (tags::COLUMNS, 2),
#     (tags::BITS_ALLOCATED, 8),
#     (tags::BITS_STORED, 8),
#     (tags::HIGH_BIT, 7),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "PALETTE COLOR")?;
# for (descriptor, data, entries) in [
#     (
#         tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
#         tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
#         [0, 0xFFFF_u16],
#     ),
#     (
#         tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
#         tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
#         [0, 0x8080],
#     ),
#     (
#         tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
#         tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
#         [0x4040, 0],
#     ),
# ] {
#     dataset.set_u16s(descriptor, &[2, 0, 16])?;
#     let entries = entries.map(u16::to_le_bytes).concat();
#     dataset.insert(DataElement::bytes(data, Vr::Ow, entries));
# }
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![0, 1]));
# let syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN;
use dcmkit::codecs::{CodecRegistry, ImageFrames, PixelFormat, Renderer, Voi};

// An image with a palette: dark blue, and orange.
let codecs = CodecRegistry::new();
let frame = ImageFrames::of(&dataset, syntax, &codecs)?.get(0)?;
let picture = Renderer::of(&dataset).render(&frame, &Voi::Default)?;
assert_eq!(picture.format(), PixelFormat::Rgb8);
assert_eq!(picture.pixels(), [0, 0, 64, 255, 128, 0]);
assert!(picture.applied().voi().is_none());
# Ok::<(), Box<dyn std::error::Error>>(())
```

`PALETTE COLOR` goes through the lookup tables of the data set, `YBR_FULL` and `YBR_FULL_422` are
converted to RGB, and samples of more than 8 bits are scaled from the range of Bits Stored. Windows
have no meaning for color, so a `Voi` has no effect on it, whichever it is, and `windows` lists
none: a viewer can pass what the user has set last without looking at the kind of the image. ICC
profiles, alpha tables and Supplemental Palettes are not applied, and segmented palettes are not
read.

A file whose attributes contradict each other is still shown, and the result says what was done:

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::object::{DataElement, Dataset};
# let mut dataset = Dataset::new();
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 1),
#     (tags::ROWS, 1),
#     (tags::COLUMNS, 2),
#     (tags::BITS_ALLOCATED, 8),
#     (tags::BITS_STORED, 8),
#     (tags::HIGH_BIT, 7),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![0, 255]));
# let syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN;
use dcmkit::codecs::{AppliedVoi, CodecRegistry, ImageFrames, RenderIssue, Renderer, Voi};

// A window of width 0, which PS3.3 §C.11.2.1.2.1 does not allow.
dataset.set_decimals(tags::WINDOW_CENTER, &[40.0])?;
dataset.set_decimals(tags::WINDOW_WIDTH, &[0.0])?;

let codecs = CodecRegistry::new();
let frame = ImageFrames::of(&dataset, syntax, &codecs)?.get(0)?;
let picture = Renderer::of(&dataset).render(&frame, &Voi::Default)?;
let applied = picture.applied();
assert!(matches!(applied.voi(), Some(AppliedVoi::FullRange(_))));
assert!(matches!(applied.issues(), [RenderIssue::WindowsNotUsable { .. }]));
for issue in applied.issues() {
    eprintln!("{issue}");
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

An error is for what cannot be done: a window number that the data set does not have, a buffer of
another length than `rendered_len`, a `PALETTE COLOR` image without its lookup tables, or a kind of
frame that is not shown, such as one in `CMYK`. If the data set was read with values left unread,
make the renderer with `Renderer::open` and the source, since lookup tables can be among them.
`Renderer::of` gives an error for a frame that takes one of them.

The Presentation LUT Shape that some images have is not looked at, nor are presentation states,
overlays, masks and shutters.

## Rendering from the command line

`dcmkit render` writes one frame of a file as a PNG picture, rendered as above: 8-bit grayscale for
a grayscale image, 8-bit RGB for a color one, compressed pixel data decoded first.

```sh
dcmkit render image.dcm image.png
dcmkit render --frame 12 --file-window 2 series.dcm slice.png
dcmkit render --window 40,400 ct.dcm soft-tissue.png
dcmkit render --values --max-size 64M big.dcm big.png
```

Frames, windows and VOI LUTs of the file are numbered from 1, as in DICOM: `--frame N` (the first
by default), `--file-window N` for the Nth value of Window Center and Window Width, and
`--file-voi-lut N` for the Nth item of the VOI LUT Sequence. `--window CENTER,WIDTH[,FUNCTION]`
gives a window of your own (`LINEAR`, `LINEAR_EXACT` or `SIGMOID`), `--values` shows from the
lowest value of the frame to its highest, and `--full-range` all the values the image can have.
At most one of the five; without one, the file's first window or VOI LUT, or else what shows the
frame best, as `Voi::Default` does. A color image has no VOI LUT step: the option is reported as a
warning, and the picture is written all the same.

Both file names are required, and an existing output is overwritten, but only once the picture is
rendered and encoded; `-` is a file name, not standard output. `--max-size` limits the rendered
picture in bytes of pixels (256M by default; a number with the suffix K, M or G), not the memory
of the command in all. An output that is the input file is refused. What the file
contradicts itself on, and what the library tells of the picture (`Applied::issues`), is written to
standard error as `dcmkit render: warning: ...`, with exit status 0. Exit status 1 is for a file
that cannot be read or a picture that cannot be written, and 2 for a usage error and for what
cannot be rendered: no Pixel Data, a frame, window or VOI LUT the file does not have, a picture over
the limit. Each says why on standard error.

## Bounds on hostile input

Reading never panics on malformed input, and checks every length against the input that remains
before it allocates for it. What the input does not bound is bounded otherwise: the nesting of
sequences by `TokenReader::MAX_DEPTH`, and by `Limits` the size a deflated data set may inflate
to (256 MiB by default), so that a "deflate bomb" fails with a typed error. Raise that with
`ReadOptions::new().with_limits(Limits::new().with_max_inflated_len(n))` for large deflated
multi-frame images.

## A DICOMDIR's directory

A DICOMDIR links its directory records by byte offsets (PS3.3 Annex F, PS3.10 §8):
`dcmkit::object::dicomdir::Directory` follows them into a tree of patients, studies, series and
instances, using the offset the reader records for every sequence item. Building it never
fails: a link that does not resolve is dropped with a numbered diagnostic (`D0101`…), a record no
link reaches is kept and reported, and the rest of the tree is built all the same.

```rust
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, read_file, write_file};
# // A DICOMDIR of one patient with one study. Its offsets are set by writing it once, reading
# // where the items are, linking the records read by those positions, and writing it again: the
# // writer writes each offset as where the record it names now is.
# fn dicomdir() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
#     let mut patient_record = Dataset::new();
#     patient_record.set_u32s(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, &[0])?;
#     patient_record.set_u16s(tags::RECORD_IN_USE_FLAG, &[0xFFFF])?;
#     let lower = tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY;
#     patient_record.set_u32s(lower, &[0])?;
#     patient_record.set_str(tags::DIRECTORY_RECORD_TYPE, "PATIENT")?;
#     patient_record.set_str(tags::PATIENT_ID, "12345")?;
#     let mut study_record = Dataset::new();
#     study_record.set_u32s(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, &[0])?;
#     study_record.set_u16s(tags::RECORD_IN_USE_FLAG, &[0xFFFF])?;
#     study_record.set_u32s(lower, &[0])?;
#     study_record.set_str(tags::DIRECTORY_RECORD_TYPE, "STUDY")?;
#     study_record.set_uid(tags::STUDY_INSTANCE_UID, "1.2.3")?;
#     let mut dataset = Dataset::new();
#     dataset.set_str(tags::FILE_SET_ID, "BOOK")?;
#     let root = tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
#     dataset.set_u32s(root, &[0])?;
#     let last = tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
#     dataset.set_u32s(last, &[0])?;
#     dataset.set_u16s(tags::FILE_SET_CONSISTENCY_FLAG, &[0])?;
#     let records = vec![patient_record, study_record];
#     dataset.insert(DataElement::sequence(tags::DIRECTORY_RECORD_SEQUENCE, records));
#     let mut meta = Dataset::new();
#     meta.set_uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, uids::MEDIA_STORAGE_DIRECTORY_STORAGE)?;
#     meta.set_uid(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3.9")?;
#     let file = DicomFile::new(FileMeta::new(meta), dataset);
#     let first = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
#     let mut read = read_file(&first)?.into_owned();
#     let item = |index| read.dataset.item(tags::DIRECTORY_RECORD_SEQUENCE, index)?.item_offset();
#     let (patient, study) = (item(0).ok_or("no offset")?, item(1).ok_or("no offset")?);
#     let (patient, study) = (u32::try_from(patient)?, u32::try_from(study)?);
#     read.dataset.set_u32s(root, &[patient])?;
#     read.dataset.set_u32s(last, &[patient])?;
#     let record = read.dataset.item_mut(tags::DIRECTORY_RECORD_SEQUENCE, 0).ok_or("no item")?;
#     record.set_u32s(lower, &[study])?;
#     Ok(write_file(&read, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes)
# }
# let bytes = dicomdir()?;
use dcmkit::object::dicomdir::Directory;
use dcmkit::parser::{ReadOptions, read_file_recovering};

let read = read_file_recovering(&bytes, ReadOptions::new())?;
let directory = Directory::new(&read.file, u64::try_from(bytes.len())?, read.stopped_at);
for patient in directory.roots() {
    println!("{:?} at byte {}", patient.record_type(), patient.offset());
    for study in patient.children() {
        assert_eq!(study.record_type(), Some("STUDY"));
    }
}
for diagnostic in directory.diagnostics() {
    eprintln!("{diagnostic}"); // e.g. D0104: … names byte offset 2316, where no directory record starts
}
assert!(directory.is_consistent());
# Ok::<(), Box<dyn std::error::Error>>(())
```

Each record gives its type, Referenced File ID, referenced SOP Class, SOP Instance and Transfer
Syntax UIDs, and its whole data set (`record.dataset()`). With the recovering read and its
`stopped_at`, a damaged DICOMDIR yields what it still holds: an offset past where reading stopped
is reported as such, not as one that names no record.

Writing a DICOMDIR again with `write_file` or `transcode` moves its records wherever a length
before them changes, the File Meta Information's included, so the writer writes each offset anew:
an offset names the record read at that position, and is written as where that record now is. An
offset that names no record read — broken in the input, or the record replaced by one built in
memory — is refused with `WriteError::DirectoryOffset`, not guessed at. A DICOMDIR is written in
Explicit VR Little Endian only (PS3.10 §8.6): any other transfer syntax is
`WriteError::DirectoryTransferSyntax`. `encode_dataset` writes a bare data set, which cannot know
where in a file its records will be, so it writes the offsets as they are.

## Showing a file to people

`dcmkit::object::listing::Listing` renders a file or data set as the human-readable listing that
`dcmkit dump` prints, one line per element:

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::object::DatasetBuilder;
use dcmkit::object::listing::Listing;

# let dataset = DatasetBuilder::new().sop_class_uid(uids::CT_IMAGE_STORAGE).build()?;
print!("{}", Listing::dataset(&dataset));
# Ok::<(), Box<dyn std::error::Error>>(())
```

It is for people to read, not a format to parse: for that, use [the DICOM JSON Model](json.md).

Text is shown decoded under the data set's Specific Character Set; `Listing::undecoded()` shows
it as stored instead, its bytes read as UTF-8 with U+FFFD for those that are not. That is what
`dcmkit dump --raw` prints, and the form DCMTK's `dcmdump` prints without `+U8`, which writes such
bytes unchanged.
