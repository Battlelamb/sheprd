//! The app's windows: the main one, Settings, and the panel under the menu
//! bar item. Each shows an [`AppView`] at a page of its own.

use super::{
    Running,
    settings_page::Pane,
    shell::{AppView, Page},
    theme,
};
use chrono::Local;
use gpui::{
    ActivationPolicy, AnyWindowHandle, App, AppContext as _, Bounds, Context, DisplayId, Entity,
    Focusable as _, Pixels, Size, Styled as _, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowId, WindowKind, WindowOptions, point, px, size,
};
use gpui_kit::component::Root;
use objc2_app_kit::NSView;
use sheprd_machine_broker_client::protocol::OnQuit;
use sheprd_vm_menubar::{
    clock::Clock,
    macos::{Anchor, uses_twelve_hour_clock},
    model::MenuAction,
};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

/// Room around the panel for its shadow.
pub(crate) const PANEL_EDGE: Pixels = px(14.);
pub(crate) const PANEL_WIDTH: Pixels = px(388.);
/// The panel is as tall as what it shows, up to this.
const PANEL_HEIGHT: Pixels = px(560.);
/// A press on the item that closed the panel must not open it again.
const REOPEN: Duration = Duration::from_millis(250);

/// An open window and what it shows.
#[derive(Clone)]
pub(crate) struct Open {
    window: AnyWindowHandle,
    view: Entity<AppView>,
}

/// Which windows are open.
#[derive(Default)]
pub(crate) struct Windows {
    main: Option<Open>,
    settings: Option<Open>,
    panel: Option<Open>,
    panel_closed: Option<Instant>,
}

/// What to do in a window once it is there.
type Arrange = Box<dyn FnOnce(&mut AppView, &mut Window, &mut Context<AppView>)>;

/// Brings the main window forward, opening it if it is closed, at `page` when
/// one is named.
pub(crate) fn open_main(page: Option<Page>, cx: &mut App) {
    main_window(
        Box::new(|view, _, cx| {
            if let Some(page) = page {
                view.open(page, cx);
            }
        }),
        cx,
    );
}

fn main_window(arrange: Arrange, cx: &mut App) {
    let open = cx.global::<Running>().windows.main.clone();
    let Some(arrange) = shown(open, arrange, cx) else {
        return;
    };
    let options = titled("Sheprd VM", size(px(1180.), px(740.)), cx);
    open_window(
        options,
        Page::Overview,
        |windows, open| {
            windows.main = Some(open);
        },
        arrange,
        cx,
    );
}

/// Brings Settings forward, opening it if it is closed.
pub(crate) fn open_settings(cx: &mut App) {
    let open = cx.global::<Running>().windows.settings.clone();
    let Some(arrange) = shown(open, Box::new(|_, _, _| {}), cx) else {
        return;
    };
    let options = titled("Settings", size(px(760.), px(560.)), cx);
    open_window(
        options,
        Page::Settings(Pane::General),
        |windows, open| {
            windows.settings = Some(open);
        },
        arrange,
        cx,
    );
}

/// Shows an open window, or gives `arrange` back when there is none.
fn shown(open: Option<Open>, arrange: Arrange, cx: &mut App) -> Option<Arrange> {
    let Some(open) = open else {
        return Some(arrange);
    };
    let mut arrange = Some(arrange);
    let _ = open.window.update(cx, |_, window, cx| {
        window.activate_window();
        if let Some(arrange) = arrange.take() {
            open.view.update(cx, |view, cx| arrange(view, window, cx));
        }
    });
    if arrange.is_none() {
        cx.activate(true);
    }
    arrange
}

fn titled(title: &'static str, size_: Size<Pixels>, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size_, cx))),
        window_min_size: Some(size(px(860.).min(size_.width), px(520.).min(size_.height))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(18.), px(18.))),
        }),
        app_owns_titlebar_drag: true,
        ..WindowOptions::default()
    }
}

fn clock() -> Clock<Local> {
    Clock {
        zone: Local,
        twelve_hour: uses_twelve_hour_clock(),
    }
}

fn open_window(
    options: WindowOptions,
    page: Page,
    keep: fn(&mut Windows, Open),
    arrange: Arrange,
    cx: &mut App,
) {
    let controller = Rc::clone(&cx.global::<Running>().controller);
    let clock = clock();
    let panel = page == Page::Panel;
    if !panel {
        // A Dock icon and menus come with a window, and leave with it.
        cx.set_activation_policy(ActivationPolicy::Regular);
    }
    let opening = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| AppView::new(page, controller, clock, window, cx));
        window
            .observe_window_appearance(|window, cx| theme::apply(window.appearance(), cx))
            .detach();
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        view.update(cx, |view, cx| arrange(view, window, cx));
        let open = Open {
            window: window.window_handle(),
            view: view.clone(),
        };
        cx.defer(move |cx| keep(&mut cx.global_mut::<Running>().windows, open));
        cx.new(|cx| {
            let root = Root::new(view, window, cx);
            if panel {
                // Only its card shows.
                root.bg(gpui::transparent_black())
            } else {
                root
            }
        })
    });
    cx.spawn(async move |cx| match opening.await {
        // The panel takes the keyboard without bringing the app forward.
        Ok(_) if panel => {}
        Ok(_) => cx.update(|cx| cx.activate(true)),
        Err(error) => {
            tracing::error!(%error, "Could not open the window");
            cx.update(settle);
        }
    })
    .detach();
}

/// Opens the panel under the menu bar item, or closes it.
pub(crate) fn toggle_panel(anchor: Option<Anchor>, cx: &mut App) {
    let windows = &mut cx.global_mut::<Running>().windows;
    if let Some(open) = windows.panel.take() {
        windows.panel_closed = Some(Instant::now());
        let _ = open
            .window
            .update(cx, |_, window, _| window.remove_window());
        return;
    }
    if windows
        .panel_closed
        .is_some_and(|closed| closed.elapsed() < REOPEN)
    {
        return;
    }
    let wanted = size(
        PANEL_WIDTH + PANEL_EDGE * 2.,
        PANEL_HEIGHT + PANEL_EDGE * 2.,
    );
    let display = anchor.and_then(|anchor| {
        let id = DisplayId::new(u64::from(anchor.display));
        Some((anchor, cx.find_display(id)?.bounds().size, id))
    });
    let bounds = match &display {
        Some((anchor, screen, _)) => under(anchor, *screen, wanted),
        None => Bounds::centered(None, wanted, cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display.map(|(.., id)| id),
        titlebar: None,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..WindowOptions::default()
    };
    open_window(
        options,
        Page::Panel,
        |windows, open| {
            windows.panel = Some(open);
        },
        Box::new(|_, window, cx| {
            bare(window);
            // It is for a glance: anything else pressed closes it.
            cx.observe_window_activation(window, |_, window, _| {
                if !window.is_window_active() {
                    window.remove_window();
                }
            })
            .detach();
        }),
        cx,
    );
}

/// Takes the outline and shadow off the window, which is larger than the card
/// in it. The card brings its own.
fn bare(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    if let RawWindowHandle::AppKit(handle) = handle.as_raw() {
        // SAFETY: the window's own view, on the main thread, for as long as
        // `window` is borrowed.
        #[allow(unsafe_code)]
        let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        if let Some(window) = view.window() {
            window.setHasShadow(false);
        }
    }
}

/// Centered under the item, within its display.
fn under(anchor: &Anchor, screen: Size<Pixels>, wanted: Size<Pixels>) -> Bounds<Pixels> {
    let furthest = (screen.width - wanted.width + PANEL_EDGE).max(px(0.));
    let left = (px(anchor.center as f32) - wanted.width / 2.).clamp(px(0.) - PANEL_EDGE, furthest);
    // Its card starts just below the menu bar.
    let top = px(anchor.bottom as f32) - PANEL_EDGE + px(5.);
    Bounds::new(point(left, top), wanted)
}

/// Quits, or asks first what to do with the machines that run. A second quit
/// while machines are being suspended leaves at once.
pub(crate) fn quit(cx: &mut App) {
    let controller = Rc::clone(&cx.global::<Running>().controller);
    if controller.quit_requested() {
        cx.quit();
        return;
    }
    let snapshot = controller.snapshot();
    let ask = snapshot
        .settings
        .as_ref()
        .is_some_and(|settings| settings.on_quit == OnQuit::Ask);
    let machines = snapshot.suspended_by_quitting();
    if !ask || machines.is_empty() {
        controller.dispatch(MenuAction::Quit);
        return;
    }
    main_window(
        Box::new(move |view, window, cx| view.ask_quit(machines, window, cx)),
        cx,
    );
}

pub(crate) fn window_closed(id: WindowId, cx: &mut App) {
    let windows = &mut cx.global_mut::<Running>().windows;
    let closed = |open: &Option<Open>| {
        open.as_ref()
            .is_some_and(|open| open.window.window_id() == id)
    };
    if closed(&windows.main) {
        windows.main = None;
    }
    if closed(&windows.settings) {
        windows.settings = None;
    }
    if closed(&windows.panel) {
        windows.panel = None;
        windows.panel_closed = Some(Instant::now());
        return;
    }
    settle(cx);
}

/// Without a window the app is only its menu bar item again.
fn settle(cx: &mut App) {
    let running = cx.global::<Running>();
    if running.windows.main.is_some() || running.windows.settings.is_some() {
        return;
    }
    running.controller.watch_history(false);
    cx.set_activation_policy(ActivationPolicy::Accessory);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_stays_on_the_display_it_was_asked_for_on() {
        let screen = size(px(1440.), px(900.));
        let wanted = size(px(416.), px(500.));
        let at = |center| {
            let anchor = Anchor {
                display: 1,
                center,
                bottom: 24.,
            };
            under(&anchor, screen, wanted)
        };
        assert_eq!(at(700.).origin, point(px(492.), px(15.)));
        // Its card, which the edge surrounds, ends at the display's.
        assert_eq!(at(1430.).right() - PANEL_EDGE, screen.width);
        assert_eq!(at(5.).origin.x + PANEL_EDGE, px(0.));
    }
}
