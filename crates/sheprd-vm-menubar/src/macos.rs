//! Native macOS AppKit status bar (`NSStatusBar`) shell for `sheprd-vm-menubar`.
//!
//! Runs as an `Accessory` (menu-bar-only, no Dock icon) app and performs zero
//! blocking I/O on the main thread: every broker call, token write, and HTTP
//! MCP lifecycle action runs on [`MenuController`]'s background worker.

#![allow(unsafe_code)]

use crate::{
    controller::{ControllerConfig, MenuController},
    model::{MenuAction, MenuEntry, build_menu, format_status_title},
    viewer_window::Viewers,
};
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::ProtocolObject,
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSCellImagePosition,
    NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSPasteboard, NSPasteboardTypeString, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{
    MainThreadMarker, NSNotification, NSObject, NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes,
    NSString, NSTimer,
};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

const QUIT_CLEANUP_CAP: Duration = Duration::from_secs(5);

struct DelegateState {
    config: Option<ControllerConfig>,
    controller: Option<MenuController>,
    status_item: Option<Retained<NSStatusItem>>,
    menu: Option<Retained<NSMenu>>,
    timer: Option<Retained<NSTimer>>,
    actions: Vec<MenuAction>,
    last_title: String,
    last_attention: bool,
    quit_started_at: Option<Instant>,
    viewers: Viewers,
}

define_class!(
    // SAFETY: Subclasses NSObject strictly on the main thread via
    // `MainThreadOnly`; `DelegateState` holds no self-referential pointers.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SheprdVmMenuBarDelegate"]
    #[ivars = RefCell<DelegateState>]
    struct StatusBarDelegate;

    unsafe impl NSObjectProtocol for StatusBarDelegate {}

    unsafe impl NSApplicationDelegate for StatusBarDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn application_did_finish_launching(&self, _notification: &NSNotification) {
            self.setup_status_item();
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn application_will_terminate(&self, _notification: &NSNotification) {
            self.teardown();
        }
    }

    unsafe impl NSMenuDelegate for StatusBarDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            self.rebuild_menu(menu);
        }
    }

    impl StatusBarDelegate {
        #[unsafe(method(onMenuAction:))]
        fn on_menu_action(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            let action = {
                let state = self.ivars().borrow();
                usize::try_from(tag)
                    .ok()
                    .and_then(|idx| state.actions.get(idx).cloned())
            };
            let Some(action) = action else {
                return;
            };
            if let MenuAction::ViewVm(machine) = &action {
                self.show_viewer(machine);
                return;
            }
            let should_quit = matches!(action, MenuAction::Quit);
            {
                let mut state = self.ivars().borrow_mut();
                if let Some(controller) = state.controller.as_ref() {
                    controller.dispatch(action);
                }
                if should_quit && state.quit_started_at.is_none() {
                    // Keep the main run loop pumping while the worker finishes
                    // releasing leases (including XPC stops dispatched to the
                    // main queue), then terminate once `is_finished()` flips.
                    state.quit_started_at = Some(Instant::now());
                }
            }
        }

        #[unsafe(method(onTick:))]
        fn on_tick(&self, _timer: &NSTimer) {
            self.sync_status_bar();
        }
    }
);

impl StatusBarDelegate {
    fn new(mtm: MainThreadMarker, config: ControllerConfig) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(RefCell::new(DelegateState {
            config: Some(config),
            controller: None,
            status_item: None,
            menu: None,
            timer: None,
            actions: Vec::new(),
            last_title: String::new(),
            last_attention: false,
            quit_started_at: None,
            viewers: Viewers::default(),
        }));
        unsafe { msg_send![super(this), init] }
    }

    fn setup_status_item(&self) {
        let mtm = MainThreadMarker::from(self);
        let Some(config) = self.ivars().borrow_mut().config.take() else {
            return;
        };

        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        status_item.setVisible(true);

        let menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str("Sheprd VM"));
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        status_item.setMenu(Some(&menu));

        let controller = MenuController::start(config);
        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                0.35,
                self,
                sel!(onTick:),
                None,
                true,
            )
        };
        let run_loop = NSRunLoop::mainRunLoop();
        unsafe {
            run_loop.addTimer_forMode(&timer, NSRunLoopCommonModes);
        }

        {
            let mut state = self.ivars().borrow_mut();
            state.controller = Some(controller);
            state.status_item = Some(status_item);
            state.menu = Some(menu);
            state.timer = Some(timer);
        }
        self.sync_status_bar();
    }

    fn show_viewer(&self, machine: &str) {
        let mtm = MainThreadMarker::from(self);
        let mut state = self.ivars().borrow_mut();
        let Some((socket_path, leases, requests)) = state.controller.as_ref().map(|controller| {
            (
                controller.socket_path().to_owned(),
                controller.human_leases(),
                controller.lease_requests(),
            )
        }) else {
            return;
        };
        state
            .viewers
            .show(mtm, socket_path, machine, leases, requests);
    }

    fn teardown(&self) {
        let mut state = self.ivars().borrow_mut();
        state.viewers.close_all();
        if let Some(timer) = state.timer.take() {
            timer.invalidate();
        }
        if let Some(menu) = state.menu.take() {
            menu.setDelegate(None);
        }
        state.status_item = None;
        if let Some(mut controller) = state.controller.take() {
            // Join only if already finished; never block AppKit's main thread
            // while XPC cleanup callbacks could still depend on the main loop.
            controller.join_if_finished();
        }
    }

    fn sync_status_bar(&self) {
        let mtm = MainThreadMarker::from(self);
        let (snapshot, clipboard, should_quit, worker_finished, quit_started_at) = {
            let state = self.ivars().borrow();
            let Some(controller) = state.controller.as_ref() else {
                return;
            };
            (
                controller.snapshot(),
                controller.take_clipboard(),
                controller.quit_requested(),
                controller.is_finished(),
                state.quit_started_at,
            )
        };

        if let Some(text) = clipboard {
            copy_to_pasteboard(&text);
        }

        let title = format_status_title(&snapshot);
        let attention = title.ends_with('!');
        let mut state = self.ivars().borrow_mut();
        if state.last_title != title || state.last_attention != attention {
            if let Some(status_item) = state.status_item.as_ref()
                && let Some(button) = status_item.button(mtm)
            {
                button.setImagePosition(NSCellImagePosition::ImageLeading);
                button.setTitle(&NSString::from_str(&format!(" {title}")));
                let symbol = if attention {
                    "exclamationmark.triangle.fill"
                } else {
                    "desktopcomputer"
                };
                if let Some(image) = sf_symbol(symbol, "Sheprd Virtual Machines") {
                    button.setImage(Some(&image));
                }
            }
            state.last_title = title;
            state.last_attention = attention;
        }
        if should_quit && state.quit_started_at.is_none() {
            state.quit_started_at = Some(Instant::now());
        }
        drop(state);

        let quit_elapsed = quit_started_at
            .map(|started| started.elapsed() >= QUIT_CLEANUP_CAP)
            .unwrap_or(false);
        if should_quit && (worker_finished || quit_elapsed) {
            let app = NSApplication::sharedApplication(mtm);
            app.terminate(None);
        }
    }

    fn rebuild_menu(&self, menu: &NSMenu) {
        let mtm = MainThreadMarker::from(self);
        let snapshot = {
            let state = self.ivars().borrow();
            let Some(controller) = state.controller.as_ref() else {
                return;
            };
            controller.snapshot()
        };
        let entries = build_menu(&snapshot);
        let mut actions = Vec::new();
        menu.removeAllItems();
        self.populate_menu(mtm, menu, &entries, &mut actions);
        self.ivars().borrow_mut().actions = actions;
    }

    fn populate_menu(
        &self,
        mtm: MainThreadMarker,
        menu: &NSMenu,
        entries: &[MenuEntry],
        actions: &mut Vec<MenuAction>,
    ) {
        populate_menu_items(mtm, menu, entries, actions, Some(self));
    }
}

/// Builds a native AppKit [`NSMenu`] from cross-platform [`MenuEntry`] items.
pub fn build_native_menu(
    mtm: MainThreadMarker,
    title: &str,
    entries: &[MenuEntry],
) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str(title));
    menu.setAutoenablesItems(false);
    let mut actions = Vec::new();
    populate_menu_items(mtm, &menu, entries, &mut actions, None);
    menu
}

fn populate_menu_items(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    entries: &[MenuEntry],
    actions: &mut Vec<MenuAction>,
    target: Option<&StatusBarDelegate>,
) {
    for entry in entries {
        match entry {
            MenuEntry::Separator => {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            }
            MenuEntry::Header(title) => {
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc::<NSMenuItem>(),
                        &NSString::from_str(title),
                        None,
                        &NSString::from_str(""),
                    )
                };
                if let Some(symbol) = header_symbol(title)
                    && let Some(image) = sf_symbol(symbol, title)
                {
                    item.setImage(Some(&image));
                }
                item.setEnabled(false);
                menu.addItem(&item);
            }
            MenuEntry::Action {
                title,
                action,
                enabled,
            } => {
                let tag = actions.len();
                actions.push(action.clone());
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc::<NSMenuItem>(),
                        &NSString::from_str(title),
                        Some(sel!(onMenuAction:)),
                        &NSString::from_str(""),
                    )
                };
                if let Some(delegate) = target {
                    unsafe {
                        item.setTarget(Some(delegate));
                    }
                }
                if let Some(image) = sf_symbol(action_symbol(action), title) {
                    item.setImage(Some(&image));
                }
                item.setTag(tag as isize);
                item.setEnabled(*enabled);
                menu.addItem(&item);
            }
            MenuEntry::Submenu { title, items } => {
                let parent = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc::<NSMenuItem>(),
                        &NSString::from_str(title),
                        None,
                        &NSString::from_str(""),
                    )
                };
                if let Some(image) = sf_symbol(submenu_symbol(title), title) {
                    parent.setImage(Some(&image));
                }
                let sub = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str(title));
                sub.setAutoenablesItems(false);
                populate_menu_items(mtm, &sub, items, actions, target);
                parent.setSubmenu(Some(&sub));
                menu.addItem(&parent);
            }
        }
    }
}

fn sf_symbol(name: &str, description: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(description)),
    )?;
    image.setTemplate(true);
    Some(image)
}

fn header_symbol(title: &str) -> Option<&'static str> {
    if title.starts_with("Host control: impossible") {
        Some("lock.shield.fill")
    } else if title.starts_with("Sheprd VM") {
        Some("desktopcomputer")
    } else if title.starts_with("MCP HTTP:") {
        Some("network")
    } else if title.starts_with("Error:") {
        Some("exclamationmark.circle")
    } else {
        None
    }
}

fn submenu_symbol(title: &str) -> &'static str {
    if title.starts_with("Golden Images") {
        "opticaldisc"
    } else if title == "New Machine" {
        "plus.rectangle.on.rectangle"
    } else if title.starts_with("MCP Server") {
        "network"
    } else if title.starts_with("Audit Log") {
        "list.bullet.rectangle"
    } else {
        "desktopcomputer"
    }
}

fn action_symbol(action: &MenuAction) -> &'static str {
    match action {
        MenuAction::StartVm(_) => "play.fill",
        MenuAction::ViewVm(_) => "macwindow",
        MenuAction::SuspendVm(_) => "pause.fill",
        MenuAction::StopVm { force: false, .. } => "stop.fill",
        MenuAction::StopVm { force: true, .. } => "bolt.slash.fill",
        MenuAction::TakeOverVm(_) => "hand.raised.fill",
        MenuAction::ReleaseHumanLease(_) => "arrow.uturn.backward",
        MenuAction::LaunchDisposableClone(_) => "plus.square.on.square",
        MenuAction::CreateLinuxVm(_) => "terminal",
        MenuAction::NewMacosVm => "apple.logo",
        MenuAction::CancelInstall => "xmark.circle",
        MenuAction::ToggleHttpMcp => "antenna.radiowaves.left.and.right",
        MenuAction::CreateAndCopyBearerToken => "key.fill",
        MenuAction::CopyStdioMcpConfig | MenuAction::CopyHttpMcpConfig => "doc.on.clipboard",
        MenuAction::RevokeAllTokens => "key.slash.fill",
        MenuAction::EmergencyDisconnect => "xmark.shield.fill",
        MenuAction::RefreshNow => "arrow.clockwise",
        MenuAction::Quit => "power",
    }
}

fn copy_to_pasteboard(text: &str) {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let ns_text = NSString::from_str(text);
    let _ = unsafe { pasteboard.setString_forType(&ns_text, NSPasteboardTypeString) };
}

/// Runs the native macOS menu bar event loop until the user quits.
pub fn run(config: ControllerConfig) -> Result<(), String> {
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| "sheprd-vm-menubar must start on the macOS main thread".to_owned())?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let delegate = StatusBarDelegate::new(mtm, config);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
    app.setDelegate(None);
    Ok(())
}
