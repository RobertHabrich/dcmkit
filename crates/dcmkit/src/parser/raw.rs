//! Bare data sets without the Part-10 header (REQ-PARSE-0007).
//!
//! ACR-NEMA files, and files written by applications that skipped PS3.10, begin directly with the
//! data set's first element: no 128-byte File Preamble, no `DICM` magic, and often no File Meta
//! Information, so nothing declares the transfer syntax. On request ([`ReadOptions::allow_raw`])
//! the reader infers it from the first elements instead: each of Implicit VR Little Endian,
//! Explicit VR Little Endian and Explicit VR Big Endian is tried, and the input is read only if
//! exactly one of them decodes its first elements as a well-formed data set (PS3.5 §7.1, §7.5).
//! Anything else — garbage, or input that reads plausibly more than one way — is rejected with
//! [`ParseError::UnrecognizedEncoding`] rather than guessed at.
//!
//! Input led by group 0002 is led by File Meta Information, found as that of a Part-10 file is
//! (REQ-PARSE-0017, [`meta::locate`](crate::parser::meta::locate)): it ends where its Group Length
//! (0002,0000) says, if it reads in Explicit VR Little Endian exactly up to there, and else,
//! damaged, at the first element of another group, read in Explicit VR Little Endian, or in
//! Implicit VR Little Endian if its first element does not read as Explicit VR. A damaged one is
//! read as a damaged Part-10 one is, with a conformance warning. Only where no end is found so is
//! its encoding inferred like any other's.

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::encoding::{ByteOrder, ElementHeader, Length, TransferSyntax};
use crate::object::{DataElement, Dataset, DicomFile, FileMeta, Origin};

use crate::object::TagPath;
use crate::parser::error::{EncodingPart, ParseError, TokenError};
use crate::parser::materialize::{Stop, Stopped, Stream, StreamKind, unread_dataset};
use crate::parser::meta::MetaExtent;
use crate::parser::source::Source;
use crate::parser::token::{Token, Tokens};
use crate::parser::{Decoder, io_error};

/// The encodings a bare data set may be in: those of PS3.5 §10 that are not deflated, since the
/// first elements of a deflated stream are not readable as elements at all.
const CANDIDATES: [TransferSyntax; 3] = [
    TransferSyntax::ImplicitVrLittleEndian,
    TransferSyntax::ExplicitVrLittleEndian,
    TransferSyntax::ExplicitVrBigEndian,
];

/// How many top-level elements must read well in a candidate encoding. Fewer suffice when the
/// input holds fewer.
const PROBE_ELEMENTS: usize = 8;

/// The group of the File Meta Information elements (PS3.10 §7.1).
const META_GROUP: u16 = tags::FILE_META_INFORMATION_GROUP_LENGTH.group;

/// Reads `source`, which lacks the Part-10 header, as a bare data set whose first elements are in
/// the encoding `inferred`.
///
/// A leading group-0002 File Meta group is read as File Meta Information, in the encoding
/// inferred for it: up to where `located` says it ends, if it is found as a Part-10 file's is
/// ([`meta::locate`](crate::parser::meta::locate)), else up to the first element of another group. A
/// damaged one is a conformance warning, or with [`ReadOptions::strict`](crate::parser::ReadOptions) a
/// diagnostic of a recovering read, and a strict read that does not recover fails with it. As in a
/// Part-10 file, the data set that follows need not share that encoding: it is read in the
/// transfer syntax the group names or, if the group names none, in the encoding inferred from its
/// own first elements.
pub(in crate::parser) fn read_raw<'a, S: Source<'a>>(
    source: &mut S,
    inferred: TransferSyntax,
    located: Option<MetaExtent>,
    decoder: &mut Decoder,
) -> Result<DicomFile<'a>, Box<Stopped<DicomFile<'a>>>> {
    let file = |meta: Dataset<'a>, dataset, meta_group, declared| {
        raw_file(meta, dataset, inferred, meta_group, declared)
    };
    let input = Stream::input(source.end());
    let (mut meta, meta_len) = raw_meta(source, inferred, located, decoder)?;
    let declared = FileMeta::new(meta.clone())
        .transfer_syntax_uid()
        .map(str::to_owned);
    let transfer_syntax = match &declared {
        Some(uid) => TransferSyntax::from_uid(uid).ok_or_else(|| {
            let error = ParseError::UnsupportedTransferSyntax {
                offset: 0,
                uid: declared.clone(),
            };
            (error, TagPath::element(tags::TRANSFER_SYNTAX_UID))
        }),
        None => undeclared_syntax(source, inferred, meta_len),
    };
    let transfer_syntax = match transfer_syntax {
        Ok(transfer_syntax) => transfer_syntax,
        Err((error, path)) => {
            let partial = file(meta, unread_dataset(), meta_len > 0, declared.is_some());
            let stop = Stop::new(error, path, meta_len, input);
            return Err(Box::new(Stopped::new(partial, stop)));
        }
    };
    if declared.is_none() {
        meta.insert(transfer_syntax_uid_element(transfer_syntax));
    }

    let (meta_group, declared) = (meta_len > 0, declared.is_some());
    match decoder.main_dataset(source, transfer_syntax) {
        Ok(dataset) => Ok(file(meta, dataset, meta_group, declared)),
        Err(stopped) => Err(Box::new(
            stopped.map(|dataset| file(meta, dataset, meta_group, declared)),
        )),
    }
}

/// Reads the File Meta Information of `source`, a bare data set whose first elements are in the
/// encoding `inferred`, as [`read_raw`] does, and no more: the File Meta Information, its origin,
/// and where the data set starts. A transfer syntax the group names is not resolved, so one the
/// library cannot decode is no error; where it names none, the one [`read_raw`] infers for the
/// data set is added, as it adds it.
pub(in crate::parser) fn read_raw_header<'a, S: Source<'a>>(
    source: &mut S,
    inferred: TransferSyntax,
    located: Option<MetaExtent>,
    decoder: &mut Decoder,
) -> Result<(FileMeta<'a>, Origin, u64), ParseError> {
    let (mut meta, meta_len) =
        raw_meta(source, inferred, located, decoder).map_err(|stopped| stopped.stop.error)?;
    let declared = FileMeta::new(meta.clone()).transfer_syntax_uid().is_some();
    if !declared {
        let transfer_syntax =
            undeclared_syntax(source, inferred, meta_len).map_err(|(error, _)| error)?;
        meta.insert(transfer_syntax_uid_element(transfer_syntax));
    }
    let origin = Origin::Raw {
        inferred,
        meta_group: meta_len > 0,
        transfer_syntax_declared: declared,
    };
    Ok((FileMeta::new(meta), origin, meta_len))
}

/// The file [`read_raw`] gives: File Meta Information `meta` and data set `dataset`, of a bare
/// data set whose first elements are in the encoding `inferred`.
fn raw_file<'a>(
    meta: Dataset<'a>,
    dataset: Dataset<'a>,
    inferred: TransferSyntax,
    meta_group: bool,
    declared: bool,
) -> DicomFile<'a> {
    DicomFile::new(FileMeta::new(meta), dataset).with_origin(Origin::Raw {
        inferred,
        meta_group,
        transfer_syntax_declared: declared,
    })
}

/// Reads the leading group-0002 File Meta group of `source`, a bare data set whose first elements
/// are in the encoding `inferred`, as [`read_raw`] says. Returns it, empty if there is none, and
/// where it ends: where the data set starts.
fn raw_meta<'a, S: Source<'a>>(
    source: &mut S,
    inferred: TransferSyntax,
    located: Option<MetaExtent>,
    decoder: &mut Decoder,
) -> Result<(Dataset<'a>, u64), Box<Stopped<DicomFile<'a>>>> {
    let file = |meta: Dataset<'a>, dataset, meta_group, declared| {
        raw_file(meta, dataset, inferred, meta_group, declared)
    };
    // Whether File Meta Information decoded only in part declares the transfer syntax.
    let names_transfer_syntax =
        |meta: &Dataset<'_>| FileMeta::new(meta.clone()).transfer_syntax_uid().is_some();
    let input = Stream::input(source.end());
    let failed = |error: ParseError, at, meta: Dataset<'a>, meta_group, declared| {
        let partial = file(meta, unread_dataset(), meta_group, declared);
        let stop = Stop::new(error, TagPath::default(), at, input);
        Box::new(Stopped::new(partial, stop))
    };

    let meta_len = match located.map(|extent| (extent.end, extent.damage)) {
        Some((end, None)) => end,
        Some((end, Some(damage))) => {
            if decoder.strict && !decoder.recovering {
                let error = ParseError::NonConformant(damage);
                let partial = file(unread_dataset(), unread_dataset(), true, false);
                let path = TagPath::element(damage.tag);
                let stop = Stop::new(error, path, damage.offset, input);
                return Err(Box::new(Stopped::new(partial, stop)));
            }
            decoder.meta_damage(damage, input);
            end
        }
        None => match meta_group_len(source, inferred) {
            Ok(len) => len,
            Err(error) => {
                // A defect among the leading group-0002 elements. Decoding the input from its start
                // meets it after the elements before it, the File Meta Information so far: so a
                // recovering read does. A read that does not recover fails with it as found.
                let at = error.offset();
                let partial_meta = if decoder.recovering && source.seek_to(0).is_ok() {
                    decoder.stream(source.cursor(), inferred).err()
                } else {
                    None
                };
                let stopped = partial_meta.unwrap_or_else(|| {
                    let stop = Stop::new(error, TagPath::default(), at, input);
                    Stopped::new(unread_dataset(), stop)
                });
                return Err(Box::new(stopped.map(|meta| {
                    let declared = names_transfer_syntax(&meta);
                    file(meta, unread_dataset(), true, declared)
                })));
            }
        },
    };
    let meta_bytes = source.read_range(0, meta_len).map_err(|error| {
        let unread = unread_dataset();
        failed(io_error(0, &error), 0, unread, meta_len > 0, false)
    })?;
    let meta = match decoder.buffer(meta_bytes, inferred, 0, StreamKind::Input) {
        Ok(meta) => meta,
        Err(stopped) => {
            return Err(Box::new(stopped.map(|meta| {
                let declared = names_transfer_syntax(&meta);
                file(meta, unread_dataset(), meta_len > 0, declared)
            })));
        }
    };
    Ok((meta, meta_len))
}

/// The transfer syntax of the data set of `source`, a bare data set whose File Meta Information,
/// if it has any, names none, and ends at `meta_len`, the position: the encoding `inferred` from
/// the first elements if there is no such group or nothing follows it, else the one inferred from
/// the data set's own first elements. The error, and the element it is about, where that infers
/// none.
fn undeclared_syntax<'a, S: Source<'a>>(
    source: &mut S,
    inferred: TransferSyntax,
    meta_len: u64,
) -> Result<TransferSyntax, (ParseError, TagPath)> {
    if meta_len == 0 || meta_len == source.end() {
        return Ok(inferred);
    }
    match infer(source) {
        Ok(Some(transfer_syntax)) => Ok(transfer_syntax),
        Ok(None) => Err((unrecognized_dataset(meta_len), TagPath::root())),
        Err(error) => Err((error, TagPath::root())),
    }
}

/// The refusal of a data set after leading group-0002 elements, at `offset` where they end, whose
/// encoding does not infer.
const fn unrecognized_dataset(offset: u64) -> ParseError {
    ParseError::UnrecognizedEncoding {
        offset,
        part: EncodingPart::Dataset,
    }
}

/// The one candidate encoding in which the first elements from the position of `source` read as
/// a data set, if exactly one does; the position is left where it was. Each candidate reads only
/// as far as it takes to tell, and values are skipped, not read, so this costs a few headers
/// however long the input is. Fails only if the source does.
pub(in crate::parser) fn infer<'a, S: Source<'a>>(
    source: &mut S,
) -> Result<Option<TransferSyntax>, ParseError> {
    let start = source.position();
    let mut plausible = None;
    for transfer_syntax in CANDIDATES {
        if probe(source.cursor(), transfer_syntax)? {
            if plausible.is_some() {
                plausible = None;
                source
                    .seek_to(start)
                    .map_err(|error| io_error(start, &error))?;
                break;
            }
            plausible = Some(transfer_syntax);
        }
        source
            .seek_to(start)
            .map_err(|error| io_error(start, &error))?;
    }
    Ok(plausible)
}

/// Whether the first [`PROBE_ELEMENTS`] top-level elements from the position of `source` — all of
/// them, if fewer — read as a data set in `transfer_syntax`, with any sequences among them
/// well-formed. A leading File Meta group is probed to its end only, since the data set after it
/// may be encoded differently.
///
/// The token reader checks the structure: valid VR codes under explicit VR, lengths that fit the
/// input, items only inside sequences, delimiters where they belong. On top of that, the elements
/// must look like a stored data set's (see [`plausible_next`]). Garbage fails one of these checks
/// within a few elements; a wrong byte order or VR form fails them at the first element, whose
/// length then reads as another, almost always impossible, number.
///
/// Fails only if the source does: anything else wrong with the input just rules the candidate out.
fn probe<'a, S: Source<'a>>(
    source: S,
    transfer_syntax: TransferSyntax,
) -> Result<bool, ParseError> {
    let mut tokens = Tokens::with_base_offset(source, transfer_syntax, 0);
    let mut previous = None;
    let mut seen = 0;
    while seen < PROBE_ELEMENTS {
        let top_level = tokens.depth() == 0;
        if top_level && previous.is_some_and(|previous: Tag| previous.group == META_GROUP) {
            match group_ahead(&mut tokens) {
                Ok(Some((_, group))) if group != META_GROUP => break,
                Ok(_) => {}
                Err(error) => return rule_out(error),
            }
        }
        match tokens.next_token() {
            Ok(None) => break,
            Ok(Some(Token::Element { header, .. })) if top_level => {
                if !plausible_next(previous, &header) {
                    return Ok(false);
                }
                previous = Some(header.tag);
                seen += 1;
            }
            // Inside a sequence: the reader has validated the token.
            Ok(Some(_)) => {}
            Err(error) => return rule_out(error),
        }
    }
    Ok(seen > 0)
}

/// What `error` says of the candidate met it: not this one, unless the source failed, which says
/// nothing about the candidate.
fn rule_out(error: TokenError) -> Result<bool, ParseError> {
    match error {
        TokenError::Io { .. } => Err(error.into()),
        _ => Ok(false),
    }
}

/// Whether `header` can follow the element tagged `previous` at the top level of a stored data
/// set: tags strictly ascending (PS3.5 §7.1); no Command group 0000, which belongs to a DIMSE
/// message rather than a stored data set (PS3.7 §6.3), nor group FFFF, which no element may use
/// (PS3.5 §7.1); and a group length (gggg,0000) a single UL of 4 bytes (PS3.5 §7.2).
///
/// An odd value length does not count against a candidate: reading accepts it with a warning
/// (REQ-ENC-0009), so a bare data set with one reads as a Part-10 file with one does.
fn plausible_next(previous: Option<Tag>, header: &ElementHeader) -> bool {
    let tag = header.tag;
    let ascending = previous.is_none_or(|previous| previous < tag);
    let group_allowed = tag.group != 0x0000 && tag.group != 0xFFFF;
    let length_plausible = tag.element != 0x0000 || header.length == Length::Defined(4);
    ascending && group_allowed && length_plausible
}

/// The byte length of the group-0002 elements `source` begins with, read in `transfer_syntax`:
/// up to the first top-level element of another group, whose header is left undecoded since it
/// may be in another encoding. Zero when it begins with another group. Their values are skipped.
pub(in crate::parser) fn meta_group_len<'a, S: Source<'a>>(
    source: &mut S,
    transfer_syntax: TransferSyntax,
) -> Result<u64, ParseError> {
    let end = source.end();
    let mut tokens = Tokens::with_base_offset(source.cursor(), transfer_syntax, 0);
    loop {
        if tokens.depth() == 0
            && let Some((position, group)) = group_ahead(&mut tokens)?
            && group != META_GROUP
        {
            return Ok(position);
        }
        if tokens.next_token()?.is_none() {
            return Ok(end);
        }
    }
}

/// The position of the next tag `tokens` will read, once any pending value is skipped, and that
/// tag's group, read in the reader's byte order without decoding the rest of the header. `None`
/// if fewer than two bytes are left.
fn group_ahead<'a, S: Source<'a>>(
    tokens: &mut Tokens<S>,
) -> Result<Option<(u64, u16)>, TokenError> {
    let Some(pair) = tokens.peek::<2>()? else {
        return Ok(None);
    };
    let group = match tokens.transfer_syntax().byte_order() {
        ByteOrder::LittleEndian => u16::from_le_bytes(pair),
        ByteOrder::BigEndian => u16::from_be_bytes(pair),
    };
    Ok(Some((tokens.position(), group)))
}

/// A Transfer Syntax UID (0002,0010) naming `transfer_syntax`, NUL-padded to even length
/// (PS3.5 §6.2, VR UI).
fn transfer_syntax_uid_element(transfer_syntax: TransferSyntax) -> DataElement<'static> {
    let mut value = transfer_syntax.uid().as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    DataElement::bytes(tags::TRANSFER_SYNTAX_UID, Vr::Ui, value)
}

#[cfg(test)]
mod tests {
    use super::PROBE_ELEMENTS;
    use crate::core::{Tag, Vr};
    use crate::dictionary::tags;
    use crate::encoding::{
        ByteOrder, TransferSyntax, implicit_vr, swap_value_bytes, uses_long_length_form,
    };
    use crate::object::{DicomFile, Origin};
    use crate::parser::ReadOptions;
    use crate::parser::{EncodingPart, ParseError, read_file, read_file_with};
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    const IMPLICIT_LE: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
    const EXPLICIT_LE: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
    const EXPLICIT_BE: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
    const ENCODINGS: [TransferSyntax; 3] = [IMPLICIT_LE, EXPLICIT_LE, EXPLICIT_BE];
    const RAW: ReadOptions = ReadOptions::new().with_allow_raw(true);

    fn put_u16(order: ByteOrder, value: u16, out: &mut Vec<u8>) {
        out.extend_from_slice(&match order {
            ByteOrder::LittleEndian => value.to_le_bytes(),
            ByteOrder::BigEndian => value.to_be_bytes(),
        });
    }

    fn put_u32(order: ByteOrder, value: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&match order {
            ByteOrder::LittleEndian => value.to_le_bytes(),
            ByteOrder::BigEndian => value.to_be_bytes(),
        });
    }

    /// An element header in `ts`: tag, then the VR and a 2- or 4-byte length under explicit VR
    /// (PS3.5 §7.1.2), or a 4-byte length under implicit VR (PS3.5 §7.1.3).
    fn put_header(ts: TransferSyntax, tag: Tag, vr: Vr, length: u32, out: &mut Vec<u8>) {
        let order = ts.byte_order();
        put_u16(order, tag.group, out);
        put_u16(order, tag.element, out);
        if !ts.is_explicit_vr() {
            put_u32(order, length, out);
        } else if uses_long_length_form(vr) {
            out.extend_from_slice(vr.code().as_bytes());
            out.extend_from_slice(&[0, 0]);
            put_u32(order, length, out);
        } else {
            out.extend_from_slice(vr.code().as_bytes());
            put_u16(order, u16::try_from(length).expect("fits"), out);
        }
    }

    /// One element in `ts`, its VR the dictionary's. `value` is in the library's little-endian
    /// convention, swapped on the way out for a big-endian stream.
    fn put(ts: TransferSyntax, tag: Tag, value: &[u8], out: &mut Vec<u8>) {
        let vr = implicit_vr(tag);
        put_header(ts, tag, vr, u32::try_from(value.len()).expect("fits"), out);
        let mut value = value.to_vec();
        if ts.byte_order() == ByteOrder::BigEndian {
            swap_value_bytes(vr, &mut value);
        }
        out.extend_from_slice(&value);
    }

    /// A data set in `ts` with a group length, text and binary elements, a defined-length
    /// sequence of one item, and Pixel Data: 64 bytes of it, so the whole is longer than a
    /// Part-10 preamble and magic.
    fn sample(ts: TransferSyntax) -> Vec<u8> {
        let mut out = Vec::new();
        put(
            ts,
            Tag::new(0x0008, 0x0000),
            &26_u32.to_le_bytes(),
            &mut out,
        );
        put(ts, tags::SPECIFIC_CHARACTER_SET, b"ISO_IR 100", &mut out);
        let mut item = Vec::new();
        put(
            ts,
            tags::REFERENCED_SOP_INSTANCE_UID,
            b"1.2.3.4\0",
            &mut item,
        );
        let mut sequence = Vec::new();
        // An item header is tag and 4-byte length in any encoding (PS3.5 §7.5).
        put_u16(ts.byte_order(), tags::ITEM.group, &mut sequence);
        put_u16(ts.byte_order(), tags::ITEM.element, &mut sequence);
        put_u32(ts.byte_order(), len(&item), &mut sequence);
        sequence.extend_from_slice(&item);
        put_header(
            ts,
            tags::REFERENCED_IMAGE_SEQUENCE,
            Vr::Sq,
            len(&sequence),
            &mut out,
        );
        out.extend_from_slice(&sequence);
        put(ts, tags::PATIENT_NAME, b"DOE^JOHN", &mut out);
        put(ts, tags::ROWS, &512_u16.to_le_bytes(), &mut out);
        put(ts, tags::PIXEL_DATA, &[0xA5; 64], &mut out);
        out
    }

    fn len(bytes: &[u8]) -> u32 {
        u32::try_from(bytes.len()).expect("fits")
    }

    /// `ts` as a NUL-padded UI value (PS3.5 §6.2).
    fn uid_value(ts: TransferSyntax) -> Vec<u8> {
        let mut value = ts.uid().as_bytes().to_vec();
        if value.len() % 2 == 1 {
            value.push(0);
        }
        value
    }

    /// `dataset`, encoded in `ts`, wrapped in a Part-10 header that declares `ts`.
    fn part10(ts: TransferSyntax, dataset: &[u8]) -> Vec<u8> {
        let mut meta = Vec::new();
        put(
            EXPLICIT_LE,
            tags::TRANSFER_SYNTAX_UID,
            &uid_value(ts),
            &mut meta,
        );
        let mut out = vec![0; DicomFile::PREAMBLE_LEN];
        out.extend_from_slice(b"DICM");
        put(
            EXPLICIT_LE,
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            &len(&meta).to_le_bytes(),
            &mut out,
        );
        out.extend_from_slice(&meta);
        out.extend_from_slice(dataset);
        out
    }

    fn raw_origin(inferred: TransferSyntax, meta_group: bool, declared: bool) -> Origin {
        Origin::Raw {
            inferred,
            meta_group,
            transfer_syntax_declared: declared,
        }
    }

    #[test]
    fn each_encoding_of_a_bare_data_set_is_inferred_and_reads_like_its_part10_twin() {
        // Covers: REQ-PARSE-0007
        for ts in ENCODINGS {
            let bytes = sample(ts);
            let file = read_file_with(&bytes, RAW).expect("reads raw");
            assert_eq!(file.origin, raw_origin(ts, false, false), "{ts:?}");
            assert_eq!(file.meta.transfer_syntax(), Some(ts), "{ts:?}");
            assert_eq!(file.meta.elements().len(), 1, "only the added UID");

            let twin = part10(ts, &bytes);
            let twin = read_file(&twin).expect("reads Part-10");
            assert_eq!(file.dataset, twin.dataset, "{ts:?}");
            assert_eq!(twin.origin, Origin::Part10);
        }
    }

    #[test]
    fn strict_reading_still_rejects_a_bare_data_set() {
        // Covers: REQ-PARSE-0007
        for ts in ENCODINGS {
            let bytes = sample(ts);
            let missing_magic = Err(ParseError::MissingMagic { offset: 128 });
            assert_eq!(read_file(&bytes), missing_magic, "{ts:?}");
            assert_eq!(
                read_file_with(&bytes, ReadOptions::default()),
                missing_magic
            );
        }
    }

    #[test]
    fn a_part10_file_reads_as_part10_when_raw_is_allowed() {
        // Covers: REQ-PARSE-0007
        let bytes = part10(EXPLICIT_LE, &sample(EXPLICIT_LE));
        let file = read_file_with(&bytes, RAW).expect("reads");
        assert_eq!(file.origin, Origin::Part10);
        assert_eq!(Ok(file), read_file(&bytes));
    }

    #[test]
    fn a_leading_meta_group_is_file_meta_and_names_the_data_set_transfer_syntax() {
        // Covers: REQ-PARSE-0007
        // As some legacy writers did: a File Meta group in Implicit VR LE, with its group length,
        // declaring Explicit VR LE for the data set that follows.
        let mut meta = Vec::new();
        put(
            IMPLICIT_LE,
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            b"1.2.3\0",
            &mut meta,
        );
        put(
            IMPLICIT_LE,
            tags::TRANSFER_SYNTAX_UID,
            &uid_value(EXPLICIT_LE),
            &mut meta,
        );
        let mut bytes = Vec::new();
        put(
            IMPLICIT_LE,
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            &len(&meta).to_le_bytes(),
            &mut bytes,
        );
        bytes.extend_from_slice(&meta);
        bytes.extend_from_slice(&sample(EXPLICIT_LE));

        let file = read_file_with(&bytes, RAW).expect("reads raw");
        assert_eq!(file.origin, raw_origin(IMPLICIT_LE, true, true));
        assert_eq!(file.meta.transfer_syntax(), Some(EXPLICIT_LE));
        assert_eq!(file.meta.elements().len(), 3, "as read, nothing added");
        let twin = part10(EXPLICIT_LE, &sample(EXPLICIT_LE));
        assert_eq!(file.dataset, read_file(&twin).expect("reads").dataset);
    }

    #[test]
    fn a_meta_group_without_a_transfer_syntax_is_followed_by_a_data_set_inferred_on_its_own() {
        // Covers: REQ-PARSE-0007
        // The group in Explicit VR LE, the data set after it in Implicit VR LE: each encoding is
        // inferred on its own.
        let mut bytes = Vec::new();
        put(
            EXPLICIT_LE,
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            b"1.2.3\0",
            &mut bytes,
        );
        bytes.extend_from_slice(&sample(IMPLICIT_LE));

        let file = read_file_with(&bytes, RAW).expect("reads raw");
        assert_eq!(file.origin, raw_origin(EXPLICIT_LE, true, false));
        assert_eq!(file.meta.transfer_syntax(), Some(IMPLICIT_LE));
        assert_eq!(file.meta.elements().len(), 2);
        let twin = part10(IMPLICIT_LE, &sample(IMPLICIT_LE));
        assert_eq!(file.dataset, read_file(&twin).expect("reads").dataset);
    }

    #[test]
    fn a_meta_group_naming_an_unsupported_transfer_syntax_is_rejected() {
        let mut bytes = Vec::new();
        put(
            EXPLICIT_LE,
            tags::TRANSFER_SYNTAX_UID,
            b"1.2.3.4\0",
            &mut bytes,
        );
        bytes.extend_from_slice(&sample(EXPLICIT_LE));
        assert_eq!(
            read_file_with(&bytes, RAW),
            Err(ParseError::UnsupportedTransferSyntax {
                offset: 0,
                uid: Some("1.2.3.4".into())
            })
        );
    }

    #[test]
    fn garbage_is_rejected_never_read() {
        // Covers: REQ-PARSE-0007
        let shifted = [&[0x20][..], &sample(EXPLICIT_LE)].concat();
        let mut out_of_order = Vec::new();
        put(
            IMPLICIT_LE,
            tags::PATIENT_NAME,
            b"DOE^JOHN",
            &mut out_of_order,
        );
        put(
            IMPLICIT_LE,
            tags::SPECIFIC_CHARACTER_SET,
            b"ISO_IR 100",
            &mut out_of_order,
        );
        let mut command = Vec::new();
        put(
            IMPLICIT_LE,
            tags::AFFECTED_SOP_CLASS_UID,
            b"1.2.3\0",
            &mut command,
        );
        let mut short_group_length = Vec::new();
        put(
            IMPLICIT_LE,
            Tag::new(0x0008, 0x0000),
            &[0, 0],
            &mut short_group_length,
        );
        put(
            IMPLICIT_LE,
            tags::SPECIFIC_CHARACTER_SET,
            b"ISO_IR 100",
            &mut short_group_length,
        );
        // ACR-NEMA's implicit VR big endian, which no transfer syntax is.
        let implicit_big_endian = {
            let mut out = Vec::new();
            for (tag, value) in [
                (tags::SPECIFIC_CHARACTER_SET, &b"ISO_IR 100"[..]),
                (tags::PATIENT_NAME, b"DOE^JOHN"),
            ] {
                put_u16(ByteOrder::BigEndian, tag.group, &mut out);
                put_u16(ByteOrder::BigEndian, tag.element, &mut out);
                put_u32(ByteOrder::BigEndian, len(value), &mut out);
                out.extend_from_slice(value);
            }
            out
        };
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\x01\0\x08\x02\0\0\0";
        let text = b"Patient: DOE^JOHN\nStudy: CT chest\n".repeat(8);

        for (name, bytes) in [
            ("empty", &[][..]),
            ("zeros", &[0; 1024][..]),
            ("ones", &[0xFF; 256][..]),
            ("PNG", &png[..]),
            ("text", &text),
            ("a stray byte before the data set", &shifted),
            ("tags out of order", &out_of_order),
            ("a command-group element", &command),
            ("a group length that is not 4 bytes", &short_group_length),
            ("implicit VR big endian", &implicit_big_endian),
        ] {
            assert_eq!(
                read_file_with(bytes, RAW),
                Err(ParseError::UnrecognizedEncoding {
                    offset: 0,
                    part: EncodingPart::Dataset,
                }),
                "{name}"
            );
        }
    }

    #[test]
    fn input_that_reads_more_than_one_way_is_rejected() {
        // Covers: REQ-PARSE-0007
        // Empty values in Explicit VR: (0008,0020) DA and (0010,0010) PN read equally well
        // byte-swapped, as (0800,2000) and (1000,1000). Nothing tells the byte order.
        let mut bytes = Vec::new();
        put(EXPLICIT_LE, tags::STUDY_DATE, b"", &mut bytes);
        put(EXPLICIT_LE, tags::PATIENT_NAME, b"", &mut bytes);
        assert_eq!(
            read_file_with(&bytes, RAW),
            Err(ParseError::UnrecognizedEncoding {
                offset: 0,
                part: EncodingPart::Dataset,
            })
        );
    }

    #[test]
    fn past_the_probed_elements_the_data_set_must_still_read() {
        // Covers: REQ-PARSE-0007
        let mut bytes = Vec::new();
        for element in 0..=u16::try_from(PROBE_ELEMENTS).expect("fits") {
            put(
                IMPLICIT_LE,
                Tag::new(0x0009, 0x1000 + element),
                b"ab",
                &mut bytes,
            );
        }
        let complete = bytes.len();
        assert!(read_file_with(&bytes, RAW).is_ok());
        let truncated = read_file_with(&bytes[..complete - 1], RAW);
        assert!(
            matches!(truncated, Err(ParseError::Token(_))),
            "{truncated:?}"
        );
    }

    /// Dictionary tags of short-form VRs and Pixel Data (OW), so that a value's bytes are
    /// valid in every encoding.
    const TAGS: &[Tag] = &[
        tags::SPECIFIC_CHARACTER_SET,
        tags::SOP_CLASS_UID,
        tags::STUDY_DATE,
        tags::PATIENT_NAME,
        tags::SLICE_THICKNESS,
        tags::ROWS,
        tags::COLUMNS,
        tags::PIXEL_DATA,
    ];

    /// A flat data set of 1 to 6 elements with even values of 2 to 40 bytes. Kept small, the
    /// first value's length read in the wrong encoding exceeds the input, so every such data set
    /// reads one way only.
    fn flat_dataset() -> impl Strategy<Value = BTreeMap<Tag, Vec<u8>>> {
        let value =
            (1_usize..=20).prop_flat_map(|words| prop::collection::vec(any::<u8>(), words * 2));
        prop::collection::btree_map(prop::sample::select(TAGS), value, 1..=6)
    }

    proptest! {
        #[test]
        fn a_bare_data_set_is_read_in_the_encoding_it_was_written_in(
            elements in flat_dataset(),
            ts in prop::sample::select(&ENCODINGS[..]),
        ) {
            // Covers: REQ-PARSE-0007
            let mut bytes = Vec::new();
            for (tag, value) in &elements {
                put(ts, *tag, value, &mut bytes);
            }
            let file = read_file_with(&bytes, RAW).expect("reads raw");
            prop_assert_eq!(file.origin, raw_origin(ts, false, false));
            let twin = part10(ts, &bytes);
            prop_assert_eq!(file.dataset, read_file(&twin).expect("reads").dataset);
        }

        #[test]
        fn random_bytes_are_rejected(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
            // Covers: REQ-PARSE-0007, REQ-PARSE-0006
            // Bytes that happen to begin with a group-0002 tag lead with a File Meta group.
            let part = if bytes.starts_with(&[0x02, 0x00]) {
                EncodingPart::MetaGroup
            } else {
                EncodingPart::Dataset
            };
            prop_assert_eq!(
                read_file_with(&bytes, RAW),
                Err(ParseError::UnrecognizedEncoding { offset: 0, part })
            );
        }
    }
}
