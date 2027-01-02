# Changelog

What changed for users of the library and the `dcmkit` tool, per release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The library and the tool carry the same
version, and before 1.0 a release may break the public API ([roadmap](docs/roadmap.md)); each break
is listed under **Breaking**. From 0.5.0 on, both are on crates.io as `dcmkit` and `dcmkit-cli`; a
release before that is its git tag.

Each release names the edition of the DICOM standard its tables are generated from
(`dcmkit::dictionary::EDITION`, [ADR 0004](docs/decisions/0004-standard-editions.md)).

## [Unreleased]

### Breaking
- **encoding:** `TransferSyntax::Encapsulated` holds an `EncapsulatedSyntax`, a type with a private UID, in place of the public field `uid`, so no value of it holds a UID that is not an encapsulated transfer syntax. It is built only by `TransferSyntax::from_uid` and the constants such as `TransferSyntax::JPEG_BASELINE8_BIT`; read its UID with `TransferSyntax::uid()` (#1007).

  | Before | Now |
  |--------|-----|
  | `TransferSyntax::Encapsulated { uid: uids::RLE_LOSSLESS }` | `TransferSyntax::RLE_LOSSLESS` |
  | `TransferSyntax::Encapsulated { uid }` (a UID in a variable) | `TransferSyntax::from_uid(uid)`, an `Option` |
  | `TransferSyntax::Encapsulated { uid, .. }` as a pattern | `TransferSyntax::Encapsulated(syntax)`, and `syntax.uid()`, or `ts.uid()` on the whole |
- **object:** `EncapsulatedPixelData::frame_count` and `frame_fragments` take a `&FrameLayout`, what
  the data set says of where the frames are, instead of the Number of Frames (#683):

  | Before | Now |
  |--------|-----|
  | the value of Number of Frames (0028,0008), read from `dataset` | `&FrameLayout::of(&dataset)?`, which also reads the Extended Offset Table |
  | `Some(n)` | `&FrameLayout::new().with_number_of_frames(n)` |
  | `None` | `&FrameLayout::new()` |

  They now give `None` where they gave frames that may be wrong: for a Basic Offset Table whose
  first entry is not 0, which PS3.5 Annex A.4 does not allow, and for one with another number of
  entries than the Number of Frames, if one is given. `EncapsulatedPixelData::frames` tells which
  (#877).

  With `FrameLayout::of` there is also an error where there were frames before: for a damaged,
  incomplete or contradicting Extended Offset Table, which was ignored until now, and for a damaged
  Number of Frames beside a Basic Offset Table.
- **parser:** an element that the dictionary gives as `US or SS`, such as Smallest Image Pixel Value
  (0028,0106) or Pixel Padding Value (0028,0120), is read from Implicit VR with the VR that PS3.3
  selects, where it was always US: SS if Pixel Representation (0028,0103) is 1, in the same data
  set or the nearest one around it, with the standard's own rules for Real World Value First and Last
  Value Mapped and for the LUT Descriptor of a Presentation or VOI LUT. The value's bytes are the
  same, so -1 now reads as -1 and not as 65535, in JSON too; `dcmkit dump` lists the element as SS.
  The items of a UN in an explicit VR file are read so as well; an element that was encoded with a VR
  keeps it, and `TokenReader` still gives US (#139).

  | Before | Now, where the element is SS |
  |--------|-----|
  | `element.as_u16s()?`, and a cast `as i16` | `element.as_i16s()?`; `as_u16s` is a `ValueError::VrMismatch` |
  | the number of entries of a LUT descriptor, `as_u16s()?[0]` | `as_i16s()?[0] as u16`: its first and third values are unsigned whatever the VR |
- **codecs:** `Transcoder` refuses a conversion that would compress with a loss, such as to JPEG
  Baseline, with the new `ImageTranscodeError::LossyNotAllowed`, before anything is read or decoded.
  Call `with_lossy(true)` on it to allow that. Without a call, nothing changes for a lossless or an
  uncompressed target and for the transfer syntax the image is in; `Transcoder::adds_loss` tells which
  conversions it is about. `dcmkit conv` and `dcmkit store` go on asking for `--allow-lossy`, and the
  Storage SCU goes by `Transcoding::with_lossy`, whatever the `Transcoder` it is given allows. This
  concerns code built on `main` only, as 0.5.1 had no `Transcoder` (#960).

  | Before | Now |
  |--------|-----|
  | `Transcoder::default().transcode(&file, jpeg_baseline)` | `Transcoder::default().with_lossy(true).transcode(&file, jpeg_baseline)` |

### Added
- **encoding:** `TransferSyntax` has a constant for each encapsulated transfer syntax, named as the registry keyword in `dictionary::uids`: `TransferSyntax::JPEG_BASELINE8_BIT`, `TransferSyntax::RLE_LOSSLESS`, and so on, usable in `const` items (#1007).
- **encoding:** `impl From<TransferSyntax> for Uid`, so the transfer syntaxes of a service (`with_transfer_syntaxes`) can be given as `TransferSyntax` values (#1007).
- **codecs:** `ImageFrames::of`, `of_item`, `open` and `open_item`, and `CodecRegistry::with_decoder`, `with_encoder`, `with_codestream_start`, `is_lossy` and `encode`, take the transfer syntax as a UID in text or as a `TransferSyntax`, so `FileMeta::transfer_syntax()` goes in as it is; `TransferSyntax` implements `AsRef<str>` (its UID) (#961).
- **docs:** `dcmkit` with the feature `jpeg-xl`, every codec, builds for `wasm32-unknown-unknown`;
  CI builds it on every change. The guide says what a page needs besides: `getrandom`'s feature
  `wasm_js`, in the crate that becomes the module, for the calls that make a UID (#708).
- **validate:** V0112, an error: Pixel Data, Float Pixel Data, Double Float Pixel Data, Waveform
  Data or Overlay Data in an item of a private sequence, or of a standard sequence nested in one,
  where the SOP Class UID of the data set, or, where it has none, the Media Storage SOP Class UID
  of the file's File Meta Information, is one the standard defines, which makes it a Standard
  Extended SOP Class (PS3.5 §7.8.2, PS3.2 §7.3). A private SOP Class UID, none, or one that was
  not read is not reported (#983).
- **validate, CLI:** two new errors about the Photometric Interpretation (0028,0004), so a file that
  had no finding, or none of severity error, can now have one, and `dcmkit validate` can exit
  differently for it. `V0403` (`Rule::PhotometricNotForTransferSyntax`): a standard value that PS3.5 §8.2
  does not allow for the transfer syntax, such as `YBR_FULL` under JPEG Baseline, which allows
  `YBR_FULL_422` and `RGB`, or `YBR_RCT` in native Pixel Data; checked with or without an IOD, and in icons.
  `V0404` (`Rule::PhotometricNotForUltrasound`): one that the US Image Module does not allow for the
  transfer syntax in a color ultrasound image (PS3.3 §C.8.5.6.1.2), such as `YBR_FULL_422` uncompressed.
  The transfer syntax is that of the File Meta Information or of
  `ValidateOptions::with_transfer_syntax`; without one only native Pixel Data is checked, by `V0403` (#850).
- **validate, CLI:** a new error, `V0210` (`Rule::PixelDataNotEncapsulated`), so a file that had no
  error can now have one, and `dcmkit validate` can exit differently for it: at the top level of a
  data set in an encapsulated transfer syntax, Pixel Data (7FE0,0010) that is not in Encapsulated
  Format (native, or a sequence of items written with a defined length), or Float or Double Float
  Pixel Data (PS3.5 §A.4, §8.2). It needs the transfer syntax, from the File Meta Information or
  `ValidateOptions::with_transfer_syntax`, and is not reported for Pixel Data in sequence items (#500).
- **codecs:** a decoder can say that the codestream of a frame was compressed with a loss:
  `Decoded::with_loss(method)`, with the Defined Term of Lossy Image Compression Method (0028,2114)
  or a term of its own, and `Decoded::loss`. `ImageFrame::loss` gives it for a frame of
  `ImageFrames`, and `Transcoder` treats an image with such a frame as one in JPEG Baseline (#940).
- **codecs:** a new module for pixel data. `PixelDescription::of` gives what the attributes of a
  data set, or of an item such as an icon, say of the pixel data it holds: size, samples per pixel,
  Photometric Interpretation (`PhotometricInterpretation`, a value the standard does not define kept
  in `Other`), Planar Configuration, bits allocated, bits stored, high bit, integer or
  floating-point samples and the number of frames; `frame_len` is the size of an uncompressed
  frame. Where a needed attribute is missing or not valid, or attributes contradict each other on
  how the samples are stored, the result is a typed `PixelDescriptionError` that names them; some
  departures from the standard that leave this clear, such as text padded with NUL, are accepted, as
  listed on `PixelDescription::of` (#680).
- **codecs:** the frames of native (uncompressed) Pixel Data, Float Pixel Data and Double Float
  Pixel Data. `NativeFrames::of` takes the data set, or an item such as an icon; `get` gives frame
  `n` of a value in memory, and `load` that of a value left unread as well, reading only the bytes
  of that frame. A frame is always `frame_len` bytes, little endian, and starts with its first pixel,
  also where frames of 1-bit pixels start within a byte. Where the value is too short, each frame
  that is not completely there is a `NativeFrameError::Truncated` with its number and the others can
  be read; where it is too long, `surplus_len` says by how much (#681).
- **codecs:** the frames of any image through one reader, native or compressed, in memory or left
  unread. `ImageFrames::of` and `ImageFrames::open` take the data set, its transfer syntax UID and a
  `CodecRegistry`; `get` and `load` give a frame as native bytes with the `PixelDescription` that
  holds for them, and with each `Contradiction` between the codestream and the data set, whose frame
  is decoded as the codestream says. `DecodeLimits` bounds the size of a decoded frame, 256 MiB by
  default: one that is larger by the codestream's header and the data set is refused before memory
  is allocated for it, and one that turns out larger when the codec returns it.
  `CodecRegistry::encode` makes the fragment of a native frame and tells whether samples were lost,
  and the compression ratio. An application adds a codec of its own, or replaces one of the library,
  with the traits `Decoder` and `Encoder`; for it `PixelDescription` has `with_size`, `with_samples`
  and `with_cell`. The library has a codec, `EncapsulatedUncompressed`, for Encapsulated
  Uncompressed Explicit VR Little Endian (1.2.840.10008.1.2.1.98); a frame in a compressed transfer
  syntax without one is a `CodecError::NoDecoder` (#684).
- **codecs:** RLE Lossless (1.2.840.10008.1.2.5) is decoded and encoded, by the codec `RleLossless`
  that every `CodecRegistry` has. It reads cells of 1 bit, and of any number of whole bytes that
  takes at most 15 segments for a pixel, and writes what PS3.5 Table 8.2.2-1 permits. A damaged
  codestream is a `CodecError::Malformed` with an `RleLosslessError` that says what is wrong. For an
  image whose codestream ends too early, register `RleLossless::new().with_missing_filled(true)`: it
  fills what is missing with 0 and reports it as the new `Contradiction::Missing` (#686).
- **codecs:** the frames of an image with several fragments per frame and no offset table.
  `ImageFrames` finds them by where the codestreams start in the fragments, in JPEG, JPEG-LS, JPEG
  2000 and HTJ2K, also where the library has no decoder yet. It holds only if there are as many starts
  as frames and the first fragment is one; anything else is the new
  `FrameError::CodestreamStarts` or `FrameError::FirstFragmentNoStart`. Only the numbers are compared,
  so faults that cancel each other out, such as a missing start and a Number of Frames that is one too
  low, go undetected. Such images were `FrameError::Unsettled`, which `EncapsulatedPixelData::frames` and `DeferredPixelData::frames` still
  return. `CodecRegistry::with_codestream_start` adds the start for another transfer syntax. For pixel
  data left unread, `ImageFrames::open` reads at most 32 bytes of each fragment, and
  `ImageFrames::of` returns the new `ImageFrameError::FragmentStartsUnread` (#685).
- **codecs:** a compressed frame as it is stored, without decoding it or having a decoder:
  `ImageFrames::compressed`, and `load_compressed` for pixel data left unread, give the fragments of
  a frame joined. For native pixel data that is the new `ImageFrameError::NotCompressed` (#685).
- **codecs:** the samples of a frame as numbers. `ImageFrame::samples`, or `FrameSamples::of` for the
  bytes of any native frame and its `PixelDescription`, takes the Bits Stored that end at High Bit
  out of each cell, extends the sign of signed samples, and gives them color by pixel or color by
  plane, as asked, whatever the Planar Configuration. `values` gives the narrowest type
  (`SampleValues`), borrowed from the frame where its bytes permit it; `to_vec::<T>` any number type
  that holds every value the description allows, such as `i32` for nearly all images; `copy_to` the
  same into a buffer that is used again. In `YBR_FULL_422` and `YBR_PARTIAL_422` both pixels get the
  CB and the CR they share. Cells of 1 bit and of any whole number of bytes are read, up to 64 bits
  stored, and floating-point samples. What cannot be given is a `SampleError`, such as a type that is
  too narrow, or `YBR_FULL_422` with Planar Configuration 1, whose layout the standard does not
  define (#682).
- **codecs:** frames are rendered for display, as 8-bit pictures: of grayscale with 0 black and 255
  white, and of color in RGB (`PixelFormat`). `Renderer::of` reads what the data set says once, for
  all frames, and `render` or `render_to`, into a buffer that is used again, applies the Modality
  LUT or rescale, the window or VOI LUT, and the inversion of `MONOCHROME1`, taken for each frame
  from its functional groups where the image has them. `Voi` selects a window or VOI LUT of the data
  set, a `Window` of yours with the function `LINEAR`, `LINEAR_EXACT` or `SIGMOID`, the values of
  the frame, or its full range. `Voi::Default` takes the first usable window, or else the first
  usable VOI LUT; without either, an image of up to 8 bits is shown over its full range, and one of
  more bits or of floating-point samples over the values of the frame, where the standard has the
  full range for all. Pixel padding is black. The result says what was applied and, as
  `RenderIssue`s, what in the attributes contradicts something or could not be used. The
  Presentation LUT Shape is not looked at. `ImageFrame::index` tells which frame of the image one
  is, and two frames are equal only if it is the same (#704).
- **codecs:** `Renderer` renders color as well, three bytes for each pixel. `PALETTE COLOR` goes
  through the Palette Color Lookup Tables of the data set, of whose 16-bit entries the higher byte
  is shown, or all of them as they are if none is above 255. `RGB` is scaled from the range of Bits
  Stored, up to 64 bits, and `YBR_FULL` and `YBR_FULL_422` of up to 16 bits are converted as `to_rgb`
  does. A window has no effect on color, whichever is asked for, and `Applied::voi` is `None`. Tables
  that contradict their descriptors are used, and reported as `RenderIssue`s, as is an image declared
  as `RGB` whose codestream says YCbCr. A palette that is missing or segmented is a
  `RenderError::NoPalette`, and a frame of another kind, such as `CMYK`, a `RenderError::Unsupported`.
  ICC profiles, alpha tables and Supplemental Palettes are not applied (#705).
- **codecs:** JPEG Lossless is decoded, 1.2.840.10008.1.2.4.70 (first-order prediction, the usual
  one) and 1.2.840.10008.1.2.4.57 (any predictor), by the codec `JpegDecoder` that every
  `CodecRegistry` has: 2 to 16 bits a sample, one component or several, with restart intervals. A
  frame is color-by-pixel. A codestream that is damaged is a `CodecError::Malformed`, and one of a
  kind that is not decoded, such as progressive JPEG or subsampled components, a
  `CodecError::Unsupported`, both with a `JpegError` that says what, and at which byte where there
  is one. Images of encoders that write 16 bits too many after the code for a difference of 32768
  are decoded where the fault shows, and it is reported as a `Contradiction`. For an image whose codestream ends too early, register
  `JpegDecoder::new().with_missing_filled(true)` (#689).
- **codecs:** JPEG Baseline (Process 1), 1.2.840.10008.1.2.4.50, and JPEG Extended (Process 2 and 4),
  1.2.840.10008.1.2.4.51, are decoded by the same `JpegDecoder`: 8 and 12 bits a sample, one
  component or several, any sampling factors, with restart intervals and in one scan or several. A
  frame has all samples of every component, color-by-pixel: chrominance of fewer samples is
  interpolated, rounded up and down in alternate columns from the middle of two values, so that its
  mean stays, and an image declared as `YBR_FULL_422` comes as `YBR_FULL`. Only integers are used,
  so the samples are the same on every platform; in the images compared, those of DCMTK differ in a
  few of 100, and by 1 at most. The components stay as they were encoded. Where the
  markers of JFIF or Adobe say otherwise than Photometric Interpretation, such as YCbCr for an image
  declared as `RGB`, the attribute is followed and the new `Contradiction::ColorSpace` reports it
  (#690).
- **codecs:** JPEG-LS Lossless (1.2.840.10008.1.2.4.80) and JPEG-LS Near-Lossless
  (1.2.840.10008.1.2.4.81) are decoded, by the codec `JpegLsDecoder` that every `CodecRegistry` has:
  2 to 16 bits a sample, components in scans of their own, line- or sample-interleaved, with preset
  coding parameters and restart intervals. So `dcmkit conv` and `Transcoder` convert such files too.
  A frame is color-by-pixel, its colors as they were encoded, but for the color transforms of
  Hewlett-Packard, which are not in the standard: in an image declared as `RGB` they are undone and
  reported as a `Contradiction`. A codestream that is damaged is a `CodecError::Malformed`, and one of
  a kind that is not decoded, with a mapping table or subsampled components, a
  `CodecError::Unsupported`, both with a `JpegLsError` that says what. For an image whose codestream
  ends too early, register `JpegLsDecoder::new().with_missing_filled(true)` (#693).
- **codecs:** JPEG 2000 Lossless Only (1.2.840.10008.1.2.4.90) and JPEG 2000 (1.2.840.10008.1.2.4.91)
  are decoded, by `Jpeg2000Decoder`, which every `CodecRegistry` has. So `dcmkit conv` and `render`,
  `dcmkit store` to send in another transfer syntax, and `Transcoder` take such images too. Samples of
  1 to 16 bits are decoded, signed or not, gray or color, and color that the codestream transformed
  comes as `RGB`. Tiles, layers, all progression orders, packed packet headers (PPM, PPT) and regions of
  interest are decoded; subsampled components, components that differ in precision or sign,
  High-Throughput JPEG 2000 and the extensions of Part 2 are not.

  A codestream that is cut short is an error, not an image with a part made up, and so is one whose
  data show that they are damaged. A 0 at the end may be padding that hides a cut: a codestream without
  EOC and without the length of its last tile-part is an error if a packet needs that 0, even if the
  image is complete. With that length, a cut of exactly one byte that was padded is not told, and only
  the missing EOC is reported. A codestream that would take more memory than 8 times
  `DecodeLimits::max_frame_len` and 1 MiB is refused, and so is one in which there is far more to look
  for than to decode (`Jpeg2000Error::TooManySteps`) or that cuts a large image into very small code
  blocks (`Jpeg2000Error::TooManyBlocks`). Errors carry a `Jpeg2000Error`.

  Samples are signed if the codestream or Pixel Representation says so. That, an irreversible codestream
  in the lossless transfer syntax, a JP2 file around it, a wrong number of tile-parts and other
  departures are reported as a `Contradiction` (#695, #951).
- **codecs:** Deflated Image Frame Compression (1.2.840.10008.1.2.8.1), which 1-bit Segmentation
  images use, is decoded, by the codec `DeflatedImageFrame` that every `CodecRegistry` has. So
  `dcmkit conv` and `Transcoder` convert such files too, but not to it, as there is no encoder. A frame
  is inflated to at most its size by the attributes and the byte that can pad it to an even length. A
  stream that inflates to more, to less, that is cut or that is damaged is a `CodecError::Malformed`
  with a `DeflatedImageFrameError` that says which. For an image whose stream lacks a part of the
  frame, register `DeflatedImageFrame::new().with_missing_filled(true)` (#688).
- **codecs:** JPEG Baseline (1.2.840.10008.1.2.4.50) is encoded, by `JpegBaselineEncoder`, which every
  `CodecRegistry` has with its defaults: the quality 90, and color as YCbCr with chrominance shared by
  two pixels. `with_quality` takes 1 to 100, and `with_color` a `JpegColor`: `Ybr422`, `Ybr420` for a
  shorter codestream, or `Rgb` to keep the color best. It takes unsigned samples of 8 Bits Stored in
  `MONOCHROME1`, `MONOCHROME2`, `RGB`, `YBR_FULL` and `YBR_FULL_422`; any other is a
  `CodecError::Unsupported`. The result says that it is lossy,
  by `ISO_10918_1`, and its ratio (#692).
- **codecs:** JPEG Lossless with the first-order predictor (1.2.840.10008.1.2.4.70) is encoded, by
  `JpegLosslessEncoder`, which every `CodecRegistry` has for it and for JPEG Lossless
  (1.2.840.10008.1.2.4.57), which allows that predictor too. It takes `MONOCHROME1` and `MONOCHROME2`
  of signed or unsigned samples, and unsigned `PALETTE COLOR`, `RGB` and `YBR_FULL`, of 2 to 16 Bits
  Stored in cells of 8 or 16, color-by-pixel or by plane, and gives every sample back. The Huffman
  table is made for each frame. Any other frame, such as a frame of 1 bit stored or of signed color
  samples, is a `CodecError::Unsupported` with a `JpegError`, the new `Precision` where it is the
  samples that do not fit (#691).
- **codecs:** JPEG-LS Lossless (1.2.840.10008.1.2.4.80) is encoded, by `JpegLsEncoder`, which every
  `CodecRegistry` has for it, so `Transcoder`, `dcmkit conv` and `dcmkit store --transfer-syntaxes`
  write it too. It takes the frames that `JpegLosslessEncoder` takes, gives every sample back, and
  mostly makes a shorter codestream. A color frame is in one line-interleaved scan. Any other frame is a
  `CodecError::Unsupported` with a `JpegLsError`, the new `Precision` where it is the samples that do not
  fit, and the new `NotPermitted` where it is the Photometric Interpretation (#694).
- **codecs:** JPEG 2000 Lossless Only (1.2.840.10008.1.2.4.90) is encoded, by `Jpeg2000Encoder`, which
  every `CodecRegistry` has for it, so `Transcoder`, `dcmkit conv` and `dcmkit store --transfer-syntaxes`
  write it too. It gives every sample back, and takes grayscale, signed or unsigned, of 1 to 16 bits
  stored in cells of 1, 8, 16, 24, 32 or 40 bits, so also the single bits of a segmentation; unsigned
  `RGB` and `YBR_FULL` in cells of 8 or more; and unsigned `PALETTE COLOR` in cells of 8 or 16. An `RGB`
  image is encoded with the reversible color transformation, and its Photometric Interpretation becomes
  `YBR_RCT` (PS3.5 §8.2.4); decoded, it is `RGB` again. Any other frame is a `CodecError::Unsupported`
  with a `Jpeg2000Error`, the new `SampleSize` where it is the samples that do not fit, and the new
  `NotPermitted` where it is the Photometric Interpretation. JPEG 2000 (.91) is only decoded (#697).
- **codecs:** JPEG XL Lossless, JPEG XL JPEG Recompression and JPEG XL (1.2.840.10008.1.2.4.110, .111 and
  .112) are decoded, by `JpegXlDecoder`, with the new feature `jpeg-xl`, which is off by default and brings
  the crate `jxl`. Every `CodecRegistry` then has the decoder, and the `dcmkit` command does, so `conv`,
  `render` and `store` take such images. Without the feature, a frame is a `CodecError::NoDecoder` that
  names it. Samples of 1 to 16 bits are decoded, signed or not; color always comes as `RGB`, and an image
  that the codestream turns or mirrors comes upright. Samples of more bits, floating-point samples, alpha
  channels and animations are a typed `JpegXlError`. A loss is reported for an image made from a JPEG
  file (`ISO_10918_1`) and for one in the color space XYB (`ISO_18181_1`), and `Transcoder` sets Lossy Image
  Compression (0028,2110) to 01 for it; any other loss is not reported. In a lossy image declared
  unsigned, samples below 0 are set to 0 without a report.

  **Its memory is not within `DecodeLimits`:** `jxl` does not bound it by a limit of the caller yet, and
  can take far more, and a frame of more than 29 million pixels is refused for now (#990). A service
  that decodes files from strangers should limit the memory of the process, or leave the feature off (#698).
- **codecs:** `to_rgb` converts the bytes of a `YBR_FULL` or `YBR_FULL_422` frame, native or decoded,
  to RGB, color-by-pixel, by the equations of PS3.3 §C.7.6.3.1.2, for up to 16 bits a sample. It
  returns the `PixelDescription` of the result with it, and an `RGB` frame as it is, without a copy.
  For any other Photometric Interpretation it is a `ColorError` (#690).
- **deid:** `PixelDataDeclaration::of` tells which images to look at, since the library does not look
  at pixel data: whether a data set holds any, and what it declares of burned-in annotation
  (0028,0301) and of recognizable visual features (0028,0302): `Some(true)` for `YES`,
  `Some(false)` for `NO`, and `None` where it does not say, as most files do not (#862).
- **object:** one frame of encapsulated Pixel Data that was left unread can be read without the
  others. `DeferredPixelData::frames` gives a `Frames`: for each frame, where its fragments are, from
  the Basic Offset Table that `load_offset_table` returned and a `FrameLayout`.
  `EncapsulatedPixelData::frames` gives the fragments of each frame of Pixel Data that was read, by
  the same rules. Where the frames cannot be told apart, or an offset table contradicts the
  standard, the fragments or the Number of Frames, both return a typed `FrameError` that says why,
  as the deferred form does for a table that is not as long as the one in the file; `frame_count`
  and `frame_fragments` return `None` (#127, #877).
- **object:** the frames of encapsulated Pixel Data are found through the Extended Offset Table
  (7FE0,0001) and its lengths (7FE0,0002), which large multi-frame images have instead of the Basic
  Offset Table. `FrameLayout::of` reads them, with the Number of Frames (0028,0008), from the data
  set or item that holds the Pixel Data, and `FrameLayout::new` and its `with_*` functions build the
  same by hand. A damaged value, or one left unread, is a `FrameError` and never taken for an absent
  one; so are tables that do not fit each other or the fragments (#683).
- **tools:** `dcmkit render [--frame N] [--window C,W[,FUNCTION] | --file-window N | --file-voi-lut N |
  --values | --full-range] [--max-size BYTES] <in.dcm> <out.png>` writes one frame as a PNG, as
  `Renderer` renders it: 8-bit grayscale or 8-bit RGB, compressed pixel data decoded. Frames, file
  windows and file VOI LUTs are numbered from 1. What the library tells of the picture, and a VOI
  option given for a color image, are warnings on stderr; a file or request that cannot be rendered
  is exit status 2 with the reason, an unreadable file or unwritable output is 1, and the output is
  written only once the picture is complete (#706).
- **codecs:** `Transcoder` converts a file (`transcode`, or `transcode_from` with a source for values
  left unread) or a data set (`transcode_dataset`) from any transfer syntax the library decodes to any
  it writes: the uncompressed ones, RLE Lossless, JPEG Lossless, JPEG-LS Lossless, JPEG 2000 Lossless and
  JPEG Baseline, or that of your own `Encoder`. The attributes that describe the pixel data are written to match, and
  every other element stays. A lossless result keeps the SOP Instance UID. A lossy one is a new instance: it has a new
  UID, unless `LossyUid` says otherwise, `DERIVED` in Image Type, Lossy Image Compression 01 with the
  method and ratio appended, a Derivation Description, and the original in Source Image Sequence; it is
  made only after `with_lossy(true)` (#960). To
  the transfer syntax it has, an image goes as it is. Compressed images in items are made native. An
  image the target cannot hold is a typed `ImageTranscodeError`, and `Transcoded::issues` tells what
  was changed on the way. The Pixel Data made for one result is limited, to 2 GiB by default
  (`with_max_pixel_data_len`), where a compressed frame counts for its bytes and 72 more (#699).
- **tools:** `dcmkit encapsulate` makes a DICOM file of a JPEG file, its codestream as it is, by
  `JpegEncapsulator` (#703). Attributes come from `-s KEY=VALUE` (a keyword or a tag, repeatable),
  `--modality`, `--photometric`, from the patient and study of another Part-10 or DICOM JSON file
  (`--patient-study-of`, told apart by what is in it), and from a DICOM JSON file with any attributes,
  sequences too (`--attributes`; `-s` wins). What was assumed (the colors, a new study), kept
  (metadata, a thumbnail), left out (`--remove-metadata`, bytes after the image) or is to be known
  (an orientation other than upright, no Modality) is on stderr as `warning:` lines in plain words.
  The result is validated before it is written; an invalid one, two patients or studies, a JPEG
  file the standard has no transfer syntax for, and an attribute that contradicts it are exit status
  2 naming the file and why, with nothing written, and never with a patient ID or name on stderr.
- **codecs:** `JpegEncapsulator` makes a DICOM instance, a Secondary Capture Image, from a JPEG file
  without encoding it again: Baseline in gray or color, Extended in gray, and Lossless. The Image
  Pixel Module comes from the headers of the file, the UIDs are new, and the patient and study from
  another data set (`with_patient_and_study_of`) or from you (`with_attributes`); where the two have
  texts in different character sets that conflict, the texts become UTF-8, and where they have
  another Patient ID, Issuer of Patient ID, Study Instance UID or Timezone Offset From UTC, that is
  an error. What had to be assumed, and what a photo can give away, such as Exif with a place in it,
  is in `EncapsulatedJpeg::issues`; `with_metadata` leaves such metadata out. A file of another
  process, such as a progressive one, one that was cut off, and an attribute that contradicts the
  file are a typed `EncapsulateJpegError`. `JpegError` has `NoEnd`, for a codestream without its end
  marker, which decoding still accepts (#702).
- **codecs:** `Encoder::keeps_unused_bits` tells whether an encoder keeps the bits of a cell outside
  Bits Stored, where older images have overlays. It is `false` unless an encoder says otherwise (#699).
- **tools:** `dcmkit conv` writes the compressed transfer syntaxes the library has an encoder for,
  Encapsulated Uncompressed, RLE Lossless, JPEG Lossless, JPEG-LS Lossless, JPEG 2000 Lossless and JPEG
  Baseline, and reads compressed files for any target, by `Transcoder` (#701). A lossy target, JPEG Baseline, needs
  `--allow-lossy`: without it exit status 2, nothing written. The result is a new instance with a new SOP Instance UID,
  which stderr gives with the original, unless `--lossy-uid keep` keeps the old one;
  `--jpeg-quality 1-100` sets the quality. A file already in the target syntax keeps its frames; a lossy
  image converted to a lossless target is decoded exactly, with no new loss and no new UID. A target
  without an encoder, such as JPEG 2000 with a loss, and an image the target cannot hold, such as 16-bit samples in
  JPEG Baseline, are exit status 2 with the reason; before, `--ts` named uncompressed transfer syntaxes
  only for a DICOM file.
- **codecs:** `Encoder::is_lossy`, which every encoder has to implement, tells whether it changes
  samples, and `CodecRegistry::is_lossy(uid)` gives it for a transfer syntax, `None` where there is no
  encoder, so that a target can be known as lossy before any frame is encoded (#701).
  `Transcoder::adds_loss(from, to)` says whether a conversion is a new loss: not for the transfer
  syntax an image has already, nor for an uncompressed target. An encoder that says it is lossless and
  returns a frame compressed with a loss is refused with `CodecError::UndeclaredLoss` (#929).
- **services:** the Storage SCU transcodes if you ask for it. `StoreScu::with_transcoding` takes a
  `Transcoding`, the transfer syntaxes to transcode into in order of preference and the `Transcoder`
  that does it. They are proposed for each SOP Class too, and an instance whose own is not accepted is
  sent as a copy in the first that is accepted and can hold its image, one that compresses with a loss
  only after `Transcoding::with_lossy`. `Outcome::transcoded` has what was made of it, with the new
  SOP Instance UID of a lossy copy, and `NotSent::Transcode` why an instance could not be. An
  association that ends while an instance is transcoded is opened again, once for each such instance.
  Without the option nothing changes (#801).
- **tools:** `dcmkit store --transfer-syntaxes TS[,TS...]` does that on the command line, with
  `--allow-lossy` for transfer syntaxes that compress with a loss and `--jpeg-quality` for JPEG Baseline.
  A line says in which transfer syntax a copy was sent, and under which new SOP Instance UID; in JSON
  `sent_transfer_syntax`, `sent_sop_instance`, `issues` and `warnings` do (#801).
- **parser:** `WriteError::OutOfMemory`, where there is no memory for the encoded data set in
  `write_file`, `transcode` or `transcode_dataset`, which aborted the process. For a deflated target it
  is about the data set before it is deflated; what the deflated one needs beside it can still abort
  (#699).
- **iod:** `Module::type_overrides` lists the attributes of a module whose Type counts instead of the
  one another module gives them, each a `TypeOverride` with the attribute's place, the modules
  overridden and the sentence of PS3.3 that says so. The `condition` of Frame Increment Pointer in the
  SC Multi-frame Image Module no longer has that clause (#384).

### Changed
- **validate:** `V0208` (`Rule::VrNotSelected`) also reports the LUT Descriptor (0028,3002) of a VOI
  LUT after a Modality LUT, a rescaling, or the Pixel Value Transformation of functional groups, and
  in sequence items such as a presentation state's; until now it was checked only in a data set with
  none of these. A CT image of unsigned pixels with a Rescale Intercept of -1024 and the descriptor
  encoded as US now has an error, as its rescaled values can be negative (PS3.3 §C.11.2.1.1). The rule
  is the one the reader applies to Implicit VR, but only a VR that is certain is reported. Nothing is
  for a CT image without a Rescale Type whose values are never negative, as it may be in Hounsfield
  Units (§C.8.2.1), and after a Variable Modality LUT Sequence only SS is, for a VOI LUT that is for
  all images (§C.11.35). An SS descriptor is no longer reported in an image or presentation state with
  a Mask Subtraction Sequence (0028,6100), such as an XA or XRF image of Pixel Representation 0: the
  subtraction comes before the VOI LUT, and its result is signed (PS3.4 §N.2.1.2) (#501).
- **codecs:** `ImageFrames::of` and `open` refuse Pixel Data (7FE0,0010) at the top level that was
  read as one run of bytes, loaded or left unread, under a transfer syntax the library knows to be
  encapsulated (Encapsulated Uncompressed among them; Deflated Explicit VR Little Endian is not
  one), with the new `ImageFrameError::NotEncapsulated`, which names the transfer syntax. PS3.5
  Annex A.4 requires Encapsulated Format there, and such bytes may be compressed, so they are no
  longer given as native frames, where they were, or `Truncated` if they were too few. Pixel Data
  with no bytes is refused alike. Native Pixel Data in an item, Float and Double Float Pixel Data, and
  a transfer syntax the library does not know are as before; so is `NativeFrames::of`, which has no
  transfer syntax to judge by. The image in an item, such as an icon, is read with the new
  `ImageFrames::of_item` and `open_item`, which never refuse bytes for the transfer syntax. `Transcoder`
  and `dcmkit conv` already refused such a file with `ImageTranscodeError::NotEncapsulated`;
  `dcmkit render` now says so (#882).
- **tools:** `dcmkit conv` reads a Part-10 file from the file, not whole into memory first, and
  converts the frames of the Pixel Data one at a time (`Transcoder::transcode_from`): a large
  multi-frame image that compresses well, such as a 300 MiB native one converted to RLE Lossless,
  peaked at about 10 MiB where it took 315 MiB. The output, the warnings, the notes, the messages
  and the exit statuses are the same. What is still in memory: the Pixel Data that the conversion
  makes (limited to the library's 2 GiB, as before), the finished file, and, as one piece each,
  the other values longer than 1 MiB, Pixel Data that stays as it is (a conversion between
  uncompressed transfer syntaxes, or to the same compressed one) and a deflated data set. Input
  that cannot seek, such as a pipe, is read whole first, as before (#930).
- **parser:** `transcode` and `transcode_dataset` write a `US or SS` element from Implicit VR with the
  VR PS3.3 selects, where they went by Pixel Representation (0028,0103) alone. Three attributes can
  get another VR in the explicit VR file: Real World Value First and Last Value Mapped are SS with
  floating-point pixel data, the LUT Descriptor of a Presentation LUT is US, and that of a VOI LUT
  follows the Modality LUT or rescaling before it, so that it is SS for an unsigned CT image whose
  Rescale Intercept is -1024. In an enhanced image that is the Pixel Value Transformation of the
  frame or of all frames, in a presentation state also the Variable Modality LUT Sequence (#139).
- **parser:** a read with `with_defer_values_above` reads five more attributes whatever the threshold,
  in any transfer syntax, where their value has at most 64 bytes: Pixel Representation, Bits Stored,
  and Rescale Intercept, Slope and Type, which select US or SS under Implicit VR. With a threshold
  below their length they were left unread (#139).
- **parser:** `edit_file` accepts a replacement of VR US or SS for a `US or SS` element in Implicit VR,
  whose header holds neither; it refused SS (#139).
- **parser:** `transcode` and `transcode_dataset` convert an Implicit VR data set with a value longer
  than 65534 bytes to explicit VR where they refused it: a value whose VR has a 16-bit length there,
  such as a long list of US or DS, is written with VR UN, its bytes unchanged, as PS3.5 §6.2.2 says.
  Each is reported in `Written::warnings` as the new `WriteWarningKind::Relabelled`, with the VR it
  had; `dcmkit conv` prints it, and the C-GET SCP now sends such an instance. Still refused are a
  Private Creator that long and an element of group 0002 that long kept in the data set, as neither
  may be UN, and any such value in `write_file`, `encode_dataset` and `edit_file` (#134).
- **deid:** a de-identified copy that holds pixel data says that the library did not look at
  it: De-identification Method (0012,0063) gets one more value, the last,
  `dcmkit: pixel data not examined`. It is there whatever the profile, `Profile::table_only`
  included, and whatever the file declares, and also where the data set was read only in part.
  Patient Identity Removed (0012,0062) stays `YES`, as the standard requires
  ([ADR 0012](docs/decisions/0012-pixel-data-not-examined.md), #862).

### Fixed
- **validate:** `V0208` (`Rule::VrNotSelected`) is no longer reported for any element inside a
  private sequence, at any depth, standard sequences nested in its items included: the standard
  elements there use the VRs PS3.6 defines, and their semantics and the definition of their
  attribute values are implementation dependent (PS3.5 §7.8.2), so nothing selects one. The Pixel
  Data of a vendor's compressed icon in a private sequence was reported as OB with 16 Bits
  Allocated. A file that had this error can now have none; `V0201` and the other rules are
  unchanged (#979).
- **validate:** `V0210` (`Rule::PixelDataNotEncapsulated`) also reports top-level Pixel Data
  (7FE0,0010) of length zero in an encapsulated transfer syntax, which it passed over: a value with
  no bytes is not in Encapsulated Format either (PS3.5 §A.4). A file that had no error can now have
  one (#974).
- **codecs:** `Transcoder` writes Planar Configuration (0028,0006) 1 for an ultrasound image of
  `YBR_FULL` that it converts to RLE Lossless, with the samples in planes, as PS3.3 Table C.8-23
  (§C.8.5.6.1.16) asks; it wrote 0, which dciodvfy reports as an unrecognized enumerated value. That
  includes an image of `YBR_FULL_422` that is written as `YBR_FULL`, such as one decoded from JPEG
  Baseline. Other images keep their order, and the lossless JPEG transfer syntaxes still get 0 (#966).
- **codecs:** `Transcoder` notices a JPEG-LS image that was compressed with a loss, a scan with a
  NEAR above 0, in JPEG-LS Near-Lossless and in JPEG-LS Lossless. Where it decodes the frames and the
  image does not say so, it sets Lossy Image Compression (0028,2110) to 01, with the ratio and
  `ISO_14495_1` as the method, and reports `TranscodeIssue::LossNotStated`, as it does for JPEG
  Baseline. It left such an image as it was. A source in a transfer syntax whose decoder reports
  no loss is as before (#940).
- **codecs:** the JPEG 2000 decoder reports the irreversible wavelet transformation (9/7, with the
  irreversible color transformation) of any tile or component as a loss, `ISO_15444_1`, under JPEG
  2000 Image Compression and JPEG 2000 Image Compression (Lossless Only) alike, and `Transcoder`
  sets Lossy Image Compression (0028,2110) to 01 for such an image that does not say so, as it does
  for JPEG-LS, and reports `TranscodeIssue::LossNotStated`. It left such an image as it was. A
  reversible codestream is reported as none, also where it may have been cut short to a target size,
  which nothing in it tells (#949).
- **validate:** an attribute whose row in one module says that its Type overrides another module's is
  no longer held to the Type overridden. A Secondary Capture image, single-frame or multi-frame,
  without Modality (0008,0060) has no `V0101` for it, and one with an empty Modality no `V0102`
  (PS3.3 §C.8.6.1); a multi-frame one with a Number of Frames of 1 has no `V0101` for a missing
  Frame Increment Pointer (0028,0009), which is required with more than one frame only (§C.8.6.3).
  One frame with the pointer is now a `V0108`, as its condition does not hold; and so is Recommended
  Viewing Mode (0028,1090) without a Mask Subtraction Sequence (0028,6100) in a grayscale,
  pseudo-color or variable Modality LUT presentation state (§C.11.13) (#384).
- **deid:** with the Retain Safe Private Option, a private sequence that PS3.15 Table E.3.10-1
  lists and that was not read as items, as UN bytes or a value left unread, is removed, at any
  depth, with its Private Creator if nothing else of the block stays. It was kept as it was,
  whatever it held: a name in Harmonisation Sequence (2001,xx79) of `Philips Imaging DD 001` as
  UN bytes stayed in the copy. A listed sequence read as items is kept with its items
  de-identified, and a listed element of another VR in UN stays. Affected: 0.3.0 to 0.5.1, and
  only with Retain Safe Private (#870).

## [0.5.1] - 2026-12-26

De-identification beyond the standard's table, and the first built `dcmkit` commands. DICOM standard
edition: 2026e.

### Added
- **CLI:** each GitHub release from this one on has the `dcmkit` command built for Windows, macOS
  (Intel and Apple silicon) and Linux (x86-64 and ARM64), with checksums and an attestation of the
  workflow that built it
  ([Installing the command](docs/book/src/getting-started.md#installing-the-command), #218).
- **net:** `negotiation::Name::malformed` says why a name is no UID, as a `core::UidError`; it is
  `None` for a UID (#810).
- **deid:** a table of the library's own beside PS3.15 Table E.1-1: `additional_rules`,
  `additional_rule_for`, `additional_action_for` and `AdditionalRule` tell its rows, each an
  attribute and the row of Table E.1-1 it is treated as. `Profile::table_only` leaves it out, and
  `Profile::is_table_only` tells
  ([ADR 0011](docs/decisions/0011-attributes-beyond-table-e-1-1.md), #861).

### Changed
- **deid:** de-identification removes or replaces more. Attributes that PS3.15 Table E.1-1 does not
  list, and that can identify the patient or lead back to an original, are treated as their closest
  relative in the table: Patient's Birth Date in Alternative Calendar (0010,0033), SOP Instance UID
  of Concatenation Source (0020,0242), Retrieve URL (0008,1190), Segment Label (0062,0005) and over
  200 more. An attribute the dictionary does not know is removed, and De-identification Method
  (0012,0063) gets one more value, `dcmkit additional attributes, DICOM 2026e`.
  `Profile::table_only` gives the output of before:
  `Deidentifier::new(Profile::BASIC.table_only())`. A `Mapping` of your own is asked for these
  attributes too, and for one that may have several values, `clean` and `dummy` are asked for each
  value (#861).

## [0.5.0] - 2026-12-25

Storage services (MVP), and the first release on crates.io. DICOM standard edition: 2026e.

### Breaking
- **dcmkit:** the library is one crate, `dcmkit`
  ([ADR 0009](docs/decisions/0009-one-library-crate.md)), and the crates `dcmkit-core`,
  `dcmkit-dictionary`, `dcmkit-encoding`, `dcmkit-object`, `dcmkit-parser`, `dcmkit-iod`,
  `dcmkit-query`, `dcmkit-validate`, `dcmkit-deid`, `dcmkit-fileset`, `dcmkit-net` and
  `dcmkit-services` are gone. Who depended on `dcmkit` changes nothing: every `dcmkit::…` path and
  both its features stay, but for the items that #816 narrows (below). Who depended on one of the
  others from git depends on `dcmkit` instead and changes the paths, `dcmkit_<name>::…` to
  `dcmkit::<name>::…` (#815):

  | Before | Now |
  |--------|-----|
  | `dcmkit-object = { git = "…" }`, `dcmkit-parser = { git = "…" }` | `dcmkit = { git = "…" }` |
  | `use dcmkit_object::Dataset;` | `use dcmkit::object::Dataset;` |
  | `use dcmkit_parser::read_file;` | `use dcmkit::parser::read_file;` |
  | `dcmkit-net` (associations on by default), `dcmkit-services` | `dcmkit` with `features = ["tokio"]` |
  | `dcmkit-net` with `default-features = false` | `dcmkit` |
  | `dcmkit-object` with `features = ["jiff"]` | `dcmkit` with `features = ["jiff"]` |

  `tokio` is a feature to switch on, as it always was in `dcmkit`; in `dcmkit-net` it was on by
  default. No feature of `dcmkit` is.
- **encoding:** what was public only for the other library crates is private to the library
  ([ADR 0009](docs/decisions/0009-one-library-crate.md), #816). What to use instead:

  | No longer public | Use |
  |------------------|-----|
  | `ByteReader`, `decode_header`, `decode_element_header`, `decode_element`, `Header`, `RawElement`, `Length::from_raw` | `parser::TokenReader` for a stream of elements, `parser::read_file` for a file, `parser::read_file_with` and `ReadOptions::with_allow_raw` for a bare data set |
  | `encode_element`, `encode_element_header`, `encode_header` | `parser::encode_dataset` with a `Dataset` of the elements; `object::DataElement::bytes(tag, vr, value)` makes an element from its raw value, as `DataElement::from(RawElement)` did |
  | `inflate_measured`, `Inflated` | `inflate` for the bytes; where the deflate stream ends (`stream_len`) is no longer given |
  | `padding_for` | `core::Vr::padding` |
  | `swap_word_size`, `swap_words`, `TransferSyntax::value_swap_size` | `swap_value_bytes`, `TransferSyntax::value_byte_order`, or `parser::TokenReader::read_value_le` |
- **object:** what only the reader and the other library crates called is private to the library
  (#816). What to use instead:

  | No longer public | Use |
  |------------------|-----|
  | `Dataset::inheriting` | `Dataset::push_item`, which returns the item with the character set it inherits |
  | `Dataset::insert_as_read` | `Dataset::insert` |
  | `Dataset::set_item_offset` | nothing: the reader records the offset, `Dataset::item_offset` gives it |
  | `DicomFile::with_origin`, `DicomFile::with_warnings` | the fields `origin` and `warnings` |
  | `CodeExtensions::undeclared_escape` | no direct replacement: `validate::validate` reports such a value, but gives the offset of the escape sequence only in the text of its finding |
  | `DS_MAX_LEN`, `IS_MAX_LEN` | 16 and 12, the lengths of PS3.5 Table 6.2-1 |
- **parser:** the codes `ErrorCode::Decode` (P0199) and `ErrorCode::NonConformant` (P0399) are
  gone. They stood for an error without a code of its own, and every error has one, so nothing
  reported them. Their numbers stay retired (#816).
- **dictionary:** `cid::get`, `cid::by_keyword` and `cid::context_groups` are gone: the library has
  one context group, `cid::DEIDENTIFICATION_METHOD`. `NoPrivateDictionary`, which no function took,
  is gone too; where a private dictionary is optional, leave it out (#816).
- **services:** `storage::Instance::data_len` returns `Option<u64>`: `Some` with the length of
  the encoded data set for an instance made with `open`, `from_dataset` or `from_encoded`, and
  `None` for one made with the new `from_file`, whose data set is found only when it is sent.
  Callers of the other three take the length out of the `Some` (#543).
- **services:** `verification::VerificationScp` and `verification::serve` are gone: the
  Verification SCP is the service `verification::Verification` on the new frame of an SCP,
  `scp::Scp`, which registers it by default. `server.serve(Scp::new(identity), shutdown)` replaces
  `server.serve(VerificationScp::new(identity), shutdown)`; `.with_handler(h)` becomes
  `.with_service(Verification::new().with_handler(h))`; an application's own `Handler` delegates
  to the `Scp`'s `answer` and `serve` where it called `acceptor().answer` and
  `verification::serve`. `EchoHandler`, `Success`, `echo` and `EchoError` stay. The SCP now checks
  that the peer is the SCU of the Verification SOP Class on the context of a request (PS3.7 Annex
  D.3.3.4), and refuses it with 0122H otherwise. Its refusals of a C-ECHO with 0122H and 0212H
  no longer carry the Affected SOP Class UID (0000,0002), which is optional in a C-ECHO-RSP
  (U(=) in PS3.7 §9.1.5.1), as none of the frame's refusals do (#538).
- **net:** a server serves at most 8 associations at once from one peer IP address by default
  (`ServerOptions::max_associations_per_peer`): after an upgrade, a ninth association from one
  address is rejected, rejected-transient by the service-provider with the reason
  local-limit-exceeded (PS3.8 §9.3.4), where it was served before. Many hosts behind one NAT
  gateway or proxy share an address: raise the limit for them with
  `with_max_associations_per_peer`, or set 0 for none. `dcmkit listen` has the same default
  (#632).
- **net:** `dimse::CStoreRq` has a new public field, `allow_malformed_sop_instance` (below):
  code that built a `CStoreRq` with a struct literal uses `CStoreRq::new`, which sets it to
  `false`, to send as before (#652).
- **net:** decoding a DIMSE command takes the NUL that pads an odd-length UID (PS3.5 §9.1) off a
  malformed one that is UI text without it (`negotiation::Name::is_ui_text`), as off a UID: a
  C-STORE-RQ's Affected SOP Instance UID `1.2..34` sent padded as `1.2..34\0` decodes as
  `Name::Invalid("1.2..34")`, where it kept the NUL before. What is no UI text without it is still
  kept with it, as received (#652).
- **services:** `storage::Instance::sop_instance` returns `&dcmkit::net::negotiation::Name` in
  place of `Uid`: `Instance::open` keeps a Media Storage SOP Instance UID (0002,0003) that is
  malformed (PS3.5 §9.1) but still UI text, digits and periods, 64 at most, as it is stored, and
  sends it so, where it refused it with `InstanceError::InvalidUid` before. `.uid()` gives the
  `Uid` of a well-formed one; `Display` and `as_bytes` work for both (#652).
- **dcmkit:** public types that may gain a field or a variant are `#[non_exhaustive]`, so that a
  later release can add one without a break (#824). Code outside the library no longer builds such
  a struct with a literal, nor takes one apart without `..`, and a `match` on such an enum needs a
  `_` arm. Fields are still read and set as before.

  | Now `#[non_exhaustive]` | Make one with |
  |-------------------------|---------------|
  | `net::dimse::{CEchoRq, CStoreRq, CFindRq, CGetRq, CMoveRq, CCancelRq}` | `new`, then set the other fields |
  | `net::dimse::{CEchoRsp, CStoreRsp, CFindRsp, CGetRsp, CMoveRsp}` | `answering`, then set the other fields |
  | `dictionary::PrivateEntry` | the new `new`, `with_keyword`, `with_name`, `with_vm` |
  | `object::{DeferredValue, DeferredPixelData}` | the new `new` |
  | `object::DicomFile`, `object::EncapsulatedPixelData` | `new` |
  | `object::PathStep` | `element`, `item` |
  | `dictionary::{Entry, UidEntry}`, `encoding::ElementHeader`, `net::negotiation::UnproposedTransferSyntax`, `net::state::UnexpectedEvent` | nothing: only the library makes them |
  | the enums `object::Value`, `iod::query::{Level, KeyType}`, `iod::Placement`, `dictionary::VmMax`, `core::{ValueLength, CharacterRepertoire}`, `encoding::{SequenceLength, ReadLengths}` | their variants, as before |

  | Before | Now |
  |--------|-----|
  | `CFindRsp { message_id_being_responded_to: id, sop_class, status, detail, has_identifier }` | `let mut response = CFindRsp::answering(&request, status); response.detail = detail;` |
  | `PrivateEntry { keyword: "", name: "Dose", vrs: &[Vr::Ds], vm: Some(Vm::fixed(1)) }` | `PrivateEntry::new(&[Vr::Ds]).with_name("Dose").with_vm(Vm::fixed(1))` |
  | `DeferredValue { range, byte_order }` | `DeferredValue::new(range, byte_order)` |
  | `DeferredPixelData { offset_table, fragments }` | `DeferredPixelData::new(offset_table, fragments)` |
  | `match level { Level::Patient => …, Level::Study => …, Level::Series => …, Level::Image => … }` | the same with a `_` arm, which refuses what it does not know |

  The other public enums and structs with public fields stay exhaustive, as the standard or their
  meaning closes them.
- **iod:** `query::Level::ALL` and `query::Model::ALL` are slices, `&'static [Level]` and
  `&'static [Model]`, as the `ALL` of the other enums is, and no longer arrays whose length is part
  of their type: `for &level in Level::ALL` replaces `for level in Level::ALL` (#824).

### Added
- **crates.io:** the first release there: the library is `dcmkit` (`cargo add dcmkit`), and the
  `dcmkit` command is `dcmkit-cli` (`cargo install --locked dcmkit-cli`) (#817).
- **cli:** `dcmkit --version` (`-V`) prints the version (#817).
- **dictionary, object:** `PrivateEntry::new`, `with_keyword`, `with_name` and `with_vm` describe a
  private data element for a `PrivateDictionary`, and `DeferredValue::new` and
  `DeferredPixelData::new` make a value left unread again from what an application kept of it
  (#824).
- **net:** `dimse::CStoreRq::allow_malformed_sop_instance` lets a C-STORE-RQ carry an Affected
  SOP Instance UID (0000,1000) that is a `Name::Invalid` but still UI text
  (`negotiation::Name::is_ui_text`: 1 to 64 digits and periods, PS3.5 Table 6.2-1), sent as it
  is and padded with a NUL to an even length. Without it, and for every other field and command,
  the encoder still refuses a malformed UID with `CommandEncodeError::InvalidName` (#652).
- **services:** the Storage SCU sends a file whose Media Storage SOP Instance UID is malformed
  but UI text, such as one with an empty component, with that UID as it is stored, and reports
  it: `storage::Instance::malformed_sop_instance` and `storage::Outcome::malformed_sop_instance`
  say why it is malformed. `Instance::from_file` and `Instance::from_encoded` take the SOP
  Instance as `impl Into<Name>`, a `Uid` as before or a `Name`, and keep a malformed one that is
  UI text the same way, without its padding; `from_dataset` stays strict. A C-GET or C-MOVE SCP
  sends such an instance too. Any other malformed UID, and a malformed SOP Class UID, is still
  `InstanceError::InvalidUid`: from `from_encoded`, and for `from_file` from `Instance::data`
  when it is to be sent (#652).
- **cli:** `dcmkit store` sends such a file, and says so after its status:
  `; with malformed SOP Instance UID <uid> as stored: <why>` in text, the member
  `malformed_sop_instance` in JSON (#652).
- **services:** the Storage SCP's default naming, `storage::SopInstanceUid`, stores an instance
  whose Affected SOP Instance UID is malformed (PS3.5 §9.1) but still UI text, 1 to 64 digits and
  periods, under its bytes as received and `.dcm`, where it refused it with Invalid SOP Instance,
  0117H, before: `1.2..3` is `1.2..3.dcm`, `..` is `...dcm`, never a name `.`, `..` or one that
  ends with a period. Any other malformed UID is still refused with 0117H. The new
  `NamingInput::sop_instance_text` gives such a UID as text, or the 0117H response, for a policy
  that names files the same way; `NamingInput::sop_instance_uid` stays strict. The new field
  `Stored::malformed_sop_instance` says why the UID of an instance stored is malformed (#807).
- **cli:** `dcmkit listen` and `dcmkit get` store such an instance in every `--naming` layout,
  and say so before its file: `, with malformed SOP Instance UID (<why>)` in text, the member
  `malformed_sop_instance` of the `stored` event in JSON. A malformed SOP Instance UID that is UI
  text is printed as it is, in text and in `sop_instance`, no longer escaped in quotes (#807).
- **cli:** `dcmkit listen` and `dcmkit get` take `--naming study`
  (`<Study Instance UID>/<SOP Instance UID>.dcm`) and `--naming patient`
  (`<Patient's Name>/<SOP Instance UID>.dcm`, the name escaped as a whole, Unicode letters and
  digits kept), as storescp's `--sort-on-study-uid` and `--sort-on-patientname`. They read the
  start of the data set, at most 1 MiB; an instance without the attribute, or with one that is no
  safe name, or where the read ran past the limit, goes to `unsorted/` (#788).
- **services:** the Storage SCP's `storage::Directory` names files by attributes of the data
  set, as storescp's layouts sorted by study or patient do. `Directory::with_attributes` asks for
  top-level tags, such as the Study Instance UID (0020,000D): the start of each data set is read,
  up to the first top-level element past the last tag asked for, sequences before it skipped, and
  given to the `Naming` policy as the new field `NamingInput::attributes`, a
  `storage::Attributes` (`get`, `text` decoded by the Specific Character Set, `uid`,
  `character_set`, `cut_short`). At most `Directory::DEFAULT_ATTRIBUTE_LIMIT`, 1 MiB, is read,
  and of a deflated data set as much inflated; `with_attribute_limit` changes it. The bytes read
  are written to the file as they arrived. A read past the limit, or of a start that does not
  parse, stores all the same: `Attributes::cut_short` says so, as a `storage::CutShort`, and the
  policy chooses a folder or a refusal. With no attributes asked for, the default, nothing is
  read before naming, as before (#760).
- **services:** `storage::Received::file_header` gives the File Preamble, `DICM` and File Meta
  Information that `Directory` writes before a data set (PS3.10 §7.1), so that a
  `StoreHandler` of the application's own writes Part-10 files as `Directory` does (#760).
- **services:** C-GET of the Query/Retrieve Service Class, for the Patient Root and Study Root
  models, the instances coming back on the same association (PS3.4 §C.4.3). As SCU,
  `query_retrieve::get` and `get_with` (with `GetOptions`) send a query and give a `GetRun`, whose
  `next` gives each C-STORE that comes to a `storage::StoreHandler`, the Storage SCP's trait,
  `Directory` included, answers it, and yields the progress of each Pending response; `cancel`,
  `response`, `failed_instances` and `refused_storage_sop_classes`, the Storage SOP Classes whose
  SCP role the peer did not agree. `GetContexts` makes the presentation contexts and SCP/SCU Role
  Selections of the association request: the two GET SOP Classes and a documented list of 63
  common Storage SOP Classes (`GetContexts::DEFAULT_STORAGE_SOP_CLASSES`), each in one context
  with Explicit and Implicit VR Little Endian: 65 of the 128 contexts of an association. The
  caller replaces the list or adds contexts, one in Implicit VR Little Endian alone for an SCP
  that sends instances only as stored, or a compressed transfer syntax, for example.
  The SCU receives each instance as the SCP sends it, on a context accepted in that transfer
  syntax. As SCP, the service `query_retrieve::Get` sends the instances a `RetrieveHandler`
  names, as they are stored where a context in their transfer syntax is accepted (see the entry
  on its conversion between Explicit and Implicit VR Little Endian), with sub-operation counts,
  the Failed SOP Instance UID List, and C-CANCEL as for C-MOVE; an instance without a
  presentation context fails without a C-STORE, and if the association has no context to store
  on at all, every sub-operation failing is A702H. Also `query_retrieve::get_sop_class`,
  and the variant `RetrieveCommand::Get` (#544).
- **services:** the C-GET SCP, `query_retrieve::Get`, converts an instance stored in Explicit VR
  Little Endian or Implicit VR Little Endian into the other where the peer accepted no context
  for its SOP Class in its own but one in the other, as a peer proposing one context per SOP
  Class with both has Explicit VR Little Endian accepted (PS3.4 §C.5.3): the data set is read
  whole, decoded, and encoded again for that context, every element kept. A context in the
  stored transfer syntax still wins, and the instance then goes byte for byte. The new
  `query_retrieve::Conversion`, `UncompressedLittleEndian` by default, set with
  `Get::with_conversion` and read with `Get::conversion`: `Conversion::AsStored` sends each
  instance as stored, or not at all. `storage::Outcome` has the new field
  `transfer_syntax`, the transfer syntax the data set was sent in (`None` where no C-STORE was
  sent), for the Storage SCU's runs and the sub-operations of the C-MOVE and C-GET SCPs; a
  conversion that fails is the new `storage::StoreError::Convert`, with a
  `storage::ConvertError`, and no C-STORE is attempted (#730).
- **parser:** `transcode_dataset` converts a bare data set, one without File Meta Information
  such as the data set of a DIMSE message, between the uncompressed transfer syntaxes, as
  `transcode` converts the data set of a file: VRs from the dictionary for an Implicit VR
  source, Group Lengths recomputed, the same refusals, and `WriteOptions` deciding the encoding,
  the elements a stored data set shall not hold and the deflate level (#730).
- **services:** `scp::Service::invoked_sop_classes`, a provided method that is empty by default:
  the SOP Classes a service invokes on the requestor as sub-operations. The `Scp` accepts their
  presentation contexts where the requestor proposes the SCP role, in every transfer syntax of
  the registry, and allows that role, merged with what a service registered for the same SOP
  Class allows, which keeps its own transfer syntaxes; `Scp::invoked_sop_classes` lists them
  (#544).
- **services:** `storage::Received::peer_ae_title` and `own_ae_title`, and the fields of the same
  names of `NamingInput`: the AE titles of the peer, the Storage SCU, and of this side, whichever
  side requested the association. On the SCU of a C-GET the peer is the called AE;
  `calling_ae_title` and `called_ae_title` stay the association's titles as they are. `Directory`
  writes the peer's title as Source and Sending Application Entity Title and its own as
  Receiving Application Entity Title, the same as before on a Storage SCP (#544).
- **net:** `PduLimits::max_associate_items` and `AssociationOptions::max_associate_items`
  (default 4096): the most items and sub-items an A-ASSOCIATE-RQ or A-ASSOCIATE-AC PDU may have,
  counting its items, the sub-items of its presentation contexts and of its User Information, and
  in a request the related general SOP Classes of each SOP Class Common Extended Negotiation. A
  PDU with more is refused with the new `PduError::TooManyItems` before anything of it is copied,
  and aborts the association as a PDU longer than `max_associate_len` does (#632).
- **net:** `ServerOptions::max_associations_per_peer` (default 8, 0 for none): how many
  associations one peer IP address may hold at once. A connection beyond it is rejected as one
  beyond `max_associations` is, rejected-transient by the service-provider with the reason
  local-limit-exceeded (PS3.8 §9.3.4), and told with the new `RejectReason::PeerLimitExceeded`
  (#632).
- **net:** `ServerOptions::max_association_duration` (default none): how long an association may
  last from its establishment. Then the server stops the handler, aborts the association with an
  A-ABORT as the service-user, as at the shutdown deadline, and tells the new
  `EndReason::DurationExceeded` (#632).
- **cli:** `dcmkit listen --max-associations-per-peer N` (8 by default, `0` for no limit) and
  `--max-association-duration SECONDS` (no limit by default); the `rejected` event has the new
  reason `peer_limit_exceeded`, and the `ended` event `duration_exceeded` (#632).
- **net:** `Server::serve_with_abort`: `serve` with a second future that brings the shutdown
  deadline forward. When it completes during the shutdown, every association still open is
  aborted with an A-ABORT at once and ends with `EndReason::ShutDown`, as at the deadline (#608).
- **cli:** `dcmkit listen --shutdown-deadline SECONDS` sets how long the associations still open
  get to end after Ctrl-C or SIGTERM (10 by default; `0` aborts them at once), and a second
  signal during the wait aborts them at once, logs `shutting down at once (<signal>)` (the
  `shutdown_at_once` event in JSON), and exits with status 1: the status is 1 whenever a second
  signal was received during the shutdown (#608).
- **net:** `Association::abort_in_place`: aborts an association as the service-user (PS3.8
  §7.3) without giving it up, so that a server's `Handler::serve`, which is given
  `&mut Association`, can abort the association it serves. The server then makes no release, and
  tells the new `EndReason::Aborted` (#591).
- **net:** `dimse::DimseService` and `Status::name(service)`, `StatusClass::name()`: the names of
  the statuses of C-ECHO, C-STORE, C-FIND, C-MOVE and C-GET (PS3.7 Annex C, PS3.4 Table B.2-1,
  Table C.4-1 to Table C.4-3), falling back to the name of the class.
- **query:** a new module, `dcmkit::query`, for queries of the Query/Retrieve
  Service Class without the network (#539). `Query::from_identifier` reads the Identifier of a
  C-FIND request of the Patient Root or Study Root model (`Model`) as its level (`Level`) and
  typed keys (`Key`), each with the matching it asks for (`Matching`): Universal, Single Value,
  List of UID, Wild Card, Range or Sequence Matching (PS3.4 §C.2.2.2). It refuses, with a
  `QueryError`, an Identifier that breaks the hierarchical rules of the baseline behavior (PS3.4
  §C.4.1.2.1) or asks for a kind of matching its VR does not allow. `Query::new` and `with_key`
  build a query and `to_identifier` writes it, which reads back as the same query.
  `Query::matches` decides whether a data set matches, person names regardless of case unless
  `MatchOptions` says otherwise, dates and times by meaning; `Query::response` builds the
  response Identifier of a match. Specific Character Set (0008,0005) decodes the keys and is
  never matched; Timezone Offset From UTC (0008,0201) and Query/Retrieve View (0008,0053) are
  carried by the query (`timezone_offset`, `view`) and never matched either. The Unique Key of
  the query level may ask for any matching its VR allows, a wild card included, beyond the three
  kinds PS3.4 §C.4.1.2.1 lists.
- **iod:** the levels of the Query/Retrieve Information Models and the Unique, Required and
  Optional Keys of each (`query::Model`, `query::Level`, `query::KeyAttribute`), generated from
  PS3.4 Tables C.6-1 to C.6-5 (#539).
- **tools:** `dcmkit probe <host> <port>` tells what a DICOM application entity accepts (#549). It
  proposes the presentation contexts `--context AS[:TS,...]`, `--storage` and `--contexts-file`
  give, by UID or registry keyword (`--each-transfer-syntax` one per transfer syntax), the
  Verification SOP Class first for a C-ECHO unless `--no-echo`, and the negotiation items
  `--max-pdu`, `--role`, `--async`, `--extended`, `--common-extended` and a user identity
  (`--user` with `--passcode-file`, `--jwt-file`, `--saml-file`, `--kerberos-file`, secrets from
  files only and never printed, `--positive-response`). More than 128 contexts go to several
  associations, one report. It reports each context accepted with its transfer syntax or rejected
  with its reason, the peer's implementation, maximum PDU length and answers to the negotiation
  items, a rejected association with its reason, and the C-ECHO status, as text or one JSON
  object (`--format json`). The exit status is the probe's outcome, not the peer's answers: 0
  when every association was answered, 4 aborted, 5 no connection, 6 a timeout.
- **tools:** `dcmkit store <host> <port> <path>...` sends files and directories by C-STORE
  (#545), each data set as it is stored, in its own transfer syntax; one the peer does not accept
  is not sent. Directories are walked in the order of the names, without following links to
  directories; a file in one without the DICM prefix, or a DICOMDIR, is skipped. `--priority`,
  `--stop-on-failure`, and the AE title and timeout options of `echo`. It prints a line per file
  and the counts, or JSON Lines (`--format json`): an `instance` event per file, then a
  `summary`. The exit status is 0 when every instance was stored, 1 when one was not, and 3 to 6
  as for `echo` when an association was rejected, aborted, could not be opened, or timed out.
- **tools:** `dcmkit listen --output-dir DIR` is a Storage SCP beside the Verification SCP
  (#545): it accepts every Storage SOP Class of the registry in every transfer syntax of the
  registry and writes each instance into `DIR` as `<SOP Instance UID>.dcm`, the data set byte for
  byte, with the library's default handler. `--sop-classes AS,...` and `--transfer-syntaxes
  TS,...` (UIDs or registry keywords) narrow what it accepts, `--on-collision
  replace|keep|unique` says what becomes of a file that exists already; these need
  `--output-dir`, without which `listen` is the Verification SCP alone, as before. Each C-STORE
  is logged, `[n] C-STORE <SOP Instance UID>: <status>`, or a `stored` event in JSON.
- **tools:** the line `dcmkit listen` logs for a stored instance names its file: it goes on with
  `, stored in <file>`, or with `, kept the existing <file>` where `--on-collision keep` kept the
  file that was there; the JSON `stored` event has the new fields `path` and `kept` (#763). An
  instance that was not stored is logged without them.
- **tools:** `dcmkit get` logs the file of each instance it stored as `dcmkit listen` does: its
  line goes on with `, stored in <file>` or `, kept the existing <file>`, and its JSON `stored`
  event has the new fields `path` and `kept` (#769).
- **tools:** `dcmkit listen --output-dir DIR --naming LAYOUT` chooses where under `DIR` a received
  instance goes (#666): `flat` (the default, as before), `sop-class`, `calling-ae`, `called-ae`
  or `calling-ae-sop-class`. An AE title is escaped to a safe directory name (`%XX` for every
  character but letters, digits, `_` and `-`). `--naming` needs `--output-dir`. The JSON `listening` event has a new `naming` field with
  `--output-dir`.
- **tools:** `dcmkit find`, `dcmkit move` and `dcmkit get <host> <port>` query and retrieve as a
  Query/Retrieve SCU of the Study Root (the default) or Patient Root model (#548). `--model
  study|patient`, `--level` (`STUDY` by default) and `-k KEY[=VALUE]`, repeatable, select what:
  `KEY` a keyword or a tag, `VALUE` the value matched, its kind of matching read from it (none
  for Universal, `*` and `?` for Wild Card, `-` for a range, `\` between UIDs for a list). A query
  that breaks the hierarchical rules of PS3.4 §C.4.1.2.1 is a usage error; `find` adds the Unique
  Key of the level. `move` and `get` take the Unique Keys of the level and of the levels above it
  alone, each with one value, or that of the level with a list of UIDs (PS3.4 §C.4.2.2.1,
  §C.4.3.2.1): any other key, or a value that names no entity, is a usage error. `find` prints
  each match's Identifier, `move --destination T` the progress and the final numbers of
  sub-operations, and `get` writes each instance into `--output-dir` (the current directory by
  default) as `listen --output-dir` does, with its `--on-collision` and `--naming`,
  `--sop-classes` and `--transfer-syntaxes` choosing the presentation contexts proposed. The
  association options are those of `store`, but `move` has no `--dimse-timeout` limit unless
  given, as its Pending responses are optional; `--format json` prints JSON Lines, each match as
  the DICOM JSON Model. Ctrl-C sends a C-CANCEL (`get`: once the instance in hand, if any, is
  written), a second aborts the association, a third stops waiting for the abort. The exit status
  is 0 on success (for `find`, with or without matches; for `move` and `get`, without a failed
  sub-operation; a peer that finished before it took a C-CANCEL succeeds too), 1 on another final
  status, a failed sub-operation, or a cancel, and 3 to 6 as for `store`.
- **net:** `ProposedContext::batched` splits presentation contexts into associations of at most
  128, each numbered 1, 3, 5 and so on, in the order given (PS3.8 §9.3.2.2) (#549).
- **net:** `ProposedContext::MAX_CONTEXTS`, the 128 presentation contexts an association has at
  most (PS3.8 §9.3.2.2) (#659).
- **parser:** `read_file_header_from` reads a file's File Preamble and File Meta Information,
  and where its data set starts, without reading the data set: the new `FileHeader`. The File
  Meta Information is found as `read_file_from` finds it, a damaged one and a bare data set's
  leading group 0002 included, and a transfer syntax the library cannot decode is no error
  (#540).
- **services:** `storage`, the Storage Service Class as SCU (#540). An `Instance` is sent as it
  is encoded, byte for byte, never decoded or converted: `Instance::open` takes a file, with the
  UIDs of its File Meta Information and its data set streamed from disk as it is sent, even one
  that is not conformant or in a private transfer syntax; `Instance::from_dataset` encodes a data
  set built in memory; `Instance::from_encoded` takes one already encoded. `store` sends one by
  C-STORE on an association and returns the response, whatever its status, or
  `StoreError::NotAccepted` without sending anything where no presentation context was accepted
  for its SOP Class in its transfer syntax. `propose` gives the contexts for a list of instances,
  one per SOP Class and transfer syntax, split into associations of at most 128. `StoreScu::run`
  sends a list of instances over as many associations as that takes, and gives an `Outcome` for
  each: its response, or why it was not sent; a failure ends the run only with
  `with_stop_on_failure`.
- **services:** the Storage Service Class as SCP (#541). `storage::Storage` is the service of an
  `Scp` that receives C-STOREs, by default for every Storage SOP Class of the registry, retired
  ones included, in every transfer syntax of the registry (Explicit, then Implicit VR Little
  Endian first); `with_sop_classes`, `with_sop_class`, `without_sop_class` and
  `with_transfer_syntaxes` narrow or extend that. It gives each instance to a `StoreHandler`, an
  `async fn store` that sees the association's facts and the data set as it arrives, a stream
  never decoded nor encoded again (`Received`), and answers with a `StoreResponse`: a status of
  PS3.4 Table B.2-1 (constants such as `OUT_OF_RESOURCES`) with an optional Offending Element and
  Error Comment. The default handler, `Directory`, writes each instance into a directory as a
  Part-10 file: File Meta Information with the request's UIDs, the context's transfer syntax, the
  SCP's implementation and the AE titles, then the data set byte for byte. It writes to a
  temporary `.part` file, flushes it to disk before answering Success, and moves it to its name,
  so a transfer cut off leaves no file that looks complete; `Collision` says whether a file that
  exists is replaced (the default), kept, or the new one numbered. Its `Naming` policy,
  `<SOP Instance UID>.dcm` by default, refuses a malformed UID with 0117H; every name is a
  `SafePath`, whose components cannot leave the directory or name a Windows device, whatever the
  peer sends.
- **services:** `query_retrieve`, C-FIND of the Query/Retrieve Service Class for the Patient
  Root and Study Root models, as SCU and SCP (#542). As SCU, `find` (or `find_with` and
  `FindOptions`: priority, a bound on a match's Identifier) sends a `dcmkit::query::Query` on the
  context of its model's FIND SOP Class (`find_sop_class`), or `FindError::NotAccepted` without
  sending anything, and gives a `FindRun`: `next()` yields each Pending response as a `Match`, its
  Identifier decoded and whether every Optional Key was supported (FF00H or FF01H), then `None`,
  with the final response in `response()`; `cancel()` sends a C-CANCEL-FIND-RQ, after which the
  matches still in flight are yielded, then the final Cancel. A match whose Identifier does not
  decode or is too long is an error of its own, and the run goes on. As SCP, `Find` is the service
  of an `Scp` for both FIND SOP Classes (Explicit, then Implicit VR Little Endian by default;
  `with_transfer_syntaxes` leaves out those the library cannot read) that
  gives each query to a `FindHandler`, an `async fn find` that sends each match through `Matches`
  (`send`, FF00H; `send_optional_keys_unsupported`, FF01H), which waits until the response is out,
  so a slow peer holds the handler back, and returns Success or a `FindFailure` (A700H, A900H, or a
  code of Cxxx, with Error Comment and Offending Element; no Offending Element is sent with
  A700H, as PS3.4 Table C.4-1 relates none to it). A C-CANCEL-FIND, or the server's
  shutdown, drops the handler's future and answers Cancel, FE00H. An Identifier that does not
  decode, or is longer than `with_max_identifier_len` (1 MiB by default), is answered with
  C000H, and one that is no query of the model with A900H, the offending element named; the
  association goes on. The default handler, `Records`, matches data sets held in memory, one
  response per entity of the query's level. Only the baseline behavior is performed: no extended
  negotiation (PS3.4 §C.5.1.1).
- **services:** C-MOVE of the Query/Retrieve Service Class for the Patient Root and Study Root
  models, as SCU and SCP (#543). As SCU, `query_retrieve::move_to` (or `move_to_with` and
  `MoveOptions`: priority, a bound on the final response's Identifier) sends a `Query` and a Move
  Destination on the context of its model's MOVE SOP Class (`move_sop_class`),
  or `MoveError::NotAccepted` without sending anything, and gives a `MoveRun`: `next()`
  yields the numbers of sub-operations of each Pending response (`SubOperations`), then `None`, with
  the final response in `response()` and the Failed SOP Instance UID List (0008,0058) in
  `failed_instances()`; `cancel()` sends a C-CANCEL-MOVE-RQ. As SCP, `Move::new(handler,
  destinations)` is the service of an `Scp` for both MOVE SOP Classes (Explicit, then Implicit VR
  Little Endian by default). Its `Destinations` resolve the Move Destination to a `Destination`, an
  address and the AE title to call (`AeRegistry`, a map, by default; an unknown one is refused with
  A801H); its `RetrieveHandler`, given a `RetrieveRequest` (the query, the AE titles, the request as
  a `RetrieveCommand`), names the instances, or fails with a `RetrieveFailure` (A701H, A900H, or a
  code of Cxxx), and hears of each sub-operation in `sub_operation`. `Records` is the default
  handler: the matching records that are instances, sent once each in Explicit VR Little Endian. The
  instances go to the destination through a `StoreScu`, as they are stored, calling it with the
  C-MOVE's Called AE Title, with the C-MOVE's Priority, Move Originator AE Title and Message ID, and
  a Pending response after each. The final status is Success, Warning (B000H), or, when all failed,
  A702H if the destination could not be reached and C000H otherwise, with the Completed, Failed and
  Warning counts and, if any failed, the Failed SOP Instance UID List (as UN where it is longer than
  a UI can be in an Explicit VR transfer syntax, PS3.5 §6.2.2); a C-CANCEL-MOVE or the server's
  shutdown lets the C-STORE in flight end and answers Cancel with the counts and those not initiated
  as Remaining. Only the Unique Keys of the Identifier's level and the levels above are read: any
  other key, of any level, is ignored rather than refused, before the rest is read and refused as
  C-FIND's Identifiers are (`with_max_identifier_len`, 1 MiB by default). The Unique Key of the
  Identifier's level must ask for one value or a list of UIDs (PS3.4 §C.4.2.2.1): a universal,
  wild-card or range value there names no entity, and is refused with A900H naming the key, before
  the destination is resolved; C-FIND still accepts a wild card there. The refusals (C000H, A900H,
  A801H, the handler's failure) carry no Identifier, as no sub-operation failed (PS3.4
  §C.4.2.1.4.2). `with_association_options` and `with_identity` set up the Storage associations. The
  C-MOVE's SCU sends nothing while the sub-operations run, so the idle timeout of the SCP's
  associations (`ServerOptions::with_association` with `AssociationOptions::with_idle_timeout`, 60
  seconds by default) must exceed the longest single C-STORE and the handler's run, or the
  association is aborted. New statuses: `OUT_OF_RESOURCES_UNABLE_TO_CALCULATE` (A701H),
  `OUT_OF_RESOURCES_SUB_OPERATIONS` (A702H), `MOVE_DESTINATION_UNKNOWN` (A801H),
  `SUB_OPERATIONS_WARNING` (B000H). Only the baseline behavior is performed (PS3.4 §C.4.2.3.1).
- **services:** `storage::Instance::from_file(path, sop_class, sop_instance, transfer_syntax)`, an
  instance whose file is not read until it is sent, when its header is read to find the data set
  (an error then, such as a missing file or another transfer syntax in its File Meta Information,
  is `StoreError::Open` and the association goes on); unlike `open`, it also sends a bare data
  set without File Meta Information, or one whose group 0002 has no Transfer Syntax UID, in the
  caller's transfer syntax; `StoreScu::with_move_originator`, which has
  each C-STORE carry Move Originator Application Entity Title (0000,1030) and Message ID
  (0000,1031); and `StoreRun::stop`, which ends a run after the C-STORE in flight, releasing the
  association, the instances not sent being `NotSent::Stopped` (#543).
- **parser:** `dicomdir::DirectoryBuilder` writes a DICOMDIR from a tree of directory records.
  `add_root` and `add_child` add a record of a `RecordType` with its keys, and refuse a type that
  PS3.3 Table F.4-1 does not allow there. `set_file_id` gives a record the File ID of the file it
  references; `assign_file_id` chooses one that mirrors the tree, such as
  `P0000001\S0000001\E0000001\I0000001`. `write` writes the file in Explicit VR Little Endian,
  with the four record offsets, Record In-use Flag, File-set Consistency Flag and File-set ID
  filled in, and the File-set UID as the SOP Instance UID. The new `FileId` holds a valid File ID
  (PS3.10 §8.2, §8.5, §8.6), or gives a `FileIdError` saying why not. The builder refuses a File ID
  that is already used, or that clashes with the folder of another, with `DirectoryError` (#546).
- **object:** `dicomdir::RecordType` lists the Directory Record Types of PS3.3 Table F.4-1 and
  which types each one may hold, generated from the standard. `Record::known_record_type` reads a
  record's type as one of them (#546).
- **services:** `scp`, the frame every service class plugs into (#538). `Scp` is a server
  `Handler`: it answers association requests, and dispatches each request to the `Service`
  registered for the SOP Class of its presentation context; `Scp::new(identity)` alone is a
  Verification SCP. Its hooks are traits with defaults: `ContextSelector` (`OursFirst`: the first
  of our transfer syntaxes a context proposes) chooses the presentation contexts;
  `AcceptancePolicy` (`AcceptAll`), an `async fn`, sees the acceptance and may change it or reject
  the association, with the common rejections in `Rejection`, `Rejection::user_identity()` the
  rejected-permanent by the ACSE service-provider of PS3.7 Annex D.3.3.7.3; and `Service`, with its
  `SopClass`es (transfer syntaxes, roles the requestor may have), the operations it performs, and
  an `async fn perform` on an `Operation`. The operation gives the request and its data set as it
  arrives (`data()`), sends responses that wait for the peer (`respond`), invokes sub-operations on
  the same association (`request`, for C-GET), and hears of a C-CANCEL (`cancelled()`, cancel-safe)
  and of the server's shutdown. The frame refuses, and the association goes on: a request for a
  SOP Class no service serves, or on a context where the peer may not be SCU, or for another SOP
  Class than its context's with 0122H; a request the service does not perform, or of DIMSE-N, with
  0211H; a faulty request, one performed without a final response, or another request that comes
  while an operation waits in `cancelled()` or `request()` with 0110H (one that comes while the
  operation does anything else is taken in turn once it has ended). A selector that accepts a
  transfer syntax the context did not propose gets the association rejected-transient. Once the
  shutdown is requested, no new request is taken; a running operation may end.
- **net:** `Association::data` takes up the data set of the message received last where its
  reader stopped, so that a response can be sent before the request's data set is read to its end
  (#538).
- **fileset:** the new module `dcmkit::fileset` fills the
  directory records of a DICOMDIR from instances (PS3.3 Annex F). `FileSetBuilder::add_file` and
  `add_path` (which reads only a file's header) file each instance under a PATIENT, STUDY and
  SERIES record by its Patient ID, Study Instance UID and Series Instance UID, and give it a record
  of the type its SOP Class calls for, with the keys of PS3.3 §F.5 taken from it and the
  Referenced File ID, SOP Class, SOP Instance and Transfer Syntax UIDs in File that reference the
  file. An instance that lacks a Type 1 key, whose SOP Class has no record type, or that
  contradicts one added before is refused with an `InstanceError`, adding nothing. `finish` gives
  the `DirectoryBuilder` that writes the DICOMDIR. `record_type_for_sop_class` and
  `record_type_for_iod` give the record type of a SOP Class or IOD (#547).
- **services:** `storage::Directory::write` writes an instance as the default Storage SCP handler
  does and gives where and how, as `storage::Stored`: the file's `path`, the numbered one under
  `Collision::Unique`, and its `placement`, a `storage::Placement`: `Written`, `Kept`, the file
  already there under `Collision::Keep`, or `Numbered(n)`, the file `name-n.ext` under
  `Collision::Unique` (#766). A handler of the application that wraps `Directory` and acts on the
  stored file is a few lines, and no longer asks the naming policy again.
  `NamingInput::sop_instance_uid` gives the SOP Instance UID or the response Invalid SOP Instance,
  0117H, a `SafePathError` converts into the response Processing failure, 0110H, so a naming
  policy refuses with `?`, and
  `StoreResponse::is_stored` tells whether a response's status is Success or a Warning (PS3.4
  Table B.2-1) (#759). `Box<dyn Naming>` and `Arc<dyn Naming>` are naming policies, so that a
  handler can hold a `Directory<Box<dyn Naming>>` made from a closure (#766).
- **services:** the example `query_retrieve_scp`, a Query/Retrieve SCP that serves the DICOM
  files of a directory by C-FIND, C-MOVE and C-GET on the query model's in-memory matcher, with
  its Move Destinations (`--destination AE=HOST:PORT`) and the sending as stored of C-GET
  (`--as-stored`): `cargo run -p dcmkit --features tokio --example query_retrieve_scp -- <dir>`
  (#550).
- **net:** `Association::receive_while_busy`: `receive` for a side that performs an operation
  and only listens for what the peer may send meanwhile, such as a C-CANCEL, whose wait for the
  peer to send does not count against the idle timeout (`AssociationOptions::idle_timeout`). What
  it has to write, the ARTIM timer and the release stay bounded as with `receive`, and the
  exemption ends with the call (#723).
- **services:** `scp::Operation::abort`: a service on the frame of an SCP aborts its association,
  as the service-user (PS3.8 §7.3), at once. The refusals the operation held for requests that
  came while it ran are dropped unsent, and an operation without its final response gets none;
  the operation has ended, the `Scp` serves the association no longer, and the server makes no
  release and tells `EndReason::Aborted` (#676).
- **cli:** `dcmkit listen` logs an association its SCP aborted as `aborted by the handler`, with
  the reason `aborted` in its JSON `ended` event (#676).

### Changed
- **parser, net:** `IMPLEMENTATION_VERSION_NAME` names the library, not the standard:
  `DCMKIT_<major>.<minor>.<patch>` instead of `DICOM_<version>`, which so far was always
  `DICOM_0.0.0`. Files written and associations carry it unless the application declares its own
  identity. `IMPLEMENTATION_CLASS_UID` stays (#817).
- **license:** the license of `dcmkit` names those of the data in its character set tables:
  `(MIT OR Apache-2.0) AND Unicode-3.0 AND BSD-3-Clause`. The code stays under MIT or Apache-2.0
  (#817).
- **net, services:** a DIMSE message costs fewer allocations. `Association::send` and
  `Operation::respond` encode the command set into a buffer the association keeps, `to_set`
  allocates once for a command set of up to 256 bytes (any DIMSE-C command but one with a long
  list of Offending Elements or a long Error Comment), and an association receives the fragments
  of a P-DATA-TF PDU without lists of them. A Pending response of a C-FIND or C-GET SCP, sent and
  received, costs 3 allocations for both sides instead of 12 to 14 (#781).

### Fixed
- **services:** a C-MOVE, C-GET or C-FIND SCP is no longer aborted by its own association's idle
  timeout, 60 seconds by default, when a single sub-operation or the handler takes longer than
  that: `Operation::cancelled`, which listens for a C-CANCEL while the operation runs, receives
  with `receive_while_busy`, so that the C-MOVE now ends with its final response. Raising the
  SCP's idle timeout for long operations, as the documentation of `Move` advised, is no longer
  needed. The wait of a C-GET SCP for each C-STORE response stays bounded by it, and the SCU's
  own idle timeout must still exceed the longest time between two responses, since Pending
  responses are optional (PS3.7 §9.1.4.2) (#723).
- **net:** an A-ASSOCIATE-AC that repeats the SCP/SCU Role Selection item of a SOP Class with the
  same roles is read, the repeat dropped, where it was refused with `DuplicateSopClass` and the
  association aborted: DCMTK's `dcmqrscp` answers one item per presentation context, so a SOP
  Class proposed on two contexts, as `dcmkit get --transfer-syntaxes` does, got two. PS3.7
  §D.3.3.4 and §D.3.3.4.1 limit only the requestor to one item per SOP Class; §D.3.3.4.2 allows
  "one or more" in an A-ASSOCIATE-AC. A repeat with other roles is still refused with
  `DuplicateSopClass`, as is any repeat in an A-ASSOCIATE-RQ, and a repeated SOP Class Extended
  Negotiation item in either (#741).
- **services:** a C-MOVE or a C-FIND run (`MoveRun::next`, `FindRun::next`) answers a request
  from the peer, such as a C-ECHO-RQ, with Unrecognized operation, 0211H (PS3.7 §C.5.23), as
  `GetRun::next` does, and skips its data set; the call still returns `Unexpected`, and the run
  goes on (#732).
- **services:** `Scp::sop_classes` reports the SCP role for a SOP Class a registered service
  invokes (`Service::invoked_sop_classes`), where it listed the roles as the service declared
  them; and a service that `with_service` replaces, or `without_verification` removes, no longer
  leaves what it invoked behind: `Scp::invoked_sop_classes` and the contexts accepted with the
  SCP role follow the services registered now, where a replaced C-GET service kept Storage
  contexts accepted that nothing sent on (#731).
- **net:** what an association keeps of the request it received is bounded, by the new item limit
  and by the PDU's length: at most `424 + 176 × N + L` bytes for a request of length `L` with
  `N` items and sub-items, 1.7 MiB with the defaults, where a request of 1 MiB made of empty items
  took about 24 MiB before, and kept a third of that for the association's life. Its lists are cut
  to their size once read, the acceptor no longer holds the raw items of the request while it
  answers it, and once an association is established its receive buffer is cut down to the
  Maximum Length announced to the peer, which a large associate PDU no longer keeps it above
  (#632).
- **net:** a peer that sends many small PDUs back to back no longer holds up the runtime's
  worker: an association takes each received PDU against tokio's cooperative budget of its task,
  and yields once that is spent, so that the other associations and tasks on the worker are
  served meanwhile; it polls its timers before each PDU, so that the ARTIM, reply and idle
  timeouts run out on time during such a flood; and consuming a PDU no longer moves the bytes
  received after it (#629).

## [0.4.0] - 2026-12-17

Network foundation. DICOM standard edition: 2026e.

### Breaking
- **dictionary:** `UidType` has the types PS3.6 2026e gives the storage SOP Classes,
  `StorageSopClass` and `ImageStorageSopClass`. `kind == UidType::SopClass` no longer matches
  those 212 SOP Classes: use `UidEntry::is_sop_class()`, which covers all three types.
  `sop_class()` and `sop_classes()` still cover every SOP Class too
  ([ADR 0006](docs/decisions/0006-storage-sop-class-uid-types.md), #528).
- **parser:** `write_file`, `transcode` and `encode_dataset` refuse a file or data set that was
  read in part, by a recovering read that stopped at a defect or a read with
  `ReadOptions::stop_before`: `WriteError::PartlyRead` and `EncodeError::PartlyRead`. Before, they
  wrote the shortened data set as if it were the whole. An edit that sets an element with a
  sequence item read in part is refused alike. To write it all the same, call
  `file.clear_unread()` (or `clear_unread()` on the data set or item) first (#494).
- **parser:** a DICOMDIR is written in Explicit VR Little Endian only (PS3.10 §8.6). `write_file`
  refuses any other transfer syntax for it, deflated included, with the new
  `WriteError::DirectoryTransferSyntax`; before, it wrote one. `transcode` now converts a DICOMDIR
  from another uncompressed syntax to Explicit VR Little Endian, and refuses every other target
  with the same error, inside `TranscodeError::Write`. `TranscodeError::MediaStorageDirectory` is
  gone. A file counts as a DICOMDIR if its data set holds a Directory Record Sequence (0004,1220),
  or its File Meta Information names the Media Storage Directory Storage SOP Class. `dcmkit conv`
  follows: a DICOMDIR not in Explicit VR Little Endian is refused without `--ts`, and converted
  with `--ts` naming Explicit VR Little Endian; `--from json` refuses a DICOMDIR with non-zero
  offsets, whose records have no read position (#132).
- **parser:** `write_file` and `transcode` refuse a DICOMDIR with an offset that names no
  directory record that was read there: `WriteError::DirectoryOffset`, which gives the record, the
  offset's tag and the `DirectoryOffsetProblem`. This covers an offset broken in the input, an
  offset to a record replaced by one built in memory or decoded from JSON, and an offset that is
  not one 4-byte UL value. Before, these were written as they were (#132).
- **core:** `Tag::is_private` is `false` for the odd groups 0001, 0003, 0005, 0007 and FFFF,
  which are not private groups (PS3.5 §7.1) and whose elements shall not be used (PS3.5 §7.8.1).
  `is_private_creator`, `private_creator` and `private_element_offset` follow: (0003,0010) is no
  Private Creator, and (0003,1001) has none. The new `Tag::is_illegal_group` names those five
  groups. In Implicit VR, (gggg,0010-00FF) of these groups now reads as UN instead of LO. In
  de-identification, `rule_for` gives no row of PS3.15 Table E.1-1 for them, and
  `Target::Private` no longer matches them; `Deidentifier` still removes them, at every depth and
  under every option, Retain Safe Private included (#116).
- **parser:** `write_file`, `transcode`, `encode_dataset` and `edit_file` refuse a value of bytes
  under a tag the dictionary gives SQ, such as an OB or LO under Referenced Series Sequence
  (0008,1115), where it lands in an Implicit VR frame: the data set in Implicit VR, or the items of
  a UN sequence in any transfer syntax. There the header holds no VR and a reader parses the value
  as items (PS3.5 §7.1.3), so before, such a file failed to read back or read back as something
  else. A UN (or SQ) whose bytes are items in Implicit VR Little Endian (PS3.5 §6.2.2) is still
  written, and reads back as that sequence. The refusal is the new
  `EncodeError::ValueUnderSequenceTag`, giving the tag, the VR and a `SequenceTagProblem`:
  `NotSequenceVr`, or `NotItems` with where in the value the bytes stop being items. It comes
  inside `WriteError::Encode`, `TranscodeError::Write` and `EditError::Unencodable` (#133).
- **parser:** `write_file`, `transcode`, `edit_file` and `edit_file_with` return a `Written`
  instead of the bytes: its `bytes` are what they returned before, and its `warnings`
  (`WriteWarning`, with the element's `TagPath` and a `WriteWarningKind`) say what the writer did
  that the caller may want to know. Take `.bytes` where the bytes were taken (#179).
- **parser, dcmkit conv:** `write_file` and `transcode` with `WriteOptions::new()`, and so
  `dcmkit conv`, leave out of the data set, at any depth, the elements a stored data set shall not
  hold: group 0002 elements found in the data set (PS3.10 §7.1), elements of the command group
  0000 (PS3.5 §7.1), and elements of the groups 0001, 0003, 0005, 0007 and FFFF (PS3.5 §7.1,
  §7.5.1). Before, they were written as read, and DCMTK warned of an invalid element in our
  output. Each one dropped is a `WriteWarningKind::Dropped` warning, which `dcmkit conv` prints to
  stderr. `WriteOptions::pass_through()` keeps them, so that a file still writes back byte for
  byte; the Group Length (gggg,0000) of any other group is kept, and `encode_dataset` writes
  every element, as a DIMSE command set needs (#179, #479).
- **deid:** `Deidentifier` removes the group 0002 and command group 0000 elements of a data set,
  at every depth and under every option, as it removes the groups 0001, 0003, 0005, 0007 and
  FFFF; through the edit, a Group Length left alone in such a group goes too (#179, #479).

### Added
- **parser:** `WriteOptions::illegal_elements` and `with_illegal_elements` choose what becomes of
  the elements a stored data set shall not hold: `IllegalElements::Drop`, the default, or `Keep`,
  which `pass_through()` sets. `IllegalReason::of` tells why a tag is one of them
  (`FileMetaGroup`, `CommandGroup`, `IllegalGroup`). The minimal-change edit keeps them, as it
  keeps everything it is not asked to change, and reports each one left in its output as a
  `WriteWarningKind::Kept` warning (#179).
- **object, parser:** a data set read in part says so. `Dataset::unread_from` gives the tag from
  which on its content may be unread, for the data set and each sequence item a read was cut short
  in. `set_unread_from` sets it, and `clear_unread` on `Dataset` and `DicomFile` removes it at
  every level (#494).
- **dictionary:** `UidEntry::is_storage_sop_class()` and `is_image_storage_sop_class()` (#528).
- **dictionary:** the 46 command elements of PS3.7 Annex E, group 0000 (22 of them retired), with
  `tags::` constants such as `tags::AFFECTED_SOP_INSTANCE_UID`. `get`, `by_keyword` and `entries`
  have them too. Where one strays into a data set, it is now known: in Implicit VR it reads with
  its VR instead of UN, listings name it, the DICOM JSON Model and a conversion to Explicit VR
  write that VR, and validation checks its VR, VM and value. De-identification follows the VR
  too: inside a sequence of action `D`, a stray numeric command element read from Implicit VR now
  keeps its value, as the other numeric elements there do (#283).
- **net:** the new crate `dcmkit-net`, in the facade as `dcmkit::net`, with the seven PDUs of the
  DICOM Upper Layer (PS3.8 §9.3). `pdu::decode` reads one from a buffer that may still be growing,
  with a limit on its length (`PduLimits`), and `pdu::encode` writes one. Neither does any I/O
  (#553).
- **net:** association negotiation in `dcmkit::net::negotiation`. `AssociationRequest` and
  `AssociationAccept` are the typed contents of the A-ASSOCIATE-RQ and A-ASSOCIATE-AC PDUs, with
  all user information items of PS3.7 Annex D.3.3; a fault names the rejection or abort that
  answers it. `Acceptor` answers a request by what it is told to support, and
  `AssociationRequest::accepted_contexts` gives the presentation contexts and roles agreed on. The
  implementation identity is always given by the application: it has no default (#554).
- **net:** the state machine of the DICOM Upper Layer (PS3.8 §9.2) in `dcmkit::net::state`.
  `Machine::handle` takes an event and returns the action of PS3.8 Table 9-10, the next state, and
  what the caller has to do, in order: send a PDU, tell the application, open or close the
  connection, start or stop the ARTIM timer. It does no I/O and reads no clock. An event the table
  has no action for is a typed error and changes nothing (#555).
- **net:** the command sets of the DIMSE-C messages (PS3.7 §9.3) in `dcmkit::net::dimse`: C-ECHO,
  C-STORE, C-FIND, C-GET and C-MOVE requests and responses, and C-CANCEL requests.
  `dimse::decode` gives a typed `Command`, and `dimse::encode` writes one, if the standard allows
  to send it. `Status` keeps any code and tells its class. A command without a type, such as those
  of DIMSE-N, is kept as a `CommandSet`, whose `refusal` is the response to it and to a request
  with a faulty field. Malformed UIDs and error comments are kept as received (#556).
- **net:** messages as fragments in P-DATA-TF PDUs (PS3.8 Annex E) in `dcmkit::net::pdv`.
  `Fragmenter` writes a command set and its data set as PDUs within the Maximum Length of the peer,
  and `Reassembler` gives both back from the PDUs received, the data set in pieces as they come. A
  sequence the standard forbids, such as fragments of two messages interleaved, is a typed error
  that names the reason of the abort (#557).
- **net:** associations over tokio in `dcmkit::net::association`, as requestor
  (`Association::request` on any connection, `Association::connect` over TCP) and as acceptor
  (`Incoming::receive`, then `accept`, `reject` or `answer` with an `Acceptor`, or
  `Association::accept` in one call). Messages are sent with `send` and received with `receive`,
  whose data sets are streamed one PDU at a time in both directions, never held whole; `receive`
  can be cancelled without loss. `release` resolves a release collision, `abort` ends at once, and
  a peer's release is answered for the application. Every step goes through the state machine of
  PS3.8 Table 9-10. `AssociationOptions` bound what a peer can cost: the ARTIM timer, an idle
  timeout, the connect timeout, and the lengths of what is received; an association that
  announces no Maximum Length is refused. In `dcmkit-net` the feature `tokio` is on by default;
  the facade has it off by default, so that an application that only reads and writes files does
  not depend on tokio (#558). `Association::connect` tells a TCP connection it cannot open
  (refused, unreachable, or a host name that does not resolve: `AssociateError::Connect`) from one
  that fails once open (`AssociateError::Io`); one not open within the connect timeout is
  `AssociateError::Timeout(Timer::Connect)` (#606).
- **net:** a server of associations over TCP in `dcmkit::net::server` (feature `tokio`):
  `Server::bind` (or `Server::from_listener`), then `serve` with a `Handler`, which answers each
  request and serves each accepted association in a task of its own, until a shutdown future
  completes. The handler is given the `Connection` (its number and the peer's address).
  `ServerOptions` bound what peers can cost: at most `max_associations` at once (32); a connection
  beyond that is rejected as rejected-transient, local-limit-exceeded (PS3.8 §9.3.4), or closed
  unread when as many wait for that; a connection without a request ends with the ARTIM timer; a
  handler that does not answer within `negotiation_timeout` (30 s) has its request rejected as
  temporary-congestion. The shutdown stops accepting, tells the handlers (`Shutdown`), rejects the
  requests still to be answered, waits up to `shutdown_deadline` (10 s), then aborts what is left
  and closes every connection without waiting for the peers: `serve` returns at most a little more
  than `shutdown_deadline` after the shutdown future. The server releases an association when its
  handler returns, and aborts it if the handler panics, without affecting the others.
  `Handler::event` gets `ServerEvent`s for a log: opened, rejected, ended and why, and failed
  connections (#559).
- **net:** a `Handler` can be tested without a server, over `tokio::io::duplex` for example:
  `Connection::new(id, peer)` makes the connection it is given, `Shutdown::channel()` a shutdown
  with the `ShutdownTrigger` that requests it (dropping the trigger requests it too), and
  `Shutdown::never()` one that is never requested (#592).
- **services:** the new crate `dcmkit-services`, the service classes of PS3.4 over the
  associations of `dcmkit-net`; in the facade as `dcmkit::services`, with its feature `tokio`
  only. The first is the Verification Service Class (PS3.4 Annex A). As SCU,
  `verification::echo` sends a C-ECHO request on an accepted Verification context and returns the
  `CEchoRsp`, or an `EchoError`: no such context (nothing sent), the association failed, released
  or aborted by the peer, or another message than the response. As SCP, `VerificationScp` is a
  server `Handler` that accepts Verification in Implicit or Explicit VR Little Endian and answers
  each C-ECHO with the status of its `EchoHandler`, `Success` by default; `verification::serve` is
  its loop, for an application's own handler. It refuses, and the association goes on: a C-ECHO
  for another SOP Class with 0122H, one for Verification on a context for another SOP Class with
  Mistyped argument, 0212H (PS3.7 §9.1.5.1.4), any other request with Unrecognized operation,
  0211H (PS3.7 §C.5.23), and a request with a faulty field with Processing failure, 0110H.
  Responses and C-CANCEL requests are ignored (#560).
- **net:** `AssociationRequest::accepted_contexts` also refuses an acceptance that answers what
  was not offered: an Asynchronous Operations Window larger than the one offered, a SOP Class
  Extended Negotiation for a SOP Class without one, or a user identity server response that was
  not requested (PS3.7 Annex D.3.3.3, D.3.3.5 and D.3.3.7), with new `AgreementError` variants
  whose abort is the provider's, invalid-PDU-parameter value (#558).
- **validate:** V0111, an error: a data element of group 0001, 0003, 0005, 0007 or FFFF, at the
  top level or in a sequence item (PS3.5 §7.1, §7.8.1). Such elements are no longer checked as
  private ones: (0003,0010) encoded as UN is no V0201 (#116).
- **tools:** `dcmkit echo <host> <port>` opens an association, sends a C-ECHO request and
  releases the association; it prints the presentation contexts negotiated and the status, as
  text or, with `--format json`, as one JSON object. Rejected, aborted, refused and timed out
  are told apart in the message and the exit status (3, 4, 5, 6; 1 for a status other than
  Success, or an answer that is no response to the request). `dcmkit listen <port>` is a Verification SCP that answers C-ECHO requests and prints
  a line per event (JSON Lines with `--format json`), until Ctrl-C (or SIGTERM, Ctrl-Break)
  shuts it down cleanly; `--require-called-ae` rejects a request that calls another AE title
  than its own. Both take `--ae-title`, `--acse-timeout` and `--dimse-timeout`; `echo` also
  `--called-ae` and `--connect-timeout`, `listen` `--bind` (#561).

### Changed
- **tools:** `dcmkit dump`, `conv` and `validate` accept `--` to end the options: what follows
  are file names, also those that start with `-`. A `--` where an option takes a value, as in
  `--format --`, is that value (#310).
- The tables are generated from the 2026e edition instead of 2026c: 2 new data elements, 3 whose
  VM is now 1 instead of 1-n, new and changed attributes in PS3.3, and one more row in PS3.15
  Table E.1-1. Validation and de-identification follow them (#521).
- **validate:** the condition "is zero length" is evaluated. In a Content Item (PS3.3 Table 10-2),
  Numeric Value Qualifier Code Sequence (0040,A301) is now reported when it is absent beside an
  empty Numeric Value (0040,A30A) (V0101), and when it is present beside one with a value
  (V0108) (#529).
- **validate:** conditions with a second sentence, "Required if …. May be present if …" or
  "Required if …. Otherwise may be present if …", are evaluated: 37 texts of the module tables,
  such as those of Block Transmission (300A,0102), Plan Overview Sequence (300C,0116) and Pixel
  Padding Value (0028,0120). Such an attribute is now reported when it is absent and the first
  sentence holds (V0101, V0103), and when it is present and neither sentence holds (V0108); where
  the first does not hold, its absence is no longer an unverified condition (V0104) (#567, #575).
- **validate:** a data set read in part is judged by what was read, without
  `ValidateOptions::with_stopped_before`: an attribute that may be unread is not reported absent
  (V0101, V0103), at the top level and in the item reading stopped inside, nor a sequence cut
  short for having no items or too few (V0102, V0107, V0207), and a condition that depends on what
  was not read is unknown. The message of V0105 says "is absent or was not read" where it may be
  so. Text whose Specific Character Set (0008,0005) may be unread is not checked unless it is
  7-bit, and is reported as V0305, for information. The option stays, for a data set that another
  library read (#494).
- **object, tools:** the keyword column of a listing, and of `dcmkit dump`, marks every tag of
  the groups 0001, 0003, 0005, 0007 and FFFF `<illegal>`, instead of `<private>`,
  `PrivateCreator` or `PrivateGroupLength` (#116).

### Fixed
- **parser:** `write_file` and `transcode` write a DICOMDIR's record offsets (0004,1200),
  (0004,1202), (0004,1400) and (0004,1420) anew. Each offset names the record that was read at
  its position, and is written as where that record now is in the file. Before, they were left
  as read, so a DICOMDIR written with the default options had offsets that named no record: a new
  implementation identity, or new sequence lengths, moves every record. A link to the wrong record
  in the input still names that record, and with `WriteOptions::pass_through` an unchanged
  DICOMDIR still writes back byte for byte. `encode_dataset` writes a bare data set, which cannot
  know where its records will be, and still writes the offsets as they are (#132).
- **encoding, parser:** a complete Deflated Explicit VR Little Endian data set with a long run of
  equal bytes, such as blank pixels, is no longer refused as truncated (P0105). `inflate` took a
  stream for truncated when the decoder still had output to write after its last input byte (#112).
- **object, parser:** a long Specific Character Set (0008,0005) value no longer makes reading a
  file, decoding JSON, or building a data set take time quadratic in the size of the input. The
  value is interpreted when it is stored, not again for every sequence; a 550 KB file made for it
  took half a minute to read (#138).
- **tools:** `dcmkit` ends quietly when its stdout is closed, as in `dcmkit dump x.dcm | head`,
  instead of panicking with exit status 101: no message, and the exit status the work gives, so
  `dcmkit validate` still exits 1 for an error finding or an unreadable file, and keeps validating
  the remaining files. Any other write error on stdout, such as a full disk, is reported as
  `dcmkit <command>: cannot write to stdout: <error>` with exit status 1 (#310).

## [0.3.0] - 2026-12-15

Validate and de-identify. DICOM standard edition: 2026c.

The first version of the validator and the de-identification is already in the 0.2.0 tag, because
work on both milestones overlapped. This release completes them.

### Breaking
- **object, parser, validate:** one `TagPath` and one `PathStep`, defined in `dcmkit-object` and
  re-exported by the other two, replace the parser's and the validator's own (#275):
  - The parser's `PathStep::Tag` and `PathStep::Item` are gone. A step is a tag with an optional
    item index.
  - `Dataset::get_path` takes a `&TagPath` instead of a slice of steps and a tag. It replaces the
    validator's `TagPath::get` too.
- **validate, CLI:** a path is written as DCMTK writes it, `(0040,A730)[2].(0008,0100)`, with `.`
  between the steps instead of `/`. This changes the text output and the `path` member of the
  JSON output; `pathSteps` is unchanged (#275).
- **validate, CLI:** a finding can be in the File Meta Information. The JSON output says so in the
  new member `part`, `"dataset"` or `"meta"`, and `path` is relative to that part; the text output
  puts `meta` before such a path. V0004 is now in the `meta` part (#288).
- **validate:** `ValidateOptions` is now `ValidateOptions<'a>`, because it can borrow a private
  dictionary, and no longer implements `PartialEq` and `Eq` (#424, #423).
- **validate:** a retired SOP Class without an IOD is reported as V0009, a warning, instead of
  V0002 ([ADR 0003](docs/decisions/0003-retired-storage-sop-classes.md), #252).
- **iod:** `Entry` is `#[non_exhaustive]` and has the new variants `Any` and `Select`, for the
  rows of an attribute table that name no single attribute. A `match` on it needs a wildcard arm
  (#247).

### Added
- **validate:** new rules. A file that 0.2.0 found no fault in can now have findings:
  - V0005 to V0008, with presence, VR, VM and value checks: the File Meta Information. A finding
    says which part of the file it is in, `Finding::part` (#288, #465, #475).
  - V0108: a Type 1C or 2C attribute present although its condition is false (#453).
  - V0109 and V0110: elements of groups that are not allowed in the data set or in sequence items
    (#466, #478).
  - V0206 and V0207: unusable private definitions in (0008,0300), and private sequences with a
    number of items their definition does not allow (#433, #440).
  - V0208: a VR the standard does not select for the data set, such as that of Pixel Data (#279).
  - V0209: a mismatch against a private dictionary you give, a warning
    ([ADR 0005](docs/decisions/0005-private-dictionary-findings.md), #434).
- **validate:** private elements are checked against the file's own definitions in (0008,0300), by
  default, and against a private dictionary given with `ValidateOptions::with_private_dictionary`
  (#423, #424, #433).
- **validate:** `ValidateOptions::with_transfer_syntax` says how a data set without a file was
  encoded, which V0208 and the check of private elements encoded as UN need (#424, #279).
- **validate:** `ValidateOptions::with_stopped_before` validates a read that stopped before a tag,
  without reporting what was not read as absent (#341).
- **validate:** more conditions of Type 1C and 2C attributes are evaluated, among them those of
  Directory Records and of the Table Top Pitch and Roll Angles (#249, #428, #429, #437, #438).
- **CLI:** `dcmkit validate --private-dictionary FILE`, `--no-in-band-private-dictionary` and
  `--header-only` (#423, #433, #341).
- **CLI:** `dcmkit conv --from json` writes a DICOM file from the DICOM JSON Model (#149).
- **dictionary:** `DicPrivateDictionary` reads a private dictionary in DCMTK's `.dic` format, and
  `Vm` implements `FromStr` (#423). PS3.6 Table 9-1, the Dynamic RTP Payload elements (#251).
- **object:** `InBandPrivateDictionary` reads the private definitions of (0008,0300) (#433, #440).
- **object:** `JsonDecoder::read_results` decodes the results of a JSON search one at a time
  (#258).
- **iod:** the functional group macros of the enhanced multi-frame IODs, the rows that name no
  single attribute, `Attribute::matches` for repeating groups, and `replacement_sop_class` for
  retired SOP Classes (#246, #247, #250, #252).
- **parser:** `Edit::replace` can change the VR of a plain value under an Explicit VR transfer
  syntax (#389).

### Changed
- **object:** decoding the DICOM JSON Model is faster, mostly from an `io::Read` (#257).

### Fixed
- **deid:** a UID attribute encoded with a VR other than UI no longer makes de-identification
  refuse the file. Its replacement is written as UI (#389).
- **dictionary:** repeating groups end at 601E, 501E and 7F1E (PS3.5 §7.6). Tags in the even groups
  above them are no longer taken for overlays, curves or variable pixel data (#250).
- **iod:** the conditions of 15 Type 1C and 2C attributes that the standard words differently are
  no longer missing (#249).

## [0.2.0] - 2026-12-09

Write and round-trip. DICOM standard edition: 2026c.

### Breaking
- **All crates** are renamed from `dicom-*` to `dcmkit-*`. The new crate `dcmkit` re-exports them
  all, so one dependency is enough (#200).
- **CLI:** `dcmdump` is now `dcmkit dump`, with the same flags (#200).
- **parser:** `ParseError::UnrecognizedEncoding` has a new field `part`, an `EncodingPart` (#255).
- **encoding:** Explicit VR Big Endian can be written, so `EncodeError::ReadOnlyTransferSyntax` is
  gone (#38).
- **parser:** a deflated data set of odd length without its NULL pad, or with data after the
  stream, gives a warning (P0302, P0303), and a strict read refuses it. That includes files of odd
  length written by 0.1.0, which did not pad them (#161).
- **object:** the DICOM JSON Model encoding writes some values differently:
  - Leading spaces of LO and SH values, spaces around the components of PN values, and trailing
    NULs are dropped (#182, #239). `Json::lossless()` keeps those of PN and the NULs, but not the
    leading spaces of LO and SH, nor the trailing spaces that pad a value.
  - A value the model cannot carry, such as text that does not decode, is written as VR UN with
    `InlineBinary` instead of being damaged (#166).
  - A PN value of empty names alone has no `Value` (#153, #163).

### Added
- **parser:** a minimal-change edit, `edit_file` and `edit_file_with`, which changes the values you
  name and the lengths around them and keeps the rest as it was, also of a file with defects or a
  bare data set (#142, #143).
- **parser:** `transcode` between the uncompressed transfer syntaxes, and a selectable deflate
  level (#38, #42, #172).
- **parser:** files with a damaged File Meta Information and GE's private transfer syntax
  1.2.840.113619.5.2 can be read, written and edited (#261, #262).
- **object:** changing a data set with typed setters, and `DatasetBuilder` for common headers.
- **object:** decoding the DICOM JSON Model with `JsonDecoder`, also from an `io::Read`. Errors
  have a line and column (#123, #148, #147).
- **object:** the DICOMDIR directory model, `dicomdir` (#91).
- **object:** ISO 2022 code extensions, GB18030 and GBK, and encoding text in a data set's
  character set (#41, #167).
- **object:** conversion of `Date`, `Time` and `DateTime` to and from the `jiff` crate, behind a
  Cargo feature (#72).
- **core:** generating UIDs, in the 2.25 form or under a root of your own (#40).
- **iod:** new crate with the IOD, module and macro tables of PS3.3 and the SOP Class to IOD
  mapping of PS3.4 (#45).
- **validate:** new crate that validates a data set or file against its IOD: attribute presence by
  type, VR, VM, value formats, Enumerated Values and Defined Terms (#264 to #268, #274).
- **deid:** new crate that de-identifies by the Basic Profile of PS3.15 and its attribute-level
  options, in memory or through the minimal-change edit (#270 to #272, #281, #315).
- **CLI:** `dcmkit conv` converts between the uncompressed transfer syntaxes, and
  `dcmkit validate` validates files (#42, #268).
- **CLI:** `dcmkit dump --raw` and `--lossless` (#169, #184).

### Changed
- **object, CLI:** the listing shows text decoded in its data set's character set (#41).

### Fixed
- **encoding:** SV and UV elements are read and written with the 32-bit length form under Explicit
  VR (PS3.5 §7.1.2). Files 0.1.0 wrote with such elements are wrong (#130).
- **parser:** a deflated data set of odd length is padded with a NULL byte (PS3.5 §A.5, #151).

## [0.1.0] - 2026-11-04

Read anything uncompressed. DICOM standard edition: 2026c. The crates were named `dicom-*` in this
release.

### Added
- **parser:** reading Part-10 files and bare data sets in Implicit VR Little Endian, Explicit VR
  Little and Big Endian and Deflated Explicit VR Little Endian. Encapsulated Pixel Data is read as
  fragments, without decoding it.
- **parser:** a recovering read that returns what precedes a defect and says where it is,
  reading from a seekable source that leaves bulk values for later, and a streaming `TokenReader`.
- **parser:** writing Part-10 files.
- **object:** data sets with nested sequences, values borrowed from the input, and typed access:
  numbers, dates and times, person names, and text in the single-byte character sets and UTF-8.
- **object:** a readable listing of a data set, and encoding to the DICOM JSON Model.
- **dictionary:** the data elements and UIDs of PS3.6, with constants for tags and UIDs, and a hook
  for private dictionaries.
- **CLI:** `dcmdump` prints a file as a listing or as the DICOM JSON Model.

[Unreleased]: https://github.com/RobertHabrich/dcmkit/compare/v0.5.1...main
[0.5.1]: https://github.com/RobertHabrich/dcmkit/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/RobertHabrich/dcmkit/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/RobertHabrich/dcmkit/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/RobertHabrich/dcmkit/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/RobertHabrich/dcmkit/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/RobertHabrich/dcmkit/releases/tag/v0.1.0
