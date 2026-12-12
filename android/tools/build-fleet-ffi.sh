#!/usr/bin/env bash
# Builds crates/sheprd-fleet-ffi for Android ABIs into android/app/src/main/jniLibs/
# Requires Android NDK (ANDROID_NDK_HOME, or the newest under ANDROID_HOME/ndk)
# and cargo-ndk (`cargo install cargo-ndk`). The app loads it for the fleet log
# and to draw Mermaid and DOT fences in chats; without it those stay code.
#
# PROFILE=debug builds faster for local work; the default is release.
# ABIS="arm64-v8a" builds fewer ABIs (default: arm64-v8a armeabi-v7a x86_64).
set -euo pipefail

cd "$(dirname "$0")/../.."

profile="${PROFILE:-release}"
flag="--release"
if [ "$profile" != "release" ]; then
    flag=""
fi

if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "error: cargo-ndk is required (install with: cargo install cargo-ndk)" >&2
    exit 1
fi

out="android/app/src/main/jniLibs"
mkdir -p "$out"

abis="${ABIS:-arm64-v8a armeabi-v7a x86_64}"
targets=()
rust_targets=()
for abi in $abis; do
    case "$abi" in
        arm64-v8a) rust_targets+=(aarch64-linux-android) ;;
        armeabi-v7a) rust_targets+=(armv7-linux-androideabi) ;;
        x86_64) rust_targets+=(x86_64-linux-android) ;;
        *) echo "error: unknown ABI $abi" >&2; exit 1 ;;
    esac
    targets+=(-t "$abi")
done
rustup target add "${rust_targets[@]}" >/dev/null

cargo ndk "${targets[@]}" -o "$out" \
    build --locked $flag -p sheprd-fleet-ffi --lib

echo "Built Android fleet FFI libraries into $out ($profile)"
