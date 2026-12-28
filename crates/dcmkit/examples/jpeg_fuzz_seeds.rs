//! Writes the seed codestreams of JPEG for the fuzz target of the codecs into a directory
//! (`fuzz/seeds-jpeg/` by convention, via `cargo xtask fuzz-seeds`). They are the output of the
//! encoders of this repository's tests, so committing them vendors nothing
//! (docs/decisions/0001-conformance-corpus.md).
//!
//! Usage: `cargo run -p dcmkit --example jpeg_fuzz_seeds -- <dir>`.

use std::path::PathBuf;
use std::process::ExitCode;

#[allow(
    dead_code,
    reason = "shared with the tests of the decoder, which use the rest"
)]
#[path = "../tests/integration/codecs/jpeg_encoder.rs"]
mod jpeg_encoder;

#[allow(
    dead_code,
    reason = "shared with the tests of the decoder, which use the rest"
)]
#[path = "../tests/integration/codecs/jpeg_dct_encoder.rs"]
mod jpeg_dct_encoder;

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: jpeg_fuzz_seeds <dir>");
        return ExitCode::from(2);
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("jpeg_fuzz_seeds: cannot create {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    for (name, bytes) in [jpeg_encoder::seeds(), jpeg_dct_encoder::seeds()].concat() {
        let path = dir.join(name);
        if let Err(e) = std::fs::write(&path, bytes) {
            eprintln!("jpeg_fuzz_seeds: cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
