//! `dcmdump` — print the elements of a DICOM file.
//!
//! Usage: `dcmdump <file.dcm>`. A Part-10 file is read as such; input without the Part-10 header
//! is read as a bare data set whose encoding is inferred, as DCMTK's `dcmdump` does by default.

use std::process::ExitCode;

use dcmdump::format_file;
use dicom_parser::ReadOptions;

fn main() -> ExitCode {
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: dcmdump <file.dcm>");
        return ExitCode::from(2);
    };

    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("dcmdump: cannot read {}: {err}", path.to_string_lossy());
            return ExitCode::FAILURE;
        }
    };

    match dicom_parser::read_file_with(&bytes, ReadOptions::new().with_allow_raw(true)) {
        Ok(file) => {
            print!("{}", format_file(&file));
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("dcmdump: {err}");
            ExitCode::FAILURE
        }
    }
}
