//! `dcmdump` — print the elements of a Part-10 DICOM file.
//!
//! Usage: `dcmdump <file.dcm>`.

use std::process::ExitCode;

use dcmdump::format_file;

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

    match dicom_parser::read_file(&bytes) {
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
