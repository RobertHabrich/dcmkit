//! What the features of the facade bring into an application's dependency graph: an application
//! that only reads and writes files has no async runtime in it.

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

fn has_tokio(dependencies: &[String]) -> bool {
    dependencies.iter().any(|line| line.starts_with("tokio "))
}

#[test]
fn tokio_comes_only_with_its_feature() {
    // Miri cannot start a process.
    if cfg!(miri) {
        return;
    }
    assert!(!has_tokio(&dependencies(&[])));
    assert!(has_tokio(&dependencies(&["--features", "tokio"])));
}
