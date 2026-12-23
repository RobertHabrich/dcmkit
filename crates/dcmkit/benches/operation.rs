//! The cost of each message an SCP's [`Operation`] sends: a C-FIND-like operation with many
//! Pending responses, then the final one, over a connection in memory.
//!
//! The service does what the C-FIND SCP of this library does for each match: it waits in
//! `tokio::select!` for a C-CANCEL beside the next match ([`Operation::cancelled`]), which
//! receives from the association, and then sends the match with [`Operation::respond`]. The peer
//! sends the request, and receives every response, reading its data set to the end.
//!
//! Two shapes: `identifier`, a C-FIND whose Pending responses each have a small Identifier;
//! `no_data_set`, a C-GET whose Pending responses tell the numbers of sub-operations, without a
//! data set (and without the sub-operations), which leaves the overhead of a message alone. The
//! throughput is in messages, the responses of one operation.
//!
//! Run with `cargo bench -p dcmkit --features tokio --bench operation`. Under `cargo test`,
//! which runs each benchmark once, as a test, an operation has ten Pending responses.

use std::net::SocketAddr;
use std::sync::Arc;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{Association, AssociationOptions, Incoming, Message, Received};
use dcmkit::net::dimse::{
    CFindRq, CFindRsp, CGetRq, CGetRsp, Command, CommandField, Priority, Status, StatusClass,
    SubOperations,
};
use dcmkit::net::negotiation::{Answer, AssociationRequest, ProposedContext};
use dcmkit::net::server::{Connection, Handler, Shutdown, ShutdownTrigger};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::{Operation, Scp, Service, SopClass};
use tokio::io::{AsyncReadExt, DuplexStream};
use tokio::runtime::Builder;
use tokio::task::JoinHandle;

/// An Identifier of a match, in Implicit VR Little Endian: Query/Retrieve Level (0008,0052)
/// STUDY, Patient ID (0010,0020) and Study Instance UID (0020,000D).
const IDENTIFIER: &[u8] = b"\x08\x00\x52\x00\x06\x00\x00\x00STUDY \
    \x10\x00\x20\x00\x08\x00\x00\x00PAT00042\
    \x20\x00\x0d\x00\x1c\x00\x00\x001.2.826.0.1.3680043.9.42.77\0";

/// Whether the benchmarks are measured (`cargo bench`), rather than run once as a test.
fn measuring() -> bool {
    std::env::args().any(|arg| arg == "--bench")
}

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn identity() -> Implementation {
    Implementation::new("1.2.826.0.1.3680043.9.9999", "BENCH").expect("an identity")
}

fn connection() -> Connection {
    Connection::new(1, SocketAddr::from(([127, 0, 0, 1], 104)))
}

/// What the operation is: what it is requested with, and what its responses carry.
#[derive(Clone, Copy)]
enum Shape {
    /// A C-FIND, each Pending response with an Identifier.
    Identifier,
    /// A C-GET whose Pending responses tell the numbers of sub-operations, without a data set,
    /// and without the sub-operations themselves.
    NoDataSet,
}

impl Shape {
    fn abstract_syntax(self) -> &'static str {
        match self {
            Self::Identifier => uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND,
            Self::NoDataSet => uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_GET,
        }
    }

    /// The request, with `message_id`.
    fn request(self, message_id: u16) -> Command {
        let syntax = uid(self.abstract_syntax());
        match self {
            Self::Identifier => CFindRq::new(message_id, syntax, Priority::Medium).into(),
            Self::NoDataSet => CGetRq::new(message_id, syntax, Priority::Medium).into(),
        }
    }
}

/// Pending, FF00H: matches or sub-operations are continuing (PS3.4 Table C.4-1, PS3.4 Table
/// C.4-3).
const PENDING: Status = Status::from_code(0xFF00);

/// A service that answers every request with `pending` Pending responses, then Success.
struct ManyResponses {
    shape: Shape,
    pending: u16,
}

impl Service for ManyResponses {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(
            uid(self.shape.abstract_syntax()),
            [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
        )]
    }

    fn operations(&self) -> &[CommandField] {
        match self.shape {
            Shape::Identifier => &[CommandField::C_FIND_RQ],
            Shape::NoDataSet => &[CommandField::C_GET_RQ],
        }
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let request = operation.command().clone();
        for completed in 0..self.pending {
            // As the C-FIND SCP waits for its next match: a C-CANCEL first.
            let cancelled = tokio::select! {
                biased;
                () = operation.cancelled() => true,
                () = std::future::ready(()) => false,
            };
            if cancelled {
                return;
            }
            let sent = match &request {
                Command::CFindRq(request) => {
                    let response = CFindRsp::answering(request, PENDING);
                    operation.respond(&response.into(), Some(IDENTIFIER)).await
                }
                Command::CGetRq(request) => {
                    let mut response = CGetRsp::answering(request, PENDING);
                    response.sub_operations = SubOperations {
                        remaining: Some(self.pending - completed),
                        completed: Some(completed),
                        failed: Some(0),
                        warning: Some(0),
                    };
                    operation.respond(&response.into(), None::<&[u8]>).await
                }
                _ => return,
            };
            if sent.is_err() {
                return;
            }
        }
        let success = match &request {
            Command::CFindRq(request) => CFindRsp::answering(request, Status::SUCCESS).into(),
            Command::CGetRq(request) => {
                let mut response = CGetRsp::answering(request, Status::SUCCESS);
                response.sub_operations = SubOperations {
                    remaining: None,
                    completed: Some(self.pending),
                    failed: Some(0),
                    warning: Some(0),
                };
                response.into()
            }
            _ => return,
        };
        let _ = operation.respond(&success, None::<&[u8]>).await;
    }
}

/// The peer's end of an association that an [`Scp`] with `service` serves in a task.
struct Peer {
    association: Association<DuplexStream>,
    context_id: u8,
    shape: Shape,
    /// Ends the serving task once dropped, with the association.
    _trigger: ShutdownTrigger,
    _serving: JoinHandle<()>,
}

impl Peer {
    async fn start(shape: Shape, pending: u16) -> Self {
        let scp = Arc::new(Scp::new(identity()).with_service(ManyResponses { shape, pending }));
        let syntax = shape.abstract_syntax();
        let contexts =
            ProposedContext::numbered([(uid(syntax), vec![uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)])])
                .expect("contexts");
        let request = AssociationRequest::new(
            "FIND_SCP".parse().expect("an AE title"),
            "FIND_SCU".parse().expect("an AE title"),
            identity(),
            contexts,
        );
        let (peer_end, scp_end) = tokio::io::duplex(64 * 1024);
        let options = AssociationOptions::new();
        let accepting = {
            let scp = Arc::clone(&scp);
            async move {
                let incoming = Incoming::receive(scp_end, &options)
                    .await
                    .expect("a request");
                let Answer::Accept(accept) = scp.answer(&connection(), incoming.request()).await
                else {
                    panic!("rejected");
                };
                incoming.accept(accept).await.expect("accepted")
            }
        };
        let (requested, mut accepted) =
            tokio::join!(Association::request(peer_end, request, &options), accepting);
        let association = requested.expect("requested");
        let context_id = association
            .contexts()
            .iter()
            .find(|context| context.abstract_syntax == syntax)
            .expect("an accepted context")
            .id;
        let (trigger, shutdown) = Shutdown::channel();
        let serving = tokio::spawn(async move {
            scp.serve(&connection(), &mut accepted, &shutdown).await;
        });
        Self {
            association,
            context_id,
            shape,
            _trigger: trigger,
            _serving: serving,
        }
    }

    /// Sends the request, with an Identifier, and receives its responses, each data set read to
    /// its end into `buffer`. How many there were.
    async fn perform(&mut self, buffer: &mut Vec<u8>) -> usize {
        let request = self.shape.request(self.association.next_message_id());
        self.association
            .send(self.context_id, &request, Some(IDENTIFIER))
            .await
            .expect("sent");
        let mut responses = 0;
        loop {
            let Received::Message(Message { command, data, .. }) =
                self.association.receive().await.expect("received")
            else {
                panic!("a message, not the end of the association");
            };
            if let Some(mut data) = data {
                buffer.clear();
                data.read_to_end(buffer).await.expect("an Identifier");
            }
            responses += 1;
            let status = match command {
                Ok(Command::CFindRsp(response)) => response.status,
                Ok(Command::CGetRsp(response)) => response.status,
                other => panic!("a response, not {other:?}"),
            };
            if status.class() != StatusClass::Pending {
                assert_eq!(status, Status::SUCCESS);
                return responses;
            }
        }
    }
}

fn operation(c: &mut Criterion) {
    let counts: &[u16] = if measuring() { &[1_000, 10_000] } else { &[10] };
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let mut group = c.benchmark_group("operation");
    group.sample_size(20);
    for (name, shape) in [
        ("identifier", Shape::Identifier),
        ("no_data_set", Shape::NoDataSet),
    ] {
        for &pending in counts {
            let mut peer = runtime.block_on(Peer::start(shape, pending));
            let mut buffer = Vec::new();
            let messages = runtime.block_on(peer.perform(&mut buffer));
            assert_eq!(messages, usize::from(pending) + 1);
            group.throughput(Throughput::Elements(messages as u64));
            group.bench_function(BenchmarkId::new(name, pending), |b| {
                b.iter(|| runtime.block_on(peer.perform(&mut buffer)));
            });
        }
    }
    group.finish();
}

criterion_group!(benches, operation);
criterion_main!(benches);
