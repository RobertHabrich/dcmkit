//! Golden-file tests of the data-set listing (`dcmkit::object::listing`, as `dcmkit dump` prints
//! it) of files the reader read: one synthetic fixture per feature, written and read back, whose
//! listing must equal `golden/<name>.txt`.
//!
//! After an intended change of the listing, regenerate the files with
//! `LISTING_BLESS=1 cargo test -p dcmkit --test integration -- parser::listing`, and review the
//! diff.

use std::path::PathBuf;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{
    EncodeOptions, SequenceLength, TransferSyntax, swap_value_bytes, uses_long_length_form,
};
use dcmkit::object::listing::Listing;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, Value};
use dcmkit::parser::{
    Implementation, ReadOptions, WriteOptions, read_file, read_file_with, write_file,
};

/// The listing of `file`.
fn format_file(file: &DicomFile<'_>) -> String {
    Listing::file(file).to_string()
}

/// A fixed implementation identity, so that the listings do not change with the crate version.
fn write_options() -> WriteOptions {
    let identity = Implementation::new("1.2.3.4", "GOLDEN").expect("valid identity");
    WriteOptions::new().with_implementation(identity)
}

/// Compares `actual` with the golden file `name`, or rewrites it when `LISTING_BLESS` is set.
fn assert_golden(name: &str, actual: &str) {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests",
        "integration",
        "parser",
        "golden",
        &format!("{name}.txt"),
    ]
    .iter()
    .collect();
    if std::env::var_os("LISTING_BLESS").is_some() {
        std::fs::write(&path, actual).expect("writes the golden file");
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (LISTING_BLESS=1 creates it)", path.display()));
    assert!(
        expected == actual,
        "{name}: the listing differs from {}\n--- expected\n{expected}--- actual\n{actual}",
        path.display()
    );
}

fn text(tag: Tag, vr: Vr, value: &str) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.as_bytes().to_vec())
}

fn us(tag: Tag, value: u16) -> DataElement<'static> {
    DataElement::bytes(tag, Vr::Us, value.to_le_bytes().to_vec())
}

fn dataset(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    for element in elements {
        set.insert(element);
    }
    set
}

/// The SOP Common elements every fixture has, so that the file writer can name the instance.
fn sop_common() -> [DataElement<'static>; 2] {
    [
        text(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
        ),
        text(tags::SOP_INSTANCE_UID, Vr::Ui, "1.2.3.4.5.6"),
    ]
}

/// A data set of `elements` and the SOP Common elements.
fn with_sop_common(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    dataset(sop_common().into_iter().chain(elements))
}

/// The data-set part of a listing, after its File Meta Information.
fn data_set_part(listing: &str) -> &str {
    let at = listing.find("# Data Set\n").expect("has a data set");
    &listing[at..]
}

/// Writes `set` as a Part-10 file in `transfer_syntax`, reads it back, and lists it.
fn listing(
    set: Dataset<'static>,
    transfer_syntax: TransferSyntax,
    encoding: EncodeOptions,
) -> String {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
    let bytes = write_file(
        &file,
        transfer_syntax,
        write_options().with_encoding(encoding),
    )
    .expect("writes")
    .bytes;
    format_file(&read_file(&bytes).expect("reads back"))
}

#[test]
fn nested_sequences() {
    // Covers: REQ-OBJ-0012, REQ-TOOL-0002
    // Two levels of nesting, an empty item and an empty sequence, all of undefined length: the
    // listing is the same in either length form (PS3.5 §7.5).
    let image = dataset([
        text(
            tags::REFERENCED_SOP_CLASS_UID,
            Vr::Ui,
            uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
        ),
        text(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, "1.2.3.4.5.6.7"),
    ]);
    let series = dataset([
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![image]),
        text(tags::SERIES_INSTANCE_UID, Vr::Ui, "1.2.3.4.5"),
    ]);
    let mut set = dataset(sop_common());
    set.insert(DataElement::sequence(
        tags::REFERENCED_SERIES_SEQUENCE,
        vec![series, Dataset::new()],
    ));
    set.insert(DataElement::sequence(
        tags::REQUEST_ATTRIBUTES_SEQUENCE,
        Vec::new(),
    ));
    set.insert(text(tags::PATIENT_ID, Vr::Lo, "ID42"));

    let undefined = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
    let text = listing(
        set.clone(),
        TransferSyntax::ExplicitVrLittleEndian,
        undefined,
    );
    assert_golden("nested_sequences", &text);
    let defined = listing(
        set,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    assert_eq!(text, defined, "the length form is not listed");
}

#[test]
fn keywords_and_private_and_unknown_tags() {
    // Covers: REQ-OBJ-0012, REQ-TOOL-0002
    let set = with_sop_common([
        // A group length other than (0002,0000), retired (PS3.5 §7.2).
        DataElement::bytes(
            Tag::new(0x0008, 0x0000),
            Vr::Ul,
            0_u32.to_le_bytes().to_vec(),
        ),
        // A private block: its creator, and an element in it (PS3.5 §7.8.1).
        text(Tag::new(0x0009, 0x0010), Vr::Lo, "ACME 1.0"),
        text(Tag::new(0x0009, 0x1001), Vr::Sh, "SECRET"),
        text(tags::PATIENT_NAME, Vr::Pn, "DOE^JANE"),
        // A standard (even-group) tag the dictionary does not list.
        DataElement::bytes(Tag::new(0x0010, 0x0001), Vr::Un, vec![1, 2]),
        // A retired element the standard lists without a keyword.
        DataElement::bytes(Tag::new(0x0028, 0x0020), Vr::Un, vec![0; 4]),
        // A repeating group (PS3.5 §7.6): Overlay Rows of the second overlay.
        us(Tag::new(0x6002, 0x0010), 64),
    ]);
    let text = listing(
        set,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    assert_golden("keywords", &text);
}

#[test]
fn encapsulated_pixel_data_fragments() {
    // Covers: REQ-OBJ-0012, REQ-TOOL-0002
    // Two frames in three fragments (PS3.5 Annex A.4): the first frame spans two, so the second
    // starts after two items of 8 + 6 and 8 + 4 bytes.
    let pixels = EncapsulatedPixelData::new(
        vec![0, 26],
        vec![
            vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0],
            vec![0, 0, 0xFF, 0xD9],
            vec![0xFF, 0xD8, 0xFF, 0xD9],
        ],
    );
    let set = with_sop_common([
        us(tags::ROWS, 8),
        us(tags::COLUMNS, 8),
        text(tags::NUMBER_OF_FRAMES, Vr::Is, "2 "),
        DataElement::encapsulated_pixel_data(pixels),
    ]);
    let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("supported");
    let text = listing(set, jpeg, EncodeOptions::new());
    assert_golden("encapsulated_fragments", &text);
}

/// The data set listed in every transfer syntax: text and binary values, and a sequence.
fn transfer_syntax_fixture() -> Dataset<'static> {
    with_sop_common([
        text(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, "ISO_IR 100"),
        text(tags::PATIENT_NAME, Vr::Pn, "DOE^JOHN"),
        DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset([text(
                tags::REFERENCED_SOP_INSTANCE_UID,
                Vr::Ui,
                "1.2.3.4.5.6.7",
            )])],
        ),
        us(tags::ROWS, 512),
        us(tags::COLUMNS, 256),
        DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0x34, 0x12, 0xCD, 0xAB]),
    ])
}

#[test]
fn implicit_vr_little_endian() {
    // Covers: REQ-OBJ-0012, REQ-TOOL-0002
    // No VR is encoded (PS3.5 Annex A.1): the listing names the ones reading resolved, here the
    // same as the explicit encoding's.
    let text = listing(
        transfer_syntax_fixture(),
        TransferSyntax::ImplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    assert_golden("implicit_vr_little_endian", &text);
    let explicit = listing(
        transfer_syntax_fixture(),
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    assert_eq!(data_set_part(&text), data_set_part(&explicit));
}

#[test]
fn explicit_vr_little_endian() {
    // Covers: REQ-OBJ-0012, REQ-TOOL-0002
    let text = listing(
        transfer_syntax_fixture(),
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    assert_golden("explicit_vr_little_endian", &text);
}

#[test]
fn deflated_explicit_vr_little_endian() {
    // Covers: REQ-OBJ-0012, REQ-TOOL-0002
    let text = listing(
        transfer_syntax_fixture(),
        TransferSyntax::DeflatedExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    assert_golden("deflated_explicit_vr_little_endian", &text);
    let explicit = listing(
        transfer_syntax_fixture(),
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    assert_eq!(
        data_set_part(&text),
        data_set_part(&explicit),
        "the data set is listed as read, not as encoded"
    );
}

#[test]
fn explicit_vr_big_endian() {
    // Covers: REQ-OBJ-0012, REQ-TOOL-0002
    // The data set is encoded here, independently of the writer's big endian (PS3.5 Annex A.3),
    // so that this is a reader's test; the File Meta Information is always Explicit VR Little
    // Endian (PS3.10 §7.1), and is the writer's with its Transfer Syntax UID replaced by one of the
    // same length.
    let set = transfer_syntax_fixture();
    let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset(sop_common()));
    let mut bytes = write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        write_options(),
    )
    .expect("writes the File Meta Information")
    .bytes;
    let little = uids::EXPLICIT_VR_LITTLE_ENDIAN.as_bytes();
    let at = bytes
        .windows(little.len())
        .position(|window| window == little)
        .expect("names its transfer syntax");
    bytes[at..at + little.len()].copy_from_slice(uids::EXPLICIT_VR_BIG_ENDIAN.as_bytes());
    let meta_end = 132
        + 12
        + usize::try_from(u32::from_le_bytes(
            bytes[140..144].try_into().expect("4 bytes"),
        ))
        .expect("fits");
    bytes.truncate(meta_end);
    encode_big_endian(&set, &mut bytes);

    let text = format_file(&read_file(&bytes).expect("reads big endian"));
    assert_golden("explicit_vr_big_endian", &text);
    let explicit = listing(
        set,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
    );
    assert_eq!(
        data_set_part(&text),
        data_set_part(&explicit),
        "the data set is listed as read, not as encoded"
    );
}

/// Encodes `set` in Explicit VR Big Endian (PS3.5 Annex A.3), sequences and items with defined
/// lengths.
fn encode_big_endian(set: &Dataset<'_>, out: &mut Vec<u8>) {
    for element in set {
        out.extend_from_slice(&element.tag.group.to_be_bytes());
        out.extend_from_slice(&element.tag.element.to_be_bytes());
        out.extend_from_slice(element.vr.code().as_bytes());
        let value = match &element.value {
            Value::Bytes(bytes) => {
                let mut value = bytes.to_vec();
                if value.len() % 2 == 1 {
                    // Padded to even length per the VR (PS3.5 §6.2), as the writer does.
                    value.push(element.vr.padding().expect("a paddable VR"));
                }
                swap_value_bytes(element.vr, &mut value);
                value
            }
            Value::Sequence(items) => {
                let mut value = Vec::new();
                for item in items {
                    let mut content = Vec::new();
                    encode_big_endian(item, &mut content);
                    value.extend_from_slice(&tags::ITEM.group.to_be_bytes());
                    value.extend_from_slice(&tags::ITEM.element.to_be_bytes());
                    value.extend_from_slice(&be_u32(content.len()));
                    value.extend_from_slice(&content);
                }
                value
            }
            Value::Encapsulated(_) => unreachable!("the fixture has no encapsulated Pixel Data"),
            Value::Deferred(_) | Value::DeferredEncapsulated(_) => {
                unreachable!("the fixture is read eagerly")
            }
            other => unreachable!("{other:?}"),
        };
        if uses_long_length_form(element.vr) {
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(&be_u32(value.len()));
        } else {
            let length = u16::try_from(value.len()).expect("short value");
            out.extend_from_slice(&length.to_be_bytes());
        }
        out.extend_from_slice(&value);
    }
}

fn be_u32(length: usize) -> [u8; 4] {
    u32::try_from(length).expect("fits").to_be_bytes()
}

#[test]
fn a_bare_data_set_lists_only_what_the_input_holds() {
    // Covers: REQ-OBJ-0012, REQ-TOOL-0001, REQ-PARSE-0007
    let raw = ReadOptions::new().with_allow_raw(true);
    let patient_name = [&[0x10, 0x00, 0x10, 0x00, 8, 0, 0, 0][..], b"DOE^JOHN"].concat();

    // Implicit VR LE, no File Meta group: the Transfer Syntax UID the reader adds is not listed.
    let file = read_file_with(&patient_name, raw).expect("reads raw");
    let text = format_file(&file);
    assert!(
        text.contains(&format!(
            "# No Part-10 header; encoding inferred: {}",
            uids::IMPLICIT_VR_LITTLE_ENDIAN
        )),
        "{text}"
    );
    assert!(!text.contains("(0002,0010)"), "{text}");
    assert!(text.contains("(0010,0010) PN"), "{text}");

    // A File Meta group declaring it, in Explicit VR LE: listed as read.
    let mut declared = vec![0x02, 0x00, 0x10, 0x00, b'U', b'I', 18, 0];
    declared.extend_from_slice(uids::IMPLICIT_VR_LITTLE_ENDIAN.as_bytes());
    declared.push(0);
    declared.extend_from_slice(&patient_name);
    let text = format_file(&read_file_with(&declared, raw).expect("reads raw"));
    assert!(text.contains("(0002,0010) UI"), "{text}");
    assert!(text.contains("(0010,0010) PN"), "{text}");
}
