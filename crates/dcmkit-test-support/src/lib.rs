//! Test support shared by the property tests of the workspace's crates (dev-dependency only,
//! never published).
//!
//! Every property test takes its [`ProptestConfig`] from [`proptest_config`], so that one
//! environment variable raises the number of cases of all of them for a soak run:
//!
//! ```text
//! PROPTEST_CASES=5000 cargo test --workspace
//! ```
//!
//! Without the variable the counts are the defaults each test names, which keep the CI run time.
//! Under Miri the Miri count always applies: the variable is ignored there, since Miri runs an
//! interpreter some orders of magnitude slower (`hardening.yml` sets it to 4 for that reason, and
//! the Miri counts stay as the tests write them).

use proptest::test_runner::Config as ProptestConfig;

/// The name of the environment variable that raises the case count.
pub const CASES_VARIABLE: &str = "PROPTEST_CASES";

/// The number of cases for a property test: `miri_cases` under Miri (the environment is not read),
/// else the value of `PROPTEST_CASES` when it is set to a number, else `default_cases`.
#[must_use]
pub fn cases(default_cases: u32, miri_cases: u32) -> u32 {
    if cfg!(miri) {
        miri_cases
    } else {
        cases_from(std::env::var(CASES_VARIABLE).ok().as_deref(), default_cases)
    }
}

/// The [`ProptestConfig`] of a property test: [`cases`] cases, the other settings proptest's
/// defaults (its own reading of the environment is overridden by the count set here).
#[must_use]
pub fn proptest_config(default_cases: u32, miri_cases: u32) -> ProptestConfig {
    ProptestConfig::with_cases(cases(default_cases, miri_cases))
}

/// The case count for the value of the variable, `None` when it is unset: the number it holds
/// (surrounding whitespace ignored), else `default_cases` when it is unset, empty, not a number,
/// or zero (a run of no cases would pass vacuously).
#[must_use]
pub fn cases_from(value: Option<&str>, default_cases: u32) -> u32 {
    match value.and_then(|v| v.trim().parse::<u32>().ok()) {
        Some(n) if n > 0 => n,
        _ => default_cases,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_keeps_the_default() {
        assert_eq!(cases_from(None, 256), 256);
    }

    #[test]
    fn a_number_wins() {
        assert_eq!(cases_from(Some("5000"), 256), 5000);
        assert_eq!(cases_from(Some(" 12\n"), 256), 12);
        assert_eq!(cases_from(Some("1"), 256), 1);
    }

    #[test]
    fn junk_falls_back_to_the_default() {
        for junk in ["", "  ", "many", "-3", "1.5", "0", "99999999999999999999"] {
            assert_eq!(cases_from(Some(junk), 64), 64, "{junk:?}");
        }
    }

    #[test]
    fn the_config_carries_the_count() {
        // The environment may or may not hold the variable; the config agrees with `cases`.
        assert_eq!(proptest_config(64, 2).cases, cases(64, 2));
    }

    #[cfg(miri)]
    #[test]
    fn miri_ignores_the_variable() {
        assert_eq!(cases(64, 2), 2);
    }
}
