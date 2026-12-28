//! `dcmkit dump` parity with DCMTK: both listings are reduced to the same normalized records and
//! compared record by record, text as stored (`Listing::undecoded` and `dcmdump`), and decoded
//! under the Specific Character Set (`Listing` and `dcmdump +U8`). The rules are documented in
//! `corpus/README.md`; each is here because the two tools print the same fact differently,
//! never to hide a disagreement about the file.

use std::path::Path;
use std::process::Command;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;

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
    let output = run(program, &["-q", "+L", "-Un"], file)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn run(program: &str, args: &[&str], file: &Path) -> Result<std::process::Output, String> {
    Command::new(program)
        .args(args)
        .arg(file)
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))
}

/// What `dcmdump +U8` made of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Converted {
    /// Its listing, every value the Specific Character Set governs converted to UTF-8.
    Listing(String),
    /// It would not convert the file, for the reason given: it then lists nothing.
    Refused(String),
}

/// Runs DCMTK's `dcmdump +U8` on `file`: as [`dcmtk_dump`], with every value the Specific
/// Character Set governs converted to UTF-8. Errors only (`-ll error`) rather than quiet, to tell
/// a refusal to convert from a failure to read.
pub fn dcmtk_dump_utf8(program: &str, file: &Path) -> Result<Converted, String> {
    let output = run(program, &["-ll", "error", "+L", "-Un", "+U8"], file)?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        Ok(Converted::Listing(
            String::from_utf8_lossy(&output.stdout).into_owned(),
        ))
    } else if let Some(reason) = refusal(&stderr) {
        Ok(Converted::Refused(reason.to_owned()))
    } else {
        Err(format!("{program} +U8 failed: {}", stderr.trim()))
    }
}

/// The reason in `dcmdump`'s refusal to convert a file it has read: the error line
/// `E: dcmdump: <reason>: converting file to UTF-8: <file>`.
fn refusal(stderr: &str) -> Option<&str> {
    stderr.lines().find_map(|line| {
        let message = line.strip_prefix("E: dcmdump: ")?;
        message
            .find(": converting file to UTF-8")
            .map(|end| &message[..end])
    })
}

/// A file `dcmdump +U8` refuses to convert, whose decoded listing is therefore not compared:
/// matched on DCMTK's reason, never on a file, and only where our listing decodes nothing
/// either, so that no text we decode goes unchecked (and, where the exemption says so, where
/// the text is ASCII, so that nothing was there to decode). Every run lists what it excused, and a
/// run over the whole corpus fails when one no longer excuses anything.
#[derive(Debug, PartialEq, Eq)]
pub struct Exemption {
    /// Short, for the summary.
    pub name: &'static str,
    /// How DCMTK's reason starts.
    dcmtk: &'static str,
    /// Why neither tool converts the file.
    pub reason: &'static str,
    /// Whether the file's text, as stored, must be ASCII as well: where our decoding nothing
    /// is right only if there is nothing to decode.
    ascii: bool,
}

/// A Specific Character Set DCMTK 3.7.0 does not convert from: a single `ISO 2022 IR 100`, which
/// PS3.5 §6.1.2.5.4 allows as an 8-bit code without code extensions and which we decode; a value
/// that is no defined term (`ISO IR 100`), which we do not decode either; or one in an element
/// of VR UN, whose bytes DCMTK takes for numbers. Only for a file whose text is all ASCII, the
/// same in any of these sets: a file with more, which we might decode wrongly or not at all where
/// we should, is not excused. So no corpus file exercises our decoding of a single
/// `ISO 2022 IR 100` against DCMTK: the one that declares it holds ASCII only.
pub const UNSUPPORTED_CHARACTER_SET: Exemption = Exemption {
    name: "unsupported character set",
    dcmtk: "Cannot select source character set",
    reason: "dcmdump +U8 does not convert from the file's Specific Character Set; the file's \
             text is ASCII, which the undecoded comparison has compared",
    ascii: true,
};

/// A value holds bytes its character set does not define; in the corpus, bytes above 0x7F where
/// the data set has no Specific Character Set, whose default repertoire is ISO-IR 6 (PS3.5
/// §6.1.2.2). DCMTK then converts no value of the file; we show such a value undecoded.
pub const UNDEFINED_BYTES: Exemption = Exemption {
    name: "bytes the character set does not define",
    dcmtk: "Cannot convert character encoding",
    reason: "a value holds bytes its character set does not define: dcmdump +U8 converts no \
             value of the file, and our listing shows that one undecoded",
    ascii: false,
};

/// How DCMTK's reason starts when it cannot open a conversion at all, as when its character set
/// tables are not where it looks: never exempt, since it then converts no file.
const NO_TABLES: &str = "Cannot open character encoding";

/// The exemptions of the decoded comparison.
pub const EXEMPTIONS: [&Exemption; 2] = [&UNSUPPORTED_CHARACTER_SET, &UNDEFINED_BYTES];

/// How the decoded listing compared with `dcmdump +U8`.
#[derive(Debug, PartialEq, Eq)]
pub enum Decoded {
    /// At parity.
    Parity,
    /// DCMTK refused to convert the file, as the exemption allows; its reason.
    Exempt(&'static Exemption, String),
    /// The first difference, or a refusal no exemption covers.
    Differs(String),
}

/// Compares our decoded listing, `ours` (and `undecoded`, the same file's undecoded listing), with
/// what `dcmdump +U8` made of the file.
pub fn compare_decoded(
    ours: &str,
    undecoded: &str,
    dcmtk: &Converted,
    corrections: Corrections,
) -> Decoded {
    match dcmtk {
        Converted::Listing(theirs) => match compare(ours, theirs, corrections, Text::Decoded) {
            Ok(()) => Decoded::Parity,
            Err(diff) => Decoded::Differs(diff),
        },
        Converted::Refused(reason) => {
            let exemption = EXEMPTIONS
                .into_iter()
                .find(|exemption| reason.starts_with(exemption.dcmtk));
            match exemption {
                Some(_) if ours != undecoded => Decoded::Differs(format!(
                    "dcmdump +U8 refuses to convert the file ({reason}), and our listing decodes \
                     text it then does not compare"
                )),
                Some(exemption) if exemption.ascii && !undecoded.is_ascii() => {
                    Decoded::Differs(format!(
                        "dcmdump +U8 refuses to convert the file ({reason}), whose text is not \
                         all ASCII: not excused as {}",
                        exemption.name
                    ))
                }
                Some(exemption) => Decoded::Exempt(exemption, reason.clone()),
                None => Decoded::Differs(format!(
                    "dcmdump +U8 refuses to convert the file, for a reason no exemption covers: \
                     {reason}{}",
                    if reason.starts_with(NO_TABLES) {
                        " (a DCMTK that reads its character set tables from files, as on Linux, \
                         needs DCMICONVPATH set to the directory holding its esdb/ and \
                         csmapper/, share/dcmtk-3.7.0)"
                    } else {
                        ""
                    }
                )),
            }
        }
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

/// How text is listed on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    /// As stored: `Listing::undecoded`, and `dcmdump` without conversion.
    Undecoded,
    /// Decoded under the Specific Character Set: `Listing`'s default, and `dcmdump +U8`.
    Decoded,
}

/// Compares the two listings. `Ok` on parity; otherwise the first difference, both sides.
pub fn compare(
    ours: &str,
    dcmtk: &str,
    corrections: Corrections,
    text: Text,
) -> Result<(), String> {
    let mut ours = records(ours, Dialect::Ours)?;
    let mut theirs = records(dcmtk, Dialect::Dcmtk)?;
    if text == Text::Decoded {
        // Rule: `dcmdump +U8` rewrites Specific Character Set as `ISO_IR 192`, the set it
        // converted to. The undecoded comparison has compared the value stored.
        ours.retain(|r| r.tag != tags::SPECIFIC_CHARACTER_SET);
        theirs.retain(|r| r.tag != tags::SPECIFIC_CHARACTER_SET);
    }
    for (i, pair) in ours.iter().zip(&theirs).enumerate() {
        if !equivalent(pair.0, pair.1, corrections, text) {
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

/// Whether the VR's text is in the data set's Specific Character Set (PS3.5 §6.1.2.3).
fn charset_sensitive(vr: &str) -> bool {
    let code: Option<[u8; 2]> = vr.as_bytes().try_into().ok();
    code.and_then(Vr::from_code)
        .is_some_and(Vr::uses_specific_character_set)
}

/// Equal, or differing only where the rules allow.
fn equivalent(ours: &Record, theirs: &Record, corrections: Corrections, text: Text) -> bool {
    if ours.path != theirs.path || ours.tag != theirs.tag {
        return false;
    }
    if ours.vr == theirs.vr {
        return same_body(&ours.vr, &ours.body, &theirs.body, corrections, text);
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
        && let Some(entry) = dcmkit::dictionary::get(ours.tag)
        && !entry.vrs.contains(&Vr::Lt)
        && entry.vrs.iter().any(|vr| vr.code() == ours.vr)
    {
        return same_shape(&ours.body, &theirs.body, corrections);
    }
    // Rule: an element the dictionary gives several VRs ("OB or OW") may resolve to either under
    // implicit VR: we take what PS3.5 Annex A.1 says, or the first. Not so "US or SS": where DCMTK
    // decides at all (XS above if not), both go by Pixel Representation, except where PS3.3 has a
    // rule of its own.
    if !both_go_by_pixel_representation(ours.tag)
        && let Some(entry) = dcmkit::dictionary::get(ours.tag)
    {
        let listed = |code: &str| entry.vrs.iter().any(|vr| vr.code() == code);
        if listed(&ours.vr) && listed(&theirs.vr) {
            return same_shape(&ours.body, &theirs.body, corrections);
        }
    }
    // Rule: a private element we read as UN under implicit VR, DCMTK may type from its private
    // dictionary. So with an element of the groups 0001, 0003, 0005, 0007 and FFFF, which DCMTK
    // takes for private and PS3.5 §7.1 does not: DCMTK reads (0003,0010) as a Private Creator,
    // LO, and one of undefined length as SQ. The value's length must still agree.
    if (ours.tag.is_private() || ours.tag.is_illegal_group()) && ours.vr == "UN" {
        return same_shape(&ours.body, &theirs.body, corrections);
    }
    false
}

/// Whether we and DCMTK give the element `tag` US or SS by the same rule, where DCMTK does: its
/// dictionary entry is `US or SS`, and it is none of the three attributes we decide by the rules
/// PS3.3 has for them (§C.11.2.1.1, §C.11.4.1, §C.7.6.16.2.11.1.2). DCMTK goes by a Pixel
/// Representation before the element in the same data set or item alone.
pub fn both_go_by_pixel_representation(tag: Tag) -> bool {
    let ruled = [
        tags::LUT_DESCRIPTOR,
        tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
        tags::REAL_WORLD_VALUE_LAST_VALUE_MAPPED,
    ];
    dcmkit::dictionary::get(tag).is_some_and(|entry| entry.vrs == [Vr::Us, Vr::Ss])
        && !ruled.contains(&tag)
}

/// Equal, allowing for DCMTK's corrections where `corrections` does.
fn same_body(vr: &str, ours: &Body, theirs: &Body, corrections: Corrections, text: Text) -> bool {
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
        ) => {
            // Rule: decoded, the text of a VR the Specific Character Set governs is compared
            // without its length: `dcmdump +U8` gives the length of the value it converted to
            // UTF-8, not of the value stored, which the undecoded comparison has compared.
            let converted = text == Text::Decoded && charset_sensitive(vr);
            (converted || same_length(*x, *y, corrections)) && same_text(vr, tx, ty, corrections)
        }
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
    use super::{
        Converted, Corrections, Decoded, Text, UNDEFINED_BYTES, UNSUPPORTED_CHARACTER_SET, compare,
        compare_decoded, refusal,
    };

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
    fn file() -> dcmkit::object::DicomFile<'static> {
        use dcmkit::core::Vr;
        use dcmkit::dictionary::{tags, uids};
        use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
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
        let listing = dcmkit::object::listing::Listing::file(&file()).to_string();
        assert_eq!(listing, OURS);
        compare(&listing, DCMTK, Corrections::None, Text::Undecoded).expect("parity");
    }

    #[test]
    fn equivalent_listings_are_at_parity() {
        compare(OURS, DCMTK, Corrections::None, Text::Undecoded).expect("parity");
    }

    #[test]
    fn a_difference_reports_both_sides() {
        let ours = OURS.replace("[1.2.3]", "[1.2.4]");
        let err = compare(&ours, DCMTK, Corrections::None, Text::Undecoded).unwrap_err();
        assert!(err.contains("[1.2.4]") && err.contains("[1.2.3]"), "{err}");

        let ours = OURS
            .replace("(2 items)", "(1 item)")
            .replace("  > item 1\n", "");
        assert!(compare(&ours, DCMTK, Corrections::None, Text::Undecoded).is_err());

        let ours = OURS.replace("6 bytes", "7 bytes");
        assert!(compare(&ours, DCMTK, Corrections::None, Text::Undecoded).is_err());
    }

    #[test]
    fn a_missing_element_is_reported() {
        let ours = OURS.replace(
            "(0028,0010) US Rows                         #2      <2 bytes>\n",
            "",
        );
        let err = compare(&ours, DCMTK, Corrections::None, Text::Undecoded).unwrap_err();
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
        compare(ours, dcmtk, Corrections::Allowed, Text::Undecoded).expect("normalized to parity");
        // The odd length and the spaced UID are DCMTK repairs: not excused in a good file.
        assert!(compare(ours, dcmtk, Corrections::None, Text::Undecoded).is_err());
        // Padding is one byte, never more.
        let dcmtk = dcmtk.replace("#   6, 3 Red", "#   8, 3 Red");
        assert!(compare(ours, &dcmtk, Corrections::Allowed, Text::Undecoded).is_err());
    }

    #[test]
    fn multi_vr_and_private_elements_follow_the_rules() {
        // (0028,1200) is "US or SS or OW": any resolution agrees if the length does.
        let ours = "# Data Set\n(0028,1200) US GrayLookupTableData          #2      <2 bytes>\n(0009,1001) UN <private>                    #4      <4 bytes>\n";
        let dcmtk = "# Dicom-Data-Set\n(0028,1200) SS -1                                      #   2, 1 GrayLookupTableData\n(0009,1001) SL 7                                       #   4, 1 PrivateThing\n";
        compare(ours, dcmtk, Corrections::None, Text::Undecoded).expect("tolerated");
        // But not a VR the dictionary does not list for the element.
        let dcmtk = dcmtk.replace("(0028,1200) SS", "(0028,1200) FL");
        assert!(compare(ours, &dcmtk, Corrections::Allowed, Text::Undecoded).is_err());
        // DCMTK takes the illegal group 0003 for a private one: (0003,0010) a Private Creator.
        let ours = "# Data Set\n(0003,0010) UN <illegal>                    #4      <4 bytes>\n";
        let dcmtk = "# Dicom-Data-Set\n(0003,0010) LO [ACME]                                   #   4, 1 PrivateCreator\n";
        compare(ours, dcmtk, Corrections::None, Text::Undecoded).expect("tolerated");
        // The length must still agree.
        let dcmtk = dcmtk.replace("#   4, 1", "#   6, 1");
        assert!(compare(ours, &dcmtk, Corrections::None, Text::Undecoded).is_err());
    }

    #[test]
    fn us_against_ss_is_a_difference_where_both_go_by_pixel_representation() {
        let same = |tag: &str, ours: &str, theirs: &str| {
            let ours = format!(
                "# Data Set\n({tag}) {ours} Name                         #2      <2 bytes>\n"
            );
            let theirs =
                format!("# Dicom-Data-Set\n({tag}) {theirs} 1                    #   2, 1 Name\n");
            compare(&ours, &theirs, Corrections::Allowed, Text::Undecoded).is_ok()
        };
        // Smallest Image Pixel Value, Pixel Padding Value, a palette's descriptor.
        for tag in ["0028,0106", "0028,0120", "0028,1101"] {
            for (ours, theirs) in [("US", "SS"), ("SS", "US")] {
                assert!(!same(tag, ours, theirs), "{tag}: {ours}, {theirs}");
                // Where DCMTK leaves it open, either is right.
                assert!(
                    same(tag, ours, "XS") && same(tag, ours, ours),
                    "{tag}: {ours}"
                );
            }
        }
        // LUT Descriptor, Real World Value First and Last Value Mapped: PS3.3 has other rules.
        for tag in ["0028,3002", "0040,9216", "0040,9211"] {
            assert!(same(tag, "US", "SS") && same(tag, "SS", "US"), "{tag}");
        }
    }

    /// DCMTK 3.7.0 `dcmdump -ll error +L -Un +U8` on a file in ISO_IR 100 whose item inherits the
    /// character set: Specific Character Set rewritten, the converted values' lengths in UTF-8.
    const DCMTK_UTF8: &str = "
# Dicom-File-Format

# Dicom-Meta-Information-Header
# Used TransferSyntax: Little Endian Explicit
(0002,0010) UI [1.2.840.10008.1.2.1]                    #  20, 1 TransferSyntaxUID

# Dicom-Data-Set
# Used TransferSyntax: Little Endian Explicit
(0008,0005) CS [ISO_IR 192]                             #  10, 1 SpecificCharacterSet
(0008,1032) SQ (Sequence with explicit length #=1)      #  22, 1 ProcedureCodeSequence
  (fffe,e000) na (Item with explicit length #=1)          #  14, 1 Item
    (0008,0104) LO [Röntge]                                #   8, 1 CodeMeaning
  (fffe,e00d) na (ItemDelimitationItem for re-encoding)   #   0, 0 ItemDelimitationItem
(fffe,e0dd) na (SequenceDelimitationItem for re-encod.) #   0, 0 SequenceDelimitationItem
(0010,0010) PN [Müller]                                #   8, 1 PatientName
";

    /// The file `DCMTK_UTF8` lists, as the library holds it.
    fn latin1_file() -> dcmkit::object::DicomFile<'static> {
        use dcmkit::core::Vr;
        use dcmkit::dictionary::{tags, uids};
        use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
        let mut meta = Dataset::new();
        let ts = format!("{}\0", uids::EXPLICIT_VR_LITTLE_ENDIAN);
        meta.insert(DataElement::bytes(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            ts.into_bytes(),
        ));
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            b"ISO_IR 100".to_vec(),
        ));
        let mut item = Dataset::new();
        item.insert(DataElement::bytes(
            tags::CODE_MEANING,
            Vr::Lo,
            b"R\xF6ntge".to_vec(),
        ));
        set.insert(DataElement::sequence(
            tags::PROCEDURE_CODE_SEQUENCE,
            vec![item],
        ));
        set.insert(DataElement::bytes(
            tags::PATIENT_NAME,
            Vr::Pn,
            b"M\xFCller".to_vec(),
        ));
        DicomFile::new(FileMeta::new(meta), set)
    }

    #[test]
    fn the_decoded_listing_is_compared_by_text_without_the_converted_length() {
        use dcmkit::object::listing::Listing;
        let file = latin1_file();
        let decoded = Listing::file(&file).to_string();
        compare(&decoded, DCMTK_UTF8, Corrections::None, Text::Decoded).expect("parity");
        // Undecoded, the text differs, and so do the lengths and the character set.
        let undecoded = Listing::file(&file).undecoded().to_string();
        assert!(compare(&undecoded, DCMTK_UTF8, Corrections::None, Text::Undecoded).is_err());
        assert!(compare(&undecoded, DCMTK_UTF8, Corrections::None, Text::Decoded).is_err());
        // Another character is a difference, at any depth.
        for (from, to) in [("Müller", "Muller"), ("Röntge", "Rœntge")] {
            let dcmtk = DCMTK_UTF8.replace(from, to);
            let err = compare(&decoded, &dcmtk, Corrections::None, Text::Decoded).unwrap_err();
            assert!(err.contains(from) && err.contains(to), "{err}");
        }
        // A length is still compared where the character set does not govern the text.
        let dcmtk = DCMTK_UTF8.replace("#  20, 1 TransferSyntaxUID", "#  22, 1 TransferSyntaxUID");
        assert!(compare(&decoded, &dcmtk, Corrections::None, Text::Decoded).is_err());
        // Specific Character Set is left to the undecoded comparison; an element missing is not.
        let dcmtk = DCMTK_UTF8.replace("[ISO_IR 192]", "[ISO_IR 100]");
        compare(&decoded, &dcmtk, Corrections::None, Text::Decoded).expect("parity");
        let dcmtk = DCMTK_UTF8.replace("(0010,0010) PN [Müller]", "(0010,0020) LO [Müller]");
        assert!(compare(&decoded, &dcmtk, Corrections::None, Text::Decoded).is_err());
    }

    #[test]
    fn a_refusal_to_convert_is_read_off_dcmdumps_error() {
        // DCMTK 3.7.0's stderr, `-ll error`, on two corpus files.
        let stderr = "E: dcmdump: Cannot convert character encoding: Illegal byte sequence: \
                      converting file to UTF-8: C:/corpus/66c9b6\n";
        assert_eq!(
            refusal(stderr),
            Some("Cannot convert character encoding: Illegal byte sequence")
        );
        let stderr = "W: DcmItem: Wrong VR for encapsulated PixelData (7fe0,0010)\nE: dcmdump: \
                      Cannot select source character set: SpecificCharacterSet (0008,0005) \
                      value 'ISO IR 100' not supported: converting file to UTF-8: x.dcm\n";
        assert_eq!(
            refusal(stderr),
            Some(
                "Cannot select source character set: SpecificCharacterSet (0008,0005) value \
                 'ISO IR 100' not supported"
            )
        );
        // A file it cannot read is no refusal to convert.
        let stderr = "E: dcmdump: Pixel data in top level dataset in compressed Transfer Syntax \
                      uses explicit length: reading file: x.dcm\n";
        assert_eq!(refusal(stderr), None);
    }

    #[test]
    fn a_refusal_is_exempt_only_where_we_decode_nothing_either() {
        let listing = "# Data Set\n(0010,4000) LT PatientComments              #6      [A \u{FFFD}\u{FFFD}]\n";
        let refused = |reason: &str| Converted::Refused(reason.to_owned());
        let bytes = refused("Cannot convert character encoding: Illegal byte sequence");
        assert_eq!(
            compare_decoded(listing, listing, &bytes, Corrections::None),
            Decoded::Exempt(
                &UNDEFINED_BYTES,
                "Cannot convert character encoding: Illegal byte sequence".to_owned()
            )
        );
        // A character set DCMTK does not convert from: excused only where the text is ASCII,
        // the same in any set. Text we fell back on, as here, might be ours to decode.
        let term = refused("Cannot select source character set: value 'ISO IR 100' not supported");
        let ascii = listing.replace("\u{FFFD}\u{FFFD}", "BC");
        assert!(matches!(
            compare_decoded(&ascii, &ascii, &term, Corrections::None),
            Decoded::Exempt(e, _) if *e == UNSUPPORTED_CHARACTER_SET
        ));
        let Decoded::Differs(diff) = compare_decoded(listing, listing, &term, Corrections::None)
        else {
            panic!("a fallback on text that is not ASCII is excused");
        };
        assert!(diff.contains("not all ASCII"), "{diff}");
        // Text we decode, which DCMTK then does not convert, is not excused.
        let decoded = listing.replace("\u{FFFD}\u{FFFD}", "éé");
        assert!(matches!(
            compare_decoded(&decoded, listing, &bytes, Corrections::None),
            Decoded::Differs(_)
        ));
        // A DCMTK that cannot find its tables converts nothing: a failure, with a hint.
        let tables = refused("Cannot open character encoding: Invalid argument");
        let Decoded::Differs(diff) = compare_decoded(&ascii, &ascii, &tables, Corrections::None)
        else {
            panic!("a DCMTK without its tables is excused");
        };
        assert!(diff.contains("DCMICONVPATH"), "{diff}");
        // Nor is a reason no exemption names.
        assert!(matches!(
            compare_decoded(
                listing,
                listing,
                &refused("Out of memory"),
                Corrections::None
            ),
            Decoded::Differs(_)
        ));
        // A listing it converts is compared.
        let theirs = Converted::Listing(
            "# Dicom-Data-Set\n(0010,4000) LT [A éé]  #   6, 1 PatientComments\n".to_owned(),
        );
        assert_eq!(
            compare_decoded(&decoded, listing, &theirs, Corrections::None),
            Decoded::Parity
        );
        assert!(matches!(
            compare_decoded(listing, listing, &theirs, Corrections::None),
            Decoded::Differs(_)
        ));
    }
}
