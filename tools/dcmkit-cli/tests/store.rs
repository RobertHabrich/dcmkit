//! `dcmkit store` and the Storage SCP of `dcmkit listen`: files sent to `listen` and written
//! byte for byte, a SOP Class `listen` refuses, directories with files that are skipped, the
//! statuses of a Storage SCP in the test process, and the exit statuses of associations that
//! cannot be established.

use std::fs;
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::net::association::Association;
use dcmkit::net::dimse::{ErrorComment, Status};
use dcmkit::net::negotiation::{Answer, AssociationRequest};
use dcmkit::net::server::{Connection, Handler, Server, ServerOptions, Shutdown};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{
    Implementation, ReadOptions, WriteOptions, read_file, read_file_header_from, write_file,
};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{Received, Storage, StoreHandler, StoreResponse};
use serde_json::Value;

/// How long a test waits for a line of `listen`.
const PATIENCE: Duration = Duration::from_secs(20);

/// The timeouts of every `store` of the tests, so that none hangs.
const TIMEOUTS: [&str; 6] = [
    "--connect-timeout",
    "10",
    "--acse-timeout",
    "10",
    "--dimse-timeout",
    "10",
];

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Runs `dcmkit store` with the test timeouts first, then `args`.
fn store(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("store")
        .args(TIMEOUTS)
        .args(args)
        .output()
        .expect("runs dcmkit store")
}

/// The JSON objects of the lines `store --format json` printed.
fn json_lines(output: &Output) -> Vec<Value> {
    text(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect()
}

/// A directory of its own for test `name`, empty.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dcmkit-store-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("makes the directory");
    dir
}

/// A data element in Explicit VR Little Endian, with a 2-byte length (PS3.5 §7.1.2).
fn explicit(tag: Tag, vr: [u8; 2], value: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&tag.group.to_le_bytes());
    bytes.extend_from_slice(&tag.element.to_le_bytes());
    bytes.extend_from_slice(&vr);
    if &vr == b"OB" {
        bytes.extend_from_slice(&[0, 0]);
        let len = u32::try_from(value.len()).expect("fits");
        bytes.extend_from_slice(&len.to_le_bytes());
    } else {
        let len = u16::try_from(value.len()).expect("fits");
        bytes.extend_from_slice(&len.to_le_bytes());
    }
    bytes.extend_from_slice(value);
    bytes
}

/// A UID value, padded to an even length with a NUL (PS3.5 §9.1).
fn uid_value(uid: &str) -> Vec<u8> {
    let mut value = uid.as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    value
}

/// A Part-10 file (PS3.10 §7.1): preamble, `DICM`, the File Meta Information naming
/// `sop_class`, `sop_instance` and `transfer_syntax`, and `dataset` as it is.
fn part10(sop_class: &str, sop_instance: &str, transfer_syntax: &str, dataset: &[u8]) -> Vec<u8> {
    let mut meta = explicit(tags::FILE_META_INFORMATION_VERSION, *b"OB", &[0, 1]);
    for (tag, uid) in [
        (tags::MEDIA_STORAGE_SOP_CLASS_UID, sop_class),
        (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, sop_instance),
        (tags::TRANSFER_SYNTAX_UID, transfer_syntax),
        (
            tags::IMPLEMENTATION_CLASS_UID,
            "1.2.826.0.1.3680043.9.9999.545",
        ),
    ] {
        meta.extend(explicit(tag, *b"UI", &uid_value(uid)));
    }
    let length = u32::try_from(meta.len()).expect("fits").to_le_bytes();
    let mut bytes = vec![0; 128];
    bytes.extend_from_slice(b"DICM");
    bytes.extend(explicit(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        *b"UL",
        &length,
    ));
    bytes.extend(meta);
    bytes.extend_from_slice(dataset);
    bytes
}

/// A data element in Implicit VR Little Endian (PS3.5 §7.1.3).
fn implicit(tag: Tag, value: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&tag.group.to_le_bytes());
    bytes.extend_from_slice(&tag.element.to_le_bytes());
    let len = u32::try_from(value.len()).expect("fits");
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(value);
    bytes
}

/// A data set in Implicit VR Little Endian that is not conformant: its elements out of order
/// (PS3.5 §7.1), each of an odd length (PS3.5 §7.1.1), but of an even length in all.
fn nonconformant_dataset() -> Vec<u8> {
    let mut dataset = implicit(tags::PATIENT_ID, b"ID542");
    dataset.extend(implicit(tags::PATIENT_NAME, b"DOE^JON"));
    assert_eq!(dataset.len() % 2, 0);
    dataset
}

/// The SOP Instance UID of instance `n` of the tests.
fn instance_uid(n: u32) -> String {
    format!("1.2.826.0.1.3680043.9.9999.545.{n}")
}

/// Writes a CT Image Storage file of instance `n` with the non-conformant data set at `path`.
fn ct_file(path: &Path, n: u32) {
    let bytes = part10(
        uids::CT_IMAGE_STORAGE,
        &instance_uid(n),
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        &nonconformant_dataset(),
    );
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("makes the directory");
    }
    fs::write(path, bytes).expect("writes the file");
}

/// The data set of the Part-10 file at `path`: what follows its File Meta Information.
fn dataset_of(path: &Path) -> Vec<u8> {
    let mut file = fs::File::open(path).expect("opens the file");
    let header = read_file_header_from(&mut file, ReadOptions::default()).expect("a header");
    let bytes = fs::read(path).expect("reads the file");
    let start = usize::try_from(header.dataset_start).expect("fits");
    bytes.get(start..).expect("a data set").to_vec()
}

/// A running `dcmkit listen`, killed when dropped, and its lines of stdout as they come.
struct Listen {
    child: Child,
    lines: mpsc::Receiver<String>,
    port: u16,
}

impl Listen {
    /// Starts `dcmkit listen --bind 127.0.0.1 --format json <args> 0`, and reads the port from
    /// its first line.
    fn start(args: &[&str]) -> Self {
        let mut listen = Self::spawn(&[&["--format", "json"], args].concat());
        let first = listen.event();
        assert_eq!(first["event"], "listening", "{first}");
        listen.port = port_of(first["address"].as_str().expect("an address"));
        listen
    }

    /// As [`start`](Self::start), printing text; its first line too.
    fn start_text(args: &[&str]) -> (Self, String) {
        let mut listen = Self::spawn(args);
        let first = listen.line();
        let address = first
            .strip_prefix("listening on ")
            .and_then(|rest| rest.split_once(" as "))
            .unwrap_or_else(|| panic!("{first}"))
            .0;
        listen.port = port_of(address);
        (listen, first)
    }

    /// Starts `dcmkit listen --bind 127.0.0.1 <args> 0`, its port not yet known.
    fn spawn(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .args(["listen", "--bind", "127.0.0.1"])
            .args(args)
            .arg("0")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("runs dcmkit listen");
        let stdout = child.stdout.take().expect("stdout is piped");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            lines,
            port: 0,
        }
    }

    /// The next line it prints.
    fn line(&self) -> String {
        self.lines
            .recv_timeout(PATIENCE)
            .expect("a line from dcmkit listen")
    }

    /// The next event it prints.
    fn event(&self) -> Value {
        let line = self.line();
        serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line}"))
    }

    /// The next event named `name`, those before it skipped.
    fn next(&self, name: &str) -> Value {
        loop {
            let event = self.event();
            if event["event"] == name {
                return event;
            }
        }
    }

    /// The next line of a C-STORE it prints as text, those before it skipped.
    fn next_store_line(&self) -> String {
        loop {
            let line = self.line();
            if line.contains(" C-STORE ") {
                return line;
            }
        }
    }

    fn port(&self) -> String {
        self.port.to_string()
    }
}

/// The port of `address`, `<ip>:<port>`.
fn port_of(address: &str) -> u16 {
    address
        .rsplit(':')
        .next()
        .and_then(|port| port.parse().ok())
        .expect("a port")
}

impl Drop for Listen {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Answers every C-STORE with its status, and an Error Comment for a status other than Success.
struct Answering(Status);

impl StoreHandler for Answering {
    async fn store(&self, _: &mut Received<'_>) -> StoreResponse {
        let response = StoreResponse::new(self.0);
        if self.0 == Status::SUCCESS {
            return response;
        }
        response.with_error_comment(ErrorComment::new("disk full").expect("a comment"))
    }
}

/// A Storage SCP in the test process, on a runtime of its own, which stops when dropped.
struct InProcess {
    runtime: Option<tokio::runtime::Runtime>,
    port: u16,
}

impl InProcess {
    fn start(status: Status) -> Self {
        let storage = Storage::new(Answering(status));
        Self::serving(Scp::new(Implementation::LIBRARY).with_service(storage))
    }

    fn serving(handler: impl Handler) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let server = runtime
            .block_on(Server::bind((Ipv4Addr::LOCALHOST, 0), ServerOptions::new()))
            .expect("binds");
        let port = server.local_addr().expect("an address").port();
        runtime.spawn(server.serve(handler, std::future::pending()));
        Self {
            runtime: Some(runtime),
            port,
        }
    }

    fn port(&self) -> String {
        self.port.to_string()
    }
}

impl Drop for InProcess {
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
fn a_nonconformant_file_arrives_byte_for_byte() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("byte-for-byte");
    let input = dir.join("ct.dcm");
    ct_file(&input, 1);
    let output_dir = dir.join("received");
    let listen = Listen::start(&["--output-dir", &output_dir.to_string_lossy()]);
    let output = store(&[
        "--ae-title",
        "STORESCU",
        "127.0.0.1",
        &listen.port(),
        &input.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        text(&output.stdout),
        format!(
            "{}: Success\n1 stored, 0 failed, 0 not sent, 0 skipped\n",
            input.display()
        )
    );
    assert!(output.stderr.is_empty(), "{output:?}");

    let stored = listen.next("stored");
    assert_eq!(stored["sop_class"], uids::CT_IMAGE_STORAGE);
    assert_eq!(stored["sop_instance"], instance_uid(1));
    assert_eq!(stored["transfer_syntax"], uids::IMPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(stored["status"], 0);
    assert!(stored.get("error_comment").is_none(), "{stored}");
    assert!(stored["connection"].is_u64(), "{stored}");

    let received = output_dir.join(format!("{}.dcm", instance_uid(1)));
    assert_eq!(dataset_of(&received), nonconformant_dataset());
    assert_eq!(dataset_of(&input), nonconformant_dataset());
}

/// Sends one instance twice to `dcmkit listen --on-collision <policy>`, in text and in JSON,
/// and checks the two lines of each: the first stored in `<uid>.dcm`, the second in the file
/// `second` names, kept or not.
fn a_collision_is_logged(policy: &str, second: &str, kept: bool) {
    let dir = scratch(&format!("collision-{policy}"));
    let input = dir.join("ct.dcm");
    ct_file(&input, 1);
    let input = input.to_string_lossy();
    let uid = instance_uid(1);
    let send = |listen: &Listen| {
        let output = store(&["127.0.0.1", &listen.port(), &input, &input]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
    };
    let files = |output_dir: &Path| {
        (
            output_dir.join(format!("{uid}.dcm")),
            output_dir.join(second.replace("<uid>", &uid)),
        )
    };

    let output_dir = dir.join("json");
    let (first_file, second_file) = files(&output_dir);
    let listen = Listen::start(&[
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--on-collision",
        policy,
    ]);
    send(&listen);
    for (file, kept) in [(&first_file, false), (&second_file, kept)] {
        let stored = listen.next("stored");
        assert_eq!(stored["status"], 0, "{stored}");
        assert_eq!(stored["path"], *file.to_string_lossy(), "{stored}");
        assert_eq!(stored["kept"], kept, "{stored}");
        assert!(file.is_file(), "{}", file.display());
    }

    let output_dir = dir.join("text");
    let (first_file, second_file) = files(&output_dir);
    let (listen, _) = Listen::start_text(&[
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--on-collision",
        policy,
    ]);
    send(&listen);
    let what = if kept {
        "kept the existing"
    } else {
        "stored in"
    };
    assert_eq!(
        listen.next_store_line(),
        format!(
            "[1] C-STORE {uid}: Success, stored in {}",
            first_file.display()
        )
    );
    assert_eq!(
        listen.next_store_line(),
        format!(
            "[1] C-STORE {uid}: Success, {what} {}",
            second_file.display()
        )
    );
}

#[test]
fn a_kept_file_is_named_and_said_to_be_kept() {
    // Covers: REQ-TOOL-0006, REQ-SVC-0006
    a_collision_is_logged("keep", "<uid>.dcm", true);
}

#[test]
fn a_unique_name_is_logged_as_the_file_it_is() {
    // Covers: REQ-TOOL-0006, REQ-SVC-0006
    a_collision_is_logged("unique", "<uid>-1.dcm", false);
}

#[test]
fn an_instance_not_stored_is_logged_without_a_file() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("not-stored");
    let input = dir.join("ct.dcm");
    ct_file(&input, 1);
    let output_dir = dir.join("received");
    fs::create_dir_all(&output_dir).expect("makes the directory");
    // A file where the layout needs a directory: the instance cannot be written.
    fs::write(output_dir.join(uids::CT_IMAGE_STORAGE), b"in the way").expect("writes");
    let listen = Listen::start(&[
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--naming",
        "sop-class",
    ]);
    let output = store(&["127.0.0.1", &listen.port(), &input.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stored = listen.next("stored");
    assert_eq!(stored["status"], 0xA700, "{stored}");
    assert_eq!(
        stored["error_comment"], "the instance could not be written",
        "{stored}"
    );
    assert!(stored.get("path").is_none(), "{stored}");
    assert!(stored.get("kept").is_none(), "{stored}");
}

#[test]
fn store_prints_json_lines() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("json");
    let input = dir.join("ct.dcm");
    ct_file(&input, 2);
    let listen = Listen::start(&["--output-dir", &dir.join("received").to_string_lossy()]);
    let output = store(&[
        "--format",
        "json",
        "--called-ae",
        "ARCHIVE",
        "127.0.0.1",
        &listen.port(),
        &input.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let lines = json_lines(&output);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let instance = &lines[0];
    assert_eq!(instance["event"], "instance");
    assert_eq!(instance["path"], input.to_string_lossy().as_ref());
    assert_eq!(instance["sop_class"], uids::CT_IMAGE_STORAGE);
    assert_eq!(instance["sop_instance"], instance_uid(2));
    assert_eq!(instance["transfer_syntax"], uids::IMPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(instance["result"], "stored");
    assert_eq!(instance["status"], 0);
    for absent in ["reason", "message", "error_comment", "rejection", "abort"] {
        assert!(instance.get(absent).is_none(), "{absent}: {instance}");
    }
    let summary = &lines[1];
    assert_eq!(summary["event"], "summary");
    assert_eq!(summary["result"], "success");
    assert_eq!(summary["peer"], format!("127.0.0.1:{}", listen.port()));
    assert_eq!(summary["ae_title"], "DCMKIT");
    assert_eq!(summary["called_ae"], "ARCHIVE");
    assert_eq!(
        summary["counts"],
        serde_json::json!({"stored": 1, "warning": 0, "failed": 0, "not_sent": 0, "skipped": 0})
    );
    assert!(summary.get("message").is_none(), "{summary}");
}

#[test]
fn a_sop_class_listen_refuses_is_not_sent_and_exits_with_1() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("refused-sop-class");
    let input = dir.join("ct.dcm");
    ct_file(&input, 3);
    let output_dir = dir.join("received");
    let listen = Listen::start(&[
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--sop-classes",
        "MRImageStorage",
    ]);
    let output = store(&["127.0.0.1", &listen.port(), &input.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(
        stdout.starts_with(&format!(
            "{}: not sent: no presentation context was accepted for {}",
            input.display(),
            uids::CT_IMAGE_STORAGE
        )),
        "{stdout}"
    );
    assert!(
        stdout.ends_with("\n0 stored, 0 failed, 1 not sent, 0 skipped\n"),
        "{stdout}"
    );
    assert_eq!(
        text(&output.stderr),
        "dcmkit store: failed: 1 of 1 not stored\n"
    );

    let output = store(&[
        "--format",
        "json",
        "127.0.0.1",
        &listen.port(),
        &input.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let lines = json_lines(&output);
    assert_eq!(lines[0]["result"], "not-sent");
    assert_eq!(lines[0]["reason"], "not-accepted");
    assert!(lines[0].get("status").is_none(), "{}", lines[0]);
    assert_eq!(lines[1]["result"], "failed");
    assert_eq!(lines[1]["counts"]["not_sent"], 1);
    assert!(!output_dir.join(format!("{}.dcm", instance_uid(3))).exists());

    // The transfer syntax counts too: the file's is not one `listen` accepts.
    let listen = Listen::start(&[
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--transfer-syntaxes",
        "ExplicitVRLittleEndian",
    ]);
    let output = store(&["127.0.0.1", &listen.port(), &input.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(text(&output.stdout).contains(": not sent: no presentation context was accepted"));
}

#[test]
fn a_directory_is_walked_in_order_and_skips_what_is_no_instance() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("directory");
    let tree = dir.join("tree");
    ct_file(&tree.join("a").join("1.dcm"), 4);
    fs::write(tree.join("b.txt"), b"not DICOM").expect("writes the file");
    let dicomdir = part10(
        uids::MEDIA_STORAGE_DIRECTORY_STORAGE,
        &instance_uid(99),
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
        &explicit(tags::FILE_SET_ID, *b"CS", b"TEST"),
    );
    fs::create_dir_all(tree.join("c")).expect("makes the directory");
    fs::write(tree.join("c").join("DICOMDIR"), dicomdir).expect("writes the file");
    ct_file(&tree.join("z.dcm"), 5);
    let output_dir = dir.join("received");
    let listen = Listen::start(&["--output-dir", &output_dir.to_string_lossy()]);

    let output = store(&[
        "--format",
        "json",
        "127.0.0.1",
        &listen.port(),
        &tree.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let lines = json_lines(&output);
    let files: Vec<(String, String, String)> = lines
        .iter()
        .filter(|line| line["event"] == "instance")
        .map(|line| {
            let path = PathBuf::from(line["path"].as_str().expect("a path"));
            let relative = path.strip_prefix(&tree).expect("in the tree");
            (
                relative.to_string_lossy().replace('\\', "/"),
                line["result"].as_str().unwrap_or_default().to_owned(),
                line["reason"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let expected = [
        ("b.txt", "skipped", "not-part-10"),
        ("c/DICOMDIR", "skipped", "dicomdir"),
        ("a/1.dcm", "stored", ""),
        ("z.dcm", "stored", ""),
    ]
    .map(|(path, result, reason)| (path.to_owned(), result.to_owned(), reason.to_owned()));
    assert_eq!(files, expected);
    let summary = lines.last().expect("a summary");
    assert_eq!(summary["result"], "success");
    assert_eq!(summary["counts"]["stored"], 2);
    assert_eq!(summary["counts"]["skipped"], 2);
    assert_eq!(lines[1]["sop_class"], uids::MEDIA_STORAGE_DIRECTORY_STORAGE);
    for n in [4, 5] {
        assert!(output_dir.join(format!("{}.dcm", instance_uid(n))).exists());
    }

    // `DICM` and a File Meta Information that cannot be read: no skip, a failure.
    let mut broken = vec![0; 128];
    broken.extend_from_slice(b"DICM\x02\x00");
    fs::write(tree.join("d.dcm"), broken).expect("writes the file");
    let output = store(&["127.0.0.1", &listen.port(), &tree.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains(&format!(
            "{}: not sent: cannot open as a Part-10 file: ",
            tree.join("d.dcm").display()
        )),
        "{stdout}"
    );
    assert!(
        stdout.ends_with("\n2 stored, 0 failed, 1 not sent, 2 skipped\n"),
        "{stdout}"
    );
}

#[test]
fn a_named_file_that_cannot_be_opened_is_a_failure() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("named");
    let tree = dir.join("tree");
    fs::create_dir_all(&tree).expect("makes the directory");
    fs::write(tree.join("b.txt"), b"not DICOM").expect("writes the file");
    ct_file(&tree.join("z.dcm"), 11);
    let listen = Listen::start(&["--output-dir", &dir.join("received").to_string_lossy()]);

    let output = store(&[
        "127.0.0.1",
        &listen.port(),
        &tree.join("b.txt").to_string_lossy(),
        &tree.join("z.dcm").to_string_lossy(),
        &dir.join("missing.dcm").to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = text(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{stdout}");
    assert!(
        lines[0].starts_with(&format!(
            "{}: not sent: cannot open as a Part-10 file: ",
            tree.join("b.txt").display()
        )),
        "{stdout}"
    );
    assert!(
        lines[1].starts_with(&format!(
            "{}: not sent: cannot read: ",
            dir.join("missing.dcm").display()
        )),
        "{stdout}"
    );
    assert_eq!(
        lines[2],
        format!("{}: Success", tree.join("z.dcm").display())
    );
    assert_eq!(lines[3], "1 stored, 0 failed, 2 not sent, 0 skipped");

    // With --stop-on-failure, nothing is sent after such a file.
    let output = store(&[
        "--stop-on-failure",
        "127.0.0.1",
        &listen.port(),
        &tree.join("b.txt").to_string_lossy(),
        &tree.join("z.dcm").to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains(&format!(
            "{}: not sent: the run stopped before the instance was sent\n",
            tree.join("z.dcm").display()
        )),
        "{stdout}"
    );
}

#[test]
fn statuses_other_than_success_are_reported() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("statuses");
    let first = dir.join("1.dcm");
    let second = dir.join("2.dcm");
    ct_file(&first, 6);
    ct_file(&second, 7);

    let warning = InProcess::start(Status::from_code(0xB000));
    let output = store(&["127.0.0.1", &warning.port(), &first.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        text(&output.stdout),
        format!(
            "{}: Warning B000H Coercion of Data Elements: disk full\n\
             1 stored (1 with a warning), 0 failed, 0 not sent, 0 skipped\n",
            first.display()
        )
    );

    let failure = InProcess::start(Status::from_code(0xA700));
    let output = store(&[
        "--format",
        "json",
        "127.0.0.1",
        &failure.port(),
        &first.to_string_lossy(),
        &second.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let lines = json_lines(&output);
    for line in &lines[..2] {
        assert_eq!(line["result"], "failed", "{line}");
        assert_eq!(line["status"], 0xA700, "{line}");
        assert_eq!(line["error_comment"], "disk full", "{line}");
    }
    assert_eq!(lines[2]["result"], "failed");
    assert_eq!(lines[2]["counts"]["failed"], 2);

    let output = store(&[
        "--stop-on-failure",
        "127.0.0.1",
        &failure.port(),
        &first.to_string_lossy(),
        &second.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        text(&output.stdout),
        format!(
            "{}: Failure A700H Refused: Out of resources: disk full\n\
             {}: not sent: the run stopped before the instance was sent\n\
             0 stored, 1 failed, 1 not sent, 0 skipped\n",
            first.display(),
            second.display()
        )
    );
}

#[test]
fn a_malformed_sop_instance_uid_is_sent_as_stored_and_reported() {
    // Covers: REQ-TOOL-0006, REQ-SVC-0007
    let dir = scratch("malformed-uid");
    let file = dir.join("1.dcm");
    // An empty component (PS3.5 §9.1), as some files are stored with.
    let malformed = "1.2.826.0.1.3680043.9.9999.545..1";
    let bytes = part10(
        uids::CT_IMAGE_STORAGE,
        malformed,
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        &nonconformant_dataset(),
    );
    fs::write(&file, bytes).expect("writes the file");

    let peer = InProcess::start(Status::SUCCESS);
    let output = store(&["127.0.0.1", &peer.port(), &file.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        text(&output.stdout),
        format!(
            "{}: Success; with malformed SOP Instance UID {malformed} as stored: empty component \
             at offset 31\n\
             1 stored, 0 failed, 0 not sent, 0 skipped\n",
            file.display()
        )
    );

    let output = store(&[
        "--format",
        "json",
        "127.0.0.1",
        &peer.port(),
        &file.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let lines = json_lines(&output);
    assert_eq!(lines[0]["result"], "stored", "{}", lines[0]);
    assert_eq!(lines[0]["sop_instance"], malformed, "{}", lines[0]);
    assert_eq!(
        lines[0]["malformed_sop_instance"],
        "empty component at offset 31"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The conformance corpus cache, if there is one.
fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    dir.is_dir().then_some(dir)
}

/// A corpus file (`corpus/manifest.toml`), by its SHA-256, under which the cache keeps it, whose
/// Media Storage SOP Instance UID (0002,0003) has an empty component, and that UID.
const MALFORMED_UID: (&str, &str, &str) = (
    "gdcm/ExplicitVRforPublicElementsImplicitVRforShadowElements.dcm",
    "90a03cb556b00f9c589ece185696c190d7b9f5c0e0e553674af3f2c4de83614e",
    "1.2.826.0.1.3680043.2.1143..20060209004943657.84",
);

#[test]
fn a_corpus_file_with_a_malformed_sop_instance_uid_is_stored_byte_identical() {
    // Covers: REQ-TOOL-0006, REQ-SVC-0002, REQ-SVC-0006, REQ-SVC-0007
    // The owner's decision on #807: stored under its bytes, and reported.
    let (id, sha256, malformed) = MALFORMED_UID;
    let Some(corpus) = corpus_dir() else {
        eprintln!("no corpus cache: run `cargo xtask corpus fetch`, or set CORPUS_DIR");
        return;
    };
    let input = corpus.join(sha256);
    if !input.is_file() {
        eprintln!("{id} is not in the corpus cache");
        return;
    }
    let dir = scratch("malformed-uid-corpus");
    let output_dir = dir.join("received");
    let file = output_dir.join(format!("{malformed}.dcm"));
    let why = "empty component at offset 27";

    let listen = Listen::start(&["--output-dir", &output_dir.to_string_lossy()]);
    let output = store(&["127.0.0.1", &listen.port(), &input.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stored = listen.next("stored");
    assert_eq!(stored["status"], 0, "{stored}");
    assert_eq!(stored["sop_instance"], malformed, "{stored}");
    assert_eq!(stored["malformed_sop_instance"], why, "{stored}");
    assert_eq!(stored["path"], file.to_string_lossy().as_ref(), "{stored}");
    assert_eq!(stored["kept"], false, "{stored}");
    assert_eq!(dataset_of(&file), dataset_of(&input), "{id} byte for byte");
    drop(listen);

    let output_dir = dir.join("text");
    let file = output_dir.join(format!("{malformed}.dcm"));
    let (listen, _) = Listen::start_text(&["--output-dir", &output_dir.to_string_lossy()]);
    let output = store(&["127.0.0.1", &listen.port(), &input.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        listen.next_store_line(),
        format!(
            "[1] C-STORE {malformed}: Success, with malformed SOP Instance UID ({why}), stored \
             in {}",
            file.display()
        )
    );
    assert_eq!(dataset_of(&file), dataset_of(&input), "{id} byte for byte");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_malformed_sop_instance_uid_names_its_file_by_its_bytes_in_every_layout() {
    // Covers: REQ-TOOL-0006, REQ-SVC-0002, REQ-SVC-0006
    let dir = scratch("malformed-uid-names");
    let longest = format!("1..{}", "2".repeat(61));
    assert_eq!(longest.len(), 64);
    // `.dcm` after the bytes: never `.` or `..`, never a name that ends with a period.
    let malformed = [".", "..", "1..2", ".1.2", "1.2.", longest.as_str()];
    let inputs: Vec<_> = malformed
        .iter()
        .enumerate()
        .map(|(n, uid)| {
            let input = dir.join("in").join(format!("{n}.dcm"));
            fs::create_dir_all(input.parent().expect("a parent")).expect("makes the directory");
            let bytes = part10(
                uids::CT_IMAGE_STORAGE,
                uid,
                uids::IMPLICIT_VR_LITTLE_ENDIAN,
                &nonconformant_dataset(),
            );
            fs::write(&input, bytes).expect("writes the file");
            input
        })
        .collect();
    let output_dir = dir.join("received");
    let listen = Listen::start(&["--output-dir", &output_dir.to_string_lossy()]);
    for (uid, input) in malformed.iter().zip(&inputs) {
        let output = store(&["127.0.0.1", &listen.port(), &input.to_string_lossy()]);
        assert_eq!(output.status.code(), Some(0), "{uid}: {output:?}");
        let stored = listen.next("stored");
        let file = output_dir.join(format!("{uid}.dcm"));
        assert_eq!(stored["status"], 0, "{uid}: {stored}");
        assert_eq!(stored["sop_instance"], *uid, "{stored}");
        let why = dcmkit::core::Uid::new(uid)
            .expect_err("malformed")
            .to_string();
        assert_eq!(stored["malformed_sop_instance"], why.as_str(), "{stored}");
        assert_eq!(stored["path"], file.to_string_lossy().as_ref(), "{stored}");
        assert_eq!(dataset_of(&file), nonconformant_dataset(), "{uid}");
    }
    let mut names: Vec<_> = fs::read_dir(&output_dir)
        .expect("reads")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    let mut expected: Vec<_> = malformed.iter().map(|uid| format!("{uid}.dcm")).collect();
    expected.sort();
    assert_eq!(names, expected);
    drop(listen);

    // The layouts that read the data set use the same file name.
    let uid = "1.2.826.0.1.3680043.9.9999.545..807";
    let study = "1.2.826.0.1.3680043.9.9999.545.807";
    let mut dataset = implicit(tags::PATIENT_NAME, b"DOE^JANE");
    dataset.extend(implicit(tags::STUDY_INSTANCE_UID, &uid_value(study)));
    let input = dir.join("study.dcm");
    let bytes = part10(
        uids::CT_IMAGE_STORAGE,
        uid,
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        &dataset,
    );
    fs::write(&input, bytes).expect("writes the file");
    for (layout, folder) in [("study", study), ("patient", "DOE%5EJANE")] {
        let output_dir = dir.join(layout);
        let listen = Listen::start(&[
            "--output-dir",
            &output_dir.to_string_lossy(),
            "--naming",
            layout,
        ]);
        let output = store(&["127.0.0.1", &listen.port(), &input.to_string_lossy()]);
        assert_eq!(output.status.code(), Some(0), "{layout}: {output:?}");
        let stored = listen.next("stored");
        let file = output_dir.join(folder).join(format!("{uid}.dcm"));
        assert_eq!(stored["path"], file.to_string_lossy().as_ref(), "{stored}");
        assert_eq!(
            stored["malformed_sop_instance"], "empty component at offset 31",
            "{stored}"
        );
        assert_eq!(dataset_of(&file), dataset, "{layout}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_rejected_association_exits_with_3() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("rejected");
    let input = dir.join("ct.dcm");
    ct_file(&input, 8);
    let listen = Listen::start(&[
        "--require-called-ae",
        "--ae-title",
        "SCP",
        "--output-dir",
        &dir.join("received").to_string_lossy(),
    ]);
    let output = store(&[
        "--called-ae",
        "OTHER",
        "127.0.0.1",
        &listen.port(),
        &input.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let rejection = "rejected-permanent by the service-user: called-AE-title-not-recognized";
    assert_eq!(
        text(&output.stdout),
        format!(
            "{}: not sent: {rejection}\n0 stored, 0 failed, 1 not sent, 0 skipped\n",
            input.display()
        )
    );
    assert_eq!(
        text(&output.stderr),
        format!("dcmkit store: rejected: {rejection}\n")
    );

    let output = store(&[
        "--format",
        "json",
        "--called-ae",
        "OTHER",
        "127.0.0.1",
        &listen.port(),
        &input.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let lines = json_lines(&output);
    assert_eq!(lines[0]["reason"], "rejected");
    assert_eq!(lines[0]["rejection"]["result"], "rejected-permanent");
    assert_eq!(lines[0]["rejection"]["source"], "service-user");
    assert_eq!(lines[1]["result"], "rejected");
    assert_eq!(lines[1]["message"], rejection);
}

#[test]
fn no_listener_exits_with_5() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("no-listener");
    let input = dir.join("ct.dcm");
    ct_file(&input, 9);
    let port = closed_port();
    let output = store(&[
        "--format",
        "json",
        "127.0.0.1",
        &port,
        &input.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let lines = json_lines(&output);
    assert_eq!(lines[0]["result"], "not-sent");
    assert_eq!(lines[0]["reason"], "refused");
    assert_eq!(lines[1]["result"], "refused");
    assert!(
        lines[1]["message"]
            .as_str()
            .expect("a message")
            .starts_with(&format!("cannot connect to 127.0.0.1:{port}: ")),
        "{}",
        lines[1]
    );

    let output = store(&["127.0.0.1", &port, &input.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(
        text(&output.stderr).starts_with("dcmkit store: refused: cannot connect to "),
        "{output:?}"
    );
}

#[test]
fn listen_logs_text_for_a_store_and_needs_the_output_dir_for_its_options() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("listen-text");
    let input = dir.join("ct.dcm");
    ct_file(&input, 10);
    let output_dir = dir.join("received");
    let (listen, first) = Listen::start_text(&["--output-dir", &output_dir.to_string_lossy()]);
    assert!(
        first.ends_with(&format!(
            " as DCMKIT, storing into {}",
            output_dir.display()
        )),
        "{first}"
    );
    let output = store(&["127.0.0.1", &listen.port(), &input.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let file = output_dir.join(format!("{}.dcm", instance_uid(10)));
    assert_eq!(
        listen.next_store_line(),
        format!(
            "[1] C-STORE {}: Success, stored in {}",
            instance_uid(10),
            file.display()
        )
    );

    for (option, value) in [
        ("--sop-classes", "CTImageStorage"),
        ("--transfer-syntaxes", "ExplicitVRLittleEndian"),
        ("--on-collision", "keep"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .args(["listen", option, value, "0"])
            .output()
            .expect("runs dcmkit listen");
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            text(&output.stderr)
                .starts_with(&format!("dcmkit listen: {option} needs --output-dir")),
            "{output:?}"
        );
    }
}

/// Sends instance `n` from `input` as `calling` to a `dcmkit listen` with `listen_args`, called
/// as `called`, and waits for its `stored` event.
fn send_as(listen: &Listen, calling: &str, called: &str, input: &Path) -> Value {
    let output = store(&[
        "--ae-title",
        calling,
        "--called-ae",
        called,
        "127.0.0.1",
        &listen.port(),
        &input.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    listen.next("stored")
}

#[test]
fn naming_lays_the_files_out_per_layout() {
    // Covers: REQ-TOOL-0006
    let uid = instance_uid(20);
    let class = uids::CT_IMAGE_STORAGE;
    for (layout, expected) in [
        ("flat", format!("{uid}.dcm")),
        ("sop-class", format!("{class}/{uid}.dcm")),
        ("calling-ae", format!("STORESCU/{uid}.dcm")),
        ("called-ae", format!("PACS/{uid}.dcm")),
        (
            "calling-ae-sop-class",
            format!("STORESCU/{class}/{uid}.dcm"),
        ),
    ] {
        let dir = scratch(&format!("naming-{layout}"));
        let input = dir.join("ct.dcm");
        ct_file(&input, 20);
        let output_dir = dir.join("received");
        let listen = Listen::start(&[
            "--output-dir",
            &output_dir.to_string_lossy(),
            "--naming",
            layout,
        ]);
        // The first event is `listening`, with the layout.
        send_as(&listen, "STORESCU", "PACS", &input);
        let received = output_dir.join(&expected);
        assert_eq!(dataset_of(&received), nonconformant_dataset(), "{layout}");
    }
}

#[test]
fn naming_is_shown_in_the_listening_event() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("naming-listening");
    let output_dir = dir.join("received");
    let listen_args = [
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--naming",
        "called-ae",
    ];
    let mut child = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(["listen", "--bind", "127.0.0.1", "--format", "json"])
        .args(listen_args)
        .arg("0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("runs dcmkit listen");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    let first: Value =
        serde_json::from_str(&lines.next().expect("a line").expect("text")).expect("json");
    assert_eq!(first["event"], "listening");
    assert_eq!(first["naming"], "called-ae");
    let _ = child.kill();
    let _ = child.wait();

    // The text line: the layout is named unless it is `flat`, whose line is as it was.
    for (naming, suffix) in [("sop-class", " named by sop-class"), ("flat", "")] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .args(["listen", "--bind", "127.0.0.1", "--output-dir"])
            .arg(&output_dir)
            .args(["--naming", naming, "0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("runs dcmkit listen");
        let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
        let first = lines.next().expect("a line").expect("text");
        assert!(
            first.ends_with(&format!(", storing into {}{suffix}", output_dir.display())),
            "{first}"
        );
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[test]
fn naming_escapes_hostile_ae_titles() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("naming-hostile");
    let input = dir.join("ct.dcm");
    ct_file(&input, 21);
    let output_dir = dir.join("received");
    let listen = Listen::start(&[
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--naming",
        "calling-ae",
        "--on-collision",
        "unique",
    ]);
    let uid = instance_uid(21);
    for (calling, directory) in [
        ("../..", "%2E%2E%2F%2E%2E"),
        ("..", "%2E%2E"),
        ("a b/c:d", "a%20b%2Fc%3Ad"),
        ("CON", "%43ON"),
        ("lpt1", "%6Cpt1"),
        ("trail.", "trail%2E"),
    ] {
        let stored = send_as(&listen, calling, "PACS", &input);
        assert_eq!(stored["status"], 0, "{calling}: {stored}");
        let received = output_dir.join(directory).join(format!("{uid}.dcm"));
        assert_eq!(dataset_of(&received), nonconformant_dataset(), "{calling}");
    }
    // Nothing was written beside, or above, the output directory.
    let names: Vec<_> = fs::read_dir(&dir)
        .expect("reads")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn naming_needs_the_output_dir_and_a_known_layout() {
    // Covers: REQ-TOOL-0006
    for (args, message) in [
        (vec!["--naming", "flat", "0"], "--naming needs --output-dir"),
        (
            vec!["--output-dir", "in", "--naming", "study-series", "0"],
            "unknown naming layout study-series",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .arg("listen")
            .args(&args)
            .output()
            .expect("runs dcmkit listen");
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            text(&output.stderr).starts_with(&format!("dcmkit listen: {message}")),
            "{output:?}"
        );
    }
}

/// A conformant data set in Implicit VR Little Endian, in UTF-8 (PS3.5 §6.1.2.5.3): `filler`
/// bytes of an Institution Name (0008,0080) before the Patient's Name `patient` (0010,0010) if
/// given, and the Study Instance UID `study` (0020,000D) if given.
fn sorted_dataset(patient: Option<&str>, study: Option<&str>, filler: usize) -> Vec<u8> {
    let mut dataset = implicit(tags::SPECIFIC_CHARACTER_SET, b"ISO_IR 192");
    if filler > 0 {
        dataset.extend(implicit(tags::INSTITUTION_NAME, &vec![b'X'; filler]));
    }
    if let Some(patient) = patient {
        let mut value = patient.as_bytes().to_vec();
        if value.len() % 2 == 1 {
            value.push(b' ');
        }
        dataset.extend(implicit(tags::PATIENT_NAME, &value));
    }
    if let Some(study) = study {
        dataset.extend(implicit(tags::STUDY_INSTANCE_UID, &uid_value(study)));
    }
    dataset
}

/// Stores instance `n` with `dataset` to `listen`, and gives the path of the file it wrote.
fn send_dataset(listen: &Listen, dir: &Path, n: u32, dataset: &[u8]) -> PathBuf {
    let input = dir.join(format!("in-{n}.dcm"));
    fs::write(
        &input,
        part10(
            uids::CT_IMAGE_STORAGE,
            &instance_uid(n),
            uids::IMPLICIT_VR_LITTLE_ENDIAN,
            dataset,
        ),
    )
    .expect("writes the file");
    let stored = send_as(listen, "STORESCU", "PACS", &input);
    assert_eq!(stored["status"], 0, "{stored}");
    PathBuf::from(stored["path"].as_str().expect("a path"))
}

#[test]
fn naming_by_study_files_under_the_study_uid() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("naming-study");
    let output_dir = dir.join("received");
    let listen = Listen::start(&[
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--naming",
        "study",
    ]);
    let study = "1.2.826.0.1.3680043.9.9999.545.1000";
    let path = send_dataset(&listen, &dir, 30, &sorted_dataset(None, Some(study), 0));
    assert_eq!(
        path,
        output_dir
            .join(study)
            .join(format!("{}.dcm", instance_uid(30)))
    );
    assert!(path.is_file());
    // Another instance of the study goes beside it.
    let beside = send_dataset(&listen, &dir, 31, &sorted_dataset(None, Some(study), 0));
    assert_eq!(beside.parent(), path.parent());
    // No Study Instance UID, or one that is no UID: the fallback.
    for (n, dataset) in [
        (32, sorted_dataset(None, None, 0)),
        (33, sorted_dataset(None, Some("../../x"), 0)),
        (34, sorted_dataset(None, Some("1.2.04"), 0)),
        // The read is cut short at the limit of 1 MiB, before the Study Instance UID.
        (35, sorted_dataset(None, Some(study), 1_100_000)),
    ] {
        let path = send_dataset(&listen, &dir, n, &dataset);
        assert_eq!(
            path,
            output_dir
                .join("unsorted")
                .join(format!("{}.dcm", instance_uid(n))),
            "{n}"
        );
        assert!(path.is_file(), "{n}");
    }
}

#[test]
fn naming_by_patient_files_under_the_escaped_name() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("naming-patient");
    let output_dir = dir.join("received");
    let listen = Listen::start(&[
        "--output-dir",
        &output_dir.to_string_lossy(),
        "--naming",
        "patient",
        "--on-collision",
        "unique",
    ]);
    for (n, patient, folder) in [
        (40, Some("Doe^John"), "Doe%5EJohn"),
        (
            41,
            Some("Doe^John=\u{5c71}\u{7530}^\u{592a}\u{90ce}"),
            "Doe%5EJohn%3D\u{5c71}\u{7530}%5E\u{592a}\u{90ce}",
        ),
        (42, Some("../.."), "%2E%2E%2F%2E%2E"),
        (43, Some("a b/c:d"), "a%20b%2Fc%3Ad"),
        (44, Some("CON"), "%43ON"),
        (45, Some("unsorted"), "%75nsorted"),
        // The fallback: absent, blank, too long for a name, or the read cut short.
        (46, None, "unsorted"),
        (47, Some("   "), "unsorted"),
        (48, Some(&"\u{5c71}".repeat(100)), "unsorted"),
    ] {
        let path = send_dataset(&listen, &dir, n, &sorted_dataset(patient, None, 0));
        assert_eq!(
            path,
            output_dir
                .join(folder)
                .join(format!("{}.dcm", instance_uid(n))),
            "{n}"
        );
        assert!(path.is_file(), "{n}");
    }
    let path = send_dataset(
        &listen,
        &dir,
        49,
        &sorted_dataset(Some("Doe^John"), None, 1_100_000),
    );
    assert_eq!(
        path,
        output_dir
            .join("unsorted")
            .join(format!("{}.dcm", instance_uid(49)))
    );
    // Nothing was written beside, or above, the output directory.
    let names: Vec<_> = fs::read_dir(&dir)
        .expect("reads")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert!(names.len() > 1, "{names:?}");
    assert!(
        fs::read_dir(&output_dir)
            .expect("reads")
            .all(|entry| entry.expect("an entry").path().is_dir())
    );
}

#[test]
fn naming_by_study_and_patient_is_shown_in_the_listening_event() {
    // Covers: REQ-TOOL-0006
    let dir = scratch("naming-study-listening");
    let output_dir = dir.join("received");
    for layout in ["study", "patient"] {
        let listen = Listen::spawn(&[
            "--format",
            "json",
            "--output-dir",
            &output_dir.to_string_lossy(),
            "--naming",
            layout,
        ]);
        assert_eq!(listen.event()["naming"], layout);
    }
}

// --- Transcoding ---

/// Writes a grayscale Secondary Capture of instance `n`, 32 by 32 pixels of `bits` bits, in Explicit VR
/// Little Endian into `dir`.
fn image_file(dir: &Path, n: u32, bits: u16) -> PathBuf {
    let mut image = Dataset::new();
    for (tag, value) in [
        (tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
        (tags::SOP_INSTANCE_UID, &instance_uid(n)),
        (tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2"),
    ] {
        image.set_str(tag, value).expect("a value");
    }
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, 32),
        (tags::COLUMNS, 32),
        (tags::BITS_ALLOCATED, bits),
        (tags::BITS_STORED, bits),
        (tags::HIGH_BIT, bits - 1),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        image.set_u16s(tag, &[value]).expect("a value");
    }
    let len = 1024 * usize::from(bits / 8);
    // Unlike its neighbors, so that the quality tells.
    let pixels: Vec<u8> = (0..len)
        .map(|at| (at * 73 % 251).to_le_bytes()[0])
        .collect();
    let vr = if bits > 8 { Vr::Ow } else { Vr::Ob };
    image.insert(DataElement::bytes(tags::PIXEL_DATA, vr, pixels));
    let file = DicomFile::new(FileMeta::new(Dataset::new()), image);
    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    let written = write_file(&file, explicit, WriteOptions::new()).expect("written");
    let path = dir.join(format!("{n}.dcm"));
    fs::write(&path, written.bytes).expect("writes the file");
    path
}

/// The first value of `tag` in the file at `path`.
fn value_in(path: &Path, tag: Tag) -> String {
    let bytes = fs::read(path).expect("reads the file");
    let file = read_file(&bytes).expect("a file");
    let element = file.dataset.get(tag).expect("the element");
    element.strings().expect("text").remove(0).into_owned()
}

/// `path` as an argument.
fn arg(path: &Path) -> &str {
    path.to_str().expect("UTF-8")
}

// Covers: REQ-TOOL-0012, REQ-SVC-0008
#[test]
fn an_instance_not_accepted_as_stored_is_transcoded_and_reported() {
    let dir = scratch("transcode");
    let input = dir.join("in");
    fs::create_dir_all(&input).expect("makes the directory");
    let eight = image_file(&input, 1, 8);
    let before = fs::read(&eight).expect("reads the file");
    image_file(&input, 2, 16);
    let received = dir.join("received");
    let listen = Listen::start(&[
        "--output-dir",
        arg(&received),
        "--transfer-syntaxes=JPEGBaseline8Bit,RLELossless",
    ]);
    let run =
        |options: &[&str]| store(&[options, &["127.0.0.1", &listen.port(), arg(&input)]].concat());
    let sent_in = format!(
        "--transfer-syntaxes=JPEGBaseline8Bit,{}",
        uids::RLE_LOSSLESS
    );
    let sent_in = sent_in.as_str();

    // Without loss, although a lossy one is preferred.
    let output = run(&[sent_in]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let first = format!(
        "{}: Success; sent in RLELossless ({})\n",
        eight.display(),
        uids::RLE_LOSSLESS
    );
    let printed = text(&output.stdout);
    assert!(printed.starts_with(&first), "{printed}");
    assert!(printed.ends_with("2 stored, 0 failed, 0 not sent, 0 skipped\n"));
    let copy = received.join(format!("{}.dcm", instance_uid(1)));
    assert_eq!(value_in(&copy, tags::SOP_INSTANCE_UID), instance_uid(1));

    // With loss, but for the image JPEG Baseline cannot hold.
    let output = run(&["--format=json", sent_in, "--allow-lossy"]);
    assert_eq!(output.status.code(), Some(0));
    let events = json_lines(&output);
    let (lossy, lossless) = (&events[0], &events[1]);
    assert_eq!(lossy["result"], "stored", "{lossy}");
    // Those of the file, as ever.
    assert_eq!(lossy["sop_instance"], instance_uid(1));
    assert_eq!(lossy["transfer_syntax"], uids::EXPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(lossy["sent_transfer_syntax"], uids::JPEG_BASELINE8_BIT);
    let new = lossy["sent_sop_instance"].as_str().expect("a UID");
    assert_ne!(new, instance_uid(1));
    let copy = received.join(format!("{new}.dcm"));
    assert_eq!(value_in(&copy, tags::SOP_INSTANCE_UID), new);
    assert_eq!(value_in(&copy, tags::LOSSY_IMAGE_COMPRESSION), "01");
    assert_eq!(lossless["sent_transfer_syntax"], uids::RLE_LOSSLESS);
    assert_eq!(lossless.get("sent_sop_instance"), None, "{lossless}");
    assert_eq!(fs::read(&eight).expect("reads the file"), before);

    // The line of a lossy copy, and the quality.
    let sizes = ["5", "100"].map(|quality| {
        let options = [sent_in, "--allow-lossy", "--jpeg-quality", quality];
        let output = store(&[&options[..], &["127.0.0.1", &listen.port(), arg(&eight)]].concat());
        let printed = text(&output.stdout);
        let line = printed.lines().next().expect("a line");
        let (said, new) = line
            .rsplit_once(" as new SOP Instance UID ")
            .unwrap_or_else(|| panic!("{line}"));
        let expected = format!(
            "Success; sent in JPEGBaseline8Bit ({}), compressed with loss,",
            uids::JPEG_BASELINE8_BIT
        );
        assert!(said.ends_with(&expected), "{line}");
        let copy = received.join(format!("{new}.dcm"));
        fs::metadata(copy).expect("the copy").len()
    });
    assert!(sizes[0] < sizes[1], "{sizes:?}");
}

// Covers: REQ-TOOL-0012, REQ-SVC-0008
#[test]
fn an_instance_that_cannot_be_transcoded_is_not_sent_for_a_reason_of_its_own() {
    let dir = scratch("transcode-refused");
    let secondary_capture = uids::SECONDARY_CAPTURE_IMAGE_STORAGE;
    let native = image_file(&dir, 1, 8);
    let foreign = dir.join("2.dcm");
    // JPEG 2000 Part 2, which has no decoder.
    let undecodable = part10(
        secondary_capture,
        &instance_uid(2),
        uids::JPEG2000MC,
        &[0; 8],
    );
    fs::write(&foreign, undecodable).expect("writes the file");
    let sixteen = image_file(&dir, 3, 16);
    let received = dir.join("received");
    let listen = Listen::start(&[
        "--output-dir",
        arg(&received),
        "--transfer-syntaxes=JPEGBaseline8Bit",
    ]);
    for (path, options, reason, message) in [
        (
            &native,
            &["--transfer-syntaxes=RLELossless"][..],
            "no-target-accepted",
            "nor in a transfer syntax to transcode into",
        ),
        (
            &native,
            &["--transfer-syntaxes=RLELossless,JPEGBaseline8Bit"],
            "lossy-not-allowed",
            "; --allow-lossy allows it",
        ),
        (
            &foreign,
            &["--transfer-syntaxes=JPEGBaseline8Bit"],
            "not-decodable",
            uids::JPEG2000MC,
        ),
        (
            &sixteen,
            &["--transfer-syntaxes=JPEGBaseline8Bit", "--allow-lossy"],
            "transcoding-failed",
            "cannot be encoded: ",
        ),
        // Without the option, what it was.
        (
            &native,
            &[],
            "not-accepted",
            "no presentation context was accepted for",
        ),
    ] {
        let port = listen.port();
        let to = ["--format=json", "127.0.0.1", &port, arg(path)];
        let output = store(&[options, &to].concat());
        assert_eq!(output.status.code(), Some(1), "{reason}");
        let event = json_lines(&output).remove(0);
        assert_eq!(event["result"], "not-sent", "{event}");
        assert_eq!(event["reason"], reason, "{event}");
        let said = event["message"].as_str().expect("a message");
        assert!(said.contains(message), "{said}");
        assert_eq!(event.get("sent_transfer_syntax"), None, "{event}");
    }
}

// Covers: REQ-TOOL-0012, REQ-CODEC-0007
#[test]
fn a_copy_in_jpeg_ls_has_the_samples_of_the_file() {
    has_the_samples("transcode-jpeg-ls", "JPEGLSLossless", uids::JPEGLS_LOSSLESS);
}

// Covers: REQ-TOOL-0012, REQ-CODEC-0008
#[test]
fn a_copy_in_jpeg_2000_has_the_samples_of_the_file() {
    has_the_samples(
        "transcode-jpeg-2000",
        "JPEG2000Lossless",
        uids::JPEG2000_LOSSLESS,
    );
}

/// Sends images as copies in the lossless transfer syntax `uid`, whose keyword is `name`, and checks what
/// arrives.
fn has_the_samples(directory: &str, name: &str, uid: &str) {
    let dir = scratch(directory);
    let input = dir.join("in");
    fs::create_dir_all(&input).expect("makes the directory");
    let images = [(1, 8), (2, 16)].map(|(n, bits)| image_file(&input, n, bits));
    let received = dir.join("received");
    let list = format!("--transfer-syntaxes={name}");
    let listen = Listen::start(&["--output-dir", arg(&received), &list]);
    let port = listen.port();
    let output = store(&[&list, "127.0.0.1", &port, arg(&input)]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let printed = text(&output.stdout);
    let sent = format!("Success; sent in {name} ({uid})");
    assert_eq!(printed.matches(&sent).count(), 2, "{printed}");
    for (n, original) in (1..).zip(&images) {
        let copy = fs::read(received.join(format!("{}.dcm", instance_uid(n)))).expect("stored");
        let copy = read_file(&copy).expect("a file");
        let syntax = copy.meta.transfer_syntax().expect("a known one");
        assert_eq!(syntax.uid(), uid);
        let native = dcmkit::codecs::Transcoder::default()
            .transcode(&copy, TransferSyntax::ExplicitVrLittleEndian)
            .expect("decoded");
        let native = read_file(&native.bytes).expect("a file");
        let original = fs::read(original).expect("reads the file");
        let original = read_file(&original).expect("a file");
        assert_eq!(
            native.dataset.get(tags::PIXEL_DATA),
            original.dataset.get(tags::PIXEL_DATA),
            "{n}"
        );
    }
}

// Covers: REQ-TOOL-0012
#[test]
fn what_store_cannot_transcode_into_is_a_usage_error_before_anything_is_read_or_sent() {
    // Neither the file nor the peer is there.
    let to = ["127.0.0.1", &closed_port(), "no-such-file.dcm"];
    for (options, message) in [
        (
            &["--transfer-syntaxes=JPEG2000"][..],
            "there is no encoder for the transfer syntax 1.2.840.10008.",
        ),
        (
            &["--transfer-syntaxes=JPEGLSNearLossless"],
            "there is no encoder for the transfer syntax 1.2.840.10008.",
        ),
        (
            &["--transfer-syntaxes=1.2.3.4"],
            "unknown transfer syntax 1.2.3.4",
        ),
        (
            &["--allow-lossy"],
            "--allow-lossy needs --transfer-syntaxes",
        ),
    ] {
        let output = store(&[options, &to].concat());
        assert_eq!(output.status.code(), Some(2), "{options:?}");
        assert_eq!(text(&output.stdout), "");
        let said = text(&output.stderr);
        assert!(said.contains(message), "{said}");
    }
}

/// An SCP that answers as `Scp` does, and aborts the association once it has received a request.
struct Aborting(Scp);

impl Handler for Aborting {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        self.0.answer(connection, request).await
    }

    async fn serve<S>(&self, _: &Connection, association: &mut Association<S>, _: &Shutdown)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    {
        let _ = association.receive().await;
        let _ = association.abort_in_place().await;
    }
}

// Covers: REQ-TOOL-0012
#[test]
fn a_copy_without_a_response_is_not_said_to_be_unsent() {
    let dir = scratch("transcode-aborted");
    let image = image_file(&dir, 1, 8);
    let explicit = dcmkit::core::Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN).expect("a UID");
    let lossless = dcmkit::core::Uid::new(uids::RLE_LOSSLESS).expect("a UID");
    let sent = |accepted, options: &[&str]| {
        let storage = Storage::new(Answering(Status::SUCCESS)).with_transfer_syntaxes([accepted]);
        let scp = Scp::new(Implementation::LIBRARY).with_service(storage);
        let scp = InProcess::serving(Aborting(scp));
        let output = store(&[options, &["127.0.0.1", &scp.port(), arg(&image)]].concat());
        assert_eq!(output.status.code(), Some(4), "{}", text(&output.stderr));
        text(&output.stdout)
            .lines()
            .next()
            .expect("a line")
            .to_owned()
    };
    let why = "the peer aborted the association by the service-user before it responded";
    let path = image.display();
    assert_eq!(
        sent(lossless, &["--transfer-syntaxes=RLELossless"]),
        format!(
            "{path}: no response: {why}; the copy it began to send is in RLELossless ({})",
            uids::RLE_LOSSLESS
        )
    );
    // One sent as it is stored has the line it always had, with the option too.
    for options in [&["--transfer-syntaxes=RLELossless"][..], &[]] {
        assert_eq!(sent(explicit, options), format!("{path}: not sent: {why}"));
    }
}
