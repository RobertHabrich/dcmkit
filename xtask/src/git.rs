//! The `git` calls of xtask and its tests.
//!
//! A git hook, and `git rebase --exec`, export the variables that name the repository they run
//! in (`GIT_DIR`, `GIT_WORK_TREE`, …). A child `git` that inherits them acts on that repository
//! instead of the directory it is given: `git init` in a scratch directory would reinitialize the
//! real repository (and set `core.bare` in its shared config). Every call goes through [`command`].

use std::path::Path;
use std::process::Command;

/// The variables `git rev-parse --local-env-vars` lists: those that name a repository, its
/// object store, its index or its configuration.
const LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// `git`, run in `dir`, without the repository variables of the environment. The numbered
/// `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>` pairs, which `GIT_CONFIG_COUNT` makes
/// effective, are removed as well.
pub fn command(dir: &Path) -> Command {
    let mut git = Command::new("git");
    git.current_dir(dir);
    for var in LOCAL_ENV_VARS {
        git.env_remove(var);
    }
    for (name, _) in std::env::vars_os() {
        let numbered = name.to_str().is_some_and(|n| {
            n.starts_with("GIT_CONFIG_KEY_") || n.starts_with("GIT_CONFIG_VALUE_")
        });
        if numbered {
            git.env_remove(&name);
        }
    }
    git
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::{LOCAL_ENV_VARS, command};

    /// The list is the one git reports.
    #[test]
    fn lists_the_variables_git_reports() {
        let Ok(out) = Command::new("git")
            .args(["rev-parse", "--local-env-vars"])
            .output()
        else {
            return;
        };
        let reported = String::from_utf8_lossy(&out.stdout);
        for var in reported.split_whitespace() {
            assert!(LOCAL_ENV_VARS.contains(&var), "{var} is not removed");
        }
    }

    #[test]
    fn removes_every_repository_variable() {
        let git = command(Path::new("."));
        let removed: Vec<_> = git
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for var in LOCAL_ENV_VARS {
            assert!(removed.iter().any(|r| r == var), "{var} is inherited");
        }
    }

    /// With `GIT_DIR` and `GIT_WORK_TREE` naming a repository, the tests that run git leave it
    /// alone. The test binary runs itself, so that the process of the tests keeps its environment.
    #[test]
    fn git_calls_leave_the_repository_of_the_environment_alone() {
        let base = std::env::temp_dir().join(format!("xtask-git-env-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let victim = base.join("victim");
        fs::create_dir_all(&victim).expect("a scratch directory");
        let init = command(&victim)
            .args(["init", "--quiet"])
            .status()
            .expect("git runs");
        assert!(init.success());
        let config = victim.join(".git").join("config");
        let before = fs::read_to_string(&config).expect("the config");

        let exe = std::env::current_exe().expect("the test binary");
        for filter in [
            "lint::todo::tests::finds_the_markers_of_a_repository",
            "lint::tests::every_crate_of_the_repository_is_linted_or_exempt",
        ] {
            let child = Command::new(&exe)
                .args([filter, "--exact"])
                .env("GIT_DIR", victim.join(".git"))
                .env("GIT_WORK_TREE", &victim)
                .output()
                .expect("the test binary runs");
            assert!(
                child.status.success(),
                "{filter}: {}{}",
                String::from_utf8_lossy(&child.stdout),
                String::from_utf8_lossy(&child.stderr)
            );
            // A renamed test would run no test and still succeed.
            assert!(
                String::from_utf8_lossy(&child.stdout).contains("1 passed"),
                "{filter} ran no test"
            );
        }

        let after = fs::read_to_string(&config).expect("the config");
        let _ = fs::remove_dir_all(&base);
        assert_eq!(before, after, "the repository of the environment changed");
    }
}
