//! A pull reader of JSON text (RFC 8259), for decoding the DICOM JSON Model.
//!
//! The decoder asks for the value it expects next — an object, an array, a string, a number —
//! after [peeking](Reader::peek) at what kind of value comes; nothing is read into a generic tree.
//! So nothing here recurses: the reader keeps no state but its position, and
//! [`skip_value`](Reader::skip_value) walks nested containers with a stack on the heap. Numbers are
//! handed out as their lexeme, so that no digit is lost to a binary floating-point type.
//!
//! Input is untrusted: every defect is a [`SyntaxError`] at a line and column, never a panic.

use std::borrow::Cow;

use super::decode::{DecodeError, JsonKind, SyntaxError};

/// A position in JSON text, and the reading from there.
pub(super) struct Reader<'t> {
    text: &'t str,
    /// The byte offset of the next byte to read; always on a character boundary.
    pos: usize,
}

impl<'t> Reader<'t> {
    /// A reader at the start of `text`. A leading byte order mark is skipped, which RFC 8259 §8.1
    /// lets a parser do.
    pub(super) fn new(text: &'t str) -> Self {
        let pos = if text.starts_with('\u{FEFF}') {
            '\u{FEFF}'.len_utf8()
        } else {
            0
        };
        Self { text, pos }
    }

    /// The byte offset of the next byte to read.
    pub(super) const fn position(&self) -> usize {
        self.pos
    }

    /// Goes back (or forward) to `pos`, an offset [`position`](Self::position) gave.
    pub(super) const fn seek(&mut self, pos: usize) {
        self.pos = pos;
    }

    /// The error `reason` at byte offset `at`, with its line and column (both from 1; the column
    /// counts characters).
    fn error_at(&self, at: usize, reason: SyntaxError) -> DecodeError {
        let before = self.text.get(..at).unwrap_or(self.text);
        let line = before.matches('\n').count() + 1;
        let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
        let column = before
            .get(line_start..)
            .map_or(0, |rest| rest.chars().count())
            + 1;
        DecodeError::Syntax {
            line,
            column,
            reason,
        }
    }

    /// The error for the byte at the current position: an unexpected character, or the end.
    fn unexpected(&self) -> DecodeError {
        match self
            .text
            .get(self.pos..)
            .and_then(|rest| rest.chars().next())
        {
            Some(found) => self.error_at(self.pos, SyntaxError::Unexpected { found }),
            None => self.error_at(self.pos, SyntaxError::UnexpectedEnd),
        }
    }

    fn byte(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    /// Skips the insignificant whitespace of RFC 8259 §2.
    fn skip_whitespace(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.byte() {
            self.pos += 1;
        }
    }

    /// Consumes `expected` after whitespace, or fails at what is there instead.
    fn expect(&mut self, expected: u8) -> Result<(), DecodeError> {
        self.skip_whitespace();
        if self.byte() == Some(expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    /// The kind of the next value, without reading it; fails if no value starts there.
    pub(super) fn peek(&mut self) -> Result<JsonKind, DecodeError> {
        self.skip_whitespace();
        Ok(match self.byte() {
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

    /// Reads up to the value of the next member of an object, returning its name, or reads the
    /// closing `}` and returns `None`. `first` is `true` before the first member, and is cleared.
    pub(super) fn next_key(
        &mut self,
        first: &mut bool,
    ) -> Result<Option<Cow<'t, str>>, DecodeError> {
        self.skip_whitespace();
        match self.byte() {
            Some(b'}') => {
                self.pos += 1;
                return Ok(None);
            }
            Some(b',') if !*first => self.pos += 1,
            _ if *first => {}
            _ => return Err(self.unexpected()),
        }
        *first = false;
        self.skip_whitespace();
        if self.byte() != Some(b'"') {
            return Err(self.unexpected());
        }
        let key = self.string()?;
        self.expect(b':')?;
        Ok(Some(key))
    }

    /// Reads the `[` that opens an array; [`next_item`](Self::next_item) reads its values.
    pub(super) fn begin_array(&mut self) -> Result<(), DecodeError> {
        self.expect(b'[')
    }

    /// Reads up to the next value of an array and returns `true`, or reads the closing `]` and
    /// returns `false`. `first` is `true` before the first value, and is cleared.
    pub(super) fn next_item(&mut self, first: &mut bool) -> Result<bool, DecodeError> {
        self.skip_whitespace();
        match self.byte() {
            Some(b']') => {
                self.pos += 1;
                return Ok(false);
            }
            Some(b',') if !*first => self.pos += 1,
            _ if *first => {}
            _ => return Err(self.unexpected()),
        }
        *first = false;
        Ok(true)
    }

    /// Reads a string (RFC 8259 §7), borrowed from the text unless it has escapes.
    pub(super) fn string(&mut self) -> Result<Cow<'t, str>, DecodeError> {
        self.expect(b'"')?;
        let start = self.pos;
        let bytes = self.text.as_bytes();
        // The plain run up to the closing quote or the first escape.
        loop {
            match self.byte() {
                None => return Err(self.error_at(self.pos, SyntaxError::UnexpectedEnd)),
                Some(b'"') => {
                    let text = self.slice(start, self.pos)?;
                    self.pos += 1;
                    return Ok(Cow::Borrowed(text));
                }
                Some(b'\\') => break,
                Some(byte) if byte < 0x20 => {
                    return Err(self.error_at(self.pos, SyntaxError::ControlCharacter));
                }
                Some(_) => self.pos += 1,
            }
        }
        let mut text = String::from(self.slice(start, self.pos)?);
        loop {
            let run = self.pos;
            while let Some(&byte) = bytes.get(self.pos) {
                if byte == b'"' || byte == b'\\' || byte < 0x20 {
                    break;
                }
                self.pos += 1;
            }
            text.push_str(self.slice(run, self.pos)?);
            match self.byte() {
                None => return Err(self.error_at(self.pos, SyntaxError::UnexpectedEnd)),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(Cow::Owned(text));
                }
                Some(b'\\') => text.push(self.escape()?),
                Some(_) => return Err(self.error_at(self.pos, SyntaxError::ControlCharacter)),
            }
        }
    }

    /// `text[start..end]`; both are on character boundaries, where an ASCII byte is.
    fn slice(&self, start: usize, end: usize) -> Result<&'t str, DecodeError> {
        self.text
            .get(start..end)
            .ok_or_else(|| self.error_at(start, SyntaxError::InvalidEscape))
    }

    /// Reads one escape sequence, the reverse solidus included, and returns its character; a
    /// UTF-16 surrogate pair is two `\u` escapes (RFC 8259 §7).
    fn escape(&mut self) -> Result<char, DecodeError> {
        let at = self.pos;
        self.pos += 1; // the reverse solidus
        let c = match self.byte() {
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                self.pos += 1;
                let unit = self.hex4(at)?;
                return match unit {
                    0xD800..=0xDBFF => {
                        if self.byte() != Some(b'\\') {
                            return Err(self.error_at(at, SyntaxError::LoneSurrogate));
                        }
                        self.pos += 1;
                        if self.byte() != Some(b'u') {
                            return Err(self.error_at(at, SyntaxError::LoneSurrogate));
                        }
                        self.pos += 1;
                        let low = self.hex4(at)?;
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Err(self.error_at(at, SyntaxError::LoneSurrogate));
                        }
                        let code = 0x1_0000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                        char::from_u32(code)
                            .ok_or_else(|| self.error_at(at, SyntaxError::LoneSurrogate))
                    }
                    0xDC00..=0xDFFF => Err(self.error_at(at, SyntaxError::LoneSurrogate)),
                    _ => char::from_u32(unit)
                        .ok_or_else(|| self.error_at(at, SyntaxError::InvalidEscape)),
                };
            }
            _ => return Err(self.error_at(at, SyntaxError::InvalidEscape)),
        };
        self.pos += 1;
        Ok(c)
    }

    /// Four hexadecimal digits of a `\u` escape that starts at `at`.
    fn hex4(&mut self, at: usize) -> Result<u32, DecodeError> {
        let mut unit = 0;
        for _ in 0..4 {
            let digit = self
                .byte()
                .and_then(|byte| char::from(byte).to_digit(16))
                .ok_or_else(|| self.error_at(at, SyntaxError::InvalidEscape))?;
            unit = unit * 16 + digit;
            self.pos += 1;
        }
        Ok(unit)
    }

    /// Reads a number (RFC 8259 §6) and returns its lexeme, unconverted.
    pub(super) fn number(&mut self) -> Result<&'t str, DecodeError> {
        self.skip_whitespace();
        let start = self.pos;
        let invalid = |reader: &Self| reader.error_at(start, SyntaxError::InvalidNumber);
        if self.byte() == Some(b'-') {
            self.pos += 1;
        }
        match self.byte() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => self.digits(),
            _ => return Err(invalid(self)),
        }
        if self.byte() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.byte(), Some(b'0'..=b'9')) {
                return Err(invalid(self));
            }
            self.digits();
        }
        if let Some(b'e' | b'E') = self.byte() {
            self.pos += 1;
            if let Some(b'+' | b'-') = self.byte() {
                self.pos += 1;
            }
            if !matches!(self.byte(), Some(b'0'..=b'9')) {
                return Err(invalid(self));
            }
            self.digits();
        }
        self.slice(start, self.pos)
    }

    fn digits(&mut self) {
        while let Some(b'0'..=b'9') = self.byte() {
            self.pos += 1;
        }
    }

    /// Reads `true`, `false` or `null`: `Some` of the boolean, or `None` for `null`.
    pub(super) fn literal(&mut self) -> Result<Option<bool>, DecodeError> {
        self.skip_whitespace();
        let rest = self.text.get(self.pos..).unwrap_or_default();
        for (word, value) in [("true", Some(true)), ("false", Some(false)), ("null", None)] {
            if rest.starts_with(word) {
                self.pos += word.len();
                return Ok(value);
            }
        }
        Err(self.unexpected())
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
                    self.string()?;
                }
                JsonKind::Number => {
                    self.number()?;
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
                    self.next_key(first)?.is_some()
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

    /// Checks that nothing but whitespace follows the top-level value (RFC 8259 §2).
    pub(super) fn finish(&mut self) -> Result<(), DecodeError> {
        self.skip_whitespace();
        if self.pos < self.text.len() {
            Err(self.unexpected())
        } else {
            Ok(())
        }
    }
}
