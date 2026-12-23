//! The result of validating a data set.

use crate::iod::Iod;

use crate::validate::finding::{Finding, Severity};
use crate::validate::json;

/// What validating a data set found: the IOD it was validated against, and the findings in the
/// order they were found: of [`validate_file`](crate::validate::validate_file), first those about the File
/// Meta Information ([`Rule::SopClassMismatch`](crate::validate::Rule::SopClassMismatch),
/// [`Rule::NoPart10Header`](crate::validate::Rule::NoPart10Header),
/// [`Rule::FileMetaNotExplicitVrLittleEndian`](crate::validate::Rule::FileMetaNotExplicitVrLittleEndian),
/// [`Rule::FileMetaGroupLengthMismatch`](crate::validate::Rule::FileMetaGroupLengthMismatch),
/// [`Rule::FileMetaVersion`](crate::validate::Rule::FileMetaVersion), the presence of its elements in the
/// order of PS3.10 Table 7.1-1, then their VRs and VMs and the formats of their values, each in
/// the order of its elements); then those about the SOP Class, then the presence findings in the
/// order of the IOD's module table and of each module's attribute table, then the VR and VM
/// findings in the order of the data set, each item where its sequence is. A presence finding
/// that a stricter one about the same attribute replaced keeps its place: the stricter finding
/// takes the slot of the first. When the report was cut short
/// ([`ValidateOptions::max_findings`](crate::validate::ValidateOptions::max_findings)), its last finding is
/// a [`Rule::Truncated`](crate::validate::Rule::Truncated) one.
///
/// An empty `findings` means the checks made found nothing; it does not certify the data set,
/// which the checks of later versions may find more in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    /// The IOD the data set was validated against; `None` when its SOP Class names none, and
    /// the findings say why.
    pub iod: Option<&'static Iod>,
    /// What was found.
    pub findings: Vec<Finding>,
}

impl Report {
    /// The report of validating against `iod`, with `findings`.
    #[must_use]
    pub(in crate::validate) const fn new(
        iod: Option<&'static Iod>,
        findings: Vec<Finding>,
    ) -> Self {
        Self { iod, findings }
    }

    /// The severity of the most serious finding, `None` without findings.
    #[must_use]
    pub fn max_severity(&self) -> Option<Severity> {
        self.findings.iter().map(|finding| finding.severity).max()
    }

    /// Whether a finding is an [error](Severity::Error).
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.max_severity() == Some(Severity::Error)
    }

    /// The report as a JSON object (RFC 8259):
    ///
    /// ```json
    /// {"iod":{"name":"CT Image IOD","section":"A.3"},
    ///  "findings":[{"rule":"V0103","severity":"error","part":"dataset","path":"(0010,0010)",
    ///               "pathSteps":[{"tag":"00100010"}],
    ///               "message":"…","clause":"PS3.5 §7.4.3",
    ///               "module":{"name":"Patient Module","section":"C.7.1.1"}}]}
    /// ```
    ///
    /// `iod` and `module` are `null` where there is none. `part` is the [`Part`] the finding is
    /// in, on every finding: `"dataset"` for the data set, `"meta"` for the File Meta
    /// Information. `path` is the [`TagPath`]'s text, relative to the part, empty for the part as
    /// a whole; `pathSteps` the same steps, each with its tag as the DICOM JSON Model writes one
    /// (PS3.18 §F.2.1.1) and, on a step into a sequence item, `item`, the item's index from zero.
    ///
    /// [`Part`]: crate::validate::Part
    /// [`TagPath`]: crate::validate::TagPath
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        json::report(&mut out, self);
        out
    }
}
