#![allow(clippy::unwrap_used)]

use super::*;
use crate::{
    config::remote::Relay,
    devices_overview::network::inspector::{direct_fleet_sync_note, host_route_summary},
};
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

fn relay_device(id: &str, label: &str, target: &str, link: Link) -> Device {
    let mut dev = device(id, label, Route::Relay, link);
    dev.address = format!("ssh {target}");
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
                direct_target: None,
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
                direct_target: None,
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
                direct_target: None,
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
                direct_target: None,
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
        followers: Vec::new(),
        active_relays: BTreeMap::new(),
        full: None,
        split: None,
        stuck_since_ms: None,
    }
}

#[test]
fn builds_relays_hosts_phones_and_exact_follow_edges() {
    let devices = vec![
        device("local", "This Mac", Route::This, Link::Online),
        device("ssh:build", "Build Mac", Route::Ssh, Link::Online),
        relay_device(
            "relay:studio",
            "Studio Linux",
            "penso@r-studio.sheprd.invalid",
            Link::Online,
        ),
        device("ssh:staging", "staging-vm", Route::Ssh, Link::Connecting),
    ];
    let proven = BTreeMap::from([("ssh:build".into(), "h_build".into())]);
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
        name: "Work iPhone".into(),
        created_ms: 0,
        last_seen_ms: None,
        push: true,
        connected: true,
        share_github: true,
        via: None,
        hosts: Vec::new(),
    };
    let mut fleet = sample_fleet();
    fleet.anchor = Some("me0001".into());
    // Only Build Mac is a direct follower; Studio Linux is a grandchild (online
    // but NOT in `followers`), so no direct FleetLink may be drawn to Studio.
    fleet.followers = vec!["m_build".into()];
    let snap = NetworkSnapshot::build(
        &devices,
        Some(&fleet),
        &proven,
        &running_status(relays),
        Some(&[phone]),
        &config_relays,
        1,
        "",
        "This computer".into(),
    );

    assert_eq!(snap.this.label, "This Mac");
    assert!(snap.this.is_anchor);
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
    // Paired phone + fleet phone remain distinct.
    assert_eq!(snap.phones.len(), 2);
    assert_eq!(snap.online_peer_count(), 3);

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
    // Direct follower gets FleetLink; grandchild does NOT.
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::This
            && e.to == NodeKey::Host("ssh:build".into())
            && e.kind == EdgeKind::FleetLink
    }));
    assert!(!edges.iter().any(|e| {
        e.to == NodeKey::Host("relay:studio".into()) && e.kind == EdgeKind::FleetLink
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
        &BTreeMap::new(),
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
fn search_query_filters_hosts_relays_and_phones() {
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
    let snap = NetworkSnapshot::build(
        &devices,
        None,
        &BTreeMap::new(),
        &running_status(relays.clone()),
        Some(std::slice::from_ref(&phone)),
        &[Relay::from("https://us-west.sheprd.org")],
        0,
        "studio",
        "This computer".into(),
    );

    assert_eq!(snap.hosts.len(), 1);
    assert_eq!(snap.hosts[0].label, "Studio Linux");
    assert_eq!(snap.relays.len(), 1);
    assert!(snap.phones.is_empty());
    assert_eq!(snap.online_peer_count(), 1);

    let phone_snap = NetworkSnapshot::build(
        &devices,
        None,
        &BTreeMap::new(),
        &running_status(relays),
        Some(&[phone]),
        &[Relay::from("https://us-west.sheprd.org")],
        0,
        "iphone",
        "This computer".into(),
    );
    assert!(phone_snap.hosts.is_empty());
    assert_eq!(phone_snap.phones.len(), 1);
    assert_eq!(phone_snap.online_peer_count(), 1);
}

#[test]
fn uses_exact_anchor_follow_parent_followers_and_active_relay() {
    let devices = vec![
        device("local", "This Mac", Route::This, Link::Online),
        device("ssh:build", "Build Mac", Route::Ssh, Link::Online),
        relay_device(
            "relay:studio",
            "Studio Linux",
            "penso@r-studio.sheprd.invalid",
            Link::Online,
        ),
    ];
    let proven = BTreeMap::from([("ssh:build".into(), "h_build".into())]);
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
    fleet.followers = vec!["m_build".into()];
    // Report the SECOND relay as active for Studio Linux, and also record a
    // sync relay for direct-SSH Build Mac.
    fleet
        .active_relays
        .insert("h_studio".into(), "https://eu-central.sheprd.org".into());
    fleet
        .active_relays
        .insert("h_build".into(), "https://us-west.sheprd.org".into());

    let snap = NetworkSnapshot::build(
        &devices,
        Some(&fleet),
        &proven,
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
            follows_me: false,
        }
    );

    // Direct SSH host keeps its Direct SSH route even with a fleet sync relay,
    // and exposes the sync relay separately.
    let plain = |s: &str| s.replace(['\u{2068}', '\u{2069}'], "");
    let build = snap
        .hosts
        .iter()
        .find(|host| host.id == "ssh:build")
        .unwrap();
    assert!(build.direct);
    assert_eq!(plain(&host_route_summary(build, &snap)), "Direct SSH");
    assert_eq!(
        direct_fleet_sync_note(build, &snap).as_deref().map(plain),
        Some("Fleet · synced via us-west.sheprd.org".to_string())
    );
    assert_eq!(
        plain(&host_route_summary(studio, &snap)),
        "via eu-central.sheprd.org"
    );

    let edges = snap.edges(true, true);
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
    // Direct host keeps Direct edge; its sync relay is Standby, not RelayTunnel.
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::This
            && e.to == NodeKey::Host("ssh:build".into())
            && e.kind == EdgeKind::Direct
    }));
    assert!(
        !edges.iter().any(|e| {
            e.to == NodeKey::Host("ssh:build".into()) && e.kind == EdgeKind::RelayTunnel
        })
    );
    // Both follow_parent (Studio) and direct follower (Build) get FleetLink.
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::This
            && e.to == NodeKey::Host("relay:studio".into())
            && e.kind == EdgeKind::FleetLink
    }));
    assert!(edges.iter().any(|e| {
        e.from == NodeKey::This
            && e.to == NodeKey::Host("ssh:build".into())
            && e.kind == EdgeKind::FleetLink
    }));
}

#[test]
fn does_not_merge_unrelated_hosts_or_phones_by_display_name() {
    let devices = vec![
        device("local", "This Mac", Route::This, Link::Online),
        // Same label as fleet's "Build Mac", but no proven host ID or relay route.
        device("ssh:unrelated", "Build Mac", Route::Ssh, Link::Online),
    ];
    let paired_phone = RemoteDevice {
        id: DeviceId("p-same-name".into()),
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
        &BTreeMap::new(),
        &running_status(BTreeMap::new()),
        Some(&[paired_phone]),
        &[],
        0,
        "",
        "This computer".into(),
    );

    let unrelated = snap
        .hosts
        .iter()
        .find(|host| host.id == "ssh:unrelated")
        .unwrap();
    assert_eq!(unrelated.fleet, FleetRole::None);
    assert!(unrelated.relays.is_empty());
    // Fleet's own Build Mac remains separate.
    assert!(snap.hosts.iter().any(|host| host.id == "fleet-h_buil"));

    // Both phones stay separate and the paired phone does not inherit Fleet.
    assert_eq!(snap.phones.len(), 2);
    let paired = snap
        .phones
        .iter()
        .find(|phone| phone.id == "p-same-name")
        .unwrap();
    assert!(!paired.in_fleet);
    assert!(snap.phones.iter().any(|phone| phone.in_fleet));
}

#[test]
fn sanitizes_peer_provided_names_targets_and_relay_urls() {
    let mut fleet = sample_fleet();
    fleet.hosts[1].name = "Build\u{202E}Mac\x07\nEvil".into();
    fleet.hosts[1].target = Some("ops@\u{202E}r-evil.sheprd.invalid\x1b[31m".into());
    fleet.hosts[1].relays = vec!["https://relay\u{202E}.example\x07/path".into()];
    fleet.members[3].name = "iPhone\u{202E}Spoof\x00".into();

    let snap = NetworkSnapshot::build(
        &[],
        Some(&fleet),
        &BTreeMap::new(),
        &running_status(BTreeMap::new()),
        None,
        &[],
        0,
        "",
        "This computer".into(),
    );

    for host in &snap.hosts {
        assert!(!host.label.contains('\u{202E}') && !host.label.contains('\x07'));
        assert!(!host.address.contains('\u{202E}') && !host.address.contains('\x1b'));
    }
    for relay in &snap.relays {
        assert!(!relay.label.contains('\u{202E}') && !relay.label.contains('\x07'));
        assert!(!relay.endpoint.contains('\u{202E}') && !relay.endpoint.contains('\x07'));
    }
    for phone in &snap.phones {
        assert!(!phone.name.contains('\u{202E}') && !phone.name.contains('\x00'));
    }
}
