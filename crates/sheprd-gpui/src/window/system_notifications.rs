//! OS notification center delivery for Herdr's shared `system` toast setting.
//!
//! GPUI owns the platform work: `UNUserNotificationCenter` on macOS (only from
//! an app bundle; it asks for permission on the first post) and WinRT toasts
//! on Windows. Linux posts freedesktop notifications over one shared D-Bus
//! connection of its own, because GPUI's opens one per notification (see
//! `freedesktop`). Posting never blocks this thread. Notifications are
//! silent: sounds stay with the sound service and its per-agent policy.
//!
//! GPUI accepts one app-wide response handler, so this registry routes a click
//! back to the window, host, and connection generation that posted it. The
//! window then resolves the target through the toast path, which rejects a
//! reconnected inbox or a restarted daemon instead of guessing.
// i18n: migrated

mod answers;
mod background;
mod core;
#[cfg(target_os = "linux")]
mod freedesktop;
mod post_helper;
#[cfg(test)]
pub(crate) use background::waiting_click_for_test;
pub(crate) use background::{
    ServiceState, daemon_command, follow_settings, hold_posting, open_waiting_click, programs,
    refresh_service_state, service_state, sync_service,
};
pub(crate) use post_helper::run_helper as run_post_helper;
#[cfg(windows)]
mod toast;

use super::SheprdWindow;
use crate::window::main_window::MainWindow;
use crate::{notifications::SystemPost, state::LiveState};
use gpui::{App, Context, Global, SharedString, SystemNotification, Window};
use sheprd_backend::TerminalId;
use std::{
    collections::VecDeque,
    sync::{Mutex, Weak},
    time::{Duration, Instant},
};

/// Clicks are routed for this many recent posts; older ones only focus nothing.
const REGISTRY_LIMIT: usize = 64;
/// Clear All Notifications withdraws this many of the latest notifications
/// the app posted, more than it routes clicks for: an older banner that no
/// longer opens anything still leaves the notification center.
const WITHDRAW_LIMIT: usize = 256;
/// Two windows attached to the same host receive the same event. The second
/// window's copy within this interval is a duplicate, not a new event.
const DUPLICATE_WINDOW: Duration = Duration::from_secs(2);
/// Long enough to switch to another app before the QA preview arrives.
const PREVIEW_DELAY: Duration = Duration::from_secs(3);

struct Posted {
    tag: SharedString,
    window: MainWindow,
    target: Target,
    /// The request its buttons answer, until one of them is pressed.
    request: Option<answers::Request>,
    at: Instant,
    /// The notification daemon's id, once its reply arrives.
    #[cfg(target_os = "linux")]
    bus_id: Option<u32>,
}

/// Where a click on a posted notification leads.
#[derive(Clone)]
enum Target {
    /// A Herdr 1 daemon's notice, resolved through the toast path against
    /// the connection that posted it.
    Notice {
        endpoint: String,
        generation: u64,
        inbox: Weak<Mutex<LiveState>>,
        id: u64,
    },
    /// The agent in a herdr-core terminal on this computer.
    Core(TerminalId),
}

#[derive(Default)]
pub(crate) struct Registry {
    posted: VecDeque<Posted>,
    /// The tags of the latest notifications posted, for [`withdraw_all`].
    delivered: VecDeque<SharedString>,
    /// The ids the Linux notification server gave the latest of them.
    #[cfg(target_os = "linux")]
    bus_ids: VecDeque<u32>,
    identity: bool,
    #[cfg(target_os = "linux")]
    bus: freedesktop::Bus,
    #[cfg(target_os = "linux")]
    outbox: freedesktop::Outbox,
    /// Counts [`withdraw_all`] calls, so a Notify sent before one and
    /// answered after it is closed, and its id never reaches a newer post.
    #[cfg(target_os = "linux")]
    withdrawals: u64,
    /// What the shell offers, once known; until then GPUI posts.
    #[cfg(windows)]
    shell: Option<toast::Shell>,
    #[cfg(windows)]
    toasts: toast::Toasts,
    #[cfg(test)]
    click_key: Option<String>,
}

impl Global for Registry {}

impl Registry {
    /// Whether another window already posted this tag just now.
    fn duplicate(&self, tag: &str, window: &MainWindow, now: Instant) -> bool {
        self.posted.iter().any(|posted| {
            posted.tag == tag
                && posted.window != *window
                && now.saturating_duration_since(posted.at) < DUPLICATE_WINDOW
        })
    }

    fn record(&mut self, posted: Posted) {
        #[cfg(target_os = "linux")]
        let posted = Posted {
            // A replacement remains clickable while its Notify reply is pending.
            bus_id: self.find(&posted.tag).and_then(|old| old.bus_id),
            ..posted
        };
        remember(&mut self.delivered, posted.tag.clone());
        self.posted.retain(|old| old.tag != posted.tag);
        if self.posted.len() == REGISTRY_LIMIT {
            self.posted.pop_front();
        }
        self.posted.push_back(posted);
    }

    fn find(&self, tag: &str) -> Option<&Posted> {
        self.posted.iter().rev().find(|posted| posted.tag == tag)
    }

    /// The Linux outbox sends only one request at a time, so a reply cannot
    /// overwrite the id of a newer request.
    #[cfg(target_os = "linux")]
    fn set_bus_id(&mut self, tag: &str, bus_id: u32) {
        remember(&mut self.bus_ids, bus_id);
        if let Some(posted) = self.posted.iter_mut().rev().find(|p| p.tag == tag) {
            posted.bus_id = Some(bus_id);
        }
    }

    #[cfg(target_os = "linux")]
    fn find_bus_id(&self, bus_id: u32) -> Option<&Posted> {
        self.posted
            .iter()
            .rev()
            .find(|posted| posted.bus_id == Some(bus_id))
    }
}

/// Adds `item` to the bounded `list` as its newest entry.
fn remember<T: PartialEq>(list: &mut VecDeque<T>, item: T) {
    list.retain(|old| *old != item);
    if list.len() == WITHDRAW_LIMIT {
        list.pop_front();
    }
    list.push_back(item);
}

/// Only the user's own app posts. Fixtures and tests leave this uninstalled,
/// so they never reach the notification center or prompt for permission.
pub(crate) fn install(cx: &mut App) {
    install_registry(cx);
    // The daemon that posts while the app is closed follows the settings.
    sync_service(cx);
    // It posts again once no main window does, though Settings stays open.
    cx.on_window_closed(|cx, _| {
        background::release_posting_without_windows(cx);
    })
    .detach();
    // It posts as the app but never asks for permission, so the app asks as
    // it starts with notices going to the OS, as a new setup does.
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    if cx
        .try_global::<crate::app::InitialAppearance>()
        .is_some_and(|appearance| appearance.config.notifications.system)
    {
        crate::app_badge::ask_permission();
    }
    #[cfg(target_os = "linux")]
    freedesktop::connect(cx);
}

/// Everything but the Linux session bus and the Windows shell, which tests
/// must not reach: on a computer with the app installed, knowing the shell
/// sends a test's notifications to the user as real toasts.
pub(crate) fn install_registry(cx: &mut App) {
    cx.set_global(Registry::default());
    #[cfg(windows)]
    if !cfg!(test) {
        let prepare = cx.background_executor().spawn(async { toast::prepare() });
        cx.spawn(async move |cx| {
            let shell = prepare.await;
            cx.update(|cx| cx.global_mut::<Registry>().shell = Some(shell));
        })
        .detach();
    }
    cx.on_system_notification_response(|response, cx| {
        respond(&response.tag, response.action_id.as_deref(), cx);
    });
}

/// Acts on a press of the notification `tag`: an answer button answers its
/// request where it waits, and leaves the user where they are; the body,
/// Open, and an answer that can no longer be sent open the target.
pub(super) fn respond(tag: &str, action: Option<&str>, cx: &mut App) -> bool {
    if let Some((nonce, index)) = action.and_then(answers::parse)
        && answer(tag, nonce, index, cx)
    {
        return true;
    }
    open(tag, cx)
}

/// Sends answer `index` of the request `tag` offered, when that request is
/// still the one with `nonce`: a press on a banner a newer one replaced
/// opens it. Each banner answers once: a second press, or one after the
/// request went away, opens it. The answer goes through whichever window
/// holds the chat, the posting window first.
fn answer(tag: &str, nonce: u64, index: usize, cx: &mut App) -> bool {
    if !cx.has_global::<Registry>() {
        return false;
    }
    let posted = cx
        .global_mut::<Registry>()
        .posted
        .iter_mut()
        .rev()
        .find(|posted| posted.tag == tag);
    let Some((posted, request)) = posted.and_then(|posted| {
        if posted.request.as_ref()?.nonce != nonce {
            return None;
        }
        Some((posted.window.clone(), posted.request.take()?))
    }) else {
        return false;
    };
    let holds =
        |handle: &MainWindow, cx: &App| handle.read(cx).is_ok_and(|view| view.holds_chat(&request));
    let Some(window) = std::iter::once(posted)
        .chain(MainWindow::all(cx))
        .find(|handle| holds(handle, cx))
    else {
        return false;
    };
    window
        .update(cx, |view, _, cx| {
            view.answer_from_notification(&request, index, cx)
        })
        .unwrap_or(false)
}

#[cfg(test)]
pub(crate) fn set_click_key_for_test(key: String, cx: &mut App) {
    cx.global_mut::<Registry>().click_key = Some(key);
}

/// Brings forward the window that posted `tag` and opens its target, as a
/// click on the notification does; whether this app posted it recently, or
/// it names an agent the daemon posted about while the app was closed. Only
/// for clicks the notification center itself hands the app; a link takes
/// [`open_link`].
pub(crate) fn open(tag: &str, cx: &mut App) -> bool {
    open_with(tag, Unposted::Trusted, cx)
}

/// [`open`] for a `sheprd://notification` link, which any web page or local
/// program can open too: a notification the app did not post opens only
/// when its tag carries the daemon's signature (`sheprd_notify::clicks`).
pub(crate) fn open_link(tag: &str, cx: &mut App) -> bool {
    open_with(tag, Unposted::Signed, cx)
}

/// How far a tag the app did not post is believed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unposted {
    /// The notification center handed the click over: a plain tag names
    /// its agent.
    Trusted,
    /// A link: only a signed tag does.
    Signed,
}

fn open_with(tag: &str, unposted: Unposted, cx: &mut App) -> bool {
    let Some((window, target)) = cx.try_global::<Registry>().and_then(|registry| {
        let posted = registry.find(tag)?;
        Some((posted.window.clone(), posted.target.clone()))
    }) else {
        if !cx.has_global::<Registry>() {
            return false;
        }
        let key = || {
            #[cfg(test)]
            if let Some(key) = cx
                .try_global::<Registry>()
                .and_then(|registry| registry.click_key.clone())
            {
                return Some(key);
            }
            crate::preferences::state_dir()
                .and_then(|dir| sheprd_notify::clicks::read(&sheprd_notify::clicks::key_path(&dir)))
        };
        let signed = key().and_then(|key| sheprd_notify::clicks::verify(&key, tag));
        let terminal = match unposted {
            Unposted::Trusted => signed.or_else(|| sheprd_notify::text::terminal_of(tag)),
            Unposted::Signed => signed,
        };
        return terminal.is_some_and(|terminal| background::open_unposted(terminal, cx));
    };
    cx.activate(true);
    match target {
        Target::Notice {
            endpoint,
            generation,
            inbox,
            id,
        } => window
            .update(cx, |view, window, cx| {
                view.open_system_notification(&endpoint, generation, &inbox, id, window, cx);
            })
            .is_ok(),
        Target::Core(terminal) => core::open(window, &terminal, cx),
    }
}

/// Takes back the latest notifications this app posted (up to
/// [`WITHDRAW_LIMIT`]), Herdr 1 and Herdr 2 alike, and forgets their click
/// routes and what still waits to post. Best effort, as the platforms
/// allow: GPUI removes its own on macOS and Windows, the Linux session bus
/// closes them by the server's id, and Windows' Action Center drops the
/// app's own toasts. Notifications left from an earlier run of the app are
/// unknown here and stay, except on Windows.
pub(crate) fn withdraw_all(cx: &mut App) {
    if !cx.has_global::<Registry>() {
        return;
    }
    let registry = cx.global_mut::<Registry>();
    registry.posted.clear();
    let delivered = std::mem::take(&mut registry.delivered);
    #[cfg(target_os = "linux")]
    {
        // Pending posts lost their routes, so the outbox drops them, and a
        // Notify in flight is closed once its id arrives.
        registry.withdrawals += 1;
        let ids = std::mem::take(&mut registry.bus_ids);
        freedesktop::withdraw(ids, cx);
    }
    #[cfg(windows)]
    if cx
        .global::<Registry>()
        .shell
        .is_some_and(|shell| shell.links)
        && let Err(error) = toast::clear()
    {
        tracing::warn!(error = ?error, "Could not clear the app's toasts");
    }
    // GPUI's own posts: macOS, Windows before the shell links toasts, and
    // tests. GPUI cannot close a notification on Linux; those went over the
    // app's own bus above.
    for tag in &delivered {
        cx.dismiss_system_notification(tag).detach();
    }
}

/// Hands `notification` to the OS: GPUI's center, the Linux session bus,
/// or Windows' own toasts where the shell links them.
fn deliver(notification: SystemNotification, cx: &mut App) {
    // Windows needs an AppUserModelID to show toasts, and setting one
    // changes taskbar grouping, so only users of system delivery get it.
    if !cx.global::<Registry>().identity {
        cx.set_app_identity(crate::constants::APP_ID, crate::constants::WINDOW_TITLE);
        cx.global_mut::<Registry>().identity = true;
    }
    #[cfg(target_os = "linux")]
    match &cx.global::<Registry>().bus {
        freedesktop::Bus::Gpui => {}
        freedesktop::Bus::Unavailable => {
            tracing::debug!("Skipping a system notification: no session bus");
            return;
        }
        freedesktop::Bus::Connected(session) => {
            let session = session.clone();
            freedesktop::post(session, notification, cx);
            return;
        }
    }
    #[cfg(windows)]
    {
        let registry = cx.global_mut::<Registry>();
        if registry.shell.is_some_and(|shell| shell.links) {
            match registry.toasts.show(&notification) {
                Ok(()) => return,
                Err(error) => tracing::warn!(error = ?error, "Falling back to GPUI's toast"),
            }
        }
    }
    cx.show_system_notification(notification);
}

impl SheprdWindow {
    /// Posts what the last tick made ready. Runs from the poll loop only.
    pub(crate) fn post_system_notifications(&mut self, window: &Window, cx: &mut Context<Self>) {
        let posts =
            crate::notifications::take_system(&mut self.endpoints, self.config.notifications);
        if posts.is_empty() {
            return;
        }
        let Some(handle) = MainWindow::of(window, cx) else {
            return;
        };
        let now = Instant::now();
        for post in posts {
            if cx
                .try_global::<Registry>()
                .is_some_and(|registry| registry.duplicate(&post.tag, &handle, now))
            {
                continue;
            }
            self.show_system_notification(handle.clone(), post, now, cx);
        }
    }

    /// Hands one notice to the OS and records where its click goes. A no-op
    /// without the registry, which only normal launches install.
    fn show_system_notification(
        &self,
        handle: MainWindow,
        post: SystemPost,
        now: Instant,
        cx: &mut Context<Self>,
    ) {
        let SystemPost {
            endpoint,
            id,
            tag,
            title,
            body: text,
        } = post;
        let Some(source) = self.endpoints.get(endpoint) else {
            return;
        };
        if cx.try_global::<Registry>().is_none() {
            return;
        }
        let label =
            (self.endpoints.len() > 1).then(|| crate::notifications::safe_text(&source.label, 80));
        let tag = SharedString::from(tag);
        let notification = SystemNotification {
            tag: tag.clone(),
            title: title.into(),
            body: sheprd_notify::text::body(label.as_deref(), text.as_deref()).into(),
            actions: Vec::new(),
        };
        cx.global_mut::<Registry>().record(Posted {
            tag,
            window: handle,
            target: Target::Notice {
                endpoint: source.id.clone(),
                generation: source.generation,
                inbox: std::sync::Arc::downgrade(&source.connection.inbox),
                id,
            },
            request: None,
            at: now,
            #[cfg(target_os = "linux")]
            bus_id: None,
        });
        deliver(notification, cx);
    }

    /// QA: after a delay long enough to switch away, posts a NeedsAttention
    /// preview for the selected host's focused pane, whatever the delivery
    /// setting, so the banner and its click can be checked by hand.
    pub(crate) fn show_system_notification_preview(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = MainWindow::of(window, cx) else {
            return;
        };
        let timer = cx.background_executor().timer(PREVIEW_DELAY);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |view, cx| {
                view.post_system_notification_preview(handle, cx)
            });
        })
        .detach();
    }

    fn post_system_notification_preview(&mut self, handle: MainWindow, cx: &mut Context<Self>) {
        let index = self.selected_endpoint;
        let snapshot = self.endpoints[index].live.snapshot.clone();
        let title = crate::i18n::fl!("notifications-preview-attention");
        let body = crate::i18n::fl!("notifications-preview-attention-body");
        let mut notice = crate::notifications::Notice::new(
            sheprd_client::protocol::SemanticNotification {
                kind: sheprd_client::protocol::SemanticNotificationKind::NeedsAttention,
                title: title.clone(),
                body: Some(body.clone()),
                sound: None,
                agent: None,
                workspace_id: snapshot
                    .as_ref()
                    .and_then(|s| s.focused_workspace_id.clone()),
                tab_id: snapshot.as_ref().and_then(|s| s.focused_tab_id.clone()),
                pane_id: snapshot.as_ref().and_then(|s| s.focused_pane_id.clone()),
                position: None,
            },
            Instant::now(),
        )
        // Previews keep their own text rather than the pane's context.
        .preview()
        .with_message(title, body)
        .with_snapshot(snapshot.as_deref());
        // Retained like a real post, so a click resolves through the same path.
        notice.posted = true;
        let post = SystemPost {
            endpoint: index,
            id: 0,
            tag: format!("herdr-preview:{}", self.endpoints[index].id),
            title: notice.title.clone(),
            body: notice.body.clone(),
        };
        let toasts = &mut self.endpoints[index].toasts;
        toasts.receive([notice]);
        let Some((id, _)) = toasts.entries.back() else {
            return;
        };
        let post = SystemPost { id: *id, ..post };
        self.show_system_notification(handle, post, Instant::now(), cx);
    }

    /// A click brings this window forward, then navigates like a toast click
    /// when the posting connection is still the current one.
    pub(crate) fn open_system_notification(
        &mut self,
        endpoint_id: &str,
        generation: u64,
        inbox: &Weak<Mutex<LiveState>>,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.activate_window();
        if self.menu.page.is_some() {
            return;
        }
        let Some(inbox) = inbox.upgrade() else {
            return;
        };
        let Some(index) = self.endpoints.iter().position(|e| {
            e.id == endpoint_id
                && e.generation == generation
                && std::sync::Arc::ptr_eq(&e.connection.inbox, &inbox)
        }) else {
            return;
        };
        self.open_notice(index, id, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::PREVIEW_DELAY;
    use gpui::TestAppContext;

    #[gpui::test]
    #[allow(clippy::unwrap_used)]
    fn qa_preview_posts_for_the_focused_pane_after_the_delay(cx: &mut TestAppContext) {
        // Waiting out the delay would otherwise draw the whole window for
        // every frame of the fixture's sidebar spinners.
        cx.update(|cx| cx.set_reduce_motion(true));
        let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
        cx.update(|_, cx| super::install_registry(cx));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| window.focus(&view.focus, cx));
            window.draw(cx).clear(cx);
            window.dispatch_action(Box::new(crate::actions::ShowSystemNotificationPreview), cx);
        });
        cx.run_until_parked();
        // Only GPUI's test platform may take this, never the real shell.
        #[cfg(windows)]
        cx.update(|_, cx| assert!(cx.global::<super::Registry>().shell.is_none()));
        // Delivery is off in the fixture: the preview ignores it, but waits.
        assert!(cx.shown_system_notifications().is_empty());
        cx.executor().advance_clock(PREVIEW_DELAY);
        cx.run_until_parked();
        let shown = cx.shown_system_notifications();
        let [shown] = shown.as_slice() else {
            panic!("expected one notification: {shown:?}");
        };
        assert_eq!(shown.tag, "herdr-preview:local");
        assert_eq!(shown.title, "Needs attention");
        assert!(shown.body.starts_with("QA preview"));
        view.read_with(cx, |view, _| {
            let (_, notice) = view.endpoints[0].toasts.entries.back().unwrap();
            assert!(notice.posted && !notice.visible);
            assert_eq!(
                notice.pane_id,
                view.live.snapshot.as_ref().unwrap().focused_pane_id
            );
        });
    }
}
