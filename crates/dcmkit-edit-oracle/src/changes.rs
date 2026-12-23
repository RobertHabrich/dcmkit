//! What an edit made of a file, found by comparing input and output alone (REQ-PARSE-0014,
//! REQ-DEID-0005): for edits the oracle did not draw, such as those de-identification makes.
//!
//! Both are walked with the token reader; elements are paired by tag in each data set and item.
//! An element only in the input was removed, one only in the output inserted, one whose bytes
//! differ replaced — or, where both hold as many items, gone into item by item. The output must
//! then be the input with exactly those elements' bytes removed, replaced or inserted, and every
//! length field enclosing them adjusted by their total change in size: nothing else may differ.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use dcmkit::core::Tag;
use dcmkit::encoding::{ByteOrder, TransferSyntax};
use dcmkit::object::Origin;
use dcmkit::parser::{
    EditOptions, IllegalReason, ParseError, PathStep, ReadOptions, TagPath, read_file_recovering,
};

use crate::{
    META_START, Named, Node, Place, Set, dataset_stream, enclosing, file_ts, get, is_part10,
    layout, put, walk,
};

/// Which VR a replaced element may take in the output, under Explicit VR, as [`changes_with`]
/// checks it; under Implicit VR the header holds no VR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VrChanges {
    /// The VR read, as an edit that keeps the header has it: the strict check of [`changes`].
    #[default]
    Kept,
    /// The VR read, or UI: de-identification writes every UID it replaces as UI, whatever VR it
    /// was encoded with, and the edit rewrites the header
    /// ([`Edit::replace`](dcmkit::parser::Edit::replace)).
    ToUi,
}

/// What happened to an element, as [`changes`] finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeKind {
    /// In the input only.
    Removed,
    /// In both, its bytes different.
    Replaced,
    /// In the output only.
    Inserted,
}

/// An element an edit changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Where it is: the path of the element, as the edit names it.
    pub path: TagPath,
    /// Whether it is in the File Meta Information rather than the data set.
    pub meta: bool,
    /// What happened to it.
    pub kind: ChangeKind,
}

/// Where the parts of an input or output are.
struct Parts {
    part10: bool,
    /// Where the File Meta Information starts and ends, and its encoding.
    meta: Option<(usize, usize, TransferSyntax)>,
    /// Where the data set starts.
    dataset_start: usize,
    ts: TransferSyntax,
}

/// Lays out `bytes` as the editor takes them with `read` and `options`: a Part-10 file, its
/// File Meta Information found as [`layout`] finds it, or with [`ReadOptions::allow_raw`] a bare
/// data set, its leading group-0002 elements, if any, its File Meta Information.
fn parts(bytes: &[u8], read: &ReadOptions, options: &EditOptions) -> Result<Parts, String> {
    if is_part10(bytes) {
        let laid = layout(bytes).ok_or("no File Meta Information laid out")?;
        let ts = match laid.ts {
            Named::Supported(ts) => ts,
            Named::Missing => options
                .transfer_syntax
                .ok_or("no transfer syntax named, none given")?,
            Named::Unsupported => return Err("an unsupported transfer syntax".into()),
        };
        return Ok(Parts {
            part10: true,
            meta: Some((META_START, laid.meta_end, laid.meta_ts)),
            dataset_start: laid.meta_end,
            ts,
        });
    }
    if !read.allow_raw {
        return Err("not a Part-10 file".into());
    }
    let raw = ReadOptions::new().with_allow_raw(true);
    let given = options.transfer_syntax;
    let (first, inferred_ts) = match read_file_recovering(bytes, raw) {
        Ok(file) => match file.file.origin {
            Origin::Raw { inferred, .. } => (inferred, file.file.meta.transfer_syntax()),
            _ => return Err("read as a Part-10 file".into()),
        },
        Err(ParseError::UnrecognizedEncoding { .. }) => {
            let given = given.ok_or("a bare data set whose encoding does not infer")?;
            if given.is_deflated() {
                return Ok(Parts {
                    part10: false,
                    meta: None,
                    dataset_start: 0,
                    ts: given,
                });
            }
            (given, None)
        }
        Err(error) => return Err(format!("the bare data set does not read: {error}")),
    };
    // The leading group-0002 elements, in the encoding of the first elements.
    let leading = walk(bytes, 0, first);
    let mut meta_end = 0;
    for node in &leading.elements {
        if node.tag.group != 0x0002 {
            break;
        }
        meta_end = node.end.ok_or("a group-0002 element cut short")?;
    }
    let declared = leading
        .get(dcmkit::dictionary::tags::TRANSFER_SYNTAX_UID)
        .filter(|_| meta_end > 0)
        .and_then(|node| bytes.get(node.value_start..node.end?))
        .and_then(|value| std::str::from_utf8(value).ok())
        .map(|uid| uid.trim_end_matches(['\0', ' ']))
        .filter(|uid| !uid.is_empty());
    let ts = match declared {
        Some(uid) => TransferSyntax::from_uid(uid).ok_or("an unsupported transfer syntax")?,
        None => given
            .or(inferred_ts)
            .ok_or("no transfer syntax for the bare data set")?,
    };
    Ok(Parts {
        part10: false,
        meta: (meta_end > 0).then_some((0, meta_end, first)),
        dataset_start: meta_end,
        ts,
    })
}

/// The transfer syntax the editor is to be given for the Part-10 file `bytes`, as the oracle
/// gives it: where its File Meta Information names none, the one the reader infers for its data
/// set alone. `None` where it names one, or none is inferred.
#[must_use]
pub fn given_transfer_syntax(bytes: &[u8]) -> Option<TransferSyntax> {
    let laid = layout(bytes)?;
    match file_ts(bytes, &laid)? {
        (ts, true) => Some(ts),
        (_, false) => None,
    }
}

/// Compares `input` with `output`, the editor's answer to edits of it, read with `read` and
/// `options` as the editor read it, and gives the elements that changed: `Err` with what is wrong
/// unless the output is the input with only those elements removed, replaced or inserted, and
/// the length fields enclosing them adjusted — of each defined-length sequence and item, and the
/// Group Length (gggg,0000) of the group concerned in each enclosing data set if there is one,
/// (0002,0000) for the File Meta Information (PS3.5 §7.2, §7.5; PS3.10 §7.1) — by their total
/// change in size.
///
/// The File Preamble of a Part-10 file may be zeroed, and nothing else of it changed. A
/// replacement keeps the element's header up to its length field: tag, and VR where explicit
/// ([`changes_with`] lets the VR change). A deflated data set (PS3.5 Annex A.5) is compared
/// inflated. Elements are paired by tag in each data set and item: one whose tag an earlier one in
/// the same data set has is not taken. A Group Length is a length field, not a change, except that
/// it may be removed with the last element of its group in its data set, when there is no group
/// left for it to count; one replaced, inserted, or removed from a group that stays is not taken.
///
/// # Errors
/// What is wrong, as a message: input or output not laid out, a data set that does not read to
/// its end, or bytes changed outside the changes found.
pub fn changes(
    input: &[u8],
    output: &[u8],
    read: &ReadOptions,
    options: &EditOptions,
) -> Result<Vec<Change>, String> {
    changes_with(input, output, read, options, VrChanges::Kept)
}

/// [`changes`], where under Explicit VR a replaced element may take the VR `vr` allows besides
/// the one read, its header then rewritten whole (PS3.5 §7.1.2).
///
/// # Errors
/// As [`changes`].
pub fn changes_with(
    input: &[u8],
    output: &[u8],
    read: &ReadOptions,
    options: &EditOptions,
    vr: VrChanges,
) -> Result<Vec<Change>, String> {
    let before = parts(input, read, options).map_err(|e| format!("input: {e}"))?;
    let after = parts(output, read, options).map_err(|e| format!("output: {e}"))?;
    if before.part10 != after.part10 {
        return Err("a Part-10 file on one side only".into());
    }
    if before.part10 {
        let preamble = output.get(..128).ok_or("no preamble")?;
        if preamble != &input[..128] && preamble.iter().any(|&b| b != 0) {
            return Err("the preamble changed, and is not zeroed".into());
        }
        if output.get(128..META_START) != input.get(128..META_START) {
            return Err("the DICM prefix changed".into());
        }
    }
    if before.ts != after.ts {
        return Err(format!(
            "the transfer syntax {:?} became {:?}",
            before.ts, after.ts
        ));
    }
    let mut found = Vec::new();
    match (before.meta, after.meta) {
        (Some((start, end, ts)), Some((out_start, out_end, out_ts))) => {
            if ts != out_ts || start != out_start {
                return Err("the File Meta Information moved or changed its encoding".into());
            }
            let ins = walk(&input[start..end], start, ts);
            let outs = walk(&output[start..out_end], start, ts);
            let streams = Streams {
                input,
                output,
                range: (start, end),
                out_range: (start, out_end),
                meta: true,
                vr,
            };
            found.extend(streams.compare(&ins, &outs)?);
        }
        (None, None) => {}
        _ => return Err("File Meta Information on one side only".into()),
    }
    let (in_stream, base) = dataset_stream(input, before.dataset_start, before.ts)
        .ok_or("the input data set does not inflate")?;
    let (out_stream, out_base) = dataset_stream(output, after.dataset_start, after.ts)
        .ok_or("the output data set does not inflate")?;
    let ins = walk(&in_stream[base..], base, before.ts);
    let outs = walk(&out_stream[out_base..], out_base, before.ts);
    let streams = Streams {
        input: &in_stream,
        output: &out_stream,
        range: (base, in_stream.len()),
        out_range: (out_base, out_stream.len()),
        meta: false,
        vr,
    };
    found.extend(streams.compare(&ins, &outs)?);
    Ok(found)
}

/// One element stream of input and output, and the parts of them it spans.
struct Streams<'s> {
    input: &'s [u8],
    output: &'s [u8],
    range: (usize, usize),
    out_range: (usize, usize),
    meta: bool,
    /// The VRs a replaced element may take.
    vr: VrChanges,
}

/// Bytes of the output that take the place of `len` input bytes at `at`.
struct Patch {
    at: usize,
    len: usize,
    bytes: Vec<u8>,
    /// The order patches at one offset go in: an insertion before what is replaced there, a
    /// deeper insertion first (it ends an item that ends there), then by tag.
    order: (bool, Reverse<usize>, Tag),
}

/// What [`Streams::diff`] collects.
#[derive(Default)]
struct Found {
    patches: Vec<Patch>,
    /// Each length field to adjust, with its byte order and the total change it encloses.
    fields: BTreeMap<usize, (ByteOrder, i64)>,
    changes: Vec<Change>,
    /// Where each Group Length removed with its group starts: no field to adjust.
    group_lengths: Vec<usize>,
}

impl Streams<'_> {
    /// The changes from `ins` to `outs`, checked: the input with them applied must be the output.
    fn compare(&self, ins: &Set, outs: &Set) -> Result<Vec<Change>, String> {
        if ins.end.is_none() || outs.end.is_none() {
            return Err(format!(
                "a stream does not read to its end (meta: {})",
                self.meta
            ));
        }
        let mut found = Found::default();
        let place = Place {
            path: Vec::new(),
            levels: Vec::new(),
            set: ins,
        };
        self.diff(&place, outs, &mut found)?;
        let expected = self.apply(&found)?;
        let actual = &self.output[self.out_range.0..self.out_range.1];
        if expected != actual {
            let at = expected
                .iter()
                .zip(actual)
                .position(|(a, b)| a != b)
                .unwrap_or(expected.len().min(actual.len()));
            return Err(format!(
                "the output differs from the input outside the changes found ({} of them), at \
                 byte {} of the {} (lengths {} and {})",
                found.changes.len(),
                at + self.out_range.0,
                if self.meta {
                    "File Meta Information"
                } else {
                    "data set"
                },
                expected.len(),
                actual.len()
            ));
        }
        Ok(found.changes)
    }

    /// Pairs the elements of `place`'s set with those of `outs` by tag, collecting what changed.
    fn diff<'t>(&self, place: &Place<'t>, outs: &'t Set, found: &mut Found) -> Result<(), String> {
        let ins = place.set;
        let by_tag = |set: &'t Set| -> Result<BTreeMap<Tag, &'t Node>, String> {
            let mut map = BTreeMap::new();
            for node in &set.elements {
                if map.insert(node.tag, node).is_some() {
                    return Err(format!("{} twice in one data set", node.tag));
                }
            }
            Ok(map)
        };
        let (before, after) = (by_tag(ins)?, by_tag(outs)?);
        self.emptied(place, &before, &after, found)?;
        let tags: BTreeSet<Tag> = before.keys().chain(after.keys()).copied().collect();
        for tag in tags.into_iter().filter(|tag| !tag.is_group_length()) {
            let mut path = place.path.clone();
            path.push(PathStep::element(tag));
            let change = |kind| Change {
                path: TagPath::new(path.clone()),
                meta: self.meta,
                kind,
            };
            match (before.get(&tag), after.get(&tag)) {
                (Some(node), None) => {
                    let (start, end) = (node.start, node.end.ok_or("an element cut short")?);
                    self.adjust(place, tag, -signed(end - start), found)?;
                    found.patches.push(Patch {
                        at: start,
                        len: end - start,
                        bytes: Vec::new(),
                        order: (true, Reverse(0), tag),
                    });
                    found.changes.push(change(ChangeKind::Removed));
                }
                (None, Some(new)) => {
                    let at = match ins.elements.iter().find(|node| node.tag > tag) {
                        Some(next) => next.start,
                        None => ins.end.ok_or("a data set cut short")?,
                    };
                    let bytes = self.output_span(new)?.to_vec();
                    self.adjust(place, tag, signed(bytes.len()), found)?;
                    found.patches.push(Patch {
                        at,
                        len: 0,
                        bytes,
                        order: (false, Reverse(place.levels.len()), tag),
                    });
                    found.changes.push(change(ChangeKind::Inserted));
                }
                (Some(old), Some(new)) => {
                    let old_bytes = self.input_span(old)?;
                    let new_bytes = self.output_span(new)?;
                    if old_bytes == new_bytes {
                        continue;
                    }
                    if let (Some(old_items), Some(new_items)) = (&old.items, &new.items)
                        && old_items.len() == new_items.len()
                    {
                        for (index, (old_item, new_item)) in
                            old_items.iter().zip(new_items).enumerate()
                        {
                            let mut levels = place.levels.clone();
                            levels.push((ins, *old, old_item));
                            let mut item_path = place.path.clone();
                            item_path.push(PathStep::item(tag, index));
                            let inner = Place {
                                path: item_path,
                                levels,
                                set: &old_item.set,
                            };
                            self.diff(&inner, &new_item.set, found)?;
                        }
                        continue;
                    }
                    // The header up to the length field stays: tag, and VR where explicit, but
                    // for a VR `self.vr` allows, the header rewritten (`Edit::replace`).
                    let kept = if ins.implicit { 4 } else { 6 };
                    let to_ui = self.vr == VrChanges::ToUi
                        && !ins.implicit
                        && new_bytes.get(4..6) == Some(&b"UI"[..]);
                    let header = if to_ui { 4 } else { kept };
                    if old_bytes.get(..header) != new_bytes.get(..header) {
                        return Err(format!(
                            "{}: the header changed",
                            change(ChangeKind::Replaced).path
                        ));
                    }
                    let delta = signed(new_bytes.len()) - signed(old_bytes.len());
                    self.adjust(place, tag, delta, found)?;
                    found.patches.push(Patch {
                        at: old.start,
                        len: old_bytes.len(),
                        bytes: new_bytes.to_vec(),
                        order: (true, Reverse(0), tag),
                    });
                    found.changes.push(change(ChangeKind::Replaced));
                }
                (None, None) => {}
            }
        }
        Ok(())
    }

    /// Collects the Group Lengths of `before`, the data set of `place`, that went with the last
    /// element of their group: no length field of what is left. So may one of a group a stored data
    /// set shall not hold ([`IllegalReason`]), such as group 0000, that was alone in its group: the
    /// group went whole (#179). Any other stays, adjusted.
    fn emptied(
        &self,
        place: &Place<'_>,
        before: &BTreeMap<Tag, &Node>,
        after: &BTreeMap<Tag, &Node>,
        found: &mut Found,
    ) -> Result<(), String> {
        for (&tag, node) in before.iter().filter(|(tag, _)| tag.is_group_length()) {
            if after.contains_key(&tag) {
                continue;
            }
            let group = |set: &BTreeMap<Tag, &Node>| {
                set.keys()
                    .any(|other| other.group == tag.group && !other.is_group_length())
            };
            let whole = !self.meta && IllegalReason::of(tag).is_some();
            if group(after) || !(group(before) || whole) {
                return Err(format!(
                    "{tag} removed, its group not emptied (meta: {})",
                    self.meta
                ));
            }
            let end = node.end.ok_or("a Group Length cut short")?;
            found.group_lengths.push(node.start);
            found.patches.push(Patch {
                at: node.start,
                len: end - node.start,
                bytes: Vec::new(),
                order: (true, Reverse(0), tag),
            });
            let mut path = place.path.clone();
            path.push(PathStep::element(tag));
            found.changes.push(Change {
                path: TagPath::new(path),
                meta: self.meta,
                kind: ChangeKind::Removed,
            });
            self.adjust(place, tag, -signed(end - node.start), found)?;
        }
        Ok(())
    }

    /// Adds `delta` to each length field enclosing a change of `tag` in `place`.
    fn adjust(
        &self,
        place: &Place<'_>,
        tag: Tag,
        delta: i64,
        found: &mut Found,
    ) -> Result<(), String> {
        if delta == 0 {
            return Ok(());
        }
        let fields = enclosing(place, tag, &found.group_lengths, self.meta)
            .map_err(|at| format!("the Group Length at {at} is not a 4-byte UL"))?;
        for (at, order) in fields {
            found.fields.entry(at).or_insert((order, 0)).1 += delta;
        }
        Ok(())
    }

    fn input_span(&self, node: &Node) -> Result<&[u8], String> {
        let end = node.end.ok_or("an input element cut short")?;
        self.input
            .get(node.start..end)
            .ok_or_else(|| "an input element out of range".into())
    }

    fn output_span(&self, node: &Node) -> Result<&[u8], String> {
        let end = node.end.ok_or("an output element cut short")?;
        self.output
            .get(node.start..end)
            .ok_or_else(|| "an output element out of range".into())
    }

    /// The input's part with `found` applied: its length fields adjusted, its patches made.
    fn apply(&self, found: &Found) -> Result<Vec<u8>, String> {
        let mut input = self.input.to_vec();
        for (&at, &(order, delta)) in &found.fields {
            let adjusted = i64::from(get(&input, at, order)) + delta;
            let value = u32::try_from(adjusted)
                .ok()
                .filter(|&value| value != u32::MAX)
                .ok_or(format!("the length at {at} leaves its range"))?;
            put(&mut input, at, 4, order, value);
        }
        let mut patches: Vec<&Patch> = found.patches.iter().collect();
        patches.sort_by_key(|patch| (patch.at, patch.order));
        let (start, end) = self.range;
        let mut out = Vec::with_capacity(end - start);
        let mut cursor = start;
        for patch in patches {
            if patch.at < cursor {
                return Err(format!("changes overlap at byte {}", patch.at));
            }
            out.extend_from_slice(&input[cursor..patch.at]);
            out.extend_from_slice(&patch.bytes);
            cursor = patch.at + patch.len;
        }
        out.extend_from_slice(&input[cursor..end]);
        Ok(out)
    }
}

fn signed(count: usize) -> i64 {
    i64::try_from(count).expect("fits")
}
