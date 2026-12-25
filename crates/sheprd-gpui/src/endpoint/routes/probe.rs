//! Non-blocking background coordinator for route discovery and parallel ping
//! probing across SSH endpoints. The UI thread only submits requests and drains
//! finished probe outcomes via `try_recv`.

use super::{
    ProbeResult, RouteProbe,
    discover::{
        DiscoverySnapshot, VerifiedRoute, discover_peers, verify_discovered_routes,
        verify_fleet_targets,
    },
    duration_to_rtt_ms,
};
use sheprd_client::{RouteKind, RouteProbeOutcome};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

/// How often background peer discovery refreshes when nothing changes.
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// How often an endpoint re-probes its routes while connected.
pub(crate) const PROBE_INTERVAL: Duration = Duration::from_secs(3 * 60);
/// How often it does while a preferred route is proving itself.
pub(crate) const CONFIRM_INTERVAL: Duration = Duration::from_secs(30);
/// Minimum age before opening the host right-click menu starts a fresh probe.
pub(crate) const MENU_PROBE_AGE: Duration = Duration::from_secs(10);
/// Per-route probe timeout for direct TCP+SSH banner checks.
const DIRECT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Per-route probe timeout for relay-connect+SSH banner checks.
const RELAY_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Work submitted for one SSH endpoint to discover and ping all of its routes.
#[derive(Clone, Debug)]
pub(crate) struct HostProbeRequest {
    pub(crate) endpoint_id: String,
    pub(crate) label: String,
    pub(crate) saved_target: String,
    pub(crate) ssh_user: Option<String>,
    pub(crate) generation: u64,
    pub(crate) host_keys: Vec<String>,
    pub(crate) targets: Vec<String>,
    pub(crate) pending_fleet_targets: Vec<String>,
}

/// Completed discovery + ping results for one SSH endpoint.
#[derive(Clone, Debug)]
pub(crate) struct HostProbeOutcome {
    pub(crate) endpoint_id: String,
    pub(crate) saved_target: String,
    pub(crate) generation: u64,
    pub(crate) verified_fleet_targets: Vec<String>,
    /// Fleet relay targets checked without proving the host's key.
    pub(crate) unverified_fleet_targets: Vec<String>,
    pub(crate) verified_routes: Vec<VerifiedRoute>,
    pub(crate) results: Vec<ProbeResult>,
}

/// Owned by `SheprdWindow` to run route discovery and per-host ping probes off
/// the UI thread without ever blocking rendering or input.
#[derive(Default)]
pub(crate) struct RouteProber {
    discovery: Option<mpsc::Receiver<DiscoverySnapshot>>,
    last_discovery: Option<Instant>,
    pub(crate) peers: DiscoverySnapshot,
    /// One in-flight probe channel per endpoint ID.
    in_flight: HashMap<String, mpsc::Receiver<HostProbeOutcome>>,
    /// Set to true whenever a fresh discovery snapshot arrives so endpoints
    /// re-check for newly visible LAN/Tailscale peers.
    pub(crate) discovery_updated: bool,
}

impl RouteProber {
    /// Starts a background LAN + Tailscale peer scan unless one is already
    /// running (or `force` is false and the last scan is still fresh).
    pub(crate) fn request_discovery(&mut self, now: Instant, force: bool) {
        if self.discovery.is_some() {
            return;
        }
        if !force
            && self
                .last_discovery
                .is_some_and(|at| now.duration_since(at) < DISCOVERY_INTERVAL)
        {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("sheprd-route-discover".into())
            .spawn(move || {
                let _ = tx.send(discover_peers());
            })
            .is_ok()
        {
            self.discovery = Some(rx);
            self.last_discovery = Some(now);
        }
    }

    /// Starts a background discovery verification + parallel ping probe for one
    /// endpoint unless a probe for that endpoint is already running.
    pub(crate) fn request_probe(&mut self, request: HostProbeRequest) -> bool {
        if self.in_flight.contains_key(&request.endpoint_id) {
            return false;
        }
        let peers = self.peers.clone();
        let state_dir = crate::preferences::state_dir();
        let id = request.endpoint_id.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("sheprd-route-probe".into())
            .spawn(move || {
                let outcome = run_host_probe(request, &peers, state_dir);
                let _ = tx.send(outcome);
            })
            .is_ok()
        {
            self.in_flight.insert(id, rx);
            true
        } else {
            false
        }
    }

    /// Non-blocking drain of finished discovery and per-host probe workers.
    pub(crate) fn poll(&mut self) -> Vec<HostProbeOutcome> {
        self.discovery_updated = false;
        if let Some(rx) = &self.discovery {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.discovery = None;
                    if snapshot != self.peers {
                        self.peers = snapshot;
                        self.discovery_updated = true;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.discovery = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut done = Vec::new();
        let mut finished_ids = Vec::new();
        for (id, rx) in &self.in_flight {
            match rx.try_recv() {
                Ok(outcome) => {
                    done.push(outcome);
                    finished_ids.push(id.clone());
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    finished_ids.push(id.clone());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        for id in finished_ids {
            self.in_flight.remove(&id);
        }
        done
    }

    /// Drops any in-flight probe entry for `endpoint_id` (e.g. after the
    /// saved profile's target was edited).
    pub(crate) fn cancel(&mut self, endpoint_id: &str) {
        self.in_flight.remove(endpoint_id);
    }

    /// Drops any in-flight probe entries for endpoints no longer in the window.
    pub(crate) fn retain_endpoints(&mut self, keep: impl Fn(&str) -> bool) {
        self.in_flight.retain(|id, _| keep(id));
    }
}

fn run_host_probe(
    request: HostProbeRequest,
    peers: &DiscoverySnapshot,
    state_dir: Option<PathBuf>,
) -> HostProbeOutcome {
    let mut host_keys = request.host_keys;
    let from_profile = host_keys.len();
    if host_keys.is_empty() {
        match sheprd_client::known_host_keys(&request.saved_target) {
            Ok(keys) => {
                for key in keys {
                    if !host_keys.contains(&key) {
                        host_keys.push(key);
                    }
                }
            }
            Err(error) if !request.pending_fleet_targets.is_empty() => tracing::warn!(
                category = "host_route",
                id = request.endpoint_id,
                ?error,
                "Could not read the saved host's known host keys"
            ),
            Err(_) => {}
        }
    }
    if !request.pending_fleet_targets.is_empty() {
        tracing::info!(
            category = "host_route",
            id = request.endpoint_id,
            pending = request.pending_fleet_targets.len(),
            from_profile,
            host_keys = host_keys.len(),
            "Checking fleet routes"
        );
    }
    let ssh_user = request.ssh_user.or_else(|| {
        sheprd_client::resolve_destination(&request.saved_target)
            .ok()
            .map(|destination| destination.user)
    });
    let verified_fleet_targets = verify_fleet_targets(
        &request.pending_fleet_targets,
        ssh_user.as_deref(),
        &host_keys,
        state_dir.as_deref(),
    );
    let mut unverified_fleet_targets = request.pending_fleet_targets;
    unverified_fleet_targets.retain(|target| !verified_fleet_targets.contains(target));
    let verified_routes = verify_discovered_routes(
        &request.label,
        &request.saved_target,
        ssh_user.as_deref(),
        &host_keys,
        &request.targets,
        peers,
        state_dir.as_deref(),
    );
    let mut all_targets = request.targets;
    for target in &verified_fleet_targets {
        if !all_targets.contains(target) {
            all_targets.push(target.clone());
        }
    }
    for route in &verified_routes {
        if !all_targets.contains(&route.target) {
            all_targets.push(route.target.clone());
        }
    }
    let results = probe_targets_parallel(&all_targets);
    HostProbeOutcome {
        endpoint_id: request.endpoint_id,
        saved_target: request.saved_target,
        generation: request.generation,
        verified_fleet_targets,
        unverified_fleet_targets,
        verified_routes,
        results,
    }
}

fn probe_targets_parallel(targets: &[String]) -> Vec<ProbeResult> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|target| {
                scope.spawn(move || {
                    let kind = sheprd_client::classify_ssh_target(target);
                    let timeout = if kind == RouteKind::Relay {
                        RELAY_PROBE_TIMEOUT
                    } else {
                        DIRECT_PROBE_TIMEOUT
                    };
                    let probe = match sheprd_client::probe_ssh_route_rtt(target, timeout) {
                        RouteProbeOutcome::Reachable(rtt) => RouteProbe::Reachable {
                            rtt_ms: duration_to_rtt_ms(rtt),
                        },
                        RouteProbeOutcome::Unreachable => RouteProbe::Unreachable,
                        RouteProbeOutcome::Unsupported => RouteProbe::Unknown,
                    };
                    let detail = (kind == RouteKind::Relay)
                        .then(|| sheprd_client::relay_region(target))
                        .flatten();
                    ProbeResult {
                        target: target.clone(),
                        probe,
                        detail,
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    })
}
