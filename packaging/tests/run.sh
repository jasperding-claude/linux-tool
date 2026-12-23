#!/bin/bash
# Tests the packaging scripts with stand-ins for the tools they call.
set -eu -o pipefail
top=$(cd -- "$(dirname -- "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
trap 'echo "Failed at line $LINENO: $BASH_COMMAND" >&2' ERR

# The command must fail with this message.
refuses() {
    local message=$1 output
    shift
    if output=$("$@" 2>&1); then
        echo "Should have failed: $*" >&2
        exit 1
    fi
    [[ $output == *"$message"* ]] || { echo "Expected '$message', got: $output" >&2; exit 1; }
}

node --test "$top"/packaging/tests/*.test.mjs

echo "== version"
fresh() {
    rm -rf "$work/repo"
    mkdir -p "$work/repo/ui"
    (cd "$top" && tar cf - Cargo.toml packaging ui/package.json src-tauri/tauri.conf.json \
        src-tauri/Cargo.toml crates/*/Cargo.toml) | tar xf - -C "$work/repo"
}
fresh
version=$("$work/repo/packaging/version.sh")
[[ $("$work/repo/packaging/version.sh" "v$version") == "$version" ]]
refuses "does not match" "$work/repo/packaging/version.sh" "$version"
refuses "does not match" "$work/repo/packaging/version.sh" "v$version.1"
sed -i.bak 's/^version = .*/version = "one"/' "$work/repo/Cargo.toml"
refuses "no valid workspace version" "$work/repo/packaging/version.sh"
fresh
sed -i.bak 's/"0\.0\.0"/"9.9.9"/' "$work/repo/ui/package.json"
refuses "must stay" "$work/repo/packaging/version.sh"
fresh
sed -i.bak 's/^{$/{\n  "version": "1.0.0",/' "$work/repo/src-tauri/tauri.conf.json"
refuses "must not have" "$work/repo/packaging/version.sh"
fresh
sed -i.bak 's/^version\.workspace.*/version = "1.0.0"/' "$work/repo/crates/agent/Cargo.toml"
refuses "must inherit" "$work/repo/packaging/version.sh"

echo "== collect"
files=(PR-Monitor-1.0.0-arm64.dmg PR-Monitor-1.0.0-x64.dmg
    pr-monitor-agent-1.0.0-arm64.tar.gz pr-monitor-agent-1.0.0-x86_64.tar.gz)
collect="$top/packaging/release/collect.sh"
mkdir "$work/release"
for file in "${files[@]}"; do echo "$file" > "$work/release/$file"; done
"$collect" "$work/release" 1.0.0 >/dev/null
(cd "$work/release" && sha256sum --check --quiet SHA256SUMS && [[ $(wc -l < SHA256SUMS) == 4 ]])
"$collect" "$work/release" 1.0.0 >/dev/null
refuses "Missing: PR-Monitor-1.0.1" "$collect" "$work/release" 1.0.1
touch "$work/release/extra"
refuses "Unexpected files" "$collect" "$work/release" 1.0.0
rm "$work/release/extra"
for file in "${files[@]}"; do
    mv "$work/release/$file" "$work/kept"
    refuses "Missing: $file" "$collect" "$work/release" 1.0.0
    [[ ! -e $work/release/SHA256SUMS ]]
    : > "$work/release/$file"
    refuses "Missing: $file" "$collect" "$work/release" 1.0.0
    mv "$work/kept" "$work/release/$file"
done

echo "== draft"
mkdir "$work/bin"
stub() { printf '#!/bin/bash\n%s\n' "$2" > "$work/bin/$1"; chmod +x "$work/bin/$1"; }
# shellcheck disable=SC2016
stub gh 'if [[ $1 == api ]]; then echo -n "$FOUND"; else echo "$*" >> "$LOG"; fi'
draft() {
    : > "$work/log"
    FOUND=$1 LOG=$work/log GITHUB_REPOSITORY=a/b PATH=$work/bin:$PATH \
        "$top/packaging/release/draft.sh" v1.0.0 "$work/release"
}
draft ""
grep -q '^release create v1.0.0 --draft --verify-tag' "$work/log"
draft true
grep -q '^release upload v1.0.0 --clobber' "$work/log"
refuses "already been published" draft false
[[ ! -s $work/log ]]

echo "== mac"
fresh
build=$work/repo/packaging/mac/build.sh
# shellcheck disable=SC2016
{
    stub uname '[[ $1 == -s ]] && echo "${SYSTEM:-Darwin}" || echo arm64'
    stub xcode-select 'exit "${NO_TOOLS:-0}"'
    stub cargo ''
    stub rustup ''
    stub node 'echo licences'
    stub codesign 'exit "${BAD_SIGNATURE:-0}"'
    stub defaults 'echo "$BUILT"'
    stub shasum 'echo "sum $3"'
    stub npm 'echo "$* identity=${APPLE_SIGNING_IDENTITY-unset} certificate=${APPLE_CERTIFICATE-unset}" >> "$LOG"
if [[ $* == *build* ]]; then
    dir=$CARGO_TARGET_DIR/$TARGET/release/bundle/dmg
    mkdir -p "$dir"
    echo image > "$dir/PR Monitor_x.dmg"
fi'
}
mac() {
    LOG=$work/log BUILT=${BUILT:-$version} PATH=$work/bin:$PATH "$build" "$@"
}
: > "$work/log"
APPLE_CERTIFICATE='' APPLE_SIGNING_IDENTITY=me TARGET=aarch64-apple-darwin mac >/dev/null
[[ $(cat "$work/repo/dist/PR-Monitor-$version-arm64.dmg") == image ]]
grep -q 'build --target aarch64-apple-darwin --bundles app,dmg .*identity=me certificate=unset' "$work/log"
TARGET=x86_64-apple-darwin mac x86_64 >/dev/null
[[ -f $work/repo/dist/PR-Monitor-$version-x64.dmg ]]
export TARGET=aarch64-apple-darwin
SYSTEM=Linux refuses "only be built on macOS" mac
NO_TOOLS=1 refuses "xcode-select --install" mac
BUILT=0.0.1 refuses "says version 0.0.1" mac
BAD_SIGNATURE=1 refuses "" mac
refuses "Usage" mac riscv

echo "Packaging scripts passed."
