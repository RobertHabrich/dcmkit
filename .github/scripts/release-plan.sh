#!/usr/bin/env bash
# Whether this commit can be released (docs/process/releasing.md). Run by the `plan` job of
# .github/workflows/release.yml.
#
# usage: release-plan.sh
#
# A run releases only if it was started by hand with the rehearsal switched off; then everything
# below must hold. In a rehearsal what does not hold is a warning, as most of it is true only on the
# day of the release; on a PR, where it never is, a line of the log.
#
# Environment: EVENT, REHEARSAL (true or false; empty but for a run started by hand), REF, COMMIT,
# GITHUB_REPOSITORY, and GH_TOKEN for gh. Prints `version` and `release` (true or false), and writes
# them to GITHUB_OUTPUT if that is set.
set -euo pipefail

die() {
    echo "release-plan: $*" >&2
    exit 1
}

cd "$(dirname "$0")/../.."
repo=${GITHUB_REPOSITORY:?}
commit=${COMMIT:?}

# Exactly this and nothing else releases: a value nobody thought of is a rehearsal.
release=false
if [[ ${EVENT:?} == workflow_dispatch && ${REHEARSAL-} == false ]]; then
    release=true
fi

version=$(sed -nE '/^\[workspace\.package\]$/,/^\[/s/^version = "(.*)"$/\1/p' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "no version in Cargo.toml: \"$version\""

problems=()
[[ ${REF:?} == refs/heads/main ]] || problems+=("$REF is not refs/heads/main")

escaped=${version//./\\.}
grep -Eq "^## \[$escaped\] - [0-9]{4}-[0-9]{2}-[0-9]{2}\r?$" CHANGELOG.md ||
    problems+=("CHANGELOG.md has no dated section [$version]")
# A PR that merged after the release PR would be released without being in its section.
unreleased=$(sed -E '1,/^## \[Unreleased\]/d; /^## \[/,$d' CHANGELOG.md)
[[ $unreleased =~ ^[[:space:]]*$ ]] ||
    problems+=("CHANGELOG.md has entries under Unreleased")
[[ -s docs/releases/$version.md ]] || problems+=("no release notes docs/releases/$version.md")

tags=$(gh api "repos/$repo/git/matching-refs/tags/v$version" --jq '.[].ref')
if grep -Fxq "refs/tags/v$version" <<<"$tags"; then
    problems+=("the tag v$version exists")
fi

# The checks branch protection requires, asked for so that they are not listed twice.
required=$(gh api "repos/$repo/branches/main" --jq '.protection.required_status_checks.contexts[]')
[[ -n $required ]] || die "main requires no check"
runs=$(gh api --paginate "repos/$repo/commits/$commit/check-runs?per_page=100" \
    --jq '.check_runs[] | select(.app.slug == "github-actions")
          | [.name, .started_at // "9999", .conclusion // .status] | @tsv')
while IFS= read -r name; do
    # The latest run of that name decides: a check can be re-run, or run again by hand.
    state=$(awk -F '\t' -v name="$name" '$1 == name { print $2 "\t" $3 }' <<<"$runs" |
        sort | tail -n 1 | cut -f 2)
    [[ $state == success ]] || problems+=("the check \"$name\" of $commit is: ${state:-missing}")
done <<<"$required"

prefix="::warning::"
if $release; then
    prefix="::error::"
elif [[ $EVENT == pull_request ]]; then
    prefix="not a release: "
fi
for problem in ${problems[@]+"${problems[@]}"}; do
    echo "$prefix$problem"
done
if $release && ((${#problems[@]} > 0)); then
    die "not releasing $version"
fi

printf 'version=%s\nrelease=%s\n' "$version" "$release" | tee -a "${GITHUB_OUTPUT:-/dev/null}"
