//! The seeds of the fuzz targets of the codecs, and the checks of these targets, which are not copied:
//! this includes the fuzz workspace's `fuzz/src/codecs/` itself. For the replay beside it
//! (`fuzz_inputs`) and for the example `codec_fuzz_seeds`, which writes the seeds.
//!
//! Everything is the output of this library or of the encoders of these tests, or, of JPEG XL, a file
//! that `jpeg_xl_files/` has for the tests, so committing it vendors
//! nothing (docs/decisions/0001-conformance-corpus.md).

#[cfg(not(miri))]
use dcmkit::codecs::Jpeg2000Decoder;
#[cfg(feature = "jpeg-xl")]
use dcmkit::codecs::JpegXlDecoder;
use dcmkit::codecs::{Decoder, JpegDecoder, JpegLsDecoder, PixelDescription};
use dcmkit::dictionary::uids;
use dcmkit::encoding::{TransferSyntax, deflate};

use super::jpeg_dct_encoder::{image as waves, seeds as dct_seeds};
use super::jpeg_encoder::{Encoder, seeds as lossless_seeds, segment};
use super::jpeg_ls_encoder::seeds as jpeg_ls_seeds;
#[cfg(not(miri))]
use super::jpeg2000_encoder::seeds as jpeg2000_seeds;

#[allow(
    dead_code,
    unreachable_pub,
    reason = "shared with the fuzz targets, which use the rest"
)]
#[path = "../../../../../fuzz/src/codecs/mod.rs"]
pub(crate) mod checks;

use checks::transcode::{self, ICON, LOSSY, OVERLAY, REPEATED, Table, UNREAD};
use checks::{Image, MAX_LIMIT, codec};

/// A seed: the name of its file, and the input.
pub(crate) type Seed = (String, Vec<u8>);

const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const RLE: TransferSyntax = TransferSyntax::RLE_LOSSLESS;
const BASELINE: TransferSyntax = TransferSyntax::JPEG_BASELINE8_BIT;
const EXTENDED: TransferSyntax = TransferSyntax::JPEG_EXTENDED12_BIT;
const LOSSLESS: TransferSyntax = TransferSyntax::JPEG_LOSSLESS;
const LOSSLESS_SV1: TransferSyntax = TransferSyntax::JPEG_LOSSLESS_SV1;
const LS_LOSSLESS: TransferSyntax = TransferSyntax::JPEGLS_LOSSLESS;
const J2K_LOSSLESS: TransferSyntax = TransferSyntax::JPEG2000_LOSSLESS;
const LS_NEAR_LOSSLESS: TransferSyntax = TransferSyntax::JPEGLS_NEAR_LOSSLESS;
const DEFLATED_FRAMES: TransferSyntax = TransferSyntax::DEFLATED_IMAGE_FRAME_COMPRESSION;
const UNCOMPRESSED: TransferSyntax =
    TransferSyntax::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;

/// The transfer syntax with the UID `uid`, one of the registry's.
fn compressed(uid: &str) -> TransferSyntax {
    TransferSyntax::from_uid(uid).expect("a transfer syntax the library knows")
}

/// Images of 6 by 4 pixels.
const GRAY: Image = Image {
    interpretation: "MONOCHROME2",
    samples: 1,
    by_plane: false,
    signed: false,
    allocated: 8,
    stored: 8,
    high_bit: 7,
    rows: 4,
    columns: 6,
};
const GRAY16: Image = Image {
    allocated: 16,
    stored: 16,
    high_bit: 15,
    ..GRAY
};
const SIGNED12: Image = Image {
    stored: 12,
    high_bit: 11,
    signed: true,
    ..GRAY16
};
const RGB: Image = Image {
    interpretation: "RGB",
    samples: 3,
    ..GRAY
};
const RGB_BY_PLANE: Image = Image {
    by_plane: true,
    ..RGB
};
/// 5 bits, with one above them and two below.
const GRAY5: Image = Image {
    stored: 5,
    high_bit: 6,
    ..GRAY
};
const BITS: Image = Image {
    allocated: 1,
    stored: 1,
    high_bit: 0,
    columns: 7,
    ..GRAY
};
const YBR422: Image = Image {
    interpretation: "YBR_FULL_422",
    ..RGB
};

/// `len` bytes that differ and have some runs.
fn bytes(len: usize) -> Vec<u8> {
    let bytes = (0..len).map(|at| if at % 16 < 5 { 7 } else { at * at % 251 });
    bytes.map(|byte| u8::try_from(byte).unwrap()).collect()
}

/// A native frame of `image`.
fn frame(image: Image) -> Vec<u8> {
    let len = PixelDescription::of(&image.attributes())
        .unwrap()
        .frame_len()
        .unwrap();
    let mut frame = bytes(usize::try_from(len).unwrap());
    if (image.allocated, image.stored) == (16, 12) {
        for cell in frame.chunks_exact_mut(2) {
            // The sign of a sample of 12 bits, repeated.
            cell[1] = if cell[1] & 8 == 0 {
                cell[1] & 0x0F
            } else {
                cell[1] | 0xF0
            };
        }
    }
    frame
}

/// A frame of `image`, encoded by the library, without the byte that pads it.
fn encoded(syntax: TransferSyntax, image: Image) -> Vec<u8> {
    let description = PixelDescription::of(&image.attributes()).unwrap();
    let encoded = checks::registry().encode(syntax.uid(), &frame(image), &description);
    encoded.unwrap().into_fragments().concat()
}

/// A frame of `image` deflated, which the library has no encoder for, without the byte that pads it.
fn deflated_frame(image: Image) -> Vec<u8> {
    deflate(&frame(image))
}

/// The transfer syntax and the attributes that go with the seed `name` of `fuzz/seeds-jpeg/`.
fn jpeg_image(name: &str, jpeg: &[u8]) -> (&'static str, Image) {
    let header = JpegDecoder::new().header(jpeg).unwrap();
    let dct = name.starts_with("dct-");
    // Of those with the number of lines after the scan.
    let lines = if dct { 11 } else { 4 };
    let samples = header.samples_per_pixel.unwrap();
    let stored = header.bits_per_sample.unwrap();
    let image = Image {
        interpretation: match samples {
            1 => "MONOCHROME2",
            3 if name == "dct-color-4-2-2.jpg" => "YBR_FULL_422",
            3 if dct => "YBR_FULL",
            3 => "RGB",
            _ => "SPECTRUM",
        },
        samples,
        allocated: stored.next_multiple_of(8),
        stored,
        high_bit: stored - 1,
        rows: u16::try_from(header.rows.unwrap_or(lines)).unwrap(),
        columns: u16::try_from(header.columns.unwrap()).unwrap(),
        ..GRAY
    };
    let uid = match (dct, stored) {
        (true, 8) => uids::JPEG_BASELINE8_BIT,
        (true, _) => uids::JPEG_EXTENDED12_BIT,
        (false, _) if name.starts_with("gray-8") => uids::JPEG_LOSSLESS_SV1,
        (false, _) => uids::JPEG_LOSSLESS,
    };
    (uid, image)
}

/// The transfer syntax and the attributes that go with the JPEG-LS codestream `name`, of images of 6 by
/// 4 pixels.
fn jpeg_ls_image(name: &str, stream: &[u8]) -> (&'static str, Image) {
    let header = JpegLsDecoder::new().header(stream).unwrap();
    let stored = header.bits_per_sample.unwrap();
    let samples = header.samples_per_pixel.unwrap();
    let image = Image {
        interpretation: if samples == 1 { "MONOCHROME2" } else { "RGB" },
        samples,
        allocated: stored.next_multiple_of(8),
        stored,
        high_bit: stored - 1,
        ..GRAY
    };
    let uid = if name.contains("near") {
        uids::JPEGLS_NEAR_LOSSLESS
    } else {
        uids::JPEGLS_LOSSLESS
    };
    (uid, image)
}

/// The JPEG 2000 codestreams, of images of 6 by 4 pixels, with their names and the transfer syntaxes and
/// attributes that go with them. None under Miri, which takes minutes for
/// `openjp2`: the replay beside it takes the files whose names start with `jpeg2000-` then.
#[cfg(not(miri))]
fn jpeg2000s() -> Vec<(&'static str, &'static str, Image, Vec<u8>)> {
    let of = |(name, lossy, stream): (_, _, Vec<u8>)| {
        let header = Jpeg2000Decoder::new().header(&stream).unwrap();
        let stored = header.bits_per_sample.unwrap();
        let samples = header.samples_per_pixel.unwrap();
        let image = Image {
            interpretation: match (samples, lossy) {
                (1, _) => "MONOCHROME2",
                (_, false) => "YBR_RCT",
                (_, true) => "YBR_ICT",
            },
            samples,
            allocated: if stored == 1 {
                1
            } else {
                stored.next_multiple_of(8)
            },
            stored,
            high_bit: stored - 1,
            signed: header.signed.unwrap(),
            ..GRAY
        };
        let uid = if lossy {
            uids::JPEG2000
        } else {
            uids::JPEG2000_LOSSLESS
        };
        (name, uid, image, stream)
    };
    jpeg2000_seeds().into_iter().map(of).collect()
}

#[cfg(miri)]
fn jpeg2000s() -> Vec<(&'static str, &'static str, Image, Vec<u8>)> {
    vec![]
}

/// Codestreams of JPEG XL, files of `jpeg_xl_files/`, with their names and the transfer syntaxes and
/// attributes that go with them. None without the feature `jpeg-xl`.
#[cfg(feature = "jpeg-xl")]
fn jpeg_xls() -> Vec<(&'static str, &'static str, Image, Vec<u8>)> {
    let files = [
        ("gray-1", uids::JPEGXL_LOSSLESS),
        ("gray-8", uids::JPEGXL_LOSSLESS),
        ("gray-8-in-container", uids::JPEGXL_LOSSLESS),
        ("gray-16-responsive", uids::JPEGXL_LOSSLESS),
        ("all-signed-5", uids::JPEGXL_LOSSLESS),
        ("rgb-8", uids::JPEGXL_LOSSLESS),
        ("orientation-6", uids::JPEGXL_LOSSLESS),
        ("gray-12-xyb", uids::JPEGXL),
        ("rgb-8-xyb", uids::JPEGXL),
        ("rgb-8-xyb-hidden-frames", uids::JPEGXL),
        ("rgb-8-xyb-profile", uids::JPEGXL),
        ("jpeg-gray-8", uids::JPEGXLJPEG_RECOMPRESSION),
        ("jpeg-color-4-2-0-restarts", uids::JPEGXLJPEG_RECOMPRESSION),
    ];
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/integration/codecs/jpeg_xl_files");
    let of = |(name, uid): (&'static str, &'static str)| {
        let stream = std::fs::read(dir.join(format!("{name}.jxl"))).unwrap();
        let header = JpegXlDecoder::new().header(&stream).unwrap();
        let stored = header.bits_per_sample.unwrap();
        let samples = header.samples_per_pixel.unwrap();
        let image = Image {
            interpretation: match (samples, uid) {
                (1, _) => "MONOCHROME2",
                (_, uids::JPEGXL_LOSSLESS) => "RGB",
                (_, uids::JPEGXL) => "XYB",
                _ => "YBR_FULL_422",
            },
            samples,
            allocated: if stored == 1 {
                1
            } else {
                stored.next_multiple_of(8)
            },
            stored,
            high_bit: stored - 1,
            signed: name.contains("signed"),
            rows: u16::try_from(header.rows.unwrap()).unwrap(),
            columns: u16::try_from(header.columns.unwrap()).unwrap(),
            ..GRAY
        };
        (name, uid, image, stream)
    };
    files.into_iter().map(of).collect()
}

#[cfg(not(feature = "jpeg-xl"))]
fn jpeg_xls() -> Vec<(&'static str, &'static str, Image, Vec<u8>)> {
    vec![]
}

/// The codestreams of `fuzz/seeds-jpeg/`.
fn jpegs() -> Vec<(&'static str, Vec<u8>)> {
    [lossless_seeds(), dct_seeds()].concat()
}

/// The seeds of the target `codec`.
pub(crate) fn codec_seeds() -> Vec<Seed> {
    let input = |transfer_syntax_uid, image, codestream: &[u8]| {
        codec::Input {
            transfer_syntax_uid,
            max_frame_len: MAX_LIMIT,
            image,
            codestream,
        }
        .to_bytes()
    };
    let mut seeds = Vec::new();
    for (name, jpeg) in jpegs() {
        let (uid, image) = jpeg_image(name, &jpeg);
        let name = name.trim_end_matches(".jpg");
        seeds.push((format!("jpeg-{name}.bin"), input(uid, image, &jpeg)));
    }
    for (name, stream) in jpeg_ls_seeds() {
        let (uid, image) = jpeg_ls_image(name, &stream);
        seeds.push((format!("jpeg-ls-{name}.bin"), input(uid, image, &stream)));
    }
    for (name, uid, image, stream) in jpeg2000s() {
        seeds.push((format!("jpeg2000-{name}.bin"), input(uid, image, &stream)));
    }
    for (name, uid, image, bytes) in jpeg_xls() {
        seeds.push((format!("jpegxl-{name}.bin"), input(uid, image, &bytes)));
    }
    let full = Image {
        interpretation: "YBR_FULL",
        ..RGB
    };
    let by_plane = Image {
        by_plane: true,
        ..RGB
    };
    let rle = [
        ("gray-8", GRAY, encoded(RLE, GRAY)),
        ("gray-16", GRAY16, encoded(RLE, GRAY16)),
        ("gray-12-signed", SIGNED12, encoded(RLE, SIGNED12)),
        ("bits", BITS, encoded(RLE, BITS)),
        ("rgb", RGB, encoded(RLE, RGB)),
        ("rgb-by-plane", by_plane, encoded(RLE, by_plane)),
        ("labelled-4-2-2", YBR422, encoded(RLE, full)),
        ("ends-early", GRAY16, {
            let mut stream = encoded(RLE, GRAY16);
            stream.truncate(stream.len() - 12);
            stream
        }),
    ];
    let uncompressed = [
        ("gray-16", GRAY16),
        ("bits", BITS),
        ("rgb", RGB),
        ("4-2-2", YBR422),
    ];
    let rle = rle.map(|(name, image, stream)| (format!("rle-{name}"), RLE, image, stream));
    let uncompressed = uncompressed.map(|(name, image)| {
        let stream = encoded(UNCOMPRESSED, image);
        (format!("uncompressed-{name}"), UNCOMPRESSED, image, stream)
    });
    let deflated = [
        ("gray-16", GRAY16, deflated_frame(GRAY16)),
        ("bits", BITS, deflated_frame(BITS)),
        ("rgb-by-plane", RGB_BY_PLANE, deflated_frame(RGB_BY_PLANE)),
        ("4-2-2", YBR422, deflated_frame(YBR422)),
        ("ends-early", GRAY16, {
            let mut stream = deflated_frame(GRAY16);
            stream.truncate(stream.len() / 2);
            stream
        }),
    ];
    let deflated = deflated
        .map(|(name, image, stream)| (format!("deflated-{name}"), DEFLATED_FRAMES, image, stream));
    for (name, syntax, image, stream) in rle.into_iter().chain(uncompressed).chain(deflated) {
        seeds.push((format!("{name}.bin"), input(syntax.uid(), image, &stream)));
    }
    seeds
}

/// The seeds of the target `transcode`, each of which is converted.
#[expect(clippy::too_many_lines, reason = "a table of images")]
pub(crate) fn transcode_seeds() -> Vec<Seed> {
    let plain = transcode::Input {
        from: EXPLICIT,
        to: EXPLICIT,
        max_frame_len: MAX_LIMIT,
        max_pixel_data_len: MAX_LIMIT,
        image: GRAY,
        frames: 0,
        table: Table::Empty,
        flags: 0,
        cuts: vec![],
        pixel_data: &[],
    };
    let native = |image, frames: u8| frame(image).repeat(usize::from(frames.max(1)));
    // Of two frames in three fragments, which the starts of the codestreams tell apart.
    let jpegs = jpegs();
    let jpeg = |name: &str| {
        let (_, stream) = jpegs.iter().find(|(known, _)| *known == name).unwrap();
        let (_, image) = jpeg_image(name, stream);
        let mut stream = stream.clone();
        if !stream.len().is_multiple_of(2) {
            stream.push(0);
        }
        (image, stream)
    };
    let (gray_dct, gray_dct_stream) = jpeg("dct-gray-8.jpg");
    let (color_dct, color_dct_stream) = jpeg("dct-color-4-2-2.jpg");
    let (extended, extended_stream) = jpeg("dct-gray-12.jpg");
    let (deep, deep_stream) = jpeg("gray-16-selection-7.jpg");
    let (color, color_stream) = jpeg("color-interleaved.jpg");
    let jpeg_ls = |name: &str| {
        let mut seeds = jpeg_ls_seeds().into_iter();
        let (_, mut stream) = seeds.find(|(known, _)| *known == name).unwrap();
        let (_, image) = jpeg_ls_image(name, &stream);
        if !stream.len().is_multiple_of(2) {
            stream.push(0);
        }
        (image, stream)
    };
    let (ls_deep, ls_deep_stream) = jpeg_ls("gray-16-restarts-lines-after-scan");
    let (ls_near, ls_near_stream) = jpeg_ls("color-sample-interleaved-near");
    let two = [&gray_dct_stream[..], &gray_dct_stream].concat();
    let cut = u16::try_from(gray_dct_stream.len()).unwrap();

    let bits = {
        // Two frames of 28 pixels, without a gap between them.
        bytes(7)
    };
    let of = |from, to, image, frames, flags| transcode::Input {
        from,
        to,
        image,
        frames,
        flags,
        ..plain.clone()
    };
    let table = |table, input| transcode::Input { table, ..input };
    let even = |mut stream: Vec<u8>| {
        if !stream.len().is_multiple_of(2) {
            stream.push(0);
        }
        stream
    };
    let big_endian = TransferSyntax::ExplicitVrBigEndian;
    let implicit = TransferSyntax::ImplicitVrLittleEndian;
    let deflated = TransferSyntax::DeflatedExplicitVrLittleEndian;
    let ge = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;
    let inputs = [
        (
            "native-to-native",
            of(EXPLICIT, big_endian, GRAY16, 2, 0),
            native(GRAY16, 2),
        ),
        (
            "native-to-rle",
            of(big_endian, RLE, RGB, 3, 0),
            native(RGB, 3),
        ),
        (
            "native-4-2-2-to-rle",
            of(ge, RLE, YBR422, 0, 0),
            native(YBR422, 0),
        ),
        (
            "native-signed-to-jpeg-lossless-sv1",
            of(implicit, LOSSLESS_SV1, SIGNED12, 2, ICON),
            native(SIGNED12, 2),
        ),
        (
            "native-to-jpeg-lossless",
            of(deflated, LOSSLESS, RGB, 0, LOSSY),
            native(RGB, 0),
        ),
        (
            "native-signed-to-jpeg-ls-lossless",
            of(implicit, LS_LOSSLESS, SIGNED12, 2, ICON),
            native(SIGNED12, 2),
        ),
        (
            "native-by-plane-to-jpeg-ls-lossless",
            of(EXPLICIT, LS_LOSSLESS, RGB_BY_PLANE, 0, UNREAD),
            native(RGB_BY_PLANE, 0),
        ),
        (
            "native-of-5-bits-to-jpeg-ls-lossless",
            of(EXPLICIT, LS_LOSSLESS, GRAY5, 3, 0),
            native(GRAY5, 3),
        ),
        (
            "native-signed-to-jpeg-2000-lossless",
            of(implicit, J2K_LOSSLESS, SIGNED12, 2, ICON),
            native(SIGNED12, 2),
        ),
        (
            "native-by-plane-to-jpeg-2000-lossless",
            of(EXPLICIT, J2K_LOSSLESS, RGB_BY_PLANE, 0, UNREAD),
            native(RGB_BY_PLANE, 0),
        ),
        (
            "native-bits-to-jpeg-2000-lossless",
            of(EXPLICIT, J2K_LOSSLESS, BITS, 2, 0),
            bits.clone(),
        ),
        (
            "native-to-jpeg-baseline",
            of(EXPLICIT, BASELINE, RGB, 2, UNREAD),
            native(RGB, 2),
        ),
        (
            "native-bits-to-uncompressed",
            of(EXPLICIT, UNCOMPRESSED, BITS, 2, 0),
            bits,
        ),
        (
            "native-with-an-overlay-to-uncompressed",
            of(EXPLICIT, UNCOMPRESSED, SIGNED12, 0, OVERLAY),
            native(SIGNED12, 0),
        ),
        (
            "uncompressed-to-jpeg-lossless-sv1",
            table(
                Table::Extended,
                of(UNCOMPRESSED, LOSSLESS_SV1, GRAY16, 3, REPEATED | UNREAD),
            ),
            native(GRAY16, 0),
        ),
        (
            "rle-to-native-with-an-icon",
            table(Table::Basic, of(RLE, EXPLICIT, RGB, 2, REPEATED | ICON)),
            encoded(RLE, RGB),
        ),
        (
            "rle-bits-to-native",
            of(RLE, implicit, BITS, 3, REPEATED),
            encoded(RLE, BITS),
        ),
        (
            "deflated-frames-to-native",
            table(
                Table::Basic,
                of(DEFLATED_FRAMES, EXPLICIT, SIGNED12, 2, REPEATED | UNREAD),
            ),
            even(deflated_frame(SIGNED12)),
        ),
        (
            "deflated-bits-to-rle",
            of(DEFLATED_FRAMES, RLE, BITS, 3, REPEATED),
            even(deflated_frame(BITS)),
        ),
        (
            "jpeg-baseline-color-to-rle",
            of(BASELINE, RLE, color_dct, 0, 0),
            color_dct_stream,
        ),
        (
            "jpeg-baseline-two-frames-in-three-fragments-to-native",
            transcode::Input {
                cuts: vec![cut, cut + 100],
                ..of(BASELINE, deflated, gray_dct, 2, 0)
            },
            two,
        ),
        (
            "jpeg-baseline-to-jpeg-baseline",
            table(
                Table::Wrong,
                of(BASELINE, BASELINE, gray_dct, 2, REPEATED | ICON),
            ),
            gray_dct_stream,
        ),
        (
            "jpeg-extended-to-native",
            of(EXTENDED, big_endian, extended, 0, UNREAD),
            extended_stream,
        ),
        (
            "jpeg-lossless-to-jpeg-lossless-sv1",
            of(LOSSLESS, LOSSLESS_SV1, deep, 2, REPEATED),
            deep_stream,
        ),
        (
            "jpeg-lossless-color-to-jpeg-baseline",
            of(LOSSLESS, BASELINE, color, 0, 0),
            color_stream,
        ),
        (
            "jpeg-lossless-sv1-to-native",
            of(LOSSLESS_SV1, EXPLICIT, SIGNED12, 2, REPEATED),
            encoded(LOSSLESS_SV1, SIGNED12),
        ),
        (
            "jpeg-ls-lossless-to-jpeg-lossless-sv1",
            of(LS_LOSSLESS, LOSSLESS_SV1, ls_deep, 2, REPEATED | ICON),
            ls_deep_stream,
        ),
        (
            "jpeg-ls-near-lossless-color-to-native",
            of(LS_NEAR_LOSSLESS, EXPLICIT, ls_near, 0, UNREAD),
            ls_near_stream,
        ),
    ];
    let of_jpeg2000 = [
        (
            "gray-12-signed",
            "to-jpeg-lossless-sv1",
            LOSSLESS_SV1,
            2,
            REPEATED | ICON,
        ),
        (
            "color-irreversible-transformed",
            "to-native",
            EXPLICIT,
            2,
            REPEATED,
        ),
        ("color-transformed", "to-jpeg-baseline", BASELINE, 0, UNREAD),
    ];
    let of_jxl = [
        ("gray-8", "to-jpeg-ls-lossless", LS_LOSSLESS, 2, REPEATED),
        ("all-signed-5", "to-native", EXPLICIT, 2, REPEATED | ICON),
        ("rgb-8-xyb", "to-jpeg-baseline", BASELINE, 0, UNREAD),
        ("jpeg-color-4-2-0-restarts", "to-native", EXPLICIT, 0, 0),
    ];
    let (j2k_streams, jxl_streams) = (jpeg2000s(), jpeg_xls());
    let of_jpeg2000 = of_jpeg2000.map(|image| ("jpeg2000", &j2k_streams, image));
    let of_jxl = of_jxl.map(|image| ("jpegxl", &jxl_streams, image));
    let of_codestreams = of_jpeg2000.into_iter().chain(of_jxl).flat_map(
        |(codec, codestreams, (name, target, to, frames, flags))| {
            let found = codestreams.iter().filter(move |found| found.0 == name);
            found.map(move |(_, uid, image, stream)| {
                let mut stream = stream.clone();
                if !stream.len().is_multiple_of(2) {
                    stream.push(0);
                }
                let name = format!("{codec}-{name}-{target}");
                (name, of(compressed(uid), to, *image, frames, flags), stream)
            })
        },
    );
    let inputs = inputs.map(|(name, input, pixel_data)| (name.to_owned(), input, pixel_data));
    let inputs = inputs.into_iter().chain(of_codestreams);
    let seeds = inputs.map(|(name, input, pixel_data)| {
        let input = transcode::Input {
            pixel_data: &pixel_data,
            ..input
        };
        (format!("{name}.bin"), input.to_bytes())
    });
    seeds.collect()
}

/// The seeds of the target `encapsulate` beside those of `fuzz/seeds-jpeg/`: JPEG files with the
/// segments that cameras and other programs write.
pub(crate) fn encapsulate_seeds() -> Vec<Seed> {
    const JFIF: &[u8] = b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0";
    const FULL: [(usize, usize); 3] = [(1, 1); 3];
    const S420: [(usize, usize); 3] = [(2, 2), (1, 1), (1, 1)];
    let with = |stream: &[u8], segments: &[(u8, &[u8])]| {
        let segments = segments.iter().map(|(code, bytes)| segment(*code, bytes));
        let segments: Vec<Vec<u8>> = segments.collect();
        [&stream[..2], &segments.concat(), &stream[2..]].concat()
    };
    let color = waves(8, (21, 18), &S420).encode();
    let full = waves(8, (9, 9), &FULL).encode();
    let gray = waves(8, (18, 11), &[(1, 1)]).encode();
    let lossless = {
        let plane = |factor: usize| {
            let samples = (0..24).map(|at| u16::try_from(at * at * factor % 256).unwrap());
            samples.collect()
        };
        Encoder::new(8, 6, 4, vec![plane(3), plane(5), plane(7)]).encode()
    };
    // The one entry of the first directory is Orientation (0112), a SHORT.
    let big = b"Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
    let little = b"Exif\0\0II\x2A\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x08\0\0\0\0\0\0\0";
    let thumbnail = [&JFIF[..12], &[2, 1], &[9; 6]].concat();
    let not_square = b"JFIF\0\x01\x02\0\0\x04\0\x03\0\0";
    let longer = [JFIF, b"text"].concat();
    let adobe = |transform: u8| [&b"Adobe\0\x64\0\0\0\0"[..], &[transform]].concat();
    let icc = |number: u8| [b"ICC_PROFILE\0", &[number, 2][..], &[number; 24]].concat();
    let seeds = [
        (
            "jfif-exif-big-endian-comment",
            with(&color, &[(0xE0, JFIF), (0xE1, big), (0xFE, b"a comment")]),
        ),
        (
            "exif-little-endian-gray",
            with(&gray, &[(0xE1, little), (0xE0, not_square)]),
        ),
        ("adobe-rgb", with(&full, &[(0xEE, &adobe(0))])),
        (
            "adobe-ycbcr-longer",
            with(&full, &[(0xEE, &[&adobe(1)[..], b"text"].concat())]),
        ),
        (
            "icc-profile-in-two-parts",
            with(
                &color,
                &[(0xE2, &icc(1)), (0xE2, &icc(2)), (0xE2, b"MPF\0of no use")],
            ),
        ),
        (
            "jfif-thumbnails",
            with(
                &color,
                &[
                    (0xE0, &thumbnail),
                    (0xE0, b"JFXX\0\x13\x01\x01\x01\x02\x03"),
                ],
            ),
        ),
        (
            "jfif-longer-than-it-has-to-be",
            with(&color, &[(0xE0, &longer), (0xED, b"Photoshop 3.0\0")]),
        ),
        (
            "bytes-after-the-end",
            [&with(&gray, &[(0xE0, JFIF)])[..], &gray].concat(),
        ),
        (
            "lossless-jfif-comments",
            with(
                &lossless,
                &[(0xFE, b"one"), (0xE0, JFIF), (0xFE, b"another")],
            ),
        ),
    ];
    let seeds = seeds.map(|(name, bytes)| (format!("{name}.jpg"), bytes));
    seeds.into()
}
