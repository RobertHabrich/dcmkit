//! The Storage SCP: the default handler, which writes Part-10 files, against the Storage SCU over
//! 127.0.0.1, and over connections in memory for what the SCU cannot send: hostile SOP Instance
//! UIDs, a transfer cut off, a large instance; collisions, custom handlers and naming policies.
//!
//! The timers are real, and short: a paused clock would run ahead while the runtime waits for a
//! socket.

// Under Miri, which runs code many times slower, the real timers of these tests would run out
// before what they wait for, and it cannot open sockets or run the blocking pool of tokio::fs;
// the library has no `unsafe` for it to check.
#![cfg(not(miri))]

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use dcmkit::core::{Tag, Uid, UidError, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::net::association::{Association, AssociationOptions, Incoming, Message, Received};
use dcmkit::net::dimse::{
    CStoreRq, Command, CommandSet, Detail, ErrorComment, Priority, Status, StatusDetail,
};
use dcmkit::net::negotiation::{Answer, AssociationRequest, Name, ProposedContext};
use dcmkit::net::server::{Connection, Handler, Server, ServerOptions, Shutdown, ShutdownTrigger};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::parser::{Implementation, ReadOptions, read_file_header_from};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{
    self, Collision, CutShort, Directory, Instance, Naming, NamingInput, Outcome, Placement,
    SafePath, Storage, StoreHandler, StoreResponse, StoreScu, Stored,
};
use tokio::io::{AsyncRead, AsyncReadExt, DuplexStream, ReadBuf};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// How long a test waits for what must happen soon, before it fails.
const PATIENCE: Duration = Duration::from_secs(30);

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

/// A made-up UID under a test root, numbered `n`.
fn made_up(n: usize) -> Uid {
    uid(&format!("1.2.826.0.1.3680043.9.9999.541.{n}"))
}

/// The SCU's implementation.
fn scu_identity() -> Implementation {
    Implementation::new("1.2.3", "ACME_SCU").expect("an identity")
}

/// The SCP's implementation, the writer of the files.
fn scp_identity() -> Implementation {
    Implementation::new("1.2.826.0.1.3680043.9.9999.541", "ACME_SCP").expect("an identity")
}

fn scu() -> StoreScu {
    StoreScu::new(
        scu_identity(),
        "STORE_SCU".parse().expect("a title"),
        "STORE_SCP".parse().expect("a title"),
    )
}

fn connection() -> Connection {
    Connection::new(7, SocketAddr::from(([127, 0, 0, 1], 104)))
}

/// Runs `future`, failing the test if it takes longer than [`PATIENCE`].
async fn soon<F: Future>(future: F) -> F::Output {
    timeout(PATIENCE, future).await.expect("in time")
}

/// A directory of its own in the temporary directory, removed when dropped: `base`, with the
/// directory the SCP writes into, `base/store`, made by the SCP.
struct TempDir {
    base: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("dcmkit-541-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("a directory");
        Self { base }
    }

    /// The directory the SCP writes into.
    fn store(&self) -> PathBuf {
        self.base.join("store")
    }

    /// The names of what is in `base`, and in `base/store` and below, relative to `base`, in
    /// order.
    fn contents(&self) -> Vec<String> {
        let mut names = Vec::new();
        list(&self.base, &self.base, &mut names);
        names.sort();
        names
    }
}

fn list(base: &Path, dir: &Path, names: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("readable") {
        let path = entry.expect("an entry").path();
        let relative = path.strip_prefix(base).expect("below");
        names.push(relative.to_string_lossy().replace('\\', "/"));
        if path.is_dir() {
            list(base, &path, names);
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// A data set of the CT Image Storage SOP Class, SOP Instance `n`, with `patient` as its
/// Patient's Name.
fn ct_dataset(n: usize, patient: &str) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset
        .set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
        .set_uid(tags::SOP_INSTANCE_UID, made_up(n).as_str())
        .expect("a UID");
    dataset.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        patient.as_bytes().to_vec(),
    ));
    dataset
}

fn ct(n: usize, patient: &str, transfer_syntax: TransferSyntax) -> Instance {
    Instance::from_dataset(&ct_dataset(n, patient), transfer_syntax).expect("an instance")
}

/// The data set of `instance`, as it is sent.
async fn data_of(instance: &Instance) -> Vec<u8> {
    let mut data = Vec::new();
    instance
        .data()
        .await
        .expect("opened")
        .read_to_end(&mut data)
        .await
        .expect("read");
    data
}

/// A server running `handler` on 127.0.0.1, until the sender is used or dropped.
struct Running {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<()>,
}

impl Running {
    async fn start(handler: impl Handler) -> Self {
        let server = Server::bind("127.0.0.1:0", ServerOptions::new())
            .await
            .expect("a port");
        let address = server.local_addr().expect("its address");
        let (stop, stopped) = oneshot::channel::<()>();
        let serving = tokio::spawn(server.serve(handler, async {
            let _ = stopped.await;
        }));
        Self {
            address,
            stop,
            serving,
        }
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        soon(self.serving).await.expect("the server ends");
    }
}

/// Every outcome of sending `instances` with `scu` to `address`.
async fn run(scu: &StoreScu, address: SocketAddr, instances: Vec<Instance>) -> Vec<Outcome> {
    let mut run = scu.run(address, instances);
    let mut outcomes = Vec::new();
    while let Some(outcome) = soon(run.next()).await {
        outcomes.push(outcome);
    }
    outcomes
}

/// Sends `instances` to a Storage SCP with `handler` on a server, and returns their outcomes.
async fn send_to(handler: impl StoreHandler, instances: Vec<Instance>) -> Vec<Outcome> {
    let server = Running::start(Scp::new(scp_identity()).with_service(Storage::new(handler))).await;
    let outcomes = run(&scu(), server.address, instances).await;
    server.stop().await;
    outcomes
}

/// The value of `tag` in the File Meta Information of the file at `path`, without its padding.
fn meta_value(path: &Path, tag: Tag) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).expect("the file");
    let header = read_file_header_from(&mut file, ReadOptions::new()).expect("a header");
    let value = header.meta.elements().get(tag)?.value_bytes()?.to_vec();
    let end = value
        .iter()
        .rposition(|&b| b != 0 && b != b' ')
        .map_or(0, |last| last + 1);
    Some(value[..end].to_vec())
}

/// The data set of the file at `path`: what follows its File Meta Information.
fn dataset_of(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path).expect("the file");
    let header =
        read_file_header_from(&mut io::Cursor::new(&bytes), ReadOptions::new()).expect("a header");
    assert!(header.warnings.is_empty(), "{:?}", header.warnings);
    bytes[usize::try_from(header.dataset_start).expect("fits")..].to_vec()
}

// --- The default handler ---

// Covers: REQ-SVC-0002
#[tokio::test]
async fn the_default_handler_writes_part10_files_holding_the_data_set_byte_for_byte() {
    let dir = TempDir::new();
    let instances = vec![
        ct(1, "DOE^JOHN", TransferSyntax::ExplicitVrLittleEndian),
        ct(2, "DOE^JANE", TransferSyntax::ImplicitVrLittleEndian),
        ct(
            3,
            "ROE^RICHARD",
            TransferSyntax::DeflatedExplicitVrLittleEndian,
        ),
    ];
    let outcomes = send_to(Directory::new(dir.store()), instances.clone()).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");

    for instance in &instances {
        let path = dir.store().join(format!("{}.dcm", instance.sop_instance()));
        assert_eq!(dataset_of(&path), data_of(instance).await, "byte for byte");
        let meta = |tag| meta_value(&path, tag).unwrap_or_else(|| panic!("{tag} in the meta"));
        assert_eq!(meta(tags::FILE_META_INFORMATION_VERSION), [0x00, 0x01]);
        assert_eq!(
            meta(tags::MEDIA_STORAGE_SOP_CLASS_UID),
            uids::CT_IMAGE_STORAGE.as_bytes()
        );
        assert_eq!(
            meta(tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
            instance.sop_instance().as_bytes()
        );
        assert_eq!(
            meta(tags::TRANSFER_SYNTAX_UID),
            instance.transfer_syntax().as_bytes()
        );
        assert_eq!(
            meta(tags::IMPLEMENTATION_CLASS_UID),
            scp_identity().class_uid().as_bytes()
        );
        assert_eq!(meta(tags::IMPLEMENTATION_VERSION_NAME), b"ACME_SCP");
        assert_eq!(meta(tags::SOURCE_APPLICATION_ENTITY_TITLE), b"STORE_SCU");
        assert_eq!(meta(tags::SENDING_APPLICATION_ENTITY_TITLE), b"STORE_SCU");
        assert_eq!(meta(tags::RECEIVING_APPLICATION_ENTITY_TITLE), b"STORE_SCP");
        // As encoded: a UI padded with 00H, an AE with 20H (PS3.5 §6.2), and a Group Length
        // that counts the rest of the group.
        let mut file = std::fs::File::open(&path).expect("the file");
        let header = read_file_header_from(&mut file, ReadOptions::new()).expect("a header");
        let raw = |tag| {
            header
                .meta
                .elements()
                .get(tag)
                .and_then(|element| element.value_bytes())
                .unwrap_or_else(|| panic!("{tag} in the meta"))
                .to_vec()
        };
        assert_eq!(
            raw(tags::MEDIA_STORAGE_SOP_CLASS_UID),
            [uids::CT_IMAGE_STORAGE.as_bytes(), b"\0"].concat()
        );
        assert_eq!(raw(tags::SOURCE_APPLICATION_ENTITY_TITLE), b"STORE_SCU ");
        assert_eq!(raw(tags::SENDING_APPLICATION_ENTITY_TITLE), b"STORE_SCU ");
        assert_eq!(raw(tags::RECEIVING_APPLICATION_ENTITY_TITLE), b"STORE_SCP ");
        // The reader keeps no Group Length: read where it is, after the preamble and `DICM`.
        let bytes = std::fs::read(&path).expect("the file");
        let tag = tags::FILE_META_INFORMATION_GROUP_LENGTH;
        let mut element = Vec::new();
        element.extend_from_slice(&tag.group.to_le_bytes());
        element.extend_from_slice(&tag.element.to_le_bytes());
        element.extend_from_slice(b"UL\x04\x00");
        assert_eq!(bytes[132..140], element);
        let group_length = u32::from_le_bytes(bytes[140..144].try_into().expect("4 bytes"));
        // It counts what follows it, up to the data set.
        assert_eq!(u64::from(group_length), header.dataset_start - 144);
    }
    // Nothing else: no temporary file left.
    let expected: Vec<String> = ["store".to_owned()]
        .into_iter()
        .chain(
            instances
                .iter()
                .map(|instance| format!("store/{}.dcm", instance.sop_instance())),
        )
        .collect();
    assert_eq!(dir.contents(), expected);
}

/// The conformance corpus cache, if there is one.
fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    dir.is_dir().then_some(dir)
}

/// Non-conformant files of the corpus (`corpus/manifest.toml`), by their SHA-256, under which
/// the cache keeps them: a File Meta Information without its Group Length; one in Implicit VR
/// before a data set the reader stops in; one in Implicit VR before a data set in GE's private
/// transfer syntax.
const NON_CONFORMANT: [(&str, &str); 4] = [
    // A Media Storage SOP Instance UID with an empty component,
    // `1.2.826.0.1.3680043.2.1143..20060209004943657.84`: still UI text, so the default naming
    // stores it under its bytes (#807).
    (
        "gdcm/ExplicitVRforPublicElementsImplicitVRforShadowElements.dcm",
        "90a03cb556b00f9c589ece185696c190d7b9f5c0e0e553674af3f2c4de83614e",
    ),
    (
        "pydicom/no_meta_group_length.dcm",
        "76c6af82b4246285f6e5b53f150af44b9b7e2afe7ae25e1b604c549ba3d16733",
    ),
    (
        "gdcm/BugGDCM2_UndefItemWrongVL.dcm",
        "f99fe81a59d583731fb5f76afd316a7e2bc4fc885714abee67d838ebef33299e",
    ),
    (
        "gdcm/GE_DLX-8-MONO2-PrivateSyntax.dcm",
        "f0d94c193a26133fa8c0976c1a1503f87145c2ebe54265d3a3285d801e7ac8bd",
    ),
];

// Covers: REQ-SVC-0002, REQ-SVC-0006
#[tokio::test]
async fn non_conformant_corpus_files_are_written_byte_identical() {
    let Some(corpus) = corpus_dir() else {
        eprintln!("no corpus cache: run `cargo xtask corpus fetch`, or set CORPUS_DIR");
        return;
    };
    let mut files = Vec::new();
    for (id, sha256) in NON_CONFORMANT {
        let path = corpus.join(sha256);
        if !path.is_file() {
            eprintln!("{id} is not in the corpus cache");
            continue;
        }
        let instance = Instance::open(&path).await.expect(id);
        files.push((id, std::fs::read(&path).expect(id), instance));
    }
    let dir = TempDir::new();
    // GE's private transfer syntax is in no registry: served too.
    let mut storage = Storage::new(Directory::new(dir.store()));
    for (_, _, instance) in &files {
        let mut transfer_syntaxes = storage.transfer_syntaxes().to_vec();
        transfer_syntaxes.push(instance.transfer_syntax());
        storage = storage
            .with_sop_class(instance.sop_class())
            .with_transfer_syntaxes(transfer_syntaxes);
    }
    let server = Running::start(Scp::new(scp_identity()).with_service(storage)).await;
    let instances = files
        .iter()
        .map(|(_, _, instance)| instance.clone())
        .collect();
    let outcomes = run(&scu(), server.address, instances).await;
    server.stop().await;

    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    for (id, bytes, instance) in &files {
        let start =
            bytes.len() - usize::try_from(instance.data_len().expect("known")).expect("fits");
        let text = std::str::from_utf8(instance.sop_instance().as_bytes()).expect("UI text");
        let path = dir.store().join(format!("{text}.dcm"));
        assert_eq!(dataset_of(&path), bytes[start..], "{id} byte for byte");
        assert_eq!(
            meta_value(&path, tags::MEDIA_STORAGE_SOP_INSTANCE_UID).expect("a SOP Instance"),
            instance.sop_instance().as_bytes(),
            "{id}"
        );
        assert_eq!(
            meta_value(&path, tags::TRANSFER_SYNTAX_UID).expect("a transfer syntax"),
            instance.transfer_syntax().as_bytes(),
            "{id}"
        );
    }
}

// --- Collisions ---

/// The same SOP Instance sent twice, with another Patient's Name the second time, to a
/// directory with `collision`: what is in the directory then, each file with its Patient's Name.
async fn sent_twice(collision: Collision) -> Vec<(String, bool)> {
    let dir = TempDir::new();
    let first = ct(1, "FIRST", TransferSyntax::ExplicitVrLittleEndian);
    let second = ct(1, "SECOND", TransferSyntax::ExplicitVrLittleEndian);
    let second_data = data_of(&second).await;
    let handler = Directory::new(dir.store()).with_collision(collision);
    let outcomes = send_to(handler, vec![first, second]).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    dir.contents()
        .into_iter()
        .filter(|name| name != "store")
        .map(|name| {
            let data = dataset_of(&dir.base.join(&name));
            (name, data == second_data)
        })
        .collect()
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_collision_replaces_keeps_or_numbers_as_asked() {
    let name = format!("store/{}.dcm", made_up(1));
    assert_eq!(
        sent_twice(Collision::Replace).await,
        [(name.clone(), true)],
        "the second replaces the first"
    );
    assert_eq!(
        sent_twice(Collision::Keep).await,
        [(name.clone(), false)],
        "the first stays"
    );
    assert_eq!(
        sent_twice(Collision::Unique).await,
        [(format!("store/{}-1.dcm", made_up(1)), true), (name, false)],
        "both, the second numbered"
    );
    assert_eq!(Collision::default(), Collision::Replace);
}

/// Writes each instance as `Directory` does, and keeps what [`Directory::write`] said of it.
struct Reporting {
    directory: Directory,
    stored: Arc<Mutex<Vec<Stored>>>,
}

impl StoreHandler for Reporting {
    async fn store(&self, received: &mut storage::Received<'_>) -> StoreResponse {
        match self.directory.write(received).await {
            Ok(stored) => self.stored.lock().expect("not poisoned").push(stored),
            Err(response) => return response,
        }
        Status::SUCCESS.into()
    }
}

// Covers: REQ-SVC-0006
#[tokio::test]
async fn a_handler_wrapping_the_directory_is_told_the_file_under_every_collision() {
    let name = |suffix: &str| format!("{}{suffix}.dcm", made_up(1));
    let written = |suffix| (name(suffix), Placement::Written);
    for (collision, expected) in [
        (Collision::Replace, [written(""), written(""), written("")]),
        (
            Collision::Keep,
            [
                written(""),
                (name(""), Placement::Kept),
                (name(""), Placement::Kept),
            ],
        ),
        (
            Collision::Unique,
            [
                written(""),
                (name("-1"), Placement::Numbered(1)),
                (name("-2"), Placement::Numbered(2)),
            ],
        ),
    ] {
        let dir = TempDir::new();
        let sent: Vec<_> = ["FIRST", "SECOND", "THIRD"]
            .into_iter()
            .map(|patient| ct(1, patient, TransferSyntax::ExplicitVrLittleEndian))
            .collect();
        let mut data = Vec::new();
        for instance in &sent {
            data.push(data_of(instance).await);
        }
        let stored = Arc::new(Mutex::new(Vec::new()));
        let handler = Reporting {
            directory: Directory::new(dir.store()).with_collision(collision),
            stored: Arc::clone(&stored),
        };
        let outcomes = send_to(handler, sent).await;
        assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
        let stored = stored.lock().expect("not poisoned").clone();
        let reported: Vec<_> = stored
            .iter()
            .map(|stored| {
                let relative = stored
                    .path
                    .strip_prefix(dir.store())
                    .expect("in the directory");
                (relative.to_string_lossy().into_owned(), stored.placement)
            })
            .collect();
        assert_eq!(reported, expected, "{collision:?}");
        // The file reported is the instance received, or, where it was kept, the first.
        for (n, stored) in stored.iter().enumerate() {
            let instance = if stored.placement == Placement::Kept {
                0
            } else {
                n
            };
            if collision != Collision::Replace || n == 2 {
                assert_eq!(
                    dataset_of(&stored.path),
                    data[instance],
                    "{collision:?} {n}"
                );
            }
        }
    }
}

// Covers: REQ-SVC-0002, REQ-SVC-0006, REQ-SVC-0007
// The owner's decision on #807: a malformed SOP Instance UID that is UI text is stored under its
// bytes, and reported.
#[tokio::test]
async fn a_malformed_sop_instance_uid_that_is_ui_text_is_stored_under_its_bytes_and_reported() {
    let empty_component = b"1.2.826.0.1.3680043.9.9999.541..1".to_vec();
    let leading_zero = b"1.2.826.0.1.3680043.9.9999.541.01".to_vec();
    let sent: Vec<_> = [&empty_component, &leading_zero]
        .into_iter()
        .map(|malformed| {
            Instance::from_encoded(
                uid(uids::CT_IMAGE_STORAGE),
                Name::Invalid(malformed.clone()),
                uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                vec![0x10, 0x00, 0x10, 0x00, b'P', b'N', 2, 0, b'A', b'^'],
            )
            .expect("an instance")
        })
        .collect();
    let mut data = Vec::new();
    for instance in &sent {
        data.push(data_of(instance).await);
    }
    let well_formed = ct(1, "DOE^JOHN", TransferSyntax::ExplicitVrLittleEndian);
    let dir = TempDir::new();
    let stored = Arc::new(Mutex::new(Vec::new()));
    let handler = Reporting {
        directory: Directory::new(dir.store()),
        stored: Arc::clone(&stored),
    };
    let instances = sent.iter().cloned().chain([well_formed]).collect();
    let outcomes = send_to(handler, instances).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let stored = stored.lock().expect("not poisoned").clone();
    assert_eq!(stored.len(), 3);
    for (n, (malformed, why)) in [
        (&empty_component, UidError::EmptyComponent { offset: 31 }),
        (&leading_zero, UidError::LeadingZero { offset: 31 }),
    ]
    .into_iter()
    .enumerate()
    {
        let text = String::from_utf8_lossy(malformed);
        let path = dir.store().join(format!("{text}.dcm"));
        assert_eq!(stored[n].path, path, "{text}");
        assert_eq!(stored[n].placement, Placement::Written);
        assert_eq!(stored[n].malformed_sop_instance, Some(why), "{text}");
        assert_eq!(dataset_of(&path), data[n], "{text} byte for byte");
        assert_eq!(
            meta_value(&path, tags::MEDIA_STORAGE_SOP_INSTANCE_UID).expect("a SOP Instance"),
            malformed.as_slice(),
            "{text}"
        );
    }
    // A UID is reported as nothing.
    assert_eq!(stored[2].malformed_sop_instance, None);
}

// --- Over a connection in memory ---

/// An association served by `scp` over a connection in memory: the requestor's association,
/// the trigger of the SCP's shutdown, and the task that serves.
struct InMemory {
    association: Association<DuplexStream>,
    _trigger: ShutdownTrigger,
    serving: JoinHandle<()>,
}

impl InMemory {
    async fn start(scp: Scp, capacity: usize) -> Self {
        let scp = Arc::new(scp);
        let (client_end, server_end) = tokio::io::duplex(capacity);
        let options = AssociationOptions::new();
        let accepting = {
            let scp = Arc::clone(&scp);
            async move {
                let incoming = Incoming::receive(server_end, &options)
                    .await
                    .expect("a request");
                let Answer::Accept(accept) = scp.answer(&connection(), incoming.request()).await
                else {
                    panic!("rejected");
                };
                incoming.accept(accept).await.expect("accepted")
            }
        };
        let ct = uid(uids::CT_IMAGE_STORAGE);
        let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let contexts = ProposedContext::numbered([(ct, [explicit])]).expect("contexts");
        let request = AssociationRequest::new(
            "STORE_SCP".parse().expect("a title"),
            "STORE_SCU".parse().expect("a title"),
            scu_identity(),
            contexts,
        );
        let (requested, mut accepted) = tokio::join!(
            Association::request(client_end, request, &options),
            accepting
        );
        let (trigger, shutdown) = Shutdown::channel();
        let serving = tokio::spawn(async move {
            scp.serve(&connection(), &mut accepted, &shutdown).await;
        });
        Self {
            association: requested.expect("requested"),
            _trigger: trigger,
            serving,
        }
    }

    /// Releases the association, and waits for the SCP to return.
    async fn release(self) {
        soon(self.association.release()).await.expect("released");
        soon(self.serving).await.expect("no panic");
    }

    /// Sends `set` with the data set `data`, and returns the status of the response, and its
    /// Error Comment if it has one.
    async fn store(
        &mut self,
        set: &CommandSet,
        data: impl AsyncRead + Unpin,
    ) -> (Status, Option<String>) {
        soon(self.association.send_command_set(1, set, Some(data)))
            .await
            .expect("sent");
        let received = soon(self.association.receive()).await.expect("received");
        let Received::Message(Message { command, .. }) = received else {
            panic!("a message, not the end of the association");
        };
        let Ok(Command::CStoreRsp(response)) = command else {
            panic!("a C-STORE-RSP: {command:?}");
        };
        let comment = response
            .detail
            .error_comment
            .and_then(|comment| comment.valid().map(|c| c.as_str().to_owned()));
        (response.status, comment)
    }
}

/// An Storage SCP of CT Image Storage in Explicit VR Little Endian, with `handler`.
fn ct_scp(handler: impl StoreHandler) -> Scp {
    let storage = Storage::new(handler)
        .with_sop_classes([uid(uids::CT_IMAGE_STORAGE)])
        .with_transfer_syntaxes([uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)]);
    Scp::new(scp_identity()).with_service(storage)
}

/// The command set of a C-STORE request of CT Image Storage, Message ID `message_id`, whose
/// Affected SOP Instance UID (0000,1000) is `sop_instance`, whatever its bytes: padded with a NUL
/// to an even length.
fn store_request(message_id: u16, sop_instance: &[u8]) -> CommandSet {
    let request = CStoreRq::new(
        message_id,
        uid(uids::CT_IMAGE_STORAGE),
        made_up(0),
        Priority::Medium,
    );
    let set = Command::from(request).to_set().expect("a command set");
    let mut value = sop_instance.to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    let mut elements = Vec::new();
    for (tag, original) in set.elements() {
        let bytes = match tag {
            tags::COMMAND_GROUP_LENGTH => continue,
            tags::AFFECTED_SOP_INSTANCE_UID => value.as_slice(),
            _ => original,
        };
        elements.extend_from_slice(&tag.group.to_le_bytes());
        elements.extend_from_slice(&tag.element.to_le_bytes());
        let len = u32::try_from(bytes.len()).expect("short");
        elements.extend_from_slice(&len.to_le_bytes());
        elements.extend_from_slice(bytes);
    }
    let mut bytes = Vec::new();
    let group_length = tags::COMMAND_GROUP_LENGTH;
    bytes.extend_from_slice(&group_length.group.to_le_bytes());
    bytes.extend_from_slice(&group_length.element.to_le_bytes());
    bytes.extend_from_slice(&4_u32.to_le_bytes());
    let len = u32::try_from(elements.len()).expect("short");
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(&elements);
    CommandSet::decode(&bytes).expect("a command set")
}

/// SOP Instance UIDs that would leave the directory if they named a file unchecked, or name a
/// device, or are too long.
fn hostile_uids() -> Vec<Vec<u8>> {
    let mut hostile: Vec<Vec<u8>> = [
        "../evil",
        "..",
        "..\\evil",
        "1.2.3/../../evil",
        "/etc/evil",
        "C:\\evil",
        "C:evil",
        "\\\\server\\share\\evil",
        "\\\\?\\C:\\evil",
        "CON",
        "nul.dcm",
        "COM1",
        "1.2.3\0evil",
        "1.2.3:evil",
        "1.2.3.",
        "1.2.3 x",
    ]
    .iter()
    .map(|uid| uid.as_bytes().to_vec())
    .collect();
    hostile.push("1".repeat(300).into_bytes());
    hostile.push(format!("1.{}", "2".repeat(63)).into_bytes());
    hostile
}

// Covers: REQ-SVC-0002, REQ-SVC-0006
// What is UI text, digits and periods, `..` and `1.2.3.` among them, is stored under its bytes
// and `.dcm`, inside the directory (#807); everything else is refused, and nothing written.
#[tokio::test]
async fn hostile_sop_instance_uids_are_refused_or_stored_inside_the_directory() {
    let dir = TempDir::new();
    let mut peer = InMemory::start(ct_scp(Directory::new(dir.store())), 64 * 1024).await;
    let mut expected = vec!["store".to_owned()];
    for (n, hostile) in hostile_uids().iter().enumerate() {
        let message_id = u16::try_from(n + 1).expect("few");
        let set = store_request(message_id, hostile);
        let (status, _) = peer.store(&set, &[0_u8; 8][..]).await;
        let text = String::from_utf8_lossy(hostile);
        if Name::Invalid(hostile.clone()).is_ui_text() {
            assert_eq!(status, Status::SUCCESS, "{text:?}");
            expected.push(format!("store/{text}.dcm"));
        } else {
            assert_eq!(status, Status::INVALID_SOP_INSTANCE, "{text:?}");
        }
    }
    assert_eq!(expected, ["store", "store/...dcm", "store/1.2.3..dcm"]);
    // A well-formed one still goes.
    let set = store_request(99, made_up(5).as_bytes());
    assert_eq!(peer.store(&set, &[0_u8; 8][..]).await.0, Status::SUCCESS);
    peer.release().await;
    expected.push(format!("store/{}.dcm", made_up(5)));
    expected.sort();
    assert_eq!(dir.contents(), expected);
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_name_of_the_form_of_a_temporary_file_is_refused() {
    let dir = TempDir::new();
    // A careless policy that would name another transfer's temporary file.
    let careless = |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
        let text = String::from_utf8_lossy(input.request.sop_instance.as_bytes());
        SafePath::new(text.trim_end_matches('\0'))
            .map_err(|_| StoreResponse::from(Status::INVALID_SOP_INSTANCE))
    };
    let handler = Directory::new(dir.store()).with_naming(careless);
    let mut peer = InMemory::start(ct_scp(handler), 64 * 1024).await;
    for (n, name) in [".1.2.3.dcm.7-0.part", ".x.PART"].iter().enumerate() {
        let message_id = u16::try_from(n + 1).expect("few");
        let set = store_request(message_id, name.as_bytes());
        let (status, comment) = peer.store(&set, &[0_u8; 8][..]).await;
        assert_eq!(status, Status::PROCESSING_FAILURE, "{name}");
        assert_eq!(
            comment.as_deref(),
            Some("the name is that of a temporary file")
        );
    }
    peer.release().await;
    assert!(dir.contents().is_empty(), "{:?}", dir.contents());
}

/// A naming policy other than the default: `<Calling AE Title>/<SOP Instance UID>.dcm`.
fn by_calling_title(input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
    let file_name = format!("{}.dcm", input.sop_instance_text()?);
    Ok(SafePath::from_components([
        input.calling_ae_title.as_str(),
        &file_name,
    ])?)
}

// Covers: REQ-SVC-0006
#[tokio::test]
async fn a_closure_in_a_box_or_an_arc_of_dyn_naming_names_files_as_its_policy_does() {
    let boxed: Box<dyn Naming> = Box::new(|input: &NamingInput<'_>| by_calling_title(input));
    let shared: Arc<dyn Naming> = Arc::new(|input: &NamingInput<'_>| by_calling_title(input));
    let expected = [
        "store".to_owned(),
        "store/STORE_SCU".to_owned(),
        format!("store/STORE_SCU/{}.dcm", made_up(1)),
        format!("store/STORE_SCU/{}.dcm", made_up(2)),
    ];
    let instances = || {
        vec![
            ct(1, "DOE^JOHN", TransferSyntax::ExplicitVrLittleEndian),
            ct(2, "DOE^JANE", TransferSyntax::ExplicitVrLittleEndian),
        ]
    };

    let dir = TempDir::new();
    let handler: Directory<Box<dyn Naming>> = Directory::new(dir.store()).with_naming(boxed);
    let outcomes = send_to(handler, instances()).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    assert_eq!(dir.contents(), expected, "boxed");

    let dir = TempDir::new();
    let handler: Directory<Arc<dyn Naming>> =
        Directory::new(dir.store()).with_naming(Arc::clone(&shared));
    let outcomes = send_to(handler, instances()).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    assert_eq!(dir.contents(), expected, "shared");
}

// Covers: REQ-SVC-0002, REQ-SVC-0006
#[tokio::test]
async fn a_naming_policy_that_uses_raw_values_cannot_leave_the_directory_either() {
    let dir = TempDir::new();
    // A careless policy: the bytes of the SOP Instance UID as they come, as a path.
    let careless = |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
        let text = String::from_utf8_lossy(input.request.sop_instance.as_bytes());
        SafePath::new(text.trim_end_matches('\0'))
            .map_err(|_| StoreResponse::from(Status::INVALID_SOP_INSTANCE))
    };
    let handler = Directory::new(dir.store()).with_naming(careless);
    let mut peer = InMemory::start(ct_scp(handler), 64 * 1024).await;
    let mut stored = Vec::new();
    for (n, hostile) in hostile_uids().iter().enumerate() {
        let message_id = u16::try_from(n + 1).expect("few");
        let set = store_request(message_id, hostile);
        let (status, _) = peer.store(&set, &[0_u8; 8][..]).await;
        if status == Status::SUCCESS {
            stored.push(String::from_utf8_lossy(hostile).into_owned());
        } else {
            assert_eq!(status, Status::INVALID_SOP_INSTANCE);
        }
    }
    peer.release().await;
    // What SafePath lets through stays in the directory, as a plain name.
    let mut expected = vec!["store".to_owned()];
    expected.extend(stored.iter().map(|name| format!("store/{name}")));
    expected.sort();
    assert_eq!(dir.contents(), expected);
    assert!(
        stored.iter().all(|name| !name.contains(['/', '\\', ':'])),
        "{stored:?}"
    );
}

/// A data set that gives `before` bytes, then nothing more, for ever: a transfer that stalls.
struct Stalling {
    before: usize,
}

impl AsyncRead for Stalling {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.before == 0 {
            return Poll::Pending;
        }
        let n = this.before.min(buf.remaining()).min(4096);
        buf.put_slice(&vec![0; n]);
        this.before -= n;
        Poll::Ready(Ok(()))
    }
}

/// The temporary files in `dir`, if it exists.
fn parts(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| Some(entry.ok()?.path()))
                .filter(|path| path.extension().is_some_and(|ext| ext == "part"))
                .collect()
        })
        .unwrap_or_default()
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_transfer_cut_off_leaves_no_file_and_no_temporary_file() {
    let dir = TempDir::new();
    let mut peer = InMemory::start(ct_scp(Directory::new(dir.store())), 64 * 1024).await;
    let set = store_request(1, made_up(1).as_bytes());
    let store = dir.store();
    let sending = peer
        .association
        .send_command_set(1, &set, Some(Stalling { before: 256 * 1024 }));
    let written = async {
        // Until the temporary file holds some of the data set.
        loop {
            let size = parts(&store)
                .first()
                .and_then(|part| std::fs::metadata(part).ok())
                .map_or(0, |metadata| metadata.len());
            if size > 64 * 1024 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        result = sending => panic!("the data set never ends: {result:?}"),
        () = soon(written) => {}
    }
    // The connection is gone, in the middle of the data set.
    drop(peer.association);
    soon(peer.serving).await.expect("no panic");
    assert!(parts(&store).is_empty(), "{:?}", dir.contents());
    assert_eq!(dir.contents(), ["store"], "no file");
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_file_that_cannot_be_written_is_out_of_resources() {
    let dir = TempDir::new();
    // Where the directory should be, a file: nothing can be written below it.
    std::fs::write(dir.store(), b"in the way").expect("written");
    let mut peer = InMemory::start(ct_scp(Directory::new(dir.store())), 64 * 1024).await;
    let set = store_request(1, made_up(1).as_bytes());
    let (status, comment) = peer.store(&set, &[0_u8; 8][..]).await;
    assert_eq!(status, storage::OUT_OF_RESOURCES);
    assert_eq!(
        comment.as_deref(),
        Some("the instance could not be written")
    );
    peer.release().await;
    assert_eq!(dir.contents(), ["store"]);
}

// --- Custom handlers ---

/// Answers with the response it is given, and keeps what it saw: the facts and the length of
/// the data set, which it reads only if `read` says so.
struct Answering {
    response: StoreResponse,
    read: bool,
    seen: Arc<Mutex<Vec<String>>>,
}

impl StoreHandler for Answering {
    async fn store(&self, received: &mut storage::Received<'_>) -> StoreResponse {
        let mut data = Vec::new();
        if self.read {
            received
                .data()
                .read_to_end(&mut data)
                .await
                .expect("the data set");
        }
        let peer = received.peer_implementation().class_uid.to_string();
        let own = received.own_implementation().class_uid.to_string();
        let input = received.naming_input();
        // Where the peer requested the association, it is the calling AE.
        assert_eq!(received.peer_ae_title(), received.calling_ae_title());
        assert_eq!(received.own_ae_title(), received.called_ae_title());
        assert_eq!(input.peer_ae_title, received.calling_ae_title());
        assert_eq!(input.own_ae_title, received.called_ae_title());
        self.seen.lock().expect("not poisoned").push(format!(
            "{} {} {} {} {} {} {}",
            received.peer_ae_title(),
            received.own_ae_title(),
            peer,
            own,
            input.request.sop_instance,
            received.transfer_syntax(),
            data.len()
        ));
        self.response.clone()
    }
}

// Covers: REQ-SVC-0002, REQ-SVC-0006
#[tokio::test]
async fn a_custom_handler_sees_the_facts_and_its_response_is_sent() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let comment = ErrorComment::new("coerced").expect("a comment");
    let response = StoreResponse::new(storage::COERCION_OF_DATA_ELEMENTS).with_detail(
        StatusDetail::new()
            .with_offending_elements([tags::PATIENT_NAME])
            .with_error_comment(comment),
    );
    let handler = Answering {
        response,
        read: true,
        seen: Arc::clone(&seen),
    };
    let mut peer = InMemory::start(ct_scp(handler), 64 * 1024).await;
    let set = store_request(1, made_up(1).as_bytes());
    let (status, comment) = peer.store(&set, &[0_u8; 16][..]).await;
    assert_eq!(status, Status::from_code(0xB000));
    assert_eq!(comment.as_deref(), Some("coerced"));
    peer.release().await;
    assert_eq!(
        *seen.lock().expect("not poisoned"),
        [format!(
            "STORE_SCU STORE_SCP 1.2.3 {} {} {} 16",
            scp_identity().class_uid(),
            made_up(1),
            uids::EXPLICIT_VR_LITTLE_ENDIAN
        )]
    );
}

// Covers: REQ-SVC-0006
#[tokio::test]
async fn what_the_handler_leaves_unread_is_skipped_and_the_association_goes_on() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(Answering {
        response: Status::SUCCESS.into(),
        read: false,
        seen: Arc::clone(&seen),
    });
    let mut peer = InMemory::start(ct_scp(handler), 64 * 1024).await;
    let large = vec![0_u8; 1024 * 1024];
    for n in 1..=3 {
        let set = store_request(n, made_up(usize::from(n)).as_bytes());
        assert_eq!(peer.store(&set, &large[..]).await.0, Status::SUCCESS);
    }
    peer.release().await;
    assert_eq!(seen.lock().expect("not poisoned").len(), 3);
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_status_no_c_store_response_can_have_is_a_processing_failure() {
    for (answer, sent) in [
        (Status::from_code(0xFF00), Status::PROCESSING_FAILURE),
        (Status::CANCEL, Status::PROCESSING_FAILURE),
        (Status::from_code(0x0003), Status::PROCESSING_FAILURE),
        (storage::OUT_OF_RESOURCES, storage::OUT_OF_RESOURCES),
        (Status::from_code(0xC123), Status::from_code(0xC123)),
    ] {
        let handler = Answering {
            response: answer.into(),
            read: true,
            seen: Arc::default(),
        };
        let mut peer = InMemory::start(ct_scp(handler), 64 * 1024).await;
        let set = store_request(1, made_up(1).as_bytes());
        assert_eq!(peer.store(&set, &[0_u8; 8][..]).await.0, sent, "{answer}");
        peer.release().await;
    }
    // A detail that cannot be sent.
    let mut detail = StatusDetail::new();
    detail.error_comment = Some(Detail::Invalid(b"\\".to_vec()));
    let handler = Answering {
        response: StoreResponse::new(storage::OUT_OF_RESOURCES).with_detail(detail),
        read: true,
        seen: Arc::default(),
    };
    let mut peer = InMemory::start(ct_scp(handler), 64 * 1024).await;
    let set = store_request(1, made_up(1).as_bytes());
    assert_eq!(
        peer.store(&set, &[0_u8; 8][..]).await.0,
        Status::PROCESSING_FAILURE
    );
    peer.release().await;
}

// --- A large instance ---

/// A data set of `len` bytes, which notes, every MiB, how far what it has given is ahead of what
/// the temporary file in `dir` holds.
struct Watched {
    len: u64,
    given: u64,
    dir: PathBuf,
    /// The most it has been ahead.
    ahead: u64,
}

impl AsyncRead for Watched {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        const MIB: u64 = 1024 * 1024;
        let this = self.get_mut();
        let left = this.len - this.given;
        let n = usize::try_from(left.min(64 * 1024))
            .expect("fits")
            .min(buf.remaining());
        if this.given / MIB != (this.given + n as u64) / MIB {
            let on_disk = parts(&this.dir)
                .first()
                .and_then(|part| std::fs::metadata(part).ok())
                .map_or(0, |metadata| metadata.len());
            this.ahead = this.ahead.max(this.given.saturating_sub(on_disk));
        }
        buf.put_slice(&vec![0x5A; n]);
        this.given += n as u64;
        Poll::Ready(Ok(()))
    }
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_large_instance_is_written_as_it_arrives_never_held_whole() {
    const LEN: u64 = 32 * 1024 * 1024;
    const CAPACITY: usize = 64 * 1024;
    let dir = TempDir::new();
    let mut peer = InMemory::start(ct_scp(Directory::new(dir.store())), CAPACITY).await;
    let mut data = Watched {
        len: LEN,
        given: 0,
        dir: dir.store(),
        ahead: 0,
    };
    let set = store_request(1, made_up(1).as_bytes());
    assert_eq!(peer.store(&set, &mut data).await.0, Status::SUCCESS);
    peer.release().await;
    assert_eq!(data.given, LEN);
    let path = dir.store().join(format!("{}.dcm", made_up(1)));
    let header = read_file_header_from(
        &mut std::fs::File::open(&path).expect("the file"),
        ReadOptions::new(),
    )
    .expect("a header");
    let size = std::fs::metadata(&path).expect("the file").len();
    assert_eq!(size - header.dataset_start, LEN);
    // Ahead of the file by no more than what the connection holds, a PDU on each side, what the
    // SCP reads at a time, what a file of tokio holds before it writes, and the MiB between two
    // looks: far less than the data set.
    let max_pdu = u64::from(AssociationOptions::new().max_pdu_len);
    let bound = CAPACITY as u64 + 4 * max_pdu + 64 * 1024 + 2 * 1024 * 1024 + 1024 * 1024;
    assert!(
        data.ahead <= bound,
        "{} bytes ahead of the file, more than {bound}",
        data.ahead
    );
    assert!(data.ahead < LEN / 4);
}

// --- Naming by attributes of the data set ---

/// A data set of CT Image Storage, SOP Instance `n`, of the study `study` if one is given, with
/// `patient` as its Patient's Name, and a sequence and `filler` bytes of a private element before
/// the Study Instance UID.
fn study_dataset(n: usize, study: Option<&str>, patient: &str, filler: usize) -> Dataset<'static> {
    let mut dataset = ct_dataset(n, patient);
    let mut item = Dataset::new();
    item.set_str(tags::PATIENT_ID, "OTHER").expect("an ID");
    dataset
        .set_sequence(tags::OTHER_PATIENT_I_DS_SEQUENCE, vec![item])
        .expect("a sequence");
    dataset.insert(DataElement::bytes(
        Tag::new(0x0019, 0x1010),
        Vr::Ob,
        vec![0x5A; filler],
    ));
    if let Some(study) = study {
        // As it comes, well-formed or not, padded to an even length.
        let mut value = study.as_bytes().to_vec();
        if value.len() % 2 == 1 {
            value.push(0);
        }
        dataset.insert(DataElement::bytes(tags::STUDY_INSTANCE_UID, Vr::Ui, value));
    }
    dataset
}

/// The policy of storescp's `--sort-on-study-uid`: `<Study Instance UID>/<SOP Instance UID>.dcm`,
/// and `unsorted/<SOP Instance UID>.dcm` where the Study Instance UID is missing, or malformed, or
/// was not reached.
fn by_study(input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
    let file_name = format!("{}.dcm", input.sop_instance_text()?);
    let study = input.attributes.uid(tags::STUDY_INSTANCE_UID);
    let folder = study.as_ref().map_or("unsorted", |uid| uid.as_str());
    Ok(SafePath::from_components([folder, &file_name])?)
}

// Covers: REQ-SVC-0006
#[tokio::test]
async fn a_sort_by_study_puts_each_instance_in_the_folder_of_its_study() {
    let dir = TempDir::new();
    let study_a = "1.2.826.0.1.3680043.9.9999.760.10";
    let study_b = "1.2.826.0.1.3680043.9.9999.760.20";
    let instances = vec![
        (1, Some(study_a), TransferSyntax::ExplicitVrLittleEndian, 8),
        (
            2,
            Some(study_a),
            TransferSyntax::ImplicitVrLittleEndian,
            100_000,
        ),
        (
            3,
            Some(study_b),
            TransferSyntax::DeflatedExplicitVrLittleEndian,
            300_000,
        ),
        (4, Some(study_b), TransferSyntax::ExplicitVrBigEndian, 8),
        (5, None, TransferSyntax::ExplicitVrLittleEndian, 8),
        (6, Some("1.02.3"), TransferSyntax::ExplicitVrLittleEndian, 8),
    ]
    .into_iter()
    .map(|(n, study, syntax, filler)| {
        let dataset = study_dataset(n, study, "DOE^JOHN", filler);
        Instance::from_dataset(&dataset, syntax).expect("an instance")
    })
    .collect::<Vec<_>>();
    let handler = Directory::new(dir.store())
        .with_attributes([tags::STUDY_INSTANCE_UID])
        .with_naming(by_study);
    let outcomes = send_to(handler, instances.clone()).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let folders = [study_a, study_a, study_b, study_b, "unsorted", "unsorted"];
    let mut expected = vec!["store".to_owned()];
    for (instance, folder) in instances.iter().zip(folders) {
        let name = format!("store/{folder}/{}.dcm", instance.sop_instance());
        let path = dir.base.join(&name);
        assert_eq!(dataset_of(&path), data_of(instance).await, "{name}");
        assert_eq!(
            meta_value(&path, tags::TRANSFER_SYNTAX_UID).as_deref(),
            Some(instance.transfer_syntax().as_bytes())
        );
        expected.push(format!("store/{folder}"));
        expected.push(name);
    }
    expected.sort();
    expected.dedup();
    assert_eq!(dir.contents(), expected);
}

/// The policy of storescp's `--sort-on-patientname`: `<Patient's Name>/<SOP Instance UID>.dcm`,
/// and `unsorted/<SOP Instance UID>.dcm` where the name is missing or no safe component.
fn by_patient(input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
    let file_name = format!("{}.dcm", input.sop_instance_text()?);
    let patient = input
        .attributes
        .text(tags::PATIENT_NAME)
        .unwrap_or_default();
    SafePath::from_components([patient.as_ref(), &file_name])
        .or_else(|_| SafePath::from_components(["unsorted", &file_name]))
        .map_err(StoreResponse::from)
}

/// `<SOP Class UID>/<SOP Instance UID>.dcm`.
fn by_sop_class(input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
    let sop_class = input
        .request
        .sop_class
        .uid()
        .ok_or(Status::PROCESSING_FAILURE)?;
    let file_name = format!("{}.dcm", input.sop_instance_text()?);
    Ok(SafePath::from_components([sop_class.as_str(), &file_name])?)
}

// Covers: REQ-SVC-0002, REQ-SVC-0006
// The policies of the documentation's examples: each accepts the SOP Instance UIDs that the
// default naming does, a malformed one that is UI text included, and gives the file the same name
// in its folder.
#[tokio::test]
async fn the_example_policies_name_a_malformed_uid_that_is_ui_text_as_the_default_does() {
    type Policy = fn(&NamingInput<'_>) -> Result<SafePath, StoreResponse>;
    let study = "1.2.826.0.1.3680043.9.9999.809.10";
    let data = explicit_bytes(&study_dataset(1, Some(study), "DOE^JOHN", 8));
    let names = [
        ".",
        "..",
        ".1.2",
        "1.2.",
        "1.2.826.0.1.3680043.9.9999.809..1",
    ];
    let instances: Vec<_> = names
        .iter()
        .map(|name| {
            Instance::from_encoded(
                uid(uids::CT_IMAGE_STORAGE),
                Name::Invalid(name.as_bytes().to_vec()),
                uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                data.clone(),
            )
            .expect("an instance")
        })
        .collect();

    let default = TempDir::new();
    let outcomes = send_to(Directory::new(default.store()), instances.clone()).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let default_names: Vec<_> = default
        .contents()
        .iter()
        .filter_map(|path| path.strip_prefix("store/").map(str::to_owned))
        .collect();
    assert_eq!(default_names.len(), names.len(), "{default_names:?}");

    for (folder, policy) in [
        ("STORE_SCU", by_calling_title as Policy),
        (uids::CT_IMAGE_STORAGE, by_sop_class),
        (study, by_study),
        ("DOE^JOHN", by_patient),
    ] {
        let dir = TempDir::new();
        let handler = Directory::new(dir.store())
            .with_attributes([tags::STUDY_INSTANCE_UID, tags::PATIENT_NAME])
            .with_naming(policy);
        let outcomes = send_to(handler, instances.clone()).await;
        assert!(
            outcomes.iter().all(Outcome::is_stored),
            "{folder}: {outcomes:?}"
        );
        let mut expected = vec!["store".to_owned(), format!("store/{folder}")];
        expected.extend(
            default_names
                .iter()
                .map(|name| format!("store/{folder}/{name}")),
        );
        expected.sort();
        assert_eq!(dir.contents(), expected, "{folder}");
    }
}

// Covers: REQ-SVC-0006
#[tokio::test]
async fn a_sort_by_patient_takes_a_folder_of_its_own_for_a_name_that_is_no_safe_path() {
    let dir = TempDir::new();
    let handler = Directory::new(dir.store())
        .with_attributes([tags::PATIENT_NAME])
        .with_naming(by_patient);
    let patients = ["DOE^JOHN", "../EVIL", "CON", "A/B", ""];
    let instances: Vec<_> = patients
        .iter()
        .enumerate()
        .map(|(n, patient)| ct(n, patient, TransferSyntax::ExplicitVrLittleEndian))
        .collect();
    let outcomes = send_to(handler, instances).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let mut expected = vec![
        "store".to_owned(),
        "store/DOE^JOHN".to_owned(),
        format!("store/DOE^JOHN/{}.dcm", made_up(0)),
        "store/unsorted".to_owned(),
    ];
    expected.extend((1..patients.len()).map(|n| format!("store/unsorted/{}.dcm", made_up(n))));
    expected.sort();
    assert_eq!(dir.contents(), expected);
}

/// The encoded data set of `dataset`, in Explicit VR Little Endian.
fn explicit_bytes(dataset: &Dataset<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    dcmkit::parser::encode_dataset(
        dataset,
        TransferSyntax::ExplicitVrLittleEndian,
        dcmkit::encoding::EncodeOptions::new(),
        &mut bytes,
    )
    .expect("encoded");
    bytes
}

// Covers: REQ-SVC-0006
#[tokio::test]
async fn a_read_cut_short_by_the_limit_or_a_start_that_does_not_parse_still_stores_byte_for_byte() {
    let dir = TempDir::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let policy = {
        let seen = Arc::clone(&seen);
        move |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
            seen.lock()
                .expect("not poisoned")
                .push(input.attributes.cut_short());
            by_study(input)
        }
    };
    let handler = Directory::new(dir.store())
        .with_attributes([tags::STUDY_INSTANCE_UID])
        .with_attribute_limit(100_000)
        .with_naming(policy);
    let study = "1.2.826.0.1.3680043.9.9999.760.30";
    let within = explicit_bytes(&study_dataset(1, Some(study), "DOE^JOHN", 50_000));
    let past = explicit_bytes(&study_dataset(2, Some(study), "DOE^JOHN", 200_000));
    let mut garbled = within.clone();
    // The VR of the first element, which is none.
    garbled[4..6].copy_from_slice(b"ZZ");
    let mut peer = InMemory::start(ct_scp(handler), 64 * 1024).await;
    for (n, data) in [&within, &past, &garbled].into_iter().enumerate() {
        let message_id = u16::try_from(n + 1).expect("few");
        let set = store_request(message_id, made_up(n + 1).as_bytes());
        assert_eq!(peer.store(&set, &data[..]).await.0, Status::SUCCESS);
    }
    peer.release().await;
    assert_eq!(
        *seen.lock().expect("not poisoned"),
        [None, Some(CutShort::Limit), Some(CutShort::Unparsable)]
    );
    for (n, (folder, data)) in [
        (study, &within),
        ("unsorted", &past),
        ("unsorted", &garbled),
    ]
    .into_iter()
    .enumerate()
    {
        let path = dir
            .store()
            .join(folder)
            .join(format!("{}.dcm", made_up(n + 1)));
        assert_eq!(&dataset_of(&path), data, "byte for byte");
    }
}

// Covers: REQ-SVC-0006
#[tokio::test]
async fn a_custom_handler_writes_a_part10_file_with_the_file_header() {
    struct Own {
        dir: PathBuf,
    }

    impl StoreHandler for Own {
        async fn store(&self, received: &mut storage::Received<'_>) -> StoreResponse {
            let Ok(mut file) = received.file_header() else {
                return Status::PROCESSING_FAILURE.into();
            };
            if received.data().read_to_end(&mut file).await.is_err() {
                return Status::PROCESSING_FAILURE.into();
            }
            let path = self.dir.join("own.dcm");
            match tokio::fs::write(&path, &file).await {
                Ok(()) => Status::SUCCESS.into(),
                Err(_) => storage::OUT_OF_RESOURCES.into(),
            }
        }
    }

    let own = TempDir::new();
    let reference = TempDir::new();
    std::fs::create_dir_all(own.store()).expect("a directory");
    let instance = ct(1, "DOE^JOHN", TransferSyntax::ExplicitVrLittleEndian);
    let outcomes = send_to(Own { dir: own.store() }, vec![instance.clone()]).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let outcomes = send_to(Directory::new(reference.store()), vec![instance.clone()]).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    // The file the Directory writes, byte for byte.
    let written = std::fs::read(own.store().join("own.dcm")).expect("the file");
    let by_directory = std::fs::read(
        reference
            .store()
            .join(format!("{}.dcm", instance.sop_instance())),
    )
    .expect("the file");
    assert_eq!(written, by_directory);
    let file = dcmkit::parser::read_file(&written).expect("a Part-10 file");
    assert_eq!(
        file.meta.transfer_syntax_uid(),
        Some(uids::EXPLICIT_VR_LITTLE_ENDIAN)
    );
}

// Covers: REQ-SVC-0006, REQ-SVC-0007
// A malformed SOP Instance UID that is UI text, sent as it is stored, goes into the File Meta
// Information as it was given, padded to an even length (PS3.5 §9.1).
#[tokio::test]
async fn the_file_header_of_a_malformed_sop_instance_uid_has_it_padded() {
    struct Header(Arc<Mutex<Vec<Vec<u8>>>>);

    impl StoreHandler for Header {
        async fn store(&self, received: &mut storage::Received<'_>) -> StoreResponse {
            let Ok(header) = received.file_header() else {
                return Status::PROCESSING_FAILURE.into();
            };
            self.0.lock().expect("not poisoned").push(header);
            Status::SUCCESS.into()
        }
    }

    let malformed = b"1.2.826.0.1.3680043.9.9999.546..1".to_vec();
    assert_eq!(malformed.len() % 2, 1);
    let instance = Instance::from_encoded(
        uid(uids::CT_IMAGE_STORAGE),
        Name::Invalid(malformed.clone()),
        uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
        vec![0; 8],
    )
    .expect("an instance");
    let headers = Arc::default();
    let outcomes = send_to(Header(Arc::clone(&headers)), vec![instance]).await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let headers = headers.lock().expect("not poisoned").clone();
    let [header] = &headers[..] else {
        panic!("one header")
    };
    let read =
        read_file_header_from(&mut io::Cursor::new(header), ReadOptions::new()).expect("a header");
    let value = read
        .meta
        .elements()
        .get(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)
        .and_then(|element| element.value_bytes())
        .expect("a value");
    let mut padded = malformed;
    padded.push(0);
    assert_eq!(value, padded.as_slice());
}

/// A data set that gives `bytes`, then nothing more, for ever: a transfer that stalls there.
struct StallingAfter {
    bytes: Vec<u8>,
    at: usize,
}

impl AsyncRead for StallingAfter {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let end = (this.at + buf.remaining().min(4096)).min(this.bytes.len());
        if end == this.at {
            return Poll::Pending;
        }
        buf.put_slice(&this.bytes[this.at..end]);
        this.at = end;
        Poll::Ready(Ok(()))
    }
}

/// Writes with a `Directory`, and keeps the status of each answer; says when it is first called.
struct Recording {
    files: Directory,
    started: Arc<tokio::sync::Notify>,
    answers: Arc<Mutex<Vec<Status>>>,
}

impl StoreHandler for Recording {
    async fn store(&self, received: &mut storage::Received<'_>) -> StoreResponse {
        self.started.notify_one();
        let response = match self.files.write(received).await {
            Ok(_) => Status::SUCCESS.into(),
            Err(response) => response,
        };
        self.answers
            .lock()
            .expect("not poisoned")
            .push(response.status);
        response
    }
}

// Covers: REQ-SVC-0006
#[tokio::test]
async fn an_association_that_ends_inside_the_start_read_for_attributes_is_a_processing_failure() {
    let dir = TempDir::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let answers = Arc::new(Mutex::new(Vec::new()));
    let handler = Recording {
        files: Directory::new(dir.store()).with_attributes([tags::STUDY_INSTANCE_UID]),
        started: Arc::clone(&started),
        answers: Arc::clone(&answers),
    };
    let mut peer = InMemory::start(ct_scp(handler), 64 * 1024).await;
    // A private OB of 500 000 bytes, before the Study Instance UID, of which 100 000 come.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0x0019_u16.to_le_bytes());
    bytes.extend_from_slice(&0x1010_u16.to_le_bytes());
    bytes.extend_from_slice(b"OB\0\0");
    bytes.extend_from_slice(&500_000_u32.to_le_bytes());
    bytes.resize(bytes.len() + 100_000, 0x5A);
    let set = store_request(1, made_up(1).as_bytes());
    let sending = peer
        .association
        .send_command_set(1, &set, Some(StallingAfter { bytes, at: 0 }));
    tokio::select! {
        result = sending => panic!("the data set never ends: {result:?}"),
        () = soon(async {
            started.notified().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }) => {}
    }
    // The connection is gone, in the middle of the start of the data set.
    drop(peer.association);
    soon(peer.serving).await.expect("no panic");
    assert_eq!(
        *answers.lock().expect("not poisoned"),
        [Status::PROCESSING_FAILURE]
    );
    assert!(dir.contents().is_empty(), "{:?}", dir.contents());
}
