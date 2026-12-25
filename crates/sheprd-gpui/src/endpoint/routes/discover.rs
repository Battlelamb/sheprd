//! Background discovery of alternative Local (Bonjour `_ssh._tcp`) and
//! Tailscale (`tailscale status --json`) routes for saved SSH hosts.
//! Every discovered candidate is cryptographically verified against the host's
//! trusted SSH host keys before it is ever accepted as a route.

use super::RouteSource;
use sheprd_client::RouteKind;
use std::{path::Path, time::Duration};

/// How long background Bonjour discovery listens for `_ssh._tcp.local.` peers.
const BONJOUR_WINDOW: Duration = Duration::from_secs(2);

/// One peer advertised on Tailscale or the local network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PeerHint {
    pub(crate) name: String,
    pub(crate) target: String,
    pub(crate) kind: RouteKind,
    pub(crate) source: RouteSource,
}

/// Snapshot of currently visible Tailscale and local-network SSH peers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiscoverySnapshot {
    pub(crate) peers: Vec<PeerHint>,
}

/// Discovers online Tailscale peers and local Bonjour `_ssh._tcp` hosts in
/// parallel. Blocking: call only from a background thread.
pub(crate) fn discover_peers() -> DiscoverySnapshot {
    std::thread::scope(|scope| {
        let tailscale = scope.spawn(crate::menu::devices::discover::tailscale_route_peers);
        let bonjour =
            scope.spawn(|| crate::menu::devices::discover::bonjour_route_peers(BONJOUR_WINDOW));
        let mut peers = Vec::new();
        if let Ok(found) = bonjour.join() {
            for (name, target) in found {
                peers.push(PeerHint {
                    name,
                    target,
                    kind: RouteKind::Lan,
                    source: RouteSource::LocalDiscovery,
                });
            }
        }
        if let Ok(found) = tailscale.join() {
            for (name, target) in found {
                peers.push(PeerHint {
                    name,
                    target,
                    kind: RouteKind::Tailscale,
                    source: RouteSource::TailscaleDiscovery,
                });
            }
        }
        DiscoverySnapshot { peers }
    })
}

/// One auto-discovered candidate that passed cryptographic SSH host-key
/// verification against the host's trusted keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedRoute {
    pub(crate) target: String,
    pub(crate) kind: RouteKind,
    pub(crate) source: RouteSource,
}

/// Normalizes a display label or host name to its short machine identifier for
/// matching Bonjour and Tailscale peer names (e.g. `"m4-pro-1.taile9ca9.ts.net"`
/// -> `"m4-pro-1"`, `"m4-pro-1.local"` -> `"m4-pro-1"`).
pub(crate) fn short_name(value: &str) -> Option<String> {
    let trimmed = value.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    let lowered = trimmed.to_ascii_lowercase();
    let short = lowered
        .strip_suffix(".local")
        .or_else(|| lowered.split('.').next())
        .unwrap_or(&lowered)
        .trim();
    (!short.is_empty()).then(|| short.to_owned())
}

/// Returns the peer hints in `snapshot` whose short name matches `label` or
/// `saved_target`'s host name. Pure matching only — callers must still verify
/// SSH host keys before connecting!
pub(crate) fn matching_peers<'a>(
    label: &str,
    saved_target: &str,
    snapshot: &'a DiscoverySnapshot,
) -> Vec<&'a PeerHint> {
    let label_key = short_name(label);
    let host_name = sheprd_client::target_host_name(saved_target);
    let target_key = if sheprd_client::relay_host::host_id(&host_name).is_some()
        || host_name.parse::<std::net::IpAddr>().is_ok()
    {
        None
    } else {
        short_name(&host_name)
    };
    if label_key.is_none() && target_key.is_none() {
        return Vec::new();
    }
    snapshot
        .peers
        .iter()
        .filter(|peer| {
            let peer_name = short_name(&peer.name);
            let peer_host = short_name(&sheprd_client::target_host_name(&peer.target));
            let matches = |needle: &Option<String>| {
                needle.is_some() && (peer_name == *needle || peer_host == *needle)
            };
            matches(&label_key) || matches(&target_key)
        })
        .collect()
}

/// Builds a candidate SSH target from a discovered `peer` using the user from
/// `saved_target` (when `peer.target` does not already specify one).
pub(crate) fn candidate_target(saved_user: Option<&str>, peer_target: &str) -> String {
    if peer_target.contains('@') {
        return peer_target.to_owned();
    }
    match saved_user {
        Some(user) if !user.is_empty() => format!("{user}@{peer_target}"),
        _ => peer_target.to_owned(),
    }
}

/// Finds, cryptographically verifies, and privately pins any discovered LAN or
/// Tailscale routes for a host against its locally trusted `host_keys`.
/// Fails closed if `state_dir` or the saved SSH user is unavailable, if
/// `candidate` would resolve to a different SSH user, or if pinning fails.
/// Blocking: call off the UI thread.
pub(crate) fn verify_discovered_routes(
    label: &str,
    saved_target: &str,
    saved_user: Option<&str>,
    host_keys: &[String],
    existing_targets: &[String],
    snapshot: &DiscoverySnapshot,
    state_dir: Option<&Path>,
) -> Vec<VerifiedRoute> {
    let Some(state_dir) = state_dir else {
        return Vec::new();
    };
    let resolved_user = saved_user.map(str::to_owned).or_else(|| {
        sheprd_client::resolve_destination(saved_target)
            .ok()
            .map(|destination| destination.user)
    });
    let Some(saved_user) = resolved_user.as_deref() else {
        return Vec::new();
    };
    verify_discovered_routes_with(
        label,
        saved_target,
        saved_user,
        host_keys,
        existing_targets,
        snapshot,
        |target| {
            sheprd_client::resolve_destination(target)
                .ok()
                .map(|destination| destination.user)
        },
        |target, key| sheprd_client::confirm_host_key(target, key).unwrap_or(false),
        |target, key| {
            sheprd_client::write_verified_route_known_hosts(state_dir, target, key).is_ok()
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn verify_discovered_routes_with(
    label: &str,
    saved_target: &str,
    saved_user: &str,
    host_keys: &[String],
    existing_targets: &[String],
    snapshot: &DiscoverySnapshot,
    resolve_user: impl Fn(&str) -> Option<String>,
    confirm_key: impl Fn(&str, &str) -> bool,
    pin_key: impl Fn(&str, &str) -> bool,
) -> Vec<VerifiedRoute> {
    if host_keys.is_empty() || snapshot.peers.is_empty() || saved_user.is_empty() {
        return Vec::new();
    }
    let matched = matching_peers(label, saved_target, snapshot);
    if matched.is_empty() {
        return Vec::new();
    }
    let mut verified = Vec::new();
    for peer in matched {
        let candidate = candidate_target(Some(saved_user), &peer.target);
        if existing_targets
            .iter()
            .any(|existing| existing == &candidate || same_host_port(existing, &candidate))
            || verified
                .iter()
                .any(|route: &VerifiedRoute| route.target == candidate)
        {
            continue;
        }
        // Ensure ~/.ssh/config wildcards (e.g. `Host *.local`) do not change
        // the effective SSH account for the discovered candidate.
        if resolve_user(&candidate).as_deref() != Some(saved_user) {
            continue;
        }
        // Always prove the peer cryptographically holds one of the locally
        // trusted `host_keys`, and pin ONLY that confirmed key privately so
        // another key in `~/.ssh/known_hosts` can never be accepted later.
        for key in host_keys {
            if confirm_key(&candidate, key) {
                if pin_key(&candidate, key) {
                    verified.push(VerifiedRoute {
                        target: candidate,
                        kind: peer.kind,
                        source: peer.source,
                    });
                }
                break;
            }
        }
    }
    verified
}

/// Cryptographically verifies candidate Fleet relay targets against a saved
/// host's locally trusted `host_keys` and pins each verified relay target to
/// the confirmed local key before it may be attached as a route.
pub(crate) fn verify_fleet_targets(
    pending_targets: &[String],
    saved_user: Option<&str>,
    host_keys: &[String],
    state_dir: Option<&Path>,
) -> Vec<String> {
    if pending_targets.is_empty() {
        return Vec::new();
    }
    let Some(state_dir) = state_dir else {
        log_unchecked(pending_targets, Unchecked::NoStateDir);
        return Vec::new();
    };
    let Some(saved_user) = saved_user else {
        log_unchecked(pending_targets, Unchecked::UserUnresolved);
        return Vec::new();
    };
    verify_fleet_targets_with(
        pending_targets,
        saved_user,
        host_keys,
        |target| {
            sheprd_client::resolve_destination(target)
                .ok()
                .map(|destination| destination.user)
        },
        |target, key| {
            sheprd_client::confirm_host_key(target, key).unwrap_or_else(|error| {
                tracing::warn!(
                    category = "host_route",
                    host = %sheprd_client::target_host_name(target),
                    ?error,
                    "Could not check a fleet route's host key"
                );
                false
            })
        },
        |target, key| {
            sheprd_client::write_verified_route_known_hosts(state_dir, target, key)
                .inspect_err(|error| {
                    tracing::warn!(
                        category = "host_route",
                        host = %sheprd_client::target_host_name(target),
                        ?error,
                        "Could not pin a verified fleet route's host key"
                    );
                })
                .is_ok()
        },
    )
}

/// Why fleet routes were left out before any of them was checked.
#[derive(Clone, Copy, Debug)]
enum Unchecked {
    /// No state directory to pin a verified key in.
    NoStateDir,
    /// The saved host's SSH user did not resolve.
    UserUnresolved,
    /// The saved host's SSH user is empty.
    UserEmpty,
    /// No trusted host key is known for the saved host.
    NoTrustedKey,
}

/// Logs that `targets` were left out before any of them was checked.
fn log_unchecked(targets: &[String], reason: Unchecked) {
    for target in targets {
        tracing::warn!(
            category = "host_route",
            host = %sheprd_client::target_host_name(target),
            ?reason,
            "Fleet route not checked"
        );
    }
}

pub(super) fn verify_fleet_targets_with(
    pending_targets: &[String],
    saved_user: &str,
    host_keys: &[String],
    resolve_user: impl Fn(&str) -> Option<String>,
    confirm_key: impl Fn(&str, &str) -> bool,
    pin_key: impl Fn(&str, &str) -> bool,
) -> Vec<String> {
    if pending_targets.is_empty() {
        return Vec::new();
    }
    if host_keys.is_empty() || saved_user.is_empty() {
        log_unchecked(
            pending_targets,
            if host_keys.is_empty() {
                Unchecked::NoTrustedKey
            } else {
                Unchecked::UserEmpty
            },
        );
        return Vec::new();
    }
    let mut verified = Vec::new();
    for target in pending_targets {
        if verified.contains(target) {
            continue;
        }
        let host = sheprd_client::target_host_name(target);
        let user = resolve_user(target);
        if user.as_deref() != Some(saved_user) {
            tracing::warn!(
                category = "host_route",
                %host,
                resolved = user.is_some(),
                "Fleet route dropped: its SSH user differs from the saved host's"
            );
            continue;
        }
        let Some(key) = host_keys.iter().find(|key| confirm_key(target, key)) else {
            tracing::warn!(
                category = "host_route",
                %host,
                keys = host_keys.len(),
                "Fleet route dropped: no trusted host key was proven over it"
            );
            continue;
        };
        if pin_key(target, key) {
            tracing::info!(category = "host_route", %host, "Fleet route verified");
            verified.push(target.clone());
        }
    }
    verified
}

fn same_host_port(left: &str, right: &str) -> bool {
    sheprd_client::target_host_name(left) == sheprd_client::target_host_name(right)
}
