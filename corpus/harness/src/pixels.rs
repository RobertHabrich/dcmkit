//! The pixel data of the corpus files: every data set of a file that holds pixel data, at any
//! depth, gives a [`PixelDescription`], from its own attributes (REQ-CODEC-0001), and every frame
//! of it, if it is native (REQ-CODEC-0002, [`compare_frames`]) or in a transfer syntax the library
//! has a decoder for (REQ-CODEC-0005, [`decode_frames`]); or an error the file's entry states,
//! `expect.pixels = { error = "Missing", why = "…" }`, by the variant of [`PixelDescriptionError`],
//! [`NativeFrameError`], [`FrameError`] or [`CodecError`] ([`Failure`]).
//!
//! The key names one variant, so every image of the file that fails must fail with that one. A
//! file with images that fail in different ways cannot be stated, and fails the run with all of
//! them listed: one hidden behind the other would go unseen when it changes. No file of the
//! public corpus is one.

use std::collections::BTreeMap;
use std::io::Cursor;

use dcmkit::codecs::{
    CodecError, CodecRegistry, ImageFrameError, ImageFrames, NativeFrameError, NativeFrames,
    PixelDescription, PixelDescriptionError,
};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::ByteOrder;
use dcmkit::object::{
    DataElement, Dataset, DicomFile, EncapsulatedPixelData, FrameError, PathStep, TagPath, Value,
};
use dcmkit::parser::{ReadOptions, read_file_from};

use crate::manifest::{Entry, ParseExpect, ReadMode};

/// The elements that hold pixel data (PS3.5 §8.2).
const PIXEL_DATA: [Tag; 3] = [
    tags::FLOAT_PIXEL_DATA,
    tags::DOUBLE_FLOAT_PIXEL_DATA,
    tags::PIXEL_DATA,
];

/// How many of a file's images a line or a problem lists.
const SHOWN: usize = 5;

/// Values longer than this are left unread in the second read of a file. The attributes that
/// describe an image are shorter.
const DEFER_ABOVE: u32 = 64;

/// Why an image has no description or not all its frames: the variant of the
/// [`PixelDescriptionError`], [`NativeFrameError`], [`FrameError`] or [`CodecError`], as a manifest
/// entry's `expect.pixels.error` names it ([`Failure::name`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failure {
    /// [`PixelDescriptionError::Missing`].
    Missing,
    /// [`PixelDescriptionError::Unread`].
    Unread,
    /// [`PixelDescriptionError::Value`].
    Value,
    /// [`PixelDescriptionError::SeveralPixelData`].
    SeveralPixelData,
    /// [`PixelDescriptionError::BitsAllocated`].
    BitsAllocated,
    /// [`PixelDescriptionError::BitsStored`].
    BitsStored,
    /// [`PixelDescriptionError::HighBit`].
    HighBit,
    /// [`PixelDescriptionError::SamplesPerPixel`].
    SamplesPerPixel,
    /// [`PixelDescriptionError::TooLarge`].
    TooLarge,
    /// [`PixelDescriptionError::NoNativeSize`], of native pixel data.
    NoNativeSize,
    /// [`NativeFrameError::Sequence`].
    Sequence,
    /// [`NativeFrameError::Truncated`].
    Truncated,
    /// [`FrameError::OffsetTableCount`], of compressed pixel data.
    OffsetTableCount,
    /// [`CodecError::Malformed`], of a compressed frame.
    Malformed,
    /// [`CodecError::Unsupported`], of a compressed frame.
    Unsupported,
    /// [`ImageFrameError::NotEncapsulated`]: Pixel Data read as bytes under an encapsulated transfer
    /// syntax.
    NotEncapsulated,
}

impl Failure {
    /// Every failure, each once.
    pub const ALL: [Self; 16] = [
        Self::Missing,
        Self::Unread,
        Self::Value,
        Self::SeveralPixelData,
        Self::BitsAllocated,
        Self::BitsStored,
        Self::HighBit,
        Self::SamplesPerPixel,
        Self::TooLarge,
        Self::NoNativeSize,
        Self::Sequence,
        Self::Truncated,
        Self::OffsetTableCount,
        Self::Malformed,
        Self::Unsupported,
        Self::NotEncapsulated,
    ];

    /// The name of the failure, as the manifest writes it: that of the variant.
    pub fn name(self) -> &'static str {
        match self {
            Self::Missing => "Missing",
            Self::Unread => "Unread",
            Self::Value => "Value",
            Self::SeveralPixelData => "SeveralPixelData",
            Self::BitsAllocated => "BitsAllocated",
            Self::BitsStored => "BitsStored",
            Self::HighBit => "HighBit",
            Self::SamplesPerPixel => "SamplesPerPixel",
            Self::TooLarge => "TooLarge",
            Self::NoNativeSize => "NoNativeSize",
            Self::Sequence => "Sequence",
            Self::Truncated => "Truncated",
            Self::OffsetTableCount => "OffsetTableCount",
            Self::Malformed => "Malformed",
            Self::Unsupported => "Unsupported",
            Self::NotEncapsulated => "NotEncapsulated",
        }
    }

    /// The failure `error` is. `None` for a variant of [`PixelDescriptionError`] added since: the
    /// enum is `#[non_exhaustive]`, so the compiler asks for this arm. A run in which it is met
    /// fails, whatever the entry says.
    pub fn of(error: &PixelDescriptionError) -> Option<Self> {
        Some(match error {
            PixelDescriptionError::Missing { .. } => Self::Missing,
            PixelDescriptionError::Unread { .. } => Self::Unread,
            PixelDescriptionError::Value { .. } => Self::Value,
            PixelDescriptionError::SeveralPixelData { .. } => Self::SeveralPixelData,
            PixelDescriptionError::BitsAllocated { .. } => Self::BitsAllocated,
            PixelDescriptionError::BitsStored { .. } => Self::BitsStored,
            PixelDescriptionError::HighBit { .. } => Self::HighBit,
            PixelDescriptionError::SamplesPerPixel { .. } => Self::SamplesPerPixel,
            PixelDescriptionError::TooLarge { .. } => Self::TooLarge,
            PixelDescriptionError::NoNativeSize { .. } => Self::NoNativeSize,
            _ => return None,
        })
    }

    /// The failure `error` is, if it is one that a file can be the reason of. The others, such as
    /// a source that failed, are faults of this check or of the library.
    pub fn of_frames(error: &NativeFrameError) -> Option<Self> {
        match error {
            NativeFrameError::Description(error) => Self::of(error),
            NativeFrameError::Sequence => Some(Self::Sequence),
            NativeFrameError::Truncated { .. } => Some(Self::Truncated),
            _ => None,
        }
    }

    /// The failure `error` is, of compressed pixel data: an offset table with another number of
    /// entries than there are frames, or a codestream that is damaged or of a kind the codec does not
    /// decode. What else a file can be the
    /// reason of has no name yet, as no file of the public corpus needs one.
    pub fn of_decoding(error: &ImageFrameError) -> Option<Self> {
        match error {
            ImageFrameError::Codec {
                source: CodecError::Malformed(_),
                ..
            } => Some(Self::Malformed),
            ImageFrameError::Codec {
                source: CodecError::Unsupported(_),
                ..
            } => Some(Self::Unsupported),
            ImageFrameError::Frames(FrameError::OffsetTableCount { .. }) => {
                Some(Self::OffsetTableCount)
            }
            ImageFrameError::NotEncapsulated { .. } => Some(Self::NotEncapsulated),
            _ => None,
        }
    }
}

impl TryFrom<String> for Failure {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|failure| failure.name() == name)
            .ok_or_else(|| {
                format!(
                    "{name:?} is no error of a pixel description or a frame: one of {}",
                    Self::ALL.map(Self::name).join(", ")
                )
            })
    }
}

impl<'de> serde::Deserialize<'de> for Failure {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::try_from(name).map_err(serde::de::Error::custom)
    }
}

/// An image without a description, or without all its frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    /// The path of the item that holds its pixel data; empty for the data set itself.
    path: TagPath,
    failure: Option<Failure>,
    /// The error's text.
    text: String,
}

/// An image as messages name it, by the path of the item that holds it.
fn image_name(path: &TagPath) -> String {
    if path.is_empty() {
        "data set".to_owned()
    } else {
        format!("item {path}")
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.failure.map_or("?", Failure::name);
        write!(f, "{}: {name}: {}", image_name(&self.path), self.text)
    }
}

/// What the frames of one or more native images came to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Native {
    images: usize,
    /// The frames that are there, each equal in both reads.
    frames: usize,
    /// The images whose pixel data the second read left unread.
    deferred: usize,
    /// Those of them in big-endian words, which are swapped.
    swapped: usize,
    /// The frames of images left unread that start within a byte.
    unaligned: usize,
}

impl std::ops::AddAssign for Native {
    fn add_assign(&mut self, other: Self) {
        self.images += other.images;
        self.frames += other.frames;
        self.deferred += other.deferred;
        self.swapped += other.swapped;
        self.unaligned += other.unaligned;
    }
}

/// What the frames of one or more encapsulated images came to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Encapsulated {
    /// Those in a transfer syntax the library has a decoder for.
    images: usize,
    /// The frames of these that were decoded, each to the same in both reads.
    frames: usize,
    /// Those of these frames that are not what the attributes say.
    contradicting: usize,
    /// The images without a decoder, whose frames are not looked at.
    skipped: usize,
}

impl std::ops::AddAssign for Encapsulated {
    fn add_assign(&mut self, other: Self) {
        self.images += other.images;
        self.frames += other.frames;
        self.contradicting += other.contradicting;
        self.skipped += other.skipped;
    }
}

/// What the images of one file came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Findings {
    /// The data sets that hold pixel data and have a description.
    described: usize,
    /// The native ones among them.
    native: Native,
    /// The encapsulated ones.
    encapsulated: Encapsulated,
    /// What the encapsulated images contradict their attributes in, each once for an image.
    contradictions: Vec<(TagPath, String)>,
    /// The images with bytes after their last frame, and how many.
    surplus: Vec<(TagPath, u64)>,
    /// The images that have no description, or not all their frames: the data set itself first,
    /// then the items in the order of the file.
    failed: Vec<Failed>,
    /// Where the frames are not what they must be, which no entry can state.
    wrong: Vec<String>,
}

/// Describes every image of `file`, at any depth, and compares the frames of the native ones with
/// those of a second read of `bytes`, which the file was read from as `mode` says, that leaves
/// their pixel data unread. Those of the encapsulated ones are decoded from both reads and compared.
pub fn run<'b>(file: &'b DicomFile<'_>, bytes: &'b [u8], mode: ReadMode) -> Findings {
    let mut findings = Findings::default();
    if !holds_pixel_data(&file.dataset) {
        return findings;
    }
    let options = ReadOptions::new()
        .with_allow_raw(mode == ReadMode::Raw)
        .with_defer_values_above(DEFER_ABOVE);
    let mut source = Cursor::new(bytes);
    let unread = match read_file_from(&mut source, options) {
        Ok(unread) => unread,
        Err(error) => {
            findings.wrong.push(format!("the deferred read: {error}"));
            return findings;
        }
    };
    // A file read without a header is in a native transfer syntax.
    let transfer_syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
    let codecs = CodecRegistry::new();
    let mut walk = Walk {
        source,
        transfer_syntax,
        codecs: has_decoder(&codecs, transfer_syntax).then_some(codecs),
        // No value of a deflated data set is left unread: it has no place in the file.
        deflated: file.meta.transfer_syntax_uid() == Some(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN),
        findings,
    };
    walk.images(&file.dataset, &unread.dataset, &mut TagPath::default());
    walk.findings
}

/// The element of pixel data `dataset` itself holds.
fn held<'d, 'a>(dataset: &'d Dataset<'a>) -> Option<&'d DataElement<'a>> {
    PIXEL_DATA.iter().find_map(|tag| dataset.get(*tag))
}

/// Whether `dataset` or an item in it, at any depth, holds pixel data.
fn holds_pixel_data(dataset: &Dataset<'_>) -> bool {
    held(dataset).is_some()
        || dataset.iter().any(|element| match &element.value {
            Value::Sequence(items) => items.iter().any(holds_pixel_data),
            _ => false,
        })
}

/// Whether `codecs` has a decoder for `transfer_syntax`: decoding a frame of nothing says so.
pub(crate) fn has_decoder(codecs: &CodecRegistry, transfer_syntax: &str) -> bool {
    let mut image = Dataset::new();
    let attributes = [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, 1),
        (tags::COLUMNS, 1),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
        (tags::PIXEL_REPRESENTATION, 0),
    ];
    for (tag, value) in attributes {
        image.set_u16s(tag, &[value]).expect("US");
    }
    image
        .set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
        .expect("CS");
    let pixels = EncapsulatedPixelData::new(vec![], vec![vec![0; 2]]);
    image.insert(DataElement::encapsulated_pixel_data(pixels));
    let frames = ImageFrames::of(&image, transfer_syntax, codecs).expect("one frame");
    !matches!(
        frames.get(0),
        Err(ImageFrameError::Codec {
            source: CodecError::NoDecoder { .. },
            ..
        })
    )
}

struct Walk<'b> {
    source: Cursor<&'b [u8]>,
    transfer_syntax: &'b str,
    /// `None` if there is no decoder for the transfer syntax.
    codecs: Option<CodecRegistry>,
    deflated: bool,
    findings: Findings,
}

impl Walk<'_> {
    /// Every image of `dataset` and its items, with `unread`, the same of the deferred read.
    fn images(&mut self, dataset: &Dataset<'_>, unread: &Dataset<'_>, path: &mut TagPath) {
        if held(dataset).is_some() {
            self.image(dataset, unread, path);
        }
        for element in dataset.iter() {
            if let Value::Sequence(items) = &element.value {
                for (index, item) in items.iter().enumerate() {
                    path.push(PathStep::item(element.tag, index));
                    match unread.item(element.tag, index) {
                        Some(unread) => self.images(item, unread, path),
                        None => self
                            .findings
                            .wrong
                            .push(format!("{}: not in the deferred read", image_name(path))),
                    }
                    path.pop();
                }
            }
        }
    }

    /// The image `dataset` itself holds.
    fn image(&mut self, dataset: &Dataset<'_>, unread: &Dataset<'_>, path: &TagPath) {
        let findings = &mut self.findings;
        let failed = |failure, text| Failed {
            path: path.clone(),
            failure,
            text,
        };
        // Covers: REQ-CODEC-0004
        if path.is_empty() {
            let codecs = CodecRegistry::new();
            let of = |dataset| ImageFrames::of(dataset, self.transfer_syntax, &codecs);
            match (of(dataset), of(unread)) {
                (
                    Err(error @ ImageFrameError::NotEncapsulated { .. }),
                    Err(ImageFrameError::NotEncapsulated { .. }),
                ) => {
                    findings
                        .failed
                        .push(failed(Some(Failure::NotEncapsulated), error.to_string()));
                    return;
                }
                (Err(ImageFrameError::NotEncapsulated { .. }), _)
                | (_, Err(ImageFrameError::NotEncapsulated { .. })) => {
                    findings.wrong.push(format!(
                        "{}: refused as not encapsulated in one read only",
                        image_name(path)
                    ));
                    return;
                }
                _ => {}
            }
        }
        // Covers: REQ-CODEC-0001
        if let Err(error) = PixelDescription::of(dataset) {
            findings
                .failed
                .push(failed(Failure::of(&error), error.to_string()));
            return;
        }
        findings.described += 1;

        // Covers: REQ-CODEC-0002
        let encapsulated =
            held(dataset).is_some_and(|element| matches!(element.value, Value::Encapsulated(_)));
        let (loaded, unread_frames) = (NativeFrames::of(dataset), NativeFrames::of(unread));
        let frames = match (loaded, unread_frames) {
            (Err(NativeFrameError::Encapsulated), Err(NativeFrameError::Encapsulated))
                if encapsulated =>
            {
                self.encapsulated(dataset, unread, path);
                return;
            }
            (Ok(loaded), Ok(unread)) if !encapsulated => Ok((loaded, unread)),
            (Err(loaded), Err(unread)) if loaded.to_string() == unread.to_string() => Err(loaded),
            (loaded, unread) => {
                findings.wrong.push(format!(
                    "{}: frames of the loaded data set: {}, of the deferred one: {}",
                    image_name(path),
                    loaded.map_or_else(|error| error.to_string(), |_| "found".to_owned()),
                    unread.map_or_else(|error| error.to_string(), |_| "found".to_owned()),
                ));
                return;
            }
        };
        findings.native.images += 1;
        let (loaded, deferred) = match frames {
            Ok(frames) => frames,
            Err(error) => {
                let failure = Failure::of_frames(&error);
                findings.failed.push(failed(failure, error.to_string()));
                return;
            }
        };
        match compare_frames(
            (dataset, &loaded),
            (unread, &deferred),
            &mut self.source,
            self.deflated,
        ) {
            Ok((native, truncated)) => {
                findings.native += native;
                if loaded.surplus_len() > 0 {
                    let surplus = (path.clone(), loaded.surplus_len());
                    findings.surplus.push(surplus);
                }
                if let Some(error) = truncated {
                    let failure = Failure::of_frames(&error);
                    findings.failed.push(failed(failure, error.to_string()));
                }
            }
            Err(wrong) => findings
                .wrong
                .push(format!("{}: {wrong}", image_name(path))),
        }
    }
}

impl Walk<'_> {
    /// The image `dataset` itself holds, which is encapsulated and has a description.
    // Covers: REQ-CODEC-0005
    fn encapsulated(&mut self, dataset: &Dataset<'_>, unread: &Dataset<'_>, path: &TagPath) {
        let findings = &mut self.findings;
        let Some(codecs) = &self.codecs else {
            findings.encapsulated.skipped += 1;
            return;
        };
        findings.encapsulated.images += 1;
        let source = &mut self.source;
        match decode_frames(dataset, unread, self.transfer_syntax, codecs, source) {
            Ok(decoded) => {
                findings.encapsulated.frames += decoded.frames;
                findings.encapsulated.contradicting += decoded.contradicting;
                let contradictions = decoded.contradictions.into_iter();
                findings
                    .contradictions
                    .extend(contradictions.map(|text| (path.clone(), text)));
                // An image fails once in each way, with the first frame that does.
                let mut failures = Vec::new();
                for error in decoded.errors {
                    let failure = Failure::of_decoding(&error);
                    if !failures.contains(&failure) {
                        failures.push(failure);
                        findings.failed.push(Failed {
                            path: path.clone(),
                            failure,
                            text: error.to_string(),
                        });
                    }
                }
            }
            Err(wrong) => findings
                .wrong
                .push(format!("{}: {wrong}", image_name(path))),
        }
    }
}

/// What decoding the frames of an image gave.
#[derive(Default)]
struct Decoded {
    frames: usize,
    contradicting: usize,
    /// What the frames contradict the attributes in, each once.
    contradictions: Vec<String>,
    /// The errors of the frames that cannot be decoded.
    errors: Vec<ImageFrameError>,
}

/// Decodes every frame of the encapsulated image `image`, and of the same image in the deferred
/// read, `unread`, which must be equal, their descriptions and contradictions included, or fail with
/// the same error.
///
/// # Errors
/// What is not as it must be.
fn decode_frames(
    image: &Dataset<'_>,
    unread: &Dataset<'_>,
    transfer_syntax: &str,
    codecs: &CodecRegistry,
    source: &mut Cursor<&[u8]>,
) -> Result<Decoded, String> {
    // Every encapsulated value is left unread, or the comparison would say nothing.
    if !held(unread).is_some_and(|element| matches!(element.value, Value::DeferredEncapsulated(_)))
    {
        return Err("the fragments were not left unread".to_owned());
    }
    let mut decoded = Decoded::default();
    let loaded = ImageFrames::of(image, transfer_syntax, codecs);
    let deferred = ImageFrames::open(unread, transfer_syntax, codecs, source);
    let (loaded, deferred) = match (loaded, deferred) {
        (Ok(loaded), Ok(deferred)) => (loaded, deferred),
        (Err(loaded), Err(deferred)) if loaded.to_string() == deferred.to_string() => {
            decoded.errors.push(loaded);
            return Ok(decoded);
        }
        (loaded, deferred) => {
            return Err(format!(
                "frames of the loaded data set: {}, of the deferred one: {}",
                loaded.map_or_else(|error| error.to_string(), |_| "found".to_owned()),
                deferred.map_or_else(|error| error.to_string(), |_| "found".to_owned()),
            ));
        }
    };
    if loaded.len() != deferred.len() {
        return Err("the deferred data set has another number of frames".to_owned());
    }
    for index in 0..loaded.len() {
        let frame = match (loaded.get(index), deferred.load(index, source)) {
            (Ok(frame), Ok(read)) if frame == read => frame,
            (Err(error), Err(read)) if error.to_string() == read.to_string() => {
                decoded.errors.push(error);
                continue;
            }
            (Ok(_), Ok(_)) => return Err(format!("frame {index} differs, loaded and deferred")),
            (loaded, deferred) => {
                let error = loaded.err().or(deferred.err());
                return Err(format!(
                    "frame {index} fails in one read only: {}",
                    error.map_or_else(String::new, |error| error.to_string())
                ));
            }
        };
        decoded.frames += 1;
        decoded.contradicting += usize::from(!frame.contradictions().is_empty());
        for contradiction in frame.contradictions() {
            let text = contradiction.to_string();
            if !decoded.contradictions.contains(&text) {
                decoded.contradictions.push(text);
            }
        }
    }
    Ok(decoded)
}

/// The bits of a frame by the attributes, worked out apart from the library: Rows by Columns by
/// the samples of a pixel, which are two where pixels share the chrominance (PS3.3 §C.7.6.3.1.2),
/// by Bits Allocated.
fn frame_bits(image: &Dataset<'_>) -> Option<u64> {
    let number = |tag| Some(u64::from(*image.get(tag)?.as_u16s().ok()?.first()?));
    let interpretation = image.get(tags::PHOTOMETRIC_INTERPRETATION)?.text().ok()?;
    let samples = if interpretation.contains("_422") {
        2
    } else {
        number(tags::SAMPLES_PER_PIXEL)?
    };
    Some(number(tags::ROWS)? * number(tags::COLUMNS)? * samples * number(tags::BITS_ALLOCATED)?)
}

/// Whether the bits of `frame`, `bits` of them, are those of `value` from bit `first` on, and the
/// rest of its last byte is 0. `value` holds them all.
fn holds_frame(value: &[u8], first: u64, bits: u64, frame: &[u8]) -> bool {
    let index = |number: u64| usize::try_from(number).expect("within a value in memory");
    if u64::try_from(frame.len()) != Ok(bits.div_ceil(8)) {
        return false;
    }
    if bits.is_multiple_of(8) && first.is_multiple_of(8) {
        return value[index(first / 8)..index((first + bits) / 8)] == *frame;
    }
    let bit = |bytes: &[u8], at: u64| bytes[index(at / 8)] >> (at % 8) & 1;
    (0..bits.next_multiple_of(8)).all(|at| {
        let expected = if at < bits { bit(value, first + at) } else { 0 };
        bit(frame, at) == expected
    })
}

/// Compares every frame of a native image, `loaded`, with that of the same image in the deferred
/// read, `unread`, and with the bits of the whole value. Returns what was compared, and the error
/// of the first frame that is not completely there, if one is not.
///
/// # Errors
/// What is not as it must be.
fn compare_frames(
    (image, loaded): (&Dataset<'_>, &NativeFrames<'_>),
    (unread_image, unread): (&Dataset<'_>, &NativeFrames<'_>),
    source: &mut Cursor<&[u8]>,
    deflated: bool,
) -> Result<(Native, Option<NativeFrameError>), String> {
    let element = held(image).ok_or("no pixel data")?;
    let value = element.value_bytes().ok_or("the value is not in memory")?;
    let value_len = u64::try_from(value.len()).map_err(|error| error.to_string())?;
    let bits = frame_bits(image).ok_or("the attributes cannot be read")?;

    // The second read is one that leaves the value unread, or the comparison would say nothing.
    let mut native = Native::default();
    let deferred = match held(unread_image).map(|element| &element.value) {
        Some(Value::Deferred(deferred)) => Some(*deferred),
        _ => None,
    };
    if deferred.is_none() && !deflated && value_len > u64::from(DEFER_ABOVE) {
        return Err(format!("{value_len} bytes were not left unread"));
    }
    if let Some(deferred) = deferred {
        native.deferred = 1;
        let words = !matches!(element.vr, Vr::Ob | Vr::Un);
        native.swapped = usize::from(words && deferred.byte_order == ByteOrder::BigEndian);
    }

    let count = loaded.len();
    if unread.len() != count || unread.description() != loaded.description() {
        return Err("the deferred data set has another description".to_owned());
    }
    let mut first = 0;
    for index in 0..count {
        let end = first + bits;
        let frame = match loaded.get(index) {
            Ok(frame) if end.div_ceil(8) <= value_len => frame,
            Err(error @ NativeFrameError::Truncated { .. }) if end.div_ceil(8) > value_len => {
                // This one and the last, and with them each between.
                for index in [index, count - 1] {
                    for result in [loaded.get(index), unread.load(index, source)] {
                        if !matches!(
                            result,
                            Err(NativeFrameError::Truncated { index: named, .. }) if named == index
                        ) {
                            return Err(format!("frame {index} is not reported as truncated"));
                        }
                    }
                }
                return Ok((native, Some(error)));
            }
            Ok(_) => return Err(format!("frame {index} is not all there, but was given")),
            Err(error) => return Err(format!("frame {index}, loaded: {error}")),
        };
        if !holds_frame(value, first, bits, &frame) {
            return Err(format!("frame {index} is not the bits of the value"));
        }
        let read = unread
            .load(index, source)
            .map_err(|error| format!("frame {index}, deferred: {error}"))?;
        if read != frame {
            return Err(format!("frame {index} differs, loaded and deferred"));
        }
        native.frames += 1;
        if deferred.is_some() && first % 8 != 0 {
            native.unaligned += 1;
        }
        first = end;
    }

    let frames_len = first.div_ceil(8);
    let surplus = value_len - frames_len;
    let padding = u64::from(frames_len % 2 == 1 && surplus > 0);
    for frames in [loaded, unread] {
        if frames.surplus_len() != surplus - padding {
            return Err(format!(
                "{} surplus bytes, not {}",
                frames.surplus_len(),
                surplus - padding
            ));
        }
    }
    Ok((native, None))
}

impl Findings {
    /// The failure an entry states for the file, as `scan` drafts it, with the reason: that of the
    /// first image that fails. `None` where none does.
    pub fn draft(&self) -> Option<(Failure, String)> {
        let failure = self.failed.first()?.failure?;
        Some((failure, self.list()))
    }

    /// For `--report`: how many images are described, the frames of the native ones, and each image
    /// that fails.
    pub fn describe(&self) -> String {
        if *self == Self::default() {
            return "no pixel data".to_owned();
        }
        let mut parts = vec![format!("{} described", self.described)];
        if self.native.images > 0 {
            parts.push(format!(
                "{} native with {} frame(s)",
                self.native.images, self.native.frames
            ));
        }
        if self.encapsulated.images > 0 {
            parts.push(format!(
                "{} encapsulated with {} frame(s) decoded",
                self.encapsulated.images, self.encapsulated.frames
            ));
        }
        if self.encapsulated.skipped > 0 {
            parts.push(format!(
                "{} encapsulated without a decoder",
                self.encapsulated.skipped
            ));
        }
        for (path, text) in self.contradictions.iter().take(SHOWN) {
            parts.push(format!("{}: {text}", image_name(path)));
        }
        for (path, bytes) in self.surplus.iter().take(SHOWN) {
            parts.push(format!(
                "{}: {bytes} byte(s) after the last frame",
                image_name(path)
            ));
        }
        if !self.failed.is_empty() {
            parts.push(format!("{} failed: {}", self.failed.len(), self.list()));
        }
        parts.extend(self.wrong.iter().take(SHOWN).cloned());
        parts.join(", ")
    }

    /// The images that fail, the first few of them.
    fn list(&self) -> String {
        let mut list: Vec<String> = self
            .failed
            .iter()
            .take(SHOWN)
            .map(ToString::to_string)
            .collect();
        if self.failed.len() > SHOWN {
            list.push(format!("... {} more", self.failed.len() - SHOWN));
        }
        list.join("; ")
    }

    /// What is wrong with the findings against the entry's `expect.pixels`.
    fn problem(&self, entry: &Entry) -> Option<String> {
        let Some(expected) = entry.expect.pixels.as_ref().map(|pixels| pixels.error) else {
            return (!self.failed.is_empty()).then(|| {
                format!(
                    "pixels: an image fails, and expect.pixels states no error: {}",
                    self.list()
                )
            });
        };
        if self.failed.is_empty() {
            return Some(format!(
                "pixels: {}, but expect.pixels states {}; remove it",
                self.describe(),
                expected.name()
            ));
        }
        let others: Vec<String> = self
            .failed
            .iter()
            .filter(|failed| failed.failure != Some(expected))
            .take(SHOWN)
            .map(ToString::to_string)
            .collect();
        (!others.is_empty()).then(|| {
            format!(
                "pixels: not {}, the one error expect.pixels states for the images that fail: {}",
                expected.name(),
                others.join("; ")
            )
        })
    }
}

/// The first few of `texts`, and how many more there are.
fn shown(texts: &[String]) -> String {
    let mut shown: Vec<String> = texts.iter().take(SHOWN).cloned().collect();
    if texts.len() > SHOWN {
        shown.push(format!("... {} more", texts.len() - SHOWN));
    }
    shown.join(", ")
}

/// The counts of a run, for its summary.
#[derive(Default)]
pub struct Tally {
    /// Files that hold pixel data.
    files: usize,
    described: usize,
    native: Native,
    encapsulated: Encapsulated,
    /// What encapsulated images contradict their attributes in, by file.
    contradictions: Vec<String>,
    /// The images with bytes after their last frame, by file.
    surplus: Vec<String>,
    /// The files each failure is found in.
    failed: BTreeMap<&'static str, usize>,
}

impl Tally {
    /// Counts what the images of `entry`'s file came to, and returns what is wrong with it.
    pub fn check(&mut self, entry: &Entry, findings: &Findings) -> Vec<String> {
        if findings.described > 0 || !findings.failed.is_empty() {
            self.files += 1;
        }
        self.described += findings.described;
        self.native += findings.native;
        self.encapsulated += findings.encapsulated;
        self.contradictions.extend(
            findings
                .contradictions
                .iter()
                .map(|(path, text)| format!("{} ({}): {text}", entry.id, image_name(path))),
        );
        self.surplus.extend(
            findings
                .surplus
                .iter()
                .map(|(path, bytes)| format!("{} ({}) {bytes}", entry.id, image_name(path))),
        );
        let mut names: Vec<&str> = findings
            .failed
            .iter()
            .map(|failed| failed.failure.map_or("?", Failure::name))
            .collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            *self.failed.entry(name).or_default() += 1;
        }
        let wrong = findings.wrong.iter().take(SHOWN);
        wrong
            .map(|wrong| format!("pixels: {wrong}"))
            .chain(findings.problem(entry))
            .collect()
    }

    pub fn print(&self) {
        let failed: Vec<String> = self
            .failed
            .iter()
            .map(|(name, files)| format!("{name} {files}"))
            .collect();
        println!(
            "pixel data (REQ-CODEC-0001): {} image(s) described, items included, in {} file(s) \
             that hold any; files with an image that fails (expect.pixels): {}",
            self.described,
            self.files,
            if failed.is_empty() {
                "none".to_owned()
            } else {
                failed.join(", ")
            }
        );
        println!(
            "native frames (REQ-CODEC-0002): {} frame(s) of {} image(s) equal, loaded and \
             deferred; {} image(s) left unread, {} of them in big-endian words, and {} frame(s) \
             in them that start within a byte; bytes after the last frame: {}",
            self.native.frames,
            self.native.images,
            self.native.deferred,
            self.native.swapped,
            self.native.unaligned,
            if self.surplus.is_empty() {
                "none".to_owned()
            } else {
                shown(&self.surplus)
            }
        );
        println!(
            "decoded frames (REQ-CODEC-0005): {} frame(s) of {} encapsulated image(s) equal, loaded \
             and deferred; {} image(s) skipped, without a decoder; {} frame(s) that contradict \
             their attributes{}",
            self.encapsulated.frames,
            self.encapsulated.images,
            self.encapsulated.skipped,
            self.encapsulated.contradicting,
            if self.contradictions.is_empty() {
                String::new()
            } else {
                format!(": {}", shown(&self.contradictions))
            }
        );
    }

    /// What is wrong with a run over the whole corpus: what it is about but met none of, and so
    /// checked by nothing.
    pub fn vacuous(&self) -> Vec<String> {
        let truncated = self.failed.get(Failure::Truncated.name());
        [
            ("image with a description", self.described),
            ("image that fails", self.failed.len()),
            ("native image left unread", self.native.deferred),
            ("one in big-endian words", self.native.swapped),
            ("frame that starts within a byte", self.native.unaligned),
            ("truncated frame", truncated.copied().unwrap_or_default()),
            ("image with surplus bytes", self.surplus.len()),
            ("decoded frame", self.encapsulated.frames),
        ]
        .into_iter()
        .filter(|(_, count)| *count == 0)
        .map(|(what, _)| format!("pixels: no {what} was met, and the corpus needs one"))
        .collect()
    }
}

/// What is wrong with `entry`'s `expect.pixels` itself, if it has one.
pub fn expectation_problem(entry: &Entry) -> Option<&'static str> {
    let expected = entry.expect.pixels.as_ref()?;
    if expected.why.trim().is_empty() {
        return Some("expect.pixels must say why");
    }
    matches!(entry.expect.parse, ParseExpect::Error { .. })
        .then_some("expect.pixels is for a file that parses")
}

#[cfg(test)]
mod tests {
    use dcmkit::codecs::{
        CodecError, CodecRegistry, ImageFrameError, NativeFrameError, PhotometricInterpretation,
        PixelDescriptionError,
    };
    use dcmkit::core::Vr;
    use dcmkit::dictionary::{tags, uids};
    use dcmkit::encoding::TransferSyntax;
    use dcmkit::object::{
        DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, FrameError, OffsetTable,
    };
    use dcmkit::parser::{WriteOptions, read_file, write_file};

    use super::{Failure, Findings, Tally, holds_frame};
    use crate::manifest::{Entry, Manifest, ReadMode};

    /// What the images of a file of `set` in `syntax` come to.
    fn run_in(set: &Dataset<'static>, syntax: TransferSyntax) -> Findings {
        let mut set = set.clone();
        set.set_uid(tags::SOP_CLASS_UID, "1.2.3").expect("UI");
        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4").expect("UI");
        let file = DicomFile::new(FileMeta::default(), set);
        let written = write_file(&file, syntax, WriteOptions::new()).expect("a file");
        let file = read_file(&written.bytes).expect("reads");
        super::run(&file, &written.bytes, ReadMode::Part10)
    }

    fn run(set: &Dataset<'static>) -> Findings {
        run_in(set, TransferSyntax::ExplicitVrLittleEndian)
    }

    /// An image of 1-bit pixels, `frames` frames of 13 by 13, and `more` bytes after them.
    fn bits(frames: i32, more: usize) -> Dataset<'static> {
        let mut set = image();
        for (tag, value) in [
            (tags::ROWS, 13),
            (tags::COLUMNS, 13),
            (tags::BITS_ALLOCATED, 1),
            (tags::BITS_STORED, 1),
            (tags::HIGH_BIT, 0),
        ] {
            set.set_u16s(tag, &[value]).expect("US");
        }
        set.set_integers(tags::NUMBER_OF_FRAMES, &[frames])
            .expect("IS");
        let length = (169 * usize::try_from(frames).expect("positive")).div_ceil(16) * 2 + more;
        let value: Vec<u8> = (0..length)
            .map(|at| u8::try_from(at * 37 % 251).expect("a byte"))
            .collect();
        set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, value));
        set
    }

    /// An image with a description, and its pixel data.
    fn image() -> Dataset<'static> {
        let mut set = Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::ROWS, 2),
            (tags::COLUMNS, 2),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            set.set_u16s(tag, &[value]).expect("US");
        }
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("CS");
        set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 4]));
        set
    }

    fn missing() -> Dataset<'static> {
        let mut set = image();
        set.remove(tags::SAMPLES_PER_PIXEL);
        set
    }

    fn contradiction() -> Dataset<'static> {
        let mut set = image();
        set.set_u16s(tags::BITS_ALLOCATED, &[12]).expect("US");
        set
    }

    /// `set` with `icons` as the items of an Icon Image Sequence, in an item of another sequence.
    fn with_icons(mut set: Dataset<'static>, icons: Vec<Dataset<'static>>) -> Dataset<'static> {
        let mut item = Dataset::new();
        item.set_sequence(tags::ICON_IMAGE_SEQUENCE, icons)
            .expect("SQ");
        set.set_sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item])
            .expect("SQ");
        set
    }

    fn entry(expect: &str) -> Entry {
        let text = format!(
            "schema = {}\n[[file]]\nid = \"a\"\npath = \"a\"\nsha256 = \"{}\"\nclass = \"good\"\n\
             transfer_syntax = \"ExplicitVRLittleEndian\"\nexpect = {{ parse = \"ok\"{expect} }}\n",
            crate::manifest::SCHEMA,
            "a".repeat(64)
        );
        Manifest::parse(&text, true).expect("valid").files.remove(0)
    }

    fn problem(expect: &str, findings: &Findings) -> Option<String> {
        let problems = Tally::default().check(&entry(expect), findings);
        assert!(problems.len() <= 1, "{problems:?}");
        problems.into_iter().next()
    }

    const MISSING: &str = r#", pixels = { error = "Missing", why = "x" }"#;

    #[test]
    fn every_image_at_any_depth_is_described_by_its_own_attributes() {
        let findings = run(&with_icons(image(), vec![image(), image()]));
        assert_eq!((findings.described, findings.failed.len()), (3, 0));
        assert_eq!(findings.describe(), "3 described, 3 native with 3 frame(s)");
        assert_eq!(problem("", &findings), None);
        assert_eq!(findings.draft(), None);

        let findings = run(&with_icons(image(), vec![image(), missing()]));
        assert_eq!(
            findings.describe(),
            "2 described, 2 native with 2 frame(s), 1 failed: item (0008,1140)[0].(0088,0200)[1]: Missing: Samples per Pixel \
             (0028,0002) is missing or empty"
        );

        // Without pixel data there is nothing to describe, whatever the attributes are.
        let mut none = missing();
        none.remove(tags::PIXEL_DATA);
        let findings = run(&none);
        assert_eq!(findings.describe(), "no pixel data");
        assert_eq!(problem("", &findings), None);
    }

    #[test]
    fn a_failure_is_stated_with_its_variant_or_fails_the_run() {
        let failed = run(&missing());
        assert_eq!(problem(MISSING, &failed), None);
        let err = problem("", &failed).expect("not stated");
        assert!(
            err.contains("data set: Missing: Samples per Pixel"),
            "{err}"
        );
        let err = problem(MISSING, &run(&contradiction())).expect("another");
        assert!(err.contains("not Missing"), "{err}");
        assert!(err.contains("BitsAllocated: Bits Allocated"), "{err}");

        // A statement that no longer holds.
        let err = problem(MISSING, &run(&image())).expect("described");
        assert!(
            err.contains("1 described") && err.contains("remove it"),
            "{err}"
        );
        let err = problem(MISSING, &run(&Dataset::new())).expect("nothing to describe");
        assert!(err.contains("no pixel data"), "{err}");
    }

    /// The key names one variant, and every image without a description must fail with it.
    #[test]
    fn a_second_way_to_fail_is_not_hidden_by_the_first() {
        let same = run(&with_icons(missing(), vec![missing(), image()]));
        assert_eq!(problem(MISSING, &same), None);

        let two = run(&with_icons(missing(), vec![contradiction()]));
        let (failure, why) = two.draft().expect("two failures");
        assert_eq!(failure, Failure::Missing, "the data set's own");
        assert!(why.contains("data set: Missing"), "{why}");
        assert!(why.contains("(0088,0200)[0]: BitsAllocated"), "{why}");
        for expect in [
            MISSING,
            r#", pixels = { error = "BitsAllocated", why = "x" }"#,
        ] {
            assert!(problem(expect, &two).is_some(), "{expect}");
        }
    }

    #[test]
    fn each_failure_has_the_name_of_its_variant() {
        let tag = tags::ROWS;
        let errors = [
            PixelDescriptionError::Missing { tag },
            PixelDescriptionError::Unread { tag },
            PixelDescriptionError::Value {
                tag,
                source: dcmkit::codecs::AttributeError::NotAllowed { value: 0 },
            },
            PixelDescriptionError::SeveralPixelData {
                first: tags::FLOAT_PIXEL_DATA,
                second: tags::PIXEL_DATA,
            },
            PixelDescriptionError::BitsAllocated {
                bits_allocated: 12,
                pixel_data: tags::PIXEL_DATA,
            },
            PixelDescriptionError::BitsStored {
                bits_stored: 9,
                bits_allocated: 8,
            },
            PixelDescriptionError::HighBit {
                high_bit: 8,
                bits_stored: 8,
                bits_allocated: 8,
            },
            PixelDescriptionError::SamplesPerPixel {
                samples_per_pixel: 2,
                photometric_interpretation: PhotometricInterpretation::Rgb,
            },
            PixelDescriptionError::TooLarge {
                rows: 1,
                columns: 1,
                samples_per_pixel: 1,
                bits_allocated: 8,
                number_of_frames: 1,
            },
            PixelDescriptionError::NoNativeSize {
                photometric_interpretation: PhotometricInterpretation::YbrPartial420,
                columns: 2,
            },
        ];
        let frames = [
            Failure::Sequence,
            Failure::Truncated,
            Failure::OffsetTableCount,
            Failure::Malformed,
            Failure::Unsupported,
            Failure::NotEncapsulated,
        ];
        assert_eq!(errors.len() + frames.len(), Failure::ALL.len());
        for (error, failure) in errors.iter().zip(Failure::ALL) {
            assert_eq!(Failure::of(error), Some(failure));
            assert!(
                format!("{error:?}").starts_with(failure.name()),
                "{error:?}"
            );
            assert_eq!(Failure::try_from(failure.name().to_owned()), Ok(failure));
        }
        for (error, failure) in [
            (NativeFrameError::Sequence, Failure::Sequence),
            (
                NativeFrameError::Truncated {
                    index: 0,
                    needed: 2,
                    value_len: 1,
                },
                Failure::Truncated,
            ),
        ] {
            assert_eq!(Failure::of_frames(&error), Some(failure));
            assert!(format!("{error:?}").starts_with(failure.name()));
        }
        assert_eq!(Failure::of_frames(&NativeFrameError::Deferred), None);
        let index = 0;
        let source = CodecError::malformed("x");
        assert!(format!("{source:?}").starts_with(Failure::Malformed.name()));
        let malformed = ImageFrameError::Codec { index, source };
        assert_eq!(Failure::of_decoding(&malformed), Some(Failure::Malformed));
        let count = FrameError::OffsetTableCount {
            table: OffsetTable::Basic,
            entries: 5,
            number_of_frames: 4,
        };
        assert!(format!("{count:?}").starts_with(Failure::OffsetTableCount.name()));
        let count = ImageFrameError::Frames(count);
        assert_eq!(
            Failure::of_decoding(&count),
            Some(Failure::OffsetTableCount)
        );
        let source = CodecError::unsupported("x");
        let unsupported = ImageFrameError::Codec { index, source };
        assert_eq!(
            Failure::of_decoding(&unsupported),
            Some(Failure::Unsupported)
        );
        let bytes = ImageFrameError::NotEncapsulated {
            uid: "1.2.3".to_owned(),
        };
        assert!(format!("{bytes:?}").starts_with(Failure::NotEncapsulated.name()));
        assert_eq!(Failure::of_decoding(&bytes), Some(Failure::NotEncapsulated));
        let malformed = Failure::try_from("Malformed".to_owned());
        assert_eq!(malformed, Ok(Failure::Malformed));
        let err = Failure::try_from("Deferred".to_owned()).unwrap_err();
        assert!(err.contains("one of Missing, Unread"), "{err}");
    }

    /// Both reads of an image in either byte order, and what a value of the wrong length is.
    // Covers: REQ-CODEC-0002
    #[test]
    fn every_native_frame_is_compared_loaded_and_deferred() {
        for (syntax, swapped) in [
            (TransferSyntax::ExplicitVrLittleEndian, 0),
            (TransferSyntax::ExplicitVrBigEndian, 1),
        ] {
            let native = run_in(&bits(5, 0), syntax).native;
            let counts = (native.images, native.frames, native.deferred);
            assert_eq!(counts, (1, 5, 1), "{syntax:?}");
            assert_eq!((native.swapped, native.unaligned), (swapped, 4));
        }
        // No value of a deflated data set is left unread.
        let syntax = TransferSyntax::DeflatedExplicitVrLittleEndian;
        let findings = run_in(&bits(5, 0), syntax);
        assert_eq!((findings.native.frames, findings.native.deferred), (5, 0));
        assert_eq!(problem("", &findings), None);

        let findings = run(&bits(5, 128));
        assert_eq!(problem("", &findings), None);
        assert_eq!(
            findings.describe(),
            "1 described, 1 native with 5 frame(s), data set: 128 byte(s) after the last frame"
        );

        let mut short = bits(5, 0);
        short
            .set_integers(tags::NUMBER_OF_FRAMES, &[8])
            .expect("IS");
        let findings = run(&short);
        assert_eq!(findings.native.frames, 5);
        let err = problem("", &findings).expect("not stated");
        assert!(err.contains("data set: Truncated: frame 5"), "{err}");
        let truncated = r#", pixels = { error = "Truncated", why = "x" }"#;
        assert_eq!(problem(truncated, &findings), None);
        assert!(problem(truncated, &run(&bits(5, 0))).is_some());
    }

    /// `image()` with these fragments, a frame each, and what its file in `uid` comes to.
    fn run_fragments(uid: &str, fragments: Vec<Vec<u8>>) -> Findings {
        let mut set = image();
        let frames = i32::try_from(fragments.len()).expect("few");
        set.set_integers(tags::NUMBER_OF_FRAMES, &[frames])
            .expect("IS");
        let data = EncapsulatedPixelData::new(vec![], fragments);
        set.insert(DataElement::encapsulated_pixel_data(data));
        run_in(&set, TransferSyntax::from_uid(uid).expect("known"))
    }

    #[test]
    fn an_encapsulated_image_without_a_decoder_is_skipped() {
        let codecs = CodecRegistry::new();
        assert!(!super::has_decoder(&codecs, uids::JPEG2000MC));
        assert!(super::has_decoder(&codecs, uids::RLE_LOSSLESS));
        let findings = run_fragments(uids::JPEG2000MC, vec![vec![0; 100]]);
        assert_eq!(
            findings.describe(),
            "1 described, 1 encapsulated without a decoder"
        );
        assert_eq!(problem("", &findings), None);
    }

    /// One segment of `runs`, which starts after the header.
    fn rle(runs: &[u8]) -> Vec<u8> {
        let mut codestream = vec![0; 64];
        codestream[0] = 1;
        codestream[4] = 64;
        codestream.extend(runs);
        codestream
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn every_encapsulated_frame_with_a_decoder_is_decoded() {
        let whole = rle(&[0xFD, 1]);
        let surplus = rle(&[0xFD, 1, 0, 0, 0, 0]);
        let short = rle(&[0xFE, 1]);
        let findings = run_fragments(uids::RLE_LOSSLESS, vec![whole.clone(), surplus]);
        assert_eq!(
            findings.describe(),
            "1 described, 1 encapsulated with 2 frame(s) decoded, data set: 3 bytes too many \
             follow the frame"
        );
        assert_eq!(findings.encapsulated.contradicting, 1);
        assert_eq!(problem("", &findings), None);

        // One failure of the image, and the frames beside it are decoded.
        let fragments = vec![short.clone(), whole, short];
        let findings = run_fragments(uids::RLE_LOSSLESS, fragments);
        assert_eq!(findings.encapsulated.frames, 1);
        assert_eq!(findings.failed.len(), 1);
        let err = problem("", &findings).expect("not stated");
        assert!(err.contains("data set: Malformed: frame 0"), "{err}");
        let malformed = r#", pixels = { error = "Malformed", why = "x" }"#;
        assert_eq!(problem(malformed, &findings), None);

        // Fragments that do not tell the frames apart are no failure an entry can state.
        let mut set = image();
        set.set_integers(tags::NUMBER_OF_FRAMES, &[2]).expect("IS");
        let data = EncapsulatedPixelData::new(vec![], vec![rle(&[0xFD, 1]); 3]);
        set.insert(DataElement::encapsulated_pixel_data(data));
        let syntax = TransferSyntax::from_uid(uids::RLE_LOSSLESS).expect("known");
        let findings = run_in(&set, syntax);
        assert!(problem("", &findings).is_some());
        assert!(problem(malformed, &findings).is_some());
    }

    #[test]
    fn a_frame_that_is_not_the_bits_of_the_value_is_found() {
        let value = [0b1010_1010, 0b1100_1100, 0b0000_1111];
        assert!(holds_frame(&value, 8, 8, &[0b1100_1100]));
        assert!(!holds_frame(&value, 8, 8, &[0b1100_1101]));
        assert!(!holds_frame(&value, 8, 8, &[0b1100_1100, 0]), "too long");
        // Six bits from the fourth one on.
        assert!(holds_frame(&value, 3, 6, &[0b01_0101]));
        assert!(!holds_frame(&value, 3, 6, &[0b11_0101]));
        assert!(!holds_frame(&value, 3, 6, &[0b1001_0101]), "bits after it");
    }

    #[test]
    fn a_frame_that_differs_fails_whatever_the_entry_states() {
        let findings = Findings {
            wrong: vec!["data set: frame 0 differs".to_owned()],
            ..run(&missing())
        };
        assert_eq!(
            problem(MISSING, &findings),
            Some("pixels: data set: frame 0 differs".to_owned())
        );
    }

    #[test]
    fn a_run_that_meets_none_of_a_kind_checks_nothing() {
        let mut tally = Tally::default();
        assert_eq!(tally.vacuous().len(), 8);
        let syntax = uids::RLE_LOSSLESS;
        tally.check(&entry(""), &run_fragments(syntax, vec![rle(&[0xFD, 1])]));
        tally.check(&entry(""), &run(&image()));
        assert_eq!(tally.vacuous().len(), 6, "too small to be left unread");
        tally.check(&entry(MISSING), &run(&missing()));
        assert_eq!(tally.vacuous().len(), 5);
        let big = TransferSyntax::ExplicitVrBigEndian;
        tally.check(&entry(""), &run_in(&bits(5, 2), big));
        assert_eq!(
            tally.vacuous(),
            ["pixels: no truncated frame was met, and the corpus needs one"]
        );
        let mut short = bits(1, 0);
        short
            .set_integers(tags::NUMBER_OF_FRAMES, &[2])
            .expect("IS");
        tally.check(&entry(""), &run(&short));
        assert!(tally.vacuous().is_empty());
    }
}
