# Images: pixel data and codecs

`dcmkit::codecs` is where the pixels of an image are: what they are (`PixelDescription`), the frames
of the Pixel Data (`NativeFrames`, `ImageFrames`), the codecs that compress and decompress them
(`CodecRegistry`), what a screen shows (`Renderer`), and the conversion of a whole file to
another transfer syntax (`Transcoder`). This chapter goes through them in the order an
application meets them. The examples make their images in memory, which keeps them short; a
file read with `read_file` gives the same data sets.

## What the pixels are

`PixelDescription::of` reads the attributes that say how the samples of a data set are stored (PS3.3
§C.7.6.3): the size, the samples per pixel, the Photometric Interpretation, the bits and so on. It
checks them, and gives an error that names the attribute where one is missing or invalid, or where
two contradict each other, instead of a guess:

```rust
use dcmkit::codecs::{PhotometricInterpretation, PixelDescription};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;

let mut image = Dataset::new();
image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
image.set_u16s(tags::ROWS, &[64])?;
image.set_u16s(tags::COLUMNS, &[64])?;
image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
image.set_u16s(tags::BITS_STORED, &[12])?;
image.set_u16s(tags::HIGH_BIT, &[11])?;
image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;

let pixels = PixelDescription::of(&image)?;
assert_eq!((pixels.rows(), pixels.columns()), (64, 64));
assert_eq!(*pixels.photometric_interpretation(), PhotometricInterpretation::Monochrome2);
assert_eq!(pixels.frame_len()?, 64 * 64 * 2);

image.set_u16s(tags::BITS_STORED, &[20])?;
assert!(PixelDescription::of(&image).is_err(), "more bits stored than allocated");
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Reading frames

`ImageFrames::of` takes the data set, the transfer syntax UID of the file (that of `file.meta`, or the one your
application knows it by) and a `CodecRegistry`. Under an encapsulated transfer syntax it refuses
top-level Pixel Data that is not encapsulated (`ImageFrameError::NotEncapsulated`, PS3.5 Annex A.4);
`ImageFrames::of_item` is for the image in an item, such as an icon, which may be native there. It
gives the frames of the Pixel Data, native or compressed, in one form: `ImageFrame::data` is
the bytes of the frame as `PixelDescription::frame_len` says, in little-endian order, whatever
the codestream was. `FileMeta::transfer_syntax()` is `None` for a transfer syntax the library
does not know, so `transfer_syntax_uid()` is the one to use for a decoder of your own. A native
frame borrows its bytes from the data set:

```rust
use dcmkit::codecs::{CodecRegistry, ImageFrames, PlanarConfiguration};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};
use dcmkit::encoding::TransferSyntax;

let mut image = Dataset::new();
image.set_uid(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)?;
image.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.20")?;
image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
image.set_integers(tags::NUMBER_OF_FRAMES, &[2])?;
image.set_u16s(tags::ROWS, &[2])?;
image.set_u16s(tags::COLUMNS, &[2])?;
image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
image.set_u16s(tags::BITS_STORED, &[16])?;
image.set_u16s(tags::HIGH_BIT, &[15])?;
image.set_u16s(tags::PIXEL_REPRESENTATION, &[1])?;
// Two frames of 2 × 2 signed 16-bit samples: -1000, 0, 40, 1000, and those again.
let samples = [-1000_i16, 0, 40, 1000, -1000, 0, 40, 1000];
let pixels = samples.map(i16::to_le_bytes).concat();
image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, pixels));

// What a file would give: write it, and read it back.
let file = DicomFile::new(FileMeta::default(), image);
let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
let file = read_file(&bytes)?;
// The UID in text; `file.meta.transfer_syntax()`, the `TransferSyntax`, is taken as well.
let syntax = file.meta.transfer_syntax_uid().ok_or("a file has one")?;

let frames = ImageFrames::of(&file.dataset, syntax, &CodecRegistry::new())?;
assert_eq!(frames.len(), 2);
let frame = frames.get(1)?;
assert_eq!(frame.data().len(), 8);

// The same bytes as numbers, whatever cells they are in.
let values = frame.samples()?.to_vec::<i32>(PlanarConfiguration::ColorByPixel)?;
assert_eq!(values, [-1000, 0, 40, 1000]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`ImageFrames::iter` goes over all the frames. Nothing is kept between calls: each `get` decodes
its frame again. For native pixel data only, `NativeFrames::of` gives the same bytes without
a codec.

### Frames left unread

A large file need not be read whole. With `ReadOptions::with_defer_values_above`, the Pixel Data stays in
the file, and `ImageFrames::open` and `load` take the file as the source of the bytes of the one
frame asked for, or of its fragments:

```rust,no_run
use dcmkit::codecs::{CodecRegistry, ImageFrames};
use dcmkit::parser::{ReadOptions, read_file_from};
use std::fs::File;
use std::io::BufReader;

let mut source = BufReader::new(File::open("image.dcm")?);
let options = ReadOptions::new().with_defer_values_above(1024);
let file = read_file_from(&mut source, options)?;

let codecs = CodecRegistry::new();
let syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
let frames = ImageFrames::open(&file.dataset, syntax, &codecs, &mut source)?;
let last = frames.load(frames.len() - 1, &mut source)?;
println!("{} bytes", last.data().len());
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Decoding

A compressed image has its frames as fragments (PS3.5 Annex A.4). `ImageFrames::of` finds the
frames among them, by the offset table, or by the number of fragments, or by how the codestreams of
the transfer syntax start, and decodes the one you ask for with the codec of the registry for the
transfer syntax. Pixel Data that is not in fragments under an encapsulated transfer syntax is no
compressed image: `of` refuses it with `ImageFrameError::NotEncapsulated`, where `of_item` takes
the image in an item as it is. `CodecRegistry::new()` has these:

| Transfer syntax | Decodes | Encodes |
|---|---|---|
| Explicit and Implicit VR Little Endian, Explicit VR Big Endian, Deflated Explicit VR | native, no codec | native, no codec |
| Encapsulated Uncompressed Explicit VR Little Endian | yes | yes |
| Deflated Image Frame Compression | yes | no |
| RLE Lossless | yes | yes |
| JPEG Baseline (Process 1) | yes | yes, lossy |
| JPEG Extended (Process 2 and 4) | yes | no |
| JPEG Lossless (Process 14), and with Selection Value 1 | yes | yes |
| JPEG-LS Lossless | yes | yes |
| JPEG-LS Near-Lossless | yes | no |
| JPEG 2000 Lossless Only | yes | yes |
| JPEG 2000 | yes | no |
| JPEG XL Lossless, JPEG XL JPEG Recompression, JPEG XL | see [Features](#features-and-the-tolerance-of-the-decoders) | no |
| HTJ2K | no | no |

A transfer syntax without a codec is an
error naming it (`CodecError::NoDecoder` on decoding, `NoEncoder` on encoding), and for one whose
decoder is behind a feature that is off, the error names the feature. `CodecRegistry::is_lossy` is
`Some` for the transfer syntaxes that have an encoder, and tells whether it loses information:

```rust
use dcmkit::codecs::CodecRegistry;
use dcmkit::dictionary::uids;

let codecs = CodecRegistry::new();
assert_eq!(codecs.is_lossy(uids::RLE_LOSSLESS), Some(false));
assert_eq!(codecs.is_lossy(uids::JPEGLS_LOSSLESS), Some(false));
assert_eq!(codecs.is_lossy(uids::JPEG2000_LOSSLESS), Some(false));
assert_eq!(codecs.is_lossy(uids::JPEG_LOSSLESS_SV1), Some(false));
assert_eq!(codecs.is_lossy(uids::JPEG_BASELINE8_BIT), Some(true));
assert_eq!(codecs.is_lossy(uids::DEFLATED_IMAGE_FRAME_COMPRESSION), None, "decoded only");
assert_eq!(codecs.is_lossy(uids::JPEG2000), None, "decoded only");
```

The frame that comes back says what the codestream said. Where the codestream and the attributes of the
data set differ, such as in the number of rows, the codestream wins, and
`ImageFrame::contradictions` lists the difference instead of failing: a frame that is
readable is not refused for a wrong attribute next to it. The same holds for the Photometric
Interpretation, which a decoder may have changed (PS3.5 §8.2): `ImageFrame::description` is the
description of the bytes you hold, not necessarily that of the data set.

Decoding is bounded where the codestream does not bound it: `DecodeLimits` caps the size of what a
decoder may allocate for a frame, and a codestream that asks for more is a `CodecError`, never a
crash. A decoder returns the color components as encoded; `dcmkit::codecs::to_rgb` converts a color
frame in YCbCr to RGB, and the renderer below does it for you.

## Compressing a file

`Transcoder` converts a file to a transfer syntax that has an encoder (table above), and writes the
attributes that describe the Pixel Data to match. Lossless targets give every sample back; a lossy one
makes a new image, with a new SOP Instance UID (PS3.3 §C.7.6.1.1.5), and is refused unless you allow
it: with `Transcoder::with_lossy(true)`, on the command line with `--allow-lossy`. The pixels of the
examples here are made as in
[Writing and transcoding](writing.md#compressing-and-decompressing-the-images-of-a-file), which
has the rest: the lossy attributes, the UID of the result, and `dcmkit conv`.

```rust
use dcmkit::codecs::{CodecRegistry, ImageFrames, ImageTranscodeError, Transcoder};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, DatasetBuilder, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};

let mut dataset = DatasetBuilder::new()
    .sop_class_uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
    .sop_instance_uid("1.2.826.0.1.3680043.9.9999.21")
    .build()?;
for (tag, value) in [
    (tags::SAMPLES_PER_PIXEL, 1),
    (tags::ROWS, 32),
    (tags::COLUMNS, 32),
    (tags::BITS_ALLOCATED, 8),
    (tags::BITS_STORED, 8),
    (tags::HIGH_BIT, 7),
    (tags::PIXEL_REPRESENTATION, 0),
] {
    dataset.set_u16s(tag, &[value])?;
}
dataset.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
let gradient: Vec<u8> = (0..32 * 32).map(|i| (i % 32 * 8) as u8).collect();
dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, gradient.clone()));
let native = TransferSyntax::ExplicitVrLittleEndian;
let file = DicomFile::new(FileMeta::default(), dataset);
let written = write_file(&file, native, WriteOptions::new())?;
let file = read_file(&written.bytes)?;

let rle = TransferSyntax::Encapsulated { uid: uids::RLE_LOSSLESS };
let compressed = Transcoder::default().transcode(&file, rle)?;
let compressed = read_file(&compressed.bytes)?;
let syntax = compressed.meta.transfer_syntax_uid().ok_or("a file has one")?;
assert_eq!(syntax, uids::RLE_LOSSLESS);

// Decoding gives the samples back, as lossless means.
let frames = ImageFrames::of(&compressed.dataset, syntax, &CodecRegistry::new())?;
assert_eq!(frames.get(0)?.data(), gradient);

// A lossy target, which `adds_loss` tells beforehand, is refused before anything is encoded...
let baseline = TransferSyntax::Encapsulated { uid: uids::JPEG_BASELINE8_BIT };
let transcoder = Transcoder::default();
assert_eq!(transcoder.adds_loss(native, baseline), Some(true));
let refused = transcoder.transcode(&file, baseline);
assert!(matches!(refused, Err(ImageTranscodeError::LossyNotAllowed { .. })));

// ...unless you allow it. The result is another image.
let lossy = transcoder.with_lossy(true).transcode(&file, baseline)?;
assert!(lossy.sop_instance_uid.is_some());
# Ok::<(), Box<dyn std::error::Error>>(())
```

To compress one frame instead, without a file, `CodecRegistry::encode` takes the bytes and the
description and returns an `EncodedFrame`, whose `into_fragments` go into
`EncapsulatedPixelData` (see the section on [a codec of your own](#a-codec-of-your-own)).

## Rendering

`Renderer` makes the 8-bit picture a screen shows from a frame, by the attributes of the data set
(PS3.4 §N.2.1). Make one for the image, and keep it. For grayscale it applies the Modality LUT or the
rescale, then the window (or VOI LUT) the data set holds, or one you choose with `Voi`, and
inverts `MONOCHROME1`; the result has one byte per pixel (`PixelFormat::Gray8`), 0 black and 255
white:

```rust
use dcmkit::codecs::{CodecRegistry, ImageFrames, PixelFormat, Renderer, Voi, Window};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};

let mut image = Dataset::new();
image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
image.set_u16s(tags::ROWS, &[1])?;
image.set_u16s(tags::COLUMNS, &[4])?;
image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
image.set_u16s(tags::BITS_STORED, &[12])?;
image.set_u16s(tags::HIGH_BIT, &[11])?;
image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
image.set_decimals(tags::RESCALE_SLOPE, &[1.0])?;
image.set_decimals(tags::RESCALE_INTERCEPT, &[-1024.0])?;
image.set_decimals(tags::WINDOW_CENTER, &[40.0])?;
image.set_decimals(tags::WINDOW_WIDTH, &[400.0])?;
// Air, water, 100 HU and bone, as a CT would store them.
let pixels = [24_u16, 1024, 1124, 2024].map(u16::to_le_bytes).concat();
image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, pixels));

let renderer = Renderer::of(&image);
let frames = ImageFrames::of(&image, uids::EXPLICIT_VR_LITTLE_ENDIAN, &CodecRegistry::new())?;
let frame = frames.get(0)?;

// With the window of the data set.
let soft = renderer.render(&frame, &Voi::Default)?;
assert_eq!(soft.format(), PixelFormat::Gray8);
assert_eq!(soft.pixels(), [0, 102, 166, 255]);

// With a window of yours, into a buffer that is used again.
let mut buffer = soft.into_pixels();
let bone = Voi::Window(Window::linear(500.0, 2000.0)?);
renderer.render_to(&frame, &bone, &mut buffer)?;
assert_eq!(buffer, [0, 64, 77, 191]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

What the file got wrong and the renderer worked around, such as a window of width 0, is not an error:
`Rendered::applied().issues()` lists it. `Renderer::windows` lists the windows of the data set,
and `Voi::Values` and `Voi::FullRange` are the other choices.

Color is rendered the same way, to `PixelFormat::Rgb8`. `RGB` is scaled to 8 bits, `YBR_FULL` and
`YBR_FULL_422` are converted, and `PALETTE COLOR` goes through its lookup tables. A window has no
meaning for color, so `Voi` has no effect on it:

```rust
use dcmkit::codecs::{CodecRegistry, ImageFrames, PixelFormat, Renderer, Voi};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};

let mut image = Dataset::new();
image.set_u16s(tags::SAMPLES_PER_PIXEL, &[3])?;
image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "RGB")?;
image.set_u16s(tags::PLANAR_CONFIGURATION, &[0])?;
image.set_u16s(tags::ROWS, &[1])?;
image.set_u16s(tags::COLUMNS, &[2])?;
image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
image.set_u16s(tags::BITS_STORED, &[8])?;
image.set_u16s(tags::HIGH_BIT, &[7])?;
image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
// A red pixel and a blue one.
image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![255, 0, 0, 0, 0, 255]));

let frames = ImageFrames::of(&image, uids::EXPLICIT_VR_LITTLE_ENDIAN, &CodecRegistry::new())?;
let picture = Renderer::of(&image).render(&frames.get(0)?, &Voi::Default)?;
assert_eq!(picture.format(), PixelFormat::Rgb8);
assert_eq!(picture.pixels(), [255, 0, 0, 0, 0, 255]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

The renderer applies no Presentation LUT, overlays, masks, shutters or ICC profiles; its documentation
lists what it leaves out.

## Making a DICOM file from a JPEG file

A JPEG file that DICOM can carry as it is (Baseline, Extended in gray, Lossless) becomes a
Secondary Capture Image without being decoded or encoded again: `JpegEncapsulator::encapsulate`
makes the data set around its codestream, from its headers, and returns `issues` that tell what to
know before the file is passed on, such as Exif metadata that stays in the image. The example takes
the JPEG from the encoder of the registry; a file of your own is read into the same `&[u8]`.
[Writing and transcoding](writing.md#making-a-dicom-file-from-a-jpeg-file) has the options, and
the command `dcmkit encapsulate`.

```rust
use dcmkit::codecs::{CodecRegistry, JpegEncapsulator, PixelDescription};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::Dataset;
use dcmkit::parser::{WriteOptions, read_file, write_file};

let mut shape = Dataset::new();
for (tag, value) in [
    (tags::SAMPLES_PER_PIXEL, 1),
    (tags::ROWS, 16),
    (tags::COLUMNS, 16),
    (tags::BITS_ALLOCATED, 8),
    (tags::BITS_STORED, 8),
    (tags::HIGH_BIT, 7),
    (tags::PIXEL_REPRESENTATION, 0),
] {
    shape.set_u16s(tag, &[value])?;
}
shape.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
let description = PixelDescription::of(&shape)?;
let encoded = CodecRegistry::new().encode(uids::JPEG_BASELINE8_BIT, &[90; 256], &description)?;
let jpeg = encoded.into_fragments().concat();

let mut attributes = Dataset::new();
attributes.set_str(tags::MODALITY, "XC")?;
let made = JpegEncapsulator::new().with_attributes(attributes).encapsulate(&jpeg)?;

let syntax = made.file.meta.transfer_syntax().ok_or("one is there")?;
let bytes = write_file(&made.file, syntax, WriteOptions::new())?.bytes;
let read = read_file(&bytes)?;
assert_eq!(read.meta.transfer_syntax_uid(), Some(uids::JPEG_BASELINE8_BIT));
assert_eq!(read.dataset.get(tags::ROWS).ok_or("rows")?.as_u16s()?[..], [16]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## A codec of your own

A type that implements `Decoder`, `Encoder` or both is registered for a transfer syntax UID, a
private one or one the library has a codec for, which it then replaces. That is how an application brings in a
codec the library does not have, or one it wants other than the library's, such as a wrapper of a C
library. The one below stores an 8-bit image as its rows and columns, and then its samples as they are
(it compresses nothing; the point is the shape of the traits):

```rust
use dcmkit::codecs::{
    CodecError, CodecRegistry, CodestreamHeader, Compression, DecodeRequest, Decoded, Decoder,
    Encoded, Encoder, ImageFrames, PixelDescription,
};
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};

#[derive(Debug)]
struct Plain;

/// The rows and columns of a codestream, and the samples after them.
fn split(codestream: &[u8]) -> Result<([u8; 2], &[u8]), CodecError> {
    match codestream {
        [rows, columns, samples @ ..] => Ok(([*rows, *columns], samples)),
        _ => Err(CodecError::malformed("no header")),
    }
}

impl Decoder for Plain {
    // What the codestream says of itself, without decoding it.
    fn header(&self, codestream: &[u8]) -> Result<CodestreamHeader, CodecError> {
        let ([rows, columns], _) = split(codestream)?;
        Ok(CodestreamHeader::new().with_rows(rows.into()).with_columns(columns.into()))
    }

    fn decode(&self, codestream: &[u8], request: &DecodeRequest<'_>) -> Result<Decoded, CodecError> {
        let ([rows, columns], samples) = split(codestream)?;
        // The size is the codestream's, everything else that of the data set.
        let description = request.description().clone().with_size(rows.into(), columns.into())?;
        if samples.len() != usize::from(rows) * usize::from(columns) {
            return Err(CodecError::malformed("not as many samples as pixels"));
        }
        Ok(Decoded::new(samples.to_vec(), description))
    }
}

impl Encoder for Plain {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        let size = (u8::try_from(description.rows()), u8::try_from(description.columns()));
        let (Ok(rows), Ok(columns)) = size else {
            return Err(CodecError::unsupported("only up to 255 rows and columns"));
        };
        let codestream = [&[rows, columns][..], frame].concat();
        Ok(Encoded::new(codestream, description.clone(), Compression::Lossless))
    }

    // Every encoder says whether it loses information: transcoding goes by it.
    fn is_lossy(&self) -> bool {
        false
    }
}

let mut image = Dataset::new();
image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
image.set_u16s(tags::ROWS, &[4])?;
image.set_u16s(tags::COLUMNS, &[4])?;
image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
image.set_u16s(tags::BITS_STORED, &[8])?;
image.set_u16s(tags::HIGH_BIT, &[7])?;
image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;

// A UID of your own, for a transfer syntax of your own.
let syntax = "1.2.826.0.1.3680043.9.9999.7";
let codecs = CodecRegistry::new().with_decoder(syntax, Plain).with_encoder(syntax, Plain);

let frame: Vec<u8> = (0..16).collect();
let encoded = codecs.encode(syntax, &frame, &PixelDescription::of(&image)?)?;
let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
image.insert(DataElement::encapsulated_pixel_data(pixels));

let frames = ImageFrames::of(&image, syntax, &codecs)?;
assert_eq!(frames.get(0)?.data(), frame);
# Ok::<(), Box<dyn std::error::Error>>(())
```

A `Transcoder` made with `Transcoder::new(codecs)` uses the registry too, so a file can be
converted to the syntax of your encoder and back. Registering is also how to change what the library
does: `JpegBaselineEncoder` is registered with a quality of 90, and a registry with
`.with_encoder(uids::JPEG_BASELINE8_BIT, …)` of another quality replaces it. A codec is untrusted-input
code: check what the codestream claims against the bytes there are before you allocate, as
`DecodeRequest::limits` asks.

## Features and the tolerance of the decoders

The codecs are in `dcmkit` itself and need no Cargo feature, but for JPEG XL: its decoder is behind the
feature `jpeg-xl`, off by default, and without it a JPEG XL image is an error that names the feature. Its
memory [is not within your limits](reading.md#images-in-jpeg-xl).

Lossless decoders give the one right answer, bit for bit. For the lossy ones (such as JPEG Baseline and
Extended, JPEG-LS Near-Lossless, lossy JPEG 2000 and lossy JPEG XL) the standard fixes the accuracy of the decoding but not its last
bit, so ADR 0008 tests them against tolerances and does not promise the same bytes as another decoder.
