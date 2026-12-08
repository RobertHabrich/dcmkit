//! The by-reference relationships of a content tree cleaned by the Clean Structured Content
//! Option (PS3.15 §E.3.4): each Referenced Content Item Identifier (0040,DB73) made to point at
//! the Content Item it pointed at before, or removed with its item where that item is gone
//! (PS3.3 §C.17.3.2.5).
//!
//! A Content Item is identified by its position: the item numbers, from 1, of the Content
//! Sequence (0040,A730) items on the by-value path from the root, the root itself being `1`
//! (PS3.3 §C.17.3.2.5, Table C.17-6). While a tree is cleaned, a [`Tree`] records which of its
//! Content Items, by their original positions, the cleaning removed; once it is cleaned, every
//! identifier left in it is resolved against the original tree and renumbered for the new one.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ptr;

use dcmkit_core::Vr;
use dcmkit_dictionary::tags;
use dcmkit_object::{DataElement, Dataset, Value};

use super::{DeidError, replace};

/// A Content Item of the original tree: what became of it, and its children, in order.
#[derive(Debug, Default)]
struct Node {
    /// The cleaning removed it.
    removed: bool,
    /// The repair removed it: a by-reference Content Item whose target is gone.
    orphaned: bool,
    /// Its position among its siblings in the repaired tree, from 1, once numbered.
    number: u32,
    /// Its children that the cleaning went through: all of them, unless it was removed.
    children: Vec<Node>,
}

impl Node {
    /// Whether it is in the repaired tree, as far as its own sequence goes.
    fn stays(&self) -> bool {
        !self.removed && !self.orphaned
    }

    /// Whether the cleaning removed a Content Item below it.
    fn lost_any(&self) -> bool {
        self.children
            .iter()
            .any(|child| child.removed || child.lost_any())
    }

    /// Numbers the children that stay, at every depth.
    fn number(&mut self) {
        let mut number = 0_u32;
        for child in &mut self.children {
            if child.stays() {
                number = number.saturating_add(1);
                child.number = number;
            }
            child.number();
        }
    }
}

/// The index of the 1-based `position`; `None` for 0.
fn index(position: u32) -> Option<usize> {
    usize::try_from(position.checked_sub(1)?).ok()
}

/// The address of `dataset`, to tell which data set or item is gone through.
fn address(dataset: &Dataset<'_>) -> *const () {
    ptr::from_ref(dataset).cast()
}

/// A content tree being cleaned: the data sets and items being gone through on the path to the
/// Content Item at hand, root first, each with the Content Items found below it so far.
#[derive(Debug)]
pub(super) struct Tree {
    open: Vec<(*const (), Node)>,
    /// The cleaning removed a Content Sequence of the tree that was not read as items: Content
    /// Items went that no [`Node`] records.
    pruned: bool,
}

impl Tree {
    /// A tree whose root is `root`, the data set or item holding the outermost Content Sequence.
    pub(super) fn new(root: &Dataset<'_>) -> Tree {
        Tree {
            open: vec![(address(root), Node::default())],
            pruned: false,
        }
    }

    /// Whether `dataset` is the root or the Content Item gone through at the deepest level, so
    /// that the items of its Content Sequence are Content Items of the tree; a Content Sequence
    /// elsewhere inside the tree, such as in a Content Item Modifier Sequence (0040,0441) item,
    /// holds no position (PS3.3 §C.17.3.2.5).
    pub(super) fn holds_positions(&self, dataset: &Dataset<'_>) -> bool {
        // Sound because an item is neither moved nor rebuilt between `enter` and the nested
        // `content_items` that asks: both see it in place, borrowed mutably throughout, and its
        // address is popped by `leave` before its sequence changes.
        self.open
            .last()
            .is_some_and(|(at, _)| ptr::eq(*at, address(dataset)))
    }

    /// The next Content Item of the deepest level, `item`, is gone through.
    pub(super) fn enter(&mut self, item: &Dataset<'_>) {
        self.open.push((address(item), Node::default()));
    }

    /// The Content Item [`enter`](Self::enter)ed last is done, `kept` or removed.
    pub(super) fn leave(&mut self, kept: bool) {
        if self.open.len() < 2 {
            return;
        }
        if let Some((_, mut node)) = self.open.pop() {
            node.removed = !kept;
            if let Some((_, parent)) = self.open.last_mut() {
                parent.children.push(node);
            }
        }
    }

    /// The cleaning removes a Content Sequence of the tree that was not read as items.
    pub(super) fn prune(&mut self) {
        self.pruned = true;
    }

    /// Repairs the by-reference relationships of the tree, cleaned, whose root is `root`
    /// (PS3.3 §C.17.3.2.5). Where the cleaning removed no Content Item, nothing changes.
    /// Otherwise, each Referenced Content Item Identifier (0040,DB73) in the tree is resolved
    /// against the original tree:
    /// - one that resolves to a Content Item still there is renumbered to its new position;
    /// - one whose target is gone, or that does not resolve (not read as UL values, a first value
    ///   other than 1, a 0, a position beyond the original tree), is removed with the item that
    ///   holds it, since renumbering it is unsafe. Where that item is a by-reference Content Item,
    ///   its removal shifts positions in turn, and may leave other references pointing nowhere:
    ///   those go too, up to a fixpoint.
    ///
    /// Fails with [`DeidError::Deferred`] before anything is changed if an identifier is left
    /// unread.
    pub(super) fn repair(mut self, root: &mut Dataset<'_>) -> Result<(), DeidError> {
        let Some((_, mut tree)) = self.open.drain(..).next() else {
            return Ok(());
        };
        if !self.pruned && !tree.lost_any() {
            return Ok(());
        }
        let mut references = Vec::new();
        collect(root, &tree, &mut Vec::new(), &mut references)?;
        orphan(&mut tree, &references);
        tree.number();
        rewrite(root, &tree, &tree, true)
    }
}

/// A by-reference Content Item: its original position, and its identifier.
type Reference = (Vec<u32>, Vec<u32>);

/// The Referenced Content Item Identifier of `item`, if any: its values, none if they cannot be
/// read as UL values, which no Content Item has. Of VR UL, a whole number of values; of VR UN,
/// the bytes as little-endian values if a whole number of them (a big-endian value so misread
/// has a first value other than 1, and resolves to nothing either).
fn identifier(item: &Dataset<'_>) -> Result<Option<Vec<u32>>, DeidError> {
    let tag = tags::REFERENCED_CONTENT_ITEM_IDENTIFIER;
    let Some(element) = item.get(tag) else {
        return Ok(None);
    };
    if element.is_deferred() {
        return Err(DeidError::Deferred { tag });
    }
    let values = match element.vr {
        Vr::Ul => element.as_u32s().ok().map(Cow::into_owned),
        Vr::Un => element
            .value_bytes()
            .filter(|bytes| bytes.len().is_multiple_of(4))
            .and_then(|bytes| {
                bytes
                    .chunks_exact(4)
                    .map(|value| <[u8; 4]>::try_from(value).map(u32::from_le_bytes))
                    .collect::<Result<Vec<u32>, _>>()
                    .ok()
            }),
        _ => None,
    };
    Ok(Some(values.unwrap_or_default()))
}

/// The tags of the sequences of `dataset` read as items, its Content Sequence left out if
/// `positions`.
fn sequences(dataset: &Dataset<'_>, positions: bool) -> Vec<dcmkit_core::Tag> {
    dataset
        .iter()
        .filter(|element| matches!(element.value, Value::Sequence(_)))
        .map(|element| element.tag)
        .filter(|&tag| !(positions && tag == tags::CONTENT_SEQUENCE))
        .collect()
}

/// Fails with [`DeidError::Deferred`] if an identifier in an item nested in `dataset`, outside
/// its Content Sequence if `positions`, is left unread.
fn check_nested(dataset: &Dataset<'_>, positions: bool) -> Result<(), DeidError> {
    for tag in sequences(dataset, positions) {
        for item in dataset.get(tag).and_then(DataElement::items).unwrap_or(&[]) {
            identifier(item)?;
            check_nested(item, false)?;
        }
    }
    Ok(())
}

/// The by-reference Content Items of the cleaned `item`, whose node is `node` at the original
/// position `path` (the root if empty), and of its descendants, added to `references`.
fn collect(
    item: &Dataset<'_>,
    node: &Node,
    path: &mut Vec<u32>,
    references: &mut Vec<Reference>,
) -> Result<(), DeidError> {
    if !path.is_empty() {
        if let Some(identifier) = identifier(item)? {
            references.push((path.clone(), identifier));
        }
        check_nested(item, true)?;
    }
    let children = item
        .get(tags::CONTENT_SEQUENCE)
        .and_then(DataElement::items)
        .unwrap_or(&[]);
    let kept = (1_u32..)
        .zip(&node.children)
        .filter(|(_, child)| !child.removed);
    for (child, (position, node)) in children.iter().zip(kept) {
        path.push(position);
        collect(child, node, path, references)?;
        path.pop();
    }
    Ok(())
}

/// The original position of the Content Item `identifier` points at, below the root, if it is
/// in the tree as it stands.
fn resolve<'i>(tree: &Node, identifier: &'i [u32]) -> Option<&'i [u32]> {
    let (&1, path) = identifier.split_first()? else {
        return None;
    };
    let mut node = tree;
    for &position in path {
        node = node.children.get(index(position)?)?;
        if !node.stays() {
            return None;
        }
    }
    Some(path)
}

/// Marks as orphaned each by-reference Content Item of `references` whose target is gone, up to
/// a fixpoint: each one removed takes the Content Items below it, which other references may
/// point at.
fn orphan(tree: &mut Node, references: &[Reference]) {
    let mut by_target: BTreeMap<Vec<u32>, Vec<usize>> = BTreeMap::new();
    let mut dangling = Vec::new();
    for (index, (_, identifier)) in references.iter().enumerate() {
        match resolve(tree, identifier) {
            Some(target) => by_target.entry(target.to_vec()).or_default().push(index),
            None => dangling.push(index),
        }
    }
    while let Some(reference) = dangling.pop() {
        let Some((holder, _)) = references.get(reference) else {
            continue;
        };
        if !orphan_at(tree, holder) {
            continue;
        }
        // The references to the holder or below it point nowhere now.
        let below: Vec<Vec<u32>> = by_target
            .range(holder.clone()..)
            .map(|(target, _)| target)
            .take_while(|target| target.starts_with(holder))
            .cloned()
            .collect();
        for target in below {
            if let Some(references) = by_target.remove(&target) {
                dangling.extend(references);
            }
        }
    }
}

/// Marks the Content Item at the original position `path` orphaned; `false` if it, or one above
/// it, is gone already.
fn orphan_at(tree: &mut Node, path: &[u32]) -> bool {
    let mut node = tree;
    for &position in path {
        match index(position).and_then(|index| node.children.get_mut(index)) {
            Some(child) if child.stays() => node = child,
            _ => return false,
        }
    }
    node.orphaned = true;
    true
}

/// `identifier` in the repaired tree; `None` if what it points at is gone, or it does not
/// resolve.
fn renumbered(tree: &Node, identifier: &[u32]) -> Option<Vec<u32>> {
    let target = resolve(tree, identifier)?;
    let mut new = vec![1];
    let mut node = tree;
    for &position in target {
        node = node.children.get(index(position)?)?;
        new.push(node.number);
    }
    Some(new)
}

/// Renumbers the identifier of `item`, if it has one; whether `item` stays: not if what the
/// identifier points at is gone, or it does not resolve. The identifier keeps its VR.
fn renumber(tree: &Node, item: &mut Dataset<'_>) -> Result<bool, DeidError> {
    let tag = tags::REFERENCED_CONTENT_ITEM_IDENTIFIER;
    let Some(identifier) = identifier(item)? else {
        return Ok(true);
    };
    let Some(new) = renumbered(tree, &identifier) else {
        return Ok(false);
    };
    if new == identifier {
        return Ok(true);
    }
    let element = match item.get(tag).map(|element| element.vr) {
        Some(Vr::Ul) | None => DataElement::from_numbers(tag, Vr::Ul, &new)
            .map_err(|source| DeidError::Set { tag, source })?,
        Some(vr) => {
            let bytes: Vec<u8> = new.iter().flat_map(|value| value.to_le_bytes()).collect();
            DataElement::bytes(tag, vr, bytes)
        }
    };
    replace(item, element);
    Ok(true)
}

/// Repairs the identifiers in the items nested in `dataset`, outside its Content Sequence if
/// `positions`: an item whose identifier is renewed stays, one whose target is gone goes.
fn rewrite_nested(
    tree: &Node,
    dataset: &mut Dataset<'_>,
    positions: bool,
) -> Result<(), DeidError> {
    for tag in sequences(dataset, positions) {
        let mut index = 0;
        while let Some(item) = dataset.item_mut(tag, index) {
            if renumber(tree, item)? {
                rewrite_nested(tree, item, false)?;
                index += 1;
            } else {
                dataset
                    .remove_item(tag, index)
                    .map_err(|source| DeidError::Set { tag, source })?;
            }
        }
    }
    Ok(())
}

/// Repairs the cleaned `item`, whose node is `node` (the root if `root`), and its descendants:
/// the by-reference Content Items orphaned are removed, every other identifier renumbered.
fn rewrite(item: &mut Dataset<'_>, node: &Node, tree: &Node, root: bool) -> Result<(), DeidError> {
    if !root {
        // Not orphaned: by the fixpoint, an identifier here resolves.
        renumber(tree, item)?;
        rewrite_nested(tree, item, true)?;
    }
    let tag = tags::CONTENT_SEQUENCE;
    let mut index = 0;
    for child in node.children.iter().filter(|child| !child.removed) {
        if child.orphaned {
            item.remove_item(tag, index)
                .map_err(|source| DeidError::Set { tag, source })?;
        } else {
            if let Some(next) = item.item_mut(tag, index) {
                rewrite(next, child, tree, false)?;
            }
            index += 1;
        }
    }
    Ok(())
}
