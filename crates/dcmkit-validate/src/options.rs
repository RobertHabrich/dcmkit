//! What a validation may take: bounds on the report.

/// Options of a validation, for [`validate_with`](crate::validate_with) and
/// [`validate_against_with`](crate::validate_against_with).
///
/// # Examples
/// ```
/// use dcmkit_validate::ValidateOptions;
///
/// let options = ValidateOptions::new().with_max_findings(100);
/// assert_eq!(options.max_findings, 100);
/// assert_eq!(ValidateOptions::default().max_findings, 10_000);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidateOptions {
    /// How many findings a report holds at most. When one more is found, the report ends with a
    /// [`Rule::Truncated`](crate::Rule::Truncated) finding instead, and the validation stops:
    /// a data set crafted to breach a rule in every one of many items cannot make the report
    /// take memory without bound. The findings kept are the first found; a finding that replaces
    /// a weaker one about the same attribute does not count again. Default: 10 000.
    pub max_findings: usize,
}

impl ValidateOptions {
    /// The default options.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_findings: 10_000,
        }
    }

    /// The options with [`max_findings`](Self::max_findings) set to `max_findings`.
    #[must_use]
    pub const fn with_max_findings(mut self, max_findings: usize) -> Self {
        self.max_findings = max_findings;
        self
    }
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self::new()
    }
}
