//! De-identifying through the minimal-change edit (REQ-DEID-0005): the in-memory path decides
//! what changes, and the edit writes only that.

use std::collections::BTreeSet;

use crate::core::Vr;
use crate::object::{DataElement, Dataset, DicomFile, Origin, Value};
use crate::parser::{
    Edit, EditOptions, IllegalReason, PathStep, ReadOptions, TagPath, edit_file_with, read_for_edit,
};

use super::{DeidError, Deidentifier, is_directory};
use crate::deid::Mapping;

impl<M: Mapping> Deidentifier<M> {
    /// De-identifies the Part-10 file `bytes`, or with [`ReadOptions::allow_raw`] the bare data
    /// set `bytes`, through the minimal-change edit (REQ-DEID-0005, REQ-PARSE-0014; PS3.15 Annex
    /// E; PS3.5 §7.1, §7.5): the output is the input with only the attributes the profile
    /// removes, replaces or adds changed, and the lengths enclosing them adjusted, so that every
    /// departure from the encoding rules elsewhere is kept byte for byte. Of a deflated data set
    /// (PS3.5 Annex A.5), this holds for the inflated stream: the edit deflates it again, so the
    /// compressed bytes, and any pad after them, are the compressor's
    /// ([`edit_file`](crate::parser::edit_file)).
    ///
    /// What changes is what [`deidentify_file`](Self::deidentify_file) changes in the file as the
    /// edit reads it ([`read_for_edit`]), with the same profile and [`Mapping`], so that a run can
    /// mix the two methods and keep one mapping. For a bare data set, what
    /// [`deidentify`](Self::deidentify) changes, and where it begins with group-0002 elements,
    /// what `deidentify_file` changes in them as its File Meta Information. Each attribute that
    /// differs afterwards is removed, replaced or inserted by an [`Edit`] at its path, at any
    /// depth: a sequence whose items remain as many is gone through item by item, any other
    /// sequence replaced whole. An element replaced keeps its header, the VR read included (PS3.5
    /// §7.1.2), as the edit keeps it: a Patient Identity Removed (0012,0062) read as UN becomes
    /// `YES` as UN. A UID replaced (`U`) is the exception: it is written as UI whatever VR it was
    /// encoded with, as [`deidentify`](Self::deidentify) writes it, its header rewritten under
    /// Explicit VR (under Implicit VR, the reader reads it as UI already). The edit adjusts every
    /// Group Length (gggg,0000) it encloses, a wrong one staying as wrong, and creates none; one
    /// is removed only with the last element of its group in its data set or item, when there is
    /// nothing left for it to count (where the in-memory path drops the Group Length of every
    /// group it changes). Of the File Meta Information, the
    /// Group Length (0002,0000) and Transfer Syntax UID (0002,0010) are neither replaced nor
    /// removed: (0002,0000) is adjusted as any Group Length, and (0002,0010) stays as it is.
    ///
    /// The 128-byte File Preamble of a Part-10 file is zeroed, as `deidentify_file` zeroes it: it
    /// is no attribute, and may hold anything (PS3.10 §7.1).
    ///
    /// Kept as they are, since reading gets past them and the edit copies them: odd value
    /// lengths, unexpected VRs, wrong or missing Group Lengths, elements out of order, and a File
    /// Meta Information damaged as the edit handles it — its Group Length wrong or missing, the
    /// group in Implicit VR (see [`edit_file`](crate::parser::edit_file)).
    ///
    /// Refused, with nothing returned, so that nothing identifying passes unseen:
    /// - a DICOMDIR ([`DeidError::Directory`]), as `deidentify_file` refuses it;
    /// - input that reading stops in, at a defect after which the edit would copy the bytes
    ///   unseen, such as a truncation ([`DeidError::Unreadable`]);
    /// - input with an element a [`Dataset`] cannot hold, an element whose tag an earlier one in
    ///   the same data set or item has ([`DeidError::Unrepresented`]);
    /// - input the edit does not take, or edits it refuses ([`DeidError::Edit`]), such as a file
    ///   whose transfer syntax it does not support, or a replacement too long for the element's
    ///   length field.
    ///
    /// A refused input that reads can still be de-identified through
    /// [`deidentify_file`](Self::deidentify_file) on the file read: that rewrites it, so its
    /// defects are not kept.
    ///
    /// `read` and `edit` are the edit's: [`ReadOptions::allow_raw`] takes a bare data set,
    /// [`EditOptions::transfer_syntax`] gives the transfer syntax where nothing names it, and an
    /// edited deflated data set is deflated again at [`EditOptions::deflate_level`]. Every value is
    /// read: [`ReadOptions::defer_values_above`] and [`ReadOptions::stop_before`] do not apply.
    ///
    /// # Errors
    /// A [`DeidError`], as above, or as [`deidentify_file`](Self::deidentify_file) fails. The
    /// mapping may hold replacements made before the failure.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::deid::{DeidError, Deidentifier, Profile};
    /// use dcmkit::dictionary::{tags, uids};
    /// use dcmkit::encoding::TransferSyntax;
    /// use dcmkit::object::{Dataset, DicomFile, FileMeta};
    /// use dcmkit::parser::{EditOptions, ReadOptions, WriteOptions, read_file, write_file};
    ///
    /// let mut set = Dataset::new();
    /// set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
    /// set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4.5")?;
    /// set.set_str(tags::PATIENT_NAME, "Doe^John")?;
    /// let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
    /// let explicit = TransferSyntax::ExplicitVrLittleEndian;
    /// let bytes = write_file(&file, explicit, WriteOptions::new())?.bytes;
    ///
    /// let mut deidentifier = Deidentifier::new(Profile::BASIC);
    /// let out = deidentifier.deidentify_bytes(&bytes, &ReadOptions::new(), &EditOptions::new())?;
    /// let read = read_file(&out)?;
    /// assert_eq!(read.dataset.get(tags::PATIENT_NAME).unwrap().value_len(), 0, "Z: emptied");
    /// let uid = read.dataset.get(tags::SOP_INSTANCE_UID).unwrap().strings()?;
    /// assert_ne!(uid, ["1.2.3.4.5"], "U: replaced");
    /// assert_eq!(read.dataset.get(tags::PATIENT_IDENTITY_REMOVED).unwrap().strings()?, ["YES"]);
    ///
    /// // A file cut short is refused: what follows the cut is not seen.
    /// let cut = &bytes[..bytes.len() - 3];
    /// let refused = deidentifier.deidentify_bytes(cut, &ReadOptions::new(), &EditOptions::new());
    /// assert!(matches!(refused, Err(DeidError::Unreadable { .. })));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// A bare data set, which keeps its encoding and gets no File Meta Information:
    /// ```
    /// use dcmkit::deid::{Deidentifier, Profile};
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::encoding::{EncodeOptions, TransferSyntax};
    /// use dcmkit::object::Dataset;
    /// use dcmkit::parser::{EditOptions, ReadOptions, encode_dataset, read_file_with};
    ///
    /// let mut set = Dataset::new();
    /// set.set_str(tags::STUDY_DATE, "20240301")?;
    /// set.set_str(tags::PATIENT_NAME, "Doe^John")?;
    /// set.set_str(tags::PATIENT_ID, "PAT-0001")?;
    /// let mut bytes = Vec::new();
    /// let implicit = TransferSyntax::ImplicitVrLittleEndian;
    /// encode_dataset(&set, implicit, EncodeOptions::new(), &mut bytes)?;
    ///
    /// let raw = ReadOptions::new().with_allow_raw(true);
    /// let mut deidentifier = Deidentifier::new(Profile::BASIC);
    /// let out = deidentifier.deidentify_bytes(&bytes, &raw, &EditOptions::new())?;
    /// let read = read_file_with(&out, raw)?;
    /// assert_eq!(read.dataset.get(tags::STUDY_DATE).unwrap().value_len(), 0);
    /// assert_eq!(read.dataset.get(tags::PATIENT_ID).unwrap().strings()?, ["DEID1"]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn deidentify_bytes(
        &mut self,
        bytes: &[u8],
        read: &ReadOptions,
        edit: &EditOptions,
    ) -> Result<Vec<u8>, DeidError> {
        let view = read_for_edit(bytes, read, edit).map_err(DeidError::Edit)?;
        let original = view.file.file;
        if is_directory(&original.meta) {
            return Err(DeidError::Directory);
        }
        if let Some(offset) = view.file.stopped_at {
            return Err(DeidError::Unreadable { offset });
        }
        if let Some(path) = view.hidden.into_iter().next() {
            return Err(DeidError::Unrepresented { path });
        }
        let part10 = original.origin == Origin::Part10;
        let mut deidentified: DicomFile<'_> = original.clone();
        if part10 || !original.meta.elements().is_empty() {
            self.deidentify_file(&mut deidentified)?;
        } else {
            self.deidentify(&mut deidentified.dataset)?;
        }

        let mut edits = Vec::new();
        let (before, after) = (original.meta.elements(), deidentified.meta.elements());
        changes(before, after, &mut Vec::new(), true, &mut edits);
        let (before, after) = (&original.dataset, &deidentified.dataset);
        changes(before, after, &mut Vec::new(), false, &mut edits);
        // What the edit would keep and warn about, the profile has removed.
        let mut out = edit_file_with(bytes, &edits, read, edit)
            .map_err(DeidError::Edit)?
            .bytes;
        if part10 && let Some(preamble) = out.get_mut(..DicomFile::PREAMBLE_LEN) {
            preamble.fill(0);
        }
        Ok(out)
    }
}

/// Sets which item the last step of `path` goes into: `Some` to go into one, `None` to come back
/// out to the element.
fn set_item(path: &mut [PathStep], item: Option<usize>) {
    if let Some(last) = path.last_mut() {
        last.item = item;
    }
}

/// Adds to `edits` those that turn `before`, the data set or item at `path` (the File Meta
/// Information if `meta`), into `after`: each element only in `before` removed, each only in
/// `after` inserted, each that differs replaced under the VR read (a UID replaced under UI, as
/// `after` has it), or where both hold as many items gone through item by item. Group Lengths
/// (gggg,0000) are left to the edit, which adjusts them, except that one whose group `after`
/// holds nothing of any more, as it held something before, goes with its group, and one of a
/// group a stored data set shall not hold ([`IllegalReason`]) that `after` lacks goes even alone.
fn changes<'n>(
    before: &Dataset<'_>,
    after: &Dataset<'n>,
    path: &mut Vec<PathStep>,
    meta: bool,
    edits: &mut Vec<Edit<'n>>,
) {
    let holds = |set: &Dataset<'_>, group: u16| {
        set.iter()
            .any(|element| element.tag.group == group && !element.tag.is_group_length())
    };
    for length in before
        .iter()
        .filter(|element| element.tag.is_group_length())
    {
        let group = length.tag.group;
        // One of a group the profile removes whole, such as group 0002 in the data set, goes
        // with it even alone.
        let removed = IllegalReason::of(length.tag).is_some() && after.get(length.tag).is_none();
        if !meta && (removed || holds(before, group) && !holds(after, group)) {
            path.push(PathStep::element(length.tag));
            edits.push(Edit::remove(TagPath::new(path.clone())));
            path.pop();
        }
    }
    let all: BTreeSet<_> = before.iter().chain(after.iter()).map(|e| e.tag).collect();
    for tag in all.into_iter().filter(|tag| !tag.is_group_length()) {
        let into = TagPath::new(path.clone());
        path.push(PathStep::element(tag));
        let at = || TagPath::new(path.clone());
        match (before.get(tag), after.get(tag)) {
            (Some(_), None) => edits.push(if meta {
                Edit::remove_meta(at())
            } else {
                Edit::remove(at())
            }),
            (None, Some(element)) => edits.push(if meta {
                Edit::insert_meta(into, element.clone())
            } else {
                Edit::insert(into, element.clone())
            }),
            (Some(old), Some(new)) => match (&old.value, &new.value) {
                (Value::Sequence(old_items), Value::Sequence(new_items))
                    if old_items.len() == new_items.len() =>
                {
                    for (index, (old_item, new_item)) in old_items.iter().zip(new_items).enumerate()
                    {
                        set_item(path, Some(index));
                        changes(old_item, new_item, path, meta, edits);
                        set_item(path, None);
                    }
                }
                (old_value, new_value) if old_value == new_value => {}
                _ => {
                    // The header stays as read, VR included, but for a UID replaced, which is
                    // written as UI whatever VR it was encoded with.
                    let vr = if new.vr == Vr::Ui { Vr::Ui } else { old.vr };
                    let element = DataElement::new(tag, vr, new.value.clone());
                    edits.push(if meta {
                        Edit::replace_meta(at(), element)
                    } else {
                        Edit::replace(at(), element)
                    });
                }
            },
            (None, None) => {}
        }
        path.pop();
    }
}
