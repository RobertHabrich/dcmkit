//! The `dcmkit render` command: the PNG it writes is the library's rendering of the frame
//! (`dcmkit::codecs::Renderer`), for each choice of frame and VOI LUT step, in gray and in color,
//! native and compressed; what it reports on stderr; and the exit statuses, with no output left
//! behind by a failure.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dcmkit::codecs::{
    CodecRegistry, ImageFrames, PixelDescription, PixelFormat, RenderIssue, Renderer, Voi,
    VoiLutFunction, Window,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};

/// Runs the built `dcmkit render` with `args`.
fn render(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("render")
        .args(args)
        .output()
        .expect("runs dcmkit render")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A path for `name` in the tests' scratch directory, with nothing there yet.
fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    if path.exists() {
        std::fs::remove_file(&path).expect("clears the scratch path");
    }
    path
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

/// The attributes of an image of `rows` by `columns` that has `samples` samples of `stored` bits
/// in cells of `allocated`, unsigned, without pixel data.
fn image(
    rows: u16,
    columns: u16,
    (allocated, stored): (u16, u16),
    photometric: &str,
    samples: u16,
) -> Dataset<'static> {
    let mut image = Dataset::new();
    image.set_u16s(tags::SAMPLES_PER_PIXEL, &[samples]).unwrap();
    image
        .set_str(tags::PHOTOMETRIC_INTERPRETATION, photometric)
        .unwrap();
    if samples > 1 {
        image.set_u16s(tags::PLANAR_CONFIGURATION, &[0]).unwrap();
    }
    image.set_u16s(tags::ROWS, &[rows]).unwrap();
    image.set_u16s(tags::COLUMNS, &[columns]).unwrap();
    image.set_u16s(tags::BITS_ALLOCATED, &[allocated]).unwrap();
    image.set_u16s(tags::BITS_STORED, &[stored]).unwrap();
    image.set_u16s(tags::HIGH_BIT, &[stored - 1]).unwrap();
    image.set_u16s(tags::PIXEL_REPRESENTATION, &[0]).unwrap();
    image
}

/// Native pixel data of 16-bit cells.
fn words(values: &[u16]) -> DataElement<'static> {
    let bytes = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect::<Vec<_>>();
    DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, bytes)
}

/// Native pixel data of 8-bit cells.
fn octets(values: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, values.to_vec())
}

/// Writes `dataset` as a Part-10 file in the transfer syntax `uid` to `name` in the scratch
/// directory.
fn part10(name: &str, mut dataset: Dataset<'static>, uid: &str) -> PathBuf {
    // The File Meta Information takes these from the data set (PS3.10 §7.1).
    dataset
        .set_uid(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .unwrap();
    dataset
        .set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.706.1")
        .unwrap();
    let file = DicomFile::new(FileMeta::default(), dataset);
    let syntax = TransferSyntax::from_uid(uid).expect("a transfer syntax the library writes");
    let bytes = write_file(&file, syntax, WriteOptions::new())
        .expect("writes the fixture")
        .bytes;
    let path = scratch(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

/// A file of 12 bits stored in 16, two rows of four pixels, with a rescale, two windows and a VOI
/// LUT of four entries: air, water, 100 HU and bone, then more.
fn ct(name: &str) -> PathBuf {
    let mut image = image(2, 4, (16, 12), "MONOCHROME2", 1);
    image.set_decimals(tags::RESCALE_SLOPE, &[1.0]).unwrap();
    image
        .set_decimals(tags::RESCALE_INTERCEPT, &[-1024.0])
        .unwrap();
    image
        .set_decimals(tags::WINDOW_CENTER, &[40.0, 1000.0])
        .unwrap();
    image
        .set_decimals(tags::WINDOW_WIDTH, &[400.0, 2000.0])
        .unwrap();
    let mut lut = Dataset::new();
    lut.set_u16s(tags::LUT_DESCRIPTOR, &[4, 1000, 8]).unwrap();
    lut.set_u16s(tags::LUT_DATA, &[0, 60, 120, 255]).unwrap();
    image
        .set_sequence(tags::VOILUT_SEQUENCE, vec![lut])
        .unwrap();
    image.insert(words(&[24, 1024, 1124, 2024, 0, 500, 1500, 4095]));
    part10(name, image, uids::EXPLICIT_VR_LITTLE_ENDIAN)
}

/// How the library renders frame `frame` (from 0) of the file at `path`.
fn expected(path: &Path, frame: usize, voi: &Voi) -> dcmkit::codecs::Rendered {
    let bytes = std::fs::read(path).expect("reads the fixture");
    let file = read_file(&bytes).expect("reads the fixture");
    let syntax = file.meta.transfer_syntax_uid().expect("a transfer syntax");
    let frames = ImageFrames::of(&file.dataset, syntax, &CodecRegistry::new()).expect("frames");
    let frame = frames.get(frame).expect("the frame");
    Renderer::of(&file.dataset)
        .render(&frame, voi)
        .expect("renders")
}

/// Asserts that the PNG at `png_path` is `expected`: its size, 8 bits, gray or RGB, and pixels.
fn assert_picture(png_path: &Path, expected: &dcmkit::codecs::Rendered) {
    let decoder = png::Decoder::new(BufReader::new(File::open(png_path).expect("the PNG")));
    let mut reader = decoder.read_info().expect("a PNG");
    let mut pixels = vec![0; reader.output_buffer_size().expect("a size")];
    let info = reader.next_frame(&mut pixels).expect("decodes");
    pixels.truncate(info.buffer_size());
    assert_eq!(
        (info.width, info.height),
        (u32::from(expected.columns()), u32::from(expected.rows()))
    );
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    let color = match expected.format() {
        PixelFormat::Rgb8 => png::ColorType::Rgb,
        _ => png::ColorType::Grayscale,
    };
    assert_eq!(info.color_type, color);
    assert_eq!(pixels, expected.pixels());
}

/// Runs `args` and the input and output after them, expecting success and no output of any kind
/// on stdout; returns stderr.
fn succeeds(args: &[&str], input: &Path, output: &Path) -> String {
    let mut all = args.to_vec();
    all.extend([path_str(input), path_str(output)]);
    let result = render(&all);
    let stderr = text(&result.stderr);
    assert_eq!(result.status.code(), Some(0), "{stderr}");
    assert!(result.stdout.is_empty(), "{}", text(&result.stdout));
    stderr
}

/// Runs `args` and the input and output after them, expecting `status`; returns stderr.
fn fails(status: i32, args: &[&str], input: &Path, output: &Path) -> String {
    let mut all = args.to_vec();
    all.extend([path_str(input), path_str(output)]);
    let result = render(&all);
    let stderr = text(&result.stderr);
    assert_eq!(result.status.code(), Some(status), "{stderr}");
    assert!(result.stdout.is_empty(), "{}", text(&result.stdout));
    stderr
}

// Covers: REQ-TOOL-0011
#[test]
fn a_grayscale_frame_is_written_as_the_library_renders_it() {
    let input = ct("render_gray.dcm");
    let output = scratch("render_gray.png");
    let stderr = succeeds(&[], &input, &output);
    assert_eq!(stderr, "");
    let picture = expected(&input, 0, &Voi::Default);
    assert_eq!(picture.format(), PixelFormat::Gray8);
    assert_eq!(&picture.pixels()[..4], [0, 102, 166, 255]);
    assert_picture(&output, &picture);
}

// Covers: REQ-TOOL-0011
#[test]
fn each_voi_option_chooses_the_step_the_library_calls_it() {
    let input = ct("render_voi.dcm");
    let own = Window::new(500.0, 1000.0, VoiLutFunction::Sigmoid).unwrap();
    let cases: [(&[&str], Voi); 9] = [
        (&["--window", "500,1000,SIGMOID"], Voi::Window(own)),
        (&["--window=500,1000,SIGMOID"], Voi::Window(own)),
        (
            &["--window", "40,400"],
            Voi::Window(Window::new(40.0, 400.0, VoiLutFunction::Linear).unwrap()),
        ),
        (&["--file-window", "1"], Voi::WindowAt(0)),
        (&["--file-window=2"], Voi::WindowAt(1)),
        (&["--file-voi-lut", "1"], Voi::LutAt(0)),
        (&["--values"], Voi::Values),
        (&["--full-range"], Voi::FullRange),
        (&[], Voi::Default),
    ];
    let mut seen = Vec::new();
    for (index, (options, voi)) in cases.into_iter().enumerate() {
        let output = scratch(&format!("render_voi_{index}.png"));
        let stderr = succeeds(options, &input, &output);
        assert_eq!(stderr, "", "{options:?}");
        let picture = expected(&input, 0, &voi);
        assert_picture(&output, &picture);
        seen.push(picture.into_pixels());
    }
    // Not all the same picture: each option did something.
    for (first, second) in [(0, 2), (3, 4), (4, 5), (5, 6), (3, 7)] {
        assert_ne!(seen[first], seen[second], "{first} {second}");
    }
    // The second window of the file is counted as the 2nd, and is not the first.
    assert_eq!(
        seen[4],
        expected(&input, 0, &Voi::WindowAt(1)).into_pixels()
    );
}

// Covers: REQ-TOOL-0011
#[test]
fn a_color_frame_is_written_as_rgb_and_a_voi_option_is_a_warning() {
    let mut color = image(1, 3, (8, 8), "RGB", 3);
    color.insert(octets(&[255, 0, 0, 0, 255, 0, 10, 20, 30, 0]));
    let input = part10("render_rgb.dcm", color, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let picture = expected(&input, 0, &Voi::Default);
    assert_eq!(picture.format(), PixelFormat::Rgb8);

    let output = scratch("render_rgb.png");
    assert_eq!(succeeds(&[], &input, &output), "");
    assert_picture(&output, &picture);

    for (option, value) in [
        ("--window", Some("40,400")),
        ("--file-window", Some("1")),
        ("--file-voi-lut", Some("1")),
        ("--values", None),
        ("--full-range", None),
    ] {
        let output = scratch("render_rgb_voi.png");
        let args: Vec<&str> = [option].into_iter().chain(value).collect();
        let stderr = succeeds(&args, &input, &output);
        assert_eq!(
            stderr,
            format!("dcmkit render: warning: {option} has no effect on a color image\n")
        );
        assert_picture(&output, &picture);
    }
}

// Covers: REQ-TOOL-0011
#[test]
fn a_compressed_frame_is_decoded() {
    let codecs = CodecRegistry::new();
    for (name, photometric, samples) in [("gray", "MONOCHROME2", 1_u16), ("rgb", "RGB", 3)] {
        let mut image = image(4, 4, (8, 8), photometric, samples);
        let native: Vec<u8> = (0..16 * usize::from(samples))
            .map(|at| u8::try_from(at * 5).unwrap())
            .collect();
        let description = PixelDescription::of(&image).unwrap();
        let encoded = codecs
            .encode(uids::RLE_LOSSLESS, &native, &description)
            .unwrap();
        let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
        image.insert(DataElement::encapsulated_pixel_data(pixels));
        let input = part10(&format!("render_rle_{name}.dcm"), image, uids::RLE_LOSSLESS);

        let output = scratch(&format!("render_rle_{name}.png"));
        assert_eq!(succeeds(&[], &input, &output), "", "{name}");
        let picture = expected(&input, 0, &Voi::Default);
        assert_eq!(picture.pixels().len(), 16 * usize::from(samples));
        assert_picture(&output, &picture);
    }
}

// Covers: REQ-TOOL-0011
#[test]
fn the_frame_is_chosen_counted_from_1() {
    let mut frames = image(1, 2, (8, 8), "MONOCHROME2", 1);
    frames.set_integers(tags::NUMBER_OF_FRAMES, &[3]).unwrap();
    frames.insert(octets(&[0, 255, 10, 20, 200, 100]));
    let input = part10("render_frames.dcm", frames, uids::EXPLICIT_VR_LITTLE_ENDIAN);

    let output = scratch("render_frames.png");
    succeeds(&[], &input, &output);
    assert_picture(&output, &expected(&input, 0, &Voi::Default));
    for (number, index) in [("1", 0), ("2", 1), ("3", 2)] {
        let output = scratch(&format!("render_frames_{number}.png"));
        succeeds(&["--frame", number], &input, &output);
        let picture = expected(&input, index, &Voi::Default);
        assert_picture(&output, &picture);
    }
    let output = scratch("render_frames_equals.png");
    succeeds(&["--frame=3"], &input, &output);
    assert_picture(&output, &expected(&input, 2, &Voi::Default));
    // The frames differ: this was no accident.
    assert_ne!(
        expected(&input, 1, &Voi::Default).pixels(),
        expected(&input, 2, &Voi::Default).pixels()
    );

    for number in ["4", "100"] {
        let output = scratch("render_frames_beyond.png");
        let stderr = fails(2, &["--frame", number], &input, &output);
        assert!(
            stderr.contains(&format!(
                "there is no frame {number}: the file has 3 frames"
            )),
            "{stderr}"
        );
        assert!(!output.exists());
    }
}

// Covers: REQ-TOOL-0011
#[test]
fn what_the_file_contradicts_itself_on_is_a_warning_and_the_picture_is_written() {
    let mut narrow = image(1, 3, (16, 12), "MONOCHROME2", 1);
    narrow.set_decimals(tags::WINDOW_CENTER, &[100.0]).unwrap();
    narrow.set_decimals(tags::WINDOW_WIDTH, &[0.5]).unwrap();
    narrow.insert(words(&[99, 100, 101]));
    let input = part10("render_issue.dcm", narrow, uids::EXPLICIT_VR_LITTLE_ENDIAN);

    let picture = expected(&input, 0, &Voi::Default);
    let issues = picture.applied().issues();
    assert!(!issues.is_empty());
    let output = scratch("render_issue.png");
    let stderr = succeeds(&[], &input, &output);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), issues.len(), "{stderr}");
    // The library counts the window from 0; the command, as its options do, from 1.
    assert!(
        matches!(issues, [RenderIssue::WindowBelowOne { index: 0, .. }]),
        "{issues:?}"
    );
    assert_eq!(
        lines[0],
        "dcmkit render: warning: Window Width (0028,1051) number 1 is 0.5, too narrow for \
         LINEAR; applied with LINEAR_EXACT"
    );
    assert_picture(&output, &picture);

    // With a window of the caller, nothing about the file's.
    let output = scratch("render_issue_own.png");
    assert_eq!(succeeds(&["--window", "100,10"], &input, &output), "");
}

// Covers: REQ-TOOL-0011
#[test]
fn a_file_that_cannot_be_rendered_is_exit_2_with_the_reason() {
    let input = ct("render_cannot.dcm");
    let output = scratch("render_cannot.png");

    // A window, a VOI LUT, that the file does not have: counted from 1.
    let stderr = fails(2, &["--file-window", "3"], &input, &output);
    assert!(
        stderr.starts_with("dcmkit render: ")
            && stderr.contains("the file has no usable window 3 for frame 1"),
        "{stderr}"
    );
    let stderr = fails(2, &["--file-voi-lut=2"], &input, &output);
    assert!(
        stderr.contains("the file has no usable VOI LUT 2 for frame 1"),
        "{stderr}"
    );

    // No Pixel Data.
    let mut empty = image(1, 1, (8, 8), "MONOCHROME2", 1);
    empty.set_str(tags::PATIENT_ID, "X").unwrap();
    let bare = part10(
        "render_nopixels.dcm",
        empty,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let stderr = fails(2, &[], &bare, &output);
    assert!(
        stderr.contains(path_str(&bare)) && stderr.contains("no pixel data"),
        "{stderr}"
    );

    // A kind of image that is not shown: three samples of gray.
    let mut odd = image(1, 1, (8, 8), "HSV", 3);
    odd.insert(octets(&[1, 2, 3, 0]));
    let odd = part10(
        "render_unsupported.dcm",
        odd,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let stderr = fails(2, &[], &odd, &output);
    assert!(stderr.contains("cannot be shown"), "{stderr}");

    // A palette without tables.
    let mut palette = image(1, 2, (8, 8), "PALETTE COLOR", 1);
    palette.insert(octets(&[0, 1]));
    let palette = part10(
        "render_nopalette.dcm",
        palette,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let stderr = fails(2, &[], &palette, &output);
    assert!(stderr.contains("lookup table"), "{stderr}");

    assert!(!output.exists(), "nothing was written");
}

// Covers: REQ-TOOL-0011
#[test]
fn a_picture_over_the_limit_is_refused_before_it_is_rendered() {
    let input = ct("render_limit.dcm");
    // Two rows of four pixels, a byte each.
    let output = scratch("render_limit.png");
    succeeds(&["--max-size", "8"], &input, &output);
    assert!(output.exists());
    std::fs::remove_file(&output).unwrap();
    let stderr = fails(2, &["--max-size=7"], &input, &output);
    assert!(
        stderr.contains("the picture takes 8 bytes, over the limit of 7 bytes"),
        "{stderr}"
    );
    assert!(!output.exists());
    succeeds(&["--max-size", "1K"], &input, &output);

    // A color one takes three bytes for each pixel.
    let mut color = image(1, 3, (8, 8), "RGB", 3);
    color.insert(octets(&[0; 10]));
    let color = part10(
        "render_limit_rgb.dcm",
        color,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let output = scratch("render_limit_rgb.png");
    let stderr = fails(2, &["--max-size", "8"], &color, &output);
    assert!(stderr.contains("takes 9 bytes"), "{stderr}");
    succeeds(&["--max-size", "9"], &color, &output);
}

// Covers: REQ-TOOL-0011
#[test]
fn a_file_that_cannot_be_read_is_exit_1_and_an_output_that_cannot_be_written_too() {
    let output = scratch("render_unreadable.png");
    let missing = scratch("render_missing.dcm");
    let stderr = fails(1, &[], &missing, &output);
    assert!(
        stderr.starts_with("dcmkit render: ") && stderr.contains("render_missing.dcm"),
        "{stderr}"
    );

    let garbage = scratch("render_garbage.dcm");
    std::fs::write(&garbage, b"this is not a DICOM file at all").unwrap();
    let stderr = fails(1, &[], &garbage, &output);
    assert!(stderr.starts_with("dcmkit render: "), "{stderr}");
    assert!(stderr.contains("render_garbage.dcm"), "{stderr}");

    let input = ct("render_nowhere.dcm");
    let nowhere = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("no such directory")
        .join("out.png");
    let stderr = fails(1, &[], &input, &nowhere);
    assert!(
        stderr.contains("cannot write") && stderr.contains("out.png"),
        "{stderr}"
    );
    assert!(!output.exists());
}

// Covers: REQ-TOOL-0011
#[test]
fn an_existing_output_is_overwritten_and_kept_when_nothing_could_be_rendered() {
    let input = ct("render_overwrite.dcm");
    let output = scratch("render_overwrite.png");
    std::fs::write(&output, b"old").unwrap();
    succeeds(&["--values"], &input, &output);
    assert_picture(&output, &expected(&input, 0, &Voi::Values));

    let before = std::fs::read(&output).unwrap();
    fails(2, &["--file-window", "9"], &input, &output);
    assert_eq!(std::fs::read(&output).unwrap(), before);
    fails(1, &[], &scratch("render_overwrite_missing.dcm"), &output);
    assert_eq!(std::fs::read(&output).unwrap(), before);
}

// Covers: REQ-TOOL-0011
#[test]
fn a_dash_is_a_file_name_and_nothing_goes_to_stdout() {
    let input = ct("render_dash.dcm");
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("render_dash");
    std::fs::create_dir_all(&directory).unwrap();
    let dash = directory.join("-");
    let _ = std::fs::remove_file(&dash);
    let result = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .current_dir(&directory)
        .args(["render", "--", path_str(&input), "-"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(0), "{}", text(&result.stderr));
    assert!(result.stdout.is_empty());
    assert_picture(&dash, &expected(&input, 0, &Voi::Default));
}

// Covers: REQ-TOOL-0011
#[test]
fn usage_errors_are_exit_2_and_help_is_exit_0() {
    let input = ct("render_usage.dcm");
    let output = scratch("render_usage.png");
    let (input_name, output_name) = (path_str(&input), path_str(&output));
    let cases: &[&[&str]] = &[
        &[],
        &[input_name],
        &[input_name, output_name, "extra"],
        &["--frame", "0", input_name, output_name],
        &["--frame", "-1", input_name, output_name],
        &["--frame", "x", input_name, output_name],
        &["--file-window", "0", input_name, output_name],
        &["--file-voi-lut", "0", input_name, output_name],
        &["--window", "40", input_name, output_name],
        &["--window", "a,b", input_name, output_name],
        &["--window", "40,0", input_name, output_name],
        &["--window", "40,400,CUBIC", input_name, output_name],
        &["--values", "--full-range", input_name, output_name],
        &["--window=1,2", "--file-window=1", input_name, output_name],
        &["--max-size", "lots", input_name, output_name],
        &["--max-size", "-5", input_name, output_name],
        &["--list-windows", input_name, output_name],
    ];
    for case in cases {
        let result = render(case);
        assert_eq!(
            result.status.code(),
            Some(2),
            "{case:?}: {}",
            text(&result.stderr)
        );
        let stderr = text(&result.stderr);
        assert!(
            stderr.contains("usage: dcmkit render"),
            "{case:?}: {stderr}"
        );
        assert!(result.stdout.is_empty(), "{case:?}");
    }
    assert!(!output.exists());

    for help in ["--help", "-h"] {
        let result = render(&[help]);
        assert_eq!(result.status.code(), Some(0));
        assert!(text(&result.stdout).starts_with("usage: dcmkit render"));
        assert!(result.stderr.is_empty());
    }
    let via_help = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(["help", "render"])
        .output()
        .unwrap();
    assert!(text(&via_help.stdout).starts_with("usage: dcmkit render"));
}

// Covers: REQ-TOOL-0011
#[test]
fn pixel_data_that_is_left_in_the_file_is_read_for_the_frame_chosen() {
    // More than the 1 KiB that is not read with the data set.
    let mut frames = image(40, 40, (8, 8), "MONOCHROME2", 1);
    frames.set_integers(tags::NUMBER_OF_FRAMES, &[2]).unwrap();
    let pixels: Vec<u8> = (0..3200_u32)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    frames.insert(octets(&pixels));
    let input = part10("render_large.dcm", frames, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    for (number, index) in [("1", 0), ("2", 1)] {
        let output = scratch(&format!("render_large_{number}.png"));
        succeeds(&["--frame", number, "--values"], &input, &output);
        assert_picture(&output, &expected(&input, index, &Voi::Values));
    }
}

// Covers: REQ-TOOL-0011
#[test]
fn an_output_that_is_the_input_is_refused_and_the_input_is_untouched() {
    let input = ct("render_same.dcm");
    let before = std::fs::read(&input).unwrap();
    let stderr = fails(2, &[], &input, &input);
    assert!(stderr.contains("the output is the input file"), "{stderr}");
    // By another path to the same file.
    let detour = input
        .parent()
        .unwrap()
        .join(".")
        .join(input.file_name().unwrap());
    let stderr = fails(2, &[], &input, &detour);
    assert!(stderr.contains("the output is the input file"), "{stderr}");
    assert_eq!(std::fs::read(&input).unwrap(), before);
}

// Covers: REQ-TOOL-0011, REQ-CODEC-0004
#[test]
fn pixel_data_that_is_not_encapsulated_under_an_encapsulated_transfer_syntax_is_exit_2() {
    // Bytes of the right length for the frame, under RLE Lossless: they might be compressed, so they
    // are not rendered as native samples (PS3.5 Annex A.4).
    let mut set = image(1, 2, (8, 8), "MONOCHROME2", 1);
    set.insert(octets(&[0, 255]));
    let input = part10("render_not_encapsulated.dcm", set, uids::RLE_LOSSLESS);
    let output = scratch("render_not_encapsulated.png");
    let stderr = fails(2, &[], &input, &output);
    assert!(
        stderr.contains(path_str(&input))
            && stderr.contains(uids::RLE_LOSSLESS)
            && stderr.contains("Pixel Data is not encapsulated"),
        "{stderr}"
    );
    assert!(!output.exists(), "no picture");
}
