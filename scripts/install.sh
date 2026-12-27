#!/bin/sh
# Puts dist.noindex/LlmManager.app into the folder for apps, or replaces the version that is there.
#
# Usage: scripts/install.sh [folder]    without a folder: /Applications
#
# The new version is copied completely before the exchange, which only renames. So the folder never
# has half an app, and the former version comes back if something goes wrong.
set -eu

name=LlmManager.app
identifier=local.llm-manager
program=llm-manager

fail() {
    echo "install.sh: $1" >&2
    exit 1
}

identifier_of() {
    plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist" 2>/dev/null || true
}

# From any folder, also one that was started in the terminal or by another user. The app is never
# ended from here: only the app itself can ask what should happen to downloads and tests.
refuse_while_running() {
    status=0
    pids=$(pgrep -a -x "$program") || status=$?
    case $status in
    0) ;;
    1) return ;;
    *) fail "cannot find out whether LlmManager is open" ;;
    esac
    pid=$(echo "$pids" | head -n 1)
    fail "LlmManager is open: $(ps -o comm= -p "$pid" || true)
Quit it first: click its icon in the menu bar and choose \"Quit LlmManager\" (\"LlmManager beenden\"),
or press Command-Q in its window. Then start this script again. Nothing was changed."
}

[ $# -le 1 ] || fail "too many arguments. Usage: scripts/install.sh [folder]"
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
new="$root/dist.noindex/$name"
folder=${1:-/Applications}

[ -d "$new" ] || fail "there is no $new. Run scripts/bundle.sh first."
[ -d "$folder" ] || fail "there is no folder $folder"
folder=$(CDPATH='' cd -- "$folder" && pwd)
[ -w "$folder" ] || fail "you may not write into $folder"
app="$folder/$name"
# In the same folder, because only there a move is nothing but a new name.
work="$folder/.LlmManager-install"

refuse_while_running
if [ -d "$work" ]; then
    # An earlier run was killed in the middle.
    if [ -d "$work/former/$name" ] && [ ! -e "$app" ]; then
        mv "$work/former/$name" "$app"
    fi
    rm -rf "$work"
fi
if [ -L "$app" ]; then
    fail "$app is a link. Nothing was changed."
fi
if [ -e "$app" ] && [ "$(identifier_of "$app")" != "$identifier" ]; then
    fail "$app is another app with the same name. Nothing was changed."
fi

# At every end, also after Control-C
finish() {
    if [ -d "$work/former/$name" ] && [ ! -e "$app" ]; then
        if ! mv "$work/former/$name" "$app"; then
            echo "install.sh: the former version is still in $work/former" >&2
            return
        fi
        echo "install.sh: the former version is back" >&2
    fi
    rm -rf "$work"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM

mkdir "$work" "$work/new" "$work/former"
ditto "$new" "$work/new/$name"
codesign --verify --strict "$work/new/$name" ||
    fail "the new version is damaged. Run scripts/bundle.sh again."
[ "$(identifier_of "$work/new/$name")" = "$identifier" ] || fail "$new is another app"

# Copying takes a moment, in which somebody can open the app.
refuse_while_running
if [ -d "$app" ]; then
    mv "$app" "$work/former/$name" ||
        fail "cannot replace $app. macOS may ask whether this terminal may change apps:
System Settings > Privacy & Security > App Management"
fi
mv "$work/new/$name" "$app"

version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
echo "LlmManager $version: $app"
