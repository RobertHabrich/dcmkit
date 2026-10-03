//! How a file is read.

/// How [`read_file_with`](crate::read_file_with) reads its input.
///
/// # Examples
/// ```
/// use dicom_parser::ReadOptions;
///
/// let options = ReadOptions::new().with_allow_raw(true).with_strict(true);
/// assert!(options.allow_raw && options.strict);
/// let default = ReadOptions::default();
/// assert!(!default.allow_raw && !default.strict, "Part-10 only, lenient");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ReadOptions {
    /// Whether input without the 128-byte File Preamble and `DICM` magic is read as a bare data
    /// set, its encoding inferred from its first elements (see
    /// [`Origin::Raw`](dicom_object::Origin::Raw)). Off by default: such input is then
    /// [`ParseError::MissingMagic`](crate::ParseError::MissingMagic) (or
    /// [`ParseError::Truncated`](crate::ParseError::Truncated), if shorter than the preamble and
    /// magic).
    pub allow_raw: bool,
    /// Whether a departure from the encoding rules that reading can work around, such as an odd
    /// value length, fails the read with
    /// [`ParseError::NonConformant`](crate::ParseError::NonConformant). Off by default: it is
    /// recorded in [`DicomFile::warnings`](dicom_object::DicomFile::warnings) and reading goes
    /// on. Independent of `allow_raw`, which is a choice of input format.
    pub strict: bool,
}

impl ReadOptions {
    /// The defaults, usable in a `const` context: Part-10 input only, read leniently.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            allow_raw: false,
            strict: false,
        }
    }

    /// These options with bare data sets accepted or not, as `allow_raw` says.
    #[must_use]
    pub const fn with_allow_raw(mut self, allow_raw: bool) -> Self {
        self.allow_raw = allow_raw;
        self
    }

    /// These options failing on departures from the encoding rules or not, as `strict` says.
    #[must_use]
    pub const fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }
}
