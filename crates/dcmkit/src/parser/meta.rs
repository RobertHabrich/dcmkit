//! Where the File Meta Information of a Part-10 file ends, and how it is encoded (PS3.10 §7.1,
//! Table 7.1-1): the one rule that the reader and the minimal-change edit share, for the File Meta
//! Information after the File Preamble and `DICM` prefix, and for the group-0002 elements a bare
//! data set begins with (REQ-PARSE-0007) alike.
//!
//! The File Meta Information is group 0002 in Explicit VR Little Endian, led by its Group Length
//! (0002,0000), a UL counting the bytes after its own value up to the end of the group. Where
//! that holds — the Group Length is the first element, and the group reads as Explicit VR Little
//! Endian exactly up to where it says the group ends — the group ends there, whatever it holds.
//! Where it does not, the File Meta Information is damaged, and ends where group 0002 does: at
//! the first element of another group, read from its start in Explicit VR Little Endian, or in
//! Implicit VR Little Endian if the first element does not read as Explicit VR.

use std::io;

use crate::core::Tag;
use crate::dictionary::tags;
use crate::encoding::{
    ConformanceWarning, DecodeError, Length, TransferSyntax, WarningKind, decode_element_header,
};

use crate::parser::error::{ParseError, TokenError};
use crate::parser::source::{Source, SourceError};
use crate::parser::token::{self, Tokens};
use crate::parser::{HEADER_LEN, META_TRANSFER_SYNTAX, io_error, raw};

/// The group of the File Meta Information (PS3.10 §7.1).
const META_GROUP: u16 = tags::FILE_META_INFORMATION_GROUP_LENGTH.group;

/// Where the File Meta Information of a Part-10 file ends, as [`locate`] finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::parser) struct MetaExtent {
    /// The first byte after the group: where the data set starts.
    pub(in crate::parser) end: u64,
    /// The encoding the group is in: Explicit VR Little Endian, unless it is damaged so.
    pub(in crate::parser) encoding: TransferSyntax,
    /// How the group departs from PS3.10 §7.1, if it does; `None` for one its Group Length ends.
    pub(in crate::parser) damage: Option<ConformanceWarning>,
}

/// Finds where the File Meta Information of `source` ends, which starts at `start`: after the
/// File Preamble and `DICM` prefix of a Part-10 file ([`META_START`](crate::parser::META_START)),
/// or at the start of a bare data set led by group 0002. By its Group Length (0002,0000) if that is
/// its first element, holding four bytes or more, and the group reads as Explicit VR Little Endian
/// exactly up to where it says; else, the group being damaged, at the first element of another
/// group, read in Explicit VR Little Endian, or in Implicit VR Little Endian if its first element,
/// of group 0002, does not read as Explicit VR (its VR is no VR). One that begins with another
/// group is empty, in the encoding the standard gives it; one that no other group follows ends with
/// the input, unless its Group Length says it goes on past it, which a group cut short does.
///
/// Only headers are read, values skipped, and every length is checked against the source before
/// it is acted on. The position is left unknown.
///
/// # Errors
/// The error where a damaged group stops reading in the encoding found: a group-0002 element
/// that does not read in it, or runs past the end of the input; for a group cut short, a
/// [`DecodeError::UnexpectedEof`] where its Group Length's value ends, as the reader reports it.
/// [`ParseError::Io`] if the source fails.
pub(in crate::parser) fn locate<'a, S: Source<'a>>(
    source: &mut S,
    start: u64,
) -> Result<MetaExtent, ParseError> {
    let declared = match read_group_length(source, start) {
        Ok((tag, Some(length))) if tag == tags::FILE_META_INFORMATION_GROUP_LENGTH => {
            Some((source.position(), length))
        }
        Ok(_) | Err(GroupLengthError::Decode(_)) => None,
        Err(GroupLengthError::Io(error)) => return Err(io_error(start, &error)),
    };
    if let Some((value_end, length)) = declared {
        let end = value_end.saturating_add(u64::from(length));
        if reads_exactly_to(source, start, end)? {
            return Ok(MetaExtent {
                end,
                encoding: META_TRANSFER_SYNTAX,
                damage: None,
            });
        }
    }

    let explicit = first_reads_as_explicit(source, start)?;
    let encoding = if explicit {
        META_TRANSFER_SYNTAX
    } else {
        TransferSyntax::ImplicitVrLittleEndian
    };
    at_start(source, start)?;
    let end = raw::meta_group_len(source, encoding)?;
    // A group that runs to the end of the input, shorter than its Group Length says, is cut
    // short: where another group would have started is not known. In Implicit VR the Group
    // Length's value is where it is in Explicit VR, its 4-byte length in place of VR and length.
    let said = match declared {
        Some(declared) => Some(declared),
        None if !explicit => implicit_group_length(source, start)?,
        None => None,
    };
    if let Some((value_end, length)) = said
        && end == source.end()
        && value_end.saturating_add(u64::from(length)) > end
    {
        return Err(ParseError::Decode {
            offset: value_end,
            source: DecodeError::UnexpectedEof,
        });
    }
    let group_length = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    let (tag, kind) = match (explicit, declared) {
        (false, _) => (
            first_tag(source, start)?,
            WarningKind::FileMetaNotExplicitVrLittleEndian,
        ),
        (true, Some((value_end, declared))) => (
            group_length,
            WarningKind::FileMetaGroupLengthMismatch {
                declared,
                actual: end.saturating_sub(value_end),
            },
        ),
        (true, None) => (group_length, WarningKind::MissingFileMetaGroupLength),
    };
    Ok(MetaExtent {
        end,
        encoding,
        damage: Some(ConformanceWarning::new(start, tag, kind)),
    })
}

/// Moves `source` to `start`, where the File Meta Information starts.
fn at_start<'a, S: Source<'a>>(source: &mut S, start: u64) -> Result<(), ParseError> {
    source.seek_to(start).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            ParseError::Decode {
                offset: start,
                source: DecodeError::UnexpectedEof,
            }
        } else {
            io_error(start, &error)
        }
    })
}

/// Whether the File Meta Information of `source`, from `start`, reads as Explicit VR Little Endian
/// from its first element, `end` included, exactly up to `end`: every element, item and delimiter
/// in it, and none running past it.
fn reads_exactly_to<'a, S: Source<'a>>(
    source: &mut S,
    start: u64,
    end: u64,
) -> Result<bool, ParseError> {
    if end > source.end() {
        return Ok(false);
    }
    at_start(source, start)?;
    let mut tokens = Tokens::with_base_offset(source.cursor(), META_TRANSFER_SYNTAX, 0);
    loop {
        if let Err(error) = tokens.skip_value() {
            return rule_out(error);
        }
        let at = tokens.position();
        if at > end {
            return Ok(false);
        }
        if at == end && tokens.depth() == 0 {
            return Ok(true);
        }
        match tokens.next_token() {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(false),
            Err(error) => return rule_out(error),
        }
    }
}

/// What `error` says of the Group Length met it: that it does not end the group, unless the
/// source failed, which says nothing about it.
fn rule_out(error: TokenError) -> Result<bool, ParseError> {
    match error {
        TokenError::Io { .. } => Err(error.into()),
        _ => Ok(false),
    }
}

/// Whether the first element of the File Meta Information of `source`, at `start`, reads as
/// Explicit VR: it does unless it is of group 0002 and its header does not decode so. One of
/// another group, or none at all, leaves the group empty, in the encoding the standard gives it.
fn first_reads_as_explicit<'a, S: Source<'a>>(
    source: &mut S,
    start: u64,
) -> Result<bool, ParseError> {
    if !led_by_meta_group(source, start)? {
        return Ok(true);
    }
    at_start(source, start)?;
    match source.read_header(|reader| decode_element_header(reader, META_TRANSFER_SYNTAX)) {
        Ok(_) => Ok(true),
        Err(SourceError::Decode(_)) => Ok(false),
        Err(SourceError::Io(error)) => Err(io_error(start, &error)),
    }
}

/// Whether what `source` holds at `start` begins with a tag of group 0002, read little endian,
/// as the File Meta Information is encoded (PS3.10 §7.1) in Explicit VR Little Endian, or, damaged
/// so, in Implicit VR Little Endian.
pub(in crate::parser) fn led_by_meta_group<'a, S: Source<'a>>(
    source: &mut S,
    start: u64,
) -> Result<bool, ParseError> {
    let mut group = [0; 2];
    let whole = source
        .read_at(start, &mut group)
        .map_err(|error| io_error(start, &error))?;
    Ok(whole && u16::from_le_bytes(group) == META_GROUP)
}

/// Where the value of the Group Length (0002,0000) of a File Meta Information in Implicit VR
/// Little Endian ends, and the length it holds, if its first element is that and holds four bytes
/// or more (PS3.5 §7.1.3): its tag, a 4-byte length, then the value.
fn implicit_group_length<'a, S: Source<'a>>(
    source: &mut S,
    start: u64,
) -> Result<Option<(u64, u32)>, ParseError> {
    let mut bytes = [0; 12];
    let whole = source
        .read_at(start, &mut bytes)
        .map_err(|error| io_error(start, &error))?;
    let [t0, t1, t2, t3, l0, l1, l2, l3, v0, v1, v2, v3] = bytes;
    let tag = token::tag_of([t0, t1, t2, t3], META_TRANSFER_SYNTAX.byte_order());
    let length = u32::from_le_bytes([l0, l1, l2, l3]);
    if !whole || tag != tags::FILE_META_INFORMATION_GROUP_LENGTH || length < 4 {
        return Ok(None);
    }
    let value_end = (start + HEADER_LEN).saturating_add(u64::from(length));
    Ok(Some((value_end, u32::from_le_bytes([v0, v1, v2, v3]))))
}

/// The tag of the first element of the File Meta Information of `source`, at `start`, read little
/// endian.
fn first_tag<'a, S: Source<'a>>(source: &mut S, start: u64) -> Result<Tag, ParseError> {
    let mut bytes = [0; 4];
    source
        .read_at(start, &mut bytes)
        .map_err(|error| io_error(start, &error))?;
    Ok(token::tag_of(bytes, META_TRANSFER_SYNTAX.byte_order()))
}

/// Why the element where the File Meta Information Group Length belongs could not be read.
pub(in crate::parser) enum GroupLengthError {
    Decode(DecodeError),
    Io(io::Error),
}

impl GroupLengthError {
    /// The error of what starts at `offset`.
    pub(in crate::parser) fn at(self, offset: u64) -> ParseError {
        match self {
            Self::Decode(source) => ParseError::Decode { offset, source },
            Self::Io(error) => io_error(offset, &error),
        }
    }
}

/// Reads the element at `start`, the start of the File Meta Information, moving past it: its tag,
/// and, in its first four bytes, the group length (0002,0000) it should be, if it holds that many.
/// Its value is checked against the input but no more of it is read, whatever it claims.
pub(in crate::parser) fn read_group_length<'a, S: Source<'a>>(
    source: &mut S,
    start: u64,
) -> Result<(Tag, Option<u32>), GroupLengthError> {
    source.seek_to(start).map_err(GroupLengthError::Io)?;
    let header = source
        .read_header(|reader| decode_element_header(reader, META_TRANSFER_SYNTAX))
        .map_err(|error| match error {
            SourceError::Decode(source) => GroupLengthError::Decode(source),
            SourceError::Io(error) => GroupLengthError::Io(error),
        })?;
    let length = match header.length {
        Length::Defined(length) => length,
        Length::Undefined => {
            return Err(GroupLengthError::Decode(
                DecodeError::UndefinedLengthUnsupported,
            ));
        }
    };
    if u64::from(length) > source.remaining() {
        return Err(GroupLengthError::Decode(DecodeError::UnexpectedEof));
    }
    let mut value = [0; 4];
    let holds_length = length >= 4
        && source
            .read_at(source.position(), &mut value)
            .map_err(GroupLengthError::Io)?;
    source.skip(length).map_err(|error| match error {
        SourceError::Decode(source) => GroupLengthError::Decode(source),
        SourceError::Io(error) => GroupLengthError::Io(error),
    })?;
    Ok((header.tag, holds_length.then(|| u32::from_le_bytes(value))))
}
