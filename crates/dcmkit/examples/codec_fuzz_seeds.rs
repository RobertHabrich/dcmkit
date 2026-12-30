//! Writes the seed inputs of the fuzz targets of the codecs into directories below the one given
//! (`fuzz/` by convention, via `cargo xtask fuzz-seeds`): `seeds-codec/`, `seeds-transcode/` and
//! `seeds-encapsulate/`, as `codecs/fuzz_seeds.rs` of the integration tests has them. Each is checked
//! as its target checks it before it is written.
//!
//! Usage: `cargo run -p dcmkit --features jpeg2000 --example codec_fuzz_seeds -- <dir>`. The codestreams of
//! `seeds-jpeg/`, which `encapsulate` takes as well, have an example of their own, `jpeg_fuzz_seeds`.

use std::path::{Path, PathBuf};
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

#[allow(
    dead_code,
    reason = "shared with the tests of the decoder, which use the rest"
)]
#[path = "../tests/integration/codecs/jpeg_ls_encoder.rs"]
mod jpeg_ls_encoder;

#[allow(
    dead_code,
    reason = "shared with the tests of the decoder, which use the rest"
)]
#[path = "../tests/integration/codecs/jpeg2000_encoder.rs"]
mod jpeg2000_encoder;

#[path = "../tests/integration/codecs/fuzz_seeds.rs"]
mod fuzz_seeds;

use fuzz_seeds::{Seed, checks};

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: codec_fuzz_seeds <dir>");
        return ExitCode::from(2);
    };
    let check_codec = |input: &[u8]| {
        let _ = checks::codec::check(input);
    };
    let check_transcode = |input: &[u8]| {
        let _ = checks::transcode::check(input);
    };
    let check_encapsulate = |input: &[u8]| {
        let _ = checks::encapsulate::check(input);
    };
    let written = write(
        &dir.join("seeds-codec"),
        fuzz_seeds::codec_seeds(),
        check_codec,
    )
    .and_then(|()| {
        let seeds = fuzz_seeds::transcode_seeds();
        write(&dir.join("seeds-transcode"), seeds, check_transcode)
    })
    .and_then(|()| {
        let seeds = fuzz_seeds::encapsulate_seeds();
        write(&dir.join("seeds-encapsulate"), seeds, check_encapsulate)
    });
    if let Err(message) = written {
        eprintln!("codec_fuzz_seeds: {message}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn write(dir: &Path, seeds: Vec<Seed>, check: impl Fn(&[u8])) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    for (name, input) in seeds {
        check(&input);
        let path = dir.join(name);
        std::fs::write(&path, input)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    }
    Ok(())
}
