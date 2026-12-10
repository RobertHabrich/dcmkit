//! A [`PrivateDictionary`] read from text in DCMTK's data dictionary format (`.dic`).
//!
//! The format is not the standard's: it is the one the DCMTK toolkit reads its dictionaries from,
//! such as its `private.dic`, and a de-facto interchange format for private dictionaries. This
//! reader is written from the format's description alone. What it maps to is the standard's:
//! a private data element is identified by its creator, its odd group, and its offset within the
//! block the creator reserves (PS3.5 §7.8.1).

use std::collections::HashMap;

use dcmkit_core::{Tag, Vr};

use crate::{PrivateDictionary, PrivateEntry, Vm};

/// A private dictionary read from text in DCMTK's data dictionary format, the `.dic` files of
/// that toolkit — an interchange format, not the standard's.
///
/// # The format
///
/// The text is read line by line (LF or CR LF). A line that is blank, or whose first character
/// other than white space is `#`, is a comment. Every other line is an entry of four or five
/// fields separated by single tabs, each field stripped of surrounding white space:
///
/// | Field | Example | Read as |
/// |-------|---------|---------|
/// | Tag | `(0009,"ACME 1.0",01)` | the group, the creator, and the offset or element |
/// | VR | `US`, `ox` | [`PrivateEntry::vrs`] |
/// | Name | `AcmeCount` | [`PrivateEntry::keyword`]; [`PrivateEntry::name`] stays empty |
/// | VM | `1`, `1-n`, `2-2n` | [`PrivateEntry::vm`], read as [`Vm`]'s `FromStr` reads it |
/// | Version | `PrivateTag` | ignored, and may be left out |
///
/// The Tag is `(gggg,"CREATOR",ee)` — the element at offset `ee` of whichever block `CREATOR`
/// reserves in group `gggg` (PS3.5 §7.8.1) — or `(gggg,"CREATOR",eeee)` with `eeee` at least
/// `1000` — the element `eeee` alone, in the block its first two digits name, which `CREATOR`
/// must have reserved. The digits are hexadecimal, of either case. A vendor whose elements do not
/// fit in one block writes the second form, a block each, the same offset in two blocks being two
/// elements. [`get_tag`](PrivateDictionary::get_tag), which the validator uses, keeps them
/// apart: `(0019,"ACME 1.0",1010)` describes (0019,1010) and not (0019,1110).
/// [`get`](PrivateDictionary::get) knows the offset alone, not the block, and so reads that entry
/// leniently as the element at offset `10` of any block, the latest entry winning where the
/// entries of several blocks give the offset.
///
/// The group may be a range of odd groups, `gggg-o-gggg`, or `gggg-u-gggg` (every group, of
/// which only the odd ones hold private data elements); the element part may be a range of
/// offsets, `ee-ee` (the even ones, the default of DCMTK's range notation), `ee-o-ee` (the odd
/// ones) or `ee-u-ee` (all of them), or a range of elements `eeee-eeee` within one block, read
/// as the elements of that block. A single group must be odd, and a plain range of groups,
/// `gggg-gggg`, which DCMTK reads as the even ones, is an error: private data elements are in odd
/// groups (PS3.5 §7.8). They are not in 0001, 0003, 0005, 0007 or FFFF either (PS3.5 §7.8.1):
/// an entry in one of those groups is checked like any other and then skipped, as is a range
/// that covers none but them, and a range that covers some of them covers the others alone.
/// DCMTK's own private dictionary has such entries, so they are not an error.
///
/// The creator is matched as written, case included, its trailing spaces removed as those of a
/// Private Creator value are (an LO value, PS3.5 §6.2); it may hold spaces, hyphens, dots and
/// commas, but no backslash, double quote or tab. A Tag without a creator, `(gggg,eeee)`, is a
/// public data element, as a `.dic` file that mixes them lists: its line is skipped, provided its
/// group and element are four hexadecimal digits or `x` placeholders each, or a range of two such
/// in the notation above; any other Tag without a creator is an error.
///
/// The Name may not be empty. The VM is read as [`Vm`]'s `FromStr` reads it, which takes no
/// multiplicity of zero values.
///
/// The VR is a VR of the standard (`US`, `OB`, …) or one of DCMTK's pseudo-VRs for elements
/// that may take one of several:
///
/// | VR | VRs | As for |
/// |----|-----|--------|
/// | `xs` | US, SS | Smallest Image Pixel Value (0028,0106) |
/// | `ox` | OB, OW | Overlay Data (60xx,3000) |
/// | `px` | OB, OW | Pixel Data (7FE0,0010) |
/// | `lt` | US, SS, OW | Gray Lookup Table Data (0028,1200) |
/// | `up` | UL | Offset of the Next Directory Record (0004,1400) |
/// | `na` | none | Item (FFFE,E000) |
/// | `UN` | none | an element whose VR the dictionary does not know |
///
/// An entry that gives no VR (`na`, `UN`) gives no VM either: the value of an element whose VR
/// is unknown cannot be counted, so the VM such an entry states is checked for its syntax and
/// then dropped.
///
/// An entry replaces an earlier one of the same Tag, whether later in the same text or in text
/// read later with [`extend_from_str`](Self::extend_from_str); where the elements of entries of
/// different Tags overlap (an offset and an element of its block, a range and what it covers),
/// the later entry wins for them.
///
/// # Examples
/// ```
/// use dcmkit_core::{Tag, Vr};
/// use dcmkit_dictionary::{DicPrivateDictionary, PrivateDictionary, Vm};
///
/// let dictionary = DicPrivateDictionary::parse(
///     "# A vendor's elements\n\
///      (0009,\"ACME 1.0\",01)\tUS\tAcmeCount\t1\tPrivateTag\n\
///      (0009,\"ACME 1.0\",1102)\tox\tAcmeCurve\t1\tPrivateTag\n\
///      (0008,0020)\tDA\tStudyDate\t1\tDICOM\n",
/// )?;
/// assert_eq!(dictionary.len(), 2, "the public entry is skipped");
///
/// // (0009,1001) in the block (0009,0010) reserves, or (0009,2001) in that of (0009,0020).
/// let count = dictionary.get_tag("ACME 1.0", Tag::new(0x0009, 0x2001)).expect("known");
/// assert_eq!(count.keyword, "AcmeCount");
/// assert_eq!(count.vrs, [Vr::Us]);
/// assert_eq!(count.vm, Some(Vm::fixed(1)));
/// assert!(dictionary.get("ACME 2.0", 0x0009, 0x01).is_none());
///
/// // (0009,1102) only, where ACME 1.0 reserves the block (0009,0011).
/// let curve = dictionary.get_tag("ACME 1.0", Tag::new(0x0009, 0x1102)).expect("known");
/// assert_eq!(curve.vrs, [Vr::Ob, Vr::Ow]);
/// assert!(dictionary.get_tag("ACME 1.0", Tag::new(0x0009, 0x1002)).is_none());
/// // By offset alone, whatever the block.
/// assert_eq!(dictionary.get("ACME 1.0", 0x0009, 0x02).map(|e| e.keyword), Some("AcmeCurve"));
/// # Ok::<(), dcmkit_dictionary::DicError>(())
/// ```
///
/// Text read later wins, and an error names its line:
/// ```
/// use dcmkit_core::Vr;
/// use dcmkit_dictionary::{DicErrorKind, DicPrivateDictionary, PrivateDictionary};
///
/// let mut dictionary = DicPrivateDictionary::parse("(0009,\"ACME 1.0\",01)\tUS\tAcmeCount\t1")?;
/// dictionary.extend_from_str("(0009,\"ACME 1.0\",01)\tSS\tAcmeCount\t1")?;
/// assert_eq!(dictionary.get("ACME 1.0", 0x0009, 0x01).map(|e| e.vrs), Some(&[Vr::Ss][..]));
///
/// let error = dictionary.extend_from_str("#\n(0009,\"ACME 1.0\",03)\tQQ\tAcmeOther\t1").unwrap_err();
/// assert_eq!(error.line, 2);
/// assert_eq!(error.kind, DicErrorKind::UnknownVr("QQ".to_owned()));
/// assert_eq!(error.to_string(), "line 2: unknown VR \"QQ\"");
/// assert_eq!(dictionary.len(), 1, "unchanged by the text in error");
/// # Ok::<(), dcmkit_dictionary::DicError>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct DicPrivateDictionary {
    /// The entries, by creator.
    creators: HashMap<Box<str>, Creator>,
    /// The sequence number the next entry gets: a later entry has a greater one.
    next: u64,
}

/// The entries of one creator.
#[derive(Debug, Clone, Default)]
struct Creator {
    /// The entries for one group and offset, in any block.
    offsets: HashMap<(u16, u8), Stored>,
    /// The entries for one group and element, in its block alone.
    elements: HashMap<(u16, u16), Stored>,
    /// The entries for a range of groups, offsets or elements.
    ranges: HashMap<Range, Stored>,
}

impl Creator {
    /// The latest entry for the element at `offset` in `group`, in `block` or, when it is
    /// `None`, in any block.
    fn latest(&self, group: u16, block: Option<u8>, offset: u8) -> Option<&Stored> {
        let blocks = match block {
            Some(block) => block..=block,
            // The blocks a Private Creator element can reserve (PS3.5 §7.8.1).
            None => 0x10..=0xFF,
        };
        let elements = blocks.filter_map(|block| {
            self.elements
                .get(&(group, u16::from_be_bytes([block, offset])))
        });
        let ranges = self
            .ranges
            .iter()
            .filter(move |(range, _)| range.contains(group, block, offset))
            .map(|(_, stored)| stored);
        self.offsets
            .get(&(group, offset))
            .into_iter()
            .chain(elements)
            .chain(ranges)
            .max_by_key(|stored| stored.seq)
    }
}

/// One entry as held.
#[derive(Debug, Clone)]
struct Stored {
    /// Its sequence number: the greatest wins where entries overlap.
    seq: u64,
    keyword: Box<str>,
    vrs: Box<[Vr]>,
    vm: Option<Vm>,
}

/// Which numbers of a range an entry covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Parity {
    Even,
    Odd,
    Any,
}

impl Parity {
    const fn admits(self, number: u16) -> bool {
        match self {
            Parity::Even => number.is_multiple_of(2),
            Parity::Odd => !number.is_multiple_of(2),
            Parity::Any => true,
        }
    }
}

/// The elements a range entry covers: in the odd groups of `groups` that may hold private data
/// elements, the offsets of `offsets` that `parity` admits, bounds included, in `block` or, when
/// it is `None`, in any block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Range {
    groups: (u16, u16),
    block: Option<u8>,
    offsets: (u8, u8),
    parity: Parity,
}

impl Range {
    /// Whether the element at `offset` of `group` is covered, in `block` or, when it is `None`,
    /// in a block unknown.
    fn contains(&self, group: u16, block: Option<u8>, offset: u8) -> bool {
        let in_block = match (self.block, block) {
            (Some(own), Some(block)) => own == block,
            _ => true,
        };
        in_block
            && holds_private_elements(group)
            && (self.groups.0..=self.groups.1).contains(&group)
            && (self.offsets.0..=self.offsets.1).contains(&offset)
            && self.parity.admits(u16::from(offset))
    }
}

/// What a Tag field names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// One group and offset, in any block (`ee`).
    Offset(u16, u8),
    /// One group and element, in its block alone (`eeee`).
    Element(u16, u16),
    /// A range of them.
    Range(Range),
}

/// One entry as read, before it is added.
#[derive(Debug)]
struct Parsed<'t> {
    creator: &'t str,
    target: Target,
    stored: Stored,
}

/// An error in the text of a [`DicPrivateDictionary`]: the line it is on, and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {kind}")]
#[non_exhaustive]
pub struct DicError {
    /// The line, counted from 1.
    pub line: usize,
    /// What is wrong with it.
    pub kind: DicErrorKind,
}

/// What is wrong with a line of the text of a [`DicPrivateDictionary`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DicErrorKind {
    /// The line has not four or five fields separated by tabs (Tag, VR, Name, VM, Version).
    #[error(
        "{found} tab-separated field(s) where 4 or 5 are expected (Tag, VR, Name, VM, Version)"
    )]
    FieldCount {
        /// How many fields it has.
        found: usize,
    },
    /// The Tag field is none of the forms the format has, or names no private data element.
    #[error("tag {tag:?}: {reason}")]
    Tag {
        /// The field.
        tag: String,
        /// What is wrong with it.
        reason: DicTagError,
    },
    /// The VR field is neither a VR of the standard nor one of DCMTK's pseudo-VRs.
    #[error("unknown VR {0:?}")]
    UnknownVr(String),
    /// The Name field is empty.
    #[error("the Name field is empty")]
    EmptyName,
    /// The VM field is no value multiplicity (see [`Vm`]'s `FromStr`).
    #[error("VM {0:?} is not a value multiplicity such as 1, 1-3, 1-n or 2-2n")]
    InvalidVm(String),
}

/// What is wrong with the Tag field of a line of a [`DicPrivateDictionary`]'s text
/// ([`DicErrorKind::Tag`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DicTagError {
    /// The field is not in parentheses.
    #[error("not in parentheses")]
    NotInParentheses,
    /// The field has no creator in double quotes and is no public tag either: not
    /// `(gggg,eeee)` of hexadecimal digits, `x` placeholders, and DCMTK's range notation.
    #[error("neither a private tag with its creator in double quotes nor a public tag (gggg,eeee)")]
    NotATag,
    /// No comma separates the group from the creator.
    #[error("no comma between the group and the creator")]
    NoCommaAfterGroup,
    /// The creator is not in double quotes right after the group.
    #[error("the creator is not in double quotes after the group")]
    CreatorNotQuoted,
    /// No comma separates the creator from the element.
    #[error("no comma between the creator and the element")]
    NoCommaAfterCreator,
    /// The creator is empty, or spaces alone.
    #[error("the creator is empty")]
    EmptyCreator,
    /// The creator holds a backslash, the value delimiter, which a Private Creator value of
    /// VM 1 cannot hold.
    #[error("the creator holds a backslash, which a Private Creator value cannot")]
    BackslashInCreator,
    /// The group, or an end of the group range, is not four hexadecimal digits.
    #[error("the group is not four hexadecimal digits")]
    GroupNotHex,
    /// The group is even, and private data elements are in odd groups (PS3.5 §7.8).
    #[error("the group is even, and private data elements are in odd groups (PS3.5 §7.8)")]
    EvenGroup,
    /// The group is a plain range `gggg-gggg`, which DCMTK reads as the even groups, and
    /// private data elements are in odd groups (PS3.5 §7.8).
    #[error(
        "a range of even groups (write gggg-o-gggg for the odd ones), and private data elements \
         are in odd groups (PS3.5 §7.8)"
    )]
    EvenGroupRange,
    /// The group range ends before it starts.
    #[error("the group range ends before it starts")]
    GroupRangeReversed,
    /// The group range holds no odd group.
    #[error("the group range holds no odd group")]
    GroupRangeEmpty,
    /// The element, or an end of the element range, is not two or four hexadecimal digits, or
    /// the two ends have different widths.
    #[error("the element is not two or four hexadecimal digits")]
    ElementNotHex,
    /// An element of four digits is below `1000`, outside the blocks a Private Creator can
    /// reserve (PS3.5 §7.8.1).
    #[error(
        "an element of four digits is below 1000, outside the blocks a creator reserves \
         (PS3.5 §7.8.1)"
    )]
    ElementBelow1000,
    /// A range of elements of four digits spans more than one block.
    #[error("the element range spans more than one block")]
    ElementRangeSpansBlocks,
    /// The element range ends before it starts.
    #[error("the element range ends before it starts")]
    ElementRangeReversed,
    /// The element range holds no element of its parity.
    #[error("the element range holds no element")]
    ElementRangeEmpty,
}

impl DicPrivateDictionary {
    /// The dictionary that knows nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the dictionary `text` holds.
    ///
    /// # Errors
    /// [`DicError`] for the first line that is no comment and no well-formed entry.
    pub fn parse(text: &str) -> Result<Self, DicError> {
        let mut dictionary = Self::new();
        dictionary.extend_from_str(text)?;
        Ok(dictionary)
    }

    /// Adds the entries `text` holds, each replacing any entry already held for the same Tag,
    /// and winning over those that cover some of its elements.
    ///
    /// # Errors
    /// [`DicError`] for the first line that is no comment and no well-formed entry; the
    /// dictionary is then left as it was, none of the entries of `text` added.
    pub fn extend_from_str(&mut self, text: &str) -> Result<(), DicError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut parsed = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let entry = parse_line(line).map_err(|kind| DicError {
                line: index + 1,
                kind,
            })?;
            parsed.extend(entry);
        }
        for Parsed {
            creator,
            target,
            mut stored,
        } in parsed
        {
            stored.seq = self.next;
            self.next += 1;
            let entries = self.creators.entry(creator.into()).or_default();
            match target {
                Target::Offset(group, offset) => {
                    entries.offsets.insert((group, offset), stored);
                }
                Target::Element(group, element) => {
                    entries.elements.insert((group, element), stored);
                }
                Target::Range(range) => {
                    entries.ranges.insert(range, stored);
                }
            }
        }
        Ok(())
    }

    /// The number of entries held: those of every text read, less those a later entry of the
    /// same Tag replaced; a range entry counts as one.
    #[must_use]
    pub fn len(&self) -> usize {
        self.creators
            .values()
            .map(|creator| creator.offsets.len() + creator.elements.len() + creator.ranges.len())
            .sum()
    }

    /// Whether no entry is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Stored {
    fn entry(&self) -> PrivateEntry<'_> {
        PrivateEntry {
            keyword: &self.keyword,
            name: "",
            vrs: &self.vrs,
            vm: self.vm,
        }
    }
}

impl PrivateDictionary for DicPrivateDictionary {
    /// Looks up the element at `offset` in a block `creator` reserves in `group`, the block
    /// unknown: an entry of the form `(gggg,"CREATOR",eeee)` counts for its offset in any block
    /// (see [`DicPrivateDictionary`]).
    fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
        let stored = self.creators.get(creator)?.latest(group, None, offset)?;
        Some(stored.entry())
    }

    /// Looks up the private data element `tag` as reserved by `creator`: an entry of the form
    /// `(gggg,"CREATOR",eeee)` counts for that one element, in its block alone (see
    /// [`DicPrivateDictionary`]).
    fn get_tag(&self, creator: &str, tag: Tag) -> Option<PrivateEntry<'_>> {
        let offset = tag.private_element_offset()?;
        let [block, _] = tag.element.to_be_bytes();
        let stored = self
            .creators
            .get(creator)?
            .latest(tag.group, Some(block), offset)?;
        Some(stored.entry())
    }
}

/// Reads one line: `None` for a comment, a blank line, a public entry, or an entry of the groups
/// that hold no private data elements.
fn parse_line(line: &str) -> Result<Option<Parsed<'_>>, DicErrorKind> {
    let content = line.trim_start();
    if content.is_empty() || content.starts_with('#') {
        return Ok(None);
    }
    let fields: Vec<&str> = line.split('\t').map(str::trim).collect();
    let (tag, vr, name, vm) = match fields.as_slice() {
        &[tag, vr, name, vm] | &[tag, vr, name, vm, _] => (tag, vr, name, vm),
        other => return Err(DicErrorKind::FieldCount { found: other.len() }),
    };
    let tag_error = |reason| DicErrorKind::Tag {
        tag: tag.to_owned(),
        reason,
    };
    let TagField::Private(creator, target) = parse_tag(tag).map_err(tag_error)? else {
        return Ok(None);
    };
    let vrs = parse_vr(vr).ok_or_else(|| DicErrorKind::UnknownVr(vr.to_owned()))?;
    if name.is_empty() {
        return Err(DicErrorKind::EmptyName);
    }
    let vm = vm
        .parse::<Vm>()
        .map_err(|_| DicErrorKind::InvalidVm(vm.to_owned()))?;
    Ok(target.map(|target| Parsed {
        creator,
        target,
        stored: Stored {
            seq: 0,
            keyword: name.into(),
            vm: (!vrs.is_empty()).then_some(vm),
            vrs,
        },
    }))
}

/// The VRs the VR field `text` stands for: a VR of the standard, or a pseudo-VR of DCMTK's
/// (see [`DicPrivateDictionary`]); `None` for anything else.
fn parse_vr(text: &str) -> Option<Box<[Vr]>> {
    let vrs: &[Vr] = match text {
        "xs" => &[Vr::Us, Vr::Ss],
        "ox" | "px" => &[Vr::Ob, Vr::Ow],
        "lt" => &[Vr::Us, Vr::Ss, Vr::Ow],
        "up" => &[Vr::Ul],
        "na" | "UN" => &[],
        _ => {
            let &[first, second] = text.as_bytes() else {
                return None;
            };
            return Vr::from_code([first, second]).map(|vr| Box::from([vr]));
        }
    };
    Some(vrs.into())
}

/// `text` as exactly four hexadecimal digits, of either case.
fn hex4(text: &str) -> Option<u16> {
    (text.len() == 4 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u16::from_str_radix(text, 16).ok())
        .flatten()
}

/// `text` split at the range notation of DCMTK's format: the low end, and the parity and high
/// end of a range.
fn split_range(text: &str) -> (&str, Option<(Parity, &str)>) {
    for (separator, parity) in [("-o-", Parity::Odd), ("-u-", Parity::Any)] {
        if let Some((low, high)) = text.split_once(separator) {
            return (low, Some((parity, high)));
        }
    }
    match text.split_once('-') {
        Some((low, high)) => (low, Some((Parity::Even, high))),
        None => (text, None),
    }
}

/// Whether `part`, the group or element part of a public tag, has the shape DCMTK's
/// dictionaries give it: four hexadecimal digits or `x` placeholders, or a range of two such.
fn is_public_part(part: &str) -> bool {
    let digits = |text: &str| {
        text.len() == 4
            && text
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'x' || b == b'X')
    };
    let (low, high) = split_range(part);
    digits(low) && high.is_none_or(|(_, high)| digits(high))
}

/// Whether private data elements may be in the odd group `group`: not in 0001, 0003, 0005,
/// 0007 or FFFF (PS3.5 §7.8.1).
fn holds_private_elements(group: u16) -> bool {
    !group.is_multiple_of(2) && !matches!(group, 0x0001 | 0x0003 | 0x0005 | 0x0007 | 0xFFFF)
}

/// What a Tag field names.
enum TagField<'t> {
    /// A public data element (no creator).
    Public,
    /// The creator, and what the field names: `None` when its groups hold no private data
    /// elements.
    Private(&'t str, Option<Target>),
}

/// Reads a Tag field; `Err` says what is wrong.
fn parse_tag(tag: &str) -> Result<TagField<'_>, DicTagError> {
    let inner = tag
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .ok_or(DicTagError::NotInParentheses)?;
    if !inner.contains('"') {
        return match inner.split_once(',') {
            Some((group, element)) if is_public_part(group) && is_public_part(element) => {
                Ok(TagField::Public)
            }
            _ => Err(DicTagError::NotATag),
        };
    }
    let (group, rest) = inner
        .split_once(',')
        .ok_or(DicTagError::NoCommaAfterGroup)?;
    let (creator, element) = rest
        .strip_prefix('"')
        .and_then(|rest| rest.split_once('"'))
        .ok_or(DicTagError::CreatorNotQuoted)?;
    let element = element
        .strip_prefix(',')
        .ok_or(DicTagError::NoCommaAfterCreator)?;
    let creator = creator.trim_end_matches(' ');
    if creator.is_empty() {
        return Err(DicTagError::EmptyCreator);
    }
    if creator.contains('\\') {
        return Err(DicTagError::BackslashInCreator);
    }
    let groups = parse_groups(group)?;
    let ElementPart {
        block,
        offsets,
        parity,
    } = parse_offsets(element)?;
    // The groups 0001, 0003, 0005, 0007 and FFFF hold no private data elements (PS3.5 §7.8.1);
    // DCMTK's own private dictionary has entries in them all the same, which are skipped.
    let Some(groups) = groups else {
        return Ok(TagField::Private(creator, None));
    };
    let target = match block {
        _ if groups.0 != groups.1 || offsets.0 != offsets.1 => Target::Range(Range {
            groups,
            block,
            offsets,
            parity,
        }),
        None => Target::Offset(groups.0, offsets.0),
        Some(block) => Target::Element(groups.0, u16::from_be_bytes([block, offsets.0])),
    };
    Ok(TagField::Private(creator, Some(target)))
}

/// Reads the group part of a Tag: the first and last group it covers, of which the odd ones
/// but 0001, 0003, 0005, 0007 and FFFF count (PS3.5 §7.8.1); `None` when it covers none of
/// them.
fn parse_groups(text: &str) -> Result<Option<(u16, u16)>, DicTagError> {
    let (low, high) = split_range(text);
    let low = hex4(low).ok_or(DicTagError::GroupNotHex)?;
    let high = match high {
        None if !Parity::Odd.admits(low) => return Err(DicTagError::EvenGroup),
        None => low,
        Some((parity, high)) => {
            let high = hex4(high).ok_or(DicTagError::GroupNotHex)?;
            if parity == Parity::Even {
                return Err(DicTagError::EvenGroupRange);
            }
            if high < low {
                return Err(DicTagError::GroupRangeReversed);
            }
            if low == high && !Parity::Odd.admits(low) {
                return Err(DicTagError::GroupRangeEmpty);
            }
            high
        }
    };
    // The odd groups that hold private data elements are 0009 to FFFD.
    let (first, last) = (low.max(0x0009), high.min(0xFFFD));
    let any = first <= last && (first < last || holds_private_elements(first));
    Ok(any.then_some((low, high)))
}

/// The element part of a Tag.
struct ElementPart {
    /// The block of elements of four digits; `None` for offsets of two.
    block: Option<u8>,
    /// The first and last offset it covers.
    offsets: (u8, u8),
    /// Which of them it covers.
    parity: Parity,
}

/// Reads the element part of a Tag.
fn parse_offsets(text: &str) -> Result<ElementPart, DicTagError> {
    let (low, high) = split_range(text);
    let (parity, high) = high.unwrap_or((Parity::Any, low));
    let (block, low, high) = match (low.len(), high.len()) {
        (2, 2) => {
            let offset = |text: &str| {
                text.bytes()
                    .all(|b| b.is_ascii_hexdigit())
                    .then(|| u8::from_str_radix(text, 16).ok())
                    .flatten()
                    .ok_or(DicTagError::ElementNotHex)
            };
            (None, offset(low)?, offset(high)?)
        }
        (4, 4) => {
            let low = hex4(low).ok_or(DicTagError::ElementNotHex)?;
            let high = hex4(high).ok_or(DicTagError::ElementNotHex)?;
            if low < 0x1000 || high < 0x1000 {
                return Err(DicTagError::ElementBelow1000);
            }
            let [low_block, low] = low.to_be_bytes();
            let [high_block, high] = high.to_be_bytes();
            if low_block != high_block {
                return Err(DicTagError::ElementRangeSpansBlocks);
            }
            (Some(low_block), low, high)
        }
        _ => return Err(DicTagError::ElementNotHex),
    };
    if high < low {
        return Err(DicTagError::ElementRangeReversed);
    }
    if !(low..=high).any(|offset| parity.admits(u16::from(offset))) {
        return Err(DicTagError::ElementRangeEmpty);
    }
    Ok(ElementPart {
        block,
        offsets: (low, high),
        parity,
    })
}

#[cfg(test)]
mod tests;
