#!/bin/bash
# Creates a draft release, or replaces the files of an existing draft.
# Never touches a release that has been published.
set -eu -o pipefail
[[ $# == 2 ]] || { echo "Usage: $0 <tag> <directory>" >&2; exit 2; }
tag=$1
directory=$2

# Drafts are not found by tag, only in the list.
found=$(TAG=$tag gh api --paginate "repos/$GITHUB_REPOSITORY/releases?per_page=100" \
    --jq '.[] | select(.tag_name == env.TAG) | .draft')
case "$found" in
    "")
        gh release create "$tag" --draft --verify-tag --title "PR Monitor ${tag#v}" \
            --notes-file "$(dirname -- "$0")/notes.md" "$directory"/*
        ;;
    true) gh release upload "$tag" --clobber "$directory"/* ;;
    *) echo "Release $tag has already been published." >&2; exit 1 ;;
esac
