#!/usr/bin/env bash
# Checks every workflow file with actionlint (#822): its YAML, its keys, its expressions and
# contexts, its runner labels. A file GitHub cannot read starts no job, so its checks are missing
# from a PR rather than red, and nothing there says why.
#
# usage: .github/scripts/check-workflows.sh
#
# Run by two workflows, ci.yml and cross.yml, over all files each time: an invalid file cannot
# check itself. Locally `cargo xtask check` runs the actionlint on the PATH with the same flags.
#
# actionlint (MIT) is the release binary of the version pinned here, checked by SHA-256. This is
# the one place that names the version. To bump it, take the hashes from the release's
# actionlint_<version>_checksums.txt and check the archives' origin with
# `gh attestation verify <archive> --repo rhysd/actionlint`.
#
# Runs on Linux, on x86-64 and ARM64; needs curl.
set -euo pipefail

version=1.7.12
case "$(uname -sm)" in
    "Linux x86_64")
        arch=amd64
        sha256=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8
        ;;
    "Linux aarch64")
        arch=arm64
        sha256=325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6
        ;;
    *)
        echo "check-workflows: no actionlint pinned for $(uname -sm)" >&2
        exit 1
        ;;
esac

cd "$(dirname "$0")/../.."
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

curl --fail --silent --show-error --location --retry 3 --max-time 60 \
    --output "$dir/actionlint.tar.gz" \
    "https://github.com/rhysd/actionlint/releases/download/v$version/actionlint_${version}_linux_$arch.tar.gz"
echo "$sha256  $dir/actionlint.tar.gz" | sha256sum --check --quiet
tar -xzf "$dir/actionlint.tar.gz" -C "$dir" actionlint

# Without shellcheck and pyflakes, which actionlint otherwise runs on the `run:` scripts wherever
# they are installed (GitHub's Linux images have shellcheck): the result would depend on the
# machine. xtask/src/check.rs passes the same flags.
"$dir/actionlint" -shellcheck= -pyflakes=
echo "check-workflows: actionlint $version finds no fault in .github/workflows"
