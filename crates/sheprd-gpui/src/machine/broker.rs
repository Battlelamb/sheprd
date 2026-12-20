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
    protocol::{Owner, OwnerKind},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        LazyLock, Mutex, PoisonError,
        mpsc::{self, SyncSender},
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
const CONNECT_WRITE_TIMEOUT: Duration = Duration::from_millis(300);
const CONNECT_READ_TIMEOUT: Duration = Duration::from_millis(500);
const NOTIFY_QUEUE_CAPACITY: usize = 32;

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
    pub(crate) fn has_menubar_app(&self) -> bool {
        self.standalone_menubar.is_some() || self.bundled_menubar.is_some()
    }
}

enum Notice {
    Interact(String),
    Lifecycle(String),
}

static INTERACT_THROTTLE: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);

static NOTIFY_TX: LazyLock<Option<SyncSender<Notice>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::sync_channel::<Notice>(NOTIFY_QUEUE_CAPACITY);
    let spawn = thread::Builder::new()
        .name("sheprd-broker-advisory".into())
        .spawn(move || {
            while let Ok(notice) = rx.recv() {
                let (machine, ttl) = match notice {
                    Notice::Interact(machine) => (machine, INTERACTION_TTL_SECONDS),
                    Notice::Lifecycle(machine) => (machine, LIFECYCLE_TTL_SECONDS),
                };
                if let Ok(socket) = paths::default_socket_path() {
                    preempt_on_socket(&socket, &machine, ttl);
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
    if let Some(tx) = NOTIFY_TX.as_ref() {
        let _ = tx.try_send(Notice::Lifecycle(name.as_str().to_owned()));
    }
}

/// Blocking, bounded (<= 500 ms) best-effort preemption of any external MCP
/// driver lease on `name` prior to destructive lifecycle work (such as VM
/// deletion). Must be called off the UI thread; silent no-op if the broker is
/// not running.
pub(crate) fn preempt_before_lifecycle(name: &Name) {
    if let Ok(socket) = paths::default_socket_path() {
        preempt_on_socket(&socket, name.as_str(), LIFECYCLE_TTL_SECONDS);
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

fn sheprd_human_owner() -> Owner {
    Owner::new("sheprd-ui", "Sheprd.app", OwnerKind::Human).unwrap_or(Owner {
        id: "sheprd-ui".into(),
        label: "Sheprd.app".into(),
        kind: OwnerKind::Human,
    })
}

/// Connects to `socket` with tight timeouts and issues a human `TakeOver` for
/// `machine` so any external MCP client holding a driver lease is preempted.
/// Silent no-op when the socket is absent or unreachable.
fn preempt_on_socket(socket: &Path, machine: &str, ttl_seconds: u64) {
    let Ok(mut client) = Client::connect(socket) else {
        return;
    };
    let _ = client.set_timeouts(CONNECT_WRITE_TIMEOUT, CONNECT_READ_TIMEOUT);
    if let Err(error) = client.take_over(machine, sheprd_human_owner(), Some(ttl_seconds)) {
        tracing::debug!(machine, %error, "Advisory broker human takeover skipped");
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
    let broker_installed = service_definition_path().is_some_and(|path| path.is_file());
    let broker_running = paths::default_socket_path()
        .ok()
        .is_some_and(|socket| Client::connect(socket).is_ok());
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
/// listening on loopback Streamable HTTP (`127.0.0.1:7475`). Never touches VM
/// files on disk. Must run off the UI thread.
pub(crate) fn install_broker_service() -> ControlResult<()> {
    let bin = broker_binary().ok_or(BrokerControlError::MissingBrokerBinary)?;
    run_broker_command(
        &bin,
        &["service", "install", "--mcp-http", DEFAULT_MCP_HTTP_ADDR],
    )?;
    Ok(())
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
