//! Linux X11/XWayland WebKitGTK lifecycle and runtime backend detection.
//!
//! GPUI normally prefers Wayland. With `use_xwayland`, we request X11 for
//! Sheprd only if GTK can open that display. `lb-wry` embeds WebKitGTK child
//! views only in an X11 window (`RawWindowHandle::Xlib`).
//!
//! - **X11 / XWayland**: forces GDK to its X11 backend (`gdk::set_allowed_backends("x11")`),
//!   initializes GTK once on the main thread, adapts GPUI's `RawWindowHandle::Xcb`
//!   to `RawWindowHandle::Xlib`, and pumps GTK events in bounded slices from
//!   GPUI's 16 ms window tick.
//! - **Wayland**: leaves [`embedded`] `false`, routing local pages and web
//!   addresses to Phase 1's loopback HTTP server and system browser.

use gdk::prelude::ObjectExt as _;
use gtk::prelude::GtkSettingsExt as _;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};
use wry::raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, WindowHandle, XlibWindowHandle,
};

/// Maximum GTK events drained per GPUI window tick (~16 ms) so WebKitGTK never
/// starves terminal rendering or input.
const MAX_GTK_EVENTS_PER_TICK: usize = 64;

/// Whether this process can embed WebKitGTK child views (X11 + initialized GTK).
static EMBEDDED: AtomicBool = AtomicBool::new(false);
/// Ensures `gdk::set_allowed_backends("x11")` + `gtk::init()` runs at most once.
static GTK_READY: OnceLock<bool> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static TEST_EMBEDDED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether this process is running with X11 embedded WebKitGTK views enabled.
pub(crate) fn embedded() -> bool {
    #[cfg(test)]
    if let Some(override_value) = TEST_EMBEDDED.with(std::cell::Cell::get) {
        return override_value;
    }
    EMBEDDED.load(Ordering::Relaxed)
}

fn has_display(display: Option<&std::ffi::OsStr>) -> bool {
    display.is_some_and(|name| !name.is_empty())
}

/// Only override GPUI's Wayland preference after GTK has actually opened X11.
/// A stale DISPLAY must not prevent the app from starting on Wayland.
fn x11_environment(
    mut env: gpui::GraphicalEnvironment,
    use_xwayland: bool,
    headless: bool,
    init_gtk: impl FnOnce() -> bool,
) -> Option<gpui::GraphicalEnvironment> {
    if headless
        || !has_display(env.x11_display.as_deref())
        || (has_display(env.wayland_display.as_deref()) && !use_xwayland)
    {
        return None;
    }
    if !init_gtk() {
        return None;
    }
    // Leave the process environment intact for terminals and other children.
    env.wayland_display = None;
    Some(env)
}

pub(super) fn offers_xwayland(cx: &gpui::App) -> bool {
    cx.graphical_environment().is_some_and(|env| {
        has_display(env.wayland_display.as_deref()) && has_display(env.x11_display.as_deref())
    })
}

/// Initializes GTK on the X11 backend once on the main thread, returning
/// whether `gdk::Display::default()` is an X11 display ready for `wry`.
fn ensure_gtk_x11() -> bool {
    *GTK_READY.get_or_init(|| {
        // Must run before `gtk::init()` so GDK never opens a Wayland display
        // (wry's X11 child builder downcasts `gdk::Display::default()` to X11).
        gdk::set_allowed_backends("x11");
        if let Err(error) = gtk::init() {
            tracing::warn!(%error, "Could not initialize GTK for embedded Linux browser tabs");
            return false;
        }
        let Some(display) = gdk::Display::default() else {
            tracing::warn!("GTK initialized without a default X11 display");
            return false;
        };
        let backend = display.type_().name();
        // i18n: data
        let is_x11 = backend == "GdkX11Display";
        if !is_x11 {
            tracing::warn!(
                backend,
                "GTK did not open an X11 display; falling back to system browser"
            );
        }
        is_x11
    })
}

/// Called once on startup on the main thread before services install, so
/// services gated on [`embedded`] (VS Code, px0, control status) see X11
/// capability on the first frame.
pub(crate) fn init(application: gpui::Application, use_xwayland: bool) -> gpui::Application {
    let env = x11_environment(
        gpui::GraphicalEnvironment::detect(),
        use_xwayland,
        std::env::var_os("GPUI_HEADLESS").is_some(),
        ensure_gtk_x11,
    );
    EMBEDDED.store(env.is_some(), Ordering::Relaxed);
    match env {
        Some(env) => application.with_windowing(gpui::WindowingRequest::Windowed(env)),
        None => application,
    }
}

/// Confirms the actual backend of a newly opened GPUI `window` via
/// [`HasWindowHandle`]. A Wayland window forces fallback to Phase 1 even if
/// `DISPLAY` was set; an X11/XCB window initializes GTK if not yet started.
pub(crate) fn observe_window(window: &gpui::Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    match handle.as_raw() {
        RawWindowHandle::Xcb(_) | RawWindowHandle::Xlib(_) => {
            let ready = ensure_gtk_x11();
            EMBEDDED.store(ready, Ordering::Relaxed);
        }
        RawWindowHandle::Wayland(_) => {
            EMBEDDED.store(false, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// Drains pending GTK/WebKitGTK events on the main thread without blocking.
pub(crate) fn pump_gtk() {
    if !EMBEDDED.load(Ordering::Relaxed) {
        return;
    }
    for _ in 0..MAX_GTK_EVENTS_PER_TICK {
        if !gtk::events_pending() {
            break;
        }
        gtk::main_iteration_do(false);
    }
}

/// Sets GTK's dark-theme preference so WebKitGTK reports matching
/// `prefers-color-scheme` media queries to embedded pages.
pub(crate) fn set_gtk_dark(dark: bool) {
    if !EMBEDDED.load(Ordering::Relaxed) {
        return;
    }
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
}

/// Drops an X11 `wry::WebView` inside a GDK X11 error trap.
///
/// `lb-wry 0.53.3`'s `X11Data::drop` calls `XDestroyWindow` before
/// `gtk_window.close()`, which causes GTK/GDK to issue X11 requests against the
/// already-destroyed XID and terminate the process with `BadWindow`. Trapping
/// X11 errors while dropping the view and syncing the display avoids that abort.
pub(super) fn drop_webview(view: wry::WebView, was_shown: bool) {
    if !EMBEDDED.load(Ordering::Relaxed) {
        drop(view);
        return;
    }
    gdk::error_trap_push();
    if was_shown {
        let _ = view.focus_parent();
    }
    let _ = view.set_visible(false);
    drop(view);
    if let Some(display) = gdk::Display::default() {
        display.flush();
    }
    for _ in 0..MAX_GTK_EVENTS_PER_TICK {
        if !gtk::events_pending() {
            break;
        }
        gtk::main_iteration_do(false);
    }
    if let Some(display) = gdk::Display::default() {
        display.sync();
    }
    gdk::error_trap_pop_ignored();
}

/// Adapts GPUI's XCB window handle to an Xlib handle for `lb-wry 0.53.3`'s
/// `WebViewBuilder::build_as_child`, which matches only `RawWindowHandle::Xlib`.
/// In X11, `xcb_window_t` and Xlib `Window` carry the exact same XID.
pub(super) struct X11Parent(RawWindowHandle);

impl X11Parent {
    pub(super) fn from_window(window: &gpui::Window) -> Result<Self, HandleError> {
        let raw = HasWindowHandle::window_handle(window)?.as_raw();
        Self::from_raw(raw)
    }

    pub(super) fn from_xid(xid: u32) -> Option<Self> {
        let window = std::num::NonZeroU32::new(xid)?;
        Some(Self(RawWindowHandle::Xlib(XlibWindowHandle::new(
            window.get().into(),
        ))))
    }

    pub(super) fn xid(&self) -> Option<u32> {
        match self.0 {
            RawWindowHandle::Xlib(xlib) => {
                let id = u32::try_from(xlib.window).ok()?;
                (id != 0).then_some(id)
            }
            _ => None,
        }
    }

    fn from_raw(raw: RawWindowHandle) -> Result<Self, HandleError> {
        match raw {
            RawWindowHandle::Xlib(_) => Ok(Self(raw)),
            RawWindowHandle::Xcb(xcb) => Ok(Self(RawWindowHandle::Xlib(XlibWindowHandle::new(
                xcb.window.get().into(),
            )))),
            _ => Err(HandleError::NotSupported),
        }
    }
}

impl HasWindowHandle for X11Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: `self.0` holds the live X11 window ID borrowed from a GPUI
        // `Window` for the synchronous duration of `build_as_child`.
        #[allow(unsafe_code)]
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

#[cfg(test)]
pub(crate) struct EmbeddedGuard(Option<bool>);

#[cfg(test)]
impl Drop for EmbeddedGuard {
    fn drop(&mut self) {
        TEST_EMBEDDED.with(|cell| cell.set(self.0));
    }
}

/// Overrides [`embedded`] on the current test thread so unit tests can cover
/// both X11 embedded and Wayland loopback behavior in parallel without races.
#[cfg(test)]
pub(crate) fn set_embedded_for_test(enabled: bool) -> EmbeddedGuard {
    let previous = TEST_EMBEDDED.with(|cell| cell.replace(Some(enabled)));
    EmbeddedGuard(previous)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::num::NonZeroU32;
    use wry::raw_window_handle::{WaylandWindowHandle, XcbWindowHandle};

    mod display;

    #[test]
    fn x11_parent_adapts_xcb_to_xlib_and_refuses_wayland() {
        let xcb = XcbWindowHandle::new(NonZeroU32::new(0x0040_0007).unwrap());
        let adapted = X11Parent::from_raw(RawWindowHandle::Xcb(xcb)).unwrap();
        match adapted.window_handle().unwrap().as_raw() {
            RawWindowHandle::Xlib(xlib) => assert_eq!(xlib.window, 0x0040_0007),
            other => panic!("expected Xlib handle, got {other:?}"),
        }

        let xlib = XlibWindowHandle::new(0x0080_0009);
        let kept = X11Parent::from_raw(RawWindowHandle::Xlib(xlib)).unwrap();
        match kept.window_handle().unwrap().as_raw() {
            RawWindowHandle::Xlib(handle) => assert_eq!(handle.window, 0x0080_0009),
            other => panic!("expected Xlib handle, got {other:?}"),
        }

        let wayland = WaylandWindowHandle::new(std::ptr::NonNull::dangling());
        assert!(X11Parent::from_raw(RawWindowHandle::Wayland(wayland)).is_err());
    }

    #[test]
    fn x11_parent_round_trips_nonzero_xid_and_rejects_zero() {
        assert!(X11Parent::from_xid(0).is_none());
        let parent = X11Parent::from_xid(0x0040_0007).unwrap();
        assert_eq!(parent.xid(), Some(0x0040_0007));
        match parent.window_handle().unwrap().as_raw() {
            RawWindowHandle::Xlib(handle) => assert_eq!(handle.window, 0x0040_0007),
            other => panic!("expected Xlib handle, got {other:?}"),
        }
    }

    #[test]
    fn thread_local_override_switches_embedded_state() {
        assert!(!embedded());
        {
            let _on = set_embedded_for_test(true);
            assert!(embedded());
            {
                let _off = set_embedded_for_test(false);
                assert!(!embedded());
            }
            assert!(embedded());
        }
        assert!(!embedded());
    }
}
