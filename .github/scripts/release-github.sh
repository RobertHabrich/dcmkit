#!/usr/bin/env bash
# Tags the released commit and publishes the GitHub release. What a run before this one has done
# already is checked and left as it is.
#
# usage: release-github.sh <version> <commit> <directory of the files>
#
# Environment: GITHUB_REPOSITORY, and GH_TOKEN for gh, with `contents: write`.
set -euo pipefail

die() {
    echo "release-github: $*" >&2
    exit 1
}

(($# == 3)) || die "usage: release-github.sh <version> <commit> <directory>"
version=$1
commit=$2
files=$3
tag=v$version
repo=${GITHUB_REPOSITORY:?}
notes=$(dirname "$0")/../../docs/releases/$version.md

# An annotated tag, as those before. A lightweight one names the commit itself, an annotated one an
# object that names it.
target=$(gh api "repos/$repo/git/matching-refs/tags/$tag" \
    --jq ".[] | select(.ref == \"refs/tags/$tag\") | .object | [.type, .sha] | @tsv")
if [[ -z $target ]]; then
    object=$(gh api "repos/$repo/git/tags" -f tag="$tag" -f message="dcmkit $version" \
        -f object="$commit" -f type=commit --jq .sha)
    gh api "repos/$repo/git/refs" -f ref="refs/tags/$tag" -f sha="$object" --silent
else
    [[ $target == tag$'\t'* ]] || die "the tag $tag is there, but not an annotated one"
    tagged=$(gh api "repos/$repo/git/tags/${target#*$'\t'}" --jq .object.sha)
    [[ $tagged == "$commit" ]] || die "the tag $tag is there, on $tagged, not on $commit"
    echo "the tag $tag is there already"
fi

# The listing, unlike the release of a tag, has drafts too.
states=$(gh api --paginate "repos/$repo/releases?per_page=100" \
    --jq ".[] | select(.tag_name == \"$tag\") | .draft")
if grep -Fxq false <<<"$states"; then
    echo "the release $tag is published already"
    exit 0
fi
# gh uploads the files to a draft, publishes it when all are there, and removes it when an upload
# fails: a published release is immutable, so nothing could be added. A draft that is here now is
# one gh could not remove.
if [[ -n $states ]]; then
    gh release delete "$tag" --repo "$repo" --yes
fi
gh release create "$tag" --repo "$repo" --verify-tag --title "dcmkit $version" \
    --notes-file "$notes" "$files"/*
