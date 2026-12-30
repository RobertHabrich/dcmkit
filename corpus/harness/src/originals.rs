//! Decoded frames against the uncompressed originals (REQ-CODEC-0010, #688): for a transfer syntax that
//! no peer of [`pixel_parity`] decodes, but of which the corpus has images beside the file they were
//! compressed from.
//!
//! [`PAIRS`] names the two files of each. The library must find as many frames in both, describe them
//! alike and give the same bytes, and nothing in the codestreams may contradict the data set. It needs
//! no peer, so every run does it that selects either file, and reads the other from the cache. A file
//! that is not in the manifest or the cache fails the run, and so does a pair of which no frame was
//! compared.

use std::path::Path;

use dcmkit::codecs::{ImageFrame, ImageFrames};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DicomFile, Value};
use dcmkit::parser::read_file;

use crate::manifest::{Entry, Manifest};
use crate::{fetch, pixel_parity};

/// A file, the transfer syntax its frames are compressed in, and the one it was made from.
struct Pair {
    compressed: &'static str,
    transfer_syntax: &'static str,
    original: &'static str,
}

/// The pairs, by the ids of the manifest.
const PAIRS: [Pair; 2] = [
    // Three frames of 512 by 512 pixels of 1 bit.
    Pair {
        compressed: "pydicom-data/liver_deflate.dcm",
        transfer_syntax: uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
        original: "pydicom-data/liver.dcm",
    },
    // 510 by 510, so that a frame ends within a byte, and has an odd number of them.
    Pair {
        compressed: "pydicom-data/liver_nonbyte_aligned_deflate.dcm",
        transfer_syntax: uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
        original: "pydicom-data/liver_nonbyte_aligned.dcm",
    },
];

/// Compares each pair that `wanted` has a file of, prints what that came to, and returns what is
/// wrong. Under `report` it prints a line for each pair, and nothing is.
pub fn run(
    manifest: &Manifest,
    wanted: &[&Entry],
    cache: &Path,
    report: bool,
) -> Vec<(String, Vec<String>)> {
    let load = |id: &str| {
        let entry = manifest.files.iter().find(|entry| entry.id == id);
        let entry = entry.ok_or_else(|| format!("{id} is not in the manifest"))?;
        std::fs::read(fetch::cached(cache, &entry.sha256))
            .ok()
            .filter(|bytes| fetch::sha256_hex(bytes) == entry.sha256)
            .ok_or_else(|| {
                format!("{id} is not in the cache (or corrupt): run `cargo xtask corpus fetch`")
            })
    };
    let mut failures = Vec::new();
    let (mut images, mut frames) = (0, 0);
    for pair in &PAIRS {
        let is_known = |id: &str| manifest.files.iter().any(|entry| entry.id == id);
        let is_wanted = |id: &str| wanted.iter().any(|entry| entry.id == id);
        let ids = [pair.compressed, pair.original];
        // One that the manifest lost no selection can have.
        if ids.into_iter().all(is_known) && !ids.into_iter().any(is_wanted) {
            continue;
        }
        let outcome = check(pair, load);
        if report {
            let what = match &outcome {
                Ok(frames) => format!("{frames} frame(s) as in {}", pair.original),
                Err(why) => why.clone(),
            };
            println!("ORIGINAL\t{}\t{what}", pair.compressed);
        }
        match outcome {
            Ok(compared) => {
                images += 1;
                frames += compared;
            }
            Err(_) if report => {}
            Err(why) => failures.push((
                pair.compressed.to_owned(),
                vec![format!("decoded frames against the original: {why}")],
            )),
        }
    }
    println!(
        "decoded frames against uncompressed originals: {images} image(s), {frames} frame(s), all exact"
    );
    failures
}

/// How many frames of `pair` were compared, each the same in both files; or what is wrong.
fn check(pair: &Pair, load: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<usize, String> {
    let [compressed, original] = [load(pair.compressed)?, load(pair.original)?];
    let read = |id, bytes| read_file(bytes).map_err(|error| format!("{id} does not read: {error}"));
    let compressed = read(pair.compressed, &compressed)?;
    let original = read(pair.original, &original)?;
    let is_encapsulated = |file: &DicomFile<'_>| {
        let element = file.dataset.get(tags::PIXEL_DATA);
        element.is_some_and(|element| matches!(element.value, Value::Encapsulated(_)))
    };
    let transfer_syntax = compressed.meta.transfer_syntax_uid().unwrap_or_default();
    if transfer_syntax != pair.transfer_syntax || !is_encapsulated(&compressed) {
        return Err(format!(
            "{} is not compressed in {}",
            pair.compressed, pair.transfer_syntax
        ));
    }
    if is_encapsulated(&original) {
        return Err(format!("{} is compressed itself", pair.original));
    }
    let compared = compare(&compressed, &original)?;
    if compared == 0 {
        return Err("no frame was compared".to_owned());
    }
    Ok(compared)
}

/// Compares the frames of the two, and says how many there are.
fn compare(compressed: &DicomFile<'_>, original: &DicomFile<'_>) -> Result<usize, String> {
    let codecs = pixel_parity::registry();
    let [ours, theirs] = [compressed, original].map(|file| {
        let transfer_syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
        ImageFrames::of(&file.dataset, transfer_syntax, &codecs).map_err(|error| error.to_string())
    });
    let (ours, theirs) = (ours?, theirs?);
    if ours.len() != theirs.len() {
        return Err(format!(
            "{} frames, and {} in the original",
            ours.len(),
            theirs.len()
        ));
    }
    let frame = |frames: &ImageFrames<'_>, index: usize| -> Result<_, String> {
        let frame = frames
            .get(index)
            .map_err(|error| format!("frame {index}: {error}"))?;
        Ok((
            frame.description().clone(),
            contradictions(&frame),
            frame.into_data().into_owned(),
        ))
    };
    for index in 0..ours.len() {
        let (description, found, data) = frame(&ours, index)?;
        let (described, _, original) = frame(&theirs, index)?;
        if !found.is_empty() {
            return Err(format!("frame {index}: {}", found.join("; ")));
        }
        if description != described {
            return Err(format!(
                "frame {index} is {description:?}, in the original {described:?}"
            ));
        }
        if data != original {
            let at = data.iter().zip(&original).position(|(a, b)| a != b);
            return Err(format!(
                "frame {index} is another than in the original, from byte {} on",
                at.unwrap_or(data.len().min(original.len()))
            ));
        }
    }
    Ok(ours.len())
}

fn contradictions(frame: &ImageFrame<'_>) -> Vec<String> {
    let found = frame.contradictions().iter();
    found.map(ToString::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dcmkit::core::Vr;
    use dcmkit::encoding::{TransferSyntax, deflate};
    use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData, FileMeta};
    use dcmkit::parser::{WriteOptions, write_file};

    const PAIR: Pair = Pair {
        compressed: "compressed",
        transfer_syntax: uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
        original: "original",
    };

    fn written(syntax: &str, pixels: DataElement<'static>, frames: i32) -> Vec<u8> {
        let mut image = Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::ROWS, 2),
            (tags::COLUMNS, 3),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            image.set_u16s(tag, &[value]).expect("US");
        }
        for (tag, value) in [
            (tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2"),
            (tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
            (tags::SOP_INSTANCE_UID, "1.2.3.4"),
        ] {
            image.set_str(tag, value).expect("a string");
        }
        image
            .set_integers(tags::NUMBER_OF_FRAMES, &[frames])
            .expect("IS");
        image.insert(pixels);
        let syntax = TransferSyntax::from_uid(syntax).expect("one of the library");
        let file = DicomFile::new(FileMeta::default(), image);
        write_file(&file, syntax, WriteOptions::new())
            .expect("writes")
            .bytes
    }

    /// `frames` of 6 bytes, deflated, with one fragment for each.
    fn compressed(frames: &[u8]) -> Vec<u8> {
        let fragments: Vec<Vec<u8>> = frames
            .chunks(6)
            .map(|frame| {
                let mut stream = deflate(frame);
                stream.resize(stream.len().next_multiple_of(2), 0);
                stream
            })
            .collect();
        let count = i32::try_from(fragments.len()).expect("few");
        let pixels = EncapsulatedPixelData::new(vec![], fragments);
        written(
            PAIR.transfer_syntax,
            DataElement::encapsulated_pixel_data(pixels),
            count,
        )
    }

    fn native(frames: &[u8]) -> Vec<u8> {
        let count = i32::try_from(frames.len() / 6).expect("few");
        let pixels = DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, frames.to_vec());
        written(uids::EXPLICIT_VR_LITTLE_ENDIAN, pixels, count)
    }

    fn check_these(
        compressed: Option<Vec<u8>>,
        original: Option<Vec<u8>>,
    ) -> Result<usize, String> {
        check(&PAIR, |id| {
            let file = if id == PAIR.compressed {
                &compressed
            } else {
                &original
            };
            file.clone().ok_or_else(|| format!("no {id}"))
        })
    }

    // Covers: REQ-CODEC-0010
    #[test]
    fn a_frame_that_is_not_as_the_original_is_found() {
        let frames: Vec<u8> = (1..=12).collect();
        let deflated = compressed(&frames);
        let both = check_these(Some(deflated.clone()), Some(native(&frames)));
        assert_eq!(both, Ok(2));

        let mut other = frames.clone();
        other[8] ^= 1;
        let why = check_these(Some(deflated.clone()), Some(native(&other))).unwrap_err();
        assert!(
            why.starts_with("frame 1") && why.contains("byte 2"),
            "{why}"
        );
        let why = check_these(Some(deflated), Some(native(&frames[..6]))).unwrap_err();
        assert!(why.contains("2 frames, and 1"), "{why}");
    }

    #[test]
    fn a_pair_that_says_nothing_fails() {
        let frames: Vec<u8> = (1..=12).collect();
        let [deflated, native] = [compressed(&frames), native(&frames)];
        for (compressed, original, expected) in [
            (None, Some(native.clone()), "no compressed"),
            (Some(deflated.clone()), None, "no original"),
            (
                Some(native.clone()),
                Some(native),
                "compressed is not compressed",
            ),
            (
                Some(deflated.clone()),
                Some(deflated),
                "original is compressed",
            ),
        ] {
            let why = check_these(compressed, original).unwrap_err();
            assert!(why.starts_with(expected), "{why}");
        }
    }

    /// Whatever is selected, a file that the manifest no longer has is missed.
    #[test]
    fn a_pair_the_manifest_does_not_have_fails_the_run() {
        let nothing = Manifest::parse("schema = 9\nfile = []\n", false).expect("a manifest");
        let failures = run(&nothing, &[], Path::new("nowhere"), false);
        assert_eq!(failures.len(), PAIRS.len());
        assert!(failures[0].1[0].contains("is not in the manifest"));
        assert!(run(&nothing, &[], Path::new("nowhere"), true).is_empty());
    }

    #[test]
    fn the_manifest_has_the_pairs() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../manifest.toml");
        let manifest = Manifest::load(&path).expect("loads");
        for pair in &PAIRS {
            for id in [pair.compressed, pair.original] {
                assert!(manifest.files.iter().any(|entry| entry.id == id), "{id}");
            }
        }
        // Nothing of them selected, nothing is looked for.
        assert!(run(&manifest, &[], Path::new("nowhere"), false).is_empty());
        let one = manifest.files.iter().find(|e| e.id == PAIRS[0].original);
        let failures = run(
            &manifest,
            &[one.expect("an entry")],
            Path::new("nowhere"),
            false,
        );
        assert_eq!(failures.len(), 1);
        assert!(failures[0].1[0].contains("is not in the cache"));
    }
}
