//! The parts of the Storage SCU that need its insides: the plan of the associations, which
//! errors end one, and that a large data set is never held whole.

use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll};

use crate::core::{Tag, Uid, UidError, Vr};
use crate::dictionary::{tags, uids};
use crate::encoding::{EncodeOptions, TransferSyntax};
use crate::net::association::{Association, AssociationError, AssociationOptions, Incoming};
use crate::net::dimse::{CStoreRsp, Command, CommandField, Priority, Status};
use crate::net::negotiation::{Answer, Name};
use crate::net::server::{Connection, Handler, Shutdown};
use crate::object::{DataElement, Dataset, DicomFile, FileMeta};
use crate::parser::{Implementation, WriteOptions, encode_dataset, write_file};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

use super::scu::{MAX_CONTEXTS, context_for, plan, send};
use super::{Instance, InstanceError, StoreError, propose};
use crate::services::scp::{Operation, Scp, Service, SopClass};

fn uid(text: &str) -> Uid {
    Uid::new(text).expect("a UID")
}

/// A made-up UID under a test root, numbered `n`.
fn made_up(n: usize) -> Uid {
    uid(&format!("1.2.826.0.1.3680043.9.9999.540.{n}"))
}

fn explicit() -> Uid {
    uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)
}

fn encoded(sop_class: Uid, n: usize, transfer_syntax: Uid) -> Instance {
    Instance::from_encoded(sop_class, made_up(n), transfer_syntax, vec![0; 8]).expect("even")
}

// --- The plan of the associations ---

// Covers: REQ-SVC-0007
#[test]
fn one_context_per_sop_class_and_transfer_syntax_proposing_only_that_one() {
    let ct = uid(uids::CT_IMAGE_STORAGE);
    let mr = uid(uids::MR_IMAGE_STORAGE);
    let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
    let instances = [
        encoded(ct, 1, explicit()),
        encoded(mr, 2, explicit()),
        encoded(ct, 3, explicit()),
        encoded(ct, 4, implicit),
    ];
    let [contexts] = &propose(&instances)[..] else {
        panic!("one association");
    };
    let proposed: Vec<_> = contexts
        .iter()
        .map(|context| {
            (
                context.id,
                context.abstract_syntax.clone(),
                context.transfer_syntaxes.clone(),
            )
        })
        .collect();
    assert_eq!(
        proposed,
        [
            (1, ct.into(), vec![explicit().into()]),
            (3, mr.into(), vec![explicit().into()]),
            (5, ct.into(), vec![implicit.into()]),
        ],
        "in the order first met"
    );
    let batches = plan(&instances);
    assert_eq!(batches[0].instances, [0, 1, 2, 3]);
}

#[test]
fn more_than_128_pairs_take_more_associations_each_numbered_from_1() {
    let instances: Vec<_> = (0..300)
        .map(|n| encoded(made_up(1000 + n % 130), n, explicit()))
        .collect();
    let associations = propose(&instances);
    let sizes: Vec<_> = associations.iter().map(Vec::len).collect();
    assert_eq!(sizes, [MAX_CONTEXTS, 2]);
    for contexts in &associations {
        let ids: Vec<_> = contexts.iter().map(|context| context.id).collect();
        let odd: Vec<_> = (1..=255).step_by(2).take(contexts.len()).collect();
        assert_eq!(ids, odd);
    }
    let batches = plan(&instances);
    // An instance goes with the association that has its pair, in the order given.
    assert!(batches[1].instances.iter().all(|&index| index % 130 >= 128));
    assert_eq!(batches[0].instances.len() + batches[1].instances.len(), 300);
    assert!(batches[0].instances.is_sorted());
    assert!(propose(&[]).is_empty());
}

#[test]
fn which_errors_end_the_association() {
    let goes_on = [
        StoreError::NotAccepted {
            sop_class: explicit(),
            transfer_syntax: explicit(),
        },
        StoreError::Open(io::Error::other("gone")),
        StoreError::Unexpected(CommandField::C_ECHO_RSP),
        StoreError::MessageIdMismatch {
            sent: 1,
            received: 2,
        },
        StoreError::Association(AssociationError::ContextNotAccepted { context_id: 3 }),
    ];
    assert!(goes_on.iter().all(|error| !error.ends_association()));
    // Of those, the ones after which the response may still come.
    let out_of_step: Vec<_> = goes_on.iter().map(StoreError::out_of_step).collect();
    assert_eq!(out_of_step, [false, false, true, true, false]);
    let over = [
        StoreError::Released,
        StoreError::Association(AssociationError::Closed),
        StoreError::Association(AssociationError::Source(io::Error::other("cut"))),
    ];
    assert!(over.iter().all(StoreError::ends_association));
}

// --- Instances ---

/// A file in the temporary directory, removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("dcmkit-540-{}-{n}-{name}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A Part-10 file of a data set with `elements`, written in Explicit VR Little Endian.
fn part10(elements: &[(Tag, &str)]) -> Vec<u8> {
    let mut dataset = Dataset::new();
    for &(tag, value) in elements {
        dataset.set_uid(tag, value).expect("a UID");
    }
    let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset);
    write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::new(),
    )
    .expect("written")
    .bytes
}

#[cfg_attr(miri, ignore = "Miri cannot run the blocking pool of tokio::fs")]
#[tokio::test]
async fn an_instance_needs_the_uids_of_its_file_meta_information() {
    let file = TempFile::new("bare.dcm");
    // A bare data set, without File Meta Information.
    let mut dataset = Dataset::new();
    dataset
        .set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    let mut bare = Vec::new();
    encode_dataset(
        &dataset,
        TransferSyntax::ImplicitVrLittleEndian,
        EncodeOptions::new(),
        &mut bare,
    )
    .expect("encoded");
    std::fs::write(&file.0, &bare).expect("written");
    assert!(matches!(
        Instance::open(&file.0).await,
        Err(InstanceError::NoFileMeta)
    ));

    std::fs::write(&file.0, b"not DICOM at all").expect("written");
    assert!(matches!(
        Instance::open(&file.0).await,
        Err(InstanceError::Read(_))
    ));

    let missing = TempFile::new("missing.dcm");
    assert!(matches!(
        Instance::open(&missing.0).await,
        Err(InstanceError::Io(_))
    ));
}

/// All the bytes of `instance`'s data set, or the error of reading them.
async fn read_all(instance: &Instance) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    instance.data().await?.read_to_end(&mut bytes).await?;
    Ok(bytes)
}

#[cfg_attr(miri, ignore = "Miri cannot run the blocking pool of tokio::fs")]
#[tokio::test]
async fn an_instance_from_a_file_is_read_only_when_it_is_sent() {
    let ct = uid(uids::CT_IMAGE_STORAGE);
    let file = TempFile::new("lazy.dcm");
    // Nothing is read: the file does not exist yet.
    let instance = Instance::from_file(&file.0, ct, made_up(1), explicit());
    assert_eq!(instance.path(), Some(file.0.as_path()));
    assert_eq!(instance.data_len(), None);
    assert_eq!(
        read_all(&instance).await.map_err(|error| error.kind()),
        Err(io::ErrorKind::NotFound)
    );

    let bytes = part10(&[
        (tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE),
        (tags::SOP_INSTANCE_UID, made_up(1).as_str()),
    ]);
    std::fs::write(&file.0, &bytes).expect("written");
    let header = crate::parser::read_file_header_from(
        &mut std::fs::File::open(&file.0).expect("opened"),
        crate::parser::ReadOptions::new(),
    )
    .expect("a header");
    let start = usize::try_from(header.dataset_start).expect("fits");
    // The data set as it is stored, after the File Meta Information.
    assert_eq!(read_all(&instance).await.expect("read"), bytes[start..]);

    // The file declares another transfer syntax than the instance's.
    let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
    let mislabelled = Instance::from_file(&file.0, ct, made_up(1), implicit);
    assert_eq!(
        read_all(&mislabelled).await.map_err(|error| error.kind()),
        Err(io::ErrorKind::InvalidData)
    );

    std::fs::write(&file.0, b"not DICOM at all").expect("written");
    assert_eq!(
        read_all(&instance).await.map_err(|error| error.kind()),
        Err(io::ErrorKind::InvalidData)
    );
}

#[cfg_attr(miri, ignore = "Miri cannot run the blocking pool of tokio::fs")]
#[tokio::test]
async fn an_instance_from_a_bare_data_set_is_sent_whole_in_the_callers_transfer_syntax() {
    let ct = uid(uids::CT_IMAGE_STORAGE);
    let file = TempFile::new("bare-lazy.dcm");
    let mut dataset = Dataset::new();
    dataset
        .set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
        .set_uid(tags::SOP_INSTANCE_UID, made_up(1).as_str())
        .expect("a UID");
    let mut bare = Vec::new();
    encode_dataset(
        &dataset,
        TransferSyntax::ImplicitVrLittleEndian,
        EncodeOptions::new(),
        &mut bare,
    )
    .expect("encoded");
    std::fs::write(&file.0, &bare).expect("written");
    // `open` refuses it: no File Meta Information names its UIDs.
    assert!(matches!(
        Instance::open(&file.0).await,
        Err(InstanceError::NoFileMeta)
    ));
    // `from_file` sends it whole, in the transfer syntax the caller names.
    let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
    let instance = Instance::from_file(&file.0, ct, made_up(1), implicit);
    assert_eq!(read_all(&instance).await.expect("read"), bare);

    // Led by a group 0002 without a Transfer Syntax UID: from the end of the group.
    let mut explicit_bare = Vec::new();
    encode_dataset(
        &dataset,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
        &mut explicit_bare,
    )
    .expect("encoded");
    let mut meta = Dataset::new();
    meta.set_uid(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, made_up(1).as_str())
        .expect("a UID");
    let mut led = Vec::new();
    encode_dataset(
        &meta,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
        &mut led,
    )
    .expect("encoded");
    led.extend_from_slice(&explicit_bare);
    std::fs::write(&file.0, &led).expect("written");
    let instance = Instance::from_file(&file.0, ct, made_up(1), explicit());
    assert_eq!(read_all(&instance).await.expect("read"), explicit_bare);
}

// Covers: REQ-SVC-0007
// A SOP Instance the caller gives is taken as `open` takes a file's (#652), so that an instance
// is sent the same whether it comes from a file or from memory.
#[test]
fn an_encoded_instance_keeps_a_malformed_sop_instance_that_is_ui_text() {
    let ct = uid(uids::CT_IMAGE_STORAGE);
    let encoded = |name: Name| Instance::from_encoded(ct, name, explicit(), vec![0; 8]);
    // Kept without its padding (PS3.5 §9.1), and reported.
    let instance = encoded(Name::Invalid(b"1.2..345\0".to_vec())).expect("an instance");
    assert_eq!(
        *instance.sop_instance(),
        Name::Invalid(b"1.2..345".to_vec())
    );
    assert_eq!(
        instance.malformed_sop_instance(),
        Some(UidError::EmptyComponent { offset: 4 })
    );
    // A UID once its padding is off is a UID.
    let instance = encoded(Name::Invalid(b"1.2.3\0".to_vec())).expect("an instance");
    assert_eq!(*instance.sop_instance(), Name::Valid(uid("1.2.3")));
    assert_eq!(instance.malformed_sop_instance(), None);
    // And so is one given as malformed though it is a UID.
    let instance = encoded(Name::Invalid(b"1.2.3".to_vec())).expect("an instance");
    assert_eq!(*instance.sop_instance(), Name::Valid(uid("1.2.3")));
    assert_eq!(instance.malformed_sop_instance(), None);
    // What is no UI text is refused, with why.
    let too_long = format!("1..{}", "2".repeat(62)).into_bytes();
    for (bytes, why) in [
        (
            &b"1.2.a"[..],
            UidError::InvalidCharacter {
                byte: b'a',
                offset: 4,
            },
        ),
        (b"\0\0", UidError::Empty),
        (&too_long, UidError::TooLong { len: 65 }),
    ] {
        assert!(
            matches!(
                encoded(Name::Invalid(bytes.to_vec())),
                Err(InstanceError::InvalidUid { tag, source, .. })
                    if tag == tags::AFFECTED_SOP_INSTANCE_UID && source == why
            ),
            "{bytes:?}"
        );
    }
}

// Covers: REQ-SVC-0007
#[cfg_attr(miri, ignore = "Miri cannot run the blocking pool of tokio::fs")]
#[tokio::test]
async fn an_instance_from_a_file_keeps_a_malformed_sop_instance_that_is_ui_text() {
    let ct = uid(uids::CT_IMAGE_STORAGE);
    let file = TempFile::new("lazy-malformed.dcm");
    let bytes = part10(&[
        (tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE),
        (tags::SOP_INSTANCE_UID, "1.2.3"),
    ]);
    std::fs::write(&file.0, &bytes).expect("written");

    let instance = Instance::from_file(&file.0, ct, Name::Invalid(b"1..2\0".to_vec()), explicit());
    assert_eq!(*instance.sop_instance(), Name::Invalid(b"1..2".to_vec()));
    assert_eq!(
        instance.malformed_sop_instance(),
        Some(UidError::EmptyComponent { offset: 2 })
    );
    assert!(!read_all(&instance).await.expect("read").is_empty());

    // One that is no UI text is found when it is to be sent, and nothing is.
    let instance = Instance::from_file(&file.0, ct, Name::Invalid(b"1.2 x".to_vec()), explicit());
    let error = read_all(&instance).await.expect_err("refused");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    let inner = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<InstanceError>());
    assert!(
        matches!(inner, Some(InstanceError::InvalidUid { tag, .. }) if *tag == tags::AFFECTED_SOP_INSTANCE_UID),
        "{error:?}"
    );
}

#[test]
fn a_data_set_needs_its_uids_and_an_even_length() {
    let mut dataset = Dataset::new();
    dataset
        .set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    let ts = TransferSyntax::ExplicitVrLittleEndian;
    assert!(matches!(
        Instance::from_dataset(&dataset, ts),
        Err(InstanceError::MissingUid { tag }) if tag == tags::SOP_INSTANCE_UID
    ));
    dataset.insert(DataElement::bytes(
        tags::SOP_INSTANCE_UID,
        Vr::Ui,
        b"1.02.3\0".to_vec(),
    ));
    assert!(matches!(
        Instance::from_dataset(&dataset, ts),
        Err(InstanceError::InvalidUid { tag, ref value, .. })
            if tag == tags::SOP_INSTANCE_UID && value == "1.02.3"
    ));
    assert!(matches!(
        Instance::from_encoded(explicit(), explicit(), explicit(), vec![0; 7]),
        Err(InstanceError::DataSetLength { len: 7 })
    ));
    assert!(matches!(
        Instance::from_encoded(explicit(), explicit(), explicit(), Vec::new()),
        Err(InstanceError::DataSetLength { len: 0 })
    ));
}

// --- Bounded memory ---

/// Counts what a Storage SCP receives of each data set, as it reads it.
struct Counting {
    received: Arc<AtomicU64>,
}

impl Service for Counting {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(uid(uids::CT_IMAGE_STORAGE), [explicit()])]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_STORE_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CStoreRq(request) = operation.command().clone() else {
            return;
        };
        if let Some(mut data) = operation.data() {
            let mut buf = vec![0; 4096];
            loop {
                match data.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        self.received.fetch_add(read as u64, Ordering::SeqCst);
                    }
                }
            }
        }
        let response = CStoreRsp::answering(&request, Status::SUCCESS);
        let _ = operation.respond(&response.into(), None::<&[u8]>).await;
    }
}

/// A reader of a data set to send, which notes how far it has read ahead of what the peer has
/// received.
struct Instrumented<R> {
    inner: R,
    read: u64,
    received: Arc<AtomicU64>,
    /// The most it has been ahead.
    ahead: u64,
}

impl<R: AsyncRead + Unpin> AsyncRead for Instrumented<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        let poll = Pin::new(&mut this.inner).poll_read(cx, buf);
        this.read += (buf.filled().len() - before) as u64;
        let ahead = this
            .read
            .saturating_sub(this.received.load(Ordering::SeqCst));
        this.ahead = this.ahead.max(ahead);
        poll
    }
}

fn connection() -> Connection {
    Connection::new(1, SocketAddr::from(([127, 0, 0, 1], 104)))
}

// Covers: REQ-SVC-0007
#[cfg_attr(
    miri,
    ignore = "Miri cannot run the blocking pool of tokio::fs, and 32 MiB is slow"
)]
#[tokio::test]
async fn a_large_file_is_streamed_never_held_whole() {
    const PIXELS: u64 = 32 * 1024 * 1024;
    const CAPACITY: usize = 64 * 1024;

    // A file of 32 MiB of Pixel Data, written a MiB at a time.
    let file = TempFile::new("large.dcm");
    {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&file.0).expect("created"));
        out.write_all(&part10(&[
            (tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE),
            (tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.540.1"),
        ]))
        .expect("written");
        let pixel_data = tags::PIXEL_DATA;
        let mut header = Vec::new();
        header.extend_from_slice(&pixel_data.group.to_le_bytes());
        header.extend_from_slice(&pixel_data.element.to_le_bytes());
        header.extend_from_slice(b"OB\0\0");
        header.extend_from_slice(&u32::try_from(PIXELS).expect("fits").to_le_bytes());
        out.write_all(&header).expect("written");
        let mebibyte = vec![0x5A; 1024 * 1024];
        for _ in 0..PIXELS / 1024 / 1024 {
            out.write_all(&mebibyte).expect("written");
        }
        out.flush().expect("flushed");
    }
    let instance = Instance::open(&file.0).await.expect("an instance");
    let data_len = instance.data_len().expect("known");
    assert!(data_len > PIXELS);

    // An SCP that counts what it receives, over a connection in memory that holds 64 KiB.
    let received = Arc::new(AtomicU64::new(0));
    let identity = Implementation::new("1.2.3", "ACME_1").expect("an identity");
    let scp = Arc::new(Scp::new(identity).with_service(Counting {
        received: Arc::clone(&received),
    }));
    let (client_end, server_end) = tokio::io::duplex(CAPACITY);
    let options = AssociationOptions::new();
    let accepting = {
        let scp = Arc::clone(&scp);
        async move {
            let incoming = Incoming::receive(server_end, &options)
                .await
                .expect("a request");
            let Answer::Accept(accept) = scp.answer(&connection(), incoming.request()).await else {
                panic!("rejected");
            };
            incoming.accept(accept).await.expect("accepted")
        }
    };
    let request = crate::net::negotiation::AssociationRequest::new(
        "STORE_SCP".parse().expect("a title"),
        "STORE_SCU".parse().expect("a title"),
        identity,
        propose([&instance]).remove(0),
    );
    let (requested, mut accepted) = tokio::join!(
        Association::request(client_end, request, &options),
        accepting
    );
    let mut association = requested.expect("an association");
    let (_trigger, shutdown) = Shutdown::channel();
    let serving = tokio::spawn(async move {
        scp.serve(&connection(), &mut accepted, &shutdown).await;
    });

    let context_id = context_for(&association, &instance).expect("accepted");
    let mut data = Instrumented {
        inner: instance.data().await.expect("opened"),
        read: 0,
        received: Arc::clone(&received),
        ahead: 0,
    };
    let request = instance.request(association.next_message_id(), Priority::Medium);
    let response = send(&mut association, context_id, request, &mut data, None)
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    assert_eq!(data.read, data_len);
    assert_eq!(received.load(Ordering::SeqCst), data_len);
    // Ahead of the peer by no more than what the connection holds, a PDU on each side, and the
    // chunk being read: far less than the data set.
    let bound = CAPACITY as u64 + 4 * u64::from(options.max_pdu_len) + 64 * 1024;
    assert!(
        data.ahead <= bound,
        "read {} bytes ahead of the peer, more than {bound}",
        data.ahead
    );
    assert!(data.ahead < data_len / 64);
    association.release().await.expect("released");
    serving.await.expect("no panic");
}
