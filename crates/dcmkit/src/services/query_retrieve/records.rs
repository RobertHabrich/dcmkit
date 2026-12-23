//! The default handler of the C-FIND SCP: records held in memory.

use std::collections::HashSet;
use std::sync::Arc;

use crate::dictionary::tags;
use crate::encoding::TransferSyntax;
use crate::net::dimse::ErrorComment;
use crate::object::Dataset;
use crate::query::{MatchOptions, Query};

use super::{
    FindFailure, FindHandler, FindRequest, MatchError, Matches, RetrieveFailure, RetrieveHandler,
    RetrieveRequest,
};
use crate::services::storage::{Instance, InstanceError};

/// The code of Failed: Unable to process with which [`Records`] ends when a match cannot be
/// encoded in the transfer syntax of the presentation context, or a record to send cannot be
/// encoded: C001H.
const UNENCODABLE_MATCH: u16 = 0xC001;

/// A [`FindHandler`] that matches records held in memory: the default handler of the C-FIND SCP,
/// for an application whose data sets fit in memory, and for tests. The default
/// [`RetrieveHandler`] of the C-MOVE SCP too, which sends the records that match.
///
/// Each record is a data set with the attributes of an entity and of the levels above it: a
/// composite instance's data set has those of its patient, study, series and itself. A query
/// matches each record with [`Query::matches_with`] and answers with [`Query::response_with`].
/// The records that share the values of the Unique Keys of the query's level and the levels
/// above (PS3.4 §C.2.2.1.1) are one entity, answered once, with the first of them that matches:
/// a STUDY query over the instances of a study gives the study once. A record without the Unique
/// Key of the query's level matches no query of that level.
///
/// As a [`RetrieveHandler`], the records that match the query of a retrieve, by its Unique Keys,
/// are the instances to send, each once, by its SOP Instance UID (0008,0018), the first record
/// of it: each is encoded with [`Instance::from_dataset`] in Explicit VR Little Endian, with its
/// SOP Class UID (0008,0016). A record without both of these UIDs is no instance, a study's
/// attributes alone say, and is skipped. One that cannot be encoded, or whose UIDs are
/// malformed, fails the retrieve with Failed: Unable to process, C001H, before anything is sent.
///
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::{DataElement, Dataset};
/// use dcmkit::services::query_retrieve::{Find, Records};
///
/// let mut instance = Dataset::new();
/// instance.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, b"P1".to_vec()));
/// instance.set_uid(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")?;
/// instance.set_uid(tags::SERIES_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1.1")?;
/// instance.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1.1.1")?;
/// let find = Find::new(Records::new([instance]));
/// assert_eq!(find.handler().len(), 1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct Records {
    records: Arc<[Dataset<'static>]>,
    options: MatchOptions,
}

impl Records {
    /// The handler of `records`, matched with the default [`MatchOptions`].
    #[must_use]
    pub fn new(records: impl IntoIterator<Item = Dataset<'static>>) -> Self {
        Self {
            records: records.into_iter().collect(),
            options: MatchOptions::default(),
        }
    }

    /// This handler, matching with `options`.
    #[must_use]
    pub const fn with_match_options(mut self, options: MatchOptions) -> Self {
        self.options = options;
        self
    }

    /// The records, in the order they are matched.
    #[must_use]
    pub fn records(&self) -> &[Dataset<'static>] {
        &self.records
    }

    /// How many records there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

impl FindHandler for Records {
    async fn find(
        &self,
        request: &FindRequest,
        matches: &mut Matches<'_>,
    ) -> Result<(), FindFailure> {
        let query = request.query();
        let mut answered = HashSet::new();
        for record in self.records.iter() {
            if !query.matches_with(record, self.options) {
                continue;
            }
            if !answered.insert(entity(query, record)) {
                continue;
            }
            match matches
                .send(&query.response_with(record, self.options))
                .await
            {
                Ok(()) => {}
                Err(MatchError::Encode(_) | MatchError::Empty) => {
                    let failure = FindFailure::unable_to_process(UNENCODABLE_MATCH)
                        .unwrap_or_else(FindFailure::out_of_resources);
                    return Err(match ErrorComment::new("a match cannot be encoded") {
                        Ok(comment) => failure.with_error_comment(comment),
                        Err(_) => failure,
                    });
                }
                // The operation has ended: nothing more is sent.
                Err(_) => return Ok(()),
            }
        }
        Ok(())
    }
}

/// What identifies the entity of `record` at the level of `query`: the value of the Unique Key of
/// each level down to it, its padding trimmed.
fn entity(query: &Query, record: &Dataset<'_>) -> Vec<Option<Vec<u8>>> {
    let model = query.model();
    model
        .levels()
        .iter()
        .take_while(|&&level| level <= query.level())
        .filter_map(|&level| model.unique_key(level))
        .map(|tag| {
            let bytes = record.get(tag)?.value_bytes()?;
            // Patient ID is LO, padded with spaces, the others UI, padded with a NUL; the spaces
            // before an LO are insignificant (PS3.5 Table 6.2-1).
            let end = bytes
                .iter()
                .rposition(|&byte| byte != b' ' && byte != 0)
                .map_or(0, |last| last + 1);
            let bytes = bytes.get(..end).unwrap_or_default();
            let start = bytes.iter().take_while(|&&byte| byte == b' ').count();
            Some(bytes.get(start..).unwrap_or_default().to_vec())
        })
        .collect()
}

impl RetrieveHandler for Records {
    async fn instances(&self, request: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        let query = request.query();
        let mut sent = HashSet::new();
        let mut instances = Vec::new();
        for record in self.records.iter() {
            if !query.matches_with(record, self.options) {
                continue;
            }
            match Instance::from_dataset(record, TransferSyntax::ExplicitVrLittleEndian) {
                Ok(instance) => {
                    if sent.insert(instance.sop_instance().clone()) {
                        instances.push(instance);
                    }
                }
                // Not an instance: the attributes of an entity above the IMAGE level.
                Err(InstanceError::MissingUid { tag })
                    if tag == tags::SOP_CLASS_UID || tag == tags::SOP_INSTANCE_UID => {}
                Err(_) => {
                    let failure = RetrieveFailure::unable_to_process(UNENCODABLE_MATCH)
                        .unwrap_or_else(RetrieveFailure::out_of_resources);
                    return Err(match ErrorComment::new("a record cannot be encoded") {
                        Ok(comment) => failure.with_error_comment(comment),
                        Err(_) => failure,
                    });
                }
            }
        }
        Ok(instances)
    }
}
