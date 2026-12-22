#!/bin/bash
# Optional foreground app, separate from the VM-only app and service.
set -euo pipefail
[[ $# == 1 && $1 == *.app ]] || { echo "Usage: bash scripts/build-host-sharing.sh OUTPUT.app" >&2; exit 2; }
[[ ! -e $1 ]] || { echo "Choose a new output path" >&2; exit 1; }
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
out=$1
src=$root/macos/sheprd-host-sharing
broker=${SHEPRD_BROKER_BIN:-$root/target/debug/sheprd-machine-broker}
[[ -x "$broker" ]] || { echo 'Run cargo build --locked -p sheprd-machine-broker first.' >&2; exit 1; }
mkdir -p "$out/Contents/MacOS" "$out/Contents/Resources"
xcrun swiftc -target arm64-apple-macos14.0 -swift-version 5 "$src"/*.swift \
    "$root/macos/sheprd-machine-agent/Input.swift" -o "$out/Contents/MacOS/SheprdHostSharing"
cp "$src/Info.plist" "$out/Contents/Info.plist"
cp "$root/assets/icons/Sheprd.icns" "$out/Contents/Resources/AppIcon.icns"
cp "$broker" "$out/Contents/MacOS/sheprd-machine-broker"
codesign --force --sign - "$out/Contents/MacOS/sheprd-machine-broker"
codesign --force --sign - "$out"
codesign --verify --deep --strict "$out"
