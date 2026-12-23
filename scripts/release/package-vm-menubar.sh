#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "$0")/common.sh"

ad_hoc_sign=0
if [[ ${1:-} == --ad-hoc-sign ]]; then
    ad_hoc_sign=1
    shift
fi

[[ $# == 6 ]] || fail 'Usage: bash package-vm-menubar.sh [--ad-hoc-sign] VERSION MENUBAR_BIN BROKER_BIN VM_BIN AGENT_DISK OUTPUT_DIR'
version=$1
menubar_bin=$2
broker_bin=$3
vm_bin=$4
# The disk every new Mac sees, with the installer of Sheprd Agent on it.
agent_disk=$5
output_dir=$6

[[ $version =~ ^[0-9A-Za-z][0-9A-Za-z._-]*$ ]] || fail "Invalid version: $version"
[[ $(uname -s) == Darwin ]] || fail 'macOS required'
[[ -d $output_dir ]] || fail "Existing output directory required: $output_dir"
for bin in "$menubar_bin" "$broker_bin" "$vm_bin"; do
    [[ -f $bin && ! -L $bin ]] || fail "Regular binary file required: $bin"
    [[ $(lipo -archs "$bin") == arm64 ]] || fail "arm64-only binary required: $bin"
done

[[ -s $agent_disk && ! -L $agent_disk ]] || fail "Regular disk file required: $agent_disk"

out=$(cd -- "$output_dir" && pwd)/SheprdVMMenuBar.app
new_output "$out"

tmp=$(mktemp -d "${out%/*}/.sheprd-vm-menubar.XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

app=$tmp/SheprdVMMenuBar.app
vm=$app/Contents/Helpers/SheprdVM.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$vm/Contents/MacOS"

cp "$menubar_bin" "$app/Contents/MacOS/sheprd-vm-menubar"
cp "$broker_bin" "$app/Contents/MacOS/sheprd-machine-broker"
cp "$vm_bin" "$vm/Contents/MacOS/sheprd-vm"

for executable in \
    "$app/Contents/MacOS/sheprd-vm-menubar" \
    "$app/Contents/MacOS/sheprd-machine-broker" \
    "$vm/Contents/MacOS/sheprd-vm"; do
    lipo "$executable" -verify_arch arm64
    if codesign -d "$executable" 2>/dev/null; then
        codesign --remove-signature "$executable"
    fi
    chmod 755 "$executable"
done

cp "$release_root/assets/macos/SheprdVMMenuBar-Info.plist" "$app/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null

# Verify menu-bar identity and structural host isolation (no host Accessibility or
# Screen Recording usage keys).
[[ $(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist") == so.pen.sheprd.vm-menubar ]] || fail 'Menu bar bundle identifier mismatch'
[[ $(plutil -extract CFBundleExecutable raw "$app/Contents/Info.plist") == sheprd-vm-menubar ]] || fail 'Menu bar executable mismatch'
[[ $(plutil -extract LSUIElement raw "$app/Contents/Info.plist") == true ]] || fail 'LSUIElement must be true'
for forbidden_key in NSAccessibilityUsageDescription NSScreenCaptureUsageDescription; do
    if plutil -extract "$forbidden_key" raw "$app/Contents/Info.plist" >/dev/null 2>&1; then
        fail "Forbidden host privacy key in SheprdVMMenuBar-Info.plist: $forbidden_key"
    fi
done

# Embed SheprdVM.app so the standalone menu bar app can start Virtualization.framework
# VMs even when Sheprd.app is not installed.
cp "$release_root/assets/macos/SheprdVM-Info.plist" "$vm/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string so.pen.sheprd.vm-menubar.vm "$vm/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$version" "$vm/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$vm/Contents/Info.plist"
plutil -lint "$vm/Contents/Info.plist" >/dev/null

cp "$release_root/LICENSE" "$release_root/NOTICE" "$release_root/assets/icons/Sheprd.icns" "$app/Contents/Resources/"
cp "$agent_disk" "$app/Contents/Resources/MachineAgent.img"

if [[ $ad_hoc_sign == 1 ]]; then
    codesign --force --sign - --entitlements "$release_root/assets/macos/SheprdVM.entitlements" "$vm"
    codesign --force --sign - "$app/Contents/MacOS/sheprd-machine-broker"
    codesign --force --sign - "$app"
    codesign --verify --deep --strict "$app"
fi

mv "$app" "$out"
printf '%s\n' "$out"
