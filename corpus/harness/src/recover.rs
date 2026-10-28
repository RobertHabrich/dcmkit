//! Recovering reads of damaged copies (REQ-PARSE-0012): every good Part-10 file of the corpus,
//! cut short and damaged at a few offsets drawn from its hash, must read up to the defect, with
//! a diagnostic located at it. These are the properties `crates/dicom-parser/tests/recovering.rs`
//! tests on the fuzz seeds, here over real files; keep the two in step.

use dicom_core::Tag;
use dicom_object::DicomFile;
use dicom_parser::{ReadOptions, Token, TokenReader, read_file, read_file_recovering};

/// How many cuts and how many damaged bytes each file gets.
const TRIALS: usize = 4;

/// Where the File Meta Information starts, after the File Preamble and `DICM` magic.
const MAGIC_END: usize = 132;

/// A top-level element of the data set, and the bytes it spans in the file.
#[derive(Debug, Clone, Copy)]
struct Extent {
    tag: Tag,
    start: u64,
    end: u64,
}

/// Cuts and damages `bytes`, which read as `file`, and checks each copy. Returns the problems.
/// Files whose data set is deflated are left out: it is inflated as a whole, so not read in part.
pub fn check(bytes: &[u8], file: &DicomFile<'_>, sha256: &str) -> Vec<String> {
    let Some(transfer_syntax) = file.meta.transfer_syntax() else {
        return Vec::new();
    };
    if transfer_syntax.is_deflated() {
        return Vec::new();
    }
    let Some(dataset_start) = dataset_start(bytes) else {
        return vec![
            "recovering: no File Meta Information Group Length to find the data set".into(),
        ];
    };
    let extents = match extents(bytes, dataset_start, transfer_syntax) {
        Ok(extents) if !extents.is_empty() => extents,
        Ok(_) => return Vec::new(),
        Err(e) => return vec![format!("recovering: the data set does not tokenize: {e}")],
    };
    let mut random = Random::from_hash(sha256);
    let span = bytes.len() - dataset_start;
    let mut problems = Vec::new();
    let mut damaged = bytes.to_vec();
    for _ in 0..TRIALS {
        let cut = dataset_start + random.below(span);
        if let Err(problem) = check_cut(bytes, file, &extents, cut) {
            problems.push(format!("recovering, cut at {cut}: {problem}"));
        }
        let at = dataset_start + random.below(span);
        let byte = bytes[at] ^ random.nonzero_byte();
        damaged[at] = byte;
        if let Err(problem) = check_damage(&damaged, file, &extents, at) {
            problems.push(format!("recovering, byte {at} damaged: {problem}"));
        }
        damaged[at] = bytes[at];
    }
    problems
}

/// The input cut at `cut` reads up to the cut, with one diagnostic, located at it.
fn check_cut(
    bytes: &[u8],
    original: &DicomFile<'_>,
    extents: &[Extent],
    cut: usize,
) -> Result<(), String> {
    let read = read_file_recovering(&bytes[..cut], ReadOptions::new())
        .map_err(|e| format!("not recognized: {e}"))?;
    let at = offset(cut);
    if read.file.meta != original.meta {
        return Err("the File Meta Information differs".into());
    }
    if extents.iter().any(|e| e.start == at) {
        if !read.diagnostics.is_empty() {
            return Err(format!("cut between elements, yet {:?}", read.diagnostics));
        }
        return same_up_to(&read.file, original, extents, at);
    }
    let [diagnostic] = &read.diagnostics[..] else {
        return Err(format!(
            "expected one diagnostic, got {:?}",
            read.diagnostics
        ));
    };
    if diagnostic.offset != at || !diagnostic.code.is_end_of_input() {
        return Err(format!("the diagnostic is not of the cut: {diagnostic}"));
    }
    let cut_through = containing(extents, at);
    match read.stopped_at {
        Some(stopped_at) if cut_through.start <= stopped_at && stopped_at <= at => {}
        stopped_at => return Err(format!("stopped at {stopped_at:?}, {cut_through:?} cut")),
    }
    same_up_to(&read.file, original, extents, cut_through.start)?;
    match extents
        .iter()
        .filter(|e| e.start > cut_through.start)
        .find(|e| read.file.dataset.get(e.tag).is_some())
    {
        Some(later) => Err(format!("{:?}, after the cut, is there", later.tag)),
        None => Ok(()),
    }
}

/// The input with the byte at `at` damaged reads as before up to the damaged element, finds no
/// defect before it, and agrees with a read that does not recover.
fn check_damage(
    damaged: &[u8],
    original: &DicomFile<'_>,
    extents: &[Extent],
    at: usize,
) -> Result<(), String> {
    let read = read_file_recovering(damaged, ReadOptions::new())
        .map_err(|e| format!("not recognized: {e}"))?;
    if read.file.meta != original.meta {
        return Err("the File Meta Information differs".into());
    }
    let element = containing(extents, offset(at));
    // Present, not necessarily the same: a damaged tag may repeat an earlier one.
    if let Some(lost) = extents
        .iter()
        .filter(|e| e.end <= element.start)
        .find(|e| read.file.dataset.get(e.tag).is_none())
    {
        return Err(format!("{:?}, before the damage, is lost", lost.tag));
    }
    let offsets: Vec<u64> = read.diagnostics.iter().map(|d| d.offset).collect();
    let end = offset(damaged.len());
    if !offsets.is_sorted() || offsets.iter().any(|&o| o < element.start || o > end) {
        return Err(format!("diagnostics out of place: {:?}", read.diagnostics));
    }
    if read
        .stopped_at
        .is_some_and(|s| s < element.start || s > end)
    {
        return Err(format!("stopped at {:?}", read.stopped_at));
    }
    match read_file(damaged) {
        Ok(file) if !read.diagnostics.is_empty() || read.file != file => {
            Err(format!("reads plainly, yet {:?}", read.diagnostics))
        }
        Err(error) if read.diagnostics.first().map(|d| d.code) != Some(error.code()) => Err(
            format!("fails plainly with {error}, yet {:?}", read.diagnostics),
        ),
        _ => Ok(()),
    }
}

/// Every top-level element of `original` that ends by `until` is in `read`, the same.
fn same_up_to(
    read: &DicomFile<'_>,
    original: &DicomFile<'_>,
    extents: &[Extent],
    until: u64,
) -> Result<(), String> {
    match extents
        .iter()
        .filter(|e| e.end <= until)
        .find(|e| read.dataset.get(e.tag) != original.dataset.get(e.tag))
    {
        Some(differs) => Err(format!("{:?}, before the defect, differs", differs.tag)),
        None => Ok(()),
    }
}

fn containing(extents: &[Extent], position: u64) -> Extent {
    extents
        .iter()
        .copied()
        .find(|e| e.start <= position && position < e.end)
        .unwrap_or(extents[extents.len() - 1])
}

/// Where the data set starts: after (0002,0000), the first element, and the group it counts.
fn dataset_start(bytes: &[u8]) -> Option<usize> {
    let length = bytes.get(MAGIC_END + 8..MAGIC_END + 12)?;
    let length = u32::from_le_bytes(length.try_into().ok()?);
    (MAGIC_END + 12).checked_add(usize::try_from(length).ok()?)
}

/// The top-level elements of the data set at `start`, as the token reader finds them.
fn extents(
    bytes: &[u8],
    start: usize,
    transfer_syntax: dicom_encoding::TransferSyntax,
) -> Result<Vec<Extent>, dicom_parser::TokenError> {
    let mut tokens = TokenReader::with_base_offset(
        bytes.get(start..).unwrap_or_default(),
        transfer_syntax,
        offset(start),
    );
    let mut extents: Vec<Extent> = Vec::new();
    loop {
        let top_level = tokens.depth() == 0;
        match tokens.next_token()? {
            None => break,
            Some(Token::Element { offset, header }) if top_level => {
                if let Some(last) = extents.last_mut() {
                    last.end = offset;
                }
                extents.push(Extent {
                    tag: header.tag,
                    start: offset,
                    end: 0,
                });
            }
            Some(_) => {}
        }
    }
    if let Some(last) = extents.last_mut() {
        last.end = offset(bytes.len());
    }
    Ok(extents)
}

fn offset(position: usize) -> u64 {
    u64::try_from(position).unwrap_or(u64::MAX)
}

/// A small deterministic generator (xorshift64), seeded from a file's hash so that each file is
/// cut at the same offsets on every run.
struct Random(u64);

impl Random {
    fn from_hash(sha256: &str) -> Self {
        let seed = u64::from_str_radix(sha256.get(..16).unwrap_or("1"), 16).unwrap_or(1);
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `bound`, which is not zero.
    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % offset(bound)).unwrap_or(0)
    }

    fn nonzero_byte(&mut self) -> u8 {
        u8::try_from(self.next() % 255).unwrap_or(0) + 1
    }
}
