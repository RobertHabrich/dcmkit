//! The `dcmkit validate` command: the text and JSON outputs, the exit status, files that cannot
//! be read, `--max-findings`, `--private-dictionary`, `--no-in-band-private-dictionary`,
//! `--header-only`, and usage errors.
//!
//! The reports themselves are the library's (`dcmkit::validate`, tested there); these tests check
//! that the command prints them as it promises.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, write_file};
use serde_json::Value;

/// Runs the built `dcmkit validate` with `args`.
fn validate(args: &[&OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("validate")
        .args(args)
        .output()
        .expect("runs dcmkit validate")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Writes `dataset` as a Part-10 file in Explicit VR Little Endian to `name` in the tests'
/// scratch directory.
fn part10(name: &str, dataset: Dataset<'static>) -> PathBuf {
    let file = DicomFile::new(FileMeta::default(), dataset);
    let bytes = write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::new(),
    )
    .expect("writes the fixture")
    .bytes;
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

/// Sets `tag` to the string `value`.
fn set(dataset: &mut Dataset<'static>, tag: Tag, value: &str) {
    dataset.set_str(tag, value).expect("a valid value");
}

/// An Encapsulated PDF instance (PS3.3 §A.45.1) with every attribute of Type 1 and 2 of its
/// mandatory modules that applies: Patient (§C.7.1.1), General Study (§C.7.2.1), Encapsulated
/// Document Series (§C.24.1), General Equipment (§C.7.5.1), SC Equipment (§C.8.6.1),
/// Encapsulated Document (§C.24.2) and SOP Common (§C.12.1). Its conditional attributes are
/// left out, which the validator reports for information only.
fn valid_pdf() -> Dataset<'static> {
    let mut dataset = Dataset::new();
    for (tag, value) in [
        (tags::SOP_CLASS_UID, uids::ENCAPSULATED_PDF_STORAGE),
        (tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.2.1"),
        (tags::PATIENT_NAME, "DOE^JANE"),
        (tags::PATIENT_ID, "ID42"),
        (tags::PATIENT_BIRTH_DATE, "19700101"),
        (tags::PATIENT_SEX, "F"),
        (tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.2.2"),
        (tags::STUDY_DATE, "20261208"),
        (tags::STUDY_TIME, "120000"),
        (tags::REFERRING_PHYSICIAN_NAME, ""),
        (tags::STUDY_ID, "S1"),
        (tags::ACCESSION_NUMBER, ""),
        (tags::MODALITY, "DOC"),
        (tags::SERIES_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.2.3"),
        (tags::SERIES_NUMBER, "1"),
        (tags::MANUFACTURER, ""),
        (tags::CONVERSION_TYPE, "WSD"),
        (tags::INSTANCE_NUMBER, "1"),
        (tags::CONTENT_DATE, "20261208"),
        (tags::CONTENT_TIME, "120000"),
        (tags::ACQUISITION_DATE_TIME, ""),
        (tags::BURNED_IN_ANNOTATION, "NO"),
        (tags::DOCUMENT_TITLE, "REPORT"),
        (tags::MIME_TYPE_OF_ENCAPSULATED_DOCUMENT, "application/pdf"),
    ] {
        set(&mut dataset, tag, value);
    }
    dataset.insert(DataElement::sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        Vec::new(),
    ));
    dataset.insert(DataElement::bytes(
        tags::ENCAPSULATED_DOCUMENT,
        Vr::Ob,
        &b"%PDF-1.4\n%%EOF\n"[..],
    ));
    dataset
}

/// A CT image data set with its SOP Class and Instance UIDs and nothing else: a Type 1 Study
/// Instance UID (0020,000D) absent among its errors.
fn bare_ct() -> Dataset<'static> {
    let mut dataset = Dataset::new();
    set(&mut dataset, tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE);
    set(
        &mut dataset,
        tags::SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.2.4",
    );
    dataset
}

/// The severities of the findings of a report `report` of the JSON output.
fn severities(report: &Value) -> Vec<&str> {
    report["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|finding| finding["severity"].as_str().expect("a severity"))
        .collect()
}

#[test]
fn a_file_without_errors_exits_with_0() {
    // Covers: REQ-TOOL-0004
    let path = part10("dcmkit-validate-cli-valid.dcm", valid_pdf());
    let output = validate(&[path.as_os_str()]);
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{stdout}{output:?}");
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.first().copied(),
        Some(format!("{}: Encapsulated PDF IOD (PS3.3 §A.45.1)", path.display()).as_str())
    );
    assert!(!stdout.contains(" error "), "{stdout}");
    let summary = lines.last().expect("a summary");
    assert!(summary.starts_with("0 errors, "), "{summary}");
}

#[test]
fn an_error_finding_exits_with_1_and_is_listed() {
    // Covers: REQ-TOOL-0004
    let path = part10("dcmkit-validate-cli-ct.dcm", bare_ct());
    let output = validate(&[path.as_os_str()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = text(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[0],
        format!("{}: CT Image IOD (PS3.3 §A.3)", path.display())
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("  V0101 error (0020,000D): ")),
        "{stdout}"
    );
    // The summary counts the findings listed, a line each between header and summary.
    let summary = lines.last().expect("a summary");
    let counts: Vec<usize> = summary
        .split(", ")
        .map(|part| {
            part.split(' ')
                .next()
                .and_then(|n| n.parse().ok())
                .expect("a count")
        })
        .collect();
    assert_eq!(counts.len(), 3, "{summary}");
    assert_eq!(counts.iter().sum::<usize>(), lines.len() - 2, "{stdout}");
    let errors = lines.iter().filter(|line| line.contains(" error ")).count();
    assert_eq!(counts[0], errors, "{stdout}");
    assert!(summary.ends_with(" info"), "{summary}");
}

#[test]
fn a_file_without_an_iod_says_so() {
    // Covers: REQ-TOOL-0004
    // A SOP Class of no IOD is a warning, V0002, and no error: exit status 0.
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        "1.2.826.0.1.3680043.9.9999.77",
    );
    set(
        &mut dataset,
        tags::SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.2.5",
    );
    let path = part10("dcmkit-validate-cli-private.dcm", dataset);
    let output = validate(&[path.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = text(&output.stdout);
    let header = format!("{}: no IOD to validate against", path.display());
    let finding = format!(
        "  V0002 warning (0008,0016): SOP Class UID (0008,0016) 1.2.826.0.1.3680043.9.9999.77 \
         is no SOP Class of the standard: no IOD of PS3.3 {} to validate against",
        dcmkit::dictionary::EDITION
    );
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            header.as_str(),
            finding.as_str(),
            "0 errors, 1 warning, 0 info"
        ]
    );
}

#[test]
fn a_dicomdir_is_validated_against_the_basic_directory_iod() {
    // Covers: REQ-TOOL-0004, REQ-VAL-0002
    // A DICOMDIR's data set has no SOP Class UID (0008,0016) (PS3.3 Annex F): the IOD comes from
    // the Media Storage SOP Class UID (0002,0002) of the File Meta Information (PS3.10 §7.1).
    let mut meta = Dataset::new();
    set(
        &mut meta,
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        uids::MEDIA_STORAGE_DIRECTORY_STORAGE,
    );
    set(
        &mut meta,
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.2.6",
    );
    let mut dataset = Dataset::new();
    set(&mut dataset, tags::FILE_SET_ID, "SET");
    let file = DicomFile::new(FileMeta::new(meta), dataset);
    let bytes = write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::new(),
    )
    .expect("writes the fixture")
    .bytes;
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-validate-cli-dicomdir");
    std::fs::write(&path, bytes).expect("writes the fixture");

    let output = validate(&[path.as_os_str()]);
    let stdout = text(&output.stdout);
    assert_eq!(
        stdout.lines().next(),
        Some(format!("{}: Basic Directory IOD (PS3.3 §F.3)", path.display()).as_str()),
        "{stdout}"
    );
    assert!(!stdout.contains("V0001"), "{stdout}");

    let output = validate(&[OsStr::new("--format=json"), path.as_os_str()]);
    let json: Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(json[0]["report"]["iod"]["name"], "Basic Directory IOD");
}

#[test]
fn json_prints_one_array_with_an_entry_per_file() {
    // Covers: REQ-TOOL-0004
    let valid = part10("dcmkit-validate-cli-json-valid.dcm", valid_pdf());
    let ct = part10("dcmkit-validate-cli-json-ct.dcm", bare_ct());
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-validate-cli-none.dcm");
    let output = validate(&[
        "--format".as_ref(),
        "json".as_ref(),
        valid.as_os_str(),
        missing.as_os_str(),
        ct.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let json: Value = serde_json::from_str(&stdout).expect("JSON");
    let entries = json.as_array().expect("an array");
    assert_eq!(entries.len(), 3);

    assert_eq!(entries[0]["file"], valid.to_string_lossy().as_ref());
    let report = &entries[0]["report"];
    assert_eq!(report["iod"]["name"], "Encapsulated PDF IOD");
    assert_eq!(report["iod"]["section"], "A.45.1");
    assert!(!severities(report).contains(&"error"), "{report}");
    assert_eq!(entries[0].as_object().map(serde_json::Map::len), Some(2));

    assert_eq!(entries[1]["file"], missing.to_string_lossy().as_ref());
    let error = entries[1]["error"].as_str().expect("an error");
    assert!(error.starts_with("cannot read: "), "{error}");
    assert_eq!(entries[1].as_object().map(serde_json::Map::len), Some(2));

    assert_eq!(entries[2]["file"], ct.to_string_lossy().as_ref());
    let report = &entries[2]["report"];
    assert_eq!(report["iod"]["name"], "CT Image IOD");
    assert!(severities(report).contains(&"error"), "{report}");
    // The report is the library's JSON, as it is.
    let library = dcmkit::validate::validate(&bare_ct()).to_json();
    let library: Value = serde_json::from_str(&library).expect("JSON");
    assert_eq!(report, &library);
}

#[test]
fn json_is_an_array_for_one_file_too() {
    // Covers: REQ-TOOL-0004
    let path = part10("dcmkit-validate-cli-json-one.dcm", valid_pdf());
    let output = validate(&["--format=json".as_ref(), path.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json: Value = serde_json::from_str(&text(&output.stdout)).expect("JSON");
    assert_eq!(json.as_array().map(Vec::len), Some(1), "{json}");
}

#[test]
fn json_escapes_the_path() {
    // Covers: REQ-TOOL-0004
    // A path with a quote cannot be created on Windows; a backslash is its separator there.
    let name = if cfg!(windows) {
        "dcmkit-validate-cli-'odd' name.dcm"
    } else {
        "dcmkit-validate-cli-\"odd\"\\name.dcm"
    };
    let path = part10(name, valid_pdf());
    let output = validate(&["--format".as_ref(), "json".as_ref(), path.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json: Value = serde_json::from_str(&text(&output.stdout)).expect("JSON");
    assert_eq!(json[0]["file"], path.to_string_lossy().as_ref());
}

#[test]
fn an_unreadable_file_is_reported_and_the_others_still_validated() {
    // Covers: REQ-TOOL-0004
    let valid = part10("dcmkit-validate-cli-text-valid.dcm", valid_pdf());
    let missing =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-validate-cli-missing.dcm");
    let garbage = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-validate-cli-junk.dcm");
    // A Part-10 header whose File Meta Information is cut short.
    let mut bytes = vec![0; 128];
    bytes.extend_from_slice(b"DICM\x02\x00\x00\x00UL\x04\x00");
    std::fs::write(&garbage, bytes).expect("writes the fixture");

    let output = validate(&[
        missing.as_os_str(),
        valid.as_os_str(),
        garbage.as_os_str(),
        valid.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = text(&output.stderr);
    let errors: Vec<&str> = stderr.lines().collect();
    assert_eq!(errors.len(), 2, "{stderr}");
    assert!(
        errors[0].starts_with(&format!("{}: error: cannot read: ", missing.display())),
        "{stderr}"
    );
    assert!(
        errors[1].starts_with(&format!("{}: error: ", garbage.display())),
        "{stderr}"
    );

    // Both readable files reported, separated by one blank line, and no blank line first.
    let stdout = text(&output.stdout);
    let header = format!("{}: Encapsulated PDF IOD (PS3.3 §A.45.1)", valid.display());
    assert!(stdout.starts_with(&header), "{stdout}");
    let reports: Vec<&str> = stdout.split("\n\n").collect();
    assert_eq!(reports.len(), 2, "{stdout}");
    assert_eq!(reports[0].to_owned() + "\n", reports[1], "{stdout}");
}

#[test]
fn read_warnings_go_to_stderr_after_the_path() {
    // Covers: REQ-TOOL-0004
    // A bare Implicit VR Little Endian data set whose Patient's Name has an odd length, which
    // PS3.5 §7.1.1 forbids and lenient reading accepts.
    let mut bytes = vec![0x10, 0x00, 0x10, 0x00, 7, 0, 0, 0];
    bytes.extend_from_slice(b"DOE^JON");
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-validate-cli-odd.dcm");
    std::fs::write(&path, bytes).expect("writes the fixture");
    let output = validate(&[path.as_os_str()]);
    // No SOP Class UID: V0001, an error.
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        text(&output.stderr).trim_end(),
        format!(
            "{}: warning: (0010,0010) at byte offset 0: odd value length 7 (PS3.5 §7.1.1)",
            path.display()
        )
    );
    let stdout = text(&output.stdout);
    assert!(stdout.contains("  V0001 error (0008,0016): "), "{stdout}");
}

#[test]
fn max_findings_cuts_each_report_short() {
    // Covers: REQ-TOOL-0004
    let path = part10("dcmkit-validate-cli-max.dcm", bare_ct());
    let all = validate(&["--format=json".as_ref(), path.as_os_str()]);
    let all: Value = serde_json::from_str(&text(&all.stdout)).expect("JSON");
    let all = all[0]["report"]["findings"]
        .as_array()
        .expect("findings")
        .len();
    assert!(all > 3, "{all}");

    let output = validate(&[
        "--max-findings".as_ref(),
        "2".as_ref(),
        "--format".as_ref(),
        "json".as_ref(),
        path.as_os_str(),
        path.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let json: Value = serde_json::from_str(&text(&output.stdout)).expect("JSON");
    for entry in json.as_array().expect("an array") {
        let findings = entry["report"]["findings"].as_array().expect("findings");
        assert_eq!(findings.len(), 3, "{entry}");
        assert_eq!(findings[2]["rule"], "V0003");
        assert_eq!(findings[2]["message"], "report truncated after 2 findings");
    }

    let output = validate(&["--max-findings=1".as_ref(), path.as_os_str()]);
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("\n  V0003 warning: report truncated after 1 findings\n"),
        "{stdout}"
    );
}

#[test]
fn header_only_reads_up_to_pixel_data_and_does_not_judge_it() {
    // Covers: REQ-TOOL-0004
    // A CT image without Pixel Data (7FE0,0010), which the Image Pixel Module requires, and with
    // a Pixel Padding Range Limit (0028,0121), beside which Pixel Padding Value (0028,0120) is
    // required if Pixel Data is present (PS3.3 §C.7.5.1).
    let mut dataset = bare_ct();
    dataset.insert(DataElement::bytes(
        tags::PIXEL_PADDING_RANGE_LIMIT,
        Vr::Us,
        vec![0, 0],
    ));
    let header = part10("dcmkit-validate-cli-header.dcm", dataset.clone());
    let pixel_data = "\n  V0101 error (7FE0,0010): ";
    let whole = text(&validate(&[header.as_os_str()]).stdout);
    assert!(whole.contains(pixel_data), "{whole}");
    let padding = "\n  V0104 info (0028,0120): ";
    assert!(!whole.contains(padding), "{whole}");
    let read = validate(&["--header-only".as_ref(), header.as_os_str()]);
    let stdout = text(&read.stdout);
    // No finding is about it; a condition that tests it is not known.
    assert!(
        stdout
            .lines()
            .all(|line| line.split_whitespace().nth(2) != Some("(7FE0,0010):")),
        "{stdout}"
    );
    assert!(stdout.contains(padding), "{stdout}");
    // The rest of the header is judged as before: Study Instance UID (0020,000D) is absent.
    assert_eq!(read.status.code(), Some(1), "{read:?}");
    assert!(stdout.contains("\n  V0101 error (0020,000D): "), "{stdout}");

    // A file with Pixel Data and an element after it: neither is read, nor reported.
    dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0, 0]));
    dataset.insert(DataElement::bytes(
        tags::DATA_SET_TRAILING_PADDING,
        Vr::Ob,
        vec![0, 0],
    ));
    let image = part10("dcmkit-validate-cli-header-image.dcm", dataset);
    let output = validate(&[
        "--format=json".as_ref(),
        "--header-only".as_ref(),
        image.as_os_str(),
    ]);
    let json: Value = serde_json::from_str(&text(&output.stdout)).expect("JSON");
    let findings = json[0]["report"]["findings"].as_array().expect("findings");
    assert!(
        findings
            .iter()
            .all(|f| !f["path"].as_str().unwrap_or_default().starts_with("(7FE0,")),
        "{json}"
    );
    // Its header is the file without Pixel Data, and reported as that is.
    let image_text = text(&validate(&["--header-only".as_ref(), image.as_os_str()]).stdout);
    assert_eq!(
        image_text.replace(&image.display().to_string(), &header.display().to_string()),
        stdout
    );
}

#[test]
fn header_only_is_a_flag_the_help_lists() {
    // Covers: REQ-TOOL-0004
    let output = validate(&["--header-only=yes".as_ref(), "x.dcm".as_ref()]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = text(&output.stderr);
    assert!(
        stderr.starts_with("dcmkit validate: unknown option --header-only=yes\n"),
        "{stderr}"
    );
    let help = text(&validate(&["--help".as_ref()]).stdout);
    assert!(help.contains("[--header-only] [--] <file>..."), "{help}");
    assert!(help.contains("\n  --header-only "), "{help}");
}

#[test]
fn usage_errors_exit_with_status_2() {
    // Covers: REQ-TOOL-0004
    let usage = "usage: dcmkit validate [--format text|json] [--max-findings N]\n                      \
                 [--private-dictionary FILE]... [--no-in-band-private-dictionary]\n                      \
                 [--header-only] [--] <file>...";
    for (args, message) in [
        (&[][..], "dcmkit validate: no file given\n"),
        (&["--format", "json"], "dcmkit validate: no file given\n"),
        (
            &["--frobnicate", "x.dcm"],
            "dcmkit validate: unknown option --frobnicate\n",
        ),
        (
            &["--format"],
            "dcmkit validate: --format needs text or json\n",
        ),
        (
            &["--format", "xml", "x.dcm"],
            "dcmkit validate: unknown format xml\n",
        ),
        (
            &["--format=yaml", "x.dcm"],
            "dcmkit validate: unknown format yaml\n",
        ),
        (
            &["--max-findings", "0", "x.dcm"],
            "dcmkit validate: --max-findings needs a positive integer, not \"0\"\n",
        ),
        (
            &["--max-findings=-3", "x.dcm"],
            "dcmkit validate: --max-findings needs a positive integer, not \"-3\"\n",
        ),
        (
            &["--max-findings", "many", "x.dcm"],
            "dcmkit validate: --max-findings needs a positive integer, not \"many\"\n",
        ),
        (
            &["x.dcm", "--max-findings"],
            "dcmkit validate: --max-findings needs a positive integer\n",
        ),
        (
            &["x.dcm", "--private-dictionary"],
            "dcmkit validate: --private-dictionary needs a file\n",
        ),
        (
            &["--private-dictionary=", "x.dcm"],
            "dcmkit validate: --private-dictionary needs a file\n",
        ),
        (
            &["--private-dictionary", "", "x.dcm"],
            "dcmkit validate: --private-dictionary needs a file\n",
        ),
        (
            &["--private-dictionaries=a.dic", "x.dcm"],
            "dcmkit validate: unknown option --private-dictionaries=a.dic\n",
        ),
        // Unknown options and usage errors are found before any dictionary or file is read.
        (
            &[
                "--private-dictionary",
                "missing.dic",
                "--frobnicate",
                "x.dcm",
            ],
            "dcmkit validate: unknown option --frobnicate\n",
        ),
        (
            &["--private-dictionary", "missing.dic"],
            "dcmkit validate: no file given\n",
        ),
        (
            &["--no-in-band-private-dictionary=yes", "x.dcm"],
            "dcmkit validate: unknown option --no-in-band-private-dictionary=yes\n",
        ),
        (
            &["--iod", "x.dcm"],
            "dcmkit validate: unknown option --iod\n",
        ),
        (
            &["--strict", "x.dcm"],
            "dcmkit validate: unknown option --strict\n",
        ),
    ] {
        let args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        let output = validate(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.starts_with(message), "{args:?}: {stderr}");
        assert!(stderr.contains(usage), "{args:?}: {stderr}");
    }

    let help = validate(&["--help".as_ref()]);
    assert_eq!(help.status.code(), Some(0));
    let stdout = text(&help.stdout);
    assert!(stdout.starts_with(usage), "{stdout}");
    assert!(stdout.contains("--format json"), "{stdout}");
    assert!(stdout.contains("--max-findings N"), "{stdout}");
    assert!(stdout.contains("Exit status"), "{stdout}");
    assert!(stdout.contains("--private-dictionary FILE"), "{stdout}");
    assert!(
        stdout.contains("--no-in-band-private-dictionary\n"),
        "{stdout}"
    );
}

/// Writes `text`, a private dictionary in DCMTK's format, to `name` in the tests' scratch
/// directory.
fn dictionary(name: &str, text: &[u8]) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, text).expect("writes the fixture");
    path
}

/// The private dictionary of the made-up creator `ACME 1.0`: offset 01 of group 0009 is US with
/// VM 1, offset 02 LO with VM 1; and a public entry, which is skipped.
const ACME: &[u8] = b"# A made-up vendor\r\n\
    (0009,\"ACME 1.0\",01)\tUS\tAcmeCount\t1\tPrivateTag\r\n\
    (0009,\"ACME 1.0\",02)\tLO\tAcmeName\t1\tPrivateTag\r\n\
    (0008,0020)\tDA\tStudyDate\t1\tDICOM\r\n";

/// [`valid_pdf`] with a block of group 0009 reserved by `ACME 1.0`, in which (0009,1001) is SS
/// and (0009,1002) has two values: both wrong by [`ACME`].
fn pdf_with_private_elements() -> Dataset<'static> {
    let mut dataset = valid_pdf();
    dataset.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        &b"ACME 1.0"[..],
    ));
    dataset.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1001),
        Vr::Ss,
        &[1, 0][..],
    ));
    dataset.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1002),
        Vr::Lo,
        &b"A\\B "[..],
    ));
    dataset
}

#[test]
fn a_private_dictionary_checks_the_private_elements_it_describes() {
    // Covers: REQ-TOOL-0009
    let path = part10(
        "dcmkit-validate-cli-private-dictionary.dcm",
        pdf_with_private_elements(),
    );
    let acme = dictionary("dcmkit-validate-cli-acme.dic", ACME);

    let without = validate(&[path.as_os_str()]);
    assert_eq!(without.status.code(), Some(0), "{without:?}");
    let stdout = text(&without.stdout);
    assert!(!stdout.contains("(0009,"), "{stdout}");

    let with = validate(&[
        "--private-dictionary".as_ref(),
        acme.as_os_str(),
        path.as_os_str(),
    ]);
    // A mismatch against a given dictionary is a warning (V0209, ADR 0005): exit status 0.
    assert_eq!(with.status.code(), Some(0), "{with:?}");
    assert!(with.stderr.is_empty(), "{}", text(&with.stderr));
    let stdout = text(&with.stdout);
    assert!(
        stdout.contains("\n  V0209 warning (0009,1001): "),
        "{stdout}"
    );
    assert!(
        stdout.contains("\n  V0209 warning (0009,1002): "),
        "{stdout}"
    );
    assert!(stdout.contains("AcmeCount"), "{stdout}");
}

#[test]
fn private_dictionaries_are_merged_in_order_the_later_winning() {
    // Covers: REQ-TOOL-0009
    let path = part10(
        "dcmkit-validate-cli-private-merged.dcm",
        pdf_with_private_elements(),
    );
    let acme = dictionary("dcmkit-validate-cli-acme-merged.dic", ACME);
    let fix = dictionary(
        "dcmkit-validate-cli-acme-fix.dic",
        b"(0009,\"ACME 1.0\",01)\tSS\tAcmeCount\t1\tPrivateTag\n",
    );
    let acme_option = format!("--private-dictionary={}", acme.display());
    let fix_option = format!("--private-dictionary={}", fix.display());

    let output = validate(&[
        acme_option.as_ref(),
        "--format".as_ref(),
        "json".as_ref(),
        "--private-dictionary".as_ref(),
        fix.as_os_str(),
        path.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json: Value = serde_json::from_str(&text(&output.stdout)).expect("JSON");
    let private: Vec<(&str, &str)> = json[0]["report"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|finding| {
            finding["path"]
                .as_str()
                .is_some_and(|path| path.starts_with("(0009,"))
        })
        .map(|finding| {
            (
                finding["rule"].as_str().expect("a rule"),
                finding["path"].as_str().expect("a path"),
            )
        })
        .collect();
    assert_eq!(private, [("V0209", "(0009,1002)")]);

    // In the other order, the SS of the first file loses to the US of the second.
    let output = validate(&[fix_option.as_ref(), acme_option.as_ref(), path.as_os_str()]);
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("\n  V0209 warning (0009,1001): "),
        "{stdout}"
    );
}

#[test]
fn a_private_dictionary_that_cannot_be_read_is_an_error_naming_it() {
    // Covers: REQ-TOOL-0009
    let path = part10("dcmkit-validate-cli-private-bad.dcm", valid_pdf());
    let acme = dictionary("dcmkit-validate-cli-acme-ok.dic", ACME);
    let malformed = dictionary(
        "dcmkit-validate-cli-malformed.dic",
        b"# fine\n(0009,\"ACME 1.0\",01)\tUS\tAcmeCount\t1\n\
          (0009,\"ACME 1.0\",02)\tQQ\tAcmeName\t1\n",
    );
    let not_utf8 = dictionary(
        "dcmkit-validate-cli-latin1.dic",
        b"#\n#\n(0009,\"ACME \xe9\",01)\tUS\tAcmeCount\t1\n",
    );
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-validate-cli-none.dic");
    for (dictionary, message) in [
        (
            &malformed,
            format!(
                "dcmkit validate: private dictionary {}: line 3: unknown VR \"QQ\"\n",
                malformed.display()
            ),
        ),
        (
            &not_utf8,
            format!(
                "dcmkit validate: private dictionary {}: line 3: not UTF-8 text\n",
                not_utf8.display()
            ),
        ),
        (
            &missing,
            format!(
                "dcmkit validate: private dictionary {}: cannot read: ",
                missing.display()
            ),
        ),
    ] {
        // A good dictionary before the bad one: the error is the bad one's.
        let output = validate(&[
            "--private-dictionary".as_ref(),
            acme.as_os_str(),
            "--private-dictionary".as_ref(),
            dictionary.as_os_str(),
            path.as_os_str(),
        ]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.starts_with(&message), "{stderr}");
        assert!(!stderr.contains("usage:"), "{stderr}");
    }
}

/// [`valid_pdf`] with a Private Data Element Characteristics Sequence (0008,0300) that says
/// (0009,xx01) of `ACME 1.0` is US with VM 1, and holds a definition with an unknown VR; and a
/// block of group 0009 reserved by `ACME 1.0` in which (0009,1001) is SS.
fn pdf_describing_its_private_elements() -> Dataset<'static> {
    let definition = |vr: &str| {
        let mut item = Dataset::new();
        item.set_u16s(tags::PRIVATE_DATA_ELEMENT, &[0x01])
            .expect("a valid value");
        item.set_u32s(tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY, &[1])
            .expect("a valid value");
        item.insert(DataElement::bytes(
            tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION,
            Vr::Cs,
            vr.as_bytes().to_vec(),
        ));
        set(&mut item, tags::PRIVATE_DATA_ELEMENT_KEYWORD, "AcmeCount");
        set(&mut item, tags::PRIVATE_DATA_ELEMENT_NAME, "Acme Count");
        item
    };
    let mut block = Dataset::new();
    block
        .set_u16s(tags::PRIVATE_GROUP_REFERENCE, &[0x0009])
        .expect("a valid value");
    set(&mut block, tags::PRIVATE_CREATOR_REFERENCE, "ACME 1.0");
    // Type 1 in the item (PS3.3 Table C.12-1).
    set(
        &mut block,
        tags::BLOCK_IDENTIFYING_INFORMATION_STATUS,
        "SAFE",
    );
    block
        .set_sequence(
            tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE,
            vec![definition("US"), definition("QQ")],
        )
        .expect("a sequence");
    let mut dataset = valid_pdf();
    dataset
        .set_sequence(
            tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
            vec![block],
        )
        .expect("a sequence");
    dataset.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        &b"ACME 1.0"[..],
    ));
    dataset.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1001),
        Vr::Ss,
        &[1, 0][..],
    ));
    dataset
}

#[test]
fn a_files_own_private_definitions_are_read_unless_turned_off() {
    // Covers: REQ-TOOL-0004, REQ-VAL-0004
    let path = part10(
        "dcmkit-validate-cli-in-band.dcm",
        pdf_describing_its_private_elements(),
    );

    let with = validate(&[path.as_os_str()]);
    assert_eq!(with.status.code(), Some(1), "{with:?}");
    let stdout = text(&with.stdout);
    assert!(
        stdout.contains("\n  V0206 error (0008,0300)[0].(0008,0310)[1].(0008,030A): "),
        "{stdout}"
    );
    assert!(stdout.contains("\n  V0201 error (0009,1001): "), "{stdout}");

    // A --private-dictionary entry wins over the file's own.
    let fix = dictionary(
        "dcmkit-validate-cli-in-band-fix.dic",
        b"(0009,\"ACME 1.0\",01)\tSS\tAcmeCount\t1\tPrivateTag\n",
    );
    let given = validate(&[
        "--private-dictionary".as_ref(),
        fix.as_os_str(),
        path.as_os_str(),
    ]);
    let stdout = text(&given.stdout);
    assert!(!stdout.contains("V0201"), "{stdout}");
    assert!(!stdout.contains("V0209"), "{stdout}");
    assert!(stdout.contains("V0206"), "{stdout}");

    let without = validate(&["--no-in-band-private-dictionary".as_ref(), path.as_os_str()]);
    assert_eq!(without.status.code(), Some(0), "{without:?}");
    let stdout = text(&without.stdout);
    assert!(!stdout.contains("V0206"), "{stdout}");
    assert!(!stdout.contains("(0009,"), "{stdout}");

    // Turned off, a --private-dictionary still applies: ACME says (0009,xx01) is US.
    let acme = dictionary("dcmkit-validate-cli-in-band-acme.dic", ACME);
    let only_given = validate(&[
        "--no-in-band-private-dictionary".as_ref(),
        "--private-dictionary".as_ref(),
        acme.as_os_str(),
        path.as_os_str(),
    ]);
    assert_eq!(only_given.status.code(), Some(0), "{only_given:?}");
    let stdout = text(&only_given.stdout);
    assert!(
        stdout.contains("\n  V0209 warning (0009,1001): "),
        "{stdout}"
    );
    assert!(
        stdout.contains("the given private dictionary gives US"),
        "{stdout}"
    );
    assert!(!stdout.contains("V0206"), "{stdout}");
}

/// Runs `dcmkit validate` on `args` with stdout piped and the read end dropped at once. The
/// output of the tests below is larger than a pipe holds (checked by
/// `validate_output_fills_a_pipe`), so the child writes to a pipe nobody reads.
fn validate_with_closed_stdout(args: &[&OsStr]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("validate")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawns dcmkit validate");
    drop(child.stdout.take());
    child.wait_with_output().expect("waits for dcmkit validate")
}

/// `count` times `path`, as arguments (the same file validated again and again).
fn repeated(path: &std::path::Path, count: usize) -> Vec<&OsStr> {
    vec![path.as_os_str(); count]
}

#[test]
fn validate_output_fills_a_pipe() {
    for (name, dataset) in [
        ("dcmkit-validate-cli-pipe-ok.dcm", valid_pdf()),
        ("dcmkit-validate-cli-pipe-bad.dcm", bare_ct()),
    ] {
        let path = part10(name, dataset);
        let output = validate(&repeated(&path, 200));
        assert!(output.stdout.len() > 128 * 1024, "{}", output.stdout.len());
    }
}

#[test]
fn a_closed_stdout_leaves_the_status_of_a_clean_run_at_0_without_a_word() {
    // Covers: REQ-TOOL-0004
    let path = part10("dcmkit-validate-cli-closed-ok.dcm", valid_pdf());
    for format in ["text", "json"] {
        let mut args = vec![OsStr::new("--format"), OsStr::new(format)];
        args.extend(repeated(&path, 200));
        let output = validate_with_closed_stdout(&args);
        assert_eq!(output.status.code(), Some(0), "{format}: {output:?}");
        assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    }
}

#[test]
fn a_closed_stdout_does_not_hide_an_error_finding() {
    // Covers: REQ-TOOL-0004
    let path = part10("dcmkit-validate-cli-closed-bad.dcm", bare_ct());
    for format in ["text", "json"] {
        let mut args = vec![OsStr::new("--format"), OsStr::new(format)];
        args.extend(repeated(&path, 200));
        let output = validate_with_closed_stdout(&args);
        assert_eq!(output.status.code(), Some(1), "{format}: {output:?}");
        assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    }
}

#[test]
fn a_closed_stdout_does_not_hide_an_unreadable_file() {
    // Covers: REQ-TOOL-0004
    let good = part10("dcmkit-validate-cli-closed-good.dcm", valid_pdf());
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-validate-cli-gone.dcm");
    for format in ["text", "json"] {
        let mut args = vec![OsStr::new("--format"), OsStr::new(format)];
        args.extend(repeated(&good, 100));
        // Last, so it is read after the pipe has closed: the files after the closed pipe are
        // validated still.
        args.push(missing.as_os_str());
        let output = validate_with_closed_stdout(&args);
        assert_eq!(output.status.code(), Some(1), "{format}: {output:?}");
        let stderr = text(&output.stderr);
        if format == "text" {
            // The diagnostic stays on stderr as before.
            assert!(
                stderr.contains("dcmkit-validate-cli-gone.dcm: error: cannot read"),
                "{stderr}"
            );
        }
        assert!(!stderr.contains("panicked"), "{stderr}");
    }
}

#[test]
fn a_photometric_interpretation_the_transfer_syntax_does_not_allow_is_an_error() {
    // Covers: REQ-VAL-0009
    let mut dataset = Dataset::new();
    set(&mut dataset, tags::SOP_CLASS_UID, uids::RAW_DATA_STORAGE);
    set(
        &mut dataset,
        tags::SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.850",
    );
    set(&mut dataset, tags::PHOTOMETRIC_INTERPRETATION, "YBR_RCT");
    dataset.insert(DataElement::bytes(
        tags::PIXEL_DATA,
        Vr::Ob,
        &[0, 0, 0, 0][..],
    ));
    let path = part10("validate-photometric.dcm", dataset);
    let expected = "\n  V0403 error (0028,0004): Photometric Interpretation (0028,0004) \"YBR_RCT\" \
                    is not allowed for native Pixel Data (Explicit VR Little Endian): PS3.5 §8.2 ";
    // The header says it as well as the file.
    for args in [
        vec![path.as_os_str()],
        vec![OsStr::new("--header-only"), path.as_os_str()],
    ] {
        let output = validate(&args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stdout = text(&output.stdout);
        assert!(stdout.contains(expected), "{stdout}");
    }
}
