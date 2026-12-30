//! Waiting for work on a blocking thread while the peer waits for this side.

use crate::net::association::{Association, AssociationError, Received};
use crate::net::dimse::CEchoRq;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::task::JoinHandle;

/// No presentation context has it: their IDs are odd (PS3.8 §9.3.2.2).
const NO_CONTEXT: u8 = 0;

/// Waits for `work`, and tells whether `association` is still there once it is done: not where the peer
/// has released or aborted it or closed the connection, or it failed.
///
/// Meanwhile the association is listened to, so that a release is answered and the end is noticed
/// before anything is sent. The wait is no idle time. A message is dropped: the peer has nothing to
/// answer, so none is the response to a request, and the next one is answered in step.
///
/// Cancelled, it loses nothing of the association, and `work` runs on.
pub(in crate::services::storage) async fn while_listening<S, T>(
    association: &mut Association<S>,
    mut work: JoinHandle<T>,
) -> (Result<T, tokio::task::JoinError>, bool)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Whichever is polled first is chosen by chance: a peer that sends without end takes the budget the
    // runtime gives the task, and would keep `work` from being seen if it always came first.
    let done = tokio::select! {
        () = ended(association) => None,
        done = &mut work => Some(done),
    };
    let Some(done) = done else {
        return (work.await, false);
    };
    // What has come since: the runtime looks at its sockets before a task that yields goes on.
    tokio::task::yield_now().await;
    let over = tokio::select! {
        biased;
        () = ended(association) => true,
        () = std::future::ready(()) => false,
    };
    (done, !over && is_open(association).await)
}

/// Waits for the end of `association`, dropping the messages that come.
async fn ended<S: AsyncRead + AsyncWrite + Unpin>(association: &mut Association<S>) {
    while let Ok(Received::Message(_)) = association.receive_while_busy().await {}
}

/// Whether a message can be sent on `association`, without sending one. A release or an abort that has
/// been read, and whose connection is not closed yet, is seen to its end first.
async fn is_open<S: AsyncRead + AsyncWrite + Unpin>(association: &mut Association<S>) -> bool {
    // `send` says that there is no such context only while there is an association, and before
    // anything goes out.
    let verification = crate::services::standard_uid(crate::dictionary::uids::VERIFICATION);
    let never_sent = CEchoRq::new(1, verification).into();
    let refused = association
        .send(NO_CONTEXT, &never_sent, None::<&[u8]>)
        .await;
    matches!(refused, Err(AssociationError::ContextNotAccepted { .. }))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::DuplexStream;

    use super::*;
    use crate::core::Uid;
    use crate::dictionary::uids;
    use crate::net::association::{AssociationOptions, Incoming};
    use crate::net::dimse::{CEchoRsp, Command, Status};
    use crate::net::negotiation::{Acceptor, AssociationRequest, ProposedContext};
    use crate::parser::Implementation;
    use crate::services::standard_uid;

    type Ends = (Association<DuplexStream>, Association<DuplexStream>);

    fn verification() -> Uid {
        standard_uid(uids::VERIFICATION)
    }

    /// Both ends of an association over a connection in memory, the first this side's.
    async fn associated() -> Ends {
        let implicit = standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
        let identity = Implementation::new("1.2.3", "ACME_1").expect("an identity");
        let contexts = ProposedContext::numbered([(verification(), [implicit])]);
        let request = AssociationRequest::new(
            "SCP".parse().expect("a title"),
            "SCU".parse().expect("a title"),
            identity,
            contexts.expect("contexts"),
        );
        let acceptor = Acceptor::new(identity).with_abstract_syntax(verification(), [implicit]);
        let (ours, theirs) = tokio::io::duplex(64 * 1024);
        let options = AssociationOptions::new();
        let (ours, theirs) = tokio::join!(Association::request(ours, request, &options), async {
            let incoming = Incoming::receive(theirs, &options)
                .await
                .expect("a request");
            incoming.answer(&acceptor).await
        });
        (ours.expect("requested"), theirs.expect("accepted"))
    }

    async fn is_open_after<T: Send + 'static>(
        association: &mut Association<DuplexStream>,
        work: impl Future<Output = T> + Send + 'static,
    ) -> bool {
        let (done, is_open) = while_listening(association, tokio::spawn(work)).await;
        assert!(done.is_ok());
        is_open
    }

    /// A C-ECHO of `ours` is answered, and that answer is the next message.
    async fn in_step((ours, theirs): &mut Ends) {
        let request = CEchoRq::new(7, verification());
        ours.send(1, &request.clone().into(), None::<&[u8]>)
            .await
            .expect("sent");
        let Ok(Received::Message(_)) = theirs.receive().await else {
            panic!("no request");
        };
        let response = CEchoRsp::answering(&request, Status::SUCCESS).into();
        theirs
            .send(1, &response, None::<&[u8]>)
            .await
            .expect("sent");
        let Ok(Received::Message(message)) = ours.receive().await else {
            panic!("no response");
        };
        assert!(
            matches!(&message.command, Ok(Command::CEchoRsp(rsp)) if rsp.message_id_being_responded_to == 7),
            "{:?}",
            message.command
        );
    }

    // Covers: REQ-SVC-0008
    #[tokio::test(start_paused = true)]
    async fn a_long_wait_is_no_idle_time() {
        let mut ends = associated().await;
        // Far longer than any idle timeout.
        let hours = tokio::time::sleep(Duration::from_hours(5));
        assert!(is_open_after(&mut ends.0, hours).await);
        in_step(&mut ends).await;
    }

    // Covers: REQ-SVC-0008
    #[tokio::test]
    async fn a_message_of_the_peer_meanwhile_is_no_response_to_what_follows() {
        let mut ends = associated().await;
        let stray = CEchoRsp::answering(&CEchoRq::new(3, verification()), Status::SUCCESS);
        for _ in 0..3 {
            let sent = ends.1.send(1, &stray.clone().into(), None::<&[u8]>).await;
            sent.expect("sent");
        }
        assert!(is_open_after(&mut ends.0, std::future::ready(())).await);
        in_step(&mut ends).await;
    }

    // Covers: REQ-SVC-0008
    /// Whichever is seen first, the end of the work or that of the association.
    #[tokio::test]
    async fn the_end_of_the_association_is_noticed_before_anything_is_sent() {
        for _ in 0..if cfg!(miri) { 2 } else { 20 } {
            // Closed without a word.
            let (mut ours, theirs) = associated().await;
            drop(theirs);
            assert!(!is_open_after(&mut ours, std::future::ready(())).await);

            // Aborted.
            let (mut ours, mut theirs) = associated().await;
            let aborting = tokio::spawn(async move { theirs.abort_in_place().await });
            tokio::task::yield_now().await;
            assert!(!is_open_after(&mut ours, std::future::ready(())).await);
            drop(ours);
            aborting.await.expect("no panic").expect("aborted");

            // Released, and answered while the work goes on.
            let (mut ours, theirs) = associated().await;
            let released = async move { theirs.release().await.expect("answered") };
            assert!(!is_open_after(&mut ours, released).await);
        }
    }

    // Covers: REQ-SVC-0008
    #[tokio::test]
    async fn work_that_panics_is_told_from_the_end_of_the_association() {
        let (mut ours, _theirs) = associated().await;
        let work = tokio::spawn(async { panic!("a codec at fault") });
        let (done, is_open) = while_listening::<_, ()>(&mut ours, work).await;
        assert!(done.expect_err("a panic").is_panic());
        assert!(is_open);
    }
}
