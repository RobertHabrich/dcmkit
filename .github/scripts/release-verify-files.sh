#!/usr/bin/env bash
# Whether a directory holds the files of the release that the job `files` made, and nothing else.
#
# usage: release-verify-files.sh <directory>
#
# Environment: CHECKSUMS, the SHA-256 of the file SHA256SUMS, from the output of that job. An
# artifact can be replaced while a run waits for its approval; an output of a finished job cannot.
set -euo pipefail

die() {
    echo "release-verify-files: $*" >&2
    exit 1
}

(($# == 1)) || die "usage: release-verify-files.sh <directory>"
[[ ${CHECKSUMS-} =~ ^[0-9a-f]{64}$ ]] || die "no checksum of SHA256SUMS"
cd "$1"
[[ $(sha256sum <SHA256SUMS | cut -d ' ' -f 1) == "$CHECKSUMS" ]] ||
    die "SHA256SUMS is not the file the job \`files\` made"
sha256sum --check --strict SHA256SUMS
# Whatever is in the directory gets attested and released, so a file not listed must not be there.
listed=$(wc -l <SHA256SUMS)
found=$(find . -mindepth 1 | wc -l)
((found == listed + 1)) || die "there are files that SHA256SUMS does not list: $(ls -A)"
