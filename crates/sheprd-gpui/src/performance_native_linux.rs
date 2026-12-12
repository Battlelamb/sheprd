//! Linux X11/XWayland adapter for the performance fixture: synthetic
//! window-local pointer motion and scroll wheel events targeted at the
//! fixture's own X11 window, never warping the global pointer or polluting
//! other windows.
//!
//! Pure Wayland sessions (`RawWindowHandle::Wayland`) have no client-side X11
//! input injection path and return an actionable error directing the caller to
//! rerun under XWayland (`WAYLAND_DISPLAY=""`).

use gpui::{
    AnyWindowHandle, AsyncApp, Modifiers, MouseMoveEvent, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, Window, point, px,
};
use std::{marker::PhantomData, rc::Rc};
use wry::raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    errors::{ConnectError, ConnectionError, ReplyError},
    protocol::xproto::{
        BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ButtonPressEvent, ButtonReleaseEvent,
        ConnectionExt as _, EventMask, KeyButMask, MOTION_NOTIFY_EVENT, Motion, MotionNotifyEvent,
        Window as X11Window,
    },
    rust_connection::RustConnection,
};

/// Logical X coordinate used by the performance fixture for hover and scroll.
pub(super) const HOVER_X: f64 = 100.;
/// X11 mouse button detail for wheel-up (positive scroll delta).
pub(super) const SCROLL_BUTTON_UP: u8 = 4;
/// X11 mouse button detail for wheel-down (negative scroll delta).
pub(super) const SCROLL_BUTTON_DOWN: u8 = 5;
/// Lines per discrete wheel notch, matching `gpui_platform_linux`'s `SCROLL_LINES`.
pub(super) const SCROLL_LINES: f32 = 3.0;

// `raw-window-handle` does not implement `std::error::Error` without its
// optional `std` feature.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(super) struct NativeHandleError(HandleError);

/// Typed failures for Linux native performance input dispatch.
#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("cannot acquire native fixture window handle")]
    Handle(#[from] NativeHandleError),
    #[error(
        "native performance input dispatch on Linux requires X11/XWayland; rerun with WAYLAND_DISPLAY=\"\" to force XWayland"
    )]
    WaylandUnsupported,
    #[error("fixture is not an X11/XWayland window")]
    UnsupportedWindowHandle,
    #[error("invalid fixture {axis} coordinate {value} at scale {scale}")]
    InvalidCoordinate {
        axis: &'static str,
        value: f64,
        scale: f64,
    },
    #[error("cannot connect to X11 display")]
    Connect(#[from] ConnectError),
    #[error("X11 connection error")]
    Connection(#[from] ConnectionError),
    #[error("X11 reply error")]
    Reply(#[from] ReplyError),
}

/// Classifies a raw window handle into a non-zero 32-bit X11 window ID,
/// returning a specific error for Wayland or other non-X11 handles.
pub(super) fn classify_raw_handle(raw: RawWindowHandle) -> Result<X11Window, Error> {
    match raw {
        RawWindowHandle::Xcb(handle) => Ok(handle.window.get()),
        RawWindowHandle::Xlib(handle) => match u32::try_from(handle.window) {
            Ok(id) if id != 0 => Ok(id),
            _ => Err(Error::UnsupportedWindowHandle),
        },
        RawWindowHandle::Wayland(_) => Err(Error::WaylandUnsupported),
        _ => Err(Error::UnsupportedWindowHandle),
    }
}

/// Converts a logical window coordinate into a signed 16-bit X11 device-pixel
/// coordinate, rejecting non-finite, non-positive scales, and out-of-range
/// values.
pub(super) fn logical_to_device_i16(
    axis: &'static str,
    logical: f64,
    scale: f64,
) -> Result<i16, Error> {
    if !logical.is_finite() || !scale.is_finite() || scale <= 0.0 {
        return Err(Error::InvalidCoordinate {
            axis,
            value: logical,
            scale,
        });
    }
    let scaled = (logical * scale).round();
    if !scaled.is_finite() || scaled < f64::from(i16::MIN) || scaled > f64::from(i16::MAX) {
        return Err(Error::InvalidCoordinate {
            axis,
            value: logical,
            scale,
        });
    }
    Ok(scaled as i16)
}

/// Maps a signed scroll wheel delta (negative scrolls content up / list down,
/// matching AppKit and Win32) to the corresponding X11 scroll button detail
/// (`4` for up, `5` for down).
pub(super) const fn scroll_button(delta: i32) -> Option<u8> {
    if delta > 0 {
        Some(SCROLL_BUTTON_UP)
    } else if delta < 0 {
        Some(SCROLL_BUTTON_DOWN)
    } else {
        None
    }
}

/// Maps an X11 scroll button (`4` or `5`) to GPUI's vertical line delta.
pub(super) const fn scroll_lines_y(button: u8) -> f32 {
    match button {
        SCROLL_BUTTON_UP => SCROLL_LINES,
        SCROLL_BUTTON_DOWN => -SCROLL_LINES,
        _ => 0.0,
    }
}

/// Modifier/button mask reported on the matching `ButtonRelease` event.
pub(super) fn release_state_mask(button: u8) -> KeyButMask {
    match button {
        SCROLL_BUTTON_UP => KeyButMask::BUTTON4,
        SCROLL_BUTTON_DOWN => KeyButMask::BUTTON5,
        _ => KeyButMask::default(),
    }
}

/// Builds a synthetic window-local X11 `MotionNotify` event.
pub(super) fn motion_notify_event(
    window: X11Window,
    root: X11Window,
    event_x: i16,
    event_y: i16,
    root_x: i16,
    root_y: i16,
) -> MotionNotifyEvent {
    MotionNotifyEvent {
        response_type: MOTION_NOTIFY_EVENT,
        detail: Motion::NORMAL,
        sequence: 0,
        time: CURRENT_TIME,
        root,
        event: window,
        child: NONE,
        root_x,
        root_y,
        event_x,
        event_y,
        state: KeyButMask::default(),
        same_screen: true,
    }
}

/// Builds a synthetic window-local X11 `ButtonPress` event for a scroll button.
pub(super) fn button_press_event(
    window: X11Window,
    root: X11Window,
    button: u8,
    event_x: i16,
    event_y: i16,
    root_x: i16,
    root_y: i16,
) -> ButtonPressEvent {
    ButtonPressEvent {
        response_type: BUTTON_PRESS_EVENT,
        detail: button,
        sequence: 0,
        time: CURRENT_TIME,
        root,
        event: window,
        child: NONE,
        root_x,
        root_y,
        event_x,
        event_y,
        state: KeyButMask::default(),
        same_screen: true,
    }
}

/// Builds a synthetic window-local X11 `ButtonRelease` event for a scroll button.
pub(super) fn button_release_event(
    window: X11Window,
    root: X11Window,
    button: u8,
    event_x: i16,
    event_y: i16,
    root_x: i16,
    root_y: i16,
) -> ButtonReleaseEvent {
    ButtonReleaseEvent {
        response_type: BUTTON_RELEASE_EVENT,
        detail: button,
        sequence: 0,
        time: CURRENT_TIME,
        root,
        event: window,
        child: NONE,
        root_x,
        root_y,
        event_x,
        event_y,
        state: release_state_mask(button),
        same_screen: true,
    }
}

/// Builds the GPUI `MouseMove` input matching logical `(100, y)`.
pub(super) fn gpui_mouse_move(y: f64) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position: logical_point(y),
        pressed_button: None,
        modifiers: Modifiers::default(),
    })
}

/// Builds the GPUI `Scroll` input matching X11 scroll button `4` or `5`.
pub(super) fn gpui_scroll_event(y: f64, button: u8) -> PlatformInput {
    PlatformInput::Scroll(ScrollEvent {
        position: logical_point(y),
        delta: ScrollDelta::Lines(point(0.0, scroll_lines_y(button))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::default(),
        source: ScrollSource::Pointer,
    })
}

fn logical_point(y: f64) -> Point<Pixels> {
    point(px(HOVER_X as f32), px(y as f32))
}

/// Sends synthetic window-local X11 `MotionNotify` and optional scroll
/// `ButtonPress`/`ButtonRelease` events directly to `window` via `SendEvent`
/// (`propagate = false`, `EventMask::NO_EVENT`), verifying the window is still
/// alive and checking X11 server replies without touching the global cursor.
pub(super) fn send_x11_events_on_conn<C: Connection>(
    conn: &C,
    window: X11Window,
    root: X11Window,
    event_x: i16,
    event_y: i16,
    scroll: Option<i32>,
) -> Result<Option<u8>, Error> {
    let translated = conn
        .translate_coordinates(window, root, event_x, event_y)?
        .reply()?;
    let root_x = translated.dst_x;
    let root_y = translated.dst_y;

    let motion = motion_notify_event(window, root, event_x, event_y, root_x, root_y);
    let motion_cookie = conn.send_event(false, window, EventMask::NO_EVENT, motion)?;

    let button = scroll.and_then(scroll_button);
    let button_cookies = if let Some(detail) = button {
        let press = button_press_event(window, root, detail, event_x, event_y, root_x, root_y);
        let release = button_release_event(window, root, detail, event_x, event_y, root_x, root_y);
        Some((
            conn.send_event(false, window, EventMask::NO_EVENT, press)?,
            conn.send_event(false, window, EventMask::NO_EVENT, release)?,
        ))
    } else {
        None
    };

    conn.flush()?;
    motion_cookie.check()?;
    if let Some((press_cookie, release_cookie)) = button_cookies {
        press_cookie.check()?;
        release_cookie.check()?;
    }
    Ok(button)
}

/// Synchronously dispatches the corresponding GPUI mouse move and optional
/// scroll event onto `window`.
pub(super) fn dispatch_gpui_events(
    window: &mut Window,
    y: f64,
    button: Option<u8>,
    cx: &mut gpui::App,
) {
    let _ = window.dispatch_event(gpui_mouse_move(y), cx);
    if let Some(detail) = button {
        let _ = window.dispatch_event(gpui_scroll_event(y, detail), cx);
    }
}

/// Opens a dedicated X11 connection for `window_id` on `display` and resolves
/// its root window.
pub(super) fn connect_on_display(
    display: Option<&str>,
    window_id: X11Window,
    scale: f64,
) -> Result<Target, Error> {
    let (conn, _screen_num) = x11rb::connect(display)?;
    let root = conn.get_geometry(window_id)?.reply()?.root;
    Ok(Target {
        conn,
        window: window_id,
        root,
        scale,
        _main_thread: PhantomData,
    })
}

/// The X11/XWayland fixture window and its dedicated `x11rb` connection, valid
/// on the UI thread that created the window.
pub(crate) struct Target {
    conn: RustConnection,
    window: X11Window,
    root: X11Window,
    scale: f64,
    _main_thread: PhantomData<Rc<()>>,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("window", &self.window)
            .field("root", &self.root)
            .field("scale", &self.scale)
            .finish_non_exhaustive()
    }
}

impl Target {
    pub(crate) fn acquire(window: &Window) -> Result<Self, Error> {
        let handle = HasWindowHandle::window_handle(window).map_err(NativeHandleError)?;
        let window_id = classify_raw_handle(handle.as_raw())?;
        connect_on_display(None, window_id, f64::from(window.scale_factor()))
    }

    pub(crate) fn set_scale(&mut self, scale: f64) {
        self.scale = scale;
    }

    /// Sends window-local X11 `MotionNotify` and optional button 4/5 scroll
    /// events to the fixture window, then synchronously delivers the matching
    /// GPUI `PlatformInput` events to `handle`.
    ///
    /// `gpui_platform_linux 0.3.0`'s `X11Client::handle_event` only processes
    /// XInput2 `GenericEvent`s (`XI_Motion`/`XI_ButtonPress`, which X11's
    /// 32-byte `SendEvent` cannot carry) and ignores core `MotionNotify` /
    /// `ButtonPress` / `ButtonRelease` events. Sending the core X11 `SendEvent`
    /// sequence exercises real window-targeted X11 delivery without warping
    /// the global pointer or affecting other windows, and synchronously
    /// invoking `Window::dispatch_event` drives GPUI's hover/scroll pipeline
    /// before the fixture asserts mouse position and scroll offsets (with zero
    /// double-dispatch risk because GPUI drops the core events).
    pub(crate) fn dispatch(
        &self,
        handle: AnyWindowHandle,
        y: f64,
        scroll: Option<i32>,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        let event_x = logical_to_device_i16("x", HOVER_X, self.scale)?;
        let event_y = logical_to_device_i16("y", y, self.scale)?;
        let button =
            send_x11_events_on_conn(&self.conn, self.window, self.root, event_x, event_y, scroll)?;
        handle.update(cx, |_, window, cx| {
            dispatch_gpui_events(window, y, button, cx);
        })?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "performance_native_linux_tests.rs"]
mod tests;
