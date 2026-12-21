//! Machine tabs: a virtual Mac in a tab, as a browser tab shows a page.
//!
//! On a Mac the machine runs in a service of its own (`sheprd-vm`), so it
//! goes on while the app quits, restarts, or updates, and the app takes it up
//! again as it starts. Its picture is a view that shows the service's frames.
//! That view takes a page's place in the window ([`crate::browser::page`]),
//! so the window's menus and toasts draw over it. On Linux the app runs the
//! machine itself, and quitting shuts it down.
//!
//! A machine outlives its tab: closing the tab leaves it running, which the
//! status bar shows.

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod agent;
pub(crate) mod backend;
pub(crate) mod borrow;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod broker;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod guide;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod install;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod known;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod lend;
pub(crate) mod live;
pub(crate) mod picture;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod quit;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod readiness;
pub(crate) mod remote;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod settings_request;
pub(crate) mod stream;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod vm;

#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub use sheprd_machine_host::Result;
pub use sheprd_machine_host::{Error, MAX_DISPLAY_SIDE, Name, metadata};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use sheprd_machine_host::{configuration, image, settings, store};
#[cfg(target_os = "linux")]
pub(crate) use {
    store::{EMPTY_DISK_BYTES, attach_custom_iso, custom_config_path, eject_custom_iso},
    vm::{custom_unbootable_hint, display_session},
};

/// Applies `[machine]` settings at startup and keeps them updated on config reload.
#[cfg(target_os = "linux")]
pub(crate) fn install_config(config: &crate::config::MachineConfig, cx: &mut gpui::App) {
    settings::set_max_active(config.max_active);
    crate::config::watch::follow(
        cx,
        "machine",
        |config| config.machine,
        |_, machine| settings::set_max_active(machine.max_active),
    )
    .detach();
}

/// An action can originate in the editor itself. Wait for its window to
/// become available before checking drafts, then begin platform shutdown.
pub(crate) fn request_quit(cx: &mut gpui::App) {
    cx.defer(|cx| {
        if crate::window::hold_editor_quit(cx) {
            return;
        }
        #[cfg(target_os = "linux")]
        quit::request_quit(cx);
        #[cfg(not(target_os = "linux"))]
        cx.quit();
    });
}
#[cfg(target_os = "macos")]
pub(crate) use {
    backend::apple::{MachineView, View},
    vm::{install_quit, release, view},
};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use {
    settings::{Display, Limits, Patch, Settings},
    store::{
        Listing, discard_state, drain_settings, list, queue_settings, queued_settings,
        resolve_name, update_settings_with_guest,
    },
    vm::{
        Status, capacity, check_capacity, check_capacity_in, delete, guest_os, running, save_image,
        shut_down, start, status, suspend,
    },
};
