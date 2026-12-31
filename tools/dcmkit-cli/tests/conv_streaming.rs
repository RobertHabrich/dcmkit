//! `dcmkit conv` on files longer than it keeps in memory whole: the result is what converting the
//! file read as a whole gives (`Transcoder::transcode`), whatever the target, and a file that cannot
//! be read, or ends early, gives the message and the status it always gave, with no output.
//!
//! The input is read from the file, its larger values left unread until the conversion needs them
//! (`Transcoder::transcode_from`), except where the input cannot seek: then it is read whole first.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output};

use dcmkit::codecs::Transcoder;
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_with, write_file};

/// Runs the built `dcmkit conv` with `args`.
fn conv(args: &[&OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("conv")
        .args(args)
        .output()
        .expect("runs dcmkit conv")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A path for `name` in the tests' scratch directory, with nothing there yet.
fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("conv-streaming-{name}"));
    if path.exists() {
        std::fs::remove_file(&path).expect("clears the scratch path");
    }
    path
}

/// Frames of 512 by 512 8-bit samples: 256 KiB each, so that few of them are longer than the
/// tool leaves unread (1 MiB) and several are.
const FRAMES: usize = 6;

/// An image of [`FRAMES`] frames of noise that compresses a little, in `syntax`.
fn large_file(syntax: TransferSyntax) -> Vec<u8> {
    let mut set = Dataset::new();
    set.set_str(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .unwrap();
    set.set_str(
        tags::SOP_INSTANCE_UID,
        "2.25.93000000000000000000000000000001",
    )
    .unwrap();
    set.set_str(tags::PATIENT_NAME, "DOE^JOHN").unwrap();
    set.set_u16s(tags::SAMPLES_PER_PIXEL, &[1]).unwrap();
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
        .unwrap();
    set.set_str(tags::NUMBER_OF_FRAMES, &FRAMES.to_string())
        .unwrap();
    set.set_u16s(tags::ROWS, &[512]).unwrap();
    set.set_u16s(tags::COLUMNS, &[512]).unwrap();
    set.set_u16s(tags::BITS_ALLOCATED, &[8]).unwrap();
    set.set_u16s(tags::BITS_STORED, &[8]).unwrap();
    set.set_u16s(tags::HIGH_BIT, &[7]).unwrap();
    set.set_u16s(tags::PIXEL_REPRESENTATION, &[0]).unwrap();
    let mut state = 0x2545_F491_u32;
    let pixels: Vec<u8> = (0..FRAMES * 512 * 512)
        .map(|index| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            u8::try_from(((index / 2048) + usize::from(state.to_be_bytes()[0] >> 5)) % 256)
                .expect("below 256")
        })
        .collect();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, pixels));
    let file = DicomFile::new(FileMeta::default(), set);
    write_file(&file, syntax, WriteOptions::new())
        .expect("writes the fixture")
        .bytes
}

/// What converting `bytes` to `to` as a whole gives: what `dcmkit conv` wrote before it streamed.
fn whole(bytes: &[u8], to: Option<TransferSyntax>) -> Vec<u8> {
    let file = read_file(bytes).expect("reads");
    let to = to.or_else(|| file.meta.transfer_syntax()).expect("has one");
    Transcoder::default()
        .transcode(&file, to)
        .expect("converts")
        .bytes
}

fn explicit() -> TransferSyntax {
    TransferSyntax::ExplicitVrLittleEndian
}

#[test]
fn a_file_with_unread_values_converts_as_a_whole_file_does() {
    // Covers: REQ-TOOL-0003
    let rle = TransferSyntax::from_uid(uids::RLE_LOSSLESS).expect("known");
    let sources = [
        explicit(),
        TransferSyntax::DeflatedExplicitVrLittleEndian,
        TransferSyntax::ImplicitVrLittleEndian,
    ];
    for source in sources {
        let bytes = large_file(source);
        let input = scratch("large-in.dcm");
        std::fs::write(&input, &bytes).expect("writes the fixture");
        for (name, to) in [
            (None, None),
            (Some("ExplicitVRLittleEndian"), Some(explicit())),
            (
                Some("ImplicitVRLittleEndian"),
                Some(TransferSyntax::ImplicitVrLittleEndian),
            ),
            (
                Some("DeflatedExplicitVRLittleEndian"),
                Some(TransferSyntax::DeflatedExplicitVrLittleEndian),
            ),
            (Some("RLELossless"), Some(rle)),
        ] {
            let out = scratch("large-out.dcm");
            let mut args: Vec<&OsStr> = Vec::new();
            if let Some(name) = name {
                args.extend(["--ts".as_ref(), OsStr::new(name)]);
            }
            args.extend([input.as_os_str(), out.as_os_str()]);
            let output = conv(&args);
            assert_eq!(
                output.status.code(),
                Some(0),
                "{source:?} to {name:?}: {output:?}"
            );
            assert_eq!(
                std::fs::read(&out).expect("written"),
                whole(&bytes, to),
                "{source:?} to {name:?}"
            );
        }
    }
}

#[test]
fn a_file_converted_onto_itself_is_replaced_by_the_result() {
    // Covers: REQ-TOOL-0003
    let bytes = large_file(explicit());
    let rle = TransferSyntax::from_uid(uids::RLE_LOSSLESS).expect("known");
    let path = scratch("same.dcm");
    std::fs::write(&path, &bytes).expect("writes the fixture");
    let output = conv(&[
        "--ts".as_ref(),
        "RLELossless".as_ref(),
        path.as_os_str(),
        path.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        std::fs::read(&path).expect("written"),
        whole(&bytes, Some(rle))
    );
}

#[test]
fn a_truncated_file_gives_the_error_of_the_read_and_no_output() {
    // Covers: REQ-TOOL-0003
    let bytes = large_file(explicit());
    // Cut inside the Pixel Data, which is the last element.
    let cut = &bytes[..bytes.len() - 100_000];
    let input = scratch("cut-in.dcm");
    std::fs::write(&input, cut).expect("writes the fixture");
    let expected = read_file_with(cut, ReadOptions::new()).expect_err("truncated");
    // A length that passes the end of the input is no hint at a bare data set.
    let message = format!("dcmkit conv: {}: {expected}", input.display());

    let out = scratch("cut-out.dcm");
    let output = conv(&[
        "--ts".as_ref(),
        "RLELossless".as_ref(),
        input.as_os_str(),
        out.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(stderr(&output).trim_end(), message);
    assert!(!out.exists(), "nothing written");

    // Onto itself: the input stays as it was.
    let output = conv(&[
        "--ts".as_ref(),
        "RLELossless".as_ref(),
        input.as_os_str(),
        input.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(std::fs::read(&input).expect("kept"), cut);
}

#[test]
fn a_failed_conversion_of_a_large_file_leaves_input_and_output_as_they_were() {
    // Covers: REQ-TOOL-0003
    // A target without an encoder: status 2, before any frame is converted.
    let bytes = large_file(explicit());
    let path = scratch("fail.dcm");
    std::fs::write(&path, &bytes).expect("writes the fixture");
    let out = scratch("fail-out.dcm");
    let output = conv(&[
        "--ts".as_ref(),
        "JPEG2000".as_ref(),
        path.as_os_str(),
        out.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!out.exists(), "nothing written");
    let output = conv(&[
        "--ts".as_ref(),
        "JPEG2000".as_ref(),
        path.as_os_str(),
        path.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(std::fs::read(&path).expect("kept"), bytes);
}

#[test]
fn input_that_is_no_regular_file_is_read_whole() {
    // Covers: REQ-TOOL-0003
    // The null device: it cannot seek and holds nothing, which is no DICOM file.
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let expected = read_file_with(&[], ReadOptions::new()).expect_err("empty");
    let out = scratch("null-out.dcm");
    let output = conv(&[OsStr::new(null), out.as_os_str()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        stderr(&output).trim_end(),
        format!("dcmkit conv: {null}: {expected}; to read a bare data set, use --raw")
    );
    assert!(!out.exists(), "nothing written");
}

#[cfg(unix)]
#[test]
fn a_pipe_is_converted() {
    // Covers: REQ-TOOL-0003
    use std::io::Write;
    use std::process::Stdio;

    let bytes = large_file(explicit());
    let out = scratch("pipe-out.dcm");
    let mut child = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(["conv", "--ts", "ImplicitVRLittleEndian", "/dev/stdin"])
        .arg(&out)
        .stdin(Stdio::piped())
        .spawn()
        .expect("runs dcmkit conv");
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(&bytes)
        .expect("writes the pipe");
    assert!(child.wait().expect("ends").success());
    assert_eq!(
        std::fs::read(&out).expect("written"),
        whole(&bytes, Some(TransferSyntax::ImplicitVrLittleEndian))
    );
}

#[test]
fn an_encapsulated_file_with_unread_values_converts_as_a_whole_file_does() {
    // Covers: REQ-TOOL-0003
    let rle = TransferSyntax::from_uid(uids::RLE_LOSSLESS).expect("known");
    let bytes = whole(&large_file(explicit()), Some(rle));
    assert!(
        bytes.len() > 1 << 20,
        "longer than what is left unread: {}",
        bytes.len()
    );
    let input = scratch("rle-in.dcm");
    std::fs::write(&input, &bytes).expect("writes the fixture");
    for (name, to) in [
        ("ExplicitVRLittleEndian", explicit()),
        (
            "ImplicitVRLittleEndian",
            TransferSyntax::ImplicitVrLittleEndian,
        ),
        ("RLELossless", rle),
    ] {
        let out = scratch("rle-out.dcm");
        let output = conv(&[
            "--ts".as_ref(),
            OsStr::new(name),
            input.as_os_str(),
            out.as_os_str(),
        ]);
        assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
        assert_eq!(
            std::fs::read(&out).expect("written"),
            whole(&bytes, Some(to)),
            "{name}"
        );
    }
}

/// What `dcmkit conv` wrote before it streamed, for `bytes` read with `options`: the bytes and the
/// lines of stderr, or the message of the failure.
fn whole_with(
    bytes: &[u8],
    options: ReadOptions,
    to: TransferSyntax,
) -> Result<(Vec<u8>, String), String> {
    let file = read_file_with(bytes, options).map_err(|err| err.to_string())?;
    let mut warnings = String::new();
    for warning in &file.warnings {
        writeln!(warnings, "dcmkit conv: warning: {warning}").expect("writes to a string");
    }
    let done = Transcoder::default()
        .transcode(&file, to)
        .map_err(|err| err.to_string())?;
    for warning in &done.warnings {
        writeln!(warnings, "dcmkit conv: warning: {warning}").expect("writes to a string");
    }
    for issue in &done.issues {
        writeln!(warnings, "dcmkit conv: note: {issue}").expect("writes to a string");
    }
    Ok((done.bytes, warnings))
}

#[test]
fn a_bare_data_set_of_streaming_size_converts_with_raw() {
    // Covers: REQ-TOOL-0003
    let file = large_file(explicit());
    // The data set starts with the SOP Class UID (0008,0016), the first element after group 0002.
    let start = file
        .windows(4)
        .position(|window| window == [0x08, 0x00, 0x16, 0x00])
        .expect("the data set");
    let bare = &file[start..];
    assert!(bare.len() > 1 << 20);
    let input = scratch("raw-in.dcm");
    std::fs::write(&input, bare).expect("writes the fixture");
    let rle = TransferSyntax::from_uid(uids::RLE_LOSSLESS).expect("known");
    for (name, to) in [
        (
            "ImplicitVRLittleEndian",
            TransferSyntax::ImplicitVrLittleEndian,
        ),
        ("RLELossless", rle),
    ] {
        let out = scratch("raw-out.dcm");
        let output = conv(&[
            "--raw".as_ref(),
            "--ts".as_ref(),
            OsStr::new(name),
            input.as_os_str(),
            out.as_os_str(),
        ]);
        let (expected, notes) =
            whole_with(bare, ReadOptions::new().with_allow_raw(true), to).expect("converts");
        assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
        assert_eq!(std::fs::read(&out).expect("written"), expected, "{name}");
        assert_eq!(stderr(&output), notes, "{name}");
    }
}

#[test]
fn a_damaged_file_of_streaming_size_gives_the_warnings_and_messages_of_the_whole_read() {
    // Covers: REQ-TOOL-0003
    let rle = TransferSyntax::from_uid(uids::RLE_LOSSLESS).expect("known");

    // A File Meta Information group whose length (0002,0000) is wrong.
    let mut damaged = large_file(explicit());
    assert_eq!(&damaged[128..140], b"DICM\x02\x00\x00\x00UL\x04\x00");
    damaged[140] = damaged[140].wrapping_add(6);
    let input = scratch("damaged-in.dcm");
    std::fs::write(&input, &damaged).expect("writes the fixture");
    for (name, to) in [("ExplicitVRLittleEndian", explicit()), ("RLELossless", rle)] {
        let out = scratch("damaged-out.dcm");
        let output = conv(&[
            "--ts".as_ref(),
            OsStr::new(name),
            input.as_os_str(),
            out.as_os_str(),
        ]);
        match whole_with(&damaged, ReadOptions::new(), to) {
            Ok((expected, notes)) => {
                assert!(
                    notes.contains("warning"),
                    "the damage is warned of: {notes}"
                );
                assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
                assert_eq!(std::fs::read(&out).expect("written"), expected, "{name}");
                assert_eq!(stderr(&output), notes, "{name}");
            }
            Err(message) => {
                assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
                assert!(
                    stderr(&output).contains(&message),
                    "{name}: {output:?} {message}"
                );
                assert!(!out.exists(), "nothing written");
            }
        }
    }

    // Cut inside the Pixel Data, which is unread when the file is read, and raw.
    let cut = &damaged[..damaged.len() - 300_000];
    std::fs::write(&input, cut).expect("writes the fixture");
    let out = scratch("damaged-out.dcm");
    let output = conv(&["--raw".as_ref(), input.as_os_str(), out.as_os_str()]);
    let message =
        whole_with(cut, ReadOptions::new().with_allow_raw(true), explicit()).expect_err("fails");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr(&output).contains(&message), "{output:?} {message}");
    assert!(!out.exists(), "nothing written");
}

#[test]
fn bytes_under_an_encapsulated_transfer_syntax_are_refused_whole_or_left_unread() {
    // Covers: REQ-TOOL-0003
    // Pixel Data of 1.5 MiB as one run of bytes under RLE Lossless, which PS3.5 Annex A.4 does not
    // allow: it may be compressed, so it is not converted as native samples, and nothing is written.
    let bytes = large_file(TransferSyntax::Encapsulated {
        uid: uids::RLE_LOSSLESS,
    });
    let path = scratch("not-encapsulated.dcm");
    std::fs::write(&path, &bytes).expect("writes the fixture");
    let out = scratch("not-encapsulated-out.dcm");
    let output = conv(&[
        "--ts".as_ref(),
        "ExplicitVRLittleEndian".as_ref(),
        path.as_os_str(),
        out.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let message = stderr(&output);
    assert!(
        message.contains("one run of bytes under the compressed transfer syntax")
            && message.contains(uids::RLE_LOSSLESS),
        "{message}"
    );
    assert!(!out.exists(), "nothing written");
}
