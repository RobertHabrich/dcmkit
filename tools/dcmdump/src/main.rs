//! `dcmdump` — print the elements of a Part-10 DICOM file.
//!
//! Usage: `dcmdump <file.dcm>`.

use std::process::ExitCode;

use dicom_core::Vr;
use dicom_encoding::DataElement;
use dicom_object::DicomFile;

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

/// Renders a file's File Meta group and data set as a human-readable listing.
fn format_file(file: &DicomFile) -> String {
    let mut out = String::from("# File Meta Information\n");
    for element in file.meta.elements() {
        out.push_str(&format_element(element));
        out.push('\n');
    }
    out.push_str("# Data Set\n");
    for element in &file.dataset {
        out.push_str(&format_element(element));
        out.push('\n');
    }
    out
}

fn format_element(element: &DataElement) -> String {
    format!(
        "{} {} #{:<6} {}",
        element.tag,
        element.vr.code(),
        element.value.len(),
        preview(element.vr, &element.value),
    )
}

/// A short, human-readable rendering of a value: text VRs as a string, others as a byte count.
fn preview(vr: Vr, value: &[u8]) -> String {
    if is_textual(vr) {
        let text = String::from_utf8_lossy(value);
        format!("[{}]", text.trim_end_matches(['\0', ' ']))
    } else {
        format!("<{} bytes>", value.len())
    }
}

/// Returns `true` for VRs whose values are human-readable text worth previewing as a string.
const fn is_textual(vr: Vr) -> bool {
    matches!(
        vr,
        Vr::Ae
            | Vr::As
            | Vr::Cs
            | Vr::Da
            | Vr::Ds
            | Vr::Dt
            | Vr::Is
            | Vr::Lo
            | Vr::Lt
            | Vr::Pn
            | Vr::Sh
            | Vr::St
            | Vr::Tm
            | Vr::Uc
            | Vr::Ui
            | Vr::Ur
            | Vr::Ut
    )
}

#[cfg(test)]
mod tests {
    use super::format_file;
    use dicom_core::{Tag, Vr};
    use dicom_encoding::DataElement;
    use dicom_object::{DataSet, DicomFile, FileMeta};

    #[test]
    fn formats_meta_and_dataset_elements() {
        // Covers: REQ-TOOL-0001
        let mut meta = DataSet::new();
        meta.insert(DataElement::new(
            Tag::new(0x0002, 0x0010),
            Vr::Ui,
            b"1.2.840.10008.1.2.1\0".to_vec(),
        ));
        let mut dataset = DataSet::new();
        dataset.insert(DataElement::new(
            Tag::new(0x0010, 0x0010),
            Vr::Pn,
            b"DOE^JOHN".to_vec(),
        ));
        dataset.insert(DataElement::new(
            Tag::new(0x7FE0, 0x0010),
            Vr::Ow,
            vec![0xAB; 4],
        ));

        let text = format_file(&DicomFile::new(FileMeta::new(meta), dataset));

        assert!(text.contains("# File Meta Information"));
        assert!(text.contains("(0002,0010) UI"));
        assert!(text.contains("[1.2.840.10008.1.2.1]"));
        assert!(text.contains("# Data Set"));
        assert!(text.contains("(0010,0010) PN"));
        assert!(text.contains("[DOE^JOHN]"));
        assert!(text.contains("(7FE0,0010) OW"));
        assert!(text.contains("<4 bytes>"));
    }
}
