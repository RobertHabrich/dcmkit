//! Materializing a token stream into a [`Dataset`]: sequences as nested data sets (PS3.5 §7.5),
//! encapsulated Pixel Data as its offset table and fragments (PS3.5 Annex A.4).
//!
//! A defect stops the materialization with what was decoded before it ([`Stopped`]): a read that
//! does not recover drops that and fails with the error, a recovering read returns it with a
//! [`Diagnostic`] (REQ-PARSE-0012). A [`Walk`] carries what both need to know besides the tokens:
//! where in the tree of sequences and items the reader is, for the path of a defect, and whether
//! a defect confined to a value whose length is known is read past or stopped at.
//!
//! A data set or item whose reading ended before its end is marked with the tag from which on its
//! content may be unread ([`Dataset::unread_from`], REQ-PARSE-0012, REQ-PARSE-0013): [`Order`]
//! says which tag that is.

use crate::core::{Tag, Vr};
use crate::dictionary::tags::{COMMAND_GROUP_LENGTH, ITEM, SPECIFIC_CHARACTER_SET};
use crate::encoding::{ElementHeader, Length, SequenceLength, TransferSyntax};
use crate::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, EncapsulatedPixelData,
    SpecificCharacterSet, Value,
};

use crate::object::TagPath;
use crate::parser::diagnostic::{Diagnostic, Step, path_of};
use crate::parser::error::{ParseError, TokenError};
use crate::parser::source::Source;
use crate::parser::token::{self, Token, Tokens};
use crate::parser::us_or_ss;

/// A byte stream reading met a defect in: what it is, for the diagnostic's wording, and where it
/// ends, where a diagnostic of input that ends too soon is located.
#[derive(Debug, Clone, Copy)]
pub(in crate::parser) struct Stream {
    pub(in crate::parser) kind: StreamKind,
    /// The offset just past the stream's last byte.
    pub(in crate::parser) end: u64,
}

impl Stream {
    /// The input from some offset on, ending at `end`.
    pub(in crate::parser) const fn input(end: u64) -> Self {
        Self {
            kind: StreamKind::Input,
            end,
        }
    }
}

/// What a [`Stream`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::parser) enum StreamKind {
    /// The input, from some offset to its end.
    Input,
    /// The File Meta Information group, as long as (0002,0000) declares it.
    MetaGroup,
    /// What there is of the File Meta Information group in an input that ends before the group does.
    /// Read to its end, its data set is marked as one read in part.
    MetaGroupCutShort,
    /// The inflated data set of a Deflated Explicit VR Little Endian file (PS3.5 Annex A.5).
    Inflated,
}

/// A defect reading stopped at.
#[derive(Debug)]
pub(in crate::parser) struct Stop {
    /// What a read that does not recover fails with.
    pub(in crate::parser) error: ParseError,
    /// What a recovering read reports.
    pub(in crate::parser) diagnostic: Diagnostic,
    /// The offset of the first input not decoded: of the element, item or delimiter at fault, or
    /// where the stream ended.
    pub(in crate::parser) stopped_at: u64,
}

impl Stop {
    /// The stop at `error`, met in `stream` while decoding what `path` names.
    pub(in crate::parser) fn new(
        error: ParseError,
        path: TagPath,
        stopped_at: u64,
        stream: Stream,
    ) -> Self {
        let diagnostic = Diagnostic::of(&error, path, stream);
        Self {
            error,
            diagnostic,
            stopped_at,
        }
    }
}

/// A structure decoded up to the defect that stopped reading it.
#[derive(Debug)]
pub(in crate::parser) struct Stopped<T> {
    /// What was decoded before the defect.
    pub(in crate::parser) partial: T,
    /// Boxed: stops are rare, and the results that carry one stay small.
    pub(in crate::parser) stop: Box<Stop>,
}

impl<T> Stopped<T> {
    /// `partial`, stopped at `stop`.
    pub(in crate::parser) fn new(partial: T, stop: Stop) -> Self {
        Self {
            partial,
            stop: Box::new(stop),
        }
    }

    /// The same stop, with `f` applied to what was decoded.
    pub(in crate::parser) fn map<U>(self, f: impl FnOnce(T) -> U) -> Stopped<U> {
        Stopped {
            partial: f(self.partial),
            stop: self.stop,
        }
    }
}

/// What was decoded, and the defect that cut it short, if one did.
fn split<T>(result: Result<T, Stopped<T>>) -> (T, Option<Box<Stop>>) {
    match result {
        Ok(value) => (value, None),
        Err(stopped) => (stopped.partial, Some(stopped.stop)),
    }
}

/// The lowest tag there is, (0000,0000): the mark of a data set of which anything may be unread.
const LOWEST: Tag = COMMAND_GROUP_LENGTH;

/// The data set of a stream of which nothing was read.
pub(in crate::parser) fn unread_dataset<'a>() -> Dataset<'a> {
    let mut set = Dataset::new();
    set.set_unread_from(Some(LOWEST));
    set
}

/// The tag after `tag`; the highest has none, and is given itself.
fn next_tag(tag: Tag) -> Tag {
    match (tag.element.checked_add(1), tag.group.checked_add(1)) {
        (Some(element), _) => Tag::new(tag.group, element),
        (None, Some(group)) => Tag::new(group, 0),
        (None, None) => tag,
    }
}

/// Whether the data dictionary names `tag` one by one: not as a group length, which any group can
/// have, nor by the mask of a repeating group.
fn is_named(tag: Tag) -> bool {
    !tag.is_group_length() && crate::dictionary::get(tag).is_some_and(|entry| !entry.is_repeating())
}

/// Whether the data dictionary names `tag` as an element of a repeating group (PS3.5 §7.6), such
/// as an overlay's, (60xx,eeee). Not by a placeholder in the element number: those masks, such as
/// (1000,xxx0), take in so many tags that bytes that are none match them.
fn is_of_repeating_group(tag: Tag) -> bool {
    crate::dictionary::get(tag).is_some_and(|entry| entry.tag_mask >> 16 != 0xFFFF)
}

/// Whether the data dictionary has an element of group `group`, named one by one or as one of a
/// repeating group.
fn has_group(group: u16) -> bool {
    let entries = crate::dictionary::entries();
    let first = entries.partition_point(|entry| entry.tag.group < group);
    entries
        .get(first)
        .is_some_and(|entry| entry.tag.group == group)
        || crate::dictionary::repeating_entries()
            .iter()
            .any(|entry| is_of_repeating_group(Tag::new(group, entry.tag.element)))
}

/// The order the elements of one data set or item were read in, for what it says of those that
/// were not: ascending by tag, as PS3.5 §7.1 has them, each of the rest has a higher tag than the
/// last one read. Once one was read with a lower tag than the one before it, the rest may have
/// any tag.
#[derive(Debug, Clone, Copy, Default)]
struct Order {
    /// The tag of the last element read.
    last: Option<Tag>,
    /// Whether an element was read that has a lower tag than the one before it.
    broken: bool,
}

impl Order {
    /// Takes note of `tag`, the next element's.
    fn read(&mut self, tag: Tag) {
        self.broken |= self.last.is_some_and(|last| tag < last);
        self.last = Some(tag);
    }

    /// The lowest tag the elements not read can have, where they come after the last one read.
    fn rest(self) -> Tag {
        match self.last {
            Some(last) if !self.broken => next_tag(last),
            _ => LOWEST,
        }
    }

    /// The lowest tag they can have where the first of them is `tag`, or an element before `tag`
    /// is none of them.
    fn rest_from(mut self, tag: Tag) -> Tag {
        self.read(tag);
        if self.broken { LOWEST } else { tag }
    }

    /// The lowest tag they can have where reading `set` was asked to stop before `stop_before` and
    /// did at the tag `met`, at or after it. If `met` is credible as an element's, that is
    /// `stop_before`: in ascending order, every element before it was read. But any four bytes
    /// decode to a tag, and those of a misplaced delimiter, or of a value after one whose length
    /// is wrong, say nothing of where the elements before `stop_before` are: the rest then comes
    /// after the last element read. Credible are, but for an item or delimiter and any other tag of
    /// their group FFFE:
    /// - a tag the data dictionary names one by one, or as one of a repeating group
    ///   ([`is_of_repeating_group`]);
    /// - the Group Length of a group it has, where the last element read is of a group that has
    ///   its own (PS3.5 §7.2): without that, it may as well be the zeros of a value;
    /// - in a private group, a tag PS3.5 §7.8.1 lets come first from there on: a Private Creator,
    ///   or an element of a block whose Private Creator was read.
    fn rest_at_stop(self, set: &Dataset<'_>, met: Tag, stop_before: Tag) -> Tag {
        let holds = |tag: Tag| set.get(tag).is_some();
        let has_lengths = || {
            self.last
                .is_some_and(|last| holds(Tag::new(last.group, 0x0000)))
        };
        let standard = if met.is_group_length() {
            has_lengths() && has_group(met.group)
        } else {
            is_named(met) || is_of_repeating_group(met)
        };
        let private = met.is_private_creator() || met.private_creator().is_some_and(holds);
        if met.group != ITEM.group && (standard || private) {
            self.rest_from(stop_before)
        } else {
            self.rest().min(stop_before)
        }
    }

    /// The lowest tag they can have where reading stopped at the element `fault`, if its header
    /// decoded at all: the first of them is that element, if its tag is credible. A header decoded
    /// from bytes that are none, such as those after a value whose length is wrong, mostly fails
    /// by its length, as that of an element cut short does; but its tag is hardly one the data
    /// dictionary names. So a tag it does not name one by one (a private one, an overlay's), or
    /// one not above the last read, says nothing, and the rest comes after the last element read.
    fn rest_at_fault(self, fault: Option<Tag>) -> Tag {
        let in_order = |tag: &Tag| self.last.is_none_or(|last| *tag > last);
        match fault.filter(in_order).filter(|tag| is_named(*tag)) {
            Some(tag) => self.rest_from(tag),
            None => self.rest(),
        }
    }
}

/// `set`, read in part: what may be unread has the tag `from` or a higher one.
fn cut(mut set: Dataset<'_>, from: Tag) -> Dataset<'_> {
    set.set_unread_from(Some(from));
    set
}

/// `set`, reading having been asked to stop before `stop_before`, and done so at the tag `met`.
fn cut_before(set: Dataset<'_>, order: Order, met: Tag, stop_before: Tag) -> Dataset<'_> {
    let from = order.rest_at_stop(&set, met, stop_before);
    cut(set, from)
}

/// `set`, reading having stopped at `stop` inside the value of its element `tag`, a sequence or
/// encapsulated Pixel Data, which it holds with what was read of it.
fn cut_inside(set: Dataset<'_>, order: Order, tag: Tag, stop: Box<Stop>) -> Stopped<Dataset<'_>> {
    Stopped {
        partial: cut(set, order.rest_from(tag)),
        stop,
    }
}

/// What of an element stream is left unread (REQ-PARSE-0013). Only the main data set of a file
/// that is not deflated has anything left unread; the default reads all of a stream.
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::parser) struct Unread {
    /// Values longer than this many bytes, and encapsulated Pixel Data, are recorded as where
    /// they are in the source.
    pub(in crate::parser) defer_above: Option<u32>,
    /// The stream ends before the first top-level element whose tag is at least this one.
    pub(in crate::parser) stop_before: Option<Tag>,
}

/// The context of materializing one element stream.
pub(in crate::parser) struct Walk<'d> {
    /// The stream's kind and end, for the diagnostics of defects in it.
    stream: Stream,
    /// The steps to the innermost open sequence, item or encapsulated Pixel Data.
    path: Vec<Step>,
    /// Where defects read past are recorded; `None` to stop at every defect.
    read_past: Option<&'d mut Vec<Diagnostic>>,
    /// Whether departures from the encoding rules are defects read past, recorded with the rest,
    /// rather than warnings left with the token reader.
    conformance_defects: bool,
    /// What is left unread.
    unread: Unread,
    /// Whether an element was read in an Implicit VR frame that the dictionary gives as US or SS.
    us_or_ss: bool,
}

impl<'d> Walk<'d> {
    /// The context of materializing `stream`. Defects that can be read past are recorded in
    /// `read_past`, if given, and so are departures from the encoding rules if `strict`; without
    /// `read_past`, every defect stops the materialization.
    pub(in crate::parser) fn new(
        stream: Stream,
        read_past: Option<&'d mut Vec<Diagnostic>>,
        strict: bool,
        unread: Unread,
    ) -> Self {
        let conformance_defects = strict && read_past.is_some();
        Self {
            stream,
            path: Vec::new(),
            read_past,
            conformance_defects,
            unread,
            us_or_ss: false,
        }
    }

    /// Takes note of the element `header` announced in a frame of `transfer_syntax`, if its VR is
    /// to be selected ([`read_us_or_ss`](Self::read_us_or_ss)).
    fn note_us_or_ss(&mut self, header: &ElementHeader, transfer_syntax: TransferSyntax) {
        self.us_or_ss |= header.vr == Vr::Us
            && !transfer_syntax.is_explicit_vr()
            && us_or_ss::is_us_or_ss(header.tag);
    }

    /// Whether what was read holds elements whose VR, US so far, is to be selected once all of it
    /// is read ([`us_or_ss::refine`]).
    pub(in crate::parser) fn read_us_or_ss(&self) -> bool {
        self.us_or_ss
    }

    /// The length of the value of the element `header` announces, if it is to be left unread.
    /// Specific Character Set (0008,0005) never is: the data set's text is decoded by it, and an
    /// item inherits it (PS3.3 §C.12.1.1.2). Nor are the short values that select US or SS
    /// ([`us_or_ss::is_selector`]).
    fn deferred_length(&self, header: &ElementHeader) -> Option<u32> {
        match (self.unread.defer_above, header.length) {
            (Some(above), Length::Defined(length))
                if length > above
                    && header.tag != SPECIFIC_CHARACTER_SET
                    && !us_or_ss::is_selector(header.tag, length) =>
            {
                Some(length)
            }
            _ => None,
        }
    }

    /// The path to the innermost open structure, and on to `step` if given.
    fn path_with(&self, step: Option<Step>) -> TagPath {
        path_of(self.path.iter().copied().chain(step))
    }

    /// Runs `f` with `step` — a sequence or encapsulated Pixel Data, or an item of one — open.
    fn within<T>(&mut self, step: Step, f: impl FnOnce(&mut Self) -> T) -> T {
        self.path.push(step);
        let result = f(self);
        self.path.pop();
        result
    }

    /// The step to whatever starts at `offset`, read off its tag in the byte order `tokens`
    /// decodes in: the item numbered `next_item` if it is an item and items are what may come,
    /// or else the tag. `None` if not even the tag is there.
    fn step_at<'a, S: Source<'a>>(
        tokens: &mut Tokens<S>,
        offset: u64,
        next_item: Option<usize>,
    ) -> Option<Step> {
        let tag = tokens.tag_at(offset)?;
        Some(match next_item {
            Some(index) if tag == ITEM => Step::Item(index),
            _ => Step::Tag(tag),
        })
    }

    /// The stop at `error`, met decoding `step` and leaving the input from `stopped_at` on
    /// undecoded.
    fn stop(&self, error: ParseError, step: Option<Step>, stopped_at: u64) -> Stop {
        Stop::new(error, self.path_with(step), stopped_at, self.stream)
    }

    /// `partial`, stopped at `error` from `tokens`. Items numbered from `next_item` on are what
    /// may come, if any.
    fn stopped<'a, S: Source<'a>, T>(
        &self,
        tokens: &mut Tokens<S>,
        error: TokenError,
        next_item: Option<usize>,
        partial: T,
    ) -> Stopped<T> {
        let stop = match error {
            // The input ended between tokens, inside the innermost open structure.
            TokenError::UnterminatedSequence { .. }
            | TokenError::UnterminatedItem { .. }
            | TokenError::UnterminatedPixelData { .. } => {
                self.stop(error.into(), None, self.stream.end)
            }
            // The source failed, so it has nothing to tell about what is at the offset.
            TokenError::Io { offset, .. } => self.stop(error.into(), None, offset),
            // The token the error is about starts at its offset.
            error => {
                let at = error.offset();
                self.stop(error.into(), Self::step_at(tokens, at, next_item), at)
            }
        };
        Stopped::new(partial, stop)
    }

    /// Reads past `error`, a defect confined to the value of `step` that starts at `at`, by
    /// recording it — or, without anywhere to record it, stops at it.
    fn read_past(&mut self, error: ParseError, step: Step, at: u64) -> Result<(), Stop> {
        let defect = self.stop(error, Some(step), at);
        match self.read_past.as_deref_mut() {
            Some(diagnostics) => {
                diagnostics.push(defect.diagnostic);
                Ok(())
            }
            None => Err(defect),
        }
    }

    /// `set`, read to the end of the stream: marked, if that ends before the data set does.
    fn at_end<'a>(&self, set: Dataset<'a>, order: Order) -> Dataset<'a> {
        match self.stream.kind {
            StreamKind::MetaGroupCutShort => cut(set, order.rest()),
            StreamKind::Input | StreamKind::MetaGroup | StreamKind::Inflated => set,
        }
    }

    /// Records the departures from the encoding rules that `tokens` accepted in yielding `step`,
    /// if they are defects here.
    fn take_warnings<S>(&mut self, tokens: &mut Tokens<S>, step: Step) {
        if !self.conformance_defects || tokens.warnings().is_empty() {
            return;
        }
        let path = self.path_with(Some(step));
        let stream = self.stream;
        if let Some(diagnostics) = self.read_past.as_deref_mut() {
            for warning in tokens.take_warnings() {
                let error = ParseError::NonConformant(warning);
                diagnostics.push(Diagnostic::of(&error, path.clone(), stream));
            }
        }
    }
}

/// Reads elements into a data set until the input is spent or, inside an item, until the item
/// ends, or, at the top level, until the element `walk` stops before. Sequences are descended into
/// recursively; the token reader bounds the depth. A data set or item not read to its end, by a
/// defect or a stop asked for, is marked so.
pub(in crate::parser) fn read_dataset<'a, S: Source<'a>>(
    tokens: &mut Tokens<S>,
    in_item: Option<SpecificCharacterSet>,
    walk: &mut Walk<'_>,
) -> Result<Dataset<'a>, Stopped<Dataset<'a>>> {
    let mut set = in_item.map_or_else(Dataset::new, Dataset::inheriting);
    let mut order = Order::default();
    loop {
        // Only the tag is looked at, so that nothing about the element stopped before can fail.
        if in_item.is_none()
            && let Some(stop_before) = walk.unread.stop_before
        {
            match tokens.peek() {
                Ok(Some(bytes)) => {
                    let met = token::tag_of(bytes, tokens.transfer_syntax().byte_order());
                    if met >= stop_before {
                        return Ok(cut_before(set, order, met, stop_before));
                    }
                }
                // Too little left for a tag: reading it fails, or the input is spent.
                Ok(None) => {}
                Err(error) => {
                    return Err(walk.stopped(tokens, error, None, cut(set, order.rest())));
                }
            }
        }
        let token = match tokens.next_token() {
            Ok(Some(token)) => token,
            // The reader guarantees an open item is closed before the input ends.
            Ok(None) => return Ok(walk.at_end(set, order)),
            Err(error) => {
                let from = order.rest_at_fault(tokens.refused());
                return Err(walk.stopped(tokens, error, None, cut(set, from)));
            }
        };
        match token {
            Token::Element { header, .. } if is_sequence(&header) => {
                // Items inherit this data set's Specific Character Set (PS3.3 §C.12.1.1.2);
                // (0008,0005) sorts before any sequence a data set can hold, so it is in `set`.
                let character_set = set.character_set();
                let (items, stop) = split(walk.within(Step::Tag(header.tag), |walk| {
                    read_items(tokens, character_set, walk)
                }));
                // Every insert here is `insert_as_read`: items are built in step, and input may
                // repeat (0008,0005) at will, under any VR, where walking the items read so far
                // each time would give it quadratic time.
                set.insert_as_read(
                    DataElement::new(header.tag, header.vr, Value::Sequence(items))
                        .with_sequence_length(Some(length_form(header.length))),
                );
                if let Some(stop) = stop {
                    return Err(cut_inside(set, order, header.tag, stop));
                }
                order.read(header.tag);
            }
            Token::Element { header, .. } if header.length == Length::Undefined => {
                // The reader admits undefined length only for sequences and Pixel Data.
                let here = Step::Tag(header.tag);
                let (value, stop) = if walk.unread.defer_above.is_some() {
                    let read = walk.within(here, |walk| read_encapsulated(tokens, walk));
                    let (data, stop) = split(read);
                    (Value::DeferredEncapsulated(data), stop)
                } else {
                    let read = walk.within(here, |walk| read_encapsulated(tokens, walk));
                    let (data, stop) = split(read);
                    (Value::Encapsulated(data), stop)
                };
                set.insert_as_read(DataElement::new(header.tag, header.vr, value));
                if let Some(stop) = stop {
                    return Err(cut_inside(set, order, header.tag, stop));
                }
                order.read(header.tag);
            }
            Token::Element { offset, header } => {
                let here = Step::Tag(header.tag);
                walk.take_warnings(tokens, here);
                match read_value(tokens, &header, walk) {
                    Ok(value) => {
                        set.insert_as_read(DataElement::new(header.tag, header.vr, value));
                        order.read(header.tag);
                    }
                    Err(error) => {
                        let stop = walk.stop(error.into(), Some(here), offset);
                        let from = order.rest_at_fault(Some(header.tag));
                        return Err(Stopped::new(cut(set, from), stop));
                    }
                }
            }
            Token::ItemEnd { .. } if in_item.is_some() => return Ok(set),
            Token::ItemStart { .. }
            | Token::ItemEnd { .. }
            | Token::SequenceEnd { .. }
            | Token::OffsetTable { .. }
            | Token::Fragment { .. } => {
                let partial = cut(set, order.rest());
                return Err(unexpected(tokens, walk, token.offset(), None, partial));
            }
        }
    }
}

/// Reads the value of the element `header` that `tokens` just announced, or records where it is, if
/// `walk` leaves it unread.
fn read_value<'a, S: Source<'a>>(
    tokens: &mut Tokens<S>,
    header: &ElementHeader,
    walk: &mut Walk<'_>,
) -> Result<Value<'a>, TokenError> {
    let transfer_syntax = tokens.current_transfer_syntax();
    walk.note_us_or_ss(header, transfer_syntax);
    let Some(length) = walk.deferred_length(header) else {
        return tokens.read_value_le().map(Value::Bytes);
    };
    let range = ByteRange {
        offset: tokens.position(),
        length,
    };
    // Loading swaps by the element's VR. That agrees with the 16-bit words of GE's private syntax's
    // Pixel Data, as an Implicit VR read holds it as OW, the dictionary's VR, and with US given SS
    // once the data set is read.
    let byte_order = transfer_syntax.value_byte_order(header.tag);
    tokens.skip_value()?;
    Ok(Value::Deferred(DeferredValue { range, byte_order }))
}

/// What encapsulated Pixel Data is read into: its offset table and fragments, or where they are.
trait PixelData<'a>: Default {
    /// Consumes the Basic Offset Table of `length` bytes that `tokens` just announced, if that is
    /// a whole number of entries, and otherwise leaves it empty; reading goes past it either way.
    fn offset_table<S: Source<'a>>(
        &mut self,
        tokens: &mut Tokens<S>,
        length: u32,
    ) -> Result<(), TokenError>;

    /// Consumes the fragment of `length` bytes that `tokens` just announced.
    fn fragment<S: Source<'a>>(
        &mut self,
        tokens: &mut Tokens<S>,
        length: u32,
    ) -> Result<(), TokenError>;
}

impl<'a> PixelData<'a> for EncapsulatedPixelData<'a> {
    fn offset_table<S: Source<'a>>(
        &mut self,
        tokens: &mut Tokens<S>,
        length: u32,
    ) -> Result<(), TokenError> {
        let table = tokens.read_value()?;
        // Table A.4-1: 32-bit unsigned little-endian byte offsets, one per frame.
        if length.is_multiple_of(4) {
            self.offset_table = table
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
        }
        Ok(())
    }

    #[inline]
    fn fragment<S: Source<'a>>(
        &mut self,
        tokens: &mut Tokens<S>,
        _: u32,
    ) -> Result<(), TokenError> {
        self.fragments.push(tokens.read_value()?);
        Ok(())
    }
}

impl<'a> PixelData<'a> for DeferredPixelData {
    fn offset_table<S: Source<'a>>(
        &mut self,
        tokens: &mut Tokens<S>,
        length: u32,
    ) -> Result<(), TokenError> {
        self.offset_table = ByteRange {
            offset: tokens.position(),
            length: if length.is_multiple_of(4) { length } else { 0 },
        };
        tokens.skip_value()
    }

    #[inline]
    fn fragment<S: Source<'a>>(
        &mut self,
        tokens: &mut Tokens<S>,
        length: u32,
    ) -> Result<(), TokenError> {
        self.fragments.push(ByteRange {
            offset: tokens.position(),
            length,
        });
        tokens.skip_value()
    }
}

/// Reads the offset table and fragments of encapsulated Pixel Data whose element token was just
/// yielded, up to its end (PS3.5 Annex A.4): into [`EncapsulatedPixelData`], or, when values are
/// being left unread, into [`DeferredPixelData`], with none of it read whatever its size.
fn read_encapsulated<'a, S: Source<'a>, P: PixelData<'a>>(
    tokens: &mut Tokens<S>,
    walk: &mut Walk<'_>,
) -> Result<P, Stopped<P>> {
    let mut data = P::default();
    // The items read so far: the Basic Offset Table, item 0, and the fragments after it.
    let mut items = 0;
    loop {
        let token = match tokens.next_token() {
            Ok(Some(token)) => token,
            Ok(None) => {
                let at = tokens.position();
                return Err(unexpected(tokens, walk, at, None, data));
            }
            Err(error) => return Err(walk.stopped(tokens, error, Some(items), data)),
        };
        match token {
            Token::OffsetTable { offset, length } => {
                let here = Step::Item(items);
                walk.take_warnings(tokens, here);
                items += 1;
                if let Err(error) = data.offset_table(tokens, length) {
                    let stop = walk.stop(error.into(), Some(here), offset);
                    return Err(Stopped::new(data, stop));
                }
                if !length.is_multiple_of(4) {
                    // Read past, the table stays empty: what an encoder that does not fill it
                    // in writes, which leaves the frames to be found from the fragments.
                    let error = ParseError::InvalidOffsetTable { offset };
                    if let Err(stop) = walk.read_past(error, here, offset) {
                        return Err(Stopped::new(data, stop));
                    }
                }
            }
            Token::Fragment { offset, length } => {
                let here = Step::Item(items);
                walk.take_warnings(tokens, here);
                items += 1;
                if let Err(error) = data.fragment(tokens, length) {
                    let stop = walk.stop(error.into(), Some(here), offset);
                    return Err(Stopped::new(data, stop));
                }
            }
            Token::SequenceEnd { .. } => return Ok(data),
            token => {
                return Err(unexpected(tokens, walk, token.offset(), Some(items), data));
            }
        }
    }
}

/// Reads the items of a sequence whose element token was just yielded, up to its end. Each item
/// inherits `character_set` from the enclosing data set.
fn read_items<'a, S: Source<'a>>(
    tokens: &mut Tokens<S>,
    character_set: SpecificCharacterSet,
    walk: &mut Walk<'_>,
) -> Result<Vec<Dataset<'a>>, Stopped<Vec<Dataset<'a>>>> {
    let mut items = Vec::new();
    loop {
        let token = match tokens.next_token() {
            Ok(Some(token)) => token,
            Ok(None) => {
                let at = tokens.position();
                return Err(unexpected(tokens, walk, at, None, items));
            }
            Err(error) => return Err(walk.stopped(tokens, error, Some(items.len()), items)),
        };
        match token {
            Token::ItemStart { offset, length } => {
                let (mut item, stop) = split(walk.within(Step::Item(items.len()), |walk| {
                    read_dataset(tokens, Some(character_set), walk)
                }));
                item.set_item_length(Some(length_form(length)));
                item.set_item_offset(Some(offset));
                items.push(item);
                if let Some(stop) = stop {
                    return Err(Stopped {
                        partial: items,
                        stop,
                    });
                }
            }
            Token::SequenceEnd { .. } => return Ok(items),
            token => {
                let next_item = Some(items.len());
                return Err(unexpected(tokens, walk, token.offset(), next_item, items));
            }
        }
    }
}

/// `partial`, stopped at a token at `offset` that the structure does not allow there — or at
/// the end of the input, where the token reader would have failed first.
fn unexpected<'a, S: Source<'a>, T>(
    tokens: &mut Tokens<S>,
    walk: &Walk<'_>,
    offset: u64,
    next_item: Option<usize>,
    partial: T,
) -> Stopped<T> {
    let step = Walk::step_at(tokens, offset, next_item);
    let error = ParseError::UnexpectedToken { offset };
    Stopped::new(partial, walk.stop(error, step, offset))
}

/// The form a sequence or item was encoded with, as the writer's options name it.
fn length_form(length: Length) -> SequenceLength {
    match length {
        Length::Defined(_) => SequenceLength::Defined,
        Length::Undefined => SequenceLength::Undefined,
    }
}

/// Whether an element token opens a sequence: VR SQ, or UN with undefined length (PS3.5 §6.2.2).
fn is_sequence(header: &ElementHeader) -> bool {
    header.vr == Vr::Sq || (header.vr == Vr::Un && header.length == Length::Undefined)
}
