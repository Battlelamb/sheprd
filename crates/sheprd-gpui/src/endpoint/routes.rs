//! Multi-route management for SSH hosts: deduplicating saved profiles that
//! reach the same physical machine, discovering faster local/Tailscale/relay
//! paths, measuring ping latencies, and picking the fastest working route
//! automatically (with hysteresis so live sessions never flip-flop).

pub(crate) mod dedup;
pub(crate) mod discover;
pub(crate) mod probe;
mod unanswered;
mod window;

use crate::i18n::fl;
use sheprd_client::RouteKind;
use sheprd_control_protocol::protocol::app::{HostRouteInfo, RouteCandidateInfo};
use std::time::{Duration, Instant};

/// Cooldown after an auth or host-key failure on an auto-selected route so
/// Sheprd immediately falls back instead of retrying a key-less path.
const AUTH_FAILURE_COOLDOWN: Duration = Duration::from_secs(10 * 60);
/// Cooldown after a transient network failure on a route.
const NETWORK_FAILURE_COOLDOWN: Duration = Duration::from_secs(30);
/// Minimum absolute latency reduction (ms) before switching a healthy live
/// session to a non-LAN/non-relay-upgrade route.
const UPGRADE_MIN_DELTA_MS: u32 = 20;
/// Thresholds for upgrading a live remote session to a true local LAN route.
const LAN_UPGRADE_MAX_MS: u32 = 5;
const LAN_UPGRADE_MIN_ACTIVE_MS: u32 = 15;

/// Where a candidate route for a host came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteSource {
    /// The canonical saved profile in `endpoints.json`.
    Saved,
    /// Another saved profile merged into this host by matching SSH host keys.
    Merged,
    /// Fleet relay route (`USER@r-ID.sheprd.invalid`).
    Fleet,
    /// Auto-discovered over local Bonjour (`_ssh._tcp`) and verified by host key.
    LocalDiscovery,
    /// Auto-discovered over Tailscale (`tailscale status`) and verified by host key.
    TailscaleDiscovery,
}

/// Latest ping/reachability reading for a route.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RouteProbe {
    #[default]
    Unknown,
    Probing,
    Reachable {
        rtt_ms: u32,
    },
    Unreachable,
}

impl RouteProbe {
    pub(crate) fn rtt_ms(self) -> Option<u32> {
        match self {
            Self::Reachable { rtt_ms } => Some(rtt_ms),
            Self::Unknown | Self::Probing | Self::Unreachable => None,
        }
    }

    pub(crate) const fn status_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Probing => "probing",
            Self::Reachable { .. } => "reachable",
            Self::Unreachable => "unreachable",
        }
    }
}

/// User's transport selection for a host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum RouteSelection {
    #[default]
    Auto,
    Pinned(String),
}

/// An additional `endpoints.json` profile collapsed into the same host row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergedProfile {
    pub(crate) id: String,
    pub(crate) target: String,
    pub(crate) session: String,
    pub(crate) enabled: bool,
}

/// One transport route to a remote SSH host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RouteEntry {
    pub(crate) target: String,
    pub(crate) kind: RouteKind,
    /// Short transport detail, e.g. relay region `"fra1"`.
    pub(crate) detail: Option<String>,
    pub(crate) source: RouteSource,
    pub(crate) probe: RouteProbe,
    /// Skip this route for automatic selection until this instant.
    pub(crate) failed_until: Option<Instant>,
}

/// One probed target's result returned from a background probe worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProbeResult {
    pub(crate) target: String,
    pub(crate) probe: RouteProbe,
    pub(crate) detail: Option<String>,
}

/// Summary of reconciling an endpoint's Fleet route candidates against the
/// current `Fleet::view`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FleetSyncOutcome {
    /// Whether the visible `candidates` list changed.
    pub(crate) candidates_changed: bool,
    /// Whether the currently active route was a Fleet route that was removed.
    pub(crate) active_removed: bool,
    /// Whether the set of matching Fleet relay targets changed (e.g. a new
    /// Fleet host appeared and needs cryptographic host-key verification).
    pub(crate) allowed_changed: bool,
}

/// All transport routes, host keys, and selection policy for one SSH endpoint.
#[derive(Clone, Debug)]
pub(crate) struct HostRoutes {
    /// Canonical saved profile target in `endpoints.json`.
    pub(crate) saved_target: String,
    /// Effective SSH login user resolved via `ssh -G` for `saved_target`.
    pub(crate) ssh_user: Option<String>,
    /// Incremented whenever the saved profile is edited so in-flight probe
    /// outcomes from the previous host are discarded.
    pub(crate) generation: u64,
    /// Locally trusted SSH host keys (`TYPE BASE64`) from the user's own saved
    /// profile(s). Never populated from untrusted Fleet peer claims.
    pub(crate) host_keys: Vec<String>,
    /// Candidate routes, deduplicated by target string.
    pub(crate) candidates: Vec<RouteEntry>,
    pub(crate) selection: RouteSelection,
    /// Target currently wired into `endpoint.connection.target`.
    pub(crate) active: String,
    /// Additional catalog profiles merged into this single host row.
    pub(crate) merged_profiles: Vec<MergedProfile>,
    /// Current Fleet relay targets matching this host's user and key hint.
    pub(crate) allowed_fleet_targets: Vec<String>,
    /// Subset of `allowed_fleet_targets` waiting for cryptographic host-key
    /// confirmation before admission into `candidates`.
    pub(crate) pending_fleet_targets: Vec<String>,
    pub(crate) last_probed: Option<Instant>,
    pub(crate) probing: bool,
    /// Relay routes whose last checks went unanswered, checked less often.
    pub(crate) unanswered: unanswered::Unanswered,
}

impl HostRoutes {
    pub(crate) fn new(target: &str) -> Self {
        Self {
            saved_target: target.to_owned(),
            ssh_user: None,
            generation: 0,
            host_keys: Vec::new(),
            candidates: vec![RouteEntry {
                target: target.to_owned(),
                kind: sheprd_client::classify_ssh_target(target),
                detail: None,
                source: RouteSource::Saved,
                probe: RouteProbe::Unknown,
                failed_until: None,
            }],
            selection: RouteSelection::Auto,
            active: target.to_owned(),
            merged_profiles: Vec::new(),
            allowed_fleet_targets: Vec::new(),
            pending_fleet_targets: Vec::new(),
            last_probed: None,
            probing: false,
            unanswered: Default::default(),
        }
    }

    /// Resets all learned routes, keys, pins, and probe state when a saved
    /// profile is edited to a different target or session.
    pub(crate) fn reset(&mut self, saved_target: &str) {
        self.generation = self.generation.wrapping_add(1);
        self.saved_target = saved_target.to_owned();
        self.ssh_user = None;
        self.host_keys.clear();
        self.candidates = vec![RouteEntry {
            target: saved_target.to_owned(),
            kind: sheprd_client::classify_ssh_target(saved_target),
            detail: None,
            source: RouteSource::Saved,
            probe: RouteProbe::Unknown,
            failed_until: None,
        }];
        self.selection = RouteSelection::Auto;
        self.active = saved_target.to_owned();
        self.merged_profiles.clear();
        self.allowed_fleet_targets.clear();
        self.pending_fleet_targets.clear();
        self.last_probed = None;
        self.probing = false;
        self.unanswered.clear();
    }

    /// Reconciles the saved canonical target, resolved SSH user, locally
    /// trusted host keys, and merged catalog profiles while preserving
    /// existing probe results, failure cooldowns, verified routes, and user
    /// pin when the canonical target has not changed.
    pub(crate) fn sync_catalog(
        &mut self,
        saved_target: &str,
        ssh_user: Option<String>,
        host_keys: Vec<String>,
        merged_profiles: Vec<MergedProfile>,
    ) {
        if self.saved_target != saved_target {
            self.reset(saved_target);
        }
        self.ssh_user = ssh_user;
        self.host_keys = host_keys;
        self.merged_profiles = merged_profiles;
        // Retain verified discovered and fleet routes, rebuild saved + merged set.
        let mut kept: Vec<RouteEntry> = std::mem::take(&mut self.candidates);
        let mut take_existing = |target: &str, source: RouteSource| {
            if let Some(pos) = kept.iter().position(|entry| entry.target == target) {
                let mut entry = kept.remove(pos);
                entry.source = source;
                entry
            } else {
                RouteEntry {
                    target: target.to_owned(),
                    kind: sheprd_client::classify_ssh_target(target),
                    detail: None,
                    source,
                    probe: RouteProbe::Unknown,
                    failed_until: None,
                }
            }
        };
        let mut next = vec![take_existing(saved_target, RouteSource::Saved)];
        for merged in &self.merged_profiles {
            if !next.iter().any(|entry| entry.target == merged.target) {
                next.push(take_existing(&merged.target, RouteSource::Merged));
            }
        }
        for entry in kept {
            if matches!(
                entry.source,
                RouteSource::Fleet | RouteSource::LocalDiscovery | RouteSource::TailscaleDiscovery
            ) && !next.iter().any(|existing| existing.target == entry.target)
            {
                next.push(entry);
            }
        }
        self.candidates = next;
        if !self
            .candidates
            .iter()
            .any(|entry| entry.target == self.active)
        {
            self.active = saved_target.to_owned();
        }
        if let RouteSelection::Pinned(pinned) = &self.selection
            && !self.candidates.iter().any(|entry| &entry.target == pinned)
        {
            self.selection = RouteSelection::Auto;
        }
        self.sort_candidates();
    }

    /// Reconciles the set of Fleet relay targets currently matching this host.
    /// Immediately prunes any `RouteSource::Fleet` candidates no longer in
    /// `allowed_targets` (e.g. after leaving a fleet or when a relay route
    /// rotates), and queues newly seen Fleet targets in `pending_fleet_targets`
    /// so the background probe worker cryptographically verifies them against
    /// `self.host_keys` before admission. Never adds Fleet-claimed keys to
    /// `self.host_keys`.
    pub(crate) fn sync_fleet_candidates(&mut self, allowed_targets: &[String]) -> FleetSyncOutcome {
        let allowed_changed = self.allowed_fleet_targets != allowed_targets;
        self.allowed_fleet_targets = allowed_targets.to_vec();

        let before_len = self.candidates.len();
        self.candidates.retain(|entry| {
            entry.source != RouteSource::Fleet || allowed_targets.contains(&entry.target)
        });
        let candidates_changed = self.candidates.len() != before_len;

        if let RouteSelection::Pinned(pinned) = &self.selection
            && !self.candidates.iter().any(|entry| &entry.target == pinned)
        {
            self.selection = RouteSelection::Auto;
        }
        let active_removed = !self
            .candidates
            .iter()
            .any(|entry| entry.target == self.active);

        self.pending_fleet_targets = allowed_targets
            .iter()
            .filter(|target| !self.candidates.iter().any(|entry| &entry.target == *target))
            .cloned()
            .collect();

        FleetSyncOutcome {
            candidates_changed,
            active_removed,
            allowed_changed,
        }
    }

    /// Admits a Fleet relay target that passed cryptographic host-key
    /// verification against `self.host_keys` and was privately pinned, if it
    /// is still present in `self.allowed_fleet_targets`.
    pub(crate) fn add_verified_fleet_route(&mut self, target: String) -> bool {
        self.pending_fleet_targets.retain(|item| item != &target);
        if !self.allowed_fleet_targets.contains(&target)
            || self.candidates.iter().any(|entry| entry.target == target)
        {
            return false;
        }
        self.candidates.push(RouteEntry {
            target,
            kind: RouteKind::Relay,
            detail: None,
            source: RouteSource::Fleet,
            probe: RouteProbe::Unknown,
            failed_until: None,
        });
        self.sort_candidates();
        true
    }

    /// Adds a verified auto-discovered route if not already present.
    pub(crate) fn add_discovered(&mut self, target: String, kind: RouteKind, source: RouteSource) {
        if self.candidates.iter().any(|entry| entry.target == target) {
            return;
        }
        self.candidates.push(RouteEntry {
            target,
            kind,
            detail: None,
            source,
            probe: RouteProbe::Unknown,
            failed_until: None,
        });
        self.sort_candidates();
    }

    /// Marks every candidate as currently probing (without erasing a previous
    /// reachable reading on the active route until new results arrive).
    pub(crate) fn mark_probing(&mut self) {
        self.probing = true;
        for entry in &mut self.candidates {
            if entry.probe == RouteProbe::Unknown {
                entry.probe = RouteProbe::Probing;
            }
        }
    }

    /// Applies completed probe readings from a background worker.
    pub(crate) fn apply_probe(&mut self, results: Vec<ProbeResult>, now: Instant) {
        self.probing = false;
        self.last_probed = Some(now);
        for result in results {
            if sheprd_client::classify_ssh_target(&result.target) == RouteKind::Relay {
                let answered = result.probe != RouteProbe::Unreachable;
                self.unanswered.note(&result.target, answered, now);
            }
            if let Some(entry) = self
                .candidates
                .iter_mut()
                .find(|entry| entry.target == result.target)
            {
                entry.probe = result.probe;
                if result.detail.is_some() {
                    entry.detail = result.detail;
                }
            }
        }
        self.sort_candidates();
    }

    /// Records a connection failure on `target` so auto-selection immediately
    /// skips to another route instead of looping on a broken path.
    pub(crate) fn record_failure(&mut self, target: &str, auth_like: bool, now: Instant) {
        let cooldown = if auth_like {
            AUTH_FAILURE_COOLDOWN
        } else {
            NETWORK_FAILURE_COOLDOWN
        };
        if let Some(entry) = self
            .candidates
            .iter_mut()
            .find(|entry| entry.target == target)
        {
            entry.failed_until = Some(now + cooldown);
            if !auth_like {
                entry.probe = RouteProbe::Unreachable;
            }
        }
    }

    /// Clears all failure cooldowns (after wake, network change, or manual re-check).
    pub(crate) fn clear_failures(&mut self) {
        for entry in &mut self.candidates {
            entry.failed_until = None;
        }
    }

    /// Sorts candidates so the fastest reachable routes come first, then by
    /// transport locality (`Lan < Tailscale < Ssh < Relay`).
    pub(crate) fn sort_candidates(&mut self) {
        self.candidates.sort_by(|left, right| {
            let rank = |entry: &RouteEntry| match entry.probe {
                RouteProbe::Reachable { rtt_ms } => (0u8, rtt_ms, entry.kind),
                RouteProbe::Probing => (1, u32::MAX, entry.kind),
                RouteProbe::Unknown => (2, u32::MAX, entry.kind),
                RouteProbe::Unreachable => (3, u32::MAX, entry.kind),
            };
            rank(left)
                .cmp(&rank(right))
                .then_with(|| left.target.cmp(&right.target))
        });
    }

    /// The route currently active on this endpoint.
    pub(crate) fn active_entry(&self) -> Option<&RouteEntry> {
        self.candidates
            .iter()
            .find(|entry| entry.target == self.active)
    }

    /// Picks the target this endpoint should switch to right now, or `None` to
    /// stay on `self.active`.
    pub(crate) fn choose_route(&self, connected: bool, now: Instant) -> Option<String> {
        if let RouteSelection::Pinned(pinned) = &self.selection
            && self.candidates.iter().any(|entry| &entry.target == pinned)
        {
            return (pinned != &self.active).then(|| pinned.clone());
        }
        let eligible = |entry: &RouteEntry| entry.failed_until.is_none_or(|until| now >= until);
        let best_reachable = self
            .candidates
            .iter()
            .filter(|entry| eligible(entry))
            .filter_map(|entry| {
                let rtt = entry.probe.rtt_ms()?;
                Some((entry, rtt))
            })
            .min_by_key(|(entry, rtt)| (*rtt, entry.kind));

        if !connected {
            if let Some((best, _)) = best_reachable {
                return (best.target != self.active).then(|| best.target.clone());
            }
            // No probe succeeded yet: if the active route just failed, try any
            // other non-failed candidate so failover does not stall.
            let active_failed = self
                .active_entry()
                .is_some_and(|entry| !eligible(entry) || entry.probe == RouteProbe::Unreachable);
            if active_failed
                && let Some(fallback) = self
                    .candidates
                    .iter()
                    .find(|entry| entry.target != self.active && eligible(entry))
            {
                return Some(fallback.target.clone());
            }
            return None;
        }

        let (best, best_rtt) = best_reachable?;
        if best.target == self.active {
            return None;
        }
        let Some(active) = self.active_entry() else {
            return Some(best.target.clone());
        };
        if !eligible(active) || active.probe == RouteProbe::Unreachable {
            return Some(best.target.clone());
        }
        let active_rtt = active.probe.rtt_ms()?;
        should_upgrade(active.kind, active_rtt, best.kind, best_rtt).then(|| best.target.clone())
    }

    /// Short human-readable summary of the currently used transport and ping
    /// (e.g. `"Local · 1 ms"`, `"Tailscale · 8 ms"`, `"Relay (fra1) · 45 ms"`).
    pub(crate) fn active_badge(&self) -> String {
        let Some(entry) = self.active_entry() else {
            return route_kind_label(sheprd_client::classify_ssh_target(&self.active), None);
        };
        let label = route_kind_label(entry.kind, entry.detail.as_deref());
        match entry.probe.rtt_ms() {
            Some(rtt) => fl!("host-menu-route-badge-ping", route = label, ms = rtt),
            None => label,
        }
    }

    /// Structured route state for `sheprd hosts` / `sheprd status`.
    pub(crate) fn to_protocol_info(&self) -> (HostRouteInfo, Vec<RouteCandidateInfo>) {
        let active = self.active_entry();
        let kind = active
            .map(|entry| entry.kind)
            .unwrap_or_else(|| sheprd_client::classify_ssh_target(&self.active));
        let route = HostRouteInfo {
            kind: kind.as_str().to_owned(),
            target: self.active.clone(),
            auto: matches!(self.selection, RouteSelection::Auto),
            rtt_ms: active.and_then(|entry| entry.probe.rtt_ms()),
            detail: active.and_then(|entry| entry.detail.clone()),
        };
        let routes = self
            .candidates
            .iter()
            .map(|entry| RouteCandidateInfo {
                kind: entry.kind.as_str().to_owned(),
                target: entry.target.clone(),
                active: entry.target == self.active,
                status: entry.probe.status_str().to_owned(),
                rtt_ms: entry.probe.rtt_ms(),
                detail: entry.detail.clone(),
            })
            .collect();
        (route, routes)
    }
}

/// Whether an already-connected live session should switch from `active` to
/// `best`: avoids flip-flopping between similar-latency links while promptly
/// upgrading off Relay or onto a much faster path.
pub(crate) fn should_upgrade(
    active_kind: RouteKind,
    active_rtt: u32,
    best_kind: RouteKind,
    best_rtt: u32,
) -> bool {
    if best_rtt >= active_rtt {
        return false;
    }
    if active_kind == RouteKind::Relay && best_kind != RouteKind::Relay {
        return true;
    }
    if best_kind == RouteKind::Lan
        && active_kind != RouteKind::Lan
        && best_rtt <= LAN_UPGRADE_MAX_MS
        && active_rtt >= LAN_UPGRADE_MIN_ACTIVE_MS
    {
        return true;
    }
    active_rtt.saturating_sub(best_rtt) >= UPGRADE_MIN_DELTA_MS
        && best_rtt.saturating_mul(2) <= active_rtt
}

/// Localized human label for a route kind and optional detail (such as relay
/// region `"fra1"`).
pub(crate) fn route_kind_label(kind: RouteKind, detail: Option<&str>) -> String {
    match kind {
        RouteKind::Lan => fl!("host-menu-route-kind-lan"),
        RouteKind::Tailscale => fl!("host-menu-route-kind-tailscale"),
        RouteKind::Ssh => fl!("host-menu-route-kind-ssh"),
        RouteKind::Relay => match detail {
            Some(region) if !region.is_empty() => {
                fl!("host-menu-route-kind-relay-region", region = region)
            }
            _ => fl!("host-menu-route-kind-relay"),
        },
    }
}

/// Converts a measured `Duration` into whole milliseconds (at least `1` when
/// reachable so a sub-millisecond LAN ping never reads `0 ms`).
pub(crate) fn duration_to_rtt_ms(duration: Duration) -> u32 {
    let millis = duration.as_millis();
    u32::try_from(millis).unwrap_or(u32::MAX).max(1)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
