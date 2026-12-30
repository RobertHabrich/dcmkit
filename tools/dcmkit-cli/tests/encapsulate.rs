//! The `dcmkit encapsulate` command: each way of giving attributes, what the instance holds, what
//! is reported on stderr (assumed colors, metadata, orientation, what is left out), each refusal
//! with its exit status and no output left behind, the usage errors, and that what is written
//! passes `dcmkit validate`.
//!
//! The JPEG files are made by the library's own encoders, and by hand where a case needs markers
//! they do not write: the marker segments are those of ITU-T T.81 and of Exif and JFIF.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dcmkit::codecs::{CodecRegistry, ImageFrames, PixelDescription};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file_from, write_file};

/// Runs the built `dcmkit encapsulate` with `args`.
fn encapsulate(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("encapsulate")
        .args(args)
        .output()
        .expect("runs dcmkit encapsulate")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> Option<i32> {
    output.status.code()
}

/// A path for `name` in the tests' scratch directory, with nothing there yet.
fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("encapsulate-{name}"));
    if path.exists() {
        std::fs::remove_file(&path).expect("clears the scratch path");
    }
    path
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

/// Writes `bytes` to `name` in the scratch directory.
fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let path = scratch(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

/// The bytes of a marker segment.
fn segment(marker: u8, parameters: &[u8]) -> Vec<u8> {
    let length = u16::try_from(parameters.len() + 2).unwrap().to_be_bytes();
    [&[0xFF, marker], &length[..], parameters].concat()
}

/// A JPEG file of the library's encoders: the codestream of a 24 by 16 frame, without the byte of
/// padding that a fragment of Pixel Data gets.
fn jpeg(syntax: &str, samples_per_pixel: u16, photometric: &str) -> Vec<u8> {
    let mut image = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples_per_pixel),
        (tags::PLANAR_CONFIGURATION, 0),
        (tags::ROWS, 16),
        (tags::COLUMNS, 24),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        image.set_u16s(tag, &[value]).unwrap();
    }
    image
        .set_str(tags::PHOTOMETRIC_INTERPRETATION, photometric)
        .unwrap();
    let description = PixelDescription::of(&image).unwrap();
    let frame: Vec<u8> = (0..16 * 24 * usize::from(samples_per_pixel))
        .map(|at| u8::try_from(at * 7 % 251).unwrap())
        .collect();
    let encoded = CodecRegistry::new()
        .encode(syntax, &frame, &description)
        .unwrap();
    let mut bytes = encoded.into_fragments().concat();
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    bytes
}

/// Baseline, three components, with no marker that says what they are.
fn color() -> Vec<u8> {
    jpeg(uids::JPEG_BASELINE8_BIT, 3, "RGB")
}

fn gray() -> Vec<u8> {
    jpeg(uids::JPEG_BASELINE8_BIT, 1, "MONOCHROME2")
}

/// `stream` with `segments` after SOI.
fn with(stream: &[u8], segments: &[Vec<u8>]) -> Vec<u8> {
    [&stream[..2], &segments.concat(), &stream[2..]].concat()
}

/// A segment of Exif (APP1) that says the orientation is `orientation`.
fn exif(orientation: u8) -> Vec<u8> {
    let mut parameters = b"Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
    parameters.extend([orientation, 0, 0, 0, 0, 0, 0]);
    segment(0xE1, &parameters)
}

/// `stream` with its first segment of the marker `from` (SOF0) given the marker `to`.
fn with_marker(stream: &[u8], from: u8, to: u8) -> Vec<u8> {
    let at = stream
        .windows(2)
        .position(|pair| pair == [0xFF, from])
        .expect("the marker is there");
    let mut bytes = stream.to_vec();
    bytes[at + 1] = to;
    bytes
}

/// A baseline file of four components, each in a scan of its own (CMYK, say).
fn four_components() -> Vec<u8> {
    let gray = gray();
    let mut at = 2;
    let (mut head, mut scan) = (vec![0xFF, 0xD8], Vec::new());
    while at + 4 <= gray.len() {
        let marker = gray[at + 1];
        let length = usize::from(u16::from_be_bytes([gray[at + 2], gray[at + 3]]));
        if marker == 0xDA {
            scan = gray[at..].to_vec();
            break;
        }
        if marker == 0xC0 {
            // 16 by 24, four components of 1 by 1 with table 0.
            head.extend([0xFF, 0xC0, 0, 20, 8, 0, 16, 0, 24, 4]);
            head.extend([1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 4, 0x11, 0]);
        } else {
            head.extend(&gray[at..at + 2 + length]);
        }
        at += 2 + length;
    }
    let eoi = scan.len() - 2;
    let mut bytes = head;
    for id in 1..=4 {
        let mut one = scan[..eoi].to_vec();
        one[5] = id;
        bytes.extend(one);
    }
    bytes.extend([0xFF, 0xD9]);
    bytes
}

/// The file of `bytes` as the data set of the DICOM file `path` holds.
fn read(path: &Path) -> DicomFile<'static> {
    read_file_from(
        &mut File::open(path).expect("the output is there"),
        ReadOptions::new(),
    )
    .expect("the output is a DICOM file")
}

fn text(file: &DicomFile<'_>, tag: dcmkit::core::Tag) -> String {
    let element = file
        .dataset
        .get(tag)
        .unwrap_or_else(|| panic!("{tag} is there"));
    element
        .strings_in(file.dataset.character_set())
        .expect("text")
        .join("\\")
}

/// The codestream in the Pixel Data of `file`.
fn codestream(file: &DicomFile<'_>) -> Vec<u8> {
    let data = file
        .dataset
        .get(tags::PIXEL_DATA)
        .and_then(DataElement::encapsulated)
        .expect("encapsulated Pixel Data");
    let mut bytes = data.fragments.concat();
    // The writer pads a fragment of odd length with a zero byte (PS3.5 Annex A.4).
    if bytes.len() % 2 == 0 && bytes.last() == Some(&0) && bytes.ends_with(&[0xFF, 0xD9, 0]) {
        bytes.pop();
    }
    bytes
}

/// A Part-10 file of a patient and study, with Pixel Data; `study` is its Study Instance UID, if
/// it has one.
fn patient_file(name: &str, patient_id: &str, study: Option<&str>) -> PathBuf {
    let mut set = Dataset::new();
    set.set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.703.1")
        .unwrap();
    set.set_str(tags::PATIENT_NAME, "Doe^Jane").unwrap();
    set.set_str(tags::PATIENT_ID, patient_id).unwrap();
    set.set_str(tags::PATIENT_BIRTH_DATE, "19700102").unwrap();
    set.set_str(tags::STUDY_DATE, "20201231").unwrap();
    set.set_str(tags::STUDY_DESCRIPTION, "Skin").unwrap();
    set.set_str(tags::SERIES_DESCRIPTION, "Not this series")
        .unwrap();
    if let Some(study) = study {
        set.set_str(tags::STUDY_INSTANCE_UID, study).unwrap();
    }
    set.insert(DataElement::bytes(
        tags::PIXEL_DATA,
        Vr::Ow,
        vec![1, 2, 3, 4],
    ));
    let file = DicomFile::new(FileMeta::default(), set);
    let bytes = write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::new(),
    )
    .unwrap()
    .bytes;
    file_at(name, &bytes)
}

fn file_at(name: &str, bytes: &[u8]) -> PathBuf {
    file(name, bytes)
}

const STUDY: &str = "1.2.826.0.1.3680043.9.9999.703.100";

/// A DICOM JSON file of a patient and study.
fn patient_json(name: &str, patient_id: &str, study: &str) -> PathBuf {
    file(
        name,
        format!(
            r#"{{"00100010":{{"vr":"PN","Value":[{{"Alphabetic":"Doe^Jane"}}]}},
                "00100020":{{"vr":"LO","Value":["{patient_id}"]}},
                "0020000D":{{"vr":"UI","Value":["{study}"]}}}}"#
        )
        .as_bytes(),
    )
}

/// Runs `dcmkit encapsulate` on `jpeg` with `args`, giving the output path and the result.
fn made(name: &str, jpeg: &[u8], args: &[&str]) -> (PathBuf, Output) {
    let input = file(&format!("{name}.jpg"), jpeg);
    let output = scratch(&format!("{name}.dcm"));
    let mut all = args.to_vec();
    all.extend(["--", path_str(&input), path_str(&output)]);
    let result = encapsulate(&all);
    (output, result)
}

/// `made`, which has to succeed; the output is read.
fn made_ok(name: &str, jpeg: &[u8], args: &[&str]) -> (DicomFile<'static>, String, PathBuf) {
    let (path, result) = made(name, jpeg, args);
    assert_eq!(code(&result), Some(0), "{}", stderr(&result));
    assert!(result.stdout.is_empty(), "nothing goes to stdout");
    let file = read(&path);
    (file, stderr(&result), path)
}

/// `made`, which has to be refused with `status`; nothing is written. Returns what stderr says.
fn refused(name: &str, jpeg: &[u8], args: &[&str], status: i32) -> String {
    let (path, result) = made(name, jpeg, args);
    assert_eq!(code(&result), Some(status), "{}", stderr(&result));
    assert!(!path.exists(), "no output is left behind");
    assert!(result.stdout.is_empty(), "nothing goes to stdout");
    stderr(&result)
}

/// `dcmkit validate` finds no error in `path`.
fn validates(path: &Path) {
    let result = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(["validate", path_str(path)])
        .output()
        .expect("runs dcmkit validate");
    assert_eq!(
        code(&result),
        Some(0),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        stderr(&result)
    );
}

#[test]
fn a_jpeg_file_becomes_an_instance_that_validates() {
    // Covers: REQ-TOOL-0010
    for (name, jpeg, syntax) in [
        ("plain-color", color(), uids::JPEG_BASELINE8_BIT),
        ("plain-gray", gray(), uids::JPEG_BASELINE8_BIT),
        (
            "plain-lossless",
            jpeg(uids::JPEG_LOSSLESS_SV1, 3, "RGB"),
            uids::JPEG_LOSSLESS_SV1,
        ),
    ] {
        let (file, _, path) = made_ok(name, &jpeg, &["--modality", "XC"]);
        assert_eq!(file.meta.transfer_syntax_uid(), Some(syntax), "{name}");
        assert_eq!(codestream(&file), jpeg, "{name}: the codestream as it is");
        assert_eq!(
            text(&file, tags::SOP_CLASS_UID),
            uids::SECONDARY_CAPTURE_IMAGE_STORAGE
        );
        validates(&path);
        let codecs = CodecRegistry::new();
        let frames = ImageFrames::of(&file.dataset, syntax, &codecs).unwrap();
        assert_eq!(frames.len(), 1);
    }
}

#[test]
fn attributes_are_given_by_keyword_and_by_tag_with_values_split_at_the_backslash() {
    // Covers: REQ-TOOL-0010
    let (file, stderr, path) = made_ok(
        "set",
        &color(),
        &[
            "-s",
            "PatientName=Doe^John",
            "--set=0010,0020=4711",
            "-s",
            "(0008,0008)=ORIGINAL\\PRIMARY",
            "-s",
            "StudyDescription=A study",
            "--photometric=rgb",
            "--modality",
            "XC",
        ],
    );
    assert_eq!(text(&file, tags::PATIENT_NAME), "Doe^John");
    assert_eq!(text(&file, tags::PATIENT_ID), "4711");
    assert_eq!(text(&file, tags::IMAGE_TYPE), "ORIGINAL\\PRIMARY");
    assert_eq!(text(&file, tags::MODALITY), "XC");
    assert_eq!(text(&file, tags::STUDY_DESCRIPTION), "A study");
    assert!(!stderr.contains("no Modality"), "{stderr}");
    validates(&path);
}

#[test]
fn a_value_that_is_not_ascii_is_given_in_utf_8() {
    // Covers: REQ-TOOL-0010
    let (file, _, path) = made_ok(
        "utf8",
        &gray(),
        &["-s", "PatientName=M\u{fc}ller^Hans", "--modality", "OT"],
    );
    assert_eq!(text(&file, tags::SPECIFIC_CHARACTER_SET), "ISO_IR 192");
    assert_eq!(text(&file, tags::PATIENT_NAME), "M\u{fc}ller^Hans");
    validates(&path);
}

#[test]
fn numbers_are_given_as_numbers() {
    // Covers: REQ-TOOL-0010
    // The file's own Rows may be given, and as it is.
    let (file, _, _) = made_ok("number", &gray(), &["-s", "Rows=16", "-s", "Columns=24"]);
    assert_eq!(
        file.dataset.get(tags::ROWS).unwrap().as_u16s().unwrap()[0],
        16
    );
}

#[test]
fn without_a_modality_a_note_says_so_and_the_file_is_written() {
    // Covers: REQ-TOOL-0010
    let (file, stderr, _) = made_ok("no-modality", &gray(), &[]);
    assert!(file.dataset.get(tags::MODALITY).is_none());
    assert!(
        stderr.contains(
            "dcmkit encapsulate: note: no Modality (0008,0060); the standard permits that for a \
             Secondary Capture Image, but many archives want one, e.g. --modality XC or OT"
        ),
        "{stderr}"
    );
    // Given another way, it is not missed.
    let (_, stderr, _) = made_ok("modality-by-set", &gray(), &["-s", "Modality=OT"]);
    assert!(!stderr.contains("no Modality"), "{stderr}");
}

#[test]
fn the_patient_and_study_come_from_a_part_10_file_read_up_to_its_pixel_data() {
    // Covers: REQ-TOOL-0010
    let patient = patient_file("patient-part10.dcm", "P-1", Some(STUDY));
    let (file, stderr, path) = made_ok(
        "study-part10",
        &gray(),
        &["--patient-study-of", path_str(&patient), "--modality", "XC"],
    );
    assert_eq!(text(&file, tags::PATIENT_ID), "P-1");
    assert_eq!(text(&file, tags::PATIENT_NAME), "Doe^Jane");
    assert_eq!(text(&file, tags::PATIENT_BIRTH_DATE), "19700102");
    assert_eq!(text(&file, tags::STUDY_INSTANCE_UID), STUDY);
    assert_eq!(text(&file, tags::STUDY_DATE), "20201231");
    assert!(file.dataset.get(tags::SERIES_DESCRIPTION).is_none());
    assert!(!stderr.contains("new study"), "{stderr}");
    validates(&path);
}

#[test]
fn the_patient_and_study_file_is_told_apart_by_what_is_in_it_not_by_its_name() {
    // Covers: REQ-TOOL-0010
    let part10 = patient_file("really-dicom.json", "P-2", Some(STUDY));
    let (file, _, _) = made_ok(
        "study-misnamed-1",
        &gray(),
        &["--patient-study-of", path_str(&part10), "--modality", "XC"],
    );
    assert_eq!(text(&file, tags::PATIENT_ID), "P-2");

    let json = patient_json("really-json.dcm", "P-3", STUDY);
    let (file, _, path) = made_ok(
        "study-misnamed-2",
        &gray(),
        &["--patient-study-of", path_str(&json), "--modality", "XC"],
    );
    assert_eq!(text(&file, tags::PATIENT_ID), "P-3");
    assert_eq!(text(&file, tags::STUDY_INSTANCE_UID), STUDY);
    validates(&path);
}

#[test]
fn a_study_without_a_uid_is_a_new_one_and_says_so() {
    // Covers: REQ-TOOL-0010
    let patient = patient_file("patient-no-study.dcm", "P-4", None);
    let (file, stderr, _) = made_ok(
        "new-study",
        &gray(),
        &["--patient-study-of", path_str(&patient), "--modality", "XC"],
    );
    assert_eq!(text(&file, tags::PATIENT_ID), "P-4");
    assert!(
        stderr.contains("warning: the file of --patient-study-of has no Study Instance UID"),
        "{stderr}"
    );
}

#[test]
fn attributes_come_from_a_json_file_with_sequences_and_dash_s_wins_over_them() {
    // Covers: REQ-TOOL-0010
    let attributes = file(
        "attributes.json",
        br#"{"00081030":{"vr":"LO","Value":["From the file"]},
             "00100010":{"vr":"PN","Value":[{"Alphabetic":"From^File"}]},
             "00100020":{"vr":"LO","Value":["F-1"]},
             "00101002":{"vr":"SQ","Value":[
                 {"00100020":{"vr":"LO","Value":["OTHER-1"]},
                  "00100022":{"vr":"CS","Value":["TEXT"]}}]}}"#,
    );
    let (file, _, path) = made_ok(
        "attributes",
        &gray(),
        &[
            "--attributes",
            path_str(&attributes),
            "-s",
            "PatientName=From^Command",
            "--modality",
            "XC",
        ],
    );
    assert_eq!(text(&file, tags::PATIENT_NAME), "From^Command", "-s wins");
    assert_eq!(text(&file, tags::PATIENT_ID), "F-1");
    assert_eq!(text(&file, tags::STUDY_DESCRIPTION), "From the file");
    let items = file
        .dataset
        .get(tags::OTHER_PATIENT_I_DS_SEQUENCE)
        .and_then(DataElement::items)
        .expect("the sequence");
    assert_eq!(items.len(), 1);
    validates(&path);
}

#[test]
fn a_json_file_with_a_bulk_data_uri_is_refused_and_nothing_is_fetched() {
    // Covers: REQ-TOOL-0010
    let attributes = file(
        "bulk.json",
        br#"{"00081030":{"vr":"LT","BulkDataURI":"http://127.0.0.1:9/never"}}"#,
    );
    for option in ["--attributes", "--patient-study-of"] {
        let message = refused("bulk", &gray(), &[option, path_str(&attributes)], 1);
        assert!(message.contains("fetches no bulk data"), "{message}");
        assert!(
            !message.contains("127.0.0.1"),
            "the URI is not shown: {message}"
        );
    }
}

#[test]
fn a_file_that_is_neither_dicom_nor_json_is_no_source_of_a_patient() {
    // Covers: REQ-TOOL-0010
    let other = file("not-either.txt", b"Doe^Jane, 4711");
    let message = refused(
        "neither",
        &gray(),
        &["--patient-study-of", path_str(&other)],
        1,
    );
    assert!(message.contains("neither a DICOM file"), "{message}");
}

#[test]
fn the_metadata_stays_and_is_reported_with_how_to_leave_it_out() {
    // Covers: REQ-TOOL-0010
    let jpeg = with(&color(), &[exif(1), segment(0xFE, b"made at home")]);
    let (file, stderr, _) = made_ok("metadata-kept", &jpeg, &["--modality", "XC"]);
    assert_eq!(codestream(&file), jpeg, "kept byte for byte");
    assert!(
        stderr.contains("dcmkit encapsulate: warning: ")
            && stderr.contains(" bytes of metadata stay in the image: Exif can hold the place")
            && stderr.contains("--remove-metadata leaves it out"),
        "{stderr}"
    );

    let (file, stderr, path) = made_ok(
        "metadata-removed",
        &jpeg,
        &["--remove-metadata", "--modality", "XC"],
    );
    assert!(codestream(&file).len() < jpeg.len());
    assert!(
        !codestream(&file).windows(4).any(|window| window == b"Exif"),
        "no Exif is left"
    );
    assert!(stderr.contains("bytes of metadata (Exif, XMP"), "{stderr}");
    assert!(stderr.contains("are left out of the image"), "{stderr}");
    assert!(!stderr.contains("stay in the image"), "{stderr}");
    validates(&path);
}

#[test]
fn a_picture_that_is_not_upright_is_reported_as_shown_turned() {
    // Covers: REQ-TOOL-0010
    let (_, stderr, _) = made_ok("turned", &with(&color(), &[exif(6)]), &["--modality", "XC"]);
    assert!(
        stderr.contains("warning: the picture is stored turned or mirrored (Exif orientation 6)")
            && stderr.contains("viewers will show it turned"),
        "{stderr}"
    );
    let (_, stderr, _) = made_ok(
        "upright",
        &with(&color(), &[exif(1)]),
        &["--modality", "XC"],
    );
    assert!(!stderr.contains("turned"), "{stderr}");
}

#[test]
fn bytes_after_the_end_of_the_image_are_left_out_and_reported() {
    // Covers: REQ-TOOL-0010
    let jpeg = [gray(), b"a second picture, or a video".to_vec()].concat();
    let (file, stderr, _) = made_ok("trailing", &jpeg, &["--modality", "XC"]);
    assert_eq!(codestream(&file), gray());
    assert!(
        stderr.contains("warning: 28 bytes follow the end of the image"),
        "{stderr}"
    );
}

#[test]
fn colors_nothing_says_are_assumed_aloud_and_photometric_gives_them() {
    // Covers: REQ-TOOL-0010
    let (file, stderr, _) = made_ok("assumed", &color(), &["--modality", "XC"]);
    assert_eq!(
        text(&file, tags::PHOTOMETRIC_INTERPRETATION),
        "YBR_FULL_422"
    );
    assert!(
        stderr.contains("warning: nothing in the file says what its three color components are")
            && stderr.contains("YBR_FULL_422 is assumed")
            && stderr.contains("--photometric RGB")
            && stderr.contains("--photometric YBR_FULL_422"),
        "{stderr}"
    );

    let (file, stderr, path) = made_ok(
        "given",
        &color(),
        &["--photometric", "rgb", "--modality", "XC"],
    );
    assert_eq!(text(&file, tags::PHOTOMETRIC_INTERPRETATION), "RGB");
    assert!(!stderr.contains("assumed"), "{stderr}");
    validates(&path);

    // A file that says what it is needs no assumption.
    let jfif = with(
        &color(),
        &[segment(0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0")],
    );
    let (_, stderr, _) = made_ok("jfif", &jfif, &["--modality", "XC", "--remove-metadata"]);
    assert!(!stderr.contains("assumed"), "{stderr}");
}

#[test]
fn a_photometric_interpretation_that_contradicts_the_file_is_reported() {
    // Covers: REQ-TOOL-0010
    let jfif = with(
        &color(),
        &[segment(0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0")],
    );
    let (file, stderr, _) = made_ok(
        "contradicted",
        &jfif,
        &[
            "--photometric",
            "RGB",
            "--modality",
            "XC",
            "--remove-metadata",
        ],
    );
    assert_eq!(text(&file, tags::PHOTOMETRIC_INTERPRETATION), "RGB");
    assert!(
        stderr.contains("warning: --photometric (or the attributes) gives RGB, but the markers of the file say YBR_FULL_422"),
        "{stderr}"
    );
}

#[test]
fn what_the_library_refuses_is_exit_2_naming_the_file_and_the_reason() {
    // Covers: REQ-TOOL-0010
    let progressive = with_marker(&color(), 0xC0, 0xC2);
    let truncated = color()[..120].to_vec();
    let extended_color = with_marker(&color(), 0xC0, 0xC1);
    for (name, jpeg, args, reason) in [
        (
            "progressive",
            progressive,
            vec![],
            "no JPEG image that can be encapsulated",
        ),
        (
            "not-jpeg",
            b"GIF89a, not a JPEG".to_vec(),
            vec![],
            "no JPEG image that can be encapsulated",
        ),
        (
            "truncated",
            truncated,
            vec![],
            "no JPEG image that can be encapsulated",
        ),
        ("cmyk", four_components(), vec![], "4 components"),
        (
            "extended-color",
            extended_color,
            vec![],
            "extended sequential JPEG in color",
        ),
        (
            "contradicts",
            gray(),
            vec!["-s", "Rows=99"],
            "Rows (0028,0010) is given another value",
        ),
        (
            "not-accepted",
            gray(),
            vec!["-s", "SOPInstanceUID=1.2.3"],
            "SOP Instance UID (0008,0018) cannot be given",
        ),
    ] {
        let message = refused(name, &jpeg, &args, 2);
        let named = format!(
            "dcmkit encapsulate: {}",
            scratch(&format!("{name}.jpg")).display()
        );
        assert!(message.starts_with(&named), "{name}: {message}");
        assert!(message.contains(reason), "{name}: {message}");
    }
}

#[test]
fn two_patients_or_studies_are_refused_without_showing_who() {
    // Covers: REQ-TOOL-0010
    let patient = patient_file("differ-source.dcm", "SECRET-ID-A", Some(STUDY));
    let message = refused(
        "differ-patient",
        &gray(),
        &[
            "--patient-study-of",
            path_str(&patient),
            "-s",
            "PatientID=SECRET-ID-B",
        ],
        2,
    );
    assert!(
        message.contains("give two different patient IDs"),
        "{message}"
    );
    assert!(
        message.contains(
            "Use files of one patient and study, or give the patient yourself (-s, --attributes) \
             without --patient-study-of to put the image into another study"
        ),
        "{message}"
    );
    for secret in ["SECRET-ID-A", "SECRET-ID-B", "Doe"] {
        assert!(!message.contains(secret), "{message}");
    }

    let other = "1.2.826.0.1.3680043.9.9999.703.200";
    let message = refused(
        "differ-study",
        &gray(),
        &[
            "--patient-study-of",
            path_str(&patient),
            "-s",
            &format!("StudyInstanceUID={other}"),
        ],
        2,
    );
    assert!(message.contains("two different studies"), "{message}");
    assert!(
        message.contains(other) && message.contains(STUDY),
        "{message}"
    );
    assert!(!message.contains("SECRET"), "{message}");

    let message = refused(
        "differ-zone",
        &gray(),
        &[
            "--patient-study-of",
            path_str(&patient_with_zone("differ-zone-source.dcm", "+0100")),
            "-s",
            "TimezoneOffsetFromUTC=+0200",
        ],
        2,
    );
    assert!(message.contains("two different time zones"), "{message}");
    assert!(
        message.contains("+0100") && message.contains("+0200"),
        "{message}"
    );
}

/// A Part-10 file of a patient and a study, with a Timezone Offset From UTC.
fn patient_with_zone(name: &str, zone: &str) -> PathBuf {
    let mut set = Dataset::new();
    set.set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.703.2")
        .unwrap();
    set.set_str(tags::PATIENT_ID, "Z-1").unwrap();
    set.set_str(tags::STUDY_INSTANCE_UID, STUDY).unwrap();
    set.set_str(tags::TIMEZONE_OFFSET_FROM_UTC, zone).unwrap();
    let file = DicomFile::new(FileMeta::default(), set);
    let bytes = write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::new(),
    )
    .unwrap()
    .bytes;
    file_at(name, &bytes)
}

#[test]
fn an_invalid_result_is_not_written_and_its_findings_are_listed() {
    // Covers: REQ-TOOL-0010
    let attributes = file(
        "invalid.json",
        br#"{"00080020":{"vr":"DA","Value":["xxxx"]}}"#,
    );
    let message = refused(
        "invalid",
        &gray(),
        &["--attributes", path_str(&attributes), "--modality", "XC"],
        2,
    );
    assert!(
        message.contains("dcmkit encapsulate: error: V"),
        "{message}"
    );
    assert!(message.contains("(0008,0020)"), "{message}");
    assert!(
        message.contains("the instance is not valid by the findings above, so nothing is written"),
        "{message}"
    );
}

#[test]
fn findings_about_the_patient_are_listed_without_their_message() {
    // Covers: REQ-TOOL-0010
    let attributes = file(
        "invalid-patient.json",
        br#"{"00100030":{"vr":"DA","Value":["SECRETDATE"]}}"#,
    );
    let message = refused(
        "invalid-patient",
        &gray(),
        &["--attributes", path_str(&attributes), "--modality", "XC"],
        2,
    );
    assert!(message.contains("(0010,0030)"), "{message}");
    assert!(!message.contains("SECRETDATE"), "{message}");
}

#[test]
fn bad_usage_is_exit_2_before_any_file_is_read() {
    // Covers: REQ-TOOL-0010
    let missing = "no-such-dir/in.jpg";
    for args in [
        vec!["--bogus", missing, "out.dcm"],
        vec!["-s", "PatientName", missing, "out.dcm"],
        vec!["-s", "NoSuchKeyword=1", missing, "out.dcm"],
        vec!["-s", "StudyDate=xxx", missing, "out.dcm"],
        vec!["-s", "ReferencedStudySequence=1", missing, "out.dcm"],
        vec!["-s", "0009,1001=1", missing, "out.dcm"],
        vec!["--photometric", "PURPLE", missing, "out.dcm"],
        vec!["--patient-study-of", "x.dcm"],
        vec!["--patient-study-of"],
        vec![missing],
        vec![missing, "out.dcm", "third"],
        vec![],
    ] {
        let output = encapsulate(&args);
        assert_eq!(code(&output), Some(2), "{args:?}: {}", stderr(&output));
        assert!(
            stderr(&output).contains("usage: dcmkit encapsulate"),
            "{args:?}"
        );
        assert!(output.stdout.is_empty());
    }
}
#[test]
fn files_that_cannot_be_read_or_written_are_exit_1() {
    // Covers: REQ-TOOL-0010
    let input = file("exit1.jpg", &gray());
    let output = scratch("exit1.dcm");
    let missing = scratch("does-not-exist");
    for args in [
        vec![path_str(&missing), path_str(&output)],
        vec![
            "--patient-study-of",
            path_str(&missing),
            path_str(&input),
            path_str(&output),
        ],
        vec![
            "--attributes",
            path_str(&missing),
            path_str(&input),
            path_str(&output),
        ],
    ] {
        let result = encapsulate(&args);
        assert_eq!(code(&result), Some(1), "{args:?}: {}", stderr(&result));
        assert!(!output.exists());
    }
    // The output is a directory.
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let result = encapsulate(&["--modality", "XC", path_str(&input), path_str(&directory)]);
    assert_eq!(code(&result), Some(1), "{}", stderr(&result));
}

#[test]
fn the_output_is_overwritten_and_not_touched_by_a_failure() {
    // Covers: REQ-TOOL-0010
    let input = file("over.jpg", &gray());
    let output = file("over.dcm", b"old");
    let result = encapsulate(&[
        "--modality",
        "XC",
        "--",
        path_str(&input),
        path_str(&output),
    ]);
    assert_eq!(code(&result), Some(0), "{}", stderr(&result));
    assert_ne!(std::fs::read(&output).unwrap(), b"old");
    read(&output);

    let bad = file("over-bad.jpg", b"not a JPEG");
    let kept = file("over-kept.dcm", b"old");
    let result = encapsulate(&["--", path_str(&bad), path_str(&kept)]);
    assert_eq!(code(&result), Some(2));
    assert_eq!(std::fs::read(&kept).unwrap(), b"old", "left as it was");
}

#[test]
fn the_output_is_never_one_of_the_input_files() {
    // Covers: REQ-TOOL-0010
    let input = file("same.jpg", &gray());
    let result = encapsulate(&["--", path_str(&input), path_str(&input)]);
    assert_eq!(code(&result), Some(2), "{}", stderr(&result));
    assert_eq!(std::fs::read(&input).unwrap(), gray(), "not overwritten");
    let patient = patient_file("same-patient.dcm", "S-1", Some(STUDY));
    let before = std::fs::read(&patient).unwrap();
    let result = encapsulate(&[
        "--patient-study-of",
        path_str(&patient),
        "--",
        path_str(&input),
        path_str(&patient),
    ]);
    assert_eq!(code(&result), Some(2), "{}", stderr(&result));
    assert_eq!(std::fs::read(&patient).unwrap(), before);
}

#[test]
fn a_dash_is_a_file_name_and_double_dash_ends_the_options() {
    // Covers: REQ-TOOL-0010
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("encapsulate-dash");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("-"), gray()).unwrap();
    std::fs::write(directory.join("-in.jpg"), gray()).unwrap();
    let _ = std::fs::remove_file(directory.join("-out.dcm"));
    let result = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .current_dir(&directory)
        .args([
            "encapsulate",
            "--modality",
            "XC",
            "--",
            "-in.jpg",
            "-out.dcm",
        ])
        .output()
        .unwrap();
    assert_eq!(code(&result), Some(0), "{}", stderr(&result));
    read(&directory.join("-out.dcm"));
    let result = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .current_dir(&directory)
        .args(["encapsulate", "--modality", "XC", "--", "-", "-out.dcm"])
        .output()
        .unwrap();
    assert_eq!(code(&result), Some(0), "{}", stderr(&result));
    assert!(result.stdout.is_empty(), "nothing is written to stdout");
}

#[test]
fn help_goes_to_stdout() {
    // Covers: REQ-TOOL-0010
    for args in [vec!["encapsulate", "--help"], vec!["help", "encapsulate"]] {
        let result = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(code(&result), Some(0));
        let help = String::from_utf8_lossy(&result.stdout);
        assert!(help.starts_with("usage: dcmkit encapsulate"), "{help}");
        assert!(help.contains("shell history"), "the privacy note is there");
        assert!(result.stderr.is_empty());
    }
}

/// Where the conformance corpus cache is, if it is here.
fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    dir.is_dir().then_some(dir)
}

/// The JPEG codestream of the corpus file (`corpus/manifest.toml`) of this SHA-256, and the decoded
/// bytes of its frame as the file's own Photometric Interpretation reads it.
fn corpus_jpeg(sha256: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let path = corpus_dir()?.join(sha256);
    if !path.is_file() {
        return None;
    }
    let file = read(&path);
    let syntax = file.meta.transfer_syntax_uid()?.to_owned();
    let codecs = CodecRegistry::new();
    let decoded = ImageFrames::of(&file.dataset, &syntax, &codecs)
        .ok()?
        .get(0)
        .ok()?
        .data()
        .to_vec();
    Some((codestream(&file), decoded))
}

/// The decoded frame of the instance at `path`.
fn decoded(path: &Path) -> Vec<u8> {
    let file = read(path);
    let syntax = file.meta.transfer_syntax_uid().unwrap().to_owned();
    let codecs = CodecRegistry::new();
    ImageFrames::of(&file.dataset, &syntax, &codecs)
        .unwrap()
        .get(0)
        .unwrap()
        .data()
        .to_vec()
}

#[test]
fn real_jpeg_files_whose_colors_are_not_the_usual_are_made_right_by_photometric() {
    // Covers: REQ-TOOL-0010
    // The first has RGB samples in Baseline, which the usual reading takes as YCbCr; the second a
    // lossless image of YCbCr samples, which the usual reading takes as RGB.
    for (name, sha256, right, usual) in [
        (
            "corpus-rgb-in-baseline",
            "0c9a6d9fea4e4bef22daedd3ab1bfbabebeec18c3296c7e0c8ec3f6a9f42474b",
            "RGB",
            "YBR_FULL_422",
        ),
        (
            "corpus-ycc-in-lossless",
            "60eeb235fe980e8dc8310e280819659fb71656592c12c5fe1307233aea20adab",
            "YBR_FULL",
            "RGB",
        ),
    ] {
        let Some((jpeg, expected)) = corpus_jpeg(sha256) else {
            eprintln!("{name}: not in the corpus cache: run `cargo xtask corpus fetch`");
            continue;
        };
        let (path, result) = made(name, &jpeg, &["--modality", "OT", "--remove-metadata"]);
        assert_eq!(code(&result), Some(0), "{}", stderr(&result));
        assert!(
            stderr(&result).contains(&format!("{usual} is assumed")),
            "{name}: {}",
            stderr(&result)
        );
        let (fixed, result) = made(
            &format!("{name}-fixed"),
            &jpeg,
            &[
                "--photometric",
                right,
                "--modality",
                "OT",
                "--remove-metadata",
            ],
        );
        assert_eq!(code(&result), Some(0), "{}", stderr(&result));
        assert!(!stderr(&result).contains("assumed"), "{}", stderr(&result));
        assert_eq!(decoded(&fixed), expected, "{name}: the colors of the file");
        drop(path);
    }
}

/// `bytes` with the first `from` in it replaced by `to`, which is as long.
fn replaced(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = bytes
        .windows(from.len())
        .position(|window| window == from)
        .expect("what is replaced is there");
    let mut bytes = bytes.to_vec();
    bytes[at..at + to.len()].copy_from_slice(to);
    bytes
}

#[test]
fn the_remedy_for_assumed_colors_is_the_one_the_process_permits() {
    // Covers: REQ-TOOL-0010
    // A lossless image whose components are not named R, G and B: RGB is assumed, and YBR_FULL is
    // the other reading that PS3.5 Table 8.2.1-2 has for it.
    let lossless = jpeg(uids::JPEG_LOSSLESS_SV1, 3, "RGB");
    let unnamed = replaced(
        &lossless,
        &[82, 17, 0, 71, 17, 0, 66, 17, 0],
        &[1, 17, 0, 2, 17, 0, 3, 17, 0],
    );
    let unnamed = replaced(&unnamed, &[3, 82, 0, 71, 0, 66, 0], &[3, 1, 0, 2, 0, 3, 0]);
    let (file, stderr, _) = made_ok("assumed-lossless", &unnamed, &["--modality", "XC"]);
    assert_eq!(text(&file, tags::PHOTOMETRIC_INTERPRETATION), "RGB");
    assert!(
        stderr.contains("RGB is assumed") && stderr.contains("--photometric YBR_FULL if they are"),
        "{stderr}"
    );
    let (file, stderr, path) = made_ok(
        "assumed-lossless-fixed",
        &unnamed,
        &["--modality", "XC", "--photometric", "YBR_FULL"],
    );
    assert_eq!(text(&file, tags::PHOTOMETRIC_INTERPRETATION), "YBR_FULL");
    assert!(!stderr.contains("assumed"), "{stderr}");
    validates(&path);
    // YBR_FULL_422 is not one that a lossless image can have: refused, naming what can be.
    let message = refused(
        "assumed-lossless-422",
        &unnamed,
        &["--modality", "XC", "--photometric", "YBR_FULL_422"],
        2,
    );
    assert!(message.contains("YBR_FULL or RGB"), "{message}");
}
