# Networking: the storage workflow

This chapter is the map of the network part of the library for an application that does what
DCMTK's `storescp`, `storescu`, `findscu`, `movescu` and `getscu` do: receive instances and keep
them, send files, query a peer and retrieve from it. Each is a few calls of
`dcmkit::services`, on associations of `dcmkit::net`, and each has a chapter of its own that this
one links to rather than repeats. What is here is what ties them together: a Storage SCP with a
handler of the application's own, the Storage SCU that sends it files, a C-FIND and a C-GET that
bring instances back into a directory, the hooks that decide who may associate and in which
transfer syntax, and the identity the application announces in all of them.

| DCMTK | The library | The chapter | The `dcmkit` command |
|-------|-------------|-------------|----------------------|
| `echoscu`, the C-ECHO of `storescp` | `verification::echo`; `Scp`, which answers C-ECHO by default | [Writing an SCP](writing-an-scp.md) | [`echo`, `listen`](echo-listen-commands.md) |
| `storescp` | `Scp` with `storage::Storage`, whose handler is `Directory` or a `StoreHandler` of your own | [below](#a-storage-scp-with-a-handler-of-your-own) | [`listen --output-dir`](store-command.md#storage-in-dcmkit-listen) |
| `storescu` | `storage::StoreScu`; `storage::store` and `propose` on an association of your own | [below](#sending-files) | [`store`](store-command.md) |
| `findscu` | `query_retrieve::find` | [Query/Retrieve services](query-retrieve-services.md), [Querying](query.md) | [`find`](query-retrieve-commands.md) |
| `movescu` | `query_retrieve::move_to`, with a Storage SCP as the Move Destination | [Query/Retrieve services](query-retrieve-services.md#c-move-where-the-instances-go) | [`move`](query-retrieve-commands.md) |
| `getscu` | `query_retrieve::get`, with a `StoreHandler` | [below](#querying-and-retrieving), [Query/Retrieve services](query-retrieve-services.md#c-get-the-instances-on-the-same-association) | [`get`](query-retrieve-commands.md) |

All of it needs the feature `tokio` and a tokio runtime (see [Writing an
SCP](writing-an-scp.md) for the lines of `Cargo.toml`). Every example below runs the SCP and the
SCU in one process, over `127.0.0.1` on a port the operating system chooses, so that it can be
tried as it stands.

## The application's identity

Every association carries the Implementation Class UID and Implementation Version Name of each
side (PS3.7 Annex D.3.3.2), and every Part-10 file carries those of its writer in
(0002,0012) and (0002,0013) (PS3.10 §7.1). They name the implementation a peer looks up in a
conformance statement (PS3.2), so an application declares its own, an `Implementation`:
`Scp::new`, `StoreScu::new`, `AssociationRequest::new` and `GetContexts::request` each take one,
with no default. Declared as a constant, an invalid UID or version name
fails the build:

```rust
use dcmkit::parser::{Implementation, WriteOptions};

/// The application's identity, as its conformance statement gives it.
const ACME: Implementation = match Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1") {
    Ok(identity) => identity,
    Err(_) => panic!("not a valid implementation identity"),
};
/// How it writes files: with the same identity.
const WRITE: WriteOptions = WriteOptions::new().with_implementation(ACME);

assert_eq!(WRITE.implementation.version_name(), "ACME_2.1");
```

A Storage SCP writes the identity its association announced into the files it stores: the
`Directory` handler below does, and a handler of your own finds it in
`Received::own_implementation`, the peer's in `Received::peer_implementation` (untrusted, as
everything the peer sends).

## A Storage SCP with a handler of your own

The Storage SCP is the service `Storage` on the frame of [Writing an SCP](writing-an-scp.md).
What it does with each instance is its `StoreHandler`, whose `async fn store` is given the
request as `Received`, with the data set as it arrives (`Received::data`, read as a stream, never
decoded), and answers with a status of PS3.4 Table B.2-1. Success says the instance is stored
(PS3.4 §B.2.2). `Directory`, the library's own handler, writes each instance as a Part-10 file,
its data set byte for byte, under a name its `Naming` policy gives: what `dcmkit listen
--output-dir` and `storescp --output-directory` do.

The example is a `storescp` with two things of the application's own:

- a *rename policy*, `BySender`, that files each sender's instances in a directory of its own,
  `<calling AE title>/<SOP Instance UID>.dcm`. A `Naming` only computes a path, so `name` is an
  ordinary method, not an `async` one (ADR 0007); a closure of the same signature is one too.
  What names a file comes from the peer, and `SafePath` refuses what would leave the directory;
  both refusals convert into the response, so `?` answers with it: Invalid SOP Instance, 0117H,
  for a UID that cannot name a file, Processing failure, 0110H, for a path that is not safe.
  `NamingInput::sop_instance_text` is the UID as text, a malformed one too where it is still
  digits and periods, 64 at most, so the policy refuses no UID that the default one,
  `SopInstanceUid`, stores, and gives the file the same name: the UID's bytes, `.dcm` after them.
  `Stored::malformed_sop_instance` says why such a UID is malformed. A policy that is to refuse
  every malformed UID takes `NamingInput::sop_instance_uid` instead.
- a *handler*, `Archive`, that stores each instance with `Directory::write`, which writes the file
  as `Directory` does and says where, as `Stored`, and then hands the path of each new file to the
  rest of the application through a channel, as `storescp --exec-on-reception` hands it to a
  command. It is generic over the policy, so any `Naming` fits.

The `Directory` numbers a file whose name is taken, `Collision::Unique`, and `Stored::path` is the
numbered one. The other side is `StoreScu`, `storescu`, sending two files from disk, and the first
of them again: the next section is about it.

```rust
# // Covers: REQ-SVC-0006
use std::path::PathBuf;

use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::net::dimse::Status;
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
use dcmkit::parser::{Implementation, WriteOptions, read_file, write_file};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{
    Collision, Directory, Instance, Naming, NamingInput, Placement, Received, SafePath, Storage,
    StoreHandler, StoreResponse, StoreScu,
};
use tokio::sync::mpsc;

const ACME: Implementation = match Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1") {
    Ok(identity) => identity,
    Err(_) => panic!("not a valid implementation identity"),
};

/// The rename policy: `<calling AE title>/<SOP Instance UID>.dcm`.
struct BySender;

impl Naming for BySender {
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
        let file_name = format!("{}.dcm", input.sop_instance_text()?);
        Ok(SafePath::from_components([input.calling_ae_title.as_str(), &file_name])?)
    }
}

/// Writes each instance as a Part-10 file, and hands the path of each new file on.
struct Archive<N> {
    files: Directory<N>,
    stored: mpsc::UnboundedSender<PathBuf>,
}

impl<N: Naming> StoreHandler for Archive<N> {
    async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
        let stored = match self.files.write(received).await {
            Ok(stored) => stored,
            Err(response) => return response,
        };
        if stored.placement != Placement::Kept {
            let _ = self.stored.send(stored.path);
        }
        Status::SUCCESS.into()
    }
}
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

// Two files to send, written by another implementation, the modality's: this library's.
let sender = Implementation::LIBRARY;
let root = std::env::temp_dir().join(format!("dcmkit-book-{}-networking", std::process::id()));
# let _ = std::fs::remove_dir_all(&root);
std::fs::create_dir_all(root.join("outgoing"))?;
let mut paths = Vec::new();
for n in 1..=2 {
    let dataset = DatasetBuilder::new()
        .sop_class_uid(uids::CT_IMAGE_STORAGE)
        .sop_instance_uid(&format!("1.2.826.0.1.3680043.9.9999.7.{n}"))
        .patient_name("Doe^Jane")
        .build()?;
    let file = DicomFile::new(FileMeta::default(), dataset);
    let write = WriteOptions::new().with_implementation(sender);
    let path = root.join("outgoing").join(format!("{n}.dcm"));
    std::fs::write(&path, write_file(&file, TransferSyntax::ExplicitVrLittleEndian, write)?.bytes)?;
    paths.push(path);
}

// The Storage SCP: every Storage SOP Class of the registry, in every transfer syntax, and C-ECHO.
let (stored, mut stored_paths) = mpsc::unbounded_channel();
let files = Directory::new(root.join("incoming"))
    .with_naming(BySender)
    .with_collision(Collision::Unique);
let scp = Scp::new(ACME)
    .with_called_ae_titles(["ARCHIVE".parse()?])
    .with_service(Storage::new(Archive { files, stored }));
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let serving = tokio::spawn(server.serve(scp, async {
    let _ = stopped.await;
}));

// The Storage SCU sends the files as they are stored, the first one twice.
let mut instances = Vec::new();
for path in [&paths[0], &paths[1], &paths[0]] {
    instances.push(Instance::open(path).await?);
}
let scu = StoreScu::new(sender, "MODALITY".parse()?, "ARCHIVE".parse()?);
let mut run = scu.run(address, instances);
while let Some(outcome) = run.next().await {
    assert!(outcome.is_stored(), "{}: {:?}", outcome.instance.sop_instance(), outcome.result);
}

// What the handler handed on: files in the sender's directory, the first one sent again under
// a numbered name.
let incoming = root.join("incoming").join("MODALITY");
let first = stored_paths.recv().await.expect("a path");
assert_eq!(first, incoming.join("1.2.826.0.1.3680043.9.9999.7.1.dcm"));
let _second = stored_paths.recv().await.expect("a path");
let again = stored_paths.recv().await.expect("a path");
assert_eq!(again, incoming.join("1.2.826.0.1.3680043.9.9999.7.1-1.dcm"));
// The file, written by this application, not the sender's, for the peer that sent it.
let bytes = std::fs::read(&first)?;
let file = read_file(&bytes)?;
let meta = file.meta.elements();
let class = meta.get(tags::IMPLEMENTATION_CLASS_UID).expect("written");
assert_eq!(class.strings()?, [ACME.class_uid().as_str()]);
assert_ne!(class.strings()?, [sender.class_uid().as_str()]);
let version = meta.get(tags::IMPLEMENTATION_VERSION_NAME).expect("written");
assert_eq!(version.strings()?, [ACME.version_name()]);
let source = meta.get(tags::SOURCE_APPLICATION_ENTITY_TITLE).expect("written");
assert_eq!(source.strings()?, ["MODALITY"]);

let _ = stop.send(());
serving.await?;
# std::fs::remove_dir_all(&root)?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

`Directory` does the work a handler must not get wrong: it writes the data set as it arrives,
never holding it whole, into a temporary file that becomes the named file only once it is flushed
to disk, so that Success is never sent for an instance a crash could lose, and a transfer that
breaks off leaves no file that looks complete. A file that exists already is replaced by default;
`with_collision` keeps it or numbers the new one. `Stored::placement` says which: under
`Collision::Keep`, `Placement::Kept` says the instance received was dropped and `path` is the file
stored before it, which is why `Archive` hands on nothing then; under `Collision::Unique`,
`Placement::Numbered(n)` says the file took the name `name-n.dcm`. The API documentation of
`dcmkit::services::storage` has the File Meta Information it writes (`Received::file_header`,
which a handler that writes Part-10 files of its own starts each file with), and every status.

A policy names a file from the request and the association; storescp's layouts sorted by study
or by patient (`--sort-on-study-uid`, `--sort-on-patientname`) need attributes of the data set
too. `Directory::with_attributes` asks for them: the `Directory` then reads the start of each
data set, up to the first top-level element past the last tag asked for, at most 1 MiB of it by
default (`with_attribute_limit`), and the policy finds them in `NamingInput::attributes`; the
bytes read go to the file as they arrived. A value that is missing, malformed, or past the limit
is the policy's to handle, here with a folder of its own:

```rust
# // Covers: REQ-SVC-0006
use dcmkit::dictionary::tags;
use dcmkit::services::storage::{Directory, NamingInput, SafePath, StoreResponse};

// `<Study Instance UID>/<SOP Instance UID>.dcm`, as `storescp --sort-on-study-uid`.
let by_study = |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
    let file_name = format!("{}.dcm", input.sop_instance_text()?);
    let study = input.attributes.uid(tags::STUDY_INSTANCE_UID);
    let folder = study.as_ref().map_or("unsorted", |uid| uid.as_str());
    Ok(SafePath::from_components([folder, &file_name])?)
};
let files = Directory::new("incoming")
    .with_attributes([tags::STUDY_INSTANCE_UID])
    .with_naming(by_study);
# let _ = files;
```

A handler that keeps instances elsewhere, in a database or an object store, reads
`Received::data` itself, as the documentation of `StoreHandler` shows, and answers Refused: Out of
resources, A700H (`storage::OUT_OF_RESOURCES`), when it cannot keep one. The handler is shared by
every association the server serves at once, each in a task of its own, which is why it takes
`&self` and its future is `Send` (ADR 0007). `Storage::new` serves every Storage SOP Class of the
registry in every transfer syntax; `with_sop_classes`, `without_sop_class` and
`with_transfer_syntaxes` narrow that, as `storescp`'s options do.

## Sending files

`StoreScu` is `storescu`: `Instance::open` reads a file's File Meta Information, its Media Storage
SOP Class and Instance UIDs and its Transfer Syntax UID (PS3.10 §7.1), and leaves the data set on
disk; `run` proposes a presentation context for each SOP Class and transfer syntax among the
instances, over as many associations as that takes, at most 128 contexts each (PS3.8 §9.3.2.2),
and sends each data set as it is stored, byte for byte, converted only if you ask for it. `next`
gives the `Outcome` of each instance in turn: the response, whatever its status, or why there is
none, such as no context accepted for its SOP Class in its transfer syntax. A Media Storage SOP Instance
UID that is malformed (PS3.5 §9.1) but still digits and periods, 64 at most, is sent as it is
stored too: `Instance::sop_instance` is then a `Name::Invalid`, and the `Outcome`'s
`malformed_sop_instance` says why it is malformed. `Instance::from_file` and `from_encoded` take
such a UID as a `Name`, for an application that keeps them in a database. `with_priority`,
`with_stop_on_failure` and `with_association_options` (the timeouts) are the options `storescu`
has too. An application with an association of its own sends on it with `storage::store`, and
`storage::propose` gives the contexts to propose. [Storing from the command
line](store-command.md) is the same SCU on the command line, with every outcome it reports.

### Transcoding what the peer does not accept

With a `Transcoding`, the SCU sends an instance whose own transfer syntax the peer does not accept
as a copy in another one. It takes a `Transcoder` ([Compressing and
decompressing](writing.md#compressing-and-decompressing-the-images-of-a-file)) and the transfer
syntaxes to transcode into, the preferred one first. They are proposed for each SOP Class beside those
the instances are stored in, one presentation context for each; an instance whose own is accepted
still goes unchanged. The file is never changed:

```rust
use dcmkit::codecs::Transcoder;
use dcmkit::dictionary::uids;
use dcmkit::encoding::TransferSyntax;
use dcmkit::parser::Implementation;
use dcmkit::services::storage::{NotSent, Outcome, StoreScu, TranscodeRefusal, Transcoding};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let transcoding = Transcoding::new(
    Transcoder::default(),
    [
        TransferSyntax::Encapsulated { uid: uids::JPEG_LOSSLESS_SV1 },
        // Takes nearly everything, structured reports too.
        TransferSyntax::ExplicitVrLittleEndian,
    ],
)?;
# let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let scu = StoreScu::new(identity, "ACME".parse()?, "ARCHIVE".parse()?)
    .with_transcoding(transcoding);
# let _ = scu;

// What to make of each outcome of `scu.run(...)`.
fn report(outcome: &Outcome) {
    match (&outcome.result, &outcome.transcoded) {
        (Ok(_), Some(copy)) => println!("sent transcoded; new UID, if lossy: {:?}", copy.sop_instance),
        (Ok(_), None) => println!("sent as it is stored"),
        (Err(NotSent::Transcode(TranscodeRefusal::LossyNotAllowed { .. })), _) => {
            println!("the peer takes it with a loss only");
        }
        (Err(why), _) => println!("not sent: {why}"),
    }
}
# let _ = report;
# Ok(())
# }
```

- **Which one is taken.** The first the peer accepted for the SOP Class that can hold the image. JPEG
  Baseline cannot hold 16 bits, and no compressed one a structured report, so those give way to the
  next. A damaged image ends it at once, and so does one over the limit of the `Transcoder`.
- **Loss** is not allowed unless `Transcoding::with_lossy(true)` says so, whatever the `Transcoder`
  you give it allows. A lossy copy is another instance: it is
  sent with a new SOP Instance UID, which `TranscodedCopy::sop_instance` tells, and names the original
  as its source (PS3.3 §C.7.6.1.1.5). A structured report, a presentation state or a key object
  selection that refers to the original still names the original, which that peer then does not have.
- **What is not sent** has its reason in `NotSent::Transcode`: no transfer syntax accepted, only lossy
  ones, one the library does not decode, or a conversion that failed.
- **The peer waits** while an instance is transcoded, as what it accepts is known only once the
  association is open. `storescp` gives up after 60 seconds of silence by default (`-ts`). If the
  association has ended by the time the copy is ready, `StoreScu` opens it once more and sends the copy
  there, and what comes after it. It does so once for each transcoded instance that needs it, and never
  after it has begun to send the copy. For very large images, transcode the files beforehand.
- **Memory:** a copy is held whole until it is sent. `Transcoder::with_max_pixel_data_len` limits
  the Pixel Data that is decoded or encoded for it. Between two uncompressed transfer syntaxes nothing
  is, so that limit does not bound the copy: it takes as much as the Pixel Data of the file.

[`dcmkit store --transfer-syntaxes`](store-command.md#transcoding) is the same on the command line.

## Querying and retrieving

`query_retrieve::find`, `move_to` and `get` are `findscu`, `movescu` and `getscu`, for the Patient
Root and Study Root Information Models; [Query/Retrieve services](query-retrieve-services.md)
takes each in turn, as SCU and as SCP, with its statuses and how to cancel it, and
[Querying](query.md) the `Query` they send. The difference that matters for an application is
where the instances go:

- a C-MOVE has the SCP send them to a third application entity, the *Move Destination*, which it
  knows by AE title only. `movescu` receives them itself, with a Storage SCP built in; with the
  library, the destination is a server with `Storage`, as in the first example, that the SCP knows
  by that AE title and can reach.
- a C-GET brings them back on the association of the request (PS3.4 §C.4.3): `get` takes a
  `StoreHandler`, the same trait as the Storage SCP's, and gives it each instance that comes.
  `Directory`, or the `Archive` handler above, is `getscu --output-directory`.

The example finds the studies of a patient and retrieves each into a directory. The SCP serves
records held in memory, `Records`, for C-FIND and C-GET:

```rust
# // Covers: REQ-SVC-0006
use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::dimse::Status;
use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::{Dataset, SetError};
use dcmkit::parser::Implementation;
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{self, Find, Get, GetContexts, Records};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::Directory;

const ACME: Implementation = match Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1") {
    Ok(identity) => identity,
    Err(_) => panic!("not a valid implementation identity"),
};

/// An instance of a patient's study, as the archive's records hold it.
fn instance(patient: &str, study: &str, sop_instance: &str) -> Result<Dataset<'static>, SetError> {
    let mut instance = Dataset::new();
    instance.set_str(tags::PATIENT_ID, patient)?;
    instance.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
    instance.set_uid(tags::SOP_INSTANCE_UID, sop_instance)?;
    instance.set_uid(tags::STUDY_INSTANCE_UID, study)?;
    Ok(instance)
}
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

let records = Records::new([
    instance("12345", "1.2.826.0.1.3680043.9.9999.8", "1.2.826.0.1.3680043.9.9999.8.1")?,
    instance("12345", "1.2.826.0.1.3680043.9.9999.8", "1.2.826.0.1.3680043.9.9999.8.2")?,
    instance("67890", "1.2.826.0.1.3680043.9.9999.9", "1.2.826.0.1.3680043.9.9999.9.1")?,
]);
let scp = Scp::new(ACME)
    .with_service(Find::new(records.clone()))
    .with_service(Get::new(records));
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let serving = tokio::spawn(server.serve(scp, async {
    let _ = stopped.await;
}));

// findscu: the studies of patient 12345.
let find_class = query_retrieve::find_sop_class(Model::StudyRoot).expect("served");
let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
let contexts = ProposedContext::numbered([(find_class, [explicit])])?;
let request = AssociationRequest::new("ARCHIVE".parse()?, "VIEWER".parse()?, ACME, contexts);
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;
let studies = Query::new(Model::StudyRoot, Level::Study)
    .with_key(Key::new(tags::PATIENT_ID, Vr::Lo, Matching::Single(KeyValue::Text("12345".into())))?)
    .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui)?);
let mut run = query_retrieve::find(&mut association, &studies).await?;
let mut found = Vec::new();
while let Some(study) = run.next().await? {
    let uid = study.identifier.get(tags::STUDY_INSTANCE_UID).expect("asked for");
    found.push(uid.strings()?[0].to_string());
}
association.release().await?;
assert_eq!(found, ["1.2.826.0.1.3680043.9.9999.8"]);

// getscu: each study into a directory, on an association that proposes the GET SOP Classes and,
// in the SCP role, common Storage SOP Classes.
let into = std::env::temp_dir().join(format!("dcmkit-book-{}-retrieved", std::process::id()));
# let _ = std::fs::remove_dir_all(&into);
let files = Directory::new(&into);
let request = GetContexts::new().request("ARCHIVE".parse()?, "VIEWER".parse()?, ACME)?;
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;
for study in found {
    let wanted = Query::new(Model::StudyRoot, Level::Study).with_key(Key::new(
        tags::STUDY_INSTANCE_UID,
        Vr::Ui,
        Matching::Single(KeyValue::Text(study)),
    )?);
    let mut run = query_retrieve::get(&mut association, &wanted, &files).await?;
    while run.next().await?.is_some() {}
    assert_eq!(run.response().map(|response| response.status), Some(Status::SUCCESS));
}
association.release().await?;
// The found study's two instances, and nothing of the other patient's.
assert!(into.join("1.2.826.0.1.3680043.9.9999.8.1.dcm").is_file());
assert!(into.join("1.2.826.0.1.3680043.9.9999.8.2.dcm").is_file());
assert!(!into.join("1.2.826.0.1.3680043.9.9999.9.1.dcm").exists());

let _ = stop.send(());
serving.await?;
# std::fs::remove_dir_all(&into)?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

The SCP's side of each, `Find`, `Move` and `Get`, takes a handler of the application's own in
place of `Records`, for its own database: `FindHandler` and `RetrieveHandler`, and `Destinations`
for where a C-MOVE may send; [Query/Retrieve services](query-retrieve-services.md) shows them.

## Who may associate, and in which transfer syntax

An `Scp` has two hooks besides its services, each with a default, that [Writing an
SCP](writing-an-scp.md) shows with examples:

- `AcceptancePolicy` decides whether an association is accepted, from the calling AE title, the
  peer's address and the user identity it offers, and returns the A-ASSOCIATE-RJ to send
  otherwise ([Who may associate](writing-an-scp.md#who-may-associate-the-acceptance-policy)). Its
  `decide` is an `async fn`, as it may wait for a directory or a credential store. `AcceptAll` is
  the default; `Scp::with_called_ae_titles` checks the called AE title without one.
- `ContextSelector` answers each proposed presentation context with one of its transfer syntaxes,
  or a reason to accept none ([Choosing the presentation
  contexts](writing-an-scp.md#choosing-the-presentation-contexts)). It only computes, so `select`
  is an ordinary method. `OursFirst`, the default, takes the first transfer syntax of the
  service's own list that the requestor proposed: for `Storage`, Explicit VR Little Endian, then
  Implicit VR Little Endian, then the others.

What waits is asynchronous, the handlers and the acceptance policy; what only computes, the
context selector and a `Naming` policy, is not (ADR 0007). A Storage SCP that has to keep
instances in the transfer syntax they were created in, a compressed one say, needs no selector of
its own: the data set is never converted, and `Storage::with_transfer_syntaxes` lists the
transfer syntaxes it serves in place of the registry's, that one first.
