//! The decoded frames of every encapsulated image of the corpus that the library has a decoder for,
//! compared sample by sample with those of DCMTK's and GDCM's decoders (REQ-CODEC-0004,
//! REQ-CODEC-0005; ADR 0008 decision 6, #687). Run by `--interop`, with the peers it needs.
//!
//! Per file, the image is the file's own Pixel Data (an icon in a sequence is not compared: the
//! peers decode the image of the instance). The library decodes every frame with [`registry`]; each
//! peer decodes the file to native samples:
//! - DCMTK with the decoder of the transfer syntax's [`Syntax`] row, to an Explicit VR Little
//!   Endian file whose Pixel Data is read back (`dcmdrle` for RLE Lossless, `dcmdjpeg` for JPEG,
//!   `dcmdjpls` for JPEG-LS);
//! - GDCM with `gdcm_decode.py` (the `python-gdcm` wheel, `$PYTHON`), to the bytes of the Pixel
//!   Data, as `gdcmconv --raw` does.
//!
//! The samples are compared as the integers they are, whatever the layout of the colour planes
//! ([`Layout`]): the largest absolute difference and the mean of the squares of the differences,
//! over all frames, must be within the tolerance `[decoded_tolerance.<keyword>]` of the manifest
//! states for the transfer syntax, which is (0, 0) for a lossless one. What is beyond it, a peer
//! that refuses the image, or an image the library cannot decode, fails the run unless the
//! file's `[decoded]` table of the manifest records it, with its reason: each kind of it, and
//! nothing else, as it is (a difference of samples with the largest one seen, which may not grow), so
//! that a fix, in the library or the peer, fails the run until the record is removed. An image one
//! peer cannot decode is compared with the other; one that neither decodes is recorded for both.
//! Where the corpus has the image of the file uncompressed too, in another file, the record can name it
//! as its `original`: every frame the library decodes must then be that file's, byte for byte. That is
//! for an image that no peer decodes.
//!
//! Decoders of a lossy transfer syntax may round otherwise, so most images differ a little. One whose
//! samples are all the same is recorded too, as `exact`: a record that no longer holds, and an image
//! that is exact and not recorded, fail the run. A change of the rounding is noticed by these.
//!
//! To add a codec: register its decoder in [`registry`] with the settings the comparison needs,
//! add the transfer syntax's row to [`SYNTAXES`], and its tolerance to the manifest.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use dcmkit::codecs::{
    CodecRegistry, ImageFrame, ImageFrames, PixelDescription, PlanarConfiguration, RleLossless,
    SampleType,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DicomFile, Value};
use dcmkit::parser::read_file;

use crate::check;
use crate::interop;
use crate::manifest::{DecodedExpect, Entry, Nature, PeerExpect, PeerOutcome, Tolerance};
use crate::pixels;

/// The reference decoders of a transfer syntax: what the comparison needs to add one.
pub struct Syntax {
    /// The transfer syntax UID.
    pub uid: &'static str,
    /// DCMTK's tool, which decodes the file to Explicit VR Little Endian, colour conversion off;
    /// `None` where DCMTK has none for it.
    pub dcmtk: Option<DcmtkTool>,
    /// Whether GDCM decodes it.
    pub gdcm: bool,
    /// Whether pydicom decodes it, with the decoders it has of its own and the packages that
    /// `corpus/interop-requirements.txt` pins: RLE Lossless (`pydicom_decode.py`, #700). Its JPEG
    /// decoders are plugins, of Pillow, pylibjpeg and GDCM; only GDCM is installed, and that is the
    /// other peer. Used by the comparison of what the library encodes (`transcode_peers`).
    pub pydicom: bool,
    /// Whether the peers are to have the samples of the library, all of them: the syntax is lossless, or
    /// defines its loss so that all decoders have the same samples, as JPEG-LS does, or the peer computes
    /// as the library does, as for JPEG 2000. Its tolerance is (0, 0) (`manifest` checks it).
    pub lossless: bool,
}

impl Syntax {
    /// DCMTK's decoder of what the library encodes: the row's tool, but `DCMDJPEG_OURS` (`+cn` alone)
    /// where its arguments have `+wc`. That option has `dcmdjpeg` read 16 bits that some encoders write
    /// after the code for a difference of 32768 in a lossless codestream; T.81 §H.1.2.2 has none, the
    /// library's encoder writes none, and with the option DCMTK decodes a 16-bit image of it wrongly
    /// (`transcode_peers`).
    pub fn dcmtk_of_ours(&self) -> Option<&DcmtkTool> {
        match &self.dcmtk {
            Some(tool) if tool.args.contains(&"+wc") => Some(&DCMDJPEG_OURS),
            other => other.as_ref(),
        }
    }

    /// The keyword of the transfer syntax, by which the manifest states its tolerance.
    pub fn keyword(&self) -> Option<&'static str> {
        dcmkit::dictionary::uid(self.uid).map(|entry| entry.keyword)
    }
}

/// A DCMTK program that decodes a file: `<program> <args> <input> <output>`, found beside `dcmdump`.
pub struct DcmtkTool {
    /// The program, without its extension.
    pub program: &'static str,
    /// What it takes before the file names, such as `+cn`, which turns off colour conversion.
    pub args: &'static [&'static str],
}

/// The transfer syntaxes the comparison covers, each with its reference decoders. The library
/// decodes an encapsulated image of the corpus only where its row is here (PS3.5 Annex A).
pub const SYNTAXES: &[Syntax] = &[
    // PS3.5 Annex G. DCMTK's `dcmdrle` has no colour conversion to turn off.
    Syntax {
        uid: uids::RLE_LOSSLESS,
        dcmtk: Some(DcmtkTool {
            program: "dcmdrle",
            args: &[],
        }),
        gdcm: true,
        pydicom: true,
        lossless: true,
    },
    // PS3.5 Annex A.4.11. None of the peers decodes it, as each was tried on an image the library
    // encoded (#700): DCMTK 3.7.0's dcmdjpeg, dcmdrle and dcmdjpls say the input transfer syntax is not
    // supported, GDCM 3.2.6 "cannot read the file as an image", and pydicom 3.0.2 has "no pixel data
    // decoders implemented" for it. `transcode_peers` lists the pairs.
    Syntax {
        uid: uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
        dcmtk: None,
        gdcm: false,
        pydicom: false,
        lossless: true,
    },
    // PS3.5 Annex A.4.13. DCMTK 3.7.0's dcmdjpeg, dcmdrle and dcmdjpls say that the input transfer
    // syntax is not supported, and pydicom 3.0.2 has "no pixel data decoders implemented" for it (tried
    // on an image of the corpus, #688). GDCM 3.2.6 "cannot change the transfer syntax to Explicit VR
    // Little Endian" of either image of the corpus. `originals` compares them with the uncompressed ones
    // they were made from.
    Syntax {
        uid: uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
        dcmtk: None,
        gdcm: false,
        pydicom: false,
        lossless: true,
    },
    // PS3.5 Annex A.4.1.
    Syntax {
        uid: uids::JPEG_LOSSLESS,
        dcmtk: Some(DCMDJPEG_LOSSLESS),
        gdcm: true,
        pydicom: false,
        lossless: true,
    },
    Syntax {
        uid: uids::JPEG_LOSSLESS_SV1,
        dcmtk: Some(DCMDJPEG_LOSSLESS),
        gdcm: true,
        pydicom: false,
        lossless: true,
    },
    // PS3.5 Annex A.4.1 too.
    Syntax {
        uid: uids::JPEG_BASELINE8_BIT,
        dcmtk: Some(DCMDJPEG_DCT),
        gdcm: true,
        pydicom: false,
        lossless: false,
    },
    Syntax {
        uid: uids::JPEG_EXTENDED12_BIT,
        dcmtk: Some(DCMDJPEG_DCT),
        gdcm: true,
        pydicom: false,
        lossless: false,
    },
    // PS3.5 Annex A.4.3. `dcmdjpls` has no conversion of color to turn off: it writes the components as
    // they were encoded, and undoes the color transforms of Hewlett-Packard of interleaved components as
    // the library does (tried with generated images; the corpus has none).
    // JPEG-LS Near-Lossless loses samples when it encodes, and none when it decodes: T.87 §A.4.4 says
    // what the reconstructed value is, so every decoder has the same, and there is no tolerance.
    Syntax {
        uid: uids::JPEGLS_LOSSLESS,
        dcmtk: Some(DCMDJPLS),
        gdcm: true,
        pydicom: false,
        lossless: true,
    },
    Syntax {
        uid: uids::JPEGLS_NEAR_LOSSLESS,
        dcmtk: Some(DCMDJPLS),
        gdcm: true,
        pydicom: false,
        lossless: true,
    },
    // PS3.5 Annex A.4.4. DCMTK has no decoder of JPEG 2000 that is free. pydicom's is a plugin, of GDCM
    // with what is installed.
    // T.800 Annex F and Annex E leave the arithmetic of the irreversible transformation and the
    // reconstruction of quantized coefficients to the decoder. GDCM's is OpenJPEG, of which `openjp2`,
    // the library's, is a port, so they round alike, and there is no tolerance (#695). GDCM is so no
    // independent witness of what is the same in both.
    Syntax {
        uid: uids::JPEG2000_LOSSLESS,
        dcmtk: None,
        gdcm: true,
        pydicom: false,
        lossless: true,
    },
    Syntax {
        uid: uids::JPEG2000,
        dcmtk: None,
        gdcm: true,
        pydicom: false,
        lossless: true,
    },
];

/// DCMTK's decoder of JPEG-LS.
pub const DCMDJPLS: DcmtkTool = DcmtkTool {
    program: "dcmdjpls",
    args: &[],
};

/// DCMTK's decoder of JPEG for the DCT processes: no colour conversion. Its default for the
/// chrominance of fewer samples than there are pixels is interpolation, as the library does it.
pub const DCMDJPEG_DCT: DcmtkTool = DcmtkTool {
    program: "dcmdjpeg",
    args: &["+cn"],
};

/// DCMTK's decoder of JPEG for what the library encodes, any process: no colour conversion, and none
/// of the options for other encoders' faults (`Syntax::dcmtk_of_ours`).
pub const DCMDJPEG_OURS: DcmtkTool = DcmtkTool {
    program: "dcmdjpeg",
    args: &["+cn"],
};

/// DCMTK's decoder of JPEG for the lossless process: `+cn`, no colour conversion, and `+wc`, which
/// has it read the 16 bits that some encoders write after the code for a difference of 32768,
/// where T.81 §H.1.2.2 has none. The library finds that out by itself. Without the option DCMTK
/// warns of a bad Huffman code in the two files that have the fault, and writes wrong samples for
/// one of them, `gdcm/MITRA_CORNELL.dcm`; the others it decodes the same with and without.
const DCMDJPEG_LOSSLESS: DcmtkTool = DcmtkTool {
    program: "dcmdjpeg",
    args: &["+cn", "+wc"],
};

/// The decoders of the library as the comparison uses them: the library's, but RLE Lossless fills
/// what a frame lacks, as the corpus has a file whose last byte is cut off (decisions of #686): the
/// reference tools decode it likewise.
pub fn registry() -> CodecRegistry {
    CodecRegistry::new().with_decoder(
        uids::RLE_LOSSLESS,
        RleLossless::new().with_missing_filled(true),
    )
}

/// The peers: where they are.
pub struct Peers {
    dcmtk: Dcmtk,
    gdcm: Gdcm,
}

/// DCMTK's decoders.
pub struct Dcmtk {
    /// The directory of DCMTK's programs, as `dcmdump`'s path says.
    dcmdump: String,
    /// Where they write what they decode, each file removed once read.
    work: PathBuf,
}

/// GDCM's decoders.
pub struct Gdcm {
    /// The Python with `gdcm`.
    python: String,
    /// `gdcm_decode.py`.
    script: PathBuf,
    /// Where it writes what it decodes, each file removed once read.
    work: PathBuf,
}

impl Peers {
    /// The peers the table [`SYNTAXES`] names: DCMTK's programs beside `dcmdump`, and a Python
    /// that imports `gdcm` (corpus/interop-requirements.txt). Or what is missing, all of it.
    pub fn find(tools: &interop::Tools, root: &Path) -> Result<Self, String> {
        let work = interop::absolute(&root.join("target").join("corpus-decoded"));
        let programs = SYNTAXES.iter().filter_map(|syntax| syntax.dcmtk.as_ref());
        match (
            Dcmtk::find(tools, programs, &work),
            Gdcm::find(tools, root, &work),
        ) {
            (Ok(dcmtk), Ok(gdcm)) => Ok(Self { dcmtk, gdcm }),
            (dcmtk, gdcm) => {
                let missing = [dcmtk.err(), gdcm.err()];
                Err(missing.into_iter().flatten().collect::<Vec<_>>().join("; "))
            }
        }
    }
}

impl Dcmtk {
    /// DCMTK's `programs` beside `dcmdump`, or those that are missing. What they decode is written
    /// in `work`.
    pub fn find<'t>(
        tools: &interop::Tools,
        programs: impl IntoIterator<Item = &'t DcmtkTool>,
        work: &Path,
    ) -> Result<Self, String> {
        let mut missing = Vec::new();
        for tool in programs {
            let program = interop::beside_dcmdump(&tools.dcmdump, tool.program);
            let runs = Command::new(&program)
                .arg("--version")
                .output()
                .is_ok_and(|output| output.status.success());
            if !runs {
                missing.push(format!(
                    "DCMTK's {} is not beside dcmdump ({program})",
                    tool.program
                ));
            }
        }
        if !missing.is_empty() {
            return Err(missing.join("; "));
        }
        Ok(Self {
            dcmdump: tools.dcmdump.clone(),
            work: work.to_path_buf(),
        })
    }
}

impl Gdcm {
    /// The Python of `tools`, if it imports `gdcm`. What it decodes is written in `work`.
    pub fn find(tools: &interop::Tools, root: &Path, work: &Path) -> Result<Self, String> {
        let python = tools
            .python
            .as_ref()
            .map_err(|why| format!("GDCM needs a Python: {why}"))?;
        let imports = Command::new(python)
            .args(["-I", "-c", "import gdcm"])
            .output()
            .is_ok_and(|output| output.status.success());
        if !imports {
            return Err(format!(
                "{python} does not import gdcm (pip install --require-hashes --only-binary :all: -r \
                 corpus/interop-requirements.txt)"
            ));
        }
        Ok(Self {
            python: python.clone(),
            script: interop::absolute(&root.join("corpus").join("harness").join("gdcm_decode.py")),
            work: work.to_path_buf(),
        })
    }
}

/// The two reference decoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Peer {
    /// DCMTK's decoder.
    Dcmtk,
    /// GDCM's.
    Gdcm,
}

impl Peer {
    /// As the reports spell it.
    fn name(self) -> &'static str {
        match self {
            Self::Dcmtk => "DCMTK",
            Self::Gdcm => "GDCM",
        }
    }

    /// The key of the manifest's `[decoded."<file id>"]` table.
    fn key(self) -> &'static str {
        match self {
            Self::Dcmtk => "dcmtk",
            Self::Gdcm => "gdcm",
        }
    }

    fn expected(self, expect: Option<&DecodedExpect>) -> Option<&PeerExpect> {
        let expect = expect?;
        match self {
            Self::Dcmtk => expect.dcmtk.as_ref(),
            Self::Gdcm => expect.gdcm.as_ref(),
        }
    }
}

/// How the samples of a frame lie in its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    pixels: u64,
    samples: u64,
    /// Bytes of a sample's cell.
    width: u64,
    signed: bool,
    /// All the first samples, then all the second: Planar Configuration 1.
    planar: bool,
}

impl Layout {
    /// The layout `description` says its frames have, and their length: the cells of 1-bit pixels
    /// are the bytes of a frame, which compare as they are.
    fn of(description: &PixelDescription) -> Option<(Self, u64)> {
        let frame_len = description.frame_len().ok()?;
        let planar = description.planar_configuration() == Some(PlanarConfiguration::ColorByPlane);
        let signed = description.sample_type() == SampleType::Signed;
        let layout = if description.bits_allocated() == 1 {
            Self {
                pixels: frame_len,
                samples: 1,
                width: 1,
                signed: false,
                planar: false,
            }
        } else {
            Self {
                pixels: u64::from(description.rows()) * u64::from(description.columns()),
                samples: u64::from(description.samples_per_pixel()),
                width: u64::from(description.bits_allocated() / 8),
                signed,
                planar,
            }
        };
        (layout.pixels * layout.samples * layout.width == frame_len).then_some((layout, frame_len))
    }

    /// Whether frames of the two layouts hold the same samples, in whatever order.
    fn same_samples(&self, other: &Self) -> bool {
        (self.pixels, self.samples, self.width, self.signed)
            == (other.pixels, other.samples, other.width, other.signed)
    }

    /// The sample `sample` of pixel `pixel` in `frame`, which is as long as the layout says.
    fn get(&self, frame: &[u8], pixel: u64, sample: u64) -> i64 {
        let index = if self.planar {
            sample * self.pixels + pixel
        } else {
            pixel * self.samples + sample
        };
        let width = usize::try_from(self.width).unwrap_or(0);
        let at = usize::try_from(index * self.width).unwrap_or(usize::MAX);
        let mut value = 0u64;
        for (shift, byte) in frame
            .get(at..at.saturating_add(width))
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            value |= u64::from(*byte) << (8 * shift);
        }
        let bits = 8 * self.width;
        if self.signed && bits < 64 && value >> (bits - 1) & 1 == 1 {
            // Two's complement: the sign bit is that of the cell.
            return i64::try_from(value).unwrap_or(i64::MAX) - (1i64 << bits);
        }
        i64::try_from(value).unwrap_or(i64::MAX)
    }
}

/// How far two decodings of an image are from each other.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    /// The samples compared.
    pub samples: u64,
    /// The largest absolute difference.
    pub max_abs: u64,
    sum_squares: u128,
}

impl Stats {
    /// The mean of the squares of the differences, 0 for no sample.
    pub fn mse(&self) -> f64 {
        if self.samples == 0 {
            return 0.0;
        }
        self.sum_squares as f64 / self.samples as f64
    }

    /// Whether this is within `tolerance`: both bounds hold.
    fn within(&self, tolerance: &Tolerance) -> bool {
        self.max_abs <= tolerance.max_abs && self.mse() <= tolerance.mse
    }

    /// Whether no sample differs.
    pub fn exact(&self) -> bool {
        self.max_abs == 0
    }

    /// Adds the differences of the samples `ours` from those of `theirs`, which are as many, as the
    /// numbers they are: the bits of a cell that are not the sample do not count (PS3.5 §8.1.1).
    pub fn add_numbers(&mut self, ours: &[i64], theirs: &[i64]) {
        self.samples += ours.len() as u64;
        for (a, b) in ours.iter().zip(theirs) {
            let difference = a.abs_diff(*b);
            self.max_abs = self.max_abs.max(difference);
            self.sum_squares += u128::from(difference) * u128::from(difference);
        }
    }

    /// Adds the differences of one more frame.
    fn add(&mut self, ours: (&[u8], &Layout), theirs: (&[u8], &Layout)) {
        let ((ours, mine), (theirs, other)) = (ours, theirs);
        let (pixels, samples) = (mine.pixels, mine.samples);
        self.samples += pixels * samples;
        if ours == theirs && mine.planar == other.planar {
            return;
        }
        for pixel in 0..pixels {
            for sample in 0..samples {
                let a = mine.get(ours, pixel, sample);
                let b = other.get(theirs, pixel, sample);
                let difference = a.abs_diff(b);
                self.max_abs = self.max_abs.max(difference);
                self.sum_squares += u128::from(difference) * u128::from(difference);
            }
        }
    }
}

impl std::fmt::Display for Stats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "largest difference {}, mean squared error {:.6} over {} samples",
            self.max_abs,
            self.mse(),
            self.samples
        )
    }
}

/// What a peer's decoding of an image came to, against ours.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// Within the tolerance of the transfer syntax.
    Within(Stats),
    /// Beyond it.
    Beyond(Stats),
    /// Not even samples of the shape ours are, which says what is not.
    Layout(String),
    /// The peer fails; why, as it says.
    Refused(String),
}

impl Found {
    /// The classification of `stats` against `tolerance`.
    pub fn of(stats: Stats, tolerance: &Tolerance) -> Self {
        if stats.within(tolerance) {
            Self::Within(stats)
        } else {
            Self::Beyond(stats)
        }
    }

    /// For the report: the outcome in a word or two.
    pub fn describe(&self) -> String {
        match self {
            Self::Within(stats) if stats.exact() => "exact".to_owned(),
            Self::Within(stats) => format!("within tolerance ({stats})"),
            Self::Beyond(stats) => format!("differs ({stats})"),
            Self::Layout(why) => format!("differs ({why})"),
            Self::Refused(why) => format!("refuses ({why})"),
        }
    }
}

/// A frame the library decoded, and how its samples lie.
pub struct Frame {
    /// Its bytes.
    pub data: Vec<u8>,
    layout: Layout,
    len: u64,
}

impl Frame {
    /// `frame`, if its description says how its samples lie.
    pub fn of(frame: ImageFrame<'_>) -> Option<Self> {
        let (layout, len) = Layout::of(frame.description())?;
        Some(Self {
            data: frame.into_data().into_owned(),
            layout,
            len,
        })
    }
}

/// Compares the frames `ours` with the bytes a peer decoded to, `theirs`: every frame, as long as
/// `layout` says, one after the other, and perhaps a byte of padding at the end.
///
/// `layout` is that of the peer's frames, as its output says, and `tolerance` the transfer
/// syntax's.
fn against(ours: &[Frame], theirs: &[u8], layout: &Layout, tolerance: &Tolerance) -> Found {
    let Some(first) = ours.first() else {
        return Found::Layout("the library decoded no frame".to_owned());
    };
    if !first.layout.same_samples(layout) {
        return Found::Layout(format!(
            "its samples are {}, ours {}",
            shape(layout),
            shape(&first.layout)
        ));
    }
    let needed = ours.iter().map(|frame| frame.len).sum::<u64>();
    let have = theirs.len() as u64;
    if have < needed || have - needed > 1 {
        return Found::Layout(format!(
            "it decoded {have} bytes, ours {needed} ({} frame{})",
            ours.len(),
            if ours.len() == 1 { "" } else { "s" }
        ));
    }
    let mut stats = Stats::default();
    let mut rest = theirs;
    for frame in ours {
        let Some(len) = usize::try_from(frame.len)
            .ok()
            .filter(|len| *len <= rest.len())
        else {
            return Found::Layout("a frame is longer than the bytes it decoded".to_owned());
        };
        let (theirs, after) = rest.split_at(len);
        rest = after;
        stats.add((&frame.data, &frame.layout), (theirs, layout));
    }
    Found::of(stats, tolerance)
}

fn shape(layout: &Layout) -> String {
    format!(
        "{} pixels of {} {} sample{} of {} bits",
        layout.pixels,
        layout.samples,
        if layout.signed { "signed" } else { "unsigned" },
        if layout.samples == 1 { "" } else { "s" },
        layout.width * 8
    )
}

/// What the comparison of one file found.
#[derive(Debug, Default)]
pub struct Findings {
    /// The transfer syntax's keyword.
    keyword: String,
    /// The frames compared.
    frames: usize,
    /// Why the library cannot decode the image.
    ours: Option<String>,
    dcmtk: Option<Found>,
    gdcm: Option<Found>,
    /// Whether the frames are those of the native file that the entry names as the original.
    original: Option<Result<(), String>>,
    /// What is not as the entry says, or as the run needs it.
    pub problems: Vec<String>,
}

impl Findings {
    /// For the report, and as the verbose trace of the run.
    pub fn describe(&self) -> String {
        if let Some(why) = &self.ours {
            return format!("{}: the library cannot decode it ({why})", self.keyword);
        }
        let peer = |found: &Option<Found>| {
            found
                .as_ref()
                .map_or_else(|| "no decoder".to_owned(), Found::describe)
        };
        let original = match &self.original {
            None => String::new(),
            Some(Ok(())) => "; exact against the original".to_owned(),
            Some(Err(why)) => format!("; not the original ({why})"),
        };
        format!(
            "{}, {} frame{}: DCMTK {}; GDCM {}{original}",
            self.keyword,
            self.frames,
            if self.frames == 1 { "" } else { "s" },
            peer(&self.dcmtk),
            peer(&self.gdcm)
        )
    }

    fn found(&self, peer: Peer) -> Option<&Found> {
        match peer {
            Peer::Dcmtk => self.dcmtk.as_ref(),
            Peer::Gdcm => self.gdcm.as_ref(),
        }
    }
}

/// Decodes every frame of `file`'s own image with `codecs`.
fn decode(
    file: &DicomFile<'_>,
    transfer_syntax: &str,
    codecs: &CodecRegistry,
) -> Result<Vec<Frame>, String> {
    let frames = ImageFrames::of(&file.dataset, transfer_syntax, codecs)
        .map_err(|error| error.to_string())?;
    let mut decoded = Vec::new();
    for index in 0..frames.len() {
        let frame = frames
            .get(index)
            .map_err(|error| format!("frame {index}: {error}"))?;
        let frame =
            Frame::of(frame).ok_or_else(|| format!("frame {index} has no layout of samples"))?;
        decoded.push(frame);
    }
    Ok(decoded)
}

/// Whether the frames `ours` are those of the native file at `path`, or what is not.
fn same_as_original(ours: &[Frame], path: &Path, codecs: &CodecRegistry) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let file = read_file(&bytes).map_err(|error| error.to_string())?;
    let transfer_syntax = file.meta.transfer_syntax_uid();
    let transfer_syntax = transfer_syntax.ok_or("it has no transfer syntax")?;
    let theirs = decode(&file, transfer_syntax, codecs)?;
    if ours.len() != theirs.len() {
        return Err(format!("{} frames of {}", ours.len(), theirs.len()));
    }
    for (index, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
        if ours.layout != theirs.layout {
            let (ours, theirs) = (shape(&ours.layout), shape(&theirs.layout));
            return Err(format!("frame {index} has {ours}, the original {theirs}"));
        }
        if ours.data != theirs.data {
            return Err(format!("frame {index} differs"));
        }
    }
    Ok(())
}

/// Compares the image of `file`, read from the cache at `path`, with the peers, if it is an
/// encapsulated one the library decodes. `None` for any other file. `original` is where the file is
/// whose frames the entry says are those of this one.
pub fn run(
    entry: &Entry,
    file: &DicomFile<'_>,
    path: &Path,
    peers: &Peers,
    (tolerances, expect, original): (
        &BTreeMap<String, Tolerance>,
        Option<&DecodedExpect>,
        Option<&Path>,
    ),
) -> Option<Findings> {
    let transfer_syntax = file.meta.transfer_syntax_uid()?;
    let codecs = registry();
    let encapsulated = file.dataset.get(tags::PIXEL_DATA).is_some_and(|element| {
        matches!(
            element.value,
            Value::Encapsulated(_) | Value::DeferredEncapsulated(_)
        )
    });
    if !encapsulated || !pixels::has_decoder(&codecs, transfer_syntax) {
        return None;
    }
    let mut findings = Findings {
        keyword: check::transfer_syntax_keyword(file)
            .unwrap_or(transfer_syntax)
            .to_owned(),
        ..Findings::default()
    };
    let Some(syntax) = SYNTAXES
        .iter()
        .find(|syntax| syntax.uid == transfer_syntax.trim_end_matches(['\0', ' ']))
    else {
        findings.problems.push(format!(
            "the library decodes {}, which SYNTAXES (corpus/harness/src/pixel_parity.rs) names \
             no reference decoder for: add its row",
            findings.keyword
        ));
        return Some(findings);
    };
    let Some(tolerance) = tolerances.get(&findings.keyword) else {
        findings.problems.push(format!(
            "the manifest states no tolerance for {}: add [decoded_tolerance.{}]",
            findings.keyword, findings.keyword
        ));
        return Some(findings);
    };

    let ours = match decode(file, transfer_syntax, &codecs) {
        Ok(frames) => frames,
        Err(why) => {
            findings.problems.extend(judge_ours(Some(&why), expect));
            findings.ours = Some(why);
            return Some(findings);
        }
    };
    findings.problems.extend(judge_ours(None, expect));
    findings.frames = ours.len();
    if let Some(original) = original {
        let result = same_as_original(&ours, original, &codecs);
        let problem = result.as_ref().err();
        findings.problems.extend(
            problem.map(|why| format!("decoded frames: they are not those of the original: {why}")),
        );
        findings.original = Some(result);
    }

    let stem = &entry.sha256[..entry.sha256.len().min(16)];
    let ours = &ours;
    let (dcmtk, gdcm) = std::thread::scope(|scope| {
        let dcmtk = syntax.dcmtk.as_ref().map(|tool| {
            scope.spawn(move || via_dcmtk(&peers.dcmtk, tool, path, stem, ours, tolerance))
        });
        let gdcm = syntax
            .gdcm
            .then(|| scope.spawn(move || via_gdcm(&peers.gdcm, path, stem, ours, tolerance)));
        (
            dcmtk.map(|handle| handle.join().unwrap_or_else(|_| panic_found())),
            gdcm.map(|handle| handle.join().unwrap_or_else(|_| panic_found())),
        )
    });
    findings.dcmtk = dcmtk;
    findings.gdcm = gdcm;
    for peer in [Peer::Dcmtk, Peer::Gdcm] {
        if let Some(found) = findings.found(peer) {
            findings
                .problems
                .extend(judge(peer, found, peer.expected(expect), syntax.lossless));
        }
    }
    Some(findings)
}

fn panic_found() -> Found {
    Found::Layout("the comparison panicked".to_owned())
}

/// What is wrong, if anything, with how the library's own decoding came out, for the entry.
fn judge_ours(failed: Option<&str>, expect: Option<&DecodedExpect>) -> Option<String> {
    let recorded = expect.and_then(|expect| expect.ours.as_ref());
    match (failed, recorded) {
        (Some(why), None) => Some(format!(
            "decoded frames: the library cannot decode the image ({why}); if that is right, \
             record it in the manifest as [decoded.\"<this file>\"] ours = {{ outcome = \"refuses\", why = \"…\" }}"
        )),
        (None, Some(_)) => Some(
            "decoded frames: the library decodes the image now: remove its `ours` from the manifest's [decoded] table"
                .to_owned(),
        ),
        (Some(_), Some(recorded)) if recorded.outcome != PeerOutcome::Refuses => {
            Some("decoded frames: the manifest's decoded `ours` can only be \"refuses\"".to_owned())
        }
        _ => None,
    }
}

/// What is wrong, if anything, with what `peer` found, against the entry's record of it. For a
/// transfer syntax that is not `lossless`, samples that are all the same are to be recorded.
fn judge(
    peer: Peer,
    found: &Found,
    recorded: Option<&PeerExpect>,
    lossless: bool,
) -> Option<String> {
    let name = peer.name();
    let key = peer.key();
    let kind = match found {
        Found::Within(stats) if stats.exact() && !lossless => Some(PeerOutcome::Exact),
        Found::Within(_) => None,
        Found::Beyond(_) | Found::Layout(_) => Some(PeerOutcome::Differs),
        Found::Refused(_) => Some(PeerOutcome::Refuses),
    };
    let why_it = match found {
        Found::Beyond(stats) => format!("nature = \"samples\", max_abs = {}, ", stats.max_abs),
        Found::Layout(_) => "nature = \"layout\", ".to_owned(),
        _ => String::new(),
    };
    match (kind, recorded) {
        (None, None) => None,
        (None, Some(recorded)) if recorded.outcome == PeerOutcome::Exact => Some(format!(
            "decoded frames: {name} is no longer exact, but {}: if the library's decoder was not \
             meant to change, that is a fault; else remove `{key}` from the manifest's [decoded] \
             table of this file ({:?})",
            found.describe(),
            recorded.why
        )),
        (None, Some(recorded)) => Some(format!(
            "decoded frames: {name} agrees now, within the tolerance: remove \
             `{key}` from the manifest's [decoded] table of this file ({:?})",
            recorded.why
        )),
        (Some(kind), None) => Some(format!(
            "decoded frames: {name} {}; if that is right, record it in the manifest as [decoded.\"<this file>\"] {key} = \
             {{ outcome = \"{}\", {why_it}why = \"…\" }}",
            found.describe(),
            outcome_name(kind)
        )),
        (Some(kind), Some(recorded)) if kind != recorded.outcome => Some(format!(
            "decoded frames: {name} {}, the manifest records {:?}: set `{key}` in its [decoded] table for this file",
            found.describe(),
            outcome_name(recorded.outcome)
        )),
        (Some(_), Some(recorded)) => grown(found, recorded)
            .map(|why| format!("decoded frames: {name} {why}: update `{key}` in the manifest's [decoded] table of this file")),
    }
}

/// How a decoder that `differs` is other than recorded: another nature, or a larger difference.
fn grown(found: &Found, recorded: &PeerExpect) -> Option<String> {
    let (nature, seen) = match found {
        Found::Beyond(stats) => (Nature::Samples, Some(stats.max_abs)),
        Found::Layout(_) => (Nature::Layout, None),
        _ => return None,
    };
    if recorded.outcome == PeerOutcome::Differs && recorded.nature != Some(nature) {
        return Some(format!("now differs in another way: {}", found.describe()));
    }
    match (seen, recorded.max_abs) {
        (Some(seen), Some(recorded)) if seen > recorded => Some(format!(
            "differs by up to {seen} now, the manifest records {recorded}"
        )),
        _ => None,
    }
}

fn outcome_name(outcome: PeerOutcome) -> &'static str {
    match outcome {
        PeerOutcome::Refuses => "refuses",
        PeerOutcome::Differs => "differs",
        PeerOutcome::Exact => "exact",
    }
}

/// The last non-empty line of what a failed tool printed, shortened.
fn why(stderr: &[u8], status: &std::process::ExitStatus) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or_default();
    if line.is_empty() {
        return format!("exits with {status}, and says nothing");
    }
    line.chars().take(200).collect()
}

/// DCMTK's decoder of `tool`, over `path`, against `ours`.
pub fn via_dcmtk(
    dcmtk: &Dcmtk,
    tool: &DcmtkTool,
    path: &Path,
    stem: &str,
    ours: &[Frame],
    tolerance: &Tolerance,
) -> Found {
    match dcmtk_output(dcmtk, tool, path, stem) {
        Ok(bytes) => dcmtk_frames(&bytes, ours, tolerance),
        Err(found) => found,
    }
}

/// The Explicit VR Little Endian file that DCMTK's `tool` writes of `path`, the file removed once read.
/// What is not that is [`Found::Refused`] if the program fails, and [`Found::Layout`] if it cannot be
/// run or its output cannot be read.
pub fn dcmtk_output(
    dcmtk: &Dcmtk,
    tool: &DcmtkTool,
    path: &Path,
    stem: &str,
) -> Result<Vec<u8>, Found> {
    if let Err(error) = std::fs::create_dir_all(&dcmtk.work) {
        return Err(Found::Layout(format!("{}: {error}", dcmtk.work.display())));
    }
    let output = dcmtk.work.join(format!("{stem}-dcmtk.dcm"));
    let program = interop::beside_dcmdump(&dcmtk.dcmdump, tool.program);
    let ran = Command::new(&program)
        .args(tool.args)
        .arg(path)
        .arg(&output)
        .output();
    let found = match ran {
        Err(error) => Err(Found::Layout(format!("cannot run {program}: {error}"))),
        Ok(ran) if !ran.status.success() => Err(Found::Refused(why(&ran.stderr, &ran.status))),
        Ok(_) => std::fs::read(&output)
            .map_err(|error| Found::Layout(format!("{}: {error}", output.display()))),
    };
    if let Err(error) = std::fs::remove_file(&output)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(Found::Layout(format!("{}: {error}", output.display())));
    }
    found
}

/// The Explicit VR Little Endian file `bytes` DCMTK wrote, against `ours`.
fn dcmtk_frames(bytes: &[u8], ours: &[Frame], tolerance: &Tolerance) -> Found {
    let file = match read_file(bytes) {
        Ok(file) => file,
        Err(error) => return Found::Layout(format!("its output does not read: {error}")),
    };
    let description = match PixelDescription::of(&file.dataset) {
        Ok(description) => description,
        Err(error) => return Found::Layout(format!("its output has no description: {error}")),
    };
    let Some((layout, _)) = Layout::of(&description) else {
        return Found::Layout("its output has frames of no native size".to_owned());
    };
    let Some(value) = file
        .dataset
        .get(tags::PIXEL_DATA)
        .and_then(|element| element.value_bytes())
    else {
        return Found::Layout("its output has no native Pixel Data".to_owned());
    };
    against(ours, value, &layout, tolerance)
}

/// GDCM's decoding of `path`, with `gdcm_decode.py`, against `ours`.
pub fn via_gdcm(
    gdcm: &Gdcm,
    path: &Path,
    stem: &str,
    ours: &[Frame],
    tolerance: &Tolerance,
) -> Found {
    match gdcm_output(gdcm, path, stem) {
        Ok((line, bytes)) => gdcm_frames(&line, &bytes, ours, tolerance),
        Err(found) => found,
    }
}

/// What `gdcm_decode.py` made of `path`: the line it printed, and the bytes it wrote, which are
/// removed once read. What is not that is [`Found::Refused`] if GDCM fails, and [`Found::Layout`] if
/// the script cannot be run or its output cannot be read.
pub fn gdcm_output(gdcm: &Gdcm, path: &Path, stem: &str) -> Result<(String, Vec<u8>), Found> {
    run_script(
        &gdcm.python,
        &gdcm.script,
        &gdcm.work,
        path,
        &format!("{stem}-gdcm.raw"),
    )
}

/// Runs `python -I script path output` with `output` in `work`, as `gdcm_decode.py` and
/// `pydicom_decode.py` are: the line the script printed and the bytes it wrote, which are removed once
/// read.
pub fn run_script(
    python: &str,
    script: &Path,
    work: &Path,
    path: &Path,
    name: &str,
) -> Result<(String, Vec<u8>), Found> {
    if let Err(error) = std::fs::create_dir_all(work) {
        return Err(Found::Layout(format!("{}: {error}", work.display())));
    }
    let output = work.join(name);
    let ran = Command::new(python)
        .arg("-I")
        .arg(script)
        .arg(path)
        .arg(&output)
        .output();
    let found = match ran {
        Err(error) => Err(Found::Layout(format!("cannot run {python}: {error}"))),
        Ok(ran) if !ran.status.success() => Err(Found::Refused(why(&ran.stderr, &ran.status))),
        Ok(ran) => match std::fs::read(&output) {
            Err(error) => Err(Found::Layout(format!("{}: {error}", output.display()))),
            Ok(bytes) => Ok((String::from_utf8_lossy(&ran.stdout).into_owned(), bytes)),
        },
    };
    if let Err(error) = std::fs::remove_file(&output)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(Found::Layout(format!("{}: {error}", output.display())));
    }
    found
}

/// What `gdcm_decode.py` printed, `line`, and the bytes it wrote, against `ours`: GDCM's layout is
/// that of ours but for the Planar Configuration it states.
fn gdcm_frames(line: &str, bytes: &[u8], ours: &[Frame], tolerance: &Tolerance) -> Found {
    let Some(first) = ours.first() else {
        return Found::Layout("the library decoded no frame".to_owned());
    };
    let Some(planar) = line
        .split_whitespace()
        .find_map(|word| word.strip_prefix("planar="))
    else {
        return Found::Layout(format!("gdcm_decode.py said {line:?}, with no planar="));
    };
    let layout = Layout {
        planar: planar == "1",
        ..first.layout
    };
    against(ours, bytes, &layout, tolerance)
}

/// What the comparisons of a run came to.
#[derive(Default)]
pub struct Tally {
    /// Images compared (or refused by the library), per transfer syntax keyword; not those that no
    /// peer decodes and the entry names no original of.
    images: BTreeMap<String, usize>,
    dcmtk: PeerTally,
    gdcm: PeerTally,
    /// Images whose frames are those of their original.
    original: usize,
    /// Images the library cannot decode, as the entries record.
    ours_refused: usize,
}

#[derive(Default)]
struct PeerTally {
    exact: usize,
    within: usize,
    refused: usize,
    differs: usize,
}

impl PeerTally {
    fn count(&mut self, found: &Found) {
        match found {
            Found::Within(stats) if stats.exact() => self.exact += 1,
            Found::Within(_) => self.within += 1,
            Found::Refused(_) => self.refused += 1,
            Found::Beyond(_) | Found::Layout(_) => self.differs += 1,
        }
    }

    fn describe(&self, name: &str) -> String {
        format!(
            "{name}: {} exact, {} within tolerance, {} differ, {} refused",
            self.exact, self.within, self.differs, self.refused
        )
    }
}

impl Tally {
    /// Counts one file's findings.
    pub fn count(&mut self, findings: &Findings) {
        let no_peer = findings.dcmtk.is_none() && findings.gdcm.is_none();
        if no_peer && findings.original.is_none() && findings.ours.is_none() {
            return;
        }
        *self.images.entry(findings.keyword.clone()).or_default() += 1;
        self.ours_refused += usize::from(findings.ours.is_some());
        self.original += usize::from(findings.original == Some(Ok(())));
        if let Some(found) = &findings.dcmtk {
            self.dcmtk.count(found);
        }
        if let Some(found) = &findings.gdcm {
            self.gdcm.count(found);
        }
    }

    /// Prints what was compared.
    pub fn print(&self) {
        let images: usize = self.images.values().sum();
        let syntaxes: Vec<String> = self
            .images
            .iter()
            .map(|(keyword, count)| format!("{count} {keyword}"))
            .collect();
        println!(
            "decoded frames against DCMTK and GDCM: {images} image(s) ({}); {}; {}; {} exact \
             against their original; {} the library cannot decode",
            syntaxes.join(", "),
            self.dcmtk.describe("DCMTK"),
            self.gdcm.describe("GDCM"),
            self.original,
            self.ours_refused
        );
    }

    /// What a run over the whole corpus must have found, and did not: images to compare.
    pub fn vacuous(&self) -> Vec<String> {
        if self.images.is_empty() {
            return vec![
                "no encapsulated image of the corpus was compared: the comparison tests nothing"
                    .to_owned(),
            ];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dcmkit::codecs::{CodecError, CodestreamHeader, DecodeRequest, Decoded, Decoder};
    use dcmkit::core::Vr;
    use dcmkit::encoding::TransferSyntax;
    use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData, FileMeta};
    use dcmkit::parser::{WriteOptions, write_file};

    const EXACT: Tolerance = Tolerance {
        max_abs: 0,
        mse: 0.0,
    };

    fn layout(pixels: u64, samples: u64, width: u64, planar: bool) -> Layout {
        Layout {
            pixels,
            samples,
            width,
            signed: false,
            planar,
        }
    }

    fn frame(data: Vec<u8>, layout: Layout) -> Frame {
        let len = data.len() as u64;
        Frame { data, layout, len }
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn equal_samples_are_exact() {
        let layout = layout(4, 1, 1, false);
        let ours = [frame(vec![1, 2, 3, 4], layout)];
        let found = against(&ours, &[1, 2, 3, 4], &layout, &EXACT);
        assert_eq!(
            found,
            Found::Within(Stats {
                samples: 4,
                ..Stats::default()
            })
        );
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn one_wrong_sample_is_beyond_an_exact_tolerance() {
        let layout = layout(4, 1, 1, false);
        let ours = [frame(vec![1, 2, 3, 4], layout)];
        let Found::Beyond(stats) = against(&ours, &[1, 2, 3, 7], &layout, &EXACT) else {
            panic!("a sample of 4 against 7 is beyond an exact tolerance");
        };
        assert_eq!((stats.max_abs, stats.samples), (3, 4));
        assert!((stats.mse() - 9.0 / 4.0).abs() < 1e-12);
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn a_tolerance_has_two_bounds() {
        let layout = layout(4, 1, 1, false);
        let ours = [frame(vec![10, 10, 10, 10], layout)];
        let theirs = [10, 10, 10, 12];
        // max 2, mse 1.
        for (tolerance, within) in [
            (
                Tolerance {
                    max_abs: 2,
                    mse: 1.0,
                },
                true,
            ),
            (
                Tolerance {
                    max_abs: 1,
                    mse: 1.0,
                },
                false,
            ),
            (
                Tolerance {
                    max_abs: 2,
                    mse: 0.9,
                },
                false,
            ),
        ] {
            let found = against(&ours, &theirs, &layout, &tolerance);
            assert_eq!(matches!(found, Found::Within(_)), within, "{tolerance:?}");
        }
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn planes_compare_with_interleaved_samples() {
        // Two RGB pixels: R1 G1 B1 R2 G2 B2, and as planes: R1 R2 G1 G2 B1 B2.
        let interleaved = layout(2, 3, 1, false);
        let planes = layout(2, 3, 1, true);
        let ours = [frame(vec![1, 2, 3, 4, 5, 6], interleaved)];
        let found = against(&ours, &[1, 4, 2, 5, 3, 6], &planes, &EXACT);
        assert!(
            matches!(found, Found::Within(stats) if stats.exact()),
            "{found:?}"
        );
        let found = against(&ours, &[1, 2, 3, 4, 5, 6], &planes, &EXACT);
        assert!(matches!(found, Found::Beyond(_)), "{found:?}");
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn samples_are_little_endian_integers_and_signed_ones_wrap() {
        let mut signed = layout(2, 1, 2, false);
        signed.signed = true;
        // -1 and 1 against 1 and -1 as 16-bit cells: the differences are 2, not 65534.
        let ours = [frame(vec![0xFF, 0xFF, 1, 0], signed)];
        let Found::Beyond(stats) = against(&ours, &[1, 0, 0xFF, 0xFF], &signed, &EXACT) else {
            panic!("differing samples");
        };
        assert_eq!(stats.max_abs, 2);
        let unsigned = layout(2, 1, 2, false);
        let ours = [frame(vec![0xFF, 0xFF, 1, 0], unsigned)];
        let Found::Beyond(stats) = against(&ours, &[1, 0, 0xFF, 0xFF], &unsigned, &EXACT) else {
            panic!("differing samples");
        };
        assert_eq!(stats.max_abs, 65534);
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn another_shape_or_length_is_no_comparison() {
        let mine = layout(4, 1, 1, false);
        let ours = [frame(vec![1, 2, 3, 4], mine)];
        let found = against(&ours, &[1, 2, 3, 4], &layout(2, 2, 1, false), &EXACT);
        assert!(matches!(found, Found::Layout(_)), "{found:?}");
        let found = against(&ours, &[1, 2, 3], &mine, &EXACT);
        assert!(matches!(found, Found::Layout(_)), "{found:?}");
        // One byte of padding after the last frame is the even length of a value.
        let found = against(&ours, &[1, 2, 3, 4, 0], &mine, &EXACT);
        assert!(matches!(found, Found::Within(_)), "{found:?}");
        let found = against(&ours, &[1, 2, 3, 4, 0, 0], &mine, &EXACT);
        assert!(matches!(found, Found::Layout(_)), "{found:?}");
    }

    fn recorded(outcome: PeerOutcome) -> PeerExpect {
        PeerExpect {
            outcome,
            why: "reason".to_owned(),
            nature: match outcome {
                PeerOutcome::Differs => Some(Nature::Samples),
                PeerOutcome::Refuses | PeerOutcome::Exact => None,
            },
            max_abs: (outcome == PeerOutcome::Differs).then_some(1),
        }
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn the_entry_must_say_what_a_peer_does_other_than_agree() {
        let exact = Found::Within(Stats::default());
        let beyond = Found::Beyond(Stats {
            samples: 1,
            max_abs: 1,
            sum_squares: 1,
        });
        let refused = Found::Refused("no".to_owned());
        let differs = recorded(PeerOutcome::Differs);
        let refuses = recorded(PeerOutcome::Refuses);

        assert!(judge(Peer::Gdcm, &exact, None, true).is_none());
        assert!(judge(Peer::Gdcm, &beyond, None, true).is_some_and(|text| text.contains("GDCM")));
        assert!(
            judge(Peer::Dcmtk, &refused, None, true).is_some_and(|text| text.contains("DCMTK"))
        );
        // Recorded, as it is.
        assert!(judge(Peer::Gdcm, &beyond, Some(&differs), true).is_none());
        assert!(judge(Peer::Gdcm, &refused, Some(&refuses), true).is_none());
        // Recorded as what it no longer is: a fix fails the run until the record goes.
        assert!(
            judge(Peer::Gdcm, &exact, Some(&refuses), true).is_some_and(|t| t.contains("remove"))
        );
        assert!(
            judge(Peer::Gdcm, &exact, Some(&differs), true).is_some_and(|t| t.contains("remove"))
        );
        assert!(judge(Peer::Gdcm, &refused, Some(&differs), true).is_some());
        assert!(judge(Peer::Gdcm, &beyond, Some(&refuses), true).is_some());

        // A recorded difference is that one: another nature, or a larger difference, fails.
        let bigger = Found::Beyond(Stats {
            samples: 1,
            max_abs: 2,
            sum_squares: 4,
        });
        assert!(
            judge(Peer::Gdcm, &bigger, Some(&differs), true).is_some_and(|t| t.contains("up to 2"))
        );
        assert!(judge(Peer::Gdcm, &beyond, Some(&differs), true).is_none());
        let layout = Found::Layout("other".to_owned());
        assert!(
            judge(Peer::Gdcm, &layout, Some(&differs), true)
                .is_some_and(|t| t.contains("another way"))
        );
        let mut recorded_layout = recorded(PeerOutcome::Differs);
        recorded_layout.nature = Some(Nature::Layout);
        recorded_layout.max_abs = None;
        assert!(judge(Peer::Gdcm, &layout, Some(&recorded_layout), true).is_none());
        assert!(judge(Peer::Gdcm, &beyond, Some(&recorded_layout), true).is_some());
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_match_is_recorded_for_a_lossy_syntax() {
        let same = Found::Within(Stats::default());
        let near = Found::Within(Stats {
            samples: 9,
            max_abs: 1,
            sum_squares: 1,
        });
        let beyond = Found::Beyond(Stats {
            samples: 1,
            max_abs: 9,
            sum_squares: 81,
        });
        let exact = recorded(PeerOutcome::Exact);
        let differs = recorded(PeerOutcome::Differs);
        let of = |found, recorded| judge(Peer::Dcmtk, found, recorded, false);
        // Each as it is recorded.
        assert!(of(&same, Some(&exact)).is_none());
        assert!(of(&near, None).is_none());
        // A match that is new, or is lost, by a little or by more.
        assert!(of(&same, None).is_some_and(|text| text.contains("outcome = \"exact\"")));
        assert!(of(&near, Some(&exact)).is_some_and(|text| text.contains("no longer exact")));
        assert!(of(&beyond, Some(&exact)).is_some());
        assert!(of(&same, Some(&differs)).is_some());
        assert!(of(&near, Some(&differs)).is_some_and(|text| text.contains("remove")));
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn the_librarys_own_failure_must_be_recorded_too() {
        let ours = DecodedExpect {
            dcmtk: None,
            gdcm: None,
            ours: Some(recorded(PeerOutcome::Refuses)),
            original: None,
        };
        assert!(judge_ours(Some("bad"), None).is_some());
        assert!(judge_ours(Some("bad"), Some(&ours)).is_none());
        assert!(judge_ours(None, Some(&ours)).is_some());
        assert!(judge_ours(None, None).is_none());
    }

    // Covers: REQ-CODEC-0005
    #[test]
    fn frames_are_held_against_an_original() {
        let mut set = image(2, 3);
        set.set_uid(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
            .expect("UI");
        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1")
            .expect("UI");
        let value = vec![1, 2, 3, 4, 5, 6];
        set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, value.clone()));
        let file = DicomFile::new(FileMeta::default(), set);
        let syntax = TransferSyntax::ExplicitVrLittleEndian;
        let bytes = write_file(&file, syntax, WriteOptions::new()).expect("written");
        let name = format!("corpus-harness-original-{}.dcm", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes.bytes).expect("a file");

        let mine = layout(6, 1, 1, false);
        let of = |ours: &[Frame]| same_as_original(ours, &path, &registry());
        assert_eq!(of(&[frame(value.clone(), mine)]), Ok(()));
        assert!(of(&[frame(vec![1, 2, 3, 4, 5, 7], mine)]).is_err());
        assert!(of(&[frame(value.clone(), layout(3, 2, 1, false))]).is_err());
        assert!(of(&[]).is_err());
        std::fs::remove_file(&path).expect("it is there");
        assert!(of(&[frame(value, mine)]).is_err());
    }

    #[test]
    fn reads_the_line_of_gdcm_decode() {
        let mine = layout(2, 3, 1, false);
        let ours = [frame(vec![1, 2, 3, 4, 5, 6], mine)];
        let planar = [1, 4, 2, 5, 3, 6];
        let found = gdcm_frames("planar=1 photometric=YBR_FULL", &planar, &ours, &EXACT);
        assert!(matches!(found, Found::Within(_)), "{found:?}");
        let found = gdcm_frames("planar=0 photometric=PALETTE COLOR", &planar, &ours, &EXACT);
        assert!(matches!(found, Found::Beyond(_)), "{found:?}");
        let found = gdcm_frames("", &planar, &ours, &EXACT);
        assert!(matches!(found, Found::Layout(_)), "{found:?}");
    }

    /// RLE Lossless as the library decodes it, but with the first sample of each frame wrong: the
    /// decoder a regression would give.
    #[derive(Debug)]
    struct Broken(RleLossless);

    impl Decoder for Broken {
        fn header(&self, codestream: &[u8]) -> Result<CodestreamHeader, CodecError> {
            self.0.header(codestream)
        }

        fn decode(
            &self,
            codestream: &[u8],
            request: &DecodeRequest<'_>,
        ) -> Result<Decoded, CodecError> {
            let decoded = self.0.decode(codestream, request)?;
            let mut data = decoded.data().to_vec();
            if let Some(first) = data.first_mut() {
                *first ^= 1;
            }
            Ok(Decoded::new(data, decoded.description().clone()))
        }
    }

    fn image(rows: u16, columns: u16) -> Dataset<'static> {
        let mut image = Dataset::new();
        image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1]).expect("US");
        image
            .set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("CS");
        image.set_u16s(tags::ROWS, &[rows]).expect("US");
        image.set_u16s(tags::COLUMNS, &[columns]).expect("US");
        image.set_u16s(tags::BITS_ALLOCATED, &[8]).expect("US");
        image.set_u16s(tags::BITS_STORED, &[8]).expect("US");
        image.set_u16s(tags::HIGH_BIT, &[7]).expect("US");
        image
            .set_u16s(tags::PIXEL_REPRESENTATION, &[0])
            .expect("US");
        image
    }

    fn decode_with(image: &Dataset<'_>, codecs: &CodecRegistry) -> Vec<Frame> {
        let frames = ImageFrames::of(image, uids::RLE_LOSSLESS, codecs).expect("frames");
        (0..frames.len())
            .map(|index| {
                let frame = frames.get(index).expect("decodes");
                let (layout, len) = Layout::of(frame.description()).expect("native size");
                Frame {
                    data: frame.into_data().into_owned(),
                    layout,
                    len,
                }
            })
            .collect()
    }

    // The acceptance of #687: a decoder that gets a sample wrong fails the comparison with a
    // reference's samples, which here are the ones the image was encoded from.
    // Covers: REQ-CODEC-0005
    #[test]
    fn a_broken_decoder_fails_the_comparison_and_the_real_one_passes() {
        let pixels: Vec<u8> = (0..3 * 40u32).map(|n| (n * 7 % 251) as u8).collect();
        let mut image = image(3, 40);
        let description = PixelDescription::of(&image).expect("describes");
        let encoded = CodecRegistry::new()
            .encode(uids::RLE_LOSSLESS, &pixels, &description)
            .expect("encodes");
        let data = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
        image.insert(DataElement::encapsulated_pixel_data(data));

        let layout = Layout::of(&description).expect("layout").0;
        let right = decode_with(&image, &registry());
        assert!(matches!(
            against(&right, &pixels, &layout, &EXACT),
            Found::Within(stats) if stats.exact()
        ));

        let broken = registry().with_decoder(uids::RLE_LOSSLESS, Broken(RleLossless::new()));
        let wrong = decode_with(&image, &broken);
        let Found::Beyond(stats) = against(&wrong, &pixels, &layout, &EXACT) else {
            panic!("a decoder that flips a bit of a sample must fail an exact comparison");
        };
        assert_eq!(stats.max_abs, 1);
        let found = Found::Beyond(stats);
        assert!(judge(Peer::Dcmtk, &found, None, true).is_some());
    }

    #[test]
    fn an_image_no_peer_was_asked_for_is_not_counted_as_compared() {
        let mut tally = Tally::default();
        tally.count(&Findings::default());
        assert_eq!(tally.vacuous().len(), 1);
        for findings in [
            Findings {
                gdcm: Some(Found::Within(Stats::default())),
                ..Findings::default()
            },
            Findings {
                original: Some(Ok(())),
                ..Findings::default()
            },
            Findings {
                ours: Some("why".to_owned()),
                ..Findings::default()
            },
        ] {
            tally.count(&findings);
        }
        assert_eq!(tally.images.values().sum::<usize>(), 3);
        let counts = (tally.gdcm.exact, tally.original, tally.ours_refused);
        assert_eq!(counts, (1, 1, 1));
        assert!(tally.vacuous().is_empty());
    }

    #[test]
    fn every_syntax_of_the_table_has_a_decoder_in_the_registry() {
        let codecs = registry();
        for syntax in SYNTAXES {
            assert!(pixels::has_decoder(&codecs, syntax.uid), "{}", syntax.uid);
        }
    }
}
