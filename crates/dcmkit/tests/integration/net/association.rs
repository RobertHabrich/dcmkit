//! Associations over in-memory connections: establishment, messages, release, abort, timers and
//! cancellation, against the driver itself and against a peer that writes PDUs by hand.

#![cfg(feature = "tokio")]

use std::io;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use dcmkit::core::Uid;
use dcmkit::dictionary::{entries, tags, uids};
use dcmkit::net::association::{
    AssociateError, Association, AssociationError, AssociationOptions, Incoming, Message,
    ProtocolError, Received, Timer,
};
use dcmkit::net::dimse::{
    CEchoRq, CEchoRsp, CFindRq, CFindRsp, CStoreRq, CStoreRsp, Command, CommandEncodeError,
    CommandSet, FieldError, Priority, Status, StatusDetail,
};
use dcmkit::net::negotiation::{
    Acceptor, AgreementError, Answer, AssociationAccept, AssociationRequest,
    AsynchronousOperations, ProposedContext,
};
use dcmkit::net::pdu::{
    self, Abort, AbortReason, AcseRejectReason, AssociateRj, AssociateRq, Decoded, PData, Pdu,
    PduError, PduLimits, PduType, PresentationRejectReason, RawItem, RawPdv, RejectResult,
    RejectSource, UserRejectReason,
};
use dcmkit::net::pdv::{FragmentError, Fragmenter, Part, PdvError, Reassembler};
use dcmkit::parser::Implementation;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::time::Instant;

const IMPLICIT: &str = uids::IMPLICIT_VR_LITTLE_ENDIAN;

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn identity() -> Implementation {
    Implementation::new("1.2.3", "ACME_1").expect("an identity")
}

/// A request for Verification and CT Image Storage, contexts 1 and 3.
fn request() -> AssociationRequest {
    let contexts = ProposedContext::numbered([
        (uid(uids::VERIFICATION), [uid(IMPLICIT)]),
        (uid(uids::CT_IMAGE_STORAGE), [uid(IMPLICIT)]),
    ])
    .unwrap();
    AssociationRequest::new(
        "SCP".parse().unwrap(),
        "SCU".parse().unwrap(),
        identity(),
        contexts,
    )
}

fn acceptor() -> Acceptor {
    Acceptor::new(identity())
        .with_abstract_syntax(uid(uids::VERIFICATION), [uid(IMPLICIT)])
        .with_abstract_syntax(uid(uids::CT_IMAGE_STORAGE), [uid(IMPLICIT)])
}

fn options() -> AssociationOptions {
    AssociationOptions::new()
}

fn echo(message_id: u16) -> Command {
    CEchoRq::new(message_id, uid(uids::VERIFICATION)).into()
}

fn store(message_id: u16) -> Command {
    let sop_class = uid(uids::CT_IMAGE_STORAGE);
    CStoreRq::new(message_id, sop_class, uid("1.2.3.4"), Priority::Medium).into()
}

const NO_DATA: Option<&[u8]> = None;

/// Both sides of an association over one connection in memory.
async fn pair() -> (Association<DuplexStream>, Association<DuplexStream>) {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let options = options();
    let acceptor = acceptor();
    let (requestor, accepted) = tokio::join!(
        Association::request(scu, request(), &options),
        Association::accept(scp, &acceptor, &options),
    );
    (requestor.unwrap(), accepted.unwrap())
}

/// A peer that writes and reads PDUs by hand.
struct Raw {
    stream: DuplexStream,
    buf: Vec<u8>,
}

impl Raw {
    fn new(stream: DuplexStream) -> Self {
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    async fn send(&mut self, pdu: &Pdu<'_>) {
        let mut bytes = Vec::new();
        pdu::encode(pdu, &mut bytes).unwrap();
        self.stream.write_all(&bytes).await.unwrap();
    }

    /// The bytes of the next PDU, `None` once the connection is closed.
    async fn next(&mut self) -> Option<Vec<u8>> {
        let limits = PduLimits::new().with_max_data_len(u32::MAX);
        loop {
            if let Decoded::Pdu { len, .. } = pdu::decode(&self.buf, &limits).unwrap() {
                return Some(self.buf.drain(..len).collect());
            }
            let mut chunk = [0; 4096];
            match self.stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(read) => self.buf.extend_from_slice(&chunk[..read]),
            }
        }
    }

    /// The type of the next PDU.
    async fn next_type(&mut self) -> Option<PduType> {
        self.next().await.map(|bytes| decoded(&bytes).pdu_type())
    }

    /// The next PDU, which must be an A-ABORT.
    async fn abort(&mut self) -> Abort {
        match decoded(&self.next().await.expect("a PDU")) {
            Pdu::Abort(abort) => abort,
            other => panic!("{other:?}"),
        }
    }

    /// Takes the request of a driver, and answers with the policy of `acceptor()`, changed by
    /// `change`.
    async fn accept(&mut self, change: impl FnOnce(&mut AssociationAccept)) {
        let bytes = self.next().await.expect("the request");
        let Pdu::AssociateRq(pdu) = decoded(&bytes) else {
            panic!("no request");
        };
        let request = AssociationRequest::from_pdu(&pdu).unwrap();
        let Answer::Accept(mut accept) = acceptor().answer(&request) else {
            panic!("rejected");
        };
        change(&mut accept);
        self.send(&Pdu::AssociateAc(accept.to_pdu(&pdu).unwrap()))
            .await;
    }

    /// Requests an association of a driver, and takes its acceptance.
    async fn request(&mut self) {
        self.send(&Pdu::AssociateRq(request().to_pdu().unwrap()))
            .await;
        assert_eq!(self.next_type().await, Some(PduType::AssociateAc));
    }

    /// Sends `command` in context `context_id`, with `data` as its data set.
    async fn message(&mut self, context_id: u8, command: &CommandSet, data: &[u8]) {
        let mut fragmenter = Fragmenter::new(NonZeroU32::new(16 * 1024)).unwrap();
        let mut bytes = Vec::new();
        fragmenter.start(context_id, command, &mut bytes).unwrap();
        if command.has_data_set() {
            let mut data = data;
            while fragmenter.data(&mut data, &mut bytes).unwrap() {}
            fragmenter.finish(&mut bytes).unwrap();
        }
        self.stream.write_all(&bytes).await.unwrap();
    }
}

fn decoded(bytes: &[u8]) -> Pdu<'_> {
    let limits = PduLimits::new().with_max_data_len(u32::MAX);
    match pdu::decode(bytes, &limits).unwrap() {
        Decoded::Pdu { pdu, .. } => pdu,
        Decoded::Incomplete { .. } => panic!("not whole"),
    }
}

/// A raw peer that has requested an association of a driver.
async fn raw_requestor() -> (Raw, Association<DuplexStream>) {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scu);
    let acceptor = acceptor();
    let options = options();
    let (accepted, ()) = tokio::join!(Association::accept(scp, &acceptor, &options), raw.request());
    (raw, accepted.unwrap())
}

/// A raw peer that has accepted the association a driver requested.
async fn raw_acceptor() -> (Raw, Association<DuplexStream>) {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scp);
    let options = options();
    let (requested, ()) = tokio::join!(
        Association::request(scu, request(), &options),
        raw.accept(|_| {})
    );
    (raw, requested.unwrap())
}

#[track_caller]
fn command_of<S: std::fmt::Debug>(
    received: Result<Received<'_, S>, AssociationError>,
) -> (u8, Command) {
    match received {
        Ok(Received::Message(message)) => (message.context_id, message.command.unwrap()),
        Ok(other) => panic!("{other:?}"),
        Err(error) => panic!("{error}"),
    }
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn an_association_is_accepted_used_and_released() {
    let (mut scu, mut scp) = pair().await;
    assert!(scu.is_requestor() && !scp.is_requestor());
    assert_eq!(scu.contexts(), scp.contexts());
    let ids: Vec<_> = scu.contexts().iter().map(|context| context.id).collect();
    assert_eq!(ids, [1, 3]);
    assert_eq!(scu.proposal(), scp.proposal());
    assert_eq!(scu.acceptance(), scp.acceptance());
    assert_eq!((scu.next_message_id(), scu.next_message_id()), (1, 2));

    // A message without a data set, and its answer.
    scu.send(1, &echo(3), NO_DATA).await.unwrap();
    let (context_id, Command::CEchoRq(request)) = command_of(scp.receive().await) else {
        panic!("not an echo");
    };
    assert_eq!((context_id, request.message_id), (1, 3));
    let response = CEchoRsp::answering(&request, Status::SUCCESS);
    scp.send(1, &response.into(), NO_DATA).await.unwrap();
    assert!(matches!(
        command_of(scu.receive().await),
        (1, Command::CEchoRsp(_))
    ));

    // One with a data set, read as it arrives.
    let data_set: Vec<u8> = (0..100_000_u32)
        .map(|i| i.to_le_bytes()[0] & 0xFE)
        .collect();
    let store = store(4);
    let (sent, received) = tokio::join!(scu.send(3, &store, Some(&data_set[..])), async {
        let Received::Message(message) = scp.receive().await.unwrap() else {
            panic!("no message");
        };
        assert!(matches!(message.command, Ok(Command::CStoreRq(_))));
        let mut bytes = Vec::new();
        message.data.unwrap().read_to_end(&mut bytes).await.unwrap();
        bytes
    });
    sent.unwrap();
    assert_eq!(received, data_set);

    // The requestor releases; the acceptor hears of it after it has answered.
    let (released, received) = tokio::join!(scu.release(), scp.receive());
    released.unwrap();
    assert!(matches!(received, Ok(Received::Released)));
    assert!(matches!(scp.receive().await, Err(AssociationError::Ended)));
    let error = scp.send(1, &echo(5), NO_DATA).await.unwrap_err();
    assert!(matches!(error, AssociationError::Ended), "{error}");
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn messages_that_are_not_sent() {
    let (mut scu, mut scp) = pair().await;
    let error = scu.send(5, &echo(1), NO_DATA).await.unwrap_err();
    assert!(matches!(
        error,
        AssociationError::ContextNotAccepted { context_id: 5 }
    ));
    let error = scu.send(1, &echo(1), Some(&[0, 0][..])).await.unwrap_err();
    assert!(matches!(
        error,
        AssociationError::DataSetMismatch { follows: false }
    ));
    let error = scu.send(3, &store(1), NO_DATA).await.unwrap_err();
    assert!(matches!(
        error,
        AssociationError::DataSetMismatch { follows: true }
    ));
    // The association goes on.
    scu.send(1, &echo(2), NO_DATA).await.unwrap();
    assert!(matches!(
        command_of(scp.receive().await),
        (1, Command::CEchoRq(_))
    ));
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn an_unread_data_set_is_skipped() {
    let (mut scu, mut scp) = pair().await;
    let data_set = vec![0x42; 300_000];
    let (sent, ()) = tokio::join!(
        async {
            scu.send(3, &store(1), Some(&data_set[..])).await?;
            scu.send(1, &echo(2), NO_DATA).await
        },
        async {
            let Received::Message(mut message) = scp.receive().await.unwrap() else {
                panic!("no message");
            };
            // A few bytes are read, the rest is dropped.
            let mut start = [0; 10];
            message
                .data
                .as_mut()
                .unwrap()
                .read_exact(&mut start)
                .await
                .unwrap();
            drop(message);
            assert!(matches!(
                command_of(scp.receive().await),
                (1, Command::CEchoRq(_))
            ));
        }
    );
    sent.unwrap();
}

// A data set is taken up again after its reader was dropped, and an answer sent in between: it
// goes on where the reader stopped, and ends where the data set does.
#[tokio::test]
async fn a_data_set_is_read_on_after_a_send() {
    let (mut scu, mut scp) = pair().await;
    let data_set: Vec<u8> = (0..300_000_u32).map(|i| (i % 251) as u8).collect();
    let (sent, ()) = tokio::join!(
        async {
            scu.send(3, &store(1), Some(&data_set[..])).await?;
            let Received::Message(response) = scu.receive().await? else {
                panic!("no response");
            };
            assert!(matches!(response.command, Ok(Command::CStoreRsp(_))));
            drop(response);
            scu.send(1, &echo(2), NO_DATA).await
        },
        async {
            let Received::Message(mut message) = scp.receive().await.unwrap() else {
                panic!("no message");
            };
            let mut start = vec![0; 1000];
            message
                .data
                .as_mut()
                .unwrap()
                .read_exact(&mut start)
                .await
                .unwrap();
            let Ok(Command::CStoreRq(request)) = message.command else {
                panic!("a C-STORE-RQ");
            };
            let response = CStoreRsp::answering(&request, Status::SUCCESS);
            scp.send(3, &response.into(), NO_DATA).await.unwrap();
            let mut rest = Vec::new();
            scp.data()
                .expect("the rest of the data set")
                .read_to_end(&mut rest)
                .await
                .unwrap();
            start.extend_from_slice(&rest);
            assert!(start == data_set, "the data set as sent");
            // Read to its end: there is no more.
            assert!(scp.data().is_none());
            let (context_id, command) = command_of(scp.receive().await);
            assert!(matches!((context_id, command), (1, Command::CEchoRq(_))));
            // A message without a data set has none to take up.
            assert!(scp.data().is_none());
        }
    );
    sent.unwrap();
}

// A receive cancelled while it skips the rest of an unread data set leaves nothing to take up:
// what follows the skipped part is not given as if it came next.
#[tokio::test]
async fn a_data_set_cut_off_by_a_cancelled_receive_is_not_taken_up() {
    let (mut scu, mut scp) = pair().await;
    // The data set comes in two halves, the second once the test says so.
    let (mut feed, source) = tokio::io::duplex(1 << 20);
    let (sent, ()) = tokio::join!(
        async {
            scu.send(3, &store(1), Some(source)).await?;
            scu.send(1, &echo(2), NO_DATA).await
        },
        async {
            feed.write_all(&vec![0x42; 100_000]).await.unwrap();
            let Received::Message(message) = scp.receive().await.unwrap() else {
                panic!("no message");
            };
            assert!(message.data.is_some());
            drop(message);
            assert!(scp.data().is_some());
            // The next receive skips the first half, and waits for the rest: cancelled there.
            assert!(
                tokio::time::timeout(Duration::from_millis(100), scp.receive())
                    .await
                    .is_err()
            );
            assert!(scp.data().is_none(), "the data set was cut off");
            feed.write_all(&vec![0x42; 100_000]).await.unwrap();
            drop(feed);
            assert!(matches!(
                command_of(scp.receive().await),
                (1, Command::CEchoRq(_))
            ));
        }
    );
    sent.unwrap();
}

// Covers: REQ-NET-0006
// PS3.7 §9.3 and the notes of #556: a request with a faulty field is refused, and the
// association goes on.
#[tokio::test]
async fn a_faulty_request_is_refused() {
    let (mut raw, mut scp) = raw_requestor().await;
    // A C-ECHO-RQ without its Affected SOP Class UID.
    let faulty = CommandSet::decode(
        b"\x00\x00\x00\x00\x04\x00\x00\x00\x1E\x00\x00\x00\
          \x00\x00\x00\x01\x02\x00\x00\x00\x30\x00\
          \x00\x00\x10\x01\x02\x00\x00\x00\x07\x00\
          \x00\x00\x00\x08\x02\x00\x00\x00\x01\x01",
    )
    .unwrap();
    raw.message(1, &faulty, &[]).await;
    let Ok(Received::Message(Message {
        context_id,
        set,
        command,
        ..
    })) = scp.receive().await
    else {
        panic!("no message");
    };
    assert!(matches!(command, Err(FieldError::Missing { .. })));
    let refusal = set.refusal(Status::PROCESSING_FAILURE).unwrap();
    scp.send_command_set(context_id, &refusal, NO_DATA)
        .await
        .unwrap();
    let bytes = raw.next().await.unwrap();
    let Pdu::PData(data) = decoded(&bytes) else {
        panic!("no data");
    };
    let received = CommandSet::decode(&data.pdvs[0].data[1..]).unwrap();
    assert_eq!(received.message_id_being_responded_to(), Some(7));
    assert_eq!(
        received.get(tags::STATUS),
        Some(&Status::PROCESSING_FAILURE.code().to_le_bytes()[..])
    );
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn an_association_is_rejected() {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let options = options();
    // The acceptor answers to another title.
    let acceptor = acceptor().with_called_ae_titles(["OTHER".parse().unwrap()]);
    let (requested, accepted) = tokio::join!(
        Association::request(scu, request(), &options),
        Association::accept(scp, &acceptor, &options),
    );
    let rejection = AssociateRj {
        result: RejectResult::Permanent,
        source: RejectSource::ServiceUser(UserRejectReason::CalledAeTitleNotRecognized),
    };
    assert!(matches!(requested, Err(AssociateError::Rejected(r)) if r == rejection));
    assert!(matches!(accepted, Err(AssociateError::Rejected(r)) if r == rejection));

    // A rejection of the application's own, typed on the other side.
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let transient = AssociateRj {
        result: RejectResult::Transient,
        source: RejectSource::ProviderPresentation(PresentationRejectReason::TemporaryCongestion),
    };
    let (requested, rejected) =
        tokio::join!(Association::request(scu, request(), &options), async {
            let incoming = Incoming::receive(scp, &options).await?;
            assert_eq!(incoming.request().calling_ae_title.as_str(), "SCU");
            incoming.reject(transient).await
        });
    rejected.unwrap();
    let Err(AssociateError::Rejected(rejection)) = requested else {
        panic!("{requested:?}");
    };
    assert_eq!(rejection, transient);
}

// Covers: REQ-NET-0006
// PS3.8 §9.3.4: the service-provider rejects a request for another protocol version.
#[tokio::test]
async fn the_provider_rejects_what_dicom_does_not_have() {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scu);
    let options = options();
    let mut pdu = request().to_pdu().unwrap();
    pdu.protocol_version = 2;
    let (received, ()) = tokio::join!(Incoming::receive(scp, &options), async {
        raw.send(&Pdu::AssociateRq(pdu)).await;
        let bytes = raw.next().await.unwrap();
        let Pdu::AssociateRj(rejection) = decoded(&bytes) else {
            panic!("no rejection");
        };
        assert_eq!(
            rejection.source,
            RejectSource::ProviderAcse(AcseRejectReason::ProtocolVersionNotSupported)
        );
        // AE-4: the requestor closes.
        drop(raw);
    });
    let Err(AssociateError::Protocol(ProtocolError::Negotiation(error))) = received else {
        panic!("{received:?}");
    };
    assert!(error.to_string().contains("protocol version"));
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn either_side_aborts() {
    let (scu, mut scp) = pair().await;
    let (aborted, received) = tokio::join!(scu.abort(), scp.receive());
    aborted.unwrap();
    assert!(matches!(
        received,
        Ok(Received::Aborted(Abort::ServiceUser))
    ));

    let (mut scu, scp) = pair().await;
    let (aborted, received) = tokio::join!(scp.abort(), scu.receive());
    aborted.unwrap();
    assert!(matches!(
        received,
        Ok(Received::Aborted(Abort::ServiceUser))
    ));
}

// Covers: REQ-NET-0006
// An abort in place (PS3.8 §7.3, AA-1 of PS3.8 Table 9-9): the A-ABORT PDU goes out, the
// association waits for the peer to close, and every later call finds it ended; another abort
// does nothing.
#[tokio::test]
async fn an_abort_in_place_ends_the_association_for_every_later_call() {
    let (mut raw, mut scu) = raw_acceptor().await;
    let (aborted, ()) = tokio::join!(scu.abort_in_place(), async {
        assert_eq!(raw.abort().await, Abort::ServiceUser);
        // The peer closes its side: the association has waited for that.
        raw.stream.shutdown().await.unwrap();
    });
    aborted.unwrap();

    assert!(matches!(scu.receive().await, Err(AssociationError::Ended)));
    assert!(matches!(
        scu.send(1, &echo(1), NO_DATA).await,
        Err(AssociationError::Ended)
    ));
    assert!(matches!(
        scu.send_command_set(1, &echo(2).to_set().unwrap(), NO_DATA)
            .await,
        Err(AssociationError::Ended)
    ));
    assert!(scu.data().is_none());
    scu.abort_in_place().await.unwrap();
    assert!(matches!(scu.release().await, Err(AssociationError::Ended)));
    // Nothing more was sent: no A-RELEASE-RQ.
    assert_eq!(raw.next().await, None);

    // An association a call has found ended: aborting it does nothing.
    let (scu, mut scp) = pair().await;
    let (released, received) = tokio::join!(scu.release(), scp.receive());
    released.unwrap();
    assert!(matches!(received, Ok(Received::Released)));
    scp.abort_in_place().await.unwrap();
    assert!(matches!(scp.receive().await, Err(AssociationError::Ended)));
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn the_requestor_hears_of_an_abort_with_its_source_and_reason() {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scp);
    let options = options();
    let abort = Abort::ServiceProvider(AbortReason::UnexpectedPduParameter);
    let (requested, ()) = tokio::join!(Association::request(scu, request(), &options), async {
        assert_eq!(raw.next_type().await, Some(PduType::AssociateRq));
        raw.send(&Pdu::Abort(abort)).await;
    });
    let Err(AssociateError::Aborted(received)) = requested else {
        panic!("{requested:?}");
    };
    assert_eq!(received, abort);

    // And in the middle of a release, an established association.
    let (mut raw, scu) = raw_acceptor().await;
    let (released, ()) = tokio::join!(scu.release(), async {
        assert_eq!(raw.next_type().await, Some(PduType::ReleaseRq));
        raw.send(&Pdu::Abort(Abort::ServiceUser)).await;
    });
    assert!(matches!(
        released,
        Err(AssociationError::Aborted(Abort::ServiceUser))
    ));
}

// Covers: REQ-NET-0006
// PS3.8 §7.2: both sides release at once.
#[tokio::test]
async fn a_release_collision_between_two_drivers() {
    let (scu, scp) = pair().await;
    let (requestor, acceptor) = tokio::join!(scu.release(), scp.release());
    requestor.unwrap();
    acceptor.unwrap();
}

// Covers: REQ-NET-0006
// PS3.8 §7.2 and Table 9-10, Sta9 and Sta11: the requestor answers the collision at once.
#[tokio::test]
async fn a_release_collision_on_the_requestors_side() {
    let (mut raw, scu) = raw_acceptor().await;
    let (released, ()) = tokio::join!(scu.release(), async {
        assert_eq!(raw.next_type().await, Some(PduType::ReleaseRq));
        raw.send(&Pdu::ReleaseRq).await;
        assert_eq!(raw.next_type().await, Some(PduType::ReleaseRp));
        raw.send(&Pdu::ReleaseRp).await;
        // AR-3: the requestor closes.
        assert_eq!(raw.next().await, None);
    });
    released.unwrap();
}

// Covers: REQ-NET-0006
// PS3.8 §7.2 and Table 9-10, Sta10 and Sta12: the acceptor answers only after the answer to its
// own request.
#[tokio::test(start_paused = true)]
async fn a_release_collision_on_the_acceptors_side() {
    let (mut raw, scp) = raw_requestor().await;
    let (released, ()) = tokio::join!(scp.release(), async {
        assert_eq!(raw.next_type().await, Some(PduType::ReleaseRq));
        raw.send(&Pdu::ReleaseRq).await;
        // Nothing comes until we answer.
        let nothing = tokio::time::timeout(Duration::from_secs(5), raw.next()).await;
        assert!(nothing.is_err());
        raw.send(&Pdu::ReleaseRp).await;
        assert_eq!(raw.next_type().await, Some(PduType::ReleaseRp));
        // The acceptor waits for us to close.
        drop(raw);
    });
    released.unwrap();
}

// Covers: REQ-NET-0006
// PS3.8 §9.1.5: the ARTIM timer limits the wait for the request, and the requestor's waits last
// as long.
#[tokio::test(start_paused = true)]
async fn the_artim_timer() {
    let options = options().with_artim_timeout(Duration::from_secs(20));

    // No request arrives.
    let (_scu, scp) = tokio::io::duplex(64 * 1024);
    let start = Instant::now();
    let received = Incoming::receive(scp, &options).await;
    assert!(matches!(
        received,
        Err(AssociateError::Timeout(Timer::Artim))
    ));
    assert_eq!(start.elapsed(), Duration::from_secs(20));

    // No answer to a request: it is aborted.
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scp);
    let start = Instant::now();
    let (requested, abort) = tokio::join!(Association::request(scu, request(), &options), async {
        assert_eq!(raw.next_type().await, Some(PduType::AssociateRq));
        let abort = raw.abort().await;
        drop(raw);
        abort
    });
    assert!(matches!(
        requested,
        Err(AssociateError::Timeout(Timer::Artim))
    ));
    assert_eq!(abort, Abort::ServiceUser);
    assert_eq!(start.elapsed(), Duration::from_secs(20));

    // No answer to a release.
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scp);
    let (requested, ()) = tokio::join!(
        Association::request(scu, request(), &options),
        raw.accept(|_| {})
    );
    let start = Instant::now();
    let (released, abort) = tokio::join!(requested.unwrap().release(), async {
        assert_eq!(raw.next_type().await, Some(PduType::ReleaseRq));
        raw.abort().await
    });
    assert!(matches!(
        released,
        Err(AssociationError::Timeout(Timer::Artim))
    ));
    assert_eq!(abort, Abort::ServiceUser);
    // The peer did not close either: the association waited once more for that.
    assert_eq!(start.elapsed(), Duration::from_secs(40));
}

// Covers: REQ-NET-0006
#[tokio::test(start_paused = true)]
async fn the_idle_timeout_of_a_silent_peer() {
    let (mut raw, mut scu) = raw_acceptor().await;
    let start = Instant::now();
    let (received, abort) = tokio::join!(scu.receive(), async {
        let abort = raw.abort().await;
        drop(raw);
        abort
    });
    assert!(matches!(
        received,
        Err(AssociationError::Timeout(Timer::Idle))
    ));
    assert_eq!(abort, Abort::ServiceUser);
    assert_eq!(start.elapsed(), AssociationOptions::DEFAULT_IDLE_TIMEOUT);
}

// Covers: REQ-NET-0006
// The notes of #557: empty fragments give no parts, and do not keep an association alive.
#[tokio::test(start_paused = true)]
async fn empty_fragments_do_not_keep_an_association_alive() {
    let (mut raw, mut scu) = raw_acceptor().await;
    let start = Instant::now();
    let (received, ()) = tokio::join!(scu.receive(), async move {
        // An empty command fragment, not the last one, every 10 seconds.
        let empty = Pdu::PData(PData {
            pdvs: vec![RawPdv {
                context_id: 1,
                data: &[0x01],
            }],
        });
        let abort = loop {
            raw.send(&empty).await;
            if let Ok(abort) = tokio::time::timeout(Duration::from_secs(10), raw.next()).await {
                break abort.expect("an abort");
            }
        };
        assert_eq!(decoded(&abort), Pdu::Abort(Abort::ServiceUser));
        assert_eq!(start.elapsed(), Duration::from_mins(1));
        drop(raw);
    });
    assert!(matches!(
        received,
        Err(AssociationError::Timeout(Timer::Idle))
    ));
    assert_eq!(start.elapsed(), Duration::from_mins(1));

    // Messages do.
    let (mut raw, mut scu) = raw_acceptor().await;
    let start = Instant::now();
    let echo = echo(1).to_set().unwrap();
    for _ in 0..3 {
        let (received, ()) = tokio::join!(scu.receive(), async {
            tokio::time::sleep(Duration::from_secs(50)).await;
            raw.message(1, &echo, &[]).await;
        });
        assert!(matches!(command_of(received), (1, Command::CEchoRq(_))));
    }
    assert_eq!(start.elapsed(), Duration::from_secs(150));
}

// Covers: REQ-NET-0006
// #723: a side busy with an operation waits for the peer's next message beyond the idle
// timeout; the next ordinary receive is bounded by it again.
#[tokio::test(start_paused = true)]
async fn a_busy_receive_outlasts_the_idle_timeout() {
    let (mut raw, mut scu) = raw_acceptor().await;
    let start = Instant::now();
    let echo = echo(1).to_set().unwrap();
    let (received, ()) = tokio::join!(scu.receive_while_busy(), async {
        tokio::time::sleep(Duration::from_mins(5)).await;
        raw.message(1, &echo, &[]).await;
    });
    assert!(matches!(command_of(received), (1, Command::CEchoRq(_))));
    assert_eq!(start.elapsed(), Duration::from_mins(5));

    let start = Instant::now();
    let (received, abort) = tokio::join!(scu.receive(), async {
        let abort = raw.abort().await;
        drop(raw);
        abort
    });
    assert!(matches!(
        received,
        Err(AssociationError::Timeout(Timer::Idle))
    ));
    assert_eq!(abort, Abort::ServiceUser);
    assert_eq!(start.elapsed(), AssociationOptions::DEFAULT_IDLE_TIMEOUT);
}

// Covers: REQ-NET-0006
// #723: the exemption ends with the call, also with a cancelled one.
#[tokio::test(start_paused = true)]
async fn a_cancelled_busy_receive_leaves_no_exemption() {
    let (mut raw, mut scu) = raw_acceptor().await;
    let cut = tokio::time::timeout(Duration::from_mins(5), scu.receive_while_busy()).await;
    assert!(cut.is_err());

    let start = Instant::now();
    let (received, abort) = tokio::join!(scu.receive(), async {
        let abort = raw.abort().await;
        drop(raw);
        abort
    });
    assert!(matches!(
        received,
        Err(AssociationError::Timeout(Timer::Idle))
    ));
    assert_eq!(abort, Abort::ServiceUser);
    assert_eq!(start.elapsed(), AssociationOptions::DEFAULT_IDLE_TIMEOUT);
}

// Covers: REQ-NET-0006
// #723: the data set of a message a busy receive gives is read under the idle timeout.
#[tokio::test(start_paused = true)]
async fn the_data_set_after_a_busy_receive_is_read_under_the_idle_timeout() {
    let (mut raw, mut scu) = raw_acceptor().await;
    // The command set of a C-STORE-RQ, and none of its data set.
    let mut fragmenter = Fragmenter::new(NonZeroU32::new(16 * 1024)).unwrap();
    let mut bytes = Vec::new();
    fragmenter
        .start(3, &store(1).to_set().unwrap(), &mut bytes)
        .unwrap();
    raw.stream.write_all(&bytes).await.unwrap();
    let Ok(Received::Message(mut message)) = scu.receive_while_busy().await else {
        panic!("no message");
    };
    let start = Instant::now();
    let mut data = message.data.take().unwrap();
    let (read, abort) = tokio::join!(
        async {
            let mut read = Vec::new();
            data.read_to_end(&mut read).await.map(|_| start.elapsed())
        },
        async {
            let abort = raw.abort().await;
            let at = start.elapsed();
            drop(raw);
            (abort, at)
        }
    );
    assert_eq!(read.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
    assert_eq!(
        abort,
        (Abort::ServiceUser, AssociationOptions::DEFAULT_IDLE_TIMEOUT)
    );
    assert!(matches!(
        scu.receive().await,
        Err(AssociationError::Timeout(Timer::Idle))
    ));
}

// Covers: REQ-NET-0006
// #723: a release during a busy receive is answered as ever.
#[tokio::test(start_paused = true)]
async fn a_release_during_a_busy_receive() {
    let (mut raw, mut scp) = raw_requestor().await;
    let start = Instant::now();
    let (received, ()) = tokio::join!(scp.receive_while_busy(), async {
        tokio::time::sleep(Duration::from_mins(5)).await;
        raw.send(&Pdu::ReleaseRq).await;
        assert_eq!(raw.next_type().await, Some(PduType::ReleaseRp));
        drop(raw);
    });
    assert!(matches!(received, Ok(Received::Released)), "{received:?}");
    assert_eq!(start.elapsed(), Duration::from_mins(5));
}

/// The PDUs of a flood (#629): `count` empty command fragments, not the last ones, of 12 bytes
/// each, which give no parts and do not count as progress against the idle timeout; and a
/// C-ECHO-RQ after them.
async fn flood(raw: &mut Raw, count: usize) {
    let mut bytes = Vec::new();
    let empty = Pdu::PData(PData {
        pdvs: vec![RawPdv {
            context_id: 1,
            data: &[0x01],
        }],
    });
    for _ in 0..count {
        pdu::encode(&empty, &mut bytes).unwrap();
    }
    raw.stream.write_all(&bytes).await.unwrap();
    raw.message(1, &echo(1).to_set().unwrap(), &[]).await;
}

/// A task of the current runtime, which runs only once the task that spawns it yields. It moves
/// the paused clock past the default idle timeout, and the flag says whether it has run.
fn clock_mover() -> (Arc<AtomicBool>, tokio::task::JoinHandle<()>) {
    let ran = Arc::new(AtomicBool::new(false));
    let task = tokio::spawn({
        let ran = Arc::clone(&ran);
        async move {
            ran.store(true, Ordering::SeqCst);
            tokio::time::advance(AssociationOptions::DEFAULT_IDLE_TIMEOUT + Duration::from_secs(1))
                .await;
        }
    });
    (ran, task)
}

// Covers: REQ-NET-0006
// #629: a flood of small PDUs, all of them received already, neither keeps the other tasks of a
// current-thread runtime from running nor the timers of the association from running out.
#[tokio::test(start_paused = true)]
async fn a_flood_of_small_pdus_does_not_hold_up_the_runtime() {
    const FLOOD: usize = if cfg!(miri) { 1_000 } else { 20_000 };
    let (scu, scp) = tokio::io::duplex(1024 * 1024);
    let mut raw = Raw::new(scp);
    let options = options();
    let (requested, ()) = tokio::join!(
        Association::request(scu, request(), &options),
        raw.accept(|_| {})
    );
    let mut scu = requested.unwrap();
    flood(&mut raw, FLOOD).await;

    let (ran, other) = clock_mover();
    // Had the flood been handled in one go, the message after it would have been received, and
    // the other task would not have run before.
    let received = scu.receive().await;
    assert!(ran.load(Ordering::SeqCst), "the other task did not run");
    assert!(
        matches!(received, Err(AssociationError::Timeout(Timer::Idle))),
        "{received:?}"
    );
    other.await.unwrap();
    drop(raw);
}

// Covers: REQ-NET-0006
// #629: the timers are polled before every PDU taken from the receive buffer, not only before
// a read. A large PDU first grows the buffer, so that the whole flood comes in one read.
#[tokio::test(start_paused = true)]
async fn a_flood_in_one_read_does_not_hold_up_the_timers() {
    const FLOOD: usize = if cfg!(miri) { 1_000 } else { 20_000 };
    const LARGE: usize = 512 * 1024;
    let (scu, scp) = tokio::io::duplex(1024 * 1024);
    let mut raw = Raw::new(scp);
    let options = options();
    let (requested, ()) = tokio::join!(
        Association::request(scu, request(), &options),
        raw.accept(|_| {})
    );
    let mut scu = requested.unwrap();

    // A C-STORE-RQ whose data set is one PDU of half a megabyte, within the Maximum Length the
    // driver announces (PduLimits::DEFAULT_MAX_DATA_LEN).
    let mut fragmenter = Fragmenter::new(NonZeroU32::new(16 * 1024)).unwrap();
    let mut bytes = Vec::new();
    fragmenter
        .start(3, &store(1).to_set().unwrap(), &mut bytes)
        .unwrap();
    let mut data = vec![0; LARGE + 1];
    data[0] = 0x02; // The last fragment of the data set.
    let large = Pdu::PData(PData {
        pdvs: vec![RawPdv {
            context_id: 3,
            data: &data,
        }],
    });
    pdu::encode(&large, &mut bytes).unwrap();
    raw.stream.write_all(&bytes).await.unwrap();
    let Ok(Received::Message(mut message)) = scu.receive().await else {
        panic!("no message");
    };
    let mut read = Vec::new();
    message
        .data
        .as_mut()
        .unwrap()
        .read_to_end(&mut read)
        .await
        .unwrap();
    assert_eq!(read.len(), LARGE);
    drop(message);

    // The flood and the message after it, all of them in the buffer after one read.
    flood(&mut raw, FLOOD).await;
    let (ran, other) = clock_mover();
    let received = scu.receive().await;
    assert!(ran.load(Ordering::SeqCst), "the other task did not run");
    assert!(
        matches!(received, Err(AssociationError::Timeout(Timer::Idle))),
        "{received:?}"
    );
    other.await.unwrap();
    drop(raw);
}

// Covers: REQ-NET-0006
// A send that a peer does not take counts as waiting for it.
#[tokio::test(start_paused = true)]
async fn the_idle_timeout_of_a_peer_that_does_not_read() {
    let (raw, mut scu) = raw_acceptor().await;
    let start = Instant::now();
    let data_set = vec![0; 4 * 1024 * 1024];
    let error = scu
        .send(3, &store(1), Some(&data_set[..]))
        .await
        .unwrap_err();
    assert!(
        matches!(error, AssociationError::Timeout(Timer::Idle)),
        "{error}"
    );
    // Then the ARTIM timer for the abort, which the peer does not read either.
    assert_eq!(
        start.elapsed(),
        AssociationOptions::DEFAULT_IDLE_TIMEOUT + AssociationOptions::DEFAULT_ARTIM_TIMEOUT
    );
    drop(raw);
}

// Covers: REQ-NET-0006
// D5: a message cut off by a cancelled call is followed by an abort, and by nothing else.
#[tokio::test(start_paused = true)]
async fn a_cancelled_send_breaks_the_association() {
    let (mut raw, mut scu) = raw_acceptor().await;
    let data_set = vec![0x11; 1024 * 1024];
    // The peer does not read: the send is stuck after 64 KiB, and given up.
    let cut = tokio::time::timeout(
        Duration::from_secs(1),
        scu.send(3, &store(1), Some(&data_set[..])),
    )
    .await;
    assert!(cut.is_err());

    let echo = echo(2);
    let (next, pdus) = tokio::join!(scu.send(1, &echo, NO_DATA), async {
        let mut pdus = Vec::new();
        while let Some(bytes) = raw.next().await {
            pdus.push(bytes);
        }
        pdus
    });
    assert!(matches!(next, Err(AssociationError::Broken)));
    let (last, data) = pdus.split_last().unwrap();
    assert_eq!(decoded(last), Pdu::Abort(Abort::ServiceUser));
    // The command set and the fragments of the data set up to the cut, none of them the last.
    let headers: Vec<u8> = data
        .iter()
        .map(|bytes| match decoded(bytes) {
            Pdu::PData(data) => data.pdvs[0].data[0],
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(headers[0], 0x03);
    assert!(headers.len() > 1 && headers[1..].iter().all(|&header| header == 0x00));
    assert!(matches!(scu.receive().await, Err(AssociationError::Ended)));
}

/// A connection whose writes can be held back.
struct Gate {
    stream: DuplexStream,
    closed: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl AsyncRead for Gate {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Gate {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.closed.load(Ordering::SeqCst) {
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            return Poll::Pending;
        }
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

// Covers: REQ-NET-0006
// A call cancelled before a byte of its message went out leaves the association as it was.
#[tokio::test(start_paused = true)]
async fn a_send_cancelled_before_it_began_is_harmless() {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let closed = Arc::new(AtomicBool::new(false));
    let waker = Arc::new(Mutex::new(None::<Waker>));
    let gate = Gate {
        stream: scu,
        closed: Arc::clone(&closed),
        waker: Arc::clone(&waker),
    };
    let options = options();
    let acceptor = acceptor();
    let (requested, accepted) = tokio::join!(
        Association::request(gate, request(), &options),
        Association::accept(scp, &acceptor, &options),
    );
    let (mut scu, mut scp) = (requested.unwrap(), accepted.unwrap());

    closed.store(true, Ordering::SeqCst);
    let cut = tokio::time::timeout(Duration::from_secs(1), scu.send(1, &echo(1), NO_DATA)).await;
    assert!(cut.is_err());
    closed.store(false, Ordering::SeqCst);
    if let Some(waker) = waker.lock().unwrap().take() {
        waker.wake();
    }

    scu.send(1, &echo(2), NO_DATA).await.unwrap();
    let (_, Command::CEchoRq(request)) = command_of(scp.receive().await) else {
        panic!("not an echo");
    };
    assert_eq!(request.message_id, 2);
}

// Covers: REQ-NET-0006
// `receive` is cancel-safe: a C-CANCEL can be sent while it waits.
#[tokio::test(start_paused = true)]
async fn a_cancelled_receive_loses_nothing() {
    let (mut raw, mut scu) = raw_acceptor().await;
    let waited = tokio::select! {
        received = scu.receive() => panic!("{:?}", received.map(|_| ())),
        () = tokio::time::sleep(Duration::from_secs(1)) => true,
    };
    assert!(waited);
    scu.send(1, &dcmkit::net::dimse::CCancelRq::new(1).into(), NO_DATA)
        .await
        .unwrap();
    assert_eq!(raw.next_type().await, Some(PduType::PData));
    // Half a message arrives, the call is cancelled, the rest arrives.
    let response = CEchoRsp::answering(&CEchoRq::new(1, uid(uids::VERIFICATION)), Status::SUCCESS);
    let set = Command::from(response).to_set().unwrap();
    let mut bytes = Vec::new();
    let mut fragmenter = Fragmenter::new(NonZeroU32::new(16)).unwrap();
    fragmenter.start(1, &set, &mut bytes).unwrap();
    let (first, rest) = bytes.split_at(bytes.len() / 2);
    raw.stream.write_all(first).await.unwrap();
    let cut = tokio::time::timeout(Duration::from_secs(1), scu.receive()).await;
    assert!(cut.is_err());
    raw.stream.write_all(rest).await.unwrap();
    assert!(matches!(
        command_of(scu.receive().await),
        (1, Command::CEchoRsp(_))
    ));
}

// Covers: REQ-NET-0006
// PS3.7 Annex D.3.3.3: the requestor aborts an acceptance with a window it did not offer.
#[tokio::test]
async fn an_answer_to_what_was_not_offered_is_aborted() {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scp);
    let options = options();
    let window = AsynchronousOperations {
        invoked: 2,
        performed: 2,
    };
    let (requested, abort) = tokio::join!(Association::request(scu, request(), &options), async {
        raw.accept(|accept| accept.user_information.asynchronous_operations = Some(window))
            .await;
        let abort = raw.abort().await;
        drop(raw);
        abort
    });
    let Err(AssociateError::Agreement(error)) = requested else {
        panic!("{requested:?}");
    };
    assert_eq!(
        error,
        AgreementError::AsynchronousOperations {
            offered: None,
            allowed: window
        }
    );
    assert_eq!(
        abort,
        Abort::ServiceProvider(AbortReason::InvalidPduParameterValue)
    );
}

// Covers: REQ-NET-0006
// D2: announcing no Maximum Length would leave what is received unbounded.
#[tokio::test]
async fn no_maximum_length_is_refused() {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let options = options();
    let mut unbounded = request();
    unbounded.user_information.maximum_length = None;
    let requested = Association::request(scu, unbounded, &options).await;
    assert!(matches!(requested, Err(AssociateError::NoMaximumLength)));
    // Nothing was sent.
    let mut raw = Raw::new(scp);
    assert_eq!(raw.next().await, None);

    // An acceptor's answer: the association is aborted.
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let (requested, accepted) =
        tokio::join!(Association::request(scu, request(), &options), async {
            let incoming = Incoming::receive(scp, &options).await?;
            let Answer::Accept(mut accept) = acceptor().answer(incoming.request()) else {
                panic!("rejected");
            };
            accept.user_information.maximum_length = None;
            incoming.accept(accept).await
        });
    assert!(matches!(accepted, Err(AssociateError::NoMaximumLength)));
    assert!(matches!(
        requested,
        Err(AssociateError::Aborted(Abort::ServiceUser))
    ));
}

/// The command set of the next message `raw` receives in context 1, put together from its PDUs.
async fn next_command_set(raw: &mut Raw) -> CommandSet {
    let mut reassembler = Reassembler::new([1]);
    loop {
        let bytes = raw.next().await.expect("a PDU");
        let Pdu::PData(pdu) = decoded(&bytes) else {
            panic!("a P-DATA-TF PDU");
        };
        for part in reassembler.receive(&pdu).unwrap() {
            if let Part::Command { set, .. } = part {
                return set;
            }
        }
    }
}

// Covers: REQ-NET-0004
// The buffer `send` encodes command sets into, and keeps: a command that cannot be sent leaves
// nothing in it, one too long to be kept is sent whole, and the next is sent as it is.
#[tokio::test]
async fn the_command_buffer_of_send_holds_nothing_stale() {
    let (mut raw, mut scu) = raw_acceptor().await;
    // Pending, without the Identifier that belongs to it (PS3.7 §9.1.2.1.6).
    let find = CFindRq::new(1, uid(uids::VERIFICATION), Priority::Medium);
    let mut pending = CFindRsp::answering(&find, Status::from_code(0xFF00));
    pending.has_identifier = false;
    let refused = scu.send(1, &pending.into(), NO_DATA).await;
    assert!(
        matches!(
            refused,
            Err(AssociationError::Command(
                CommandEncodeError::MissingIdentifier { .. }
            ))
        ),
        "{refused:?}"
    );

    // Offending Elements beyond 4 KiB of command set.
    let store = CStoreRq::new(
        2,
        uid(uids::CT_IMAGE_STORAGE),
        uid("1.2.3.4"),
        Priority::Medium,
    );
    let mut failure = CStoreRsp::answering(&store, Status::PROCESSING_FAILURE);
    failure.detail = StatusDetail::new()
        .with_offending_elements(entries().iter().take(1100).map(|entry| entry.tag));
    let failure = Command::from(failure);
    let long = failure.to_set().unwrap();
    assert!(long.as_bytes().len() > 4 * 1024);
    // Two short ones after it: the second is encoded into the buffer the first has left.
    let (first, second) = (echo(3), echo(4));
    for command in [&failure, &first, &second] {
        scu.send(1, command, NO_DATA).await.unwrap();
    }

    // The first message the peer receives is the long one: nothing of the refused one went out.
    assert_eq!(next_command_set(&mut raw).await, long);
    assert_eq!(next_command_set(&mut raw).await, first.to_set().unwrap());
    assert_eq!(next_command_set(&mut raw).await, second.to_set().unwrap());
}

// Covers: REQ-NET-0006
// PS3.8 §9.3.1, and AA-8 of PS3.8 Table 9-10: bytes that are no PDU are answered with an abort.
#[tokio::test]
async fn a_peer_that_breaks_the_protocol_is_aborted() {
    let (mut raw, mut scu) = raw_acceptor().await;
    raw.stream
        .write_all(&[0x09, 0, 0, 0, 0, 4, 0, 0, 0, 0])
        .await
        .unwrap();
    let (received, abort) = tokio::join!(scu.receive(), async {
        let abort = raw.abort().await;
        drop(raw);
        abort
    });
    let Err(AssociationError::Protocol(ProtocolError::Pdu(error))) = received else {
        panic!("{:?}", received.map(|_| ()));
    };
    assert_eq!(error, PduError::UnrecognizedType { code: 9 });
    assert_eq!(abort, Abort::ServiceProvider(AbortReason::UnrecognizedPdu));
}

// Covers: REQ-NET-0005
// PS3.8 Annex E.1: a fragment after the end of a message in the same PDU is a fault, and nothing
// of that PDU is given, not even the whole message before the fault.
#[tokio::test]
async fn nothing_of_a_pdu_with_a_faulty_fragment_is_received() {
    let (mut raw, mut scu) = raw_acceptor().await;
    // The whole command set of a C-ECHO-RQ, its last fragment.
    let mut fragment = vec![0x03];
    fragment.extend_from_slice(echo(1).to_set().unwrap().as_bytes());
    let pdv = RawPdv {
        context_id: 1,
        data: &fragment,
    };
    raw.send(&Pdu::PData(PData {
        pdvs: vec![pdv, pdv],
    }))
    .await;
    // The receive itself waits for the abort to go out: bounded, so that a message it were given
    // instead fails the test rather than leaving it waiting.
    let (received, abort) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(5), scu.receive()),
        async {
            let abort = tokio::time::timeout(Duration::from_secs(5), raw.abort()).await;
            drop(raw);
            abort
        }
    );
    let abort = abort.expect("an abort");
    let received = received.expect("no message");
    let Err(AssociationError::Protocol(ProtocolError::Pdv(error))) = received else {
        panic!("{:?}", received.map(|_| ()));
    };
    let offset = 6 + 4 + 1 + fragment.len() as u64;
    assert_eq!(error, PdvError::AfterEnd { offset });
    assert_eq!(abort, Abort::ServiceProvider(error.abort_reason()));
}

// Covers: REQ-NET-0006
// AR-2 of PS3.8 Table 9-10: a release in the middle of a message is answered, and cuts it off,
// as the requestor of the release sends nothing more but an abort (PS3.8 §7.2).
#[tokio::test]
async fn a_release_in_the_middle_of_a_message() {
    let (mut raw, mut scu) = raw_acceptor().await;
    let store = store(1).to_set().unwrap();
    let mut bytes = Vec::new();
    let mut fragmenter = Fragmenter::new(None).unwrap();
    fragmenter.start(3, &store, &mut bytes).unwrap();
    let mut piece = &[0x11; 100][..];
    while fragmenter.data(&mut piece, &mut bytes).unwrap() {}
    raw.stream.write_all(&bytes).await.unwrap();
    raw.send(&Pdu::ReleaseRq).await;
    let (received, answer) = tokio::join!(
        async {
            let Ok(Received::Message(mut message)) = scu.receive().await else {
                panic!("no message");
            };
            let read = message
                .data
                .as_mut()
                .unwrap()
                .read_to_end(&mut Vec::new())
                .await;
            assert_eq!(read.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
            drop(message);
            scu.receive()
                .await
                .map(|received| matches!(received, Received::Released))
        },
        async {
            let answer = raw.next_type().await;
            drop(raw);
            answer
        }
    );
    assert!(received.unwrap());
    assert_eq!(answer, Some(PduType::ReleaseRp));

    // Half a command set is dropped.
    let (mut raw, mut scu) = raw_acceptor().await;
    let mut bytes = Vec::new();
    Fragmenter::new(NonZeroU32::new(16))
        .unwrap()
        .start(3, &store, &mut bytes)
        .unwrap();
    // The first PDU, a fragment that is not the last one.
    let first = 6 + u32::from_be_bytes(bytes[2..6].try_into().unwrap()) as usize;
    assert!(first < bytes.len());
    raw.stream.write_all(&bytes[..first]).await.unwrap();
    raw.send(&Pdu::ReleaseRq).await;
    let (received, answer) = tokio::join!(scu.receive(), async {
        let answer = raw.next_type().await;
        drop(raw);
        answer
    });
    assert!(matches!(received, Ok(Received::Released)));
    assert_eq!(answer, Some(PduType::ReleaseRp));
}

// Covers: REQ-NET-0006
// The peer closes the connection without a word.
#[tokio::test]
async fn a_lost_connection() {
    let (raw, mut scu) = raw_acceptor().await;
    drop(raw);
    assert!(matches!(scu.receive().await, Err(AssociationError::Closed)));
}

// Covers: REQ-NET-0006
// The answer to a message with a data set, the whole way back.
#[tokio::test]
async fn a_store_and_its_response() {
    let (mut scu, mut scp) = pair().await;
    let data_set = vec![0x24; 10_000];
    let store = store(9);
    let (sent, ()) = tokio::join!(scu.send(3, &store, Some(&data_set[..])), async {
        let Received::Message(message) = scp.receive().await.unwrap() else {
            panic!("no message");
        };
        // The data set borrows the association; the rest does not.
        let Message {
            context_id,
            command,
            data,
            ..
        } = message;
        let Ok(Command::CStoreRq(request)) = command else {
            panic!("no store");
        };
        let mut data = data.unwrap();
        let mut sink = tokio::io::sink();
        assert_eq!(tokio::io::copy(&mut data, &mut sink).await.unwrap(), 10_000);
        let response = CStoreRsp::answering(&request, Status::SUCCESS);
        scp.send(context_id, &response.into(), NO_DATA)
            .await
            .unwrap();
    });
    sent.unwrap();
    let (_, Command::CStoreRsp(response)) = command_of(scu.receive().await) else {
        panic!("no response");
    };
    assert_eq!(response.message_id_being_responded_to, 9);
}

// Covers: REQ-NET-0006
// ADR 0007: the futures can be spawned on a multi-threaded runtime.
#[test]
fn the_futures_are_send() {
    fn send<T: Send>(_: T) {}
    fn returns_send<A, F: Fn(A) -> T, T: Send>(_: F) {}
    async fn calls(mut association: Association<DuplexStream>) {
        let _ = association.receive().await;
        let _ = association.send(1, &echo(1), NO_DATA).await;
        let _ = association.release().await;
    }
    async fn answer(incoming: Incoming<DuplexStream>) {
        let _ = incoming.answer(&acceptor()).await;
    }

    let options = options();
    let (scu, scp) = tokio::io::duplex(1);
    send(Association::request(scu, request(), &options));
    send(Incoming::receive(scp, &options));
    returns_send(calls);
    returns_send(answer);
}

// Covers: REQ-NET-0006
// Over TCP, on the loopback interface.
#[tokio::test]
async fn an_association_over_tcp() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let scp = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut association = Association::accept(stream, &acceptor(), &options()).await?;
        assert!(matches!(
            command_of(association.receive().await),
            (1, Command::CEchoRq(_))
        ));
        assert!(matches!(
            association.receive().await,
            Ok(Received::Released)
        ));
        Ok::<_, AssociateError>(())
    });
    let mut association = Association::connect(address, request(), &options())
        .await
        .unwrap();
    association.send(1, &echo(1), NO_DATA).await.unwrap();
    association.release().await.unwrap();
    scp.await.unwrap().unwrap();
}

// Covers: REQ-NET-0006
// A TCP connection that cannot be opened is told apart from an association that fails once
// connected: here a port on the loopback interface nobody listens on any more refuses it.
#[tokio::test]
async fn a_refused_connection_is_a_connect_error() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let connected = Association::connect(address, request(), &options()).await;
    let Err(AssociateError::Connect(error)) = connected else {
        panic!("{connected:?}");
    };
    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused, "{error}");
}

// Covers: REQ-NET-0006
// A connection that is open and closed by the peer before it answers is no connect error.
#[tokio::test]
async fn a_connection_closed_during_negotiation_is_no_connect_error() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let scp = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        drop(stream);
    });
    let connected = Association::connect(address, request(), &options()).await;
    scp.await.unwrap();
    assert!(
        matches!(
            connected,
            Err(AssociateError::Closed | AssociateError::Io(_))
        ),
        "{connected:?}"
    );
}

// Covers: REQ-NET-0006
// Options that leave no room for a fragment open no connection: one made would be waiting at the
// listener by the time `connect` returns.
#[tokio::test]
async fn options_that_cannot_send_anything_open_no_connection() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let options = options().with_max_pdu_len(7);
    let connected = Association::connect(address, request(), &options).await;
    assert!(
        matches!(connected, Err(AssociateError::Fragment(_))),
        "{connected:?}"
    );
    let waiting = listener.accept().map(drop).map_err(|error| error.kind());
    assert_eq!(waiting, Err(io::ErrorKind::WouldBlock));
}

// Covers: REQ-NET-0006
// Options that leave no room for a fragment are refused before anything is sent or read.
#[tokio::test]
async fn options_that_cannot_send_anything() {
    let options = options().with_max_pdu_len(7);
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let requested = Association::request(scu, request(), &options).await;
    assert!(matches!(
        requested,
        Err(AssociateError::Fragment(FragmentError::MaximumTooShort {
            maximum: 7
        }))
    ));
    let mut raw = Raw::new(scp);
    assert_eq!(raw.next().await, None);

    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let received = Incoming::receive(scp, &options).await;
    assert!(matches!(
        received,
        Err(AssociateError::Fragment(FragmentError::MaximumTooShort {
            maximum: 7
        }))
    ));
    let mut raw = Raw::new(scu);
    assert_eq!(raw.next().await, None);
}

/// An item of a type the standard does not define, empty: the least an item can be.
fn empty_item() -> RawItem {
    RawItem {
        item_type: 0xEE,
        value: Vec::new(),
    }
}

/// The items and sub-items of the associate PDU `bytes`, as
/// [`PduLimits::max_associate_items`] counts them: the least limit it is decoded under.
fn item_count(bytes: &[u8]) -> u32 {
    (1..=u32::MAX)
        .find(|&max| pdu::decode(bytes, &PduLimits::new().with_max_associate_items(max)).is_ok())
        .unwrap()
}

/// The PDU of `request()`, with empty items added to have `count` items and sub-items in all.
fn request_with_items(count: u32) -> AssociateRq {
    let mut pdu = request().to_pdu().unwrap();
    let mut bytes = Vec::new();
    pdu::encode(&Pdu::AssociateRq(pdu.clone()), &mut bytes).unwrap();
    let base = item_count(&bytes);
    pdu.items.extend((base..count).map(|_| empty_item()));
    pdu
}

/// What becomes of `pdu`, sent by a raw requestor to an acceptor with `options`: the result of
/// the acceptor, and the bytes of the PDU that answers.
async fn answer_to(
    pdu: AssociateRq,
    options: &AssociationOptions,
) -> (Result<Association<DuplexStream>, AssociateError>, Vec<u8>) {
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scu);
    let acceptor = acceptor();
    tokio::join!(Association::accept(scp, &acceptor, options), async move {
        raw.send(&Pdu::AssociateRq(pdu)).await;
        let answer = raw.next().await.expect("an answer");
        // Closed, so that an acceptor that aborts need not wait for the ARTIM timer.
        if decoded(&answer).pdu_type() == PduType::Abort {
            drop(raw);
        }
        answer
    })
}

// Covers: REQ-NET-0001
// #632: a request with more items and sub-items than the acceptor allows is aborted, as one
// longer than it allows is (AA-1 of PS3.8 Table 9-10); one with as many as it allows is accepted.
#[tokio::test]
async fn a_request_over_the_item_limit_is_aborted() {
    const LIMIT: u32 = 64;
    let limited = options().with_max_associate_items(LIMIT);
    let (accepted, answer) = answer_to(request_with_items(LIMIT), &limited).await;
    assert!(accepted.is_ok(), "{:?}", accepted.map(|_| ()));
    assert_eq!(decoded(&answer).pdu_type(), PduType::AssociateAc);

    let over = request_with_items(LIMIT + 1);
    let mut bytes = Vec::new();
    pdu::encode(&Pdu::AssociateRq(over.clone()), &mut bytes).unwrap();
    assert_eq!(item_count(&bytes), LIMIT + 1);
    let (refused, answer) = answer_to(over.clone(), &limited).await;
    let Err(AssociateError::Protocol(ProtocolError::Pdu(error))) = refused else {
        panic!("{:?}", refused.map(|_| ()));
    };
    assert!(
        matches!(
            error,
            PduError::TooManyItems {
                pdu_type: PduType::AssociateRq,
                max: LIMIT,
                ..
            }
        ),
        "{error:?}"
    );
    // The same answer as to a request one byte too long.
    let length = u32::try_from(bytes.len() - 6).unwrap();
    let (too_long, same) = answer_to(over, &options().with_max_associate_len(length - 1)).await;
    assert!(matches!(
        too_long,
        Err(AssociateError::Protocol(ProtocolError::Pdu(
            PduError::TooLong { .. }
        )))
    ));
    assert_eq!(decoded(&answer).pdu_type(), PduType::Abort);
    assert_eq!(answer, same);
}

// Covers: REQ-NET-0001
// #632: the requestor bounds the acceptance as the acceptor bounds the request.
#[tokio::test]
async fn an_acceptance_over_the_item_limit_is_aborted() {
    const LIMIT: u32 = 64;
    let options = options().with_max_associate_items(LIMIT);
    let (scu, scp) = tokio::io::duplex(64 * 1024);
    let mut raw = Raw::new(scp);
    let (requested, abort) =
        tokio::join!(Association::request(scu, request(), &options), async move {
            raw.accept(|accept| {
                accept.unknown.extend((0..LIMIT).map(|_| empty_item()));
            })
            .await;
            let abort = raw.abort().await;
            drop(raw);
            abort
        });
    let Err(AssociateError::Protocol(ProtocolError::Pdu(error))) = requested else {
        panic!("{:?}", requested.map(|_| ()));
    };
    assert!(
        matches!(
            error,
            PduError::TooManyItems {
                pdu_type: PduType::AssociateAc,
                max: LIMIT,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        abort,
        Abort::ServiceProvider(AbortReason::InvalidPduParameterValue)
    );
}
