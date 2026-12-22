# iOS terminal on libghostty: spike plan

Goal: find out whether the phone can run a real terminal emulator, fed
with the pane's output, and draw it fast enough to feel native. This
plan covers only that question. Themes, fonts, typing prediction and a
custom keyboard come after it, and they all depend on its answer.

## Why

Today the Mac reads each pane as ANSI text every 300 ms (and 0, 50 and
150 ms after input). It parses that text in Rust and sends the whole
visible screen as JSON (`term_screen`). The phone draws it with a SwiftUI
`Canvas` (`ios/SheprdRemote/Views/Terminal/TerminalScreen.swift`). As a
result:

- The phone draws no cursor, because the wire format has no cursor field.
- Scrolling sends 3-line wheel steps to the Mac. The phone keeps no
  scrollback, so it can't search it either.
- Updates arrive at about 3 per second at best and are never paced to
  the display, so there's no 120 Hz.
- Links, OSC 52, inline images, terminal modes and typing prediction
  can't work, because the phone never sees the program's output.

rootshell (`~/code/rootshell`, MIT) shows how good a phone terminal can
be once it runs a real emulator on the device: Ghostty, drawn with
Metal, with remote output piped in. It also attaches to herdr and
herdr-core panes natively.

## What we can reuse

**rootshell's approach.** It runs the full embedded Ghostty surface (the
`ghostty_surface_*` API with Ghostty's Metal renderer), but on a private
fork that adds:

- `use_external_io`, to pipe in remote output instead of a pty
- `scroll_to_row_smooth`, for pixel-smooth scrollback
- `set_frame_rate_range`, to cap the frame rate on battery
- `prediction_*`, for typing prediction
- binary snapshot restore

It ships the fork as a pinned binary package,
`kitknox/ghosttykit-rootshell`. Upstream's embedded surface can't take
external output, so this path means depending on their fork or keeping
our own.

**Upstream `libghostty-vt`** (`~/code/ghostty/include/ghostty/vt/`) now
covers most of what we need, with no fork. It provides:

- the terminal state machine: `ghostty_terminal_vt_write`, resize,
  `scroll_viewport`
- a render state with per-row dirty tracking, two-phase updates for a
  render thread, and synchronized-output holds
- selection, search, a formatter (screen to text), and key, mouse and
  paste encoders
- OSC parsing, Kitty graphics, and snapshot encode/decode

`GhosttyLibVt.zig` builds it for `ios` and `ios_simulator`. It doesn't
draw anything: we write the Metal renderer ourselves.

**Our own pieces.**

- **herdr-core:** `sheprd-core-client` already hands the Mac a raw
  output stream per terminal (`stream.rs`, `Attachment`). That stream
  carries a first paint on attach, 256 KiB of flow-control credit, and a
  fresh paint once a viewer falls 4 MiB behind. That is exactly what a
  phone emulator needs.
- **Herdr 1:** the Mac only has cell screens. The spike sends those to
  the phone as VT bytes: each changed row becomes a cursor move, colors
  and text, the same trick rootshell's `HerdrEndpointPainter` uses. The
  phone then has one input path for both daemons.

## Options

| | Option | Pros | Cons |
| --- | --- | --- | --- |
| A | rootshell's `ghosttykit-rootshell` binary | Fastest; proven on iOS, smooth scrolling and prediction included | A third-party fork as a dependency; their API changes break us |
| B | Our own Ghostty fork with the same patches | The full Ghostty renderer; we control updates | We rebase a fork on every Ghostty update |
| C | **Upstream `libghostty-vt` + our own Metal renderer** | No fork; emulator code pinned to an upstream commit; we own the drawing (smooth scroll, frame rate, cursor) | We write the renderer: glyph atlas, wide characters, emoji, underline styles |

**Spike option C.** It gives the cleanest long-term setup, and it avoids
any fork for both the emulator and the drawing. It's also the riskier
part to build, which is what a spike is for. Use the rootshell App Store
app as the feel reference to measure against, without linking its code.
If C's renderer turns out too costly, fall back to B: by then the wire
format and the Mac side will already be in place.

## Architecture for the spike

```
herdr-core terminal ──raw bytes──┐
                                 ├─ Mac (sheprd-remote-control)
Herdr 1 pane ──screens → VT──────┘        term_attach / term_bytes / term_ack
                                              │  live socket (relay, LAN, BLE)
                                              ▼
                     phone: TermEmulator (libghostty-vt) → TermMetalView
```

### Wire (live socket, behind a capability flag)

- `term_attach {pane, columns, rows}`: the phone asks for a byte
  stream. The Mac answers with a first paint (VT bytes that reproduce
  the screen) and then live output.
- `term_bytes {pane, seq, reset, data}`: `reset` marks a first paint
  or a resync; the phone resets its emulator before applying `data`.
- `term_ack {pane, seq}`: returns credit, mirroring herdr-core's
  256 KiB window. When the phone falls too far behind, the Mac sends a
  fresh paint instead of the backlog.
- Keys, paste and resize keep their current messages, so input
  doesn't change in this spike.

**Frames.** Today every binary frame on the live socket is part of one
DEFLATE stream that the phone inflates and reads as JSON (`LiveInflater`;
`crates/sheprd-remote-control/src/native/frames.rs`). Terminal output
must never join that stream: compressing a secret on screen beside text
an attacker chooses leaks it through frame sizes (CRIME, BREACH). So:

- **Spike:** `term_bytes` is a JSON text frame with `data` in base64,
  never compressed. This needs no reader change and costs about a third
  more bytes.
- **After the spike, if bandwidth calls for it:** a phone that connects
  with `?frames=tagged` gets a type byte at the start of every binary
  frame. `0` means the rest continues the DEFLATE list stream as today.
  `1` means uncompressed terminal bytes, laid out as
  `[1][pane length u16][pane][seq u64][reset u8][data]`. `LiveSocket`
  dispatches on that byte before inflating. Phones that don't ask keep
  untagged frames.

**Scrolling.** One gesture goes to one place, never both:

- On the primary screen, the new view scrolls its own scrollback and
  sends nothing to the Mac.
- When the program uses the alternate screen or asked for mouse
  reports (as `less`, `vim` and full-screen agents do), a swipe sends
  `term_scroll` as wheel notches, the same as today, and the local view
  doesn't move.
- When the phone's scrollback runs out at the top, it stops there. It
  doesn't fall back to the Mac's history view; fetching older history
  is later work.
- The current view, used without the capability, keeps today's
  `term_scroll` behavior unchanged.
- A computer without the capability keeps `term_screen`, and the
  current view stays as the fallback.

### Mac

- **herdr-core:** forward the `Attachment` bytes. Keep the size logic
  in `term_size.rs` as it is.
- **Herdr 1:** keep the existing reader. Diff each screen against the
  last one sent and emit VT bytes only for the rows that changed. Done:
  `term_attach` on a Herdr 1 pane reads it at the `term_screen` pace and
  sends `vt_paint::paint` output through the same follower as herdr-core
  (seq, 256 KiB window, fresh paint after catching up or a resize). Each
  paint is fitted to the phone's size: rows past it are dropped and rows
  wider are clipped, which only shows when Herdr refused the size hold.
  tmux and Sheprd panes still answer `term_unsupported`.
- Put the painter in its own module of `sheprd-remote-control`, with no
  GPUI dependency, and test it: rendering the bytes it emits through
  `sheprd-terminal` must give back the same screen.

### Phone

- **`GhosttyVT.xcframework`:** a script builds it with Zig 0.16+ from a
  pinned Ghostty commit (Zig 0.17 is on this Mac). The framework comes
  in as a local SwiftPM binary target, not committed. CI caches it by
  commit.
- **`TermEmulator`** (in `SheprdRemoteCore/SheprdTerminal`, no UIKit,
  unit-tested). It owns the terminal and render state, takes bytes off
  the main thread, and exposes dirty rows, the cursor and the scroll
  position.
- **`TermMetalView`.** A `CAMetalLayer` driven by a `CADisplayLink`
  with `preferredFrameRateRange` up to 120 Hz, drawing only when the
  render state is dirty. Glyphs are rasterized with Core Text into an
  atlas and drawn as instanced quads: backgrounds, glyphs, then
  decorations, with wide characters and emoji included. It draws a real
  cursor.
- **Scrolling.** On the primary screen, a `UIScrollView` sized to the
  scrollback sends row + pixel offsets to the renderer, so scrolling is
  pixel-smooth on the phone (see the scrolling rule above for the
  alternate screen). The only history is what came in since attach.
- **Settings > Labs switch** "New terminal renderer", off by default.
  Selection, key rows, the IME strip and dictation stay as they are.
  Selection maps onto libghostty-vt's selection API.

## Measurements (these decide the outcome)

Run each on an iPhone 15 Pro over the LAN and through the relay, with
today's terminal as the baseline and rootshell as the reference.

| Measure | How | Pass |
| --- | --- | --- |
| Frame time while output floods | `yes`, `cat` of a large file, `htop`, a Claude Code TUI | 120 Hz steady, no frame over 16 ms |
| Key to glyph | Log the key send, then the frame that shows the echo | At or below today's time at the 50th and 95th percentile; LAN p50 under 50 ms |
| Bandwidth | Bytes per minute of typical agent output vs `term_screen` | Less than today |
| Memory | One pane with 10,000 lines of scrollback; 5 panes | Under 30 MB per pane |
| App size | Size with and without the framework | Under 5 MB added |
| Correctness | vttest subset, our ANSI fixtures, CJK and emoji, a Herdr 1 painter round trip | Matches the Mac's screen |
| Battery | 10 minutes of scrolling and agent output | No worse than today |

## Steps

1. **Build:** a script produces `GhosttyVT.xcframework` from a pinned
   commit; a test feeds bytes and reads cells back (1 day).
2. **Emulator:** `TermEmulator` with unit tests from recorded fixtures
   (1 day).
3. **Renderer:** `TermMetalView` with atlas, cursor and 120 Hz, at first
   fed from a file of recorded output (2–3 days).
4. **Mac:** the herdr-core byte forwarder plus the wire messages and
   credit (1–2 days).
5. **Herdr 1:** the screen-diff VT painter, tested by round trip
   (1 day).
6. **Smooth scrolling and selection on the new view** (1–2 days).
7. **Measure:** fill in the table above and record the results and
   decision under "Results" below, in the style of
   `docs/ios-spikes.md` (1 day).

That's about 8–11 days in total. Each step is a separate PR behind the
Labs switch.

## Risks

- **Zig toolchain in CI:** pin the Zig version and cache the framework
  by Ghostty commit. Xcode builds never run Zig.
- **The libghostty-vt API is still changing:** pin a commit, wrap it in
  one Swift type, and update on purpose.
- **Renderer quality** (emoji, ligatures, underline styles, box
  drawing): reuse the block-element shapes we already draw. If quality
  holds us back, fall back to option B.
- **Bursty output over the relay:** credit and the fresh-paint resync
  bound the cost. Measure it.
- **Herdr 1 painter fidelity:** it's limited to what `PaneRead` gives
  (no cursor shape, for instance). Acceptable, since herdr-core is the
  default going forward.
- **Licenses:** Ghostty is MIT. Add it to the third-party notices.

## Later, once the spike passes

In order of impact:

- typing prediction (now possible, since the phone owns the grid)
- themes and fonts shared with the desktop's Ghostty themes
- scrollback search
- links (OSC 8 and URLs) and OSC 52
- pinch zoom that resizes the terminal
- swiping between panes
- older history from herdr-core on scroll-up
- Kitty images
- mouse taps sent to programs

## Results

Not run yet.
