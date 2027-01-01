use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::encoding::ByteOrder;
use crate::object::{
    ByteRange, DataElement, Dataset, DeferredValue, FrameError, FrameLayout, TextError, Value,
    ValueError,
};

const OFFSETS: Tag = tags::EXTENDED_OFFSET_TABLE;
const LENGTHS: Tag = tags::EXTENDED_OFFSET_TABLE_LENGTHS;

fn dataset<'a>(elements: impl IntoIterator<Item = DataElement<'a>>) -> Dataset<'a> {
    let mut dataset = Dataset::new();
    for element in elements {
        dataset.insert(element);
    }
    dataset
}

/// The layout of a data set with this Number of Frames alone.
fn frames(vr: Vr, value: &[u8]) -> Result<FrameLayout, FrameError> {
    let element = DataElement::bytes(tags::NUMBER_OF_FRAMES, vr, value);
    FrameLayout::of(&dataset([element]))
}

fn table(tag: Tag, entries: &[u64]) -> DataElement<'static> {
    let bytes: Vec<u8> = entries.iter().flat_map(|e| e.to_le_bytes()).collect();
    DataElement::bytes(tag, Vr::Ov, bytes)
}

fn unread(tag: Tag, vr: Vr) -> DataElement<'static> {
    let range = ByteRange {
        offset: 0,
        length: 8,
    };
    let value = Value::Deferred(DeferredValue::new(range, ByteOrder::LittleEndian));
    DataElement::new(tag, vr, value)
}

#[test]
fn a_number_of_frames_is_read_or_absent() {
    // Covers: REQ-OBJ-0010
    assert_eq!(FrameLayout::of(&Dataset::new()), Ok(FrameLayout::new()));
    for (value, expected) in [
        (&b"3 "[..], 3),
        (b" +3 ", 3),
        (b"12\0", 12),
        (b"1 \0", 1),
        (b"2147483647", 2_147_483_647),
    ] {
        let expected = FrameLayout::new().with_number_of_frames(expected);
        assert_eq!(frames(Vr::Is, value), Ok(expected), "{value:?}");
    }
    // Without a value: none given.
    for value in [&b""[..], b"  ", b"\0\0", b" \0"] {
        assert_eq!(frames(Vr::Is, value), Ok(FrameLayout::new()), "{value:?}");
    }
    assert_eq!(frames(Vr::Un, b""), Ok(FrameLayout::new()));
}

#[test]
fn a_number_of_frames_of_any_vr_without_a_value_is_none() {
    // Covers: REQ-OBJ-0010
    for vr in [
        Vr::Is,
        Vr::Un,
        Vr::Us,
        Vr::Ob,
        Vr::Ui,
        Vr::Lo,
        Vr::Ds,
        Vr::Ul,
    ] {
        assert_eq!(frames(vr, b""), Ok(FrameLayout::new()), "{vr:?}");
    }
    let mismatch = |actual| {
        Err(FrameError::Value {
            tag: tags::NUMBER_OF_FRAMES,
            source: ValueError::VrMismatch {
                expected: &[Vr::Is],
                actual,
            },
        })
    };
    for value in [&b" "[..], b"\0", b"\0\0", b" \0", b"\0 "] {
        for vr in [Vr::Is, Vr::Lo, Vr::Ds, Vr::Ui] {
            assert_eq!(
                frames(vr, value),
                Ok(FrameLayout::new()),
                "{vr:?} {value:?}"
            );
        }
        // A UI of padding only is no value either (PS3.5 §6.2), as in PixelDescription. Where the
        // field is no character string the library pads, it is a value of the wrong VR.
        for vr in [Vr::Un, Vr::Us, Vr::Ob, Vr::Ul] {
            assert_eq!(frames(vr, value), mismatch(vr), "{vr:?} {value:?}");
        }
    }
}

#[test]
fn a_damaged_number_of_frames_is_an_error() {
    // Covers: REQ-OBJ-0010
    let tag = tags::NUMBER_OF_FRAMES;
    for (value, number) in [(&b"0 "[..], 0), (b"-1", -1), (b"-2147483648", i32::MIN)] {
        let error = Err(FrameError::NumberOfFrames { value: number });
        assert_eq!(frames(Vr::Is, value), error);
    }
    for (value, count) in [(&b"3\\4 "[..], 2), (b"3\\", 2), (b"\\2", 2), (b"\\\\", 3)] {
        let error = Err(FrameError::SeveralNumbersOfFrames { count });
        assert_eq!(frames(Vr::Is, value), error);
    }
    let parse = |source| ValueError::Parse {
        index: 0,
        vr: Vr::Is,
        source,
    };
    for (vr, value, source) in [
        (
            Vr::Is,
            &b"3.0 "[..],
            parse(TextError::InvalidCharacter { offset: 1 }),
        ),
        (Vr::Is, b"2147483648", parse(TextError::OutOfRange)),
        (
            Vr::Is,
            b"\xFF ",
            ValueError::InvalidEncoding {
                index: 0,
                offset: 0,
            },
        ),
        (
            Vr::Us,
            b"\x03\0",
            ValueError::VrMismatch {
                expected: &[Vr::Is],
                actual: Vr::Us,
            },
        ),
        (
            Vr::Un,
            b"3 ",
            ValueError::VrMismatch {
                expected: &[Vr::Is],
                actual: Vr::Un,
            },
        ),
    ] {
        assert_eq!(frames(vr, value), Err(FrameError::Value { tag, source }));
    }

    for (value, text) in [
        (
            &b"0 "[..],
            "Number of Frames (0028,0008) is 0, which is no number of frames",
        ),
        (
            b"3\\4",
            "Number of Frames (0028,0008) has 2 values, not one",
        ),
        (
            b"x ",
            "Number of Frames (0028,0008) is not valid: value 0 is not a valid IS value: \
             invalid character at offset 0",
        ),
    ] {
        assert_eq!(frames(Vr::Is, value).unwrap_err().to_string(), text);
    }
}

#[test]
fn an_extended_offset_table_is_read_with_its_lengths() {
    // Covers: REQ-OBJ-0010
    let set = dataset([table(OFFSETS, &[0, 14]), table(LENGTHS, &[6, 3])]);
    let expected = FrameLayout::new().with_extended_offset_table(vec![0, 14], vec![6, 3]);
    assert_eq!(FrameLayout::of(&set), Ok(expected.clone()));
    // The other VR of 64-bit unsigned integers, read as the accessor does.
    let mut uv = set.clone();
    let mut element = table(OFFSETS, &[0, 14]);
    element.vr = Vr::Uv;
    uv.insert(element);
    assert_eq!(FrameLayout::of(&uv), Ok(expected));
}

#[test]
fn a_damaged_extended_offset_table_is_an_error() {
    // Covers: REQ-OBJ-0010
    let error = |elements: [Option<DataElement<'static>>; 2]| {
        FrameLayout::of(&dataset(elements.into_iter().flatten())).unwrap_err()
    };
    let both = |offsets, lengths| error([Some(offsets), Some(lengths)]);
    let offsets = || table(OFFSETS, &[0, 14]);
    let lengths = || table(LENGTHS, &[6, 4]);

    let alone = error([Some(offsets()), None]);
    assert_eq!(
        alone,
        FrameError::ExtendedOffsetTableIncomplete {
            present: OFFSETS,
            missing: LENGTHS
        }
    );
    assert_eq!(
        alone.to_string(),
        "Extended Offset Table Lengths (7FE0,0002) is missing beside Extended Offset Table \
         (7FE0,0001)"
    );
    assert_eq!(
        error([None, Some(lengths())]),
        FrameError::ExtendedOffsetTableIncomplete {
            present: LENGTHS,
            missing: OFFSETS
        }
    );
    assert_eq!(
        both(table(OFFSETS, &[]), table(LENGTHS, &[])),
        FrameError::ExtendedOffsetTableEmpty
    );
    assert_eq!(
        both(offsets(), table(LENGTHS, &[])),
        FrameError::ExtendedOffsetTableLengthCount {
            offsets: 2,
            lengths: 0
        }
    );

    for tag in [OFFSETS, LENGTHS] {
        // `damaged` in the place of `tag`, beside the other as it should be.
        let with = |damaged: DataElement<'static>| {
            if tag == OFFSETS {
                both(damaged, lengths())
            } else {
                both(offsets(), damaged)
            }
        };
        assert_eq!(
            with(DataElement::bytes(tag, Vr::Ov, vec![0; 12])),
            FrameError::Value {
                tag,
                source: ValueError::LengthNotMultiple {
                    vr: Vr::Ov,
                    length: 12,
                    size: 8
                }
            }
        );
        for vr in [Vr::Un, Vr::Ob, Vr::Sv] {
            assert_eq!(
                with(DataElement::bytes(tag, vr, vec![0; 16])),
                FrameError::Value {
                    tag,
                    source: ValueError::VrMismatch {
                        expected: &[Vr::Uv, Vr::Ov],
                        actual: vr
                    }
                }
            );
        }
        assert_eq!(with(unread(tag, Vr::Ov)), FrameError::Deferred { tag });
    }
}

#[test]
fn what_was_not_read_is_not_absent() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    let tag = tags::NUMBER_OF_FRAMES;
    let left_unread = FrameLayout::of(&dataset([unread(tag, Vr::Is)])).unwrap_err();
    assert_eq!(left_unread, FrameError::Deferred { tag });
    assert_eq!(
        left_unread.to_string(),
        "the value of Number of Frames (0028,0008) was left unread; read it with \
         `DataElement::load` and put it in the data set first"
    );
    // Alone, a table left unread is not one without lengths.
    let table = FrameLayout::of(&dataset([unread(OFFSETS, Vr::Ov)]));
    assert_eq!(table, Err(FrameError::Deferred { tag: OFFSETS }));

    let read_up_to = |stop| {
        let mut set = dataset([]);
        set.set_unread_from(Some(stop));
        FrameLayout::of(&set)
    };
    for (stop, tag) in [
        (tags::ROWS, OFFSETS),
        (tag, tag),
        (OFFSETS, OFFSETS),
        (LENGTHS, LENGTHS),
    ] {
        assert_eq!(read_up_to(stop), Err(FrameError::NotReached { tag }));
    }
    assert_eq!(read_up_to(tags::PIXEL_DATA), Ok(FrameLayout::new()));
    assert_eq!(
        read_up_to(LENGTHS).unwrap_err().to_string(),
        "the data set was read in part, and Extended Offset Table Lengths (7FE0,0002) may be in \
         the rest"
    );
}
