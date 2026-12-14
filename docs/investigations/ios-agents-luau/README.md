# How the iOS Agents list stopped building the same rows twice

December 13–14, 2026 (Pacific time) · [Sheprd #2408](https://github.com/sheprd-labs/sheprd/pull/2408) · [Moonframe #438](https://github.com/moonframehq/moonframe/pull/438) and [#439](https://github.com/moonframehq/moonframe/pull/439)

**The largest avoidable cost was a second pass over every agent.** A cache hit told us
where the layout came from. It said nothing about whether the layout was ready when
the first list appeared. In all eight measured Luau launches across two sessions,
the app found the disk cache and built native rows first.

[All derived tables](Tables.md) · [How to repeat the measurements](Method.md) · [Trial data](data/) · [Swift harnesses](harness/)

## What changed

Both settings use the same UIKit table, cells, measured layouts, artwork cache,
gestures and accessibility. The experiment changes how the app describes and
prepares the rows. UIKit is the default. The developer setting for Agents is
independent of the PR list.

1. **Run Luau per row.** In one optimized 80-agent run, the first populated
   model took 41.73 ms against 8.21 ms for UIKit. Demo updates caused 800 Luau
   compositions over the run. Scrolling still looked smooth. A frame-rate-only
   comparison would have missed the startup cost.
2. **Cache by Luau input and skip scanning the optional component library.**
   The view used built-in nodes. We made both changes together, so their
   individual contributions are unknown. The next three runs composed 80 rows
   apiece. First-model medians were 13.07 ms for Luau and 6.89 ms for UIKit.
   Neither engine recorded a hitch in those six runs.
3. **Describe four row variants once.** Read and unread chats and terminals
   share a header and bind live values in Swift. The original Sheprd cache stored
   the typed layout without agent data, VM state or bytecode. In seven fresh
   processes per mode, reading on demand took 8.68 ms for the model. Preloading
   brought that to 5.295 ms against UIKit's 5.346 ms. Including starting the
   preload and preparing demo data, the medians were 20.18 and 18.32 ms.
   Moving work earlier hid some of its cost. The separate uncached sample spent
   12.07 ms on engine setup.
4. **Move preparation into MoonKit.** MoonKit validates the source, prelude,
   host schema and payload, then publishes the prepared layout asynchronously.
   With a ready layout, binding was cheap. With a late layout, every observed
   generation change invalidated the builder's cache. In the initial forced
   experiment, the median remaining wait for a cached plan was 0.14 ms at
   80 agents. Rebuilding visually identical rows took another 3.65 ms.
5. **Observe changes in output.** The follow-up gives native output revision
   zero. On publication, Sheprd checks the title and count and all four variants,
   including text, emphasis, icons, workspace, host, PR and labels. When the
   result matches the existing native output, the revision stays unchanged.
   Existing rows and measurements survive. Changed rows use MoonKit on the next
   cache miss. A custom layout still refreshes the list, as does returning from
   a custom layout to native output. Keep this check aligned with the binder.

## What the fix saved

The follow-up measured the same observation path on both versions. All 40
baseline trials requested a second pass. All 40 updated trials skipped it.
A separate untimed read confirmed object reuse. Each cell below is the median
of ten per-trial sums of the first and any additional model pass.

| Agents | Plan | Before | After | Reduction |
| ---: | --- | ---: | ---: | ---: |
| 80 | Cached | 7.56 ms | 3.97 ms | 47.5% |
| 80 | Compiled | 7.53 ms | 3.90 ms | 48.2% |
| 400 | Cached | 37.33 ms | 19.84 ms | 46.8% |
| 400 | Compiled | 37.44 ms | 19.59 ms | 47.7% |

**Use “about 47% less list-model time when native rows appear first.”**
The first pass alone was slightly slower in this comparison (cached 80 agents,
3.80 to 3.97 ms, and 400 agents, 18.30 to 19.84 ms). Template preparation still
runs. We excluded the asynchronous wait, table layout and paint. We did not
time app launch to first frame or measure how often this race occurs on phones.

### When the layout was ready

In the follow-up, 46 pairs per size and operation gave these median elapsed times.
The harness checked section order, visible content and actual row replacements.

| Operation | UIKit | Luau |
| --- | ---: | ---: |
| Build 80 | 3.890 ms | 3.887 ms |
| Repeat 80 | 0.774 ms | 0.772 ms |
| Change one of 80 | 0.785 ms | 0.781 ms |
| Build 400 | 19.214 ms | 19.187 ms |
| Repeat 400 | 3.865 ms | 3.890 ms |
| Change one of 400 | 3.934 ms | 3.900 ms |

All paired elapsed-time intervals included zero. The measurements support
similar model costs on this fixture. They cannot establish equality on every
device. Both engines took over one 60 Hz frame interval to build 400 rows.

### Scrolling with live updates

Each line pools four 80-agent runs after warm-up. Scroll measurements start
four seconds after launch. Both sessions used a 60 Hz iPhone 17 simulator.

| Session | Engine | Frames | FPS | Hitches | Worst frame |
| --- | --- | ---: | ---: | ---: | ---: |
| Upstream | UIKit | 6,458 | 59.92 | 9 | 33.33 ms |
| Upstream | Luau | 6,458 | 59.93 | 8 | 33.33 ms |
| Reuse | UIKit | 6,457 | 59.90 | 11 | 33.33 ms |
| Reuse | Luau | 6,452 | 59.81 | 15 | 100.62 ms |

The 100.62 ms frame was in `reuse-scroll.csv`, trial `luau-3`. We retained it.
Concurrent host work and four runs per engine limit attribution. The hitch
ordering reversed between sessions. All measured Luau runs reported zero
fallbacks. After the fix, 660–720 bindings per scrolling run confirmed that
live data still reached MoonKit.

With demo churn disabled, a run spanning a minute boundary recorded 80
bindings. The row cache includes the minute for relative times. A repeat within
one minute recorded zero bindings with the layout ready. A zero count alone
cannot distinguish reuse from a broken renderer.

## Evidence limits and follow-up

- The early experiments used iOS 26.5. The later ones used iOS 27.2 and a
  partially optimized Debug app. Compare engines within a session. Avoid
  turning the sequence from 41.73 to 3.89 ms into a single speedup claim.
- The latest headless test run passed 22 HomeListTests and five LuauLiveTests.
  Coverage includes two windows, compiled and cached plans, changed variants,
  rebinding after a cache miss, live edits, reset and invalid layouts.
- For a release decision, repeat on physical 60 and 120 Hz devices with a
  fully optimized app. Measure first visible content, handoff frequency,
  main-thread stalls and memory separately. Capture a trace for long frames.
  Test a deliberately different template as well as the bundled one.
- For future MoonKit screens, record readiness at first use alongside eventual
  cache origin. Reuse requires proof of equivalent output for every variant.
  Stateful or provider-driven views need their own invalidation rules.
