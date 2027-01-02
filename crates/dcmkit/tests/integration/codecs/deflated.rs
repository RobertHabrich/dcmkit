//! Deflated Image Frame Compression (REQ-CODEC-0010; PS3.5 §8.2.16, Annex A.4.13): what a frame may be,
//! how much of a stream is inflated, and what is made of one that is damaged.

use dcmkit::codecs::{
    CodecError, CodecRegistry, Contradiction, DecodeLimits, DecodeRequest, Decoder,
    DeflatedImageFrame, DeflatedImageFrameError, ImageFrameError, ImageFrames, ImageTranscodeError,
    PixelDescription, PixelDescriptionError, SampleType, Transcoder,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{DeflateLevel, deflate, deflate_with};
use dcmkit::object::{Dataset, FrameError};
use dcmkit::parser::read_file;
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::image_frames::{GRAY, Untouched, deferred, image, with_fragments};
use super::transcoded_images::{
    self, EXPLICIT, GRAY12, LOSSLESS_SV1, RLE, UNCOMPRESSED, file, samples,
};

const DEFLATED: &str = uids::DEFLATED_IMAGE_FRAME_COMPRESSION;

/// The registry, told to fill what a frame lacks.
fn lenient() -> CodecRegistry {
    let codec = DeflatedImageFrame::new().with_missing_filled(true);
    CodecRegistry::new().with_decoder(DEFLATED, codec)
}

/// The one frame of `set`, in this fragment.
fn decode(
    set: &Dataset<'static>,
    fragment: &[u8],
    codecs: &CodecRegistry,
) -> Result<(Vec<u8>, Vec<Contradiction>), CodecError> {
    let set = with_fragments(set.clone(), vec![], vec![fragment.to_vec()]);
    let frames = ImageFrames::of(&set, DEFLATED, codecs).unwrap();
    match frames.get(0) {
        Ok(frame) => {
            assert_eq!(*frame.description(), PixelDescription::of(&set).unwrap());
            Ok((frame.data().to_vec(), frame.contradictions().to_vec()))
        }
        Err(ImageFrameError::Codec { index: 0, source }) => Err(source),
        Err(error) => panic!("{error}"),
    }
}

/// The error of the codec, which is always about a damaged codestream.
fn refused(
    set: &Dataset<'static>,
    fragment: &[u8],
    codecs: &CodecRegistry,
) -> DeflatedImageFrameError {
    match decode(set, fragment, codecs) {
        Err(CodecError::Malformed(detail)) => {
            let detail: &DeflatedImageFrameError = detail.downcast_ref().unwrap();
            detail.clone()
        }
        other => panic!("{other:?}"),
    }
}

fn length(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap()
}

/// `stream` as a fragment: with the NULL byte that pads it to an even length.
fn padded(mut stream: Vec<u8>) -> Vec<u8> {
    if !stream.len().is_multiple_of(2) {
        stream.push(0);
    }
    stream
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    /// Whatever the pixels are, a frame deflated at any level is the frame again, from memory and from
    /// a source, in one fragment or in several.
    // Covers: REQ-CODEC-0010
    #[test]
    fn a_deflated_frame_is_inflated_to_the_same(
        (term, samples) in select(vec![
            GRAY,
            ("PALETTE COLOR", 1),
            ("RGB", 3),
            ("YBR_FULL_422", 3),
            ("CMYK", 4),
        ]),
        (rows, columns) in (1_u16..7, 1_u16..7),
        bits in select(vec![1_u16, 8, 16, 32]),
        by_plane in any::<bool>(),
        signed in any::<bool>(),
        level in 0_u8..=9,
        count in 1_usize..4,
        noise in vec(any::<u8>(), 64),
        pieces in 1_usize..4,
        pad_within in proptest::option::of(any::<u8>()),
    ) {
        let shared = term == "YBR_FULL_422";
        let columns = if shared { columns * 2 } else { columns };
        let mut set = image((term, samples), (rows, columns), bits, i32::try_from(count).unwrap());
        set.set_u16s(tags::PIXEL_REPRESENTATION, &[signed.into()]).unwrap();
        // With shared samples, the standard has no planes.
        set.set_u16s(tags::PLANAR_CONFIGURATION, &[(by_plane && !shared).into()]).unwrap();
        let description = PixelDescription::of(&set).unwrap();
        let len = usize::try_from(description.frame_len().unwrap()).unwrap();
        let level = DeflateLevel::new(level).unwrap();

        let mut native = Vec::new();
        let mut table: Vec<u32> = Vec::new();
        let mut fragments: Vec<Vec<u8>> = Vec::new();
        for index in 0..count {
            let mut frame: Vec<u8> = (0..len).map(|at| noise[(at * (index + 1)) % 64]).collect();
            let mut bytes = frame.clone();
            // An odd frame may have been padded before it was deflated.
            if let Some(byte) = pad_within && !len.is_multiple_of(2) {
                bytes.push(byte);
            }
            let fragment = padded(deflate_with(&bytes, level));
            table.push(fragments.iter().map(|f| u32::try_from(f.len()).unwrap() + 8).sum());
            let piece = fragment.len().div_ceil(pieces).next_multiple_of(2);
            fragments.extend(fragment.chunks(piece).map(Vec::from));

            // Two pixels share two of their samples in 4:2:2 (PS3.3 §C.7.6.3.1.2).
            let samples = if shared { 2 } else { usize::from(samples) };
            let pixel_bits = usize::from(rows) * usize::from(columns) * samples;
            if bits == 1 && !pixel_bits.is_multiple_of(8) {
                // The bits that no pixel is in are 0 in the frame.
                frame[len - 1] &= (1 << (pixel_bits % 8)) - 1;
            }
            native.push(frame);
        }
        let mut items = vec![table.iter().flat_map(|entry| entry.to_le_bytes()).collect()];
        items.extend(fragments.clone());

        let codecs = CodecRegistry::new();
        let loaded = with_fragments(set.clone(), table, fragments);
        let (unread, mut source) = deferred(set, &items);
        let loaded = ImageFrames::open(&loaded, DEFLATED, &codecs, &mut Untouched).unwrap();
        let unread = ImageFrames::open(&unread, DEFLATED, &codecs, &mut source).unwrap();
        for (index, frame) in native.iter().enumerate() {
            let decoded = loaded.get(index).unwrap();
            prop_assert_eq!(decoded.data(), &frame[..]);
            prop_assert_eq!(decoded.description(), &description);
            prop_assert_eq!(decoded.contradictions(), &[]);
            prop_assert_eq!(&unread.load(index, &mut source).unwrap(), &decoded);
        }
    }

    /// Bytes that are anything: a frame, or a typed error, and with filling a frame that says what it
    /// lacks.
    // Covers: REQ-CODEC-0010
    #[test]
    fn any_codestream_is_a_frame_or_an_error(
        size in (1_u16..5, 1_u16..5),
        codestream in vec(any::<u8>(), 0..70),
    ) {
        let set = image(GRAY, size, 8, 1);
        let strict = decode(&set, &codestream, &CodecRegistry::new());
        let filled = decode(&set, &codestream, &lenient());
        match (strict, filled) {
            (Ok(strict), Ok(filled)) => prop_assert_eq!(strict, filled),
            (Err(_), Ok((_, found))) => {
                let first = found.first();
                let lack = matches!(
                    first,
                    Some(Contradiction::Missing { .. } | Contradiction::Other(_))
                );
                prop_assert!(lack, "{:?}", first);
            }
            (Err(_), Err(_)) => {}
            (Ok(_), Err(error)) => panic!("only with filling: {error}"),
        }
    }
}

/// The frame, one byte of padding for one of odd length, and nothing beyond that.
// Covers: REQ-CODEC-0010
#[test]
fn a_stream_is_inflated_to_the_frame_and_its_padding_at_most() {
    for (columns, padding) in [(4_u16, 0_usize), (5, 1)] {
        let set = image(GRAY, (3, columns), 8, 1);
        let len = 3 * usize::from(columns);
        let needed = u64::try_from(len).unwrap();
        for codecs in [CodecRegistry::new(), lenient()] {
            for last in [0, 0xAB] {
                for more in 0..=4 {
                    let mut bytes = vec![7; len];
                    bytes.resize(len + more, last);
                    let stream = padded(deflate(&bytes));
                    if more <= padding {
                        let decoded = decode(&set, &stream, &codecs).unwrap();
                        assert_eq!(decoded, (vec![7; len], vec![]), "{len} and {more}");
                    } else {
                        let error = refused(&set, &stream, &codecs);
                        assert_eq!(error, DeflatedImageFrameError::TooLong { needed });
                    }
                }
            }
            // A stream that is cut, but has given too much already.
            let stream = deflate_with(&vec![7; len + 40], DeflateLevel::NONE);
            let error = refused(&set, &stream[..stream.len() - 10], &codecs);
            assert_eq!(error, DeflatedImageFrameError::TooLong { needed });
        }
    }
}

/// Of a frame of 510 by 510 pixels of 1 bit, as a Segmentation in the corpus has, the last byte has
/// four bits that no pixel is in.
// Covers: REQ-CODEC-0010
#[test]
fn a_frame_of_bits_ends_with_a_whole_byte() {
    let side = if cfg!(miri) { 30 } else { 510 };
    let set = image(GRAY, (side, side), 1, 1);
    let len = (usize::from(side) * usize::from(side)).div_ceil(8);
    assert!(!len.is_multiple_of(2));
    let (data, found) = decode(&set, &deflate(&vec![0xFF; len]), &CodecRegistry::new()).unwrap();
    assert_eq!(found, []);
    assert!(data[..len - 1].iter().all(|byte| *byte == 0xFF));
    assert_eq!((data.len(), data[len - 1]), (len, 0x0F));
}

/// A `deflate` stream of one block with the fixed codes, written from RFC 1951 §3.2.6, which knows
/// what each of its bits completes.
#[derive(Default)]
struct FixedBlock {
    bits: Vec<bool>,
    inflated: Vec<u8>,
    /// How many bits it takes to have so many bytes of the output.
    given: Vec<(usize, usize)>,
}

impl FixedBlock {
    fn new() -> Self {
        // The last block (BFINAL), of the type 01, least significant bit first.
        Self {
            bits: vec![true, true, false],
            ..Self::default()
        }
    }

    /// A Huffman code, most significant bit first.
    fn code(&mut self, code: u32, len: u32) {
        self.bits
            .extend((0..len).rev().map(|at| code >> at & 1 == 1));
    }

    fn literal(&mut self, byte: u8) {
        let value = u32::from(byte);
        if value < 144 {
            self.code(0x30 + value, 8);
        } else {
            self.code(0x190 + value - 144, 9);
        }
        self.inflated.push(byte);
        self.given.push((self.bits.len(), self.inflated.len()));
    }

    /// The last `distance` bytes, 1 to 4, again and again: 258 bytes.
    fn repeat(&mut self, distance: usize) {
        self.code(0xC5, 8);
        self.code(u32::try_from(distance).unwrap() - 1, 5);
        for _ in 0..258 {
            self.inflated
                .push(self.inflated[self.inflated.len() - distance]);
        }
        self.given.push((self.bits.len(), self.inflated.len()));
    }

    fn end(mut self) -> (Vec<u8>, Vec<u8>, Vec<(usize, usize)>) {
        self.code(0, 7);
        let bytes = self.bits.chunks(8).map(|bits| {
            let set = bits.iter().enumerate().filter(|(_, bit)| **bit);
            set.map(|(at, _)| 1_u8 << at).sum()
        });
        (bytes.collect(), self.inflated, self.given)
    }
}

/// Cut after each of its bytes, a stream gives every byte that the ones before the cut stand for.
// Covers: REQ-CODEC-0010
#[test]
fn a_cut_stream_gives_all_there_is_and_the_rest_is_filled() {
    let mut block = FixedBlock::new();
    for byte in [1, 200, 3, 144, 143] {
        block.literal(byte);
    }
    block.repeat(4);
    block.repeat(1);
    block.literal(255);
    block.repeat(3);
    block.literal(9);
    let (stream, frame, given) = block.end();
    let set = image(GRAY, (1, u16::try_from(frame.len()).unwrap()), 8, 1);
    let decoded = decode(&set, &stream, &CodecRegistry::new()).unwrap();
    assert_eq!(decoded, (frame.clone(), vec![]));

    for cut in 0..stream.len() {
        let stream = &stream[..cut];
        let error = refused(&set, stream, &CodecRegistry::new());
        assert_eq!(error, DeflatedImageFrameError::Truncated, "{cut}");

        let known = given.iter().take_while(|(bits, _)| *bits <= 8 * cut);
        let known = known.last().map_or(0, |(_, bytes)| *bytes);
        let (data, found) = decode(&set, stream, &lenient()).unwrap();
        assert_eq!(data[..known], frame[..known], "{cut}");
        assert!(data[known..].iter().all(|byte| *byte == 0), "{cut}");
        assert_eq!(data.len(), frame.len());
        let missing = length(&frame) - u64::try_from(known).unwrap();
        if missing > 0 {
            assert_eq!(found, [Contradiction::Missing { len: missing }], "{cut}");
        } else {
            let text = "the codestream ends before its deflate stream does, and after the last \
                        byte of the frame";
            assert_eq!(found, [Contradiction::Other(text.into())], "{cut}");
        }
    }
}

/// The same with what an encoder writes, stored and and with a run that is much longer
/// than the window of the decoder (RFC 1951 §2), of which it holds a part back.
// Covers: REQ-CODEC-0010
#[test]
fn an_encoders_stream_cut_anywhere_is_truncated() {
    let noise: Vec<u8> = (0..300_u32).map(|at| (at * at % 251) as u8).collect();
    let run = vec![7; if cfg!(miri) { 2_000 } else { 200_000 }];
    let cases = [
        (&noise, DeflateLevel::NONE),
        (&noise, DeflateLevel::DEFAULT),
        (&run, DeflateLevel::DEFAULT),
    ];
    for (frame, level) in cases {
        let columns = u16::try_from(frame.len() / 100).unwrap();
        let set = image(GRAY, (100, columns), 8, 1);
        let stream = deflate_with(frame, level);
        let mut before = 0;
        // A few of them under Miri.
        let step = if cfg!(miri) { stream.len() / 8 } else { 1 };
        for cut in (0..stream.len()).step_by(step) {
            let error = refused(&set, &stream[..cut], &CodecRegistry::new());
            assert_eq!(error, DeflatedImageFrameError::Truncated, "{cut}");
            let (data, found) = decode(&set, &stream[..cut], &lenient()).unwrap();
            let missing = match found[..] {
                [Contradiction::Missing { len }] => usize::try_from(len).unwrap(),
                [Contradiction::Other(_)] => 0,
                _ => panic!("{cut}: {found:?}"),
            };
            let there = frame.len() - missing;
            assert!(there >= before, "{cut}: fewer than before");
            before = there;
            assert!(data[..there] == frame[..there], "{cut}");
            assert!(data[there..].iter().all(|byte| *byte == 0), "{cut}");
        }
        assert!(before > 0);
    }
}

// Covers: REQ-CODEC-0010
#[test]
fn a_complete_stream_with_less_than_the_frame() {
    let set = image(GRAY, (3, 3), 8, 1);
    for actual in [0_u8, 1, 8] {
        let stream = deflate(&vec![7; actual.into()]);
        let error = refused(&set, &stream, &CodecRegistry::new());
        let expected = DeflatedImageFrameError::TooShort {
            needed: 9,
            actual: actual.into(),
        };
        assert_eq!(error, expected);
        // Beside what follows the stream.
        let fragment = [padded(stream), vec![1, 2, 3]].concat();
        assert_eq!(refused(&set, &fragment, &CodecRegistry::new()), expected);
        let (data, found) = decode(&set, &fragment, &lenient()).unwrap();
        let mut frame = vec![7; actual.into()];
        frame.resize(9, 0);
        assert_eq!(data, frame);
        assert_eq!(
            found,
            [
                Contradiction::Missing {
                    len: 9 - u64::from(actual)
                },
                Contradiction::Surplus { len: 3 }
            ]
        );
    }
}

/// `stream` with the two bytes before it and the checksum after it of a zlib stream (RFC 1950).
fn zlib(stream: &[u8], inflated: &[u8]) -> Vec<u8> {
    let (mut low, mut high) = (1_u32, 0_u32);
    for byte in inflated {
        low = (low + u32::from(*byte)) % 65521;
        high = (high + low) % 65521;
    }
    let checksum = (high << 16 | low).to_be_bytes();
    [&[0x78, 0x9C], stream, &checksum].concat()
}

/// Whatever a stream has given before, one that is damaged is an error, also with filling.
// Covers: REQ-CODEC-0010
#[test]
fn what_is_no_deflate_stream_is_an_error() {
    let frame = [7; 200];
    let set = image(GRAY, (2, 100), 8, 1);
    let stream = deflate(&frame);
    // A stored block of the first 100 bytes, not the last one, and a block of the reserved type 11
    // (RFC 1951 §3.2.3, §3.2.4).
    let damaged_later = [&[0, 100, 0, 155, 255][..], &frame[..100], &[0x07, 0, 0]].concat();
    // The header of a member of a gzip file (RFC 1952 §2.3), without the checksum and the length.
    let gzip = [&[0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0xFF], &stream[..]].concat();
    for codestream in [
        vec![0x07, 0, 0, 0],
        damaged_later,
        zlib(&stream, &frame),
        gzip,
        // The start of a JPEG codestream.
        vec![0xFF, 0xD8, 0xFF, 0xE0],
    ] {
        for codecs in [CodecRegistry::new(), lenient()] {
            let error = refused(&set, &codestream, &codecs);
            assert_eq!(
                error,
                DeflatedImageFrameError::Corrupt,
                "{:X?}",
                &codestream[..4]
            );
        }
    }
}

/// The NULL byte after a stream of odd length is of the transfer syntax (PS3.5 Annex A.4.13).
// Covers: REQ-CODEC-0010
#[test]
fn bytes_after_the_stream_are_reported() {
    let set = image(GRAY, (3, 3), 8, 1);
    let even = deflate_with(&[1, 2, 3, 4, 5, 6, 7, 8, 9], DeflateLevel::NONE);
    assert_eq!(even.len(), 14, "5 bytes before those stored");
    let odd = {
        let mut block = FixedBlock::new();
        (1..=9).for_each(|byte| block.literal(byte));
        block.end().0
    };
    assert_eq!(odd.len(), 11, "82 bits");
    for (stream, padding) in [(even, 0), (odd, 1)] {
        for more in 0..5 {
            for byte in [0, 0xAB] {
                let mut fragment = stream.clone();
                fragment.resize(stream.len() + more, byte);
                for codecs in [CodecRegistry::new(), lenient()] {
                    let (data, found) = decode(&set, &fragment, &codecs).unwrap();
                    assert_eq!(data, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
                    let surplus = u64::try_from(more).unwrap().saturating_sub(padding);
                    let expected: Vec<_> = (surplus > 0)
                        .then_some(Contradiction::Surplus { len: surplus })
                        .into_iter()
                        .collect();
                    assert_eq!(found, expected, "{padding} {more}");
                }
            }
        }
    }
}

/// The limit is on the frame that is declared, before anything is inflated.
// Covers: REQ-CODEC-0010
#[test]
fn a_frame_over_the_limit_is_refused_whatever_the_stream() {
    let description = PixelDescription::of(&image(GRAY, (3, 3), 8, 1)).unwrap();
    let request = |limit| {
        let limits = DecodeLimits::new().with_max_frame_len(limit);
        DecodeRequest::new(&description, DEFLATED).with_limits(limits)
    };
    for codec in [
        DeflatedImageFrame::new(),
        DeflatedImageFrame::new().with_missing_filled(true),
    ] {
        for stream in [deflate(&[7; 9]), vec![], vec![0x07]] {
            assert!(matches!(
                codec.decode(&stream, &request(8)),
                Err(CodecError::FrameTooLarge {
                    needed: 9,
                    limit: 8
                })
            ));
        }
        let decoded = codec.decode(&deflate(&[7; 9]), &request(9)).unwrap();
        assert_eq!(decoded.data(), [7; 9]);
    }
}

/// As the codec of Encapsulated Uncompressed, this one takes the bytes of any native frame.
// Covers: REQ-CODEC-0010
#[test]
fn the_codec_alone_decodes_any_native_frame() {
    let codec = DeflatedImageFrame::new();
    let description = PixelDescription::of(&image(GRAY, (3, 3), 8, 1)).unwrap();
    for (bits, sample_type) in [(32, SampleType::Float), (64, SampleType::Double)] {
        let floats = description
            .clone()
            .with_cell(bits, 0, 0, sample_type)
            .unwrap();
        let frame = vec![0x3F; usize::from(bits) / 8 * 9];
        let request = DecodeRequest::new(&floats, DEFLATED);
        let decoded = codec.decode(&deflate(&frame), &request).unwrap();
        assert_eq!(
            (decoded.data(), decoded.description()),
            (&frame[..], &floats)
        );
    }
    for term in ["YBR_RCT", "YBR_ICT", "YBR_PARTIAL_420"] {
        let set = image((term, 3), (2, 2), 8, 1);
        assert!(matches!(
            decode(&set, &deflate(&[0; 12]), &CodecRegistry::new()),
            Err(CodecError::Description(
                PixelDescriptionError::NotNative { .. }
            ))
        ));
    }
}

/// A fragment that begins like a stream is nothing to go by: any byte does.
// Covers: REQ-CODEC-0004, REQ-CODEC-0010
#[test]
fn a_frame_in_several_fragments_needs_a_table_or_to_be_the_only_one() {
    let codecs = CodecRegistry::new();
    let split = |frame: &[u8]| {
        let stream = padded(deflate_with(frame, DeflateLevel::NONE));
        [stream[..6].to_vec(), stream[6..].to_vec()]
    };
    let one = with_fragments(image(GRAY, (3, 3), 8, 1), vec![], split(&[7; 9]).into());
    let frames = ImageFrames::of(&one, DEFLATED, &codecs).unwrap();
    assert_eq!(frames.get(0).unwrap().data(), [7; 9]);

    let two = image(GRAY, (3, 3), 8, 2);
    let fragments = [split(&[7; 9]), split(&[8; 9])].concat();
    let table = with_fragments(two.clone(), vec![0, 30], fragments.clone());
    let frames = ImageFrames::of(&table, DEFLATED, &codecs).unwrap();
    assert_eq!(frames.get(0).unwrap().data(), [7; 9]);
    assert_eq!(frames.get(1).unwrap().data(), [8; 9]);
    let unsettled = with_fragments(two, vec![], fragments);
    assert!(matches!(
        ImageFrames::of(&unsettled, DEFLATED, &codecs),
        Err(ImageFrameError::Frames(FrameError::Unsettled { .. }))
    ));
}

// Covers: REQ-CODEC-0010
#[test]
fn the_errors_say_what_is_wrong() {
    let set = image(GRAY, (3, 3), 8, 1);
    for (codestream, expected) in [
        (vec![], "the codestream ends before its deflate stream does"),
        (
            vec![0x07],
            "the codestream is not a valid deflate stream (RFC 1951)",
        ),
        (
            deflate(&[7; 4]),
            "the deflate stream inflates to 4 bytes, not 9",
        ),
        (
            deflate(&[7; 11]),
            "the deflate stream inflates to more than the 9 bytes of the frame",
        ),
    ] {
        let error = decode(&set, &codestream, &CodecRegistry::new()).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("the codestream is damaged: {expected}")
        );
    }
}

/// An image in the transfer syntax is converted like any other that the library decodes, and not to
/// it, as there is no encoder.
// Covers: REQ-CODEC-0010, REQ-CODEC-0011
#[test]
fn an_image_is_transcoded_from_it_and_not_to_it() {
    let native: Vec<u8> = (0..32_u8)
        .flat_map(|at| u16::from(at).wrapping_mul(131).to_le_bytes())
        .map(|byte| byte & 0x0F)
        .collect();
    let set = transcoded_images::image(GRAY12, 4, native.clone());
    let original = samples(&file(EXPLICIT, set.clone()));
    let fragments = native.chunks(16).map(|frame| padded(deflate(frame)));
    let source = transcoded_images::with_fragments(set.clone(), fragments.collect());
    let from = dcmkit::encoding::TransferSyntax::DEFLATED_IMAGE_FRAME_COMPRESSION;
    let transcoder = Transcoder::default();
    for to in [EXPLICIT, RLE, LOSSLESS_SV1, UNCOMPRESSED] {
        let result = transcoder
            .transcode(&file(from, source.clone()), to)
            .unwrap();
        assert_eq!(result.issues, [], "{to:?}");
        assert_eq!(result.sop_instance_uid, None);
        let read = read_file(&result.bytes).unwrap();
        assert_eq!(read.meta.transfer_syntax(), Some(to));
        assert_eq!(samples(&read), original, "{to:?}");
        assert_eq!(read.dataset.get(tags::LOSSY_IMAGE_COMPRESSION), None);
    }
    // To the same, the frames stay as they are.
    let same = transcoder
        .transcode(&file(from, source.clone()), from)
        .unwrap();
    let read = read_file(&same.bytes).unwrap();
    assert_eq!(samples(&read), original);

    assert_eq!(CodecRegistry::new().is_lossy(DEFLATED), None);
    assert!(matches!(
        transcoder.transcode(&file(EXPLICIT, set), from),
        Err(ImageTranscodeError::NoEncoder { .. })
    ));
}
