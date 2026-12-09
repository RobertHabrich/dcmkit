//! Resolving the `BulkDataURI` of a DICOM JSON Model document from local files, for
//! `dcmkit conv --from json` (PS3.18 §F.2.6; RFC 3986 §5; RFC 8089).
//!
//! A `BulkDataURI` is a URI (RFC 3986) a server answers with the value of one attribute
//! (PS3.18 §F.2.6). Here nothing is fetched: a relative reference is resolved against a base
//! directory (RFC 3986 §5.2), the JSON document's or the one `--bulk-data-dir` names, and a
//! `file:` URI (RFC 8089) names a local file directly; the whole file is the value. Any other
//! scheme, a reference naming a host, and a path that would name a network share or a device
//! (`//host/share`, `\\host\share`, `\\?\…`), are refused before anything touches the file
//! system, even with `--bulk-data-anywhere`: only local files are read.
//!
//! The file must lie inside the base directory unless `--bulk-data-anywhere` is given. A JSON
//! document can come from elsewhere, and one that named `../../.ssh/id_ed25519` or
//! `file:///etc/shadow` would otherwise copy that file into the DICOM file written from it.
//! Containment is checked twice: by name, with `.` and `..` resolved, before the file system is
//! asked anything; then on the canonical path, so that a symbolic link does not lead out of the
//! directory either. Between that check and the reading there is a window in which someone who
//! can write inside the base directory could swap a component for a symbolic link; checking on
//! open handles instead is not done here.

use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

/// Where the bulk data of a JSON document is read from, and how far it may reach.
#[derive(Debug)]
pub(super) struct BulkData {
    /// The base directory as given, made absolute and with `.` and `..` resolved by name: what
    /// relative references are resolved against.
    base: PathBuf,
    /// The base directory's canonical path, which a file's canonical path must start with.
    canonical_base: PathBuf,
    /// Whether a file outside the base directory may be read (`--bulk-data-anywhere`).
    anywhere: bool,
}

impl BulkData {
    /// Resolves against the directory `base`, reading files only inside it unless `anywhere`.
    ///
    /// # Errors
    /// `base` does not exist, or its path cannot be made absolute.
    pub(super) fn new(base: &Path, anywhere: bool) -> io::Result<Self> {
        let canonical_base = base.canonicalize()?;
        let base = normalize(&std::path::absolute(base)?);
        Ok(Self {
            base,
            canonical_base,
            anywhere,
        })
    }

    /// The value `uri` names: the bytes of the whole file it resolves to.
    ///
    /// # Errors
    /// A message for a URI that is not one this resolves (another scheme, a host, a network or
    /// device path, a query or a fragment, a bad percent-encoding), a file outside the base
    /// directory, or a file that cannot be read.
    pub(super) fn read(&self, uri: &str) -> Result<Vec<u8>, String> {
        let path = self.path(uri)?;
        std::fs::read(&path).map_err(|err| format!("cannot read {}: {err}", path.display()))
    }

    /// The canonical path of the file `uri` names, checked to be inside the base directory
    /// unless anything goes: by name before the file system is asked, then canonically.
    fn path(&self, uri: &str) -> Result<PathBuf, String> {
        let path = normalize(
            &std::path::absolute(self.resolve(uri)?)
                .map_err(|err| format!("cannot resolve {uri}: {err}"))?,
        );
        let outside = || {
            format!(
                "{} is outside the bulk data directory {}; --bulk-data-anywhere reads it",
                path.display(),
                self.base.display()
            )
        };
        if !self.anywhere && !path.starts_with(&self.base) {
            return Err(outside());
        }
        match path.canonicalize() {
            Ok(canonical) if self.anywhere || canonical.starts_with(&self.canonical_base) => {
                Ok(canonical)
            }
            Ok(_) => Err(outside()),
            Err(err) => Err(format!("cannot read {}: {err}", path.display())),
        }
    }

    /// The path `uri` names, before checking where it leads: a relative reference joined to the
    /// base directory (RFC 3986 §5.2), the path of an absolute-path reference or a `file:` URI as
    /// is. Refuses, without touching the file system, what is not a local path.
    fn resolve(&self, uri: &str) -> Result<PathBuf, String> {
        let path = match scheme(uri) {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("file") => file_uri_path(rest)?,
            Some((scheme, _)) => {
                return Err(format!(
                    "the {scheme} scheme is not read: a BulkDataURI is resolved from local \
                     files, as a relative reference or a file: URI"
                ));
            }
            // A network-path reference names a host (RFC 3986 §4.2).
            None if uri.starts_with("//") => {
                return Err(
                    "a reference naming a host is not read: a BulkDataURI is resolved \
                     from local files"
                        .to_owned(),
                );
            }
            None => uri,
        };
        // A backslash is no URI character (RFC 3986 §2), and Windows takes it for a separator.
        if path.contains('\\') {
            return Err(format!(
                "{path} holds a backslash, which a URI does not: segments are separated by /"
            ));
        }
        if path.contains(['?', '#']) {
            return Err("a query or fragment is not read: the whole file is the value".to_owned());
        }
        let decoded = decode_segments(path)?;
        // `//host/share` (or, with backslashes, which are refused above) names a network share
        // or a device on Windows, and is no local absolute path anywhere (RFC 8089 Appendix E.3).
        if decoded.starts_with("//") {
            return Err(format!(
                "{decoded} names a network share or a device: only local files are read"
            ));
        }
        let local = Path::new(drive_path(&decoded));
        match local.components().next() {
            Some(Component::Prefix(prefix)) if !matches!(prefix.kind(), Prefix::Disk(_)) => {
                return Err(format!(
                    "{decoded} names a network share or a device: only local files are read"
                ));
            }
            _ => {}
        }
        if decoded.starts_with('/') {
            Ok(local.to_path_buf())
        } else {
            Ok(self.base.join(local))
        }
    }
}

/// The scheme of `uri` and what follows its `:`, if it has one (RFC 3986 §3.1): a letter, then
/// letters, digits, `+`, `-` and `.`, up to the first `:`. A reference without one is relative
/// (§4.2).
fn scheme(uri: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = uri.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    let valid = first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some((scheme, rest))
}

/// The path of a `file:` URI after its scheme (RFC 8089 §2): `//` and an authority, empty or
/// `localhost`, then the absolute path; or the absolute path alone.
fn file_uri_path(rest: &str) -> Result<&str, String> {
    let Some(authority_and_path) = rest.strip_prefix("//") else {
        return if rest.starts_with('/') {
            Ok(rest)
        } else {
            Err("a file: URI needs an absolute path".to_owned())
        };
    };
    let split = authority_and_path
        .find(['/', '?', '#'])
        .unwrap_or(authority_and_path.len());
    let (authority, path) = authority_and_path.split_at(split);
    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        return Err(format!(
            "a file: URI on host {authority} is not read: only local files are"
        ));
    }
    if path.is_empty() {
        return Err("a file: URI needs an absolute path".to_owned());
    }
    Ok(path)
}

/// `path` with the percent-encoded octets of each `/`-separated segment decoded (RFC 3986 §2.1,
/// §3.3), read as UTF-8 (§2.5). A segment whose octets decode to `/`, `\` or NUL is refused:
/// an encoded delimiter is data, not a separator (§2.2), and no file name holds one.
fn decode_segments(path: &str) -> Result<String, String> {
    let segments = path
        .split('/')
        .map(|segment| decode_segment(segment, path))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(segments.join("/"))
}

/// One segment of `path`, decoded as [`decode_segments`] says.
fn decode_segment(segment: &str, path: &str) -> Result<String, String> {
    let mut bytes = Vec::with_capacity(segment.len());
    let mut rest = segment.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let octet = tail
                .get(..2)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .ok_or_else(|| format!("{path} has a % that encodes no octet"))?;
            bytes.push(octet);
            rest = tail.get(2..).unwrap_or_default();
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    let decoded =
        String::from_utf8(bytes).map_err(|_| format!("{path} does not decode to UTF-8"))?;
    if decoded.contains(['/', '\\', '\0']) {
        return Err(format!(
            "{path} has a segment that decodes to /, \\ or NUL, which no file name holds"
        ));
    }
    Ok(decoded)
}

/// The local path of the absolute URI path `path`: on Windows `/C:/dir/file` names
/// `C:/dir/file` (RFC 8089 Appendix E.2), elsewhere it is the path itself.
fn drive_path(path: &str) -> &str {
    let bytes = path.as_bytes();
    let drive = cfg!(windows)
        && bytes.get(1).is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(2) == Some(&b':')
        && matches!(bytes.get(3), None | Some(b'/' | b'\\'));
    match path.strip_prefix('/') {
        Some(drive_path) if drive => drive_path,
        _ => path,
    }
}

/// `path` with `.` dropped and each `..` taking off the component before it, by name; never
/// above the root.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                out.push(component);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{BulkData, decode_segments, drive_path, file_uri_path, normalize, scheme};
    use std::path::{Path, PathBuf};

    #[test]
    fn schemes_by_rfc_3986() {
        // Covers: REQ-TOOL-0008
        assert_eq!(scheme("file:///a"), Some(("file", "///a")));
        assert_eq!(scheme("HTTPS://host/a"), Some(("HTTPS", "//host/a")));
        assert_eq!(scheme("svn+ssh://host"), Some(("svn+ssh", "//host")));
        // No scheme: relative references, a colon after a slash, a digit first.
        assert_eq!(scheme("pixels.bin"), None);
        assert_eq!(scheme("dir/a:b"), None);
        assert_eq!(scheme("1a:b"), None);
        assert_eq!(scheme(":a"), None);
    }

    #[test]
    fn file_uri_paths() {
        // Covers: REQ-TOOL-0008
        assert_eq!(file_uri_path("///tmp/a"), Ok("/tmp/a"));
        assert_eq!(file_uri_path("//localhost/tmp/a"), Ok("/tmp/a"));
        assert_eq!(file_uri_path("//LOCALHOST/tmp/a"), Ok("/tmp/a"));
        assert_eq!(file_uri_path("/tmp/a"), Ok("/tmp/a"));
        assert_eq!(file_uri_path("///C:/dir/a"), Ok("/C:/dir/a"));
        assert!(file_uri_path("//server/share/a").is_err());
        assert!(file_uri_path("relative/a").is_err());
        assert!(file_uri_path("//localhost").is_err());
    }

    #[test]
    fn percent_decoding_by_segment() {
        // Covers: REQ-TOOL-0008
        assert_eq!(decode_segments("a%20b/c").as_deref(), Ok("a b/c"));
        assert_eq!(decode_segments("/%C3%A9/x").as_deref(), Ok("/é/x"));
        assert_eq!(decode_segments("%2e%2E/a").as_deref(), Ok("../a"));
        // An encoded delimiter is no separator: refused, as are a NUL and bad encodings.
        for bad in [
            "a%2Fb",
            "a%2fb",
            "a%5Cb",
            "%5C%5Chost%5Cx",
            "a%00",
            "a%2",
            "a%zz",
            "%FF",
        ] {
            assert!(decode_segments(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn windows_drive_paths() {
        // Covers: REQ-TOOL-0008
        let expected = if cfg!(windows) {
            "C:/dir/a"
        } else {
            "/C:/dir/a"
        };
        assert_eq!(drive_path("/C:/dir/a"), expected);
        assert_eq!(drive_path("/tmp/a"), "/tmp/a");
        assert_eq!(drive_path("/CD:/a"), "/CD:/a");
    }

    #[test]
    fn network_and_device_paths_are_refused_before_the_file_system() {
        // Covers: REQ-TOOL-0008
        // A base that does not exist: anything that reached the file system would fail there
        // with another message.
        for anywhere in [false, true] {
            let bulk = BulkData {
                base: PathBuf::from("/no/such/base"),
                canonical_base: PathBuf::from("/no/such/base"),
                anywhere,
            };
            for uri in [
                "file:////host/share/x",
                "file://///host/share/x",
                "file:///%2F%2Fhost/x",
                "/%5C%5Chost%5Cshare%5Cx",
                "%5C%5C%3F%5CC:%5Cx",
                "%5C%5Chost%5Cx",
                r"\\host\share\x",
                r"\\?\C:\x",
                r"/\host\x",
                "//host/x",
            ] {
                let refused = bulk.path(uri).expect_err(uri);
                assert!(
                    refused.contains("network share or a device")
                        || refused.contains("backslash")
                        || refused.contains("decodes to /")
                        || refused.contains("naming a host"),
                    "{uri}: {refused}"
                );
            }
        }
    }

    #[test]
    fn outside_is_refused_by_name_first() {
        // Covers: REQ-TOOL-0008
        // The base does not exist: the refusal comes before the file system is asked.
        let base = std::path::absolute("no-such-base").expect("absolute");
        let bulk = BulkData {
            base: base.clone(),
            canonical_base: base,
            anywhere: false,
        };
        for uri in ["../x.bin", "a/../../x.bin", "%2E%2E/x.bin"] {
            let refused = bulk.path(uri).expect_err(uri);
            assert!(
                refused.contains("is outside the bulk data directory"),
                "{uri}: {refused}"
            );
        }
    }

    #[test]
    fn normalizing_by_name() {
        // Covers: REQ-TOOL-0008
        let root = std::path::absolute("/").expect("a root");
        let path = |parts: &[&str]| {
            parts
                .iter()
                .fold(root.clone(), |path, part| path.join(part))
        };
        assert_eq!(
            normalize(&path(&["a", ".", "b", "..", "c"])),
            path(&["a", "c"])
        );
        assert_eq!(normalize(&path(&["..", "..", "a"])), path(&["a"]));
        assert_eq!(normalize(Path::new("a/../../b")), PathBuf::from("b"));
    }
}
