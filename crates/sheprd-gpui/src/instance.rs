//! Whether this app process is the user's primary Sheprd or a secondary one
//! started beside it.
//!
//! The primary owns what only one app may: the control socket, the saved
//! tabs and their lock, the app's state files, the updater, and the services
//! that act for the whole machine. A secondary shows the same daemons and
//! terminals, but reads the app's state once and saves none of it, so neither
//! app overwrites the other's drafts, notes, or tabs.
//!
//! The stores daemons share (device tags, text shortcuts, favorite agents)
//! read each daemon in a secondary but offer it nothing, keeping the
//! secondary's own edits until it quits. Read marks still go to the daemon,
//! as reading an agent in either app is reading it.
//!
//! The role is settled once, before any store is read, by binding the
//! control socket: whichever app holds it is the primary. Only a live app
//! answering on it makes this one secondary, so a daemon briefly holding
//! the saved-tab lock never does.

use std::sync::atomic::{AtomicBool, Ordering};

static SECONDARY: AtomicBool = AtomicBool::new(false);

/// Settles this process's role by claiming the control socket, which
/// [`crate::control::install`] then serves. Call it once, before the stores
/// are read.
pub(crate) fn claim() {
    if crate::control::claim() == crate::control::Claim::Taken {
        tracing::info!("Another Sheprd is running: this one saves no app state");
        SECONDARY.store(true, Ordering::Relaxed);
    }
}

/// Whether another app is the primary, so this one must not write the
/// app's shared state or run its machine-wide services.
pub(crate) fn is_secondary() -> bool {
    SECONDARY.load(Ordering::Relaxed)
}

/// Whether `args` ask for another app beside a running one rather than
/// bringing that one forward, which only Linux and Windows launches do.
#[cfg(any(windows, target_os = "linux", test))]
pub(crate) fn wants_new(args: &[std::ffi::OsString]) -> bool {
    args.iter().any(|arg| arg == NEW_INSTANCE)
}

/// The launch flag that starts a secondary app beside a running one.
pub(crate) const NEW_INSTANCE: &str = "--new-instance";

impl crate::SheprdWindow {
    /// Says, once as the app's first window opens, that a secondary app
    /// saves none of its changes, so none is lost unknowingly.
    pub(crate) fn note_secondary(&mut self, cx: &mut gpui::Context<Self>) {
        if is_secondary() {
            let notice = crate::i18n::fl!("window-secondary-notice");
            self.show_flash(crate::window::Flash::hint(notice).sticky(), cx);
        }
    }
}

#[cfg(test)]
mod tests;
