//! What DCMTK, GDCM and pydicom make of the images the library transcodes (REQ-CODEC-0011; ADR 0008
//! decision 6, #700). `transcode_image` hands them each result, when the run has the peers
//! (`--interop`).
//!
//! The result is written to a file, each peer decodes it to native samples, and what it decodes is
//! compared, as the numbers the samples are (the bits of a cell that are not the sample do not count,
//! PS3.5 §8.1.1: DCMTK leaves them as the codestream has them, GDCM fills them with the sign), with
//! - for a lossless transfer syntax, the samples of the source image: the tolerance of the manifest is
//!   (0, 0), and the library's own decoder was checked to give them back (`transcode_image`);
//! - for a lossy one, what the library decodes from the result, within `[decoded_tolerance.<keyword>]`
//!   of the manifest, which is what `pixel_parity` allows the decoders of a transfer syntax to differ by:
//!   T.81 leaves the rounding of the inverse transform and the interpolation of subsampled chrominance
//!   to the decoder, and the library's Baseline color is `YBR_FULL_422` (#690, `corpus/README.md`).
//!
//! Which peer decodes which transfer syntax is one table, [`pixel_parity::SYNTAXES`]. A pair it says
//! is not decoded is listed in the run's summary, as is each image that a peer refuses for a reason
//! that is its own limit ([`limit`]); neither fails the run. A peer that refuses any other image
//! does, and so does a difference beyond the tolerance, as does a run in which a pair that the table
//! says is decoded compared no image ([`Readings::vacuous`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use dcmkit::codecs::{FrameSamples, PixelDescription, PlanarConfiguration};
use dcmkit::dictionary::tags;
use dcmkit::parser::read_file;

use crate::interop;
use crate::manifest::Tolerance;
use crate::pixel_parity::{self, Dcmtk, DcmtkTool, Found, Gdcm, Stats, Syntax};

/// A toolkit that decodes what the library encodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reader {
    /// DCMTK's `dcmdrle`, `dcmdjpeg` and `dcmdjpls`.
    Dcmtk,
    /// GDCM, with `gdcm_decode.py`.
    Gdcm,
    /// pydicom, with `pydicom_decode.py`.
    Pydicom,
}

impl Reader {
    /// All of them, in the order of the reports.
    pub const ALL: [Self; 3] = [Self::Dcmtk, Self::Gdcm, Self::Pydicom];

    /// As the reports spell it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dcmtk => "DCMTK",
            Self::Gdcm => "GDCM",
            Self::Pydicom => "pydicom",
        }
    }

    /// Whether the table says that `self` decodes the transfer syntax of `syntax`.
    pub fn decodes(self, syntax: &Syntax) -> bool {
        match self {
            Self::Dcmtk => syntax.dcmtk.is_some(),
            Self::Gdcm => syntax.gdcm,
            Self::Pydicom => syntax.pydicom,
        }
    }
}

/// The row of [`pixel_parity::SYNTAXES`] for the transfer syntax `uid`.
pub fn syntax(uid: &str) -> Option<&'static Syntax> {
    pixel_parity::SYNTAXES
        .iter()
        .find(|syntax| syntax.uid == uid)
}

/// pydicom's decoder.
pub struct Pydicom {
    python: String,
    script: PathBuf,
    work: PathBuf,
}

/// The programs that decode the results, each if it is there, or what is missing.
pub struct Peers {
    dcmtk: Result<Dcmtk, String>,
    gdcm: Result<Gdcm, String>,
    pydicom: Result<Pydicom, String>,
    /// `[decoded_tolerance]` of the manifest.
    tolerances: BTreeMap<String, Tolerance>,
    /// Where the results, and what the peers decode of them, are written, each removed once read.
    work: PathBuf,
}

impl Peers {
    /// The peers for the transfer syntaxes `uids`: DCMTK's programs for them beside `dcmdump`, a
    /// Python that imports `gdcm`, and one that imports `pydicom`.
    pub fn find(
        tools: &interop::Tools,
        root: &Path,
        uids: &[&str],
        tolerances: &BTreeMap<String, Tolerance>,
    ) -> Self {
        let work = interop::absolute(&root.join("target").join("corpus-transcoded"));
        let programs: Vec<&DcmtkTool> = uids
            .iter()
            .filter_map(|uid| syntax(uid)?.dcmtk.as_ref())
            .collect();
        Self {
            dcmtk: Dcmtk::find(tools, programs, &work),
            gdcm: Gdcm::find(tools, root, &work),
            pydicom: Pydicom::find(tools, root, &work),
            tolerances: tolerances.clone(),
            work,
        }
    }

    /// What is missing, a text for each peer.
    pub fn missing(&self) -> Vec<&str> {
        let missing = [
            self.dcmtk.as_ref().err(),
            self.gdcm.as_ref().err(),
            self.pydicom.as_ref().err(),
        ];
        missing.into_iter().flatten().map(String::as_str).collect()
    }

    /// The peers that are there.
    pub fn present(&self) -> BTreeSet<Reader> {
        let present = [
            (Reader::Dcmtk, self.dcmtk.is_ok()),
            (Reader::Gdcm, self.gdcm.is_ok()),
            (Reader::Pydicom, self.pydicom.is_ok()),
        ];
        present
            .into_iter()
            .filter_map(|(reader, there)| there.then_some(reader))
            .collect()
    }
}

impl Pydicom {
    /// The Python of `tools`, if it imports `pydicom`.
    fn find(tools: &interop::Tools, root: &Path, work: &Path) -> Result<Self, String> {
        let python = tools
            .python
            .as_ref()
            .map_err(|why| format!("pydicom needs a Python: {why}"))?;
        let imports = std::process::Command::new(python)
            .args(["-I", "-c", "import pydicom"])
            .output()
            .is_ok_and(|output| output.status.success());
        if !imports {
            return Err(format!(
                "{python} does not import pydicom (pip install --require-hashes --only-binary :all: -r \
                 corpus/interop-requirements.txt)"
            ));
        }
        Ok(Self {
            python: python.clone(),
            script: interop::absolute(
                &root
                    .join("corpus")
                    .join("harness")
                    .join("pydicom_decode.py"),
            ),
            work: work.to_path_buf(),
        })
    }
}

/// What a result is, to be compared: the file, and what the peers must find in it.
pub struct Output<'a> {
    /// The transfer syntax of the result.
    pub uid: &'a str,
    /// A name for the files of the peers, different for each result of the run.
    pub stem: &'a str,
    /// The file.
    pub bytes: &'a [u8],
    /// How each frame of the result is described, as the library decodes it.
    pub descriptions: &'a [PixelDescription],
    /// The samples of each frame that the peers must give: color by pixel.
    pub expected: &'a [&'a [i64]],
}

/// What each peer decodes of `result`, which of them the table says decode its transfer syntax and
/// `readers` has: in parallel, each in a process of its own.
pub fn read(
    peers: &Peers,
    result: &Output<'_>,
    readers: &BTreeSet<Reader>,
) -> Vec<(Reader, Found)> {
    let Some(row) = syntax(result.uid) else {
        return Vec::new();
    };
    let Some(tolerance) = row
        .keyword()
        .and_then(|keyword| peers.tolerances.get(keyword))
    else {
        let why = format!("the manifest states no tolerance for {}", result.uid);
        return vec![(Reader::Dcmtk, Found::Layout(why))];
    };
    if let Err(error) = std::fs::create_dir_all(&peers.work) {
        let why = format!("{}: {error}", peers.work.display());
        return vec![(Reader::Dcmtk, Found::Layout(why))];
    }
    let path = peers.work.join(format!("{}.dcm", result.stem));
    if let Err(error) = std::fs::write(&path, result.bytes) {
        let why = format!("{}: {error}", path.display());
        return vec![(Reader::Dcmtk, Found::Layout(why))];
    }
    let path = &path;
    let wanted: Vec<Reader> = Reader::ALL
        .into_iter()
        .filter(|reader| readers.contains(reader) && reader.decodes(row))
        .collect();
    let found: Vec<(Reader, Found)> = std::thread::scope(|scope| {
        let handles: Vec<_> = wanted
            .iter()
            .map(|reader| {
                let reader = *reader;
                scope.spawn(move || (reader, one(peers, row, reader, path, result, tolerance)))
            })
            .collect();
        handles
            .into_iter()
            .zip(&wanted)
            .map(|(handle, reader)| {
                handle.join().unwrap_or_else(|_| {
                    let why = "the comparison panicked".to_owned();
                    (*reader, Found::Layout(why))
                })
            })
            .collect()
    });
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        let why = format!("{}: {error}", path.display());
        return vec![(Reader::Dcmtk, Found::Layout(why))];
    }
    found
}

/// What `reader` decodes of the file at `path`, against what `result` expects.
fn one(
    peers: &Peers,
    row: &Syntax,
    reader: Reader,
    path: &Path,
    result: &Output<'_>,
    tolerance: &Tolerance,
) -> Found {
    let stem = result.stem;
    let numbers = match reader {
        Reader::Dcmtk => {
            let (Ok(dcmtk), Some(tool)) = (&peers.dcmtk, row.dcmtk_of_ours()) else {
                return Found::Layout("DCMTK is not there".to_owned());
            };
            pixel_parity::dcmtk_output(dcmtk, tool, path, stem)
                .and_then(|bytes| from_dcmtk(&bytes, result.expected.len()))
        }
        Reader::Gdcm => {
            let Ok(gdcm) = &peers.gdcm else {
                return Found::Layout("GDCM is not there".to_owned());
            };
            pixel_parity::gdcm_output(gdcm, path, stem)
                .and_then(|(line, bytes)| from_script(&line, &bytes, result.descriptions))
        }
        Reader::Pydicom => {
            let Ok(pydicom) = &peers.pydicom else {
                return Found::Layout("pydicom is not there".to_owned());
            };
            let name = format!("{stem}-pydicom.raw");
            pixel_parity::run_script(&pydicom.python, &pydicom.script, &pydicom.work, path, &name)
                .and_then(|(line, bytes)| from_script(&line, &bytes, result.descriptions))
        }
    };
    match numbers {
        Ok(theirs) => compare(result.expected, &theirs, tolerance),
        Err(found) => found,
    }
}

/// The numbers of the samples, a frame after the other, of `bytes`, cut into frames as
/// `descriptions` say, color by pixel.
fn split(bytes: &[u8], descriptions: &[&PixelDescription]) -> Result<Vec<Vec<i64>>, Found> {
    let mut rest = bytes;
    let mut frames = Vec::with_capacity(descriptions.len());
    for description in descriptions {
        let len = description
            .frame_len()
            .ok()
            .and_then(|len| usize::try_from(len).ok())
            .ok_or_else(|| Found::Layout("its frames have no native size".to_owned()))?;
        let Some((frame, after)) = rest.split_at_checked(len) else {
            let why = format!(
                "it decoded {} bytes, and {} frames of {len} bytes were expected",
                bytes.len(),
                descriptions.len()
            );
            return Err(Found::Layout(why));
        };
        rest = after;
        let samples = FrameSamples::of(frame, description)
            .and_then(|samples| samples.to_vec::<i64>(PlanarConfiguration::ColorByPixel))
            .map_err(|error| Found::Layout(format!("its samples cannot be read: {error}")))?;
        frames.push(samples);
    }
    // A byte of padding may follow the last.
    if rest.len() > 1 {
        let why = format!("it decoded {} bytes more than the frames have", rest.len());
        return Err(Found::Layout(why));
    }
    Ok(frames)
}

/// The samples of the Explicit VR Little Endian file `bytes` that DCMTK wrote, which holds `frames`
/// frames as its own attributes say.
fn from_dcmtk(bytes: &[u8], frames: usize) -> Result<Vec<Vec<i64>>, Found> {
    let layout = |why: String| Found::Layout(why);
    let file =
        read_file(bytes).map_err(|error| layout(format!("its output does not read: {error}")))?;
    let theirs = PixelDescription::of(&file.dataset)
        .map_err(|error| layout(format!("its output has no description: {error}")))?;
    let value = file
        .dataset
        .get(tags::PIXEL_DATA)
        .and_then(|element| element.value_bytes())
        .ok_or_else(|| layout("its output has no native Pixel Data".to_owned()))?;
    split(value, &vec![&theirs; frames])
}

/// The samples of the `bytes` that a script wrote, whose line says the Planar Configuration they have,
/// in the cells of `descriptions`, those of the frames the library decodes.
fn from_script(
    line: &str,
    bytes: &[u8],
    descriptions: &[PixelDescription],
) -> Result<Vec<Vec<i64>>, Found> {
    let planar = line
        .split_whitespace()
        .find_map(|word| word.strip_prefix("planar="))
        .ok_or_else(|| Found::Layout(format!("the script said {line:?}, with no planar=")))?;
    let order = if planar == "1" {
        PlanarConfiguration::ColorByPlane
    } else {
        PlanarConfiguration::ColorByPixel
    };
    let mut theirs = Vec::with_capacity(descriptions.len());
    for description in descriptions {
        // One sample per pixel has no order to speak of.
        let described = if description.samples_per_pixel() == 1 {
            description.clone()
        } else {
            description
                .clone()
                .with_samples(
                    description.samples_per_pixel(),
                    description.photometric_interpretation().clone(),
                    Some(order),
                )
                .map_err(|error| Found::Layout(error.to_string()))?
        };
        theirs.push(described);
    }
    split(bytes, &theirs.iter().collect::<Vec<_>>())
}

/// Compares the samples `theirs` with those the result is expected to have, frame by frame.
pub fn compare(expected: &[&[i64]], theirs: &[Vec<i64>], tolerance: &Tolerance) -> Found {
    if expected.len() != theirs.len() {
        let why = format!(
            "it decoded {} frames, and the result has {}",
            theirs.len(),
            expected.len()
        );
        return Found::Layout(why);
    }
    let mut stats = Stats::default();
    for (index, (ours, theirs)) in expected.iter().zip(theirs).enumerate() {
        if ours.len() != theirs.len() {
            let why = format!(
                "frame {index} has {} samples, and the result's {}",
                theirs.len(),
                ours.len()
            );
            return Found::Layout(why);
        }
        stats.add_numbers(ours, theirs);
    }
    Found::of(stats, tolerance)
}

/// Why `reader` cannot decode, or decodes otherwise, a result of `uid` that the library encodes as the
/// standard has it, if that is a limit of the reader, with the frame as the library describes it. Each
/// is one that the manifest records of a file of the corpus too (`[decoded."<id>"]`, `pixel_parity`), or
/// that DCMTK's own encoder's output has as well: such an image is listed with the reason, and does not
/// fail the run. A limit is stated by what the frame is, never by the file it comes from.
pub fn limit(
    reader: Reader,
    uid: &str,
    found: &Found,
    description: &PixelDescription,
) -> Option<&'static str> {
    use dcmkit::codecs::PhotometricInterpretation::Other;
    use dcmkit::dictionary::uids;
    let rle = uid == uids::RLE_LOSSLESS;
    let refused = |text: &str| matches!(found, Found::Refused(why) if why.contains(text));
    let color = description.samples_per_pixel() > 1;
    let (is_refused, differs) = (
        matches!(found, Found::Refused(_)),
        matches!(found, Found::Beyond(_)),
    );
    let one_bit = rle && is_refused && description.bits_allocated() == 1;
    match reader {
        // PS3.5 Annex G has frames of 1 bit in grayscale (Table 8.2.2-1), which these do not decode.
        Reader::Dcmtk if one_bit => {
            Some("dcmdrle decodes only a Bits Allocated that is a multiple of 8")
        }
        Reader::Gdcm if one_bit => {
            Some("GDCM 3.2.6 aborts on RLE of 1-bit cells (gdcmRLECodec.cxx asserts 8, 16 or 32)")
        }
        Reader::Pydicom if one_bit => Some("pydicom cannot decode RLE with 1 bit allocated"),
        // PS3.5 Table 8.2.4-1 has cells of 1 bit too. On the library's own such images GDCM says this, and only
        // this text is the limit. The corpus's two such images, which the library did not write
        // (pydicom-data/liver_j2k.dcm and pydicom-data/liver_nonbyte_aligned_j2k.dcm), make it abort with
        // no message (SIGABRT, CI run 53188419066); the manifest records that, and its cause is not known
        // to be this check.
        Reader::Gdcm
            if uid == uids::JPEG2000_LOSSLESS
                && refused("GetBitsAllocated() == PF.GetBitsStored()")
                && description.bits_allocated() == 1 =>
        {
            Some(
                "GDCM 3.2.6 fails on JPEG 2000 of 1-bit cells, by its check of Bits Allocated and Bits Stored",
            )
        }
        // T.87 §4.3.2 has precisions from 2 bits on, and the presets are stated in the codestream; of 6
        // and 7 bits it decodes such an image.
        Reader::Dcmtk
            if uid == uids::JPEGLS_LOSSLESS
                && refused("unsupported compression parameters")
                && description.bits_stored() < 6 =>
        {
            Some("DCMTK 3.7.0 does not support JPEG-LS of fewer than 6 bits a sample")
        }
        // The manifest records the same of the corpus's own RLE images (pydicom/SC_rgb_rle_16bit.dcm).
        Reader::Gdcm
            if rle && differs && color && matches!(description.bits_allocated(), 16 | 32) =>
        {
            Some(
                "GDCM 3.2.6 puts the bytes of a color RLE image of 16 or 32 bits in the wrong places",
            )
        }
        // It aborts on such an image in any transfer syntax, on the native one too, and reads the same
        // once Bits Stored says 8.
        Reader::Gdcm
            if is_refused && description.bits_allocated() == 8 && description.bits_stored() < 8 =>
        {
            Some("GDCM 3.2.6 aborts on fewer than 8 bits stored in cells of 8")
        }
        // DCMTK's dcmcrle writes the same segments of the 3 by 3 RGB image, which it refuses as well.
        Reader::Gdcm
            if rle
                && refused("cannot change the transfer syntax")
                && description.frame_len().is_ok_and(|len| len % 2 == 1) =>
        {
            Some("GDCM 3.2.6 cannot decode RLE of a frame of an odd number of bytes")
        }
        Reader::Pydicom
            if refused("Photometric Interpretation")
                && matches!(description.photometric_interpretation(), Other(_)) =>
        {
            Some("pydicom refuses a Photometric Interpretation that is not a defined term")
        }
        _ => None,
    }
}

/// What a peer made of the images of one transfer syntax, in one run or file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Compared {
    /// The images compared.
    pub images: usize,
    /// Their frames.
    pub frames: usize,
    /// The images whose samples are those expected.
    pub exact: usize,
    /// The images within the tolerance that were not exact.
    pub within: usize,
    /// The largest difference of a sample from the expected.
    pub max_abs: u64,
    /// The largest mean squared error of an image.
    pub mse: f64,
    /// The images the peer cannot decode, by why: its limit, or what it says.
    pub unsupported: BTreeMap<String, usize>,
}

impl Compared {
    /// Counts the comparison `found` of an image of `frames` frames, which `peer` could decode.
    /// Whether it is counted as a decoded image: `false` for what is a failure of the run.
    fn count(&mut self, found: &Found, frames: usize) -> bool {
        let stats = match found {
            Found::Within(stats) => stats,
            _ => return false,
        };
        self.images += 1;
        self.frames += frames;
        if stats.exact() {
            self.exact += 1;
        } else {
            self.within += 1;
        }
        self.max_abs = self.max_abs.max(stats.max_abs);
        self.mse = self.mse.max(stats.mse());
        true
    }

    /// Adds another's counts.
    pub fn join(&mut self, other: &Self) {
        self.images += other.images;
        self.frames += other.frames;
        self.exact += other.exact;
        self.within += other.within;
        self.max_abs = self.max_abs.max(other.max_abs);
        self.mse = self.mse.max(other.mse);
        for (why, count) in &other.unsupported {
            *self.unsupported.entry(why.clone()).or_default() += count;
        }
    }

    /// For the summary and `--report`.
    pub fn describe(&self) -> String {
        let unsupported: usize = self.unsupported.values().sum();
        let mut text = format!(
            "{} image(s), {} frame(s): {} exact, {} within the tolerance (largest difference {}, mean \
             squared error {:.4})",
            self.images, self.frames, self.exact, self.within, self.max_abs, self.mse
        );
        if unsupported > 0 {
            let whys: Vec<String> = self
                .unsupported
                .iter()
                .map(|(why, count)| format!("{count} {why}"))
                .collect();
            text.push_str(&format!("; unsupported: {}", whys.join(", ")));
        }
        text
    }
}

/// What the peers made of the images of a run, or of a file: for each transfer syntax (by its index in
/// `transcode_image`'s targets) and peer.
#[derive(Debug, Clone, Default)]
pub struct Readings {
    compared: BTreeMap<(usize, Reader), Compared>,
    /// The peers that were asked, whatever they said.
    asked: BTreeSet<Reader>,
}

impl Readings {
    /// Notes that the peers `readers` are there.
    pub fn ask(&mut self, readers: &BTreeSet<Reader>) {
        self.asked.extend(readers);
    }

    /// Counts what `found` says of an image that was read for the target `target`, of `frames`
    /// frames, one of which is described as `description`. Returns the problem, if the peer's answer is
    /// one.
    pub fn record(
        &mut self,
        target: usize,
        reader: Reader,
        found: &Found,
        (frames, description): (usize, &PixelDescription),
    ) -> Option<String> {
        let (name, uid) = crate::transcode_image::target(target).unwrap_or_default();
        let compared = self.compared.entry((target, reader)).or_default();
        if compared.count(found, frames) {
            return None;
        }
        if let Some(limit) = limit(reader, uid, found, description) {
            *compared.unsupported.entry(limit.to_owned()).or_default() += 1;
            return None;
        }
        Some(format!(
            "transcoded to {name}: {} {}",
            reader.name(),
            found.describe()
        ))
    }

    /// Adds those of another file.
    pub fn count(&mut self, other: &Self) {
        for (key, compared) in &other.compared {
            self.compared.entry(*key).or_default().join(compared);
        }
        self.asked.extend(&other.asked);
    }

    /// What was compared for `target`, as lines for the summary: one for each peer that was asked.
    pub fn lines(&self, target: usize) -> Vec<String> {
        let row = crate::transcode_image::target(target).and_then(|(_, uid)| syntax(uid));
        Reader::ALL
            .into_iter()
            .filter(|reader| self.asked.contains(reader))
            .filter_map(|reader| {
                let decodes = row.is_some_and(|row| reader.decodes(row));
                if !decodes {
                    return Some(format!("{}: no decoder, not compared", reader.name()));
                }
                let compared = self.compared.get(&(target, reader))?;
                Some(format!("{}: {}", reader.name(), compared.describe()))
            })
            .collect()
    }

    /// What a run over the whole corpus did not meet, so that it compared nothing of it: a transfer
    /// syntax that a peer that was asked decodes, by the table, and of which it decoded no image.
    pub fn vacuous(&self, targets: &[(&str, &str)]) -> Vec<String> {
        let mut missing = Vec::new();
        for (index, (name, uid)) in targets.iter().enumerate() {
            let Some(row) = syntax(uid) else {
                missing.push(format!(
                    "pixel_parity::SYNTAXES has no row for {name}: add the peers that decode it"
                ));
                continue;
            };
            for reader in &self.asked {
                let images = self.compared.get(&(index, *reader)).map_or(0, |c| c.images);
                if reader.decodes(row) && images == 0 {
                    missing.push(format!(
                        "no image transcoded to {name} was decoded by {}",
                        reader.name()
                    ));
                }
            }
        }
        missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXACT: Tolerance = Tolerance {
        max_abs: 0,
        mse: 0.0,
    };

    fn description() -> PixelDescription {
        let mut image = dcmkit::object::Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::ROWS, 2),
            (tags::COLUMNS, 2),
            (tags::BITS_ALLOCATED, 16),
            (tags::BITS_STORED, 12),
            (tags::HIGH_BIT, 11),
            (tags::PIXEL_REPRESENTATION, 1),
        ] {
            image.set_u16s(tag, &[value]).expect("US");
        }
        image
            .set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("CS");
        PixelDescription::of(&image).expect("describes")
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn a_wrong_sample_is_found_and_a_difference_within_the_tolerance_is_not() {
        let expected: Vec<i64> = vec![1, -2, 3, 4];
        let same = vec![vec![1, -2, 3, 4]];
        let wrong = vec![vec![1, -2, 3, 5]];
        assert!(matches!(
            compare(&[&expected], &same, &EXACT),
            Found::Within(stats) if stats.exact()
        ));
        assert!(matches!(
            compare(&[&expected], &wrong, &EXACT),
            Found::Beyond(stats) if stats.max_abs == 1
        ));
        let tolerance = Tolerance {
            max_abs: 1,
            mse: 0.5,
        };
        assert!(matches!(
            compare(&[&expected], &wrong, &tolerance),
            Found::Within(stats) if !stats.exact()
        ));
        // Another number of frames or samples is not a difference of samples.
        assert!(matches!(
            compare(&[&expected], &[], &EXACT),
            Found::Layout(_)
        ));
        assert!(matches!(
            compare(&[&expected], &[vec![1, -2, 3]], &EXACT),
            Found::Layout(_)
        ));
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn the_bits_of_a_cell_that_are_not_the_sample_are_not_compared() {
        // Signed, 12 bits stored in cells of 16: -2 is 0xFFE with the sign above it filled, as GDCM
        // has it, or not, as DCMTK has it.
        let description = description();
        let filled: Vec<u8> = [-2_i16, 5, 2047, -2048]
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let masked: Vec<u8> = [0x0FFE_u16, 5, 2047, 0x0800]
            .iter()
            .flat_map(|cell| cell.to_le_bytes())
            .collect();
        let line = "planar=0 photometric=MONOCHROME2";
        let one = [description.clone()];
        let a = from_script(line, &filled, &one).expect("reads");
        let b = from_script(line, &masked, &one).expect("reads");
        assert_eq!(a, b);
        assert_eq!(a, vec![vec![-2, 5, 2047, -2048]]);
        // One more byte is padding; two are not.
        let mut padded = filled.clone();
        padded.push(0);
        assert!(from_script(line, &padded, &one).is_ok());
        padded.push(0);
        assert!(matches!(
            from_script(line, &padded, &one),
            Err(Found::Layout(_))
        ));
        assert!(matches!(
            from_script(line, &filled[..7], &one),
            Err(Found::Layout(_))
        ));
        assert!(from_script("photometric=RGB", &filled, &one).is_err());
    }

    /// The index of the target `uid` in the targets.
    fn index_of(uid: &str) -> usize {
        let targets = crate::transcode_image::TARGETS;
        targets
            .iter()
            .position(|(_, target)| *target == uid)
            .expect("a target")
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn a_pair_without_a_decoder_is_listed_and_a_refusal_is_a_problem() {
        use dcmkit::dictionary::uids;
        let (rle, native) = (
            index_of(uids::RLE_LOSSLESS),
            index_of(uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN),
        );
        let mut readings = Readings::default();
        readings.ask(&Reader::ALL.into_iter().collect());
        let description = description();
        let refused = Found::Refused("it cannot".to_owned());
        let problem = readings.record(rle, Reader::Dcmtk, &refused, (1, &description));
        assert!(problem.is_some_and(|text| text.contains("DCMTK refuses (it cannot)")));
        let exact = Found::Within(Stats::default());
        let problem = readings.record(rle, Reader::Gdcm, &exact, (3, &description));
        assert_eq!(problem, None);
        let lines = readings.lines(rle);
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("GDCM: 1 image(s), 3 frame(s): 1 exact"))
        );
        // No peer decodes Encapsulated Uncompressed: all three are listed, none failed.
        let lines = readings.lines(native);
        for reader in Reader::ALL {
            let line = format!("{}: no decoder, not compared", reader.name());
            assert!(lines.contains(&line), "{lines:?}");
        }
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn a_limit_of_a_peer_is_listed_by_what_the_frame_is_and_nothing_else_is() {
        use dcmkit::dictionary::uids;
        let description = description();
        let refused = |why: &str| Found::Refused(why.to_owned());
        let rle = uids::RLE_LOSSLESS;
        // The same refusal of an image that is not of a kind a peer is known to fail on is a problem.
        let found = refused("cannot change the transfer syntax");
        assert_eq!(limit(Reader::Gdcm, rle, &found, &description), None);
        assert_eq!(
            limit(Reader::Gdcm, uids::JPEG_LOSSLESS, &found, &description),
            None
        );
        // A frame of an odd number of bytes (3 by 3 samples of 8 bits) is.
        let mut odd = dcmkit::object::Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::ROWS, 3),
            (tags::COLUMNS, 3),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            odd.set_u16s(tag, &[value]).expect("US");
        }
        odd.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("CS");
        let odd = PixelDescription::of(&odd).expect("describes");
        assert!(limit(Reader::Gdcm, rle, &found, &odd).is_some());
        assert_eq!(limit(Reader::Dcmtk, rle, &found, &odd), None);
        // A 1-bit frame is a limit only as a refusal, and 16-bit color only as a difference of samples.
        let mut one = dcmkit::object::Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::ROWS, 2),
            (tags::COLUMNS, 8),
            (tags::BITS_ALLOCATED, 1),
            (tags::BITS_STORED, 1),
            (tags::HIGH_BIT, 0),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            one.set_u16s(tag, &[value]).expect("US");
        }
        one.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("CS");
        let one = PixelDescription::of(&one).expect("describes");
        assert!(limit(Reader::Dcmtk, rle, &refused("x"), &one).is_some());
        let layout = Found::Layout("x".to_owned());
        assert_eq!(limit(Reader::Dcmtk, rle, &layout, &one), None);
        assert_eq!(
            limit(Reader::Gdcm, rle, &Found::Beyond(Stats::default()), &one),
            None
        );
        // In JPEG 2000 they are one by what GDCM says of them, and by nothing else.
        let said = "An invalid logic behavior occurredPF.GetBitsAllocated() == PF.GetBitsStored()";
        let j2k = uids::JPEG2000_LOSSLESS;
        let of = |uid, found: &Found, image| limit(Reader::Gdcm, uid, found, image);
        assert!(of(j2k, &refused(said), &one).is_some());
        assert_eq!(of(j2k, &refused("x"), &one), None);
        assert_eq!(of(j2k, &refused(said), &odd), None, "cells of 8 bits");
        assert_eq!(of(uids::JPEG2000, &refused(said), &one), None);
        assert_eq!(of(uids::JPEG_LOSSLESS, &refused(said), &one), None);
        assert_eq!(of(j2k, &Found::Layout(said.to_owned()), &one), None);
        assert_eq!(of(j2k, &Found::Beyond(Stats::default()), &one), None);
        assert_eq!(limit(Reader::Dcmtk, j2k, &refused(said), &one), None);
        // Fewer than 8 bits in a cell of 8 are a limit in any transfer syntax.
        for stored in [7, 8] {
            let mut set = dcmkit::object::Dataset::new();
            for (tag, value) in [
                (tags::SAMPLES_PER_PIXEL, 1),
                (tags::ROWS, 2),
                (tags::COLUMNS, 8),
                (tags::BITS_ALLOCATED, 8),
                (tags::BITS_STORED, stored),
                (tags::HIGH_BIT, stored - 1),
                (tags::PIXEL_REPRESENTATION, 0),
            ] {
                set.set_u16s(tag, &[value]).expect("US");
            }
            set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
                .expect("CS");
            let few = PixelDescription::of(&set).expect("describes");
            let limited = limit(Reader::Gdcm, uids::JPEG_LOSSLESS, &refused("x"), &few);
            assert_eq!(limited.is_some(), stored < 8);
            assert_eq!(limit(Reader::Gdcm, rle, &layout, &few), None);
        }
        // Fewer than 6 bits are one in JPEG-LS, by what dcmdjpls says of them.
        for stored in 2..=8 {
            let few = description
                .clone()
                .with_cell(8, stored, stored - 1, dcmkit::codecs::SampleType::Unsigned)
                .expect("describes");
            let said =
                "F: Codec received unsupported compression parameters: decompressing file: x";
            let of = |uid, said| limit(Reader::Dcmtk, uid, &refused(said), &few);
            assert_eq!(of(uids::JPEGLS_LOSSLESS, said).is_some(), stored < 6);
            assert_eq!(of(uids::JPEGLS_LOSSLESS, "x"), None);
            assert_eq!(of(uids::JPEG_LOSSLESS, said), None);
        }
        // A difference is not a refusal: this one is not listed.
        let differs = Found::Beyond(Stats::default());
        assert_eq!(limit(Reader::Dcmtk, rle, &differs, &description), None);
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn a_pair_that_compared_nothing_is_vacuous() {
        let targets = crate::transcode_image::TARGETS;
        let mut readings = Readings::default();
        // No peer was asked: nothing is demanded.
        assert!(readings.vacuous(&targets).is_empty());
        readings.ask(&[Reader::Gdcm].into_iter().collect());
        // GDCM decodes all of them but the one that no peer decodes.
        let decoded: Vec<usize> = (0..targets.len())
            .filter(|index| syntax(targets[*index].1).is_some_and(|row| Reader::Gdcm.decodes(row)))
            .collect();
        assert!(!decoded.is_empty() && decoded.len() < targets.len());
        let missing = readings.vacuous(&targets);
        assert_eq!(missing.len(), decoded.len(), "{missing:?}");
        let exact = Found::Within(Stats::default());
        let description = description();
        for index in decoded {
            let problem = readings.record(index, Reader::Gdcm, &exact, (1, &description));
            assert_eq!(problem, None);
        }
        assert_eq!(readings.vacuous(&targets), Vec::<String>::new());
    }
}
