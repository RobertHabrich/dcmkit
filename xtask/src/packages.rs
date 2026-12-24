//! What the packages of crates.io (ADR 0009, point 1) must hold to, checked on the manifests: a
//! published version cannot be changed.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::repo_root;

/// The published packages, by directory.
const PUBLISHED: [&str; 2] = ["crates/dcmkit", "tools/dcmkit-cli"];

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// The lines of the table `[name]` of the manifest `toml`.
fn table<'a>(toml: &'a str, name: &str) -> Vec<&'a str> {
    let header = format!("[{name}]");
    toml.lines()
        .map(str::trim)
        .skip_while(|line| *line != header)
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .collect()
}

/// The directories of the packages of the repository: the workspace's, and the fuzzers'.
fn package_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for parent in ["crates", "tools"] {
        let entries = fs::read_dir(root.join(parent)).expect("a directory of crates");
        dirs.extend(entries.map(|entry| entry.expect("an entry").path()));
    }
    dirs.extend(["xtask", "corpus/harness", "docs/book", "fuzz"].map(|dir| root.join(dir)));
    dirs.retain(|dir| dir.join("Cargo.toml").is_file());
    dirs
}

#[test]
fn only_the_library_and_the_command_are_published() {
    let root = repo_root();
    let published: BTreeSet<PathBuf> = package_dirs(&root)
        .into_iter()
        .filter(|dir| {
            let manifest = read(&dir.join("Cargo.toml"));
            !table(&manifest, "package").contains(&"publish = false")
        })
        .collect();
    let expected: BTreeSet<PathBuf> = PUBLISHED.iter().map(|dir| root.join(dir)).collect();
    assert_eq!(published, expected);
}

/// Both have the workspace's version, and `dcmkit-cli` asks for the `dcmkit` of that version.
#[test]
fn the_published_packages_have_one_version() {
    let root = repo_root();
    let workspace = read(&root.join("Cargo.toml"));
    let version = table(&workspace, "workspace.package")
        .into_iter()
        .find(|line| line.starts_with("version = "))
        .expect("a version of the workspace");
    let dependency = table(&workspace, "workspace.dependencies")
        .into_iter()
        .find(|line| line.starts_with("dcmkit = "))
        .expect("dcmkit among the workspace's dependencies");
    assert!(dependency.contains(version), "{dependency}, not {version}");
    for dir in PUBLISHED {
        let manifest = read(&root.join(dir).join("Cargo.toml"));
        assert!(
            table(&manifest, "package").contains(&"version.workspace = true"),
            "{dir}"
        );
    }
}

/// A package holds the files of its own directory only, so each has a copy of the licenses. Copies,
/// not symbolic links: Git for Windows checks those out as text files that name their target.
#[test]
fn each_published_package_has_the_licenses_of_the_repository() {
    let root = repo_root();
    for name in ["LICENSE-APACHE", "LICENSE-MIT"] {
        let license = read(&root.join(name));
        for dir in PUBLISHED {
            let copy = root.join(dir).join(name);
            assert!(read(&copy) == license, "{} differs", copy.display());
            let manifest = read(&root.join(dir).join("Cargo.toml"));
            assert!(manifest.contains(&format!("\"/{name}\"")), "{dir}: {name}");
        }
    }
}

/// The entries of `include` in the manifest `toml`.
fn included(toml: &str) -> Vec<&str> {
    let (_, rest) = toml.split_once("\ninclude = [").expect("an include list");
    let (list, _) = rest.split_once(']').expect("the end of the include list");
    list.split('"').skip(1).step_by(2).collect()
}

/// Whether `path` is a file, or a directory with a file in it at any depth.
fn holds_a_file(path: &Path) -> bool {
    path.is_file()
        || fs::read_dir(path).is_ok_and(|mut entries| {
            entries.any(|entry| holds_a_file(&entry.expect("an entry").path()))
        })
}

/// Cargo leaves out an entry of `include` that matches nothing, without a warning: a renamed notice
/// would be missing from the package.
#[test]
fn every_included_path_of_a_published_package_exists() {
    let root = repo_root();
    for dir in PUBLISHED {
        let manifest = read(&root.join(dir).join("Cargo.toml"));
        let entries = included(&manifest);
        assert!(entries.contains(&"/src"), "{dir}: {entries:?}");
        for entry in entries {
            let path = entry
                .strip_prefix('/')
                .unwrap_or_else(|| panic!("{dir}: {entry} is not anchored to the package"));
            assert!(
                !path.contains(['*', '?', '[', '!']),
                "{dir}: {entry} is a pattern, which this test does not match"
            );
            assert!(
                holds_a_file(&root.join(dir).join(path)),
                "{dir}: {entry} matches nothing"
            );
        }
    }
}

/// The notices of the data in the tables of `dcmkit` go with it.
#[test]
fn the_library_package_has_the_notices_of_its_data() {
    let manifest = read(&repo_root().join("crates/dcmkit/Cargo.toml"));
    let entries = included(&manifest);
    for name in ["/LICENSE-UNICODE", "/LICENSE-WHATWG", "/THIRD-PARTY.md"] {
        assert!(entries.contains(&name), "{name} is not in {entries:?}");
    }
}

/// Codes of other terminologies than DICOM's have owners of their own.
#[test]
fn third_party_md_names_every_terminology_of_the_code_tables() {
    let library = repo_root().join("crates/dcmkit");
    let mut schemes = BTreeSet::new();
    for (file, before) in [
        ("deid/generated/content_rules.rs", "Code::new(\""),
        ("dictionary/generated/context_groups.rs", "scheme: \""),
    ] {
        let tables = read(&library.join("src").join(file));
        let found: BTreeSet<String> = tables
            .split(before)
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .map(str::to_owned)
            .collect();
        assert!(found.contains("DCM"), "{file}: {found:?}");
        schemes.extend(found);
    }
    schemes.remove("DCM");
    let notices = read(&library.join("THIRD-PARTY.md"));
    for scheme in schemes {
        assert!(notices.contains(&format!("(`{scheme}`)")), "{scheme}");
    }
}

/// The READMEs are shown on crates.io, where a relative link leads nowhere.
#[test]
fn the_readmes_of_the_packages_have_absolute_links() {
    let root = repo_root();
    for dir in PUBLISHED {
        let readme = read(&root.join(dir).join("README.md"));
        for (at, _) in readme.match_indices("](") {
            let target = &readme[at + 2..];
            assert!(
                target.starts_with("https://"),
                "{dir}/README.md: {}",
                target.lines().next().unwrap_or_default()
            );
        }
    }
}
