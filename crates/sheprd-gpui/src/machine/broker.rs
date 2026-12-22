//! Non-blocking, best-effort advisory coordination with `sheprd-machine-broker`
//! and lifecycle helpers for the bundled `SheprdVMMenuBar.app` and broker
//! service.
//!
//! `Sheprd.app` itself continues to drive VMs directly over `sheprd-vm` XPC and
//! `sheprd-machine-host` (never MCP). This module only notifies a running
//! broker when the human interacts with, suspends, shuts down, or deletes a VM
//! so external MCP clients cannot fight the user or mutate a VM mid-transition,
//! and exposes background-only control helpers for Settings > Virtual Machines.

use super::Name;
use serde::Deserialize;
use serde_json::json;
use sheprd_machine_broker_client::{
    Client, paths,
    protocol::{LeaseId, LeaseInfo, Owner, OwnerKind},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        LazyLock, Mutex, PoisonError,
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

/// Bundle identifier shared by both standalone and bundled `SheprdVMMenuBar.app`.
#[cfg(target_os = "macos")]
pub(crate) const MENUBAR_BUNDLE_ID: &str = "so.pen.sheprd.vm-menubar";
/// Default loopback Streamable HTTP MCP address used when installing the
/// background broker LaunchAgent / user service.
pub(crate) const DEFAULT_MCP_HTTP_ADDR: &str = "127.0.0.1:7475";
/// Default loopback Streamable HTTP MCP endpoint URL.
pub(crate) const DEFAULT_MCP_HTTP_URL: &str = "http://127.0.0.1:7475/mcp";
/// Label of the macOS LaunchAgent installed by `sheprd-machine-broker service install`.
#[cfg(target_os = "macos")]
const BROKER_MACOS_LABEL: &str = "so.pen.sheprd.machine-broker";
/// Systemd user unit installed by `sheprd-machine-broker service install`.
#[cfg(target_os = "linux")]
const BROKER_LINUX_UNIT: &str = "sheprd-machine-broker.service";

const INTERACTION_COOLDOWN: Duration = Duration::from_secs(15);
const INTERACTION_TTL_SECONDS: u64 = 60;
const LIFECYCLE_TTL_SECONDS: u64 = 30;
const DELETE_TTL_SECONDS: u64 = 300;
const RENEW_POLL_INTERVAL: Duration = Duration::from_secs(5);
const CONNECT_WRITE_TIMEOUT: Duration = Duration::from_millis(300);
const CONNECT_READ_TIMEOUT: Duration = Duration::from_millis(500);
const NOTIFY_QUEUE_CAPACITY: usize = 32;
#[cfg(target_os = "macos")]
const HANDOFF_STOP_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(target_os = "macos")]
const HANDOFF_STOP_POLL: Duration = Duration::from_millis(50);
const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(3);
const SERVICE_START_POLL: Duration = Duration::from_millis(100);

/// Typed failures from Settings > Virtual Machines external MCP / menu bar actions.
#[derive(Debug, thiserror::Error)]
pub(crate) enum BrokerControlError {
    #[error("sheprd-machine-broker binary was not found beside Sheprd")]
    MissingBrokerBinary,
    #[cfg(target_os = "macos")]
    #[error("SheprdVMMenuBar.app was not found in this app bundle or /Applications")]
    MissingMenuBarApp,
    #[error("failed to run {program}: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{program} failed: {detail}")]
    CommandFailed { program: String, detail: String },
    #[error("unexpected JSON output from sheprd-machine-broker: {0}")]
    InvalidOutput(#[source] serde_json::Error),
}

pub(crate) type ControlResult<T> = Result<T, BrokerControlError>;

/// Outcome of launching the macOS VM menu bar app.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuBarLaunch {
    AlreadyRunning,
    Launched { standalone: bool },
}

/// Snapshot of external MCP broker & macOS menu bar availability and status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ExternalStatus {
    pub(crate) menubar_running: bool,
    pub(crate) standalone_menubar: Option<PathBuf>,
    pub(crate) bundled_menubar: Option<PathBuf>,
    pub(crate) broker_bin: Option<PathBuf>,
    pub(crate) broker_installed: bool,
    pub(crate) broker_running: bool,
    pub(crate) active_tokens: usize,
}

impl ExternalStatus {
    /// Whether any menu bar bundle (standalone or embedded) can be launched.
    #[cfg(target_os = "macos")]
    pub(crate) fn has_menubar_app(&self) -> bool {
        self.standalone_menubar.is_some() || self.bundled_menubar.is_some()
    }
}

enum Notice {
    Interact(String),
    Lifecycle(String),
    DropTracked(String),
    TrackLegacy {
        machine: String,
        lease_id: LeaseId,
        ttl_seconds: u64,
    },
}

/// Active human lease held across VM deletion so external MCP agents cannot
/// reclaim or start the VM while `Sheprd.app` stops and removes its folder.
pub(crate) struct DeleteLeaseHold {
    socket: PathBuf,
    machine: String,
    lease_id: LeaseId,
    disposable: bool,
    ttl_seconds: u64,
}

struct TrackedLease {
    lease_id: LeaseId,
    ttl_seconds: u64,
    last_renewed: Instant,
}

static INTERACT_THROTTLE: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);

/// Machines a Sheprd agent holds at the broker. The person at Sheprd and their
/// agents share those as they always have, so nothing here takes them over;
/// the agent's lease already keeps everyone else out.
static OWN: LazyLock<Mutex<Vec<String>>> = LazyLock::new(Mutex::default);

pub(crate) fn set_own(machines: Vec<String>) {
    *OWN.lock().unwrap_or_else(PoisonError::into_inner) = machines;
}

fn is_own(name: &Name) -> bool {
    OWN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|machine| machine == name.as_str())
}

static NOTIFY_TX: LazyLock<Option<SyncSender<Notice>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::sync_channel::<Notice>(NOTIFY_QUEUE_CAPACITY);
    let spawn = thread::Builder::new()
        .name("sheprd-broker-advisory".into())
        .spawn(move || {
            let mut tracked: HashMap<String, TrackedLease> = HashMap::new();
            loop {
                let notice = if tracked.is_empty() {
                    match rx.recv() {
                        Ok(notice) => Some(notice),
                        Err(_) => break,
                    }
                } else {
                    match rx.recv_timeout(RENEW_POLL_INTERVAL) {
                        Ok(notice) => Some(notice),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                };
                if let Some(notice) = notice {
                    match notice {
                        Notice::Interact(machine) => {
                            if let Ok(socket) = paths::default_socket_path() {
                                record_preempted_lease(
                                    &mut tracked,
                                    &socket,
                                    &machine,
                                    INTERACTION_TTL_SECONDS,
                                    true,
                                );
                            }
                        }
                        Notice::Lifecycle(machine) => {
                            if let Ok(socket) = paths::default_socket_path() {
                                record_preempted_lease(
                                    &mut tracked,
                                    &socket,
                                    &machine,
                                    LIFECYCLE_TTL_SECONDS,
                                    false,
                                );
                            }
                        }
                        Notice::DropTracked(machine) => {
                            tracked.remove(&machine);
                        }
                        Notice::TrackLegacy {
                            machine,
                            lease_id,
                            ttl_seconds,
                        } => {
                            tracked.insert(
                                machine,
                                TrackedLease {
                                    lease_id,
                                    ttl_seconds,
                                    last_renewed: Instant::now(),
                                },
                            );
                        }
                    }
                }
                if !tracked.is_empty()
                    && let Ok(socket) = paths::default_socket_path()
                {
                    renew_tracked_leases(&mut tracked, &socket, Instant::now());
                }
            }
        });
    match spawn {
        Ok(_) => Some(tx),
        Err(error) => {
            tracing::debug!(%error, "Could not start advisory broker notifier thread");
            None
        }
    }
});

/// Best-effort, non-blocking notification that the human interacted with VM
/// `name` in `Sheprd.app`. Throttled per machine so rapid input never floods
/// the broker socket; silent no-op if no broker is running.
pub(crate) fn notify_human_interaction(name: &Name) {
    if is_own(name) {
        return;
    }
    let now = Instant::now();
    let should_send = should_send_interaction(
        &mut INTERACT_THROTTLE
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        name.as_str(),
        now,
    );
    if !should_send {
        return;
    }
    if let Some(tx) = NOTIFY_TX.as_ref() {
        let _ = tx.try_send(Notice::Interact(name.as_str().to_owned()));
    }
}

/// Best-effort, non-blocking notification that `Sheprd.app` is suspending or
/// shutting down VM `name`, dropping any external MCP agent driver lease.
pub(crate) fn notify_lifecycle(name: &Name) {
    if is_own(name) {
        return;
    }
    if let Some(tx) = NOTIFY_TX.as_ref() {
        let _ = tx.try_send(Notice::Lifecycle(name.as_str().to_owned()));
    }
}

/// Blocking, bounded (<= 500 ms) best-effort preemption of any external MCP
/// driver lease on `name` prior to VM deletion.
///
/// Keeps the human lease active until [`release_delete_hold`] is called after
/// deletion finishes (on either success or failure), preventing external agents
/// from reclaiming or starting the VM mid-delete. Must be called off the UI
/// thread; silent no-op if the broker is not running.
pub(crate) fn preempt_for_delete(name: &Name) -> Option<DeleteLeaseHold> {
    if is_own(name) {
        return None;
    }
    if let Some(tx) = NOTIFY_TX.as_ref() {
        let _ = tx.try_send(Notice::DropTracked(name.as_str().to_owned()));
    }
    let socket = paths::default_socket_path().ok()?;
    preempt_for_delete_on_socket(&socket, name.as_str())
}

fn preempt_for_delete_on_socket(socket: &Path, machine: &str) -> Option<DeleteLeaseHold> {
    let lease = preempt_on_socket(socket, machine, DELETE_TTL_SECONDS, false)?;
    Some(DeleteLeaseHold {
        socket: socket.to_path_buf(),
        machine: machine.to_owned(),
        lease_id: lease.lease_id,
        disposable: lease.disposable,
        ttl_seconds: DELETE_TTL_SECONDS,
    })
}

/// Releases a [`DeleteLeaseHold`] once VM deletion finishes (on either success
/// or failure). Must be called off the UI thread.
///
/// If deletion failed while connected to an older broker that ignored
/// `keep_machine` and left `disposable = true`, keeps renewing the lease
/// instead of releasing it so the failed delete cannot trigger disposable
/// reaping.
pub(crate) fn release_delete_hold(hold: Option<DeleteLeaseHold>, deleted: bool) {
    let Some(hold) = hold else {
        return;
    };
    if !deleted && hold.disposable {
        if let Some(tx) = NOTIFY_TX.as_ref() {
            let _ = tx.try_send(Notice::TrackLegacy {
                machine: hold.machine,
                lease_id: hold.lease_id,
                ttl_seconds: hold.ttl_seconds,
            });
        }
        return;
    }
    release_lease_on_socket(&hold.socket, &hold.lease_id);
}

fn release_lease_on_socket(socket: &Path, lease_id: &LeaseId) {
    let Ok(mut client) = Client::connect(socket) else {
        return;
    };
    let _ = client.set_timeouts(CONNECT_WRITE_TIMEOUT, CONNECT_READ_TIMEOUT);
    if let Err(error) = client.release(lease_id) {
        tracing::debug!(%error, "Advisory broker delete lease release skipped");
    }
}

fn should_send_interaction(
    throttle: &mut HashMap<String, Instant>,
    machine: &str,
    now: Instant,
) -> bool {
    if let Some(last) = throttle.get(machine)
        && now.saturating_duration_since(*last) < INTERACTION_COOLDOWN
    {
        return false;
    }
    throttle.insert(machine.to_owned(), now);
    true
}

pub(crate) fn sheprd_human_owner() -> Owner {
    Owner::new("sheprd-ui", "Sheprd.app", OwnerKind::Human).unwrap_or(Owner {
        id: "sheprd-ui".into(),
        label: "Sheprd.app".into(),
        kind: OwnerKind::Human,
        context: None,
    })
}

fn record_preempted_lease(
    tracked: &mut HashMap<String, TrackedLease>,
    socket: &Path,
    machine: &str,
    ttl_seconds: u64,
    agent_waits: bool,
) {
    let Some(lease) = preempt_on_socket(socket, machine, ttl_seconds, agent_waits) else {
        return;
    };
    // Newer brokers honour `keep_machine: true` and clear `disposable` immediately.
    // If an older broker returned a still-disposable lease, keep and renew it
    // while Sheprd runs so expiry can never delete an idle or suspended VM.
    if lease.disposable {
        tracked.insert(
            machine.to_owned(),
            TrackedLease {
                lease_id: lease.lease_id,
                ttl_seconds,
                last_renewed: Instant::now(),
            },
        );
    } else {
        tracked.remove(machine);
    }
}

fn renew_tracked_leases(tracked: &mut HashMap<String, TrackedLease>, socket: &Path, now: Instant) {
    let due: Vec<(String, LeaseId, u64)> = tracked
        .iter()
        .filter(|(_, entry)| {
            let interval = Duration::from_secs((entry.ttl_seconds / 2).max(5));
            now.saturating_duration_since(entry.last_renewed) >= interval
        })
        .map(|(machine, entry)| (machine.clone(), entry.lease_id.clone(), entry.ttl_seconds))
        .collect();
    if due.is_empty() {
        return;
    }
    let Ok(mut client) = Client::connect(socket) else {
        tracked.clear();
        return;
    };
    let _ = client.set_timeouts(CONNECT_WRITE_TIMEOUT, CONNECT_READ_TIMEOUT);
    for (machine, lease_id, ttl_seconds) in due {
        match client.renew(&lease_id, Some(ttl_seconds)) {
            Ok(lease) if lease.disposable => {
                if let Some(entry) = tracked.get_mut(&machine) {
                    entry.last_renewed = now;
                }
            }
            Ok(_) | Err(_) => {
                tracked.remove(&machine);
            }
        }
    }
}

/// Connects to `socket` with tight timeouts and issues a preserving human
/// `TakeOver` (`keep_machine = true`) for `machine` so any external MCP client
/// holding a driver lease is preempted without scheduling disposable cleanup.
/// With `agent_waits`, it gets the machine back when this lease lapses.
/// Silent no-op when the socket is absent or unreachable.
fn preempt_on_socket(
    socket: &Path,
    machine: &str,
    ttl_seconds: u64,
    agent_waits: bool,
) -> Option<LeaseInfo> {
    let Ok(mut client) = Client::connect(socket) else {
        return None;
    };
    let _ = client.set_timeouts(CONNECT_WRITE_TIMEOUT, CONNECT_READ_TIMEOUT);
    match client.take_over_with_options(
        machine,
        sheprd_human_owner(),
        Some(ttl_seconds),
        true,
        agent_waits,
    ) {
        Ok(lease) => Some(lease),
        Err(error) => {
            tracing::debug!(machine, %error, "Advisory broker human takeover skipped");
            None
        }
    }
}

/// Resolves the bundled `sheprd-machine-broker` executable beside `exe`.
pub(crate) fn broker_binary_from(exe: &Path) -> Option<PathBuf> {
    let sibling = exe.parent()?.join("sheprd-machine-broker");
    sibling.is_file().then_some(sibling)
}

/// Resolves the bundled `sheprd-machine-broker` executable beside this app.
pub(crate) fn broker_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    broker_binary_from(&exe)
}

/// Resolves the bundled `SheprdVMMenuBar.app` inside `Sheprd.app/Contents/Helpers/`
/// (or beside the dev binary in `target/{debug,release}/`).
#[cfg(target_os = "macos")]
pub(crate) fn bundled_menubar_from(exe: &Path) -> Option<PathBuf> {
    if let Some(contents) = exe.parent().and_then(Path::parent) {
        let helper = contents.join("Helpers/SheprdVMMenuBar.app");
        if helper.is_dir() {
            return Some(helper);
        }
    }
    let dev = exe.parent()?.join("SheprdVMMenuBar.app");
    dev.is_dir().then_some(dev)
}

/// Detects an already-installed standalone `SheprdVMMenuBar.app` in
/// `/Applications` or `~/Applications`.
#[cfg(target_os = "macos")]
pub(crate) fn standalone_menubar_in(
    home: Option<&Path>,
    bundled: Option<&Path>,
) -> Option<PathBuf> {
    let mut candidates = vec![PathBuf::from("/Applications/SheprdVMMenuBar.app")];
    if let Some(home) = home {
        candidates.push(home.join("Applications/SheprdVMMenuBar.app"));
    }
    let bundled_canon = bundled.and_then(|path| std::fs::canonicalize(path).ok());
    candidates.into_iter().find(|candidate| {
        if !candidate.is_dir() {
            return false;
        }
        if let Some(bundled) = bundled_canon.as_ref()
            && let Ok(canon) = std::fs::canonicalize(candidate)
            && canon == *bundled
        {
            return false;
        }
        true
    })
}

/// Probes external MCP broker and macOS menu bar state. Must run off the UI thread.
pub(crate) fn probe_status() -> ExternalStatus {
    let exe = std::env::current_exe().ok();
    let broker_bin = exe.as_deref().and_then(broker_binary_from);
    #[cfg(target_os = "macos")]
    let bundled_menubar = exe.as_deref().and_then(bundled_menubar_from);
    #[cfg(not(target_os = "macos"))]
    let bundled_menubar = None;
    #[cfg(target_os = "macos")]
    let standalone_menubar = standalone_menubar_in(
        sheprd_client::local_path::home_dir().as_deref(),
        bundled_menubar.as_deref(),
    );
    #[cfg(not(target_os = "macos"))]
    let standalone_menubar = None;
    #[cfg(target_os = "macos")]
    let menubar_running = is_menubar_running();
    #[cfg(not(target_os = "macos"))]
    let menubar_running = false;
    let (broker_installed, broker_running) = probe_service_status(broker_bin.as_deref());
    let active_tokens = paths::default_tokens_path()
        .ok()
        .map(|path| count_active_tokens(&path))
        .unwrap_or(0);
    ExternalStatus {
        menubar_running,
        standalone_menubar,
        bundled_menubar,
        broker_bin,
        broker_installed,
        broker_running,
        active_tokens,
    }
}

/// Parses `installed=<bool> running=<bool> ...` printed by
/// `sheprd-machine-broker service status`.
fn parse_service_status_output(output: &str) -> Option<(bool, bool)> {
    let mut installed = None;
    let mut running = None;
    for token in output.split_whitespace() {
        if let Some(value) = token.strip_prefix("installed=") {
            installed = value.parse::<bool>().ok();
        } else if let Some(value) = token.strip_prefix("running=") {
            running = value.parse::<bool>().ok();
        }
    }
    let installed = installed?;
    let running = running?;
    Some((installed, installed && running))
}

/// Checks the actual background broker service (LaunchAgent / systemd user
/// unit) via `sheprd-machine-broker service status` so an embedded broker
/// hosted inside `SheprdVMMenuBar` is never mistaken for the installed service.
fn probe_service_status(broker_bin: Option<&Path>) -> (bool, bool) {
    if let Some(bin) = broker_bin
        && let Ok(stdout) = run_broker_command(bin, &["service", "status"])
        && let Some(parsed) = parse_service_status_output(&stdout)
    {
        return parsed;
    }
    let installed = service_definition_path().is_some_and(|path| path.is_file());
    (installed, false)
}

fn socket_accepting(socket: &Path) -> bool {
    Client::connect(socket).is_ok()
}

fn service_definition_path() -> Option<PathBuf> {
    let home = sheprd_client::local_path::home_dir()?;
    #[cfg(target_os = "macos")]
    {
        Some(
            home.join("Library")
                .join("LaunchAgents")
                .join(format!("{BROKER_MACOS_LABEL}.plist")),
        )
    }
    #[cfg(target_os = "linux")]
    {
        Some(
            home.join(".config")
                .join("systemd")
                .join("user")
                .join(BROKER_LINUX_UNIT),
        )
    }
}

#[derive(Deserialize)]
struct TokenStorePreview {
    #[serde(default)]
    tokens: Vec<TokenRecordPreview>,
}

#[derive(Deserialize)]
struct TokenRecordPreview {
    #[serde(default)]
    revoked: bool,
}

fn count_active_tokens(path: &Path) -> usize {
    let Ok(bytes) = std::fs::read(path) else {
        return 0;
    };
    let Ok(store) = serde_json::from_slice::<TokenStorePreview>(&bytes) else {
        return 0;
    };
    store.tokens.iter().filter(|token| !token.revoked).count()
}

/// Checks whether any instance of `so.pen.sheprd.vm-menubar` (standalone or
/// bundled) is already running.
#[cfg(target_os = "macos")]
pub(crate) fn is_menubar_running() -> bool {
    let apps = objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(
        &objc2_foundation::NSString::from_str(MENUBAR_BUNDLE_ID),
    );
    !apps.is_empty()
}

/// Launches `SheprdVMMenuBar.app` without creating a duplicate instance if a
/// standalone or bundled copy is already running. Must run off the UI thread.
#[cfg(target_os = "macos")]
pub(crate) fn launch_menubar() -> ControlResult<MenuBarLaunch> {
    if is_menubar_running() {
        return Ok(MenuBarLaunch::AlreadyRunning);
    }
    let exe = std::env::current_exe().ok();
    let bundled = exe.as_deref().and_then(bundled_menubar_from);
    let standalone = standalone_menubar_in(
        sheprd_client::local_path::home_dir().as_deref(),
        bundled.as_deref(),
    );
    let (target, is_standalone) = match (standalone, bundled) {
        (Some(path), _) => (path, true),
        (None, Some(path)) => (path, false),
        (None, None) => return Err(BrokerControlError::MissingMenuBarApp),
    };
    let output = sheprd_client::new_command("/usr/bin/open")
        .arg("-a")
        .arg(&target)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| BrokerControlError::Spawn {
            program: "/usr/bin/open".into(),
            source,
        })?;
    if !output.status.success() {
        return Err(BrokerControlError::CommandFailed {
            program: "/usr/bin/open".into(),
            detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(MenuBarLaunch::Launched {
        standalone: is_standalone,
    })
}

/// Politely terminates any running `so.pen.sheprd.vm-menubar` instances so
/// they release human leases cleanly. Must run off the UI thread.
#[cfg(target_os = "macos")]
pub(crate) fn stop_menubar() -> usize {
    let apps = objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(
        &objc2_foundation::NSString::from_str(MENUBAR_BUNDLE_ID),
    );
    let mut stopped = 0usize;
    for app in apps.iter() {
        if app.terminate() {
            stopped += 1;
        }
    }
    stopped
}

/// Launches `SheprdVMMenuBar.app` at startup when enabled in `[machine]`, off
/// the UI thread and without duplicating an already-running instance.
#[cfg(target_os = "macos")]
pub(crate) fn ensure_menubar_at_startup(enabled: bool, cx: &mut gpui::App) {
    if !enabled {
        return;
    }
    cx.background_executor()
        .spawn(async {
            if let Err(error) = launch_menubar() {
                tracing::debug!(%error, "Could not auto-launch SheprdVMMenuBar.app");
            }
        })
        .detach();
}

/// Installs and starts the background `sheprd-machine-broker` user service
/// listening on loopback Streamable HTTP (`127.0.0.1:7475`).
///
/// On macOS, if `SheprdVMMenuBar.app` is already running with an embedded
/// broker, stops it cleanly first and waits for the default broker socket to
/// be released so the new LaunchAgent does not hit `SocketInUse`, verifies the
/// LaunchAgent comes up, and then relaunches the menu bar so it attaches as a
/// client. Never touches VM files on disk. Must run off the UI thread.
pub(crate) fn install_broker_service() -> ControlResult<()> {
    let bin = broker_binary().ok_or(BrokerControlError::MissingBrokerBinary)?;
    #[cfg(target_os = "macos")]
    let menubar_was_running = is_menubar_running();
    #[cfg(target_os = "macos")]
    if menubar_was_running {
        stop_menubar();
        wait_for_menubar_handoff(&bin)?;
    }

    let install_result = run_broker_command(
        &bin,
        &["service", "install", "--mcp-http", DEFAULT_MCP_HTTP_ADDR],
    )
    .and_then(|_| verify_service_started(&bin));

    #[cfg(target_os = "macos")]
    if let Err(error) = install_result {
        // Avoid leaving a broken LaunchAgent in a KeepAlive restart loop.
        let _ = run_broker_command(&bin, &["service", "uninstall"]);
        if menubar_was_running {
            let _ = launch_menubar();
        }
        return Err(error);
    }
    #[cfg(not(target_os = "macos"))]
    install_result?;

    #[cfg(target_os = "macos")]
    if menubar_was_running && let Err(error) = launch_menubar() {
        tracing::debug!(
            %error,
            "Could not relaunch SheprdVMMenuBar.app after broker service install"
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn wait_for_menubar_handoff(bin: &Path) -> ControlResult<()> {
    let socket = paths::default_socket_path().ok();
    let deadline = Instant::now() + HANDOFF_STOP_TIMEOUT;
    loop {
        let app_stopped = !is_menubar_running();
        let socket_free = socket.as_deref().is_none_or(|path| !socket_accepting(path));
        if app_stopped && socket_free {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(BrokerControlError::CommandFailed {
                program: bin.display().to_string(),
                detail: "timed out waiting for SheprdVMMenuBar to release the broker socket".into(),
            });
        }
        thread::sleep(HANDOFF_STOP_POLL);
    }
}

fn verify_service_started(bin: &Path) -> ControlResult<()> {
    let socket = paths::default_socket_path().ok();
    let deadline = Instant::now() + SERVICE_START_TIMEOUT;
    loop {
        let (installed, running) = probe_service_status(Some(bin));
        let ready = socket.as_deref().is_none_or(socket_accepting);
        if installed && running && ready {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(BrokerControlError::CommandFailed {
                program: bin.display().to_string(),
                detail: "broker service installed but did not stay running on the broker socket"
                    .into(),
            });
        }
        thread::sleep(SERVICE_START_POLL);
    }
}

/// Stops and removes the background `sheprd-machine-broker` user service.
/// Never touches VM files or images on disk. Must run off the UI thread.
pub(crate) fn uninstall_broker_service() -> ControlResult<()> {
    let bin = broker_binary().ok_or(BrokerControlError::MissingBrokerBinary)?;
    run_broker_command(&bin, &["service", "uninstall"])?;
    Ok(())
}

#[derive(Deserialize)]
struct CreatedTokenJson {
    token: String,
}

/// Issues a new bearer token for the loopback HTTP MCP server via the bundled
/// broker CLI (reusing its cross-process locked `TokenStore`) and returns the
/// raw token once. Never logs the token. Must run off the UI thread.
pub(crate) fn create_bearer_token(label: &str) -> ControlResult<String> {
    let bin = broker_binary().ok_or(BrokerControlError::MissingBrokerBinary)?;
    let stdout = run_broker_command(
        &bin,
        &[
            "token", "create", "--label", label, "--kind", "agent", "--json",
        ],
    )?;
    let parsed: CreatedTokenJson =
        serde_json::from_str(&stdout).map_err(BrokerControlError::InvalidOutput)?;
    Ok(parsed.token)
}

/// Revokes all active HTTP MCP bearer tokens via the bundled broker CLI.
/// Must run off the UI thread.
pub(crate) fn revoke_all_tokens() -> ControlResult<()> {
    let bin = broker_binary().ok_or(BrokerControlError::MissingBrokerBinary)?;
    run_broker_command(&bin, &["token", "revoke-all"])?;
    Ok(())
}

fn run_broker_command(bin: &Path, args: &[&str]) -> ControlResult<String> {
    let output = sheprd_client::new_command(bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| BrokerControlError::Spawn {
            program: bin.display().to_string(),
            source,
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(BrokerControlError::CommandFailed {
            program: bin.display().to_string(),
            detail,
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Generates a copy-pasteable stdio MCP client config JSON pointing to
/// `broker_bin`.
pub(crate) fn stdio_mcp_config(broker_bin: &Path) -> String {
    let value = json!({
        "mcpServers": {
            "sheprd-vm": {
                "command": broker_bin.to_string_lossy(),
                "args": ["mcp"]
            }
        }
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_owned())
}

/// Generates a copy-pasteable loopback Streamable HTTP MCP client config JSON.
pub(crate) fn http_mcp_config(url: &str, bearer_token: &str) -> String {
    let value = json!({
        "mcpServers": {
            "sheprd-vm": {
                "type": "http",
                "url": url,
                "headers": {
                    "Authorization": format!("Bearer {bearer_token}")
                }
            }
        }
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_owned())
}

#[cfg(test)]
mod tests;
