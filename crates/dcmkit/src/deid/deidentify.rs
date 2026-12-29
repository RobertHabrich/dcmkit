//! Applying a [`Profile`] to a data set (REQ-DEID-0002 … REQ-DEID-0004), in memory or through the
//! minimal-change edit (REQ-DEID-0005).

use std::collections::HashSet;

use crate::core::{CharacterRepertoire, Tag, Vr};
use crate::dictionary::cid::{Code, DEIDENTIFICATION_METHOD};
use crate::dictionary::{EDITION, tags, uids};
use crate::iod::iod_for_sop_class;
use crate::object::{
    DataElement, Dataset, DicomFile, FileMeta, SetError, SpecificCharacterSet, Value, split_values,
    trim_padding,
};
use crate::parser::{EditError, IllegalReason, TagPath};

use crate::deid::dates::{shift_date, shift_date_time};
use crate::deid::iod_types::{Requirement, Scope};
use crate::deid::pixel_data::may_hold_pixel_data;
use crate::deid::{
    Action, Mapping, MappingError, MemoryMapping, Options, Profile, ProfileOption, Rule,
    additional_rule_for, rule_for, safe_private_tag,
};

/// Why a data set could not be de-identified. The data set may then be partly de-identified:
/// discard it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DeidError {
    /// The [`Mapping`] failed to give the replacement for an element.
    #[error("the mapping failed to replace {tag}: {source}")]
    Mapping {
        /// The element whose replacement was asked for.
        tag: Tag,
        /// What the mapping failed with.
        #[source]
        source: MappingError,
    },
    /// The value of the element was left unread ([`Value::Deferred`]), and its action reads it:
    /// a UID to replace (`U`), an identifier to map to a dummy (`D`, Patient ID), a date to
    /// shift or a value to clean (`C`), a De-identification Method to append to. Load the data set
    /// first ([`Dataset::load_deferred`]). Under the Clean Structured Content Option, a
    /// Referenced Content Item Identifier (0040,DB73) in a content tree that lost Content Items
    /// is read too, to renumber it; one left unread fails before any identifier of the tree is
    /// changed. Removing, emptying and keeping read no value. An earlier De-identification
    /// Method (0012,0063) or Code Sequence (0012,0064) left unread fails before anything is
    /// changed.
    #[error("the value of {tag} was left unread, and de-identifying it reads it; load it first")]
    Deferred {
        /// The element.
        tag: Tag,
    },
    /// The element should hold a sequence an action adds to, and holds bytes instead, such as a
    /// De-identification Method Code Sequence (0012,0064) encoded as UN and not read as items.
    /// Nothing has been changed.
    #[error("{tag} is not read as a sequence, and de-identifying adds an item to it")]
    NotASequence {
        /// The element.
        tag: Tag,
    },
    /// The input is a DICOMDIR: a file of Media Storage Directory Storage, or a data set holding
    /// a Directory Record Sequence (0004,1220). Its directory records repeat the identifying
    /// attributes of the files it indexes, and de-identifying them one by one would not keep them
    /// in step with those files: rebuild the DICOMDIR from the de-identified files instead.
    /// Nothing has been changed.
    #[error("a DICOMDIR is not de-identified; rebuild it from the de-identified files")]
    Directory,
    /// The replacement could not be stored as a value of the element's VR, such as a dummy from
    /// a [`Mapping`] longer than the VR allows.
    #[error("cannot set {tag}: {source}")]
    Set {
        /// The element.
        tag: Tag,
        /// Why the value was refused.
        #[source]
        source: SetError,
    },
    /// The minimal-change edit refused the input or the edits that de-identify it
    /// ([`Deidentifier::deidentify_bytes`]): an input it does not read up to its data set
    /// ([`EditError::Read`]), or a replacement its element cannot hold under the header it keeps,
    /// such as a value too long for a short length field. Nothing is returned.
    #[error("the edit refused to de-identify the input: {0}")]
    Edit(#[source] EditError),
    /// Reading the input stops at a defect, at this byte offset, that leaves the rest unknowable,
    /// such as a truncation: an offset in the input, except within a deflated data set, where it
    /// is an offset in the inflated stream; a deflated data set that does not inflate stops
    /// reading where it starts, at its offset in the input
    /// ([`Deidentifier::deidentify_bytes`]). The edit would copy the bytes past it unseen, and
    /// they could hold identifying values: the input is refused rather than half de-identified.
    /// Nothing is returned.
    #[error("reading stops at the defect at byte offset {offset}; what follows is not seen")]
    Unreadable {
        /// Where reading stops.
        offset: u64,
    },
    /// The input holds an element that a [`Dataset`] cannot hold, so that de-identifying the data
    /// set would leave it unseen: an element whose tag an earlier one in the same data set or item
    /// has ([`Deidentifier::deidentify_bytes`]). Nothing is returned.
    #[error("{path} is in its data set twice, and the second is not seen")]
    Unrepresented {
        /// The path of the element, which names the first with its tag.
        path: TagPath,
    },
}

/// De-identifies data sets by a [`Profile`], drawing replacements from one [`Mapping`] across
/// every data set it is given, so that instances de-identified by one `Deidentifier` stay related
/// (REQ-DEID-0002, REQ-DEID-0003, REQ-DEID-0004; PS3.15 Annex E).
///
/// A DICOMDIR is refused ([`DeidError::Directory`]): it is to be rebuilt from the de-identified
/// files. Every element of group 0004, which belongs in a DICOMDIR only, is removed, at the top
/// level and in every item (PS3.15 §E.1.1: "All Data Elements with a Group Number of 0004").
/// So is every element of the groups 0001, 0003, 0005, 0007 and FFFF, which are neither private
/// nor standard and shall not be used (PS3.5 §7.1, PS3.5 §7.8.1; [`Tag::is_illegal_group`]), and
/// every element of group 0002 or of the command group 0000 found in the data set, which belong
/// in the File Meta Information (PS3.10 §7.1) and in a DIMSE command (PS3.5 §7.1, §7.5.1), never
/// in a stored data set ([`IllegalReason`]): no row of Table E.1-1 vouches for what they hold, and
/// no option keeps them, Retain Safe Private included. The File Meta Information is
/// de-identified on its own ([`deidentify_file`](Self::deidentify_file)).
///
/// An attribute that Table E.1-1 does not list, and that can identify the patient or lead back to
/// an original instance, is treated as another that Table E.1-1 does list, its counterpart in the
/// library's own table ([`additional_rule_for`]): below, "its row" is then the counterpart's,
/// while the type in the IOD that chooses among combined codes is the attribute's own. "No table
/// lists" means neither of the two. An attribute of a standard group that the dictionary does not
/// know, and neither table covers, is removed, at the top level and in every item, whatever the
/// options: nothing can be said of what it holds. (A Group Length (gggg,0000) is not meant.) With
/// [`Profile::table_only`] neither holds: Table E.1-1 is then the only table, and the attributes
/// it does not list are kept, known or not.
///
/// Text Value (0040,A160) is in the library's own table for the Content Items outside the content
/// trees that the Clean Structured Content Option goes through, such as those of a Protocol
/// Context Sequence (0040,0440) or a Specimen Localization Content Item Sequence (0040,0620): it
/// gets a dummy, or with the Clean Descriptors Option a cleaned value. In a Content Item gone
/// through by that option (below) whose Value Type (0040,A040) reads as TEXT the row does not act;
/// in one of any other Value Type, or none that can be read, a Text Value is no value of the
/// item, and the row acts. Inside a sequence that is `D`, a Text Value gets a dummy, with Clean
/// Descriptors too.
///
/// Each attribute of the remaining groups, at the top level and in every item of every sequence,
/// gets the action of its row of PS3.15 Table E.1-1 for the profile's options ([`rule_for`],
/// [`Rule::action`]):
/// - `X` removes it; `Z` empties it; `K` keeps it, and a kept sequence has its items
///   de-identified (Table E.1-1a); an attribute no table lists is kept likewise, except inside a
///   sequence that is `D` (below).
/// - `D` replaces it with a dummy: from [`Mapping::dummy`] for the VRs AE, CS, LO, LT, PN, SH, ST,
///   UC, UR and UT; `19000101` for DA, `000000` for TM, `19000101000000` for DT, `000D` for AS,
///   `0` for DS and IS; a zero value for the binary VRs (one number, or a word of the VR's size,
///   AT `(0000,0000)`); a new UID from [`Mapping::uid`] for UI. A sequence gets one empty item if
///   it has none; otherwise its items are de-identified, and inside them, and inside every
///   sequence nested in them, an attribute no table lists gets a dummy too, except for
///   the coded and numeric VRs CS, UI, AT, IS, DS, US, SS, UL, SL, UV, SV, FL and FD, which are
///   kept: the free text of a Content Sequence (0040,A730) and the codes of a Person
///   Identification Code Sequence (0040,1101) do not survive, their Value Types and class UIDs
///   do. A Referenced Content Item Identifier (0040,DB73) is kept too, whatever its VR (such as
///   UN): it is a position in a content tree, not the patient's, and the Clean Structured Content
///   Option repairs it (below). An attribute a table lists keeps its own row there. An attribute
///   of the library's own table that may have several values (its VM in PS3.6), such as Frame Label
///   Vector (0018,2002), gets a dummy for each value, an empty one staying empty; one dummy alone
///   where theirs would not fit the 65534 bytes of an Explicit VR value of its VR (PS3.5 §7.1.2).
///   An attribute of Table E.1-1 always gets one for its whole value.
/// - `U` replaces each UID with [`Mapping::uid`]'s, and writes the element as UI, the VR PS3.6
///   gives every attribute that action applies to, whatever VR the input encoded it with (such
///   as CS, LO or UN): the value is read as UI's is, its values split at backslashes, each without
///   the spaces and NULLs around it, which no UID holds (PS3.5 §9.1), so that a UID maps alike
///   under any VR.
/// - `C` on a date (DA, DT) that the Retain Longitudinal Temporal Information With Modified Dates
///   Option gave it moves it by [`Mapping::date_shift`] of the patient; a time (TM) that option
///   gave it stays, since the shift is whole days; a DT without a day, or a value that is no date,
///   gets the Basic Profile's action instead. On any other value `C` asks [`Mapping::clean`], and
///   without a cleaned value applies the Basic Profile's action; for an attribute of the library's
///   own table that has several values, as for `D`, it asks for each that is not empty, and
///   applies that action to all if one gets no cleaned value. A mapping does not clean a sequence:
///   one gets the Basic Profile's action, such as `X/D` for a Waveform Annotation Sequence
///   (0040,B020) with the Clean Structured Content Option, or `X` for an Admitting Diagnoses Code
///   Sequence (0008,1084) with the Clean Descriptors Option; except for the three content trees of
///   the Clean Structured Content Option (below).
/// - The combined codes choose by the attribute's type in the IOD of the data set's SOP Class
///   UID (0008,0016) ([`iod_for_sop_class`]), at its level of nesting, the strictest type where
///   the IOD defines the attribute more than once, a 1C as a 1 and a 2C as a 2: `Z/D` is `D` for
///   Type 1, else `Z`; `X/Z` is `Z` for Type 2, else `X`; `X/D` is `D` for Type 1 and Type 2,
///   else `X` (PS3.15 Table E.1-1a: "X unless D is required to maintain IOD conformance", and a
///   few IODs make such an attribute Type 2, where removing it would break conformance);
///   `X/Z/D` is `D`, `Z` or `X` for Type 1, 2 or 3; `X/Z/U*` keeps a Type 1 sequence with its
///   items de-identified, where the contained instance UIDs, such as Referenced SOP Instance UID
///   (0008,1155), are `U`, and is `Z` for Type 2 and `X` for Type 3. Where the type is unknown
///   (no IOD for the SOP Class, or an attribute the IOD does not define there), the first
///   alternative: `X`, or `Z` for `Z/D`.
///
/// With the Clean Structured Content Option (PS3.15 §E.3.4), the content trees the option names,
/// a Content Sequence (0040,A730), an Acquisition Context Sequence (0040,0555) and a Specimen
/// Preparation Sequence (0040,0610), are cleaned by the concept names of PS3.15 Table E.3.4-1
/// ([`content_rules_for`](crate::deid::content_rules_for)) rather than given the Basic Profile's
/// action. The sequence stays, and each item is a Content Item, gone through as the items of a
/// kept sequence are: each attribute by its own row of Table E.1-1, one no table lists kept (or,
/// inside a sequence that is `D`, given a dummy as there). A nested Content Sequence is cleaned
/// the same way, through its own row; so are, inside a content tree, the items of
/// Specimen Preparation Step Content Item Sequence (0040,0612) and of Content Item Modifier
/// Sequence (0040,0441), which are Content Items too (PS3.3 §C.7.6.22, §10.2.1). Then, for each
/// Content Item:
/// - Its concept name is the Code Value (0008,0100) and Coding Scheme Designator (0008,0102) of
///   the first item of its Concept Name Code Sequence (0040,A043), their padding removed, with
///   its Value Type (0040,A040) (PS3.3 §C.17.3.2.1; `NUMERIC`, the Content Item Macro's term,
///   PS3.3 Table 10-2, as `NUM`). The Coding Scheme Version (0008,0103) is not compared, on
///   either side, neither the item's nor the one the table writes in brackets (`NCDR [2.0b]`,
///   PS3.16 §6.1): the designator identifies the coding scheme as a whole, a version being
///   needed only to resolve an ambiguity (PS3.3 §8.2), and matching an item of another version
///   errs toward cleaning it, as §E.3.4 asks also of codes an edition no longer lists. A concept
///   name that is absent (no Concept Name Code Sequence, one without items, a code in Long Code
///   Value (0008,0119) or URN Code Value (0008,0120) only) is not listed. One that cannot be read
///   fails closed: a Value Type, Code Value or Coding Scheme Designator left unread is a
///   [`DeidError::Deferred`]; a Concept Name Code Sequence not read as items, a code that is not
///   text, or a concept name the table lists with a Value Type absent, not text or unknown, gives
///   the item the treatment of an item of a sequence that is `D`, every attribute no table lists
///   getting a dummy unless coded or numeric (above), since it could be a listed one.
/// - A Content Item the table does not list for its Value Type gets nothing more: its value
///   attributes go by their own rows of Table E.1-1 too, so that a PNAME, DATE, TIME or
///   DATETIME gets its dummy or its option's action, a UIDREF a new UID, and a TEXT, NUM, CODE,
///   CONTAINER or reference stays as it is.
/// - A Content Item the table lists gets the action of its row for the profile's options
///   ([`ContentRule::action`](crate::deid::ContentRule::action): where two options disagree, column
///   order decides, so that Equipment Identification (DCM 121122) is kept with Retain Device
///   Identity and Clean Descriptors both). That action replaces the row of Table E.1-1 of its
///   value, the more specific rule (a UIDREF kept by Retain UIDs keeps its UID (0040,A124),
///   whose own row is `U`); its other attributes keep their own rows. Its value is Text Value
///   (0040,A160), Person Name (0040,A123), Date (0040,A121), Time (0040,A122), `DateTime`
///   (0040,A120) or UID (0040,A124) by its Value Type, the Referenced SOP Sequence (0008,1199)
///   of a COMPOSITE, IMAGE or WAVEFORM, the Measured Value Sequence (0040,A300) or Numeric Value
///   (0040,A30A) of a NUM, the Concept Code Sequence (0040,A168) of a CODE, and the children of
///   a CONTAINER (PS3.3 §C.18, §10.2):
///   - `X` removes the Content Item from its sequence, with its children; a by-reference
///     relationship to it is repaired (below).
///   - `D` gives the value a dummy: [`Mapping::dummy`] of VR UT for a TEXT and of VR PN for a
///     PNAME, `19000101`, `000000` and `19000101000000` for a DATE, TIME and DATETIME,
///     [`Mapping::uid`] for a UIDREF; a COMPOSITE, IMAGE or WAVEFORM keeps its reference with
///     each Referenced SOP Instance UID (0008,1155) replaced through [`Mapping::uid`], consistent
///     with the rest of the run, its class and the rest by their own rows. A NUM, CODE or
///     CONTAINER has no dummy (the table gives them none): it is removed.
///   - `X/D` is `D` on a Content Item, whatever its type: a policy for content, departing from
///     the first alternative taken for an attribute whose type is unknown (above), since a
///     template of PS3.16 may require the Content Item, and this library has no template's
///     table to tell.
///   - `K` keeps the value as it is; a sequence value is kept as `K` keeps a sequence, its items
///     by their own rows, and a CONTAINER's children are cleaned as any.
///   - `C` that the Retain Longitudinal Temporal Information With Modified Dates Option gave
///     moves a DATE or DATETIME by the patient's shift and keeps a TIME, as for an attribute;
///     on a TEXT, another option's `C` (Clean Descriptors) asks [`Mapping::clean`] for Text
///     Value (0040,A160) as VR UT. Without a value so cleaned, the row's Basic Profile action
///     applies, `X/D` as `D`.
///
/// A Content Item removed moves those after it, since a Content Item is identified by its
/// position: the item numbers, from 1, of the Content Sequence (0040,A730) items on the path from
/// the root, the root itself being `1` (PS3.3 §C.17.3.2.5). A content tree is the outermost
/// Content Sequence cleaned, its root the data set or item that holds it (for an SR, the
/// top-level data set); the items of the other sequences of Content Items (Acquisition Context,
/// Specimen Preparation Step Content Item, Content Item Modifier) hold no position. Once a tree is
/// cleaned, if it lost a Content Item (a Content Sequence of it not read as items, removed as
/// below, counts as one), each Referenced Content Item Identifier (0040,DB73) in it, of a
/// by-reference Content Item or of a cell of a TABLE (PS3.3 §C.18.10), is resolved against the
/// tree as it was:
/// - One that points at a Content Item still there is renumbered to its position now.
/// - One that points at a Content Item removed, or inside one, is removed with the item that
///   holds it: the by-reference Content Item, or the item of Cell Values Sequence (0040,A808).
///   A by-reference Content Item so removed moves those after it, and may leave other references
///   pointing at nothing: those go too, until none does.
/// - One that does not resolve against the tree as it was (not read as UL values, a first value
///   other than 1, a 0, a position beyond the tree or inside a Content Sequence not read as items)
///   is removed with its item likewise: renumbering it would be a guess.
///
/// A tree that lost no Content Item keeps its identifiers as they are, resolvable or not. Where
/// it lost one, an identifier left unread is a [`DeidError::Deferred`], before any is changed.
/// Removing an item for its reference can break a requirement of its template or IOD, such as
/// the SELECTED FROM a SCOORD needs, or leave a CONTAINER with an empty Content Sequence or a
/// TABLE with an empty Cell Values Sequence: that is not repaired.
///
/// The other sequences that are `C` with the option, such as Waveform Annotation Sequence,
/// keep the Basic Profile's action (above). The option is recorded as any other (below).
///
/// A sequence whose items were not read as such, encoded as UN (PS3.5 §6.2.2) with its value
/// kept as bytes or left unread, cannot be de-identified item by item: wherever its action would
/// keep it or go into its items (`K`, `C`, `U`, `D`, `X/Z/U*` on Type 1, or no row at all), it is
/// removed, without its value being read. A sequence encoded as UN under a tag the dictionary
/// does not know, such as one a later edition of the standard added, cannot be told from any
/// other UN value (PS3.5 §6.2.2); it is removed as every attribute the dictionary does not know
/// (above). Only with [`Profile::table_only`] is it judged by its VR UN: at the top level or in a
/// kept sequence it then stays as bytes, and inside a sequence that is `D` it gets a dummy
/// (zeros).
///
/// Patient ID (0010,0020) has `Z`, which would make the patients of a run one: it gets
/// [`Mapping::dummy`]'s value instead (Table E.1-1a allows a dummy for `Z`), so that instances of
/// one patient stay together. Other `Z` attributes are emptied.
///
/// Where options disagree, Retain Longitudinal Temporal Information With Modified Dates wins over
/// Retain Device Identity on the device dates and times both name, such as Date of Last
/// Calibration (0018,1200): device dates kept as they are would give the shift away. ([`Profile`]
/// refuses With Full Dates together with With Modified Dates.)
///
/// Private attributes are removed, unless the profile has the Retain Safe Private Option
/// (PS3.15 §E.3.10): then an element that Table E.3.10-1 lists for its Private Creator
/// ([`safe_private_tag`], with the creator's padding removed) is kept, a listed sequence with
/// its items de-identified, each element on its own merits. A listed sequence whose items were not
/// read (bytes, as UN, or a value left unread) is removed, at any depth, since the table's row
/// says it is one and nothing in it was de-identified. A Private Creator element stays as long as
/// an element of its block does.
///
/// At the end, the data set records what was done (PS3.15 §E.1.1, PS3.3 §C.7.1.1): Patient
/// Identity Removed (0012,0062) `YES`; a value of De-identification Method (0012,0063) and an
/// item of De-identification Method Code Sequence (0012,0064) for the Basic Profile and for each
/// option, from CID 7050 ([`DEIDENTIFICATION_METHOD`]), after those an earlier de-identification
/// left; one more value of De-identification Method, `dcmkit additional attributes, DICOM` and
/// the [edition](crate::dictionary::EDITION) of the tables, for the library's own table, unless
/// the profile leaves it out ([`Profile::table_only`]); a last one, `dcmkit: pixel data not
/// examined`, where the data set holds pixel data (below); and Longitudinal Temporal Information
/// Modified (0028,0303) (PS3.15 §E.3.6): `UNMODIFIED` with the Retain Longitudinal Temporal
/// Information With Full Dates Option, `MODIFIED` with the With Modified Dates Option, else
/// `REMOVED`.
///
/// **`YES` is written although pixel data is never looked at.** PS3.3 §C.7.1.1 defines it as "The
/// true identity of the Patient has been removed from the Attributes and the Pixel Data", and
/// PS3.15 §E.1.1 requires it of every de-identifier; but text burned into the image, and a face
/// that can be recognized, stay. So the copy says in De-identification Method `dcmkit: pixel data
/// not examined` where, once de-identified, it holds pixel data at any depth, loaded or left
/// unread, or was read in part and so may ([`PixelDataDeclaration::present`]): whatever the
/// profile, and also where Burned In Annotation (0028,0301) is `NO`, which is the file's claim.
/// An Icon Image Sequence (0088,0200) that was removed does not count. No code says it, since CID
/// 7050 has none. [`PixelDataDeclaration`] tells which images to look at.
///
/// Only Pixel Data (7FE0,0010), Float Pixel Data (7FE0,0008) and Double Float Pixel Data
/// (7FE0,0009) count. Image data elsewhere is not examined either, and the copy does not say so:
/// in a private element the Retain Safe Private Option keeps, such as Frame Pixel Data (2001,xx7D)
/// of `Philips Imaging DD 001`; in the retired Variable Pixel Data (7Fxx,0010), which every profile
/// keeps, except inside a sequence that is `D`; and in a value that was not read as items, where
/// one is kept.
///
/// [`PixelDataDeclaration`]: crate::deid::PixelDataDeclaration
/// [`PixelDataDeclaration::present`]: crate::deid::PixelDataDeclaration::present
///
/// Each element added or replaced drops the Group Length (gggg,0000) of its group, which no
/// longer holds, as removing one does.
///
/// Values left unread are read by no action that does not need them (`X`, `Z`, `K`, a fixed
/// dummy); one that an action needs is a [`DeidError::Deferred`].
///
/// # Examples
/// ```
/// use dcmkit::deid::{Deidentifier, Profile};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::Dataset;
///
/// let mut first = Dataset::new();
/// first.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
/// first.set_uid(tags::STUDY_INSTANCE_UID, "1.2.3.4")?;
/// first.set_str(tags::PATIENT_NAME, "Doe^John")?;
/// first.set_str(tags::PATIENT_ID, "PAT-0001")?;
/// let mut second = first.clone();
///
/// let mut deidentifier = Deidentifier::new(Profile::BASIC);
/// deidentifier.deidentify(&mut first)?;
/// deidentifier.deidentify(&mut second)?;
///
/// let name = first.get(tags::PATIENT_NAME).unwrap();
/// assert_eq!(name.value_len(), 0, "Z: emptied");
/// let study = first.get(tags::STUDY_INSTANCE_UID).unwrap().strings()?;
/// assert_ne!(study, ["1.2.3.4"], "U: replaced");
/// assert_eq!(second.get(tags::STUDY_INSTANCE_UID).unwrap().strings()?, study, "consistently");
/// assert_eq!(first.get(tags::PATIENT_ID).unwrap().strings()?, ["DEID1"]);
/// assert_eq!(first.get(tags::PATIENT_IDENTITY_REMOVED).unwrap().strings()?, ["YES"]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Deidentifier<M: Mapping = MemoryMapping> {
    profile: Profile,
    mapping: M,
}

impl Deidentifier {
    /// A de-identifier by `profile`, with a [`MemoryMapping`] for the run.
    #[must_use]
    pub fn new(profile: Profile) -> Deidentifier {
        Deidentifier::with_mapping(profile, MemoryMapping::new())
    }
}

impl<M: Mapping> Deidentifier<M> {
    /// A de-identifier by `profile`, drawing replacements from `mapping`.
    #[must_use]
    pub fn with_mapping(profile: Profile, mapping: M) -> Deidentifier<M> {
        Deidentifier { profile, mapping }
    }

    /// The profile applied.
    #[must_use]
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// The mapping, with every replacement made so far.
    #[must_use]
    pub fn mapping(&self) -> &M {
        &self.mapping
    }

    /// The mapping, with every replacement made so far, ending the run.
    #[must_use]
    pub fn into_mapping(self) -> M {
        self.mapping
    }

    /// De-identifies `dataset` in place, as the [type](Deidentifier) describes.
    ///
    /// A data set that holds a Directory Record Sequence (0004,1220) is a DICOMDIR's, and is
    /// refused unchanged ([`DeidError::Directory`]): rebuild the DICOMDIR from the de-identified
    /// files.
    ///
    /// Of a data set read in part ([`Dataset::unread_from`]), what was read is de-identified, and
    /// the marks stay, so that a writer refuses it still.
    ///
    /// # Errors
    /// A [`DeidError`]; the data set may then be partly de-identified, except where the error
    /// says nothing was changed.
    pub fn deidentify(&mut self, dataset: &mut Dataset<'_>) -> Result<(), DeidError> {
        if dataset.get(tags::DIRECTORY_RECORD_SEQUENCE).is_some() {
            return Err(DeidError::Directory);
        }
        check_history(dataset)?;
        let options = self.profile.options();
        let iod = dataset
            .get(tags::SOP_CLASS_UID)
            .and_then(DataElement::value_bytes)
            .and_then(|bytes| trim_padding(Vr::Ui, bytes))
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(iod_for_sop_class);
        let patient = match dataset.get(tags::PATIENT_ID) {
            None => Some(Vec::new()),
            Some(element) if element.is_deferred() => None,
            Some(element) => Some(
                original(element)
                    .map(trim_leading_spaces)
                    .unwrap_or_default()
                    .to_vec(),
            ),
        };
        let mut run = Run {
            options,
            table_only: self.profile.is_table_only(),
            mapping: &mut self.mapping,
            patient,
            shift: None,
            content_depth: 0,
            text_item: false,
            tree: None,
        };
        run.level(dataset, &Scope::top(iod), false)?;
        record(dataset, self.profile)
    }

    /// De-identifies the data set of `file` ([`deidentify`](Self::deidentify)), and replaces
    /// its File Meta Information and preamble with a description of this library as the
    /// de-identifying application (PS3.15 §E.1.1, which names the Application Entity Titles,
    /// Presentation Addresses, implementation information and private information it may hold):
    /// - the 128-byte preamble is zeroed;
    /// - of the File Meta Information only File Meta Information Version (0002,0001), Media
    ///   Storage SOP Class UID (0002,0002), Media Storage SOP Instance UID (0002,0003) and
    ///   Transfer Syntax UID (0002,0010) are kept; every other element is removed, such as the
    ///   Application Entity Titles (0002,0016) to (0002,0018), the Presentation Addresses
    ///   (0002,0026) to (0002,0028), the RTV elements (0002,0031) to (0002,0038), the private
    ///   information (0002,0100) and (0002,0102), and elements this edition does not know;
    /// - Implementation Class UID (0002,0012) and Implementation Version Name (0002,0013) are
    ///   this library's ([`parser::IMPLEMENTATION_CLASS_UID`],
    ///   [`parser::IMPLEMENTATION_VERSION_NAME`]);
    /// - Media Storage SOP Instance UID is replaced through the same mapping, so that it stays the
    ///   data set's SOP Instance UID (unless the profile retains UIDs, PS3.15 Table E.1-1).
    ///
    /// A DICOMDIR, a file whose Media Storage SOP Class UID is Media Storage Directory Storage,
    /// is refused unchanged ([`DeidError::Directory`]): rebuild it from the de-identified files.
    ///
    /// # Errors
    /// As [`deidentify`](Self::deidentify); the file is changed only once its data set is
    /// de-identified.
    ///
    /// [`parser::IMPLEMENTATION_CLASS_UID`]: crate::parser::IMPLEMENTATION_CLASS_UID
    /// [`parser::IMPLEMENTATION_VERSION_NAME`]: crate::parser::IMPLEMENTATION_VERSION_NAME
    pub fn deidentify_file(&mut self, file: &mut DicomFile<'_>) -> Result<(), DeidError> {
        if is_directory(&file.meta) {
            return Err(DeidError::Directory);
        }
        self.deidentify(&mut file.dataset)?;
        file.preamble = [0; DicomFile::PREAMBLE_LEN];
        file.meta = self.deidentified_meta(&file.meta)?;
        Ok(())
    }

    /// The File Meta Information `meta` reduced and completed as
    /// [`deidentify_file`](Self::deidentify_file) describes.
    fn deidentified_meta<'a>(&mut self, meta: &FileMeta<'a>) -> Result<FileMeta<'a>, DeidError> {
        let mut elements = Dataset::new();
        // What a read cut short did not read of the group is missing from the new one too.
        elements.set_unread_from(meta.elements().unread_from());
        for tag in [
            tags::FILE_META_INFORMATION_VERSION,
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            tags::TRANSFER_SYNTAX_UID,
        ] {
            if let Some(element) = meta.elements().get(tag) {
                elements.insert(element.clone());
            }
        }
        let tag = tags::IMPLEMENTATION_CLASS_UID;
        elements
            .set_uid(tag, crate::parser::IMPLEMENTATION_CLASS_UID)
            .map_err(|source| DeidError::Set { tag, source })?;
        let tag = tags::IMPLEMENTATION_VERSION_NAME;
        elements
            .set_str(tag, crate::parser::IMPLEMENTATION_VERSION_NAME)
            .map_err(|source| DeidError::Set { tag, source })?;
        let tag = tags::MEDIA_STORAGE_SOP_INSTANCE_UID;
        let replace = rule_for(tag)
            .is_some_and(|rule| option_action(rule, self.profile.options()) == Action::Uid);
        if replace && elements.get(tag).is_some() {
            let mut run = Run {
                options: self.profile.options(),
                table_only: self.profile.is_table_only(),
                mapping: &mut self.mapping,
                patient: Some(Vec::new()),
                shift: None,
                content_depth: 0,
                text_item: false,
                tree: None,
            };
            run.uid(&mut elements, tag)?;
        }
        Ok(FileMeta::new(elements))
    }
}

/// Whether `meta` is a DICOMDIR's: its Media Storage SOP Class UID is Media Storage Directory
/// Storage.
fn is_directory(meta: &FileMeta<'_>) -> bool {
    meta.elements()
        .get(tags::MEDIA_STORAGE_SOP_CLASS_UID)
        .and_then(DataElement::value_bytes)
        .map(trim_ui)
        .is_some_and(|uid| uid == uids::MEDIA_STORAGE_DIRECTORY_STORAGE.as_bytes())
}

mod content;
mod edit;
mod references;

use content::CONTENT_ITEM_SEQUENCES;

/// The action of `rule` for `options`, with Modified Dates winning where it has one: over Retain
/// Device Identity on the device dates (the other option it disagrees with, With Full Dates, a
/// [`Profile`] refuses).
fn option_action(rule: &Rule, options: Options) -> Action {
    let modified = ProfileOption::RetainLongitudinalModifiedDates;
    if options.contains(modified)
        && let Some(&(_, action)) = rule.options.iter().find(|(o, _)| *o == modified)
    {
        return action;
    }
    rule.action(options)
}

/// What is done to one attribute, a combined code resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Remove,
    Zero,
    Dummy,
    Keep,
    Clean,
    Uid,
}

/// Resolves the combined codes of `action` by the attribute's `requirement` (PS3.15 Table
/// E.1-1a): the alternative the type needs, or the first where the type is unknown. `X/Z/U*` on
/// a Type 1 sequence keeps it, its contained instance UIDs replaced as their own rows say.
///
/// `X/D` is "X unless D is required to maintain IOD conformance (Type 3 versus Type 1)", but
/// some IODs make such an attribute Type 2 (RT Plan Date (300A,0006) in the RT General Plan
/// Module): removing it would break conformance, so it gets `D` as a Type 1 does.
fn resolve(action: Action, requirement: Option<Requirement>) -> Step {
    use Requirement::{Present, Value};
    match (action, requirement) {
        (Action::Dummy, _)
        | (Action::RemoveOrDummy, Some(Value | Present))
        | (Action::ZeroOrDummy | Action::RemoveOrZeroOrDummy, Some(Value)) => Step::Dummy,
        (Action::Zero | Action::ZeroOrDummy, _)
        | (
            Action::RemoveOrZero | Action::RemoveOrZeroOrDummy | Action::RemoveOrZeroOrUid,
            Some(Present),
        ) => Step::Zero,
        (Action::Keep, _) | (Action::RemoveOrZeroOrUid, Some(Value)) => Step::Keep,
        (Action::Clean, _) => Step::Clean,
        (Action::Uid, _) => Step::Uid,
        (
            Action::Remove
            | Action::RemoveOrZero
            | Action::RemoveOrDummy
            | Action::RemoveOrZeroOrDummy
            | Action::RemoveOrZeroOrUid,
            _,
        ) => Step::Remove,
    }
}

/// One `deidentify` call.
struct Run<'m, M> {
    options: Options,
    /// Whether Table E.1-1 is the only table ([`Profile::table_only`]).
    table_only: bool,
    mapping: &'m mut M,
    /// The original Patient ID of the top-level data set, padding removed; `None` if it was
    /// left unread.
    patient: Option<Vec<u8>>,
    /// The patient's date shift, once asked for.
    shift: Option<i32>,
    /// How many content trees cleaned by Table E.3.4-1 the attribute at hand is inside
    /// ([`content_items`](Self::content_items)).
    content_depth: u32,
    /// Whether the attributes at hand are those of a TEXT Content Item so cleaned itself, not of an
    /// item of another sequence in it: Table E.3.4-1 decides on its Text Value.
    text_item: bool,
    /// The content tree being cleaned, whose by-reference relationships are repaired once it is
    /// ([`content_items`](Self::content_items)).
    tree: Option<references::Tree>,
}

impl<M: Mapping> Run<'_, M> {
    /// De-identifies the attributes of one data set or item, `scope` the IOD's attributes there;
    /// `dummied` if it is inside a sequence that is `D`.
    fn level(
        &mut self,
        dataset: &mut Dataset<'_>,
        scope: &Scope,
        dummied: bool,
    ) -> Result<(), DeidError> {
        self.level_except(dataset, scope, dummied, &[])
    }

    /// [`level`](Self::level), leaving the standard attributes `skip` as they are, for the
    /// caller to act on.
    fn level_except(
        &mut self,
        dataset: &mut Dataset<'_>,
        scope: &Scope,
        dummied: bool,
        skip: &[Tag],
    ) -> Result<(), DeidError> {
        let all: Vec<Tag> = dataset
            .iter()
            .map(|element| element.tag)
            .filter(|tag| !skip.contains(tag))
            .collect();
        let mut creators = Vec::new();
        let mut kept_blocks = HashSet::new();
        for tag in all {
            if tag.is_private_creator() {
                creators.push(tag);
            } else if tag.is_private() {
                if self.private(dataset, tag, dummied)?
                    && let Some(creator) = tag.private_creator()
                {
                    kept_blocks.insert(creator);
                }
            } else if tag.group == DIRECTORY_GROUP {
                // A DICOMDIR's alone, at any depth (PS3.15 §E.1.1).
                dataset.remove(tag);
            } else if IllegalReason::of(tag).is_some() {
                // Neither private nor standard, and not to be used (PS3.5 §7.1, §7.8.1); or the
                // File Meta Information's or a DIMSE command's, out of place in a stored data set
                // (PS3.10 §7.1; PS3.5 §7.1, §7.5.1): no row of Table E.1-1 vouches for what they
                // hold.
                dataset.remove(tag);
            } else {
                self.public(dataset, tag, scope, dummied)?;
            }
        }
        for creator in creators {
            if !kept_blocks.contains(&creator) {
                dataset.remove(creator);
            }
        }
        Ok(())
    }

    /// A private element: removed, or with the Retain Safe Private Option kept if Table E.3.10-1
    /// lists it for its creator (PS3.15 §E.3.10). Whether it was kept.
    fn private(
        &mut self,
        dataset: &mut Dataset<'_>,
        tag: Tag,
        dummied: bool,
    ) -> Result<bool, DeidError> {
        let clean = rule_for(tag).is_some_and(|rule| rule.action(self.options) == Action::Clean);
        let listed = clean
            .then(|| {
                tag.private_creator()
                    .and_then(|creator| dataset.get(creator))
                    .and_then(DataElement::value_bytes)
                    .and_then(creator_name)
                    .and_then(|creator| safe_private_tag(creator, tag))
            })
            .flatten();
        // A private attribute in UN has no VR of the dictionary's: the table's row says SQ, and
        // bytes or a value left unread hold items nobody went through (PS3.5 §6.2.2).
        let unseen = listed.is_some_and(|row| row.vrs.contains(&Vr::Sq))
            && dataset
                .get(tag)
                .is_some_and(|element| !matches!(element.value, Value::Sequence(_)));
        let safe = listed.is_some() && !unseen;
        if safe {
            self.items(dataset, tag, &Scope::default(), dummied)?;
        } else {
            dataset.remove(tag);
        }
        Ok(safe)
    }

    /// The row of Table E.1-1 the standard attribute `tag` goes by: its own, or its counterpart's
    /// by the library's table; none for the Text Value (0040,A160) of a TEXT Content Item that Table
    /// E.3.4-1 decides on.
    fn rule(&self, tag: Tag) -> Option<&'static Rule> {
        let listed = rule_for(tag);
        if listed.is_some() || self.table_only || (tag == tags::TEXT_VALUE && self.text_item) {
            return listed;
        }
        additional_rule_for(tag).map(|row| row.counterpart)
    }

    /// A standard element: its row's action; without a row, removed if the dictionary does not
    /// know it either ([`is_unknown`]), else kept, or inside a sequence that is `D`
    /// ([`dummied`](Self::level)) a dummy unless of a coded or numeric VR ([`KEPT_IN_DUMMY`]) or a
    /// Referenced Content Item Identifier (0040,DB73).
    /// A sequence without a row whose items are Content Items ([`CONTENT_ITEM_SEQUENCES`]) is
    /// gone through as content inside a content tree being cleaned.
    fn public(
        &mut self,
        dataset: &mut Dataset<'_>,
        tag: Tag,
        scope: &Scope,
        dummied: bool,
    ) -> Result<(), DeidError> {
        let Some(rule) = self.rule(tag) else {
            if !self.table_only && is_unknown(tag) {
                dataset.remove(tag);
                return Ok(());
            }
            let Some(element) = dataset.get(tag) else {
                return Ok(());
            };
            let vr = element.vr;
            return if is_undecoded_sequence(element) {
                dataset.remove(tag);
                Ok(())
            } else if matches!(element.value, Value::Sequence(_)) {
                if self.content_depth > 0 && CONTENT_ITEM_SEQUENCES.contains(&tag) {
                    self.content_items(dataset, tag, &scope.items(tag), dummied)
                } else {
                    self.items(dataset, tag, &scope.items(tag), dummied)
                }
            } else if dummied
                && !KEPT_IN_DUMMY.contains(&vr)
                // A position in a content tree, whatever its VR (PS3.3 §C.17.3.2.5).
                && tag != tags::REFERENCED_CONTENT_ITEM_IDENTIFIER
            {
                self.dummy(dataset, tag, vr)
            } else {
                Ok(())
            };
        };
        let step = if dummied && tag == tags::TEXT_VALUE {
            Step::Dummy
        } else {
            resolve(option_action(rule, self.options), scope.requirement(tag))
        };
        self.apply(dataset, tag, step, rule, scope, dummied)
    }

    fn apply(
        &mut self,
        dataset: &mut Dataset<'_>,
        tag: Tag,
        step: Step,
        rule: &Rule,
        scope: &Scope,
        dummied: bool,
    ) -> Result<(), DeidError> {
        self.note_unread_content(dataset, tag);
        let Some(element) = dataset.get(tag) else {
            return Ok(());
        };
        let vr = element.vr;
        if is_undecoded_sequence(element) && step != Step::Zero {
            // Its items cannot be gone through, nor its value kept or replaced as a whole.
            dataset.remove(tag);
            return Ok(());
        }
        if matches!(element.value, Value::Sequence(_)) {
            return match step {
                Step::Remove => {
                    dataset.remove(tag);
                    Ok(())
                }
                Step::Zero => {
                    replace(
                        dataset,
                        DataElement::new(tag, vr, Value::Sequence(Vec::new())),
                    );
                    Ok(())
                }
                Step::Dummy if is_empty_sequence(dataset, tag) => {
                    let item = vec![Dataset::new()];
                    replace(dataset, DataElement::new(tag, vr, Value::Sequence(item)));
                    Ok(())
                }
                Step::Dummy => self.items(dataset, tag, &scope.items(tag), true),
                // The content trees of the Clean Structured Content Option: by Table E.3.4-1.
                Step::Clean if self.cleans_content(tag) => {
                    self.content_items(dataset, tag, &scope.items(tag), dummied)
                }
                // A mapping cleans values, not items: the Basic Profile's action instead.
                Step::Clean => {
                    let basic = basic_step(rule, scope, tag);
                    self.apply(dataset, tag, basic, rule, scope, dummied)
                }
                Step::Keep | Step::Uid => self.items(dataset, tag, &scope.items(tag), dummied),
            };
        }
        match step {
            Step::Remove => {
                dataset.remove(tag);
                Ok(())
            }
            Step::Zero if tag == tags::PATIENT_ID => self.patient_id(dataset, tag, vr),
            Step::Zero => {
                replace(dataset, DataElement::bytes(tag, vr, Vec::new()));
                Ok(())
            }
            Step::Keep => Ok(()),
            Step::Dummy => self.dummy(dataset, tag, vr),
            Step::Uid => self.uid(dataset, tag),
            Step::Clean => self.clean(dataset, tag, vr, rule, scope, dummied),
        }
    }

    /// The items of the sequence `tag`, if it is one, each de-identified in `scope`, `dummied`
    /// as [`level`](Self::level) has it.
    fn items(
        &mut self,
        dataset: &mut Dataset<'_>,
        tag: Tag,
        scope: &Scope,
        dummied: bool,
    ) -> Result<(), DeidError> {
        let count = match dataset.get(tag).map(|element| &element.value) {
            Some(Value::Sequence(items)) => items.len(),
            _ => return Ok(()),
        };
        let outer = std::mem::replace(&mut self.text_item, false);
        for index in 0..count {
            if let Some(item) = dataset.item_mut(tag, index) {
                self.level(item, scope, dummied)?;
            }
        }
        self.text_item = outer;
        Ok(())
    }

    /// Patient ID with `Z`: a dummy from the mapping for a value, so that one patient stays one.
    /// The value is the mapping's key without its padding, its leading spaces removed too (an LO's,
    /// PS3.5 Table 6.2-1).
    fn patient_id(&mut self, dataset: &mut Dataset<'_>, tag: Tag, vr: Vr) -> Result<(), DeidError> {
        let value = trim_leading_spaces(&read(dataset, tag)?).to_vec();
        if value.is_empty() {
            replace(dataset, DataElement::bytes(tag, vr, Vec::new()));
            return Ok(());
        }
        let dummy = self
            .mapping
            .dummy(vr, &value)
            .map_err(|source| DeidError::Mapping { tag, source })?;
        set_text(dataset, tag, vr, &[dummy])
    }

    /// `D`: a dummy of the VR; for an attribute of the library's own table that may have several
    /// values, one for each ([`dummies`](Self::dummies)).
    fn dummy(&mut self, dataset: &mut Dataset<'_>, tag: Tag, vr: Vr) -> Result<(), DeidError> {
        let fixed: &[u8] = match vr {
            Vr::Ae
            | Vr::Cs
            | Vr::Lo
            | Vr::Lt
            | Vr::Pn
            | Vr::Sh
            | Vr::St
            | Vr::Uc
            | Vr::Ur
            | Vr::Ut => {
                let value = read(dataset, tag)?;
                if self.by_values(tag, vr, &value) {
                    return self.dummies(dataset, tag, vr, &value);
                }
                let dummy = self
                    .mapping
                    .dummy(vr, &value)
                    .map_err(|source| DeidError::Mapping { tag, source })?;
                return set_text(dataset, tag, vr, &[dummy]);
            }
            Vr::Ui => return self.uid(dataset, tag),
            Vr::Da => b"19000101",
            Vr::Tm => b"000000",
            Vr::Dt => b"19000101000000",
            Vr::As => b"000D",
            Vr::Ds | Vr::Is => b"0 ",
            Vr::Us | Vr::Ss | Vr::Ow | Vr::Ob | Vr::Un => &[0; 2],
            Vr::Ul | Vr::Sl | Vr::Fl | Vr::At | Vr::Of | Vr::Ol => &[0; 4],
            Vr::Uv | Vr::Sv | Vr::Fd | Vr::Od | Vr::Ov => &[0; 8],
            // A sequence is handled before: an SQ element holding bytes, or a VR this match does
            // not know, is emptied, which discloses nothing.
            _ => &[],
        };
        replace(dataset, DataElement::bytes(tag, vr, fixed.to_vec()));
        Ok(())
    }

    /// Whether the value field `value` of the element `tag` is acted on value by value: the
    /// attribute is of the library's own table, may have several values, and has them here.
    fn by_values(&self, tag: Tag, vr: Vr, value: &[u8]) -> bool {
        !self.table_only
            && vr.is_backslash_delimited()
            && value.contains(&b'\\')
            && is_additional_of_many_values(tag)
    }

    /// `D` on the values of `value`, the field of the element `tag`: a dummy for each, an empty one
    /// staying empty. One dummy for the whole where theirs, as encoded, would not fit a value of
    /// `vr`.
    fn dummies(
        &mut self,
        dataset: &mut Dataset<'_>,
        tag: Tag,
        vr: Vr,
        value: &[u8],
    ) -> Result<(), DeidError> {
        let mut dummies = Vec::new();
        for original in values_of(dataset, vr, value) {
            dummies.push(if original.is_empty() {
                String::new()
            } else {
                self.mapping
                    .dummy(vr, original)
                    .map_err(|source| DeidError::Mapping { tag, source })?
            });
        }
        if dummies.is_empty() {
            // Delimiters alone: every value is empty.
            return Ok(());
        }
        let element = text_element(dataset, tag, vr, &dummies)?;
        if vr != Vr::Uc && element.value_len() > SHORT_FORM_MAX {
            let dummy = self
                .mapping
                .dummy(vr, value)
                .map_err(|source| DeidError::Mapping { tag, source })?;
            return set_text(dataset, tag, vr, &[dummy]);
        }
        replace(dataset, element);
        Ok(())
    }

    /// `C` on the values of `value`, the field of the element `tag`: each cleaned by the mapping, an
    /// empty one staying empty. `None` if the mapping has no answer for one.
    fn cleaned_values(
        &mut self,
        dataset: &Dataset<'_>,
        tag: Tag,
        vr: Vr,
        value: &[u8],
    ) -> Result<Option<Vec<String>>, DeidError> {
        let mut cleaned = Vec::new();
        for original in values_of(dataset, vr, value) {
            if original.is_empty() {
                cleaned.push(String::new());
                continue;
            }
            let answer = self
                .mapping
                .clean(tag, vr, original)
                .map_err(|source| DeidError::Mapping { tag, source })?;
            match answer {
                Some(value) => cleaned.push(value),
                None => return Ok(None),
            }
        }
        Ok(Some(cleaned))
    }

    /// `U`: every UID of the value replaced by the mapping's, the element written as UI whatever
    /// VR it was encoded with (the dictionary gives UI to every attribute of action `U`).
    fn uid(&mut self, dataset: &mut Dataset<'_>, tag: Tag) -> Result<(), DeidError> {
        let Some(element) = dataset.get(tag) else {
            return Ok(());
        };
        let bytes = element
            .value_bytes()
            .ok_or(DeidError::Deferred { tag })?
            .to_vec();
        let originals = uid_values(&bytes);
        let mut uids = Vec::with_capacity(originals.len());
        for original in originals {
            if original.is_empty() {
                uids.push(String::new());
                continue;
            }
            let uid = self
                .mapping
                .uid(&String::from_utf8_lossy(original))
                .map_err(|source| DeidError::Mapping { tag, source })?;
            uids.push(uid.as_str().to_owned());
        }
        set_text(dataset, tag, Vr::Ui, &uids)
    }

    /// `C`: where With Modified Dates gave it, a date shifted and a time kept; anything else
    /// cleaned by the mapping; the Basic Profile's action where neither gives a value.
    fn clean(
        &mut self,
        dataset: &mut Dataset<'_>,
        tag: Tag,
        vr: Vr,
        rule: &Rule,
        scope: &Scope,
        dummied: bool,
    ) -> Result<(), DeidError> {
        let modified = ProfileOption::RetainLongitudinalModifiedDates;
        // `option_action` lets With Modified Dates win wherever it has an action.
        let by_dates = self.options.contains(modified)
            && rule
                .options
                .iter()
                .any(|&(option, action)| option == modified && action == Action::Clean);
        if by_dates && vr == Vr::Tm {
            return Ok(());
        }
        let value = read(dataset, tag)?;
        let cleaned = match vr {
            Vr::Da | Vr::Dt if by_dates => self.shifted(tag, vr, &value)?,
            _ if self.by_values(tag, vr, &value) => {
                match self.cleaned_values(dataset, tag, vr, &value)? {
                    // Delimiters alone: every value is empty.
                    Some(values) if values.is_empty() => return Ok(()),
                    cleaned => cleaned,
                }
            }
            _ => self
                .mapping
                .clean(tag, vr, &value)
                .map_err(|source| DeidError::Mapping { tag, source })?
                .map(|value| vec![value]),
        };
        if let Some(values) = cleaned {
            return set_text(dataset, tag, vr, &values);
        }
        let basic = basic_step(rule, scope, tag);
        self.apply(dataset, tag, basic, rule, scope, dummied)
    }

    /// The DA or DT `value` of the element `tag`, each of its values moved by the patient's
    /// shift; `None` if one is no date, or a DT without a day.
    fn shifted(
        &mut self,
        tag: Tag,
        vr: Vr,
        value: &[u8],
    ) -> Result<Option<Vec<String>>, DeidError> {
        let shift = self.shift(tag)?;
        let shift_one = if vr == Vr::Da {
            shift_date
        } else {
            shift_date_time
        };
        Ok(split_values(vr, value).and_then(|values| {
            values
                .iter()
                .map(|v| {
                    std::str::from_utf8(v)
                        .ok()
                        .and_then(|v| shift_one(v, shift))
                })
                .collect::<Option<Vec<String>>>()
        }))
    }

    /// The patient's date shift, asked of the mapping once per data set.
    fn shift(&mut self, tag: Tag) -> Result<i32, DeidError> {
        if let Some(shift) = self.shift {
            return Ok(shift);
        }
        let patient = self.patient.as_deref().ok_or(DeidError::Deferred {
            tag: tags::PATIENT_ID,
        })?;
        let shift = self
            .mapping
            .date_shift(patient)
            .map_err(|source| DeidError::Mapping { tag, source })?;
        self.shift = Some(shift);
        Ok(shift)
    }
}

/// The group of the Directory Information a DICOMDIR alone holds (PS3.15 §E.1.1).
const DIRECTORY_GROUP: u16 = 0x0004;

/// The VRs an attribute no table lists keeps inside a sequence that is `D`: coded
/// and numeric values, which carry the structure of the content rather than the patient's.
const KEPT_IN_DUMMY: [Vr; 13] = [
    Vr::Cs,
    Vr::Ui,
    Vr::At,
    Vr::Is,
    Vr::Ds,
    Vr::Us,
    Vr::Ss,
    Vr::Ul,
    Vr::Sl,
    Vr::Uv,
    Vr::Sv,
    Vr::Fl,
    Vr::Fd,
];

/// The longest value, in bytes, of a VR with a 2-byte length under Explicit VR (PS3.5 §7.1.2): the
/// even one below 65535.
const SHORT_FORM_MAX: u64 = 65_534;

/// The values of the value field `value` of VR `vr`, split as the character set of `dataset` has it;
/// none if every one is empty.
fn values_of<'v>(dataset: &Dataset<'_>, vr: Vr, value: &'v [u8]) -> Vec<&'v [u8]> {
    dataset
        .character_set()
        .split_values(vr, value)
        .unwrap_or_default()
}

/// Whether `tag` is of the library's own table, and may have more than one value by the dictionary.
fn is_additional_of_many_values(tag: Tag) -> bool {
    rule_for(tag).is_none()
        && additional_rule_for(tag).is_some()
        && crate::dictionary::get(tag)
            .and_then(|entry| entry.vm)
            .is_some_and(|vm| !vm.is_single())
}

/// Whether the dictionary does not define the attribute `tag` of a standard group. A Group Length
/// (gggg,0000), which it does not list for each group (PS3.5 §7.2), counts as known.
fn is_unknown(tag: Tag) -> bool {
    !tag.is_group_length() && crate::dictionary::get(tag).is_none()
}

/// The Basic Profile's action of `rule` for the attribute `tag` of `scope`, for where an option's
/// `C` gives no value. No row cleans in the Basic Profile; should one, removing is safe.
fn basic_step(rule: &Rule, scope: &Scope, tag: Tag) -> Step {
    match resolve(rule.basic, scope.requirement(tag)) {
        Step::Clean => Step::Remove,
        step => step,
    }
}

/// Whether `element` is a sequence whose items were not read: VR SQ, or UN where the dictionary
/// has SQ (PS3.5 §6.2.2), with bytes or a value left unread.
fn is_undecoded_sequence(element: &DataElement<'_>) -> bool {
    !matches!(element.value, Value::Sequence(_))
        && (element.vr == Vr::Sq
            || (element.vr == Vr::Un
                && crate::dictionary::get(element.tag)
                    .is_some_and(|entry| entry.vrs.contains(&Vr::Sq))))
}

/// Fails, before anything is changed, if the earlier de-identification `record` adds to cannot be
/// read: a De-identification Method left unread, or a Code Sequence not read as items.
fn check_history(dataset: &Dataset<'_>) -> Result<(), DeidError> {
    let tag = tags::DEIDENTIFICATION_METHOD;
    if dataset.get(tag).is_some_and(DataElement::is_deferred) {
        return Err(DeidError::Deferred { tag });
    }
    let tag = tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE;
    match dataset.get(tag) {
        None => Ok(()),
        Some(element) if matches!(element.value, Value::Sequence(_)) => Ok(()),
        Some(element) if element.is_deferred() => Err(DeidError::Deferred { tag }),
        Some(_) => Err(DeidError::NotASequence { tag }),
    }
}

/// Whether the sequence `tag` has no items.
fn is_empty_sequence(dataset: &Dataset<'_>, tag: Tag) -> bool {
    matches!(
        dataset.get(tag).map(|element| &element.value),
        Some(Value::Sequence(items)) if items.is_empty()
    )
}

/// The value field of `element` without its trailing padding; `None` if it was left unread or
/// is no byte value.
fn original<'e>(element: &'e DataElement<'_>) -> Option<&'e [u8]> {
    let bytes = element.value_bytes()?;
    Some(trim_padding(element.vr, bytes).unwrap_or(bytes))
}

/// [`original`] of the element `tag`, owned: empty if absent, [`DeidError::Deferred`] if left
/// unread.
fn read(dataset: &Dataset<'_>, tag: Tag) -> Result<Vec<u8>, DeidError> {
    match dataset.get(tag) {
        None => Ok(Vec::new()),
        Some(element) => original(element)
            .map(<[u8]>::to_vec)
            .ok_or(DeidError::Deferred { tag }),
    }
}

/// `bytes` without their leading spaces: an LO's padding (PS3.5 Table 6.2-1), such as Patient
/// ID's, which a key must not tell apart.
fn trim_leading_spaces(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|&b| b != b' ').unwrap_or(bytes.len());
    bytes.get(start..).unwrap_or_default()
}

/// A UID's bytes without the padding (NULL, and leniently spaces), whatever the element's VR.
fn trim_ui(bytes: &[u8]) -> &[u8] {
    trim_padding(Vr::Ui, bytes).unwrap_or(bytes)
}

/// The UIDs of the value field `bytes`, whatever VR it was encoded with: read as a UI value is,
/// split at backslashes (PS3.5 §6.4), and each without the spaces and NULLs around it, the
/// padding of UI (NULL), of a string VR such as CS or LO (SPACE, leading ones insignificant too),
/// or of whatever UN held (PS3.5 Table 6.2-1). No UID holds either (PS3.5 §9.1), so two distinct
/// UIDs never read alike. Empty if every value is empty.
fn uid_values(bytes: &[u8]) -> Vec<&[u8]> {
    let padding = |b: &u8| *b == b' ' || *b == 0;
    let values: Vec<&[u8]> = bytes
        .split(|&b| b == b'\\')
        .map(|value| {
            let start = value
                .iter()
                .position(|b| !padding(b))
                .unwrap_or(value.len());
            let end = value
                .iter()
                .rposition(|b| !padding(b))
                .map_or(start, |i| i + 1);
            value.get(start..end).unwrap_or_default()
        })
        .collect();
    if values.iter().all(|value| value.is_empty()) {
        return Vec::new();
    }
    values
}

/// The value of a Private Creator element as `safe_private_tag` compares it: its leading and
/// trailing spaces (an LO's padding, PS3.5 Table 6.2-1) and trailing NULLs removed.
fn creator_name(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    Some(text.trim_end_matches(['\0', ' ']).trim_start_matches(' '))
}

/// Replaces or adds the element `element.tag`, dropping the Group Length (gggg,0000) of its
/// group, which no longer holds.
fn replace(dataset: &mut Dataset<'_>, element: DataElement<'static>) {
    let tag = element.tag;
    dataset.remove(tag);
    if !tag.is_group_length() {
        dataset.remove(Tag::new(tag.group, 0x0000));
    }
    dataset.insert(element);
}

/// Sets the element `tag` of VR `vr` to the text `values` ([`text_element`]).
fn set_text(
    dataset: &mut Dataset<'_>,
    tag: Tag,
    vr: Vr,
    values: &[String],
) -> Result<(), DeidError> {
    let element = text_element(dataset, tag, vr, values)?;
    replace(dataset, element);
    Ok(())
}

/// The element `tag` of VR `vr` with the text `values`: encoded in the character set of `dataset`
/// (ASCII the same in each), validated as values of the VR; for a VR without a repertoire (such
/// as UN), the ASCII bytes as they are, padded with NULL.
fn text_element(
    dataset: &Dataset<'_>,
    tag: Tag,
    vr: Vr,
    values: &[String],
) -> Result<DataElement<'static>, DeidError> {
    let element = if vr.repertoire() == CharacterRepertoire::NotApplicable {
        let mut bytes = values.join("\\").into_bytes();
        if bytes.len() % 2 == 1 {
            bytes.push(0);
        }
        DataElement::bytes(tag, vr, bytes)
    } else {
        let charset = if values.iter().all(|value| value.is_ascii()) {
            SpecificCharacterSet::Default
        } else {
            dataset.character_set()
        };
        DataElement::from_strs(tag, vr, charset, values)
            .map_err(|source| DeidError::Set { tag, source })?
            .into_owned()
    };
    Ok(element)
}

/// The code of CID 7050 for the Basic Profile (`None`) or an option (PS3.16 CID 7050).
fn method_code(option: Option<ProfileOption>) -> Option<&'static Code> {
    let value = match option {
        None => "113100",
        Some(ProfileOption::CleanGraphics) => "113103",
        Some(ProfileOption::CleanStructuredContent) => "113104",
        Some(ProfileOption::CleanDescriptors) => "113105",
        Some(ProfileOption::RetainLongitudinalFullDates) => "113106",
        Some(ProfileOption::RetainLongitudinalModifiedDates) => "113107",
        Some(ProfileOption::RetainPatientCharacteristics) => "113108",
        Some(ProfileOption::RetainDeviceIdentity) => "113109",
        Some(ProfileOption::RetainUids) => "113110",
        Some(ProfileOption::RetainSafePrivate) => "113111",
        Some(ProfileOption::RetainInstitutionIdentity) => "113112",
    };
    DEIDENTIFICATION_METHOD.code("DCM", value)
}

/// What De-identification Method (0012,0063) says of the library's own table: an LO value, of at
/// most 64 characters (PS3.5 Table 6.2-1).
fn additional_method() -> String {
    format!("dcmkit additional attributes, DICOM {EDITION}")
}

/// What De-identification Method (0012,0063) says of a data set that holds pixel data (ADR 0012).
const PIXEL_DATA_METHOD: &str = "dcmkit: pixel data not examined";

/// Records the de-identification by `profile` in the top-level data set, whose attributes are
/// de-identified by now (PS3.15 §E.1.1, §E.3.6).
fn record(dataset: &mut Dataset<'_>, profile: Profile) -> Result<(), DeidError> {
    let options = profile.options();
    set_text(
        dataset,
        tags::PATIENT_IDENTITY_REMOVED,
        Vr::Cs,
        &["YES".to_owned()],
    )?;
    let codes: Vec<&'static Code> = std::iter::once(None)
        .chain(options.iter().map(Some))
        .filter_map(method_code)
        .collect();

    let tag = tags::DEIDENTIFICATION_METHOD;
    let (vr, mut bytes) = match dataset.get(tag) {
        None => (Vr::Lo, Vec::new()),
        Some(element) => (
            element.vr,
            original(element)
                .ok_or(DeidError::Deferred { tag })?
                .to_vec(),
        ),
    };
    let additional = (!profile.is_table_only()).then(additional_method);
    let pixel_data = may_hold_pixel_data(dataset).then_some(PIXEL_DATA_METHOD);
    let methods = codes.iter().map(|code| code.meaning);
    for method in methods.chain(additional.as_deref()).chain(pixel_data) {
        if !bytes.is_empty() {
            bytes.push(b'\\');
        }
        bytes.extend_from_slice(method.as_bytes());
    }
    if bytes.len() % 2 == 1 {
        bytes.push(vr.padding().unwrap_or(b' '));
    }
    replace(dataset, DataElement::bytes(tag, vr, bytes));

    let tag = tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE;
    let mut items = match dataset.get(tag).map(|element| &element.value) {
        None => Vec::new(),
        Some(Value::Sequence(items)) => items.clone(),
        // `check_history` refused these before anything was changed.
        Some(_) => return Err(DeidError::NotASequence { tag }),
    };
    for code in codes {
        let mut item = Dataset::new();
        for (tag, value) in [
            (tags::CODE_VALUE, code.value),
            (tags::CODING_SCHEME_DESIGNATOR, code.scheme),
            (tags::CODE_MEANING, code.meaning),
        ] {
            item.set_str(tag, value)
                .map_err(|source| DeidError::Set { tag, source })?;
        }
        items.push(item);
    }
    replace(dataset, DataElement::sequence(tag, items).into_owned());

    let longitudinal = if options.contains(ProfileOption::RetainLongitudinalFullDates) {
        "UNMODIFIED"
    } else if options.contains(ProfileOption::RetainLongitudinalModifiedDates) {
        "MODIFIED"
    } else {
        "REMOVED"
    };
    let tag = tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED;
    set_text(dataset, tag, Vr::Cs, &[longitudinal.to_owned()])
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{Step, method_code, resolve};
    use crate::core::Tag;
    use crate::deid::iod_types::{Requirement, Scope};
    use crate::deid::{Action, Options, additional_rule_for, rule_for};
    use crate::iod::Entry;

    // Covers: REQ-DEID-0002
    #[test]
    fn combined_codes_resolve_by_type() {
        use Requirement::{Optional, Present, Value};
        let cases = [
            (
                Action::ZeroOrDummy,
                [Step::Dummy, Step::Zero, Step::Zero, Step::Zero],
            ),
            (
                Action::RemoveOrZero,
                [Step::Remove, Step::Zero, Step::Remove, Step::Remove],
            ),
            (
                Action::RemoveOrDummy,
                [Step::Dummy, Step::Dummy, Step::Remove, Step::Remove],
            ),
            (
                Action::RemoveOrZeroOrDummy,
                [Step::Dummy, Step::Zero, Step::Remove, Step::Remove],
            ),
            (
                Action::RemoveOrZeroOrUid,
                [Step::Keep, Step::Zero, Step::Remove, Step::Remove],
            ),
        ];
        for (action, steps) in cases {
            let got =
                [Some(Value), Some(Present), Some(Optional), None].map(|r| resolve(action, r));
            assert_eq!(got, steps, "{action}");
        }
        for (action, step) in [
            (Action::Dummy, Step::Dummy),
            (Action::Zero, Step::Zero),
            (Action::Remove, Step::Remove),
            (Action::Keep, Step::Keep),
            (Action::Clean, Step::Clean),
            (Action::Uid, Step::Uid),
        ] {
            for requirement in [Some(Value), Some(Present), Some(Optional), None] {
                assert_eq!(resolve(action, requirement), step, "{action}");
            }
        }
    }

    /// Adds to `broken` each attribute of the library's own table that the Basic Profile would
    /// leave without the value, or the element, the IOD requires of it in `scope`, the scope at
    /// `path`, or in the items of a sequence that stays; and to `seen` each attribute checked.
    fn check_types(
        scope: &Scope,
        path: &str,
        gone_through: &mut HashSet<Vec<*const Entry>>,
        seen: &mut HashSet<Tag>,
        broken: &mut Vec<String>,
    ) {
        for (tag, requirement, items) in scope.attributes() {
            let here = format!("{path} > {tag}");
            let step = |action| resolve(action, Some(requirement));
            if let Some(row) = additional_rule_for(tag) {
                seen.insert(tag);
                let step = step(row.action(Options::NONE));
                let conforms = match requirement {
                    Requirement::Value => matches!(step, Step::Dummy | Step::Uid | Step::Keep),
                    Requirement::Present => step != Step::Remove,
                    Requirement::Optional => true,
                };
                if !conforms {
                    broken.push(format!("{here} {}: {step:?} of {requirement:?}", row.name));
                }
            }
            let goes = rule_for(tag)
                .is_some_and(|rule| matches!(step(rule.basic), Step::Remove | Step::Zero));
            if !items.is_empty() && !goes && gone_through.insert(items) {
                check_types(&scope.items(tag), &here, gone_through, seen, broken);
            }
        }
    }

    // Covers: REQ-DEID-0002
    #[test]
    fn no_row_of_the_additional_table_breaks_an_iod() {
        let mut seen = HashSet::new();
        let mut broken = Vec::new();
        // Walking every IOD takes the better part of an hour under Miri, so there it is every
        // 16th: each still goes through the same code, and the others only add attributes.
        let every = if cfg!(miri) { 16 } else { 1 };
        for iod in crate::iod::iods().iter().step_by(every) {
            let scope = Scope::top(Some(iod));
            check_types(
                &scope,
                iod.name,
                &mut HashSet::new(),
                &mut seen,
                &mut broken,
            );
        }
        assert!(
            seen.len() > if cfg!(miri) { 20 } else { 100 },
            "{} attributes checked",
            seen.len()
        );
        assert!(broken.is_empty(), "{broken:#?}");
    }

    // Covers: REQ-DEID-0002
    #[test]
    fn a_time_stays_only_where_modified_dates_gave_the_c() {
        use crate::dictionary::tags;
        use crate::object::Dataset;

        use super::Run;
        use crate::deid::{MemoryMapping, ProfileOption, Rule, Target};

        // No row of the pinned edition cleans a time by another option where Modified Dates has
        // none: a made-up one, as a later edition could add.
        let tag = tags::STUDY_TIME;
        let by_descriptors = Rule {
            name: "Study Time",
            target: Target::Tag(tag),
            retired: false,
            in_standard_composite_iod: true,
            basic: Action::Remove,
            options: &[(ProfileOption::CleanDescriptors, Action::Clean)],
        };
        let by_dates = Rule {
            options: &[(
                ProfileOption::RetainLongitudinalModifiedDates,
                Action::Clean,
            )],
            ..by_descriptors
        };
        let options = crate::deid::Options::NONE
            .with(ProfileOption::CleanDescriptors)
            .with(ProfileOption::RetainLongitudinalModifiedDates);
        for (rule, kept) in [(by_descriptors, false), (by_dates, true)] {
            let mut mapping = MemoryMapping::new();
            let mut run = Run {
                options,
                table_only: false,
                mapping: &mut mapping,
                patient: Some(Vec::new()),
                shift: None,
                content_depth: 0,
                text_item: false,
                tree: None,
            };
            let mut dataset = Dataset::new();
            dataset.set_str(tag, "101010").unwrap();
            run.apply(
                &mut dataset,
                tag,
                Step::Clean,
                &rule,
                &Scope::default(),
                false,
            )
            .unwrap();
            assert_eq!(dataset.get(tag).is_some(), kept, "{:?}", rule.options);
        }
    }

    // Covers: REQ-DEID-0004
    #[test]
    fn the_methods_without_a_code_are_values_of_their_vr() {
        let method = super::additional_method();
        assert!(method.ends_with(crate::dictionary::EDITION), "{method}");
        for method in [&method, super::PIXEL_DATA_METHOD] {
            assert!(method.len() <= 64 && !method.contains('\\'), "{method}");
        }
    }

    // Covers: REQ-DEID-0004
    #[test]
    fn every_option_has_its_code_of_cid_7050() {
        let basic = method_code(None).expect("113100");
        assert_eq!(basic.meaning, "Basic Application Confidentiality Profile");
        for option in crate::deid::Options::ALL.iter() {
            let code = method_code(Some(option)).expect("in CID 7050");
            assert_eq!(code.scheme, "DCM");
            // CID 7050 leaves out the "With" of the two longitudinal options' names.
            assert_eq!(
                code.meaning,
                option.name().replace("With ", ""),
                "{option:?}"
            );
        }
    }
}
