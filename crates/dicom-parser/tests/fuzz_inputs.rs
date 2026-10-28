//! Replays the fuzzers' inputs as ordinary tests (REQ-PARSE-0006): the committed seeds
//! (`fuzz/seeds/`) and every reproducer of a fixed fuzzer finding (`fuzz/regressions/`), under
//! the same checks the fuzz targets apply (`fuzz/src/lib.rs`), so a finding stays fixed without
//! a nightly toolchain or libFuzzer.

use std::path::{Path, PathBuf};

use dicom_parser::{Limits, ReadOptions, WriteOptions, read_file, read_file_with, write_file};

/// The inflated-size limit the fuzzers read with, small enough to keep each run cheap.
const FUZZ_MAX_INFLATED_LEN: usize = 16 * 1024 * 1024;

/// The checks of `fuzz/src/lib.rs`, kept in step with them: under every combination of
/// options, reading never panics; an error's offset lies within the input or, for a deflated
/// data set, within what it may inflate to; and a file that reads and that the writer accepts
/// reads back.
fn check(bytes: &[u8]) {
    for allow_raw in [false, true] {
        for strict in [false, true] {
            let options = ReadOptions::new()
                .with_allow_raw(allow_raw)
                .with_strict(strict)
                .with_limits(Limits::new().with_max_inflated_len(FUZZ_MAX_INFLATED_LEN));
            match read_file_with(bytes, options) {
                Err(error) => {
                    let bound = bytes.len().max(FUZZ_MAX_INFLATED_LEN);
                    assert!(
                        error.offset() <= u64::try_from(bound).expect("fits"),
                        "{error:?} points past the input"
                    );
                }
                Ok(file) => {
                    let Some(ts) = file.meta.transfer_syntax() else {
                        continue;
                    };
                    if let Ok(written) = write_file(&file, ts, WriteOptions::new())
                        && let Err(error) = read_file(&written)
                    {
                        panic!("written back, it does not read: {error:?}");
                    }
                }
            }
        }
    }
}

fn fuzz_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz")
        .join(name)
}

/// The regular files directly in `dir`, sorted; none if it does not exist.
fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "dcm"))
        .collect();
    files.sort();
    files
}

#[test]
fn every_seed_reads_and_passes_the_fuzz_checks() {
    // Covers: REQ-PARSE-0006
    let seeds = files(&fuzz_dir("seeds"));
    assert!(
        seeds.len() >= 10,
        "seeds missing: run `cargo xtask fuzz-seeds`"
    );
    for path in seeds {
        let bytes = std::fs::read(&path).expect("readable");
        let raw = ReadOptions::new().with_allow_raw(true);
        if let Err(error) = read_file_with(&bytes, raw) {
            panic!("seed {} does not read: {error:?}", path.display());
        }
        check(&bytes);
    }
}

#[test]
fn every_fuzzer_finding_stays_fixed() {
    // Covers: REQ-PARSE-0006
    for path in files(&fuzz_dir("regressions")) {
        let bytes = std::fs::read(&path).expect("readable");
        check(&bytes);
    }
}
