//! Properties of the state machine under any sequence of events.

use dcmkit::net::pdu::{Abort, AbortReason};
use dcmkit::net::state::{Effect, Event, Machine, State};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;

/// The most events in a sequence.
const MAX_EVENTS: usize = if cfg!(miri) { 30 } else { 200 };

/// Any event. One flat strategy, as a choice between 19 is slow under Miri.
fn any_event() -> impl Strategy<Value = Event> {
    (0..20_u8, 0..4_u8, any::<u8>()).prop_map(|(row, source, code)| match row {
        0 => Event::AssociateRequest,
        1 => Event::TransportOpened,
        2 => Event::AssociateAcPdu,
        3 => Event::AssociateRjPdu,
        4 => Event::TransportRequested,
        5 => Event::AssociateRqPdu {
            acceptable: code % 2 == 0,
        },
        6 => Event::AssociateAccept,
        7 => Event::AssociateReject,
        8 => Event::DataRequest,
        9 => Event::DataPdu,
        10 => Event::ReleaseRequest,
        11 => Event::ReleaseRqPdu,
        12 => Event::ReleaseRpPdu,
        13 => Event::ReleaseResponse,
        14 => Event::AbortRequest,
        15 => Event::AbortPdu(Abort::from_codes(source, code)),
        // Built by hand, perhaps with the source of a named variant.
        16 => Event::AbortPdu(Abort::Other {
            source,
            reason: code,
        }),
        17 => Event::TransportClosed,
        18 => Event::ArtimExpired,
        _ => Event::InvalidPdu(AbortReason::from_code(code)),
    })
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    // Covers: REQ-NET-0003
    // What the caller has by carrying out the effects always fits the state, and nothing panics.
    #[test]
    fn the_effects_fit_the_state(events in vec(any_event(), 0..MAX_EVENTS)) {
        let mut machine = Machine::new();
        let (mut timer, mut connection) = (false, false);
        for event in events {
            let before = machine;
            let Ok(step) = machine.handle(event) else {
                prop_assert_eq!(machine, before);
                continue;
            };
            prop_assert_eq!(step.state, machine.state());
            match event {
                Event::ArtimExpired => timer = false,
                Event::TransportClosed => connection = false,
                _ => {}
            }
            for effect in step.effects() {
                match effect {
                    Effect::StartArtim => timer = true,
                    Effect::StopArtim => timer = false,
                    Effect::OpenTransport | Effect::AcceptTransport => {
                        prop_assert!(!connection, "a second connection");
                        connection = true;
                    }
                    Effect::CloseTransport => {
                        prop_assert!(connection, "nothing to close");
                        connection = false;
                    }
                    Effect::SendAssociateRq
                    | Effect::SendAssociateAc
                    | Effect::SendAssociateRj
                    | Effect::SendData
                    | Effect::SendReleaseRq
                    | Effect::SendReleaseRp
                    | Effect::SendAbort(_) => {
                        prop_assert!(connection, "nowhere to send");
                        let open = before.state() != State::Sta4 || event == Event::TransportOpened;
                        prop_assert!(open, "not open yet");
                    }
                    Effect::IndicateAssociate
                    | Effect::ConfirmAssociateAccept
                    | Effect::ConfirmAssociateReject
                    | Effect::IndicateData
                    | Effect::IndicateRelease
                    | Effect::ConfirmRelease
                    | Effect::IndicateAbort
                    | Effect::IndicateProviderAbort(_) => {}
                }
            }
            let state = machine.state();
            prop_assert_eq!(timer, matches!(state, State::Sta2 | State::Sta13), "in {}", state);
            prop_assert_eq!(connection, state != State::Sta1, "in {}", state);
        }
    }

    // Covers: REQ-NET-0003
    // Wherever an association is, the loss of its connection ends it, and the machine is as new.
    #[test]
    fn a_lost_connection_ends_in_sta1(events in vec(any_event(), 0..MAX_EVENTS)) {
        let mut machine = Machine::new();
        for event in events {
            let _ = machine.handle(event);
        }
        if machine.state() != State::Sta1 {
            prop_assert!(machine.handle(Event::TransportClosed).is_ok());
        }
        prop_assert_eq!(machine, Machine::new());
    }
}
