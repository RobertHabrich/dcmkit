//! Replays the fuzzers' inputs as ordinary tests (REQ-PARSE-0006, REQ-PARSE-0012): the
//! committed seeds (`fuzz/seeds/`) and every reproducer of a fixed fuzzer finding
//! (`fuzz/regressions/`), under the same checks the fuzz targets apply (`fuzz/src/lib.rs`), so a
//! finding stays fixed without a nightly toolchain or libFuzzer.

use std::path::{Path, PathBuf};

use dcmkit::parser::{
    Limits, ReadOptions, WriteOptions, read_file, read_file_recovering, read_file_with, write_file,
};

/// The inflated-size limit the fuzzers read with, small enough to keep each run cheap.
const FUZZ_MAX_INFLATED_LEN: usize = 16 * 1024 * 1024;

/// The checks of `fuzz/src/lib.rs`, kept in step with them: under every combination of
/// options, plain and recovering reads never panic; the offset of an error or a diagnostic lies
/// within the input or, for a deflated data set, within what it may inflate to; a recovering
/// read fails only as a plain read does, and on input that reads it finds no defect and the same
/// file; and a file that reads, in whole or in part, and that the writer accepts, reads back.
fn check(bytes: &[u8]) {
    let bound = u64::try_from(bytes.len().max(FUZZ_MAX_INFLATED_LEN)).expect("fits");
    for allow_raw in [false, true] {
        for strict in [false, true] {
            let options = ReadOptions::new()
                .with_allow_raw(allow_raw)
                .with_strict(strict)
                .with_limits(Limits::new().with_max_inflated_len(FUZZ_MAX_INFLATED_LEN));
            let plain = read_file_with(bytes, options);
            if let Err(error) = &plain {
                assert!(error.offset() <= bound, "{error:?} points past the input");
            }
            // The file read, in whole or in part, to write back.
            let mut file = match (read_file_recovering(bytes, options), &plain) {
                (Err(error), plain) => {
                    assert_eq!(
                        plain.as_ref().err(),
                        Some(&error),
                        "recovering fails where reading does not"
                    );
                    continue;
                }
                (Ok(read), Ok(file)) => {
                    assert!(
                        read.diagnostics.is_empty() && read.is_complete(),
                        "defects found in input that reads: {:?}",
                        read.diagnostics
                    );
                    assert_eq!(&read.file, file, "recovering reads it differently");
                    assert!(
                        file.meta.elements().unread_from().is_none()
                            && file.dataset.unread_from().is_none(),
                        "read whole, but marked"
                    );
                    read.file
                }
                (Ok(read), Err(error)) => {
                    assert!(!read.diagnostics.is_empty(), "no diagnostic of {error:?}");
                    for diagnostic in &read.diagnostics {
                        assert!(
                            diagnostic.offset <= bound,
                            "{diagnostic} points past the input"
                        );
                    }
                    assert!(
                        read.stopped_at.is_none_or(|at| at <= bound),
                        "stopped past the input, at {:?}",
                        read.stopped_at
                    );
                    let meta = read.file.meta.elements();
                    assert_eq!(
                        meta.unread_from()
                            .or(read.file.dataset.unread_from())
                            .is_some(),
                        !read.is_complete(),
                        "a read cut short is marked, and no other"
                    );
                    read.file
                }
            };
            let Some(ts) = file.meta.transfer_syntax() else {
                continue;
            };
            let meta = file.meta.elements();
            if meta.unread_from().or(file.dataset.unread_from()).is_some() {
                assert!(
                    write_file(&file, ts, WriteOptions::new())
                        .map(|written| written.bytes)
                        .is_err(),
                    "a file read in part is written"
                );
                file.clear_unread();
            }
            if let Ok(written) =
                write_file(&file, ts, WriteOptions::new()).map(|written| written.bytes)
                && let Err(error) = read_file(&written)
            {
                panic!("written back, it does not read: {error:?}");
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
