//! What a validation may take: bounds on the report, a private dictionary, and the transfer
//! syntax the data set was encoded in.

use std::fmt;

use crate::core::Tag;
use crate::dictionary::PrivateDictionary;
use crate::encoding::TransferSyntax;

/// Options of a validation, for [`validate_with`](crate::validate::validate_with) and
/// [`validate_against_with`](crate::validate::validate_against_with).
///
/// # Examples
/// ```
/// use dcmkit::validate::ValidateOptions;
///
/// let options = ValidateOptions::new().with_max_findings(100);
/// assert_eq!(options.max_findings, 100);
/// assert_eq!(ValidateOptions::default().max_findings, 10_000);
/// ```
///
/// With a [private dictionary](Self::with_private_dictionary), or the description of its private
/// data elements a data set carries
/// ([`in_band_private_dictionary`](Self::in_band_private_dictionary), on by default), the VR and
/// VM of private data elements are checked as well. The options borrow the dictionary, so they
/// stay `Copy`; for that they are not `PartialEq` (a dictionary has no equality), and their
/// `Debug` output tells only whether a dictionary is set.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct ValidateOptions<'a> {
    /// How many findings a report holds at most. When one more is found, the report ends with a
    /// [`Rule::Truncated`](crate::validate::Rule::Truncated) finding instead, and the validation
    /// stops: a data set crafted to breach a rule in every one of many items cannot make the report
    /// take memory without bound. The findings kept are the first found; a finding that replaces a
    /// weaker one about the same attribute does not count again. Default: 10 000.
    pub max_findings: usize,
    /// The dictionary of private data elements to check their VR and VM against (REQ-VAL-0004;
    /// PS3.5 §7.8.1), or `None` (the default) to leave private elements unchecked. Each private
    /// element is resolved through the Private Creator of its block, in the same data set or
    /// item. A mismatch against its entries is a
    /// [`Rule::PrivateDictionaryMismatch`](crate::validate::Rule::PrivateDictionaryMismatch), a
    /// warning: the dictionary is no part of the standard.
    pub private_dictionary: Option<&'a dyn PrivateDictionary>,
    /// Whether to check private data elements also against the description the data set gives
    /// of them, its Private Data Element Characteristics Sequence (0008,0300) (PS3.3
    /// §C.12.1.1.7), read as a [`object::InBandPrivateDictionary`]. Default: `true`.
    ///
    /// The [private dictionary](Self::private_dictionary) given wins: a private element is
    /// looked up there first, and in the data set's description only if it has no entry for it,
    /// a whole entry coming from one of the two. The definitions are read from the top-level
    /// (0008,0300), where the SOP Common Module puts it, and apply to private elements at any
    /// depth. A definition the standard does not allow is reported as
    /// [`Rule::UnusablePrivateDefinition`](crate::validate::Rule::UnusablePrivateDefinition) and
    /// not used. The number of items of a private sequence is checked against the Private Data
    /// Element Number of Items (0008,030B) of its definition here, as
    /// [`Rule::ItemCountMismatch`](crate::validate::Rule::ItemCountMismatch); with this off, not at
    /// all. A Private Data Element Number of Items in a definition of a VR other than SQ is
    /// reported whatever this says, by the presence checks of the SOP Common Module, as
    /// [`Rule::PresentConditionFalse`](crate::validate::Rule::PresentConditionFalse) (PS3.3 Table
    /// C.12-1).
    ///
    /// [`object::InBandPrivateDictionary`]: crate::object::InBandPrivateDictionary
    pub in_band_private_dictionary: bool,
    /// The transfer syntax the data set was encoded in, or `None` (the default) when it is not
    /// known.
    ///
    /// It says which Photometric Interpretations (0028,0004) the data set may have
    /// ([`Rule::PhotometricNotForTransferSyntax`](crate::validate::Rule::PhotometricNotForTransferSyntax),
    /// [`Rule::PhotometricNotForUltrasound`](crate::validate::Rule::PhotometricNotForUltrasound)): with
    /// `None`, only native Pixel Data that the data set and its items hold is checked for that, by the
    /// first rule.
    ///
    /// And it says whether the VRs are the encoder's: under Implicit VR (PS3.5 §7.1.3) the
    /// parser can give a private data element no VR but UN, which so says nothing of what the
    /// encoder wrote; under Explicit VR (PS3.5 §7.1.2) UN was written. A private element encoded
    /// as UN whose [private dictionary](Self::private_dictionary) entry gives VRs is reported as
    /// [`Rule::KnownTagAsUn`](crate::validate::Rule::KnownTagAsUn) only when this is an explicit-VR
    /// syntax, and not otherwise; nor in the items of a sequence encoded as UN and every item
    /// nested in them, which remain in Implicit VR whatever the transfer syntax (PS3.5 §6.2.2).
    /// Its values are counted either way. So, only under an explicit-VR syntax, and outside such
    /// items, is a VR the standard selects by another attribute checked
    /// ([`Rule::VrNotSelected`](crate::validate::Rule::VrNotSelected)): under Implicit VR the
    /// parser gives every standard element one VR of its dictionary entry, whatever the encoder
    /// meant. [`validate_file_with`](crate::validate::validate_file_with) takes it from the
    /// Transfer Syntax UID (0002,0010) of the File Meta Information when it is `None` here.
    pub transfer_syntax: Option<TransferSyntax>,
    /// The tag the reading of the data set stopped before, for a data set that does not say so
    /// itself, or `None` (the default).
    ///
    /// The parser marks a data set it read in part, and validation goes by the mark
    /// ([`Dataset::unread_from`](crate::object::Dataset::unread_from)): this is for one without it,
    /// such as a header built from what another library read. Where there are both, the lower tag
    /// counts.
    ///
    /// The reading is taken to have stopped as `ReadOptions::stop_before` of `dcmkit::parser` has
    /// it: at the first top-level element whose tag is this tag or greater, the sequences read
    /// before it whole. So an attribute at the top level of the data
    /// set at or after this tag is unread, not absent: absent there, it is not reported as absent
    /// whatever its type (no [`Rule::TypeOneAbsent`](crate::validate::Rule::TypeOneAbsent) or
    /// [`Rule::TypeTwoAbsent`](crate::validate::Rule::TypeTwoAbsent)), and a condition that tests
    /// it is not known: an absent attribute or module whose condition it is, is reported as
    /// [`Rule::UnverifiedCondition`](crate::validate::Rule::UnverifiedCondition) or
    /// [`Rule::UnverifiedModuleCondition`](crate::validate::Rule::UnverifiedModuleCondition). Nor
    /// is a Conditional or User Option module that may hold such an attribute of its own known to
    /// be absent, nor does an attribute that would select a VR
    /// ([`Rule::VrNotSelected`](crate::validate::Rule::VrNotSelected)), such as Pixel
    /// Representation (0028,0103) or Float Pixel Data (7FE0,0008), select one where it may be so
    /// unread, by its value or by its absence. A Photometric Interpretation (0028,0004) that was read is
    /// still checked against the [transfer syntax](Self::transfer_syntax), Pixel Data at or after
    /// this tag being unread, not absent. An element the data set does hold at or after this
    /// tag is checked as any other. A header read, up to Pixel Data (7FE0,0010), is
    /// `with_stopped_before(tags::PIXEL_DATA)`.
    pub stopped_before: Option<Tag>,
}

impl<'a> ValidateOptions<'a> {
    /// The default options.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_findings: 10_000,
            private_dictionary: None,
            in_band_private_dictionary: true,
            transfer_syntax: None,
            stopped_before: None,
        }
    }

    /// The options with [`max_findings`](Self::max_findings) set to `max_findings`.
    #[must_use]
    pub const fn with_max_findings(mut self, max_findings: usize) -> Self {
        self.max_findings = max_findings;
        self
    }

    /// The options with [`private_dictionary`](Self::private_dictionary) set to `dictionary`:
    /// private data elements are then checked for VR and VM as standard ones are, against the
    /// entry `dictionary` has for their creator, group and offset. A VR or VM mismatch, and a
    /// value encoded as UN that is no whole number of values of the entry's VR, is reported as
    /// [`Rule::PrivateDictionaryMismatch`](crate::validate::Rule::PrivateDictionaryMismatch)
    /// (V0209), a warning, not as the error V0201 to V0203 would be: the dictionary is a third
    /// party's description, no part of the standard (PS3.5 §7.8.1). A binary value of the encoded
    /// VR that is no whole number of values stays
    /// [`Rule::LengthNotMultiple`](crate::validate::Rule::LengthNotMultiple). An element whose
    /// creator is absent or unreadable, or which the dictionary does not know, is not checked; nor
    /// is the part (VR or VM) an entry leaves empty. An element encoded as UN is reported as
    /// [`Rule::KnownTagAsUn`](crate::validate::Rule::KnownTagAsUn) only when the [transfer
    /// syntax](Self::transfer_syntax) is known to be explicit VR, and not otherwise: under Implicit
    /// VR every private element reads as UN. Its values are counted by the entry's VR either way
    /// (PS3.5 §6.2.2).
    #[must_use]
    pub const fn with_private_dictionary(mut self, dictionary: &'a dyn PrivateDictionary) -> Self {
        self.private_dictionary = Some(dictionary);
        self
    }

    /// The options with [`in_band_private_dictionary`](Self::in_band_private_dictionary) set to
    /// `read`: whether the data set's own Private Data Element Characteristics Sequence
    /// (0008,0300) describes its private data elements where the [private
    /// dictionary](Self::private_dictionary) does not.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::validate::ValidateOptions;
    ///
    /// assert!(ValidateOptions::default().in_band_private_dictionary);
    /// let options = ValidateOptions::new().with_in_band_private_dictionary(false);
    /// assert!(!options.in_band_private_dictionary);
    /// ```
    #[must_use]
    pub const fn with_in_band_private_dictionary(mut self, read: bool) -> Self {
        self.in_band_private_dictionary = read;
        self
    }

    /// The options with [`transfer_syntax`](Self::transfer_syntax) set to `transfer_syntax`, the
    /// one the data set was encoded in. For
    /// [`validate_file_with`](crate::validate::validate_file_with), it wins over the Transfer
    /// Syntax UID (0002,0010) of the File Meta Information.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::encoding::TransferSyntax;
    /// use dcmkit::validate::ValidateOptions;
    ///
    /// let options =
    ///     ValidateOptions::new().with_transfer_syntax(TransferSyntax::ExplicitVrLittleEndian);
    /// assert_eq!(options.transfer_syntax, Some(TransferSyntax::ExplicitVrLittleEndian));
    /// assert_eq!(ValidateOptions::default().transfer_syntax, None);
    /// ```
    #[must_use]
    pub const fn with_transfer_syntax(mut self, transfer_syntax: TransferSyntax) -> Self {
        self.transfer_syntax = Some(transfer_syntax);
        self
    }

    /// The options with [`stopped_before`](Self::stopped_before) set to `tag`: the data set was
    /// read up to `tag`, and its top-level attributes at or after `tag` are unread rather than
    /// absent. A data set `dcmkit::parser` read so has a mark that says it, and needs no option.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::{tags, uids};
    /// use dcmkit::object::DatasetBuilder;
    /// use dcmkit::validate::{ValidateOptions, validate_with};
    ///
    /// // The header of a CT image, read by other means, up to Pixel Data (7FE0,0010).
    /// let header = DatasetBuilder::new()
    ///     .sop_class_uid(uids::CT_IMAGE_STORAGE)
    ///     .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
    ///     .build()?;
    /// let judges_pixel_data = |options: &ValidateOptions<'_>| {
    ///     validate_with(&header, options)
    ///         .findings
    ///         .iter()
    ///         .any(|f| f.path.to_string() == "(7FE0,0010)")
    /// };
    /// assert!(judges_pixel_data(&ValidateOptions::new()));
    ///
    /// let options = ValidateOptions::new().with_stopped_before(tags::PIXEL_DATA);
    /// assert_eq!(options.stopped_before, Some(tags::PIXEL_DATA));
    /// assert!(!judges_pixel_data(&options));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn with_stopped_before(mut self, tag: Tag) -> Self {
        self.stopped_before = Some(tag);
        self
    }

    /// Whether the data set is known to be encoded with explicit VRs (PS3.5 §7.1.2).
    pub(in crate::validate) fn is_explicit_vr(&self) -> bool {
        self.transfer_syntax
            .is_some_and(TransferSyntax::is_explicit_vr)
    }
}

impl fmt::Debug for ValidateOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidateOptions")
            .field("max_findings", &self.max_findings)
            .field("private_dictionary", &self.private_dictionary.is_some())
            .field(
                "in_band_private_dictionary",
                &self.in_band_private_dictionary,
            )
            .field("transfer_syntax", &self.transfer_syntax)
            .field("stopped_before", &self.stopped_before)
            .finish()
    }
}

impl Default for ValidateOptions<'_> {
    fn default() -> Self {
        Self::new()
    }
}
