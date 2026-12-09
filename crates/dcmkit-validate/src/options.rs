//! What a validation may take: bounds on the report, and a private dictionary.

use std::fmt;

use dcmkit_dictionary::PrivateDictionary;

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
///
/// With a [private dictionary](Self::with_private_dictionary), the VR and VM of private data
/// elements are checked as well. The options borrow it, so they stay `Copy`; for that they are
/// not `PartialEq` (a dictionary has no equality), and their `Debug` output tells only whether a
/// dictionary is set.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct ValidateOptions<'a> {
    /// How many findings a report holds at most. When one more is found, the report ends with a
    /// [`Rule::Truncated`](crate::Rule::Truncated) finding instead, and the validation stops:
    /// a data set crafted to breach a rule in every one of many items cannot make the report
    /// take memory without bound. The findings kept are the first found; a finding that replaces
    /// a weaker one about the same attribute does not count again. Default: 10 000.
    pub max_findings: usize,
    /// The dictionary of private data elements to check their VR and VM against (REQ-VAL-0004;
    /// PS3.5 §7.8.1), or `None` (the default) to leave private elements unchecked. Each private
    /// element is resolved through the Private Creator of its block, in the same data set or
    /// item.
    pub private_dictionary: Option<&'a dyn PrivateDictionary>,
}

impl<'a> ValidateOptions<'a> {
    /// The default options.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_findings: 10_000,
            private_dictionary: None,
        }
    }

    /// The options with [`max_findings`](Self::max_findings) set to `max_findings`.
    #[must_use]
    pub const fn with_max_findings(mut self, max_findings: usize) -> Self {
        self.max_findings = max_findings;
        self
    }

    /// The options with [`private_dictionary`](Self::private_dictionary) set to `dictionary`:
    /// private data elements are then checked for VR and VM (rules V0201 to V0204) as standard
    /// ones are, against the entry `dictionary` has for their creator, group and offset. An
    /// element whose creator is absent or unreadable, or which the dictionary does not know, is
    /// not checked; nor is the part (VR or VM) an entry leaves empty.
    #[must_use]
    pub const fn with_private_dictionary(mut self, dictionary: &'a dyn PrivateDictionary) -> Self {
        self.private_dictionary = Some(dictionary);
        self
    }
}

impl fmt::Debug for ValidateOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidateOptions")
            .field("max_findings", &self.max_findings)
            .field("private_dictionary", &self.private_dictionary.is_some())
            .finish()
    }
}

impl Default for ValidateOptions<'_> {
    fn default() -> Self {
        Self::new()
    }
}
