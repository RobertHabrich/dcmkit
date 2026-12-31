//! Proves that streaming through a large data set with values skipped does not allocate in
//! proportion to the value sizes (REQ-PARSE-0005), and that neither does a deferred read from a
//! source (REQ-PARSE-0013); and that a long Specific Character Set value is interpreted once per
//! data set that has it, not once per sequence (REQ-PARSE-0006). And that transcoding an image takes no
//! more memory than its limit allows, and gives an error where there is none (REQ-CODEC-0011). And, with
//! the feature `jpeg2000`, that decoding JPEG 2000 takes no more than its documentation says, however
//! finely the codestream cuts the image (REQ-CODEC-0004).
//! And that a frame that is deflated takes at most twice its length, whatever its stream inflates to
//! (REQ-CODEC-0010).
//!
//! A counting global allocator measures every byte allocated while the token loop runs; the loop
//! must stay far below the size of the values it walks past. The counter is global, so the tests
//! take turns ([`one_at_a_time`]).

// A global allocator can only be written with `unsafe`; it forwards to `System` unchanged.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Cursor;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dcmkit::codecs::{
    CodecError, CodecRegistry, Contradiction, DecodeRequest, Decoder, DeflatedImageFrame,
    DeflatedImageFrameError, ImageFrames, ImageTranscodeError, PixelDescription, Transcoder,
};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{Length, TransferSyntax, deflate};
use dcmkit::object::json::JsonDecoder;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, SpecificCharacterSet};
use dcmkit::parser::{
    ReadOptions, Token, TokenReader, TranscodeError, WriteError, WriteOptions, read_file,
    read_file_from, transcode, write_file,
};

use common::put_element;

/// Wraps the system allocator, totals the bytes handed out, and refuses what [`without_memory`] says.
struct CountingAllocator;

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);
/// The bytes in use, and the most there were.
static IN_USE: AtomicUsize = AtomicUsize::new(0);
static MOST_IN_USE: AtomicUsize = AtomicUsize::new(0);
/// The sizes there is no memory for: from the first to the second.
static REFUSED: [AtomicUsize; 2] = [AtomicUsize::new(usize::MAX), AtomicUsize::new(0)];

fn is_refused(size: usize) -> bool {
    let [from, to] = &REFUSED;
    from.load(Ordering::Relaxed) <= size && size <= to.load(Ordering::Relaxed)
}

fn count_in_use(more: usize) {
    let now = IN_USE.fetch_add(more, Ordering::Relaxed) + more;
    MOST_IN_USE.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: every method forwards to `System` unchanged, or returns null, which says that there is no
// memory; the counters are a side effect only.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if is_refused(layout.size()) {
            return ptr::null_mut();
        }
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        count_in_use(layout.size());
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `ptr` was returned by `System.alloc` with this `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if is_refused(new_size) {
            return ptr::null_mut();
        }
        ALLOCATED.fetch_add(new_size, Ordering::Relaxed);
        // Both may be there while the bytes are copied.
        count_in_use(new_size);
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `ptr` was returned by this allocator with `layout`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// Bytes allocated so far, as seen by this thread.
fn allocated_bytes() -> usize {
    ALLOCATED.load(Ordering::SeqCst)
}

/// Keeps the other tests of this binary, whose allocations the counter would add to the running
/// test's, waiting while it is held. A test that failed elsewhere does not stop the others.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Builds a data set with a few small header elements and `pixel_data_len` bytes of (7FE0,0010).
fn build_large_dataset(pixel_data_len: usize) -> Vec<u8> {
    let elements = [
        (
            tags::SOP_CLASS_UID,
            Vr::Ui,
            uids::CT_IMAGE_STORAGE.as_bytes().to_vec(),
        ),
        (tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
        (tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
        (tags::PIXEL_DATA, Vr::Ow, vec![0x5A; pixel_data_len]),
    ];
    let mut buf = Vec::with_capacity(pixel_data_len + 128);
    for (tag, vr, value) in &elements {
        put_element(
            *tag,
            *vr,
            value,
            TransferSyntax::ExplicitVrLittleEndian,
            &mut buf,
        );
    }
    buf
}

#[test]
fn skipping_values_allocates_nothing_proportional_to_their_size() {
    // Covers: REQ-PARSE-0005
    // 64 MiB; under Miri 64 KiB, still far above the 4 KiB allocation bound.
    const PIXEL_DATA_LEN: usize = if cfg!(miri) {
        64 * 1024
    } else {
        64 * 1024 * 1024
    };
    let _turn = one_at_a_time();
    let bytes = build_large_dataset(PIXEL_DATA_LEN);

    let before = allocated_bytes();
    let mut tokens = TokenReader::new(&bytes, TransferSyntax::ExplicitVrLittleEndian);
    let mut count = 0_usize;
    let mut pixel_data_length = None;
    while let Some(token) = tokens.next_token().expect("token") {
        count += 1;
        if let Token::Element { header, .. } = token
            && header.tag == tags::PIXEL_DATA
        {
            pixel_data_length = header.length.defined();
        }
        tokens.skip_value().expect("skips");
    }
    let allocated_during = allocated_bytes() - before;

    assert_eq!(count, 4);
    assert_eq!(
        pixel_data_length,
        Some(u32::try_from(PIXEL_DATA_LEN).expect("fits"))
    );
    assert!(
        allocated_during < 4096,
        "walking {PIXEL_DATA_LEN} bytes of values allocated {allocated_during} bytes"
    );
}

#[test]
fn reading_values_borrows_instead_of_copying() {
    // Covers: REQ-PARSE-0005
    // 16 MiB; under Miri 16 KiB, still far above the 4 KiB allocation bound.
    const PIXEL_DATA_LEN: usize = if cfg!(miri) {
        16 * 1024
    } else {
        16 * 1024 * 1024
    };
    let _turn = one_at_a_time();
    let bytes = build_large_dataset(PIXEL_DATA_LEN);

    let before = allocated_bytes();
    let mut tokens = TokenReader::new(&bytes, TransferSyntax::ExplicitVrLittleEndian);
    let mut total_value_bytes = 0_usize;
    while let Some(Token::Element { header, .. }) = tokens.next_token().expect("token") {
        let value = tokens.read_value().expect("value");
        assert_eq!(
            header.length,
            Length::Defined(u32::try_from(value.len()).expect("fits"))
        );
        total_value_bytes += value.len();
    }
    let allocated_during = allocated_bytes() - before;

    assert!(total_value_bytes > PIXEL_DATA_LEN);
    assert!(
        allocated_during < 4096,
        "borrowing {total_value_bytes} bytes of values allocated {allocated_during} bytes"
    );
}

/// `dataset` as an Explicit VR Little Endian Part-10 file.
fn part10_file(dataset: &[u8]) -> Vec<u8> {
    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    let mut group = Vec::new();
    let uid = uids::EXPLICIT_VR_LITTLE_ENDIAN.as_bytes();
    put_element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid, explicit, &mut group);
    let mut out = vec![0; 128];
    out.extend_from_slice(b"DICM");
    let length = u32::try_from(group.len()).expect("fits").to_le_bytes();
    let tag = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    put_element(tag, Vr::Ul, &length, explicit, &mut out);
    out.extend_from_slice(&group);
    out.extend_from_slice(dataset);
    out
}

#[test]
fn a_deferred_read_allocates_nothing_proportional_to_the_values() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0006
    let _turn = one_at_a_time();
    let len = if cfg!(miri) {
        256 * 1024
    } else {
        64 * 1024 * 1024
    };
    let bytes = part10_file(&build_large_dataset(len));
    let options = ReadOptions::new().with_defer_values_above(1024);

    let mut source = Cursor::new(&bytes);
    let before = allocated_bytes();
    let read = read_file_from(&mut source, options).expect("reads");
    let during = allocated_bytes() - before;
    assert_eq!(read.dataset.len(), 4);
    assert!(during < 64 * 1024, "reading allocated {during} bytes");
}

#[test]
fn a_hostile_length_read_from_a_source_allocates_nothing_for_it() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0006
    let _turn = one_at_a_time();
    let mut hostile = Vec::new();
    hostile.extend_from_slice(&tags::PIXEL_DATA.group.to_le_bytes());
    hostile.extend_from_slice(&tags::PIXEL_DATA.element.to_le_bytes());
    hostile.extend_from_slice(b"OW\0\0");
    hostile.extend_from_slice(&0xFFFF_FFFE_u32.to_le_bytes());
    let bytes = part10_file(&hostile);
    for options in [
        ReadOptions::new(),
        ReadOptions::new().with_defer_values_above(1024),
    ] {
        let mut source = Cursor::new(&bytes);
        let before = allocated_bytes();
        let read = read_file_from(&mut source, options);
        let during = allocated_bytes() - before;
        assert!(read.is_err());
        assert!(during < 64 * 1024, "failing allocated {during} bytes");
    }
}

/// How many sequences the tests of a long Specific Character Set value put after it.
const SEQUENCES: u16 = if cfg!(miri) { 50 } else { 2000 };

/// A Specific Character Set (0008,0005) value of delimiters alone, ten for each sequence.
fn long_character_set() -> Vec<u8> {
    vec![b'\\'; usize::from(SEQUENCES) * 10]
}

/// The private sequences after it, in group 0009.
fn private_sequences() -> impl Iterator<Item = Tag> {
    (0..SEQUENCES).map(|index| Tag::new(0x0009, 0x1000 + index))
}

/// The header of an Explicit VR Little Endian element of a VR with a 32-bit length.
fn put_header(out: &mut Vec<u8>, tag: Tag, vr: [u8; 2], length: usize) {
    out.extend_from_slice(&tag.group.to_le_bytes());
    out.extend_from_slice(&tag.element.to_le_bytes());
    out.extend_from_slice(&vr);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&u32::try_from(length).expect("fits").to_le_bytes());
}

/// A data set of the long (0008,0005), under VR UT, whose length is 32-bit, and empty sequences.
fn long_character_set_and_sequences() -> Vec<u8> {
    let value = long_character_set();
    let mut out = Vec::new();
    put_header(&mut out, tags::SPECIFIC_CHARACTER_SET, *b"UT", value.len());
    out.extend_from_slice(&value);
    for tag in private_sequences() {
        put_header(&mut out, tag, *b"SQ", 0);
    }
    out
}

/// Asserts that `run` allocates what interpreting the long value a few times does, with room for
/// the elements themselves. Each interpretation splits the value, which allocates a slice per
/// delimiter, so one per sequence would allocate far more than that.
fn assert_interprets_a_few_times<T>(what: &str, run: impl FnOnce() -> T) -> T {
    let value = long_character_set();
    let before = allocated_bytes();
    let set = SpecificCharacterSet::from_value(&value);
    let once = allocated_bytes() - before;
    assert_eq!(set, SpecificCharacterSet::Default);
    assert!(once >= value.len() * size_of::<&[u8]>(), "splitting counts");

    let before = allocated_bytes();
    let result = run();
    let during = allocated_bytes() - before;
    assert!(
        during < 8 * once,
        "{what} allocated {during} bytes, interpreting the value once {once}"
    );
    result
}

#[test]
fn reading_interprets_a_long_character_set_once_not_per_sequence() {
    // Covers: REQ-PARSE-0006
    let _turn = one_at_a_time();
    let flat = long_character_set_and_sequences();
    // The same data set as the item of a sequence, which has the value of its own.
    let mut nested = Vec::new();
    put_header(
        &mut nested,
        tags::REFERENCED_IMAGE_SEQUENCE,
        *b"SQ",
        flat.len() + 8,
    );
    nested.extend_from_slice(&tags::ITEM.group.to_le_bytes());
    nested.extend_from_slice(&tags::ITEM.element.to_le_bytes());
    nested.extend_from_slice(&u32::try_from(flat.len()).expect("fits").to_le_bytes());
    nested.extend_from_slice(&flat);

    let elements = usize::from(SEQUENCES) + 1;
    let file = part10_file(&flat);
    let read = assert_interprets_a_few_times("reading", || read_file(&file).expect("reads"));
    assert_eq!(read.dataset.len(), elements);

    let file = part10_file(&nested);
    let read =
        assert_interprets_a_few_times("reading an item", || read_file(&file).expect("reads"));
    let item = read.dataset.item(tags::REFERENCED_IMAGE_SEQUENCE, 0);
    assert_eq!(item.map(Dataset::len), Some(elements));
}

#[test]
fn building_and_decoding_json_interpret_a_long_character_set_once_not_per_sequence() {
    // Covers: REQ-PARSE-0006
    use std::fmt::Write as _;

    let _turn = one_at_a_time();
    let elements = usize::from(SEQUENCES) + 1;
    let value = long_character_set();

    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Ut,
        &value[..],
    ));
    assert_interprets_a_few_times("inserting sequences", || {
        for tag in private_sequences() {
            set.insert(DataElement::sequence(tag, Vec::new()));
        }
    });
    assert_eq!(set.len(), elements);
    assert_interprets_a_few_times("adding items", || {
        for tag in private_sequences() {
            set.push_item(tag, Dataset::new()).expect("a sequence");
        }
    });

    // In JSON a backslash is written as two.
    let mut json = format!(
        r#"{{"00080005":{{"vr":"UT","Value":["{}"]}}"#,
        r"\\".repeat(value.len())
    );
    for tag in private_sequences() {
        write!(
            json,
            r#","{:04X}{:04X}":{{"vr":"SQ","Value":[{{}}]}}"#,
            tag.group, tag.element
        )
        .expect("writes");
    }
    json.push('}');
    let decoded = assert_interprets_a_few_times("decoding JSON", || {
        JsonDecoder::new().dataset(&json).expect("decodes")
    });
    assert_eq!(decoded, set);
}

const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const RLE: TransferSyntax = TransferSyntax::Encapsulated {
    uid: uids::RLE_LOSSLESS,
};
const UNCOMPRESSED: TransferSyntax = TransferSyntax::Encapsulated {
    uid: uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
};

/// What takes a little memory for a data set whatever its size.
const LITTLE: usize = 32 * 1024;

/// The most bytes in use at once while `run` runs, beside those that were before.
fn most_in_use<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let before = IN_USE.load(Ordering::SeqCst);
    MOST_IN_USE.store(before, Ordering::SeqCst);
    let result = run();
    (result, MOST_IN_USE.load(Ordering::SeqCst) - before)
}

/// Runs `run` with no memory for `from` to `to` bytes in one piece.
fn without_memory<T>(from: usize, to: usize, run: impl FnOnce() -> T) -> T {
    REFUSED[0].store(from, Ordering::SeqCst);
    REFUSED[1].store(to, Ordering::SeqCst);
    let result = run();
    REFUSED[0].store(usize::MAX, Ordering::SeqCst);
    REFUSED[1].store(0, Ordering::SeqCst);
    result
}

/// An image of `frames` frames of one pixel with one bit, so that a byte has eight of them.
fn tiny_frames(frames: usize) -> DicomFile<'static> {
    let mut dataset = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, 1),
        (tags::COLUMNS, 1),
        (tags::BITS_ALLOCATED, 1),
        (tags::BITS_STORED, 1),
        (tags::HIGH_BIT, 0),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        dataset.set_u16s(tag, &[value]).unwrap();
    }
    for (tag, value) in [
        (tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2"),
        (tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
        (tags::SOP_INSTANCE_UID, "1.2.3.4"),
        (tags::NUMBER_OF_FRAMES, &frames.to_string()),
    ] {
        let vr = match tag {
            tags::NUMBER_OF_FRAMES => Vr::Is,
            tags::PHOTOMETRIC_INTERPRETATION => Vr::Cs,
            _ => Vr::Ui,
        };
        dataset.insert(DataElement::bytes(tag, vr, value.as_bytes().to_vec()));
    }
    let pixels = vec![0x5A; frames.div_ceil(8).next_multiple_of(2)];
    dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, pixels));
    let mut meta = Dataset::new();
    meta.set_str(tags::TRANSFER_SYNTAX_UID, EXPLICIT.uid())
        .unwrap();
    DicomFile::new(FileMeta::new(meta), dataset)
}

// Covers: REQ-CODEC-0011
#[test]
fn transcoding_tiny_frames_takes_no_more_than_twice_the_limit() {
    let frames = if cfg!(miri) { 600 } else { 60_000 };
    let little = if cfg!(miri) { LITTLE } else { 2 * LITTLE };
    let _turn = one_at_a_time();
    let native = tiny_frames(frames);
    let rle = Transcoder::default().transcode(&native, RLE).unwrap().bytes;
    let rle = read_file(&rle).unwrap();
    // Where the frames of the source are is not made for the result.
    let codecs = CodecRegistry::new();
    let places = |file: &DicomFile<'_>| {
        let uid = file.meta.transfer_syntax().unwrap().uid();
        let (frames, most) = most_in_use(|| ImageFrames::of(&file.dataset, uid, &codecs));
        frames.unwrap();
        most
    };

    for (from, to) in [
        (&native, RLE),
        (&native, UNCOMPRESSED),
        (&rle, UNCOMPRESSED),
    ] {
        // From what is refused to what is enough: the least that is enough has the most in use for it.
        let beside = little + places(from);
        // Under Miri, from just below what is enough.
        let mut limit = if cfg!(miri) { 64 * frames } else { frames };
        let mut results = 0;
        while results < if cfg!(miri) { 1 } else { 2 } {
            let transcoder = Transcoder::default().with_max_pixel_data_len(limit as u64);
            let (result, most) = most_in_use(|| transcoder.transcode(from, to));
            assert!(
                most <= 2 * limit + beside,
                "{to:?}: {most} bytes in use with a limit of {limit}"
            );
            match result {
                Ok(_) => results += 1,
                Err(error) => assert!(
                    matches!(error, ImageTranscodeError::TooLarge { .. }),
                    "{error}"
                ),
            }
            limit += limit / 8;
        }
    }

    // And to native, which has nothing for each frame but its bit.
    let limit = frames.div_ceil(8).next_multiple_of(2);
    let transcoder = Transcoder::default().with_max_pixel_data_len(limit as u64);
    let (result, most) = most_in_use(|| transcoder.transcode(&rle, EXPLICIT));
    result.unwrap();
    assert!(most <= 2 * limit + little + places(&rle), "{most} bytes");
}

// Covers: REQ-CODEC-0011
#[test]
fn a_lack_of_memory_for_the_frames_of_an_image_is_an_error() {
    // No other allocation has one of the sizes below.
    const FRAMES: usize = if cfg!(miri) { 331 } else { 1000 };
    let _turn = one_at_a_time();
    let native = tiny_frames(FRAMES);
    let transcode = || Transcoder::default().transcode(&native, RLE);
    // The offset table, the lengths of the frames and the fragments.
    for entry in [4, 8, 24] {
        let size = entry * FRAMES;
        let error = without_memory(size, size, transcode).unwrap_err();
        let ImageTranscodeError::OutOfMemory { needed, .. } = error else {
            panic!("{entry}: {error}");
        };
        assert_eq!(needed, size as u64);
    }
    // The result, which has at least the 66 bytes of each fragment.
    let error = without_memory(66 * FRAMES, usize::MAX, transcode).unwrap_err();
    assert!(
        matches!(
            error,
            ImageTranscodeError::Write(TranscodeError::Write(WriteError::OutOfMemory { .. }))
        ),
        "{error}"
    );
    assert!(transcode().is_ok());
}

// Covers: REQ-CODEC-0011
#[test]
fn a_lack_of_memory_for_a_file_is_an_error() {
    let _turn = one_at_a_time();
    let mut file = tiny_frames(1);
    let value = vec![0; 64 * 1024];
    let len = value.len();
    file.dataset
        .insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, value));
    let options = WriteOptions::new();
    for syntax in [EXPLICIT, TransferSyntax::DeflatedExplicitVrLittleEndian] {
        let written = without_memory(len, usize::MAX, || write_file(&file, syntax, options));
        let Err(WriteError::OutOfMemory { needed }) = written else {
            panic!("{syntax:?}: {written:?}");
        };
        assert!(needed > len as u64);
        let converted = without_memory(len, usize::MAX, || transcode(&file, syntax, options));
        assert!(matches!(
            converted,
            Err(TranscodeError::Write(WriteError::OutOfMemory { .. }))
        ));
    }
    assert!(write_file(&file, EXPLICIT, options).is_ok());
}

/// The most that decoding a deflated frame takes beside the frame.
const INFLATER: usize = 48 * 1024;

/// The frame of `rows` by `rows` pixels of 8 bits that `codec` makes of `stream`, and the most memory
/// that took.
fn deflated_frame(
    codec: DeflatedImageFrame,
    rows: u16,
    stream: &[u8],
) -> (Result<Vec<Contradiction>, CodecError>, usize) {
    let mut image = tiny_frames(1).dataset;
    for (tag, value) in [
        (tags::ROWS, rows),
        (tags::COLUMNS, rows),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
    ] {
        image.set_u16s(tag, &[value]).unwrap();
    }
    let description = PixelDescription::of(&image).unwrap();
    let request = DecodeRequest::new(&description, uids::DEFLATED_IMAGE_FRAME_COMPRESSION);
    let (decoded, most) = most_in_use(|| codec.decode(stream, &request));
    (
        decoded.map(|decoded| decoded.contradictions().to_vec()),
        most,
    )
}

// Covers: REQ-CODEC-0010
#[test]
fn a_deflate_bomb_takes_at_most_twice_the_frame() {
    // Zeros, which deflate a thousandfold; fewer under Miri.
    const BOMB: usize = if cfg!(miri) {
        256 * 1024
    } else {
        64 * 1024 * 1024
    };
    let _turn = one_at_a_time();
    let bomb = deflate(&vec![0; BOMB]);
    assert!(bomb.len() < BOMB / 500);
    let filling = DeflatedImageFrame::new().with_missing_filled(true);
    for codec in [DeflatedImageFrame::new(), filling] {
        for rows in [1_u16, 100, 255] {
            let (result, most) = deflated_frame(codec, rows, &bomb);
            let Err(CodecError::Malformed(detail)) = result else {
                panic!("{result:?}")
            };
            let needed = u64::from(rows) * u64::from(rows);
            assert_eq!(
                detail.downcast_ref(),
                Some(&DeflatedImageFrameError::TooLong { needed })
            );
            let frame = usize::from(rows) * usize::from(rows);
            let bound = 2 * frame + INFLATER;
            assert!(most <= bound, "{most} bytes for a frame of {frame}");
        }
    }
}

// Covers: REQ-CODEC-0010
#[test]
fn a_frame_takes_memory_for_what_its_stream_gives_unless_it_is_filled() {
    // 256 MiB is the default limit of a frame; this has 36 MiB, and 250 KB under Miri.
    let rows = if cfg!(miri) { 500 } else { 6000_u16 };
    let frame = usize::from(rows) * usize::from(rows);
    let _turn = one_at_a_time();
    let short = deflate(&[7; 100]);
    for stream in [&short[..], &short[..4], &[]] {
        let (result, most) = deflated_frame(DeflatedImageFrame::new(), rows, stream);
        assert!(
            matches!(result, Err(CodecError::Malformed(_))),
            "{result:?}"
        );
        assert!(most <= INFLATER, "{most} bytes for {}", stream.len());

        let filling = DeflatedImageFrame::new().with_missing_filled(true);
        let (result, most) = deflated_frame(filling, rows, stream);
        assert!(matches!(
            result.unwrap()[..],
            [Contradiction::Missing { len }] if len >= u64::try_from(frame - 100).unwrap()
        ));
        assert!(
            (frame..=frame + INFLATER).contains(&most),
            "{most} bytes for a frame of {frame}"
        );
    }
}

// Covers: REQ-CODEC-0010
#[test]
fn a_frame_whose_buffer_grows_takes_at_most_twice_its_length() {
    // The buffer starts with 4 times the codestream, 4096 bytes at least, and doubles. A frame of 513
    // by 513 is a little longer than 4096 * 64, so its last step has nearly the whole frame twice.
    let all_rows: &[u16] = if cfg!(miri) { &[513] } else { &[513, 2000] };
    let _turn = one_at_a_time();
    for &rows in all_rows {
        let frame = usize::from(rows) * usize::from(rows);
        let stream = deflate(&vec![0; frame]);
        assert!(
            4 * stream.len() < frame,
            "it starts with less than it needs"
        );
        // The step before the last one has at least half of the frame.
        let least = if rows == 513 {
            frame / 10 * 19
        } else {
            frame / 2 * 3
        };
        let bounds = least..=2 * frame + INFLATER;

        let (result, most) = deflated_frame(DeflatedImageFrame::new(), rows, &stream);
        assert_eq!(result.unwrap(), []);
        assert!(
            bounds.contains(&most),
            "{most} bytes for a frame of {frame}"
        );

        // Cut a little before its end. With 513 rows, what is left has room in 4096 * 64 bytes, so
        // the filling takes the last step.
        let filling = DeflatedImageFrame::new().with_missing_filled(true);
        let (result, most) = deflated_frame(filling, rows, &stream[..stream.len() - 8]);
        let found = result.unwrap();
        let [Contradiction::Missing { len }] = found[..] else {
            panic!("{found:?}")
        };
        if rows == 513 {
            let given = frame - usize::try_from(len).unwrap();
            assert!((4096 * 32 + 1..4096 * 64).contains(&given), "{given}");
        }
        assert!(
            bounds.contains(&most),
            "{most} bytes, {len} filled, for {frame}"
        );
    }
}

#[cfg(feature = "jpeg2000")]
mod jpeg2000 {
    use dcmkit::codecs::{
        CodecError, DecodeLimits, DecodeRequest, Decoder, Jpeg2000Decoder, Jpeg2000Error,
        PixelDescription,
    };

    use super::common::jpeg2000::{Coding, Cut};
    use super::{Dataset, most_in_use, one_at_a_time, tags, uids};

    const MIB: usize = 1024 * 1024;
    const PLAIN: Coding = Coding {
        layers: 1,
        levels: 0,
        block: 4,
        modes: 0,
        precinct: None,
    };

    fn description(cut: &Cut) -> PixelDescription {
        let number = |number: u32| u16::try_from(number).unwrap();
        let mut set = Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, cut.components),
            (tags::PLANAR_CONFIGURATION, 0),
            (tags::ROWS, number(cut.size[1])),
            (tags::COLUMNS, number(cut.size[0])),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            set.set_u16s(tag, &[value]).unwrap();
        }
        let term = if cut.components == 1 {
            "MONOCHROME2"
        } else {
            "SPECTRUM"
        };
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
        PixelDescription::of(&set).unwrap()
    }

    /// What becomes of the image that `cut` cuts, and the most bytes in use for it, with a limit of
    /// `max_frame_len`.
    fn decode(
        cut: &Cut,
        codestream: &[u8],
        max_frame_len: usize,
    ) -> (Result<(), CodecError>, usize) {
        let description = description(cut);
        let limits = DecodeLimits::new().with_max_frame_len(max_frame_len);
        let request = DecodeRequest::new(&description, uids::JPEG2000).with_limits(limits);
        let (result, most) = most_in_use(|| Jpeg2000Decoder::new().decode(codestream, &request));
        let result = result.map(|decoded| {
            assert!(decoded.data().iter().all(|sample| *sample == 128));
        });
        (result, most)
    }

    fn frame_len(cut: &Cut) -> usize {
        usize::try_from(cut.size[0] * cut.size[1]).unwrap() * usize::from(cut.components)
    }

    /// Images cut in every way that takes memory, each beyond what the samples take by themselves.
    #[expect(clippy::too_many_lines, reason = "a table of images")]
    fn cuts() -> Vec<(&'static str, Cut)> {
        let cut = |width, height, coding, data_len| Cut {
            coding,
            data_len,
            ..Cut::new(width, height)
        };
        let tiled = |side, tile, components, data_len| Cut {
            tile: [tile; 2],
            components,
            data_len,
            ..Cut::new(side, side)
        };
        vec![
            (
                "one tile",
                cut(1024, 1024, Coding { levels: 5, ..PLAIN }, 6),
            ),
            (
                "small blocks",
                cut(
                    512,
                    512,
                    Coding {
                        block: 0,
                        levels: 2,
                        ..PLAIN
                    },
                    3,
                ),
            ),
            ("small blocks in tiles", {
                let coding = Coding { block: 0, ..PLAIN };
                Cut {
                    coding,
                    ..tiled(512, 200, 1, 1)
                }
            }),
            ("blocks in precincts", {
                cut(
                    512,
                    512,
                    Coding {
                        precinct: Some(3),
                        levels: 1,
                        ..PLAIN
                    },
                    5120,
                )
            }),
            ("small precincts", {
                cut(
                    256,
                    256,
                    Coding {
                        precinct: Some(1),
                        levels: 1,
                        ..PLAIN
                    },
                    20_480,
                )
            }),
            (
                "the smallest precincts",
                cut(
                    128,
                    128,
                    Coding {
                        precinct: Some(0),
                        ..PLAIN
                    },
                    16384,
                ),
            ),
            ("layers", {
                let coding = Coding {
                    layers: 3000,
                    precinct: Some(5),
                    levels: 3,
                    ..PLAIN
                };
                cut(256, 256, coding, 340 * 3000)
            }),
            (
                "most layers",
                cut(
                    16,
                    16,
                    Coding {
                        layers: 65535,
                        ..PLAIN
                    },
                    65535,
                ),
            ),
            ("most levels", {
                cut(
                    64,
                    64,
                    Coding {
                        precinct: Some(1),
                        levels: 32,
                        ..PLAIN
                    },
                    4096,
                )
            }),
            ("tiles", tiled(128, 2, 1, 1)),
            ("tiles of components", tiled(64, 2, 4, 4)),
            ("components", tiled(8, 8, 2000, 2000)),
            (
                "two large tiles",
                Cut {
                    tile: [1000, 1024],
                    ..Cut::new(1024, 1024)
                },
            ),
            ("off the grid", {
                let coding = Coding {
                    precinct: Some(4),
                    levels: 3,
                    block: 1,
                    ..PLAIN
                };
                Cut {
                    start: [13, 77],
                    tile: [60, 60],
                    first_tile: [5, 20],
                    ..cut(300, 200, coding, 200)
                }
            }),
        ]
    }

    /// Decodes with one limit after the other until one is enough, from the least that the frame keeps, and
    /// gives how many were not. With each, no more is in use than 8 times the limit and 1 MiB, and the frame.
    fn refused(name: &str, cut: &Cut, codestream: &[u8]) -> usize {
        let frame = frame_len(cut);
        // What the errors and the result take.
        let beside = frame + 1024;
        for refused in 0.. {
            let max_frame_len = frame << refused;
            let (result, most) = decode(cut, codestream, max_frame_len);
            let permitted = 8 * max_frame_len + MIB;
            assert!(
                most <= permitted + beside,
                "{name}: {most} bytes in use, {permitted} permitted and {beside} beside"
            );
            match result {
                Ok(()) => return refused,
                Err(CodecError::FrameTooLarge { needed, limit }) => {
                    assert_eq!(limit, u64::try_from(permitted).unwrap(), "{name}");
                    assert!(needed > limit, "{name}");
                }
                Err(error) => panic!("{name}: {error}"),
            }
        }
        unreachable!("a limit is enough")
    }

    /// Whatever becomes of an image, decoding stays within the limit. One that the frame just keeps is enough
    /// for an image cut as is usual.
    // Covers: REQ-CODEC-0004
    #[test]
    fn the_limit_covers_what_is_allocated() {
        if cfg!(miri) {
            return;
        }
        let _turn = one_at_a_time();
        for (name, cut) in cuts() {
            let refused = refused(name, &cut, &cut.codestream());
            let usual = ["one tile", "two large tiles", "off the grid"].contains(&name);
            assert!(refused == 0 || !usual, "{name}: refused {refused} times");
            assert!(refused < 6, "{name}: refused {refused} times");
        }
    }

    /// The limit covers what is kept of the headers, those of the tiles and of the tile-parts: a few bytes in
    /// one can take far more than they are.
    // Covers: REQ-CODEC-0004
    #[test]
    fn the_limit_covers_the_headers() {
        use super::common::jpeg2000::{segment, tile_part};
        let _turn = one_at_a_time();
        let tiled = |side: [u32; 2], tile| Cut {
            tile: [tile; 2],
            ..Cut::new(side[0], side[1])
        };
        // As many tiles as there can be.
        let most = if cfg!(miri) {
            tiled([3, 2], 1)
        } else {
            tiled([255, 257], 1)
        };
        let some = if cfg!(miri) { 2 } else { 16 };
        let some = tiled([4 * some, 4 * some], 4);
        // The steps, the progressions and the tile-parts.
        let [steps, progressions, tile_parts] = if cfg!(miri) {
            [100, 20, 3]
        } else {
            [32_000, 9000, 200]
        };
        let long = [&[0x42][..], &[0x48, 0].repeat(steps)].concat();
        let long = segment(0x5C, &long);
        let progression = [0, 0, 0, 1, 1, 1, 0];
        // With the number of the tile-parts of each tile, and whether the least limit is too low.
        for (name, cut, header, parts, is_much) in [
            ("no headers", &most, vec![], 1, true),
            ("COD", &most, PLAIN.segment(), 1, true),
            ("COC", &most, PLAIN.of_component(0), 1, true),
            ("QCD", &most, segment(0x5C, &[0x40, 0x40]), 1, true),
            ("QCC", &most, segment(0x5D, &[0, 0x40, 0x40]), 1, true),
            ("POC", &most, segment(0x5F, &progression), 1, true),
            ("RGN", &most, segment(0x5E, &[0, 0, 5]), 1, true),
            // Its steps stay where they are.
            ("a long QCD", &some, long, 1, false),
            (
                "a long POC",
                &some,
                segment(0x5F, &progression.repeat(progressions)),
                1,
                true,
            ),
            (
                "POC in tile-parts",
                &some,
                segment(0x5F, &progression),
                tile_parts,
                true,
            ),
        ] {
            let mut codestream = cut.main_header();
            let parts = u8::try_from(parts).unwrap();
            for part in 0..parts {
                for tile in 0..cut.tiles() {
                    let tile = tile.try_into().unwrap();
                    let data = &[0][..usize::from(part == 0)];
                    codestream.extend(tile_part(tile, (part, parts), &header, data));
                }
            }
            codestream.extend([0xFF, 0xD9]);
            let refused = refused(name, cut, &codestream);
            assert!(
                cfg!(miri) || is_much == (refused > 0),
                "{name}: refused {refused} times"
            );
            assert!(refused < 12, "{name}: refused {refused} times");
        }
    }

    /// The limit covers what is kept of packet headers that are apart from the packets: where each piece is,
    /// which is more than its bytes, and those of a tile put together.
    // Covers: REQ-CODEC-0004
    #[test]
    fn the_limit_covers_packet_headers_that_are_apart() {
        use super::common::jpeg2000::{segment, tile_part};
        let _turn = one_at_a_time();
        let segments = |marker, count: u16, content: &[u8]| {
            let segments = (0..count).map(|index| {
                let index = u8::try_from(index).unwrap();
                segment(marker, &[&[index], content].concat())
            });
            segments.collect::<Vec<_>>().concat()
        };
        let (many, tile_parts, long) = if cfg!(miri) {
            (4, 3, 100)
        } else {
            (256, 254, 60_000)
        };
        let cut = Cut::new(8, 8);
        // The one packet has its header in the last tile-part.
        let empty = segments(0x61, many, &[]);
        let parts = (0..tile_parts).map(|part| tile_part(0, (part, 0), &empty, &[]));
        let last = tile_part(0, (tile_parts, 0), &segment(0x61, &[0, 0]), &[]);
        let pieces = [cut.main_header(), parts.collect::<Vec<_>>().concat(), last].concat();
        let refused_pieces = refused("pieces", &cut, &[&pieces[..], &[0xFF, 0xD9]].concat());
        assert!(
            cfg!(miri) || (1..18).contains(&refused_pieces),
            "refused {refused_pieces} times"
        );
        // One piece for each tile, all of them in the main header.
        let tiled = Cut {
            tile: [1; 2],
            ..if cfg!(miri) {
                Cut::new(3, 2)
            } else {
                Cut::new(255, 257)
            }
        };
        let entries = [0, 0, 0, 1, 0].repeat(usize::try_from(tiled.tiles()).unwrap());
        let main = (0..).zip(entries.chunks(long));
        let main = main.map(|(at, bytes)| segment(0x60, &[&[at], bytes].concat()));
        let parts =
            (0..tiled.tiles()).map(|tile| tile_part(tile.try_into().unwrap(), (0, 1), &[], &[]));
        let stream = [
            tiled.main_header(),
            main.collect::<Vec<_>>().concat(),
            parts.collect::<Vec<_>>().concat(),
            vec![0xFF, 0xD9],
        ]
        .concat();
        let refused_tiles = refused("tiles", &tiled, &stream);
        assert!(refused_tiles < 12, "refused {refused_tiles} times");

        // Far more than the packet has, which is seen once they are together.
        let own = segments(0x61, many, &vec![0; long]);
        let stream = [
            &cut.main_header()[..],
            &tile_part(0, (0, 1), &own, &[]),
            &[0xFF, 0xD9],
        ]
        .concat();
        for max_frame_len in [64, 4 * MIB] {
            let (result, most) = decode(&cut, &stream, max_frame_len);
            let is_right = match result.unwrap_err() {
                CodecError::FrameTooLarge { .. } => !cfg!(miri) && max_frame_len == 64,
                CodecError::Malformed(_) => cfg!(miri) || max_frame_len > 64,
                _ => false,
            };
            assert!(is_right, "with a limit of {max_frame_len}");
            assert!(
                most <= 8 * max_frame_len + MIB + 1024,
                "{most} bytes in use"
            );
        }
    }

    /// A second segment for a component is an error where it is, and no more are kept, not even for the header
    /// alone, which has no limit.
    // Covers: REQ-CODEC-0004
    #[test]
    fn segments_for_a_component_are_kept_once() {
        use super::common::jpeg2000::{segment, tile_part};
        let _turn = one_at_a_time();
        let many = if cfg!(miri) { 100 } else { 150_000 };
        let cut = Cut {
            components: 3,
            data_len: 3,
            ..Cut::new(8, 8)
        };
        let of = |marker, component| {
            if marker == 0x53 {
                PLAIN.of_component(component)
            } else if marker == 0x5E {
                segment(marker, &[component, 0, 200])
            } else {
                segment(marker, &[component, 0x40, 0x40])
            }
        };
        for marker in [0x53, 0x5D, 0x5E] {
            let one = of(marker, 0);
            let own = [one.clone(), of(marker, 1), of(marker, 1).repeat(many)].concat();
            // In the main header, and in that of the tile, which `header` does not read.
            let main = Cut {
                more: vec![own.clone()],
                ..cut.clone()
            };
            let in_tile = [
                &cut.main_header()[..],
                &tile_part(0, (0, 1), &own, &[0; 3]),
                &[0xFF, 0xD9],
            ]
            .concat();
            for (codestream, in_main) in [(main.codestream(), true), (in_tile, false)] {
                let first = cut.main_header().len() + if in_main { 0 } else { 12 };
                let second = Jpeg2000Error::UnexpectedMarker {
                    marker,
                    offset: u64::try_from(first + 2 * one.len()).unwrap(),
                };
                let is_second = |error: &CodecError| {
                    let CodecError::Malformed(detail) = error else {
                        return false;
                    };
                    detail.downcast_ref() == Some(&second)
                };
                let (result, most) = decode(&cut, &codestream, 192);
                assert!(result.as_ref().is_err_and(is_second), "{result:?}");
                assert!(most < 4096, "{most} bytes in use");
                let (header, most) = most_in_use(|| Jpeg2000Decoder::new().header(&codestream));
                assert_eq!(header.as_ref().is_err_and(is_second), in_main, "{header:?}");
                assert!(most < 4096, "{most} bytes in use");
            }
        }
    }

    /// A code block with far more data than its samples take. They are decoded from where they are, but for
    /// those of a segment in several packets, which are put together within the limit.
    // Covers: REQ-CODEC-0004
    #[test]
    fn the_limit_covers_the_data_of_a_code_block() {
        use super::common::jpeg2000::tile_part;
        let _turn = one_at_a_time();
        let len = if cfg!(miri) { 2000 } else { 1_000_000 };
        for layers in [1, 2] {
            let coding = Coding { layers, ..PLAIN };
            let cut = Cut {
                coding,
                ..Cut::new(8, 8)
            };
            let data: Vec<u8> = (0..layers)
                .flat_map(|layer| {
                    // It has data, of the code block; at first, no bit plane of it is 0; one coding pass; and
                    // from there on a length of 20 bits.
                    let bits = if layer == 0 {
                        format!("1110{}0{len:020b}", "1".repeat(17))
                    } else {
                        format!("1100{len:020b}")
                    };
                    [packed(&bits), vec![0x5A; len]].concat()
                })
                .collect();
            let codestream = [
                &cut.main_header()[..],
                &tile_part(0, (0, 1), &[], &data),
                &[0xFF, 0xD9],
            ]
            .concat();
            for max_frame_len in [64, MIB] {
                let description = description(&cut);
                let limits = DecodeLimits::new().with_max_frame_len(max_frame_len);
                let request = DecodeRequest::new(&description, uids::JPEG2000).with_limits(limits);
                let (result, most) =
                    most_in_use(|| Jpeg2000Decoder::new().decode(&codestream, &request));
                let is_refused = !cfg!(miri) && layers == 2 && max_frame_len == 64;
                match result {
                    Ok(_) => assert!(!is_refused),
                    Err(CodecError::FrameTooLarge { .. }) => assert!(is_refused),
                    Err(error) => panic!("{error}"),
                }
                let permitted = 8 * max_frame_len + MIB + 1024;
                assert!(most <= permitted, "{layers} layers: {most} bytes in use");
                assert!(layers == 2 || most < 128 * 1024, "{most} bytes in use");
            }
        }
    }

    /// The bits of a packet header as bytes, with a 0 stuffed after `FF`.
    fn packed(bits: &str) -> Vec<u8> {
        let (mut bytes, mut byte, mut room) = (vec![], 0, 8);
        for bit in bits.bytes() {
            room -= 1;
            byte |= (bit - b'0') << room;
            if room == 0 {
                room = if byte == 0xFF { 7 } else { 8 };
                bytes.push(byte);
                byte = 0;
            }
        }
        bytes.push(byte);
        bytes
    }

    /// Codestreams of a few hundred bytes, and some with data for their packets, that ask for up to
    /// gigabytes of structures. They are refused with the default limit, or with one that permits the
    /// frame, before anything is allocated for them.
    // Covers: REQ-CODEC-0004
    #[test]
    #[expect(clippy::too_many_lines, reason = "a table of images")]
    fn a_codestream_that_cuts_its_image_too_finely_is_refused() {
        let _turn = one_at_a_time();
        let coding = |levels, precinct| Coding {
            levels,
            precinct,
            ..PLAIN
        };
        let cut = |side, coding| Cut {
            coding,
            ..Cut::new(side, side)
        };
        let layers = Coding {
            layers: 65535,
            ..coding(5, Some(5))
        };
        let blocks = |precinct| Coding {
            block: 0,
            ..coding(5, precinct)
        };
        let missing = |error: &CodecError| {
            let CodecError::Malformed(detail) = error else {
                return false;
            };
            let detail = detail.downcast_ref();
            matches!(detail, Some(Jpeg2000Error::MissingPackets { .. }))
        };
        let too_many_blocks = |error: &CodecError| {
            let CodecError::Unsupported(detail) = error else {
                return false;
            };
            let detail = detail.downcast_ref();
            matches!(detail, Some(Jpeg2000Error::TooManyBlocks { .. }))
        };
        let too_large = |error: &CodecError| matches!(error, CodecError::FrameTooLarge { .. });
        let default = DecodeLimits::DEFAULT_MAX_FRAME_LEN;
        let few = 16;
        let megabytes = 6 * MIB;
        for (name, cut, data_len, max_frame_len, refused) in [
            (
                "precincts of 2",
                cut(4096, coding(5, Some(1))),
                few,
                default,
                &missing as &dyn Fn(&_) -> _,
            ),
            (
                "precincts of 1",
                cut(4096, coding(0, Some(0))),
                few,
                default,
                &missing,
            ),
            (
                "precincts of 2 with data",
                cut(4096, coding(5, Some(1))),
                megabytes,
                default,
                &too_many_blocks,
            ),
            (
                "small blocks",
                cut(8192, blocks(None)),
                few,
                default,
                &too_many_blocks,
            ),
            (
                "small blocks in COC",
                {
                    let own = blocks(None).of_component(0);
                    Cut {
                        more: vec![own],
                        ..cut(8192, coding(5, None))
                    }
                },
                few,
                default,
                &too_many_blocks,
            ),
            ("layers", cut(1024, layers), few, default, &missing),
            (
                "layers with data",
                cut(1024, layers),
                megabytes,
                default,
                &missing,
            ),
            (
                "precincts of 1 with data",
                cut(256, coding(0, Some(0))),
                256 * 256,
                256 * 256,
                &too_large,
            ),
            (
                "tiles without data",
                Cut {
                    tile: [1; 2],
                    components: 4,
                    ..Cut::new(300, 200)
                },
                3,
                default,
                &missing,
            ),
        ] {
            // Miri takes minutes for the larger ones, and all allocate nothing.
            if cfg!(miri) && (data_len > few || cut.tiles() > 1) {
                continue;
            }
            let cut = Cut { data_len, ..cut };
            let codestream = cut.codestream();
            let (result, most) = decode(&cut, &codestream, max_frame_len);
            let error = result.unwrap_err();
            assert!(refused(&error), "{name}: {error}");
            assert!(
                most <= 10 * codestream.len() + MIB,
                "{name}: {most} bytes in use"
            );
        }
    }

    /// A tile can cut its part of the image otherwise than the main header says.
    // Covers: REQ-CODEC-0004
    #[test]
    fn what_the_header_of_a_tile_says_counts() {
        use super::common::jpeg2000::tile_part;
        let _turn = one_at_a_time();
        let cut = Cut::new(4096, 4096);
        let blocks = Coding { block: 0, ..PLAIN };
        for own in [blocks.segment(), blocks.of_component(0)] {
            let main = cut.main_header();
            let codestream = [&main[..], &tile_part(0, (0, 1), &own, &[0]), &[0xFF, 0xD9]].concat();
            let (result, most) = decode(&cut, &codestream, frame_len(&cut));
            let CodecError::Unsupported(error) = result.unwrap_err() else {
                panic!("what is not decoded")
            };
            assert_eq!(
                error.downcast_ref(),
                Some(&Jpeg2000Error::TooManyBlocks {
                    blocks: 1 << 20,
                    limit: (1 << 16) + (1 << 18),
                })
            );
            assert!(most <= MIB, "{most} bytes in use");
        }
        if !cfg!(miri) {
            let (result, _) = decode(&cut, &cut.codestream(), frame_len(&cut));
            result.unwrap();
        }
    }
}
