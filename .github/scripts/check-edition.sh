#!/usr/bin/env bash
# Opens the issue "Bump the standard to <edition>" when NEMA's /current/ serves a newer edition of
# the DICOM standard than the vendored one (ADR 0004 point 7). Run by
# .github/workflows/edition.yml.
#
# usage: .github/scripts/check-edition.sh [--dry-run]
#
# --dry-run prints the issue it would open and creates nothing. It still reads the current edition
# and the repository's issues, so it needs curl and an authenticated gh.
#
# Environment: GITHUB_REPOSITORY (owner/name), by default the repository gh finds here.
#
# Whatever cannot be read or parsed fails the run: it never guesses an edition, and never takes a
# failed listing for "no such issue".
set -euo pipefail
export LC_ALL=C # editions compare as ASCII strings

die() {
    echo "check-edition: $*" >&2
    exit 1
}

dry_run=false
case "$#:${1:-}" in
    0:) ;;
    1:--dry-run) dry_run=true ;;
    *) die "usage: check-edition.sh [--dry-run]" ;;
esac

root=$(cd "$(dirname "$0")/../.." && pwd)
nema=https://dicom.nema.org/medical/dicom

# The vendored edition: `dcmkit::dictionary::EDITION`.
source_file=$root/crates/dcmkit/src/dictionary/generated/data_elements.rs
vendored=$(sed -nE 's/^pub const EDITION: &str = "(20[0-9]{2}[a-z])";$/\1/p' "$source_file")
[[ $vendored =~ ^20[0-9]{2}[a-z]$ ]] || die "no single EDITION in $source_file"

# The current edition: the subtitle of PS3.1, which is near the start of the file, so a range of
# its first 4 KiB is enough.
url=$nema/current/source/docbook/part01/part01.xml
head=$(curl --fail --silent --show-error --location --retry 3 --max-time 60 \
    --range 0-4095 "$url") || die "cannot fetch $url"
subtitle='<subtitle>DICOM PS3\.1 (20[0-9]{2}[a-z]) - '
[[ $head =~ $subtitle ]] || die "no edition in the subtitle of $url"
current=${BASH_REMATCH[1]}

echo "current edition: $current, vendored: $vendored"
if [[ ! $current > $vendored ]]; then
    echo "no newer edition; nothing to do"
    exit 0
fi

repo=${GITHUB_REPOSITORY:-$(gh repo view --json nameWithOwner --jq .nameWithOwner)}
[[ -n $repo ]] || die "cannot tell the repository"
title="Bump the standard to $current"

# An issue with this title in any state settles it: a closed one was finished or declined. The
# listing API, not the search API, whose index lags behind; it lists pull requests too.
titles=$(gh api --paginate "repos/$repo/issues?state=all&per_page=100" \
    --jq '.[] | select(.pull_request == null) | .title') || die "cannot list the issues of $repo"
if grep --fixed-strings --line-regexp --quiet -- "$title" <<<"$titles"; then
    echo "an issue \"$title\" exists already; nothing to do"
    exit 0
fi

files=${GITHUB_SERVER_URL:-https://github.com}/$repo/blob/main
body=$(
    cat <<EOF
The DICOM standard's current edition is **$current**; the library vendors **$vendored**.

This issue supersedes any older open bump issue: close those.

## What changed
The [release notes of $current]($nema/current/output/pdf/releasenotes_$current.pdf) list the \
supplements and correction proposals it incorporates. Once a later edition is out, they move to \
\`$nema/$current/output/pdf/\`.

They cover the changes since the edition before $current only. For each edition skipped since \
$vendored, read \`$nema/<edition>/output/pdf/releasenotes_<edition>.pdf\` too.

## Bump steps
Per [ADR 0004]($files/docs/decisions/0004-standard-editions.md) and \
[standard/README.md]($files/standard/README.md), which describes the manual steps for as long as \
the \`cargo xtask standard\` subcommands below don't exist (#507, #508).

- [ ] \`cargo xtask standard fetch $current\`: every vendored part, its subtitle checked, \
\`SHA256SUMS\` and the README table. NEMA fills \`/medical/dicom/$current/\` only once a newer \
edition is out; until then the files under it are not there (404) and only \`/current/\` serves \
$current. ADR 0004 point 2 says to vendor from the numbered folder, not \`/current/\`, so follow \
what \`standard fetch\` (#507) does for this case.
- [ ] \`cargo xtask codegen\`
- [ ] \`cargo xtask standard diff\`: the summary of what changed, which is the review text
- [ ] Open an issue for every behavior change (ADR 0004 point 4)
- [ ] Update the citations the bump moved
- [ ] Interop on the PR (ADR 0004 point 9): DCMTK parity and pydicom run in CI; check that \
dciodvfy parity ran. A difference caused only by a peer's dictionary lagging behind the standard \
gets an exemption that names the edition, removed once the peer catches up

_Opened by \`.github/workflows/edition.yml\`._
EOF
)

if $dry_run; then
    printf 'dry run: would open this issue in %s\ntitle: %s\nlabels: %s\n\n%s\n' \
        "$repo" "$title" "area:dictionary, type:tech-debt" "$body"
    exit 0
fi

gh issue create --repo "$repo" --title "$title" \
    --label area:dictionary --label type:tech-debt --body "$body"
