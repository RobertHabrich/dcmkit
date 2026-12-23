//! The trailing NULL byte after a deflated data set of odd length (PS3.5 Annex A.5): "If the
//! Deflate algorithm produces an odd number of bytes then a single trailing NULL byte shall be
//! added after the last byte of the deflated bit stream." Both writers — [`write_file`] and a
//! data-set edit of [`edit_file`], at any [`DeflateLevel`] — add it, and every reader takes a
//! deflated data set with it without a warning. One without it, as older writers left it, or with
//! other bytes after the stream, reads with a conformance warning located where the stream ends in
//! the file: a strict read fails at it, a strict recovering read reports it and reads on.

use std::io::Cursor;

use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::encoding::{
    ConformanceWarning, DeflateLevel, EncodeOptions, TransferSyntax, WarningKind, deflate,
    deflate_with,
};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{
    Edit, EditOptions, ErrorCode, ParseError, PathStep, ReadOptions, TagPath, WriteOptions,
    edit_file, edit_file_with, encode_dataset, read_file, read_file_from, read_file_recovering,
    read_file_recovering_from, read_file_with, write_file,
};
use flate2::{Decompress, FlushDecompress, Status};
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

/// Whether the decoder has output left to write when it has taken the last byte of `stream`, a
/// complete raw `deflate` stream of `len` bytes of output: the streams once taken for truncated
/// (#112).
fn outlasts_its_input(stream: &[u8], len: usize) -> bool {
    let mut decoder = Decompress::new(false);
    let mut out = Vec::with_capacity(len + 1);
    let mut all_taken = false;
    loop {
        let taken = usize::try_from(decoder.total_in()).expect("fits");
        let before = out.len();
        let status = decoder
            .decompress_vec(&stream[taken..], &mut out, FlushDecompress::None)
            .expect("not corrupt");
        if all_taken && out.len() > before {
            return true;
        }
        if status == Status::StreamEnd {
            return false;
        }
        all_taken = decoder.total_in() == u64::try_from(stream.len()).expect("fits");
    }
}

/// A data set with a long run, an OB value of zeros, whose raw `deflate` stream has odd length if
/// `odd`, even length otherwise, and is one that [`outlasts_its_input`]. Encoded it is a little
/// longer than 96 KiB, three of the decoder's 32 KiB windows (RFC 1951 §2), so that the last
/// bytes of the run are in a piece of output of their own.
fn dataset_with_long_run(odd: bool) -> Dataset<'static> {
    (0..4)
        .flat_map(|name_len| (0..35).map(move |less| (name_len, less)))
        .map(|(name_len, less)| {
            let mut set = dataset(name_len);
            let zeros = vec![0; 96 * 1024 - 2 * less];
            set.insert(DataElement::bytes(
                tags::ENCAPSULATED_DOCUMENT,
                Vr::Ob,
                zeros,
            ));
            set
        })
        .find(|set| {
            let encoded = explicit(set);
            let stream = deflate(&encoded);
            (stream.len() % 2 == 1) == odd && outlasts_its_input(&stream, encoded.len())
        })
        .expect("some length of the run gives such a stream of each parity")
}

/// Where the data set of a Part-10 file starts: after the File Meta Information, whose group
/// length is the value of its first element (PS3.10 §7.1).
fn meta_end(file: &[u8]) -> usize {
    let length = u32::from_le_bytes(file[140..144].try_into().expect("four bytes"));
    144 + usize::try_from(length).expect("fits")
}

fn write(set: &Dataset<'static>) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::default(), set.clone());
    write_file(&file, DEFLATED, WriteOptions::new())
        .expect("writes")
        .bytes
}

/// `written` with its deflated data set replaced by the raw stream of `set`, unpadded: a file as
/// a writer that left out the pad wrote it.
fn unpadded(written: &[u8], set: &Dataset<'_>) -> Vec<u8> {
    with_trailer(written, &explicit(set), &[])
}

/// `written` with its deflated data set replaced by the raw stream of the encoded data set
/// `encoded` and then `trailer`, whatever it is.
fn with_trailer(written: &[u8], encoded: &[u8], trailer: &[u8]) -> Vec<u8> {
    let mut file = written[..meta_end(written)].to_vec();
    file.extend_from_slice(&deflate(encoded));
    file.extend_from_slice(trailer);
    file
}

/// The warning about what follows the raw stream of `encoded` in a file whose data set starts at
/// `data_start`, if `trailer` follows it: PS3.5 Annex A.5 allows nothing after a stream of even
/// length and a single NULL byte after one of odd length.
fn expected_warning(
    encoded: &[u8],
    data_start: usize,
    trailer: &[u8],
) -> Option<ConformanceWarning> {
    let stream_len = deflate(encoded).len();
    let kind = match (trailer, stream_len % 2 == 1) {
        ([], false) | ([0], true) => return None,
        ([], true) => WarningKind::MissingDeflatePad,
        _ => WarningKind::DataAfterDeflateStream {
            length: u64::try_from(trailer.len()).expect("fits"),
        },
    };
    let stream_end = u64::try_from(data_start + stream_len).expect("fits");
    Some(ConformanceWarning::new(
        stream_end,
        tags::TRANSFER_SYNTAX_UID,
        kind,
    ))
}

/// The code a strict read gives `kind`.
fn code_of(kind: WarningKind) -> ErrorCode {
    match kind {
        WarningKind::OddLength { .. } => ErrorCode::OddLength,
        WarningKind::MissingDeflatePad => ErrorCode::MissingDeflatePad,
        WarningKind::DataAfterDeflateStream { .. } => ErrorCode::DataAfterDeflateStream,
        other => panic!("{other:?} is not of a deflated data set"),
    }
}

/// Asserts that `file` reads back to `set` with no warning or diagnostic, through each reader,
/// leniently and strictly.
fn reads_cleanly(file: &[u8], set: &Dataset<'_>) {
    reads_with_warnings(file, set, &[], &[]);
}

/// Asserts that `file` reads back to `set` through each reader with `warnings`, each of them at
/// the path of the same index in `paths` in a strict recovering read: as warnings when lenient,
/// its first as the error of a strict read, and as diagnostics read past by a strict recovering
/// one.
fn reads_with_warnings(
    file: &[u8],
    set: &Dataset<'_>,
    warnings: &[ConformanceWarning],
    paths: &[TagPath],
) {
    let lenient = ReadOptions::new();
    let strict = ReadOptions::new().with_strict(true);

    let read = read_file(file).expect("reads");
    assert_eq!(&read.dataset, set);
    assert_eq!(read.warnings, warnings);
    let from = read_file_from(&mut Cursor::new(file), lenient).expect("reads");
    assert_eq!(&from.dataset, set);
    assert_eq!(from.warnings, warnings);

    let strictly = read_file_with(file, strict);
    let strictly_from = read_file_from(&mut Cursor::new(file), strict);
    match warnings.first() {
        None => {
            assert_eq!(&strictly.expect("reads strictly").dataset, set);
            assert_eq!(&strictly_from.expect("reads strictly").dataset, set);
        }
        Some(&first) => {
            let error = strictly.expect_err("a strict read fails");
            assert_eq!(error, ParseError::NonConformant(first));
            assert_eq!(error.code(), code_of(first.kind));
            assert_eq!(error.offset(), first.offset);
            assert_eq!(strictly_from.expect_err("a strict read fails"), error);
        }
    }

    for recovered in [
        read_file_recovering(file, lenient).expect("reads"),
        read_file_recovering_from(&mut Cursor::new(file), lenient).expect("reads"),
    ] {
        assert!(
            recovered.diagnostics.is_empty(),
            "{:?}",
            recovered.diagnostics
        );
        assert_eq!(recovered.stopped_at, None);
        assert_eq!(&recovered.file.dataset, set);
        assert_eq!(recovered.file.warnings, warnings);
    }

    for recovered in [
        read_file_recovering(file, strict).expect("reads"),
        read_file_recovering_from(&mut Cursor::new(file), strict).expect("reads"),
    ] {
        assert_eq!(recovered.stopped_at, None, "read past");
        assert_eq!(&recovered.file.dataset, set, "the data set complete");
        assert!(recovered.file.warnings.is_empty(), "defects instead");
        let found: Vec<_> = recovered
            .diagnostics
            .iter()
            .map(|d| (d.code, d.offset, d.path.clone()))
            .collect();
        let expected: Vec<_> = warnings
            .iter()
            .zip(paths)
            .map(|(warning, path)| (code_of(warning.kind), warning.offset, path.clone()))
            .collect();
        assert_eq!(found, expected);
    }
}

/// Asserts that `file` reads back to `set` through each reader with the one `warning` about the
/// deflated stream, of the data set as a whole.
fn reads_with_stream_warning(file: &[u8], set: &Dataset<'_>, warning: ConformanceWarning) {
    reads_with_warnings(file, set, &[warning], &[TagPath::default()]);
}

fn patient_name_path() -> TagPath {
    TagPath::new(vec![PathStep::element(tags::PATIENT_NAME)])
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
    .expect("edits")
    .bytes;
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
    .expect("edits")
    .bytes;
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
        .expect("edits")
        .bytes;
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
fn an_odd_deflated_stream_without_its_pad_reads_with_a_warning() {
    // Covers: REQ-ENC-0010
    // As writers before the pad left it: the stream ends the file.
    let set = dataset_with_stream(true);
    let file = unpadded(&write(&set), &set);
    assert_eq!(file.len() % 2, 1, "the stream is unpadded");
    let warning = ConformanceWarning::new(
        u64::try_from(file.len()).expect("fits"),
        tags::TRANSFER_SYNTAX_UID,
        WarningKind::MissingDeflatePad,
    );
    assert_eq!(
        expected_warning(&explicit(&set), meta_end(&file), &[]),
        Some(warning),
        "where the pad is missing: at the end of the file"
    );
    reads_with_stream_warning(&file, &set, warning);
}

#[test]
// Deflating a hundred kilobytes many times over takes too long under Miri; the tests of `inflate`
// cover the same streams there.
#[cfg_attr(miri, ignore)]
fn a_long_run_in_an_even_deflated_stream_reads_cleanly() {
    // Covers: REQ-ENC-0010, REQ-ENC-0015
    // No pad follows an even stream, so the file ends with it, while the decoder still has some
    // of the run to write: complete, not truncated.
    let set = dataset_with_long_run(false);
    let encoded = explicit(&set);
    let stream = deflate(&encoded);
    assert_eq!(stream.len() % 2, 0, "the case of an even stream");
    assert!(outlasts_its_input(&stream, encoded.len()));

    let file = write(&set);
    assert_eq!(&file[meta_end(&file)..], &stream[..], "the stream alone");
    reads_cleanly(&file, &set);
}

#[test]
#[cfg_attr(miri, ignore)] // as above
fn a_long_run_in_an_odd_deflated_stream_without_its_pad_reads_with_a_warning() {
    // Covers: REQ-ENC-0010, REQ-PARSE-0012
    let set = dataset_with_long_run(true);
    let encoded = explicit(&set);
    let stream = deflate(&encoded);
    assert_eq!(stream.len() % 2, 1, "the case of an odd stream");
    assert!(outlasts_its_input(&stream, encoded.len()));

    let file = unpadded(&write(&set), &set);
    assert_eq!(&file[meta_end(&file)..], &stream[..], "the stream alone");
    let warning = expected_warning(&encoded, meta_end(&file), &[]).expect("the pad is missing");
    assert_eq!(code_of(warning.kind).to_string(), "P0302");
    // The recovering reads among these report nothing else, so no P0105 either.
    reads_with_stream_warning(&file, &set, warning);
}

#[test]
fn what_follows_the_deflated_stream_is_checked_against_annex_a5() {
    // Covers: REQ-ENC-0010
    // A gzip trailer, CRC-32 and ISIZE, as some producers leave after the stream.
    let gzip_trailer: &[u8] = &[0x9E, 0x3C, 0x5A, 0x01, 0x1A, 0x02, 0x04, 0x00];
    let after = |length| Some(WarningKind::DataAfterDeflateStream { length });
    // (odd stream, trailer, warning kind if any)
    let cases: [(bool, &[u8], Option<WarningKind>); 9] = [
        (false, &[], None),
        (true, &[0], None),
        (true, &[], Some(WarningKind::MissingDeflatePad)),
        (true, &[0, 0], after(2)),
        (true, &[0xFF], after(1)),
        (true, &[0, 0x47, 0x41, 0x52], after(4)),
        (true, gzip_trailer, after(8)),
        (false, &[0], after(1)),
        (false, &[0xFF], after(1)),
    ];
    for (odd, trailer, kind) in cases {
        let set = dataset_with_stream(odd);
        let encoded = explicit(&set);
        let file = with_trailer(&write(&set), &encoded, trailer);
        let stream_end = meta_end(&file) + deflate(&encoded).len();
        let expected = kind.map(|kind| {
            let offset = u64::try_from(stream_end).expect("fits");
            ConformanceWarning::new(offset, tags::TRANSFER_SYNTAX_UID, kind)
        });
        assert_eq!(
            expected_warning(&encoded, meta_end(&file), trailer),
            expected,
            "odd {odd}, {trailer:02X?}"
        );
        match expected {
            None => reads_cleanly(&file, &set),
            Some(warning) => reads_with_stream_warning(&file, &set, warning),
        }
    }
}

#[test]
fn the_codes_of_the_deflated_stream_warnings_are_p0302_and_p0303() {
    // Covers: REQ-ENC-0010, REQ-PARSE-0012
    assert_eq!(ErrorCode::MissingDeflatePad.to_string(), "P0302");
    assert_eq!(ErrorCode::DataAfterDeflateStream.to_string(), "P0303");
    let set = dataset_with_stream(true);
    let file = unpadded(&write(&set), &set);
    let strict = ReadOptions::new().with_strict(true);
    let recovered = read_file_recovering(&file, strict).expect("reads");
    let [diagnostic] = &recovered.diagnostics[..] else {
        panic!("one defect: {:?}", recovered.diagnostics)
    };
    assert!(diagnostic.path.is_empty(), "the data set as a whole");
    assert!(
        diagnostic.to_string().starts_with("P0302: "),
        "{diagnostic}"
    );
    assert!(
        diagnostic.message.contains("PS3.5 Annex A.5"),
        "{diagnostic}"
    );
}

#[test]
fn the_stream_warning_follows_the_data_set_warnings() {
    // Covers: REQ-ENC-0010, REQ-ENC-0009
    // The data set's own departure — an odd-length Patient ID, appended after Patient's Name —
    // is in the inflated stream and comes first; the bytes after the stream come at the end.
    let mut set = dataset(4);
    let mut encoded = explicit(&set);
    let id_at = u64::try_from(encoded.len()).expect("fits");
    let id = tags::PATIENT_ID;
    for half in [id.group, id.element] {
        encoded.extend_from_slice(&half.to_le_bytes());
    }
    encoded.extend_from_slice(b"LO");
    encoded.extend_from_slice(&3_u16.to_le_bytes());
    encoded.extend_from_slice(b"ABC");
    set.insert(DataElement::bytes(id, Vr::Lo, b"ABC".to_vec()));

    let trailer = [0xFF];
    let file = with_trailer(&write(&dataset(4)), &encoded, &trailer);
    let stream_warning =
        expected_warning(&encoded, meta_end(&file), &trailer).expect("a byte after the stream");
    let odd_length = ConformanceWarning::new(id_at, id, WarningKind::OddLength { length: 3 });
    reads_with_warnings(
        &file,
        &set,
        &[odd_length, stream_warning],
        &[
            TagPath::new(vec![PathStep::element(id)]),
            TagPath::default(),
        ],
    );
}

#[test]
fn a_read_stopped_before_an_element_does_not_look_past_the_stream() {
    // Covers: REQ-PARSE-0013
    // Nothing after the element stopped before is looked at, and the bytes after the stream
    // come after every element.
    let set = dataset_with_stream(true);
    let file = unpadded(&write(&set), &set);
    let options = ReadOptions::new()
        .with_strict(true)
        .with_stop_before(tags::PATIENT_NAME);
    let read = read_file_with(&file, options).expect("reads");
    assert!(read.warnings.is_empty());
    assert!(
        read.dataset.get(tags::PATIENT_NAME).is_none(),
        "stopped before"
    );
    let recovered = read_file_recovering(&file, options).expect("reads");
    assert!(recovered.diagnostics.is_empty());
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
    for (input, is_padded) in [(padded, true), (legacy, false)] {
        // No edits at all: the input, byte for byte, pad or no pad.
        assert_eq!(
            edit_file(&input, &[], &ReadOptions::new())
                .expect("edits")
                .bytes,
            input
        );
        // An edit of the File Meta Information only: the compressed bytes are copied.
        let edited = edit_file(
            &input,
            std::slice::from_ref(&insert_title),
            &ReadOptions::new(),
        )
        .expect("edits")
        .bytes;
        assert_eq!(
            edited[meta_end(&edited)..],
            input[meta_end(&input)..],
            "the deflated data set as it was"
        );
        if is_padded {
            reads_cleanly(&edited, &set);
        } else {
            let warning =
                expected_warning(&explicit(&set), meta_end(&edited), &[]).expect("unpadded");
            assert_eq!(warning.kind, WarningKind::MissingDeflatePad);
            reads_with_stream_warning(&edited, &set, warning);
        }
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
        let strictly = read_file_with(&file, ReadOptions::new().with_strict(true)).expect("reads");
        prop_assert_eq!(&strictly.dataset, &set);
    }

    #[test]
    fn whatever_follows_the_stream_warns_unless_it_is_the_pad(
        // Covers: REQ-ENC-0010
        name_len in 0_usize..256,
        trailer in prop_oneof![
            Just(Vec::new()),
            Just(vec![0]),
            proptest::collection::vec(any::<u8>(), 1..12),
        ],
    ) {
        let set = dataset(name_len);
        let encoded = explicit(&set);
        let file = with_trailer(&write(&set), &encoded, &trailer);
        let expected = expected_warning(&encoded, meta_end(&file), &trailer);
        let read = read_file(&file).expect("reads");
        prop_assert_eq!(&read.dataset, &set);
        prop_assert_eq!(read.warnings, Vec::from_iter(expected));
        let strictly = read_file_with(&file, ReadOptions::new().with_strict(true));
        match expected {
            None => prop_assert_eq!(&strictly.expect("reads").dataset, &set),
            Some(warning) => prop_assert_eq!(
                strictly.expect_err("fails"),
                ParseError::NonConformant(warning)
            ),
        }
    }
}
