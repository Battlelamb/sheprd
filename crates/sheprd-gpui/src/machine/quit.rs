//! What the app's quit does about its machines.
//!
//! On macOS, nothing: the machine service runs them, and they go on. A quit
//! only waits for unsaved drafts. GPUI gives its quit handlers 200 ms, so
//! this adds `applicationShouldTerminate:` to AppKit's delegate to hold a
//! quit that comes from the Dock or the system.
//!
//! On Linux, [`request_quit`] intercepts normal app quit before `cx.quit()` so
//! running KVM guests receive a full graceful ACPI shutdown window
//! ([`SHUTDOWN_GRACE`]) to flush writes before being force-stopped. As a final
//! safety net for direct `cx.quit()` calls, GPUI's `on_app_quit` hook also
//! synchronously stops any remaining QEMU/`swtpm` child processes before the
//! app exits.
#![cfg_attr(target_os = "macos", allow(unsafe_code))]

use super::vm;
#[cfg(any(target_os = "linux", test))]
use super::{metadata::MachineCapabilities, vm::Status};
use gpui::App;
#[cfg(target_os = "linux")]
use gpui::AsyncApp;
#[cfg(target_os = "macos")]
use objc2::{
    MainThreadMarker, ffi,
    runtime::{AnyClass, AnyObject, Imp, Sel},
    sel,
};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use std::{cell::Cell, time::Duration};
#[cfg(target_os = "linux")]
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

/// How often a machine on its way down is looked at.
pub(super) const POLL: Duration = Duration::from_millis(100);
/// How long a quit waits for saves and shutdowns. A save stuck past this loses
/// that machine's state, not the user's quit.
#[cfg(target_os = "linux")]
const LIMIT: Duration = Duration::from_secs(120);
/// Maximum time a guest without save/restore gets to complete graceful ACPI
/// shutdown before it is force-stopped so app quit never hangs indefinitely.
#[cfg(any(target_os = "linux", test))]
const SHUTDOWN_GRACE: Duration = Duration::from_secs(15);
/// Bounded fallback wait in GPUI's ~200 ms `on_app_quit` hook if `cx.quit()`
/// was called directly without going through [`request_quit`].
#[cfg(target_os = "linux")]
const LINUX_FALLBACK_GRACE: Duration = Duration::from_millis(120);
#[cfg(target_os = "linux")]
const LINUX_FALLBACK_POLL: Duration = Duration::from_millis(20);

thread_local! {
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    /// Set while saves/shutdowns hold the quit back, so a second quit does not
    /// start a second wait.
    #[cfg(target_os = "linux")]
    static WAITING: Cell<bool> = const { Cell::new(false) };
    /// Set once the quit wait is over, so the quit goes through whatever became
    /// of them: a machine whose save or shutdown failed must not hold the app
    /// forever.
    #[cfg(target_os = "linux")]
    static LEAVING: Cell<bool> = const { Cell::new(false) };
}

/// A draft can change during a long machine shutdown. If it holds the
/// final quit, allow machines to start and be saved on a later attempt.
fn hold_for_editors(cx: &mut App) -> bool {
    let hold = crate::window::hold_editor_quit(cx);
    #[cfg(target_os = "linux")]
    if hold && LEAVING.replace(false) {
        vm::reopen();
    }
    hold
}

/// Installs the platform app-quit handler once.
pub(super) fn install(cx: &mut App) {
    if INSTALLED.replace(true) {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = cx;
        install_macos();
    }
    #[cfg(target_os = "linux")]
    {
        install_linux(cx);
    }
}

/// Gracefully drains any running Linux KVM guests (giving them up to
/// [`SHUTDOWN_GRACE`] to complete ACPI shutdown) before calling `cx.quit()`.
#[cfg(target_os = "linux")]
pub(crate) fn request_quit(cx: &mut App) {
    let running = vm::running();
    if running.is_empty() || LEAVING.get() {
        cx.quit();
        return;
    }
    if WAITING.replace(true) {
        return;
    }
    vm::close();
    let waiter = cx.to_async();
    cx.spawn(async move |_: &mut AsyncApp| {
        drain_running(waiter.clone(), running).await;
        WAITING.set(false);
        LEAVING.set(true);
        waiter.update(|cx| {
            if !hold_for_editors(cx) {
                cx.quit();
            }
        });
    })
    .detach();
}

#[cfg(target_os = "linux")]
fn install_linux(cx: &mut App) {
    cx.on_app_quit(|cx| {
        let running = vm::running();
        // Here rather than in the future, which cannot borrow the app.
        if !running.is_empty() {
            vm::close();
            for name in &running {
                let _ = vm::shut_down(name, cx);
            }
        }
        let app = cx.to_async();
        async move {
            if running.is_empty() {
                return;
            }
            let start = Instant::now();
            while start.elapsed() < LINUX_FALLBACK_GRACE && !vm::running().is_empty() {
                app.background_executor().timer(LINUX_FALLBACK_POLL).await;
            }
            vm::force_stop_all_sync();
        }
    })
    .detach();
}

#[cfg(target_os = "macos")]
fn install_macos() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let application = NSApplication::sharedApplication(mtm);
    let Some(delegate) = application.delegate() else {
        return;
    };
    let object: &AnyObject = (*delegate).as_ref();
    let class: &AnyClass = object.class();
    let answer: extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> NSApplicationTerminateReply =
        should_terminate;
    // SAFETY: `answer` has the method's signature, which `types` spells: an
    // NSUInteger from self, the selector, and the sender. A class that has
    // the method already keeps its own.
    unsafe {
        let imp: Imp = std::mem::transmute(answer);
        let types = c"Q@:@";
        ffi::class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            types.as_ptr(),
        );
    }
    // AppKit may note what a delegate answers as it is set.
    application.setDelegate(Some(&delegate));
}

#[cfg(target_os = "macos")]
extern "C-unwind" fn should_terminate(
    _: &AnyObject,
    _: Sel,
    _: &AnyObject,
) -> NSApplicationTerminateReply {
    // Dock and system termination requests bypass the app's Quit action.
    if vm::app().is_some_and(|app| app.update(hold_for_editors)) {
        NSApplicationTerminateReply::TerminateCancel
    } else {
        NSApplicationTerminateReply::TerminateNow
    }
}

/// What the quit does about a machine it holds for, given its capabilities,
/// whether it was already asked to save/stop, and how long a graceful shutdown
/// has been running.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Done,
    Suspend,
    ShutDown,
    ForceStop,
    Wait,
}

#[cfg(any(target_os = "linux", test))]
fn step(
    status: &Status,
    capabilities: MachineCapabilities,
    asked: bool,
    shutdown_elapsed: Option<Duration>,
    forced: bool,
) -> Step {
    match status {
        // A machine on its way up cannot save yet, and one resuming has
        // already given up its old state, so it is waited for.
        Status::Starting | Status::Saving => Step::Wait,
        Status::Running if capabilities.save_restore => {
            if !asked {
                Step::Suspend
            } else {
                Step::Done
            }
        }
        Status::Running if capabilities.graceful_shutdown => match shutdown_elapsed {
            None => Step::ShutDown,
            Some(elapsed) if elapsed < SHUTDOWN_GRACE => Step::Wait,
            Some(_) if !forced => Step::ForceStop,
            Some(_) => Step::Done,
        },
        Status::Running => {
            if !forced {
                Step::ForceStop
            } else {
                Step::Done
            }
        }
        Status::Stopped | Status::Failed(_) => Step::Done,
    }
}

#[cfg(target_os = "linux")]
async fn drain_running(waiter: AsyncApp, names: Vec<super::Name>) {
    let start = Instant::now();
    let mut asked = HashSet::new();
    let mut shutting_down: HashMap<super::Name, Instant> = HashMap::new();
    let mut forced = HashSet::new();
    while start.elapsed() < LIMIT {
        let mut held = false;
        for name in &names {
            let capabilities = vm::live_capabilities(name).unwrap_or_default();
            let shutdown_elapsed = shutting_down.get(name).map(Instant::elapsed);
            match step(
                &vm::status(name),
                capabilities,
                asked.contains(name),
                shutdown_elapsed,
                forced.contains(name),
            ) {
                Step::Done => {}
                Step::Suspend => {
                    asked.insert(name.clone());
                    waiter.update(|cx| {
                        if let Err(error) = vm::suspend(name, cx) {
                            tracing::warn!(%name, %error, "Cannot suspend machine on quit");
                        }
                    });
                    held = true;
                }
                Step::ShutDown => {
                    shutting_down.insert(name.clone(), Instant::now());
                    if let Err(error) = waiter.update(|cx| vm::shut_down(name, cx)) {
                        tracing::warn!(%name, %error, "Graceful shutdown failed on quit; force stopping");
                        forced.insert(name.clone());
                        waiter.update(|cx| vm::force_stop_running(name, cx));
                    }
                    held = true;
                }
                Step::ForceStop => {
                    forced.insert(name.clone());
                    waiter.update(|cx| vm::force_stop_running(name, cx));
                    held = true;
                }
                Step::Wait => held = true,
            }
        }
        if !held {
            break;
        }
        waiter.background_executor().timer(POLL).await;
    }
}

#[cfg(test)]
mod tests;
