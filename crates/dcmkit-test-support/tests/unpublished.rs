//! The test-support crates stay unpublished: the dev-only crates of the workspace carry
//! `publish = false`, so that a release never ships them (and `deny.toml`'s path-dependency
//! allowance for them stays true).

use std::path::Path;

/// The dev-only crates, by directory under `crates/`.
const DEV_ONLY: [&str; 2] = ["dcmkit-test-support", "dcmkit-edit-oracle"];

#[test]
fn dev_only_crates_are_unpublished() {
    if cfg!(miri) {
        return; // Reads files; Miri's isolation forbids it.
    }
    for name in DEV_ONLY {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(name)
            .join("Cargo.toml");
        let manifest = std::fs::read_to_string(&path).unwrap();
        let package = manifest.split("\n[").next().unwrap();
        assert!(
            package.lines().any(|l| l.trim() == "publish = false"),
            "{name} must set `publish = false` in [package]"
        );
    }
}
