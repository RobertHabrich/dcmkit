//! The images of the corpus encoded as JPEG Baseline by the library (REQ-CODEC-0006, #692), and as
//! JPEG Lossless, JPEG-LS and JPEG 2000, which is in [`lossless`] (#691, #694, #697).
//!
//! Of each data set with native pixel data that JPEG Baseline can hold, unsigned samples of 8 bits in
//! grayscale, RGB or YCbCr, items included, the first frame, the one in the middle and the last are
//! encoded: grayscale once, color as each [`JpegColor`]. Two things are checked.
//!
//! **Against the original** ([`Bounds`]), what the library's own decoder makes of the codestream, at the
//! quality 90, the default, and 100. The bound is not one that was measured and rounded up: it is
//! what the format permits. Quantization changes a coefficient by at most half of its element Q of
//! the table, and the transform of T.81 §A.3.3 is orthonormal, so the squares of the errors of the 64
//! samples of a block add up to at most ΣQ²/4, before the decoder rounds each by at most 1/2, and
//! chrominance that is shared a second time, after the interpolation. The tables
//! are those that the codestream has, and at the quality 100 all elements must be 1, which leaves an
//! encoder no room: a root of the mean square of 1 for grayscale. The bound is for each block by
//! itself, so that one that is wrong does not vanish in a large image. For chrominance the original is
//! brought to the resolution of the codestream and back, in floating-point numbers, apart from the
//! library.
//!
//! **Against DCMTK and GDCM** (`--interop`), for the frames of the instance's own image at the quality
//! 90: each is written to a file, as a Secondary Capture image of one frame, and what the peer decodes
//! must be within the manifest's tolerance for JPEG Baseline of what the library does
//! (`pixel_parity`). The manifest has no place to record an image beyond it.
//!
//! DCMTK and GDCM are looked for each by itself, and one that is missing is named; where `CI` is set,
//! that fails the run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use dcmkit::codecs::{
    CodecRegistry, Compression, FrameSamples, ImageFrames, JpegBaselineEncoder, JpegColor,
    PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType, to_rgb,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{
    DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, SetError, Value,
};
use dcmkit::parser::{WriteOptions, read_file, write_file};

mod lossless;

pub use lossless::permitted_in_jpeg_2000;

use crate::interop;
use crate::manifest::{Entry, Tolerance};
use crate::pixel_parity::{self, DCMDJPEG_DCT, DCMDJPLS, Dcmtk, Found, Frame, Gdcm, Stats};

/// The transfer syntax encoded to.
const SYNTAX: &str = uids::JPEG_BASELINE8_BIT;

/// Its keyword, by which the manifest states the tolerance.
const KEYWORD: &str = "JPEGBaseline8Bit";

/// The qualities the original is compared at, the first the encoder's default, which the peers get.
const QUALITIES: [u8; 2] = [90, 100];

/// What an image is encoded as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Grayscale,
    Ybr422,
    Ybr420,
    Rgb,
}

impl Kind {
    /// The kinds an image of this description is encoded as; none if JPEG Baseline cannot hold it.
    fn of(description: &PixelDescription) -> &'static [Self] {
        use PhotometricInterpretation::{Monochrome1, Monochrome2, Rgb, YbrFull, YbrFull422};
        if description.sample_type() != SampleType::Unsigned || description.bits_stored() != 8 {
            return &[];
        }
        match description.photometric_interpretation() {
            Monochrome1 | Monochrome2 => &[Self::Grayscale],
            Rgb | YbrFull | YbrFull422 => &[Self::Ybr422, Self::Ybr420, Self::Rgb],
            _ => &[],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Grayscale => "grayscale",
            Self::Ybr422 => "YCbCr 4:2:2",
            Self::Ybr420 => "YCbCr 4:2:0",
            Self::Rgb => "RGB",
        }
    }

    fn encoder(self, quality: u8) -> Result<JpegBaselineEncoder, String> {
        let color = match self {
            Self::Grayscale | Self::Ybr422 => JpegColor::Ybr422,
            Self::Ybr420 => JpegColor::Ybr420,
            Self::Rgb => JpegColor::Rgb,
        };
        JpegBaselineEncoder::new()
            .with_quality(quality)
            .map(|encoder| encoder.with_color(color))
            .map_err(|error| error.to_string())
    }

    /// How many pixels a sample of CB and CR covers, across and down.
    fn covered(self) -> (usize, usize) {
        match self {
            Self::Grayscale | Self::Rgb => (1, 1),
            Self::Ybr422 => (2, 1),
            Self::Ybr420 => (2, 2),
        }
    }
}

/// The decoders to compare with, each if it is there, or what is missing.
pub struct Peers {
    dcmtk: Result<Dcmtk, String>,
    gdcm: Result<Gdcm, String>,
    tolerance: Option<Tolerance>,
    /// `dcmdump`, beside which DCMTK's other programs are.
    dcmdump: String,
    /// The Python with `gdcm`, if there is one, and `gdcm_decode.py`.
    python: Option<String>,
    gdcm_script: PathBuf,
    /// Where the images encoded are written, each removed once read.
    work: PathBuf,
}

impl Peers {
    pub fn find(
        tools: &interop::Tools,
        root: &Path,
        tolerances: &BTreeMap<String, Tolerance>,
    ) -> Self {
        let work = interop::absolute(&root.join("target").join("corpus-encoded"));
        Self {
            dcmtk: Dcmtk::find(tools, [&DCMDJPEG_DCT, &DCMDJPLS], &work),
            gdcm: Gdcm::find(tools, root, &work),
            tolerance: tolerances.get(KEYWORD).copied(),
            dcmdump: tools.dcmdump.clone(),
            python: tools.python.clone().ok(),
            gdcm_script: interop::absolute(
                &root.join("corpus").join("harness").join("gdcm_decode.py"),
            ),
            work,
        }
    }

    /// What is missing, a text for each peer.
    pub fn missing(&self) -> Vec<&str> {
        let missing = [self.dcmtk.as_ref().err(), self.gdcm.as_ref().err()];
        missing.into_iter().flatten().map(String::as_str).collect()
    }
}

/// What came of the frames of one or more images encoded as one [`Kind`].
#[derive(Debug, Clone, Default)]
struct Encoded {
    images: usize,
    /// The frames encoded and decoded, at one of [`QUALITIES`] or more.
    frames: usize,
    /// The least and the largest ratio at the default quality.
    ratios: Option<(f64, f64)>,
    /// The largest error of a block as a part of its bound, at each quality.
    of_bound: [f64; 2],
    dcmtk: Compared,
    gdcm: Compared,
}

/// What a comparison with a peer came to.
#[derive(Debug, Clone, Copy, Default)]
struct Compared {
    frames: usize,
    max_abs: u64,
    /// The largest mean squared error of a frame.
    mse: f64,
}

impl Compared {
    fn add(&mut self, stats: &Stats) {
        self.join(Self {
            frames: 1,
            max_abs: stats.max_abs,
            mse: stats.mse(),
        });
    }

    fn join(&mut self, other: Self) {
        self.frames += other.frames;
        self.max_abs = self.max_abs.max(other.max_abs);
        self.mse = self.mse.max(other.mse);
    }

    fn describe(&self, name: &str) -> String {
        if self.frames == 0 {
            return format!("not compared with {name}");
        }
        format!(
            "{name} within {} and a mean squared error of {:.4} in {} frame(s)",
            self.max_abs, self.mse, self.frames
        )
    }
}

impl Encoded {
    fn join(&mut self, other: &Self) {
        self.images += other.images;
        self.frames += other.frames;
        self.ratios = match (self.ratios, other.ratios) {
            (Some((least, most)), Some((low, high))) => Some((least.min(low), most.max(high))),
            (one, other) => one.or(other),
        };
        for (most, other) in self.of_bound.iter_mut().zip(other.of_bound) {
            *most = most.max(other);
        }
        self.dcmtk.join(other.dcmtk);
        self.gdcm.join(other.gdcm);
    }

    fn describe(&self) -> String {
        let (least, most) = self.ratios.unwrap_or_default();
        let [default, best] = self.of_bound.map(|part| 100.0 * part);
        format!(
            "{} image(s), {} frame(s), ratio {least:.1} to {most:.1}, error up to {default:.0}% and \
             {best:.0}% of its bound at quality {} and {}, {}, {}",
            self.images,
            self.frames,
            QUALITIES[0],
            QUALITIES[1],
            self.dcmtk.describe("DCMTK"),
            self.gdcm.describe("GDCM")
        )
    }
}

/// What encoding the images of one file, or of all, came to.
#[derive(Debug, Default)]
pub struct Findings {
    kinds: BTreeMap<Kind, Encoded>,
    /// The images JPEG Baseline cannot hold.
    unsuitable: usize,
    /// The same images as each of [`lossless::CODECS`].
    lossless: [lossless::Tally; lossless::CODECS.len()],
    pub problems: Vec<String>,
}

/// Encodes the images of `file`.
// Covers: REQ-CODEC-0006, REQ-CODEC-0007, REQ-CODEC-0008
pub fn run(entry: &Entry, file: &DicomFile<'_>, peers: Option<&Peers>) -> Findings {
    let mut findings = Findings::default();
    let syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
    let stem = &entry.sha256[..entry.sha256.len().min(16)];
    findings.add(&file.dataset, syntax, peers.map(|peers| (peers, stem)));
    findings.items(&file.dataset, syntax);
    findings
}

impl Findings {
    /// The images in the items of `dataset`, at any depth, without the peers.
    fn items(&mut self, dataset: &Dataset<'_>, syntax: &str) {
        for element in dataset.iter() {
            if let Value::Sequence(items) = &element.value {
                for item in items {
                    self.add(item, syntax, None);
                    self.items(item, syntax);
                }
            }
        }
    }

    /// The image `dataset` itself holds, if its pixel data is native.
    fn add(&mut self, dataset: &Dataset<'_>, syntax: &str, peers: Option<(&Peers, &str)>) {
        let Some(pixels) = dataset.get(tags::PIXEL_DATA) else {
            return;
        };
        if let Value::Encapsulated(_) | Value::DeferredEncapsulated(_) = pixels.value {
            return;
        }
        // What has no description or no frames is for `pixels`. The data set is an image at any depth,
        // whose bytes are native as `NativeFrames` takes them, whatever the transfer syntax.
        let codecs = CodecRegistry::new();
        let Ok(frames) = ImageFrames::of_item(dataset, syntax, &codecs) else {
            return;
        };
        let mut chosen = vec![0, frames.len() / 2, frames.len() - 1];
        chosen.dedup();
        for (codec, tally) in lossless::CODECS.iter().zip(&mut self.lossless) {
            lossless::run(
                codec,
                &frames,
                &chosen,
                dataset,
                peers,
                tally,
                &mut self.problems,
            );
        }
        let mut kinds = BTreeMap::<Kind, Encoded>::new();
        for index in chosen {
            let Ok(frame) = frames.get(index) else {
                continue;
            };
            let suitable = Kind::of(frame.description());
            if suitable.is_empty() {
                self.unsuitable += 1;
                return;
            }
            for kind in suitable {
                let encoded = kinds.entry(*kind).or_default();
                encoded.images = 1;
                let stem = peers.map(|(peers, stem)| (peers, format!("{stem}-{index}")));
                if let Err(why) = encoded.add(*kind, frame.data(), frame.description(), stem) {
                    self.problems.push(format!(
                        "encoded frames: frame {index} as {}: {why}",
                        kind.name()
                    ));
                }
            }
        }
        for (kind, encoded) in kinds {
            self.kinds.entry(kind).or_default().join(&encoded);
        }
    }

    /// Adds those of another file.
    pub fn count(&mut self, other: &Self) {
        for (kind, encoded) in &other.kinds {
            self.kinds.entry(*kind).or_default().join(encoded);
        }
        self.unsuitable += other.unsuitable;
        for (tally, other) in self.lossless.iter_mut().zip(&other.lossless) {
            tally.join(other);
        }
    }

    /// For `--report`.
    pub fn describe(&self) -> String {
        let mut parts: Vec<String> = self
            .kinds
            .iter()
            .map(|(kind, encoded)| format!("{}: {}", kind.name(), encoded.describe()))
            .collect();
        if self.unsuitable > 0 {
            parts.push(format!(
                "{} image(s) JPEG Baseline cannot hold",
                self.unsuitable
            ));
        }
        parts.extend(self.lossless());
        parts.extend(self.problems.iter().cloned());
        parts.join("; ")
    }

    /// What came of each of the lossless codecs.
    fn lossless(&self) -> impl Iterator<Item = String> {
        let codecs = lossless::CODECS.iter().zip(&self.lossless);
        codecs.map(|(codec, tally)| tally.describe(codec))
    }

    pub fn print(&self) {
        println!(
            "corpus: images encoded as JPEG Baseline, {} not, as it cannot hold them:",
            self.unsuitable
        );
        for (kind, encoded) in &self.kinds {
            println!("  {}: {}", kind.name(), encoded.describe());
        }
        for described in self.lossless() {
            println!("corpus: images encoded as {described}");
        }
    }

    /// What a run over the whole corpus did not meet, so that it checked nothing of it.
    pub fn vacuous(&self) -> Vec<String> {
        [Kind::Grayscale, Kind::Ybr422, Kind::Ybr420, Kind::Rgb]
            .into_iter()
            .filter(|kind| !self.kinds.contains_key(kind))
            .map(|kind| format!("no image was encoded as {}", kind.name()))
            .chain(
                (lossless::CODECS.iter().zip(&self.lossless))
                    .flat_map(|(codec, tally)| tally.vacuous(codec)),
            )
            .collect()
    }
}

impl Encoded {
    /// Encodes `frame` as `kind`, and checks what is decoded of it.
    fn add(
        &mut self,
        kind: Kind,
        frame: &[u8],
        description: &PixelDescription,
        peers: Option<(&Peers, String)>,
    ) -> Result<(), String> {
        let original = Original::of(kind, frame, description)?;
        for (at, quality) in QUALITIES.into_iter().enumerate() {
            let codecs = CodecRegistry::new().with_encoder(SYNTAX, kind.encoder(quality)?);
            let encoded = codecs
                .encode(SYNTAX, frame, description)
                .map_err(|error| format!("at quality {quality}: {error}"))?;
            if !matches!(encoded.compression(), Compression::Lossy { method } if method == "ISO_10918_1")
            {
                return Err("it does not say that it is lossy".to_owned());
            }
            let ratio = encoded.ratio();
            if at == 0 {
                self.ratios = Some((ratio, ratio));
            }
            let codestream = encoded.fragments().concat();
            let file = image(encoded.description(), codestream.clone())
                .map_err(|error| format!("the image cannot be made: {error}"))?;
            let file = write_file(&file, jpeg_baseline()?, WriteOptions::new())
                .map_err(|error| format!("cannot be written: {error}"))?
                .bytes;
            let ours = decode(&file).map_err(|why| format!("at quality {quality}: {why}"))?;

            let tables = tables(&codestream).ok_or("the codestream has no quantization tables")?;
            if quality == 100 && tables.iter().flatten().any(|element| *element != 1) {
                return Err("at quality 100, an element of its tables is not 1".to_owned());
            }
            let part = original
                .largest_error(&ours.data, &tables)
                .map_err(|why| format!("at quality {quality}: {why}"))?;
            self.of_bound[at] = self.of_bound[at].max(part);

            if at == 0
                && let Some((peers, stem)) = &peers
            {
                self.compare(kind, &file, &[ours], peers, stem)?;
            }
        }
        self.frames += 1;
        Ok(())
    }

    /// Has the peers there are decode `file`, whose frame the library decodes to `ours`.
    fn compare(
        &mut self,
        kind: Kind,
        file: &[u8],
        ours: &[Frame],
        peers: &Peers,
        stem: &str,
    ) -> Result<(), String> {
        let tolerance = peers
            .tolerance
            .as_ref()
            .ok_or_else(|| format!("the manifest states no tolerance for {KEYWORD}"))?;
        std::fs::create_dir_all(&peers.work)
            .map_err(|error| format!("{}: {error}", peers.work.display()))?;
        let stem = format!("{stem}-{kind:?}");
        let path = peers.work.join(format!("{stem}.dcm"));
        std::fs::write(&path, file).map_err(|error| format!("{}: {error}", path.display()))?;
        let found = [
            peers.dcmtk.as_ref().ok().map(|dcmtk| {
                pixel_parity::via_dcmtk(dcmtk, &DCMDJPEG_DCT, &path, &stem, ours, tolerance)
            }),
            peers
                .gdcm
                .as_ref()
                .ok()
                .map(|gdcm| pixel_parity::via_gdcm(gdcm, &path, &stem, ours, tolerance)),
        ];
        let removed = std::fs::remove_file(&path);
        removed.map_err(|error| format!("{}: {error}", path.display()))?;
        let mut problems = Vec::new();
        for ((name, compared), found) in [("DCMTK", &mut self.dcmtk), ("GDCM", &mut self.gdcm)]
            .into_iter()
            .zip(found)
        {
            match found {
                None => {}
                Some(Found::Within(stats)) => compared.add(&stats),
                Some(found) => problems.push(format!("{name} {}", found.describe())),
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }
}

fn jpeg_baseline() -> Result<TransferSyntax, String> {
    TransferSyntax::from_uid(SYNTAX).ok_or_else(|| format!("{SYNTAX} is not known"))
}

/// A Secondary Capture image of one frame, `codestream`, which `description` describes.
fn image(
    description: &PixelDescription,
    codestream: Vec<u8>,
) -> Result<DicomFile<'static>, SetError> {
    let mut image = Dataset::new();
    let class = uids::SECONDARY_CAPTURE_IMAGE_STORAGE;
    image.set_str(tags::SOP_CLASS_UID, class)?;
    image.set_str(tags::SOP_INSTANCE_UID, "2.25.692")?;
    image.set_str(tags::MODALITY, "OT")?;
    let interpretation = description.photometric_interpretation().as_str();
    image.set_str(tags::PHOTOMETRIC_INTERPRETATION, interpretation)?;
    if let Some(order) = description.planar_configuration() {
        let by_plane = order == PlanarConfiguration::ColorByPlane;
        image.set_u16s(tags::PLANAR_CONFIGURATION, &[u16::from(by_plane)])?;
    }
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, description.samples_per_pixel()),
        (tags::ROWS, description.rows()),
        (tags::COLUMNS, description.columns()),
        (tags::BITS_ALLOCATED, description.bits_allocated()),
        (tags::BITS_STORED, description.bits_stored()),
        (tags::HIGH_BIT, description.high_bit()),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        image.set_u16s(tag, &[value])?;
    }
    let pixels = EncapsulatedPixelData::new(vec![], vec![codestream]);
    image.insert(DataElement::encapsulated_pixel_data(pixels));
    Ok(DicomFile::new(FileMeta::default(), image))
}

/// The frame of the image in `file` as the library decodes it, in which it finds nothing wrong.
fn decode(file: &[u8]) -> Result<Frame, String> {
    let file = read_file(file).map_err(|error| format!("cannot be read as written: {error}"))?;
    let codecs = CodecRegistry::new();
    let frames =
        ImageFrames::of(&file.dataset, SYNTAX, &codecs).map_err(|error| error.to_string())?;
    let frame = frames.get(0).map_err(|error| error.to_string())?;
    if let [first, ..] = frame.contradictions() {
        return Err(format!(
            "the codestream contradicts its description: {first}"
        ));
    }
    Frame::of(frame).ok_or_else(|| "it has no layout of samples".to_owned())
}

/// The quantization table of each component, by the segments of the codestream up to its frame header
/// (T.81 §B.2.2, §B.2.4.1), with elements of 8 bits.
fn tables(codestream: &[u8]) -> Option<Vec<[u8; 64]>> {
    let mut defined = BTreeMap::new();
    let mut rest = codestream.strip_prefix(&[0xFF, 0xD8])?;
    loop {
        let [0xFF, marker, high, low, after @ ..] = rest else {
            return None;
        };
        let len = usize::from(u16::from_be_bytes([*high, *low])).checked_sub(2)?;
        let (parameters, after) = after.split_at_checked(len)?;
        rest = after;
        match marker {
            0xDB => {
                let (tables, []) = parameters.as_chunks::<65>() else {
                    return None;
                };
                for [destination, elements @ ..] in tables {
                    defined.insert(*destination, *elements);
                }
            }
            0xC0 => {
                let components = parameters.get(6..)?.as_chunks::<3>().0;
                return components
                    .iter()
                    .map(|[_, _, destination]| defined.get(destination).copied())
                    .collect();
            }
            _ => {}
        }
    }
}

/// A frame as the codestream should have it, in numbers that are not rounded.
struct Original {
    kind: Kind,
    rows: usize,
    columns: usize,
    /// The samples of each component, one for each pixel.
    planes: Vec<Vec<f64>>,
    /// Whether the encoder rounded the color of each pixel.
    converted: bool,
}

impl Original {
    fn of(kind: Kind, frame: &[u8], description: &PixelDescription) -> Result<Self, String> {
        let text = |error: &dyn std::fmt::Display| error.to_string();
        let of = description.photometric_interpretation();
        let rgb = *of == PhotometricInterpretation::Rgb;
        let (frame, description) = if kind == Kind::Rgb {
            let (frame, description) = to_rgb(frame, description).map_err(|e| text(&e))?;
            (frame, description)
        } else {
            (frame.into(), description.clone())
        };
        let samples = FrameSamples::of(&frame, &description).map_err(|e| text(&e))?;
        let samples: Vec<u8> = samples
            .to_vec(PlanarConfiguration::ColorByPixel)
            .map_err(|e| text(&e))?;
        let converted = rgb && matches!(kind, Kind::Ybr422 | Kind::Ybr420);
        let count = usize::from(description.samples_per_pixel());
        let mut planes = vec![Vec::with_capacity(samples.len() / count); count];
        for pixel in samples.chunks_exact(count) {
            let pixel: Vec<f64> = pixel.iter().map(|sample| f64::from(*sample)).collect();
            let pixel = match pixel[..] {
                // PS3.3 §C.7.6.3.1.2.
                [r, g, b] if converted => vec![
                    0.2990 * r + 0.5870 * g + 0.1140 * b,
                    -0.1687 * r - 0.3313 * g + 0.5000 * b + 128.0,
                    0.5000 * r - 0.4187 * g - 0.0813 * b + 128.0,
                ],
                _ => pixel,
            };
            for (plane, sample) in planes.iter_mut().zip(pixel) {
                plane.push(sample);
            }
        }
        let (rows, columns) = (description.rows().into(), description.columns().into());
        for plane in planes.iter_mut().skip(1) {
            *plane = shared(plane, (rows, columns), kind.covered());
        }
        Ok(Self {
            kind,
            rows,
            columns,
            planes,
            converted,
        })
    }

    /// The largest error in `decoded`, color-by-pixel, of a block as a part of what `tables`, that of
    /// each component, permit: an error if one is over it.
    fn largest_error(&self, decoded: &[u8], tables: &[[u8; 64]]) -> Result<f64, String> {
        let count = self.planes.len();
        if decoded.len() != self.rows * self.columns * count || tables.len() != count {
            return Err("it has another size or number of components".to_owned());
        }
        let mut largest = 0.0_f64;
        for (component, (plane, table)) in self.planes.iter().zip(tables).enumerate() {
            let (across, down) = if component == 0 {
                (1, 1)
            } else {
                self.kind.covered()
            };
            let bounds = Bounds::of(table, (across, down), self.converted);
            for top in (0..self.rows).step_by(8 * down) {
                for left in (0..self.columns).step_by(8 * across) {
                    let (mut squares, mut samples) = (0.0, 0.0);
                    for row in top..(top + 8 * down).min(self.rows) {
                        for column in left..(left + 8 * across).min(self.columns) {
                            let at = row * self.columns + column;
                            let error = f64::from(decoded[at * count + component]) - plane[at];
                            squares += error * error;
                            samples += 1.0;
                        }
                    }
                    let part = squares.sqrt() / bounds.root_of_squares(samples);
                    if part > 1.0 {
                        return Err(format!(
                            "component {component} is off by {:.3} on the mean around row {top}, \
                             column {left}, {part:.2} times what its quantization permits",
                            (squares / samples).sqrt()
                        ));
                    }
                    largest = largest.max(part);
                }
            }
        }
        Ok(largest)
    }
}

/// What the errors of the samples in a block, and in the pixels it covers, can be.
struct Bounds {
    /// The largest sum of the squares of the errors that quantization makes there.
    quantized: f64,
    /// How far a sample is rounded, in all.
    rounded: f64,
}

impl Bounds {
    /// Those of a component with this quantization `table`, whose samples cover so many pixels across
    /// and down.
    ///
    /// The errors of a block have squares that add up to ΣQ²/4 at most. Where a sample covers two
    /// pixels in a direction, a decoded one is between two of the codestream, 3/4 of the nearer and
    /// 1/4 of the other. The square of such a mean is at most the same mean of the squares, and the
    /// parts that a sample of the block itself has in all pixels add up to 2 at most, those of one in
    /// the block before and after to 1/4 in the pixels of this block. So the squares over the pixels
    /// that a block covers add up to 2.5 times those of a block, for each such direction.
    ///
    /// The decoder rounds a sample of the codestream by 1/2 at most, or 0.502, as its factors are
    /// rounded, and where samples are shared, what it interpolates from them by 1/2 again. An encoder
    /// that converts the color rounds by 1/2 before.
    fn of(table: &[u8; 64], (across, down): (usize, usize), converted: bool) -> Self {
        let block: f64 = table
            .iter()
            .map(|element| f64::from(*element).powi(2) / 4.0)
            .sum();
        let shared = [across, down].map(|covered| if covered > 1 { 2.5 } else { 1.0 });
        Self {
            quantized: block * shared[0] * shared[1],
            rounded: 0.502
                + [across * down > 1, converted]
                    .map(|is| if is { 0.5 } else { 0.0 })
                    .iter()
                    .sum::<f64>(),
        }
    }

    /// The largest root of the sum of the squares of the errors of so many `samples`: by the triangle
    /// inequality, that of the quantization and that of the rounding.
    fn root_of_squares(&self, samples: f64) -> f64 {
        self.quantized.sqrt() + self.rounded * samples.sqrt()
    }
}

/// `plane`, of `rows` by `columns` samples, with only the mean of each `covered` pixels, across and
/// down, and what is between two of them on the line from one to the other, as JFIF has it.
fn shared(plane: &[f64], (rows, columns): (usize, usize), covered: (usize, usize)) -> Vec<f64> {
    let line = |samples: &[f64], covered: usize| -> Vec<f64> {
        if covered == 1 {
            return samples.to_vec();
        }
        // The last pixel stands for those beyond the image.
        let last = samples.last().copied().unwrap_or_default();
        let means: Vec<f64> = samples
            .chunks(2)
            .map(|two| (two[0] + two.get(1).copied().unwrap_or(last)) / 2.0)
            .collect();
        (0..samples.len())
            .map(|at| {
                let near = at / 2;
                let other = if at % 2 == 0 {
                    near.saturating_sub(1)
                } else {
                    (near + 1).min(means.len() - 1)
                };
                0.75 * means[near] + 0.25 * means[other]
            })
            .collect()
    };
    let across: Vec<f64> = plane
        .chunks(columns)
        .flat_map(|samples| line(samples, covered.0))
        .collect();
    let mut both = across.clone();
    if covered.1 > 1 {
        for column in 0..columns {
            let samples: Vec<f64> = (0..rows)
                .map(|row| across[row * columns + column])
                .collect();
            for (row, sample) in line(&samples, covered.1).into_iter().enumerate() {
                both[row * columns + column] = sample;
            }
        }
    }
    both
}

#[cfg(test)]
mod tests {
    use super::*;

    fn described(term: &str, (rows, columns): (u16, u16), bits: u16) -> PixelDescription {
        let mut image = Dataset::new();
        let samples = if term.starts_with("MONO") { 1 } else { 3 };
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, samples),
            (tags::PLANAR_CONFIGURATION, 0),
            (tags::ROWS, rows),
            (tags::COLUMNS, columns),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, bits),
            (tags::HIGH_BIT, bits - 1),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            image.set_u16s(tag, &[value]).expect("US");
        }
        image
            .set_str(tags::PHOTOMETRIC_INTERPRETATION, term)
            .expect("CS");
        PixelDescription::of(&image).expect("describes")
    }

    /// Samples that go up and down, with noise.
    fn samples(len: usize) -> Vec<u8> {
        let mut noise = 1_u32;
        (0..len)
            .map(|at| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (at % 200) as u8 + (noise >> 27) as u8
            })
            .collect()
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn every_kind_is_within_its_bound() {
        for (term, kinds) in [("MONOCHROME2", 1), ("RGB", 3), ("YBR_FULL", 3)] {
            let description = described(term, (21, 35), 8);
            assert_eq!(Kind::of(&description).len(), kinds);
            let frame = samples(description.frame_len().expect("a size") as usize);
            for kind in Kind::of(&description) {
                let mut encoded = Encoded::default();
                encoded
                    .add(*kind, &frame, &description, None)
                    .expect("within the bound");
                assert!(encoded.of_bound.iter().all(|part| *part > 0.1));
            }
        }
        assert!(Kind::of(&described("MONOCHROME2", (2, 2), 7)).is_empty());
        assert!(Kind::of(&described("HSV", (2, 2), 8)).is_empty());
    }

    /// Errors of the kind an encoder could have, which every decoder would show alike.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_frame_that_is_a_little_wrong_is_over_the_bound() {
        let description = described("MONOCHROME2", (24, 32), 8);
        let frame = samples(24 * 32);
        let original = Original::of(Kind::Grayscale, &frame, &description).expect("samples");
        let ones = [[1; 64]];
        assert!(original.largest_error(&frame, &ones).expect("the same") < 1e-9);
        // One block brighter by 2.
        let mut brighter = frame.clone();
        for row in 8..16 {
            for sample in &mut brighter[row * 32 + 16..row * 32 + 24] {
                *sample += 2;
            }
        }
        let error = original.largest_error(&brighter, &ones).unwrap_err();
        assert!(error.contains("row 8, column 16"), "{error}");
        // A shift by a pixel.
        let shifted: Vec<u8> = [&frame[1..], &frame[..1]].concat();
        assert!(original.largest_error(&shifted, &ones).is_err());
        // CB for CR.
        let description = described("RGB", (24, 32), 8);
        let frame = samples(24 * 32 * 3);
        let original = Original::of(Kind::Ybr422, &frame, &description).expect("samples");
        let decoded: Vec<u8> = (0..24 * 32)
            .flat_map(|at| [0, 2, 1].map(|component| original.planes[component][at].round() as u8))
            .collect();
        assert!(original.largest_error(&decoded, &[[1; 64]; 3]).is_err());
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn chrominance_is_shared_and_interpolated() {
        let line = [10.0, 20.0, 30.0, 50.0, 90.0];
        // The means are 15, 40 and 90.
        let expected = [15.0, 21.25, 33.75, 52.5, 77.5];
        assert_eq!(shared(&line, (1, 5), (2, 1)), expected);
        let square = [0.0, 4.0, 8.0, 12.0];
        assert_eq!(shared(&square, (2, 2), (2, 2)), [6.0; 4]);
        assert_eq!(shared(&line, (5, 1), (1, 1)), line);
    }

    #[test]
    fn the_tables_are_those_of_each_component() {
        let table = |destination: u8, element: u8| {
            let mut segment = vec![0xFF, 0xDB, 0, 67, destination];
            segment.extend([element; 64]);
            segment
        };
        let frame = [0xFF, 0xC0, 0, 14, 8, 0, 1, 0, 1, 2, 1, 0x11, 1, 2, 0x11, 0];
        let stream = [&[0xFF, 0xD8][..], &table(0, 3), &table(1, 5), &frame].concat();
        assert_eq!(tables(&stream), Some(vec![[5; 64], [3; 64]]));
        assert_eq!(tables(&stream[..80]), None);
    }
}
