//! Remote host display & Android device sessions in `Home`, and
//! `GET /api/v2/displays/{id}/frame`: conditional raw-JPEG frames with 200ms
//! caching, request coalescing, `304 Not Modified`, and JPEG SOF validation.

use super::model::Home;
use crate::{
    control::{
        changes::AskId,
        displays::{DisplayFrameAsk, DisplaySession, DisplaySessions},
        machines::{
            FrameAnswer, FrameFailure, MAX_FRAME_JPEG_BYTES, MAX_HASH_BYTES, normalize_quality,
            normalize_width,
        },
    },
    web::{Device, Shared},
};
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sheprd_chat_protocol::screen::validate_jpeg_dimensions;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::broadcast;

const MAX_WAITING: usize = 16;
const OPEN_FOR: Duration = Duration::from_secs(12);
const CACHE_TTL: Duration = Duration::from_millis(200);
const MAX_CACHED_FRAMES: usize = 16;
const FRAME_WAIT: Duration = Duration::from_secs(12);

/// One active remote display or Android device, as a phone lists it in `Home`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Display {
    pub(crate) id: String,
    pub(crate) target: String,
    pub(crate) kind: String,
    pub(crate) label: String,
    pub(crate) state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) panes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) action_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_action: Option<String>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

impl Display {
    fn of(s: &DisplaySession) -> Self {
        Self {
            id: s.id.clone(),
            target: s.target.clone(),
            kind: s.kind.clone(),
            label: s.label.clone(),
            state: s.state.clone(),
            host: s.host.clone(),
            host_id: s.host_id.clone(),
            model: s.model.clone(),
            panes: s.panes.clone(),
            action_seq: s.action_seq,
            last_action: s.last_action.clone(),
        }
    }
}

impl Home {
    /// Lists active remote host displays & Android devices for `boot`.
    pub(crate) fn list_displays(&mut self, sessions: &DisplaySessions, boot: &str) {
        if sessions.boot_id != boot {
            return;
        }
        self.simulators.clone_from(&sessions.simulators);
        self.displays = sessions.displays.iter().map(Display::of).collect();
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct CacheKey {
    session_id: String,
    width: u32,
    quality: u8,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct FlightKey {
    cache: CacheKey,
    since: Option<String>,
}

#[derive(Clone)]
struct CachedFrame {
    hash: String,
    width: u32,
    height: u32,
    jpeg: Arc<[u8]>,
    captured_at: Instant,
}

#[derive(Clone)]
enum ResolvedFrame {
    Image {
        hash: String,
        width: u32,
        height: u32,
        jpeg: Arc<[u8]>,
    },
    Unchanged {
        hash: String,
        width: u32,
        height: u32,
    },
    Failed(FrameFailure),
}

struct InFlight {
    id: AskId,
    cache: CacheKey,
    tx: broadcast::Sender<ResolvedFrame>,
}

#[derive(Default)]
pub(crate) struct Mailbox {
    arrived: Condvar,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    seen: Option<Instant>,
    queued: VecDeque<DisplayFrameAsk>,
    in_flight: HashMap<FlightKey, InFlight>,
    by_id: HashMap<AskId, FlightKey>,
    cache: HashMap<CacheKey, CachedFrame>,
}

enum RequestState {
    Immediate(ResolvedFrame),
    Wait(broadcast::Receiver<ResolvedFrame>),
}

impl Mailbox {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn seen(&self) {
        self.inner().seen = Some(Instant::now());
    }

    pub(crate) fn take(&self, wait: Duration) -> Vec<DisplayFrameAsk> {
        let mut inner = self.inner();
        inner.seen = Some(Instant::now());
        if inner.queued.is_empty() && !wait.is_zero() {
            let (guard, _) = self
                .arrived
                .wait_timeout(inner, wait)
                .unwrap_or_else(PoisonError::into_inner);
            inner = guard;
            inner.seen = Some(Instant::now());
        }
        inner.queued.drain(..).collect()
    }

    pub(crate) fn answer(&self, id: AskId, answer: FrameAnswer) {
        let mut inner = self.inner();
        inner.seen = Some(Instant::now());
        let Some(flight_key) = inner.by_id.remove(&id) else {
            return;
        };
        let Some(flight) = inner.in_flight.remove(&flight_key) else {
            return;
        };
        let resolved = match answer {
            FrameAnswer::Frame {
                hash,
                width,
                height,
                jpeg: Some(jpeg),
            } => match base64::engine::general_purpose::STANDARD.decode(&jpeg) {
                Ok(bytes)
                    if !bytes.is_empty()
                        && bytes.len() <= MAX_FRAME_JPEG_BYTES
                        && validate_jpeg_dimensions(&bytes, (width, height)).is_some() =>
                {
                    let arc = Arc::<[u8]>::from(bytes);
                    if inner.cache.len() >= MAX_CACHED_FRAMES
                        && !inner.cache.contains_key(&flight.cache)
                        && let Some(oldest) = inner
                            .cache
                            .iter()
                            .min_by_key(|(_, c)| c.captured_at)
                            .map(|(k, _)| k.clone())
                    {
                        inner.cache.remove(&oldest);
                    }
                    inner.cache.insert(
                        flight.cache,
                        CachedFrame {
                            hash: hash.clone(),
                            width,
                            height,
                            jpeg: arc.clone(),
                            captured_at: Instant::now(),
                        },
                    );
                    ResolvedFrame::Image {
                        hash,
                        width,
                        height,
                        jpeg: arc,
                    }
                }
                _ => ResolvedFrame::Failed(FrameFailure::Unavailable),
            },
            FrameAnswer::Frame {
                hash,
                width,
                height,
                jpeg: None,
            } => ResolvedFrame::Unchanged {
                hash,
                width,
                height,
            },
            FrameAnswer::Failed { failure } => ResolvedFrame::Failed(failure),
        };
        let _ = flight.tx.send(resolved);
    }

    fn request(
        &self,
        session_id: String,
        target: String,
        host: Option<String>,
        width: u32,
        quality: u8,
        since: Option<String>,
    ) -> Result<RequestState, FrameFailure> {
        let mut inner = self.inner();
        let now = Instant::now();
        let cache_key = CacheKey {
            session_id: session_id.clone(),
            width,
            quality,
        };
        if let Some(cached) = inner
            .cache
            .get(&cache_key)
            .filter(|c| now.saturating_duration_since(c.captured_at) <= CACHE_TTL)
        {
            if since.as_deref() == Some(cached.hash.as_str()) {
                return Ok(RequestState::Immediate(ResolvedFrame::Unchanged {
                    hash: cached.hash.clone(),
                    width: cached.width,
                    height: cached.height,
                }));
            }
            return Ok(RequestState::Immediate(ResolvedFrame::Image {
                hash: cached.hash.clone(),
                width: cached.width,
                height: cached.height,
                jpeg: cached.jpeg.clone(),
            }));
        }
        if !inner
            .seen
            .is_some_and(|seen| now.saturating_duration_since(seen) < OPEN_FOR)
        {
            return Err(FrameFailure::Unavailable);
        }
        let flight_key = FlightKey {
            cache: cache_key.clone(),
            since: since.clone(),
        };
        if let Some(existing) = inner.in_flight.get(&flight_key) {
            return Ok(RequestState::Wait(existing.tx.subscribe()));
        }
        if inner.in_flight.len() >= MAX_WAITING {
            return Err(FrameFailure::Unavailable);
        }
        inner.next = inner.next.wrapping_add(1);
        let id = AskId(inner.next);
        let (tx, rx) = broadcast::channel(1);
        inner.in_flight.insert(
            flight_key.clone(),
            InFlight {
                id,
                cache: cache_key,
                tx,
            },
        );
        inner.by_id.insert(id, flight_key);
        inner.queued.push_back(DisplayFrameAsk {
            id,
            session_id,
            target,
            host,
            width,
            quality,
            since,
        });
        self.arrived.notify_one();
        Ok(RequestState::Wait(rx))
    }

    fn prune_timed_out(&self, session_id: &str, width: u32, quality: u8, since: &Option<String>) {
        let mut inner = self.inner();
        let key = FlightKey {
            cache: CacheKey {
                session_id: session_id.to_owned(),
                width,
                quality,
            },
            since: since.clone(),
        };
        if let Some(flight) = inner.in_flight.get(&key)
            && flight.tx.receiver_count() == 0
        {
            let id = flight.id;
            inner.in_flight.remove(&key);
            inner.by_id.remove(&id);
            inner.queued.retain(|ask| ask.id != id);
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct FrameQuery {
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    quality: Option<u8>,
    #[serde(default)]
    since: Option<String>,
}

/// `GET /api/v2/displays/{id}/frame?width=640&quality=55&since=<hash>`:
/// returns raw JPEG (`200 OK`) or `304 Not Modified` (0 body bytes).
pub(crate) async fn frame(
    State(state): State<Shared>,
    Device(_): Device,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<FrameQuery>,
) -> Response {
    let boot = state.hub.layout().boot.clone();
    let resolved = {
        let sessions = state.displays.borrow();
        if sessions.boot_id != boot {
            None
        } else {
            sessions
                .find(&id)
                .map(|s| (s.target.clone(), s.host_id.clone()))
        }
    };
    let Some((target, host)) = resolved else {
        return error_response(StatusCode::NOT_FOUND, "that display is not active");
    };
    let width = normalize_width(query.width);
    let quality = normalize_quality(query.quality);
    let since = query
        .since
        .or_else(|| {
            headers
                .get(header::IF_NONE_MATCH)
                .and_then(|v| v.to_str().ok())
                .map(|raw| raw.trim().trim_matches('"').to_owned())
        })
        .filter(|h| !h.is_empty() && h.len() <= MAX_HASH_BYTES && !h.chars().any(char::is_control));

    let pending =
        match state
            .display_frames
            .request(id.clone(), target, host, width, quality, since.clone())
        {
            Ok(RequestState::Immediate(resolved)) => resolved,
            Ok(RequestState::Wait(mut rx)) => {
                match tokio::time::timeout(FRAME_WAIT, rx.recv()).await {
                    Ok(Ok(resolved)) => resolved,
                    _ => {
                        drop(rx);
                        state
                            .display_frames
                            .prune_timed_out(&id, width, quality, &since);
                        return error_response(
                            StatusCode::GATEWAY_TIMEOUT,
                            "timed out waiting for a display frame",
                        );
                    }
                }
            }
            Err(reason) => ResolvedFrame::Failed(reason),
        };

    match pending {
        ResolvedFrame::Image {
            hash,
            width,
            height,
            jpeg,
        } => {
            let mut resp = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "image/jpeg")
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::from(jpeg.to_vec()))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            attach_frame_headers(resp.headers_mut(), &hash, width, height);
            resp
        }
        ResolvedFrame::Unchanged {
            hash,
            width,
            height,
        } => {
            let mut resp = Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::empty())
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            attach_frame_headers(resp.headers_mut(), &hash, width, height);
            resp
        }
        ResolvedFrame::Failed(reason) => {
            let (status, msg) = match reason {
                FrameFailure::NotFound => (StatusCode::NOT_FOUND, "display not found"),
                FrameFailure::NotRunning => (StatusCode::CONFLICT, "display is not online"),
                FrameFailure::NotReady => (StatusCode::SERVICE_UNAVAILABLE, "display is not ready"),
                FrameFailure::Unsupported => (
                    StatusCode::NOT_IMPLEMENTED,
                    "display streaming is not supported on this host",
                ),
                FrameFailure::Unavailable => {
                    (StatusCode::SERVICE_UNAVAILABLE, "display frame unavailable")
                }
            };
            error_response(status, msg)
        }
    }
}

pub(super) fn attach_frame_headers(headers: &mut HeaderMap, hash: &str, width: u32, height: u32) {
    if let Ok(etag) = HeaderValue::from_str(&format!("\"{hash}\"")) {
        headers.insert(header::ETAG, etag);
    }
    if let Ok(w) = HeaderValue::from_str(&width.to_string()) {
        headers.insert("x-sheprd-screen-width", w);
    }
    if let Ok(h) = HeaderValue::from_str(&height.to_string()) {
        headers.insert("x-sheprd-screen-height", h);
    }
}

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

pub(crate) async fn device_live(
    State(state): State<Shared>,
    Device(device): Device,
    Path(target): Path<String>,
    Json(command): Json<crate::control::device_live::Command>,
) -> Result<Json<crate::control::device_live::Answer>, StatusCode> {
    use crate::control::device_live::{Action, Ask};
    if !command.valid() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let boot = state.hub.layout().boot.clone();
    {
        let displays = state.displays.borrow();
        if state.demo || displays.boot_id != boot {
            return Err(StatusCode::NOT_FOUND);
        }
        let session = displays
            .simulators
            .iter()
            .find(|s| s.id == target && s.pane == command.pane)
            .ok_or(StatusCode::NOT_FOUND)?;
        if !session.managed
            && (command.action.input() || matches!(command.action, Action::Claim {}))
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let name = state
        .auth()
        .devices()
        .get(&device)
        .ok_or(StatusCode::FORBIDDEN)?
        .name
        .clone();
    let mut pending = state
        .changes
        .ask_simulator(Ask {
            id: AskId(0),
            boot,
            target,
            device,
            name,
            command,
        })
        .map_err(|e| e.status())?;
    tokio::time::timeout(Duration::from_secs(6), pending.answer())
        .await
        .ok()
        .flatten()
        .map(Json)
        .ok_or(StatusCode::GATEWAY_TIMEOUT)
}
