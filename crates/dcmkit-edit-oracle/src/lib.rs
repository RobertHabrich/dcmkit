//! The oracle of minimal-change editing (REQ-PARSE-0014): a random edit — replace, remove,
//! insert, at any depth, of the data set or the File Meta Information — of a real file must change
//! only the element edited and the length fields enclosing it, by exactly the change in size;
//! several edits at once must change each length they share by the sum of theirs; and with no
//! edit, or an edit that changes nothing, the file must come back byte for byte. Each file may be
//! taken with non-conformant encodings injected first: an unexpected VR, an odd value length.
//! And each may be edited as a bare data set derived from it ([`Form::Bare`], REQ-PARSE-0007), as
//! the editor takes one with `ReadOptions::allow_raw`: the same must hold of it. A file whose File
//! Meta Information is damaged — its Group Length wrong or missing, the group in Implicit VR, no
//! Transfer Syntax UID — is edited too, as far as the oracle finds the end of the group itself;
//! [`damage`] makes such files of intact ones (REQ-DEID-0005). So is its bare form led by that File
//! Meta Information, which must read as the oracle lays the file out: the reader finds the end of
//! a bare one as it does a Part-10 file's (REQ-PARSE-0017).
//!
//! The check does not trust the editor: it walks input and output with the token reader itself,
//! works out which length fields enclose the edit, and compares the bytes.
//!
//! Test support, not a library to use. Two drivers share it: `dcmkit::parser`'s property test
//! (`tests/integration/parser/edit_property.rs`), which draws files and edits with `proptest`, and
//! the conformance corpus harness (`corpus/harness`), which edits every corpus file with draws
//! seeded by its hash. A check returns `Err` with what is wrong; a refusal is accepted only where
//! the oracle works out that the editor must refuse, and for the reason it must give.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::encoding::{
    ByteOrder, Length, TransferSyntax, deflate, inflate, uses_long_length_form,
};
use dcmkit::object::{DataElement, Dataset, Origin, Value};
use dcmkit::parser::{
    Edit, EditError, EditOptions, EncodingPart, ParseError, PathStep, ReadOptions, RecoveredFile,
    TagPath, Token, TokenReader, edit_file, edit_file_with, read_file_recovering,
};

mod changes;

pub use changes::{Change, ChangeKind, VrChanges, changes, changes_with, given_transfer_syntax};

/// Where the File Meta Information starts, and where its Group Length's value is.
const META_START: usize = 132;
const META_GROUP_LENGTH_VALUE: usize = 140;
/// The encoding of the File Meta Information (PS3.10 §7.1).
const META_TS: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

/// `Err` with the message formatted from the rest unless `cond` holds.
macro_rules! ensure {
    ($cond:expr, $($message:tt)+) => {
        if !$cond {
            return Err(format!($($message)+));
        }
    };
}

/// `Err` naming both values unless `left == right`, with the message formatted from the rest.
macro_rules! ensure_eq {
    ($left:expr, $right:expr $(,)?) => {
        ensure_eq!($left, $right, "{}", stringify!($left))
    };
    ($left:expr, $right:expr, $($message:tt)+) => {
        match (&$left, &$right) {
            (left, right) => {
                if left != right {
                    return Err(format!(
                        "{}: {:?} where {:?} was expected",
                        format!($($message)+),
                        left,
                        right
                    ));
                }
            }
        }
    };
}

/// Whether `bytes` start as a Part-10 file: a File Preamble and the `DICM` prefix (PS3.10 §7.1).
#[must_use]
pub fn is_part10(bytes: &[u8]) -> bool {
    bytes.get(128..132) == Some(b"DICM")
}

// ---- What the token reader finds in a file ---------------------------------------------------

/// A data set as the token reader yields it, with where everything is.
#[derive(Debug)]
struct Set {
    /// The transfer syntax it is read in, and the byte order and VR form that follow from it.
    ts: TransferSyntax,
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

    const fn transfer_syntax(&self) -> TransferSyntax {
        self.ts
    }
}

/// The word size by which the value of the element `tag` of a data set in `ts`, read as `vr`, is
/// big endian on the wire and held swapped (PS3.5 §7.3), `1` if it is not: the VR's word size
/// for every value under Explicit VR Big Endian (PS3.5 Annex A.3), and 16-bit words whatever the
/// VR for Pixel Data (7FE0,0010), at any depth, under GE's private Implicit VR Little Endian with
/// big-endian Pixel Data. Worked out here, not asked of the encoding.
fn big_endian_words(ts: TransferSyntax, tag: Tag, vr: Vr) -> usize {
    if ts == TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData
        && tag == tags::PIXEL_DATA
    {
        2
    } else if ts == TransferSyntax::ExplicitVrBigEndian {
        word_size(vr)
    } else {
        1
    }
}

/// The size in bytes of the words whose byte order differs between big and little endian in a value
/// of `vr` (PS3.5 §7.3, with the widths of Table 6.2-1), `1` for a VR of characters or bytes.
/// Worked out here, not asked of the encoding.
#[must_use]
pub fn word_size(vr: Vr) -> usize {
    match vr {
        // 16-bit integers and words; AT is a pair of them (PS3.5 §7.3).
        Vr::Us | Vr::Ss | Vr::Ow | Vr::At => 2,
        Vr::Ul | Vr::Sl | Vr::Ol | Vr::Fl | Vr::Of => 4,
        Vr::Uv | Vr::Sv | Vr::Ov | Vr::Fd | Vr::Od => 8,
        _ => 1,
    }
}

/// `value` read from the wire with each `word`-byte word reversed, a trailing partial word as it
/// is.
fn swap_big_endian(word: usize, value: &mut [u8]) {
    if word > 1 {
        for unit in value.chunks_exact_mut(word) {
            unit.reverse();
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
    let (set, _) = read_set(&mut reader, ts);
    set
}

/// Reads a data set in `ts` up to the end of its item or the stream; `false` if it stops at a
/// defect.
fn read_set(reader: &mut TokenReader<'_>, ts: TransferSyntax) -> (Set, bool) {
    let mut set = Set {
        ts,
        order: ts.byte_order(),
        implicit: !ts.is_explicit_vr(),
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
                        // The items of a UN are Implicit VR Little Endian (PS3.5 §6.2.2).
                        let un = header.vr == Vr::Un;
                        let (items, end) = if un {
                            let implicit = TransferSyntax::ImplicitVrLittleEndian;
                            read_items(reader, implicit, header.length)
                        } else {
                            read_items(reader, ts, header.length)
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
    ts: TransferSyntax,
    length: Length,
) -> (Vec<Item>, Option<usize>) {
    let mut items = Vec::new();
    loop {
        match reader.next_token() {
            Ok(Some(Token::ItemStart {
                offset: start,
                length: item_length,
            })) => {
                let (set, complete) = read_set(reader, ts);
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

/// Where the parts of a Part-10 file are, as the oracle finds them (PS3.10 §7.1).
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// The first byte after the File Meta Information: where the data set starts.
    meta_end: usize,
    /// The encoding of the File Meta Information: Explicit VR Little Endian, or Implicit VR
    /// Little Endian where it is damaged so.
    meta_ts: TransferSyntax,
    /// The transfer syntax of the data set.
    ts: Named,
}

/// The transfer syntax a File Meta Information names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    /// One the editor supports.
    Supported(TransferSyntax),
    /// A UID the editor knows no transfer syntax of.
    Unsupported,
    /// None: no Transfer Syntax UID (0002,0010), or an empty one.
    Missing,
}

/// Lays out the Part-10 file `bytes`: where its File Meta Information ends, in which encoding,
/// and the transfer syntax it names; `None` if its end is not found, or a Transfer Syntax UID it
/// has is not text.
///
/// The group ends where its Group Length (0002,0000), the first element, says, if its elements
/// read in Explicit VR Little Endian exactly up to there, as they do in an intact file (PS3.10
/// §7.1, Table 7.1-1). Else it is damaged, and ends at its first element of another group, read
/// in Explicit VR Little Endian, or in Implicit VR Little Endian if the first element's VR is no
/// VR; it is not laid out if a group-0002 element is cut short or does not read.
fn layout(bytes: &[u8]) -> Option<Layout> {
    let (meta_end, meta_ts) = declared_meta_end(bytes)
        .map(|end| (end, META_TS))
        .or_else(|| scanned_meta_end(bytes))?;
    let meta = walk(bytes.get(META_START..meta_end)?, META_START, meta_ts);
    let ts = match meta.get(tags::TRANSFER_SYNTAX_UID) {
        None => Named::Missing,
        Some(node) => {
            let value = bytes.get(node.value_start..node.end?)?;
            let uid = std::str::from_utf8(value)
                .ok()?
                .trim_end_matches(['\0', ' ']);
            match TransferSyntax::from_uid(uid) {
                _ if uid.is_empty() => Named::Missing,
                Some(ts) => Named::Supported(ts),
                None => Named::Unsupported,
            }
        }
    };
    Some(Layout {
        meta_end,
        meta_ts,
        ts,
    })
}

/// Where the Group Length (0002,0000) of `bytes`, if it is the first element of the File Meta
/// Information and holds four bytes or more, says the group ends, if its elements read in Explicit
/// VR Little Endian exactly up to there.
fn declared_meta_end(bytes: &[u8]) -> Option<usize> {
    let base = u64::try_from(META_START).ok()?;
    let mut reader = TokenReader::with_base_offset(bytes.get(META_START..)?, META_TS, base);
    let Ok(Some(Token::Element { header, .. })) = reader.next_token() else {
        return None;
    };
    let value_start = offset(reader.position());
    if header.tag != tags::FILE_META_INFORMATION_GROUP_LENGTH
        || !matches!(header.length, Length::Defined(n) if n >= 4)
    {
        return None;
    }
    let length: [u8; 4] = bytes.get(value_start..value_start + 4)?.try_into().ok()?;
    // It counts the bytes after its own value (PS3.10 Table 7.1-1).
    let meta_end = usize::try_from(u32::from_le_bytes(length))
        .ok()?
        .checked_add(value_start + 4)?;
    let meta = walk(bytes.get(META_START..meta_end)?, META_START, META_TS);
    let whole = meta.elements.iter().all(|node| node.end.is_some());
    (whole && meta.end == Some(meta_end)).then_some(meta_end)
}

/// Where the damaged File Meta Information of `bytes` ends, and its encoding: at its first
/// element of another group than 0002, read in Explicit VR Little Endian, or in Implicit VR Little
/// Endian if its first element, of group 0002, has no VR where Explicit VR has one.
fn scanned_meta_end(bytes: &[u8]) -> Option<(usize, TransferSyntax)> {
    let group_at = |at: usize| {
        let pair: [u8; 2] = bytes.get(at..at + 2)?.try_into().ok()?;
        Some(u16::from_le_bytes(pair))
    };
    let vr = bytes.get(META_START + 4..META_START + 6);
    let explicit = group_at(META_START) != Some(0x0002)
        || vr.is_some_and(|code| Vr::from_code([code[0], code[1]]).is_some());
    let meta_ts = if explicit {
        META_TS
    } else {
        TransferSyntax::ImplicitVrLittleEndian
    };
    let set = walk(bytes.get(META_START..)?, META_START, meta_ts);
    let mut at = META_START;
    for node in &set.elements {
        if node.tag.group != 0x0002 {
            return Some((node.start, meta_ts));
        }
        // A group-0002 element cut short: no end to find.
        at = node.end?;
    }
    // The walk stopped, or the input ended, right after the last group-0002 element.
    match group_at(at) {
        _ if at == bytes.len() => Some((at, meta_ts)),
        Some(group) if group != 0x0002 => Some((at, meta_ts)),
        _ => None,
    }
}

/// The transfer syntax of the data set of `bytes`, laid out as `layout`: the one its File Meta
/// Information names, else, where it names none, the one the reader infers for the data set
/// alone, which the editor is then given; and whether it is given. `None` if it names one the
/// editor does not support, or none and none is inferred.
fn file_ts(bytes: &[u8], layout: &Layout) -> Option<(TransferSyntax, bool)> {
    match layout.ts {
        Named::Supported(ts) => Some((ts, false)),
        Named::Unsupported => None,
        Named::Missing => {
            let read = ReadOptions::new().with_allow_raw(true);
            let file = read_file_recovering(bytes.get(layout.meta_end..)?, read).ok()?;
            match file.file.origin {
                Origin::Raw {
                    inferred,
                    meta_group: false,
                    ..
                } => Some((inferred, true)),
                _ => None,
            }
        }
    }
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

// ---- Damaged File Meta Information ------------------------------------------------------------

/// A defect [`damage`] gives the File Meta Information of an intact file, as real files have them
/// (PS3.10 §7.1, Table 7.1-1, departed from).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Damage {
    /// Its Group Length (0002,0000) wrong by this many bytes, too small or too large.
    GroupLengthOff(i8),
    /// No Group Length (0002,0000) at all.
    NoGroupLength,
    /// The group in Implicit VR Little Endian, its Group Length counting it so.
    Implicit,
    /// No Transfer Syntax UID (0002,0010), its Group Length counting the group without it.
    NoTransferSyntax,
}

impl Damage {
    /// Every kind of damage, a Group Length off by `off` bytes for the first.
    #[must_use]
    pub const fn all(off: i8) -> [Self; 4] {
        [
            Self::GroupLengthOff(off),
            Self::NoGroupLength,
            Self::Implicit,
            Self::NoTransferSyntax,
        ]
    }
}

/// The Part-10 file `bytes`, intact, with its File Meta Information damaged as `damage` says;
/// `None` if it is not intact — its Group Length first, its elements reading in Explicit VR Little
/// Endian exactly up to where that says the group ends, none of them a sequence — or the damage
/// cannot be given: a Group Length made negative, a Transfer Syntax UID there is not to remove.
#[must_use]
pub fn damage(bytes: &[u8], damage: Damage) -> Option<Vec<u8>> {
    let meta_end = declared_meta_end(bytes)?;
    let meta = walk(&bytes[META_START..meta_end], META_START, META_TS);
    if meta
        .elements
        .iter()
        .any(|node| node.items.is_some() || node.fragments)
    {
        return None;
    }
    let group_length = META_GROUP_LENGTH_VALUE - META_START;
    let elements: Vec<&Node> = meta.elements.iter().skip(1).collect();
    let span = |node: &Node| Some(&bytes[node.start..node.end?]);
    let rest = match damage {
        Damage::GroupLengthOff(off) => {
            let length = get(bytes, META_GROUP_LENGTH_VALUE, ByteOrder::LittleEndian);
            let wrong = u32::try_from(i64::from(length) + i64::from(off)).ok()?;
            let mut meta = bytes[META_START..meta_end].to_vec();
            meta[group_length..group_length + 4].copy_from_slice(&wrong.to_le_bytes());
            meta
        }
        Damage::NoGroupLength => bytes[META_GROUP_LENGTH_VALUE + 4..meta_end].to_vec(),
        Damage::Implicit => {
            let mut group = Vec::new();
            for node in &elements {
                let value = &bytes[node.value_start..node.end?];
                group.extend_from_slice(&bytes[node.start..node.start + 4]);
                group.extend_from_slice(&u32::try_from(value.len()).ok()?.to_le_bytes());
                group.extend_from_slice(value);
            }
            let length = u32::try_from(group.len()).ok()?;
            let mut meta = bytes[META_START..META_START + 4].to_vec();
            meta.extend_from_slice(&4u32.to_le_bytes());
            meta.extend_from_slice(&length.to_le_bytes());
            meta.extend_from_slice(&group);
            meta
        }
        Damage::NoTransferSyntax => {
            let at = elements
                .iter()
                .position(|node| node.tag == tags::TRANSFER_SYNTAX_UID)?;
            let mut group = Vec::new();
            for (index, node) in elements.iter().enumerate() {
                if index != at {
                    group.extend_from_slice(span(node)?);
                }
            }
            let length = u32::try_from(group.len()).ok()?;
            let mut meta = bytes[META_START..META_GROUP_LENGTH_VALUE].to_vec();
            meta.extend_from_slice(&length.to_le_bytes());
            meta.extend_from_slice(&group);
            meta
        }
    };
    Some([&bytes[..META_START], &rest, &bytes[meta_end..]].concat())
}

// ---- Injected non-conformance ------------------------------------------------------------------

/// `bytes` with non-conformant encodings injected at its top level, chosen by `seed`: some
/// elements given another VR of the short form (explicit VR only), and one even value cut to an
/// odd length, its length field and its group's Group Length made to agree.
#[must_use]
pub fn inject(bytes: &[u8], seed: u64) -> Option<Vec<u8>> {
    let layout = layout(bytes)?;
    let (ts, _) = file_ts(bytes, &layout)?;
    let meta_end = layout.meta_end;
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
    let pick = |n: u64| plain[usize::try_from((seed >> (8 * n)) % 251).unwrap_or(0) % plain.len()];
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draw {
    /// What the edit does, `0..4`: 0 replaces an element by a new value (a sequence by one of a
    /// single item; Pixel Data in fragments is removed instead), 2 inserts one, 3 replaces an
    /// element by the value it has, as it is (a sequence or fragments are removed instead); 1 and
    /// anything else removes one.
    pub kind: u8,
    /// Which data set to insert into, or which element to replace or remove, among those of the
    /// file, at every depth; scaled to their number by [`index`]. The elements are those an edit
    /// may name: read whole, the first with its tag, and in the File Meta Information neither
    /// the Group Length nor the Transfer Syntax UID.
    pub target: usize,
    /// The bytes a new value is made from, as the VR allows: a text VR's letters, a binary
    /// VR's whole 8-byte units.
    pub value: Vec<u8>,
    /// Which dictionary tag to insert, scaled by [`index`] to the tags of the part edited.
    pub tag: usize,
}

impl Draw {
    /// The longest [`value`](Self::value) [`random`](Self::random) draws, exclusive.
    pub const VALUE_LENGTHS: usize = 24;

    /// A draw made by `random`: as `proptest` would draw it, from a seeded generator.
    pub fn random(random: &mut Random) -> Self {
        let kind = u8::try_from(random.below(4)).unwrap_or(0);
        let target = random.next_usize();
        let length = random.below(Self::VALUE_LENGTHS);
        let value = (0..length)
            .map(|_| u8::try_from(random.below(256)).unwrap_or(0))
            .collect();
        let tag = random.next_usize();
        Self {
            kind,
            target,
            value,
            tag,
        }
    }
}

/// `raw` scaled to an index below `len`, which is not zero: a fixed-point multiply, as
/// `proptest::sample::Index` scales, so that a draw of the whole `usize` range picks uniformly.
#[must_use]
pub fn index(raw: usize, len: usize) -> usize {
    let wide = |n: usize| u128::from(u64::try_from(n).unwrap_or(u64::MAX));
    let scaled = (wide(raw) * wide(len)) >> usize::BITS;
    usize::try_from(scaled).unwrap_or(0)
}

/// A small deterministic generator (`SplitMix64`), for draws seeded by a file's hash, the same on
/// every run.
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    /// A generator seeded with `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next 64 bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// The next `usize`, over its whole range.
    pub fn next_usize(&mut self) -> usize {
        // Truncation on a 32-bit target keeps the low bits, which are as random.
        #[allow(clippy::cast_possible_truncation)]
        let value = self.next_u64() as usize;
        value
    }

    /// A number below `bound`, which is not zero.
    pub fn below(&mut self, bound: usize) -> usize {
        index(self.next_usize(), bound)
    }
}

/// An element somewhere in a set, with the levels enclosing it.
struct Place<'t> {
    path: Vec<PathStep>,
    /// The enclosing (set, sequence, item) levels, outermost first.
    levels: Vec<(&'t Set, &'t Node, &'t Item)>,
    set: &'t Set,
}

/// Every data set of `set` a path reaches, at every depth, with the levels enclosing it: the items
/// of a sequence that is the first with its tag, since a path's tag names that one (see
/// [`first_with_tag`]); those of a later sequence with the same tag no path reaches.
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
            if !first_with_tag(current, node) {
                continue;
            }
            for (index, item) in node.items.iter().flatten().enumerate() {
                let mut path = path.clone();
                path.push(PathStep::item(node.tag, index));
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

/// The dictionary's tags of one VR other than SQ, outside the command and File Meta groups: real
/// tags, as an inserted element has.
static INSERTABLE: LazyLock<Vec<(Tag, Vr)>> = LazyLock::new(|| {
    dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| entry.vrs.len() == 1 && entry.vrs[0] != Vr::Sq)
        .filter(|entry| !matches!(entry.tag.group, 0x0000 | 0x0002 | 0xFFFE))
        .filter(|entry| !entry.tag.is_group_length())
        .map(|entry| (entry.tag, entry.vrs[0]))
        .collect()
});

/// A value of `vr` made from `seed`: text for text VRs, whole 8-byte units for binary ones.
fn value_for(vr: Vr, seed: &[u8]) -> Vec<u8> {
    if word_size(vr) > 1 {
        seed[..seed.len() / 8 * 8].to_vec()
    } else if matches!(vr, Vr::Ob | Vr::Un) {
        seed.to_vec()
    } else {
        seed.iter().map(|b| b'A' + b % 26).collect()
    }
}

/// `value` padded to even length as the writer has to (PS3.5 §6.2, Table 6.2-1): with a NULL for
/// UI, OB and UN, with a SPACE for the other VRs of characters. A value of binary words has no
/// padding, and stays as it is.
fn padded(vr: Vr, value: &[u8]) -> Vec<u8> {
    let mut out = value.to_vec();
    if value.len() % 2 == 1 {
        match vr {
            Vr::Ui | Vr::Ob | Vr::Un => out.push(0x00),
            Vr::Sq => {}
            _ if word_size(vr) > 1 => {}
            _ => out.push(b' '),
        }
    }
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
    dcmkit::dictionary::entries()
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
    let (tag, vr) = tags[index(draw.tag, tags.len())];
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

/// Whether `node` is the first element of `set` with its tag: the one a path names.
fn first_with_tag(set: &Set, node: &Node) -> bool {
    set.get(node.tag).map(|first| first.start) == Some(node.start)
}

/// Aims `draw` at `set`, read from `stream` (the File Meta Information if `meta`): `None` if
/// there is nothing to aim it at.
///
/// A replacement or removal draws uniformly among the elements an edit may name, of every data set
/// at every depth: those read whole that are the first with their tag (the one a path names), and
/// in the File Meta Information neither of the two that describe the encoding. So it aims at
/// nothing only where there are none.
fn aim<'t>(draw: &Draw, stream: &[u8], set: &'t Set, meta: bool) -> Option<Aimed<'t>> {
    let mut all = places(set);
    if draw.kind == 2 {
        // Insert into one of the data sets.
        let place = all.swap_remove(index(draw.target, all.len()));
        return Some(aim_insert(draw, place, meta));
    }
    // Replace or remove an element read whole that a path names; in the File Meta Information,
    // not one of the two that describe the encoding.
    let elements: Vec<(usize, usize)> = all
        .iter()
        .enumerate()
        .flat_map(|(p, place)| {
            (0..place.set.elements.len())
                .filter(move |&e| {
                    let node = &place.set.elements[e];
                    node.end.is_some()
                        && first_with_tag(place.set, node)
                        && (!meta || !protected(node.tag))
                })
                .map(move |e| (p, e))
        })
        .collect();
    if elements.is_empty() {
        return None;
    }
    let (p, e) = elements[index(draw.target, elements.len())];
    let mut place = all.swap_remove(p);
    let node = &place.set.elements[e];
    place.path.push(PathStep::element(node.tag));
    let path = TagPath::new(place.path.clone());
    let span = (node.start, node.end?);
    let read_le = || {
        let mut read = stream[node.value_start..node.end.unwrap_or(node.value_start)].to_vec();
        swap_big_endian(big_endian_words(place.set.ts, node.tag, node.vr), &mut read);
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
) -> Result<Outcome, String> {
    let path = aimed.edit.path().clone();
    let node = aimed.node.map(|node| node.start);
    let enclosing = enclosing(&aimed.place, aimed.tag, &Vec::from_iter(node), aimed.meta);
    if aimed.node.is_none() {
        if aimed.place.set.get(aimed.tag).is_some() {
            ensure_eq!(
                edited,
                Err(EditError::AlreadyPresent {
                    path,
                    tag: aimed.tag
                })
            );
            return Ok(Outcome::Refused("AlreadyPresent"));
        }
        if aimed.span.0 == usize::MAX {
            ensure!(
                matches!(edited, Err(EditError::BeyondDefect { .. })),
                "{:?}",
                edited
            );
            return Ok(Outcome::Refused("BeyondDefect"));
        }
    }
    if aimed.no_op {
        ensure_eq!(edited.as_deref(), Ok(stream), "a no-op changes nothing");
        return Ok(Outcome::Unchanged);
    }
    let fields = match (enclosing, &edited) {
        (Ok(fields), _) => fields,
        // A change of no size adjusts nothing, so it has no Group Length to read.
        (Err(_), Ok(edited)) if edited.len() == stream.len() => Vec::new(),
        (Err(offset), _) => {
            let offset = u64::try_from(offset).expect("fits");
            ensure_eq!(
                edited,
                Err(EditError::UnreadableGroupLength { path, offset })
            );
            return Ok(Outcome::Refused("UnreadableGroupLength"));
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
            ensure_eq!(&reported, &path, "the edit named");
            let offset = usize::try_from(offset).expect("fits");
            let field = fields.iter().find(|(at, _)| *at == offset);
            let adjusted = |&(at, order): &(usize, ByteOrder)| {
                i64::from(get(stream, at, order)) + aimed.delta()
            };
            ensure!(
                field.is_some_and(|field| !(0..=0xFFFF_FFFE).contains(&adjusted(field))),
                "the length at {} does not leave its range by {}",
                offset,
                aimed.delta()
            );
            return Ok(Outcome::Refused("LengthOverflow"));
        }
        Err(error) => return Err(format!("{path}: {error:?}")),
    };
    let delta = size_change(stream, &edited);
    ensure_eq!(delta, aimed.delta(), "the change in size");
    let totals = fields
        .into_iter()
        .map(|(at, order)| (at, (order, delta)))
        .collect();
    check_all(stream, &edited, &[(aimed, delta)], &totals)?;
    Ok(Outcome::Edited)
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
) -> Result<(), String> {
    let (mut input, mut output) = (0, 0);
    let unchanged = |from: usize, to: usize, output: usize| -> Result<(), String> {
        let shift = |at: usize| output + (at - from);
        // Run by run between the length fields, which must have grown by their totals.
        let mut run = from;
        for (&at, &(order, delta)) in fields.range(from..to) {
            ensure!(
                stream[run..at] == edited[shift(run)..shift(at)],
                "bytes changed in {}..{}, outside any length",
                run,
                at
            );
            let before = i64::from(get(stream, at, order));
            let after = i64::from(get(edited, shift(at), order));
            ensure_eq!(after, before + delta, "the length at {}", at);
            run = at + 4;
        }
        ensure!(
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
    ensure_eq!(
        edited.len() - output,
        stream.len() - input,
        "the tail's length"
    );
    unchanged(input, stream.len(), output)
}

/// Checks that `region`, the bytes an edit of `stream` left where `aimed` was, read as the
/// element it asked for, in its data set's syntax.
fn check_element(region: &[u8], stream: &[u8], aimed: &Aimed<'_>) -> Result<(), String> {
    let path = aimed.edit.path();
    if matches!(aimed.expected, After::Removed) {
        ensure!(region.is_empty(), "removed");
        return Ok(());
    }
    if let Some(node) = aimed.node {
        // The header up to the length field is the one read.
        let kept = if aimed.place.set.implicit { 4 } else { 6 };
        ensure_eq!(&region[..kept], &stream[node.start..node.start + kept]);
    }
    let ts = aimed.place.set.transfer_syntax();
    let mut reader = TokenReader::new(region, ts);
    let Ok(Some(Token::Element { header, .. })) = reader.next_token() else {
        return Err(format!("{path}: no element in {region:?}"));
    };
    ensure_eq!(header.tag, aimed.tag);
    if let After::Value(value) = &aimed.expected {
        let read = reader.read_value().ok().map(|read| {
            let mut read = read.to_vec();
            swap_big_endian(big_endian_words(ts, header.tag, header.vr), &mut read);
            read
        });
        ensure_eq!(read.as_deref(), Some(&value[..]));
        ensure!(
            matches!(reader.next_token(), Ok(None)),
            "more after the element"
        );
    } else {
        let mut tokens = 0;
        while let Ok(Some(_)) = reader.next_token() {
            tokens += 1;
        }
        ensure_eq!(tokens, 4, "one item of one element, and the ends");
        ensure_eq!(reader.remaining(), 0);
    }
    Ok(())
}

/// What the oracle found an edit, or edits, of a file to come to, when the editor did what it
/// must.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// The file was not taken, for the reason given: not a Part-10 file the oracle can lay out,
    /// one whose transfer syntax the editor does not support or nothing names or infers, one with
    /// nothing to inject non-conformance into, or a data set that does not inflate.
    NotTaken(&'static str),
    /// The file holds nothing the drawn edit can be aimed at: no element an edit may name, for a
    /// replacement or removal. Of several edits, one or more found nothing so, and fewer than two
    /// go together.
    NoTarget,
    /// Of several edits, each aimed at something, fewer than two go together: the others enclose
    /// or equal one kept before them, or the editor refused them alone (as the oracle works out it
    /// must). Each was checked alone; none were made together.
    FewTogether,
    /// The edit changes nothing, and the file came back byte for byte.
    Unchanged,
    /// The file was edited, and the output differs from it in the edited elements and the
    /// lengths enclosing them only.
    Edited,
    /// The editor refused the edit with the [`EditError`] variant named, where the oracle works
    /// out that it must.
    Refused(&'static str),
    /// Several edits were each checked alone, but not made together, for the reason given: the
    /// oracle cannot work out what their sum must come to.
    NotChecked(&'static str),
}

/// The form a file is edited in: as it is, or as a bare data set derived from it
/// (REQ-PARSE-0007), which the editor takes with [`ReadOptions::allow_raw`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Form {
    /// The Part-10 file as it is.
    Part10,
    /// The file without its File Preamble and `DICM` prefix and, unless `keep_meta`, without its
    /// File Meta Information: the data set alone, or led by the group-0002 elements of the File
    /// Meta Information, damaged or not, which then declare its transfer syntax, unless they name
    /// none.
    Bare {
        /// Whether the File Meta Information is kept, as the leading group-0002 elements.
        keep_meta: bool,
        /// Whether the editor is given the file's transfer syntax
        /// ([`EditOptions::transfer_syntax`]) rather than inferring it from the first elements.
        given: bool,
    },
}

impl Form {
    /// Every form: the file as it is, and each bare one.
    pub const ALL: [Self; 5] = [
        Self::Part10,
        Self::Bare {
            keep_meta: false,
            given: false,
        },
        Self::Bare {
            keep_meta: false,
            given: true,
        },
        Self::Bare {
            keep_meta: true,
            given: false,
        },
        Self::Bare {
            keep_meta: true,
            given: true,
        },
    ];
}

/// Why a file is not edited in a form: an [`Outcome`] it comes to as it is, or what is wrong.
#[derive(Debug)]
enum Skip {
    Outcome(Outcome),
    Problem(String),
}

impl Skip {
    fn outcome(self) -> Result<Outcome, String> {
        match self {
            Self::Outcome(outcome) => Ok(outcome),
            Self::Problem(problem) => Err(problem),
        }
    }
}

impl From<&'static str> for Skip {
    fn from(reason: &'static str) -> Self {
        Self::Outcome(Outcome::NotTaken(reason))
    }
}

/// A file, ready to be edited: the bytes the editor is given, and the stream an edit of its data
/// set, or of its File Meta Information if `meta`, is checked on, with its offsets.
struct Subject {
    /// The input: the Part-10 file, or its bare form.
    bytes: Vec<u8>,
    /// How the editor reads `bytes`, and is told their transfer syntax.
    read: ReadOptions,
    options: EditOptions,
    /// Where the File Meta Information starts in `bytes`, and where it ends, if it is there.
    meta_span: Option<(usize, usize)>,
    /// The encoding of the File Meta Information.
    meta_ts: TransferSyntax,
    /// Where the data set starts in `bytes`.
    dataset_start: usize,
    /// The data set's transfer syntax.
    ts: TransferSyntax,
    /// The bytes edits are checked on: the input, or its inflated data set.
    stream: Vec<u8>,
    /// Where in `stream` the part edited starts.
    base: usize,
    /// Where it ends.
    end: usize,
    meta: bool,
    /// Of a bare form: how the reader reads it, and the Part-10 file it is cut from.
    bare: Option<Bare>,
}

/// What the oracle keeps of a bare form, to work out whether an edit changes the encoding the
/// reader infers from it (REQ-PARSE-0007), which the editor must then refuse.
struct Bare {
    /// How the reader reads the input.
    reading: Reading,
    /// The Part-10 file the input is cut from, which has the editor make the same edit where it
    /// refuses the bare form's: its output, cut alike, is what the bare form's would be.
    twin: Vec<u8>,
    /// Where the input starts in `twin`.
    cut: usize,
    /// How the editor is told the transfer syntax of `twin`'s data set.
    twin_options: EditOptions,
}

/// How the reader reads a bare data set ([`read_file_recovering`] with
/// [`ReadOptions::allow_raw`]): the part of it that tells what the editor must keep.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    /// What it is read as.
    kind: Taken,
    /// Whether it is led by group-0002 elements: File Meta Information.
    led: bool,
    /// The tags of those elements as read, without a Transfer Syntax UID the reader adds.
    meta_tags: BTreeSet<Tag>,
    /// Whether they name a transfer syntax.
    declared: bool,
    /// The transfer syntax the data set is read in, named or inferred; `None` if neither.
    dataset: Option<TransferSyntax>,
}

/// What the reader takes input for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// A bare data set, its first elements in this encoding.
    Bare(TransferSyntax),
    /// A bare data set whose first elements infer no encoding: refused.
    NoEncoding,
    /// A Part-10 file.
    Part10,
}

/// How the reader reads `bytes`, with [`ReadOptions::allow_raw`].
fn reading(bytes: &[u8]) -> Result<Reading, String> {
    let none = |kind| Reading {
        kind,
        led: false,
        meta_tags: BTreeSet::new(),
        declared: false,
        dataset: None,
    };
    let file = match read_file_recovering(bytes, ReadOptions::new().with_allow_raw(true)) {
        Ok(file) => file.file,
        Err(ParseError::UnrecognizedEncoding { offset: 0, .. }) => {
            return Ok(none(Taken::NoEncoding));
        }
        Err(error) => return Err(format!("the bare data set does not read: {error}")),
    };
    let Origin::Raw {
        inferred,
        meta_group,
        transfer_syntax_declared,
    } = file.origin
    else {
        return Ok(none(Taken::Part10));
    };
    let mut meta_tags: BTreeSet<Tag> = file.meta.elements().iter().map(|e| e.tag).collect();
    if !transfer_syntax_declared {
        meta_tags.remove(&tags::TRANSFER_SYNTAX_UID);
    }
    Ok(Reading {
        kind: Taken::Bare(inferred),
        led: meta_group,
        meta_tags,
        declared: transfer_syntax_declared,
        dataset: file.meta.transfer_syntax(),
    })
}

impl Taken {
    /// The encoding inferred for the first elements, if one is.
    const fn inferred(self) -> Option<TransferSyntax> {
        match self {
            Self::Bare(inferred) => Some(inferred),
            Self::NoEncoding | Self::Part10 => None,
        }
    }
}

/// The part whose first elements are at offset 0 of the bare data set `bare`: its leading group
/// 0002 where a tag of that group begins it, read little endian as File Meta Information is
/// (PS3.10 §7.1), else its data set.
fn first_part(bare: &[u8]) -> EncodingPart {
    let group = tags::FILE_META_INFORMATION_GROUP_LENGTH.group;
    if bare.starts_with(&group.to_le_bytes()) {
        EncodingPart::MetaGroup
    } else {
        EncodingPart::Dataset
    }
}

/// A Part-10 file of the bare data set `bare`, its File Meta Information naming `ts`, and where
/// `bare` starts in it (PS3.10 §7.1).
fn part10_of(bare: &[u8], ts: TransferSyntax) -> (Vec<u8>, usize) {
    let mut uid = ts.uid().as_bytes().to_vec();
    if uid.len() % 2 == 1 {
        uid.push(0);
    }
    let element = |tag: Tag, vr: &[u8; 2], value: &[u8]| {
        let length = u16::try_from(value.len()).expect("short");
        [
            &tag.group.to_le_bytes()[..],
            &tag.element.to_le_bytes(),
            vr,
            &length.to_le_bytes(),
            value,
        ]
        .concat()
    };
    let uid = element(tags::TRANSFER_SYNTAX_UID, b"UI", &uid);
    let length = u32::try_from(uid.len()).expect("short").to_le_bytes();
    let group_length = element(tags::FILE_META_INFORMATION_GROUP_LENGTH, b"UL", &length);
    let head = [&[0; 128][..], b"DICM", &group_length, &uid].concat();
    let cut = head.len();
    ([head, bare.to_vec()].concat(), cut)
}

/// Checks that the bare form `view` read from a Part-10 file laid out as `laid`, whose data set is
/// in `ts`, kept its File Meta Information: read as laid out, in its encoding, up to where the
/// data set starts, which is in the transfer syntax it names, or else in the one the data set's
/// own first elements show, which the reader adds to it.
fn read_as_laid_out(
    view: &Result<RecoveredFile<'_>, ParseError>,
    laid: &Layout,
    ts: TransferSyntax,
) -> Result<(), Skip> {
    let expected = (
        Origin::Raw {
            inferred: laid.meta_ts,
            meta_group: true,
            transfer_syntax_declared: laid.ts != Named::Missing,
        },
        Some(ts),
    );
    let read = match view {
        Ok(file) => (file.file.origin, file.file.meta.transfer_syntax()),
        Err(error) => {
            return Err(Skip::Problem(format!(
                "the bare form led by its File Meta Information does not read: {error}"
            )));
        }
    };
    if read != expected {
        return Err(Skip::Problem(format!(
            "the bare form led by its File Meta Information reads as {read:?} where {expected:?} \
             was expected"
        )));
    }
    Ok(())
}

impl Subject {
    /// `original`, injected with `seed` if given, in `form`, if it is an editable Part-10 file
    /// whose `form` the oracle can lay out; else why not.
    fn new(original: &[u8], form: Form, injected: Option<u64>, meta: bool) -> Result<Self, Skip> {
        let laid = layout(original).ok_or("no File Meta Information laid out")?;
        file_ts(original, &laid).ok_or("no supported transfer syntax named or inferred")?;
        let bytes = match injected {
            Some(seed) => inject(original, seed).ok_or("nothing to inject")?,
            None => original.to_vec(),
        };
        let laid = layout(&bytes).ok_or("no File Meta Information laid out")?;
        let (ts, given) =
            file_ts(&bytes, &laid).ok_or("no supported transfer syntax named or inferred")?;
        let meta_end = laid.meta_end;
        let options = if given {
            EditOptions::new().with_transfer_syntax(ts)
        } else {
            EditOptions::new()
        };
        // What the oracle lays out, damaged or not, the editor must take: without edits, it comes
        // back as it was.
        let unedited = edit_file_with(&bytes, &[], &ReadOptions::new(), &options).map(|w| w.bytes);
        if unedited.as_ref() != Ok(&bytes) {
            return Err(Skip::Problem(format!(
                "laid out, yet not taken without edits: {:?}",
                unedited.err()
            )));
        }
        let mut subject = match form {
            Form::Part10 => Self {
                bytes,
                read: ReadOptions::new(),
                options,
                meta_span: Some((META_START, meta_end)),
                meta_ts: laid.meta_ts,
                dataset_start: meta_end,
                ts,
                stream: Vec::new(),
                base: 0,
                end: 0,
                meta,
                bare: None,
            },
            Form::Bare { keep_meta, given } => {
                let twin = (&bytes[..], options);
                Self::bare(twin, &laid, ts, keep_meta, given, meta)?
            }
        };
        let (stream, base, end) = match (meta, subject.meta_span) {
            (true, Some((start, end))) => (subject.bytes.clone(), start, end),
            // No File Meta Information to edit: an edit of it must find nothing.
            (true, None) => (Vec::new(), 0, 0),
            (false, _) => {
                let (stream, base) =
                    dataset_stream(&subject.bytes, subject.dataset_start, subject.ts)
                        .ok_or("data set does not inflate")?;
                let end = stream.len();
                (stream, base, end)
            }
        };
        (subject.stream, subject.base, subject.end) = (stream, base, end);
        Ok(subject)
    }

    /// The bare form of the Part-10 file `bytes`, laid out as `laid`, whose data set is in `ts`:
    /// without File Meta Information unless `keep_meta`, its transfer syntax given if `given`.
    ///
    /// Led by its File Meta Information, the bare form must read as the oracle laid the file out
    /// ([`read_file_recovering`], with [`ReadOptions::allow_raw`]), damaged or not, since the
    /// reader finds the end of a bare one as it does a Part-10 file's: the group in the encoding
    /// laid out, naming the transfer syntax laid out or, if it names none, the one inferred for the
    /// data set alone; any other reading is a problem. Without it, which encoding the editor must
    /// find for the first elements is the reader's to say: a data set whose encoding it infers is
    /// edited in that one; one whose encoding it does not infer, and is not given, must be refused
    /// with [`ParseError::UnrecognizedEncoding`], as the reader refuses it, naming the leading
    /// group 0002 if a tag of that group begins it and else the data set; one that begins with
    /// group 0002 reads as led by File Meta Information, and is not taken.
    fn bare(
        (bytes, twin_options): (&[u8], EditOptions),
        laid: &Layout,
        ts: TransferSyntax,
        keep_meta: bool,
        given: bool,
        meta: bool,
    ) -> Result<Self, Skip> {
        let meta_end = laid.meta_end;
        let start = if keep_meta { META_START } else { meta_end };
        let input = bytes[start..].to_vec();
        let dataset_start = meta_end - start;
        let read = ReadOptions::new().with_allow_raw(true);
        let options = if given {
            EditOptions::new().with_transfer_syntax(ts)
        } else {
            EditOptions::new()
        };
        let view = read_file_recovering(&input, read);
        let first_group = |order: ByteOrder| {
            let pair: [u8; 2] = input
                .get(dataset_start..dataset_start + 2)?
                .try_into()
                .ok()?;
            Some(match order {
                ByteOrder::LittleEndian => u16::from_le_bytes(pair),
                ByteOrder::BigEndian => u16::from_be_bytes(pair),
            })
        };
        let data_ts = if keep_meta {
            read_as_laid_out(&view, laid, ts)?;
            ts
        } else {
            match &view {
                Ok(file)
                    if matches!(
                        file.file.origin,
                        Origin::Raw {
                            meta_group: true,
                            ..
                        }
                    ) =>
                {
                    return Err("bare data set begins with group 0002".into());
                }
                Ok(_) if given => ts,
                Ok(file) => file
                    .file
                    .meta
                    .transfer_syntax()
                    .ok_or("bare data set of no transfer syntax")?,
                // The editor reads the first elements in the transfer syntax given.
                Err(ParseError::UnrecognizedEncoding { .. }) if given => {
                    if !ts.is_deflated() && first_group(ts.byte_order()) == Some(2) {
                        return Err("bare data set begins with group 0002".into());
                    }
                    ts
                }
                Err(ParseError::UnrecognizedEncoding { offset: 0, .. }) => {
                    let refused = edit_file_with(&input, &[], &read, &options);
                    let must = Err(EditError::Read(ParseError::UnrecognizedEncoding {
                        offset: 0,
                        part: first_part(&input),
                    }));
                    if refused != must {
                        return Err(Skip::Problem(format!(
                            "a bare data set that does not infer: {refused:?} where {must:?} \
                             was expected"
                        )));
                    }
                    return Err(Skip::Outcome(Outcome::Refused("UnrecognizedEncoding")));
                }
                Err(error) => {
                    return Err(Skip::Problem(format!(
                        "the bare form does not read: {error}"
                    )));
                }
            }
        };
        // Led by its File Meta Information, it is the Part-10 file cut; else its data set's twin
        // names the transfer syntax the editor finds for it.
        let (twin, cut, twin_options) = if keep_meta {
            (bytes.to_vec(), start, twin_options)
        } else {
            let (twin, cut) = part10_of(&input, data_ts);
            (twin, cut, EditOptions::new())
        };
        let bare = Bare {
            reading: reading(&input).map_err(Skip::Problem)?,
            twin,
            cut,
            twin_options,
        };
        Ok(Self {
            bytes: input,
            read,
            options,
            meta_span: keep_meta.then_some((0, dataset_start)),
            meta_ts: laid.meta_ts,
            dataset_start,
            ts: data_ts,
            stream: Vec::new(),
            base: 0,
            end: 0,
            meta,
            bare: Some(bare),
        })
    }

    /// What the token reader finds in the part edited.
    fn walk(&self) -> Set {
        let ts = if self.meta { self.meta_ts } else { self.ts };
        walk(&self.stream[self.base..self.end], self.base, ts)
    }

    /// Applies the edits `aimed`, giving the editor's answer as the stream it is checked on, and
    /// whether the editor refused them for changing the encoding the reader infers
    /// ([`EditError::EncodingChanged`]); `Err` if an edit of a deflated data set changes what
    /// comes before it or does not inflate, or if the editor refuses where the reader would infer
    /// as before, or edits where it would not.
    ///
    /// The output of a bare form is read back as the reader reads it ([`reading`]). Where the
    /// editor refuses, the stream given is the output it would have written, as its Part-10 twin's
    /// edit gives it (to be checked as an output is), read back so to show that the refusal is
    /// the one due.
    fn edit(&self, aimed: &[&Aimed<'_>]) -> Result<(Result<Vec<u8>, EditError>, bool), String> {
        let edits: Vec<Edit<'_>> = aimed.iter().map(|aimed| aimed.edit.clone()).collect();
        let result =
            edit_file_with(&self.bytes, &edits, &self.read, &self.options).map(|w| w.bytes);
        let (edited, refused) = match (result, &self.bare) {
            (Ok(edited), None) => (edited, false),
            (Ok(edited), Some(bare)) => {
                let change = self.encoding_change(bare, &edited, aimed)?;
                ensure!(
                    change.is_none(),
                    "edited, yet the reader would infer another encoding: {change:?}"
                );
                (edited, false)
            }
            (Err(error @ EditError::EncodingChanged { .. }), Some(bare)) => {
                let twin =
                    edit_file_with(&bare.twin, &edits, &ReadOptions::new(), &bare.twin_options)
                        .map(|w| w.bytes)
                        .map_err(|twin| {
                            format!("{error:?}, where the Part-10 twin is refused: {twin:?}")
                        })?;
                let would = twin
                    .get(bare.cut..)
                    .ok_or("the Part-10 twin's output is shorter than its header")?
                    .to_vec();
                let change = self.encoding_change(bare, &would, aimed)?;
                ensure_eq!(Some(error), change, "the refusal for the encoding inferred");
                (would, true)
            }
            (Err(error), _) => return Ok((Err(error), false)),
        };
        if self.meta || !self.ts.is_deflated() {
            return Ok((Ok(edited), refused));
        }
        let start = self.dataset_start;
        ensure!(
            edited.get(..start) == self.bytes.get(..start),
            "an edit of the data set changed the File Meta Information"
        );
        let inflated = inflate(&edited[start..], usize::MAX)
            .map_err(|error| format!("the edited data set does not inflate: {error}"))?;
        Ok((Ok(inflated), refused))
    }

    /// The refusal [`EditError::EncodingChanged`] the editor owes for `edited`, the output of the
    /// edits `aimed` of this bare form, worked out from how the reader reads input and output
    /// ([`reading`]); `None` if it owes none.
    ///
    /// The first elements must be read alike: as a bare data set still, led by group-0002
    /// elements if the input is, those being the input's with the edits of them made (else they
    /// end elsewhere), in the encoding inferred for the input's; where none is inferred for the
    /// input's, the transfer syntax given, in none or the one given. Otherwise the refusal is at
    /// offset 0, naming the leading group-0002 elements where the input has some, else the data
    /// set ([`EncodingPart`]). Then, where the input is led by group-0002 elements that name no
    /// transfer syntax and none is given, the data set must be read in the one inferred for the
    /// input's; else the refusal is where the data set starts, naming it. A deflated data set
    /// with nothing before it is all compressed stream, from which nothing is inferred.
    fn encoding_change(
        &self,
        bare: &Bare,
        edited: &[u8],
        aimed: &[&Aimed<'_>],
    ) -> Result<Option<EditError>, String> {
        let before = &bare.reading;
        if !before.led && self.ts.is_deflated() {
            return Ok(None);
        }
        let after = reading(edited)?;
        let given = self.options.transfer_syntax;
        let mut meta_tags = before.meta_tags.clone();
        for aimed in aimed.iter().filter(|aimed| aimed.meta) {
            match (aimed.node, &aimed.expected) {
                (_, After::Removed) => meta_tags.remove(&aimed.tag),
                (None, _) => meta_tags.insert(aimed.tag),
                (Some(_), _) => true,
            };
        }
        let was = before.kind.inferred();
        let now = after.kind.inferred();
        // A bare data set whose first elements infer nothing is taken with the transfer syntax
        // given, and led by no group-0002 elements.
        let bare_still = match after.kind {
            Taken::Bare(_) => true,
            Taken::NoEncoding => given.is_some(),
            Taken::Part10 => false,
        };
        let alike = bare_still && after.led == before.led && after.meta_tags == meta_tags;
        let kept = match was {
            Some(was) => now == Some(was),
            None => now.is_none() || now == given,
        };
        if !(alike && kept) {
            // The first elements are the leading group-0002 elements where the input has some.
            let part = if before.led {
                EncodingPart::MetaGroup
            } else {
                EncodingPart::Dataset
            };
            return Ok(Some(EditError::EncodingChanged {
                offset: 0,
                part,
                was,
                now,
            }));
        }
        if !before.led || before.declared || given.is_some() || after.dataset == before.dataset {
            return Ok(None);
        }
        Ok(Some(EditError::EncodingChanged {
            offset: u64::try_from(self.dataset_start).expect("fits"),
            part: EncodingPart::Dataset,
            was: before.dataset,
            now: after.dataset,
        }))
    }
}

/// Edits `bytes` in `form` as the editor must without edits: it comes back byte for byte, or,
/// only if it does not read as a Part-10 file up to its data set, is refused with
/// [`EditError::Read`]. A bare form is checked where the oracle takes it (see [`run`]).
pub fn no_edit(bytes: &[u8], form: Form) -> Result<Outcome, String> {
    if form != Form::Part10 {
        let subject = match Subject::new(bytes, form, None, false) {
            Ok(subject) => subject,
            Err(skip) => return skip.outcome(),
        };
        let edited =
            edit_file_with(&subject.bytes, &[], &subject.read, &subject.options).map(|w| w.bytes);
        ensure!(
            edited.as_ref() == Ok(&subject.bytes),
            "without edits, the bare data set does not come back as it was: {:?}",
            edited.err()
        );
        return Ok(Outcome::Unchanged);
    }
    match edit_file(bytes, &[], &ReadOptions::new()).map(|w| w.bytes) {
        Ok(edited) => {
            ensure!(
                edited == bytes,
                "without edits, the file does not come back as it was"
            );
            Ok(Outcome::Unchanged)
        }
        // Only what does not read as a Part-10 file up to its data set.
        Err(EditError::Read(error)) => {
            ensure!(
                dcmkit::parser::read_file(bytes).is_err(),
                "refused without edits, yet it reads: {error}"
            );
            Ok(Outcome::Refused("Read"))
        }
        Err(error) => Err(format!("refused without edits: {error}")),
    }
}

/// Has the editor make the edit of the File Meta Information drawn as `draw` on `subject`, which
/// has none, and checks that it finds nothing there: an insertion into it, or a replacement or
/// removal of an element of it.
fn no_meta(subject: &Subject, draw: &Draw) -> Result<Outcome, String> {
    let (tag, vr) = META_TAGS[index(draw.tag, META_TAGS.len())];
    let element = DataElement::bytes(tag, vr, value_for(vr, &draw.value));
    let at = TagPath::element(tag);
    let edit = match draw.kind {
        2 => Edit::insert_meta(TagPath::default(), element),
        0 | 3 => Edit::replace_meta(at, element),
        _ => Edit::remove_meta(at),
    };
    let edited = edit_file_with(
        &subject.bytes,
        std::slice::from_ref(&edit),
        &subject.read,
        &subject.options,
    );
    ensure_eq!(
        edited,
        Err(EditError::NotFound {
            path: edit.path().clone()
        }),
        "an edit of File Meta Information there is not"
    );
    Ok(Outcome::Refused("NotFound"))
}

/// Aims `draw` at `bytes` in `form` — at its File Meta Information if `meta`, else its data set;
/// with non-conformant encodings injected by [`inject`] first if `injected` gives a seed — has
/// the editor make it, and checks the result. A bare form without File Meta Information must
/// refuse an edit of it as [`EditError::NotFound`].
pub fn run(
    bytes: &[u8],
    form: Form,
    injected: Option<u64>,
    meta: bool,
    draw: &Draw,
) -> Result<Outcome, String> {
    let subject = match Subject::new(bytes, form, injected, meta) {
        Ok(subject) => subject,
        Err(skip) => return skip.outcome(),
    };
    if meta && subject.meta_span.is_none() {
        return no_meta(&subject, draw);
    }
    let set = subject.walk();
    let Some(aimed) = aim(draw, &subject.stream, &set, meta) else {
        return Ok(Outcome::NoTarget);
    };
    let (edited, refused) = subject.edit(&[&aimed])?;
    let outcome = check(&subject.stream, &aimed, edited)?;
    Ok(if refused {
        Outcome::Refused("EncodingChanged")
    } else {
        outcome
    })
}

/// Aims each of `draws` at `bytes` as [`run`] does, keeps those at distinct places, and checks
/// each alone; then has the editor make the edits that go alone in one call, and checks the
/// result: each length field enclosing several edits grown by the sum of their changes, and each
/// element replaced or inserted found at its own path when the output is walked again.
///
/// Where fewer than two edits go together, none are made together: the outcome is
/// [`Outcome::NoTarget`] if a draw found nothing to aim at (the file has no element an edit may
/// name), else [`Outcome::FewTogether`].
pub fn run_many(
    bytes: &[u8],
    form: Form,
    injected: Option<u64>,
    meta: bool,
    draws: &[Draw],
) -> Result<Outcome, String> {
    let subject = match Subject::new(bytes, form, injected, meta) {
        Ok(subject) => subject,
        Err(skip) => return skip.outcome(),
    };
    if meta && subject.meta_span.is_none() {
        // Nothing to edit together: each must find nothing alone.
        for draw in draws {
            no_meta(&subject, draw)?;
        }
        return Ok(Outcome::Refused("NotFound"));
    }
    let set = subject.walk();
    let stream = &subject.stream;
    // Each edit that goes alone and goes with those before it, with its change in size and the
    // fields enclosing it.
    let mut kept: Vec<(Aimed<'_>, i64)> = Vec::new();
    // Whether a draw found nothing to aim at, as only a file with no element an edit may name
    // gives.
    let mut no_target = false;
    for draw in draws {
        let Some(aimed) = aim(draw, stream, &set, meta) else {
            no_target = true;
            continue;
        };
        if kept.iter().any(|(other, _)| aimed.conflicts_with(other)) {
            continue;
        }
        let (edited, refused) = subject.edit(&[&aimed])?;
        let alone = edited
            .as_ref()
            .map(|edited| size_change(stream, edited))
            .ok()
            .filter(|_| !refused);
        check(stream, &aimed, edited)?;
        if let Some(delta) = alone {
            kept.push((aimed, delta));
        }
    }
    if kept.len() < 2 {
        return Ok(if no_target {
            Outcome::NoTarget
        } else {
            Outcome::FewTogether
        });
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
            // Each was checked alone, refused for its unreadable Group Length or not; the editor
            // is not asked to make them together.
            return Ok(Outcome::NotChecked(
                "a Group Length to adjust is not a 4-byte UL",
            ));
        };
        for (at, order) in enclosing {
            fields.entry(at).or_insert((order, 0)).1 += delta;
        }
    }
    let together: Vec<&Aimed<'_>> = kept.iter().map(|(aimed, _)| aimed).collect();
    let (result, refused) = subject.edit(&together)?;
    let out_of_range = fields.iter().find(|&(&at, &(order, delta))| {
        !(0..=0xFFFF_FFFE).contains(&(i64::from(get(stream, at, order)) + delta))
    });
    if let Some((&at, _)) = out_of_range {
        let overflow = matches!(result, Err(EditError::LengthOverflow { .. }));
        ensure!(overflow, "the length at {} overflows: {:?}", at, result);
        return Ok(Outcome::Refused("LengthOverflow"));
    }
    let edited = match result {
        Ok(edited) => edited,
        Err(error) => {
            let edits: Vec<&Edit<'_>> = together.iter().map(|aimed| &aimed.edit).collect();
            return Err(format!("{edits:?}: {error:?}"));
        }
    };
    kept.sort_by_key(|(aimed, _)| aimed.order());
    let in_order: Vec<(&Aimed<'_>, i64)> = kept.iter().map(|(a, d)| (a, *d)).collect();
    check_all(stream, &edited, &in_order, &fields)?;
    check_paths(&subject, &edited, &in_order)?;
    Ok(if refused {
        Outcome::Refused("EncodingChanged")
    } else {
        Outcome::Edited
    })
}

/// Checks, independently of the order [`check_all`] assumes, that each element `edits` replaced
/// or inserted is found at its own path when `edited` (the stream `subject` is checked on) is
/// walked again: in the File Meta Information for a meta edit, in the data set otherwise.
fn check_paths(
    subject: &Subject,
    edited: &[u8],
    edits: &[(&Aimed<'_>, i64)],
) -> Result<(), String> {
    let set = if subject.meta {
        // An edit of the File Meta Information changes nothing after it: its end moves by the
        // change in size. (Its Group Length, if any, may be wrong, as it was.)
        let start = subject.base;
        let grown =
            i64::try_from(subject.end).expect("fits") + size_change(&subject.stream, edited);
        let meta_end = usize::try_from(grown).expect("not negative");
        walk(&edited[start..meta_end], start, subject.meta_ts)
    } else {
        walk(&edited[subject.base..], subject.base, subject.ts)
    };
    for (aimed, _) in edits {
        if matches!(aimed.expected, After::Removed) {
            continue;
        }
        let mut steps = aimed.edit.path().steps().to_vec();
        if aimed.node.is_none() {
            steps.push(PathStep::element(aimed.tag));
        }
        let found = find(&set, &steps);
        ensure!(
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
    for step in init {
        set = &set.get(step.tag)?.items.as_ref()?.get(step.item?)?.set;
    }
    match last.item {
        None => set.get(last.tag),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use dcmkit::core::Tag;
    use dcmkit::dictionary::{tags, uids};

    use dcmkit::encoding::TransferSyntax;

    use super::{
        Damage, Draw, Form, Outcome, Subject, aim, check, damage, declared_meta_end, layout,
        no_edit, run, run_many,
    };

    fn seed(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fuzz/seeds")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The oracle fails an output that differs from the input outside the edit, or whose edited
    /// element is not what was asked: it can tell a wrong edit from a right one.
    #[test]
    fn a_change_outside_the_edit_fails_the_check() {
        let subject =
            Subject::new(&seed("explicit-le.dcm"), Form::Part10, None, false).expect("editable");
        let set = subject.walk();
        let draw = Draw {
            kind: 0,
            target: 0,
            value: b"ABCDEFGH".to_vec(),
            tag: 0,
        };
        let aimed = aim(&draw, &subject.stream, &set, false).expect("an element to replace");
        let (edited, refused) = subject.edit(&[&aimed]).expect("checkable");
        assert!(!refused, "a Part-10 file infers nothing");
        let edited = edited.expect("edited");
        let right = check(&subject.stream, &aimed, Ok(edited.clone()));
        assert_eq!(right, Ok(super::Outcome::Edited));

        // A byte of the data set after the edit, changed.
        let mut outside = edited.clone();
        let last = outside.len() - 1;
        outside[last] ^= 0xFF;
        assert!(check(&subject.stream, &aimed, Ok(outside)).is_err());

        // The input back, as if the edit had not been made.
        assert!(check(&subject.stream, &aimed, Ok(subject.stream.clone())).is_err());
    }

    /// An explicit-VR little-endian element of `tag`, VR UI, holding `uid` padded to even length
    /// (PS3.5 §7.1.2, §6.2).
    fn ui(tag: Tag, uid: &str) -> Vec<u8> {
        let mut value = uid.as_bytes().to_vec();
        if value.len() % 2 == 1 {
            value.push(0);
        }
        let length = u16::try_from(value.len()).expect("short");
        [
            &tag.group.to_le_bytes()[..],
            &tag.element.to_le_bytes(),
            b"UI",
            &length.to_le_bytes(),
            &value,
        ]
        .concat()
    }

    /// A Part-10 file of the explicit-VR little-endian `meta` elements after the Group Length, and
    /// the `dataset` elements (PS3.10 §7.1).
    fn part10(meta: &[Vec<u8>], dataset: &[Vec<u8>]) -> Vec<u8> {
        let elements = meta.concat();
        let group_length = u32::try_from(elements.len()).expect("short");
        let tag = tags::FILE_META_INFORMATION_GROUP_LENGTH;
        [
            &[0; 128][..],
            b"DICM",
            &tag.group.to_le_bytes(),
            &tag.element.to_le_bytes(),
            b"UL",
            &4u16.to_le_bytes(),
            &group_length.to_le_bytes(),
            &elements,
            &dataset.concat(),
        ]
        .concat()
    }

    /// A Part-10 file whose File Meta Information holds one element an edit of it may name,
    /// besides the Group Length, a second element with the same tag, and the Transfer Syntax UID
    /// (PS3.10 §7.1).
    fn one_editable_meta_element() -> Vec<u8> {
        part10(
            &[
                ui(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.4"),
                ui(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ],
            &[ui(tags::SOP_INSTANCE_UID, "1.2.3")],
        )
    }

    /// A Part-10 file whose data set holds one element a path names, and a second element with
    /// the same tag after it, which no path names.
    fn one_nameable_dataset_element() -> Vec<u8> {
        part10(
            &[
                ui(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ],
            &[
                ui(tags::SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::SOP_INSTANCE_UID, "1.2.4"),
            ],
        )
    }

    /// The targets a test draws across: both ends of the range and points between.
    const TARGETS: [usize; 5] = [
        0,
        usize::MAX / 4,
        usize::MAX / 2,
        usize::MAX / 4 * 3,
        usize::MAX,
    ];

    /// A replacement or removal of the data set draws among the elements a path names only:
    /// wherever the draw falls, it aims at the first element with its tag, never at the second.
    #[test]
    fn a_dataset_draw_aims_only_at_an_element_a_path_names() {
        let file = one_nameable_dataset_element();
        let subject = Subject::new(&file, Form::Part10, None, false).expect("editable");
        let set = subject.walk();
        let first = set.get(tags::SOP_INSTANCE_UID).expect("read").start;
        for kind in [0, 1, 3] {
            for target in TARGETS {
                let draw = Draw {
                    kind,
                    target,
                    value: b"1.2.5".to_vec(),
                    tag: 0,
                };
                let aimed = aim(&draw, &subject.stream, &set, false)
                    .unwrap_or_else(|| panic!("kind {kind}, target {target}: nothing to aim at"));
                assert_eq!(aimed.tag, tags::SOP_INSTANCE_UID);
                assert_eq!(aimed.node.map(|node| node.start), Some(first));
                let outcome = run(&file, Form::Part10, None, false, &draw);
                assert!(
                    matches!(outcome, Ok(Outcome::Edited | Outcome::Unchanged)),
                    "kind {kind}, target {target}: {outcome:?}"
                );
            }
        }
    }

    /// An explicit-VR little-endian sequence of `tag` of defined length, holding one item of
    /// defined length of `elements` (PS3.5 §7.5.1, Table 7.5-1).
    fn sequence(tag: Tag, elements: &[u8]) -> Vec<u8> {
        let item_length = u32::try_from(elements.len()).expect("short");
        let item = [
            &tags::ITEM.group.to_le_bytes()[..],
            &tags::ITEM.element.to_le_bytes(),
            &item_length.to_le_bytes(),
            elements,
        ]
        .concat();
        let length = u32::try_from(item.len()).expect("short");
        [
            &tag.group.to_le_bytes()[..],
            &tag.element.to_le_bytes(),
            b"SQ",
            &[0, 0],
            &length.to_le_bytes(),
            &item,
        ]
        .concat()
    }

    /// No draw aims into the items of a sequence after the first with its tag: a path's tag
    /// names the first, so `[(0008,1115), item 0]` leads into the first sequence's item, not
    /// the second's. Replacements, removals and insertions alike.
    #[test]
    fn no_draw_aims_into_a_sequence_no_path_reaches() {
        let file = part10(
            &[
                ui(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ],
            &[
                sequence(
                    tags::REFERENCED_SERIES_SEQUENCE,
                    &ui(tags::SERIES_INSTANCE_UID, "1.2.3"),
                ),
                sequence(
                    tags::REFERENCED_SERIES_SEQUENCE,
                    &ui(tags::SERIES_INSTANCE_UID, "1.2.4"),
                ),
            ],
        );
        let subject = Subject::new(&file, Form::Part10, None, false).expect("editable");
        let set = subject.walk();
        let second = set
            .elements
            .iter()
            .filter(|node| node.tag == tags::REFERENCED_SERIES_SEQUENCE)
            .nth(1)
            .expect("two sequences read");
        let inside = second.start..second.end.expect("read whole");
        for kind in [0, 1, 2, 3] {
            for target in TARGETS {
                let draw = Draw {
                    kind,
                    target,
                    value: b"1.2.5".to_vec(),
                    tag: 0,
                };
                let aimed = aim(&draw, &subject.stream, &set, false)
                    .unwrap_or_else(|| panic!("kind {kind}, target {target}: nothing to aim at"));
                assert!(
                    aimed
                        .place
                        .levels
                        .iter()
                        .all(|(_, sequence, _)| sequence.start != second.start),
                    "kind {kind}, target {target}: aimed into the second sequence"
                );
                assert!(
                    aimed.node.is_none_or(|node| !inside.contains(&node.start)),
                    "kind {kind}, target {target}: aimed inside the second sequence"
                );
                let outcome = run(&file, Form::Part10, None, false, &draw);
                assert!(outcome.is_ok(), "kind {kind}, target {target}: {outcome:?}");
            }
        }
    }

    /// A replacement or removal of the File Meta Information draws among the elements an edit of
    /// it may name only: wherever the draw falls, it aims at the one there is, never at the Group
    /// Length, the Transfer Syntax UID, or the second element with a tag.
    #[test]
    fn a_meta_draw_aims_only_at_an_editable_element() {
        let subject =
            Subject::new(&one_editable_meta_element(), Form::Part10, None, true).expect("editable");
        let set = subject.walk();
        let first = set
            .get(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)
            .expect("read")
            .start;
        for kind in [0, 1, 3] {
            for target in TARGETS {
                let draw = Draw {
                    kind,
                    target,
                    value: b"1.2.5".to_vec(),
                    tag: 0,
                };
                let aimed = aim(&draw, &subject.stream, &set, true)
                    .unwrap_or_else(|| panic!("kind {kind}, target {target}: nothing to aim at"));
                assert_eq!(aimed.tag, tags::MEDIA_STORAGE_SOP_INSTANCE_UID);
                assert_eq!(aimed.node.map(|node| node.start), Some(first));
                let outcome = run(
                    &one_editable_meta_element(),
                    Form::Part10,
                    None,
                    true,
                    &draw,
                );
                assert!(
                    matches!(outcome, Ok(Outcome::Edited | Outcome::Unchanged)),
                    "kind {kind}, target {target}: {outcome:?}"
                );
            }
        }
    }

    /// A draw of `kind` with `target`, whose value is made from `1.2.5`.
    fn draw(kind: u8, target: usize) -> Draw {
        Draw {
            kind,
            target,
            value: b"1.2.5".to_vec(),
            tag: 0,
        }
    }

    /// Several edits that each aim at something, but of which fewer than two go together, are
    /// [`Outcome::FewTogether`], not [`Outcome::NoTarget`]: two replacements of the one element a
    /// path names in the data set, wherever they fall, aim at the same element.
    #[test]
    fn edits_that_do_not_go_together_are_told_apart_from_no_target() {
        let file = one_nameable_dataset_element();
        for first in TARGETS {
            for second in TARGETS {
                let draws = [draw(0, first), draw(1, second)];
                let outcome = run_many(&file, Form::Part10, None, false, &draws);
                assert_eq!(
                    outcome,
                    Ok(Outcome::FewTogether),
                    "targets {first}, {second}"
                );
            }
        }
        // Two that go together are made together.
        let file = part10(
            &[
                ui(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ],
            &[
                ui(tags::SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::STUDY_INSTANCE_UID, "1.2.4"),
            ],
        );
        let draws = [draw(0, 0), draw(0, usize::MAX)];
        assert_eq!(
            run_many(&file, Form::Part10, None, false, &draws),
            Ok(Outcome::Edited)
        );
    }

    /// Several edits of a data set with no element an edit may name are [`Outcome::NoTarget`],
    /// even where an insertion among them finds a place: the replacements and removals find
    /// nothing to aim at.
    #[test]
    fn several_edits_of_a_dataset_with_no_element_find_nothing_to_aim_at() {
        let file = part10(
            &[
                ui(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ],
            &[],
        );
        let draws = [draw(0, 0), draw(1, usize::MAX)];
        assert_eq!(
            run_many(&file, Form::Part10, None, false, &draws),
            Ok(Outcome::NoTarget)
        );
        let draws = [draw(2, 0), draw(1, usize::MAX)];
        assert_eq!(
            run_many(&file, Form::Part10, None, false, &draws),
            Ok(Outcome::NoTarget)
        );
    }

    /// The bare forms: without File Meta Information, or led by it.
    const BARE: [Form; 4] = [Form::ALL[1], Form::ALL[2], Form::ALL[3], Form::ALL[4]];

    /// Each seed of an uncompressed encoding is edited in each bare form, as is a deflated one,
    /// except that the data set alone, deflated, infers no encoding: the editor must refuse it
    /// unless it is given.
    #[test]
    fn a_bare_form_of_each_encoding_is_edited() {
        for name in [
            "explicit-le.dcm",
            "implicit-le.dcm",
            "explicit-be.dcm",
            "deflated.dcm",
        ] {
            let file = seed(name);
            for form in BARE {
                let inferred_alone = form
                    == Form::Bare {
                        keep_meta: false,
                        given: false,
                    };
                let expected = if inferred_alone && name == "deflated.dcm" {
                    Outcome::Refused("UnrecognizedEncoding")
                } else {
                    Outcome::Edited
                };
                let draws = [draw(2, 0), draw(1, usize::MAX)];
                let outcome = run(&file, form, None, false, &draw(0, 0));
                assert_eq!(outcome, Ok(expected), "{name}, {form:?}");
                let together = run_many(&file, form, None, false, &draws);
                assert_eq!(together, Ok(expected), "{name}, {form:?}");
                assert!(
                    matches!(
                        super::no_edit(&file, form),
                        Ok(Outcome::Unchanged | Outcome::Refused("UnrecognizedEncoding"))
                    ),
                    "{name}, {form:?}"
                );
            }
        }
    }

    /// An edit of the File Meta Information is made where the bare form is led by it, and must
    /// find nothing where it is not.
    #[test]
    fn a_meta_edit_of_a_bare_form_edits_its_group_0002_or_finds_nothing() {
        // File Meta Information and data set in tag order, as a bare form's must be to infer.
        let file = part10(
            &[
                ui(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ],
            &[
                ui(tags::SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::STUDY_INSTANCE_UID, "1.2.4"),
            ],
        );
        for form in BARE {
            let Form::Bare { keep_meta, .. } = form else {
                unreachable!("bare")
            };
            for kind in [0, 1, 2] {
                let outcome = run(&file, form, None, true, &draw(kind, 0));
                let expected = if keep_meta {
                    Outcome::Edited
                } else {
                    Outcome::Refused("NotFound")
                };
                assert_eq!(outcome, Ok(expected), "{form:?}, kind {kind}");
            }
        }
    }

    /// A data set that reads as well in two encodings — empty values, which read as well
    /// byte-swapped — infers none: alone, it is edited only with its transfer syntax given.
    #[test]
    fn a_bare_data_set_that_infers_no_encoding_is_edited_only_given() {
        let empty = |tag: Tag, vr: &[u8; 2]| {
            [
                &tag.group.to_le_bytes()[..],
                &tag.element.to_le_bytes(),
                vr,
                &[0, 0],
            ]
            .concat()
        };
        let file = part10(
            &[
                ui(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3"),
                ui(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ],
            &[
                empty(tags::STUDY_DATE, b"DA"),
                empty(tags::PATIENT_NAME, b"PN"),
            ],
        );
        for (keep_meta, given, expected) in [
            (false, false, Outcome::Refused("UnrecognizedEncoding")),
            (false, true, Outcome::Edited),
            (true, false, Outcome::Edited),
        ] {
            let form = Form::Bare { keep_meta, given };
            let outcome = run(&file, form, None, false, &draw(1, 0));
            assert_eq!(outcome, Ok(expected), "{form:?}");
        }
    }

    /// Each damage of the File Meta Information of each seed takes the group out of the reach of
    /// its Group Length, and the file is edited all the same, in its data set and in the group
    /// itself, where the oracle finds the group to end: but for a deflated data set with no
    /// Transfer Syntax UID to name it, which infers no encoding and so is not taken.
    #[test]
    fn a_file_whose_file_meta_information_is_damaged_is_edited() {
        for name in [
            "explicit-le.dcm",
            "implicit-le.dcm",
            "explicit-be.dcm",
            "deflated.dcm",
        ] {
            let file = seed(name);
            let intact = layout(&file).expect("laid out");
            for damaged_as in [Damage::GroupLengthOff(2)]
                .into_iter()
                .chain(Damage::all(-4))
            {
                let damaged = damage(&file, damaged_as).expect("damaged");
                let laid = layout(&damaged).expect("laid out");
                let shift = damaged.len().cast_signed() - file.len().cast_signed();
                assert_eq!(
                    laid.meta_end.cast_signed(),
                    intact.meta_end.cast_signed() + shift,
                    "{name}, {damaged_as:?}"
                );
                let implicit = damaged_as == Damage::Implicit;
                assert_eq!(
                    laid.meta_ts == TransferSyntax::ImplicitVrLittleEndian,
                    implicit,
                    "{name}, {damaged_as:?}"
                );
                if !implicit && damaged_as != Damage::NoTransferSyntax {
                    assert_eq!(declared_meta_end(&damaged), None, "{name}, {damaged_as:?}");
                }
                let not_taken = name == "deflated.dcm" && damaged_as == Damage::NoTransferSyntax;
                let expected = if not_taken {
                    Outcome::NotTaken("no supported transfer syntax named or inferred")
                } else {
                    Outcome::Edited
                };
                for meta in [false, true] {
                    let outcome = run(&damaged, Form::Part10, None, meta, &draw(1, 0));
                    assert_eq!(outcome, Ok(expected), "{name}, {damaged_as:?}, meta {meta}");
                }
                let together = run_many(
                    &damaged,
                    Form::Part10,
                    None,
                    false,
                    &[draw(2, 0), draw(1, usize::MAX)],
                );
                assert_eq!(together, Ok(expected), "{name}, {damaged_as:?}");
                let unedited = no_edit(&damaged, Form::Part10);
                let expected = if damaged_as == Damage::NoTransferSyntax {
                    Outcome::Refused("Read")
                } else {
                    Outcome::Unchanged
                };
                assert_eq!(unedited, Ok(expected), "{name}, {damaged_as:?}");
            }
        }
    }

    /// A damaged File Meta Information whose last element is cut short by the end of the input
    /// has no end to find: the oracle does not lay it out, and the editor must refuse it.
    #[test]
    fn a_damaged_file_meta_information_cut_short_is_not_taken() {
        let file = seed("explicit-le.dcm");
        let damaged = damage(&file, Damage::NoGroupLength).expect("damaged");
        let laid = layout(&damaged).expect("laid out");
        let cut = &damaged[..laid.meta_end - 1];
        assert!(layout(cut).is_none(), "the oracle does not lay it out");
        assert_eq!(
            run(cut, Form::Part10, None, false, &draw(1, 0)),
            Ok(Outcome::NotTaken("no File Meta Information laid out"))
        );
        assert_eq!(no_edit(cut, Form::Part10), Ok(Outcome::Refused("Read")));
    }
}
