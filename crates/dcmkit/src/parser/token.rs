//! Pull-based token reader over a DICOM data-set byte stream (PS3.5 §7.1, §7.5, Annex A.4).

use std::borrow::Cow;

use crate::core::{Tag, Vr};
use crate::dictionary::tags::{
    ITEM, ITEM_DELIMITATION_ITEM, PIXEL_DATA, SEQUENCE_DELIMITATION_ITEM,
};
use crate::encoding::{
    ByteOrder, ConformanceWarning, DecodeError, ElementHeader, Header, Length, TransferSyntax,
    WarningKind, decode_header, swap_words,
};

use crate::parser::error::TokenError;
use crate::parser::source::{SliceSource, Source, SourceError};

/// One structural unit of a data-set byte stream, with the offset of its first byte.
///
/// Offsets are absolute positions in the source the reader was created over (see
/// [`TokenReader::with_base_offset`]), so a consumer can report them in errors and warnings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Token {
    /// The header of a data element (PS3.5 §7.1).
    ///
    /// For an ordinary element the value bytes follow: consume them with
    /// [`TokenReader::read_value`] or [`TokenReader::skip_value`] before the next token. For a
    /// sequence — VR `SQ`, or VR `UN` with undefined length (PS3.5 §6.2.2) — no value is pending;
    /// its items follow as [`Token::ItemStart`] … [`Token::ItemEnd`] groups, closed by a
    /// [`Token::SequenceEnd`].
    Element {
        /// Offset of the element's tag.
        offset: u64,
        /// Tag, VR, and length of the element.
        header: ElementHeader,
    },
    /// An Item (FFFE,E000) opening a nested data set inside a sequence (PS3.5 §7.5.1). The
    /// item's elements follow, then a [`Token::ItemEnd`].
    ItemStart {
        /// Offset of the item tag.
        offset: u64,
        /// Length of the item's nested data set, or undefined until an Item Delimitation Item.
        length: Length,
    },
    /// The end of an item: an Item Delimitation Item (FFFE,E00D) for an undefined-length item,
    /// or the point where a defined-length item's content ends (PS3.5 §7.5.1).
    ItemEnd {
        /// Offset of the delimiter tag, or of the first byte after a defined-length item.
        offset: u64,
    },
    /// The end of a sequence: a Sequence Delimitation Item (FFFE,E0DD) for an undefined-length
    /// sequence or for encapsulated pixel data, or the point where a defined-length sequence's
    /// content ends (PS3.5 §7.5.2, Annex A.4).
    SequenceEnd {
        /// Offset of the delimiter tag, or of the first byte after a defined-length sequence.
        offset: u64,
    },
    /// The Basic Offset Table item: the first item of undefined-length Pixel Data (7FE0,0010)
    /// (PS3.5 Annex A.4, Table A.4-1). Its bytes — zero or more 32-bit little-endian byte offsets,
    /// one per frame — follow: consume them with [`TokenReader::read_value`] or
    /// [`TokenReader::skip_value`]. A [`Token::Fragment`] follows for each fragment.
    OffsetTable {
        /// Offset of the item tag.
        offset: u64,
        /// Byte length of the table; zero for an empty table.
        length: u32,
    },
    /// A pixel-data fragment item inside undefined-length Pixel Data (PS3.5 Annex A.4). The
    /// fragment bytes follow: consume them with [`TokenReader::read_value`] or
    /// [`TokenReader::skip_value`]. The last fragment is followed by a [`Token::SequenceEnd`].
    Fragment {
        /// Offset of the fragment's item tag.
        offset: u64,
        /// Byte length of the fragment.
        length: u32,
    },
}

impl Token {
    /// The offset of the token's first byte.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        match self {
            Self::Element { offset, .. }
            | Self::ItemStart { offset, .. }
            | Self::ItemEnd { offset }
            | Self::SequenceEnd { offset }
            | Self::OffsetTable { offset, .. }
            | Self::Fragment { offset, .. } => *offset,
        }
    }
}

/// What an open nesting level is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Sequence,
    Item,
    /// Undefined-length Pixel Data: an offset table item and fragment items (PS3.5 Annex A.4).
    /// `offset_table_seen` is `false` until its first item has been yielded.
    PixelData {
        offset_table_seen: bool,
    },
}

/// A value announced by the last token and not yet consumed.
#[derive(Debug, Clone, Copy)]
struct PendingValue {
    /// Byte length of the value.
    len: u32,
    /// The word size by which the value is byte-swapped to little endian
    /// ([`TransferSyntax::value_swap_size`]): `1` for a value stored little endian or without
    /// byte order, and for the offset table and fragments of encapsulated pixel data, which are
    /// byte runs.
    swap: usize,
}

/// An open sequence or item the reader is inside of.
#[derive(Debug, Clone, Copy)]
struct Frame {
    kind: FrameKind,
    /// Offset of the opening tag, for error reports.
    opened_at: u64,
    /// Source position at which a defined-length frame's content ends; `None` for an
    /// undefined-length frame, which ends at its delimitation item.
    end: Option<u64>,
    /// The transfer syntax the frame's content is encoded in (PS3.5 §7.5.3; §6.2.2 for UN).
    transfer_syntax: TransferSyntax,
}

/// A pull-based reader that yields [`Token`]s from a data-set byte stream without materializing
/// the data set.
///
/// Headers and values are separate steps: [`next_token`](Self::next_token) yields a
/// [`Token::Element`] (or, later, [`Token::Fragment`]) and leaves the reader positioned at the
/// value, which the caller then borrows with [`read_value`](Self::read_value) or discards with
/// [`skip_value`](Self::skip_value). A value left unconsumed is skipped by the next
/// `next_token` call. This split is what keeps memory bounded regardless of value sizes, and it
/// is the shape a `std::io::Read`- or async-backed reader will share: only `read_value`'s return
/// type changes for a source that cannot lend out its buffer.
///
/// Sequences are flattened into the token stream (PS3.5 §7.5): a sequence element is followed by
/// its items, each an [`ItemStart`](Token::ItemStart), the item's own tokens, and an
/// [`ItemEnd`](Token::ItemEnd), and finally a [`SequenceEnd`](Token::SequenceEnd). Defined
/// and undefined lengths yield the same tokens; for defined lengths the end tokens are
/// synthesized where the content ends. Items are decoded in the enclosing transfer syntax,
/// except inside an undefined-length `UN` element, whose items are Implicit VR Little Endian
/// (PS3.5 §6.2.2). Undefined-length Pixel Data (7FE0,0010) — the encapsulated format of PS3.5
/// Annex A.4 — yields an [`OffsetTable`](Token::OffsetTable), one [`Fragment`](Token::Fragment)
/// per fragment, and a [`SequenceEnd`](Token::SequenceEnd); the compressed bit stream is never
/// decoded. The reader validates the nesting and reports structural errors as [`TokenError`]s
/// with byte offsets.
///
/// The reader decodes every supported [`TransferSyntax`]: the explicit and implicit VR
/// little-endian syntaxes, the retired Explicit VR Big Endian, and the encapsulated syntaxes,
/// whose elements are Explicit VR Little Endian and whose Pixel Data arrives as
/// [`OffsetTable`](Token::OffsetTable) and [`Fragment`](Token::Fragment) tokens. Values are lent
/// out as encoded; for a big-endian stream [`read_value_le`](Self::read_value_le) converts
/// binary values to the library's little-endian convention (PS3.5 §7.3). For Deflated Explicit
/// VR Little Endian the reader expects the already inflated bytes (see
/// [`encoding::inflate`]); it does not inflate.
///
/// Under Implicit VR, a header's VR is what [`encoding::implicit_vr`] gives for the tag alone. It
/// is US for an element the dictionary gives as `US or SS`, also where the attributes that select
/// one say SS: they may come later in the stream. [`read_file`](crate::parser::read_file) and the
/// other functions that read a data set give the VR they select (REQ-PARSE-0019).
///
/// # Examples
/// ```
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::parser::{Token, TokenReader};
///
/// // (0010,0010) PN, length 4, "DOE " — one Explicit VR LE element.
/// let bytes = [0x10, 0x00, 0x10, 0x00, b'P', b'N', 0x04, 0x00, b'D', b'O', b'E', b' '];
/// let mut tokens = TokenReader::new(&bytes, TransferSyntax::ExplicitVrLittleEndian);
///
/// let Some(Token::Element { offset, header }) = tokens.next_token()? else { unreachable!() };
/// assert_eq!(offset, 0);
/// assert_eq!(header.tag.to_string(), "(0010,0010)");
/// assert_eq!(tokens.read_value()?, b"DOE ");
/// assert_eq!(tokens.next_token()?, None);
/// # Ok::<(), dcmkit::parser::TokenError>(())
/// ```
///
/// [`encoding::inflate`]: crate::encoding::inflate
/// [`encoding::implicit_vr`]: crate::encoding::implicit_vr
#[derive(Debug, Clone)]
pub struct TokenReader<'a> {
    tokens: Tokens<SliceSource<'a>>,
}

impl<'a> TokenReader<'a> {
    /// The maximum number of nested sequences, items, and encapsulated pixel data elements the
    /// reader will open: a sequence and each of its items count one level each, so this allows
    /// sequences nested 128 deep.
    ///
    /// Deeper nesting is reported as [`TokenError::NestingTooDeep`]. The limit keeps a recursive
    /// consumer's stack bounded on hostile input (REQ-PARSE-0006).
    pub const MAX_DEPTH: usize = MAX_DEPTH;

    /// Creates a reader over `bytes` encoded in `transfer_syntax`, reporting offsets relative to
    /// its start.
    #[must_use]
    pub const fn new(bytes: &'a [u8], transfer_syntax: TransferSyntax) -> Self {
        Self::with_base_offset(bytes, transfer_syntax, 0)
    }

    /// Creates a reader over `bytes` that is a slice of a larger source starting at
    /// `base_offset`, so that token offsets refer to positions in that source.
    #[must_use]
    pub const fn with_base_offset(
        bytes: &'a [u8],
        transfer_syntax: TransferSyntax,
        base_offset: u64,
    ) -> Self {
        Self {
            tokens: Tokens::with_base_offset(SliceSource::new(bytes), transfer_syntax, base_offset),
        }
    }

    /// This reader failing with [`TokenError::NonConformant`] on a departure from the encoding
    /// rules, such as an odd value length, if `strict`; by default it records a
    /// [`ConformanceWarning`] and reads on.
    #[must_use]
    pub const fn with_strict(mut self, strict: bool) -> Self {
        self.tokens.strict = strict;
        self
    }

    /// The departures from the encoding rules accepted so far, in input order. Each is recorded
    /// when the token it concerns is yielded.
    #[must_use]
    pub fn warnings(&self) -> &[ConformanceWarning] {
        self.tokens.warnings()
    }

    /// Takes the warnings recorded so far, leaving none.
    pub fn take_warnings(&mut self) -> Vec<ConformanceWarning> {
        self.tokens.take_warnings()
    }

    /// The transfer syntax the top-level stream is decoded in.
    #[must_use]
    pub const fn transfer_syntax(&self) -> TransferSyntax {
        self.tokens.transfer_syntax
    }

    /// The absolute offset of the next byte to be read.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.tokens.position()
    }

    /// The number of bytes not yet consumed, including any pending value.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.tokens.source.remaining_len()
    }

    /// How many sequences, items, and encapsulated pixel data elements are currently open.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.tokens.depth()
    }

    /// Yields the next token, or `None` once the input is exactly exhausted.
    ///
    /// An unconsumed value from the previous token is skipped first. Input that ends in the
    /// middle of a header, a value, or an undefined-length item or sequence is an error.
    pub fn next_token(&mut self) -> Result<Option<Token>, TokenError> {
        self.tokens.next_token()
    }

    /// Borrows the value announced by the last token, zero-copy and exactly as encoded, and
    /// advances past it.
    ///
    /// A binary value stored big endian (in a big-endian stream, or Pixel Data under GE's private
    /// transfer syntax) comes back big endian; use
    /// [`read_value_le`](Self::read_value_le) for the library's little-endian convention. Returns
    /// an empty slice if no value is pending (the last token had none, or it was already
    /// consumed).
    pub fn read_value(&mut self) -> Result<&'a [u8], TokenError> {
        match self.tokens.pending_value.take() {
            Some(pending) => {
                let offset = self.position();
                self.tokens
                    .source
                    .read_bytes(pending.len)
                    .map_err(|source| TokenError::Decode { offset, source })
            }
            None => Ok(&[]),
        }
    }

    /// Reads the value announced by the last token in little-endian byte order and advances past
    /// it.
    ///
    /// Borrows the bytes like [`read_value`](Self::read_value) unless the value is a binary VR's
    /// stored big endian — in a big-endian stream, or Pixel Data under GE's private transfer
    /// syntax, by 16-bit words whatever its VR — in which case it is copied and byte-swapped
    /// (PS3.5 §7.3). The result is the same for a data set whichever byte order it was encoded in.
    pub fn read_value_le(&mut self) -> Result<Cow<'a, [u8]>, TokenError> {
        self.tokens.read_value_le()
    }

    /// Advances past the value announced by the last token without touching its bytes.
    ///
    /// Does nothing if no value is pending.
    pub fn skip_value(&mut self) -> Result<(), TokenError> {
        self.tokens.skip_value()
    }
}

/// See [`TokenReader::MAX_DEPTH`].
const MAX_DEPTH: usize = 256;

/// The token state machine, over any [`Source`]: [`TokenReader`] over a slice, the file readers
/// over a slice or a seekable reader.
#[derive(Debug, Clone)]
pub(in crate::parser) struct Tokens<S> {
    source: S,
    transfer_syntax: TransferSyntax,
    /// What the source's positions are relative to in the input.
    base_offset: u64,
    /// The value the last token announced and the caller has not consumed yet.
    pending_value: Option<PendingValue>,
    /// The open sequences and items, innermost last.
    frames: Vec<Frame>,
    /// Whether a departure from the encoding rules is an error rather than a warning.
    strict: bool,
    /// The departures accepted so far, in input order.
    warnings: Vec<ConformanceWarning>,
    /// The tag of the data element whose header decoded and whose token then failed, if the last
    /// one did.
    refused: Option<Tag>,
}

impl<S> Tokens<S> {
    /// The state machine at the position of `source`, which is at `base_offset` plus its position
    /// in the input.
    pub(in crate::parser) const fn with_base_offset(
        source: S,
        transfer_syntax: TransferSyntax,
        base_offset: u64,
    ) -> Self {
        Self {
            source,
            transfer_syntax,
            base_offset,
            pending_value: None,
            frames: Vec::new(),
            strict: false,
            warnings: Vec::new(),
            refused: None,
        }
    }

    /// The tag of the data element that the last token failed at although its header decoded, as
    /// where its length goes beyond the input: not of an element whose header did not decode, or
    /// reaches past the end of the item it is in.
    pub(in crate::parser) const fn refused(&self) -> Option<Tag> {
        self.refused
    }

    /// This state machine failing with [`TokenError::NonConformant`] on a departure from the
    /// encoding rules if `strict`.
    pub(in crate::parser) fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    /// See [`TokenReader::warnings`].
    pub(in crate::parser) fn warnings(&self) -> &[ConformanceWarning] {
        &self.warnings
    }

    /// See [`TokenReader::take_warnings`].
    pub(in crate::parser) fn take_warnings(&mut self) -> Vec<ConformanceWarning> {
        std::mem::take(&mut self.warnings)
    }

    /// Records a departure from the encoding rules, or fails with it when strict.
    fn nonconformant(&mut self, warning: ConformanceWarning) -> Result<(), TokenError> {
        if self.strict {
            return Err(TokenError::NonConformant(warning));
        }
        self.warnings.push(warning);
        Ok(())
    }

    /// Checks that a defined value length is even (PS3.5 §7.1.1, Annex A.4).
    fn check_even(&mut self, offset: u64, tag: Tag, length: u32) -> Result<(), TokenError> {
        if length.is_multiple_of(2) {
            return Ok(());
        }
        self.nonconformant(ConformanceWarning::new(
            offset,
            tag,
            WarningKind::OddLength { length },
        ))
    }

    /// See [`TokenReader::transfer_syntax`].
    pub(in crate::parser) const fn transfer_syntax(&self) -> TransferSyntax {
        self.transfer_syntax
    }

    /// See [`TokenReader::depth`].
    pub(in crate::parser) fn depth(&self) -> usize {
        self.frames.len()
    }

    /// The transfer syntax of the innermost open frame, or of the top level.
    pub(in crate::parser) fn current_transfer_syntax(&self) -> TransferSyntax {
        self.frames
            .last()
            .map_or(self.transfer_syntax, |frame| frame.transfer_syntax)
    }

    /// Records that the innermost pixel data frame has yielded its Basic Offset Table.
    fn mark_offset_table_seen(&mut self) {
        if let Some(frame) = self.frames.last_mut()
            && let FrameKind::PixelData { offset_table_seen } = &mut frame.kind
        {
            *offset_table_seen = true;
        }
    }

    /// Closes the innermost frame on its delimitation item, which must be an undefined-length
    /// frame of the given `kind`.
    fn close_frame(
        &mut self,
        kind: FrameKind,
        offset: u64,
        delimiter: Tag,
    ) -> Result<(), TokenError> {
        match self.frames.last() {
            Some(frame) if frame.kind == kind && frame.end.is_none() => {
                self.frames.pop();
                Ok(())
            }
            _ => Err(TokenError::UnexpectedDelimiter {
                offset,
                tag: delimiter,
            }),
        }
    }

    /// Closes the innermost frame on a Sequence Delimitation Item, which must be an
    /// undefined-length sequence or encapsulated pixel data that has had its offset table.
    fn close_sequence_or_pixel_data(&mut self, offset: u64) -> Result<(), TokenError> {
        match self.frames.last() {
            Some(frame) if frame.end.is_none() => match frame.kind {
                FrameKind::Sequence
                | FrameKind::PixelData {
                    offset_table_seen: true,
                } => {
                    self.frames.pop();
                    Ok(())
                }
                FrameKind::PixelData {
                    offset_table_seen: false,
                } => Err(TokenError::MissingOffsetTable { offset }),
                FrameKind::Item => Err(TokenError::UnexpectedDelimiter {
                    offset,
                    tag: SEQUENCE_DELIMITATION_ITEM,
                }),
            },
            _ => Err(TokenError::UnexpectedDelimiter {
                offset,
                tag: SEQUENCE_DELIMITATION_ITEM,
            }),
        }
    }
}

impl<'a, S: Source<'a>> Tokens<S> {
    /// The absolute offset of the next byte to be read.
    #[inline]
    pub(in crate::parser) fn position(&self) -> u64 {
        self.base_offset + self.source.position()
    }

    /// See [`TokenReader::next_token`].
    pub(in crate::parser) fn next_token(&mut self) -> Result<Option<Token>, TokenError> {
        self.refused = None;
        self.skip_value()?;

        // A defined-length item or sequence ends where its content ends, without a delimiter.
        if let Some(frame) = self.frames.last()
            && frame.end == Some(self.source.position())
        {
            let offset = self.position();
            let kind = frame.kind;
            self.frames.pop();
            return Ok(Some(match kind {
                FrameKind::Item => Token::ItemEnd { offset },
                // Pixel data frames are always undefined-length, so never end here.
                FrameKind::Sequence | FrameKind::PixelData { .. } => Token::SequenceEnd { offset },
            }));
        }

        if self.source.remaining() == 0 {
            return match self.frames.last() {
                None => Ok(None),
                Some(frame) => Err(match frame.kind {
                    FrameKind::Sequence => TokenError::UnterminatedSequence {
                        opened_at: frame.opened_at,
                    },
                    FrameKind::Item => TokenError::UnterminatedItem {
                        opened_at: frame.opened_at,
                    },
                    FrameKind::PixelData { .. } => TokenError::UnterminatedPixelData {
                        opened_at: frame.opened_at,
                    },
                }),
            };
        }

        let offset = self.position();
        let transfer_syntax = self.current_transfer_syntax();
        let header = self
            .source
            .read_header(|reader| decode_header(reader, transfer_syntax))
            .map_err(|error| token_error(offset, error))?;
        // Defined lengths are validated before they are acted on, so only a header can straddle
        // the end of the enclosing defined-length item or sequence.
        if let Some(end) = self.frames.last().and_then(|frame| frame.end)
            && self.source.position() > end
        {
            return Err(TokenError::ExceedsEnclosingLength {
                offset,
                end: self.base_offset + end,
            });
        }
        let enclosing = self.frames.last().map(|frame| frame.kind);

        match header {
            Header::Item(length) => self.item_token(offset, length, enclosing).map(Some),
            Header::ItemDelimiter => {
                self.close_frame(FrameKind::Item, offset, ITEM_DELIMITATION_ITEM)?;
                Ok(Some(Token::ItemEnd { offset }))
            }
            Header::SequenceDelimiter => {
                self.close_sequence_or_pixel_data(offset)?;
                Ok(Some(Token::SequenceEnd { offset }))
            }
            Header::Element(header) => {
                let token = self.element_token(offset, header, enclosing);
                if token.is_err() {
                    self.refused = Some(header.tag);
                }
                token.map(Some)
            }
        }
    }

    /// Handles an Item (FFFE,E000) header at `offset`: the start of a sequence item, or the
    /// offset table or a fragment of encapsulated pixel data.
    fn item_token(
        &mut self,
        offset: u64,
        length: Length,
        enclosing: Option<FrameKind>,
    ) -> Result<Token, TokenError> {
        match enclosing {
            Some(FrameKind::Sequence) => {
                self.open_frame(FrameKind::Item, offset, length, None)?;
                Ok(Token::ItemStart { offset, length })
            }
            Some(FrameKind::PixelData { offset_table_seen }) => {
                // Offset table and fragments are plain byte runs with defined lengths
                // (PS3.5 Annex A.4, Tables A.4-1 and A.4-2).
                let Length::Defined(length) = length else {
                    return Err(TokenError::FragmentWithUndefinedLength { offset });
                };
                self.checked_content_length(offset, length)?;
                self.check_even(offset, ITEM, length)?;
                self.pending_value = Some(PendingValue {
                    len: length,
                    swap: 1,
                });
                if offset_table_seen {
                    Ok(Token::Fragment { offset, length })
                } else {
                    self.mark_offset_table_seen();
                    Ok(Token::OffsetTable { offset, length })
                }
            }
            None | Some(FrameKind::Item) => Err(TokenError::UnexpectedItem { offset }),
        }
    }

    /// Handles a data element header at `offset`: announces its value, or opens the sequence or
    /// encapsulated pixel data it starts.
    fn element_token(
        &mut self,
        offset: u64,
        header: ElementHeader,
        enclosing: Option<FrameKind>,
    ) -> Result<Token, TokenError> {
        match enclosing {
            Some(FrameKind::Sequence) => {
                return Err(TokenError::ElementInSequence {
                    offset,
                    tag: header.tag,
                });
            }
            Some(FrameKind::PixelData { .. }) => {
                return Err(TokenError::ElementInPixelData {
                    offset,
                    tag: header.tag,
                });
            }
            None | Some(FrameKind::Item) => {}
        }
        match (header.vr, header.length) {
            (Vr::Sq, length) => {
                self.open_frame(FrameKind::Sequence, offset, length, None)?;
            }
            // UN of undefined length: a sequence whose items are Implicit VR LE.
            (Vr::Un, Length::Undefined) => {
                self.open_frame(
                    FrameKind::Sequence,
                    offset,
                    Length::Undefined,
                    Some(TransferSyntax::ImplicitVrLittleEndian),
                )?;
            }
            (vr, Length::Defined(n)) => {
                self.checked_content_length(offset, n)?;
                self.check_even(offset, header.tag, n)?;
                self.pending_value = Some(PendingValue {
                    len: n,
                    swap: self
                        .current_transfer_syntax()
                        .value_swap_size(header.tag, vr),
                });
            }
            // Undefined-length Pixel Data is encapsulated (PS3.5 Annex A.4).
            (_, Length::Undefined) if header.tag == PIXEL_DATA => {
                self.open_frame(
                    FrameKind::PixelData {
                        offset_table_seen: false,
                    },
                    offset,
                    Length::Undefined,
                    None,
                )?;
            }
            (_, Length::Undefined) => {
                return Err(TokenError::Decode {
                    offset,
                    source: DecodeError::UndefinedLengthUnsupported,
                });
            }
        }
        Ok(Token::Element { offset, header })
    }

    /// Reads the value announced by the last token as encoded and advances past it; empty if no
    /// value is pending.
    #[inline]
    pub(in crate::parser) fn read_value(&mut self) -> Result<Cow<'a, [u8]>, TokenError> {
        match self.pending_value.take() {
            Some(pending) => {
                let offset = self.position();
                self.source
                    .read_value(pending.len)
                    .map_err(|error| token_error(offset, error))
            }
            None => Ok(Cow::Borrowed(&[])),
        }
    }

    /// See [`TokenReader::read_value_le`].
    pub(in crate::parser) fn read_value_le(&mut self) -> Result<Cow<'a, [u8]>, TokenError> {
        let swap = self.pending_value.map_or(1, |pending| pending.swap);
        let bytes = self.read_value()?;
        Ok(if swap > 1 {
            let mut owned = bytes.into_owned();
            swap_words(swap, &mut owned);
            Cow::Owned(owned)
        } else {
            bytes
        })
    }

    /// See [`TokenReader::skip_value`].
    #[inline]
    pub(in crate::parser) fn skip_value(&mut self) -> Result<(), TokenError> {
        match self.pending_value.take() {
            Some(pending) => {
                let offset = self.position();
                self.source
                    .skip(pending.len)
                    .map_err(|error| token_error(offset, error))
            }
            None => Ok(()),
        }
    }

    /// The `N` bytes that come next, once any pending value is skipped, without moving past
    /// them. `None` if fewer than that are left.
    pub(in crate::parser) fn peek<const N: usize>(
        &mut self,
    ) -> Result<Option<[u8; N]>, TokenError> {
        self.skip_value()?;
        let mut bytes = [0; N];
        let position = self.source.position();
        let read = self
            .source
            .read_at(position, &mut bytes)
            .map_err(|error| token_error(self.base_offset + position, SourceError::Io(error)))?;
        Ok(read.then_some(bytes))
    }

    /// The tag at `offset` in the input, in the byte order of the innermost open frame, if four
    /// bytes are there. For reports of what is at fault there: a source that fails now has
    /// nothing more to tell.
    pub(in crate::parser) fn tag_at(&mut self, offset: u64) -> Option<Tag> {
        let position = offset.checked_sub(self.base_offset)?;
        let mut bytes = [0; 4];
        match self.source.read_at(position, &mut bytes) {
            Ok(true) => Some(tag_of(bytes, self.current_transfer_syntax().byte_order())),
            Ok(false) | Err(_) => None,
        }
    }

    /// Validates a defined content length `n` announced at `offset` against the remaining input
    /// and the end of the enclosing defined-length frame, so that no consumer ever acts on a
    /// value or item that cannot exist (REQ-PARSE-0006).
    fn checked_content_length(&self, offset: u64, n: u32) -> Result<(), TokenError> {
        if u64::from(n) > self.source.remaining() {
            return Err(TokenError::Decode {
                offset,
                source: DecodeError::UnexpectedEof,
            });
        }
        if let Some(end) = self.frames.last().and_then(|frame| frame.end)
            && self.source.position() + u64::from(n) > end
        {
            return Err(TokenError::ExceedsEnclosingLength {
                offset,
                end: self.base_offset + end,
            });
        }
        Ok(())
    }

    /// Opens a sequence or item frame whose content starts at the reader's position and has the
    /// given length. The content is decoded in `transfer_syntax`, or the enclosing one if `None`.
    fn open_frame(
        &mut self,
        kind: FrameKind,
        opened_at: u64,
        length: Length,
        transfer_syntax: Option<TransferSyntax>,
    ) -> Result<(), TokenError> {
        if self.frames.len() >= MAX_DEPTH {
            return Err(TokenError::NestingTooDeep { offset: opened_at });
        }
        let end = match length {
            Length::Defined(n) => {
                self.checked_content_length(opened_at, n)?;
                Some(self.source.position() + u64::from(n))
            }
            Length::Undefined => None,
        };
        let transfer_syntax = transfer_syntax.unwrap_or_else(|| self.current_transfer_syntax());
        self.frames.push(Frame {
            kind,
            opened_at,
            end,
            transfer_syntax,
        });
        Ok(())
    }
}

/// Checks that `value` is the content of a defined-length sequence in Implicit VR Little Endian,
/// as a reader would read it: zero or more items that fill exactly `value` (PS3.5 §6.2.2, §7.5),
/// opening no more than [`TokenReader::MAX_DEPTH`] frames — each sequence, item and encapsulated
/// Pixel Data one — counting the `depth` frames that enclose the element and the sequence it
/// opens, as the reader counts them from the root of the stream. Offsets in the error count from
/// the first byte of `value`; [`TokenError::NestingTooDeep`] is at the item or element whose
/// frame would go past the limit, or at 0 if the sequence itself would.
///
/// One pass over `value`, without copying it: the token reader validates every length against
/// what is left before acting on it (REQ-PARSE-0006).
pub(in crate::parser) fn check_implicit_items(
    value: &[u8],
    depth: usize,
) -> Result<(), TokenError> {
    let syntax = TransferSyntax::ImplicitVrLittleEndian;
    let mut tokens = Tokens::with_base_offset(SliceSource::new(value), syntax, 0);
    let content = u32::try_from(value.len()).map_err(|_| TokenError::Decode {
        offset: 0,
        source: DecodeError::UnexpectedEof,
    })?;
    if depth >= MAX_DEPTH {
        return Err(TokenError::NestingTooDeep { offset: 0 });
    }
    tokens.open_frame(FrameKind::Sequence, 0, Length::Defined(content), None)?;
    // The reader refuses to open a frame once MAX_DEPTH are open; here `depth` fewer are.
    while let Some(token) = tokens.next_token()? {
        if depth + tokens.depth() > MAX_DEPTH {
            return Err(TokenError::NestingTooDeep {
                offset: token.offset(),
            });
        }
    }
    Ok(())
}

/// `error`, met reading at `offset`.
fn token_error(offset: u64, error: SourceError) -> TokenError {
    match error {
        SourceError::Decode(source) => TokenError::Decode { offset, source },
        SourceError::Io(error) => TokenError::Io {
            offset,
            kind: error.kind(),
            message: error.to_string(),
        },
    }
}

/// The tag four bytes encode in byte order `order`.
pub(in crate::parser) fn tag_of([g0, g1, e0, e1]: [u8; 4], order: ByteOrder) -> Tag {
    let word = |pair: [u8; 2]| match order {
        ByteOrder::LittleEndian => u16::from_le_bytes(pair),
        ByteOrder::BigEndian => u16::from_be_bytes(pair),
    };
    Tag::new(word([g0, g1]), word([e0, e1]))
}

/// Widens a slice position to a stream offset.
pub(in crate::parser) fn stream_offset(position: usize) -> u64 {
    // `usize` is at most 64 bits on every supported target, so this never saturates.
    u64::try_from(position).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Token, TokenReader};
    use crate::core::{Tag, Vr};
    use crate::dictionary::tags::{
        self, CONTENT_SEQUENCE, ITEM, ITEM_DELIMITATION_ITEM, PIXEL_DATA,
        REFERENCED_IMAGE_SEQUENCE, REFERENCED_SOP_INSTANCE_UID, SEQUENCE_DELIMITATION_ITEM,
    };
    use crate::encoding::{
        ConformanceWarning, DecodeError, Length, RawElement, TransferSyntax, WarningKind,
        encode_element,
    };
    use crate::parser::error::TokenError;
    use proptest::prelude::*;

    const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
    const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;

    fn encode_all(elements: &[RawElement<'_>]) -> Vec<u8> {
        let mut buf = Vec::new();
        for element in elements {
            encode_element(element, EXPLICIT, &mut buf).expect("encodes");
        }
        buf
    }

    fn element(group: u16, elem: u16, vr: Vr, value: &[u8]) -> RawElement<'_> {
        RawElement::new(Tag::new(group, elem), vr, value)
    }

    fn next_element(tokens: &mut TokenReader<'_>) -> Token {
        match tokens.next_token().expect("token") {
            Some(token @ Token::Element { .. }) => token,
            other => panic!("expected an element token, got {other:?}"),
        }
    }

    /// Collects every token of `bytes`, reading values as it goes.
    fn all_tokens(bytes: &[u8], ts: TransferSyntax) -> Result<Vec<Token>, TokenError> {
        let mut tokens = TokenReader::new(bytes, ts);
        let mut out = Vec::new();
        while let Some(token) = tokens.next_token()? {
            out.push(token);
            tokens.read_value()?;
        }
        Ok(out)
    }

    // ---- Hand-built sequence fixtures (PS3.5 §7.5, Tables 7.5-1 to 7.5-3) ----

    const UNDEFINED: u32 = 0xFFFF_FFFF;

    fn tag_and_length(tag: Tag, length: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&tag.group.to_le_bytes());
        out.extend_from_slice(&tag.element.to_le_bytes());
        out.extend_from_slice(&length.to_le_bytes());
    }

    fn len_of(bytes: &[u8]) -> u32 {
        u32::try_from(bytes.len()).expect("fits")
    }

    /// An Item with defined length around `content`.
    fn item_defined(content: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        tag_and_length(ITEM, len_of(content), &mut out);
        out.extend_from_slice(content);
        out
    }

    /// An Item with undefined length around `content`, closed by an Item Delimitation Item.
    fn item_undefined(content: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        tag_and_length(ITEM, UNDEFINED, &mut out);
        out.extend_from_slice(content);
        tag_and_length(ITEM_DELIMITATION_ITEM, 0, &mut out);
        out
    }

    /// An Explicit VR LE element header in the long length form (SQ, UN, OB, …).
    fn long_header(tag: Tag, vr: [u8; 2], length: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&tag.group.to_le_bytes());
        out.extend_from_slice(&tag.element.to_le_bytes());
        out.extend_from_slice(&vr);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&length.to_le_bytes());
    }

    /// An Explicit VR LE SQ element with defined length around the concatenated `items`.
    fn sq_defined(tag: Tag, items: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        long_header(tag, *b"SQ", len_of(items), &mut out);
        out.extend_from_slice(items);
        out
    }

    /// An Explicit VR LE element of VR `vr` with undefined length around `items`, closed by a
    /// Sequence Delimitation Item.
    fn undefined(tag: Tag, vr: [u8; 2], items: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        long_header(tag, vr, UNDEFINED, &mut out);
        out.extend_from_slice(items);
        tag_and_length(SEQUENCE_DELIMITATION_ITEM, 0, &mut out);
        out
    }

    /// (0008,1155) UI "1.2.3\0" in Explicit VR LE: 14 bytes.
    fn uid_element() -> Vec<u8> {
        encode_all(&[element(0x0008, 0x1155, Vr::Ui, b"1.2.3\0")])
    }

    /// (0008,1155) UI "1.2.3\0" in Implicit VR LE: 14 bytes.
    fn implicit_uid_element() -> Vec<u8> {
        let mut out = Vec::new();
        tag_and_length(REFERENCED_SOP_INSTANCE_UID, 6, &mut out);
        out.extend_from_slice(b"1.2.3\0");
        out
    }

    /// A compact rendering of a token stream: `E<tag>`, `I`, `/I`, `/S`, `T<len>`, `F<len>`.
    fn shape(tokens: &[Token]) -> Vec<String> {
        tokens
            .iter()
            .map(|t| match t {
                Token::Element { header, .. } => format!("E{}", header.tag),
                Token::ItemStart { .. } => "I".to_string(),
                Token::ItemEnd { .. } => "/I".to_string(),
                Token::SequenceEnd { .. } => "/S".to_string(),
                Token::OffsetTable { length, .. } => format!("T{length}"),
                Token::Fragment { length, .. } => format!("F{length}"),
            })
            .collect()
    }

    /// Encapsulated Pixel Data (PS3.5 Annex A.4): an undefined-length OB element holding the
    /// offset table item, one item per fragment, and a Sequence Delimitation Item.
    fn encapsulated(offset_table: &[u32], fragments: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        long_header(PIXEL_DATA, *b"OB", UNDEFINED, &mut out);
        let table: Vec<u8> = offset_table.iter().flat_map(|o| o.to_le_bytes()).collect();
        out.extend_from_slice(&item_defined(&table));
        for fragment in fragments {
            out.extend_from_slice(&item_defined(fragment));
        }
        tag_and_length(SEQUENCE_DELIMITATION_ITEM, 0, &mut out);
        out
    }

    #[test]
    fn yields_headers_then_values_with_offsets() {
        // Covers: REQ-PARSE-0005
        let elements = [
            element(0x0008, 0x0016, Vr::Ui, b"1.2.3\0"),
            element(0x0010, 0x0010, Vr::Pn, b"DOE^JOHN"),
            element(0x7FE0, 0x0010, Vr::Ob, &[0xAB; 6]),
        ];
        let bytes = encode_all(&elements);
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);

        // (0008,0016): 8-byte short-form header + 6-byte value.
        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 0);
        assert_eq!(header.tag, tags::SOP_CLASS_UID);
        assert_eq!(header.length, Length::Defined(6));
        assert_eq!(tokens.read_value().expect("value"), b"1.2.3\0");

        // (0010,0010): starts right after, 8 + 8 bytes.
        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 14);
        assert_eq!(header.vr, Vr::Pn);
        assert_eq!(tokens.read_value().expect("value"), b"DOE^JOHN");

        // (7FE0,0010): long-form header of 12 bytes.
        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 30);
        assert_eq!(header.length, Length::Defined(6));
        assert_eq!(tokens.position(), 42);
        assert_eq!(tokens.read_value().expect("value"), &[0xAB; 6]);

        assert_eq!(tokens.next_token().expect("end"), None);
        assert_eq!(tokens.remaining(), 0);
    }

    #[test]
    fn implicit_vr_stream_resolves_vrs_and_offsets() {
        // Covers: REQ-ENC-0004, REQ-PARSE-0005
        // Hand-built Implicit VR LE: every header is tag + 4-byte length, 8 bytes.
        let mut bytes = Vec::new();
        for (tag, value) in [
            (tags::PATIENT_NAME, &b"DOE^JOHN"[..]),
            (tags::ROWS, &[0x00, 0x02]),
            (tags::PIXEL_DATA, &[0xAB; 6]),
        ] {
            tag_and_length(tag, len_of(value), &mut bytes);
            bytes.extend_from_slice(value);
        }
        let mut tokens = TokenReader::new(&bytes, IMPLICIT);
        assert_eq!(tokens.transfer_syntax(), IMPLICIT);

        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 0);
        assert_eq!(header.vr, Vr::Pn);
        assert_eq!(header.length, Length::Defined(8));
        assert_eq!(tokens.read_value().expect("value"), b"DOE^JOHN");

        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 16);
        assert_eq!(header.vr, Vr::Us);

        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 26);
        assert_eq!(header.vr, Vr::Ow, "Pixel Data is OW under Implicit VR");
        assert_eq!(tokens.read_value().expect("value"), &[0xAB; 6]);
        assert_eq!(tokens.next_token().expect("end"), None);
    }

    #[test]
    fn unconsumed_value_is_skipped_by_next_token() {
        // Covers: REQ-PARSE-0005
        let bytes = encode_all(&[
            element(0x0010, 0x0010, Vr::Pn, b"DOE^JOHN"),
            element(0x0010, 0x0020, Vr::Lo, b"ID"),
        ]);
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);

        next_element(&mut tokens);
        // Neither read nor skipped: the reader still moves on to the next element.
        let Token::Element { header, .. } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(header.tag, tags::PATIENT_ID);
        tokens.skip_value().expect("skips");
        assert_eq!(tokens.read_value().expect("nothing pending"), b"");
        assert_eq!(tokens.next_token().expect("end"), None);
    }

    #[test]
    fn values_are_borrowed_from_the_input() {
        // Covers: REQ-PARSE-0005
        let bytes = encode_all(&[element(0x7FE0, 0x0010, Vr::Ob, &[1, 2, 3, 4])]);
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        next_element(&mut tokens);
        let value = tokens.read_value().expect("value");

        let input = bytes.as_ptr_range();
        assert!(
            input.contains(&value.as_ptr()),
            "value must alias the input"
        );
        assert_eq!(value, &bytes[12..16]);
    }

    #[test]
    fn base_offset_shifts_reported_offsets() {
        // Covers: REQ-PARSE-0005
        let bytes = encode_all(&[
            element(0x0010, 0x0010, Vr::Pn, b"DOE "),
            element(0x0010, 0x0020, Vr::Lo, b"ID"),
        ]);
        let mut tokens = TokenReader::with_base_offset(&bytes, EXPLICIT, 1000);
        assert_eq!(tokens.position(), 1000);
        assert_eq!(next_element(&mut tokens).offset(), 1000);
        assert_eq!(next_element(&mut tokens).offset(), 1012);
    }

    #[test]
    fn value_longer_than_input_fails_before_the_value_is_announced() {
        // Covers: REQ-PARSE-0005, REQ-PARSE-0006
        let mut bytes = encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE^JOHN")]);
        bytes.truncate(10); // header intact, value cut short
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        assert_eq!(
            tokens.next_token(),
            Err(TokenError::Decode {
                offset: 0,
                source: DecodeError::UnexpectedEof
            })
        );
    }

    #[test]
    fn truncated_header_is_an_error_not_end_of_input() {
        // Covers: REQ-PARSE-0005, REQ-PARSE-0006
        let bytes = encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE ")]);
        let mut tokens = TokenReader::new(&bytes[..5], EXPLICIT);
        assert_eq!(
            tokens.next_token(),
            Err(TokenError::Decode {
                offset: 0,
                source: DecodeError::UnexpectedEof
            })
        );
    }

    #[test]
    fn undefined_length_is_rejected_outside_sq_un_and_pixel_data() {
        // Covers: REQ-PARSE-0005, REQ-PARSE-0006
        let mut bytes = Vec::new();
        long_header(tags::ENCAPSULATED_DOCUMENT, *b"OB", UNDEFINED, &mut bytes); // Encapsulated Document
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        assert_eq!(
            tokens.next_token(),
            Err(TokenError::Decode {
                offset: 0,
                source: DecodeError::UndefinedLengthUnsupported
            })
        );
    }

    #[test]
    fn encapsulated_pixel_data_yields_offset_table_and_fragments() {
        // Covers: REQ-ENC-0008, REQ-PARSE-0005
        let mut bytes = encapsulated(&[], &[&[0xA1; 6], &[0xB2; 4]]);
        bytes.extend_from_slice(&encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE ")]));

        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        let mut seen = Vec::new();
        let mut fragments: Vec<&[u8]> = Vec::new();
        while let Some(token) = tokens.next_token().expect("token") {
            seen.push(token);
            match token {
                Token::OffsetTable { .. } => assert_eq!(tokens.read_value().expect("table"), b""),
                Token::Fragment { .. } => fragments.push(tokens.read_value().expect("fragment")),
                _ => {}
            }
        }
        assert_eq!(
            shape(&seen),
            ["E(7FE0,0010)", "T0", "F6", "F4", "/S", "E(0010,0010)"]
        );
        assert_eq!(fragments, [&[0xA1; 6][..], &[0xB2; 4][..]]);
        // Fragment bytes alias the input rather than being copied.
        let input = bytes.as_ptr_range();
        assert!(fragments.iter().all(|f| input.contains(&f.as_ptr())));

        // Offsets: 12-byte element header; 8-byte empty table item; 8 + 6; 8 + 4; delimiter.
        let offsets: Vec<u64> = seen.iter().map(Token::offset).collect();
        assert_eq!(offsets, [0, 12, 20, 34, 46, 54]);
        let Token::Element { header, .. } = seen[0] else {
            unreachable!()
        };
        assert_eq!((header.vr, header.length), (Vr::Ob, Length::Undefined));
        assert_eq!(tokens.depth(), 0);
    }

    #[test]
    fn populated_offset_table_is_yielded_as_bytes() {
        // Covers: REQ-ENC-0008
        let bytes = encapsulated(&[0, 14], &[&[1, 2, 3, 4, 5, 6], &[7, 8]]);
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        next_element(&mut tokens);
        assert_eq!(
            tokens.next_token().expect("table"),
            Some(Token::OffsetTable {
                offset: 12,
                length: 8
            })
        );
        assert_eq!(
            tokens.read_value().expect("table bytes"),
            [0, 0, 0, 0, 14, 0, 0, 0]
        );
        assert!(matches!(
            tokens.next_token(),
            Ok(Some(Token::Fragment { length: 6, .. }))
        ));
    }

    #[test]
    fn encapsulated_pixel_data_inside_a_sequence_item() {
        // Covers: REQ-ENC-0008, REQ-ENC-0006
        // e.g. an Icon Image Sequence item carrying encapsulated pixel data.
        let inner = encapsulated(&[], &[&[0xC3; 2]]);
        let bytes = sq_defined(tags::ICON_IMAGE_SEQUENCE, &item_defined(&inner));
        let tokens = all_tokens(&bytes, EXPLICIT).expect("well-formed");
        assert_eq!(
            shape(&tokens),
            [
                "E(0088,0200)",
                "I",
                "E(7FE0,0010)",
                "T0",
                "F2",
                "/S",
                "/I",
                "/S"
            ]
        );
    }

    #[test]
    fn malformed_encapsulated_pixel_data_is_an_error_with_offset() {
        // Covers: REQ-ENC-0008, REQ-PARSE-0006
        // A fragment with undefined length.
        let mut bytes = Vec::new();
        long_header(PIXEL_DATA, *b"OB", UNDEFINED, &mut bytes);
        bytes.extend_from_slice(&item_defined(&[]));
        tag_and_length(ITEM, UNDEFINED, &mut bytes);
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::FragmentWithUndefinedLength { offset: 20 })
        );

        // A data element where a fragment is due.
        let mut bytes = Vec::new();
        long_header(PIXEL_DATA, *b"OB", UNDEFINED, &mut bytes);
        bytes.extend_from_slice(&item_defined(&[]));
        bytes.extend_from_slice(&uid_element());
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::ElementInPixelData {
                offset: 20,
                tag: REFERENCED_SOP_INSTANCE_UID
            })
        );

        // No offset table at all: the delimiter comes first.
        let mut bytes = Vec::new();
        long_header(PIXEL_DATA, *b"OB", UNDEFINED, &mut bytes);
        tag_and_length(SEQUENCE_DELIMITATION_ITEM, 0, &mut bytes);
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::MissingOffsetTable { offset: 12 })
        );

        // An item delimiter, which has no business in pixel data.
        let mut bytes = Vec::new();
        long_header(PIXEL_DATA, *b"OB", UNDEFINED, &mut bytes);
        bytes.extend_from_slice(&item_defined(&[]));
        tag_and_length(ITEM_DELIMITATION_ITEM, 0, &mut bytes);
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::UnexpectedDelimiter {
                offset: 20,
                tag: ITEM_DELIMITATION_ITEM
            })
        );

        // Input ending inside the pixel data.
        let bytes = encapsulated(&[], &[&[0xA1; 6]]);
        assert_eq!(
            all_tokens(&bytes[..bytes.len() - 8], EXPLICIT),
            Err(TokenError::UnterminatedPixelData { opened_at: 0 })
        );

        // A fragment longer than the input.
        let mut bytes = Vec::new();
        long_header(PIXEL_DATA, *b"OB", UNDEFINED, &mut bytes);
        bytes.extend_from_slice(&item_defined(&[]));
        tag_and_length(ITEM, 100, &mut bytes);
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::Decode {
                offset: 20,
                source: DecodeError::UnexpectedEof
            })
        );
    }

    #[test]
    fn defined_length_sequence_and_items_synthesize_end_tokens() {
        // Covers: REQ-ENC-0006, REQ-ENC-0007, REQ-PARSE-0005
        let mut items = item_defined(&uid_element());
        items.extend_from_slice(&item_defined(&[]));
        let mut bytes = sq_defined(REFERENCED_IMAGE_SEQUENCE, &items);
        bytes.extend_from_slice(&encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE ")]));

        let tokens = all_tokens(&bytes, EXPLICIT).expect("well-formed");
        assert_eq!(
            shape(&tokens),
            [
                "E(0008,1140)",
                "I",
                "E(0008,1155)",
                "/I",
                "I",
                "/I",
                "/S",
                "E(0010,0010)"
            ]
        );
        // Offsets: SQ header 12 bytes; item header 8; UID element 14; empty item 8. The
        // synthesized ends sit on the first byte after the content they close.
        let offsets: Vec<u64> = tokens.iter().map(Token::offset).collect();
        assert_eq!(offsets, [0, 12, 20, 34, 34, 42, 42, 42]);

        let Token::Element { header, .. } = tokens[0] else {
            unreachable!()
        };
        assert_eq!(header.vr, Vr::Sq);
        assert_eq!(header.length, Length::Defined(30));
        assert_eq!(
            tokens[1],
            Token::ItemStart {
                offset: 12,
                length: Length::Defined(14)
            }
        );
    }

    #[test]
    fn undefined_length_sequence_with_undefined_length_items_uses_delimiters() {
        // Covers: REQ-ENC-0006, REQ-PARSE-0005
        let uid = uid_element();
        let mut items = item_undefined(&uid);
        items.extend_from_slice(&item_undefined(&uid));
        let bytes = undefined(REFERENCED_IMAGE_SEQUENCE, *b"SQ", &items);

        let tokens = all_tokens(&bytes, EXPLICIT).expect("well-formed");
        assert_eq!(
            shape(&tokens),
            [
                "E(0008,1140)",
                "I",
                "E(0008,1155)",
                "/I",
                "I",
                "E(0008,1155)",
                "/I",
                "/S"
            ]
        );
        assert_eq!(
            tokens[1],
            Token::ItemStart {
                offset: 12,
                length: Length::Undefined
            }
        );
        // The delimiters are real bytes: each ItemEnd sits on its Item Delimitation Item.
        assert_eq!(tokens[3], Token::ItemEnd { offset: 34 });
        assert_eq!(tokens[4].offset(), 42);
        assert_eq!(tokens[6], Token::ItemEnd { offset: 64 });
        assert_eq!(tokens[7], Token::SequenceEnd { offset: 72 });
        assert_eq!(bytes.len(), 80);
    }

    #[test]
    fn mixed_length_forms_nest_three_levels_deep() {
        // Covers: REQ-ENC-0006, REQ-ENC-0007, REQ-PARSE-0005
        // Level 3: undefined-length SQ with a defined-length item.
        let level3 = undefined(CONTENT_SEQUENCE, *b"SQ", &item_defined(&uid_element()));
        // Level 2: defined-length SQ with an undefined-length item holding level 3.
        let level2 = sq_defined(CONTENT_SEQUENCE, &item_undefined(&level3));
        // Level 1: undefined-length SQ with a defined-length item holding level 2.
        let bytes = undefined(CONTENT_SEQUENCE, *b"SQ", &item_defined(&level2));

        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        let mut max_depth = 0;
        let mut uids = 0;
        let mut shape_seen = Vec::new();
        while let Some(token) = tokens.next_token().expect("token") {
            max_depth = max_depth.max(tokens.depth());
            shape_seen.push(token);
            if let Token::Element { header, .. } = token
                && header.tag == REFERENCED_SOP_INSTANCE_UID
            {
                assert_eq!(tokens.read_value().expect("value"), b"1.2.3\0");
                uids += 1;
            }
        }
        assert_eq!(uids, 1);
        assert_eq!(max_depth, 6, "three sequences, each with one item");
        assert_eq!(tokens.depth(), 0);
        assert_eq!(tokens.remaining(), 0);
        assert_eq!(
            shape(&shape_seen),
            [
                "E(0040,A730)",
                "I",
                "E(0040,A730)",
                "I",
                "E(0040,A730)",
                "I",
                "E(0008,1155)",
                "/I",
                "/S",
                "/I",
                "/S",
                "/I",
                "/S"
            ]
        );
    }

    #[test]
    fn undefined_length_un_is_a_sequence_of_implicit_vr_items() {
        // Covers: REQ-ENC-0011, REQ-PARSE-0005
        // The item's content is Implicit VR LE even though the stream is Explicit VR LE.
        let private = Tag::new(0x0009, 0x1010);
        let mut bytes = undefined(private, *b"UN", &item_undefined(&implicit_uid_element()));
        // Back at the top level, the stream is Explicit VR LE again.
        bytes.extend_from_slice(&encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE ")]));

        let tokens = all_tokens(&bytes, EXPLICIT).expect("well-formed");
        assert_eq!(
            shape(&tokens),
            [
                "E(0009,1010)",
                "I",
                "E(0008,1155)",
                "/I",
                "/S",
                "E(0010,0010)"
            ]
        );
        let Token::Element { header, .. } = tokens[0] else {
            unreachable!()
        };
        assert_eq!(
            (header.tag, header.vr, header.length),
            (private, Vr::Un, Length::Undefined)
        );
        let Token::Element { header, .. } = tokens[2] else {
            unreachable!()
        };
        assert_eq!(header.vr, Vr::Ui, "resolved from the dictionary");
        assert_eq!(header.length, Length::Defined(6));
        let Token::Element { header, .. } = tokens[5] else {
            unreachable!()
        };
        assert_eq!(header.vr, Vr::Pn);
    }

    #[test]
    fn defined_length_un_is_an_ordinary_value() {
        // Covers: REQ-ENC-0011
        let bytes = encode_all(&[element(0x0009, 0x1010, Vr::Un, &[1, 2, 3, 4])]);
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        next_element(&mut tokens);
        assert_eq!(tokens.read_value().expect("value"), &[1, 2, 3, 4]);
        assert_eq!(tokens.depth(), 0);
    }

    #[test]
    fn empty_sequences_are_well_formed() {
        // Covers: REQ-ENC-0006
        let defined = sq_defined(REFERENCED_IMAGE_SEQUENCE, &[]);
        assert_eq!(
            all_tokens(&defined, EXPLICIT).expect("well-formed")[1],
            Token::SequenceEnd { offset: 12 }
        );
        let undefined = undefined(REFERENCED_IMAGE_SEQUENCE, *b"SQ", &[]);
        assert_eq!(
            all_tokens(&undefined, EXPLICIT).expect("well-formed")[1],
            Token::SequenceEnd { offset: 12 }
        );
    }

    #[test]
    fn item_outside_a_sequence_is_an_error() {
        // Covers: REQ-ENC-0006, REQ-PARSE-0006
        let mut bytes = encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE ")]);
        bytes.extend_from_slice(&item_defined(&[]));
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::UnexpectedItem { offset: 12 })
        );
        // An item directly inside an item is just as wrong.
        let nested = sq_defined(REFERENCED_IMAGE_SEQUENCE, &item_defined(&item_defined(&[])));
        assert_eq!(
            all_tokens(&nested, EXPLICIT),
            Err(TokenError::UnexpectedItem { offset: 20 })
        );
    }

    #[test]
    fn element_directly_inside_a_sequence_is_an_error() {
        // Covers: REQ-ENC-0006, REQ-PARSE-0006
        let bytes = sq_defined(REFERENCED_IMAGE_SEQUENCE, &uid_element());
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::ElementInSequence {
                offset: 12,
                tag: REFERENCED_SOP_INSTANCE_UID
            })
        );
    }

    #[test]
    fn stray_delimiters_are_errors_with_offsets() {
        // Covers: REQ-ENC-0006, REQ-PARSE-0006
        let mut top_level = uid_element();
        tag_and_length(SEQUENCE_DELIMITATION_ITEM, 0, &mut top_level);
        assert_eq!(
            all_tokens(&top_level, EXPLICIT),
            Err(TokenError::UnexpectedDelimiter {
                offset: 14,
                tag: SEQUENCE_DELIMITATION_ITEM
            })
        );

        // A sequence delimiter where an item delimiter is due.
        let mut wrong_kind = Vec::new();
        long_header(
            REFERENCED_IMAGE_SEQUENCE,
            *b"SQ",
            UNDEFINED,
            &mut wrong_kind,
        );
        tag_and_length(ITEM, UNDEFINED, &mut wrong_kind);
        tag_and_length(SEQUENCE_DELIMITATION_ITEM, 0, &mut wrong_kind);
        assert_eq!(
            all_tokens(&wrong_kind, EXPLICIT),
            Err(TokenError::UnexpectedDelimiter {
                offset: 20,
                tag: SEQUENCE_DELIMITATION_ITEM
            })
        );

        // An item delimiter inside a defined-length item.
        let mut defined_item = Vec::new();
        tag_and_length(ITEM, 8, &mut defined_item);
        tag_and_length(ITEM_DELIMITATION_ITEM, 0, &mut defined_item);
        let bytes = sq_defined(REFERENCED_IMAGE_SEQUENCE, &defined_item);
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::UnexpectedDelimiter {
                offset: 20,
                tag: ITEM_DELIMITATION_ITEM
            })
        );

        // A delimiter carrying a length.
        let mut with_length = Vec::new();
        long_header(
            REFERENCED_IMAGE_SEQUENCE,
            *b"SQ",
            UNDEFINED,
            &mut with_length,
        );
        tag_and_length(SEQUENCE_DELIMITATION_ITEM, 4, &mut with_length);
        assert_eq!(
            all_tokens(&with_length, EXPLICIT),
            Err(TokenError::Decode {
                offset: 12,
                source: DecodeError::DelimiterWithLength {
                    tag: SEQUENCE_DELIMITATION_ITEM,
                    length: 4
                }
            })
        );
    }

    #[test]
    fn content_overrunning_a_defined_length_is_an_error() {
        // Covers: REQ-ENC-0006, REQ-PARSE-0006
        // An item claiming 100 bytes inside a 30-byte sequence.
        let mut items = Vec::new();
        tag_and_length(ITEM, 100, &mut items);
        items.extend_from_slice(&[0; 22]);
        let mut bytes = sq_defined(REFERENCED_IMAGE_SEQUENCE, &items);
        bytes.extend_from_slice(&[0; 200]); // enough input, but not enough sequence
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::ExceedsEnclosingLength {
                offset: 12,
                end: 42
            })
        );

        // An element whose value runs past the end of its defined-length item.
        let mut item = Vec::new();
        tag_and_length(ITEM, 8, &mut item);
        item.extend_from_slice(&encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE^JOHN")]));
        let bytes = sq_defined(REFERENCED_IMAGE_SEQUENCE, &item);
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::ExceedsEnclosingLength {
                offset: 20,
                end: 28
            })
        );

        // A header straddling the end of its defined-length item: a 12-byte undefined-length SQ
        // header in a 4-byte item.
        let mut straddling = Vec::new();
        tag_and_length(ITEM, 4, &mut straddling);
        long_header(CONTENT_SEQUENCE, *b"SQ", UNDEFINED, &mut straddling);
        let bytes = sq_defined(REFERENCED_IMAGE_SEQUENCE, &straddling);
        assert_eq!(
            all_tokens(&bytes, EXPLICIT),
            Err(TokenError::ExceedsEnclosingLength {
                offset: 20,
                end: 24
            })
        );

        // A sequence longer than the input.
        let mut short = Vec::new();
        long_header(REFERENCED_IMAGE_SEQUENCE, *b"SQ", 64, &mut short);
        short.extend_from_slice(&[0; 16]);
        assert_eq!(
            all_tokens(&short, EXPLICIT),
            Err(TokenError::Decode {
                offset: 0,
                source: DecodeError::UnexpectedEof
            })
        );
    }

    #[test]
    fn unterminated_undefined_lengths_are_errors() {
        // Covers: REQ-ENC-0006, REQ-PARSE-0006
        let mut sequence = Vec::new();
        long_header(REFERENCED_IMAGE_SEQUENCE, *b"SQ", UNDEFINED, &mut sequence);
        assert_eq!(
            all_tokens(&sequence, EXPLICIT),
            Err(TokenError::UnterminatedSequence { opened_at: 0 })
        );

        let mut item = sequence.clone();
        tag_and_length(ITEM, UNDEFINED, &mut item);
        item.extend_from_slice(&uid_element());
        assert_eq!(
            all_tokens(&item, EXPLICIT),
            Err(TokenError::UnterminatedItem { opened_at: 12 })
        );
    }

    #[test]
    fn nesting_deeper_than_the_limit_is_an_error() {
        // Covers: REQ-PARSE-0006
        // Open sequences and items forever without closing any: 20 bytes of input per pair.
        let mut bytes = Vec::new();
        for _ in 0..TokenReader::MAX_DEPTH {
            long_header(REFERENCED_IMAGE_SEQUENCE, *b"SQ", UNDEFINED, &mut bytes);
            tag_and_length(ITEM, UNDEFINED, &mut bytes);
        }
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        let error = loop {
            match tokens.next_token() {
                Ok(Some(_)) => {}
                Ok(None) => panic!("input should not end cleanly"),
                Err(e) => break e,
            }
        };
        assert_eq!(
            error,
            TokenError::NestingTooDeep {
                offset: 20 * (TokenReader::MAX_DEPTH as u64 / 2)
            }
        );
        assert_eq!(tokens.depth(), TokenReader::MAX_DEPTH);
    }

    #[test]
    fn sequences_in_implicit_vr_streams() {
        // Covers: REQ-ENC-0004, REQ-ENC-0006, REQ-ENC-0007
        // Implicit VR LE: the SQ header is tag + length, and its VR comes from the dictionary.
        let items = item_undefined(&implicit_uid_element());
        let mut bytes = Vec::new();
        tag_and_length(REFERENCED_IMAGE_SEQUENCE, len_of(&items), &mut bytes);
        bytes.extend_from_slice(&items);

        let tokens = all_tokens(&bytes, IMPLICIT).expect("well-formed");
        let Token::Element { header, .. } = tokens[0] else {
            unreachable!()
        };
        assert_eq!(header.vr, Vr::Sq);
        assert_eq!(
            shape(&tokens),
            ["E(0008,1140)", "I", "E(0008,1155)", "/I", "/S"]
        );
        assert_eq!(tokens[4], Token::SequenceEnd { offset: 38 });
    }

    fn arb_element() -> impl Strategy<Value = RawElement<'static>> {
        (
            // Group FFFE is reserved for items and delimiters; anything else is a data element.
            any::<u16>().prop_filter("not the item group", |g| *g != 0xFFFE),
            any::<u16>(),
            any::<bool>(),
            proptest::collection::vec(any::<u8>(), 0..64),
        )
            .prop_map(|(group, elem, long_form, mut value)| {
                if value.len() % 2 == 1 {
                    value.push(0);
                }
                let vr = if long_form { Vr::Ob } else { Vr::Lo };
                RawElement::new(Tag::new(group, elem), vr, value)
            })
    }

    proptest! {
        #[test]
        fn tokens_reproduce_the_encoded_elements_and_offsets(
            // Covers: REQ-PARSE-0005
            elements in proptest::collection::vec(arb_element(), 0..16),
        ) {
            let bytes = encode_all(&elements);
            let mut tokens = TokenReader::new(&bytes, EXPLICIT);

            let mut expected_offset = 0_u64;
            for element in &elements {
                let Some(Token::Element { offset, header }) = tokens.next_token()? else {
                    panic!("expected an element");
                };
                prop_assert_eq!(offset, expected_offset);
                prop_assert_eq!(header.tag, element.tag);
                prop_assert_eq!(header.vr, element.vr);
                let value_len = u32::try_from(element.value.len()).expect("fits");
                prop_assert_eq!(header.length, Length::Defined(value_len));
                prop_assert_eq!(tokens.read_value()?, &element.value[..]);

                let header_len = if element.vr == Vr::Ob { 12 } else { 8 };
                expected_offset += header_len + u64::from(value_len);
                prop_assert_eq!(tokens.position(), expected_offset);
            }
            prop_assert_eq!(tokens.next_token()?, None);
        }

        #[test]
        fn skipping_and_reading_visit_the_same_offsets(
            // Covers: REQ-PARSE-0005
            elements in proptest::collection::vec(arb_element(), 0..16),
        ) {
            let bytes = encode_all(&elements);
            let mut reading = TokenReader::new(&bytes, EXPLICIT);
            let mut skipping = TokenReader::new(&bytes, EXPLICIT);
            loop {
                let (a, b) = (reading.next_token()?, skipping.next_token()?);
                prop_assert_eq!(a, b);
                if a.is_none() {
                    break;
                }
                reading.read_value()?;
                skipping.skip_value()?;
                prop_assert_eq!(reading.position(), skipping.position());
            }
        }
    }

    // ---- Odd value lengths (PS3.5 §7.1.1, Annex A.4; REQ-ENC-0009) ----

    /// An Explicit VR LE element in the short length form with `value` as it is, odd or not:
    /// what a non-conformant producer writes, which `encode_element` would pad.
    fn unpadded(tag: Tag, vr: [u8; 2], value: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(&tag.group.to_le_bytes());
        out.extend_from_slice(&tag.element.to_le_bytes());
        out.extend_from_slice(&vr);
        out.extend_from_slice(&u16::try_from(value.len()).expect("fits").to_le_bytes());
        out.extend_from_slice(value);
    }

    fn odd(offset: u64, tag: Tag, length: u32) -> ConformanceWarning {
        ConformanceWarning::new(offset, tag, WarningKind::OddLength { length })
    }

    #[test]
    fn odd_value_length_is_read_as_is_with_a_warning() {
        // Covers: REQ-ENC-0009
        let mut bytes = Vec::new();
        unpadded(tags::PATIENT_NAME, *b"PN", b"DOE", &mut bytes); // offset 0, odd
        unpadded(tags::PATIENT_ID, *b"LO", b"12", &mut bytes); // offset 11, even

        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        next_element(&mut tokens);
        assert_eq!(tokens.read_value().expect("value"), b"DOE");
        assert_eq!(tokens.warnings(), [odd(0, tags::PATIENT_NAME, 3)]);
        next_element(&mut tokens);
        assert_eq!(tokens.read_value().expect("value"), b"12");
        assert_eq!(tokens.next_token(), Ok(None));
        assert_eq!(tokens.take_warnings(), [odd(0, tags::PATIENT_NAME, 3)]);
        assert!(tokens.warnings().is_empty(), "taken");
    }

    #[test]
    fn a_strict_reader_fails_on_an_odd_value_length() {
        // Covers: REQ-ENC-0009
        let mut bytes = Vec::new();
        unpadded(tags::PATIENT_ID, *b"LO", b"12", &mut bytes);
        unpadded(tags::PATIENT_NAME, *b"PN", b"DOE", &mut bytes); // offset 10
        let mut tokens = TokenReader::new(&bytes, EXPLICIT).with_strict(true);
        next_element(&mut tokens);
        assert_eq!(
            tokens.next_token(),
            Err(TokenError::NonConformant(odd(10, tags::PATIENT_NAME, 3)))
        );
    }

    #[test]
    fn odd_fragments_and_offset_table_warn_under_the_item_tag() {
        // Covers: REQ-ENC-0009
        // OB header 12 bytes, offset table item 8 + 3 bytes, fragment item at 23.
        let mut bytes = Vec::new();
        long_header(PIXEL_DATA, *b"OB", UNDEFINED, &mut bytes);
        bytes.extend_from_slice(&item_defined(&[1, 2, 3]));
        bytes.extend_from_slice(&item_defined(&[4, 5, 6, 7, 8]));
        tag_and_length(SEQUENCE_DELIMITATION_ITEM, 0, &mut bytes);

        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        while tokens.next_token().expect("token").is_some() {}
        assert_eq!(tokens.warnings(), [odd(12, ITEM, 3), odd(23, ITEM, 5)]);

        // Even fragments do not warn.
        let even = encapsulated(&[0], &[&[1, 2], &[3, 4, 5, 6]]);
        let mut tokens = TokenReader::new(&even, EXPLICIT);
        while tokens.next_token().expect("token").is_some() {}
        assert!(tokens.warnings().is_empty());
    }

    #[test]
    fn odd_lengths_inside_items_and_implicit_vr_streams_warn_too() {
        // Covers: REQ-ENC-0009
        // Implicit VR LE: tag and 4-byte length, here inside an undefined-length UN sequence,
        // whose items are Implicit VR LE whatever the enclosing encoding.
        let mut content = Vec::new();
        tag_and_length(tags::PATIENT_NAME, 3, &mut content);
        content.extend_from_slice(b"DOE");
        let bytes = undefined(Tag::new(0x0009, 0x1010), *b"UN", &item_undefined(&content));

        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        while tokens.next_token().expect("token").is_some() {}
        // UN header 12 bytes, item header 8: the element's tag is at 20.
        assert_eq!(tokens.warnings(), [odd(20, tags::PATIENT_NAME, 3)]);
    }

    /// Short-form VRs, so `unpadded` can write any of them.
    const SHORT_VRS: &[(Tag, [u8; 2])] = &[
        (tags::SPECIFIC_CHARACTER_SET, *b"CS"),
        (tags::STUDY_DATE, *b"DA"),
        (tags::PATIENT_NAME, *b"PN"),
        (tags::PATIENT_ID, *b"LO"),
        (tags::SLICE_THICKNESS, *b"DS"),
        (tags::ROWS, *b"US"),
    ];

    proptest! {
        #[test]
        fn every_odd_length_warns_once_and_strict_rejects_iff_any(
            lengths in proptest::collection::vec(0_usize..9, SHORT_VRS.len()),
        ) {
            // Covers: REQ-ENC-0009
            let mut bytes = Vec::new();
            let mut expected = Vec::new();
            for (&(tag, vr), &len) in SHORT_VRS.iter().zip(&lengths) {
                let offset = u64::try_from(bytes.len()).expect("fits");
                if len % 2 == 1 {
                    expected.push(odd(offset, tag, u32::try_from(len).expect("fits")));
                }
                unpadded(tag, vr, &vec![b'7'; len], &mut bytes);
            }

            let mut tokens = TokenReader::new(&bytes, EXPLICIT);
            while let Some(token) = tokens.next_token().expect("token") {
                if let Token::Element { header, .. } = token {
                    let value = tokens.read_value().expect("value");
                    prop_assert_eq!(header.length, Length::Defined(len_of(value)), "read as is");
                }
            }
            prop_assert_eq!(tokens.warnings(), &expected[..]);

            let strict = all_tokens_strict(&bytes);
            match expected.first() {
                None => prop_assert!(strict.is_ok()),
                Some(first) => prop_assert_eq!(strict, Err(TokenError::NonConformant(*first))),
            }
        }
    }

    fn all_tokens_strict(bytes: &[u8]) -> Result<(), TokenError> {
        let mut tokens = TokenReader::new(bytes, EXPLICIT).with_strict(true);
        while tokens.next_token()?.is_some() {}
        Ok(())
    }
}
