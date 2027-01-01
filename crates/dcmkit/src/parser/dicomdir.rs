//! Writing a Media Storage Directory (DICOMDIR): [`DirectoryBuilder`] builds one from a tree of
//! directory records, each file it references named by a [`FileId`] (PS3.3 Annex F, PS3.10 §8).
//! [`object::dicomdir::Directory`] reads one back.
//!
//! # The record offsets
//! A DICOMDIR links its directory records, the items of the Directory Record Sequence (0004,1220),
//! by byte offsets: the position of a record's Item tag counted from the first byte of the file,
//! File Preamble included (PS3.3 Table F.3-3, PS3.10 §7.1). A writer that changes any length before
//! a record, the File Meta Information's included, moves it, so it writes each offset anew. That
//! takes two steps, kept apart so that [`DirectoryBuilder`], which builds a directory from
//! scratch, takes the second alone:
//!
//! 1. `Links::resolve`: what each offset of the data set names, as the index of a record in the
//!    sequence, from where each record was read ([`Dataset::item_offset`]). The builder knows it
//!    from its tree instead.
//! 2. `Links::patch`: once the data set is encoded, the position of each named record's Item tag
//!    in the output written into the offset's 4-byte value, which the encoder recorded in a
//!    `Placement`. The value is a UL of fixed width, so writing it moves nothing else.
//!
//! [`object::dicomdir::Directory`]: crate::object::dicomdir::Directory

mod builder;
mod file_id;

#[doc(inline)]
pub use crate::object::dicomdir::RecordType;
pub use builder::{DirectoryBuilder, DirectoryError, RecordId};
pub use file_id::{FileId, FileIdError};

use std::collections::HashMap;

use crate::core::{Tag, Vr};
use crate::dictionary::{tags, uids};
use crate::object::{DataElement, Dataset, DicomFile, Value};

use crate::parser::error::{DirectoryOffsetProblem, WriteError};
use crate::parser::writer::sop_uid;

/// The offsets of the top-level data set: the first and the last record of the root directory
/// entity (PS3.3 Table F.3-3).
const ROOT_OFFSETS: [Tag; 2] = [
    tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
    tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
];

/// The offsets of a directory record: the next record of its entity, and the first record of the
/// lower-level entity it references (PS3.3 Table F.3-3).
const RECORD_OFFSETS: [Tag; 2] = [
    tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD,
    tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
];

/// Whether `file` is a Media Storage Directory: its data set holds a Directory Record Sequence
/// (0004,1220), or (0002,0002) in its File Meta Information names the Media Storage Directory
/// Storage SOP Class, as it still does when a recovering read has lost the sequence.
pub(in crate::parser) fn is_media_storage_directory(file: &DicomFile<'_>) -> bool {
    file.dataset.get(tags::DIRECTORY_RECORD_SEQUENCE).is_some()
        || sop_uid(file.meta.elements(), tags::MEDIA_STORAGE_SOP_CLASS_UID)
            == Some(uids::MEDIA_STORAGE_DIRECTORY_STORAGE.as_bytes())
}

/// What holds an offset: the top-level data set, or the directory record with this index in the
/// Directory Record Sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::parser) enum Holder {
    /// The top-level data set: (0004,1200) and (0004,1202).
    Root,
    /// A directory record: (0004,1400) and (0004,1420).
    Record(usize),
}

impl Holder {
    /// The offset attributes this holder has.
    fn offsets(self) -> [Tag; 2] {
        match self {
            Self::Root => ROOT_OFFSETS,
            Self::Record(_) => RECORD_OFFSETS,
        }
    }

    /// Whether `tag` is an offset attribute of this holder.
    pub(in crate::parser) fn has_offset(self, tag: Tag) -> bool {
        self.offsets().contains(&tag)
    }

    /// The record index, for an error: `None` for the top-level data set.
    const fn record(self) -> Option<usize> {
        match self {
            Self::Root => None,
            Self::Record(index) => Some(index),
        }
    }
}

/// The value of an offset attribute: one 4-byte UL value, little endian as a data set holds its
/// values, or `None` if it is not that.
pub(in crate::parser) fn offset_value(element: &DataElement<'_>) -> Option<u32> {
    match &element.value {
        Value::Bytes(bytes) if element.vr == Vr::Ul => {
            <[u8; 4]>::try_from(&bytes[..]).ok().map(u32::from_le_bytes)
        }
        _ => None,
    }
}

/// One non-zero offset of a directory: who holds it, which attribute it is, and the index of the
/// record it names. A zero offset names no record and stays zero, so it is not one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::parser) struct Link {
    /// What holds the offset.
    pub(in crate::parser) holder: Holder,
    /// The offset attribute.
    pub(in crate::parser) tag: Tag,
    /// The index in the Directory Record Sequence of the record it names.
    pub(in crate::parser) target: usize,
}

/// The non-zero offsets of a directory, each naming a record by its index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::parser) struct Links {
    links: Vec<Link>,
}

impl Links {
    /// The links `links`, each naming a record by its index in the Directory Record Sequence.
    pub(in crate::parser) const fn new(links: Vec<Link>) -> Self {
        Self { links }
    }

    /// What each offset of `dataset`, the top-level data set of a Media Storage Directory, names:
    /// the record of its Directory Record Sequence that was read at the position the offset holds
    /// ([`Dataset::item_offset`]).
    ///
    /// The offsets are those PS3.3 Table F.3-3 places: (0004,1200) and (0004,1202) of the
    /// top-level data set, (0004,1400) and (0004,1420) of each record. An absent one has nothing to
    /// name, and zero names nothing.
    ///
    /// # Errors
    /// [`WriteError::DirectoryOffset`] for the first offset, in the order of the data set, that is
    /// not one 4-byte UL value, or that names no record read there, or several: broken in the
    /// input, or the record it named replaced by one built in memory, which has no position. No
    /// such offset is set to zero, nor guessed at.
    pub(in crate::parser) fn resolve(dataset: &Dataset<'_>) -> Result<Self, WriteError> {
        let records = match dataset
            .get(tags::DIRECTORY_RECORD_SEQUENCE)
            .map(|e| &e.value)
        {
            Some(Value::Sequence(items)) => &items[..],
            _ => &[],
        };
        // Where each record was read; `None` where two were read at the same place, which only a
        // copy made in memory can do, so an offset naming it names neither.
        let mut at: HashMap<u64, Option<usize>> = HashMap::with_capacity(records.len());
        for (index, record) in records.iter().enumerate() {
            if let Some(offset) = record.item_offset() {
                at.entry(offset)
                    .and_modify(|seen| *seen = None)
                    .or_insert(Some(index));
            }
        }

        let holders = std::iter::once((Holder::Root, dataset)).chain(
            records
                .iter()
                .enumerate()
                .map(|(index, record)| (Holder::Record(index), record)),
        );
        let mut links = Vec::new();
        for (holder, holding) in holders {
            for tag in holder.offsets() {
                let Some(element) = holding.get(tag) else {
                    continue;
                };
                let refuse = |problem| WriteError::DirectoryOffset {
                    record: holder.record(),
                    tag,
                    problem,
                };
                let offset =
                    offset_value(element).ok_or(refuse(DirectoryOffsetProblem::NotOneUl))?;
                if offset == 0 {
                    continue;
                }
                match at.get(&u64::from(offset)) {
                    Some(&Some(target)) => links.push(Link {
                        holder,
                        tag,
                        target,
                    }),
                    Some(None) => {
                        return Err(refuse(DirectoryOffsetProblem::NamesSeveralRecords {
                            offset,
                        }));
                    }
                    None => return Err(refuse(DirectoryOffsetProblem::NamesNoRecord { offset })),
                }
            }
        }
        Ok(Self { links })
    }

    /// Writes into `out`, the encoded file, at each offset's value as `placement` records it, the
    /// position of the record the offset names.
    ///
    /// # Errors
    /// [`WriteError::DirectoryOffset`] with [`DirectoryOffsetProblem::BeyondFourGib`] for a record
    /// placed where a 4-byte offset cannot name it, and with [`DirectoryOffsetProblem::NotOneUl`]
    /// for an offset the encoder did not place, as it places each one [`resolve`](Self::resolve)
    /// takes: not reached.
    pub(in crate::parser) fn patch(
        &self,
        placement: &Placement,
        out: &mut [u8],
    ) -> Result<(), WriteError> {
        for link in &self.links {
            let refuse = |problem| WriteError::DirectoryOffset {
                record: link.holder.record(),
                tag: link.tag,
                problem,
            };
            let (Some(&value_at), Some(&position)) = (
                placement.values.get(&(link.holder, link.tag)),
                placement.records.get(link.target),
            ) else {
                return Err(refuse(DirectoryOffsetProblem::NotOneUl));
            };
            let offset = u32::try_from(position).map_err(|_| {
                refuse(DirectoryOffsetProblem::BeyondFourGib {
                    position: u64::try_from(position).unwrap_or(u64::MAX),
                })
            })?;
            let field = out
                .get_mut(value_at..value_at + 4)
                .ok_or(refuse(DirectoryOffsetProblem::NotOneUl))?;
            field.copy_from_slice(&offset.to_le_bytes());
        }
        Ok(())
    }
}

/// Where an encoding put what the offsets of a Media Storage Directory name and hold, as positions
/// in the output: the encoder records it as it goes.
#[derive(Debug, Clone, Default)]
pub(in crate::parser) struct Placement {
    /// The position of each record's Item tag, in the order of the Directory Record Sequence.
    pub(in crate::parser) records: Vec<usize>,
    /// The position of the 4-byte value of each offset attribute that holds one UL value.
    pub(in crate::parser) values: HashMap<(Holder, Tag), usize>,
}

#[cfg(test)]
mod tests {
    use super::{Holder, Link, Links, Placement};
    use crate::core::Vr;
    use crate::dictionary::tags;
    use crate::object::{DataElement, Dataset};
    use crate::parser::error::{DirectoryOffsetProblem, WriteError};

    fn record(next: u32, lower: u32, read_at: Option<u64>) -> Dataset<'static> {
        let mut record = Dataset::new();
        record
            .set_u32s(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, &[next])
            .expect("UL");
        record
            .set_u32s(
                tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
                &[lower],
            )
            .expect("UL");
        record.set_item_offset(read_at);
        record
    }

    fn directory(first: u32, records: Vec<Dataset<'static>>) -> Dataset<'static> {
        let mut dataset = Dataset::new();
        dataset
            .set_u32s(
                tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
                &[first],
            )
            .expect("UL");
        dataset.insert(DataElement::sequence(
            tags::DIRECTORY_RECORD_SEQUENCE,
            records,
        ));
        dataset
    }

    #[test]
    fn an_offset_names_the_record_read_where_it_points() {
        // Covers: REQ-PARSE-0018
        let dataset = directory(
            400,
            vec![record(0, 500, Some(400)), record(0, 0, Some(500))],
        );
        let links = Links::resolve(&dataset).expect("resolves");
        assert_eq!(
            links.links,
            [
                Link {
                    holder: Holder::Root,
                    tag: tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
                    target: 0
                },
                Link {
                    holder: Holder::Record(0),
                    tag: tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
                    target: 1
                },
            ],
            "zeros name nothing"
        );
    }

    #[test]
    fn an_offset_naming_two_copies_of_a_record_is_refused() {
        // Covers: REQ-PARSE-0018
        let copy = record(0, 0, Some(400));
        let dataset = directory(400, vec![copy.clone(), copy]);
        assert_eq!(
            Links::resolve(&dataset),
            Err(WriteError::DirectoryOffset {
                record: None,
                tag: tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
                problem: DirectoryOffsetProblem::NamesSeveralRecords { offset: 400 },
            })
        );
    }

    #[test]
    fn an_offset_of_another_shape_is_refused() {
        // Covers: REQ-PARSE-0018
        let mut odd = record(0, 0, Some(400));
        odd.insert(DataElement::bytes(
            tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD,
            Vr::Ul,
            vec![0; 8],
        ));
        let dataset = directory(400, vec![odd]);
        assert_eq!(
            Links::resolve(&dataset),
            Err(WriteError::DirectoryOffset {
                record: Some(0),
                tag: tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD,
                problem: DirectoryOffsetProblem::NotOneUl,
            })
        );
    }

    #[test]
    fn a_record_placed_beyond_four_gib_cannot_be_named() {
        // Covers: REQ-PARSE-0018
        let dataset = directory(400, vec![record(0, 0, Some(400))]);
        let links = Links::resolve(&dataset).expect("resolves");
        let first = tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
        let mut placement = Placement::default();
        placement.records.push(0x0102_0304);
        placement.values.insert((Holder::Root, first), 0);
        let mut out = [0; 4];
        // A position past four GiB exists only where `usize` holds one: on a 32-bit target every position
        // fits the 4-byte offset, and the refusal cannot be reached.
        #[cfg(target_pointer_width = "64")]
        {
            placement.records[0] = 0x1_0000_0000;
            assert_eq!(
                links.patch(&placement, &mut out),
                Err(WriteError::DirectoryOffset {
                    record: None,
                    tag: first,
                    problem: DirectoryOffsetProblem::BeyondFourGib {
                        position: 0x1_0000_0000
                    },
                })
            );
        }
        placement.records[0] = 0x0102_0304;
        links.patch(&placement, &mut out).expect("patches");
        assert_eq!(out, [4, 3, 2, 1]);
    }
}
