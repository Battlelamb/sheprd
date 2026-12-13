//! App Updates draws the main window's updater in a separate native window.
//! Only the reader and previews go away on close. The worker stays with its
//! main window, which keeps polling it even while the reader is closed.
// i18n: migrated
use super::reader::Reader;
use crate::{SheprdWindow, fonts::StyledFont, i18n::fl, updater::State};
use gpui::{prelude::*, *};

actions!(app_updates, [Close]);

pub(crate) fn close_binding() -> KeyBinding {
    let key = if crate::controls::CTRL_SHORTCUTS {
        "ctrl-w"
    } else {
        "cmd-w"
    };
    KeyBinding::new(key, Close, Some("AppUpdates"))
}

#[derive(Clone, Copy)]
enum WindowState {
    Closed,
    Opening,
    Open(WindowHandle<Updates>),
}

pub(crate) struct Panel {
    state: WindowState,
    main: AnyWindowHandle,
    focus: FocusHandle,
    confirm: FocusHandle,
    pub(super) guarded: bool,
    pub(crate) preview: Option<State>,
    pub(crate) reader: Reader,
    pub(crate) notes: crate::release_notes::Prepared,
    pub(crate) scroll: ScrollHandle,
}

impl Panel {
    pub(crate) fn new(window: &Window, cx: &App) -> Self {
        Self {
            state: WindowState::Closed,
            main: window.window_handle(),
            focus: cx.focus_handle(),
            confirm: cx.focus_handle(),
            guarded: false,
            preview: None,
            reader: Reader::default(),
            notes: Default::default(),
            scroll: ScrollHandle::new(),
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        !matches!(self.state, WindowState::Closed)
    }

    pub(super) fn handle(&self) -> Option<WindowHandle<Updates>> {
        match self.state {
            WindowState::Open(handle) => Some(handle),
            WindowState::Closed | WindowState::Opening => None,
        }
    }

    pub(crate) fn present(&mut self, preview: Option<State>) {
        // Raising an already open reader preserves the selected release.
        if !self.is_open() || preview.is_some() || self.preview.is_some() {
            self.scroll.set_offset(Point::default());
            self.reader = Reader::default();
        }
        self.preview = preview;
    }

    pub(super) fn confirmation(
        &self,
        button: Stateful<Div>,
        theme: &crate::config::Theme,
    ) -> Stateful<Div> {
        crate::menu::explicit_confirmation(button, theme, &self.confirm, self.focus.clone())
    }
}

impl SheprdWindow {
    pub(crate) fn open_app_update(
        &mut self,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview = preview.then(|| State::Available {
            version: "9999.0.0".into(),
            notes: crate::updater::PREVIEW_NOTES.into(),
        });
        self.show_updates(preview, window, cx);
    }

    pub(crate) fn show_updates(
        &mut self,
        preview: Option<State>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let guarded = self.menu.opened_without_user_gesture;
        if self.menu.page.is_some() {
            self.dismiss_menu(window, cx);
            if self.menu.page.is_some() {
                return;
            }
        }
        self.update_window.present(preview);
        self.update_window.guarded = guarded;
        self.refresh_changelog(cx);
        // Reserve the window before deferring. A burst of requests can arrive
        // before GPUI has returned a handle for the first one.
        if !matches!(self.update_window.state, WindowState::Opening) {
            if !self.update_window.is_open() {
                self.update_window.state = WindowState::Opening;
            }
            let owner = cx.weak_entity();
            cx.defer(move |cx| crate::opening::settled(move |cx| open(owner, cx), cx));
        }
        cx.notify();
    }

    /// A script may ask once, but only a user gesture can raise an existing
    /// window. Reject repeats before changing focus, guard or preview state.
    pub(crate) fn request_update_confirmation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.menu.page.is_some() || self.update_window.is_open() {
            return false;
        }
        self.open_app_update(false, window, cx);
        self.update_window.guarded = true;
        true
    }

    // The fleet confirmation belongs to the main window. Never focus a
    // main-window menu in the reader or replace an unrelated open dialog.
    pub(super) fn confirm_update_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main = self.update_window.main;
        let owner = cx.weak_entity();
        window.remove_window();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, cx| {
                window.activate_window();
                let _ = owner.update(cx, |view, cx| {
                    if view.menu.page.is_none() {
                        view.ask_remote_update_all(
                            crate::remote_update::Scope::Everywhere,
                            window,
                            cx,
                        );
                    }
                });
            });
        });
    }

    fn updates_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers != Modifiers::default() {
            return;
        }
        let panel = &self.update_window;
        match event.keystroke.key.as_str() {
            "escape" => window.remove_window(),
            "up" | "down" => self.step_changelog(event.keystroke.key == "down", cx),
            "f6" if !event.is_held && panel.focus.contains(&panel.confirm, window) => {
                window.focus(&panel.confirm, cx);
            }
            // GPUI activates a focused confirmation button on key release.
            "enter" | "space" if panel.confirm.is_focused(window) => {
                cx.stop_propagation();
                return;
            }
            "enter" if !event.is_held => {
                self.app_update_enter(window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }
}

fn open(owner: WeakEntity<SheprdWindow>, cx: &mut App) {
    let Ok((handle, scale)) = owner.read_with(cx, |view, _| {
        (view.update_window.handle(), view.config.ui.size / 12.)
    }) else {
        return;
    };
    if let Some(handle) = handle
        && handle
            .update(cx, |view, window, cx| {
                view.focus(window, cx);
                window.activate_window();
            })
            .is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(
        None,
        size(px(720. * scale), px(520. * scale + crate::titlebar::HEIGHT)),
        cx,
    );
    let opener = owner.clone();
    crate::opening::window(
        crate::aux_window::options(bounds, size(px(320.), px(360.)), &fl!("update-panel-title")),
        move |window, cx| {
            crate::taskbar::mark(window, cx);
            cx.new(|cx| Updates::new(opener, window, cx))
        },
        move |opened, cx| match opened {
            Ok(handle) => {
                let _ = owner.update(cx, |view, _| {
                    view.update_window.state = WindowState::Open(handle)
                });
                let _ = handle.update(cx, |view, window, cx| view.focus(window, cx));
                crate::changelog::Changelog::mark_seen(cx);
            }
            Err(error) => {
                tracing::error!(%error, "Unable to open App Updates");
                let _ = owner.update(cx, |view, cx| {
                    view.update_window.state = WindowState::Closed;
                    view.update_window.preview = None;
                    view.show_flash(
                        crate::window::Flash::warning(fl!("update-panel-open-failed")),
                        cx,
                    );
                });
            }
        },
        cx,
    );
}

pub(super) struct Updates {
    owner: WeakEntity<SheprdWindow>,
    _owner_closed: Option<Subscription>,
}

impl Updates {
    fn new(owner: WeakEntity<SheprdWindow>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner_closed = owner.upgrade().map(|view| {
            cx.observe_release_in(&view, window, |_, _, window, _| window.remove_window())
        });
        let handle = window.window_handle();
        cx.on_release(move |this, cx| {
            let _ = this.owner.update(cx, |view, cx| {
                let panel = &mut view.update_window;
                if panel.handle().map(AnyWindowHandle::from) == Some(handle) {
                    panel.state = WindowState::Closed;
                    panel.preview = None;
                    panel.reader = Reader::default();
                    panel.notes = Default::default();
                    cx.notify();
                }
            });
        })
        .detach();
        Self {
            owner,
            _owner_closed: owner_closed,
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(owner) = self.owner.upgrade() {
            let focus = owner.read(cx).update_window.focus.clone();
            window.focus(&focus, cx);
        } else {
            window.remove_window();
        }
    }
}

impl Render for Updates {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            window.remove_window();
            return div().into_any_element();
        };
        let theme = owner.read(cx).theme.clone();
        let header = crate::titlebar::header(&theme, window, |window, _| window.remove_window());
        let root = owner.update(cx, |view, cx| {
            let font = &view.config.ui;
            div()
                .id("app-updates-window")
                .key_context("AppUpdates")
                .role(Role::Dialog)
                .aria_label(fl!("update-panel-title"))
                .track_focus(&view.update_window.focus)
                .on_key_down(cx.listener(SheprdWindow::updates_key))
                .on_action(|_: &Close, window, cx| {
                    cx.stop_propagation();
                    window.remove_window();
                })
                .on_action(|action: &crate::RunCommand, window, cx| {
                    crate::window::run_window_command(action.command, window, cx);
                    cx.stop_propagation();
                })
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .bg(rgb(theme.surface))
                .text_color(rgb(theme.foreground))
                .text_font(font)
                .text_size(px(font.size))
                .line_height(px(font.line_height()))
                .children(header)
                .child(view.render_app_update(window, cx))
        });
        crate::titlebar::frame(window, theme.active, false, root).into_any_element()
    }
}
