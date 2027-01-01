# Writing and transcoding

`dcmkit::parser` writes in three ways: `write_file` encodes a `DicomFile` as a new Part-10 file,
`transcode` converts a file read in one transfer syntax to another, and `edit_file` changes a few
elements of a file's bytes and copies the rest as it is, except the lengths that enclose a change.

## Writing a file

`write_file` writes the 128-byte File Preamble, the `DICM` prefix, the File Meta Information and
the data set in the transfer syntax asked for (PS3.10 §7.1), and returns a `Written`: the
`bytes`, and the `warnings` the writer has about them (see
[What a data set shall not hold](#what-a-data-set-shall-not-hold)):

```rust
use dcmkit::dictionary::uids;
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};

let dataset = DatasetBuilder::new()
    .sop_class_uid(uids::CT_IMAGE_STORAGE)
    .sop_instance_uid("1.2.826.0.1.3680043.9.9999.3")
    .patient_name("Doe^John")
    .build()?;
let file = DicomFile::new(FileMeta::default(), dataset);
let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;

let meta = read_file(&bytes)?.meta;
assert_eq!(meta.transfer_syntax(), Some(TransferSyntax::ExplicitVrLittleEndian));
# Ok::<(), Box<dyn std::error::Error>>(())
```

The writer owns the File Meta Information elements that follow from what it writes (PS3.10
Table 7.1-1): the group length, the version, the Media Storage SOP Class and Instance UIDs, copied
from the data set's SOP Class UID (0008,0016) and SOP Instance UID (0008,0018), and the Transfer
Syntax UID. A data set without them fails with `WriteError::MissingSopClassUid` or
`MissingSopInstanceUid`, unless the File Meta Information holds them, as a DICOMDIR's does.
Other group-0002 elements of `file.meta` are carried over. Values are written as they are, padded
to even length with the padding byte of their VR (PS3.5 §6.2, §7.1.1); what cannot be encoded
conformantly, such as a value too long for its length field or an odd-length value of a VR
without a padding byte, is refused with `WriteError::Encode`, never repaired.

Writing compresses and decompresses nothing: under an encapsulated transfer syntax, Pixel Data
is written as the offset table and fragments the data set holds (PS3.5 Annex A.4).

A DICOMDIR is written in Explicit VR Little Endian only (PS3.10 §8.6), else
`WriteError::DirectoryTransferSyntax`. Its records are linked by their positions in the file
(PS3.3 §F.3.2.2), which writing moves, so the writer writes each offset anew as where the record
it named is written; one that names no record read is `WriteError::DirectoryOffset`. See
[A DICOMDIR's directory](reading.md#a-dicomdirs-directory).

## Write options

`WriteOptions` collects the choices; the defaults suit an application that creates or changes
files:

```rust
use dcmkit::encoding::{DeflateLevel, EncodeOptions, SequenceLength};
use dcmkit::parser::{Implementation, WriteOptions};

// Declare your application, not this library, as the implementation (0002,0012)/(0002,0013).
const ACME: Implementation = match Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1") {
    Ok(implementation) => implementation,
    Err(_) => panic!("invalid implementation identity"),
};

let options = WriteOptions::new()
    .with_implementation(ACME)
    .with_encoding(EncodeOptions::new().with_sequence_length(SequenceLength::Undefined))
    .with_deflate_level(DeflateLevel::BEST);
assert_eq!(options.deflate_level.get(), 9);
```

- **Implementation identity.** By default the file declares this library
  (`Implementation::LIBRARY`); an application with its own conformance statement declares its
  own, once, as a `const`. `IdentityPolicy::Preserve` keeps a read file's identity instead.
- **Sequence lengths.** Sequences and items are written with defined lengths by default;
  `SequenceLength::Undefined` writes delimiters instead (PS3.5 §7.5).
- **Deflate level.** `DeflateLevel` (0 to 9, `DEFAULT` 6) sets how hard the data set of a
  Deflated Explicit VR Little Endian file is compressed (PS3.5 Annex A.5); any level reads back
  the same, and it is ignored for every other transfer syntax.
- **Preamble.** It is zeros unless `PreamblePolicy::Preserve` keeps the one read: a preamble
  can make a copy of a file readable as something else.

- **Elements a data set shall not hold.** They are left out by default, `IllegalElements::Keep`
  writes them as they are: see below.

`WriteOptions::pass_through()` writes a file back as it was read: its preamble, its identity,
each sequence and item in the length form it was read with, and the elements a data set shall
not hold. A conformant file read and written in the same transfer syntax comes out byte for byte.

## What a data set shall not hold

Some files hold elements that have no place in a stored data set: group 0002, which belongs in
the File Meta Information alone (PS3.10 §7.1); the command group 0000, which belongs in a DIMSE
command (PS3.5 §7.1); and the groups 0001, 0003, 0005, 0007 and FFFF, which shall not be used
(PS3.5 §7.1, §7.5.1). `write_file` and `transcode` leave each out by default, at any depth, and
report it in `Written::warnings` with its path and an `IllegalReason`; with
`IllegalElements::Keep`, as `pass_through` has it, they write it as it is and report it as kept.
The Group Length (gggg,0000) of any other group is not one of them. `encode_dataset` writes every
element, as a DIMSE command set needs its group 0000, and `edit_file` keeps them, as it keeps
everything it is not asked to change, with a warning each.

```rust
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::parser::{IllegalElements, IllegalReason, WriteOptions, WriteWarningKind, write_file};

# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
// A Transfer Syntax UID in the data set, as some writers leave one.
dataset.set_uid(tags::TRANSFER_SYNTAX_UID, uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
let file = DicomFile::new(FileMeta::default(), dataset);
let explicit = TransferSyntax::ExplicitVrLittleEndian;

let written = write_file(&file, explicit, WriteOptions::new())?;
assert_eq!(written.warnings[0].kind, WriteWarningKind::Dropped(IllegalReason::FileMetaGroup));
assert_eq!(
    written.warnings[0].to_string(),
    "(0002,0010): dropped: group 0002 belongs in the File Meta Information alone (PS3.10 §7.1)"
);

let keep = WriteOptions::new().with_illegal_elements(IllegalElements::Keep);
let kept = write_file(&file, explicit, keep)?;
assert_eq!(kept.warnings[0].kind, WriteWarningKind::Kept(IllegalReason::FileMetaGroup));
assert!(kept.bytes.len() > written.bytes.len());
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Converting between transfer syntaxes

`transcode` converts a file among the uncompressed transfer syntaxes (Implicit and Explicit VR
Little Endian, Explicit VR Big Endian, Deflated Explicit VR Little Endian, and GE's private
Implicit VR Little Endian with big-endian Pixel Data, see
[Reading files](reading.md#ges-private-transfer-syntax)) without touching its
values (PS3.5 §7.3, Annex A.1 to A.3, A.5). Binary values are swapped for big endian, Group
Lengths are recomputed, and an element read from Implicit VR gets the VR the dictionary gives it,
or where that is `US or SS`, the one the data set
[selects](reading.md#us-or-ss-under-implicit-vr):

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::write_file;
use dcmkit::dictionary::tags;
use dcmkit::encoding::{DeflateLevel, TransferSyntax};
use dcmkit::parser::{WriteOptions, read_file, transcode};

# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
# dataset.set_u16s(tags::ROWS, &[512])?;
# let file = DicomFile::new(FileMeta::default(), dataset);
# let implicit = write_file(&file, TransferSyntax::ImplicitVrLittleEndian, WriteOptions::new())?.bytes;
let file = read_file(&implicit)?;
let big = transcode(&file, TransferSyntax::ExplicitVrBigEndian, WriteOptions::pass_through())?.bytes;
let deflated = transcode(
    &file,
    TransferSyntax::DeflatedExplicitVrLittleEndian,
    WriteOptions::new().with_deflate_level(DeflateLevel::BEST),
)?.bytes;

let rows = |bytes: &[u8]| -> Result<Vec<u16>, Box<dyn std::error::Error>> {
    let file = read_file(bytes)?;
    Ok(file.dataset.get(tags::ROWS).ok_or("missing")?.as_u16s()?.to_vec())
};
assert_eq!(rows(&big)?, [512]);
assert_eq!(rows(&deflated)?, [512]);

// And back, byte for byte.
let back = transcode(&read_file(&big)?, TransferSyntax::ImplicitVrLittleEndian, WriteOptions::pass_through())?.bytes;
assert_eq!(back, implicit);
# Ok::<(), Box<dyn std::error::Error>>(())
```

With `pass_through`, a conformant file converted from A to B and back to A reproduces its bytes
if A is Implicit VR Little Endian or neither is (deflated files compared inflated). An explicit-VR
file taken through Implicit VR and back may lose only the VRs Implicit VR cannot recover: a
private VR becomes UN, OB Pixel Data OW, and US or SS the one the data set selects.
Converting to or from GE's syntax swaps only the Pixel Data value, to and from big-endian words.

Explicit VR has a 16-bit length for many VRs, where Implicit VR has 32 bits for all. A value read
from Implicit VR that is longer than 65534 bytes, such as a long list of US or DS, therefore takes
VR UN in an explicit target (PS3.5 §6.2.2), or the VR with a 32-bit length the dictionary lists
beside its own, as LUT Data does OW. The bytes stay the same, and back in Implicit VR the element
has its own VR again. Each value that takes UN for its length is reported in `Written::warnings` as
`WriteWarningKind::Relabelled`, with the VR the element had; a private or unknown element, which is
UN from Implicit VR whatever its length, is not. Only a Private Creator, or an element of group 0002
kept in the data set, is refused, since neither may be UN. `write_file` writes the VR the data set
says, and refuses such a value.

`transcode` refuses with a `TranscodeError` what it cannot convert faithfully: an encapsulated
source or target (for those, see [the next section](#compressing-and-decompressing-the-images-of-a-file)), a DICOMDIR to any
syntax but Explicit VR Little Endian, which is its own (PS3.10 §8.6), a sequence Implicit VR could
not carry, and values left unread. A DICOMDIR's record offsets are written anew, as `write_file`
writes them.

## Compressing and decompressing the images of a file

`dcmkit::codecs::Transcoder` converts a file from any transfer syntax the library decodes to any it
writes, the uncompressed ones and those with an encoder: RLE Lossless, JPEG Lossless, JPEG-LS Lossless,
JPEG 2000 Lossless and JPEG Baseline, or that of an encoder of your own. It writes the attributes that describe the pixel
data to match, and leaves every other element as it was:

```rust
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::core::Vr;
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, FileMeta};
use dcmkit::codecs::Transcoder;
use dcmkit::encoding::TransferSyntax;
use dcmkit::parser::read_file;

# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .build()?;
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 1),
#     (tags::ROWS, 16),
#     (tags::COLUMNS, 16),
#     (tags::BITS_ALLOCATED, 8),
#     (tags::BITS_STORED, 8),
#     (tags::HIGH_BIT, 7),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![90; 256]));
# let file = DicomFile::new(FileMeta::default(), dataset);
# let native = TransferSyntax::ExplicitVrLittleEndian;
# let bytes = dcmkit::parser::write_file(&file, native, Default::default())?.bytes;
let file = read_file(&bytes)?;
let transcoder = Transcoder::default();

// Without loss: the same image, with the UID it had.
let lossless = TransferSyntax::Encapsulated { uid: uids::JPEG_LOSSLESS_SV1 };
let compressed = transcoder.transcode(&file, lossless)?;
assert!(compressed.sop_instance_uid.is_none());

let back = transcoder.transcode(&read_file(&compressed.bytes)?, TransferSyntax::ExplicitVrLittleEndian)?;
let restored = read_file(&back.bytes)?;
assert_eq!(restored.dataset.get(tags::PIXEL_DATA), file.dataset.get(tags::PIXEL_DATA));

// With loss, which has to be allowed: another image, with a UID of its own.
let transcoder = transcoder.with_lossy(true);
let baseline = TransferSyntax::Encapsulated { uid: uids::JPEG_BASELINE8_BIT };
let lossy = transcoder.transcode(&file, baseline)?;
let derived = read_file(&lossy.bytes)?;
let uid = lossy.sop_instance_uid.ok_or("a new one")?;
assert_eq!(derived.dataset.get(tags::SOP_INSTANCE_UID).ok_or("missing")?.strings()?, [uid.as_str()]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

A target that compresses with a loss, JPEG Baseline, is refused unless `with_lossy(true)` allows it, with
`ImageTranscodeError::LossyNotAllowed` and before anything is decoded. To the transfer syntax the image
has already, nothing is compressed, so nothing needs to be allowed.

The result of a lossy encoder is a new instance (PS3.3 §C.7.6.1.1.2, §C.7.6.1.1.5): Lossy Image
Compression is 01, with this method and ratio after those of earlier ones, Image Type says `DERIVED`,
the derivation is described, and Source Image Sequence names the original. `LossyUid` chooses where its
UID comes from, or keeps the old one. For another quality, give `Transcoder::new` a `CodecRegistry`
with your encoder, as in the next section.

An image that the target cannot hold, such as one of 12 bits in JPEG Baseline, is refused with an
`ImageTranscodeError` and never changed to fit. What was changed on the way, such as an attribute that
the codestream contradicts, is in `Transcoded::issues`. To the transfer syntax it has, an image goes
as it is, and needs no codec. A compressed icon in an item is made native.

`transcode_from` takes a source for the values left unread, and `transcode_dataset` a data set without a
file around it.

To know beforehand whether a conversion loses something, such as to ask a user whether it may, ask the
transcoder; the answer does not depend on `with_lossy`. It says
no for the transfer syntax the image is in and for an uncompressed target, and `None` for a compressed
one without an encoder:

```rust
use dcmkit::codecs::Transcoder;
use dcmkit::dictionary::uids;
use dcmkit::encoding::TransferSyntax;

let transcoder = Transcoder::default();
let native = TransferSyntax::ExplicitVrLittleEndian;
let compressed = |uid| TransferSyntax::Encapsulated { uid };
let baseline = compressed(uids::JPEG_BASELINE8_BIT);
assert_eq!(transcoder.adds_loss(native, baseline), Some(true));
assert_eq!(transcoder.adds_loss(baseline, baseline), Some(false));
assert_eq!(transcoder.adds_loss(native, compressed(uids::RLE_LOSSLESS)), Some(false));
assert_eq!(transcoder.adds_loss(native, compressed(uids::JPEG2000)), None);
```

It goes by `Encoder::is_lossy`, which every encoder has to answer, one of your own too;
`CodecRegistry::is_lossy` gives that answer by transfer syntax. An encoder that says it is lossless and
then returns a lossy frame is refused with `CodecError::UndeclaredLoss`.

### From the command line

`dcmkit conv` does the same on files. `--ts` names the target, uncompressed or compressed, and the
input may be compressed too:

```text
dcmkit conv --ts RLELossless in.dcm out.dcm
dcmkit conv --ts JPEGLossless in.dcm out.dcm
dcmkit conv --ts JPEGLSLossless in.dcm out.dcm
dcmkit conv --ts JPEG2000Lossless in.dcm out.dcm
dcmkit conv --ts ExplicitVRLittleEndian compressed.dcm native.dcm
dcmkit conv --ts JPEGBaseline8Bit --allow-lossy --jpeg-quality 85 in.dcm out.dcm
dcmkit conv --ts JPEGBaseline8Bit --allow-lossy --lossy-uid keep in.dcm out.dcm
```

A lossy target, JPEG Baseline, is written only with `--allow-lossy`; without it the command ends with
exit status 2 and writes nothing, and says why. The result is a new instance, as above: `stderr` gives
its new SOP Instance UID and the original. `--lossy-uid keep` keeps the old one, which departs from
PS3.3 §C.7.6.1.1.5, for a file that never leaves your system. `--jpeg-quality` (1 to 100) sets the
quality of JPEG Baseline output. A file already in the target transfer syntax keeps its frames byte
for byte, and its UID, so no `--allow-lossy` is needed. Converting a lossy image to a lossless
syntax decodes it exactly and adds no loss, so nothing is asked for either. A target without an
encoder, such as JPEG 2000 with a loss, and an image the target cannot hold, such as 16-bit samples in JPEG
Baseline, are also exit status 2 with the reason and no file; a file that cannot be read or decoded
is exit status 1.

## Compressing a frame as JPEG Baseline

`CodecRegistry::encode` compresses one native frame. For JPEG Baseline, a lossy compression of 8-bit
grayscale and color images, every registry has a `JpegBaselineEncoder` of the quality 90. For another
quality or color, register your own. The result describes the frame as it is encoded now, so take the
attributes of the pixel data from it:

```rust
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
use dcmkit::codecs::{
    CodecRegistry, Compression, JpegBaselineEncoder, JpegColor, PixelDescription,
    PlanarConfiguration,
};
use dcmkit::core::Uid;

# let mut dataset = Dataset::new();
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 3),
#     (tags::PLANAR_CONFIGURATION, 1),
#     (tags::ROWS, 32),
#     (tags::COLUMNS, 32),
#     (tags::BITS_ALLOCATED, 8),
#     (tags::BITS_STORED, 8),
#     (tags::HIGH_BIT, 7),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     dataset.set_u16s(tag, &[value])?;
# }
# dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "RGB")?;
# dataset.set_strs(tags::IMAGE_TYPE, &["ORIGINAL", "PRIMARY"])?;
# dataset.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4")?;
# dataset.set_str(tags::LOSSY_IMAGE_COMPRESSION, "01")?;
# dataset.set_strs(tags::LOSSY_IMAGE_COMPRESSION_METHOD, &["ISO_14495_1"])?;
# dataset.set_decimals(tags::LOSSY_IMAGE_COMPRESSION_RATIO, &[4.0])?;
# let frame = [[180; 1024], [90; 1024], [60; 1024]].concat();
let encoder = JpegBaselineEncoder::new().with_quality(80)?.with_color(JpegColor::Ybr420);
let codecs = CodecRegistry::new().with_encoder(uids::JPEG_BASELINE8_BIT, encoder);

let description = PixelDescription::of(&dataset)?;
let encoded = codecs.encode(uids::JPEG_BASELINE8_BIT, &frame, &description)?;

let now = encoded.description();
dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, now.photometric_interpretation().as_str())?;
dataset.set_u16s(tags::BITS_ALLOCATED, &[now.bits_allocated()])?;
dataset.set_u16s(tags::BITS_STORED, &[now.bits_stored()])?;
dataset.set_u16s(tags::HIGH_BIT, &[now.high_bit()])?;
if let Some(order) = now.planar_configuration() {
    let by_plane = order == PlanarConfiguration::ColorByPlane;
    dataset.set_u16s(tags::PLANAR_CONFIGURATION, &[u16::from(by_plane)])?;
}

// Lossy: another image than the one it was made from.
if let Compression::Lossy { method } = encoded.compression() {
    let values = |tag| match dataset.get(tag) {
        Some(element) => element.strings(),
        None => Ok(vec![]),
    };
    let mut image_type = values(tags::IMAGE_TYPE)?;
    if let Some(first) = image_type.first_mut() {
        *first = "DERIVED".into();
    }
    let mut methods = values(tags::LOSSY_IMAGE_COMPRESSION_METHOD)?;
    methods.push(method.clone());
    let mut ratios = match dataset.get(tags::LOSSY_IMAGE_COMPRESSION_RATIO) {
        Some(element) => element.decimals()?,
        None => vec![],
    };
    ratios.push(encoded.ratio());

    let image_type: Vec<String> = image_type.into_iter().map(Into::into).collect();
    let methods: Vec<String> = methods.into_iter().map(Into::into).collect();
    dataset.set_strs(tags::IMAGE_TYPE, &image_type)?;
    dataset.set_uid(tags::SOP_INSTANCE_UID, Uid::generate()?.as_str())?;
    dataset.set_str(tags::LOSSY_IMAGE_COMPRESSION, "01")?;
    dataset.set_strs(tags::LOSSY_IMAGE_COMPRESSION_METHOD, &methods)?;
    dataset.set_decimals(tags::LOSSY_IMAGE_COMPRESSION_RATIO, &ratios)?;
}
let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
dataset.insert(DataElement::encapsulated_pixel_data(pixels));
# let strings = |tag| dataset.get(tag).unwrap().strings();
# assert_eq!(strings(tags::PHOTOMETRIC_INTERPRETATION)?, ["YBR_FULL_422"]);
# assert_eq!(dataset.get(tags::PLANAR_CONFIGURATION).unwrap().as_u16s()?[..], [0]);
# assert_eq!(strings(tags::IMAGE_TYPE)?, ["DERIVED", "PRIMARY"]);
# assert_ne!(strings(tags::SOP_INSTANCE_UID)?, ["1.2.3.4"]);
# assert_eq!(strings(tags::LOSSY_IMAGE_COMPRESSION_METHOD)?, ["ISO_14495_1", "ISO_10918_1"]);
# assert_eq!(dataset.get(tags::LOSSY_IMAGE_COMPRESSION_RATIO).unwrap().decimals()?.len(), 2);
# Ok::<(), Box<dyn std::error::Error>>(())
```

An image compressed with loss is another image than the one it was made from, and says so for good
(PS3.3 §C.7.6.1.1.5): value 1 of Image Type is `DERIVED`, the SOP Instance UID is a new one, and Lossy
Image Compression Method and Ratio have a value for each lossy compression, the last for this one. The
two go together value by value, so an image that lacks one of them for an earlier compression needs it
added first. An image that has no Image Type yet needs one, with its value 2 as well.

`JpegColor::Rgb` keeps the color best. PS3.5 §8.2.1 does not permit YCbCr with chrominance for every
pixel in this transfer syntax, so there is no setting for it.

## Compressing a frame as JPEG Lossless

For a compression that gives every sample back, every registry also has a `JpegLosslessEncoder`, for
JPEG Lossless, First-Order Prediction (`uids::JPEG_LOSSLESS_SV1`) and for JPEG Lossless
(`uids::JPEG_LOSSLESS`), whose process allows that predictor too. It has nothing to set: `codecs.encode`
works as above, with the result of `Compression::Lossless`, so the data set stays the image it was
and needs none of the changes that a lossy compression asks for. It takes grayscale of 2 to 16 bits
stored, signed or unsigned, and unsigned `PALETTE COLOR`, `RGB` and `YBR_FULL` (PS3.5 Table 8.2.1-2),
and refuses any other frame instead of changing it. The Bits Stored of a frame are kept, and the
description of the result has them in cells of 8 bits or 16, ending at the High Bit one below them:
take the attributes of the pixel data from it, as for JPEG Baseline.

## Compressing a frame as JPEG-LS

JPEG-LS Lossless (`uids::JPEGLS_LOSSLESS`) mostly makes a shorter codestream than JPEG Lossless, and gives
every sample back too. Every registry has a `JpegLsEncoder` for it, which takes and refuses the same
frames as `JpegLosslessEncoder` (PS3.5 Table 8.2.3-1), has nothing to set either, and describes the
result the same way. The components of a color frame are line-interleaved in one scan. Files in JPEG-LS
Near-Lossless are only read: there is no encoder for it.

## Compressing a frame as JPEG 2000

JPEG 2000 Lossless (`uids::JPEG2000_LOSSLESS`) gives every sample back too, and every registry has a
`Jpeg2000Encoder` for it, with nothing to set. It differs from the two above in what it takes and in what it
says of color:

- It takes more images (PS3.5 Table 8.2.4-1): grayscale from 1 bit stored on, also in cells of 1 bit, as a
  segmentation has them, and grayscale, `RGB` and `YBR_FULL` in cells of up to 40 bits, as long as no more
  than 16 are stored. The result describes the samples in cells of 8 bits or 16, but single bits as single
  bits.
- An `RGB` frame is encoded with the color transformation of JPEG 2000 that loses nothing, and its
  Photometric Interpretation is `YBR_RCT` from then on, as PS3.5 §8.2.4 asks for. Take it from the
  description of the result, as the other attributes. Decoding gives `RGB` again. `YBR_FULL` stays as it is.

Every image has 5 decomposition levels, or as many as its shorter side permits, code blocks of 64 by 64,
and one tile and layer. Beside the codestream, encoding takes 4 bytes for each pixel, or 12 for `RGB`.
Files in JPEG 2000 with a loss are only read: there is no encoder for `uids::JPEG2000`.

## Making a DICOM file from a JPEG file

`dcmkit::codecs::JpegEncapsulator` makes a Secondary Capture Image from a JPEG file. The image is not
decoded or encoded again: its codestream becomes the Pixel Data as it is. The size and the other
attributes of the pixel data come from its headers, and the UIDs are new:

```rust
# use dcmkit::codecs::{CodecRegistry, PixelDescription};
# use dcmkit::dictionary::uids;
use dcmkit::codecs::{JpegEncapsulator, JpegMetadata};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;
use dcmkit::parser::{WriteOptions, read_file, write_file};

# let mut image = Dataset::new();
# for (tag, value) in [
#     (tags::SAMPLES_PER_PIXEL, 1),
#     (tags::ROWS, 16),
#     (tags::COLUMNS, 16),
#     (tags::BITS_ALLOCATED, 8),
#     (tags::BITS_STORED, 8),
#     (tags::HIGH_BIT, 7),
#     (tags::PIXEL_REPRESENTATION, 0),
# ] {
#     image.set_u16s(tag, &[value])?;
# }
# image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
# let description = PixelDescription::of(&image)?;
# let encoded = CodecRegistry::new().encode(uids::JPEG_BASELINE8_BIT, &[90; 256], &description)?;
# let jpeg = encoded.into_fragments().concat();
# let mut other = Dataset::new();
# other.set_str(tags::PATIENT_ID, "4711")?;
# other.set_uid(tags::STUDY_INSTANCE_UID, "1.2.3.4")?;
let mut attributes = Dataset::new();
attributes.set_str(tags::MODALITY, "XC")?;

// `jpeg` is the content of the file, and `other` the data set of an image of the patient.
let made = JpegEncapsulator::new()
    .with_patient_and_study_of(&other)
    .with_attributes(attributes)
    .with_metadata(JpegMetadata::Removed)
    .encapsulate(&jpeg)?;
for issue in &made.issues {
    println!("{issue}");
}

let syntax = made.file.meta.transfer_syntax().ok_or("one is there")?;
let bytes = write_file(&made.file, syntax, WriteOptions::new())?.bytes;
let study = read_file(&bytes)?.dataset.get(tags::STUDY_INSTANCE_UID).cloned();
assert_eq!(study.as_ref(), other.get(tags::STUDY_INSTANCE_UID));
# Ok::<(), Box<dyn std::error::Error>>(())
```

DICOM has a transfer syntax for Baseline JPEG in gray or color, Extended JPEG in gray, and Lossless JPEG.
Any other file is refused with an `EncapsulateJpegError`, such as a progressive one, one in CMYK, or one that
was cut off. Damage within the compressed data is not found without decoding the frame.

`EncapsulatedJpeg::issues` tells what to know before the file is passed on:

- **Metadata.** A photo can tell in its Exif data where and when it was taken. It stays in the image, where
  de-identification does not find it, unless you ask for `JpegMetadata::Removed`.
- **Orientation.** If Exif says that the picture is to be turned, DICOM viewers will show it as it is stored.
- **Color.** Where the file does not say whether it has RGB or YCbCr, the usual is assumed. Give Photometric
  Interpretation if you know better.

The attributes you give win over those of the other data set. Both have to be of the same patient
and study: two values of Patient ID, its issuer or Study Instance UID that differ are an error, and
so are two of Timezone Offset From UTC. Where only one of the two has a Patient ID, nothing can be
compared, so make sure yourself that they are of the same patient. For another study of the patient,
give the patient's attributes yourself. Whether the other image was de-identified is not taken over,
as it says nothing of this one.

An attribute that contradicts the file, such as other Rows, is an error. Nothing is guessed: without a
Modality from you there is none, which is allowed for this kind of image but not usual.

### With dcmkit encapsulate

`dcmkit encapsulate` does the same for a file: `dcmkit encapsulate [options] [--] <in.jpg> <out.dcm>`.

```sh
dcmkit encapsulate --modality XC photo.jpg photo.dcm
dcmkit encapsulate --modality XC --patient-study-of earlier.dcm photo.jpg photo.dcm
dcmkit encapsulate --attributes patient.json -s StudyDescription="Skin check" photo.jpg photo.dcm
dcmkit encapsulate --photometric RGB --remove-metadata photo.jpg photo.dcm
```

The attributes come from these options, all of them optional:

- `-s KEY=VALUE` (or `--set`, repeatable) sets an attribute. `KEY` is a keyword (`PatientName`) or a tag
  (`0010,0010`), as `-k` of `dcmkit find` takes it; several values are separated by a backslash. The value
  is text in the VR of the attribute. One that is not ASCII is written in UTF-8 (`ISO_IR 192`). A sequence,
  a binary value or an attribute the dictionary does not name cannot be given so; that is what
  `--attributes` is for. A value that does not fit its VR, such as a date that is none, is a usage error.
- `--modality CODE` is for `-s Modality=CODE`, such as `XC` for a photo or `OT`. The standard permits a
  Secondary Capture Image without one, but many archives want one: without it the command says so.
- `--photometric VALUE` says what the three color components are: `RGB`, `YBR_FULL`, `YBR_FULL_422`, or for
  gray `MONOCHROME1` or `MONOCHROME2`, in any case.
- `--patient-study-of FILE` takes the patient and the study from a Part-10 file or a DICOM JSON file, which
  the command tells apart by what is in them and not by their names. The image gets a series of its own. A
  Part-10 file is read up to its Pixel Data, and a JSON file that refers to bulk data by a `BulkDataURI` is
  refused: nothing is fetched.
- `--attributes FILE.json` takes any attributes, sequences too, from a DICOM JSON file. `-s` wins over it,
  one attribute at a time.
- `--remove-metadata` leaves Exif, XMP, comments and other metadata out of the pixel data, which stay in it
  without this option.

Everything you give with `-s` is in your shell's history and, while the command runs, in the list of
processes that others on the machine can read. Give the data of a patient in a file, by
`--patient-study-of` or `--attributes`, which carry every attribute and show none of them.

What the library puts into `EncapsulatedJpeg::issues` is written to standard error as
`dcmkit encapsulate: warning: ...`, in words that say what it means and what to do: the colors that were
assumed (and `--photometric` to say otherwise), the metadata that stays with its size, a thumbnail, a
picture that is not upright and so will be shown turned, bytes after the end of the image, a new study.
The exit status is 0 for these, and for the note that no Modality was given.

The result is validated before it is written. A finding of Error severity, which can come from
`--attributes`, for example (`-s` refuses such a value at once), is listed and nothing is written. Warnings are
listed, and the file is written. A finding about an attribute of the patient is listed without its message,
which can hold the value.

Exit status 2 is for a usage error, found before any file is read, and for what is refused: a JPEG file
that DICOM has no transfer syntax for (a progressive one, one in CMYK, one that was cut off), an attribute
that contradicts it, and two sources that give different patients, studies or time zones. It reads
`dcmkit encapsulate: photo.jpg: <reason>`, and the reason for two sources says how to go on: use files of
one patient and study, or give the patient yourself, with `-s` or `--attributes` and without
`--patient-study-of`, to put the image into another study. Neither this message nor any other prints a
patient ID, a name or an issuer. Exit status 1 is for a file that cannot be read and an output that cannot
be written; so is a `--patient-study-of` or `--attributes` file that is neither DICOM nor valid DICOM JSON, or is malformed. An existing output is overwritten, but only once everything else has succeeded, and `-` is a
file name, not standard output. The JPEG file, and a JSON file, can be at most 512 MiB.

## Editing a file without rewriting it

`edit_file` replaces, removes or inserts elements, at any depth, and leaves every other byte as
it was: a deliberately broken test file stays broken everywhere but in the edit. Only the
lengths that enclose an edit change, by its change in size (PS3.5 §7.1, §7.2, §7.5): those of
defined-length sequences and items, and a Group Length of the group concerned.

```rust
# use dcmkit::dictionary::uids;
# use dcmkit::encoding::TransferSyntax;
# use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{WriteOptions, write_file};
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::parser::{Edit, PathStep, ReadOptions, TagPath, edit_file, read_file};

# let mut dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .patient_name("Doe^John")
#     .patient_birth_date("19700102".parse()?)
#     .build()?;
# dataset
#     .push_item(tags::REFERENCED_IMAGE_SEQUENCE, Dataset::new())?
#     .set_uid(tags::REFERENCED_SOP_INSTANCE_UID, "1.2.3.5")?;
# let file = DicomFile::new(FileMeta::default(), dataset);
# let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
let at = TagPath::element;
// (0008,1140)[0].(0008,1155): in the first item of Referenced Image Sequence.
let nested = TagPath::new(vec![
    PathStep::item(tags::REFERENCED_IMAGE_SEQUENCE, 0),
    PathStep::element(tags::REFERENCED_SOP_INSTANCE_UID),
]);
let edits = [
    Edit::replace(at(tags::PATIENT_NAME), DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"ANONYMOUS "[..])),
    Edit::remove(at(tags::PATIENT_BIRTH_DATE)),
    Edit::insert(TagPath::default(), DataElement::bytes(tags::PATIENT_IDENTITY_REMOVED, Vr::Cs, &b"YES "[..])),
    Edit::replace(nested, DataElement::bytes(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, &b"1.2.3.6\0"[..])),
];
let edited = edit_file(&bytes, &edits, &ReadOptions::new())?.bytes;

let file = read_file(&edited)?;
assert!(file.dataset.get(tags::PATIENT_BIRTH_DATE).is_none());
assert_eq!(file.dataset.get(tags::PATIENT_NAME).ok_or("missing")?.strings()?, ["ANONYMOUS"]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

A replacement keeps the element's header when it has the VR the element was read with; under
Explicit VR, a plain value of another VR rewrites the element whole, header included, and under
Implicit VR, whose header holds no VR, another VR is refused, except that an element the dictionary
gives as `US or SS` takes either. An insertion goes where its tag sorts. The empty path is the top-level data set, and
`Edit::replace_meta` and its siblings edit the File Meta Information. A damaged file is edited up
to its first defect and copied from there. What cannot be edited so is refused as a whole with an
`EditError` naming the edit, and nothing is written. `edit_file` returns a `Written` as
`write_file` does: the elements a data set shall not hold that are left in the output are kept,
each reported in its `warnings` (see
[What a data set shall not hold](#what-a-data-set-shall-not-hold)).

A damaged File Meta Information is edited too, as far as its end can be found (PS3.10 §7.1): where
its Group Length (0002,0000) is wrong or missing, or the group is in Implicit VR, it ends at the
first element of another group, where `read_file` finds its end too
([Reading files](reading.md#a-damaged-file-meta-information)). Its defects stay: a wrong Group Length is adjusted by the change in
size and stays as wrong, a missing one is not created, and an element inserted into an Implicit VR
group is encoded in Implicit VR. The data set of a file whose File Meta Information names no
transfer syntax is edited in the one `EditOptions::with_transfer_syntax` gives, and refused
without it.

With `ReadOptions::allow_raw`, a bare data set without the Part-10 header is edited the same way,
its transfer syntax inferred from its first elements as `read_file_with` infers it, or given by
`EditOptions::with_transfer_syntax`, which then applies wherever no leading Transfer Syntax UID
names one (needed where the data set reads more than one way, or is deflated). Leading group-0002
elements, as some such files have, are what `Edit::replace_meta` and its siblings edit. Nothing
in a bare data set declares its encoding, so an edit among its first elements could leave output
the reader infers another encoding from, or none: such an edit is refused with
`EditError::EncodingChanged`, whether the transfer syntax is given or not, unless the input's first
elements inferred none and the output's infer at most the one given.

A deflated data set is edited inflated and compressed again; `edit_file_with` takes
`EditOptions` with the `DeflateLevel` for that, where `edit_file` uses the default:

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::{tags, uids};
# use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, FileMeta};
# use dcmkit::parser::{Edit, ReadOptions, TagPath, WriteOptions, write_file};
use dcmkit::encoding::{DeflateLevel, TransferSyntax};
use dcmkit::parser::{EditOptions, edit_file_with};

# let dataset = DatasetBuilder::new()
#     .sop_class_uid(uids::CT_IMAGE_STORAGE)
#     .sop_instance_uid("1.2.3.4")
#     .patient_name("Doe^John")
#     .build()?;
# let file = DicomFile::new(FileMeta::default(), dataset);
# let bytes = write_file(&file, TransferSyntax::DeflatedExplicitVrLittleEndian, WriteOptions::new())?.bytes;
# let name = TagPath::element(tags::PATIENT_NAME);
# let edits = [Edit::replace(name, DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"ANON"[..]))];
let options = EditOptions::new().with_deflate_level(DeflateLevel::BEST);
let edited = edit_file_with(&bytes, &edits, &ReadOptions::new(), &options)?.bytes;
# assert!(dcmkit::parser::read_file(&edited).is_ok());
# Ok::<(), Box<dyn std::error::Error>>(())
```
