use std::borrow::Cow;
use std::io::Cursor;
use std::ops::Range;

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use super::{FrameError, Frames};
use crate::object::{ByteRange, DeferredPixelData, EncapsulatedPixelData};

/// Encapsulated Pixel Data in both forms: as read, and left unread in `source`.
struct Both {
    eager: EncapsulatedPixelData<'static>,
    deferred: DeferredPixelData,
    source: Cursor<Vec<u8>>,
}

/// Pixel Data with this offset table and fragments of these lengths, no two of the same bytes.
/// Its source is laid out as items (PS3.5 Annex A.4), after a few bytes of something else.
fn both(table: &[u32], lengths: &[usize]) -> Both {
    let mut source = vec![0xEE; 5];
    let mut item = |value: &[u8]| {
        let length = u32::try_from(value.len()).unwrap();
        source.extend([0xFE, 0xFF, 0x00, 0xE0]);
        source.extend(length.to_le_bytes());
        let offset = u64::try_from(source.len()).unwrap();
        source.extend(value);
        ByteRange { offset, length }
    };
    let table_bytes: Vec<u8> = table.iter().flat_map(|entry| entry.to_le_bytes()).collect();
    let table_range = item(&table_bytes);
    let mut bytes = (0..=u8::MAX).cycle();
    let fragments: Vec<Vec<u8>> = lengths
        .iter()
        .map(|&length| bytes.by_ref().take(length).collect())
        .collect();
    let ranges = fragments.iter().map(|fragment| item(fragment)).collect();
    Both {
        eager: EncapsulatedPixelData::new(table.to_vec(), fragments),
        deferred: DeferredPixelData::new(table_range, ranges),
        source: Cursor::new(source),
    }
}

/// The offset of each fragment's item, as a Basic Offset Table counts them.
fn item_offsets(lengths: &[usize]) -> Vec<u32> {
    (0..lengths.len())
        .map(|index| {
            let before: usize = lengths[..index].iter().map(|length| length + 8).sum();
            u32::try_from(before).unwrap()
        })
        .collect()
}

/// The offset table for frames of fragments of these lengths.
fn table_of(frames: &[Vec<usize>]) -> Vec<u32> {
    let offsets = item_offsets(&frames.concat());
    let mut first = 0;
    frames
        .iter()
        .map(|frame| {
            let offset = offsets[first];
            first += frame.len();
            offset
        })
        .collect()
}

/// The rules once more, by looking each entry up among all fragments: the fragments of each frame.
fn model(
    table: &[u32],
    lengths: &[usize],
    number_of_frames: Option<usize>,
) -> Result<Vec<Range<usize>>, FrameError> {
    let fragments = lengths.len();
    if fragments == 0 {
        return Err(FrameError::NoFragments);
    }
    let starts = if table.is_empty() {
        match number_of_frames {
            None | Some(1) => vec![0],
            Some(n) if n == fragments => (0..n).collect(),
            Some(number_of_frames) => {
                return Err(FrameError::Unsettled {
                    fragments,
                    number_of_frames,
                });
            }
        }
    } else {
        let offsets = item_offsets(lengths);
        let mut starts: Vec<usize> = Vec::new();
        for (index, &offset) in table.iter().enumerate() {
            match offsets.iter().position(|&at| at == offset) {
                Some(start) if starts.last().is_none_or(|&last| last < start) => starts.push(start),
                _ => return Err(FrameError::BasicOffsetTableEntry { index, offset }),
            }
        }
        starts
    };
    let ends = starts.iter().skip(1).copied().chain([fragments]);
    Ok(starts
        .iter()
        .copied()
        .zip(ends)
        .map(|(a, b)| a..b)
        .collect())
}

/// `len`, `is_empty`, `get` and `iter` tell of the same frames.
fn assert_consistent<F: PartialEq + std::fmt::Debug>(frames: &Frames<'_, F>) {
    let listed: Vec<&[F]> = frames.iter().collect();
    assert_eq!(frames.len(), listed.len());
    assert_eq!(frames.is_empty(), listed.is_empty());
    for (index, frame) in listed.iter().enumerate() {
        assert_eq!(frames.get(index), Some(*frame));
    }
    for past in [listed.len(), listed.len() + 1, usize::MAX] {
        assert_eq!(frames.get(past), None);
    }
}

/// Frames of one to four fragments, each fragment of any small length, odd and empty included.
fn frames_of_fragments() -> impl Strategy<Value = Vec<Vec<usize>>> {
    vec(vec(0..12_usize, 1..5), 1..8)
}

#[derive(Debug, Clone)]
struct Case {
    table: Vec<u32>,
    lengths: Vec<usize>,
    number_of_frames: Option<usize>,
}

/// Fragments with a table that is valid more often than anything else, or empty, or a valid one
/// with a defect, or arbitrary; and a Number of Frames that fits or does not.
fn case() -> impl Strategy<Value = Case> {
    let layout = prop_oneof![
        1 => Just(Vec::new()),
        15 => frames_of_fragments(),
    ];
    let defect = (0..4_u8, any::<Index>(), 1..20_u32);
    layout
        .prop_flat_map(move |frames| {
            let valid = table_of(&frames);
            let damaged = (Just(valid.clone()), defect.clone()).prop_map(|(mut table, defect)| {
                let (kind, at, by) = defect;
                if !table.is_empty() {
                    let at = at.index(table.len());
                    match kind {
                        0 => table[at] += by,
                        1 => table[at] = table[at].saturating_sub(by),
                        2 => table.insert(at, table[at]),
                        _ => {
                            table.remove(at);
                        }
                    }
                }
                table
            });
            let table = prop_oneof![
                4 => Just(valid),
                2 => Just(Vec::new()),
                2 => damaged,
                1 => vec(0..80_u32, 0..6),
                1 => vec(any::<u32>(), 0..6),
            ];
            let lengths = frames.concat();
            let number_of_frames = prop_oneof![
                Just(None),
                Just(Some(1)),
                Just(Some(frames.len())),
                Just(Some(lengths.len())),
                (0..30_usize).prop_map(Some),
                any::<usize>().prop_map(Some),
            ];
            (table, Just(lengths), number_of_frames)
        })
        .prop_map(|(table, lengths, number_of_frames)| Case {
            table,
            lengths,
            number_of_frames,
        })
}

proptest! {
    #[test]
    fn a_deferred_frame_is_the_eager_one(case in case()) {
        // Covers: REQ-OBJ-0010, REQ-PARSE-0013
        let Case { table, lengths, number_of_frames } = case;
        let Both { eager, deferred, mut source } = both(&table, &lengths);
        let loaded_table = deferred.load_offset_table(&mut source).unwrap();
        prop_assert_eq!(&loaded_table, &table);

        let expected = model(&table, &lengths, number_of_frames);
        let eager_frames = eager.frames(number_of_frames);
        let deferred_frames = deferred.frames(&loaded_table, number_of_frames);
        prop_assert_eq!(eager.frame_count(number_of_frames), expected.as_ref().ok().map(Vec::len));
        match expected {
            Err(error) => {
                prop_assert_eq!(eager_frames, Err(error.clone()));
                prop_assert_eq!(deferred_frames, Err(error));
                prop_assert_eq!(eager.frame_fragments(0, number_of_frames), None);
            }
            Ok(expected) => {
                let eager_frames = eager_frames.unwrap();
                let deferred_frames = deferred_frames.unwrap();
                assert_consistent(&eager_frames);
                assert_consistent(&deferred_frames);
                prop_assert_eq!(eager_frames.len(), expected.len());
                prop_assert_eq!(deferred_frames.len(), expected.len());
                for (index, frame) in expected.iter().enumerate() {
                    let fragments = &eager.fragments[frame.clone()];
                    prop_assert_eq!(eager_frames.get(index), Some(fragments));
                    prop_assert_eq!(
                        eager.frame_fragments(index, number_of_frames),
                        Some(fragments)
                    );
                    let read: Vec<Cow<'_, [u8]>> = deferred_frames
                        .get(index)
                        .unwrap()
                        .iter()
                        .map(|range| Cow::Owned(range.read_from(&mut source).unwrap()))
                        .collect();
                    prop_assert_eq!(&read[..], fragments);
                }
                prop_assert_eq!(eager.frame_fragments(expected.len(), number_of_frames), None);
            }
        }
    }

    #[test]
    fn a_table_built_from_frames_gives_them_back(
        frames in frames_of_fragments(),
        number_of_frames in any::<Option<usize>>(),
    ) {
        // Covers: REQ-OBJ-0010, REQ-PARSE-0013
        let table = table_of(&frames);
        let Both { eager, deferred, .. } = both(&table, &frames.concat());

        let mut rest = &eager.fragments[..];
        let mut rest_ranges = &deferred.fragments[..];
        let mut expected = Vec::new();
        let mut expected_ranges = Vec::new();
        for frame in &frames {
            let (these, later) = rest.split_at(frame.len());
            expected.push(these);
            rest = later;
            let (these, later) = rest_ranges.split_at(frame.len());
            expected_ranges.push(these);
            rest_ranges = later;
        }

        let found = eager.frames(number_of_frames).unwrap();
        prop_assert_eq!(found.iter().collect::<Vec<_>>(), expected);
        let found = deferred.frames(&table, number_of_frames).unwrap();
        prop_assert_eq!(found.iter().collect::<Vec<_>>(), expected_ranges);
    }
}

#[test]
fn the_generated_cases_reach_every_outcome() {
    // What `a_deferred_frame_is_the_eager_one` is worth depends on this.
    let samples = if cfg!(miri) { 60 } else { 1000 };
    let (mut by_table, mut by_number, mut bad_entry, mut unsettled, mut none) = (0, 0, 0, 0, 0);
    let mut runner = TestRunner::deterministic();
    let strategy = case();
    for _ in 0..samples {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        match model(&case.table, &case.lengths, case.number_of_frames) {
            Ok(frames) if !case.table.is_empty() => {
                by_table += usize::from(frames.len() > 1 && case.lengths.len() > frames.len());
            }
            Ok(_) => by_number += 1,
            Err(FrameError::BasicOffsetTableEntry { .. }) => bad_entry += 1,
            Err(FrameError::Unsettled { .. }) => unsettled += 1,
            Err(FrameError::NoFragments) => none += 1,
            Err(error @ FrameError::BasicOffsetTableLength { .. }) => {
                panic!("the table is always the recorded one: {error}")
            }
        }
    }
    assert!(
        by_table > samples / 4,
        "{by_table} of several frames, one of several fragments"
    );
    assert!(by_number > samples / 20, "{by_number}");
    assert!(bad_entry > samples / 10, "{bad_entry}");
    assert!(unsettled > samples / 40, "{unsettled}");
    assert!(none > 0);
}

#[test]
fn fragments_before_the_first_entry_are_in_no_frame() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    let Both {
        eager, deferred, ..
    } = both(&[14, 26], &[6, 4, 2]);
    let frames = eager.frames(None).unwrap();
    assert!(
        frames
            .iter()
            .eq([&eager.fragments[1..2], &eager.fragments[2..]])
    );
    let frames = deferred.frames(&[14, 26], None).unwrap();
    assert!(
        frames
            .iter()
            .eq([&deferred.fragments[1..2], &deferred.fragments[2..]])
    );
}

#[test]
fn each_error_says_what_is_wrong() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    let error = |table: &[u32], lengths: &[usize], number_of_frames| {
        let Both {
            eager, deferred, ..
        } = both(table, lengths);
        let error = eager.frames(number_of_frames).unwrap_err();
        assert_eq!(deferred.frames(table, number_of_frames), Err(error.clone()));
        error
    };

    assert_eq!(error(&[], &[], None), FrameError::NoFragments);
    assert_eq!(error(&[0], &[], Some(1)), FrameError::NoFragments);

    // Fragments of 6, 4 and 2 bytes start at 0, 14 and 26, and end at 36.
    for (table, index, offset) in [
        (&[0, 15][..], 1, 15),
        (&[14, 0], 1, 0),
        (&[0, 14, 14], 2, 14),
        (&[0, 36], 1, 36),
        (&[0, 14, 26, 0], 3, 0),
        (&[1], 0, 1),
        (&[0, u32::MAX], 1, u32::MAX),
        // The first of several is reported.
        (&[0, 13, 27], 1, 13),
    ] {
        assert_eq!(
            error(table, &[6, 4, 2], Some(2)),
            FrameError::BasicOffsetTableEntry { index, offset },
            "{table:?}"
        );
    }

    for number_of_frames in [0, 2, 4, usize::MAX] {
        assert_eq!(
            error(&[], &[6, 4, 2], Some(number_of_frames)),
            FrameError::Unsettled {
                fragments: 3,
                number_of_frames,
            }
        );
    }

    assert_eq!(
        FrameError::NoFragments.to_string(),
        "the encapsulated Pixel Data has no fragments"
    );
    assert_eq!(
        error(&[0, 15], &[6, 4], None).to_string(),
        "entry 1 of the Basic Offset Table, 15, is not the offset of a fragment after the \
         previous entry's"
    );
    assert_eq!(
        error(&[], &[6, 4, 2], Some(2)).to_string(),
        "the Basic Offset Table is empty, and 3 fragments do not tell where each of 2 frames \
         starts"
    );
}

#[test]
fn a_table_that_is_not_the_recorded_one_is_refused() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    let refused = |deferred: &DeferredPixelData, table: &[u32], number_of_frames| {
        assert_eq!(
            deferred.frames(table, number_of_frames),
            Err(FrameError::BasicOffsetTableLength {
                recorded: deferred.offset_table.length,
                entries: table.len(),
            }),
            "{table:?}"
        );
    };

    // Two frames; without the table they would be one, or three.
    let two = both(&[0, 26], &[6, 4, 2]).deferred;
    assert_eq!(two.offset_table.length, 8);
    assert_eq!(two.frames(&[0, 26], None).unwrap().len(), 2);
    refused(&two, &[], None);
    refused(&two, &[], Some(3));
    refused(&two, &[0], None);
    refused(&two, &[0, 14, 26], None);

    let empty = both(&[], &[6, 4, 2]).deferred;
    refused(&empty, &[0], None);
    // Before the other rules.
    refused(&both(&[], &[]).deferred, &[0], None);

    // Lengths that are no whole number of entries, and one that no table passed here has.
    for recorded in [1, 3, 5, u32::MAX] {
        let mut broken = empty.clone();
        broken.offset_table.length = recorded;
        refused(&broken, &[], None);
        refused(&broken, &[0], None);
    }

    assert_eq!(
        two.frames(&[], None).unwrap_err().to_string(),
        "0 entries were passed for a Basic Offset Table of 8 bytes, 4 for each entry; pass what \
         `load_offset_table` returns"
    );
}

#[test]
fn extreme_ranges_neither_overflow_nor_cost_memory() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013, REQ-PARSE-0006
    let count = if cfg!(miri) { 100 } else { 100_000 };
    let huge = ByteRange {
        offset: u64::MAX,
        length: u32::MAX,
    };
    // The table is as long as recorded, and its offset as extreme as the others.
    let mut pixels = DeferredPixelData::new(huge, vec![huge; count]);
    let mut record = |entries: usize| {
        pixels.offset_table.length = u32::try_from(entries * 4).unwrap();
        pixels.clone()
    };

    // The second fragment starts past what an entry can say.
    let error = |index, offset| Err(FrameError::BasicOffsetTableEntry { index, offset });
    assert_eq!(
        record(1).frames(&[0], None).map(|frames| frames.len()),
        Ok(1)
    );
    assert_eq!(record(2).frames(&[0, u32::MAX], None), error(1, u32::MAX));
    assert_eq!(record(count).frames(&vec![0; count], None), error(1, 0));
    let pixels = record(0);

    for number_of_frames in [0, count - 1, count + 1, usize::MAX] {
        assert_eq!(
            pixels.frames(&[], Some(number_of_frames)),
            Err(FrameError::Unsettled {
                fragments: count,
                number_of_frames,
            })
        );
    }
    assert_eq!(pixels.frames(&[], Some(count)).unwrap().len(), count);
    assert_eq!(
        pixels.frames(&[], None).unwrap().get(0).unwrap().len(),
        count
    );
}

#[test]
fn offsets_that_pass_u64_saturate() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0006
    // No fragment is this long; the walk does not depend on it.
    let lengths = [u64::MAX, u64::MAX, 0];
    let found = Frames::find(&lengths, |&length| length, &[0, 7], None);
    assert_eq!(
        found,
        Err(FrameError::BasicOffsetTableEntry {
            index: 1,
            offset: 7
        })
    );
}
