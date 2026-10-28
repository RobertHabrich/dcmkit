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
    /// on. Independent of `allow_raw`, which is a choice of input format. A
    /// [recovering read](crate::read_file_recovering) reports each such departure as a
    /// [`Diagnostic`](crate::Diagnostic) instead, and reads on.
    pub strict: bool,
    /// Bounds on the resources hostile input can claim.
    pub limits: Limits,
}

impl ReadOptions {
    /// The defaults, usable in a `const` context: Part-10 input only, read leniently.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            allow_raw: false,
            strict: false,
            limits: Limits::new(),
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

    /// These options with `limits` bounding what reading may claim.
    #[must_use]
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
}

/// Bounds on the resources reading may claim, so that hostile input fails with a typed error
/// instead of exhausting memory (REQ-PARSE-0006, REQ-PARSE-0016).
///
/// The input itself bounds most of what reading allocates: values borrow from it, and every
/// length is checked against what remains of it. The exceptions are bounded here, and by
/// [`TokenReader::MAX_DEPTH`](crate::TokenReader::MAX_DEPTH) for the nesting of sequences.
///
/// # Examples
/// ```
/// use dicom_parser::{Limits, ReadOptions};
///
/// // A service that accepts large deflated multi-frame images.
/// let limits = Limits::new().with_max_inflated_len(2 * 1024 * 1024 * 1024);
/// let options = ReadOptions::new().with_limits(limits);
/// assert_eq!(Limits::default().max_inflated_len, Limits::DEFAULT_MAX_INFLATED_LEN);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes the data set of a Deflated Explicit VR Little Endian file may inflate to
    /// (PS3.5 Annex A.5). `deflate` reaches ratios beyond 1000:1, so without a bound a few
    /// kilobytes could claim gigabytes; past it, reading fails with
    /// [`DecodeError::InflatedSizeExceeded`](dicom_encoding::DecodeError::InflatedSizeExceeded).
    /// Default: [`Limits::DEFAULT_MAX_INFLATED_LEN`].
    pub max_inflated_len: usize,
}

impl Limits {
    /// The default [`max_inflated_len`](Limits::max_inflated_len): 256 MiB. Deflate is used for
    /// structured reports, RT objects and small images, far below it; raise it for large
    /// deflated multi-frame images.
    pub const DEFAULT_MAX_INFLATED_LEN: usize = 256 * 1024 * 1024;

    /// The defaults, usable in a `const` context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_inflated_len: Self::DEFAULT_MAX_INFLATED_LEN,
        }
    }

    /// These limits with `max_inflated_len` bytes as the most a deflated data set may inflate to.
    #[must_use]
    pub const fn with_max_inflated_len(mut self, max_inflated_len: usize) -> Self {
        self.max_inflated_len = max_inflated_len;
        self
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}
