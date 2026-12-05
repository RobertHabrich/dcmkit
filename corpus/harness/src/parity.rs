//! `dcmkit dump` parity with DCMTK: both listings are reduced to the same normalized records and
//! compared record by record. The rules are documented in `corpus/README.md`; each is here
//! because the two tools print the same fact differently, never to hide a disagreement about
//! the file.

use std::path::Path;
use std::process::Command;

use dcmkit_core::{Tag, Vr};

/// One fact both listings state about an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Where it sits: `meta` or `data`, then `gggg,eeee[i]` per enclosing sequence item.
    pub path: String,
    pub tag: Tag,
    pub vr: String,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// A value: its length as stored, and its text if the VR is textual.
    Value { length: usize, text: Option<String> },
    /// A sequence (SQ, or UN holding items): how many items.
    Sequence { items: usize },
    /// Encapsulated Pixel Data (PS3.5 Annex A.4).
    Fragments {
        count: usize,
        bytes: usize,
        offsets: usize,
    },
}

impl std::fmt::Display for Record {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} {} ", self.path, self.tag, self.vr)?;
        match &self.body {
            Body::Value { length, text: None } => write!(f, "len={length}"),
            Body::Value {
                length,
                text: Some(text),
            } => write!(f, "len={length} [{text}]"),
            Body::Sequence { items } => write!(f, "items={items}"),
            Body::Fragments {
                count,
                bytes,
                offsets,
            } => write!(f, "fragments={count} bytes={bytes} offsets={offsets}"),
        }
    }
}

/// Runs DCMTK's `dcmdump` on `file`. `program` is the executable, `dcmdump` unless overridden.
///
/// `-q` quiet; `+L` long values in full, so text is never truncated; `-Un` UID numbers rather
/// than names.
pub fn dcmtk_dump(program: &str, file: &Path) -> Result<String, String> {
    let output = Command::new(program)
        .args(["-q", "+L", "-Un"])
        .arg(file)
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// How much of DCMTK's input correction to allow for. Two rules exist only because DCMTK
/// repairs non-conformant data as it loads it (odd lengths, spaces inside UIDs); they apply to
/// files classed bad, so that a good file relying on them is reported rather than excused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corrections {
    /// Good files: DCMTK should have had nothing to correct.
    None,
    /// Bad files: allow for DCMTK's repairs.
    Allowed,
}

/// Compares the two listings. `Ok` on parity; otherwise the first difference, both sides.
pub fn compare(ours: &str, dcmtk: &str, corrections: Corrections) -> Result<(), String> {
    let ours = records(ours, Dialect::Ours)?;
    let theirs = records(dcmtk, Dialect::Dcmtk)?;
    for (i, pair) in ours.iter().zip(&theirs).enumerate() {
        if !equivalent(pair.0, pair.1, corrections) {
            return Err(format!(
                "record {i}:\n      ours:  {}\n      dcmtk: {}",
                pair.0, pair.1
            ));
        }
    }
    match ours.len().cmp(&theirs.len()) {
        std::cmp::Ordering::Equal => Ok(()),
        std::cmp::Ordering::Less => Err(format!(
            "record {}: only dcmtk lists\n      dcmtk: {}",
            ours.len(),
            theirs[ours.len()]
        )),
        std::cmp::Ordering::Greater => Err(format!(
            "record {}: only ours lists\n      ours:  {}",
            theirs.len(),
            ours[theirs.len()]
        )),
    }
}

/// Equal, or differing only where the rules allow.
fn equivalent(ours: &Record, theirs: &Record, corrections: Corrections) -> bool {
    if ours.path != theirs.path || ours.tag != theirs.tag {
        return false;
    }
    if ours.vr == theirs.vr {
        return same_body(&ours.vr, &ours.body, &theirs.body, corrections);
    }
    // Rule: DCMTK prints its internal VRs where it cannot resolve an ambiguous one: XS for
    // "US or SS", OX for "OB or OW", ?? when it has no VR at all (we read UN), and UP, its
    // "unsigned pointer", for the UL offsets of a Media Storage Directory (PS3.3 F.3).
    let placeholder: &[&str] = match theirs.vr.as_str() {
        "XS" => &["US", "SS"],
        "OX" => &["OB", "OW"],
        "??" => &["UN"],
        "UP" => &["UL"],
        _ => &[],
    };
    if placeholder.contains(&ours.vr.as_str()) {
        return same_shape(&ours.body, &theirs.body, corrections);
    }
    // Rule: DCMTK's internal "US, SS or OW" for LUT Data prints as LT. Only where the
    // dictionary does not list LT for the element, so a real LT is never matched this way.
    if theirs.vr == "LT"
        && let Some(entry) = dcmkit_dictionary::get(ours.tag)
        && !entry.vrs.contains(&Vr::Lt)
        && entry.vrs.iter().any(|vr| vr.code() == ours.vr)
    {
        return same_shape(&ours.body, &theirs.body, corrections);
    }
    // Rule: an element the dictionary gives several VRs ("US or SS", "OB or OW") may resolve to
    // either under implicit VR; DCMTK decides from other elements, we take the first.
    if let Some(entry) = dcmkit_dictionary::get(ours.tag) {
        let listed = |code: &str| entry.vrs.iter().any(|vr| vr.code() == code);
        if listed(&ours.vr) && listed(&theirs.vr) {
            return same_shape(&ours.body, &theirs.body, corrections);
        }
    }
    // Rule: a private element we read as UN under implicit VR, DCMTK may type from its private
    // dictionary. The value's length must still agree.
    if ours.tag.is_private() && ours.vr == "UN" {
        return same_shape(&ours.body, &theirs.body, corrections);
    }
    false
}

/// Equal, allowing for DCMTK's corrections where `corrections` does.
fn same_body(vr: &str, ours: &Body, theirs: &Body, corrections: Corrections) -> bool {
    match (ours, theirs) {
        (
            Body::Value {
                length: x,
                text: tx,
            },
            Body::Value {
                length: y,
                text: ty,
            },
        ) => same_length(*x, *y, corrections) && same_text(vr, tx, ty, corrections),
        _ => same_shape(ours, theirs, corrections),
    }
}

/// Rule: DCMTK's input correction removes spaces from inside a UID. Spaces are not UID
/// characters (PS3.5 §9.1), so only a bad file may need this.
fn same_text(
    vr: &str,
    ours: &Option<String>,
    theirs: &Option<String>,
    corrections: Corrections,
) -> bool {
    ours == theirs
        || (corrections == Corrections::Allowed
            && vr == "UI"
            && ours.as_deref().map(|t| t.replace(' ', "")) == theirs.as_deref().map(str::to_owned))
}

/// The same value length, item count or fragments, ignoring text (whose presence depends on the
/// VR).
fn same_shape(ours: &Body, theirs: &Body, corrections: Corrections) -> bool {
    match (ours, theirs) {
        (Body::Value { length: x, .. }, Body::Value { length: y, .. }) => {
            same_length(*x, *y, corrections)
        }
        // Rule: DCMTK pads each odd-length fragment by one byte on load, so its total can exceed
        // ours by at most the number of fragments.
        (
            Body::Fragments {
                count: c1,
                bytes: b1,
                offsets: o1,
            },
            Body::Fragments {
                count: c2,
                bytes: b2,
                offsets: o2,
            },
        ) => {
            c1 == c2
                && o1 == o2
                && (b1 == b2 || (corrections == Corrections::Allowed && b2 > b1 && b2 - b1 <= *c1))
        }
        _ => ours == theirs,
    }
}

/// Rule: DCMTK pads an odd-length value by one byte when it loads it (its automatic input
/// correction), so its length is ours rounded up to even. Odd lengths are non-conformant
/// (PS3.5 §7.1.1), so only a bad file may need this.
fn same_length(ours: usize, theirs: usize, corrections: Corrections) -> bool {
    ours == theirs || (corrections == Corrections::Allowed && ours % 2 == 1 && theirs == ours + 1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialect {
    Ours,
    Dcmtk,
}

/// An open sequence while reading a listing.
struct Frame {
    indent: usize,
    /// The path of the sequence's items, without the item index.
    prefix: String,
    item: Option<usize>,
    /// For encapsulated Pixel Data in DCMTK's listing: the record to fill in, and the item
    /// lengths seen (the first is the offset table).
    pixels: Option<(usize, Vec<usize>)>,
}

fn records(listing: &str, dialect: Dialect) -> Result<Vec<Record>, String> {
    let mut out: Vec<Record> = Vec::new();
    let mut frames: Vec<Frame> = Vec::new();
    let mut section = None;

    for (number, line) in logical_lines(listing, dialect) {
        let line = line.as_str();
        let context = |message: &str| format!("{dialect:?} line {number}: {message}: {line}");
        if let Some(comment) = line.trim_start().strip_prefix('#') {
            let comment = comment.trim();
            let next = match comment {
                "File Meta Information" | "Dicom-Meta-Information-Header" => Some("meta"),
                "Data Set" | "Dicom-Data-Set" => Some("data"),
                _ => None,
            };
            if next.is_some() {
                close_all(&mut frames, &mut out);
                section = next;
            }
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let text = line.trim_start();
        // Our fragment list beneath encapsulated Pixel Data: its line already summarizes it.
        if dialect == Dialect::Ours
            && (text.starts_with("> offset table ") || text.starts_with("> fragment "))
        {
            continue;
        }
        let Some(section) = section else {
            return Err(context("element before any section header"));
        };

        // Close the frames this line is not inside of.
        while frames.last().is_some_and(|f| indent <= f.indent) {
            let frame = frames.pop().expect("checked non-empty");
            close(frame, &mut out);
        }

        // Our item marker: `> item N`.
        if let Some(index) = text.strip_prefix("> item ") {
            let frame = frames
                .last_mut()
                .ok_or_else(|| context("item outside a sequence"))?;
            frame.item = Some(index.trim().parse().map_err(|_| context("item index"))?);
            continue;
        }

        let line = parse_line(text, dialect).ok_or_else(|| context("unrecognized line"))?;
        let path = match frames.last() {
            None => section.to_owned(),
            Some(frame) => match frame.item {
                Some(i) => format!("{}[{i}]", frame.prefix),
                None => frame.prefix.clone(),
            },
        };

        // DCMTK's structure lines: items and delimiters.
        if line.tag.group == 0xFFFE {
            if dialect == Dialect::Dcmtk
                && line.tag.element == 0xE000
                && let Some(frame) = frames.last_mut()
            {
                match &mut frame.pixels {
                    Some((_, lengths)) => lengths.push(line.length.unwrap_or(0)),
                    None => frame.item = Some(frame.item.map_or(0, |i| i + 1)),
                }
            }
            continue;
        }

        match line.kind {
            Kind::Value => {
                let text = is_textual(&line.vr).then(|| normalize_text(&line.value));
                out.push(Record {
                    path,
                    tag: line.tag,
                    vr: line.vr,
                    body: Body::Value {
                        length: line
                            .length
                            .ok_or_else(|| context("value without a length"))?,
                        text,
                    },
                });
            }
            Kind::Sequence { items } => {
                let prefix = format!("{path}/{}", tag_key(line.tag));
                out.push(Record {
                    path,
                    tag: line.tag,
                    vr: line.vr,
                    body: Body::Sequence { items },
                });
                frames.push(Frame {
                    indent,
                    prefix,
                    item: None,
                    pixels: None,
                });
            }
            Kind::Fragments(body) => out.push(Record {
                path,
                tag: line.tag,
                vr: line.vr,
                body,
            }),
            Kind::PixelSequence => {
                out.push(Record {
                    path: path.clone(),
                    tag: line.tag,
                    vr: line.vr,
                    body: Body::Fragments {
                        count: 0,
                        bytes: 0,
                        offsets: 0,
                    },
                });
                frames.push(Frame {
                    indent,
                    prefix: path,
                    item: None,
                    pixels: Some((out.len() - 1, Vec::new())),
                });
            }
        }
    }
    close_all(&mut frames, &mut out);

    // Rule: our listing does not show (0002,0000); DCMTK's does. The group length is a
    // property of the encoding, which read_file consumes.
    out.retain(|r| !(r.path == "meta" && r.tag.element == 0x0000));
    Ok(out)
}

/// The listing's lines, numbered from 1, with a text value that spans several lines — both tools
/// print embedded CR/LF as they are — joined back into one.
fn logical_lines(listing: &str, dialect: Dialect) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut open = false;
    for (index, line) in listing.lines().enumerate() {
        if open {
            let joined = &mut out.last_mut().expect("an open value has a first line").1;
            joined.push('\n');
            joined.push_str(line);
            open = !closes(joined, dialect);
        } else {
            out.push((index + 1, line.to_owned()));
            open = opens(line, dialect) && !closes(line, dialect);
        }
    }
    out
}

/// Whether an element line starts a bracketed text value: `(gggg,eeee) VR [` for DCMTK, and
/// `(gggg,eeee) VR Keyword #len [` for ours.
fn opens(line: &str, dialect: Dialect) -> bool {
    let line = line.trim_start();
    let Some(rest) = line.get(15..).filter(|_| line.starts_with('(')) else {
        return false;
    };
    match dialect {
        Dialect::Dcmtk => rest.starts_with('['),
        Dialect::Ours => rest
            .split_once(' ')
            .and_then(|(_keyword, r)| r.trim_start().strip_prefix('#'))
            .and_then(|r| r.split_once(' '))
            .is_some_and(|(_, value)| value.trim_start().starts_with('[')),
    }
}

/// Whether the (joined) line holds the end of its value: our listing closes it with `]` at the
/// end of the line, DCMTK's with the `# length, vm Keyword` comment after the `]`.
fn closes(line: &str, dialect: Dialect) -> bool {
    match dialect {
        Dialect::Ours => line.ends_with(']'),
        Dialect::Dcmtk => line.rfind('#').is_some_and(|hash| {
            let comment = line[hash + 1..].trim_start();
            let length = comment.split(',').next().unwrap_or("");
            (length == "u/l" || length.parse::<usize>().is_ok())
                && line[..hash].trim_end().ends_with(']')
        }),
    }
}

fn close_all(frames: &mut Vec<Frame>, out: &mut [Record]) {
    while let Some(frame) = frames.pop() {
        close(frame, out);
    }
}

/// Fills in the fragment summary of DCMTK encapsulated Pixel Data when its listing ends.
fn close(frame: Frame, out: &mut [Record]) {
    if let Some((index, lengths)) = frame.pixels {
        let (table, fragments) = lengths.split_first().map_or((0, &[][..]), |(t, f)| (*t, f));
        out[index].body = Body::Fragments {
            count: fragments.len(),
            bytes: fragments.iter().sum(),
            offsets: table / 4,
        };
    }
}

fn tag_key(tag: Tag) -> String {
    format!("{:04x},{:04x}", tag.group, tag.element)
}

struct Line {
    tag: Tag,
    vr: String,
    value: String,
    length: Option<usize>,
    kind: Kind,
}

enum Kind {
    Value,
    Sequence { items: usize },
    Fragments(Body),
    PixelSequence,
}

/// `(gggg,eeee) VR rest`, the shape both tools share.
fn parse_line(text: &str, dialect: Dialect) -> Option<Line> {
    let tag = parse_tag(text.get(..11)?)?;
    let rest = text.get(12..)?;
    let (vr, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let vr = vr.to_ascii_uppercase();
    match dialect {
        Dialect::Ours => parse_ours(tag, vr, rest),
        Dialect::Dcmtk => parse_dcmtk(tag, vr, rest),
    }
}

fn parse_tag(text: &str) -> Option<Tag> {
    let inner = text.strip_prefix('(')?.strip_suffix(')')?;
    let (group, element) = inner.split_once(',')?;
    Some(Tag::new(
        u16::from_str_radix(group, 16).ok()?,
        u16::from_str_radix(element, 16).ok()?,
    ))
}

/// Ours: a one-word keyword column, then `#len  [text]` or `#len  <n bytes>`; `(N items)`;
/// `(encapsulated: …)`. The keyword is not compared: DCMTK's dictionary is of another edition,
/// and names private tags from its private dictionary.
fn parse_ours(tag: Tag, vr: String, rest: &str) -> Option<Line> {
    let (_keyword, rest) = rest.split_once(' ')?;
    let rest = rest.trim_start();
    if let Some(counts) = rest.strip_prefix('(') {
        let counts = counts.strip_suffix(')')?;
        if let Some(summary) = counts.strip_prefix("encapsulated: ") {
            // "2 fragments, 10 bytes, offset table with 2 entries"
            let numbers: Vec<usize> = summary
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|n| n.parse().ok())
                .collect();
            let [count, bytes, offsets] = numbers[..] else {
                return None;
            };
            return Some(Line {
                tag,
                vr,
                value: String::new(),
                length: None,
                kind: Kind::Fragments(Body::Fragments {
                    count,
                    bytes,
                    offsets,
                }),
            });
        }
        let items = counts.split(' ').next()?.parse().ok()?;
        return Some(Line {
            tag,
            vr,
            value: String::new(),
            length: None,
            kind: Kind::Sequence { items },
        });
    }
    let rest = rest.strip_prefix('#')?;
    let (length, value) = rest.split_once(' ').unwrap_or((rest, ""));
    let value = value.trim_start();
    let value = value
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or("");
    Some(Line {
        tag,
        vr,
        value: value.to_owned(),
        length: Some(length.parse().ok()?),
        kind: Kind::Value,
    })
}

/// DCMTK: `value  # length, vm Keyword`, where value is `[text]`, `(no value available)`,
/// numbers, or a structure marker such as `(Sequence with explicit length #=2)`.
fn parse_dcmtk(tag: Tag, vr: String, rest: &str) -> Option<Line> {
    let hash = rest.rfind('#')?;
    let (value, comment) = (rest[..hash].trim_end(), &rest[hash + 1..]);
    let length_field = comment.trim_start().split(',').next()?.trim();
    let length = length_field.parse().ok();

    if let Some(marker) = value.strip_prefix('(').and_then(|v| v.strip_suffix(')')) {
        let count = || -> Option<usize> { marker.rsplit("#=").next()?.parse().ok() };
        if marker.starts_with("Sequence with") {
            return Some(Line {
                tag,
                vr,
                value: String::new(),
                length,
                kind: Kind::Sequence { items: count()? },
            });
        }
        if marker.starts_with("PixelSequence") {
            return Some(Line {
                tag,
                vr,
                value: String::new(),
                length,
                kind: Kind::PixelSequence,
            });
        }
    }
    let text = if value == "(no value available)" {
        ""
    } else {
        value
            .strip_prefix('[')
            .and_then(|v| v.strip_suffix(']'))
            .unwrap_or(value)
    };
    // Items and delimiters carry their lengths too; a "u/l" (undefined) length has none.
    Some(Line {
        tag,
        vr,
        value: text.to_owned(),
        length,
        kind: Kind::Value,
    })
}

/// Rule: text is compared without trailing padding (spaces, NULs), which the tools trim
/// differently, and without CRs, which only one of them passes through.
fn normalize_text(text: &str) -> String {
    text.trim_end_matches([' ', '\0']).replace('\r', "")
}

/// The VRs whose values both listings print as text; the rest are compared by length.
fn is_textual(vr: &str) -> bool {
    let code: Option<[u8; 2]> = vr.as_bytes().try_into().ok();
    code.and_then(Vr::from_code).is_some_and(|vr| {
        matches!(
            vr,
            Vr::Ae
                | Vr::As
                | Vr::Cs
                | Vr::Da
                | Vr::Ds
                | Vr::Dt
                | Vr::Is
                | Vr::Lo
                | Vr::Lt
                | Vr::Pn
                | Vr::Sh
                | Vr::St
                | Vr::Tm
                | Vr::Uc
                | Vr::Ui
                | Vr::Ur
                | Vr::Ut
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{Corrections, compare};

    /// The shape of DCMTK 3.6 `dcmdump -q +L -Un` output.
    const DCMTK: &str = "
# Dicom-File-Format

# Dicom-Meta-Information-Header
# Used TransferSyntax: Little Endian Explicit
(0002,0000) UL 84                                       #   4, 1 FileMetaInformationGroupLength
(0002,0010) UI 1.2.840.10008.1.2.1                      #  20, 1 TransferSyntaxUID

# Dicom-Data-Set
# Used TransferSyntax: Little Endian Explicit
(0008,0005) CS [ISO_IR 100]                             #  10, 1 SpecificCharacterSet
(0008,1140) SQ (Sequence with undefined length #=2)     # u/l, 1 ReferencedImageSequence
  (fffe,e000) na (Item with undefined length #=1)         # u/l, 1 Item
    (0008,1155) UI 1.2.3                                    #   6, 1 ReferencedSOPInstanceUID
  (fffe,e00d) na (ItemDelimitationItem)                   #   0, 0 ItemDelimitationItem
  (fffe,e000) na (Item with explicit length #=0)          #   0, 1 Item
  (fffe,e00d) na (ItemDelimitationItem for re-encoding)   #   0, 0 ItemDelimitationItem
(fffe,e0dd) na (SequenceDelimitationItem)               #   0, 0 SequenceDelimitationItem
(0010,0010) PN (no value available)                     #   0, 0 PatientName
(0028,0010) US 512                                      #   2, 1 Rows
(7fe0,0010) OB (PixelSequence #=3)                      # u/l, 1 PixelData
  (fffe,e000) pi 00\\00\\00\\00\\0e\\00\\00\\00             #   8, 1 Item
  (fffe,e000) pi ff\\d8\\ff\\e0                             #   4, 1 Item
  (fffe,e000) pi ff\\d9                                   #   2, 1 Item
(fffe,e0dd) na (SequenceDelimitationItem)               #   0, 0 SequenceDelimitationItem
";

    /// The same file in our listing.
    const OURS: &str = "# File Meta Information
(0002,0010) UI TransferSyntaxUID            #20     [1.2.840.10008.1.2.1]
# Data Set
(0008,0005) CS SpecificCharacterSet         #10     [ISO_IR 100]
(0008,1140) SQ ReferencedImageSequence      (2 items)
  > item 0
    (0008,1155) UI ReferencedSOPInstanceUID     #6      [1.2.3]
  > item 1
(0010,0010) PN PatientName                  #0      []
(0028,0010) US Rows                         #2      <2 bytes>
(7FE0,0010) OB PixelData                    (encapsulated: 2 fragments, 6 bytes, offset table with 2 entries)
  > offset table #8 [0\\14]
  > fragment 0 #4
  > fragment 1 #2
";

    /// The file both listings above describe, as the library holds it.
    fn file() -> dcmkit_object::DicomFile<'static> {
        use dcmkit_core::Vr;
        use dcmkit_dictionary::{tags, uids};
        use dcmkit_object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
        let mut meta = Dataset::new();
        let ts = format!("{}\0", uids::EXPLICIT_VR_LITTLE_ENDIAN);
        meta.insert(DataElement::bytes(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            ts.into_bytes(),
        ));
        let mut item = Dataset::new();
        item.insert(DataElement::bytes(
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3\0".to_vec(),
        ));
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            b"ISO_IR 100".to_vec(),
        ));
        set.insert(DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![item, Dataset::new()],
        ));
        set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, Vec::new()));
        set.insert(DataElement::bytes(
            tags::ROWS,
            Vr::Us,
            512_u16.to_le_bytes().to_vec(),
        ));
        set.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(
                vec![0, 14],
                vec![vec![0xFF, 0xD8, 0xFF, 0xE0], vec![0xFF, 0xD9]],
            ),
        ));
        DicomFile::new(FileMeta::new(meta), set)
    }

    #[test]
    fn the_listing_dcmkit_dump_prints_is_the_one_parsed_here() {
        // The dialect parsed as ours is `dcmkit dump`'s own: a change to its listing fails here
        // first.
        let listing = dcmkit_object::listing::Listing::file(&file()).to_string();
        assert_eq!(listing, OURS);
        compare(&listing, DCMTK, Corrections::None).expect("parity");
    }

    #[test]
    fn equivalent_listings_are_at_parity() {
        compare(OURS, DCMTK, Corrections::None).expect("parity");
    }

    #[test]
    fn a_difference_reports_both_sides() {
        let ours = OURS.replace("[1.2.3]", "[1.2.4]");
        let err = compare(&ours, DCMTK, Corrections::None).unwrap_err();
        assert!(err.contains("[1.2.4]") && err.contains("[1.2.3]"), "{err}");

        let ours = OURS
            .replace("(2 items)", "(1 item)")
            .replace("  > item 1\n", "");
        assert!(compare(&ours, DCMTK, Corrections::None).is_err());

        let ours = OURS.replace("6 bytes", "7 bytes");
        assert!(compare(&ours, DCMTK, Corrections::None).is_err());
    }

    #[test]
    fn a_missing_element_is_reported() {
        let ours = OURS.replace(
            "(0028,0010) US Rows                         #2      <2 bytes>\n",
            "",
        );
        let err = compare(&ours, DCMTK, Corrections::None).unwrap_err();
        assert!(
            err.contains("(0028,0010)") || err.contains("(7FE0,0010)"),
            "{err}"
        );
    }

    #[test]
    fn multi_line_values_dicomdir_comments_and_dcmtk_corrections_are_normalized() {
        let ours = "# Data Set
(0004,1220) SQ DirectoryRecordSequence      (1 item)
  > item 0
    (0008,0081) ST InstitutionAddress           #11     [Line\r
Two
]
    (0008,0018) UI SOPInstanceUID               #7      [1.2 3.4]
    (0028,1101) US RedPaletteColorLookupTableDescriptor #5      <5 bytes>
";
        let dcmtk = "# Dicom-Data-Set
(0004,1220) SQ (Sequence with explicit length #=1)      #  40, 1 DirectoryRecordSequence
  #  offset=$390
  (fffe,e000) na (Item with explicit length #=3)          #  32, 1 Item
    (0008,0081) ST [Line
Two
]                             #  11, 1 InstitutionAddress
    (0008,0018) UI [1.23.4]                             #   8, 1 SOPInstanceUID
    (0028,1101) XS 1\\2\\3                               #   6, 3 RedPaletteColorLookupTableDescriptor
  (fffe,e00d) na (ItemDelimitationItem for re-encoding)   #   0, 0 ItemDelimitationItem
(fffe,e0dd) na (SequenceDelimitationItem for re-encod.) #   0, 0 SequenceDelimitationItem
";
        compare(ours, dcmtk, Corrections::Allowed).expect("normalized to parity");
        // The odd length and the spaced UID are DCMTK repairs: not excused in a good file.
        assert!(compare(ours, dcmtk, Corrections::None).is_err());
        // Padding is one byte, never more.
        let dcmtk = dcmtk.replace("#   6, 3 Red", "#   8, 3 Red");
        assert!(compare(ours, &dcmtk, Corrections::Allowed).is_err());
    }

    #[test]
    fn multi_vr_and_private_elements_follow_the_rules() {
        // (0028,0106) is "US or SS": either resolution agrees if the length does.
        let ours = "# Data Set\n(0028,0106) US SmallestImagePixelValue      #2      <2 bytes>\n(0009,1001) UN <private>                    #4      <4 bytes>\n";
        let dcmtk = "# Dicom-Data-Set\n(0028,0106) SS -1                                      #   2, 1 SmallestImagePixelValue\n(0009,1001) SL 7                                       #   4, 1 PrivateThing\n";
        compare(ours, dcmtk, Corrections::None).expect("tolerated");
        // But not a VR the dictionary does not list for the element.
        let dcmtk = dcmtk.replace("(0028,0106) SS", "(0028,0106) FL");
        assert!(compare(ours, &dcmtk, Corrections::Allowed).is_err());
    }
}
