//! Proves that streaming through a large data set with values skipped does not allocate in
//! proportion to the value sizes (REQ-PARSE-0005), and that neither does a deferred read from a
//! source (REQ-PARSE-0013); and that a long Specific Character Set value is interpreted once per
//! data set that has it, not once per sequence (REQ-PARSE-0006).
//!
//! A counting global allocator measures every byte allocated while the token loop runs; the loop
//! must stay far below the size of the values it walks past. The counter is global, so the tests
//! take turns ([`one_at_a_time`]).

// A global allocator can only be written with `unsafe`; it forwards to `System` unchanged.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{Length, RawElement, TransferSyntax, encode_element};
use dcmkit::object::json::JsonDecoder;
use dcmkit::object::{DataElement, Dataset, SpecificCharacterSet};
use dcmkit::parser::{ReadOptions, Token, TokenReader, read_file, read_file_from};

/// Wraps the system allocator and totals the bytes handed out.
struct CountingAllocator;

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every method forwards to `System` unchanged; the counter is a side effect only.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was returned by `System.alloc` with this `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATED.fetch_add(new_size, Ordering::Relaxed);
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
        RawElement::new(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            format!("{}\0", uids::CT_IMAGE_STORAGE).into_bytes(),
        ),
        RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
        RawElement::new(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
        RawElement::new(tags::PIXEL_DATA, Vr::Ow, vec![0x5A; pixel_data_len]),
    ];
    let mut buf = Vec::with_capacity(pixel_data_len + 128);
    for element in &elements {
        encode_element(element, TransferSyntax::ExplicitVrLittleEndian, &mut buf).expect("encodes");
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
    let uid = format!("{}\0", uids::EXPLICIT_VR_LITTLE_ENDIAN).into_bytes();
    let uid = RawElement::new(tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid);
    encode_element(&uid, explicit, &mut group).expect("encodes");
    let mut out = vec![0; 128];
    out.extend_from_slice(b"DICM");
    let length = u32::try_from(group.len()).expect("fits").to_le_bytes();
    let length = RawElement::new(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        &length[..],
    );
    encode_element(&length, explicit, &mut out).expect("encodes");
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
