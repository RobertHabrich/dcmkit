//! What the target `transcode` checks: a small image instance made from the input, converted to another
//! transfer syntax (REQ-CODEC-0011).
//!
//! # The input
//!
//! | Bytes | Meaning |
//! |---|---|
//! | 0 | the transfer syntax the image is in, by [`syntax`] |
//! | 1 | the one it is converted to |
//! | 2 | the most bytes a decoded frame may have, by [`limit`], up to 1 MiB |
//! | 3 | the most bytes of Pixel Data that may be made, by [`limit`] |
//! | 4 to 11 | the attributes, by [`Image`] |
//! | 12 | Number of Frames, none for 0 |
//! | 13 | flags: bits 0 and 1, the offset table by [`TABLES`]; then [`REPEATED`], [`ICON`], [`UNREAD`], [`OVERLAY`] and [`LOSSY`] |
//! | 14 | modulo 4, how often the pixel data is cut into fragments |
//! | 15 to 20 | where, each a little-endian number modulo the length of the pixel data |
//! | the rest | the pixel data: the bytes of the fragments, or, in an uncompressed transfer syntax, the value |

use std::io::Cursor;
use std::sync::OnceLock;

use dcmkit::codecs::{
    DecodeLimits, ImageFrame, ImageFrames, ImageTranscodeError, LossyUid,
    PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleType, Transcoded,
    Transcoder,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{self, tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
use dcmkit::parser::{
    ReadOptions, WriteError, WriteOptions, read_file, read_file_from, write_file,
};

use super::{Header, Image, UNCOMPRESSED, code_of, decodable, limit, named, registry, show};

/// The bytes before the pixel data.
pub const HEADER_LEN: usize = 15 + 2 * MAX_CUTS;

const MAX_CUTS: usize = 3;

/// The most frames that [`REPEATED`] makes.
const MAX_REPEATED: u8 = 8;

const MAX_FRAME_LEN: usize = 1024 * 1024;

/// That of a frame of single bits that is encoded as JPEG 2000, which takes 4 bytes for each of them: so it
/// takes 8 MiB at most, and not 32.
const MAX_BITS_LEN: usize = 256 * 1024;

/// What each compressed frame that is made counts beside its bytes, by the documentation of
/// [`Transcoder`].
const FRAGMENT_OVERHEAD: usize = 72;

/// The most bytes of Pixel Data for which an image is converted twice, to keep a run short.
const MAX_LEN_TWICE: usize = 64 * 1024;

/// The SOP Instance UID of the image.
const INSTANCE: &str = "1.2.826.0.1.3680043.9.9999.707";

/// The kinds of offset table.
pub const TABLES: [Table; 4] = [Table::Empty, Table::Basic, Table::Extended, Table::Wrong];

/// The offset table of compressed frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// A Basic Offset Table without an entry.
    Empty,
    /// A Basic Offset Table that is right if each frame has the same number of fragments.
    Basic,
    /// The same as an Extended Offset Table (7FE0,0001).
    Extended,
    /// A Basic Offset Table whose last entry is no start of a fragment.
    Wrong,
}

/// Each frame, 8 at most, has all of the pixel data, instead of a part.
pub const REPEATED: u8 = 1 << 2;
/// The image has an icon of the same attributes and pixel data.
pub const ICON: u8 = 1 << 3;
/// The image is written to a file and read with its larger values left unread.
pub const UNREAD: u8 = 1 << 4;
/// The attributes have an overlay in the bit above the samples.
pub const OVERLAY: u8 = 1 << 5;
/// The attributes say that the image was compressed with a loss.
pub const LOSSY: u8 = 1 << 6;

/// The compressed transfer syntaxes the library has a codec for, one way or both.
pub fn compressed() -> &'static [&'static str] {
    static COMPRESSED: OnceLock<Vec<&'static str>> = OnceLock::new();
    COMPRESSED.get_or_init(|| {
        dictionary::transfer_syntaxes()
            .map(|entry| entry.value)
            .filter(|uid| decodable().contains(uid) || registry().is_lossy(uid).is_some())
            .filter(|uid| TransferSyntax::from_uid(uid).is_some())
            .collect()
    })
}

/// The transfer syntax that `code` names: an uncompressed one, or a compressed one by [`named`].
pub fn syntax(code: u8) -> TransferSyntax {
    let uncompressed = UNCOMPRESSED.iter().find(|(known, _)| *known == code);
    uncompressed.map_or_else(
        || TransferSyntax::from_uid(named(compressed(), code)).expect("a supported one"),
        |(_, syntax)| *syntax,
    )
}

/// The byte that [`syntax`] takes for `syntax`.
pub fn code_of_syntax(syntax: TransferSyntax) -> u8 {
    let mut uncompressed = UNCOMPRESSED.iter();
    let uncompressed = uncompressed.find(|(_, known)| *known == syntax);
    uncompressed.map_or_else(|| code_of(syntax.uid()), |(code, _)| *code)
}

/// An input, taken apart.
#[derive(Debug, Clone)]
pub struct Input<'i> {
    pub from: TransferSyntax,
    pub to: TransferSyntax,
    pub max_frame_len: u8,
    pub max_pixel_data_len: u8,
    pub image: Image,
    pub frames: u8,
    pub table: Table,
    /// Those of [`REPEATED`] and the others that are set.
    pub flags: u8,
    /// Where the pixel data is cut, at most 3 times.
    pub cuts: Vec<u16>,
    pub pixel_data: &'i [u8],
}

impl<'i> Input<'i> {
    pub fn parse(input: &'i [u8]) -> Self {
        let (header, pixel_data) = Header::split(input, HEADER_LEN);
        let flags = header.byte(13);
        let cuts = usize::from(header.byte(14)) % (MAX_CUTS + 1);
        Self {
            from: syntax(header.byte(0)),
            to: syntax(header.byte(1)),
            max_frame_len: header.byte(2),
            max_pixel_data_len: header.byte(3),
            image: Image::read(&header, 4),
            frames: header.byte(12),
            table: TABLES[usize::from(flags & 3)],
            flags: flags & !3,
            cuts: (0..cuts).map(|cut| header.u16(15 + 2 * cut)).collect(),
            pixel_data,
        }
    }

    /// The bytes of the input.
    ///
    /// # Panics
    /// If the pixel data is cut more than 3 times.
    pub fn to_bytes(&self) -> Vec<u8> {
        assert!(self.cuts.len() <= MAX_CUTS);
        let table = TABLES.iter().position(|table| *table == self.table);
        let number = |number: usize| u8::try_from(number).expect("a small number");
        let mut bytes = vec![
            code_of_syntax(self.from),
            code_of_syntax(self.to),
            self.max_frame_len,
            self.max_pixel_data_len,
        ];
        bytes.extend(self.image.to_bytes());
        bytes.extend([
            self.frames,
            self.flags | number(table.expect("one of the list")),
            number(self.cuts.len()),
        ]);
        bytes.extend(self.cuts.iter().flat_map(|cut| cut.to_le_bytes()));
        bytes.resize(HEADER_LEN, 0);
        bytes.extend(self.pixel_data);
        bytes
    }

    fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// The fragments, each of an even length but the last of the pixel data, which the writer pads.
    fn fragments(&self) -> Vec<&'i [u8]> {
        let len = self.pixel_data.len();
        let mut cuts: Vec<usize> = (self.cuts.iter())
            .map(|cut| usize::from(*cut) % (len + 1) / 2 * 2)
            .collect();
        cuts.sort_unstable();
        cuts.push(len);
        let mut start = 0;
        let of_one: Vec<&[u8]> = cuts
            .into_iter()
            .map(|end| {
                let fragment = &self.pixel_data[start..end];
                start = end;
                fragment
            })
            .collect();
        let times = if self.has(REPEATED) {
            self.frames.clamp(1, MAX_REPEATED)
        } else {
            1
        };
        of_one.repeat(times.into())
    }

    /// Puts the pixel data into `set`, and its offset table.
    fn put_pixel_data(&self, set: &mut Dataset<'i>) {
        if !self.from.is_encapsulated() {
            let vr = if self.image.allocated > 8 {
                Vr::Ow
            } else {
                Vr::Ob
            };
            set.insert(DataElement::bytes(tags::PIXEL_DATA, vr, self.pixel_data));
            return;
        }
        let fragments = self.fragments();
        let frames = usize::from(self.frames.max(1)).min(fragments.len());
        let each = fragments.len() / frames;
        let mut starts = Vec::new();
        let mut lengths = Vec::new();
        let mut at = 0;
        for frame in fragments.chunks(each).take(frames) {
            starts.push(at);
            lengths.push(frame.iter().map(|fragment| fragment.len()).sum::<usize>());
            // A header, and the padding.
            at += frame
                .iter()
                .map(|fragment| 8 + fragment.len().next_multiple_of(2))
                .sum::<usize>();
        }
        let table = |starts: &[usize]| -> Vec<u32> {
            let offset = |start: &usize| u32::try_from(*start).expect("a small image");
            starts.iter().map(offset).collect()
        };
        let table = match self.table {
            Table::Empty => vec![],
            Table::Basic => table(&starts),
            Table::Wrong => {
                if let Some(last) = starts.last_mut() {
                    *last += 2;
                }
                table(&starts)
            }
            Table::Extended => {
                for (tag, numbers) in [
                    (tags::EXTENDED_OFFSET_TABLE, &starts),
                    (tags::EXTENDED_OFFSET_TABLE_LENGTHS, &lengths),
                ] {
                    let bytes = numbers.iter().flat_map(|number| {
                        let number = u64::try_from(*number).expect("64 bits");
                        number.to_le_bytes()
                    });
                    set.insert(DataElement::bytes(tag, Vr::Ov, bytes.collect::<Vec<u8>>()));
                }
                vec![]
            }
        };
        set.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(table, fragments),
        ));
    }

    /// The image instance.
    fn file(&self) -> DicomFile<'i> {
        let mut set: Dataset<'i> = self.image.attributes();
        if self.frames > 0 {
            set.set_integers(tags::NUMBER_OF_FRAMES, &[self.frames.into()])
                .expect("of VR IS");
        }
        self.put_pixel_data(&mut set);
        if self.has(ICON) {
            let icon = set.clone();
            set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
        }
        if self.has(OVERLAY) {
            let above = self.image.high_bit.saturating_add(1);
            for (tag, value) in [
                (tags::OVERLAY_BITS_ALLOCATED, self.image.allocated),
                (tags::OVERLAY_BIT_POSITION, above),
            ] {
                set.set_u16s(tag, &[value]).expect("of VR US");
            }
        }
        let texts = [
            (tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
            (tags::SOP_INSTANCE_UID, INSTANCE),
            (tags::LOSSY_IMAGE_COMPRESSION, "01"),
        ];
        let count = if self.has(LOSSY) { 3 } else { 2 };
        for (tag, value) in texts.into_iter().take(count) {
            set.set_str(tag, value).expect("of its VR");
        }
        let mut meta = Dataset::new();
        meta.set_str(tags::TRANSFER_SYNTAX_UID, self.from.uid())
            .expect("of VR UI");
        DicomFile::new(FileMeta::new(meta), set)
    }
}

/// What became of the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It is in the other transfer syntax.
    Converted,
    /// There is a typed error.
    Refused,
}

/// Converts the image of `input` and checks what [`Transcoder`] promises: that nothing panics; that
/// the result reads, in the transfer syntax asked for; that the Pixel Data made for it is within the
/// limit, and, up to 64 KiB of it, is refused with a limit of one byte less; that where nothing was to
/// convert, the bytes stayed; that otherwise every frame decodes, to the samples it had if the target
/// is lossless, and the attributes say what the frames are; and that a loss is stated.
///
/// A loss is allowed, so that lossy targets are converted to as well, and no image is refused for it. The
/// SOP Instance UID of a lossy result is kept, as a new one is random.
///
/// # Panics
/// When a promise is broken: that is the finding.
pub fn check(input: &[u8]) -> Outcome {
    let input = Input::parse(input);
    let permitted = limit(input.max_pixel_data_len);
    let (source, result) = match convert(&input, permitted) {
        Ok(converted) => converted,
        Err(Refusal::Written(error)) => {
            show(&error);
            return Outcome::Refused;
        }
        Err(Refusal::Converted(error)) => {
            let allowed = !matches!(error, ImageTranscodeError::LossyNotAllowed { .. });
            assert!(allowed, "a loss is allowed: {error}");
            show(&error);
            return Outcome::Refused;
        }
    };
    result.issues.iter().for_each(show);
    result.warnings.iter().for_each(show);
    assert_eq!(result.sop_instance_uid, None, "it is kept");

    let read = read_file(&result.bytes).expect("a result that reads");
    let (from, to) = (input.from, input.to);
    assert_eq!(read.meta.transfer_syntax(), Some(to));
    let instance = read.dataset.get(tags::SOP_INSTANCE_UID);
    let instance = instance.and_then(|element| element.strings().ok());
    assert_eq!(instance.unwrap_or_default(), [INSTANCE]);

    let icon = |set| Dataset::item(set, tags::ICON_IMAGE_SEQUENCE, 0);
    let icons = icon(&source.dataset).zip(icon(&read.dataset));
    assert_eq!(icons.is_some(), input.has(ICON), "the icon stays");
    let decoded = from.is_encapsulated() && from != to;
    let mut made = 0;
    if decoded || (to.is_encapsulated() && from != to) {
        same_frames(&source.dataset, &read.dataset, &input, to);
        made += made_len(&read.dataset);
        // A transfer syntax that always loses something is to be named here, as the library's own
        // list has it (PS3.3 §C.7.6.1.1.5). Not one that can be lossless too, as JPEG 2000 can.
        let lossy_source = [
            uids::JPEG_BASELINE8_BIT,
            uids::JPEG_EXTENDED12_BIT,
            uids::JPEGXLJPEG_RECOMPRESSION,
        ];
        if registry().is_lossy(to.uid()) == Some(true) || lossy_source.contains(&from.uid()) {
            let stated = read.dataset.get(tags::LOSSY_IMAGE_COMPRESSION);
            let stated = stated.and_then(|element| element.strings().ok());
            assert_eq!(stated.unwrap_or_default(), ["01"], "the loss is not stated");
        }
    } else {
        same_bytes(&source.dataset, &read.dataset);
    }
    if let Some((source, result)) = icons {
        if decoded {
            let native = TransferSyntax::ExplicitVrLittleEndian;
            same_frames(source, result, &input, native);
            made += made_len(result);
        } else {
            same_bytes(source, result);
        }
    }
    assert!(
        made <= permitted,
        "{made} bytes were made, over {permitted}"
    );
    if (1..=MAX_LEN_TWICE).contains(&made) {
        match convert(&input, made - 1) {
            Err(Refusal::Converted(ImageTranscodeError::TooLarge { needed, limit, .. })) => {
                assert!(needed > limit, "{needed} bytes are within {limit}");
            }
            other => panic!("{made} bytes pass a limit of one less: {other:?}"),
        }
    }
    Outcome::Converted
}

/// Why there is no result.
#[derive(Debug)]
enum Refusal {
    /// The image cannot be written to a file, to be read with its values left unread.
    Written(WriteError),
    Converted(ImageTranscodeError),
}

/// The image of `input` and what it was converted to, making at most `max_pixel_data_len` bytes.
fn convert<'i>(
    input: &Input<'i>,
    max_pixel_data_len: usize,
) -> Result<(DicomFile<'i>, Transcoded), Refusal> {
    let transcoder = Transcoder::new(registry().clone())
        .with_decode_limits(decode_limits(input))
        .with_max_pixel_data_len(u64::try_from(max_pixel_data_len).expect("64 bits"))
        .with_lossy(true)
        .with_lossy_uid(LossyUid::Keep);
    let file = input.file();
    if !input.has(UNREAD) {
        let result = transcoder.transcode(&file, input.to);
        return result
            .map(|result| (file, result))
            .map_err(Refusal::Converted);
    }
    let written = write_file(&file, input.from, WriteOptions::new());
    let written = written.map_err(Refusal::Written)?.bytes;
    let mut source = Cursor::new(&written);
    let options = ReadOptions::new().with_defer_values_above(8);
    let unread = read_file_from(&mut source, options).expect("a file as it was written");
    let result = transcoder.transcode_from(&unread, input.to, &mut source);
    let whole = read_file(&written).expect("a file as it was written");
    result
        .map(|result| (whole.into_owned(), result))
        .map_err(Refusal::Converted)
}

fn decode_limits(input: &Input<'_>) -> DecodeLimits {
    let most = if input.image.allocated == 1 && input.to.uid() == uids::JPEG2000_LOSSLESS {
        MAX_BITS_LEN
    } else {
        MAX_FRAME_LEN
    };
    let max_frame_len = limit(input.max_frame_len).min(most);
    DecodeLimits::new().with_max_frame_len(max_frame_len)
}

/// The Pixel Data of `set` as the documentation of [`Transcoder`] counts what is made.
fn made_len(set: &Dataset<'_>) -> usize {
    let pixels = set.get(tags::PIXEL_DATA).expect("pixel data stays");
    match pixels.encapsulated() {
        Some(pixels) => (pixels.fragments.iter())
            .map(|fragment| fragment.len() + FRAGMENT_OVERHEAD)
            .sum(),
        None => pixels.value_bytes().map_or(0, <[u8]>::len),
    }
}

/// Checks that the image in `result`, in the transfer syntax `to`, is that of `source`.
fn same_frames(source: &Dataset<'_>, result: &Dataset<'_>, input: &Input<'_>, to: TransferSyntax) {
    let source = ImageFrames::of(source, input.from.uid(), registry()).expect("it was converted");
    let source = source.with_limits(decode_limits(input));
    let result = ImageFrames::of(result, to.uid(), registry()).expect("a right image");
    assert_eq!(source.len(), result.len(), "the number of frames");
    let lossless = !to.is_encapsulated() || registry().is_lossy(to.uid()) == Some(false);
    for index in 0..source.len() {
        let before = source.get(index).expect("it was converted");
        let after = result.get(index).expect("a right frame");
        let size = |frame: &ImageFrame<'_>| {
            let description = frame.description();
            (
                description.rows(),
                description.columns(),
                description.samples_per_pixel(),
            )
        };
        assert_eq!(size(&before), size(&after), "frame {index}");
        assert_eq!(after.contradictions(), [], "frame {index}");
        if lossless {
            let (is, says) = (after.description(), result.description());
            if *says.photometric_interpretation() == PhotometricInterpretation::YbrRct {
                // How JPEG 2000 encodes RGB (PS3.5 §8.2.4), which decoding undoes.
                assert_eq!(to.uid(), uids::JPEG2000_LOSSLESS, "frame {index}");
                let interpretation = is.photometric_interpretation();
                assert_eq!(
                    *interpretation,
                    PhotometricInterpretation::Rgb,
                    "frame {index}"
                );
                assert_eq!(cells(is), cells(says), "frame {index}");
            } else {
                assert_eq!(is, says, "frame {index}");
            }
            assert!(same_samples(&before, &after), "frame {index} is another");
        } else {
            let (is, says) = (after.description(), result.description());
            assert_eq!(cells(is), cells(says), "frame {index}");
            // A label that is wrong shows in the source only: the decoder believes it.
            if to.uid() == uids::JPEG_BASELINE8_BIT {
                let expected = baseline_label(before.description());
                assert_eq!(
                    *says.photometric_interpretation(),
                    expected,
                    "frame {index}"
                );
            }
            // Chrominance values that pixels share are there for each once the frame is decoded.
            let says = match says.photometric_interpretation() {
                PhotometricInterpretation::YbrFull422 => &PhotometricInterpretation::YbrFull,
                says => says,
            };
            assert_eq!(is.photometric_interpretation(), says, "frame {index}");
        }
    }
}

/// The Photometric Interpretation of an image in JPEG Baseline that was `description`: the encoder of
/// the registry makes `YBR_FULL_422` of every color image, and leaves the others as they are
/// ([`JpegColor::Ybr422`](dcmkit::codecs::JpegColor::Ybr422)).
fn baseline_label(description: &PixelDescription) -> PhotometricInterpretation {
    match description.samples_per_pixel() {
        1 => description.photometric_interpretation().clone(),
        _ => PhotometricInterpretation::YbrFull422,
    }
}

/// Bits Allocated, Bits Stored, High Bit, and whether the samples are signed.
fn cells(description: &PixelDescription) -> (u16, u16, u16, SampleType) {
    (
        description.bits_allocated(),
        description.bits_stored(),
        description.high_bit(),
        description.sample_type(),
    )
}

/// Whether the samples of two frames are the same. What is in the other bits of their cells, the order
/// of the colors, and whether chrominance values that pixels share are stored once or for each does not
/// matter. Frames without samples this library reads are compared by their bytes.
fn same_samples(one: &ImageFrame<'_>, other: &ImageFrame<'_>) -> bool {
    match (one.samples(), other.samples()) {
        (Ok(one), Ok(other)) => {
            let order = PlanarConfiguration::ColorByPixel;
            one.values(order) == other.values(order)
        }
        (Err(_), Err(_)) => one.data() == other.data(),
        _ => false,
    }
}

/// Checks that the Pixel Data of `result` is that of `source` but for the byte that pads a value.
fn same_bytes(source: &Dataset<'_>, result: &Dataset<'_>) {
    let pixels = |set| Dataset::get(set, tags::PIXEL_DATA).expect("pixel data stays");
    let padded = |before: &[u8], after: &[u8]| {
        let rest = after.strip_prefix(before);
        assert!(matches!(rest, Some([] | [0])), "the pixel data is another");
    };
    let (source, result) = (pixels(source), pixels(result));
    match (source.encapsulated(), result.encapsulated()) {
        (Some(source), Some(result)) => {
            assert_eq!(source.fragments.len(), result.fragments.len());
            for (before, after) in source.fragments.iter().zip(&result.fragments) {
                padded(before, after);
            }
        }
        (None, None) => {
            let bytes = |element: &DataElement<'_>| element.value_bytes().map(<[u8]>::to_vec);
            padded(
                &bytes(source).expect("bytes"),
                &bytes(result).expect("bytes"),
            );
        }
        _ => panic!("the pixel data is of another kind"),
    }
}
