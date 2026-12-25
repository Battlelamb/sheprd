//! Live display viewer inside an ACP chat for remote host desktop displays
//! (macOS, Linux, Windows) and ADB-connected Android devices (remote & local).
//!
//! A display belongs to the chat that used it: only a chat whose own
//! transcript drove the device (`adb`, Gradle, an emulator), or that opened it
//! with `sheprd display open` or its header pill, shows the pill, the viewer,
//! or the binding paired phones see. Other chats on the same host show nothing.
//!
//! The viewer draws in the conversation, like an image, under the tool call
//! that last used the device, and follows newer calls. A chat with no such
//! entry yet docks it under the header. Streams cost nothing while closed,
//! paused, or off-screen.

mod viewer;

use crate::{
    SheprdWindow,
    chat::{Route, chats::ChatPane},
    config::{chat::DeviceView, corners},
    display::{
        actions::{self, DetectedDisplayAction},
        discovery, live, stream,
    },
    machine::{
        live::StreamMode,
        picture::{self, LivePicture},
        stream::StreamSpec,
    },
    notifications::safe_text,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{
    EntryId, Transcript,
    screen::{DisplayDescriptor, DisplayKind},
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

const STREAM_LEASE_TTL: Duration = Duration::from_secs(3);
const STREAM_LEASE_RENEW: Duration = Duration::from_millis(1200);
/// How long a new device call waits for discovery to find its display
/// before it stops opening the viewer.
const PENDING_TRIGGER_TTL: Duration = Duration::from_secs(30);

struct DisplayWatch {
    recorder: crate::display::recording::Recorder,
    route: Route,
    target_id: String,
    /// True when the user or CLI explicitly chose `(route, target_id)` (e.g.
    /// `sheprd display open --host ... --target ...` or target switcher click).
    /// Explicit selections never silently fall back to a different device or route.
    explicit: bool,
    open: bool,
    /// The person closed it: only they open it again, whichever device the
    /// agent turns to.
    dismissed: bool,
    tall: bool,
    /// The entry the viewer draws under: the latest tool call that used the
    /// device, or the last entry when the viewer was opened by hand.
    anchor: Option<EntryId>,
    mode: StreamMode,
    resume_mode: StreamMode,
    lease_task_running: bool,
    picture: LivePicture,
    frame_size: (u32, u32),
    frame_bytes: usize,
    backend: Option<String>,
    problem: Option<String>,
    last_pill_timer_seq: u64,
    /// When the viewer last drew. A viewer scrolled out of the transcript
    /// stops drawing, and its lease lapses.
    drawn: Option<Instant>,
}

impl DisplayWatch {
    fn new(route: Route, target_id: String, explicit: bool) -> Self {
        Self {
            recorder: Default::default(),
            route,
            target_id,
            explicit,
            open: false,
            dismissed: false,
            tall: false,
            anchor: None,
            mode: StreamMode::Live,
            resume_mode: StreamMode::Live,
            lease_task_running: false,
            picture: LivePicture::default(),
            frame_size: (0, 0),
            frame_bytes: 0,
            backend: None,
            problem: None,
            last_pill_timer_seq: 0,
            drawn: None,
        }
    }

    /// Points the viewer at another display, returning the texture no longer
    /// drawn, for [`picture::release`].
    #[must_use = "pass it to `picture::release`, or its texture is never freed"]
    fn switch_target(
        &mut self,
        route: Route,
        target_id: String,
        explicit: bool,
    ) -> Option<Arc<RenderImage>> {
        let mut released = None;
        if self.route != route || self.target_id != target_id {
            self.recorder.bind(None);
            self.route = route;
            self.target_id = target_id;
            released = self.picture.clear();
            self.frame_size = (0, 0);
            self.frame_bytes = 0;
            self.backend = None;
            self.problem = None;
        }
        self.explicit = explicit;
        released
    }
}

#[derive(Default)]
struct ChatDisplayWatches {
    watches: HashMap<String, DisplayWatch>,
    /// The latest device-using entry each synced chat had, so only a call
    /// made after the chat loaded opens its viewer, never its history.
    seen: HashMap<String, u64>,
    /// New device calls whose display discovery has not found yet; the
    /// viewer opens once it does.
    pending: HashMap<String, Instant>,
    /// Whether each chat used a device anywhere in its transcript.
    used: HashMap<String, UsedScan>,
}

impl Global for ChatDisplayWatches {}

/// How far a chat's transcript was searched for device calls.
#[derive(Clone, Copy)]
struct UsedScan {
    first: Option<EntryId>,
    scanned: usize,
    used: bool,
}

/// Whether `pane_id`'s chat used a device anywhere in its transcript, not
/// only in the recent entries searched for actions. Only entries added since
/// the last call are searched, unless earlier history was loaded above them.
fn used_device(pane_id: &str, entries: &[sheprd_chat_protocol::Entry], cx: &mut App) -> bool {
    let first = entries.first().map(|entry| entry.id);
    let used = &mut cx.default_global::<ChatDisplayWatches>().used;
    let scan = used
        .get(pane_id)
        .copied()
        .filter(|scan| scan.first == first && scan.scanned <= entries.len())
        .unwrap_or(UsedScan {
            first,
            scanned: 0,
            used: false,
        });
    let scan = UsedScan {
        first,
        scanned: entries.len(),
        used: scan.used || actions::used_in(&entries[scan.scanned..]),
    };
    used.insert(pane_id.to_owned(), scan);
    scan.used
}

fn watch<'a>(pane_id: &str, cx: &'a App) -> Option<&'a DisplayWatch> {
    cx.try_global::<ChatDisplayWatches>()?.watches.get(pane_id)
}

fn watch_mut<'a>(pane_id: &str, cx: &'a mut App) -> Option<&'a mut DisplayWatch> {
    cx.default_global::<ChatDisplayWatches>()
        .watches
        .get_mut(pane_id)
}

fn viewer_id(pane_id: &str) -> String {
    format!("chat-display:{pane_id}")
}

fn stream_spec(mode: StreamMode, tall: bool) -> StreamSpec {
    match mode {
        StreamMode::Slow => StreamSpec::new(480, 45, 2),
        StreamMode::Live | StreamMode::Paused => {
            if tall {
                StreamSpec::new(1280, 70, 20)
            } else {
                StreamSpec::new(960, 62, 20)
            }
        }
    }
}

fn target_icon(kind: DisplayKind) -> &'static str {
    match kind {
        DisplayKind::AndroidDevice => "icons/phone.svg",
        DisplayKind::HostDisplay => "icons/computer.svg",
    }
}

fn device_action(mode: DeviceView, transcript: &Transcript) -> Option<DetectedDisplayAction> {
    if mode == DeviceView::Off {
        return None;
    }
    actions::latest_from_transcript(transcript)
}

/// Discovery can suggest a fallback for the button. Auto must never stream
/// a fallback phone or a remote desktop for an Android command.
fn auto_target_matches(
    action: &DetectedDisplayAction,
    active: &DisplayDescriptor,
    available: &[DisplayDescriptor],
) -> bool {
    if !active.online || active.kind != DisplayKind::AndroidDevice {
        return false;
    }
    if let Some(serial) = &action.serial {
        return active.serial.as_ref() == Some(serial);
    }
    !available.iter().any(|other| {
        other.kind == DisplayKind::AndroidDevice && other.online && other.id != active.id
    })
}

/// Records the latest device-using entry of `pane_id` and returns it when it
/// is new since the chat loaded. Nothing counts until the chat has synced, so
/// opening an old conversation never pops its viewer open.
fn note_trigger(pane_id: &str, synced: bool, latest: Option<u64>, cx: &mut App) -> Option<u64> {
    let seen = &mut cx.default_global::<ChatDisplayWatches>().seen;
    match seen.get_mut(pane_id) {
        None => {
            if synced {
                seen.insert(pane_id.to_owned(), latest.unwrap_or(0));
            }
            None
        }
        Some(last) => {
            let seq = latest?;
            if seq == *last {
                return None;
            }
            // A conversation that started over numbers its entries anew.
            let fresh = seq > *last;
            *last = seq;
            fresh.then_some(seq)
        }
    }
}

fn update_trigger(
    pane_id: &str,
    mode: DeviceView,
    synced: bool,
    latest: Option<u64>,
    cx: &mut App,
) {
    if mode == DeviceView::Auto && note_trigger(pane_id, synced, latest, cx).is_some() {
        hold_trigger(pane_id, Instant::now(), cx);
    }
}

/// Holds a new device call of `pane_id` until its display is found.
fn hold_trigger(pane_id: &str, at: Instant, cx: &mut App) {
    cx.default_global::<ChatDisplayWatches>()
        .pending
        .insert(pane_id.to_owned(), at);
}

/// Whether a held device call of `pane_id` should open the viewer now: only
/// once its display is online, and only within `PENDING_TRIGGER_TTL`. A call
/// whose display is still being discovered stays held.
fn take_trigger(pane_id: &str, ready: bool, cx: &mut App) -> bool {
    if !ready {
        return false;
    }
    cx.default_global::<ChatDisplayWatches>()
        .pending
        .remove(pane_id)
        .is_some_and(|at| at.elapsed() < PENDING_TRIGGER_TTL)
}

impl SheprdWindow {
    pub(crate) fn display_recorder(
        &self,
        pane_id: &str,
        cx: &App,
    ) -> Option<crate::display::recording::Recorder> {
        self.chats.pane(pane_id)?;
        watch(pane_id, cx).map(|w| w.recorder.clone())
    }

    /// Translates a desktop chat pane key (`pane-1`, `core:t1`, `core@…`) into
    /// the phone-facing pane ID advertised by `sheprd-remote-control`.
    fn display_remote_pane_id(&self, pane_id: &str) -> Option<String> {
        self.core_terminals.remote_pane_id(pane_id)
    }

    /// Measures the rows that held or now hold `pane_id`'s viewer again.
    fn remeasure_display_rows(&self, pane_id: &str, rows: [Option<EntryId>; 2]) {
        let Some(chat) = self.chats.pane(pane_id) else {
            return;
        };
        for id in rows.into_iter().flatten() {
            chat.remeasure(id);
        }
    }

    /// The header button, target switcher and CLI all select a specific screen.
    /// Later device calls must never redirect that stream to a different phone.
    pub(crate) fn open_chat_display_panel(
        &mut self,
        pane_id: &str,
        route: Route,
        target_id: String,
        cx: &mut Context<Self>,
    ) {
        let prev = watch(pane_id, cx).map(|w| (w.route.clone(), w.target_id.clone()));
        if let Some((old_route, old_target)) = prev
            && (old_route != route || old_target != target_id)
        {
            stream::unsubscribe(&viewer_id(pane_id), &old_route, &old_target, cx);
        }
        // Under the last call that used a device, else under the latest entry.
        let latest = self.chats.pane(pane_id).and_then(|chat| {
            let transcript = chat.session.transcript();
            device_action(self.config.chat.device_view, transcript)
                .map(|action| EntryId(action.entry_seq))
                .or_else(|| transcript.entries.last().map(|entry| entry.id))
        });
        let watches = cx.default_global::<ChatDisplayWatches>();
        let watch = watches
            .watches
            .entry(pane_id.to_owned())
            .or_insert_with(|| DisplayWatch::new(route.clone(), target_id.clone(), true));
        let released = watch.switch_target(route, target_id, true);
        let before = watch.open.then_some(watch.anchor).flatten();
        if !watch.open || watch.anchor.is_none() {
            watch.anchor = latest;
        }
        watch.open = true;
        watch.dismissed = false;
        if watch.mode == StreamMode::Paused {
            watch.mode = watch.resume_mode;
        }
        let after = watch.anchor;
        picture::release(released, cx);
        self.remeasure_display_rows(pane_id, [before, after]);
        self.ensure_display_lease_timer(pane_id, cx);
        cx.notify();
    }

    /// Programmatically closes the inline display viewer for `pane_id` (used by `sheprd display close`).
    pub(crate) fn close_chat_display_panel(&self, pane_id: &str, cx: &mut Context<Self>) {
        self.stop_chat_display(pane_id, true, cx);
    }

    /// Hidden chats can miss an entire interval with Auto disabled. Reset
    /// their baselines and pending calls at reload, before any chat renders.
    pub(crate) fn reset_automatic_displays(&self, cx: &mut Context<Self>) {
        let displays = cx.default_global::<ChatDisplayWatches>();
        displays.seen.clear();
        displays.pending.clear();
        let automatic: Vec<_> = displays
            .watches
            .iter()
            .filter(|(_, watch)| watch.open && !watch.explicit)
            .map(|(pane_id, _)| pane_id.clone())
            .collect();
        for pane_id in automatic {
            self.stop_chat_display(&pane_id, false, cx);
        }
    }

    fn stop_chat_display(&self, pane_id: &str, dismissed: bool, cx: &mut Context<Self>) {
        let closed = watch_mut(pane_id, cx).map(|w| {
            let anchor = w.open.then_some(w.anchor).flatten();
            w.recorder.bind(None);
            w.open = false;
            w.dismissed = dismissed;
            w.explicit = false;
            w.lease_task_running = false;
            (w.route.clone(), w.target_id.clone(), anchor)
        });
        if let Some((route, target, anchor)) = closed {
            stream::unsubscribe(&viewer_id(pane_id), &route, &target, cx);
            self.remeasure_display_rows(pane_id, [anchor, None]);
        }
        live::unbind_pane(pane_id, cx);
        cx.notify();
    }

    /// Renews the viewer lease on a timer while `pane_id` remains visible and
    /// open so quiet displays stay connected without redrawing, and immediately
    /// unsubscribes when the pane is hidden, paused, or closed.
    fn ensure_display_lease_timer(&self, pane_id: &str, cx: &mut Context<Self>) {
        let should_spawn = watch_mut(pane_id, cx).is_some_and(|w| {
            w.open
                && w.mode != StreamMode::Paused
                && !std::mem::replace(&mut w.lease_task_running, true)
        });
        if !should_spawn {
            return;
        }
        let pane_key = pane_id.to_owned();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            // Each tick asks for a redraw; a viewer that did not draw since
            // the last ask is off-screen, scrolled out of its transcript.
            let mut asked = Instant::now();
            loop {
                cx.background_executor().timer(STREAM_LEASE_RENEW).await;
                let keep_going = this.update(cx, |view, cx| {
                    let visible = view.chats.shown(&pane_key)
                        && view.on_screen_chat_panes(cx).iter().any(|p| p == &pane_key);
                    let state = watch(&pane_key, cx).map(|w| {
                        (
                            w.open,
                            w.mode,
                            w.recorder.spec(stream_spec(w.mode, w.tall)),
                            w.route.clone(),
                            w.target_id.clone(),
                            w.drawn.is_some_and(|drawn| drawn >= asked),
                        )
                    });
                    let Some((open, mode, spec, route, target_id, drawn)) = state else {
                        return false;
                    };
                    if !open || mode == StreamMode::Paused || !visible || !drawn {
                        if let Some(w) = watch_mut(&pane_key, cx) {
                            w.recorder.bind(None);
                            w.lease_task_running = false;
                        }
                        stream::unsubscribe(&viewer_id(&pane_key), &route, &target_id, cx);
                        return false;
                    }
                    let _ = stream::subscribe(
                        &viewer_id(&pane_key),
                        &route,
                        &target_id,
                        spec,
                        STREAM_LEASE_TTL,
                        cx,
                    );
                    asked = Instant::now();
                    cx.notify();
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The display this chat shows, if it used one or opened one: the route,
    /// the displays on it, and the active one. A chat that never touched a
    /// device gets `None` and no binding, so phones do not list it either.
    fn resolve_chat_displays(
        &self,
        chat: &ChatPane,
        detected: Option<&DetectedDisplayAction>,
        used: bool,
        cx: &mut Context<Self>,
    ) -> Option<(Route, Vec<DisplayDescriptor>, DisplayDescriptor)> {
        let pane_id = &chat.target.pane_id;
        let watch_state =
            watch(pane_id, cx).map(|w| (w.open, w.route.clone(), w.target_id.clone()));
        if !used && detected.is_none() && watch_state.is_none() {
            live::unbind_pane(pane_id, cx);
            return None;
        }

        // Keep an open stream on one device even when discovery changes order
        // or the command that selected it scrolls out of the recent history.
        let effective_route = match watch_state.as_ref() {
            Some((true, route, _)) => route.clone(),
            _ => chat.target.route.clone(),
        };
        let rkey = discovery::route_key(&effective_route);
        let (available, _unsupported) = discovery::displays_for_route(&effective_route, cx);
        let probed = discovery::has_probed_route(&rkey, cx);

        let active = match watch_state {
            Some((true, _, target_id)) => {
                live::resolve_explicit_descriptor(&effective_route, &target_id, &available, probed)
            }
            Some((false, old_route, old_target)) => {
                if available.is_empty() {
                    if let Some(watch) = watch(pane_id, cx) {
                        watch.recorder.bind(None);
                    }
                    stream::unsubscribe(&viewer_id(pane_id), &old_route, &old_target, cx);
                    live::unbind_pane(pane_id, cx);
                    return None;
                }
                let picked = live::pick_default_display(&available, detected)?.clone();
                if old_route != effective_route || old_target != picked.id {
                    stream::unsubscribe(&viewer_id(pane_id), &old_route, &old_target, cx);
                    let released = watch_mut(pane_id, cx).and_then(|w| {
                        w.switch_target(effective_route.clone(), picked.id.clone(), false)
                    });
                    picture::release(released, cx);
                }
                picked
            }
            _ => {
                if available.is_empty() {
                    live::unbind_pane(pane_id, cx);
                    return None;
                }
                live::pick_default_display(&available, detected)?.clone()
            }
        };

        let remote_pane_id = self.display_remote_pane_id(pane_id);
        if active.online || !probed {
            live::note_pane_target(
                pane_id,
                remote_pane_id,
                effective_route.clone(),
                active.clone(),
                cx,
            );
        } else {
            live::unbind_pane(pane_id, cx);
        }
        if let Some(act) = detected {
            live::note_transcript_action(pane_id, &effective_route, &active.id, act, cx);
        }
        Some((effective_route, available, active))
    }

    /// Resolves this chat's button and moves an open viewer under the newest
    /// device call. Only Auto may open a viewer on its own. Runs from
    /// the header, outside the transcript list, so it may remeasure rows.
    fn sync_chat_display(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<(Route, Vec<DisplayDescriptor>, DisplayDescriptor)> {
        let pane_id = &chat.target.pane_id;
        let mode = self.config.chat.device_view;
        let transcript = chat.session.transcript();
        let detected = device_action(mode, transcript);
        let latest = detected.as_ref().map(|action| action.entry_seq);
        update_trigger(pane_id, mode, chat.session.synced(), latest, cx);
        if mode == DeviceView::Off && !watch(pane_id, cx).is_some_and(|w| w.open) {
            live::unbind_pane(pane_id, cx);
            return None;
        }
        let used = mode != DeviceView::Off && used_device(pane_id, &transcript.entries, cx);
        // A call made before discovery found its display stays pending.
        let resolved = self.resolve_chat_displays(chat, detected.as_ref(), used, cx)?;
        let (route, available, active) = &resolved;
        let ready = mode == DeviceView::Auto
            && detected
                .as_ref()
                .is_some_and(|action| auto_target_matches(action, active, available));
        let fresh = take_trigger(pane_id, ready, cx);
        let watches = cx.default_global::<ChatDisplayWatches>();
        if fresh && !watches.watches.contains_key(pane_id) {
            watches.watches.insert(
                pane_id.clone(),
                DisplayWatch::new(route.clone(), active.id.clone(), false),
            );
        }
        let Some(watch) = watches.watches.get_mut(pane_id) else {
            return Some(resolved);
        };
        let before = watch.open.then_some(watch.anchor).flatten();
        if fresh && !watch.dismissed {
            watch.open = true;
        }
        if let Some(seq) = latest
            && watch.open
            && watch.anchor.is_none_or(|anchor| anchor.0 < seq)
        {
            watch.anchor = Some(EntryId(seq));
        }
        let after = watch.open.then_some(watch.anchor).flatten();
        if before != after {
            self.remeasure_display_rows(pane_id, [before, after]);
        }
        Some(resolved)
    }

    /// Header pill shown when this chat used or opened a streamable display.
    pub(super) fn render_chat_display_control(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (route, available, active) = self.sync_chat_display(chat, cx)?;
        let pane_id = chat.target.pane_id.clone();
        let open = watch(&pane_id, cx).is_some_and(|watch| watch.open);
        let theme = &self.theme;
        let hues = super::Hues::of(theme);
        let dot_color = if active.online {
            hues.green
        } else if active.state == "unauthorized" {
            hues.yellow
        } else {
            theme.muted
        };
        let ink = if open {
            crate::menu::accent(theme)
        } else {
            rgb(theme.subtext())
        };
        let target_id = active.id.clone();
        let count_suffix = if available.len() > 1 {
            format!(" +{}", available.len() - 1)
        } else {
            String::new()
        };
        Some(
            div()
                .id(SharedString::from(format!("chat-display-{pane_id}")))
                .debug_selector(|| "chat-display-toggle".into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(7.))
                .h(px(22.))
                .rounded(px(corners::CONTROL))
                .when(open, |btn| btn.bg(rgb(theme.active)))
                .text_color(ink)
                .cursor_pointer()
                .hover(|btn| btn.bg(rgb(theme.active)))
                .child(div().size(px(6.)).rounded_full().bg(rgb(dot_color)))
                .child(
                    svg()
                        .path(target_icon(active.kind))
                        .size(px(12.))
                        .text_color(ink),
                )
                .child(format!("{}{count_suffix}", safe_text(&active.label, 22)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if watch(&pane_id, cx).is_some_and(|w| w.open) {
                        this.close_chat_display_panel(&pane_id, cx);
                    } else {
                        this.open_chat_display_panel(
                            &pane_id,
                            route.clone(),
                            target_id.clone(),
                            cx,
                        );
                    }
                }))
                .into_any_element(),
        )
    }

    /// The viewer in the conversation, under row `index` when it is the row
    /// the viewer belongs to.
    pub(super) fn render_chat_display_inline(
        &self,
        pane_id: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let chat = self.chats.pane(pane_id)?;
        let id = chat.session.transcript().entries.get(index)?.id;
        let anchor = watch(pane_id, cx).filter(|w| w.open)?.anchor;
        if anchor != Some(id) {
            return None;
        }
        let viewer = self.render_display_viewer(chat, cx)?;
        Some(self.chat_column(viewer).pt(px(6.)).into_any_element())
    }

    /// The viewer docked under the header, for a chat with no entry to draw
    /// it under, such as one opened by hand before anything was said.
    pub(super) fn render_chat_display_panel(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let anchor = watch(&chat.target.pane_id, cx).filter(|w| w.open)?.anchor;
        let entries = &chat.session.transcript().entries;
        if anchor.is_some_and(|id| entries.iter().rev().any(|entry| entry.id == id)) {
            return None;
        }
        let viewer = self.render_display_viewer(chat, cx)?;
        Some(
            div()
                .flex_none()
                .px(px(12.))
                .pt(px(8.))
                .child(viewer)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
