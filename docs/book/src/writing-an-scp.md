# Writing an SCP

An SCP is the side of an association that performs what the other side, the SCU, asks for.
`dcmkit::services::scp` is the frame of one: it answers association requests,
takes the requests that come on the association one at a time, and gives each to the *service*
that performs it. What an SCP does is plugged in through three traits, each with a default, so
that the smallest SCP is one line, and each hook is replaced where the application needs
something of its own:

| Hook | Trait | Default |
|------|-------|---------|
| which presentation contexts are accepted, in which transfer syntax | `ContextSelector` | `OursFirst` |
| whether the association is accepted | `AcceptancePolicy` | `AcceptAll` |
| what a request does | `Service` | `Verification`, registered by `Scp::new` |

This chapter takes them in that order, on one association at a time. The service classes of the
library are services of this frame: [Checking a connection from the command
line](echo-listen-commands.md) and [Storing from the command line](store-command.md) show the
two that `dcmkit listen` registers. The frame needs the feature `tokio` and a tokio
runtime, as every part of the library that talks over the network does:

```text
dcmkit = { version = "…", features = ["tokio"] }
tokio = { version = "1", features = ["io-util", "macros", "net", "rt-multi-thread", "signal", "sync", "time"] }
```

Every example below runs a server and a client in one process, over `127.0.0.1` on a port the
operating system chooses, so that it can be tried as it stands.

## A C-ECHO SCP with the defaults

An `Scp` is a `Handler` of the `Server`, which listens, takes the connections, and serves each
in a task of its own, with the limits and timeouts of its `ServerOptions`. `Scp::new` needs one
thing, the `Implementation` that the application announces in the association, a UID that
identifies its implementation class and a version name (PS3.7 Annex D.3.3.2), which has no
default. With nothing else, the SCP is a Verification SCP (PS3.4 Annex A): it accepts the
presentation contexts for the Verification SOP Class in Implicit or Explicit VR Little Endian
(Implicit first, whatever order the requestor proposes), answers every C-ECHO with Success, and
accepts every association that asks for them.

```rust
use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::dimse::Status;
use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::Scp;
use dcmkit::services::verification;
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

// The application's identity: its implementation class UID, and a version name.
let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;

// The SCP serves on port 0: the operating system chooses one. A real one binds the port of
// the application, 104 or 11112, and ends on `tokio::signal::ctrl_c()`.
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let serving = tokio::spawn(server.serve(Scp::new(identity), async {
    let _ = stopped.await;
}));

// An SCU proposes the Verification SOP Class, and sends a C-ECHO.
let verification_class = Uid::new(uids::VERIFICATION)?;
let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
let contexts = ProposedContext::numbered([(verification_class, [implicit])])?;
let request = AssociationRequest::new("ECHO_SCP".parse()?, "ACME".parse()?, identity, contexts);
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;
let response = verification::echo(&mut association).await?;
assert_eq!(response.status, Status::SUCCESS);
association.release().await?;

// Ends the server: it stops listening, and gives the associations still open time to end.
let _ = stop.send(());
serving.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

The AE title of the request, `ECHO_SCP`, is the *called* AE title: the title the requestor
believes it is calling. A fresh `Scp` answers whatever it is. `with_called_ae_titles` makes it
answer to its own only; a request for another is rejected, rejected-permanent by the
service-user with the reason called-AE-title-not-recognized (PS3.8 §9.3.4):

```rust
use dcmkit::net::negotiation::AeTitle;
use dcmkit::parser::Implementation;
use dcmkit::services::scp::Scp;

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let titles: Vec<AeTitle> = vec!["ECHO_SCP".parse()?, "ECHO_TEST".parse()?];
let scp = Scp::new(identity).with_called_ae_titles(titles);
# let _ = scp;
# Ok::<(), Box<dyn std::error::Error>>(())
```

An application that serves nothing of Verification, or serves it with its own code, calls
`without_verification`, or registers its own `Service` for the Verification SOP Class: the
last service registered for a SOP Class is the one that performs it. The handler trait of the
Verification Service Class, `verification::EchoHandler`, is the easy way to have a C-ECHO
answered by the application without writing a `Service`: `Scp::new(identity)
.with_service(Verification::new().with_handler(handler))`.

## Who may associate: the acceptance policy

Called AE titles are the one configurable check the frame makes itself on the association
request (it also rejects an application context other than DICOM's). Anything else that decides
whether an association is accepted, the calling AE title, the peer's address, the user identity, belongs to
an `AcceptancePolicy`, which the frame asks once it has chosen the presentation contexts. Its
`decide` is an `async fn`, as it may wait, to look the peer up in a directory or to verify a
credential. It sees the `Connection` (an id, and the peer's address), the `AssociationRequest`
of the peer, and the acceptance that is about to be sent, which it may change; it returns
`Ok(())`, or the A-ASSOCIATE-RJ to send instead. It has to answer within the server's
`negotiation_timeout`.

`Rejection` has the A-ASSOCIATE-RJ PDUs a policy returns most often (PS3.8 §9.3.4):
`Rejection::calling_ae_title()` and `Rejection::called_ae_title()`, both rejected-permanent by the
service-user, `Rejection::permanent` and `Rejection::transient` for another reason of the
service-user, and `Rejection::user_identity()`. The last one is what PS3.7 Annex D.3.3.7.3 asks
for when the user identity is not authorized: rejected-permanent, as retries with the same
identity will be rejected too, with the source "DICOM UL service-provider (ACSE related
function)". The standard asks for nothing more; `Rejection` gives it the reason no-reason-given,
the library's pick (PS3.8 §9.3.4 allows only that and protocol-version-not-supported for this
source). It is a different pair than the others, which is why `Rejection` has it ready.

The policy below accepts the calling AE titles of a list, and, where the request carries a user
identity of user name and passcode, only those a table knows. A requestor that asks for a
positive response (PS3.7 Annex D.3.3.7) gets one: for these two identity types, the response is
an empty one. The client end of the example is `connect`, which shows how a requestor offers an
identity.

```rust
use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{AssociateError, Association, AssociationOptions};
use dcmkit::net::negotiation::{
    AeTitle, AssociationAccept, AssociationRequest, Credentials, ProposedContext, ServerResponse,
    UserIdentity,
};
use dcmkit::net::pdu::AssociateRj;
use dcmkit::net::server::{Connection, Server, ServerOptions};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::{AcceptancePolicy, Rejection, Scp};
# use std::net::SocketAddr;

/// Accepts the AE titles of a list, and the users of a table. (A real policy keeps the passcodes
/// as hashes, and compares them in constant time; it looks users up in a directory, as `decide`
/// may wait.)
struct Directory {
    callers: Vec<AeTitle>,
    users: Vec<(&'static str, &'static str)>,
}

impl AcceptancePolicy for Directory {
    async fn decide(
        &self,
        _connection: &Connection,
        request: &AssociationRequest,
        accept: &mut AssociationAccept,
    ) -> Result<(), AssociateRj> {
        if !self.callers.contains(&request.calling_ae_title) {
            return Err(Rejection::calling_ae_title());
        }
        let Some(identity) = &request.user_information.user_identity else {
            return Ok(()); // A deliberate choice here: a caller of the list needs no identity.
        };
        match &identity.credentials {
            Credentials::UsernameAndPasscode { username, passcode }
                if self.users.iter().any(|(user, secret)| {
                    user.as_bytes() == username && secret.as_bytes() == passcode
                }) =>
            {
                if identity.positive_response_requested {
                    // The server response of these identity types is zero-length (PS3.7 Annex
                    // D.3.3.7.2).
                    accept.user_information.server_response = Some(ServerResponse(Vec::new()));
                }
                Ok(())
            }
            // An unknown user, a wrong passcode, or an identity of a type this policy does
            // not know: not authorized.
            _ => Err(Rejection::user_identity()),
        }
    }
}

/// Requests an association of `calling` with `called`, with this user identity if there is one.
async fn connect(
    address: SocketAddr,
    called: &str,
    calling: &str,
    identity: Option<UserIdentity>,
) -> Result<Association<tokio::net::TcpStream>, Box<dyn std::error::Error + Send + Sync>> {
    let verification = Uid::new(uids::VERIFICATION)?;
    let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
    let contexts = ProposedContext::numbered([(verification, [implicit])])?;
    let us = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
    let mut request = AssociationRequest::new(called.parse()?, calling.parse()?, us, contexts);
    request.user_information.user_identity = identity;
    Ok(Association::connect(address, request, &AssociationOptions::new()).await?)
}

fn passcode(user: &str, secret: &str) -> UserIdentity {
    UserIdentity {
        credentials: Credentials::UsernameAndPasscode {
            username: user.as_bytes().to_vec(),
            passcode: secret.as_bytes().to_vec(),
        },
        positive_response_requested: true,
    }
}
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let scp = Scp::new(identity)
    .with_called_ae_titles(["ECHO_SCP".parse()?])
    .with_policy(Directory {
        callers: vec!["ACME".parse()?, "ACME_TEST".parse()?],
        users: vec![("alice", "s3cret")],
    });
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let serving = tokio::spawn(server.serve(scp, async {
    let _ = stopped.await;
}));

// A caller of the list, with a user the table knows: accepted, and told so.
let association = connect(address, "ECHO_SCP", "ACME", Some(passcode("alice", "s3cret"))).await?;
assert!(association.acceptance().user_information.server_response.is_some());
association.release().await?;

// Without an identity, a caller of the list is accepted too.
connect(address, "ECHO_SCP", "ACME_TEST", None).await?.release().await?;

// What is rejected, and how the requestor learns why: the A-ASSOCIATE-RJ it receives.
fn rejection<T>(result: Result<T, Box<dyn std::error::Error + Send + Sync>>) -> AssociateRj {
    match result.err().and_then(|error| error.downcast::<AssociateError>().ok()) {
        Some(error) => match *error {
            AssociateError::Rejected(rejection) => rejection,
            other => panic!("not a rejection: {other:?}"),
        },
        None => panic!("the association was not rejected"),
    }
}
let wrong = connect(address, "ECHO_SCP", "ACME", Some(passcode("alice", "guess"))).await;
assert_eq!(rejection(wrong), Rejection::user_identity());
let stranger = connect(address, "ECHO_SCP", "STRANGER", None).await;
assert_eq!(rejection(stranger), Rejection::calling_ae_title());
let elsewhere = connect(address, "OTHER_SCP", "ACME", None).await;
assert_eq!(rejection(elsewhere), Rejection::called_ae_title());

let _ = stop.send(());
serving.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

The policy sees the acceptance as the frame has built it: each presentation context with its
result, in `accept.contexts`. It may change a result, or add an answer to an extended
negotiation; a context it accepts must still carry a transfer syntax the requestor proposed, or
the association is aborted. A policy is shared by every association, so it takes `&self`.

## Choosing the presentation contexts

The requestor proposes presentation contexts, each an abstract syntax, the SOP Class, with
several transfer syntaxes; the acceptor answers each with one of them, or with the reason it
accepts none (PS3.8 §9.3.3.2). The `ContextSelector` answers for one context at a time. It is
given the `ProposedContext`, and `ours`: the transfer syntaxes of the service registered for its
abstract syntax, the preferred one first, or `None` where no service serves it. Selecting only
computes, so `select` is an ordinary method, not an `async fn`.

`OursFirst` accepts a context with the first of the service's transfer syntaxes that the
requestor proposes. The selector below accepts Explicit VR Little Endian only, even where the
service offers Implicit VR Little Endian as well:

```rust
use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::negotiation::{AssociationRequest, ContextResult, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::{ContextSelector, Scp};
use dcmkit::services::verification::{self, EchoError};

/// Accepts a context in Explicit VR Little Endian, and in no other transfer syntax.
struct ExplicitOnly;

impl ContextSelector for ExplicitOnly {
    fn select(&self, context: &ProposedContext, ours: Option<&[Uid]>) -> ContextResult {
        let Some(ours) = ours else {
            return ContextResult::AbstractSyntaxNotSupported;
        };
        let Ok(explicit) = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN) else {
            return ContextResult::NoReason;
        };
        let proposed = context.transfer_syntaxes.iter().any(|name| name.uid() == Some(explicit));
        if proposed && ours.contains(&explicit) {
            ContextResult::accepted(explicit)
        } else {
            ContextResult::TransferSyntaxesNotSupported
        }
    }
}
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let serving = tokio::spawn(server.serve(Scp::new(identity).with_selector(ExplicitOnly), async {
    let _ = stopped.await;
}));

let verification_class = Uid::new(uids::VERIFICATION)?;
let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;

// A requestor that proposes both gets the explicit one, whatever the order.
let contexts = ProposedContext::numbered([(verification_class, [implicit, explicit])])?;
let request = AssociationRequest::new("ECHO_SCP".parse()?, "ACME".parse()?, identity, contexts);
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;
assert_eq!(association.contexts()[0].transfer_syntax, explicit);
verification::echo(&mut association).await?;
association.release().await?;

// One that proposes the implicit one only is associated, but with no context: a rejected
// context is no rejected association, and the requestor sees it in the result of each.
let contexts = ProposedContext::numbered([(verification_class, [implicit])])?;
let request = AssociationRequest::new("ECHO_SCP".parse()?, "ACME".parse()?, identity, contexts);
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;
assert!(association.contexts().is_empty());
assert!(matches!(verification::echo(&mut association).await, Err(EchoError::NotAccepted)));
association.release().await?;

let _ = stop.send(());
serving.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

A context a selector accepts for an abstract syntax with no service (`ours` is `None`) is
accepted for the association, but every request on it is refused, as the section on [what the
frame refuses](#what-the-frame-refuses) says. A selector that accepts a transfer syntax the
requestor did not propose breaks the protocol: the frame rejects the association then, as
rejected-transient by the service-user with no reason given.

## A service of your own

A `Service` is one service class of the SCP: the SOP Classes it serves, the requests it
performs, and what it does with each. The library has them for Verification, Storage and
Query/Retrieve, with handler traits above them for applications (see the API documentation of
`dcmkit::services`); a `Service` is for what it has no service class for, or to replace one. The
trait has three methods to implement:

- `sop_classes()` names the SOP Classes, each a `SopClass` with the transfer syntaxes it is
  served in, the preferred first, and, if the requestor may take the SCP role as well, its
  allowed roles. It is asked once, when the service is registered with `Scp::with_service`.
- `operations()` lists the requests it performs, as `CommandField`s such as `C_FIND_RQ`. The
  frame refuses the others without calling the service.
- `perform(&self, operation)` performs one request. The service is shared by every association,
  each served in a task of its own, so `perform` takes `&self` and its future is `Send`. The
  association's requests are given to it one at a time: the next is not received until it returns.

The `Operation` it is given is the request, and the association it came on. `command()` is the
request as a typed `Command`; `data()` reads its data set as it arrives, a C-FIND's Identifier or
a C-STORE's instance, without a copy of the whole; `respond` sends a response, with a data set
of its own if it has one. A response whose status is not Pending is the final one (PS3.7 Annex C):
nothing can follow it. If `perform` returns without one, the frame sends Processing failure,
0110H (PS3.7 §C.5.21), so that the requestor is never left waiting.

### Honoring C-CANCEL

An operation that sends many responses, as a C-FIND does, can be cancelled by the requestor with a
C-CANCEL request that names the Message ID of the request (PS3.7 §9.3.2.3). The SCP stops the
operation (PS3.4 §C.4.1.3.1), and says so with a final response whose status is Cancel, FE00H (PS3.7 §C.3.1). Its operation
hears of the C-CANCEL through `Operation::cancelled()`, a future that completes when it has come
(and when the association ends). It is meant for `tokio::select!` beside the work, which is
dropped then, and `Operation::shutdown()` is the same for the server's shutdown, which the
operation should end soon after (the server's `shutdown_deadline` option bounds how long it has;
then the association is aborted).

The service below is a Modality Worklist SCP (PS3.4 Annex K) in miniature: it answers every
C-FIND of the Modality Worklist Information Model with the same list of matches, pausing between
them as a slow database would. It reads the Identifier first, which `cancelled` would skip
otherwise.

```rust
use std::time::Duration;

use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{Association, AssociationOptions, Message, Received};
use dcmkit::net::dimse::{CCancelRq, CFindRq, CFindRsp, Command, CommandField, Priority, Status};
use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::{Operation, Scp, Service, SopClass};

/// Answers a C-FIND with `matches`, one every `pause`, until it is cancelled.
struct Worklist {
    matches: Vec<Vec<u8>>,
    pause: Duration,
}

impl Service for Worklist {
    fn sop_classes(&self) -> Vec<SopClass> {
        let find = Uid::new(uids::MODALITY_WORKLIST_INFORMATION_MODEL_FIND).expect("a UID");
        let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).expect("a UID");
        vec![SopClass::new(find, [implicit])]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_FIND_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CFindRq(request) = operation.command().clone() else {
            return; // not possible: only a C-FIND-RQ comes here
        };
        // The Identifier is not matched here; it is read to its end and dropped, as `cancelled`
        // would skip it, without holding it in memory: the peer decides how long it is.
        if let Some(mut data) = operation.data() {
            if tokio::io::copy(&mut data, &mut tokio::io::sink()).await.is_err() {
                return; // the association has failed
            }
        }
        // `cancelled` borrows the operation mutably while it waits, so the shutdown is cloned
        // out of it: `Shutdown::requested` completes once the server's shutdown is requested.
        let shutdown = operation.shutdown().clone();
        let mut status = Status::SUCCESS;
        for (index, found) in self.matches.iter().enumerate() {
            if index > 0 {
                // The work: waiting for the database. It stops at once for a C-CANCEL, or for
                // the server's shutdown.
                tokio::select! {
                    () = operation.cancelled() => status = Status::CANCEL,
                    () = shutdown.requested() => status = Status::CANCEL,
                    () = tokio::time::sleep(self.pause) => {}
                }
                if status == Status::CANCEL {
                    break;
                }
            }
            let mut pending = CFindRsp::answering(&request, Status::from_code(0xFF00));
            pending.has_identifier = true;
            if operation.respond(&pending.into(), Some(found.as_slice())).await.is_err() {
                return; // an error ends the operation: the association has failed
            }
        }
        // The final response, with no Identifier.
        let last = CFindRsp::answering(&request, status);
        let _ = operation.respond(&last.into(), None::<&[u8]>).await;
    }
}

/// A match: the Identifier with only a Patient's Name (0010,0010), in Implicit VR Little Endian.
const JANE: &[u8] = b"\x10\x00\x10\x00\x08\x00\x00\x00DOE^JANE";
/// The query: the same element with no value, which matches every name.
const WANTS_ALL: &[u8] = b"\x10\x00\x10\x00\x00\x00\x00\x00";
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
// A minute between the matches: far more than the example waits.
let worklist = Worklist { matches: vec![JANE.to_vec(); 3], pause: Duration::from_secs(60) };
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let serving = tokio::spawn(server.serve(Scp::new(identity).with_service(worklist), async {
    let _ = stopped.await;
}));

// The requestor sends a C-FIND, takes the first match, and cancels.
let find_class = Uid::new(uids::MODALITY_WORKLIST_INFORMATION_MODEL_FIND)?;
let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
let contexts = ProposedContext::numbered([(find_class, [implicit])])?;
let request = AssociationRequest::new("WORKLIST".parse()?, "MODALITY".parse()?, identity, contexts);
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;
let context_id = association.contexts()[0].id;

let message_id = association.next_message_id();
let find = Command::from(CFindRq::new(message_id, find_class, Priority::Medium)).to_set()?;
association.send_command_set(context_id, &find, Some(WANTS_ALL)).await?;

let Received::Message(Message { command: Ok(Command::CFindRsp(first)), .. }) =
    association.receive().await?
else {
    panic!("the first match");
};
assert_eq!(first.status, Status::from_code(0xFF00));
// A C-CANCEL names the Message ID of the C-FIND, and has no response of its own.
let cancel = Command::from(CCancelRq::new(message_id)).to_set()?;
association.send_command_set(context_id, &cancel, None::<&[u8]>).await?;
let Received::Message(Message { command: Ok(Command::CFindRsp(last)), .. }) =
    association.receive().await?
else {
    panic!("the final response");
};
assert_eq!(last.status, Status::CANCEL);
association.release().await?;

let _ = stop.send(());
serving.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

The first match was received with its Identifier skipped, as `receive` does for a data set not
read; a requestor that wants the matches reads `Message::data`. Only a C-CANCEL for the operation
that is running counts: one that names another Message ID, or that comes with no operation
running, are ignored by the frame. The C-FIND of the Query/Retrieve Service Class
(`dcmkit::services::query_retrieve`) has a service of this kind ready, with typed queries in place
of the raw Identifier ([Query/Retrieve services](query-retrieve-services.md)): this one is for a
SOP Class the library has no service class for.

While an operation waits in `cancelled` or `request` (the sub-operations of a C-GET), the frame
reads the association: a *request* that comes then is beyond the window of one outstanding
operation that the SCP negotiates (PS3.7 Annex D.3.3.3), and is refused with Processing failure,
0110H, without disturbing the operation: the refusal goes out when the operation next sends, with
`respond` or `request`. At the other times the association is not read, and
such a request waits until the operation has ended.

## What the frame refuses

A request that no service performs is not dropped, and does not end the association: the
requestor is waiting for a response, so the frame sends one with a status that says why, and
goes on with the next request (PS3.7 §9.1.5.1.4, PS3.7 Annex C). The data set of a refused
request is skipped.

| Request | Response |
|---------|----------|
| a request on a context for a SOP Class no service serves | Refused: SOP Class not supported, 0122H (PS3.7 §C.5.6) |
| a request on a context in which the peer may not be the SCU (PS3.7 Annex D.3.3.4) | 0122H |
| a request that the service of the context does not perform, or one without a type in `Command`, such as the DIMSE-N ones | Unrecognized operation, 0211H (PS3.7 §C.5.23) |
| a request whose Affected SOP Class is not that of its context | 0122H |
| a C-ECHO for the Verification SOP Class, on a context for another | Mistyped argument, 0212H (PS3.7 §C.5.15) |
| a request with a faulty field | Processing failure, 0110H (PS3.7 §C.5.21), if it has a Message ID |
| a request the service performed without a final response | 0110H |
| a response, or a C-CANCEL request, outside an operation | none: they are ignored |

What the frame does not decide is whether a *service* succeeds: that is the status of the
service's own final response. The example shows two refusals, and a context that is not accepted
at negotiation, on an association of a Verification SCP with the defaults, and that the
association is there afterwards:

```rust
use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{Association, AssociationOptions, Message, Received};
use dcmkit::net::dimse::{CEchoRq, CFindRq, Command, Priority, Status};
use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::Scp;
use dcmkit::services::verification;

// An Identifier of one element, for the C-FIND the SCP will not perform.
const WANTS_ALL: &[u8] = b"\x10\x00\x10\x00\x00\x00\x00\x00";
# if cfg!(miri) {
#     return Ok(()); // Miri cannot open sockets.
# }
# let timeout = std::time::Duration::from_secs(30);
# tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
# tokio::time::timeout(timeout, async {

let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
let address = server.local_addr()?;
let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
let serving = tokio::spawn(server.serve(Scp::new(identity), async {
    let _ = stopped.await;
}));

// The requestor proposes the Verification SOP Class, and CT Image Storage, which no service
// serves: that context is not accepted.
let verification_class = Uid::new(uids::VERIFICATION)?;
let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
let contexts = ProposedContext::numbered([(verification_class, [implicit]), (ct, [implicit])])?;
let request = AssociationRequest::new("ECHO_SCP".parse()?, "ACME".parse()?, identity, contexts);
let mut association = Association::connect(address, request, &AssociationOptions::new()).await?;
assert_eq!(association.contexts().len(), 1);
let context_id = association.contexts()[0].id;

// The status of the next response, a C-ECHO-RSP or a C-FIND-RSP.
async fn status_of(
    association: &mut Association<tokio::net::TcpStream>,
) -> Result<Status, Box<dyn std::error::Error + Send + Sync>> {
    let Received::Message(Message { command: Ok(command), .. }) = association.receive().await?
    else {
        return Err("not a message".into());
    };
    match command {
        Command::CEchoRsp(response) => Ok(response.status),
        Command::CFindRsp(response) => Ok(response.status),
        other => Err(format!("not a response: {other:?}").into()),
    }
}

// A C-FIND on the Verification context: the service does not perform it.
let id = association.next_message_id();
let find = Command::from(CFindRq::new(id, verification_class, Priority::Medium)).to_set()?;
// (A C-FIND always has an Identifier; this one is skipped.)
association.send_command_set(context_id, &find, Some(WANTS_ALL)).await?;
assert_eq!(status_of(&mut association).await?, Status::UNRECOGNIZED_OPERATION);

// A C-ECHO that names another SOP Class than the context's.
let id = association.next_message_id();
let echo = Command::from(CEchoRq::new(id, ct)).to_set()?;
association.send_command_set(context_id, &echo, None::<&[u8]>).await?;
assert_eq!(status_of(&mut association).await?, Status::SOP_CLASS_NOT_SUPPORTED);

// And the association goes on: a C-ECHO as it should be.
let response = verification::echo(&mut association).await?;
assert_eq!(response.status, Status::SUCCESS);
association.release().await?;

let _ = stop.send(());
serving.await?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
# }).await.map_err(|_| "timed out")?
# })?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

A `ContextSelector` that accepts a context for a SOP Class without a service (above) makes the
first row of the table matter: every request on that context is refused with 0122H instead of the
context being refused at negotiation.

## Testing an SCP

An `Scp` is a `Handler`, and serves an association over any connection that reads and writes,
not only a socket: `tokio::io::duplex` gives two ends in memory, `Handler::answer` decides the
association from the request one end receives, and `Handler::serve` takes the requests on
the accepted one, with a `Shutdown` from `Shutdown::channel` whose trigger ends it. Such a test
needs no port and no timer of the server's. The API documentation of `dcmkit::services::scp` has
the pieces, and [`crates/dcmkit/tests/integration/services/scp.rs`](https://github.com/RobertHabrich/dcmkit/blob/main/crates/dcmkit/tests/integration/services/scp.rs)
of the repository does it for every hook
of this chapter.
