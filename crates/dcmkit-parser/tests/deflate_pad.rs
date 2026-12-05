//! The trailing NULL byte after a deflated data set of odd length (PS3.5 Annex A.5): "If the
//! Deflate algorithm produces an odd number of bytes then a single trailing NULL byte shall be
//! added after the last byte of the deflated bit stream." Both writers — [`write_file`] and a
//! data-set edit of [`edit_file`], at any [`DeflateLevel`] — add it; every reader takes a
//! deflated data set with it, and one without it as older writers left it, without a diagnostic.

use std::io::Cursor;

use dcmkit_core::Vr;
use dcmkit_dictionary::tags;
use dcmkit_encoding::{DeflateLevel, EncodeOptions, TransferSyntax, deflate, deflate_with};
use dcmkit_object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit_parser::{
    Edit, EditOptions, PathStep, ReadOptions, TagPath, WriteOptions, edit_file, edit_file_with,
    encode_dataset, read_file, read_file_from, read_file_recovering, write_file,
};
use proptest::prelude::*;

const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

/// A data set with the SOP UIDs a file needs and a Patient's Name of `2 * name_len` letters: even,
/// so that it reads back as written.
fn dataset(name_len: usize) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::SOP_CLASS_UID,
        Vr::Ui,
        b"1.2.840.99.1".to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::SOP_INSTANCE_UID,
        Vr::Ui,
        b"1.2.840.99.1.2.3".to_vec(),
    ));
    let name: Vec<u8> = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .iter()
        .copied()
        .cycle()
        .take(2 * name_len)
        .collect();
    set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, name));
    set
}

/// The Explicit VR Little Endian encoding of `set`, as the file writer deflates it.
fn explicit(set: &Dataset<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    encode_dataset(set, EXPLICIT, EncodeOptions::new(), &mut out).expect("encodes");
    out
}

/// The first data set of [`dataset`]'s family whose raw `deflate` stream has odd length if `odd`,
/// even length otherwise: so a test is about the case it names whatever the compressor does.
fn dataset_with_stream(odd: bool) -> Dataset<'static> {
    (0..64)
        .map(dataset)
        .find(|set| (deflate(&explicit(set)).len() % 2 == 1) == odd)
        .expect("some name length gives a stream of each parity")
}

/// The first data set of [`dataset`]'s family whose `deflate_with` stream at `level` has odd
/// length.
fn dataset_with_odd_stream_at(level: DeflateLevel) -> Dataset<'static> {
    (0..64)
        .map(dataset)
        .find(|set| deflate_with(&explicit(set), level).len() % 2 == 1)
        .expect("some name length gives an odd stream")
}

/// Where the data set of a Part-10 file starts: after the File Meta Information, whose group
/// length is the value of its first element (PS3.10 §7.1).
fn meta_end(file: &[u8]) -> usize {
    let length = u32::from_le_bytes(file[140..144].try_into().expect("four bytes"));
    144 + usize::try_from(length).expect("fits")
}

fn write(set: &Dataset<'static>) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::default(), set.clone());
    write_file(&file, DEFLATED, WriteOptions::new()).expect("writes")
}

/// `written` with its deflated data set replaced by the raw stream of `set`, unpadded: a file as
/// a writer that left out the pad wrote it.
fn unpadded(written: &[u8], set: &Dataset<'_>) -> Vec<u8> {
    let mut file = written[..meta_end(written)].to_vec();
    file.extend_from_slice(&deflate(&explicit(set)));
    file
}

/// Asserts that `file` reads back to `set` with no warning or diagnostic, through each reader.
fn reads_cleanly(file: &[u8], set: &Dataset<'_>) {
    let read = read_file(file).expect("reads");
    assert_eq!(&read.dataset, set);
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);

    let recovered = read_file_recovering(file, ReadOptions::new()).expect("reads");
    assert!(
        recovered.diagnostics.is_empty(),
        "{:?}",
        recovered.diagnostics
    );
    assert_eq!(recovered.stopped_at, None);
    assert_eq!(&recovered.file.dataset, set);

    let from = read_file_from(&mut Cursor::new(file), ReadOptions::new()).expect("reads");
    assert_eq!(&from.dataset, set);
    assert!(from.warnings.is_empty(), "{:?}", from.warnings);
}

fn patient_name_path() -> TagPath {
    TagPath::new(vec![PathStep::Tag(tags::PATIENT_NAME)])
}

#[test]
fn write_file_pads_an_odd_deflated_stream_with_a_null_byte() {
    // Covers: REQ-ENC-0015, REQ-ENC-0010
    let set = dataset_with_stream(true);
    let stream = deflate(&explicit(&set));
    assert_eq!(stream.len() % 2, 1, "the case of an odd stream");

    let file = write(&set);
    let data = &file[meta_end(&file)..];
    assert_eq!(data.len(), stream.len() + 1, "one byte of padding");
    assert_eq!(data[..stream.len()], stream[..], "the stream as deflated");
    assert_eq!(data.last(), Some(&0), "a NULL byte");
    assert_eq!(file.len() % 2, 0);
    reads_cleanly(&file, &set);
}

#[test]
fn write_file_leaves_an_even_deflated_stream_unpadded() {
    // Covers: REQ-ENC-0015, REQ-ENC-0010
    let set = dataset_with_stream(false);
    let stream = deflate(&explicit(&set));
    assert_eq!(stream.len() % 2, 0, "the case of an even stream");

    let file = write(&set);
    assert_eq!(&file[meta_end(&file)..], &stream[..], "the stream alone");
    reads_cleanly(&file, &set);
}

#[test]
fn an_edit_of_a_deflated_data_set_pads_an_odd_stream() {
    // Covers: REQ-ENC-0015, REQ-PARSE-0014
    // Edited from a data set of the other parity, so the pad comes from the edit, not the input.
    let before = dataset_with_stream(false);
    let after = dataset_with_stream(true);
    let name = after.get(tags::PATIENT_NAME).expect("present").clone();
    let stream = deflate(&explicit(&after));
    assert_eq!(stream.len() % 2, 1, "the case of an odd stream");

    let input = write(&before);
    let edited = edit_file(
        &input,
        &[Edit::replace(patient_name_path(), name)],
        &ReadOptions::new(),
    )
    .expect("edits");
    let data = &edited[meta_end(&edited)..];
    assert_eq!(data.len(), stream.len() + 1, "one byte of padding");
    assert_eq!(data[..stream.len()], stream[..], "the stream as deflated");
    assert_eq!(data.last(), Some(&0), "a NULL byte");
    reads_cleanly(&edited, &after);
}

#[test]
fn an_edit_of_a_deflated_data_set_leaves_an_even_stream_unpadded() {
    // Covers: REQ-ENC-0015, REQ-PARSE-0014
    let before = dataset_with_stream(true);
    let after = dataset_with_stream(false);
    let name = after.get(tags::PATIENT_NAME).expect("present").clone();
    let stream = deflate(&explicit(&after));

    let input = write(&before);
    let edited = edit_file(
        &input,
        &[Edit::replace(patient_name_path(), name)],
        &ReadOptions::new(),
    )
    .expect("edits");
    assert_eq!(
        &edited[meta_end(&edited)..],
        &stream[..],
        "the stream alone"
    );
    reads_cleanly(&edited, &after);
}

#[test]
fn an_edit_at_another_deflate_level_pads_an_odd_stream() {
    // Covers: REQ-ENC-0015, REQ-PARSE-0014
    // From an input whose stream is even, so the pad comes from the edit at that level.
    let before = dataset_with_stream(false);
    let input = write(&before);
    for level in [
        DeflateLevel::NONE,
        DeflateLevel::FASTEST,
        DeflateLevel::BEST,
    ] {
        let after = dataset_with_odd_stream_at(level);
        let name = after.get(tags::PATIENT_NAME).expect("present").clone();
        let stream = deflate_with(&explicit(&after), level);
        assert_eq!(stream.len() % 2, 1, "{level:?}: the case of an odd stream");

        let edited = edit_file_with(
            &input,
            &[Edit::replace(patient_name_path(), name)],
            &ReadOptions::new(),
            &EditOptions::new().with_deflate_level(level),
        )
        .expect("edits");
        let data = &edited[meta_end(&edited)..];
        assert_eq!(
            data.len(),
            stream.len() + 1,
            "{level:?}: one byte of padding"
        );
        assert_eq!(data[..stream.len()], stream[..], "{level:?}: the stream");
        assert_eq!(data.last(), Some(&0), "{level:?}: a NULL byte");
        reads_cleanly(&edited, &after);
    }
}

#[test]
fn an_odd_deflated_stream_without_its_pad_reads_without_a_diagnostic() {
    // Covers: REQ-ENC-0010
    // As writers before the pad left it: the stream ends the file.
    let set = dataset_with_stream(true);
    let file = unpadded(&write(&set), &set);
    assert_eq!(file.len() % 2, 1, "the stream is unpadded");
    reads_cleanly(&file, &set);
}

#[test]
fn an_edit_without_data_set_edits_keeps_the_deflated_bytes_as_they_are() {
    // Covers: REQ-PARSE-0014
    let set = dataset_with_stream(true);
    let padded = write(&set);
    let legacy = unpadded(&padded, &set);
    let title = DataElement::bytes(
        tags::SOURCE_APPLICATION_ENTITY_TITLE,
        Vr::Ae,
        b"STATION1".to_vec(),
    );
    // Into the top level of the File Meta Information: the empty path.
    let insert_title = Edit::insert_meta(TagPath::default(), title);
    for input in [padded, legacy] {
        // No edits at all: the input, byte for byte, pad or no pad.
        assert_eq!(
            edit_file(&input, &[], &ReadOptions::new()).expect("edits"),
            input
        );
        // An edit of the File Meta Information only: the compressed bytes are copied.
        let edited = edit_file(
            &input,
            std::slice::from_ref(&insert_title),
            &ReadOptions::new(),
        )
        .expect("edits");
        assert_eq!(
            edited[meta_end(&edited)..],
            input[meta_end(&input)..],
            "the deflated data set as it was"
        );
        reads_cleanly(&edited, &set);
    }
}

proptest! {
    #[test]
    fn a_written_deflated_file_is_even_and_reads_back(
        // Covers: REQ-ENC-0015, REQ-ENC-0010
        name_len in 0_usize..512,
        repeat in 1_usize..64,
    ) {
        let mut set = dataset(name_len);
        let comment: Vec<u8> = b"DEFLATE ".repeat(repeat);
        set.insert(DataElement::bytes(tags::PATIENT_COMMENTS, Vr::Lt, comment));
        let stream = deflate(&explicit(&set));
        let file = write(&set);
        let data = &file[meta_end(&file)..];
        prop_assert_eq!(file.len() % 2, 0);
        prop_assert_eq!(data.len(), stream.len() + stream.len() % 2);
        prop_assert_eq!(&data[..stream.len()], &stream[..]);
        prop_assert!(data[stream.len()..].iter().all(|&b| b == 0));
        let read = read_file(&file).expect("reads");
        prop_assert_eq!(&read.dataset, &set);
        prop_assert!(read.warnings.is_empty());
    }
}
