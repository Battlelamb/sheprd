#!/bin/sh
# Builds the app, runs its Design Catalog (docs/mobile-design-system.md) in
# a simulator, and saves one PNG per catalog page per appearance.
# Usage: ios/tools/catalog-shots.sh [OUT_DIR] [PAGE...]
# OUT_DIR defaults to ios/build/catalog-shots; with no PAGE, every page.
# CATALOG_DEVICE names the simulator (default "iPhone 17 Pro", newest
# runtime) or gives its UDID; CATALOG_APPEARANCES defaults to "dark light".
# Each page is launched with -catalogAppearance, which wins over an
# appearance saved in Settings.
set -eu
cd "$(dirname "$0")/.."
out="${1:-build/catalog-shots}"
[ $# -gt 0 ] && shift
pages="${*:-foundations identity lists controls surfaces agent-views terminal specimen-home specimen-settings specimen-chat specimen-sheet}"
appearances="${CATALOG_APPEARANCES:-dark light}"
device="${CATALOG_DEVICE:-iPhone 17 Pro}"
bundle=so.pen.herdr.remote

case "$device" in
  *-*-*-*-*) udid="$device" ;;
  # The newest runtime last: older ones may sit below the deployment target.
  *) udid=$(xcrun simctl list devices available | grep "    $device (" | tail -1 | sed -E 's/.*\(([0-9A-F-]{36})\).*/\1/') ;;
esac
[ -n "$udid" ] || { echo "no simulator named $device" >&2; exit 1; }

xcodegen -q
xcodebuild -project SheprdRemote.xcodeproj -scheme SheprdRemote -destination "platform=iOS Simulator,id=$udid" \
  -derivedDataPath build CODE_SIGNING_ALLOWED=NO -quiet build
xcrun simctl boot "$udid" 2>/dev/null || true
xcrun simctl bootstatus "$udid" >/dev/null
xcrun simctl status_bar "$udid" override --time 9:41 --batteryState charged --batteryLevel 100 --wifiBars 3 --cellularBars 4
xcrun simctl install "$udid" build/Build/Products/Debug-iphonesimulator/SheprdRemote.app
mkdir -p "$out"
for appearance in $appearances; do
  xcrun simctl ui "$udid" appearance "$appearance"
  for page in $pages; do
    xcrun simctl launch --terminate-running-process "$udid" "$bundle" -catalog YES -catalogPage "$page" -catalogAppearance "$appearance" >/dev/null
    sleep 3
    xcrun simctl io "$udid" screenshot "$out/$page-$appearance.png" >/dev/null 2>&1
    echo "$out/$page-$appearance.png"
  done
done
xcrun simctl terminate "$udid" "$bundle" 2>/dev/null || true
