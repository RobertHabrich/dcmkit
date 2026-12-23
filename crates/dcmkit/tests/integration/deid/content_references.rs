//! The by-reference relationships of a content tree cleaned by the Clean Structured Content
//! Option (PS3.15 §E.3.4): each Referenced Content Item Identifier (0040,DB73) renumbered to the
//! Content Item it pointed at, or removed with its item where that item is gone (PS3.3
//! §C.17.3.2.5).

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{DeidError, Deidentifier, Profile, ProfileOption};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::ByteOrder;
use dcmkit::object::{ByteRange, DataElement, Dataset, DeferredValue, DicomFile, FileMeta, Value};
use dcmkit::parser::{EditOptions, ReadOptions, WriteOptions, read_file, write_file};
use proptest::prelude::*;

const STRUCTURED: ProfileOption = ProfileOption::CleanStructuredContent;
const IDENTIFIER: Tag = tags::REFERENCED_CONTENT_ITEM_IDENTIFIER;

/// A Comprehensive SR holding `content` in its Content Sequence.
fn report(content: Vec<Dataset<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::COMPREHENSIVE_SR_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1")
        .unwrap();
    set.set_str(tags::PATIENT_ID, "PAT-0001").unwrap();
    set.set_str(tags::VALUE_TYPE, "CONTAINER").unwrap();
    set.set_sequence(tags::CONTENT_SEQUENCE, content).unwrap();
    set
}

/// A Content Item of `value_type` named by the concept `(scheme, value)`.
fn named(value_type: &str, scheme: &str, value: &str) -> Dataset<'static> {
    let mut code = Dataset::new();
    code.set_str(tags::CODE_VALUE, value).unwrap();
    code.set_str(tags::CODING_SCHEME_DESIGNATOR, scheme)
        .unwrap();
    code.set_str(tags::CODE_MEANING, "a concept").unwrap();
    let mut item = Dataset::new();
    item.set_str(tags::RELATIONSHIP_TYPE, "CONTAINS").unwrap();
    item.set_str(tags::VALUE_TYPE, value_type).unwrap();
    item.set_sequence(tags::CONCEPT_NAME_CODE_SEQUENCE, vec![code])
        .unwrap();
    item
}

/// A TEXT Content Item the option keeps, named `name`.
fn note(name: &str) -> Dataset<'static> {
    let mut item = named("TEXT", "99ACME", name);
    item.set_str(tags::TEXT_VALUE, "seen").unwrap();
    item
}

/// A TEXT Content Item the option removes: Accession Number (DCM 121022), `X`.
fn removed() -> Dataset<'static> {
    let mut item = named("TEXT", "DCM", "121022");
    item.set_str(tags::TEXT_VALUE, "ACC-1").unwrap();
    item
}

/// A CONTAINER Content Item the option removes with its children: Device Subject (DCM 121000)
/// as #315's tests use it.
fn removed_container(children: Vec<Dataset<'static>>) -> Dataset<'static> {
    let mut item = named("CONTAINER", "DCM", "121000");
    item.set_sequence(tags::CONTENT_SEQUENCE, children).unwrap();
    item
}

/// A CONTAINER Content Item the option keeps, named `name`, holding `children`.
fn section(name: &str, children: Vec<Dataset<'static>>) -> Dataset<'static> {
    let mut item = named("CONTAINER", "99ACME", name);
    item.set_sequence(tags::CONTENT_SEQUENCE, children).unwrap();
    item
}

/// An identifier element of VR UL.
fn identifier_ul(ids: &[u32]) -> DataElement<'static> {
    DataElement::from_numbers(IDENTIFIER, Vr::Ul, ids).unwrap()
}

/// A by-reference Content Item pointing at `ids` (PS3.3 Table C.17-6).
fn by_reference(ids: &[u32]) -> Dataset<'static> {
    by_reference_with(identifier_ul(ids))
}

/// A by-reference Content Item holding `element` as its identifier.
fn by_reference_with(element: DataElement<'static>) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.set_str(tags::RELATIONSHIP_TYPE, "INFERRED FROM")
        .unwrap();
    item.insert(element);
    item
}

fn profile(options: &[ProfileOption]) -> Profile {
    Profile::new(options.iter().copied().collect()).unwrap()
}

fn run(set: &mut Dataset<'_>) {
    Deidentifier::new(profile(&[STRUCTURED]))
        .deidentify(set)
        .unwrap();
}

fn sequence<'s, 'a>(set: &'s Dataset<'a>, tag: Tag) -> &'s [Dataset<'a>] {
    set.get(tag).and_then(DataElement::items).unwrap_or(&[])
}

fn content<'s, 'a>(set: &'s Dataset<'a>) -> &'s [Dataset<'a>] {
    sequence(set, tags::CONTENT_SEQUENCE)
}

/// The Code Value of the concept name of `item`, or `REF` for an item without one.
fn name(item: &Dataset<'_>) -> String {
    sequence(item, tags::CONCEPT_NAME_CODE_SEQUENCE)
        .first()
        .and_then(|code| code.get(tags::CODE_VALUE))
        .and_then(DataElement::value_bytes)
        .map_or_else(
            || "REF".to_owned(),
            |bytes| {
                String::from_utf8_lossy(bytes)
                    .trim_end_matches([' ', '\0'])
                    .to_owned()
            },
        )
}

fn names(items: &[Dataset<'_>]) -> Vec<String> {
    items.iter().map(name).collect()
}

/// The identifier of `item`, as UL values.
fn ids(item: &Dataset<'_>) -> Vec<u32> {
    item.get(IDENTIFIER)
        .unwrap()
        .as_u32s()
        .unwrap()
        .into_owned()
}

/// The Content Item `ids` points at in `root`.
fn target<'s, 'a>(root: &'s Dataset<'a>, ids: &[u32]) -> Option<&'s Dataset<'a>> {
    let (&1, path) = ids.split_first()? else {
        return None;
    };
    let mut node = root;
    for &position in path {
        node = content(node).get(usize::try_from(position).ok()?.checked_sub(1)?)?;
    }
    Some(node)
}

// Covers: REQ-DEID-0002
#[test]
fn a_reference_to_a_removed_item_goes_with_its_item() {
    let mut set = report(vec![
        note("A"),
        removed(),
        note("B"),
        by_reference(&[1, 2]),
        by_reference(&[1, 3]),
    ]);
    run(&mut set);
    let items = content(&set);
    assert_eq!(names(items), ["A", "B", "REF"]);
    assert_eq!(ids(&items[2]), [1, 2], "B, after the removed sibling");
}

// Covers: REQ-DEID-0002
#[test]
fn a_reference_after_a_removed_sibling_is_renumbered_at_every_level() {
    let mut set = report(vec![
        removed(),
        section(
            "S",
            vec![
                note("A"),
                removed(),
                note("B"),
                section("T", vec![removed(), note("C")]),
            ],
        ),
        section(
            "R",
            vec![
                by_reference(&[1, 2, 3]),
                by_reference(&[1, 2, 4, 2]),
                by_reference(&[1, 2, 1]),
                by_reference(&[1, 3]),
                by_reference(&[1]),
            ],
        ),
    ]);
    run(&mut set);
    let references = content(&content(&set)[1]);
    let renumbered: Vec<Vec<u32>> = references.iter().map(ids).collect();
    assert_eq!(
        renumbered,
        [
            vec![1, 1, 2],
            vec![1, 1, 3, 1],
            vec![1, 1, 1],
            vec![1, 2],
            vec![1]
        ]
    );
    let pointed: Vec<String> = renumbered
        .iter()
        .map(|ids| name(target(&set, ids).unwrap()))
        .collect();
    assert_eq!(pointed, ["B", "C", "A", "R", "REF"]);
}

// Covers: REQ-DEID-0002
#[test]
fn a_reference_into_a_removed_subtree_goes_with_its_item() {
    let mut set = report(vec![
        removed_container(vec![note("A"), section("S", vec![note("B")])]),
        note("C"),
        section(
            "R",
            vec![
                by_reference(&[1, 1]),
                by_reference(&[1, 1, 1]),
                by_reference(&[1, 1, 2, 1]),
                by_reference(&[1, 1, 9, 9]),
                by_reference(&[1, 2]),
            ],
        ),
    ]);
    run(&mut set);
    let items = content(&set);
    assert_eq!(names(items), ["C", "R"]);
    let references = content(&items[1]);
    assert_eq!(references.len(), 1);
    assert_eq!(ids(&references[0]), [1, 1], "C");
}

/// Removing a by-reference Content Item moves those after it and may orphan others: up to a
/// fixpoint.
// Covers: REQ-DEID-0002
#[test]
fn removing_a_reference_cascades() {
    let mut set = report(vec![
        // 1.1 points at 1.3, which points at 1.4, which points at the removed 1.5: all go,
        // although the first is read before the last.
        by_reference(&[1, 3]),
        note("A"),
        by_reference(&[1, 4]),
        by_reference(&[1, 5]),
        removed(),
        note("B"),
        // 1.7 points at B, which moves from 1.6 to 1.2.
        by_reference(&[1, 6]),
        // 1.8 points at a child of 1.9, which goes for pointing at the removed 1.5.
        by_reference(&[1, 9, 1]),
        section("S", vec![by_reference(&[1, 5])]),
    ]);
    run(&mut set);
    let items = content(&set);
    assert_eq!(names(items), ["A", "B", "REF", "S"]);
    assert_eq!(ids(&items[2]), [1, 2]);
    assert!(content(&items[3]).is_empty(), "its reference went");
}

// Covers: REQ-DEID-0002
#[test]
fn malformed_identifiers_go_with_their_items_where_the_tree_lost_items() {
    let malformed = vec![
        by_reference(&[2, 1]),
        by_reference(&[1, 0]),
        by_reference(&[1, 99]),
        by_reference(&[]),
        by_reference_with(DataElement::bytes(IDENTIFIER, Vr::Un, vec![1, 0, 0, 0, 2])),
        by_reference_with(DataElement::bytes(IDENTIFIER, Vr::Us, vec![1, 0, 2, 0])),
        // Big-endian bytes misread as little-endian: a first value other than 1.
        by_reference_with(DataElement::bytes(
            IDENTIFIER,
            Vr::Un,
            vec![0, 0, 0, 1, 0, 0, 0, 2],
        )),
    ];
    let un = by_reference_with(DataElement::bytes(
        IDENTIFIER,
        Vr::Un,
        vec![1, 0, 0, 0, 3, 0, 0, 0],
    ));

    // Nothing lost: every identifier stays as it is, malformed or not.
    let mut tree = vec![note("A"), note("B")];
    tree.extend(malformed.iter().cloned());
    tree.push(un.clone());
    let mut set = report(tree.clone());
    run(&mut set);
    assert_eq!(content(&set), &tree[..]);

    // A removed item: the malformed go, the UN one is renumbered and stays UN.
    let mut tree = vec![removed(), note("A"), note("B")];
    tree.extend(malformed);
    tree.push(un);
    let mut set = report(tree);
    run(&mut set);
    let items = content(&set);
    assert_eq!(names(items), ["A", "B", "REF"]);
    let element = items[2].get(IDENTIFIER).unwrap();
    assert_eq!(element.vr, Vr::Un);
    assert_eq!(element.value_bytes(), Some(&[1, 0, 0, 0, 2, 0, 0, 0][..]));
}

/// An identifier whose value was left unread.
fn deferred() -> DataElement<'static> {
    let value = DeferredValue {
        range: ByteRange {
            offset: 0,
            length: 8,
        },
        byte_order: ByteOrder::LittleEndian,
    };
    DataElement::new(IDENTIFIER, Vr::Ul, Value::Deferred(value))
}

// Covers: REQ-DEID-0002
#[test]
fn an_identifier_left_unread_fails_where_the_tree_lost_items() {
    let tree = vec![note("A"), by_reference_with(deferred())];
    let mut set = report(tree.clone());
    run(&mut set);
    assert_eq!(content(&set), &tree[..], "nothing lost: not read");

    let mut set = report(vec![removed(), note("A"), by_reference_with(deferred())]);
    let result = Deidentifier::new(profile(&[STRUCTURED])).deidentify(&mut set);
    assert!(
        matches!(result, Err(DeidError::Deferred { tag }) if tag == IDENTIFIER),
        "{result:?}"
    );
}

/// The items of the other sequences of Content Items hold no position: removing one moves
/// nothing.
// Covers: REQ-DEID-0002
#[test]
fn only_content_sequence_items_are_positions() {
    let mut modified = note("A");
    modified
        .set_sequence(tags::CONTENT_ITEM_MODIFIER_SEQUENCE, vec![removed()])
        .unwrap();
    let mut set = report(vec![modified, note("B"), by_reference(&[1, 2])]);
    set.set_sequence(tags::ACQUISITION_CONTEXT_SEQUENCE, vec![removed()])
        .unwrap();
    run(&mut set);
    let items = content(&set);
    assert!(items[0].get(tags::CONTENT_ITEM_MODIFIER_SEQUENCE).is_some());
    assert!(sequence(&items[0], tags::CONTENT_ITEM_MODIFIER_SEQUENCE).is_empty());
    assert_eq!(names(items), ["A", "B", "REF"]);
    assert_eq!(ids(&items[2]), [1, 2], "unchanged");
}

/// A Content Sequence not read as items is removed, its Content Items with it: a reference into
/// it goes.
// Covers: REQ-DEID-0002
#[test]
fn a_content_sequence_not_read_as_items_is_lost() {
    let mut opaque = section("S", Vec::new());
    opaque.insert(DataElement::bytes(
        tags::CONTENT_SEQUENCE,
        Vr::Un,
        vec![0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0],
    ));
    let mut set = report(vec![
        opaque,
        note("A"),
        by_reference(&[1, 1, 1]),
        by_reference(&[1, 2]),
    ]);
    run(&mut set);
    let items = content(&set);
    assert_eq!(names(items), ["S", "A", "REF"]);
    assert!(items[0].get(tags::CONTENT_SEQUENCE).is_none());
    assert_eq!(ids(&items[2]), [1, 2]);
}

/// A cell of a TABLE that refers to a Content Item, in a Cell Values Sequence (0040,A808) of
/// the item of Tabulated Values Sequence (0040,A801) (PS3.3 §C.18.10): renumbered, or removed
/// with its item.
// Covers: REQ-DEID-0002
#[test]
fn a_table_cell_is_renumbered_or_removed() {
    let cell = |row: u32, ids: &[u32]| {
        let mut cell = Dataset::new();
        cell.insert(DataElement::from_numbers(tags::TABLE_ROW_NUMBER, Vr::Ul, &[row]).unwrap());
        cell.insert(identifier_ul(ids));
        cell
    };
    let mut values = Dataset::new();
    values
        .set_sequence(
            tags::CELL_VALUES_SEQUENCE,
            vec![cell(1, &[1, 1]), cell(2, &[1, 3])],
        )
        .unwrap();
    let mut table = named("TABLE", "99ACME", "T");
    table
        .set_sequence(tags::TABULATED_VALUES_SEQUENCE, vec![values])
        .unwrap();
    let mut set = report(vec![removed(), note("A"), note("B"), table]);
    run(&mut set);
    let items = content(&set);
    assert_eq!(names(items), ["A", "B", "T"]);
    let values = sequence(&items[2], tags::TABULATED_VALUES_SEQUENCE);
    assert_eq!(values.len(), 1);
    let cells = sequence(&values[0], tags::CELL_VALUES_SEQUENCE);
    assert_eq!(cells.len(), 1, "the cell of the removed item went");
    assert_eq!(ids(&cells[0]), [1, 2]);
}

/// Inside a Content Item whose concept name cannot be read, every attribute without a row gets
/// a dummy unless coded or numeric; an identifier is a position, and is kept whatever its VR.
// Covers: REQ-DEID-0002
#[test]
fn an_identifier_is_no_dummy_inside_an_unreadable_item() {
    let un = |ids: &[u32]| {
        let bytes: Vec<u8> = ids.iter().flat_map(|value| value.to_le_bytes()).collect();
        by_reference_with(DataElement::bytes(IDENTIFIER, Vr::Un, bytes))
    };
    // Accession Number, listed, with a Value Type no table knows: it could be a listed one.
    let unreadable = |child: Dataset<'static>| {
        let mut item = named("PROSE", "DCM", "121022");
        item.set_sequence(tags::CONTENT_SEQUENCE, vec![note("A"), child])
            .unwrap();
        item
    };
    let bytes = |item: &Dataset<'_>| {
        item.get(IDENTIFIER)
            .unwrap()
            .value_bytes()
            .unwrap()
            .to_vec()
    };

    let mut set = report(vec![unreadable(un(&[1, 1, 1]))]);
    run(&mut set);
    let reference = &content(&content(&set)[0])[1];
    assert_eq!(
        bytes(reference),
        [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0],
        "as it was"
    );

    let mut set = report(vec![removed(), unreadable(un(&[1, 2, 1]))]);
    run(&mut set);
    let items = content(&set);
    assert_eq!(items.len(), 1);
    let reference = &content(&items[0])[1];
    assert_eq!(
        bytes(reference),
        [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0],
        "renumbered"
    );
}

/// A tree that lost nothing keeps its identifiers as they are.
// Covers: REQ-DEID-0002
#[test]
fn nothing_removed_nothing_renumbered() {
    let tree = vec![note("A"), section("S", vec![by_reference(&[1, 1])])];
    let mut set = report(tree.clone());
    run(&mut set);
    assert_eq!(content(&set), &tree[..]);
}

// Covers: REQ-DEID-0002, REQ-DEID-0005
#[test]
fn through_the_edit_the_same_result() {
    let set = report(vec![
        by_reference(&[1, 3]),
        removed(),
        note("A"),
        section("S", vec![removed(), note("B"), by_reference(&[1, 4, 2])]),
        by_reference_with(DataElement::bytes(
            IDENTIFIER,
            Vr::Un,
            vec![1, 0, 0, 0, 4, 0, 0, 0],
        )),
    ]);
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
    let explicit = dcmkit::encoding::TransferSyntax::ExplicitVrLittleEndian;
    let bytes = write_file(&file, explicit, WriteOptions::new())
        .unwrap()
        .bytes;

    let mut deidentifier = Deidentifier::new(profile(&[STRUCTURED]));
    let out = deidentifier
        .deidentify_bytes(&bytes, &ReadOptions::new(), &EditOptions::new())
        .unwrap();
    let mut memory = read_file(&bytes).unwrap();
    deidentifier.deidentify_file(&mut memory).unwrap();
    let edited = read_file(&out).unwrap();

    assert_eq!(edited.dataset, memory.dataset);
    let items = content(&edited.dataset);
    assert_eq!(names(items), ["REF", "A", "S", "REF"]);
    assert_eq!(ids(&items[0]), [1, 2]);
    assert_eq!(ids(&content(&items[2])[1]), [1, 3, 1]);
    let un = items[3].get(IDENTIFIER).unwrap();
    assert_eq!(un.value_bytes(), Some(&[1, 0, 0, 0, 3, 0, 0, 0][..]));
}

/// A Content Item of the generated trees: removed by the option or kept, possibly referring
/// elsewhere, with children.
#[derive(Debug, Clone)]
struct Node {
    removed: bool,
    reference: Option<Vec<u32>>,
    children: Vec<Node>,
}

/// An identifier: mostly well formed, pointing at a position that may or may not be there.
fn identifier() -> impl Strategy<Value = Vec<u32>> {
    prop_oneof![
        8 => proptest::collection::vec(1_u32..4, 0..3).prop_map(|mut ids| {
            ids.insert(0, 1);
            ids
        }),
        1 => proptest::collection::vec(0_u32..4, 0..4),
    ]
}

fn node() -> impl Strategy<Value = Node> {
    let leaf = (
        proptest::bool::weighted(0.25),
        proptest::option::weighted(0.5, identifier()),
    )
        .prop_map(|(removed, reference)| Node {
            removed,
            reference,
            children: Vec::new(),
        });
    leaf.prop_recursive(3, 24, 4, move |inner| {
        (
            proptest::bool::weighted(0.2),
            proptest::option::weighted(0.2, identifier()),
            proptest::collection::vec(inner, 0..4),
        )
            .prop_map(|(removed, reference, children)| Node {
                removed,
                reference,
                children,
            })
    })
}

/// The Content Items of `nodes`, below the position `path`, each named by its original
/// position.
fn build(nodes: &[Node], path: &str) -> Vec<Dataset<'static>> {
    nodes
        .iter()
        .zip(1..)
        .map(|(node, position)| {
            let path = format!("{path}.{position}");
            let mut item = if node.removed {
                removed_container(Vec::new())
            } else {
                section(&path, Vec::new())
            };
            item.set_sequence(tags::CONTENT_SEQUENCE, build(&node.children, &path))
                .unwrap();
            if let Some(ids) = &node.reference {
                item.insert(identifier_ul(ids));
            }
            item
        })
        .collect()
}

/// The original position of the node `ids` points at in `nodes`, if it is there and alive by
/// `alive`.
fn resolves(nodes: &[Node], alive: &dyn Fn(&[u32]) -> bool, ids: &[u32]) -> Option<String> {
    let (&1, path) = ids.split_first()? else {
        return None;
    };
    let mut level = nodes;
    for depth in 1..=path.len() {
        let index = usize::try_from(path[depth - 1]).ok()?.checked_sub(1)?;
        let node = level.get(index)?;
        if !alive(&path[..depth]) {
            return None;
        }
        level = &node.children;
    }
    Some(
        path.iter()
            .fold("1".to_owned(), |name, p| format!("{name}.{p}")),
    )
}

/// Every node of `nodes` below `path`, by its original position.
fn every<'n>(nodes: &'n [Node], path: &mut Vec<u32>, out: &mut Vec<(Vec<u32>, &'n Node)>) {
    for (node, position) in nodes.iter().zip(1..) {
        path.push(position);
        out.push((path.clone(), node));
        every(&node.children, path, out);
        path.pop();
    }
}

/// The surviving tree as (name, identifier target's name, children), from the output.
#[derive(Debug, PartialEq)]
struct Seen {
    name: String,
    target: Option<String>,
    children: Vec<Seen>,
}

fn seen(root: &Dataset<'_>, items: &[Dataset<'_>]) -> Vec<Seen> {
    items
        .iter()
        .map(|item| Seen {
            name: name(item),
            target: item
                .get(IDENTIFIER)
                .map(|_| target(root, &ids(item)).map_or_else(|| "NONE".to_owned(), name)),
            children: seen(root, content(item)),
        })
        .collect()
}

/// The tree expected from `nodes`, below `path`, of the whole tree `all`: a node stays where
/// `alive` has it, and an identifier points at its original target.
fn expected(
    nodes: &[Node],
    path: &mut Vec<u32>,
    alive: &dyn Fn(&[u32]) -> bool,
    all: &[Node],
) -> Vec<Seen> {
    let mut out = Vec::new();
    for (node, position) in nodes.iter().zip(1..) {
        path.push(position);
        if alive(path) {
            let name = path
                .iter()
                .fold("1".to_owned(), |name, p| format!("{name}.{p}"));
            let target = node
                .reference
                .as_ref()
                .map(|ids| resolves(all, alive, ids).unwrap_or_else(|| "NONE".to_owned()));
            out.push(Seen {
                name,
                target,
                children: expected(&node.children, path, alive, all),
            });
        }
        path.pop();
    }
    out
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    /// Random trees with random removals and references: where the tree lost an item, every
    /// identifier left points at the Content Item it pointed at before, and an item goes exactly
    /// where it or one above it was removed, or its reference's target is gone (to a fixpoint);
    /// where it lost none, nothing changes.
    // Covers: REQ-DEID-0002
    #[test]
    fn every_reference_left_points_at_its_original_item(
        nodes in proptest::collection::vec(node(), 1..5),
    ) {
        let mut set = report(build(&nodes, "1"));
        // The root is named `1`, as its identifier.
        let root = named("CONTAINER", "99ACME", "1");
        set.insert(root.get(tags::CONCEPT_NAME_CODE_SEQUENCE).unwrap().clone());
        let before = set.clone();
        run(&mut set);

        let mut all = Vec::new();
        every(&nodes, &mut Vec::new(), &mut all);
        let lost = all.iter().any(|(_, node)| node.removed);
        if !lost {
            prop_assert_eq!(content(&set), content(&before));
            return Ok(());
        }
        // The model: removed by the option, then orphaned up to a fixpoint.
        let mut dead: Vec<Vec<u32>> =
            all.iter().filter(|(_, node)| node.removed).map(|(path, _)| path.clone()).collect();
        loop {
            let alive_now = |path: &[u32]| !dead.iter().any(|gone| path.starts_with(gone));
            let orphaned: Vec<Vec<u32>> = all
                .iter()
                .filter(|(path, node)| {
                    alive_now(path)
                        && node
                            .reference
                            .as_ref()
                            .is_some_and(|ids| resolves(&nodes, &alive_now, ids).is_none())
                })
                .map(|(path, _)| path.clone())
                .collect();
            if orphaned.is_empty() {
                break;
            }
            dead.extend(orphaned);
        }
        let alive = |path: &[u32]| !dead.iter().any(|gone| path.starts_with(gone));
        let want = expected(&nodes, &mut Vec::new(), &alive, &nodes);
        let got = seen(&set, content(&set));
        prop_assert_eq!(got, want);
    }
}
