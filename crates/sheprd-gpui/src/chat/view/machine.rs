//! Live virtual machine viewer inside an ACP chat: a header pill when the chat
//! is using a Sheprd VM, and the machine's screen in the conversation, like a
//! screenshot, under the latest tool call. It opens when the agent acts on the
//! machine, unless the person closed it.
//!
//! Local machines push frames at up to 20 fps; borrowed ones and older guests
//! are polled. Nothing is captured while the viewer is closed, paused, or
//! scrolled off screen.

pub(super) mod ripple;
mod viewer;

use super::Hues;
use crate::{
    SheprdWindow,
    browser::{Location, Store},
    chat::chats::ChatPane,
    config::corners,
    machine::{
        live::{self, BoundMachine, Cadence, StreamMode},
        picture::{self, LivePicture},
        stream::{self, StreamSpec},
    },
    notifications::safe_text,
    teleport::Host,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{Entry, EntryId, EntryKind, ToolKind};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

/// Stop capturing if the chat pane has not painted for this long beyond the
/// loop's own poll interval.
const SHOWN_TIMEOUT: Duration = Duration::from_secs(2);

fn watch_visibility_timeout(last_delay: Duration) -> Duration {
    last_delay.saturating_add(SHOWN_TIMEOUT)
}
/// Lease TTL refreshed on each draw for the persistent guest push stream.
const STREAM_LEASE_TTL: Duration = Duration::from_secs(3);
/// How recently an agent action must have happened to auto-surface the viewer.
const AUTO_SURFACE_WINDOW: Duration = Duration::from_secs(6);

struct Watch {
    recorder: crate::display::recording::Recorder,
    polling: crate::display::recording::Feed,
    machine: String,
    remote: Option<(String, String)>,
    open: bool,
    /// The person closed it: only they open it again, whichever machine the
    /// agent turns to.
    dismissed: bool,
    tall: bool,
    /// The entry the viewer draws under; `None` in a chat with no entries.
    anchor: Option<EntryId>,
    cadence: Cadence,
    picture: LivePicture,
    frame_size: (u32, u32),
    hash: Option<String>,
    frame_bytes: usize,
    problem: Option<String>,
    drawn: Instant,
    running: bool,
    last_seen_action_seq: u64,
    last_pill_timer_seq: u64,
}

impl Watch {
    fn new(machine: String, remote: Option<(String, String)>) -> Self {
        Self {
            recorder: Default::default(),
            polling: Default::default(),
            machine,
            remote,
            open: false,
            dismissed: false,
            tall: false,
            anchor: None,
            cadence: Cadence::default(),
            picture: LivePicture::default(),
            frame_size: (0, 0),
            hash: None,
            frame_bytes: 0,
            problem: None,
            drawn: Instant::now(),
            running: false,
            last_seen_action_seq: 0,
            last_pill_timer_seq: 0,
        }
    }

    /// Returns the texture no longer drawn, for [`picture::release`].
    #[must_use = "pass it to `picture::release`, or its texture is never freed"]
    fn reset_target(
        &mut self,
        machine: String,
        remote: Option<(String, String)>,
    ) -> Option<Arc<RenderImage>> {
        let mut retired = None;
        if self.machine != machine || self.remote != remote {
            self.recorder.bind(None);
            self.polling = Default::default();
            self.machine = machine;
            self.remote = remote;
            retired = self.picture.clear();
            self.frame_size = (0, 0);
            self.hash = None;
            self.frame_bytes = 0;
            self.problem = None;
            self.cadence.unchanged_streak = 0;
            // Each machine counts its own actions.
            self.last_seen_action_seq = 0;
            self.last_pill_timer_seq = 0;
        }
        retired
    }
}

/// Active chat-embedded VM watchers, keyed by chat `pane_id`.
#[derive(Default)]
struct ChatMachineWatches(HashMap<String, Watch>);

impl Global for ChatMachineWatches {}

struct CaptureStep {
    recording: bool,
    name: String,
    remote: Option<(Host, String, String)>,
    remote_id: Option<String>,
    width: u32,
    quality: u8,
    since: Option<String>,
    tall: bool,
}

/// `pane_id`'s viewer, while it is open.
fn open_watch<'a>(pane_id: &str, cx: &'a App) -> Option<&'a Watch> {
    cx.try_global::<ChatMachineWatches>()?
        .0
        .get(pane_id)
        .filter(|watch| watch.open)
}

/// The entry a viewer goes under: the latest command, else the last entry.
fn latest_call(entries: &[Entry]) -> Option<EntryId> {
    let call = entries.iter().rev().find(|entry| {
        matches!(&entry.kind, EntryKind::Tool(tool)
            if matches!(tool.kind, ToolKind::Execute | ToolKind::Other))
    });
    call.or(entries.last()).map(|entry| entry.id)
}

fn viewer_id(pane_id: &str) -> String {
    format!("chat:{pane_id}")
}

fn stream_spec(mode: StreamMode, tall: bool) -> StreamSpec {
    match mode {
        StreamMode::Slow => StreamSpec::new(960, 72, 2),
        StreamMode::Live | StreamMode::Paused => {
            if tall {
                StreamSpec::new(2560, 88, 20)
            } else {
                StreamSpec::new(1600, 85, 20)
            }
        }
    }
}

impl SheprdWindow {
    pub(crate) fn machine_recorder(
        &self,
        pane_id: &str,
        cx: &App,
    ) -> Option<crate::display::recording::Recorder> {
        self.chats.pane(pane_id)?;
        cx.try_global::<ChatMachineWatches>()?
            .0
            .get(pane_id)
            .map(|w| w.recorder.clone())
    }

    fn chat_bound_machine(&self, chat: &ChatPane, cx: &App) -> Option<BoundMachine> {
        let workspace_id = self.browser_key().map(|(_, workspace)| workspace);
        live::for_chat(
            &chat.target.pane_id,
            workspace_id.as_deref(),
            chat.session.transcript(),
            cx,
        )
    }

    fn resolve_remote_host(&self, endpoint: &str) -> Option<(Host, String, String)> {
        let known = self.endpoints.iter().find(|item| item.id == endpoint)?;
        let host = Host::new(&known.connection.target).ok()?;
        Some((host, known.id.clone(), known.label.clone()))
    }

    /// Header pill shown when this chat is using a Sheprd VM. Clicking toggles
    /// the inline live VM session viewer.
    pub(super) fn render_chat_machine_control(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bound = self.chat_bound_machine(chat, cx)?;
        self.sync_chat_machine(chat, &bound, cx);
        let pane_id = chat.target.pane_id.clone();
        let open = open_watch(&pane_id, cx).is_some();
        let theme = &self.theme;
        let hues = Hues::of(theme);
        let dot_color = match bound.state.as_str() {
            "running" => hues.green,
            "starting" => hues.yellow,
            _ => theme.muted,
        };
        let ink = if open {
            crate::menu::accent(theme)
        } else {
            rgb(theme.subtext())
        };
        let machine_name = bound.name.clone();
        let remote = bound.remote.clone();
        Some(
            div()
                .id(SharedString::from(format!("chat-vm-{pane_id}")))
                .debug_selector(|| "chat-vm-toggle".into())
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
                        .path("icons/computer.svg")
                        .size(px(12.))
                        .text_color(ink),
                )
                .child(safe_text(&bound.name, 24))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_chat_machine_panel(
                        &pane_id,
                        machine_name.clone(),
                        remote.clone(),
                        cx,
                    );
                }))
                .into_any_element(),
        )
    }

    /// Points an existing viewer at the machine the chat shows, opens it when
    /// the agent acts on that machine, and moves it under the latest tool
    /// call. Runs from the header, outside the transcript list, so it may
    /// remeasure rows.
    fn sync_chat_machine(&self, chat: &ChatPane, bound: &BoundMachine, cx: &mut Context<Self>) {
        let pane_id = &chat.target.pane_id;
        let host_id = bound.remote.as_ref().map(|(id, _)| id.as_str());
        let action = live::last_action(&bound.name, host_id, cx)
            .filter(|action| bound.state == "running" && action.at.elapsed() < AUTO_SURFACE_WINDOW);
        let entries = &chat.session.transcript().entries;
        let watches = cx.default_global::<ChatMachineWatches>();
        if action.is_some() && !watches.0.contains_key(pane_id) {
            watches.0.insert(
                pane_id.clone(),
                Watch::new(bound.name.clone(), bound.remote.clone()),
            );
        }
        let Some(watch) = watches.0.get_mut(pane_id) else {
            return;
        };
        let left = (watch.machine != bound.name || watch.remote != bound.remote)
            .then(|| watch.machine.clone());
        let retired = watch.reset_target(bound.name.clone(), bound.remote.clone());
        let before = watch.open.then_some(watch.anchor).flatten();
        let acted = action.is_some_and(|action| {
            let new = action.seq > watch.last_seen_action_seq;
            watch.last_seen_action_seq = watch.last_seen_action_seq.max(action.seq);
            new
        });
        if acted && !watch.open && !watch.dismissed {
            watch.open = true;
            watch.anchor = latest_call(entries);
            watch.drawn = Instant::now();
        }
        if watch.open {
            let placed = watch
                .anchor
                .is_some_and(|id| entries.iter().rev().any(|entry| entry.id == id));
            if !placed {
                watch.anchor = entries.last().map(|entry| entry.id);
            } else if acted {
                // Down with newer calls, never back up.
                watch.anchor = watch.anchor.max(latest_call(entries));
            }
        }
        let after = watch.open.then_some(watch.anchor).flatten();
        picture::release(retired, cx);
        if let Some(machine) = left {
            stream::unsubscribe(&viewer_id(pane_id), &machine, cx);
        }
        if before != after {
            for id in [before, after].into_iter().flatten() {
                chat.remeasure(id);
            }
        }
    }

    /// The viewer in the conversation, under row `index` when it belongs there.
    pub(super) fn render_chat_machine_inline(
        &self,
        pane_id: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let anchor = open_watch(pane_id, cx)?.anchor?;
        let chat = self.chats.pane(pane_id)?;
        if chat.session.transcript().entries.get(index)?.id != anchor {
            return None;
        }
        let viewer = self.render_machine_viewer(chat, cx)?;
        Some(self.chat_column(viewer).pt(px(6.)).into_any_element())
    }

    /// The viewer opened by hand in a chat where nothing was said yet, so
    /// there is no row to draw it under.
    pub(super) fn render_chat_machine_unplaced(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !chat.session.transcript().entries.is_empty() {
            return None;
        }
        let viewer = self.render_machine_viewer(chat, cx)?;
        Some(self.chat_column(viewer).pt(px(8.)).into_any_element())
    }

    fn resume_chat_machine_watch(
        &mut self,
        pane_id: &str,
        name: String,
        remote: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let should_start = {
            let watches = cx.default_global::<ChatMachineWatches>();
            let Some(watch) = watches.0.get_mut(pane_id) else {
                return;
            };
            let retired = watch.reset_target(name, remote);
            watch.drawn = Instant::now();
            let should_start = watch.open
                && watch.cadence.mode != StreamMode::Paused
                && !std::mem::replace(&mut watch.running, true);
            picture::release(retired, cx);
            should_start
        };
        if should_start {
            self.run_chat_machine_watch(pane_id.to_owned(), cx);
        }
    }

    fn toggle_chat_machine_panel(
        &mut self,
        pane_id: &str,
        name: String,
        remote: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.remeasure_machine_row(pane_id, cx);
        let (should_start, unsub_name, retired) = {
            let watches = cx.default_global::<ChatMachineWatches>();
            let watch = watches
                .0
                .entry(pane_id.to_owned())
                .or_insert_with(|| Watch::new(name.clone(), remote.clone()));
            let retired = watch.reset_target(name, remote.clone());
            watch.open = !watch.open;
            watch.dismissed = !watch.open;
            watch.drawn = Instant::now();
            if watch.open {
                // Opened by hand, it goes at the end, where the person reads.
                watch.anchor = None;
                watch.cadence.unchanged_streak = 0;
                if watch.cadence.mode == StreamMode::Paused {
                    watch.cadence.set_mode(watch.cadence.resume_mode);
                }
                let start_poll = remote.is_some() && !std::mem::replace(&mut watch.running, true);
                (start_poll, None, retired)
            } else {
                watch.recorder.bind(None);
                (false, Some(watch.machine.clone()), retired)
            }
        };
        picture::release(retired, cx);
        if let Some(machine) = unsub_name {
            stream::unsubscribe(&viewer_id(pane_id), &machine, cx);
        }
        if should_start {
            self.run_chat_machine_watch(pane_id.to_owned(), cx);
        }
        cx.notify();
    }

    /// Measures the row holding `pane_id`'s open viewer again.
    fn remeasure_machine_row(&self, pane_id: &str, cx: &App) {
        if let Some(anchor) = open_watch(pane_id, cx).and_then(|watch| watch.anchor)
            && let Some(chat) = self.chats.pane(pane_id)
        {
            chat.remeasure(anchor);
        }
    }

    fn close_chat_machine_panel(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        self.remeasure_machine_row(pane_id, cx);
        let machine = {
            let watches = cx.default_global::<ChatMachineWatches>();
            watches.0.get_mut(pane_id).map(|watch| {
                watch.recorder.bind(None);
                watch.open = false;
                watch.dismissed = true;
                watch.machine.clone()
            })
        };
        if let Some(machine) = machine {
            stream::unsubscribe(&viewer_id(pane_id), &machine, cx);
        }
        cx.notify();
    }

    fn toggle_chat_machine_speed(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let should_start = {
            let watches = cx.default_global::<ChatMachineWatches>();
            let Some(watch) = watches.0.get_mut(pane_id) else {
                return;
            };
            let next = watch.cadence.mode.toggle_speed();
            watch.cadence.set_mode(next);
            watch.drawn = Instant::now();
            watch.open && watch.remote.is_some() && !std::mem::replace(&mut watch.running, true)
        };
        if should_start {
            self.run_chat_machine_watch(pane_id.to_owned(), cx);
        }
        cx.notify();
    }

    fn toggle_chat_machine_pause(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let (should_start, unsub_name) = {
            let watches = cx.default_global::<ChatMachineWatches>();
            let Some(watch) = watches.0.get_mut(pane_id) else {
                return;
            };
            let next = watch.cadence.mode.toggle_pause(watch.cadence.resume_mode);
            watch.cadence.set_mode(next);
            watch.drawn = Instant::now();
            if next == StreamMode::Paused {
                watch.recorder.bind(None);
                (false, Some(watch.machine.clone()))
            } else {
                let start_poll = watch.open
                    && watch.remote.is_some()
                    && !std::mem::replace(&mut watch.running, true);
                (start_poll, None)
            }
        };
        if let Some(machine) = unsub_name {
            stream::unsubscribe(&viewer_id(pane_id), &machine, cx);
        }
        if should_start {
            self.run_chat_machine_watch(pane_id.to_owned(), cx);
        }
        cx.notify();
    }

    fn open_chat_bound_machine(
        &mut self,
        name: &str,
        remote: Option<&(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(parsed) = crate::machine::Name::try_from(name.to_owned()) else {
            return;
        };
        if let Some((endpoint, _)) = remote {
            let Some((scope, workspace)) = self.browser_key() else {
                return;
            };
            if let Some(id) = Store::update(cx, |store| {
                store.open_location(
                    scope,
                    &workspace,
                    Location::RemoteMachine {
                        endpoint: endpoint.clone(),
                        name: parsed,
                    },
                )
            }) {
                self.show_browser_tab(id, window, cx);
                cx.notify();
            }
            return;
        }
        #[cfg(target_os = "macos")]
        self.open_machine(parsed, window, cx);
        #[cfg(not(target_os = "macos"))]
        let _ = (parsed, window, cx);
    }

    /// Adaptive polling fallback loop for borrowed remote VMs or older guest
    /// agents that do not support `op: "stream"`.
    fn run_chat_machine_watch(&mut self, pane_id: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut last_delay = Duration::ZERO;
            loop {
                let visibility_timeout = watch_visibility_timeout(last_delay);
                let step = this.update(cx, |view, cx| {
                    let watches = cx.default_global::<ChatMachineWatches>();
                    let watch = watches.0.get_mut(&pane_id)?;
                    if !watch.open
                        || watch.cadence.mode == StreamMode::Paused
                        || watch.drawn.elapsed() > visibility_timeout
                    {
                        watch.running = false;
                        return None;
                    }
                    let recording = watch.recorder.active();
                    let (width, quality) = if recording {
                        (1920, 85)
                    } else {
                        watch.cadence.params(watch.tall)
                    };
                    let name = watch.machine.clone();
                    let since = if recording && watch.polling.needs_upgrade() {
                        None
                    } else {
                        watch.hash.clone()
                    };
                    let tall = watch.tall;
                    let remote_id = watch.remote.as_ref().map(|(id, _)| id.clone());
                    let remote = watch
                        .remote
                        .as_ref()
                        .and_then(|(endpoint, _)| view.resolve_remote_host(endpoint));
                    Some(CaptureStep {
                        recording,
                        name,
                        remote,
                        remote_id,
                        width,
                        quality,
                        since,
                        tall,
                    })
                });
                let Ok(Some(CaptureStep {
                    recording,
                    name,
                    remote,
                    remote_id,
                    width,
                    quality,
                    since,
                    tall,
                })) = step
                else {
                    break;
                };

                let started = Instant::now();
                let capture_task =
                    cx.update(|cx| live::capture(name.clone(), remote, width, quality, since, cx));
                // Decoded before it is shown, so the last frame stays until then.
                let result = match capture_task.await {
                    Ok(captured) => cx.background_spawn(async move { captured.decode() }).await,
                    Err(failure) => Err(failure),
                };
                let took = started.elapsed();

                let delay = this.update(cx, |_, cx| {
                    let seq = live::activity_seq(&name, remote_id.as_deref(), cx);
                    let watches = cx.default_global::<ChatMachineWatches>();
                    let watch = watches.0.get_mut(&pane_id)?;
                    if watch.machine != name
                        || watch.remote.as_ref().map(|(id, _)| id.as_str()) != remote_id.as_deref()
                    {
                        let next = if watch.open && watch.cadence.mode != StreamMode::Paused {
                            Some(Duration::ZERO)
                        } else {
                            watch.running = false;
                            None
                        };
                        cx.notify();
                        return next;
                    }
                    let mut retired = None;
                    let changed = match result {
                        Ok((captured, decoded)) => {
                            watch.problem = None;
                            watch.hash = Some(captured.hash);
                            watch.frame_size = (captured.width, captured.height);
                            if let Some(bytes) = captured.jpeg {
                                watch.frame_bytes = bytes.len();
                                watch.polling.polled(bytes, watch.frame_size, recording);
                            }
                            let changed = decoded.is_some();
                            retired = decoded.and_then(|frame| watch.picture.show(frame));
                            changed
                        }
                        Err(failure) => {
                            watch.recorder.bind(None);
                            watch.problem = Some(failure.to_string());
                            false
                        }
                    };
                    let delay = watch.cadence.on_frame(changed, took, seq, tall);
                    let next = if watch.open && watch.cadence.mode != StreamMode::Paused {
                        Some(delay)
                    } else {
                        watch.running = false;
                        None
                    };
                    picture::release(retired, cx);
                    cx.notify();
                    next
                });

                let Ok(Some(delay)) = delay else {
                    break;
                };
                last_delay = delay;
                cx.background_executor().timer(delay).await;
            }
        })
        .detach();
    }
}

/// The machine `pane_id`'s open viewer shows.
#[cfg(test)]
pub(crate) fn shown_for_test(pane_id: &str, cx: &App) -> Option<String> {
    open_watch(pane_id, cx).map(|watch| watch.machine.clone())
}

#[cfg(feature = "integration-test")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn seed_preview(
    pane_id: &str,
    name: String,
    remote: Option<(String, String)>,
    tall: bool,
    png_bytes: Vec<u8>,
    frame_size: (u32, u32),
    frame_bytes: usize,
    cx: &mut App,
) {
    let watches = cx.default_global::<ChatMachineWatches>();
    let mut watch = Watch::new(name, remote);
    watch.open = true;
    watch.tall = tall;
    watch.running = true;
    if let Ok(frame) = picture::decode(&png_bytes, image::ImageFormat::Png) {
        let _ = watch.picture.show(frame);
    }
    watch.frame_size = frame_size;
    watch.frame_bytes = frame_bytes;
    watch.drawn = Instant::now();
    watches.0.insert(pane_id.to_owned(), watch);
}

#[cfg(test)]
mod tests;
