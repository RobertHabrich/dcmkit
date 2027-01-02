//! `dcmkit conv` to and from compressed transfer syntaxes: lossless targets that decode back to the
//! same samples, the lossy one and what it asks for and says (PS3.3 §C.7.6.1.1.5), compressed input,
//! the frames that stay, and the targets that cannot be written, which leave no file behind.
//!
//! What a result holds is stated here from the standard where it can be: RLE's segment header
//! (PS3.5 Annex G.2), the JPEG markers (ITU-T T.81), the attribute values of §C.7.6.1.1.5. Samples
//! are decoded with the library, which is what the tool's output is read with.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dcmkit::codecs::Transcoder;
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{TransferSyntax, deflate};
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};

const ORIGINAL_UID: &str = "2.25.70100000000000000000000000000001";

/// Runs the built `dcmkit conv` with `args`, then the two files.
fn conv(args: &[&str], input: &Path, output: &Path) -> Output {
    let mut all: Vec<&OsStr> = vec!["conv".as_ref()];
    all.extend(args.iter().map(OsStr::new));
    all.extend([input.as_os_str(), output.as_os_str()]);
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(&all)
        .output()
        .expect("runs dcmkit conv")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A path for `name` in the tests' scratch directory, with nothing there yet.
fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("conv-compressed-{name}"));
    if path.exists() {
        std::fs::remove_file(&path).expect("clears the scratch path");
    }
    path
}

/// The samples of the image: a ramp with noise from a fixed generator, so that quality matters.
fn samples(len: usize, max: u32) -> Vec<u32> {
    let mut state = 0x2545_F491_u32;
    (0..len)
        .map(|index| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let ramp =
                u32::try_from(index).expect("small") * max / u32::try_from(len).expect("small");
            (ramp + (state >> 24) % (max / 8 + 1)).min(max)
        })
        .collect()
}

/// An image data set: `samples_per_pixel` 1 (MONOCHROME2) or 3 (RGB), 8 or 16 bits, 64 by 64.
fn image(bits: u16, samples_per_pixel: u16) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_str(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .unwrap();
    set.set_str(tags::SOP_INSTANCE_UID, ORIGINAL_UID).unwrap();
    set.set_strs(tags::IMAGE_TYPE, &["ORIGINAL", "PRIMARY"])
        .unwrap();
    set.set_str(tags::PATIENT_NAME, "DOE^JOHN").unwrap();
    set.set_u16s(tags::SAMPLES_PER_PIXEL, &[samples_per_pixel])
        .unwrap();
    let photometric = if samples_per_pixel == 3 {
        "RGB"
    } else {
        "MONOCHROME2"
    };
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, photometric)
        .unwrap();
    if samples_per_pixel == 3 {
        set.set_u16s(tags::PLANAR_CONFIGURATION, &[0]).unwrap();
    }
    set.set_u16s(tags::ROWS, &[64]).unwrap();
    set.set_u16s(tags::COLUMNS, &[64]).unwrap();
    set.set_u16s(tags::BITS_ALLOCATED, &[bits]).unwrap();
    set.set_u16s(tags::BITS_STORED, &[bits.min(12)]).unwrap();
    set.set_u16s(tags::HIGH_BIT, &[bits.min(12) - 1]).unwrap();
    set.set_u16s(tags::PIXEL_REPRESENTATION, &[0]).unwrap();
    let max = (1_u32 << bits.min(12)) - 1;
    let values = samples(64 * 64 * usize::from(samples_per_pixel), max);
    let bytes: Vec<u8> = if bits == 8 {
        values
            .iter()
            .map(|&value| u8::try_from(value).unwrap())
            .collect()
    } else {
        values
            .iter()
            .flat_map(|&value| u16::try_from(value).unwrap().to_le_bytes())
            .collect()
    };
    let vr = if bits == 8 { Vr::Ob } else { Vr::Ow };
    set.insert(DataElement::bytes(tags::PIXEL_DATA, vr, bytes));
    set
}

/// Writes `set` as a Part-10 file in `syntax` at the scratch path `name`.
fn fixture(name: &str, set: Dataset<'static>, syntax: TransferSyntax) -> PathBuf {
    let path = scratch(name);
    let file = DicomFile::new(FileMeta::default(), set);
    let bytes = write_file(&file, syntax, WriteOptions::new())
        .expect("writes the fixture")
        .bytes;
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

fn explicit() -> TransferSyntax {
    TransferSyntax::ExplicitVrLittleEndian
}

fn syntax(uid: &str) -> TransferSyntax {
    TransferSyntax::from_uid(uid).expect("a transfer syntax of the library")
}

/// The native pixel data of `file`, as the library decodes it.
fn native(file: &DicomFile<'_>) -> Vec<u8> {
    let converted = Transcoder::default()
        .transcode(file, explicit())
        .expect("decodes");
    let file = read_file(&converted.bytes).expect("reads back");
    file.dataset
        .get(tags::PIXEL_DATA)
        .and_then(DataElement::value_bytes)
        .expect("native Pixel Data")
        .to_vec()
}

/// The text values of `tag` in `dataset`.
fn text(dataset: &Dataset<'_>, tag: dcmkit::core::Tag) -> Vec<String> {
    dataset
        .get(tag)
        .unwrap_or_else(|| panic!("{tag} is there"))
        .strings()
        .expect("text")
        .iter()
        .map(|value| value.trim().to_owned())
        .collect()
}

/// The fragments of the Pixel Data of `file`, which is encapsulated.
fn fragments(file: &DicomFile<'_>) -> Vec<Vec<u8>> {
    file.dataset
        .get(tags::PIXEL_DATA)
        .and_then(DataElement::encapsulated)
        .map(|pixels: &EncapsulatedPixelData<'_>| {
            pixels.fragments.iter().map(|part| part.to_vec()).collect()
        })
        .expect("encapsulated Pixel Data")
}

fn read_back(bytes: &[u8]) -> DicomFile<'_> {
    read_file(bytes).expect("reads the output")
}

#[test]
fn lossless_targets_decode_to_the_same_samples_and_keep_the_uid() {
    // Covers: REQ-TOOL-0003
    for (bits, per_pixel) in [(8, 1), (16, 1), (8, 3)] {
        let set = image(bits, per_pixel);
        let original = set
            .get(tags::PIXEL_DATA)
            .unwrap()
            .value_bytes()
            .unwrap()
            .to_vec();
        let input = fixture(&format!("lossless-in-{bits}-{per_pixel}"), set, explicit());
        for (name, uid) in [
            ("RLELossless", uids::RLE_LOSSLESS),
            ("JPEGLossless", uids::JPEG_LOSSLESS),
            ("JPEGLosslessSV1", uids::JPEG_LOSSLESS_SV1),
            ("JPEGLSLossless", uids::JPEGLS_LOSSLESS),
            ("JPEG2000Lossless", uids::JPEG2000_LOSSLESS),
            (
                "EncapsulatedUncompressedExplicitVRLittleEndian",
                uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
            ),
        ] {
            let out = scratch(&format!("lossless-out-{bits}-{per_pixel}-{name}"));
            let output = conv(&["--ts", name], &input, &out);
            assert!(output.status.success(), "{name}: {output:?}");
            assert_eq!(stderr(&output), "", "{name}: nothing to report");

            let bytes = std::fs::read(&out).expect("written");
            let file = read_back(&bytes);
            assert_eq!(file.meta.transfer_syntax(), Some(syntax(uid)), "{name}");
            // The same image: bit-exact samples, the same instance, no loss marked (PS3.3
            // §C.7.6.1.1.5).
            assert_eq!(
                native(&file),
                original,
                "{name} {bits} bits {per_pixel} samples"
            );
            assert_eq!(text(&file.dataset, tags::SOP_INSTANCE_UID), [ORIGINAL_UID]);
            assert_eq!(
                text(&file.dataset, tags::IMAGE_TYPE),
                ["ORIGINAL", "PRIMARY"]
            );
            assert!(file.dataset.get(tags::LOSSY_IMAGE_COMPRESSION).is_none());
            // Part 10 requires the Media Storage SOP Instance UID to be that of the data set.
            assert_eq!(
                file.meta
                    .elements()
                    .get(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)
                    .map(|e| { e.strings().unwrap()[0].trim().to_owned() }),
                Some(ORIGINAL_UID.to_owned())
            );
        }
    }
}

#[test]
fn the_encodings_are_those_of_the_standard() {
    // Covers: REQ-TOOL-0003
    let input = fixture("shape-in", image(8, 1), explicit());

    // RLE: 64 bytes of header, whose first value is the number of segments, 1 for 8-bit gray
    // samples, and whose second is the offset of the first, 64 (PS3.5 Annex G.2).
    let out = scratch("shape-rle");
    assert!(
        conv(&["--ts", "RLELossless"], &input, &out)
            .status
            .success()
    );
    let bytes = std::fs::read(&out).unwrap();
    let file = read_back(&bytes);
    let parts = fragments(&file);
    assert_eq!(parts.len(), 1, "one fragment for the one frame");
    assert_eq!(parts[0][..8], [1, 0, 0, 0, 64, 0, 0, 0]);

    // JPEG Lossless: a codestream from SOI to EOI, whose frame header is SOF3 (T.81 Table B.1).
    let out = scratch("shape-jpeg-lossless");
    assert!(
        conv(&["--ts", "JPEGLossless"], &input, &out)
            .status
            .success()
    );
    let bytes = std::fs::read(&out).unwrap();
    let parts = fragments(&read_back(&bytes));
    assert_eq!(parts[0][..2], [0xFF, 0xD8]);
    assert!(parts[0].windows(2).any(|marker| marker == [0xFF, 0xC3]));
    assert_eq!(parts[0][parts[0].len() - 2..], [0xFF, 0xD9]);

    // JPEG-LS: the same, but for the frame header SOF55 (T.87 §C.1.1).
    let out = scratch("shape-jpeg-ls");
    assert!(
        conv(&["--ts", "JPEGLSLossless"], &input, &out)
            .status
            .success()
    );
    let bytes = std::fs::read(&out).unwrap();
    let parts = fragments(&read_back(&bytes));
    assert_eq!(parts.len(), 1, "one fragment for the one frame");
    assert_eq!(parts[0][..4], [0xFF, 0xD8, 0xFF, 0xF7]);

    // JPEG 2000: a codestream that starts with SOC and SIZ and ends with EOC (T.800 §A.3), without a JP2
    // file around it. Its Photometric Interpretation says that the colors are transformed (PS3.5 §8.2.4).
    let color = fixture("shape-color-in", image(8, 3), explicit());
    let out = scratch("shape-jpeg-2000");
    let output = conv(&["--ts", "JPEG2000Lossless"], &color, &out);
    assert!(output.status.success(), "{output:?}");
    let bytes = std::fs::read(&out).unwrap();
    let file = read_back(&bytes);
    let parts = fragments(&file);
    assert_eq!(parts.len(), 1, "one fragment for the one frame");
    assert_eq!(parts[0][..4], [0xFF, 0x4F, 0xFF, 0x51]);
    let end = parts[0].strip_suffix(&[0]).unwrap_or(&parts[0]);
    assert!(end.ends_with(&[0xFF, 0xD9]));
    let interpretation = text(&file.dataset, tags::PHOTOMETRIC_INTERPRETATION);
    assert_eq!(interpretation, ["YBR_RCT"]);

    // Encapsulated Uncompressed: the native frame as it is (PS3.5 Annex A.4).
    let out = scratch("shape-encapsulated");
    let name = "EncapsulatedUncompressedExplicitVRLittleEndian";
    assert!(conv(&["--ts", name], &input, &out).status.success());
    let bytes = std::fs::read(&out).unwrap();
    let parts = fragments(&read_back(&bytes));
    let original = image(8, 1);
    let native_bytes = original
        .get(tags::PIXEL_DATA)
        .unwrap()
        .value_bytes()
        .unwrap();
    assert_eq!(parts, [native_bytes.to_vec()]);
}

#[test]
fn a_lossy_target_needs_allow_lossy_and_nothing_is_written_without_it() {
    // Covers: REQ-TOOL-0003
    let input = fixture("gate-in", image(8, 1), explicit());
    let out = scratch("gate-out");
    let output = conv(&["--ts", "JPEGBaseline8Bit"], &input, &out);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let message = stderr(&output);
    assert!(message.contains("lossy"), "{message}");
    assert!(message.contains("--allow-lossy"), "{message}");
    assert!(message.contains("JPEGBaseline8Bit"), "{message}");
    assert!(!out.exists(), "nothing written");
    // The refusal does not depend on the order of the options, nor on the quality.
    let output = conv(
        &["--jpeg-quality", "50", "--ts=JPEGBaseline8Bit"],
        &input,
        &out,
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(!out.exists());
}

#[test]
fn a_loss_that_is_not_allowed_is_told_before_anything_else_that_is_wrong() {
    // Covers: REQ-TOOL-0003
    let mut without = image(8, 1);
    without.remove(tags::PIXEL_DATA);
    let mut damaged = image(8, 1);
    damaged.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(Vec::new(), [vec![1, 0, 0, 0]]),
    ));
    // Each of these fails with --allow-lossy too, for a reason and with a status of its own.
    for (name, set, syntax, status) in [
        ("without", without, explicit(), 2),
        ("too-wide", image(16, 1), explicit(), 2),
        ("damaged", damaged, syntax(uids::RLE_LOSSLESS), 1),
    ] {
        let input = fixture(&format!("first-{name}"), set, syntax);
        let out = scratch(&format!("first-out-{name}"));
        let output = conv(&["--ts", "JPEGBaseline8Bit"], &input, &out);
        assert_eq!(output.status.code(), Some(2), "{name}: {output:?}");
        let expected = format!(
            "dcmkit conv: cannot convert {}: JPEGBaseline8Bit ({}) is a lossy \
             transfer syntax: the image would not be the same, and would be a new instance (PS3.3 \
             §C.7.6.1.1.5); --allow-lossy converts to it anyway\n",
            input.display(),
            uids::JPEG_BASELINE8_BIT
        );
        assert_eq!(stderr(&output), expected, "{name}");

        let output = conv(&["--ts", "JPEGBaseline8Bit", "--allow-lossy"], &input, &out);
        assert_eq!(output.status.code(), Some(status), "{name}: {output:?}");
        assert!(!stderr(&output).contains("lossy"), "{name}: {output:?}");
        assert!(!out.exists(), "{name}: nothing written");
    }
}

#[test]
fn a_lossy_result_is_a_new_instance_that_says_so() {
    // Covers: REQ-TOOL-0003
    let set = image(8, 1);
    let original = set
        .get(tags::PIXEL_DATA)
        .unwrap()
        .value_bytes()
        .unwrap()
        .to_vec();
    let input = fixture("lossy-in", set, explicit());
    let out = scratch("lossy-out");
    let output = conv(
        &[
            "--ts",
            "JPEGBaseline8Bit",
            "--allow-lossy",
            "--jpeg-quality",
            "95",
        ],
        &input,
        &out,
    );
    assert!(output.status.success(), "{output:?}");

    let bytes = std::fs::read(&out).unwrap();
    let file = read_back(&bytes);
    assert_eq!(
        file.meta.transfer_syntax(),
        Some(syntax(uids::JPEG_BASELINE8_BIT))
    );
    // PS3.3 §C.7.6.1.1.5: lossy compressed, so Lossy Image Compression 01, with the ratio and
    // the method (ISO 10918-1), DERIVED, and an instance of its own.
    assert_eq!(text(&file.dataset, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
    assert_eq!(
        text(&file.dataset, tags::LOSSY_IMAGE_COMPRESSION_METHOD),
        ["ISO_10918_1"]
    );
    assert_eq!(
        text(&file.dataset, tags::LOSSY_IMAGE_COMPRESSION_RATIO).len(),
        1
    );
    assert_eq!(
        text(&file.dataset, tags::IMAGE_TYPE),
        ["DERIVED", "PRIMARY"]
    );
    let new = text(&file.dataset, tags::SOP_INSTANCE_UID).remove(0);
    assert_ne!(new, ORIGINAL_UID);
    assert_eq!(
        file.meta
            .elements()
            .get(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)
            .map(|e| e.strings().unwrap()[0].trim().to_owned()),
        Some(new.clone()),
        "the File Meta Information names the new instance"
    );
    // The original is named in Source Image Sequence.
    let source = file
        .dataset
        .item(tags::SOURCE_IMAGE_SEQUENCE, 0)
        .expect("names the original");
    assert_eq!(
        text(source, tags::REFERENCED_SOP_INSTANCE_UID),
        [ORIGINAL_UID]
    );

    // stderr tells both UIDs.
    let message = stderr(&output);
    assert!(message.contains(&new), "{message}");
    assert!(message.contains(ORIGINAL_UID), "{message}");

    // A JPEG codestream (SOI ... SOF0 ... EOI; T.81 Table B.1), close to what it was made from.
    let parts = fragments(&file);
    assert_eq!(parts[0][..2], [0xFF, 0xD8]);
    assert!(parts[0].windows(2).any(|marker| marker == [0xFF, 0xC0]));
    let decoded = native(&file);
    assert_eq!(decoded.len(), original.len());
    let error: u64 = decoded
        .iter()
        .zip(&original)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    assert!(
        error < 8 * original.len() as u64,
        "mean error {} at quality 95",
        error / original.len() as u64
    );
}

#[test]
fn lossy_uid_keep_keeps_the_uid_and_says_so() {
    // Covers: REQ-TOOL-0003
    let input = fixture("keep-in", image(8, 1), explicit());
    let out = scratch("keep-out");
    let output = conv(
        &[
            "--ts",
            "JPEGBaseline8Bit",
            "--allow-lossy",
            "--lossy-uid",
            "keep",
        ],
        &input,
        &out,
    );
    assert!(output.status.success(), "{output:?}");
    let bytes = std::fs::read(&out).unwrap();
    let file = read_back(&bytes);
    assert_eq!(text(&file.dataset, tags::SOP_INSTANCE_UID), [ORIGINAL_UID]);
    // All else still says it was compressed with a loss.
    assert_eq!(text(&file.dataset, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
    assert_eq!(text(&file.dataset, tags::IMAGE_TYPE)[0], "DERIVED");
    let message = stderr(&output);
    assert!(message.contains("kept"), "{message}");
    assert!(message.contains("departs"), "{message}");

    // `new` is the default and says what the absence of the option does.
    let default = scratch("keep-new-out");
    let output = conv(
        &[
            "--ts",
            "JPEGBaseline8Bit",
            "--allow-lossy",
            "--lossy-uid=new",
        ],
        &input,
        &default,
    );
    assert!(output.status.success(), "{output:?}");
    let bytes = std::fs::read(&default).unwrap();
    assert_ne!(
        text(&read_back(&bytes).dataset, tags::SOP_INSTANCE_UID),
        [ORIGINAL_UID]
    );
}

#[test]
fn the_jpeg_quality_changes_the_size() {
    // Covers: REQ-TOOL-0003
    let input = fixture("quality-in", image(8, 1), explicit());
    let size = |quality: &str| {
        let out = scratch(&format!("quality-out-{quality}"));
        let output = conv(
            &[
                "--ts",
                "JPEGBaseline8Bit",
                "--allow-lossy",
                "--jpeg-quality",
                quality,
            ],
            &input,
            &out,
        );
        assert!(output.status.success(), "{quality}: {output:?}");
        let bytes = std::fs::read(&out).unwrap();
        fragments(&read_back(&bytes))[0].len()
    };
    let (low, high) = (size("10"), size("95"));
    assert!(low < high, "{low} < {high}");
}

#[test]
fn the_options_without_a_lossy_conversion_have_no_effect() {
    // Covers: REQ-TOOL-0003
    let input = fixture("noeffect-in", image(8, 1), explicit());
    let plain = scratch("noeffect-plain");
    assert!(
        conv(&["--ts", "RLELossless"], &input, &plain)
            .status
            .success()
    );
    let with = scratch("noeffect-with");
    let output = conv(
        &[
            "--ts",
            "RLELossless",
            "--jpeg-quality",
            "20",
            "--allow-lossy",
            "--lossy-uid",
            "keep",
        ],
        &input,
        &with,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stderr(&output), "");
    assert_eq!(
        std::fs::read(&plain).unwrap(),
        std::fs::read(&with).unwrap()
    );
}

/// A JPEG Baseline file made by the tool, and its output path for later steps.
fn baseline(name: &str) -> PathBuf {
    let input = fixture(&format!("{name}-src"), image(8, 1), explicit());
    let out = scratch(&format!("{name}-baseline"));
    let output = conv(&["--ts", "JPEGBaseline8Bit", "--allow-lossy"], &input, &out);
    assert!(output.status.success(), "{output:?}");
    out
}

#[test]
fn compressed_input_is_decoded_for_an_uncompressed_target() {
    // Covers: REQ-TOOL-0003
    let set = image(16, 1);
    let original = set
        .get(tags::PIXEL_DATA)
        .unwrap()
        .value_bytes()
        .unwrap()
        .to_vec();
    let input = fixture("decode-in", set, explicit());
    let rle = scratch("decode-rle");
    assert!(
        conv(&["--ts", "RLELossless"], &input, &rle)
            .status
            .success()
    );
    for (name, target) in [
        (
            "ExplicitVRLittleEndian",
            TransferSyntax::ExplicitVrLittleEndian,
        ),
        (
            "ImplicitVRLittleEndian",
            TransferSyntax::ImplicitVrLittleEndian,
        ),
        (
            "DeflatedExplicitVRLittleEndian",
            TransferSyntax::DeflatedExplicitVrLittleEndian,
        ),
    ] {
        let out = scratch(&format!("decode-out-{name}"));
        let output = conv(&["--ts", name], &rle, &out);
        assert!(output.status.success(), "{name}: {output:?}");
        let bytes = std::fs::read(&out).unwrap();
        let file = read_back(&bytes);
        assert_eq!(file.meta.transfer_syntax(), Some(target));
        let pixels = file.dataset.get(tags::PIXEL_DATA).unwrap();
        assert_eq!(pixels.value_bytes(), Some(&original[..]), "{name}");
        assert_eq!(text(&file.dataset, tags::SOP_INSTANCE_UID), [ORIGINAL_UID]);
    }
}

#[test]
fn the_transfer_syntax_it_has_keeps_the_frames_and_the_uid() {
    // Covers: REQ-TOOL-0003
    let source = baseline("same");
    let source_bytes = std::fs::read(&source).unwrap();
    let source_file = read_back(&source_bytes);
    let new_uid = text(&source_file.dataset, tags::SOP_INSTANCE_UID);

    // No --ts, and the same one named: the frames stay byte for byte, with no --allow-lossy, and
    // with the UID the source has. --jpeg-quality has no effect there, which a note says.
    for args in [
        &[][..],
        &["--ts", "JPEGBaseline8Bit"],
        &["--jpeg-quality", "20"],
    ] {
        let out = scratch("same-out");
        let output = conv(args, &source, &out);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let bytes = std::fs::read(&out).unwrap();
        let file = read_back(&bytes);
        assert_eq!(fragments(&file), fragments(&source_file), "{args:?}");
        assert_eq!(text(&file.dataset, tags::SOP_INSTANCE_UID), new_uid);
        assert_eq!(text(&file.dataset, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
        let message = stderr(&output);
        if args.contains(&"--jpeg-quality") {
            assert!(
                message.contains("--jpeg-quality has no effect"),
                "{message}"
            );
        } else {
            assert_eq!(message, "", "{args:?}");
        }
        let _ = std::fs::remove_file(&out);
    }
}

#[test]
fn a_lossy_source_goes_to_a_lossless_target_without_a_gate_or_a_new_uid() {
    // Covers: REQ-TOOL-0003
    let source = baseline("lossy-to-lossless");
    let source_bytes = std::fs::read(&source).unwrap();
    let source_file = read_back(&source_bytes);
    let decoded = native(&source_file);
    let uid = text(&source_file.dataset, tags::SOP_INSTANCE_UID);

    for (name, target) in [
        ("RLELossless", uids::RLE_LOSSLESS),
        ("ExplicitVRLittleEndian", uids::EXPLICIT_VR_LITTLE_ENDIAN),
    ] {
        let out = scratch(&format!("lossy-to-lossless-{name}"));
        let output = conv(&["--ts", name], &source, &out);
        assert!(output.status.success(), "{name}: {output:?}");
        let bytes = std::fs::read(&out).unwrap();
        let file = read_back(&bytes);
        assert_eq!(file.meta.transfer_syntax(), Some(syntax(target)));
        // Decoded exactly: no loss is added, the instance stays, and so does the mark.
        assert_eq!(native(&file), decoded, "{name}");
        assert_eq!(text(&file.dataset, tags::SOP_INSTANCE_UID), uid);
        assert_eq!(text(&file.dataset, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
    }
}

#[test]
fn a_deflated_frame_goes_to_the_other_transfer_syntaxes() {
    // Covers: REQ-TOOL-0003, REQ-CODEC-0010
    // One deflate stream for the frame (PS3.5 Annex A.4.13), padded to an even length.
    let mut set = image(16, 1);
    let bytes = std::fs::read(fixture("deflated-frame-native", set.clone(), explicit())).unwrap();
    let original = native(&read_back(&bytes));
    let mut stream = deflate(&original);
    if !stream.len().is_multiple_of(2) {
        stream.push(0);
    }
    set.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(Vec::new(), [stream]),
    ));
    let source = fixture(
        "deflated-frame-in",
        set,
        syntax(uids::DEFLATED_IMAGE_FRAME_COMPRESSION),
    );
    for (name, target) in [
        ("ExplicitVRLittleEndian", uids::EXPLICIT_VR_LITTLE_ENDIAN),
        ("RLELossless", uids::RLE_LOSSLESS),
        ("JPEGLSLossless", uids::JPEGLS_LOSSLESS),
        ("JPEG2000Lossless", uids::JPEG2000_LOSSLESS),
    ] {
        let out = scratch(&format!("deflated-frame-{name}"));
        let output = conv(&["--ts", name], &source, &out);
        assert!(output.status.success(), "{name}: {output:?}");
        assert_eq!(stderr(&output), "", "{name}");
        let bytes = std::fs::read(&out).unwrap();
        let file = read_back(&bytes);
        assert_eq!(file.meta.transfer_syntax(), Some(syntax(target)));
        assert_eq!(native(&file), original, "{name}");
        assert_eq!(text(&file.dataset, tags::SOP_INSTANCE_UID), [ORIGINAL_UID]);
        assert_eq!(file.dataset.get(tags::LOSSY_IMAGE_COMPRESSION), None);
    }
}

#[test]
fn a_second_loss_needs_allow_lossy_too() {
    // Covers: REQ-TOOL-0003
    // A JPEG Extended source: the same codestream under the transfer syntax that PS3.5 Table
    // A.4-1 gives to Process 2 and 4, which Process 1 is one of.
    let source = baseline("second-loss");
    let bytes = std::fs::read(&source).unwrap();
    let file = read_back(&bytes);
    let mut dataset = file.dataset.clone();
    let pixels = fragments(&file);
    dataset.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(Vec::new(), pixels),
    ));
    let extended = syntax(uids::JPEG_EXTENDED12_BIT);
    let input = scratch("second-loss-extended");
    let written = write_file(
        &DicomFile::new(FileMeta::default(), dataset),
        extended,
        WriteOptions::new(),
    )
    .expect("writes the fixture")
    .bytes;
    std::fs::write(&input, written).unwrap();

    let out = scratch("second-loss-out");
    let output = conv(&["--ts", "JPEGBaseline8Bit"], &input, &out);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(stderr(&output).contains("--allow-lossy"));
    assert!(!out.exists());

    let output = conv(&["--ts", "JPEGBaseline8Bit", "--allow-lossy"], &input, &out);
    assert!(output.status.success(), "{output:?}");
    let bytes = std::fs::read(&out).unwrap();
    let converted = read_back(&bytes);
    assert_eq!(
        converted.meta.transfer_syntax(),
        Some(syntax(uids::JPEG_BASELINE8_BIT))
    );
    assert_ne!(
        text(&converted.dataset, tags::SOP_INSTANCE_UID),
        text(&file.dataset, tags::SOP_INSTANCE_UID)
    );
}

/// The codec behind a feature of the library, which the command always has.
#[test]
fn a_jpeg_2000_image_is_decoded() {
    // Covers: REQ-TOOL-0003
    // A seed of the library's fuzz targets: after 10 bytes for the target, the codestream of a
    // reversible image of 6 by 4 pixels. The samples are those it was encoded from.
    let seed = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds-codec");
    let seed = std::fs::read(seed.join("jpeg2000-gray-8.bin")).expect("the seed");
    let mut set = image(8, 1);
    set.set_u16s(tags::ROWS, &[4]).unwrap();
    set.set_u16s(tags::COLUMNS, &[6]).unwrap();
    let pixels = EncapsulatedPixelData::new(vec![], [seed[10..].to_vec()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let input = fixture("jpeg2000-in", set, syntax(uids::JPEG2000_LOSSLESS));
    let out = scratch("jpeg2000-out");
    let output = conv(&["--ts", "ExplicitVRLittleEndian"], &input, &out);
    assert!(output.status.success(), "{output:?}");
    let bytes = std::fs::read(&out).unwrap();
    let pixels =
        (0..4_u8).flat_map(|y| (0..6_u8).map(move |x| x * y + x * 5 + if x > y { 128 } else { 0 }));
    let file = read_back(&bytes);
    let value = file.dataset.get(tags::PIXEL_DATA).unwrap().value_bytes();
    assert_eq!(value, Some(&pixels.collect::<Vec<_>>()[..]));
}

/// Images in JPEG XL that the library's tests have, which were computed (`make.py` beside them).
#[test]
fn jpeg_xl_is_read_and_its_loss_is_stated() {
    // Covers: REQ-TOOL-0003, REQ-CODEC-0009
    let files = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/dcmkit/tests/integration/codecs/jpeg_xl_files");
    for (name, uid, lossless) in [
        ("gray-8", uids::JPEGXL_LOSSLESS, true),
        ("gray-8-xyb", uids::JPEGXL, false),
    ] {
        let mut set = image(8, 1);
        set.set_u16s(tags::ROWS, &[18]).unwrap();
        set.set_u16s(tags::COLUMNS, &[24]).unwrap();
        let stream = std::fs::read(files.join(name).with_extension("jxl")).unwrap();
        let pixels = EncapsulatedPixelData::new(vec![], vec![stream]);
        set.insert(DataElement::encapsulated_pixel_data(pixels));
        let input = fixture(&format!("{name}-jxl-in"), set, syntax(uid));
        let out = scratch(&format!("{name}-jxl-out"));
        let output = conv(&["--ts", "ExplicitVRLittleEndian"], &input, &out);
        assert!(output.status.success(), "{output:?}");
        let bytes = std::fs::read(&out).unwrap();
        let file = read_back(&bytes);
        let value = file.dataset.get(tags::PIXEL_DATA).unwrap().value_bytes();
        let value = value.unwrap();
        assert_eq!(value.len(), 18 * 24);
        if lossless {
            let pixels = (0..18_u32).flat_map(|y| (0..24_u32).map(move |x| (x, y)));
            let expected: Vec<u8> = pixels
                .map(|(x, y)| (x * x * 2311 + y * y * 1409 + x * y * 977 + 77) % 256)
                .map(|sample| u8::try_from(sample).unwrap())
                .collect();
            assert_eq!(value, expected);
            assert!(file.dataset.get(tags::LOSSY_IMAGE_COMPRESSION).is_none());
        } else {
            assert_eq!(text(&file.dataset, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
            let method = text(&file.dataset, tags::LOSSY_IMAGE_COMPRESSION_METHOD);
            assert_eq!(method, ["ISO_18181_1"]);
        }
    }
}

#[test]
fn a_target_that_cannot_be_written_is_status_2_with_the_reason_and_no_file() {
    // Covers: REQ-TOOL-0003
    let input = fixture("refuse-in", image(8, 1), explicit());
    let out = scratch("refuse-out");

    // No encoder, though there are decoders: JPEG 2000, JPEG-LS Near-Lossless, JPEG XL and Deflated Image
    // Frame Compression (PS3.6 Table A-1), even with --allow-lossy.
    for name in [
        "JPEG2000",
        "JPEGLSNearLossless",
        "JPEGXL",
        "DeflatedImageFrameCompression",
    ] {
        let output = conv(&["--allow-lossy", "--ts", name], &input, &out);
        assert_eq!(output.status.code(), Some(2), "{name}: {output:?}");
        let message = stderr(&output);
        assert!(message.contains("no encoder"), "{name}: {message}");
        assert!(message.contains(name), "{name}: {message}");
        assert!(!out.exists(), "{name}: nothing written");
    }

    // 16 bits do not fit JPEG Baseline, which has 8-bit samples (PS3.5 Table 8.2.1-1).
    let sixteen = fixture("refuse-16", image(16, 1), explicit());
    let output = conv(
        &["--allow-lossy", "--ts", "JPEGBaseline8Bit"],
        &sixteen,
        &out,
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(stderr(&output).contains("frame 0"), "{}", stderr(&output));
    assert!(!out.exists());

    // Nothing to compress.
    let mut empty = image(8, 1);
    empty.remove(tags::PIXEL_DATA);
    let nothing = fixture("refuse-empty", empty, explicit());
    let output = conv(&["--ts", "RLELossless"], &nothing, &out);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        stderr(&output).contains("no Pixel Data"),
        "{}",
        stderr(&output)
    );
    assert!(!out.exists());
}

#[test]
fn a_file_that_cannot_be_decoded_is_status_1_and_no_file() {
    // Covers: REQ-TOOL-0003
    let mut set = image(8, 1);
    // The Pixel Data of an RLE file that is no RLE: too short for its header (PS3.5 Annex G.2).
    set.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(Vec::new(), [vec![1, 0, 0, 0]]),
    ));
    let input = fixture("damaged-in", set, syntax(uids::RLE_LOSSLESS));
    let out = scratch("damaged-out");
    let output = conv(&["--ts", "ExplicitVRLittleEndian"], &input, &out);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr(&output).starts_with("dcmkit conv: cannot convert"));
    assert!(!out.exists());
}

#[test]
fn quality_and_policy_that_are_not_valid_are_usage_errors() {
    // Covers: REQ-TOOL-0003
    let input = fixture("usage-in", image(8, 1), explicit());
    let out = scratch("usage-out");
    for args in [
        &["--jpeg-quality", "0"][..],
        &["--jpeg-quality", "101"],
        &["--jpeg-quality", "high"],
        &["--jpeg-quality"],
        &["--lossy-uid", "old"],
        &["--lossy-uid"],
    ] {
        let output = conv(args, &input, &out);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(stderr(&output).contains("usage: dcmkit conv"), "{args:?}");
        assert!(!out.exists());
    }
    let help = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(["conv", "--help"])
        .output()
        .expect("runs");
    let help = String::from_utf8_lossy(&help.stdout).into_owned();
    for word in [
        "--jpeg-quality 1-100",
        "--allow-lossy",
        "--lossy-uid new|keep",
        "RLELossless",
    ] {
        assert!(help.contains(word), "{word}: {help}");
    }
}

#[test]
fn a_color_ultrasound_image_gets_the_photometric_interpretation_of_each_target() {
    // Covers: REQ-VAL-0009, REQ-TOOL-0003
    let mut set = image(8, 3);
    set.set_str(tags::SOP_CLASS_UID, uids::ULTRASOUND_IMAGE_STORAGE)
        .unwrap();
    let input = fixture("ultrasound-in", set, explicit());
    let lossy = scratch("ultrasound-JPEGBaseline8Bit");
    // From RGB, and from the JPEG Baseline image made of it first.
    for source in [&input, &lossy] {
        for name in [
            "JPEGBaseline8Bit",
            "JPEGLossless",
            "JPEGLosslessSV1",
            "JPEGLSLossless",
            "JPEG2000Lossless",
            "RLELossless",
            "EncapsulatedUncompressedExplicitVRLittleEndian",
            "ExplicitVRLittleEndian",
        ] {
            let out = if source == &input && name == "JPEGBaseline8Bit" {
                lossy.clone()
            } else {
                scratch(&format!("ultrasound-out-{name}"))
            };
            let output = conv(&["--ts", name, "--allow-lossy"], source, &out);
            assert!(output.status.success(), "{name}: {output:?}");
            let report = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
                .arg("validate")
                .arg(&out)
                .output()
                .expect("runs dcmkit validate");
            let report = String::from_utf8_lossy(&report.stdout).into_owned();
            // The image was looked at: it lacks attributes that its IOD requires.
            assert!(report.contains("V0101"), "{name}: {report}");
            for rule in ["V0210", "V0403", "V0404"] {
                assert!(!report.contains(rule), "{name}: {report}");
            }
        }
    }
}

#[test]
fn bytes_under_an_encapsulated_transfer_syntax_are_refused() {
    // Covers: REQ-TOOL-0003
    // Pixel Data as one run of bytes under RLE Lossless (PS3.5 Annex A.4 requires fragments), which
    // might be compressed: it is not converted as native samples, and no file is written.
    let source = fixture("bytes-under-rle", image(8, 1), syntax(uids::RLE_LOSSLESS));
    let out = scratch("bytes-under-rle-out");
    let output = conv(&["--ts", "ExplicitVRLittleEndian"], &source, &out);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let message = stderr(&output);
    assert!(
        message.contains("one run of bytes under the compressed transfer syntax"),
        "{message}"
    );
    assert!(!out.exists(), "nothing written");
}

#[test]
fn a_source_without_a_decoder_is_status_1_and_no_file() {
    // Covers: REQ-TOOL-0003
    // HTJ2K (PS3.5 Annex A.4.4) and MPEG-2 video (PS3.5 Annex A.4.5) have no decoder, and
    // the target, native Pixel Data, needs one.
    for (name, uid) in [("htj2k", uids::HTJ2K_LOSSLESS), ("mpeg2", uids::MPEG2MPML)] {
        let mut set = image(8, 1);
        set.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(Vec::new(), [vec![0xFF, 0x4F, 0xFF, 0x51]]),
        ));
        let input = fixture(&format!("no-decoder-{name}-in"), set, syntax(uid));
        let out = scratch(&format!("no-decoder-{name}-out"));
        let output = conv(&["--ts", "ExplicitVRLittleEndian"], &input, &out);
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        let message = stderr(&output);
        assert!(
            message.starts_with("dcmkit conv: cannot convert"),
            "{name}: {message}"
        );
        assert!(
            message.contains("no decoder for the transfer syntax"),
            "{name}: {message}"
        );
        assert!(!out.exists(), "{name}: nothing written");
    }
}

#[test]
fn the_same_transfer_syntax_as_source_and_target_keeps_the_frames() {
    // Covers: REQ-TOOL-0003, REQ-CODEC-0010
    // Encapsulated Uncompressed (PS3.5 Annex A.4.11) has an encoder and a decoder; Deflated Image
    // Frame Compression (PS3.5 Annex A.4.13) has a decoder only.
    let mut native_set = image(16, 1);
    let native_bytes =
        std::fs::read(fixture("same-ts-native", native_set.clone(), explicit())).unwrap();
    let original = native(&read_back(&native_bytes));

    let mut deflated = deflate(&original);
    if !deflated.len().is_multiple_of(2) {
        deflated.push(0);
    }
    for (name, uid, frame) in [
        (
            "EncapsulatedUncompressedExplicitVRLittleEndian",
            uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
            original.clone(),
        ),
        (
            "DeflatedImageFrameCompression",
            uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
            deflated,
        ),
    ] {
        native_set.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(Vec::new(), [frame.clone()]),
        ));
        let input = fixture(
            &format!("same-ts-{name}-in"),
            native_set.clone(),
            syntax(uid),
        );
        for args in [&[][..], &["--ts", name]] {
            let out = scratch(&format!("same-ts-{name}-out"));
            let output = conv(args, &input, &out);
            assert!(output.status.success(), "{name} {args:?}: {output:?}");
            let bytes = std::fs::read(&out).unwrap();
            let file = read_back(&bytes);
            assert_eq!(file.meta.transfer_syntax(), Some(syntax(uid)));
            assert_eq!(
                fragments(&file),
                std::slice::from_ref(&frame),
                "{name} {args:?}"
            );
            assert_eq!(native(&file), original, "{name} {args:?}");
            assert_eq!(text(&file.dataset, tags::SOP_INSTANCE_UID), [ORIGINAL_UID]);
            assert_eq!(file.dataset.get(tags::LOSSY_IMAGE_COMPRESSION), None);
        }
    }
}
