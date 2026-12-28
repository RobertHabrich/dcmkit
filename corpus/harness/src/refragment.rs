//! Frames of several fragments without an offset table, which the library tells apart by where the
//! codestreams start (REQ-CODEC-0004, PS3.5 Annex A.4; #685).
//!
//! No file of the public corpus has this layout with more than one frame, so the check makes it: of
//! each multi-frame image in a transfer syntax of [`SYNTAXES`] whose frames are known, by an offset
//! table or as one fragment each (whatever a table that is refused says), every frame is cut into
//! several fragments, the Basic Offset Table is emptied, and an Extended Offset Table removed.
//! [`ImageFrames`] must then give the compressed frames of the original, from memory and from the
//! image written to a file and read with its fragments left unread. There are two cuts ([`Cut`]): an even one, and one with fragments of 2
//! bytes and frames of different numbers of fragments. With one more in Number of Frames, the
//! result must be the error that says how many starts there are.
//!
//! Under `--interop` a peer reads the even cut ([`Peer`]): DCMTK's decoder must give the pixels it
//! gives for the original, and where DCMTK has none, pydicom must find the original's frames. A
//! decoder that refuses the original is a problem as well, as it then says nothing of the cut. A run
//! over the whole corpus needs an image from each of the three. The awkward cut is not for them:
//! `dcmdjpeg` and `dcmdjpls` refuse some images with fragments of a few bytes, and pydicom goes by the
//! end marker, which such a cut splits or isolates.

use std::collections::BTreeMap;
use std::io::{Cursor, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;

use dcmkit::codecs::{CodecRegistry, ImageFrameError, ImageFrames, PixelDescription};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{
    DataElement, Dataset, DicomFile, EncapsulatedPixelData, FrameError, FrameLayout, Value,
};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_from, write_file};

use crate::manifest::Entry;
use crate::{check, fetch, interop};

/// Values longer than this are left unread, fragments always.
const DEFER_ABOVE: u32 = 64;

/// What the peer for a transfer syntax is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Peer {
    /// This DCMTK program, with these arguments before the file names, which decodes the file.
    Dcmtk(&'static str, &'static [&'static str]),
    /// `pydicom_frames.py`, which finds the compressed frames.
    Pydicom,
}

impl Peer {
    /// As the reports name it.
    fn name(self) -> &'static str {
        match self {
            Peer::Dcmtk(program, _) => program,
            Peer::Pydicom => "pydicom",
        }
    }
}

/// Without a conversion of colour, so that the pixels are those of the codestream.
const DCMDJPEG: Peer = Peer::Dcmtk("dcmdjpeg", &["+cn"]);
const DCMDJPLS: Peer = Peer::Dcmtk("dcmdjpls", &[]);

/// The transfer syntaxes whose codestreams the library knows by their start
/// (`CodecRegistry::new()`), each with its peer. DCMTK has no decoder for JPEG 2000.
const SYNTAXES: [(&str, Peer); 11] = [
    (uids::JPEG_BASELINE8_BIT, DCMDJPEG),
    (uids::JPEG_EXTENDED12_BIT, DCMDJPEG),
    (uids::JPEG_LOSSLESS, DCMDJPEG),
    (uids::JPEG_LOSSLESS_SV1, DCMDJPEG),
    (uids::JPEGLS_LOSSLESS, DCMDJPLS),
    (uids::JPEGLS_NEAR_LOSSLESS, DCMDJPLS),
    (uids::JPEG2000_LOSSLESS, Peer::Pydicom),
    (uids::JPEG2000, Peer::Pydicom),
    (uids::HTJ2K_LOSSLESS, Peer::Pydicom),
    (uids::HTJ2K_LOSSLESS_RPCL, Peer::Pydicom),
    (uids::HTJ2K, Peer::Pydicom),
];

/// How the frames are cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cut {
    /// Into two or three fragments, by turns, of about the same length.
    Even,
    /// By turns: two bytes off the end; not at all; 16 bytes off the start and two off the end; and
    /// into six, four of them of 2 to 16 bytes. The first fragment has the whole start, 12 bytes for
    /// a JP2 file.
    Awkward,
}

impl Cut {
    /// Frame `index` of an image, cut.
    fn apply(self, index: usize, frame: &[u8]) -> Vec<Vec<u8>> {
        let len = frame.len();
        let even = |at: usize| at / 2 * 2;
        let points: Vec<usize> = match self {
            Cut::Even => {
                let pieces = 2 + index % 2;
                (1..pieces)
                    .map(|piece| piece * even(len / pieces))
                    .collect()
            }
            Cut::Awkward => {
                let end = even(len.saturating_sub(1));
                match index % 4 {
                    0 => vec![end],
                    1 => vec![],
                    2 => vec![16, end],
                    _ => vec![16, 18, 20, even(len / 2), end],
                }
            }
        };
        let mut fragments = Vec::new();
        let mut from = 0;
        for point in points {
            // A frame too short for a point is cut into fewer.
            if from < point && point < len {
                fragments.push(frame[from..point].to_vec());
                from = point;
            }
        }
        fragments.push(frame[from..].to_vec());
        fragments
    }
}

/// The programs that read the images cut, under `--interop`.
pub struct Peers {
    /// DCMTK's `dcmdump`, beside which its decoders are.
    dcmdump: String,
    /// The Python with pydicom.
    python: String,
    /// `pydicom_frames.py`.
    script: PathBuf,
    /// Where the images cut, and what is decoded of them, are written; each file is removed after.
    work: PathBuf,
}

impl Peers {
    /// DCMTK's decoders beside `dcmdump`, and the Python with pydicom; or what is missing, all of
    /// it.
    pub fn find(tools: &interop::Tools, root: &Path) -> Result<Self, String> {
        let runs =
            |command: &mut Command| command.output().is_ok_and(|output| output.status.success());
        let mut missing = Vec::new();
        for peer in [DCMDJPEG, DCMDJPLS] {
            if let Peer::Dcmtk(program, _) = peer {
                let path = interop::beside_dcmdump(&tools.dcmdump, program);
                if !runs(Command::new(&path).arg("--version")) {
                    missing.push(format!("DCMTK's {program} is not beside dcmdump ({path})"));
                }
            }
        }
        let python = tools.python.clone().unwrap_or_else(|why| {
            missing.push(format!("pydicom needs a Python: {why}"));
            String::new()
        });
        if !python.is_empty()
            && !runs(Command::new(&python).args(["-I", "-c", "import pydicom.encaps"]))
        {
            missing.push(format!("{python} does not import pydicom"));
        }
        if !missing.is_empty() {
            return Err(missing.join("; "));
        }
        Ok(Self {
            dcmdump: tools.dcmdump.clone(),
            python,
            script: interop::absolute(
                &root
                    .join("corpus")
                    .join("harness")
                    .join("pydicom_frames.py"),
            ),
            work: interop::absolute(&root.join("target").join("corpus-refragmented")),
        })
    }
}

/// What came of one image.
#[derive(Debug)]
pub struct Findings {
    /// The keyword of the transfer syntax.
    keyword: String,
    frames: usize,
    /// The fragments of the even cut, and of the awkward one.
    fragments: [usize; 2],
    /// The peer asked, and whether it reads the even cut as the original; if not, that is a problem.
    peer: Option<(Peer, bool)>,
    /// What is not as it must be.
    pub problems: Vec<String>,
}

impl Findings {
    /// One line, for the report.
    pub fn describe(&self) -> String {
        let [even, awkward] = self.fragments;
        let mut line = format!(
            "{}, {} frames in {even} and in {awkward} fragments",
            self.keyword, self.frames
        );
        if let Some((peer, same)) = &self.peer {
            let reads = if *same { "reads" } else { "does not read" };
            line.push_str(&format!("; {} {reads} the same", peer.name()));
        }
        for problem in &self.problems {
            line.push_str("; ");
            line.push_str(problem);
        }
        line
    }
}

/// Cuts the image of `file`, which was read from `path`, and checks its frames, with a peer if
/// there are `peers`. `None` for a file without a multi-frame image in a transfer syntax of
/// [`SYNTAXES`], or whose frames are not known.
// Covers: REQ-CODEC-0004
pub fn run(
    entry: &Entry,
    file: &DicomFile<'_>,
    path: &Path,
    peers: Option<&Peers>,
) -> Option<Findings> {
    let transfer_syntax = file.meta.transfer_syntax()?;
    let (uid, peer) = SYNTAXES
        .into_iter()
        .find(|(uid, _)| *uid == transfer_syntax.uid())?;
    let Value::Encapsulated(pixels) = &file.dataset.get(tags::PIXEL_DATA)?.value else {
        return None;
    };
    PixelDescription::of(&file.dataset).ok()?;
    let layout = FrameLayout::of(&file.dataset).ok()?;
    let known = pixels.frames(&layout);
    let refused = known.is_err();
    let mut frames: Vec<Vec<u8>> = match known {
        Ok(frames) => frames.iter().map(<[_]>::concat).collect(),
        // Without the table, which the library refuses, and which the cut image does not have.
        Err(_) => EncapsulatedPixelData::new(vec![], pixels.fragments.clone())
            .frames(&layout)
            .ok()?
            .iter()
            .map(<[_]>::concat)
            .collect(),
    };
    if frames.len() < 2 {
        return None;
    }

    let mut findings = Findings {
        keyword: check::transfer_syntax_keyword(file)
            .unwrap_or(uid)
            .to_owned(),
        frames: frames.len(),
        fragments: [0; 2],
        peer: None,
        problems: Vec::new(),
    };
    if !refused {
        let original = ImageFrames::of(&file.dataset, uid, &CodecRegistry::new());
        if let Err(problem) = in_memory(original, &frames) {
            findings.problems.push(format!("the original: {problem}"));
        }
    }
    // One file has a fragment of odd length, which is padded where it is written.
    for frame in frames.iter_mut().filter(|frame| frame.len() % 2 == 1) {
        frame.push(0);
    }
    for (slot, cut) in [Cut::Even, Cut::Awkward].into_iter().enumerate() {
        match check_cut(file, uid, &frames, cut) {
            Ok((fragments, bytes)) => {
                findings.fragments[slot] = fragments;
                if cut == Cut::Even
                    && let Some(peers) = peers
                {
                    let stem = &entry.sha256[..entry.sha256.len().min(16)];
                    let read = ask(peer, peers, stem, path, &bytes, &frames);
                    findings.peer = Some((peer, read.is_ok()));
                    findings.problems.extend(read.err());
                }
            }
            Err(problem) => findings
                .problems
                .push(format!("the {cut:?} cut: {problem}")),
        }
    }
    for problem in &mut findings.problems {
        problem.insert_str(0, "frames without a table: ");
    }
    Some(findings)
}

/// `dataset` with its frames `frames` cut by `cut`, no offset table, and this Number of Frames; and
/// how many fragments there are.
fn cut_image<'a>(
    dataset: &Dataset<'a>,
    frames: &[Vec<u8>],
    cut: Cut,
    number_of_frames: usize,
) -> Result<(Dataset<'a>, usize), String> {
    let mut image = dataset.clone();
    image.remove(tags::EXTENDED_OFFSET_TABLE);
    image.remove(tags::EXTENDED_OFFSET_TABLE_LENGTHS);
    let number = i32::try_from(number_of_frames).map_err(|error| error.to_string())?;
    image
        .set_integers(tags::NUMBER_OF_FRAMES, &[number])
        .map_err(|error| error.to_string())?;
    let fragments: Vec<Vec<u8>> = frames
        .iter()
        .enumerate()
        .flat_map(|(index, frame)| cut.apply(index, frame))
        .collect();
    let count = fragments.len();
    let pixels = EncapsulatedPixelData::new(vec![], fragments);
    image.insert(DataElement::encapsulated_pixel_data(pixels));
    Ok((image, count))
}

/// Checks the frames of `file` cut by `cut`. Returns the number of fragments, and the file written.
fn check_cut(
    file: &DicomFile<'_>,
    uid: &str,
    frames: &[Vec<u8>],
    cut: Cut,
) -> Result<(usize, Vec<u8>), String> {
    let codecs = CodecRegistry::new();
    let (image, fragments) = cut_image(&file.dataset, frames, cut, frames.len())?;
    // As many fragments as frames would need no starts.
    if fragments <= frames.len() {
        return Err(format!("{fragments} fragments of {} frames", frames.len()));
    }
    in_memory(ImageFrames::of(&image, uid, &codecs), frames)?;

    let transfer_syntax = file.meta.transfer_syntax().ok_or("no transfer syntax")?;
    let cut_file = DicomFile::new(file.meta.clone(), image);
    let bytes = write_file(&cut_file, transfer_syntax, WriteOptions::pass_through())
        .map_err(|error| format!("cannot be written: {error}"))?
        .bytes;
    let mut source = Cursor::new(&bytes[..]);
    let options = ReadOptions::new().with_defer_values_above(DEFER_ABOVE);
    let unread = read_file_from(&mut source, options)
        .map_err(|error| format!("cannot be read as written: {error}"))?;
    if !matches!(
        ImageFrames::of(&unread.dataset, uid, &codecs),
        Err(ImageFrameError::FragmentStartsUnread)
    ) {
        return Err("left unread, the starts are not asked for".to_owned());
    }
    let found = ImageFrames::open(&unread.dataset, uid, &codecs, &mut source)
        .map_err(|error| format!("left unread: {error}"))?;
    compare(&found, frames, |index| {
        found
            .load_compressed(index, &mut source)
            .map(|frame| frame.into_owned())
    })
    .map_err(|problem| format!("left unread: {problem}"))?;

    let one_more = frames.len() + 1;
    let (image, fragments) = cut_image(&file.dataset, frames, cut, one_more)?;
    // Where that makes one fragment for each frame, there is nothing to find.
    if fragments > one_more {
        let expected = FrameError::CodestreamStarts {
            fragments,
            starts: frames.len(),
            number_of_frames: one_more,
        };
        match ImageFrames::of(&image, uid, &codecs) {
            Err(ImageFrameError::Frames(error)) if error == expected => {}
            other => {
                return Err(format!(
                    "with one frame more: {}, not {expected}",
                    other.map_or_else(|error| error.to_string(), |_| "frames".to_owned())
                ));
            }
        }
    }
    Ok((fragments, bytes))
}

/// Checks that `found`, of an image in memory, has the compressed frames `frames`.
fn in_memory(
    found: Result<ImageFrames<'_>, ImageFrameError>,
    frames: &[Vec<u8>],
) -> Result<(), String> {
    let found = found.map_err(|error| error.to_string())?;
    compare(&found, frames, |index| {
        found.compressed(index).map(|frame| frame.into_owned())
    })
}

/// Checks that `found` has as many frames as `frames`, and that `get` gives each of these.
fn compare(
    found: &ImageFrames<'_>,
    frames: &[Vec<u8>],
    mut get: impl FnMut(usize) -> Result<Vec<u8>, ImageFrameError>,
) -> Result<(), String> {
    if found.len() != frames.len() {
        return Err(format!("{} frames, not {}", found.len(), frames.len()));
    }
    for (index, frame) in frames.iter().enumerate() {
        let compressed = get(index).map_err(|error| error.to_string())?;
        if compressed != *frame {
            return Err(format!(
                "frame {index} has {} bytes that are not the {} of the original",
                compressed.len(),
                frame.len()
            ));
        }
    }
    Ok(())
}

/// Has `peer` read `cut`, the image of the file at `path` cut into fragments, which must give what the
/// original does.
fn ask(
    peer: Peer,
    peers: &Peers,
    stem: &str,
    path: &Path,
    cut: &[u8],
    frames: &[Vec<u8>],
) -> Result<(), String> {
    let failed = |path: &Path, error: std::io::Error| format!("{}: {error}", path.display());
    std::fs::create_dir_all(&peers.work).map_err(|error| failed(&peers.work, error))?;
    let input = peers.work.join(format!("{stem}-cut.dcm"));
    std::fs::write(&input, cut).map_err(|error| failed(&input, error))?;
    let read = match peer {
        Peer::Dcmtk(program, args) => {
            let decode = |path| decoded_by_dcmtk(peers, program, args, stem, path);
            decode(path).and_then(|original| same_pixels(program, original, decode(&input)?))
        }
        Peer::Pydicom => found_by_pydicom(peers, &input, frames),
    };
    std::fs::remove_file(&input).map_err(|error| failed(&input, error))?;
    read
}

/// Checks what DCMTK's `program` made of an image and of the same one cut: its pixels, or why it
/// refuses.
fn same_pixels(
    program: &str,
    original: Result<Vec<u8>, String>,
    cut: Result<Vec<u8>, String>,
) -> Result<(), String> {
    match (original, cut) {
        (Err(why), _) => Err(format!(
            "{program} refuses the original, so it says nothing of the image cut: {why}"
        )),
        (_, Err(why)) => Err(format!("{program} refuses the image cut: {why}")),
        (Ok(original), Ok(cut)) if original == cut => Ok(()),
        _ => Err(format!(
            "{program} decodes other pixels than those of the original"
        )),
    }
}

/// The Pixel Data of the file at `path` as DCMTK's `program` decodes it, or why it refuses.
fn decoded_by_dcmtk(
    peers: &Peers,
    program: &str,
    args: &[&str],
    stem: &str,
    path: &Path,
) -> Result<Result<Vec<u8>, String>, String> {
    let output = peers.work.join(format!("{stem}-decoded.dcm"));
    let ran = Command::new(interop::beside_dcmdump(&peers.dcmdump, program))
        .args(args)
        .arg(path)
        .arg(&output)
        .output()
        .map_err(|error| format!("cannot run {program}: {error}"))?;
    let decoded = if ran.status.success() {
        let bytes = std::fs::read(&output);
        bytes
            .map_err(|error| format!("{}: {error}", output.display()))
            .and_then(|bytes| pixel_data(&bytes).map(Ok))
    } else {
        Ok(Err(last_line(&ran)))
    };
    match std::fs::remove_file(&output) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(format!("{}: {error}", output.display()))
        }
        _ => decoded,
    }
}

/// The native Pixel Data of the file `bytes`.
fn pixel_data(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let file = read_file(bytes).map_err(|error| format!("the decoded file: {error}"))?;
    let value = file
        .dataset
        .get(tags::PIXEL_DATA)
        .and_then(|element| element.value_bytes());
    value
        .map(|value| value.to_vec())
        .ok_or_else(|| "the decoded file has no native Pixel Data".to_owned())
}

/// Checks that pydicom finds `frames` in the file `input`.
fn found_by_pydicom(peers: &Peers, input: &Path, frames: &[Vec<u8>]) -> Result<(), String> {
    let ran = Command::new(&peers.python)
        .arg("-I")
        .arg(&peers.script)
        .arg(input)
        .output()
        .map_err(|error| format!("cannot run {}: {error}", peers.python))?;
    if !ran.status.success() {
        return Err(format!(
            "pydicom refuses the image cut: {}",
            last_line(&ran)
        ));
    }
    let expected: Vec<String> = frames
        .iter()
        .map(|frame| format!("{} {}", frame.len(), fetch::sha256_hex(frame)))
        .collect();
    let printed = String::from_utf8_lossy(&ran.stdout);
    let found: Vec<&str> = printed.lines().map(str::trim_end).collect();
    if found == expected {
        return Ok(());
    }
    let same = found.iter().zip(&expected).filter(|(a, b)| a == b).count();
    Err(format!(
        "pydicom finds {} frames, {same} of them as the original's {}",
        found.len(),
        frames.len()
    ))
}

/// The last line a program printed as its error, shortened.
fn last_line(output: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let line = text.lines().map(str::trim).rfind(|line| !line.is_empty());
    line.map_or_else(
        || format!("exits with {}, and says nothing", output.status),
        |line| line.chars().take(200).collect(),
    )
}

/// What the images of a run came to.
#[derive(Default)]
pub struct Tally {
    /// The images checked, by the keyword of the transfer syntax.
    images: BTreeMap<String, usize>,
    frames: usize,
    /// The images each peer read as the original, by its name.
    peers: BTreeMap<&'static str, usize>,
}

impl Tally {
    /// Counts the image of a file.
    pub fn count(&mut self, findings: &Findings) {
        *self.images.entry(findings.keyword.clone()).or_default() += 1;
        self.frames += findings.frames;
        if let Some((peer, true)) = findings.peer {
            *self.peers.entry(peer.name()).or_default() += 1;
        }
    }

    /// Prints what was checked.
    pub fn print(&self) {
        let images: usize = self.images.values().sum();
        let syntaxes: Vec<String> = self
            .images
            .iter()
            .map(|(keyword, count)| format!("{count} {keyword}"))
            .collect();
        let peers: Vec<String> = self
            .peers
            .iter()
            .map(|(peer, count)| format!("{count} by {peer}"))
            .collect();
        println!(
            "frames without a table (REQ-CODEC-0004): {} frame(s) of {images} image(s) cut into \
             fragments ({}); read by a peer as the original: {}",
            self.frames,
            if syntaxes.is_empty() {
                "none".to_owned()
            } else {
                syntaxes.join(", ")
            },
            if peers.is_empty() {
                "none".to_owned()
            } else {
                peers.join(", ")
            }
        );
    }

    /// What is wrong with a run over the whole corpus: that it checked no image, or, with `peers`,
    /// that one of the three read none as the original.
    pub fn vacuous(&self, peers: bool) -> Vec<String> {
        let mut vacuous = Vec::new();
        if self.images.is_empty() {
            vacuous.push("no image to cut into fragments was met".to_owned());
        }
        if peers {
            for peer in [DCMDJPEG, DCMDJPLS, Peer::Pydicom] {
                if !self.peers.contains_key(peer.name()) {
                    vacuous.push(format!("{} read no image as the original", peer.name()));
                }
            }
        }
        for problem in &mut vacuous {
            problem.insert_str(0, "frames without a table: ");
            problem.push_str(", and the corpus needs one");
        }
        vacuous
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dcmkit::encoding::TransferSyntax;
    use dcmkit::object::FileMeta;

    /// A frame as JPEG starts, of `len` bytes.
    fn frame(len: usize) -> Vec<u8> {
        let mut frame = vec![0xFF, 0xD8, 0xFF, 0xDB];
        frame.resize(len, 7);
        frame
    }

    /// A file of these frames, one fragment each.
    fn file(frames: &[Vec<u8>]) -> DicomFile<'static> {
        let mut set = Dataset::new();
        set.set_uid(tags::SOP_CLASS_UID, "1.2.3").expect("UI");
        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4").expect("UI");
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::ROWS, 1),
            (tags::COLUMNS, 1),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            set.set_u16s(tag, &[value]).expect("US");
        }
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("CS");
        let number = i32::try_from(frames.len()).expect("few");
        set.set_integers(tags::NUMBER_OF_FRAMES, &[number])
            .expect("IS");
        let pixels = EncapsulatedPixelData::new(vec![], frames.to_vec());
        set.insert(DataElement::encapsulated_pixel_data(pixels));
        let syntax = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("registered");
        let file = DicomFile::new(FileMeta::default(), set);
        let bytes = write_file(&file, syntax, WriteOptions::new())
            .expect("a file")
            .bytes;
        read_file(&bytes).expect("reads").into_owned()
    }

    fn entry() -> Entry {
        toml::from_str(
            "id = \"a/b\"\nsource = \"a\"\npath = \"b\"\nsha256 = \"0123\"\nclass = \"good\"\n\
             transfer_syntax = \"JPEGBaseline8Bit\"\nfeatures = []\nexpect = { parse = \"ok\" }\n",
        )
        .expect("an entry")
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn the_cuts_put_together_are_the_frame() {
        for cut in [Cut::Even, Cut::Awkward] {
            for len in [2, 4, 16, 18, 20, 22, 100, 101] {
                for index in 0..4 {
                    let frame = frame(len.max(4));
                    let fragments = cut.apply(index, &frame);
                    assert_eq!(fragments.concat(), frame);
                    let (last, others) = fragments.split_last().expect("one or more");
                    assert!(!last.is_empty());
                    assert!(others.iter().all(|f| !f.is_empty() && f.len() % 2 == 0));
                }
            }
        }
        let lens = |cut: Cut, index| -> Vec<usize> {
            let fragments = cut.apply(index, &frame(100));
            fragments.iter().map(Vec::len).collect()
        };
        assert_eq!(lens(Cut::Even, 0), [50, 50]);
        assert_eq!(lens(Cut::Even, 1), [32, 32, 36]);
        assert_eq!(lens(Cut::Awkward, 0), [98, 2]);
        assert_eq!(lens(Cut::Awkward, 1), [100]);
        assert_eq!(lens(Cut::Awkward, 2), [16, 82, 2]);
        assert_eq!(lens(Cut::Awkward, 3), [16, 2, 2, 30, 48, 2]);
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn an_image_cut_gives_its_frames_back() {
        let file = file(&[frame(100), frame(80), frame(60), frame(90)]);
        let findings = run(&entry(), &file, Path::new("unused"), None).expect("an image");
        assert_eq!(findings.problems, Vec::<String>::new());
        assert_eq!(findings.fragments, [10, 12]);

        let mut tally = Tally::default();
        assert_eq!(tally.vacuous(false).len(), 1);
        tally.count(&findings);
        assert_eq!(tally.vacuous(false), Vec::<String>::new());
        assert_eq!(tally.vacuous(true).len(), 3, "no peer read it");
    }

    /// Each peer has to have read an image as the original; one does not stand in for another.
    // Covers: REQ-CODEC-0004
    #[test]
    fn a_whole_run_needs_every_peer() {
        let mut tally = Tally::default();
        let count = |tally: &mut Tally, peer, same| {
            tally.count(&Findings {
                keyword: "JPEGLSLossless".to_owned(),
                frames: 2,
                fragments: [5, 3],
                peer: Some((peer, same)),
                problems: Vec::new(),
            });
        };
        count(&mut tally, DCMDJPEG, true);
        count(&mut tally, Peer::Pydicom, true);
        count(&mut tally, DCMDJPLS, false);
        assert_eq!(
            tally.vacuous(true),
            [
                "frames without a table: dcmdjpls read no image as the original, and the corpus needs one"
            ]
        );
        count(&mut tally, DCMDJPLS, true);
        assert_eq!(tally.vacuous(true), Vec::<String>::new());
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn a_decoder_must_read_the_original_and_the_cut_the_same() {
        let pixels = |value| Ok(vec![value; 4]);
        let refuses = || Err("a missing library".to_owned());
        let judge = |original, cut| same_pixels("dcmdjpls", original, cut);
        assert_eq!(judge(pixels(1), pixels(1)), Ok(()));
        for (original, cut, said) in [
            (pixels(1), pixels(2), "other pixels"),
            (
                pixels(1),
                refuses(),
                "refuses the image cut: a missing library",
            ),
            (refuses(), pixels(1), "refuses the original"),
            (refuses(), refuses(), "refuses the original"),
        ] {
            let problem = judge(original, cut).expect_err("a problem");
            assert!(problem.contains(said), "{problem}");
        }
    }

    /// The check finds what it is for: a frame that lacks its start is not found.
    // Covers: REQ-CODEC-0004
    #[test]
    fn a_frame_without_a_start_is_a_problem() {
        let file = file(&[frame(100), vec![7; 80]]);
        let findings = run(&entry(), &file, Path::new("unused"), None).expect("an image");
        assert_eq!(findings.problems.len(), 2, "{:?}", findings.problems);
    }

    // Covers: REQ-CODEC-0004
    #[test]
    fn one_frame_is_nothing_to_cut() {
        let file = file(&[frame(100)]);
        assert!(run(&entry(), &file, Path::new("unused"), None).is_none());
    }
}
