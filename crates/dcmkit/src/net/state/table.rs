//! PS3.8 Table 9-10: which action an event calls for in a state.
//!
//! Only the actions are here. The next state the table also names is part of the action's
//! definition, in [`actions`](super::actions).

use super::{Action, Event, State};

/// One row of the table: `-` is an empty cell, anything else an [`Action`].
macro_rules! row {
    (@ -) => { None };
    (@ $action:ident) => { Some(Action::$action) };
    ($($cell:tt)*) => { [$(row!(@ $cell)),*] };
}

/// The row of an event, with a cell for each of the states Sta1 to Sta13.
#[rustfmt::skip]
const fn row(event: Event) -> [Option<Action>; 13] {
    match event {
        //                                    1    2    3    4    5    6    7    8    9    10   11   12   13
        Event::AssociateRequest      => row![Ae1   -    -    -    -    -    -    -    -    -    -    -    -  ],
        Event::TransportOpened       => row![ -    -    -   Ae2   -    -    -    -    -    -    -    -    -  ],
        Event::AssociateAcPdu        => row![ -   Aa1  Aa8   -   Ae3  Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa6 ],
        Event::AssociateRjPdu        => row![ -   Aa1  Aa8   -   Ae4  Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa6 ],
        Event::TransportRequested    => row![Ae5   -    -    -    -    -    -    -    -    -    -    -    -  ],
        Event::AssociateRqPdu { .. } => row![ -   Ae6  Aa8   -   Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa7 ],
        Event::AssociateAccept       => row![ -    -   Ae7   -    -    -    -    -    -    -    -    -    -  ],
        Event::AssociateReject       => row![ -    -   Ae8   -    -    -    -    -    -    -    -    -    -  ],
        Event::DataRequest           => row![ -    -    -    -    -   Dt1   -   Ar7   -    -    -    -    -  ],
        Event::DataPdu               => row![ -   Aa1  Aa8   -   Aa8  Dt2  Ar6  Aa8  Aa8  Aa8  Aa8  Aa8  Aa6 ],
        Event::ReleaseRequest        => row![ -    -    -    -    -   Ar1   -    -    -    -    -    -    -  ],
        Event::ReleaseRqPdu          => row![ -   Aa1  Aa8   -   Aa8  Ar2  Ar8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa6 ],
        Event::ReleaseRpPdu          => row![ -   Aa1  Aa8   -   Aa8  Aa8  Ar3  Aa8  Aa8  Ar10 Ar3  Aa8  Aa6 ],
        Event::ReleaseResponse       => row![ -    -    -    -    -    -    -   Ar4  Ar9   -    -   Ar4   -  ],
        Event::AbortRequest          => row![ -    -   Aa1  Aa2  Aa1  Aa1  Aa1  Aa1  Aa1  Aa1  Aa1  Aa1   -  ],
        Event::AbortPdu(_)           => row![ -   Aa2  Aa3   -   Aa3  Aa3  Aa3  Aa3  Aa3  Aa3  Aa3  Aa3  Aa2 ],
        Event::TransportClosed       => row![ -   Aa5  Aa4  Aa4  Aa4  Aa4  Aa4  Aa4  Aa4  Aa4  Aa4  Aa4  Ar5 ],
        Event::ArtimExpired          => row![ -   Aa2   -    -    -    -    -    -    -    -    -    -   Aa2 ],
        Event::InvalidPdu(_)         => row![ -   Aa1  Aa8   -   Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa8  Aa7 ],
    }
}

/// The action for `event` in `state`, `None` where the cell is empty.
pub(super) const fn action(state: State, event: Event) -> Option<Action> {
    let [s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13] = row(event);
    match state {
        State::Sta1 => s1,
        State::Sta2 => s2,
        State::Sta3 => s3,
        State::Sta4 => s4,
        State::Sta5 => s5,
        State::Sta6 => s6,
        State::Sta7 => s7,
        State::Sta8 => s8,
        State::Sta9 => s9,
        State::Sta10 => s10,
        State::Sta11 => s11,
        State::Sta12 => s12,
        State::Sta13 => s13,
    }
}
