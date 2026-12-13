# Plan: browser tabs on Linux

Hand this to an agent working on a Linux desktop. It describes where Linux
stands today, the target, and a phased path, each phase shippable and
verifiable on its own. Read `AGENTS.md` first; its rules apply throughout.

## Where Linux stands

- **Phase 1 (implemented)**: Loopback HTTP server for local pages, kit,
  Markdown, and `herdr.send` with explicit in-window confirmation
  (`browser/local_files.rs`, `browser/loopback.rs`, `browser/loopback/`, and
  `browser/loopback_confirm.rs`). When `browser::embedded()` is `false`
  (Wayland sessions), `control::open_browser` serves `Location::Local` over
  `127.0.0.1:0` at `/p/<token>/<entry>`, opens it in the system browser, and
  answers `OpenedIn::SystemBrowser`. `herdr.send` posts to
  `/p/<token>/.herdr/send` and shows a Sheprd confirmation notice card
  (`NoticeCard::PageResult`) before anything reaches an agent. Web addresses
  with `--focus` open in the system browser; without `--focus`, they open as
  placeholder tabs with an external-browser button.
- **Phase 2 (implemented)**: Embedded WebKitGTK pages on X11 and XWayland
  (`browser/linux.rs`, `crates/sheprd-gpui/Cargo.toml`, `scripts/install-linux-deps.sh`).
  `browser::embedded()` is a runtime check driven by `browser::linux`:
  - On Wayland desktops, **Settings → General → Browser tabs on Wayland**
    (`use_xwayland = true`) opts into XWayland on the next launch. If
    GTK can open `DISPLAY`, Sheprd passes GPUI a `GraphicalEnvironment`
    with only the Wayland display cleared. The process environment is
    unchanged. A missing or failed X11 display keeps native Wayland.
  - On X11/XWayland (confirmed via `HasWindowHandle` in
    `window/construct.rs`), Sheprd forces
    `gdk::set_allowed_backends("x11")`, initializes GTK once on the main
    thread, adapts GPUI's `RawWindowHandle::Xcb` to `RawWindowHandle::Xlib`
    for `lb-wry 0.53.3`, pumps GTK events in bounded slices (up to 64 events
    per 16 ms window tick), and runs the full Windows-parity embedded page
    stack: `browser/native.rs`, `browser/preview.rs` (`herdr-preview://`),
    `browser/annotate_view*`, `browser/view/present.rs` (including overlay
    cover hiding under menus, toasts, notice cards, file transfers, and status
    bar tooltips), `browser/chat_pages.rs`, reload, zoom, history, text
    extraction, page and annotation screenshots (`browser/snapshot/linux.rs`
    via `webkit2gtk::WebViewExt::snapshot`), popup adoption and `window.close()`
    handling (`browser/popup/linux.rs` via `with_related_view` and
    `connect_close`/`connect_destroy`), VS Code, and `px0`.
  - On Wayland (`RawWindowHandle::Wayland`), `browser::embedded()` stays
    `false`, routing cleanly to Phase 1 in the same binary.
- macOS only: page keys (`browser/page_keys.rs`) and pages beneath the
  window's drawing (`browser/stacking.rs`). Windows and Linux X11 do without
  these.
- What already worked on Linux and stays working: tab strips, editor groups
  and splits, the control socket, `browser feedback`, notes sent from
  mockups, and the agent skill.

## Target

On a Linux desktop, `sheprd browser open` shows web addresses and local
files inside the window, beside terminals, with annotations, `herdr.send`,
the explainer kit, and reload, matching Windows' feature set. Where the
display server cannot embed a page, the app says so plainly and falls back
to the system browser, never to something that looks embedded but is not.

## Constraints that shape the design

- GPUI on Linux draws its own X11 or Wayland window; it does not use GTK.
- wry on Linux is WebKitGTK. `WebViewBuilder::build_as_child` works only on
  X11 (it reparents a GTK window into the X11 parent) and needs GTK
  initialized on the thread that runs it, with GTK events pumped. Wayland has
  no child-surface embedding through wry.
- Every page is untrusted. Keep the existing rules: navigation limited by
  `native::navigable`, no downloads, local files served only from the page's
  own folder with dot files refused, `preview::from_the_web` blocking web
  origins, the bridge only on local pages, and nothing reaching an agent
  until the user presses Send.
- No blocking I/O on the UI thread; bounded queues; no new runtime.

## Phase 1: local pages in the system browser (X11 and Wayland)

Smallest change that makes local files, the kit, and `herdr.send` work on
every Linux desktop, while pages still open outside the window.

1. Serve local pages over loopback HTTP from the app: bind
   `127.0.0.1:0` on a background thread, reuse `location::requested_file`,
   `preview::read`, and `kit::asset` for the bytes, and route each page by an
   unguessable per-page token in the path (`/p/<token>/...`) that maps to its
   folder. Refuse requests whose `Host` is not the bound address (DNS
   rebinding) and keep `from_the_web` semantics for `Origin`/`Referer`.
2. `control::open_browser` on Linux: for `Location::Local`, open
   `http://127.0.0.1:<port>/p/<token>/<entry>` in the system browser and
   answer `OpenedIn::SystemBrowser`. Tokens live in memory only and expire
   when the app quits.
3. `herdr.send` without `window.ipc`: serve the bridge as `/.herdr/bridge.js`
   for these pages and have it `POST /p/<token>/.herdr/send` with the same
   JSON. The app parses it with `annotate::Report::parse`, accepts only
   `Report::Sent`, and keeps it for the agent as page notes. With no
   in-window panel to confirm in, require a confirmation step the page cannot
   fake: a GPUI toast or dialog in the window ("The page sent a result:
   <summary>. Send to agent?"). Do not deliver straight from the HTTP request.
4. Tests: unit-test token routing, `Host` checks, path traversal, dot files,
   and the size limits, then the end-to-end flow with a loopback client in a
   test. Update the skill's "When it does not work" section for Linux.

## Phase 2: embedded pages on X11 and XWayland

### Prerequisites & findings (verified against `gpui-pre-linux 0.3.12` and `lb-wry 0.53.3`)

- **Build dependencies**: `Cargo.lock` locks `lb-wry 0.53.3` and its Linux
  crates (`gtk`, `gdk`, `gdkx11`, `webkit2gtk`, `soup3`, `javascriptcore-rs`),
  and `scripts/install-linux-deps.sh` now installs `libgtk-3-dev` and
  `libwebkit2gtk-4.1-dev` for CI and local Linux builds.
- **XCB vs Xlib window handle mismatch**: `gpui-pre-linux` returns
  `RawWindowHandle::Xcb(XcbWindowHandle)` for X11 windows, while
  `lb-wry 0.53.3`'s `WebView::new_x11` matches only `RawWindowHandle::Xlib`
  and returns `Error::UnsupportedWindowHandle` for `Xcb`. Since both wrap the
  same X11 window XID, Phase 2 needs a small `HasWindowHandle` adapter that
  converts `Xcb` to `Xlib` (or an upstream `lb-wry` patch).
- **GDK backend under XWayland**: `lb-wry`'s `new_x11` downcasts
  `gdk::Display::default()` directly to `gdkx11::X11Display` and panics if
  GTK initialized on Wayland. Call `gdk::set_allowed_backends("x11")` before
  `gtk::init()` whenever running on X11/XWayland.
- **Runtime detection**: `gpui-pre-linux` selects Wayland whenever
  `WAYLAND_DISPLAY` is set and X11 otherwise (e.g. X11 sessions or
  `WAYLAND_DISPLAY=""` under XWayland). Inspecting `HasWindowHandle` at
  runtime cleanly routes `RawWindowHandle::Xcb` to embedded WebKitGTK and
  `RawWindowHandle::Wayland` to Phase 1's loopback server.

1. Add a Linux dependency on `wry` with its GTK feature set, and give
   `browser/page.rs`'s `Page` a Linux branch with the same
   `show`/`hide`/bounds behavior. Keep the versions in root
   `[workspace.dependencies]`.
2. Initialize GTK once on the main thread at startup when the window is X11
   (`gtk::init()`), and pump it from the GPUI foreground loop with a bounded
   `while gtk::events_pending() { gtk::main_iteration_do(false) }` per tick.
   Measure the tick cost in release (`just run`); it must not starve terminal
   rendering.
3. Get the X11 window handle from GPUI's `HasWindowHandle` and use
   `build_as_child`, as `native::Pages::ensure` does on macOS and Windows.
   Position and size the child where `browser/page.rs`'s `PageElement` lays
   it out, and keep it in step on resize, split drags, scrolling sidebars,
   and HiDPI scale changes.
4. Widen the cfg gates from `any(macos, windows)` to include
   `all(target_os = "linux", feature-or-runtime X11)`. Prefer a runtime check
   (`EMBEDDED` becomes a function of the window's backend) so one binary
   serves X11 and Wayland, and route a Wayland window to phase 1.
5. Bring over, in order: page creation and presentation, placement beside
   the caller's terminal (local files by default, `--beside`, `--tab`),
   `herdr-preview`
   custom protocol (WebKitGTK supports custom URI schemes), the bridge as an
   initialization script, title and load events, reload, annotation picker
   and notes panel, and then note screenshots with
   `webkit_web_view_get_snapshot` if it is practical.
6. Overlays: an X11 child window sits above GPUI, so menus and toasts must
   hide the pages they reach, as on Windows (`present_browser`'s cover
   logic, which only Windows builds include today). Hidden pages show a
   blank, as on Windows.

## Phase 3: Wayland

Investigate before committing, and report findings rather than guessing:
WPE WebKit or WebKitGTK offscreen rendering into a GPUI image (input
forwarding and IME are the hard parts), or a CEF off-screen renderer. Until
one works, Wayland keeps phase 1 and says so in the UI and the skill.

### Investigation findings

- **WebKitGTK offscreen rendering (not viable)**: While `libwebkit2gtk-4.1-0`
  and `libwebkitgtk-6.0-4` ship in standard Ubuntu repos, WebKitGTK exposes no
  offscreen frame-callback / damage API suitable for interactive embedded tabs.
  `GtkOffscreenWindow` is GTK3-only, depends on GDK realization, and does not
  reliably surface accelerated WebGL/composited frames; `webkit_web_view_get_snapshot`
  is async screenshot-oriented and far too slow for interactive scrolling. On
  Wayland, `gpui-pre-linux` also does not expose `wl_subcompositor` / child
  surface embedding for external GTK toolkits (`xdg-foreign` only stacks
  toplevels, not clipped regions inside a GPUI split).
- **WPE WebKit (`libwpewebkit` + `wpebackend-fdo`) (packaging blocker)**:
  Architecturally fits Wayland OSR (exports DMA-BUF/SHM frames and accepts
  synthetic pointer/keyboard/touch events), but is not packaged in standard
  Ubuntu repositories checked here (`apt-cache` has no `libwpe*`/`wpewebkit*`
  packages). Adopting it would require building and bundling WPE WebKit and
  tracking browser-engine security updates ourselves.
- **CEF Off-Screen Rendering (most complete path, heavy distribution cost)**:
  `CefRenderHandler::OnPaint` (BGRA pixel buffers with dirty rects or DMA-BUF
  shared textures) maps cleanly onto GPUI `RenderImage` painting, with full
  pointer/wheel/key/IME (`ImeSetComposition`/`ImeCommitText`) forwarding,
  custom scheme handlers (`herdr-preview://`), and GPUI-controlled z-order so
  menus and toasts draw over pages (like macOS) on both Wayland and X11. The
  trade-off is bundling ~150-200 MB of Chromium/CEF runtime per architecture
  plus helper processes and security-update maintenance.
- **Recommendation**: Keep Phase 1 (loopback HTTP + explicit Sheprd
  confirmation) as the Wayland default, ship Phase 2 for X11/XWayland, and
  revisit CEF OSR only when native Wayland in-window tabs justify shipping a
  bundled browser runtime.

## Verification for every phase

- `just format`, `just ci`, `just lint-linux`, and `just lint-windows`; a
  Linux-only gate is proven only on Linux.
- Default and all-feature builds, `--locked`.
- Native QA on both an X11 session and a Wayland session, recording which
  one each check ran on: open a URL and a local file, `--beside`, reload,
  annotate with an element, a text selection, and a region, Send to an agent
  in a pane, `herdr.send` from `sheprd browser example` and from a
  variants page, a theme switch picked up by `/.herdr/theme.css`, menus and
  toasts over a page, splitting and closing groups with pages, HiDPI, and
  quitting with pages open.
- Never describe headless tests as native verification. Screenshots of the
  real window go in the PR, light and dark, plus a narrow window.
