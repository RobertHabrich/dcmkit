//! The findings of one validation as they are found: bounded in number, and reported once per
//! attribute.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use crate::core::Tag;
use crate::dictionary::PrivateDictionary;
use crate::encoding::TransferSyntax;
use crate::iod::Module;

use crate::object::{Dataset, TagPath};
use crate::validate::finding::{Finding, Rule};
use crate::validate::options::ValidateOptions;
use crate::validate::unread;

/// Where an attribute is, compactly: the interned item it is in (`None` at the top level) and its
/// tag.
pub(in crate::validate) type AttributeKey = (Option<u32>, Tag);

/// The findings so far.
///
/// Each finding is kept with its [`TagPath`], which holds one step per nesting level: memory is
/// at most [`ValidateOptions::max_findings`] times the depth of the walk. What de-duplication
/// needs is kept compact: an attribute is keyed by the item it is in, interned once as its parent
/// item and its place in it, and its tag.
pub(in crate::validate) struct Collector<'a> {
    max_findings: usize,
    /// The private dictionary the VR and VM of private elements are checked against.
    private_dictionary: Option<&'a dyn PrivateDictionary>,
    /// Whether to read the data set's Private Data Element Characteristics Sequence (0008,0300)
    /// as a private dictionary too.
    in_band_private_dictionary: bool,
    /// Whether the data set is known to be encoded with explicit VRs.
    explicit_vr: bool,
    /// The tag the reading of the data set stopped before, if it did.
    stopped_before: Option<Tag>,
    /// The data set's transfer syntax, where it is known.
    transfer_syntax: Option<TransferSyntax>,
    list: Vec<Finding>,
    /// The index in `list` of the finding about each attribute.
    by_attribute: HashMap<AttributeKey, usize>,
    /// The interned items: `(parent item, sequence tag, item index)` to its number.
    items: HashMap<(Option<u32>, Tag, usize), u32>,
    /// The attributes with a finding of a value rule ([`value`](Self::value)), by rule.
    by_value: HashSet<(AttributeKey, Rule)>,
    truncated: bool,
}

impl<'a> Collector<'a> {
    /// An empty collection, bounded as `options` say.
    pub(in crate::validate) fn new(options: ValidateOptions<'a>) -> Self {
        Self {
            max_findings: options.max_findings,
            private_dictionary: options.private_dictionary,
            in_band_private_dictionary: options.in_band_private_dictionary,
            explicit_vr: options.is_explicit_vr(),
            stopped_before: options.stopped_before,
            transfer_syntax: options.transfer_syntax,
            list: Vec::new(),
            by_attribute: HashMap::new(),
            items: HashMap::new(),
            by_value: HashSet::new(),
            truncated: false,
        }
    }

    /// The private dictionary to check private elements against, if one was given.
    pub(in crate::validate) const fn private_dictionary(
        &self,
    ) -> Option<&'a dyn PrivateDictionary> {
        self.private_dictionary
    }

    /// Whether the options say to read the data set's own Private Data Element Characteristics
    /// Sequence (0008,0300) as a private dictionary.
    pub(in crate::validate) const fn in_band_private_dictionary(&self) -> bool {
        self.in_band_private_dictionary
    }

    /// Whether the options say the data set was encoded in an explicit-VR transfer syntax
    /// (PS3.5 §7.1.2), so that a VR of UN is the encoder's and not the parser's.
    pub(in crate::validate) const fn is_explicit_vr(&self) -> bool {
        self.explicit_vr
    }

    /// The tag from which on the top level of `dataset`, the data set validated, may be unread: by
    /// its mark or the options ([`unread::top_level`]).
    pub(in crate::validate) fn unread_from(&self, dataset: &Dataset<'_>) -> Option<Tag> {
        unread::top_level(dataset, self.stopped_before)
    }

    /// Whether the options say the data set was encoded in an encapsulated transfer syntax
    /// (PS3.5 §A.4), whose top-level Pixel Data is encapsulated; `None` where they give no
    /// transfer syntax.
    pub(in crate::validate) fn is_encapsulated(&self) -> Option<bool> {
        self.transfer_syntax.map(TransferSyntax::is_encapsulated)
    }

    /// The transfer syntax the options give the data set, or `None` where they give none.
    pub(in crate::validate) const fn transfer_syntax(&self) -> Option<TransferSyntax> {
        self.transfer_syntax
    }

    /// Whether the bound was reached: nothing more is collected, and the validation stops.
    pub(in crate::validate) const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// The number of item `index` of sequence `tag` in the item numbered `parent`, numbered on
    /// first use.
    pub(in crate::validate) fn item(&mut self, parent: Option<u32>, tag: Tag, index: usize) -> u32 {
        let next = u32::try_from(self.items.len()).unwrap_or(u32::MAX);
        *self.items.entry((parent, tag, index)).or_insert(next)
    }

    /// Whether one more finding fits; if not, ends the collection with a
    /// [`Rule::Truncated`] finding.
    fn admit(&mut self) -> bool {
        if self.truncated {
            return false;
        }
        if self.list.len() < self.max_findings {
            return true;
        }
        self.truncated = true;
        let message = format!("report truncated after {} findings", self.max_findings);
        self.list
            .push(Finding::new(Rule::Truncated, TagPath::root(), message));
        false
    }

    /// Adds a finding outside the per-attribute de-duplication of
    /// [`attribute`](Self::attribute): a finding about the SOP Class, or about the VR or VM of
    /// an element, which the walk visits once.
    pub(in crate::validate) fn push(&mut self, finding: Finding) {
        if self.admit() {
            self.list.push(finding);
        }
    }

    /// Adds a finding of `rule` about the attribute at `key`, in `module`, with the message
    /// `message` makes, at the path `path` makes, if it is kept.
    ///
    /// An attribute is reported once, by a policy of this validator; that the strictest of its
    /// Types counts is the standard's rule (PS3.3 §C.1.2.3):
    /// when it already has a finding, the stricter of the two is kept, in the place of the first
    /// — the more severe, and of equal severities the rule with the lower number, as Type 1
    /// before Type 2. A replacement does not count against the bound, and keeps the path.
    pub(in crate::validate) fn attribute(
        &mut self,
        key: AttributeKey,
        rule: Rule,
        module: &'static Module,
        message: impl FnOnce() -> String,
        path: impl FnOnce() -> TagPath,
    ) {
        if let Some(&index) = self.by_attribute.get(&key) {
            if let Some(old) = self.list.get_mut(index)
                && (rule.severity(), Reverse(rule)) > (old.severity, Reverse(old.rule))
            {
                let path = std::mem::take(&mut old.path);
                let part = old.part;
                *old = Finding::new(rule, path, message())
                    .in_module(module)
                    .in_part(part);
            }
            return;
        }
        if self.admit() {
            self.by_attribute.insert(key, self.list.len());
            self.list
                .push(Finding::new(rule, path(), message()).in_module(module));
        }
    }

    /// Adds a finding of `rule`, a rule about an attribute's values, about the attribute at
    /// `key`, in `module`, with the message `message` makes, at the path `path` makes, unless the
    /// attribute has one of the rule already: an attribute is reported once per rule, the first
    /// time (a policy of this validator).
    pub(in crate::validate) fn value(
        &mut self,
        key: AttributeKey,
        rule: Rule,
        module: &'static Module,
        message: impl FnOnce() -> String,
        path: impl FnOnce() -> TagPath,
    ) {
        if self.by_value.contains(&(key, rule)) {
            return;
        }
        if self.admit() {
            self.by_value.insert((key, rule));
            self.list
                .push(Finding::new(rule, path(), message()).in_module(module));
        }
    }

    /// The findings, in the order found.
    pub(in crate::validate) fn into_findings(self) -> Vec<Finding> {
        self.list
    }
}
