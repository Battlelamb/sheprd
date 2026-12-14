//! Add Device's own window, one for the app, so the terminals stay usable
//! while a device is added. Its forms are still the main window's: they read
//! its devices, config and connections, and the jobs they start report back
//! there. This window draws them and routes its keys to them, and redraws
//! whenever the main window changes, as it reads that view while it draws.

use super::{NearbySetup, Setup, WslSetup, rail};
use crate::menu::Page;
use crate::{SheprdWindow, fonts::StyledFont, i18n::fl};
use gpui::{prelude::*, *};

actions!(add_device_window, [Close, NextSource, PreviousSource]);

/// The window's own keys, scoped to it: its close key, and Ctrl-Tab and
/// Ctrl-Shift-Tab through the rail, which would otherwise reach the app's
/// own Ctrl-Tab binding first. Bound with the app keymap so a config reload,
/// which replaces every binding, keeps them.
pub(crate) fn key_bindings() -> [KeyBinding; 3] {
    let close = if crate::controls::CTRL_SHORTCUTS {
        "ctrl-w"
    } else {
        "cmd-w"
    };
    [
        KeyBinding::new(close, Close, Some("AddDeviceWindow")),
        KeyBinding::new("ctrl-tab", NextSource, Some("AddDeviceWindow")),
        KeyBinding::new("ctrl-shift-tab", PreviousSource, Some("AddDeviceWindow")),
    ]
}

/// The smallest the window can be made: the compact rail beside a form.
const MIN_SIZE: (f32, f32) = (420., 360.);

/// The main window whose forms the Add Device window shows, so another main
/// window brings that one forward rather than opening a second with its own
/// draft. Set while the window is open.
#[derive(Default)]
struct OpenAddDevice(Option<Owner>);
impl Global for OpenAddDevice {}

/// A main window's view and the window it draws in, to act there from
/// another main window.
#[derive(Clone)]
pub(in crate::menu) struct Owner {
    view: WeakEntity<SheprdWindow>,
    window: AnyWindowHandle,
}

impl Owner {
    /// Runs `act` in the owner's own window, once the current update is done.
    pub(in crate::menu) fn defer(
        self,
        cx: &mut App,
        act: impl FnOnce(&mut SheprdWindow, &mut Window, &mut Context<SheprdWindow>) + 'static,
    ) {
        cx.defer(move |cx| {
            let _ = self.window.update(cx, |_, window, cx| {
                self.view.update(cx, |view, cx| act(view, window, cx))
            });
        });
    }
}

/// What Add Device holds while its window is open. Each source keeps its
/// own form, so switching between them loses nothing; closing the window
/// drops them all, which cancels their checks and scans.
pub(in crate::menu) struct AddDevice {
    /// The source the window shows; `None` while it is closed.
    pub(in crate::menu) page: Option<Page>,
    pub(in crate::menu) device_setup: Option<Setup>,
    pub(in crate::menu) wsl_setup: Option<WslSetup>,
    /// Nearby Sheprd, scanning while it lives.
    pub(in crate::menu) nearby_setup: Option<NearbySetup>,
    #[cfg(feature = "coder")]
    pub(in crate::menu) coder: Option<super::coder::Wizard>,
    /// Why a provider's Settings pane could not go further.
    pub(in crate::menu) error: Option<String>,
    /// The window's own focus, holding the keys when no field has them.
    pub(in crate::menu) focus: FocusHandle,
    /// The affirmative button F6 focuses (`explicit_confirmation`).
    pub(in crate::menu) confirm_focus: FocusHandle,
    /// Whether a script opened it rather than the user, so a pairing waits
    /// for a deliberate confirmation.
    pub(in crate::menu) opened_without_user_gesture: bool,
    /// What should take the window's focus once it can, as a form opened from
    /// the main window cannot focus a window that is not the one it runs in.
    pending_focus: Option<FocusHandle>,
    window: Option<WindowHandle<AddDeviceWindow>>,
}

impl AddDevice {
    pub(in crate::menu) fn new(cx: &App) -> Self {
        Self {
            page: None,
            device_setup: None,
            wsl_setup: None,
            nearby_setup: None,
            #[cfg(feature = "coder")]
            coder: None,
            error: None,
            focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
            opened_without_user_gesture: false,
            pending_focus: None,
            window: None,
        }
    }

    /// Drops every form, which cancels what they were running.
    fn clear(&mut self) {
        self.page = None;
        self.device_setup = None;
        self.wsl_setup = None;
        self.nearby_setup = None;
        #[cfg(feature = "coder")]
        {
            self.coder = None;
        }
        self.error = None;
        self.opened_without_user_gesture = false;
        self.pending_focus = None;
    }

    /// Whether `window` is Add Device's.
    fn is(&self, window: &Window) -> bool {
        self.window
            .is_some_and(|handle| AnyWindowHandle::from(handle) == window.window_handle())
    }
}

impl SheprdWindow {
    /// Whether `window` is the Add Device window.
    #[cfg(feature = "cloud")]
    pub(in crate::menu) fn in_add_device(&self, window: &Window) -> bool {
        self.menu.add.is(window)
    }

    /// The source the Add Device window shows, for tests outside the menu.
    #[cfg(test)]
    pub(crate) fn add_device_page(&self) -> Option<Page> {
        self.menu.add.page
    }

    /// Another main window's open Add Device, which this one brings forward
    /// rather than starting a second.
    pub(in crate::menu) fn add_device_elsewhere(&self, cx: &Context<Self>) -> Option<Owner> {
        let owner = cx.try_global::<OpenAddDevice>()?.0.clone()?;
        let view = owner.view.upgrade()?;
        (view.entity_id() != cx.entity_id() && view.read(cx).menu.add.page.is_some())
            .then_some(owner)
    }

    /// Forgets the app-wide record of this view's Add Device window.
    fn forget_add_device_owner(&self, cx: &mut Context<Self>) {
        let mine = cx
            .try_global::<OpenAddDevice>()
            .and_then(|open| open.0.as_ref())
            .is_some_and(|owner| owner.view.entity_id() == cx.entity_id());
        if mine {
            cx.set_global(OpenAddDevice(None));
        }
    }

    /// Whether the Add Device window shows `page`.
    pub(in crate::menu) fn add_device_shows(&self, page: Page) -> bool {
        self.menu.add.page == Some(page)
    }

    /// Shows `page` in the Add Device window, opening the window or bringing
    /// it forward. The main window's own menu closes: what opened Add Device
    /// is done.
    pub(in crate::menu) fn show_add_device(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu.add.page = Some(page);
        if !self.menu.add.is(window) {
            if self.menu.page.is_some() {
                self.dismiss_menu(window, cx);
            }
            cx.set_global(OpenAddDevice(Some(Owner {
                view: cx.entity().downgrade(),
                window: window.window_handle(),
            })));
            let owner = cx.entity().downgrade();
            // Opening a window while this one updates: once the update is done.
            cx.defer(move |cx| open(owner, cx));
        }
        cx.notify();
    }

    /// Opens Add Device on its SSH form, or brings its window forward with
    /// whatever the user had there.
    pub(in crate::menu) fn reopen_add_device(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(owner) = self.add_device_elsewhere(cx) {
            if self.menu.page.is_some() {
                self.dismiss_menu(window, cx);
            }
            owner.defer(cx, |view, window, cx| view.reopen_add_device(window, cx));
            return;
        }
        match self.menu.add.page {
            Some(page) => self.show_add_device(page, window, cx),
            None => self.open_add_device(window, cx),
        }
        cx.notify();
    }

    /// [`Self::show_add_device`], with the keys on the window itself, for a
    /// source whose fields take them only when clicked.
    pub(in crate::menu) fn show_add_device_focused(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_add_device(page, window, cx);
        let focus = self.menu.add.focus.clone();
        self.focus_add_device(&focus, window, cx);
    }

    /// [`crate::menu::explicit_confirmation`] in the Add Device window.
    pub(in crate::menu) fn add_device_confirmation(&self, button: Stateful<Div>) -> Stateful<Div> {
        crate::menu::explicit_confirmation(
            button,
            &self.theme,
            &self.menu.add.confirm_focus,
            self.menu.add.focus.clone(),
        )
    }

    /// Gives `focus` to the Add Device window: at once when the key or click
    /// came from there, otherwise once the window is open.
    pub(in crate::menu) fn focus_add_device(
        &mut self,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu.add.is(window) {
            if !focus.is_focused(window) {
                window.focus(focus, cx);
            }
            return;
        }
        self.menu.add.pending_focus = Some(focus.clone());
        if let Some(handle) = self.menu.add.window {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |view, window, cx| view.take_focus(window, cx));
            });
        }
    }

    /// Closes the Add Device window and drops its forms.
    pub(in crate::menu) fn close_add_device(&mut self, cx: &mut Context<Self>) {
        let handle = self.menu.add.window.take();
        self.menu.add.clear();
        self.forget_add_device_owner(cx);
        if let Some(handle) = handle {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
        cx.notify();
    }

    /// The window closed, by its own controls or `close_add_device`.
    fn add_device_closed(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        if self
            .menu
            .add
            .window
            .is_some_and(|open| AnyWindowHandle::from(open) == handle)
        {
            self.menu.add.window = None;
            self.menu.add.clear();
            self.forget_add_device_owner(cx);
            cx.notify();
        }
    }

    /// Routes a key in the Add Device window to the source it shows.
    fn add_device_window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.menu.add.page else {
            return;
        };
        if self.add_device_rail_key(event, window, cx)
            || self.add_device_confirm_key(event, window, cx)
        {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        // The focused confirmation button owns activation, on release.
        if self.menu.add.confirm_focus.is_focused(window)
            && matches!(event.keystroke.key.as_str(), "enter" | "space")
        {
            cx.stop_propagation();
            return;
        }
        match page {
            Page::AddDevice => {
                if self.add_device_key(event, window, cx) {
                    cx.stop_propagation();
                    window.prevent_default();
                }
            }
            Page::AddWsl => self.add_wsl_key(event, window, cx),
            Page::AddNearby => self.add_nearby_key(event, window, cx),
            #[cfg(feature = "cloud")]
            Page::AddCloud(provider) => self.add_cloud_key(provider, event, window, cx),
            #[cfg(feature = "cloud")]
            Page::AddProvider => self.add_provider_key(event, window, cx),
            #[cfg(feature = "coder")]
            Page::AddCoder if self.coder_key(event, window, cx) => {
                cx.stop_propagation();
                window.prevent_default();
            }
            _ => {}
        }
    }

    /// The keys the main window's dialogs guard their confirmations with: a
    /// held or modified Enter confirms nothing, as it may have been pressed
    /// for the step before, and F6 moves to the confirmation button. Whether
    /// the key was used.
    fn add_device_confirm_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let plain = event.keystroke.modifiers == Modifiers::default();
        if key == "enter" && (event.is_held || !plain) {
            return true;
        }
        let confirm = &self.menu.add.confirm_focus;
        if key == "f6" && plain && self.menu.add.focus.contains(confirm, window) {
            if !event.is_held {
                window.focus(confirm, cx);
            }
            return true;
        }
        false
    }

    /// The source the window shows, filling it.
    fn render_add_device_page(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        match self.menu.add.page {
            Some(Page::AddDevice) => self.render_add_device(compact, cx).into_any_element(),
            Some(Page::AddWsl) => self.render_add_wsl(compact, cx).into_any_element(),
            Some(Page::AddNearby) => self.render_add_nearby(compact, cx).into_any_element(),
            _ => self
                .render_cloud_dialog(compact, cx)
                .unwrap_or_else(|| div().into_any_element()),
        }
    }
}

/// Opens the Add Device window for `owner`, or brings the open one forward.
fn open(owner: WeakEntity<SheprdWindow>, cx: &mut App) {
    crate::opening::settled(move |cx| open_settled(owner, cx), cx);
}

fn open_settled(owner: WeakEntity<SheprdWindow>, cx: &mut App) {
    let Ok((open, scale)) = owner.read_with(cx, |view, _| {
        (view.menu.add.window, view.config.ui.size / 12.)
    }) else {
        return;
    };
    if let Some(handle) = open
        && handle
            .update(cx, |view, window, cx| {
                view.take_focus(window, cx);
                window.activate_window();
            })
            .is_ok()
    {
        return;
    }
    let size = size(
        px(rail::WIDTH * scale),
        px(rail::HEIGHT * scale + crate::titlebar::HEIGHT),
    );
    let bounds = Bounds::centered(None, size, cx);
    let opener = owner.clone();
    crate::opening::window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(gpui::size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
            titlebar: Some(crate::titlebar::options(&fl!("add-device-title"))),
            app_owns_titlebar_drag: cfg!(target_os = "macos"),
            ..Default::default()
        },
        move |window, cx| {
            crate::taskbar::mark(window, cx);
            cx.new(|cx| AddDeviceWindow::new(opener, window, cx))
        },
        move |opened, cx| match opened {
            Ok(handle) => {
                let _ = owner.update(cx, |view, cx| {
                    // Closed before it could open: nothing is left to show.
                    if view.menu.add.page.is_none() {
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                        });
                        return;
                    }
                    view.menu.add.window = Some(handle);
                });
                let _ = handle.update(cx, |view, window, cx| view.take_focus(window, cx));
            }
            Err(error) => {
                tracing::error!(category = "device_setup", %error, "Unable to open Add Device");
                let _ = owner.update(cx, |view, cx| view.close_add_device(cx));
            }
        },
        cx,
    );
}

/// The Add Device window's view: the main window's forms, drawn here.
pub(crate) struct AddDeviceWindow {
    owner: WeakEntity<SheprdWindow>,
}

impl AddDeviceWindow {
    fn new(owner: WeakEntity<SheprdWindow>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        let closed = owner.clone();
        cx.on_release(move |_, cx| {
            let _ = closed.update(cx, |view, cx| view.add_device_closed(handle, cx));
        })
        .detach();
        Self { owner }
    }

    /// Focuses what the forms asked for, or the window itself when nothing
    /// in it has the keys.
    fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let (pending, root) = owner.update(cx, |view, _| {
            (
                view.menu.add.pending_focus.take(),
                view.menu.add.focus.clone(),
            )
        });
        // Brought forward with nothing asked for: the field being edited
        // keeps the keys, and only a window holding none gets its own.
        let Some(focus) = pending.or_else(|| window.focused(cx).is_none().then_some(root)) else {
            return;
        };
        if !focus.is_focused(window) {
            window.focus(&focus, cx);
        }
    }
}

impl Render for AddDeviceWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            window.remove_window();
            return div().into_any_element();
        };
        let theme = owner.read(cx).theme.clone();
        let header = crate::titlebar::header(&theme, window, |window, _| {
            window.remove_window();
        });
        let root = owner.update(cx, |view, cx| {
            let font = &view.config.ui;
            let compact =
                window.viewport_size().width < px(rail::COMPACT_BELOW * (font.size / 12.));
            div()
                .id("add-device-window")
                .debug_selector(|| "add-device-window".into())
                .key_context("AddDeviceWindow")
                // Focus rests here when no field has it, so this is what a
                // screen reader announces for the window.
                .role(Role::Dialog)
                .aria_label(SharedString::from(fl!("add-device-title")))
                .track_focus(&view.menu.add.focus)
                .on_key_down(cx.listener(SheprdWindow::add_device_window_key))
                .on_action(cx.listener(|this, _: &Close, _, cx| {
                    cx.stop_propagation();
                    this.close_add_device(cx);
                }))
                .on_action(cx.listener(|this, _: &NextSource, window, cx| {
                    cx.stop_propagation();
                    this.step_add_device_source(false, window, cx);
                }))
                .on_action(cx.listener(|this, _: &PreviousSource, window, cx| {
                    cx.stop_propagation();
                    this.step_add_device_source(true, window, cx);
                }))
                .on_action(cx.listener(|_, action: &crate::RunCommand, window, cx| {
                    // Session commands never reach a main window from here.
                    crate::window::run_window_command(action.command, window, cx);
                    cx.stop_propagation();
                }))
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
                .child(view.render_add_device_page(compact, cx))
        });
        crate::titlebar::frame(window, theme.active, false, root).into_any_element()
    }
}

/// Whether the Add Device window is open, for tests of what opens it.
#[cfg(test)]
pub(crate) fn is_open(view: &Entity<SheprdWindow>, cx: &mut App) -> bool {
    view.read(cx)
        .menu
        .add
        .window
        .is_some_and(|handle| handle.update(cx, |_, _, _| ()).is_ok())
}

/// The open Add Device window, to draw, click, and type into, once what
/// `main` ran opened it. Like `add_window_view`'s, the context lives for the
/// rest of the test.
#[cfg(test)]
#[allow(clippy::expect_used)]
pub(crate) fn test_window(
    view: &Entity<SheprdWindow>,
    main: &mut VisualTestContext,
) -> &'static mut VisualTestContext {
    main.run_until_parked();
    let handle = main
        .update(|_, cx| view.read(cx).menu.add.window)
        .expect("the Add Device window opened");
    let window = VisualTestContext::from_window(handle.into(), main);
    let window = Box::leak(Box::new(window));
    window.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    window
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod keys_tests;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
