//! Web shares in the hub: which listeners take browsers, the DNS-01
//! values served for their hosts, and browsers' dials. A browser proves
//! nothing, so its dials are counted apart: per route against
//! `max_web_sessions_per_route`, never against the room its owner's
//! devices use, and per address against the same session limit dialers
//! have, under their own rate.

use super::{Hub, Incoming, NO_KEY, Pending, Slot, Unclaimed, Waiting, busy::BusyReason};
use crate::{
    RouteId, SessionId,
    bucket::Outcome,
    hub::DialRefusal,
    metrics::Gauge,
    web_share::{AcmeValue, HostLabel, Zone},
    wire::Status,
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};

/// How long the relay serves a DNS-01 value: long enough for a CA to check
/// it from several places, short enough that a stale one goes on its own.
pub const ACME_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// Rolling window over which distinct hosts publishing a DNS-01 challenge
/// count against [`crate::Limits::max_acme_hosts_per_week`]. Matches Let's
/// Encrypt's 7-day registered-domain issuance window.
pub const ACME_HOST_WINDOW: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Questions one address may ask the web zone's DNS a minute. A public
/// resolver asks for many users, so this is generous; answers are small,
/// so the server amplifies little.
pub const LOOKUPS_PER_MINUTE: u32 = 6_000;

/// Rolling weekly budget of distinct hosts allowed to publish a DNS-01
/// challenge through this relay, so listener churn cannot exhaust the zone's
/// shared CA issuance limit.
#[derive(Debug, Default)]
pub(crate) struct AcmeHosts {
    first_seen: HashMap<HostLabel, (Instant, std::net::IpAddr)>,
}

impl AcmeHosts {
    /// Returns whether `host` may publish a DNS-01 challenge at `now` under
    /// `limit`, recording it on first admission within [`ACME_HOST_WINDOW`].
    pub(crate) fn allow(
        &mut self,
        host: HostLabel,
        now: Instant,
        limit: usize,
        address: std::net::IpAddr,
    ) -> bool {
        let source = crate::bucket::source_key(address);
        self.first_seen
            .retain(|_, (first, _)| now.saturating_duration_since(*first) < ACME_HOST_WINDOW);
        if self.first_seen.contains_key(&host) {
            return true;
        }
        if self.first_seen.len() >= limit
            || self
                .first_seen
                .values()
                .filter(|(_, owner)| *owner == source)
                .count()
                >= (limit / 4).max(2)
        {
            return false;
        }
        self.first_seen.insert(host, (now, source));
        true
    }
}

impl Hub {
    /// The zone web shares are reached under, when the relay offers them.
    #[must_use]
    pub fn web_zone(&self) -> Option<&Zone> {
        self.web_zone.as_ref()
    }

    /// Turns web shares on or off for `route`'s listener `generation`.
    /// Turning them off ends its browsers' sessions and forgets its
    /// DNS-01 value.
    pub(super) fn set_web(&self, route: RouteId, generation: u64, on: bool) -> Status {
        if self.web_zone.is_none() {
            return Status::Unsupported;
        }
        let host = HostLabel::of(&route);
        let mut guard = self.state();
        let state = &mut *guard;
        // Two routes with one 80-bit label: never in practice, and refused
        // rather than letting one reach the other's browsers.
        if on
            && state
                .web_hosts
                .get(&host)
                .is_some_and(|held| *held != route)
        {
            return Status::Busy;
        }
        let Some(listener) = state.listeners.get_mut(&route) else {
            return Status::Offline;
        };
        if listener.generation != generation {
            return Status::Offline;
        }
        if on && !listener.web {
            let source = crate::bucket::source_key(listener.address);
            let used = state
                .web_hosts
                .values()
                .filter_map(|route| state.listeners.get(route))
                .filter(|l| crate::bucket::source_key(l.address) == source)
                .count();
            let limit = self.limits.max_web_hosts;
            if state.web_hosts.len() >= limit || used >= (limit / 4).max(2) {
                return Status::Busy;
            }
        }
        let Some(listener) = state.listeners.get_mut(&route) else {
            return Status::Offline;
        };
        listener.web = on;
        if on {
            state.web_hosts.insert(host, route);
            return Status::Ok;
        }
        listener.acme = None;
        // Only this route's mapping: a label another route holds stays.
        if state.web_hosts.get(&host) == Some(&route) {
            state.web_hosts.remove(&host);
        }
        state.end_web_sessions(&route);
        Status::Ok
    }

    /// Sets or clears the DNS-01 value served for `route`'s host, which
    /// needs web shares on.
    pub(super) fn set_acme(
        &self,
        route: RouteId,
        generation: u64,
        value: Option<AcmeValue>,
    ) -> Status {
        if self.web_zone.is_none() {
            return Status::Unsupported;
        }
        let mut guard = self.state();
        let state = &mut *guard;
        let Some(listener) = state.listeners.get_mut(&route) else {
            return Status::Offline;
        };
        if listener.generation != generation || !listener.web {
            return Status::Offline;
        }
        let Some(value) = value else {
            listener.acme = None;
            return Status::Ok;
        };
        let now = Instant::now();
        let host = HostLabel::of(&route);
        if !state.acme_hosts.allow(
            host,
            now,
            self.limits.max_acme_hosts_per_week,
            listener.address,
        ) {
            return Status::Busy;
        }
        listener.acme = Some((value, now));
        Status::Ok
    }

    /// The route whose listener takes browsers for `host`, if any.
    #[must_use]
    pub fn web_route(&self, host: &HostLabel) -> Option<RouteId> {
        let state = self.state();
        let route = *state.web_hosts.get(host)?;
        state
            .listeners
            .get(&route)
            .is_some_and(|listener| listener.web)
            .then_some(route)
    }

    /// The DNS-01 value to serve for `host`, while it is fresh.
    #[must_use]
    pub fn acme_value(&self, host: &HostLabel) -> Option<AcmeValue> {
        let state = self.state();
        let route = state.web_hosts.get(host)?;
        let listener = state.listeners.get(route).filter(|listener| listener.web)?;
        let (value, set) = listener.acme?;
        (set.elapsed() < ACME_LIFETIME).then_some(value)
    }

    /// Whether `address` may ask the web zone's DNS another question over
    /// UDP now. Its source may be forged, so being over it only sends the
    /// asker to TCP (`dns`).
    pub fn allow_lookup(&self, address: std::net::IpAddr) -> Outcome {
        self.lookups.check(address)
    }

    /// The same over TCP, whose address is proven, from its own allowance:
    /// a UDP flood forged in a resolver's name cannot spend it.
    pub fn allow_tcp_lookup(&self, address: std::net::IpAddr) -> Outcome {
        self.tcp_lookups.check(address)
    }

    /// Whether `address` may open another connection to a web share now.
    pub fn allow_visit(&self, address: std::net::IpAddr) -> Outcome {
        self.visits.check(address)
    }

    /// Tells `route`'s listener that a browser at `visitor` reached one of
    /// its web shares, holding a slot for it, unless the listener takes no
    /// browsers or has as many as it may.
    pub fn web_dial(
        self: &Arc<Self>,
        route: RouteId,
        visitor: SocketAddr,
    ) -> crate::Result<Result<Waiting, DialRefusal>> {
        let session = SessionId::random()?;
        let (accepted, receiver) = oneshot::channel();
        let mut guard = self.state();
        let state = &mut *guard;
        let Some(listener) = state
            .listeners
            .get_mut(&route)
            .filter(|listener| listener.web)
        else {
            return Ok(Err(DialRefusal::Offline));
        };
        let incoming = listener.incoming.clone();
        let listener_address = listener.address;
        // A multiplexed listener (QUIC) shares one `shared_streams` budget
        // between its listen stream, its devices' dials, and browsers. Reserve
        // room for the listen stream and all `max_sessions_per_route` devices
        // so anonymous visitors cannot starve paired phones of streams.
        // WebSocket listeners accept each session on its own socket and leave
        // `shared_streams` unset.
        let web_limit = match listener.shared_streams {
            Some(streams) => self.limits.max_web_sessions_per_route.min(
                streams
                    .saturating_sub(1)
                    .saturating_sub(self.limits.max_sessions_per_route),
            ),
            None => self.limits.max_web_sessions_per_route,
        };
        if state.web_on_route.get(&route) >= web_limit {
            drop(guard);
            return Ok(Err(self.busy(BusyReason::PerRouteLimit)));
        }
        if state.slots >= self.limits.max_sessions {
            drop(guard);
            return Ok(Err(self.busy(BusyReason::TotalSessionLimit)));
        }
        // Cap per-route visit churn as well as concurrency so distributed
        // short-lived connections cannot flood one computer with TLS handshakes.
        if !listener.allow_web_visit() {
            drop(guard);
            return Ok(Err(self.busy(BusyReason::PerRouteLimit)));
        }
        let dialer = visitor.ip();
        if !state
            .dialers
            .try_add(dialer, self.limits.max_sessions_per_ip)
        {
            drop(guard);
            return Ok(Err(self.busy(BusyReason::PerDialerAddressLimit)));
        }
        let dial = Incoming {
            key: NO_KEY,
            session,
            visitor: Some(visitor),
        };
        if let Err(error) = incoming.try_send(dial) {
            state.dialers.remove(dialer);
            drop(guard);
            let reason = match error {
                mpsc::error::TrySendError::Full(_) => BusyReason::ListenerQueueFull,
                mpsc::error::TrySendError::Closed(_) => BusyReason::ListenerUnavailable,
            };
            return Ok(Err(self.busy(reason)));
        }
        state.pending.insert(session, Pending { accepted });
        state.web_on_route.add(route);
        state.slots += 1;
        self.metrics.raise(Gauge::Pending);
        drop(guard);
        Ok(Ok(Waiting {
            accepted: receiver,
            pending: Unclaimed::new(Arc::clone(self), session),
            slot: Slot::web(Arc::clone(self), route, (dialer, listener_address)),
        }))
    }
}
