//! The Information Object Definitions of DICOM: every composite IOD's modules with their usage
//! (PS3.3 Annex A), each module's and macro's attributes with their type and nesting (PS3.3
//! Annex C, Section 10, Annex F), the IOD each storage SOP Class stores (PS3.4 Table B.5-1,
//! with Tables GG.3-1 and I.4-1), and the SOP Class that replaces each retired one of PS3.4
//! Table B.6-1 ([`replacement_sop_class`]); and, in [`query`], the levels of the Query/Retrieve
//! Information Models and the keys of each level (PS3.4 §C.6).
//!
//! These are the tables a validator checks a data set against; checking is not done here.
//!
//! The tables are **generated** from the vendored `DocBook` XML of the pinned edition of the
//! standard ([`dictionary::EDITION`]) by `cargo xtask codegen`; nothing in them is
//! hand-maintained. The standard's tables are irregular: the rows and tables the generator could
//! not read cleanly are listed, with the reason, in `src/iod/generated/UNPARSED.md`,
//! never silently dropped.
//!
//! The model follows the standard's:
//! - an [`Iod`] is a list of [`ModuleUse`]s: the Information Entity, the [`Module`], and its
//!   [`Usage`] — Mandatory, Conditional (with the condition, as the standard words it) or User
//!   Option (PS3.3 §A.1.3);
//! - a [`Module`] and a [`Macro`] are lists of [`Entry`]s: an [`Attribute`] with its tag, its
//!   [`AttributeType`] (PS3.5 §7.4) and, for type 1C and 2C, its condition; or an [`Inclusion`]
//!   of a macro, which stays a reference to the shared [`Macro`] ("Include Table 10-18 …", PS3.3
//!   §5.4), not copied in, with the condition the inclusion is under, if any ("Include Table
//!   C.18.2-1 … if and only if Value Type (0040,A040) is NUM.", PS3.3 Table C.17-5);
//! - the attributes of a sequence's items nest in [`Attribute::items`] (the `>` of the
//!   standard's tables, PS3.3 §5.2);
//! - a row that stands for any number of attributes of a kind is an [`Entry::Any`]: any
//!   attribute (">>Any Attributes", PS3.3 Table C.38.2-1), of some VRs, of the top-level data
//!   set, private attributes, those of a referenced SOP Instance, of the modules of an
//!   Information Entity or of a module, see [`AnyOf`]; with its type;
//! - a row whose attributes are those of a macro the value of another attribute selects is an
//!   [`Entry::Select`]: ">Include Record Selection Keys" (PS3.3 Table F.3-3), the keys of each
//!   type of Directory Record, Tables F.5-1 to F.5-49, each a [`Macro`], chosen by Directory
//!   Record Type (0004,1430);
//! - the subheading rows of a table, which name a group of its rows and no attribute, are not
//!   represented: "BASIC CODED ENTRY ATTRIBUTES" (PS3.3 Tables 8.8-1 and 8.8-1a) and "ENHANCED
//!   ENCODING MODE" (Table 8.8-1);
//! - the Enumerated Values and Defined Terms a row gives its attribute are
//!   [`Attribute::values`], each list a [`ValueSet`] (PS3.5 §6.3);
//! - the rows of a module whose Type counts instead of the one another module gives the same
//!   attribute, as the standard says there ("This type definition shall override the definition in
//!   the General Series Module", PS3.3 Table C.8-24), are [`Module::type_overrides`], each a
//!   [`TypeOverride`]. Every other attribute that several modules of an IOD list has the strictest
//!   of its Types (PS3.3 §C.1.2.3);
//! - [`Module::flatten`] (and [`Macro::flatten`], [`flatten`]) walks the attributes with the
//!   inclusions expanded, each with its nesting depth and the condition of the conditional
//!   inclusion it came through;
//! - an enhanced multi-frame IOD also has its functional group macros,
//!   [`Iod::functional_groups`]: each [`FunctionalGroupUse`] a [`Macro`] with its [`Usage`] and
//!   its [`Placement`] in the Shared or the per-frame Functional Groups Sequence (PS3.3
//!   §C.7.6.16). The rows "Include … Functional Group Macros" of the modules that hold
//!   those sequences stand for that list, and are not in [`Module::entries`].
//!
//! Conditions, of modules, functional groups, inclusions and attributes, and the notes of
//! Mandatory and User Option usages ([`ModuleUse::note`], [`FunctionalGroupUse::note`]) are the
//! standard's text; evaluating them is not part of this module.
//!
//! # Examples
//! ```
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::iod::{AttributeType, Placement, Usage, iod_for_sop_class};
//!
//! let ct = iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("a storage SOP Class");
//! assert_eq!((ct.name, ct.section), ("CT Image IOD", "A.3"));
//!
//! let patient = ct
//!     .modules
//!     .iter()
//!     .find(|m| m.module.section == "C.7.1.1")
//!     .expect("the Patient Module");
//! assert_eq!(patient.ie, "Patient");
//! assert_eq!(patient.usage, Usage::Mandatory);
//!
//! let name = patient
//!     .module
//!     .flatten()
//!     .find(|a| a.attribute.tag == tags::PATIENT_NAME)
//!     .expect("Patient's Name");
//! assert_eq!(name.attribute.kind, AttributeType::Two);
//! assert_eq!(name.depth, 0);
//!
//! // An enhanced multi-frame IOD's functional group macros (PS3.3 Table A.38-2).
//! let enhanced_ct = iod_for_sop_class(uids::ENHANCED_CT_IMAGE_STORAGE).expect("an IOD");
//! let frame_content = enhanced_ct
//!     .functional_groups
//!     .iter()
//!     .find(|g| g.table.name == "Frame Content Macro")
//!     .expect("the Frame Content Macro");
//! assert_eq!(frame_content.usage, Usage::Mandatory);
//! assert_eq!(frame_content.placement, Placement::PerFrame);
//! assert!(ct.functional_groups.is_empty());
//! ```
//!
//! [`dictionary::EDITION`]: crate::dictionary::EDITION

mod generated;
pub mod query;

use std::fmt;

use crate::core::{Tag, Vr};

/// A composite Information Object Definition: one table of PS3.3 Annex A (or Annex F, the Basic
/// Directory IOD), e.g. "CT Image IOD", §A.3, Table A.3-1.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Iod {
    /// The title of the IOD's section, e.g. `"CT Image IOD"`.
    pub name: &'static str,
    /// The IOD's section of PS3.3, e.g. `"A.3"`.
    pub section: &'static str,
    /// The rows of the IOD's module table, in the standard's order.
    pub modules: &'static [ModuleUse],
    /// The rows of the IOD's Functional Group Macros table, in the standard's order (e.g. Table
    /// A.38-2 of the Enhanced CT Image IOD): the macros the IOD's functional group sequences hold
    /// (PS3.3 §C.7.6.16, §A.1.3). Empty for an IOD without functional groups.
    ///
    /// An IOD has them when it uses one of the modules that carry functional groups: the
    /// Multi-frame Functional Groups Module (§C.7.6.16), the Current Frame Functional Groups
    /// Module (§C.7.6.27), the Real-Time Acquisition Module (§C.7.6.28) or the Sparse Multi-frame
    /// Functional Groups Module (§C.7.6.29). The rows "Include … Functional Group Macros" in
    /// the items of those modules' functional group sequences stand for this list:
    /// they are not in [`Module::entries`]. See [`FunctionalGroupUse`].
    ///
    /// An IOD whose section only refers to another IOD's table has that table's list: the
    /// Enhanced MR Color Image IOD (§A.36.4) the Enhanced MR Image IOD's (Table A.36-2).
    pub functional_groups: &'static [FunctionalGroupUse],
}

/// One row of an IOD's Functional Group Macros table (PS3.3 §C.7.6.16, §A.1.3), e.g. "Pixel
/// Measures | C.7.6.16.2.1 | M" of Table A.38-2 (Enhanced CT Image IOD): a functional group
/// macro, its usage in the IOD, and the functional group sequences it may be in.
///
/// The functional group sequences are the Shared Functional Groups Sequence (5200,9229), whose
/// one item holds the macros that apply to every frame, and a frame-level sequence, with an item
/// per frame or per selected frame: the Per-Frame Functional Groups Sequence (5200,9230) of the
/// Multi-frame Functional Groups Module (§C.7.6.16), the Current Frame Functional Groups
/// Sequence (0006,0001) of the Current Frame Functional Groups Module (§C.7.6.27), the Selected
/// Frame Functional Groups Sequence (3002,0101) of the Sparse Multi-frame Functional Groups
/// Module (§C.7.6.29). The Real-Time Acquisition Module (§C.7.6.28) holds the Shared Functional
/// Groups Sequence. A macro is in the shared item or in the frame-level items, not both
/// (§C.7.6.16.1.1); its [`placement`](Self::placement) may restrict it to one of them.
///
/// The macro is a [`Macro`] like those modules include: the attribute table of the section the
/// row references, whose first row is the macro's functional group sequence attribute, e.g.
/// Pixel Measures Sequence (0028,9110) of Table C.7.6.16-2.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FunctionalGroupUse {
    /// The functional group macro, e.g. the Pixel Measures Macro, Table C.7.6.16-2.
    pub table: &'static Macro,
    /// Whether the macro is mandatory, conditional, or a user option in this IOD (PS3.3
    /// §A.1.3). The condition of [`Usage::Conditional`] is the standard's text after the `C`,
    /// a sentence on the macro's placement included ("Required if not empty. Shall not be used
    /// as a Shared Functional Group.", Table A.51-2).
    pub usage: Usage,
    /// For a Mandatory or User Option macro, the text the usage cell has after the `M` or `U`,
    /// as the standard words it, e.g. `"May not be used as a Shared Functional Group."` (Table
    /// A.38-2); `None` when it has none, and for a Conditional macro, as
    /// [`ModuleUse::note`].
    pub note: Option<&'static str>,
    /// Which functional group sequence the macro may be in, from the usage's text.
    pub placement: Placement,
}

/// Which functional group sequence a functional group macro may be in, in an IOD (PS3.3
/// §C.7.6.16; see [`FunctionalGroupUse`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Placement {
    /// Either the Shared Functional Groups Sequence (5200,9229) or the frame-level sequence,
    /// not both (§C.7.6.16.1.1): the usage says nothing of where the macro goes.
    Any,
    /// Only the Shared Functional Groups Sequence: "May not be used as a Per-Frame Functional
    /// Group", "Shall be used as a Shared Functional Group".
    Shared,
    /// Only the frame-level sequence (Per-Frame (5200,9230), Current Frame (0006,0001) or
    /// Selected Frame (3002,0101) Functional Groups Sequence): "May not be used as a Shared
    /// Functional Group", "Shall not be used as a Shared Functional Group".
    PerFrame,
}

/// One row of an IOD's module table: a module, the Information Entity it belongs to, and its
/// usage in the IOD (PS3.3 §A.1.3).
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModuleUse {
    /// The Information Entity, e.g. `"Patient"`, `"Series"`, `"Image"`.
    pub ie: &'static str,
    /// The module.
    pub module: &'static Module,
    /// Whether the module is mandatory, conditional, or a user option in this IOD.
    pub usage: Usage,
    /// For a Mandatory or User Option module, the text the usage cell has after the `M` or `U`,
    /// as the standard words it, e.g. `"See Section A.5.4.1"` or `"Shall not be present if the
    /// ICC Profile Module is present."` (PS3.3 Table A.32.1-2); `None` when it has none, and for
    /// a Conditional module, whose text is its [`Usage::Conditional`] condition.
    pub note: Option<&'static str>,
}

/// The usage of a module or functional group macro in an IOD (PS3.3 §A.1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a module or macro is M, C or U (PS3.3 §A.1.3)"
)]
pub enum Usage {
    /// `M`: the module or macro shall be supported.
    Mandatory,
    /// `C`: the module or macro shall be supported under the condition, which is the standard's
    /// text after the `C`, e.g. `"Required if contrast media was used in this image."`.
    Conditional(&'static str),
    /// `U`: the module or macro may be supported.
    UserOption,
}

/// A module: one section of PS3.3 Annex C (or Annex F) with its attribute table, e.g. "Patient
/// Module", §C.7.1.1, Table C.7-1.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Module {
    /// The title of the module's section, e.g. `"Patient Module"`.
    pub name: &'static str,
    /// The module's section of PS3.3, e.g. `"C.7.1.1"`.
    pub section: &'static str,
    /// The rows of the module's attribute table, in the standard's order. Empty for the few
    /// modules whose section has no attribute table the generator could read (listed in
    /// `UNPARSED.md`).
    pub entries: &'static [Entry],
    /// The attributes of the module whose Type here counts instead of the one another module gives
    /// them, in an IOD that has both modules, in the standard's order; empty for most modules.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::iod::{AttributeType, module_by_section};
    ///
    /// // A Secondary Capture Image needs no Modality, though the General Series Module has it as
    /// // Type 1.
    /// let sc_equipment = module_by_section("C.8.6.1").expect("the SC Equipment Module");
    /// let modality = sc_equipment.attribute(tags::MODALITY).expect("Modality");
    /// assert_eq!(modality.kind, AttributeType::Three);
    /// assert_eq!(sc_equipment.type_overrides[0].attribute, [tags::MODALITY]);
    /// assert_eq!(sc_equipment.type_overrides[0].modules, ["C.7.3.1"]);
    /// ```
    pub type_overrides: &'static [TypeOverride],
}

/// A row of a module that says its Type, with its condition, counts instead of the one that other
/// modules give the same attribute (PS3.3 §C.1.2.3): "the Type designation applicable for the
/// Attribute of the specific IOD is the lowest Type value […], unless explicitly stated by the
/// Attribute description."
///
/// It may loosen the Type, as Modality (0008,0060), Type 3 in the SC Equipment Module (§C.8.6.1)
/// and Type 1 in the General Series Module; or tighten it, as Shutter Presentation Value
/// (0018,1622), Type 1C in the Presentation State Shutter Module (§C.11.12) and Type 3 in the
/// Display Shutter Module. It says nothing of an IOD that has only one of the modules, nor of the
/// attribute's [`Attribute::values`].
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TypeOverride {
    /// The attribute, by its place in the module and in the others: its tag, after those of the
    /// sequences whose items it is in, outermost first.
    pub attribute: &'static [Tag],
    /// The PS3.3 sections of the modules whose Type for the attribute does not count, e.g.
    /// `"C.7.3.1"`.
    pub modules: &'static [&'static str],
    /// The sentence of the attribute's description that says so, as the standard words it, with its
    /// cross-references spelled out: `"This type definition shall override the definition in the
    /// Section C.7.3.1."`.
    pub text: &'static str,
}

impl Module {
    /// The attributes of the module with every macro inclusion expanded, depth first, in the
    /// standard's order (see [`flatten`]).
    #[must_use]
    pub fn flatten(&'static self) -> Flatten {
        flatten(self.entries)
    }

    /// The attribute at the top level of the module, macro inclusions expanded (depth 0 of
    /// [`Module::flatten`]), that [matches](Attribute::matches) `tag`: for `(6002,3000)`, the
    /// Overlay Data `(60xx,3000)` of the Overlay Plane Module (PS3.3 §C.9.2). The first in the
    /// standard's order when several rows list it (in macros included under different
    /// conditions); `None` when the module does not list it at its top level.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Tag;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::iod::module_by_section;
    ///
    /// let overlay_plane = module_by_section("C.9.2").expect("the Overlay Plane Module");
    /// let data = overlay_plane.attribute(Tag::new(0x6002, 0x3000)).expect("Overlay Data");
    /// assert_eq!(data.tag, tags::OVERLAY_DATA);
    /// assert!(overlay_plane.attribute(Tag::new(0x6020, 0x3000)).is_none(), "past 601E");
    /// ```
    #[must_use]
    pub fn attribute(&'static self, tag: Tag) -> Option<&'static Attribute> {
        top_level_attribute(self.flatten(), tag)
    }
}

/// A macro: an attribute table that modules and other macros include, e.g. "Issuer of Patient
/// ID Macro", Table 10-18 (PS3.3 §5.4). Inclusions refer to the one shared definition.
#[non_exhaustive]
pub struct Macro {
    /// The table's caption without its trailing "Attributes", e.g. `"Issuer of Patient ID
    /// Macro"`.
    pub name: &'static str,
    /// The PS3.3 section the table is in, e.g. `"10.17"`.
    pub section: &'static str,
    /// The table's label, e.g. `"10-18"`.
    pub table: &'static str,
    /// The rows of the table, in the standard's order.
    pub entries: &'static [Entry],
}

impl Macro {
    /// The attributes of the macro with every inclusion expanded (see [`flatten`]).
    #[must_use]
    pub fn flatten(&'static self) -> Flatten {
        flatten(self.entries)
    }

    /// The attribute at the top level of the macro, inclusions expanded (depth 0 of
    /// [`Macro::flatten`]), that [matches](Attribute::matches) `tag`, as [`Module::attribute`]
    /// finds one in a module.
    #[must_use]
    pub fn attribute(&'static self, tag: Tag) -> Option<&'static Attribute> {
        top_level_attribute(self.flatten(), tag)
    }
}

/// The first attribute at depth 0 of `walk` that matches `tag`.
fn top_level_attribute(walk: Flatten, tag: Tag) -> Option<&'static Attribute> {
    walk.filter(|flat| flat.depth == 0)
        .map(|flat| flat.attribute)
        .find(|attribute| attribute.matches(tag))
}

/// Macros include each other recursively (the content tree of a Structured Report), so the
/// `Debug` form names a macro instead of printing its entries.
impl fmt::Debug for Macro {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Macro")
            .field("name", &self.name)
            .field("section", &self.section)
            .field("table", &self.table)
            .finish_non_exhaustive()
    }
}

/// Each macro is generated once: two macros are equal when they are the same table.
impl PartialEq for Macro {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Macro {}

/// One row of a module's or macro's attribute table.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Entry {
    /// An attribute.
    Attribute(Attribute),
    /// "Include Table …": the attributes of a macro, at this row's nesting level (PS3.3 §5.4).
    Include(Inclusion),
    /// A row that stands for no single attribute but for any number of attributes of a kind,
    /// at this row's nesting level: ">>Any Attributes" (PS3.3 Table C.38.2-1), "Include any
    /// Private Attributes that contain Raw Data information." (Table C.19-1), ….
    Any(AnyAttributes),
    /// A row whose attributes depend on the value of another attribute: the macro that the
    /// value selects, at this row's nesting level. ">Include Record Selection Keys" (PS3.3 Table
    /// F.3-3): the keys of the type of Directory Record that Directory Record Type (0004,1430)
    /// says (§F.5).
    Select(Selection),
}

/// A row of an attribute table that stands for any number of attributes of a kind rather than
/// for one attribute ([`Entry::Any`]), e.g. ">>Any DA, DT, or TM Attributes | 2 | Key Attribute
/// Values for matching. Multiple Attributes may be present." (PS3.3 Table C.38.2-1).
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnyAttributes {
    /// The type the row gives the attributes it stands for (PS3.5 §7.4). The rows that have no
    /// Type cell ("Optionally, all other Attributes …", Table C.36.23-1; "Include any Private
    /// Attributes …", Table C.19-1) are [`AttributeType::Three`]: they say the attributes may
    /// be present, and do not require any.
    pub kind: AttributeType,
    /// What attributes the row stands for.
    pub of: AnyOf,
    /// The row's text as the standard words it, without the `>` of its nesting: its first
    /// cell, then, after a line break (`'\n'`), its description cell where it has one, e.g.
    /// `"Any UI Key Attribute\nKey Attribute Value for matching."` (Table C.38.2-1).
    pub description: &'static str,
}

/// What attributes an [`AnyAttributes`] row stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnyOf {
    /// Any attribute: ">>Any Attributes" (PS3.3 Table C.38.2-1, the Key Attributes of the
    /// Empty Value and the General Matching Sequences).
    Any,
    /// Any attribute whose VR is one of these: ">>Any DA, DT, or TM Attributes" (DA, DT, TM)
    /// and ">>Any UI Key Attribute" (UI) of PS3.3 Table C.38.2-1.
    Vr(&'static [Vr]),
    /// Any attribute of the top-level data set, with its earlier value: ">>Any Attribute from
    /// the top level Data Set that was modified or removed." (PS3.3 Table C.12.1.1.9-1, the
    /// items of the Modified Attributes Sequence (0400,0550)). It may be a sequence, with its
    /// items.
    TopLevelDataset,
    /// Private attributes (PS3.5 §7.8): "Include any Private Attributes that contain Raw Data
    /// information." (PS3.3 Table C.19-1, §C.19.1.1).
    Private,
    /// The attributes at the row's level of the SOP Instance that this sequence attribute
    /// references, at the same place in its nesting: "Optionally, all other Attributes at
    /// Instance level that are part of the RT Radiation SOP Instance referenced in Referenced RT
    /// Instance Sequence (300A,0631) …", and the same row at RT Control Point level in the
    /// items of the RT Radiation Salvage Record Control Point Sequence (PS3.3 Table C.36.23-1,
    /// §C.36.23.1.1).
    ReferencedInstance(Tag),
    /// Any attribute of the modules of this Information Entity, its name as the standard writes
    /// it (`"Patient"`, `"SR Document"`, `"Waveform Presentation State"`): the last row of most
    /// key tables of a Directory Record (PS3.3 §F.5, e.g. "Any other Attribute of the Patient IE
    /// Modules", Table F.5-1), the "other" meaning besides the keys the table lists before it.
    /// Tables F.5-25 and F.5-26 word it "Any Attribute of the SR Document IE Modules", the same
    /// row.
    IeModules(&'static str),
    /// Any attribute of the module of this PS3.3 section but those excepted: "Any other
    /// Attribute of the Section C.24.2 except Encapsulated Document (0042,0011)" (PS3.3 Table
    /// F.5-32, the Encapsulated Document Module), besides the keys the table lists before it.
    #[non_exhaustive]
    Module {
        /// The module's PS3.3 section, e.g. `"C.24.2"`.
        section: &'static str,
        /// The attributes of the module the row excepts.
        except: &'static [Tag],
    },
}

/// A row of an attribute table whose attributes are those of a macro that the value of another
/// attribute selects ([`Entry::Select`]): ">Include Record Selection Keys" (PS3.3 Table F.3-3),
/// the keys of the Directory Record's type (§F.5).
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::iod::{Entry, module_by_section};
///
/// let directory = module_by_section("F.3.2.2").expect("the Directory Information Module");
/// let Some(Entry::Attribute(records)) = directory
///     .entries
///     .iter()
///     .find(|e| matches!(e, Entry::Attribute(a) if a.tag == tags::DIRECTORY_RECORD_SEQUENCE))
/// else {
///     panic!("the Directory Record Sequence");
/// };
/// let Some(Entry::Select(keys)) = records.items.iter().find(|e| matches!(e, Entry::Select(_)))
/// else {
///     panic!("the Record Selection Keys");
/// };
/// assert_eq!(keys.by, tags::DIRECTORY_RECORD_TYPE);
/// assert_eq!(keys.case("PATIENT").map(|m| m.table), Some("F.5-1"));
/// ```
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Selection {
    /// The attribute whose value selects the macro, at the row's nesting level, e.g. Directory
    /// Record Type (0004,1430).
    pub by: Tag,
    /// Each value the standard gives a macro for, with that macro, in the standard's order.
    /// A value no case lists (a retired type of Directory Record, `"PRIVATE"`) selects none.
    pub cases: &'static [SelectionCase],
}

impl Selection {
    /// The macro the value `value` of [`by`](Self::by) selects, if any. `value` is compared
    /// exactly: strip the padding of a stored value first.
    #[must_use]
    pub fn case(&self, value: &str) -> Option<&'static Macro> {
        self.cases
            .iter()
            .find(|case| case.value == value)
            .map(|case| case.table)
    }
}

/// One case of a [`Selection`]: a value and the macro it selects, e.g. `"PATIENT"` and the
/// Patient Keys, Table F.5-1 (PS3.3 §F.5.1).
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SelectionCase {
    /// The value, as the standard writes it, e.g. `"PATIENT"`.
    pub value: &'static str,
    /// The macro: the table the value's section lists the attributes in, e.g. "Patient Keys",
    /// Table F.5-1.
    pub table: &'static Macro,
}

/// The inclusion of a macro in a module's or macro's table: a row "Include Table …" (PS3.3 §5.4).
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Inclusion {
    /// The macro included.
    pub table: &'static Macro,
    /// The condition the macro is included under, as the standard words it; `None` for an
    /// unconditional inclusion. The standard writes it in one of two places:
    /// - in the row's first cell, after the table reference: the words from `if` on, e.g. `"if
    ///   and only if Value Type (0040,A040) is CODE."` (PS3.3 Table C.17-5);
    /// - in the row's description: from the sentence that starts the condition (`"Required if
    ///   …"`, `"Include if …"`) to the end of its paragraph, with the paragraphs that complete it
    ///   (`"May be present otherwise."`), e.g. `"Required if Graphic Filled (0070,0024) equals
    ///   Y."` (PS3.3 Table C.10-5).
    ///
    /// The other text of a description, such as the Context Group a code sequence of the macro
    /// draws from, is no condition and is not kept.
    pub condition: Option<&'static str>,
}

/// An attribute of a module or macro (PS3.3 Annex C).
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attribute {
    /// The attribute's tag. A repeating-group attribute such as Overlay Data `(60xx,3000)` has
    /// the group's lowest tag, as the dictionary's constant for it does (PS3.5 §7.6); match an
    /// element's tag against it with [`Attribute::matches`], which takes in the other groups.
    pub tag: Tag,
    /// The attribute's type: whether it is required, and whether it may be empty.
    pub kind: AttributeType,
    /// For type 1C and 2C, the condition under which the attribute is required, as the standard
    /// words it in the attribute's description, e.g. `"Required if … is present."`, or in other
    /// words: `"Either one or both of … are required."`, `"Mutually exclusive with …"`, `"May be
    /// present if …"`. `None` for the other types, and for a conditional attribute whose
    /// condition the generator could not find (listed in `UNPARSED.md`; none in PS3.3 2026e).
    /// Without the clause of a [`TypeOverride`] in its sentence, if there is one.
    pub condition: Option<&'static str>,
    /// For a sequence, the rows that describe its items (the rows of the table with one more `>`
    /// than this one); empty otherwise.
    pub items: &'static [Entry],
    /// The Enumerated Values and Defined Terms this module's or macro's row gives the attribute
    /// (PS3.5 §6.3), in its description or in the section the description refers to; empty
    /// when it gives none, or none the generator could read (listed in `UNPARSED.md`).
    pub values: &'static [ValueSet],
}

impl Attribute {
    /// Whether `tag` is this attribute's: its own [`tag`](Attribute::tag), or, for a
    /// repeating-group attribute (its tag the lowest tag of a repeating-group entry of the
    /// dictionary, such as Overlay Data `(60xx,3000)`), a tag of any group of the range the
    /// dictionary matches that entry over ([`dictionary::get`]): the even groups `6000`
    /// to `601E` for the overlays (PS3.5 §7.6). A private tag never matches a repeating group
    /// (PS3.5 §7.8).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Tag;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::iod::module_by_section;
    ///
    /// let overlay_plane = module_by_section("C.9.2").expect("the Overlay Plane Module");
    /// let rows = overlay_plane.attribute(tags::OVERLAY_ROWS).expect("Overlay Rows");
    /// assert!(rows.matches(Tag::new(0x6002, 0x0010)));
    /// assert!(rows.matches(Tag::new(0x601E, 0x0010)));
    /// assert!(!rows.matches(Tag::new(0x6003, 0x0010)), "a private tag");
    /// assert!(!rows.matches(tags::ROWS));
    /// ```
    ///
    /// [`dictionary::get`]: crate::dictionary::get
    #[must_use]
    pub fn matches(&self, tag: Tag) -> bool {
        if tag == self.tag {
            return true;
        }
        if tag.is_private() {
            return false;
        }
        // The repeating entry `tag` is in must be the one the attribute's tag is the lowest tag
        // of: a tag such as (0028,0400) Transform Label is literal, though the zeroed digits of
        // the pattern (0028,04x0) too. The literal entries, most tags, end at the first lookup.
        crate::dictionary::get(tag).is_some_and(|found| {
            found.is_repeating()
                && found.tag == self.tag
                && crate::dictionary::get(self.tag).is_some_and(|own| std::ptr::eq(own, found))
        })
    }
}

/// A list of Enumerated Values or of Defined Terms of an attribute (PS3.5 §6.3), e.g. the
/// Enumerated Values `M`, `F`, `O` of Patient's Sex (0010,0040) in the Patient Module (PS3.3
/// Table C.7-1).
///
/// A list applies to the values of the attribute that [`position`](Self::position) says. The
/// terms are as the standard writes them: for an attribute of a numeric VR (US, SS, UL, SL, IS,
/// DS, …) a number, in decimal or in hexadecimal with a trailing `H` (`0001H`), for the others
/// the value itself. Retired Defined Terms are among the Defined Terms.
///
/// Lists that apply under a condition ("Enumerated Values if Segmentation Type (0062,0001) is
/// BINARY"), and lists with entries that are no value but a pattern ("CS000-CS999"), are not in
/// the tables; `UNPARSED.md` lists them.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValueSet {
    /// Whether the terms are the only values allowed, or ones implementers may add to.
    pub kind: ValueKind,
    /// The value, from 1, of a multi-valued attribute the list is for ("Enumerated Values for
    /// Value 1"); `None` when it is for every value.
    pub position: Option<u8>,
    /// The terms.
    pub terms: &'static [&'static str],
}

impl ValueSet {
    /// Whether the list applies to the value numbered `position`, from 1.
    #[must_use]
    pub fn applies_to(&self, position: usize) -> bool {
        self.position.is_none_or(|p| usize::from(p) == position)
    }
}

/// The kind of a [`ValueSet`] (PS3.5 §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueKind {
    /// Enumerated Values: the only values allowed; another value is invalid.
    Enumerated,
    /// Defined Terms: the standard's values, which implementers may extend; another value is
    /// not invalid.
    Defined,
}

impl fmt::Display for ValueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Enumerated => "Enumerated Values",
            Self::Defined => "Defined Terms",
        })
    }
}

/// The type of an attribute (PS3.5 §7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "PS3.5 §7.4 has the types 1, 1C, 2, 2C and 3"
)]
pub enum AttributeType {
    /// Type 1: required, with a value (PS3.5 §7.4.1).
    One,
    /// Type 1C: required with a value under a condition (PS3.5 §7.4.2).
    OneC,
    /// Type 2: required, possibly empty (PS3.5 §7.4.3).
    Two,
    /// Type 2C: required, possibly empty, under a condition (PS3.5 §7.4.4).
    TwoC,
    /// Type 3: optional (PS3.5 §7.4.5).
    Three,
}

impl AttributeType {
    /// The type as the standard writes it: `"1"`, `"1C"`, `"2"`, `"2C"`, `"3"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::One => "1",
            Self::OneC => "1C",
            Self::Two => "2",
            Self::TwoC => "2C",
            Self::Three => "3",
        }
    }

    /// Whether the type is conditional: 1C or 2C.
    #[must_use]
    pub const fn is_conditional(self) -> bool {
        matches!(self, Self::OneC | Self::TwoC)
    }
}

impl fmt::Display for AttributeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An attribute met by [`flatten`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FlatAttribute {
    /// The attribute.
    pub attribute: &'static Attribute,
    /// How many sequences it is nested in: 0 at the top level, 1 in the items of a top-level
    /// sequence, and so on.
    pub depth: usize,
    /// The macro whose table the attribute is in, `None` when it is in the table that was
    /// flattened.
    pub from: Option<&'static Macro>,
    /// The [`condition`](Inclusion::condition) of the innermost conditional inclusion on the
    /// attribute's path from the table that was flattened: of the macro it is in, or of one
    /// that includes it, or that holds the sequence whose items it is in. `None` when no
    /// inclusion on the path has a condition. The attribute is in the data set's model only
    /// when that condition, and those of the outer conditional inclusions, hold.
    pub inclusion_condition: Option<&'static str>,
}

/// Walks `entries` depth first, in the standard's order: each attribute, then the attributes
/// of its items, with each macro inclusion replaced by the macro's attributes.
///
/// A macro that includes itself, directly or through others (the content tree of a Structured
/// Report, PS3.3 §C.17.3), is expanded once on each path: the inclusion inside its own
/// expansion is skipped, so the walk ends.
///
/// The rows that stand for no single attribute yield nothing: an [`Entry::Any`] row, which
/// stands for attributes of a kind rather than named ones, and an [`Entry::Select`] row, whose
/// attributes depend on a value in the data set; walk [`Selection::cases`] for those. The walk
/// yields what it yields without those rows.
#[must_use]
pub fn flatten(entries: &'static [Entry]) -> Flatten {
    Flatten {
        stack: vec![Frame {
            entries,
            next: 0,
            depth: 0,
            from: None,
            included: false,
            condition: None,
        }],
    }
}

/// The iterator of [`flatten`].
#[derive(Debug, Clone)]
pub struct Flatten {
    stack: Vec<Frame>,
}

#[derive(Debug, Clone)]
struct Frame {
    entries: &'static [Entry],
    next: usize,
    depth: usize,
    /// The macro the entries are in, if any.
    from: Option<&'static Macro>,
    /// Whether the frame is the expansion of an inclusion of `from` (rather than the items of a
    /// sequence in it).
    included: bool,
    /// The condition of the innermost conditional inclusion on the path to the entries.
    condition: Option<&'static str>,
}

impl Iterator for Flatten {
    type Item = FlatAttribute;

    fn next(&mut self) -> Option<FlatAttribute> {
        loop {
            let frame = self.stack.last_mut()?;
            let Some(entry) = frame.entries.get(frame.next) else {
                self.stack.pop();
                continue;
            };
            frame.next += 1;
            let (depth, from, condition) = (frame.depth, frame.from, frame.condition);
            match entry {
                Entry::Attribute(attribute) => {
                    if !attribute.items.is_empty() {
                        self.stack.push(Frame {
                            entries: attribute.items,
                            next: 0,
                            depth: depth + 1,
                            from,
                            included: false,
                            condition,
                        });
                    }
                    return Some(FlatAttribute {
                        attribute,
                        depth,
                        from,
                        inclusion_condition: condition,
                    });
                }
                Entry::Include(inclusion) => {
                    let table = inclusion.table;
                    let recursive = self
                        .stack
                        .iter()
                        .any(|f| f.included && f.from.is_some_and(|m| m == table));
                    if !recursive {
                        self.stack.push(Frame {
                            entries: table.entries,
                            next: 0,
                            depth,
                            from: Some(table),
                            included: true,
                            condition: inclusion.condition.or(condition),
                        });
                    }
                }
                // Neither is one attribute: see `flatten`.
                Entry::Any(_) | Entry::Select(_) => {}
            }
        }
    }
}

/// Every IOD of the tables, in the order of PS3.3.
#[must_use]
pub fn iods() -> &'static [Iod] {
    &generated::IODS
}

/// The IOD that instances of the storage SOP Class `uid` conform to, per PS3.4 Table B.5-1
/// (Storage), Table GG.3-1 (Non-Patient Object Storage) and Table I.4-1 (Media Storage Directory
/// Storage). `None` for any other UID, retired SOP Classes included: the pinned edition no longer
/// defines their IODs. For a retired SOP Class that PS3.4 Table B.6-1 lists,
/// [`replacement_sop_class`] gives the SOP Class that replaced it.
///
/// `uid` is compared exactly: strip the padding of a stored value first.
#[must_use]
pub fn iod_for_sop_class(uid: &str) -> Option<&'static Iod> {
    let sop_classes = &generated::SOP_CLASSES;
    let index = sop_classes
        .binary_search_by(|(value, _)| (*value).cmp(uid))
        .ok()?;
    let (_, iod) = sop_classes.get(index)?;
    generated::IODS.get(usize::from(*iod))
}

/// The UID of the SOP Class that replaces the retired storage SOP Class `uid`, per PS3.4 §B.6
/// (Table B.6-1): the SOP Class of Table B.5-1 of the same name. `None` for any other UID,
/// retired SOP Classes that Table B.6-1 does not list (Hardcopy Color Image Storage) or whose
/// name no class of Table B.5-1 has (X-Ray Angiographic Bi-plane Image Storage) included.
///
/// [`iod_for_sop_class`] of the result gives the IOD of the replacing class. That IOD postdates
/// instances of the retired class, which PS3.4 §B.6 still permits; validating them against it is
/// a best-effort check, never the IOD they conform to.
///
/// `uid` is compared exactly: strip the padding of a stored value first.
///
/// ```
/// use dcmkit::dictionary::uids;
/// use dcmkit::iod::{iod_for_sop_class, replacement_sop_class};
///
/// let retired = uids::ULTRASOUND_IMAGE_STORAGE_RETIRED;
/// assert!(iod_for_sop_class(retired).is_none());
/// let replacement = replacement_sop_class(retired);
/// assert_eq!(replacement, Some(uids::ULTRASOUND_IMAGE_STORAGE));
/// let iod = replacement.and_then(iod_for_sop_class).expect("an IOD");
/// assert_eq!(iod.name, "Ultrasound Image IOD");
///
/// assert_eq!(replacement_sop_class(uids::CT_IMAGE_STORAGE), None);
/// ```
#[must_use]
pub fn replacement_sop_class(uid: &str) -> Option<&'static str> {
    let retired = &generated::RETIRED_SOP_CLASSES;
    let index = retired
        .binary_search_by(|(value, _)| (*value).cmp(uid))
        .ok()?;
    retired.get(index).map(|(_, replacement)| *replacement)
}

/// The module whose PS3.3 section is `section`, e.g. `"C.7.1.1"` for the Patient Module, if an
/// IOD uses it.
#[must_use]
pub fn module_by_section(section: &str) -> Option<&'static Module> {
    let modules = &generated::MODULES;
    let index = modules
        .binary_search_by(|module| module.section.cmp(section))
        .ok()?;
    modules.get(index).copied()
}

#[cfg(test)]
mod tests {
    use super::generated::{IODS, MODULES, RETIRED_SOP_CLASSES, SOP_CLASSES};

    /// The lookups search the generated indexes by bisection: they must be sorted, without
    /// duplicates, and point at existing IODs.
    #[test]
    fn the_generated_indexes_are_sorted_and_in_range() {
        assert!(SOP_CLASSES.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(
            SOP_CLASSES
                .iter()
                .all(|(_, iod)| usize::from(*iod) < IODS.len())
        );
        assert!(MODULES.windows(2).all(|w| w[0].section < w[1].section));
        assert!(RETIRED_SOP_CLASSES.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
