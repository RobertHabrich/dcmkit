//! The mark of a data set read in part (`Dataset::unread_from`, REQ-PARSE-0012, REQ-PARSE-0013):
//! where each way of stopping puts it, at every level; and the writer's refusal of what has one
//! (REQ-PARSE-0008).

use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{
    EncodeError, EncodeOptions, ReadLengths, SequenceLength, TransferSyntax, deflate,
};
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, Value};
use dcmkit::parser::{
    Edit, EditError, EditOptions, ReadOptions, TagPath, TranscodeError, WriteError, WriteOptions,
    edit_file, encode_dataset, read_file, read_file_recovering, read_file_recovering_from,
    read_file_with, read_for_edit, transcode, write_file,
};
use proptest::prelude::*;

const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

/// The lowest tag there is: anything may be unread.
const LOWEST: Tag = tags::COMMAND_GROUP_LENGTH;

/// The bytes of a file of a CT image of `elements`, in `transfer_syntax`.
fn file_of(elements: Vec<DataElement<'static>>, transfer_syntax: TransferSyntax) -> Vec<u8> {
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
        .set_str(tags::SOP_INSTANCE_UID, "1.2.3.4")
        .expect("a UID");
    for element in elements {
        dataset.insert(element);
    }
    let file = DicomFile::new(FileMeta::default(), dataset);
    let encoding = EncodeOptions::new().with_read_lengths(ReadLengths::Keep);
    let options = WriteOptions::new().with_encoding(encoding);
    write_file(&file, transfer_syntax, options)
        .expect("writes")
        .bytes
}

/// The position of the last occurrence of `needle` in `bytes`.
fn last(bytes: &[u8], needle: &[u8]) -> usize {
    bytes
        .windows(needle.len())
        .rposition(|window| window == needle)
        .expect("there")
}

/// The tag `tag` as Little Endian encodes it.
fn encoded(tag: Tag) -> [u8; 4] {
    let [a, b] = tag.group.to_le_bytes();
    let [c, d] = tag.element.to_le_bytes();
    [a, b, c, d]
}

/// The tag after `tag`: the lowest one an element that follows it can have.
fn after(tag: Tag) -> Tag {
    Tag::new(tag.group, tag.element + 1)
}

/// The bytes of a data element in Explicit VR Little Endian, of a VR with a short length.
fn short(tag: Tag, vr: [u8; 2], value: &[u8]) -> Vec<u8> {
    let length = u16::try_from(value.len()).expect("short").to_le_bytes();
    [&encoded(tag)[..], &vr, &length, value].concat()
}

fn name() -> DataElement<'static> {
    DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec())
}

fn pixels() -> DataElement<'static> {
    DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![7; 64])
}

/// The items of the sequence `tag` of `dataset`.
fn items_of<'d, 'a>(dataset: &'d Dataset<'a>, tag: Tag) -> &'d [Dataset<'a>] {
    dataset.get(tag).and_then(DataElement::items).expect("held")
}

/// What the recovering read of `bytes` gets, which stops.
fn stopped(bytes: &[u8]) -> DicomFile<'_> {
    let read = read_file_recovering(bytes, ReadOptions::new()).expect("recognizably DICOM");
    assert!(read.stopped_at.is_some(), "reading stops");
    read.file
}

/// A Referenced Image Sequence (0008,1140) of two items, each of two elements, in `length`'s form.
fn images(length: SequenceLength) -> DataElement<'static> {
    let item = || {
        let mut item = Dataset::new();
        item.set_str(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
            .expect("a UID");
        item.set_str(tags::REFERENCED_SOP_INSTANCE_UID, "1.2.3.5")
            .expect("a UID");
        item
    };
    DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item(), item()])
        .with_sequence_length(Some(length))
}

#[test]
fn a_file_read_whole_has_no_mark() {
    // Covers: REQ-PARSE-0012, REQ-PARSE-0013
    let bytes = file_of(vec![name(), pixels()], EXPLICIT);
    let read = read_file_recovering(&bytes, ReadOptions::new()).expect("reads");
    assert_eq!(read.file.dataset.unread_from(), None);
    assert_eq!(read.file.meta.elements().unread_from(), None);
    // Nor has one that a read asked to stop read to its end, as nothing is at or past the tag.
    let options = ReadOptions::new().with_stop_before(tags::DATA_SET_TRAILING_PADDING);
    let file = read_file_with(&bytes, options).expect("reads");
    assert_eq!(file.dataset.unread_from(), None);
}

#[test]
fn a_read_asked_to_stop_marks_the_tag_it_was_given() {
    // Covers: REQ-PARSE-0013
    let bytes = file_of(vec![name(), pixels()], EXPLICIT);
    // Patient ID (0010,0020) is not there: what is read ends before Pixel Data, and the tag
    // given, not that of the element met, is the first that may be unread.
    for tag in [tags::PIXEL_DATA, tags::PATIENT_ID] {
        let options = ReadOptions::new().with_stop_before(tag);
        for file in [
            read_file_with(&bytes, options).expect("reads"),
            read_file_recovering(&bytes, options).expect("reads").file,
        ] {
            assert_eq!(file.dataset.unread_from(), Some(tag));
            assert_eq!(file.meta.elements().unread_from(), None);
        }
    }
}

#[test]
fn a_read_asked_to_stop_does_not_take_any_bytes_for_the_tag_it_was_given() {
    // Covers: REQ-PARSE-0013
    let options = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
    let creator = Tag::new(0x7FE1, 0x0010);
    let data = Tag::new(0x7FE1, 0x1001);
    let block = DataElement::bytes(creator, Vr::Lo, b"MADE UP ".to_vec());
    let low = DataElement::bytes(Tag::new(0x0011, 0x0010), Vr::Lo, b"MADE UP ".to_vec());
    let length = DataElement::bytes(Tag::new(0x0010, 0x0000), Vr::Ul, vec![16, 0, 0, 0]);
    let rest = Some(after(tags::PATIENT_NAME));
    for (elements, met, from) in [
        // A delimiter out of place, and bytes that are no tag: elements before Pixel Data may
        // follow.
        (vec![name()], tags::ITEM, rest),
        (vec![name()], tags::ITEM_DELIMITATION_ITEM, rest),
        (vec![name()], tags::SEQUENCE_DELIMITATION_ITEM, rest),
        (vec![name()], Tag::new(0xAFD2, 0xD9FF), rest),
        (vec![name()], Tag::new(0x8000, 0x0000), rest),
        (vec![name()], Tag::new(0xFFFC, 0x0000), rest),
        (vec![length.clone(), name()], Tag::new(0xFFFE, 0x0000), rest),
        (vec![length.clone(), name()], Tag::new(0x8000, 0x0000), rest),
        (vec![name()], data, rest),
        // Those of an element: named by the dictionary, a Group Length, or private.
        (vec![name()], tags::PIXEL_DATA, Some(tags::PIXEL_DATA)),
        (
            vec![name()],
            tags::DATA_SET_TRAILING_PADDING,
            Some(tags::PIXEL_DATA),
        ),
        (
            vec![length.clone(), name()],
            Tag::new(0xFFFC, 0x0000),
            Some(tags::PIXEL_DATA),
        ),
        (vec![name()], creator, Some(tags::PIXEL_DATA)),
        // A private element read last is as any other.
        (
            vec![name(), low.clone()],
            tags::ITEM,
            Some(Tag::new(0x0011, 0x0011)),
        ),
    ] {
        let mut bytes = file_of(elements, EXPLICIT);
        bytes.extend(short(met, *b"LO", b"12"));
        for file in [
            read_file_with(&bytes, options).expect("reads"),
            read_file_recovering(&bytes, options).expect("reads").file,
        ] {
            assert_eq!(file.dataset.unread_from(), from, "{met}");
        }
    }

    // A private element whose Private Creator was read.
    let bytes = file_of(
        vec![
            name(),
            block,
            DataElement::bytes(data, Vr::Lo, b"12".to_vec()),
        ],
        EXPLICIT,
    );
    let options = ReadOptions::new().with_stop_before(Tag::new(0x7FE1, 0x1000));
    let file = read_file_with(&bytes, options).expect("reads");
    assert_eq!(file.dataset.unread_from(), Some(Tag::new(0x7FE1, 0x1000)));

    // An overlay's elements, which the dictionary names by the mask (60xx,eeee), and the Group
    // Length of its group.
    let before = Tag::new(0x6000, 0x0000);
    let options = ReadOptions::new().with_stop_before(before);
    for (elements, met, from) in [
        (vec![name()], Tag::new(0x6002, 0x0010), Some(before)),
        (vec![length.clone(), name()], before, Some(before)),
        (vec![name()], before, rest),
        (vec![length, name()], Tag::new(0x6020, 0x0000), rest),
        (vec![name()], Tag::new(0x6020, 0x0010), rest),
    ] {
        let mut bytes = file_of(elements, EXPLICIT);
        bytes.extend(short(met, *b"US", b"12"));
        let file = read_file_with(&bytes, options).expect("reads");
        assert_eq!(file.dataset.unread_from(), from, "{met}");
    }

    // Not a tag that only a mask over element numbers, (1000,xxx0), takes in.
    let mut bytes = file_of(vec![name()], EXPLICIT);
    bytes.extend(short(Tag::new(0x1000, 0x5000), *b"US", b"12"));
    let options = ReadOptions::new().with_stop_before(tags::ROWS);
    let file = read_file_with(&bytes, options).expect("reads");
    assert_eq!(file.dataset.unread_from(), rest);

    // The mark is never above the tag given.
    let mut bytes = file_of(vec![name()], EXPLICIT);
    bytes.extend(short(tags::ITEM, *b"LO", b"12"));
    let options = ReadOptions::new().with_stop_before(tags::PATIENT_NAME);
    let file = read_file_with(&bytes, options).expect("reads");
    assert_eq!(file.dataset.unread_from(), Some(tags::PATIENT_NAME));
}

#[test]
fn an_element_cut_short_is_where_the_unread_starts() {
    // Covers: REQ-PARSE-0012
    let bytes = file_of(vec![name(), pixels()], EXPLICIT);
    // Cut inside the value: the header decoded, and names the element.
    let cut = stopped(&bytes[..bytes.len() - 10]);
    assert!(cut.dataset.get(tags::PIXEL_DATA).is_none());
    assert_eq!(cut.dataset.unread_from(), Some(tags::PIXEL_DATA));
    // Cut inside the header: the tag after the last element read.
    let at = last(&bytes, &encoded(tags::PIXEL_DATA));
    for header in 1..12 {
        let cut = stopped(&bytes[..at + header]);
        assert_eq!(
            cut.dataset.unread_from(),
            Some(after(tags::PATIENT_NAME)),
            "{header} bytes of the header"
        );
    }
}

#[test]
fn a_header_decoded_from_misaligned_bytes_names_no_element() {
    // Covers: REQ-PARSE-0012
    // After Patient's Name, bytes that decode as a header of a tag the dictionary does not name
    // one by one, with a length past the end: nothing says that what is between was read.
    for garbage in [
        Tag::new(0x0810, 0x0000),
        Tag::new(0x6D00, 0x6800),
        Tag::new(0x0029, 0x1010),
        tags::OVERLAY_ROWS,
    ] {
        let mut bytes = file_of(vec![name()], EXPLICIT);
        bytes.extend(encoded(garbage));
        bytes.extend(b"LO\xF0\xFF");
        assert_eq!(
            stopped(&bytes).dataset.unread_from(),
            Some(after(tags::PATIENT_NAME)),
            "{garbage}"
        );
    }
}

#[test]
fn elements_out_of_order_leave_the_rest_unknown() {
    // Covers: REQ-PARSE-0012, REQ-PARSE-0013
    // Study Instance UID, then Patient ID: not ascending (PS3.5 §7.1), so that any element may
    // come after them.
    let mut bytes = file_of(vec![], EXPLICIT);
    bytes.extend(short(tags::STUDY_INSTANCE_UID, *b"UI", b"1.2\0"));
    bytes.extend(short(tags::PATIENT_ID, *b"LO", b"12"));
    let damaged = [&bytes[..], b"\x10\x00"].concat();
    assert_eq!(stopped(&damaged).dataset.unread_from(), Some(LOWEST));

    bytes.extend(short(tags::PIXEL_DATA, *b"LO", b"12"));
    let options = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
    let file = read_file_with(&bytes, options).expect("reads");
    assert!(file.dataset.get(tags::PATIENT_ID).is_some());
    assert_eq!(file.dataset.unread_from(), Some(LOWEST));

    // An element given twice in a row is in order: what follows has a higher tag.
    let mut twice = file_of(vec![], EXPLICIT);
    twice.extend(short(tags::PATIENT_ID, *b"LO", b"12"));
    twice.extend(short(tags::PATIENT_ID, *b"LO", b"13"));
    twice.extend(b"\x10\x00");
    assert_eq!(
        stopped(&twice).dataset.unread_from(),
        Some(after(tags::PATIENT_ID))
    );
}

#[test]
fn a_stop_inside_an_item_marks_every_level_around_it() {
    // Covers: REQ-PARSE-0012
    let sequence = tags::REFERENCED_IMAGE_SEQUENCE;
    let uid = encoded(tags::REFERENCED_SOP_INSTANCE_UID);
    for length in [SequenceLength::Defined, SequenceLength::Undefined] {
        let bytes = file_of(vec![images(length), name(), pixels()], EXPLICIT);
        // In the last element of the second item, by a VR that is none.
        let mut damaged = bytes.clone();
        let at = last(&damaged, &uid);
        damaged[at + 4] = b'?';
        let file = stopped(&damaged);
        assert_eq!(file.dataset.unread_from(), Some(sequence), "{length:?}");
        assert_eq!(file.dataset.get(tags::PATIENT_NAME), None);
        let items = items_of(&file.dataset, sequence);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].unread_from(), None, "read whole");
        assert_eq!(
            items[1].unread_from(),
            Some(after(tags::REFERENCED_SOP_CLASS_UID)),
            "after Referenced SOP Class UID"
        );
    }
    // The input ends inside a sequence of undefined length, after a whole item: the sequence may
    // have more items, the items held are whole.
    let bytes = file_of(vec![images(SequenceLength::Undefined)], EXPLICIT);
    let delimiter = last(&bytes, &encoded(tags::SEQUENCE_DELIMITATION_ITEM));
    let file = stopped(&bytes[..delimiter]);
    assert_eq!(file.dataset.unread_from(), Some(sequence));
    let items = items_of(&file.dataset, sequence);
    assert!(items.iter().all(|item| item.unread_from().is_none()));
}

#[test]
fn encapsulated_pixel_data_cut_short_is_marked_and_held() {
    // Covers: REQ-PARSE-0012
    let data = EncapsulatedPixelData::new(vec![], vec![vec![1; 8], vec![2; 8]]);
    let bytes = file_of(
        vec![DataElement::encapsulated_pixel_data(data)],
        TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("supported"),
    );
    let cut = bytes.len() - 12;
    for options in [
        ReadOptions::new(),
        ReadOptions::new().with_defer_values_above(0),
    ] {
        let read = read_file_recovering(&bytes[..cut], options).expect("reads");
        assert!(read.stopped_at.is_some());
        let set = read.file.dataset;
        assert_eq!(set.unread_from(), Some(tags::PIXEL_DATA));
        assert!(matches!(
            set.get(tags::PIXEL_DATA).expect("held").value,
            Value::Encapsulated(_) | Value::DeferredEncapsulated(_)
        ));
    }
}

#[test]
fn a_file_meta_information_cut_short_is_marked_and_the_data_set_wholly_unread() {
    // Covers: REQ-PARSE-0012
    let bytes = file_of(vec![name()], EXPLICIT);
    let syntax = last(&bytes, &encoded(tags::TRANSFER_SYNTAX_UID));
    // Between two elements of the group, whose Group Length says there is more.
    let file = stopped(&bytes[..syntax]);
    assert_eq!(
        file.meta.elements().unread_from(),
        Some(after(tags::MEDIA_STORAGE_SOP_INSTANCE_UID))
    );
    assert_eq!(file.dataset.unread_from(), Some(LOWEST));
    assert!(file.dataset.is_empty());

    // Out of order, so that the rest may have any tag: the Version after the two UIDs.
    let at = last(&bytes, &encoded(tags::MEDIA_STORAGE_SOP_CLASS_UID));
    let version_at = last(&bytes, &encoded(tags::FILE_META_INFORMATION_VERSION));
    let moved = [
        &bytes[..version_at],
        &bytes[at..syntax],
        &bytes[version_at..at],
    ]
    .concat();
    let file = stopped(&moved);
    let held: Vec<Tag> = file.meta.elements().iter().map(|e| e.tag).collect();
    assert!(
        held.contains(&tags::FILE_META_INFORMATION_VERSION)
            && held.contains(&tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        "all that is there: {held:?}"
    );
    assert_eq!(file.meta.elements().unread_from(), Some(LOWEST));
}

#[test]
fn a_transfer_syntax_not_supported_leaves_the_data_set_wholly_unread() {
    // Covers: REQ-PARSE-0012
    let mut bytes = file_of(vec![name()], EXPLICIT);
    let at = last(&bytes, uids::EXPLICIT_VR_LITTLE_ENDIAN.as_bytes());
    bytes[at + 18] = b'9';
    let file = stopped(&bytes);
    assert_eq!(file.meta.elements().unread_from(), None, "read whole");
    assert_eq!(file.dataset.unread_from(), Some(LOWEST));
}

#[test]
fn a_deflated_data_set_is_marked_like_any_other() {
    // Covers: REQ-PARSE-0012, REQ-PARSE-0013
    let bytes = file_of(
        vec![name(), pixels()],
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    );
    let options = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
    let file = read_file_with(&bytes, options).expect("reads");
    assert_eq!(file.dataset.unread_from(), Some(tags::PIXEL_DATA));

    // A stream that inflates to a data set cut short, and one that does not inflate.
    let whole = file_of(vec![name(), pixels()], EXPLICIT);
    let start = last(&whole, &encoded(tags::SOP_CLASS_UID));
    let group = u32::from_le_bytes(bytes[140..144].try_into().expect("four bytes"));
    let dataset = 144 + usize::try_from(group).expect("fits");
    let shortened = deflate(&whole[start..whole.len() - 10]);
    let damaged = [&bytes[..dataset], &shortened].concat();
    assert_eq!(
        stopped(&damaged).dataset.unread_from(),
        Some(tags::PIXEL_DATA)
    );
    let damaged = [&bytes[..dataset], &[0xFF; 16]].concat();
    assert_eq!(stopped(&damaged).dataset.unread_from(), Some(LOWEST));
}

#[test]
fn a_bare_data_set_is_marked_like_any_other() {
    // Covers: REQ-PARSE-0012, REQ-PARSE-0013
    // Enough elements that the encoding is inferred from those before Pixel Data.
    let mut elements: Vec<_> = [
        tags::PATIENT_ID,
        tags::PATIENT_COMMENTS,
        tags::PROTOCOL_NAME,
        tags::STUDY_ID,
        tags::IMAGE_COMMENTS,
        tags::CURRENT_PATIENT_LOCATION,
        tags::MEDICAL_ALERTS,
        tags::ALLERGIES,
    ]
    .into_iter()
    .map(|tag| DataElement::bytes(tag, Vr::Lo, b"AB".to_vec()))
    .collect();
    elements.extend([name(), pixels()]);
    let whole = file_of(elements, EXPLICIT);
    let start = last(&whole, &encoded(tags::SOP_CLASS_UID));
    let bare = &whole[start..];
    let options = ReadOptions::new().with_allow_raw(true);
    let read = read_file_recovering(&bare[..bare.len() - 10], options).expect("reads");
    assert!(read.stopped_at.is_some());
    assert_eq!(read.file.dataset.unread_from(), Some(tags::PIXEL_DATA));
    let options = options.with_stop_before(tags::PATIENT_NAME);
    let file = read_file_with(bare, options).expect("reads");
    assert_eq!(file.dataset.unread_from(), Some(tags::PATIENT_NAME));
}

/// A source whose reads fail from `limit` on.
struct Failing {
    inner: Cursor<Vec<u8>>,
    limit: u64,
}

impl Read for Failing {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.limit.saturating_sub(self.inner.position());
        if left == 0 {
            return Err(std::io::Error::other("the source fails"));
        }
        let take = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        self.inner.read(&mut buf[..take])
    }
}

impl Seek for Failing {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(to)
    }
}

#[test]
fn a_source_that_fails_leaves_the_rest_unread() {
    // Covers: REQ-PARSE-0012
    let bytes = file_of(vec![name(), pixels()], EXPLICIT);
    let limit = u64::try_from(last(&bytes, &encoded(tags::PIXEL_DATA)) + 20).expect("fits");
    let mut source = Failing {
        inner: Cursor::new(bytes),
        limit,
    };
    let read = read_file_recovering_from(&mut source, ReadOptions::new()).expect("reads");
    assert!(read.stopped_at.is_some());
    let from = read.file.dataset.unread_from().expect("marked");
    assert!(from <= tags::PIXEL_DATA, "{from}");
    assert!(read.file.dataset.get(tags::PIXEL_DATA).is_none());
}

/// A CT image read up to Pixel Data.
fn header() -> DicomFile<'static> {
    let bytes = file_of(vec![images(SequenceLength::Defined), pixels()], EXPLICIT);
    let options = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
    read_file_with(&bytes, options).expect("reads").into_owned()
}

#[test]
fn a_file_read_in_part_is_not_written_until_it_is_cleared() {
    // Covers: REQ-PARSE-0008
    let mut file = header();
    let from = tags::PIXEL_DATA;
    for options in [WriteOptions::new(), WriteOptions::pass_through()] {
        let refused = write_file(&file, EXPLICIT, options).map(|written| written.bytes);
        assert_eq!(refused, Err(WriteError::PartlyRead { from }));
        let to = TransferSyntax::ImplicitVrLittleEndian;
        let refused = transcode(&file, to, options).map(|written| written.bytes);
        assert_eq!(
            refused,
            Err(TranscodeError::Write(WriteError::PartlyRead { from }))
        );
    }
    let mut out = vec![1, 2];
    let refused = encode_dataset(&file.dataset, EXPLICIT, EncodeOptions::default(), &mut out);
    assert_eq!(refused, Err(EncodeError::PartlyRead { from }));
    assert_eq!(out, [1, 2], "nothing is appended");

    file.clear_unread();
    let bytes = write_file(&file, EXPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    let read = read_file(&bytes).expect("reads");
    assert_eq!(read.dataset, file.dataset);
    encode_dataset(&file.dataset, EXPLICIT, EncodeOptions::default(), &mut out).expect("encodes");
}

#[test]
fn a_mark_in_an_item_or_the_file_meta_information_is_refused_too() {
    // Covers: REQ-PARSE-0008
    let sequence = tags::REFERENCED_IMAGE_SEQUENCE;
    let from = tags::REFERENCED_SOP_INSTANCE_UID;
    let mut inner = Dataset::new();
    inner.set_unread_from(Some(from));
    let mut item = Dataset::new();
    item.push_item(sequence, inner).expect("pushes");
    let mut file = header();
    file.clear_unread();
    file.dataset.push_item(sequence, item).expect("pushes");
    let refused = write_file(&file, EXPLICIT, WriteOptions::new()).map(|written| written.bytes);
    assert_eq!(refused, Err(WriteError::PartlyRead { from }));
    file.clear_unread();
    assert!(
        write_file(&file, EXPLICIT, WriteOptions::new())
            .map(|written| written.bytes)
            .is_ok()
    );

    let mut elements = file.meta.elements().clone();
    elements.set_unread_from(Some(tags::TRANSFER_SYNTAX_UID));
    let mut file = DicomFile::new(FileMeta::new(elements), file.dataset);
    assert_eq!(
        write_file(&file, EXPLICIT, WriteOptions::new()).map(|written| written.bytes),
        Err(WriteError::PartlyRead {
            from: tags::TRANSFER_SYNTAX_UID
        })
    );
    file.clear_unread();
    assert!(
        write_file(&file, EXPLICIT, WriteOptions::new())
            .map(|written| written.bytes)
            .is_ok()
    );
}

#[test]
fn an_edit_does_not_write_an_item_read_in_part() {
    // Covers: REQ-PARSE-0008
    let bytes = file_of(vec![name()], EXPLICIT);
    let mut item = Dataset::new();
    item.set_unread_from(Some(LOWEST));
    let edit = Edit::insert(
        TagPath::root(),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]),
    );
    let refused = edit_file(&bytes, &[edit], &ReadOptions::new()).map(|written| written.bytes);
    assert!(
        matches!(
            refused,
            Err(EditError::Unencodable {
                source: EncodeError::PartlyRead { from: LOWEST },
                ..
            })
        ),
        "{refused:?}"
    );
}

#[test]
fn what_an_edit_finds_is_marked_where_reading_stopped() {
    // Covers: REQ-PARSE-0012
    let bytes = file_of(vec![name(), pixels()], EXPLICIT);
    let view = |bytes: &[u8]| {
        let view = read_for_edit(bytes, &ReadOptions::new(), &EditOptions::new());
        view.expect("an edit reads it").file.into_owned()
    };
    let whole = view(&bytes);
    assert_eq!(whole.stopped_at, None);
    assert_eq!(whole.file.dataset.unread_from(), None);
    // A VR that is none, in Patient's Name.
    let mut damaged = bytes.clone();
    let at = last(&damaged, &encoded(tags::PATIENT_NAME));
    damaged[at + 4] = b'?';
    let part = view(&damaged);
    assert!(part.stopped_at.is_some());
    let from = part.file.dataset.unread_from();
    assert_eq!(
        from,
        Some(after(tags::SOP_INSTANCE_UID)),
        "after SOP Instance UID"
    );
}

/// Checks that `part`, read of `whole`, says by its marks what of it is missing: without a mark it
/// is `whole`; with one, it holds each element before it, and each one after it that it holds is
/// `whole`'s, but for a sequence or Pixel Data whose end may be missing.
fn says_what_is_missing(part: &Dataset<'_>, whole: &Dataset<'_>) {
    let Some(from) = part.unread_from() else {
        assert_eq!(part, whole, "no mark, but not the whole");
        return;
    };
    for element in whole {
        let Some(read) = part.get(element.tag) else {
            assert!(
                element.tag >= from,
                "{} is missing before {from}",
                element.tag
            );
            continue;
        };
        if element.tag < from {
            assert_eq!(read, element);
            continue;
        }
        match (&read.value, &element.value) {
            (Value::Sequence(read), Value::Sequence(items)) => {
                assert!(read.len() <= items.len());
                for (index, (read_item, item)) in read.iter().zip(items).enumerate() {
                    assert!(
                        read_item.unread_from().is_none() || index + 1 == read.len(),
                        "only the last item is cut short"
                    );
                    says_what_is_missing(read_item, item);
                }
            }
            (Value::Encapsulated(read), Value::Encapsulated(data)) => {
                assert!(data.fragments.starts_with(&read.fragments));
            }
            _ => assert_eq!(read, element),
        }
    }
    for element in part {
        assert!(whole.get(element.tag).is_some(), "{} made up", element.tag);
    }
}

/// The fuzzers' conformant seeds, which cover every encoding and structure the reader handles.
fn seeds() -> Vec<Vec<u8>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .expect("the seeds")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.is_file())
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| std::fs::read(path).expect("a seed"))
        .filter(|bytes| read_file(bytes).is_ok())
        .collect()
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    /// A conformant file cut anywhere: the read that stopped is marked, no other is, and the
    /// marks of every level say what is missing; and the same of one read up to any tag.
    #[test]
    fn the_marks_say_what_a_cut_took(
        which in any::<prop::sample::Index>(),
        cut in any::<prop::sample::Index>(),
        tag in any::<prop::sample::Index>(),
    ) {
        // Covers: REQ-PARSE-0012, REQ-PARSE-0013
        let seeds = seeds();
        let bytes = which.get(&seeds);
        let whole = read_file(bytes).expect("conformant");
        let cut = &bytes[..cut.index(bytes.len())];
        if let Ok(read) = read_file_recovering(cut, ReadOptions::new()) {
            let meta = read.file.meta.elements();
            let marked = meta.unread_from().or(read.file.dataset.unread_from()).is_some();
            prop_assert_eq!(marked, read.stopped_at.is_some());
            if marked {
                says_what_is_missing(meta, whole.meta.elements());
                says_what_is_missing(&read.file.dataset, &whole.dataset);
                prop_assert!(write_file(&read.file, EXPLICIT, WriteOptions::new()).map(|written| written.bytes).is_err());
            }
        }
        let entries = dcmkit::dictionary::entries();
        let before = tag.get(entries).tag;
        let options = ReadOptions::new().with_stop_before(before);
        let read = read_file_with(bytes, options).expect("reads");
        says_what_is_missing(&read.dataset, &whole.dataset);
    }

    /// A damaged file, some bytes of it taken out: where the recovering read stops at bytes that
    /// are no element, a read asked to stop before a tag, and that ends there too, takes nothing
    /// for absent that the recovering read does not. What a tag in order says is not compared: the
    /// dictionary names it one by one, or it is a Private Creator.
    #[test]
    fn a_stop_at_damage_claims_no_more_than_the_recovering_read(
        which in any::<prop::sample::Index>(),
        at in any::<prop::sample::Index>(),
        gone in 1_usize..8,
        tag in any::<prop::sample::Index>(),
    ) {
        // Covers: REQ-PARSE-0013
        let mut files = [
            file_of(vec![name(), images(SequenceLength::Defined), pixels()], EXPLICIT),
            file_of(vec![name(), images(SequenceLength::Undefined), pixels()], EXPLICIT),
            file_of(
                vec![name(), images(SequenceLength::Defined), pixels()],
                TransferSyntax::ImplicitVrLittleEndian,
            ),
        ];
        let bytes = &mut files[which.index(3)];
        let start = last(bytes, &encoded(tags::SOP_CLASS_UID));
        let at = start + at.index(bytes.len() - start - 8);
        bytes.drain(at..at + gone);

        let Ok(read) = read_file_recovering(bytes, ReadOptions::new()) else {
            return Ok(());
        };
        let Some(stopped_at) = read.stopped_at else {
            return Ok(());
        };
        let offset = usize::try_from(stopped_at).expect("in the file");
        let met = bytes.get(offset..offset + 4).map(|met| {
            let half = |at: usize| u16::from_le_bytes([met[at], met[at + 1]]);
            Tag::new(half(0), half(2))
        });
        let named = met.is_some_and(|met| {
            met.group != tags::ITEM.group
                && (met.is_private_creator()
                    || dcmkit::dictionary::get(met).is_some_and(|entry| !entry.is_repeating()))
        });
        let held = [tags::PATIENT_NAME, tags::REFERENCED_IMAGE_SEQUENCE, tags::PIXEL_DATA];
        for before in [held[tag.index(3)], tag.get(dcmkit::dictionary::entries()).tag] {
            let options = ReadOptions::new().with_stop_before(before);
            let part = read_file_recovering(bytes, options).expect("as before").file.dataset;
            let Some(from) = part.unread_from() else {
                continue;
            };
            prop_assert!(from <= before);
            // Both hold the same, so ended at the same place.
            if !named && part == read.file.dataset {
                prop_assert!(Some(from) <= read.file.dataset.unread_from(), "{:?}", met);
            }
        }
    }
}
