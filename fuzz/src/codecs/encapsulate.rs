//! What the target `encapsulate` checks: a JPEG file made a DICOM instance (REQ-CODEC-0013). The input
//! is the file, byte for byte.

use dcmkit::codecs::{
    Contradiction, DecodeLimits, EncapsulateJpegIssue, EncapsulatedJpeg, ImageFrame, ImageFrames,
    JpegEncapsulator, JpegMetadata, PixelDescription,
};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;
use dcmkit::parser::{WriteOptions, read_file, write_file};

use super::{registry, show};

/// The most bytes that a frame decoded here may have.
const MAX_FRAME_LEN: usize = 1024 * 1024;

/// What became of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It is an instance whose frame decodes.
    Decoded,
    /// It is an instance. Damage in the compressed data, which only decoding finds, is no error, and
    /// a frame can be over the limit here.
    Encapsulated,
    /// There is a typed error.
    Refused,
}

/// Makes an instance of `jpeg`, with its metadata kept and removed, and checks what
/// [`JpegEncapsulator`] and [`JpegMetadata`] promise: that nothing panics; that the codestream is that
/// of the file up to its end, byte for byte, or without as many bytes as are reported; that the
/// instance is written and read; that a file without metadata stays as it is; and that removing it
/// changes neither whether the frame decodes nor to what.
///
/// # Panics
/// When a promise is broken: that is the finding.
pub fn check(jpeg: &[u8]) -> Outcome {
    let [kept, removed] = [JpegMetadata::Kept, JpegMetadata::Removed]
        .map(|metadata| encapsulator(metadata).encapsulate(jpeg));
    let (kept, removed) = match (kept, removed) {
        (Ok(kept), Ok(removed)) => (kept, removed),
        (Err(kept), Err(removed)) => {
            show(&kept);
            assert_eq!(kept.to_string(), removed.to_string());
            return Outcome::Refused;
        }
        (kept, removed) => panic!("only one is refused: {kept:?} and {removed:?}"),
    };

    let whole = codestream(&kept.file.dataset);
    assert!(jpeg.starts_with(whole), "it is not that of the file");
    assert!(whole.ends_with(&[0xFF, 0xD9]), "it does not end with EOI");
    let after = jpeg.len() - whole.len();
    let rest = codestream(&removed.file.dataset);
    for (made, removed) in [(&kept, 0), (&removed, whole.len() - rest.len())] {
        check_issues(made, after, removed);
        check_written(made);
    }

    let again = |metadata, codestream| {
        let made = encapsulator(metadata).encapsulate(codestream);
        let made = made.expect("what was accepted is again");
        assert_eq!(self::codestream(&made.file.dataset), codestream);
        check_issues(&made, 0, 0);
    };
    again(JpegMetadata::Kept, whole);
    again(JpegMetadata::Removed, rest);

    match (decoded(&kept), decoded(&removed)) {
        (Some(kept), Some(removed)) => {
            assert_eq!(kept, removed, "removing metadata changes the frame");
            // The attributes are from the file.
            let differs = |found: &&Contradiction| {
                matches!(
                    found,
                    Contradiction::Rows { .. }
                        | Contradiction::Columns { .. }
                        | Contradiction::SamplesPerPixel { .. }
                        | Contradiction::BitsStored { .. }
                )
            };
            assert_eq!(kept.contradictions().iter().find(differs), None);
            Outcome::Decoded
        }
        (None, None) => Outcome::Encapsulated,
        (kept, _) => panic!(
            "removing metadata changes whether the frame decodes, which it did before: {}",
            kept.is_some()
        ),
    }
}

fn encapsulator<'a>(metadata: JpegMetadata) -> JpegEncapsulator<'a> {
    JpegEncapsulator::new().with_metadata(metadata)
}

/// The one fragment of the Pixel Data.
fn codestream<'s>(set: &'s Dataset<'_>) -> &'s [u8] {
    let pixels = set.get(tags::PIXEL_DATA);
    let pixels = pixels.and_then(|element| element.encapsulated());
    match pixels.map(|pixels| pixels.fragments.as_slice()) {
        Some([fragment]) => fragment,
        other => panic!("not one fragment: {other:?}"),
    }
}

/// Checks what is reported of a file with `after` bytes after its image, and of which `removed` were
/// left out.
fn check_issues(made: &EncapsulatedJpeg<'_>, after: usize, removed: usize) {
    made.issues.iter().for_each(show);
    let sum = |len: fn(&EncapsulateJpegIssue) -> Option<u64>| -> u64 {
        made.issues.iter().filter_map(len).sum()
    };
    let after_end = sum(|issue| match issue {
        EncapsulateJpegIssue::BytesAfterEnd { len } => Some(*len),
        _ => None,
    });
    assert_eq!(usize::try_from(after_end).ok(), Some(after));
    let left_out = sum(|issue| match issue {
        EncapsulateJpegIssue::MetadataRemoved { len } => Some(*len),
        _ => None,
    });
    assert_eq!(usize::try_from(left_out).ok(), Some(removed));
}

/// Writes the instance in the transfer syntax it names, and reads it.
fn check_written(made: &EncapsulatedJpeg<'_>) {
    let syntax = made.file.meta.transfer_syntax().expect("it names one");
    let written = write_file(&made.file, syntax, WriteOptions::new()).expect("it can be written");
    let read = read_file(&written.bytes).expect("it reads");
    assert_eq!(read.meta.transfer_syntax(), Some(syntax));
    let codestream = codestream(&made.file.dataset);
    let rest = self::codestream(&read.dataset).strip_prefix(codestream);
    assert!(matches!(rest, Some([] | [0])), "it reads otherwise");
    let described = PixelDescription::of(&made.file.dataset).expect("a right image");
    assert_eq!(PixelDescription::of(&read.dataset), Ok(described));
}

/// The frame, if it decodes.
fn decoded<'m>(made: &'m EncapsulatedJpeg<'_>) -> Option<ImageFrame<'m>> {
    let uid = made.file.meta.transfer_syntax_uid().expect("it names one");
    let frames = ImageFrames::of(&made.file.dataset, uid, registry()).expect("one frame");
    let limits = DecodeLimits::new().with_max_frame_len(MAX_FRAME_LEN);
    frames.with_limits(limits).get(0).ok()
}
