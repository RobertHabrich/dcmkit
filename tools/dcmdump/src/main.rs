//! `dcmdump` — print the elements of a DICOM file.
//!
//! Usage: `dcmdump <file.dcm>`. A Part-10 file is read as such; input without the Part-10 header
//! is read as a bare data set whose encoding is inferred, as DCMTK's `dcmdump` does by default.
//! Departures from the encoding rules that reading accepted, such as odd value lengths, are
//! reported on stderr as warnings.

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
            // On stderr, so the listing itself stays comparable with DCMTK's.
            for warning in &file.warnings {
                eprintln!("dcmdump: warning: {warning}");
            }
            print!("{}", format_file(&file));
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("dcmdump: {err}");
            ExitCode::FAILURE
        }
    }
}
