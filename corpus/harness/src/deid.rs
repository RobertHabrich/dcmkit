//! De-identification of every corpus file through the minimal-change edit (REQ-DEID-0005; the
//! exit criterion of roadmap 0.3): one [`Deidentifier`] by the Basic Profile (PS3.15 Annex E)
//! across the whole corpus, as one run, every file through
//! [`Deidentifier::deidentify_bytes`] — a Part-10 file as it is, a file listed `read = "raw"`
//! as a bare data set. Of each output:
//!
//! - the edit oracle (`dcmkit-edit-oracle`, [`changes`]) finds it to be the input with only some
//!   elements removed, replaced or inserted, and the lengths enclosing them adjusted: every defect
//!   elsewhere is kept byte for byte; and those elements are exactly the ones the in-memory path
//!   changes ([`Deidentifier::deidentify_file`], run after the edit with the same mapping, so
//!   with the same replacements), with the values it gives, File Meta Information included, Group
//!   Lengths aside, which the in-memory path drops where it changes a group;
//! - by PS3.15 Table E.1-1 alone, on input and output read anew: no element whose Basic Profile
//!   action is `X` remains, private elements included, and none whose action replaces or empties
//!   it holds its original value;
//! - no original value of an attribute removed or replaced — a value of a character-string VR, a
//!   UID, or of VR UN, of 4 bytes or more without its padding — is a value the edit wrote, nor is
//!   left among the other values of the output (every one of a character-string VR, UI or UN, at
//!   any depth, File Meta Information included) unless an attribute the de-identification kept
//!   held it too; the De-identification Method (0012,0063) and its Code Sequence (0012,0064),
//!   which a de-identification appends to, aside. A value the edit wrote is compared whole, since
//!   a short original can turn up among the digits of a new UID or dummy by chance; values of the
//!   binary VRs, such as Pixel Data, are not searched, for the same reason;
//! - over the whole corpus, each UID replaced (at the same path in input and output) maps to one
//!   replacement, and no two to the same: relationships between instances, such as a Study
//!   Instance UID or a Referenced SOP Instance UID, survive.
//!
//! A file is refused only as [`REFUSED`] lists it, with the reason; a file listed there that is
//! de-identified fails, so the list stays current.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use dcmkit_core::Vr;
use dcmkit_deid::{Action, DeidError, Deidentifier, Profile, action_for};
use dcmkit_dictionary::tags;
use dcmkit_edit_oracle::{Change, ChangeKind, changes, given_transfer_syntax};
use dcmkit_object::{DataElement, Dataset, DicomFile, Origin, Value, trim_padding};
use dcmkit_parser::{
    EditError, EditOptions, PathStep, ReadOptions, TagPath, read_file_recovering, read_for_edit,
};

/// The corpus files de-identification refuses, by id, with the [`DeidError`] variant and why.
/// Each refusal is a decision: the file stays as it is rather than be de-identified in part.
pub const REFUSED: &[(&str, &str, &str)] = &[
    // A DICOMDIR repeats the identifying attributes of the files it indexes: it is rebuilt from
    // the de-identified files, not de-identified on its own (PS3.15 §E.1.1).
    ("gdcm/DICOMDIR", "Directory", "a DICOMDIR"),
    (
        "gdcm/DICOMDIR-Philips-EasyVision-4200-Entries",
        "Directory",
        "a DICOMDIR",
    ),
    ("gdcm/DICOMDIR_MR_B_VA12A", "Directory", "a DICOMDIR"),
    (
        "gdcm/dicomdir_Acusson_WithPrivate_WithSR",
        "Directory",
        "a DICOMDIR",
    ),
    (
        "gdcm/dicomdir_Pms_WithVisit_WithPrivate_WithStudyComponents",
        "Directory",
        "a DICOMDIR",
    ),
    (
        "gdcm/dicomdir_Pms_With_heavy_embedded_sequence",
        "Directory",
        "a DICOMDIR",
    ),
    (
        "gdcm/dicomdir_With_embedded_icons",
        "Directory",
        "a DICOMDIR",
    ),
    (
        "dclunie-charset/charsettests/DICOMDIR",
        "Directory",
        "a DICOMDIR",
    ),
    // Reading stops at a defect after which the structure is unknowable: the edit would copy
    // the rest unseen, and it could hold identifying values.
    ("pydicom/MR_truncated.dcm", "Unreadable", "truncated"),
    ("pydicom/rtplan_truncated.dcm", "Unreadable", "truncated"),
    (
        "pydicom-data/emri_small_jpeg_2k_lossless_too_short.dcm",
        "Unreadable",
        "truncated inside Pixel Data",
    ),
    (
        "pydicom/SC_rgb_jpeg.dcm",
        "Unreadable",
        "Implicit VR under an explicit-VR transfer syntax",
    ),
    (
        "gdcm/SIEMENS_MAGNETOM-12-MONO2-Uncompressed.dcm",
        "Unreadable",
        "encoding other than the declared transfer syntax",
    ),
    (
        "gdcm/DMCPACS_ExplicitImplicit_BogusIOP.dcm",
        "Unreadable",
        "switches from Explicit to Implicit VR",
    ),
    (
        "gdcm/ExplicitVRforPublicElementsImplicitVRforShadowElements.dcm",
        "Unreadable",
        "Implicit VR private elements in an Explicit VR data set",
    ),
    (
        "gdcm/MR_Philips_Intera_SwitchIndianess_noLgtSQItem_in_trueLgtSeq.dcm",
        "Unreadable",
        "switches byte order inside a sequence",
    ),
    (
        "gdcm/PHILIPS_Intera-16-MONO2-Uncompress.dcm",
        "Unreadable",
        "switches byte order inside a sequence",
    ),
    (
        "gdcm/BugGDCM2_UndefItemWrongVL.dcm",
        "Unreadable",
        "an item with a wrong length",
    ),
    (
        "gdcm/GE_GENESIS-16-MONO2-WrongLengthItem.dcm",
        "Unreadable",
        "an item with a wrong length",
    ),
    (
        "gdcm/LengthOfItemLarger.dcm",
        "Unreadable",
        "an item length past its content",
    ),
    (
        "gdcm/MR_Philips_Intera_PrivateSequenceExplicitVR_in_SQ_2001_e05f_item_wrong_lgt_use_NOSHADOWSEQ.dcm",
        "Unreadable",
        "a private sequence item with a wrong length",
    ),
    (
        "gdcm/Bug_Siemens_PrivateIconNoItem.dcm",
        "Unreadable",
        "a private sequence without its Item",
    ),
    (
        "gdcm/MR-SIEMENS-DICOM-WithOverlays-extracted-overlays.dcm",
        "Unreadable",
        "an Item Delimitation Item of length FFFFFFFFH",
    ),
    (
        "gdcm/SIEMENS-MR-RGB-16Bits.dcm",
        "Unreadable",
        "an Item Delimitation Item of length FFFFFFFFH",
    ),
    (
        "gdcm/PhilipsInteraSeqTermInvLen.dcm",
        "Unreadable",
        "a Sequence Delimitation Item after a defined-length sequence",
    ),
    (
        "gdcm/gdcm-MR-PHILIPS-16-Multi-Seq.dcm",
        "Unreadable",
        "an Item directly inside an Item",
    ),
    (
        "gdcm/SIEMENS_MAGNETOM-12-MONO2-GDCM12-VRUN.dcm",
        "Unreadable",
        "values rewritten as UN with wrong lengths",
    ),
    (
        "gdcm/TheralysGDCM120Bug.dcm",
        "Unreadable",
        "written by a buggy GDCM 1.2.0",
    ),
    (
        "gdcm/IM-0001-0066.dcm",
        "Unreadable",
        "trailing bytes (UTF-16 text) after the last element",
    ),
    (
        "gdcm/JPEGInvalidSecondFrag.dcm",
        "Unreadable",
        "a Pixel Data fragment past the end of the input",
    ),
    (
        "gdcm/gdcm-JPEG-LossLess3a.dcm",
        "Unreadable",
        "encapsulated Pixel Data followed by no Item nor Sequence Delimitation Item",
    ),
    // The edit does not take the input: nor does the reader.
    (
        "gdcm/GE_DLX-8-MONO2-PrivateSyntax.dcm",
        "Edit(Read)",
        "a private transfer syntax (1.2.840.113619.5.2)",
    ),
    (
        "gdcm/PrivateGEImplicitVRBigEndianTransferSyntax16Bits.dcm",
        "Edit(Read)",
        "a private transfer syntax (1.2.840.113619.5.2)",
    ),
    (
        "pydicom/no_meta.dcm",
        "Edit(Read)",
        "a bare data set whose encoding does not infer: a stray byte first",
    ),
    (
        "gdcm/LIBIDO-16-ACR_NEMA-Volume.dcm",
        "Edit(Read)",
        "a bare data set in Implicit VR Big Endian, no encoding of PS3.5",
    ),
];

/// The de-identification run over the corpus.
pub struct Run {
    /// The de-identifier of the run, through the edit and then, as the reference, in memory: its
    /// mapping gives the same replacement for the same original, so the in-memory path run after
    /// the edit writes the values the edit should have written.
    deidentifier: Deidentifier,
    /// Each original UID replaced, and its replacement.
    uids: BTreeMap<String, String>,
    /// Each replacement, and the original it replaced.
    replacements: BTreeMap<String, String>,
    deidentified: usize,
    refused: BTreeMap<&'static str, usize>,
    changed: usize,
    /// The time the run took, checks included.
    elapsed: Duration,
}

impl Default for Run {
    fn default() -> Self {
        Self {
            deidentifier: Deidentifier::new(Profile::BASIC),
            uids: BTreeMap::new(),
            replacements: BTreeMap::new(),
            deidentified: 0,
            refused: BTreeMap::new(),
            changed: 0,
            elapsed: Duration::ZERO,
        }
    }
}

/// The variant of `error`, as [`REFUSED`] names it.
fn variant(error: &DeidError) -> &'static str {
    match error {
        DeidError::Directory => "Directory",
        DeidError::Unreadable { .. } => "Unreadable",
        DeidError::Unrepresented { .. } => "Unrepresented",
        DeidError::Edit(EditError::Read(_)) => "Edit(Read)",
        DeidError::Edit(_) => "Edit",
        DeidError::Mapping { .. } => "Mapping",
        DeidError::Deferred { .. } => "Deferred",
        DeidError::NotASequence { .. } => "NotASequence",
        DeidError::Set { .. } => "Set",
        _ => "other",
    }
}

impl Run {
    /// De-identifies `bytes`, the corpus file `id` (a bare data set if `raw`), and checks the
    /// output; what is wrong, if anything.
    pub fn check(&mut self, id: &str, bytes: &[u8], raw: bool) -> Vec<String> {
        let start = Instant::now();
        let problems = self.check_file(id, bytes, raw);
        self.elapsed += start.elapsed();
        problems
    }

    fn check_file(&mut self, id: &str, bytes: &[u8], raw: bool) -> Vec<String> {
        let read = ReadOptions::new().with_allow_raw(raw);
        // As the edit check gives it: the transfer syntax the reader infers for the data set of a
        // file whose File Meta Information names none.
        let edit = match given_transfer_syntax(bytes).filter(|_| !raw) {
            Some(ts) => EditOptions::new().with_transfer_syntax(ts),
            None => EditOptions::new(),
        };
        let listed = REFUSED.iter().find(|(listed, ..)| *listed == id);
        let out = match self.deidentifier.deidentify_bytes(bytes, &read, &edit) {
            Ok(out) => out,
            Err(error) => {
                let variant = variant(&error);
                *self.refused.entry(variant).or_default() += 1;
                return match listed {
                    Some((_, listed, _)) if *listed == variant => Vec::new(),
                    _ => vec![format!(
                        "de-identification: refused, not as listed: {error}"
                    )],
                };
            }
        };
        self.deidentified += 1;
        let mut problems = Vec::new();
        if listed.is_some() {
            problems.push("de-identification: listed as refused, yet de-identified".into());
        }
        let found = match changes(bytes, &out, &read, &edit) {
            Ok(found) => found,
            Err(problem) => {
                problems.push(format!("de-identification: the edit oracle: {problem}"));
                return problems;
            }
        };
        self.changed += found.len();
        let (Ok(before), Ok(after)) = (
            read_for_edit(bytes, &read, &edit),
            read_for_edit(&out, &read, &edit),
        ) else {
            problems.push("de-identification: the output does not read".into());
            return problems;
        };
        let (before, after) = (&before.file.file, &after.file.file);
        problems.extend(self.as_in_memory(before, after, &found));
        problems.extend(by_rule(bytes, &out, read));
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
                "de-identification: the in-memory path fails where the edit does not: {error}"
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
                !matches!(change.path.steps().last(), Some(PathStep::Tag(tag)) if tag.is_group_length())
            })
            .map(|change| (change.meta, change.path.to_string()))
            .collect();
        for (meta, path) in edited.difference(&paths) {
            problems.push(format!(
                "de-identification: {path} (meta: {meta}) changed, which the in-memory path keeps"
            ));
        }
        for (meta, path) in paths.difference(&edited) {
            problems.push(format!(
                "de-identification: {path} (meta: {meta}) kept, which the in-memory path changes"
            ));
        }
        problems
    }

    /// Records the UIDs of `input` replaced in `output`, element by element at the same path,
    /// value by value; adds to `problems` one that maps to two, or two to one.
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
                (Value::Sequence(old_items), Value::Sequence(new_items))
                    if old_items.len() == new_items.len() =>
                {
                    for (old_item, new_item) in old_items.iter().zip(new_items) {
                        self.pair_uids(old_item, new_item, meta, problems);
                    }
                }
                (Value::Bytes(old_value), Value::Bytes(new_value))
                    if old.vr == Vr::Ui && old_value != new_value =>
                {
                    let split = |value: &[u8]| -> Vec<String> {
                        String::from_utf8_lossy(value)
                            .split('\\')
                            .map(|uid| uid.trim_end_matches(['\0', ' ']).trim().to_owned())
                            .collect()
                    };
                    let replacements = split(new_value);
                    for (original, replacement) in split(old_value).into_iter().zip(&replacements) {
                        if original.is_empty() || original == *replacement {
                            continue;
                        }
                        if replacements.contains(&original) {
                            problems.push(format!(
                                "de-identification: {original} is left in {}",
                                old.tag
                            ));
                        }
                        let replacement = replacement.clone();
                        let mapped = self
                            .uids
                            .entry(original.clone())
                            .or_insert(replacement.clone());
                        if *mapped != replacement {
                            problems.push(format!(
                                "de-identification: {original} became {mapped} and {replacement}"
                            ));
                        }
                        let from = self
                            .replacements
                            .entry(replacement.clone())
                            .or_insert(original.clone());
                        if *from != original {
                            problems.push(format!(
                                "de-identification: {from} and {original} both became {replacement}"
                            ));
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
        println!(
            "de-identified {} file(s) through the edit in {:.1} s, {} attribute(s) changed, {} \
             UID(s) replaced consistently (REQ-DEID-0005); refused: {}",
            self.deidentified,
            self.elapsed.as_secs_f64(),
            self.changed,
            self.uids.len(),
            if refused.is_empty() {
                "none".into()
            } else {
                refused.join(", ")
            }
        );
    }

    /// What is wrong with a run over the whole corpus: no file de-identified, so nothing checked.
    pub fn vacuous(&self) -> Vec<String> {
        if self.deidentified == 0 || self.uids.is_empty() {
            vec!["de-identification: no file de-identified, or no UID replaced".into()]
        } else {
            Vec::new()
        }
    }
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
        path.push(PathStep::Tag(tag));
        match (
            before.get(tag).map(|e| &e.value),
            after.get(tag).map(|e| &e.value),
        ) {
            (Some(Value::Sequence(old)), Some(Value::Sequence(new))) if old.len() == new.len() => {
                for (index, (old, new)) in old.iter().zip(new).enumerate() {
                    path.push(PathStep::Item(index));
                    changed(old, new, path, meta, paths);
                    path.pop();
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
        path.push(PathStep::Tag(tag));
        let at = || TagPath::new(path.clone());
        match (expected.get(tag), actual.get(tag)) {
            (Some(old), Some(new)) => match (&old.value, &new.value) {
                (Value::Sequence(old_items), Value::Sequence(new_items))
                    if old_items.len() == new_items.len() =>
                {
                    for (index, (old_item, new_item)) in old_items.iter().zip(new_items).enumerate()
                    {
                        path.push(PathStep::Item(index));
                        same_values(old_item, new_item, path, meta, problems);
                        path.pop();
                    }
                }
                _ if same_value(old, new) => {}
                _ => problems.push(format!(
                    "de-identification: {} (meta: {meta}) is not the value the in-memory path gives",
                    at()
                )),
            },
            (Some(_), None) => problems.push(format!(
                "de-identification: {} (meta: {meta}) is missing, which the in-memory path keeps",
                at()
            )),
            (None, Some(_)) => problems.push(format!(
                "de-identification: {} (meta: {meta}) is present, which the in-memory path removes",
                at()
            )),
            (None, None) => {}
        }
        path.pop();
    }
}

/// What is wrong with `output`, the de-identification of `input`, by PS3.15 Table E.1-1 alone,
/// not by what the de-identification decided: both read anew by
/// [`read_file_recovering`], not as the edit reads them. At any depth, File Meta Information
/// included, Group Lengths aside: no element remains whose Basic Profile action is `X`, private
/// elements included (the Basic Profile retains none); and none whose action replaces or empties
/// it (`U`, `Z`, `D`, `C`, or a combined code, under which an element may also stay if replaced
/// or emptied) holds its original value, where that was not empty. A sequence that stays under
/// `K`, `X/Z/U*` or no action is gone through item by item.
fn by_rule(input: &[u8], output: &[u8], read: ReadOptions) -> Vec<String> {
    let (Ok(input), Ok(output)) = (
        read_file_recovering(input, read),
        read_file_recovering(output, read),
    ) else {
        return vec!["de-identification: input or output does not read for the rule check".into()];
    };
    let mut problems = Vec::new();
    let (input, output) = (&input.file, &output.file);
    for (before, after) in [
        (input.meta.elements(), output.meta.elements()),
        (&input.dataset, &output.dataset),
    ] {
        by_rule_in(before, after, &mut Vec::new(), &mut problems);
    }
    problems
}

/// [`by_rule`] of the data set or item `after`, at `path`, whose original is `before`.
fn by_rule_in(
    before: &Dataset<'_>,
    after: &Dataset<'_>,
    path: &mut Vec<PathStep>,
    problems: &mut Vec<String>,
) {
    let options = Profile::BASIC.options();
    for element in after.iter().filter(|e| !e.tag.is_group_length()) {
        path.push(PathStep::Tag(element.tag));
        let original = before.get(element.tag);
        match (action_for(element.tag, options), &element.value) {
            (Some(Action::Remove), _) => problems.push(format!(
                "de-identification: {} remains, which the Basic Profile removes (X)",
                TagPath::new(path.clone())
            )),
            (None | Some(Action::Keep | Action::RemoveOrZeroOrUid), Value::Sequence(items)) => {
                let empty = Dataset::new();
                for (index, item) in items.iter().enumerate() {
                    let old = match original.map(|o| &o.value) {
                        Some(Value::Sequence(old)) => old.get(index).unwrap_or(&empty),
                        _ => &empty,
                    };
                    path.push(PathStep::Item(index));
                    by_rule_in(old, item, path, problems);
                    path.pop();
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
                        "de-identification: {} keeps its original value, which the Basic \
                         Profile's {action} replaces or empties",
                        TagPath::new(path.clone())
                    ));
                }
            }
        }
        path.pop();
    }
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

/// The element `steps` lead to in `set`.
fn find<'s, 'a>(set: &'s Dataset<'a>, steps: &[PathStep]) -> Option<&'s DataElement<'a>> {
    let (PathStep::Tag(tag), rest) = steps.split_first()? else {
        return None;
    };
    let element = set.get(*tag)?;
    match rest {
        [] => Some(element),
        [PathStep::Item(index), rest @ ..] => match &element.value {
            Value::Sequence(items) => find(items.get(*index)?, rest),
            _ => None,
        },
        _ => None,
    }
}

/// What is wrong with `output`: an original value of an element `found` removed or replaced in
/// `input` (the File Meta Information if `meta`) that is left among its values, where no element
/// kept in `input` holds it.
fn remains(found: &[Change], meta: bool, input: &Dataset<'_>, output: &Dataset<'_>) -> Vec<String> {
    let gone: Vec<&Change> = found
        .iter()
        .filter(|change| change.meta == meta && change.kind != ChangeKind::Inserted)
        .filter(|change| {
            // Appended to, its earlier values kept on purpose (PS3.15 §E.1.1).
            !matches!(
                change.path.steps().first(),
                Some(PathStep::Tag(tag)) if *tag == tags::DEIDENTIFICATION_METHOD
                    || *tag == tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE
            )
        })
        .collect();
    let mut originals = Vec::new();
    for change in &gone {
        if let Some(element) = find(input, change.path.steps()) {
            let mut values = Vec::new();
            element_text(element, &mut values);
            originals.extend(
                values
                    .split(|&b| b == 0)
                    .filter(|value| value.len() >= 4)
                    .map(|value| (change.path.to_string(), value.to_vec())),
            );
        }
    }
    if originals.is_empty() {
        return Vec::new();
    }
    let mut kept = Vec::new();
    kept_text(input, &mut Vec::new(), &gone, &mut kept);
    let written: Vec<&Change> = found
        .iter()
        .filter(|change| change.meta == meta && change.kind != ChangeKind::Removed)
        .collect();
    let mut left = Vec::new();
    left_text(output, &mut Vec::new(), &written, &mut left);
    // What the edit wrote, value by value: a replacement must not be an original.
    let mut new_values = BTreeSet::new();
    for change in &written {
        if let Some(element) = find(output, change.path.steps()) {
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
                "de-identification: the original value of {path}, {:?}, is left",
                String::from_utf8_lossy(&value)
            );
            problems.push(problem);
        }
    }
    problems
}

/// The values of `set`, at `path`, of the elements not among `gone`, nor inside one.
fn kept_text(set: &Dataset<'_>, path: &mut Vec<PathStep>, gone: &[&Change], out: &mut Vec<u8>) {
    for element in set {
        path.push(PathStep::Tag(element.tag));
        if !gone
            .iter()
            .any(|change| change.path.steps() == path.as_slice())
        {
            if let Value::Sequence(items) = &element.value {
                for (index, item) in items.iter().enumerate() {
                    path.push(PathStep::Item(index));
                    kept_text(item, path, gone, out);
                    path.pop();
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
/// by chance, each compared whole with the originals instead — and the De-identification Method
/// (0012,0063) and its Code Sequence (0012,0064), which name the profile.
fn left_text(set: &Dataset<'_>, path: &mut Vec<PathStep>, written: &[&Change], out: &mut Vec<u8>) {
    for element in set {
        if path.is_empty()
            && (element.tag == tags::DEIDENTIFICATION_METHOD
                || element.tag == tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE)
        {
            continue;
        }
        path.push(PathStep::Tag(element.tag));
        let new = written
            .iter()
            .any(|change| path.starts_with(change.path.steps()));
        if let Value::Sequence(items) = &element.value {
            for (index, item) in items.iter().enumerate() {
                path.push(PathStep::Item(index));
                left_text(item, path, written, out);
                path.pop();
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

    use dcmkit_core::{Tag, Vr};
    use dcmkit_dictionary::tags;
    use dcmkit_object::{DataElement, Dataset};
    use dcmkit_parser::ReadOptions;

    use super::{Run, by_rule, same_values};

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

    /// The check by the rule table alone finds an input left as it is: what it reads is not the
    /// decisions under test.
    #[test]
    fn the_rule_check_finds_a_file_not_de_identified() {
        let found = seeds()
            .iter()
            .filter(|(_, bytes, raw)| {
                let read = ReadOptions::new().with_allow_raw(*raw);
                by_rule(bytes, bytes, read)
                    .iter()
                    .any(|problem| problem.contains("keeps its original value"))
            })
            .count();
        assert!(found > 0, "no seed left as it is is found");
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

    /// Every fuzzer seed is de-identified through the edit, a bare one as a bare data set, and
    /// passes every check.
    #[test]
    fn every_seed_passes() {
        let mut run = Run::default();
        for (id, bytes, raw) in seeds() {
            let problems = run.check(&id, &bytes, raw);
            assert!(problems.is_empty(), "{id}: {problems:?}");
        }
        assert!(
            run.deidentified > 0,
            "no seeds: run `cargo xtask fuzz-seeds`"
        );
        assert_eq!(run.vacuous(), Vec::<String>::new());
    }
}
