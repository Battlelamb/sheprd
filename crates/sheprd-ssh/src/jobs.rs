//! Bounded background job manager driving multi-step SSH installation and
//! two-phase zero-touch phone enrollment (`enroll` + optional signed
//! `relay-enroll`) over a single authenticated SSH session.

use crate::{
    Error, Result,
    client::{self, AuthMethod, DEFAULT_CONNECT_TIMEOUT, PinnedHandler},
    keys::HostKeyInfo,
    scripts::{self, CodingAgent, PreflightInfo, RelayConfigEntry},
    target::Target,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::{
    runtime::Runtime,
    sync::{oneshot, watch},
};

const MAX_JOBS: usize = 4;
const MAX_LOG_LINES: usize = 160;
const RELAY_SIG_TIMEOUT: Duration = Duration::from_secs(45);

/// Phone identity fields sent to `sheprd-remote-control enroll` (public key only).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PhoneEnrollment {
    pub name: String,
    pub public_key: String,
}

/// Request to start an asynchronous SSH installation job.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct InstallRequest {
    pub target: Target,
    pub auth: AuthMethod,
    pub expected_host_key: String,
    pub phone: PhoneEnrollment,
    #[serde(default)]
    pub agents: Vec<CodingAgent>,
    #[serde(default)]
    pub relays: Vec<RelayConfigEntry>,
    #[serde(default)]
    pub enable_relays: bool,
}

/// Overall lifecycle phase of an SSH installation job.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallPhase {
    Connecting,
    Preflight,
    Installing,
    Enrolling,
    AwaitingRelaySignature,
    Done,
    Failed,
    Cancelled,
}

/// State of one step in the live progress checklist.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Pending,
    Running,
    Done,
    Skipped,
    Failed,
}

/// One step shown in the mobile progress sheet.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InstallStep {
    pub id: String,
    pub label: String,
    pub state: StepState,
}

/// Result returned by `sheprd-remote-control enroll` on the remote host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnrolledHost {
    pub device: String,
    pub computer: String,
    pub fingerprint: String,
    pub origins: Vec<String>,
}

/// Relay routing details returned by `sheprd-remote-control relay-enroll`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelayEnrollResult {
    pub identity: String,
    pub route: String,
    pub relays: Vec<String>,
    #[serde(default)]
    pub pins: HashMap<String, String>,
}

/// Immutable snapshot returned by [`poll_install`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InstallSnapshot {
    pub job_id: String,
    pub phase: InstallPhase,
    pub message: String,
    pub steps: Vec<InstallStep>,
    pub preflight: Option<PreflightInfo>,
    pub log_tail: Vec<String>,
    pub enrolled: Option<EnrolledHost>,
    pub relay_info: Option<RelayEnrollResult>,
    pub error: Option<String>,
    pub error_code: Option<String>,
}

struct JobEntry {
    snapshot: Mutex<InstallSnapshot>,
    cancel_tx: watch::Sender<bool>,
    relay_tx: Mutex<Option<oneshot::Sender<Option<String>>>>,
}

fn runtime() -> Result<&'static Runtime> {
    static RT: OnceLock<std::result::Result<Runtime, String>> = OnceLock::new();
    let res = RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("sheprd-ssh")
            .enable_io()
            .enable_time()
            .build()
            .map_err(|e| e.to_string())
    });
    res.as_ref().map_err(|e| Error::Internal(e.clone()))
}

fn jobs() -> &'static Mutex<HashMap<String, Arc<JobEntry>>> {
    static JOBS: OnceLock<Mutex<HashMap<String, Arc<JobEntry>>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Synchronously probes a server's SSH host key (for TOFU verification).
pub fn probe_host_key_blocking(
    host: &str,
    port: u16,
    timeout_ms: Option<u64>,
) -> Result<HostKeyInfo> {
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(15_000).clamp(1_000, 30_000));
    runtime()?.block_on(client::probe_host_key(host, port, timeout))
}

/// Starts a background SSH install job and returns its `job_id`.
pub fn start_install(request: InstallRequest) -> Result<String> {
    request.target.validate()?;
    if request.expected_host_key.trim().is_empty() {
        return Err(Error::InvalidTarget(
            "expected host key fingerprint is required".into(),
        ));
    }
    if request.phone.name.trim().is_empty() || request.phone.public_key.trim().is_empty() {
        return Err(Error::InvalidAuth(
            "phone enrollment name and public key are required".into(),
        ));
    }

    let rt = runtime()?;
    let job_id = random_job_id()?;
    let initial_steps = build_initial_steps(!request.agents.is_empty(), request.enable_relays);
    let snapshot = InstallSnapshot {
        job_id: job_id.clone(),
        phase: InstallPhase::Connecting,
        message: format!("Connecting to {}…", request.target.display_spec()),
        steps: initial_steps,
        preflight: None,
        log_tail: Vec::new(),
        enrolled: None,
        relay_info: None,
        error: None,
        error_code: None,
    };
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let (relay_tx, relay_rx) = oneshot::channel();
    let entry = Arc::new(JobEntry {
        snapshot: Mutex::new(snapshot),
        cancel_tx,
        relay_tx: Mutex::new(Some(relay_tx)),
    });

    {
        let mut map = jobs()
            .lock()
            .map_err(|_| Error::Internal("job registry poisoned".into()))?;
        // Prune finished jobs if we hit capacity.
        if map.len() >= MAX_JOBS {
            map.retain(|_, job| {
                job.snapshot
                    .lock()
                    .map(|s| !is_terminal(s.phase))
                    .unwrap_or(false)
            });
        }
        if map.len() >= MAX_JOBS {
            return Err(Error::TooManyJobs);
        }
        map.insert(job_id.clone(), Arc::clone(&entry));
    }

    rt.spawn(run_job(entry, request, cancel_rx, relay_rx));
    Ok(job_id)
}

/// Returns the latest snapshot of an SSH install job.
pub fn poll_install(job_id: &str) -> Result<InstallSnapshot> {
    let entry = {
        let map = jobs()
            .lock()
            .map_err(|_| Error::Internal("job registry poisoned".into()))?;
        map.get(job_id).cloned().ok_or(Error::JobNotFound)?
    };
    let snap = entry
        .snapshot
        .lock()
        .map_err(|_| Error::Internal("job state poisoned".into()))?
        .clone();
    Ok(snap)
}

/// Delivers the phone-signed `HostRelayRequest` JSON (or `None` to skip relay
/// enrollment) to a job paused in `InstallPhase::AwaitingRelaySignature`.
pub fn submit_relay_enroll(job_id: &str, signed_request_json: Option<String>) -> Result<()> {
    let entry = {
        let map = jobs()
            .lock()
            .map_err(|_| Error::Internal("job registry poisoned".into()))?;
        map.get(job_id).cloned().ok_or(Error::JobNotFound)?
    };
    let tx = entry
        .relay_tx
        .lock()
        .map_err(|_| Error::Internal("relay channel poisoned".into()))?
        .take();
    if let Some(tx) = tx {
        let _ = tx.send(signed_request_json);
    }
    Ok(())
}

/// Cancels a running SSH install job and removes it from the active table.
pub fn cancel_install(job_id: &str) -> Result<()> {
    let entry = {
        let mut map = jobs()
            .lock()
            .map_err(|_| Error::Internal("job registry poisoned".into()))?;
        map.remove(job_id)
    };
    if let Some(entry) = entry {
        let _ = entry.cancel_tx.send(true);
        if let Ok(mut tx) = entry.relay_tx.lock()
            && let Some(tx) = tx.take()
        {
            let _ = tx.send(None);
        }
        if let Ok(mut snap) = entry.snapshot.lock()
            && !is_terminal(snap.phase)
        {
            snap.phase = InstallPhase::Cancelled;
            snap.message = "Installation cancelled".into();
        }
    }
    Ok(())
}

fn is_terminal(phase: InstallPhase) -> bool {
    matches!(
        phase,
        InstallPhase::Done | InstallPhase::Failed | InstallPhase::Cancelled
    )
}

fn random_job_id() -> Result<String> {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes)
        .map_err(|e| Error::Internal(format!("entropy unavailable: {e}")))?;
    let mut hex = String::with_capacity(24);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn build_initial_steps(has_agents: bool, enable_relays: bool) -> Vec<InstallStep> {
    let mut steps = vec![
        InstallStep {
            id: "connect".into(),
            label: "Connect & authenticate over SSH".into(),
            state: StepState::Running,
        },
        InstallStep {
            id: "preflight".into(),
            label: "Inspect host OS & existing tools".into(),
            state: StepState::Pending,
        },
        InstallStep {
            id: "core".into(),
            label: "Install herdr-core".into(),
            state: StepState::Pending,
        },
        InstallStep {
            id: "sheprd".into(),
            label: "Download & verify Sheprd".into(),
            state: StepState::Pending,
        },
    ];
    if has_agents {
        steps.push(InstallStep {
            id: "agents".into(),
            label: "Install selected coding agents".into(),
            state: StepState::Pending,
        });
    }
    steps.push(InstallStep {
        id: "services".into(),
        label: if enable_relays {
            "Configure relays & start services".into()
        } else {
            "Start background services".into()
        },
        state: StepState::Pending,
    });
    steps.push(InstallStep {
        id: "enroll".into(),
        label: "Pair this phone".into(),
        state: StepState::Pending,
    });
    steps
}

async fn run_job(
    entry: Arc<JobEntry>,
    request: InstallRequest,
    cancel_rx: watch::Receiver<bool>,
    relay_rx: oneshot::Receiver<Option<String>>,
) {
    let mut logs = VecDeque::with_capacity(MAX_LOG_LINES);
    let outcome = execute_install(&entry, &request, &cancel_rx, relay_rx, &mut logs).await;
    if let Err(err) = outcome
        && let Ok(mut snap) = entry.snapshot.lock()
    {
        if matches!(err, Error::Cancelled) {
            snap.phase = InstallPhase::Cancelled;
            snap.message = "Installation cancelled".into();
        } else {
            snap.phase = InstallPhase::Failed;
            snap.message = err.to_string();
            snap.error = Some(err.to_string());
            snap.error_code = Some(err.code().to_owned());
            for step in &mut snap.steps {
                if step.state == StepState::Running {
                    step.state = StepState::Failed;
                }
            }
        }
    }
}

async fn execute_install(
    entry: &Arc<JobEntry>,
    request: &InstallRequest,
    cancel_rx: &watch::Receiver<bool>,
    relay_rx: oneshot::Receiver<Option<String>>,
    logs: &mut VecDeque<String>,
) -> Result<()> {
    // 1. Connect & authenticate with strict pinned host key check.
    let handle = client::connect_and_auth(
        &request.target,
        &request.auth,
        &request.expected_host_key,
        DEFAULT_CONNECT_TIMEOUT,
    )
    .await?;
    let result = run_steps_on_session(&handle, entry, request, cancel_rx, relay_rx, logs).await;
    client::disconnect(&handle).await;
    result
}

async fn run_steps_on_session(
    handle: &russh::client::Handle<PinnedHandler>,
    entry: &Arc<JobEntry>,
    request: &InstallRequest,
    cancel_rx: &watch::Receiver<bool>,
    relay_rx: oneshot::Receiver<Option<String>>,
    logs: &mut VecDeque<String>,
) -> Result<()> {
    set_step(entry, "connect", StepState::Done);
    set_phase(
        entry,
        InstallPhase::Preflight,
        "preflight",
        "Inspecting host OS and installed tools…",
    );

    // 2. Read-only preflight probe.
    let preflight_out = run_checked(
        handle,
        scripts::preflight_script(),
        None,
        entry,
        logs,
        cancel_rx,
    )
    .await?;
    let preflight = scripts::parse_preflight(&preflight_out.stdout)?;
    if !preflight.has_curl {
        return Err(Error::RemoteFailed(
            "curl is required on the remote host to download Sheprd".into(),
        ));
    }
    if !preflight.has_checksum {
        return Err(Error::RemoteFailed(
            "sha256sum or shasum is required on the remote host".into(),
        ));
    }
    if let Ok(mut snap) = entry.snapshot.lock() {
        snap.preflight = Some(preflight.clone());
    }
    push_log(
        entry,
        logs,
        &format!(
            "Detected {} ({} {}) on {}",
            preflight.os_pretty,
            preflight.os.as_str(),
            preflight.arch.as_str(),
            preflight.hostname
        ),
    );
    set_step(entry, "preflight", StepState::Done);

    // 3. Install herdr-core (idempotent, never overwrites existing).
    set_phase(
        entry,
        InstallPhase::Installing,
        "core",
        if preflight.has_core {
            "Verifying existing herdr-core…"
        } else {
            "Downloading & verifying herdr-core…"
        },
    );
    let core_script = scripts::install_core_script(preflight.os, preflight.arch)?;
    run_checked(handle, &core_script, None, entry, logs, cancel_rx).await?;
    set_step(entry, "core", StepState::Done);

    // 4. Install sheprd-remote-control + sheprd-acp using Ed25519-signed release manifests.
    set_phase(
        entry,
        InstallPhase::Installing,
        "sheprd",
        if preflight.has_app {
            "Linking existing Sheprd.app…"
        } else {
            "Verifying signed Sheprd release manifest…"
        },
    );
    install_verified_sheprd(handle, &preflight, entry, logs, cancel_rx).await?;
    set_step(entry, "sheprd", StepState::Done);

    // 5. Optional coding agents.
    if !request.agents.is_empty() {
        set_phase(
            entry,
            InstallPhase::Installing,
            "agents",
            "Installing selected coding agents…",
        );
        let agents_script =
            scripts::install_agents_script(preflight.os, preflight.arch, &request.agents);
        run_checked(handle, &agents_script, None, entry, logs, cancel_rx).await?;
        set_step(entry, "agents", StepState::Done);
    }

    // 6. Configure relays & start background services.
    set_phase(
        entry,
        InstallPhase::Installing,
        "services",
        if request.enable_relays && !request.relays.is_empty() {
            "Configuring relays & starting services…"
        } else {
            "Starting background services…"
        },
    );
    let relays = if request.enable_relays {
        request.relays.as_slice()
    } else {
        &[]
    };
    let svc_script = scripts::configure_services_script(preflight.os, relays)?;
    run_checked(handle, &svc_script, None, entry, logs, cancel_rx).await?;
    set_step(entry, "services", StepState::Done);

    // 7. Zero-touch enrollment via `sheprd-remote-control enroll`.
    set_phase(
        entry,
        InstallPhase::Enrolling,
        "enroll",
        "Enrolling this phone on the host…",
    );
    let enroll_payload = serde_json::json!({
        "name": request.phone.name,
        "public_key": request.phone.public_key,
        "via": "SSH",
    });
    let enroll_bytes = serde_json::to_vec(&enroll_payload)
        .map_err(|e| Error::Internal(format!("could not encode enroll payload: {e}")))?;
    let enroll_out = run_checked(
        handle,
        &scripts::enroll_script(preflight.os),
        Some(&enroll_bytes),
        entry,
        logs,
        cancel_rx,
    )
    .await?;
    let enrolled = parse_last_json::<EnrolledHost>(&enroll_out.stdout)?;
    if let Ok(mut snap) = entry.snapshot.lock() {
        snap.enrolled = Some(enrolled.clone());
    }

    // 8. Optional relay-enroll while SSH session is still open.
    if request.enable_relays && !request.relays.is_empty() {
        if let Ok(mut snap) = entry.snapshot.lock() {
            snap.phase = InstallPhase::AwaitingRelaySignature;
            snap.message = "Enabling encrypted relay route…".into();
        }
        let mut cancel_watch = cancel_rx.clone();
        enum RelayWait {
            Signed(String),
            Skipped,
            TimedOut,
            Closed,
        }
        let waited = tokio::select! {
            changed = cancel_watch.changed() => {
                if changed.is_ok() && *cancel_watch.borrow() {
                    return Err(Error::Cancelled);
                }
                RelayWait::Closed
            }
            res = tokio::time::timeout(RELAY_SIG_TIMEOUT, relay_rx) => match res {
                Ok(Ok(Some(json))) => RelayWait::Signed(json),
                Ok(Ok(None)) => RelayWait::Skipped,
                Ok(Err(_)) => RelayWait::Closed,
                Err(_) => RelayWait::TimedOut,
            },
        };
        match waited {
            RelayWait::Skipped => {}
            RelayWait::TimedOut => {
                return Err(Error::RemoteFailed(
                    "Timed out waiting for relay key signature. Retry, or turn off Reach Over Relays for direct-only pairing.".into(),
                ));
            }
            RelayWait::Closed => {
                return Err(Error::RemoteFailed(
                    "Relay signing was interrupted before completing. Retry, or turn off Reach Over Relays for direct-only pairing.".into(),
                ));
            }
            RelayWait::Signed(signed_json) => {
                if let Ok(mut snap) = entry.snapshot.lock() {
                    snap.phase = InstallPhase::Enrolling;
                    snap.message = "Registering relay keys on host…".into();
                }
                let relay_out = run_checked(
                    handle,
                    &scripts::relay_enroll_script(preflight.os),
                    Some(signed_json.as_bytes()),
                    entry,
                    logs,
                    cancel_rx,
                )
                .await
                .map_err(|e| {
                    Error::RemoteFailed(format!(
                        "Could not enable relays: {e}. Retry, or turn off Reach Over Relays for direct-only pairing."
                    ))
                })?;
                let parsed = parse_relay_enroll_outcome(&relay_out.stdout)?;
                if let Ok(mut snap) = entry.snapshot.lock() {
                    snap.relay_info = Some(parsed);
                }
            }
        }
    }

    set_step(entry, "enroll", StepState::Done);
    if let Ok(mut snap) = entry.snapshot.lock() {
        snap.phase = InstallPhase::Done;
        snap.message = format!("Paired with {}", enrolled.computer);
    }
    Ok(())
}

async fn run_checked(
    handle: &russh::client::Handle<PinnedHandler>,
    script: &str,
    stdin_data: Option<&[u8]>,
    entry: &Arc<JobEntry>,
    logs: &mut VecDeque<String>,
    cancel_rx: &watch::Receiver<bool>,
) -> Result<client::ExecOutput> {
    let out = client::exec_script(
        handle,
        script,
        stdin_data,
        |line| push_log(entry, logs, line),
        cancel_rx.clone(),
    )
    .await?;
    if out.exit_code != 0 {
        let detail = out
            .stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .or_else(|| out.stdout.lines().rev().find(|l| !l.trim().is_empty()))
            .unwrap_or("remote command exited with an error")
            .trim();
        return Err(Error::RemoteFailed(format!(
            "{detail} (exit {})",
            out.exit_code
        )));
    }
    Ok(out)
}

fn parse_last_json<T: serde::de::DeserializeOwned>(stdout: &str) -> Result<T> {
    for line in stdout.lines().rev() {
        let trimmed = line.trim();
        if trimmed.starts_with('{')
            && let Ok(parsed) = serde_json::from_str::<T>(trimmed)
        {
            return Ok(parsed);
        }
    }
    serde_json::from_str::<T>(stdout.trim())
        .map_err(|e| Error::RemoteFailed(format!("unexpected enroll response: {e}")))
}

async fn install_verified_sheprd(
    handle: &russh::client::Handle<PinnedHandler>,
    preflight: &PreflightInfo,
    entry: &Arc<JobEntry>,
    logs: &mut VecDeque<String>,
    cancel_rx: &watch::Receiver<bool>,
) -> Result<()> {
    let key_hex = crate::manifest::release_public_key_hex();
    match preflight.os {
        scripts::RemoteOs::Macos => {
            if preflight.has_app {
                let script = scripts::link_existing_macos_app_script();
                run_checked(handle, &script, None, entry, logs, cancel_rx).await?;
                return Ok(());
            }
            let fetch = scripts::fetch_release_manifest_script(
                "update-manifest.json",
                "update-manifest.sig",
            );
            let out = run_checked_quiet(handle, &fetch, cancel_rx).await?;
            let asset = crate::manifest::verify_fetched_manifest_asset(
                &out.stdout,
                crate::manifest::SCHEMA_UPDATE,
                "universal-apple-darwin",
                None,
                key_hex,
            )?;
            push_log(
                entry,
                logs,
                &format!(
                    "Verified Ed25519 release signature for Sheprd {} (macOS)",
                    asset.version
                ),
            );
            set_phase(
                entry,
                InstallPhase::Installing,
                "sheprd",
                &format!("Downloading verified Sheprd {}…", asset.version),
            );
            let install = scripts::install_verified_sheprd_macos_script(&asset);
            run_checked(handle, &install, None, entry, logs, cancel_rx).await?;
            Ok(())
        }
        scripts::RemoteOs::Linux => {
            let target = preflight.arch.linux_musl_target();
            let fetch =
                scripts::fetch_release_manifest_script("host-manifest.json", "host-manifest.sig");
            let out = run_checked_quiet(handle, &fetch, cancel_rx).await?;
            let daemon_asset = crate::manifest::verify_fetched_manifest_asset(
                &out.stdout,
                crate::manifest::SCHEMA_HOST_DAEMON,
                target,
                None,
                key_hex,
            )?;
            push_log(
                entry,
                logs,
                &format!(
                    "Verified Ed25519 release signature for Sheprd {} ({target})",
                    daemon_asset.version
                ),
            );
            set_phase(
                entry,
                InstallPhase::Installing,
                "sheprd",
                &format!("Downloading verified Sheprd {}…", daemon_asset.version),
            );
            let daemon_script = scripts::install_verified_sheprd_linux_daemon_script(&daemon_asset);
            run_checked(handle, &daemon_script, None, entry, logs, cancel_rx).await?;

            let chat_fetch = scripts::fetch_linux_chat_manifest_script(&daemon_asset.version);
            let chat_out = run_checked_quiet(handle, &chat_fetch, cancel_rx).await?;
            let chat_asset = crate::manifest::verify_fetched_manifest_asset(
                &chat_out.stdout,
                crate::manifest::SCHEMA_HOST_CHAT,
                target,
                Some(&daemon_asset.version),
                key_hex,
            )?;
            push_log(
                entry,
                logs,
                &format!(
                    "Verified Ed25519 signature for sheprd-acp {} ({target})",
                    chat_asset.version
                ),
            );
            let acp_script = scripts::install_verified_sheprd_linux_acp_script(&chat_asset, target);
            run_checked(handle, &acp_script, None, entry, logs, cancel_rx).await?;
            Ok(())
        }
    }
}

async fn run_checked_quiet(
    handle: &russh::client::Handle<PinnedHandler>,
    script: &str,
    cancel_rx: &watch::Receiver<bool>,
) -> Result<client::ExecOutput> {
    let out = client::exec_script(handle, script, None, |_| {}, cancel_rx.clone()).await?;
    if out.exit_code != 0 {
        let detail = out
            .stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("remote command exited with an error")
            .trim();
        return Err(Error::RemoteFailed(format!(
            "{detail} (exit {})",
            out.exit_code
        )));
    }
    Ok(out)
}

fn parse_relay_enroll_outcome(stdout: &str) -> Result<RelayEnrollResult> {
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case", tag = "outcome")]
    enum Outcome {
        Relayed {
            identity: String,
            route: String,
            relays: Vec<String>,
            #[serde(default)]
            pins: HashMap<String, String>,
        },
        Failed {
            reason: String,
        },
        #[serde(other)]
        Other,
    }
    let parsed = parse_last_json::<Outcome>(stdout).map_err(|e| {
        Error::RemoteFailed(format!(
            "Unexpected relay enrollment response: {e}. Retry, or turn off Reach Over Relays for direct-only pairing."
        ))
    })?;
    match parsed {
        Outcome::Relayed {
            identity,
            route,
            relays,
            pins,
        } => Ok(RelayEnrollResult {
            identity,
            route,
            relays,
            pins,
        }),
        Outcome::Failed { reason } => Err(Error::RemoteFailed(format!(
            "Could not enable relays: {reason}. Retry, or turn off Reach Over Relays for direct-only pairing."
        ))),
        Outcome::Other => Err(Error::RemoteFailed(
            "Host did not complete relay enrollment. Retry, or turn off Reach Over Relays for direct-only pairing.".into(),
        )),
    }
}

fn set_step(entry: &Arc<JobEntry>, id: &str, state: StepState) {
    if let Ok(mut snap) = entry.snapshot.lock() {
        for step in &mut snap.steps {
            if step.id == id {
                step.state = state;
            }
        }
    }
}

fn set_phase(entry: &Arc<JobEntry>, phase: InstallPhase, step_id: &str, message: &str) {
    if let Ok(mut snap) = entry.snapshot.lock() {
        snap.phase = phase;
        snap.message = message.to_owned();
        for step in &mut snap.steps {
            if step.id == step_id {
                step.state = StepState::Running;
            }
        }
    }
}

fn push_log(entry: &Arc<JobEntry>, logs: &mut VecDeque<String>, line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    if logs.len() >= MAX_LOG_LINES {
        logs.pop_front();
    }
    logs.push_back(trimmed.chars().take(300).collect());
    if let Ok(mut snap) = entry.snapshot.lock() {
        snap.log_tail = logs.iter().cloned().collect();
    }
}
