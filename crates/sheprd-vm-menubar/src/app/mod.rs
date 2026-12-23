//! The app: its windows, drawn with GPUI, beside the item in the menu bar.

pub(crate) mod activity_page;
pub(crate) mod agents_page;
pub(crate) mod alerts;
pub(crate) mod assets;
pub(crate) mod images_page;
pub(crate) mod install;
pub(crate) mod machine_page;
pub(crate) mod overview_page;
pub(crate) mod panel;
pub(crate) mod screens;
pub(crate) mod settings_page;
pub(crate) mod sheets;
pub(crate) mod shell;
pub(crate) mod theme;
pub(crate) mod widgets;
pub(crate) mod windows;

use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, WindowingRequest, actions};
use sheprd_vm_menubar::{
    controller::{ControllerConfig, MenuController},
    macos::StatusBar,
};
use std::rc::Rc;

actions!(
    sheprd_vm,
    [
        CloseSheet,
        CloseWindow,
        Hide,
        HideOthers,
        Minimize,
        Quit,
        ShowSettings,
        ShowWindow,
        SubmitSheet
    ]
);

/// What lives as long as the app does.
struct Running {
    controller: Rc<MenuController>,
    windows: windows::Windows,
    _status_bar: Option<StatusBar>,
}

impl gpui::Global for Running {}

/// Runs the app until the person quits it. `show_window` opens the window at
/// once, as for someone who opened the app rather than logged in.
pub(crate) fn run(config: ControllerConfig, show_window: bool) {
    let application = gpui_platform::application()
        .with_assets(assets::Assets)
        // No Dock icon until a window is open.
        .with_windowing(WindowingRequest::Headless);
    application.on_reopen(|cx| windows::open_main(None, cx));
    application.run(move |cx| {
        gpui_kit::init(cx);
        theme::apply(cx.window_appearance(), cx);
        set_menus(cx);

        let controller = Rc::new(MenuController::start(config));
        // AppKit calls while GPUI may be busy, so presses wait here.
        let (requests, presses) = async_channel::unbounded();
        let status_bar = StatusBar::install(
            Rc::clone(&controller),
            Box::new(move |anchor| {
                let _ = requests.try_send(anchor);
            }),
        );
        cx.set_global(Running {
            controller: Rc::clone(&controller),
            windows: windows::Windows::default(),
            _status_bar: status_bar,
        });
        cx.spawn(async move |cx| {
            while let Ok(anchor) = presses.recv().await {
                cx.update(|cx| windows::toggle_panel(anchor, cx));
            }
        })
        .detach();
        cx.on_window_closed(|cx, id| windows::window_closed(id, cx))
            .detach();
        alerts::start(controller, cx);
        if show_window {
            windows::open_main(None, cx);
        }
    });
}

fn set_menus(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-0", ShowWindow, None),
        KeyBinding::new("cmd-,", ShowSettings, None),
        KeyBinding::new("escape", CloseWindow, Some("Panel")),
        KeyBinding::new("escape", CloseSheet, Some("Sheet")),
        KeyBinding::new("enter", SubmitSheet, Some("Sheet")),
    ]);
    // The worker lets go of its leases first; the menu bar item then quits.
    cx.on_action(|_: &Quit, cx| cx.defer(windows::quit));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowSettings, cx| cx.defer(windows::open_settings));
    cx.on_action(|_: &ShowWindow, cx| cx.defer(|cx| windows::open_main(None, cx)));
    cx.on_action(|_: &CloseWindow, cx| {
        with_active_window(cx, |window, _| window.remove_window());
    });
    cx.on_action(|_: &Minimize, cx| {
        with_active_window(cx, |window, _| window.minimize_window());
    });
    cx.set_menus([
        Menu::new("Sheprd VM").items([
            MenuItem::action("Settings…", ShowSettings),
            MenuItem::separator(),
            MenuItem::action("Hide Sheprd VM", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::separator(),
            MenuItem::action("Quit Sheprd VM", Quit),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", gpui_kit::component::input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", gpui_kit::component::input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", gpui_kit::component::input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", gpui_kit::component::input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", gpui_kit::component::input::Paste, OsAction::Paste),
            MenuItem::os_action(
                "Select All",
                gpui_kit::component::input::SelectAll,
                OsAction::SelectAll,
            ),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Close Window", CloseWindow),
            MenuItem::separator(),
            MenuItem::action("Sheprd VM", ShowWindow),
        ]),
    ]);
}

fn with_active_window(cx: &mut App, act: impl FnOnce(&mut gpui::Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, cx| act(window, cx));
        }
    });
}
