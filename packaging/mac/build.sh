#!/bin/bash
# Builds the disk image on a Mac. Works with the bash 3.2 that comes with macOS.
set -eu -o pipefail

fail() { echo "$*" >&2; exit 1; }

[[ $(uname -s) == Darwin ]] || fail "The Mac application can only be built on macOS."
case "${1:-$(uname -m)}" in
    arm64) arch=arm64; target=aarch64-apple-darwin ;;
    x86_64) arch=x64; target=x86_64-apple-darwin ;;
    *) fail "Usage: $0 [arm64|x86_64]" ;;
esac
xcode-select -p >/dev/null 2>&1 ||
    fail "Install the Xcode command line tools first: xcode-select --install"
command -v cargo >/dev/null || fail "Rust is missing. Run: mise install && mise exec -- $0"
command -v npm >/dev/null || fail "Node.js is missing. Run: mise install && mise exec -- $0"
if command -v rustup >/dev/null; then
    rustup target add "$target"
fi

# A missing secret arrives as an empty variable, which Tauri would try to use.
for name in APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_SIGNING_IDENTITY \
    APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID; do
    if [[ -z ${!name:-} ]]; then unset "$name"; fi
done

cd -- "$(dirname -- "$0")/../.."
root=$PWD
version=$(packaging/version.sh)
export CARGO_TARGET_DIR="$root/target"
npm --prefix ui ci
mkdir -p target dist
node packaging/licenses.mjs pr-monitor "$target" --ui > target/THIRD-PARTY-LICENSES

bundle=target/$target/release/bundle
rm -rf "$bundle"
# In CI mode the disk image is made without asking Finder to arrange its window.
CI=true npm --prefix ui run tauri -- build --target "$target" --bundles app,dmg \
    --config "$root/packaging/mac/bundle.json"

app="$bundle/macos/PR Monitor.app"
codesign --verify --deep --strict "$app"
built=$(defaults read "$root/$app/Contents/Info" CFBundleShortVersionString)
[[ $built == "$version" ]] || fail "The application says version $built instead of $version."

result=dist/PR-Monitor-$version-$arch.dmg
images=("$bundle"/dmg/*.dmg)
[[ ${#images[@]} == 1 && -f ${images[0]} ]] || fail "Expected one disk image in $bundle/dmg."
mv -f "${images[0]}" "$result"
echo
echo "$root/$result"
(cd dist && shasum -a 256 "${result#dist/}")
