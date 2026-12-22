#!/usr/bin/env bash
# Captures every Design Catalog page (docs/mobile-design-system.md) on a running
# Android emulator or device, in dark and light, as PNGs in
# android/build/catalog-shots/PAGE-APPEARANCE.png.
#
# Builds and installs the direct debug APK (the catalog opens only in debug
# builds), then launches MainActivity with `--ez catalog true --es catalogPage ID
# --es catalogAppearance dark|light` for each page; the extra wins over an
# appearance saved in Settings. A page taller than the screen is scrolled and saved as
# PAGE-APPEARANCE-2.png and so on, until it stops moving. Animations are
# removed while it runs; the device's night mode and animation scale are
# restored when done.
#
# Takes:
#   ANDROID_SERIAL       device to use when several are attached (adb's own variable)
#   CATALOG_PAGES        space-separated page IDs (default: every page)
#   CATALOG_APPEARANCES  "dark light" (default), or one of them
#   CATALOG_SKIP_BUILD   set to 1 to reuse the APK already built
set -euo pipefail
cd "$(dirname "$0")/.."

if [ -z "${JAVA_HOME:-}" ] && ! java -version >/dev/null 2>&1; then
    for candidate in /opt/homebrew/opt/openjdk@21 /usr/local/opt/openjdk@21; do
        if [ -x "$candidate/bin/java" ]; then
            export JAVA_HOME="$candidate"
            export PATH="$JAVA_HOME/bin:$PATH"
            break
        fi
    done
fi

if ! command -v adb >/dev/null 2>&1; then
    for sdk in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Library/Android/sdk" "$HOME/Android/Sdk"; do
        if [ -n "$sdk" ] && [ -x "$sdk/platform-tools/adb" ]; then
            export PATH="$sdk/platform-tools:$PATH"
            break
        fi
    done
fi
command -v adb >/dev/null 2>&1 || { echo "adb not found: install the Android platform tools or set ANDROID_HOME" >&2; exit 1; }

if [ "$(adb devices | awk 'NR > 1 && $2 == "device"' | wc -l)" -eq 0 ]; then
    echo "No emulator or device is attached (adb devices). Start one, then rerun." >&2
    exit 1
fi

package="org.sheprd.remote.debug"
activity="org.sheprd.remote.MainActivity"
apk="app/build/outputs/apk/direct/debug/app-direct-debug.apk"
pages="${CATALOG_PAGES:-foundations status lists controls surfaces terminal agent-views specimen-home specimen-settings specimen-chat specimen-create}"
appearances="${CATALOG_APPEARANCES:-dark light}"
out="build/catalog-shots"

if [ "${CATALOG_SKIP_BUILD:-0}" != "1" ]; then
    echo "Building the direct debug APK…"
    ./gradlew -q :app:assembleDirectDebug
fi
[ -f "$apk" ] || { echo "Missing $apk; build it first." >&2; exit 1; }
echo "Installing on $(adb get-serialno)…"
adb install -r -t "$apk" >/dev/null

previous_night="$(adb shell cmd uimode night | awk '{print $NF}' | tr -d '\r')"
previous_animator="$(adb shell settings get global animator_duration_scale | tr -d '\r')"
restore() {
    adb shell cmd uimode night "${previous_night:-auto}" >/dev/null 2>&1 || true
    if [ "$previous_animator" = "null" ] || [ -z "$previous_animator" ]; then
        adb shell settings delete global animator_duration_scale >/dev/null 2>&1 || true
    else
        adb shell settings put global animator_duration_scale "$previous_animator" >/dev/null 2>&1 || true
    fi
}
trap restore EXIT
# Remove animations, so the working orbit holds still and a page that stopped
# scrolling gives the same picture twice.
adb shell settings put global animator_duration_scale 0

size="$(adb shell wm size | awk '/Physical size/ {print $3}' | tr -d '\r')"
width="${size%x*}"
height="${size#*x}"

rm -f "$out"/*.png
mkdir -p "$out"
for appearance in $appearances; do
    case "$appearance" in
        dark) adb shell cmd uimode night yes >/dev/null ;;
        light) adb shell cmd uimode night no >/dev/null ;;
        *) echo "Unknown appearance $appearance (dark or light)" >&2; exit 1 ;;
    esac
    for page in $pages; do
        adb shell am force-stop "$package"
        adb shell am start -W -n "$package/$activity" --ez catalog true --es catalogPage "$page" --es catalogAppearance "$appearance" >/dev/null
        # Let the first frame and any spinners settle.
        sleep 2
        shot="$out/$page-$appearance.png"
        adb exec-out screencap -p >"$shot"
        echo "  $shot"
        for part in 2 3 4 5 6 7 8 9 10; do
            # Drag half a screen slowly (no fling), so consecutive shots overlap;
            # stop once nothing moved.
            adb shell input swipe "$((width / 2))" "$((height * 3 / 4))" "$((width / 2))" "$((height / 4))" 1500
            sleep 1
            next="$out/$page-$appearance-$part.png"
            adb exec-out screencap -p >"$next"
            if cmp -s "$shot" "$next"; then
                rm -f "$next"
                break
            fi
            shot="$next"
            echo "  $shot"
        done
    done
done
echo "Wrote $(printf '%s\n' "$out"/*.png | wc -l | tr -d ' ') screenshots to android/$out"
