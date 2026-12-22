#!/bin/sh
# Builds Sheprd signed for the team's registered devices and shares it with
# paired phones, to install over the air from anywhere (docs in
# ios/README.md, "Over-the-air builds").
#
# Interactively on a Mac, it signs with the login keychain and Xcode's
# signed-in account. For headless/SSH/agent sessions (where the login
# keychain is locked), run `just ios-ota-key` once to populate
# ~/.config/sheprd/ios-ota (or pass IOS_SIGNING_P12_BASE64 /
# IOS_SIGNING_P12_PATH + IOS_SIGNING_P12_PASSWORD and optionally ASC_KEY_P8 /
# ASC_KEY_PATH + ASC_KEY_ID + ASC_ISSUER_ID).
#
# Takes APPLE_TEAM_ID (default the Sheprd team), BUILD_NUMBER (default the
# UTC time, YYYYMMDDHHMM), IOS_OTA_SIGNING_DIR (default
# ~/.config/sheprd/ios-ota), and SHEPRD (the sheprd command; default the one
# on PATH, else the installed app's).
set -eu
caller_pwd=$PWD
resolve_caller_path() {
    case "$1" in
        /*) printf '%s' "$1" ;;
        *) printf '%s/%s' "$caller_pwd" "$1" ;;
    esac
}

if [ -n "${IOS_OTA_SIGNING_DIR:-}" ]; then
    IOS_OTA_SIGNING_DIR=$(resolve_caller_path "$IOS_OTA_SIGNING_DIR")
fi
if [ -n "${IOS_SIGNING_P12_PATH:-}" ]; then
    IOS_SIGNING_P12_PATH=$(resolve_caller_path "$IOS_SIGNING_P12_PATH")
fi
if [ -n "${ASC_KEY_PATH:-}" ]; then
    ASC_KEY_PATH=$(resolve_caller_path "$ASC_KEY_PATH")
fi

cd "$(dirname "$0")/.."

team=${APPLE_TEAM_ID:-VJAHQVZ96V}
build=${BUILD_NUMBER:-$(date -u +%Y%m%d%H%M)}
xcodegen_cmd=${XCODEGEN:-xcodegen}
xcodebuild_cmd=${XCODEBUILD:-xcodebuild}

signing_dir=""
if [ -n "${IOS_OTA_SIGNING_DIR:-}" ]; then
    if [ ! -d "$IOS_OTA_SIGNING_DIR" ]; then
        echo "IOS_OTA_SIGNING_DIR does not exist: $IOS_OTA_SIGNING_DIR" >&2
        exit 1
    fi
    signing_dir=$IOS_OTA_SIGNING_DIR
elif [ -d "$HOME/.config/sheprd/ios-ota" ]; then
    signing_dir="$HOME/.config/sheprd/ios-ota"
fi

read_first_line() {
    IFS= read -r line < "$1" || [ -n "$line" ]
    printf '%s' "$line"
}

if [ -z "${IOS_SIGNING_P12_BASE64:-}" ] && [ -z "${IOS_SIGNING_P12_PATH:-}" ] && \
    [ -n "$signing_dir" ] && [ -f "$signing_dir/signing.p12" ]; then
    IOS_SIGNING_P12_PATH="$signing_dir/signing.p12"
    if [ -z "${IOS_SIGNING_P12_PASSWORD:-}" ] && [ -f "$signing_dir/signing.passphrase" ]; then
        IOS_SIGNING_P12_PASSWORD=$(read_first_line "$signing_dir/signing.passphrase")
    fi
fi

. tools/signing.sh
tmp=$(mktemp -d)
cleanup() {
    signing_cleanup
    rm -rf "$tmp"
}
trap cleanup EXIT

asc_key_path=""
if [ -n "${ASC_KEY_P8:-}" ]; then
    asc_key_path="$tmp/AuthKey.p8"
    (umask 077 && printf '%s\n' "$ASC_KEY_P8" > "$asc_key_path")
elif [ -n "${ASC_KEY_PATH:-}" ]; then
    if [ ! -f "$ASC_KEY_PATH" ]; then
        echo "ASC_KEY_PATH does not exist: $ASC_KEY_PATH" >&2
        exit 1
    fi
    asc_key_path=$ASC_KEY_PATH
elif [ -n "$signing_dir" ] && [ -f "$signing_dir/auth-key.p8" ]; then
    asc_key_path="$signing_dir/auth-key.p8"
fi

asc_key_id=${ASC_KEY_ID:-}
if [ -z "$asc_key_id" ] && [ -n "$signing_dir" ] && [ -f "$signing_dir/asc-key-id" ]; then
    asc_key_id=$(read_first_line "$signing_dir/asc-key-id")
fi

asc_issuer_id=${ASC_ISSUER_ID:-}
if [ -z "$asc_issuer_id" ] && [ -n "$signing_dir" ] && [ -f "$signing_dir/asc-issuer-id" ]; then
    asc_issuer_id=$(read_first_line "$signing_dir/asc-issuer-id")
fi

if [ -n "$asc_key_path" ] && { [ -z "$asc_key_id" ] || [ -z "$asc_issuer_id" ]; }; then
    echo "App Store Connect key needs both ASC_KEY_ID and ASC_ISSUER_ID (or asc-key-id and asc-issuer-id in $signing_dir)." >&2
    exit 1
fi

signing_setup "$tmp"

run_xcodebuild() {
    if [ -n "$asc_key_path" ]; then
        "$xcodebuild_cmd" "$@" -allowProvisioningUpdates \
            -authenticationKeyPath "$asc_key_path" \
            -authenticationKeyID "$asc_key_id" \
            -authenticationKeyIssuerID "$asc_issuer_id"
    else
        "$xcodebuild_cmd" "$@" -allowProvisioningUpdates
    fi
}

work=build/ota
rm -rf "$work"
mkdir -p "$work"

cat > "$work/ExportOptions.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>method</key><string>debugging</string>
<key>teamID</key><string>$team</string>
<key>signingStyle</key><string>automatic</string>
<key>manageAppVersionAndBuildNumber</key><false/>
</dict></plist>
PLIST

echo "Generating the Xcode project…"
"$xcodegen_cmd" -q
echo "Archiving Sheprd, build $build (several minutes; xcodebuild prints only errors)…"
run_xcodebuild archive -project SheprdRemote.xcodeproj -scheme SheprdRemote \
    -destination 'generic/platform=iOS' -archivePath "$work/SheprdRemote.xcarchive" \
    DEVELOPMENT_TEAM="$team" CURRENT_PROJECT_VERSION="$build" \
    SHEPRD_APP_INSTALL=APP_INSTALL \
    -quiet
echo "Archived. Exporting for the team's devices…"
# The export copies with /usr/bin/rsync, which starts the first `rsync` on
# PATH at its other end; Homebrew's rejects Apple's options.
PATH=/usr/bin:/bin:/usr/sbin:/sbin run_xcodebuild -exportArchive \
    -archivePath "$work/SheprdRemote.xcarchive" \
    -exportOptionsPlist "$work/ExportOptions.plist" -exportPath "$work/export" \
    -quiet
ipa=$(find "$work/export" -maxdepth 1 -name '*.ipa' | head -n 1)
if [ -z "$ipa" ]; then
    echo "The export made no .ipa." >&2
    exit 1
fi
# A name per build, so each share is its own link.
named="$work/Sheprd-$build.ipa"
mv "$ipa" "$named"
echo "Built $named ($(du -h "$named" | cut -f1 | tr -d ' ')). Sharing it with paired phones…"
sheprd=${SHEPRD:-$(command -v sheprd || echo /Applications/Sheprd.app/Contents/MacOS/sheprd)}
"$sheprd" phone share "$named"
