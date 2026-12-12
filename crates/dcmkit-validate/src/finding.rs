//! What the validator reports (REQ-VAL-0007): each finding with a stable rule, a severity, the
//! tag path of what it concerns, a message, and the clause of the standard the rule enforces.

use std::cmp::Ordering;
use std::fmt;

use dcmkit_core::Tag;
use dcmkit_iod::Module;
use dcmkit_object::{DataElement, Dataset, DicomFile};

/// How serious a [`Finding`] is.
///
/// Severities are ordered by how serious they are: `Error > Warning > Info`, so that
/// `finding.severity >= Severity::Warning` selects the warnings and errors.
///
/// # Examples
/// ```
/// use dcmkit_validate::Severity;
///
/// assert!(Severity::Error > Severity::Warning);
/// assert!(Severity::Warning > Severity::Info);
/// assert_eq!(Severity::Error.to_string(), "error");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    /// The data set violates a requirement of the standard.
    Error,
    /// The data set is questionable: allowed, but likely not what was meant.
    Warning,
    /// Something the validator could not decide, or worth knowing, that is not a violation.
    Info,
}

impl Severity {
    /// The severity in lower case, as the JSON form writes it: `"error"`, `"warning"`, `"info"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }

    /// 0 for the least serious.
    const fn rank(self) -> u8 {
        match self {
            Self::Info => 0,
            Self::Warning => 1,
            Self::Error => 2,
        }
    }
}

impl PartialOrd for Severity {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Severity {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank().cmp(&other.rank())
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The rule a [`Finding`] reports a breach of.
///
/// Every rule has a number that does not change: a rule is never renumbered and a number is never
/// reused, so a rule stored today means the same to a later version of the library. Its text form
/// ([`Display`](fmt::Display)) is `V` and the number in four digits, such as `V0101`;
/// [`Rule::from_number`] maps a number back. The hundreds group the rules:
///
/// - `V00xx`: finding the IOD to validate against (PS3.4 Annex B; PS3.10 §7.1), the File Meta
///   Information as a whole (PS3.10 §7.1), and the report as a whole;
/// - `V01xx`: the presence of attributes and modules by their type and usage (PS3.5 §7.4,
///   PS3.3 §A.1.3), of attributes the IOD does not list (PS3.4 §B.4.1), of File Meta
///   Information elements in the data set (PS3.10 §7.1), and of elements of groups 0000, 0002
///   and 0006 in sequence items (PS3.5 §7.5.1);
/// - `V02xx`: the Value Representation and Value Multiplicity of each data element against the
///   data dictionary (PS3.5 §6.2, §6.4; PS3.6 §6);
/// - `V03xx`: the value of each data element against the format of its VR: length, character
///   repertoire and grammar (PS3.5 §6.2 Table 6.2-1, §6.1.2, §9.1);
/// - `V04xx`: the value of each attribute of the IOD's modules against the Enumerated Values and
///   Defined Terms its module or macro gives it (PS3.5 §6.3; PS3.3 Annex C).
///
/// Each rule has the [clause](Self::clause) of the standard it enforces and the
/// [severity](Self::severity) of its findings.
///
/// # Examples
/// ```
/// use dcmkit_validate::{Rule, Severity};
///
/// assert_eq!(Rule::TypeOneAbsent.to_string(), "V0101");
/// assert_eq!(Rule::from_number(101), Some(Rule::TypeOneAbsent));
/// assert_eq!(Rule::TypeOneAbsent.clause(), "PS3.5 §7.4.1");
/// assert_eq!(Rule::TypeOneAbsent.severity(), Severity::Error);
/// assert_eq!(Rule::from_number(0), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[repr(u16)]
pub enum Rule {
    /// The data set has no SOP Class UID (0008,0016), or one that does not read as a UID: the IOD
    /// it claims to conform to is unknown (PS3.3 §C.12.1, where the attribute is Type 1).
    NoSopClass = 1,
    /// The SOP Class UID (0008,0016) names no IOD of the tables: not a storage SOP Class of the
    /// pinned edition (PS3.4 §B.5), but a private UID, or a SOP Class of the standard that stores
    /// no composite IOD. A warning: such a data set may well be valid, there is just nothing to
    /// validate it against. A retired SOP Class is a [`Rule::RetiredSopClass`] instead.
    UnknownSopClass = 2,
    /// The report was cut short: it holds
    /// [`ValidateOptions::max_findings`](crate::ValidateOptions::max_findings) findings, and the
    /// validation stopped at the next one. Not a rule of the standard: its clause is empty.
    Truncated = 3,
    /// The data set's SOP Class UID (0008,0016) differs from the Media Storage SOP Class UID
    /// (0002,0002) of its file's File Meta Information, which identifies the SOP Class of the
    /// data set (PS3.10 §7.1): one of them is wrong. Reported by
    /// [`validate_file`](crate::validate_file), about (0002,0002), in the
    /// [File Meta Information](Part::FileMeta); the data set is validated against the IOD of its
    /// own (0008,0016).
    SopClassMismatch = 4,
    /// The File Meta Information Version (0002,0001) is present, and is not two bytes or has
    /// bit 0 (the least significant) of its second byte clear (PS3.10 §7.1, Table 7.1-1): "In
    /// version 1 the first byte value is 00H and the second value byte value is 01H", and a
    /// reader may interpret the File Meta Information as that version when bit 0 of the second
    /// byte is set; "All other bits shall not be checked." So `00\01` and `00\25` pass,
    /// `01\00` and `00\00` do not. Reported by [`validate_file`](crate::validate_file), in the
    /// [File Meta Information](Part::FileMeta); an absent (0002,0001) is not this rule's, nor a
    /// value left unread.
    FileMetaVersion = 5,
    /// The file has no Part-10 header: it was read without File Preamble and DICM Prefix, which
    /// PS3.10 Table 7.1-1 makes Type 1, as a bare data set
    /// ([`Origin::Raw`](dcmkit_object::Origin::Raw)), "This header shall be present in every DICOM
    /// file" (PS3.10 §7.1). Reported by [`validate_file`](crate::validate_file), once, in the
    /// [File Meta Information](Part::FileMeta) with the empty path. When the file does not
    /// begin with group 0002 either, it has no File Meta Information, and nothing else of it is
    /// checked; when it does, its elements are checked as those of a Part-10 file.
    NoPart10Header = 6,
    /// The File Meta Information is not encoded in Explicit VR Little Endian: "Except for the 128
    /// byte preamble and the 4 byte prefix, the File Meta Information shall be encoded using the
    /// Explicit VR Little Endian Transfer Syntax" (PS3.10 §7.1), whatever the transfer syntax of
    /// the data set. Reported by [`validate_file`](crate::validate_file), once, in the
    /// [File Meta Information](Part::FileMeta) with the empty path, when the file's read
    /// warnings say the group was read so
    /// ([`WarningKind::FileMetaNotExplicitVrLittleEndian`](dcmkit_encoding::WarningKind::FileMetaNotExplicitVrLittleEndian):
    /// its first element does not read as Explicit VR, and the group was read in Implicit VR
    /// Little Endian), of a Part-10 file or a bare data set alike. The encoding is a property of
    /// the bytes read, not of the elements in memory, which the writer always encodes in
    /// Explicit VR Little Endian: a file built in memory, or read without such a warning, is not
    /// reported.
    FileMetaNotExplicitVrLittleEndian = 7,
    /// The File Meta Information Group Length (0002,0000) is not the byte count of the group
    /// after it: PS3.10 Table 7.1-1 gives its value as the "Number of bytes following this File
    /// Meta Element (end of the Value field) up to and including the last File Meta Element of
    /// the Group 2 File Meta Information", and PS3.5 §7.2 has a Group Length "consistent with
    /// the encoding". Reported by [`validate_file`](crate::validate_file), about (0002,0000), in
    /// the [File Meta Information](Part::FileMeta), when the file's read warnings say the group,
    /// read in Explicit VR Little Endian up to the first element of another group, does not end
    /// where the Group Length says
    /// ([`WarningKind::FileMetaGroupLengthMismatch`](dcmkit_encoding::WarningKind::FileMetaGroupLengthMismatch)),
    /// and the File Meta Information still holds (0002,0000) with the value the warning
    /// declares: a warning that a later change of the element made stale is not reported. A file
    /// built in memory, whose Group Length the writer computes, is not reported; nor is the
    /// Group Length of a File Meta Information read in Implicit VR Little Endian, which is a
    /// [`Rule::FileMetaNotExplicitVrLittleEndian`].
    FileMetaGroupLengthMismatch = 8,
    /// The SOP Class UID (0008,0016) is a retired SOP Class of the standard (PS3.6 Annex A marks
    /// it retired) that names no IOD of the tables: the pinned edition keeps only a stub of its
    /// IOD ("Retired. See PS3.3-1993"). A warning: PS3.4 §B.6 permits the retired storage SOP
    /// Classes, but no IOD was checked; only the checks that need no IOD follow. The message
    /// names the SOP Class that replaced it per PS3.4 Table B.6-1, where there is one
    /// ([`dcmkit_iod::replacement_sop_class`]); the data set is never validated against that
    /// class's IOD, which postdates it (ADR 0003): [`validate_against`](crate::validate_against)
    /// does so on request. Reported, like [`Rule::UnknownSopClass`], about (0002,0002) in the
    /// [File Meta Information](Part::FileMeta) when [`validate_file`](crate::validate_file) took
    /// the SOP Class from there.
    RetiredSopClass = 9,

    /// A Type 1 attribute is absent (PS3.5 §7.4.1); or a Type 1C attribute whose condition
    /// holds, which then has the requirements of Type 1 (PS3.5 §7.4.2). An attribute of a
    /// Conditional module whose condition holds counts as one of a Mandatory module (PS3.3
    /// §A.1.3.2).
    ///
    /// Also, from [`validate_file`](crate::validate_file), an element of the
    /// [File Meta Information](Part::FileMeta) that PS3.10 Table 7.1-1 makes Type 1, or Type 1C
    /// with its condition holding: such a finding has the clause `PS3.10 §7.1` and no module. The
    /// File Meta Information Group Length (0002,0000) is reported absent only where the reader
    /// kept the group whole: the group 0002 a bare data set begins with, or a Part-10 file's
    /// group read damaged
    /// ([`WarningKind::MissingFileMetaGroupLength`](dcmkit_encoding::WarningKind::MissingFileMetaGroupLength),
    /// [`WarningKind::FileMetaNotExplicitVrLittleEndian`](dcmkit_encoding::WarningKind::FileMetaNotExplicitVrLittleEndian),
    /// [`WarningKind::FileMetaGroupLengthMismatch`](dcmkit_encoding::WarningKind::FileMetaGroupLengthMismatch)).
    /// Of an intact Explicit VR group of a Part-10 file, which it only says the end of, the
    /// reader keeps none. Of a bare data set whose group 0002 did not declare the Transfer Syntax
    /// UID (0002,0010), the one the reader added for the encoding it inferred is not in the input
    /// and is reported absent: [`Finding::element_in`] gives that added element.
    TypeOneAbsent = 101,
    /// A Type 1 attribute is present without a value (PS3.5 §7.4.1): with zero length; for a
    /// sequence, without an item; for a character string, with padding alone, with value
    /// delimiters (`\`) alone, or for a PN with component and component group delimiters (`^`,
    /// `=`) and spaces alone, which the notes of §7.4.1 count as no value. A Type 1C attribute
    /// counts too: when present, it needs a value (PS3.5 §7.4.2). Also of the File Meta
    /// Information's Type 1 and 1C elements, as for [`Rule::TypeOneAbsent`].
    TypeOneEmpty = 102,
    /// A Type 2 attribute is absent (PS3.5 §7.4.3); or a Type 2C attribute whose condition
    /// holds, which then has the requirements of Type 2 (PS3.5 §7.4.4).
    TypeTwoAbsent = 103,
    /// A Type 1C or 2C attribute is absent and its condition was not evaluated, so whether it is
    /// required is not known (PS3.5 §7.4.2, §7.4.4); or an attribute of Type 1, 1C, 2 or 2C is
    /// absent whose macro is included under a condition (PS3.3 §5.4) that was not evaluated.
    /// A condition is not evaluated when it is of no form the validator reads, or depends on
    /// what is not known, such as an absent Value Type (0040,A040).
    UnverifiedCondition = 104,
    /// A Conditional module is absent and its condition was not evaluated, being of no form the
    /// validator reads or depending on what is not known, so whether it is required is not known
    /// (PS3.3 §A.1.3.2).
    UnverifiedModuleCondition = 105,
    /// A standard attribute is at the top level of the data set, but no module of the IOD lists
    /// it at its top level (macro inclusions expanded): a Standard Extended Attribute, which a
    /// Storage SCP of Level 2 (Full) stores (PS3.4 §B.4.1). Information only, not a breach: the
    /// standard allows such an attribute, which is still worth knowing about; it may belong to a
    /// module of another composite IOD (PS3.3 Annex A), which the message names. Reported once
    /// per attribute, whatever its type in other modules. Not reported: private data elements, Group Lengths, item and delimitation tags, Data Set
    /// Trailing Padding (FFFC,FFFC), tags the data dictionary does not know, and data elements
    /// of group 0002, which are [`Rule::FileMetaElementInDataset`]. Sequence items are not
    /// checked.
    NotInIod = 106,
    /// A sequence is present without items where every row of the IOD's modules that describes
    /// it at its level is Type 3: "Type 3 Data Elements may also be encoded with zero length and
    /// no Value, except for SQ Data Elements, which shall not be present with zero Items" (PS3.5
    /// §7.4.5). A Type 2 or 2C row there allows the empty sequence, and a Type 1 or 1C row makes
    /// it a [`Rule::TypeOneEmpty`]: the strictest finding wins.
    TypeThreeEmptySequence = 107,
    /// A Type 1C or 2C attribute is present where its condition does not hold: "When the
    /// specified conditions are not met, Type 1C Data Elements shall not be included in the Data
    /// Set unless it is specified that they may be present otherwise" (PS3.5 §7.4.2; §7.4.4 says
    /// the same of Type 2C). Reported only where the condition is of a form the validator reads,
    /// evaluates to false, and does not say the attribute "May be present otherwise"; a
    /// condition that states no ban, "Either one or both of … are required" or "May be present
    /// if …", never is, and one not known is no finding, nor one that tests the value of an
    /// attribute present without a value, which is unknown (PS3.5 §7.4.3). Where several rows of
    /// the IOD's modules describe the attribute at its level, it is reported only when each of
    /// them forbids it: a Type 1, 2 or 3 row, or a conditional one whose condition holds, is not
    /// known or allows it otherwise, allows it. At the top level of the data set, that is every
    /// module of the IOD that lists the attribute at its top level, present or not. A Type 1C
    /// attribute so forbidden is reported as this, not as [`Rule::TypeOneEmpty`], when it is
    /// also empty. Also, in the [File Meta Information](Part::FileMeta), Private Information
    /// (0002,0102) present without Private Information Creator UID (0002,0100) (PS3.10 Table
    /// 7.1-1), with the clause `PS3.10 §7.1`.
    PresentConditionFalse = 108,
    /// A data element of group 0002 is at the top level of the data set: "Data Elements with a
    /// group of 0002 shall not be used in Data Sets other than within the File Meta
    /// Information" (PS3.10 §7.1). Reported once per occurrence, in [`Part::Dataset`]: the File
    /// Meta Information Group Length (0002,0000), tags the data dictionary does not know, and
    /// the RTV Meta Information elements included. One in a sequence item is a
    /// [`Rule::ForbiddenGroupInItem`] instead. Such an element is no Standard Extended
    /// Attribute, [`Rule::NotInIod`]; its VR, VM and value are checked as any element's.
    FileMetaElementInDataset = 109,
    /// A data element of group 0000 (the command elements of PS3.7), 0002 (the File Meta
    /// Information) or 0006 (the Dynamic RTP Payload elements of PS3.6 Table 9-1) is in a
    /// sequence item: "Data Elements with a group of 0000, 0002 and 0006 shall not be present
    /// within Sequence Items" (PS3.5 §7.5.1). Reported once per occurrence, at any depth, in
    /// [`Part::Dataset`]: Group Lengths and tags the data dictionary does not know included. A
    /// group-0002 element in an item is this alone, not also a
    /// [`Rule::FileMetaElementInDataset`]. Elements of groups 0000 and 0006 at the top level of
    /// the data set are not reported: PS3.3 §C.7.6.27 places the Current Frame Functional Groups
    /// Sequence (0006,0001) there. Its VR, VM and value are checked as any element's.
    ForbiddenGroupInItem = 110,

    /// A data element is encoded with a VR that is none of those the data dictionary gives its
    /// tag (PS3.5 §6.2; PS3.6 §6): of an entry with several, such as "US or SS", any one is
    /// accepted here, and one the standard does not select is a [`Rule::VrNotSelected`]. A Group
    /// Length is UL (PS3.5 §7.2), a Private Creator LO (PS3.5 §7.8.1). UN
    /// counts as a mismatch only where §6.2.2 forbids it, for a Private Creator or an element of
    /// the File Meta Information (group 0002); elsewhere it is [`Rule::KnownTagAsUn`]. Of a
    /// retired element, [`Rule::RetiredMismatch`].
    VrMismatch = 201,
    /// A data element has a number of values outside the Value Multiplicity the data dictionary
    /// gives its tag (PS3.5 §6.4; PS3.6 §6). An empty value is not checked: whether it may be
    /// empty is the business of the presence rules. Of a retired element,
    /// [`Rule::RetiredMismatch`].
    ///
    /// An element encoded with a VR its entry does not give ([`Rule::VrMismatch`]) is counted only
    /// where that VR counts values as the entry's does, both splitting text at backslashes (AE, AS,
    /// CS, DA, DS, DT, IS, LO, PN, SH, TM, UC, UI) or both binary of one value size (SS and US; AT,
    /// FL, SL and UL; FD, SV and UV), and the counts under either VR agree; one encoded as UN
    /// ([`Rule::KnownTagAsUn`], or a Private Creator or element of group 0002, which may not be
    /// UN) where its entry's VRs all count alike. The values are then counted as values of the
    /// entry's VR, which the message names.
    VmMismatch = 202,
    /// The value of a binary VR of fixed-size values (AT, FD, FL, SL, SS, SV, UL, US, UV) is not
    /// a whole number of them, or that of an OD, OF, OL, OV or OW not a whole number of the
    /// 8-, 4- or 2-byte units it is a stream of (PS3.5 §6.2, Table 6.2-1). Also the value of an
    /// element encoded as UN ([`Rule::KnownTagAsUn`]) that is no whole number of values of the
    /// binary VR its entry gives.
    LengthNotMultiple = 203,
    /// A data element whose tag the data dictionary knows is encoded with VR UN, which PS3.5
    /// §6.2.2 allows for a VR that was unknown where the element was last encoded in Implicit
    /// VR, or for a value too long for its VR's 16-bit length field. Not a violation. Its value is
    /// in Implicit VR Little Endian whatever the transfer syntax (§6.2.2), and is read as a value
    /// of the VR the entry gives where its VRs all count values alike: a binary value that is no
    /// whole number of values is a [`Rule::LengthNotMultiple`], a number of values outside the
    /// entry's VM a [`Rule::VmMismatch`]. Under an entry of VRs that count otherwise, such as "US
    /// or OW", or of one value whatever the length, such as SQ or LT, it is not checked further.
    /// A private data element counts as known when the
    /// [private dictionary](crate::ValidateOptions::private_dictionary) gives it VRs, and is
    /// reported only when the [transfer syntax](crate::ValidateOptions::transfer_syntax) is known
    /// to be explicit VR: under Implicit VR every private element reads as UN. Its values are
    /// counted all the same.
    KnownTagAsUn = 204,
    /// A retired data element is encoded with a VR, or has a number of values, other than the
    /// data dictionary gives: [`Rule::VrMismatch`] and [`Rule::VmMismatch`] for an entry PS3.6
    /// marks retired. A warning: PS3.6 §6 gives the VR and VM of the retired data elements that
    /// were in ACR-NEMA 1.0 and 2.0 as a recommendation only, for reading objects of earlier
    /// editions, which may not follow them. That this validator extends the leniency to every
    /// retired entry is its policy, not the standard's.
    RetiredMismatch = 205,
    /// A definition of the Private Data Element Characteristics Sequence (0008,0300) that the
    /// standard does not allow (PS3.3 §C.12.1.1.7), and which so is not used to check the
    /// private data elements it describes
    /// ([`in_band_private_dictionary`](crate::ValidateOptions::in_band_private_dictionary)):
    /// a Private Group Reference (0008,0301) that is no group of private data elements, a Private
    /// Data Element (0008,0308) above FF, a Private Data Element Value Representation (0008,030A)
    /// that is no VR, a Private Data Element Value Multiplicity (0008,0309) of no form
    /// §C.12.1.1.7.1 gives (more than three values, a single 0, a stride of 0, a maximum below the
    /// minimum, or other than 1 for a sequence), or a second definition of the same creator,
    /// group and element that differs from the first in its VR, VM, keyword or, where both state
    /// one, Private Data Element Number of Items (0008,030B) (a name differing alone keeps the
    /// first). A definition with a Type 1 attribute absent or empty is not used either, but is
    /// not reported here: the presence rules report that.
    ///
    /// Also a Private Data Element Number of Items (0008,030B) the definition is used without,
    /// its VR and VM still checked: absent or empty in a definition of VR SQ, which PS3.3 Table
    /// C.12-1 requires it of (Type 1C); of more than two values, or a maximum other than 0 below
    /// the minimum (§C.12.1.1.7.2). See [`dcmkit_object::PrivateDefinitionError`]. Present in a
    /// definition of another VR, where its condition is not met
    /// ([`PrivateDefinitionError::ItemCountNotSequence`](dcmkit_object::PrivateDefinitionError::ItemCountNotSequence)),
    /// it is not reported here but as [`Rule::PresentConditionFalse`], which the presence rules
    /// give it in the SOP Common Module of any IOD (PS3.3 Table C.12-1).
    UnusablePrivateDefinition = 206,
    /// A private sequence has a number of items outside the Private Data Element Number of Items
    /// (0008,030B) that the data set's own definition of it states (PS3.3 §C.12.1.1.7.2): one
    /// value, exactly that many items; two, the minimum and the maximum, 0 for no bound. Checked
    /// at any level, for an element encoded as SQ that the [in-band private
    /// dictionary](crate::ValidateOptions::in_band_private_dictionary) describes; not where the
    /// [private dictionary](crate::ValidateOptions::private_dictionary) given has an entry for
    /// it, which wins whole and states no number of items.
    ItemCountMismatch = 207,
    /// A data element of a multi-VR entry, such as "US or SS" or "OB or OW", is encoded with one
    /// of its VRs where the standard selects another by an attribute of the data set or by the
    /// encoding of its value. Checked where the [transfer
    /// syntax](crate::ValidateOptions::transfer_syntax) is known to be explicit VR, outside the
    /// items of a sequence encoded as UN, for the selections the standard states in so many
    /// words:
    /// - Pixel Data (7FE0,0010): OB if encapsulated (PS3.5 §A.4), and the top-level Pixel Data
    ///   of an encapsulated transfer syntax is, whatever form its value was read in (§A.4);
    ///   otherwise OW where Bits Allocated (0028,0100) is above 8 (§A.2);
    /// - Waveform Data (5400,1010): OB where Waveform Bits Allocated (5400,1004) is 8, OW
    ///   otherwise; Channel Minimum Value (5400,0110), Channel Maximum Value (5400,0112) and
    ///   Waveform Padding Value (5400,100A): the VR of the Waveform Data (PS3.5 §8.3);
    /// - by Pixel Representation (0028,0103), US where it is 0 and SS where it is 1: Pixel
    ///   Padding Value (0028,0120) (PS3.3 §C.7.5.1), Pixel Padding Range Limit (0028,0121)
    ///   (§C.7.6.3), Histogram First and Last Bin Value (0060,3004), (0060,3006) (§C.11.5), Zero
    ///   Velocity Pixel Value (0018,9810) (§C.7.6.16.2.24.3), Real World Value First and Last
    ///   Value Mapped (0040,9216), (0040,9211), which are SS where Float Pixel Data (7FE0,0008)
    ///   or Double Float Pixel Data (7FE0,0009) is present (§C.7.6.16.2.11.1.2), and LUT
    ///   Descriptor (0028,3002) in a Modality LUT Sequence (0028,3000) (§C.11.1.1.1) and in the
    ///   VOI LUT Sequence (0028,3010) of a data set without a Modality LUT Sequence, Rescale
    ///   Slope (0028,1053), Rescale Intercept (0028,1052) or functional groups (§C.11.2.1.1);
    /// - LUT Descriptor (0028,3002) in a Presentation LUT Sequence (2050,0010): US (§C.11.4.1,
    ///   §C.11.6.1.1).
    ///
    /// Each attribute that selects is looked up in the nearest data set or item that holds it,
    /// from the element's own outwards; where it has no valid value, or the reading stopped
    /// before it ([`ValidateOptions::stopped_before`](crate::ValidateOptions::stopped_before)),
    /// nothing is selected. The message gives the clause and the value that selects.
    VrNotSelected = 208,

    /// A value is longer than its VR allows (PS3.5 §6.2, Table 6.2-1): in bytes, AE 16, AS 4,
    /// CS 16, DA 8, DS 16, DT 26, IS 12, TM 14, UI 64; in characters, decoded under the
    /// Specific Character Set in effect, SH 16, LO 64, ST 1024, LT 10240, and PN 64 per
    /// component group, the `=` that ends it included (PS3.5 §6.2.1.2). A value's trailing
    /// spaces are padding and do not count; its leading spaces do. UC, UR and UT are bounded by
    /// their length field alone.
    ValueTooLong = 301,
    /// A value has a character outside its VR's repertoire (PS3.5 §6.2, Table 6.2-1): CS
    /// uppercase letters, digits, SPACE and `_`; AE the Default Character Repertoire without
    /// `\` and the control characters; AS, DA, DS, DT, IS, TM and UI their digits, letters and
    /// signs; UR the characters of RFC 3986 §2; SH, LO, PN and UC no control character, LT, ST
    /// and UT none but TAB, LF, FF and CR. Of the VRs that use the Specific Character Set
    /// (0008,0005), also a byte the declared character set does not define, and an ISO 2022
    /// escape sequence to a set (0008,0005) does not declare (PS3.5 §6.1.2.4, §6.1.2.5.4). The
    /// other VRs are of the Default Character Repertoire: a byte above 7FH or an ESC is outside
    /// theirs.
    InvalidCharacter = 302,
    /// A value is not of its VR's form (PS3.5 §6.2, Table 6.2-1; §9.1): a DA no date of the
    /// calendar; a TM, DT, DS, IS or AS not of its grammar or out of its ranges; a UI not of
    /// numeric components without leading zeros; a PN of more than three component groups or
    /// five components in a group; an AE of spaces alone; a UR with a leading or embedded
    /// space. Spaces before and after a DS or IS are allowed.
    MalformedValue = 303,
    /// A value is in a form of the ACR-NEMA standard that PS3.5 Table 6.2-1 says is not
    /// compliant, a DA written `YYYY.MM.DD` or a TM `HH:MM[:SS[.F]]`; or a value field of a VR
    /// other than UI is padded with NULL (00H), where PS3.5 §6.2 pads with SPACE.
    ///
    /// A warning: this validator's policy, a departure from PS3.5, under which such a value is
    /// not conformant. These forms are common in older objects and read unambiguously. The value
    /// is otherwise checked as if it were in the standard's form, so that a legacy date that is
    /// no date of the calendar is a [`Rule::MalformedValue`] as well.
    LegacyForm = 304,
    /// A value of a VR that uses the Specific Character Set (0008,0005) was not checked: the
    /// character set in effect is one this library does not decode, so its characters and
    /// length are not known (PS3.5 §6.1.2). Information only.
    ValueNotChecked = 305,

    /// A value is none of the Enumerated Values that a module or macro of the IOD gives the
    /// attribute for its position (PS3.5 §6.3): "the only Values allowed", another is invalid.
    /// Checked along the IOD's module tables, so only with an IOD; the module or macro is named
    /// in the message. An attribute several modules list is checked against each one's lists.
    NotEnumeratedValue = 401,
    /// A value is none of the Defined Terms that a module or macro of the IOD gives the attribute
    /// for its position (PS3.5 §6.3). A warning: implementers may extend Defined Terms, and such
    /// a value "shall not be considered to have an invalid Value"; a value outside the standard's
    /// is still worth knowing about.
    NotDefinedTerm = 402,
}

impl Rule {
    /// Every rule, in the order of their numbers.
    pub const ALL: &'static [Self] = &[
        Self::NoSopClass,
        Self::UnknownSopClass,
        Self::Truncated,
        Self::SopClassMismatch,
        Self::FileMetaVersion,
        Self::NoPart10Header,
        Self::FileMetaNotExplicitVrLittleEndian,
        Self::FileMetaGroupLengthMismatch,
        Self::RetiredSopClass,
        Self::TypeOneAbsent,
        Self::TypeOneEmpty,
        Self::TypeTwoAbsent,
        Self::UnverifiedCondition,
        Self::UnverifiedModuleCondition,
        Self::NotInIod,
        Self::TypeThreeEmptySequence,
        Self::PresentConditionFalse,
        Self::FileMetaElementInDataset,
        Self::ForbiddenGroupInItem,
        Self::VrMismatch,
        Self::VmMismatch,
        Self::LengthNotMultiple,
        Self::KnownTagAsUn,
        Self::RetiredMismatch,
        Self::UnusablePrivateDefinition,
        Self::ItemCountMismatch,
        Self::VrNotSelected,
        Self::ValueTooLong,
        Self::InvalidCharacter,
        Self::MalformedValue,
        Self::LegacyForm,
        Self::ValueNotChecked,
        Self::NotEnumeratedValue,
        Self::NotDefinedTerm,
    ];

    /// The rule's number, which never changes.
    #[must_use]
    pub const fn number(self) -> u16 {
        self as u16
    }

    /// The rule numbered `number`, if there is one.
    #[must_use]
    pub fn from_number(number: u16) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|rule| rule.number() == number)
    }

    /// The clause of the standard the rule enforces, e.g. `"PS3.5 §7.4.1"`; empty for
    /// [`Rule::Truncated`], which is about the report.
    #[must_use]
    pub const fn clause(self) -> &'static str {
        match self {
            Self::NoSopClass => "PS3.3 §C.12.1",
            Self::UnknownSopClass => "PS3.4 §B.5",
            Self::RetiredSopClass => "PS3.4 §B.6",
            Self::Truncated => "",
            Self::SopClassMismatch
            | Self::FileMetaVersion
            | Self::NoPart10Header
            | Self::FileMetaNotExplicitVrLittleEndian
            | Self::FileMetaGroupLengthMismatch
            | Self::FileMetaElementInDataset => "PS3.10 §7.1",
            Self::TypeOneAbsent | Self::TypeOneEmpty => "PS3.5 §7.4.1",
            Self::TypeTwoAbsent => "PS3.5 §7.4.3",
            Self::UnverifiedCondition => "PS3.5 §7.4.2, §7.4.4; PS3.3 §5.4",
            Self::UnverifiedModuleCondition => "PS3.3 §A.1.3.2",
            Self::NotInIod => "PS3.4 §B.4.1",
            Self::TypeThreeEmptySequence => "PS3.5 §7.4.5",
            Self::ForbiddenGroupInItem => "PS3.5 §7.5.1",
            Self::PresentConditionFalse => "PS3.5 §7.4.2, §7.4.4",
            Self::VrMismatch | Self::LengthNotMultiple | Self::ValueTooLong | Self::LegacyForm => {
                "PS3.5 §6.2"
            }
            Self::VmMismatch => "PS3.5 §6.4",
            Self::KnownTagAsUn => "PS3.5 §6.2.2",
            Self::RetiredMismatch => "PS3.6 §6",
            Self::UnusablePrivateDefinition => "PS3.3 §C.12.1.1.7",
            Self::ItemCountMismatch => "PS3.3 §C.12.1.1.7.2",
            Self::VrNotSelected => "PS3.5 Annex A, §8.3; PS3.3 Annex C",
            Self::InvalidCharacter => "PS3.5 §6.2, §6.1.2",
            Self::MalformedValue => "PS3.5 §6.2, §9.1",
            Self::ValueNotChecked => "PS3.5 §6.1.2",
            Self::NotEnumeratedValue | Self::NotDefinedTerm => "PS3.5 §6.3",
        }
    }

    /// The severity of the rule's findings.
    #[must_use]
    #[allow(
        clippy::match_same_arms,
        reason = "the rules of the V02xx, V03xx and V04xx groups each on their own line"
    )]
    pub const fn severity(self) -> Severity {
        // One arm per rule, so that a rule's severity is a change of its own line.
        match self {
            Self::NoSopClass | Self::TypeOneAbsent | Self::TypeOneEmpty | Self::TypeTwoAbsent => {
                Severity::Error
            }
            Self::SopClassMismatch => Severity::Error,
            Self::FileMetaVersion => Severity::Error,
            Self::NoPart10Header => Severity::Error,
            Self::FileMetaNotExplicitVrLittleEndian => Severity::Error,
            Self::FileMetaGroupLengthMismatch => Severity::Error,
            Self::UnknownSopClass | Self::RetiredSopClass | Self::Truncated => Severity::Warning,
            Self::UnverifiedCondition | Self::UnverifiedModuleCondition => Severity::Info,
            Self::NotInIod => Severity::Info,
            Self::TypeThreeEmptySequence => Severity::Error,
            Self::PresentConditionFalse => Severity::Error,
            Self::FileMetaElementInDataset => Severity::Error,
            Self::ForbiddenGroupInItem => Severity::Error,
            Self::VrMismatch => Severity::Error,
            Self::VmMismatch => Severity::Error,
            Self::LengthNotMultiple => Severity::Error,
            Self::KnownTagAsUn => Severity::Info,
            Self::RetiredMismatch => Severity::Warning,
            Self::UnusablePrivateDefinition => Severity::Error,
            Self::ItemCountMismatch => Severity::Error,
            Self::VrNotSelected => Severity::Error,
            Self::ValueTooLong => Severity::Error,
            Self::InvalidCharacter => Severity::Error,
            Self::MalformedValue => Severity::Error,
            Self::LegacyForm => Severity::Warning,
            Self::ValueNotChecked => Severity::Info,
            Self::NotEnumeratedValue => Severity::Error,
            Self::NotDefinedTerm => Severity::Warning,
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "V{:04}", self.number())
    }
}

/// Which part of a file a [`Finding`] is in: its data set, or its File Meta Information (PS3.10
/// §7.1). A finding's [`TagPath`] is relative to its part.
///
/// Every finding of [`validate`](crate::validate) and [`validate_against`](crate::validate_against)
/// is in the data set; [`validate_file`](crate::validate_file) also reports findings in the File
/// Meta Information: [`Rule::SopClassMismatch`], [`Rule::FileMetaVersion`],
/// [`Rule::NoPart10Header`], [`Rule::FileMetaNotExplicitVrLittleEndian`],
/// [`Rule::FileMetaGroupLengthMismatch`], those of the presence rules about its elements by their types in
/// PS3.10 Table 7.1-1 ([`Rule::TypeOneAbsent`], [`Rule::TypeOneEmpty`],
/// [`Rule::PresentConditionFalse`]), of the VR and VM rules (V02xx) and the value-format rules
/// (V03xx) about its elements, and [`Rule::UnknownSopClass`] or [`Rule::RetiredSopClass`] when the
/// Media Storage SOP Class UID (0002,0002) is what named no IOD. A finding about the report as a whole,
/// [`Rule::Truncated`], is always in [`Part::Dataset`], with the empty path; so is a
/// [`Rule::FileMetaElementInDataset`], about an element of group 0002 that is in the data set,
/// where it does not belong, and a [`Rule::ForbiddenGroupInItem`].
///
/// # Examples
/// ```
/// use dcmkit_validate::Part;
///
/// assert_eq!(Part::default(), Part::Dataset);
/// assert_eq!(Part::FileMeta.as_str(), "meta");
/// assert_eq!(Part::Dataset.to_string(), "dataset");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Part {
    /// The data set (PS3.10 §7.2): of a file, [`DicomFile::dataset`].
    #[default]
    Dataset,
    /// The File Meta Information (PS3.10 §7.1), the group 0002 elements before the data set:
    /// [`FileMeta::elements`](dcmkit_object::FileMeta::elements) of [`DicomFile::meta`].
    FileMeta,
}

impl Part {
    /// The part as the JSON form and [`Finding`]'s text form write it: `"dataset"` or `"meta"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dataset => "dataset",
            Self::FileMeta => "meta",
        }
    }

    /// The elements of `file` that are this part: its data set, or the elements of its File Meta
    /// Information. The [`TagPath`] of a finding in the part is relative to them.
    #[must_use]
    pub fn of<'d, 'a>(self, file: &'d DicomFile<'a>) -> &'d Dataset<'a> {
        match self {
            Self::Dataset => &file.dataset,
            Self::FileMeta => file.meta.elements(),
        }
    }
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One step of a [`TagPath`]: a data element, and, unless it is the last step, which item of
/// that sequence the path goes on in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PathStep {
    /// The tag of the data element, in the data set or item the steps before lead to.
    pub tag: Tag,
    /// The index, from zero, of the item of the sequence `tag` that the path goes on in. `None`
    /// on the last step when the path names the data element itself; `Some` on the last step
    /// names that item as a whole.
    pub item: Option<usize>,
}

impl PathStep {
    /// The step to the data element `tag` itself.
    #[must_use]
    pub const fn element(tag: Tag) -> Self {
        Self { tag, item: None }
    }

    /// The step into item `index` (from zero) of the sequence `tag`.
    #[must_use]
    pub const fn item(tag: Tag, index: usize) -> Self {
        Self {
            tag,
            item: Some(index),
        }
    }
}

/// Where in a data set's tree of sequences and items a [`Finding`] is: the steps from the top
/// level down, in the [`Part`] of the file the finding is in. `(0040,A730)[2]/(0008,0100)` is
/// Code Value in the third item of Content Sequence; items count from zero.
///
/// The empty path is the data set as a whole, which a finding about a module has.
/// [`element_path`](Self::element_path) gives the form [`Dataset::get_path`] takes, and
/// [`get`](Self::get) looks the path up directly; [`Finding::element_in`] looks a finding's path
/// up in a file, in the data set or the File Meta Information as its part says.
///
/// # Examples
/// ```
/// use dcmkit_dictionary::tags;
/// use dcmkit_validate::{PathStep, TagPath};
///
/// let path = TagPath::new(vec![
///     PathStep::item(tags::CONTENT_SEQUENCE, 2),
///     PathStep::element(tags::CODE_VALUE),
/// ]);
/// assert_eq!(path.to_string(), "(0040,A730)[2]/(0008,0100)");
/// assert_eq!(
///     path.element_path(),
///     Some((vec![(tags::CONTENT_SEQUENCE, 2)], tags::CODE_VALUE))
/// );
/// assert!(TagPath::root().is_empty());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct TagPath(Vec<PathStep>);

impl TagPath {
    /// The path of `steps`, outermost first.
    #[must_use]
    pub const fn new(steps: Vec<PathStep>) -> Self {
        Self(steps)
    }

    /// The empty path: the data set as a whole.
    #[must_use]
    pub const fn root() -> Self {
        Self(Vec::new())
    }

    /// The path of the top-level data element `tag`.
    #[must_use]
    pub fn element(tag: Tag) -> Self {
        Self(vec![PathStep::element(tag)])
    }

    /// The steps, outermost first.
    #[must_use]
    pub fn steps(&self) -> &[PathStep] {
        &self.0
    }

    /// Whether the path has no steps: the data set as a whole.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The path as [`Dataset::get_path`] takes it: the `(sequence, item)` steps down to the item
    /// the element is in, and the element's tag. `None` for a path that names no data element:
    /// the empty path, a path that names an item as a whole, or one with an inner step that
    /// names no item.
    #[must_use]
    pub fn element_path(&self) -> Option<(Vec<(Tag, usize)>, Tag)> {
        let (last, inner) = self.0.split_last()?;
        if last.item.is_some() {
            return None;
        }
        let items = inner
            .iter()
            .map(|step| step.item.map(|index| (step.tag, index)))
            .collect::<Option<Vec<_>>>()?;
        Some((items, last.tag))
    }

    /// The data element the path names in `dataset`, if it is there (see
    /// [`element_path`](Self::element_path)).
    #[must_use]
    pub fn get<'d, 'a>(&self, dataset: &'d Dataset<'a>) -> Option<&'d DataElement<'a>> {
        let (items, tag) = self.element_path()?;
        dataset.get_path(&dcmkit_object::TagPath::from_element_path(&items, tag))
    }
}

impl FromIterator<PathStep> for TagPath {
    fn from_iter<I: IntoIterator<Item = PathStep>>(steps: I) -> Self {
        Self(steps.into_iter().collect())
    }
}

impl fmt::Display for TagPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, step) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("/")?;
            }
            write!(f, "{}", step.tag)?;
            if let Some(item) = step.item {
                write!(f, "[{item}]")?;
            }
        }
        Ok(())
    }
}

/// One thing the validator found: which [`Rule`] it breaches and how seriously, where, what, and
/// the clause of the standard the rule enforces (REQ-VAL-0007).
///
/// # Examples
/// ```
/// use dcmkit_dictionary::tags;
/// use dcmkit_object::Dataset;
/// use dcmkit_validate::{Rule, Severity, TagPath, validate};
///
/// let report = validate(&Dataset::new());
/// let finding = &report.findings[0];
/// assert_eq!(finding.rule, Rule::NoSopClass);
/// assert_eq!(finding.severity, Severity::Error);
/// assert_eq!(finding.path, TagPath::element(tags::SOP_CLASS_UID));
/// assert_eq!(finding.clause, "PS3.3 §C.12.1");
/// assert_eq!(
///     finding.to_string(),
///     "V0001 error (0008,0016): SOP Class UID (0008,0016) is absent: no IOD to validate against"
/// );
/// ```
///
/// A finding in the File Meta Information says so in its text form, after the severity:
/// ```
/// use dcmkit_core::Vr;
/// use dcmkit_dictionary::tags;
/// use dcmkit_object::{DataElement, Dataset, DicomFile, FileMeta};
/// use dcmkit_validate::{Part, Rule, validate_file};
///
/// let mut meta = Dataset::new();
/// meta.insert(DataElement::bytes(tags::FILE_META_INFORMATION_VERSION, Vr::Ob, vec![1, 0]));
/// let file = DicomFile::new(FileMeta::new(meta), Dataset::new());
/// let report = validate_file(&file);
/// let finding = &report.findings[0];
/// assert_eq!((finding.rule, finding.part), (Rule::FileMetaVersion, Part::FileMeta));
/// assert!(finding.to_string().starts_with("V0005 error meta (0002,0001): "));
/// assert!(finding.element_in(&file).is_some());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Finding {
    /// The rule breached. Match on this, not on the message.
    pub rule: Rule,
    /// How serious the finding is: the rule's [severity](Rule::severity).
    pub severity: Severity,
    /// Which part of the file the finding is in, the one its `path` is relative to: the data set,
    /// or the File Meta Information. [`Part::Dataset`] but for some findings of
    /// [`validate_file`](crate::validate_file).
    pub part: Part,
    /// Where in the [part](Self::part): the attribute concerned, or the empty path for the part
    /// as a whole.
    pub path: TagPath,
    /// A description for people. Its wording may change; the `rule` is what to match on.
    pub message: String,
    /// The clause of the standard the rule enforces: the rule's [clause](Rule::clause), but
    /// for a presence finding in the [File Meta Information](Part::FileMeta), `PS3.10 §7.1`,
    /// where the types of its elements are given.
    pub clause: &'static str,
    /// The module of the IOD whose table the requirement is in, where there is one. For an
    /// attribute nested in sequence items, the module of the top-level sequence.
    pub module: Option<&'static Module>,
}

impl Finding {
    /// A finding of `rule` at `path`, with the rule's severity and clause, and no module.
    #[must_use]
    pub(crate) fn new(rule: Rule, path: TagPath, message: impl Into<String>) -> Self {
        Self {
            rule,
            severity: rule.severity(),
            part: Part::Dataset,
            path,
            message: message.into(),
            clause: rule.clause(),
            module: None,
        }
    }

    /// The finding, about a requirement of `module`.
    #[must_use]
    pub(crate) const fn in_module(mut self, module: &'static Module) -> Self {
        self.module = Some(module);
        self
    }

    /// The finding, enforcing `clause` rather than its rule's.
    #[must_use]
    pub(crate) const fn with_clause(mut self, clause: &'static str) -> Self {
        self.clause = clause;
        self
    }

    /// The finding, in `part` of the file.
    #[must_use]
    pub(crate) const fn in_part(mut self, part: Part) -> Self {
        self.part = part;
        self
    }

    /// The data element the finding is about in `file`, if it is there: its
    /// [path](Self::path) looked up ([`TagPath::get`]) in the [part](Self::part) of `file` the
    /// finding is in ([`Part::of`]). `None` for a finding about a part as a whole, a module or a
    /// sequence item, and for one about an absent attribute, but for a [`Rule::TypeOneAbsent`]
    /// about the Transfer Syntax UID (0002,0010) of a bare data set's File Meta Information that
    /// the reader added, not being in the input: that added element.
    #[must_use]
    pub fn element_in<'d, 'a>(&self, file: &'d DicomFile<'a>) -> Option<&'d DataElement<'a>> {
        self.path.get(self.part.of(file))
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.rule, self.severity)?;
        if self.part == Part::FileMeta {
            write!(f, " {}", self.part)?;
        }
        if !self.path.is_empty() {
            write!(f, " {}", self.path)?;
        }
        write!(f, ": {}", self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::{PathStep, Rule, Severity, TagPath};
    use dcmkit_dictionary::tags;

    #[test]
    fn rules_are_numbered_once_and_spelled_with_four_digits() {
        // Covers: REQ-VAL-0007
        let numbers: Vec<u16> = Rule::ALL.iter().map(|rule| rule.number()).collect();
        assert!(
            numbers.windows(2).all(|pair| pair[0] < pair[1]),
            "ascending and unique: {numbers:?}"
        );
        for &rule in Rule::ALL {
            assert_eq!(Rule::from_number(rule.number()), Some(rule));
            let text = rule.to_string();
            assert_eq!(text.len(), 5, "{text}");
            assert_eq!(text, format!("V{:04}", rule.number()));
            assert!(
                rule.clause().starts_with("PS3.") || rule == Rule::Truncated,
                "{rule}: {}",
                rule.clause()
            );
        }
        assert_eq!(Rule::from_number(0), None);
        assert_eq!(Rule::NoSopClass.to_string(), "V0001");
    }

    #[test]
    fn the_numbers_are_the_documented_ones() {
        // Covers: REQ-VAL-0007, REQ-VAL-0008
        // Stored rule ids must keep their meaning: these never change.
        let fixed = [
            (Rule::NoSopClass, 1),
            (Rule::UnknownSopClass, 2),
            (Rule::Truncated, 3),
            (Rule::SopClassMismatch, 4),
            (Rule::FileMetaVersion, 5),
            (Rule::NoPart10Header, 6),
            (Rule::FileMetaNotExplicitVrLittleEndian, 7),
            (Rule::FileMetaGroupLengthMismatch, 8),
            (Rule::RetiredSopClass, 9),
            (Rule::TypeOneAbsent, 101),
            (Rule::TypeOneEmpty, 102),
            (Rule::TypeTwoAbsent, 103),
            (Rule::UnverifiedCondition, 104),
            (Rule::UnverifiedModuleCondition, 105),
            (Rule::NotInIod, 106),
            (Rule::TypeThreeEmptySequence, 107),
            (Rule::PresentConditionFalse, 108),
            (Rule::FileMetaElementInDataset, 109),
            (Rule::ForbiddenGroupInItem, 110),
            (Rule::VrMismatch, 201),
            (Rule::VmMismatch, 202),
            (Rule::LengthNotMultiple, 203),
            (Rule::KnownTagAsUn, 204),
            (Rule::RetiredMismatch, 205),
            (Rule::UnusablePrivateDefinition, 206),
            (Rule::ItemCountMismatch, 207),
            (Rule::VrNotSelected, 208),
            (Rule::ValueTooLong, 301),
            (Rule::InvalidCharacter, 302),
            (Rule::MalformedValue, 303),
            (Rule::LegacyForm, 304),
            (Rule::ValueNotChecked, 305),
            (Rule::NotEnumeratedValue, 401),
            (Rule::NotDefinedTerm, 402),
        ];
        assert_eq!(fixed.len(), Rule::ALL.len());
        for (rule, number) in fixed {
            assert_eq!(rule.number(), number, "{rule:?}");
        }
    }

    #[test]
    fn severities_order_by_seriousness() {
        // Covers: REQ-VAL-0007
        let mut severities = vec![Severity::Warning, Severity::Error, Severity::Info];
        severities.sort();
        assert_eq!(
            severities,
            [Severity::Info, Severity::Warning, Severity::Error]
        );
        assert_eq!(Severity::Info.to_string(), "info");
        assert_eq!(Severity::Warning.to_string(), "warning");
    }

    #[test]
    fn paths_display_and_resolve() {
        // Covers: REQ-VAL-0007
        let element = TagPath::element(tags::PATIENT_ID);
        assert_eq!(element.to_string(), "(0010,0020)");
        assert_eq!(element.element_path(), Some((vec![], tags::PATIENT_ID)));

        assert_eq!(TagPath::root().to_string(), "");
        assert_eq!(TagPath::root().element_path(), None);

        let item = TagPath::new(vec![PathStep::item(tags::REFERENCED_STUDY_SEQUENCE, 0)]);
        assert_eq!(item.to_string(), "(0008,1110)[0]");
        assert_eq!(item.element_path(), None, "names an item");

        let gap = TagPath::new(vec![
            PathStep::element(tags::REFERENCED_STUDY_SEQUENCE),
            PathStep::element(tags::REFERENCED_SOP_CLASS_UID),
        ]);
        assert_eq!(gap.element_path(), None, "no item on an inner step");
    }
}
