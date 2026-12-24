//! PS3.8 Tables 9-6 to 9-9: what each action does, and the state it leads to.

use std::fmt;

use super::{Event, State};
use crate::net::pdu::{Abort, AbortReason};

/// An action of the state machine (PS3.8 §9.2.2). Displayed by its name in the standard, `AE-1`.
///
/// It is for logs and diagnostics: the [`Step`] spells out what to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "the actions of PS3.8 §9.2.2")]
pub enum Action {
    /// AE-1: open the transport connection.
    Ae1,
    /// AE-2: send the A-ASSOCIATE-RQ PDU.
    Ae2,
    /// AE-3: confirm the association to the application as accepted.
    Ae3,
    /// AE-4: confirm the association to the application as rejected, and close.
    Ae4,
    /// AE-5: accept the transport connection, and limit the wait for a request.
    Ae5,
    /// AE-6: indicate the requested association to the application, or reject it.
    Ae6,
    /// AE-7: send the A-ASSOCIATE-AC PDU.
    Ae7,
    /// AE-8: send the A-ASSOCIATE-RJ PDU.
    Ae8,
    /// DT-1: send a P-DATA-TF PDU.
    Dt1,
    /// DT-2: indicate received data to the application.
    Dt2,
    /// AR-1: send the A-RELEASE-RQ PDU.
    Ar1,
    /// AR-2: indicate the requested release to the application.
    Ar2,
    /// AR-3: confirm the release to the application, and close.
    Ar3,
    /// AR-4: send the A-RELEASE-RP PDU.
    Ar4,
    /// AR-5: stop the ARTIM timer, as the connection is closed.
    Ar5,
    /// AR-6: indicate data to the application that is received after it requested the release.
    Ar6,
    /// AR-7: send a P-DATA-TF PDU after the peer requested the release.
    Ar7,
    /// AR-8: indicate a release to the application that collides with its own.
    Ar8,
    /// AR-9: send the A-RELEASE-RP PDU in a release collision, as the requestor.
    Ar9,
    /// AR-10: confirm the release to the application in a release collision, as the acceptor.
    Ar10,
    /// AA-1: send the A-ABORT PDU with the service-user as source.
    Aa1,
    /// AA-2: close the transport connection.
    Aa2,
    /// AA-3: indicate the received abort to the application, and close.
    Aa3,
    /// AA-4: indicate the lost connection to the application.
    Aa4,
    /// AA-5: stop the ARTIM timer, as the connection is closed.
    Aa5,
    /// AA-6: ignore the PDU.
    Aa6,
    /// AA-7: send an A-ABORT PDU while waiting for the close. The ARTIM timer keeps running.
    Aa7,
    /// AA-8: abort the association as the service-provider.
    Aa8,
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ae1 => "AE-1",
            Self::Ae2 => "AE-2",
            Self::Ae3 => "AE-3",
            Self::Ae4 => "AE-4",
            Self::Ae5 => "AE-5",
            Self::Ae6 => "AE-6",
            Self::Ae7 => "AE-7",
            Self::Ae8 => "AE-8",
            Self::Dt1 => "DT-1",
            Self::Dt2 => "DT-2",
            Self::Ar1 => "AR-1",
            Self::Ar2 => "AR-2",
            Self::Ar3 => "AR-3",
            Self::Ar4 => "AR-4",
            Self::Ar5 => "AR-5",
            Self::Ar6 => "AR-6",
            Self::Ar7 => "AR-7",
            Self::Ar8 => "AR-8",
            Self::Ar9 => "AR-9",
            Self::Ar10 => "AR-10",
            Self::Aa1 => "AA-1",
            Self::Aa2 => "AA-2",
            Self::Aa3 => "AA-3",
            Self::Aa4 => "AA-4",
            Self::Aa5 => "AA-5",
            Self::Aa6 => "AA-6",
            Self::Aa7 => "AA-7",
            Self::Aa8 => "AA-8",
        })
    }
}

/// One thing the caller has to do for a [`Step`].
///
/// `Indicate…` and `Confirm…` tell the application something: an indication is news from the
/// peer or the provider, a confirmation answers the application's own request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "what the actions of PS3.8 §9.2.2 do; a caller that overlooks an effect is wrong"
)]
pub enum Effect {
    /// Open a transport connection to the peer. The outcome is [`Event::TransportOpened`] or
    /// [`Event::TransportClosed`].
    OpenTransport,
    /// Accept the transport connection of the peer.
    AcceptTransport,
    /// Close the transport connection, or give up opening it.
    ///
    /// Nothing more from this connection is passed on: no [`Event::TransportClosed`], and no PDU
    /// that was already received behind the last one. The machine is in [`State::Sta1`] and may
    /// be used for another association, which such an event would disturb.
    CloseTransport,
    /// Send the A-ASSOCIATE-RQ PDU of the request.
    SendAssociateRq,
    /// Send the A-ASSOCIATE-AC PDU with the application's answer.
    SendAssociateAc,
    /// Send an A-ASSOCIATE-RJ PDU: with the application's answer after
    /// [`Event::AssociateReject`], or with what made the request unacceptable to the
    /// service-provider.
    SendAssociateRj,
    /// Send the P-DATA-TF PDU the application asked for.
    SendData,
    /// Send an A-RELEASE-RQ PDU.
    SendReleaseRq,
    /// Send an A-RELEASE-RP PDU.
    SendReleaseRp,
    /// Send an A-ABORT PDU with this content.
    SendAbort(Abort),
    /// The peer requests an association. The application answers with
    /// [`Event::AssociateAccept`] or [`Event::AssociateReject`].
    IndicateAssociate,
    /// The peer has accepted the association.
    ConfirmAssociateAccept,
    /// The peer has rejected the association.
    ConfirmAssociateReject,
    /// Data has arrived.
    IndicateData,
    /// The peer requests the release of the association. The application answers with
    /// [`Event::ReleaseResponse`], which is possible at once in [`State::Sta8`] and
    /// [`State::Sta9`]. In [`State::Sta10`], the acceptor's side of a release collision, it is
    /// possible only after [`ConfirmRelease`](Self::ConfirmRelease).
    IndicateRelease,
    /// The peer has agreed to the release the application requested.
    ConfirmRelease,
    /// The peer's application has aborted the association ("A-ABORT indication").
    IndicateAbort,
    /// The association is aborted, but not by the peer's application ("A-P-ABORT indication").
    ///
    /// The reason is that of the A-ABORT PDU, sent or received. It is `None` if the transport
    /// connection was lost.
    IndicateProviderAbort(Option<AbortReason>),
    /// Start the ARTIM timer, from the beginning if it is running.
    StartArtim,
    /// Stop the ARTIM timer, if it is running. An expiry that has not been passed on yet is
    /// dropped.
    StopArtim,
}

/// The most effects an action has.
const MAX_EFFECTS: usize = 3;

/// What an event leads to: the result of [`Machine::handle`](super::Machine::handle).
#[must_use = "its effects have to be carried out"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// The action PS3.8 Table 9-10 has for the event.
    pub action: Action,
    /// The state the machine is in now.
    pub state: State,
    /// The effects, the unused places at the end `None`.
    effects: [Option<Effect>; MAX_EFFECTS],
}

impl Step {
    fn new<const N: usize>(action: Action, state: State, effects: [Effect; N]) -> Self {
        const { assert!(N <= MAX_EFFECTS) };
        let mut effects = effects.into_iter();
        Self {
            action,
            state,
            effects: std::array::from_fn(|_| effects.next()),
        }
    }

    /// What the caller has to do, in this order: that of the action's definition. Empty if
    /// nothing is due.
    pub fn effects(&self) -> impl Iterator<Item = Effect> + use<> {
        self.effects.into_iter().flatten()
    }
}

/// The step of `action`, called for by `event`. `requestor` is whether this side requested the
/// association.
pub(super) fn perform(action: Action, event: Event, requestor: bool) -> Step {
    use Effect as E;
    use State as S;

    let step = |state, effect| Step::new(action, state, [effect]);
    match action {
        // Table 9-6, association establishment.
        Action::Ae1 => step(S::Sta4, E::OpenTransport),
        Action::Ae2 => step(S::Sta5, E::SendAssociateRq),
        Action::Ae3 => step(S::Sta6, E::ConfirmAssociateAccept),
        Action::Ae4 => Step::new(
            action,
            S::Sta1,
            [E::ConfirmAssociateReject, E::CloseTransport],
        ),
        Action::Ae5 => Step::new(action, S::Sta2, [E::AcceptTransport, E::StartArtim]),
        Action::Ae6 => match event {
            Event::AssociateRqPdu { acceptable: true } => {
                Step::new(action, S::Sta3, [E::StopArtim, E::IndicateAssociate])
            }
            _ => Step::new(
                action,
                S::Sta13,
                [E::StopArtim, E::SendAssociateRj, E::StartArtim],
            ),
        },
        Action::Ae7 => step(S::Sta6, E::SendAssociateAc),
        Action::Ae8 => Step::new(action, S::Sta13, [E::SendAssociateRj, E::StartArtim]),

        // Table 9-7, data transfer.
        Action::Dt1 => step(S::Sta6, E::SendData),
        Action::Dt2 => step(S::Sta6, E::IndicateData),

        // Table 9-8, association release.
        Action::Ar1 => step(S::Sta7, E::SendReleaseRq),
        Action::Ar2 => step(S::Sta8, E::IndicateRelease),
        Action::Ar3 => Step::new(action, S::Sta1, [E::ConfirmRelease, E::CloseTransport]),
        Action::Ar4 => Step::new(action, S::Sta13, [E::SendReleaseRp, E::StartArtim]),
        Action::Ar5 | Action::Aa5 => step(S::Sta1, E::StopArtim),
        Action::Ar6 => step(S::Sta7, E::IndicateData),
        Action::Ar7 => step(S::Sta8, E::SendData),
        Action::Ar8 => step(
            if requestor { S::Sta9 } else { S::Sta10 },
            E::IndicateRelease,
        ),
        Action::Ar9 => step(S::Sta11, E::SendReleaseRp),
        Action::Ar10 => step(S::Sta12, E::ConfirmRelease),

        // Table 9-9, association abort.
        // The table says service-user also where a PDU is at fault, in Sta2.
        Action::Aa1 => Step::new(
            action,
            S::Sta13,
            [E::SendAbort(Abort::ServiceUser), E::StartArtim],
        ),
        Action::Aa2 => Step::new(action, S::Sta1, [E::StopArtim, E::CloseTransport]),
        Action::Aa3 => Step::new(
            action,
            S::Sta1,
            [abort_indication(event), E::CloseTransport],
        ),
        Action::Aa4 => step(S::Sta1, E::IndicateProviderAbort(None)),
        Action::Aa6 => Step::new(action, S::Sta13, []),
        // The table names no source. It is the provider that finds the fault, as in AA-8.
        Action::Aa7 => step(S::Sta13, E::SendAbort(Abort::ServiceProvider(fault(event)))),
        Action::Aa8 => Step::new(
            action,
            S::Sta13,
            [
                E::SendAbort(Abort::ServiceProvider(fault(event))),
                E::IndicateProviderAbort(Some(fault(event))),
                E::StartArtim,
            ],
        ),
    }
}

/// Why the PDU of `event` is answered with an abort: what is wrong with it, or else that it is
/// not expected in this state.
const fn fault(event: Event) -> AbortReason {
    match event {
        Event::InvalidPdu(reason) => reason,
        _ => AbortReason::UnexpectedPdu,
    }
}

/// Who aborted, by the received A-ABORT PDU: the peer's application if the source says so, and
/// the service-provider otherwise, a source the standard does not define included.
const fn abort_indication(event: Event) -> Effect {
    let Event::AbortPdu(abort) = event else {
        return Effect::IndicateProviderAbort(None);
    };
    // By its codes, as an `Abort::Other` built by hand can have the source of a named one.
    match abort.codes() {
        (0, _) => Effect::IndicateAbort,
        (_, reason) => Effect::IndicateProviderAbort(Some(AbortReason::from_code(reason))),
    }
}
