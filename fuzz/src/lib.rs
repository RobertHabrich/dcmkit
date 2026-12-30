//! What the fuzz targets check, and the structured input of the `structured` target.
//!
//! [`check`] is the oracle of the reader's targets, `read_file` and `structured` (REQ-PARSE-0006).
//! `crates/dcmkit/tests/integration/parser/fuzz_inputs.rs` replays the committed seeds and
//! regressions under the same checks on the stable toolchain; keep the two in step.
//!
//! [`net`] is the oracle of the `net` target (REQ-NET-0001 to REQ-NET-0005). Its file is shared
//! rather than kept in step: `crates/dcmkit/tests/integration/net/fuzz_inputs.rs` includes it.
//!
//! [`codecs`] has the oracles of the targets `codec`, `transcode` and `encapsulate` (REQ-CODEC-0004,
//! REQ-CODEC-0011, REQ-CODEC-0013), shared likewise with the tests in
//! `crates/dcmkit/tests/integration/codecs/`.

pub mod codecs;
pub mod net;

use arbitrary::Arbitrary;
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{deflate, uses_long_length_form};
use dcmkit::parser::{
    Limits, ReadOptions, WriteOptions, read_file, read_file_recovering, read_file_with, write_file,
};

/// The inflated-size limit the fuzzers read with, small enough to keep each run cheap.
pub const FUZZ_MAX_INFLATED_LEN: usize = 16 * 1024 * 1024;

/// Reads `bytes` under every combination of options, plainly and recovering, and checks what
/// the reader promises for any input: it never panics (libFuzzer reports one); the offset of an
/// error or a diagnostic lies within the input or, for a deflated data set, within what it may
/// inflate to; a recovering read fails only as a plain read does, and on input that reads it
/// finds no defect and the same file (REQ-PARSE-0012); and a file that reads, in whole or in
/// part, and that the writer accepts, reads back, one read in part being refused until its marks
/// are cleared (REQ-PARSE-0008).
///
/// # Panics
/// When a promise is broken: that is the finding.
pub fn check(bytes: &[u8]) {
    let bound = u64::try_from(bytes.len().max(FUZZ_MAX_INFLATED_LEN)).unwrap_or(u64::MAX);
    for allow_raw in [false, true] {
        for strict in [false, true] {
            let options = ReadOptions::new()
                .with_allow_raw(allow_raw)
                .with_strict(strict)
                .with_limits(Limits::new().with_max_inflated_len(FUZZ_MAX_INFLATED_LEN));
            let plain = read_file_with(bytes, options);
            if let Err(error) = &plain {
                assert!(error.offset() <= bound, "{error:?} points past the input");
            }
            // The file read, in whole or in part, to write back.
            let mut file = match (read_file_recovering(bytes, options), &plain) {
                (Err(error), plain) => {
                    assert_eq!(
                        plain.as_ref().err(),
                        Some(&error),
                        "recovering fails where reading does not"
                    );
                    continue;
                }
                (Ok(read), Ok(file)) => {
                    assert!(
                        read.diagnostics.is_empty() && read.is_complete(),
                        "defects found in input that reads: {:?}",
                        read.diagnostics
                    );
                    assert_eq!(&read.file, file, "recovering reads it differently");
                    assert!(
                        file.meta.elements().unread_from().is_none()
                            && file.dataset.unread_from().is_none(),
                        "read whole, but marked"
                    );
                    read.file
                }
                (Ok(read), Err(error)) => {
                    assert!(!read.diagnostics.is_empty(), "no diagnostic of {error:?}");
                    for diagnostic in &read.diagnostics {
                        assert!(
                            diagnostic.offset <= bound,
                            "{diagnostic} points past the input"
                        );
                    }
                    assert!(
                        read.stopped_at.is_none_or(|at| at <= bound),
                        "stopped past the input, at {:?}",
                        read.stopped_at
                    );
                    let meta = read.file.meta.elements();
                    assert_eq!(
                        meta.unread_from()
                            .or(read.file.dataset.unread_from())
                            .is_some(),
                        !read.is_complete(),
                        "a read cut short is marked, and no other"
                    );
                    read.file
                }
            };
            let Some(ts) = file.meta.transfer_syntax() else {
                continue;
            };
            let meta = file.meta.elements();
            if meta.unread_from().or(file.dataset.unread_from()).is_some() {
                assert!(
                    write_file(&file, ts, WriteOptions::new()).map(|written| written.bytes).is_err(),
                    "a file read in part is written"
                );
                file.clear_unread();
            }
            if let Ok(written) = write_file(&file, ts, WriteOptions::new()).map(|written| written.bytes)
                && let Err(error) = read_file(&written)
            {
                panic!("written back, it does not read: {error:?}");
            }
        }
    }
}

/// A DICOM file as the `structured` target builds it: a header, an element tree in some
/// encoding, then a little damage. Plausible enough to get past the first element, flawed
/// enough to reach the reader's structural checks.
#[derive(Arbitrary, Debug)]
pub struct File {
    header: Header,
    encoding: Encoding,
    nodes: Vec<Node>,
    /// Bytes overwritten after rendering, at positions taken modulo the length.
    damage: Vec<(u16, u8)>,
    /// Where to cut the rendered file short, modulo its length.
    cut: Option<u16>,
}

#[derive(Arbitrary, Debug, Clone, Copy)]
enum Header {
    /// Preamble, magic and a File Meta group (PS3.10 §7.1).
    Part10,
    /// A File Meta group without preamble and magic.
    MetaGroupOnly,
    /// Nothing: a bare data set.
    Bare,
}

#[derive(Arbitrary, Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    ImplicitLe,
    ExplicitLe,
    ExplicitBe,
    Deflated,
    Encapsulated,
}

#[derive(Arbitrary, Debug)]
enum Node {
    Element {
        tag: TagChoice,
        vr: VrChoice,
        value: Vec<u8>,
        length: LengthChoice,
    },
    Sequence {
        tag: TagChoice,
        undefined: bool,
        items: Vec<Item>,
    },
    PixelData {
        offset_table: Vec<u8>,
        fragments: Vec<Vec<u8>>,
    },
    Bytes(Vec<u8>),
}

#[derive(Arbitrary, Debug)]
struct Item {
    undefined: bool,
    nodes: Vec<Node>,
}

#[derive(Arbitrary, Debug, Clone, Copy)]
enum TagChoice {
    Known(u8),
    Private(u8, u8),
    Any(u16, u16),
}

#[derive(Arbitrary, Debug, Clone, Copy)]
enum VrChoice {
    Known(u8),
    Code([u8; 2]),
}

#[derive(Arbitrary, Debug, Clone, Copy)]
enum LengthChoice {
    Actual,
    Undefined,
    Off(i8),
}

/// Tags the structure turns on: group lengths, sequences, Pixel Data, the File Meta group, and
/// the item and delimitation tags out of place.
const TAGS: &[Tag] = &[
    tags::FILE_META_INFORMATION_GROUP_LENGTH,
    tags::TRANSFER_SYNTAX_UID,
    tags::SPECIFIC_CHARACTER_SET,
    tags::SOP_CLASS_UID,
    tags::STUDY_DATE,
    tags::REFERENCED_IMAGE_SEQUENCE,
    tags::PATIENT_NAME,
    tags::ROWS,
    tags::PIXEL_DATA,
    tags::ITEM,
    tags::ITEM_DELIMITATION_ITEM,
    tags::SEQUENCE_DELIMITATION_ITEM,
];

const UNDEFINED: u32 = 0xFFFF_FFFF;

impl File {
    /// The file's bytes.
    #[must_use]
    pub fn render(&self) -> Vec<u8> {
        let wire = Wire::of(self.encoding);
        let mut body = Vec::new();
        for node in &self.nodes {
            node.render(wire, &mut body);
        }
        if self.encoding == Encoding::Deflated {
            body = deflate(&body);
        }

        let mut out = Vec::new();
        if !matches!(self.header, Header::Bare) {
            if matches!(self.header, Header::Part10) {
                out.resize(128, 0);
                out.extend_from_slice(b"DICM");
            }
            let mut meta = Vec::new();
            let uid = self.encoding.uid().as_bytes();
            let mut uid = uid.to_vec();
            if uid.len() % 2 == 1 {
                uid.push(0);
            }
            Wire::META.element(
                tags::TRANSFER_SYNTAX_UID,
                Vr::Ui,
                &uid,
                LengthChoice::Actual,
                &mut meta,
            );
            let group_length = u32::try_from(meta.len()).unwrap_or(0).to_le_bytes();
            Wire::META.element(
                tags::FILE_META_INFORMATION_GROUP_LENGTH,
                Vr::Ul,
                &group_length,
                LengthChoice::Actual,
                &mut out,
            );
            out.extend_from_slice(&meta);
        }
        out.extend_from_slice(&body);

        if !out.is_empty() {
            for &(at, byte) in &self.damage {
                let at = usize::from(at) % out.len();
                out[at] = byte;
            }
            if let Some(cut) = self.cut {
                out.truncate(usize::from(cut) % (out.len() + 1));
            }
        }
        out
    }
}

impl Encoding {
    fn uid(self) -> &'static str {
        match self {
            Self::ImplicitLe => uids::IMPLICIT_VR_LITTLE_ENDIAN,
            Self::ExplicitLe => uids::EXPLICIT_VR_LITTLE_ENDIAN,
            Self::ExplicitBe => uids::EXPLICIT_VR_BIG_ENDIAN,
            Self::Deflated => uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
            Self::Encapsulated => uids::JPEG_BASELINE8_BIT,
        }
    }
}

/// How a data set's elements are laid out: VR explicit or implicit, byte order.
#[derive(Clone, Copy)]
struct Wire {
    explicit: bool,
    big_endian: bool,
}

impl Wire {
    /// The File Meta group's encoding: Explicit VR Little Endian (PS3.10 §7.1).
    const META: Self = Self {
        explicit: true,
        big_endian: false,
    };

    fn of(encoding: Encoding) -> Self {
        Self {
            explicit: encoding != Encoding::ImplicitLe,
            big_endian: encoding == Encoding::ExplicitBe,
        }
    }

    fn u16(self, value: u16, out: &mut Vec<u8>) {
        out.extend_from_slice(&if self.big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        });
    }

    fn u32(self, value: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&if self.big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        });
    }

    fn tag(self, tag: Tag, out: &mut Vec<u8>) {
        self.u16(tag.group, out);
        self.u16(tag.element, out);
    }

    /// Tag and 4-byte length: items and delimiters in any encoding (PS3.5 §7.5).
    fn item_header(self, tag: Tag, length: u32, out: &mut Vec<u8>) {
        self.tag(tag, out);
        self.u32(length, out);
    }

    /// An element header with VR `vr` and `length`, then `value`.
    fn element(self, tag: Tag, vr: Vr, value: &[u8], length: LengthChoice, out: &mut Vec<u8>) {
        self.header(
            tag,
            vr.code().as_bytes().try_into().unwrap_or(*b"UN"),
            length.of(value),
            out,
        );
        out.extend_from_slice(value);
    }

    /// An element header with the VR code `code`, which need not be a valid one.
    fn header(self, tag: Tag, code: [u8; 2], length: u32, out: &mut Vec<u8>) {
        self.tag(tag, out);
        if !self.explicit {
            self.u32(length, out);
            return;
        }
        out.extend_from_slice(&code);
        let long = Vr::from_code(code).is_none_or(uses_long_length_form);
        if long {
            out.extend_from_slice(&[0, 0]);
            self.u32(length, out);
        } else {
            self.u16(u16::try_from(length).unwrap_or(u16::MAX), out);
        }
    }
}

impl LengthChoice {
    fn of(self, value: &[u8]) -> u32 {
        let actual = u32::try_from(value.len()).unwrap_or(u32::MAX);
        match self {
            Self::Actual => actual,
            Self::Undefined => UNDEFINED,
            Self::Off(delta) => actual.wrapping_add_signed(i32::from(delta)),
        }
    }
}

impl TagChoice {
    fn tag(self) -> Tag {
        match self {
            Self::Known(index) => TAGS[usize::from(index) % TAGS.len()],
            // An odd group, with a private creator (gggg,0010-00FF) or a private element.
            Self::Private(group, element) => {
                Tag::new(0x0009 + 2 * u16::from(group % 8), u16::from(element) << 4)
            }
            Self::Any(group, element) => Tag::new(group, element),
        }
    }
}

impl VrChoice {
    fn code(self) -> [u8; 2] {
        match self {
            Self::Known(index) => Vr::ALL[usize::from(index) % Vr::ALL.len()]
                .code()
                .as_bytes()
                .try_into()
                .unwrap_or(*b"UN"),
            Self::Code(code) => code,
        }
    }
}

impl Node {
    fn render(&self, wire: Wire, out: &mut Vec<u8>) {
        match self {
            Self::Element {
                tag,
                vr,
                value,
                length,
            } => {
                wire.header(tag.tag(), vr.code(), length.of(value), out);
                out.extend_from_slice(value);
            }
            Self::Sequence {
                tag,
                undefined,
                items,
            } => {
                let mut content = Vec::new();
                for item in items {
                    item.render(wire, &mut content);
                }
                if *undefined {
                    wire.header(tag.tag(), *b"SQ", UNDEFINED, out);
                    out.extend_from_slice(&content);
                    wire.item_header(tags::SEQUENCE_DELIMITATION_ITEM, 0, out);
                } else {
                    let length = u32::try_from(content.len()).unwrap_or(u32::MAX);
                    wire.header(tag.tag(), *b"SQ", length, out);
                    out.extend_from_slice(&content);
                }
            }
            Self::PixelData {
                offset_table,
                fragments,
            } => {
                wire.header(tags::PIXEL_DATA, *b"OB", UNDEFINED, out);
                for fragment in std::iter::once(offset_table).chain(fragments) {
                    let length = u32::try_from(fragment.len()).unwrap_or(u32::MAX);
                    wire.item_header(tags::ITEM, length, out);
                    out.extend_from_slice(fragment);
                }
                wire.item_header(tags::SEQUENCE_DELIMITATION_ITEM, 0, out);
            }
            Self::Bytes(bytes) => out.extend_from_slice(bytes),
        }
    }
}

impl Item {
    fn render(&self, wire: Wire, out: &mut Vec<u8>) {
        let mut content = Vec::new();
        for node in &self.nodes {
            node.render(wire, &mut content);
        }
        if self.undefined {
            wire.item_header(tags::ITEM, UNDEFINED, out);
            out.extend_from_slice(&content);
            wire.item_header(tags::ITEM_DELIMITATION_ITEM, 0, out);
        } else {
            let length = u32::try_from(content.len()).unwrap_or(u32::MAX);
            wire.item_header(tags::ITEM, length, out);
            out.extend_from_slice(&content);
        }
    }
}
