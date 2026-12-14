//! Singleton lifecycle for opening and focusing the Settings window.
// i18n: migrated
use super::SettingsWindow;
use crate::{SheprdWindow, i18n::fl};
use gpui::{prelude::*, *};

#[derive(Default)]
pub(super) struct SettingsWindowHandle {
    pub(super) window: Option<WindowHandle<SettingsWindow>>,
    pub(super) model: Option<WeakEntity<SettingsWindow>>,
}
impl Global for SettingsWindowHandle {}

pub(crate) fn open(source: WeakEntity<SheprdWindow>, cx: &mut App) {
    cx.defer(move |cx| open_now(source, cx));
}

/// Runs `f` in the Settings window once what [`open`] asked for is open; not
/// at all when it could not open.
pub(super) fn once_open(
    f: impl FnOnce(&mut SettingsWindow, &mut Window, &mut Context<SettingsWindow>) + 'static,
    cx: &mut App,
) {
    // Queued after `open`'s own deferred work, so it has asked by then.
    cx.defer(move |cx| {
        crate::opening::settled(
            move |cx| {
                let Some(handle) = cx.default_global::<SettingsWindowHandle>().window else {
                    return;
                };
                let _ = handle.update(cx, f);
            },
            cx,
        );
    });
}

pub(super) fn open_now(source: WeakEntity<SheprdWindow>, cx: &mut App) {
    open_with(source, cx, |view, window, cx| {
        view.initialize_theme_browser(window, cx);
        view.initialize_controls(cx);
        #[cfg(any(windows, target_os = "linux"))]
        view.refresh_launch_at_login(None, cx);
        view.reload(cx);
        view.watch_config(cx);
    });
}

pub(super) fn open_with(
    source: WeakEntity<SheprdWindow>,
    cx: &mut App,
    initialize: impl FnOnce(&mut SettingsWindow, &mut Window, &mut Context<SettingsWindow>) + 'static,
) {
    crate::opening::settled(move |cx| open_settled(source, cx, initialize), cx);
}

fn open_settled(
    source: WeakEntity<SheprdWindow>,
    cx: &mut App,
    initialize: impl FnOnce(&mut SettingsWindow, &mut Window, &mut Context<SettingsWindow>) + 'static,
) {
    if let Some(handle) = cx.default_global::<SettingsWindowHandle>().window
        && handle
            .update(cx, |view, window, cx| {
                view.retarget_source(source.clone(), cx);
                window.activate_window();
            })
            .is_ok()
    {
        return;
    }
    // A detached save retains this model after close. Reopening must not create
    // a second editor with a stale baseline while that write is still running.
    let retained = cx
        .default_global::<SettingsWindowHandle>()
        .model
        .as_ref()
        .and_then(WeakEntity::upgrade);
    let bounds = Bounds::centered(None, size(px(960.), px(780.)), cx);
    crate::opening::window(
        crate::aux_window::options(bounds, size(px(680.), px(560.)), &fl!("settings-title")),
        move |window, cx| {
            crate::taskbar::mark(window, cx);
            let model = retained.unwrap_or_else(|| {
                cx.new(|cx| {
                    let mut view = SettingsWindow::new(source.clone(), cx);
                    initialize(&mut view, window, cx);
                    view
                })
            });
            model.update(cx, |view, cx| {
                view.retarget_source(source, cx);
                #[cfg(any(windows, target_os = "linux"))]
                view.watch_launch_at_login(window, cx);
                view._appearance = Some(cx.observe_window_appearance(window, |view, _, cx| {
                    view.apply_window_appearance(cx);
                }));
            });
            let weak = model.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                weak.update(cx, |view, cx| view.should_close(window, cx))
                    .unwrap_or(true)
            });
            let focus = model.read(cx).focus.clone();
            window.focus(&focus, cx);
            cx.default_global::<SettingsWindowHandle>().model = Some(model.downgrade());
            model
        },
        |opened, cx| match opened {
            Ok(handle) => cx.default_global::<SettingsWindowHandle>().window = Some(handle),
            Err(_) => tracing::error!("Unable to open Settings window"),
        },
        cx,
    );
}
