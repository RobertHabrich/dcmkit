//! De-identification of every corpus file through the minimal-change edit (REQ-DEID-0005; the
//! exit criterion of roadmap 0.3), in two runs over the whole corpus, each one [`Deidentifier`]
//! with a mapping and UIDs of its own: by the Basic Profile (PS3.15 Annex E) alone
//! ([`Run::default`]), and by the Basic Profile with the Clean Structured Content Option
//! (§E.3.4, [`Run::clean_structured_content`]), which keeps the content trees of an SR's Content
//! Sequence, an Acquisition Context Sequence and a Specimen Preparation Sequence and cleans them
//! Content Item by Content Item by the concept names of Table E.3.4-1, where the Basic Profile
//! replaces or removes them whole. Each run takes every file through
//! [`Deidentifier::deidentify_bytes`] — a Part-10 file as it is, a file listed `read = "raw"` as
//! a bare data set. Of each output:
//!
//! - the edit oracle (`dcmkit-edit-oracle`, [`changes`]) finds it to be the input with only some
//!   elements removed, replaced or inserted, and the lengths enclosing them adjusted: every defect
//!   elsewhere is kept byte for byte; and those elements are exactly the ones the in-memory path
//!   changes ([`Deidentifier::deidentify_file`], run after the edit with the same mapping, so
//!   with the same replacements), with the values it gives, File Meta Information included, Group
//!   Lengths aside, which the in-memory path drops where it changes a group;
//! - by PS3.15 Table E.1-1 and the library's own table beside it ([`additional_action_for`]), as
//!   tables, on input and output read anew: no element whose action under the run's options is `X`
//!   remains, private elements included, nor one the dictionary does not know, and none whose
//!   action replaces or empties it holds its original value; under the option, the three sequences
//!   it cleans (action `C`) are gone through item by item, as a kept sequence is, the Text Value
//!   (0040,A160) of their TEXT Content Items left to the check below;
//! - with the option, by PS3.15 Table E.3.4-1 alone ([`content_rules_for`] as the table, not the
//!   cleaner's code), on input and output read anew: no Content Item of those trees whose concept
//!   name and Value Type the table lists with `X` (or another action that only removes) is left,
//!   and none listed with another action other than `K` keeps its original value
//!   ([`ContentCheck`]); and over the run, some Content Item the table does not list is kept with
//!   its value where the Basic Profile alone, run in memory beside it as a reference, does not
//!   keep it, so that the run cannot pass doing no more than the Basic Profile
//!   ([`Run::vacuous`]);
//! - no original value of an attribute removed or replaced — a value of a character-string VR, a
//!   UID, or of VR UN, of 4 bytes or more without its padding — is a value the edit wrote, nor is
//!   left among the other values of the output (every one of a character-string VR, UI or UN, at
//!   any depth, File Meta Information included) unless an attribute the de-identification kept
//!   held it too; the attributes in which a de-identification records itself ([`RECORDED`]:
//!   Patient Identity Removed (0012,0062), the De-identification Method (0012,0063) and its Code
//!   Sequence (0012,0064), which it appends to, and Longitudinal Temporal Information Modified
//!   (0028,0303)) aside, whose values the standard fixes, so that an original that was one of
//!   them, such as a Patient's Name `REMOVED` from an earlier de-identification, is no leak. A
//!   value the edit wrote is compared whole, since a short original can turn up among the digits
//!   of a new UID or dummy by chance; values of the binary VRs, such as Pixel Data, are not
//!   searched, for the same reason. A sequence the oracle finds replaced whole because items of it
//!   were removed (Content Items under `X`) is compared item by item instead ([`refine`]):
//!   what its kept items kept is kept;
//! - where the output holds pixel data at any depth, as a walk of the check's own finds it,
//!   De-identification Method (0012,0063) ends with [`NOT_EXAMINED`], added once; elsewhere it is
//!   not added (REQ-DEID-0004, ADR 0012). [`PixelDataDeclaration`] finds pixel data in the output
//!   just there, and in input and output the same Burned In Annotation and Recognizable Visual
//!   Features;
//! - over the whole corpus, each UID replaced (at the same path in input and output) maps to one
//!   replacement, and no two to the same: relationships between instances, such as a Study
//!   Instance UID or a Referenced SOP Instance UID, survive.
//!
//! Where items of a sequence were removed, the items left are paired with their originals by
//! [`align`]: in order, by what identifies a Content Item and no row of Table E.1-1 changes.
//!
//! A file is refused only as its manifest entry expects, `expect.deid = { refused = "Directory",
//! why = "…" }` with the [`Refused`] variant and the reason, in either run; a file listed so that
//! is de-identified fails, so the manifest stays current.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{
    Action, ContentRule, DeidError, Deidentifier, Options, PixelDataDeclaration, Profile,
    ProfileOption, action_for, additional_action_for, content_rules_for,
};
use dcmkit::dictionary;
use dcmkit::dictionary::sr::ValueType;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, DicomFile, Origin, Value, trim_padding};
use dcmkit::parser::{
    EditError, EditOptions, PathStep, ReadOptions, TagPath, read_file_recovering, read_for_edit,
};
use dcmkit_edit_oracle::{Change, ChangeKind, VrChanges, changes_with, given_transfer_syntax};

/// A refusal of the de-identification: the variant of the [`DeidError`] it returns, as a
/// manifest entry's `expect.deid.refused` names it ([`Refused::name`]). Each refusal is a
/// decision: the file stays as it is rather than be de-identified in part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refused {
    /// [`DeidError::Directory`]: a DICOMDIR.
    Directory,
    /// [`DeidError::Unreadable`]: reading stops at a defect.
    Unreadable,
    /// [`DeidError::Unrepresented`].
    Unrepresented,
    /// [`DeidError::Edit`] of an [`EditError::Read`]: the edit does not take the input.
    EditRead,
    /// [`DeidError::Edit`] of any other [`EditError`].
    Edit,
    /// [`DeidError::Mapping`].
    Mapping,
    /// [`DeidError::Deferred`].
    Deferred,
    /// [`DeidError::NotASequence`].
    NotASequence,
    /// [`DeidError::Set`].
    Set,
}

impl Refused {
    /// Every refusal, each once.
    pub const ALL: [Self; 9] = [
        Self::Directory,
        Self::Unreadable,
        Self::Unrepresented,
        Self::EditRead,
        Self::Edit,
        Self::Mapping,
        Self::Deferred,
        Self::NotASequence,
        Self::Set,
    ];

    /// The name of the refusal, as the manifest writes it: the variant of [`DeidError`], and of
    /// the [`EditError`] an `Edit` wraps where that decides, `Edit(Read)`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Directory => "Directory",
            Self::Unreadable => "Unreadable",
            Self::Unrepresented => "Unrepresented",
            Self::EditRead => "Edit(Read)",
            Self::Edit => "Edit",
            Self::Mapping => "Mapping",
            Self::Deferred => "Deferred",
            Self::NotASequence => "NotASequence",
            Self::Set => "Set",
        }
    }

    /// The refusal `name` names, if any.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|refused| refused.name() == name)
    }

    /// The refusal `error` is; `None` for a variant of [`DeidError`] added since.
    pub fn of(error: &DeidError) -> Option<Self> {
        Some(match error {
            DeidError::Directory => Self::Directory,
            DeidError::Unreadable { .. } => Self::Unreadable,
            DeidError::Unrepresented { .. } => Self::Unrepresented,
            DeidError::Edit(EditError::Read(_)) => Self::EditRead,
            DeidError::Edit(_) => Self::Edit,
            DeidError::Mapping { .. } => Self::Mapping,
            DeidError::Deferred { .. } => Self::Deferred,
            DeidError::NotASequence { .. } => Self::NotASequence,
            DeidError::Set { .. } => Self::Set,
            _ => return None,
        })
    }
}

impl TryFrom<String> for Refused {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        Self::named(&name).ok_or_else(|| {
            let names: Vec<&str> = Self::ALL.iter().map(|refused| refused.name()).collect();
            format!(
                "{name:?} is no refusal of the de-identification: one of {}",
                names.join(", ")
            )
        })
    }
}

impl<'de> serde::Deserialize<'de> for Refused {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::try_from(name).map_err(serde::de::Error::custom)
    }
}

/// How the de-identification by the Basic Profile refuses `bytes` (a bare data set if `raw`),
/// read and edited as a run reads and edits them: the refusal, if it is one [`Refused`] names,
/// and the error's message. `None` where it de-identifies the file. What `scan` drafts.
pub fn refusal(bytes: &[u8], raw: bool) -> Option<(Option<Refused>, String)> {
    let (read, edit) = options(bytes, raw);
    Deidentifier::new(Profile::BASIC)
        .deidentify_bytes(bytes, &read, &edit)
        .err()
        .map(|error| (Refused::of(&error), error.to_string()))
}

/// How a run reads and edits `bytes`, a bare data set if `raw`.
fn options(bytes: &[u8], raw: bool) -> (ReadOptions, EditOptions) {
    let read = ReadOptions::new().with_allow_raw(raw);
    // As the edit check gives it: the transfer syntax the reader infers for the data set of a
    // file whose File Meta Information names none.
    let edit = match given_transfer_syntax(bytes).filter(|_| !raw) {
        Some(ts) => EditOptions::new().with_transfer_syntax(ts),
        None => EditOptions::new(),
    };
    (read, edit)
}

/// The Clean Structured Content Option, as the second run selects it.
const CLEAN_STRUCTURED_CONTENT: ProfileOption = ProfileOption::CleanStructuredContent;

/// The sequences whose items are the Content Items of a content tree the Clean Structured Content
/// Option cleans (PS3.15 §E.3.4): an SR's Content Sequence (PS3.3 §C.17.3), and the structured
/// content of other SOP Classes in an Acquisition Context Sequence (PS3.3 §C.7.6.14) or a
/// Specimen Preparation Sequence (PS3.3 §C.7.6.22). Table E.1-1 gives them `C` under the option.
const CONTENT_TREES: [Tag; 3] = [
    tags::CONTENT_SEQUENCE,
    tags::ACQUISITION_CONTEXT_SEQUENCE,
    tags::SPECIMEN_PREPARATION_SEQUENCE,
];

/// Inside a content tree, the sequences whose items are Content Items too: the children of a
/// Content Item (Content Sequence, PS3.3 §C.17.3), its modifiers (Content Item Modifier
/// Sequence, PS3.3 §10.2.1), and the steps of a specimen preparation (Specimen Preparation Step
/// Content Item Sequence, PS3.3 §C.7.6.22).
const CONTENT_ITEMS: [Tag; 3] = [
    tags::CONTENT_SEQUENCE,
    tags::CONTENT_ITEM_MODIFIER_SEQUENCE,
    tags::SPECIMEN_PREPARATION_STEP_CONTENT_ITEM_SEQUENCE,
];

/// What De-identification Method says of a copy that holds pixel data (ADR 0012).
const NOT_EXAMINED: &str = "dcmkit: pixel data not examined";

/// A de-identification run over the corpus.
pub struct Run {
    /// What the run's problems are prefixed with.
    name: &'static str,
    /// The profile of the run, as its counts name it.
    profile: &'static str,
    /// The options selected besides the Basic Profile.
    options: Options,
    /// The de-identifier of the run, through the edit and then, as the reference, in memory: its
    /// mapping gives the same replacement for the same original, so the in-memory path run after
    /// the edit writes the values the edit should have written.
    deidentifier: Deidentifier,
    /// Each original UID replaced, and its replacement.
    uids: BTreeMap<String, String>,
    /// Each replacement, and the original it replaced.
    replacements: BTreeMap<String, String>,
    deidentified: usize,
    /// Of the files de-identified, those whose output holds pixel data.
    with_pixel_data: usize,
    refused: BTreeMap<&'static str, usize>,
    changed: usize,
    /// With the Clean Structured Content Option, a de-identifier by the Basic Profile alone, with
    /// a mapping of its own: the reference that tells the content the option keeps from what the
    /// Basic Profile would keep too ([`ContentCount::kept`]).
    basic: Option<Deidentifier>,
    /// The Content Items of the content trees the Clean Structured Content Option cleans, as
    /// [`ContentCheck`] counts them.
    content: ContentCount,
    /// The time the run took, checks included.
    elapsed: Duration,
}

impl Default for Run {
    /// The run by the Basic Profile alone.
    fn default() -> Self {
        Self::new("de-identification", "the Basic Profile", Options::NONE)
    }
}

impl Run {
    /// The run by the Basic Profile with the Clean Structured Content Option (PS3.15 §E.3.4).
    pub fn clean_structured_content() -> Self {
        Self::new(
            "de-identification (Clean Structured Content)",
            "the Basic Profile with the Clean Structured Content Option",
            Options::NONE.with(CLEAN_STRUCTURED_CONTENT),
        )
    }

    fn new(name: &'static str, profile: &'static str, options: Options) -> Self {
        let selected = Profile::new(options).expect("options that go together");
        Self {
            name,
            profile,
            options,
            deidentifier: Deidentifier::new(selected),
            uids: BTreeMap::new(),
            replacements: BTreeMap::new(),
            deidentified: 0,
            with_pixel_data: 0,
            refused: BTreeMap::new(),
            changed: 0,
            basic: options
                .contains(CLEAN_STRUCTURED_CONTENT)
                .then(|| Deidentifier::new(Profile::BASIC)),
            content: ContentCount::default(),
            elapsed: Duration::ZERO,
        }
    }
}

/// The name of `error`'s refusal ([`Refused::name`]), as the summary counts it.
fn variant(error: &DeidError) -> &'static str {
    Refused::of(error).map_or("other", Refused::name)
}

impl Run {
    /// De-identifies `bytes` (a bare data set if `raw`), and checks the output; what is wrong, if
    /// anything. `refused` is the refusal the file's manifest entry expects (`expect.deid`): the
    /// file must be refused so, and is not checked further.
    pub fn check(&mut self, bytes: &[u8], raw: bool, refused: Option<Refused>) -> Vec<String> {
        // Covers: REQ-DEID-0005
        let start = Instant::now();
        let problems = self.check_file(bytes, raw, refused);
        self.elapsed += start.elapsed();
        problems
            .into_iter()
            .map(|problem| format!("{}: {problem}", self.name))
            .collect()
    }

    fn check_file(&mut self, bytes: &[u8], raw: bool, listed: Option<Refused>) -> Vec<String> {
        let (read, edit) = options(bytes, raw);
        let out = match self.deidentifier.deidentify_bytes(bytes, &read, &edit) {
            Ok(out) => out,
            Err(error) => {
                *self.refused.entry(variant(&error)).or_default() += 1;
                return match listed {
                    Some(listed) if Refused::of(&error) == Some(listed) => Vec::new(),
                    _ => vec![format!("refused, not as listed: {error}")],
                };
            }
        };
        self.deidentified += 1;
        let mut problems = Vec::new();
        if let Some(listed) = listed {
            problems.push(format!(
                "listed as refused ({}), yet de-identified",
                listed.name()
            ));
        }
        // A UID replaced comes out as UI whatever VR it was encoded with.
        let found = match changes_with(bytes, &out, &read, &edit, VrChanges::ToUi) {
            Ok(found) => found,
            Err(problem) => {
                problems.push(format!("the edit oracle: {problem}"));
                return problems;
            }
        };
        self.changed += found.len();
        let (Ok(before), Ok(after)) = (
            read_for_edit(bytes, &read, &edit),
            read_for_edit(&out, &read, &edit),
        ) else {
            problems.push("the output does not read".into());
            return problems;
        };
        let (before, after) = (&before.file.file, &after.file.file);
        problems.extend(self.as_in_memory(before, after, &found));
        // Covers: REQ-DEID-0004
        self.with_pixel_data += usize::from(holds_pixel_data(&after.dataset));
        problems.extend(pixel_data_recorded(&before.dataset, &after.dataset));
        let (by_table, content) = by_rule(bytes, &out, read, self.options, self.basic.as_mut());
        problems.extend(by_table);
        self.content.cleaned += content.cleaned;
        self.content.kept += content.kept;
        for (meta, input, output) in [
            (true, before.meta.elements(), after.meta.elements()),
            (false, &before.dataset, &after.dataset),
        ] {
            problems.extend(remains(&found, meta, input, output));
            self.pair_uids(input, output, meta, &mut problems);
        }
        problems
    }

    /// What is wrong with `found`, the elements the edit changed of `file`, and with `output`, the
    /// edit's output as the edit reads it, against what the in-memory path makes of `file`
    /// ([`Deidentifier::deidentify_file`], or for a bare data set without File Meta Information
    /// [`Deidentifier::deidentify`]) with the run's mapping, which gives the same replacements:
    /// each element changed must be one of those it changes, and each of them in `found`; and
    /// every value of `output` must be the one it gives, File Meta Information included, Group
    /// Lengths aside, which the in-memory path drops where it changes a group and the edit
    /// adjusts. Values are compared without their padding, and not by VR, which the edit keeps
    /// as read.
    fn as_in_memory(
        &mut self,
        file: &DicomFile<'_>,
        output: &DicomFile<'_>,
        found: &[Change],
    ) -> Vec<String> {
        let mut expected = file.clone();
        let done = if file.origin == Origin::Part10 || !file.meta.elements().is_empty() {
            self.deidentifier.deidentify_file(&mut expected)
        } else {
            self.deidentifier.deidentify(&mut expected.dataset)
        };
        if let Err(error) = done {
            return vec![format!(
                "the in-memory path fails where the edit does not: {error}"
            )];
        }
        let mut paths = BTreeSet::new();
        let mut problems = Vec::new();
        for (meta, before, after, written) in [
            (
                true,
                file.meta.elements(),
                expected.meta.elements(),
                output.meta.elements(),
            ),
            (false, &file.dataset, &expected.dataset, &output.dataset),
        ] {
            changed(before, after, &mut Vec::new(), meta, &mut paths);
            same_values(after, written, &mut Vec::new(), meta, &mut problems);
        }
        let edited: BTreeSet<(bool, String)> = found
            .iter()
            .filter(|change| {
                !matches!(change.path.steps().last(), Some(step) if step.tag.is_group_length())
            })
            .map(|change| (change.meta, change.path.to_string()))
            .collect();
        for (meta, path) in edited.difference(&paths) {
            problems.push(format!(
                "{path} (meta: {meta}) changed, which the in-memory path keeps"
            ));
        }
        for (meta, path) in paths.difference(&edited) {
            problems.push(format!(
                "{path} (meta: {meta}) kept, which the in-memory path changes"
            ));
        }
        problems
    }

    /// Records the UIDs of `input` replaced in `output`, element by element at the same path,
    /// value by value, of a UI element on either side (a UID encoded with another VR comes out as
    /// UI); adds to `problems` one that maps to two, or two to one.
    /// The Implementation Class UID (0002,0012) of the File Meta Information (`meta`) is the
    /// de-identifying application's own, the same for every file, and no relationship.
    fn pair_uids(
        &mut self,
        input: &Dataset<'_>,
        output: &Dataset<'_>,
        meta: bool,
        problems: &mut Vec<String>,
    ) {
        for old in input {
            if meta && old.tag == tags::IMPLEMENTATION_CLASS_UID {
                continue;
            }
            let Some(new) = output.get(old.tag) else {
                continue;
            };
            match (&old.value, &new.value) {
                (Value::Sequence(old_items), Value::Sequence(new_items)) => {
                    let pairs = align(old_items, new_items).unwrap_or_default();
                    for (old_item, new_item) in old_items.iter().zip(pairs) {
                        if let Some(new_item) = new_item.and_then(|index| new_items.get(index)) {
                            self.pair_uids(old_item, new_item, meta, problems);
                        }
                    }
                }
                (Value::Bytes(old_value), Value::Bytes(new_value))
                    if (old.vr == Vr::Ui || new.vr == Vr::Ui) && old_value != new_value =>
                {
                    // Each without the spaces and NULLs around it, as de-identification reads it.
                    let split = |value: &[u8]| -> Vec<String> {
                        String::from_utf8_lossy(value)
                            .split('\\')
                            .map(|uid| uid.trim_matches(['\0', ' ']).to_owned())
                            .collect()
                    };
                    let replacements = split(new_value);
                    for (original, replacement) in split(old_value).into_iter().zip(&replacements) {
                        if original.is_empty() || original == *replacement {
                            continue;
                        }
                        if replacements.contains(&original) {
                            problems.push(format!("{original} is left in {}", old.tag));
                        }
                        let replacement = replacement.clone();
                        let mapped = self
                            .uids
                            .entry(original.clone())
                            .or_insert(replacement.clone());
                        if *mapped != replacement {
                            problems.push(format!("{original} became {mapped} and {replacement}"));
                        }
                        let from = self
                            .replacements
                            .entry(replacement.clone())
                            .or_insert(original.clone());
                        if *from != original {
                            problems
                                .push(format!("{from} and {original} both became {replacement}"));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The counts of the run.
    pub fn print(&self) {
        let refused: Vec<String> = self
            .refused
            .iter()
            .map(|(variant, n)| format!("{n} {variant}"))
            .collect();
        let cleaned = if self.options.contains(CLEAN_STRUCTURED_CONTENT) {
            format!(
                ", {} Content Item(s) cleaned by Table E.3.4-1 and {} it does not list kept with \
                 their value",
                self.content.cleaned, self.content.kept
            )
        } else {
            String::new()
        };
        println!(
            "de-identified {} file(s) by {} through the edit in {:.1} s, {} attribute(s) \
             changed{cleaned}, {} UID(s) replaced consistently (REQ-DEID-0005), {} with pixel \
             data, and saying that it was not examined (REQ-DEID-0004); refused: {}",
            self.deidentified,
            self.profile,
            self.elapsed.as_secs_f64(),
            self.changed,
            self.uids.len(),
            self.with_pixel_data,
            if refused.is_empty() {
                "none".into()
            } else {
                refused.join(", ")
            }
        );
    }

    /// What is wrong with a run over the whole corpus: no file de-identified, so nothing checked;
    /// none with pixel data, or none without, so that what the record says of it was not checked
    /// both ways; or with the Clean Structured Content Option, no Content Item kept with its
    /// value where the Basic Profile alone does not keep it ([`ContentCount::kept`]), so that
    /// no content tree was cleaned rather than replaced: the run did no more than the Basic
    /// Profile. (Under the Basic Profile a Content Sequence is `D`: its items stay, the values
    /// of coded and numeric VRs, such as a SCOORD's Graphic Data, with them, which is why the
    /// count is against the Basic Profile's own output. Content Items cleaned by Table E.3.4-1
    /// would not tell either: the Basic Profile's dummies also replace their values.)
    pub fn vacuous(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.deidentified == 0 || self.uids.is_empty() {
            problems.push(format!(
                "{}: no file de-identified, or no UID replaced",
                self.name
            ));
        }
        if self.with_pixel_data == 0 || self.with_pixel_data == self.deidentified {
            problems.push(format!(
                "{}: {} of {} file(s) de-identified with pixel data: not some with and some \
                 without",
                self.name, self.with_pixel_data, self.deidentified
            ));
        }
        if self.options.contains(CLEAN_STRUCTURED_CONTENT) && self.content.kept == 0 {
            problems.push(format!(
                "{}: no Content Item kept with its value: no content tree cleaned",
                self.name
            ));
        }
        problems
    }
}

/// Whether `set` holds pixel data at any depth: Float Pixel Data (7FE0,0008), Double Float Pixel
/// Data (7FE0,0009) or Pixel Data (7FE0,0010), by their numbers, not as the library finds them.
fn holds_pixel_data(set: &Dataset<'_>) -> bool {
    let mut levels = vec![set];
    while let Some(level) = levels.pop() {
        for element in level {
            if element.tag.group == 0x7FE0
                && matches!(element.tag.element, 0x0008 | 0x0009 | 0x0010)
            {
                return true;
            }
            levels.extend(element.items().unwrap_or_default());
        }
    }
    false
}

/// What is wrong with what `output`, the de-identification of `input`, says of pixel data, both
/// read whole: [`NOT_EXAMINED`] must be the last value of its De-identification Method, and there
/// once more than in `input`, if `output` holds pixel data ([`holds_pixel_data`]); else neither.
/// And [`PixelDataDeclaration`] must find as much in `output`, and there what it finds in `input`
/// of what the file declares.
fn pixel_data_recorded(input: &Dataset<'_>, output: &Dataset<'_>) -> Vec<String> {
    let holds = holds_pixel_data(output);
    let methods = |set: &Dataset<'_>| -> Vec<Vec<u8>> {
        let value = trimmed_value(set, tags::DEIDENTIFICATION_METHOD).unwrap_or_default();
        value
            .split(|&b| b == b'\\')
            .map(|method| method.trim_ascii().to_vec())
            .collect()
    };
    let says = |method: &Vec<u8>| method == NOT_EXAMINED.as_bytes();
    let (before, after) = (methods(input), methods(output));
    let count = |methods: &[Vec<u8>]| methods.iter().filter(|method| says(method)).count();
    let mut problems = Vec::new();
    if after.last().is_some_and(says) != holds
        || count(&after) != count(&before) + usize::from(holds)
    {
        problems.push(format!(
            "holds pixel data: {holds}, and De-identification Method says {:?}",
            String::from_utf8_lossy(&after.join(&b'\\'))
        ));
    }
    let (old, new) = (
        PixelDataDeclaration::of(input),
        PixelDataDeclaration::of(output),
    );
    if new.present != holds
        || new.burned_in_annotation != old.burned_in_annotation
        || new.recognizable_visual_features != old.recognizable_visual_features
    {
        problems.push(format!(
            "holds pixel data: {holds}, declared as {new:?}, in the input as {old:?}"
        ));
    }
    problems
}

/// Adds to `paths` the path of each element that differs from `before` to `after` (the File
/// Meta Information if `meta`), at `path`: in one only, or of another value; a sequence of as
/// many items in both by the elements of its items. Group Lengths aside.
fn changed(
    before: &Dataset<'_>,
    after: &Dataset<'_>,
    path: &mut Vec<PathStep>,
    meta: bool,
    paths: &mut BTreeSet<(bool, String)>,
) {
    let tags: BTreeSet<_> = before.iter().chain(after.iter()).map(|e| e.tag).collect();
    for tag in tags.into_iter().filter(|tag| !tag.is_group_length()) {
        path.push(PathStep::element(tag));
        match (
            before.get(tag).map(|e| &e.value),
            after.get(tag).map(|e| &e.value),
        ) {
            (Some(Value::Sequence(old)), Some(Value::Sequence(new))) if old.len() == new.len() => {
                for (index, (old, new)) in old.iter().zip(new).enumerate() {
                    set_item(path, Some(index));
                    changed(old, new, path, meta, paths);
                    set_item(path, None);
                }
            }
            (old, new) if old == new => {}
            _ => {
                paths.insert((meta, TagPath::new(path.clone()).to_string()));
            }
        }
        path.pop();
    }
}

/// The value of `element` as compared: without its padding, by the VR of `vr`, where it has
/// bytes.
fn unpadded<'e>(vr: Vr, element: &'e DataElement<'_>) -> Option<&'e [u8]> {
    let Value::Bytes(bytes) = &element.value else {
        return None;
    };
    Some(trim_padding(vr, bytes).unwrap_or(bytes))
}

/// Whether `old` and `new` hold the same value, byte strings compared without their padding by
/// the VR of `old`.
fn same_value(old: &DataElement<'_>, new: &DataElement<'_>) -> bool {
    match (unpadded(old.vr, old), unpadded(old.vr, new)) {
        (Some(old), Some(new)) => old == new,
        _ => old.value == new.value,
    }
}

/// Adds to `problems` each element whose value differs from `expected` to `actual` (the File
/// Meta Information if `meta`), at `path`, or that only one holds; sequences item by item. Group
/// Lengths aside.
fn same_values(
    expected: &Dataset<'_>,
    actual: &Dataset<'_>,
    path: &mut Vec<PathStep>,
    meta: bool,
    problems: &mut Vec<String>,
) {
    let tags: BTreeSet<_> = expected
        .iter()
        .chain(actual.iter())
        .map(|e| e.tag)
        .collect();
    for tag in tags.into_iter().filter(|tag| !tag.is_group_length()) {
        path.push(PathStep::element(tag));
        let at = || TagPath::new(path.clone());
        match (expected.get(tag), actual.get(tag)) {
            (Some(old), Some(new)) => match (&old.value, &new.value) {
                (Value::Sequence(old_items), Value::Sequence(new_items))
                    if old_items.len() == new_items.len() =>
                {
                    for (index, (old_item, new_item)) in old_items.iter().zip(new_items).enumerate()
                    {
                        set_item(path, Some(index));
                        same_values(old_item, new_item, path, meta, problems);
                        set_item(path, None);
                    }
                }
                _ if same_value(old, new) => {}
                _ => problems.push(format!(
                    "{} (meta: {meta}) is not the value the in-memory path gives",
                    at()
                )),
            },
            (Some(_), None) => problems.push(format!(
                "{} (meta: {meta}) is missing, which the in-memory path keeps",
                at()
            )),
            (None, Some(_)) => problems.push(format!(
                "{} (meta: {meta}) is present, which the in-memory path removes",
                at()
            )),
            (None, None) => {}
        }
        path.pop();
    }
}

/// What is wrong with `output`, the de-identification of `input`, by PS3.15 Table E.1-1 and the
/// library's own table beside it, not by what the de-identification decided, with the run's
/// `options`: both read anew by [`read_file_recovering`], not as the edit reads them. At any
/// depth, File Meta Information included, Group Lengths aside: no element remains whose action is
/// `X`, private elements included (no option the runs select retains one), nor one that neither
/// table lists and the dictionary does not know; and none whose action replaces or empties it
/// (`U`, `Z`, `D`, `C`, or a combined code, under which an element may also stay if replaced or
/// emptied) holds its original value, where that was not empty. A sequence that stays under `K`,
/// `X/Z/U*` or no action is gone through item by item, and so is, with the Clean Structured
/// Content Option, a sequence of [`CONTENT_TREES`] under its `C`: the Text Value (0040,A160) of a
/// TEXT Content Item there is for Table E.3.4-1 to decide, not the library's own table.
///
/// With that option, also [`ContentCheck::by_content_rule`] of the data set, whose count of
/// Content Items comes with the problems; `basic`, a de-identifier by the Basic Profile alone,
/// makes the reference it counts kept Content Items against, in memory. Without one, or where it
/// fails, the input is its own reference, and no Content Item counts as kept.
fn by_rule(
    input: &[u8],
    output: &[u8],
    read: ReadOptions,
    options: Options,
    basic: Option<&mut Deidentifier>,
) -> (Vec<String>, ContentCount) {
    let (Ok(input), Ok(output)) = (
        read_file_recovering(input, read),
        read_file_recovering(output, read),
    ) else {
        return (
            vec!["input or output does not read for the rule check".into()],
            ContentCount::default(),
        );
    };
    let mut problems = Vec::new();
    let (input, output) = (&input.file, &output.file);
    for (before, after) in [
        (input.meta.elements(), output.meta.elements()),
        (&input.dataset, &output.dataset),
    ] {
        by_rule_in(
            before,
            after,
            options,
            Place::Outside,
            &mut Vec::new(),
            &mut problems,
        );
    }
    if !options.contains(CLEAN_STRUCTURED_CONTENT) {
        return (problems, ContentCount::default());
    }
    let mut reference = input.clone();
    let done = basic.map(|basic| {
        if input.origin == Origin::Part10 || !input.meta.elements().is_empty() {
            basic.deidentify_file(&mut reference)
        } else {
            basic.deidentify(&mut reference.dataset)
        }
    });
    let reference = match done {
        Some(Ok(())) => &reference.dataset,
        _ => &input.dataset,
    };
    let mut check = ContentCheck::new(options);
    check.by_content_rule(
        &input.dataset,
        &output.dataset,
        Some(reference),
        false,
        &mut Vec::new(),
    );
    problems.extend(check.problems);
    (problems, check.count)
}

/// Where a data set or item is, seen from the content trees the Clean Structured Content Option
/// cleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// In none.
    Outside,
    /// A Content Item of one, whose Value Type is TEXT.
    TextItem,
    /// A Content Item of one, of another Value Type or none that reads.
    OtherItem,
    /// In one, but an item of another sequence, such as a code.
    Inside,
}

/// [`by_rule`] of the data set or item `after`, at `path` and `place`, whose original is `before`.
fn by_rule_in(
    before: &Dataset<'_>,
    after: &Dataset<'_>,
    options: Options,
    place: Place,
    path: &mut Vec<PathStep>,
    problems: &mut Vec<String>,
) {
    for element in after.iter().filter(|e| !e.tag.is_group_length()) {
        path.push(PathStep::element(element.tag));
        let original = before.get(element.tag);
        let by_standard = action_for(element.tag, options);
        let by_content = place == Place::TextItem && element.tag == tags::TEXT_VALUE;
        let action = by_standard
            .or_else(|| additional_action_for(element.tag, options).filter(|_| !by_content));
        let table = if by_standard.is_some() {
            "Table E.1-1"
        } else {
            "the library's own table"
        };
        if action.is_none() && dictionary::get(element.tag).is_none() {
            problems.push(format!(
                "{} remains, which the dictionary does not know",
                TagPath::new(path.clone())
            ));
        }
        let gone_through = match action {
            None | Some(Action::Keep | Action::RemoveOrZeroOrUid) => true,
            Some(Action::Clean) => {
                options.contains(CLEAN_STRUCTURED_CONTENT) && CONTENT_TREES.contains(&element.tag)
            }
            Some(_) => false,
        };
        match (action, &element.value) {
            (Some(Action::Remove), _) => problems.push(format!(
                "{} remains, which {table} removes (X)",
                TagPath::new(path.clone())
            )),
            (_, Value::Sequence(items)) if gone_through => {
                let old: &[Dataset<'_>] = match original.map(|o| &o.value) {
                    Some(Value::Sequence(old)) => old,
                    _ => &[],
                };
                // Each item of `after`, and its original, if it has one.
                let mut originals = vec![None; items.len()];
                match align(old, items) {
                    Some(pairs) => {
                        for (old_item, index) in old.iter().zip(pairs) {
                            if let Some(slot) = index.and_then(|i| originals.get_mut(i)) {
                                *slot = Some(old_item);
                            }
                        }
                    }
                    // Items added, not removed, such as the code of this de-identification
                    // appended to the De-identification Method Code Sequence: in order.
                    None if old.len() <= items.len() => {
                        for (slot, old_item) in originals.iter_mut().zip(old) {
                            *slot = Some(old_item);
                        }
                    }
                    None => problems.push(format!(
                        "the items of {} are not those of the input, some removed",
                        TagPath::new(path.clone())
                    )),
                }
                let content = if place == Place::Outside {
                    action == Some(Action::Clean)
                } else {
                    CONTENT_ITEMS.contains(&element.tag) || action == Some(Action::Clean)
                };
                let inner = |item: &Dataset<'_>| match place {
                    _ if content && value_type(item) == Some(ValueType::Text) => Place::TextItem,
                    _ if content => Place::OtherItem,
                    Place::Outside => Place::Outside,
                    Place::TextItem | Place::OtherItem | Place::Inside => Place::Inside,
                };
                let empty = Dataset::new();
                for (index, (item, old)) in items.iter().zip(originals).enumerate() {
                    set_item(path, Some(index));
                    let place = inner(old.unwrap_or(item));
                    by_rule_in(old.unwrap_or(&empty), item, options, place, path, problems);
                    set_item(path, None);
                }
            }
            (None | Some(Action::Keep), _) => {}
            (Some(action), _) => {
                let held = original.is_some_and(|old| match &old.value {
                    Value::Bytes(_) => {
                        unpadded(old.vr, old).is_some_and(|v| !v.trim_ascii().is_empty())
                    }
                    Value::Sequence(items) => !items.is_empty(),
                    _ => true,
                });
                if held && original.is_some_and(|old| same_value(old, element)) {
                    problems.push(format!(
                        "{} keeps its original value, which {action} of {table} replaces or \
                         empties",
                        TagPath::new(path.clone())
                    ));
                }
            }
        }
        path.pop();
    }
}

/// `bytes` without the spaces and NULs that pad it at either end.
fn trimmed(bytes: &[u8]) -> &[u8] {
    let padding = |b: &u8| *b == b' ' || *b == 0;
    let start = bytes
        .iter()
        .position(|b| !padding(b))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !padding(b))
        .map_or(start, |end| end + 1);
    bytes.get(start..end).unwrap_or_default()
}

/// The value of the element `tag` of `set`, [`trimmed`], if it has bytes.
fn trimmed_value<'s>(set: &'s Dataset<'_>, tag: Tag) -> Option<&'s [u8]> {
    set.get(tag)?.value_bytes().map(trimmed)
}

/// The first item of the sequence `tag` of `set`.
fn first_item<'s, 'a>(set: &'s Dataset<'a>, tag: Tag) -> Option<&'s Dataset<'a>> {
    match &set.get(tag)?.value {
        Value::Sequence(items) => items.first(),
        _ => None,
    }
}

/// What identifies a Content Item through a de-identification that keeps it: its Relationship
/// Type (0040,A010), its Value Type (0040,A040), and the Coding Scheme Designator (0008,0102) and
/// Code Value (0008,0100) of its concept name (PS3.3 Table 10-2), none of which Table E.1-1 lists.
/// All `None` for an item of another kind.
fn item_key<'s>(item: &'s Dataset<'_>) -> [Option<&'s [u8]>; 4] {
    let name = first_item(item, tags::CONCEPT_NAME_CODE_SEQUENCE);
    [
        trimmed_value(item, tags::RELATIONSHIP_TYPE),
        trimmed_value(item, tags::VALUE_TYPE),
        name.and_then(|name| trimmed_value(name, tags::CODING_SCHEME_DESIGNATOR)),
        name.and_then(|name| trimmed_value(name, tags::CODE_VALUE)),
    ]
}

/// For each item of `before`, the index of the item of `after` it became, or `None` if it was
/// removed: `after` must be `before` with some items removed, the others in their order. Items as
/// many in both are paired in order. Otherwise each item of `before` is paired with the next item
/// of `after` if they have the same [`item_key`], else taken as removed; `None` if some item of
/// `after` is left unpaired.
///
/// Items are removed from a sequence mostly as Content Items, by the action of Table E.3.4-1 of
/// their concept name and Value Type, which are in the key: items with the same key go or stay
/// together, so pairing the first is pairing the right one. The repair of by-reference
/// relationships removes items one by one too: a by-reference Content Item, or a cell of a
/// TABLE, whose target is gone, while a sibling of the same key (no concept name, the same
/// Relationship Type) may stay; there a removed item could be paired with its kept sibling as
/// below. (Under the Clean Descriptors or
/// Modified Dates options, a `C` that finds nothing to clean can remove one item and keep another
/// of the same concept: there a removed item could be paired with its kept sibling, and the
/// checks compare the sibling with the removed item's values, not its own.)
fn align(before: &[Dataset<'_>], after: &[Dataset<'_>]) -> Option<Vec<Option<usize>>> {
    if before.len() == after.len() {
        return Some((0..before.len()).map(Some).collect());
    }
    let mut next = 0;
    let mut pairs = Vec::with_capacity(before.len());
    for item in before {
        match after.get(next) {
            Some(kept) if item_key(kept) == item_key(item) => {
                pairs.push(Some(next));
                next += 1;
            }
            _ => pairs.push(None),
        }
    }
    (next == after.len()).then_some(pairs)
}

/// The row of PS3.15 Table E.3.4-1 of the Content Item `item`: of the Coding Scheme Designator
/// and Code Value of the first item of its Concept Name Code Sequence (0040,A043), and of its
/// Value Type (0040,A040), `NUMERIC` (PS3.3 Table 10-2) read as `NUM`. `None` if the table does
/// not list it, or that cannot be read.
fn listed(item: &Dataset<'_>) -> Option<&'static ContentRule> {
    let name = first_item(item, tags::CONCEPT_NAME_CODE_SEQUENCE)?;
    let scheme = text_value(name, tags::CODING_SCHEME_DESIGNATOR)?;
    let value = text_value(name, tags::CODE_VALUE)?;
    let value_type = value_type(item)?;
    content_rules_for(scheme, value)
        .iter()
        .find(|rule| rule.value_type == value_type)
}

/// The value of the element `tag` of `set`, [`trimmed`], as text.
fn text_value<'s>(set: &'s Dataset<'_>, tag: Tag) -> Option<&'s str> {
    std::str::from_utf8(trimmed_value(set, tag)?).ok()
}

/// The Value Type (0040,A040) of the Content Item `item`, `NUMERIC` (PS3.3 Table 10-2) read as
/// `NUM`.
fn value_type(item: &Dataset<'_>) -> Option<ValueType> {
    match text_value(item, tags::VALUE_TYPE)? {
        "NUMERIC" => Some(ValueType::Num),
        code => ValueType::from_code(code),
    }
}

/// Whether a Content Item of `value_type` holds its value as a reference to an instance, in a
/// Referenced SOP Sequence (0008,1199) (PS3.3 Table 10-2, §C.18.3 to §C.18.5).
fn references(value_type: ValueType) -> bool {
    matches!(
        value_type,
        ValueType::Composite | ValueType::Image | ValueType::Waveform
    )
}

/// The attributes that hold the value of a Content Item of `value_type` (PS3.3 Table 10-2,
/// §C.18): for a reference, the Referenced SOP Sequence; empty for a CONTAINER or TABLE, whose
/// content is its children.
fn value_tags(value_type: ValueType) -> &'static [Tag] {
    match value_type {
        ValueType::Text => &[tags::TEXT_VALUE],
        ValueType::PName => &[tags::PERSON_NAME],
        ValueType::Date => &[tags::DATE],
        ValueType::Time => &[tags::TIME],
        ValueType::DateTime => &[tags::DATE_TIME],
        ValueType::UidRef => &[tags::UID],
        ValueType::Code => &[tags::CONCEPT_CODE_SEQUENCE],
        // The SR's Measured Value Sequence (PS3.3 §C.18.1), or the Content Item Macro's
        // attributes (PS3.3 Table 10-2).
        ValueType::Num => &[
            tags::MEASURED_VALUE_SEQUENCE,
            tags::NUMERIC_VALUE,
            tags::FLOATING_POINT_VALUE,
            tags::RATIONAL_NUMERATOR_VALUE,
            tags::RATIONAL_DENOMINATOR_VALUE,
        ],
        ValueType::Composite | ValueType::Image | ValueType::Waveform => {
            &[tags::REFERENCED_SOP_SEQUENCE]
        }
        ValueType::Scoord | ValueType::Scoord3d => &[tags::GRAPHIC_DATA],
        ValueType::Tcoord => &[
            tags::REFERENCED_SAMPLE_POSITIONS,
            tags::REFERENCED_TIME_OFFSETS,
            tags::REFERENCED_DATE_TIME,
        ],
        _ => &[],
    }
}

/// Adds to `out` every value of `element` [`trimmed`], at any depth, but empty ones; of a
/// reference, only the Referenced SOP Instance UIDs (0008,1155), value by value, the class kept
/// as it is.
fn leaves(element: &DataElement<'_>, reference: bool, out: &mut Vec<Vec<u8>>) {
    match &element.value {
        Value::Sequence(items) => {
            for item in items {
                for element in item {
                    leaves(element, reference, out);
                }
            }
        }
        _ if reference && element.tag != tags::REFERENCED_SOP_INSTANCE_UID => {}
        _ => {
            let Some(bytes) = element.value_bytes() else {
                return;
            };
            let values: Vec<&[u8]> = if reference {
                bytes.split(|&b| b == b'\\').collect()
            } else {
                vec![bytes]
            };
            out.extend(
                values
                    .into_iter()
                    .map(trimmed)
                    .filter(|value| !value.is_empty())
                    .map(<[u8]>::to_vec),
            );
        }
    }
}

/// The value of the Content Item `item` of `value_type`: [`leaves`] of its [`value_tags`].
fn content_value(item: &Dataset<'_>, value_type: ValueType) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for &tag in value_tags(value_type) {
        if let Some(element) = item.get(tag) {
            leaves(element, references(value_type), &mut out);
        }
    }
    out
}

/// The check of the content trees by PS3.15 Table E.3.4-1 alone
/// ([`ContentCheck::by_content_rule`]): the run's `options`, which select the Clean Structured
/// Content Option, and what it finds.
struct ContentCheck {
    options: Options,
    problems: Vec<String>,
    count: ContentCount,
}

/// The items of `after`'s sequence `tag`, for each item of `items`: the one it became, or `None`
/// if it was removed, as [`align`] pairs them; `None` if they do not align.
fn paired<'s, 'a>(
    items: &[Dataset<'_>],
    after: Option<&'s Dataset<'a>>,
    tag: Tag,
) -> Option<Vec<Option<&'s Dataset<'a>>>> {
    let left: &[Dataset<'a>] = match after.and_then(|after| after.get(tag)).map(|e| &e.value) {
        Some(Value::Sequence(left)) => left,
        _ => &[],
    };
    let pairs = align(items, left)?;
    Some(
        pairs
            .into_iter()
            .map(|pair| pair.and_then(|i| left.get(i)))
            .collect(),
    )
}

impl ContentCheck {
    fn new(options: Options) -> Self {
        Self {
            options,
            problems: Vec::new(),
            count: ContentCount::default(),
        }
    }

    /// What is wrong with `after`, the de-identification of the data set or item `before`, at
    /// `path`, by PS3.15 Table E.3.4-1 alone: what [`content_item`](Self::content_item) finds of
    /// each Content Item of the content trees ([`CONTENT_TREES`] under its `C`, and inside them
    /// [`CONTENT_ITEMS`]), at any depth; `tree` if `before` is inside one. `basic` is what the
    /// Basic Profile alone makes of `before` (`None`: removed), for [`ContentCount::kept`].
    ///
    /// The items of a sequence are paired with those left of them by [`align`]: an item paired
    /// with none was removed, its children with it. Where the items of a content tree do not
    /// align, that is a problem; elsewhere, the items are not gone into. Where those the Basic
    /// Profile leaves do not align, each item is its own reference, so that none counts as kept.
    fn by_content_rule(
        &mut self,
        before: &Dataset<'_>,
        after: &Dataset<'_>,
        basic: Option<&Dataset<'_>>,
        tree: bool,
        path: &mut Vec<PathStep>,
    ) {
        for element in before {
            let Value::Sequence(items) = &element.value else {
                continue;
            };
            let tag = element.tag;
            let content = if tree {
                CONTENT_ITEMS.contains(&tag)
            } else {
                CONTENT_TREES.contains(&tag) && action_for(tag, self.options) == Some(Action::Clean)
            };
            path.push(PathStep::element(tag));
            let Some(pairs) = paired(items, Some(after), tag) else {
                if content {
                    self.problems.push(format!(
                        "the Content Items of {} are not those of the input, some removed",
                        TagPath::new(path.clone())
                    ));
                }
                path.pop();
                continue;
            };
            let references = paired(items, basic, tag);
            for (index, (item, pair)) in items.iter().zip(pairs).enumerate() {
                let reference = match &references {
                    Some(references) => references.get(index).copied().flatten(),
                    None => Some(item),
                };
                set_item(path, Some(index));
                if content {
                    self.content_item(item, pair, reference, path);
                }
                if let Some(pair) = pair {
                    self.by_content_rule(item, pair, reference, tree || content, path);
                }
                set_item(path, None);
            }
            path.pop();
        }
    }

    /// What is wrong with `after`, the de-identification of the Content Item `before`, at `path`
    /// (`None`: removed), by its row of PS3.15 Table E.3.4-1, if the table lists it with an action
    /// other than `K`: under an action that only removes or empties (`X`, `Z`, `X/Z`, `X/Z/U*`),
    /// which removes the Content Item, it is gone; under another (`D`, `X/D`, `C`), it is gone or
    /// its value ([`content_value`]) is not its original — of a reference, it refers to none of
    /// the instances it referred to. A `C` is held to that: a value it cleans is not the original,
    /// and where nothing cleans it, the Basic Profile's action replaces or removes it.
    ///
    /// Counts in [`ContentCount::cleaned`] an item gone, or whose value is not its original; and
    /// in [`ContentCount::kept`] an item the table does not list, or lists with `K`, left with its
    /// value as it was, where it had one and `basic`, what the Basic Profile alone makes of the
    /// item (`None`: removed), does not keep it.
    fn content_item(
        &mut self,
        before: &Dataset<'_>,
        after: Option<&Dataset<'_>>,
        basic: Option<&Dataset<'_>>,
        path: &[PathStep],
    ) {
        let rule = listed(before).filter(|rule| rule.action(self.options) != Action::Keep);
        let Some(rule) = rule else {
            let kept = after
                .zip(value_type(before))
                .is_some_and(|(after, value_type)| {
                    let original = content_value(before, value_type);
                    !original.is_empty()
                        && content_value(after, value_type) == original
                        && basic.is_none_or(|basic| content_value(basic, value_type) != original)
                });
            if kept {
                self.count.kept += 1;
            }
            return;
        };
        let action = rule.action(self.options);
        let Some(after) = after else {
            self.count.cleaned += 1;
            return;
        };
        let concept = format!(
            "{} ({}, {}, \"{}\", {})",
            TagPath::new(path.to_vec()),
            rule.code.scheme,
            rule.code.value,
            rule.code.meaning,
            rule.value_type.as_str()
        );
        let removes = matches!(
            action,
            Action::Remove | Action::Zero | Action::RemoveOrZero | Action::RemoveOrZeroOrUid
        );
        if removes {
            self.problems.push(format!(
                "{concept} remains, which Table E.3.4-1 removes ({action})"
            ));
            return;
        }
        let original = content_value(before, rule.value_type);
        if original.is_empty() {
            return;
        }
        let now = content_value(after, rule.value_type);
        let kept = if references(rule.value_type) {
            original.iter().any(|uid| now.contains(uid))
        } else {
            now == original
        };
        if kept {
            self.problems.push(format!(
                "{concept} keeps its original value, which Table E.3.4-1's {action} replaces"
            ));
        } else {
            self.count.cleaned += 1;
        }
    }
}

/// The Content Items [`ContentCheck`] counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ContentCount {
    /// Those that Table E.3.4-1 lists with an action other than `K`, removed or given another
    /// value.
    cleaned: usize,
    /// Those that the table does not list, or lists with `K`, kept with their value as it was,
    /// where the Basic Profile alone does not keep it: content the option keeps, and the Basic
    /// Profile would not.
    kept: usize,
}

/// Whether `vr` holds text the search looks at: a character-string VR, UI, or UN.
fn searched(vr: Vr) -> bool {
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
            | Vr::Un
    )
}

/// The value of `element` without its padding, if the search looks at it.
fn text<'e>(element: &'e DataElement<'_>) -> Option<&'e [u8]> {
    let bytes = element.value_bytes()?;
    searched(element.vr).then(|| trim_padding(element.vr, bytes).unwrap_or(bytes))
}

/// Every value of `set` the search looks at, at every depth, each followed by a separator.
fn all_text(set: &Dataset<'_>, out: &mut Vec<u8>) {
    for element in set {
        element_text(element, out);
    }
}

/// [`all_text`] of one element.
fn element_text(element: &DataElement<'_>, out: &mut Vec<u8>) {
    if let Value::Sequence(items) = &element.value {
        items.iter().for_each(|item| all_text(item, out));
    } else if let Some(value) = text(element) {
        out.extend_from_slice(value);
        out.push(0);
    }
}

/// Sets which item the last step of `path` goes into: `Some` to go into one, `None` to come back
/// out to the element.
fn set_item(path: &mut [PathStep], item: Option<usize>) {
    if let Some(last) = path.last_mut() {
        last.item = item;
    }
}

/// Whether `path` is the element `outer` names, or inside it: `outer`'s steps lead to it, the
/// last into any of its items.
fn within(path: &[PathStep], outer: &[PathStep]) -> bool {
    let Some((last, inner)) = outer.split_last() else {
        return true;
    };
    path.get(inner.len())
        .is_some_and(|step| step.tag == last.tag && (last.item.is_none() || step.item == last.item))
        && path.starts_with(inner)
}

/// The top-level attributes in which a de-identification records itself, with values the
/// standard defines rather than values of the input. Their values are no leak, original or new,
/// so the search leaves them out: [`refine`] counts none gone or written, and [`left_text`] does
/// not search them.
const RECORDED: &[Tag] = &[
    // `YES` (PS3.15 §E.1.1).
    tags::PATIENT_IDENTITY_REMOVED,
    // Appended to, the earlier values kept on purpose, the profile and options named by CID 7050
    // (PS3.15 §E.1.1).
    tags::DEIDENTIFICATION_METHOD,
    tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE,
    // `REMOVED`, `MODIFIED` or `UNMODIFIED` (PS3.15 §E.2, §E.3.6).
    tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED,
];

/// Whether `steps` lead to one of the attributes in [`RECORDED`], or into one.
fn recorded(steps: &[PathStep]) -> bool {
    steps
        .first()
        .is_some_and(|step| RECORDED.contains(&step.tag))
}

/// The elements `found` names (in the File Meta Information if `meta`), as paths: those removed
/// or replaced, in `input` (`gone`), and those replaced or inserted, in `output` (`written`).
/// The attributes in which the de-identification records itself ([`RECORDED`]) are neither:
/// their values are defined by the standard, not the input's.
///
/// A sequence the oracle finds replaced as a whole because it holds fewer items than it did,
/// some removed, is compared item by item instead, the items left paired with their originals by
/// [`align`] ([`diff_elements`]): the elements of a removed item are gone, and of an item left,
/// those that differ are gone and written, each at its own path in input and output. So what a
/// kept item kept, such as the concept names of the Content Items the Clean Structured Content
/// Option leaves, is kept, not written.
fn refine(
    found: &[Change],
    meta: bool,
    input: &Dataset<'_>,
    output: &Dataset<'_>,
) -> (Vec<TagPath>, Vec<TagPath>) {
    let (mut gone, mut written) = (Vec::new(), Vec::new());
    for change in found.iter().filter(|change| change.meta == meta) {
        let steps = change.path.steps();
        match change.kind {
            ChangeKind::Removed => gone.push(change.path.clone()),
            ChangeKind::Inserted => written.push(change.path.clone()),
            ChangeKind::Replaced => {
                match (input.get_path(&change.path), output.get_path(&change.path)) {
                    (Some(old), Some(new)) => diff_elements(
                        old,
                        new,
                        &mut steps.to_vec(),
                        &mut steps.to_vec(),
                        &mut gone,
                        &mut written,
                    ),
                    _ => {
                        gone.push(change.path.clone());
                        written.push(change.path.clone());
                    }
                }
            }
        }
    }
    gone.retain(|path| !recorded(path.steps()));
    written.retain(|path| !recorded(path.steps()));
    (gone, written)
}

/// Adds the element `old`, at `in_path` in the input, to `gone`, and `new`, what it became at
/// `out_path` in the output, to `written`, if they differ: a sequence of items that [`align`]
/// pairs item by item, each item removed with all its elements gone.
fn diff_elements(
    old: &DataElement<'_>,
    new: &DataElement<'_>,
    in_path: &mut Vec<PathStep>,
    out_path: &mut Vec<PathStep>,
    gone: &mut Vec<TagPath>,
    written: &mut Vec<TagPath>,
) {
    let pairs = match (&old.value, &new.value) {
        (Value::Sequence(old_items), Value::Sequence(new_items)) => {
            align(old_items, new_items).map(|pairs| (old_items, new_items, pairs))
        }
        _ => None,
    };
    let Some((old_items, new_items, pairs)) = pairs else {
        if old.value != new.value {
            gone.push(TagPath::new(in_path.clone()));
            written.push(TagPath::new(out_path.clone()));
        }
        return;
    };
    for (index, (old_item, pair)) in old_items.iter().zip(pairs).enumerate() {
        set_item(in_path, Some(index));
        match pair.and_then(|i| Some((i, new_items.get(i)?))) {
            Some((pair, new_item)) => {
                set_item(out_path, Some(pair));
                let tags: BTreeSet<Tag> = old_item
                    .iter()
                    .chain(new_item.iter())
                    .map(|e| e.tag)
                    .collect();
                for tag in tags {
                    in_path.push(PathStep::element(tag));
                    out_path.push(PathStep::element(tag));
                    match (old_item.get(tag), new_item.get(tag)) {
                        (Some(old), Some(new)) => {
                            diff_elements(old, new, in_path, out_path, gone, written);
                        }
                        (Some(_), None) => gone.push(TagPath::new(in_path.clone())),
                        (None, Some(_)) => written.push(TagPath::new(out_path.clone())),
                        (None, None) => {}
                    }
                    in_path.pop();
                    out_path.pop();
                }
                set_item(out_path, None);
            }
            None => {
                for element in old_item {
                    in_path.push(PathStep::element(element.tag));
                    gone.push(TagPath::new(in_path.clone()));
                    in_path.pop();
                }
            }
        }
        set_item(in_path, None);
    }
}

/// What is wrong with `output`: an original value of an element `found` removed or replaced in
/// `input` (the File Meta Information if `meta`), as [`refine`] finds them, that is a value the
/// edit wrote, or is left among its values where no element kept in `input` holds it. The values
/// in which the de-identification records itself ([`RECORDED`]) are neither: an original
/// `REMOVED`, say, is not left in Longitudinal Temporal Information Modified (0028,0303).
fn remains(found: &[Change], meta: bool, input: &Dataset<'_>, output: &Dataset<'_>) -> Vec<String> {
    let (gone, written) = refine(found, meta, input, output);
    let mut originals = Vec::new();
    for path in &gone {
        if let Some(element) = input.get_path(path) {
            let mut values = Vec::new();
            element_text(element, &mut values);
            originals.extend(
                values
                    .split(|&b| b == 0)
                    .filter(|value| value.len() >= 4)
                    .map(|value| (path.to_string(), value.to_vec())),
            );
        }
    }
    if originals.is_empty() {
        return Vec::new();
    }
    let mut kept = Vec::new();
    kept_text(input, &mut Vec::new(), &gone, &mut kept);
    let mut left = Vec::new();
    left_text(output, &mut Vec::new(), &written, &mut left);
    // What the edit wrote, value by value: a replacement must not be an original.
    let mut new_values = BTreeSet::new();
    for path in &written {
        if let Some(element) = output.get_path(path) {
            let mut values = Vec::new();
            element_text(element, &mut values);
            for value in values.split(|&b| b == 0) {
                new_values.extend(
                    value
                        .split(|&b| b == b'\\')
                        .map(|v| v.trim_ascii().to_vec()),
                );
            }
        }
    }
    let mut problems = Vec::new();
    for (path, value) in originals {
        // Each of its values of 4 bytes or more, without the spaces around it: one the edit
        // wrote, or one left elsewhere that no element kept held.
        let mut values = value
            .split(|&b| b == b'\\')
            .map(<[u8]>::trim_ascii)
            .filter(|v| v.len() >= 4);
        if values.any(|v| new_values.contains(v) || (contains(&left, v) && !contains(&kept, v))) {
            let mut problem = String::new();
            let _ = write!(
                problem,
                "the original value of {path}, {:?}, is left",
                String::from_utf8_lossy(&value)
            );
            problems.push(problem);
        }
    }
    problems
}

/// The values of `set`, at `path`, of the elements not among `gone`, nor inside one.
fn kept_text(set: &Dataset<'_>, path: &mut Vec<PathStep>, gone: &[TagPath], out: &mut Vec<u8>) {
    for element in set {
        path.push(PathStep::element(element.tag));
        if !gone.iter().any(|gone| gone.steps() == path.as_slice()) {
            if let Value::Sequence(items) = &element.value {
                for (index, item) in items.iter().enumerate() {
                    set_item(path, Some(index));
                    kept_text(item, path, gone, out);
                    set_item(path, None);
                }
            } else if let Some(value) = text(element) {
                out.extend_from_slice(value);
                out.push(0);
            }
        }
        path.pop();
    }
}

/// The values of `set`, at `path`, the search looks at: every one but those the edit wrote, in
/// `written`, which are new — dummies and UIDs, among whose digits a short original can turn up
/// by chance, each compared whole with the originals instead — and those in which the
/// de-identification records itself ([`RECORDED`]), whether written or kept from an earlier one.
fn left_text(set: &Dataset<'_>, path: &mut Vec<PathStep>, written: &[TagPath], out: &mut Vec<u8>) {
    for element in set {
        path.push(PathStep::element(element.tag));
        if recorded(path) {
            path.pop();
            continue;
        }
        let new = written.iter().any(|written| within(path, written.steps()));
        if let Value::Sequence(items) = &element.value {
            for (index, item) in items.iter().enumerate() {
                set_item(path, Some(index));
                left_text(item, path, written, out);
                set_item(path, None);
            }
        } else if let Some(value) = text(element).filter(|_| !new) {
            out.extend_from_slice(value);
            out.push(0);
        }
        path.pop();
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use dcmkit::core::{Tag, Vr};
    use dcmkit::deid::{Deidentifier, Options, Profile, ProfileOption};
    use dcmkit::dictionary::{tags, uids};
    use dcmkit::encoding::TransferSyntax;
    use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, Value};
    use dcmkit::parser::{EditOptions, ReadOptions, WriteOptions, write_file};

    use dcmkit::parser::{PathStep, TagPath};
    use dcmkit_edit_oracle::{Change, ChangeKind};

    use super::{
        ContentCheck, ContentCount, NOT_EXAMINED, Refused, Run, align, by_rule, by_rule_in,
        pixel_data_recorded, refusal, remains, same_values,
    };

    const STRUCTURED: Options = Options::NONE.with(ProfileOption::CleanStructuredContent);

    /// The seeds, each with whether it is a bare data set.
    fn seeds() -> Vec<(String, Vec<u8>, bool)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
        let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        entries
            .map(|entry| entry.expect("a seed").path())
            .map(|path| {
                let bytes = std::fs::read(&path).expect("a readable seed");
                let raw = !dcmkit_edit_oracle::is_part10(&bytes);
                (path.display().to_string(), bytes, raw)
            })
            .collect()
    }

    /// A Content Item of `value_type` named by the concept `(scheme, value)`, holding `text` in
    /// `tag`, if any.
    fn item(
        value_type: &str,
        concept: (&str, &str),
        value: Option<(Tag, &str)>,
    ) -> Dataset<'static> {
        let mut name = Dataset::new();
        name.set_str(tags::CODE_VALUE, concept.1).unwrap();
        name.set_str(tags::CODING_SCHEME_DESIGNATOR, concept.0)
            .unwrap();
        name.set_str(tags::CODE_MEANING, "a concept meaning")
            .unwrap();
        let mut item = Dataset::new();
        item.set_str(tags::RELATIONSHIP_TYPE, "CONTAINS").unwrap();
        item.set_str(tags::VALUE_TYPE, value_type).unwrap();
        item.set_sequence(tags::CONCEPT_NAME_CODE_SEQUENCE, vec![name])
            .unwrap();
        if let Some((tag, value)) = value {
            if tag == tags::UID {
                item.set_uid(tag, value).unwrap();
            } else {
                item.set_str(tag, value).unwrap();
            }
        }
        item
    }

    /// Subject UID (DCM 121028), a UIDREF that Table E.3.4-1 removes.
    fn subject_uid(uid: &str) -> Dataset<'static> {
        item("UIDREF", ("DCM", "121028"), Some((tags::UID, uid)))
    }

    /// A TEXT Content Item the table does not list.
    fn note(text: &str) -> Dataset<'static> {
        item("TEXT", ("99TEST", "NOTE"), Some((tags::TEXT_VALUE, text)))
    }

    /// A data set whose Content Sequence holds `content`.
    fn tree(content: Vec<Dataset<'static>>) -> Dataset<'static> {
        let mut set = Dataset::new();
        set.set_sequence(tags::CONTENT_SEQUENCE, content).unwrap();
        set
    }

    /// A SCOORD Content Item the table does not list: its Graphic Data (0070,0022), of VR FL, is
    /// one the Basic Profile keeps inside a Content Sequence it gives dummies (`D`).
    fn scoord() -> Dataset<'static> {
        let mut item = item("SCOORD", ("99TEST", "OUTLINE"), None);
        item.set_str(tags::GRAPHIC_TYPE, "POINT").unwrap();
        let point: Vec<u8> = [12.5f32, 7.25]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        item.insert(DataElement::bytes(tags::GRAPHIC_DATA, Vr::Fl, point));
        item
    }

    /// A Comprehensive SR file, in Explicit VR Little Endian, whose content Table E.3.4-1 acts
    /// on: Content Items it removes (`X`) and gives dummies (`D`), among others it does not list,
    /// nested in a CONTAINER, and in an Acquisition Context Sequence.
    fn report() -> Vec<u8> {
        let mut set = Dataset::new();
        set.set_uid(tags::SOP_CLASS_UID, uids::COMPREHENSIVE_SR_STORAGE)
            .unwrap();
        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1")
            .unwrap();
        set.set_str(tags::PATIENT_ID, "PAT-0001").unwrap();
        set.set_str(tags::VALUE_TYPE, "CONTAINER").unwrap();
        let mut finding = item("CONTAINER", ("99TEST", "FINDING"), None);
        finding
            .set_sequence(
                tags::CONTENT_SEQUENCE,
                vec![
                    item(
                        "TEXT",
                        ("DCM", "121022"),
                        Some((tags::TEXT_VALUE, "ACC-1717")),
                    ),
                    note("seen in the left lobe"),
                    item(
                        "PNAME",
                        ("DCM", "121008"),
                        Some((tags::PERSON_NAME, "Doe^Jane")),
                    ),
                ],
            )
            .unwrap();
        set.set_sequence(
            tags::CONTENT_SEQUENCE,
            vec![
                subject_uid("1.2.826.0.1.3680043.2.1125.9"),
                finding,
                note("no change since the last study"),
                scoord(),
            ],
        )
        .unwrap();
        set.set_sequence(
            tags::ACQUISITION_CONTEXT_SEQUENCE,
            vec![
                note("supine"),
                item(
                    "TEXT",
                    ("DCM", "121020"),
                    Some((tags::TEXT_VALUE, "PLACER-42")),
                ),
            ],
        )
        .unwrap();
        let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
        write_file(
            &file,
            TransferSyntax::ExplicitVrLittleEndian,
            WriteOptions::new(),
        )
        .unwrap()
        .bytes
    }

    /// The check by the rule table alone finds an input left as it is: what it reads is not the
    /// decisions under test.
    #[test]
    fn the_rule_check_finds_a_file_not_de_identified() {
        for options in [Options::NONE, STRUCTURED] {
            let found = seeds()
                .iter()
                .filter(|(_, bytes, raw)| {
                    let read = ReadOptions::new().with_allow_raw(*raw);
                    by_rule(bytes, bytes, read, options, None)
                        .0
                        .iter()
                        .any(|problem| problem.contains("keeps its original value"))
                })
                .count();
            assert!(found > 0, "no seed left as it is is found");
        }
    }

    /// The check knows the library's own table and the attributes the dictionary does not know, at
    /// any depth: it finds both in a de-identification by Table E.1-1 alone, and neither in one by
    /// the default.
    #[test]
    fn the_rule_check_goes_beyond_the_standards_table() {
        let mut item = Dataset::new();
        item.set_str(tags::SEGMENT_LABEL, "Liver of Mr. Doe")
            .unwrap();
        item.set_str(tags::SEGMENT_DESCRIPTION, "Liver of Mr. Doe")
            .unwrap();
        item.insert(DataElement::bytes(
            Tag::new(0x0062, 0xFFF0),
            Vr::Un,
            &b"Doe^John"[..],
        ));
        let mut set = Dataset::new();
        set.set_uid(tags::SOP_CLASS_UID, uids::SEGMENTATION_STORAGE)
            .unwrap();
        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.8")
            .unwrap();
        set.set_uid(
            tags::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE,
            "1.2.826.0.1.3680043.2.1125.7",
        )
        .unwrap();
        set.set_sequence(tags::SEGMENT_SEQUENCE, vec![item])
            .unwrap();
        let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
        let explicit = TransferSyntax::ExplicitVrLittleEndian;
        let bytes = write_file(&file, explicit, WriteOptions::new())
            .unwrap()
            .bytes;
        let read = ReadOptions::new();
        let problems = |profile: Profile| {
            let out = Deidentifier::new(profile)
                .deidentify_bytes(&bytes, &read, &EditOptions::new())
                .unwrap();
            by_rule(&bytes, &out, read, Options::NONE, None).0
        };
        assert_eq!(problems(Profile::BASIC), Vec::<String>::new());
        let found = problems(Profile::BASIC.table_only()).join("\n");
        for problem in [
            "(0020,0242) keeps its original value, which U of the library's own table",
            "(0062,0002)[0].(0062,0005) keeps its original value, which D of the library's own table",
            "(0062,0002)[0].(0062,0006) remains, which the library's own table removes",
            "(0062,0002)[0].(0062,FFF0) remains, which the dictionary does not know",
        ] {
            assert!(found.contains(problem), "{problem}\nin\n{found}");
        }
        assert_eq!(found.lines().count(), 4, "{found}");
    }

    /// The check knows where the library's row of Text Value acts: outside the content trees of the
    /// option, and inside one only on an item of a sequence that is not gone through as content.
    #[test]
    fn the_rule_check_finds_a_text_value_left_outside_a_content_tree() {
        let mut set = tree(vec![note("Mr. Doe is allergic")]);
        set.set_uid(tags::SOP_CLASS_UID, uids::COMPREHENSIVE_SR_STORAGE)
            .unwrap();
        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.9")
            .unwrap();
        let mut inner = Dataset::new();
        inner
            .set_sequence(tags::PROTOCOL_CONTEXT_SEQUENCE, vec![note("Mr. Doe")])
            .unwrap();
        let mut coded = item("CODE", ("99TEST", "KIND"), None);
        coded
            .set_sequence(tags::CONCEPT_CODE_SEQUENCE, vec![inner.clone()])
            .unwrap();
        set.push_item(tags::CONTENT_SEQUENCE, coded).unwrap();
        // A Text Value where the Value Type has none.
        let stray = item(
            "NUM",
            ("99TEST", "SIZE"),
            Some((tags::TEXT_VALUE, "Mr. Doe")),
        );
        set.push_item(tags::CONTENT_SEQUENCE, stray).unwrap();
        set.set_sequence(tags::PERFORMED_PROTOCOL_CODE_SEQUENCE, vec![inner])
            .unwrap();
        let bytes = write_file(
            &DicomFile::new(FileMeta::new(Dataset::new()), set),
            TransferSyntax::ExplicitVrLittleEndian,
            WriteOptions::new(),
        )
        .unwrap()
        .bytes;
        let read = ReadOptions::new();
        let options = STRUCTURED;
        let profile = Profile::new(options).unwrap();
        let problems = |profile: Profile| {
            let out = Deidentifier::new(profile)
                .deidentify_bytes(&bytes, &read, &EditOptions::new())
                .unwrap();
            by_rule(&bytes, &out, read, options, None).0
        };
        assert_eq!(problems(profile), Vec::<String>::new());
        let found = problems(profile.table_only());
        assert_eq!(found.len(), 3, "{found:?}");
        for (problem, path) in found.iter().zip([
            "(0040,0260)[0].(0040,0440)[0].(0040,A160) keeps",
            "(0040,A730)[1].(0040,A168)[0].(0040,0440)[0].(0040,A160) keeps",
            "(0040,A730)[2].(0040,A160) keeps",
        ]) {
            assert!(problem.starts_with(path), "{problem}");
        }
    }

    /// A count of Content Items.
    fn counted(cleaned: usize, kept: usize) -> ContentCount {
        ContentCount { cleaned, kept }
    }

    /// Person Observer Name (DCM 121008), a PNAME that Table E.3.4-1 gives a dummy.
    fn observer(name: &str) -> Dataset<'static> {
        item("PNAME", ("DCM", "121008"), Some((tags::PERSON_NAME, name)))
    }

    /// The check by Table E.3.4-1 alone finds a Content Item it lists with `X` left, whatever its
    /// value, and one listed with `D` whose value is kept, at any depth; and counts one removed,
    /// or given another value, and one it does not list kept with its value where the Basic
    /// Profile's reference does not keep it.
    #[test]
    fn the_content_rule_check_finds_a_listed_concept_left() {
        let check_against = |before: &Dataset<'_>, after: &Dataset<'_>, basic: &Dataset<'_>| {
            let mut check = ContentCheck::new(STRUCTURED);
            check.by_content_rule(before, after, Some(basic), false, &mut Vec::new());
            (check.problems, check.count)
        };
        // A reference without the items: the Basic Profile keeps none of them.
        let check = |before: &Dataset<'_>, after: &Dataset<'_>| {
            check_against(before, after, &Dataset::new())
        };
        let uid = "1.2.826.0.1.3680043.2.1125.9";
        let input = tree(vec![subject_uid(uid), observer("Doe^Jane"), note("kept")]);
        let (problems, count) = check(&input, &input);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("Subject UID"), "{problems:?}");
        assert!(problems[0].contains("remains"), "{problems:?}");
        assert!(problems[1].contains("Person Observer Name"), "{problems:?}");
        assert!(
            problems[1].contains("keeps its original value"),
            "{problems:?}"
        );
        assert_eq!(count, counted(0, 1));
        // The Basic Profile keeping the note too: not counted.
        assert_eq!(check_against(&input, &input, &input).1, counted(0, 0));

        // Removed, and given another name.
        let cleaned = tree(vec![observer("Roe^Richard"), note("kept")]);
        assert_eq!(check(&input, &cleaned), (vec![], counted(2, 1)));
        // An item under `X` left with another value, or without one, is left all the same.
        let other = tree(vec![
            subject_uid("2.25.1"),
            observer("Roe^Richard"),
            note("x"),
        ]);
        let (problems, count) = check(&input, &other);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("remains"), "{problems:?}");
        assert_eq!(count, counted(1, 0));
        let empty = tree(vec![item("UIDREF", ("DCM", "121028"), None)]);
        let (problems, _) = check(&empty, &empty);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("remains"), "{problems:?}");

        // Without the option, the content trees are not gone into.
        let mut basic = ContentCheck::new(Options::NONE);
        basic.by_content_rule(&input, &input, None, false, &mut Vec::new());
        assert_eq!((basic.problems.len(), basic.count), (0, counted(0, 0)));

        // Nested in a CONTAINER the table does not list, after an item removed.
        let mut container = item("CONTAINER", ("99TEST", "FINDING"), None);
        container
            .set_sequence(tags::CONTENT_SEQUENCE, vec![subject_uid(uid)])
            .unwrap();
        let nested = tree(vec![subject_uid(uid), container]);
        let mut left = nested.clone();
        left.remove_item(tags::CONTENT_SEQUENCE, 0).unwrap();
        let (problems, count) = check(&nested, &left);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("(0040,A730)[1].(0040,A730)[0]"),
            "{problems:?}"
        );
        assert_eq!(count, counted(1, 0));

        // The note's text is not what pairs it; the Subject UID left as the note removed.
        let input = tree(vec![subject_uid(uid), note("kept")]);
        let (problems, _) = check(&input, &tree(vec![note("other")]));
        assert_eq!(problems, Vec::<String>::new());
        let (problems, _) = check(&input, &tree(vec![subject_uid(uid)]));
        assert!(problems[0].contains("remains"), "{problems:?}");
        // Items left that are not those of the input, some removed.
        let more = tree(vec![note("x"), note("y"), note("z")]);
        let (problems, _) = check(&input, &more);
        assert!(
            problems[0].contains("not those of the input"),
            "{problems:?}"
        );
    }

    /// A sequence the oracle finds replaced whole, items of it removed, is compared item by item:
    /// what an item left kept is not an original left, a removed item's value is.
    #[test]
    fn a_sequence_with_items_removed_is_compared_item_by_item() {
        let uid = "1.2.826.0.1.3680043.2.1125.9";
        let input = tree(vec![subject_uid(uid), note("kept as it was")]);
        let found = [Change {
            path: TagPath::new(vec![PathStep::element(tags::CONTENT_SEQUENCE)]),
            meta: false,
            kind: ChangeKind::Replaced,
        }];
        let left = tree(vec![note("kept as it was")]);
        assert_eq!(remains(&found, false, &input, &left), Vec::<String>::new());
        let leaked = tree(vec![note(uid)]);
        let problems = remains(&found, false, &input, &leaked);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("(0040,A730)[0].(0040,A124)"),
            "{problems:?}"
        );
    }

    /// An original that is one of the values in which a de-identification records itself, such as
    /// a Patient's Name `REMOVED` from an earlier one, is no leak, whether the edit wrote the
    /// record or the input held it; the same name left in an attribute the edit did not touch is.
    #[test]
    fn an_original_the_record_holds_is_not_left() {
        let changed = |tag| Change {
            path: TagPath::new(vec![PathStep::element(tag)]),
            meta: false,
            kind: ChangeKind::Replaced,
        };
        let inserted = |tag| Change {
            kind: ChangeKind::Inserted,
            ..changed(tag)
        };
        for name in ["REMOVED", "MODIFIED", "UNMODIFIED"] {
            let mut input = Dataset::new();
            input.set_str(tags::PATIENT_NAME, name).unwrap();
            input.set_str(tags::PATIENT_SEX, "O").unwrap();
            let mut output = Dataset::new();
            output.set_str(tags::PATIENT_NAME, "").unwrap();
            output.set_str(tags::PATIENT_SEX, "O").unwrap();
            output
                .set_str(tags::PATIENT_IDENTITY_REMOVED, "YES")
                .unwrap();
            output
                .set_str(tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED, name)
                .unwrap();
            // The record written by the edit: compared whole with the originals.
            let written = [
                changed(tags::PATIENT_NAME),
                inserted(tags::PATIENT_IDENTITY_REMOVED),
                inserted(tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED),
            ];
            assert_eq!(
                remains(&written, false, &input, &output),
                Vec::<String>::new(),
                "{name}"
            );
            // The record not written, as if kept: searched among the values left.
            let kept = [changed(tags::PATIENT_NAME)];
            assert_eq!(
                remains(&kept, false, &input, &output),
                Vec::<String>::new(),
                "{name}"
            );
            let mut leaked = output.clone();
            leaked.set_str(tags::PATIENT_COMMENTS, name).unwrap();
            for found in [&written[..], &kept[..]] {
                let problems = remains(found, false, &input, &leaked);
                assert_eq!(problems.len(), 1, "{name}: {problems:?}");
                assert!(problems[0].contains("(0010,0010)"), "{problems:?}");
            }
            // Only the top-level record is left out: the word in a Longitudinal Temporal
            // Information Modified inside an item the input does not hold is left.
            let mut nested = Dataset::new();
            nested
                .set_str(tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED, name)
                .unwrap();
            let mut leaked = output.clone();
            leaked
                .set_sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![nested])
                .unwrap();
            for found in [&written[..], &kept[..]] {
                let problems = remains(found, false, &input, &leaked);
                assert_eq!(problems.len(), 1, "{name}: {problems:?}");
                assert!(problems[0].contains("(0010,0010)"), "{problems:?}");
            }
        }
    }

    /// The E.1-1 check pairs the items of a sequence that grew, such as the De-identification
    /// Method Code Sequence appended to, in order, and finds those of one that lost items but
    /// does not keep the rest in order.
    #[test]
    fn the_rule_check_pairs_items_added_or_removed() {
        let check = |before: &Dataset<'_>, after: &Dataset<'_>| {
            let mut problems = Vec::new();
            by_rule_in(
                before,
                after,
                STRUCTURED,
                super::Place::Outside,
                &mut Vec::new(),
                &mut problems,
            );
            problems
        };
        let input = tree(vec![note("a"), subject_uid("2.25.1")]);
        let mut grown = input.clone();
        grown
            .set_sequence(
                tags::CONTENT_SEQUENCE,
                vec![note("a"), subject_uid("2.25.2"), note("b")],
            )
            .unwrap();
        assert_eq!(check(&input, &grown), Vec::<String>::new());
        let swapped = tree(vec![subject_uid("2.25.2")]);
        assert_eq!(check(&input, &swapped), Vec::<String>::new());
        let other = tree(vec![item("TEXT", ("99TEST", "OTHER"), None)]);
        let problems = check(&input, &other);
        assert!(
            problems[0].contains("not those of the input"),
            "{problems:?}"
        );
    }

    /// Items left are paired with their originals in order, by what identifies a Content Item.
    #[test]
    fn items_left_are_paired_with_their_originals() {
        let a = note("a");
        let b = subject_uid("1.2.3.4");
        assert_eq!(
            align(&[a.clone(), b.clone()], &[b.clone(), a.clone()]),
            Some(vec![Some(0), Some(1)])
        );
        assert_eq!(
            align(&[b.clone(), a.clone(), b.clone()], &[note("x")]),
            Some(vec![None, Some(0), None])
        );
        assert_eq!(
            align(&[a.clone(), a.clone()], std::slice::from_ref(&a)),
            Some(vec![Some(0), None])
        );
        assert_eq!(
            align(&[a.clone(), b.clone()], &[b.clone(), a.clone(), a.clone()]),
            None
        );
        assert_eq!(align(&[a.clone(), a], &[b]), None);
    }

    /// The comparison of values with the in-memory path finds a value that differs, one missing,
    /// and one added, Group Lengths aside, padding aside.
    #[test]
    fn the_values_are_compared_with_the_in_memory_path() {
        let element = |tag, value: &'static [u8]| DataElement::bytes(tag, Vr::Lo, value);
        let mut expected = Dataset::new();
        expected.insert(element(tags::PATIENT_ID, b"DEID1"));
        expected.insert(element(tags::STUDY_ID, b"S1"));
        let mut actual = Dataset::new();
        actual.insert(element(tags::PATIENT_ID, b"DEID1 "));
        actual.insert(DataElement::bytes(
            Tag::new(0x0010, 0x0000),
            Vr::Ul,
            &[4, 0, 0, 0][..],
        ));
        actual.insert(element(tags::STUDY_ID, b"S1"));
        let mut problems = Vec::new();
        same_values(&expected, &actual, &mut Vec::new(), false, &mut problems);
        assert_eq!(problems, Vec::<String>::new());

        actual.insert(element(tags::STUDY_ID, b"S2"));
        actual.insert(element(tags::ACCESSION_NUMBER, b"A1"));
        actual.remove(tags::PATIENT_ID);
        same_values(&expected, &actual, &mut Vec::new(), false, &mut problems);
        assert_eq!(problems.len(), 3, "{problems:?}");
    }

    /// The check of what the record says of pixel data finds the value missing, there without pixel
    /// data, there twice, and not the last; and a declaration changed.
    #[test]
    fn the_pixel_data_check_finds_a_wrong_record() {
        let set = |pixels: bool, methods: &str| {
            let mut set = Dataset::new();
            set.insert(DataElement::bytes(
                tags::DEIDENTIFICATION_METHOD,
                Vr::Lo,
                methods.as_bytes().to_vec(),
            ));
            if pixels {
                let mut item = Dataset::new();
                item.insert(DataElement::bytes(
                    tags::FLOAT_PIXEL_DATA,
                    Vr::Of,
                    vec![0; 4],
                ));
                set.insert(DataElement::sequence(
                    tags::ANATOMIC_REGION_SEQUENCE,
                    vec![item],
                ));
            }
            set
        };
        let said = format!("Basic\\{NOT_EXAMINED} ");
        let twice = format!("Basic\\{NOT_EXAMINED}\\{NOT_EXAMINED}");
        let not_last = format!("{NOT_EXAMINED}\\Basic");
        let none = Dataset::new();
        for (pixels, methods, right) in [
            (true, said.as_str(), true),
            (false, "Basic", true),
            (true, "Basic", false),
            (false, &said, false),
            (true, &twice, false),
            (true, &not_last, false),
        ] {
            let problems = pixel_data_recorded(&none, &set(pixels, methods));
            assert_eq!(
                problems.is_empty(),
                right,
                "{pixels} {methods}: {problems:?}"
            );
        }
        // What an earlier de-identification said stays.
        let earlier = set(true, &said);
        assert!(pixel_data_recorded(&earlier, &set(true, &twice)).is_empty());
        assert!(pixel_data_recorded(&earlier, &set(false, &format!("{said}\\Basic"))).is_empty());

        let mut declaring = set(true, &said);
        declaring.set_str(tags::BURNED_IN_ANNOTATION, "NO").unwrap();
        assert_eq!(pixel_data_recorded(&none, &declaring).len(), 1);
    }

    /// Every fuzzer seed, and an SR whose content Table E.3.4-1 acts on, is de-identified
    /// through the edit, a bare one as a bare data set, and passes every check, in both runs.
    #[test]
    fn every_seed_passes() {
        let mut files = seeds();
        assert!(!files.is_empty(), "no seeds: run `cargo xtask fuzz-seeds`");
        files.push(("a report".into(), report(), false));
        for mut run in [Run::default(), Run::clean_structured_content()] {
            for (id, bytes, raw) in &files {
                let problems = run.check(bytes, *raw, None);
                assert!(problems.is_empty(), "{id}: {problems:?}");
            }
            assert_eq!(run.deidentified, files.len());
            assert_eq!(run.vacuous(), Vec::<String>::new());
        }
        let mut run = Run::clean_structured_content();
        let problems = run.check(&report(), false, None);
        assert!(problems.is_empty(), "{problems:?}");
        // Subject UID, Accession Number and Placer Number removed, Person Observer Name given a
        // dummy; the three notes kept.
        assert_eq!(run.content, counted(4, 3));
    }

    /// A file whose data set holds a Directory Record Sequence (0004,1220), empty: a DICOMDIR's
    /// (the Basic Directory IOD, PS3.3 §F.3), which the de-identification refuses, the DICOMDIR to be rebuilt
    /// from the de-identified files (PS3.15 §E.1.1).
    fn directory() -> Vec<u8> {
        let mut set = Dataset::new();
        set.set_str(tags::FILE_SET_ID, "SET1").unwrap();
        set.set_sequence(tags::DIRECTORY_RECORD_SEQUENCE, Vec::new())
            .unwrap();
        let mut meta = Dataset::new();
        meta.set_uid(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            uids::MEDIA_STORAGE_DIRECTORY_STORAGE,
        )
        .unwrap();
        meta.set_uid(
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            "1.2.826.0.1.3680043.2.1125.388",
        )
        .unwrap();
        let file = DicomFile::new(FileMeta::new(meta), set);
        write_file(
            &file,
            TransferSyntax::ExplicitVrLittleEndian,
            WriteOptions::new(),
        )
        .unwrap()
        .bytes
    }

    /// A refusal passes only as the manifest entry lists it, by its variant; and a file listed
    /// as refused that is de-identified fails, in both runs.
    #[test]
    fn a_refusal_passes_only_as_listed() {
        for mut run in [Run::default(), Run::clean_structured_content()] {
            let listed = run.check(&directory(), false, Some(Refused::Directory));
            assert_eq!(listed, Vec::<String>::new());
            for refused in [None, Some(Refused::Unreadable)] {
                let problems = run.check(&directory(), false, refused);
                assert_eq!(problems.len(), 1, "{refused:?}: {problems:?}");
                assert!(
                    problems[0].contains("refused, not as listed"),
                    "{problems:?}"
                );
            }
            assert_eq!(run.refused.get("Directory"), Some(&3));

            let problems = run.check(&report(), false, Some(Refused::Directory));
            assert!(
                problems
                    .iter()
                    .any(|p| p.contains("listed as refused (Directory), yet de-identified")),
                "{problems:?}"
            );
            assert_eq!(run.deidentified, 1);
        }
    }

    /// What `scan` drafts: the refusal of a file the de-identification refuses, and none for one
    /// it de-identifies.
    #[test]
    fn the_refusal_of_a_file_is_named() {
        let (refused, why) = refusal(&directory(), false).expect("refused");
        assert_eq!(refused, Some(Refused::Directory));
        assert!(!why.is_empty());
        assert_eq!(refusal(&report(), false), None);
    }

    /// Each refusal reads back from its name, the names differ, and no other name is one.
    #[test]
    fn every_refusal_reads_back_from_its_name() {
        // Every variant, by the position `Refused::ALL` must give it. The match has no wildcard,
        // so a variant added to `Refused` fails to compile here until it is given the next
        // position, and `VARIANTS`, one per arm, raised: `ALL` without it then fails below.
        const VARIANTS: usize = 9;
        let position = |refused: Refused| match refused {
            Refused::Directory => 0,
            Refused::Unreadable => 1,
            Refused::Unrepresented => 2,
            Refused::EditRead => 3,
            Refused::Edit => 4,
            Refused::Mapping => 5,
            Refused::Deferred => 6,
            Refused::NotASequence => 7,
            Refused::Set => 8,
        };
        assert_eq!(Refused::ALL.len(), VARIANTS, "a variant missing from ALL");
        for (index, refused) in Refused::ALL.into_iter().enumerate() {
            assert_eq!(position(refused), index, "{refused:?}");
        }
        let mut names = std::collections::BTreeSet::new();
        for refused in Refused::ALL {
            assert_eq!(Refused::named(refused.name()), Some(refused));
            assert!(names.insert(refused.name()), "{refused:?}");
        }
        for name in ["other", "directory", "Edit(Write)", ""] {
            assert_eq!(Refused::named(name), None, "{name}");
            assert!(Refused::try_from(name.to_owned()).is_err(), "{name}");
        }
    }

    /// A run with the option that keeps no Content Item with its value is vacuous: it cleaned no
    /// content tree. So is what the Basic Profile alone makes of one, though it keeps a SCOORD's
    /// Graphic Data as it was: the count is against the Basic Profile's own output.
    #[test]
    fn a_run_cleaning_no_content_is_vacuous() {
        let mut run = Run::clean_structured_content();
        for (id, bytes, raw) in seeds() {
            assert_eq!(run.check(&bytes, raw, None), Vec::<String>::new(), "{id}");
        }
        let vacuous = run.vacuous();
        // Every seed holds pixel data, so the record was not checked without it either.
        assert_eq!(vacuous.len(), 2, "{vacuous:?}");
        assert!(vacuous[0].contains("with pixel data"), "{vacuous:?}");
        assert!(vacuous[1].contains("no Content Item kept"), "{vacuous:?}");

        let input = report();
        let read = ReadOptions::new();
        let basic = Deidentifier::new(Profile::BASIC)
            .deidentify_bytes(&input, &read, &EditOptions::new())
            .unwrap();
        let graphic = |bytes: &[u8]| {
            let file = dcmkit::parser::read_file(bytes).unwrap();
            let Some(DataElement {
                value: Value::Sequence(items),
                ..
            }) = file.dataset.get(tags::CONTENT_SEQUENCE)
            else {
                panic!("a Content Sequence");
            };
            items[3]
                .get(tags::GRAPHIC_DATA)
                .unwrap()
                .value
                .clone()
                .into_owned()
        };
        assert_eq!(graphic(&basic), graphic(&input), "kept in a `D` sequence");
        let mut reference = Deidentifier::new(Profile::BASIC);
        let (_, count) = by_rule(&input, &basic, read, STRUCTURED, Some(&mut reference));
        assert_eq!(count.kept, 0, "{count:?}");
    }
}
