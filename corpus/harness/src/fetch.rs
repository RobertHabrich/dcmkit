//! `fetch`: download each listed file from its pinned source, unpack it, verify its SHA-256 and
//! store it content-addressed (ADR 0001 §3).
//!
//! Transport is the system `curl`, and archives are unpacked by the system `tar`: both ship with
//! the CI images, macOS and Windows 10+, and keep an HTTP and TLS stack out of the build.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use sha2::{Digest as _, Sha256};

use crate::manifest::{Entry, Manifest, Source};

/// Concurrent downloads.
const WORKERS: usize = 8;

/// The path a file with content hash `sha256` is cached at.
pub fn cached(dir: &Path, sha256: &str) -> PathBuf {
    dir.join(sha256)
}

/// SHA-256 of `bytes`, as 64 lowercase hex digits.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Fetches every file of `manifest` selected by `wanted` and missing from `dir`. Returns the
/// number fetched, or every failure.
pub fn run(
    manifest: &Manifest,
    dir: &Path,
    wanted: impl Fn(&Entry) -> bool,
) -> Result<usize, Vec<String>> {
    std::fs::create_dir_all(dir).map_err(|e| vec![format!("{}: {e}", dir.display())])?;
    let pending: Vec<&Entry> = manifest
        .files
        .iter()
        .filter(|entry| wanted(entry) && !is_cached(dir, &entry.sha256))
        .collect();
    if pending.is_empty() {
        return Ok(0);
    }
    eprintln!("fetching {} file(s) into {}", pending.len(), dir.display());

    // Archives first, once each, so that their members can be extracted in parallel.
    let mut errors = Vec::new();
    for (name, source) in &manifest.sources {
        if pending.iter().any(|e| &e.source == name)
            && let Err(e) = fetch_archive(source, dir)
        {
            errors.push(format!("source {name}: {e}"));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let next = AtomicUsize::new(0);
    let errors = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(entry) = pending.get(i) else { break };
                    let source = &manifest.sources[&entry.source];
                    if let Err(e) = fetch_file(entry, source, dir) {
                        errors
                            .lock()
                            .expect("no worker panics while holding the lock")
                            .push(format!("{}: {e}", entry.id));
                    }
                }
            });
        }
    });
    let mut errors = errors.into_inner().expect("workers have finished");
    if errors.is_empty() {
        Ok(pending.len())
    } else {
        errors.sort();
        Err(errors)
    }
}

/// Whether the cache holds the file, verified by hash (a corrupt cache entry is fetched again).
fn is_cached(dir: &Path, sha256: &str) -> bool {
    std::fs::read(cached(dir, sha256)).is_ok_and(|bytes| sha256_hex(&bytes) == sha256)
}

fn fetch_file(entry: &Entry, source: &Source, dir: &Path) -> Result<(), String> {
    let bytes = match &source.archive {
        Some(archive) => extract_member(&archive_path(dir, &archive.sha256), &entry.path)?,
        None => download(source, &entry.path)?,
    };
    let bytes = if entry.path.ends_with(".zst") {
        unzstd(&bytes)?
    } else {
        bytes
    };
    let actual = sha256_hex(&bytes);
    if actual != entry.sha256 {
        return Err(format!(
            "sha256 mismatch: manifest {}, fetched {actual}",
            entry.sha256
        ));
    }
    store(dir, &entry.sha256, &bytes)
}

fn archive_path(dir: &Path, sha256: &str) -> PathBuf {
    dir.join("archives").join(sha256)
}

fn fetch_archive(source: &Source, dir: &Path) -> Result<(), String> {
    let Some(archive) = &source.archive else {
        return Ok(());
    };
    let path = archive_path(dir, &archive.sha256);
    if std::fs::read(&path).is_ok_and(|b| sha256_hex(&b) == archive.sha256) {
        return Ok(());
    }
    let bytes = download(source, &archive.path)?;
    let actual = sha256_hex(&bytes);
    if actual != archive.sha256 {
        return Err(format!(
            "archive sha256 mismatch: manifest {}, fetched {actual}",
            archive.sha256
        ));
    }
    std::fs::create_dir_all(dir.join("archives")).map_err(|e| e.to_string())?;
    store(&dir.join("archives"), &archive.sha256, &bytes)
}

/// Downloads `path` from the source's URL, then each mirror in turn.
fn download(source: &Source, path: &str) -> Result<Vec<u8>, String> {
    let mut failures = Vec::new();
    for template in std::iter::once(&source.url).chain(&source.mirrors) {
        let url = expand(template, source.commit.as_deref(), path);
        match curl(&url) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => failures.push(format!("{url}: {e}")),
        }
    }
    Err(failures.join("; "))
}

fn expand(template: &str, commit: Option<&str>, path: &str) -> String {
    let url = template.replace("{path}", &encode_path(path));
    match commit {
        Some(commit) => url.replace("{commit}", commit),
        None => url,
    }
}

/// Percent-encodes the characters of a file name that are not safe in a URL path. Names in the
/// corpus include `+` (pydicom's `SC_rgb_dcmtk_+eb+cr.dcm`), which a server would read as a
/// space in some positions.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn curl(url: &str) -> Result<Vec<u8>, String> {
    let output = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--retry", "3", "--retry-delay", "2", "--max-time", "600"])
        .arg(url)
        .output()
        .map_err(|e| format!("cannot run curl: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// One member of a tar archive (compression detected by `tar`), without unpacking the rest.
///
/// Run from the archive's directory with a bare file name: GNU tar reads `C:/…` as a remote
/// `host:path`.
fn extract_member(archive: &Path, member: &str) -> Result<Vec<u8>, String> {
    let (Some(dir), Some(name)) = (archive.parent(), archive.file_name()) else {
        return Err(format!("{}: not a file path", archive.display()));
    };
    let output = Command::new("tar")
        .current_dir(dir)
        .arg("-xOf")
        .arg(name)
        .arg(member)
        .output()
        .map_err(|e| format!("cannot run tar: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(format!(
            "tar: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn unzstd(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder =
        ruzstd::decoding::StreamingDecoder::new(bytes).map_err(|e| format!("zstd: {e}"))?;
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("zstd: {e}"))?;
    Ok(out)
}

/// Writes `bytes` to `dir/<sha256>` through a temporary name, so a crash never leaves a partial
/// file under the final name.
fn store(dir: &Path, sha256: &str, bytes: &[u8]) -> Result<(), String> {
    let part = dir.join(format!("{sha256}.part"));
    std::fs::write(&part, bytes).map_err(|e| format!("{}: {e}", part.display()))?;
    std::fs::rename(&part, cached(dir, sha256)).map_err(|e| format!("{}: {e}", part.display()))
}

#[cfg(test)]
mod tests {
    use super::{encode_path, expand, sha256_hex};

    #[test]
    fn hashes_as_lowercase_hex() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn expands_templates_and_encodes_unsafe_characters() {
        assert_eq!(
            expand(
                "https://example.org/{commit}/data/{path}",
                Some("abc"),
                "REF/SC_rgb_dcmtk_+eb+cr.dcm"
            ),
            "https://example.org/abc/data/REF/SC_rgb_dcmtk_%2Beb%2Bcr.dcm"
        );
        assert_eq!(encode_path("a b"), "a%20b");
    }
}
