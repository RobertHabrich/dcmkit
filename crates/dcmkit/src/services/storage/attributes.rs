//! The attributes a [`Directory`](super::Directory) reads from the start of a received data set
//! before it names the file: a bounded read of untrusted input, whose bytes go to the file as they
//! arrived.

use std::borrow::Cow;
use std::io;

use crate::core::{Tag, Uid};
use crate::dictionary::tags;
use crate::encoding::{ByteReader, DecodeError, Header, Length, TransferSyntax, decode_header};
use crate::object::{DataElement, SpecificCharacterSet};
use crate::parser::{Token, TokenError, TokenReader};
use flate2::{Decompress, FlushDecompress, Status};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Top-level attributes of a received data set, read from its start before its file is named:
/// what [`NamingInput::attributes`](super::NamingInput::attributes) gives a
/// [`Naming`](super::Naming) policy, for the tags asked for with
/// [`Directory::with_attributes`](super::Directory::with_attributes).
///
/// It holds the top-level data elements (PS3.5 §7.1) of the tags asked for that the data set has
/// before the read ended, with their values as encoded, binary ones in little endian, and the
/// data set's Specific Character Set (0008,0005) where a tag after it was asked for, by which
/// [`text`](Self::text) decodes them (PS3.5 §6.1.2.3). An element asked for that is a sequence,
/// or encapsulated Pixel Data, is skipped, not given: only elements with a value are.
///
/// The values come from the peer, and are untrusted: a policy makes a path of them with
/// [`SafePath`](super::SafePath), which refuses what would leave the directory.
///
/// Where the read was cut short, [`cut_short`](Self::cut_short) says why; the attributes not
/// reached are absent then. A policy decides what that means: a folder for the unsorted, or a
/// refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attributes {
    /// The elements read, in the order of the data set.
    elements: Vec<DataElement<'static>>,
    /// The data set's Specific Character Set, if read; the default repertoire otherwise.
    character_set: SpecificCharacterSet,
    cut_short: Option<CutShort>,
}

/// No attributes, none asked for: those of [`Received::naming_input`](super::Received::naming_input).
pub(in crate::services) static NO_ATTRIBUTES: Attributes = Attributes::NONE;

/// Why the read of a data set's [`Attributes`] ended before the last tag asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CutShort {
    /// The limit came first ([`Directory::with_attribute_limit`](super::Directory::with_attribute_limit)):
    /// an element runs past it, or the elements before the last tag asked for fill it.
    Limit,
    /// The start of the data set does not parse in its transfer syntax: it is malformed, ends in
    /// the middle of an element, is deflated and its `deflate` stream is corrupt (PS3.5
    /// Annex A.5), or is in a transfer syntax whose encoding the library does not know, such as a
    /// private one, of which nothing is read.
    Unparsable,
}

impl Attributes {
    /// No attributes, none asked for: what a [`NamingInput`](super::NamingInput) has unless its
    /// [`Directory`](super::Directory) asked for some.
    pub(in crate::services) const NONE: Self = Self {
        elements: Vec::new(),
        character_set: SpecificCharacterSet::Default,
        cut_short: None,
    };

    /// The element with `tag`, if the data set has it at the top level and the read reached it.
    #[must_use]
    pub fn get(&self, tag: Tag) -> Option<&DataElement<'static>> {
        self.elements.iter().find(|element| element.tag == tag)
    }

    /// The value of the element with `tag` as text, its trailing padding stripped, decoded by the
    /// data set's [`character_set`](Self::character_set) where its VR is one Specific Character
    /// Set applies to (PS3.5 §6.1.2.3), not split into its values: as
    /// [`DataElement::text_in`] gives it.
    ///
    /// `None` where the element is absent, its VR holds no character string, or its bytes do not
    /// decode.
    #[must_use]
    pub fn text(&self, tag: Tag) -> Option<Cow<'_, str>> {
        self.get(tag)?.text_in(self.character_set).ok()
    }

    /// The value of the element with `tag` as a UID, where it is one well-formed UID (PS3.5 §9.1):
    /// the Study Instance UID (0020,000D), for example. `None` where the element is absent, or
    /// its value is not a well-formed UID.
    #[must_use]
    pub fn uid(&self, tag: Tag) -> Option<Uid> {
        Uid::new(&self.text(tag)?).ok()
    }

    /// The Specific Character Set of the data set (0008,0005), as read; the default repertoire
    /// where the data set has none, or it was not read.
    #[must_use]
    pub const fn character_set(&self) -> SpecificCharacterSet {
        self.character_set
    }

    /// Why the read ended before the last tag asked for, if it did; `None` where it reached
    /// that tag, or a tag past it, or the end of the data set, so that what is absent is not in
    /// the data set at the top level.
    #[must_use]
    pub const fn cut_short(&self) -> Option<CutShort> {
        self.cut_short
    }

    /// No attributes, the read cut short by `why`.
    fn cut(why: CutShort) -> Self {
        Self {
            cut_short: Some(why),
            ..Self::NONE
        }
    }
}

/// The start of a data set, read before its file is named: its bytes as they arrived, and the
/// attributes read from them.
#[derive(Debug)]
pub(in crate::services) struct Prefix {
    /// The bytes read, as they arrived: deflated ones stay deflated.
    pub(in crate::services) bytes: Vec<u8>,
    pub(in crate::services) attributes: Attributes,
}

/// How much of the data set is read at least before the start is parsed again.
const CHUNK: usize = 64 * 1024;

/// Reads the start of the data set `data`, encoded in `transfer_syntax`, up to the first
/// top-level element past the last of `wanted`, ascending, and gives what it read, as it read
/// it, and the elements of `wanted` among them. At most `limit` bytes are parsed, of a deflated
/// data set `limit` inflated bytes; one byte more is read, or inflated, to tell a data set that
/// ends at the limit, which is complete, from one that runs past it.
///
/// # Errors
///
/// The error of `data`, where it fails: the association ended.
pub(in crate::services) async fn read_prefix(
    data: &mut (impl AsyncRead + Unpin),
    transfer_syntax: Uid,
    wanted: &[Tag],
    limit: usize,
) -> io::Result<Prefix> {
    let Some(syntax) = TransferSyntax::from_uid(transfer_syntax.as_str()) else {
        return Ok(Prefix {
            bytes: Vec::new(),
            attributes: Attributes::cut(CutShort::Unparsable),
        });
    };
    let mut scanner = Scanner::new(syntax, wanted, limit);
    let mut inflater = syntax.is_deflated().then(Inflater::new);
    let mut raw = Vec::new();
    let mut ended = false;
    // One byte past the limit tells a data set that ends there from a longer one.
    let ceiling = limit.saturating_add(1);
    let cut_short = loop {
        let (buffer, drained) = match &inflater {
            Some(inflater) => (&inflater.out[..], ended && inflater.drained),
            None => (&raw[..], ended),
        };
        let complete = drained && buffer.len() <= limit;
        let parsed = buffer.get(..limit).unwrap_or(buffer);
        match scanner.scan(parsed, complete) {
            Step::Done => break None,
            Step::Cut(why) => break Some(why),
            // The whole data set is there: it cannot be more. Not expected.
            Step::More if complete => break Some(CutShort::Unparsable),
            Step::More if buffer.len() > limit || raw.len() > limit => {
                break Some(CutShort::Limit);
            }
            Step::More => {}
        }
        ended = fill(data, &mut raw, ceiling).await?;
        if let Some(inflater) = &mut inflater
            && inflater.inflate(&raw, ceiling).is_err()
        {
            break Some(CutShort::Unparsable);
        }
    };
    Ok(Prefix {
        bytes: raw,
        attributes: Attributes {
            character_set: scanner.character_set(),
            elements: scanner.found,
            cut_short,
        },
    })
}

/// Reads more of `data` onto `raw`, up to `limit` in all: as much again as `raw` holds, at least
/// [`CHUNK`], so that the start is parsed again a number of times that grows with the logarithm
/// of its length only. Whether `data` ended.
///
/// # Errors
///
/// The error of `data`, where it fails: `raw` holds what was read before.
async fn fill(
    data: &mut (impl AsyncRead + Unpin),
    raw: &mut Vec<u8>,
    limit: usize,
) -> io::Result<bool> {
    let start = raw.len();
    let target = start.saturating_add(start.max(CHUNK)).min(limit.max(start));
    while raw.len() < target {
        let room = (target - raw.len()).min(CHUNK);
        // Into the spare capacity, which is not zeroed first: a peer may send few bytes at a time.
        raw.reserve(room);
        let mut piece = (&mut *data).take(u64::try_from(room).unwrap_or(u64::MAX));
        if piece.read_buf(raw).await? == 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The inflater of a deflated data set's start (PS3.5 Annex A.5): raw `deflate` (RFC 1951),
/// inflated as it arrives, to at most the limit.
struct Inflater {
    decompress: Decompress,
    /// The inflated bytes: the Explicit VR Little Endian data set.
    out: Vec<u8>,
    /// Whether the input given so far has given all it holds: the stream ended, or the inflater
    /// waits for more. Not where it stopped at the limit.
    drained: bool,
}

impl Inflater {
    fn new() -> Self {
        Self {
            // `false`: raw deflate, no zlib header (PS3.5 Annex A.5).
            decompress: Decompress::new(false),
            out: Vec::new(),
            drained: false,
        }
    }

    /// Inflates what of `input`, the stream so far, it has not yet, to at most `limit` bytes in
    /// all.
    fn inflate(&mut self, input: &[u8], limit: usize) -> Result<(), DecodeError> {
        self.drained = false;
        while self.out.len() < limit {
            let consumed = usize::try_from(self.decompress.total_in()).unwrap_or(usize::MAX);
            let produced = self.out.len();
            self.out.reserve_exact((limit - produced).min(CHUNK));
            let status = self
                .decompress
                .decompress_vec(
                    input.get(consumed..).unwrap_or_default(),
                    &mut self.out,
                    FlushDecompress::None,
                )
                .map_err(|_| DecodeError::CorruptDeflateStream)?;
            if self.out.len() >= limit {
                // What is past the limit is never parsed.
                self.out.truncate(limit);
                return Ok(());
            }
            let progress = usize::try_from(self.decompress.total_in()).unwrap_or(usize::MAX)
                != consumed
                || self.out.len() != produced;
            if status == Status::StreamEnd || !progress {
                self.drained = true;
                return Ok(());
            }
        }
        Ok(())
    }
}

/// What a scan of the start of the data set comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The last tag asked for is reached, or passed, or the data set ended.
    Done,
    /// It takes more of the data set to tell.
    More,
    /// The read is cut short.
    Cut(CutShort),
}

/// Walks the top-level elements of the start of a data set, as more of it arrives, keeping those
/// asked for.
#[derive(Debug)]
struct Scanner {
    /// The encoding of the bytes it is given: a deflated data set's are inflated.
    syntax: TransferSyntax,
    /// The tags asked for, ascending, with Specific Character Set where a tag after it is.
    wanted: Vec<Tag>,
    /// The last tag asked for: the read ends with it, or at the first top-level element past it,
    /// as top-level elements come in ascending order (PS3.5 §7.1). `None` where none is.
    last: Option<Tag>,
    limit: usize,
    /// Where the next top-level element starts, in the bytes given: what is before is walked.
    resume: usize,
    found: Vec<DataElement<'static>>,
}

impl Scanner {
    fn new(syntax: TransferSyntax, wanted: &[Tag], limit: usize) -> Self {
        let syntax = if syntax.is_deflated() {
            TransferSyntax::ExplicitVrLittleEndian
        } else {
            syntax
        };
        let mut wanted = wanted.to_vec();
        let last = wanted.iter().copied().max();
        if last.is_some_and(|last| last > tags::SPECIFIC_CHARACTER_SET) {
            wanted.push(tags::SPECIFIC_CHARACTER_SET);
        }
        wanted.sort_unstable();
        wanted.dedup();
        Self {
            syntax,
            wanted,
            last,
            limit,
            resume: 0,
            found: Vec::new(),
        }
    }

    /// The character set of the Specific Character Set found, if one was.
    fn character_set(&self) -> SpecificCharacterSet {
        self.found
            .iter()
            .find(|element| element.tag == tags::SPECIFIC_CHARACTER_SET)
            .and_then(DataElement::value_bytes)
            .map_or(
                SpecificCharacterSet::Default,
                SpecificCharacterSet::from_value,
            )
    }

    /// Walks on through `bytes`, the start of the data set, the whole of it if `complete`, from
    /// the first top-level element not walked yet.
    fn scan(&mut self, bytes: &[u8], complete: bool) -> Step {
        let Some(last) = self.last else {
            return Step::Done;
        };
        let rest = bytes.get(self.resume..).unwrap_or_default();
        let base = u64::try_from(self.resume).unwrap_or(u64::MAX);
        let mut reader = TokenReader::with_base_offset(rest, self.syntax, base);
        loop {
            let header = match reader.next_token() {
                Ok(Some(Token::Element { header, .. })) => header,
                // An item or a delimiter at the top level is an error of the reader's.
                Ok(Some(_)) => return Step::Cut(CutShort::Unparsable),
                Ok(None) if complete => return Step::Done,
                Ok(None) => return Step::More,
                Err(error) => return self.failed(&error, bytes, complete),
            };
            if header.tag > last {
                return Step::Done;
            }
            if reader.depth() > 0 {
                // A sequence, or encapsulated Pixel Data: walked to its end, its values skipped.
                while reader.depth() > 0 {
                    if let Err(error) = reader.next_token() {
                        return self.failed(&error, bytes, complete);
                    }
                }
            } else if self.wanted.binary_search(&header.tag).is_ok() {
                match reader.read_value_le() {
                    Ok(value) => {
                        let element = DataElement::bytes(header.tag, header.vr, value.into_owned());
                        self.found.retain(|found| found.tag != header.tag);
                        self.found.push(element);
                    }
                    Err(error) => return self.failed(&error, bytes, complete),
                }
            } else if let Err(error) = reader.skip_value() {
                return self.failed(&error, bytes, complete);
            }
            self.resume = usize::try_from(reader.position()).unwrap_or(usize::MAX);
            if header.tag == last {
                return Step::Done;
            }
        }
    }

    /// What `error`, met walking `bytes` from the first element not walked yet, comes to.
    fn failed(&self, error: &TokenError, bytes: &[u8], complete: bool) -> Step {
        let truncated = matches!(
            error,
            TokenError::Decode {
                source: DecodeError::UnexpectedEof,
                ..
            } | TokenError::UnterminatedSequence { .. }
                | TokenError::UnterminatedItem { .. }
                | TokenError::UnterminatedPixelData { .. }
        );
        if !truncated || complete {
            return Step::Cut(CutShort::Unparsable);
        }
        // The element that does not fit, where it is a top-level one: past the last tag asked
        // for, the read is done; running past the limit, it cannot be walked.
        if let TokenError::Decode { offset, .. } = error
            && let Ok(offset) = usize::try_from(*offset)
            && offset == self.resume
            && let Some(Ok(Header::Element(header))) = bytes
                .get(offset..)
                .map(|at| decode_header(&mut ByteReader::new(at), self.syntax))
        {
            if self.last.is_none_or(|last| header.tag > last) {
                return Step::Done;
            }
            let value_start = self.top_level_header_len(bytes, offset);
            if let (Length::Defined(len), Some(value_start)) = (header.length, value_start)
                && usize::try_from(len)
                    .ok()
                    .and_then(|len| value_start.checked_add(len))
                    .is_none_or(|end| end > self.limit)
            {
                return Step::Cut(CutShort::Limit);
            }
        }
        Step::More
    }

    /// Where the value of the element whose header is at `offset` in `bytes` starts.
    fn top_level_header_len(&self, bytes: &[u8], offset: usize) -> Option<usize> {
        let mut reader = ByteReader::new(bytes.get(offset..)?);
        decode_header(&mut reader, self.syntax).ok()?;
        offset.checked_add(reader.position())
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use crate::core::{Tag, Uid, Vr};
    use crate::dictionary::{tags, uids};
    use crate::encoding::{EncodeOptions, SequenceLength, TransferSyntax, deflate};
    use crate::object::{DataElement, Dataset, SpecificCharacterSet};
    use crate::parser::encode_dataset;
    use proptest::prelude::*;
    use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

    use super::{CHUNK, CutShort, Prefix, fill, read_prefix};

    fn uid(text: &str) -> Uid {
        Uid::new(text).expect("a UID")
    }

    const STUDY: &str = "1.2.826.0.1.3680043.9.9999.760.1";
    const SERIES: &str = "1.2.826.0.1.3680043.9.9999.760.2";

    /// A data set with a Study Instance UID after an Other Patient IDs Sequence of items that
    /// nest a sequence, and a large private value, Series Instance UID after it, and Pixel Data.
    fn sample(patient: &[u8], charset: Option<&[u8]>, filler: usize) -> Dataset<'static> {
        let mut dataset = Dataset::new();
        if let Some(charset) = charset {
            dataset.insert(DataElement::bytes(
                tags::SPECIFIC_CHARACTER_SET,
                Vr::Cs,
                charset.to_vec(),
            ));
        }
        dataset
            .set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
            .expect("a UID");
        dataset.insert(DataElement::bytes(
            tags::PATIENT_NAME,
            Vr::Pn,
            patient.to_vec(),
        ));
        let mut inner = Dataset::new();
        inner.set_str(tags::CODE_VALUE, "121").expect("a code");
        let mut item = Dataset::new();
        item.set_str(tags::PATIENT_ID, "OTHER").expect("an ID");
        item.set_sequence(tags::ISSUER_OF_PATIENT_ID_QUALIFIERS_SEQUENCE, vec![inner])
            .expect("a sequence");
        dataset
            .set_sequence(tags::OTHER_PATIENT_I_DS_SEQUENCE, vec![item.clone(), item])
            .expect("a sequence");
        dataset.insert(DataElement::bytes(
            Tag::new(0x0019, 0x1010),
            Vr::Ob,
            vec![0x5A; filler],
        ));
        dataset
            .set_uid(tags::STUDY_INSTANCE_UID, STUDY)
            .expect("a UID");
        dataset
            .set_uid(tags::SERIES_INSTANCE_UID, SERIES)
            .expect("a UID");
        dataset.set_u16s(tags::ROWS, &[0x0102]).expect("a US");
        dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![7; 4096]));
        dataset
    }

    fn encoded(dataset: &Dataset<'_>, syntax: TransferSyntax, form: SequenceLength) -> Vec<u8> {
        let mut bytes = Vec::new();
        encode_dataset(
            dataset,
            syntax,
            EncodeOptions::new().with_sequence_length(form),
            &mut bytes,
        )
        .expect("encoded");
        bytes
    }

    /// A data set that arrives in pieces of `sizes`, round and round, then ends, or fails if
    /// `fails`.
    struct Pieces {
        bytes: Vec<u8>,
        at: usize,
        sizes: Vec<usize>,
        turn: usize,
        fails: bool,
    }

    impl Pieces {
        fn new(bytes: Vec<u8>, sizes: Vec<usize>) -> Self {
            Self {
                bytes,
                at: 0,
                sizes,
                turn: 0,
                fails: false,
            }
        }
    }

    impl AsyncRead for Pieces {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            let this = self.get_mut();
            if this.at == this.bytes.len() && this.fails {
                return Poll::Ready(Err(std::io::ErrorKind::ConnectionAborted.into()));
            }
            let size = this.sizes[this.turn % this.sizes.len()].max(1);
            this.turn += 1;
            let end = (this.at + size.min(buf.remaining())).min(this.bytes.len());
            buf.put_slice(&this.bytes[this.at..end]);
            this.at = end;
            Poll::Ready(Ok(()))
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(future)
    }

    /// Reads the start of `bytes`, sent in pieces of `sizes`, in `syntax`; and what is left.
    fn read(
        bytes: &[u8],
        sizes: Vec<usize>,
        syntax: &str,
        wanted: &[Tag],
        limit: usize,
    ) -> (Prefix, Vec<u8>) {
        block_on(async {
            let mut data = Pieces::new(bytes.to_vec(), sizes);
            let prefix = read_prefix(&mut data, uid(syntax), wanted, limit)
                .await
                .expect("read");
            let mut rest = Vec::new();
            data.read_to_end(&mut rest).await.expect("the rest");
            (prefix, rest)
        })
    }

    fn study(prefix: &Prefix) -> Option<String> {
        prefix
            .attributes
            .uid(tags::STUDY_INSTANCE_UID)
            .map(|uid| uid.to_string())
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn an_attribute_after_sequences_of_either_length_is_read_in_every_transfer_syntax() {
        let dataset = sample(b"DOE^JOHN", None, 300);
        let wanted = [tags::PATIENT_NAME, tags::STUDY_INSTANCE_UID, tags::ROWS];
        for (syntax, uid_of) in [
            (
                TransferSyntax::ExplicitVrLittleEndian,
                uids::EXPLICIT_VR_LITTLE_ENDIAN,
            ),
            (
                TransferSyntax::ImplicitVrLittleEndian,
                uids::IMPLICIT_VR_LITTLE_ENDIAN,
            ),
            (
                TransferSyntax::ExplicitVrBigEndian,
                uids::EXPLICIT_VR_BIG_ENDIAN,
            ),
        ] {
            for form in [SequenceLength::Defined, SequenceLength::Undefined] {
                let bytes = encoded(&dataset, syntax, form);
                for sizes in [vec![1], vec![7, 300], vec![1 << 20]] {
                    let (prefix, rest) = read(&bytes, sizes, uid_of, &wanted, 1 << 20);
                    let what = format!("{syntax:?} {form:?}");
                    assert_eq!(prefix.attributes.cut_short(), None, "{what}");
                    assert_eq!(study(&prefix).as_deref(), Some(STUDY), "{what}");
                    assert_eq!(
                        prefix.attributes.text(tags::PATIENT_NAME).as_deref(),
                        Some("DOE^JOHN"),
                        "{what}"
                    );
                    assert_eq!(prefix.attributes.get(tags::SERIES_INSTANCE_UID), None);
                    // A binary value is given little endian, whatever the byte order of the data
                    // set (PS3.5 §7.3).
                    let rows = prefix.attributes.get(tags::ROWS).expect("Rows");
                    assert_eq!(rows.value_bytes(), Some(&[0x02, 0x01][..]), "{what}");
                    assert_eq!(
                        prefix.attributes.get(tags::OTHER_PATIENT_I_DS_SEQUENCE),
                        None
                    );
                    assert_eq!([prefix.bytes, rest].concat(), bytes, "{what}");
                }
            }
        }
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn a_deflated_data_set_is_inflated_to_read_and_given_as_it_arrived() {
        let dataset = sample(b"DOE^JOHN", None, 70_000);
        let inflated = encoded(
            &dataset,
            TransferSyntax::ExplicitVrLittleEndian,
            SequenceLength::Undefined,
        );
        let bytes = deflate(&inflated);
        let syntax = uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN;
        let wanted = [tags::STUDY_INSTANCE_UID];
        let (prefix, rest) = read(&bytes, vec![13], syntax, &wanted, 1 << 20);
        assert_eq!(prefix.attributes.cut_short(), None);
        assert_eq!(study(&prefix).as_deref(), Some(STUDY));
        assert_eq!([prefix.bytes, rest].concat(), bytes);

        // The limit counts the inflated bytes: the 70 000 before the Study Instance UID.
        let (prefix, rest) = read(&bytes, vec![13], syntax, &wanted, 60_000);
        assert_eq!(prefix.attributes.cut_short(), Some(CutShort::Limit));
        assert_eq!(study(&prefix), None);
        assert_eq!([prefix.bytes, rest].concat(), bytes);

        // A corrupt stream.
        let corrupt = vec![0xFF; 64];
        let (prefix, rest) = read(&corrupt, vec![64], syntax, &wanted, 1 << 20);
        assert_eq!(prefix.attributes.cut_short(), Some(CutShort::Unparsable));
        assert_eq!([prefix.bytes, rest].concat(), corrupt);
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn a_missing_attribute_is_absent_and_the_read_complete() {
        let mut dataset = sample(b"DOE^JOHN", None, 8);
        dataset.remove(tags::STUDY_INSTANCE_UID);
        let bytes = encoded(
            &dataset,
            TransferSyntax::ExplicitVrLittleEndian,
            SequenceLength::Defined,
        );
        let explicit = uids::EXPLICIT_VR_LITTLE_ENDIAN;
        let (prefix, rest) = read(
            &bytes,
            vec![5],
            explicit,
            &[tags::STUDY_INSTANCE_UID],
            1 << 20,
        );
        assert_eq!(prefix.attributes.cut_short(), None);
        assert_eq!(prefix.attributes.get(tags::STUDY_INSTANCE_UID), None);
        assert_eq!([prefix.bytes, rest].concat(), bytes);

        // Asked for past the end of a data set: read to its end, complete.
        let (prefix, rest) = read(
            &bytes,
            vec![5],
            explicit,
            &[Tag::new(0x7FE1, 0x0010)],
            1 << 20,
        );
        assert_eq!(prefix.attributes.cut_short(), None);
        assert_eq!(prefix.bytes, bytes);
        assert!(rest.is_empty());
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn the_read_stops_at_the_first_element_past_the_last_tag_asked_for() {
        // Pixel Data of 300 000 bytes follows the Series Instance UID: none of it is needed,
        // nor waited for past the first 64 KiB read, which has the Series Instance UID.
        let mut dataset = sample(b"DOE^JOHN", None, 8);
        dataset.insert(DataElement::bytes(
            tags::PIXEL_DATA,
            Vr::Ob,
            vec![7; 300_000],
        ));
        let bytes = encoded(
            &dataset,
            TransferSyntax::ExplicitVrLittleEndian,
            SequenceLength::Defined,
        );
        let (prefix, rest) = read(
            &bytes,
            vec![1000],
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            &[tags::SERIES_INSTANCE_UID],
            1 << 20,
        );
        assert_eq!(prefix.attributes.cut_short(), None);
        assert_eq!(prefix.bytes.len(), 64 * 1024);
        assert_eq!(
            prefix
                .attributes
                .uid(tags::SERIES_INSTANCE_UID)
                .map(|uid| uid.to_string())
                .as_deref(),
            Some(SERIES)
        );
        assert_eq!([prefix.bytes, rest].concat(), bytes);
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn past_the_limit_the_read_is_cut_short_and_the_bytes_given_as_they_came() {
        let dataset = sample(b"DOE^JOHN", None, 200_000);
        let bytes = encoded(
            &dataset,
            TransferSyntax::ExplicitVrLittleEndian,
            SequenceLength::Undefined,
        );
        let wanted = [tags::PATIENT_NAME, tags::STUDY_INSTANCE_UID];
        let (prefix, rest) = read(
            &bytes,
            vec![4096],
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            &wanted,
            100_000,
        );
        assert_eq!(prefix.attributes.cut_short(), Some(CutShort::Limit));
        // The limit, and the one byte past it that tells it was passed.
        assert!(prefix.bytes.len() <= 100_001);
        // What is before the limit is read all the same.
        assert_eq!(
            prefix.attributes.text(tags::PATIENT_NAME).as_deref(),
            Some("DOE^JOHN")
        );
        assert_eq!(study(&prefix), None);
        assert_eq!([prefix.bytes, rest].concat(), bytes);

        // A value whose length runs past the limit is known so from its header: nothing more is
        // read than the first piece.
        let (prefix, _) = read(
            &bytes,
            vec![4096],
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            &wanted,
            150_000,
        );
        assert_eq!(prefix.attributes.cut_short(), Some(CutShort::Limit));
        assert!(prefix.bytes.len() <= 64 * 1024, "{}", prefix.bytes.len());

        // A limit of 0 parses nothing.
        let (prefix, rest) = read(
            &bytes,
            vec![4096],
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            &wanted,
            0,
        );
        assert_eq!(prefix.attributes.cut_short(), Some(CutShort::Limit));
        assert!(prefix.bytes.len() <= 1);
        assert_eq!([prefix.bytes, rest].concat(), bytes);
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn a_read_that_reaches_every_tag_asked_for_is_complete_whatever_the_limit() {
        let explicit = uids::EXPLICIT_VR_LITTLE_ENDIAN;
        let dataset = sample(b"DOE^JOHN", None, 300);
        let bytes = encoded(
            &dataset,
            TransferSyntax::ExplicitVrLittleEndian,
            SequenceLength::Defined,
        );
        // Where the Study Instance UID ends: the length of the data set up to it.
        let mut up_to_study = dataset.clone();
        for tag in [tags::SERIES_INSTANCE_UID, tags::ROWS, tags::PIXEL_DATA] {
            up_to_study.remove(tag);
        }
        let study_end = encoded(
            &up_to_study,
            TransferSyntax::ExplicitVrLittleEndian,
            SequenceLength::Defined,
        )
        .len();
        // The header of the element after it straddles the limit: the read ends with the last
        // tag asked for, which elements in ascending order (PS3.5 §7.1) leave nothing to wait for.
        for sizes in [vec![1], vec![bytes.len()]] {
            let (prefix, rest) = read(
                &bytes,
                sizes,
                explicit,
                &[tags::STUDY_INSTANCE_UID],
                study_end + 4,
            );
            assert_eq!(prefix.attributes.cut_short(), None);
            assert_eq!(study(&prefix).as_deref(), Some(STUDY));
            assert_eq!([prefix.bytes, rest].concat(), bytes);
        }

        // A data set exactly as long as the limit, the tag asked for absent: read whole, which
        // is complete, not cut short.
        let wanted = [tags::DATA_SET_TRAILING_PADDING];
        for sizes in [vec![1000], vec![bytes.len()]] {
            let (prefix, rest) = read(&bytes, sizes, explicit, &wanted, bytes.len());
            assert_eq!(prefix.attributes.cut_short(), None);
            assert_eq!(prefix.bytes, bytes);
            assert!(rest.is_empty());
        }
        // So too where it is deflated, and inflates to exactly the limit.
        let deflated = deflate(&bytes);
        let syntax = uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN;
        let (prefix, rest) = read(&deflated, vec![100], syntax, &wanted, bytes.len());
        assert_eq!(prefix.attributes.cut_short(), None);
        assert_eq!([prefix.bytes, rest].concat(), deflated);
        // One byte less is past the limit.
        let (prefix, _) = read(&bytes, vec![1000], explicit, &wanted, bytes.len() - 1);
        assert_eq!(prefix.attributes.cut_short(), Some(CutShort::Limit));
        let (prefix, _) = read(&deflated, vec![100], syntax, &wanted, bytes.len() - 1);
        assert_eq!(prefix.attributes.cut_short(), Some(CutShort::Limit));
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn a_start_that_does_not_parse_is_unparsable_and_given_as_it_came() {
        let wanted = [tags::STUDY_INSTANCE_UID];
        let explicit = uids::EXPLICIT_VR_LITTLE_ENDIAN;
        // A VR that is none.
        let bad_vr = [0x08, 0x00, 0x16, 0x00, b'Z', b'Z', 0x02, 0x00, b'1', 0x00];
        // An item at the top level.
        let item = [0xFE, 0xFF, 0x00, 0xE0, 0x00, 0x00, 0x00, 0x00];
        // A data set that ends in the middle of an element.
        let cut = [0x08, 0x00, 0x16, 0x00, b'U', b'I', 0x08, 0x00, b'1', b'.'];
        for bytes in [&bad_vr[..], &item, &cut, &[0; 8]] {
            let (prefix, rest) = read(bytes, vec![3], explicit, &wanted, 1 << 20);
            assert_eq!(
                prefix.attributes.cut_short(),
                Some(CutShort::Unparsable),
                "{bytes:?}"
            );
            assert_eq!([prefix.bytes, rest].concat(), bytes);
        }
        // A transfer syntax whose encoding is not known: nothing is read.
        let (prefix, rest) = read(
            &bad_vr,
            vec![3],
            "1.2.826.0.1.3680043.9.9999.760.9",
            &wanted,
            1 << 20,
        );
        assert_eq!(prefix.attributes.cut_short(), Some(CutShort::Unparsable));
        assert!(prefix.bytes.is_empty());
        assert_eq!(rest, bad_vr);
        // An empty data set is no error.
        let (prefix, _) = read(&[], vec![3], explicit, &wanted, 1 << 20);
        assert_eq!(prefix.attributes.cut_short(), None);
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn values_are_decoded_by_the_specific_character_set() {
        let dataset = sample(b"M\xFCller^Hans", Some(b"ISO_IR 100"), 8);
        let bytes = encoded(
            &dataset,
            TransferSyntax::ExplicitVrLittleEndian,
            SequenceLength::Defined,
        );
        let (prefix, _) = read(
            &bytes,
            vec![100],
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            &[tags::PATIENT_NAME],
            1 << 20,
        );
        assert_eq!(
            prefix.attributes.character_set(),
            SpecificCharacterSet::IsoIr100
        );
        assert_eq!(
            prefix.attributes.text(tags::PATIENT_NAME).as_deref(),
            Some("Müller^Hans")
        );
        // Not a UID.
        assert_eq!(prefix.attributes.uid(tags::PATIENT_NAME), None);
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn an_association_that_ends_in_the_middle_is_an_error() {
        let dataset = sample(b"DOE^JOHN", None, 300);
        let bytes = encoded(
            &dataset,
            TransferSyntax::ExplicitVrLittleEndian,
            SequenceLength::Defined,
        );
        let error = block_on(async {
            let mut data = Pieces::new(bytes[..200].to_vec(), vec![50]);
            data.fails = true;
            read_prefix(
                &mut data,
                uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                &[tags::STUDY_INSTANCE_UID],
                1 << 20,
            )
            .await
            .expect_err("ended")
        });
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionAborted);
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn a_fill_reads_to_its_target_and_no_further_and_keeps_what_came_before_a_failure() {
        let bytes = (0..=u8::MAX).collect::<Vec<u8>>().repeat(3 * CHUNK / 256);
        let mut data = Pieces::new(bytes.clone(), vec![4000, 30_000]);
        // With room past every target: what bounds a read is the target, not the capacity.
        let mut raw = Vec::with_capacity(4 * CHUNK);
        block_on(async {
            // To the limit where it is below a chunk, in pieces of 7 bytes and 1.
            let mut small = Pieces::new(bytes.clone(), vec![7, 1]);
            let mut start = Vec::with_capacity(CHUNK);
            assert!(!fill(&mut small, &mut start, 100).await.expect("read"));
            assert_eq!(start, bytes[..100]);
            assert_eq!(small.at, 100);

            // A chunk first, then as much again as there is.
            assert!(!fill(&mut data, &mut raw, 1 << 20).await.expect("read"));
            assert_eq!((raw.len(), data.at), (CHUNK, CHUNK));
            assert!(!fill(&mut data, &mut raw, 1 << 20).await.expect("read"));
            assert_eq!((raw.len(), data.at), (2 * CHUNK, 2 * CHUNK));

            // At the limit there is nothing to read.
            assert!(!fill(&mut data, &mut raw, 2 * CHUNK).await.expect("read"));
            assert_eq!(data.at, 2 * CHUNK);

            // The data set fails: what came before is there, and nothing else.
            data.fails = true;
            let error = fill(&mut data, &mut raw, 1 << 20)
                .await
                .expect_err("failed");
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionAborted);
            assert_eq!(raw, bytes);

            // It ends.
            data.fails = false;
            assert!(fill(&mut data, &mut raw, 1 << 20).await.expect("read"));
            assert_eq!(raw, bytes);
        });
    }

    /// Tags of the dictionary, for the data sets of the properties.
    const TAGS: [Tag; 6] = [
        tags::SOP_CLASS_UID,
        tags::STUDY_DATE,
        tags::PATIENT_NAME,
        tags::PATIENT_ID,
        tags::STUDY_INSTANCE_UID,
        tags::SERIES_INSTANCE_UID,
    ];

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(if cfg!(miri) { 4 } else { 64 }))]

        // Covers: REQ-SVC-0006
        #[test]
        fn what_is_read_and_what_is_left_are_the_data_set_byte_for_byte(
            filler in 0_usize..20_000,
            asked in proptest::sample::subsequence(TAGS.to_vec(), 1..4),
            limit in 0_usize..40_000,
            sizes in proptest::collection::vec(1_usize..9_000, 1..4),
            syntax in 0_usize..4,
            undefined in any::<bool>(),
            corrupt in proptest::option::of((0_usize..30_000, any::<u8>())),
        ) {
            let dataset = sample(b"DOE^JOHN", None, filler);
            let form = if undefined { SequenceLength::Undefined } else { SequenceLength::Defined };
            let (encoding, uid_of) = [
                (TransferSyntax::ExplicitVrLittleEndian, uids::EXPLICIT_VR_LITTLE_ENDIAN),
                (TransferSyntax::ImplicitVrLittleEndian, uids::IMPLICIT_VR_LITTLE_ENDIAN),
                (TransferSyntax::ExplicitVrBigEndian, uids::EXPLICIT_VR_BIG_ENDIAN),
                (TransferSyntax::ExplicitVrLittleEndian, uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN),
            ][syntax];
            let mut bytes = encoded(&dataset, encoding, form);
            if syntax == 3 {
                bytes = deflate(&bytes);
            }
            if let Some((at, byte)) = corrupt
                && let Some(target) = bytes.get_mut(at)
            {
                *target = byte;
            }
            let (prefix, rest) = read(&bytes, sizes, uid_of, &asked, limit);
            prop_assert!(prefix.bytes.len() <= limit + 1);
            prop_assert_eq!([prefix.bytes.clone(), rest].concat(), bytes);
            if corrupt.is_none() && prefix.attributes.cut_short().is_none() {
                for tag in &asked {
                    let read = prefix.attributes.get(*tag).and_then(|element| element.value_bytes());
                    let expected = dataset.get(*tag).and_then(|element| element.value_bytes());
                    prop_assert_eq!(read, expected, "{}", tag);
                }
            }
        }
    }
}
