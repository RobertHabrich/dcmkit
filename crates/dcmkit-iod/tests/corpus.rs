//! Every file of the conformance corpus cache, `$CORPUS_DIR` or else `target/corpus` of this
//! checkout, has the IOD its SOP Class implies (REQ-VAL-0002): the SOP Class UID (0008,0016) of
//! its data set, or else the Media Storage SOP Class UID (0002,0002) of its File Meta
//! Information, maps to an IOD when PS3.6 registers it as a current SOP Class, and to none when
//! it is retired (the pinned edition no longer defines its IOD) or private. Without a cache the
//! test says so on stderr and passes.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{UidType, tags, uid};
use dcmkit_iod::iod_for_sop_class;
use dcmkit_object::{Dataset, trim_padding};
use dcmkit_parser::{ReadOptions, read_file_recovering_from};

/// The corpus cache, if there is one.
fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    dir.is_dir().then_some(dir)
}

/// The UID value of `tag` in `dataset`, its padding removed, if it is there and not empty.
fn uid_value(dataset: &Dataset<'_>, tag: Tag) -> Option<String> {
    let bytes = dataset.get(tag)?.value_bytes()?;
    let value = trim_padding(Vr::Ui, bytes)?;
    let value = std::str::from_utf8(value).ok()?;
    (!value.is_empty()).then(|| value.to_owned())
}

/// The SOP Class UID of the file at `path`: `Err` if it does not read as DICOM, `Ok(None)` if it
/// names none.
fn sop_class(path: &Path) -> Result<Option<String>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    // Only the File Meta Information and the data set up to the SOP Class UID are needed.
    let options = ReadOptions::new()
        .with_allow_raw(true)
        .with_defer_values_above(64)
        .with_stop_before(tags::SOP_INSTANCE_UID);
    let read =
        read_file_recovering_from(&mut BufReader::new(file), options).map_err(|e| e.to_string())?;
    Ok(uid_value(&read.file.dataset, tags::SOP_CLASS_UID)
        .or_else(|| uid_value(read.file.meta.elements(), tags::MEDIA_STORAGE_SOP_CLASS_UID)))
}

#[test]
fn every_corpus_file_has_the_iod_of_its_sop_class() {
    // Covers: REQ-VAL-0002
    if cfg!(miri) {
        return;
    }
    let Some(dir) = corpus_dir() else {
        eprintln!("no corpus cache: no corpus file checked");
        return;
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("listable")
        .map(|entry| entry.expect("listed").path())
        .filter(|path| path.is_file())
        .collect();
    paths.sort();

    let (mut mapped, mut without_iod, mut without_sop_class, mut not_dicom) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    for path in &paths {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let name = name.unwrap_or_default();
        let sop_class = match sop_class(path) {
            Ok(Some(sop_class)) => sop_class,
            Ok(None) => {
                without_sop_class += 1;
                continue;
            }
            Err(_) => {
                not_dicom += 1;
                continue;
            }
        };
        let registered = uid(&sop_class).filter(|e| e.kind == UidType::SopClass);
        let iod = iod_for_sop_class(&sop_class);
        match (registered, iod) {
            (Some(entry), Some(_)) if !entry.retired => mapped += 1,
            (Some(entry), None) if !entry.retired => {
                failures.push(format!("{name}: {sop_class} ({}) has no IOD", entry.name));
            }
            (_, None) => without_iod += 1,
            (_, Some(iod)) => failures.push(format!(
                "{name}: {sop_class}, retired or unregistered, maps to {}",
                iod.name
            )),
        }
    }
    eprintln!(
        "{} corpus file(s): {mapped} with the IOD of their SOP Class, {without_iod} of a retired or \
         private SOP Class, {without_sop_class} naming none, {not_dicom} not read as DICOM",
        paths.len()
    );
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(mapped > 0 || paths.is_empty(), "no corpus file has an IOD");
}
