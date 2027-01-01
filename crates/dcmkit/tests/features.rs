//! What each feature brings into an application's dependency graph (ADR 0009, point 3): an
//! application that only reads and writes files has no async runtime in it, none has `openjp2`, which the
//! tests use, and none has another package of this workspace.

use std::process::Command;

/// The packages `dcmkit` depends on, with these arguments of `cargo tree` added, one per line.
fn dependencies(arguments: &[&str]) -> Vec<String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let output = Command::new(cargo)
        .args(["tree", "--package", "dcmkit", "--edges", "normal"])
        .args(["--prefix", "none", "--offline"])
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

fn has(dependencies: &[String], package: &str) -> bool {
    dependencies.iter().any(|line| {
        line.strip_prefix(package)
            .is_some_and(|rest| rest.starts_with(' '))
    })
}

#[test]
fn a_dependency_comes_only_with_its_feature() {
    // Miri cannot start a process.
    if cfg!(miri) {
        return;
    }
    for (features, tokio, jiff, jxl) in [
        (&[][..], false, false, false),
        (&["--features", "tokio"], true, false, false),
        (&["--features", "jiff"], false, true, false),
        (&["--features", "jpeg-xl"], false, false, true),
        (&["--all-features"], true, true, true),
    ] {
        let found = dependencies(features);
        assert_eq!(has(&found, "tokio"), tokio, "{features:?}");
        assert_eq!(has(&found, "jiff"), jiff, "{features:?}");
        assert_eq!(has(&found, "jxl"), jxl, "{features:?}");
        assert!(!has(&found, "openjp2"), "{features:?}");
        // Which its own feature would bring, and which no feature here does.
        assert!(!has(&found, "rayon"), "{features:?}");
        // The service classes and the layers below them are modules: a package of their own would
        // have to be published with `dcmkit`.
        assert!(
            !found.iter().any(|line| line.starts_with("dcmkit-")),
            "{features:?}: {found:?}"
        );
    }
}
