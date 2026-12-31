//! Parity of the value-format, enumerated-value and VR/VM findings with dciodvfy (#291, #974),
//! the validator of David Clunie's dicom3tools (`--dciodvfy`).
//!
//! Every file the recovering read takes, read as `validate` reads it, is validated in process and
//! given to `dciodvfy -new`. These kinds of finding are compared, element by element:
//! - value formats: our V0301–V0304 of severity warning or error (V0305, information, is not)
//!   against dciodvfy's `Value invalid for this VR` and `Value dubious for this VR`;
//! - Enumerated Values and Defined Terms: our V0401 to V0404 against its `Unrecognized
//!   enumerated value` and `Unrecognized defined term`;
//! - VRs: our V0201, and V0205 where it is about the VR, against its `Explicit value
//!   representation doesn't match data dictionary`;
//! - value multiplicities: our V0202, and V0205 where it is about the VM, against its `Bad
//!   attribute Value Multiplicity = … Required by Dictionary`;
//! - value lengths: our V0203 against its `Value length does not match value representation`;
//! - the VR of Pixel Data: our V0208 on Pixel Data (7FE0,0010) against its `Value Representation
//!   for encapsulated compressed PixelData is not Other Byte` and `Invalid Value Representation -
//!   VR = OB, … Bits Allocated = 16 exceeds 8`;
//! - the form of Pixel Data: our V0210 on Pixel Data against its `Specification of fixed value
//!   length for PixelData element in top level Dataset is illegal in encapsulated transfer
//!   syntax`, which it also prints for a value of length zero.
//!
//! Of the rules V0201 to V0210, each was tried on the corpus and on files made for the purpose
//! (what dciodvfy prints is the only thing known of it):
//! - V0201, V0202, V0203, V0205: compared. dciodvfy checks the VM of an attribute only as part of
//!   a module of the IOD (the lines say `Module=`) and prints `Attribute is not present in
//!   standard DICOM IOD` for any other (or checks none where it finds no IOD), so a V0202 of ours
//!   on an attribute outside the IOD's modules is a disagreement that no corpus file shows and no
//!   exemption covers: it fails the file until it is judged (PS3.6 gives the VM of every data
//!   element, PS3.5 §6.4, so the finding is ours to keep, and an exemption would belong then).
//! - V0208: compared on Pixel Data only. It prints the VR of Waveform Data (5400,1010) only for
//!   OB where Waveform Bits Allocated is above 8, not for OW where it is 8; and none of the VRs
//!   that Pixel Representation selects (Pixel Padding Value, Range Limit, the LUT Descriptor and
//!   the others the rule lists), which it takes as "US or SS" either way.
//! - V0210: compared on Pixel Data only; it prints nothing of Float Pixel Data and Double Float
//!   Pixel Data in an encapsulated transfer syntax.
//! - V0204 (information, and dciodvfy has no message for a known tag encoded as UN), V0206 and
//!   V0207 (the Private Data Element Characteristics Sequence: it reads (0008,0300) as any
//!   sequence, with no check of its definitions or of the item counts of the private sequences
//!   they describe) and V0209 (needs a private dictionary the caller gives, which the harness does
//!   not): not compared.
//!
//! A finding is keyed by its kind and the path of the element it is about: tags and item indices
//! from zero, an element of group 0002 at the top level being one of the File Meta Information.
//! dciodvfy numbers items from one and puts the number of the value after the last tag, which
//! the key drops; the lines it prints for one key, one per bad character and often twice, are one
//! finding. Severity is not compared: dciodvfy calls an error what this validator's policy calls
//! a warning (the ACR-NEMA forms, NULL padding).
//!
//! A finding of one side only is a disagreement, which fails the file unless an [`Exemption`]
//! explains it. The exemptions are matched mechanically, on the message, the attribute, the
//! IOD, the value and what each side read, never on a file, so that a new corpus file is
//! classified as well; they are of three kinds (`corpus/README.md`):
//! - not seen: one side never saw the element (dciodvfy crashed or stopped reading, or found no
//!   IOD; our read stopped; we hold the element as UN);
//! - dciodvfy only: a rule of dciodvfy that PS3 2026e does not make, or one dciodvfy cannot apply
//!   to what it reads, each with the clause that shows it;
//! - tracked gaps of this validator, each with its issue.
//!
//! Every run counts the agreements and what each exemption excused; a run over the whole corpus
//! fails on an exemption that excused nothing, so that fixing a gap removes its exemption.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Cursor;
use std::path::Path;
use std::process::Command;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, DicomFile, Value};
use dcmkit::parser::{ErrorCode, read_file_recovering_from};
use dcmkit::validate::{
    Finding, Part, PathStep, Report, Rule, Severity, TagPath, validate, validate_file,
};

use crate::interop;

/// dciodvfy: `$DCIODVFY`, else `dciodvfy` on the PATH; `None`, said on stderr, when it does not
/// start.
pub fn program() -> Option<String> {
    let program = std::env::var("DCIODVFY").map_or_else(
        |_| "dciodvfy".to_owned(),
        |path| interop::absolute_program(&path),
    );
    // Without a file it reads its input, closed here, and fails; but it starts.
    if Command::new(&program).output().is_ok() {
        Some(program)
    } else {
        eprintln!(
            "dciodvfy: {program} does not start, so the comparison with it (--dciodvfy) is \
             skipped: set DCIODVFY or put dciodvfy on the PATH (corpus/README.md)"
        );
        None
    }
}

/// Which kind of finding: a value format, an enumerated value, or one of the V02xx rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Our V0301–V0304; dciodvfy's `Value invalid for this VR` and `Value dubious for this VR`.
    Value,
    /// Our V0401–V0404; dciodvfy's `Unrecognized enumerated value` and `Unrecognized defined
    /// term`.
    Enumerated,
    /// Our V0201 and the VR half of V0205; dciodvfy's `Explicit value representation doesn't
    /// match data dictionary`.
    Vr,
    /// Our V0202 and the VM half of V0205; dciodvfy's `Bad attribute Value Multiplicity = …
    /// Required by Dictionary`.
    Multiplicity,
    /// Our V0203; dciodvfy's `Value length does not match value representation`.
    Length,
    /// Our V0208 on Pixel Data; dciodvfy's `Value Representation for encapsulated compressed
    /// PixelData is not Other Byte` and `Invalid Value Representation - VR = OB, … Bits
    /// Allocated = 16 exceeds 8`.
    PixelDataVr,
    /// Our V0210 on Pixel Data; dciodvfy's `Specification of fixed value length for PixelData
    /// element in top level Dataset is illegal in encapsulated transfer syntax`.
    PixelDataForm,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Value => "value format",
            Kind::Enumerated => "enumerated value",
            Kind::Vr => "VR",
            Kind::Multiplicity => "value multiplicity",
            Kind::Length => "value length",
            Kind::PixelDataVr => "Pixel Data VR",
            Kind::PixelDataForm => "Pixel Data form",
        }
    }
}

/// The path of an element: each step's tag, and the item index from zero that the path goes on
/// in, `None` on the last step.
type ElementPath = Vec<(Tag, Option<usize>)>;

/// What a finding is keyed by.
type Key = (Kind, ElementPath);

/// `path` as the report writes it ([`TagPath`]'s text form): `(0040,A730)[4].(0008,1155)`.
fn show(path: &[(Tag, Option<usize>)]) -> String {
    path.iter()
        .map(|&(tag, item)| match item {
            Some(item) => PathStep::item(tag, item),
            None => PathStep::element(tag),
        })
        .collect::<TagPath>()
        .to_string()
}

/// One step of a dciodvfy path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment {
    tag: Tag,
    /// The private creator dciodvfy names the element by, quoted after its tag.
    creator: Option<String>,
    /// The bracketed number after it: an item number from one, but on the last step, where it
    /// is the number of the value, from one.
    number: Option<usize>,
}

/// One line of dciodvfy's output about an element: `Error - </Keyword(gggg,eeee)[n]/…> - …`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    segments: Vec<Segment>,
    /// What follows the path, after ` - `.
    message: String,
    /// The line as printed.
    text: String,
}

impl Line {
    /// Parses a line that names an element by its path; `None` for any other.
    fn parse(text: &str) -> Option<Line> {
        let rest = text
            .strip_prefix("Error - </")
            .or_else(|| text.strip_prefix("Warning - </"))?;
        let mut rest = rest;
        let mut segments = Vec::new();
        loop {
            // A keyword (empty for a private element), then the tag.
            let open = rest.find('(')?;
            if !rest.get(..open)?.chars().all(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
            rest = rest.get(open + 1..)?;
            let group = u16::from_str_radix(rest.get(..4)?, 16).ok()?;
            rest = rest.get(4..)?.strip_prefix(',')?;
            let element = u16::from_str_radix(rest.get(..4)?, 16).ok()?;
            rest = rest.get(4..)?;
            let creator = match rest.strip_prefix(",\"") {
                Some(quoted) => {
                    let end = quoted.find('"')?;
                    rest = quoted.get(end + 1..)?;
                    Some(quoted.get(..end)?.to_owned())
                }
                None => None,
            };
            rest = rest.strip_prefix(')')?;
            let number = match rest.strip_prefix('[') {
                Some(bracketed) => {
                    let end = bracketed.find(']')?;
                    rest = bracketed.get(end + 1..)?;
                    Some(bracketed.get(..end)?.parse().ok()?)
                }
                None => None,
            };
            segments.push(Segment {
                tag: Tag::new(group, element),
                creator,
                number,
            });
            if let Some(next) = rest.strip_prefix('/') {
                rest = next;
            } else {
                let message = rest.strip_prefix("> - ")?;
                return Some(Line {
                    segments,
                    message: message.to_owned(),
                    text: text.to_owned(),
                });
            }
        }
    }

    /// The finding's kind, if the line reports one that is compared.
    fn kind(&self) -> Option<Kind> {
        let message = self.message.as_str();
        if message.starts_with("Value invalid for this VR")
            || message.starts_with("Value dubious for this VR")
        {
            Some(Kind::Value)
        } else if message.starts_with("Unrecognized enumerated value")
            || message.starts_with("Unrecognized defined term")
        {
            Some(Kind::Enumerated)
        } else if message.starts_with("Explicit value representation doesn't match data dictionary")
        {
            Some(Kind::Vr)
        } else if message.starts_with("Bad attribute Value Multiplicity =") {
            Some(Kind::Multiplicity)
        } else if message.starts_with("Value length does not match value representation") {
            Some(Kind::Length)
        } else if message
            .starts_with("Value Representation for encapsulated compressed PixelData is not")
            || message.starts_with("Invalid Value Representation - VR = O")
        {
            Some(Kind::PixelDataVr)
        } else if message.starts_with("Specification of fixed value length for PixelData element") {
            Some(Kind::PixelDataForm)
        } else {
            None
        }
    }

    /// The path of the element, items from zero, the number of the value dropped.
    fn path(&self) -> ElementPath {
        let last = self.segments.len().saturating_sub(1);
        self.segments
            .iter()
            .enumerate()
            .map(|(index, segment)| {
                let item = (index < last)
                    .then(|| segment.number.map(|number| number.saturating_sub(1)))
                    .flatten();
                (segment.tag, item)
            })
            .collect()
    }

    /// The number of the value, from one, on the last step.
    fn value_number(&self) -> Option<usize> {
        self.segments.last().and_then(|segment| segment.number)
    }

    /// The value dciodvfy quotes after `= <`, up to the last `>`.
    fn value(&self) -> Option<&str> {
        let start = self.message.find("= <")? + 3;
        let end = self.message.rfind('>')?;
        self.message.get(start..end)
    }
}

/// What dciodvfy printed about a file.
#[derive(Debug, Default)]
pub struct Output {
    /// The lines that name an element.
    lines: Vec<Line>,
    /// It crashed before it named an element: it examined nothing. A failed assertion
    /// ([`is_failed_assertion`]) or an abnormal end ([`Output::crashed_by`]) after a line naming
    /// an element is no crash: what it printed is compared.
    crashed: bool,
    /// It found no IOD for the file (`Information Object Not found`).
    no_iod: bool,
    /// It stopped reading the data set (`Dicom dataset read failed`): with the top-level tag of
    /// the error line right before, where one names an element. That is the last error line with
    /// a path in the run of error lines before the failure: where the element at fault is named
    /// by no line, or by an earlier one that is not an error, there is no cut, and only what
    /// dciodvfy reports missing counts as not seen.
    read_failed: Option<Option<Tag>>,
}

impl Output {
    /// Parses dciodvfy's output, `text`.
    fn parse(text: &str) -> Output {
        let mut output = Output::default();
        // The top-level tag of the last error line naming an element, in the run of error lines
        // right before the current line.
        let mut last_error: Option<Tag> = None;
        let mut assertion = false;
        for raw in text.lines() {
            let raw = raw.trim_end_matches('\r');
            assertion |= is_failed_assertion(raw);
            if raw.starts_with("Error - Information Object Not found") {
                output.no_iod = true;
            }
            if raw.starts_with("Error - Dicom dataset read failed") && output.read_failed.is_none()
            {
                output.read_failed = Some(last_error);
            }
            let line = Line::parse(raw);
            if raw.starts_with("Error - ") {
                if let Some(line) = &line {
                    last_error = line.segments.first().map(|segment| segment.tag);
                }
            } else {
                last_error = None;
            }
            output.lines.extend(line);
        }
        output.crashed = assertion && output.lines.is_empty();
        output
    }

    /// Records how dciodvfy ended, with the status `code` (`None`: killed by a signal): ended by a
    /// signal or with a status no normal run has (128 and up, the form of a signal's end that a
    /// shell or `docker exec` gives; one below 0 or above 255, the form of an exception on
    /// Windows) before it named an element, it crashed. A normal run ends with 0 or 1.
    fn crashed_by(&mut self, code: Option<i32>) {
        let abnormal = code.is_none_or(|code| !(0..128).contains(&code));
        if abnormal && self.lines.is_empty() {
            self.crashed = true;
        }
    }

    /// The findings compared, by key.
    fn findings(&self) -> BTreeMap<Key, Vec<&Line>> {
        let mut findings: BTreeMap<Key, Vec<&Line>> = BTreeMap::new();
        for line in &self.lines {
            if let Some(kind) = line.kind() {
                findings.entry((kind, line.path())).or_default().push(line);
            }
        }
        findings
    }

    /// Whether dciodvfy reports the element `path`, or a sequence it is in, as missing from a
    /// module (`Missing attribute for Type …`): it did not see it. The missing line's path is a
    /// prefix of `path`, tag for tag, and item for item where it names one.
    fn missing(&self, path: &[(Tag, Option<usize>)]) -> bool {
        self.lines.iter().any(|line| {
            let missing = line.path();
            line.message.starts_with("Missing attribute for Type")
                && missing.len() <= path.len()
                && missing
                    .iter()
                    .zip(path)
                    .all(|((tag, item), (ours, our_item))| {
                        tag == ours && (item.is_none() || item == our_item)
                    })
        })
    }

    /// Whether dciodvfy says of the element `path` that `message` starts its line.
    fn says(&self, path: &[(Tag, Option<usize>)], message: &str) -> bool {
        self.lines
            .iter()
            .any(|line| line.message.starts_with(message) && line.path() == path)
    }

    /// Whether dciodvfy read the top-level element `tag` as a Private Creator of VR LO whatever
    /// its encoded VR (`Overriding VR with [LO]`).
    fn overrides_to_lo(&self, tag: Tag) -> bool {
        self.lines.iter().any(|line| {
            line.segments.len() == 1
                && line.segments[0].tag == tag
                && line.message.contains("Overriding VR with [LO]")
        })
    }
}

/// Whether `line` says that an assertion failed, in the form of either C library dciodvfy is
/// built with: Cygwin's newlib (`assertion "…" failed: file "…", line …`) or glibc
/// (`dciodvfy: attrothr.cc:46: void …: Assertion `…' failed.`).
/// A line of dciodvfy's own (`Error - `, `Warning - `) is none.
fn is_failed_assertion(line: &str) -> bool {
    if line.starts_with("Error - ") || line.starts_with("Warning - ") {
        return false;
    }
    line.starts_with("assertion \"")
        || (line.contains(": Assertion `") && line.ends_with("' failed."))
}

/// Runs `dciodvfy -new` on `file`: its output, stderr then stdout, and how it ended.
///
/// It runs in the temporary directory, not the checkout: where it crashes, the Cygwin build of
/// Windows leaves a stack dump (`dciodvfy.exe.stackdump`) in its working directory.
fn run(program: &str, file: &Path) -> Result<(String, std::process::ExitStatus), String> {
    let output = Command::new(program)
        .arg("-new")
        .arg(interop::absolute(file))
        .current_dir(std::env::temp_dir())
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stdout));
    Ok((text, output.status))
}

/// Whether `tag` is that of a private data element: of an odd group other than 0001, 0003, 0005,
/// 0007 and FFFF, which PS3.5 §7.1 says are not private (§7.8.1; [`Tag::is_private`]).
const fn is_private_element(tag: Tag) -> bool {
    tag.is_private()
}

/// Which side a disagreement is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// A finding of ours dciodvfy does not have.
    Ours,
    /// A finding of dciodvfy's we do not have.
    Theirs,
}

/// What an [`Exemption`] excuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Excuses {
    /// Findings of ours that dciodvfy does not have.
    Ours,
    /// Findings of dciodvfy's that we do not have.
    Theirs,
    /// Findings of either side.
    Either,
    /// A whole file, not compared.
    File,
}

/// A finding of one side only.
struct Disagreement<'a> {
    kind: Kind,
    path: &'a [(Tag, Option<usize>)],
    /// Ours, for a disagreement of [`Side::Ours`].
    ours: Option<&'a Finding>,
    /// dciodvfy's lines, for one of [`Side::Theirs`].
    theirs: &'a [&'a Line],
}

impl Disagreement<'_> {
    fn side(&self) -> Side {
        if self.ours.is_some() {
            Side::Ours
        } else {
            Side::Theirs
        }
    }

    /// The tag of the element.
    fn leaf(&self) -> Option<Tag> {
        self.path.last().map(|(tag, _)| *tag)
    }

    /// Whether the element is `tag` at the top level.
    fn is_top(&self, tag: Tag) -> bool {
        self.path.len() == 1 && self.leaf() == Some(tag)
    }

    /// Whether every line of dciodvfy's satisfies `test`.
    fn all_theirs(&self, test: impl Fn(&Line) -> bool) -> bool {
        !self.theirs.is_empty() && self.theirs.iter().all(|line| test(line))
    }

    fn describe(&self) -> String {
        match self.ours {
            Some(finding) => format!(
                "only ours, {} {}: {} {}",
                self.kind.name(),
                show(self.path),
                finding.rule,
                finding.message
            ),
            None => {
                let shown: BTreeSet<&str> =
                    self.theirs.iter().map(|line| line.text.as_str()).collect();
                format!(
                    "only dciodvfy's, {} {}: {}",
                    self.kind.name(),
                    show(self.path),
                    shown.into_iter().collect::<Vec<_>>().join(" | ")
                )
            }
        }
    }
}

/// What the exemptions look at besides the disagreement.
struct Context<'a, 'b> {
    file: &'a DicomFile<'b>,
    report: &'a Report,
    output: &'a Output,
    /// Where our read stopped, if it did: the code of the defect it stopped at.
    stopped: Option<Option<ErrorCode>>,
}

impl Context<'_, '_> {
    /// The name of the IOD we validated against, e.g. `"CT Image IOD"`.
    fn iod(&self) -> &str {
        self.report.iod.map_or("", |iod| iod.name)
    }

    fn is_ultrasound(&self) -> bool {
        self.iod().starts_with("Ultrasound")
    }

    /// Whether the data set is in an encapsulated (compressed) transfer syntax.
    fn encapsulated(&self) -> bool {
        self.file
            .meta
            .transfer_syntax()
            .is_some_and(|syntax| syntax.is_encapsulated())
    }

    /// Whether the data set is in Implicit VR.
    fn implicit_vr(&self) -> bool {
        self.file
            .meta
            .transfer_syntax()
            .is_some_and(|syntax| !syntax.is_explicit_vr())
    }

    /// Value `number` (from one) of the top-level element `tag`, its padding trimmed.
    fn value(&self, tag: Tag, number: usize) -> Option<String> {
        let element = self.file.dataset.get(tag)?;
        values(element).into_iter().nth(number.checked_sub(1)?)
    }

    /// What `path` leads to in what we read: the File Meta Information for a top-level element
    /// of group 0002.
    fn resolve(&self, path: &[(Tag, Option<usize>)]) -> Resolved<'_> {
        let mut dataset = match path.first() {
            Some((tag, _)) if tag.group == 0x0002 => Part::FileMeta.of(self.file),
            _ => &self.file.dataset,
        };
        for (index, (tag, item)) in path.iter().enumerate() {
            let Some(element) = dataset.get(*tag) else {
                return Resolved::Absent;
            };
            if index + 1 == path.len() {
                return Resolved::Element(element);
            }
            match (element.items(), item) {
                (Some(items), Some(item)) => match items.get(*item) {
                    Some(next) => dataset = next,
                    None => return Resolved::Absent,
                },
                (None, _) if element.vr == Vr::Un => return Resolved::ThroughUn(element),
                _ => return Resolved::Absent,
            }
        }
        Resolved::Absent
    }

    /// Value 1 of the Frame Type (0008,9007) of the functional group item `path` is in: of the
    /// CT Image Frame Type Sequence (0018,9329) in the same item of the Shared or Per-Frame
    /// Functional Groups Sequence.
    fn frame_type(&self, path: &[(Tag, Option<usize>)]) -> Option<String> {
        let (group, item) = *path.first()?;
        if !matches!(
            group,
            tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE | tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE
        ) {
            return None;
        }
        let functional = self.file.dataset.get(group)?.items()?.get(item?)?;
        let frame = functional
            .get(tags::CT_IMAGE_FRAME_TYPE_SEQUENCE)?
            .items()?
            .first()?;
        values(frame.get(tags::FRAME_TYPE)?).into_iter().next()
    }

    /// Whether our report has a finding of `rule` about the element `path`.
    fn reports(&self, rule: Rule, path: &[(Tag, Option<usize>)]) -> bool {
        self.report
            .findings
            .iter()
            .any(|finding| finding.rule == rule && key_path(finding) == path)
    }
}

/// What a dciodvfy path leads to in our tree.
enum Resolved<'d> {
    /// The element.
    Element(&'d DataElement<'d>),
    /// An element on the way that we hold as UN, its value not read as items.
    ThroughUn(&'d DataElement<'d>),
    /// Nothing: an element or item we do not have.
    Absent,
}

/// The values of a text element, as strings without their padding.
fn values(element: &DataElement<'_>) -> Vec<String> {
    let Value::Bytes(bytes) = &element.value else {
        return Vec::new();
    };
    String::from_utf8_lossy(bytes)
        .split('\\')
        .map(|value| value.trim_matches([' ', '\0']).to_owned())
        .collect()
}

/// Whether the value of `element` ends in a run of NULL, SPACE, CR and LF of more than one byte,
/// which dicom3tools drops as it reads, and its every value-format breach lies in that run:
/// validated without it, the element has no value-format finding (V0301–V0304) at all.
fn only_in_trailing_padding(
    file: &DicomFile<'_>,
    element: &DataElement<'_>,
    finding: &Finding,
) -> bool {
    let Value::Bytes(bytes) = &element.value else {
        return false;
    };
    let end = bytes
        .iter()
        .rposition(|byte| !matches!(byte, 0 | b' ' | b'\r' | b'\n'))
        .map_or(0, |at| at + 1);
    // A single trailing NULL or SPACE dicom3tools keeps, and dciodvfy flags.
    if bytes.len() - end < 2 {
        return false;
    }
    let mut alone = Dataset::new();
    if finding.part == Part::Dataset
        && let Some(charset) = file.dataset.get(tags::SPECIFIC_CHARACTER_SET)
    {
        alone.insert(charset.clone());
    }
    let trimmed = bytes.get(..end).unwrap_or_default().to_vec();
    alone.insert(DataElement::bytes(element.tag, element.vr, trimmed));
    let path = TagPath::element(element.tag);
    !validate(&alone)
        .findings
        .iter()
        .any(|found| (301..=304).contains(&found.rule.number()) && found.path == path)
}

/// A disagreement that does not fail the file: matched on a condition of what either side read
/// or said, never on a file. Every run counts what each excused, and a run over the whole corpus
/// fails when one excused nothing.
pub struct Exemption {
    /// Short, for the summary.
    pub name: &'static str,
    /// The issue that tracks the gap of ours it stands for; `None` for a permanent one.
    pub issue: Option<u32>,
    /// Why the disagreement is not one, with the clause of PS3 that shows it.
    pub reason: &'static str,
    /// What it excuses.
    excuses: Excuses,
    /// Whether it excuses the disagreement.
    test: fn(&Context<'_, '_>, &Disagreement<'_>) -> bool,
}

impl PartialEq for Exemption {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl std::fmt::Debug for Exemption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

fn never(_: &Context<'_, '_>, _: &Disagreement<'_>) -> bool {
    false
}

/// dciodvfy crashed (a failed assertion, or a signal): it examined nothing, and the file is not
/// compared.
pub const DCIODVFY_CRASHED: Exemption = Exemption {
    name: "dciodvfy crashed",
    issue: None,
    reason: "dciodvfy stopped on a failed assertion (Cygwin's `assertion \"…\" failed`, glibc's \
             `Assertion `…' failed.`) or a signal before it printed a finding: the file is not \
             compared",
    excuses: Excuses::File,
    test: never,
};

/// The exemptions, in the order they are tried.
pub const EXEMPTIONS: [&Exemption; 35] = [
    &DCIODVFY_CRASHED,
    // Not seen by dciodvfy.
    &Exemption {
        name: "dciodvfy stopped reading",
        issue: None,
        reason: "dciodvfy stopped reading the data set (`Dicom dataset read failed`) at or \
                 before the element: at the top-level element the error before names, or it \
                 reports the element or a sequence it is in as missing",
        excuses: Excuses::Ours,
        test: |context, disagreement| {
            let Some(cut) = context.output.read_failed else {
                return false;
            };
            let after_cut = disagreement.ours.is_some_and(|finding| {
                finding.part == Part::Dataset
                    && cut.is_some_and(|cut| {
                        disagreement
                            .path
                            .first()
                            .is_some_and(|(tag, _)| *tag >= cut)
                    })
            });
            after_cut || context.output.missing(disagreement.path)
        },
    },
    &Exemption {
        name: "dciodvfy found no IOD",
        issue: None,
        reason: "dciodvfy found no IOD (`Information Object Not found`: the data set has no SOP \
                 Class UID) and so checks no module's values; we validate against the IOD of the \
                 Media Storage SOP Class UID (0002,0002)",
        excuses: Excuses::Ours,
        test: |context, disagreement| {
            context.output.no_iod && disagreement.kind == Kind::Enumerated
        },
    },
    // Not seen by us.
    &Exemption {
        name: "our read stopped at a delimiter with a length",
        issue: Some(491),
        reason: "the recovering read stops at an Item Delimitation Item whose length is not \
                 00000000H (PS3.5 §7.5.1; P0104), which dciodvfy reads past: we do not have the \
                 element",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            context.stopped == Some(Some(ErrorCode::DelimiterWithLength))
                && matches!(context.resolve(disagreement.path), Resolved::Absent)
        },
    },
    &Exemption {
        name: "our read stopped",
        issue: None,
        reason: "the recovering read stops at a defect of the input that dciodvfy reads past: \
                 we do not have the element",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            context.stopped.is_some()
                && matches!(context.resolve(disagreement.path), Resolved::Absent)
        },
    },
    &Exemption {
        name: "standard sequence encoded as UN",
        issue: Some(492),
        reason: "a standard sequence encoded with VR UN, whose items dciodvfy reads in Implicit \
                 VR Little Endian as PS3.5 §6.2.2 allows, and we keep as bytes",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            matches!(
                context.resolve(disagreement.path),
                Resolved::ThroughUn(element)
                    if !element.tag.is_private()
                        && dcmkit::dictionary::get(element.tag)
                            .is_some_and(|entry| entry.vrs.contains(&Vr::Sq))
            )
        },
    },
    // Before "private element we hold as UN", which covers it too: what fixing #493 removes
    // stays counted apart.
    &Exemption {
        name: "private sequence in Implicit VR held as UN",
        issue: Some(493),
        reason: "in a data set in Implicit VR, dciodvfy's path goes into the items of a private \
                 element we hold as UN: dciodvfy reads it as a sequence, we keep its bytes. The \
                 issue is about an undefined-length one, which can only be a sequence (PS3.5 \
                 §7.5); the match does not see the length",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            context.implicit_vr()
                && matches!(
                    context.resolve(disagreement.path),
                    Resolved::ThroughUn(element) if is_private_element(element.tag)
                )
        },
    },
    &Exemption {
        name: "private element we hold as UN",
        issue: None,
        reason: "dciodvfy's path is, or goes into, a private data element we read without a VR \
                 (implicit VR, or encoded UN) and keep as UN, whose value is not checked: \
                 dciodvfy gives the element a VR from its own private dictionary (PS3.5 §6.2.2), \
                 which is sometimes wrong (an LO of binary bytes), or reads it as a sequence and \
                 reports the elements of its items, which it names with or without a creator",
        excuses: Excuses::Theirs,
        test: |context, disagreement| match context.resolve(disagreement.path) {
            Resolved::Element(element) => {
                element.vr == Vr::Un
                    && is_private_element(element.tag)
                    && !element.tag.is_private_creator()
            }
            Resolved::ThroughUn(element) => is_private_element(element.tag),
            Resolved::Absent => false,
        },
    },
    // dciodvfy's own rules, or what it cannot see.
    &Exemption {
        name: "retired Person Name form",
        issue: None,
        reason: "dciodvfy warns of a PN without a component delimiter as a \"Retired Person Name \
                 form\"; the PN row of PS3.5 Table 6.2-1 says \"Trailing null components and their \
                 delimiters may be omitted\", and PS3.5 has no retired form of PN",
        excuses: Excuses::Theirs,
        test: |_, disagreement| {
            disagreement.all_theirs(|line| line.message.ends_with("Retired Person Name form"))
        },
    },
    &Exemption {
        name: "UID of a single zero component",
        issue: None,
        reason: "dciodvfy rejects a UID of \"Nothing but zero components\"; PS3.5 §9.1 lets a \
                 component be 0 if it is a single digit, so \"0\" is well-formed",
        excuses: Excuses::Theirs,
        test: |_, disagreement| {
            disagreement.all_theirs(|line| line.message.ends_with("Nothing but zero components"))
        },
    },
    &Exemption {
        name: "group 0005 read as LO",
        issue: None,
        reason: "dciodvfy takes an element (0005,00xx) for a Private Creator and checks it as LO \
                 (`Overriding VR with [LO]`); group 0005 is no private group (PS3.5 §7.1, \
                 §7.8.1), so its encoded VR is the only one it has, and we check that",
        excuses: Excuses::Either,
        test: |context, disagreement| {
            disagreement.path.len() == 1
                && disagreement
                    .leaf()
                    .is_some_and(|tag| tag.group == 0x0005 && context.output.overrides_to_lo(tag))
        },
    },
    &Exemption {
        name: "dciodvfy trims trailing padding",
        issue: None,
        reason: "dicom3tools drops a value's trailing run of NULs, spaces, CRs and LFs of more \
                 than one byte as it reads (a single trailing NULL or SPACE it keeps, and \
                 flags), so dciodvfy never sees a breach that lies in such a run; ours are in it \
                 alone (PS3.5 §6.2 pads with one SPACE, or one NULL for UI, Table 6.2-1 and \
                 §9.1)",
        excuses: Excuses::Ours,
        test: |context, disagreement| {
            let Some(finding) = disagreement.ours else {
                return false;
            };
            disagreement.kind == Kind::Value
                && finding
                    .element_in(context.file)
                    .is_some_and(|element| only_in_trailing_padding(context.file, element, finding))
        },
    },
    &Exemption {
        name: "dciodvfy checks no calendar",
        issue: None,
        reason: "dciodvfy checks a DA's or DT's characters and length, not that its month and \
                 day are of the calendar, which PS3.5 Table 6.2-1 requires (\"a date of the \
                 Gregorian calendar system\")",
        excuses: Excuses::Ours,
        test: |context, disagreement| {
            disagreement.ours.is_some_and(|finding| {
                finding.rule == Rule::MalformedValue
                    && (finding.message.contains("day is out of range")
                        || finding.message.contains("month is out of range"))
                    && finding
                        .element_in(context.file)
                        .is_some_and(|element| matches!(element.vr, Vr::Da | Vr::Dt))
            })
        },
    },
    &Exemption {
        name: "Coding Scheme Designator",
        issue: None,
        reason: "dciodvfy holds Coding Scheme Designator (0008,0102) to a list of Defined Terms; \
                 PS3.3 Table 8.8-1 gives none, and §8.2 says other designators \"may be used\"",
        excuses: Excuses::Theirs,
        test: |_, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.leaf() == Some(tags::CODING_SCHEME_DESIGNATOR)
        },
    },
    &Exemption {
        name: "CT Image Type value 4",
        issue: None,
        reason: "dciodvfy holds value 4 of a CT Image Type to the Defined Terms of PS3.3 \
                 §C.8.2.1.1.1, which apply to Multi-energy CT Images only; otherwise \"an \
                 implementation-specific Value 4 may be provided\"",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::IMAGE_TYPE)
                && context.iod() == "CT Image IOD"
                && context
                    .value(tags::MULTIENERGY_CT_ACQUISITION, 1)
                    .as_deref()
                    != Some("YES")
                && disagreement.all_theirs(|line| line.value_number() == Some(4))
        },
    },
    &Exemption {
        name: "empty optional Image Type value",
        issue: None,
        reason: "dciodvfy holds a zero-length value 3 or after of Image Type to the list; PS3.3 \
                 §C.7.6.1.1.2 lets \"any of the optional Values (Value 3 and beyond)\" be \
                 zero-length",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::IMAGE_TYPE)
                && disagreement.all_theirs(|line| {
                    line.value_number().is_some_and(|number| {
                        number >= 3
                            && context
                                .value(tags::IMAGE_TYPE, number)
                                .is_some_and(|value| value.is_empty())
                    })
                })
        },
    },
    &Exemption {
        name: "Number of Frames outside its module",
        issue: None,
        reason: "dciodvfy holds Number of Frames (0028,0008) to a list in an IOD without the \
                 Multi-frame Module; PS3.3 gives that list only in Table C.8.12.4-1, and we \
                 report the attribute as not of the IOD (V0106)",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::NUMBER_OF_FRAMES)
                && context.reports(Rule::NotInIod, disagreement.path)
        },
    },
    &Exemption {
        name: "Enhanced CT Rescale Type of a derived frame",
        issue: None,
        reason: "dciodvfy holds Rescale Type (0028,1054) of an Enhanced CT frame to HU; PS3.3 \
                 §C.8.15.3.10 requires HU only where Frame Type value 1 is ORIGINAL, and gives \
                 no list; the frame's is DERIVED",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.leaf() == Some(tags::RESCALE_TYPE)
                && context.iod() == "Enhanced CT Image IOD"
                && context.frame_type(disagreement.path).as_deref() == Some("DERIVED")
        },
    },
    &Exemption {
        name: "native YBR_FULL_422 outside ultrasound",
        issue: None,
        reason: "dciodvfy rejects Photometric Interpretation YBR_FULL_422 for native pixel data; \
                 PS3.3 §C.7.6.3.1.2 says it \"may be used for pixel data in a Native \
                 (uncompressed) or Encapsulated (compressed) format\"",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::PHOTOMETRIC_INTERPRETATION)
                && !context.encapsulated()
                && !context.is_ultrasound()
                && disagreement.all_theirs(|line| line.value() == Some("YBR_FULL_422"))
        },
    },
    &Exemption {
        name: "Exposure Modulation Type",
        issue: None,
        reason: "dciodvfy has no list for Exposure Modulation Type (0018,9323); PS3.3 Table \
                 C.8-3 gives Defined Terms",
        excuses: Excuses::Ours,
        test: |_, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.leaf() == Some(tags::EXPOSURE_MODULATION_TYPE)
        },
    },
    &Exemption {
        name: "Patient Position",
        issue: None,
        reason: "dciodvfy does not hold Patient Position (0018,5100) to the Defined Terms of \
                 PS3.3 §C.7.3.1.1.2 outside its CT and MR condition, or has an older list; the \
                 General Series Module (Table C.7-5a) sends every SOP Class to them",
        excuses: Excuses::Ours,
        test: |_, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.leaf() == Some(tags::PATIENT_POSITION)
        },
    },
    &Exemption {
        name: "Planar Configuration present when not allowed",
        issue: None,
        reason: "dciodvfy reports a Planar Configuration (0028,0006) present when its condition \
                 is not met, and then does not check its value; we report both (V0108, and the \
                 Enumerated Values 0 and 1 of PS3.3 §C.7.6.3.1.3)",
        excuses: Excuses::Ours,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::PLANAR_CONFIGURATION)
                && context.output.says(
                    disagreement.path,
                    "Attribute present when condition unsatisfied",
                )
        },
    },
    // The VRs, value multiplicities and Pixel Data of the V02xx rules.
    &Exemption {
        name: "Private Creator encoded as UN",
        issue: None,
        reason: "dciodvfy reads a Private Creator (gggg,0010-00FF) as LO whatever VR it is \
                 encoded with and reports a VR other than LO for some (CS, say) but not for UN; \
                 PS3.5 §6.2.2 says \"The UN VR shall not be used for Private Creator \
                 Data Elements\"",
        excuses: Excuses::Ours,
        test: |context, disagreement| {
            disagreement.kind == Kind::Vr
                && disagreement.ours.is_some_and(|finding| {
                    finding.rule == Rule::VrMismatch
                        && finding.element_in(context.file).is_some_and(|element| {
                            element.vr == Vr::Un && element.tag.is_private_creator()
                        })
                })
        },
    },
    &Exemption {
        name: "private element VR from dciodvfy's table",
        issue: None,
        reason: "dciodvfy holds a private element (not its creator) to the VR of its own table of \
                 private attributes, of the creator it names; PS3.5 §7.8.1 leaves private data \
                 elements to the implementer that reserved their block, so the VR is theirs and \
                 the standard gives none. We check one only against a private dictionary the \
                 caller gives (V0209) or the data set's own (0008,0300) (V0201), and the harness \
                 gives none; an element we do report (either rule) is not excused, and a test of \
                 that condition is not made: the harness has no dictionary to give",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Vr
                && disagreement
                    .leaf()
                    .is_some_and(|tag| is_private_element(tag) && !tag.is_private_creator())
                // Where a definition of the data set's own (0008,0300) gives the VR, we report
                // the mismatch (V0201, then both sides have it) or are given a dictionary (V0209).
                && !context.reports(Rule::PrivateDictionaryMismatch, disagreement.path)
                && !context.reports(Rule::VrMismatch, disagreement.path)
        },
    },
    &Exemption {
        name: "values counted under the wrong VR",
        issue: None,
        reason: "an element encoded with a VR other than its dictionary's, such as a Palette Color \
                 Lookup Table Data (OW, VM 1) as US, has the VR fault that we report (V0201); \
                 dciodvfy then counts the values of the VR it is encoded with against the VM of the \
                 entry, which is the VM of another VR: PS3.5 §6.4 gives \"a Value Multiplicity of \
                 one\" to every OW value, and counts the values of a US one by one. We count only \
                 where the encoded VR counts as the dictionary's does",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Multiplicity
                && (context.reports(Rule::VrMismatch, disagreement.path)
                    || context.reports(Rule::RetiredMismatch, disagreement.path))
        },
    },
    &Exemption {
        name: "defined-length Pixel Data read as native",
        issue: None,
        reason: "dciodvfy takes top-level Pixel Data of a defined length in an encapsulated \
                 transfer syntax for native and holds its VR to the Bits Allocated; we report the \
                 length (V0210, as it does) and the VR of the element is OB whatever the form of \
                 the value, which PS3.5 §A.4 gives to the Pixel Data of every encapsulated \
                 transfer syntax",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::PixelDataVr
                && context.encapsulated()
                && context.reports(Rule::PixelDataNotEncapsulated, disagreement.path)
        },
    },
    &Exemption {
        name: "Pixel Data VR in a private sequence",
        issue: None,
        reason: "our V0208 on the Pixel Data of an icon in a private sequence, the compressed icons \
                 that GE writes into (0009,1110): OB with 16 Bits Allocated where PS3.5 §A.2 \
                 gives OW. dciodvfy prints nothing for these two files, cause unknown. On made-up \
                 files it reports that VR for the same shape: OB at 16 bits in an item of a \
                 private sequence, with and without GE-like context (creator GEIIS, nested \
                 private groups, Pixel Representation 1, a wrong group length, big endian)",
        excuses: Excuses::Ours,
        test: |context, disagreement| {
            disagreement.kind == Kind::PixelDataVr
                && disagreement.path.len() > 1
                && disagreement
                    .path
                    .first()
                    .is_some_and(|(tag, _)| is_private_element(*tag))
                && disagreement.ours.is_some_and(|finding| {
                    finding.rule == Rule::VrNotSelected
                        && finding
                            .element_in(context.file)
                            .is_some_and(|element| element.vr == Vr::Ob)
                })
        },
    },
    // Gaps of ours, each tracked.
    &Exemption {
        name: "Enhanced CT Image Type value 4 (a term table)",
        issue: Some(488),
        reason: "the Defined Terms of value 4 of an Enhanced CT Image Type and Frame Type are \
                 tables (PS3.3 Tables C.8-116 and C.8-130), which the IOD tables do not read",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && matches!(
                    disagreement.leaf(),
                    Some(tags::IMAGE_TYPE | tags::FRAME_TYPE)
                )
                && context.iod() == "Enhanced CT Image IOD"
                && disagreement.all_theirs(|line| line.value_number() == Some(4))
        },
    },
    &Exemption {
        name: "Specific Character Set (a term table)",
        issue: Some(488),
        reason: "the Defined Terms of Specific Character Set (0008,0005) are tables (PS3.3 \
                 §C.12.1.1.2, Tables C.12-2 to C.12-5), which the IOD tables do not read",
        excuses: Excuses::Theirs,
        test: |_, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::SPECIFIC_CHARACTER_SET)
        },
    },
    &Exemption {
        name: "Body Part Examined (PS3.16 Annex L)",
        issue: Some(489),
        reason: "the Defined Terms of Body Part Examined (0018,0015) are given by reference to \
                 PS3.16 Annex L, which the IOD tables do not follow",
        excuses: Excuses::Theirs,
        test: |_, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.leaf() == Some(tags::BODY_PART_EXAMINED)
        },
    },
    &Exemption {
        name: "ultrasound Planar Configuration",
        issue: Some(490),
        reason: "the Planar Configuration of an ultrasound image is given per Photometric \
                 Interpretation in PS3.3 §C.8.5.6.1.16, a constraint the validator does not check",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::PLANAR_CONFIGURATION)
                && context.is_ultrasound()
        },
    },
    &Exemption {
        name: "PET Image Type value 2",
        issue: Some(490),
        reason: "PS3.3 §C.8.9.4.1.1 says of a PET Image Type that \"Value 2 will be PRIMARY\", \
                 prose the validator does not check",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::IMAGE_TYPE)
                && context.iod() == "Positron Emission Tomography Image IOD"
                && disagreement.all_theirs(|line| line.value_number() == Some(2))
        },
    },
    &Exemption {
        name: "X-Ray 3D Craniofacial Image Type value 4",
        issue: Some(490),
        reason: "PS3.3 §C.8.21.1.1.1 says value 4 of an X-Ray 3D Craniofacial Image Type and \
                 Frame Type \"shall be NONE\", prose the validator does not check",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && matches!(
                    disagreement.leaf(),
                    Some(tags::IMAGE_TYPE | tags::FRAME_TYPE)
                )
                && context.iod() == "X-Ray 3D Craniofacial Image IOD"
                && disagreement.all_theirs(|line| line.value_number() == Some(4))
        },
    },
    &Exemption {
        name: "Icon Image Sequence bits",
        issue: Some(490),
        reason: "PS3.3 §C.7.6.1.1.6 says the pixels of an icon image have 1 or 8 Bits Allocated \
                 and Bits Stored, High Bit one less, prose the validator does not check",
        excuses: Excuses::Theirs,
        test: |_, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.path.len() == 2
                && disagreement.path.first().map(|(tag, _)| *tag) == Some(tags::ICON_IMAGE_SEQUENCE)
                && matches!(
                    disagreement.leaf(),
                    Some(tags::BITS_ALLOCATED | tags::BITS_STORED | tags::HIGH_BIT)
                )
        },
    },
    &Exemption {
        name: "NM Frame Increment Pointer",
        issue: Some(305),
        reason: "the Enumerated Values of an NM Frame Increment Pointer (0028,0009) are AT values \
                 that depend on Image Type value 3 (PS3.3 §C.8.4.8.1.1), which the validator does \
                 not compare (also #303)",
        excuses: Excuses::Theirs,
        test: |context, disagreement| {
            disagreement.kind == Kind::Enumerated
                && disagreement.is_top(tags::FRAME_INCREMENT_POINTER)
                && context.iod() == "Nuclear Medicine Image IOD"
        },
    },
];

/// One disagreement, and the exemption that excuses it, if one does.
#[derive(Debug)]
pub struct Difference {
    /// As the report shows it.
    pub what: String,
    pub excused: Option<&'static Exemption>,
}

/// How a file compared with dciodvfy.
#[derive(Debug)]
pub enum Outcome {
    /// Our recovering read refuses it: not compared.
    NotRead(String),
    /// dciodvfy did not run.
    Failed(String),
    /// dciodvfy crashed ([`DCIODVFY_CRASHED`]): not compared.
    Crashed,
    /// Compared: the findings both have, and every one of one side only.
    Compared {
        agreed: Vec<String>,
        differences: Vec<Difference>,
    },
}

impl Outcome {
    /// The disagreements no exemption excuses, as the run lists them.
    pub fn problems(&self) -> Vec<String> {
        match self {
            Outcome::Failed(why) => vec![format!("dciodvfy: {why}")],
            Outcome::Compared { differences, .. } => differences
                .iter()
                .filter(|difference| difference.excused.is_none())
                .map(|difference| format!("dciodvfy: {}", difference.what))
                .collect(),
            Outcome::NotRead(_) | Outcome::Crashed => Vec::new(),
        }
    }

    /// For `--report`: the counts, then a line for each finding.
    pub fn describe(&self) -> String {
        match self {
            Outcome::NotRead(why) => format!("not read: {why}"),
            Outcome::Failed(why) => format!("failed: {why}"),
            Outcome::Crashed => format!("not compared ({})", DCIODVFY_CRASHED.name),
            Outcome::Compared {
                agreed,
                differences,
            } => {
                let excused = differences.iter().filter(|d| d.excused.is_some()).count();
                let mut text = format!(
                    "{} agree, {excused} excused, {} differ",
                    agreed.len(),
                    differences.len() - excused
                );
                for what in agreed {
                    let _ = write!(text, "\n  agree: {what}");
                }
                for difference in differences {
                    match difference.excused {
                        Some(exemption) => {
                            let _ = write!(
                                text,
                                "\n  excused ({}): {}",
                                exemption.name, difference.what
                            );
                        }
                        None => {
                            let _ = write!(text, "\n  DIFFERS: {}", difference.what);
                        }
                    }
                }
                text
            }
        }
    }
}

/// The path of `finding` as a key's.
fn key_path(finding: &Finding) -> ElementPath {
    finding
        .path
        .steps()
        .iter()
        .map(|step| (step.tag, step.item))
        .collect()
}

/// The kind of `finding`, if it is one that is compared.
fn kind_of(finding: &Finding) -> Option<Kind> {
    if finding.severity < Severity::Warning {
        return None;
    }
    match finding.rule.number() {
        301..=304 => Some(Kind::Value),
        401..=404 => Some(Kind::Enumerated),
        201 => Some(Kind::Vr),
        202 => Some(Kind::Multiplicity),
        205 if finding.message.contains("is encoded with VR") => Some(Kind::Vr),
        205 => Some(Kind::Multiplicity),
        203 => Some(Kind::Length),
        208 if finding.path.steps().last().map(|step| step.tag) == Some(tags::PIXEL_DATA) => {
            Some(Kind::PixelDataVr)
        }
        210 if finding.path.steps().last().map(|step| step.tag) == Some(tags::PIXEL_DATA) => {
            Some(Kind::PixelDataForm)
        }
        _ => None,
    }
}

/// Compares our findings on the file at `path`, read from `bytes`, with `program`'s.
pub fn check(program: &str, path: &Path, bytes: &[u8]) -> Outcome {
    let read = match read_file_recovering_from(&mut Cursor::new(bytes), crate::validate::options())
    {
        Ok(read) => read,
        Err(error) => return Outcome::NotRead(error.to_string()),
    };
    let (text, status) = match run(program, path) {
        Ok(run) => run,
        Err(e) => return Outcome::Failed(e),
    };
    let mut output = Output::parse(&text);
    output.crashed_by(status.code());
    if output.crashed {
        return Outcome::Crashed;
    }
    let report = validate_file(&read.file);
    let stopped = read
        .stopped_at
        .map(|_| read.diagnostics.last().map(|diagnostic| diagnostic.code));
    let context = Context {
        file: &read.file,
        report: &report,
        output: &output,
        stopped,
    };
    compare(&context)
}

/// Compares the findings of `context`'s report with those of its dciodvfy output: a key both
/// have is one agreement; of a key only we have, each finding (one per rule) is classified on its
/// own, so that an exemption excuses the key only if it excuses each.
fn compare(context: &Context<'_, '_>) -> Outcome {
    let mut ours: BTreeMap<Key, Vec<&Finding>> = BTreeMap::new();
    for finding in &context.report.findings {
        if let Some(kind) = kind_of(finding) {
            ours.entry((kind, key_path(finding)))
                .or_default()
                .push(finding);
        }
    }
    let theirs = context.output.findings();
    let mut agreed = Vec::new();
    let mut differences = Vec::new();
    let keys: BTreeSet<&Key> = ours.keys().chain(theirs.keys()).collect();
    for key in keys {
        let (kind, path) = key;
        let disagreements: Vec<Disagreement<'_>> = match (ours.get(key), theirs.get(key)) {
            (Some(_), Some(_)) => {
                agreed.push(format!("{} {}", kind.name(), show(path)));
                continue;
            }
            (Some(findings), None) => findings
                .iter()
                .map(|finding| Disagreement {
                    kind: *kind,
                    path,
                    ours: Some(finding),
                    theirs: &[],
                })
                .collect(),
            (None, Some(lines)) => vec![Disagreement {
                kind: *kind,
                path,
                ours: None,
                theirs: lines,
            }],
            (None, None) => continue,
        };
        for disagreement in disagreements {
            let excused = EXEMPTIONS.iter().copied().find(|exemption| {
                applies(exemption, disagreement.side()) && (exemption.test)(context, &disagreement)
            });
            differences.push(Difference {
                what: disagreement.describe(),
                excused,
            });
        }
    }
    Outcome::Compared {
        agreed,
        differences,
    }
}

/// Whether `exemption` is about findings of `side`.
fn applies(exemption: &Exemption, side: Side) -> bool {
    match exemption.excuses {
        Excuses::Ours => side == Side::Ours,
        Excuses::Theirs => side == Side::Theirs,
        Excuses::Either => true,
        Excuses::File => false,
    }
}

/// What the comparisons came to, over all files.
pub struct Tally {
    files: usize,
    not_read: usize,
    agreed: usize,
    differ: usize,
    /// The files that have a disagreement no exemption excuses.
    files_differing: usize,
    /// What each exemption excused, by its index in [`EXEMPTIONS`]: the files and findings.
    excused: [(BTreeSet<String>, usize); EXEMPTIONS.len()],
}

impl Default for Tally {
    fn default() -> Self {
        Tally {
            files: 0,
            not_read: 0,
            agreed: 0,
            differ: 0,
            files_differing: 0,
            excused: std::array::from_fn(|_| (BTreeSet::new(), 0)),
        }
    }
}

impl Tally {
    /// Counts the outcome of the file `id`.
    pub fn count(&mut self, id: &str, outcome: &Outcome) {
        let excuse = |exemption: &Exemption, tally: &mut Self| {
            if let Some(index) = EXEMPTIONS.iter().position(|e| *e == exemption) {
                tally.excused[index].0.insert(id.to_owned());
                tally.excused[index].1 += 1;
            }
        };
        match outcome {
            Outcome::NotRead(_) => self.not_read += 1,
            Outcome::Failed(_) => {
                self.files += 1;
                self.files_differing += 1;
            }
            Outcome::Crashed => {
                self.files += 1;
                excuse(&DCIODVFY_CRASHED, self);
            }
            Outcome::Compared {
                agreed,
                differences,
            } => {
                self.files += 1;
                self.agreed += agreed.len();
                let mut differs = false;
                for difference in differences {
                    match difference.excused {
                        Some(exemption) => excuse(exemption, self),
                        None => {
                            self.differ += 1;
                            differs = true;
                        }
                    }
                }
                self.files_differing += usize::from(differs);
            }
        }
    }

    pub fn print(&self) {
        let excused: usize = self.excused.iter().map(|(_, count)| count).sum();
        println!(
            "value-format, enumerated-value, VR, VM, length and Pixel Data findings against dciodvfy: \
             {} file(s), {} not read \
             by us; {} finding(s) agree, {excused} disagreement(s) excused, {} differ (in {} \
             file(s)):",
            self.files, self.not_read, self.agreed, self.differ, self.files_differing
        );
        for (exemption, (files, count)) in EXEMPTIONS.iter().zip(&self.excused) {
            let kind = exemption
                .issue
                .map_or_else(|| "permanent".to_owned(), |issue| format!("#{issue}"));
            println!(
                "  {count} excused as {} ({kind}), in {} file(s): {}",
                exemption.name,
                files.len(),
                exemption.reason
            );
        }
    }

    /// The failures for the exemptions that excused nothing, in a run over the whole corpus.
    pub fn stale(&self) -> Vec<String> {
        EXEMPTIONS
            .iter()
            .zip(&self.excused)
            .filter(|(_, (_, count))| *count == 0)
            .map(|(exemption, _)| {
                format!(
                    "the dciodvfy comparison's exemption \"{}\" no longer holds: nothing of the \
                     corpus needs it; remove it",
                    exemption.name
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use dcmkit::core::{Tag, Vr};
    use dcmkit::dictionary::{tags, uids};
    use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
    use dcmkit::validate::validate_file;

    use super::{Context, EXEMPTIONS, Kind, Line, Outcome, Output, Tally, compare};

    #[test]
    fn a_line_names_the_element_by_tags_and_items_from_zero() {
        // A creator may hold a '/': the path is read tag by tag, never split on it.
        let line = Line::parse(
            "Error - </(0019,101c,\"PHILIPS MR/PART\")[1]> - Value invalid for this VR [CS] = \
             <a/b> - Character invalid for this VR = '/' (0x2f)",
        )
        .expect("a path");
        assert_eq!(line.segments.len(), 1);
        assert_eq!(line.segments[0].creator.as_deref(), Some("PHILIPS MR/PART"));
        assert_eq!(line.path(), [(Tag::new(0x0019, 0x101C), None)]);
        assert_eq!(
            (line.kind(), line.value_number()),
            (Some(Kind::Value), Some(1))
        );

        let nested = Line::parse(
            "Error - </ContentSequence(0040,a730)[5]/ContentSequence(0040,a730)[1]/\
             ReferencedSOPSequence(0008,1199)[1]/ReferencedSOPInstanceUID(0008,1155)[1]> - \
             Value invalid for this VR [UI] = <0> - Nothing but zero components",
        )
        .expect("a path");
        assert_eq!(
            nested.path(),
            [
                (tags::CONTENT_SEQUENCE, Some(4)),
                (tags::CONTENT_SEQUENCE, Some(0)),
                (tags::REFERENCED_SOP_SEQUENCE, Some(0)),
                (tags::REFERENCED_SOP_INSTANCE_UID, None),
            ]
        );

        let term = Line::parse(
            "Error - </ImageType(0008,0008)[2]> - Unrecognized enumerated value = <SECONDARY>",
        )
        .expect("a path");
        assert_eq!(term.kind(), Some(Kind::Enumerated));
        assert_eq!(
            (term.value(), term.value_number()),
            (Some("SECONDARY"), Some(2))
        );

        // Lines about no element.
        for text in [
            "Error - Tag read failed",
            "PETImage",
            "Error - </(0009,1010> - Bad",
            "Note - </StudyDate(0008,0020)> - x",
        ] {
            assert_eq!(Line::parse(text), None, "{text}");
        }
        // A line about an element, but no compared finding.
        let missing = Line::parse(
            "Error - </PatientName(0010,0010)> - Missing attribute for Type 2 Required - \
             Module=<Patient>",
        )
        .expect("a path");
        assert_eq!(missing.kind(), None);
    }

    #[test]
    fn the_output_says_where_dciodvfy_stopped_and_whether_it_crashed() {
        let stopped = Output::parse(
            "Error - </(0009,1010,\"GEIIS\")> - Bad Explicit Value Length for Sequence Item\n\
             Error - Tag read failed\n\
             Error - Sequence attribute read failed\n\
             Error - Dicom dataset read failed\n\
             Error - Information Object Not found\n",
        );
        assert_eq!(stopped.read_failed, Some(Some(Tag::new(0x0009, 0x1010))));
        assert!(stopped.no_iod && !stopped.crashed);

        // The element is named by an error right before the failure, or not at all.
        let unnamed = Output::parse(
            "Warning - </(0053,109d,\"GEHC\")> - Explicit value representation doesn't match\n\
             Error - Seek failed - while skipping encapsulated data\n\
             Error - Dicom dataset read failed\n",
        );
        assert_eq!(unnamed.read_failed, Some(None));
        assert!(!unnamed.no_iod);

        let crashed = Output::parse("assertion \"bitsallocated <= 16\" failed: file \"x.cc\"\n");
        assert!(crashed.crashed && crashed.read_failed.is_none());
    }

    #[test]
    fn a_crash_is_told_by_either_c_library_or_by_the_exit_status() {
        // glibc's form, as the Linux build prints it before it aborts.
        let glibc = Output::parse(
            "dciodvfy: attrothr.cc:46: void OtherUnspecifiedLargeAttributeBase::\
             Proposal14EncodingRules(Uint16, TransferSyntax*, Uint16&, Endian&, Uint32&, Endian): \
             Assertion `bitsallocated <= bytesinword*8u' failed.\n",
        );
        assert!(glibc.crashed);
        assert!(!Output::parse("Error - Assertion `x' failed elsewhere\n").crashed);
        assert!(!Output::parse("Error - x: Assertion `y' failed.\n").crashed);
        assert!(!Output::parse("Warning - assertion \"y\" failed\n").crashed);

        // An assertion after a line naming an element: what was printed is compared.
        let late = Output::parse(
            "Error - </StudyDate(0008,0020)[1]> - Value invalid for this VR [DA] = <1993.08.22>\n\
             assertion \"bitsallocated <= 16\" failed: file \"x.cc\"\n",
        );
        assert!(!late.crashed);
        assert_eq!(late.lines.len(), 1);

        // Killed by a signal, or ended as only a crash ends, before naming an element.
        for code in [None, Some(134), Some(139), Some(-1_073_741_819)] {
            let mut output = Output::parse("");
            output.crashed_by(code);
            assert!(output.crashed, "{code:?}");
        }
        // A normal end, or an abnormal one after findings: compared.
        for code in [Some(0), Some(1)] {
            let mut output = Output::parse("");
            output.crashed_by(code);
            assert!(!output.crashed, "{code:?}");
        }
        let mut found = Output::parse(
            "Error - </StudyDate(0008,0020)[1]> - Value invalid for this VR [DA] = <1993.08.22>\n",
        );
        found.crashed_by(Some(134));
        assert!(!found.crashed);
    }

    #[test]
    fn a_path_into_a_private_element_we_hold_as_un_is_excused_without_a_creator() {
        // The Linux build reads a GEIIS private element as a sequence and names the elements of
        // its items, the sequence without its creator.
        let output = Output::parse(
            "Error - </(0009,1010)[1]/(0029,0010)> - Value invalid for this VR [LO] - Trailing \
             character invalid for this VR = '' (0)\n",
        );
        let excused = |vr| {
            let file = file(&[(Tag::new(0x0009, 0x1010), vr, b"\x01\x02\x03\x04")]);
            let report = validate_file(&file);
            let context = Context {
                file: &file,
                report: &report,
                output: &output,
                stopped: None,
            };
            let Outcome::Compared { differences, .. } = compare(&context) else {
                panic!("compared");
            };
            assert_eq!(differences.len(), 1, "{}", differences.len());
            differences[0].excused.map(|e| e.name)
        };
        assert_eq!(excused(Vr::Un), Some("private element we hold as UN"));
        // Held with a VR, the element is not one we left unchecked.
        assert_eq!(excused(Vr::Ob), None);
    }

    /// How dciodvfy's only finding, `line`, on a file of the one element `(tag, vr, value)` is
    /// classified: the name of the exemption that excuses it.
    fn theirs_alone(line: &str, tag: Tag, vr: Vr, value: &[u8]) -> Option<&'static str> {
        let output = Output::parse(line);
        let file = file(&[(tag, vr, value)]);
        let report = validate_file(&file);
        let context = Context {
            file: &file,
            report: &report,
            output: &output,
            stopped: None,
        };
        let Outcome::Compared { differences, .. } = compare(&context) else {
            panic!("compared");
        };
        // Only dciodvfy's finding is the subject: ours, if any, are not.
        let theirs: Vec<_> = differences
            .iter()
            .filter(|d| d.what.starts_with("only dciodvfy's"))
            .collect();
        assert_eq!(theirs.len(), 1, "{differences:?}");
        theirs[0].excused.map(|e| e.name)
    }

    #[test]
    fn a_private_creator_or_an_element_of_group_0005_is_no_private_element_held_as_un() {
        // A Private Creator encoded as UN we check as LO: not excused.
        assert_eq!(
            theirs_alone(
                "Error - </(0009,0010)> - Value invalid for this VR [LO] = <GEIIS>\n",
                Tag::new(0x0009, 0x0010),
                Vr::Un,
                b"GEIIS ",
            ),
            None
        );
        // Group 0005 is no private group (PS3.5 §7.1): a UN element of it is not excused.
        assert_eq!(
            theirs_alone(
                "Error - </(0005,1010)> - Value invalid for this VR [LO] = <x>\n",
                Tag::new(0x0005, 0x1010),
                Vr::Un,
                b"\x01\x02",
            ),
            None
        );
        // An odd group that is private: excused.
        assert_eq!(
            theirs_alone(
                "Error - </(0009,1010)> - Value invalid for this VR [LO] = <x>\n",
                Tag::new(0x0009, 0x1010),
                Vr::Un,
                b"\x01\x02",
            ),
            Some("private element we hold as UN")
        );
    }

    /// A file of the elements `(tag, vr, value)`, without File Meta Information.
    fn file(elements: &[(Tag, Vr, &[u8])]) -> DicomFile<'static> {
        let mut dataset = Dataset::new();
        for &(tag, vr, value) in elements {
            dataset.insert(DataElement::bytes(tag, vr, value.to_vec()));
        }
        DicomFile::new(FileMeta::default(), dataset)
    }

    #[test]
    fn the_v02xx_messages_are_told_apart() {
        // Covers: REQ-VAL-0004
        let kind = |message: &str| {
            Line::parse(&format!("Error - </Rows(0028,0010)> - {message}")).and_then(|l| l.kind())
        };
        assert_eq!(
            kind(
                "Explicit value representation doesn't match data dictionary - [UL] Dictionary [US]"
            ),
            Some(Kind::Vr)
        );
        assert_eq!(
            kind(
                "Bad attribute Value Multiplicity = <2> (1 Required by Dictionary) Module=<Patient>"
            ),
            Some(Kind::Multiplicity)
        );
        // The line of the module's table restates it, and is not another finding.
        assert_eq!(
            kind("Bad attribute Value Multiplicity for Type 1 Required - Module=<Patient>"),
            None
        );
        assert_eq!(
            kind(
                "Value length does not match value representation <3 dec> - expected multiple of 2"
            ),
            Some(Kind::Length)
        );
        for message in [
            "Invalid Value Representation - VR = OB, Explicit VR, Bits Allocated = 16 exceeds 8",
            "Value Representation for encapsulated compressed PixelData is not Other Byte - [OW] - \
             expected [OB]",
        ] {
            assert_eq!(kind(message), Some(Kind::PixelDataVr), "{message}");
        }
        assert_eq!(
            kind("Invalid Value Representation CS (SH Required) Module=<Patient>"),
            None
        );
        assert_eq!(
            kind(
                "Specification of fixed value length for PixelData element in top level Dataset \
                 is illegal in encapsulated transfer syntax"
            ),
            Some(Kind::PixelDataForm)
        );
    }

    #[test]
    fn our_v02xx_findings_are_keyed_by_kind_and_a_retired_mismatch_by_its_half() {
        // Covers: REQ-VAL-0004
        let kinds = |file: &DicomFile<'_>| -> Vec<Kind> {
            validate_file(file)
                .findings
                .iter()
                .filter_map(super::kind_of)
                .filter(|kind| !matches!(kind, Kind::Value | Kind::Enumerated))
                .collect()
        };
        // Patient Name as LO: V0201.
        assert_eq!(
            kinds(&file(&[(tags::PATIENT_NAME, Vr::Lo, b"Doe ")])),
            [Kind::Vr]
        );
        // A retired element (Recognition Code, SH) as LO: the VR half of V0205.
        assert_eq!(
            kinds(&file(&[(tags::RECOGNITION_CODE, Vr::Lo, b"x ")])),
            [Kind::Vr]
        );
        // Rows of 3 bytes of US: V0203.
        assert_eq!(
            kinds(&file(&[(tags::ROWS, Vr::Us, b"\x02\0\0")])),
            [Kind::Length]
        );
        // Image Type of one value: V0202.
        assert_eq!(
            kinds(&file(&[(tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL")])),
            [Kind::Multiplicity]
        );
    }

    /// What `theirs` (dciodvfy's output) and our findings on `file` make of the one element at
    /// `tag`: each disagreement's text and the exemption that excuses it.
    fn both(file: &DicomFile<'_>, theirs: &str) -> Vec<(String, Option<&'static str>)> {
        let report = validate_file(file);
        let output = Output::parse(theirs);
        let context = Context {
            file,
            report: &report,
            output: &output,
            stopped: None,
        };
        let Outcome::Compared { differences, .. } = compare(&context) else {
            panic!("compared");
        };
        differences
            .into_iter()
            .map(|d| (d.what, d.excused.map(|e| e.name)))
            .collect()
    }

    #[test]
    fn a_private_creator_as_un_and_a_private_vr_of_dciodvfys_table_are_excused() {
        // Covers: REQ-VAL-0004
        // PS3.5 §6.2.2: never UN for a Private Creator; dciodvfy says nothing.
        let found = alone(&file(&[(Tag::new(0x0009, 0x0010), Vr::Un, b"GEIIS ")]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].1, Some("Private Creator encoded as UN"));
        // As CS, dciodvfy agrees with us.
        let as_cs = file(&[(Tag::new(0x0009, 0x0010), Vr::Cs, b"GEIIS ")]);
        let found = both(
            &as_cs,
            "Warning - </(0009,0010)> - Explicit value representation doesn't match data \
             dictionary - [CS] Dictionary [LO]\n",
        );
        assert!(found.is_empty(), "{found:?}");
        // A private element dciodvfy's table gives another VR is its own; a standard one is not.
        assert_eq!(
            theirs_alone(
                "Warning - </(0009,1001,\"X\")> - Explicit value representation doesn't match \
                 data dictionary - [OB] Dictionary [SS]\n",
                Tag::new(0x0009, 0x1001),
                Vr::Ob,
                b"\x01\x02",
            ),
            Some("private element VR from dciodvfy's table")
        );
        assert_eq!(
            theirs_alone(
                "Warning - </PatientName(0010,0010)> - Explicit value representation doesn't \
                 match data dictionary - [LO] Dictionary [PN]\n",
                tags::PATIENT_NAME,
                Vr::Pn,
                b"Doe ",
            ),
            None
        );
    }

    #[test]
    fn values_counted_under_a_wrong_vr_are_excused_where_we_report_the_vr() {
        // Covers: REQ-VAL-0004
        // Red Palette Color Lookup Table Data (OW, VM 1) encoded as US of two values.
        let palette = file(&[(
            tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
            Vr::Us,
            b"\x01\0\x02\0",
        )]);
        let found = both(
            &palette,
            "Error - </RedPaletteColorLookupTableData(0028,1201)> - Bad attribute Value \
             Multiplicity = <2> (1 Required by Dictionary) Module=<ImagePixelDescriptionMacro>\n",
        );
        // Ours: the VR (V0201), which dciodvfy does not print here; theirs: the count, excused.
        let excused: Vec<_> = found.iter().map(|(_, e)| *e).collect();
        assert!(
            excused.contains(&Some("values counted under the wrong VR")),
            "{found:?}"
        );
        // The same count under a VR that is right is no excuse.
        let right = file(&[(tags::ROWS, Vr::Us, b"\x01\0\x02\0")]);
        let found = both(
            &right,
            "Error - </Rows(0028,0010)> - Bad attribute Value Multiplicity = <2> (1 Required by \
             Dictionary) Module=<ImagePixelDescriptionMacro>\n",
        );
        assert!(found.iter().all(|(_, e)| e.is_none()), "{found:?}");
    }

    /// A file of `dataset` in the transfer syntax `uid`.
    fn in_syntax(uid: &str, dataset: Dataset<'static>) -> DicomFile<'static> {
        let mut meta = Dataset::new();
        meta.set_str(tags::TRANSFER_SYNTAX_UID, uid)
            .expect("a UID is a valid UI value");
        DicomFile::new(FileMeta::new(meta), dataset)
    }

    /// A data set of Bits Allocated 16 and Pixel Data of VR OB, of 8 bytes.
    fn sixteen_bit_ob() -> Vec<DataElement<'static>> {
        vec![
            DataElement::bytes(tags::BITS_ALLOCATED, Vr::Us, 16u16.to_le_bytes().to_vec()),
            DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![0; 8]),
        ]
    }

    fn dataset(elements: Vec<DataElement<'static>>) -> Dataset<'static> {
        let mut dataset = Dataset::new();
        for element in elements {
            dataset.insert(element);
        }
        dataset
    }

    #[test]
    fn defined_length_pixel_data_is_read_as_native_only_where_we_report_its_length() {
        // Covers: REQ-VAL-0004
        let theirs = "Error - </PixelData(7fe0,0010)> - Invalid Value Representation - VR = OB, \
                      Explicit VR, Bits Allocated = 16 exceeds 8\n";
        let excused = |uid: &str| {
            let file = in_syntax(uid, dataset(sixteen_bit_ob()));
            let found = both(&file, theirs);
            found
                .into_iter()
                .filter(|(what, _)| what.starts_with("only dciodvfy's"))
                .map(|(_, excused)| excused)
                .collect::<Vec<_>>()
        };
        // JPEG: our V0210 is there, and the VR is OB there (PS3.5 §A.4).
        assert_eq!(
            excused(uids::JPEG_LOSSLESS_SV1),
            [Some("defined-length Pixel Data read as native")]
        );
        // Native: we report the VR (V0208) too, an agreement; nothing is left to excuse.
        assert!(excused(uids::EXPLICIT_VR_LITTLE_ENDIAN).is_empty());
    }

    #[test]
    fn pixel_data_vr_is_excused_in_a_private_sequence_and_not_at_the_top_level() {
        // Covers: REQ-VAL-0004
        let ours = |file: &DicomFile<'_>| -> Vec<(String, Option<&'static str>)> {
            both(file, "")
                .into_iter()
                .filter(|(what, _)| what.contains("Pixel Data VR"))
                .collect()
        };
        // At the top level of a native file: V0208, which no exemption excuses.
        let top = in_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN, dataset(sixteen_bit_ob()));
        let found = ours(&top);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].1, None, "{found:?}");
        // In an item of a private sequence: excused.
        let icon = in_syntax(
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            dataset(vec![
                DataElement::bytes(Tag::new(0x0009, 0x0010), Vr::Lo, b"GEIIS ".to_vec()),
                DataElement::sequence(Tag::new(0x0009, 0x1110), vec![dataset(sixteen_bit_ob())]),
            ]),
        );
        let found = ours(&icon);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].1,
            Some("Pixel Data VR in a private sequence"),
            "{found:?}"
        );
        // In an item of the Icon Image Sequence, a standard one: not excused.
        let standard = in_syntax(
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            dataset(vec![DataElement::sequence(
                tags::ICON_IMAGE_SEQUENCE,
                vec![dataset(sixteen_bit_ob())],
            )]),
        );
        let found = ours(&standard);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].1, None, "{found:?}");
    }

    #[test]
    fn findings_of_one_side_fail_unless_an_exemption_explains_them() {
        // Covers: REQ-VAL-0005, REQ-VAL-0006
        let file = file(&[
            (tags::STUDY_DATE, Vr::Da, b"1993.08.22"),
            (tags::SERIES_DATE, Vr::Da, b"20201301"),
            (tags::STUDY_TIME, Vr::Tm, b"120000"),
            (tags::ACCESSION_NUMBER, Vr::Sh, b"AB\0\0"),
            (tags::PATIENT_NAME, Vr::Pn, b"Doe "),
        ]);
        let report = validate_file(&file);
        // The legacy form is our warning and dciodvfy's error: severity is not compared, and the
        // lines of one element are one finding.
        let output = Output::parse(
            "Error - </StudyDate(0008,0020)[1]> - Value invalid for this VR [DA] = <1993.08.22> - \
             Character invalid for this VR = '.' (0x2e)\n\
             Error - </StudyDate(0008,0020)[1]> - Value invalid for this VR [DA] = <1993.08.22> - \
             Character invalid for this VR = '.' (0x2e)\n\
             Warning - </PatientName(0010,0010)[1]> - Value dubious for this VR [PN] = <Doe> - \
             Retired Person Name form\n\
             Error - </StudyTime(0008,0030)[1]> - Value invalid for this VR [TM] = <120000> - \
             Character invalid for this VR = '1' (0x31)\n",
        );
        let context = Context {
            file: &file,
            report: &report,
            output: &output,
            stopped: None,
        };
        let outcome = compare(&context);
        let Outcome::Compared {
            agreed,
            differences,
        } = &outcome
        else {
            panic!("compared: {outcome:?}");
        };
        assert_eq!(agreed, &["value format (0008,0020)"]);
        let classified: Vec<(&str, Option<&str>)> = differences
            .iter()
            .map(|d| {
                (
                    d.what.split(':').next().unwrap_or_default(),
                    d.excused.map(|e| e.name),
                )
            })
            .collect();
        assert_eq!(
            classified,
            [
                (
                    "only ours, value format (0008,0021)",
                    Some("dciodvfy checks no calendar")
                ),
                ("only dciodvfy's, value format (0008,0030)", None),
                (
                    "only ours, value format (0008,0050)",
                    Some("dciodvfy trims trailing padding")
                ),
                (
                    "only dciodvfy's, value format (0010,0010)",
                    Some("retired Person Name form")
                ),
            ]
        );
        let problems = outcome.problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("StudyTime(0008,0030)"), "{problems:?}");
        assert!(
            outcome
                .describe()
                .starts_with("1 agree, 3 excused, 1 differ"),
            "{}",
            outcome.describe()
        );
    }

    /// The classification of each of our findings on `file`, which dciodvfy reports nothing of.
    fn alone(file: &DicomFile<'_>) -> Vec<(String, Option<&'static str>)> {
        let report = validate_file(file);
        let output = Output::default();
        let context = Context {
            file,
            report: &report,
            output: &output,
            stopped: None,
        };
        let Outcome::Compared { differences, .. } = compare(&context) else {
            panic!("compared");
        };
        differences
            .into_iter()
            .map(|d| (d.what, d.excused.map(|e| e.name)))
            .collect()
    }

    #[test]
    fn trailing_padding_excuses_only_a_run_that_holds_every_breach() {
        // A run of two NULs dicom3tools drops: excused.
        let found = alone(&file(&[(tags::ACCESSION_NUMBER, Vr::Sh, b"AB\0\0")]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].1, Some("dciodvfy trims trailing padding"));
        // A single trailing NULL it keeps, and flags: not excused.
        let found = alone(&file(&[(tags::ACCESSION_NUMBER, Vr::Sh, b"ABC\0")]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].1, None, "{found:?}");
        // Each of our findings on one element is classified: the control character is no
        // padding, so neither it nor the padding is excused.
        let found = alone(&file(&[(tags::ACCESSION_NUMBER, Vr::Sh, b"A\x01\0\0")]));
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found.iter().all(|(_, excused)| excused.is_none()),
            "{found:?}"
        );
    }

    #[test]
    fn a_missing_attribute_covers_its_items_only() {
        let output = Output::parse(
            "Error - </DirectoryRecordSequence(0004,1220)[3]/DirectoryRecordType(0004,1430)> - Missing attribute for Type 1 \
             Required\n",
        );
        let in_item = |item| {
            [
                (tags::DIRECTORY_RECORD_SEQUENCE, Some(item)),
                (tags::DIRECTORY_RECORD_TYPE, None),
            ]
        };
        assert!(output.missing(&in_item(2)));
        assert!(!output.missing(&in_item(0)));
        let whole = Output::parse(
            "Error - </DirectoryRecordSequence(0004,1220)> - Missing attribute for Type 1\n",
        );
        assert!(whole.missing(&in_item(0)));
    }

    #[test]
    fn an_exemption_that_excused_nothing_is_stale() {
        let mut tally = Tally::default();
        assert_eq!(tally.stale().len(), EXEMPTIONS.len());
        tally.count("a", &Outcome::Crashed);
        let stale = tally.stale();
        assert_eq!(stale.len(), EXEMPTIONS.len() - 1);
        assert!(
            !stale.iter().any(|s| s.contains("\"dciodvfy crashed\"")),
            "{stale:?}"
        );
        tally.count("b", &Outcome::NotRead("why".into()));
        tally.count("c", &Outcome::Failed("cannot run".into()));
        assert_eq!(
            (tally.files, tally.not_read, tally.files_differing),
            (2, 1, 1)
        );
    }
}
