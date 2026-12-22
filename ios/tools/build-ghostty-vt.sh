#!/bin/sh
# Builds libghostty-vt, upstream Ghostty's terminal emulator without its
# renderer, into SheprdRemoteCore/Frameworks/GhosttyVT.xcframework: the
# iPhone, the Apple silicon simulator, and the Mac `swift test` runs on
# (docs/ios-terminal-ghostty-spike.md, step 1). The phone's new terminal
# renderer, a Settings > Labs switch, runs on it.
#
# The output is not committed. Package.swift only links it when it exists,
# so builds without it still pass: `TermEmulator.isAvailable` is false then
# and the Labs screen says the renderer isn't built. CI caches the output
# by GHOSTTY_COMMIT below, so Zig only runs when the pin moves.
#
# After adding or removing the framework, `swift package clean` in
# SheprdRemoteCore if `swift test` fails to link: SwiftPM keeps objects built
# for the other setup.
#
# Needs Xcode and Zig 0.16.x: Ghostty's build.zig rejects any other minor
# version, 0.17 included. With mise, `mise install zig@0.16` is enough; the
# script finds it.
#
# ZIG            the zig binary to use; default the first 0.16 it finds.
# GHOSTTY_REPO   where to fetch Ghostty from (a local checkout works:
#                GHOSTTY_REPO=~/code/ghostty); default upstream on GitHub.
# GHOSTTY_CACHE  where the pinned source and Zig's cache live.
# OPTIMIZE       Zig optimize mode; default ReleaseFast.
set -eu
cd "$(dirname "$0")/../.."

# Pinned on purpose: the libghostty-vt C API still changes between commits.
# Move it deliberately and rerun `swift test --filter TermEmulator`.
GHOSTTY_COMMIT=27e8b3fa85d9cf8c7cd5ae2ced348bcb0a4fba9c

if [ "${1:-}" = --commit ]; then
    echo "$GHOSTTY_COMMIT"
    exit 0
fi

repo=${GHOSTTY_REPO:-https://github.com/ghostty-org/ghostty.git}
cache=${GHOSTTY_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/sheprd/ghostty}
optimize=${OPTIMIZE:-ReleaseFast}
src=$cache/$GHOSTTY_COMMIT
out=ios/SheprdRemoteCore/Frameworks/GhosttyVT.xcframework

ZIG_MINOR=0.16
find_zig() {
    # mise is often a shell function only, so look in its install folder too.
    for candidate in ${ZIG:-} zig "${MISE_DATA_DIR:-$HOME/.local/share/mise}"/installs/zig/"$ZIG_MINOR".*/zig; do
        case $("$candidate" version 2>/dev/null) in
        "$ZIG_MINOR".*) echo "$candidate" && return 0 ;;
        esac
    done
    return 1
}
if ! zig=$(find_zig); then
    echo "error: Zig $ZIG_MINOR.x not found; run 'mise install zig@$ZIG_MINOR' or set ZIG" >&2
    exit 1
fi

if [ ! -f "$src/build.zig" ]; then
    rm -rf "$src"
    mkdir -p "$src"
    git -C "$src" init -q
    git -C "$src" fetch -q --depth 1 "$repo" "$GHOSTTY_COMMIT"
    git -C "$src" checkout -q FETCH_HEAD
fi

(
    cd "$src"
    "$zig" build -Demit-lib-vt=true -Demit-xcframework=true -Doptimize="$optimize"
    # Upstream's simulator slice is Apple silicon only, but the app's generic
    # simulator build links Intel too, so build that one on its own.
    "$zig" build -Demit-lib-vt=true -Demit-xcframework=false -Doptimize="$optimize" \
        -Dtarget=x86_64-ios.13.0-simulator --prefix zig-out-x86_64-simulator
)

built=$src/zig-out/lib/ghostty-vt.xcframework
intel=$src/zig-out-x86_64-simulator/lib/libghostty-vt.a
for file in "$built/ios-arm64/libghostty-vt-fat.a" "$built/ios-arm64-simulator/libghostty-vt-fat.a" \
    "$built/macos-arm64_x86_64/libghostty-vt.a" "$intel"; do
    if [ ! -f "$file" ]; then
        echo "error: zig did not produce $file" >&2
        exit 1
    fi
done
simulator=$src/zig-out-x86_64-simulator/lib/simulator
mkdir -p "$simulator"
lipo -create "$built/ios-arm64-simulator/libghostty-vt-fat.a" "$intel" -output "$simulator/libghostty-vt.a"

# The module map goes in a folder named for the module: SwiftPM copies every
# binary target's headers into one include folder, where a second top-level
# module.modulemap (SheprdFleetFFI's) would collide with it.
headers=$src/zig-out-x86_64-simulator/headers
rm -rf "$headers"
mkdir -p "$headers/GhosttyVt"
cp -R "$built/ios-arm64/Headers/ghostty" "$headers/ghostty"
cat >"$headers/GhosttyVt/module.modulemap" <<'MAP'
module GhosttyVt {
    umbrella header "../ghostty/vt.h"
    export *
}
MAP

rm -rf "$out"
mkdir -p "$(dirname "$out")"
xcodebuild -create-xcframework \
    -library "$built/ios-arm64/libghostty-vt-fat.a" -headers "$headers" \
    -library "$simulator/libghostty-vt.a" -headers "$headers" \
    -library "$built/macos-arm64_x86_64/libghostty-vt.a" -headers "$headers" \
    -output "$out" >/dev/null
echo "$GHOSTTY_COMMIT" >"$out/GHOSTTY_COMMIT"
echo "Built $out (Ghostty $GHOSTTY_COMMIT, $optimize)"
