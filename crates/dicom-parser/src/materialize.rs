//! Materializing a token stream into a [`Dataset`]: sequences as nested data sets (PS3.5 §7.5),
//! encapsulated Pixel Data as its offset table and fragments (PS3.5 Annex A.4).
//!
//! A defect stops the materialization with what was decoded before it ([`Stopped`]): a read that
//! does not recover drops that and fails with the error, a recovering read returns it with a
//! [`Diagnostic`] (REQ-PARSE-0012). A [`Walk`] carries what both need to know besides the tokens:
//! where in the tree of sequences and items the reader is, for the path of a defect, and whether
//! a defect confined to a value whose length is known is read past or stopped at.

use std::borrow::Cow;

use dicom_core::{Tag, Vr};
use dicom_dictionary::tags::ITEM;
use dicom_encoding::{ByteOrder, ElementHeader, Length, SequenceLength};
use dicom_object::{DataElement, Dataset, EncapsulatedPixelData, SpecificCharacterSet, Value};

use crate::diagnostic::{Diagnostic, PathStep, TagPath};
use crate::error::{ParseError, TokenError};
use crate::token::{self, Token, TokenReader};

/// A byte stream reading met a defect in: what it is, for the diagnostic's wording, and where it
/// ends, where a diagnostic of input that ends too soon is located.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stream {
    pub(crate) kind: StreamKind,
    /// The offset just past the stream's last byte.
    pub(crate) end: u64,
}

impl Stream {
    /// The input from some offset on, `len` bytes in all.
    pub(crate) fn input(len: usize) -> Self {
        Self {
            kind: StreamKind::Input,
            end: token::stream_offset(len),
        }
    }
}

/// What a [`Stream`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamKind {
    /// The input, from some offset to its end.
    Input,
    /// The File Meta Information group, as long as (0002,0000) declares it.
    MetaGroup,
    /// The inflated data set of a Deflated Explicit VR Little Endian file (PS3.5 Annex A.5).
    Inflated,
}

/// A defect reading stopped at.
#[derive(Debug)]
pub(crate) struct Stop {
    /// What a read that does not recover fails with.
    pub(crate) error: ParseError,
    /// What a recovering read reports.
    pub(crate) diagnostic: Diagnostic,
    /// The offset of the first input not decoded: of the element, item or delimiter at fault, or
    /// where the stream ended.
    pub(crate) stopped_at: u64,
}

impl Stop {
    /// The stop at `error`, met in `stream` while decoding what `path` names.
    pub(crate) fn new(error: ParseError, path: TagPath, stopped_at: u64, stream: Stream) -> Self {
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
pub(crate) struct Stopped<T> {
    /// What was decoded before the defect.
    pub(crate) partial: T,
    /// Boxed: stops are rare, and the results that carry one stay small.
    pub(crate) stop: Box<Stop>,
}

impl<T> Stopped<T> {
    /// `partial`, stopped at `stop`.
    pub(crate) fn new(partial: T, stop: Stop) -> Self {
        Self {
            partial,
            stop: Box::new(stop),
        }
    }

    /// The same stop, with `f` applied to what was decoded.
    pub(crate) fn map<U>(self, f: impl FnOnce(T) -> U) -> Stopped<U> {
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

/// The context of materializing one element stream.
pub(crate) struct Walk<'s, 'd> {
    /// The bytes the token reader reads, for the tag of a token it fails to decode.
    source: &'s [u8],
    /// The offset of `source` in the input.
    base_offset: u64,
    kind: StreamKind,
    /// The steps to the innermost open sequence, item or encapsulated Pixel Data.
    path: Vec<PathStep>,
    /// Where defects read past are recorded; `None` to stop at every defect.
    read_past: Option<&'d mut Vec<Diagnostic>>,
    /// Whether departures from the encoding rules are defects read past, recorded with the rest,
    /// rather than warnings left with the token reader.
    conformance_defects: bool,
}

impl<'s, 'd> Walk<'s, 'd> {
    /// The context of materializing `source`, found at `base_offset` in the input. Defects that
    /// can be read past are recorded in `read_past`, if given, and so are departures from the
    /// encoding rules if `strict`; without `read_past`, every defect stops the materialization.
    pub(crate) fn new(
        source: &'s [u8],
        base_offset: u64,
        kind: StreamKind,
        read_past: Option<&'d mut Vec<Diagnostic>>,
        strict: bool,
    ) -> Self {
        let conformance_defects = strict && read_past.is_some();
        Self {
            source,
            base_offset,
            kind,
            path: Vec::new(),
            read_past,
            conformance_defects,
        }
    }

    fn stream(&self) -> Stream {
        Stream {
            kind: self.kind,
            end: self.base_offset + token::stream_offset(self.source.len()),
        }
    }

    /// The path to the innermost open structure, and on to `step` if given.
    fn path_with(&self, step: Option<PathStep>) -> TagPath {
        self.path.iter().copied().chain(step).collect()
    }

    /// Runs `f` with `step` — a sequence or encapsulated Pixel Data, or an item of one — open.
    fn within<T>(&mut self, step: PathStep, f: impl FnOnce(&mut Self) -> T) -> T {
        self.path.push(step);
        let result = f(self);
        self.path.pop();
        result
    }

    /// The step to whatever starts at `offset`, read off its tag in the byte order `tokens`
    /// decodes in: the item numbered `next_item` if it is an item and items are what may come,
    /// or else the tag. `None` if not even the tag is there.
    fn step_at(
        &self,
        tokens: &TokenReader<'_>,
        offset: u64,
        next_item: Option<usize>,
    ) -> Option<PathStep> {
        let position = usize::try_from(offset.checked_sub(self.base_offset)?).ok()?;
        let order = tokens.current_transfer_syntax().byte_order();
        let tag = tag_at(self.source, position, order)?;
        Some(match next_item {
            Some(index) if tag == ITEM => PathStep::Item(index),
            _ => PathStep::Tag(tag),
        })
    }

    /// The stop at `error`, met decoding `step` and leaving the input from `stopped_at` on
    /// undecoded.
    fn stop(&self, error: ParseError, step: Option<PathStep>, stopped_at: u64) -> Stop {
        Stop::new(error, self.path_with(step), stopped_at, self.stream())
    }

    /// `partial`, stopped at `error` from `tokens`. Items numbered from `next_item` on are what
    /// may come, if any.
    fn stopped<T>(
        &self,
        tokens: &TokenReader<'_>,
        error: TokenError,
        next_item: Option<usize>,
        partial: T,
    ) -> Stopped<T> {
        let stop = match error {
            // The input ended between tokens, inside the innermost open structure.
            TokenError::UnterminatedSequence { .. }
            | TokenError::UnterminatedItem { .. }
            | TokenError::UnterminatedPixelData { .. } => {
                self.stop(error.into(), None, self.stream().end)
            }
            // The token the error is about starts at its offset.
            error => {
                let at = error.offset();
                self.stop(error.into(), self.step_at(tokens, at, next_item), at)
            }
        };
        Stopped::new(partial, stop)
    }

    /// Reads past `error`, a defect confined to the value of `step` that starts at `at`, by
    /// recording it — or, without anywhere to record it, stops at it.
    fn read_past(&mut self, error: ParseError, step: PathStep, at: u64) -> Result<(), Stop> {
        let defect = self.stop(error, Some(step), at);
        match self.read_past.as_deref_mut() {
            Some(diagnostics) => {
                diagnostics.push(defect.diagnostic);
                Ok(())
            }
            None => Err(defect),
        }
    }

    /// Records the departures from the encoding rules that `tokens` accepted in yielding `step`,
    /// if they are defects here.
    fn take_warnings(&mut self, tokens: &mut TokenReader<'_>, step: PathStep) {
        if !self.conformance_defects || tokens.warnings().is_empty() {
            return;
        }
        let path = self.path_with(Some(step));
        let stream = self.stream();
        if let Some(diagnostics) = self.read_past.as_deref_mut() {
            for warning in tokens.take_warnings() {
                let error = ParseError::NonConformant(warning);
                diagnostics.push(Diagnostic::of(&error, path.clone(), stream));
            }
        }
    }
}

/// The tag at `position` in `bytes`, in byte order `order`, if four bytes are there.
pub(crate) fn tag_at(bytes: &[u8], position: usize, order: ByteOrder) -> Option<Tag> {
    let tag = bytes.get(position..position.checked_add(4)?)?;
    let word = |pair: [u8; 2]| match order {
        ByteOrder::LittleEndian => u16::from_le_bytes(pair),
        ByteOrder::BigEndian => u16::from_be_bytes(pair),
    };
    Some(Tag::new(word([tag[0], tag[1]]), word([tag[2], tag[3]])))
}

/// Reads elements into a data set until the input is spent or, inside an item, until the item
/// ends. Sequences are descended into recursively; the token reader bounds the depth.
pub(crate) fn read_dataset<'a>(
    tokens: &mut TokenReader<'a>,
    in_item: Option<SpecificCharacterSet>,
    walk: &mut Walk<'_, '_>,
) -> Result<Dataset<'a>, Stopped<Dataset<'a>>> {
    let mut set = in_item.map_or_else(Dataset::new, Dataset::inheriting);
    loop {
        let token = match tokens.next_token() {
            Ok(Some(token)) => token,
            // The reader guarantees an open item is closed before the input ends.
            Ok(None) => return Ok(set),
            Err(error) => return Err(walk.stopped(tokens, error, None, set)),
        };
        match token {
            Token::Element { header, .. } if is_sequence(&header) => {
                // Items inherit this data set's Specific Character Set (PS3.3 §C.12.1.1.2);
                // (0008,0005) sorts before any sequence a data set can hold, so it is in `set`.
                let character_set = set.character_set();
                let (items, stop) = split(walk.within(PathStep::Tag(header.tag), |walk| {
                    read_items(tokens, character_set, walk)
                }));
                set.insert(
                    DataElement::new(header.tag, header.vr, Value::Sequence(items))
                        .with_sequence_length(Some(length_form(header.length))),
                );
                if let Some(stop) = stop {
                    return Err(Stopped { partial: set, stop });
                }
            }
            Token::Element { header, .. } if header.length == Length::Undefined => {
                // The reader admits undefined length only for sequences and Pixel Data.
                let (data, stop) = split(walk.within(PathStep::Tag(header.tag), |walk| {
                    read_encapsulated(tokens, walk)
                }));
                set.insert(DataElement::new(
                    header.tag,
                    header.vr,
                    Value::Encapsulated(data),
                ));
                if let Some(stop) = stop {
                    return Err(Stopped { partial: set, stop });
                }
            }
            Token::Element { offset, header } => {
                let here = PathStep::Tag(header.tag);
                walk.take_warnings(tokens, here);
                match tokens.read_value_le() {
                    Ok(value) => {
                        set.insert(DataElement::bytes(header.tag, header.vr, value));
                    }
                    Err(error) => {
                        let stop = walk.stop(error.into(), Some(here), offset);
                        return Err(Stopped::new(set, stop));
                    }
                }
            }
            Token::ItemEnd { .. } if in_item.is_some() => return Ok(set),
            Token::ItemStart { .. }
            | Token::ItemEnd { .. }
            | Token::SequenceEnd { .. }
            | Token::OffsetTable { .. }
            | Token::Fragment { .. } => {
                return Err(unexpected(tokens, walk, token.offset(), None, set));
            }
        }
    }
}

/// Reads the offset table and fragments of encapsulated Pixel Data whose element token was just
/// yielded, up to its end (PS3.5 Annex A.4).
fn read_encapsulated<'a>(
    tokens: &mut TokenReader<'a>,
    walk: &mut Walk<'_, '_>,
) -> Result<EncapsulatedPixelData<'a>, Stopped<EncapsulatedPixelData<'a>>> {
    let mut data = EncapsulatedPixelData::default();
    // The items read so far: the Basic Offset Table, item 0, and the fragments after it.
    let mut items = 0;
    loop {
        let token = match tokens.next_token() {
            Ok(Some(token)) => token,
            Ok(None) => {
                return Err(unexpected(tokens, walk, tokens.position(), None, data));
            }
            Err(error) => return Err(walk.stopped(tokens, error, Some(items), data)),
        };
        match token {
            Token::OffsetTable { offset, .. } => {
                let here = PathStep::Item(items);
                walk.take_warnings(tokens, here);
                items += 1;
                let table = match tokens.read_value() {
                    Ok(table) => table,
                    Err(error) => {
                        let stop = walk.stop(error.into(), Some(here), offset);
                        return Err(Stopped::new(data, stop));
                    }
                };
                // Table A.4-1: 32-bit unsigned little-endian byte offsets, one per frame.
                if table.len() % 4 == 0 {
                    data.offset_table = table
                        .chunks_exact(4)
                        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                } else {
                    // Read past, the table stays empty: what an encoder that does not fill it
                    // in writes, which leaves the frames to be found from the fragments.
                    let error = ParseError::InvalidOffsetTable { offset };
                    if let Err(stop) = walk.read_past(error, here, offset) {
                        return Err(Stopped::new(data, stop));
                    }
                }
            }
            Token::Fragment { offset, .. } => {
                let here = PathStep::Item(items);
                walk.take_warnings(tokens, here);
                items += 1;
                match tokens.read_value() {
                    Ok(fragment) => data.fragments.push(Cow::Borrowed(fragment)),
                    Err(error) => {
                        let stop = walk.stop(error.into(), Some(here), offset);
                        return Err(Stopped::new(data, stop));
                    }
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
fn read_items<'a>(
    tokens: &mut TokenReader<'a>,
    character_set: SpecificCharacterSet,
    walk: &mut Walk<'_, '_>,
) -> Result<Vec<Dataset<'a>>, Stopped<Vec<Dataset<'a>>>> {
    let mut items = Vec::new();
    loop {
        let token = match tokens.next_token() {
            Ok(Some(token)) => token,
            Ok(None) => {
                return Err(unexpected(tokens, walk, tokens.position(), None, items));
            }
            Err(error) => return Err(walk.stopped(tokens, error, Some(items.len()), items)),
        };
        match token {
            Token::ItemStart { length, .. } => {
                let (mut item, stop) = split(walk.within(PathStep::Item(items.len()), |walk| {
                    read_dataset(tokens, Some(character_set), walk)
                }));
                item.set_item_length(Some(length_form(length)));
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
fn unexpected<T>(
    tokens: &TokenReader<'_>,
    walk: &Walk<'_, '_>,
    offset: u64,
    next_item: Option<usize>,
    partial: T,
) -> Stopped<T> {
    let step = walk.step_at(tokens, offset, next_item);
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
