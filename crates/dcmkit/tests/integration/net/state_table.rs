//! The state machine against the standard's own text: every cell of PS3.8 Table 9-10, and the
//! definitions of the actions in Tables 9-6 to 9-9, read from the vendored edition.
//!
//! Nothing here repeats what the table says. Rows are found by the event they name, columns by the
//! state in their header, and a text that is not understood fails the test.

// Parsing the whole part is slow under Miri, and there is no `unsafe` here for it to check. The
// paths and properties of the machine run under it in `state_paths.rs` and `state_properties.rs`.
#![cfg(not(miri))]

use std::collections::BTreeMap;
use std::path::Path;

use dcmkit::dictionary::EDITION;
use dcmkit::net::pdu::{Abort, AbortReason};
use dcmkit::net::state::{Effect, Event, Machine, State};
use roxmltree::{Document, Node};

const DOCBOOK: &str = "http://docbook.org/ns/docbook";

const STATES: [State; 13] = [
    State::Sta1,
    State::Sta2,
    State::Sta3,
    State::Sta4,
    State::Sta5,
    State::Sta6,
    State::Sta7,
    State::Sta8,
    State::Sta9,
    State::Sta10,
    State::Sta11,
    State::Sta12,
    State::Sta13,
];

/// Abort reasons to tell apart what comes from the event and what does not.
const REASONS: [AbortReason; 4] = [
    AbortReason::NotSpecified,
    AbortReason::UnrecognizedPdu,
    AbortReason::InvalidPduParameterValue,
    AbortReason::Other(3),
];

/// The events of a row of Table 9-10, by the text in its first column: one for each content that
/// could make a difference.
fn events(row: &str) -> Vec<Event> {
    match row {
        "A-ASSOCIATE Request (local user)" => vec![Event::AssociateRequest],
        "Transport Conn. Confirmn (local transport service)" => vec![Event::TransportOpened],
        "A-ASSOCIATE-AC PDU (received on transport connection)" => vec![Event::AssociateAcPdu],
        "A-ASSOCIATE-RJ PDU (received on transport connection)" => vec![Event::AssociateRjPdu],
        "Transport Connection Indication (local transport service)" => {
            vec![Event::TransportRequested]
        }
        "A-ASSOCIATE-RQ PDU (received on transport connection)" => [true, false]
            .map(|acceptable| Event::AssociateRqPdu { acceptable })
            .to_vec(),
        "A-ASSOCIATE response primitive (accept)" => vec![Event::AssociateAccept],
        "A-ASSOCIATE response primitive (reject)" => vec![Event::AssociateReject],
        "P-DATA request primitive" => vec![Event::DataRequest],
        "P-DATA-TF PDU" => vec![Event::DataPdu],
        "A-RELEASE Request primitive" => vec![Event::ReleaseRequest],
        "A-RELEASE-RQ PDU (received on open transport connection)" => vec![Event::ReleaseRqPdu],
        "A-RELEASE-RP PDU (received on transport connection)" => vec![Event::ReleaseRpPdu],
        "A-RELEASE Response primitive" => vec![Event::ReleaseResponse],
        "A-ABORT Request primitive" => vec![Event::AbortRequest],
        "A-ABORT PDU (received on open transport connection)" => {
            // The last two have the source of a named variant without being equal to it.
            let others = [(1, 2), (9, 0), (0, 2), (2, 2)]
                .map(|(source, reason)| Abort::Other { source, reason });
            std::iter::once(Abort::ServiceUser)
                .chain(REASONS.map(Abort::ServiceProvider))
                .chain(others)
                .map(Event::AbortPdu)
                .collect()
        }
        "Transport connection closed indication (local transport service)" => {
            vec![Event::TransportClosed]
        }
        "ARTIM timer expired (Association reject/release timer)" => vec![Event::ArtimExpired],
        "Unrecognized or invalid PDU received" => REASONS.map(Event::InvalidPdu).to_vec(),
        _ => panic!("unknown event {row:?}"),
    }
}

/// The state a name such as `Sta3` or `STA13` stands for.
fn state(name: &str) -> State {
    STATES
        .into_iter()
        .find(|state| format!("{state:?}").eq_ignore_ascii_case(name))
        .unwrap_or_else(|| panic!("unknown state {name:?}"))
}

/// The next states of a cell: `Sta3 or 13` are two.
fn next_states(cell: &str) -> Vec<State> {
    let numbers = cell.strip_prefix("Sta").expect("a cell names a state");
    numbers
        .split(" or ")
        .map(|number| state(&format!("Sta{number}")))
        .collect()
}

/// The text of a node, its whitespace normalized.
fn text(node: Node<'_, '_>) -> String {
    let all: String = node
        .descendants()
        .filter(Node::is_text)
        .filter_map(|text| text.text())
        .collect();
    all.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The child elements of a node, which are all to have one of these names.
fn children<'a, 'i>(node: Node<'a, 'i>, names: &[&str]) -> Vec<Node<'a, 'i>> {
    let children: Vec<_> = node.children().filter(Node::is_element).collect();
    for child in &children {
        let name = child.tag_name().name();
        assert!(names.contains(&name), "unexpected {name}");
    }
    children
}

/// The texts of the paragraphs of a cell, those in lists included, in order.
fn paragraphs(cell: Node<'_, '_>) -> Vec<String> {
    let paragraphs: Vec<String> = cell
        .descendants()
        .filter(|node| node.has_tag_name((DOCBOOK, "para")))
        .map(text)
        .collect();
    let joined = paragraphs.join(" ");
    assert_eq!(joined, text(cell), "text outside of a paragraph");
    paragraphs
}

/// The rows of a part of a table (`thead`, `tbody`), each cell as the texts of its paragraphs.
fn rows(document: &Document<'_>, label: &str, part: &str) -> Vec<Vec<Vec<String>>> {
    let part = document
        .descendants()
        .find(|node| {
            node.has_tag_name((DOCBOOK, "table")) && node.attribute("label") == Some(label)
        })
        .and_then(|table| {
            table
                .children()
                .find(|node| node.has_tag_name((DOCBOOK, part)))
        })
        .unwrap_or_else(|| panic!("no {part} of Table {label}"));
    children(part, &["tr"])
        .into_iter()
        .map(|row| {
            let cells = children(row, &["td", "th"]).into_iter();
            cells.map(paragraphs).collect()
        })
        .collect()
}

/// PS3.8 of the edition the library is generated from.
fn part08() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../standard")
        .join(EDITION)
        .join("part08.xml");
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The definitions of the actions, from Tables 9-6 to 9-9, by name.
fn definitions(document: &Document<'_>) -> BTreeMap<String, String> {
    let mut definitions = BTreeMap::new();
    for table in ["9-6", "9-7", "9-8", "9-9"] {
        for row in rows(document, table, "tbody") {
            let [name, definition] = row.as_slice() else {
                panic!("Table {table} has a row {row:?}");
            };
            let old = definitions.insert(name.join(" "), definition.join(" "));
            assert_eq!(old, None, "{name:?} is defined twice");
        }
    }
    definitions
}

/// What a piece of an action's definition says.
#[derive(Clone, Copy)]
enum Phrase {
    Do(Effect),
    Nothing,
    /// What follows holds if this is true.
    If(bool),
    /// What follows holds if the condition before it is false.
    Otherwise,
}

/// The phrases the definitions consist of, in lower case, and what they mean for this event and
/// side. Where one is the start of another, the longer one is first.
#[rustfmt::skip]
fn phrases(event: Event, requestor: bool) -> Vec<(&'static str, Phrase)> {
    use Phrase::{Do, If, Nothing, Otherwise};

    // Why we abort: the table says no more than "service-provider source".
    let fault = match event {
        Event::InvalidPdu(reason) => reason,
        _ => AbortReason::UnexpectedPdu,
    };
    let provider_abort = Effect::SendAbort(Abort::ServiceProvider(fault));
    // Who aborted, and the reason to indicate.
    let (by_user, reason) = match event {
        Event::AbortPdu(abort) => {
            let (source, reason) = abort.codes();
            (source == 0, Some(AbortReason::from_code(reason)))
        }
        Event::TransportClosed => (false, None),
        _ => (false, Some(fault)),
    };
    let provider_indication = Effect::IndicateProviderAbort(reason);
    let acceptable = event == Event::AssociateRqPdu { acceptable: true };

    vec![
        ("issue transport connect request primitive to local transport service", Do(Effect::OpenTransport)),
        ("issue transport connection response primitive", Do(Effect::AcceptTransport)),
        ("close transport connection", Do(Effect::CloseTransport)),
        ("send a-associate-rq-pdu", Do(Effect::SendAssociateRq)),
        ("send a-associate-ac pdu", Do(Effect::SendAssociateAc)),
        ("send a-associate-rj pdu", Do(Effect::SendAssociateRj)),
        ("issue a-associate-rj-pdu", Do(Effect::SendAssociateRj)),
        ("issue a-associate confirmation (accept) primitive", Do(Effect::ConfirmAssociateAccept)),
        ("issue a-associate confirmation (reject) primitive", Do(Effect::ConfirmAssociateReject)),
        ("issue a-associate indication primitive", Do(Effect::IndicateAssociate)),
        ("send p-data-tf pdu", Do(Effect::SendData)),
        ("issue p-data-tf pdu", Do(Effect::SendData)),
        ("send p-data indication primitive", Do(Effect::IndicateData)),
        ("issue p-data indication", Do(Effect::IndicateData)),
        ("send a-release-rq pdu", Do(Effect::SendReleaseRq)),
        ("send a-release-rp pdu", Do(Effect::SendReleaseRp)),
        ("issue a-release-rp pdu", Do(Effect::SendReleaseRp)),
        ("issue a-release indication (release collision):", Do(Effect::IndicateRelease)),
        ("issue a-release indication primitive", Do(Effect::IndicateRelease)),
        ("issue a-release confirmation primitive", Do(Effect::ConfirmRelease)),
        ("send a-abort pdu (service-user source)", Do(Effect::SendAbort(Abort::ServiceUser))),
        ("send a-abort pdu (service-provider source-)", Do(provider_abort)),
        // AA-7 names no source: the library takes that of AA-8, which answers the same faults.
        ("send a-abort pdu", Do(provider_abort)),
        ("issue a-abort indication", Do(Effect::IndicateAbort)),
        ("issue a-p-abort indication primitive", Do(provider_indication)),
        ("issue a-p-abort indication", Do(provider_indication)),
        ("issue an a-p-abort indication", Do(provider_indication)),
        ("start (or restart if already started) artim timer", Do(Effect::StartArtim)),
        ("start artim timer", Do(Effect::StartArtim)),
        ("stop artim timer if running", Do(Effect::StopArtim)),
        ("stop artim timer", Do(Effect::StopArtim)),
        ("ignore pdu", Nothing),
        ("if a-associate-rq acceptable by service-provider:", If(acceptable)),
        ("if (service-user inititated abort):", If(by_user)),
        ("otherwise (service-provider inititated abort):", Otherwise),
        ("otherwise:", Otherwise),
        ("if association-requestor,", If(requestor)),
        ("if not,", Otherwise),
    ]
}

/// The effects and the next state an action has by its definition, for this event and side.
fn evaluate(definition: &str, event: Event, requestor: bool) -> (Vec<Effect>, State) {
    let phrases = phrases(event, requestor);
    let definition = definition.to_lowercase();
    let (mut effects, mut condition, mut holds) = (Vec::new(), None, true);
    // The next state of the branch that holds, and the last one named, which is for all branches
    // if the one that holds has none.
    let (mut own, mut last) = (None, None);
    let mut rest = definition.as_str();
    loop {
        rest = rest.trim_start_matches([' ', ',', ';', '.']);
        rest = rest.strip_prefix("and ").unwrap_or(rest);
        if rest.is_empty() {
            break;
        }
        if let Some(after) = rest.strip_prefix("next state is ") {
            let end = after.find(' ').unwrap_or(after.len());
            last = Some(state(&after[..end]));
            if holds {
                assert_eq!(own, None, "two next states in {definition:?}");
                own = last;
            }
            rest = &after[end..];
            continue;
        }
        let &(phrase, meaning) = phrases
            .iter()
            .find(|(phrase, _)| rest.starts_with(phrase))
            .unwrap_or_else(|| panic!("{rest:?} not understood in {definition:?}"));
        rest = &rest[phrase.len()..];
        assert!(
            !rest.starts_with(|c: char| c.is_alphanumeric() || c == '-'),
            "{phrase:?} goes on in {definition:?}"
        );
        match meaning {
            Phrase::Do(effect) if holds => effects.push(effect),
            Phrase::Do(_) | Phrase::Nothing => {}
            Phrase::If(value) => {
                assert_eq!(condition, None, "two conditions in {definition:?}");
                condition = Some(value);
                holds = value;
            }
            Phrase::Otherwise => holds = !condition.expect("a condition before its opposite"),
        }
    }
    let next = own.or(last).expect("a definition has a next state");
    (effects, next)
}

/// Every machine that some sequence of these events leads to, and whether it is the requestor's.
fn reachable(events: &[Event]) -> Vec<(Machine, bool)> {
    let mut found = vec![(Machine::new(), false)];
    let mut next = 0;
    while let Some(&(from, requestor)) = found.get(next) {
        next += 1;
        for &event in events {
            let mut machine = from;
            if machine.handle(event).is_err() {
                continue;
            }
            let requestor =
                machine.state() != State::Sta1 && (requestor || event == Event::AssociateRequest);
            if !found.contains(&(machine, requestor)) {
                found.push((machine, requestor));
            }
        }
    }
    found
}

/// Checks one step against the cell for it, and gives the next state unless the cell is empty.
fn check(
    cell: &[String],
    definitions: &BTreeMap<String, String>,
    (before, requestor): (Machine, bool),
    event: Event,
) -> Option<State> {
    let context = format!("{event:?} in {before:?}");
    let mut machine = before;
    let step = machine.handle(event);
    let [action, _] = cell else {
        assert!(cell.is_empty(), "cell {cell:?} not understood");
        let error = step.expect_err(&context);
        assert_eq!((error.state, error.event), (before.state(), event));
        assert_eq!(machine, before, "{context}");
        return None;
    };
    let step = step.expect(&context);
    assert_eq!(&step.action.to_string(), action, "{context}");
    let (effects, next) = evaluate(&definitions[action], event, requestor);
    assert_eq!(step.effects().collect::<Vec<_>>(), effects, "{context}");
    assert_eq!((step.state, machine.state()), (next, next), "{context}");
    Some(next)
}

// Covers: REQ-NET-0003
#[test]
fn every_cell_of_the_transition_table() {
    let xml = part08();
    let document = Document::parse(&xml).expect("well-formed");
    let definitions = definitions(&document);

    let head = rows(&document, "9-10", "thead");
    let header = head.last().expect("a header");
    assert_eq!(header[0], ["EVENTS"]);
    let columns: Vec<State> = header[1..]
        .iter()
        .map(|name| state(&name.join(" ")))
        .collect();
    assert_eq!(columns.len(), 13);
    assert!(STATES.iter().all(|state| columns.contains(state)));

    let body = rows(&document, "9-10", "tbody");
    assert_eq!(body.len(), 19, "the events of the table");
    let rows: Vec<(Vec<Event>, &[Vec<String>])> = body
        .iter()
        .map(|row| (events(&row[0].join(" ")), &row[1..]))
        .collect();
    let all: Vec<Event> = rows.iter().flat_map(|(events, _)| events.clone()).collect();
    for (index, event) in all.iter().enumerate() {
        assert!(!all[..index].contains(event), "{event:?} has two rows");
    }

    // One per state, and two for Sta6 to Sta8 and Sta13, where both sides can be.
    let machines = reachable(&all);
    assert_eq!(machines.len(), 13 + 4, "{machines:?}");

    let (mut cells, mut used) = (0, Vec::new());
    for (events, row) in rows {
        assert_eq!(row.len(), columns.len(), "{events:?}");
        for (&column, cell) in columns.iter().zip(row) {
            let mut outcomes = Vec::new();
            for &machine in machines.iter().filter(|(m, _)| m.state() == column) {
                for &event in &events {
                    outcomes.extend(check(cell, &definitions, machine, event));
                }
            }
            // The definitions say which input leads where. Together that is what the cell says.
            if let [action, next] = cell.as_slice() {
                let expected = next_states(next);
                assert!(
                    expected.iter().all(|state| outcomes.contains(state))
                        && outcomes.iter().all(|state| expected.contains(state)),
                    "{events:?} in {column:?}: {outcomes:?}, the table has {next:?}"
                );
                used.push(action.clone());
            }
            cells += 1;
        }
    }
    assert_eq!(cells, 19 * 13);

    used.sort();
    used.dedup();
    let defined: Vec<String> = definitions.into_keys().collect();
    assert_eq!(used, defined, "the actions of the table are those defined");
    assert_eq!(used.len(), 28);
}
