//! Publishes active remote host displays & Android devices to
//! `sheprd-remote-control` and answers paired phones' on-demand frame asks.

use super::*;
use crate::display::live;
use sheprd_remote_control::control::{
    displays::{DisplayFrameAsk, DisplaySessions},
    machines::FrameFailure,
};
use std::collections::VecDeque;

const RETRY: Duration = Duration::from_secs(10);
const MAX_RUNNING: usize = 4;
const MAX_PENDING: usize = 32;

#[derive(Default)]
pub(super) struct DisplayFrames {
    polling: bool,
    retry_at: Option<Instant>,
    running: usize,
    pending: VecDeque<DisplayFrameAsk>,
    last_version: u64,
}

impl Supervisor {
    pub(super) fn refresh_displays(cx: &mut App) {
        let Some(supervisor) = cx.try_global::<Self>() else {
            return;
        };
        if !supervisor.config.enabled {
            return;
        }
        let Health::Running(status) = &supervisor.health else {
            return;
        };
        let boot_id = status.boot_id.clone();
        live::retain_existing_panes(cx);
        let update = live::remote_snapshot(boot_id, cx);
        if !update.valid() {
            return;
        }
        let version = live::registry_version(cx);
        let supervisor = cx.global_mut::<Self>();
        supervisor.display_frames.last_version = version;
        if supervisor.displays.as_deref() != Some(&update) {
            supervisor.displays = Some(Arc::new(update));
            supervisor.poke = true;
        }
    }

    pub(super) fn poll_display_frames(cx: &mut App) {
        Self::refresh_displays(cx);
        let executor = cx.background_executor().clone();
        let supervisor = cx.global_mut::<Self>();
        let phones = matches!(&supervisor.health, Health::Running(status) if status.connected > 0);
        let has_displays = supervisor
            .displays
            .as_deref()
            .is_some_and(|snapshot| !snapshot.displays.is_empty());
        let waiting = supervisor
            .display_frames
            .retry_at
            .is_some_and(|at| Instant::now() < at);
        if !phones
            || !has_displays
            || waiting
            || supervisor.display_frames.polling
            || !supervisor.display_frames.pending.is_empty()
            || supervisor.display_frames.running >= MAX_RUNNING
        {
            return;
        }
        let Some(address) = supervisor.address.clone() else {
            return;
        };
        supervisor.display_frames.polling = true;
        let send = supervisor.send;
        let task = executor.spawn(async move { send(&address, &Request::DisplayFrameAsks) });
        cx.spawn(async move |cx| {
            let answer = task.await;
            cx.update(|cx| Self::take_display_frame_asks(cx, answer));
        })
        .detach();
    }

    fn take_display_frame_asks(cx: &mut App, answer: Result<Response, control::Error>) {
        let supervisor = cx.global_mut::<Self>();
        supervisor.display_frames.polling = false;
        let Ok(Response::DisplayFrameAsks { asks }) = answer else {
            supervisor.display_frames.retry_at = Some(Instant::now() + RETRY);
            return;
        };
        supervisor.display_frames.retry_at = None;
        for ask in asks {
            if ask.valid() && supervisor.display_frames.pending.len() < MAX_PENDING {
                supervisor.display_frames.pending.push_back(ask);
            }
        }
        Self::drain_display_frame_asks(cx);
        Self::poll_display_frames(cx);
    }

    fn drain_display_frame_asks(cx: &mut App) {
        loop {
            let next = {
                let supervisor = cx.global_mut::<Self>();
                if supervisor.display_frames.running >= MAX_RUNNING {
                    None
                } else {
                    supervisor.display_frames.pending.pop_front()
                }
            };
            let Some(ask) = next else {
                break;
            };
            Self::answer_display_frame(cx, ask);
        }
    }

    fn answer_display_frame(cx: &mut App, ask: DisplayFrameAsk) {
        let supervisor = cx.global_mut::<Self>();
        let Some(address) = supervisor.address.clone() else {
            return;
        };
        let send = supervisor.send;
        supervisor.display_frames.running += 1;

        let route = match ask.host.as_deref() {
            None if crate::display::simulator::attached(&ask.target, cx) => None,
            None => Some(crate::chat::Route::Local),
            Some(key) => live::route_for_key(key, cx),
        };
        let capture = match route {
            Some(route) => live::capture(route, ask.target, ask.width, ask.quality, ask.since, cx),
            None => Task::ready(Err(FrameFailure::NotFound)),
        };
        let executor = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            let captured = capture.await;
            let answer = live::to_remote_answer(captured);
            let id = ask.id;
            executor
                .spawn(async move {
                    if let Err(error) = send(&address, &Request::DisplayFrameAnswer { id, answer })
                    {
                        tracing::debug!(%error, "The daemon did not take a display frame answer");
                    }
                })
                .await;
            cx.update(|cx| {
                let supervisor = cx.global_mut::<Self>();
                supervisor.display_frames.running =
                    supervisor.display_frames.running.saturating_sub(1);
                Self::drain_display_frame_asks(cx);
                Self::poll_display_frames(cx);
            });
        })
        .detach();
    }
}

pub(super) fn snapshot_if_unsent(
    current: &Option<Arc<DisplaySessions>>,
    sent: &Option<Arc<DisplaySessions>>,
) -> Option<Arc<DisplaySessions>> {
    current
        .clone()
        .filter(|snapshot| sent.as_ref() != Some(snapshot))
}

pub(super) fn send_snapshot(
    address: &Path,
    send: Send,
    status_ok: bool,
    displays: Option<Arc<DisplaySessions>>,
) -> Option<Arc<DisplaySessions>> {
    displays.filter(|snapshot| {
        status_ok
            && matches!(
                send(
                    address,
                    &Request::Displays {
                        snapshot: snapshot.as_ref().clone(),
                    },
                ),
                Ok(Response::Done)
            )
    })
}
