use std::borrow::Cow;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::NativeFrames;
use crate::codecs::{NativeFrameError, PixelDescriptionError};
use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::encoding::{ByteOrder, TransferSyntax};
use crate::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, DicomFile,
    EncapsulatedPixelData, FileMeta, Value,
};
use crate::parser::{ReadOptions, WriteOptions, read_file_from, write_file};

/// The attributes of an image, of integer samples whose bits are all stored.
struct Shape {
    term: &'static str,
    samples: u16,
    rows: u16,
    columns: u16,
    bits: u16,
    frames: i32,
}

/// Grayscale images of `rows` by `columns`.
fn gray(rows: u16, columns: u16, bits: u16, frames: i32) -> Shape {
    Shape {
        term: "MONOCHROME2",
        samples: 1,
        rows,
        columns,
        bits,
        frames,
    }
}

impl Shape {
    fn attributes(&self) -> Dataset<'static> {
        let mut set = Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, self.samples),
            (tags::PLANAR_CONFIGURATION, 0),
            (tags::ROWS, self.rows),
            (tags::COLUMNS, self.columns),
            (tags::BITS_ALLOCATED, self.bits),
            (tags::BITS_STORED, self.bits),
            (tags::HIGH_BIT, self.bits - 1),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            set.set_u16s(tag, &[value]).unwrap();
        }
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, self.term)
            .unwrap();
        set.set_integers(tags::NUMBER_OF_FRAMES, &[self.frames])
            .unwrap();
        set
    }

    /// The image with Pixel Data of this value.
    fn with_ob(&self, value: impl Into<Cow<'static, [u8]>>) -> Dataset<'static> {
        let mut set = self.attributes();
        set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, value));
        set
    }
}

/// `set` with the value `range` of its source left unread.
fn deferred(
    mut set: Dataset<'static>,
    (tag, vr): (Tag, Vr),
    range: ByteRange,
    order: ByteOrder,
) -> Dataset<'static> {
    let value = Value::Deferred(DeferredValue::new(range, order));
    set.insert(DataElement::new(tag, vr, value));
    set
}

/// A source that records which of its bytes were read.
struct Recording {
    source: Cursor<Vec<u8>>,
    read: Vec<bool>,
}

impl Recording {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            read: vec![false; bytes.len()],
            source: Cursor::new(bytes),
        }
    }

    /// The positions read since the last call.
    fn take_read(&mut self) -> Vec<usize> {
        let read = (0..self.read.len()).filter(|at| self.read[*at]).collect();
        self.read.fill(false);
        read
    }
}

impl Read for Recording {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let at = usize::try_from(self.source.position()).unwrap();
        let count = self.source.read(buf)?;
        self.read[at..at + count].fill(true);
        Ok(count)
    }
}

impl Seek for Recording {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.source.seek(pos)
    }
}

/// A source that must not be touched.
struct Untouched;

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

/// Bit `at` of `bytes`, counted from the least significant of the first (PS3.5 §8.2).
fn bit(bytes: &[u8], at: usize) -> bool {
    bytes[at / 8] >> (at % 8) & 1 == 1
}

/// `value` with every whole word of `word` bytes reversed: its other byte order.
fn reversed(value: &[u8], word: usize) -> Vec<u8> {
    let words = value.chunks(word).map(|chunk| {
        let mut chunk = chunk.to_vec();
        if chunk.len() == word {
            chunk.reverse();
        }
        chunk
    });
    words.flatten().collect()
}

/// Where the pixel data is: the element, its VR, the length of the VR's words and Bits Allocated.
type Element = (Tag, Vr, usize, u16);

const ELEMENTS: [Element; 11] = [
    (tags::PIXEL_DATA, Vr::Ob, 1, 1),
    (tags::PIXEL_DATA, Vr::Ow, 2, 1),
    (tags::PIXEL_DATA, Vr::Ob, 1, 8),
    (tags::PIXEL_DATA, Vr::Ow, 2, 8),
    (tags::PIXEL_DATA, Vr::Ow, 2, 16),
    (tags::PIXEL_DATA, Vr::Ow, 2, 24),
    (tags::PIXEL_DATA, Vr::Ow, 2, 32),
    // Not what the standard has there, but read.
    (tags::PIXEL_DATA, Vr::Un, 1, 16),
    (tags::PIXEL_DATA, Vr::Of, 4, 8),
    (tags::FLOAT_PIXEL_DATA, Vr::Of, 4, 32),
    (tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od, 8, 64),
];

proptest! {
    #![proptest_config(proptest_config(1024, 8))]

    /// Every frame, for a value of any length: the same bytes from memory and from the source, of
    /// which nothing else is read, and those a look at each bit of the value gives.
    // Covers: REQ-CODEC-0002
    #[test]
    fn frames_are_the_bits_of_the_value_loaded_or_deferred(
        (tag, vr, word, bits) in select(&ELEMENTS[..]),
        color in any::<bool>(),
        (rows, columns) in (1_u16..7, 1_u16..7),
        frames in 1_i32..6,
        big_endian in any::<bool>(),
        // Cut anywhere, or complete with some bytes more.
        length in prop_oneof![any::<Index>().prop_map(Ok), (0_usize..12).prop_map(Err)],
        noise in vec(any::<u8>(), 64),
        before in 0_usize..9,
    ) {
        let shape = Shape {
            term: if color { "RGB" } else { "MONOCHROME2" },
            samples: if color { 3 } else { 1 },
            ..gray(rows, columns, bits, frames)
        };
        let frame_bits = [rows, columns, shape.samples, bits]
            .into_iter()
            .map(usize::from)
            .product::<usize>();
        let count = usize::try_from(frames).unwrap();
        let all = (frame_bits * count).div_ceil(8);
        let length = match length {
            Ok(cut) => cut.index(all + 1),
            Err(more) => all + more,
        };
        // No two parts of the value alike.
        let value: Vec<u8> = (0..length)
            .map(|at| noise[at % 64] ^ u8::try_from(at / 64 % 251).unwrap())
            .collect();

        let mut loaded = shape.attributes();
        loaded.insert(DataElement::bytes(tag, vr, value.clone()));
        let (order, encoded) = if big_endian {
            (ByteOrder::BigEndian, reversed(&value, word))
        } else {
            (ByteOrder::LittleEndian, value.clone())
        };
        let mut source = vec![0xEE; before];
        source.extend(encoded);
        source.extend([0xEE; 9]);
        let mut source = Recording::new(source);
        let range = ByteRange {
            offset: u64::try_from(before).unwrap(),
            length: u32::try_from(length).unwrap(),
        };
        let unread = deferred(shape.attributes(), (tag, vr), range, order);

        let eager = NativeFrames::of(&loaded).unwrap();
        let lazy = NativeFrames::of(&unread).unwrap();
        prop_assert_eq!(eager.len(), count);
        prop_assert_eq!(eager.iter().count(), count);
        prop_assert!(!eager.is_empty());
        let surplus = u64::try_from(length.saturating_sub(all + all % 2)).unwrap();
        prop_assert_eq!(eager.surplus_len(), surplus);
        prop_assert_eq!(lazy.surplus_len(), surplus);

        for index in 0..count {
            let end = (frame_bits * (index + 1)).div_ceil(8);
            if end > length {
                let numbers = (index, u64::try_from(end).unwrap(), u64::from(range.length));
                for result in [
                    eager.get(index),
                    eager.load(index, &mut Untouched),
                    lazy.get(index),
                    lazy.load(index, &mut Untouched),
                ] {
                    let Err(NativeFrameError::Truncated { index, needed, value_len }) = result
                    else {
                        panic!("{result:?}")
                    };
                    prop_assert_eq!((index, needed, value_len), numbers);
                }
                continue;
            }
            let frame = eager.get(index).unwrap();
            prop_assert_eq!(frame.len(), frame_bits.div_ceil(8));
            prop_assert_eq!(
                u64::try_from(frame.len()).unwrap(),
                eager.description().frame_len().unwrap()
            );
            for at in 0..frame.len() * 8 {
                let expected = at < frame_bits && bit(&value, frame_bits * index + at);
                prop_assert_eq!(bit(&frame, at), expected, "bit {} of frame {}", at, index);
            }
            prop_assert_eq!(&eager.load(index, &mut Untouched).unwrap(), &frame);

            prop_assert!(matches!(lazy.get(index), Err(NativeFrameError::Deferred)));
            prop_assert_eq!(&lazy.load(index, &mut source).unwrap(), &frame);
            // The bytes the frame is in, and in big endian the rest of the words they are in.
            let word = if big_endian { word } else { 1 };
            let start = frame_bits * index / 8 / word * word;
            let end = end.next_multiple_of(word).min(length);
            let expected: Vec<usize> = (before + start..before + end).collect();
            prop_assert_eq!(source.take_read(), expected, "read for frame {}", index);
        }
        for frames in [&eager, &lazy] {
            for index in [count, count + 1, usize::MAX] {
                let error = frames.load(index, &mut Untouched).unwrap_err();
                let NativeFrameError::NoSuchFrame { index: named, number_of_frames } = error
                else {
                    panic!("{error}")
                };
                prop_assert_eq!((named, number_of_frames), (index, count));
            }
        }
    }
}

/// A frame outlives the `NativeFrames` it came from, and is a copy only where it has to be.
// Covers: REQ-CODEC-0002
#[test]
fn a_frame_is_borrowed_unless_its_bits_have_to_change() {
    let borrowed = |set: &Dataset<'_>, index| {
        let value = set.get(tags::PIXEL_DATA).unwrap().value_bytes().unwrap();
        let frame = {
            let frames = NativeFrames::of(set).unwrap();
            frames.get(index).unwrap()
        };
        match frame {
            Cow::Borrowed(frame) => {
                assert!(value.as_ptr_range().contains(&frame.as_ptr()));
                true
            }
            Cow::Owned(_) => false,
        }
    };
    let bytes = gray(3, 3, 8, 2).with_ob(vec![0xFF; 18]);
    assert!(borrowed(&bytes, 0) && borrowed(&bytes, 1), "whole bytes");
    let whole = gray(2, 4, 1, 2).with_ob(vec![0xFF; 2]);
    assert!(borrowed(&whole, 0) && borrowed(&whole, 1), "8 bits each");

    // Four frames of 4 bits.
    let halves = gray(2, 2, 1, 4).with_ob(vec![0x0F, 0x0F]);
    assert!(borrowed(&halves, 0), "the bits after it are 0 already");
    assert!(!borrowed(&halves, 1), "shifted");
    assert!(borrowed(&halves, 2));
    let halves = gray(2, 2, 1, 4).with_ob(vec![0xFF, 0xFF]);
    assert!(
        !borrowed(&halves, 0),
        "the bits after it are the next frame"
    );
}

/// Pixels that share samples have two each, not the three of Samples per Pixel (PS3.3
/// §C.7.6.3.1.2).
// Covers: REQ-CODEC-0002
#[test]
fn frames_of_4_2_2_pixels_are_two_samples_a_pixel_apart() {
    let shape = Shape {
        term: "YBR_FULL_422",
        samples: 3,
        ..gray(1, 2, 8, 2)
    };
    let image = shape.with_ob(vec![1, 2, 3, 4, 5, 6, 7, 8]);
    let frames = NativeFrames::of(&image).unwrap();
    assert_eq!(*frames.get(0).unwrap(), [1, 2, 3, 4]);
    assert_eq!(*frames.get(1).unwrap(), [5, 6, 7, 8]);
    assert_eq!(frames.surplus_len(), 0);
}

// Covers: REQ-CODEC-0002
#[test]
fn one_byte_of_padding_is_no_surplus() {
    let surplus = |shape: &Shape, length| {
        let image = shape.with_ob(vec![0xFF; length]);
        NativeFrames::of(&image).unwrap().surplus_len()
    };
    // Three frames of 3 bytes: 9, padded to 10.
    let odd = gray(1, 3, 8, 3);
    let lengths = [0, 8, 9, 10, 11, 12, 140];
    let of_odd = [0, 0, 0, 0, 1, 2, 130];
    assert_eq!(lengths.map(|length| surplus(&odd, length)), of_odd);
    // Two frames of 5 bytes need none.
    let even = gray(1, 5, 8, 2);
    assert_eq!([9, 10, 11, 12].map(|n| surplus(&even, n)), [0, 0, 1, 2]);
    // 27 bits are 4 bytes, not 3 frames of 2 bytes.
    let bits = gray(3, 3, 1, 3);
    assert_eq!([4, 5, 6].map(|n| surplus(&bits, n)), [0, 1, 2]);
}

// Covers: REQ-CODEC-0002
#[test]
fn a_data_set_without_native_frames_says_why() {
    let shape = gray(2, 2, 8, 1);
    let why = |set: &Dataset<'_>| NativeFrames::of(set).unwrap_err();

    // Not that attributes are missing, which are not expected without pixel data.
    assert!(matches!(
        why(&Dataset::new()),
        NativeFrameError::NoPixelData
    ));
    assert!(matches!(
        why(&shape.attributes()),
        NativeFrameError::NoPixelData
    ));

    // Whatever the attributes are: these have no size in native form.
    let compressed = Shape {
        term: "YBR_PARTIAL_420",
        samples: 3,
        ..gray(2, 2, 8, 1)
    };
    let mut set = compressed.attributes();
    let data = EncapsulatedPixelData::new(vec![], vec![vec![0; 4]]);
    set.insert(DataElement::encapsulated_pixel_data(data));
    assert!(matches!(why(&set), NativeFrameError::Encapsulated));
    let value = Value::DeferredEncapsulated(DeferredPixelData::default());
    set.insert(DataElement::new(tags::PIXEL_DATA, Vr::Ob, value));
    assert!(matches!(why(&set), NativeFrameError::Encapsulated));

    let native = compressed.with_ob(vec![0; 6]);
    assert!(matches!(
        why(&native),
        NativeFrameError::Description(PixelDescriptionError::NoNativeSize { .. })
    ));

    let mut set = shape.with_ob(vec![0; 4]);
    set.insert(DataElement::bytes(
        tags::FLOAT_PIXEL_DATA,
        Vr::Of,
        vec![0; 16],
    ));
    assert!(matches!(
        why(&set),
        NativeFrameError::Description(PixelDescriptionError::SeveralPixelData { .. })
    ));

    let mut set = shape.with_ob(vec![0; 4]);
    set.remove(tags::ROWS);
    let missing = PixelDescriptionError::Missing { tag: tags::ROWS };
    let error = why(&set);
    assert_eq!(error.to_string(), missing.to_string());
    assert!(matches!(error, NativeFrameError::Description(e) if e == missing));

    let mut set = shape.attributes();
    set.insert(DataElement::sequence(tags::PIXEL_DATA, vec![]));
    assert!(matches!(why(&set), NativeFrameError::Sequence));
}

/// What `set` reads as from a file in `syntax`, and the file.
fn read_back(
    set: Dataset<'static>,
    syntax: TransferSyntax,
    options: ReadOptions,
) -> (Dataset<'static>, Cursor<Vec<u8>>) {
    let mut set = set;
    set.set_uid(tags::SOP_CLASS_UID, "1.2.3").unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4").unwrap();
    let file = DicomFile::new(FileMeta::default(), set);
    let written = write_file(&file, syntax, WriteOptions::new()).unwrap();
    let mut source = Cursor::new(written.bytes);
    let read = read_file_from(&mut source, options).unwrap();
    (read.dataset, source)
}

/// Pixel data that is not there because reading stopped before it is not taken for absent.
// Covers: REQ-CODEC-0002
#[test]
fn a_data_set_read_up_to_its_pixel_data_says_so() {
    let little = TransferSyntax::ExplicitVrLittleEndian;
    let of = |bits, stop: Option<Tag>| {
        let set = gray(2, 2, bits, 1).with_ob(vec![0; 16]);
        let options = stop.map_or(ReadOptions::new(), |tag| {
            ReadOptions::new().with_stop_before(tag)
        });
        let (set, _) = read_back(set, little, options);
        NativeFrames::of(&set).map(|frames| frames.len())
    };
    assert_eq!(of(8, None).unwrap(), 1);
    // Also where it is not known which element would hold it, for samples of 32 bits.
    for bits in [8, 32] {
        for stop in [tags::ROWS, tags::FLOAT_PIXEL_DATA, tags::PIXEL_DATA] {
            let error = of(bits, Some(stop)).unwrap_err();
            assert!(matches!(error, NativeFrameError::Unread), "{stop}: {error}");
        }
    }

    // Read further than pixel data can be: there is none.
    let mut set = gray(2, 2, 8, 1).attributes();
    let trailing = tags::DATA_SET_TRAILING_PADDING;
    set.insert(DataElement::bytes(trailing, Vr::Ob, vec![0; 2]));
    let options = ReadOptions::new().with_stop_before(trailing);
    let (set, _) = read_back(set, little, options);
    assert!(set.unread_from().is_some());
    let error = NativeFrames::of(&set).unwrap_err();
    assert!(matches!(error, NativeFrameError::NoPixelData), "{error}");
}

/// What a reader makes of a file in either byte order, of an image and of the icon in it.
// Covers: REQ-CODEC-0002
#[test]
fn frames_of_a_file_are_equal_in_both_byte_orders_loaded_and_deferred() {
    let pixels: Vec<u8> = (1..=28).collect();
    let icon: Vec<u8> = (101..=118).collect();
    for syntax in [
        TransferSyntax::ExplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
    ] {
        // Frames of 9 bytes in words of 2.
        let mut set = gray(3, 3, 8, 3).attributes();
        let value = DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, pixels.clone());
        set.insert(value);
        let mut item = gray(3, 3, 8, 2).attributes();
        item.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, icon.clone()));
        set.set_sequence(tags::ICON_IMAGE_SEQUENCE, vec![item])
            .unwrap();

        for threshold in [None, Some(16)] {
            let options = threshold.map_or(ReadOptions::new(), |length| {
                ReadOptions::new().with_defer_values_above(length)
            });
            let (set, mut source) = read_back(set.clone(), syntax, options);
            let item = set.item(tags::ICON_IMAGE_SEQUENCE, 0).unwrap();
            for (image, value) in [(&set, &pixels), (item, &icon)] {
                let element = image.get(tags::PIXEL_DATA).unwrap();
                assert_eq!(element.is_deferred(), threshold.is_some());
                let frames = NativeFrames::of(image).unwrap();
                for (index, expected) in value.chunks_exact(9).enumerate() {
                    let frame = frames.load(index, &mut source).unwrap();
                    assert_eq!(*frame, *expected, "{syntax:?}, frame {index}");
                }
            }
        }
    }
}

// Covers: REQ-CODEC-0002
#[test]
fn a_source_that_does_not_hold_the_frame_is_an_error() {
    let at = |offset| {
        let range = ByteRange { offset, length: 8 };
        let set = gray(2, 2, 8, 2).attributes();
        let place = (tags::PIXEL_DATA, Vr::Ow);
        deferred(set, place, range, ByteOrder::BigEndian)
    };
    let kind = |set: &Dataset<'_>, index| {
        let mut source = Cursor::new(vec![0; 10]);
        match NativeFrames::of(set).unwrap().load(index, &mut source) {
            Err(NativeFrameError::Read(error)) => Some(error.kind()),
            result => {
                result.unwrap();
                None
            }
        }
    };
    // The file has become shorter: what it still holds can be read.
    assert_eq!(kind(&at(4), 0), None);
    assert_eq!(kind(&at(4), 1), Some(io::ErrorKind::UnexpectedEof));
    // Offsets no source has.
    assert!(kind(&at(u64::MAX), 0).is_some());
    assert_eq!(
        kind(&at(u64::MAX), 1),
        Some(io::ErrorKind::UnexpectedEof),
        "past the end of a u64"
    );
}

/// The numbers of a damaged or hostile file cost nothing, and do not overflow.
// Covers: REQ-CODEC-0002
#[test]
fn the_largest_numbers_are_truncated_frames() {
    // More frames, and all their bits together would not fit a `u64`.
    let count = 1 << 29;
    let shape = gray(u16::MAX, u16::MAX, 8, count);
    let last = usize::try_from(count - 1).unwrap();
    let all = u64::from(u16::MAX).pow(2) << 29;
    let truncated = |set: &Dataset<'_>, length| {
        let frames = NativeFrames::of(set).unwrap();
        assert_eq!(frames.surplus_len(), 0);
        let error = frames.load(last, &mut Untouched).unwrap_err();
        let NativeFrameError::Truncated {
            index,
            needed,
            value_len,
        } = error
        else {
            panic!("{error}")
        };
        assert_eq!((index, needed, value_len), (last, all, length));
    };
    truncated(&shape.with_ob(vec![]), 0);
    let range = ByteRange {
        offset: u64::MAX,
        length: u32::MAX,
    };
    let place = (tags::PIXEL_DATA, Vr::Ow);
    let set = deferred(shape.attributes(), place, range, ByteOrder::BigEndian);
    truncated(&set, u64::from(u32::MAX));
}

// Covers: REQ-CODEC-0002
#[test]
fn the_text_of_an_error_names_the_frame() {
    let image = gray(2, 2, 8, 3).with_ob(vec![0; 10]);
    let frames = NativeFrames::of(&image).unwrap();
    assert_eq!(
        frames.get(2).unwrap_err().to_string(),
        "frame 2, counted from 0, ends 12 bytes into the pixel data, which has only 10"
    );
    assert_eq!(
        frames.get(3).unwrap_err().to_string(),
        "there is no frame 3, counted from 0, among 3"
    );
}
