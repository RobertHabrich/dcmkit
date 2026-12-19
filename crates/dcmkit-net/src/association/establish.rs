//! Establishing an association, on either side of it (PS3.8 §7.1, PS3.8 Table 9-6).

use std::future::poll_fn;
use std::io;
use std::num::NonZeroU32;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, ToSocketAddrs};

use super::link::{Associate, Link, Outcome};
use super::{AssociateError, Association, AssociationOptions, ProtocolError, Timer};
use crate::negotiation::{
    Acceptor, AgreedContext, Answer, AssociationAccept, AssociationRequest, Reply,
};
use crate::pdu::{self, AbortReason, AssociateRj, AssociateRq, Pdu, PduLimits};
use crate::pdv::{Fragmenter, Reassembler};
use crate::state::Event;

/// An association a peer has requested, which waits for the answer: the acceptor's side between
/// the A-ASSOCIATE-RQ PDU and the answer to it (PS3.8 State Sta3).
///
/// [`request`](Self::request) is what the peer asks for. The answer is [`accept`](Self::accept)
/// or [`reject`](Self::reject), or [`answer`](Self::answer) with the policy of an [`Acceptor`].
/// In between, the application may take its time, to look up the peer or to verify its user
/// identity: no timer runs.
///
/// Dropping it closes the connection without an answer.
#[derive(Debug)]
pub struct Incoming<S> {
    link: Link<S>,
    request: AssociationRequest,
    /// The PDU of the request, whose bytes 11 to 74 the acceptance repeats; without its items,
    /// which `request` has read, so that they are not held twice while the request is answered.
    pdu: AssociateRq,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Incoming<S> {
    /// Waits on `stream`, a connection a peer has opened, for its A-ASSOCIATE-RQ PDU, at most
    /// for [`artim_timeout`](AssociationOptions::artim_timeout) (PS3.8 §9.1.5).
    ///
    /// # Errors
    ///
    /// [`AssociateError::Fragment`], before anything is read, if the options leave no room for a
    /// fragment. Otherwise [`AssociateError`] if no request arrives, or it cannot be understood.
    /// A request that is understood and asks for what DICOM does not have, such as another
    /// protocol version or application context, is rejected by the service-provider, and is a
    /// [`ProtocolError::Negotiation`] here: its
    /// [`reply`](crate::negotiation::NegotiationError::reply) is what was sent. The connection is
    /// closed then.
    pub async fn receive(stream: S, options: &AssociationOptions) -> Result<Self, AssociateError> {
        check_options(options)?;
        // The limit for P-DATA-TF PDUs is ours once we have answered. Before that, none may come.
        let mut link = Link::new(stream, *options, PduLimits::DEFAULT_MAX_DATA_LEN);
        link.handle(Event::TransportRequested, &[])
            .map_err(AssociateError::establishing)?;
        let Some(associate) = poll_fn(|cx| link.poll_associate(cx)).await else {
            return Err(conclude(&mut link).await);
        };
        let Associate::Request(mut pdu) = associate else {
            // `poll_associate` gives only a request in Sta2.
            link.abort();
            return Err(conclude(&mut link).await);
        };
        match AssociationRequest::from_pdu(&pdu) {
            Ok(request) => {
                link.handle(Event::AssociateRqPdu { acceptable: true }, &[])
                    .map_err(AssociateError::establishing)?;
                pdu.items = Vec::new();
                Ok(Self { link, request, pdu })
            }
            Err(error) => {
                let reply = error.reply();
                link.set_outcome(Outcome::Failed(super::AssociationError::Protocol(
                    ProtocolError::Negotiation(error),
                )));
                match reply {
                    Reply::Reject(reject) => {
                        let bytes = encode(&Pdu::AssociateRj(reject))?;
                        // AE-6: the service-provider rejects, without asking the application.
                        link.decide_with(Event::AssociateRqPdu { acceptable: false }, &bytes);
                    }
                    Reply::Abort(reason) => link.decide(Event::InvalidPdu(reason)),
                }
                Err(conclude(&mut link).await)
            }
        }
    }

    /// The request, as the peer has sent it.
    #[must_use]
    pub const fn request(&self) -> &AssociationRequest {
        &self.request
    }

    /// Accepts the association with `answer`, and sends it.
    ///
    /// The answer is checked first as the requestor will check it, with
    /// [`AssociationRequest::accepted_contexts`]. Its Maximum Length is the limit of the PDUs
    /// received from then on.
    ///
    /// # Errors
    ///
    /// [`AssociateError::NoMaximumLength`] if the answer announces no Maximum Length,
    /// [`AssociateError::Agreement`] if it does not answer the request,
    /// [`AssociateError::Negotiation`] or [`AssociateError::Encode`] if it cannot be sent: the
    /// association is aborted then, as the service-user. Otherwise, if the connection fails.
    pub async fn accept(
        mut self,
        answer: AssociationAccept,
    ) -> Result<Association<S>, AssociateError> {
        let checked = match answer.user_information.maximum_length {
            None => Err(AssociateError::NoMaximumLength),
            Some(maximum) => self
                .request
                .accepted_contexts(&answer)
                .map_err(AssociateError::Agreement)
                .and_then(|contexts| {
                    let pdu = answer
                        .to_pdu(&self.pdu)
                        .map_err(AssociateError::Negotiation)?;
                    Ok((maximum, contexts, encode(&Pdu::AssociateAc(pdu))?))
                }),
        };
        let (maximum, contexts, bytes) = match checked {
            Ok(checked) => checked,
            Err(error) => {
                self.link.set_outcome(Outcome::Refused(error));
                self.link.abort();
                return Err(conclude(&mut self.link).await);
            }
        };
        self.link
            .handle(Event::AssociateAccept, &bytes)
            .map_err(AssociateError::establishing)?;
        self.link.limits.max_data_len = maximum.get();
        if let Err(failure) = poll_fn(|cx| self.link.poll_flush_tx(cx)).await {
            self.link.on_failure(failure);
            return Err(conclude(&mut self.link).await);
        }
        let peer_maximum = self.request.user_information.maximum_length;
        Association::established(
            self.link,
            false,
            self.request,
            answer,
            contexts,
            peer_maximum,
        )
        .await
    }

    /// Rejects the association with `rejection`, sends it, and waits for the peer to close the
    /// connection, at most for [`artim_timeout`](AssociationOptions::artim_timeout).
    ///
    /// # Errors
    ///
    /// [`AssociateError`] if the connection fails before the rejection is sent.
    pub async fn reject(mut self, rejection: AssociateRj) -> Result<(), AssociateError> {
        let bytes = encode(&Pdu::AssociateRj(rejection))?;
        self.link
            .set_outcome(Outcome::Refused(AssociateError::Rejected(rejection)));
        self.link
            .handle(Event::AssociateReject, &bytes)
            .map_err(AssociateError::establishing)?;
        match conclude(&mut self.link).await {
            // Sent; whether the peer closed in time is of no consequence.
            AssociateError::Rejected(_) => Ok(()),
            error => Err(error),
        }
    }

    /// Answers with the policy of `acceptor`, [`Acceptor::answer`]: [`accept`](Self::accept)s or
    /// [`reject`](Self::reject)s.
    ///
    /// # Errors
    ///
    /// [`AssociateError::Rejected`] if the policy rejects the association, after the rejection
    /// was sent; otherwise as [`accept`](Self::accept).
    pub async fn answer(self, acceptor: &Acceptor) -> Result<Association<S>, AssociateError> {
        match acceptor.answer(&self.request) {
            Answer::Accept(accept) => self.accept(accept).await,
            Answer::Reject(rejection) => {
                self.reject(rejection).await?;
                Err(AssociateError::Rejected(rejection))
            }
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Association<S> {
    /// Requests an association on `stream`, a connection to the peer, and waits for the answer,
    /// at most for [`artim_timeout`](AssociationOptions::artim_timeout).
    ///
    /// The Maximum Length the request announces is the limit of the PDUs received.
    ///
    /// # Errors
    ///
    /// [`AssociateError::NoMaximumLength`] if the request announces none,
    /// [`AssociateError::Fragment`] if the options leave no room for a fragment, and
    /// [`AssociateError::Negotiation`] or [`AssociateError::Encode`] if the request cannot be
    /// sent: nothing is sent then. [`AssociateError::Rejected`] or [`AssociateError::Aborted`]
    /// with the peer's answer, [`AssociateError::Agreement`] if its acceptance does not answer the
    /// request, and the other variants if the connection or the peer fails.
    pub async fn request(
        stream: S,
        request: AssociationRequest,
        options: &AssociationOptions,
    ) -> Result<Self, AssociateError> {
        let maximum = request
            .user_information
            .maximum_length
            .ok_or(AssociateError::NoMaximumLength)?;
        check_options(options)?;
        let pdu = request.to_pdu().map_err(AssociateError::Negotiation)?;
        let bytes = encode(&Pdu::AssociateRq(pdu))?;
        let mut link = Link::new(stream, *options, maximum.get());
        // AE-1 asks for the connection, which is open: AE-2 sends the request.
        link.handle(Event::AssociateRequest, &[])
            .map_err(AssociateError::establishing)?;
        link.handle(Event::TransportOpened, &bytes)
            .map_err(AssociateError::establishing)?;
        link.start_reply_timer();
        let answer = poll_fn(|cx| link.poll_associate(cx)).await;
        let accept = match answer {
            Some(Associate::Accept(accept)) => accept,
            Some(Associate::Reject(rejection)) => {
                link.set_outcome(Outcome::Refused(AssociateError::Rejected(rejection)));
                link.decide(Event::AssociateRjPdu);
                return Err(conclude(&mut link).await);
            }
            // `poll_associate` gives no request in Sta5.
            Some(Associate::Request(_)) | None => return Err(conclude(&mut link).await),
        };
        let accept = match AssociationAccept::from_pdu(&accept) {
            Ok(accept) => accept,
            Err(error) => {
                // An acceptance cannot be rejected, only aborted.
                let reason = match error.reply() {
                    Reply::Abort(reason) => reason,
                    Reply::Reject(_) => AbortReason::InvalidPduParameterValue,
                };
                link.violation(ProtocolError::Negotiation(error), reason);
                return Err(conclude(&mut link).await);
            }
        };
        let contexts = match request.accepted_contexts(&accept) {
            Ok(contexts) => contexts,
            Err(error) => {
                let abort = error.abort();
                link.set_outcome(Outcome::Refused(AssociateError::Agreement(error)));
                link.abort_with(abort);
                return Err(conclude(&mut link).await);
            }
        };
        link.handle(Event::AssociateAcPdu, &[])
            .map_err(AssociateError::establishing)?;
        let peer_maximum = accept.user_information.maximum_length;
        Self::established(link, true, request, accept, contexts, peer_maximum).await
    }

    /// Accepts or rejects the association a peer requests on `stream` with the policy of
    /// `acceptor`: [`Incoming::receive`], then [`Incoming::answer`].
    ///
    /// # Errors
    ///
    /// As those two.
    pub async fn accept(
        stream: S,
        acceptor: &Acceptor,
        options: &AssociationOptions,
    ) -> Result<Self, AssociateError> {
        Incoming::receive(stream, options)
            .await?
            .answer(acceptor)
            .await
    }

    /// The association on `link`, which has just been accepted.
    async fn established(
        mut link: Link<S>,
        requestor: bool,
        request: AssociationRequest,
        accept: AssociationAccept,
        contexts: Vec<AgreedContext>,
        peer_maximum: Option<NonZeroU32>,
    ) -> Result<Self, AssociateError> {
        let max_pdu_len = link.options().max_pdu_len;
        let fragmenter =
            match Fragmenter::new(peer_maximum).and_then(|f| f.with_max_pdu_len(max_pdu_len)) {
                Ok(fragmenter) => fragmenter,
                Err(error) => {
                    link.set_outcome(Outcome::Refused(AssociateError::Fragment(error)));
                    link.abort();
                    return Err(conclude(&mut link).await);
                }
            };
        link.fit_rx();
        let max_command_len = link.options().max_command_len;
        link.reassembler = Some(
            Reassembler::new(contexts.iter().map(|context| context.id))
                .with_max_command_len(max_command_len),
        );
        Ok(Self::new(
            link,
            requestor,
            request,
            accept,
            contexts,
            peer_maximum,
            fragmenter,
        ))
    }
}

impl Association<TcpStream> {
    /// Opens a TCP connection to `address`, within
    /// [`connect_timeout`](AssociationOptions::connect_timeout), and requests an association on
    /// it: [`request`](Self::request).
    ///
    /// Nagle's algorithm is turned off on the connection (`TCP_NODELAY`): each PDU is sent at
    /// once.
    ///
    /// # Errors
    ///
    /// [`AssociateError::Fragment`], before a connection is opened, if the options leave no room
    /// for a fragment. [`AssociateError::Timeout`] with [`Timer::Connect`] if the connection is
    /// not open in time, [`AssociateError::Connect`] if it cannot be opened (refused,
    /// unreachable, a name that does not resolve), or Nagle's algorithm cannot be turned off on
    /// it: nothing has been sent then. Otherwise as [`request`](Self::request), whose
    /// [`AssociateError::Io`] is a failure of the connection once open.
    pub async fn connect(
        address: impl ToSocketAddrs,
        request: AssociationRequest,
        options: &AssociationOptions,
    ) -> Result<Self, AssociateError> {
        Self::connect_with(TcpStream::connect(address), request, options).await
    }

    /// [`connect`](Self::connect), with `connect` to open the connection: it is not polled if the
    /// options cannot send anything.
    async fn connect_with(
        connect: impl Future<Output = io::Result<TcpStream>>,
        request: AssociationRequest,
        options: &AssociationOptions,
    ) -> Result<Self, AssociateError> {
        check_options(options)?;
        let stream = match options.connect_timeout {
            Some(timeout) => tokio::time::timeout(timeout, connect)
                .await
                .map_err(|_| AssociateError::Timeout(Timer::Connect))?,
            None => connect.await,
        }
        .map_err(AssociateError::Connect)?;
        stream.set_nodelay(true).map_err(AssociateError::Connect)?;
        Self::request(stream, request, options).await
    }
}

/// Drives `link` until the association is over, and gives the error that says why.
async fn conclude<S: AsyncRead + AsyncWrite + Unpin>(link: &mut Link<S>) -> AssociateError {
    super::drive_to_end(link)
        .await
        .map_or(AssociateError::Closed, Outcome::into_associate_error)
}

/// Whether `options` let anything be sent, before anything is.
fn check_options(options: &AssociationOptions) -> Result<(), AssociateError> {
    Fragmenter::new(None)
        .and_then(|fragmenter| fragmenter.with_max_pdu_len(options.max_pdu_len))
        .map(drop)
        .map_err(AssociateError::Fragment)
}

/// The bytes of `pdu`.
fn encode(pdu: &Pdu<'_>) -> Result<Vec<u8>, AssociateError> {
    let mut bytes = Vec::new();
    pdu::encode(pdu, &mut bytes).map_err(AssociateError::Encode)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::time::Duration;

    use dcmkit_core::Uid;
    use dcmkit_dictionary::uids;
    use dcmkit_parser::Implementation;
    use tokio::time::Instant;

    use super::*;
    use crate::negotiation::ProposedContext;

    // Covers: REQ-NET-0006
    // A connection that never opens is given up when the connect timeout is over, and not before.
    // The clock is paused: it moves only when everything waits for it.
    #[tokio::test(start_paused = true)]
    async fn a_connection_not_open_in_time_is_a_connect_timeout() {
        let verification = Uid::new(uids::VERIFICATION).unwrap();
        let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).unwrap();
        let request = AssociationRequest::new(
            "SCP".parse().unwrap(),
            "SCU".parse().unwrap(),
            Implementation::new("1.2.3", "ACME_1").unwrap(),
            ProposedContext::numbered([(verification, [implicit])]).unwrap(),
        );
        let timeout = Duration::from_secs(5);
        let options = AssociationOptions::new().with_connect_timeout(Some(timeout));
        let started = Instant::now();
        let connected = Association::connect_with(pending(), request, &options).await;
        assert!(
            matches!(connected, Err(AssociateError::Timeout(Timer::Connect))),
            "{connected:?}"
        );
        let waited = started.elapsed();
        assert!(
            waited >= timeout && waited < timeout + Duration::from_secs(1),
            "{waited:?}"
        );
    }
}
