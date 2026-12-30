//! The archive of the `dcmkit` command that a release carries for one target
//! (`cargo xtask dist <target>`, #218): `.github/workflows/release.yml` runs it on a runner of each
//! target, and it runs the same way anywhere else.
//!
//! An archive has one directory, `dcmkit-<version>-<target>/`: the binary, the README of the
//! command, the licenses and notices of `dcmkit`, and under `licenses/` those of what is linked
//! into the binary besides:
//! - each third-party crate, `licenses/<name>-<version>/`: every license file of its package, as it
//!   is, so that its copyright notices are kept. Not proc macros and build dependencies, which run
//!   while the binary is built and are not in it;
//! - the Rust standard library, `licenses/rust-std/`: the notices the toolchain ships
//!   (`COPYRIGHT-library.html`) with the licenses they refer to, and those of `compiler-builtins`
//!   and of `libm`, which that file leaves out;
//! - for Linux, whose binaries are static, LLVM's libunwind and musl.
//!
//! A crate without a license file, or under none of the licenses `deny.toml` allows, fails the
//! command, as does a missing notice: an archive is complete or not there. The crates of
//! [`LICENSED_WITH`] take the file of another crate of their repository.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

/// The packages of this repository in the binary, whose licenses are beside it in the archive.
const OUR_PACKAGES: [&str; 2] = ["dcmkit", "dcmkit-cli"];

/// The files beside the binary, from the root of the repository. The README of the command is not
/// the one of the repository, whose links are relative.
const TOP_FILES: [&str; 6] = [
    "tools/dcmkit-cli/README.md",
    "crates/dcmkit/LICENSE-APACHE",
    "crates/dcmkit/LICENSE-MIT",
    "crates/dcmkit/LICENSE-UNICODE",
    "crates/dcmkit/LICENSE-WHATWG",
    "crates/dcmkit/THIRD-PARTY.md",
];

/// The notices of the standard library in the toolchain's directory, and their names in the
/// archive. The files under `lib/rustlib/src` are of the component `rust-src`.
const STD_NOTICES: [(&str, &str); 6] = [
    (
        "share/doc/rust/COPYRIGHT-library.html",
        "COPYRIGHT-library.html",
    ),
    ("share/doc/rust/licenses/Apache-2.0.txt", "Apache-2.0.txt"),
    ("share/doc/rust/licenses/MIT.txt", "MIT.txt"),
    ("share/doc/rust/licenses/Unicode-3.0.txt", "Unicode-3.0.txt"),
    (
        "lib/rustlib/src/rust/library/compiler-builtins/LICENSE.txt",
        "compiler-builtins-LICENSE.txt",
    ),
    (
        "lib/rustlib/src/rust/library/compiler-builtins/libm/LICENSE.txt",
        "libm-LICENSE.txt",
    ),
];

/// The notice of LLVM's libunwind, which the standard library of a musl target contains.
const LIBUNWIND: &str = "lib/rustlib/src/rust/src/llvm-project/libunwind/LICENSE.TXT";

/// `COPYRIGHT` of musl 1.2.5, the version in the musl targets of Rust 1.95, which ships no copy.
const MUSL: &str = "xtask/licenses/musl-COPYRIGHT";

/// Crates whose package has no license file, each with one of the same repository and license whose file
/// has the text for both. With the versions, as an update can bring other copyright holders: an entry is
/// for the two that were read. Those that `openjp2-ctypes` names, only in its `src/lib.rs`, are all in the
/// `LICENSE` of `openjp2`.
const LICENSED_WITH: [(&str, &str); 1] = [("openjp2-ctypes-0.7.2", "openjp2-0.7.2")];

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    let [target] = args else {
        eprintln!("usage: cargo xtask dist <target>");
        return ExitCode::FAILURE;
    };
    match dist(root, target) {
        Ok(archive) => {
            println!("{}", archive.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cargo xtask dist: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Builds the command for `target` and packs it into `target/dist/`; returns the archive.
fn dist(root: &Path, target: &str) -> Result<PathBuf, String> {
    // First what can fail without a build.
    let deny = read(&root.join("deny.toml"))?;
    let allowed = allowed_licenses(&deny);
    let (version, crates) = linked_crates(&dependency_tree(root, target)?, &allowed)?;

    let name = format!("dcmkit-{version}-{target}");
    let staging = root.join("target").join("dist-staging");
    let top = staging.join(&name);
    // What an earlier run left must not get into the archive.
    if staging.exists() {
        fs::remove_dir_all(&staging)
            .map_err(|e| format!("cannot remove {}: {e}", staging.display()))?;
    }
    for file in TOP_FILES {
        copy_into(&root.join(file), &top)?;
    }
    let licenses = top.join("licenses");
    let sources = registry_sources()?;
    for krate in &crates {
        copy_crate_licenses(&sources, krate, &licenses.join(krate))?;
    }
    copy_std_notices(root, target, &licenses)?;

    let binary = build(root, target)?;
    let bytes = fs::read(&binary).map_err(|e| format!("cannot read {}: {e}", binary.display()))?;
    if let Some(library) = dynamic_runtime(&bytes) {
        return Err(format!("{} needs {library}", binary.display()));
    }
    copy_into(&binary, &top)?;
    pack(root, &staging, &name, target)
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Copies `file` into the directory `dir`, made if it is not there. Copying keeps the permissions,
/// so the binary stays executable.
fn copy_into(file: &Path, dir: &Path) -> Result<(), String> {
    let name = file.file_name().ok_or("a path without a file name")?;
    copy(file, &dir.join(name))
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let dir = to.parent().ok_or("a path without a directory")?;
    fs::create_dir_all(dir)
        .and_then(|()| fs::copy(from, to))
        .map(drop)
        .map_err(|e| format!("cannot copy {} to {}: {e}", from.display(), to.display()))
}

fn cargo() -> Command {
    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

/// The standard output of `command`, its standard error passed through.
fn output(command: &mut Command) -> Result<String, String> {
    let output = command
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cannot run {command:?}: {e}"))?;
    if !output.status.success() {
        return Err(format!("{command:?} failed"));
    }
    String::from_utf8(output.stdout).map_err(|e| format!("{command:?}: {e}"))
}

/// The packages linked into the binary for `target`: a line `<name> v<version>[ (…)]<tab><license>`
/// for each, the command itself first.
fn dependency_tree(root: &Path, target: &str) -> Result<String, String> {
    output(
        cargo()
            .args(["tree", "--locked", "--package", "dcmkit-cli"])
            .args(["--target", target, "--edges", "normal,no-proc-macro"])
            .args(["--prefix", "none", "--no-dedupe", "--format", "{p}\t{l}"])
            .current_dir(root),
    )
}

/// The version of the command, and its third-party crates as `<name>-<version>`, from the output of
/// [`dependency_tree`]. An error for a package that is neither from the registry nor ours, and for
/// a license that `allowed` does not cover.
fn linked_crates(tree: &str, allowed: &[&str]) -> Result<(String, Vec<String>), String> {
    let mut version = None;
    let mut crates = Vec::new();
    for line in tree.lines() {
        let (package, license) = line
            .split_once('\t')
            .ok_or_else(|| format!("not a package and its license: {line}"))?;
        let mut words = package.splitn(3, ' ');
        let (Some(name), Some(number), source) = (words.next(), words.next(), words.next()) else {
            return Err(format!("not a package: {package}"));
        };
        let number = number.strip_prefix('v').unwrap_or(number);
        if source.is_some() {
            // A path or a git repository in parentheses.
            if !OUR_PACKAGES.contains(&name) {
                return Err(format!("{package} is not from crates.io"));
            }
            version.get_or_insert_with(|| number.to_owned());
        } else if is_allowed(license, allowed) {
            crates.push(format!("{name}-{number}"));
        } else {
            return Err(format!("{package}: the license `{license}` is not covered"));
        }
    }
    crates.sort();
    crates.dedup();
    let version = version.ok_or("the dependency tree does not name dcmkit-cli")?;
    if crates.is_empty() {
        return Err("the dependency tree names no third-party crate".to_owned());
    }
    Ok((version, crates))
}

/// The entries of `allow` in `deny.toml`.
fn allowed_licenses(deny: &str) -> Vec<&str> {
    let list = deny
        .split_once("\nallow = [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map_or("", |(list, _)| list);
    list.split('"').skip(1).step_by(2).collect()
}

/// Whether `expression` offers one of the licenses `allowed`. One that demands several at once
/// (`AND`) is not taken: whether the files of the crate cover them all is for a person to check.
/// `/` is an old way to write `OR`.
fn is_allowed(expression: &str, allowed: &[&str]) -> bool {
    !expression.contains(" AND ")
        && expression
            .split(" OR ")
            .flat_map(|part| part.split('/'))
            .any(|license| allowed.contains(&license.trim()))
}

/// The directories of the registries whose packages Cargo has unpacked, crates.io's as a rule the
/// only one.
fn registry_sources() -> Result<Vec<PathBuf>, String> {
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".cargo")))
        .ok_or("cannot tell Cargo's home directory")?;
    children(&home.join("registry").join("src"))
}

fn children(dir: &Path) -> Result<Vec<PathBuf>, String> {
    fs::read_dir(dir)
        .and_then(|entries| entries.map(|entry| Ok(entry?.path())).collect())
        .map_err(|e| format!("cannot list {}: {e}", dir.display()))
}

/// Copies the license files of `krate`, which `cargo tree` has made Cargo unpack, into `to`: its own, or
/// if it has none, those of the crate that [`LICENSED_WITH`] has for it.
fn copy_crate_licenses(sources: &[PathBuf], krate: &str, to: &Path) -> Result<(), String> {
    let package = sources
        .iter()
        .map(|source| source.join(krate))
        .find(|package| package.is_dir())
        .ok_or_else(|| format!("no source of {krate}"))?;
    let mut found = false;
    for path in children(&package)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !is_license_file(&name) {
            continue;
        }
        // Only files: a directory of licenses is not copied halfway, it is an error.
        if fs::metadata(&path).map_or(0, |m| if m.is_file() { m.len() } else { 0 }) == 0 {
            return Err(format!("{} is not a file with text", path.display()));
        }
        copy_into(&path, to)?;
        // A notice of authors alone is no license.
        found |= !name.to_ascii_uppercase().starts_with("NOTICE");
    }
    if found {
        return Ok(());
    }
    let other = LICENSED_WITH.iter().find(|(name, _)| *name == krate);
    match other {
        Some((_, other)) => copy_crate_licenses(sources, other, to),
        None => Err(format!("{krate} has no license file")),
    }
}

/// Whether a file at the top of a package is a license or a notice, by its name.
fn is_license_file(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE"]
        .iter()
        .any(|start| name.starts_with(start))
}

/// Copies the notices of the standard library, and of the C library where that is linked in, into
/// `licenses`.
fn copy_std_notices(root: &Path, target: &str, licenses: &Path) -> Result<(), String> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let sysroot = output(
        Command::new(rustc)
            .args(["--print", "sysroot"])
            .current_dir(root),
    )?;
    let sysroot = Path::new(sysroot.trim());
    let std = licenses.join("rust-std");
    let missing = |e| format!("{e} (`rustup component add rust-src`?)");
    for (file, name) in STD_NOTICES {
        copy(&sysroot.join(file), &std.join(name)).map_err(missing)?;
    }
    if target.ends_with("-linux-musl") {
        copy(&sysroot.join(LIBUNWIND), &std.join("libunwind-LICENSE.txt")).map_err(missing)?;
        copy(&root.join(MUSL), &licenses.join("musl").join("COPYRIGHT"))?;
    }
    Ok(())
}

/// Builds the release binary for `target` and returns its path.
///
/// The C runtime is linked in on Windows and Linux, so that the command runs on a machine without
/// Microsoft's Visual C++ redistributable, and with any C library. macOS has no static one.
fn build(root: &Path, target: &str) -> Result<PathBuf, String> {
    let mut command = cargo();
    command
        .args(["build", "--release", "--locked", "--package", "dcmkit-cli"])
        .args(["--target", target, "--target-dir"])
        .arg(root.join("target"))
        .current_dir(root);
    if !target.contains("-apple-") {
        command.env("RUSTFLAGS", "-C target-feature=+crt-static");
    }
    output(&mut command)?;
    let name = if target.contains("-windows-") {
        "dcmkit.exe"
    } else {
        "dcmkit"
    };
    Ok(root.join("target").join(target).join("release").join(name))
}

/// What a binary that is not self-contained names: the Visual C++ runtime, or the loader of a
/// dynamically linked Linux program. The runners have both, so running the binary there would not
/// show it.
fn dynamic_runtime(binary: &[u8]) -> Option<&'static str> {
    ["VCRUNTIME140", "/ld-linux", "/ld-musl-"]
        .into_iter()
        .find(|name| {
            binary
                .windows(name.len())
                .any(|window| window.eq_ignore_ascii_case(name.as_bytes()))
        })
}

/// Packs the directory `name` of `staging` into `target/dist/`: a zip file for Windows, which
/// unpacks one without another program, else a compressed tar file.
fn pack(root: &Path, staging: &Path, name: &str, target: &str) -> Result<PathBuf, String> {
    let extension = if target.contains("-windows-") {
        "zip"
    } else {
        "tar.gz"
    };
    let dir = root.join("target").join("dist");
    fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let archive = dir.join(format!("{name}.{extension}"));

    // `tar` picks the format by the name. That of Windows and macOS is bsdtar, which writes zip
    // files too; on Windows the PATH may find a GNU tar first, which does not.
    let mut tar = if cfg!(windows) {
        let system = std::env::var_os("SystemRoot").ok_or("no SystemRoot")?;
        Command::new(Path::new(&system).join("System32").join("tar.exe"))
    } else {
        Command::new("tar")
    };
    // The files belong to nobody in particular, not to the user of the build machine.
    if cfg!(target_os = "linux") {
        tar.args(["--owner=0", "--group=0", "--numeric-owner"]);
    } else {
        tar.args(["--uid", "0", "--gid", "0", "--numeric-owner"]);
        // Else macOS adds a `._` file for each file with extended attributes.
        tar.env("COPYFILE_DISABLE", "1");
    }
    output(
        tar.arg("-caf")
            .arg(&archive)
            .arg("-C")
            .arg(staging)
            .arg(name),
    )?;
    Ok(archive)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        LICENSED_WITH, MUSL, TOP_FILES, allowed_licenses, copy_crate_licenses, dynamic_runtime,
        is_allowed, is_license_file, linked_crates, read,
    };
    use crate::repo_root;

    const ALLOWED: [&str; 2] = ["MIT", "Apache-2.0"];

    #[test]
    fn the_files_of_the_repository_in_an_archive_exist() {
        let root = repo_root();
        for file in TOP_FILES.into_iter().chain([MUSL]) {
            assert!(root.join(file).is_file(), "{file}");
        }
    }

    #[test]
    fn the_allowed_licenses_are_those_of_deny_toml() {
        let deny = read(&repo_root().join("deny.toml")).unwrap();
        let allowed = allowed_licenses(&deny);
        assert!(allowed.contains(&"MIT"), "{allowed:?}");
        assert!(allowed.contains(&"Unicode-3.0"), "{allowed:?}");
        assert!(allowed.iter().all(|license| !license.contains('\n')));
    }

    #[test]
    fn a_license_expression_needs_an_allowed_alternative() {
        for expression in [
            "MIT",
            "Zlib OR MIT",
            "MIT/Apache-2.0",
            "GPL-3.0-only OR MIT",
        ] {
            assert!(is_allowed(expression, &ALLOWED), "{expression}");
        }
        for expression in ["", "GPL-3.0-only", "MIT AND Apache-2.0", "MITX"] {
            assert!(!is_allowed(expression, &ALLOWED), "{expression}");
        }
    }

    #[test]
    fn the_crates_of_the_tree_are_the_third_party_ones() {
        let tree = "dcmkit-cli v1.2.3 (/src/tools/dcmkit-cli)\tMIT OR Apache-2.0\n\
                    dcmkit v1.2.3 (/src/crates/dcmkit)\t(MIT OR Apache-2.0) AND Unicode-3.0\n\
                    tokio v1.54.2\tMIT\n\
                    bytes v1.12.2\tMIT\n\
                    bytes v1.12.2\tMIT\n";
        let (version, crates) = linked_crates(tree, &ALLOWED).unwrap();
        assert_eq!(version, "1.2.3");
        assert_eq!(crates, ["bytes-1.12.2", "tokio-1.54.2"]);
    }

    #[test]
    fn a_crate_that_cannot_ship_is_refused() {
        let tree =
            |line: &str| format!("dcmkit-cli v1.2.3 (/src)\tMIT\ntokio v1.0.0\tMIT\n{line}\n");
        for (line, reason) in [
            ("copyleft v1.0.0\tGPL-3.0-only", "GPL-3.0-only"),
            ("unlicensed v1.0.0\t", "not covered"),
            ("forked v1.0.0 (https://example.org/x#0)\tMIT", "crates.io"),
        ] {
            let error = linked_crates(&tree(line), &ALLOWED).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        assert!(linked_crates("", &ALLOWED).is_err());
        assert!(linked_crates("dcmkit-cli v1.2.3 (/src)\tMIT\n", &ALLOWED).is_err());
    }

    #[test]
    fn a_crate_without_a_license_text_is_refused() {
        let dir = std::env::temp_dir().join(format!("xtask-dist-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sources = [dir.join("src")];
        let to = dir.join("licenses");
        for (path, text) in [
            ("good-1.0.0/license-mit", "text"),
            ("good-1.0.0/NOTICE", "text"),
            ("good-1.0.0/README.md", "text"),
            ("none-1.0.0/README.md", "MIT"),
            ("notice-1.0.0/NOTICE", "text"),
            ("empty-1.0.0/LICENSE", ""),
            ("nested-1.0.0/LICENSES/MIT.txt", "text"),
        ] {
            let path = sources[0].join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        copy_crate_licenses(&sources, "good-1.0.0", &to).unwrap();
        let mut copied: Vec<_> = fs::read_dir(&to)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        copied.sort();
        assert_eq!(copied, ["NOTICE", "license-mit"]);
        for krate in ["none", "notice", "empty", "nested", "absent"] {
            let krate = format!("{krate}-1.0.0");
            assert!(
                copy_crate_licenses(&sources, &krate, &dir.join(&krate)).is_err(),
                "{krate}"
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_crate_can_take_the_license_text_of_one_it_belongs_to() {
        let dir = std::env::temp_dir().join(format!("xtask-dist-with-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let [(krate, other)] = LICENSED_WITH;
        for (name, files, expected) in [
            ("other", vec![(other, "LICENSE")], Some(other)),
            (
                "own",
                vec![(krate, "LICENSE"), (other, "LICENSE")],
                Some(krate),
            ),
            ("none", vec![], None),
        ] {
            let sources = [dir.join(name)];
            fs::create_dir_all(sources[0].join(krate)).unwrap();
            for (package, file) in files {
                fs::create_dir_all(sources[0].join(package)).unwrap();
                fs::write(sources[0].join(package).join(file), package).unwrap();
            }
            let to = dir.join("licenses").join(name);
            let copied = copy_crate_licenses(&sources, krate, &to);
            assert_eq!(copied.is_ok(), expected.is_some(), "{name}");
            assert_eq!(read(&to.join("LICENSE")).ok().as_deref(), expected);
        }
        // Of another version nobody has read them.
        let sources = [dir.join("later")];
        for package in ["openjp2-ctypes-9.0.0", "openjp2-9.0.0"] {
            fs::create_dir_all(sources[0].join(package)).unwrap();
        }
        fs::write(sources[0].join("openjp2-9.0.0/LICENSE"), "text").unwrap();
        assert!(copy_crate_licenses(&sources, "openjp2-ctypes-9.0.0", &dir.join("to")).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn license_files_are_known_by_their_name() {
        for name in ["LICENSE", "license-mit", "LICENSE.md", "COPYING", "NOTICE"] {
            assert!(is_license_file(name), "{name}");
        }
        for name in ["README.md", "Cargo.toml", "src"] {
            assert!(!is_license_file(name), "{name}");
        }
    }

    #[test]
    fn a_dynamically_linked_runtime_is_found() {
        assert_eq!(
            dynamic_runtime(b"\0VCRUNTIME140.dll\0"),
            Some("VCRUNTIME140")
        );
        assert_eq!(
            dynamic_runtime(b"\0/lib64/ld-linux-x86-64.so.2\0"),
            Some("/ld-linux")
        );
        assert_eq!(dynamic_runtime(b"KERNEL32.dll"), None);
    }
}
