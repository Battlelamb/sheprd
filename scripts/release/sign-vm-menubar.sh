#!/usr/bin/env bash
# Disable tracing before reading credentials, including when invoked with bash -x.
set +x
set -euo pipefail
set -E
trap 'printf "sign-vm-menubar.sh: failed at line %d\n" "$LINENO" >&2' ERR
source "$(dirname -- "$0")/common.sh"

[[ $# == 3 ]] || fail 'Usage: bash sign-vm-menubar.sh VERSION UNSIGNED_APP OUTPUT_DIR'
version_check "$1"
[[ $(uname -s) == Darwin ]] || fail 'macOS required'
[[ -d $2 && -d $3 ]] || fail 'App and existing output directory required'

for name in MACOS_CERTIFICATE_P12_BASE64 MACOS_CERTIFICATE_PASSWORD APPLE_API_PRIVATE_KEY APPLE_API_KEY_ID APPLE_API_ISSUER_ID MACOS_SIGNING_IDENTITY; do
    [[ -n ${!name:-} ]] || fail "Required environment variable: $name"
done
[[ $MACOS_SIGNING_IDENTITY == 'Developer ID Application: '* ]] || fail 'A Developer ID Application identity is required'
apple_retry_delay=${APPLE_RETRY_DELAY:-30}
[[ $apple_retry_delay =~ ^[0-9]{1,3}$ ]] || fail 'APPLE_RETRY_DELAY must be whole seconds'
command -v jq >/dev/null || fail 'jq required'

out_dir=$(cd -- "$3" && pwd)
dmg_out=$out_dir/SheprdVMMenuBar-$1-arm64-apple-darwin.dmg
zip_out=$out_dir/SheprdVMMenuBar-$1-arm64-apple-darwin.zip
new_output "$dmg_out"
new_output "$zip_out"

umask 077
tmp=$(mktemp -d "$out_dir/.sheprd-vm-menubar-sign.XXXXXX")
keychain=$tmp/signing.keychain-db
search_list_touched=0
original_keychains=()
cleanup_keychain() {
    local failed=0
    if [[ $search_list_touched == 1 ]]; then
        security list-keychains -d user -s "${original_keychains[@]}" || failed=1
    fi
    if [[ -e $keychain ]]; then
        security delete-keychain "$keychain" >/dev/null 2>&1 || failed=1
    fi
    return "$failed"
}
cleanup() {
    status=$?
    trap - EXIT
    cleanup_keychain || status=1
    rm -rf -- "$tmp" || status=1
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

search_list=$(security list-keychains -d user)
while IFS= read -r line; do
    [[ -z $line ]] && continue
    [[ $line =~ ^[[:space:]]*\"(.*)\"[[:space:]]*$ ]] || fail 'Cannot parse keychain search list'
    original_keychains+=("${BASH_REMATCH[1]}")
done <<< "$search_list"

password=$(openssl rand -hex 32)
printf '%s' "$MACOS_CERTIFICATE_P12_BASE64" | base64 -D > "$tmp/certificate.p12"
printf '%s\n' "$APPLE_API_PRIVATE_KEY" > "$tmp/AuthKey.p8"
unset MACOS_CERTIFICATE_P12_BASE64 APPLE_API_PRIVATE_KEY
search_list_touched=1
security create-keychain -p "$password" "$keychain"
security list-keychains -d user -s "${original_keychains[@]}" "$keychain"
security set-keychain-settings -lut 21600 "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$tmp/certificate.p12" -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign >/dev/null
unset MACOS_CERTIFICATE_PASSWORD
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
unset password
rm "$tmp/certificate.p12"

mkdir "$tmp/image"
app=$tmp/image/SheprdVMMenuBar.app
ditto "$2" "$app"

[[ $(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist") == "$1" ]] || fail 'App version mismatch'
[[ $(plutil -extract CFBundleVersion raw "$app/Contents/Info.plist") == "$1" ]] || fail 'App build version mismatch'
[[ $(plutil -extract CFBundleExecutable raw "$app/Contents/Info.plist") == sheprd-vm-menubar ]] || fail 'App executable mismatch'
[[ $(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist") == so.pen.sheprd.vm-menubar ]] || fail 'App bundle identifier mismatch'
[[ $(plutil -extract LSUIElement raw "$app/Contents/Info.plist") == true ]] || fail 'LSUIElement must be true'

vm=$app/Contents/Helpers/SheprdVM.app
for executable in \
    "$app/Contents/MacOS/sheprd-vm-menubar" \
    "$app/Contents/MacOS/sheprd-machine-broker" \
    "$vm/Contents/MacOS/sheprd-vm"; do
    [[ -f $executable && ! -L $executable ]] || fail "Regular executable required: $executable"
    lipo "$executable" -verify_arch arm64
done

sign_with_timestamp() {
    local attempt
    for attempt in 1 2 3 4 5; do
        codesign "$@" && return 0
        ((attempt < 5)) || break
        echo "codesign failed (attempt $attempt of 5); retrying in ${apple_retry_delay}s" >&2
        sleep "$apple_retry_delay"
    done
    return 1
}

# Nested binaries first, then the outer menu bar bundle.
sign_with_timestamp --force --sign "$MACOS_SIGNING_IDENTITY" --keychain "$keychain" --options runtime --timestamp "$app/Contents/MacOS/sheprd-machine-broker"
sign_with_timestamp --force --sign "$MACOS_SIGNING_IDENTITY" --keychain "$keychain" --options runtime --entitlements "$release_root/assets/macos/SheprdVM.entitlements" --timestamp "$vm"
sign_with_timestamp --force --sign "$MACOS_SIGNING_IDENTITY" --keychain "$keychain" --options runtime --timestamp "$app/Contents/MacOS/sheprd-vm-menubar"
sign_with_timestamp --force --sign "$MACOS_SIGNING_IDENTITY" --keychain "$keychain" --options runtime --timestamp "$app"
codesign --verify --deep --strict --verbose=2 "$app"

apple() {
    local attempt
    for attempt in 1 2 3 4 5 6 7 8 9 10; do
        xcrun "$@" && return 0
        ((attempt < 10)) || break
        echo "xcrun $1 $2 failed (attempt $attempt of 10); retrying in ${apple_retry_delay}s" >&2
        sleep "$apple_retry_delay"
    done
    return 1
}

notarize() {
    apple notarytool submit "$1" --key "$tmp/AuthKey.p8" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID" --wait --output-format json > "$tmp/notary.json"
    jq -e -s 'length == 1 and (.[0] | type == "object" and .status == "Accepted")' "$tmp/notary.json" >/dev/null || fail 'Notarization did not return Accepted'
}

ditto -c -k --keepParent "$app" "$tmp/SheprdVMMenuBar-submit.zip"
notarize "$tmp/SheprdVMMenuBar-submit.zip"
apple stapler staple "$app"
apple stapler validate "$app"
codesign --verify --deep --strict --verbose=2 "$app"
spctl --assess --type execute --verbose=2 "$app"

# Archive the signed, stapled bundle for zip distribution.
ditto -c -k --sequesterRsrc --keepParent "$app" "$tmp/SheprdVMMenuBar.zip"

# Build, sign, notarize, and staple the drag-to-Applications DMG.
ln -s /Applications "$tmp/image/Applications"
for attempt in 1 2 3 4 5; do
    hdiutil create -volname "Sheprd VM" -srcfolder "$tmp/image" -format UDZO -imagekey zlib-level=9 -ov "$tmp/SheprdVMMenuBar.dmg" && break
    ((attempt < 5)) || fail 'hdiutil could not create the disk image'
    echo "hdiutil create failed (attempt $attempt of 5); retrying in ${apple_retry_delay}s" >&2
    sleep "$apple_retry_delay"
done
sign_with_timestamp --force --sign "$MACOS_SIGNING_IDENTITY" --keychain "$keychain" --timestamp "$tmp/SheprdVMMenuBar.dmg"
notarize "$tmp/SheprdVMMenuBar.dmg"
apple stapler staple "$tmp/SheprdVMMenuBar.dmg"
apple stapler validate "$tmp/SheprdVMMenuBar.dmg"
codesign --verify --strict --verbose=2 "$tmp/SheprdVMMenuBar.dmg"
spctl --assess --type open --context context:primary-signature --verbose=2 "$tmp/SheprdVMMenuBar.dmg"

chmod 644 "$tmp/SheprdVMMenuBar.dmg" "$tmp/SheprdVMMenuBar.zip"
cleanup_keychain
search_list_touched=0
mv "$tmp/SheprdVMMenuBar.dmg" "$dmg_out"
mv "$tmp/SheprdVMMenuBar.zip" "$zip_out"
printf '%s\n%s\n' "$dmg_out" "$zip_out"
