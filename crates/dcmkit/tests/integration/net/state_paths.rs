//! Whole paths through the state machine, with all that the caller has to do on the way.

use dcmkit::net::pdu::{Abort, AbortReason};
use dcmkit::net::state::{Effect, Event, Machine, State, UnexpectedEvent};

/// Handles the event, and checks the effects and the next state.
#[track_caller]
fn step(machine: &mut Machine, event: Event, effects: &[Effect], state: State) {
    let step = machine.handle(event).expect("an action");
    assert_eq!(step.effects().collect::<Vec<_>>(), effects, "{event}");
    assert_eq!((step.state, machine.state()), (state, state), "{event}");
}

/// The peer closes the connection in Sta13, as it should.
#[track_caller]
fn closed_by_the_peer(machine: &mut Machine) {
    step(
        machine,
        Event::TransportClosed,
        &[Effect::StopArtim],
        State::Sta1,
    );
    assert_eq!(*machine, Machine::new());
}

/// A requestor whose connection is being opened.
fn connecting() -> Machine {
    let mut machine = Machine::new();
    step(
        &mut machine,
        Event::AssociateRequest,
        &[Effect::OpenTransport],
        State::Sta4,
    );
    machine
}

/// A requestor waiting for the answer to its request.
fn requesting() -> Machine {
    let mut machine = connecting();
    step(
        &mut machine,
        Event::TransportOpened,
        &[Effect::SendAssociateRq],
        State::Sta5,
    );
    machine
}

/// An acceptor waiting for the request.
fn connected() -> Machine {
    let mut machine = Machine::new();
    step(
        &mut machine,
        Event::TransportRequested,
        &[Effect::AcceptTransport, Effect::StartArtim],
        State::Sta2,
    );
    machine
}

/// An acceptor whose application has to answer the request.
fn requested() -> Machine {
    let mut machine = connected();
    step(
        &mut machine,
        Event::AssociateRqPdu { acceptable: true },
        &[Effect::StopArtim, Effect::IndicateAssociate],
        State::Sta3,
    );
    machine
}

/// The requestor and the acceptor of an association.
fn established() -> [Machine; 2] {
    let (mut requestor, mut acceptor) = (requesting(), requested());
    step(
        &mut acceptor,
        Event::AssociateAccept,
        &[Effect::SendAssociateAc],
        State::Sta6,
    );
    step(
        &mut requestor,
        Event::AssociateAcPdu,
        &[Effect::ConfirmAssociateAccept],
        State::Sta6,
    );
    [requestor, acceptor]
}

// Covers: REQ-NET-0003
#[test]
fn rejected_by_the_peer() {
    let mut machine = requesting();
    step(
        &mut machine,
        Event::AssociateRjPdu,
        &[Effect::ConfirmAssociateReject, Effect::CloseTransport],
        State::Sta1,
    );
    assert_eq!(machine, Machine::new());
}

// Covers: REQ-NET-0003
#[test]
fn rejected_by_the_application() {
    let mut machine = requested();
    step(
        &mut machine,
        Event::AssociateReject,
        &[Effect::SendAssociateRj, Effect::StartArtim],
        State::Sta13,
    );
    closed_by_the_peer(&mut machine);
}

// Covers: REQ-NET-0003
#[test]
fn rejected_by_the_provider() {
    let mut machine = connected();
    step(
        &mut machine,
        Event::AssociateRqPdu { acceptable: false },
        &[
            Effect::StopArtim,
            Effect::SendAssociateRj,
            Effect::StartArtim,
        ],
        State::Sta13,
    );
    closed_by_the_peer(&mut machine);
}

// Covers: REQ-NET-0003
#[test]
fn aborted_by_the_application() {
    for mut machine in established() {
        step(
            &mut machine,
            Event::AbortRequest,
            &[Effect::SendAbort(Abort::ServiceUser), Effect::StartArtim],
            State::Sta13,
        );
        // Data that was under way is ignored. A fault is answered, the timer left running.
        step(&mut machine, Event::DataPdu, &[], State::Sta13);
        let reason = AbortReason::UnrecognizedPdu;
        step(
            &mut machine,
            Event::InvalidPdu(reason),
            &[Effect::SendAbort(Abort::ServiceProvider(reason))],
            State::Sta13,
        );
        closed_by_the_peer(&mut machine);
    }
}

// Covers: REQ-NET-0003
#[test]
fn aborted_while_connecting() {
    step(
        &mut connecting(),
        Event::AbortRequest,
        &[Effect::StopArtim, Effect::CloseTransport],
        State::Sta1,
    );
}

// Covers: REQ-NET-0003
#[test]
fn aborted_by_the_peer() {
    let provider = |reason| Effect::IndicateProviderAbort(Some(reason));
    let reserved = Abort::Other {
        source: 1,
        reason: 0,
    };
    for (abort, indication) in [
        (Abort::ServiceUser, Effect::IndicateAbort),
        (
            Abort::ServiceProvider(AbortReason::UnexpectedPdu),
            provider(AbortReason::UnexpectedPdu),
        ),
        // A reserved source is not the application.
        (reserved, provider(AbortReason::NotSpecified)),
    ] {
        for mut machine in established() {
            step(
                &mut machine,
                Event::AbortPdu(abort),
                &[indication, Effect::CloseTransport],
                State::Sta1,
            );
        }
    }
}

// Covers: REQ-NET-0003
#[test]
fn aborted_for_a_violation() {
    let invalid = AbortReason::InvalidPduParameterValue;
    for (event, reason) in [
        (Event::AssociateAcPdu, AbortReason::UnexpectedPdu),
        (Event::InvalidPdu(invalid), invalid),
    ] {
        for mut machine in established() {
            step(
                &mut machine,
                event,
                &[
                    Effect::SendAbort(Abort::ServiceProvider(reason)),
                    Effect::IndicateProviderAbort(Some(reason)),
                    Effect::StartArtim,
                ],
                State::Sta13,
            );
            closed_by_the_peer(&mut machine);
        }

        // Before the request there is nothing to tell the application, and the source is the
        // service-user whatever the fault.
        let mut machine = connected();
        step(
            &mut machine,
            event,
            &[Effect::SendAbort(Abort::ServiceUser), Effect::StartArtim],
            State::Sta13,
        );
        closed_by_the_peer(&mut machine);
    }
}

// Covers: REQ-NET-0003
#[test]
fn connection_lost() {
    let [requestor, acceptor] = established();
    for mut machine in [connecting(), requesting(), requested(), requestor, acceptor] {
        step(
            &mut machine,
            Event::TransportClosed,
            &[Effect::IndicateProviderAbort(None)],
            State::Sta1,
        );
    }
    // Before the request there is no association the application could know of.
    closed_by_the_peer(&mut connected());
}

// Covers: REQ-NET-0003
#[test]
fn released() {
    let [requestor, acceptor] = established();
    // Either side may ask for it.
    for (mut asking, mut asked) in [(requestor, acceptor), (acceptor, requestor)] {
        for (machine, event, effect, state) in [
            (
                &mut asking,
                Event::ReleaseRequest,
                Effect::SendReleaseRq,
                State::Sta7,
            ),
            (
                &mut asked,
                Event::ReleaseRqPdu,
                Effect::IndicateRelease,
                State::Sta8,
            ),
        ] {
            step(machine, event, &[effect], state);
        }
        // The side that is asked may still send data.
        step(
            &mut asked,
            Event::DataRequest,
            &[Effect::SendData],
            State::Sta8,
        );
        step(
            &mut asking,
            Event::DataPdu,
            &[Effect::IndicateData],
            State::Sta7,
        );
        step(
            &mut asked,
            Event::ReleaseResponse,
            &[Effect::SendReleaseRp, Effect::StartArtim],
            State::Sta13,
        );
        step(
            &mut asking,
            Event::ReleaseRpPdu,
            &[Effect::ConfirmRelease, Effect::CloseTransport],
            State::Sta1,
        );
        closed_by_the_peer(&mut asked);
    }
}

/// What happens at the peer when an effect of a release is carried out.
fn at_the_peer(effect: Effect) -> Option<Event> {
    match effect {
        Effect::SendReleaseRq => Some(Event::ReleaseRqPdu),
        Effect::SendReleaseRp => Some(Event::ReleaseRpPdu),
        Effect::CloseTransport => Some(Event::TransportClosed),
        Effect::IndicateRelease
        | Effect::ConfirmRelease
        | Effect::StartArtim
        | Effect::StopArtim => None,
        other => panic!("{other:?} in a release"),
    }
}

// Covers: REQ-NET-0003
// Both applications ask for the release before either PDU arrives. The machines are wired to each
// other: what one sends, the other receives. The applications answer as soon as they may.
#[test]
fn release_collision() {
    let mut machines = established();
    let mut states = [vec![], vec![]];
    let mut effects = [vec![], vec![]];
    // Events with the side they are for, in the order they happen.
    let mut events = vec![(0, Event::ReleaseRequest), (1, Event::ReleaseRequest)];
    let mut next = 0;
    while let Some(&(side, event)) = events.get(next) {
        next += 1;
        let step = machines[side].handle(event).expect("an action");
        states[side].push(step.state);
        effects[side].extend(step.effects());
        let answers = step.effects().filter_map(at_the_peer);
        events.extend(answers.map(|event| (1 - side, event)));
        if matches!(step.state, State::Sta9 | State::Sta12) {
            events.push((side, Event::ReleaseResponse));
        }
        assert!(next < 100, "no end: {states:?}");
    }

    let [requestor, acceptor] = states;
    assert_eq!(
        requestor,
        [State::Sta7, State::Sta9, State::Sta11, State::Sta1]
    );
    assert_eq!(
        acceptor,
        [
            State::Sta7,
            State::Sta10,
            State::Sta12,
            State::Sta13,
            State::Sta1
        ]
    );
    let [requestor, acceptor] = effects;
    assert_eq!(
        requestor,
        [
            Effect::SendReleaseRq,
            Effect::IndicateRelease,
            Effect::SendReleaseRp,
            Effect::ConfirmRelease,
            Effect::CloseTransport,
        ]
    );
    assert_eq!(
        acceptor,
        [
            Effect::SendReleaseRq,
            Effect::IndicateRelease,
            Effect::ConfirmRelease,
            Effect::SendReleaseRp,
            Effect::StartArtim,
            Effect::StopArtim,
        ]
    );
    assert_eq!(machines, [Machine::new(); 2]);
}

// Covers: REQ-NET-0003
#[test]
fn artim_timeout() {
    // In Sta2 no request arrives, in Sta13 the peer does not close.
    let mut rejected = requested();
    step(
        &mut rejected,
        Event::AssociateReject,
        &[Effect::SendAssociateRj, Effect::StartArtim],
        State::Sta13,
    );
    for mut machine in [connected(), rejected] {
        step(
            &mut machine,
            Event::ArtimExpired,
            &[Effect::StopArtim, Effect::CloseTransport],
            State::Sta1,
        );
        assert_eq!(machine, Machine::new());
    }
}

// Covers: REQ-NET-0003
#[test]
fn an_event_without_an_action_changes_nothing() {
    let [mut machine, _] = established();
    let before = machine;
    // No timer is running in this state.
    let event = Event::ArtimExpired;
    let error = machine.handle(event).unwrap_err();
    let state = State::Sta6;
    assert_eq!(error, UnexpectedEvent { state, event });
    assert_eq!(
        error.to_string(),
        "ARTIM timer expiry not possible in state Sta6 (association established)"
    );
    assert_eq!(machine, before);
}
