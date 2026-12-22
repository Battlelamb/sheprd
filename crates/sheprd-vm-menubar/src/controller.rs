//! Background controller managing the broker connection (or embedded broker),
//! Streamable HTTP MCP endpoint, bearer token store, human takeover leases,
//! and periodic state polling — completely off the UI thread.

use crate::{
    model::{BrokerSnapshot, MenuAction, http_mcp_config, stdio_mcp_config},
    sheprd_app::SheprdApp,
    viewer::HumanLeases,
};
use sheprd_machine_broker::{
    Backend, BrokerEngine, HostBackend, HttpMcpConfig, HttpMcpHandle, ServerHandle, TokenStore,
    mcp, server,
};
use sheprd_machine_broker_client::{
    Client,
    protocol::{ClaimTarget, LeaseId, LeasePolicy, Owner, OwnerKind, Reply, Request},
};
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const HUMAN_LEASE_TTL_SECONDS: u64 = 600;
const DEFAULT_HTTP_PORT: u16 = 7475;

/// Startup configuration for [`MenuController`].
#[derive(Clone, Debug)]
pub struct ControllerConfig {
    pub socket_path: PathBuf,
    pub tokens_path: PathBuf,
    pub broker_bin_path: String,
    pub embed_broker_if_offline: bool,
    pub mcp_http_bind: Option<SocketAddr>,
    /// Sheprd.app, which makes macOS machines; `None` hides that choice.
    pub sheprd_app: Option<SheprdApp>,
}

impl ControllerConfig {
    pub fn default_http_bind() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], DEFAULT_HTTP_PORT))
    }
}

/// Shared UI state read by the AppKit menu bar thread without blocking.
#[derive(Default)]
struct SharedState {
    snapshot: BrokerSnapshot,
    pending_clipboard: Option<String>,
    quit_requested: bool,
}

/// Asks the worker to take or release a VM's human lease, without blocking.
#[derive(Clone, Debug)]
pub struct LeaseRequests(Sender<MenuAction>);

impl LeaseRequests {
    /// Takes over `machine` for the person (preempting any agent) when
    /// `take` is true, or releases the menu bar's lease on it.
    pub fn request(&self, machine: &str, take: bool) {
        let action = if take {
            MenuAction::TakeOverVm(machine.to_owned())
        } else {
            MenuAction::ReleaseHumanLease(machine.to_owned())
        };
        let _ = self.0.send(action);
    }
}

/// Handle used by the UI thread to read state and send non-blocking actions.
pub struct MenuController {
    shared: Arc<Mutex<SharedState>>,
    tx: Sender<MenuAction>,
    worker_done: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    leases: HumanLeases,
    socket_path: PathBuf,
}

impl MenuController {
    /// Spawns the background worker thread and returns immediately.
    pub fn start(config: ControllerConfig) -> Self {
        Self::start_with_backend(config, HostBackend::new)
    }

    /// Like [`Self::start`], with an embedded broker (when one is needed)
    /// over the backends `make_backend` returns instead of this Mac's VMs.
    pub(crate) fn start_with_backend<B: Backend + 'static>(
        config: ControllerConfig,
        make_backend: impl Fn() -> B + Send + 'static,
    ) -> Self {
        let initial_snapshot = BrokerSnapshot {
            socket_display: config.socket_path.display().to_string(),
            broker_bin_path: config.broker_bin_path.clone(),
            ..BrokerSnapshot::default()
        };
        let shared = Arc::new(Mutex::new(SharedState {
            snapshot: initial_snapshot,
            pending_clipboard: None,
            quit_requested: false,
        }));
        let (tx, rx) = mpsc::channel();
        let leases = HumanLeases::default();
        let worker_leases = leases.clone();
        let socket_path = config.socket_path.clone();
        let worker_done = Arc::new(AtomicBool::new(false));
        let worker_shared = Arc::clone(&shared);
        let worker_flag = Arc::clone(&worker_done);
        let worker = thread::Builder::new()
            .name("vm-menubar-worker".into())
            .spawn(move || {
                run_worker(
                    WorkerRuntime::new(config, worker_leases, Box::new(make_backend)),
                    worker_shared,
                    rx,
                );
                worker_flag.store(true, Ordering::Release);
            })
            .ok();
        if worker.is_none() {
            worker_done.store(true, Ordering::Release);
        }
        Self {
            shared,
            tx,
            worker_done,
            worker,
            leases,
            socket_path,
        }
    }

    /// The human leases this menu bar holds, for viewer windows' input.
    pub fn human_leases(&self) -> HumanLeases {
        self.leases.clone()
    }

    /// The broker socket viewer windows connect to (the embedded broker
    /// serves the same path).
    pub fn socket_path(&self) -> &std::path::Path {
        &self.socket_path
    }

    /// Returns true once the background worker has released leases and exited.
    pub fn is_finished(&self) -> bool {
        self.worker_done.load(Ordering::Acquire)
    }

    /// Joins the background worker only if it has already finished, avoiding
    /// blocking AppKit's main run loop while XPC cleanup callbacks are pending.
    pub fn join_if_finished(&mut self) {
        if self.is_finished()
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }

    /// Returns the latest snapshot without performing any I/O.
    pub fn snapshot(&self) -> BrokerSnapshot {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot
            .clone()
    }

    /// Takes any text queued for copying to the system pasteboard.
    pub fn take_clipboard(&self) -> Option<String> {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending_clipboard
            .take()
    }

    /// Whether the user requested application exit.
    pub fn quit_requested(&self) -> bool {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .quit_requested
    }

    /// A handle viewer windows use to take or give back a VM's human lease.
    pub fn lease_requests(&self) -> LeaseRequests {
        LeaseRequests(self.tx.clone())
    }

    /// Queues an action for background execution (non-blocking).
    pub fn dispatch(&self, action: MenuAction) {
        if matches!(action, MenuAction::Quit) {
            self.shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .quit_requested = true;
        }
        let _ = self.tx.send(action);
    }

    /// Stops the background worker and embedded broker cleanly.
    pub fn shutdown(mut self) {
        let _ = self.tx.send(MenuAction::Quit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for MenuController {
    fn drop(&mut self) {
        let _ = self.tx.send(MenuAction::Quit);
        // Join synchronously only if not already detached by AppKit main-thread
        // teardown (or when the worker has already completed).
        if let Some(worker) = self.worker.take()
            && self.worker_done.load(Ordering::Acquire)
        {
            let _ = worker.join();
        }
    }
}

struct WorkerRuntime<B: Backend + 'static> {
    config: ControllerConfig,
    tokens: Arc<TokenStore>,
    make_backend: Box<dyn Fn() -> B + Send>,
    embedded_engine: Option<Arc<BrokerEngine<B>>>,
    _embedded_socket: Option<ServerHandle>,
    http_mcp: Option<HttpMcpHandle<B>>,
    human_leases: HashMap<String, LeaseId>,
    published_leases: HumanLeases,
    notice: Option<String>,
    last_error: Option<String>,
}

impl<B: Backend + 'static> WorkerRuntime<B> {
    fn new(
        config: ControllerConfig,
        published_leases: HumanLeases,
        make_backend: Box<dyn Fn() -> B + Send>,
    ) -> Self {
        let tokens = Arc::new(TokenStore::new(&config.tokens_path));
        Self {
            config,
            tokens,
            make_backend,
            embedded_engine: None,
            _embedded_socket: None,
            http_mcp: None,
            human_leases: HashMap::new(),
            published_leases,
            notice: None,
            last_error: None,
        }
    }

    fn human_owner(&self) -> Owner {
        Owner::new("vm-menubar", "macOS Menu Bar", OwnerKind::Human).unwrap_or(Owner {
            id: "vm-menubar".into(),
            label: "macOS Menu Bar".into(),
            kind: OwnerKind::Human,
        })
    }

    fn ensure_broker(&mut self) {
        if self.embedded_engine.is_some() {
            return;
        }
        if Client::connect(&self.config.socket_path).is_ok() {
            return;
        }
        if !self.config.embed_broker_if_offline {
            return;
        }
        let engine = Arc::new(BrokerEngine::new((self.make_backend)()));
        match server::serve_on(&self.config.socket_path, Arc::clone(&engine)) {
            Ok(handle) => {
                tracing::info!(
                    socket = %handle.socket_path().display(),
                    "Started embedded machine broker from menu bar"
                );
                self._embedded_socket = Some(handle);
                self.embedded_engine = Some(Arc::clone(&engine));
                if let Some(bind) = self.config.mcp_http_bind {
                    self.start_http_mcp(bind);
                }
            }
            Err(error) => {
                self.last_error = Some(format!("could not start broker: {error}"));
            }
        }
    }

    fn start_http_mcp(&mut self, bind: SocketAddr) {
        let Some(engine) = &self.embedded_engine else {
            self.last_error = Some("HTTP MCP toggle requires embedded broker".into());
            return;
        };
        let cfg = HttpMcpConfig {
            bind,
            ..HttpMcpConfig::loopback(bind.port())
        };
        match mcp::http::serve_http(cfg, Arc::clone(engine), Arc::clone(&self.tokens)) {
            Ok(handle) => {
                self.notice = Some(format!("HTTP MCP listening at {}", handle.url()));
                self.last_error = None;
                self.http_mcp = Some(handle);
            }
            Err(error) => {
                self.last_error = Some(format!("failed to start HTTP MCP: {error}"));
            }
        }
    }

    fn call_broker(&self, request: Request) -> Result<Reply, String> {
        if let Some(engine) = &self.embedded_engine {
            return engine.handle(request).map_err(|error| error.to_string());
        }
        let mut client =
            Client::connect(&self.config.socket_path).map_err(|error| error.to_string())?;
        client.call(&request).map_err(|error| error.to_string())
    }

    fn refresh(&mut self, shared: &Arc<Mutex<SharedState>>) {
        self.ensure_broker();

        // Keep any active human takeover leases alive while the menu bar holds them.
        let held: Vec<(String, LeaseId)> = self
            .human_leases
            .iter()
            .map(|(name, id)| (name.clone(), id.clone()))
            .collect();
        for (name, lease_id) in held {
            if self
                .call_broker(Request::Renew {
                    lease_id,
                    ttl_seconds: Some(HUMAN_LEASE_TTL_SECONDS),
                })
                .is_err()
            {
                self.human_leases.remove(&name);
            }
        }

        self.published_leases.publish(&self.human_leases);

        let active_tokens = self.tokens.active_count().unwrap_or(0);
        let mcp_http_url = self.http_mcp.as_ref().map(HttpMcpHandle::url);
        let mcp_http_sessions = self
            .http_mcp
            .as_ref()
            .map_or(0, HttpMcpHandle::active_sessions);

        let mut snapshot = BrokerSnapshot {
            connected: false,
            embedded_broker: self.embedded_engine.is_some(),
            socket_display: self.config.socket_path.display().to_string(),
            broker_bin_path: self.config.broker_bin_path.clone(),
            mcp_http_url,
            mcp_http_sessions,
            active_tokens,
            human_leases: self.human_leases.keys().cloned().collect(),
            can_make_macos: self.config.sheprd_app.is_some(),
            notice: self.notice.clone(),
            last_error: self.last_error.clone(),
            ..BrokerSnapshot::default()
        };

        match self.call_broker(Request::Status) {
            Ok(Reply::Status {
                machines,
                images,
                capacity,
                install,
            }) => {
                snapshot.connected = true;
                snapshot.install = install;
                snapshot.machines = machines;
                snapshot.images = images;
                snapshot.capacity = Some(capacity);
                if let Ok(Reply::Audit { entries }) = self.call_broker(Request::Audit {
                    since: None,
                    limit: Some(25),
                }) {
                    snapshot.audit = entries;
                }
            }
            Ok(_) => {
                snapshot.last_error = Some("unexpected broker reply".into());
            }
            Err(error) => {
                snapshot.connected = false;
                if snapshot.last_error.is_none() {
                    snapshot.last_error = Some(error);
                }
            }
        }

        shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot = snapshot;
    }

    fn execute(&mut self, action: MenuAction, shared: &Arc<Mutex<SharedState>>) {
        self.last_error = None;
        match action {
            MenuAction::StartVm(name) => {
                self.run_vm_op(&name, |lease_id| Request::Start { lease_id }, "Started")
            }
            MenuAction::SuspendVm(name) => {
                self.run_vm_op(&name, |lease_id| Request::Suspend { lease_id }, "Suspended")
            }
            MenuAction::StopVm { name, force } => {
                let verb = if force { "Forced off" } else { "Stopped" };
                self.run_vm_op(&name, |lease_id| Request::Stop { lease_id, force }, verb);
            }
            MenuAction::TakeOverVm(name) => {
                let owner = self.human_owner();
                match self.call_broker(Request::TakeOver {
                    machine: name.clone(),
                    owner,
                    ttl_seconds: Some(HUMAN_LEASE_TTL_SECONDS),
                    keep_machine: false,
                }) {
                    Ok(Reply::Claimed { lease }) => {
                        self.human_leases.insert(name.clone(), lease.lease_id);
                        self.notice = Some(format!("Took over '{name}' for human control"));
                    }
                    Ok(_) => self.last_error = Some("unexpected reply to take_over".into()),
                    Err(error) => self.last_error = Some(error),
                }
            }
            MenuAction::ReleaseHumanLease(name) => {
                if let Some(lease_id) = self.human_leases.remove(&name) {
                    match self.call_broker(Request::Release { lease_id }) {
                        Ok(_) => self.notice = Some(format!("Released human lease on '{name}'")),
                        Err(error) => self.last_error = Some(error),
                    }
                }
            }
            MenuAction::LaunchDisposableClone(image) => {
                let owner = self.human_owner();
                let claim = self.call_broker(Request::Claim {
                    target: ClaimTarget::Image {
                        image: image.clone(),
                        name_prefix: Some("menubar".into()),
                    },
                    owner,
                    policy: LeasePolicy::disposable(HUMAN_LEASE_TTL_SECONDS),
                });
                match claim {
                    Ok(Reply::Claimed { lease }) => {
                        let machine = lease.machine.clone();
                        let lease_id = lease.lease_id.clone();
                        match self.call_broker(Request::Start {
                            lease_id: lease_id.clone(),
                        }) {
                            Ok(_) => {
                                self.human_leases.insert(machine.clone(), lease_id);
                                self.notice = Some(format!(
                                    "Launched disposable clone '{machine}' from '{image}'"
                                ));
                            }
                            Err(error) => {
                                let _ = self.call_broker(Request::Release { lease_id });
                                self.last_error = Some(error);
                            }
                        }
                    }
                    Ok(_) => self.last_error = Some("unexpected reply to claim".into()),
                    Err(error) => self.last_error = Some(error),
                }
            }
            MenuAction::CreateLinuxVm(name) => {
                match self.call_broker(Request::CreateLinux {
                    owner: self.human_owner(),
                    name,
                    image: None,
                }) {
                    // The install row the refresh after this shows is its only
                    // progress message, so nothing stale outlives it.
                    Ok(Reply::Install { install: Some(_) }) => self.notice = None,
                    Ok(_) => self.last_error = Some("unexpected reply to create_linux".into()),
                    Err(error) => self.last_error = Some(error),
                }
            }
            MenuAction::CancelInstall => {
                match self.call_broker(Request::CancelInstall {
                    owner: self.human_owner(),
                }) {
                    Ok(Reply::Install { .. }) => self.notice = None,
                    Ok(_) => self.last_error = Some("unexpected reply to cancel_install".into()),
                    Err(error) => self.last_error = Some(error),
                }
            }
            MenuAction::NewMacosVm => match &self.config.sheprd_app {
                Some(app) => match app.offer_new_machine() {
                    Ok(()) => {
                        self.notice =
                            Some("Sheprd offers a new macOS machine in its window".into());
                    }
                    Err(error) => self.last_error = Some(error),
                },
                None => self.last_error = Some("Sheprd.app is not installed".into()),
            },
            MenuAction::ToggleHttpMcp => {
                if let Some(handle) = self.http_mcp.take() {
                    handle.shutdown();
                    self.notice = Some("Stopped HTTP MCP server".into());
                } else {
                    let bind = self
                        .config
                        .mcp_http_bind
                        .unwrap_or_else(ControllerConfig::default_http_bind);
                    self.start_http_mcp(bind);
                }
            }
            MenuAction::CreateAndCopyBearerToken => {
                match self.tokens.create("MCP Client", OwnerKind::Agent) {
                    Ok((summary, raw_token)) => {
                        set_clipboard(shared, raw_token);
                        self.notice = Some(format!(
                            "Created token {} and copied to clipboard",
                            summary.id
                        ));
                    }
                    Err(error) => self.last_error = Some(error.to_string()),
                }
            }
            MenuAction::CopyStdioMcpConfig => {
                let socket = self.config.socket_path.to_string_lossy().into_owned();
                let config = stdio_mcp_config(&self.config.broker_bin_path, Some(&socket));
                set_clipboard(shared, config);
                self.notice = Some("Copied stdio MCP config JSON to clipboard".into());
            }
            MenuAction::CopyHttpMcpConfig => {
                if self.http_mcp.is_none() && self.embedded_engine.is_some() {
                    let bind = self
                        .config
                        .mcp_http_bind
                        .unwrap_or_else(ControllerConfig::default_http_bind);
                    self.start_http_mcp(bind);
                }
                let confirmed_url = if let Some(handle) = self.http_mcp.as_ref() {
                    Some(handle.url())
                } else if self.embedded_engine.is_some() {
                    // Startup failed above; preserve `self.last_error` without minting a token.
                    None
                } else {
                    let probe_addr = self
                        .config
                        .mcp_http_bind
                        .unwrap_or_else(ControllerConfig::default_http_bind);
                    if probe_http_mcp_health(probe_addr) {
                        Some(format!("http://{probe_addr}/mcp"))
                    } else {
                        self.last_error = Some(format!(
                            "no HTTP MCP server reachable at http://{probe_addr}/mcp (start broker with --mcp-http {probe_addr})"
                        ));
                        None
                    }
                };
                if let Some(url) = confirmed_url {
                    match self.tokens.create("HTTP MCP Client", OwnerKind::Agent) {
                        Ok((summary, raw_token)) => {
                            set_clipboard(shared, http_mcp_config(&url, &raw_token));
                            self.notice = Some(format!(
                                "Created token {} and copied HTTP MCP config JSON",
                                summary.id
                            ));
                        }
                        Err(error) => self.last_error = Some(error.to_string()),
                    }
                }
            }
            MenuAction::RevokeAllTokens => match self.tokens.revoke_all() {
                Ok(count) => {
                    let dropped = self
                        .http_mcp
                        .as_ref()
                        .map_or(0, HttpMcpHandle::disconnect_all);
                    self.notice = Some(format!(
                        "Revoked {count} token(s), closed {dropped} HTTP session(s)"
                    ));
                }
                Err(error) => self.last_error = Some(error.to_string()),
            },
            MenuAction::EmergencyDisconnect => {
                // 1. Revoke all bearer tokens so no HTTP client can authenticate.
                let revoked = self.tokens.revoke_all().unwrap_or(0);
                // 2. Immediately preempt all non-human broker leases and waiters
                //    before touching HTTP sessions so long tool calls cannot
                //    delay the kill switch.
                let owner = self.human_owner();
                let disconnect_result = self.call_broker(Request::EmergencyDisconnect {
                    owner,
                    reason: Some("triggered from macOS menu bar".into()),
                });
                // 3. Detach all HTTP MCP sessions without blocking on in-flight calls.
                let dropped = self
                    .http_mcp
                    .as_ref()
                    .map_or(0, HttpMcpHandle::disconnect_all);
                match disconnect_result {
                    Ok(Reply::Disconnected { preempted }) => {
                        self.notice = Some(format!(
                            "Emergency Disconnect: preempted {} VM(s), revoked {revoked} token(s), closed {dropped} HTTP session(s)",
                            preempted.len()
                        ));
                    }
                    Ok(_) => self.last_error = Some("unexpected disconnect reply".into()),
                    Err(error) => self.last_error = Some(error),
                }
            }
            // The window opens on the UI thread; the worker has nothing to do.
            MenuAction::ViewVm(_) | MenuAction::RefreshNow | MenuAction::Quit => {}
        }
    }

    fn run_vm_op(&mut self, name: &str, make_req: impl FnOnce(LeaseId) -> Request, verb: &str) {
        if let Some(existing) = self.human_leases.get(name).cloned() {
            match self.call_broker(make_req(existing)) {
                Ok(_) => self.notice = Some(format!("{verb} '{name}'")),
                Err(error) => self.last_error = Some(error),
            }
            return;
        }
        // Temporarily take over as human, perform lifecycle action, then release.
        let owner = self.human_owner();
        let lease_id = match self.call_broker(Request::TakeOver {
            machine: name.to_owned(),
            owner,
            ttl_seconds: Some(60),
            keep_machine: false,
        }) {
            Ok(Reply::Claimed { lease }) => lease.lease_id,
            Ok(_) => {
                self.last_error = Some("unexpected take_over reply".into());
                return;
            }
            Err(error) => {
                self.last_error = Some(error);
                return;
            }
        };
        let result = self.call_broker(make_req(lease_id.clone()));
        let _ = self.call_broker(Request::Release { lease_id });
        match result {
            Ok(_) => self.notice = Some(format!("{verb} '{name}'")),
            Err(error) => self.last_error = Some(error),
        }
    }
}

fn probe_http_mcp_health(addr: SocketAddr) -> bool {
    if !addr.ip().is_loopback() {
        return false;
    }
    const MAX_HEALTH_BYTES: usize = 4096;
    let total_timeout = Duration::from_millis(500);
    let deadline = std::time::Instant::now() + total_timeout;
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, total_timeout) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(total_timeout));
    let req = format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut response = Vec::with_capacity(256);
    let mut chunk = [0u8; 256];
    while response.len() < MAX_HEALTH_BYTES {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        if stream.set_read_timeout(Some(remaining)).is_err() {
            break;
        }
        let need = (MAX_HEALTH_BYTES - response.len()).min(chunk.len());
        match stream.read(&mut chunk[..need]) {
            Ok(0) => break,
            Ok(n) => response.extend_from_slice(&chunk[..n]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&response);
    text.starts_with("HTTP/1.1 200") && text.contains("\"host_control\":\"impossible\"")
}

fn set_clipboard(shared: &Arc<Mutex<SharedState>>, text: String) {
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .pending_clipboard = Some(text);
}

fn run_worker<B: Backend + 'static>(
    mut runtime: WorkerRuntime<B>,
    shared: Arc<Mutex<SharedState>>,
    rx: Receiver<MenuAction>,
) {
    runtime.refresh(&shared);

    loop {
        match rx.recv_timeout(POLL_INTERVAL) {
            Ok(MenuAction::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(action) => {
                runtime.execute(action, &shared);
                runtime.refresh(&shared);
            }
            Err(RecvTimeoutError::Timeout) => {
                runtime.refresh(&shared);
            }
        }
    }

    // Release any leases held by this menu bar process before exiting.
    let leases: Vec<LeaseId> = runtime.human_leases.drain().map(|(_, id)| id).collect();
    runtime.published_leases.publish(&runtime.human_leases);
    for lease_id in leases {
        let _ = runtime.call_broker(Request::Release { lease_id });
    }
    if let Some(handle) = runtime.http_mcp.take() {
        handle.shutdown();
    }
}

#[cfg(all(test, unix))]
mod tests;
