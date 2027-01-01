//! Decoded frames against the uncompressed originals (REQ-CODEC-0010, #688, #955): for every image of
//! the corpus whose `[decoded."<file id>"]` table of the manifest names an `original`, the file it was
//! compressed from.
//!
//! The library must find as many frames in both, describe them alike and give the same bytes, and
//! nothing in the codestreams may contradict the data set. It needs no peer, so every run does it that
//! selects either file of a pair, and reads the other from the cache. A file that is not in the manifest
//! or the cache fails the run, and so does a pair of which no frame was compared. `--interop` has no
//! second check of the same.
//!
//! The transfer syntax each file of a pair must have is pinned by the `transfer_syntax` that the manifest
//! declares for its `[[file]]`, which the parse check (`check.rs`) holds the file to; a run of
//! `--only originals` alone skips that check. Here a compressed file need only be encapsulated, and the
//! original not.

use std::path::Path;

use dcmkit::codecs::{ImageFrame, ImageFrames};
use dcmkit::dictionary::tags;
use dcmkit::object::{DicomFile, Value};
use dcmkit::parser::read_file;

use crate::manifest::{Entry, Manifest};
use crate::{fetch, pixel_parity};

/// A compressed file, and the uncompressed one it was made from.
struct Pair<'m> {
    compressed: &'m str,
    original: &'m str,
}

/// The pairs that the `original` keys of the manifest name, by the ids of the manifest.
fn pairs(manifest: &Manifest) -> Vec<Pair<'_>> {
    let named = manifest.decoded.iter();
    named
        .filter_map(|(id, expect)| {
            let original = expect.original.as_deref()?;
            Some(Pair {
                compressed: id,
                original,
            })
        })
        .collect()
}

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
    for pair in pairs(manifest) {
        let is_known = |id: &str| manifest.files.iter().any(|entry| entry.id == id);
        let is_wanted = |id: &str| wanted.iter().any(|entry| entry.id == id);
        let ids = [pair.compressed, pair.original];
        // One that the manifest lost no selection can have.
        if ids.into_iter().all(is_known) && !ids.into_iter().any(is_wanted) {
            continue;
        }
        let outcome = check(&pair, load);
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
fn check(pair: &Pair<'_>, load: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<usize, String> {
    let [compressed, original] = [load(pair.compressed)?, load(pair.original)?];
    let read = |id, bytes| read_file(bytes).map_err(|error| format!("{id} does not read: {error}"));
    let compressed = read(pair.compressed, &compressed)?;
    let original = read(pair.original, &original)?;
    let is_encapsulated = |file: &DicomFile<'_>| {
        let element = file.dataset.get(tags::PIXEL_DATA);
        element.is_some_and(|element| matches!(element.value, Value::Encapsulated(_)))
    };
    if !is_encapsulated(&compressed) {
        return Err(format!("{} is not compressed", pair.compressed));
    }
    if is_encapsulated(&original) {
        return Err(format!("{} is compressed itself", pair.original));
    }
    at_least_one(compare(&compressed, &original)?)
}

/// `compared` frames, or the failure of a pair of which none was.
fn at_least_one(compared: usize) -> Result<usize, String> {
    match compared {
        0 => Err("no frame was compared".to_owned()),
        frames => Ok(frames),
    }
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
    use dcmkit::dictionary::uids;
    use dcmkit::encoding::{TransferSyntax, deflate};
    use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData, FileMeta};
    use dcmkit::parser::{WriteOptions, write_file};

    const PAIR: Pair<'static> = Pair {
        compressed: "compressed",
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
            uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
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
    fn no_frame_compared_is_a_failure() {
        assert_eq!(at_least_one(0), Err("no frame was compared".to_owned()));
        assert_eq!(at_least_one(3), Ok(3));
    }

    /// A missing file, a compressed file that is not, and an original that is, each fail.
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

    /// A manifest of the two files of [`PAIR`], `compressed` naming `original` (and an unrelated file,
    /// `other`), with the files that are given in a cache of its own, which is returned.
    fn with_cache(
        name: &str,
        compressed: Option<&[u8]>,
        original: Option<&[u8]>,
    ) -> (Manifest, std::path::PathBuf) {
        let cache = std::env::temp_dir().join(format!(
            "corpus-harness-originals-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&cache).expect("a directory");
        let mut text = String::from("schema = 9\n");
        for (id, bytes) in [("compressed", compressed), ("original", original)] {
            // A file that is not in the cache has the hash of nothing.
            let sha = fetch::sha256_hex(bytes.unwrap_or(id.as_bytes()));
            if let Some(bytes) = bytes {
                std::fs::write(fetch::cached(&cache, &sha), bytes).expect("a file");
            }
            text.push_str(&format!(
                "[[file]]\nid = \"{id}\"\nsource = \"s\"\npath = \"{id}\"\nsha256 = \"{sha}\"\n\
                 class = \"good\"\ntransfer_syntax = \"ExplicitVRLittleEndian\"\n\
                 expect = {{ parse = \"ok\" }}\n"
            ));
        }
        text.push_str("[decoded.\"compressed\"]\noriginal = \"original\"\n");
        text.push_str("[sources.s]\nrepo = \"r\"\nurl = \"u\"\nterms = \"t\"\n");
        let manifest = Manifest::parse(&text, false).expect("a manifest");
        (manifest, cache)
    }

    fn entries<'m>(manifest: &'m Manifest, ids: &[&str]) -> Vec<&'m Entry> {
        let all = manifest.files.iter();
        all.filter(|entry| ids.contains(&entry.id.as_str()))
            .collect()
    }

    /// A manifest's `original` is enough to have the pair compared, and what differs fails the run.
    // Covers: REQ-CODEC-0010
    #[test]
    fn a_pair_of_the_manifest_is_compared_and_a_difference_fails_the_run() {
        let frames: Vec<u8> = (1..=12).collect();
        let (deflated, plain) = (compressed(&frames), native(&frames));
        let (manifest, cache) = with_cache("same", Some(&deflated), Some(&plain));
        assert_eq!(pairs(&manifest).len(), 1);
        for ids in [
            &["compressed"][..],
            &["original"],
            &["compressed", "original"],
        ] {
            let failures = run(&manifest, &entries(&manifest, ids), &cache, false);
            assert!(failures.is_empty(), "{failures:?}");
        }
        // Nothing of it selected: nothing is looked for.
        assert!(run(&manifest, &[], &cache, false).is_empty());

        let mut other = frames.clone();
        other[3] ^= 1;
        let (manifest, cache) = with_cache("differs", Some(&deflated), Some(&native(&other)));
        let wanted = entries(&manifest, &["compressed"]);
        let failures = run(&manifest, &wanted, &cache, false);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].0, "compressed");
        assert!(failures[0].1[0].contains("frame 0"), "{failures:?}");
        // `--report` says so, and fails nothing.
        assert!(run(&manifest, &wanted, &cache, true).is_empty());
    }

    /// A file of a pair that the cache does not have fails the run, selected or not.
    // Covers: REQ-CODEC-0010
    #[test]
    fn a_pair_with_a_file_missing_fails_the_run() {
        let frames: Vec<u8> = (1..=12).collect();
        let (deflated, plain) = (compressed(&frames), native(&frames));
        for (name, first, second, missing) in [
            ("no-compressed", None, Some(&plain), "compressed"),
            ("no-original", Some(&deflated), None, "original"),
        ] {
            let (manifest, cache) =
                with_cache(name, first.map(Vec::as_slice), second.map(Vec::as_slice));
            let wanted = entries(&manifest, &["compressed", "original"]);
            let failures = run(&manifest, &wanted, &cache, false);
            assert_eq!(failures.len(), 1);
            let why = &failures[0].1[0];
            assert!(
                why.contains(&format!("{missing} is not in the cache")),
                "{why}"
            );
        }
        // And one that the manifest has lost.
        let (mut manifest, cache) = with_cache("lost", Some(&deflated), Some(&plain));
        manifest.files.retain(|entry| entry.id != "original");
        let failures = run(&manifest, &[], &cache, false);
        assert!(failures[0].1[0].contains("original is not in the manifest"));
    }

    /// A pair whose files give zero frames fails, at the data set's Number of Frames (the guard of
    /// `at_least_one` is tested on its own).
    // Covers: REQ-CODEC-0010
    #[test]
    fn a_pair_of_zero_frames_fails_the_run() {
        let empty = compressed(&[]);
        let (manifest, cache) = with_cache("empty", Some(&empty), Some(&native(&[])));
        let wanted = entries(&manifest, &["compressed"]);
        let failures = run(&manifest, &wanted, &cache, false);
        assert_eq!(failures.len(), 1);
        assert!(
            failures[0].1[0].contains("Number of Frames"),
            "{failures:?}"
        );
    }

    /// The manifest of the corpus names the six pairs, and its `original` is all that an entry needs.
    #[test]
    fn the_manifest_has_the_pairs() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../manifest.toml");
        let manifest = Manifest::load(&path).expect("loads");
        let pairs = pairs(&manifest);
        assert_eq!(pairs.len(), 6);
        for pair in &pairs {
            for id in [pair.compressed, pair.original] {
                assert!(manifest.files.iter().any(|entry| entry.id == id), "{id}");
            }
        }
        // Nothing of them selected, nothing is looked for.
        assert!(run(&manifest, &[], Path::new("nowhere"), false).is_empty());
        let one = manifest.files.iter().find(|e| e.id == pairs[0].original);
        let failures = run(
            &manifest,
            &[one.expect("an entry")],
            Path::new("nowhere"),
            false,
        );
        // `liver.dcm` is the original of three images.
        assert_eq!(failures.len(), 3);
        assert!(
            failures
                .iter()
                .all(|f| f.1[0].contains("is not in the cache"))
        );
    }
}
