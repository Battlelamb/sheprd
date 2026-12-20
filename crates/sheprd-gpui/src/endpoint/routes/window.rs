//! Window-level coordination for multi-route SSH endpoints: syncing Fleet
//! relay routes, draining background discovery/probe workers, applying
//! fastest-route switches, and handling manual route picks from the host menu.

use super::{
    HostRoutes, RouteProbe, RouteSelection,
    probe::{HostProbeRequest, MENU_PROBE_AGE, PROBE_INTERVAL},
};
use crate::{SheprdWindow, endpoint::Endpoint, fleet::Fleet};
use gpui::Context;
use sheprd_client::ConnectTarget;
use std::time::Instant;

impl Endpoint {
    /// Switches this SSH endpoint's live connection to another verified route
    /// target while preserving its canonical `saved` profile, identity, label,
    /// tags, theme, and kept workspaces.
    pub(crate) fn switch_route(&mut self, next_target: String) -> bool {
        let ConnectTarget::Ssh { target, session } = &self.connection.target else {
            return false;
        };
        if target == &next_target {
            return false;
        }
        let session = session.clone();
        tracing::info!(
            category = "host_route",
            id = self.id,
            from_kind = ?sheprd_client::classify_ssh_target(target),
            to_kind = ?sheprd_client::classify_ssh_target(&next_target),
            "Switching host connection route"
        );
        if let Some(routes) = &mut self.routes {
            routes.active = next_target.clone();
        }
        self.retarget(ConnectTarget::Ssh {
            target: next_target,
            session,
        });
        self.retry_at = Instant::now();
        true
    }

    /// [`Self::switch_route`] for a switch nobody asked for. Only a route whose
    /// last check answered is a fresh start; moving between routes that do not
    /// answer keeps the failed attempts, and so the relay's backoff.
    pub(in crate::endpoint) fn switch_route_unasked(&mut self, target: String) -> bool {
        let answers = self.routes.as_ref().is_some_and(|routes| {
            routes
                .candidates
                .iter()
                .any(|entry| entry.target == target && entry.probe.rtt_ms().is_some())
        });
        let attempts = self.attempts;
        let switched = self.switch_route(target);
        if switched && !answers {
            self.attempts = attempts;
        }
        switched
    }

    /// Called when an SSH connection drops or fails: marks the active route's
    /// cooldown and immediately fails over to the next fastest route when
    /// running in Auto mode.
    pub(in crate::endpoint) fn handle_route_failure(&mut self, now: Instant) {
        let auth_like = self
            .live
            .ssh_failure
            .as_ref()
            .is_some_and(sheprd_client::SshFailure::needs_user);
        let next = {
            let Some(routes) = &mut self.routes else {
                return;
            };
            let active = routes.active.clone();
            routes.record_failure(&active, auth_like, now);
            routes.choose_route(false, now)
        };
        // Failing over is another attempt at the same host, not a fresh start.
        let attempts = self.attempts;
        if let Some(target) = next
            && self.switch_route(target)
        {
            self.attempts = attempts;
        }
    }

    /// All SSH targets known for this endpoint (saved, merged, fleet, or
    /// discovered), for duplicate detection and suggestion filtering.
    pub(crate) fn all_ssh_targets(&self) -> Vec<&str> {
        if let Some(routes) = &self.routes {
            return routes
                .candidates
                .iter()
                .map(|entry| entry.target.as_str())
                .collect();
        }
        self.saved_ssh()
            .into_iter()
            .map(|(target, _)| target)
            .collect()
    }
}

impl SheprdWindow {
    /// Called after wake from sleep or a network path change: clears route
    /// failure cooldowns and triggers a fresh LAN/Tailscale discovery and ping
    /// pass across SSH endpoints.
    pub(in crate::endpoint) fn refresh_routes_after_network_change(&mut self, now: Instant) {
        for endpoint in &mut self.endpoints {
            if let Some(routes) = &mut endpoint.routes {
                routes.clear_failures();
                routes.last_probed = None;
            }
        }
        if self.can_auto_probe_routes() {
            self.route_prober.request_discovery(now, true);
        }
    }

    /// Synchronizes Fleet relay routes, drains completed route probes, switches
    /// endpoints when a faster route wins, and starts due probes off the UI
    /// thread. Returns `true` when any visible state changed.
    pub(in crate::endpoint) fn poll_host_routes(
        &mut self,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut changed = self.sync_fleet_routes(now, cx);
        let outcomes = self.route_prober.poll();
        let discovery_updated = self.route_prober.discovery_updated;
        for outcome in outcomes {
            let Some(index) = self
                .endpoints
                .iter()
                .position(|endpoint| endpoint.id == outcome.endpoint_id)
            else {
                continue;
            };
            let connected = self.endpoint_online(index);
            let endpoint = &mut self.endpoints[index];
            let Some(routes) = &mut endpoint.routes else {
                continue;
            };
            if routes.generation != outcome.generation
                || routes.saved_target != outcome.saved_target
            {
                continue;
            }
            for target in outcome.verified_fleet_targets {
                routes.add_verified_fleet_route(target);
            }
            for target in &outcome.unverified_fleet_targets {
                routes.unanswered.note(target, false, now);
            }
            for verified in outcome.verified_routes {
                routes.add_discovered(verified.target, verified.kind, verified.source);
            }
            routes.apply_probe(outcome.results, now);
            changed = true;
            if endpoint.enabled
                && !endpoint.detached
                && let Some(next) = routes.choose_route(connected, now)
                && endpoint.switch_route_unasked(next)
            {
                changed = true;
            }
        }

        if self.can_auto_probe_routes() {
            let has_ssh = self.endpoints.iter().any(|endpoint| {
                endpoint.enabled
                    && !endpoint.detached
                    && matches!(endpoint.connection.target, ConnectTarget::Ssh { .. })
            });
            if has_ssh {
                self.route_prober.request_discovery(now, false);
            }
            for endpoint in &mut self.endpoints {
                if !endpoint.enabled || endpoint.detached {
                    continue;
                }
                let saved_target = endpoint.saved_ssh().map(|(target, _)| target.to_owned());
                let id = endpoint.id.clone();
                let label = endpoint.label.clone();
                let Some(routes) = &mut endpoint.routes else {
                    continue;
                };
                let due = discovery_updated
                    || routes
                        .last_probed
                        .is_none_or(|at| now.duration_since(at) >= PROBE_INTERVAL);
                if due && !routes.probing {
                    let request = build_probe_request(id, label, saved_target, routes, now);
                    if self.route_prober.request_probe(request) {
                        routes.mark_probing();
                    }
                }
            }
        }
        let endpoints = &self.endpoints;
        self.route_prober
            .retain_endpoints(|id| endpoints.iter().any(|endpoint| endpoint.id == id));
        changed
    }

    /// Triggers a fresh discovery and ping probe for one SSH endpoint (for
    /// example when the user opens its right-click menu or clicks Re-check).
    pub(crate) fn probe_host_routes(&mut self, endpoint_id: &str, force: bool) {
        let now = Instant::now();
        let can_probe = self.can_auto_probe_routes();
        if can_probe {
            self.route_prober.request_discovery(now, force);
        }
        let Some(endpoint) = self
            .endpoints
            .iter_mut()
            .find(|endpoint| endpoint.id == endpoint_id)
        else {
            return;
        };
        let saved_target = endpoint.saved_ssh().map(|(target, _)| target.to_owned());
        let id = endpoint.id.clone();
        let label = endpoint.label.clone();
        let Some(routes) = &mut endpoint.routes else {
            return;
        };
        if force {
            routes.clear_failures();
        }
        if !can_probe || (!force && routes.freshly_checked(now, MENU_PROBE_AGE)) {
            return;
        }
        // The user is looking at the routes, so every one is checked: now, or
        // by the next round when one is already running.
        routes.unanswered.clear();
        if routes.probing {
            return;
        }
        let request = build_probe_request(id, label, saved_target, routes, now);
        if self.route_prober.request_probe(request) {
            routes.mark_probing();
        }
    }

    /// Applies the user's route selection (`Auto` or pinned `target`) from the
    /// host menu, switching the live connection immediately when needed.
    pub(crate) fn set_host_route_selection(
        &mut self,
        endpoint_id: &str,
        selection: RouteSelection,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let Some(index) = self
            .endpoints
            .iter()
            .position(|endpoint| endpoint.id == endpoint_id)
        else {
            return;
        };
        let connected = self.endpoint_online(index);
        let endpoint = &mut self.endpoints[index];
        let Some(routes) = &mut endpoint.routes else {
            return;
        };
        routes.selection = selection;
        routes.clear_failures();
        let next = match &routes.selection {
            RouteSelection::Pinned(target) => (target != &routes.active).then(|| target.clone()),
            RouteSelection::Auto => routes
                .choose_route(false, now)
                .or_else(|| routes.choose_route(connected, now)),
        };
        if let Some(target) = next {
            endpoint.switch_route(target);
        }
        cx.notify();
    }

    /// Reconciles Fleet relay candidates from [`Fleet::view`] across SSH
    /// endpoints: clears `RouteSource::Fleet` candidates when leaving a fleet
    /// or when a relay target rotates, and queues newly matching Fleet targets
    /// (matched by SSH user and claimed host-key hint) for cryptographic
    /// host-key verification on the background probe thread before admission.
    fn sync_fleet_routes(&mut self, now: Instant, cx: &Context<Self>) -> bool {
        let view = Fleet::view(cx).cloned();
        let mut changed = false;
        for endpoint in &mut self.endpoints {
            let fallback = {
                let Some(routes) = &mut endpoint.routes else {
                    continue;
                };
                let allowed: Vec<String> = view
                    .as_ref()
                    .map(|view| {
                        view.hosts
                            .iter()
                            .filter(|host| !host.held)
                            .filter_map(|host| {
                                let target = host.target.as_deref()?;
                                let already_known = routes.candidates.iter().any(|candidate| {
                                    candidate.target == target
                                        && matches!(
                                            candidate.source,
                                            super::RouteSource::Saved | super::RouteSource::Merged
                                        )
                                });
                                let matches_account_and_key = routes.ssh_user.as_deref()
                                    == Some(host.user.as_str())
                                    && crate::fleet::saved::keys_intersect(
                                        &routes.host_keys,
                                        &host.ssh_host_keys,
                                    );
                                (already_known || matches_account_and_key)
                                    .then(|| target.to_owned())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let outcome = routes.sync_fleet_candidates(&allowed);
                if outcome.candidates_changed {
                    changed = true;
                }
                if outcome.allowed_changed && !routes.pending_fleet_targets.is_empty() {
                    routes.last_probed = None;
                }
                outcome.active_removed.then(|| {
                    routes
                        .choose_route(false, now)
                        .unwrap_or_else(|| routes.saved_target.clone())
                })
            };
            if let Some(target) = fallback
                && endpoint.switch_route_unasked(target)
            {
                changed = true;
            }
        }
        changed
    }

    /// Whether background route discovery/probing is allowed for this window.
    /// Test fixtures built over explicit sockets never spawn real Bonjour,
    /// Tailscale, or TCP probes.
    fn can_auto_probe_routes(&self) -> bool {
        !cfg!(test) && self.catalog.is_live()
    }
}

/// The routes of one host to check at `now`, leaving out relay routes that
/// have not answered lately and are not due yet.
pub(super) fn build_probe_request(
    endpoint_id: String,
    label: String,
    saved_target: Option<String>,
    routes: &HostRoutes,
    now: Instant,
) -> HostProbeRequest {
    let saved_target = saved_target.unwrap_or_else(|| routes.saved_target.clone());
    HostProbeRequest {
        endpoint_id,
        label,
        saved_target,
        ssh_user: routes.ssh_user.clone(),
        generation: routes.generation,
        host_keys: routes.host_keys.clone(),
        targets: routes
            .candidates
            .iter()
            // One with no reading yet would otherwise show as being checked
            // until its turn came.
            .filter(|entry| {
                entry.probe != RouteProbe::Unreachable || routes.unanswered.due(&entry.target, now)
            })
            .map(|entry| entry.target.clone())
            .collect(),
        pending_fleet_targets: routes
            .pending_fleet_targets
            .iter()
            .filter(|target| routes.unanswered.due(target, now))
            .cloned()
            .collect(),
    }
}
