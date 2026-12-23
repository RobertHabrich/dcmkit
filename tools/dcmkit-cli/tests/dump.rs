//! The `dcmkit dump` command: where warnings go, `--strict`, `--format`, `--raw`, `--lossless`, and
//! usage errors.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dcmkit::core::Tag;
use dcmkit::dictionary::tags;
use dcmkit::object::listing::Listing;
use dcmkit::parser::ReadOptions;

/// Runs the built `dcmkit dump` with `args`.
fn dump(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("dump")
        .args(args)
        .output()
        .expect("runs dcmkit dump")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A bare Implicit VR Little Endian data set whose Patient's Name has an odd length, which
/// PS3.5 §7.1.1 forbids and lenient reading accepts.
fn odd_length_file(name: &str) -> PathBuf {
    let mut bytes = vec![0x10, 0x00, 0x10, 0x00, 7, 0, 0, 0];
    bytes.extend_from_slice(b"DOE^JON");
    bytes.extend_from_slice(&[0x10, 0x00, 0x20, 0x00, 4, 0, 0, 0]);
    bytes.extend_from_slice(b"ID42");
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

#[test]
fn warnings_go_to_stderr_and_the_listing_to_stdout() {
    // Covers: REQ-TOOL-0002
    let path = odd_length_file("dcmkit-dump-cli-lenient.dcm");
    let output = dump(&[path.as_os_str()]);
    assert!(output.status.success(), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(stdout.contains("(0010,0010) PN PatientName"), "{stdout}");
    assert!(stdout.contains("[DOE^JON]"), "{stdout}");
    assert!(stdout.contains("(0010,0020) LO PatientID"), "{stdout}");
    assert!(!stdout.contains("warning"), "{stdout}");
    assert_eq!(
        text(&output.stderr).trim_end(),
        "dcmkit dump: warning: (0010,0010) at byte offset 0: odd value length 7 (PS3.5 §7.1.1)"
    );
}

#[test]
fn strict_fails_on_the_first_departure_and_lists_nothing() {
    // Covers: REQ-TOOL-0002
    let path = odd_length_file("dcmkit-dump-cli-strict.dcm");
    let output = dump(&["--strict".as_ref(), path.as_os_str()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
    assert_eq!(
        text(&output.stderr).trim_end(),
        "dcmkit dump: not conformant: (0010,0010) at byte offset 0: odd value length 7 (PS3.5 \
         §7.1.1)"
    );
}

#[test]
fn strict_lists_a_conformant_file() {
    // Covers: REQ-TOOL-0002
    let mut bytes = vec![0x10, 0x00, 0x10, 0x00, 8, 0, 0, 0];
    bytes.extend_from_slice(b"DOE^JOHN");
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-dump-cli-conformant.dcm");
    std::fs::write(&path, bytes).expect("writes the fixture");
    let output = dump(&[path.as_os_str(), "--strict".as_ref()]);
    assert!(output.status.success(), "{output:?}");
    assert!(text(&output.stdout).contains("[DOE^JOHN]"));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
}

#[test]
fn usage_errors_exit_with_status_2() {
    let none = dump(&[]);
    assert_eq!(none.status.code(), Some(2));
    assert!(text(&none.stderr).starts_with(
        "usage: dcmkit dump [--strict] [--raw] [--format text|json] [--lossless] [--] <file.dcm>"
    ));

    let unknown = dump(&["--frobnicate".as_ref(), "x.dcm".as_ref()]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(text(&unknown.stderr).starts_with("dcmkit dump: unknown option --frobnicate"));

    let two = dump(&["a.dcm".as_ref(), "b.dcm".as_ref()]);
    assert_eq!(two.status.code(), Some(2));

    let help = dump(&["--help".as_ref()]);
    assert!(help.status.success());
    assert!(text(&help.stdout).contains("--strict"));
    assert!(text(&help.stdout).contains("--format json"));
    assert!(text(&help.stdout).contains("--raw"));
    assert!(text(&help.stdout).contains("--lossless"));

    for args in [
        &["--format"][..],
        &["--format", "xml", "x.dcm"],
        &["--format=yaml", "x.dcm"],
    ] {
        let args: Vec<&std::ffi::OsStr> = args.iter().map(AsRef::as_ref).collect();
        let output = dump(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            text(&output.stderr).starts_with("dcmkit dump: "),
            "{args:?}"
        );
    }
}

#[test]
fn an_unreadable_file_exits_with_status_1() {
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-dump-cli-missing.dcm");
    let output = dump(&[missing.as_os_str()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).starts_with("dcmkit dump: cannot read"));
}

/// A bare Implicit VR Little Endian data set: Patient's Name, and a Slice Thickness that is no
/// Decimal String, which reading accepts and the DICOM JSON Model can carry only as a string.
fn not_a_number_file(name: &str) -> PathBuf {
    let mut bytes = vec![0x10, 0x00, 0x10, 0x00, 8, 0, 0, 0];
    bytes.extend_from_slice(b"DOE^JOHN");
    bytes.extend_from_slice(&[0x18, 0x00, 0x50, 0x00, 4, 0, 0, 0]);
    bytes.extend_from_slice(b"n/a ");
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

#[test]
fn format_json_prints_the_data_set_as_the_dicom_json_model() {
    // Covers: REQ-OBJ-0013, REQ-TOOL-0002
    let path = not_a_number_file("dcmkit-dump-cli-json.dcm");
    for format in [&["--format", "json"][..], &["--format=json"]] {
        let mut args: Vec<&std::ffi::OsStr> = format.iter().map(AsRef::as_ref).collect();
        args.push(path.as_os_str());
        let output = dump(&args);
        assert!(output.status.success(), "{output:?}");
        let stdout = text(&output.stdout);
        assert_eq!(
            stdout,
            "{\"00100010\":{\"vr\":\"PN\",\"Value\":[{\"Alphabetic\":\"DOE^JOHN\"}]},\
             \"00180050\":{\"vr\":\"DS\",\"Value\":[\"n/a\"]}}\n",
            "the data set alone, on one line"
        );
        let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
        assert_eq!(parsed["00180050"]["vr"], "DS");
        assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    }

    // The default is the listing, which `--format text` names.
    let listing = dump(&[path.as_os_str()]);
    let text_format = dump(&["--format".as_ref(), "text".as_ref(), path.as_os_str()]);
    assert_eq!(listing.stdout, text_format.stdout);
    assert!(text(&listing.stdout).starts_with("# File Meta Information"));
}

#[test]
fn format_json_strict_fails_on_a_value_the_model_cannot_carry() {
    // Covers: REQ-OBJ-0013, REQ-TOOL-0002
    let path = not_a_number_file("dcmkit-dump-cli-json-strict.dcm");
    let output = dump(&[
        "--strict".as_ref(),
        "--format".as_ref(),
        "json".as_ref(),
        path.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
    assert_eq!(
        text(&output.stderr).trim_end(),
        "dcmkit dump: cannot encode as DICOM JSON: (0018,0050) DS: value 0 is not a number: invalid \
         character at offset 0"
    );

    // Reading is strict too: the odd length fails first.
    let odd = odd_length_file("dcmkit-dump-cli-json-strict-odd.dcm");
    let output = dump(&[
        "--format=json".as_ref(),
        "--strict".as_ref(),
        odd.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(text(&output.stderr).starts_with("dcmkit dump: not conformant:"));

    // A conformant file passes.
    let ok = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-dump-cli-json-conformant.dcm");
    let mut bytes = vec![0x10, 0x00, 0x10, 0x00, 8, 0, 0, 0];
    bytes.extend_from_slice(b"DOE^JOHN");
    std::fs::write(&ok, bytes).expect("writes the fixture");
    let output = dump(&[
        "--format=json".as_ref(),
        "--strict".as_ref(),
        ok.as_os_str(),
    ]);
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn format_json_strict_names_the_item_a_failing_element_is_in() {
    // Covers: REQ-OBJ-0013, REQ-TOOL-0002
    // Implicit VR LE: Referenced Image Sequence, one item of undefined length holding a Slice
    // Thickness that is no Decimal String.
    let mut bytes = vec![0x08, 0x00, 0x40, 0x11, 0xFF, 0xFF, 0xFF, 0xFF];
    bytes.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF]);
    bytes.extend_from_slice(&[0x18, 0x00, 0x50, 0x00, 4, 0, 0, 0]);
    bytes.extend_from_slice(b"abc ");
    bytes.extend_from_slice(&[0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0]);
    bytes.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-dump-cli-json-nested.dcm");
    std::fs::write(&path, bytes).expect("writes the fixture");
    let output = dump(&[
        "--strict".as_ref(),
        "--format=json".as_ref(),
        path.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
    assert_eq!(
        text(&output.stderr).trim_end(),
        "dcmkit dump: cannot encode as DICOM JSON: (0008,1140)[0] > (0018,0050) DS: value 0 is not \
         a number: invalid character at offset 0"
    );
}

/// A bare Implicit VR Little Endian data set (PS3.5 §7.1.3) of `elements`, each a tag and its
/// value, written to the target's temporary directory as `name`.
fn implicit_le_file(name: &str, elements: &[(Tag, &[u8])]) -> PathBuf {
    let mut bytes = Vec::new();
    for &(tag, value) in elements {
        bytes.extend_from_slice(&tag.group.to_le_bytes());
        bytes.extend_from_slice(&tag.element.to_le_bytes());
        bytes.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(value);
    }
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

/// Specific Character Set `\ISO 2022 IR 87`, and the Patient's Name of PS3.5 Example H.3-1,
/// whose bytes hold escape sequences.
fn iso_2022_file(name: &str) -> PathBuf {
    implicit_le_file(
        name,
        &[
            (tags::SPECIFIC_CHARACTER_SET, b"\\ISO 2022 IR 87 "),
            (
                tags::PATIENT_NAME,
                b"Yamada^Tarou=\x1B$B;3ED\x1B(B^\x1B$BB@O:\x1B(B=\x1B$B$d$^$@\x1B(B^\x1B$B$?$m$&\x1B(B",
            ),
        ],
    )
}

/// Specific Character Set `ISO_IR 100` (Latin alphabet No. 1, PS3.3 §C.12.1.1.2), and an
/// Institution Name and Patient's Name with umlauts: bytes 0xE4 and 0xFC, which are no UTF-8.
fn latin1_file(name: &str) -> PathBuf {
    implicit_le_file(
        name,
        &[
            (tags::SPECIFIC_CHARACTER_SET, b"ISO_IR 100"),
            (tags::INSTITUTION_NAME, b"Universit\xE4tsklinik"),
            (tags::PATIENT_NAME, b"M\xFCller^Hanna"),
        ],
    )
}

/// The `Listing::undecoded` rendering of the file at `path`, read as `dcmkit dump` reads it.
fn undecoded_listing(path: &Path) -> String {
    let bytes = std::fs::read(path).expect("reads the fixture");
    let file = dcmkit::parser::read_file_with(&bytes, ReadOptions::new().with_allow_raw(true))
        .expect("parses the fixture");
    Listing::file(&file).undecoded().to_string()
}

#[test]
fn iso_2022_person_names_are_shown_decoded() {
    // Covers: REQ-OBJ-0008, REQ-TOOL-0002
    let path = iso_2022_file("dcmkit-dump-cli-iso-2022.dcm");
    let output = dump(&[path.as_os_str()]);
    assert!(output.status.success(), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("[Yamada^Tarou=山田^太郎=やまだ^たろう]"),
        "{stdout}"
    );
    let output = dump(&["--format=json".as_ref(), path.as_os_str()]);
    assert!(output.status.success(), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains(
            r#""Value":[{"Alphabetic":"Yamada^Tarou","Ideographic":"山田^太郎","Phonetic":"やまだ^たろう"}]"#
        ),
        "{stdout}"
    );
}

#[test]
fn raw_prints_the_undecoded_listing() {
    // Covers: REQ-TOOL-0002
    for (path, decoded, raw) in [
        (
            latin1_file("dcmkit-dump-cli-raw-latin1.dcm"),
            "[Müller^Hanna]",
            "[M\u{FFFD}ller^Hanna]",
        ),
        (
            iso_2022_file("dcmkit-dump-cli-raw-iso-2022.dcm"),
            "[Yamada^Tarou=山田^太郎=やまだ^たろう]",
            "[Yamada^Tarou=\u{1B}$B;3ED\u{1B}(B^\u{1B}$BB@O:\u{1B}(B=",
        ),
    ] {
        let expected = undecoded_listing(&path);
        assert!(expected.contains(raw), "{expected}");
        for args in [
            [OsStr::new("--raw"), path.as_os_str()],
            [path.as_os_str(), OsStr::new("--raw")],
        ] {
            let output = dump(&args);
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, expected.as_bytes(), "{args:?}");
            assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
        }

        // The default decodes; `--raw` combines with `--strict` and `--format text`.
        let default = text(&dump(&[path.as_os_str()]).stdout);
        assert!(default.contains(decoded), "{default}");
        assert_ne!(default, expected);
        let strict_text = dump(&[
            OsStr::new("--strict"),
            OsStr::new("--raw"),
            OsStr::new("--format=text"),
            path.as_os_str(),
        ]);
        assert!(strict_text.status.success(), "{strict_text:?}");
        assert_eq!(strict_text.stdout, expected.as_bytes());
    }
}

#[test]
fn raw_with_format_json_is_a_usage_error() {
    let path = latin1_file("dcmkit-dump-cli-raw-json.dcm");
    for args in [
        &["--raw", "--format", "json"][..],
        &["--format", "json", "--raw"],
        &["--raw", "--format=json"],
        &["--format=json", "--raw"],
    ] {
        let mut args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        args.push(path.as_os_str());
        let output = dump(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
        assert!(
            text(&output.stderr).starts_with(
                "dcmkit dump: --raw applies to the text listing only\nusage: dcmkit dump "
            ),
            "{}",
            text(&output.stderr)
        );
    }
}

/// A Simple Frame List (UL) of 6 bytes, one value and a half, and a Patient's Name: a value field
/// the DICOM JSON Model cannot carry as `Value` (PS3.5 §6.2, Table 6.2-1), with an even length,
/// so that strict reading accepts it.
fn partial_value_file(name: &str) -> PathBuf {
    implicit_le_file(
        name,
        &[
            (tags::SIMPLE_FRAME_LIST, &[1, 0, 0, 0, 2, 0]),
            (tags::PATIENT_NAME, b"DOE^JOHN"),
        ],
    )
}

#[test]
fn lossless_writes_a_partial_value_under_its_own_vr() {
    // Covers: REQ-TOOL-0002
    let path = partial_value_file("dcmkit-dump-cli-lossless.dcm");
    let name = r#""00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^JOHN"}]}"#;

    let default = dump(&["--format=json".as_ref(), path.as_os_str()]);
    assert!(default.status.success(), "{default:?}");
    assert_eq!(
        text(&default.stdout),
        format!(r#"{{"00081161":{{"vr":"UN","InlineBinary":"AQAAAAIA"}},{name}}}"#) + "\n"
    );

    for args in [
        &["--lossless", "--format", "json"][..],
        &["--format=json", "--lossless"],
    ] {
        let mut args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        args.push(path.as_os_str());
        let output = dump(&args);
        assert!(output.status.success(), "{output:?}");
        let stdout = text(&output.stdout);
        assert_eq!(
            stdout,
            format!(r#"{{"00081161":{{"vr":"UL","InlineBinary":"AQAAAAIA"}},{name}}}"#) + "\n",
            "{args:?}"
        );
        let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
        assert!(parsed["00081161"].get("Value").is_none());
        assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    }
}

#[test]
fn strict_takes_precedence_over_lossless() {
    // Covers: REQ-TOOL-0002
    let path = partial_value_file("dcmkit-dump-cli-lossless-strict.dcm");
    let strict = dump(&[
        "--strict".as_ref(),
        "--format=json".as_ref(),
        path.as_os_str(),
    ]);
    assert_eq!(strict.status.code(), Some(1), "{strict:?}");
    assert!(strict.stdout.is_empty(), "{}", text(&strict.stdout));
    assert!(
        text(&strict.stderr)
            .starts_with("dcmkit dump: cannot encode as DICOM JSON: (0008,1161) UL"),
        "{}",
        text(&strict.stderr)
    );
    for args in [
        &["--strict", "--lossless", "--format=json"][..],
        &["--lossless", "--format=json", "--strict"],
    ] {
        let mut args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        args.push(path.as_os_str());
        let output = dump(&args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
        assert_eq!(output.stderr, strict.stderr, "{args:?}");
    }
}

#[test]
fn lossless_without_format_json_is_a_usage_error() {
    const LOSSLESS: &str = "dcmkit dump: --lossless applies to --format json only\n";
    const RAW: &str = "dcmkit dump: --raw applies to the text listing only\n";
    let path = partial_value_file("dcmkit-dump-cli-lossless-text.dcm");
    for (args, message) in [
        (&["--lossless"][..], LOSSLESS),
        (&["--lossless", "--format=text"], LOSSLESS),
        (
            &["--format", "json", "--format", "text", "--lossless"],
            LOSSLESS,
        ),
        (&["--raw", "--lossless"], LOSSLESS),
        (&["--lossless", "--raw"], LOSSLESS),
        // With json, `--raw` is the option at fault.
        (&["--raw", "--lossless", "--format", "json"], RAW),
        (&["--format=json", "--lossless", "--raw"], RAW),
    ] {
        let mut args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        args.push(path.as_os_str());
        let output = dump(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
        let stderr = text(&output.stderr);
        assert!(
            stderr.starts_with(&format!("{message}usage: dcmkit dump ")),
            "{args:?}: {stderr}"
        );
    }
}
