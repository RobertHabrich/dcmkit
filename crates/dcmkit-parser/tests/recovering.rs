//! The recovering read (REQ-PARSE-0012): conformant files cut short or damaged anywhere read up
//! to the defect, with a diagnostic located at it; the defects it reads past; and what it does
//! with input that is not DICOM at all.
//!
//! The conformant files are the fuzzers' committed seeds (`fuzz/seeds/`), which cover every
//! encoding and structure the reader handles: `cargo xtask fuzz-seeds` regenerates them.

use std::path::Path;
use std::sync::LazyLock;

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{tags, uids};
use dcmkit_encoding::{DecodeError, RawElement, TransferSyntax, encode_element};
use dcmkit_object::{DataElement, Origin, Value};
use dcmkit_parser::{
    ErrorCode, ParseError, PathStep, ReadOptions, RecoveredFile, TagPath, Token, TokenError,
    TokenReader, read_file, read_file_recovering, read_file_with,
};
use proptest::prelude::*;

/// Where the File Meta Information starts, after the File Preamble and `DICM` magic.
const MAGIC_END: usize = 132;

fn seed(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds")
        .join(name);
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{}: {e}; run `cargo xtask fuzz-seeds`", path.display()))
}

fn recover(bytes: &[u8]) -> RecoveredFile<'_> {
    read_file_recovering(bytes, ReadOptions::new()).expect("recognizably DICOM")
}

fn offset(position: usize) -> u64 {
    u64::try_from(position).expect("fits")
}

fn path(steps: &[PathStep]) -> TagPath {
    TagPath::new(steps.to_vec())
}

/// A top-level element of a data set, and the bytes it spans in the file.
#[derive(Debug, Clone, Copy)]
struct Extent {
    tag: Tag,
    start: u64,
    end: u64,
}

/// A conformant Part-10 file, and where each top-level element of its data set lies.
struct Conformant {
    name: &'static str,
    bytes: Vec<u8>,
    dataset_start: usize,
    extents: Vec<Extent>,
}

impl Conformant {
    fn load(name: &'static str) -> Self {
        let bytes = seed(name);
        let transfer_syntax = read_file(&bytes)
            .expect("conformant")
            .meta
            .transfer_syntax()
            .expect("supported");
        // (0002,0000) is the first element: tag, VR, 2-byte length, then the UL value.
        let group_length = u32::from_le_bytes(
            bytes[MAGIC_END + 8..MAGIC_END + 12]
                .try_into()
                .expect("four bytes"),
        );
        let dataset_start = MAGIC_END + 12 + usize::try_from(group_length).expect("fits");

        let mut tokens = TokenReader::with_base_offset(
            &bytes[dataset_start..],
            transfer_syntax,
            offset(dataset_start),
        );
        let mut extents: Vec<Extent> = Vec::new();
        loop {
            let top_level = tokens.depth() == 0;
            match tokens.next_token().expect("conformant") {
                None => break,
                Some(Token::Element { offset, header }) if top_level => {
                    if let Some(last) = extents.last_mut() {
                        last.end = offset;
                    }
                    extents.push(Extent {
                        tag: header.tag,
                        start: offset,
                        end: 0,
                    });
                }
                Some(_) => {}
            }
        }
        if let Some(last) = extents.last_mut() {
            last.end = offset(bytes.len());
        }
        assert!(extents.len() > 3, "{name}: a few elements to cut through");
        Self {
            name,
            bytes,
            dataset_start,
            extents,
        }
    }

    /// The top-level element whose bytes hold `position`.
    fn containing(&self, position: u64) -> Extent {
        *self
            .extents
            .iter()
            .find(|e| e.start <= position && position < e.end)
            .expect("in the data set")
    }
}

/// The conformant files, one per encoding and structure: sequences of either length form,
/// encapsulated Pixel Data, implicit VR, big endian. The deflated seed is checked on its own:
/// its data set is not read in part (see `a_truncated_deflated_file_keeps_its_meta_information`).
static CONFORMANT: LazyLock<Vec<Conformant>> = LazyLock::new(|| {
    [
        "explicit-le.dcm",
        "explicit-le-undefined-lengths.dcm",
        "implicit-le.dcm",
        "encapsulated-jpeg.dcm",
        "explicit-be.dcm",
    ]
    .into_iter()
    .map(Conformant::load)
    .collect()
});

proptest! {
    #[test]
    fn a_file_cut_short_reads_up_to_the_cut_with_a_diagnostic_located_there(
        which in 0..5_usize,
        cut in any::<prop::sample::Index>(),
        strict in any::<bool>(),
    ) {
        // Covers: REQ-PARSE-0012
        let file = &CONFORMANT[which];
        let original = read_file(&file.bytes).expect("conformant");
        let cut = MAGIC_END + cut.index(file.bytes.len() - MAGIC_END);
        let options = ReadOptions::new().with_strict(strict);
        let read = read_file_recovering(&file.bytes[..cut], options).expect("recognizably DICOM");
        let at = offset(cut);
        let name = file.name;

        if cut < file.dataset_start {
            // Inside the File Meta Information: no data set yet.
            prop_assert!(read.file.dataset.is_empty());
            let [diagnostic] = &read.diagnostics[..] else {
                panic!("{name} cut at {cut}: {:?}", read.diagnostics);
            };
            prop_assert_eq!(diagnostic.offset, at, "{}: {}", name, diagnostic);
            prop_assert!(diagnostic.code.is_end_of_input(), "{}: {}", name, diagnostic);
            return Ok(());
        }
        prop_assert_eq!(&read.file.meta, &original.meta);

        let boundary = cut == file.dataset_start || file.extents.iter().any(|e| e.start == at);
        if boundary {
            // Cut between top-level elements: a shorter, conformant file.
            prop_assert!(read.diagnostics.is_empty(), "{name} cut at {cut}: {:?}", read.diagnostics);
            prop_assert!(read.is_complete());
            for extent in &file.extents {
                let kept = read.file.dataset.get(extent.tag);
                if extent.end <= at {
                    prop_assert_eq!(kept, original.dataset.get(extent.tag));
                } else {
                    prop_assert!(kept.is_none());
                }
            }
            return Ok(());
        }

        // The one defect: the input ends where it was cut.
        let [diagnostic] = &read.diagnostics[..] else {
            panic!("{name} cut at {cut}: {:?}", read.diagnostics);
        };
        prop_assert_eq!(diagnostic.offset, at, "{}: {}", name, diagnostic);
        prop_assert!(diagnostic.code.is_end_of_input(), "{}: {}", name, diagnostic);
        let cut_through = file.containing(at);
        // Its tag, unless the input ends before the whole tag.
        let tag = (at >= cut_through.start + 4).then_some(PathStep::Tag(cut_through.tag));
        prop_assert_eq!(diagnostic.path.steps().first(), tag.as_ref(), "{}: {}", name, diagnostic);
        let stopped_at = read.stopped_at.expect("stopped");
        prop_assert!(cut_through.start <= stopped_at && stopped_at <= at, "{name}: stopped at {stopped_at}");

        // Everything before the element cut through is read as it was; nothing after it.
        for extent in &file.extents {
            let kept = read.file.dataset.get(extent.tag);
            if extent.end <= cut_through.start {
                prop_assert_eq!(kept, original.dataset.get(extent.tag), "{}", name);
            } else if extent.start > cut_through.start {
                prop_assert!(kept.is_none(), "{name}: {:?}", extent.tag);
            }
        }
        // The element cut through is kept only as far as it was read: a sequence or
        // encapsulated Pixel Data with the items or fragments before the cut.
        if let Some(kept) = read.file.dataset.get(cut_through.tag) {
            let whole = original.dataset.get(cut_through.tag).expect("in the original");
            prop_assert_eq!(kept.vr, whole.vr);
            match (&kept.value, &whole.value) {
                (Value::Sequence(part), Value::Sequence(all)) => {
                    prop_assert!(part.len() <= all.len());
                    let complete = part.len().saturating_sub(1);
                    prop_assert_eq!(&part[..complete], &all[..complete]);
                }
                (Value::Encapsulated(part), Value::Encapsulated(all)) => {
                    prop_assert!(all.fragments.starts_with(&part.fragments));
                }
                (kept, _) => panic!("{name}: {:?} kept though cut short: {kept:?}", cut_through.tag),
            }
        }
    }

    #[test]
    fn a_damaged_file_reads_up_to_the_damaged_element(
        which in 0..5_usize,
        at in any::<prop::sample::Index>(),
        byte in any::<u8>(),
    ) {
        // Covers: REQ-PARSE-0012
        let file = &CONFORMANT[which];
        let original = read_file(&file.bytes).expect("conformant");
        let at = file.dataset_start + at.index(file.bytes.len() - file.dataset_start);
        prop_assume!(file.bytes[at] != byte);
        let mut damaged = file.bytes.clone();
        damaged[at] = byte;
        let damaged_element = file.containing(offset(at));

        let read = recover(&damaged);
        prop_assert_eq!(&read.file.meta, &original.meta);
        // What lies before the damage reads as before. (Not necessarily the same value: a
        // damaged tag may repeat an earlier one and replace its element.)
        for extent in file.extents.iter().filter(|e| e.end <= damaged_element.start) {
            prop_assert!(read.file.dataset.get(extent.tag).is_some(), "{}: {:?}", file.name, extent.tag);
        }
        // No defect is found before the damage, and they are reported in input order.
        let offsets: Vec<u64> = read.diagnostics.iter().map(|d| d.offset).collect();
        prop_assert!(offsets.iter().all(|&o| damaged_element.start <= o && o <= offset(damaged.len())), "{}: {:?}", file.name, read.diagnostics);
        prop_assert!(offsets.is_sorted(), "{}: {:?}", file.name, read.diagnostics);
        if let Some(stopped_at) = read.stopped_at {
            prop_assert!(damaged_element.start <= stopped_at && stopped_at <= offset(damaged.len()));
            prop_assert!(!read.diagnostics.is_empty());
        }
        // A read that does not recover fails exactly when there is a defect, with its code.
        match read_file(&damaged) {
            Ok(file) => {
                prop_assert!(read.diagnostics.is_empty());
                prop_assert_eq!(&read.file, &file);
            }
            Err(error) => {
                prop_assert_eq!(read.diagnostics.first().map(|d| d.code), Some(error.code()));
            }
        }
    }
}

#[test]
fn a_file_cut_short_inside_pixel_data_keeps_every_other_element() {
    // Covers: REQ-PARSE-0012
    // As an interrupted transfer leaves a file: the input ends inside the Pixel Data value.
    let file = &CONFORMANT[0];
    let pixel_data = *file.extents.last().expect("elements");
    assert_eq!(pixel_data.tag, tags::PIXEL_DATA);
    let cut = usize::try_from(pixel_data.end).expect("fits") - 10;
    let bytes = &file.bytes[..cut];

    let read = recover(bytes);
    let original = read_file(&file.bytes).expect("conformant");
    assert_eq!(read.file.meta, original.meta);
    assert_eq!(read.file.dataset.len(), original.dataset.len() - 1);
    for element in &original.dataset {
        let kept = read.file.dataset.get(element.tag);
        if element.tag == tags::PIXEL_DATA {
            assert!(kept.is_none(), "cut short");
        } else {
            assert_eq!(kept, Some(element), "everything else");
        }
    }
    assert_eq!(read.diagnostics.len(), 1);
    let diagnostic = &read.diagnostics[0];
    assert_eq!(diagnostic.code, ErrorCode::UnexpectedEof);
    assert_eq!(diagnostic.offset, offset(cut), "located at the cut");
    assert_eq!(diagnostic.path, path(&[PathStep::Tag(tags::PIXEL_DATA)]));
    assert_eq!(
        diagnostic.message,
        format!(
            "the input ends at byte offset {cut}, inside data element (7FE0,0010) at byte offset {}",
            pixel_data.start
        )
    );
    assert_eq!(read.stopped_at, Some(pixel_data.start));

    // A read that does not recover fails as it always did, at the element.
    let error = read_file(bytes).expect_err("cut short");
    assert_eq!(error.offset(), pixel_data.start);
    assert_eq!(error.code(), ErrorCode::UnexpectedEof);
}

/// The offset of `needle` in `haystack`, which holds it once.
fn find(haystack: &[u8], needle: &[u8]) -> usize {
    let mut at = haystack
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| *w == needle);
    let (first, _) = at.next().expect("present");
    assert!(at.next().is_none(), "present once");
    first
}

#[test]
fn a_file_cut_short_inside_a_nested_item_keeps_the_sequences_read_so_far() {
    // Covers: REQ-PARSE-0012
    let file = &CONFORMANT[1]; // undefined lengths throughout
    // Referenced SOP Instance UID, in the one item of Source Image Sequence, in the first item of
    // Referenced Image Sequence.
    let cut = find(&file.bytes, b"1.2.3.4.5.6\0") + 4;
    let read = recover(&file.bytes[..cut]);

    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, ErrorCode::UnexpectedEof);
    assert_eq!(diagnostic.offset, offset(cut));
    assert_eq!(
        diagnostic.path.to_string(),
        "(0008,1140)[0].(0008,2112)[0].(0008,1155)"
    );

    let items = read
        .file
        .dataset
        .get(tags::REFERENCED_IMAGE_SEQUENCE)
        .and_then(DataElement::items)
        .expect("the outer sequence, as far as read");
    assert_eq!(items.len(), 1, "the second item is past the cut");
    assert!(items[0].get(tags::REFERENCED_SOP_CLASS_UID).is_some());
    let nested = items[0]
        .get(tags::SOURCE_IMAGE_SEQUENCE)
        .and_then(DataElement::items)
        .expect("the nested sequence, as far as read");
    assert_eq!(nested.len(), 1);
    assert!(nested[0].is_empty(), "its element is cut short");
    assert!(read.file.dataset.get(tags::SOP_INSTANCE_UID).is_some());
    assert!(read.file.dataset.get(tags::PATIENT_NAME).is_none());
}

#[test]
fn input_ending_inside_an_undefined_length_item_is_located_at_its_end() {
    // Covers: REQ-PARSE-0012
    let file = &CONFORMANT[1];
    // Right after the second item's Item tag and length: inside it, between tokens.
    let second_item = find(&file.bytes, b"1.2.3.4.5.7\0") - 8 - 8;
    let cut = second_item + 8;
    let read = recover(&file.bytes[..cut]);
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, ErrorCode::UnterminatedItem);
    assert_eq!(diagnostic.offset, offset(cut));
    assert_eq!(diagnostic.path.to_string(), "(0008,1140)[1]");
    assert_eq!(read.stopped_at, Some(offset(cut)));
    let items = read
        .file
        .dataset
        .get(tags::REFERENCED_IMAGE_SEQUENCE)
        .and_then(DataElement::items)
        .expect("kept");
    assert_eq!(items.len(), 2);
    assert!(items[1].is_empty());
}

/// A Part-10 file declaring `transfer_syntax` with `dataset` as its data set's bytes, and where
/// the data set starts.
fn part10(transfer_syntax: &str, dataset: &[u8]) -> (Vec<u8>, usize) {
    let mut meta = Vec::new();
    let mut uid = transfer_syntax.as_bytes().to_vec();
    if uid.len() % 2 == 1 {
        uid.push(0);
    }
    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    encode_element(
        &RawElement::new(tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid),
        explicit,
        &mut meta,
    )
    .expect("encodes");
    let mut bytes = vec![0; 128];
    bytes.extend_from_slice(b"DICM");
    let group_length = u32::try_from(meta.len()).expect("fits").to_le_bytes();
    encode_element(
        &RawElement::new(
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            Vr::Ul,
            group_length.to_vec(),
        ),
        explicit,
        &mut bytes,
    )
    .expect("encodes");
    bytes.extend_from_slice(&meta);
    let start = bytes.len();
    bytes.extend_from_slice(dataset);
    (bytes, start)
}

/// Explicit VR Little Endian elements, encoded.
fn explicit(elements: &[(Tag, Vr, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for &(tag, vr, value) in elements {
        encode_element(
            &RawElement::new(tag, vr, value.to_vec()),
            TransferSyntax::ExplicitVrLittleEndian,
            &mut out,
        )
        .expect("encodes");
    }
    out
}

#[test]
fn a_header_that_does_not_decode_stops_reading_at_its_element() {
    // Covers: REQ-PARSE-0012
    let mut dataset = explicit(&[
        (tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0"),
        (tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        (tags::PATIENT_ID, Vr::Lo, b"12"),
    ]);
    let name_at = 14; // after the 14-byte SOP Class UID element
    dataset[name_at + 4..name_at + 6].copy_from_slice(b"??");
    let (bytes, start) = part10(uids::EXPLICIT_VR_LITTLE_ENDIAN, &dataset);
    let read = recover(&bytes);

    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    let element = offset(start + name_at);
    assert_eq!(diagnostic.code, ErrorCode::UnknownVr);
    assert_eq!(diagnostic.offset, element, "at the element, not the end");
    assert_eq!(diagnostic.path, path(&[PathStep::Tag(tags::PATIENT_NAME)]));
    assert_eq!(
        diagnostic.message,
        format!("unknown VR code [63, 63] at byte offset {element}")
    );
    assert_eq!(read.stopped_at, Some(element));
    assert_eq!(read.file.dataset.len(), 1, "only what precedes it");
    assert!(read.file.dataset.get(tags::SOP_CLASS_UID).is_some());
    assert_eq!(
        read_file(&bytes).expect_err("malformed").code(),
        ErrorCode::UnknownVr
    );
}

#[test]
fn an_sv_or_uv_in_the_short_length_form_stops_reading_at_its_element() {
    // Covers: REQ-PARSE-0012, REQ-ENC-0002
    // SV and UV take the reserved bytes and a 32-bit length in Explicit VR (PS3.5 §7.1.2); an
    // earlier build of this library wrote them with a 16-bit length instead. Read as PS3.5 has
    // it, such an element's 16-bit length is taken for the reserved bytes and the low half of its
    // first 64-bit value for the length: here 1024, more than the input holds.
    for (tag, vr) in [
        (tags::SELECTOR_SV_VALUE, b"SV"),
        (tags::SELECTOR_UV_VALUE, b"UV"),
    ] {
        let mut dataset = explicit(&[
            (tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0"),
            (tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        ]);
        let legacy_at = dataset.len();
        dataset.extend_from_slice(&tag.group.to_le_bytes());
        dataset.extend_from_slice(&tag.element.to_le_bytes());
        dataset.extend_from_slice(vr);
        dataset.extend_from_slice(&8_u16.to_le_bytes());
        dataset.extend_from_slice(&1024_u64.to_le_bytes());
        dataset.extend(explicit(&[(tags::PIXEL_DATA, Vr::Ow, &[0; 4])]));
        let (bytes, start) = part10(uids::EXPLICIT_VR_LITTLE_ENDIAN, &dataset);
        let element = offset(start + legacy_at);

        assert_eq!(
            read_file(&bytes),
            Err(ParseError::Token(TokenError::Decode {
                offset: element,
                source: DecodeError::UnexpectedEof,
            })),
            "{tag}"
        );

        let read = recover(&bytes);
        let [diagnostic] = &read.diagnostics[..] else {
            panic!("{tag}: {:?}", read.diagnostics)
        };
        assert_eq!(diagnostic.code, ErrorCode::UnexpectedEof, "{tag}");
        assert_eq!(diagnostic.offset, offset(bytes.len()), "{tag}");
        assert_eq!(diagnostic.path, path(&[PathStep::Tag(tag)]), "{tag}");
        assert_eq!(read.stopped_at, Some(element), "{tag}");
        assert_eq!(read.file.dataset.len(), 2, "{tag}: only what precedes it");
        assert!(read.file.dataset.get(tags::PATIENT_NAME).is_some(), "{tag}");
    }
}

#[test]
fn an_offset_table_of_part_entries_is_read_past_as_empty() {
    // Covers: REQ-PARSE-0012
    // Encapsulated Pixel Data whose Basic Offset Table is 6 bytes: not whole 32-bit entries.
    let mut dataset = explicit(&[(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN")]);
    dataset.extend_from_slice(&[
        0xE0, 0x7F, 0x10, 0x00, b'O', b'B', 0, 0, 0xFF, 0xFF, 0xFF, 0xFF,
    ]);
    let table = dataset.len();
    dataset.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    dataset.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0, 4, 0, 0, 0, 0xFF, 0xD8, 0xFF, 0xD9]);
    dataset.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
    let (bytes, start) = part10(uids::JPEG_BASELINE8_BIT, &dataset);
    let read = recover(&bytes);

    assert!(read.is_complete(), "read on to the end");
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, ErrorCode::InvalidOffsetTable);
    assert_eq!(diagnostic.offset, offset(start + table));
    assert_eq!(diagnostic.path.to_string(), "(7FE0,0010)[0]");
    let data = read
        .file
        .dataset
        .get(tags::PIXEL_DATA)
        .and_then(DataElement::encapsulated)
        .expect("kept");
    assert!(data.offset_table.is_empty(), "read as empty");
    assert_eq!(data.fragments, [vec![0xFF, 0xD8, 0xFF, 0xD9]]);

    // A read that does not recover fails at it, as it always did.
    assert_eq!(
        read_file(&bytes),
        Err(ParseError::InvalidOffsetTable {
            offset: offset(start + table)
        })
    );
}

#[test]
fn reading_strictly_records_each_departure_from_the_encoding_rules_and_reads_on() {
    // Covers: REQ-PARSE-0012, REQ-ENC-0009
    let bytes = seed("odd-lengths.dcm");
    let lenient = read_file(&bytes).expect("reads leniently");
    assert!(!lenient.warnings.is_empty(), "the seed has odd lengths");

    let read = recover(&bytes);
    assert!(
        read.diagnostics.is_empty(),
        "lenient: warnings, not defects"
    );
    assert_eq!(read.file, lenient);

    let strict = read_file_recovering(&bytes, ReadOptions::new().with_strict(true))
        .expect("recognizably DICOM");
    assert!(strict.is_complete());
    assert!(strict.file.warnings.is_empty(), "defects now, not warnings");
    assert_eq!(
        strict.file.dataset, lenient.dataset,
        "the values read as they are"
    );
    let found: Vec<(ErrorCode, u64, Option<PathStep>)> = strict
        .diagnostics
        .iter()
        .map(|d| (d.code, d.offset, d.path.steps().last().copied()))
        .collect();
    let expected: Vec<(ErrorCode, u64, Option<PathStep>)> = lenient
        .warnings
        .iter()
        .map(|w| (ErrorCode::OddLength, w.offset, Some(PathStep::Tag(w.tag))))
        .collect();
    assert_eq!(found, expected);
    let first =
        read_file_with(&bytes, ReadOptions::new().with_strict(true)).expect_err("not conformant");
    assert_eq!(first.code(), ErrorCode::OddLength);
    assert_eq!(first.offset(), strict.diagnostics[0].offset);
}

#[test]
fn a_file_without_defects_reads_as_it_does_without_recovering() {
    // Covers: REQ-PARSE-0012
    let names = [
        "explicit-le.dcm",
        "explicit-le-undefined-lengths.dcm",
        "implicit-le.dcm",
        "deflated.dcm",
        "encapsulated-jpeg.dcm",
        "explicit-be.dcm",
        "raw-implicit-le.dcm",
        "raw-explicit-le.dcm",
        "raw-meta-group.dcm",
        "odd-lengths.dcm",
    ];
    for name in names {
        let bytes = seed(name);
        for strict in [false, true] {
            let options = ReadOptions::new().with_allow_raw(true).with_strict(strict);
            let read = read_file_recovering(&bytes, options).expect("recognizably DICOM");
            match read_file_with(&bytes, options) {
                Ok(file) => {
                    assert!(
                        read.diagnostics.is_empty(),
                        "{name}: {:?}",
                        read.diagnostics
                    );
                    assert!(read.is_complete());
                    assert_eq!(read.file, file, "{name}");
                }
                Err(error) => {
                    assert!(strict, "{name}: {error}");
                    assert_eq!(read.diagnostics[0].code, error.code(), "{name}");
                }
            }
        }
    }
}

#[test]
fn input_that_is_no_dicom_at_all_is_still_an_error() {
    // Covers: REQ-PARSE-0012
    assert_eq!(
        read_file_recovering(&[0; 100], ReadOptions::new()),
        Err(ParseError::Truncated { offset: 100 })
    );
    assert_eq!(
        read_file_recovering(&[0; 300], ReadOptions::new()),
        Err(ParseError::MissingMagic { offset: 128 })
    );
    let raw = ReadOptions::new().with_allow_raw(true);
    assert_eq!(
        read_file_recovering(b"%PDF-1.7 not a data set at all", raw),
        Err(ParseError::UnrecognizedEncoding { offset: 0 })
    );
}

#[test]
fn a_file_meta_group_that_does_not_end_where_declared_stops_with_what_it_holds() {
    // Covers: REQ-PARSE-0012
    let file = &CONFORMANT[0];
    let original = read_file(&file.bytes).expect("conformant");

    // Cut inside the group: the elements before the cut are kept.
    let cut = file.dataset_start - 3;
    let read = recover(&file.bytes[..cut]);
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, ErrorCode::UnexpectedEof);
    assert_eq!(diagnostic.offset, offset(cut));
    assert!(read.file.dataset.is_empty());
    let meta = read.file.meta.elements();
    assert!(!meta.is_empty() && meta.len() < original.meta.elements().len());
    for element in meta {
        assert_eq!(original.meta.elements().get(element.tag), Some(element));
    }

    // (0002,0000) too small: the last element runs past the group's declared end.
    let mut short = file.bytes.clone();
    let declared = u32::from_le_bytes(short[MAGIC_END + 8..MAGIC_END + 12].try_into().unwrap());
    short[MAGIC_END + 8..MAGIC_END + 12].copy_from_slice(&(declared - 2).to_le_bytes());
    let read = recover(&short);
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    let group_end = file.dataset_start - 2;
    assert_eq!(diagnostic.code, ErrorCode::UnexpectedEof);
    assert_eq!(diagnostic.offset, offset(group_end), "where the group ends");
    assert!(
        diagnostic
            .message
            .starts_with(&format!("the File Meta Information group ends at byte offset {group_end}, inside data element (0002,")),
        "{diagnostic}"
    );
    assert!(
        read.file.dataset.is_empty(),
        "the data set's start is unknown"
    );

    // (0002,0000) missing: nothing is known of the group.
    let mut missing = file.bytes.clone();
    missing[MAGIC_END + 2] = 0x01; // (0002,0001)
    let read = recover(&missing);
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, ErrorCode::MissingGroupLength);
    assert_eq!(diagnostic.offset, offset(MAGIC_END));
    assert_eq!(diagnostic.path.to_string(), "(0002,0001)");
    assert_eq!(read.stopped_at, Some(offset(MAGIC_END)));
    assert!(read.file.meta.elements().is_empty());
}

#[test]
fn an_unsupported_transfer_syntax_keeps_the_file_meta_information() {
    // Covers: REQ-PARSE-0012
    let dataset = explicit(&[(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN")]);
    let (bytes, start) = part10(uids::JPIP_REFERENCED, &dataset);
    let read = recover(&bytes);
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, ErrorCode::UnsupportedTransferSyntax);
    assert_eq!(diagnostic.path.to_string(), "(0002,0010)");
    assert_eq!(
        read.stopped_at,
        Some(offset(start)),
        "after the File Meta Information"
    );
    assert_eq!(
        read.file.meta.transfer_syntax_uid(),
        Some(uids::JPIP_REFERENCED)
    );
    assert!(read.file.dataset.is_empty());
}

#[test]
fn a_truncated_deflated_file_keeps_its_meta_information() {
    // Covers: REQ-PARSE-0012
    // The data set is not read in part: the stream is inflated as a whole before it is read.
    let bytes = seed("deflated.dcm");
    let original = read_file(&bytes).expect("conformant");
    let cut = bytes.len() - 20;
    let read = recover(&bytes[..cut]);
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, ErrorCode::TruncatedDeflateStream);
    assert_eq!(diagnostic.offset, offset(cut), "located at the cut");
    assert!(diagnostic.path.is_empty(), "the data set as a whole");
    assert_eq!(read.file.meta, original.meta);
    assert!(read.file.dataset.is_empty());
}

#[test]
fn a_bare_data_set_cut_short_reads_up_to_the_cut() {
    // Covers: REQ-PARSE-0012, REQ-PARSE-0007
    let raw = ReadOptions::new().with_allow_raw(true);
    for name in ["raw-implicit-le.dcm", "raw-meta-group.dcm"] {
        let bytes = seed(name);
        let original = read_file_with(&bytes, raw).expect("reads");
        // Inside Pixel Data, the last element: a cut among the first few elements would leave
        // too little to infer the encoding from.
        let pixel_data: Vec<u8> = (0..32).collect();
        let cut = find(&bytes, &pixel_data) + 5;
        let read = read_file_recovering(&bytes[..cut], raw).expect("recognizably DICOM");
        assert!(matches!(read.file.origin, Origin::Raw { .. }), "{name}");
        assert_eq!(read.file.meta, original.meta, "{name}");
        let [diagnostic] = &read.diagnostics[..] else {
            panic!("{name}: {:?}", read.diagnostics)
        };
        assert_eq!(diagnostic.code, ErrorCode::UnexpectedEof, "{name}");
        assert_eq!(diagnostic.offset, offset(cut), "{name}");
        assert_eq!(
            diagnostic.path,
            path(&[PathStep::Tag(tags::PIXEL_DATA)]),
            "{name}"
        );
        assert_eq!(
            read.file.dataset.len(),
            original.dataset.len() - 1,
            "{name}"
        );
        assert!(
            read.file.dataset.get(tags::PATIENT_NAME).is_some(),
            "{name}"
        );
        assert!(read.file.dataset.get(tags::PIXEL_DATA).is_none(), "{name}");
    }
}

#[test]
fn a_diagnostic_reads_as_code_path_and_message() {
    // Covers: REQ-PARSE-0012
    let file = &CONFORMANT[0];
    let cut = file.bytes.len() - 1;
    let read = recover(&file.bytes[..cut]);
    let start = file.extents.last().expect("elements").start;
    assert_eq!(
        read.diagnostics[0].to_string(),
        format!(
            "P0101 (7FE0,0010): the input ends at byte offset {cut}, inside data element \
             (7FE0,0010) at byte offset {start}"
        )
    );
    let owned: RecoveredFile<'static> = read.clone().into_owned();
    assert_eq!(owned, read);
}
