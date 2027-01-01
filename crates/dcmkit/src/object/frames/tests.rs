use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::io::Cursor;
use std::ops::{Add, Range, Sub};

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use super::{FrameError, FrameLayout, Frames, OffsetTable};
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

/// The layout that gives a Number of Frames, or nothing.
fn numbered(number_of_frames: Option<usize>) -> FrameLayout {
    number_of_frames.map_or_else(FrameLayout::new, |number| {
        FrameLayout::new().with_number_of_frames(number)
    })
}

/// The entries of a Basic Offset Table as an Extended one has them.
fn extend(table: &[u32]) -> Vec<u64> {
    table.iter().map(|&entry| entry.into()).collect()
}

/// The length of each fragment, as Extended Offset Table Lengths.
fn as_lengths(lengths: &[usize]) -> Vec<u64> {
    lengths
        .iter()
        .map(|&length| u64::try_from(length).unwrap())
        .collect()
}

/// The rules once more, by looking each entry up among all fragments: the fragments of each frame.
fn model(case: &Case) -> Result<Vec<Range<usize>>, FrameError> {
    let fragments = case.lengths.len();
    if fragments == 0 {
        return Err(FrameError::NoFragments);
    }
    let basic = if case.table.is_empty() {
        None
    } else {
        Some(model_of_table(
            OffsetTable::Basic,
            &extend(&case.table),
            case,
        )?)
    };
    if let Some((offsets, lengths)) = &case.extended {
        if offsets.is_empty() {
            return Err(FrameError::ExtendedOffsetTableEmpty);
        }
        if offsets.len() != lengths.len() {
            return Err(FrameError::ExtendedOffsetTableLengthCount {
                offsets: offsets.len(),
                lengths: lengths.len(),
            });
        }
        let frames = model_of_table(OffsetTable::Extended, offsets, case)?;
        for (index, frame) in frames.iter().enumerate() {
            if frame.len() != 1 {
                return Err(FrameError::SeveralFragments {
                    index,
                    fragments: frame.len(),
                });
            }
            let fragment = as_lengths(&case.lengths)[frame.start];
            let length = lengths[index];
            // A bitstream of odd length, and the byte that makes it even.
            let padded = length % 2 == 1 && length.wrapping_add(1) == fragment;
            if length != fragment && !padded {
                return Err(FrameError::ExtendedOffsetTableLength {
                    index,
                    length,
                    fragment,
                });
            }
        }
        if let Some(basic) = basic
            && basic != frames
        {
            let start = |frames: &[Range<usize>], index: usize| frames.get(index).map(|f| f.start);
            let index = (0..frames.len())
                .find(|&index| start(&basic, index) != start(&frames, index))
                .unwrap();
            return Err(FrameError::OffsetTablesDisagree {
                index,
                basic: case.table.get(index).copied(),
                extended: offsets[index],
            });
        }
        return Ok(frames);
    }
    if let Some(basic) = basic {
        return Ok(basic);
    }
    match case.number_of_frames {
        None | Some(1) => Ok(ranges(&[0], fragments)),
        Some(n) if n == fragments => Ok((0..n).map(|index| index..index + 1).collect()),
        Some(number_of_frames) => Err(FrameError::Unsettled {
            fragments,
            number_of_frames,
        }),
    }
}

/// The rules for the entries of either table.
fn model_of_table(
    table: OffsetTable,
    entries: &[u64],
    case: &Case,
) -> Result<Vec<Range<usize>>, FrameError> {
    if let Some(number_of_frames) = case.number_of_frames
        && number_of_frames != entries.len()
    {
        return Err(FrameError::OffsetTableCount {
            table,
            entries: entries.len(),
            number_of_frames,
        });
    }
    if entries[0] != 0 {
        return Err(FrameError::OffsetTableStart {
            table,
            offset: entries[0],
        });
    }
    let offsets = extend(&item_offsets(&case.lengths));
    let mut starts: Vec<usize> = Vec::new();
    for (index, &offset) in entries.iter().enumerate() {
        match offsets.iter().position(|&at| at == offset) {
            Some(start) if starts.last().is_none_or(|&last| last < start) => starts.push(start),
            _ => {
                return Err(FrameError::OffsetTableEntry {
                    table,
                    index,
                    offset,
                });
            }
        }
    }
    Ok(ranges(&starts, case.lengths.len()))
}

/// From each start to the next, and from the last to `end`.
fn ranges(starts: &[usize], end: usize) -> Vec<Range<usize>> {
    let ends = starts.iter().skip(1).copied().chain([end]);
    starts
        .iter()
        .copied()
        .zip(ends)
        .map(|(a, b)| a..b)
        .collect()
}

/// `len`, `is_empty`, `get` and `iter` tell of the same frames.
fn assert_consistent<F: PartialEq + Debug>(frames: &Frames<'_, F>) {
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
    /// The Extended Offset Table and its lengths.
    extended: Option<(Vec<u64>, Vec<u64>)>,
}

impl Case {
    fn layout(&self) -> FrameLayout {
        let layout = numbered(self.number_of_frames);
        match self.extended.clone() {
            Some((offsets, lengths)) => layout.with_extended_offset_table(offsets, lengths),
            None => layout,
        }
    }
}

/// `values` with one of them changed, repeated or left out.
fn damaged<T>(values: Vec<T>) -> impl Strategy<Value = Vec<T>>
where
    T: Copy + Debug + Add<Output = T> + Sub<Output = T> + Ord + From<u8>,
{
    (0..4_u8, any::<Index>(), 1..20_u8).prop_map(move |(kind, at, by)| {
        let mut values = values.clone();
        if !values.is_empty() {
            let at = at.index(values.len());
            match kind {
                0 => values[at] = values[at] + by.into(),
                1 => values[at] = values[at] - values[at].min(by.into()),
                2 => values.insert(at, values[at]),
                _ => {
                    values.remove(at);
                }
            }
        }
        values
    })
}

/// Extended Offset Table Lengths for fragments of these lengths, some without a byte of padding.
fn extended_lengths(lengths: &[usize]) -> impl Strategy<Value = Vec<u64>> + use<> {
    let lengths = as_lengths(lengths);
    vec(any::<bool>(), lengths.len()).prop_map(move |odd| {
        let unpadded = |(&length, odd): (&u64, bool)| match length {
            0 => 0,
            length if odd && length % 2 == 0 => length - 1,
            length => length,
        };
        lengths.iter().zip(odd).map(unpadded).collect()
    })
}

/// No Extended Offset Table, or for `frames` one that is valid if each is one fragment, or one with
/// an entry for each fragment, or a valid one with a defect, or arbitrary.
fn extended(frames: &[Vec<usize>]) -> impl Strategy<Value = Option<(Vec<u64>, Vec<u64>)>> + use<> {
    let lengths = frames.concat();
    let offsets = extend(&item_offsets(&lengths));
    let first: Vec<usize> = frames.iter().map(|frame| frame[0]).collect();
    let valid = (Just(offsets), extended_lengths(&lengths)).boxed();
    let of_frames = (Just(extend(&table_of(frames))), extended_lengths(&first));
    let bad_offsets = valid
        .clone()
        .prop_flat_map(|(offsets, lengths)| (damaged(offsets), Just(lengths)));
    let bad_lengths = valid
        .clone()
        .prop_flat_map(|(offsets, lengths)| (Just(offsets), damaged(lengths)));
    // As many lengths as offsets, so that the offsets are looked at.
    let arbitrary = vec((prop_oneof![0..80_u64, any::<u64>()], any::<u64>()), 0..6)
        .prop_map(|entries| entries.into_iter().unzip());
    prop_oneof![
        8 => Just(None),
        8 => prop_oneof![
            5 => valid,
            2 => of_frames,
            2 => bad_offsets,
            2 => bad_lengths,
            1 => arbitrary,
        ]
        .prop_map(Some),
    ]
}

/// Fragments with a Basic Offset Table that is valid more often than anything else, or empty, or a
/// valid one with a defect, or arbitrary; a Number of Frames that fits or does not; and often an
/// Extended Offset Table.
fn case() -> impl Strategy<Value = Case> {
    let layout = prop_oneof![
        1 => Just(Vec::new()),
        20 => frames_of_fragments(),
        20 => vec(vec(0..12_usize, 1), 1..8),
    ];
    layout.prop_flat_map(|frames| {
        let valid = table_of(&frames);
        let lengths = frames.concat();
        // An entry for each of the first fragments: the last frame has the rest.
        let offsets = item_offsets(&lengths);
        let leading = any::<Index>().prop_map(move |last| match offsets.len() {
            0 => Vec::new(),
            count => offsets[..=last.index(count)].to_vec(),
        });
        let table = prop_oneof![
            4 => Just(valid.clone()),
            3 => Just(Vec::new()),
            1 => leading,
            2 => damaged(valid),
            1 => vec(0..80_u32, 0..6),
            1 => vec(any::<u32>(), 0..6),
        ];
        let number_of_frames = prop_oneof![
            6 => Just(None),
            1 => Just(Some(1)),
            4 => Just(Some(frames.len())),
            1 => Just(Some(lengths.len())),
            1 => (0..30_usize).prop_map(Some),
            1 => any::<usize>().prop_map(Some),
        ];
        (table, Just(lengths), number_of_frames, extended(&frames)).prop_map(
            |(table, lengths, number_of_frames, extended)| Case {
                table,
                lengths,
                number_of_frames,
                extended,
            },
        )
    })
}

proptest! {
    #[test]
    fn a_deferred_frame_is_the_eager_one(case in case()) {
        // Covers: REQ-OBJ-0010, REQ-PARSE-0013
        let Both { eager, deferred, mut source } = both(&case.table, &case.lengths);
        let loaded_table = deferred.load_offset_table(&mut source).unwrap();
        prop_assert_eq!(&loaded_table, &case.table);

        let layout = case.layout();
        let expected = model(&case);
        let eager_frames = eager.frames(&layout);
        let deferred_frames = deferred.frames(&loaded_table, &layout);
        prop_assert_eq!(eager.frame_count(&layout), expected.as_ref().ok().map(Vec::len));
        match expected {
            Err(error) => {
                prop_assert_eq!(eager_frames, Err(error.clone()));
                prop_assert_eq!(deferred_frames, Err(error));
                prop_assert_eq!(eager.frame_fragments(0, &layout), None);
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
                        eager.frame_fragments(index, &layout),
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
                prop_assert_eq!(eager.frame_fragments(expected.len(), &layout), None);
            }
        }
    }

    #[test]
    fn a_table_built_from_frames_gives_them_back(
        frames in frames_of_fragments(),
        numbered_frames in any::<bool>(),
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

        let layout = numbered(numbered_frames.then_some(frames.len()));
        let found = eager.frames(&layout).unwrap();
        prop_assert_eq!(found.iter().collect::<Vec<_>>(), expected);
        let found = deferred.frames(&table, &layout).unwrap();
        prop_assert_eq!(found.iter().collect::<Vec<_>>(), expected_ranges);
    }

    #[test]
    fn the_extended_offset_table_gives_the_frames_of_the_basic_one(
        (lengths, extended_lengths) in vec(0..12_usize, 1..12)
            .prop_flat_map(|lengths| (Just(lengths.clone()), extended_lengths(&lengths))),
        numbered_frames in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0010, REQ-PARSE-0013
        let table = item_offsets(&lengths);
        let with_basic = both(&table, &lengths);
        let without = both(&[], &lengths);
        let basic = numbered(numbered_frames.then_some(lengths.len()));
        let extended = basic
            .clone()
            .with_extended_offset_table(extend(&table), extended_lengths);

        let expected = with_basic.eager.frames(&basic).unwrap();
        prop_assert_eq!(expected.len(), lengths.len());
        prop_assert_eq!(without.eager.frames(&extended), Ok(expected.clone()));
        prop_assert_eq!(with_basic.eager.frames(&extended), Ok(expected.clone()));
        // The ranges of `with_basic` are further on in their source, by its table.
        let expected = with_basic.deferred.frames(&table, &basic).unwrap();
        prop_assert_eq!(with_basic.deferred.frames(&table, &extended), Ok(expected.clone()));
        let found = without.deferred.frames(&[], &extended).unwrap();
        assert_consistent(&found);
        prop_assert_eq!(found.starts, expected.starts);
    }
}

#[test]
fn the_generated_cases_reach_every_outcome() {
    // What `a_deferred_frame_is_the_eager_one` is worth depends on this.
    let samples = if cfg!(miri) { 400 } else { 2000 };
    let mut reached: BTreeMap<String, usize> = BTreeMap::new();
    let mut runner = TestRunner::deterministic();
    let strategy = case();
    for _ in 0..samples {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        let table = !case.table.is_empty();
        let outcome = match model(&case) {
            Ok(_) if case.extended.is_some() && table => "by both tables".to_owned(),
            Ok(_) if case.extended.is_some() => "by the Extended Offset Table".to_owned(),
            Ok(frames) if table && frames.len() > 1 && case.lengths.len() > frames.len() => {
                "by the Basic Offset Table, one of several fragments".to_owned()
            }
            Ok(_) if table => "by the Basic Offset Table".to_owned(),
            Ok(_) => "by the number".to_owned(),
            Err(FrameError::OffsetTableCount { table, .. }) => format!("count, {table}"),
            Err(FrameError::OffsetTableStart { table, .. }) => format!("start, {table}"),
            Err(FrameError::OffsetTableEntry { table, .. }) => format!("entry, {table}"),
            Err(FrameError::OffsetTablesDisagree { basic, .. }) => {
                format!("disagree, basic {}", basic.is_some())
            }
            Err(FrameError::NoFragments) => "no fragments".to_owned(),
            Err(FrameError::ExtendedOffsetTableEmpty) => "empty".to_owned(),
            Err(FrameError::ExtendedOffsetTableLengthCount { .. }) => "length count".to_owned(),
            Err(FrameError::SeveralFragments { .. }) => "several fragments".to_owned(),
            Err(FrameError::ExtendedOffsetTableLength { .. }) => "length".to_owned(),
            Err(FrameError::Unsettled { .. }) => "unsettled".to_owned(),
            Err(error) => panic!("no outcome of these cases: {error}"),
        };
        *reached.entry(outcome).or_default() += 1;
    }
    assert_eq!(reached.len(), 19, "{reached:#?}");
    // The draws of the runner depend on the width of `usize`: the rarest outcome, "empty", came 18 times
    // of 2000 on 64 bits and 8 times on 32.
    let fewest = if cfg!(miri) { 1 } else { samples / 400 };
    for (outcome, count) in &reached {
        assert!(*count >= fewest, "{outcome}: {reached:#?}");
    }
}

/// The error both forms give.
fn error(table: &[u32], lengths: &[usize], layout: &FrameLayout) -> FrameError {
    let Both {
        eager, deferred, ..
    } = both(table, lengths);
    let error = eager.frames(layout).unwrap_err();
    assert_eq!(deferred.frames(table, layout), Err(error.clone()));
    assert_eq!(eager.frame_count(layout), None);
    assert_eq!(eager.frame_fragments(0, layout), None);
    error
}

#[test]
fn each_error_says_what_is_wrong() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    let none = FrameLayout::new();
    assert_eq!(error(&[], &[], &none), FrameError::NoFragments);
    assert_eq!(
        error(&[0], &[], &numbered(Some(1))),
        FrameError::NoFragments
    );
    assert_eq!(
        error(
            &[],
            &[],
            &none.clone().with_extended_offset_table(vec![], vec![])
        ),
        FrameError::NoFragments
    );

    // The rules for both tables. Fragments of 6, 4 and 2 bytes start at 0, 14 and 26, and end
    // at 36.
    let lengths = [6, 4, 2];
    let in_table = |entries: &[u32], number_of_frames: Option<usize>| {
        let basic = error(entries, &lengths, &numbered(number_of_frames));
        let extended = numbered(number_of_frames)
            .with_extended_offset_table(extend(entries), vec![1; entries.len()]);
        [basic, error(&[], &lengths, &extended)]
    };
    let tables = [OffsetTable::Basic, OffsetTable::Extended];
    for (entries, index, offset) in [
        (&[0, 15][..], 1, 15),
        (&[0, 14, 14], 2, 14),
        (&[0, 0], 1, 0),
        (&[0, 26, 14], 2, 14),
        (&[0, 36], 1, 36),
        (&[0, 14, 26, 0], 3, 0),
        (&[0, u32::MAX], 1, u32::MAX),
        // The first of several is reported.
        (&[0, 13, 27], 1, 13),
    ] {
        for number_of_frames in [None, Some(entries.len())] {
            let expected = tables.map(|table| FrameError::OffsetTableEntry {
                table,
                index,
                offset: offset.into(),
            });
            assert_eq!(in_table(entries, number_of_frames), expected, "{entries:?}");
        }
    }
    // Entries that name a fragment, or none.
    for entries in [&[14, 26][..], &[14, 0], &[1], &[u32::MAX]] {
        let expected = tables.map(|table| FrameError::OffsetTableStart {
            table,
            offset: entries[0].into(),
        });
        assert_eq!(in_table(entries, None), expected, "{entries:?}");
    }
    // Before the entries are looked at.
    for entries in [&[0][..], &[0, 14, 26], &[1, 2, 3]] {
        for number_of_frames in [0, 2, usize::MAX] {
            let expected = tables.map(|table| FrameError::OffsetTableCount {
                table,
                entries: entries.len(),
                number_of_frames,
            });
            assert_eq!(in_table(entries, Some(number_of_frames)), expected);
        }
    }

    for number_of_frames in [0, 2, 4, usize::MAX] {
        assert_eq!(
            error(&[], &lengths, &numbered(Some(number_of_frames))),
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
        in_table(&[0, 15], None).map(|error| error.to_string()),
        ["Basic", "Extended"].map(|table| format!(
            "entry 1 of the {table} Offset Table, 15, is not the offset of a fragment after the \
             previous entry's"
        ))
    );
    assert_eq!(
        in_table(&[14], None)[0].to_string(),
        "the first entry of the Basic Offset Table is 14, not 0"
    );
    assert_eq!(
        in_table(&[0], Some(3))[1].to_string(),
        "the Extended Offset Table has 1 entries for 3 frames"
    );
    assert_eq!(
        error(&[], &lengths, &numbered(Some(2))).to_string(),
        "the Basic Offset Table is empty, and 3 fragments do not tell where each of 2 frames \
         starts"
    );
}

#[test]
fn an_extended_offset_table_that_contradicts_the_rest_is_refused() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    let lengths = [6, 4, 2];
    let extended = |table: &[u32], offsets: &[u64], frame_lengths: &[u64]| {
        let layout =
            FrameLayout::new().with_extended_offset_table(offsets.to_vec(), frame_lengths.to_vec());
        error(table, &lengths, &layout)
    };

    let empty = extended(&[], &[], &[]);
    assert_eq!(empty, FrameError::ExtendedOffsetTableEmpty);
    assert_eq!(empty.to_string(), "the Extended Offset Table is empty");
    assert_eq!(extended(&[], &[], &[6]), empty);

    let count = extended(&[], &[0, 14, 26], &[6, 4]);
    assert_eq!(
        count,
        FrameError::ExtendedOffsetTableLengthCount {
            offsets: 3,
            lengths: 2
        }
    );
    assert_eq!(
        count.to_string(),
        "the Extended Offset Table has 3 entries, but 2 lengths"
    );

    // In the middle, and after the last entry.
    for (offsets, index, fragments) in [(&[0, 26][..], 0, 2), (&[0, 14], 1, 2), (&[0], 0, 3)] {
        assert_eq!(
            extended(&[], offsets, &[6, 4, 2][..offsets.len()]),
            FrameError::SeveralFragments { index, fragments },
            "{offsets:?}"
        );
    }
    assert_eq!(
        extended(&[], &[0, 14], &[6, 4]).to_string(),
        "frame 1 has 2 fragments by the Extended Offset Table, not one"
    );

    for (frame_lengths, index, length, fragment) in [
        ([6, 5, 2], 1, 5, 4),
        ([6, 4, 0], 2, 0, 2),
        ([4, 4, 2], 0, 4, 6),
        ([u64::MAX, 4, 2], 0, u64::MAX, 6),
    ] {
        assert_eq!(
            extended(&[], &[0, 14, 26], &frame_lengths),
            FrameError::ExtendedOffsetTableLength {
                index,
                length,
                fragment,
            }
        );
    }
    assert_eq!(
        extended(&[], &[0, 14, 26], &[6, 2, 2]).to_string(),
        "length 1 of the Extended Offset Table, 2, is not that of the frame's fragment, 4, with \
         or without a byte of padding"
    );

    // One less only where the last byte can be padding: not of 5, nor of 0.
    let odd = |lengths: &[usize], frame_length: u64| {
        let layout = FrameLayout::new().with_extended_offset_table(vec![0], vec![frame_length]);
        both(&[], lengths).eager.frame_count(&layout)
    };
    assert_eq!(odd(&[6], 5), Some(1));
    assert_eq!(odd(&[5], 5), Some(1));
    assert_eq!(odd(&[5], 4), None);
    assert_eq!(odd(&[0], 0), Some(1));
    assert_eq!(odd(&[0], u64::MAX), None);

    // Each table is valid by itself.
    let disagree = |index, basic, extended| FrameError::OffsetTablesDisagree {
        index,
        basic,
        extended,
    };
    let differs = extended(&[0, 26], &[0, 14, 26], &[6, 4, 2]);
    assert_eq!(differs, disagree(1, Some(26), 14));
    assert_eq!(
        differs.to_string(),
        "the offset tables disagree on frame 1: it is at 14 by the Extended Offset Table, and at \
         26 by the Basic Offset Table"
    );
    let ends = extended(&[0, 14], &[0, 14, 26], &[6, 4, 2]);
    assert_eq!(ends, disagree(2, None, 26));
    assert_eq!(
        ends.to_string(),
        "the offset tables disagree on frame 2: it is at 26 by the Extended Offset Table, and \
         nowhere by the Basic Offset Table"
    );
    // One that is not is named, the Basic Offset Table first.
    for (table, offsets, name) in [
        (&[0, 15][..], &[0, 14, 26][..], OffsetTable::Basic),
        (&[0, 15], &[0, 15, 26], OffsetTable::Basic),
        (&[0, 14, 26], &[0, 15, 26], OffsetTable::Extended),
    ] {
        assert_eq!(
            extended(table, offsets, &[6, 4, 2]),
            FrameError::OffsetTableEntry {
                table: name,
                index: 1,
                offset: 15
            }
        );
    }
}

#[test]
fn a_table_that_is_not_the_recorded_one_is_refused() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013
    let refused = |deferred: &DeferredPixelData, table: &[u32], number_of_frames| {
        assert_eq!(
            deferred.frames(table, &numbered(number_of_frames)),
            Err(FrameError::BasicOffsetTableLength {
                recorded: deferred.offset_table.length,
                entries: table.len(),
            }),
            "{table:?}"
        );
    };

    let none = FrameLayout::new();

    // Two frames; without the table they would be one, or three.
    let two = both(&[0, 26], &[6, 4, 2]).deferred;
    assert_eq!(two.offset_table.length, 8);
    assert_eq!(two.frames(&[0, 26], &none).unwrap().len(), 2);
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
        two.frames(&[], &none).unwrap_err().to_string(),
        "0 entries were passed for a Basic Offset Table of 8 bytes, 4 for each entry; pass what \
         `load_offset_table` returns"
    );
}

#[test]
fn extreme_ranges_neither_overflow_nor_cost_memory() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013, REQ-PARSE-0006
    let none = FrameLayout::new();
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
    let error = |index, offset: u32| {
        Err(FrameError::OffsetTableEntry {
            table: OffsetTable::Basic,
            index,
            offset: offset.into(),
        })
    };
    assert_eq!(
        record(1).frames(&[0], &none).map(|frames| frames.len()),
        Ok(1)
    );
    assert_eq!(record(2).frames(&[0, u32::MAX], &none), error(1, u32::MAX));
    assert_eq!(record(count).frames(&vec![0; count], &none), error(1, 0));
    let pixels = record(0);

    for number_of_frames in [0, count - 1, count + 1, usize::MAX] {
        assert_eq!(
            pixels.frames(&[], &numbered(Some(number_of_frames))),
            Err(FrameError::Unsettled {
                fragments: count,
                number_of_frames,
            })
        );
    }
    assert_eq!(
        pixels.frames(&[], &numbered(Some(count))).unwrap().len(),
        count
    );
    assert_eq!(
        pixels.frames(&[], &none).unwrap().get(0).unwrap().len(),
        count
    );
}

#[test]
fn an_extended_offset_table_reaches_past_32_bits() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0013, REQ-PARSE-0006
    let length = u32::MAX - 1;
    let fragments = vec![ByteRange { offset: 0, length }; 4];
    let pixels = DeferredPixelData::new(ByteRange::default(), fragments);
    let step = u64::from(length) + 8;
    let layout = |offsets: [u64; 4], length: u64| {
        FrameLayout::new().with_extended_offset_table(offsets.to_vec(), vec![length; 4])
    };
    let offsets = [0, step, 2 * step, 3 * step];
    for length in [u64::from(length), u64::from(length) - 1] {
        let frames = pixels.frames(&[], &layout(offsets, length));
        assert_eq!(frames.map(|frames| frames.len()), Ok(4));
    }
    // What is left of an offset cut to 32 bits.
    assert_eq!(
        pixels.frames(&[], &layout([0, step - (1 << 32), 0, 0], 0)),
        Err(FrameError::OffsetTableEntry {
            table: OffsetTable::Extended,
            index: 1,
            offset: 6
        })
    );
}

#[test]
fn no_entry_names_a_fragment_past_u64() {
    // Covers: REQ-OBJ-0010, REQ-PARSE-0006
    // No fragment is this long; the walk does not depend on it.
    let find = |lengths: &[u64], basic: &[u32], offsets: Option<[u64; 2]>| {
        let layout = offsets.map_or_else(FrameLayout::new, |offsets| {
            FrameLayout::new().with_extended_offset_table(offsets.to_vec(), lengths.to_vec())
        });
        Frames::find(lengths, |&length| length, basic, &layout).map(|frames| frames.len())
    };
    let error = |table, offset| {
        Err(FrameError::OffsetTableEntry {
            table,
            index: 1,
            offset,
        })
    };
    let past = [u64::MAX, u64::MAX];
    assert_eq!(find(&past, &[0, 7], None), error(OffsetTable::Basic, 7));
    let extended = |lengths: &[u64], offset| find(lengths, &[], Some([0, offset]));
    for offset in [7, u64::MAX] {
        assert_eq!(
            extended(&past, offset),
            error(OffsetTable::Extended, offset)
        );
    }
    // Past it by one, and just within.
    assert_eq!(
        extended(&[u64::MAX - 7, 0], u64::MAX),
        error(OffsetTable::Extended, u64::MAX)
    );
    assert_eq!(extended(&[u64::MAX - 8, 0], u64::MAX), Ok(2));
}
