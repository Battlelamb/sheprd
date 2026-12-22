//! Authenticated loopback-only Streamable HTTP MCP endpoint for
//! `sheprd-machine-broker`.
//!
//! Allows MCP clients that speak Streamable HTTP to drive VMs through the
//! shared broker without `Sheprd.app`, guarded by:
//! - Loopback-only binding (`127.0.0.1` / `[::1]`): bearer tokens never travel
//!   over a network in cleartext (use SSH or Sheprd relay tunneling for remote
//!   agents).
//! - Constant-time SHA-256 `Authorization: Bearer <token>` authentication.
//! - Strict loopback `Host` and `Origin` validation to block browser CSRF and
//!   DNS rebinding.
//! - Total per-request wall-clock deadline across headers and body before
//!   authentication, preventing slow-client slot exhaustion.
//! - Periodic background pruning of idle or revoked sessions so token
//!   revocation releases VM leases without waiting for another client request.

mod connection;
mod credentials;
pub mod host;
#[cfg(target_os = "macos")]
pub mod identity;
mod watch;

use super::{BrokerMcpHandler, InProcessTransport, server_info};
use crate::{Error, Result, auth::TokenStore, backend::Backend, engine::BrokerEngine};
use connection::Connection;
use credentials::Credentials;
use serde_json::{Value, json};
use sheprd_machine_broker_client::protocol::OwnerContext;
use sheprd_mcp::Dispatcher;
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Headers naming where a client works, in lower case as requests are parsed.
const PROJECT_HEADER: &str = "x-sheprd-project";
const WORKTREE_HEADER: &str = "x-sheprd-worktree";
const MAX_HTTP_CONNECTIONS: usize = 32;
const MAX_HTTP_SESSIONS: usize = 16;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = sheprd_mcp::MAX_MESSAGE;
const DEFAULT_REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const DEFAULT_REAP_INTERVAL: Duration = Duration::from_secs(1);

/// Configuration for [`serve_http`].
#[derive(Clone, Debug)]
pub struct HttpMcpConfig {
    /// Loopback bind address (`127.0.0.1:<port>` or `[::1]:<port>`).
    pub bind: SocketAddr,
    /// Total wall-clock budget allowed to read request headers and body.
    pub request_deadline: Duration,
    /// How frequently revoked and idle sessions are pruned in the background.
    pub reap_interval: Duration,
}

impl HttpMcpConfig {
    /// Loopback configuration on `127.0.0.1:<port>`.
    pub fn loopback(port: u16) -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], port)),
            request_deadline: DEFAULT_REQUEST_DEADLINE,
            reap_interval: DEFAULT_REAP_INTERVAL,
        }
    }
}

struct ActiveSession<B: Backend> {
    token_id: String,
    last_used: Instant,
    viewer: Arc<Mutex<()>>,
    dispatcher: Dispatcher,
    handler: Endpoint<B>,
}

enum Endpoint<B: Backend> {
    Vm(BrokerMcpHandler<InProcessTransport<B>>),
    Host(host::Session),
}

impl<B: Backend> Endpoint<B> {
    fn release_all_leases(&mut self) {
        match self {
            Self::Vm(handler) => handler.release_all_leases(),
            Self::Host(handler) => handler.release(),
        }
    }
}

struct SessionTable<B: Backend> {
    host: Option<Arc<host::Bridge>>,
    sessions: Mutex<HashMap<String, Arc<Mutex<ActiveSession<B>>>>>,
}

impl<B: Backend> Default for SessionTable<B> {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            host: None,
        }
    }
}

impl<B: Backend> SessionTable<B> {
    fn prune(&self, tokens: &Credentials, now: Instant) {
        let candidates: Vec<(String, Arc<Mutex<ActiveSession<B>>>)> = {
            let map = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.iter()
                .map(|(id, session)| (id.clone(), Arc::clone(session)))
                .collect()
        };
        let mut expired = Vec::new();
        for (id, entry) in candidates {
            if let Ok(session) = entry.try_lock() {
                let stale =
                    now.saturating_duration_since(session.last_used) >= SESSION_IDLE_TIMEOUT;
                let active = tokens.is_active(&session.token_id).unwrap_or(false);
                if stale || !active {
                    expired.push(id);
                }
            }
        }
        if expired.is_empty() {
            return;
        }
        let dropped: Vec<Arc<Mutex<ActiveSession<B>>>> = {
            let mut map = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            expired
                .into_iter()
                .filter_map(|id| map.remove(&id))
                .collect()
        };
        for entry in dropped {
            if let Ok(mut session) = entry.try_lock() {
                session.handler.release_all_leases();
            }
        }
    }

    /// Removes all sessions immediately without blocking on any session
    /// currently running a long tool call (`vm_exec` / `vm_wait`). Idle
    /// sessions release their leases right away; busy sessions release theirs
    /// automatically when their in-flight request completes.
    fn disconnect_all(&self) -> usize {
        let dropped: Vec<Arc<Mutex<ActiveSession<B>>>> = {
            let mut map = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.drain().map(|(_, session)| session).collect()
        };
        let count = dropped.len();
        for entry in dropped {
            if let Ok(mut session) = entry.try_lock() {
                session.handler.release_all_leases();
            }
        }
        count
    }

    fn contains(&self, id: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(id)
    }

    fn active_count(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

/// Handle to a running Streamable HTTP MCP server.
pub struct HttpMcpHandle<B: Backend> {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    sessions: Arc<SessionTable<B>>,
    accept_thread: Option<JoinHandle<()>>,
    reaper_thread: Option<JoinHandle<()>>,
}

impl<B: Backend> HttpMcpHandle<B> {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn url(&self) -> String {
        format!("http://{}/mcp", self.addr)
    }

    pub fn active_sessions(&self) -> usize {
        self.sessions.active_count()
    }

    /// Immediately detaches all active HTTP MCP sessions and releases idle
    /// sessions' leases without waiting for in-flight tool calls.
    pub fn disconnect_all(&self) -> usize {
        self.sessions.disconnect_all()
    }

    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.reaper_thread.take() {
            let _ = handle.join();
        }
        self.sessions.disconnect_all();
    }
}

impl<B: Backend> Drop for HttpMcpHandle<B> {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Starts the authenticated loopback-only Streamable HTTP MCP server.
pub fn serve_http<B: Backend + 'static>(
    config: HttpMcpConfig,
    engine: Arc<BrokerEngine<B>>,
    tokens: Arc<TokenStore>,
) -> Result<HttpMcpHandle<B>> {
    serve_endpoint(config, engine, Arc::new(Credentials::single(tokens)), None)
}

fn serve_endpoint<B: Backend + 'static>(
    config: HttpMcpConfig,
    engine: Arc<BrokerEngine<B>>,
    tokens: Arc<Credentials>,
    host: Option<Arc<host::Bridge>>,
) -> Result<HttpMcpHandle<B>> {
    if !config.bind.ip().is_loopback() {
        return Err(Error::InvalidRequest(format!(
            "refusing non-loopback HTTP MCP bind {}; bind a loopback address and tunnel remote clients over SSH or a relay so bearer tokens are never sent in cleartext",
            config.bind
        )));
    }
    let listener = TcpListener::bind(config.bind)?;
    let addr = listener.local_addr()?;
    let request_deadline = config.request_deadline.max(Duration::from_millis(100));
    let reap_interval = config.reap_interval.max(Duration::from_millis(50));
    let shutdown = Arc::new(AtomicBool::new(false));
    let sessions = Arc::new(SessionTable {
        host,
        ..SessionTable::default()
    });

    let reaper_shutdown = Arc::clone(&shutdown);
    let reaper_sessions = Arc::clone(&sessions);
    let reaper_tokens = Arc::clone(&tokens);
    let reaper_thread = thread::Builder::new()
        .name("machine-broker-mcp-reaper".into())
        .spawn(move || {
            while !reaper_shutdown.load(Ordering::SeqCst) {
                let slice = reap_interval.min(Duration::from_millis(200));
                let mut waited = Duration::ZERO;
                while waited < reap_interval && !reaper_shutdown.load(Ordering::SeqCst) {
                    thread::sleep(slice);
                    waited += slice;
                }
                if reaper_shutdown.load(Ordering::SeqCst) {
                    break;
                }
                reaper_sessions.prune(&reaper_tokens, Instant::now());
            }
        })?;

    let accept_shutdown = Arc::clone(&shutdown);
    let accept_sessions = Arc::clone(&sessions);
    let accept_thread = thread::Builder::new()
        .name("machine-broker-mcp-http".into())
        .spawn(move || {
            let open = Arc::new(AtomicUsize::new(0));
            loop {
                let (stream, _) = match listener.accept() {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        if accept_shutdown.load(Ordering::SeqCst) {
                            break;
                        }
                        tracing::debug!(%error, "HTTP MCP accept failed");
                        continue;
                    }
                };
                if accept_shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let prev = open.fetch_add(1, Ordering::AcqRel);
                if prev >= MAX_HTTP_CONNECTIONS {
                    open.fetch_sub(1, Ordering::AcqRel);
                    if accept_sessions.host.is_some() {
                        continue;
                    }
                    let mut stream = stream;
                    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
                    let _ = write_json_response(
                        &mut stream,
                        503,
                        "Service Unavailable",
                        None,
                        &json!({ "error": "too many concurrent HTTP MCP connections" }),
                    );
                    continue;
                }
                let conn_engine = Arc::clone(&engine);
                let conn_tokens = Arc::clone(&tokens);
                let conn_sessions = Arc::clone(&accept_sessions);
                let conn_open = Arc::clone(&open);
                let spawned = thread::Builder::new()
                    .name("machine-broker-mcp-http-conn".into())
                    .spawn(move || {
                        handle_connection(
                            stream,
                            &conn_engine,
                            &conn_tokens,
                            &conn_sessions,
                            request_deadline,
                        );
                        conn_open.fetch_sub(1, Ordering::AcqRel);
                    });
                if spawned.is_err() {
                    open.fetch_sub(1, Ordering::AcqRel);
                }
            }
        })?;

    Ok(HttpMcpHandle {
        addr,
        shutdown,
        sessions,
        accept_thread: Some(accept_thread),
        reaper_thread: Some(reaper_thread),
    })
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn handle_connection<B: Backend + 'static>(
    stream: TcpStream,
    engine: &Arc<BrokerEngine<B>>,
    tokens: &Arc<Credentials>,
    sessions: &Arc<SessionTable<B>>,
    request_deadline: Duration,
) {
    let Ok(mut stream) = Connection::new(stream, sessions.host.as_deref(), request_deadline) else {
        return;
    };
    let request = match read_http_request(&mut stream) {
        Ok(request) => request,
        Err((status, reason, message)) => {
            let _ = write_json_response(
                &mut stream,
                status,
                reason,
                None,
                &json!({ "error": message }),
            );
            return;
        }
    };

    if let Some(host) = request.headers.get("host")
        && !is_loopback_host(host)
    {
        let _ = write_json_response(
            &mut stream,
            403,
            "Forbidden",
            None,
            &json!({ "error": "non-loopback Host header rejected" }),
        );
        return;
    }

    if let Some(origin) = request.headers.get("origin")
        && !is_loopback_origin(origin)
    {
        let _ = write_json_response(
            &mut stream,
            403,
            "Forbidden",
            None,
            &json!({ "error": "non-loopback Origin header rejected" }),
        );
        return;
    }

    let path = request
        .path
        .split('?')
        .next()
        .unwrap_or(request.path.as_str());
    match (request.method.as_str(), path) {
        ("GET", "/health") => {
            let _ = write_json_response(
                &mut stream,
                200,
                "OK",
                None,
                &json!({ "ok": true, "host_control": if sessions.host.is_some(){"requires_grant"}else{"impossible"} }),
            );
        }
        ("GET", "/mcp/watch") if sessions.host.is_none() => {
            let Some(viewer) = stream.viewer() else {
                return;
            };
            let _ = watch::serve(viewer, &request, engine, tokens, sessions);
        }
        ("POST", "/mcp") => {
            handle_mcp_post(&mut stream, &request, engine, tokens, sessions);
        }
        ("DELETE", "/mcp") => {
            handle_mcp_delete(&mut stream, &request, tokens, sessions);
        }
        (_, "/mcp") => {
            let _ = write_json_response(
                &mut stream,
                405,
                "Method Not Allowed",
                None,
                &json!({ "error": "use POST or DELETE on /mcp" }),
            );
        }
        _ => {
            let _ = write_json_response(
                &mut stream,
                404,
                "Not Found",
                None,
                &json!({ "error": "not found" }),
            );
        }
    }
}

/// Where an HTTP client says it works, from the headers of its first request.
fn header_context(
    headers: &HashMap<String, String>,
) -> sheprd_machine_broker_client::Result<Option<OwnerContext>> {
    let header = |name| headers.get(name).filter(|value| !value.is_empty()).cloned();
    header(PROJECT_HEADER)
        .map(|project| OwnerContext::new(project, header(WORKTREE_HEADER)))
        .transpose()
}

fn handle_mcp_post<B: Backend + 'static>(
    stream: &mut impl Write,
    request: &ParsedHttpRequest,
    engine: &Arc<BrokerEngine<B>>,
    tokens: &Arc<Credentials>,
    sessions: &Arc<SessionTable<B>>,
) {
    let Some(token) = authenticate(request, tokens) else {
        let _ = write_unauthorized(stream);
        return;
    };
    let now = Instant::now();
    sessions.prune(tokens, now);

    let session_header = request
        .headers
        .get("mcp-session-id")
        .map(String::as_str)
        .filter(|value| !value.is_empty());

    let (session_id, session_arc, created_new) = if let Some(id) = session_header {
        let entry = {
            let map = sessions
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.get(id).cloned()
        };
        let Some(entry) = entry else {
            let _ = write_json_response(
                stream,
                404,
                "Not Found",
                None,
                &json!({ "error": "unknown or expired Mcp-Session-Id" }),
            );
            return;
        };
        (id.to_owned(), entry, false)
    } else {
        if !is_initialize_request(&request.body) {
            let _ = write_json_response(
                stream,
                400,
                "Bad Request",
                None,
                &json!({ "error": "Mcp-Session-Id header required after initialize" }),
            );
            return;
        }
        let owner = match token.to_owner() {
            Ok(owner) => owner,
            Err(error) => {
                let _ = write_json_response(
                    stream,
                    500,
                    "Internal Server Error",
                    None,
                    &json!({ "error": error.to_string() }),
                );
                return;
            }
        };
        let context = match header_context(&request.headers) {
            Ok(context) => context,
            Err(error) => {
                let _ = write_json_response(
                    stream,
                    400,
                    "Bad Request",
                    None,
                    &json!({ "error": error.to_string() }),
                );
                return;
            }
        };
        let session_id = match generate_session_id() {
            Ok(id) => id,
            Err(error) => {
                let _ = write_json_response(
                    stream,
                    500,
                    "Internal Server Error",
                    None,
                    &json!({ "error": error.to_string() }),
                );
                return;
            }
        };
        let mut info = server_info();
        let handler = if let Some(host) = &sessions.host {
            info.name = "sheprd-host-sharing".into();
            info.title = Some("Sheprd Host Sharing".into());
            Endpoint::Host(host::Session::new(
                host.clone(),
                token.id.clone(),
                session_id.clone(),
                owner,
            ))
        } else {
            Endpoint::Vm(BrokerMcpHandler::new(
                InProcessTransport::new(Arc::clone(engine)),
                owner.with_context(context),
                false,
                None,
            ))
        };
        let entry = Arc::new(Mutex::new(ActiveSession {
            token_id: token.id.clone(),
            last_used: now,
            viewer: Arc::new(Mutex::new(())),
            dispatcher: Dispatcher::new(info),
            handler,
        }));
        {
            let mut map = sessions
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if map.len() >= MAX_HTTP_SESSIONS {
                let _ = write_json_response(
                    stream,
                    503,
                    "Service Unavailable",
                    None,
                    &json!({ "error": "maximum concurrent HTTP MCP sessions reached" }),
                );
                return;
            }
            map.insert(session_id.clone(), Arc::clone(&entry));
        }
        (session_id, entry, true)
    };

    let (reply, keep_session) = {
        let mut guard = if sessions.host.is_some() {
            let Ok(guard) = session_arc.try_lock() else {
                let _ = write_empty_response(stream, 409, "Conflict", None);
                return;
            };
            guard
        } else {
            session_arc
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let active = &mut *guard;
        if active.token_id != token.id {
            let _ = write_json_response(
                stream,
                403,
                "Forbidden",
                None,
                &json!({ "error": "session belongs to another token" }),
            );
            return;
        }
        // Recheck token activity and session membership AFTER acquiring the
        // session lock so a POST queued behind a long tool call can never run
        // after token revocation, DELETE /mcp, or Emergency Disconnect.
        if !tokens.is_active(&active.token_id).unwrap_or(false) {
            active.handler.release_all_leases();
            drop(guard);
            sessions
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&session_id);
            let _ = write_unauthorized(stream);
            return;
        }
        if !sessions.contains(&session_id) {
            active.handler.release_all_leases();
            drop(guard);
            let _ = write_json_response(
                stream,
                404,
                "Not Found",
                None,
                &json!({ "error": "session was closed or disconnected" }),
            );
            return;
        }
        let reply = match &mut active.handler {
            Endpoint::Vm(handler) => active.dispatcher.handle_bytes(&request.body, handler),
            Endpoint::Host(handler) => active.dispatcher.handle_bytes(&request.body, handler),
        };
        active.last_used = Instant::now();
        let keep = active.dispatcher.initialized()
            && sessions.contains(&session_id)
            && tokens.is_active(&active.token_id).unwrap_or(false);
        if !keep {
            active.handler.release_all_leases();
        }
        (
            if !keep && sessions.host.is_some() {
                None
            } else {
                reply
            },
            keep,
        )
    };

    if !keep_session {
        sessions
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&session_id);
    }

    let response_session = (created_new || keep_session).then_some(session_id.as_str());
    match reply {
        Some(value) => {
            let _ = write_json_response(stream, 200, "OK", response_session, &value);
        }
        None => {
            let _ = write_empty_response(stream, 202, "Accepted", response_session);
        }
    }
}

fn handle_mcp_delete<B: Backend + 'static>(
    stream: &mut impl Write,
    request: &ParsedHttpRequest,
    tokens: &Arc<Credentials>,
    sessions: &Arc<SessionTable<B>>,
) {
    let Some(token) = authenticate(request, tokens) else {
        let _ = write_unauthorized(stream);
        return;
    };
    let Some(id) = request
        .headers
        .get("mcp-session-id")
        .map(String::as_str)
        .filter(|value| !value.is_empty())
    else {
        let _ = write_json_response(
            stream,
            400,
            "Bad Request",
            None,
            &json!({ "error": "Mcp-Session-Id header required" }),
        );
        return;
    };

    let entry = {
        let map = sessions
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(id).cloned()
    };
    let Some(entry) = entry else {
        let _ = write_json_response(
            stream,
            404,
            "Not Found",
            None,
            &json!({ "error": "unknown Mcp-Session-Id" }),
        );
        return;
    };
    {
        let mut active = entry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if active.token_id != token.id {
            let _ = write_json_response(
                stream,
                403,
                "Forbidden",
                None,
                &json!({ "error": "session belongs to another token" }),
            );
            return;
        }
        active.handler.release_all_leases();
    }
    sessions
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(id);
    let _ = write_empty_response(stream, 204, "No Content", None);
}

fn authenticate(
    request: &ParsedHttpRequest,
    tokens: &Credentials,
) -> Option<crate::auth::TokenSummary> {
    let header = request.headers.get("authorization")?;
    let raw = header
        .strip_prefix("Bearer ")
        .or_else(|| header.strip_prefix("bearer "))?
        .trim();
    tokens.verify(raw).ok().flatten()
}

fn is_initialize_request(body: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    value.get("method").and_then(Value::as_str) == Some("initialize")
}

fn is_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    else {
        return false;
    };
    let host_port = rest.split('/').next().unwrap_or("");
    is_loopback_host(host_port)
}

fn is_loopback_host(host_port: &str) -> bool {
    let lower = host_port.trim().to_ascii_lowercase();
    if lower == "localhost" || lower == "127.0.0.1" || lower == "[::1]" {
        return true;
    }
    if let Some(port) = lower
        .strip_prefix("localhost:")
        .or_else(|| lower.strip_prefix("127.0.0.1:"))
        .or_else(|| lower.strip_prefix("[::1]:"))
    {
        return !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
    }
    false
}

/// Reads an HTTP/1.1 request under the connection’s absolute read deadline
/// spanning both headers and body, preventing slow-trickle slot exhaustion.
fn read_http_request(
    stream: &mut impl Read,
) -> std::result::Result<ParsedHttpRequest, (u16, &'static str, &'static str)> {
    let mut buffer = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buffer) {
            break pos;
        }
        if buffer.len() >= MAX_HEADER_BYTES {
            return Err((431, "Request Header Fields Too Large", "headers too large"));
        }
        let read = read_chunk(stream, &mut chunk)?;
        if read == 0 {
            return Err((400, "Bad Request", "unexpected EOF"));
        }
        buffer.extend_from_slice(&chunk[..read]);
    };

    let mut raw_headers = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut raw_headers);
    match parsed.parse(&buffer[..header_end]) {
        Ok(httparse::Status::Complete(_)) => {}
        _ => return Err((400, "Bad Request", "malformed HTTP request")),
    }
    let method = parsed
        .method
        .ok_or((400, "Bad Request", "missing HTTP method"))?
        .to_owned();
    let path = parsed
        .path
        .ok_or((400, "Bad Request", "missing HTTP path"))?
        .to_owned();

    let mut headers = HashMap::new();
    for header in parsed.headers {
        let name = header.name.to_ascii_lowercase();
        let value = std::str::from_utf8(header.value)
            .map_err(|_| (400, "Bad Request", "non-UTF8 header value"))?
            .trim()
            .to_owned();
        headers.insert(name, value);
    }

    if headers.contains_key("transfer-encoding") {
        return Err((
            411,
            "Length Required",
            "chunked transfer-encoding is not supported; send Content-Length",
        ));
    }

    let content_length = match headers.get("content-length") {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| (400, "Bad Request", "invalid Content-Length"))?,
        None => 0,
    };
    if content_length > MAX_BODY_BYTES {
        return Err((413, "Payload Too Large", "request body exceeds limit"));
    }

    let mut body = Vec::with_capacity(content_length);
    let already_read = &buffer[header_end..];
    if already_read.len() >= content_length {
        body.extend_from_slice(&already_read[..content_length]);
    } else {
        body.extend_from_slice(already_read);
        while body.len() < content_length {
            let need = (content_length - body.len()).min(chunk.len());
            let read = read_chunk(stream, &mut chunk[..need])?;
            if read == 0 {
                return Err((400, "Bad Request", "unexpected EOF while reading body"));
            }
            body.extend_from_slice(&chunk[..read]);
        }
    }

    Ok(ParsedHttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn read_chunk(
    stream: &mut impl Read,
    buf: &mut [u8],
) -> std::result::Result<usize, (u16, &'static str, &'static str)> {
    loop {
        match stream.read(buf) {
            Ok(n) => return Ok(n),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                return Err((408, "Request Timeout", "timed out reading request"));
            }
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|pos| pos + 4)
}

fn write_unauthorized(stream: &mut impl Write) -> std::io::Result<()> {
    let body = br#"{"error":"valid Bearer token required"}"#;
    let response = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nWWW-Authenticate: Bearer realm=\"sheprd-machine-broker\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn write_json_response(
    stream: &mut impl Write,
    status: u16,
    reason: &str,
    session_id: Option<&str>,
    body: &Value,
) -> std::io::Result<()> {
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        payload.len()
    );
    if let Some(id) = session_id {
        head.push_str(&format!("Mcp-Session-Id: {id}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()
}

fn write_empty_response(
    stream: &mut impl Write,
    status: u16,
    reason: &str,
    session_id: Option<&str>,
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n"
    );
    if let Some(id) = session_id {
        head.push_str(&format!("Mcp-Session-Id: {id}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.flush()
}

fn generate_session_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| Error::Internal(format!("system RNG unavailable: {error}")))?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(out)
}
