//! Minimal-change editing, property-tested (REQ-PARSE-0014): a random edit — replace, remove,
//! insert, at any depth, of the data set or the File Meta Information — of a real file changes
//! only the element edited and the length fields enclosing it, by exactly the change in size;
//! several edits at once change each length they share by the sum of theirs; and with no edit, or
//! an edit that changes nothing, the file comes back byte for byte.
//!
//! The files are the fuzzers' committed seeds (`fuzz/seeds/`), which cover every encoding the
//! reader handles, and the conformance corpus where its cache is found: `$CORPUS_DIR`, or else
//! `target/corpus` of this checkout. A worktree's own `target/corpus` is normally empty, and a
//! missing cache is no failure — the test then edits the seeds only, says so on stderr, and
//! passes — so the corpus is exercised only with `CORPUS_DIR` set (e.g. to the main checkout's
//! `target/corpus`) or in the checkout that holds the cache (`cargo xtask corpus fetch`). Each
//! file may be taken with non-conformant encodings injected first: an unexpected VR, an odd value
//! length.
//!
//! The check does not trust the editor: it walks input and output with the token reader itself,
//! works out which length fields enclose the edit, and compares the bytes.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use dicom_core::{Tag, Vr};
use dicom_dictionary::tags;
use dicom_encoding::{
    ByteOrder, Length, TransferSyntax, deflate, inflate, padding_for, swap_value_bytes,
    swap_word_size, uses_long_length_form,
};
use dicom_object::{DataElement, Dataset, Value};
use dicom_parser::{
    Edit, EditError, PathStep, ReadOptions, TagPath, Token, TokenReader, edit_file,
};
use proptest::prelude::*;
use proptest::sample::Index;

/// Corpus files larger than this are left out, to keep a case quick.
const MAX_CORPUS_FILE: u64 = 2 * 1024 * 1024;
/// Where the File Meta Information starts, and where its Group Length's value is.
const META_START: usize = 132;
const META_GROUP_LENGTH_VALUE: usize = 140;

// ---- The files -------------------------------------------------------------------------------

/// The committed seeds, whole: every Part-10 one.
static SEEDS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}; run `cargo xtask fuzz-seeds`", dir.display()))
        .map(|entry| entry.expect("listed").path())
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| std::fs::read(path).expect("readable"))
        .filter(|bytes| is_part10(bytes))
        .collect()
});

/// The corpus files in the cache, if there is one, up to [`MAX_CORPUS_FILE`]; read when drawn.
static CORPUS: LazyLock<Vec<PathBuf>> = LazyLock::new(|| {
    if cfg!(miri) {
        return Vec::new();
    }
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    let Ok(listing) = std::fs::read_dir(&dir) else {
        eprintln!(
            "no corpus cache at {}: editing the seeds only",
            dir.display()
        );
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = listing
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= MAX_CORPUS_FILE)
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
});

fn is_part10(bytes: &[u8]) -> bool {
    bytes.get(128..132) == Some(b"DICM")
}

/// File `index` of the pool, seeds first, if it is a Part-10 file.
fn file(index: usize) -> Option<Vec<u8>> {
    let bytes = match index.checked_sub(SEEDS.len()) {
        None => SEEDS[index].clone(),
        Some(corpus) => std::fs::read(&CORPUS[corpus]).ok()?,
    };
    is_part10(&bytes).then_some(bytes)
}

fn pool_len() -> usize {
    SEEDS.len() + CORPUS.len()
}

// ---- What the token reader finds in a file ---------------------------------------------------

/// A data set as the token reader yields it, with where everything is.
#[derive(Debug)]
struct Set {
    order: ByteOrder,
    implicit: bool,
    elements: Vec<Node>,
    /// Where an element appended goes; `None` if the stream stops inside it.
    end: Option<usize>,
}

#[derive(Debug)]
struct Node {
    tag: Tag,
    vr: Vr,
    start: usize,
    value_start: usize,
    length: Length,
    end: Option<usize>,
    items: Option<Vec<Item>>,
    fragments: bool,
}

#[derive(Debug)]
struct Item {
    start: usize,
    defined: bool,
    set: Set,
}

impl Set {
    fn get(&self, tag: Tag) -> Option<&Node> {
        self.elements.iter().find(|node| node.tag == tag)
    }

    fn transfer_syntax(&self) -> TransferSyntax {
        match (self.implicit, self.order) {
            (true, _) => TransferSyntax::ImplicitVrLittleEndian,
            (false, ByteOrder::BigEndian) => TransferSyntax::ExplicitVrBigEndian,
            (false, ByteOrder::LittleEndian) => TransferSyntax::ExplicitVrLittleEndian,
        }
    }
}

fn offset(position: u64) -> usize {
    usize::try_from(position).expect("fits")
}

/// Walks the stream `bytes` in `ts`, whose offsets are those of `base` onwards, into its data
/// set, as far as it reads.
fn walk(bytes: &[u8], base: usize, ts: TransferSyntax) -> Set {
    let base = u64::try_from(base).expect("fits");
    let mut reader = TokenReader::with_base_offset(bytes, ts, base);
    let order = ts.byte_order();
    let (set, _) = read_set(&mut reader, order, !ts.is_explicit_vr());
    set
}

/// Reads a data set up to the end of its item or the stream; `false` if it stops at a defect.
fn read_set(reader: &mut TokenReader<'_>, order: ByteOrder, implicit: bool) -> (Set, bool) {
    let mut set = Set {
        order,
        implicit,
        elements: Vec::new(),
        end: None,
    };
    loop {
        if reader.skip_value().is_err() {
            return (set, false);
        }
        let at = offset(reader.position());
        match reader.next_token() {
            Ok(None) => {
                set.end = Some(at);
                return (set, true);
            }
            Ok(Some(Token::ItemEnd { offset: end })) => {
                set.end = Some(offset(end));
                return (set, true);
            }
            Ok(Some(Token::Element {
                offset: start,
                header,
            })) => {
                let value_start = offset(reader.position());
                let mut node = Node {
                    tag: header.tag,
                    vr: header.vr,
                    start: offset(start),
                    value_start,
                    length: header.length,
                    end: None,
                    items: None,
                    fragments: false,
                };
                let complete = match (header.vr, header.length) {
                    (Vr::Sq, _) | (Vr::Un, Length::Undefined) => {
                        let un = header.vr == Vr::Un;
                        let (items, end) = if un {
                            read_items(reader, ByteOrder::LittleEndian, true, header.length)
                        } else {
                            read_items(reader, order, implicit, header.length)
                        };
                        node.items = Some(items);
                        node.end = end;
                        end.is_some()
                    }
                    (_, Length::Defined(n)) => {
                        node.end = Some(value_start + offset(u64::from(n)));
                        true
                    }
                    (_, Length::Undefined) => {
                        node.fragments = true;
                        node.end = loop {
                            match reader.next_token() {
                                Ok(Some(Token::SequenceEnd { offset: end })) => {
                                    break Some(offset(end) + 8);
                                }
                                Ok(Some(_)) => {}
                                Ok(None) | Err(_) => break None,
                            }
                        };
                        node.end.is_some()
                    }
                };
                set.elements.push(node);
                if !complete {
                    return (set, false);
                }
            }
            Ok(Some(_)) | Err(_) => return (set, false),
        }
    }
}

/// Reads the items of a sequence of `length`, and where it ends, if it does.
fn read_items(
    reader: &mut TokenReader<'_>,
    order: ByteOrder,
    implicit: bool,
    length: Length,
) -> (Vec<Item>, Option<usize>) {
    let mut items = Vec::new();
    loop {
        match reader.next_token() {
            Ok(Some(Token::ItemStart {
                offset: start,
                length: item_length,
            })) => {
                let (set, complete) = read_set(reader, order, implicit);
                items.push(Item {
                    start: offset(start),
                    defined: item_length != Length::Undefined,
                    set,
                });
                if !complete {
                    return (items, None);
                }
            }
            Ok(Some(Token::SequenceEnd { offset: end })) => {
                let end = offset(end);
                return (
                    items,
                    Some(if length == Length::Undefined {
                        end + 8
                    } else {
                        end
                    }),
                );
            }
            Ok(_) | Err(_) => return (items, None),
        }
    }
}

/// The File Meta Information's end and the transfer syntax it names, if supported.
fn layout(bytes: &[u8]) -> Option<(usize, TransferSyntax)> {
    let group_length: [u8; 4] = bytes.get(META_GROUP_LENGTH_VALUE..144)?.try_into().ok()?;
    let meta_end = 144 + usize::try_from(u32::from_le_bytes(group_length)).ok()?;
    let meta = walk(
        bytes.get(META_START..meta_end)?,
        META_START,
        TransferSyntax::ExplicitVrLittleEndian,
    );
    let node = meta.get(tags::TRANSFER_SYNTAX_UID)?;
    let value = bytes.get(node.value_start..node.end?)?;
    let uid = std::str::from_utf8(value)
        .ok()?
        .trim_end_matches(['\0', ' ']);
    Some((meta_end, TransferSyntax::from_uid(uid)?))
}

/// The data set stream of a file: its bytes, and the offset of its first byte in the
/// coordinates the editor reports (the file's, or the inflated stream's).
fn dataset_stream(bytes: &[u8], meta_end: usize, ts: TransferSyntax) -> Option<(Vec<u8>, usize)> {
    let tail = bytes.get(meta_end..)?;
    if ts.is_deflated() {
        Some((inflate(tail, 64 * 1024 * 1024).ok()?, 0))
    } else {
        Some((bytes.to_vec(), meta_end))
    }
}

// ---- Injected non-conformance ------------------------------------------------------------------

/// `bytes` with non-conformant encodings injected at its top level, chosen by `seed`: some
/// elements given another VR of the short form (explicit VR only), and one even value cut to an
/// odd length, its length field and its group's Group Length made to agree.
fn inject(bytes: &[u8], seed: u64) -> Option<Vec<u8>> {
    let (meta_end, ts) = layout(bytes)?;
    let (mut stream, base) = dataset_stream(bytes, meta_end, ts)?;
    let set = walk(&stream[base..], base, ts);
    let plain: Vec<&Node> = set
        .elements
        .iter()
        .filter(|node| node.items.is_none() && !node.fragments && node.end.is_some())
        .filter(|node| !node.tag.is_group_length())
        .collect();
    if plain.is_empty() {
        return None;
    }
    let pick =
        |n: u64| plain[usize::try_from((seed >> (8 * n)) % 251).expect("small") % plain.len()];
    if ts.is_explicit_vr() {
        for n in 0..2 {
            let node = pick(n);
            if !uses_long_length_form(node.vr) {
                let other: &[u8; 2] = if node.vr == Vr::Lo { b"SH" } else { b"LO" };
                stream[node.start + 4..node.start + 6].copy_from_slice(other);
            }
        }
    }
    let node = pick(3);
    let length = node.length.defined()?;
    if length >= 2 && length % 2 == 0 {
        let short = ts.is_explicit_vr() && node.value_start - node.start == 8;
        let field = if short {
            node.value_start - 2
        } else {
            node.value_start - 4
        };
        put(
            &mut stream,
            field,
            if short { 2 } else { 4 },
            ts.byte_order(),
            length - 1,
        );
        if let Some(group_length) = set.get(Tag::new(node.tag.group, 0))
            && group_length.length == Length::Defined(4)
        {
            let at = group_length.value_start;
            let value = get(&stream, at, ts.byte_order());
            put(&mut stream, at, 4, ts.byte_order(), value.wrapping_sub(1));
        }
        stream.remove(node.end? - 1);
    }
    Some(if ts.is_deflated() {
        [&bytes[..meta_end], &deflate(&stream)].concat()
    } else {
        stream
    })
}

fn get(bytes: &[u8], at: usize, order: ByteOrder) -> u32 {
    let field: [u8; 4] = bytes[at..at + 4].try_into().expect("four bytes");
    match order {
        ByteOrder::LittleEndian => u32::from_le_bytes(field),
        ByteOrder::BigEndian => u32::from_be_bytes(field),
    }
}

fn put(bytes: &mut [u8], at: usize, width: usize, order: ByteOrder, value: u32) {
    let field = match (order, width) {
        (ByteOrder::LittleEndian, 2) => u16::try_from(value).expect("short").to_le_bytes().to_vec(),
        (ByteOrder::BigEndian, 2) => u16::try_from(value).expect("short").to_be_bytes().to_vec(),
        (ByteOrder::LittleEndian, _) => value.to_le_bytes().to_vec(),
        (ByteOrder::BigEndian, _) => value.to_be_bytes().to_vec(),
    };
    bytes[at..at + width].copy_from_slice(&field);
}

// ---- Edits, and what they must do ------------------------------------------------------------

/// What a drawn edit does, before it is aimed at a file.
#[derive(Debug, Clone)]
struct Draw {
    kind: u8,
    target: Index,
    value: Vec<u8>,
    tag: Index,
}

fn draw() -> impl Strategy<Value = Draw> {
    (
        0u8..4,
        any::<Index>(),
        prop::collection::vec(any::<u8>(), 0..24),
        any::<Index>(),
    )
        .prop_map(|(kind, target, value, tag)| Draw {
            kind,
            target,
            value,
            tag,
        })
}

/// An element somewhere in a set, with the levels enclosing it.
struct Place<'t> {
    path: Vec<PathStep>,
    /// The enclosing (set, sequence, item) levels, outermost first.
    levels: Vec<(&'t Set, &'t Node, &'t Item)>,
    set: &'t Set,
}

/// Every data set of `set`, at every depth, with the levels enclosing it.
fn places(set: &Set) -> Vec<Place<'_>> {
    let mut out = vec![Place {
        path: Vec::new(),
        levels: Vec::new(),
        set,
    }];
    let mut next = 0;
    while next < out.len() {
        let (path, levels, current) = (
            out[next].path.clone(),
            out[next].levels.clone(),
            out[next].set,
        );
        for node in &current.elements {
            for (index, item) in node.items.iter().flatten().enumerate() {
                let mut path = path.clone();
                path.extend([PathStep::Tag(node.tag), PathStep::Item(index)]);
                let mut levels = levels.clone();
                levels.push((current, node, item));
                out.push(Place {
                    path,
                    levels,
                    set: &item.set,
                });
            }
        }
        next += 1;
    }
    out
}

/// The dictionary's tags of one VR other than SQ, outside the File Meta group: real tags, as
/// an inserted element has.
static INSERTABLE: LazyLock<Vec<(Tag, Vr)>> = LazyLock::new(|| {
    dicom_dictionary::entries()
        .iter()
        .filter(|entry| entry.vrs.len() == 1 && entry.vrs[0] != Vr::Sq)
        .filter(|entry| entry.tag.group != 0x0002 && entry.tag.group != 0xFFFE)
        .filter(|entry| !entry.tag.is_group_length())
        .map(|entry| (entry.tag, entry.vrs[0]))
        .collect()
});

/// A value of `vr` made from `seed`: text for text VRs, whole 8-byte units for binary ones.
fn value_for(vr: Vr, seed: &[u8]) -> Vec<u8> {
    if swap_word_size(vr) > 1 {
        seed[..seed.len() / 8 * 8].to_vec()
    } else if matches!(vr, Vr::Ob | Vr::Un) {
        seed.to_vec()
    } else {
        seed.iter().map(|b| b'A' + b % 26).collect()
    }
}

/// `value` padded as the writer pads it (PS3.5 §6.2).
fn padded(vr: Vr, value: &[u8]) -> Vec<u8> {
    let mut out = value.to_vec();
    out.extend(padding_for(vr, value.len()).ok().flatten());
    out
}

/// The 4-byte fields enclosing an edit of `tag` in `place`, with their byte order: the Group
/// Length of the group concerned in each enclosing data set — (0002,0000) at the top of the File
/// Meta Information if `meta` — unless it is the element edited or one of `edited`, and every
/// defined length of an enclosing sequence or item. `Err` with the offset of a Group Length that
/// is not a 4-byte UL.
fn enclosing(
    place: &Place<'_>,
    tag: Tag,
    edited: &[usize],
    meta: bool,
) -> Result<Vec<(usize, ByteOrder)>, usize> {
    let mut fields = Vec::new();
    // The File Meta Information is bounded by (0002,0000), whatever the group edited in it.
    let concerned = |tag: Tag, top: bool| {
        if meta && top {
            (0x0002, tag == tags::FILE_META_INFORMATION_GROUP_LENGTH)
        } else {
            (tag.group, tag.is_group_length())
        }
    };
    let group_length = |set: &Set, (group, is_self): (u16, bool), fields: &mut Vec<_>| {
        if is_self {
            return Ok(());
        }
        match set.get(Tag::new(group, 0)) {
            Some(node) if edited.contains(&node.start) => Ok(()),
            Some(node) if node.vr == Vr::Ul && node.length == Length::Defined(4) => {
                fields.push((node.value_start, set.order));
                Ok(())
            }
            Some(node) => Err(node.start),
            None => Ok(()),
        }
    };
    group_length(
        place.set,
        concerned(tag, place.levels.is_empty()),
        &mut fields,
    )?;
    for (depth, (set, sequence, item)) in place.levels.iter().enumerate() {
        group_length(set, concerned(sequence.tag, depth == 0), &mut fields)?;
        if sequence.length != Length::Undefined {
            fields.push((sequence.value_start - 4, set.order));
        }
        if item.defined {
            fields.push((item.start + 4, item.set.order));
        }
    }
    Ok(fields)
}

/// What an edited element reads as afterwards.
#[derive(Debug)]
enum After {
    Removed,
    /// Its value as read, little endian.
    Value(Vec<u8>),
    /// A sequence of one item holding one element.
    Sequence,
}

/// A drawn edit aimed at a file: the edit, and what the check needs to know of it.
struct Aimed<'t> {
    edit: Edit<'static>,
    place: Place<'t>,
    /// The tag edited or inserted.
    tag: Tag,
    /// The bytes it replaces: the element, or for an insertion the empty run where it goes.
    span: (usize, usize),
    /// How many bytes take their place: the element replaced or inserted, header included, or
    /// none for a removal.
    size: usize,
    /// What the element must read as afterwards.
    expected: After,
    /// The element edited, for a replacement or removal.
    node: Option<&'t Node>,
    /// Whether the edit leaves the bytes as they are.
    no_op: bool,
    /// Whether it is an edit of the File Meta Information.
    meta: bool,
}

impl Aimed<'_> {
    /// The change in size the edit makes: what takes the place of [`span`](Self::span), less it.
    fn delta(&self) -> i64 {
        let signed = |n: usize| i64::try_from(n).expect("fits");
        signed(self.size) - signed(self.span.1 - self.span.0)
    }

    /// The offsets of the enclosing sequences and items, and of the element replaced or removed:
    /// one chain prefixes another if its edit encloses the other's.
    fn chain(&self) -> Vec<usize> {
        let mut chain: Vec<usize> = self
            .place
            .levels
            .iter()
            .flat_map(|(_, sequence, item)| [sequence.start, item.start])
            .collect();
        chain.extend(self.node.map(|node| node.start));
        chain
    }

    /// Whether this edit and `other` may not go together (see [`EditError::Conflicting`]).
    fn conflicts_with(&self, other: &Self) -> bool {
        let (mine, theirs) = (self.chain(), other.chain());
        match (self.node, other.node) {
            (None, None) => mine == theirs && self.tag == other.tag,
            (None, Some(_)) => mine.starts_with(&theirs),
            (Some(_), None) => theirs.starts_with(&mine),
            (Some(_), Some(_)) => mine.starts_with(&theirs) || theirs.starts_with(&mine),
        }
    }

    /// The order the edited runs come in, in the output: by offset, an insertion before what is
    /// replaced there, the File Meta Information's before the data set's (where one ends and the
    /// other starts), a deeper one first (it closes an item that ends there), then by tag.
    fn order(&self) -> (usize, bool, bool, Reverse<usize>, Tag) {
        let insertion = self.node.is_none();
        (
            self.span.0,
            !insertion,
            !self.meta,
            Reverse(if insertion {
                self.place.levels.len()
            } else {
                0
            }),
            self.tag,
        )
    }
}

/// The File Meta Information tags an edit of it may draw: one VR other than SQ, and neither of
/// the two that describe the encoding.
static META_TAGS: LazyLock<Vec<(Tag, Vr)>> = LazyLock::new(|| {
    dicom_dictionary::entries()
        .iter()
        .filter(|entry| entry.tag.group == 0x0002 && entry.vrs.len() == 1)
        .filter(|entry| entry.vrs[0] != Vr::Sq && !protected(entry.tag))
        .map(|entry| (entry.tag, entry.vrs[0]))
        .collect()
});

fn protected(tag: Tag) -> bool {
    tag == tags::FILE_META_INFORMATION_GROUP_LENGTH || tag == tags::TRANSFER_SYNTAX_UID
}

/// Aims an insertion drawn as `draw` at `place`.
fn aim_insert<'t>(draw: &Draw, place: Place<'t>, meta: bool) -> Aimed<'t> {
    let tags = if meta { &META_TAGS } else { &INSERTABLE };
    let (tag, vr) = tags[draw.tag.index(tags.len())];
    let value = value_for(vr, &draw.value);
    let at = match place.set.elements.iter().find(|node| node.tag > tag) {
        Some(next) => Some(next.start),
        None => place.set.end,
    };
    let element = DataElement::bytes(tag, vr, value.clone());
    let path = TagPath::new(place.path.clone());
    let header = if !place.set.implicit && uses_long_length_form(vr) {
        12
    } else {
        8
    };
    Aimed {
        edit: if meta {
            Edit::insert_meta(path, element)
        } else {
            Edit::insert(path, element)
        },
        tag,
        span: at.map_or((usize::MAX, usize::MAX), |at| (at, at)),
        size: header + padded(vr, &value).len(),
        expected: After::Value(padded(vr, &value)),
        place,
        node: None,
        no_op: false,
        meta,
    }
}

/// Aims `draw` at `set`, read from `stream` (the File Meta Information if `meta`): `None` if
/// there is nothing to aim it at.
fn aim<'t>(draw: &Draw, stream: &[u8], set: &'t Set, meta: bool) -> Option<Aimed<'t>> {
    let mut all = places(set);
    if draw.kind == 2 {
        // Insert into one of the data sets.
        let place = all.swap_remove(draw.target.index(all.len()));
        return Some(aim_insert(draw, place, meta));
    }
    // Replace or remove an element read whole.
    let elements: Vec<(usize, usize)> = all
        .iter()
        .enumerate()
        .flat_map(|(p, place)| {
            (0..place.set.elements.len())
                .filter(move |&e| place.set.elements[e].end.is_some())
                .map(move |e| (p, e))
        })
        .collect();
    if elements.is_empty() {
        return None;
    }
    let (p, e) = elements[draw.target.index(elements.len())];
    let mut place = all.swap_remove(p);
    let node = &place.set.elements[e];
    // The first element with a tag is the one a path names.
    if place.set.get(node.tag).map(|first| first.start) != Some(node.start) {
        return None;
    }
    if meta && protected(node.tag) {
        return None;
    }
    place.path.push(PathStep::Tag(node.tag));
    let path = TagPath::new(place.path.clone());
    let span = (node.start, node.end?);
    let read_le = || {
        let mut read = stream[node.value_start..node.end.unwrap_or(node.value_start)].to_vec();
        if place.set.order == ByteOrder::BigEndian && swap_word_size(node.vr) > 1 {
            swap_value_bytes(node.vr, &mut read);
        }
        read
    };
    let replace = |element| {
        if meta {
            Edit::replace_meta(path.clone(), element)
        } else {
            Edit::replace(path.clone(), element)
        }
    };
    // The header a replacement keeps, length field included (PS3.5 §7.1.2, §7.1.3).
    let header = node.value_start - node.start;
    let (edit, expected, no_op) = match draw.kind {
        0 if node.items.is_some() => {
            // A sequence, replaced by one of a single item holding one element.
            let mut item = Dataset::new();
            item.insert(DataElement::bytes(
                tags::REFERENCED_SOP_INSTANCE_UID,
                Vr::Ui,
                b"1.2.3\0".to_vec(),
            ));
            let element = DataElement::new(node.tag, node.vr, Value::Sequence(vec![item]));
            (replace(element), After::Sequence, false)
        }
        0 if !node.fragments => {
            let value = value_for(node.vr, &draw.value);
            let no_op = value == read_le();
            let element = DataElement::bytes(node.tag, node.vr, value.clone());
            let expected = if no_op {
                read_le()
            } else {
                padded(node.vr, &value)
            };
            (replace(element), After::Value(expected), no_op)
        }
        3 if node.items.is_none() && !node.fragments => {
            // Replaced by the value it has: odd lengths, unexpected VRs and all.
            let element = DataElement::bytes(node.tag, node.vr, read_le());
            (replace(element), After::Value(read_le()), true)
        }
        _ if meta => (Edit::remove_meta(path.clone()), After::Removed, false),
        _ => (Edit::remove(path.clone()), After::Removed, false),
    };
    let size = match &expected {
        After::Removed => 0,
        After::Value(value) => header + value.len(),
        After::Sequence => {
            // One item of the UI element, 8 bytes of header and 6 of value in either VR form,
            // in the length form the sequence was read with: a delimited sequence and its item
            // each end in an 8-byte delimiter (PS3.5 §7.5.1, Table 7.5-3).
            let delimiters = if node.length == Length::Undefined {
                16
            } else {
                0
            };
            header + 8 + 14 + delimiters
        }
    };
    Some(Aimed {
        edit,
        tag: node.tag,
        span,
        size,
        expected,
        node: Some(node),
        place,
        no_op,
        meta,
    })
}

/// Checks `edited`, the editor's answer to `aimed` on `stream`.
fn check(
    stream: &[u8],
    aimed: &Aimed<'_>,
    edited: Result<Vec<u8>, EditError>,
) -> Result<(), TestCaseError> {
    let path = aimed.edit.path().clone();
    let node = aimed.node.map(|node| node.start);
    let enclosing = enclosing(&aimed.place, aimed.tag, &Vec::from_iter(node), aimed.meta);
    if aimed.node.is_none() {
        if aimed.place.set.get(aimed.tag).is_some() {
            prop_assert_eq!(
                edited,
                Err(EditError::AlreadyPresent {
                    path,
                    tag: aimed.tag
                })
            );
            return Ok(());
        }
        if aimed.span.0 == usize::MAX {
            prop_assert!(
                matches!(edited, Err(EditError::BeyondDefect { .. })),
                "{:?}",
                edited
            );
            return Ok(());
        }
    }
    if aimed.no_op {
        prop_assert_eq!(edited.as_deref(), Ok(stream), "a no-op changes nothing");
        return Ok(());
    }
    let fields = match (enclosing, &edited) {
        (Ok(fields), _) => fields,
        // A change of no size adjusts nothing, so it has no Group Length to read.
        (Err(_), Ok(edited)) if edited.len() == stream.len() => Vec::new(),
        (Err(offset), _) => {
            let offset = u64::try_from(offset).expect("fits");
            prop_assert_eq!(
                edited,
                Err(EditError::UnreadableGroupLength { path, offset })
            );
            return Ok(());
        }
    };
    let edited = match edited {
        Ok(edited) => edited,
        Err(EditError::LengthOverflow {
            path: reported,
            offset,
        }) => {
            // Any edit that changes the size can take a field out of range: a removal, and a
            // replacement by a shorter value too, where the field holds less than it shrinks by
            // — a Group Length that does not count its whole group, say, which is adjusted and
            // never corrected.
            prop_assert_eq!(&reported, &path, "the edit named");
            let offset = usize::try_from(offset).expect("fits");
            let field = fields.iter().find(|(at, _)| *at == offset);
            let adjusted = |&(at, order): &(usize, ByteOrder)| {
                i64::from(get(stream, at, order)) + aimed.delta()
            };
            prop_assert!(
                field.is_some_and(|field| !(0..=0xFFFF_FFFE).contains(&adjusted(field))),
                "the length at {} does not leave its range by {}",
                offset,
                aimed.delta()
            );
            return Ok(());
        }
        Err(error) => return Err(TestCaseError::fail(format!("{path}: {error:?}"))),
    };
    let delta = size_change(stream, &edited);
    prop_assert_eq!(delta, aimed.delta(), "the change in size");
    let totals = fields
        .into_iter()
        .map(|(at, order)| (at, (order, delta)))
        .collect();
    check_all(stream, &edited, &[(aimed, delta)], &totals)
}

/// `edited.len() - stream.len()`.
fn size_change(stream: &[u8], edited: &[u8]) -> i64 {
    i64::try_from(edited.len()).expect("fits") - i64::try_from(stream.len()).expect("fits")
}

/// Checks that `edited` is `stream` with each of `edits` (with its change in size), in output
/// order, applied: every byte outside them as it was, but for the length fields `fields`, each
/// grown by its total, and each edited run reading as its element.
fn check_all(
    stream: &[u8],
    edited: &[u8],
    edits: &[(&Aimed<'_>, i64)],
    fields: &BTreeMap<usize, (ByteOrder, i64)>,
) -> Result<(), TestCaseError> {
    let (mut input, mut output) = (0, 0);
    let unchanged = |from: usize, to: usize, output: usize| -> Result<(), TestCaseError> {
        let shift = |at: usize| output + (at - from);
        // Run by run between the length fields, which must have grown by their totals.
        let mut run = from;
        for (&at, &(order, delta)) in fields.range(from..to) {
            prop_assert!(
                stream[run..at] == edited[shift(run)..shift(at)],
                "bytes changed in {}..{}, outside any length",
                run,
                at
            );
            let before = i64::from(get(stream, at, order));
            let after = i64::from(get(edited, shift(at), order));
            prop_assert_eq!(after, before + delta, "the length at {}", at);
            run = at + 4;
        }
        prop_assert!(
            stream[run..to] == edited[shift(run)..shift(to)],
            "bytes changed in {}..{}, outside any length",
            run,
            to
        );
        Ok(())
    };
    for &(aimed, delta) in edits {
        let (start, end) = aimed.span;
        unchanged(input, start, output)?;
        output += start - input;
        let new_len = usize::try_from(i64::try_from(end - start).expect("fits") + delta)
            .expect("not negative");
        check_element(&edited[output..output + new_len], stream, aimed)?;
        output += new_len;
        input = end;
    }
    prop_assert_eq!(
        edited.len() - output,
        stream.len() - input,
        "the tail's length"
    );
    unchanged(input, stream.len(), output)
}

/// Checks that `region`, the bytes an edit of `stream` left where `aimed` was, read as the
/// element it asked for, in its data set's syntax.
fn check_element(region: &[u8], stream: &[u8], aimed: &Aimed<'_>) -> Result<(), TestCaseError> {
    let path = aimed.edit.path();
    if matches!(aimed.expected, After::Removed) {
        prop_assert!(region.is_empty(), "removed");
        return Ok(());
    }
    if let Some(node) = aimed.node {
        // The header up to the length field is the one read.
        let kept = if aimed.place.set.implicit { 4 } else { 6 };
        prop_assert_eq!(&region[..kept], &stream[node.start..node.start + kept]);
    }
    let ts = aimed.place.set.transfer_syntax();
    let mut reader = TokenReader::new(region, ts);
    let Ok(Some(Token::Element { header, .. })) = reader.next_token() else {
        return Err(TestCaseError::fail(format!(
            "{path}: no element in {region:?}"
        )));
    };
    prop_assert_eq!(header.tag, aimed.tag);
    if let After::Value(value) = &aimed.expected {
        let read = reader.read_value_le().map(Cow::into_owned).ok();
        prop_assert_eq!(read.as_deref(), Some(&value[..]));
        prop_assert!(matches!(reader.next_token(), Ok(None)));
    } else {
        let mut tokens = 0;
        while let Ok(Some(_)) = reader.next_token() {
            tokens += 1;
        }
        prop_assert_eq!(tokens, 4, "one item of one element, and the ends");
        prop_assert_eq!(reader.remaining(), 0);
    }
    Ok(())
}

/// A drawn file, ready to be edited: its bytes, and the stream an edit of its data set, or of its
/// File Meta Information if `meta`, is checked on, with its offsets.
struct Subject {
    bytes: Vec<u8>,
    meta_end: usize,
    ts: TransferSyntax,
    /// The bytes edits are checked on: the file's, or its inflated data set.
    stream: Vec<u8>,
    /// Where in `stream` the part edited starts.
    base: usize,
    /// Where it ends.
    end: usize,
    meta: bool,
}

impl Subject {
    /// File `index`, injected with `seed` if given, if it is an editable Part-10 file.
    fn draw(index: usize, injected: Option<u64>, meta: bool) -> Option<Self> {
        let original = file(index)?;
        let bytes = match injected {
            Some(seed) => inject(&original, seed)?,
            None => original,
        };
        let (meta_end, ts) = layout(&bytes)?;
        // A file whose File Meta Information does not read is refused whatever the edit.
        edit_file(&bytes, &[], &ReadOptions::new()).ok()?;
        let (stream, base, end) = if meta {
            (bytes.clone(), META_START, meta_end)
        } else {
            let (stream, base) = dataset_stream(&bytes, meta_end, ts)?;
            let end = stream.len();
            (stream, base, end)
        };
        Some(Self {
            bytes,
            meta_end,
            ts,
            stream,
            base,
            end,
            meta,
        })
    }

    /// What the token reader finds in the part edited.
    fn walk(&self) -> Set {
        let ts = if self.meta {
            TransferSyntax::ExplicitVrLittleEndian
        } else {
            self.ts
        };
        walk(&self.stream[self.base..self.end], self.base, ts)
    }

    /// Applies `edits`, giving the stream they are checked on.
    fn edit(&self, edits: &[Edit<'_>]) -> Result<Vec<u8>, EditError> {
        let edited = edit_file(&self.bytes, edits, &ReadOptions::new())?;
        if self.meta || !self.ts.is_deflated() {
            return Ok(edited);
        }
        let meta_end = self.meta_end;
        assert_eq!(
            &edited[..meta_end],
            &self.bytes[..meta_end],
            "meta as it was"
        );
        Ok(inflate(&edited[meta_end..], usize::MAX).expect("inflates"))
    }
}

/// Draws a file and an edit, runs it, and checks the result.
fn run(index: usize, injected: Option<u64>, meta: bool, draw: &Draw) -> Result<(), TestCaseError> {
    let Some(subject) = Subject::draw(index, injected, meta) else {
        return Ok(());
    };
    let set = subject.walk();
    let Some(aimed) = aim(draw, &subject.stream, &set, meta) else {
        return Ok(());
    };
    let edited = subject.edit(std::slice::from_ref(&aimed.edit));
    check(&subject.stream, &aimed, edited)
}

/// Draws a file and several edits of it at distinct places, runs them in one call, and checks the
/// result: each length field enclosing several edits grown by the sum of their changes, and each
/// element replaced or inserted found at its own path when the output is walked again.
fn run_many(
    index: usize,
    injected: Option<u64>,
    meta: bool,
    draws: &[Draw],
) -> Result<(), TestCaseError> {
    let Some(subject) = Subject::draw(index, injected, meta) else {
        return Ok(());
    };
    let set = subject.walk();
    let stream = &subject.stream;
    // Each edit that goes alone and goes with those before it, with its change in size and the
    // fields enclosing it.
    let mut kept: Vec<(Aimed<'_>, i64)> = Vec::new();
    for draw in draws {
        let Some(aimed) = aim(draw, stream, &set, meta) else {
            continue;
        };
        if kept.iter().any(|(other, _)| aimed.conflicts_with(other)) {
            continue;
        }
        let edited = subject.edit(std::slice::from_ref(&aimed.edit));
        let alone = edited
            .as_ref()
            .map(|edited| size_change(stream, edited))
            .ok();
        check(stream, &aimed, edited)?;
        if let Some(delta) = alone {
            kept.push((aimed, delta));
        }
    }
    if kept.len() < 2 {
        return Ok(());
    }
    let edited: Vec<usize> = kept
        .iter()
        .filter_map(|(a, _)| a.node.map(|n| n.start))
        .collect();
    let mut fields: BTreeMap<usize, (ByteOrder, i64)> = BTreeMap::new();
    for (aimed, delta) in &kept {
        if *delta == 0 {
            continue;
        }
        let Ok(enclosing) = enclosing(&aimed.place, aimed.tag, &edited, meta) else {
            return Ok(());
        };
        for (at, order) in enclosing {
            fields.entry(at).or_insert((order, 0)).1 += delta;
        }
    }
    let edits: Vec<Edit<'_>> = kept.iter().map(|(aimed, _)| aimed.edit.clone()).collect();
    let result = subject.edit(&edits);
    let out_of_range = fields.iter().find(|&(&at, &(order, delta))| {
        !(0..=0xFFFF_FFFE).contains(&(i64::from(get(stream, at, order)) + delta))
    });
    if let Some((&at, _)) = out_of_range {
        let overflow = matches!(result, Err(EditError::LengthOverflow { .. }));
        prop_assert!(overflow, "the length at {} overflows: {:?}", at, result);
        return Ok(());
    }
    let edited = match result {
        Ok(edited) => edited,
        Err(error) => return Err(TestCaseError::fail(format!("{edits:?}: {error:?}"))),
    };
    kept.sort_by_key(|(aimed, _)| aimed.order());
    let in_order: Vec<(&Aimed<'_>, i64)> = kept.iter().map(|(a, d)| (a, *d)).collect();
    check_all(stream, &edited, &in_order, &fields)?;
    check_paths(&subject, &edited, &in_order)
}

/// Checks, independently of the order [`check_all`] assumes, that each element `edits` replaced
/// or inserted is found at its own path when `edited` (the stream `subject` is checked on) is
/// walked again: in the File Meta Information for a meta edit, in the data set otherwise.
fn check_paths(
    subject: &Subject,
    edited: &[u8],
    edits: &[(&Aimed<'_>, i64)],
) -> Result<(), TestCaseError> {
    let set = if subject.meta {
        let length: [u8; 4] = edited[META_GROUP_LENGTH_VALUE..144]
            .try_into()
            .expect("four bytes");
        let meta_end = 144 + usize::try_from(u32::from_le_bytes(length)).expect("fits");
        walk(
            &edited[META_START..meta_end],
            META_START,
            TransferSyntax::ExplicitVrLittleEndian,
        )
    } else {
        walk(&edited[subject.base..], subject.base, subject.ts)
    };
    for (aimed, _) in edits {
        if matches!(aimed.expected, After::Removed) {
            continue;
        }
        let mut steps = aimed.edit.path().steps().to_vec();
        if aimed.node.is_none() {
            steps.push(PathStep::Tag(aimed.tag));
        }
        let found = find(&set, &steps);
        prop_assert!(
            found.is_some_and(|node| node.tag == aimed.tag),
            "{} not found at its path (meta: {})",
            aimed.tag,
            subject.meta
        );
    }
    Ok(())
}

/// The element `steps` lead to in `set`.
fn find<'t>(set: &'t Set, steps: &[PathStep]) -> Option<&'t Node> {
    let (last, init) = steps.split_last()?;
    let mut set = set;
    for pair in init.chunks(2) {
        let [PathStep::Tag(tag), PathStep::Item(index)] = pair else {
            return None;
        };
        set = &set.get(*tag)?.items.as_ref()?.get(*index)?.set;
    }
    match last {
        PathStep::Tag(tag) => set.get(*tag),
        PathStep::Item(_) => None,
    }
}

fn config() -> ProptestConfig {
    let cases = if cfg!(miri) {
        4
    } else if CORPUS.is_empty() {
        256
    } else {
        1024
    };
    ProptestConfig::with_cases(cases)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn a_random_edit_changes_only_its_element_and_the_lengths_enclosing_it(
        file in any::<Index>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run(file.index(pool_len()), None, false, &draw)?;
    }

    #[test]
    fn so_it_does_next_to_injected_non_conformant_encodings(
        file in any::<Index>(),
        seed in any::<u64>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run(file.index(pool_len()), Some(seed), false, &draw)?;
    }

    #[test]
    fn so_does_an_edit_of_the_file_meta_information(
        file in any::<Index>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run(file.index(pool_len()), None, true, &draw)?;
    }

    #[test]
    fn several_edits_at_once_add_up_in_the_lengths_they_share(
        file in any::<Index>(),
        injected in any::<Option<u64>>(),
        meta in prop::bool::weighted(0.2),
        draws in prop::collection::vec(draw(), 2..=4),
    ) {
        // Covers: REQ-PARSE-0014
        run_many(file.index(pool_len()), injected, meta, &draws)?;
    }
}

#[test]
fn every_file_comes_back_byte_for_byte_without_edits() {
    // Covers: REQ-PARSE-0014
    for index in 0..pool_len() {
        let Some(bytes) = file(index) else {
            continue;
        };
        if layout(&bytes).is_none() {
            continue;
        }
        match edit_file(&bytes, &[], &ReadOptions::new()) {
            Ok(edited) => assert_eq!(edited, bytes, "file {index}"),
            // Only what does not read as a Part-10 file up to its data set.
            Err(EditError::Read(error)) => {
                assert!(
                    dicom_parser::read_file(&bytes).is_err(),
                    "file {index}: {error}"
                );
            }
            Err(error) => panic!("file {index}: {error}"),
        }
    }
}
