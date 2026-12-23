use super::*;
use crate::{
    config::remote::Relay,
    devices_overview::network::Section,
    endpoint::Endpoint,
    fleet::Fleet,
    remote::{Health, Supervisor},
};
use gpui::{Modifiers, px, size};
use sheprd_client::ConnectTarget;
use sheprd_remote_control::control::{
    Device as RemoteDevice, DeviceId, RelayState, RelayStatus, Status,
    fleet::{HostKind, HostView, Kind, MemberView, View as FleetView},
};
use std::collections::BTreeMap;

fn seed_network_state(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        Fleet::install(cx);
        Supervisor::fixture(
            cx,
            crate::config::RemoteConfig {
                enabled: true,
                ..Default::default()
            },
            |_, _| Err(sheprd_remote_control::control::Error::NoAnswer),
        );
        let mut relays = BTreeMap::new();
        relays.insert(
            "https://us-west.sheprd.org".into(),
            RelayStatus::from(RelayState::Listening { rtt_ms: Some(18) }),
        );
        relays.insert(
            "https://eu-central.sheprd.org".into(),
            RelayStatus::from(RelayState::Standby),
        );
        Supervisor::set_health(
            cx,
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
            })),
            Some(vec![RemoteDevice {
                id: DeviceId("phone1".into()),
                name: "iPhone 16 Pro".into(),
                created_ms: 0,
                last_seen_ms: None,
                push: true,
                connected: true,
                share_github: true,
                via: None,
                hosts: Vec::new(),
            }]),
        );
        Fleet::set_view(
            cx,
            Some(FleetView {
                fleet: "a4f29900".into(),
                me: "me".into(),
                members: vec![
                    MemberView {
                        id: "me".into(),
                        name: "This Mac".into(),
                        kind: Kind::Computer,
                        admitted_by: None,
                    },
                    MemberView {
                        id: "build".into(),
                        name: "Build Mac".into(),
                        kind: Kind::Computer,
                        admitted_by: Some("me".into()),
                    },
                    MemberView {
                        id: "studio".into(),
                        name: "Studio Linux".into(),
                        kind: Kind::Computer,
                        admitted_by: Some("me".into()),
                    },
                ],
                hosts: vec![
                    HostView {
                        direct_target: None,
                        id: "h-build".into(),
                        name: "Build Mac".into(),
                        kind: HostKind::Member,
                        user: "penso".into(),
                        added_by: "build".into(),
                        grants: vec!["me".into()],
                        relays: vec!["https://us-west.sheprd.org".into()],
                        target: Some("penso@r-0123456789abcdef.sheprd.invalid".into()),
                        ssh_host_keys: Vec::new(),
                        rev: 1,
                        held: false,
                        flagged: false,
                    },
                    HostView {
                        direct_target: None,
                        id: "h-studio".into(),
                        name: "Studio Linux".into(),
                        kind: HostKind::Member,
                        user: "penso".into(),
                        added_by: "studio".into(),
                        grants: vec!["me".into()],
                        relays: vec![
                            "https://us-west.sheprd.org".into(),
                            "https://eu-central.sheprd.org".into(),
                        ],
                        target: Some("penso@r-fedcba9876543210.sheprd.invalid".into()),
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
                tunneled: vec!["h-studio".into()],
                online: vec!["me".into(), "build".into(), "studio".into()],
                anchor: Some("me".into()),
                follow_parent: None,
                followers: vec!["studio".into()],
                active_relays: BTreeMap::from([(
                    "h-studio".into(),
                    "https://us-west.sheprd.org".into(),
                )]),
                full: None,
                split: None,
                stuck_since_ms: None,
            }),
        );
        view.update(cx, |view, _| {
            view.config.remote.relays = Some(vec![
                Relay::from("https://us-west.sheprd.org"),
                Relay::from("https://eu-central.sheprd.org"),
            ]);
            let mut build = Endpoint::new(
                "ssh:build".into(),
                "Build Mac".into(),
                ConnectTarget::Ssh {
                    target: "build-mac".into(),
                    session: "default".into(),
                },
                true,
            );
            build.live.status = ConnectionStatus::Connected;
            let mut studio = Endpoint::new(
                "relay:studio".into(),
                "Studio Linux".into(),
                ConnectTarget::Ssh {
                    target: "penso@r-fedcba9876543210.sheprd.invalid".into(),
                    session: "default".into(),
                },
                true,
            );
            studio.live.status = ConnectionStatus::Connected;
            view.endpoints.push(build);
            view.endpoints.push(studio);
        });
    });
}

#[gpui::test]
fn switching_to_network_tab_renders_canvas_lists_and_inspector(cx: &mut gpui::TestAppContext) {
    let (view, cx) = window(cx);
    cx.simulate_resize(size(px(1200.), px(900.)));
    seed_network_state(&view, cx);
    open(&view, cx);

    assert!(cx.debug_bounds("devices-activity").is_some());
    assert!(cx.debug_bounds("devices-network").is_none());

    // Switch to Network tab.
    let net_tab = cx.debug_bounds("devices-section-network").unwrap();
    cx.simulate_click(net_tab.center(), Modifiers::default());
    draw(cx);

    assert!(cx.debug_bounds("devices-network").is_some());
    assert!(cx.debug_bounds("devices-network-canvas").is_some());
    assert!(cx.debug_bounds("devices-net-node-this").is_some());
    assert!(cx.debug_bounds("devices-net-node-relay-0").is_some());
    assert!(cx.debug_bounds("devices-net-node-relay-1").is_some());
    assert!(cx.debug_bounds("devices-net-node-host-ssh:build").is_some());
    assert!(
        cx.debug_bounds("devices-net-node-host-relay:studio")
            .is_some()
    );
    assert!(cx.debug_bounds("devices-net-node-phone-phone1").is_some());
    assert!(cx.debug_bounds("devices-net-hosts-list").is_some());
    assert!(cx.debug_bounds("devices-net-relays-list").is_some());
    assert!(cx.debug_bounds("devices-net-phones-list").is_some());
    assert!(cx.debug_bounds("devices-net-inspector").is_none());

    // Clicking a host node opens the inspector; clicking close dismisses it.
    let host_node = cx
        .debug_bounds("devices-net-node-host-relay:studio")
        .unwrap();
    cx.simulate_click(host_node.center(), Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("devices-net-inspector").is_some());
    assert!(cx.debug_bounds("devices-net-insp-open-host").is_some());

    let close = cx.debug_bounds("devices-net-insp-close").unwrap();
    cx.simulate_click(close.center(), Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("devices-net-inspector").is_none());

    // Toggling Standby relays hides the standby relay node.
    let standby = cx.debug_bounds("devices-net-toggle-standby").unwrap();
    cx.simulate_click(standby.center(), Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("devices-net-node-relay-0").is_some());
    assert!(cx.debug_bounds("devices-net-node-relay-1").is_none());

    // Switch to Pairing & Fleet tab.
    let pairing_tab = cx.debug_bounds("devices-section-pairing").unwrap();
    cx.simulate_click(pairing_tab.center(), Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("devices-pairing").is_some());
    assert!(cx.debug_bounds("devices-pairing-phone").is_some());
    assert!(cx.debug_bounds("devices-pairing-relays").is_some());
}

#[gpui::test]
fn open_devices_network_lands_directly_on_the_network_section(cx: &mut gpui::TestAppContext) {
    let (view, cx) = window(cx);
    cx.simulate_resize(size(px(1200.), px(900.)));
    seed_network_state(&view, cx);

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_devices_network(window, cx);
        });
    });
    draw(cx);

    assert!(cx.debug_bounds("devices-network-canvas").is_some());
    let section = view.read_with(cx, |view, _| {
        view.devices_overview
            .pages
            .values()
            .next()
            .unwrap()
            .network
            .section
    });
    assert_eq!(section, Section::Network);
}
