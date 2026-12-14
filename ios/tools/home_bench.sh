#!/bin/sh
# Measures scrolling Home in a simulator: the app built optimized (with the
# DEBUG launch arguments kept), the demo repeated to a busy fleet's size,
# its computers reporting every 0.3 s, a fresh launch each run.
# See SheprdRemote/Demo/HomeBench.swift for what a run measures.
#
#   ios/tools/home_bench.sh SIMULATOR_UDID [RUNS] [SCALE]
set -eu

device=${1:?usage: home_bench.sh SIMULATOR_UDID [RUNS] [SCALE]}
runs=${2:-5}
scale=${3:-20}
churn=${CHURN:-YES}
engine=${ENGINE:-swift}
case "$engine" in
    swift|luau) ;;
    *) echo 'ENGINE must be swift or luau' >&2; exit 2 ;;
esac
# TAB=workspaces measures that tab instead (`-tab`), or SCREEN=home|workspaces|prs|issues|chat.
tab=${TAB:-home}
screen=${SCREEN:-$tab}
cd "$(dirname "$0")/.."
bundle=so.pen.herdr.remote
derived=build/bench

if [ "${SKIP_BUILD:-0}" != "1" ]; then
    xcodegen -q
    xcodebuild -project SheprdRemote.xcodeproj -scheme SheprdRemote -configuration Debug \
        -destination "platform=iOS Simulator,id=$device" -derivedDataPath "$derived" \
        SWIFT_OPTIMIZATION_LEVEL=-O GCC_OPTIMIZATION_LEVEL=s SWIFT_COMPILATION_MODE=wholemodule \
        CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= -quiet build
    xcrun simctl boot "$device" 2>/dev/null || true
    xcrun simctl install "$device" "$derived/Build/Products/Debug-iphonesimulator/SheprdRemote.app"
fi

out=$(mktemp -d /tmp/home-bench.XXXXXX)
i=1
while [ "$i" -le "$runs" ]; do
    xcrun simctl terminate "$device" "$bundle" 2>/dev/null || true
    data=$(xcrun simctl get_app_container "$device" "$bundle" data)
    rm -f "$data/Documents/home-bench.json"
    case "$screen" in
        prs)
            xcrun simctl launch "$device" "$bundle" -demo YES -hideDemoBar YES -provisionalAlerts YES \
                -demoChurn "$churn" -gitHubDemo bench -tab pullRequests -githubSection prs \
                -pullRequestsEngine swift -homeBench YES >/dev/null
            ;;
        issues)
            xcrun simctl launch "$device" "$bundle" -demo YES -hideDemoBar YES -provisionalAlerts YES \
                -demoChurn "$churn" -gitHubDemo bench -tab pullRequests -githubSection issues \
                -pullRequestsEngine swift -homeBench YES >/dev/null
            ;;
        chat)
            xcrun simctl launch "$device" "$bundle" -demo YES -hideDemoBar YES -provisionalAlerts YES \
                -demoChurn "$churn" -sampleChat bench -homeBench YES >/dev/null
            ;;
        *)
            xcrun simctl launch "$device" "$bundle" -demo YES -hideDemoBar YES -provisionalAlerts YES \
                -agentsEngine "$engine" -demoScale "$scale" -demoChurn "$churn" -homeBench YES -tab "$screen" >/dev/null
            ;;
    esac
    waited=0
    until [ -f "$data/Documents/home-bench.json" ] || [ "$waited" -ge 120 ]; do
        sleep 1
        waited=$((waited + 1))
    done
    cp "$data/Documents/home-bench.json" "$out/run-$i.json"
    echo "run $i: $(cat "$out/run-$i.json")"
    i=$((i + 1))
done
xcrun simctl terminate "$device" "$bundle" 2>/dev/null || true

python3 - "$out" "$screen" "$engine" "$churn" <<'EOF'
import json, pathlib, statistics, sys
runs = [json.loads(p.read_text()) for p in sorted(pathlib.Path(sys.argv[1]).glob("*.json"))]
for run in runs:
    if "error" in run:
        sys.exit(run["error"])
    if sys.argv[2] == "home":
        if run.get("engine") != sys.argv[3] or run.get("fallbacks"):
            sys.exit("Agents did not run the selected engine cleanly")
        if sys.argv[3] == "luau":
            # A static fleet can keep all of its initially native rows.
            static = sys.argv[4].lower() in {"no", "false", "0"}
            reused = static and run.get("firstPopulationUsedLuau") is False and run.get("layoutRevision") == 0
            if not run.get("layoutReady") or not (run.get("luauRows") or reused):
                sys.exit("Agents did not prepare a usable Luau layout")
for key, label in [
    ("engineSetupMs", "Engine setup, ms"),
    ("firstPopulationMs", "First populated model including engine setup, ms"),
    ("hitchMsPerS", "Hitch time while scrolling, ms/s"),
    ("hitches", "Hitched frames per run"),
    ("frames", "Frames per run"),
    ("medianFrameMs", "Median frame, ms"),
    ("worstFrameMs", "Worst frame, ms"),
]:
    values = [run[key] for run in runs if key in run]
    if values:
        print(f"{label}: median {statistics.median(values):.2f} (runs: {', '.join(f'{v:.1f}' for v in values)})")
EOF
