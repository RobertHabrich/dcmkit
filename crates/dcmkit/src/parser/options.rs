//! How a file is read.

use crate::core::Tag;
use crate::encoding::TransferSyntax;

/// How [`read_file_with`](crate::parser::read_file_with) and the other read functions read their
/// input.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::parser::ReadOptions;
///
/// let options = ReadOptions::new().with_allow_raw(true).with_strict(true);
/// assert!(options.allow_raw && options.strict);
/// let default = ReadOptions::default();
/// assert!(!default.allow_raw && !default.strict, "Part-10 only, lenient");
///
/// // For indexing: metadata only, whatever the size of the file.
/// let index = ReadOptions::new()
///     .with_defer_values_above(4096)
///     .with_stop_before(tags::PIXEL_DATA);
/// assert_eq!(index.defer_values_above, Some(4096));
/// assert_eq!(index.stop_before, Some(tags::PIXEL_DATA));
/// assert_eq!((default.defer_values_above, default.stop_before), (None, None), "read everything");
///
/// // For a file whose File Meta Information lacks its Transfer Syntax UID (0002,0010).
/// let implicit = TransferSyntax::ImplicitVrLittleEndian;
/// let options = ReadOptions::new().with_transfer_syntax(implicit);
/// assert_eq!(options.transfer_syntax, Some(implicit));
/// assert_eq!(default.transfer_syntax, None, "named by the file, or refused");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ReadOptions {
    /// Whether input without the 128-byte File Preamble and `DICM` magic is read as a bare data
    /// set, its encoding inferred from its first elements (see
    /// [`Origin::Raw`](crate::object::Origin::Raw)). Off by default: such input is then
    /// [`ParseError::MissingMagic`](crate::parser::ParseError::MissingMagic) (or
    /// [`ParseError::Truncated`](crate::parser::ParseError::Truncated), if shorter than the
    /// preamble and magic). [`edit_file`](crate::parser::edit_file) recognizes its input so too,
    /// and edits such a bare data set (see
    /// [`EditOptions::transfer_syntax`](crate::parser::EditOptions::transfer_syntax)).
    pub allow_raw: bool,
    /// Whether a departure from the encoding rules that reading can work around, such as an odd
    /// value length, fails the read with
    /// [`ParseError::NonConformant`](crate::parser::ParseError::NonConformant). Off by default: it
    /// is recorded in [`DicomFile::warnings`](crate::object::DicomFile::warnings) and reading goes
    /// on. Independent of `allow_raw`, which is a choice of input format. A [recovering
    /// read](crate::parser::read_file_recovering) reports each such departure as a
    /// [`Diagnostic`](crate::parser::Diagnostic) instead, and reads on.
    pub strict: bool,
    /// Bounds on the resources hostile input can claim.
    pub limits: Limits,
    /// Values longer than this many bytes (strictly) are not read: each is
    /// [`Value::Deferred`](crate::object::Value::Deferred), the offset and length of its bytes in
    /// the input, for [`DataElement::load`](crate::object::DataElement::load) to read on demand.
    /// Default: `None`, every value is read.
    ///
    /// This holds for the main data set, at any depth inside its sequences, whose elements are
    /// always walked: a sequence is never deferred. A threshold also defers all of encapsulated
    /// Pixel Data, its Basic Offset Table and every fragment whatever the size, as
    /// [`Value::DeferredEncapsulated`](crate::object::Value::DeferredEncapsulated). The File Meta
    /// Information is always read, and so is Specific Character Set (0008,0005), at any depth,
    /// since the data set's text and its items depend on it. So are the attributes that select US or
    /// SS under Implicit VR (REQ-PARSE-0019), whatever the transfer syntax and at any depth, where
    /// their value has at most 64 bytes: Pixel Representation (0028,0103), Bits Stored (0028,0101),
    /// and Rescale Intercept, Slope and Type (0028,1052) to (0028,1054).
    ///
    /// Headers are decoded either way, so errors, warnings and diagnostics stay what they are
    /// without a threshold, and a length beyond the end of the input fails as it does in an eager
    /// read. An offset table that is not a whole number of entries is still a
    /// [`ParseError::InvalidOffsetTable`](crate::parser::ParseError::InvalidOffsetTable), from its
    /// length alone, and is recorded as empty, as an eager read takes it.
    ///
    /// A deflated data set (PS3.5 Annex A.5) has no byte offsets in the source, so it is inflated
    /// and its values read whatever the threshold, as far as
    /// [`Limits::max_inflated_len`] allows: no value of it is ever deferred.
    ///
    /// From a slice this gives values whose offsets index into the slice, and which load through a
    /// [`std::io::Cursor`]; the point of it is [`read_file_from`](crate::parser::read_file_from),
    /// where the bytes are skipped rather than read.
    pub defer_values_above: Option<u32>,
    /// Reading the main data set ends before its first top-level element whose tag is at least
    /// this one; a Pixel Data (7FE0,0010) nested in an item does not end it. Default: `None`, the
    /// input is read to its end.
    ///
    /// Only the tag of that element is looked at, so nothing about it or what follows it can fail:
    /// a recovering read reports no defect past the stop, and
    /// [`stopped_at`](crate::parser::RecoveredFile::stopped_at) stays `None`, since a stop asked
    /// for is no defect. With fewer than four bytes left there is no tag to look at, and reading
    /// carries on as it would without this option. The File Meta Information is never stopped; the
    /// inflated stream of a deflated data set is. With this option set, what follows a deflated
    /// data set's `deflate` stream is not checked against PS3.5 Annex A.5 either, whether or not
    /// the stop is reached: no [`WarningKind::MissingDeflatePad`] or
    /// [`WarningKind::DataAfterDeflateStream`] is reported.
    ///
    /// [`WarningKind::MissingDeflatePad`]: crate::encoding::WarningKind::MissingDeflatePad
    /// [`WarningKind::DataAfterDeflateStream`]: crate::encoding::WarningKind::DataAfterDeflateStream
    ///
    /// Under Implicit VR, what is not read cannot select US or SS either: before Pixel
    /// Representation (0028,0103), every element the dictionary gives as `US or SS` reads as US,
    /// but for the few that something else selects.
    ///
    /// The encoding of a bare data set ([`allow_raw`](Self::allow_raw)) is inferred first, from
    /// its first elements whatever this tag is, so a defect within them can still make it
    /// [`ParseError::UnrecognizedEncoding`](crate::parser::ParseError::UnrecognizedEncoding), even
    /// in the element this stops before. Past those elements the above holds for it too.
    ///
    /// A data set the read stopped in is marked so, this tag being its
    /// [`Dataset::unread_from`](crate::object::Dataset::unread_from). The mark is lower where that
    /// would say too much:
    /// - the lowest tag there is, (0000,0000), where the elements read are not in ascending order,
    ///   as the rest may then have any;
    /// - the tag after the last element read, where the tag the read stopped at is hardly an
    ///   element's: a stray item or delimiter of group FFFE, or any but a tag the data dictionary
    ///   names one by one or as one of a repeating group (an overlay's, PS3.5 §7.6), a Group Length
    ///   where the group before has its own, a Private Creator, or a private element whose creator
    ///   was read (PS3.5 §7.8.1). In a damaged input, bytes that are no tag can compare as past
    ///   this one, with elements before it still to come.
    ///
    /// One read to its end, no element being at or past this tag, has no mark. The writer refuses
    /// a marked data set with [`WriteError::PartlyRead`](crate::parser::WriteError::PartlyRead),
    /// with [`WriteOptions::pass_through`](crate::parser::WriteOptions::pass_through) too:
    /// `file.clear_unread()` first has the shortened data set written.
    /// [`Dataset::load_deferred`](crate::object::Dataset::load_deferred) cannot restore what was
    /// never read.
    pub stop_before: Option<Tag>,
    /// The transfer syntax of the data set of a Part-10 file whose File Meta Information names
    /// none: it has no Transfer Syntax UID (0002,0010), which it must have (PS3.10 §7.1,
    /// Table 7.1-1), or one whose value is empty once its padding is removed. Default: `None`,
    /// such a file is
    /// [`ParseError::UnsupportedTransferSyntax`](crate::parser::ParseError::UnsupportedTransferSyntax).
    ///
    /// It is ignored for a file whose File Meta Information names a transfer syntax, supported or
    /// not, and for a bare data set ([`allow_raw`](Self::allow_raw)), whose encoding is inferred.
    /// The File Meta Information is kept as read: no Transfer Syntax UID is added to it, so
    /// [`FileMeta::transfer_syntax`](crate::object::FileMeta::transfer_syntax) stays `None`.
    /// [`EditOptions::transfer_syntax`](crate::parser::EditOptions::transfer_syntax) is the edit's
    /// own.
    pub transfer_syntax: Option<TransferSyntax>,
}

impl ReadOptions {
    /// The defaults, usable in a `const` context: Part-10 input only, read leniently.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            allow_raw: false,
            strict: false,
            limits: Limits::new(),
            defer_values_above: None,
            stop_before: None,
            transfer_syntax: None,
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

    /// These options leaving values longer than `length` bytes unread: see
    /// [`defer_values_above`](Self::defer_values_above).
    #[must_use]
    pub const fn with_defer_values_above(mut self, length: u32) -> Self {
        self.defer_values_above = Some(length);
        self
    }

    /// These options ending the main data set before the first top-level element whose tag is at
    /// least `tag`: see [`stop_before`](Self::stop_before).
    #[must_use]
    pub const fn with_stop_before(mut self, tag: Tag) -> Self {
        self.stop_before = Some(tag);
        self
    }

    /// These options taking the data set of a Part-10 file whose File Meta Information names no
    /// transfer syntax to be in `transfer_syntax`: see
    /// [`transfer_syntax`](Self::transfer_syntax).
    #[must_use]
    pub const fn with_transfer_syntax(mut self, transfer_syntax: TransferSyntax) -> Self {
        self.transfer_syntax = Some(transfer_syntax);
        self
    }
}

/// Bounds on the resources reading may claim, so that hostile input fails with a typed error
/// instead of exhausting memory (REQ-PARSE-0006, REQ-PARSE-0016).
///
/// The input itself bounds most of what reading allocates: values borrow from it, and every
/// length is checked against what remains of it. The exceptions are bounded here, and by
/// [`TokenReader::MAX_DEPTH`](crate::parser::TokenReader::MAX_DEPTH) for the nesting of sequences.
///
/// # Examples
/// ```
/// use dcmkit::parser::{Limits, ReadOptions};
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
    /// [`DecodeError::InflatedSizeExceeded`](crate::encoding::DecodeError::InflatedSizeExceeded).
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
