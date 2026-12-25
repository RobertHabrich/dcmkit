#!/usr/bin/env bash
# Publishes one crate of this commit to crates.io, unless a run before this one did.
#
# usage: release-publish-crate.sh <crate> <version> <commit> [--dry-run]
#
# A version that is there already is passed over only if it was packed from this very commit: Cargo
# records the commit in the package (`.cargo_vcs_info.json`). From any other commit it is an error,
# as the tag and the binaries would then stand for other sources than crates.io has.
#
# Nothing is built (`--no-verify`): this job holds the token, and building would run the build
# scripts and proc macros of the dependencies beside it. The `packages` job of the same run has
# built both packages from the same commit.
#
# Environment: CARGO_REGISTRY_TOKEN, needed only to publish: not for --dry-run, nor for a version
# that is there already.
set -euo pipefail

die() {
    echo "release-publish-crate: $*" >&2
    exit 1
}

(($# == 3)) || [[ $# == 4 && $4 == --dry-run ]] ||
    die "usage: release-publish-crate.sh <crate> <version> <commit> [--dry-run]"
crate=$1
version=$2
commit=$3
shift 3

fetch() {
    curl --silent --show-error --location --retry 3 --max-time 60 "$@"
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The index Cargo reads: a JSON object per version and line (names of four letters or more).
index=https://index.crates.io/${crate:0:2}/${crate:2:2}/$crate
code=$(fetch --output "$work/index" --write-out '%{http_code}' "$index")
case $code in
    200) entry=$(grep -F "\"vers\":\"$version\"" "$work/index" || true) ;;
    404) entry= ;; # no version of it yet
    *) die "$index answers $code" ;;
esac

if [[ -z $entry ]]; then
    [[ -n ${CARGO_REGISTRY_TOKEN-} || $# == 1 ]] ||
        die "$crate $version is not on crates.io, and there is no token to publish it: the" \
            "authentication with crates.io failed (see the step before; docs/process/releasing.md)"
    cargo publish --package "$crate" --locked --no-verify "$@"
    exit 0
fi

fetch --fail --output "$work/crate" "https://static.crates.io/crates/$crate/$crate-$version.crate"
checksum=$(sha256sum <"$work/crate" | cut -d ' ' -f 1)
grep -Fq "\"cksum\":\"$checksum\"" <<<"$entry" ||
    die "the package of $crate $version is not the one of the index"
info=$(tar -xzOf "$work/crate" "$crate-$version/.cargo_vcs_info.json")
grep -Fq "\"sha1\": \"$commit\"" <<<"$info" && ! grep -Fq '"dirty"' <<<"$info" ||
    die "$crate $version is on crates.io, and not from $commit: $info"
echo "$crate $version is on crates.io already, from this commit"
