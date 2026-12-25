use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use crate::core::{Tag, Uid, Vr};

/// Where the replacement values of a de-identification run come from (REQ-DEID-0003): one
/// original maps to the same replacement every time it is asked, in every data set of the run,
/// so that what relates instances (the same patient, study and series; references between
/// instances) survives de-identification, as PS3.15 §E.1.1 asks of a de-identifier.
///
/// [`MemoryMapping`] is the default, held in memory for one run. Implement the trait to keep the
/// mapping elsewhere, such as in a database shared by runs, or to choose other dummies.
///
/// Originals are bytes as stored, the value field without its trailing padding: no character
/// set is needed to decode them, and a value that does not decode cannot fail the run.
///
/// # Examples
/// A mapping that names every dummy after a study, delegating the rest:
/// ```
/// use dcmkit::core::{Uid, Vr};
/// use dcmkit::deid::{Mapping, MappingError, MemoryMapping};
///
/// struct Teaching(MemoryMapping);
///
/// impl Mapping for Teaching {
///     fn uid(&mut self, original: &str) -> Result<Uid, MappingError> {
///         self.0.uid(original)
///     }
///     fn dummy(&mut self, vr: Vr, original: &[u8]) -> Result<String, MappingError> {
///         let n = self.0.dummy(vr, original)?;
///         Ok(if vr == Vr::Pn { format!("TEACHING^{n}") } else { n })
///     }
///     fn date_shift(&mut self, patient_id: &[u8]) -> Result<i32, MappingError> {
///         self.0.date_shift(patient_id)
///     }
/// }
/// ```
pub trait Mapping {
    /// The replacement for the original UID `original` (action `U`, PS3.15 Table E.1-1a): the
    /// same every time it is asked. `original` has its padding removed.
    fn uid(&mut self, original: &str) -> Result<Uid, MappingError>;

    /// The dummy for an original value of VR `vr` (action `D`, and Patient ID (0010,0020); see
    /// [`Deidentifier`](crate::deid::Deidentifier)), keyed by the VR and the value field without
    /// its trailing padding, not by the tag: an identifier stored under two tags maps alike. The
    /// same original gives the same dummy, distinct originals distinct dummies. For an attribute of
    /// the library's own table that may have several values, asked for each value.
    ///
    /// Asked for the VRs AE, CS, LO, LT, PN, SH, ST, UC, UR and UT, also for the attributes no
    /// table lists inside a sequence that is `D`; the dummy is to be a value of that VR,
    /// no longer than its Length of Value (PS3.5 Table 6.2-1). Other VRs get fixed dummies,
    /// which carry no relation between instances. For Patient ID the key is without its leading
    /// spaces too, an LO's padding (PS3.5 Table 6.2-1).
    fn dummy(&mut self, vr: Vr, original: &[u8]) -> Result<String, MappingError>;

    /// For the Retain Longitudinal Temporal Information With Modified Dates Option (PS3.15
    /// §E.3.6): the shift in whole days for the dates of the patient whose original Patient ID
    /// (0010,0020) is `patient_id` (its padding and its leading spaces removed; empty if the data
    /// set has none), the same for every instance of that patient.
    fn date_shift(&mut self, patient_id: &[u8]) -> Result<i32, MappingError>;

    /// For action `C` on a value that is not a date (Clean Descriptors, Clean Structured Content
    /// and Clean Graphics Options, and the like): a value of similar meaning that holds no
    /// identifying information, or `None` to apply the Basic Profile's action for the attribute
    /// instead, as a de-identifier that cannot tell what is safe has to.
    ///
    /// Not asked for a sequence, which gets the Basic Profile's action: a cleaned value replaces
    /// a value, and items are no value. With the Clean Structured Content Option, asked for the
    /// Text Value (0040,A160), as VR UT, of a TEXT Content Item that PS3.15 Table E.3.4-1 has
    /// cleaned by another option (Clean Descriptors), whatever VR the element was read with.
    ///
    /// For an attribute of the library's own table that may have several values, such as Frame
    /// Label Vector (0018,2002), asked for each value that is not empty: the answer replaces that
    /// value, and `None` for one applies the Basic Profile's action to the whole attribute. For any
    /// other attribute, `value` is the whole value field, its backslashes included.
    ///
    /// The default returns `None`.
    fn clean(&mut self, tag: Tag, vr: Vr, value: &[u8]) -> Result<Option<String>, MappingError> {
        let _ = (tag, vr, value);
        Ok(None)
    }
}

/// Why a [`Mapping`] could not give a replacement: whatever its store failed with.
///
/// # Examples
/// ```
/// use dcmkit::deid::MappingError;
///
/// let error = MappingError::new("the database is offline");
/// assert_eq!(error.to_string(), "the database is offline");
/// ```
#[derive(Debug)]
pub struct MappingError(Box<dyn Error + Send + Sync>);

impl MappingError {
    /// Wraps the error a mapping failed with.
    pub fn new(error: impl Into<Box<dyn Error + Send + Sync>>) -> MappingError {
        MappingError(error.into())
    }

    /// The error the mapping failed with.
    #[must_use]
    pub fn into_inner(self) -> Box<dyn Error + Send + Sync> {
        self.0
    }
}

impl fmt::Display for MappingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Error for MappingError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }
}

/// The fewest days [`MemoryMapping`] shifts a patient's dates by, back in time.
const MIN_SHIFT_DAYS: u32 = 365;
/// The most days [`MemoryMapping`] shifts a patient's dates by, back in time.
const MAX_SHIFT_DAYS: u32 = 3650;
/// The shortest Length of Value among the VRs [`MemoryMapping::dummy`] serves: AE, CS and SH
/// hold 16 characters (PS3.5 Table 6.2-1).
const SHORTEST_VALUE: usize = 16;

/// The [`Mapping`] held in memory for one run: replacements are made on first sight and kept.
///
/// - A UID becomes a new UUID-derived UID (`2.25.…`, PS3.5 §B.2, from [`Uid::generate`]).
/// - A dummy is `DEID` and a number, counted up from 1 across the run: `DEID1`, `DEID2`, …;
///   for PN `DEID^1` (family name `DEID`, given name the number), for UR `urn:deid:1`.
/// - A patient's dates move back by a random whole number of days, from 365 to 3650 (one to
///   about ten years), drawn from the operating system's random number generator (through
///   [`Uid::generate`]).
///
/// The mapping is lost with the value: run every instance that is to stay related through one
/// [`Deidentifier`](crate::deid::Deidentifier), or keep the mapping in a [`Mapping`] of your own.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::deid::{Mapping, MemoryMapping};
///
/// let mut mapping = MemoryMapping::new();
/// let id = mapping.dummy(Vr::Lo, b"PAT-0001")?;
/// assert_eq!(id, "DEID1");
/// assert_eq!(mapping.dummy(Vr::Lo, b"PAT-0001")?, id, "the same original, the same dummy");
/// assert_eq!(mapping.dummy(Vr::Pn, b"Doe^John")?, "DEID^2");
///
/// let uid = mapping.uid("1.2.3.4")?;
/// assert!(uid.as_str().starts_with("2.25."));
/// assert_eq!(mapping.uid("1.2.3.4")?, uid);
///
/// let shift = mapping.date_shift(b"PAT-0001")?;
/// assert!((-3650..=-365).contains(&shift));
/// # Ok::<(), dcmkit::deid::MappingError>(())
/// ```
#[derive(Debug, Default)]
pub struct MemoryMapping {
    uids: HashMap<String, Uid>,
    dummies: HashMap<(Vr, Vec<u8>), String>,
    shifts: HashMap<Vec<u8>, i32>,
    /// The number of the last dummy made.
    counter: u64,
}

impl MemoryMapping {
    /// An empty mapping.
    #[must_use]
    pub fn new() -> MemoryMapping {
        MemoryMapping::default()
    }
}

impl Mapping for MemoryMapping {
    fn uid(&mut self, original: &str) -> Result<Uid, MappingError> {
        if let Some(uid) = self.uids.get(original) {
            return Ok(*uid);
        }
        let uid = Uid::generate().map_err(MappingError::new)?;
        self.uids.insert(original.to_owned(), uid);
        Ok(uid)
    }

    fn dummy(&mut self, vr: Vr, original: &[u8]) -> Result<String, MappingError> {
        let key = (vr, original.to_vec());
        if let Some(dummy) = self.dummies.get(&key) {
            return Ok(dummy.clone());
        }
        let number = self.counter.saturating_add(1);
        let dummy = match vr {
            Vr::Pn => format!("DEID^{number}"),
            Vr::Ur => format!("urn:deid:{number}"),
            _ => format!("DEID{number}"),
        };
        if dummy.len() > SHORTEST_VALUE && matches!(vr, Vr::Ae | Vr::Cs | Vr::Sh) {
            return Err(MappingError::new(format!(
                "{dummy} is longer than a {vr} value may be"
            )));
        }
        self.counter = number;
        self.dummies.insert(key, dummy.clone());
        Ok(dummy)
    }

    fn date_shift(&mut self, patient_id: &[u8]) -> Result<i32, MappingError> {
        if let Some(&shift) = self.shifts.get(patient_id) {
            return Ok(shift);
        }
        let shift = random_shift()?;
        self.shifts.insert(patient_id.to_vec(), shift);
        Ok(shift)
    }
}

/// A random shift in `-MAX_SHIFT_DAYS..=-MIN_SHIFT_DAYS`. The randomness is that of a generated
/// UUID-derived UID: its decimal suffix is a 128-bit number with 122 random bits (PS3.5 §B.2).
fn random_shift() -> Result<i32, MappingError> {
    let uid = Uid::generate().map_err(MappingError::new)?;
    let random = uid
        .as_str()
        .rsplit('.')
        .next()
        .and_then(|suffix| suffix.parse::<u128>().ok())
        .ok_or_else(|| MappingError::new(format!("{uid} has no numeric suffix")))?;
    let span = u128::from(MAX_SHIFT_DAYS - MIN_SHIFT_DAYS + 1);
    let days = u128::from(MIN_SHIFT_DAYS) + random % span;
    let days = i32::try_from(days).map_err(MappingError::new)?;
    Ok(-days)
}

#[cfg(test)]
mod tests {
    use crate::core::Vr;
    use crate::dictionary::tags;

    use super::{Mapping, MappingError, MemoryMapping};

    // Covers: REQ-DEID-0003
    #[test]
    fn the_same_original_gives_the_same_replacement() {
        let mut mapping = MemoryMapping::new();
        let a = mapping.uid("1.2.3").unwrap();
        let b = mapping.uid("1.2.4").unwrap();
        assert_ne!(a, b);
        assert_eq!(mapping.uid("1.2.3").unwrap(), a);

        assert_eq!(mapping.dummy(Vr::Lo, b"A").unwrap(), "DEID1");
        assert_eq!(mapping.dummy(Vr::Lo, b"B").unwrap(), "DEID2");
        assert_eq!(mapping.dummy(Vr::Lo, b"A").unwrap(), "DEID1");
        assert_eq!(
            mapping.dummy(Vr::Sh, b"A").unwrap(),
            "DEID3",
            "keyed by VR too"
        );
        assert_eq!(mapping.dummy(Vr::Pn, b"A").unwrap(), "DEID^4");
        assert_eq!(mapping.dummy(Vr::Ur, b"A").unwrap(), "urn:deid:5");

        let shift = mapping.date_shift(b"A").unwrap();
        assert!((-3650..=-365).contains(&shift), "{shift}");
        assert_eq!(mapping.date_shift(b"A").unwrap(), shift);
        assert_eq!(
            mapping
                .clean(tags::STUDY_DESCRIPTION, Vr::Lo, b"x")
                .unwrap(),
            None
        );
    }

    #[test]
    fn a_dummy_too_long_for_its_vr_is_an_error() {
        let mut mapping = MemoryMapping {
            counter: 999_999_999_998,
            ..MemoryMapping::default()
        };
        assert_eq!(mapping.dummy(Vr::Sh, b"A").unwrap(), "DEID999999999999");
        assert!(mapping.dummy(Vr::Cs, b"B").is_err(), "17 characters");
        assert_eq!(mapping.dummy(Vr::Lo, b"B").unwrap(), "DEID1000000000000");
    }

    #[test]
    fn shifts_spread_over_the_range() {
        let mut mapping = MemoryMapping::new();
        let shifts: Vec<i32> = (0..64u8)
            .map(|i| mapping.date_shift(&[i]).unwrap())
            .collect();
        assert!(shifts.iter().all(|s| (-3650..=-365).contains(s)));
        let mut distinct = shifts.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert!(distinct.len() > 32, "{shifts:?}");
    }

    #[test]
    fn a_mapping_error_shows_its_cause() {
        let error = MappingError::new(std::io::Error::other("offline"));
        assert_eq!(error.to_string(), "offline");
        assert_eq!(error.into_inner().to_string(), "offline");
    }
}
