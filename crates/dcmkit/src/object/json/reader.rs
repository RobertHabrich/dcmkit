//! A pull reader of JSON text (RFC 8259), for decoding the DICOM JSON Model.
//!
//! The decoder asks for the value it expects next — an object, an array, a string, a number —
//! after [peeking](Reader::peek) at what kind of value comes; nothing is read into a generic tree.
//! So nothing here recurses: the reader keeps no state but its place in the text, and
//! [`skip_value`](Reader::skip_value) walks nested containers with a stack on the heap. Numbers are
//! handed out as their lexeme, so that no digit is lost to a binary floating-point type.
//!
//! The text comes from a [`Source`]: [`Slice`], a `&str` held whole, from which strings and numbers
//! are borrowed, or [`Stream`], an [`io::Read`] read through a buffer of a fixed size, from which
//! they are copied, one at a time. Both are read by the same code, so that they fail alike, but
//! for the text of a string, which each source scans its own way ([`Source::plain`]); the line and
//! column of an error are counted as the text is read. A string or number the decoder does not
//! keep, such as a key, is [lent](Reader::string_in) to it rather than copied out of a [`Slice`].
//!
//! Input is untrusted: every defect is a [`SyntaxError`] at a line and column, never a panic. The
//! bytes are checked to be UTF-8 as they are read (RFC 8259 §8.1; RFC 3629 §4), which those of a
//! [`Slice`] always are, and those of a [`Stream`] need not be: the text of a string once, as it
//! is scanned, and the rest a character at a time, where it is not ASCII.

use std::borrow::Cow;
use std::io::{self, Read};
use std::rc::Rc;

use super::decode::{DecodeError, JsonKind, SyntaxError};

/// The UTF-8 encoding of the byte order mark U+FEFF.
const BYTE_ORDER_MARK: &[u8] = "\u{FEFF}".as_bytes();

/// The size of the buffer a [`Stream`] reads into.
pub(super) const BUFFER_SIZE: usize = 64 * 1024;

/// A place in the text: its line and column, both from 1, the column in characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Position {
    pub(super) line: usize,
    pub(super) column: usize,
}

/// The error `reason` at `at`.
const fn error_at(at: Position, reason: SyntaxError) -> DecodeError {
    DecodeError::Syntax {
        line: at.line,
        column: at.column,
        reason,
    }
}

/// Where the bytes of the text come from.
///
/// Besides reading on, a source scans the text of strings, and keeps two kinds of text it has
/// read: a *token*, the text of a number, and a *capture*, a whole value, which it can
/// [replay](Self::replay) — read again, before going on where it was.
pub(super) trait Source<'t> {
    /// A captured value, to replay.
    type Captured;

    /// The unread bytes at hand, reading more if none are; empty only at the end of the text (or
    /// of the replayed value).
    fn fill(&mut self) -> Result<&[u8], DecodeError>;

    /// Consumes the first `n` bytes of what [`fill`](Self::fill) returned.
    fn consume(&mut self, n: usize);

    /// Whether the unread text starts with `prefix`, which is a few bytes long; only called
    /// before anything is read.
    fn starts_with(&mut self, prefix: &[u8]) -> Result<bool, DecodeError>;

    /// Reads the text of a string up to its closing quote or its next escape, which it returns
    /// and leaves unread, handing the text to `sink` in pieces of whole characters and moving
    /// `at` past them. It fails at a control character, which must be escaped (RFC 8259 §7), at
    /// bytes that are not UTF-8, and at the end of the text.
    fn plain(&mut self, at: &mut Position, sink: &mut impl FnMut(&str)) -> Result<u8, DecodeError>;

    /// What [`plain`](Self::plain) reads, as one piece borrowed from the text, if the source
    /// holds it whole; `None`, having read nothing, if it does not.
    fn lend_plain(&mut self, at: &mut Position) -> Result<Option<(&'t str, u8)>, DecodeError>;

    /// Starts a token at the current position.
    fn begin_token(&mut self);

    /// The text consumed since [`begin_token`](Self::begin_token), or `None` if it is not UTF-8.
    fn end_token(&mut self) -> Option<Cow<'t, str>>;

    /// What `f` makes of the text consumed since [`begin_token`](Self::begin_token), lent for
    /// the call, or `None` if it is not UTF-8.
    fn end_token_with<R>(&mut self, f: impl FnOnce(&str) -> R) -> Option<R>;

    /// Starts a capture at the current position.
    fn begin_capture(&mut self);

    /// The text consumed since [`begin_capture`](Self::begin_capture).
    fn end_capture(&mut self) -> Self::Captured;

    /// Reads `captured` from its start, until [`end_replay`](Self::end_replay).
    fn replay(&mut self, captured: Self::Captured);

    /// Goes back to where the reading was when [`replay`](Self::replay) was called.
    fn end_replay(&mut self);
}

/// JSON text held whole, which tokens are borrowed from, and a capture is the offset of.
pub(super) struct Slice<'t> {
    text: &'t str,
    /// The offset of the next byte to read; always on a character boundary.
    pos: usize,
    token: usize,
    capture: usize,
    /// Where to go back to after each replay, innermost last.
    resume: Vec<usize>,
}

impl<'t> Slice<'t> {
    /// The source of `text`.
    pub(super) const fn new(text: &'t str) -> Self {
        Self {
            text,
            pos: 0,
            token: 0,
            capture: 0,
            resume: Vec::new(),
        }
    }
}

impl<'t> Source<'t> for Slice<'t> {
    type Captured = usize;

    fn fill(&mut self) -> Result<&[u8], DecodeError> {
        Ok(self.text.as_bytes().get(self.pos..).unwrap_or_default())
    }

    fn consume(&mut self, n: usize) {
        self.pos = self.pos.saturating_add(n).min(self.text.len());
    }

    fn starts_with(&mut self, prefix: &[u8]) -> Result<bool, DecodeError> {
        Ok(self.fill()?.starts_with(prefix))
    }

    fn plain(&mut self, at: &mut Position, sink: &mut impl FnMut(&str)) -> Result<u8, DecodeError> {
        let (run, stop) = self
            .lend_plain(at)?
            .ok_or_else(|| error_at(*at, SyntaxError::InvalidUtf8))?;
        sink(run);
        Ok(stop)
    }

    fn lend_plain(&mut self, at: &mut Position) -> Result<Option<(&'t str, u8)>, DecodeError> {
        // UTF-8 already: the run ends at the first quote, reverse solidus or control character,
        // which are ASCII, and so on a character boundary.
        let rest = self.text.get(self.pos..).unwrap_or_default();
        let end = stop_at(rest.as_bytes());
        let run = rest.get(..end.unwrap_or(rest.len())).unwrap_or_default();
        at.column += characters(run);
        self.pos += run.len();
        match end.and_then(|end| rest.as_bytes().get(end)) {
            Some(&stop @ (b'"' | b'\\')) => Ok(Some((run, stop))),
            Some(_) => Err(error_at(*at, SyntaxError::ControlCharacter)),
            None => Err(error_at(*at, SyntaxError::UnexpectedEnd)),
        }
    }

    fn begin_token(&mut self) {
        self.token = self.pos;
    }

    fn end_token(&mut self) -> Option<Cow<'t, str>> {
        self.text.get(self.token..self.pos).map(Cow::Borrowed)
    }

    fn end_token_with<R>(&mut self, f: impl FnOnce(&str) -> R) -> Option<R> {
        self.text.get(self.token..self.pos).map(f)
    }

    fn begin_capture(&mut self) {
        self.capture = self.pos;
    }

    fn end_capture(&mut self) -> usize {
        self.capture
    }

    fn replay(&mut self, captured: usize) {
        self.resume.push(self.pos);
        self.pos = captured;
    }

    fn end_replay(&mut self) {
        if let Some(pos) = self.resume.pop() {
            self.pos = pos;
        }
    }
}

/// JSON text read from an [`io::Read`] through a buffer of [`BUFFER_SIZE`] bytes. Tokens and
/// captures are copied out of the buffer before it is refilled.
///
/// It owns its reader `I`, so that a reading that outlives a call, as the results of an array do,
/// can hold it. All but the reader is a [`Buffered`], which is not generic, and is lent the reader
/// to read more: the reading is compiled once, whatever the reader.
pub(super) struct Stream<I> {
    reader: I,
    buffered: Buffered,
}

/// The state of a [`Stream`] but its reader.
struct Buffered {
    buffer: Box<[u8]>,
    /// The unread bytes are `buffer[start..end]`.
    start: usize,
    end: usize,
    /// The reader has returned the end of its bytes, and is not read again.
    eof: bool,
    /// The captures being replayed, innermost last; they are read instead of the buffer.
    replays: Vec<Replay>,
    token: Option<Mark>,
    capture: Option<Mark>,
}

/// A captured value of a [`Stream`]: `bytes[pos..end]` are still to read.
pub(super) struct Replay {
    bytes: Rc<[u8]>,
    pos: usize,
    end: usize,
}

/// Where a token or capture of a [`Stream`] starts.
struct Mark {
    /// How many replays were in progress: none if it is in the buffer, else it is in the
    /// innermost one.
    depth: usize,
    /// Its start in the buffer, or in the replayed bytes.
    start: usize,
    /// Its bytes the buffer held before it was refilled.
    spilled: Vec<u8>,
}

impl<I: Read> Stream<I> {
    /// The source of the bytes `reader` reads.
    pub(super) fn new(reader: I) -> Self {
        Self {
            reader,
            buffered: Buffered {
                buffer: vec![0; BUFFER_SIZE].into_boxed_slice(),
                start: 0,
                end: 0,
                eof: false,
                replays: Vec::new(),
                token: None,
                capture: None,
            },
        }
    }
}

impl Buffered {
    /// Reads more bytes into the buffer, emptying it first if all of it is read: whether any
    /// came.
    fn read_more(&mut self, reader: &mut dyn Read) -> Result<bool, DecodeError> {
        if self.start == self.end {
            for mark in [&mut self.token, &mut self.capture].into_iter().flatten() {
                if mark.depth == 0 {
                    mark.spilled.extend_from_slice(
                        self.buffer.get(mark.start..self.end).unwrap_or_default(),
                    );
                    mark.start = 0;
                }
            }
            self.start = 0;
            self.end = 0;
        }
        let Some(free) = self
            .buffer
            .get_mut(self.end..)
            .filter(|free| !free.is_empty())
        else {
            return Ok(false);
        };
        loop {
            match reader.read(free) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(false);
                }
                Ok(n) => {
                    // A reader that claims more than it was given is not believed.
                    self.end += n.min(free.len());
                    return Ok(true);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(DecodeError::Io(error)),
            }
        }
    }

    /// A mark at the current position.
    fn mark(&self) -> Mark {
        Mark {
            depth: self.replays.len(),
            start: self.replays.last().map_or(self.start, |top| top.pos),
            spilled: Vec::new(),
        }
    }

    /// The bytes consumed since `mark`.
    fn marked(&self, mark: Mark) -> Vec<u8> {
        let Mark {
            depth,
            start,
            mut spilled,
        } = mark;
        if depth != self.replays.len() {
            // A replay began or ended within the token or capture, which the reader never does.
            return spilled;
        }
        let rest = match self.replays.last() {
            Some(top) => top.bytes.get(start..top.pos),
            None => self.buffer.get(start..self.start),
        };
        spilled.extend_from_slice(rest.unwrap_or_default());
        spilled
    }

    /// [`Source::fill`], reading from `reader`.
    fn fill(&mut self, reader: &mut dyn Read) -> Result<&[u8], DecodeError> {
        if self.replays.is_empty() {
            if self.start == self.end && !self.eof {
                self.read_more(reader)?;
            }
            return Ok(self.buffer.get(self.start..self.end).unwrap_or_default());
        }
        Ok(self
            .replays
            .last()
            .and_then(|top| top.bytes.get(top.pos..top.end))
            .unwrap_or_default())
    }

    /// [`Source::consume`].
    fn consume(&mut self, n: usize) {
        match self.replays.last_mut() {
            Some(top) => top.pos = top.pos.saturating_add(n).min(top.end),
            None => self.start = self.start.saturating_add(n).min(self.end),
        }
    }

    /// [`Source::starts_with`], reading from `reader`.
    fn starts_with(&mut self, reader: &mut dyn Read, prefix: &[u8]) -> Result<bool, DecodeError> {
        while self.end - self.start < prefix.len() && !self.eof {
            if !self.read_more(reader)? {
                break;
            }
        }
        Ok(self
            .buffer
            .get(self.start..self.end)
            .is_some_and(|unread| unread.starts_with(prefix)))
    }

    /// [`Source::plain`], reading from `reader`.
    fn plain(
        &mut self,
        reader: &mut dyn Read,
        at: &mut Position,
        sink: &mut impl FnMut(&str),
    ) -> Result<u8, DecodeError> {
        // A character the bytes at hand end within, completed from the next ones.
        let mut carried = Carried::default();
        loop {
            let chunk = self.fill(reader)?;
            if carried.utf8.pending() {
                // The column only moves past a character once it is complete, so `at` is where
                // an incomplete one starts.
                let Some(&byte) = chunk.first() else {
                    return Err(error_at(*at, SyntaxError::InvalidUtf8));
                };
                self.consume(1);
                match carried.push(byte) {
                    Step::Char => {
                        let text = carried.text();
                        sink(text.ok_or_else(|| error_at(*at, SyntaxError::InvalidUtf8))?);
                        at.column += 1;
                        carried = Carried::default();
                    }
                    Step::More => {}
                    Step::Invalid => return Err(error_at(*at, SyntaxError::InvalidUtf8)),
                }
                continue;
            }
            if chunk.is_empty() {
                return Err(error_at(*at, SyntaxError::UnexpectedEnd));
            }
            // A quote, a reverse solidus or a control character is never a byte of a character
            // of more than one, so the run before the first is checked whole.
            let end = stop_at(chunk);
            let stop = end.and_then(|end| chunk.get(end)).copied();
            let run = chunk.get(..end.unwrap_or(chunk.len())).unwrap_or_default();
            let (valid, rest) = match std::str::from_utf8(run) {
                Ok(text) => (text, None),
                Err(error) => {
                    let (valid, rest) = run.split_at(error.valid_up_to());
                    // A character cut short by the end of the bytes at hand, not by a stop,
                    // is carried to the next fill, which may complete it.
                    let cut = error.error_len().is_none() && stop.is_none();
                    let text = std::str::from_utf8(valid).unwrap_or_default();
                    (text, Some(cut.then_some(rest)))
                }
            };
            at.column += characters(valid);
            sink(valid);
            let n = valid.len();
            match rest {
                Some(Some(rest)) => {
                    for &byte in rest {
                        carried.push(byte);
                    }
                    let n = run.len();
                    self.consume(n);
                    continue;
                }
                Some(None) => return Err(error_at(*at, SyntaxError::InvalidUtf8)),
                None => {}
            }
            self.consume(n);
            match stop {
                Some(byte @ (b'"' | b'\\')) => return Ok(byte),
                Some(_) => return Err(error_at(*at, SyntaxError::ControlCharacter)),
                None => {}
            }
        }
    }

    /// [`Source::end_token_with`].
    fn end_token_with<R>(&mut self, f: impl FnOnce(&str) -> R) -> Option<R> {
        let mark = self.token.take()?;
        if mark.spilled.is_empty() && mark.depth == self.replays.len() {
            // All of it is at hand, and lent rather than copied.
            let bytes = match self.replays.last() {
                Some(top) => top.bytes.get(mark.start..top.pos),
                None => self.buffer.get(mark.start..self.start),
            };
            return std::str::from_utf8(bytes.unwrap_or_default()).ok().map(f);
        }
        std::str::from_utf8(&self.marked(mark)).ok().map(f)
    }

    /// [`Source::end_capture`].
    fn end_capture(&mut self) -> Replay {
        let mark = self.capture.take().unwrap_or_else(|| self.mark());
        match self.replays.last() {
            // Within a replay, the capture is a part of its bytes, and shares them.
            Some(top) if mark.depth == self.replays.len() => Replay {
                bytes: Rc::clone(&top.bytes),
                pos: mark.start.min(top.pos),
                end: top.pos,
            },
            _ => {
                let bytes: Rc<[u8]> = self.marked(mark).into();
                Replay {
                    end: bytes.len(),
                    bytes,
                    pos: 0,
                }
            }
        }
    }
}

impl<'t, I: Read> Source<'t> for Stream<I> {
    type Captured = Replay;

    fn fill(&mut self) -> Result<&[u8], DecodeError> {
        self.buffered.fill(&mut self.reader)
    }

    fn consume(&mut self, n: usize) {
        self.buffered.consume(n);
    }

    fn starts_with(&mut self, prefix: &[u8]) -> Result<bool, DecodeError> {
        self.buffered.starts_with(&mut self.reader, prefix)
    }

    fn plain(&mut self, at: &mut Position, sink: &mut impl FnMut(&str)) -> Result<u8, DecodeError> {
        self.buffered.plain(&mut self.reader, at, sink)
    }

    fn lend_plain(&mut self, _at: &mut Position) -> Result<Option<(&'t str, u8)>, DecodeError> {
        Ok(None)
    }

    fn begin_token(&mut self) {
        self.buffered.token = Some(self.buffered.mark());
    }

    fn end_token(&mut self) -> Option<Cow<'t, str>> {
        let mark = self.buffered.token.take()?;
        String::from_utf8(self.buffered.marked(mark))
            .ok()
            .map(Cow::Owned)
    }

    fn end_token_with<R>(&mut self, f: impl FnOnce(&str) -> R) -> Option<R> {
        self.buffered.end_token_with(f)
    }

    fn begin_capture(&mut self) {
        self.buffered.capture = Some(self.buffered.mark());
    }

    fn end_capture(&mut self) -> Replay {
        self.buffered.end_capture()
    }

    fn replay(&mut self, captured: Replay) {
        self.buffered.replays.push(captured);
    }

    fn end_replay(&mut self) {
        self.buffered.replays.pop();
    }
}

/// A value read on and kept by [`Reader::capture_value`], to [replay](Reader::replay).
pub(super) struct Captured<C> {
    at: Position,
    source: C,
}

/// The check of UTF-8 (RFC 3629 §4) one byte at a time: the continuation bytes the character
/// being read still needs, and the range the next one must be in.
#[derive(Default)]
struct Utf8 {
    needed: u8,
    low: u8,
    high: u8,
}

/// What a byte is to [`Utf8`].
enum Step {
    /// The last byte of a character.
    Char,
    /// A byte of a character that needs more.
    More,
    /// Not UTF-8.
    Invalid,
}

impl Utf8 {
    /// Whether a character is begun and not complete.
    const fn pending(&self) -> bool {
        self.needed > 0
    }

    /// Takes the next byte (RFC 3629 §4, the syntax of `UTF8-char`).
    const fn step(&mut self, byte: u8) -> Step {
        if self.needed == 0 {
            let (needed, low, high) = match byte {
                0x00..=0x7F => return Step::Char,
                0xC2..=0xDF => (1, 0x80, 0xBF),
                0xE0 => (2, 0xA0, 0xBF),
                0xE1..=0xEC | 0xEE..=0xEF => (2, 0x80, 0xBF),
                0xED => (2, 0x80, 0x9F),
                0xF0 => (3, 0x90, 0xBF),
                0xF1..=0xF3 => (3, 0x80, 0xBF),
                0xF4 => (3, 0x80, 0x8F),
                _ => return Step::Invalid,
            };
            *self = Self { needed, low, high };
            Step::More
        } else if self.low <= byte && byte <= self.high {
            self.needed -= 1;
            self.low = 0x80;
            self.high = 0xBF;
            if self.needed == 0 {
                Step::Char
            } else {
                Step::More
            }
        } else {
            Step::Invalid
        }
    }
}

/// A character of a string read a byte at a time, as the end of the bytes at hand splits it.
#[derive(Default)]
struct Carried {
    utf8: Utf8,
    bytes: [u8; 4],
    length: usize,
}

impl Carried {
    /// Takes the next byte of the character.
    fn push(&mut self, byte: u8) -> Step {
        if let Some(slot) = self.bytes.get_mut(self.length) {
            *slot = byte;
            self.length += 1;
        }
        self.utf8.step(byte)
    }

    /// The character, once [`push`](Self::push) has said it is complete.
    fn text(&self) -> Option<&str> {
        std::str::from_utf8(self.bytes.get(..self.length)?).ok()
    }
}

/// Whether `byte` ends the plain text of a string: a quote, a reverse solidus, or a control
/// character, which must be escaped (RFC 8259 §7).
const fn is_stop(byte: u8) -> bool {
    byte == b'"' || byte == b'\\' || byte < 0x20
}

/// The offset of the first byte of `bytes` that [ends the plain text](is_stop) of a string.
fn stop_at(bytes: &[u8]) -> Option<usize> {
    bytes.iter().position(|&byte| is_stop(byte))
}

/// The number of characters of `text`, by which the column moves past it.
fn characters(text: &str) -> usize {
    // Most often all of them ASCII, which is quicker to check than to count.
    if text.is_ascii() {
        text.len()
    } else {
        text.chars().count()
    }
}

/// The reading of JSON text from a [`Source`].
pub(super) struct Reader<S> {
    source: S,
    /// The place of the next byte to read.
    at: Position,
    /// Where to go back to after each replay, innermost last.
    resume: Vec<Position>,
    /// The text of the last string [lent](Self::string_in) that was not lent from the source.
    scratch: String,
}

impl<'t, S: Source<'t>> Reader<S> {
    /// A reader at the start of `source`. A leading byte order mark is skipped, which RFC 8259
    /// §8.1 lets a parser do; it is a character of the first line all the same.
    pub(super) fn new(mut source: S) -> Result<Self, DecodeError> {
        let mut at = Position { line: 1, column: 1 };
        if source.starts_with(BYTE_ORDER_MARK)? {
            source.consume(BYTE_ORDER_MARK.len());
            at.column += 1;
        }
        Ok(Self {
            source,
            at,
            resume: Vec::new(),
            scratch: String::new(),
        })
    }

    fn byte(&mut self) -> Result<Option<u8>, DecodeError> {
        Ok(self.source.fill()?.first().copied())
    }

    /// Consumes the byte [`byte`](Self::byte) returned, an ASCII character other than a line
    /// feed.
    fn bump(&mut self) {
        self.source.consume(1);
        self.at.column += 1;
    }

    /// The error for the character at the current position: an unexpected one, the end, or
    /// bytes that are not UTF-8. It reads the character: nothing is read after an error.
    fn unexpected(&mut self) -> DecodeError {
        let at = self.at;
        match self.next_char() {
            Ok(Some(found)) => error_at(at, SyntaxError::Unexpected { found }),
            Ok(None) => error_at(at, SyntaxError::UnexpectedEnd),
            Err(error) => error,
        }
    }

    /// Reads the character at the current position, or `None` at the end.
    fn next_char(&mut self) -> Result<Option<char>, DecodeError> {
        let at = self.at;
        let invalid = || error_at(at, SyntaxError::InvalidUtf8);
        let mut utf8 = Utf8::default();
        let mut bytes = [0; 4];
        for (count, slot) in bytes.iter_mut().enumerate() {
            let Some(byte) = self.byte()? else {
                return if count == 0 { Ok(None) } else { Err(invalid()) };
            };
            *slot = byte;
            self.source.consume(1);
            match utf8.step(byte) {
                Step::Char => {
                    return std::str::from_utf8(bytes.get(..=count).unwrap_or_default())
                        .ok()
                        .and_then(|text| text.chars().next())
                        .map(Some)
                        .ok_or_else(invalid);
                }
                Step::More => {}
                Step::Invalid => return Err(invalid()),
            }
        }
        Err(invalid())
    }

    /// Skips the insignificant whitespace of RFC 8259 §2.
    fn skip_whitespace(&mut self) -> Result<(), DecodeError> {
        loop {
            let chunk = self.source.fill()?;
            if !matches!(chunk.first(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                // Most often, as between the tokens of compact JSON.
                return Ok(());
            }
            let length = chunk.len();
            let mut n = 0;
            for &byte in chunk {
                match byte {
                    b'\n' => {
                        self.at.line += 1;
                        self.at.column = 1;
                    }
                    b' ' | b'\t' | b'\r' => self.at.column += 1,
                    _ => break,
                }
                n += 1;
            }
            self.source.consume(n);
            if n == 0 || n < length {
                return Ok(());
            }
        }
    }

    /// Consumes `expected` after whitespace, or fails at what is there instead.
    fn expect(&mut self, expected: u8) -> Result<(), DecodeError> {
        self.skip_whitespace()?;
        if self.byte()? == Some(expected) {
            self.bump();
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    /// The kind of the next value, without reading it; fails if no value starts there.
    pub(super) fn peek(&mut self) -> Result<JsonKind, DecodeError> {
        self.skip_whitespace()?;
        Ok(match self.byte()? {
            Some(b'{') => JsonKind::Object,
            Some(b'[') => JsonKind::Array,
            Some(b'"') => JsonKind::String,
            Some(b'-' | b'0'..=b'9') => JsonKind::Number,
            Some(b't' | b'f') => JsonKind::Boolean,
            Some(b'n') => JsonKind::Null,
            _ => return Err(self.unexpected()),
        })
    }

    /// Reads the `{` that opens an object; [`next_key`](Self::next_key) reads its members.
    pub(super) fn begin_object(&mut self) -> Result<(), DecodeError> {
        self.expect(b'{')
    }

    /// The place of the next value, after the whitespace before it: where it starts, if one
    /// does.
    pub(super) fn position(&mut self) -> Result<Position, DecodeError> {
        self.skip_whitespace()?;
        Ok(self.at)
    }

    /// Reads up to the value of the next member of an object, returning what `name` makes of its
    /// name, [lent](Self::string_in) for the call, and the place of the name's opening quote, or
    /// reads the closing `}` and returns `None`. `first` is `true` before the first member, and
    /// is cleared.
    pub(super) fn next_key<R>(
        &mut self,
        first: &mut bool,
        name: impl FnOnce(&str) -> R,
    ) -> Result<Option<(R, Position)>, DecodeError> {
        self.skip_whitespace()?;
        match self.byte()? {
            Some(b'}') => {
                self.bump();
                return Ok(None);
            }
            Some(b',') if !*first => self.bump(),
            _ if *first => {}
            _ => return Err(self.unexpected()),
        }
        *first = false;
        self.skip_whitespace()?;
        if self.byte()? != Some(b'"') {
            return Err(self.unexpected());
        }
        let at = self.at;
        let key = self.string_in(name)?;
        self.expect(b':')?;
        Ok(Some((key, at)))
    }

    /// Reads the `[` that opens an array; [`next_item`](Self::next_item) reads its values.
    pub(super) fn begin_array(&mut self) -> Result<(), DecodeError> {
        self.expect(b'[')
    }

    /// Reads up to the next value of an array and returns `true`, or reads the closing `]` and
    /// returns `false`. `first` is `true` before the first value, and is cleared.
    pub(super) fn next_item(&mut self, first: &mut bool) -> Result<bool, DecodeError> {
        self.skip_whitespace()?;
        match self.byte()? {
            Some(b']') => {
                self.bump();
                return Ok(false);
            }
            Some(b',') if !*first => self.bump(),
            _ if *first => {}
            _ => return Err(self.unexpected()),
        }
        *first = false;
        Ok(true)
    }

    /// Reads a string (RFC 8259 §7), borrowed from a [`Slice`] unless it has escapes.
    pub(super) fn string(&mut self) -> Result<Cow<'t, str>, DecodeError> {
        self.expect(b'"')?;
        let mut text = String::new();
        if let Some((run, stop)) = self.source.lend_plain(&mut self.at)? {
            if stop == b'"' {
                self.bump();
                return Ok(Cow::Borrowed(run));
            }
            text.push_str(run);
        } else if self.plain_into(&mut text)? == b'"' {
            self.bump();
            return Ok(Cow::Owned(text));
        }
        self.escaped(&mut text)?;
        Ok(Cow::Owned(text))
    }

    /// Reads a string (RFC 8259 §7) as [`string`](Self::string) does, and returns what `f` makes
    /// of it, lent for the call: a string not to keep, such as a key, is not copied out of a
    /// [`Slice`], and only into a buffer the reader keeps out of a [`Stream`].
    pub(super) fn string_in<R>(&mut self, f: impl FnOnce(&str) -> R) -> Result<R, DecodeError> {
        self.expect(b'"')?;
        let mut text = std::mem::take(&mut self.scratch);
        text.clear();
        if let Some((run, stop)) = self.source.lend_plain(&mut self.at)? {
            if stop == b'"' {
                self.bump();
                self.scratch = text;
                return Ok(f(run));
            }
            text.push_str(run);
            self.escaped(&mut text)?;
        } else if self.plain_into(&mut text)? == b'"' {
            self.bump();
        } else {
            self.escaped(&mut text)?;
        }
        let made = f(&text);
        self.scratch = text;
        Ok(made)
    }

    /// Reads the text of a string up to its closing quote or next escape, which it returns and
    /// leaves unread, appending it to `text`.
    fn plain_into(&mut self, text: &mut String) -> Result<u8, DecodeError> {
        self.source
            .plain(&mut self.at, &mut |piece| text.push_str(piece))
    }

    /// Reads the rest of a string from an escape, which comes next, appending its text to
    /// `text`, escapes decoded, and reads its closing quote.
    fn escaped(&mut self, text: &mut String) -> Result<(), DecodeError> {
        loop {
            text.push(self.escape()?);
            if self.plain_into(text)? == b'"' {
                self.bump();
                return Ok(());
            }
        }
    }

    /// Reads a string (RFC 8259 §7) without holding it: `sink` gets its text, escapes decoded,
    /// in pieces as they are read.
    pub(super) fn string_with(&mut self, sink: &mut impl FnMut(&[u8])) -> Result<(), DecodeError> {
        self.expect(b'"')?;
        while self
            .source
            .plain(&mut self.at, &mut |piece| sink(piece.as_bytes()))?
            == b'\\'
        {
            let c = self.escape()?;
            sink(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        self.bump();
        Ok(())
    }

    /// Reads one escape sequence, the reverse solidus included, and returns its character; a
    /// UTF-16 surrogate pair is two `\u` escapes (RFC 8259 §7).
    fn escape(&mut self) -> Result<char, DecodeError> {
        let at = self.at;
        self.bump(); // the reverse solidus
        let c = match self.byte()? {
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                self.bump();
                let unit = self.hex4(at)?;
                return match unit {
                    0xD800..=0xDBFF => {
                        if self.byte()? != Some(b'\\') {
                            return Err(error_at(at, SyntaxError::LoneSurrogate));
                        }
                        self.bump();
                        if self.byte()? != Some(b'u') {
                            return Err(error_at(at, SyntaxError::LoneSurrogate));
                        }
                        self.bump();
                        let low = self.hex4(at)?;
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Err(error_at(at, SyntaxError::LoneSurrogate));
                        }
                        let code = 0x1_0000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                        char::from_u32(code).ok_or(error_at(at, SyntaxError::LoneSurrogate))
                    }
                    0xDC00..=0xDFFF => Err(error_at(at, SyntaxError::LoneSurrogate)),
                    _ => char::from_u32(unit).ok_or(error_at(at, SyntaxError::InvalidEscape)),
                };
            }
            _ => return Err(error_at(at, SyntaxError::InvalidEscape)),
        };
        self.bump();
        Ok(c)
    }

    /// Four hexadecimal digits of a `\u` escape that starts at `at`.
    fn hex4(&mut self, at: Position) -> Result<u32, DecodeError> {
        let mut unit = 0;
        for _ in 0..4 {
            let digit = self
                .byte()?
                .and_then(|byte| char::from(byte).to_digit(16))
                .ok_or(error_at(at, SyntaxError::InvalidEscape))?;
            unit = unit * 16 + digit;
            self.bump();
        }
        Ok(unit)
    }

    /// Reads a number (RFC 8259 §6) and returns its lexeme, unconverted.
    pub(super) fn number(&mut self) -> Result<Cow<'t, str>, DecodeError> {
        let start = self.lexeme()?;
        self.source
            .end_token()
            .ok_or(error_at(start, SyntaxError::InvalidNumber))
    }

    /// Reads a number (RFC 8259 §6) and returns what `f` makes of its lexeme, lent for the
    /// call.
    pub(super) fn number_in<R>(&mut self, f: impl FnOnce(&str) -> R) -> Result<R, DecodeError> {
        let start = self.lexeme()?;
        self.source
            .end_token_with(f)
            .ok_or(error_at(start, SyntaxError::InvalidNumber))
    }

    /// Reads the lexeme of a number as the source's token, and returns where it starts.
    fn lexeme(&mut self) -> Result<Position, DecodeError> {
        self.skip_whitespace()?;
        let start = self.at;
        let invalid = || error_at(start, SyntaxError::InvalidNumber);
        self.source.begin_token();
        if self.byte()? == Some(b'-') {
            self.bump();
        }
        match self.byte()? {
            Some(b'0') => self.bump(),
            Some(b'1'..=b'9') => self.digits()?,
            _ => return Err(invalid()),
        }
        if self.byte()? == Some(b'.') {
            self.bump();
            if !matches!(self.byte()?, Some(b'0'..=b'9')) {
                return Err(invalid());
            }
            self.digits()?;
        }
        if let Some(b'e' | b'E') = self.byte()? {
            self.bump();
            if let Some(b'+' | b'-') = self.byte()? {
                self.bump();
            }
            if !matches!(self.byte()?, Some(b'0'..=b'9')) {
                return Err(invalid());
            }
            self.digits()?;
        }
        Ok(start)
    }

    fn digits(&mut self) -> Result<(), DecodeError> {
        loop {
            let chunk = self.source.fill()?;
            let length = chunk.len();
            let n = chunk
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            self.source.consume(n);
            self.at.column += n;
            if n == 0 || n < length {
                return Ok(());
            }
        }
    }

    /// Reads `true`, `false` or `null`: `Some` of the boolean, or `None` for `null`.
    pub(super) fn literal(&mut self) -> Result<Option<bool>, DecodeError> {
        self.skip_whitespace()?;
        let start = self.at;
        let (found, word, value) = match self.byte()? {
            Some(b't') => ('t', "true", Some(true)),
            Some(b'f') => ('f', "false", Some(false)),
            Some(b'n') => ('n', "null", None),
            _ => return Err(self.unexpected()),
        };
        for &expected in word.as_bytes() {
            if self.byte()? != Some(expected) {
                // The word is not there: its first character is unexpected.
                return Err(error_at(start, SyntaxError::Unexpected { found }));
            }
            self.bump();
        }
        Ok(value)
    }

    /// Reads the next value, whatever it is, checking only that it is JSON. Nested containers
    /// are tracked on the heap, not the call stack, however deep they go.
    pub(super) fn skip_value(&mut self) -> Result<(), DecodeError> {
        // For each open container: whether it is an object, and whether it is still before its
        // first member.
        let mut open: Vec<(bool, bool)> = Vec::new();
        loop {
            match self.peek()? {
                JsonKind::Object => {
                    self.begin_object()?;
                    open.push((true, true));
                }
                JsonKind::Array => {
                    self.begin_array()?;
                    open.push((false, true));
                }
                JsonKind::String => {
                    self.string_with(&mut |_| {})?;
                }
                JsonKind::Number => {
                    self.number_in(|_| ())?;
                }
                JsonKind::Boolean | JsonKind::Null => {
                    self.literal()?;
                }
            }
            // Up to the next value, closing the containers that end here.
            loop {
                let Some((object, first)) = open.last_mut() else {
                    return Ok(());
                };
                let more = if *object {
                    self.next_key(first, |_| ())?.is_some()
                } else {
                    self.next_item(first)?
                };
                if more {
                    break;
                }
                open.pop();
            }
        }
    }

    /// Reads the next value, as [`skip_value`](Self::skip_value) does, and keeps it to
    /// [`replay`](Self::replay).
    pub(super) fn capture_value(&mut self) -> Result<Captured<S::Captured>, DecodeError> {
        let at = self.at;
        self.source.begin_capture();
        self.skip_value()?;
        Ok(Captured {
            at,
            source: self.source.end_capture(),
        })
    }

    /// Reads `captured` again, from its start, until [`end_replay`](Self::end_replay); errors in
    /// it are at its place in the text.
    pub(super) fn replay(&mut self, captured: Captured<S::Captured>) {
        self.resume.push(self.at);
        self.at = captured.at;
        self.source.replay(captured.source);
    }

    /// Goes back to where the reading was when [`replay`](Self::replay) was called.
    pub(super) fn end_replay(&mut self) {
        if let Some(at) = self.resume.pop() {
            self.at = at;
        }
        self.source.end_replay();
    }

    /// Bounds what the buffer of lent strings keeps between values to [`BUFFER_SIZE`] bytes, so
    /// that a long string once read is not held for the rest of the reading.
    pub(super) fn bound_scratch(&mut self) {
        if self.scratch.capacity() > BUFFER_SIZE {
            self.scratch.clear();
            self.scratch.shrink_to(BUFFER_SIZE);
        }
    }

    /// Checks that nothing but whitespace follows the top-level value (RFC 8259 §2).
    pub(super) fn finish(&mut self) -> Result<(), DecodeError> {
        self.skip_whitespace()?;
        if self.byte()?.is_some() {
            Err(self.unexpected())
        } else {
            Ok(())
        }
    }
}
