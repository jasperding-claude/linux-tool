#!/bin/bash
# Checks that a directory holds exactly the files of a release and writes SHA256SUMS.
set -eu -o pipefail
[[ $# == 2 ]] || { echo "Usage: $0 <directory> <version>" >&2; exit 2; }
cd -- "$1"
version=$2
files=(
    "PR-Monitor-$version-arm64.dmg"
    "PR-Monitor-$version-x64.dmg"
    "pr-monitor-agent-$version-arm64.tar.gz"
    "pr-monitor-agent-$version-x86_64.tar.gz"
)
rm -f SHA256SUMS
for file in "${files[@]}"; do
    [[ -f $file && -s $file ]] || { echo "Missing: $file" >&2; exit 1; }
done
found=$(find . -mindepth 1 | wc -l)
if [[ $found -ne ${#files[@]} ]]; then
    echo "Unexpected files:" >&2
    find . -mindepth 1 >&2
    exit 1
fi
sha256sum -- "${files[@]}" > SHA256SUMS
cat SHA256SUMS
