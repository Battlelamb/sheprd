//! Multi-route management for SSH hosts: deduplicating saved profiles that
//! reach the same physical machine, discovering faster local/Tailscale/relay
//! paths, and picking the most preferred working route automatically: local,
//! then relay, then Tailscale. Ping is shown, never chosen by: it jitters far
//! more on one busy Wi-Fi link than between two routes over it, and every
//! switch costs a live session its connection.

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
/// Cooldown after a first transient network failure on a route. It doubles
/// with each further one, so a route that answers probes but cannot hold a
/// connection is not tried, and left again, every few minutes.
const NETWORK_FAILURE_COOLDOWN: Duration = Duration::from_secs(30);
const MAX_NETWORK_FAILURE_COOLDOWN: Duration = Duration::from_secs(30 * 60);
/// Probes in a row a preferred route answers before a working connection
/// moves to it.
const STEADY_PROBES: u8 = 3;

/// The order automatic selection tries routes in, lowest first. A saved
/// address that is neither local, relayed, nor on a tailnet is as direct as
/// the host gets, so it comes right after the local network.
const fn preference(kind: RouteKind) -> u8 {
    match kind {
        RouteKind::Lan => 0,
        RouteKind::Ssh => 1,
        RouteKind::Relay => 2,
        RouteKind::Tailscale => 3,
    }
}

/// Where a candidate route for a host came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteSource {
    /// The canonical saved profile in `endpoints.json`.
    Saved,
    /// Another saved profile merged into this host by matching SSH host keys.
    Merged,
    /// Fleet relay route (`USER@r-ID.sheprd.invalid`), or the same machine
    /// reached directly on the local network (`USER@d-ID.sheprd.invalid`).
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
    /// Probes answered in a row, up to [`STEADY_PROBES`].
    answers: u8,
    /// Network failures since a connection over this route last held.
    failures: u8,
}

impl RouteEntry {
    fn new(target: String, kind: RouteKind, source: RouteSource) -> Self {
        Self {
            target,
            kind,
            detail: None,
            source,
            probe: RouteProbe::Unknown,
            failed_until: None,
            answers: 0,
            failures: 0,
        }
    }

    fn eligible(&self, now: Instant) -> bool {
        self.failed_until.is_none_or(|until| now >= until)
    }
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
    /// Whether the last attempt over `active` reached the host and was turned
    /// down there, as by a host without Herdr 1. Every other route leads to
    /// the same answer, so the endpoint stays on this one.
    pub(crate) answered: bool,
    /// The route in use before switches the window has not yet followed.
    switched_from: Option<String>,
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
            candidates: vec![RouteEntry::new(
                target.to_owned(),
                sheprd_client::classify_ssh_target(target),
                RouteSource::Saved,
            )],
            selection: RouteSelection::Auto,
            active: target.to_owned(),
            merged_profiles: Vec::new(),
            allowed_fleet_targets: Vec::new(),
            pending_fleet_targets: Vec::new(),
            last_probed: None,
            probing: false,
            answered: false,
            switched_from: None,
            unanswered: Default::default(),
        }
    }

    /// Makes `next` the route in use, remembering the one it replaces until
    /// the window has moved what it keeps for this host along.
    fn switch(&mut self, next: String) {
        let from = std::mem::replace(&mut self.active, next);
        self.answered = false;
        self.switched_from.get_or_insert(from);
    }

    /// The route in use before the switches since the last call, when they
    /// ended on another one.
    fn take_switch(&mut self) -> Option<String> {
        self.switched_from
            .take()
            .filter(|from| *from != self.active)
    }

    /// Whether `target` answered its last probe.
    fn reachable(&self, target: &str) -> bool {
        self.candidates
            .iter()
            .any(|entry| entry.target == target && entry.probe.rtt_ms().is_some())
    }

    /// Resets all learned routes, keys, pins, and probe state when a saved
    /// profile is edited to a different target or session.
    pub(crate) fn reset(&mut self, saved_target: &str) {
        self.generation = self.generation.wrapping_add(1);
        self.saved_target = saved_target.to_owned();
        self.ssh_user = None;
        self.host_keys.clear();
        self.candidates = vec![RouteEntry::new(
            saved_target.to_owned(),
            sheprd_client::classify_ssh_target(saved_target),
            RouteSource::Saved,
        )];
        self.selection = RouteSelection::Auto;
        self.active = saved_target.to_owned();
        self.merged_profiles.clear();
        self.allowed_fleet_targets.clear();
        self.pending_fleet_targets.clear();
        self.last_probed = None;
        self.probing = false;
        self.answered = false;
        self.switched_from = None;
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
                RouteEntry::new(
                    target.to_owned(),
                    sheprd_client::classify_ssh_target(target),
                    source,
                )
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
        // A relay route, or the same machine reached directly on the local
        // network (`USER@d-ID.sheprd.invalid`), which is preferred over it.
        let kind = sheprd_client::classify_ssh_target(&target);
        self.candidates
            .push(RouteEntry::new(target, kind, RouteSource::Fleet));
        self.sort_candidates();
        true
    }

    /// Adds a verified auto-discovered route if not already present.
    pub(crate) fn add_discovered(&mut self, target: String, kind: RouteKind, source: RouteSource) {
        if self.candidates.iter().any(|entry| entry.target == target) {
            return;
        }
        self.candidates.push(RouteEntry::new(target, kind, source));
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
                entry.answers = match result.probe {
                    RouteProbe::Reachable { .. } => (entry.answers + 1).min(STEADY_PROBES),
                    RouteProbe::Unknown | RouteProbe::Probing | RouteProbe::Unreachable => 0,
                };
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
        if let Some(entry) = self
            .candidates
            .iter_mut()
            .find(|entry| entry.target == target)
        {
            entry.answers = 0;
            let cooldown = if auth_like {
                AUTH_FAILURE_COOLDOWN
            } else {
                entry.probe = RouteProbe::Unreachable;
                let doubled = NETWORK_FAILURE_COOLDOWN * (1 << entry.failures.min(6));
                entry.failures = entry.failures.saturating_add(1);
                doubled.min(MAX_NETWORK_FAILURE_COOLDOWN)
            };
            entry.failed_until = Some(now + cooldown);
        }
    }

    /// Clears all failure cooldowns (after wake, a network coming back, or a
    /// manual re-check).
    pub(crate) fn clear_failures(&mut self) {
        for entry in &mut self.candidates {
            entry.failed_until = None;
            entry.failures = 0;
        }
    }

    /// Notes that the connection over the active route has held, so its next
    /// failure is a first one again.
    fn note_stable(&mut self) {
        let active = &self.active;
        if let Some(entry) = self
            .candidates
            .iter_mut()
            .find(|entry| entry.target == *active)
        {
            entry.failures = 0;
        }
    }

    /// Sorts candidates so reachable routes come first, then in the order
    /// automatic selection prefers them ([`preference`]).
    pub(crate) fn sort_candidates(&mut self) {
        self.candidates.sort_by(|left, right| {
            let rank = |entry: &RouteEntry| {
                let reading = match entry.probe {
                    RouteProbe::Reachable { .. } => 0u8,
                    RouteProbe::Probing => 1,
                    RouteProbe::Unknown => 2,
                    RouteProbe::Unreachable => 3,
                };
                let rtt = entry.probe.rtt_ms().unwrap_or(u32::MAX);
                (reading, preference(entry.kind), rtt)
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
    ///
    /// A `settled` endpoint, one that is connected or whose host answered,
    /// only ever moves to a route preferred over its own, once that route has
    /// answered [`STEADY_PROBES`] probes in a row. Probes failing on its own
    /// route do not move it: a busy host misses them while its connection is
    /// fine, and the connection's health pings end one that is not.
    pub(crate) fn choose_route(&self, settled: bool, now: Instant) -> Option<String> {
        if let RouteSelection::Pinned(pinned) = &self.selection
            && self.candidates.iter().any(|entry| &entry.target == pinned)
        {
            return (pinned != &self.active).then(|| pinned.clone());
        }
        if settled && let Some(active) = self.active_entry() {
            return self
                .preferred_over(active, now)
                .filter(|entry| entry.answers >= STEADY_PROBES)
                .min_by_key(|entry| (preference(entry.kind), entry.probe.rtt_ms()))
                .map(|entry| entry.target.clone());
        }

        let best = self
            .candidates
            .iter()
            .filter(|entry| entry.eligible(now) && entry.probe.rtt_ms().is_some())
            .min_by_key(|entry| (preference(entry.kind), entry.probe.rtt_ms()));
        if let Some(best) = best {
            return (best.target != self.active).then(|| best.target.clone());
        }
        // No probe succeeded yet: if the active route just failed, try any
        // other non-failed candidate so failover does not stall.
        let active_failed = self
            .active_entry()
            .is_some_and(|entry| !entry.eligible(now) || entry.probe == RouteProbe::Unreachable);
        if !active_failed {
            return None;
        }
        self.candidates
            .iter()
            .find(|entry| entry.target != self.active && entry.eligible(now))
            .map(|entry| entry.target.clone())
    }

    /// The usable routes preferred over `active` that answered their last probe.
    fn preferred_over(
        &self,
        active: &RouteEntry,
        now: Instant,
    ) -> impl Iterator<Item = &RouteEntry> {
        let current = preference(active.kind);
        self.candidates.iter().filter(move |entry| {
            entry.eligible(now)
                && entry.probe.rtt_ms().is_some()
                && preference(entry.kind) < current
        })
    }

    /// Whether a preferred route is on its way to replacing the active one, so
    /// it is worth probing again before the routine interval.
    pub(crate) fn confirming(&self, now: Instant) -> bool {
        matches!(self.selection, RouteSelection::Auto)
            && self
                .active_entry()
                .is_some_and(|active| self.preferred_over(active, now).next().is_some())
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
