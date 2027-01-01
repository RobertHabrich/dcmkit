//! `dcmkit render` — write one frame of a DICOM image as a PNG picture.
//!
//! Usage: `dcmkit render [--frame N] [VOI option] [--max-size BYTES] [--] <in.dcm> <out.png>`.
//! The frame is rendered for display by `dcmkit::codecs::Renderer`, as that type documents: the
//! grayscale pipeline of PS3.4 §N.2.1 for a grayscale image, written as an 8-bit grayscale PNG,
//! and the colors of PS3.3 §C.7.6.3.1.2 for a color one, written as an 8-bit RGB PNG. Pixel Data
//! in a compressed transfer syntax is decoded by the default `dcmkit::codecs::CodecRegistry`. Only
//! the chosen frame's pixel data is read from the file.
//!
//! # Options
//! - `--frame N`: the frame, counted from 1 as DICOM numbers frames; the first by default. A
//!   frame the file does not have is an error naming how many it has.
//! - The VOI LUT step (PS3.3 §C.11.2), at most one of: `--window CENTER,WIDTH[,FUNCTION]` (a
//!   window of the caller, `FUNCTION` being `LINEAR`, `LINEAR_EXACT` or `SIGMOID`, PS3.3
//!   §C.11.2.1.3), `--file-window N` (the Nth window of the file, from 1, as its Window Center and
//!   Window Width list them), `--file-voi-lut N` (the Nth item of its VOI LUT Sequence, from 1),
//!   `--values` (from the lowest value of the frame to its highest) or `--full-range` (all the
//!   values the image can have). Without one, what the file says, or else what shows the frame as
//!   well as can be known (`dcmkit::codecs::Voi::Default`). A color picture has no VOI LUT step:
//!   the option is then reported as a warning, and the picture is written all the same.
//! - `--max-size BYTES`: the largest picture to render, in bytes of its pixels (one for each
//!   pixel in gray, three in color); 256 MiB by default. The size is checked before the picture
//!   is rendered. It bounds the picture's bytes, not the memory of the command in all: the
//!   decoder of JPEG XL does not bound its own (`dcmkit::codecs::JpegXlDecoder`).
//!
//! Both file names are required, and the output is overwritten if it exists. `-` is a file name:
//! the picture is never written to stdout. `--` ends the options. Only `--help` prints to stdout,
//! through [`crate::out`].
//!
//! # What is reported
//! Each thing the file contradicts itself on that bears on the picture (`dcmkit::codecs::RenderIssue`),
//! and each warning of reading the file, goes to stderr as `dcmkit render: warning: <text>`; the
//! picture is written all the same.
//!
//! # Exit status
//! 0 when the picture was written. 1 when the file cannot be read or is no DICOM file, or when the
//! picture cannot be encoded or written. 2 for a usage error, and for a file or a request that
//! cannot be rendered: no Pixel Data, a transfer syntax that cannot be decoded, a frame or a
//! window the file does not have, a kind of image that is not shown, a picture over `--max-size`.
//! Each says why on stderr, as `dcmkit render: <in>: <reason>`. The output is written only after
//! the picture is rendered and encoded, so a failure leaves none behind.

use std::ffi::OsString;
use std::fs::File;
use std::io::BufReader;
use std::process::ExitCode;

use dcmkit::codecs::{
    CodecRegistry, ImageFrameError, ImageFrames, PixelFormat, RenderError, RenderIssue, Renderer,
    Voi, VoiLutFunction, Window,
};
use dcmkit::dictionary::tags;
use dcmkit::parser::{ReadOptions, read_file_from};

use crate::args;
use crate::out::Stdout;

const USAGE: &str = "usage: dcmkit render [--frame N] [--window CENTER,WIDTH[,FUNCTION] |
                     --file-window N | --file-voi-lut N | --values | --full-range]
                     [--max-size BYTES] [--] <in.dcm> <out.png>

Renders one frame of a DICOM image for display and writes it as a PNG picture: 8-bit grayscale
for a grayscale image (the modality and VOI LUTs of PS3.4 section N.2.1 applied), 8-bit RGB for a
color one. Compressed pixel data is decoded. <out.png> is overwritten if it exists.

  --frame N           the frame to render, counted from 1; the first by default
  --window CENTER,WIDTH[,FUNCTION]
                      the window to show, FUNCTION being LINEAR (the default), LINEAR_EXACT or
                      SIGMOID
  --file-window N     the Nth window of the file (Window Center and Width), from 1
  --file-voi-lut N    the Nth item of the file's VOI LUT Sequence, from 1
  --values            from the lowest value of the frame to its highest
  --full-range        all the values the image can have
                      (at most one of the five; none: what the file says, or else what
                      shows the frame best. A color image has no VOI LUT: a warning)
  --max-size BYTES    the largest picture to render, in bytes of pixels (one for each pixel in
                      gray, three in color), as a number with the suffix K, M or G for
                      1024-fold units; 256M by default. It bounds the picture, not the
                      memory the command takes in all
  -h, --help          print this help
  --                  end of options: what follows are file names, even if they start with -

Exit status: 0 when the picture was written; 1 when the file cannot be read or the picture
written; 2 for a usage error, or when the file or the request cannot be rendered (no pixel
data, no such frame, window or VOI LUT, a picture over --max-size). Warnings go to stderr.";

/// What `--max-size` is without the option: 256 MiB, as the library limits a decoded frame.
const DEFAULT_MAX_SIZE: u64 = 256 << 20;

/// Pixel data left unread in the first pass is read only for the frame that is rendered; a value
/// above this many bytes is left in the file.
const DEFER_VALUES_ABOVE: u32 = 1024;

/// What the command line asks for.
#[derive(Debug)]
struct Args {
    /// The frame, counted from 1.
    frame: usize,
    /// The VOI LUT step.
    voi: Voi,
    /// The option that chose it, if one did, as the user wrote it, for a warning.
    voi_option: Option<&'static str>,
    /// The most bytes of picture.
    max_size: u64,
    input: OsString,
    output: OsString,
}

/// A failure: the exit status and the message for stderr.
#[derive(Debug)]
struct Failure {
    status: u8,
    message: String,
}

impl Failure {
    /// The file or the request cannot be rendered: exit status 2.
    fn cannot_render(input: &str, reason: impl std::fmt::Display) -> Self {
        Self {
            status: 2,
            message: format!("dcmkit render: {input}: {reason}"),
        }
    }

    /// The file or the output cannot be read, or written: exit status 1.
    fn io(input: &str, reason: impl std::fmt::Display) -> Self {
        Self {
            status: 1,
            message: format!("dcmkit render: {input}: {reason}"),
        }
    }
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit render: {message}\n{USAGE}"))
}

/// The value of option `name`, given as the next argument (`--frame 2`) or after `=` in this one
/// (`--frame=2`); empty when it is missing or not Unicode. `None` when `option` is not `name`.
fn option_value(
    option: &str,
    name: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Option<String> {
    if option == name {
        let value = args.next().and_then(|value| value.into_string().ok());
        return Some(value.unwrap_or_default());
    }
    option
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('='))
        .map(str::to_owned)
}

/// The number `value` gives for option `name`, counted from 1.
fn parse_number(name: &str, value: &str) -> Result<usize, (u8, String)> {
    let number: usize = value
        .parse()
        .map_err(|_| usage_error(&format!("{name} needs a number from 1, not `{value}`")))?;
    if number == 0 {
        return Err(usage_error(&format!(
            "{name} counts from 1, as DICOM does: there is no 0"
        )));
    }
    Ok(number)
}

/// The window `CENTER,WIDTH[,FUNCTION]` names (PS3.3 §C.11.2.1.2, §C.11.2.1.3).
fn parse_window(value: &str) -> Result<Window, (u8, String)> {
    let parts: Vec<&str> = value.split(',').map(str::trim).collect();
    let (center, width, function) = match parts.as_slice() {
        [center, width] => (*center, *width, None),
        [center, width, function] => (*center, *width, Some(*function)),
        _ => {
            return Err(usage_error(&format!(
                "--window needs CENTER,WIDTH or CENTER,WIDTH,FUNCTION, not `{value}`"
            )));
        }
    };
    let number = |what: &str, text: &str| {
        text.parse::<f64>()
            .map_err(|_| usage_error(&format!("the window {what} `{text}` is not a number")))
    };
    let center = number("center", center)?;
    let width = number("width", width)?;
    let function = match function {
        None => VoiLutFunction::Linear,
        Some(code) => VoiLutFunction::from_code(code).ok_or_else(|| {
            usage_error(&format!(
                "the window function `{code}` is none of LINEAR, LINEAR_EXACT and SIGMOID"
            ))
        })?,
    };
    Window::new(center, width, function).map_err(|err| usage_error(&err.to_string()))
}

/// The size `value` gives for `--max-size`: bytes, with an optional K, M or G for 1024-fold units.
fn parse_size(value: &str) -> Result<u64, (u8, String)> {
    let bad = || {
        usage_error(&format!(
            "--max-size needs a number of bytes, with the suffix K, M or G if you like, not `{value}`"
        ))
    };
    let (digits, unit) = match value.char_indices().last() {
        Some((at, 'k' | 'K')) => (&value[..at], 1_u64 << 10),
        Some((at, 'm' | 'M')) => (&value[..at], 1 << 20),
        Some((at, 'g' | 'G')) => (&value[..at], 1 << 30),
        _ => (value, 1),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(bad());
    }
    let number: u64 = digits.parse().map_err(|_| bad())?;
    number.checked_mul(unit).ok_or_else(bad)
}

/// Parses the arguments after the program name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut frame = 1;
    let mut voi = Voi::Default;
    let mut voi_option: Option<&'static str> = None;
    let mut max_size = DEFAULT_MAX_SIZE;
    let mut paths = Vec::new();
    let mut args = args.into_iter();
    // Chooses the VOI LUT step; a second choice is a usage error.
    let mut choose = |name: &'static str, chosen: Voi| -> Result<(), (u8, String)> {
        if let Some(first) = voi_option {
            return Err(usage_error(&format!(
                "{name} and {first} both choose the VOI LUT step: give one"
            )));
        }
        voi_option = Some(name);
        voi = chosen;
        Ok(())
    };
    while let Some(arg) = args.next() {
        if args::is_end_of_options(&arg) {
            paths.extend(args::operands_after(&mut args));
            break;
        }
        let Some(option) = arg
            .to_str()
            .filter(|arg| arg.starts_with('-') && arg.len() > 1)
        else {
            paths.push(arg);
            continue;
        };
        if option == "-h" || option == "--help" {
            return Err((0, USAGE.to_owned()));
        } else if option == "--values" {
            choose("--values", Voi::Values)?;
        } else if option == "--full-range" {
            choose("--full-range", Voi::FullRange)?;
        } else if let Some(value) = option_value(option, "--frame", &mut args) {
            frame = parse_number("--frame", &value)?;
        } else if let Some(value) = option_value(option, "--window", &mut args) {
            choose("--window", Voi::Window(parse_window(&value)?))?;
        } else if let Some(value) = option_value(option, "--file-window", &mut args) {
            let number = parse_number("--file-window", &value)?;
            choose("--file-window", Voi::WindowAt(number - 1))?;
        } else if let Some(value) = option_value(option, "--file-voi-lut", &mut args) {
            let number = parse_number("--file-voi-lut", &value)?;
            choose("--file-voi-lut", Voi::LutAt(number - 1))?;
        } else if let Some(value) = option_value(option, "--max-size", &mut args) {
            max_size = parse_size(&value)?;
        } else {
            return Err(usage_error(&format!("unknown option {option}")));
        }
    }
    let mut paths = paths.into_iter();
    match (paths.next(), paths.next(), paths.next()) {
        (Some(input), Some(output), None) => Ok(Args {
            frame,
            voi,
            voi_option,
            max_size,
            input,
            output,
        }),
        (_, _, Some(_)) => Err(usage_error("more than two files given")),
        _ => Err((2, USAGE.to_owned())),
    }
}

/// Why a frame cannot be given, as a failure: it is the file's, or the request's, except where
/// the pixel data cannot be read from the file.
fn frame_failure(input: &str, err: &ImageFrameError) -> Failure {
    match err {
        ImageFrameError::Read(_) => Failure::io(input, err),
        // The command counts from 1.
        &ImageFrameError::NoSuchFrame {
            index,
            number_of_frames,
        } => Failure::cannot_render(input, no_such_frame(index + 1, number_of_frames)),
        _ => Failure::cannot_render(input, err),
    }
}

/// The reason there is no frame `number`, counted from 1.
fn no_such_frame(number: usize, count: usize) -> String {
    format!(
        "there is no frame {number}: the file has {count} frame{}",
        if count == 1 { "" } else { "s" }
    )
}

/// Why a frame cannot be rendered, as a failure; the numbers are counted from 1 as the options do.
fn render_failure(input: &str, err: &RenderError) -> Failure {
    let reason = match err {
        &RenderError::NoWindow { frame, index, .. } => format!(
            "the file has no usable window {} for frame {}",
            index + 1,
            frame + 1
        ),
        &RenderError::NoVoiLut { frame, index, .. } => format!(
            "the file has no usable VOI LUT {} for frame {}",
            index + 1,
            frame + 1
        ),
        err => err.to_string(),
    };
    Failure::cannot_render(input, reason)
}

/// An attribute as the library's messages name it: `Bits Stored (0028,0101)`.
fn named(tag: dcmkit::core::Tag) -> String {
    match dcmkit::dictionary::get(tag) {
        Some(entry) => format!("{} {tag}", entry.name),
        None => tag.to_string(),
    }
}

/// `issue` as a message, with the numbers of windows and lookup tables counted from 1 as the
/// options count them; the library's own text counts from 0.
fn issue_text(issue: &RenderIssue) -> String {
    match issue {
        &RenderIssue::WindowsNotUsable { first, count } => format!(
            "{count} of the windows of {} and {}, the first of them number {}, cannot be used",
            named(tags::WINDOW_CENTER),
            named(tags::WINDOW_WIDTH),
            first + 1
        ),
        &RenderIssue::WindowBelowOne { index, width } => format!(
            "{} number {} is {width}, too narrow for LINEAR; applied with LINEAR_EXACT",
            named(tags::WINDOW_WIDTH),
            index + 1
        ),
        &RenderIssue::LutsNotUsable {
            sequence,
            first,
            count,
        } => format!(
            "{count} of the items of {}, the first of them number {}, hold no lookup table",
            named(sequence),
            first + 1
        ),
        &RenderIssue::LutLength {
            sequence,
            index,
            stated,
            held,
            ..
        } => format!(
            "the lookup table of {}, item {}, has {held} entries, and its descriptor \
             says {stated}",
            named(sequence),
            index + 1
        ),
        &RenderIssue::LutBits {
            sequence,
            index,
            stated,
            used,
            ..
        } => format!(
            "the lookup table of {}, item {}, does not have entries of {stated} bits as \
             its descriptor says; {used} are used",
            named(sequence),
            index + 1
        ),
        &RenderIssue::LutFirstValue {
            sequence,
            index,
            stated,
            used,
            ..
        } if stated == used => format!(
            "the first value mapped by {}, item {}, is {stated} by its VR, which is not \
             the one for the values it is applied to; kept as it is, as the other number does \
             not fit them better",
            named(sequence),
            index + 1
        ),
        &RenderIssue::LutFirstValue {
            sequence,
            index,
            stated,
            used,
            ..
        } => format!(
            "the first value mapped by {}, item {}, is {stated} by its VR; read as \
             {used}, which fits the values it is applied to better",
            named(sequence),
            index + 1
        ),
        other => other.to_string(),
    }
}

/// Whether `output` is the file `input`, best effort: the same path, or both exist and are one
/// file.
fn same_file(input: &std::path::Path, output: &std::path::Path) -> bool {
    if input == output {
        return true;
    }
    match (std::fs::canonicalize(input), std::fs::canonicalize(output)) {
        (Ok(input), Ok(output)) => input == output,
        _ => false,
    }
}

/// Renders and writes as `args` say.
fn run(args: &Args) -> Result<(), Failure> {
    let input = args.input.to_string_lossy();
    let input = input.as_ref();

    if same_file(args.input.as_ref(), args.output.as_ref()) {
        return Err(Failure::cannot_render(
            input,
            "the output is the input file, which is not overwritten",
        ));
    }
    let mut source =
        BufReader::new(File::open(&args.input).map_err(|err| Failure::io(input, err))?);
    let options = ReadOptions::new().with_defer_values_above(DEFER_VALUES_ABOVE);
    let file = read_file_from(&mut source, options).map_err(|err| Failure::io(input, err))?;
    for warning in &file.warnings {
        eprintln!("dcmkit render: warning: {warning}");
    }

    let codecs = CodecRegistry::new();
    let syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
    let frames = ImageFrames::open(&file.dataset, syntax, &codecs, &mut source)
        .map_err(|err| frame_failure(input, &err))?;
    if args.frame > frames.len() {
        return Err(Failure::cannot_render(
            input,
            no_such_frame(args.frame, frames.len()),
        ));
    }
    let renderer =
        Renderer::open(&file.dataset, &mut source).map_err(|err| Failure::io(input, err))?;
    let frame = frames
        .load(args.frame - 1, &mut source)
        .map_err(|err| frame_failure(input, &err))?;

    // Before the picture is allocated.
    let len = renderer
        .rendered_len(&frame)
        .map_err(|err| render_failure(input, &err))?;
    if u64::try_from(len).map_or(true, |len| len > args.max_size) {
        return Err(Failure::cannot_render(
            input,
            format!(
                "the picture takes {len} bytes, over the limit of {} bytes (--max-size)",
                args.max_size
            ),
        ));
    }
    let picture = renderer
        .render(&frame, &args.voi)
        .map_err(|err| render_failure(input, &err))?;

    for issue in picture.applied().issues() {
        eprintln!("dcmkit render: warning: {}", issue_text(issue));
    }
    if let (Some(option), PixelFormat::Rgb8) = (args.voi_option, picture.format()) {
        eprintln!("dcmkit render: warning: {option} has no effect on a color image");
    }

    let png =
        encode(&picture).map_err(|err| Failure::io(input, format!("cannot encode: {err}")))?;
    // Only now, so that a failure above leaves no output behind.
    std::fs::write(&args.output, png).map_err(|err| {
        Failure::io(
            &args.output.to_string_lossy(),
            format!("cannot write: {err}"),
        )
    })
}

/// The PNG file of `picture`: 8 bits, gray or RGB.
fn encode(picture: &dcmkit::codecs::Rendered) -> Result<Vec<u8>, png::EncodingError> {
    let color = match picture.format() {
        PixelFormat::Rgb8 => png::ColorType::Rgb,
        // Gray8, and a format to come that is as likely to be gray as not: the length decides.
        _ => png::ColorType::Grayscale,
    };
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(
        &mut bytes,
        u32::from(picture.columns()),
        u32::from(picture.rows()),
    );
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(picture.pixels())?;
    writer.finish()?;
    Ok(bytes)
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit render");
            stdout.write(&format!("{message}\n"));
            return if stdout.failed() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
        Err((status, message)) => {
            eprintln!("{message}");
            return ExitCode::from(status);
        }
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure { status, message }) => {
            eprintln!("{message}");
            ExitCode::from(status)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_MAX_SIZE, parse_args, parse_size, parse_window};
    use dcmkit::codecs::{Voi, VoiLutFunction, Window};
    use std::ffi::OsString;

    fn parse(args: &[&str]) -> Result<super::Args, (u8, String)> {
        parse_args(args.iter().map(OsString::from))
    }

    fn usage(args: &[&str]) -> String {
        let (status, message) = parse(args).expect_err("is refused");
        assert_eq!(status, 2, "{args:?}");
        message
    }

    // Covers: REQ-TOOL-0011
    #[test]
    fn the_defaults_are_the_first_frame_and_what_the_file_says() {
        let args = parse(&["in.dcm", "out.png"]).expect("parses");
        assert_eq!(args.frame, 1);
        assert_eq!(args.voi, Voi::Default);
        assert_eq!(args.voi_option, None);
        assert_eq!(args.max_size, DEFAULT_MAX_SIZE);
        assert_eq!(
            (args.input.to_str(), args.output.to_str()),
            (Some("in.dcm"), Some("out.png"))
        );
    }

    // Covers: REQ-TOOL-0011
    #[test]
    fn numbers_count_from_1_and_become_indexes_from_0() {
        let args = parse(&["--frame", "3", "--file-window=2", "a", "b"]).expect("parses");
        assert_eq!(args.frame, 3);
        assert_eq!(args.voi, Voi::WindowAt(1));
        let args = parse(&["--file-voi-lut", "1", "a", "b"]).expect("parses");
        assert_eq!(args.voi, Voi::LutAt(0));
        for option in ["--frame", "--file-window", "--file-voi-lut"] {
            assert!(
                usage(&[option, "0", "a", "b"]).contains("counts from 1"),
                "{option}"
            );
            assert!(
                usage(&[option, "x", "a", "b"]).contains("needs a number"),
                "{option}"
            );
            assert!(
                usage(&[option, "-1", "a", "b"]).contains("needs a number"),
                "{option}"
            );
            assert!(usage(&[option]).contains("needs a number"), "{option}");
        }
    }

    // Covers: REQ-TOOL-0011
    #[test]
    fn a_window_has_a_center_a_width_and_perhaps_a_function() {
        let own = Window::new(40.0, 400.0, VoiLutFunction::Linear).expect("window");
        assert_eq!(parse_window("40,400").expect("parses"), own);
        assert_eq!(parse_window(" 40 , 400 ").expect("parses"), own);
        let sigmoid = Window::new(-3.5, 2.0, VoiLutFunction::Sigmoid).expect("window");
        assert_eq!(parse_window("-3.5,2,SIGMOID").expect("parses"), sigmoid);
        let exact = Window::new(0.0, 0.5, VoiLutFunction::LinearExact).expect("window");
        assert_eq!(parse_window("0,0.5,LINEAR_EXACT").expect("parses"), exact);
        let args = parse(&["--window=40,400", "a", "b"]).expect("parses");
        assert_eq!(args.voi, Voi::Window(own));
        for bad in [
            "",
            "40",
            "1,2,3,4",
            "a,2",
            "1,b",
            "1,2,CUBIC",
            "1,2,linear",
            "nan,2",
            "inf,2",
            "1,0",
            "1,0.5",
        ] {
            let (status, message) = parse_window(bad).expect_err(bad);
            assert_eq!(status, 2, "{bad}");
            assert!(message.starts_with("dcmkit render: "), "{bad}: {message}");
        }
    }

    // Covers: REQ-TOOL-0011
    #[test]
    fn at_most_one_option_chooses_the_voi_lut_step() {
        let pairs = [
            ["--values", "--full-range"],
            ["--window=1,2", "--values"],
            ["--file-window=1", "--file-voi-lut=1"],
            ["--full-range", "--window=1,2"],
            ["--values", "--values"],
        ];
        for [first, second] in pairs {
            let message = usage(&[first, second, "a", "b"]);
            assert!(
                message.contains("both choose the VOI LUT step"),
                "{message}"
            );
        }
        assert_eq!(
            parse(&["--values", "a", "b"]).expect("parses").voi,
            Voi::Values
        );
        let args = parse(&["--full-range", "a", "b"]).expect("parses");
        assert_eq!(
            (args.voi, args.voi_option),
            (Voi::FullRange, Some("--full-range"))
        );
    }

    // Covers: REQ-TOOL-0011
    #[test]
    fn a_size_is_bytes_with_binary_units() {
        for (text, bytes) in [
            ("0", 0),
            ("12", 12),
            ("1K", 1024),
            ("1k", 1024),
            ("2M", 2 << 20),
            ("3g", 3 << 30),
        ] {
            assert_eq!(parse_size(text).expect(text), bytes, "{text}");
        }
        for bad in [
            "",
            "K",
            "-1",
            "1.5M",
            "1MB",
            "1 M",
            "+1",
            "99999999999999999999",
            "17179869184G",
            "é",
        ] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse(&["--max-size=1K", "a", "b"])
                .expect("parses")
                .max_size,
            1024
        );
    }

    // Covers: REQ-TOOL-0011
    #[test]
    fn the_operands_are_two_files_and_double_dash_ends_the_options() {
        let args = parse(&["--", "--values", "-"]).expect("parses");
        assert_eq!(
            (args.input.to_str(), args.output.to_str()),
            (Some("--values"), Some("-"))
        );
        assert_eq!(args.voi, Voi::Default);
        assert!(usage(&["a"]).starts_with("usage: dcmkit render"));
        assert!(usage(&[]).starts_with("usage: dcmkit render"));
        assert!(usage(&["a", "b", "c"]).contains("more than two files"));
        assert!(usage(&["--nope", "a", "b"]).contains("unknown option --nope"));
        let (status, help) = parse(&["--help"]).expect_err("help");
        assert_eq!(
            (status, help.starts_with("usage: dcmkit render")),
            (0, true)
        );
    }
}
