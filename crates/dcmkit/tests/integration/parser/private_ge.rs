//! GE's private transfer syntax 1.2.840.113619.5.2 (REQ-ENC-0017, REQ-PARSE-0004): a data set in
//! Implicit VR Little Endian whose Pixel Data (7FE0,0010) values, at any depth, are big-endian
//! 16-bit words. Read, written, transcoded and edited, the values are held little endian, as
//! those of Explicit VR Big Endian are.

use std::io::Cursor;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{
    ByteOrder, PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA, RawElement,
    TransferSyntax, encode_element,
};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, Value};
use dcmkit::parser::{
    Edit, PathStep, ReadOptions, TagPath, WriteOptions, edit_file, read_file, read_file_with,
    transcode, write_file,
};
use proptest::prelude::*;

const GE: TransferSyntax = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;
const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

/// `text` as a UI value, NUL-padded to even length (PS3.5 §6.2).
fn ui(text: &str) -> Vec<u8> {
    let mut value = text.as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    value
}

fn us(value: u16) -> Vec<u8> {
    value.to_le_bytes().to_vec()
}

/// A data set with `pixels`, words held little endian, as its Pixel Data, and `icon` as the Pixel
/// Data of an Icon Image Sequence item, in the VRs Implicit VR gives them (PS3.5 Annex A.1).
fn dataset(pixels: &[u8], icon: &[u8]) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(tags::ROWS, Vr::Us, us(1)));
    item.insert(DataElement::bytes(tags::BITS_ALLOCATED, Vr::Us, us(8)));
    item.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, icon.to_vec()));
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::SOP_CLASS_UID,
        Vr::Ui,
        ui(uids::CT_IMAGE_STORAGE),
    ));
    set.insert(DataElement::bytes(
        tags::SOP_INSTANCE_UID,
        Vr::Ui,
        ui("1.2.3.4"),
    ));
    set.insert(DataElement::bytes(tags::ROWS, Vr::Us, us(1)));
    set.insert(DataElement::bytes(tags::BITS_ALLOCATED, Vr::Us, us(16)));
    set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![item]));
    set.insert(DataElement::bytes(
        tags::PIXEL_DATA,
        Vr::Ow,
        pixels.to_vec(),
    ));
    set
}

/// `dataset(pixels, icon)` with its Pixel Data held as `vr`, as Explicit VR or an application may
/// give it.
fn dataset_as(vr: Vr, pixels: &[u8], icon: &[u8]) -> Dataset<'static> {
    let mut set = dataset(pixels, icon);
    set.insert(DataElement::bytes(tags::PIXEL_DATA, vr, pixels.to_vec()));
    set
}

/// `value` with each 16-bit word's bytes swapped.
fn swapped(value: &[u8]) -> Vec<u8> {
    value
        .chunks(2)
        .flat_map(|pair| pair.iter().rev().copied())
        .collect()
}

/// The bytes `dataset(pixels, icon)` encodes to in the private syntax, by hand: Implicit VR
/// Little Endian, the Pixel Data values swapped, the sequence and its item of defined length.
fn by_hand(pixels: &[u8], icon: &[u8]) -> Vec<u8> {
    let element = |tag: Tag, vr: Vr, value: &[u8], out: &mut Vec<u8>| {
        encode_element(&RawElement::new(tag, vr, value), IMPLICIT, out).expect("encodes");
    };
    let mut item = Vec::new();
    element(tags::ROWS, Vr::Us, &us(1), &mut item);
    element(tags::BITS_ALLOCATED, Vr::Us, &us(8), &mut item);
    element(tags::PIXEL_DATA, Vr::Ow, &swapped(icon), &mut item);
    let mut sequence = Vec::new();
    element(tags::ITEM, Vr::Un, &item, &mut sequence);

    let mut out = Vec::new();
    element(
        tags::SOP_CLASS_UID,
        Vr::Ui,
        &ui(uids::CT_IMAGE_STORAGE),
        &mut out,
    );
    element(tags::SOP_INSTANCE_UID, Vr::Ui, &ui("1.2.3.4"), &mut out);
    element(tags::ROWS, Vr::Us, &us(1), &mut out);
    element(tags::BITS_ALLOCATED, Vr::Us, &us(16), &mut out);
    element(tags::ICON_IMAGE_SEQUENCE, Vr::Sq, &sequence, &mut out);
    element(tags::PIXEL_DATA, Vr::Ow, &swapped(pixels), &mut out);
    out
}

const PIXELS: [u8; 8] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
const ICON: [u8; 4] = [0x10, 0x20, 0x30, 0x40];

/// A Part-10 file of `dataset(PIXELS, ICON)` in the private syntax.
fn ge_file() -> Vec<u8> {
    let file = DicomFile::new(FileMeta::default(), dataset(&PIXELS, &ICON));
    write_file(&file, GE, WriteOptions::new())
        .expect("writes")
        .bytes
}

#[test]
fn a_file_in_the_private_ge_syntax_is_written_with_big_endian_pixel_data() {
    // Covers: REQ-ENC-0017, REQ-PARSE-0008
    let bytes = ge_file();
    assert!(
        bytes.ends_with(&by_hand(&PIXELS, &ICON)),
        "the data set as encoded by hand"
    );
    let file = read_file(&bytes).expect("reads");
    assert_eq!(file.meta.transfer_syntax(), Some(GE));
    assert_eq!(
        file.meta.transfer_syntax_uid(),
        Some(PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA)
    );
}

#[test]
fn a_file_in_the_private_ge_syntax_reads_its_pixel_data_little_endian_at_any_depth() {
    // Covers: REQ-ENC-0017, REQ-PARSE-0004
    let bytes = ge_file();
    let file = read_file(&bytes).expect("reads");
    assert_eq!(file.dataset, dataset(&PIXELS, &ICON));
    assert!(file.warnings.is_empty());
    let pixels = file.dataset.get(tags::PIXEL_DATA).expect("there");
    assert_eq!(pixels.vr, Vr::Ow, "the VR Implicit VR gives it");
    assert_eq!(
        pixels.as_u16s().expect("words").as_ref(),
        &[0x0201, 0x0403, 0x0605, 0x0807]
    );
    assert!(read_file_with(&bytes, ReadOptions::new().with_strict(true)).is_ok());
}

#[test]
fn ob_and_un_pixel_data_is_written_as_big_endian_words_in_the_private_ge_syntax() {
    // Covers: REQ-ENC-0017, REQ-PARSE-0008
    for vr in [Vr::Ob, Vr::Un] {
        let file = DicomFile::new(FileMeta::default(), dataset_as(vr, &PIXELS, &ICON));
        let bytes = write_file(&file, GE, WriteOptions::new())
            .expect("writes")
            .bytes;
        assert!(bytes.ends_with(&by_hand(&PIXELS, &ICON)), "{vr:?}");
        let read = read_file(&bytes).expect("reads");
        assert_eq!(
            read.dataset,
            dataset(&PIXELS, &ICON),
            "{vr:?}: read back as OW"
        );
    }
}

#[test]
fn ob_pixel_data_of_explicit_vr_transcodes_to_the_private_ge_syntax_and_back() {
    // Covers: REQ-ENC-0017, REQ-PARSE-0010
    let file = DicomFile::new(FileMeta::default(), dataset_as(Vr::Ob, &PIXELS, &ICON));
    let explicit = write_file(&file, EXPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    let read = read_file(&explicit).expect("reads");
    assert_eq!(
        read.dataset.get(tags::PIXEL_DATA).map(|e| e.vr),
        Some(Vr::Ob)
    );
    let options = WriteOptions::pass_through();
    let ge = transcode(&read, GE, options).expect("transcodes").bytes;
    assert_eq!(ge, ge_file(), "as if it were OW");
    let back = read_file(&ge).expect("reads");
    assert_eq!(back.dataset, dataset(&PIXELS, &ICON));
}

#[test]
fn deferred_pixel_data_in_the_private_ge_syntax_loads_little_endian() {
    // Covers: REQ-ENC-0017, REQ-PARSE-0013
    let bytes = ge_file();
    let options = ReadOptions::new().with_defer_values_above(4);
    let file = read_file_with(&bytes, options).expect("reads");
    let Some(Value::Deferred(deferred)) = file.dataset.get(tags::PIXEL_DATA).map(|e| &e.value)
    else {
        panic!("Pixel Data deferred");
    };
    assert_eq!(deferred.byte_order, ByteOrder::BigEndian);
    let loaded = file
        .dataset
        .load_deferred(&mut Cursor::new(&bytes))
        .expect("loads");
    assert_eq!(loaded, dataset(&PIXELS, &ICON));
}

#[test]
fn the_private_ge_syntax_transcodes_to_and_from_the_standard_ones() {
    // Covers: REQ-ENC-0017, REQ-PARSE-0010
    let bytes = ge_file();
    let file = read_file(&bytes).expect("reads");
    let options = WriteOptions::pass_through();
    for to in [
        IMPLICIT,
        EXPLICIT,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ] {
        let converted = transcode(&file, to, options).expect("transcodes").bytes;
        let read = read_file(&converted).expect("reads");
        assert_eq!(read.meta.transfer_syntax(), Some(to), "{to:?}");
        assert_eq!(read.dataset, file.dataset, "{to:?}: the same values");
        assert_eq!(
            transcode(&read, GE, options).map(|written| written.bytes),
            Ok(bytes.clone()),
            "{to:?}"
        );
    }
    // To Implicit VR Little Endian, only the Pixel Data values change: swapped to little endian.
    let implicit = transcode(&file, IMPLICIT, options)
        .expect("transcodes")
        .bytes;
    let mut expected = by_hand(&PIXELS, &ICON);
    let at = expected.len() - PIXELS.len();
    expected[at..].copy_from_slice(&PIXELS);
    let icon_at = expected
        .windows(ICON.len())
        .position(|window| window == swapped(&ICON))
        .expect("the icon");
    expected[icon_at..icon_at + ICON.len()].copy_from_slice(&ICON);
    assert!(implicit.ends_with(&expected));
}

#[test]
fn an_edit_of_pixel_data_in_the_private_ge_syntax_writes_big_endian_words() {
    // Covers: REQ-ENC-0017, REQ-PARSE-0014
    let bytes = ge_file();
    let path = TagPath::new(vec![PathStep::element(tags::PIXEL_DATA)]);
    let new = [0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8];
    let edit = Edit::replace(
        path,
        DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, new.to_vec()),
    );
    let edited = edit_file(&bytes, &[edit], &ReadOptions::new())
        .expect("edits")
        .bytes;
    let at = bytes.len() - PIXELS.len();
    assert_eq!(&edited[..at], &bytes[..at], "only the value changed");
    assert_eq!(&edited[at..], &swapped(&new)[..]);
    let read = read_file(&edited).expect("reads");
    assert_eq!(read.dataset, dataset(&new, &ICON));

    // The value it has, given again, changes nothing.
    let icon = TagPath::new(vec![
        PathStep::item(tags::ICON_IMAGE_SEQUENCE, 0),
        PathStep::element(tags::PIXEL_DATA),
    ]);
    let same = Edit::replace(
        icon,
        DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, ICON.to_vec()),
    );
    assert_eq!(
        edit_file(&bytes, &[same], &ReadOptions::new()).map(|written| written.bytes),
        Ok(bytes.clone())
    );

    // An OB Pixel Data inserted where there was none is written as the same words. (A
    // replacement must keep the OW it was read as.)
    let file = read_file(&bytes).expect("reads");
    let mut without = file.dataset.clone();
    without.remove(tags::PIXEL_DATA);
    let bare = write_file(
        &DicomFile::new(file.meta.clone(), without),
        GE,
        WriteOptions::pass_through(),
    )
    .expect("writes")
    .bytes;
    let insert = Edit::insert(
        TagPath::default(),
        DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, PIXELS.to_vec()),
    );
    assert_eq!(
        edit_file(&bare, &[insert], &ReadOptions::new()).map(|written| written.bytes),
        Ok(bytes)
    );
}

proptest! {
    #[test]
    fn any_pixel_data_round_trips_through_the_private_ge_syntax(
        // Covers: REQ-ENC-0017
        words in prop::collection::vec(any::<u16>(), 0..64),
        icon in prop::collection::vec(any::<u16>(), 0..16),
        vr in prop::sample::select(vec![Vr::Ow, Vr::Ob, Vr::Un]),
    ) {
        let pixels: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let icon: Vec<u8> = icon.iter().flat_map(|word| word.to_le_bytes()).collect();
        let file = DicomFile::new(FileMeta::default(), dataset_as(vr, &pixels, &icon));
        let bytes = write_file(&file, GE, WriteOptions::new()).expect("writes").bytes;
        prop_assert!(bytes.ends_with(&by_hand(&pixels, &icon)));
        let read = read_file(&bytes).expect("reads");
        prop_assert_eq!(&read.dataset, &dataset(&pixels, &icon));
        let options = WriteOptions::pass_through();
        let explicit = transcode(&read, EXPLICIT, options).expect("transcodes").bytes;
        let back = read_file(&explicit).expect("reads");
        prop_assert_eq!(transcode(&back, GE, options).map(|written| written.bytes), Ok(bytes));
    }
}
