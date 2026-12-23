//! `dcmkit find`, `move` and `get` against the Query/Retrieve SCPs of `dcmkit::services` in the
//! test process: matches and none, sub-operations that all succeed and some that fail, the
//! instances written into a directory, refusals, and the exit statuses.

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::{Command, Output};

use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::dimse::Status;
use dcmkit::net::negotiation::{AeTitle, Name};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::parser::Implementation;
use dcmkit::services::query_retrieve::{
    AeRegistry, Find, FindFailure, FindHandler, FindRequest, Get, Matches, Move, Records,
    RetrieveFailure, RetrieveHandler, RetrieveRequest,
};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{Instance, Received, Storage, StoreHandler, StoreResponse};
use serde_json::Value;

/// The timeouts of every command of the tests, so that none hangs.
const TIMEOUTS: [&str; 6] = [
    "--connect-timeout",
    "10",
    "--acse-timeout",
    "10",
    "--dimse-timeout",
    "10",
];

/// The first study: two CT images of DOE^JANE.
const STUDY_1: &str = "1.2.826.0.1.3680043.9.9999.548.1";
/// The second study: a CT image of ROE^RICHARD, and Raw Data, which `get` does not propose by
/// default.
const STUDY_2: &str = "1.2.826.0.1.3680043.9.9999.548.2";

/// The SOP Instance UID of image `n` of `study`.
fn instance_uid(study: &str, n: u32) -> String {
    format!("{study}.1.{n}")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Runs `dcmkit <command>` with the test timeouts first, then `args`.
fn dcmkit(command: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg(command)
        .args(TIMEOUTS)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("runs dcmkit {command}: {error}"))
}

/// The JSON objects of the lines a command printed with `--format json`.
fn json_lines(output: &Output) -> Vec<Value> {
    text(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect()
}

/// The last line a command printed with `--format json`: its summary.
fn summary(output: &Output) -> Value {
    let lines = json_lines(output);
    let summary = lines.last().cloned().expect("a summary");
    assert_eq!(summary["event"], "summary", "{summary}");
    summary
}

/// A directory of its own for test `name`, empty.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dcmkit-qr-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("makes the directory");
    dir
}

/// An instance's record: its patient, study, series and itself.
fn record(patient: (&str, &str), study: &str, sop_class: &str, n: u32) -> Dataset<'static> {
    let mut record = Dataset::new();
    let text = |tag, vr, value: &str| {
        let mut bytes = value.as_bytes().to_vec();
        if bytes.len() % 2 == 1 {
            bytes.push(b' ');
        }
        DataElement::bytes(tag, vr, bytes)
    };
    record.insert(text(tags::PATIENT_NAME, Vr::Pn, patient.0));
    record.insert(text(tags::PATIENT_ID, Vr::Lo, patient.1));
    record.insert(text(tags::STUDY_DATE, Vr::Da, "20240315"));
    record.insert(text(tags::MODALITY, Vr::Cs, "CT"));
    for (tag, uid) in [
        (tags::SOP_CLASS_UID, sop_class.to_owned()),
        (tags::SOP_INSTANCE_UID, instance_uid(study, n)),
        (tags::STUDY_INSTANCE_UID, study.to_owned()),
        (tags::SERIES_INSTANCE_UID, format!("{study}.1")),
    ] {
        record.set_uid(tag, &uid).expect("a UID");
    }
    record
}

/// The records of the archive: the two studies.
fn records() -> Records {
    let jane = ("DOE^JANE", "P1");
    let richard = ("ROE^RICHARD", "P2");
    Records::new([
        record(jane, STUDY_1, uids::CT_IMAGE_STORAGE, 1),
        record(jane, STUDY_1, uids::CT_IMAGE_STORAGE, 2),
        record(richard, STUDY_2, uids::CT_IMAGE_STORAGE, 1),
        record(richard, STUDY_2, uids::RAW_DATA_STORAGE, 2),
    ])
}

/// Stores nothing, and answers each C-STORE with Success, but the one of `fail`, which it answers
/// with Refused: Out of resources.
struct FailOne(Option<String>);

impl StoreHandler for FailOne {
    async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
        let uid = received.request().sop_instance.to_string();
        if self.0.as_deref() == Some(uid.as_str()) {
            StoreResponse::new(Status::from_code(0xA700))
        } else {
            Status::SUCCESS.into()
        }
    }
}

/// Answers every C-FIND with Refused: Out of resources.
struct Refusing;

impl FindHandler for Refusing {
    async fn find(&self, _: &FindRequest, _: &mut Matches<'_>) -> Result<(), FindFailure> {
        Err(FindFailure::out_of_resources())
    }
}

/// The peers of a test, on a runtime of their own, which stop when dropped.
struct Peers {
    runtime: Option<tokio::runtime::Runtime>,
}

impl Peers {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime");
        Self {
            runtime: Some(runtime),
        }
    }

    /// Serves `scp` on a port of 127.0.0.1, which it returns.
    fn serve(&self, scp: Scp) -> u16 {
        let runtime = self.runtime.as_ref().expect("running");
        let server = runtime
            .block_on(Server::bind((Ipv4Addr::LOCALHOST, 0), ServerOptions::new()))
            .expect("binds");
        let port = server.local_addr().expect("an address").port();
        runtime.spawn(server.serve(scp, std::future::pending()));
        port
    }

    /// The archive: C-FIND, C-MOVE and C-GET of the two studies, moving to a destination that
    /// stores all (`STORE_ALL`) and to one that fails the first image of the first study
    /// (`FAIL_ONE`); and its port.
    fn archive(&self) -> String {
        let storage = |fail: Option<String>| {
            Scp::new(Implementation::LIBRARY).with_service(Storage::new(FailOne(fail)))
        };
        let all = self.serve(storage(None));
        let fail_one = self.serve(storage(Some(instance_uid(STUDY_1, 1))));
        let title = |title: &str| AeTitle::new(title).expect("an AE title");
        let registry = AeRegistry::new()
            .with(title("STORE_ALL"), format!("127.0.0.1:{all}"))
            .with(title("FAIL_ONE"), format!("127.0.0.1:{fail_one}"));
        let scp = Scp::new(Implementation::LIBRARY)
            .with_service(Find::new(records()))
            .with_service(Move::new(records(), registry))
            .with_service(Get::new(records()));
        self.serve(scp).to_string()
    }
}

impl Drop for Peers {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// A TCP port on 127.0.0.1 with nothing listening on it, as far as one can tell.
fn closed_port() -> String {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
    listener
        .local_addr()
        .expect("an address")
        .port()
        .to_string()
}

#[test]
fn find_prints_the_matches_and_their_number() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let output = dcmkit(
        "find",
        &[
            "-k",
            "PatientName=DOE*",
            "-k",
            "StudyDate",
            "127.0.0.1",
            &port,
        ],
    );
    let stdout = text(&output.stdout);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{stdout}{}",
        text(&output.stderr)
    );
    assert!(stdout.starts_with("# match 1\n"), "{stdout}");
    assert!(stdout.contains("PatientName"), "{stdout}");
    assert!(stdout.contains(STUDY_1), "{stdout}");
    assert!(!stdout.contains(STUDY_2), "{stdout}");
    assert!(stdout.ends_with("1 match; Success\n"), "{stdout}");
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));

    // In JSON, each match's Identifier is the DICOM JSON Model.
    let output = dcmkit(
        "find",
        &["--format", "json", "-k", "PatientName", "127.0.0.1", &port],
    );
    assert_eq!(output.status.code(), Some(0));
    let lines = json_lines(&output);
    let matches: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "match")
        .collect();
    assert_eq!(matches.len(), 2, "{lines:?}");
    assert_eq!(matches[0]["number"], 1);
    assert_eq!(matches[0]["status"], 0xFF00);
    let study = &matches[0]["identifier"]["0020000D"];
    assert_eq!(study["vr"], "UI");
    assert_eq!(study["Value"][0], STUDY_1);
    assert_eq!(
        matches[1]["identifier"]["00100010"]["Value"][0]["Alphabetic"],
        "ROE^RICHARD"
    );
    let summary = summary(&output);
    assert_eq!(summary["result"], "success");
    assert_eq!(summary["matches"], 2);
    assert_eq!(summary["status"], 0);
    assert_eq!(summary["model"], "study");
    assert_eq!(summary["level"], "STUDY");
    assert!(summary.get("message").is_none(), "{summary}");
}

#[test]
fn find_without_a_match_succeeds() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let output = dcmkit("find", &["-k", "PatientName=NOBODY", "127.0.0.1", &port]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "0 matches; Success\n");
    let output = dcmkit(
        "find",
        &[
            "--format=json",
            "-k",
            "0010,0010=NOBODY",
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json_lines(&output).len(), 1);
    assert_eq!(summary(&output)["matches"], 0);
}

#[test]
fn find_queries_the_patient_root_model_at_any_level() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let output = dcmkit(
        "find",
        &[
            "--format",
            "json",
            "--model",
            "patient",
            "--level",
            "image",
            "-k",
            "PatientID=P2",
            "-k",
            &format!("StudyInstanceUID={STUDY_2}"),
            "-k",
            &format!("SeriesInstanceUID={STUDY_2}.1"),
            "-k",
            "SOPClassUID",
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let lines = json_lines(&output);
    let classes: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "match")
        .map(|line| &line["identifier"]["00080016"]["Value"][0])
        .collect();
    assert_eq!(
        classes,
        [uids::CT_IMAGE_STORAGE, uids::RAW_DATA_STORAGE],
        "{lines:?}"
    );
    assert_eq!(summary(&output)["level"], "IMAGE");
}

#[test]
fn find_fails_on_a_failure_status() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers
        .serve(Scp::new(Implementation::LIBRARY).with_service(Find::new(Refusing)))
        .to_string();
    let output = dcmkit("find", &["127.0.0.1", &port]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stdout),
        "0 matches; Failure A700H Refused: Out of resources\n"
    );
    assert!(
        text(&output.stderr).starts_with(
            "dcmkit find: failed: C-FIND answered with Failure A700H Refused: Out of resources"
        ),
        "{}",
        text(&output.stderr)
    );
    let output = dcmkit("find", &["--format", "json", "127.0.0.1", &port]);
    assert_eq!(output.status.code(), Some(1));
    let summary = summary(&output);
    assert_eq!(summary["result"], "failed");
    assert_eq!(summary["status"], 0xA700);
    assert!(output.stderr.is_empty());
}

#[test]
fn move_reports_the_progress_and_the_counts() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let study = format!("StudyInstanceUID={STUDY_1}");
    let output = dcmkit(
        "move",
        &[
            "--destination",
            "STORE_ALL",
            "-k",
            &study,
            "127.0.0.1",
            &port,
        ],
    );
    let stdout = text(&output.stdout);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{stdout}{}",
        text(&output.stderr)
    );
    assert!(
        stdout.contains("1 remaining, 1 completed, 0 failed, 0 warning\n"),
        "{stdout}"
    );
    assert!(
        stdout.ends_with("Success; 2 completed, 0 failed, 0 warning\n"),
        "{stdout}"
    );

    let output = dcmkit(
        "move",
        &[
            "--format",
            "json",
            "--destination",
            "STORE_ALL",
            "-k",
            &study,
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(0));
    let lines = json_lines(&output);
    assert_eq!(lines[0]["event"], "progress", "{lines:?}");
    assert_eq!(lines[0]["remaining"], 1);
    let summary = summary(&output);
    assert_eq!(summary["result"], "success");
    assert_eq!(summary["destination"], "STORE_ALL");
    assert_eq!(summary["counts"]["completed"], 2);
    assert_eq!(summary["counts"]["failed"], 0);
    assert_eq!(summary["failed_instances"], serde_json::json!([]));
}

#[test]
fn move_fails_when_a_sub_operation_fails() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let study = format!("StudyInstanceUID={STUDY_1}");
    let output = dcmkit(
        "move",
        &[
            "--destination",
            "FAIL_ONE",
            "-k",
            &study,
            "127.0.0.1",
            &port,
        ],
    );
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert!(
        stdout.contains("; 1 completed, 1 failed, 0 warning\n"),
        "{stdout}"
    );
    assert!(
        stdout.ends_with(&format!("failed: {}\n", instance_uid(STUDY_1, 1))),
        "{stdout}"
    );
    assert!(
        text(&output.stderr).starts_with("dcmkit move: failed: C-MOVE answered with Warning B000H"),
        "{}",
        text(&output.stderr)
    );

    let output = dcmkit(
        "move",
        &[
            "--format",
            "json",
            "--destination",
            "FAIL_ONE",
            "-k",
            &study,
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let partial = summary(&output);
    assert_eq!(partial["result"], "failed");
    assert_eq!(partial["status"], 0xB000);
    assert_eq!(partial["counts"]["failed"], 1);
    assert_eq!(
        partial["failed_instances"],
        serde_json::json!([instance_uid(STUDY_1, 1)])
    );

    // A destination the archive does not know: Refused: Move Destination unknown.
    let output = dcmkit(
        "move",
        &[
            "--format",
            "json",
            "--destination",
            "NOWHERE",
            "-k",
            &study,
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(summary(&output)["status"], 0xA801);
}

#[test]
fn get_writes_the_instances_into_the_directory() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let dir = scratch("get");
    let output = dcmkit(
        "get",
        &[
            "--output-dir",
            &dir.to_string_lossy(),
            "-k",
            &format!("StudyInstanceUID={STUDY_1}"),
            "127.0.0.1",
            &port,
        ],
    );
    let stdout = text(&output.stdout);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{stdout}{}",
        text(&output.stderr)
    );
    for n in [1, 2] {
        let uid = instance_uid(STUDY_1, n);
        let path = dir.join(format!("{uid}.dcm"));
        assert!(
            stdout.contains(&format!(
                "C-STORE {uid}: Success, stored in {}\n",
                path.display()
            )),
            "{stdout}"
        );
        let file = fs::read(path).expect("the file");
        assert_eq!(file.get(128..132), Some(&b"DICM"[..]));
    }
    assert!(
        stdout.ends_with("Success; 2 completed, 0 failed, 0 warning\n"),
        "{stdout}"
    );

    // A layout of the directory, and the summary in JSON.
    let dir = scratch("get-sop-class");
    let output = dcmkit(
        "get",
        &[
            "--format",
            "json",
            "--naming",
            "sop-class",
            &format!("--output-dir={}", dir.to_string_lossy()),
            "--level",
            "IMAGE",
            "-k",
            &format!("StudyInstanceUID={STUDY_1}"),
            "-k",
            &format!("SeriesInstanceUID={STUDY_1}.1"),
            "-k",
            &format!("SOPInstanceUID={}", instance_uid(STUDY_1, 2)),
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let lines = json_lines(&output);
    assert_eq!(lines[0]["event"], "stored", "{lines:?}");
    assert_eq!(lines[0]["sop_instance"], instance_uid(STUDY_1, 2));
    assert_eq!(lines[0]["status"], 0);
    assert!(
        dir.join(uids::CT_IMAGE_STORAGE)
            .join(format!("{}.dcm", instance_uid(STUDY_1, 2)))
            .is_file()
    );
    let summary = summary(&output);
    assert_eq!(summary["result"], "success");
    assert_eq!(summary["received"], 1);
    assert_eq!(summary["counts"]["completed"], 1);
    assert_eq!(summary["refused_sop_classes"], serde_json::json!([]));
    let _ = fs::remove_dir_all(&dir);
}

/// Retrieves one instance, whatever the query: a CT image whose SOP Instance UID is malformed but
/// UI text, `1.2..3` (PS3.5 §9.1), which the C-GET SCP sends as it is.
struct MalformedUid;

impl RetrieveHandler for MalformedUid {
    async fn instances(&self, _: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        let uid = |text| Uid::new(text).expect("a UID");
        // Patient's Name (0010,0010), DOE^, in Explicit VR Little Endian (PS3.5 §7.1.2).
        let dataset = vec![
            0x10, 0x00, 0x10, 0x00, b'P', b'N', 4, 0, b'D', b'O', b'E', b'^',
        ];
        let instance = Instance::from_encoded(
            uid(uids::CT_IMAGE_STORAGE),
            Name::Invalid(b"1.2..3".to_vec()),
            uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
            dataset,
        )
        .expect("an instance");
        Ok(vec![instance])
    }
}

#[test]
fn get_stores_and_reports_a_malformed_sop_instance_uid_that_is_ui_text() {
    // Covers: REQ-TOOL-0006, REQ-SVC-0002, REQ-SVC-0006
    let peers = Peers::new();
    let port = peers
        .serve(Scp::new(Implementation::LIBRARY).with_service(Get::new(MalformedUid)))
        .to_string();
    let dir = scratch("get-malformed-uid");
    let get = |format: &str| {
        dcmkit(
            "get",
            &[
                "--format",
                format,
                "--output-dir",
                &dir.to_string_lossy(),
                "-k",
                &format!("StudyInstanceUID={STUDY_1}"),
                "127.0.0.1",
                &port,
            ],
        )
    };
    let file = dir.join("1.2..3.dcm");
    let output = get("json");
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let lines = json_lines(&output);
    let stored = &lines[0];
    assert_eq!(stored["event"], "stored", "{lines:?}");
    assert_eq!(stored["sop_instance"], "1.2..3", "{stored}");
    assert_eq!(stored["status"], 0, "{stored}");
    assert_eq!(
        stored["malformed_sop_instance"], "empty component at offset 4",
        "{stored}"
    );
    assert_eq!(stored["path"], file.to_string_lossy().as_ref(), "{stored}");
    assert!(file.is_file(), "{}", file.display());

    let output = get("text");
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let stdout = text(&output.stdout);
    assert!(
        stdout.starts_with(&format!(
            "C-STORE 1.2..3: Success, with malformed SOP Instance UID (empty component at \
             offset 4), stored in {}\n",
            file.display()
        )),
        "{stdout}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn get_names_the_files_by_study_and_by_patient() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    for (layout, folder) in [("study", STUDY_1), ("patient", "DOE%5EJANE")] {
        let dir = scratch(&format!("get-{layout}"));
        let output = dcmkit(
            "get",
            &[
                "--output-dir",
                &dir.to_string_lossy(),
                "--naming",
                layout,
                "-k",
                &format!("StudyInstanceUID={STUDY_1}"),
                "127.0.0.1",
                &port,
            ],
        );
        assert_eq!(
            output.status.code(),
            Some(0),
            "{layout}: {}",
            text(&output.stdout)
        );
        for n in [1, 2] {
            let path = dir
                .join(folder)
                .join(format!("{}.dcm", instance_uid(STUDY_1, n)));
            assert!(path.is_file(), "{layout}: {}", path.display());
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

/// Runs `get` of one image into a directory three times with `--on-collision collision`: the
/// first stores it; the second, in text, and the third, in JSON, log the file `names` gives, and
/// whether it was `kept`.
fn get_logs_a_collision(collision: &str, names: [&str; 2], kept: bool) {
    let peers = Peers::new();
    let port = peers.archive();
    let dir = scratch(&format!("get-collision-{collision}"));
    let uid = instance_uid(STUDY_1, 1);
    let get = |format: &str| {
        let output = dcmkit(
            "get",
            &[
                "--format",
                format,
                "--on-collision",
                collision,
                "--output-dir",
                &dir.to_string_lossy(),
                "--level",
                "IMAGE",
                "-k",
                &format!("StudyInstanceUID={STUDY_1}"),
                "-k",
                &format!("SeriesInstanceUID={STUDY_1}.1"),
                "-k",
                &format!("SOPInstanceUID={uid}"),
                "127.0.0.1",
                &port,
            ],
        );
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
        output
    };
    let file = |name: &str| dir.join(name.replace("<uid>", &uid));
    let line = |what: &str, name: &str| {
        format!("C-STORE {uid}: Success, {what} {}\n", file(name).display())
    };

    let stdout = text(&get("text").stdout);
    assert!(
        stdout.starts_with(&line("stored in", "<uid>.dcm")),
        "{stdout}"
    );

    let what = if kept {
        "kept the existing"
    } else {
        "stored in"
    };
    let stdout = text(&get("text").stdout);
    assert!(stdout.starts_with(&line(what, names[0])), "{stdout}");

    let lines = json_lines(&get("json"));
    assert_eq!(lines[0]["event"], "stored", "{lines:?}");
    assert_eq!(
        lines[0]["path"],
        file(names[1]).to_string_lossy().as_ref(),
        "{lines:?}"
    );
    assert_eq!(lines[0]["kept"], kept, "{lines:?}");
    assert!(file(names[1]).is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn get_names_a_kept_file_and_says_it_was_kept() {
    // Covers: REQ-TOOL-0006, REQ-SVC-0006
    get_logs_a_collision("keep", ["<uid>.dcm", "<uid>.dcm"], true);
}

#[test]
fn get_logs_a_unique_name_as_the_file_it_is() {
    // Covers: REQ-TOOL-0006, REQ-SVC-0006
    get_logs_a_collision("unique", ["<uid>-1.dcm", "<uid>-2.dcm"], false);
}

#[test]
fn get_logs_an_instance_not_stored_without_a_file() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let dir = scratch("get-not-stored");
    // A file where the layout needs a directory: the instances cannot be written.
    fs::write(dir.join(uids::CT_IMAGE_STORAGE), b"in the way").expect("writes");
    let output = dcmkit(
        "get",
        &[
            "--format",
            "json",
            "--naming",
            "sop-class",
            "--output-dir",
            &dir.to_string_lossy(),
            "-k",
            &format!("StudyInstanceUID={STUDY_1}"),
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stdout));
    let lines = json_lines(&output);
    let stored: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "stored")
        .collect();
    assert_eq!(stored.len(), 2, "{lines:?}");
    for line in stored {
        assert_eq!(line["status"], 0xA700, "{line}");
        assert!(line.get("path").is_none(), "{line}");
        assert!(line.get("kept").is_none(), "{line}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn get_fails_for_an_instance_it_did_not_propose() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let study = format!("StudyInstanceUID={STUDY_2}");
    let dir = scratch("get-partial");
    let output = dcmkit(
        "get",
        &[
            "--format",
            "json",
            "--output-dir",
            &dir.to_string_lossy(),
            "-k",
            &study,
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stdout));
    let partial = summary(&output);
    assert_eq!(partial["result"], "failed");
    assert_eq!(partial["status"], 0xB000);
    assert_eq!(partial["counts"]["completed"], 1);
    assert_eq!(partial["counts"]["failed"], 1);
    assert_eq!(
        partial["failed_instances"],
        serde_json::json!([instance_uid(STUDY_2, 2)])
    );
    assert!(
        dir.join(format!("{}.dcm", instance_uid(STUDY_2, 1)))
            .is_file()
    );
    assert!(
        !dir.join(format!("{}.dcm", instance_uid(STUDY_2, 2)))
            .exists()
    );

    // Proposed, it comes.
    let output = dcmkit(
        "get",
        &[
            "--format",
            "json",
            "--sop-classes",
            "CTImageStorage,RawDataStorage",
            "--output-dir",
            &dir.to_string_lossy(),
            "-k",
            &study,
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    assert_eq!(summary(&output)["counts"]["completed"], 2);
    assert!(
        dir.join(format!("{}.dcm", instance_uid(STUDY_2, 2)))
            .is_file()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn move_and_get_of_nothing_succeed() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let nothing = "StudyInstanceUID=1.2.826.0.1.3680043.9.9999.548.404";
    let output = dcmkit(
        "move",
        &[
            "--destination",
            "STORE_ALL",
            "-k",
            nothing,
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "Success; 0 completed, 0 failed, 0 warning\n"
    );
    let dir = scratch("get-nothing");
    let output = dcmkit(
        "get",
        &[
            "--format",
            "json",
            "--output-dir",
            &dir.to_string_lossy(),
            "-k",
            nothing,
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let summary = summary(&output);
    assert_eq!(summary["result"], "success");
    assert_eq!(summary["received"], 0);
    assert_eq!(summary["counts"]["completed"], 0);
    assert_eq!(fs::read_dir(&dir).expect("the directory").count(), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn get_proposes_the_transfer_syntaxes_asked_for() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    let port = peers.archive();
    let dir = scratch("get-transfer-syntaxes");
    // A context per SOP Class and transfer syntax: the archive's instances, in Explicit VR
    // Little Endian, come on the one for it. Filed under this side's AE title, the calling one.
    let output = dcmkit(
        "get",
        &[
            "--format",
            "json",
            "--sop-classes",
            "CTImageStorage",
            "--transfer-syntaxes",
            "ImplicitVRLittleEndian,ExplicitVRLittleEndian",
            "--naming",
            "calling-ae",
            "--ae-title",
            "WORKSTATION",
            "--output-dir",
            &dir.to_string_lossy(),
            "-k",
            &format!("StudyInstanceUID={STUDY_1}"),
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let lines = json_lines(&output);
    let stored: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "stored")
        .collect();
    assert_eq!(stored.len(), 2, "{lines:?}");
    for line in stored {
        assert_eq!(line["transfer_syntax"], uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let uid = line["sop_instance"].as_str().expect("a UID");
        assert!(dir.join("WORKSTATION").join(format!("{uid}.dcm")).is_file());
    }
    assert_eq!(summary(&output)["counts"]["completed"], 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn usage_errors_exit_with_2() {
    // Covers: REQ-TOOL-0006
    for (command, args, message) in [
        (
            "find",
            &["host"][..],
            "dcmkit find: needs a host and a port",
        ),
        (
            "find",
            &["-k", "Nobody=1", "h", "1"][..],
            "dcmkit find: -k Nobody",
        ),
        (
            "move",
            &["-k", "StudyInstanceUID=1.2.3", "h", "1"][..],
            "dcmkit move: needs --destination",
        ),
        (
            "move",
            &["--destination", "X", "h", "1"][..],
            "dcmkit move: needs -k StudyInstanceUID=...",
        ),
        (
            "get",
            &["h", "1"][..],
            "dcmkit get: needs -k StudyInstanceUID=...",
        ),
        // A retrieve names what it retrieves by the Unique Keys alone (PS3.4 §C.4.2.2.1,
        // §C.4.3.2.1).
        (
            "move",
            &["--destination", "X", "-k", "StudyInstanceUID", "h", "1"][..],
            "dcmkit move: -k StudyInstanceUID (0020,000D): the Unique Key of the STUDY level \
             needs one value",
        ),
        (
            "get",
            &[
                "--model",
                "patient",
                "--level",
                "patient",
                "-k",
                "PatientID=P*",
                "h",
                "1",
            ][..],
            "dcmkit get: -k PatientID (0010,0020): the Unique Key of the PATIENT level needs \
             one value",
        ),
        (
            "move",
            &[
                "--destination",
                "X",
                "-k",
                "StudyInstanceUID=1.2.3",
                "-k",
                "PatientName=X*",
                "-k",
                "StudyDate",
                "h",
                "1",
            ][..],
            "dcmkit move: -k PatientName (0010,0010): not a Unique Key of the STUDY level",
        ),
        (
            "find",
            &["-k", "QueryRetrieveView=CLASSIC", "h", "1"][..],
            "dcmkit find: -k QueryRetrieveView: Query/Retrieve View needs Enhanced Multi-Frame",
        ),
        (
            "get",
            &[
                "--transfer-syntaxes",
                "ExplicitVRLittleEndian,ImplicitVRLittleEndian,JPEGBaseline8Bit",
                "-k",
                "StudyInstanceUID=1.2.3",
                "h",
                "1",
            ][..],
            "dcmkit get: 63 SOP Classes in 3 transfer syntaxes need 190 presentation contexts",
        ),
    ] {
        let output = dcmkit(command, args);
        assert_eq!(output.status.code(), Some(2), "{command} {args:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.starts_with(message), "{command} {args:?}: {stderr}");
        assert!(output.stdout.is_empty());
    }
    for command in ["find", "move", "get"] {
        let output = dcmkit(command, &["--help"]);
        assert_eq!(output.status.code(), Some(0));
        assert!(text(&output.stdout).starts_with(&format!("usage: dcmkit {command} ")));
    }
}

#[test]
fn associations_that_fail_have_the_exit_statuses_of_store() {
    // Covers: REQ-TOOL-0006
    let peers = Peers::new();
    // Rejected: the archive answers to another called AE title.
    let port = peers
        .serve(
            Scp::new(Implementation::LIBRARY)
                .with_service(Find::new(records()))
                .with_called_ae_titles([AeTitle::new("ARCHIVE").expect("a title")]),
        )
        .to_string();
    let study = format!("StudyInstanceUID={STUDY_1}");
    let rejected = [
        ("find", vec!["127.0.0.1", port.as_str()]),
        (
            "move",
            vec!["--destination", "X", "-k", &study, "127.0.0.1", &port],
        ),
        ("get", vec!["-k", &study, "127.0.0.1", &port]),
    ];
    for (command, args) in &rejected {
        let output = dcmkit(command, args);
        assert_eq!(
            output.status.code(),
            Some(3),
            "{command}: {}",
            text(&output.stderr)
        );
        assert!(
            text(&output.stderr).starts_with(&format!("dcmkit {command}: rejected: ")),
            "{}",
            text(&output.stderr)
        );
    }
    // Accepted without the SOP Class: no MOVE context, which is told as a rejection.
    let output = dcmkit(
        "move",
        &[
            "--format",
            "json",
            "--called-ae",
            "ARCHIVE",
            "--destination",
            "X",
            "-k",
            &study,
            "127.0.0.1",
            &port,
        ],
    );
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(summary(&output)["result"], "rejected");
    // Nothing listens.
    let closed = closed_port();
    let output = dcmkit("find", &["--format", "json", "127.0.0.1", &closed]);
    assert_eq!(output.status.code(), Some(5));
    let summary = summary(&output);
    assert_eq!(summary["result"], "refused");
    assert!(summary.get("matches").is_some());
}

/// A peer whose C-FIND sends one match, then waits until it is cancelled.
#[cfg(unix)]
struct OneThenWait;

#[cfg(unix)]
impl FindHandler for OneThenWait {
    async fn find(&self, _: &FindRequest, matches: &mut Matches<'_>) -> Result<(), FindFailure> {
        let mut study = Dataset::new();
        study
            .set_uid(tags::STUDY_INSTANCE_UID, STUDY_1)
            .expect("a UID");
        matches
            .send(&study)
            .await
            .map_err(|_| FindFailure::out_of_resources())?;
        std::future::pending::<()>().await;
        Ok(())
    }
}

#[cfg(unix)]
#[test]
fn sigint_sends_a_c_cancel() {
    // Covers: REQ-TOOL-0006
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let peers = Peers::new();
    let port = peers
        .serve(Scp::new(Implementation::LIBRARY).with_service(Find::new(OneThenWait)))
        .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("find")
        .args(TIMEOUTS)
        .args(["--format", "json", "127.0.0.1", &port])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("runs dcmkit find");
    let stdout = child.stdout.take().expect("piped");
    let mut lines = BufReader::new(stdout).lines();
    let first: Value =
        serde_json::from_str(&lines.next().expect("a line").expect("read")).expect("JSON");
    assert_eq!(first["event"], "match");
    let killed = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("runs kill");
    assert!(killed.success());
    let rest: Vec<Value> = lines
        .map(|line| serde_json::from_str(&line.expect("read")).expect("JSON"))
        .collect();
    let status = child.wait().expect("ends");
    assert_eq!(status.code(), Some(1));
    assert_eq!(rest[0]["event"], "cancel");
    assert_eq!(rest[0]["signal"], "SIGINT");
    let summary = rest.last().expect("a summary");
    assert_eq!(summary["result"], "cancelled");
    assert_eq!(summary["status"], 0xFE00);
}
