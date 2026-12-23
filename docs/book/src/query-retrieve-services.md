# Query/Retrieve services

The Query/Retrieve Service Class (PS3.4 Annex C) asks a peer, the SCP, for what it holds:
C-FIND for the entities that match a query, patients, studies, series or images; C-MOVE and
C-GET for the instances that a query selects. `dcmkit::services::query_retrieve` has the three,
for the Patient Root and Study Root Information Models (PS3.4 §C.6.1, §C.6.2), each as SCU, which
sends the request on an association and reads its responses, and as SCP, a
[`Service`](writing-an-scp.md#a-service-of-your-own) of the frame that [Writing an
SCP](writing-an-scp.md) describes:

| Operation | SCU | SCP | The application's part of the SCP |
|-----------|-----|-----|-----------------------------------|
| C-FIND | `find`, `FindRun` | `Find` | `FindHandler`; the library's own is `Records` |
| C-MOVE | `move_to`, `MoveRun` | `Move` | `RetrieveHandler` (the library's own is `Records`) and `Destinations` (the library's own is `AeRegistry`) |
| C-GET | `get`, `GetRun` | `Get` | `RetrieveHandler` |

The queries are those of [Querying](query.md): a `Query` is written into the Identifier of the
request, and an SCP reads it back from there, so that neither side handles an Identifier by hand.
Only the baseline behavior is implemented (PS3.4 §C.4.1.2.1): the extended behaviors, relational
queries among them, are neither negotiated nor performed. The services need the feature
`tokio` and a tokio runtime, as the rest of the network does (see [Writing an
SCP](writing-an-scp.md)); every example below runs a server and a client in one process, over
`127.0.0.1` on a port the operating system chooses, so that it can be tried as it stands.

## C-FIND: asking a peer

`find` sends a query on an association and gives a `FindRun`, whose `next` receives the responses
one at a time: the match of each Pending response, its Identifier decoded, until the final
response, after which `next` gives `None` and `response` has that response. The association is
the application's own (see [Writing an SCP](writing-an-scp.md) for the two ends of one): it has to
have accepted a presentation context for the FIND SOP Class of the query's model, and `find_sop_class`
names it. The request goes on the first accepted one whose transfer syntax the library encodes,
and the Identifier is encoded in that.

The peer below is an SCP of this library, which serves a few instance records held in memory;
the next section is about it. The SCU asks for the studies of the patients whose name starts
with `DOE`, asking for the name and the Study Instance UID of each:

```rust
use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::dimse::Status;
use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::{Dataset, SetError};
use dcmkit::parser::Implementation;
use dcmkit::query::{Key, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{self, Find, FindError, Records};
use dcmkit::services::scp::Scp;

/// The data set of an instance: the attributes of its patient, its study, and itself.
fn instance(name: &str, study: &str, sop_instance: &str) -> Result<Dataset<'static>, SetError> {
    let mut instance = Dataset::new();
    instance.set_str(tags::PATIENT_NAME, name)?;
    instance.set_uid(tags::STUDY_INSTANCE_UID, study)?;
    instance.set_uid(tags::SOP_INSTANCE_UID, sop_instance)?;
    Ok(instance)
}
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let records = Records::new([
    instance("DOE^JANE", "1.2.826.0.1.3680043.9.9999.1", "1.2.826.0.1.3680043.9.9999.1.1")?,
    instance("DOE^JANE", "1.2.826.0.1.3680043.9.9999.1", "1.2.826.0.1.3680043.9.9999.1.2")?,
    instance("ROE^RICHARD", "1.2.826.0.1.3680043.9.9999.2", "1.2.826.0.1.3680043.9.9999.2.1")?,
]);
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let scp = Scp::new(identity).with_service(Find::new(records));
let serving = tokio::spawn(server.serve(scp, async {
    let _ = stopped.await;
}));

// The SCU proposes the Study Root FIND SOP Class, and connects.
let study_root = query_retrieve::find_sop_class(Model::StudyRoot).expect("served");
let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
let contexts = ProposedContext::numbered([(study_root, [explicit])])?;
let request = AssociationRequest::new("FIND_SCP".parse()?, "ACME".parse()?, identity, contexts);
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;

let query = Query::new(Model::StudyRoot, Level::Study)
    .with_key(Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::WildCard("DOE^*".into()))?)
    .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui)?);
let mut run = query_retrieve::find(&mut association, &query).await?;
let mut studies = Vec::new();
while let Some(found) = run.next().await? {
    assert!(found.optional_keys_supported(), "FF00H: Pending, not FF01H");
    let uid = found.identifier.get(tags::STUDY_INSTANCE_UID).expect("asked for");
    studies.push(uid.strings()?[0].to_string());
}
// Two instances of one study are one study.
assert_eq!(studies, ["1.2.826.0.1.3680043.9.9999.1"]);
assert_eq!(run.response().map(|response| response.status), Some(Status::SUCCESS));

// A query of a model the association has no context for is refused before anything is sent,
// and the association goes on.
let patients = Query::new(Model::PatientRoot, Level::Patient)
    .with_key(Key::universal(tags::PATIENT_ID, Vr::Lo)?);
let refused = query_retrieve::find(&mut association, &patients).await;
assert!(matches!(refused, Err(FindError::NotAccepted { .. })));
association.release().await?;

let _ = stop.send(());
serving.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

The final response says how the operation ended (PS3.4 Table C.4-1): Success if the SCP has sent a
response for each match, Cancel if it was stopped, or a Failure, whose `detail` may explain it
with an Error Comment. A match with the status FF01H, not FF00H, is one the SCP could not match
the Optional Keys of: `Match::optional_keys_supported` tells, and the SCU filters such matches
itself (PS3.4 §C.4.1.2.1). `next` errors, with a `FindError`, where a message is not the next
response of the run, a match's Identifier cannot be had, or the association is over; the first
two leave the run going. `find_with` takes `FindOptions`: the Priority of the request, and the
most bytes a match's Identifier may have, 1 MiB by default (`DEFAULT_MAX_IDENTIFIER_LEN`), since
the peer decides how long it is. `find` has no timer of its own: it waits as long as the
association's idle timeout allows, which must exceed the longest time the SCP takes to find the
next match.

A `FindRun` borrows the association until it is dropped. One dropped before the final response
leaves the responses still to come on the association, where the next operation finds them
(tracked in [#713](https://github.com/RobertHabrich/dcmkit/issues/713)): stop a run early with
`cancel`, as the second example of the next section does, and read on to its end.

## C-FIND: serving records

`Find` is the service of an `Scp` that answers the C-FINDs of both models. It reads the
Identifier as a `Query` and gives it to a `FindHandler`; an Identifier that is no query, or that
cannot be read, is answered with a Failure and an Error Comment, and the association goes on.

| The Identifier | The final response |
|----------------|--------------------|
| cannot be decoded, or is longer than `with_max_identifier_len` allows | Failed: Unable to process, C000H |
| is no query of the model: a key above the query level (see [#670](https://github.com/RobertHabrich/dcmkit/issues/670)), a missing Unique Key | Error: Data Set does not match SOP Class, A900H, with the Offending Element where there is one |
| is a query | a Pending response for each match the handler sends; then Success, the handler's `FindFailure`, or Cancel |

The statuses are those of PS3.4 Table C.4-1. `Records`, the default handler, matches data sets held in memory.
Each record is a data set with the attributes of an entity and of the levels above it, an
instance's data set with those of its patient, study and series: `Query::matches` decides, and
`Query::response` makes the match (see [Querying](query.md)). The records that share the Unique
Keys of the query's level and of the levels above are one entity, answered once, which is why the
studies of the example above are one for two instances. `Records` is for applications whose data
sets fit in memory, and for tests; one over the files of a Storage SCP is tracked in
[#714](https://github.com/RobertHabrich/dcmkit/issues/714).

An application with a database of its own implements `FindHandler`, an `async fn find` that sends
each match through `Matches` as it finds it, and returns `Ok(())` once it has sent them all, or a
`FindFailure` with a status of PS3.4 Table C.4-1. `Matches::send` returns when the response is
out, so that a peer that reads slowly holds the handler back, and no more than one match waits in
memory. The handler may translate the query to its database, or match records itself, as below,
where the studies are the application's. It serves queries at the STUDY level only:

```rust
use std::time::Duration;

use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::dimse::{ErrorComment, Status, StatusClass};
use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::Dataset;
use dcmkit::parser::Implementation;
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{
    self, Find, FindFailure, FindHandler, FindRequest, Matches,
};
use dcmkit::services::scp::Scp;

/// An archive of studies that finds them slowly, and answers queries of the STUDY level only.
struct Archive {
    studies: Vec<Dataset<'static>>,
}

impl FindHandler for Archive {
    async fn find(
        &self,
        request: &FindRequest,
        matches: &mut Matches<'_>,
    ) -> Result<(), FindFailure> {
        let query = request.query();
        if query.level() != Level::Study {
            // Failed: Unable to process takes a code of the application's own, C000H to CFFFH.
            let failure = FindFailure::unable_to_process(0xC123).expect("a code of Cxxx");
            return Err(match ErrorComment::new("only studies are indexed") {
                Ok(comment) => failure.with_error_comment(comment),
                Err(_) => failure,
            });
        }
        for study in self.studies.iter().filter(|study| query.matches(study)) {
            if matches.send(&query.response(study)).await.is_err() {
                return Ok(()); // the association has ended: what is returned is not sent
            }
            // The database is slow. A C-CANCEL from the SCU, or the server's shutdown, drops
            // the handler's future here, and the final response is Cancel.
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
        Ok(())
    }
}
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let mut studies = Vec::new();
for n in 1..=3 {
    let mut study = Dataset::new();
    study.set_uid(tags::STUDY_INSTANCE_UID, &format!("1.2.826.0.1.3680043.9.9999.{n}"))?;
    studies.push(study);
}
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let scp = Scp::new(identity).with_service(Find::new(Archive { studies }));
let serving = tokio::spawn(server.serve(scp, async {
    let _ = stopped.await;
}));

let study_root = query_retrieve::find_sop_class(Model::StudyRoot).expect("served");
let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
let contexts = ProposedContext::numbered([(study_root, [explicit])])?;
let request = AssociationRequest::new("ARCHIVE".parse()?, "ACME".parse()?, identity, contexts);
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;

// The SCU takes the first match, and cancels: a C-CANCEL-FIND names the request's Message ID
// (PS3.4 §C.4.1.2.1, PS3.7 §9.3.2.3). The matches the SCP sent before it took the C-CANCEL still
// come; then the final response, Cancel, FE00H (PS3.7 §C.3.1).
let studies = Query::new(Model::StudyRoot, Level::Study)
    .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui)?);
let mut run = query_retrieve::find(&mut association, &studies).await?;
let first = run.next().await?.expect("a match");
assert_eq!(first.response.status, query_retrieve::PENDING);
run.cancel().await?;
while run.next().await?.is_some() {}
assert_eq!(run.response().map(|response| response.status), Some(Status::CANCEL));

// A query of the SERIES level is the handler's failure, with its comment.
let series = Query::new(Model::StudyRoot, Level::Series)
    .with_key(Key::new(
        tags::STUDY_INSTANCE_UID,
        Vr::Ui,
        Matching::Single(KeyValue::Text("1.2.826.0.1.3680043.9.9999.1".into())),
    )?)
    .with_key(Key::universal(tags::SERIES_INSTANCE_UID, Vr::Ui)?);
let mut run = query_retrieve::find(&mut association, &series).await?;
assert!(run.next().await?.is_none(), "no match");
let response = run.response().expect("the final response");
assert_eq!(response.status.code(), 0xC123);
assert_eq!(response.status.class(), StatusClass::Failure);
let comment = response.detail.error_comment.as_ref().and_then(|comment| comment.valid());
assert_eq!(comment.map(ErrorComment::as_str), Some("only studies are indexed"));
association.release().await?;

let _ = stop.send(());
serving.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

The `Archive` handler does nothing for the cancel: the frame drops its future wherever it waits,
and sends Cancel. A handler that keeps something open across an `.await` closes it on drop. The
shutdown of the server stops the handler in the same way. A service of your own, with no handler
above it, hears of a C-CANCEL through `Operation::cancelled` instead: see [Writing an
SCP](writing-an-scp.md#honoring-c-cancel).

## C-MOVE: where the instances go

A C-MOVE asks the SCP to send the instances the query selects to a third party, the *Move
Destination*, which the request names by AE title only (PS3.4 §C.4.2.1.3): a Storage SCP, the
SCU's own or another. The SCP sends them there by C-STORE sub-operations, as the SCU of the
Storage Service Class, over associations of its own, and reports its progress to the SCU on the
association of the C-MOVE. Which instances is for the SCP to decide from the Unique Keys of the
Identifier (PS3.4 §C.4.2.2.1, §C.4.2.3.1): a single value for each level above the query level, and
one value, or a list of UIDs, for the query's level. `Move` ignores any other key, of any level,
and refuses with A900H a Unique Key of the query's level that asks for another matching. Its
`RetrieveHandler` names the instances; `Records` does it for records held in memory, as the
instances of the records that match, by their SOP Class UID and SOP Instance UID, encoded in
Explicit VR Little Endian, and skips a record that is no instance.

The Move Destination is resolved by `Destinations`, whose `resolve` is given the AE title and the
request, and gives a `Destination`: the address of the Storage SCP, `host:port`, and the AE title
to call it by. The standard does not say how an SCP finds a destination from its AE title, so
neither does the library: `AeRegistry`, the default, is a fixed map of the AE titles the SCP
was told, `with(ae_title, address)`, or `with_destination` for a destination called by another
AE title. An AE title that is not in it is unknown, and an SCP should not send instances where it
was not told it may: the request is refused with Refused: Move Destination unknown, A801H
(PS3.4 Table C.4-2), with an Error Comment, before the handler runs. An application that finds
its destinations in a directory, or only lets some callers send to some destinations, implements
`Destinations`, which is an `async fn` as well.

What the destination needs is a Storage SCP, one of this library's (see [Storing from the
command line](store-command.md) for `dcmkit listen`) or any other, that:

- is reachable at the address the destination has;
- accepts an association from the SCP, which calls with the Called AE Title the destination
  names, and its own Called AE Title, the one the C-MOVE's SCU called, as the Calling AE Title;
- accepts a presentation context for the SOP Class of each instance, in exactly the transfer
  syntax the instance is stored in: instances are sent as stored, never converted. An instance
  for which none is accepted is a failed sub-operation, and so is one the destination does not
  store.

The C-STORE requests carry the Move Originator Application Entity Title, the C-MOVE's Calling AE
Title, and the Move Originator Message ID, the C-MOVE's Message ID (PS3.7 §9.3.1.1), so that the
destination can tell who asked.

The `Move` below is registered on the same `Scp` as `Find`, which shares the records (a `Records`
clone is cheap): an SCU that finds a study and moves it. The archive knows one destination,
`WORKSTATION`, a Storage SCP that counts what it receives. The SCU asks for the study first to
another destination, which it is refused, and then to the workstation:

```rust
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::dimse::Status;
use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::{Dataset, SetError};
use dcmkit::parser::Implementation;
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{
    self, AeRegistry, Find, MOVE_DESTINATION_UNKNOWN, Move, Records,
};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{Received, Storage, StoreHandler, StoreResponse};

/// Counts the instances it receives, and keeps none.
struct Count(Arc<AtomicUsize>);

impl StoreHandler for Count {
    async fn store(&self, _: &mut Received<'_>) -> StoreResponse {
        self.0.fetch_add(1, Ordering::SeqCst);
        Status::SUCCESS.into()
    }
}

/// An instance: its SOP Class and SOP Instance, and the study it is of.
fn instance(study: &str, sop_instance: &str) -> Result<Dataset<'static>, SetError> {
    let mut instance = Dataset::new();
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

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let (stop, stopped) = tokio::sync::watch::channel(false);
let until_stopped = move || {
    let mut stopped = stopped.clone();
    async move {
        let _ = stopped.wait_for(|stop| *stop).await;
    }
};

// The workstation, a Storage SCP.
let received = Arc::new(AtomicUsize::new(0));
let workstation = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let workstation_address = workstation.local_addr()?;
let storage = Scp::new(identity).with_service(Storage::new(Count(Arc::clone(&received))));
let storing = tokio::spawn(workstation.serve(storage, until_stopped()));

// The archive finds and moves the same records, and knows the workstation by its AE title.
let study = "1.2.826.0.1.3680043.9.9999.1";
let records = Records::new([
    instance(study, "1.2.826.0.1.3680043.9.9999.1.1")?,
    instance(study, "1.2.826.0.1.3680043.9.9999.1.2")?,
    instance("1.2.826.0.1.3680043.9.9999.2", "1.2.826.0.1.3680043.9.9999.2.1")?,
]);
let registry = AeRegistry::new().with("WORKSTATION".parse()?, workstation_address.to_string());
let archive = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let archive_address = archive.local_addr()?;
let scp = Scp::new(identity)
    .with_service(Find::new(records.clone()))
    .with_service(Move::new(records, registry));
let moving = tokio::spawn(archive.serve(scp, until_stopped()));

// The SCU proposes both SOP Classes of the Study Root model.
let find_class = query_retrieve::find_sop_class(Model::StudyRoot).expect("served");
let move_class = query_retrieve::move_sop_class(Model::StudyRoot).expect("served");
let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
let contexts = ProposedContext::numbered([(find_class, [explicit]), (move_class, [explicit])])?;
let request = AssociationRequest::new("ARCHIVE".parse()?, "VIEWER".parse()?, identity, contexts);
let mut association =
    Association::connect(archive_address, request, &AssociationOptions::new()).await?;

// Finds the studies, and moves the first. The Unique Key of the query's level of a C-MOVE has
// one value (or a list of UIDs): here the Study Instance UID of the match.
let studies = Query::new(Model::StudyRoot, Level::Study)
    .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui)?);
let mut run = query_retrieve::find(&mut association, &studies).await?;
let mut found = Vec::new();
while let Some(found_match) = run.next().await? {
    let uid = found_match.identifier.get(tags::STUDY_INSTANCE_UID).expect("asked for");
    found.push(uid.strings()?[0].to_string());
}
assert_eq!(found, [study, "1.2.826.0.1.3680043.9.9999.2"]);
let wanted = Query::new(Model::StudyRoot, Level::Study).with_key(Key::new(
    tags::STUDY_INSTANCE_UID,
    Vr::Ui,
    Matching::Single(KeyValue::Text(found[0].clone())),
)?);

// An AE title the archive was not told is refused, and nothing is sent.
let mut run = query_retrieve::move_to(&mut association, &wanted, "ELSEWHERE".parse()?).await?;
assert!(run.next().await?.is_none());
let response = run.response().expect("the final response");
assert_eq!(response.status, MOVE_DESTINATION_UNKNOWN);
assert_eq!(received.load(Ordering::SeqCst), 0);

// The workstation is known: a Pending response follows each C-STORE, with the numbers of the
// sub-operations that remain, and have completed, failed, or ended with a warning.
let mut run = query_retrieve::move_to(&mut association, &wanted, "WORKSTATION".parse()?).await?;
let mut remaining = Vec::new();
while let Some(progress) = run.next().await? {
    remaining.push(progress.remaining);
}
assert_eq!(remaining, [Some(1), Some(0)]);
let response = run.response().expect("the final response");
assert_eq!(response.status, Status::SUCCESS);
assert_eq!(response.sub_operations.completed, Some(2));
assert_eq!(response.sub_operations.failed, Some(0));
assert!(run.failed_instances().is_empty());
association.release().await?;
assert_eq!(received.load(Ordering::SeqCst), 2);

let _ = stop.send(true);
moving.await?;
storing.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

The final status follows from the counts (PS3.4 Table C.4-2): Success if every sub-operation
succeeded, or none was needed; Warning, B000H, if some did not but not all failed; and if all
failed, Failed, C000H, or Refused: Out of resources - Unable to perform sub-operations, A702H,
where no association with the destination could be established at all. Where a sub-operation
failed, the final response carries the Failed SOP Instance UID List (0008,0058) (PS3.4
§C.4.2.1.4.2), which `MoveRun::failed_instances` gives. `move_to_with` takes `MoveOptions`, the
Priority of the request, which the C-STORE sub-operations have too, and the most bytes of the
final response's Identifier.

### Who may move where

`Destinations` is where an application decides, as `AcceptancePolicy` decides who associates. It
is given the AE title of the Move Destination and the request, with its calling AE title, the
peer's address (`connection()`), and the query. The policy below lets the viewer move to the
workstation, from the machine it is on, and refuses every other combination; a policy that looks
destinations up in a directory instead of holding them is written the same way.

A calling AE title is only what the peer claims: it is not authenticated. A policy that must keep
a destination closed checks more than the title: the peer's address, as the example does, or a
user identity that an `AcceptancePolicy` has verified when the association was accepted (see [Who
may associate](writing-an-scp.md#who-may-associate-the-acceptance-policy)):

```rust
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::dimse::Status;
use dcmkit::net::negotiation::{AeTitle, AssociationRequest, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::Dataset;
use dcmkit::parser::Implementation;
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{
    self, Destination, Destinations, MOVE_DESTINATION_UNKNOWN, Move, Records, RetrieveRequest,
};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{Received, Storage, StoreHandler, StoreResponse};

/// Lets the viewer move to the workstation, which is at `workstation`, and nothing else.
struct Sites {
    workstation: SocketAddr,
}

impl Destinations for Sites {
    async fn resolve(&self, destination: AeTitle, request: &RetrieveRequest) -> Option<Destination> {
        // The title is a claim: the address is what the connection proves.
        let allowed = request.calling_ae_title().as_str() == "VIEWER"
            && request.connection().peer.ip().is_loopback()
            && destination.as_str() == "WORKSTATION";
        if !allowed {
            return None;
        }
        // The workstation is called by an AE title of its own.
        let called = "STORE_SCP".parse().ok()?;
        Some(Destination::new(self.workstation.to_string(), called))
    }
}

/// Counts the instances it receives, and keeps none.
struct Count(Arc<AtomicUsize>);

impl StoreHandler for Count {
    async fn store(&self, _: &mut Received<'_>) -> StoreResponse {
        self.0.fetch_add(1, Ordering::SeqCst);
        Status::SUCCESS.into()
    }
}
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let (stop, stopped) = tokio::sync::watch::channel(false);
let until_stopped = move || {
    let mut stopped = stopped.clone();
    async move {
        let _ = stopped.wait_for(|stop| *stop).await;
    }
};

let received = Arc::new(AtomicUsize::new(0));
let workstation = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let workstation_address = workstation.local_addr()?;
let storage = Scp::new(identity).with_service(Storage::new(Count(Arc::clone(&received))));
let storing = tokio::spawn(workstation.serve(storage, until_stopped()));

let study = "1.2.826.0.1.3680043.9.9999.1";
let mut instance = Dataset::new();
instance.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
instance.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1.1")?;
instance.set_uid(tags::STUDY_INSTANCE_UID, study)?;
let sites = Sites { workstation: workstation_address };
let archive = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let archive_address = archive.local_addr()?;
let scp = Scp::new(identity).with_service(Move::new(Records::new([instance]), sites));
let moving = tokio::spawn(archive.serve(scp, until_stopped()));

let move_class = query_retrieve::move_sop_class(Model::StudyRoot).expect("served");
let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
let wanted = Query::new(Model::StudyRoot, Level::Study).with_key(Key::new(
    tags::STUDY_INSTANCE_UID,
    Vr::Ui,
    Matching::Single(KeyValue::Text(study.into())),
)?);

// The same C-MOVE from two callers: the status of the final response says what became of it.
for (caller, expected) in [("VIEWER", Status::SUCCESS), ("STRANGER", MOVE_DESTINATION_UNKNOWN)] {
    let contexts = ProposedContext::numbered([(move_class, [explicit])])?;
    let request = AssociationRequest::new("ARCHIVE".parse()?, caller.parse()?, identity, contexts);
    let mut association =
        Association::connect(archive_address, request, &AssociationOptions::new()).await?;
    let mut run = query_retrieve::move_to(&mut association, &wanted, "WORKSTATION".parse()?).await?;
    while run.next().await?.is_some() {}
    assert_eq!(run.response().map(|response| response.status), Some(expected));
    association.release().await?;
}
assert_eq!(received.load(Ordering::SeqCst), 1, "only the viewer's instance was sent");

let _ = stop.send(true);
moving.await?;
storing.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

### Cancel and time

`MoveRun::cancel` sends a C-CANCEL-MOVE request (PS3.4 §C.4.2.2.1, PS3.7 §9.3.4.3). The SCP lets
the C-STORE in flight end, starts no more, releases its association to the destination, and
answers Cancel, FE00H, with the numbers of the sub-operations performed and, as remaining, those
it did not start. The responses sent before it took the C-CANCEL still come, as for a C-FIND. A
cancel while the destination is resolved, or the handler's `instances` runs, drops that future,
and answers Cancel with no sub-operations; the same goes for the server's shutdown.

While the sub-operations run, the SCU sends nothing, and the SCP only listens for a C-CANCEL. That
wait does not count as idle (`Operation::cancelled`, on `Association::receive_while_busy`): a
single sub-operation, a C-STORE of the largest instance to the slowest destination, or the handler,
may take longer than the idle timeout of the C-MOVE's association. The idle timeouts of the Storage
associations, from `Move::with_association_options`, bound the wait for each C-STORE response.

The SCU waits for an answer: `MoveRun::next` and `GetRun::next` wait between responses under the
idle timeout of the SCU's association, 60 seconds by default. Pending responses are optional (PS3.7
§9.1.4.2 for C-MOVE, §9.1.3.2 for C-GET), so that timeout must exceed the longest time the SCP may
take between two of them: a single sub-operation, or the run of the handler. The SCU sets it in the
`AssociationOptions` it passes to `Association::connect`.

## C-GET: the instances on the same association

A C-GET asks for the same instances, and gets them back on the association of the request, with no
third party: the SCP invokes the C-STORE sub-operations on it, on presentation contexts of the
Storage SOP Classes in which the SCU, the requestor, has taken the SCP role by SCP/SCU Role
Selection (PS3.4 §C.4.3, §C.5.3, PS3.7 Annex D.3.3.4). That is what the SCU's side differs in:

- `GetContexts` makes the association request: the GET SOP Classes, and by default 63 common
  Storage SOP Classes, each in a context with Explicit and Implicit VR Little Endian: 65 of the
  128 contexts of an association. The SCP accepts one of the two transfer syntaxes for each; an
  instance stored in the other goes only from an SCP that converts it, as `Get` does by default.
  `with_storage_sop_classes` and `with_storage_context` replace the list, or add a context, one
  in Implicit VR Little Endian alone for an SCP that sends instances only as stored, or one for a
  compressed transfer syntax, for example.
- `get` takes a `StoreHandler`, the trait of the Storage SCP (see [Storing from the command
  line](store-command.md)), `Directory` among them, which each instance that comes is given to.
  `GetRun::next` answers the C-STORE and yields the numbers of sub-operations of each Pending
  response; `response` and `failed_instances` are as for a C-MOVE, and so is `cancel`, with the
  difference that the run answers the C-STOREs in flight until the final response.

The SCP, `Get`, takes a `RetrieveHandler` as `Move` does, `Records` for one of the library's own, and
no `Destinations`. It sends each instance as stored, on the first context for its SOP Class in exactly
its transfer syntax in which the peer is the SCP. Where there is none, an instance stored in Explicit
or Implicit VR Little Endian is converted into the other and sent on a context accepted in that one,
which `Conversion::UncompressedLittleEndian`, the default, allows; compressed instances are never
converted. An instance with no context it can go on, or whose data set cannot be converted, fails,
and no C-STORE is attempted for it (PS3.4 §C.4.3.3.1). `Records` stores each in Explicit VR Little
Endian, so an SCU that proposes only a context for the Implicit one gets them converted;
`Get::with_conversion(Conversion::AsStored)` keeps the strict behavior, which fails them. The
`Outcome` given to the handler's `sub_operation` says in which transfer syntax each was sent
(`Outcome::transfer_syntax`).

```rust
use std::sync::atomic::{AtomicUsize, Ordering};

use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::dimse::Status;
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::{Dataset, SetError};
use dcmkit::parser::Implementation;
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{self, Get, GetContexts, Records};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{Received, StoreHandler, StoreResponse};

/// Counts the instances it receives, and keeps none.
struct Count(AtomicUsize);

impl StoreHandler for Count {
    async fn store(&self, _: &mut Received<'_>) -> StoreResponse {
        self.0.fetch_add(1, Ordering::SeqCst);
        Status::SUCCESS.into()
    }
}

fn instance(study: &str, sop_instance: &str) -> Result<Dataset<'static>, SetError> {
    let mut instance = Dataset::new();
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

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let study = "1.2.826.0.1.3680043.9.9999.1";
let records = Records::new([
    instance(study, "1.2.826.0.1.3680043.9.9999.1.1")?,
    instance(study, "1.2.826.0.1.3680043.9.9999.1.2")?,
]);
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let serving = tokio::spawn(server.serve(Scp::new(identity).with_service(Get::new(records)), async {
    let _ = stopped.await;
}));

// The SCU proposes the GET SOP Classes, and the common Storage SOP Classes as their SCP.
let request = GetContexts::new().request("ARCHIVE".parse()?, "VIEWER".parse()?, identity)?;
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;
let query = Query::new(Model::StudyRoot, Level::Study).with_key(Key::new(
    tags::STUDY_INSTANCE_UID,
    Vr::Ui,
    Matching::Single(KeyValue::Text(study.into())),
)?);

// The handler is given each instance as it comes.
let count = Count(AtomicUsize::new(0));
let mut run = query_retrieve::get(&mut association, &query, &count).await?;
while run.next().await?.is_some() {}
let response = run.response().expect("the final response");
assert_eq!(response.status, Status::SUCCESS);
assert_eq!(response.sub_operations.completed, Some(2));
association.release().await?;
assert_eq!(count.0.load(Ordering::SeqCst), 2);

let _ = stop.send(());
serving.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

## Where to go on

The repository's tests of the three operations,
[`query_retrieve.rs`](https://github.com/RobertHabrich/dcmkit/blob/main/crates/dcmkit/tests/integration/services/query_retrieve.rs),
[`query_retrieve_move.rs`](https://github.com/RobertHabrich/dcmkit/blob/main/crates/dcmkit/tests/integration/services/query_retrieve_move.rs)
and
[`query_retrieve_get.rs`](https://github.com/RobertHabrich/dcmkit/blob/main/crates/dcmkit/tests/integration/services/query_retrieve_get.rs),
show every status above, and the cases this chapter leaves out. The API documentation of
`dcmkit::services::query_retrieve` has the details of each item.
