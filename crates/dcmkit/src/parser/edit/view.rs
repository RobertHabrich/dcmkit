//! What the minimal-change edit reads of a file, as a [`DicomFile`]: for working out the edits
//! that turn it into another data set (REQ-DEID-0005).

use std::collections::HashSet;

use crate::encoding::inflate;
use crate::object::{Dataset, DicomFile, FileMeta, Origin};

use super::{EditError, EditOptions, Kind, Layout, Set, Tree, bare_transfer_syntax_uid, slice};
use crate::parser::materialize::{StreamKind, unread_dataset};
use crate::parser::source::{SliceSource, Source};
use crate::parser::{
    Decoder, PREAMBLE_LEN, PathStep, ReadOptions, RecoveredFile, TagPath, io_error,
};

/// A file as [`edit_file_with`](super::edit_file_with) reads it ([`read_for_edit`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditView<'a> {
    /// The File Meta Information and data set the edit finds, decoded as far as they are
    /// readable, with the defects met and where reading stopped, if it did
    /// ([`RecoveredFile::stopped_at`]): the edit copies the bytes from there on as they are.
    pub file: RecoveredFile<'a>,
    /// The elements the file holds that its [`Dataset`]s cannot: each later element with the tag
    /// of an earlier one in the same data set or item (PS3.5 §7.1 orders them by tag, once each),
    /// of the File Meta Information or the data set, by the path of the first, which is the one
    /// a path of an [`Edit`](super::Edit) names. A [`Dataset`] holds one element per tag, the
    /// last read; the edit finds the first. Only the sequences an edit can name are looked into.
    pub hidden: Vec<TagPath>,
}

/// Reads `bytes` as [`edit_file_with`](super::edit_file_with) reads them with `read` and
/// `options`: a Part-10 file whose File Meta Information ends where the edit finds its end,
/// damaged or not, and with [`ReadOptions::allow_raw`] a bare data set, its leading group-0002
/// elements as its File Meta Information, the data set after them in the transfer syntax the edit
/// takes it to be in, inferred or given ([`EditOptions::transfer_syntax`]).
///
/// The data set and File Meta Information are decoded leniently, as
/// [`read_file_recovering`](crate::parser::read_file_recovering) decodes them, every value read:
/// [`ReadOptions::defer_values_above`] and [`ReadOptions::stop_before`] do not apply. Reading
/// stops at the first defect that leaves the rest unknowable, where the edit stops too
/// ([`RecoveredFile::stopped_at`]), or where the decoding stops, if earlier, such as at a bound of
/// [`ReadOptions::limits`]. A deflated data set is inflated (PS3.5 Annex A.5), and its offsets are
/// positions in the inflated stream; one that does not inflate stops reading where it starts.
///
/// The File Meta Information holds the elements the input holds, nothing added: of a bare data set
/// without leading group-0002 elements it is empty, and the File Preamble of a Part-10 file is the
/// input's. Where elements share a tag in one data set, the [`DicomFile`] holds the last, the edit
/// finds the first: [`EditView::hidden`] lists them.
///
/// So the [`DicomFile`] is what the edit sees, and the [`Edit`](super::Edit)s that change it into
/// another, element by element, path by path, are the ones the edit applies — unless reading
/// stopped, or elements are hidden.
///
/// # Errors
/// [`EditError::Read`] where [`edit_file_with`](super::edit_file_with) refuses the input as a
/// whole: not a Part-10 file whose File Meta Information reads to its end, nor with `allow_raw` a
/// bare data set whose encoding is inferred or given, or a transfer syntax that is not supported,
/// or named and not given.
///
/// # Examples
/// ```
/// use dcmkit::core::{Tag, Vr};
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::{EncodeOptions, TransferSyntax};
/// use dcmkit::object::{DataElement, Dataset};
/// use dcmkit::parser::{EditOptions, ReadOptions, TagPath, encode_dataset, read_for_edit};
///
/// let mut set = Dataset::new();
/// set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"DOE^JOHN"[..]));
/// let mut bytes = Vec::new();
/// let implicit = TransferSyntax::ImplicitVrLittleEndian;
/// encode_dataset(&set, implicit, EncodeOptions::new(), &mut bytes)?;
/// // Patient's Name twice: the second copy is no element a data set can hold beside the first.
/// let copy = bytes.clone();
/// bytes.extend_from_slice(&copy);
///
/// let raw = ReadOptions::new().with_allow_raw(true);
/// let given = EditOptions::new().with_transfer_syntax(implicit);
/// let view = read_for_edit(&bytes, &raw, &given)?;
/// assert_eq!(view.file.stopped_at, None, "read to the end");
/// assert_eq!(view.hidden, [TagPath::element(tags::PATIENT_NAME)]);
///
/// bytes.truncate(bytes.len() - 2);
/// let view = read_for_edit(&bytes, &raw, &given)?;
/// assert_eq!(view.file.stopped_at, Some(16), "at the second copy, cut short");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn read_for_edit<'a>(
    bytes: &'a [u8],
    read: &ReadOptions,
    options: &EditOptions,
) -> Result<EditView<'a>, EditError> {
    let layout = Layout::read(bytes, read, options)?;
    let meta_tree = layout.meta_tree(bytes)?;
    let transfer_syntax = layout.transfer_syntax(bytes, meta_tree.as_ref())?;
    let mut hidden = Vec::new();
    if let Some(meta) = &meta_tree {
        hidden_in(&meta.top, &mut TagPath::root(), &mut hidden);
    }

    let whole = ReadOptions {
        defer_values_above: None,
        stop_before: None,
        ..*read
    };
    let mut decoder = Decoder::new(whole, true);
    let mut stopped_at = None;
    let meta = match layout.meta {
        Some((start, encoding)) => {
            let meta_bytes = slice(bytes, start, layout.meta_end)?;
            match decoder.dataset(meta_bytes, encoding, start, StreamKind::Input) {
                Ok(meta) => meta,
                Err(stopped) => {
                    stopped_at = Some(stopped.stop.stopped_at);
                    decoder.diagnostics.push(stopped.stop.diagnostic);
                    stopped.partial
                }
            }
        }
        None => Dataset::new(),
    };

    let mut dataset = unread_dataset();
    if stopped_at.is_none() {
        let mut source = SliceSource::new(bytes);
        source
            .seek_to(layout.meta_end)
            .map_err(|error| EditError::Read(io_error(layout.meta_end, &error)))?;
        dataset = match decoder.main_dataset(&mut source, transfer_syntax) {
            Ok(dataset) => dataset,
            Err(stopped) => {
                stopped_at = Some(stopped.stop.stopped_at);
                decoder.diagnostics.push(stopped.stop.diagnostic);
                stopped.partial
            }
        };
        // Where the edit's own walk stops, if earlier, and what it finds that a data set cannot
        // hold.
        let stream = slice(bytes, layout.meta_end, super::stream_offset(bytes.len()))?;
        let tree = if transfer_syntax.is_deflated() {
            inflate(stream, read.limits.max_inflated_len)
                .ok()
                .map(|inflated| Tree::parse(&inflated, 0, transfer_syntax))
        } else {
            Some(Tree::parse(stream, layout.meta_end, transfer_syntax))
        };
        // A deflated data set that does not inflate stopped the decoding where it starts.
        if let Some(tree) = tree {
            hidden_in(&tree.top, &mut TagPath::root(), &mut hidden);
            stopped_at = match (stopped_at, tree.defect_offset()) {
                (Some(read), Some(walked)) => Some(read.min(walked)),
                (read, walked) => read.or(walked),
            };
        }
    }

    let meta = FileMeta::new(meta);
    let file = match layout.kind {
        Kind::Part10 { .. } => {
            let mut preamble = [0; PREAMBLE_LEN];
            if let Some(head) = bytes.get(..PREAMBLE_LEN) {
                preamble.copy_from_slice(head);
            }
            DicomFile::new(meta, dataset).with_preamble(preamble)
        }
        Kind::Bare { inferred, given } => {
            let declared = meta_tree
                .as_ref()
                .and_then(|tree| bare_transfer_syntax_uid(bytes, tree))
                .is_some();
            let origin = Origin::Raw {
                inferred: inferred.or(given).unwrap_or(transfer_syntax),
                meta_group: layout.meta.is_some(),
                transfer_syntax_declared: declared,
            };
            DicomFile::new(meta, dataset).with_origin(origin)
        }
    };
    let warnings = std::mem::take(&mut decoder.warnings);
    Ok(EditView {
        file: RecoveredFile {
            file: file.with_warnings(warnings),
            diagnostics: decoder.diagnostics,
            stopped_at,
        },
        hidden,
    })
}

/// Adds to `hidden` the path of each element of `set`, at `path`, whose tag an earlier one has,
/// and looks into the items of the first sequence of each tag.
fn hidden_in(set: &Set, path: &mut TagPath, hidden: &mut Vec<TagPath>) {
    let mut seen = HashSet::new();
    for node in &set.elements {
        if !seen.insert(node.tag) {
            path.push(PathStep::element(node.tag));
            hidden.push(path.clone());
            path.pop();
        } else if let super::Content::Items(items) = &node.content {
            for (number, item) in items.iter().enumerate() {
                path.push(PathStep::item(node.tag, number));
                hidden_in(&item.set, path, hidden);
                path.pop();
            }
        }
    }
}
