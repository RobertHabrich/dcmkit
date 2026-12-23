//! Writes the fuzzers' seed inputs into a directory (`fuzz/seeds/` by convention, via
//! `cargo xtask fuzz-seeds`): small synthetic files, made with this library, one for each
//! structure the reader handles. They are the library's own output, so committing them vendors
//! nothing (docs/decisions/0001-conformance-corpus.md).
//!
//! Usage: `cargo run -p dcmkit-parser --example fuzz_seeds -- <dir>`.

use std::path::PathBuf;
use std::process::ExitCode;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeOptions, SequenceLength, TransferSyntax, uses_long_length_form};
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, Value};
use dcmkit::parser::{WriteOptions, encode_dataset, write_file};

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: fuzz_seeds <dir>");
        return ExitCode::from(2);
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("fuzz_seeds: cannot create {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    for (name, bytes) in seeds() {
        let path = dir.join(name);
        if let Err(e) = std::fs::write(&path, bytes) {
            eprintln!("fuzz_seeds: cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

const EXPLICIT_LE: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const IMPLICIT_LE: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;

/// Every seed, by file name.
fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let undefined = WriteOptions::new()
        .with_encoding(EncodeOptions::new().with_sequence_length(SequenceLength::Undefined));
    let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("registered");
    vec![
        (
            "explicit-le.dcm",
            part10(&sample(), EXPLICIT_LE, WriteOptions::new()),
        ),
        (
            "explicit-le-undefined-lengths.dcm",
            part10(&sample(), EXPLICIT_LE, undefined),
        ),
        (
            "implicit-le.dcm",
            part10(&sample(), IMPLICIT_LE, WriteOptions::new()),
        ),
        (
            "deflated.dcm",
            part10(
                &sample(),
                TransferSyntax::DeflatedExplicitVrLittleEndian,
                WriteOptions::new(),
            ),
        ),
        (
            "encapsulated-jpeg.dcm",
            part10(&encapsulated(), jpeg, WriteOptions::new()),
        ),
        ("explicit-be.dcm", explicit_big_endian()),
        ("raw-implicit-le.dcm", raw(&sample(), IMPLICIT_LE)),
        ("raw-explicit-le.dcm", raw(&sample(), EXPLICIT_LE)),
        ("raw-meta-group.dcm", raw_with_meta_group()),
        ("odd-lengths.dcm", odd_lengths()),
    ]
}

fn text(tag: Tag, vr: Vr, value: &str) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.as_bytes().to_vec())
}

/// A small image data set: identifying UIDs, text and binary values, a private block, and a
/// sequence of two items, the first nesting another sequence.
fn sample() -> Dataset<'static> {
    let mut nested = Dataset::new();
    nested.insert(text(
        tags::REFERENCED_SOP_INSTANCE_UID,
        Vr::Ui,
        "1.2.3.4.5.6\0",
    ));
    let mut first = Dataset::new();
    first.insert(text(
        tags::REFERENCED_SOP_CLASS_UID,
        Vr::Ui,
        uids::CT_IMAGE_STORAGE,
    ));
    first.insert(DataElement::sequence(
        tags::SOURCE_IMAGE_SEQUENCE,
        vec![nested],
    ));
    let mut second = Dataset::new();
    second.insert(text(
        tags::REFERENCED_SOP_INSTANCE_UID,
        Vr::Ui,
        "1.2.3.4.5.7\0",
    ));

    let mut set = Dataset::new();
    set.insert(text(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, "ISO_IR 100"));
    set.insert(text(tags::SOP_CLASS_UID, Vr::Ui, uids::CT_IMAGE_STORAGE));
    set.insert(text(tags::SOP_INSTANCE_UID, Vr::Ui, "1.2.3.4.5.8\0"));
    set.insert(text(tags::STUDY_DATE, Vr::Da, "20261005"));
    set.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![first, second],
    ));
    set.insert(text(Tag::new(0x0009, 0x0010), Vr::Lo, "SEED CREATOR"));
    set.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1001),
        Vr::Un,
        vec![1, 2, 3, 4],
    ));
    set.insert(text(tags::PATIENT_NAME, Vr::Pn, "DOE^JOHN"));
    set.insert(text(tags::SLICE_THICKNESS, Vr::Ds, "1.25"));
    set.insert(DataElement::bytes(
        tags::ROWS,
        Vr::Us,
        4_u16.to_le_bytes().to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::COLUMNS,
        Vr::Us,
        4_u16.to_le_bytes().to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::REAL_WORLD_VALUE_SLOPE,
        Vr::Fd,
        1.5_f64.to_le_bytes().to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::PIXEL_DATA,
        Vr::Ow,
        (0..32).collect::<Vec<u8>>(),
    ));
    set
}

/// The sample with its Pixel Data encapsulated: an offset table and two fragments.
fn encapsulated() -> Dataset<'static> {
    let mut set = sample();
    set.insert(DataElement::new(
        tags::PIXEL_DATA,
        Vr::Ob,
        Value::Encapsulated(EncapsulatedPixelData::new(
            vec![0],
            [vec![0xFF, 0xD8, 0xFF, 0xE0], vec![0x00, 0x10, 0xFF, 0xD9]],
        )),
    ));
    set
}

fn part10(dataset: &Dataset<'_>, ts: TransferSyntax, options: WriteOptions) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset.clone());
    write_file(&file, ts, options)
        .expect("the seed data set writes")
        .bytes
}

/// A bare data set: no preamble, magic or File Meta Information.
fn raw(dataset: &Dataset<'_>, ts: TransferSyntax) -> Vec<u8> {
    let mut out = Vec::new();
    encode_dataset(dataset, ts, EncodeOptions::new(), &mut out).expect("the seed data set encodes");
    out
}

/// A File Meta group without preamble or magic, as some legacy writers produced, declaring
/// Implicit VR Little Endian for the data set after it.
fn raw_with_meta_group() -> Vec<u8> {
    let mut meta = Dataset::new();
    meta.insert(text(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        Vr::Ui,
        uids::CT_IMAGE_STORAGE,
    ));
    meta.insert(text(
        tags::TRANSFER_SYNTAX_UID,
        Vr::Ui,
        &format!("{}\0", uids::IMPLICIT_VR_LITTLE_ENDIAN),
    ));
    let mut out = raw(&meta, EXPLICIT_LE);
    out.extend_from_slice(&raw(&sample(), IMPLICIT_LE));
    out
}

/// An Explicit VR Big Endian file, written by hand so that the seed does not follow the writer: the
/// File Meta Information as always in Explicit VR Little Endian, then a few elements big endian.
fn explicit_big_endian() -> Vec<u8> {
    let mut meta = Dataset::new();
    meta.insert(text(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        Vr::Ui,
        uids::CT_IMAGE_STORAGE,
    ));
    meta.insert(text(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        Vr::Ui,
        "1.2.3.4.5.8\0",
    ));
    meta.insert(text(
        tags::TRANSFER_SYNTAX_UID,
        Vr::Ui,
        uids::EXPLICIT_VR_BIG_ENDIAN,
    ));
    let meta = raw(&meta, EXPLICIT_LE);

    let mut out = vec![0; DicomFile::PREAMBLE_LEN];
    out.extend_from_slice(b"DICM");
    big_endian_element(
        &mut out,
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        &u32::try_from(meta.len()).expect("small").to_le_bytes(),
        false,
    );
    out.extend_from_slice(&meta);
    for (tag, vr, value) in [
        (
            tags::SOP_CLASS_UID,
            Vr::Ui,
            uids::CT_IMAGE_STORAGE.as_bytes(),
        ),
        (tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".as_slice()),
        (tags::ROWS, Vr::Us, 4_u16.to_be_bytes().as_slice()),
        (
            tags::PIXEL_DATA,
            Vr::Ow,
            [0x01, 0x02, 0x03, 0x04].as_slice(),
        ),
    ] {
        big_endian_element(&mut out, tag, vr, value, true);
    }
    out
}

/// One Explicit VR element with `value` as given, padded to even length; tag and length big
/// endian when `big`, else little endian (for the File Meta group length).
fn big_endian_element(out: &mut Vec<u8>, tag: Tag, vr: Vr, value: &[u8], big: bool) {
    let mut value = value.to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    let u16_bytes = |v: u16| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let len = u32::try_from(value.len()).expect("small");
    out.extend_from_slice(&u16_bytes(tag.group));
    out.extend_from_slice(&u16_bytes(tag.element));
    out.extend_from_slice(vr.code().as_bytes());
    if uses_long_length_form(vr) {
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&if big {
            len.to_be_bytes()
        } else {
            len.to_le_bytes()
        });
    } else {
        out.extend_from_slice(&u16_bytes(u16::try_from(len).expect("small")));
    }
    out.extend_from_slice(&value);
}

/// A Part-10 file whose data set ends in odd-length values, as non-conformant producers write
/// them (PS3.5 §7.1.1): Patient ID "123", then Pixel Data of 3 bytes.
fn odd_lengths() -> Vec<u8> {
    let mut set = Dataset::new();
    set.insert(text(tags::SOP_CLASS_UID, Vr::Ui, uids::CT_IMAGE_STORAGE));
    set.insert(text(tags::SOP_INSTANCE_UID, Vr::Ui, "1.2.3.4.5.9\0"));
    let mut out = part10(&set, EXPLICIT_LE, WriteOptions::new());
    out.extend_from_slice(&[0x10, 0x00, 0x20, 0x00, b'L', b'O', 3, 0]);
    out.extend_from_slice(b"123");
    out.extend_from_slice(&[0xE0, 0x7F, 0x10, 0x00, b'O', b'B', 0, 0, 3, 0, 0, 0]);
    out.extend_from_slice(&[7, 8, 9]);
    out
}
