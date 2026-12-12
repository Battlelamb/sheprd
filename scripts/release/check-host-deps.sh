#!/usr/bin/env bash
# The static host builds (build-host.sh) link with musl-gcc, which comes
# without a C++ compiler or library, so nothing they are built from may need
# one. Listing their dependencies takes a second, where the build itself runs
# only in a release, after merge.
set -euo pipefail
source "$(dirname -- "$0")/common.sh"
[[ $# == 0 ]] || fail 'Usage: bash check-host-deps.sh'
cd "$release_root"
for target in x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
    tree=$(cargo tree --locked --target "$target" --edges normal,build --prefix none \
        -p sheprd-remote-control -p sheprd-acp)
    if cplusplus=$(grep -E '^(cxx|link-cplusplus|luau0-src|mlua|mlua-sys) ' <<<"$tree" | sort -u); then
        fail "The host builds for $target would need a C++ compiler for: $cplusplus"
    fi
done
