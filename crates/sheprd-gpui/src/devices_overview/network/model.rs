//! Prepared topology model for the Devices overview's Network tab: this
//! computer, configured Sheprd relays, connected & fleet hosts, paired phones,
//! and the typed edges linking them. Built strictly from state already in
//! memory; performs no I/O.

use super::{Device, Link, Route};
use crate::{
    config::remote::{Relay, relay_address},
    remote::Health,
};
use sheprd_remote_control::control::{
    Device as RemoteDevice, RelayState,
    fleet::{HostKind, HostView, Kind, View as FleetView},
};
use std::collections::{BTreeMap, HashSet};

/// Stable key identifying a node in the topology canvas and detail lists.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum NodeKey {
    This,
    Relay(String),
    Host(String),
    Phone(String),
}

/// How this computer participates in a fleet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LocalFleetRole {
    None,
    Member { fleet_short: String },
    SharedHost { fleet_short: String },
}

/// Summary of this computer (Tier 1 anchor node).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThisNode {
    pub label: String,
    pub daemon_running: bool,
    pub fleet: LocalFleetRole,
    pub is_anchor: bool,
    pub agents_working: usize,
    pub agents_total: usize,
    pub listening_relays: usize,
}

/// Live standing of a configured or peer-referenced Sheprd relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RelayStanding {
    Listening(Option<u32>),
    Standby,
    Connecting,
    Failed(String),
    Off,
}

impl RelayStanding {
    pub(crate) fn is_listening(&self) -> bool {
        matches!(self, Self::Listening(_))
    }

    pub(crate) fn is_standby(&self) -> bool {
        matches!(self, Self::Standby)
    }

    pub(crate) fn rtt_ms(&self) -> Option<u32> {
        match self {
            Self::Listening(rtt) => *rtt,
            _ => None,
        }
    }
}

/// A Sheprd relay node in the middle tier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RelayNode {
    /// Canonical endpoint address used for deduplication and edge matching.
    pub id: String,
    /// Human-readable label (configured name or host portion of the URL).
    pub label: String,
    pub endpoint: String,
    pub state: RelayStanding,
    pub private: bool,
    /// Host node IDs referencing this relay.
    pub host_ids: Vec<String>,
}

/// How a remote host relates to this computer's fleet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FleetRole {
    None,
    Member {
        online: bool,
        tunneled: bool,
        anchor: bool,
        follow_parent: bool,
        follows_me: bool,
    },
    SharedSheprd,
    SharedAgent,
}

impl FleetRole {
    pub(crate) fn in_fleet(&self) -> bool {
        !matches!(self, Self::None)
    }
}

/// A connected or fleet-known host in the bottom tier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostNode {
    pub id: String,
    /// Sidebar endpoint ID when the window has an endpoint for this host.
    pub endpoint_id: Option<String>,
    pub label: String,
    pub address: String,
    pub route: Route,
    pub link: Link,
    pub fleet: FleetRole,
    /// Canonical relay IDs this host can be reached through.
    pub relays: Vec<String>,
    /// Canonical relay ID reported by the daemon as actively or recently
    /// carrying the tunnel to this host, when known.
    pub active_relay: Option<String>,
    /// True when the host's primary route does not hop through a Sheprd relay.
    pub direct: bool,
    pub agents_working: usize,
    pub agents_total: usize,
    pub grants: usize,
    pub held: bool,
    pub flagged: bool,
}

/// A paired mobile device (or fleet phone member).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PhoneNode {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub in_fleet: bool,
    pub via: Option<String>,
}

/// Visual and semantic kind of a topology connection edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeKind {
    Direct,
    RelayTunnel,
    FleetLink,
    Standby,
    Offline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Edge {
    pub from: NodeKey,
    pub to: NodeKey,
    pub kind: EdgeKind,
}

/// Complete snapshot rendered by the Network and Pairing tabs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NetworkSnapshot {
    pub this: ThisNode,
    pub relays: Vec<RelayNode>,
    pub hosts: Vec<HostNode>,
    pub phones: Vec<PhoneNode>,
    pub fleet_members_total: usize,
    pub fleet_online_total: usize,
    pub fleet_pending_ops: usize,
    pub pending_joins: usize,
}

impl NetworkSnapshot {
    /// Builds a topology snapshot from the window's live endpoints, fleet view,
    /// remote control daemon health/devices, configured relays, and search query.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        devices: &[Device],
        fleet: Option<&FleetView>,
        proven_hosts: &BTreeMap<String, String>,
        health: &Health,
        remote_devices: Option<&[RemoteDevice]>,
        config_relays: &[Relay],
        pending_joins: usize,
        query: &str,
        fallback_this_label: String,
    ) -> Self {
        let mut relay_map = collect_relays(config_relays, health, fleet);
        let listening_ids: Vec<String> = relay_map
            .values()
            .filter(|relay| relay.state.is_listening())
            .map(|relay| relay.id.clone())
            .collect();
        let all_relay_ids: Vec<String> = relay_map.keys().cloned().collect();

        let (mut hosts, matched_fleet_hosts) = collect_endpoint_hosts(
            devices,
            fleet,
            proven_hosts,
            &listening_ids,
            &all_relay_ids,
            &relay_map,
        );
        if let Some(view) = fleet {
            append_unmatched_fleet_hosts(
                &mut hosts,
                view,
                &matched_fleet_hosts,
                &relay_map,
                &all_relay_ids,
            );
        }

        let mut phones = collect_phones(remote_devices, fleet);

        // Apply search query to hosts, phones, and relays so the header search
        // narrows the Network tab consistently with the table view.
        let query = query.trim();
        if !query.is_empty() {
            let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
            hosts.retain(|host| {
                let relay_labels: Vec<&str> = host
                    .relays
                    .iter()
                    .filter_map(|id| relay_map.get(id).map(|r| r.label.as_str()))
                    .collect();
                words.iter().all(|word| {
                    host.label.to_lowercase().contains(word)
                        || host.address.to_lowercase().contains(word)
                        || relay_labels
                            .iter()
                            .any(|label| label.to_lowercase().contains(word))
                })
            });
            phones.retain(|phone| {
                words.iter().all(|word| {
                    phone.name.to_lowercase().contains(word)
                        || phone
                            .via
                            .as_deref()
                            .is_some_and(|via| via.to_lowercase().contains(word))
                })
            });
            let kept_relays: HashSet<&str> = hosts
                .iter()
                .flat_map(|host| host.relays.iter().map(String::as_str))
                .collect();
            relay_map.retain(|id, relay| {
                kept_relays.contains(id.as_str())
                    || words.iter().all(|word| {
                        relay.label.to_lowercase().contains(word)
                            || relay.endpoint.to_lowercase().contains(word)
                    })
            });
        }

        // Populate each relay's bridged host list in display order.
        for host in &hosts {
            for relay_id in &host.relays {
                if let Some(relay) = relay_map.get_mut(relay_id) {
                    relay.host_ids.push(host.id.clone());
                }
            }
        }

        let mut relays: Vec<RelayNode> = relay_map.into_values().collect();
        relays.sort_by(|a, b| {
            relay_sort_rank(&a.state)
                .cmp(&relay_sort_rank(&b.state))
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });

        let listening_relays = relays.iter().filter(|r| r.state.is_listening()).count();
        let this_device = devices.iter().find(|device| device.route == Route::This);
        let this_label = this_device
            .map(|device| safe_name(&device.label))
            .or_else(|| match health {
                Health::Running(status) if !status.computer.is_empty() => {
                    Some(safe_name(&status.computer))
                }
                _ => None,
            })
            .unwrap_or_else(|| safe_name(&fallback_this_label));

        let local_fleet = match fleet {
            Some(view) => {
                let short = short_id(&view.fleet);
                if view.members.iter().any(|member| member.id == view.me) {
                    LocalFleetRole::Member { fleet_short: short }
                } else if view.hosted.is_some() {
                    LocalFleetRole::SharedHost { fleet_short: short }
                } else {
                    LocalFleetRole::None
                }
            }
            None => LocalFleetRole::None,
        };

        let is_anchor = fleet.is_some_and(|view| view.anchor.as_deref() == Some(view.me.as_str()));
        let this = ThisNode {
            label: this_label,
            daemon_running: matches!(health, Health::Running(_)),
            fleet: local_fleet,
            is_anchor,
            agents_working: this_device.map_or(0, |device| device.tally.working),
            agents_total: this_device.map_or(0, |device| device.tally.total()),
            listening_relays,
        };

        Self {
            this,
            relays,
            hosts,
            phones,
            fleet_members_total: fleet.map_or(0, |view| view.members.len()),
            fleet_online_total: fleet.map_or(0, |view| view.online.len()),
            fleet_pending_ops: fleet.map_or(0, |view| view.pending),
            pending_joins,
        }
    }

    /// Count shown on the Network tab pill: connected hosts + connected phones.
    pub(crate) fn online_peer_count(&self) -> usize {
        let hosts = self
            .hosts
            .iter()
            .filter(|host| host.link == Link::Online)
            .count();
        let phones = self.phones.iter().filter(|phone| phone.connected).count();
        hosts + phones
    }

    /// Relays visible given the `show_standby` toggle.
    pub(crate) fn visible_relays(&self, show_standby: bool) -> Vec<&RelayNode> {
        self.relays
            .iter()
            .filter(|relay| show_standby || !relay.state.is_standby())
            .collect()
    }

    /// Directed topology edges to paint for the current visibility toggles.
    pub(crate) fn edges(&self, show_fleet: bool, show_standby: bool) -> Vec<Edge> {
        let mut edges = Vec::new();
        let visible_relays: HashSet<&str> = self
            .visible_relays(show_standby)
            .into_iter()
            .map(|relay| relay.id.as_str())
            .collect();

        // Tier 1 -> Tier 2: This computer to each visible relay.
        for relay in self.visible_relays(show_standby) {
            let kind = match &relay.state {
                RelayStanding::Listening(_) => EdgeKind::RelayTunnel,
                RelayStanding::Standby | RelayStanding::Connecting | RelayStanding::Off => {
                    EdgeKind::Standby
                }
                RelayStanding::Failed(_) => EdgeKind::Offline,
            };
            edges.push(Edge {
                from: NodeKey::This,
                to: NodeKey::Relay(relay.id.clone()),
                kind,
            });
        }

        // Phones -> primary listening relay (if available) or direct to This.
        let primary_relay = self
            .relays
            .iter()
            .find(|relay| relay.state.is_listening() && visible_relays.contains(relay.id.as_str()))
            .map(|relay| relay.id.clone());
        for phone in &self.phones {
            let (to, kind) = match &primary_relay {
                Some(relay_id) => (
                    NodeKey::Relay(relay_id.clone()),
                    if phone.connected {
                        EdgeKind::RelayTunnel
                    } else {
                        EdgeKind::Standby
                    },
                ),
                None => (
                    NodeKey::This,
                    if phone.connected {
                        EdgeKind::Direct
                    } else {
                        EdgeKind::Standby
                    },
                ),
            };
            edges.push(Edge {
                from: NodeKey::Phone(phone.id.clone()),
                to,
                kind,
            });
        }

        // Tier 1 / Tier 2 -> Tier 3: Direct paths and Relay hops to each host.
        for host in &self.hosts {
            let host_key = NodeKey::Host(host.id.clone());
            if host.direct {
                let kind = match host.link {
                    Link::Online | Link::Connecting => EdgeKind::Direct,
                    Link::Offline => EdgeKind::Offline,
                    Link::Disabled => EdgeKind::Standby,
                };
                edges.push(Edge {
                    from: NodeKey::This,
                    to: host_key.clone(),
                    kind,
                });
            }

            let active_relay = host
                .active_relay
                .as_deref()
                .filter(|id| visible_relays.contains(id));
            // A direct host keeps its direct edge as primary; any relay links
            // (fleet sync or fallback) render as secondary standby edges so a
            // direct SSH host is never misrepresented as relay-only.
            let mut assigned_primary = host.direct;
            for relay_id in &host.relays {
                if !visible_relays.contains(relay_id.as_str()) {
                    continue;
                }
                let is_active = !host.direct && active_relay == Some(relay_id.as_str());
                let is_listening = self
                    .relays
                    .iter()
                    .find(|relay| relay.id == *relay_id)
                    .is_some_and(|relay| relay.state.is_listening());
                let kind = if is_active {
                    assigned_primary = true;
                    match host.link {
                        Link::Online | Link::Connecting => EdgeKind::RelayTunnel,
                        Link::Offline => EdgeKind::Offline,
                        Link::Disabled => EdgeKind::Standby,
                    }
                } else if !host.direct
                    && active_relay.is_none()
                    && !assigned_primary
                    && is_listening
                {
                    assigned_primary = true;
                    match host.link {
                        Link::Online | Link::Connecting => EdgeKind::RelayTunnel,
                        Link::Offline => EdgeKind::Offline,
                        Link::Disabled => EdgeKind::Standby,
                    }
                } else if !host.direct && active_relay.is_none() && !assigned_primary {
                    assigned_primary = true;
                    match host.link {
                        Link::Offline => EdgeKind::Offline,
                        _ => EdgeKind::Standby,
                    }
                } else if show_standby {
                    EdgeKind::Standby
                } else {
                    continue;
                };
                edges.push(Edge {
                    from: NodeKey::Relay(relay_id.clone()),
                    to: host_key.clone(),
                    kind,
                });
            }

            // Fallback direct line if a relay-routed host has no visible relay node.
            if !assigned_primary {
                let kind = match host.link {
                    Link::Online | Link::Connecting => EdgeKind::RelayTunnel,
                    Link::Offline => EdgeKind::Offline,
                    Link::Disabled => EdgeKind::Standby,
                };
                edges.push(Edge {
                    from: NodeKey::This,
                    to: host_key,
                    kind,
                });
            }
        }

        // Fleet sync links: draw only exact follow relationships reported by
        // the daemon (`follow_parent` upward and `followers` directly below).
        if show_fleet {
            for host in &self.hosts {
                if matches!(
                    host.fleet,
                    FleetRole::Member {
                        follow_parent: true,
                        ..
                    } | FleetRole::Member {
                        follows_me: true,
                        ..
                    }
                ) {
                    edges.push(Edge {
                        from: NodeKey::This,
                        to: NodeKey::Host(host.id.clone()),
                        kind: EdgeKind::FleetLink,
                    });
                }
            }
        }

        edges
    }

    /// Whether the daemon reported any known direct follow relationship
    /// (`follow_parent` or immediate `followers`) among visible hosts.
    pub(crate) fn has_fleet_links(&self) -> bool {
        self.hosts.iter().any(|host| {
            matches!(
                host.fleet,
                FleetRole::Member {
                    follow_parent: true,
                    ..
                } | FleetRole::Member {
                    follows_me: true,
                    ..
                }
            )
        })
    }

    /// Returns the set of nodes connected to `selected` (including transitive
    /// `This -> Relay -> Host/Phone` hops) so selection dims unrelated nodes.
    pub(crate) fn related(
        &self,
        selected: &NodeKey,
        show_fleet: bool,
        show_standby: bool,
    ) -> HashSet<NodeKey> {
        let edges = self.edges(show_fleet, show_standby);
        let mut set = HashSet::from([selected.clone()]);
        for edge in &edges {
            if edge.from == *selected {
                set.insert(edge.to.clone());
            } else if edge.to == *selected {
                set.insert(edge.from.clone());
            }
        }
        // When selecting a host or phone routed through a relay, also highlight
        // This computer so the full end-to-end path stays lit.
        if matches!(selected, NodeKey::Host(_) | NodeKey::Phone(_))
            && set.iter().any(|key| matches!(key, NodeKey::Relay(_)))
        {
            set.insert(NodeKey::This);
        }
        set
    }
}

fn collect_relays(
    config_relays: &[Relay],
    health: &Health,
    fleet: Option<&FleetView>,
) -> BTreeMap<String, RelayNode> {
    let mut map: BTreeMap<String, RelayNode> = BTreeMap::new();
    let running_relays = match health {
        Health::Running(status) => Some(&status.relays),
        _ => None,
    };

    for relay in config_relays {
        let canonical = canonical_relay(&relay.endpoint);
        let reported = running_relays.and_then(|relays| {
            relays
                .get(&relay.endpoint)
                .or_else(|| relays.get(&canonical))
        });
        let state = match reported.map(|status| &status.state) {
            Some(RelayState::Listening { rtt_ms }) => RelayStanding::Listening(*rtt_ms),
            Some(RelayState::Standby) => RelayStanding::Standby,
            Some(RelayState::Connecting) => RelayStanding::Connecting,
            Some(RelayState::Failed { error }) => RelayStanding::Failed(error.clone()),
            None => RelayStanding::Off,
        };
        let label = relay
            .label
            .name
            .clone()
            .or_else(|| reported.and_then(|status| status.label.name.clone()))
            .unwrap_or_else(|| short_relay_host(&canonical));
        let private = reported.is_some_and(|status| status.token);
        map.insert(
            canonical.clone(),
            RelayNode {
                id: canonical,
                label: safe_name(&label),
                endpoint: safe_addr(&relay.endpoint),
                state,
                private,
                host_ids: Vec::new(),
            },
        );
    }

    // Include any relays reported by the running daemon that weren't in config.
    if let Some(relays) = running_relays {
        for (endpoint, status) in relays {
            let canonical = canonical_relay(endpoint);
            map.entry(canonical.clone()).or_insert_with(|| {
                let state = match &status.state {
                    RelayState::Listening { rtt_ms } => RelayStanding::Listening(*rtt_ms),
                    RelayState::Standby => RelayStanding::Standby,
                    RelayState::Connecting => RelayStanding::Connecting,
                    RelayState::Failed { error } => RelayStanding::Failed(error.clone()),
                };
                let label = status
                    .label
                    .name
                    .clone()
                    .unwrap_or_else(|| short_relay_host(&canonical));
                RelayNode {
                    id: canonical,
                    label: safe_name(&label),
                    endpoint: safe_addr(endpoint),
                    state,
                    private: status.token,
                    host_ids: Vec::new(),
                }
            });
        }
    }

    // Include peer-only relays advertised in the fleet log or active tunnels
    // so hosts still show where they listen even if this computer hasn't added
    // that relay yet.
    if let Some(view) = fleet {
        let extra = view
            .hosts
            .iter()
            .flat_map(|host| host.relays.iter())
            .chain(view.active_relays.values());
        for endpoint in extra {
            let canonical = canonical_relay(endpoint);
            map.entry(canonical.clone()).or_insert_with(|| RelayNode {
                id: canonical.clone(),
                label: safe_name(&short_relay_host(&canonical)),
                endpoint: safe_addr(endpoint),
                state: RelayStanding::Off,
                private: false,
                host_ids: Vec::new(),
            });
        }
    }

    map
}

fn collect_endpoint_hosts(
    devices: &[Device],
    fleet: Option<&FleetView>,
    proven_hosts: &BTreeMap<String, String>,
    listening_ids: &[String],
    all_relay_ids: &[String],
    relay_map: &BTreeMap<String, RelayNode>,
) -> (Vec<HostNode>, HashSet<String>) {
    let mut hosts = Vec::new();
    let mut matched_fleet_hosts = HashSet::new();

    for device in devices.iter().filter(|device| device.route != Route::This) {
        let matched = fleet
            .and_then(|view| match_fleet_host(device, view, proven_hosts, &matched_fleet_hosts));
        let (fleet_role, mut relays, active_relay, grants, held, flagged) = match (fleet, matched) {
            (Some(view), Some(host)) => {
                matched_fleet_hosts.insert(host.id.clone());
                let role = host_fleet_role(view, host);
                let active = view
                    .active_relays
                    .get(&host.id)
                    .map(|url| canonical_relay(url))
                    .filter(|id| relay_map.contains_key(id));
                let mut host_relays: Vec<String> = host
                    .relays
                    .iter()
                    .map(|url| canonical_relay(url))
                    .filter(|id| relay_map.contains_key(id))
                    .collect();
                if let Some(active_id) = &active
                    && !host_relays.contains(active_id)
                {
                    host_relays.insert(0, active_id.clone());
                }
                (
                    role,
                    host_relays,
                    active,
                    host.grants.len(),
                    host.held,
                    host.flagged,
                )
            }
            _ => (FleetRole::None, Vec::new(), None, 0, false, false),
        };

        if device.route == Route::Relay && relays.is_empty() {
            relays = if !listening_ids.is_empty() {
                listening_ids.to_vec()
            } else {
                all_relay_ids.to_vec()
            };
        }

        hosts.push(HostNode {
            id: device.id.clone(),
            endpoint_id: Some(device.id.clone()),
            label: safe_name(&device.label),
            address: safe_addr(&device.address),
            route: device.route,
            link: device.link,
            fleet: fleet_role,
            relays,
            active_relay,
            direct: device.route != Route::Relay,
            agents_working: device.tally.working,
            agents_total: device.tally.total(),
            grants,
            held,
            flagged,
        });
    }

    (hosts, matched_fleet_hosts)
}

fn append_unmatched_fleet_hosts(
    hosts: &mut Vec<HostNode>,
    view: &FleetView,
    matched: &HashSet<String>,
    relay_map: &BTreeMap<String, RelayNode>,
    all_relay_ids: &[String],
) {
    for host in &view.hosts {
        if matched.contains(&host.id) {
            continue;
        }
        // Skip this computer's own host record.
        if host.kind == HostKind::Member && host.added_by == view.me {
            continue;
        }
        if view.hosted.as_deref() == Some(host.id.as_str()) {
            continue;
        }
        let role = host_fleet_role(view, host);
        let link = match &role {
            FleetRole::Member { online: true, .. } => Link::Online,
            _ if host.held => Link::Disabled,
            _ => Link::Offline,
        };
        let active_relay = view
            .active_relays
            .get(&host.id)
            .map(|url| canonical_relay(url))
            .filter(|id| relay_map.contains_key(id));
        let mut relays: Vec<String> = host
            .relays
            .iter()
            .map(|url| canonical_relay(url))
            .filter(|id| relay_map.contains_key(id))
            .collect();
        if let Some(active_id) = &active_relay
            && !relays.contains(active_id)
        {
            relays.insert(0, active_id.clone());
        }
        if relays.is_empty() && !all_relay_ids.is_empty() {
            relays = all_relay_ids.to_vec();
        }
        let raw_addr = host.target.as_deref().unwrap_or(&host.user);
        hosts.push(HostNode {
            id: format!("fleet-{}", short_id(&host.id)),
            endpoint_id: None,
            label: safe_name(&host.name),
            address: safe_addr(raw_addr),
            route: Route::Relay,
            link,
            fleet: role,
            relays,
            active_relay,
            direct: false,
            agents_working: 0,
            agents_total: 0,
            grants: host.grants.len(),
            held: host.held,
            flagged: host.flagged,
        });
    }
}

fn collect_phones(
    remote_devices: Option<&[RemoteDevice]>,
    fleet: Option<&FleetView>,
) -> Vec<PhoneNode> {
    let mut phones = Vec::new();

    // Keep paired remote devices and fleet phone members distinct rather than
    // guessing equivalence by display name, which can collide or be spoofed.
    if let Some(devices) = remote_devices {
        for device in devices {
            phones.push(PhoneNode {
                id: device.id.0.clone(),
                name: safe_name(&device.name),
                connected: device.connected,
                in_fleet: false,
                via: device.via.as_deref().map(safe_name),
            });
        }
    }

    if let Some(view) = fleet {
        for member in &view.members {
            if member.kind != Kind::Phone {
                continue;
            }
            phones.push(PhoneNode {
                id: format!("fleet-phone-{}", short_id(&member.id)),
                name: safe_name(&member.name),
                connected: view.online.iter().any(|id| id == &member.id),
                in_fleet: true,
                via: member.admitted_by.as_ref().and_then(|admitter| {
                    view.members
                        .iter()
                        .find(|m| m.id == *admitter)
                        .map(|m| safe_name(&m.name))
                }),
            });
        }
    }

    phones
}

fn match_fleet_host<'a>(
    device: &Device,
    view: &'a FleetView,
    proven_hosts: &BTreeMap<String, String>,
    already_matched: &HashSet<String>,
) -> Option<&'a HostView> {
    // 1. Cryptographically proven host ID from sync or SSH host-key matching.
    if let Some(host_id) = proven_hosts.get(&device.id)
        && !already_matched.contains(host_id)
        && let Some(host) = view.hosts.iter().find(|host| host.id == *host_id)
    {
        return Some(host);
    }
    // 2. Exact saved fleet device ID match.
    if let Some(host) = view.hosts.iter().find(|host| {
        !already_matched.contains(&host.id)
            && crate::fleet::saved::device_id(&host.id).as_deref() == Some(device.id.as_str())
    }) {
        return Some(host);
    }
    // 3. Cryptographic relay route target (`USER@r-<route>.sheprd.invalid`).
    if device.route == Route::Relay {
        return view.hosts.iter().find(|host| {
            !already_matched.contains(&host.id)
                && host
                    .target
                    .as_deref()
                    .is_some_and(|target| device.address.contains(target))
        });
    }
    None
}

fn host_fleet_role(view: &FleetView, host: &HostView) -> FleetRole {
    match host.kind {
        HostKind::Member => FleetRole::Member {
            online: view.online.iter().any(|id| id == &host.added_by),
            tunneled: view.tunneled.iter().any(|id| id == &host.id),
            anchor: view.anchor.as_deref() == Some(host.added_by.as_str()),
            follow_parent: view.follow_parent.as_deref() == Some(host.added_by.as_str()),
            follows_me: view.followers.iter().any(|id| id == &host.added_by),
        },
        HostKind::Sheprd => FleetRole::SharedSheprd,
        HostKind::Agent => FleetRole::SharedAgent,
    }
}

fn safe_name(text: &str) -> String {
    crate::notifications::safe_text(text, 64)
}

fn safe_addr(text: &str) -> String {
    crate::notifications::safe_text(text, 200)
}

pub(crate) fn canonical_relay(endpoint: &str) -> String {
    relay_address(endpoint).unwrap_or_else(|_| endpoint.trim().trim_end_matches('/').to_owned())
}

pub(crate) fn short_relay_host(endpoint: &str) -> String {
    let trimmed = endpoint
        .trim()
        .strip_prefix("https://")
        .or_else(|| endpoint.trim().strip_prefix("http://"))
        .unwrap_or(endpoint.trim());
    trimmed
        .split('/')
        .next()
        .filter(|host| !host.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

fn short_id(id: &str) -> String {
    safe_name(&id.chars().take(6).collect::<String>())
}

fn relay_sort_rank(state: &RelayStanding) -> u8 {
    match state {
        RelayStanding::Listening(_) => 0,
        RelayStanding::Connecting => 1,
        RelayStanding::Standby => 2,
        RelayStanding::Failed(_) => 3,
        RelayStanding::Off => 4,
    }
}

#[cfg(test)]
mod tests;
