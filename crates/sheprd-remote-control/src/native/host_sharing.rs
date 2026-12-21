//! One selected paired device may review requests and watch an active
//! grant. No frames enter Home, disk, or the normal display inventory.
use crate::{
    control::{
        self, DeviceId,
        host_sharing::{Action, Answer, Ask, Frame, Poll, Session},
        machines::MAX_FRAME_JPEG_BASE64,
    },
    web::{Device, Shared},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

const LIVE: Duration = Duration::from_secs(7);
const WAIT: Duration = Duration::from_secs(1);
const ACTION_LIMIT: Duration = Duration::from_secs(4);

#[derive(Clone, Default, Eq, PartialEq, Serialize)]
struct Snapshot {
    epoch: Option<Uuid>,
    session: Option<Session>,
}

struct Waiting {
    ask: Ask,
    sent: bool,
    reply: oneshot::Sender<Answer>,
    started: Instant,
}

struct Link {
    seen: Instant,
    device: DeviceId,
    snapshot: Snapshot,
    waiting: Option<Waiting>,
}

impl Link {
    fn current(&self, device: &DeviceId) -> bool {
        self.seen.elapsed() < LIVE && self.device == *device
    }

    fn accepts(&self, action: &Action) -> bool {
        let session = self.snapshot.session.as_ref();
        match action {
            Action::Allow { id } | Action::Deny { id } => {
                session.is_some_and(|s| !s.active && s.id == *id)
            }
            Action::Frame { id, .. } => session.is_some_and(|s| s.active && s.id == *id),
            Action::Stop { epoch } => self.snapshot.epoch == Some(*epoch),
        }
    }
}

#[derive(Default)]
pub(crate) struct Mailbox {
    link: Mutex<Option<Link>>,
    ready: Condvar,
    changed: watch::Sender<()>,
}

impl Mailbox {
    pub(crate) fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }
    fn status(&self, device: &DeviceId) -> Snapshot {
        self.link
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|l| l.current(device))
            .map(|l| l.snapshot.clone())
            .unwrap_or_default()
    }

    pub(super) fn pending(&self, device: &DeviceId) -> Option<Uuid> {
        self.status(device)
            .session
            .filter(|s| !s.active)
            .map(|s| s.id)
    }

    fn submit(
        &self,
        device: &DeviceId,
        action: Action,
    ) -> Result<oneshot::Receiver<Answer>, StatusCode> {
        let mut guard = self.link.lock().unwrap_or_else(PoisonError::into_inner);
        let link = guard
            .as_mut()
            .filter(|l| l.current(device) && l.accepts(&action))
            .ok_or(StatusCode::CONFLICT)?;
        if let Some(old) = &link.waiting
            && !old.reply.is_closed()
            && old.started.elapsed() < ACTION_LIMIT
            && !matches!(action, Action::Stop { .. })
        {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let (reply, rx) = oneshot::channel();
        link.waiting = Some(Waiting {
            ask: Ask {
                ticket: Uuid::new_v4(),
                action,
            },
            sent: false,
            reply,
            started: Instant::now(),
        });
        self.ready.notify_one();
        Ok(rx)
    }

    // Only a private control socket client can publish a session. One
    // ticket is delivered once, even if a caller disconnects mid-action.
    fn exchange(&self, poll: Poll) -> Result<Option<Ask>, ()> {
        let mut slot = self.link.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(old) = slot.as_ref()
            && old.seen.elapsed() < LIVE
            && (old.device != poll.device || old.snapshot.epoch != Some(poll.epoch))
        {
            return Err(());
        }
        if slot.as_ref().is_some_and(|l| l.seen.elapsed() >= LIVE) {
            *slot = None;
        }
        let link = slot.get_or_insert_with(|| Link {
            device: poll.device,
            snapshot: Snapshot::default(),
            seen: Instant::now(),
            waiting: None,
        });
        link.seen = Instant::now();
        let next = Snapshot {
            epoch: Some(poll.epoch),
            session: poll.session,
        };
        let changed = link.snapshot != next || poll.ended;
        link.snapshot = next;
        if let Some(answer) = poll.answer
            && link
                .waiting
                .as_ref()
                .is_some_and(|w| w.sent && w.ask.ticket == answer.ticket)
            && let Some(w) = link.waiting.take()
        {
            let _ = w.reply.send(answer);
        }
        if poll.ended {
            *slot = None;
        }
        if changed {
            self.changed.send_replace(());
        }
        if poll.ended {
            return Ok(None);
        }
        let (mut slot, _) = self
            .ready
            .wait_timeout_while(slot, WAIT, |slot| {
                slot.as_ref()
                    .is_some_and(|l| l.waiting.as_ref().is_none_or(|w| w.sent))
            })
            .unwrap_or_else(PoisonError::into_inner);
        let link = slot
            .as_mut()
            .filter(|l| l.snapshot.epoch == Some(poll.epoch))
            .ok_or(())?;
        if link.waiting.as_ref().is_some_and(|w| {
            w.reply.is_closed()
                || w.started.elapsed() >= ACTION_LIMIT
                || !link.accepts(&w.ask.action)
        }) {
            link.waiting = None;
        }
        Ok(link.waiting.as_mut().filter(|w| !w.sent).map(|w| {
            w.sent = true;
            w.ask.clone()
        }))
    }
}

pub(crate) fn poll(state: &crate::web::State, poll: Poll) -> control::Response {
    let paired = state.auth().devices().get(&poll.device).is_some();
    if paired
        && !state.demo
        && poll.session.as_ref().is_none_or(|s| {
            !s.label.is_empty() && s.label.len() <= 256 && !s.label.chars().any(char::is_control)
        })
        && let Ok(ask) = state.host_sharing.exchange(poll)
    {
        return control::Response::HostSharing { ask };
    }
    control::Response::Error {
        code: control::ErrorCode::Other,
        message: "Phone sharing unavailable".into(),
    }
}

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route(
            "/api/v2/host-sharing",
            get(status).post(decide).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/api/v2/host-sharing/frame", get(frame))
}

async fn status(State(state): State<Shared>, Device(device): Device) -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(state.host_sharing.status(&device)),
    )
}

async fn invoke(state: &Shared, device: &DeviceId, action: Action) -> Result<Answer, StatusCode> {
    let rx = state.host_sharing.submit(device, action)?;
    let answer = tokio::time::timeout(ACTION_LIMIT, rx)
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(|_| StatusCode::CONFLICT)?;
    if !answer.ok || state.auth().devices().get(device).is_none() {
        return Err(StatusCode::CONFLICT);
    }
    Ok(answer)
}

async fn decide(
    State(state): State<Shared>,
    Device(device): Device,
    Json(action): Json<Action>,
) -> Result<impl IntoResponse, StatusCode> {
    if matches!(action, Action::Frame { .. }) {
        return Err(StatusCode::BAD_REQUEST);
    }
    invoke(&state, &device, action).await?;
    Ok(status(State(state), Device(device)).await)
}

#[derive(Deserialize)]
struct FrameQuery {
    id: Uuid,
    since: Option<String>,
}

fn valid_hash(hash: &str) -> bool {
    !hash.is_empty()
        && hash.len() <= 128
        && hash
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
}

async fn frame(
    State(state): State<Shared>,
    Device(device): Device,
    Query(q): Query<FrameQuery>,
) -> Result<Response, StatusCode> {
    if q.since.as_deref().is_some_and(|s| !valid_hash(s)) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let action = Action::Frame {
        id: q.id,
        since: q.since.clone(),
    };
    let answer = invoke(&state, &device, action).await?;
    let current = state.host_sharing.status(&device);
    if !current.session.is_some_and(|s| s.active && s.id == q.id) {
        return Err(StatusCode::CONFLICT);
    }
    image(
        answer.frame.ok_or(StatusCode::BAD_GATEWAY)?,
        q.since.as_deref(),
    )
}

fn image(frame: Frame, since: Option<&str>) -> Result<Response, StatusCode> {
    let Frame {
        width,
        height,
        hash,
        jpeg,
    } = frame;
    if !valid_hash(&hash) || width.min(height) == 0 || width.max(height) > 16384 {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let mut response = match jpeg {
        None if since == Some(&hash) => StatusCode::NOT_MODIFIED.into_response(),
        Some(data) if data.len() <= MAX_FRAME_JPEG_BASE64 => {
            let bytes = STANDARD.decode(data).map_err(|_| StatusCode::BAD_GATEWAY)?;
            if !bytes.ends_with(&[255, 217])
                || sheprd_chat_protocol::screen::validate_jpeg_dimensions(
                    &bytes,
                    (width.min(1024), height.min(1024)),
                )
                .is_none()
            {
                return Err(StatusCode::BAD_GATEWAY);
            }
            ([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response()
        }
        _ => return Err(StatusCode::BAD_GATEWAY),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    super::displays::attach_frame_headers(response.headers_mut(), &hash, width, height);
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_bounded_frames_or_conditional_replies_are_served() {
        let mut frame = Frame {
            width: 1280,
            height: 720,
            hash: "A+/=".into(),
            jpeg: None,
        };
        assert_eq!(
            image(frame.clone(), None).unwrap_err(),
            StatusCode::BAD_GATEWAY
        );
        assert_eq!(
            image(frame.clone(), Some("A+/=")).unwrap().status(),
            StatusCode::NOT_MODIFIED
        );
        frame.jpeg = Some("/9j/wAARCAFoAoADASIAAhEBAxEB/9k=".into());
        let response = image(frame.clone(), None).unwrap();
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        frame.width = 32;
        assert!(image(frame.clone(), None).is_err());
        frame.width = 1280;
        frame.jpeg = Some("invalid".into());
        assert!(image(frame.clone(), None).is_err());
        frame.hash = "bad\nheader".into();
        assert!(image(frame, Some("bad\nheader")).is_err());
    }
}
