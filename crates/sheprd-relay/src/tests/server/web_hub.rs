//! Web shares in the hub: which listeners take browsers, their DNS-01
//! values, and browsers' dials, apart from devices' room.

use super::{public, signing_key};
use crate::{
    Limits, RouteId,
    hub::{Access, DialRefusal, Hub},
    web_share::{AcmeValue, HostLabel, Zone},
    wire::Status,
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

const LISTENER: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, 1));

fn visitor(last: u8) -> SocketAddr {
    SocketAddr::from(([203, 0, 113, last], 50_000))
}

fn hub(limits: Limits) -> Arc<Hub> {
    let zone = Zone::parse("fra1.sheprd-relay.dev");
    Arc::new(Hub::new(limits, Access::Open).with_web_zone(zone))
}

fn route() -> RouteId {
    RouteId::of(signing_key(1).verifying_key())
}

fn acme() -> AcmeValue {
    AcmeValue::parse(&"v".repeat(43)).unwrap()
}

#[test]
fn a_relay_without_a_zone_offers_no_web_shares() {
    let hub = Arc::new(Hub::new(Limits::default(), Access::Open));
    let listener = hub.register(route(), LISTENER).unwrap();
    assert_eq!(listener.set_web(true), Status::Unsupported);
    assert_eq!(listener.set_acme(Some(acme())), Status::Unsupported);
    assert!(hub.web_zone().is_none());
}

#[test]
fn web_shares_and_their_challenge_follow_the_listener() {
    let hub = hub(Limits::default());
    let host = HostLabel::of(&route());
    let listener = hub.register(route(), LISTENER).unwrap();
    // Off until the listener says so, and a challenge needs them on.
    assert_eq!(hub.web_route(&host), None);
    assert_eq!(listener.set_acme(Some(acme())), Status::Offline);
    assert_eq!(listener.set_web(true), Status::Ok);
    assert_eq!(hub.web_route(&host), Some(route()));
    assert_eq!(hub.acme_value(&host), None);
    assert_eq!(listener.set_acme(Some(acme())), Status::Ok);
    assert_eq!(hub.acme_value(&host), Some(acme()));
    assert_eq!(listener.set_acme(None), Status::Ok);
    assert_eq!(hub.acme_value(&host), None);
    // Off again forgets the challenge too.
    listener.set_acme(Some(acme()));
    assert_eq!(listener.set_web(false), Status::Ok);
    assert_eq!(hub.web_route(&host), None);
    assert_eq!(hub.acme_value(&host), None);
    // Leaving takes them with it.
    listener.set_web(true);
    drop(listener);
    assert_eq!(hub.web_route(&host), None);
}

#[test]
fn a_replacing_listener_starts_with_web_shares_off() {
    let hub = hub(Limits::default());
    let host = HostLabel::of(&route());
    let first = hub.register(route(), LISTENER).unwrap();
    first.set_web(true);
    let second = hub.register(route(), LISTENER).unwrap();
    assert_eq!(hub.web_route(&host), None);
    // The replaced one's word no longer counts.
    assert_eq!(first.set_web(true), Status::Offline);
    assert_eq!(second.set_web(true), Status::Ok);
    assert_eq!(hub.web_route(&host), Some(route()));
}

#[tokio::test]
async fn a_browser_dial_reaches_the_listener_with_its_address() {
    let hub = hub(Limits::default());
    let mut listener = hub.register(route(), LISTENER).unwrap();
    assert!(matches!(
        hub.web_dial(route(), visitor(1)).unwrap(),
        Err(DialRefusal::Offline)
    ));
    listener.set_web(true);
    let waiting = hub.web_dial(route(), visitor(1)).unwrap().unwrap();
    let incoming = listener.incoming.recv().await.unwrap();
    assert_eq!(incoming.visitor, Some(visitor(1)));
    assert_eq!(incoming.session, waiting.pending.session());
    assert!(hub.accept(incoming.session).is_some());
}

#[test]
fn browsers_have_their_own_room_and_leave_the_owners_alone() {
    let limits = Limits {
        max_web_sessions_per_route: 2,
        max_sessions_per_route: 1,
        ..Limits::default()
    };
    let hub = hub(limits);
    let listener = hub.register(route(), LISTENER).unwrap();
    listener.set_web(true);
    let device = signing_key(2);
    listener.set_dial_keys(&[public(&device)]);
    let first = hub.web_dial(route(), visitor(1)).unwrap().unwrap();
    let _second = hub.web_dial(route(), visitor(2)).unwrap().unwrap();
    assert!(matches!(
        hub.web_dial(route(), visitor(3)).unwrap(),
        Err(DialRefusal::Busy)
    ));
    // The owner's device still has its room.
    let owner = hub.dial(route(), public(&device), LISTENER).unwrap();
    assert!(owner.is_ok());
    // A browser leaving gives its place back.
    drop(first);
    assert!(hub.web_dial(route(), visitor(3)).unwrap().is_ok());
}

#[tokio::test]
async fn web_sessions_end_when_web_shares_go_off_not_with_dial_keys() {
    let hub = hub(Limits::default());
    let listener = hub.register(route(), LISTENER).unwrap();
    listener.set_web(true);
    let waiting = hub.web_dial(route(), visitor(1)).unwrap().unwrap();
    let session = hub.open(waiting.slot).unwrap();
    // A change of dial keys is about devices.
    listener.set_dial_keys(&[public(&signing_key(2))]);
    let revoked = tokio::time::timeout(std::time::Duration::from_millis(50), session.revoked());
    assert!(revoked.await.is_err());
    listener.set_web(false);
    let revoked = tokio::time::timeout(std::time::Duration::from_secs(1), session.revoked());
    assert!(revoked.await.is_ok());
}

#[test]
fn a_browser_slot_opens_only_while_web_shares_are_on() {
    let hub = hub(Limits::default());
    let listener = hub.register(route(), LISTENER).unwrap();
    listener.set_web(true);
    let waiting = hub.web_dial(route(), visitor(1)).unwrap().unwrap();
    listener.set_web(false);
    assert!(hub.open(waiting.slot).is_none());
}

#[tokio::test]
async fn browsers_end_when_their_listener_leaves_or_is_replaced() {
    let hub = hub(Limits::default());
    let device = signing_key(2);
    let listener = hub.register(route(), LISTENER).unwrap();
    listener.set_web(true);
    listener.set_dial_keys(&[public(&device)]);
    let browser = hub.web_dial(route(), visitor(1)).unwrap().unwrap();
    let browser = hub.open(browser.slot).unwrap();
    let owner = hub
        .dial(route(), public(&device), LISTENER)
        .unwrap()
        .unwrap();
    let owner = hub.open(owner.slot).unwrap();
    // Another listener takes the route, with web shares off: the browser
    // ends, the owner's device does not.
    let replacing = hub.register(route(), LISTENER).unwrap();
    let ended = tokio::time::timeout(std::time::Duration::from_secs(1), browser.revoked());
    assert!(ended.await.is_ok());
    let kept = tokio::time::timeout(std::time::Duration::from_millis(50), owner.revoked());
    assert!(kept.await.is_err());
    // And leaving ends the browsers the new one took.
    replacing.set_web(true);
    let second = hub.web_dial(route(), visitor(2)).unwrap().unwrap();
    let second = hub.open(second.slot).unwrap();
    drop(replacing);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(1), second.revoked());
    assert!(ended.await.is_ok());
    drop(listener);
}

#[test]
fn browsers_never_crowd_the_listeners_quic_stream_budget() {
    let default = Limits::default();
    let max_streams = usize::try_from(crate::wire::MAX_STREAMS).unwrap();
    assert!(
        default.max_web_sessions_per_route + default.max_sessions_per_route < max_streams,
        "defaults must leave full QUIC stream room for paired devices"
    );

    // Even when an operator sets a higher browser cap, a QUIC listener
    // clamps web sessions to leave room for its listen stream and every
    // device slot.
    let limits = Limits {
        max_web_sessions_per_route: 100,
        max_sessions_per_route: max_streams - 4,
        ..Limits::default()
    };
    let quic_hub = hub(limits);
    let listener = quic_hub.register(route(), LISTENER).unwrap();
    listener.set_shared_streams(max_streams);
    listener.set_web(true);
    let device = signing_key(3);
    listener.set_dial_keys(&[public(&device)]);

    let mut held = Vec::new();
    for index in 1..=3 {
        held.push(quic_hub.web_dial(route(), visitor(index)).unwrap().unwrap());
    }
    assert!(matches!(
        quic_hub.web_dial(route(), visitor(4)).unwrap(),
        Err(DialRefusal::Busy)
    ));
    assert!(
        quic_hub
            .dial(route(), public(&device), LISTENER)
            .unwrap()
            .is_ok()
    );
    drop((held, listener));

    // A WebSocket listener accepts each session on its own socket and does
    // not share QUIC streams, so raising `max_sessions_per_route` to
    // `MAX_STREAMS` does not disable its web shares.
    let ws_hub = hub(Limits {
        max_web_sessions_per_route: 2,
        max_sessions_per_route: max_streams,
        ..Limits::default()
    });
    let ws_listener = ws_hub.register(route(), LISTENER).unwrap();
    ws_listener.set_web(true);
    let _first = ws_hub.web_dial(route(), visitor(10)).unwrap().unwrap();
    let _second = ws_hub.web_dial(route(), visitor(11)).unwrap().unwrap();
    assert!(matches!(
        ws_hub.web_dial(route(), visitor(12)).unwrap(),
        Err(DialRefusal::Busy)
    ));
}

#[test]
fn web_visits_from_many_addresses_are_rate_limited_per_route() {
    // 20 visits/min -> burst of 5 at once. Even when each short-lived visit
    // comes from a distinct IP and finishes before the next, the route's own
    // rate limit stops distributed TLS handshake churn.
    let limits = Limits {
        web_visits_per_minute: 20,
        ..Limits::default()
    };
    let hub = hub(limits);
    let listener = hub.register(route(), LISTENER).unwrap();
    listener.set_web(true);
    let device = signing_key(4);
    listener.set_dial_keys(&[public(&device)]);

    for index in 1..=5 {
        let waiting = hub.web_dial(route(), visitor(index)).unwrap().unwrap();
        drop(waiting);
    }
    assert!(matches!(
        hub.web_dial(route(), visitor(6)).unwrap(),
        Err(DialRefusal::Busy)
    ));
    // The owner's paired device is never slowed by browser visit churn.
    assert!(
        hub.dial(route(), public(&device), LISTENER)
            .unwrap()
            .is_ok()
    );
}

fn numbered_route(seed: u8) -> RouteId {
    RouteId::of(signing_key(seed).verifying_key())
}

#[test]
fn web_enabled_hosts_are_capped_per_relay() {
    let hub = hub(Limits {
        max_web_hosts: 2,
        ..Limits::default()
    });
    let first = hub.register(numbered_route(10), LISTENER).unwrap();
    let second = hub.register(numbered_route(11), LISTENER).unwrap();
    let third = hub.register(numbered_route(12), LISTENER).unwrap();

    assert_eq!(first.set_web(true), Status::Ok);
    assert_eq!(second.set_web(true), Status::Ok);
    // Re-enabling an already-enabled listener stays idempotent.
    assert_eq!(first.set_web(true), Status::Ok);
    // A third concurrent host is refused while both slots are held.
    assert_eq!(third.set_web(true), Status::Busy);

    // Turning web shares off frees the slot.
    assert_eq!(first.set_web(false), Status::Ok);
    assert_eq!(third.set_web(true), Status::Ok);
    assert_eq!(first.set_web(true), Status::Busy);

    // Disconnecting also frees the slot.
    drop(second);
    assert_eq!(first.set_web(true), Status::Ok);
}

#[test]
fn replacing_a_web_enabled_listener_frees_its_web_host_slot() {
    let hub = hub(Limits {
        max_web_hosts: 1,
        ..Limits::default()
    });
    let first_route = numbered_route(15);
    let other_route = numbered_route(16);
    let first = hub.register(first_route, LISTENER).unwrap();
    assert_eq!(first.set_web(true), Status::Ok);

    // Replacing a web-enabled listener starts with web shares off and frees
    // its host slot rather than stranding it at `max_web_hosts`.
    let replacement = hub.register(first_route, LISTENER).unwrap();
    let other = hub.register(other_route, LISTENER).unwrap();
    assert_eq!(other.set_web(true), Status::Ok);
    assert_eq!(replacement.set_web(true), Status::Busy);
    assert_eq!(other.set_web(false), Status::Ok);
    assert_eq!(replacement.set_web(true), Status::Ok);
    drop(first);
}

#[test]
fn acme_challenges_are_capped_per_relay_even_across_listener_churn() {
    use crate::hub::{ACME_HOST_WINDOW, AcmeHosts};
    use std::time::{Duration, Instant};

    let hub = hub(Limits {
        max_web_hosts: 2,
        max_acme_hosts_per_week: 2,
        ..Limits::default()
    });

    // Two distinct hosts publish challenges and disconnect, freeing their
    // concurrent web-host slots while keeping their weekly issuance slots spent.
    let first_route = numbered_route(20);
    let first = hub.register(first_route, LISTENER).unwrap();
    assert_eq!(first.set_web(true), Status::Ok);
    assert_eq!(first.set_acme(Some(acme())), Status::Ok);
    // Retrying or clearing on the same host does not spend another slot.
    assert_eq!(first.set_acme(Some(acme())), Status::Ok);
    assert_eq!(first.set_acme(None), Status::Ok);
    drop(first);

    let second = hub.register(numbered_route(21), LISTENER).unwrap();
    assert_eq!(second.set_web(true), Status::Ok);
    assert_eq!(second.set_acme(Some(acme())), Status::Ok);
    drop(second);

    // A third distinct host can still enable web shares (if it already holds a
    // cert), but cannot publish a DNS-01 challenge once the weekly cap is full.
    let third_route = numbered_route(22);
    let third = hub.register(third_route, LISTENER).unwrap();
    assert_eq!(third.set_web(true), Status::Ok);
    assert_eq!(third.set_acme(Some(acme())), Status::Busy);
    assert_eq!(hub.acme_value(&HostLabel::of(&third_route)), None);
    // Clearing always succeeds even when the budget is full.
    assert_eq!(third.set_acme(None), Status::Ok);

    // An already-admitted host reconnecting within the week can still retry.
    let first_again = hub.register(first_route, LISTENER).unwrap();
    assert_eq!(first_again.set_web(true), Status::Ok);
    assert_eq!(first_again.set_acme(Some(acme())), Status::Ok);

    // Entries expire after the 7-day rolling window.
    let mut budget = AcmeHosts::default();
    let start = Instant::now();
    let host_a = HostLabel::of(&numbered_route(30));
    let host_b = HostLabel::of(&numbered_route(31));
    assert!(budget.allow(host_a, start, 1, LISTENER));
    assert!(!budget.allow(host_b, start + Duration::from_secs(60), 1, LISTENER));
    assert!(budget.allow(host_b, start + ACME_HOST_WINDOW, 1, LISTENER));
}

#[test]
fn one_source_leaves_web_and_certificate_slots_for_others() {
    let hub = hub(Limits {
        max_web_hosts: 8,
        max_acme_hosts_per_week: 8,
        ..Limits::default()
    });
    let listeners: Vec<_> = (1..=3)
        .map(|n| hub.register(numbered_route(n), LISTENER).unwrap())
        .collect();
    for listener in &listeners[..2] {
        assert_eq!(listener.set_web(true), Status::Ok);
        assert_eq!(listener.set_acme(Some(acme())), Status::Ok);
    }
    assert_eq!(listeners[2].set_web(true), Status::Busy);
    listeners[0].set_web(false);
    assert_eq!(listeners[2].set_web(true), Status::Ok);
    assert_eq!(listeners[2].set_acme(Some(acme())), Status::Busy);
    let other = hub
        .register(numbered_route(4), "203.0.113.12".parse().unwrap())
        .unwrap();
    assert_eq!(other.set_web(true), Status::Ok);
    assert_eq!(other.set_acme(Some(acme())), Status::Ok);
}
