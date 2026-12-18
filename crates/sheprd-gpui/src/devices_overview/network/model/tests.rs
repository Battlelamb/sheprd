#![allow(clippy::unwrap_used)]

use super::*;
use crate::config::remote::Relay;
use sheprd_client::protocol::AgentStatus;
use sheprd_remote_control::control::{
    DeviceId, RelayStatus, Status,
    fleet::{HostKind, HostView, Kind, MemberView, View as FleetView},
};
use std::collections::BTreeMap;

fn device(id: &str, label: &str, route: Route, link: Link) -> Device {
    let mut dev = Device::for_test(label, link, &[AgentStatus::Working, AgentStatus::Idle]);
    dev.id = id.into();
    dev.route = route;
    dev
}

fn running_status(relays: BTreeMap<String, RelayStatus>) -> Health {
    Health::Running(Box::new(Status {
        boot_id: String::new(),
        address_details: Default::default(),
        version: "0.9.0".into(),
        port: 7443,
        port_held_by: None,
        addresses: vec!["https://192.168.1.10:7443".into()],
        fingerprint: "AA:BB".into(),
        computer: "This Mac".into(),
        herdr: true,
        chats: 1,
        devices: 1,
        connected: 1,
        github_asks: 0,
        voice_asks: 0,
        relays,
        shares: Default::default(),
        web: None,
    }))
}

fn sample_fleet() -> FleetView {
    FleetView {
        fleet: "a4f2990011223344".into(),
        me: "me0001".into(),
        members: vec![
            MemberView {
                id: "me0001".into(),
                name: "This Mac".into(),
                kind: Kind::Computer,
                admitted_by: None,
            },
            MemberView {
                id: "m_build".into(),
                name: "Build Mac".into(),
                kind: Kind::Computer,
                admitted_by: Some("me0001".into()),
            },
            MemberView {
                id: "m_studio".into(),
                name: "Studio Linux".into(),
                kind: Kind::Computer,
                admitted_by: Some("me0001".into()),
            },
            MemberView {
                id: "m_phone".into(),
                name: "iPhone 16 Pro".into(),
                kind: Kind::Phone,
                admitted_by: Some("me0001".into()),
            },
        ],
        hosts: vec![
            HostView {
                id: "h_me".into(),
                name: "This Mac".into(),
                kind: HostKind::Member,
                user: "penso".into(),
                added_by: "me0001".into(),
                grants: vec!["m_build".into()],
                relays: vec!["https://us-west.sheprd.org".into()],
                target: None,
                ssh_host_keys: Vec::new(),
                rev: 1,
                held: false,
                flagged: false,
            },
            HostView {
                id: "h_build".into(),
                name: "Build Mac".into(),
                kind: HostKind::Member,
                user: "penso".into(),
                added_by: "m_build".into(),
                grants: vec!["me0001".into()],
                relays: vec!["https://home-relay.dev".into()],
                target: Some("penso@r-build.sheprd.invalid".into()),
                ssh_host_keys: Vec::new(),
                rev: 1,
                held: false,
                flagged: false,
            },
            HostView {
                id: "h_studio".into(),
                name: "Studio Linux".into(),
                kind: HostKind::Member,
                user: "penso".into(),
                added_by: "m_studio".into(),
                grants: vec!["me0001".into()],
                relays: vec![
                    "https://us-west.sheprd.org".into(),
                    "https://eu-central.sheprd.org".into(),
                ],
                target: Some("penso@r-studio.sheprd.invalid".into()),
                ssh_host_keys: Vec::new(),
                rev: 1,
                held: false,
                flagged: false,
            },
            HostView {
                id: "h_gpu".into(),
                name: "gpu-box-01".into(),
                kind: HostKind::Agent,
                user: "ops".into(),
                added_by: "me0001".into(),
                grants: vec!["me0001".into(), "m_build".into()],
                relays: vec!["https://home-relay.dev".into()],
                target: Some("ops@r-gpu.sheprd.invalid".into()),
                ssh_host_keys: Vec::new(),
                rev: 1,
                held: false,
                flagged: false,
            },
        ],
        removed: 0,
        equivocating: Vec::new(),
        suspended: Vec::new(),
        pending: 0,
        heads: Vec::new(),
        locators: Vec::new(),
        hosted: None,
        tunneled: vec!["h_studio".into()],
        online: vec!["me0001".into(), "m_build".into(), "m_studio".into()],
        anchor: None,
        follow_parent: None,
        active_relays: BTreeMap::new(),
    }
}

#[test]
fn builds_relays_hosts_phones_and_typed_edges() {
    let devices = vec![
        device("local", "This Mac", Route::This, Link::Online),
        device("ssh:build", "Build Mac", Route::Ssh, Link::Online),
        device("relay:studio", "Studio Linux", Route::Relay, Link::Online),
        device("ssh:staging", "staging-vm", Route::Ssh, Link::Connecting),
    ];
    let mut relays = BTreeMap::new();
    relays.insert(
        "https://us-west.sheprd.org".into(),
        RelayStatus::from(RelayState::Listening { rtt_ms: Some(18) }),
    );
    relays.insert(
        "https://home-relay.dev".into(),
        RelayStatus {
            token: true,
            ..RelayStatus::from(RelayState::Listening { rtt_ms: Some(6) })
        },
    );
    relays.insert(
        "https://eu-central.sheprd.org".into(),
        RelayStatus::from(RelayState::Standby),
    );
    let config_relays = vec![
        Relay::from("https://us-west.sheprd.org"),
        Relay::from("https://home-relay.dev"),
        Relay::from("https://eu-central.sheprd.org"),
    ];
    let phone = RemoteDevice {
        id: DeviceId("p1".into()),
        name: "iPhone 16 Pro".into(),
        created_ms: 0,
        last_seen_ms: None,
        push: true,
        connected: true,
        share_github: true,
        via: None,
        hosts: Vec::new(),
    };
    let fleet = sample_fleet();
    let snap = NetworkSnapshot::build(
        &devices,
        Some(&fleet),
        &running_status(relays),
        Some(&[phone]),
        &config_relays,
        1,
        "",
        "This computer".into(),
    );

    assert_eq!(snap.this.label, "This Mac");
    assert_eq!(
        snap.this.fleet,
        LocalFleetRole::Member {
            fleet_short: "a4f299".into()
        }
    );
    assert_eq!(snap.relays.len(), 3);
    assert_eq!(snap.this.listening_relays, 2);
    // 3 endpoint hosts + 1 unmatched fleet shared host (gpu-box-01).
    assert_eq!(snap.hosts.len(), 4);
    assert_eq!(snap.phones.len(), 1);
    assert!(snap.phones[0].in_fleet);
    assert_eq!(snap.online_peer_count(), 3);

    // Check edges with fleet links + standby relays enabled.
    let edges = snap.edges(true, true);
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::This
            && e.to == NodeKey::Host("ssh:build".into())
            && e.kind == EdgeKind::Direct
    }));
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::Relay("https://us-west.sheprd.org".into())
            && e.to == NodeKey::Host("relay:studio".into())
            && e.kind == EdgeKind::RelayTunnel
    }));
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::Host("ssh:build".into())
            && e.to == NodeKey::Host("relay:studio".into())
            && e.kind == EdgeKind::FleetLink
    }));
    // Hiding fleet links removes FleetLink edges.
    assert!(
        !snap
            .edges(false, true)
            .iter()
            .any(|e| e.kind == EdgeKind::FleetLink)
    );
    // Hiding standby relays omits the eu-central relay node and its edges.
    assert_eq!(snap.visible_relays(false).len(), 2);
    assert!(
        !snap
            .edges(true, false)
            .iter()
            .any(|e| e.to == NodeKey::Relay("https://eu-central.sheprd.org".into()))
    );
}

#[test]
fn selecting_a_relayed_host_highlights_its_relay_and_this_computer() {
    let devices = vec![
        device("local", "This Mac", Route::This, Link::Online),
        device("relay:studio", "Studio Linux", Route::Relay, Link::Online),
        device("ssh:other", "Other", Route::Ssh, Link::Online),
    ];
    let mut relays = BTreeMap::new();
    relays.insert(
        "https://us-west.sheprd.org".into(),
        RelayStatus::from(RelayState::Listening { rtt_ms: Some(12) }),
    );
    let snap = NetworkSnapshot::build(
        &devices,
        None,
        &running_status(relays),
        None,
        &[Relay::from("https://us-west.sheprd.org")],
        0,
        "",
        "This computer".into(),
    );

    let related = snap.related(&NodeKey::Host("relay:studio".into()), true, true);
    assert!(related.contains(&NodeKey::Host("relay:studio".into())));
    assert!(related.contains(&NodeKey::Relay("https://us-west.sheprd.org".into())));
    assert!(related.contains(&NodeKey::This));
    assert!(!related.contains(&NodeKey::Host("ssh:other".into())));
}

#[test]
fn search_query_filters_hosts_and_keeps_their_relays() {
    let devices = vec![
        device("local", "This Mac", Route::This, Link::Online),
        device("ssh:build", "Build Mac", Route::Ssh, Link::Online),
        device("relay:studio", "Studio Linux", Route::Relay, Link::Online),
    ];
    let mut relays = BTreeMap::new();
    relays.insert(
        "https://us-west.sheprd.org".into(),
        RelayStatus::from(RelayState::Listening { rtt_ms: Some(18) }),
    );
    let snap = NetworkSnapshot::build(
        &devices,
        None,
        &running_status(relays),
        None,
        &[Relay::from("https://us-west.sheprd.org")],
        0,
        "studio",
        "This computer".into(),
    );

    assert_eq!(snap.hosts.len(), 1);
    assert_eq!(snap.hosts[0].label, "Studio Linux");
    assert_eq!(snap.relays.len(), 1);
}

#[test]
fn uses_exact_anchor_follow_parent_and_active_relay_when_reported() {
    let devices = vec![
        device("local", "This Mac", Route::This, Link::Online),
        device("ssh:build", "Build Mac", Route::Ssh, Link::Online),
        device("relay:studio", "Studio Linux", Route::Relay, Link::Online),
    ];
    let mut relays = BTreeMap::new();
    relays.insert(
        "https://us-west.sheprd.org".into(),
        RelayStatus::from(RelayState::Listening { rtt_ms: Some(18) }),
    );
    relays.insert(
        "https://eu-central.sheprd.org".into(),
        RelayStatus::from(RelayState::Listening { rtt_ms: Some(40) }),
    );
    let config_relays = vec![
        Relay::from("https://us-west.sheprd.org"),
        Relay::from("https://eu-central.sheprd.org"),
    ];
    let mut fleet = sample_fleet();
    fleet.anchor = Some("m_studio".into());
    fleet.follow_parent = Some("m_studio".into());
    // Report the SECOND relay as the exact active relay for Studio Linux.
    fleet
        .active_relays
        .insert("h_studio".into(), "https://eu-central.sheprd.org".into());

    let snap = NetworkSnapshot::build(
        &devices,
        Some(&fleet),
        &running_status(relays),
        None,
        &config_relays,
        0,
        "",
        "This computer".into(),
    );

    assert!(!snap.this.is_anchor);
    let studio = snap
        .hosts
        .iter()
        .find(|host| host.id == "relay:studio")
        .unwrap();
    assert_eq!(
        studio.active_relay.as_deref(),
        Some("https://eu-central.sheprd.org")
    );
    assert_eq!(
        studio.fleet,
        FleetRole::Member {
            online: true,
            tunneled: true,
            anchor: true,
            follow_parent: true,
        }
    );

    let edges = snap.edges(true, true);
    // Exact active relay gets RelayTunnel; the non-active relay is Standby.
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::Relay("https://eu-central.sheprd.org".into())
            && e.to == NodeKey::Host("relay:studio".into())
            && e.kind == EdgeKind::RelayTunnel
    }));
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::Relay("https://us-west.sheprd.org".into())
            && e.to == NodeKey::Host("relay:studio".into())
            && e.kind == EdgeKind::Standby
    }));
    // Follow-parent edge runs directly from This computer to Studio Linux.
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::This
            && e.to == NodeKey::Host("relay:studio".into())
            && e.kind == EdgeKind::FleetLink
    }));
}
