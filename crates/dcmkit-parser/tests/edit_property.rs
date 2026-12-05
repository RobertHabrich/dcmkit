//! Minimal-change editing, property-tested (REQ-PARSE-0014): a random edit — replace, remove,
//! insert, at any depth, of the data set or the File Meta Information — of a real file changes
//! only the element edited and the length fields enclosing it, by exactly the change in size;
//! several edits at once change each length they share by the sum of theirs; and with no edit, or
//! an edit that changes nothing, the file comes back byte for byte.
//!
//! The files are the fuzzers' committed seeds (`fuzz/seeds/`), which cover every encoding the
//! reader handles, and the conformance corpus where its cache is found: `$CORPUS_DIR`, or else
//! `target/corpus` of this checkout. A worktree's own `target/corpus` is normally empty, and a
//! missing cache is no failure — the test then edits the seeds only, says so on stderr, and
//! passes — so the corpus is exercised only with `CORPUS_DIR` set (e.g. to the main checkout's
//! `target/corpus`) or in the checkout that holds the cache (`cargo xtask corpus fetch`). The
//! corpus harness (`cargo xtask corpus test`) edits every corpus file with the same oracle, with
//! draws seeded by each file's hash. Each file may be taken with non-conformant encodings injected
//! first: an unexpected VR, an odd value length.
//!
//! The check is `dcmkit-edit-oracle`'s, which does not trust the editor: it walks input and output
//! with the token reader itself, works out which length fields enclose the edit, and compares the
//! bytes.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use dcmkit_edit_oracle::{Draw, is_part10, no_edit, run, run_many};
use proptest::prelude::*;
use proptest::sample::Index;

/// Corpus files larger than this are left out, to keep a case quick.
const MAX_CORPUS_FILE: u64 = 2 * 1024 * 1024;

// ---- The files -------------------------------------------------------------------------------

/// The committed seeds, whole: every Part-10 one.
static SEEDS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}; run `cargo xtask fuzz-seeds`", dir.display()))
        .map(|entry| entry.expect("listed").path())
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| std::fs::read(path).expect("readable"))
        .filter(|bytes| is_part10(bytes))
        .collect()
});

/// The corpus files in the cache, if there is one, up to [`MAX_CORPUS_FILE`]; read when drawn.
static CORPUS: LazyLock<Vec<PathBuf>> = LazyLock::new(|| {
    if cfg!(miri) {
        return Vec::new();
    }
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    let Ok(listing) = std::fs::read_dir(&dir) else {
        eprintln!(
            "no corpus cache at {}: editing the seeds only",
            dir.display()
        );
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = listing
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= MAX_CORPUS_FILE)
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
});

/// File `index` of the pool, seeds first, if it is a Part-10 file.
fn file(index: usize) -> Option<Vec<u8>> {
    let bytes = match index.checked_sub(SEEDS.len()) {
        None => SEEDS[index].clone(),
        Some(corpus) => std::fs::read(&CORPUS[corpus]).ok()?,
    };
    is_part10(&bytes).then_some(bytes)
}

fn pool_len() -> usize {
    SEEDS.len() + CORPUS.len()
}

// ---- The properties --------------------------------------------------------------------------

/// A drawn edit; its indices are `proptest`'s `Index`, as raw `usize`s the oracle scales alike.
fn draw() -> impl Strategy<Value = Draw> {
    (
        0u8..4,
        any::<usize>(),
        prop::collection::vec(any::<u8>(), 0..Draw::VALUE_LENGTHS),
        any::<usize>(),
    )
        .prop_map(|(kind, target, value, tag)| Draw {
            kind,
            target,
            value,
            tag,
        })
}

/// Draws file `file` of the pool and an edit, runs it, and checks the result.
fn run_one(
    file: Index,
    injected: Option<u64>,
    meta: bool,
    draw: &Draw,
) -> Result<(), TestCaseError> {
    let Some(bytes) = self::file(file.index(pool_len())) else {
        return Ok(());
    };
    run(&bytes, injected, meta, draw).map_err(TestCaseError::fail)?;
    Ok(())
}

fn config() -> ProptestConfig {
    let cases = if cfg!(miri) {
        4
    } else if CORPUS.is_empty() {
        256
    } else {
        1024
    };
    ProptestConfig::with_cases(cases)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn a_random_edit_changes_only_its_element_and_the_lengths_enclosing_it(
        file in any::<Index>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run_one(file, None, false, &draw)?;
    }

    #[test]
    fn so_it_does_next_to_injected_non_conformant_encodings(
        file in any::<Index>(),
        seed in any::<u64>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run_one(file, Some(seed), false, &draw)?;
    }

    #[test]
    fn so_does_an_edit_of_the_file_meta_information(
        file in any::<Index>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run_one(file, None, true, &draw)?;
    }

    #[test]
    fn several_edits_at_once_add_up_in_the_lengths_they_share(
        file in any::<Index>(),
        injected in any::<Option<u64>>(),
        meta in prop::bool::weighted(0.2),
        draws in prop::collection::vec(draw(), 2..=4),
    ) {
        // Covers: REQ-PARSE-0014
        let Some(bytes) = self::file(file.index(pool_len())) else {
            return Ok(());
        };
        run_many(&bytes, injected, meta, &draws).map_err(TestCaseError::fail)?;
    }
}

#[test]
fn every_file_comes_back_byte_for_byte_without_edits() {
    // Covers: REQ-PARSE-0014
    for index in 0..pool_len() {
        let Some(bytes) = file(index) else {
            continue;
        };
        if let Err(problem) = no_edit(&bytes) {
            panic!("file {index}: {problem}");
        }
    }
}
