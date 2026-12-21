#!/bin/sh
# Build the sandboxed Luau WebAssembly runtime embedded in the share viewer.
# Reuses `android/core-luau/src/main/cpp` (Luau VM + `component.cpp`) and
# `design/components/kit.luau` so web shares match desktop, iOS, and Android.
# Requires Emscripten (`em++`, e.g. `brew install emscripten`).
set -eu
cd "$(dirname "$0")/.."

EMXX=${EMXX:-em++}
if ! command -v "$EMXX" >/dev/null 2>&1; then
    echo "Install Emscripten (em++) to rebuild the share viewer's Luau WASM assets" >&2
    exit 1
fi

CPP_DIR="android/core-luau/src/main/cpp"
LUAU_DIR="$CPP_DIR/luau"
BRIDGE="crates/sheprd-relay/src/viewer/luau/wasm.cpp"
KIT="design/components/kit.luau"
OUT_DIR="crates/sheprd-relay/src/viewer/assets"

BUILD_DIR=$(mktemp -d "${TMPDIR:-/tmp}/sheprd-luau-wasm.XXXXXX")
trap 'rm -rf "$BUILD_DIR"' EXIT

# Convert design/components/kit.luau into a C byte array included by wasm.cpp.
python3 - "$KIT" "$BUILD_DIR/kit_luau.inc" <<'PY'
import sys
data = open(sys.argv[1], "rb").read()
with open(sys.argv[2], "w", encoding="ascii") as out:
    for i in range(0, len(data), 16):
        chunk = data[i:i + 16]
        out.write(",".join(str(b) for b in chunk) + ",\n")
PY

INCLUDES="-I$CPP_DIR -I$BUILD_DIR \
  -isystem $LUAU_DIR/Common/include \
  -isystem $LUAU_DIR/Compiler/include \
  -isystem $LUAU_DIR/VM/include \
  -isystem $LUAU_DIR/Ast/include \
  -isystem $LUAU_DIR/Bytecode/include \
  -isystem $LUAU_DIR/Compiler/src \
  -isystem $LUAU_DIR/VM/src"

# Use JS-based C++ exceptions (`-fexceptions`) rather than Wasm EH so the
# bundle works across every browser version while `-sDYNAMIC_EXECUTION=0`
# preserves the share viewer's strict CSP (no `unsafe-eval`).
COMMON_FLAGS="-std=c++17 -fexceptions -ffunction-sections -fdata-sections -fno-rtti"

OBJS=""
compile_group() {
    opt="$1"
    warn="$2"
    shift 2
    for src in "$@"; do
        base=$(echo "$src" | tr '/.' '__')
        obj="$BUILD_DIR/$base.o"
        # shellcheck disable=SC2086
        "$EMXX" $COMMON_FLAGS $opt $warn $INCLUDES -c "$src" -o "$obj" &
        OBJS="$OBJS $obj"
    done
    wait
}

# Compile Luau third-party sources (suppressing upstream warnings, -O2 for VM, -Os for rest).
compile_group "-Os" "-w" \
    "$LUAU_DIR"/Ast/src/*.cpp \
    "$LUAU_DIR"/Bytecode/src/*.cpp \
    "$LUAU_DIR"/Common/src/*.cpp \
    "$LUAU_DIR"/Compiler/src/*.cpp

compile_group "-O2" "-w" \
    "$LUAU_DIR"/VM/src/*.cpp

compile_group "-O2" "-Wall -Wextra -Werror" \
    "$CPP_DIR/component.cpp" \
    "$BRIDGE"

# shellcheck disable=SC2086
"$EMXX" $COMMON_FLAGS -O2 \
    $OBJS \
    -o "$OUT_DIR/luau.js" \
    -sMODULARIZE=1 \
    -sEXPORT_ES6=1 \
    -sEXPORT_NAME=createSheprdLuau \
    -sENVIRONMENT=worker,node \
    -sFILESYSTEM=0 \
    -sDYNAMIC_EXECUTION=0 \
    -sALLOW_MEMORY_GROWTH=1 \
    -sINITIAL_MEMORY=16777216 \
    -sMAXIMUM_MEMORY=67108864 \
    -sSTACK_SIZE=1048576 \
    -sNO_EXIT_RUNTIME=1 \
    -sEXPORTED_FUNCTIONS='["_luau_alloc","_luau_free","_component_create","_component_destroy","_component_load","_component_update","_component_view","_component_out_ptr","_component_out_len"]' \
    -sEXPORTED_RUNTIME_METHODS='["HEAPU8"]' \
    -Wl,--gc-sections

# Verify the generated loader respects the share viewer's strict CSP.
if grep -Eq '\b(eval|Function)\s*\(' "$OUT_DIR/luau.js"; then
    echo "FAIL: generated luau.js contains dynamic code execution" >&2
    exit 1
fi

chmod 644 "$OUT_DIR/luau.js" "$OUT_DIR/luau.wasm"
ls -lh "$OUT_DIR/luau.js" "$OUT_DIR/luau.wasm"
