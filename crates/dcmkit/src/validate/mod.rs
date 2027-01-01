//! Validation of a DICOM data set against the Information Object Definition of its SOP Class
//! (PS3.3 Annex A), reported as structured findings (REQ-VAL-0007).
//!
//! The IOD, module and attribute tables it checks against are those of [`iod`].
//!
//! [`validate`] finds the IOD from the data set's SOP Class UID (0008,0016)
//! ([`iod::iod_for_sop_class`]); [`validate_file`] does so for the data set of a
//! [`DicomFile`], and, when the data set has no (0008,0016), as a DICOMDIR has none, from the
//! Media Storage SOP Class UID (0002,0002) of its File Meta Information (PS3.10 §7.1), reporting
//! the two when they differ; [`validate_against`] takes the IOD. [`validate_with`],
//! [`validate_file_with`] and [`validate_against_with`] do the same with [`ValidateOptions`],
//! which bound the number of findings (10 000 by default). Each gives a [`Report`]: the IOD, and
//! a list of [`Finding`]s, each with
//! - a stable [`Rule`] identifier, `V` and four digits such as `V0101`;
//! - a [`Severity`]: error, warning, or info;
//! - the [`Part`] of the file it is in, the data set or the File Meta Information;
//! - the [`TagPath`] of the attribute concerned in that part, into nested sequence items;
//! - a message for people;
//! - the clause of the standard the rule enforces, such as `PS3.5 §7.4.1`;
//! - the module of the IOD the requirement comes from.
//!
//! [`Report::to_json`] writes the report as JSON.
//!
//! # What is checked
//! The presence of attributes by their type (PS3.5 §7.4), in the IOD's Mandatory modules and in
//! the Conditional and User Option modules the data set holds, nested sequence items included:
//! a Type 1 attribute absent or empty, a Type 2 attribute absent, a Type 3 sequence present
//! without items (PS3.5 §7.4.5). The conditions of Type 1C and
//! 2C attributes, of Conditional modules and of macro inclusions (PS3.3 §5.4) are the standard's
//! text; they are evaluated on the data set or item they are in where they are of a form the
//! validator reads, a single clause about one attribute of the same level: "Required if
//! Concatenation UID (0020,9161) is present.", "Required if Image Type (0008,0008) Value 1 is
//! ORIGINAL or MIXED.", "Required if Treatment Record Content Origin (300A,0709) is present and
//! has Value USER", "if and only if Value Type (0040,A040) is CODE." (PS3.3 Table C.17-5), and
//! the like. A Type 1C or 2C attribute whose condition holds is required as Type 1 or 2 (PS3.5
//! §7.4.2, §7.4.4), and a Conditional module whose condition holds as a Mandatory one (PS3.3
//! §A.1.3.2); one whose condition does not hold is not. Present where its condition is read and
//! does not hold, a Type 1C or 2C attribute "shall not be included" (PS3.5 §7.4.2, §7.4.4), an
//! error, unless the text says it may be present otherwise, or if a second condition holds ("May
//! be present if …", "Otherwise may be present if …") that is not known to be false, states no ban
//! ("Either one or both of … are required"), or another row of the IOD's modules allows it there; a
//! condition not known says nothing. A macro whose condition does not hold
//! is not checked, presence or values, unless it may be present otherwise, when its present
//! attributes are. An absent conditional attribute or module whose condition is not known is
//! reported as an unverified condition, of severity info, and so are the absent attributes, but
//! for Type 3, of a macro whose condition is not known, its present ones being checked. The
//! Image Pixel Description Macro of the Image Pixel Module is checked by this validator's policy:
//! it is required unless the data set is STOW-RS metadata with its bulk pixel data apart (PS3.3
//! Table C.7-11a), which a data set validated here never is. The data set holds a Conditional or
//! User Option module, by this validator's policy, when it holds an attribute of the module that
//! no other module of the IOD lists: Rows (0028,0010), say, which the Image Pixel and the
//! Floating Point Image Pixel Modules both list, says nothing about which of them is there (PS3.3
//! Table A.75-1). The rules and their numbers are listed at [`Rule`]; the details of the presence
//! checks are those of the rules' documentation.
//!
//! An attribute that several modules of the IOD list has the strictest of its Types, "unless
//! explicitly stated by the Attribute description" (PS3.3 §C.1.2.3): where a module's row says that
//! its Type overrides another module's ([`iod::TypeOverride`](crate::iod::TypeOverride)), the row
//! overridden does not count. Such an attribute is reported once, with the strictest finding, by a
//! policy of this validator. A present conditional attribute is the exception: the most permissive
//! row that counts wins, and it is reported only when every one forbids it.
//!
//! The Value Representation and Value Multiplicity of every data element, nested items included,
//! against the data dictionary (PS3.5 §6.2, §6.4; PS3.6 §6), whatever the IOD lists and whether an
//! IOD was found or not: an encoded VR that is none of the entry's ("US or SS" accepts either), one
//! of a multi-VR entry other than the one the standard selects by another attribute or by the
//! encoding (Pixel Data (7FE0,0010) by its encapsulation and Bits Allocated (0028,0100), the "US or
//! SS" values that follow Pixel Representation (0028,0103), and the like), where the transfer
//! syntax is known to be explicit VR ([`Rule::VrNotSelected`]), Pixel Data at the top level of an
//! encapsulated transfer syntax that is not in Encapsulated Format, or Float or Double Float Pixel
//! Data there ([`Rule::PixelDataNotEncapsulated`]), a number of values outside the
//! entry's VM, a binary value that is not a whole number of values, and, for information, a known
//! tag encoded as UN, whose value is read as a value of the entry's VR (PS3.5 §6.2.2) to count its
//! values. The values of an element encoded with another VR than the entry's are counted where that
//! VR counts them as the entry's does. The VR or VM of a retired element that differs from the
//! dictionary's is a warning, not an error: PS3.6 §6 gives the VR and VM of the retired elements
//! that were in ACR-NEMA 1.0 and 2.0 as a recommendation only, and this validator, by its own
//! policy, treats every retired element so. A Group Length is checked as UL (PS3.5 §7.2) and a
//! Private Creator as LO (PS3.5 §7.8.1), each VM 1; other private data elements, unless a private
//! dictionary describes them (then each is checked as a standard one against the entry its creator
//! has for it, except that one encoded as UN is reported only when the transfer syntax is known to
//! be explicit VR, from `ValidateOptions::transfer_syntax` or the File Meta Information: under
//! Implicit VR every private element reads as UN), and standard tags the dictionary does not know,
//! are not checked. Values are counted under the Specific Character Set in effect, so that a
//! backslash byte inside a multi-byte character is no delimiter.
//!
//! A private dictionary is the one `ValidateOptions::with_private_dictionary` gives, or the
//! description of its private data elements the data set carries, the Private Data Element
//! Characteristics Sequence (0008,0300) of the SOP Common Module (PS3.3 §C.12.1.1.7), read as a
//! [`object::InBandPrivateDictionary`] unless
//! `ValidateOptions::with_in_band_private_dictionary(false)` turns that off. The given dictionary
//! wins: an element is looked up in the data set's own only where the given one has no entry. A
//! VR or VM mismatch against an entry of the given dictionary is a
//! [`Rule::PrivateDictionaryMismatch`], a warning, by the validator's policy: such a dictionary
//! is a third party's description of what some products write, no part of the standard (PS3.5
//! §7.8.1); one against the data set's own definitions is an error, as for a standard element. A
//! definition of (0008,0300) the standard does not allow is reported as
//! [`Rule::UnusablePrivateDefinition`], an error, and not used. The Private Data Element Number
//! of Items (0008,030B) of a sequence's definition there is checked too, at any depth, against the
//! number of items of an element encoded as SQ that it describes ([`Rule::ItemCountMismatch`], an
//! error; PS3.3 §C.12.1.1.7.2); a given dictionary's entry, which wins, states none. One in a
//! definition of another VR is a Type 1C attribute present where its condition does not hold
//! (PS3.3 Table C.12-1), which the presence checks report as [`Rule::PresentConditionFalse`]
//! along the SOP Common Module, so only with an IOD.
//!
//! The value of every data element, nested items included, against the format of the VR it is
//! encoded with (PS3.5 §6.2 Table 6.2-1, §6.1.2, §9.1), whatever the IOD lists and whether an
//! IOD was found or not: a value longer than its VR allows, a character outside its VR's
//! repertoire (for the VRs that use the Specific Character Set (0008,0005), decoded under the
//! one in effect, a byte it does not define and an escape sequence to a set it does not declare
//! included), and a value not of its VR's grammar, such as a DA that is no date of the calendar
//! or a UI component with a leading zero. The ACR-NEMA forms of DA and TM and NULL padding are
//! warnings, by this validator's policy; text under a Specific Character Set the library does
//! not decode is reported, for information, as not checked. UN, binary values, sequences and
//! values left unread have no format to check. [`validate_file`] checks the values of the File
//! Meta Information's elements so too, under the Default Character Repertoire, and its File Meta
//! Information Version (0002,0001) against PS3.10 §7.1 ([`Rule::FileMetaVersion`]), reporting
//! them in [`Part::FileMeta`].
//!
//! [`validate_file`] checks the File Meta Information's elements as well by their types in
//! PS3.10 Table 7.1-1, and their VRs and VMs against the data dictionary, and reports a file
//! read without its Part-10 header, File Preamble and DICM Prefix ([`Rule::NoPart10Header`]). It
//! reports too how the File Meta Information of a file read from bytes departs from the encoding
//! PS3.10 §7.1 gives it, as the file's read warnings say: a group not in Explicit VR Little Endian
//! ([`Rule::FileMetaNotExplicitVrLittleEndian`]), and a File Meta Information Group Length
//! (0002,0000) the group does not end at ([`Rule::FileMetaGroupLengthMismatch`]), both errors.
//!
//! The value of each attribute of the IOD's modules against the Enumerated Values and Defined
//! Terms its module or macro gives it in PS3.3 ([`iod::ValueSet`]; PS3.5 §6.3), along the
//! modules the presence checks walk, nested sequence items included, so only with an IOD: a value
//! none of the Enumerated Values for its position is an error, one none of the Defined Terms a
//! warning, implementers being allowed to add to those. Each value of a multi-valued element is
//! compared with the lists for its position, a character string exactly without its padding
//! (and for AE, CS, LO and SH its leading spaces), a number by its value, and an empty value not
//! at all; an attribute that several modules list is checked against the lists of each, and is
//! reported once per rule. Lists PS3.3 gives under a condition are not in the tables, and are not
//! checked (see `src/iod/generated/UNPARSED.md`). By this validator's policy, a
//! Conditional or User Option module that holds only attributes other modules of the IOD list
//! too is not held, so its lists are not checked; and an attribute that two rows of one module
//! describe in the same data set or item under macro inclusions whose conditions are not known
//! (the macros of the value types of an SR content item without a Value Type) is reported only
//! if its value breaches the lists of each.
//!
//! The Photometric Interpretation (0028,0004) against the transfer syntax, whether an IOD was found
//! or not, in the data set and in the items that hold Pixel Data, such as an icon: a standard value
//! that PS3.5 §8.2 does not allow for the transfer syntax of encapsulated Pixel Data, or for native
//! Pixel Data, is an error ([`Rule::PhotometricNotForTransferSyntax`]); and, with an IOD, one that the
//! US Image Module does not allow for the transfer syntax in a color ultrasound image (PS3.3
//! §C.8.5.6.1.2), an error too ([`Rule::PhotometricNotForUltrasound`]). There, `YBR_FULL` is allowed
//! where PS3.3 Table C.8-23 has it, although the module's sentence names it for RLE alone: the
//! standard contradicts itself, and what one of its passages allows is not reported. The transfer
//! syntax is the one [`ValidateOptions::transfer_syntax`] or the File Meta Information gives; of a data
//! set without one, only native Pixel Data is checked, by the first rule. The compressed frames are not
//! looked at.
//!
//! A standard attribute at the top level of the data set that no module of the IOD lists is a
//! Standard Extended Attribute, which a Storage SCP of Level 2 stores (PS3.4 §B.4.1): allowed,
//! and reported for information, [`Rule::NotInIod`]. Private data elements, Group Lengths, the
//! command elements of group 0000 (PS3.7) and tags the data dictionary does not know are not; nor
//! are attributes in sequence items.
//!
//! A data element of group 0002 at the top level of the data set is an error,
//! [`Rule::FileMetaElementInDataset`]: group 0002 belongs to the File Meta Information alone
//! (PS3.10 §7.1). It is no Standard Extended Attribute. A data element of group 0000, 0002 or
//! 0006 in a sequence item, at any depth, is an error too, [`Rule::ForbiddenGroupInItem`]: they
//! "shall not be present within Sequence Items" (PS3.5 §7.5.1). A data element of group 0001,
//! 0003, 0005, 0007 or FFFF, at the top level or in a sequence item, is an error,
//! [`Rule::IllegalGroup`]: those odd groups are not private, and their elements "shall not be
//! used" (PS3.5 §7.1, §7.8.1). The VR, VM and value of each are checked as any element's.
//!
//! Pixel Data, Float Pixel Data, Double Float Pixel Data, Waveform Data or Overlay Data in an item
//! of a private sequence, or of a standard sequence nested at any depth in one, is an error,
//! [`Rule::BulkDataInPrivateSequence`], where the SOP Class of the data set is a Standard Extended
//! one (PS3.5 §7.8.2). A Standard Extended SOP Class keeps the UID of the standard SOP Class it
//! extends (PS3.2 §7.3), so every SOP Class UID the standard defines, retired ones included,
//! counts, and a private one does not. That UID is the data set's (0008,0016); without one,
//! [`validate_file`] takes the Media Storage SOP Class UID (0002,0002); where both are present and
//! differ, the data set's. Without a SOP Class UID, or with one not read, nothing is reported.
//!
//! The presence checks read no values, only their lengths, but for the values a condition tests:
//! a value left unread by the parser (deferred) counts as present with its length, and a
//! condition on its value is not known. The VM of an unread binary value is counted from its
//! length; that of an unread text value is not checked. A data set that holds its SOP Class UID
//! unread cannot be matched to an IOD by [`validate`] or [`validate_file`].
//!
//! Of a data set read in part, validation judges what was read. The parser marks each data set and
//! item a reading was cut short in with the tag from which on its content may be unread
//! ([`Dataset::unread_from`]): the header of a file, read up to Pixel Data (7FE0,0010) with
//! `ReadOptions::new().with_stop_before(tags::PIXEL_DATA)` of `dcmkit::parser`, and what the
//! recovering read got of a damaged one. An attribute that may be unread is not reported absent, a
//! sequence that may have more items not for having none or too few, and a condition that what was
//! not read decides is not known ([`Rule::UnverifiedCondition`]). So the Pixel Data of such a
//! header is not missed, which the Image Pixel Module makes Type 1C, "Required if Pixel Data
//! Provider URL (0028,7FE0) is not present." (PS3.3 Table C.7-11a). Every element that was read is
//! checked, as are the items of a sequence read in part.
//!
//! For a header that has no mark, as one another library read, the options may say where the
//! reading stopped: `ValidateOptions::new().with_stopped_before(tags::PIXEL_DATA)`
//! ([`ValidateOptions::stopped_before`]).
//!
//! # Examples
//! ```
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::object::DatasetBuilder;
//! use dcmkit::validate::{Rule, Severity, validate};
//!
//! let dataset = DatasetBuilder::new()
//!     .sop_class_uid(uids::CT_IMAGE_STORAGE)
//!     .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
//!     .patient_id("12345")
//!     .build()?;
//! let report = validate(&dataset);
//! assert_eq!(report.iod.map(|iod| iod.name), Some("CT Image IOD"));
//!
//! // Patient's Name is Type 2 in the Patient Module, which the CT Image IOD requires.
//! let name = report
//!     .findings
//!     .iter()
//!     .find(|f| f.path.to_string() == "(0010,0010)")
//!     .expect("reported");
//! assert_eq!(name.rule, Rule::TypeTwoAbsent);
//! assert_eq!(name.severity, Severity::Error);
//! assert_eq!(name.clause, "PS3.5 §7.4.3");
//! assert_eq!(name.module.map(|m| m.section), Some("C.7.1.1"));
//! assert!(report.to_json().contains(r#""rule":"V0103""#));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`iod`]: crate::iod
//! [`iod::iod_for_sop_class`]: crate::iod::iod_for_sop_class
//! [`object::InBandPrivateDictionary`]: crate::object::InBandPrivateDictionary
//! [`iod::ValueSet`]: crate::iod::ValueSet

mod collect;
mod condition;
mod enumerated;
mod finding;
mod json;
mod meta;
mod options;
mod photometric;
mod placement;
mod presence;
mod report;
mod unread;
mod values;
mod vr_vm;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::iod::{Iod, iod_for_sop_class, replacement_sop_class};
use crate::object::{Dataset, DicomFile, trim_padding};

#[doc(inline)]
pub use crate::object::{PathStep, TagPath};
pub use finding::{Finding, Part, Rule, Severity};
pub use options::ValidateOptions;
pub use report::Report;

use crate::validate::collect::Collector;

/// Validates `dataset` against the IOD its SOP Class UID (0008,0016) names
/// ([`iod::iod_for_sop_class`]), with the default [`ValidateOptions`].
///
/// When the data set has no readable SOP Class UID the report has one [`Rule::NoSopClass`]
/// finding, an error; when the UID names no IOD of the tables, one warning: a
/// [`Rule::RetiredSopClass`] finding for a retired SOP Class of the standard, naming the class
/// that replaced it (PS3.4 Table B.6-1) where there is one, else (a private or non-storage SOP
/// Class) a [`Rule::UnknownSopClass`] finding. Either way the report's `iod` is `None`, and only
/// the checks that need no IOD follow: the VRs and VMs of the data elements against the data
/// dictionary, the formats of their values, and the Photometric Interpretation against the transfer
/// syntax. A retired SOP Class is never validated against
/// the IOD of its replacement; [`validate_against`] does so on request.
///
/// A data set read from a Part-10 file is better validated with [`validate_file`], which also
/// finds the IOD of a data set without (0008,0016), such as a DICOMDIR, from the File Meta
/// Information.
///
/// [`iod::iod_for_sop_class`]: crate::iod::iod_for_sop_class
#[must_use]
pub fn validate(dataset: &Dataset<'_>) -> Report {
    validate_with(dataset, &ValidateOptions::default())
}

/// [`validate`], with `options`. The data set's transfer syntax is the one `options` give, if
/// any: a data set holds none of its own.
#[must_use]
pub fn validate_with(dataset: &Dataset<'_>, options: &ValidateOptions<'_>) -> Report {
    let found = Collector::new(*options);
    match sop_class_uid(dataset, options) {
        Ok(uid) => by_sop_class(dataset, uid, Source::Dataset, found),
        Err(problem) => no_sop_class(dataset, problem, found),
    }
}

/// Validates the data set of `file` against the IOD of its SOP Class, with the default
/// [`ValidateOptions`].
///
/// The SOP Class is the data set's SOP Class UID (0008,0016), as for [`validate`]. When the data
/// set has no (0008,0016), as a DICOMDIR has none (the Basic Directory IOD, PS3.3 Annex F), it is
/// the Media Storage SOP Class UID (0002,0002) of the File Meta Information, which identifies the
/// SOP Class of the data set (PS3.10 §7.1). The IOD so found is validated against as by
/// [`validate_against`]: where the IOD has the SOP Common Module, the absent (0008,0016) is
/// reported there.
///
/// - Without either UID — no (0008,0016), and no (0002,0002) that reads as a UID — the report
///   has the [`Rule::NoSopClass`] finding [`validate`] gives; so it has when (0008,0016) is
///   present but empty, or does not read as a UID, whatever (0002,0002) says.
/// - When the (0002,0002) used in its place names no IOD, the [`Rule::UnknownSopClass`] or
///   [`Rule::RetiredSopClass`] finding is about (0002,0002).
/// - When both UIDs read and differ, a [`Rule::SopClassMismatch`] finding, an error, comes first,
///   and the data set is validated against the IOD of its own (0008,0016).
///
/// - When the file was read without File Preamble and DICM Prefix, as a bare data set, a
///   [`Rule::NoPart10Header`] finding, an error (PS3.10 §7.1); without File Meta Information
///   elements at its start either, nothing more of the File Meta Information is checked.
/// - When the file's read warnings say its File Meta Information was read in Implicit VR Little
///   Endian
///   ([`WarningKind::FileMetaNotExplicitVrLittleEndian`](crate::encoding::WarningKind::FileMetaNotExplicitVrLittleEndian)),
///   a [`Rule::FileMetaNotExplicitVrLittleEndian`] finding, an error (PS3.10 §7.1), with the empty
///   path.
/// - When they say the group does not end where its File Meta Information Group Length
///   (0002,0000) says
///   ([`WarningKind::FileMetaGroupLengthMismatch`](crate::encoding::WarningKind::FileMetaGroupLengthMismatch)),
///   and the File Meta Information still holds (0002,0000) with the value the warning declares, a
///   [`Rule::FileMetaGroupLengthMismatch`] finding about it, an error (PS3.10 §7.1, Table 7.1-1). A
///   file built in memory has no read warnings: the writer encodes its File Meta Information as
///   PS3.10 §7.1 has it, its Group Length computed. Nor has a file read strictly: a strict
///   recovering read keeps these departures in its diagnostics (P0304 to P0306), which a
///   [`DicomFile`] does not hold, and a strict read that does not recover refuses the file. So
///   these findings, and the [`Rule::TypeOneAbsent`] about an absent (0002,0000) below, come only
///   from a lenient read's warnings.
/// - When the File Meta Information Version (0002,0001) is present and not two bytes with bit 0
///   of the second set, a [`Rule::FileMetaVersion`] finding, an error (PS3.10 §7.1).
///
/// The File Meta Information's elements are checked by their types in PS3.10 Table 7.1-1
/// ([`Rule::TypeOneAbsent`], [`Rule::TypeOneEmpty`], [`Rule::PresentConditionFalse`], with the
/// clause `PS3.10 §7.1`), their VRs and VMs against the data dictionary as the data set's (V0201
/// to V0205; UN, which PS3.10 §7.1 forbids there, a [`Rule::VrMismatch`]), and their values
/// against the formats of their VRs (V0301 to V0305), under the Default Character Repertoire.
/// The File Meta Information Group Length (0002,0000), which the reader drops from an intact
/// Explicit VR group of a Part-10 file and keeps otherwise, is reported absent only where the
/// reader kept the group whole: one a bare data set begins with, or one the file's warnings say
/// was read damaged. A Transfer Syntax UID (0002,0010) the reader of a bare data set added is
/// not in the input, and is absent too.
/// These findings, [`Rule::SopClassMismatch`], and a [`Rule::UnknownSopClass`] or
/// [`Rule::RetiredSopClass`] about (0002,0002), are in [`Part::FileMeta`], their paths relative to the File Meta Information
/// ([`Finding::element_in`] looks them up), and come before the findings about the data set.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{Dataset, DicomFile, FileMeta};
/// use dcmkit::validate::{Rule, validate_file};
///
/// let mut meta = Dataset::new();
/// meta.set_str(tags::MEDIA_STORAGE_SOP_CLASS_UID, uids::MEDIA_STORAGE_DIRECTORY_STORAGE)?;
/// // A DICOMDIR's data set has no SOP Class UID (0008,0016).
/// let mut dataset = Dataset::new();
/// dataset.set_str(tags::FILE_SET_ID, "SET")?;
/// let file = DicomFile::new(FileMeta::new(meta), dataset);
///
/// let report = validate_file(&file);
/// assert_eq!(report.iod.map(|iod| iod.name), Some("Basic Directory IOD"));
/// assert!(report.findings.iter().all(|f| f.rule != Rule::NoSopClass));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use]
pub fn validate_file(file: &DicomFile<'_>) -> Report {
    validate_file_with(file, &ValidateOptions::default())
}

/// [`validate_file`], with `options`.
///
/// When `options` leave the [transfer syntax](ValidateOptions::transfer_syntax) `None`, it is
/// the one the Transfer Syntax UID (0002,0010) of the File Meta Information names, if that is
/// one the library knows; a transfer syntax the options set wins over it.
#[must_use]
pub fn validate_file_with(file: &DicomFile<'_>, options: &ValidateOptions<'_>) -> Report {
    let dataset = &file.dataset;
    let mut options = *options;
    if options.transfer_syntax.is_none() {
        options.transfer_syntax = file.meta.transfer_syntax();
    }
    let mut found = Collector::new(options);
    let meta = file.meta.elements();
    let media = read_uid(meta, tags::MEDIA_STORAGE_SOP_CLASS_UID);
    let sop_class = sop_class_uid(dataset, &options);
    if let (Ok(uid), Ok(media)) = (sop_class, media)
        && media != uid
    {
        let message = format!(
            "SOP Class UID (0008,0016) {uid} differs from the Media Storage SOP Class UID \
             (0002,0002) {media} of the File Meta Information, which identifies the SOP Class of \
             the data set: validated as (0008,0016) says"
        );
        found.push(
            Finding::new(
                Rule::SopClassMismatch,
                TagPath::element(tags::MEDIA_STORAGE_SOP_CLASS_UID),
                message,
            )
            .in_part(Part::FileMeta),
        );
    }
    meta::check(file, &mut found);
    match sop_class {
        Ok(uid) => by_sop_class(dataset, uid, Source::Dataset, found),
        Err(problem) => match media {
            Ok(media) if dataset.get(tags::SOP_CLASS_UID).is_none() => {
                by_sop_class(dataset, media, Source::FileMeta, found)
            }
            _ => no_sop_class(dataset, problem, found),
        },
    }
}

/// Validates `dataset` against `iod`, whatever its SOP Class UID says, with the default
/// [`ValidateOptions`].
#[must_use]
pub fn validate_against(dataset: &Dataset<'_>, iod: &'static Iod) -> Report {
    validate_against_with(dataset, iod, &ValidateOptions::default())
}

/// [`validate_against`], with `options`. The data set's transfer syntax is the one `options`
/// give, if any.
#[must_use]
pub fn validate_against_with(
    dataset: &Dataset<'_>,
    iod: &'static Iod,
    options: &ValidateOptions<'_>,
) -> Report {
    // The data set's own SOP Class UID, where it was read, is the SOP Class it is of.
    let standard = read_uid(dataset, tags::SOP_CLASS_UID)
        .ok()
        .filter(|uid| is_standard_sop_class(uid));
    against(dataset, iod, standard, Collector::new(*options))
}

/// Whether `uid` is a SOP Class UID the standard defines, a retired one included (PS3.6
/// Table A-1).
fn is_standard_sop_class(uid: &str) -> bool {
    crate::dictionary::uid(uid).is_some_and(crate::dictionary::UidEntry::is_sop_class)
}

/// Where the SOP Class UID that names the IOD came from.
#[derive(Clone, Copy)]
enum Source {
    /// The data set's SOP Class UID (0008,0016).
    Dataset,
    /// The File Meta Information's Media Storage SOP Class UID (0002,0002), the data set having
    /// no (0008,0016).
    FileMeta,
}

/// Validates `dataset` against the IOD the SOP Class `uid` from `source` names, after the
/// findings in `found`; reports a [`Rule::RetiredSopClass`] when it names none and is a retired
/// SOP Class of the standard, else a [`Rule::UnknownSopClass`].
fn by_sop_class(
    dataset: &Dataset<'_>,
    uid: &str,
    source: Source,
    mut found: Collector<'_>,
) -> Report {
    // The Media Storage SOP Class UID stands in for a data set's own that is absent; where the
    // data set may hold its own, unread, which it would put first, nothing is known (PS3.5 §7.8.2).
    let may_be_unread = matches!(source, Source::FileMeta)
        && unread::reaches(found.unread_from(dataset), tags::SOP_CLASS_UID);
    let standard = Some(uid).filter(|uid| !may_be_unread && is_standard_sop_class(uid));
    if let Some(iod) = iod_for_sop_class(uid) {
        return against(dataset, iod, standard, found);
    }
    let known = crate::dictionary::uid(uid).filter(|entry| entry.is_sop_class());
    let (rule, what) = match known {
        Some(entry) if entry.retired => {
            // PS3.4 §B.6: permitted, but the pinned edition has no IOD for it.
            let replaced = replacement_sop_class(uid).map_or_else(String::new, |new| {
                let name = crate::dictionary::uid(new).map_or(new, |entry| entry.name);
                format!(", replaced by {name} {new} (PS3.4 Table B.6-1)")
            });
            (
                Rule::RetiredSopClass,
                format!("the retired SOP Class {}{replaced}", entry.name),
            )
        }
        Some(entry) => (
            Rule::UnknownSopClass,
            format!(
                "the SOP Class {}, which stores no composite IOD",
                entry.name
            ),
        ),
        None => (
            Rule::UnknownSopClass,
            "no SOP Class of the standard".to_owned(),
        ),
    };
    let edition = crate::dictionary::EDITION;
    let (tag, message) = match source {
        Source::Dataset => (
            tags::SOP_CLASS_UID,
            format!(
                "SOP Class UID (0008,0016) {uid} is {what}: no IOD of PS3.3 {edition} to \
                 validate against"
            ),
        ),
        Source::FileMeta => (
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            format!(
                "the data set has no SOP Class UID{}; Media Storage SOP Class UID (0002,0002) \
                 {uid} of the File Meta Information is {what}: no IOD of PS3.3 {edition} to \
                 validate against",
                if unread::reaches(found.unread_from(dataset), tags::SOP_CLASS_UID) {
                    " that was read"
                } else {
                    ""
                }
            ),
        ),
    };
    let part = match source {
        Source::Dataset => Part::Dataset,
        Source::FileMeta => Part::FileMeta,
    };
    found.push(Finding::new(rule, TagPath::element(tag), message).in_part(part));
    without_iod(dataset, standard, found)
}

/// Reports a [`Rule::NoSopClass`] finding, the SOP Class UID (0008,0016) of `dataset` having
/// `problem`, after the findings in `found`, and validates what needs no IOD.
fn no_sop_class(dataset: &Dataset<'_>, problem: &str, mut found: Collector<'_>) -> Report {
    let message = format!("SOP Class UID (0008,0016) {problem}: no IOD to validate against");
    found.push(Finding::new(
        Rule::NoSopClass,
        TagPath::element(tags::SOP_CLASS_UID),
        message,
    ));
    without_iod(dataset, None, found)
}

/// Validates `dataset` against `iod`, after the findings in `found`; `standard` is its SOP Class
/// UID where that is one the standard defines (PS3.5 §7.8.2).
fn against(
    dataset: &Dataset<'_>,
    iod: &'static Iod,
    standard: Option<&str>,
    mut found: Collector<'_>,
) -> Report {
    presence::check(dataset, iod, &mut found);
    placement::check(dataset, standard, &mut found);
    vr_vm::check(dataset, &mut found);
    values::check(dataset, &mut found);
    photometric::check(dataset, Some(iod), &mut found);
    Report::new(Some(iod), found.into_findings())
}

/// Validates what needs no IOD in `dataset`, after the findings in `found`; `standard` is its
/// SOP Class UID where that is one the standard defines (PS3.5 §7.8.2).
fn without_iod(dataset: &Dataset<'_>, standard: Option<&str>, mut found: Collector<'_>) -> Report {
    placement::check(dataset, standard, &mut found);
    vr_vm::check(dataset, &mut found);
    values::check(dataset, &mut found);
    photometric::check(dataset, None, &mut found);
    Report::new(None, found.into_findings())
}

/// The SOP Class UID (0008,0016) of `dataset`, its padding removed, or what is wrong with it:
/// that it was not read, where the data set's mark or `options` say it may be unread.
fn sop_class_uid<'d>(
    dataset: &'d Dataset<'_>,
    options: &ValidateOptions<'_>,
) -> Result<&'d str, &'static str> {
    let tag = tags::SOP_CLASS_UID;
    let unread_from = unread::top_level(dataset, options.stopped_before);
    if unread::reaches(unread_from, tag) && dataset.get(tag).is_none() {
        return Err("is absent or was not read");
    }
    read_uid(dataset, tag)
}

/// The UID `tag` of `dataset` holds, its padding removed, or what is wrong with it.
fn read_uid<'d>(dataset: &'d Dataset<'_>, tag: Tag) -> Result<&'d str, &'static str> {
    let element = dataset.get(tag).ok_or("is absent")?;
    let bytes = element
        .value_bytes()
        .ok_or("holds no value that can be read: a sequence, or a value not read yet")?;
    let bytes = trim_padding(Vr::Ui, bytes).unwrap_or(bytes);
    let uid = std::str::from_utf8(bytes).map_err(|_| "is not text")?;
    if uid.is_empty() {
        return Err("is empty");
    }
    Ok(uid)
}
