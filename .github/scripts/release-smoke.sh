#!/usr/bin/env bash
# Unpacks an archive of the `dcmkit` command and runs what is in it: its version, a file written
# from JSON, listed and validated, and a C-ECHO over loopback. That the command does these things
# right is what the test suite checks; this checks that the build in the archive runs.
#
# usage: release-smoke.sh <archive> <version>
#
# Runs in bash 3.2, which macOS has, and in Git Bash.
set -euo pipefail

die() {
    echo "release-smoke: $*" >&2
    exit 1
}

(($# == 2)) || die "usage: release-smoke.sh <archive> <version>"
archive=$1
version=$2

work=$(mktemp -d)
listener=
clean_up() {
    if [[ -n $listener ]]; then
        kill "$listener" 2>/dev/null || true
        wait "$listener" 2>/dev/null || true
    fi
    rm -rf "$work"
}
trap clean_up EXIT

case $archive in
    # Windows' own tar, which reads zip: Git Bash has no unzip on GitHub's runner, and its tar is
    # GNU's, which does not read zip.
    *.zip) "$SYSTEMROOT/System32/tar.exe" -xf "$archive" -C "$work" ;;
    *) tar -xzf "$archive" -C "$work" ;;
esac
top=$work/$(basename "$archive" | sed -E 's/\.(zip|tar\.gz)$//')
dcmkit=$top/dcmkit
[[ $archive != *.zip ]] || dcmkit=$top/dcmkit.exe
[[ -x $dcmkit ]] || die "no executable $dcmkit"

printed=$("$dcmkit" --version)
[[ $printed == "dcmkit $version" ]] || die "--version prints \"$printed\", not \"dcmkit $version\""

cd "$work"
cat >in.json <<'EOF'
{"00080016":{"vr":"UI","Value":["1.2.840.10008.5.1.4.1.1.2"]},
 "00080018":{"vr":"UI","Value":["1.2.3.4"]},
 "00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^JOHN"}]}}
EOF
"$dcmkit" conv --from json --ts DeflatedExplicitVRLittleEndian in.json out.dcm
"$dcmkit" dump out.dcm >dump.txt
grep -q 'DOE^JOHN' dump.txt || die "the listing lacks the name: $(cat dump.txt)"
# The file lacks most of a CT image, so the validator has findings, and exits with 1.
status=0
"$dcmkit" validate out.dcm >report.txt || status=$?
[[ $status == 1 ]] && grep -q 'V0101' report.txt ||
    die "validate exits with $status: $(cat report.txt)"

"$dcmkit" listen --bind 127.0.0.1 --format json 0 >listen.txt &
listener=$!
port=
for _ in $(seq 50); do
    port=$(sed -nE '/"listening"/s/.*127\.0\.0\.1:([0-9]+).*/\1/p' listen.txt)
    [[ -z $port ]] || break
    sleep 0.2
done
[[ -n $port ]] || die "listen names no port: $(cat listen.txt)"
"$dcmkit" echo 127.0.0.1 "$port"

echo "$(basename "$archive") runs"
