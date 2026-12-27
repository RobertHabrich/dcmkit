//! Deferred reading of bulk values (REQ-PARSE-0013): a read that leaves values unread reads only
//! headers, a value loaded on demand is the value an eager read gives, a read can stop before a
//! tag, and reading from a seekable source gives what reading the same bytes from memory gives.

use std::io::{self, BufReader, Cursor, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{
    ByteOrder, DecodeError, EncodeOptions, ReadLengths, SequenceLength, TransferSyntax,
    WarningKind, swap_value_bytes, uses_long_length_form,
};
use dcmkit::object::{
    DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, FrameError, FrameLayout,
    Origin, SpecificCharacterSet, Value,
};
use dcmkit::parser::{
    EncodingPart, ErrorCode, Limits, ParseError, ReadOptions, RecoveredFile, TokenError,
    WriteOptions, encode_dataset, read_file, read_file_from, read_file_recovering,
    read_file_recovering_from, read_file_with, write_file,
};
use proptest::prelude::*;

use crate::common::put_element;

const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;

/// A private tag, of a value read as VR UN under Implicit VR.
const PRIVATE_VALUE: Tag = Tag::new(0x0009, 0x1001);
/// A private tag, of an undefined-length UN sequence.
const PRIVATE_SEQUENCE: Tag = Tag::new(0x0009, 0x1002);

fn jpeg() -> TransferSyntax {
    TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("registered")
}

fn offset(position: usize) -> u64 {
    u64::try_from(position).expect("fits")
}

fn length(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.len()).expect("fits")
}

// ---- Fixtures ----

fn bytes_element(tag: Tag, vr: Vr, value: impl Into<Vec<u8>>) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.into())
}

fn set_of(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    for element in elements {
        set.insert(element);
    }
    set
}

fn fragments() -> EncapsulatedPixelData<'static> {
    EncapsulatedPixelData::new(vec![0, 72], vec![vec![0xA1; 64], vec![0xB2; 32]])
}

/// A data set with values at every depth: text under a Specific Character Set, binary values, a
/// defined-length UN, nested sequences, an undefined-length UN sequence, Pixel Data both nested
/// and at the top level, and an element after Pixel Data.
fn sample(encapsulated: bool) -> Dataset<'static> {
    let pixel_data = |len| {
        if encapsulated {
            DataElement::encapsulated_pixel_data(fragments())
        } else {
            bytes_element(tags::PIXEL_DATA, Vr::Ow, vec![0x5A; len])
        }
    };
    let inner = set_of([
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"M\xFCller^Hans ".to_vec()),
        bytes_element(tags::LUT_DATA, Vr::Ow, (0..64_u8).collect::<Vec<_>>()),
    ]);
    let outer = set_of([
        bytes_element(
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3.4\0".to_vec(),
        ),
        DataElement::sequence(tags::VOILUT_SEQUENCE, vec![inner, Dataset::new()]),
    ]);
    let icon = set_of([
        bytes_element(tags::ROWS, Vr::Us, 64_u16.to_le_bytes().to_vec()),
        pixel_data(128),
    ]);
    let in_un = set_of([bytes_element(
        tags::LUT_DATA,
        Vr::Ow,
        (0..32_u8).collect::<Vec<_>>(),
    )]);
    set_of([
        bytes_element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100".to_vec()),
        bytes_element(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()),
        bytes_element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0".to_vec()),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![outer]),
        bytes_element(PRIVATE_VALUE, Vr::Un, vec![0x77; 40]),
        DataElement::new(PRIVATE_SEQUENCE, Vr::Un, Value::Sequence(vec![in_un])),
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"M\xFCller^Anna ".repeat(4)),
        bytes_element(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
        DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]),
        pixel_data(256),
        bytes_element(tags::DATA_SET_TRAILING_PADDING, Vr::Ob, vec![0; 32]),
    ])
}

/// `set` in the retired Explicit VR Big Endian, which the writer refuses: defined lengths, and the
/// items of a UN sequence in Implicit VR Little Endian, whatever the stream (PS3.5 §6.2.2).
fn encode_big_endian(set: &Dataset<'_>, out: &mut Vec<u8>) {
    let tag_bytes = |tag: Tag, out: &mut Vec<u8>| {
        out.extend_from_slice(&tag.group.to_be_bytes());
        out.extend_from_slice(&tag.element.to_be_bytes());
    };
    for element in set {
        tag_bytes(element.tag, out);
        out.extend_from_slice(element.vr.code().as_bytes());
        let value = match &element.value {
            Value::Sequence(items) if element.vr == Vr::Un => {
                out.extend_from_slice(&[0, 0, 0xFF, 0xFF, 0xFF, 0xFF]);
                let options = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
                let sequence =
                    DataElement::new(element.tag, Vr::Un, Value::Sequence(items.clone()));
                let mut little = Vec::new();
                encode_dataset(
                    &set_of([sequence.into_owned()]),
                    IMPLICIT,
                    options,
                    &mut little,
                )
                .expect("encodes");
                // All but the element's own tag and length, which are written above.
                out.extend_from_slice(&little[8..]);
                continue;
            }
            Value::Sequence(items) => {
                let mut value = Vec::new();
                for item in items {
                    let mut content = Vec::new();
                    encode_big_endian(item, &mut content);
                    tag_bytes(tags::ITEM, &mut value);
                    value.extend_from_slice(&length(&content).to_be_bytes());
                    value.extend_from_slice(&content);
                }
                value
            }
            Value::Bytes(bytes) => {
                let mut value = bytes.to_vec();
                swap_value_bytes(element.vr, &mut value);
                value
            }
            value => panic!("not in a big-endian fixture: {value:?}"),
        };
        if uses_long_length_form(element.vr) {
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(&length(&value).to_be_bytes());
        } else {
            let short = u16::try_from(value.len()).expect("fits");
            out.extend_from_slice(&short.to_be_bytes());
        }
        out.extend_from_slice(&value);
    }
}

/// `dataset`, already encoded in `ts`, in a Part-10 file declaring `ts`.
fn part10(ts: TransferSyntax, dataset: &[u8]) -> Vec<u8> {
    let mut uid = ts.uid().as_bytes().to_vec();
    if uid.len() % 2 == 1 {
        uid.push(0);
    }
    let mut group = Vec::new();
    put_element(
        tags::TRANSFER_SYNTAX_UID,
        Vr::Ui,
        &uid,
        EXPLICIT,
        &mut group,
    );
    let mut out = vec![0; DicomFile::PREAMBLE_LEN];
    out.extend_from_slice(b"DICM");
    let group_length = length(&group).to_le_bytes();
    let tag = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    put_element(tag, Vr::Ul, &group_length, EXPLICIT, &mut out);
    out.extend_from_slice(&group);
    out.extend_from_slice(dataset);
    out
}

/// `set` encoded in `ts`, in the sequence length form `form`.
fn encoded(set: &Dataset<'_>, ts: TransferSyntax, form: SequenceLength) -> Vec<u8> {
    let mut out = Vec::new();
    if ts == BIG_ENDIAN {
        encode_big_endian(set, &mut out);
    } else {
        let options = EncodeOptions::new().with_sequence_length(form);
        encode_dataset(set, ts, options, &mut out).expect("encodes");
    }
    out
}

/// What a set encodes to with the length forms it was read with.
fn kept(set: &Dataset<'_>) -> Vec<u8> {
    let options = EncodeOptions::new().with_read_lengths(ReadLengths::Keep);
    let mut out = Vec::new();
    encode_dataset(set, EXPLICIT, options, &mut out).expect("encodes");
    out
}

/// The sample in every encoding but the deflated one: name, transfer syntax, file.
fn cases() -> Vec<(&'static str, TransferSyntax, Vec<u8>)> {
    let defined = SequenceLength::Defined;
    let undefined = SequenceLength::Undefined;
    let file = |ts, form, encapsulated| part10(ts, &encoded(&sample(encapsulated), ts, form));
    vec![
        ("implicit", IMPLICIT, file(IMPLICIT, defined, false)),
        ("explicit", EXPLICIT, file(EXPLICIT, defined, false)),
        (
            "explicit, undefined",
            EXPLICIT,
            file(EXPLICIT, undefined, false),
        ),
        ("big endian", BIG_ENDIAN, file(BIG_ENDIAN, defined, false)),
        ("encapsulated", jpeg(), file(jpeg(), defined, true)),
        (
            "encapsulated, undefined",
            jpeg(),
            file(jpeg(), undefined, true),
        ),
    ]
}

fn deferring(threshold: u32) -> ReadOptions {
    ReadOptions::new().with_defer_values_above(threshold)
}

/// Every value left unread in `set`, at any depth.
fn deferred_elements<'s, 'a>(set: &'s Dataset<'a>, out: &mut Vec<&'s DataElement<'a>>) {
    for element in set {
        if element.is_deferred() {
            out.push(element);
        }
        for item in element.items().unwrap_or_default() {
            deferred_elements(item, out);
        }
    }
}

fn deferred_count(set: &Dataset<'_>) -> usize {
    let mut found = Vec::new();
    deferred_elements(set, &mut found);
    found.len()
}

/// Checks what equality does not compare: the length forms and inherited character sets.
fn assert_same_context(loaded: &Dataset<'_>, eager: &Dataset<'_>) {
    assert_eq!(loaded.character_set(), eager.character_set());
    assert_eq!(loaded.item_length(), eager.item_length());
    for (loaded, eager) in loaded.iter().zip(eager) {
        assert_eq!(loaded.sequence_length(), eager.sequence_length());
        let items = loaded.items().unwrap_or_default();
        for (loaded, eager) in items.iter().zip(eager.items().unwrap_or_default()) {
            assert_same_context(loaded, eager);
        }
    }
}

/// `read`, loaded from `source`, is the `eager` read: as a whole, element by element, and as
/// written back. Returns how many values were left unread.
fn assert_loads_like<R: Read + Seek>(
    read: &DicomFile<'_>,
    eager: &DicomFile<'_>,
    source: &mut R,
) -> usize {
    let loaded = read.dataset.load_deferred(source).expect("loads");
    assert_eq!(loaded, eager.dataset);
    assert_same_context(&loaded, &eager.dataset);
    for element in &read.dataset {
        let loaded = element.load(source).expect("loads");
        assert_eq!(Some(&loaded), eager.dataset.get(element.tag));
        assert!(!loaded.is_deferred());
    }
    assert_eq!(kept(&loaded), kept(&eager.dataset), "written back");
    let options = WriteOptions::pass_through();
    let loaded_file = DicomFile::new(eager.meta.clone(), loaded).with_preamble(eager.preamble);
    assert_eq!(
        write_file(&loaded_file, EXPLICIT, options).map(|written| written.bytes),
        write_file(eager, EXPLICIT, options).map(|written| written.bytes)
    );
    deferred_count(&read.dataset)
}

// ---- Counting and failing sources ----

/// Counts the bytes read through it.
struct Counting<R> {
    inner: R,
    read: u64,
    largest: usize,
}

impl<R> Counting<R> {
    const fn new(inner: R) -> Self {
        Self {
            inner,
            read: 0,
            largest: 0,
        }
    }
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.read += offset(read);
        self.largest = self.largest.max(read);
        Ok(read)
    }
}

impl<R: Seek> Seek for Counting<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// A source that fails to read at and past byte `fail_at`.
struct Failing {
    inner: Cursor<Vec<u8>>,
    fail_at: u64,
}

impl Read for Failing {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let position = self.inner.position();
        if position >= self.fail_at {
            return Err(io::Error::new(ErrorKind::PermissionDenied, "disk gone"));
        }
        let left = usize::try_from(self.fail_at - position).unwrap_or(usize::MAX);
        let len = buf.len().min(left);
        self.inner.read(&mut buf[..len])
    }
}

impl Seek for Failing {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// A source of any length that exists only where it is read: `bytes(position)` of each position.
struct Virtual<F> {
    len: u64,
    position: u64,
    read: u64,
    byte_at: F,
}

impl<F> Virtual<F> {
    const fn new(len: u64, byte_at: F) -> Self {
        Self {
            len,
            position: 0,
            read: 0,
            byte_at,
        }
    }
}

impl<F: Fn(u64) -> u8> Read for Virtual<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut read = 0;
        for byte in buf.iter_mut() {
            if self.position >= self.len {
                break;
            }
            *byte = (self.byte_at)(self.position);
            self.position += 1;
            read += 1;
        }
        self.read += offset(read);
        Ok(read)
    }
}

impl<F> Seek for Virtual<F> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let position = match pos {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(distance) => self.len.checked_add_signed(distance),
            SeekFrom::Current(distance) => self.position.checked_add_signed(distance),
        };
        self.position = position.ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
        Ok(self.position)
    }
}

// ---- Acceptance 1: only the header bytes are read ----

/// A multi-frame file with native Pixel Data of `len` bytes and an element after it.
fn native_multiframe(len: usize) -> Vec<u8> {
    let set = set_of([
        bytes_element(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()),
        bytes_element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0".to_vec()),
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
        bytes_element(tags::PIXEL_DATA, Vr::Ow, vec![0x5A; len]),
        bytes_element(tags::DATA_SET_TRAILING_PADDING, Vr::Ob, vec![0; 16]),
    ]);
    part10(EXPLICIT, &encoded(&set, EXPLICIT, SequenceLength::Defined))
}

/// A multi-frame file of `frames` fragments of `size` bytes, with a populated offset table.
fn encapsulated_multiframe(frames: usize, size: usize) -> Vec<u8> {
    let table = (0..frames)
        .map(|frame| u32::try_from(frame * (size + 8)).expect("fits"))
        .collect();
    let pixels = EncapsulatedPixelData::new(table, vec![vec![0xC3; size]; frames]);
    let set = set_of([
        bytes_element(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()),
        bytes_element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0".to_vec()),
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
        DataElement::encapsulated_pixel_data(pixels),
    ]);
    part10(jpeg(), &encoded(&set, jpeg(), SequenceLength::Defined))
}

#[test]
fn a_large_native_file_costs_its_headers_only() {
    // Covers: REQ-PARSE-0013
    let len = if cfg!(miri) {
        1024 * 1024
    } else {
        16 * 1024 * 1024
    };
    let bytes = native_multiframe(len);
    let headers = offset(bytes.len() - len);

    // Unbuffered: what the headers and small values take, and the constant of recognizing the
    // file: the preamble and magic, and the group length, are looked at before being read.
    let mut source = Counting::new(Cursor::new(&bytes));
    let read = read_file_from(&mut source, deferring(4096)).expect("reads");
    assert!(
        source.read <= headers + 256,
        "{} bytes read for {headers} of headers",
        source.read
    );
    assert!(source.largest < 4096, "one read of {}", source.largest);
    let eager = read_file(&bytes).expect("reads");
    assert_eq!(
        assert_loads_like(&read, &eager, &mut Cursor::new(&bytes)),
        1,
        "Pixel Data"
    );

    // Buffered: the skip keeps or discards the one buffer.
    let capacity = 8 * 1024;
    let mut source = BufReader::with_capacity(capacity, Counting::new(Cursor::new(&bytes)));
    read_file_from(&mut source, deferring(4096)).expect("reads");
    let counted = source.get_ref().read;
    assert!(
        counted <= headers + 3 * offset(capacity),
        "{counted} bytes read for {headers} of headers"
    );
    assert!(counted < offset(bytes.len()) / 16, "{counted}");
}

#[test]
fn a_large_encapsulated_file_costs_its_item_headers_only() {
    // Covers: REQ-PARSE-0013
    let (frames, size) = if cfg!(miri) {
        (16, 16 * 1024)
    } else {
        (512, 32 * 1024)
    };
    let bytes = encapsulated_multiframe(frames, size);
    let headers = offset(bytes.len() - frames * size - frames * 4);

    // A threshold above every fragment: fragments are not read whatever their size.
    let threshold = 1024 * 1024;
    let mut source = Counting::new(Cursor::new(&bytes));
    let read = read_file_from(&mut source, deferring(threshold)).expect("reads");
    assert!(
        source.read <= headers + 256,
        "{} bytes read for {headers} of headers",
        source.read
    );
    let pixels = read.dataset.get(tags::PIXEL_DATA).expect("present");
    assert!(pixels.is_deferred());
    assert_eq!(pixels.value_len(), offset(frames * size));
    assert_eq!(pixels.encapsulated(), None);
    let eager = read_file(&bytes).expect("reads");
    assert_loads_like(&read, &eager, &mut Cursor::new(&bytes));

    let capacity = 4 * 1024;
    let mut source = BufReader::with_capacity(capacity, Counting::new(Cursor::new(&bytes)));
    read_file_from(&mut source, deferring(threshold)).expect("reads");
    let counted = source.get_ref().read;
    assert!(
        counted <= headers + offset((frames + 4) * capacity),
        "{counted} bytes read for {headers} of headers"
    );
    assert!(counted < offset(bytes.len()) / 2, "{counted}");
}

/// Records the position of every byte read through it.
struct Recording {
    inner: Cursor<Vec<u8>>,
    positions: Vec<u64>,
}

impl Read for Recording {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let start = self.inner.position();
        let read = self.inner.read(buf)?;
        self.positions.extend(start..start + offset(read));
        Ok(read)
    }
}

impl Seek for Recording {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

#[test]
fn one_frame_costs_the_offset_table_and_its_own_fragments() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    // Frames of two, three and one fragments.
    let fragments: Vec<Vec<u8>> = [100, 60, 80, 2, 40, 90]
        .into_iter()
        .zip(1_u8..)
        .map(|(len, byte)| vec![byte; len])
        .collect();
    let table = vec![0, 176, 322];
    let set = set_of([DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(table.clone(), fragments.clone()),
    )]);
    let bytes = part10(jpeg(), &encoded(&set, jpeg(), SequenceLength::Defined));

    let read = read_file_from(&mut Cursor::new(&bytes), deferring(1024)).expect("reads");
    let pixels = read.dataset.get(tags::PIXEL_DATA).expect("present");
    let Value::DeferredEncapsulated(pixels) = &pixels.value else {
        panic!("{pixels:?}")
    };

    let mut source = Recording {
        inner: Cursor::new(bytes),
        positions: Vec::new(),
    };
    let loaded_table = pixels.load_offset_table(&mut source).expect("reads");
    assert_eq!(loaded_table, table);
    let layout = FrameLayout::of(&read.dataset).expect("it says nothing");
    let frames = pixels
        .frames(&loaded_table, &layout)
        .expect("a valid table");
    assert_eq!(frames.len(), 3);
    let frame: Vec<Vec<u8>> = frames
        .get(1)
        .expect("the second of three")
        .iter()
        .map(|fragment| fragment.read_from(&mut source).expect("reads"))
        .collect();
    assert_eq!(frame, fragments[2..5]);

    let expected: Vec<u64> = [pixels.offset_table]
        .iter()
        .chain(&pixels.fragments[2..5])
        .flat_map(|range| range.offset..range.offset + u64::from(range.length))
        .collect();
    assert_eq!(expected.len(), 12 + 80 + 2 + 40);
    assert_eq!(source.positions, expected, "read, and nothing else");
}

#[test]
fn an_extended_offset_table_left_unread_is_loaded_before_a_frame_is_found() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    // 600 entries are above the threshold.
    let (count, threshold) = if cfg!(miri) { (20, 128) } else { (600, 4096) };
    // Bitstreams of odd and even lengths, each padded to an even one.
    let lengths: Vec<usize> = (0..count).map(|frame| 1 + frame % 7).collect();
    let fragments: Vec<Vec<u8>> = lengths
        .iter()
        .zip((1..=u8::MAX).cycle())
        .map(|(&length, byte)| {
            let mut fragment = vec![byte; length];
            fragment.resize(length.next_multiple_of(2), 0);
            fragment
        })
        .collect();
    let offsets: Vec<u64> = fragments
        .iter()
        .scan(0, |next, fragment| {
            let offset = *next;
            *next += 8 + u64::from(length(fragment));
            Some(offset)
        })
        .collect();
    let mut set = set_of([DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(vec![], fragments.clone()),
    )]);
    let lengths: Vec<u64> = lengths.into_iter().map(offset).collect();
    set.set_str(tags::NUMBER_OF_FRAMES, &count.to_string())
        .expect("an IS");
    set.set_u64s(tags::EXTENDED_OFFSET_TABLE, &offsets)
        .expect("an OV");
    set.set_u64s(tags::EXTENDED_OFFSET_TABLE_LENGTHS, &lengths)
        .expect("an OV");
    let bytes = part10(jpeg(), &encoded(&set, jpeg(), SequenceLength::Defined));

    let expected = FrameLayout::new()
        .with_number_of_frames(count)
        .with_extended_offset_table(offsets, lengths);
    let eager = read_file(&bytes).expect("reads").dataset;
    assert_eq!(FrameLayout::of(&eager), Ok(expected.clone()));
    let pixels = eager
        .get(tags::PIXEL_DATA)
        .and_then(DataElement::encapsulated)
        .expect("encapsulated");
    let frames = pixels.frames(&expected).expect("a valid table");
    assert!(frames.iter().eq(fragments.chunks(1)));

    let mut source = Cursor::new(&bytes);
    let mut read = read_file_from(&mut source, deferring(threshold))
        .expect("reads")
        .dataset;
    for tag in [
        tags::EXTENDED_OFFSET_TABLE,
        tags::EXTENDED_OFFSET_TABLE_LENGTHS,
    ] {
        assert_eq!(FrameLayout::of(&read), Err(FrameError::Deferred { tag }));
        let element = read.get(tag).expect("present");
        let loaded = element.load(&mut source).expect("reads");
        read.insert(loaded);
    }
    let layout = FrameLayout::of(&read).expect("all loaded");
    assert_eq!(layout, expected);

    let pixels = read.get(tags::PIXEL_DATA).expect("present");
    let Value::DeferredEncapsulated(pixels) = &pixels.value else {
        panic!("{pixels:?}")
    };
    let table = pixels.load_offset_table(&mut source).expect("reads");
    assert!(table.is_empty());
    let frames = pixels.frames(&table, &layout).expect("a valid table");
    assert_eq!(frames.len(), count);
    for index in [0, 1, count - 1] {
        let [fragment] = frames.get(index).expect("a frame") else {
            panic!("one fragment each")
        };
        let frame = fragment.read_from(&mut source).expect("reads");
        assert_eq!(frame, fragments[index]);
    }
}

#[test]
fn offsets_beyond_4_gib_work() {
    // Covers: REQ-PARSE-0013
    // Two values of 3 GiB that exist only where read, then a defined-length sequence past 6 GiB
    // whose item ends at a position no 32-bit length could name.
    let huge: u32 = 3 * 1024 * 1024 * 1024;
    let header = |tag: Tag| {
        let mut out = Vec::new();
        out.extend_from_slice(&tag.group.to_le_bytes());
        out.extend_from_slice(&tag.element.to_le_bytes());
        out.extend_from_slice(b"UN  ");
        out.extend_from_slice(&huge.to_le_bytes());
        out
    };
    let head = [part10(EXPLICIT, &[]), header(Tag::new(0x0007, 0x1001))].concat();
    let head_len = head.len();
    let second = header(Tag::new(0x0007, 0x1002));

    let lut: Vec<u8> = (0..=255).collect();
    let item = set_of([bytes_element(tags::LUT_DATA, Vr::Ow, lut.clone())]);
    let tail = set_of([
        DataElement::sequence(tags::VOILUT_SEQUENCE, vec![item]),
        bytes_element(tags::DATA_SET_TRAILING_PADDING, Vr::Ob, vec![1, 2]),
    ]);
    let tail = encoded(&tail, EXPLICIT, SequenceLength::Defined);

    let second_at = offset(head_len) + u64::from(huge);
    let tail_at = second_at + offset(second.len()) + u64::from(huge);
    assert!(tail_at > 6 * 1024 * 1024 * 1024);
    let len = tail_at + offset(tail.len());
    let byte_at = |position: u64| {
        let in_part = |part: &[u8], start: u64| {
            let index = usize::try_from(position.checked_sub(start)?).ok()?;
            part.get(index).copied()
        };
        in_part(&head, 0)
            .or_else(|| in_part(&second, second_at))
            .or_else(|| in_part(&tail, tail_at))
            .unwrap_or(0)
    };
    let mut source = Virtual::new(len, byte_at);
    let read = read_file_from(&mut source, deferring(64)).expect("reads");
    assert!(source.read < 2048, "{} bytes read", source.read);

    let far = read.dataset.get(Tag::new(0x0007, 0x1002)).expect("present");
    let Value::Deferred(far) = &far.value else {
        panic!("{far:?}")
    };
    assert_eq!(far.range.offset, second_at + offset(second.len()));
    assert_eq!(far.range.length, huge);
    let item = read
        .dataset
        .item(tags::VOILUT_SEQUENCE, 0)
        .expect("an item");
    let deferred = item.get(tags::LUT_DATA).expect("present");
    assert!(deferred.is_deferred());
    let loaded = deferred.load(&mut source).expect("loads");
    assert_eq!(loaded.value_bytes(), Some(&lut[..]));
    assert_eq!(
        read.dataset
            .get(tags::DATA_SET_TRAILING_PADDING)
            .and_then(DataElement::value_bytes),
        Some(&[1, 2][..]),
        "read past the sequence"
    );
}

// ---- Acceptance 2: a value loaded on demand equals the eager value ----

#[test]
fn a_loaded_value_is_the_eager_value_in_every_encoding() {
    // Covers: REQ-PARSE-0013
    for (name, _, bytes) in cases() {
        let eager = read_file(&bytes).expect("reads");
        for threshold in [0, 8, 32, 4096] {
            let read = read_file_from(&mut Cursor::new(&bytes), deferring(threshold))
                .expect("reads from a source");
            let in_memory = read_file_with(&bytes, deferring(threshold)).expect("reads");
            assert_eq!(read, in_memory, "{name}, above {threshold}");

            let deferred = assert_loads_like(&read, &eager, &mut Cursor::new(&bytes));
            // Offsets index into the bytes in memory too, and into nothing else.
            assert_loads_like(&in_memory, &eager, &mut Cursor::new(&bytes));
            match threshold {
                4096 if name.starts_with("encapsulated") => {
                    assert_eq!(
                        deferred, 2,
                        "{name}: fragments whatever their size, nested too"
                    );
                }
                4096 => assert_eq!(deferred, 0, "{name}"),
                _ => assert!(deferred >= 5, "{name}, above {threshold}: {deferred}"),
            }
            let mut left_unread = Vec::new();
            deferred_elements(&read.dataset, &mut left_unread);
            for element in left_unread {
                if let Value::Deferred(value) = &element.value {
                    assert!(value.range.length > threshold, "{name}: {element:?}");
                }
            }
        }
    }
}

#[test]
fn big_endian_values_are_swapped_by_vr_and_those_of_a_un_sequence_are_not() {
    // Covers: REQ-PARSE-0013
    let bytes = part10(
        BIG_ENDIAN,
        &encoded(&sample(false), BIG_ENDIAN, SequenceLength::Defined),
    );
    let read = read_file_with(&bytes, deferring(0)).expect("reads");
    let byte_order = |element: &DataElement<'_>| match &element.value {
        Value::Deferred(value) => value.byte_order,
        value => panic!("{value:?}"),
    };
    let rows = read.dataset.get(tags::ROWS).expect("present");
    assert_eq!(byte_order(rows), ByteOrder::BigEndian);
    let loaded = rows.load(&mut Cursor::new(&bytes)).expect("loads");
    assert_eq!(loaded.as_u16s().unwrap().as_ref(), [512]);

    let in_un = read.dataset.item(PRIVATE_SEQUENCE, 0).expect("an item");
    let lut = in_un.get(tags::LUT_DATA).expect("present");
    assert_eq!(byte_order(lut), ByteOrder::LittleEndian, "§6.2.2");
    let loaded = lut.load(&mut Cursor::new(&bytes)).expect("loads");
    assert_eq!(loaded.value_bytes().unwrap()[..2], [0, 1]);
}

#[test]
fn a_file_changed_since_it_was_read_fails_to_load() {
    // Covers: REQ-PARSE-0013
    let bytes = native_multiframe(1024);
    let read = read_file_with(&bytes, deferring(64)).expect("reads");
    let pixels = read.dataset.get(tags::PIXEL_DATA).expect("present");
    let cut = &bytes[..bytes.len() - 512];
    let error = pixels.load(&mut Cursor::new(cut)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    let error = read
        .dataset
        .load_deferred(&mut Cursor::new(cut))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
}

// ---- Acceptance 3: stop before a tag ----

/// `set` without its elements from `stop` on.
fn before<'a>(set: &Dataset<'a>, stop: Tag) -> Dataset<'a> {
    let mut out = Dataset::new();
    for element in set.iter().filter(|element| element.tag < stop) {
        out.insert(element.clone());
    }
    out
}

#[test]
fn stopping_before_pixel_data_gives_the_eager_data_set_minus_it_and_what_follows() {
    // Covers: REQ-PARSE-0013
    let stop = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
    for (name, _, bytes) in cases() {
        let eager = read_file(&bytes).expect("reads");
        let expected = before(&eager.dataset, tags::PIXEL_DATA);
        assert!(expected.get(tags::ICON_IMAGE_SEQUENCE).is_some(), "{name}");

        let read = read_file_with(&bytes, stop).expect("reads");
        assert_eq!(read.dataset, expected, "{name}");
        assert_eq!(read.meta, eager.meta);
        assert!(read.dataset.get(tags::DATA_SET_TRAILING_PADDING).is_none());
        // A Pixel Data nested in an item did not stop it.
        let icon = read
            .dataset
            .item(tags::ICON_IMAGE_SEQUENCE, 0)
            .expect("an item");
        assert!(icon.get(tags::PIXEL_DATA).is_some(), "{name}");

        let from = read_file_from(&mut Cursor::new(&bytes), stop).expect("reads");
        assert_eq!(from, read, "{name}");
        let recovered = read_file_recovering_from(&mut Cursor::new(&bytes), stop).expect("reads");
        assert_eq!(recovered.file, read, "{name}");
        assert!(recovered.diagnostics.is_empty());
        assert_eq!(recovered.stopped_at, None);

        // With a threshold as well: what is before the stop loads as it would.
        let both = stop.with_defer_values_above(16);
        let read = read_file_from(&mut Cursor::new(&bytes), both).expect("reads");
        let loaded = read
            .dataset
            .load_deferred(&mut Cursor::new(&bytes))
            .expect("loads");
        assert_eq!(loaded, expected, "{name}");
    }
}

#[test]
fn stopping_is_a_matter_of_order_and_the_stream_s_byte_order() {
    // Covers: REQ-PARSE-0013
    for (name, ts, bytes) in cases() {
        let eager = read_file(&bytes).expect("reads");
        // A tag that is no element of the data set: the first one past it stops.
        let stop = ReadOptions::new().with_stop_before(Tag::new(0x0010, 0x0000));
        let read = read_file_with(&bytes, stop).expect("reads");
        let expected = before(&eager.dataset, Tag::new(0x0010, 0x0000));
        assert_eq!(read.dataset, expected, "{name} ({ts:?})");
        assert!(read.dataset.get(tags::SOP_CLASS_UID).is_some());
        // Everything is at or past the first tag.
        let stop = ReadOptions::new().with_stop_before(tags::SPECIFIC_CHARACTER_SET);
        assert!(
            read_file_with(&bytes, stop)
                .expect("reads")
                .dataset
                .is_empty()
        );
    }
}

#[test]
fn a_truncated_or_malformed_stop_element_raises_nothing() {
    // Covers: REQ-PARSE-0013
    let bytes = native_multiframe(1024);
    let eager = read_file(&bytes).expect("reads");
    let expected = before(&eager.dataset, tags::PIXEL_DATA);
    let stop = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
    let at = bytes
        .windows(4)
        .position(|window| window == [0xE0, 0x7F, 0x10, 0x00])
        .expect("Pixel Data");

    // Cut in the value, in the header, and just after the tag.
    for cut in [at + 512, at + 10, at + 4] {
        let cut = &bytes[..cut];
        assert!(read_file(cut).is_err(), "eagerly it fails");
        let read = read_file_with(cut, stop).expect("reads");
        assert_eq!(read.dataset, expected);
        assert_eq!(read_file_from(&mut Cursor::new(cut), stop), Ok(read));
        let recovered = read_file_recovering_from(&mut Cursor::new(cut), stop).expect("reads");
        assert_eq!(recovered.file.dataset, expected);
        assert_eq!(recovered.diagnostics, []);
        assert_eq!(recovered.stopped_at, None);
        assert_eq!(recovered.file.warnings, []);
    }

    // A VR that is none, and an impossible length.
    let mut malformed = bytes[..at + 4].to_vec();
    malformed.extend_from_slice(b"??\0\0\xFF\xFF\xFF\x7F");
    assert!(read_file(&malformed).is_err());
    assert_eq!(
        read_file_with(&malformed, stop).expect("reads").dataset,
        expected
    );

    // Fewer than four bytes left: no tag to look at, so it reads on as it would without the stop.
    for left in 1..4 {
        let cut = &bytes[..at + left];
        let without = read_file(cut);
        assert!(without.is_err());
        assert_eq!(read_file_with(cut, stop), without);
        assert_eq!(
            read_file_from(&mut Cursor::new(cut), stop),
            without.map(DicomFile::into_owned)
        );
    }
}

#[test]
fn a_bare_data_set_is_inferred_before_it_is_stopped() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0007
    let raw_stop = ReadOptions::new()
        .with_allow_raw(true)
        .with_stop_before(tags::PIXEL_DATA);
    let cut_pixel_data = |set: &Dataset<'static>| {
        let mut set = set.clone();
        set.insert(bytes_element(tags::PIXEL_DATA, Vr::Ow, vec![0x5A; 1024]));
        let mut bytes = encoded(&set, EXPLICIT, SequenceLength::Defined);
        bytes.truncate(bytes.len() - 512);
        bytes
    };

    // More elements before Pixel Data than the probe looks at: it never gets there, and the stop
    // holds as for a Part-10 file.
    let set = set_of([
        bytes_element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100".to_vec()),
        bytes_element(tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL".to_vec()),
        bytes_element(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()),
        bytes_element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0".to_vec()),
        bytes_element(tags::STUDY_DATE, Vr::Da, b"20260101".to_vec()),
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
        bytes_element(tags::PATIENT_ID, Vr::Lo, b"ID42".to_vec()),
        bytes_element(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
        bytes_element(tags::COLUMNS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
    ]);
    let bytes = cut_pixel_data(&set);
    assert!(read_file_with(&bytes, ReadOptions::new().with_allow_raw(true)).is_err());
    let read = read_file_with(&bytes, raw_stop).expect("reads");
    assert_eq!(read.dataset, set);
    assert_eq!(read_file_from(&mut Cursor::new(&bytes), raw_stop), Ok(read));
    let recovered = read_file_recovering_from(&mut Cursor::new(&bytes), raw_stop).expect("reads");
    assert_eq!(recovered.file.dataset, set);
    assert_eq!(recovered.diagnostics, []);
    assert_eq!(recovered.stopped_at, None);

    // Pixel Data among the elements the probe looks at: inference fails on it, whatever the stop.
    let set = set_of([
        bytes_element(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()),
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
    ]);
    let bytes = cut_pixel_data(&set);
    let unrecognized = ParseError::UnrecognizedEncoding {
        offset: 0,
        part: EncodingPart::Dataset,
    };
    assert_eq!(read_file_with(&bytes, raw_stop).unwrap_err(), unrecognized);
    assert_eq!(
        read_file_from(&mut Cursor::new(&bytes), raw_stop).unwrap_err(),
        unrecognized
    );
    assert_eq!(
        read_file_recovering_from(&mut Cursor::new(&bytes), raw_stop).unwrap_err(),
        unrecognized
    );
}

// ---- A source reads as the same bytes in memory do ----

/// The options reads are compared under.
fn option_sets() -> Vec<ReadOptions> {
    let base = ReadOptions::new();
    vec![
        base,
        base.with_strict(true),
        base.with_allow_raw(true),
        base.with_allow_raw(true).with_strict(true),
        deferring(16),
        deferring(0).with_allow_raw(true),
        deferring(16).with_strict(true),
        base.with_stop_before(tags::PIXEL_DATA),
        deferring(16)
            .with_stop_before(tags::PIXEL_DATA)
            .with_allow_raw(true),
    ]
}

fn assert_source_reads_as_memory(bytes: &[u8], options: ReadOptions) {
    assert_eq!(
        read_file_from(&mut Cursor::new(bytes), options),
        read_file_with(bytes, options).map(DicomFile::into_owned),
        "{options:?}"
    );
    assert_eq!(
        read_file_recovering_from(&mut Cursor::new(bytes), options),
        read_file_recovering(bytes, options).map(RecoveredFile::into_owned),
        "{options:?}"
    );
}

/// The fuzzers' committed seeds, one for each structure the reader handles.
static SEEDS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    let mut seeds: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}; run `cargo xtask fuzz-seeds`", dir.display()))
        .map(|entry| std::fs::read(entry.expect("an entry").path()).expect("readable"))
        .collect();
    seeds.sort();
    seeds
});

#[test]
fn every_prefix_of_every_seed_reads_as_it_does_from_memory() {
    // Covers: REQ-PARSE-0013
    assert!(SEEDS.len() >= 10);
    for seed in SEEDS.iter() {
        let step = if cfg!(miri) { seed.len() / 4 + 1 } else { 1 };
        for cut in (0..=seed.len()).step_by(step) {
            for options in [ReadOptions::new(), deferring(8).with_allow_raw(true)] {
                assert_source_reads_as_memory(&seed[..cut], options);
            }
        }
        for options in option_sets() {
            assert_source_reads_as_memory(seed, options);
        }
    }
}

#[test]
fn every_prefix_of_a_small_file_reads_the_same_under_every_option() {
    // Covers: REQ-PARSE-0013
    let cases = cases();
    let cases = if cfg!(miri) { &cases[3..4] } else { &cases[..] };
    for (_, _, bytes) in cases {
        let step = if cfg!(miri) { 97 } else { 3 };
        for cut in (0..=bytes.len()).step_by(step) {
            for options in option_sets() {
                assert_source_reads_as_memory(&bytes[..cut], options);
            }
        }
    }
}

#[test]
fn without_options_a_source_reads_everything_as_memory_does() {
    // Covers: REQ-PARSE-0013
    for (name, _, bytes) in cases() {
        let from = read_file_from(&mut Cursor::new(&bytes), ReadOptions::new()).expect("reads");
        assert_eq!(deferred_count(&from.dataset), 0, "{name}");
        assert_eq!(
            Ok(from),
            read_file(&bytes).map(DicomFile::into_owned),
            "{name}"
        );
    }
}

#[test]
fn a_source_is_rewound_to_its_start() {
    // Covers: REQ-PARSE-0013
    let bytes = native_multiframe(64);
    let mut source = Cursor::new(&bytes);
    source.set_position(100);
    assert_eq!(
        read_file_from(&mut source, ReadOptions::new()),
        read_file(&bytes).map(DicomFile::into_owned)
    );
}

// ---- Deflated ----

fn deflated_file() -> Vec<u8> {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), sample(false));
    write_file(&file, DEFLATED, WriteOptions::new())
        .expect("writes")
        .bytes
}

#[test]
fn a_deflated_data_set_is_read_whatever_the_threshold() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0016
    let bytes = deflated_file();
    let eager = read_file(&bytes).expect("reads");
    assert_eq!(eager.meta.transfer_syntax(), Some(DEFLATED));
    for threshold in [0, 16] {
        let options = deferring(threshold);
        for read in [
            read_file_with(&bytes, options).expect("reads"),
            read_file_from(&mut Cursor::new(&bytes), options).expect("reads"),
        ] {
            assert_eq!(read, eager, "above {threshold}");
            assert_eq!(deferred_count(&read.dataset), 0, "no offsets to give");
        }
    }
}

#[test]
fn stop_before_applies_to_the_inflated_stream() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0016
    let bytes = deflated_file();
    let eager = read_file(&bytes).expect("reads");
    let stop = deferring(0).with_stop_before(tags::PIXEL_DATA);
    let expected = before(&eager.dataset, tags::PIXEL_DATA);
    assert_eq!(
        read_file_with(&bytes, stop).expect("reads").dataset,
        expected
    );
    let read = read_file_from(&mut Cursor::new(&bytes), stop).expect("reads");
    assert_eq!(read.dataset, expected);
    assert_eq!(deferred_count(&read.dataset), 0);
    let recovered = read_file_recovering_from(&mut Cursor::new(&bytes), stop).expect("reads");
    assert_eq!(recovered.diagnostics, []);
    assert_eq!(recovered.stopped_at, None);
}

#[test]
fn the_inflate_cap_holds_with_a_threshold_and_from_a_source() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0016
    let bytes = deflated_file();
    let capped = deferring(0).with_limits(Limits::new().with_max_inflated_len(64));
    for result in [
        read_file_with(&bytes, capped).map(DicomFile::into_owned),
        read_file_from(&mut Cursor::new(&bytes), capped),
    ] {
        let Err(ParseError::Decode { source, .. }) = result else {
            panic!("{result:?}")
        };
        assert_eq!(source, DecodeError::InflatedSizeExceeded { limit: 64 });
    }
}

// ---- What is never deferred, and the threshold's edge ----

/// `set` as an Explicit VR Little Endian Part-10 file.
fn explicit_file(set: &Dataset<'_>) -> Vec<u8> {
    part10(EXPLICIT, &encoded(set, EXPLICIT, SequenceLength::Defined))
}

#[test]
fn specific_character_set_stays_read_and_an_item_inherits_it() {
    // Covers: REQ-PARSE-0013
    let item = set_of([
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"M\xFCller".to_vec()),
        DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![set_of([bytes_element(
                tags::SPECIFIC_CHARACTER_SET,
                Vr::Cs,
                b"ISO_IR 144".to_vec(),
            )])],
        ),
    ]);
    let set = set_of([
        bytes_element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100".to_vec()),
        DataElement::sequence(tags::VOILUT_SEQUENCE, vec![item]),
    ]);
    let bytes = explicit_file(&set);
    let read = read_file_from(&mut Cursor::new(&bytes), deferring(0)).expect("reads");
    let own = read
        .dataset
        .get(tags::SPECIFIC_CHARACTER_SET)
        .expect("present");
    assert_eq!(own.value_bytes(), Some(&b"ISO_IR 100"[..]));
    assert_eq!(read.dataset.character_set(), SpecificCharacterSet::IsoIr100);

    let item = read
        .dataset
        .item(tags::VOILUT_SEQUENCE, 0)
        .expect("an item");
    assert_eq!(
        item.character_set(),
        SpecificCharacterSet::IsoIr100,
        "inherited"
    );
    assert!(item.get(tags::PATIENT_NAME).expect("present").is_deferred());
    let nested = item
        .item(tags::REFERENCED_IMAGE_SEQUENCE, 0)
        .expect("an item");
    assert_eq!(
        nested.character_set(),
        SpecificCharacterSet::IsoIr144,
        "at any depth"
    );

    let loaded = read
        .dataset
        .load_deferred(&mut Cursor::new(&bytes))
        .expect("loads");
    let item = loaded.item(tags::VOILUT_SEQUENCE, 0).expect("an item");
    let name = item.get(tags::PATIENT_NAME).expect("present");
    assert_eq!(name.strings_in(item.character_set()).unwrap(), ["Müller"]);
}

#[test]
fn file_meta_is_never_deferred_or_stopped() {
    // Covers: REQ-PARSE-0013
    let bytes = explicit_file(&sample(false));
    let eager = read_file(&bytes).expect("reads");
    let options = deferring(0).with_stop_before(tags::COMMAND_GROUP_LENGTH);
    let read = read_file_from(&mut Cursor::new(&bytes), options).expect("reads");
    assert_eq!(read.meta, eager.meta);
    assert_eq!(deferred_count(read.meta.elements()), 0);
    assert!(read.dataset.is_empty(), "stopped at its first element");
}

#[test]
fn a_threshold_of_zero_defers_all_but_empty_values_and_the_character_set() {
    // Covers: REQ-PARSE-0013
    let set = set_of([
        bytes_element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100".to_vec()),
        bytes_element(tags::PATIENT_ID, Vr::Lo, Vec::new()),
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"DOE ".to_vec()),
    ]);
    let bytes = explicit_file(&set);
    let read = read_file_from(&mut Cursor::new(&bytes), deferring(0)).expect("reads");
    assert!(
        !read
            .dataset
            .get(tags::SPECIFIC_CHARACTER_SET)
            .expect("present")
            .is_deferred()
    );
    let empty = read.dataset.get(tags::PATIENT_ID).expect("present");
    assert_eq!(empty.value_bytes(), Some(&[][..]));
    assert!(
        read.dataset
            .get(tags::PATIENT_NAME)
            .expect("present")
            .is_deferred()
    );
}

#[test]
fn a_value_exactly_at_the_threshold_is_read() {
    // Covers: REQ-PARSE-0013
    let set = set_of([
        bytes_element(tags::PATIENT_ID, Vr::Lo, vec![b'I'; 8]),
        bytes_element(tags::PATIENT_NAME, Vr::Pn, vec![b'N'; 10]),
    ]);
    let bytes = explicit_file(&set);
    let read = read_file_from(&mut Cursor::new(&bytes), deferring(8)).expect("reads");
    assert!(
        !read
            .dataset
            .get(tags::PATIENT_ID)
            .expect("present")
            .is_deferred()
    );
    let name = read.dataset.get(tags::PATIENT_NAME).expect("present");
    let Value::Deferred(value) = &name.value else {
        panic!("{name:?}")
    };
    assert_eq!(value.range.length, 10);
    let start = usize::try_from(value.range.offset).expect("fits");
    assert_eq!(
        &bytes[start..start + 10],
        &[b'N'; 10],
        "of the value, not its header"
    );
}

#[test]
fn departures_from_the_encoding_rules_come_from_headers_whatever_is_deferred() {
    // Covers: REQ-PARSE-0013, REQ-ENC-0009
    // An odd-length Patient's Name between two others.
    let mut dataset = Vec::new();
    let put = |tag: Tag, vr: &[u8; 2], value: &[u8], out: &mut Vec<u8>| {
        out.extend_from_slice(&tag.group.to_le_bytes());
        out.extend_from_slice(&tag.element.to_le_bytes());
        out.extend_from_slice(vr);
        out.extend_from_slice(&u16::try_from(value.len()).expect("fits").to_le_bytes());
        out.extend_from_slice(value);
    };
    put(tags::SOP_CLASS_UID, b"UI", b"1.2.3\0", &mut dataset);
    put(tags::PATIENT_NAME, b"PN", b"DOE", &mut dataset);
    put(tags::PATIENT_ID, b"LO", b"12", &mut dataset);
    let bytes = part10(EXPLICIT, &dataset);

    let eager = read_file(&bytes).expect("reads");
    assert_eq!(eager.warnings.len(), 1);
    let read = read_file_from(&mut Cursor::new(&bytes), deferring(0)).expect("reads");
    assert_eq!(read.warnings, eager.warnings);
    let loaded = read
        .dataset
        .load_deferred(&mut Cursor::new(&bytes))
        .expect("loads");
    assert_eq!(loaded, eager.dataset, "as it is, unpadded");

    let strict = deferring(0).with_strict(true);
    assert_eq!(
        read_file_from(&mut Cursor::new(&bytes), strict).unwrap_err(),
        read_file_with(&bytes, ReadOptions::new().with_strict(true)).unwrap_err()
    );
    let recovered = read_file_recovering_from(&mut Cursor::new(&bytes), strict).expect("reads");
    let eagerly =
        read_file_recovering(&bytes, ReadOptions::new().with_strict(true)).expect("reads");
    assert_eq!(recovered.diagnostics, eagerly.diagnostics);
    assert_eq!(recovered.diagnostics[0].code, ErrorCode::OddLength);
}

// ---- What the APIs beside the reader do with what it left unread ----

#[test]
fn a_file_read_with_deferred_values_cannot_be_written_or_encoded_until_loaded() {
    // Covers: REQ-PARSE-0013
    let bytes = explicit_file(&sample(false));
    // Even the SOP Class UID the writer wants is left unread, and that is what it says.
    let read = read_file_with(&bytes, deferring(0)).expect("reads");
    assert_eq!(
        write_file(&read, EXPLICIT, WriteOptions::new()).map(|written| written.bytes),
        Err(dcmkit::parser::WriteError::DeferredValue {
            tag: tags::SOP_CLASS_UID
        })
    );
    assert!(
        dcmkit::object::json::Json::dataset(&read.dataset)
            .to_json()
            .is_err()
    );
    assert!(
        !dcmkit::object::listing::Listing::file(&read)
            .to_string()
            .is_empty()
    );
}

// ---- Defects, hostile lengths and failing sources ----

/// A file whose encapsulated Pixel Data has a Basic Offset Table of `table` bytes and one
/// fragment, then an element.
fn with_offset_table(table: &[u8]) -> Vec<u8> {
    let mut dataset = Vec::new();
    let item = |tag: Tag, value: &[u8], out: &mut Vec<u8>| {
        out.extend_from_slice(&tag.group.to_le_bytes());
        out.extend_from_slice(&tag.element.to_le_bytes());
        out.extend_from_slice(&length(value).to_le_bytes());
        out.extend_from_slice(value);
    };
    dataset.extend_from_slice(&tags::PIXEL_DATA.group.to_le_bytes());
    dataset.extend_from_slice(&tags::PIXEL_DATA.element.to_le_bytes());
    dataset.extend_from_slice(b"OB\0\0\xFF\xFF\xFF\xFF");
    item(tags::ITEM, table, &mut dataset);
    item(tags::ITEM, &[0xAB; 4], &mut dataset);
    item(tags::SEQUENCE_DELIMITATION_ITEM, &[], &mut dataset);
    part10(jpeg(), &dataset)
}

#[test]
fn an_offset_table_of_broken_length_is_diagnosed_from_its_length_and_loads_as_empty() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0012
    let bytes = with_offset_table(&[1, 2, 3, 4, 5, 6]);
    let eager = read_file_recovering(&bytes, ReadOptions::new()).expect("reads");
    assert_eq!(eager.diagnostics.len(), 1);
    assert_eq!(eager.diagnostics[0].code, ErrorCode::InvalidOffsetTable);

    for read in [
        read_file_recovering_from(&mut Cursor::new(&bytes), deferring(1024)).expect("reads"),
        read_file_recovering(&bytes, deferring(1024)).expect("reads"),
    ] {
        assert_eq!(read.diagnostics, eager.diagnostics);
        assert_eq!(read.stopped_at, None);
        let pixels = read.file.dataset.get(tags::PIXEL_DATA).expect("present");
        let Value::DeferredEncapsulated(data) = &pixels.value else {
            panic!("{pixels:?}")
        };
        assert_eq!(data.offset_table.length, 0, "recorded empty");
        assert_eq!(
            data.load_offset_table(&mut Cursor::new(&bytes)).unwrap(),
            [0_u32; 0]
        );
        let loaded = read
            .file
            .dataset
            .load_deferred(&mut Cursor::new(&bytes))
            .expect("loads");
        assert_eq!(loaded, eager.file.dataset);
    }

    // A read that does not recover fails on it, as without a threshold.
    assert_eq!(
        read_file_from(&mut Cursor::new(&bytes), deferring(1024)),
        read_file(&bytes).map(DicomFile::into_owned)
    );
}

#[test]
fn hostile_lengths_fail_before_any_read_of_them() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0006
    let huge = 0xFFFF_FFFE_u32;
    let mut value = Vec::new();
    value.extend_from_slice(&tags::PIXEL_DATA.group.to_le_bytes());
    value.extend_from_slice(&tags::PIXEL_DATA.element.to_le_bytes());
    value.extend_from_slice(b"OW\0\0");
    value.extend_from_slice(&huge.to_le_bytes());
    let mut sequence = Vec::new();
    sequence.extend_from_slice(&tags::VOILUT_SEQUENCE.group.to_le_bytes());
    sequence.extend_from_slice(&tags::VOILUT_SEQUENCE.element.to_le_bytes());
    sequence.extend_from_slice(b"SQ\0\0");
    sequence.extend_from_slice(&huge.to_le_bytes());
    let mut fragment = with_offset_table(&[]);
    let at = fragment.len() - 8 - 4 - 4;
    fragment[at..at + 4].copy_from_slice(&huge.to_le_bytes());

    for bytes in [
        part10(EXPLICIT, &value),
        part10(EXPLICIT, &sequence),
        fragment,
    ] {
        for options in [ReadOptions::new(), deferring(16)] {
            let mut source = Counting::new(Cursor::new(&bytes));
            let error = read_file_from(&mut source, options).expect_err("hostile");
            assert_eq!(
                Err(error.clone()),
                read_file_with(&bytes, options).map(drop)
            );
            assert_eq!(error.code(), ErrorCode::UnexpectedEof, "{error}");
            assert!(source.largest <= bytes.len(), "{}", source.largest);
            assert!(
                source.read < 2 * offset(bytes.len()) + 16,
                "{}",
                source.read
            );
        }
    }

    // The File Meta group is not read for a length that cannot be there: its end is looked for
    // header by header, and a group that the input ends inside is cut short.
    let mut hostile = part10(EXPLICIT, &[]);
    hostile[140..144].copy_from_slice(&huge.to_le_bytes());
    for options in [ReadOptions::new(), ReadOptions::new().with_strict(true)] {
        let mut source = Counting::new(Cursor::new(&hostile));
        let error = read_file_from(&mut source, options).expect_err("hostile");
        assert_eq!(Err(error), read_file_with(&hostile, options).map(drop));
        assert!(source.largest <= 132, "{}", source.largest);
        assert!(source.read < 2 * offset(hostile.len()), "{}", source.read);
    }

    // Followed by an element of another group, the group ends there (PS3.10 §7.1), and is read
    // once its end is found.
    let mut dataset = Vec::new();
    put_element(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"DOE^JOHN",
        EXPLICIT,
        &mut dataset,
    );
    let mut hostile = part10(EXPLICIT, &dataset);
    hostile[140..144].copy_from_slice(&huge.to_le_bytes());
    let mut source = Counting::new(Cursor::new(&hostile));
    let read = read_file_from(&mut source, ReadOptions::new()).expect("read past");
    assert_eq!(
        Ok(&read),
        read_file(&hostile).map(DicomFile::into_owned).as_ref()
    );
    assert_eq!(read.meta.transfer_syntax(), Some(EXPLICIT));
    assert_eq!(read.dataset.len(), 1);
    let [warning] = &read.warnings[..] else {
        panic!("{:?}", read.warnings)
    };
    assert!(matches!(
        warning.kind,
        WarningKind::FileMetaGroupLengthMismatch { declared, .. } if declared == huge
    ));
    assert!(source.largest <= hostile.len(), "{}", source.largest);
    assert!(source.read < 3 * offset(hostile.len()), "{}", source.read);
}

#[test]
fn a_failing_source_is_an_io_error_or_with_recovery_a_stop_with_a_diagnostic() {
    // Covers: REQ-PARSE-0013
    let (_, _, bytes) = cases().swap_remove(2);
    let eager = read_file(&bytes).expect("reads");
    let source = |fail_at| Failing {
        inner: Cursor::new(bytes.clone()),
        fail_at,
    };
    let len = offset(bytes.len());
    let step = if cfg!(miri) { 61 } else { 1 };
    let mut stops = 0;
    for fail_at in (0..=len).step_by(step) {
        for options in [
            ReadOptions::new(),
            deferring(16),
            deferring(16).with_allow_raw(true),
        ] {
            match read_file_from(&mut source(fail_at), options) {
                // Nothing left to read at or past the failure: it was skipped, if anything.
                Ok(read) => assert_eq!(read, read_file_with(&bytes, options).expect("reads")),
                Err(error) => {
                    assert!(matches!(error, ParseError::Io { .. }), "{error}");
                    assert_eq!(error.code(), ErrorCode::Io);
                }
            }
            let recovered = read_file_recovering_from(&mut source(fail_at), options);
            let Ok(recovered) = recovered else {
                // Nothing to recover: the source failed before the input was recognized.
                assert!(fail_at < 132, "{recovered:?}");
                continue;
            };
            if recovered.diagnostics.is_empty() {
                let whole = read_file_recovering(&bytes, options).expect("reads");
                assert_eq!(recovered, whole.into_owned());
                continue;
            }
            stops += 1;
            let [diagnostic] = &recovered.diagnostics[..] else {
                panic!("{:?}", recovered.diagnostics)
            };
            assert_eq!(diagnostic.code, ErrorCode::Io);
            assert!(diagnostic.message.contains("disk gone"), "{diagnostic}");
            assert!(recovered.stopped_at.is_some());
            // What was decoded so far is what was before the failure.
            for element in &recovered.file.dataset {
                let whole = eager.dataset.get(element.tag).expect("in the file");
                if element.items().is_none() && !element.is_deferred() {
                    assert_eq!(element, whole);
                }
            }
        }
    }
    let stops_expected = if cfg!(miri) { 4 } else { 100 };
    assert!(stops > stops_expected);
}

#[test]
fn a_source_that_shrinks_after_its_size_was_taken_is_an_io_error() {
    // Covers: REQ-PARSE-0013
    // It claims to be longer than it holds, so the lengths pass and the reads come up short.
    struct Shrinking(Cursor<Vec<u8>>);
    impl Read for Shrinking {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }
    impl Seek for Shrinking {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            let extra = matches!(pos, SeekFrom::End(0)).then_some(1024);
            let position = self.0.seek(pos)?;
            Ok(position + extra.unwrap_or(0))
        }
    }
    let bytes = native_multiframe(64);
    for options in [ReadOptions::new(), deferring(1024)] {
        let mut source = Shrinking(Cursor::new(bytes.clone()));
        let error = read_file_from(&mut source, options).expect_err("comes up short");
        assert!(
            matches!(
                error,
                ParseError::Io {
                    kind: ErrorKind::UnexpectedEof,
                    ..
                }
            ),
            "{error}"
        );
    }
}

#[test]
fn an_io_error_is_reported_with_its_kind_offset_and_message() {
    // Covers: REQ-PARSE-0013
    let bytes = native_multiframe(64);
    let eager = read_file(&bytes).expect("reads");
    let at = bytes
        .windows(4)
        .position(|window| window == [0xE0, 0x7F, 0x10, 0x00])
        .expect("Pixel Data");
    let mut source = Failing {
        inner: Cursor::new(bytes.clone()),
        fail_at: offset(at + 12),
    };
    let error = read_file_from(&mut source, ReadOptions::new()).unwrap_err();
    assert_eq!(
        error,
        ParseError::Io {
            offset: offset(at + 12),
            kind: ErrorKind::PermissionDenied,
            message: "disk gone".to_owned(),
        }
    );
    assert_eq!(error.offset(), offset(at + 12));
    assert_eq!(error.code().to_string(), "P0006");
    assert_eq!(
        error.to_string(),
        format!("I/O error at byte offset {}: disk gone", at + 12)
    );
    let token = TokenError::Io {
        offset: 7,
        kind: ErrorKind::Other,
        message: "gone".to_owned(),
    };
    assert_eq!(token.offset(), 7);
    assert_eq!(token.code(), ErrorCode::Io);
    assert_eq!(
        ParseError::from(token),
        ParseError::Io {
            offset: 7,
            kind: ErrorKind::Other,
            message: "gone".to_owned(),
        }
    );

    // Recovering, the file up to the element it failed in.
    source.inner.set_position(0);
    let recovered = read_file_recovering_from(&mut source, ReadOptions::new()).expect("reads");
    assert_eq!(recovered.stopped_at, Some(offset(at)));
    assert_eq!(
        recovered.file.dataset,
        before(&eager.dataset, tags::PIXEL_DATA)
    );
    assert!(!recovered.is_complete());
}

/// A source that fails once: its first read to reach byte `read_fails_at` delivers what is before
/// it, the next fails having delivered nothing, and it works from then on; so does its seek number
/// `seek_fails_at`, counted from zero.
struct FailingOnce {
    inner: Cursor<Vec<u8>>,
    read_fails_at: Option<u64>,
    seek_fails_at: Option<usize>,
}

impl FailingOnce {
    fn at_byte(bytes: &[u8], at: u64) -> Self {
        Self {
            inner: Cursor::new(bytes.to_vec()),
            read_fails_at: Some(at),
            seek_fails_at: None,
        }
    }

    fn at_seek(bytes: &[u8], at: usize) -> Self {
        Self {
            inner: Cursor::new(bytes.to_vec()),
            read_fails_at: None,
            seek_fails_at: Some(at),
        }
    }
}

impl Read for FailingOnce {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let position = self.inner.position();
        let Some(at) = self.read_fails_at.filter(|at| *at >= position) else {
            return self.inner.read(buf);
        };
        if at == position && !buf.is_empty() {
            self.read_fails_at = None;
            return Err(io::Error::new(ErrorKind::PermissionDenied, "a hiccup"));
        }
        let before = usize::try_from(at - position).unwrap_or(usize::MAX);
        let len = buf.len().min(before);
        self.inner.read(&mut buf[..len])
    }
}

impl Seek for FailingOnce {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self.seek_fails_at {
            Some(0) => {
                self.seek_fails_at = None;
                Err(io::Error::new(ErrorKind::PermissionDenied, "a hiccup"))
            }
            Some(left) => {
                self.seek_fails_at = Some(left - 1);
                self.inner.seek(pos)
            }
            None => self.inner.seek(pos),
        }
    }
}

/// A failure of `source()` in a read of `bytes` is an I/O error, with recovery a stop with its
/// diagnostic, or reaches nothing that matters: never a defect that the same bytes in memory do
/// not have.
fn assert_only_io_errors(bytes: &[u8], options: ReadOptions, source: impl Fn() -> FailingOnce) {
    match read_file_from(&mut source(), options) {
        Ok(read) => assert_eq!(read, read_file_with(bytes, options).expect("reads")),
        Err(error) if error.code() == ErrorCode::Io => {}
        Err(error) => assert_eq!(Some(error), read_file_with(bytes, options).err()),
    }
    match read_file_recovering_from(&mut source(), options) {
        Ok(read) if read.diagnostics.is_empty() => {
            let whole = read_file_recovering(bytes, options).expect("reads");
            assert_eq!(read, whole.into_owned());
        }
        Ok(read) => {
            let [diagnostic] = &read.diagnostics[..] else {
                panic!("{:?}", read.diagnostics)
            };
            assert_eq!(diagnostic.code, ErrorCode::Io, "{diagnostic}");
            assert!(read.stopped_at.is_some());
        }
        Err(error) if error.code() == ErrorCode::Io => {}
        Err(error) => assert_eq!(Some(error), read_file_recovering(bytes, options).err()),
    }
}

#[test]
fn a_failure_inside_the_group_length_tag_is_an_io_error_not_a_format_defect() {
    // Covers: REQ-PARSE-0013
    let bytes = native_multiframe(64);
    for at in 132..136 {
        let error = read_file_from(&mut FailingOnce::at_byte(&bytes, at), ReadOptions::new())
            .expect_err("it failed");
        assert_eq!(error.code(), ErrorCode::Io, "{error}");
        assert_eq!(error.code().to_string(), "P0006");
        assert_eq!(error.offset(), 132);

        let recovered =
            read_file_recovering_from(&mut FailingOnce::at_byte(&bytes, at), ReadOptions::new())
                .expect("recognized");
        assert_eq!(
            recovered.diagnostics.len(),
            1,
            "{:?}",
            recovered.diagnostics
        );
        assert_eq!(recovered.diagnostics[0].code, ErrorCode::Io);
        assert_eq!(recovered.diagnostics[0].offset, 132);
        assert_eq!(recovered.stopped_at, Some(132));
    }
}

#[test]
fn a_failure_in_a_raw_probe_is_an_io_error_not_an_unrecognized_encoding() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0007
    // Shorter than the preamble and magic, so the probe is the first to read it.
    let set = set_of([bytes_element(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"DOE^JOHN".to_vec(),
    )]);
    let bytes = encoded(&set, IMPLICIT, SequenceLength::Defined);
    assert!(bytes.len() < 132);
    let raw = ReadOptions::new().with_allow_raw(true);
    assert!(read_file_with(&bytes, raw).is_ok());
    for at in 0..8 {
        let source = || FailingOnce::at_byte(&bytes, at);
        let error = read_file_from(&mut source(), raw).expect_err("it failed");
        assert_eq!(error.code(), ErrorCode::Io, "{error}");
        let error = read_file_recovering_from(&mut source(), raw).expect_err("not recognized");
        assert_eq!(error.code(), ErrorCode::Io, "{error}");
    }
}

#[test]
fn a_failure_past_the_probe_in_a_leading_meta_group_is_met_recognizing_the_input() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0007
    // More group-0002 elements than the probe looks at. Recognizing a bare data set led by group
    // 0002 finds where its File Meta Information ends, as a Part-10 file's (REQ-PARSE-0017), so
    // it is the first to reach the last one: a failure there fails recognizing the input, which
    // then is not recognized, as the source failed.
    let mut bytes = Vec::new();
    for element in 0..12_u16 {
        let tag = Tag::new(0x0002, 0x0100 + element);
        bytes.extend_from_slice(&tag.group.to_le_bytes());
        bytes.extend_from_slice(&tag.element.to_le_bytes());
        bytes.extend_from_slice(b"LO\x10\0");
        bytes.extend_from_slice(&[b'a'; 16]);
    }
    bytes.extend_from_slice(&encoded(
        &set_of([bytes_element(
            tags::PATIENT_NAME,
            Vr::Pn,
            b"DOE^JOHN".to_vec(),
        )]),
        EXPLICIT,
        SequenceLength::Defined,
    ));
    let raw = ReadOptions::new().with_allow_raw(true);
    assert!(read_file_with(&bytes, raw).is_ok());
    // In the header of the ninth element, past the head of the file and all the probe reads.
    let ninth = 8 * 24;
    for at in ninth..ninth + 8 {
        let error = read_file_recovering_from(&mut FailingOnce::at_byte(&bytes, at), raw)
            .expect_err("not recognized");
        assert_eq!(error.code(), ErrorCode::Io, "at {at}: {error}");
    }
    // And wherever else in the file it fails.
    for at in 0..=offset(bytes.len()) {
        assert_only_io_errors(&bytes, raw, || FailingOnce::at_byte(&bytes, at));
    }
}

#[test]
fn a_single_failure_anywhere_is_never_taken_for_a_defect_of_the_input() {
    // Covers: REQ-PARSE-0013
    let (_, _, explicit) = cases().swap_remove(2);
    let bare = encoded(&sample(false), EXPLICIT, SequenceLength::Defined);
    let files = [explicit, bare, deflated_file()];
    let option_sets = [
        ReadOptions::new().with_allow_raw(true),
        deferring(16).with_allow_raw(true),
        deferring(16).with_stop_before(tags::PIXEL_DATA),
    ];
    for bytes in &files {
        let step = if cfg!(miri) { 61 } else { 1 };
        for at in (0..=offset(bytes.len())).step_by(step) {
            for options in option_sets {
                assert_only_io_errors(bytes, options, || FailingOnce::at_byte(bytes, at));
            }
        }
        for at in (0..256).step_by(step) {
            for options in option_sets {
                assert_only_io_errors(bytes, options, || FailingOnce::at_seek(bytes, at));
            }
        }
    }
}

// ---- Raw input ----

/// Bytes with no structure a candidate encoding could take for a data set for long.
fn garbage(position: u64) -> u8 {
    let mixed = position.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    mixed.to_le_bytes()[3]
}

#[test]
fn a_huge_input_that_is_no_dicom_costs_a_bounded_probe() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0007
    let terabyte = 1024 * 1024 * 1024 * 1024;
    let mut source = Virtual::new(terabyte, garbage);
    let raw = ReadOptions::new().with_allow_raw(true);
    assert_eq!(
        read_file_from(&mut source, raw),
        Err(ParseError::UnrecognizedEncoding {
            offset: 0,
            part: EncodingPart::Dataset,
        })
    );
    assert!(source.read < 1024, "{} bytes read", source.read);

    let mut source = Virtual::new(terabyte, garbage);
    assert_eq!(
        read_file_recovering_from(&mut source, raw).map(drop),
        Err(ParseError::UnrecognizedEncoding {
            offset: 0,
            part: EncodingPart::Dataset,
        })
    );
    assert!(source.read < 1024, "{} bytes read", source.read);

    let mut source = Virtual::new(terabyte, garbage);
    assert_eq!(
        read_file_from(&mut source, ReadOptions::new()),
        Err(ParseError::MissingMagic { offset: 128 })
    );
    assert_eq!(source.read, 132);
}

#[test]
fn a_bare_data_set_is_inferred_from_a_source_without_reading_its_values() {
    // Covers: REQ-PARSE-0013, REQ-PARSE-0007
    let len = if cfg!(miri) {
        64 * 1024
    } else {
        4 * 1024 * 1024
    };
    let set = set_of([
        bytes_element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100".to_vec()),
        bytes_element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
        bytes_element(tags::PIXEL_DATA, Vr::Ow, vec![0x5A; len]),
    ]);
    for ts in [IMPLICIT, EXPLICIT, BIG_ENDIAN] {
        let bytes = encoded(&set, ts, SequenceLength::Defined);
        let options = deferring(1024).with_allow_raw(true);
        let mut source = Counting::new(Cursor::new(&bytes));
        let read = read_file_from(&mut source, options).expect("reads");
        assert!(source.read < 1024, "{ts:?}: {}", source.read);
        assert!(matches!(read.origin, Origin::Raw { inferred, .. } if inferred == ts));
        assert_eq!(
            Ok(&read),
            read_file_with(&bytes, options).as_ref(),
            "{ts:?}"
        );
        let loaded = read
            .dataset
            .load_deferred(&mut Cursor::new(&bytes))
            .expect("loads");
        assert_eq!(
            loaded
                .get(tags::PIXEL_DATA)
                .and_then(DataElement::value_bytes),
            Some(&vec![0x5A; len][..])
        );
    }
}

// ---- Generated data sets ----

/// Dictionary tags of values and of sequences, past the File Meta group.
static VALUE_TAGS: LazyLock<Vec<(Tag, Vr)>> = LazyLock::new(|| {
    dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| entry.tag.group > 0x0002 && entry.tag.group != 0xFFFE)
        .filter(|entry| entry.tag != tags::PIXEL_DATA)
        .filter_map(|entry| match entry.vr() {
            Some(Vr::Sq) => None,
            vr => Some((entry.tag, vr.unwrap_or(Vr::Un))),
        })
        .collect()
});

static SEQUENCE_TAGS: LazyLock<Vec<Tag>> = LazyLock::new(|| {
    dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| entry.vr() == Some(Vr::Sq))
        .map(|entry| entry.tag)
        .collect()
});

/// A generated element: a value of even length, or a sequence of items.
#[derive(Debug, Clone)]
enum Node {
    Value(Tag, Vr, Vec<u8>),
    Sequence(Tag, Vec<Vec<Node>>),
}

fn node() -> impl Strategy<Value = Node> {
    let value = (0..VALUE_TAGS.len(), 0..16_usize, any::<u8>()).prop_map(|(index, words, byte)| {
        let (tag, vr) = VALUE_TAGS[index];
        Node::Value(tag, vr, vec![byte; words * 4])
    });
    value.prop_recursive(2, 24, 3, |inner| {
        (
            0..SEQUENCE_TAGS.len(),
            prop::collection::vec(prop::collection::vec(inner, 0..3), 0..3),
        )
            .prop_map(|(index, items)| Node::Sequence(SEQUENCE_TAGS[index], items))
    })
}

fn built(nodes: &[Node]) -> Dataset<'static> {
    set_of(nodes.iter().map(|node| match node {
        Node::Value(tag, vr, value) => bytes_element(*tag, *vr, value.clone()),
        Node::Sequence(tag, items) => {
            let items = items.iter().map(|nodes| built(nodes)).collect();
            DataElement::sequence(*tag, items)
        }
    }))
}

/// The encodings a generated data set is written in; the last one holds encapsulated Pixel Data.
fn generated_file(nodes: &[Node], encoding: usize, undefined: bool) -> Vec<u8> {
    let mut set = built(nodes);
    let ts = match encoding {
        0 => IMPLICIT,
        1 => EXPLICIT,
        2 => BIG_ENDIAN,
        _ => {
            set.insert(DataElement::encapsulated_pixel_data(fragments()));
            jpeg()
        }
    };
    set.insert(bytes_element(
        tags::DATA_SET_TRAILING_PADDING,
        Vr::Ob,
        vec![0; 2],
    ));
    let form = if undefined {
        SequenceLength::Undefined
    } else {
        SequenceLength::Defined
    };
    part10(ts, &encoded(&set, ts, form))
}

proptest! {
    #[test]
    fn loading_a_generated_data_set_gives_the_eager_one(
        nodes in prop::collection::vec(node(), 0..8),
        encoding in 0..4_usize,
        undefined in any::<bool>(),
        threshold in prop_oneof![Just(0_u32), 1..80_u32],
    ) {
        // Covers: REQ-PARSE-0013
        let bytes = generated_file(&nodes, encoding, undefined);
        let eager = read_file(&bytes).expect("generated well-formed");
        let options = deferring(threshold);
        let read = read_file_from(&mut Cursor::new(&bytes), options).expect("reads");
        prop_assert_eq!(&read, &read_file_with(&bytes, options).expect("reads"));
        assert_loads_like(&read, &eager, &mut Cursor::new(&bytes));
    }

    #[test]
    fn stopping_a_generated_data_set_gives_the_eager_one_before_the_tag(
        nodes in prop::collection::vec(node(), 0..8),
        encoding in 0..4_usize,
        stop in 0..VALUE_TAGS.len(),
    ) {
        // Covers: REQ-PARSE-0013
        let stop = VALUE_TAGS[stop].0;
        let bytes = generated_file(&nodes, encoding, false);
        let eager = read_file(&bytes).expect("generated well-formed");
        let options = ReadOptions::new().with_stop_before(stop);
        let read = read_file_from(&mut Cursor::new(&bytes), options).expect("reads");
        prop_assert_eq!(&read.dataset, &before(&eager.dataset, stop));
        prop_assert_eq!(&read, &read_file_with(&bytes, options).expect("reads"));
    }

    #[test]
    fn a_damaged_file_reads_from_a_source_as_it_does_from_memory(
        nodes in prop::collection::vec(node(), 0..8),
        encoding in 0..4_usize,
        at in any::<prop::sample::Index>(),
        byte in any::<u8>(),
        cut in any::<prop::sample::Index>(),
        options in prop::sample::select(option_sets()),
    ) {
        // Covers: REQ-PARSE-0013, REQ-PARSE-0006
        let mut bytes = generated_file(&nodes, encoding, encoding == 1);
        let at = at.index(bytes.len());
        bytes[at] = byte;
        bytes.truncate(cut.index(bytes.len() + 1).max(at));
        assert_source_reads_as_memory(&bytes, options);
    }

    #[test]
    fn arbitrary_bytes_read_from_a_source_as_they_do_from_memory(
        bytes in prop::collection::vec(any::<u8>(), 0..512),
        options in prop::sample::select(option_sets()),
    ) {
        // Covers: REQ-PARSE-0013, REQ-PARSE-0006
        assert_source_reads_as_memory(&bytes, options);
    }
}
