//! The frames of an image through the codecs (REQ-CODEC-0004), native ones among them, and the
//! codec of Encapsulated Uncompressed (REQ-CODEC-0010, PS3.5 Annex A.4.11).

use std::borrow::Cow;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use dcmkit::codecs::{
    CodecError, CodecRegistry, CodestreamHeader, Compression, Contradiction, DecodeLimits,
    DecodeRequest, Decoded, Decoder, EncapsulatedUncompressed, EncapsulatedUncompressedError,
    Encoded, Encoder, ImageFrameError, ImageFrames, NativeFrameError, NativeFrames,
    PhotometricInterpretation, PixelDescription, PixelDescriptionError, PlanarConfiguration,
    SampleType,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{ByteOrder, TransferSyntax};
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, DicomFile,
    EncapsulatedPixelData, FileMeta, FrameError, OffsetTable, Value,
};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file_from, write_file};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

const UNCOMPRESSED: &str = uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;
const PRIVATE: &str = "1.2.826.0.1.3680043.9.9999.7";

/// The attributes of an image whose bits are all stored.
pub(super) fn image(
    (term, samples): (&str, u16),
    (rows, columns): (u16, u16),
    bits: u16,
    frames: i32,
) -> Dataset<'static> {
    let mut set = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples),
        (tags::PLANAR_CONFIGURATION, 0),
        (tags::ROWS, rows),
        (tags::COLUMNS, columns),
        (tags::BITS_ALLOCATED, bits),
        (tags::BITS_STORED, bits),
        (tags::HIGH_BIT, bits - 1),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set.set_integers(tags::NUMBER_OF_FRAMES, &[frames]).unwrap();
    set
}

pub(super) const GRAY: (&str, u16) = ("MONOCHROME2", 1);

/// `set` with these fragments, and this Basic Offset Table.
pub(super) fn with_fragments(
    mut set: Dataset<'static>,
    table: Vec<u32>,
    fragments: Vec<Vec<u8>>,
) -> Dataset<'static> {
    let pixels = EncapsulatedPixelData::new(table, fragments);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    set
}

/// A decoded frame, and what was found in decoding it.
type Outcome = Result<(Vec<u8>, PixelDescription, Vec<Contradiction>), CodecError>;

/// The one frame of `set` in one fragment, decoded within `limits`.
fn decode_within(
    set: &Dataset<'static>,
    fragment: &[u8],
    codecs: &CodecRegistry,
    limits: DecodeLimits,
) -> Outcome {
    let set = with_fragments(set.clone(), vec![], vec![fragment.to_vec()]);
    let frames = ImageFrames::of(&set, UNCOMPRESSED, codecs)
        .unwrap()
        .with_limits(limits);
    match frames.get(0) {
        Ok(frame) => Ok((
            frame.data().to_vec(),
            frame.description().clone(),
            frame.contradictions().to_vec(),
        )),
        Err(ImageFrameError::Codec { index: 0, source }) => Err(source),
        Err(error) => panic!("{error}"),
    }
}

fn decode(set: &Dataset<'static>, fragment: &[u8], codecs: &CodecRegistry) -> Outcome {
    decode_within(set, fragment, codecs, DecodeLimits::new())
}

/// A codec whose codestreams all have this header, and decode to this frame, or else to one of
/// zeros of the size the header states, and as the data set describes it otherwise.
#[derive(Debug, Clone, Default)]
struct Stub {
    header: CodestreamHeader,
    decoded: Option<Decoded>,
    decodes: Arc<AtomicUsize>,
}

impl Stub {
    fn with_header(header: CodestreamHeader) -> Self {
        Self {
            header,
            ..Self::default()
        }
    }

    fn with_frame(data: Vec<u8>, description: PixelDescription) -> Self {
        Self {
            decoded: Some(Decoded::new(data, description)),
            ..Self::default()
        }
    }

    /// The registry with this codec for Encapsulated Uncompressed.
    fn registry(&self) -> CodecRegistry {
        CodecRegistry::new().with_decoder(UNCOMPRESSED, self.clone())
    }

    fn decodes(&self) -> usize {
        self.decodes.load(Ordering::Relaxed)
    }
}

impl Decoder for Stub {
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        Ok(self.header.clone())
    }

    fn decode(&self, _: &[u8], request: &DecodeRequest<'_>) -> Result<Decoded, CodecError> {
        self.decodes.fetch_add(1, Ordering::Relaxed);
        if let Some(decoded) = &self.decoded {
            return Ok(decoded.clone());
        }
        let declared = request.description().clone();
        let size = |stated: Option<u32>, declared: u16| {
            stated.map_or(declared, |stated| stated.try_into().unwrap())
        };
        let rows = size(self.header.rows, declared.rows());
        let columns = size(self.header.columns, declared.columns());
        let description = declared.with_size(rows, columns)?;
        let len = usize::try_from(description.frame_len()?).unwrap();
        Ok(Decoded::new(vec![0; len], description))
    }
}

/// A source that must not be touched.
pub(super) struct Untouched;

impl Read for Untouched {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("read")
    }
}

impl Seek for Untouched {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        panic!("sought")
    }
}

/// `items` after each other, each behind 8 bytes for its header as in a file, and where each is.
fn laid_out(items: &[Vec<u8>]) -> (Vec<u8>, Vec<ByteRange>) {
    let mut source = Vec::new();
    let ranges = items
        .iter()
        .map(|item| {
            source.extend([0xEE; 8]);
            let range = ByteRange {
                offset: source.len().try_into().unwrap(),
                length: item.len().try_into().unwrap(),
            };
            source.extend(item);
            range
        })
        .collect();
    (source, ranges)
}

/// `set` with Pixel Data of these items left unread, the first the Basic Offset Table, and its
/// source.
pub(super) fn deferred(
    mut set: Dataset<'static>,
    items: &[Vec<u8>],
) -> (Dataset<'static>, Cursor<Vec<u8>>) {
    let (source, mut ranges) = laid_out(items);
    let table = ranges.remove(0);
    let pixels = Value::DeferredEncapsulated(DeferredPixelData::new(table, ranges));
    set.insert(DataElement::new(tags::PIXEL_DATA, Vr::Ob, pixels));
    (set, Cursor::new(source))
}

proptest! {
    #![proptest_config(proptest_config(1024, 8))]

    /// Native frames encoded as Encapsulated Uncompressed and decoded are the same again, and the
    /// same from memory and from a source, each frame in one fragment or in several.
    // Covers: REQ-CODEC-0004, REQ-CODEC-0010
    #[test]
    fn uncompressed_frames_round_trip_loaded_or_deferred(
        (term, samples) in select(vec![
            GRAY,
            ("PALETTE COLOR", 1),
            ("RGB", 3),
            ("YBR_FULL_422", 3),
            ("CMYK", 4),
            ("SPECTRUM", 5),
        ]),
        (rows, columns) in (1_u16..7, 1_u16..7),
        bits in select(vec![1_u16, 8, 16, 32]),
        frames in 1_i32..5,
        noise in vec(any::<u8>(), 64),
        pieces in 1_usize..4,
        with_table in any::<bool>(),
    ) {
        let columns = if term == "YBR_FULL_422" { columns * 2 } else { columns };
        let set = image((term, samples), (rows, columns), bits, frames);
        let description = PixelDescription::of(&set).unwrap();
        let count = usize::try_from(frames).unwrap();
        let value: Vec<u8> = (0..usize::try_from(description.frame_len().unwrap()).unwrap() * count)
            .map(|at| noise[at % 64] ^ u8::try_from(at / 64 % 251).unwrap())
            .collect();
        let mut native = set.clone();
        native.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, value));
        let native: Vec<Vec<u8>> = NativeFrames::of(&native)
            .unwrap()
            .iter()
            .map(|frame| frame.unwrap().into_owned())
            .collect();

        let codecs = CodecRegistry::default();
        let mut table: Vec<u32> = Vec::new();
        let mut fragments: Vec<Vec<u8>> = Vec::new();
        for frame in &native {
            let encoded = codecs.encode(UNCOMPRESSED, frame, &description).unwrap();
            prop_assert_eq!(encoded.description(), &description);
            prop_assert_eq!(encoded.compression(), &Compression::Lossless);
            prop_assert_eq!(encoded.codestream_len(), u64::try_from(frame.len()).unwrap());
            prop_assert!((encoded.ratio() - 1.0).abs() < f64::EPSILON);
            let [fragment] = encoded.fragments() else { panic!("one fragment") };
            prop_assert_eq!(&fragment[..frame.len()], &frame[..]);
            prop_assert_eq!(&fragment[frame.len()..], &[0][..frame.len() % 2]);

            table.push(fragments.iter().map(|f| u32::try_from(f.len()).unwrap() + 8).sum());
            let piece = fragment.len().div_ceil(pieces).next_multiple_of(2);
            fragments.extend(fragment.chunks(piece).map(Vec::from));
        }
        if !with_table && fragments.len() == count {
            table.clear();
        }
        let mut items = vec![table.iter().flat_map(|entry| entry.to_le_bytes()).collect()];
        items.extend(fragments.clone());

        let loaded = with_fragments(set.clone(), table, fragments);
        let (unread, mut source) = deferred(set, &items);
        let loaded = ImageFrames::open(&loaded, UNCOMPRESSED, &codecs, &mut Untouched).unwrap();
        let unread = ImageFrames::open(&unread, UNCOMPRESSED, &codecs, &mut source).unwrap();
        prop_assert_eq!((loaded.len(), unread.len()), (count, count));
        prop_assert_eq!(loaded.iter().count(), count);
        for (index, frame) in native.iter().enumerate() {
            let decoded = loaded.get(index).unwrap();
            prop_assert_eq!(decoded.data(), &frame[..]);
            prop_assert_eq!(decoded.description(), &description);
            prop_assert_eq!(decoded.contradictions(), &[]);
            prop_assert_eq!(&loaded.load(index, &mut Untouched).unwrap(), &decoded);
            prop_assert_eq!(&unread.load(index, &mut source).unwrap(), &decoded);
            prop_assert!(matches!(unread.get(index), Err(ImageFrameError::Deferred)));
        }
        for frames in [&loaded, &unread] {
            for error in [frames.get(count), frames.load(usize::MAX, &mut Untouched)] {
                let Err(ImageFrameError::NoSuchFrame { number_of_frames, .. }) = error else {
                    panic!("{error:?}")
                };
                prop_assert_eq!(number_of_frames, count);
            }
        }
    }

    /// Whatever a codestream is and its header states: a frame that holds together, or an error.
    // Covers: REQ-CODEC-0004, REQ-CODEC-0010
    #[test]
    fn any_codestream_is_a_frame_or_an_error(
        shape in select(vec![GRAY, ("RGB", 3), ("YBR_FULL_422", 3), ("YBR_PARTIAL_420", 3)]),
        size in (1_u16..5, 1_u16..5),
        bits in select(vec![1_u16, 8, 40]),
        codestream in vec(any::<u8>(), 0..70),
        (rows, columns) in any::<(Option<u32>, Option<u32>)>(),
        (samples, precision) in any::<(Option<u16>, Option<u16>)>(),
    ) {
        let set = image(shape, size, bits, 1);
        if let Ok((data, description, _)) = decode(&set, &codestream, &CodecRegistry::new()) {
            prop_assert_eq!(u64::try_from(data.len()), Ok(description.frame_len().unwrap()));
        }
        let size_of_set = size;
        let mut header = CodestreamHeader::new();
        header.rows = rows;
        header.columns = columns;
        header.samples_per_pixel = samples;
        header.bits_per_sample = precision;
        let stub = Stub::with_header(header);
        if shape.0 != "YBR_PARTIAL_420" && !(shape.0 == "YBR_FULL_422" && size.1 % 2 == 1) {
            let decoded = decode(&set, &codestream, &stub.registry());
            if let Ok((_, description, _)) = decoded {
                prop_assert_eq!(stub.decodes(), 1);
                let size = (description.rows().into(), description.columns().into());
                prop_assert_eq!(size, (
                    rows.unwrap_or(size_of_set.0.into()),
                    columns.unwrap_or(size_of_set.1.into()),
                ));
            }
        }
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn a_registered_codec_replaces_the_one_of_the_library() {
    let set = image(GRAY, (1, 2), 8, 1);
    let description = PixelDescription::of(&set).unwrap();
    let library = CodecRegistry::new();
    let own = library
        .clone()
        .with_decoder(UNCOMPRESSED, Stub::with_frame(vec![7, 7], description));
    assert_eq!(decode(&set, &[1, 2], &own).unwrap().0, [7, 7]);
    let of_library = decode(&set, &[1, 2], &library).unwrap();
    assert_eq!(of_library.0, [1, 2], "the clone alone has changed");
}

/// Of a UID as an element holds it, and of one no registry knows.
// Covers: REQ-CODEC-0004
#[test]
fn the_padding_of_a_uid_does_not_count() {
    let set = with_fragments(image(GRAY, (1, 2), 8, 1), vec![], vec![vec![1, 2]]);
    let description = PixelDescription::of(&set).unwrap();
    for registered in [
        PRIVATE.to_owned(),
        format!("{PRIVATE}\0"),
        format!("{PRIVATE} "),
    ] {
        let codecs = CodecRegistry::new()
            .with_decoder(&registered, EncapsulatedUncompressed::new())
            .with_encoder(&registered, EncapsulatedUncompressed::new());
        for asked in [
            PRIVATE.to_owned(),
            format!("{PRIVATE}\0"),
            format!("{PRIVATE} "),
        ] {
            let frames = ImageFrames::of(&set, &asked, &codecs).unwrap();
            assert_eq!(frames.get(0).unwrap().data(), [1, 2]);
            assert!(codecs.encode(&asked, &[1, 2], &description).is_ok());
        }
    }
}

/// The transfer syntax as the enum or as its UID in text selects the same codec, everywhere the
/// registry and `ImageFrames` take one.
// Covers: REQ-CODEC-0004
#[test]
fn a_transfer_syntax_is_taken_as_an_enum_or_as_a_uid() {
    let syntax = TransferSyntax::Encapsulated { uid: UNCOMPRESSED };
    assert_eq!(syntax.as_ref(), syntax.uid());
    assert_eq!(syntax.as_ref(), UNCOMPRESSED);

    let set = with_fragments(image(GRAY, (1, 2), 8, 1), vec![], vec![vec![1, 2]]);
    let description = PixelDescription::of(&set).unwrap();
    let codecs = CodecRegistry::new();
    let source = &mut Cursor::new(Vec::new());
    let by_enum = ImageFrames::of(&set, syntax, &codecs).unwrap();
    let by_uid = ImageFrames::of(&set, UNCOMPRESSED, &codecs).unwrap();
    let owned = UNCOMPRESSED.to_owned();
    let by_string = ImageFrames::of(&set, &owned, &codecs).unwrap();
    let opened = ImageFrames::open(&set, syntax, &codecs, source).unwrap();
    for frames in [&by_enum, &by_uid, &by_string, &opened] {
        assert_eq!(frames.len(), 1);
        assert_eq!(frames.get(0).unwrap().data(), [1, 2]);
    }
    assert_eq!(
        ImageFrames::of_item(&set, syntax, &codecs).unwrap().len(),
        ImageFrames::of_item(&set, UNCOMPRESSED, &codecs)
            .unwrap()
            .len(),
    );
    assert!(ImageFrames::open_item(&set, syntax, &codecs, source).is_ok());

    assert_eq!(codecs.is_lossy(syntax), codecs.is_lossy(UNCOMPRESSED));
    let jpeg = TransferSyntax::Encapsulated {
        uid: uids::JPEG_BASELINE8_BIT,
    };
    assert_eq!(codecs.is_lossy(jpeg), Some(true));
    let encoded = codecs.encode(syntax, &[1, 2], &description).unwrap();
    assert_eq!(
        encoded,
        codecs.encode(UNCOMPRESSED, &[1, 2], &description).unwrap()
    );

    // Registering by the enum replaces what the UID does, and the other way round.
    let own = Stub::with_frame(vec![7, 7], description.clone());
    let replaced = codecs.clone().with_decoder(syntax, own.clone());
    assert_eq!(
        ImageFrames::of(&set, UNCOMPRESSED, &replaced)
            .unwrap()
            .get(0)
            .unwrap()
            .data(),
        [7, 7]
    );
    let replaced = codecs.with_decoder(UNCOMPRESSED, own);
    assert_eq!(
        ImageFrames::of(&set, syntax, &replaced)
            .unwrap()
            .get(0)
            .unwrap()
            .data(),
        [7, 7]
    );
}

/// A transfer syntax no enum names is a UID in text, and keeps working for a decoder of one's own.
// Covers: REQ-CODEC-0004
#[test]
fn an_unknown_uid_in_text_still_has_a_decoder_of_its_own() {
    assert_eq!(TransferSyntax::from_uid(PRIVATE), None);
    let set = with_fragments(image(GRAY, (1, 2), 8, 1), vec![], vec![vec![1, 2]]);
    let description = PixelDescription::of(&set).unwrap();
    let codecs = CodecRegistry::new()
        .with_decoder(PRIVATE, Stub::with_frame(vec![9, 9], description))
        .with_codestream_start(PRIVATE, |start: &[u8]| start.starts_with(b"X"));
    let frames = ImageFrames::of(&set, PRIVATE, &codecs).unwrap();
    assert_eq!(frames.get(0).unwrap().data(), [9, 9]);
}

// Covers: REQ-CODEC-0004
#[test]
fn a_transfer_syntax_without_a_codec_is_an_error_of_the_frame() {
    let codecs = CodecRegistry::new();
    let set = image(GRAY, (1, 2), 8, 1);
    let loaded = with_fragments(set.clone(), vec![], vec![vec![1, 2]]);
    let (unread, _) = deferred(set, &[vec![], vec![1, 2]]);
    let padded = format!("{}\0", uids::JPEG2000MC);
    for set in [&loaded, &unread] {
        let frames = ImageFrames::of(set, &padded, &codecs).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(
            frames.load(0, &mut Untouched).unwrap_err().to_string(),
            "frame 0, counted from 0, cannot be given: there is no decoder for the transfer \
             syntax 1.2.840.10008.1.2.4.93"
        );
    }
    let description = PixelDescription::of(&loaded).unwrap();
    let error = codecs.encode(&padded, &[1, 2], &description).unwrap_err();
    assert!(
        matches!(&error, CodecError::NoEncoder { uid, feature: None }
        if uid == uids::JPEG2000MC)
    );
}

/// JPEG XL is the one codec behind a feature, and only its decoder is: no feature has an encoder.
// Covers: REQ-CODEC-0004, REQ-CODEC-0009
#[test]
fn a_codec_whose_feature_is_off_is_an_error_that_names_it() {
    let codecs = CodecRegistry::new();
    let set = with_fragments(image(GRAY, (1, 2), 8, 1), vec![], vec![vec![1, 2]]);
    let description = PixelDescription::of(&set).unwrap();
    for uid in [
        uids::JPEGXL_LOSSLESS,
        uids::JPEGXLJPEG_RECOMPRESSION,
        uids::JPEGXL,
    ] {
        for uid in [uid.to_owned(), format!("{uid}\0")] {
            let frames = ImageFrames::of(&set, &uid, &codecs).unwrap();
            let ImageFrameError::Codec { source, .. } = frames.get(0).unwrap_err() else {
                panic!("{uid}");
            };
            if cfg!(feature = "jpeg-xl") {
                assert!(matches!(source, CodecError::Malformed(_)), "{source}");
            } else {
                let uid = uid.trim_end_matches('\0');
                assert_eq!(
                    source.to_string(),
                    format!(
                        "there is no decoder for the transfer syntax {uid}; the Cargo feature \
                         `jpeg-xl` of dcmkit has one"
                    )
                );
            }
            let error = codecs.encode(&uid, &[1, 2], &description).unwrap_err();
            assert!(matches!(error, CodecError::NoEncoder { feature: None, .. }));
        }
    }
}

/// The registry has a decoder of JPEG 2000 Part 1 in every build, and none for the other codestreams that
/// start so, which no feature brings either.
// Covers: REQ-CODEC-0004
#[test]
fn every_build_decodes_the_same_kinds_of_jpeg_2000() {
    let codecs = CodecRegistry::new();
    let set = with_fragments(image(GRAY, (1, 2), 8, 1), vec![], vec![vec![1, 2]]);
    for (uid, is_there) in [
        (uids::JPEG2000_LOSSLESS, true),
        (uids::JPEG2000, true),
        (uids::JPEG2000MC_LOSSLESS, false),
        (uids::JPEG2000MC, false),
        (uids::HTJ2K_LOSSLESS, false),
        (uids::HTJ2K, false),
    ] {
        let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
        let ImageFrameError::Codec { source, .. } = frames.get(0).unwrap_err() else {
            panic!("{uid}");
        };
        match source {
            CodecError::NoDecoder { feature: None, .. } if !is_there => {}
            CodecError::Malformed(_) if is_there => {}
            other => panic!("{uid}: {other}"),
        }
    }
}

/// By the header where it states something, by the data set otherwise.
// Covers: REQ-CODEC-0004
#[test]
fn a_frame_over_the_limit_is_refused_before_it_is_decoded() {
    let set = image(GRAY, (4, 5), 16, 1);
    let limits = |bytes| DecodeLimits::new().with_max_frame_len(bytes);
    let header = CodestreamHeader::new;
    let ycc = PhotometricInterpretation::YbrFull422;
    for (header, needed) in [
        (header(), 40),
        (header().with_rows(40), 400),
        (header().with_columns(50), 400),
        (header().with_samples_per_pixel(3), 120),
        (header().with_bits_per_sample(8), 40),
        // Of an odd number of columns, as if no pixels shared samples.
        (
            header()
                .with_samples_per_pixel(3)
                .with_photometric_interpretation(ycc.clone()),
            120,
        ),
        (header().with_bits_per_sample(17), 60),
        (header().with_bits_per_sample(u16::MAX), 163_840),
        (
            header()
                .with_columns(6)
                .with_samples_per_pixel(3)
                .with_photometric_interpretation(ycc),
            96,
        ),
        (
            header()
                .with_rows(65_535)
                .with_columns(65_535)
                .with_samples_per_pixel(u16::MAX)
                .with_bits_per_sample(u16::MAX),
            65_535_u64.pow(3) * 8192,
        ),
    ] {
        let stub = Stub::with_header(header.clone());
        let below = limits(usize::try_from(needed - 1).unwrap_or(usize::MAX));
        let error = decode_within(&set, &[1, 2], &stub.registry(), below).unwrap_err();
        let CodecError::FrameTooLarge {
            needed: named,
            limit,
        } = error
        else {
            panic!("{error}")
        };
        assert_eq!((named, limit), (needed, needed - 1), "{header:?}");
        assert_eq!(stub.decodes(), 0, "{header:?}");
        if let Ok(needed) = u32::try_from(needed) {
            let exact = limits(usize::try_from(needed).unwrap());
            decode_within(&set, &[1, 2], &stub.registry(), exact).unwrap();
            assert_eq!(stub.decodes(), 1, "{header:?}");
        }
    }

    // By default: 16384 by 16384 is 256 MiB.
    let set = image(GRAY, (16_384, 16_385), 8, 1);
    let stub = Stub::default();
    let error = decode(&set, &[1, 2], &stub.registry()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the frame takes 268451840 bytes, over the limit of 268435456"
    );
    assert_eq!(stub.decodes(), 0);
}

/// A frame of 100 bytes in fragments that claim gigabytes: nothing is read.
// Covers: REQ-CODEC-0004
#[test]
fn an_absurd_compressed_frame_is_refused_before_it_is_read() {
    let mut set = image(GRAY, (10, 10), 8, 1);
    let fragment = ByteRange {
        offset: 0,
        length: u32::MAX - 1,
    };
    let pixels = DeferredPixelData::new(ByteRange::default(), vec![fragment; 3]);
    let pixels = Value::DeferredEncapsulated(pixels);
    set.insert(DataElement::new(tags::PIXEL_DATA, Vr::Ob, pixels));
    let codecs = CodecRegistry::new();
    let limits = DecodeLimits::new().with_max_frame_len(100);
    let frames = ImageFrames::of(&set, UNCOMPRESSED, &codecs)
        .unwrap()
        .with_limits(limits);
    let error = frames.load(0, &mut Untouched).unwrap_err();
    let ImageFrameError::Codec { index: 0, source } = error else {
        panic!("{error}")
    };
    let CodecError::FrameTooLarge { needed, limit } = source else {
        panic!("{source}")
    };
    assert_eq!(needed, 3 * 0xFFFF_FFFE);
    assert_eq!(limit, 200 + 1024 * 1024);
}

/// The same for fragments in memory, which would be put together.
// Covers: REQ-CODEC-0004
#[test]
fn an_absurd_compressed_frame_in_memory_is_refused() {
    let codecs = CodecRegistry::new();
    let bound = 200 + 1024 * 1024;
    let decode = |more: usize| {
        let fragments = vec![vec![0; 1024 * 1024], vec![0; 200 + more]];
        let set = with_fragments(image(GRAY, (10, 10), 8, 1), vec![], fragments);
        let limits = DecodeLimits::new().with_max_frame_len(100);
        let frames = ImageFrames::of(&set, UNCOMPRESSED, &codecs).unwrap();
        frames
            .with_limits(limits)
            .get(0)
            .map(|frame| frame.data().len())
    };
    assert_eq!(decode(0).unwrap(), 100, "as many as there may be");
    let error = decode(2).unwrap_err();
    let ImageFrameError::Codec { index: 0, source } = error else {
        panic!("{error}")
    };
    let CodecError::FrameTooLarge { needed, limit } = source else {
        panic!("{source}")
    };
    assert_eq!((needed, limit), (bound + 2, bound));
}

// Covers: REQ-CODEC-0004
#[test]
fn what_the_header_says_otherwise_is_reported_and_decoded() {
    let set = image(GRAY, (4, 5), 16, 1);
    let header = CodestreamHeader::new;
    let rgb = PhotometricInterpretation::Rgb;
    let agreeing = header()
        .with_rows(4)
        .with_columns(5)
        .with_samples_per_pixel(1)
        .with_bits_per_sample(16)
        .with_signed(false)
        .with_photometric_interpretation(PhotometricInterpretation::Monochrome2);
    let all = header()
        .with_rows(3)
        .with_columns(6)
        .with_samples_per_pixel(3)
        .with_bits_per_sample(12)
        .with_signed(true)
        .with_photometric_interpretation(rgb);
    let texts = [
        "the codestream has 3 rows, and Rows (0028,0010) is 4",
        "the codestream has 6 columns, and Columns (0028,0011) is 5",
        "the codestream has 3 samples per pixel, and Samples per Pixel (0028,0002) is 1",
        "the codestream has samples of 12 bits, and Bits Stored (0028,0101) is 16",
        "the codestream has signed samples, and the data set declares unsigned ones",
        "the codestream is RGB, and Photometric Interpretation (0028,0004) is MONOCHROME2",
    ];
    // Each alone, all, and none.
    let one = |at: usize| {
        let mut one = header();
        match at {
            0 => one.rows = all.rows,
            1 => one.columns = all.columns,
            2 => one.samples_per_pixel = all.samples_per_pixel,
            3 => one.bits_per_sample = all.bits_per_sample,
            4 => one.signed = all.signed,
            _ => one.photometric_interpretation = all.photometric_interpretation.clone(),
        }
        one
    };
    let mut cases: Vec<_> = (0..6).map(|at| (one(at), &texts[at..=at])).collect();
    cases.extend([(all.clone(), &texts[..]), (agreeing, &[]), (header(), &[])]);
    for (header, expected) in cases {
        let stub = Stub::with_header(header.clone());
        let (_, _, found) = decode(&set, &[1, 2], &stub.registry()).unwrap();
        let found: Vec<_> = found.iter().map(ToString::to_string).collect();
        assert_eq!(found, expected, "{header:?}");
    }

    // Integers, where the data set has floating-point samples.
    let mut floats = image(GRAY, (1, 1), 32, 1);
    let pixels = EncapsulatedPixelData::new(vec![], vec![vec![0; 4]]);
    let pixels = DataElement::new(tags::FLOAT_PIXEL_DATA, Vr::Of, Value::Encapsulated(pixels));
    floats.insert(pixels);
    let codecs = Stub::with_header(header().with_signed(false)).registry();
    let frames = ImageFrames::of(&floats, UNCOMPRESSED, &codecs).unwrap();
    let declared = SampleType::Float;
    assert_eq!(
        frames.get(0).unwrap().contradictions(),
        [Contradiction::Signed {
            declared,
            codestream: false
        }]
    );
}

/// The frame is what the codestream says, not the data set, and the codec's own findings follow.
// Covers: REQ-CODEC-0004
#[test]
fn a_frame_has_the_description_the_codec_gives() {
    let set = image(("RGB", 3), (4, 5), 8, 2);
    let decoded = PixelDescription::of(&set)
        .unwrap()
        .with_size(1, 2)
        .unwrap()
        .with_samples(
            3,
            PhotometricInterpretation::YbrFull,
            Some(PlanarConfiguration::ColorByPlane),
        )
        .unwrap();
    let own = Contradiction::Other("no color transformation".to_owned());
    let stub = Stub {
        header: CodestreamHeader::new().with_rows(1),
        decoded: Some(Decoded::new(vec![1; 6], decoded.clone()).with_contradiction(own.clone())),
        ..Stub::default()
    };
    let set = with_fragments(set, vec![], vec![vec![0; 2]; 2]);
    let codecs = stub.registry();
    let frames = ImageFrames::of(&set, UNCOMPRESSED, &codecs).unwrap();
    assert_eq!(frames.description().rows(), 4, "that of the data set");
    let frame = frames.get(1).unwrap();
    assert_eq!(frame.data(), [1; 6]);
    assert_eq!(frame.description(), &decoded);
    let rows = Contradiction::Rows {
        declared: 4,
        codestream: 1,
    };
    assert_eq!(frame.contradictions(), [rows, own], "not the planes");
}

/// A decoder says that its frame was compressed with a loss, and the frame the reader gives has it.
// Covers: REQ-CODEC-0004
#[test]
fn a_frame_has_the_loss_its_decoder_reports() {
    let set = image(GRAY, (1, 2), 8, 2);
    let description = PixelDescription::of(&set).unwrap();
    let plain = Decoded::new(vec![1; 2], description.clone());
    assert_eq!(plain.loss(), None);
    let lossy = plain.clone().with_loss("MY_METHOD");
    assert_eq!(lossy.loss(), Some("MY_METHOD"));
    assert_ne!(lossy, plain);

    let set = with_fragments(set, vec![], vec![vec![0; 2]; 2]);
    for (decoded, expected) in [(lossy, Some("MY_METHOD")), (plain, None)] {
        let stub = Stub {
            decoded: Some(decoded),
            ..Stub::default()
        };
        let codecs = stub.registry();
        let frames = ImageFrames::of(&set, UNCOMPRESSED, &codecs).unwrap();
        assert_eq!(frames.get(1).unwrap().loss(), expected);
    }
}

/// A decoder that contradicts itself on the size; one that states none may return any.
// Covers: REQ-CODEC-0004
#[test]
fn a_frame_has_the_size_its_header_stated() {
    let set = image(GRAY, (4, 5), 8, 1);
    let returned = PixelDescription::of(&set).unwrap().with_size(2, 3).unwrap();
    let header = CodestreamHeader::new;
    for (header, stated) in [
        (header().with_rows(7), Some("7 rows")),
        (header().with_columns(5), Some("5 columns")),
        (
            header().with_rows(2).with_columns(5),
            Some("2 rows by 5 columns"),
        ),
        (
            header().with_rows(7).with_columns(3),
            Some("7 rows by 3 columns"),
        ),
        (header().with_rows(2).with_columns(3), None),
        (header(), None),
        (header().with_samples_per_pixel(3).with_signed(true), None),
    ] {
        let stub = Stub {
            header: header.clone(),
            ..Stub::with_frame(vec![0; 6], returned.clone())
        };
        let decoded = decode(&set, &[1, 2], &stub.registry());
        let Some(stated) = stated else {
            assert_eq!(decoded.unwrap().1, returned);
            continue;
        };
        let error = decoded.unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "the decoder states {stated} for the codestream, and returned a frame of 2 rows by \
                 3 columns"
            )
        );
        assert!(matches!(
            error,
            CodecError::SizeMismatch { stated_rows, stated_columns, rows: 2, columns: 3 }
                if (stated_rows, stated_columns) == (header.rows, header.columns)
        ));
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn a_header_no_description_can_state_is_an_error() {
    let set = image(GRAY, (4, 5), 8, 1);
    let header = CodestreamHeader::new;
    for (header, size) in [
        (header().with_rows(65_536), (65_536, 5)),
        (header().with_columns(u32::MAX), (4, u32::MAX)),
    ] {
        let stub = Stub::with_header(header);
        let error = decode(&set, &[1, 2], &stub.registry()).unwrap_err();
        let CodecError::ImageSize { rows, columns } = error else {
            panic!("{error}")
        };
        assert_eq!((rows, columns), size);
        assert_eq!(stub.decodes(), 0);
    }
    for (header, attribute) in [
        (header().with_rows(0), tags::ROWS),
        (header().with_columns(0), tags::COLUMNS),
        (header().with_samples_per_pixel(0), tags::SAMPLES_PER_PIXEL),
        (header().with_bits_per_sample(0), tags::BITS_STORED),
    ] {
        let stub = Stub::with_header(header);
        let error = decode(&set, &[1, 2], &stub.registry()).unwrap_err();
        assert!(matches!(
            error,
            CodecError::Description(PixelDescriptionError::Value { tag, .. }) if tag == attribute
        ));
        assert_eq!(stub.decodes(), 0);
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn what_a_faulty_decoder_returns_is_no_frame() {
    let set = image(GRAY, (4, 5), 8, 1);
    let description = PixelDescription::of(&set).unwrap();
    for len in [0, 19, 21] {
        let stub = Stub::with_frame(vec![0; len], description.clone());
        let error = decode(&set, &[1, 2], &stub.registry()).unwrap_err();
        let CodecError::WrongLength { expected, actual } = error else {
            panic!("{error}")
        };
        assert_eq!((expected, actual), (20, u64::try_from(len).unwrap()));
    }

    // As its description says, but over the limit, which its header did not tell.
    let larger = description.clone().with_size(5, 5).unwrap();
    let stub = Stub::with_frame(vec![0; 25], larger);
    let limits = DecodeLimits::new().with_max_frame_len(20);
    let error = decode_within(&set, &[1, 2], &stub.registry(), limits).unwrap_err();
    assert!(matches!(
        error,
        CodecError::FrameTooLarge {
            needed: 25,
            limit: 20
        }
    ));

    // Bits no pixel is in.
    let bits = description
        .with_cell(1, 1, 0, SampleType::Unsigned)
        .unwrap();
    let stub = Stub::with_frame(vec![0xFF; 3], bits);
    let (data, ..) = decode(&set, &[1, 2], &stub.registry()).unwrap();
    assert_eq!(data, [0xFF, 0xFF, 0x0F]);
}

/// The interpretations only compressed pixel data can have (PS3.5 §8.2), whichever codec says so.
// Covers: REQ-CODEC-0004, REQ-CODEC-0010
#[test]
fn no_frame_has_an_interpretation_native_pixel_data_cannot_have() {
    let codecs = CodecRegistry::new();
    let not_native = |error: &CodecError, term: &str| {
        matches!(error, CodecError::Description(PixelDescriptionError::NotNative {
            photometric_interpretation
        }) if photometric_interpretation.as_str() == term)
    };
    for term in ["YBR_RCT", "YBR_ICT", "YBR_PARTIAL_420"] {
        let set = image((term, 3), (2, 2), 8, 1);
        let description = PixelDescription::of(&set).unwrap();
        let error = decode(&set, &[0; 12], &codecs).unwrap_err();
        assert!(not_native(&error, term), "{error}");
        let stub = Stub::with_frame(vec![0; 12], description.clone());
        let error = decode(&set, &[0; 12], &stub.registry()).unwrap_err();
        assert!(not_native(&error, term), "{error}");
        let error = codecs
            .encode(UNCOMPRESSED, &[0; 12], &description)
            .unwrap_err();
        assert!(not_native(&error, term), "{error}");
    }
    let set = image(("YBR_FULL_422", 3), (2, 3), 8, 1);
    let error = decode(&set, &[0; 12], &codecs).unwrap_err();
    assert_eq!(
        error.to_string(),
        "a frame of Photometric Interpretation (0028,0004) YBR_FULL_422 and Columns (0028,0011) 3 \
         has no size in native form"
    );
}

/// PS3.5 Annex A.4.11, read as native pixel data is (PS3.5 §8.1.1).
// Covers: REQ-CODEC-0010
#[test]
fn an_uncompressed_frame_of_another_length() {
    let codecs = CodecRegistry::new();
    let set = image(GRAY, (3, 3), 8, 1);
    let frame: Vec<u8> = (1..=9).collect();
    for (extra, surplus) in [(0, 0), (1, 0), (2, 1), (7, 6)] {
        let mut fragment = frame.clone();
        fragment.resize(9 + extra, 0xAB);
        let (data, _, found) = decode(&set, &fragment, &codecs).unwrap();
        assert_eq!(data, frame);
        let expected: Vec<_> = (surplus > 0)
            .then_some(Contradiction::Surplus { len: surplus })
            .into_iter()
            .collect();
        assert_eq!(found, expected, "{extra} more");
    }
    for len in [0, 8] {
        let error = decode(&set, &frame[..len], &codecs).unwrap_err();
        let CodecError::Malformed(detail) = &error else {
            panic!("{error}")
        };
        let actual = u64::try_from(len).unwrap();
        assert_eq!(
            detail.downcast_ref(),
            Some(&EncapsulatedUncompressedError::TooShort { needed: 9, actual })
        );
        assert_eq!(
            error.to_string(),
            format!("the codestream is damaged: the frame has {len} bytes, not 9")
        );
    }
    // Nine pixels of 1 bit, in two bytes.
    let set = image(GRAY, (3, 3), 1, 1);
    let (data, ..) = decode(&set, &[0xFF, 0xFF], &codecs).unwrap();
    assert_eq!(data, [0xFF, 0x01]);
}

/// Used by itself, the codec keeps to the limit and to its rules too.
// Covers: REQ-CODEC-0010
#[test]
fn the_uncompressed_codec_alone() {
    let codec = EncapsulatedUncompressed::new();
    let description = PixelDescription::of(&image(GRAY, (3, 3), 8, 1)).unwrap();
    let limits = DecodeLimits::new().with_max_frame_len(8);
    let request = DecodeRequest::new(&description, UNCOMPRESSED).with_limits(limits);
    assert_eq!(request.transfer_syntax_uid(), UNCOMPRESSED);
    assert!(matches!(
        codec.decode(&[0; 10], &request),
        Err(CodecError::FrameTooLarge {
            needed: 9,
            limit: 8
        })
    ));

    // The transfer syntaxes of PS3.5 Annex A.4 are not for floating-point pixel data.
    for (bits, sample_type) in [(32, SampleType::Float), (64, SampleType::Double)] {
        let floats = description
            .clone()
            .with_cell(bits, 0, 0, sample_type)
            .unwrap();
        let frame = vec![0; usize::from(bits) / 8 * 9];
        let error = CodecRegistry::new()
            .encode(UNCOMPRESSED, &frame, &floats)
            .unwrap_err();
        let CodecError::Unsupported(detail) = error else {
            panic!("{error}")
        };
        assert_eq!(
            detail.downcast_ref(),
            Some(&EncapsulatedUncompressedError::FloatingPoint)
        );
    }
}

/// An encoder that returns this codestream, and keeps the last frame it was given.
#[derive(Debug)]
struct Returns(Vec<u8>, Arc<std::sync::Mutex<Vec<u8>>>);

impl Encoder for Returns {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        *self.1.lock().unwrap() = frame.to_vec();
        let method = "ISO_10918_1".into();
        let lossy = Compression::Lossy { method };
        Ok(Encoded::new(self.0.clone(), description.clone(), lossy))
    }

    fn is_lossy(&self) -> bool {
        true
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn a_frame_is_encoded_to_one_fragment_of_even_length() {
    let description = PixelDescription::of(&image(GRAY, (3, 4), 1, 1)).unwrap();
    let given = Arc::default();
    let encode = |codestream: &[u8], frame: &[u8]| {
        let encoder = Returns(codestream.to_vec(), Arc::clone(&given));
        CodecRegistry::new()
            .with_encoder(UNCOMPRESSED, encoder)
            .encode(UNCOMPRESSED, frame, &description)
    };
    let odd = encode(&[9], &[0xFF, 0xFF]).unwrap();
    assert_eq!(odd.fragments(), [[9, 0]]);
    assert_eq!(odd.codestream_len(), 1);
    assert!((odd.ratio() - 2.0).abs() < f64::EPSILON, "without padding");
    assert_eq!(
        *odd.compression(),
        Compression::Lossy {
            method: "ISO_10918_1".into()
        }
    );
    assert_eq!(*given.lock().unwrap(), [0xFF, 0x0F], "unused bits are 0");

    let even = encode(&[8, 9, 10, 11], &[0, 0]).unwrap();
    assert!((even.ratio() - 0.5).abs() < f64::EPSILON);
    assert_eq!(even.into_fragments(), [[8, 9, 10, 11]]);

    assert!(matches!(
        encode(&[], &[0, 0]),
        Err(CodecError::FragmentLength { len: 0 })
    ));
    for len in [0, 1, 3] {
        let error = encode(&[8, 9], &vec![0; len]).unwrap_err();
        let CodecError::WrongLength { expected, actual } = error else {
            panic!("{error}")
        };
        assert_eq!((expected, actual), (2, u64::try_from(len).unwrap()));
    }
}

/// Native pixel data is given as `NativeFrames` gives it, whatever the transfer syntax, as in an
/// icon beside compressed pixel data (read with `of_item`), and without a limit.
// Covers: REQ-CODEC-0004
#[test]
fn native_frames_come_through_the_same_reader() {
    let codecs = CodecRegistry::new();
    let mut icon = image(GRAY, (3, 3), 8, 2);
    let value: Vec<u8> = (1..=18).collect();
    icon.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, value.clone()));
    let mut set = with_fragments(image(GRAY, (1, 2), 8, 1), vec![], vec![vec![1, 2]]);
    set.set_sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon.clone()])
        .unwrap();
    let item = set.item(tags::ICON_IMAGE_SEQUENCE, 0).unwrap();
    let frames = ImageFrames::of_item(item, uids::JPEG_BASELINE8_BIT, &codecs)
        .unwrap()
        .with_limits(DecodeLimits::new().with_max_frame_len(1));
    assert_eq!((frames.len(), frames.is_empty()), (2, false));
    for (index, expected) in value.chunks(9).enumerate() {
        let frame = frames.get(index).unwrap();
        assert_eq!(frame.data(), expected);
        assert_eq!(frame.description(), &PixelDescription::of(item).unwrap());
        assert!(frame.contradictions().is_empty());
        assert_eq!(frames.load(index, &mut Untouched).unwrap(), frame);
        assert!(matches!(frame.into_data(), Cow::Borrowed(_)));
    }

    let range = ByteRange {
        offset: 1,
        length: 18,
    };
    let unread = DeferredValue::new(range, ByteOrder::LittleEndian);
    let unread = DataElement::new(tags::PIXEL_DATA, Vr::Ob, Value::Deferred(unread));
    icon.insert(unread);
    let frames = ImageFrames::of_item(&icon, "", &codecs).unwrap();
    let mut source = Cursor::new([&[0xEE][..], &value].concat());
    assert_eq!(frames.load(1, &mut source).unwrap().data(), &value[9..]);
    assert!(matches!(frames.get(1), Err(ImageFrameError::Deferred)));
    assert!(matches!(
        frames.load(2, &mut source),
        Err(ImageFrameError::NoSuchFrame {
            index: 2,
            number_of_frames: 2
        })
    ));
    let mut short = Cursor::new([0; 12]);
    assert!(matches!(
        frames.load(1, &mut short),
        Err(ImageFrameError::Read(_))
    ));
}

// Covers: REQ-CODEC-0004
#[test]
fn a_data_set_without_frames_says_why() {
    let codecs = CodecRegistry::new();
    let native = uids::EXPLICIT_VR_LITTLE_ENDIAN;
    let why = |set: &Dataset<'_>, uid| ImageFrames::of(set, uid, &codecs).unwrap_err();
    let set = image(GRAY, (3, 3), 8, 2);
    assert!(matches!(
        why(&set, native),
        ImageFrameError::Native(NativeFrameError::NoPixelData)
    ));
    let mut short = set.clone();
    short.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![0; 10]));
    let frames = ImageFrames::of(&short, native, &codecs).unwrap();
    assert!(matches!(
        frames.get(1),
        Err(ImageFrameError::Native(NativeFrameError::Truncated {
            index: 1,
            ..
        }))
    ));

    let mut undescribed = short;
    undescribed.remove(tags::ROWS);
    let mut compressed = with_fragments(set.clone(), vec![], vec![vec![0; 10]; 2]);
    compressed.remove(tags::ROWS);
    for (set, uid) in [(&undescribed, native), (&compressed, UNCOMPRESSED)] {
        assert!(matches!(
            why(set, uid),
            ImageFrameError::Description(PixelDescriptionError::Missing { tag: tags::ROWS })
        ));
    }
    assert!(matches!(
        why(
            &with_fragments(set, vec![], vec![vec![0; 10]; 3]),
            UNCOMPRESSED
        ),
        ImageFrameError::Frames(FrameError::Unsettled { .. })
    ));
}

/// Neither table is read by `of`, which says so, and either by `open`.
// Covers: REQ-CODEC-0004
#[test]
fn an_offset_table_left_unread_is_read_by_open_alone() {
    let codecs = CodecRegistry::new();
    let set = image(GRAY, (1, 2), 8, 2);
    let table = [0_u32, 20].iter().flat_map(|at| at.to_le_bytes()).collect();
    let items = [table, vec![1, 0], vec![2, 0], vec![3, 4]];
    let (unread, mut source) = deferred(set.clone(), &items);
    let error = ImageFrames::of(&unread, UNCOMPRESSED, &codecs).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the Basic Offset Table was left unread; use `ImageFrames::open`, which reads it"
    );
    let frames = ImageFrames::open(&unread, UNCOMPRESSED, &codecs, &mut source).unwrap();
    assert_eq!(frames.load(0, &mut source).unwrap().data(), [1, 0]);
    assert_eq!(frames.load(1, &mut source).unwrap().data(), [3, 4]);
    let mut short = Cursor::new(vec![0; 10]);
    assert!(matches!(
        ImageFrames::open(&unread, UNCOMPRESSED, &codecs, &mut short),
        Err(ImageFrameError::Read(_))
    ));
    let mut short = Cursor::new(source.get_ref()[..source.get_ref().len() - 1].to_vec());
    assert!(matches!(
        frames.load(1, &mut short),
        Err(ImageFrameError::Read(_))
    ));

    // An empty table is no table to read.
    let (empty, mut source) = deferred(set.clone(), &[vec![], vec![1, 2], vec![3, 4]]);
    for frames in [
        ImageFrames::of(&empty, UNCOMPRESSED, &codecs).unwrap(),
        ImageFrames::open(&empty, UNCOMPRESSED, &codecs, &mut Untouched).unwrap(),
    ] {
        assert_eq!(frames.load(1, &mut source).unwrap().data(), [3, 4]);
    }

    // The Extended Offset Table, as a reader leaves it, beside pixel data in either form.
    let u64s = |values: [u64; 2]| values.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (tables, ranges) = laid_out(&[u64s([0, 10]), u64s([2, 2])]);
    let mut loaded = with_fragments(set, vec![], vec![vec![1, 2], vec![3, 4]]);
    let mut unread = empty;
    let tags = [
        tags::EXTENDED_OFFSET_TABLE,
        tags::EXTENDED_OFFSET_TABLE_LENGTHS,
    ];
    let mut source = source.into_inner();
    for (tag, range) in tags.into_iter().zip(ranges) {
        let range = ByteRange {
            offset: range.offset + u64::try_from(source.len()).unwrap(),
            ..range
        };
        let value = Value::Deferred(DeferredValue::new(range, ByteOrder::LittleEndian));
        for set in [&mut loaded, &mut unread] {
            set.insert(DataElement::new(tag, Vr::Ov, value.clone()));
        }
    }
    source.extend(tables);
    let mut source = Cursor::new(source);
    for set in [&loaded, &unread] {
        assert!(matches!(
            ImageFrames::of(set, UNCOMPRESSED, &codecs),
            Err(ImageFrameError::OffsetTableUnread {
                table: OffsetTable::Extended
            })
        ));
        let frames = ImageFrames::open(set, UNCOMPRESSED, &codecs, &mut source).unwrap();
        assert_eq!(frames.load(1, &mut source).unwrap().data(), [3, 4]);

        // It is held against the Number of Frames as one that was read is.
        let mut contradicting = set.clone();
        contradicting
            .set_integers(tags::NUMBER_OF_FRAMES, &[3])
            .unwrap();
        let error =
            ImageFrames::open(&contradicting, UNCOMPRESSED, &codecs, &mut source).unwrap_err();
        assert!(matches!(
            error,
            ImageFrameError::Frames(FrameError::OffsetTableCount {
                table: OffsetTable::Extended,
                entries: 2,
                number_of_frames: 3
            })
        ));
    }
}

/// What a reader makes of a file, with its pixel data read or not.
// Covers: REQ-CODEC-0004, REQ-CODEC-0010
#[test]
fn frames_of_a_file() {
    let codecs = CodecRegistry::new();
    let mut set = image(GRAY, (5, 7), 8, 3);
    set.set_uid(tags::SOP_CLASS_UID, "1.2.3").unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4").unwrap();
    let description = PixelDescription::of(&set).unwrap();
    let native: Vec<Vec<u8>> = (1..=3).map(|n| vec![n; 35]).collect();
    let mut fragments = Vec::new();
    let mut lengths = Vec::new();
    for frame in &native {
        let encoded = codecs.encode(UNCOMPRESSED, frame, &description).unwrap();
        lengths.push(encoded.codestream_len());
        fragments.extend(encoded.into_fragments());
    }
    let mut extended = with_fragments(set.clone(), vec![], fragments.clone());
    extended
        .set_u64s(tags::EXTENDED_OFFSET_TABLE, &[0, 44, 88])
        .unwrap();
    extended
        .set_u64s(tags::EXTENDED_OFFSET_TABLE_LENGTHS, &lengths)
        .unwrap();
    let basic = with_fragments(set, vec![0, 44, 88], fragments);

    let syntax = TransferSyntax::from_uid(UNCOMPRESSED).unwrap();
    for set in [basic, extended] {
        let file = DicomFile::new(FileMeta::default(), set);
        let written = write_file(&file, syntax, WriteOptions::new()).unwrap();
        for options in [
            ReadOptions::new(),
            ReadOptions::new().with_defer_values_above(16),
        ] {
            let mut source = Cursor::new(&written.bytes);
            let file = read_file_from(&mut source, options).unwrap();
            let uid = file.meta.transfer_syntax_uid().unwrap();
            let frames = ImageFrames::open(&file.dataset, uid, &codecs, &mut source).unwrap();
            assert_eq!(frames.len(), 3);
            for (index, expected) in native.iter().enumerate() {
                let frame = frames.load(index, &mut source).unwrap();
                assert_eq!(frame.data(), &expected[..]);
            }
        }
    }
}

/// Codecs are kept as trait objects and shared between threads, and so are the frames.
// Covers: REQ-CODEC-0004
#[test]
fn the_interface_can_be_shared_between_threads() {
    fn shared<T: Send + Sync + ?Sized>() {}
    shared::<dyn Decoder>();
    shared::<dyn Encoder>();
    shared::<CodecRegistry>();
    shared::<ImageFrames<'_>>();
    shared::<ImageFrameError>();
}

// Covers: REQ-CODEC-0004
#[test]
fn a_compressed_frame_is_borrowed_where_it_is_one_fragment() {
    let codecs = CodecRegistry::new();
    let fragments = [vec![1; 6], vec![2; 6], vec![3; 2]];
    let set = image(GRAY, (1, 2), 8, 2);
    let loaded = with_fragments(set.clone(), vec![0, 14], fragments.to_vec());
    let table = [0_u32, 14].map(u32::to_le_bytes).concat();
    let items: Vec<_> = [table].into_iter().chain(fragments.clone()).collect();
    let (unread, mut source) = deferred(set, &items);
    let frames = ImageFrames::of(&loaded, uids::JPEG_BASELINE8_BIT, &codecs).unwrap();
    assert!(matches!(frames.compressed(0).unwrap(), Cow::Borrowed(_)));
    assert!(matches!(frames.compressed(1).unwrap(), Cow::Owned(_)));
    let unread =
        ImageFrames::open(&unread, uids::JPEG_BASELINE8_BIT, &codecs, &mut source).unwrap();
    assert!(matches!(
        unread.compressed(0),
        Err(ImageFrameError::Deferred)
    ));
    for (index, expected) in [fragments[0].clone(), fragments[1..].concat()]
        .iter()
        .enumerate()
    {
        assert_eq!(*frames.compressed(index).unwrap(), expected[..]);
        assert_eq!(
            *frames.load_compressed(index, &mut Untouched).unwrap(),
            expected[..]
        );
        assert_eq!(
            *unread.load_compressed(index, &mut source).unwrap(),
            expected[..]
        );
    }
    for frames in [&frames, &unread] {
        for error in [
            frames.compressed(2).unwrap_err(),
            frames.load_compressed(2, &mut Untouched).unwrap_err(),
        ] {
            assert!(matches!(
                error,
                ImageFrameError::NoSuchFrame {
                    index: 2,
                    number_of_frames: 2
                }
            ));
        }
    }

    // Its frame outlives what it was asked of.
    let borrowed = ImageFrames::of(&loaded, uids::JPEG_BASELINE8_BIT, &codecs)
        .unwrap()
        .compressed(0);
    assert_eq!(*borrowed.unwrap(), fragments[0]);
}

// Covers: REQ-CODEC-0004
#[test]
fn native_pixel_data_has_no_compressed_frame() {
    let mut set = image(GRAY, (1, 2), 8, 1);
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![1, 2]));
    let syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN;
    let frames = ImageFrames::of(&set, syntax, &CodecRegistry::new()).unwrap();
    for index in [0, 1] {
        for error in [
            frames.compressed(index).unwrap_err(),
            frames.load_compressed(index, &mut Untouched).unwrap_err(),
        ] {
            assert!(matches!(error, ImageFrameError::NotCompressed));
        }
    }
}

/// The limit of decoding, before anything is read or joined.
// Covers: REQ-CODEC-0004
#[test]
fn a_compressed_frame_over_the_limit_is_refused() {
    let bound: u32 = 200 + 1024 * 1024;
    let limits = DecodeLimits::new().with_max_frame_len(100);
    let codecs = CodecRegistry::new();
    let too_large = |error| {
        let ImageFrameError::Codec { index: 0, source } = error else {
            panic!("{error}")
        };
        let CodecError::FrameTooLarge { needed, limit } = source else {
            panic!("{source}")
        };
        (needed, limit)
    };

    let mut unread = image(GRAY, (1, 2), 8, 1);
    let ranges = [bound, 1].map(|length| ByteRange { offset: 0, length });
    let pixels = DeferredPixelData::new(ByteRange::default(), ranges.to_vec());
    let pixels = Value::DeferredEncapsulated(pixels);
    unread.insert(DataElement::new(tags::PIXEL_DATA, Vr::Ob, pixels));
    let frames = ImageFrames::of(&unread, uids::JPEG_BASELINE8_BIT, &codecs)
        .unwrap()
        .with_limits(limits);
    let error = frames.load_compressed(0, &mut Untouched).unwrap_err();
    assert_eq!(too_large(error), (u64::from(bound) + 1, bound.into()));

    let bound = usize::try_from(bound).unwrap();
    for (more, refused) in [(0, false), (1, true)] {
        let fragments = vec![vec![0; bound - 2], vec![0; 2 + more]];
        let loaded = with_fragments(image(GRAY, (1, 2), 8, 1), vec![], fragments);
        let frames = ImageFrames::of(&loaded, uids::JPEG_BASELINE8_BIT, &codecs)
            .unwrap()
            .with_limits(limits);
        match frames.compressed(0) {
            Ok(frame) => assert_eq!((frame.len(), refused), (bound, false)),
            Err(error) => {
                too_large(error);
                assert!(refused);
            }
        }
    }
}

/// Bytes of Pixel Data under an encapsulated transfer syntax are refused, loaded or left unread,
/// long enough for the frames or not, empty too, by `of` and by `open`. PS3.5 Annex A.4 requires the
/// Encapsulated Format there.
// Covers: REQ-CODEC-0004
#[test]
fn bytes_under_an_encapsulated_transfer_syntax_are_refused() {
    let codecs = CodecRegistry::new();
    let uncompressed = TransferSyntax::from_uid(UNCOMPRESSED).unwrap();
    assert!(uncompressed.is_encapsulated());
    let native = image(GRAY, (3, 3), 8, 2);
    let enough: Vec<u8> = (1..=18).collect();
    let mut enough_set = native.clone();
    enough_set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, enough.clone()));
    let mut short = native.clone();
    short.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![0; 4]));
    let mut empty = native.clone();
    empty.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![]));
    let range = ByteRange {
        offset: 1,
        length: 18,
    };
    let unread = DeferredValue::new(range, ByteOrder::LittleEndian);
    let mut unread_set = native.clone();
    unread_set.insert(DataElement::new(
        tags::PIXEL_DATA,
        Vr::Ob,
        Value::Deferred(unread),
    ));
    let mut source = Cursor::new([&[0xEE][..], &enough].concat());

    for uid in [
        UNCOMPRESSED,
        uids::JPEG_BASELINE8_BIT,
        uids::RLE_LOSSLESS,
        uids::JPEG2000,
    ] {
        for set in [&enough_set, &short, &empty, &unread_set] {
            let error = ImageFrames::of(set, uid, &codecs).unwrap_err();
            let ImageFrameError::NotEncapsulated { uid: shown } = &error else {
                panic!("{error}");
            };
            assert_eq!(shown, uid);
            assert_eq!(
                error.to_string(),
                format!(
                    "the transfer syntax {uid} is an encapsulated one, but the Pixel Data is not \
                     encapsulated (PS3.5 Annex A.4)"
                )
            );
            let error = ImageFrames::open(set, uid, &codecs, &mut source).unwrap_err();
            assert!(matches!(error, ImageFrameError::NotEncapsulated { .. }));
        }
    }
    // Padding of the UID does not matter.
    let padded = format!("{UNCOMPRESSED}\0");
    let error = ImageFrames::of(&enough_set, &padded, &codecs).unwrap_err();
    assert!(matches!(error, ImageFrameError::NotEncapsulated { uid } if uid == UNCOMPRESSED));
}

/// Only an encapsulated transfer syntax the library knows judges the bytes: they stay native
/// under the others, under one it does not know, and under Deflated Explicit VR Little Endian,
/// which is no encapsulated one (PS3.5 Annex A.5).
// Covers: REQ-CODEC-0004
#[test]
fn bytes_under_other_transfer_syntaxes_are_native() {
    let codecs = CodecRegistry::new();
    let mut set = image(GRAY, (3, 3), 8, 2);
    let value: Vec<u8> = (1..=18).collect();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, value.clone()));
    assert!(TransferSyntax::from_uid(PRIVATE).is_none());
    for uid in [
        uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_BIG_ENDIAN,
        PRIVATE,
        "",
    ] {
        let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
        assert_eq!(frames.len(), 2, "{uid}");
        assert_eq!(frames.get(1).unwrap().data(), &value[9..], "{uid}");
        let frames = ImageFrames::open(&set, uid, &codecs, &mut Untouched).unwrap();
        assert_eq!(frames.get(0).unwrap().data(), &value[..9], "{uid}");
    }
    assert!(
        !TransferSyntax::from_uid(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN)
            .unwrap()
            .is_encapsulated()
    );
}

/// Native Pixel Data in an item of an image under an encapsulated transfer syntax is allowed
/// (PS3.5 Annex A.4), and Float and Double Float Pixel Data can only be native (PS3.5 §8.2): those
/// stay readable as native frames.
// Covers: REQ-CODEC-0004
#[test]
fn what_can_only_be_native_stays_readable_under_an_encapsulated_transfer_syntax() {
    let codecs = CodecRegistry::new();
    let mut icon = image(GRAY, (3, 3), 8, 2);
    let value: Vec<u8> = (1..=18).collect();
    icon.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, value.clone()));
    let mut set = with_fragments(image(GRAY, (1, 2), 8, 1), vec![], vec![vec![1, 2]]);
    set.set_sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon])
        .unwrap();
    // The image itself is compressed, and its icon native.
    let frames = ImageFrames::of(&set, UNCOMPRESSED, &codecs).unwrap();
    assert_eq!(frames.get(0).unwrap().data(), [1, 2]);
    let item = set.item(tags::ICON_IMAGE_SEQUENCE, 0).unwrap();
    let icon = NativeFrames::of(item).unwrap();
    assert_eq!(icon.get(1).unwrap().as_ref(), &value[9..]);
    for uid in [UNCOMPRESSED, uids::JPEG_BASELINE8_BIT] {
        let frames = ImageFrames::of_item(item, uid, &codecs).unwrap();
        assert_eq!(frames.get(1).unwrap().data(), &value[9..], "{uid}");
        let frames = ImageFrames::open_item(item, uid, &codecs, &mut Untouched).unwrap();
        assert_eq!(frames.get(0).unwrap().data(), &value[..9], "{uid}");
        // The data set itself is not an item.
        assert!(matches!(
            ImageFrames::of(item, uid, &codecs),
            Err(ImageFrameError::NotEncapsulated { .. })
        ));
    }

    for (tag, vr, bits, len) in [
        (tags::FLOAT_PIXEL_DATA, Vr::Of, 32, 4),
        (tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od, 64, 8),
    ] {
        let mut set = image(("MONOCHROME2", 1), (1, 2), bits, 1);
        set.insert(DataElement::bytes(tag, vr, vec![7; 2 * len]));
        for uid in [UNCOMPRESSED, uids::JPEG_BASELINE8_BIT, uids::RLE_LOSSLESS] {
            let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
            assert_eq!(frames.get(0).unwrap().data(), vec![7; 2 * len], "{tag}");
        }
    }
}

/// The image in an item, compressed or native and left unread, comes through `of_item` and
/// `open_item` under an encapsulated transfer syntax.
// Covers: REQ-CODEC-0004
#[test]
fn an_item_is_read_native_or_compressed_unread_or_not() {
    let codecs = CodecRegistry::new();
    let mut compressed = with_fragments(
        image(GRAY, (1, 2), 8, 2),
        vec![0, 10],
        vec![vec![1, 2], vec![3, 4]],
    );
    let mut icon = compressed.clone();
    let native: Vec<u8> = (1..=4).collect();
    let mut plain = image(GRAY, (1, 2), 8, 2);
    plain.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, native.clone()));
    compressed
        .set_sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon.clone(), plain.clone()])
        .unwrap();
    let a = compressed.item(tags::ICON_IMAGE_SEQUENCE, 0).unwrap();
    let b = compressed.item(tags::ICON_IMAGE_SEQUENCE, 1).unwrap();
    let frames = ImageFrames::of_item(a, UNCOMPRESSED, &codecs).unwrap();
    assert_eq!(frames.get(1).unwrap().data(), [3, 4]);
    let frames = ImageFrames::open_item(a, UNCOMPRESSED, &codecs, &mut Untouched).unwrap();
    assert_eq!(frames.get(0).unwrap().data(), [1, 2]);
    for uid in [UNCOMPRESSED, uids::EXPLICIT_VR_LITTLE_ENDIAN] {
        let frames = ImageFrames::of_item(b, uid, &codecs).unwrap();
        assert_eq!(frames.get(1).unwrap().data(), [3, 4]);
    }

    // Native pixel data left unread.
    let range = ByteRange {
        offset: 1,
        length: 4,
    };
    let unread = DeferredValue::new(range, ByteOrder::LittleEndian);
    icon.remove(tags::PIXEL_DATA);
    plain.insert(DataElement::new(
        tags::PIXEL_DATA,
        Vr::Ob,
        Value::Deferred(unread),
    ));
    let mut source = Cursor::new([&[0xEE][..], &native].concat());
    for uid in [UNCOMPRESSED, uids::JPEG_BASELINE8_BIT] {
        let frames = ImageFrames::open_item(&plain, uid, &codecs, &mut source).unwrap();
        assert!(matches!(frames.get(0), Err(ImageFrameError::Deferred)));
        assert_eq!(frames.load(1, &mut source).unwrap().data(), [3, 4]);
        assert!(matches!(
            ImageFrames::open(&plain, uid, &codecs, &mut source),
            Err(ImageFrameError::NotEncapsulated { .. })
        ));
    }
}
