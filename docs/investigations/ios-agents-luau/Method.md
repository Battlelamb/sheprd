# Reproducing the Agents measurements

## Recalculate the published tables

From this directory, run the following with Python 3.10+ and assertions enabled.
This reads the archived CSVs and prints Markdown. It requires no iOS build or
network access. The script also checks pair IDs, trial counts, cache and
notification outcomes and scroll order.

```sh
python3 summarize.py | diff -u Tables.md -
```

[Tables.md](Tables.md) uses milliseconds and medians unless labeled otherwise.
CSV rows retain the original precision. Counts refer to recorded observations,
including two measurements per pair. They do not count independent users,
machines or individual frame timestamps. The 11 CSVs hold 1,293 records,
including warm-ups, exploratory measurements and one rejected diagnostic.

## Provenance

| Date (Pacific) | Files in [data](data/) | Rows | Fixture |
| --- | --- | ---: | --- |
| Dec 13 | [prototype-scroll](data/prototype-scroll.csv) | 9 | 8-agent smoke test, then 80 agents |
| Dec 13 | [probe](data/probe.csv) | 15 | Five cache reads in each of three processes |
| Dec 13 | [preload](data/preload.csv) | 22 | Cold seed plus 7 processes per mode |
| Dec 14 AM | [upstream-models](data/upstream-models.csv) | 552 | First paired session |
| Dec 14 AM | [upstream-handoff](data/upstream-handoff.csv) | 40 | Forced second model |
| Dec 14 AM | [upstream-scroll](data/upstream-scroll.csv) | 10 | Two warm-ups and eight measured runs |
| Dec 14 AM | [excluded](data/excluded.csv) | 1 | Invalid linking experiment |
| Dec 14 PM | [reuse-handoff](data/reuse-handoff.csv) | 80 | Observed before and after |
| Dec 14 PM | [reuse-models](data/reuse-models.csv) | 552 | Second paired session |
| Dec 14 PM | [reuse-scroll](data/reuse-scroll.csv) | 10 | Two warm-ups and eight measured runs |
| Dec 14 PM | [static](data/static.csv) | 2 | Periodic updates disabled |

The December 13 runs used an iPhone 17 simulator on iOS 26.5. The early
prototype and probes were working versions before the first commit. No
immutable build IDs survive for those intermediate edits. The original
template implementation is [Sheprd 2cb982628](https://github.com/sheprd-labs/sheprd/commit/2cb982628e575e0e0b11157a75b89bf76bbb8246)
with moonswift `bf66613644a384229b3574ae96afa04b45ddb58b`.

December 14 used an Apple M4 Max, Xcode 27.2, arm64 iPhone 17 simulator,
iOS 27.2 and [Moonframe 8977dba1](https://github.com/moonframehq/moonframe/commit/8977dba15bd58753c8c38de5b33b2e4dad861027).
The AM session and PM baseline used [Sheprd 25ed0409c](https://github.com/sheprd-labs/sheprd/commit/25ed0409c79ed53c3ae4cd3fc1089e4394d49c9c).
The PM candidate added the `layoutRevision` changes on that base, recorded in
[Sheprd 5ebfaf717](https://github.com/sheprd-labs/sheprd/commit/5ebfaf7174f48edd96ff660962cd489d0fd08851).
[Sources.sha256](Sources.sha256) identifies the four changed app files and
bundled Luau view at measurement time, before the VoiceOver fix. From the
repo root, verify those exact files without changing the checkout.

```sh
while read -r digest path; do
  actual=$(git show "5ebfaf717:$path" | shasum -a 256 | cut -d ' ' -f 1)
  test "$actual" = "$digest" || exit 1
done < docs/investigations/ios-agents-luau/Sources.sha256
```

### Build differences

- The December 13 80-agent prototype runs and preload benchmark used optimized
  app objects with Debug controls. The separate eight-agent smoke run only
  checked the path. The simulator launcher stalled during migration for the
  preload version, so its results are headless model measurements only.
- The December 14 full optimized build hit the five-minute command limit.
  Both settings in each scroll session used the same locally signed app.
  The focused build compiled [22 primary files](Optimized.txt) with Swift 6
  `-O -D DEBUG -enable-testing`, targeting `arm64-apple-ios26.4-simulator`.
  The other app files used the Debug build. The linker used optimized package
  objects, including MoonKit, CLuau and SheprdRemoteCore. The simulator runtime
  differs from the deployment target.
- To reconstruct that mix, generate Debug build-for-testing outputs and
  optimized package objects from the same sources. Use Xcode's Swift input
  list and module maps, select the paths in Optimized.txt relative to `ios/`
  as the primary files and compile them with `swiftc -frontend -c`. Replace
  the corresponding entries in a copy of the app link file list and point
  the package entries at the optimized products. Replay Xcode's debug dylib
  link command against that list, sign the dylib ad hoc, copy into a temporary
  app bundle, sign the copy preserving entitlements and install it on a
  disposable simulator. Keep the build products for the model harnesses.
- A separate exploratory executable emitted duplicate Objective-C class
  warnings after linking two copies of dependencies. Its single diagnostic
  row is preserved in excluded.csv and omitted from all tables. It requested
  a cache read and missed. Its final two columns are the upper middle values
  of 30 timings each, after four update warm-ups. The measured harnesses
  linked the single app dylib. An unsigned copy failed to load before timing.
- The host was busy with other builds. We kept all recorded timed trials.
  Warm-ups for model runs were skipped by the Swift harnesses before logging.
  Scrolling produced per-run aggregates only. Individual frame traces,
  memory samples and physical-device measurements were never collected.

## Repeat the scrolling protocol

Use an empty, dedicated simulator with no live overlays. Set `UDID` to its
identifier. The script terminates Sheprd on that simulator between trials.
From the repo root, run `just ios-fleet-ffi` first. The following recipe uses
the normal optimized Debug build for a **new** session. For the historical
mixed build, install the prepared copy first and set `skip=1` from the start.
Preserve each line beginning with `run 1:` as a JSON result. Keep later
sessions in a new directory so the December evidence stays intact.

```sh
set -eu
: "${UDID:?select a disposable simulator}"
results=$(mktemp -d)
skip=0
for trial in swift-warmup luau-warmup luau-1 swift-1 swift-2 luau-2 swift-3 luau-3 luau-4 swift-4; do
  SKIP_BUILD="$skip" ENGINE="${trial%-*}" CHURN=YES SCREEN=home \
    ios/tools/home_bench.sh "$UDID" 1 20 > "$results/$trial.log"
  skip=1
done
SKIP_BUILD=1 ENGINE=luau CHURN=NO SCREEN=home \
  ios/tools/home_bench.sh "$UDID" 1 20 > "$results/static.log"
echo "$results"
```

Each invocation starts a fresh process. Scale 20 gives 80 agents. Demo updates
arrive every 300 ms. HomeBench waits four seconds, then FrameClock uses
CADisplayLink to scroll four round trips at 3,000 points/s. The first Luau
launch seeds the disk cache. Exclude both warm-ups. Use a second static run
starting at second zero of a minute to avoid relative-time invalidation.
The prototype used single Swift then Luau trials followed by three Luau
and three Swift launches after the input-cache change.

- `swift` selects UIKit. Check `list`, `agents`, `contentHeight` and
  `maxFramesPerSecond` for comparable fixtures. Frames and hitches are
  summed across trials. FPS is total frames divided by total seconds.
- `medianFrameMs` and `worstFrameMs` describe each run. The reported worst
  is the maximum. A hitch is an interval exceeding 1.5 times the expected
  interval. `hitchMsPerS` sums excess time over expected for those frames,
  in milliseconds per second. Tables show the median run ratio.
- `engineSetupMs` is synchronous controller setup. `firstPopulationMs`
  includes that setup and the first nonempty model, ending before applying it
  to the table. It excludes launch, async waits, later refreshes and painting.
  Early prototype metrics predate the separate setup and readiness fields.
- `layoutPrefetched` samples readiness as the controller chooses the engine.
  `firstPopulationUsedLuau` samples readiness at the first nonempty model.
  `layoutCacheHit` describes eventual plan origin. `layoutReady` and
  `layoutRevision` record final state in the follow-up. A blank revision
  means no Luau renderer. Revision zero includes pending and native-equivalent
  output, so check readiness separately.
- `fallbacks` is the template error indicator at collection. Native rows
  during preparation are expected. `luauRows` counted compositions in the
  prototype and counts Swift bindings through the prepared plan upstream.
  With updates enabled require real bindings. A static native-first run can
  bind zero if the layout is ready and preserves native output.

## Repeat the model experiments

The archived Swift files are standalone entry points from the measurements.
Build each separately. They use the real DemoFleet, chats and agent terminals,
priority sorting, unfolded sections, a fixed date per fixture and no PR lookup.
Screen rendering and the live feed are outside the model timer.

For the upstream harnesses, use an app built for testing with its debug dylib
in `ios/build/bench`. Generate the project with `just ios-generate` and run
the following from the repo root on a Mac. On older revisions, set
`record` to the absolute path of this extracted archive instead. To measure a focused build,
substitute its dylib in the temporary directory before signing. The plain
Debug build is useful for checking behavior. Keep its timings separate.

```sh
set -eu
: "${UDID:?select a booted disposable simulator}"
(cd ios && xcodebuild -project SheprdRemote.xcodeproj -scheme SheprdRemote \
  -destination "platform=iOS Simulator,id=$UDID" -derivedDataPath build/bench \
  -parallel-testing-enabled NO CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual \
  DEVELOPMENT_TEAM= build-for-testing)
record=$PWD/docs/investigations/ios-agents-luau
build="$PWD/ios/build/bench/Build"
products="$build/Products/Debug-iphonesimulator"
app="$products/SheprdRemote.app"
out=$(mktemp -d /tmp/agents-replay.XXXXXX)
cp -R "$app/Luau" "$app/MoonKit_MoonKit.bundle" "$app/SheprdRemoteCore_SheprdGitHub.bundle" "$app/SheprdRemote.debug.dylib" "$out/"
codesign --force --sign - --timestamp=none "$out/SheprdRemote.debug.dylib"
for name in Paired Observed; do
  xcrun --sdk iphonesimulator swiftc -swift-version 6 -parse-as-library -O \
    -target arm64-apple-ios26.4-simulator -I "$products" -I "$products/include" \
    -Xcc -fmodule-map-file="$build/Intermediates.noindex/GeneratedModuleMaps-iphonesimulator/CLuau.modulemap" \
    "$record/harness/$name.swift" "$out/SheprdRemote.debug.dylib" \
    -Xlinker -rpath -Xlinker "$out" -o "$out/$name"
done
echo "$out"
for name in Paired Observed; do
  xcrun simctl spawn "$UDID" "$out/$name" > "$out/$name.log"
done
```

- [Paired.swift](harness/Paired.swift) prepares one plan before timing. Run
  scales 20 and 100. At each size discard four of 50 pairs. Start with empty
  builder caches, repeat unchanged, then toggle one chat's unread flag.
  Alternate which engine goes first by pair and phase. Check section order,
  visible content, binding counts and object identity. Each phase has 46 pairs.
- Pair log fields are agents, zero-based iteration, phase (0 new, 1 unchanged,
  2 changed), engine (0 UIKit, 1 Luau), executing-thread CPU ns and elapsed ns.
  CSV pair ID equals iteration minus 3. Divide ns by 1,000,000. The clocks
  are `CLOCK_THREAD_CPUTIME_ID` and `CLOCK_UPTIME_RAW`.
- The paired difference is the median of Luau minus UIKit within each pair.
  The descriptive 95% interval resamples 46 differences with replacement
  3,000 times, taking sorted median indices 75 and 2924. Seed 400 resets
  each session. The p90 uses Python's exclusive deciles. Pairs share a process,
  so the intervals describe this fixture, with no device-level inference.
- [Forced.swift](harness/Forced.swift) is specific to the upstream baseline.
  It unconditionally builds a second model and requires every object to be
  replaced with matching visible output. It estimates cost only. Compile it
  separately on that revision using the same steps.
- [Observed.swift](harness/Observed.swift) runs on both revisions. Start the
  plan, build the native model under observation, then await the plan. Only
  build a timed second model if publication triggered observation. A separate
  untimed read verifies identity. This isolates the notification without
  measuring the controller's scheduling or scroll deferral.
- Both handoff harnesses alternate no disk cache (`compiled`) and a seeded
  file (`cached`). Each size runs 24 iterations, dropping the first four,
  leaving ten per mode. A compiled trial can still benefit from a warm process.
  Log fields are agents, mode, iteration, first CPU and elapsed ns, remaining
  wait ns, extra CPU and elapsed ns, then observed notification and binding
  count where available. Trial ID equals integer iteration divided by two
  minus one. The wait starts after the first model. A zero extra duration
  denotes an absent pass. Compute the median of each trial's first plus extra
  elapsed time, then `100 × (1 − after / before)`. Summing separate medians
  gives a different result. CPU totals use the same rule.

## Earlier local template experiments

[main.swift](harness/main.swift) is the standalone probe compiled with
`-O` without DEBUG against the then-current MoonTemplate, MoonKit and CLuau.
Each process creates fresh defaults, reads schema 1 three times and schema 2
twice. It projects four keys, using a wall-clock timer that includes diagnostic
printing. Code evolved between probes. Use them to see invalidation behavior.

[Preload.swift](harness/Preload.swift) targets the original Sheprd API.
Compile it as a library with a distinct entry point
(`-Xfrontend -entry-point-function-name -Xfrontend modelbenchmark`), then
link the object with the optimized app link file list, Swift simulator
libraries, C++ and fleet FFI using `-Wl,-e,_modelbenchmark`. Copy Luau,
kit.luau and package bundles beside the executable. Run via `simctl spawn`
once per row in preload.csv order. The first `warm` invocation seeds the
cache. The remaining arguments are `swift`, `lookup` and `preload`.
Preload readiness is sampled after creating demo data. The model timer
includes builder and engine setup. Total starts before initiating preload.
Both use ContinuousClock. Neither includes process launch or painting.
