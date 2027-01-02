//! Every image of the corpus taken to the transfer syntaxes the library encodes and back
//! (REQ-CODEC-0011, #699).
//!
//! Every file that parses is transcoded with `dcmkit::codecs::Transcoder` to each transfer syntax that
//! the library has an encoder for ([`TARGETS`]: Encapsulated Uncompressed, RLE Lossless, JPEG Lossless
//! `.57` and `.70`, JPEG-LS Lossless, JPEG 2000 Lossless, and JPEG Baseline), from whatever transfer syntax
//! it is in, and the result to Explicit VR Little Endian, all frames of it. A file is compared as what it is in Explicit VR
//! Little Endian: an uncompressed one is taken there by the parser's transcoding, which is checked by
//! itself (`transcode`).
//!
//! What is checked of a result:
//! - its frames are as many as those of the source, and each is as its attributes say: decoding it finds
//!   no contradiction;
//! - each frame is described as that of the source is: its size, its samples per pixel, their Bits Stored
//!   and sign, and the Photometric Interpretation, but for the changes that the target asks for, which
//!   are worked out here. Back in native form it is described as in the result, cells included;
//! - after a lossless compression, each sample is the number it was, by the library's decoder, both in the
//!   result and back in native form, and the SOP Instance UID stays, as does what is said of a loss,
//!   unless the source does not say that it is lossy;
//! - after a lossy one, the native form has the samples that the result decodes to; Lossy Image
//!   Compression is 01, with a method and a ratio at the same place, the last; Image Type says `DERIVED`;
//!   the SOP Instance UID is another, in the File Meta Information too, and the last item of Source Image
//!   Sequence names the one before;
//! - every other element is as it was, at any depth, but for a data-set Group Length, and for compressed
//!   images in items, which are native, with the samples and the description they had;
//! - under `--interop`, DCMTK, GDCM and pydicom decode the result where they have a decoder for its
//!   transfer syntax, and what they decode is the samples of the source (the library's decoding of the
//!   result, within the tolerance of the manifest, for JPEG Baseline): see `transcode_peers`.
//!
//! Where there is no result, the reason has to be the one expected of the file, which is worked out here:
//! no Pixel Data, one run of bytes in place of fragments, a Media Storage Directory, a frame that cannot be had, or one that the target cannot
//! hold by PS3.5 Tables 8.2.1-1, 8.2.1-2, 8.2.2-1, 8.2.3-1 and 8.2.4-1 (or §8.2, Annex A.4.11). Each is counted.

use std::collections::BTreeMap;
use std::fmt;

use dcmkit::codecs::{
    CodecError, CodecRegistry, FrameSamples, ImageFrameError, ImageFrames, ImageTranscodeError,
    PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType, TranscodeIssue,
    Transcoded, Transcoder,
};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, Value};
use dcmkit::parser::{TranscodeError, WriteError, WriteOptions, read_file, transcode};

use crate::transcode_peers::{self, Peers, Readings};

const NATIVE: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

/// What the images are taken to: the name and the UID of each transfer syntax the library encodes,
/// but for the one it writes as it reads (`target`). A test asserts that the default registry has an
/// encoder for no other, so that one added there fails until its row is here; the peers that decode it
/// are in `pixel_parity::SYNTAXES` (`transcode_peers`).
pub const TARGETS: [(&str, &str); 7] = [
    (
        "Encapsulated Uncompressed",
        uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
    ),
    ("RLE Lossless", uids::RLE_LOSSLESS),
    ("JPEG Lossless", uids::JPEG_LOSSLESS),
    ("JPEG Lossless SV1", uids::JPEG_LOSSLESS_SV1),
    ("JPEG-LS Lossless", uids::JPEGLS_LOSSLESS),
    ("JPEG 2000 Lossless", uids::JPEG2000_LOSSLESS),
    ("JPEG Baseline", uids::JPEG_BASELINE8_BIT),
];

/// The target at `index` of [`TARGETS`]: its name and UID.
pub fn target(index: usize) -> Option<(&'static str, &'static str)> {
    TARGETS.get(index).copied()
}

/// The attributes that describe the pixel data, which can change with its encoding.
const DESCRIPTION: [Tag; 15] = [
    tags::SAMPLES_PER_PIXEL,
    tags::PHOTOMETRIC_INTERPRETATION,
    tags::PLANAR_CONFIGURATION,
    tags::NUMBER_OF_FRAMES,
    tags::ROWS,
    tags::COLUMNS,
    tags::BITS_ALLOCATED,
    tags::BITS_STORED,
    tags::HIGH_BIT,
    tags::PIXEL_REPRESENTATION,
    tags::EXTENDED_OFFSET_TABLE,
    tags::EXTENDED_OFFSET_TABLE_LENGTHS,
    tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
    tags::LOSSY_IMAGE_COMPRESSION,
    tags::PIXEL_DATA,
];

/// Those that say of a lossy compression what it was, or, for a source that does not say it is lossy.
const LOSS: [Tag; 7] = [
    tags::LOSSY_IMAGE_COMPRESSION_RATIO,
    tags::LOSSY_IMAGE_COMPRESSION_METHOD,
    tags::IMAGE_TYPE,
    tags::SOP_INSTANCE_UID,
    tags::DERIVATION_DESCRIPTION,
    tags::DERIVATION_CODE_SEQUENCE,
    tags::SOURCE_IMAGE_SEQUENCE,
];

/// Why a file has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reason {
    NoPixelData,
    Directory,
    /// No SOP Class or Instance UID in the data set or the File Meta Information.
    NoSopUid,
    /// The pixel data is one run of bytes under a compressed transfer syntax.
    NotEncapsulated,
    /// The samples are floating-point numbers.
    FloatingPoint,
    /// A frame cannot be had, for want of a decoder.
    NoDecoder,
    /// Or for another reason.
    NoFrame,
    /// The target cannot hold a frame.
    CannotHold,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoPixelData => "without pixel data",
            Self::Directory => "a directory",
            Self::NoSopUid => "without a SOP UID",
            Self::NotEncapsulated => "compressed without fragments",
            Self::FloatingPoint => "floating-point",
            Self::NoDecoder => "without a decoder",
            Self::NoFrame => "with a frame that cannot be had",
            Self::CannotHold => "it cannot hold",
        })
    }
}

impl Reason {
    /// The one `error` gives, if it is one of these.
    fn of(error: &ImageTranscodeError) -> Option<Self> {
        Some(match error {
            ImageTranscodeError::NoPixelData => Self::NoPixelData,
            ImageTranscodeError::NotEncapsulated { .. } => Self::NotEncapsulated,
            ImageTranscodeError::FloatingPoint { .. } => Self::FloatingPoint,
            ImageTranscodeError::Write(TranscodeError::Write(error)) => match error {
                WriteError::DirectoryTransferSyntax { .. } => Self::Directory,
                WriteError::MissingSopClassUid | WriteError::MissingSopInstanceUid => {
                    Self::NoSopUid
                }
                _ => return None,
            },
            ImageTranscodeError::Image { source, .. } => match source {
                ImageFrameError::Codec {
                    source: CodecError::NoDecoder { .. },
                    ..
                } => Self::NoDecoder,
                _ => Self::NoFrame,
            },
            ImageTranscodeError::Encode {
                source: CodecError::Unsupported(_),
                ..
            } => Self::CannotHold,
            _ => return None,
        })
    }
}

/// The trips to one target.
#[derive(Debug, Clone, Default)]
struct Trips {
    images: usize,
    frames: usize,
    refused: BTreeMap<Reason, usize>,
    /// The images with something else than 0 or the sign outside Bits Stored, which was dropped.
    unused_bits: usize,
    /// The native ones whose chrominance was repeated.
    repeated: usize,
    /// Those that did not say they were lossy.
    not_stated: usize,
    /// Those whose attributes were corrected.
    corrected: usize,
    /// Those with a frame whose samples cannot be read as numbers, so that all but the samples was
    /// compared. They are not among `images`.
    without_samples: usize,
}

/// What the check found of one file, or of all.
#[derive(Debug, Clone, Default)]
pub struct Findings {
    trips: BTreeMap<usize, Trips>,
    /// Compressed images in items that are native in the results.
    icons: usize,
    /// The files without a SOP UID, which got one.
    without_uid: usize,
    /// What DCMTK, GDCM and pydicom made of the results (`transcode_peers`), under `--interop`.
    readings: Readings,
    pub problems: Vec<String>,
}

impl Findings {
    /// Adds those of another file, but for its problems.
    pub fn count(&mut self, other: &Self) {
        for (target, trips) in &other.trips {
            let all = self.trips.entry(*target).or_default();
            all.images += trips.images;
            all.frames += trips.frames;
            all.unused_bits += trips.unused_bits;
            all.repeated += trips.repeated;
            all.not_stated += trips.not_stated;
            all.corrected += trips.corrected;
            all.without_samples += trips.without_samples;
            for (reason, count) in &trips.refused {
                *all.refused.entry(*reason).or_default() += count;
            }
        }
        self.icons += other.icons;
        self.without_uid += other.without_uid;
        self.readings.count(&other.readings);
    }

    fn lines(&self) -> impl Iterator<Item = String> {
        self.trips.iter().flat_map(|(target, trips)| {
            let refused: Vec<String> = trips
                .refused
                .iter()
                .map(|(reason, count)| format!("{count} {reason}"))
                .collect();
            let refused = if refused.is_empty() {
                "none".to_owned()
            } else {
                refused.join(", ")
            };
            let line = format!(
                "{}: {} image(s), {} frame(s), there and back; {} with corrected attributes, {} with \
                 repeated chrominance, {} with bits dropped that mean nothing, {} with a loss now \
                 stated; {} more without samples to compare; refused as expected: {refused}",
                TARGETS[*target].0,
                trips.images,
                trips.frames,
                trips.corrected,
                trips.repeated,
                trips.unused_bits,
                trips.not_stated,
                trips.without_samples,
            );
            // Decoded by the peers, each in a line of its own.
            let peers = self.readings.lines(*target);
            std::iter::once(line).chain(peers.into_iter().map(|line| format!("  decoded by {line}")))
        })
    }

    /// For `--report`.
    pub fn describe(&self) -> String {
        self.lines()
            .chain(self.problems.iter().cloned())
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub fn print(&self) {
        println!(
            "corpus: images transcoded to compressed transfer syntaxes and back, {} compressed image(s) \
             in items made native; {} file(s) without a SOP UID refused, and given one:",
            self.icons, self.without_uid
        );
        for line in self.lines() {
            println!("  {line}");
        }
    }

    /// What a run over the whole corpus did not meet, so that it checked nothing of it.
    pub fn vacuous(&self) -> Vec<String> {
        let all = |count: fn(&Trips) -> usize| self.trips.values().map(count).sum::<usize>();
        let mut missing: Vec<String> = TARGETS
            .iter()
            .enumerate()
            .filter(|(target, _)| self.trips.get(target).is_none_or(|trips| trips.images == 0))
            .map(|(_, (name, _))| format!("no image was transcoded to {name}"))
            .collect();
        missing.extend(self.readings.vacuous(&TARGETS));
        for (met, what) in [
            (self.icons, "compressed image in an item"),
            (all(|trips| trips.repeated), "native YBR_FULL_422 image"),
            (all(|trips| trips.not_stated), "loss that was not stated"),
            (all(|trips| trips.corrected), "corrected attribute"),
            (
                all(|trips| trips.refused.get(&Reason::CannotHold).copied().unwrap_or(0)),
                "image a target cannot hold",
            ),
        ] {
            if met == 0 {
                missing.push(format!("no {what} was transcoded"));
            }
        }
        missing
    }
}

/// Transcodes `file`, and checks the results. One without SOP UIDs, as a bare data set can be, is
/// refused, and is then given some.
///
/// Under `--interop`, `peers` decode each result: DCMTK, GDCM and pydicom, as far as the table says they
/// decode its transfer syntax. `stem` names the files they are given, different for each file.
pub fn run(file: &DicomFile<'_>, peers: Option<(&Peers, &str)>) -> Findings {
    if refusal(file, None, "") != Some(Reason::NoSopUid) {
        return trips(file, peers);
    }
    let result = Transcoder::default().transcode(file, compressed(TARGETS[0].1));
    let refused = matches!(&result, Err(error) if Reason::of(error) == Some(Reason::NoSopUid));
    let mut findings = trips(&with_uids(file), peers);
    findings.without_uid = 1;
    if !refused {
        let problem = "transcoded without a SOP UID, it is not refused for that";
        findings.problems.push(problem.to_owned());
    }
    findings
}

/// The transfer syntax with the UID `uid`, one of [`TARGETS`].
fn compressed(uid: &str) -> TransferSyntax {
    TransferSyntax::from_uid(uid).expect("a target is a transfer syntax the library knows")
}

/// `file` with a SOP Class and Instance UID in the File Meta Information.
fn with_uids<'a>(file: &DicomFile<'a>) -> DicomFile<'a> {
    let mut meta = file.meta.elements().clone();
    for (tag, uid) in [
        (
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
        ),
        (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "2.25.699"),
    ] {
        meta.insert(DataElement::bytes(tag, Vr::Ui, uid.as_bytes()));
    }
    let mut file = file.clone();
    file.meta = FileMeta::new(meta);
    file
}

fn trips(file: &DicomFile<'_>, peers: Option<(&Peers, &str)>) -> Findings {
    let mut findings = Findings::default();
    let readers = peers.map(|(peers, _)| peers.present());
    if let Some(readers) = &readers {
        findings.readings.ask(readers);
    }
    let Some(from) = file.meta.transfer_syntax() else {
        return findings;
    };
    let options = WriteOptions::pass_through();
    // As it is in Explicit VR Little Endian, its image aside.
    let native = if from.is_encapsulated() {
        None
    } else {
        transcode(file, NATIVE, options).ok()
    };
    let native = native
        .as_ref()
        .and_then(|native| read_file(&native.bytes).ok());
    let baseline = &native.as_ref().unwrap_or(file).dataset;

    findings.icons = compressed_items(&file.dataset);
    let image = Image::of(&file.dataset, from);
    let transcoder = Transcoder::default()
        .with_write_options(options)
        .with_lossy(true);
    let mut pending = Vec::new();
    for (target, (name, uid)) in TARGETS.into_iter().enumerate() {
        let to = compressed(uid);
        // The one it has is the same trip for any file, and has no codec in it.
        if to == from {
            continue;
        }
        let trips = findings.trips.entry(target).or_default();
        let expected = refusal(file, image.as_ref(), uid);
        let result = match (transcoder.transcode(file, to), expected) {
            (Ok(result), None) => result,
            (Err(error), Some(reason)) if Reason::of(&error) == Some(reason) => {
                *trips.refused.entry(reason).or_default() += 1;
                continue;
            }
            (Ok(_), Some(reason)) => {
                findings.problems.push(format!(
                    "transcoded to {name}: not refused, though {reason}"
                ));
                continue;
            }
            (Err(error), _) => {
                findings
                    .problems
                    .push(format!("transcoded to {name}: refused: {error}"));
                continue;
            }
        };
        let Some(Ok(image)) = &image else {
            continue;
        };
        for issue in &result.issues {
            match issue {
                TranscodeIssue::ChrominanceRepeated => trips.repeated += 1,
                TranscodeIssue::LossNotStated => trips.not_stated += 1,
                TranscodeIssue::UnusedBitsDropped { .. } => trips.unused_bits += 1,
                _ => {}
            }
        }
        trips.corrected += usize::from(image.corrected);
        let meta = file.meta.elements();
        let trip = Trip {
            instance: bytes(&file.dataset, tags::SOP_INSTANCE_UID)
                .or_else(|| bytes(meta, tags::MEDIA_STORAGE_SOP_INSTANCE_UID)),
            transcoder: &transcoder,
            baseline,
            from,
            image,
            to: uid,
        };
        let there = match trip.check(&result) {
            Ok(there) if image.frames.iter().any(|frame| frame.samples.is_none()) => {
                trips.without_samples += 1;
                drop(there);
                continue;
            }
            Ok(there) => {
                trips.images += 1;
                trips.frames += image.frames.len();
                there
            }
            Err(why) => {
                findings
                    .problems
                    .push(format!("transcoded to {name}: {why}"));
                continue;
            }
        };
        pending.push((target, result, there));
    }
    // The peers decode all the results of the file at once, each in a process of its own.
    if let (Some((peers, stem)), Some(readers), Some(Ok(image))) = (peers, &readers, &image) {
        let read = |(target, result, there): &(usize, Transcoded, Vec<Frame>)| {
            let stem = format!("{stem}-{target}");
            read(
                peers,
                readers,
                (*target, result),
                &stem,
                (&image.frames, there),
            )
        };
        let results: Vec<(Vec<String>, Readings)> = std::thread::scope(|scope| {
            let handles: Vec<_> = pending
                .iter()
                .map(|pending| scope.spawn(move || read(pending)))
                .collect();
            handles
                .into_iter()
                .map(|handle| {
                    handle.join().unwrap_or_else(|_| {
                        let why = "the comparison with the peers panicked".to_owned();
                        (vec![why], Readings::default())
                    })
                })
                .collect()
        });
        for (problems, readings) in results {
            findings.problems.extend(problems);
            findings.readings.count(&readings);
        }
    }
    findings
}

/// Why `file`, whose image is `image`, cannot be taken to the transfer syntax `uid`.
fn refusal(
    file: &DicomFile<'_>,
    image: Option<&Result<Image, Reason>>,
    uid: &str,
) -> Option<Reason> {
    let set = &file.dataset;
    let class = |dataset: &Dataset<'_>, tag| {
        let value = dataset.get(tag).and_then(DataElement::value_bytes);
        let uid = uids::MEDIA_STORAGE_DIRECTORY_STORAGE.as_bytes();
        value.is_some_and(|value| value.strip_suffix(b"\0").unwrap_or(value) == uid)
    };
    if set.get(tags::DIRECTORY_RECORD_SEQUENCE).is_some()
        || class(file.meta.elements(), tags::MEDIA_STORAGE_SOP_CLASS_UID)
    {
        return Some(Reason::Directory);
    }
    for (tag, meta) in [
        (tags::SOP_CLASS_UID, tags::MEDIA_STORAGE_SOP_CLASS_UID),
        (tags::SOP_INSTANCE_UID, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
    ] {
        let has = |dataset: &Dataset<'_>, tag| {
            let value = dataset.get(tag).and_then(DataElement::value_bytes);
            value.is_some_and(|value| value.iter().any(|byte| !matches!(byte, 0 | b' ')))
        };
        if !has(set, tag) && !has(file.meta.elements(), meta) {
            return Some(Reason::NoSopUid);
        }
    }
    if let Some(Err(Reason::NotEncapsulated)) = image {
        return Some(Reason::NotEncapsulated);
    }
    if set.get(tags::PIXEL_DATA).is_none() {
        let float = [tags::FLOAT_PIXEL_DATA, tags::DOUBLE_FLOAT_PIXEL_DATA];
        return Some(if float.iter().any(|tag| set.get(*tag).is_some()) {
            Reason::FloatingPoint
        } else {
            Reason::NoPixelData
        });
    }
    match image? {
        Err(reason) => Some(*reason),
        Ok(image) => image
            .frames
            .iter()
            .any(|frame| !holds(uid, &frame.description))
            .then_some(Reason::CannotHold),
    }
}

/// Whether the transfer syntax `uid` can hold a frame that is native as `description` says, by PS3.5
/// Tables 8.2.1-1 (JPEG Baseline), 8.2.1-2 (JPEG Lossless, whose precision is 2 to 16 bits), 8.2.2-1
/// (RLE), 8.2.3-1 (JPEG-LS, which is as JPEG Lossless) and 8.2.4-1 (JPEG 2000). `YBR_FULL_422` is `YBR_FULL` where it cannot be itself.
fn holds(uid: &str, description: &PixelDescription) -> bool {
    use PhotometricInterpretation::{
        Monochrome1, Monochrome2, Other, PaletteColor, Rgb, YbrFull, YbrFull422,
    };
    let signed = description.sample_type() == SampleType::Signed;
    let (allocated, stored) = (description.bits_allocated(), description.bits_stored());
    let interpretation = description.photometric_interpretation();
    let gray = matches!(interpretation, Monochrome1 | Monochrome2);
    let color = matches!(interpretation, Rgb | YbrFull | YbrFull422);
    let palette = *interpretation == PaletteColor;
    let bytes = matches!(allocated, 8 | 16);
    match uid {
        // The table says nothing of what the standard does not define.
        uids::RLE_LOSSLESS => {
            matches!(interpretation, Other(_))
                || (gray && (bytes || allocated == 1))
                || (bytes && !signed && (color || palette))
        }
        // The frame as it is, but for those that native pixel data cannot have (PS3.5 Annex A.4.11, §8.2).
        uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN => !matches!(
            interpretation,
            PhotometricInterpretation::YbrPartial420
                | PhotometricInterpretation::YbrIct
                | PhotometricInterpretation::YbrRct
        ),
        // The samples are what counts, not their cells, which a codestream does not have.
        uids::JPEG_BASELINE8_BIT => stored == 8 && !signed && (gray || color),
        uids::JPEG2000_LOSSLESS => {
            *interpretation == YbrFull422 && !signed && bytes
                || crate::encoded::permitted_in_jpeg_2000(description)
        }
        _ => bytes && (2..=16).contains(&stored) && (gray || (!signed && (color || palette))),
    }
}

/// How many compressed images the items of `dataset` have, at any depth.
fn compressed_items(dataset: &Dataset<'_>) -> usize {
    let items = dataset.iter().filter_map(DataElement::items).flatten();
    items
        .map(|item| {
            let pixels = item.get(tags::PIXEL_DATA);
            let compressed = pixels.is_some_and(|pixels| pixels.encapsulated().is_some());
            usize::from(compressed) + compressed_items(item)
        })
        .sum()
}

/// A frame, decoded.
struct Frame {
    description: PixelDescription,
    /// `None` if they cannot be read as numbers.
    samples: Option<Vec<i64>>,
}

/// The image of a file, decoded.
struct Image {
    frames: Vec<Frame>,
    /// Whether a frame says something else than the attributes.
    corrected: bool,
    /// Whether the decoder reported a loss of a frame.
    lossy: bool,
}

impl Image {
    /// That of `dataset`, of a file or an item, `None` if it has none.
    fn of(dataset: &Dataset<'_>, syntax: TransferSyntax) -> Option<Result<Self, Reason>> {
        let pixels = dataset.get(tags::PIXEL_DATA)?;
        if syntax.is_encapsulated() && pixels.encapsulated().is_none() {
            return Some(Err(Reason::NotEncapsulated));
        }
        let codecs = CodecRegistry::new();
        let frames = ImageFrames::of(dataset, syntax.uid(), &codecs);
        let reason = |error: &ImageFrameError| match error {
            ImageFrameError::Codec {
                source: CodecError::NoDecoder { .. },
                ..
            } => Reason::NoDecoder,
            _ => Reason::NoFrame,
        };
        let frames = match frames {
            Ok(frames) => frames,
            Err(error) => return Some(Err(reason(&error))),
        };
        let (mut corrected, mut lossy) = (false, false);
        let mut all = Vec::with_capacity(frames.len());
        for frame in frames.iter() {
            let frame = match frame {
                Ok(frame) => frame,
                Err(error) => return Some(Err(reason(&error))),
            };
            corrected |= frame.description() != frames.description();
            lossy |= frame.loss().is_some();
            let samples = FrameSamples::of(frame.data(), frame.description())
                .and_then(|samples| samples.to_vec(PlanarConfiguration::ColorByPixel));
            all.push(Frame {
                description: frame.description().clone(),
                samples: samples.ok(),
            });
        }
        Some(Ok(Self {
            frames: all,
            corrected,
            lossy,
        }))
    }
}

/// One image taken to one target.
struct Trip<'t> {
    transcoder: &'t Transcoder,
    /// The file as it is in Explicit VR Little Endian.
    baseline: &'t Dataset<'t>,
    /// The SOP Instance UID it has, in its File Meta Information at least.
    instance: Option<String>,
    /// The transfer syntax of the file.
    from: TransferSyntax,
    image: &'t Image,
    /// The UID of the target.
    to: &'t str,
}

impl Trip<'_> {
    fn is_lossy(&self) -> bool {
        self.to == uids::JPEG_BASELINE8_BIT
    }

    /// Checks `result`, and gives the frames of it as the library decodes them.
    fn check(&self, result: &Transcoded) -> Result<Vec<Frame>, String> {
        let encoded = read_file(&result.bytes).map_err(|error| format!("unreadable: {error}"))?;
        let there = self.decoded(&encoded)?;
        self.described(&encoded.dataset, &there)?;
        if !self.is_lossy() {
            same_samples(&self.image.frames, &there, "it")?;
            self.same_loss(result, &encoded.dataset)?;
        }
        self.same_elements(&encoded.dataset)?;
        self.instance(result, &encoded)?;

        let back = self
            .transcoder
            .transcode(&encoded, NATIVE)
            .map_err(|error| format!("not taken back: {error}"))?;
        if back.sop_instance_uid.is_some() {
            return Err("taken back, it has a new SOP Instance UID".to_owned());
        }
        if !back.issues.is_empty() {
            return Err(format!("taken back, there is an issue: {}", back.issues[0]));
        }
        let back = read_file(&back.bytes).map_err(|error| format!("back unreadable: {error}"))?;
        let native = self.decoded(&back)?;
        same_samples(&there, &native, "taken back, it")?;
        declared_as(&back.dataset, &native, None).map_err(|why| format!("taken back, {why}"))?;
        for (index, (there, native)) in there.iter().zip(&native).enumerate() {
            if there.description != native.description {
                return Err(format!(
                    "taken back, frame {index} is described as {:?} instead of {:?}",
                    native.description, there.description
                ));
            }
        }
        self.same_elements(&back.dataset)?;
        // Nothing is said of the image that was not said of it compressed.
        for tag in LOSS.into_iter().chain([tags::LOSSY_IMAGE_COMPRESSION]) {
            if back.dataset.get(tag) != encoded.dataset.get(tag) {
                return Err(format!("taken back, {tag} is another"));
            }
        }
        Ok(there)
    }

    /// Checks that `frames`, those of the result, are described as those of the source, but for what
    /// the target asks for, and that its attributes, in `dataset`, say the same.
    fn described(&self, dataset: &Dataset<'_>, frames: &[Frame]) -> Result<(), String> {
        // JPEG Baseline has color with half the chrominance, as the encoder of every registry makes it
        // (PS3.5 Table 8.2.1-1), and the decoder gives it back in full.
        let first = &self.image.frames[0].description;
        let encoded_as = match (self.to, first.photometric_interpretation()) {
            (uids::JPEG_BASELINE8_BIT, _) if first.samples_per_pixel() == 3 => {
                Some(PhotometricInterpretation::YbrFull422)
            }
            // JPEG 2000 transforms the colors (PS3.5 §8.2.4), which the decoder undoes.
            (uids::JPEG2000_LOSSLESS, PhotometricInterpretation::Rgb) => {
                Some(PhotometricInterpretation::YbrRct)
            }
            _ => None,
        };
        declared_as(dataset, frames, encoded_as)?;
        for (index, (source, frame)) in self.image.frames.iter().zip(frames).enumerate() {
            let (before, now) = (&source.description, &frame.description);
            let interpretation = interpretation_in(self.to, before.photometric_interpretation());
            if key(before) != key(now) || *now.photometric_interpretation() != interpretation {
                return Err(format!("frame {index} was {before:?} and is {now:?}"));
            }
            // RLE and the encapsulated native frame have the cells as they are; one of JPEG, JPEG-LS or JPEG
            // 2000 only the samples, which are then the low bits of the smallest cell for them. The single
            // bits that JPEG 2000 can have stay so.
            let stored = now.bits_stored();
            let cell = match self.to {
                uids::RLE_LOSSLESS | uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN => {
                    (before.bits_allocated(), before.high_bit())
                }
                uids::JPEG2000_LOSSLESS if before.bits_allocated() == 1 => (1, 0),
                _ => (if stored > 8 { 16 } else { 8 }, stored - 1),
            };
            let is_cell = (now.bits_allocated(), now.high_bit()) == cell;
            if !is_cell {
                return Err(format!("frame {index} has cells of {now:?}"));
            }
        }
        Ok(())
    }

    /// Checks that `dataset`, that of the lossless `result`, says of a loss what the source does. One
    /// that does not say it is lossy, though its transfer syntax always is or its decoder reported a
    /// loss of a frame, gets the mark and what is missing.
    fn same_loss(&self, result: &Transcoded, dataset: &Dataset<'_>) -> Result<(), String> {
        let stated = result.issues.contains(&TranscodeIssue::LossNotStated);
        let always = [uids::JPEG_BASELINE8_BIT, uids::JPEG_EXTENDED12_BIT];
        let mark = |dataset: &Dataset<'_>| bytes(dataset, tags::LOSSY_IMAGE_COMPRESSION);
        let is_marked = mark(self.baseline).is_some_and(|value| value.trim() == "01");
        let lossy = always.contains(&self.from.uid()) || self.image.lossy;
        if stated != (lossy && !is_marked) {
            return Err("a loss that is not stated is not reported as one".to_owned());
        }
        for tag in [
            tags::LOSSY_IMAGE_COMPRESSION,
            tags::LOSSY_IMAGE_COMPRESSION_RATIO,
            tags::LOSSY_IMAGE_COMPRESSION_METHOD,
        ] {
            let (before, now) = (self.baseline.get(tag), dataset.get(tag));
            let is_right = if !stated {
                before == now
            } else if tag == tags::LOSSY_IMAGE_COMPRESSION {
                mark(dataset).as_deref() == Some("01")
            } else {
                bytes(self.baseline, tag).is_none() || before == now
            };
            if !is_right {
                return Err(format!("{tag} was {before:?} and is {now:?}"));
            }
        }
        Ok(())
    }

    /// The frames of `file`, a result, each as its attributes say.
    fn decoded(&self, file: &DicomFile<'_>) -> Result<Vec<Frame>, String> {
        let codecs = CodecRegistry::new();
        let syntax = file.meta.transfer_syntax().ok_or("no transfer syntax")?;
        let frames = ImageFrames::of(&file.dataset, syntax.uid(), &codecs)
            .map_err(|error| format!("no frames: {error}"))?;
        if frames.len() != self.image.frames.len() {
            return Err(format!(
                "it has {} frames of {}",
                frames.len(),
                self.image.frames.len()
            ));
        }
        for frame in frames.iter() {
            let frame = frame.map_err(|error| error.to_string())?;
            if let Some(contradiction) = frame.contradictions().first() {
                return Err(format!("frame {}: {contradiction}", frame.index()));
            }
        }
        match Image::of(&file.dataset, syntax) {
            Some(Ok(image)) => Ok(image.frames),
            _ => Err("its frames cannot be had".to_owned()),
        }
    }

    /// Checks that `result` has every element of the file as it was, and no other, but for those a
    /// conversion may change.
    fn same_elements(&self, result: &Dataset<'_>) -> Result<(), String> {
        let changes = |tag: Tag| {
            DESCRIPTION.contains(&tag)
                || tag.is_group_length()
                || (self.is_lossy() && LOSS.contains(&tag))
                // Checked by themselves.
                || matches!(
                    tag,
                    tags::LOSSY_IMAGE_COMPRESSION_RATIO | tags::LOSSY_IMAGE_COMPRESSION_METHOD
                )
        };
        same_but(self.baseline, result, self.from, &changes)
    }

    /// Checks what `result`, read as `file`, says of the instance it is.
    fn instance(&self, result: &Transcoded, file: &DicomFile<'_>) -> Result<(), String> {
        let set = &file.dataset;
        let before = &self.instance;
        let after = bytes(set, tags::SOP_INSTANCE_UID);
        if !self.is_lossy() {
            let kept = bytes(self.baseline, tags::SOP_INSTANCE_UID) == after;
            return if result.sop_instance_uid.is_none() && kept {
                Ok(())
            } else {
                Err("it has another SOP Instance UID".to_owned())
            };
        }

        let new = result.sop_instance_uid.map(|uid| uid.as_str().to_owned());
        let meta = file.meta.elements();
        let in_meta = bytes(meta, tags::MEDIA_STORAGE_SOP_INSTANCE_UID);
        if new.is_none() || new == *before || new != after || new != in_meta {
            return Err(format!(
                "it is {after:?} and {in_meta:?} instead of {new:?}"
            ));
        }
        if bytes(set, tags::LOSSY_IMAGE_COMPRESSION).as_deref() != Some("01") {
            return Err("it does not say that it is lossy".to_owned());
        }
        let list = |tag| {
            let values = bytes(set, tag).unwrap_or_default();
            // Spaces around a value mean nothing (PS3.5 Table 6.2-1).
            let values = values.split('\\').map(str::trim);
            values.map(str::to_owned).collect::<Vec<_>>()
        };
        let methods = list(tags::LOSSY_IMAGE_COMPRESSION_METHOD);
        let ratios = list(tags::LOSSY_IMAGE_COMPRESSION_RATIO);
        let positive = |ratio: &String| ratio.parse::<f64>().is_ok_and(|ratio| ratio > 0.0);
        if methods.len() != ratios.len()
            || methods.last().is_none_or(|method| method != "ISO_10918_1")
            || !ratios.last().is_some_and(positive)
        {
            return Err(format!(
                "the methods are {methods:?} and the ratios {ratios:?}"
            ));
        }
        if list(tags::IMAGE_TYPE)[0] != "DERIVED" {
            return Err("Image Type does not say DERIVED".to_owned());
        }
        let sources = set.get(tags::SOURCE_IMAGE_SEQUENCE);
        let source = sources.and_then(DataElement::items).and_then(<[_]>::last);
        let named = source.and_then(|item| bytes(item, tags::REFERENCED_SOP_INSTANCE_UID));
        if named.is_none() || named != *before {
            return Err(format!("it was made from {before:?} and names {named:?}"));
        }
        Ok(())
    }
}

/// The text of `tag` without its padding.
fn bytes(dataset: &Dataset<'_>, tag: Tag) -> Option<String> {
    let value = dataset.get(tag).and_then(DataElement::value_bytes)?;
    let value = String::from_utf8_lossy(value);
    let value = value.trim_end_matches([' ', '\0']);
    Some(value.to_owned()).filter(|value| !value.is_empty())
}

/// Checks that `frames` has the samples of `expected`.
fn same_samples(expected: &[Frame], frames: &[Frame], what: &str) -> Result<(), String> {
    for (index, (expected, frame)) in expected.iter().zip(frames).enumerate() {
        if expected.samples != frame.samples {
            return Err(format!("{what} has other samples in frame {index}"));
        }
    }
    Ok(())
}

/// What a conversion keeps of `description`: the size of the image, and how many samples a pixel has, of
/// how many bits and with a sign or not.
fn key(description: &PixelDescription) -> (u16, u16, u16, u16, SampleType) {
    (
        description.rows(),
        description.columns(),
        description.samples_per_pixel(),
        description.bits_stored(),
        description.sample_type(),
    )
}

/// Checks that the attributes of `dataset` say of the image what its `frames` are, decoded, but for a
/// Photometric Interpretation that is `other`.
fn declared_as(
    dataset: &Dataset<'_>,
    frames: &[Frame],
    other: Option<PhotometricInterpretation>,
) -> Result<(), String> {
    let declared = PixelDescription::of(dataset).map_err(|error| error.to_string())?;
    let is_right = |frame: &Frame| {
        let now = &frame.description;
        let cell = |of: &PixelDescription| (of.bits_allocated(), of.high_bit());
        key(&declared) == key(now)
            && cell(&declared) == cell(now)
            && declared.planar_configuration() == now.planar_configuration()
            && declared.photometric_interpretation()
                == other.as_ref().unwrap_or(now.photometric_interpretation())
    };
    if frames.iter().all(is_right) {
        Ok(())
    } else {
        Err(format!(
            "it is described as {declared:?}, which its frames are not"
        ))
    }
}

/// The Photometric Interpretation of a decoded frame of `before` from the transfer syntax `uid`. No
/// target but the native one can hold `YBR_FULL_422` with every sample, and JPEG Baseline has all color as
/// YCbCr.
fn interpretation_in(uid: &str, before: &PhotometricInterpretation) -> PhotometricInterpretation {
    use PhotometricInterpretation::{Rgb, YbrFull, YbrFull422};
    match (uid, before) {
        // A native frame in a fragment is held as it is, with its chrominance shared (PS3.5 Annex A.4.11).
        (uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN, _) => before.clone(),
        (uids::JPEG_BASELINE8_BIT, Rgb) | (_, YbrFull422) => YbrFull,
        _ => before.clone(),
    }
}

/// Checks that `result`, an item, has the image of `before`, whose transfer syntax is `from`, as a
/// native one.
fn same_icon(
    before: &Dataset<'_>,
    result: &Dataset<'_>,
    from: TransferSyntax,
) -> Result<(), String> {
    let (Some(Ok(before)), Some(Ok(result))) = (Image::of(before, from), Image::of(result, NATIVE))
    else {
        return Err("the frames of an image cannot be had".to_owned());
    };
    let descriptions = |image: &Image| -> Vec<PixelDescription> {
        let frames = image.frames.iter();
        frames.map(|frame| frame.description.clone()).collect()
    };
    if result.corrected || descriptions(&before) != descriptions(&result) {
        return Err("an image is described otherwise".to_owned());
    }
    same_samples(&before.frames, &result.frames, "an image")
}

/// Checks that `result` has the elements of `before`, whose transfer syntax is `from`, but for those
/// that `changes`, and compressed images in items, which are native.
fn same_but(
    before: &Dataset<'_>,
    result: &Dataset<'_>,
    from: TransferSyntax,
    changes: &dyn Fn(Tag) -> bool,
) -> Result<(), String> {
    let kept = |dataset: &Dataset<'_>| -> Vec<Tag> {
        let tags = dataset.iter().map(|element| element.tag);
        tags.filter(|tag| !changes(*tag)).collect()
    };
    if kept(before) != kept(result) {
        return Err("it has not the elements it had".to_owned());
    }
    for element in before.iter().filter(|element| !changes(element.tag)) {
        let Some(other) = result.get(element.tag) else {
            continue;
        };
        if let (Value::Sequence(items), Value::Sequence(others)) = (&element.value, &other.value) {
            if items.len() != others.len() {
                return Err(format!("{} has not the items it had", element.tag));
            }
            for (item, other) in items.iter().zip(others) {
                let pixels = item.get(tags::PIXEL_DATA);
                let compressed = pixels.is_some_and(|pixels| pixels.encapsulated().is_some());
                let changes =
                    |tag: Tag| tag.is_group_length() || (compressed && DESCRIPTION.contains(&tag));
                same_but(item, other, from, &changes)
                    .and_then(|()| {
                        if compressed {
                            same_icon(item, other, from)
                        } else {
                            Ok(())
                        }
                    })
                    .map_err(|why| format!("in {}: {why}", element.tag))?;
            }
        } else if element != other {
            return Err(format!("{} is not as it was", element.tag));
        }
    }
    Ok(())
}

/// Has the peers decode `result`, the result of `trips` to the target `target`, and compares what they
/// decode with the samples of the source (`image`) if the transfer syntax is lossless, and else with those of
/// `there`, which the library decodes from it. The problems, and what was compared.
fn read(
    peers: &Peers,
    readers: &std::collections::BTreeSet<transcode_peers::Reader>,
    (target, result): (usize, &Transcoded),
    stem: &str,
    (image, there): (&[Frame], &[Frame]),
) -> (Vec<String>, Readings) {
    let uid = TARGETS[target].1;
    let mut readings = Readings::default();
    let lossy = uid == uids::JPEG_BASELINE8_BIT;
    let expected = if lossy { there } else { image };
    let samples: Vec<&[i64]> = expected
        .iter()
        .filter_map(|frame| frame.samples.as_deref())
        .collect();
    let descriptions: Vec<PixelDescription> = there
        .iter()
        .map(|frame| frame.description.clone())
        .collect();
    let Some(description) = descriptions.first() else {
        return (Vec::new(), readings);
    };
    if samples.len() != descriptions.len() {
        return (Vec::new(), readings);
    }
    let output = transcode_peers::Output {
        uid,
        stem,
        bytes: &result.bytes,
        descriptions: &descriptions,
        expected: &samples,
    };
    let mut problems = Vec::new();
    for (reader, found) in transcode_peers::read(peers, &output, readers) {
        let counted = readings.record(target, reader, &found, (samples.len(), description));
        problems.extend(counted);
    }
    (problems, readings)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An 8-bit grayscale frame of 2 by 2, which every encoder holds.
    fn frame() -> PixelDescription {
        let mut image = Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::ROWS, 2),
            (tags::COLUMNS, 2),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            image.set_u16s(tag, &[value]).expect("US");
        }
        image
            .set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("CS");
        PixelDescription::of(&image).expect("describes")
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn every_encoder_of_the_library_is_a_target_with_its_peers_named() {
        let codecs = CodecRegistry::new();
        let description = frame();
        let mut encoders = Vec::new();
        for entry in dcmkit::dictionary::transfer_syntaxes() {
            let encoded = codecs.encode(entry.value, &[0, 1, 2, 3], &description);
            if !matches!(encoded, Err(CodecError::NoEncoder { .. })) {
                encoders.push(entry.value);
            }
        }
        assert!(!encoders.is_empty(), "the registry has encoders");
        for uid in &encoders {
            assert!(
                TARGETS.iter().any(|(_, target)| target == uid),
                "the library encodes {uid}: add a row to TARGETS (corpus/harness/src/transcode_image.rs) \
                 and one to SYNTAXES (pixel_parity.rs) with the peers that decode it"
            );
        }
        for (name, uid) in TARGETS {
            assert!(encoders.contains(&uid), "{name} is no longer encoded");
            assert!(
                transcode_peers::syntax(uid).is_some(),
                "{name} has no row in pixel_parity::SYNTAXES"
            );
        }
    }
}
