//! The frames of compressed pixel data by where their codestreams start in the fragments, without an
//! offset table (REQ-CODEC-0004, PS3.5 Annex A.4).

use std::cell::Cell;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};

use dcmkit::codecs::{
    CodecError, CodecRegistry, CodestreamHeader, DecodeRequest, Decoded, Decoder, ImageFrameError,
    ImageFrames,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, EncapsulatedPixelData, FrameError,
    OffsetTable, Value,
};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::image_frames::{GRAY, Untouched, deferred, image, with_fragments};

const JPEG: &str = uids::JPEG_BASELINE8_BIT;
const PRIVATE: &str = "1.2.826.0.1.3680043.9.9999.8";

const SOI: [u8; 4] = [0xFF, 0xD8, 0xFF, 0xDB];
const SOC: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];

fn count(number: usize) -> i32 {
    i32::try_from(number).unwrap()
}

/// An image of this Number of Frames in these fragments, without an offset table: in memory, and
/// left unread with its source.
fn both(
    number_of_frames: i32,
    fragments: &[Vec<u8>],
) -> (Dataset<'static>, Dataset<'static>, Cursor<Vec<u8>>) {
    let set = image(GRAY, (1, 2), 8, number_of_frames);
    let loaded = with_fragments(set.clone(), vec![], fragments.to_vec());
    let items: Vec<_> = [vec![]].into_iter().chain(fragments.to_vec()).collect();
    let (unread, source) = deferred(set, &items);
    (loaded, unread, source)
}

/// The compressed frames of `number_of_frames` in `fragments`, the same from memory and left unread.
fn frames(
    number_of_frames: i32,
    fragments: &[Vec<u8>],
    uid: &str,
    codecs: &CodecRegistry,
) -> Result<Vec<Vec<u8>>, FrameError> {
    let (loaded, unread, mut source) = both(number_of_frames, fragments);
    let error = |error| match error {
        ImageFrameError::Frames(error) => error,
        error => panic!("{error}"),
    };
    let of = ImageFrames::of(&loaded, uid, codecs).map_err(error);
    let open = ImageFrames::open(&unread, uid, codecs, &mut source).map_err(error);
    let (of, open) = match (of, open) {
        (Ok(of), Ok(open)) => (of, open),
        (Err(of), Err(open)) => {
            assert_eq!(of, open);
            return Err(of);
        }
        (of, open) => panic!("{of:?}, and left unread {open:?}"),
    };
    assert_eq!(of.len(), open.len());
    Ok((0..of.len())
        .map(|index| {
            let frame = of.compressed(index).unwrap();
            assert_eq!(frame, of.load_compressed(index, &mut Untouched).unwrap());
            assert_eq!(frame, open.load_compressed(index, &mut source).unwrap());
            frame.into_owned()
        })
        .collect())
}

fn of_jpeg(number_of_frames: i32, fragments: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, FrameError> {
    frames(number_of_frames, fragments, JPEG, &CodecRegistry::new())
}

/// A fragment that begins with the start of a JPEG codestream.
fn start(last: u8) -> Vec<u8> {
    [&SOI[..], &[0, last]].concat()
}

/// One that does not.
fn inner(last: u8) -> Vec<u8> {
    vec![1, last]
}

proptest! {
    #![proptest_config(proptest_config(512, 8))]

    /// Frames cut anywhere after their start are found again, from memory and left unread.
    // Covers: REQ-CODEC-0004
    #[test]
    fn frames_cut_at_random_places_are_found_again(
        (uid, start) in select(vec![
            (uids::JPEG_BASELINE8_BIT, SOI.to_vec()),
            (uids::JPEG_EXTENDED12_BIT, SOI.to_vec()),
            (uids::JPEG_LOSSLESS, [&[0xFF; 7][..], &SOI].concat()),
            (uids::JPEG_LOSSLESS_SV1, SOI.to_vec()),
            (uids::JPEGLS_LOSSLESS, SOI.to_vec()),
            (uids::JPEGLS_NEAR_LOSSLESS, SOI.to_vec()),
            (uids::JPEG2000_LOSSLESS, SOC.to_vec()),
            (uids::JPEG2000, b"\0\0\0\x0CjP  \r\n\x87\n".to_vec()),
            (uids::HTJ2K_LOSSLESS, SOC.to_vec()),
            (uids::HTJ2K_LOSSLESS_RPCL, SOC.to_vec()),
            (uids::HTJ2K, SOC.to_vec()),
        ]),
        // Of each frame what follows its start, no byte of which can begin a start, and the lengths
        // of its fragments but the last: 0 for an empty one.
        cut in vec((vec(1_u8..0x80, 0..200), vec(0_usize..60, 0..6)), 1..8),
    ) {
        let mut whole = Vec::new();
        let mut fragments = Vec::new();
        for (rest, lengths) in cut {
            let frame = [&start[..], &rest].concat();
            let mut at = 0;
            for length in lengths {
                // The start of a frame is not cut.
                let length = if at == 0 { length.max(start.len()) } else { length };
                let end = (at + length).min(frame.len());
                fragments.push(frame[at..end].to_vec());
                at = end;
            }
            if at < frame.len() {
                fragments.push(frame[at..].to_vec());
            }
            whole.push(frame);
        }
        let found = frames(count(whole.len()), &fragments, uid, &CodecRegistry::new());
        prop_assert_eq!(found, Ok(whole));
    }

    /// Whatever the fragments are and wherever they are said to be: frames, or an error.
    // Covers: REQ-CODEC-0004, REQ-PARSE-0006
    #[test]
    fn any_fragments_are_frames_or_an_error(
        source in vec(select(vec![0_u8, 0xFF, 0xD8, 0x4F, 0x51]), 0..64),
        ranges in vec(
            (
                prop_oneof![0_u64..70, (u64::MAX - 40)..=u64::MAX, any::<u64>()],
                prop_oneof![0_u32..40, any::<u32>()],
            ),
            0..12,
        ),
        number_of_frames in 1_i32..6,
        uid in select(vec![JPEG, uids::JPEG2000]),
    ) {
        let ranges = ranges.into_iter().map(|(offset, length)| ByteRange { offset, length });
        let pixels = DeferredPixelData::new(ByteRange::default(), ranges.collect());
        let mut set = image(GRAY, (1, 2), 8, number_of_frames);
        let pixels = Value::DeferredEncapsulated(pixels);
        set.insert(DataElement::new(tags::PIXEL_DATA, Vr::Ob, pixels));
        let mut source = BufReader::with_capacity(16, Cursor::new(source));
        if let Ok(frames) = ImageFrames::open(&set, uid, &CodecRegistry::new(), &mut source) {
            prop_assert_eq!(count(frames.len()), number_of_frames);
            for index in 0..frames.len() {
                let _ = frames.load_compressed(index, &mut source);
            }
        }
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn starts_that_do_not_make_the_number_of_frames_are_an_error() {
    let fragments = [start(1), inner(2), start(3), inner(4), start(5), inner(6)];
    assert_eq!(
        of_jpeg(3, &fragments).unwrap()[1],
        [start(3), inner(4)].concat()
    );
    let starts = |number_of_frames| {
        Err(FrameError::CodestreamStarts {
            fragments: 6,
            starts: 3,
            number_of_frames,
        })
    };
    assert_eq!(of_jpeg(2, &fragments), starts(2), "too many");
    assert_eq!(of_jpeg(4, &fragments), starts(4), "too few");
    assert_eq!(
        of_jpeg(4, &fragments).unwrap_err().to_string(),
        "the Basic Offset Table is empty, and 3 of the 6 fragments begin with the start of a \
         codestream, for 4 frames"
    );
}

// Covers: REQ-CODEC-0004
#[test]
fn a_first_fragment_without_a_start_is_an_error() {
    let error = |starts| FrameError::FirstFragmentNoStart {
        fragments: 4,
        starts,
        number_of_frames: 2,
    };
    // As many as there are frames, and yet not the frames.
    let fragments = [inner(1), start(2), start(3), inner(4)];
    assert_eq!(of_jpeg(2, &fragments), Err(error(2)));
    assert_eq!(
        error(2).to_string(),
        "the Basic Offset Table is empty, and the first of the 4 fragments does not begin with the \
         start of a codestream, as the first of 2 frames has to; 2 of the others do"
    );
    assert_eq!(
        of_jpeg(2, &[inner(1), inner(2), inner(3), inner(4)]),
        Err(error(0))
    );
    // An empty one is no start either.
    assert_eq!(
        of_jpeg(2, &[vec![], start(1), start(2), inner(3)]),
        Err(error(2))
    );
    // The codestreams of JPEG 2000 under a JPEG transfer syntax.
    let soc = SOC.to_vec();
    assert_eq!(
        of_jpeg(2, &[soc.clone(), inner(1), soc, inner(2)]),
        Err(error(0))
    );
}

/// An empty fragment, against the standard, is of the frame before it.
// Covers: REQ-CODEC-0004
#[test]
fn an_empty_fragment_starts_no_frame() {
    let fragments = [start(1), vec![], start(2), vec![], vec![]];
    assert_eq!(of_jpeg(2, &fragments), Ok(vec![start(1), start(2)]));
}

/// What a scan is not for, with nothing read of what was left unread.
// Covers: REQ-CODEC-0004
#[test]
fn nothing_is_read_where_the_starts_are_not_needed() {
    let unsettled = |fragments, number_of_frames| {
        Err(FrameError::Unsettled {
            fragments,
            number_of_frames,
        })
    };
    let three = [start(1), start(2), start(3)];
    for (number_of_frames, uid, expected) in [
        (1, JPEG, Ok(1)),
        (3, JPEG, Ok(3)),
        (4, JPEG, unsettled(3, 4)),
        (2, uids::RLE_LOSSLESS, unsettled(3, 2)),
        (2, uids::JPEG2000MC, unsettled(3, 2)),
        (2, uids::JPEGXL, unsettled(3, 2)),
        (2, PRIVATE, unsettled(3, 2)),
    ] {
        let codecs = CodecRegistry::new();
        let (loaded, unread, _) = both(number_of_frames, &three);
        for set in [&loaded, &unread] {
            for frames in [
                ImageFrames::of(set, uid, &codecs),
                ImageFrames::open(set, uid, &codecs, &mut Untouched),
            ] {
                let found = match frames {
                    Ok(frames) => Ok(frames.len()),
                    Err(ImageFrameError::Frames(error)) => Err(error),
                    Err(error) => panic!("{error}"),
                };
                assert_eq!(found, expected, "{number_of_frames} frames, {uid}");
            }
        }
    }

    // Without a Number of Frames all fragments are one, whatever they begin with.
    let (_, mut unread, _) = both(1, &three);
    unread.remove(tags::NUMBER_OF_FRAMES);
    let frames = ImageFrames::open(&unread, JPEG, &CodecRegistry::new(), &mut Untouched);
    assert_eq!(frames.unwrap().len(), 1);
}

/// The table says where the frames are, and one that contradicts the fragments is not made up for.
// Covers: REQ-CODEC-0004
#[test]
fn an_offset_table_goes_before_the_starts() {
    let codecs = CodecRegistry::new();
    let fragments = vec![start(1), start(2), start(3)];
    let with_table = |table| {
        let set = with_fragments(image(GRAY, (1, 2), 8, 2), table, fragments.clone());
        let frames = ImageFrames::of(&set, JPEG, &codecs)?;
        Ok(frames.compressed(1)?.into_owned())
    };
    let second: Result<_, ImageFrameError> = with_table(vec![0, 14]);
    assert_eq!(second.unwrap(), [start(2), start(3)].concat());
    assert!(matches!(
        with_table(vec![0, 15]),
        Err(ImageFrameError::Frames(FrameError::OffsetTableEntry {
            table: OffsetTable::Basic,
            index: 1,
            offset: 15,
        }))
    ));
}

// Covers: REQ-CODEC-0004
#[test]
fn starts_left_unread_ask_for_open() {
    let (_, unread, mut source) = both(2, &[start(1), inner(2), start(3)]);
    let codecs = CodecRegistry::new();
    let error = ImageFrames::of(&unread, JPEG, &codecs).unwrap_err();
    assert!(matches!(error, ImageFrameError::FragmentStartsUnread));
    assert_eq!(
        error.to_string(),
        "only the starts of the fragments tell the frames apart, and they were left unread; use \
         `ImageFrames::open`, which reads them"
    );
    let frames = ImageFrames::open(&unread, JPEG, &codecs, &mut source).unwrap();
    assert_eq!(frames.len(), 2);

    // A source that ends within what it takes, or before it.
    for kept in [30, 10, 0] {
        let mut short = Cursor::new(source.get_ref()[..kept].to_vec());
        let error = ImageFrames::open(&unread, JPEG, &codecs, &mut short).unwrap_err();
        let ImageFrameError::Read(error) = error else {
            panic!("{error}")
        };
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert!(
            error.to_string().starts_with("the source ends before the "),
            "{error}"
        );
    }
}

/// With a function that gets the first 32 bytes, or all there are.
// Covers: REQ-CODEC-0004
#[test]
fn an_application_adds_the_starts_of_its_own_syntax() {
    let codecs = CodecRegistry::new().with_codestream_start(&format!("{PRIVATE} "), |start| {
        assert!(start.len() <= CodecRegistry::CODESTREAM_START_LEN);
        assert!(
            start.len() == 32 || start.len() < 5,
            "all of a shorter one: {}",
            start.len()
        );
        start.starts_with(b"RUN")
    });
    assert_eq!(CodecRegistry::CODESTREAM_START_LEN, 32);
    let long = [&b"RUN"[..], &[7; 97]].concat();
    let fragments = [
        long.clone(),
        vec![1; 32],
        b"RUN1".to_vec(),
        vec![2; 33],
        vec![],
    ];
    let expected = vec![
        [&long[..], &[1; 32]].concat(),
        [&b"RUN1"[..], &[2; 33]].concat(),
    ];
    let padded = format!("{PRIVATE}\0");
    assert_eq!(frames(2, &fragments, &padded, &codecs), Ok(expected));
    assert!(format!("{codecs:?}").contains("CodestreamStart"));

    // In place of the library's, in this registry alone.
    let own = codecs
        .clone()
        .with_codestream_start(JPEG, |start| start == [1, 2]);
    let fragments = [inner(2), start(1), inner(2)];
    assert_eq!(
        frames(2, &fragments, JPEG, &own),
        Ok(vec![[inner(2), start(1)].concat(), inner(2)])
    );
    assert!(frames(2, &fragments, JPEG, &codecs).is_err());
}

/// A codec that returns the last two bytes of the codestream.
#[derive(Debug)]
struct LastTwo;

impl Decoder for LastTwo {
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        Ok(CodestreamHeader::new())
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let last = codestream[codestream.len() - 2..].to_vec();
        Ok(Decoded::new(last, request.description().clone()))
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn a_decoder_of_an_application_leaves_the_starts_alone() {
    let codecs = CodecRegistry::new().with_decoder(JPEG, LastTwo);
    let (loaded, unread, mut source) = both(2, &[start(1), inner(2), start(3), inner(4)]);
    let loaded = ImageFrames::of(&loaded, JPEG, &codecs).unwrap();
    let unread = ImageFrames::open(&unread, JPEG, &codecs, &mut source).unwrap();
    for (index, expected) in [[1, 2], [1, 4]].iter().enumerate() {
        assert_eq!(loaded.get(index).unwrap().data(), expected);
        assert_eq!(unread.load(index, &mut source).unwrap().data(), expected);
    }
}

/// Counts what is asked of a source.
struct Counting<'c> {
    source: Cursor<Vec<u8>>,
    read: &'c Cell<usize>,
    seeks: &'c Cell<usize>,
}

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.source.read(buf)?;
        self.read.set(self.read.get() + read);
        Ok(read)
    }
}

impl Seek for Counting<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.seeks.set(self.seeks.get() + 1);
        self.source.seek(to)
    }
}

/// Many small fragments behind a buffer are read once, not a buffer for each; and of large ones,
/// without a buffer, 32 bytes each.
// Covers: REQ-CODEC-0004, REQ-PARSE-0006
#[test]
fn a_scan_reads_in_proportion_to_the_input() {
    let (read, seeks) = (Cell::new(0), Cell::new(0));
    let fragments = if cfg!(miri) { 500 } else { 10_000 };
    let mut many = vec![inner(0); fragments];
    many[0] = SOI.to_vec();
    many[fragments / 2] = SOI.to_vec();
    let (_, unread, source) = both(2, &many);
    let len = source.get_ref().len();
    let mut source = BufReader::new(Counting {
        source,
        read: &read,
        seeks: &seeks,
    });
    let frames = ImageFrames::open(&unread, JPEG, &CodecRegistry::new(), &mut source).unwrap();
    assert_eq!(frames.len(), 2);
    assert!(read.get() <= len, "{} of {len} bytes", read.get());
    // Where a buffer ends before the next fragment starts.
    assert!(seeks.get() <= 2 + len / 8192, "{} seeks", seeks.get());

    read.set(0);
    let large = vec![[&SOI[..], &[0; 10_000]].concat(), vec![0; 10_000], start(1)];
    let (_, unread, source) = both(2, &large);
    let mut source = Counting {
        source,
        read: &read,
        seeks: &seeks,
    };
    ImageFrames::open(&unread, JPEG, &CodecRegistry::new(), &mut source).unwrap();
    assert_eq!(read.get(), 32 + 32 + start(1).len());
}

/// Fragments an application puts together, in another order than in the source.
// Covers: REQ-CODEC-0004
#[test]
fn the_fragments_can_be_anywhere_in_the_source() {
    let source = [inner(4), start(3), inner(2), start(1)].concat();
    let range = |offset, length| ByteRange { offset, length };
    let ranges = vec![range(10, 6), range(8, 2), range(2, 6), range(0, 2)];
    let mut set = image(GRAY, (1, 2), 8, 2);
    let pixels = DeferredPixelData::new(ByteRange::default(), ranges);
    let pixels = Value::DeferredEncapsulated(pixels);
    set.insert(DataElement::new(tags::PIXEL_DATA, Vr::Ob, pixels));
    let mut source = BufReader::new(Cursor::new(source));
    let frames = ImageFrames::open(&set, JPEG, &CodecRegistry::new(), &mut source).unwrap();
    let frame = |index| frames.load_compressed(index, &mut source);
    let found: Vec<_> = (0..2).map(frame).map(Result::unwrap).collect();
    assert_eq!(
        found,
        [[start(1), inner(2)].concat(), [start(3), inner(4)].concat()]
    );
}

/// Two numbers are compared, so faults that cancel each other out cannot be told, as [`ImageFrames`]
/// documents: any two of a missing start, an accidental one, and a wrong Number of Frames.
// Covers: REQ-CODEC-0004
#[test]
fn faults_that_cancel_each_other_out_go_undetected() {
    // Two frames, the second without its start, and the first with a thumbnail's at a cut.
    let fragments = [start(1), start(9), inner(2)];
    assert_eq!(
        of_jpeg(2, &fragments),
        Ok(vec![start(1), [start(9), inner(2)].concat()])
    );

    // Three frames, the last without its start, and a Number of Frames of 2: the last two joined.
    let fragments = [start(1), start(2), inner(3)];
    assert_eq!(
        of_jpeg(2, &fragments),
        Ok(vec![start(1), [start(2), inner(3)].concat()])
    );

    // Two frames, the first with a thumbnail's start at a cut, and a Number of Frames of 3: the
    // first split.
    let fragments = [start(1), start(9), start(2), inner(3)];
    assert_eq!(
        of_jpeg(3, &fragments),
        Ok(vec![start(1), start(9), [start(2), inner(3)].concat()])
    );
}

/// A start that is not whole in its fragment is not found.
// Covers: REQ-CODEC-0004
#[test]
fn a_start_that_is_cut_is_an_error() {
    let (cut, rest) = (vec![0xFF, 0xD8], vec![0xFF, 0xDB, 0, 1]);
    let error = of_jpeg(2, &[cut.clone(), rest.clone(), start(2)]);
    let expected = FrameError::FirstFragmentNoStart {
        fragments: 3,
        starts: 1,
        number_of_frames: 2,
    };
    assert_eq!(error, Err(expected));
    let error = of_jpeg(2, &[start(1), cut, rest]);
    let expected = FrameError::CodestreamStarts {
        fragments: 3,
        starts: 1,
        number_of_frames: 2,
    };
    assert_eq!(error, Err(expected));
}

/// `EncapsulatedPixelData` and `DeferredPixelData` do not know the transfer syntax, and stay as
/// they are.
// Covers: REQ-OBJ-0010
#[test]
fn pixel_data_by_itself_does_not_look_for_starts() {
    let layout = dcmkit::object::FrameLayout::new().with_number_of_frames(2);
    let fragments = [start(1), inner(2), start(3)];
    let pixels = EncapsulatedPixelData::new(vec![], fragments);
    let unsettled = FrameError::Unsettled {
        fragments: 3,
        number_of_frames: 2,
    };
    assert_eq!(pixels.frames(&layout), Err(unsettled));
}
