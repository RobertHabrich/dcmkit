//! The Storage SCU against Storage SCPs built on the frame of an SCP, over 127.0.0.1: data sets
//! that arrive as they are stored, contexts refused, statuses, more associations than one, an
//! association lost, and the corpus.
//!
//! The timers are real, and short: a paused clock would run ahead while the runtime waits for a
//! socket.

// Under Miri, which runs code many times slower, the real timers of these tests would run out
// before what they wait for, and it cannot open sockets; the library has no `unsafe` for it to
// check.
#![cfg(not(miri))]

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dcmkit::core::{Tag, Uid, UidError};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeOptions, TransferSyntax, inflate};
use dcmkit::net::association::{
    AssociateError, Association, AssociationOptions, Message, Received,
};
use dcmkit::net::dimse::{
    CEchoRq, CEchoRsp, CStoreRq, CStoreRsp, Command, CommandField, Priority, Status, StatusClass,
};
use dcmkit::net::negotiation::{Answer, AssociationRequest, Name};
use dcmkit::net::server::{Connection, Handler, Server, ServerOptions, Shutdown};
use dcmkit::object::Dataset;
use dcmkit::parser::{Implementation, ReadOptions, encode_dataset, read_file_header_from};
use dcmkit::services::scp::{Operation, Scp, Service, SopClass};
use dcmkit::services::storage::{
    Instance, InstanceError, NotSent, Outcome, StoreError, StoreScu, propose, store,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// How long a test waits for what must happen soon, before it fails.
const PATIENCE: Duration = Duration::from_secs(30);

pub(super) fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

/// A made-up UID under a test root, numbered `n`.
pub(super) fn made_up(n: usize) -> Uid {
    uid(&format!("1.2.826.0.1.3680043.9.9999.540.{n}"))
}

pub(super) fn identity() -> Implementation {
    Implementation::new("1.2.3", "ACME_1").expect("an identity")
}

pub(super) fn scu() -> StoreScu {
    StoreScu::new(
        identity(),
        "STORE_SCU".parse().expect("a title"),
        "STORE_SCP".parse().expect("a title"),
    )
}

/// Runs `future`, failing the test if it takes longer than [`PATIENCE`].
pub(super) async fn soon<F: Future>(future: F) -> F::Output {
    timeout(PATIENCE, future).await.expect("in time")
}

/// A C-STORE the SCP received.
#[derive(Debug, Clone)]
pub(super) struct Stored {
    /// The ID of the association it came on.
    association: u64,
    sop_class: Uid,
    /// As received: a UID, or a malformed one sent as it is stored.
    pub(super) sop_instance: Name,
    /// The transfer syntax of its context.
    pub(super) transfer_syntax: Uid,
    pub(super) data: Vec<u8>,
    /// The whole request.
    pub(super) request: CStoreRq,
}

/// A Storage SCP that keeps what it receives, and answers each C-STORE with the status
/// `status` gives for its SOP Instance UID, Success for a malformed one.
#[derive(Clone)]
pub(super) struct Capture {
    sop_classes: Vec<SopClass>,
    stored: Arc<Mutex<Vec<Stored>>>,
    status: Arc<dyn Fn(Uid) -> Status + Send + Sync>,
}

impl Capture {
    pub(super) fn new(pairs: impl IntoIterator<Item = (Uid, Uid)>) -> Self {
        let mut sop_classes: Vec<SopClass> = Vec::new();
        for (sop_class, transfer_syntax) in pairs {
            match sop_classes
                .iter_mut()
                .find(|known| known.abstract_syntax == sop_class)
            {
                Some(known) => known.transfer_syntaxes.push(transfer_syntax),
                None => sop_classes.push(SopClass::new(sop_class, [transfer_syntax])),
            }
        }
        Self {
            sop_classes,
            stored: Arc::default(),
            status: Arc::new(|_| Status::SUCCESS),
        }
    }

    fn with_status(mut self, status: impl Fn(Uid) -> Status + Send + Sync + 'static) -> Self {
        self.status = Arc::new(status);
        self
    }

    pub(super) fn stored(&self) -> Vec<Stored> {
        self.stored.lock().expect("not poisoned").clone()
    }
}

impl Service for Capture {
    fn sop_classes(&self) -> Vec<SopClass> {
        self.sop_classes.clone()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_STORE_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CStoreRq(request) = operation.command().clone() else {
            return;
        };
        let mut data = Vec::new();
        if let Some(mut reader) = operation.data() {
            reader.read_to_end(&mut data).await.expect("the data set");
        }
        let status = request
            .sop_instance
            .uid()
            .map_or(Status::SUCCESS, |uid| (self.status)(uid));
        self.stored.lock().expect("not poisoned").push(Stored {
            association: operation.connection().id,
            sop_class: request.sop_class.uid().expect("a UID"),
            sop_instance: request.sop_instance.clone(),
            transfer_syntax: operation.context().transfer_syntax,
            data,
            request: request.clone(),
        });
        let response = CStoreRsp::answering(&request, status);
        let _ = operation.respond(&response.into(), None::<&[u8]>).await;
    }
}

/// A server running `handler` on 127.0.0.1, until the sender is used or dropped.
pub(super) struct Running {
    pub(super) address: SocketAddr,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<()>,
}

impl Running {
    pub(super) async fn start(handler: impl Handler) -> Self {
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

    /// A server whose SCP has the service `capture`.
    pub(super) async fn capturing(capture: &Capture) -> Self {
        Self::start(Scp::new(identity()).with_service(capture.clone())).await
    }

    pub(super) async fn stop(self) {
        let _ = self.stop.send(());
        soon(self.serving).await.expect("the server ends");
    }
}

/// Every outcome of sending `instances` with `scu` to `address`.
pub(super) async fn run(
    scu: &StoreScu,
    address: SocketAddr,
    instances: Vec<Instance>,
) -> Vec<Outcome> {
    let mut run = scu.run(address, instances);
    let mut outcomes = Vec::new();
    while let Some(outcome) = soon(run.next()).await {
        outcomes.push(outcome);
    }
    outcomes
}

/// A file in the temporary directory, removed when dropped.
pub(super) struct TempFile(pub(super) PathBuf);

impl TempFile {
    pub(super) fn with(name: &str, bytes: &[u8]) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("dcmkit-540-it-{}-{n}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).expect("written");
        Self(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// An element in Explicit VR Little Endian of a VR with a 2-byte length.
fn element(tag: Tag, vr: [u8; 2], value: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&tag.group.to_le_bytes());
    bytes.extend_from_slice(&tag.element.to_le_bytes());
    bytes.extend_from_slice(&vr);
    bytes.extend_from_slice(&u16::try_from(value.len()).expect("short").to_le_bytes());
    bytes.extend_from_slice(value);
    bytes
}

/// A UID value, padded to an even length.
fn padded(uid: Uid) -> Vec<u8> {
    let mut value = uid.as_str().as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    value
}

// --- Data sets arrive as they are stored ---

/// A Part-10 file that departs from the standard every way that does not keep its header from
/// being read: its File Meta Information Group Length (0002,0000) is wrong, its transfer syntax
/// is a private one the library cannot decode, and its data set is not even made of elements.
/// The file, and where its data set starts.
fn non_conformant_file(
    sop_class: Uid,
    sop_instance: Uid,
    transfer_syntax: Uid,
) -> (Vec<u8>, usize) {
    non_conformant_file_of(&padded(sop_class), &padded(sop_instance), transfer_syntax)
}

/// [`non_conformant_file`], with these values of Media Storage SOP Class UID (0002,0002) and
/// Media Storage SOP Instance UID (0002,0003), as they are stored.
fn non_conformant_file_of(
    sop_class: &[u8],
    sop_instance: &[u8],
    transfer_syntax: Uid,
) -> (Vec<u8>, usize) {
    let mut meta = Vec::new();
    // OB has a 4-byte length, after two reserved bytes (PS3.5 §7.1.2).
    let version = tags::FILE_META_INFORMATION_VERSION;
    meta.extend_from_slice(&version.group.to_le_bytes());
    meta.extend_from_slice(&version.element.to_le_bytes());
    meta.extend_from_slice(b"OB\0\0\x02\0\0\0\0\x01");
    meta.extend(element(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        *b"UI",
        sop_class,
    ));
    meta.extend(element(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        *b"UI",
        sop_instance,
    ));
    meta.extend(element(
        tags::TRANSFER_SYNTAX_UID,
        *b"UI",
        &padded(transfer_syntax),
    ));
    let mut file = vec![0x42; 128];
    file.extend_from_slice(b"DICM");
    // Ten bytes too many.
    let wrong = u32::try_from(meta.len() + 10).expect("short");
    file.extend(element(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        *b"UL",
        &wrong.to_le_bytes(),
    ));
    file.extend(meta);
    let start = file.len();
    // An element with no VR, a value cut off, and bytes that are not UTF-8: all the same to a
    // sender that does not decode.
    file.extend_from_slice(b"\x08\x00\x16\x00ZZ\xff\xff\x00\x01\x02\x03\xfe\xff\xe0\x00\x80\x81");
    (file, start)
}

// Covers: REQ-SVC-0007, REQ-SVC-0002
#[tokio::test]
async fn a_non_conformant_file_arrives_byte_identical() {
    let sop_class = uid(uids::CT_IMAGE_STORAGE);
    let private = made_up(77);
    let (bytes, start) = non_conformant_file(sop_class, made_up(1), private);
    let file = TempFile::with("non-conformant.dcm", &bytes);
    let header = read_file_header_from(
        &mut std::fs::File::open(&file.0).expect("opened"),
        ReadOptions::new(),
    )
    .expect("a header");
    assert!(!header.warnings.is_empty(), "the Group Length is wrong");
    assert_eq!(header.dataset_start, start as u64);

    let instance = Instance::open(&file.0).await.expect("an instance");
    assert_eq!(instance.sop_class(), sop_class);
    assert_eq!(*instance.sop_instance(), Name::Valid(made_up(1)));
    assert_eq!(instance.transfer_syntax(), private);
    assert_eq!(instance.path(), Some(file.0.as_path()));

    let capture = Capture::new([(sop_class, private)]);
    let server = Running::capturing(&capture).await;
    let outcomes = run(&scu(), server.address, vec![instance]).await;
    server.stop().await;

    let [outcome] = &outcomes[..] else {
        panic!("one outcome: {outcomes:?}")
    };
    assert!(outcome.is_stored(), "{outcome:?}");
    let [stored] = &capture.stored()[..] else {
        panic!("one instance stored")
    };
    assert_eq!(stored.sop_class, sop_class);
    assert_eq!(stored.sop_instance, Name::Valid(made_up(1)));
    assert_eq!(stored.transfer_syntax, private);
    assert_eq!(stored.data, bytes[start..], "byte for byte");
}

// Covers: REQ-SVC-0007, REQ-NET-0004
// The owner's decision on #652: sent as it is stored, and reported.
#[tokio::test]
async fn a_malformed_sop_instance_uid_that_is_ui_text_is_sent_as_stored_and_reported() {
    let sop_class = uid(uids::CT_IMAGE_STORAGE);
    let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    // An empty component, of odd length, stored padded with a NUL; a leading zero, of even
    // length, stored as it is.
    let empty_component = b"1.2.826.0.1.3680043.9.9999.540..1".to_vec();
    let leading_zero = b"1.2.826.0.1.3680043.9.9999.540.012".to_vec();
    assert_eq!(empty_component.len() % 2, 1);
    assert_eq!(leading_zero.len() % 2, 0);
    let mut files = Vec::new();
    let mut instances = Vec::new();
    for (stored, value) in [
        (&empty_component, [&empty_component[..], b"\0"].concat()),
        (&leading_zero, leading_zero.clone()),
    ] {
        let (bytes, start) = non_conformant_file_of(&padded(sop_class), &value, explicit);
        let file = TempFile::with("malformed-uid.dcm", &bytes);
        let instance = Instance::open(&file.0).await.expect("an instance");
        // Without its padding, as a UID would be.
        assert_eq!(*instance.sop_instance(), Name::Invalid(stored.clone()));
        instances.push(instance);
        files.push((file, bytes, start));
    }
    // One the SCP accepts no context for: not sent, so not reported.
    let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
    let (bytes, _) = non_conformant_file_of(&padded(sop_class), &leading_zero, implicit);
    let refused_file = TempFile::with("malformed-uid-implicit.dcm", &bytes);
    let refused = Instance::open(&refused_file.0).await.expect("an instance");
    assert!(refused.malformed_sop_instance().is_some());
    let mut instances_sent = instances.clone();
    instances_sent.push(refused);
    assert_eq!(
        instances[0].malformed_sop_instance(),
        Some(UidError::EmptyComponent { offset: 31 })
    );
    assert_eq!(
        instances[1].malformed_sop_instance(),
        Some(UidError::LeadingZero { offset: 31 })
    );

    let capture = Capture::new([(sop_class, explicit)]);
    let server = Running::capturing(&capture).await;
    let outcomes = run(&scu(), server.address, instances_sent).await;
    server.stop().await;

    assert_eq!(outcomes.len(), 3);
    for outcome in &outcomes {
        if let Some(instance) = instances.get(outcome.index) {
            assert!(outcome.is_stored(), "{outcome:?}");
            assert_eq!(
                outcome.malformed_sop_instance,
                instance.malformed_sop_instance()
            );
        } else {
            assert!(
                matches!(
                    outcome.result,
                    Err(NotSent::Store(StoreError::NotAccepted { .. }))
                ),
                "{outcome:?}"
            );
            assert_eq!(outcome.transfer_syntax, None);
            assert_eq!(outcome.malformed_sop_instance, None);
        }
    }
    let stored = capture.stored();
    assert_eq!(stored.len(), 2);
    // Our own SCP receives it as stored, without the NUL that pads it to an even length (PS3.5
    // §9.1).
    assert_eq!(
        stored[0].sop_instance,
        Name::Invalid(empty_component.clone())
    );
    assert_eq!(stored[1].sop_instance, Name::Invalid(leading_zero));
    for (stored, (_, bytes, start)) in stored.iter().zip(&files) {
        assert_eq!(stored.data, bytes[*start..], "byte for byte");
    }

    // A well-formed UID is reported as nothing.
    let well_formed = encoded(uids::CT_IMAGE_STORAGE, 1, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(well_formed.malformed_sop_instance(), None);
}

// Covers: REQ-SVC-0007
#[tokio::test]
async fn a_malformed_uid_that_is_no_ui_text_or_a_malformed_sop_class_is_refused() {
    let sop_class = padded(uid(uids::CT_IMAGE_STORAGE));
    let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let too_long = format!("1..{}", "2".repeat(62));
    for (class, instance, tag, what) in [
        // Another character than a digit or a period.
        (
            &sop_class[..],
            &b"1.2.3a\0"[..],
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            UidError::InvalidCharacter {
                byte: b'a',
                offset: 5,
            },
        ),
        // Longer than 64 characters (PS3.5 Table 6.2-1).
        (
            &sop_class[..],
            too_long.as_bytes(),
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            UidError::TooLong { len: 65 },
        ),
        // A malformed SOP Class, which has to match an abstract syntax.
        (
            &b"1.2.840.10008..1\0"[..],
            &b"1.2.3\0"[..],
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            UidError::EmptyComponent { offset: 14 },
        ),
    ] {
        let (bytes, _) = non_conformant_file_of(class, instance, explicit);
        let file = TempFile::with("refused-uid.dcm", &bytes);
        let error = Instance::open(&file.0).await.expect_err("refused");
        assert!(
            matches!(error, InstanceError::InvalidUid { tag: found, source, .. }
                if found == tag && source == what),
            "{error:?}"
        );
    }
    // Empty, but for its padding: no UID at all.
    let (bytes, _) = non_conformant_file_of(&sop_class, b"\0\0", explicit);
    let file = TempFile::with("empty-uid.dcm", &bytes);
    let error = Instance::open(&file.0).await.expect_err("refused");
    assert!(
        matches!(error, InstanceError::MissingUid { tag } if tag == tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        "{error:?}"
    );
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
const NON_CONFORMANT: [(&str, &str); 3] = [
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

/// A corpus file whose Media Storage SOP Instance UID (0002,0003) has an empty component,
/// `1.2.826.0.1.3680043.2.1143..20060209004943657.84`: sent as it is stored, and reported.
const MALFORMED_UID: (&str, &str) = (
    "gdcm/ExplicitVRforPublicElementsImplicitVRforShadowElements.dcm",
    "90a03cb556b00f9c589ece185696c190d7b9f5c0e0e553674af3f2c4de83614e",
);

// Covers: REQ-SVC-0007
#[tokio::test]
async fn non_conformant_corpus_files_arrive_byte_identical() {
    let Some(dir) = corpus_dir() else {
        eprintln!("no corpus cache: run `cargo xtask corpus fetch`, or set CORPUS_DIR");
        return;
    };
    let mut files = Vec::new();
    for (id, sha256) in NON_CONFORMANT.into_iter().chain([MALFORMED_UID]) {
        let path = dir.join(sha256);
        if !path.is_file() {
            eprintln!("{id} is not in the corpus cache");
            continue;
        }
        let instance = Instance::open(&path).await.expect(id);
        files.push((id, std::fs::read(&path).expect(id), instance));
    }
    let capture = Capture::new(
        files
            .iter()
            .map(|(_, _, instance)| (instance.sop_class(), instance.transfer_syntax())),
    );
    let server = Running::capturing(&capture).await;
    let instances = files
        .iter()
        .map(|(_, _, instance)| instance.clone())
        .collect();
    let outcomes = run(&scu(), server.address, instances).await;
    server.stop().await;

    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let stored = capture.stored();
    assert_eq!(stored.len(), files.len());
    for ((stored, (id, bytes, instance)), outcome) in stored.iter().zip(&files).zip(&outcomes) {
        let start =
            bytes.len() - usize::try_from(instance.data_len().expect("known")).expect("fits");
        assert_eq!(stored.data, bytes[start..], "{id} byte for byte");
        assert_eq!(stored.transfer_syntax, instance.transfer_syntax(), "{id}");
        assert_eq!(&stored.sop_instance, instance.sop_instance(), "{id}");
        // Reported, and sent with its UID unchanged.
        let malformed = (*id == MALFORMED_UID.0).then_some(UidError::EmptyComponent { offset: 27 });
        assert_eq!(instance.malformed_sop_instance(), malformed, "{id}");
        assert_eq!(outcome.malformed_sop_instance, malformed, "{id}");
    }
}

// --- Contexts refused ---

/// An SCP that serves CT Image Storage in Explicit VR Little Endian only.
fn ct_in_explicit_only() -> Capture {
    Capture::new([(
        uid(uids::CT_IMAGE_STORAGE),
        uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
    )])
}

fn encoded(sop_class: &str, n: usize, transfer_syntax: &str) -> Instance {
    Instance::from_encoded(
        uid(sop_class),
        made_up(n),
        uid(transfer_syntax),
        vec![7; 16],
    )
    .expect("an instance")
}

// Covers: REQ-SVC-0007
#[tokio::test]
async fn a_refused_context_is_reported_and_nothing_is_converted_or_sent() {
    let capture = ct_in_explicit_only();
    let server = Running::capturing(&capture).await;
    let explicit = uids::EXPLICIT_VR_LITTLE_ENDIAN;
    let implicit = uids::IMPLICIT_VR_LITTLE_ENDIAN;
    let ct_implicit = encoded(uids::CT_IMAGE_STORAGE, 1, implicit);
    let mr_explicit = encoded(uids::MR_IMAGE_STORAGE, 2, explicit);
    let ct_explicit = encoded(uids::CT_IMAGE_STORAGE, 3, explicit);
    let instances = [ct_implicit, mr_explicit, ct_explicit];

    // On an association of its own, which goes on after each refusal.
    let contexts = propose(&instances).remove(0);
    assert_eq!(contexts.len(), 3);
    let request = AssociationRequest::new(
        "STORE_SCP".parse().expect("a title"),
        "STORE_SCU".parse().expect("a title"),
        identity(),
        contexts,
    );
    let mut association = soon(Association::connect(
        server.address,
        request,
        &AssociationOptions::new(),
    ))
    .await
    .expect("an association");
    for refused in &instances[..2] {
        let error = soon(store(&mut association, refused, Priority::Medium))
            .await
            .expect_err("refused");
        assert!(
            matches!(
                error,
                StoreError::NotAccepted { sop_class, transfer_syntax }
                    if sop_class == refused.sop_class()
                        && transfer_syntax == refused.transfer_syntax()
            ),
            "{error:?}"
        );
    }
    assert!(capture.stored().is_empty(), "nothing sent");
    let response = soon(store(&mut association, &instances[2], Priority::High))
        .await
        .expect("stored");
    assert_eq!(response.status, Status::SUCCESS);
    soon(association.release()).await.expect("released");

    // In a run, each reported for itself.
    let outcomes = run(&scu(), server.address, instances.to_vec()).await;
    server.stop().await;
    let results: Vec<_> = outcomes
        .iter()
        .map(|outcome| match &outcome.result {
            Ok(response) => Ok(response.status),
            Err(NotSent::Store(StoreError::NotAccepted { .. })) => Err("not accepted"),
            Err(other) => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        results,
        [
            Err("not accepted"),
            Err("not accepted"),
            Ok(Status::SUCCESS)
        ]
    );
    // Sent in the transfer syntax it is stored in, or not at all.
    let sent: Vec<_> = outcomes
        .iter()
        .map(|outcome| outcome.transfer_syntax)
        .collect();
    let explicit = Uid::new(explicit).expect("a UID");
    assert_eq!(sent, [None, None, Some(explicit)]);
    let stored = capture.stored();
    assert_eq!(stored.len(), 2, "the CT in Explicit VR, twice");
    for stored in &stored {
        assert_eq!(stored.sop_instance, Name::Valid(made_up(3)));
        assert_eq!(stored.transfer_syntax, uids::EXPLICIT_VR_LITTLE_ENDIAN);
        assert_eq!(stored.data, [7; 16], "as it was given");
    }
}

// --- Statuses ---

/// Answers SOP Instance 1 and 4 with Success, 2 with Warning (Coercion of data elements,
/// B000H), 3 with Failure (Out of resources, A700H) (PS3.4 Table B.2-1).
fn by_instance(sop_instance: Uid) -> Status {
    match sop_instance {
        uid if uid == made_up(2) => Status::from_code(0xB000),
        uid if uid == made_up(3) => Status::from_code(0xA700),
        _ => Status::SUCCESS,
    }
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn each_instance_has_its_status_and_a_failure_ends_the_run_only_if_asked() {
    let capture = ct_in_explicit_only().with_status(by_instance);
    let server = Running::capturing(&capture).await;
    let instances: Vec<_> = (1..=4)
        .map(|n| encoded(uids::CT_IMAGE_STORAGE, n, uids::EXPLICIT_VR_LITTLE_ENDIAN))
        .collect();

    let outcomes = run(&scu(), server.address, instances.clone()).await;
    let classes: Vec<_> = outcomes
        .iter()
        .map(|outcome| outcome.result.as_ref().expect("sent").status.class())
        .collect();
    assert_eq!(
        classes,
        [
            StatusClass::Success,
            StatusClass::Warning,
            StatusClass::Failure,
            StatusClass::Success
        ]
    );
    let stored: Vec<_> = outcomes.iter().map(Outcome::is_stored).collect();
    assert_eq!(stored, [true, true, false, true]);
    let indices: Vec<_> = outcomes.iter().map(|outcome| outcome.index).collect();
    assert_eq!(indices, [0, 1, 2, 3]);

    let stopping = scu().with_stop_on_failure(true);
    let outcomes = run(&stopping, server.address, instances).await;
    server.stop().await;
    assert_eq!(outcomes.len(), 4);
    assert!(outcomes[1].is_stored(), "a warning is no failure");
    assert_eq!(
        outcomes[2].result.as_ref().expect("sent").status,
        Status::from_code(0xA700)
    );
    assert!(matches!(outcomes[3].result, Err(NotSent::Stopped)));
    assert_eq!(
        capture.stored().len(),
        4 + 3,
        "the fourth not sent the second time"
    );
}

// --- More than one association ---

// Covers: REQ-SVC-0007
#[tokio::test]
async fn more_than_128_pairs_are_sent_over_more_associations() {
    let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let sop_classes: Vec<_> = (0..130).map(|n| made_up(1000 + n)).collect();
    let capture = Capture::new(sop_classes.iter().map(|&sop_class| (sop_class, explicit)));
    let server = Running::capturing(&capture).await;
    let instances: Vec<_> = sop_classes
        .iter()
        .enumerate()
        .map(|(n, &sop_class)| {
            Instance::from_encoded(sop_class, made_up(n), explicit, vec![0; 2]).expect("even")
        })
        .collect();
    let outcomes = run(&scu(), server.address, instances).await;
    server.stop().await;

    assert_eq!(outcomes.len(), 130);
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let stored = capture.stored();
    let associations: BTreeSet<_> = stored.iter().map(|stored| stored.association).collect();
    assert_eq!(associations.len(), 2);
    let mut per_association: HashMap<u64, usize> = HashMap::new();
    for stored in &stored {
        *per_association.entry(stored.association).or_default() += 1;
    }
    let mut counts: Vec<_> = per_association.into_values().collect();
    counts.sort_unstable();
    assert_eq!(counts, [2, 128]);
}

/// The SCP of [`Capture`] in its answer, which in its first association stores the first
/// instance, and then ends the association, as the server releases it, in place of the
/// response to the second. The associations after it are served as `Scp` serves them.
struct LosesTheFirst {
    scp: Scp,
    served: AtomicUsize,
}

impl Handler for LosesTheFirst {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        self.scp.answer(connection, request).await
    }

    async fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        if self.served.fetch_add(1, Ordering::SeqCst) > 0 {
            return self.scp.serve(connection, association, shutdown).await;
        }
        let Ok(Received::Message(Message {
            context_id,
            command: Ok(Command::CStoreRq(request)),
            ..
        })) = association.receive().await
        else {
            return;
        };
        let response = CStoreRsp::answering(&request, Status::SUCCESS);
        let _ = association
            .send(context_id, &response.into(), None::<&[u8]>)
            .await;
        // The second request is received, and not answered.
        let _ = association.receive().await;
    }
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_lost_association_leaves_its_instances_unsent_and_the_run_goes_on() {
    let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let sop_classes: Vec<_> = (0..130).map(|n| made_up(1000 + n)).collect();
    let capture = Capture::new(sop_classes.iter().map(|&sop_class| (sop_class, explicit)));
    let handler = LosesTheFirst {
        scp: Scp::new(identity()).with_service(capture.clone()),
        served: AtomicUsize::new(0),
    };
    let server = Running::start(handler).await;
    let instances: Vec<_> = sop_classes
        .iter()
        .enumerate()
        .map(|(n, &sop_class)| {
            Instance::from_encoded(sop_class, made_up(n), explicit, vec![0; 2]).expect("even")
        })
        .collect();
    let outcomes = run(&scu(), server.address, instances).await;
    server.stop().await;

    assert_eq!(outcomes.len(), 130);
    assert!(outcomes[0].is_stored());
    assert!(
        matches!(outcomes[1].result, Err(NotSent::Store(ref error)) if matches!(error, StoreError::Released)),
        "{:?}",
        outcomes[1]
    );
    assert!(
        outcomes[2..128]
            .iter()
            .all(|outcome| matches!(outcome.result, Err(NotSent::AssociationLost)))
    );
    // The next association goes on.
    let indices: Vec<_> = outcomes[128..]
        .iter()
        .map(|outcome| outcome.index)
        .collect();
    assert_eq!(indices, [128, 129]);
    assert!(outcomes[128..].iter().all(Outcome::is_stored));
}

/// A message an SCP sends before the response to the first C-STORE of its first association.
#[derive(Clone, Copy)]
enum Stray {
    /// A C-ECHO-RSP: another command.
    Echo,
    /// A C-STORE-RSP to another Message ID.
    OtherMessageId,
}

/// The SCP of [`Capture`] in its answer, which in its first association sends `stray` before
/// the response to the first C-STORE, and goes on answering in step, one response behind: so
/// every later instance would be told the response to the one before it. The associations after
/// it are served as `Scp` serves them.
struct StrayFirst {
    scp: Scp,
    stray: Stray,
    served: AtomicUsize,
}

impl Handler for StrayFirst {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        self.scp.answer(connection, request).await
    }

    async fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        if self.served.fetch_add(1, Ordering::SeqCst) > 0 {
            return self.scp.serve(connection, association, shutdown).await;
        }
        let mut first = true;
        while let Ok(Received::Message(Message {
            context_id,
            command: Ok(Command::CStoreRq(request)),
            ..
        })) = association.receive().await
        {
            if first {
                first = false;
                let stray: Command = match self.stray {
                    Stray::Echo => CEchoRsp::answering(
                        &CEchoRq::new(request.message_id, uid(uids::VERIFICATION)),
                        Status::SUCCESS,
                    )
                    .into(),
                    Stray::OtherMessageId => {
                        let mut other = request.clone();
                        other.message_id = request.message_id.wrapping_add(100);
                        CStoreRsp::answering(&other, Status::SUCCESS).into()
                    }
                };
                let _ = association.send(context_id, &stray, None::<&[u8]>).await;
            }
            let response = CStoreRsp::answering(&request, Status::SUCCESS);
            let _ = association
                .send(context_id, &response.into(), None::<&[u8]>)
                .await;
        }
    }
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_message_in_place_of_a_response_ends_the_association_and_the_run_goes_on() {
    for stray in [Stray::Echo, Stray::OtherMessageId] {
        let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let sop_classes: Vec<_> = (0..130).map(|n| made_up(1000 + n)).collect();
        let capture = Capture::new(sop_classes.iter().map(|&sop_class| (sop_class, explicit)));
        let handler = StrayFirst {
            scp: Scp::new(identity()).with_service(capture.clone()),
            stray,
            served: AtomicUsize::new(0),
        };
        let server = Running::start(handler).await;
        let instances: Vec<_> = sop_classes
            .iter()
            .enumerate()
            .map(|(n, &sop_class)| {
                Instance::from_encoded(sop_class, made_up(n), explicit, vec![0; 2]).expect("even")
            })
            .collect();
        let outcomes = run(&scu(), server.address, instances).await;
        server.stop().await;

        assert_eq!(outcomes.len(), 130);
        let first = &outcomes[0].result;
        match stray {
            Stray::Echo => assert!(
                matches!(
                    first,
                    Err(NotSent::Store(StoreError::Unexpected(field)))
                        if *field == CommandField::C_ECHO_RSP
                ),
                "{first:?}"
            ),
            Stray::OtherMessageId => assert!(
                matches!(
                    first,
                    Err(NotSent::Store(StoreError::MessageIdMismatch { sent, received }))
                        if *received == sent.wrapping_add(100)
                ),
                "{first:?}"
            ),
        }
        // None of them told the response to the one before.
        assert!(
            outcomes[1..128]
                .iter()
                .all(|outcome| matches!(outcome.result, Err(NotSent::AssociationLost)))
        );
        let indices: Vec<_> = outcomes[128..]
            .iter()
            .map(|outcome| outcome.index)
            .collect();
        assert_eq!(indices, [128, 129]);
        assert!(outcomes[128..].iter().all(Outcome::is_stored));
    }
}

// Covers: REQ-SVC-0002
#[tokio::test]
async fn an_scp_that_cannot_be_reached_leaves_each_instance_unsent() {
    // A port that was open a moment ago, and is closed now.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("its address");
    drop(listener);
    let instances: Vec<_> = (1..=2)
        .map(|n| encoded(uids::CT_IMAGE_STORAGE, n, uids::EXPLICIT_VR_LITTLE_ENDIAN))
        .collect();
    let outcomes = run(&scu(), address, instances).await;
    assert_eq!(outcomes.len(), 2);
    assert!(outcomes.iter().all(|outcome| matches!(
        &outcome.result,
        Err(NotSent::Associate(error)) if matches!(**error, AssociateError::Connect(_))
    )));
}

// --- Data sets built in memory ---

// Covers: REQ-SVC-0002
#[tokio::test]
async fn a_data_set_built_in_memory_is_sent_as_encoded() {
    let mut dataset = Dataset::new();
    dataset
        .set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
        .set_uid(tags::SOP_INSTANCE_UID, made_up(9).as_str())
        .expect("a UID");
    dataset
        .set_str(tags::PATIENT_NAME, "DOE^JOHN")
        .expect("a name");
    dataset.set_u16s(tags::ROWS, &[512]).expect("a value");
    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    let deflated = TransferSyntax::DeflatedExplicitVrLittleEndian;
    let ct = uid(uids::CT_IMAGE_STORAGE);
    let capture = Capture::new([(ct, uid(explicit.uid())), (ct, uid(deflated.uid()))]);
    let server = Running::capturing(&capture).await;
    let instances = vec![
        Instance::from_dataset(&dataset, explicit).expect("an instance"),
        Instance::from_dataset(&dataset, deflated).expect("an instance"),
    ];
    assert_eq!(*instances[0].sop_instance(), Name::Valid(made_up(9)));
    assert_eq!(instances[0].path(), None);
    let outcomes = run(&scu(), server.address, instances).await;
    server.stop().await;
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");

    let mut encoded = Vec::new();
    encode_dataset(&dataset, explicit, EncodeOptions::new(), &mut encoded).expect("encoded");
    let stored = capture.stored();
    assert_eq!(stored[0].transfer_syntax, explicit.uid());
    assert_eq!(stored[0].data, encoded);
    assert_eq!(stored[1].transfer_syntax, deflated.uid());
    assert_eq!(stored[1].data.len() % 2, 0, "padded");
    assert_eq!(
        inflate(&stored[1].data, 1 << 20).expect("inflates"),
        encoded
    );
}

/// The data set read off disk is what [`Instance::data`] gives, in full.
#[tokio::test]
async fn the_data_set_of_a_file_is_read_from_where_it_starts() {
    let (bytes, start) = non_conformant_file(uid(uids::CT_IMAGE_STORAGE), made_up(5), made_up(78));
    let file = TempFile::with("data.dcm", &bytes);
    let instance = Instance::open(&file.0).await.expect("an instance");
    assert_eq!(instance.data_len(), Some((bytes.len() - start) as u64));
    let mut data = Vec::new();
    instance
        .data()
        .await
        .expect("opened")
        .read_to_end(&mut data)
        .await
        .expect("read");
    assert_eq!(data, bytes[start..]);

    // Cut short since it was opened: an error, not a data set cut short.
    std::fs::write(&file.0, &bytes[..bytes.len() - 4]).expect("written");
    let mut data = Vec::new();
    let error = instance
        .data()
        .await
        .expect("opened")
        .read_to_end(&mut data)
        .await
        .expect_err("cut short");
    assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
}
