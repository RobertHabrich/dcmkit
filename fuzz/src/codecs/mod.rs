//! What the fuzz targets of the codecs check: `codec`, `transcode` and `encapsulate`, for
//! REQ-CODEC-0004, REQ-CODEC-0011 and REQ-CODEC-0013. A module for each, and here what they share:
//! the transfer syntaxes an input can name, the description of an image, and a limit.
//!
//! This directory is shared: `crates/dcmkit/tests/integration/codecs/fuzz_seeds.rs` includes it with
//! `#[path]`, for the replay of the committed seeds and regressions on the stable toolchain
//! (`fuzz_inputs.rs` beside it) and for the example `codec_fuzz_seeds` of `dcmkit`, which writes the
//! seeds. It uses the library, and nothing of the fuzz workspace.
//!
//! An input starts with a header of fixed length, whose bytes count as 0 where they are missing.

use std::fmt::Display;
use std::sync::OnceLock;

use dcmkit::codecs::{CodecError, CodecRegistry, ImageFrameError, ImageFrames};
use dcmkit::dictionary::{self, tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};

pub mod codec;
pub mod encapsulate;
pub mod transcode;

/// The codecs of the library.
pub fn registry() -> &'static CodecRegistry {
    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(CodecRegistry::new)
}

/// The transfer syntaxes the library has a decoder for. Found by asking for each that is registered,
/// so a codec that is added is fuzzed without a change here, but one behind a Cargo feature of `dcmkit`
/// only where that is on: `fuzz/Cargo.toml` has to enable it.
pub fn decodable() -> &'static [&'static str] {
    static DECODABLE: OnceLock<Vec<&'static str>> = OnceLock::new();
    DECODABLE.get_or_init(|| {
        let mut set = Image::default().attributes();
        let pixels = EncapsulatedPixelData::new(vec![], [vec![0, 0]]);
        set.insert(DataElement::encapsulated_pixel_data(pixels));
        let has_decoder = |uid: &&str| {
            let frames = ImageFrames::of(&set, uid, registry()).expect("an image of one frame");
            !matches!(
                frames.get(0),
                Err(ImageFrameError::Codec {
                    source: CodecError::NoDecoder { .. },
                    ..
                })
            )
        };
        dictionary::transfer_syntaxes()
            .map(|entry| entry.value)
            .filter(has_decoder)
            .collect()
    })
}

/// The byte that names a compressed transfer syntax in an input: the last component of its UID, such
/// as 50 for JPEG Baseline. It stays the same when a codec is added, so that the seeds and the
/// regressions keep their meaning.
///
/// # Panics
/// If the component does not fit a byte.
pub fn code_of(uid: &str) -> u8 {
    let last = uid.rsplit('.').next().and_then(|last| last.parse().ok());
    last.unwrap_or_else(|| panic!("the last component of {uid} is no byte"))
}

/// The one of `uids` that `code` names. A byte that names none stands for one all the same, which
/// changes with the list: write no such byte into an input that is to be kept.
pub fn named(uids: &[&'static str], code: u8) -> &'static str {
    let exact = uids.iter().find(|uid| code_of(uid) == code);
    exact.unwrap_or_else(|| &uids[usize::from(code) % uids.len()])
}

/// The uncompressed transfer syntaxes, by the bytes that name them: above those of the compressed
/// ones, as their UIDs end alike.
pub const UNCOMPRESSED: [(u8, TransferSyntax); 5] = [
    (240, TransferSyntax::ImplicitVrLittleEndian),
    (241, TransferSyntax::ExplicitVrLittleEndian),
    (242, TransferSyntax::ExplicitVrBigEndian),
    (243, TransferSyntax::DeflatedExplicitVrLittleEndian),
    (
        244,
        TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData,
    ),
];

/// The most bytes that `byte` permits, from 64 bytes to 4 MiB: 1 to 16 times (the low four bits) a
/// power of two (the high ones), of at most 256 KiB.
pub fn limit(byte: u8) -> usize {
    let (steps, doublings) = (usize::from(byte & 15), u32::from(byte >> 4));
    (1 + steps) << (6 + doublings.min(12))
}

/// The largest [`limit`].
pub const MAX_LIMIT: u8 = 0xFF;

/// Formats what an application would show.
///
/// # Panics
/// Also for an error that stands for a panic that was caught, which the decoder of JPEG 2000 does with
/// those of the crate it uses: an application gets an error, but here it is a finding.
pub fn show(value: &impl Display) {
    let text = value.to_string();
    assert!(!text.is_empty(), "it says nothing");
    assert!(!text.contains(CAUGHT_PANIC), "{text}");
}

/// What an error of the decoder of JPEG 2000 says of a panic that was caught.
pub const CAUGHT_PANIC: &str = "internal decoder panic";

/// The bytes of an input from its start, 0 after its end.
pub struct Header<'i>(&'i [u8]);

impl<'i> Header<'i> {
    /// The first `len` bytes of `input` as a header, and what follows them.
    pub fn split(input: &'i [u8], len: usize) -> (Self, &'i [u8]) {
        let (header, rest) = input.split_at(len.min(input.len()));
        (Self(header), rest)
    }

    pub fn byte(&self, at: usize) -> u8 {
        self.0.get(at).copied().unwrap_or(0)
    }

    pub fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.byte(at), self.byte(at + 1)])
    }
}

/// The attributes of an image, as an input has them in [`Image::LEN`] bytes. Most make sense, unless
/// one of two flags asks for others.
///
/// | Bytes | Meaning |
/// |---|---|
/// | 0 | bits 0 to 3: the Photometric Interpretation, by its place in [`INTERPRETATIONS`]; 4: color by plane; 5: signed; 6: Samples per Pixel is byte 3, whatever the interpretation; 7: Bits Allocated is byte 1, and Bits Stored and High Bit are byte 2 |
/// | 1 | bits 0 to 2: Bits Allocated, by its place in [`ALLOCATED`]; the others: how far the sample is above the lowest bit, modulo what there is room for |
/// | 2 | Bits Stored: 0 for all of Bits Allocated, or else counted from 1 and modulo that |
/// | 3 | Samples per Pixel, for an interpretation that does not say it, or by the flag |
/// | 4, 5 | Rows, little-endian |
/// | 6, 7 | Columns, little-endian |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Image {
    pub interpretation: &'static str,
    pub samples: u16,
    pub by_plane: bool,
    pub signed: bool,
    pub allocated: u16,
    pub stored: u16,
    pub high_bit: u16,
    pub rows: u16,
    pub columns: u16,
}

/// The Photometric Interpretations and their numbers of samples. Those with none given take any: the
/// standard does not define them.
pub const INTERPRETATIONS: [(&str, Option<u8>); 16] = [
    ("MONOCHROME2", Some(1)),
    ("MONOCHROME1", Some(1)),
    ("PALETTE COLOR", Some(1)),
    ("RGB", Some(3)),
    ("YBR_FULL", Some(3)),
    ("YBR_FULL_422", Some(3)),
    ("YBR_ICT", Some(3)),
    ("YBR_RCT", Some(3)),
    ("YBR_PARTIAL_422", Some(3)),
    ("YBR_PARTIAL_420", Some(3)),
    ("HSV", Some(3)),
    ("ARGB", Some(4)),
    ("CMYK", Some(4)),
    ("XYB", Some(3)),
    ("SPECTRUM", None),
    ("", None),
];

/// The values of Bits Allocated.
pub const ALLOCATED: [u16; 8] = [8, 16, 1, 32, 24, 64, 40, 72];

impl Default for Image {
    /// One pixel of 8 bits.
    fn default() -> Self {
        Self {
            interpretation: "MONOCHROME2",
            samples: 1,
            by_plane: false,
            signed: false,
            allocated: 8,
            stored: 8,
            high_bit: 7,
            rows: 1,
            columns: 1,
        }
    }
}

impl Image {
    /// The bytes of an input that describe it.
    pub const LEN: usize = 8;

    const BY_PLANE: u8 = 1 << 4;
    const SIGNED: u8 = 1 << 5;
    const ANY_SAMPLES: u8 = 1 << 6;
    const ANY_CELL: u8 = 1 << 7;

    /// The one that `header` has from byte `at` on.
    pub fn read(header: &Header<'_>, at: usize) -> Self {
        let [flags, cell, stored, samples] = [0, 1, 2, 3].map(|byte| header.byte(at + byte));
        let (interpretation, own) = INTERPRETATIONS[usize::from(flags & 15)];
        let samples = match own {
            Some(own) if flags & Self::ANY_SAMPLES == 0 => own,
            _ => samples,
        };
        let (allocated, stored, high_bit) = if flags & Self::ANY_CELL == 0 {
            let allocated = ALLOCATED[usize::from(cell & 7)];
            let stored = match u16::from(stored) {
                0 => allocated,
                stored => 1 + (stored - 1) % allocated,
            };
            let above = u16::from(cell >> 3) % (allocated - stored + 1);
            (allocated, stored, stored - 1 + above)
        } else {
            (cell.into(), stored.into(), stored.into())
        };
        Self {
            interpretation,
            samples: samples.into(),
            by_plane: flags & Self::BY_PLANE != 0,
            signed: flags & Self::SIGNED != 0,
            allocated,
            stored,
            high_bit,
            rows: header.u16(at + 4),
            columns: header.u16(at + 6),
        }
    }

    /// The bytes that [`read`](Self::read) gives this from: what to write into an input.
    ///
    /// # Panics
    /// If there are none, as for a combination that no flag is for.
    pub fn to_bytes(self) -> [u8; Self::LEN] {
        let byte = |number: u16| u8::try_from(number).expect("a small number");
        let place = |found: Option<usize>| {
            u8::try_from(found.expect("one of the list")).expect("a short list")
        };
        let mut terms = INTERPRETATIONS.iter();
        let term = place(terms.position(|(term, _)| *term == self.interpretation));
        let allocated = place(ALLOCATED.iter().position(|bits| *bits == self.allocated));
        let above = byte(self.high_bit + 1 - self.stored);
        let planar = if self.by_plane { Self::BY_PLANE } else { 0 };
        let signed = if self.signed { Self::SIGNED } else { 0 };
        let [r0, r1] = self.rows.to_le_bytes();
        let [c0, c1] = self.columns.to_le_bytes();
        let bytes = [
            term | planar | signed,
            allocated | above << 3,
            byte(self.stored),
            byte(self.samples),
            r0,
            r1,
            c0,
            c1,
        ];
        assert_eq!(Self::read(&Header(&bytes), 0), self, "it can be written");
        bytes
    }

    /// Its attributes, without pixel data.
    pub fn attributes(&self) -> Dataset<'static> {
        let mut set = Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, self.samples),
            (tags::ROWS, self.rows),
            (tags::COLUMNS, self.columns),
            (tags::BITS_ALLOCATED, self.allocated),
            (tags::BITS_STORED, self.stored),
            (tags::HIGH_BIT, self.high_bit),
            (tags::PIXEL_REPRESENTATION, self.signed.into()),
        ] {
            set.set_u16s(tag, &[value]).expect("of VR US");
        }
        if self.samples > 1 {
            let planar = [self.by_plane.into()];
            set.set_u16s(tags::PLANAR_CONFIGURATION, &planar)
                .expect("of VR US");
        }
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, self.interpretation)
            .expect("of VR CS");
        set
    }
}

/// The transfer syntaxes whose decoder is [`JpegDecoder`](dcmkit::codecs::JpegDecoder), which can be
/// told to fill what is missing.
pub const JPEG: [&str; 4] = [
    uids::JPEG_BASELINE8_BIT,
    uids::JPEG_EXTENDED12_BIT,
    uids::JPEG_LOSSLESS,
    uids::JPEG_LOSSLESS_SV1,
];

/// Those whose decoder is [`JpegLsDecoder`](dcmkit::codecs::JpegLsDecoder), which can be told so too.
pub const JPEG_LS: [&str; 2] = [uids::JPEGLS_LOSSLESS, uids::JPEGLS_NEAR_LOSSLESS];
