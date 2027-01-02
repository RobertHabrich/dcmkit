//! The images of the corpus encoded as JPEG Lossless, selection value 1 (REQ-CODEC-0006, #691), as
//! JPEG-LS (REQ-CODEC-0007, #694) and as JPEG 2000 (REQ-CODEC-0008, #697), by the library: the [`CODECS`].
//!
//! Of each data set with native pixel data that the lossless syntaxes can hold (PS3.5 Table 8.2.1-2 and
//! Table 8.2.3-1, which are the same: grayscale of unsigned or signed samples, and unsigned
//! `PALETTE COLOR`, `RGB` and `YBR_FULL`, of 2 to 16 bits stored in cells of 8 or 16; and Table 8.2.4-1,
//! which has 1 bit and other cells too), items included, the
//! first frame, the one in the middle and the last are encoded as `1.2.840.10008.1.2.4.70`, as
//! `1.2.840.10008.1.2.4.80` and as `1.2.840.10008.1.2.4.90`. A lossless codec has no tolerance, so three
//! things are checked exactly, each by the numbers the samples are (the other bits of a cell are not the sample,
//! PS3.5 §8.1.1, and are not compared):
//! - what the library's decoder makes of the codestream is the frame that was encoded;
//! - with `--interop`, so is what DCMTK's `dcmdjpeg` or `dcmdjpls` and GDCM decode from the image, written
//!   as a Secondary Capture image of one frame, as the manifest's tolerance for all is (0, 0). DCMTK has no
//!   decoder of JPEG 2000;
//!   A refusal that `transcode_peers::limit` knows as a limit of the peer is counted, with its reason, and is
//!   no failure;
//! - a frame the lossless syntaxes cannot hold is refused by the encoder as a typed error, not changed.
//!
//! Whether a frame can be held is decided here from the standard, not by what the encoder says.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use dcmkit::codecs::{
    CodecError, CodecRegistry, Compression, FrameSamples, ImageFrames, Jpeg2000Error, JpegError,
    JpegLsError, PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, SetError};
use dcmkit::parser::{WriteOptions, read_file, write_file};

use super::{Compared, Peers};
use crate::interop;
use crate::pixel_parity::{DCMDJPEG_DCT, DCMDJPLS, DcmtkTool, Found};
use crate::transcode_peers::{Reader, limit};

/// A lossless codec of the library.
pub struct Codec {
    name: &'static str,
    /// The transfer syntax encoded to.
    uid: &'static str,
    /// What the names of its files end with.
    suffix: &'static str,
    /// DCMTK's decoder of it, if it has one.
    pub dcmtk: Option<DcmtkTool>,
    /// Whether the standard permits a frame in it, and the library takes it.
    permitted: fn(&PixelDescription) -> bool,
    /// Whether an error is the one with which its encoder refuses what the standard does not permit.
    refuses: fn(&CodecError) -> bool,
}

pub const CODECS: [Codec; 3] = [
    Codec {
        name: "JPEG Lossless",
        uid: uids::JPEG_LOSSLESS_SV1,
        suffix: "ll",
        dcmtk: Some(DCMDJPEG_DCT),
        permitted,
        refuses: |error| {
            use JpegError::{FloatingPoint, NotPermitted, Precision};
            matches!(
                detail(error),
                Some(NotPermitted { .. } | Precision { .. } | FloatingPoint)
            )
        },
    },
    Codec {
        name: "JPEG-LS",
        uid: uids::JPEGLS_LOSSLESS,
        suffix: "ls",
        dcmtk: Some(DCMDJPLS),
        permitted,
        refuses: |error| {
            use JpegLsError::{FloatingPoint, NotPermitted, Precision};
            matches!(
                detail(error),
                Some(NotPermitted { .. } | Precision { .. } | FloatingPoint)
            )
        },
    },
    Codec {
        name: "JPEG 2000",
        uid: uids::JPEG2000_LOSSLESS,
        suffix: "j2k",
        dcmtk: None,
        permitted: permitted_in_jpeg_2000,
        refuses: |error| {
            use Jpeg2000Error::{FloatingPoint, NotPermitted, SampleSize};
            matches!(
                detail(error),
                Some(NotPermitted { .. } | SampleSize { .. } | FloatingPoint)
            )
        },
    },
];

/// The codec's own error `E` for what it does not support.
fn detail<E: std::error::Error + 'static>(error: &CodecError) -> Option<&E> {
    match error {
        CodecError::Unsupported(detail) => detail.downcast_ref(),
        _ => None,
    }
}

/// What an image is: how many of each were met.
#[derive(Debug, Clone, Default)]
pub struct Tally {
    /// The frames encoded and decoded back by the library.
    frames: usize,
    /// The images they are of.
    images: usize,
    /// The least and the largest ratio.
    ratios: Option<(f64, f64)>,
    /// The Bits Stored of the frames.
    bits: BTreeSet<u16>,
    /// Of grayscale, signed samples, color, and with Bits Stored below the cell.
    signed: usize,
    gray: usize,
    color: usize,
    palette: usize,
    /// Frames in cells wider than their Bits Stored, in which a bit of the cell is not the sample.
    narrower: usize,
    /// The images the lossless syntaxes cannot hold, and the encoder refused as it should.
    refused: usize,
    dcmtk: Compared,
    gdcm: Compared,
    /// The frames that a peer cannot decode for a limit of its own, by the peer and the reason.
    unsupported: BTreeMap<(Reader, &'static str), usize>,
}

/// Why a peer did not give the samples of a frame back.
enum Failure {
    /// It fails, and says this.
    Refused(String),
    /// Anything else, such as other samples.
    Other(String),
}

impl From<String> for Failure {
    fn from(why: String) -> Self {
        Self::Other(why)
    }
}

impl From<&str> for Failure {
    fn from(why: &str) -> Self {
        Self::Other(why.to_owned())
    }
}

impl Tally {
    /// Adds those of another file.
    pub fn join(&mut self, other: &Self) {
        self.frames += other.frames;
        self.images += other.images;
        self.ratios = match (self.ratios, other.ratios) {
            (Some((least, most)), Some((low, high))) => Some((least.min(low), most.max(high))),
            (one, other) => one.or(other),
        };
        self.bits.extend(&other.bits);
        self.signed += other.signed;
        self.gray += other.gray;
        self.color += other.color;
        self.palette += other.palette;
        self.narrower += other.narrower;
        self.refused += other.refused;
        self.dcmtk.join(other.dcmtk);
        self.gdcm.join(other.gdcm);
        for (limit, frames) in &other.unsupported {
            *self.unsupported.entry(*limit).or_default() += frames;
        }
    }

    /// Counts what `reader` made of a frame of `description` in the transfer syntax `uid`. Returns the
    /// problem, if it is one: not where the peer refuses it for a limit that `transcode_peers` knows.
    fn record(
        &mut self,
        reader: Reader,
        uid: &str,
        found: Result<(), Failure>,
        description: &PixelDescription,
    ) -> Option<String> {
        let why = match found {
            Ok(()) => {
                let compared = match reader {
                    Reader::Dcmtk => &mut self.dcmtk,
                    _ => &mut self.gdcm,
                };
                compared.join(Compared {
                    frames: 1,
                    ..Compared::default()
                });
                return None;
            }
            Err(Failure::Refused(why)) => {
                let refused = Found::Refused(why);
                if let Some(limit) = limit(reader, uid, &refused, description) {
                    *self.unsupported.entry((reader, limit)).or_default() += 1;
                    return None;
                }
                refused.describe()
            }
            Err(Failure::Other(why)) => why,
        };
        Some(format!("{} {why}", reader.name()))
    }

    /// For `--report` and the summary.
    pub fn describe(&self, codec: &Codec) -> String {
        let (least, most) = self.ratios.unwrap_or_default();
        let bits: Vec<String> = self.bits.iter().map(u16::to_string).collect();
        let unsupported: Vec<String> = self
            .unsupported
            .iter()
            .map(|((_, limit), frames)| format!(", unsupported: {frames} frame(s), {limit}"))
            .collect();
        format!(
            "{}: {} image(s), {} frame(s) (grayscale {}, of which signed {}, color {}, \
             palette {}, in wider cells {}) of {} bits stored, ratio {least:.1} to {most:.1}, \
             decoded as encoded; {}, {}{}; {} image(s) it cannot hold are refused",
            codec.name,
            self.images,
            self.frames,
            self.gray,
            self.signed,
            self.color,
            self.palette,
            self.narrower,
            if bits.is_empty() {
                "no".to_owned()
            } else {
                bits.join("/")
            },
            exact(&self.dcmtk, "DCMTK"),
            exact(&self.gdcm, "GDCM"),
            unsupported.concat(),
            self.refused
        )
    }

    /// What a run over the whole corpus did not meet, so that it checked nothing of it.
    pub fn vacuous(&self, codec: &Codec) -> Vec<String> {
        let mut missing = Vec::new();
        for (met, what) in [
            (self.gray > 0, "grayscale"),
            (self.color > 0, "color"),
            (self.signed > 0, "signed"),
            (self.narrower > 0, "of fewer bits stored than the cell has"),
            (
                self.bits.iter().any(|bits| *bits > 8),
                "of more than 8 bits",
            ),
            (self.refused > 0, "refused"),
        ] {
            if !met {
                missing.push(format!("no image was encoded as {}, {what}", codec.name));
            }
        }
        missing
    }
}

/// What a peer's comparison came to: every frame it decoded is as it was encoded.
fn exact(compared: &Compared, name: &str) -> String {
    if compared.frames == 0 {
        format!("not compared with {name}")
    } else {
        format!("{name} exact in {} frame(s)", compared.frames)
    }
}

/// Whether PS3.5 Table 8.2.1-2 and Table 8.2.3-1 permit the lossless syntaxes for a frame of
/// `description`, which T.81 §B.2.2 and the second table limit to precisions of 2 to 16 bits.
fn permitted(description: &PixelDescription) -> bool {
    use PhotometricInterpretation::{Monochrome1, Monochrome2, PaletteColor, Rgb, YbrFull};
    let signed = description.sample_type() == SampleType::Signed;
    let unsigned = description.sample_type() == SampleType::Unsigned;
    let cell = matches!(description.bits_allocated(), 8 | 16);
    let bits = (2..=16).contains(&description.bits_stored());
    cell && bits
        && match description.photometric_interpretation() {
            Monochrome1 | Monochrome2 => signed || unsigned,
            PaletteColor | Rgb | YbrFull => unsigned,
            _ => false,
        }
}

/// Whether PS3.5 Table 8.2.4-1 permits JPEG 2000 without a loss for a frame of `description`, and its samples
/// are of the up to 16 bits that the library encodes: the table has up to 38.
pub fn permitted_in_jpeg_2000(description: &PixelDescription) -> bool {
    use PhotometricInterpretation::{Monochrome1, Monochrome2, PaletteColor, Rgb, YbrFull};
    let unsigned = description.sample_type() == SampleType::Unsigned;
    let integers = unsigned || description.sample_type() == SampleType::Signed;
    let cell = description.bits_allocated();
    integers
        && description.bits_stored() <= 16
        && match description.photometric_interpretation() {
            Monochrome1 | Monochrome2 => matches!(cell, 1 | 8 | 16 | 24 | 32 | 40),
            PaletteColor => unsigned && matches!(cell, 8 | 16),
            Rgb | YbrFull => unsigned && matches!(cell, 8 | 16 | 24 | 32 | 40),
            _ => false,
        }
}

/// Encodes the chosen frames of an image with `codec`, and checks what is decoded of them.
pub fn run(
    codec: &Codec,
    frames: &ImageFrames<'_>,
    chosen: &[usize],
    dataset: &Dataset<'_>,
    peers: Option<(&Peers, &str)>,
    tally: &mut Tally,
    problems: &mut Vec<String>,
) {
    let mut counted = false;
    for &index in chosen {
        let Ok(frame) = frames.get(index) else {
            continue;
        };
        let stem = peers.map(|(peers, stem)| (peers, format!("{stem}-{index}-{}", codec.suffix)));
        match encode(
            codec,
            frame.data(),
            frame.description(),
            dataset,
            stem,
            tally,
        ) {
            Ok(true) => {
                if !counted {
                    tally.images += 1;
                    counted = true;
                }
            }
            Ok(false) => tally.refused += 1,
            Err(why) => problems.push(format!(
                "encoded frames: frame {index} as {}: {why}",
                codec.name
            )),
        }
    }
}

/// Encodes a frame with `codec`, if the lossless syntaxes can hold it, and checks it. `false` if they cannot, which
/// the encoder is checked to refuse.
fn encode(
    codec: &Codec,
    data: &[u8],
    description: &PixelDescription,
    dataset: &Dataset<'_>,
    peers: Option<(&Peers, String)>,
    tally: &mut Tally,
) -> Result<bool, String> {
    let codecs = CodecRegistry::new();
    let result = codecs.encode(codec.uid, data, description);
    if !(codec.permitted)(description) {
        return match result {
            Err(error) if (codec.refuses)(&error) => Ok(false),
            other => Err(format!(
                "the standard does not permit it, and the encoder does not refuse it as such: {:?}",
                other.map(|encoded| encoded.codestream_len())
            )),
        };
    }
    let encoded = result.map_err(|error| format!("cannot be encoded: {error}"))?;
    if *encoded.compression() != Compression::Lossless {
        return Err("it does not say that it is lossless".to_owned());
    }
    let original = numbers(data, description)?;
    let ratio = encoded.ratio();
    let fragments = encoded.fragments().concat();
    let file = image(encoded.description(), fragments, dataset)
        .map_err(|error| format!("the image cannot be made: {error}"))?;
    let file = write_file(&file, codec.syntax()?, WriteOptions::new())
        .map_err(|error| format!("cannot be written: {error}"))?
        .bytes;
    let (decoded_as, decoded) = decode(codec, &file)?;
    if decoded.len() != original.len() {
        return Err(format!(
            "it decodes to {} samples of {}",
            decoded.len(),
            original.len()
        ));
    }
    if let Some(at) = original.iter().zip(&decoded).position(|(a, b)| a != b) {
        return Err(format!(
            "sample {at} is {} when decoded, and was {}",
            decoded[at], original[at]
        ));
    }

    tally.frames += 1;
    tally.ratios = Some(tally.ratios.map_or((ratio, ratio), |(least, most)| {
        (least.min(ratio), most.max(ratio))
    }));
    tally.bits.insert(description.bits_stored());
    if description.sample_type() == SampleType::Signed {
        tally.signed += 1;
    }
    match description.photometric_interpretation() {
        PhotometricInterpretation::PaletteColor => tally.palette += 1,
        _ if description.samples_per_pixel() == 1 => tally.gray += 1,
        _ => tally.color += 1,
    }
    if description.bits_stored() < description.bits_allocated() {
        tally.narrower += 1;
    }

    if let Some((peers, stem)) = peers {
        compare(codec, tally, &file, &decoded_as, &original, (peers, &stem))?;
    }
    Ok(true)
}

/// The numbers of the samples of `data`, color by pixel.
fn numbers(data: &[u8], description: &PixelDescription) -> Result<Vec<i32>, String> {
    let samples = FrameSamples::of(data, description).map_err(|error| error.to_string())?;
    samples
        .to_vec(PlanarConfiguration::ColorByPixel)
        .map_err(|error| error.to_string())
}

impl Codec {
    fn syntax(&self) -> Result<TransferSyntax, String> {
        TransferSyntax::from_uid(self.uid).ok_or_else(|| format!("{} is not known", self.uid))
    }
}

/// A Secondary Capture image of one frame, `codestream`, which `description` describes. The attributes
/// of a palette are those of `source`, which has them.
fn image(
    description: &PixelDescription,
    codestream: Vec<u8>,
    source: &Dataset<'_>,
) -> Result<DicomFile<'static>, SetError> {
    let mut image = Dataset::new();
    let class = uids::SECONDARY_CAPTURE_IMAGE_STORAGE;
    image.set_str(tags::SOP_CLASS_UID, class)?;
    image.set_str(tags::SOP_INSTANCE_UID, "2.25.691")?;
    image.set_str(tags::MODALITY, "OT")?;
    let interpretation = description.photometric_interpretation();
    image.set_str(tags::PHOTOMETRIC_INTERPRETATION, interpretation.as_str())?;
    if let Some(order) = description.planar_configuration() {
        let by_plane = order == PlanarConfiguration::ColorByPlane;
        image.set_u16s(tags::PLANAR_CONFIGURATION, &[u16::from(by_plane)])?;
    }
    let signed = description.sample_type() == SampleType::Signed;
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, description.samples_per_pixel()),
        (tags::ROWS, description.rows()),
        (tags::COLUMNS, description.columns()),
        (tags::BITS_ALLOCATED, description.bits_allocated()),
        (tags::BITS_STORED, description.bits_stored()),
        (tags::HIGH_BIT, description.high_bit()),
        (tags::PIXEL_REPRESENTATION, u16::from(signed)),
    ] {
        image.set_u16s(tag, &[value])?;
    }
    if *interpretation == PhotometricInterpretation::PaletteColor {
        for tag in PALETTE {
            if let Some(element) = source.get(tag) {
                image.insert(element.clone().into_owned());
            }
        }
    }
    let pixels = EncapsulatedPixelData::new(vec![], vec![codestream]);
    image.insert(DataElement::encapsulated_pixel_data(pixels));
    Ok(DicomFile::new(FileMeta::default(), image))
}

/// The attributes of a palette (PS3.3 Table C.7-22): a descriptor without the data it
/// describes is not an image, and GDCM crashes on it.
const PALETTE: [dcmkit::core::Tag; 10] = [
    tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
    tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
    tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
    tags::PALETTE_COLOR_LOOKUP_TABLE_UID,
    tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::SEGMENTED_RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::SEGMENTED_GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    tags::SEGMENTED_BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
];

/// The frame of the image in `file` as the library decodes it, in which it finds nothing wrong: its
/// description and the numbers of its samples.
fn decode(codec: &Codec, file: &[u8]) -> Result<(PixelDescription, Vec<i32>), String> {
    let file = read_file(file).map_err(|error| format!("cannot be read as written: {error}"))?;
    let codecs = CodecRegistry::new();
    let frames =
        ImageFrames::of(&file.dataset, codec.uid, &codecs).map_err(|error| error.to_string())?;
    let frame = frames.get(0).map_err(|error| error.to_string())?;
    if let [first, ..] = frame.contradictions() {
        return Err(format!(
            "the codestream contradicts its description: {first}"
        ));
    }
    let numbers = numbers(frame.data(), frame.description())?;
    Ok((frame.description().clone(), numbers))
}

/// Has DCMTK and GDCM, where they are there, decode `file`, whose frame the library decodes to
/// `description`, and checks that their samples are `original`.
///
/// The samples are compared as numbers, as the standard has them: the bits of a cell that are not
/// the sample, which DCMTK leaves as the codestream has them and GDCM fills with the sign of a signed
/// sample, are not (PS3.5 §8.1.1).
fn compare(
    codec: &Codec,
    tally: &mut Tally,
    file: &[u8],
    description: &PixelDescription,
    original: &[i32],
    (peers, stem): (&Peers, &str),
) -> Result<(), String> {
    std::fs::create_dir_all(&peers.work)
        .map_err(|error| format!("{}: {error}", peers.work.display()))?;
    let path: PathBuf = peers.work.join(format!("{stem}.dcm"));
    std::fs::write(&path, file).map_err(|error| format!("{}: {error}", path.display()))?;
    let dcmtk = codec.dcmtk.as_ref().filter(|_| peers.dcmtk.is_ok());
    let found = [
        dcmtk.map(|tool| {
            via_dcmtk(
                (&peers.dcmdump, tool),
                &path,
                stem,
                &peers.work,
                description,
                original,
            )
        }),
        peers.gdcm.is_ok().then(|| {
            via_gdcm(
                (&peers.python, &peers.gdcm_script),
                &path,
                stem,
                &peers.work,
                description,
                original,
            )
        }),
    ];
    let removed = std::fs::remove_file(&path);
    removed.map_err(|error| format!("{}: {error}", path.display()))?;
    let mut problems = Vec::new();
    for (reader, found) in [Reader::Dcmtk, Reader::Gdcm].into_iter().zip(found) {
        if let Some(found) = found {
            problems.extend(tally.record(reader, codec.uid, found, description));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// What a program wrote on its last line of standard error, or how it exited.
fn why(stderr: &[u8], status: &std::process::ExitStatus) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().map(str::trim).rfind(|line| !line.is_empty());
    match line {
        // The assertion with which GDCM aborts names a whole function before its condition.
        Some(line) => line.chars().take(500).collect(),
        None => format!("exits with {status}, and says nothing"),
    }
}

/// Where `samples`, those of a peer, differ from `original`, which says what is wrong.
fn same(samples: &[i32], original: &[i32]) -> Result<(), String> {
    if samples.len() != original.len() {
        return Err(format!(
            "decodes {} samples, and the frame has {}",
            samples.len(),
            original.len()
        ));
    }
    match samples.iter().zip(original).position(|(a, b)| a != b) {
        None => Ok(()),
        Some(at) => Err(format!(
            "differs: sample {at} is {}, and was {}",
            samples[at], original[at]
        )),
    }
}

/// The decoder `tool` of DCMTK, with no conversion of color, over `path`.
fn via_dcmtk(
    (dcmdump, tool): (&str, &DcmtkTool),
    path: &Path,
    stem: &str,
    work: &Path,
    description: &PixelDescription,
    original: &[i32],
) -> Result<(), Failure> {
    let output = work.join(format!("{stem}-dcmtk.dcm"));
    let program = interop::beside_dcmdump(dcmdump, tool.program);
    let ran = interop::peer_process(|| {
        Command::new(&program)
            .args(tool.args)
            .arg(path)
            .arg(&output)
            .output()
    })
    .map_err(|error| format!("cannot run {program}: {error}"))?;
    if !ran.status.success() {
        return Err(Failure::Refused(why(&ran.stderr, &ran.status)));
    }
    let bytes = std::fs::read(&output).map_err(|error| format!("{}: {error}", output.display()))?;
    std::fs::remove_file(&output).map_err(|error| format!("{}: {error}", output.display()))?;
    let file = read_file(&bytes).map_err(|error| format!("output does not read: {error}"))?;
    let theirs = PixelDescription::of(&file.dataset)
        .map_err(|error| format!("output has no description: {error}"))?;
    if (theirs.rows(), theirs.columns(), theirs.samples_per_pixel())
        != (
            description.rows(),
            description.columns(),
            description.samples_per_pixel(),
        )
    {
        return Err("decodes an image of another size".into());
    }
    let value = file
        .dataset
        .get(tags::PIXEL_DATA)
        .and_then(|element| element.value_bytes())
        .ok_or("output has no native Pixel Data")?;
    // A byte of padding may follow the frame.
    let len = usize::try_from(theirs.frame_len().map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())?;
    let value = value
        .get(..len)
        .ok_or("output has less Pixel Data than it says")?;
    Ok(same(&numbers(value, &theirs)?, original)?)
}

/// GDCM's decoding of `path` with `gdcm_decode.py`.
fn via_gdcm(
    (python, script): (&Option<String>, &Path),
    path: &Path,
    stem: &str,
    work: &Path,
    description: &PixelDescription,
    original: &[i32],
) -> Result<(), Failure> {
    let python = python.as_deref().ok_or("has no Python")?;
    let output = work.join(format!("{stem}-gdcm.raw"));
    let ran = interop::peer_process(|| {
        Command::new(python)
            .arg("-I")
            .arg(script)
            .arg(path)
            .arg(&output)
            .output()
    })
    .map_err(|error| format!("cannot run {python}: {error}"))?;
    if !ran.status.success() {
        return Err(Failure::Refused(why(&ran.stderr, &ran.status)));
    }
    let bytes = std::fs::read(&output).map_err(|error| format!("{}: {error}", output.display()))?;
    std::fs::remove_file(&output).map_err(|error| format!("{}: {error}", output.display()))?;
    let line = String::from_utf8_lossy(&ran.stdout);
    let planar = line
        .split_whitespace()
        .find_map(|word| word.strip_prefix("planar="))
        .ok_or_else(|| format!("gdcm_decode.py said {line:?}, with no planar="))?;
    // Its bytes are laid out as it says, in cells as ours are.
    let order = if planar == "1" {
        PlanarConfiguration::ColorByPlane
    } else {
        PlanarConfiguration::ColorByPixel
    };
    let theirs = description
        .clone()
        .with_samples(
            description.samples_per_pixel(),
            description.photometric_interpretation().clone(),
            Some(order),
        )
        .map_err(|error| error.to_string())?;
    let len = theirs.frame_len().map_err(|error| error.to_string())?;
    if usize::try_from(len).ok() != Some(bytes.len()) {
        return Err(format!("decodes {} bytes, and the frame has {len}", bytes.len()).into());
    }
    Ok(same(&numbers(&bytes, &theirs)?, original)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn described(term: &str, bits: u16, allocated: u16, signed: bool) -> PixelDescription {
        let mut image = Dataset::new();
        let samples = if term.starts_with("MONO") || term.starts_with("PALETTE") {
            1
        } else {
            3
        };
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, samples),
            (tags::PLANAR_CONFIGURATION, 0),
            (tags::ROWS, 5),
            (tags::COLUMNS, 8),
            (tags::BITS_ALLOCATED, allocated),
            (tags::BITS_STORED, bits),
            (tags::HIGH_BIT, bits - 1),
            (tags::PIXEL_REPRESENTATION, u16::from(signed)),
        ] {
            image.set_u16s(tag, &[value]).expect("US");
        }
        image
            .set_str(tags::PHOTOMETRIC_INTERPRETATION, term)
            .expect("CS");
        PixelDescription::of(&image).expect("describes")
    }

    /// Samples that go up and down, with noise, as bytes of cells.
    fn bytes(description: &PixelDescription) -> Vec<u8> {
        let len = description.frame_len().expect("a size") as usize;
        let mut noise = 1_u32;
        (0..len)
            .map(|at| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (at % 200) as u8 ^ (noise >> 27) as u8
            })
            .collect()
    }

    // Covers: REQ-CODEC-0006, REQ-CODEC-0007, REQ-CODEC-0008
    #[test]
    fn what_the_standard_permits_is_encoded_and_the_rest_is_refused() {
        for codec in &CODECS {
            let (mut tally, empty) = (Tally::default(), Dataset::new());
            let more = codec.uid == uids::JPEG2000_LOSSLESS;
            for (term, bits, allocated, signed, permitted) in [
                ("MONOCHROME2", 12, 16, true, true),
                ("MONOCHROME1", 8, 8, false, true),
                ("MONOCHROME2", 2, 8, false, true),
                ("RGB", 8, 8, false, true),
                ("YBR_FULL", 16, 16, false, true),
                ("PALETTE COLOR", 16, 16, false, true),
                ("RGB", 8, 8, true, false),
                ("PALETTE COLOR", 8, 8, true, false),
                ("MONOCHROME2", 1, 8, false, more),
                ("MONOCHROME2", 1, 1, false, more),
                ("MONOCHROME2", 12, 32, false, more),
                ("PALETTE COLOR", 12, 32, false, false),
                ("MONOCHROME2", 20, 32, true, false),
                ("YBR_FULL_422", 8, 8, false, false),
            ] {
                let description = described(term, bits, allocated, signed);
                let data = bytes(&description);
                let what = format!("{} {term} {bits}/{allocated} {signed}", codec.name);
                let encoded = encode(codec, &data, &description, &empty, None, &mut tally);
                assert_eq!(encoded, Ok(permitted), "{what}");
            }
            let more = if more { 3 } else { 0 };
            assert_eq!(tally.frames, 6 + more);
            assert_eq!(tally.refused, 0, "counted by the caller");
            assert_eq!(
                (tally.gray, tally.color, tally.palette, tally.signed),
                (3 + more, 2, 1, 1)
            );
            // The one of 1 bit in a cell of 1 fills it.
            assert_eq!(tally.narrower, 2 + more.saturating_sub(1));
        }
    }

    // Covers: REQ-CODEC-0006, REQ-CODEC-0007, REQ-CODEC-0008
    #[test]
    fn a_sample_that_is_not_the_original_is_found() {
        assert_eq!(same(&[1, -2, 3], &[1, -2, 3]), Ok(()));
        assert!(
            same(&[1, -2, 3], &[1, -2, 4])
                .unwrap_err()
                .contains("sample 2")
        );
        assert!(same(&[1, -2], &[1, -2, 3]).is_err());
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn a_known_limit_of_a_peer_is_counted_with_its_reason() {
        let [.., codec] = &CODECS;
        let said = "An invalid logic behavior occurredPF.GetBitsAllocated() == PF.GetBitsStored()";
        let refused = |why: &str| Err(Failure::Refused(why.to_owned()));
        let bit = described("MONOCHROME2", 1, 1, false);
        let byte = described("MONOCHROME2", 8, 8, false);
        let mut tally = Tally::default();
        let mut record =
            |found, description| tally.record(Reader::Gdcm, codec.uid, found, description);
        assert_eq!(record(refused(said), &bit), None);
        assert_eq!(record(Ok(()), &byte), None);
        // Another text, other cells, and samples that are not the original stay problems.
        let problem = |why: &str| Some(format!("GDCM {why}"));
        assert_eq!(record(refused("x"), &bit), problem("refuses (x)"));
        let other_cells = problem(&format!("refuses ({said})"));
        assert_eq!(record(refused(said), &byte), other_cells);
        assert_eq!(record(Err(said.into()), &bit), problem(said));

        let mut all = Tally::default();
        all.join(&tally);
        all.join(&tally);
        let line = all.describe(codec);
        assert!(line.contains("GDCM exact in 2 frame(s), unsupported: 2 frame(s), GDCM 3.2.6"));
    }

    // Covers: REQ-CODEC-0006, REQ-CODEC-0007, REQ-CODEC-0008
    #[test]
    fn a_run_that_met_nothing_is_vacuous() {
        for codec in &CODECS {
            assert_eq!(Tally::default().vacuous(codec).len(), 6);
            let mut tally = Tally::default();
            for (term, bits, allocated, signed) in [
                ("MONOCHROME2", 12, 16, true),
                ("RGB", 8, 8, false),
                ("RGB", 8, 8, true),
            ] {
                let description = described(term, bits, allocated, signed);
                let data = bytes(&description);
                if encode(
                    codec,
                    &data,
                    &description,
                    &Dataset::new(),
                    None,
                    &mut tally,
                ) == Ok(false)
                {
                    tally.refused += 1;
                }
            }
            assert_eq!(tally.vacuous(codec), Vec::<String>::new());
        }
    }
}
