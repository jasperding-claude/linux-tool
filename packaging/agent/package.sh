#!/bin/bash
# Builds the static agent and packs it with everything needed to install it.
set -eu -o pipefail
umask 022

case "${1:-}" in
    x86_64-unknown-linux-musl) arch=x86_64; machine=X86-64 ;;
    aarch64-unknown-linux-musl) arch=arm64; machine=AArch64 ;;
    *) echo "Usage: $0 <x86_64|aarch64>-unknown-linux-musl" >&2; exit 2 ;;
esac
target=$1
cd -- "$(dirname -- "$0")/../.."
version=$(packaging/version.sh)

cargo build --locked --release -p pr-monitor-agent --target "$target"
binary=${CARGO_TARGET_DIR:-target}/$target/release/pr-monitor-agent
header=$(LC_ALL=C readelf -hl "$binary")
if [[ $header != *"$machine"* || $header == *INTERP* ]]; then
    echo "Not a static $arch binary: $binary" >&2
    exit 1
fi

name=pr-monitor-agent-$version-$arch
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/$name"
install -m 0755 "$binary" packaging/agent/install.sh packaging/agent/uninstall.sh "$work/$name"
install -m 0644 LICENSE packaging/agent/pr-monitor-agent.service "$work/$name"
install -m 0644 docs/agent.md "$work/$name/README.md"
node packaging/licenses.mjs pr-monitor-agent "$target" > "$work/$name/THIRD-PARTY-LICENSES"

mkdir -p dist
tar --sort=name --owner=0 --group=0 --numeric-owner \
    --mtime="@$(git log -1 --format=%ct)" -C "$work" -cf - "$name" |
    gzip -n > "$work/package"
mv "$work/package" "dist/$name.tar.gz"
chmod 0644 "dist/$name.tar.gz"
echo "dist/$name.tar.gz"
