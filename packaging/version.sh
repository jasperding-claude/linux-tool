#!/bin/bash
# Prints the version, after checking that Cargo.toml is its only source.
# With a tag, also checks that the tag belongs to this version.
set -eu -o pipefail
[[ $# -le 1 ]] || { echo "Usage: $0 [tag]" >&2; exit 2; }
cd -- "$(dirname -- "$0")/.."

fail() { echo "$*" >&2; exit 1; }

version=$(sed -n '/^\[workspace\.package\]/,/^\[[^w]/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] ||
    fail "Cargo.toml has no valid workspace version."
if grep -Eq '^  "version"' src-tauri/tauri.conf.json; then
    fail "src-tauri/tauri.conf.json must not have a version of its own."
fi
grep -Eq '^  "version": "0\.0\.0",$' ui/package.json ||
    fail 'The version in ui/package.json must stay "0.0.0".'
for manifest in crates/*/Cargo.toml src-tauri/Cargo.toml; do
    grep -Eq '^version\.workspace = true$' "$manifest" ||
        fail "$manifest must inherit the workspace version."
done
if [[ $# == 1 && $1 != "v$version" ]]; then
    fail "Tag $1 does not match version $version."
fi
echo "$version"
