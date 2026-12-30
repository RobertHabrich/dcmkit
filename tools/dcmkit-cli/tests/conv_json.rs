//! `dcmkit conv --from json`: the round trip from `dcmkit dump --format json`, the File Meta
//! Information built from group 0002, `BulkDataURI` resolution and where it may reach,
//! encapsulated Pixel Data, and the errors.
//!
//! The data sets are built with the library and written by `dcmkit::parser::write_file`; the
//! tool's output is compared with what `dcmkit::parser::transcode` makes of those files, the
//! conversion the tool promises, and with their JSON.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{
    EncodeOptions, PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA, SequenceLength,
    TransferSyntax,
};
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, Value};
use dcmkit::parser::{Implementation, WriteOptions, read_file, transcode, write_file};
use serde_json::{Map, Value as Json};

/// Runs the built `dcmkit` with `args`.
fn dcmkit(args: &[&OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(args)
        .output()
        .expect("runs dcmkit")
}

/// Runs `dcmkit conv --from json` with `args` before the two paths.
fn conv_json(args: &[&str], input: &Path, output: &Path) -> Output {
    let mut all: Vec<&OsStr> = vec!["conv".as_ref(), "--from".as_ref(), "json".as_ref()];
    all.extend(args.iter().map(OsStr::new));
    all.extend([input.as_os_str(), output.as_os_str()]);
    dcmkit(&all)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A fresh directory `name` in the tests' scratch directory.
fn scratch_dir(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    if path.exists() {
        std::fs::remove_dir_all(&path).expect("clears the scratch directory");
    }
    std::fs::create_dir_all(&path).expect("creates the scratch directory");
    path
}

/// `dcmkit dump --format json` of the file at `path`.
fn dump_json(path: &Path) -> String {
    let output = dcmkit(&[
        "dump".as_ref(),
        "--format".as_ref(),
        "json".as_ref(),
        path.as_os_str(),
    ]);
    assert!(output.status.success(), "{output:?}");
    text(&output.stdout)
}

/// A data set with the SOP Class and Instance UIDs and more: text, numbers, a sequence, and
/// `pixel_data`.
fn dataset(pixel_data: DataElement<'static>) -> Dataset<'static> {
    let mut set = Dataset::new();
    let mut put = |tag, vr, value: &[u8]| set.insert(DataElement::bytes(tag, vr, value.to_vec()));
    put(
        tags::SOP_CLASS_UID,
        Vr::Ui,
        uids::CT_IMAGE_STORAGE.as_bytes(),
    );
    put(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0");
    put(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
    put(tags::SLICE_THICKNESS, Vr::Ds, b"2.50");
    put(tags::ROWS, Vr::Us, &2_u16.to_le_bytes());
    put(tags::COLUMNS, Vr::Us, &1_u16.to_le_bytes());
    put(tags::BITS_ALLOCATED, Vr::Us, &16_u16.to_le_bytes());
    put(tags::PIXEL_REPRESENTATION, Vr::Us, &1_u16.to_le_bytes());
    put(tags::RESCALE_SLOPE, Vr::Ds, b"1 ");
    put(tags::SPACING_BETWEEN_SLICES, Vr::Ds, b"-1.5");
    put(tags::FRAME_TIME, Vr::Ds, b"33.3");
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        tags::REFERENCED_SOP_INSTANCE_UID,
        Vr::Ui,
        &b"1.2.3.4.5\0"[..],
    ));
    set.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    set.insert(DataElement::bytes(
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
        // As Pixel Representation selects, so that Implicit VR gives it back.
        Vr::Ss,
        [4_u16, 0, 16].map(u16::to_le_bytes).concat(),
    ));
    set.insert(pixel_data);
    set
}

/// Native Pixel Data: two 16-bit words, which big endian swaps.
fn native_pixels() -> DataElement<'static> {
    DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0x01, 0x02, 0x03, 0x04])
}

/// Encapsulated Pixel Data: an empty Basic Offset Table and one fragment (PS3.5 Annex A.4).
fn encapsulated_pixels() -> DataElement<'static> {
    DataElement::encapsulated_pixel_data(EncapsulatedPixelData::new(
        Vec::new(),
        [vec![0xFF, 0xD8, 0xFF, 0xD9]],
    ))
}

/// Writes `set` as a Part-10 file in `syntax` at `path`.
fn write(set: Dataset<'static>, syntax: TransferSyntax, path: &Path) {
    let bytes = write_file(
        &DicomFile::new(FileMeta::default(), set),
        syntax,
        WriteOptions::new(),
    )
    .expect("writes the fixture")
    .bytes;
    std::fs::write(path, bytes).expect("writes the fixture");
}

/// The JSON object `text` as a map, to edit.
fn object(text: &str) -> Map<String, Json> {
    match serde_json::from_str(text).expect("JSON") {
        Json::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// The JSON object `text` with a Transfer Syntax UID (0002,0010) of `uid` as its first member,
/// spliced into the text, so that the numbers stay as written: a DS of `2.50` too.
fn with_transfer_syntax(text: &str, uid: &str) -> String {
    let rest = text.strip_prefix('{').expect("an object");
    format!(r#"{{"00020010":{{"vr":"UI","Value":["{uid}"]}},{rest}"#)
}

/// A DICOM JSON attribute of `vr` with the one string value `value`.
fn attribute(vr: &str, value: &str) -> Json {
    serde_json::json!({ "vr": vr, "Value": [value] })
}

/// A JSON document with group 0002 attributes: Implicit VR Little Endian as its transfer
/// syntax, an implementation identity, and a Source Application Entity Title.
fn json_with_meta() -> Map<String, Json> {
    let mut json = Map::new();
    for (key, vr, value) in [
        ("00020010", "UI", uids::IMPLICIT_VR_LITTLE_ENDIAN),
        ("00020012", "UI", "1.2.3.999"),
        ("00020013", "SH", "OTHER_1"),
        ("00020016", "AE", "ACME_AE"),
        ("00080016", "UI", uids::CT_IMAGE_STORAGE),
        ("00080018", "UI", "1.2.3.4"),
    ] {
        json.insert(key.into(), attribute(vr, value));
    }
    json.insert(
        "00100010".into(),
        serde_json::json!({ "vr": "PN", "Value": [{ "Alphabetic": "DOE^JOHN" }] }),
    );
    json
}

/// The element `tag` of the File Meta Information of `file`, its value bytes.
fn meta<'f>(file: &'f DicomFile<'_>, tag: Tag) -> Option<&'f [u8]> {
    file.meta
        .elements()
        .get(tag)
        .and_then(DataElement::value_bytes)
}

/// The targets of the round trip: each uncompressed transfer syntax and GE's private one.
const TARGETS: [&str; 5] = [
    "ImplicitVRLittleEndian",
    "ExplicitVRLittleEndian",
    "ExplicitVRBigEndian",
    "DeflatedExplicitVRLittleEndian",
    PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA,
];

#[test]
fn the_json_of_a_file_writes_back_the_same_dataset() {
    // Covers: REQ-TOOL-0008
    let dir = scratch_dir("dcmkit-conv-json-round-trip");
    let source = dir.join("source.dcm");
    write(
        dataset(native_pixels()),
        TransferSyntax::ExplicitVrLittleEndian,
        &source,
    );
    let json = dump_json(&source);
    let input = dir.join("source.json");
    std::fs::write(&input, &json).expect("writes the JSON");
    let source_file = std::fs::read(&source).expect("reads the source");
    let source_file = read_file(&source_file).expect("reads the source");

    for target in TARGETS {
        let syntax = TransferSyntax::from_uid(target).unwrap_or_else(|| {
            let entry = dcmkit::dictionary::transfer_syntaxes()
                .find(|entry| entry.keyword == target)
                .expect("a keyword");
            TransferSyntax::from_uid(entry.value).expect("supported")
        });
        for (form, encoding) in [
            (None, EncodeOptions::new()),
            (
                Some("--sequence-length=undefined"),
                EncodeOptions::new().with_sequence_length(SequenceLength::Undefined),
            ),
        ] {
            let out = dir.join(format!("{target}-{}.dcm", form.is_some()));
            let mut args = vec!["--ts", target];
            args.extend(form);
            let output = conv_json(&args, &input, &out);
            assert!(output.status.success(), "{target}: {output:?}");
            assert!(
                output.stdout.is_empty() && output.stderr.is_empty(),
                "{output:?}"
            );
            let written = std::fs::read(&out).expect("written");
            let file = read_file(&written).expect("reads back");
            assert_eq!(file.meta.transfer_syntax(), Some(syntax), "{target}");
            assert_eq!(dump_json(&out), json, "{target}");
            // What converting the source file itself writes, byte for byte.
            let expected = transcode(
                &source_file,
                syntax,
                WriteOptions::new().with_encoding(encoding),
            )
            .expect("transcodes")
            .bytes;
            assert_eq!(written, expected, "{target}");
        }
    }

    // Without --ts, and with no Transfer Syntax UID in the JSON: Explicit VR Little Endian.
    let out = dir.join("default.dcm");
    let output = conv_json(&[], &input, &out);
    assert!(output.status.success(), "{output:?}");
    let written = std::fs::read(&out).expect("written");
    assert_eq!(
        read_file(&written)
            .expect("reads back")
            .meta
            .transfer_syntax(),
        Some(TransferSyntax::ExplicitVrLittleEndian)
    );

    // An array of that one data set writes the same file.
    let array = dir.join("array.json");
    std::fs::write(&array, format!(" \n[{json}]")).expect("writes the JSON");
    let from_array = dir.join("array.dcm");
    let output = conv_json(&[], &array, &from_array);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(std::fs::read(&from_array).expect("written"), written);
}

#[test]
fn a_private_sequence_reads_back_from_implicit_vr() {
    // Covers: REQ-TOOL-0008
    // A private sequence, which Implicit VR cannot type as SQ, is written with an undefined
    // length so that it reads back as items (PS3.5 §6.2.2, §7.5), as a transcode writes it.
    let dir = scratch_dir("dcmkit-conv-json-private-sequence");
    let mut set = dataset(native_pixels());
    set.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        &b"ACME"[..],
    ));
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, &b"ID42"[..]));
    set.insert(DataElement::new(
        Tag::new(0x0009, 0x1001),
        Vr::Sq,
        Value::Sequence(vec![item]),
    ));
    let source = dir.join("source.dcm");
    write(set, TransferSyntax::ExplicitVrLittleEndian, &source);
    let input = dir.join("source.json");
    std::fs::write(&input, dump_json(&source)).expect("writes the JSON");
    let out = dir.join("implicit.dcm");
    let output = conv_json(&["--ts", "ImplicitVRLittleEndian"], &input, &out);
    assert!(output.status.success(), "{output:?}");
    let written = std::fs::read(&out).expect("written");
    let file = read_file(&written).expect("reads back");
    let items = file
        .dataset
        .get(Tag::new(0x0009, 0x1001))
        .and_then(DataElement::items)
        .expect("items");
    assert_eq!(
        items[0]
            .get(tags::PATIENT_ID)
            .and_then(DataElement::value_bytes),
        Some(&b"ID42"[..])
    );
}

#[test]
fn group_0002_goes_into_the_file_meta_information() {
    // Covers: REQ-TOOL-0008
    let dir = scratch_dir("dcmkit-conv-json-meta");
    let input = dir.join("meta.json");
    std::fs::write(&input, Json::Object(json_with_meta()).to_string()).expect("writes the JSON");

    // The JSON's transfer syntax without --ts; the source AE title carried over; the
    // implementation identity, the SOP UIDs and the version the writer's (PS3.10 §7.1).
    let out = dir.join("meta.dcm");
    let output = conv_json(&[], &input, &out);
    assert!(output.status.success(), "{output:?}");
    let written = std::fs::read(&out).expect("written");
    let file = read_file(&written).expect("reads back");
    assert_eq!(
        file.meta.transfer_syntax(),
        Some(TransferSyntax::ImplicitVrLittleEndian)
    );
    assert_eq!(
        meta(&file, tags::SOURCE_APPLICATION_ENTITY_TITLE),
        Some(&b"ACME_AE "[..])
    );
    let library = Implementation::LIBRARY;
    let class_uid = meta(&file, tags::IMPLEMENTATION_CLASS_UID).expect("a class UID");
    assert!(class_uid.starts_with(library.class_uid().as_bytes()));
    let version = meta(&file, tags::IMPLEMENTATION_VERSION_NAME).expect("a version name");
    assert!(version.starts_with(library.version_name().as_bytes()));
    assert_eq!(
        meta(&file, tags::FILE_META_INFORMATION_VERSION),
        Some(&[0, 1][..])
    );
    assert_eq!(
        meta(&file, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        Some(&b"1.2.3.4\0"[..])
    );
    assert!(
        file.dataset
            .iter()
            .all(|element| element.tag.group != 0x0002)
    );
    assert_eq!(
        file.dataset
            .get(tags::PATIENT_NAME)
            .and_then(DataElement::value_bytes),
        Some(&b"DOE^JOHN"[..])
    );

    // --ts wins over the JSON's.
    let explicit = dir.join("explicit.dcm");
    let output = conv_json(&["--ts", "ExplicitVRBigEndian"], &input, &explicit);
    assert!(output.status.success(), "{output:?}");
    let written = std::fs::read(&explicit).expect("written");
    assert_eq!(
        read_file(&written)
            .expect("reads back")
            .meta
            .transfer_syntax(),
        Some(TransferSyntax::ExplicitVrBigEndian)
    );
}

#[test]
fn an_unwritable_transfer_syntax_or_no_sop_uid_is_an_error() {
    // Covers: REQ-TOOL-0008
    let dir = scratch_dir("dcmkit-conv-json-meta-errors");
    let empty = serde_json::json!({ "vr": "UI" });
    for (key, value, message) in [
        (
            "00020010",
            Some(attribute("UI", "1.2.3.4.5")),
            "its Transfer Syntax UID (0002,0010) names 1.2.3.4.5, which dcmkit conv does not write",
        ),
        (
            "00020010",
            Some(empty),
            "its Transfer Syntax UID (0002,0010) names no transfer syntax; --ts names one",
        ),
        (
            "00080016",
            None,
            "cannot convert {input}: data set has no SOP Class UID (0008,0016) for the File Meta \
             Information",
        ),
        (
            "00080018",
            None,
            "cannot convert {input}: data set has no SOP Instance UID (0008,0018) for the File \
             Meta Information",
        ),
    ] {
        let mut json = json_with_meta();
        match value {
            Some(value) => json.insert(key.into(), value),
            None => json.remove(key),
        };
        let input = dir.join("bad.json");
        std::fs::write(&input, Json::Object(json).to_string()).expect("writes the JSON");
        let out = dir.join("bad.dcm");
        let output = conv_json(&[], &input, &out);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.starts_with("dcmkit conv: "), "{stderr}");
        let message = message.replace("{input}", &input.display().to_string());
        assert!(stderr.contains(&message), "{key}: {stderr}");
        assert!(!out.exists(), "nothing written");
    }
}

#[test]
fn the_media_storage_sop_uids_stand_in_for_missing_sop_uids() {
    // Covers: REQ-TOOL-0008
    // The writer's fallback: a data set without SOP Class and Instance UIDs takes the document's
    // (0002,0002) and (0002,0003) for the File Meta Information (PS3.10 Table 7.1-1).
    let dir = scratch_dir("dcmkit-conv-json-media-storage");
    let mut json = json_with_meta();
    json.remove("00080016");
    json.remove("00080018");
    json.insert("00020002".into(), attribute("UI", uids::CT_IMAGE_STORAGE));
    json.insert("00020003".into(), attribute("UI", "1.2.3.77"));
    let input = dir.join("media.json");
    std::fs::write(&input, Json::Object(json).to_string()).expect("writes the JSON");
    let out = dir.join("media.dcm");
    let output = conv_json(&[], &input, &out);
    assert!(output.status.success(), "{output:?}");
    let written = std::fs::read(&out).expect("written");
    let file = read_file(&written).expect("reads back");
    let class = meta(&file, tags::MEDIA_STORAGE_SOP_CLASS_UID).expect("a class UID");
    assert_eq!(
        class.strip_suffix(b"\0").unwrap_or(class),
        uids::CT_IMAGE_STORAGE.as_bytes()
    );
    assert_eq!(
        meta(&file, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        Some(&b"1.2.3.77"[..])
    );
    assert!(file.dataset.get(tags::SOP_INSTANCE_UID).is_none());
}

/// A JSON document whose Pixel Data is the `BulkDataURI` `uri`, at `dir/name`.
fn bulk_data_json(dir: &Path, name: &str, uri: &str) -> PathBuf {
    let mut json = object(&dump_json(&{
        let source = dir.join("bulk-source.dcm");
        write(
            dataset(native_pixels()),
            TransferSyntax::ExplicitVrLittleEndian,
            &source,
        );
        source
    }));
    json.insert(
        "7FE00010".into(),
        serde_json::json!({ "vr": "OW", "BulkDataURI": uri }),
    );
    let path = dir.join(name);
    std::fs::write(&path, Json::Object(json).to_string()).expect("writes the JSON");
    path
}

/// The `file:` URI of the absolute path `path` (RFC 8089), on Windows `file:///C:/…`.
fn file_uri(path: &Path) -> String {
    let path = std::path::absolute(path).expect("absolute");
    let path = path.to_str().expect("UTF-8").replace('\\', "/");
    let path = path.replace('%', "%25").replace(' ', "%20");
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    }
}

/// Runs `dcmkit conv --from json` with `args` on `input` and returns its Pixel Data, or the exit
/// status and stderr.
fn convert_bulk(args: &[&str], input: &Path) -> Result<Vec<u8>, (Option<i32>, String)> {
    let out = input.with_extension("dcm");
    if out.exists() {
        std::fs::remove_file(&out).expect("clears the output");
    }
    let output = conv_json(args, input, &out);
    if !output.status.success() {
        assert!(!out.exists(), "nothing written");
        return Err((output.status.code(), text(&output.stderr)));
    }
    let written = std::fs::read(&out).expect("written");
    let file = read_file(&written).expect("reads back");
    Ok(file
        .dataset
        .get(tags::PIXEL_DATA)
        .and_then(DataElement::value_bytes)
        .expect("Pixel Data")
        .to_vec())
}

#[test]
fn bulk_data_uris_resolve_inside_the_base_directory() {
    // Covers: REQ-TOOL-0008
    let root = scratch_dir("dcmkit-conv-json-bulk");
    let dir = root.join("json");
    std::fs::create_dir_all(dir.join("sub")).expect("creates the directory");
    let pixels = [9, 8, 7, 6, 5, 4];
    std::fs::write(dir.join("pixels.bin"), pixels).expect("writes the bulk data");
    std::fs::write(dir.join("sub").join("pixel data.bin"), pixels).expect("writes");
    std::fs::write(root.join("outside.bin"), [1, 1]).expect("writes the outside file");

    // Relative references (RFC 3986 §5.2), percent-encoded, with dot segments inside.
    for uri in [
        "pixels.bin",
        "./sub/../pix%65ls.bin",
        "sub/pixel%20data.bin",
    ] {
        let input = bulk_data_json(&dir, "relative.json", uri);
        assert_eq!(convert_bulk(&[], &input), Ok(pixels.to_vec()), "{uri}");
    }
    // A file: URI inside the base directory.
    let uri = file_uri(&dir.join("pixels.bin"));
    let input = bulk_data_json(&dir, "file.json", &uri);
    assert_eq!(convert_bulk(&[], &input), Ok(pixels.to_vec()), "{uri}");
    let uri = uri.replacen("file://", "file://localhost", 1);
    let input = bulk_data_json(&dir, "localhost.json", &uri);
    assert_eq!(convert_bulk(&[], &input), Ok(pixels.to_vec()), "{uri}");

    // --bulk-data-dir moves the base: the JSON is elsewhere.
    let input = bulk_data_json(&root, "elsewhere.json", "pixels.bin");
    let dir_arg = dir.to_str().expect("UTF-8");
    assert_eq!(
        convert_bulk(&["--bulk-data-dir", dir_arg], &input),
        Ok(pixels.to_vec())
    );
    let refused = convert_bulk(&[], &input).expect_err("not in the JSON's directory");
    assert!(refused.1.contains("cannot read"), "{}", refused.1);
}

#[test]
fn bulk_data_uris_outside_the_base_directory_are_refused() {
    // Covers: REQ-TOOL-0008
    let root = scratch_dir("dcmkit-conv-json-bulk-outside");
    let dir = root.join("json");
    std::fs::create_dir_all(&dir).expect("creates the directory");
    std::fs::write(root.join("outside.bin"), [1, 1]).expect("writes the outside file");

    let outside = |refused: Result<Vec<u8>, (Option<i32>, String)>| {
        let (status, stderr) = refused.expect_err("refused");
        assert_eq!(status, Some(1), "{stderr}");
        assert!(stderr.starts_with("dcmkit conv: "), "{stderr}");
        assert!(
            stderr.contains("(7FE0,0010): cannot resolve the BulkDataURI"),
            "{stderr}"
        );
        assert!(
            stderr.contains("is outside the bulk data directory"),
            "{stderr}"
        );
    };
    for uri in [
        "../outside.bin".to_owned(),
        "sub/../../outside.bin".to_owned(),
        "%2E%2E/outside.bin".to_owned(),
        file_uri(&root.join("outside.bin")),
    ] {
        let input = bulk_data_json(&dir, "outside.json", &uri);
        outside(convert_bulk(&[], &input));
        // --bulk-data-anywhere reads it.
        assert_eq!(
            convert_bulk(&["--bulk-data-anywhere"], &input),
            Ok(vec![1, 1]),
            "{uri}"
        );
    }
    // A missing file outside is refused as outside, a missing file inside cannot be read.
    let input = bulk_data_json(&dir, "missing-outside.json", "../missing.bin");
    outside(convert_bulk(&[], &input));
    let input = bulk_data_json(&dir, "missing.json", "missing.bin");
    let (status, stderr) = convert_bulk(&[], &input).expect_err("missing");
    assert_eq!(status, Some(1));
    assert!(stderr.contains("cannot read"), "{stderr}");

    #[cfg(unix)]
    {
        // A symbolic link inside that leads outside.
        std::os::unix::fs::symlink(root.join("outside.bin"), dir.join("link.bin")).expect("links");
        let input = bulk_data_json(&dir, "link.json", "link.bin");
        outside(convert_bulk(&[], &input));
    }
}

#[test]
fn bulk_data_uris_of_other_schemes_are_refused() {
    // Covers: REQ-TOOL-0008
    let dir = scratch_dir("dcmkit-conv-json-bulk-schemes");
    for (uri, message) in [
        ("http://example.com/bulk/1", "the http scheme is not read"),
        ("https://example.com/bulk/1", "the https scheme is not read"),
        (
            "//example.com/bulk/1",
            "a reference naming a host is not read",
        ),
        (
            "file://server/share/a.bin",
            "a file: URI on host server is not read",
        ),
        ("pixels.bin?offset=4", "a query or fragment is not read"),
        // Network shares and device paths, in each spelling: refused by name, before the file
        // system (and so the network) is asked anything. The host is under the reserved
        // `.invalid` (RFC 2606), should anything reach it.
        (
            "file:////dcmkit.invalid/share/x.bin",
            "names a network share or a device",
        ),
        (
            "file:///%2F%2Fdcmkit.invalid/share/x.bin",
            "has a segment that decodes to /, \\ or NUL",
        ),
        (
            "%5C%5Cdcmkit.invalid%5Cshare%5Cx.bin",
            "has a segment that decodes to /, \\ or NUL",
        ),
        (
            "%5C%5C%3F%5CUNC%5Cdcmkit.invalid%5Cx.bin",
            "has a segment that decodes to /, \\ or NUL",
        ),
        (r"\\dcmkit.invalid\share\x.bin", "holds a backslash"),
        (r"\\?\C:\x.bin", "holds a backslash"),
        (
            "pix%2Fels.bin",
            "has a segment that decodes to /, \\ or NUL",
        ),
    ] {
        let input = bulk_data_json(&dir, "scheme.json", uri);
        // Not even with --bulk-data-anywhere.
        for args in [&[][..], &["--bulk-data-anywhere"]] {
            let (status, stderr) = convert_bulk(args, &input).expect_err("refused");
            assert_eq!(status, Some(1), "{uri}");
            assert!(stderr.contains(message), "{uri} {args:?}: {stderr}");
        }
    }
}

#[test]
fn a_byte_order_mark_before_the_document_is_ignored() {
    // Covers: REQ-TOOL-0008
    // RFC 8259 §8.1 lets a parser ignore it, as the decoder does, before an array too.
    let dir = scratch_dir("dcmkit-conv-json-bom");
    let source = dir.join("source.dcm");
    write(
        dataset(native_pixels()),
        TransferSyntax::ExplicitVrLittleEndian,
        &source,
    );
    let json = dump_json(&source);
    let mut written = Vec::new();
    for (name, document) in [
        ("plain", json.clone()),
        ("object", format!("\u{FEFF}{json}")),
        ("array", format!("\u{FEFF} [{json}]")),
    ] {
        let input = dir.join(format!("{name}.json"));
        std::fs::write(&input, document).expect("writes the JSON");
        let out = dir.join(format!("{name}.dcm"));
        let output = conv_json(&[], &input, &out);
        assert!(output.status.success(), "{name}: {output:?}");
        written.push(std::fs::read(&out).expect("written"));
    }
    assert!(written.iter().all(|bytes| *bytes == written[0]));
}

#[test]
fn the_deflate_level_applies_to_json_input() {
    // Covers: REQ-TOOL-0008
    let dir = scratch_dir("dcmkit-conv-json-deflate");
    let source = dir.join("source.dcm");
    write(
        dataset(native_pixels()),
        TransferSyntax::ExplicitVrLittleEndian,
        &source,
    );
    let input = dir.join("source.json");
    std::fs::write(&input, dump_json(&source)).expect("writes the JSON");
    let source = std::fs::read(&source).expect("reads the source");
    let source = read_file(&source).expect("reads the source");
    let deflated = TransferSyntax::DeflatedExplicitVrLittleEndian;
    let mut sizes = Vec::new();
    for level in ["0", "9"] {
        let out = dir.join(format!("level-{level}.dcm"));
        let args = [
            "--ts",
            "DeflatedExplicitVRLittleEndian",
            "--deflate-level",
            level,
        ];
        let output = conv_json(&args, &input, &out);
        assert!(output.status.success(), "{output:?}");
        let written = std::fs::read(&out).expect("written");
        let options = WriteOptions::new().with_deflate_level(
            dcmkit::encoding::DeflateLevel::new(level.parse().expect("a level")).expect("0-9"),
        );
        assert_eq!(
            written,
            transcode(&source, deflated, options)
                .expect("transcodes")
                .bytes,
            "level {level}"
        );
        assert_eq!(
            read_file(&written).expect("reads back").dataset,
            source.dataset,
            "level {level}"
        );
        sizes.push(written.len());
    }
    assert!(sizes[1] < sizes[0], "{sizes:?}");
}

#[test]
fn encapsulated_pixel_data_needs_an_encapsulated_transfer_syntax() {
    // Covers: REQ-TOOL-0008
    let dir = scratch_dir("dcmkit-conv-json-encapsulated");
    let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("supported");
    let source = dir.join("jpeg.dcm");
    write(dataset(encapsulated_pixels()), jpeg, &source);
    let json = dump_json(&source);
    let input = dir.join("jpeg.json");
    std::fs::write(&input, &json).expect("writes the JSON");
    let source_file = std::fs::read(&source).expect("reads the source");

    // Written as it is, in the encapsulated transfer syntax --ts names.
    let out = dir.join("jpeg-out.dcm");
    let output = conv_json(&["--ts", "JPEGBaseline8Bit"], &input, &out);
    assert!(output.status.success(), "{output:?}");
    let written = std::fs::read(&out).expect("written");
    assert_eq!(written, source_file);
    let file = read_file(&written).expect("reads back");
    assert_eq!(file.meta.transfer_syntax(), Some(jpeg));
    assert_eq!(
        file.dataset
            .get(tags::PIXEL_DATA)
            .and_then(DataElement::encapsulated),
        Some(&EncapsulatedPixelData::new(
            Vec::new(),
            [vec![0xFF, 0xD8, 0xFF, 0xD9]]
        ))
    );

    // Or in the one the JSON's (0002,0010) names.
    let meta_input = dir.join("jpeg-meta.json");
    std::fs::write(
        &meta_input,
        with_transfer_syntax(&json, uids::JPEG_BASELINE8_BIT),
    )
    .expect("writes the JSON");
    let out = dir.join("jpeg-meta.dcm");
    let output = conv_json(&[], &meta_input, &out);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(std::fs::read(&out).expect("written"), source_file);

    // Native Pixel Data in the JSON.
    let native = dir.join("native.dcm");
    write(
        dataset(native_pixels()),
        TransferSyntax::ExplicitVrLittleEndian,
        &native,
    );
    let native_json = dump_json(&native);
    let native_input = dir.join("native.json");
    std::fs::write(&native_input, &native_json).expect("writes the JSON");
    let native_meta_input = dir.join("native-meta.json");
    std::fs::write(
        &native_meta_input,
        with_transfer_syntax(&native_json, uids::JPEG_BASELINE8_BIT),
    )
    .expect("writes the JSON");
    // No Pixel Data at all.
    let mut none = object(&native_json);
    none.remove("7FE00010");
    let none_input = dir.join("none.json");
    std::fs::write(&none_input, Json::Object(none).to_string()).expect("writes the JSON");

    for (args, input, message) in [
        // Encapsulated under an uncompressed transfer syntax, named or the default.
        (
            &["--ts", "ExplicitVRLittleEndian"][..],
            &input,
            "(7FE0,0010) is encapsulated, and ExplicitVRLittleEndian",
        ),
        (&[], &input, "does not decompress"),
        // Native under an encapsulated one, named or the JSON's; or nothing to encapsulate.
        (
            &["--ts", "JPEGBaseline8Bit"],
            &native_input,
            "the data set has native Pixel Data (7FE0,0010): dcmkit conv does not compress",
        ),
        (&[], &native_meta_input, "does not compress"),
        (
            &["--ts", "RLELossless"],
            &none_input,
            "the data set has no Pixel Data (7FE0,0010)",
        ),
    ] {
        let out = dir.join("refused.dcm");
        let output = conv_json(args, input, &out);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.contains(message), "{args:?}: {stderr}");
        assert!(!out.exists(), "nothing written");
    }

    // A Part-10 input is converted by the rules of REQ-TOOL-0003, not these: from the transfer
    // syntax it is in to itself, the frames stay as they are.
    let out = dir.join("part10.dcm");
    let output = dcmkit(&[
        "conv".as_ref(),
        "--ts".as_ref(),
        "JPEGBaseline8Bit".as_ref(),
        source.as_os_str(),
        out.as_os_str(),
    ]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(std::fs::read(&out).expect("written"), source_file);
}

#[test]
fn json_errors_and_usage_errors() {
    // Covers: REQ-TOOL-0008
    let dir = scratch_dir("dcmkit-conv-json-errors");
    let source = dir.join("source.dcm");
    write(
        dataset(native_pixels()),
        TransferSyntax::ExplicitVrLittleEndian,
        &source,
    );
    let json = dump_json(&source);
    let out = dir.join("out.dcm");

    for (document, message) in [
        (format!("[{json},{json}]"), "an array of 2 data sets"),
        ("[]".to_owned(), "an array of 0 data sets"),
        (
            r#"{"00280010":{"vr":"US","Value":[70000]}}"#.to_owned(),
            "(0028,0010): value 0 is out of range for the VR at line 1, column 33",
        ),
        ("{".to_owned(), "not JSON at line 1"),
    ] {
        let input = dir.join("bad.json");
        std::fs::write(&input, &document).expect("writes the JSON");
        let output = conv_json(&[], &input, &out);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = text(&output.stderr);
        let expected = format!("dcmkit conv: {}: ", input.display());
        assert!(stderr.starts_with(&expected), "{stderr}");
        assert!(stderr.contains(message), "{stderr}");
        assert!(!out.exists(), "nothing written");
    }

    let input = dir.join("source.json");
    std::fs::write(&input, &json).expect("writes the JSON");
    for args in [
        &["conv", "--raw", "--from", "json"][..],
        &["conv", "--from", "xml"],
        &["conv", "--bulk-data-anywhere"],
        &["conv", "--bulk-data-dir", "dir"],
    ] {
        let mut all: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        all.extend([input.as_os_str(), out.as_os_str()]);
        let output = dcmkit(&all);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            text(&output.stderr).contains("usage: dcmkit conv"),
            "{args:?}"
        );
        assert!(!out.exists(), "nothing written");
    }

    let help = dcmkit(&["conv".as_ref(), "--help".as_ref()]);
    let help = text(&help.stdout);
    for option in [
        "--from dicom|json",
        "--bulk-data-dir <dir>",
        "--bulk-data-anywhere",
    ] {
        assert!(help.contains(option), "{option}: {help}");
    }
}
