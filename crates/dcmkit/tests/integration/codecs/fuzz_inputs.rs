//! Replays the inputs of the fuzz targets `codec`, `jpeg_xl`, `transcode` and `encapsulate` as ordinary tests:
//! the committed seeds, and every reproducer of a fixed finding (`fuzz/regressions/<target>-*`),
//! under the checks the targets apply, so that a finding stays fixed without a nightly toolchain or
//! libFuzzer. And that the seeds reach what they are for: a codec without one is a failure here.

use std::path::{Path, PathBuf};

use dcmkit::dictionary;
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::fuzz_seeds::checks::{
    Header, Image, UNCOMPRESSED, code_of, codec, decodable, encapsulate, jpeg_xl, limit, registry,
    transcode,
};
use super::fuzz_seeds::{Seed, codec_seeds, encapsulate_seeds, transcode_seeds};
use super::jpeg_dct_encoder::seeds as dct_seeds;
use super::jpeg_encoder::seeds as lossless_seeds;

/// Every how many seeds one is checked: under Miri, all of them take a quarter of an hour, and the
/// tests of the codecs run there as well. What needs them all is not asked there.
const STEP: usize = if cfg!(miri) { 7 } else { 1 };

fn fuzz_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz")
        .join(name)
}

/// The files in `dir`, each with its name, sorted.
fn files(dir: &str) -> Vec<Seed> {
    let entries = std::fs::read_dir(fuzz_dir(dir)).unwrap_or_else(|error| panic!("{dir}: {error}"));
    let mut files: Vec<Seed> = entries
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, std::fs::read(entry.path()).unwrap())
        })
        .collect();
    files.sort();
    files
}

/// The reproducers of the findings of `target`.
fn regressions(target: &str) -> Vec<Seed> {
    let mut files = files("regressions");
    files.retain(|(name, _)| {
        let rest = name.strip_prefix(target);
        rest.is_some_and(|rest| rest.starts_with('-'))
    });
    files
}

/// Checks that the files in `dir` are `seeds`, and gives them. Those of JPEG 2000, whose names start with
/// `jpeg2000-`, are given as they are under Miri, which takes minutes to make them with `openjp2`. Those
/// of JPEG XL, whose names start with `jpegxl-`, are left out without the feature, as nothing decodes them.
fn committed(dir: &str, mut seeds: Vec<Seed>) -> Vec<Seed> {
    seeds.sort();
    let names =
        |seeds: &[Seed]| -> Vec<String> { seeds.iter().map(|(name, _)| name.clone()).collect() };
    let mut files = files(dir);
    if cfg!(not(feature = "jpeg-xl")) {
        files.retain(|(name, _)| !name.starts_with("jpegxl-"));
    }
    if cfg!(miri) {
        let not_made = files
            .iter()
            .filter(|(name, _)| name.starts_with("jpeg2000-"));
        seeds.extend(not_made.cloned());
        seeds.sort();
    }
    assert_eq!(names(&files), names(&seeds), "run `cargo xtask fuzz-seeds`");
    for ((name, file), (_, seed)) in files.iter().zip(&seeds) {
        assert!(file == seed, "{name}: run `cargo xtask fuzz-seeds`");
    }
    seeds
}

/// A codec that is added needs a seed that decodes, beside those there are.
// Covers: REQ-CODEC-0004, REQ-CODEC-0006
#[test]
fn every_codec_has_a_seed_that_decodes() {
    let mut decoded = Vec::new();
    for (name, input) in committed("seeds-codec", codec_seeds())
        .into_iter()
        .step_by(STEP)
    {
        let outcome = codec::check(&input);
        let expected = if name.ends_with("ends-early.bin") {
            codec::Outcome::Filled
        } else {
            codec::Outcome::Decoded
        };
        assert_eq!(outcome, expected, "{name}");
        if outcome == codec::Outcome::Decoded {
            decoded.push(codec::Input::parse(&input).transfer_syntax_uid);
        }
    }
    assert!(!decodable().is_empty());
    if STEP > 1 {
        return;
    }
    for uid in decodable() {
        assert!(decoded.contains(uid), "no seed of {uid} decodes");
    }
}

/// Those to RLE Lossless give back the samples exactly, as every lossless one.
// Covers: REQ-CODEC-0005, REQ-CODEC-0011
#[test]
fn every_transfer_syntax_has_a_seed_that_is_converted_from_and_to_it() {
    let (mut from, mut to) = (Vec::new(), Vec::new());
    for (name, input) in committed("seeds-transcode", transcode_seeds())
        .into_iter()
        .step_by(STEP)
    {
        let outcome = transcode::check(&input);
        assert_eq!(outcome, transcode::Outcome::Converted, "{name}");
        let input = transcode::Input::parse(&input);
        // Without a change of the transfer syntax, no codec is asked.
        if input.from != input.to {
            from.push(input.from.uid());
            to.push(input.to.uid());
        }
    }
    if STEP > 1 {
        return;
    }
    let uncompressed = UNCOMPRESSED.map(|(_, syntax)| syntax.uid());
    for uid in decodable().iter().chain(&uncompressed) {
        assert!(from.contains(uid), "no seed is converted from {uid}");
    }
    for uid in transcode::compressed() {
        assert!(
            registry().is_lossy(uid).is_none() || to.contains(uid),
            "no seed is converted to {uid}"
        );
    }
}

// Covers: REQ-CODEC-0013
#[test]
fn every_jpeg_seed_is_encapsulated_as_it_should() {
    for (name, input) in committed("seeds-encapsulate", encapsulate_seeds())
        .into_iter()
        .step_by(STEP)
    {
        let outcome = encapsulate::check(&input);
        assert_eq!(outcome, encapsulate::Outcome::Decoded, "{name}");
    }
    for (name, input) in [lossless_seeds(), dct_seeds()]
        .concat()
        .into_iter()
        .step_by(STEP)
    {
        let refused = name.contains("early") || name.contains("two-components");
        let expected = if refused {
            encapsulate::Outcome::Refused
        } else {
            encapsulate::Outcome::Decoded
        };
        assert_eq!(encapsulate::check(&input), expected, "{name}");
    }
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0011, REQ-CODEC-0013
#[test]
fn every_fuzzer_finding_stays_fixed() {
    for (name, input) in regressions("codec") {
        let _ = codec::check(&input);
        // Another byte stands for another transfer syntax once a codec is added.
        let code = input.first().copied().unwrap_or(0);
        let named = decodable().iter().any(|uid| code_of(uid) == code);
        assert!(
            named,
            "{name}: byte 0 names no transfer syntax with a codec"
        );
    }
    for (name, input) in regressions("jpeg_xl") {
        let names_it = jpeg_xl::check(&input).is_some();
        assert!(
            names_it,
            "{name}: byte 0 names no transfer syntax of JPEG XL"
        );
    }
    for (name, input) in regressions("transcode") {
        let _ = transcode::check(&input);
        for at in 0..2 {
            let code = input.get(at).copied().unwrap_or(0);
            let known = transcode::code_of_syntax(transcode::syntax(code)) == code;
            assert!(known, "{name}: byte {at} names no transfer syntax");
        }
    }
    for (_, input) in regressions("encapsulate") {
        let _ = encapsulate::check(&input);
    }
}

/// A reproducer with another name, or another extension in the case of the reader and of `net`, would
/// be replayed by no test.
#[test]
fn every_reproducer_is_named_after_its_target() {
    let targets = [
        ("read_file", "dcm"),
        ("structured", "dcm"),
        ("net", "bin"),
        ("codec", "bin"),
        ("jpeg_xl", "bin"),
        ("transcode", "bin"),
        ("encapsulate", "jpg"),
    ];
    for (name, _) in files("regressions") {
        let named = targets.iter().any(|(target, extension)| {
            let rest = name.strip_prefix(target);
            let rest = rest.and_then(|rest| rest.strip_suffix(extension));
            rest.is_some_and(|rest| rest.starts_with('-') && rest.ends_with('.'))
        });
        assert!(
            named || name == "README.md",
            "{name}: fuzz/regressions/README.md has the names"
        );
    }
}

/// The byte that names a transfer syntax is no other's: if a codec is added whose UID ends like that of
/// another, it needs a byte apart.
#[test]
fn every_transfer_syntax_has_a_byte_of_its_own() {
    let uids = transcode::compressed().iter().chain(decodable());
    let mut uids: Vec<&str> = uids.copied().collect();
    uids.sort_unstable();
    uids.dedup();
    let mut codes: Vec<u8> = uids.iter().map(|uid| code_of(uid)).collect();
    codes.extend(UNCOMPRESSED.map(|(code, _)| code));
    codes.sort_unstable();
    let count = codes.len();
    codes.dedup();
    assert_eq!(codes.len(), count, "two of {uids:?} have the same byte");
    for uid in uids {
        assert!(dictionary::transfer_syntax(uid).is_some());
        assert_eq!(transcode::syntax(code_of(uid)).uid(), uid);
    }
    for (code, syntax) in UNCOMPRESSED {
        assert_eq!(transcode::syntax(code), syntax);
    }
}

/// Of the targets `codec` and `transcode`, each of which stays within tighter limits than JPEG XL does. By
/// what they do with a codestream of it, whatever the first byte is, also one that names no transfer syntax.
#[cfg(feature = "jpeg-xl")]
#[test]
fn the_other_targets_leave_out_all_that_they_take_for_jpeg_xl() {
    if cfg!(miri) {
        return;
    }
    let seed = |seeds: Vec<Seed>, name: &str| {
        let (_, input) = seeds.into_iter().find(|(known, _)| known == name).unwrap();
        input
    };
    // In which any bytes are a frame.
    let uncompressed = dictionary::uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;
    let mut input = seed(codec_seeds(), "jpegxl-gray-8.bin");
    let mut left_out = [0; 2];
    for code in 0..=u8::MAX {
        input[0] = code;
        if codec::Input::parse(&input).transfer_syntax_uid == uncompressed {
            assert!(!jpeg_xl::in_codec(&input), "{code}");
            continue;
        }
        let is_decoded = codec::check(&input) == codec::Outcome::Decoded;
        assert_eq!(jpeg_xl::in_codec(&input), is_decoded, "{code}");
        left_out[0] += usize::from(is_decoded);
    }
    let mut input = seed(transcode_seeds(), "jpegxl-gray-8-to-jpeg-ls-lossless.bin");
    // To an uncompressed transfer syntax, which is none of the sources that stay as they are here.
    input[1] = 244;
    for code in (0..=u8::MAX).filter(|code| !(240..=244).contains(code)) {
        input[0] = code;
        let syntax = transcode::syntax(code).uid();
        if syntax == uncompressed {
            assert!(!jpeg_xl::in_transcode(&input), "{code}");
            continue;
        }
        let is_converted = transcode::check(&input) == transcode::Outcome::Converted;
        assert_eq!(
            jpeg_xl::in_transcode(&input),
            is_converted,
            "{code}: {syntax}"
        );
        left_out[1] += usize::from(is_converted);
    }
    // More than the three bytes that name one.
    assert!(left_out.iter().all(|number| *number > 3), "{left_out:?}");
}

#[test]
fn the_limits_go_from_64_bytes_to_4_mib() {
    assert_eq!(limit(0), 64);
    assert_eq!(limit(0x43), 4096);
    assert_eq!(limit(u8::MAX), 4 * 1024 * 1024);
}

/// The seeds of a target, few of them where each run takes long.
fn some(seeds: Vec<Seed>) -> Vec<Vec<u8>> {
    let seeds = seeds.into_iter().map(|(_, input)| input);
    seeds.step_by(STEP).collect()
}

/// One of `seeds` with a few bytes changed, and perhaps cut short; or any bytes.
fn inputs(seeds: Vec<Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
    let damaged = (
        select(seeds),
        vec((any::<Index>(), any::<u8>()), 0..5),
        proptest::option::weighted(0.2, any::<Index>()),
    );
    let damaged = damaged.prop_map(|(mut input, damage, cut)| {
        for (at, byte) in damage {
            let at = at.index(input.len());
            input[at] = byte;
        }
        if let Some(cut) = cut {
            input.truncate(cut.index(input.len()));
        }
        input
    });
    prop_oneof![9 => damaged, 1 => vec(any::<u8>(), 0..80)]
}

proptest! {
    #![proptest_config(proptest_config(256, 2))]

    // Covers: REQ-CODEC-0004
    #[test]
    fn any_input_passes_the_checks_of_codec(input in inputs(some(codec_seeds()))) {
        let _ = codec::check(&input);
    }

    /// Which takes only those of JPEG XL.
    // Covers: REQ-CODEC-0009
    #[test]
    fn any_input_passes_the_checks_of_jpeg_xl(input in inputs(some(codec_seeds()))) {
        prop_assert_eq!(jpeg_xl::check(&input).is_some(), jpeg_xl::in_codec(&input));
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn any_input_passes_the_checks_of_transcode(input in inputs(some(transcode_seeds()))) {
        let _ = transcode::check(&input);
    }

    // Covers: REQ-CODEC-0013
    #[test]
    fn any_input_passes_the_checks_of_encapsulate(input in inputs(some(encapsulate_seeds()))) {
        let _ = encapsulate::check(&input);
    }

    /// Whatever the bytes, the attributes an input has can be read as such: the flags that ask for
    /// others left out, they are written back.
    #[test]
    fn an_image_is_written_as_it_is_read(bytes in any::<[u8; Image::LEN]>()) {
        let mut bytes = bytes;
        bytes[0] &= 0x3F;
        let (header, _) = Header::split(&bytes, Image::LEN);
        let image = Image::read(&header, 0);
        let written = image.to_bytes();
        let (header, _) = Header::split(&written, Image::LEN);
        prop_assert_eq!(Image::read(&header, 0), image);
    }
}
