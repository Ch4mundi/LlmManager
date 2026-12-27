#!/bin/sh
# Builds dist.noindex/LlmManager.app: the release, its icon and what macOS wants to know about it.
#
# Usage: scripts/bundle.sh
#
# The app is signed without a certificate, so it is only for the Mac that has built it. Nothing is
# loaded from the internet. `CARGO_TARGET_DIR` counts as usual.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
assets="$root/crates/app/assets"
# Spotlight skips folders with this ending, so it only finds the installed app.
dist="$root/dist.noindex"
app="$dist/LlmManager.app"

fail() {
    echo "bundle.sh: $1" >&2
    exit 1
}

cd "$root"
cargo build --release --locked --offline --package llm-manager

target=$(cargo metadata --format-version 1 --no-deps --locked --offline |
    plutil -extract target_directory raw -o - -)
# path+file:///…/crates/app#llm-manager@1.0.0
version=$(cargo pkgid --locked --offline --package llm-manager)
version=${version##*[@#]}

# Whatever fails from here on, the bundle from before stays as it is.
mkdir -p "$dist"
work=$(mktemp -d "$dist/.bundle.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

new="$work/LlmManager.app"
mkdir -p "$new/Contents/MacOS" "$new/Contents/Resources"
cp "$target/release/llm-manager" "$new/Contents/MacOS/llm-manager"
cp "$assets/AppIcon.icns" "$new/Contents/Resources/AppIcon.icns"
plist="$new/Contents/Info.plist"
cp "$assets/Info.plist" "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -lint -s "$plist"

# With a version in between, macOS would not start the program, and nobody would say why.
built_for=$(otool -l "$new/Contents/MacOS/llm-manager" | awk '$1 == "minos" { print $2; exit }')
promised=$(plutil -extract LSMinimumSystemVersion raw "$plist")
newest=$(printf '%s\n%s\n' "$built_for" "$promised" | sort -t. -k1,1n -k2,2n | tail -n 1)
[ "$newest" = "$promised" ] ||
    fail "the program needs macOS $built_for, but Info.plist says $promised"

codesign --force --sign - "$new"
codesign --verify --strict "$new"

if [ -e "$app" ]; then
    mv "$app" "$work/former.app"
fi
if ! mv "$new" "$app"; then
    [ ! -e "$work/former.app" ] || mv "$work/former.app" "$app"
    fail "cannot write $app"
fi
echo "LlmManager $version: $app"
