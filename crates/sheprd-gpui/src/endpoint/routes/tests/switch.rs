//! What a lost connection says about its route, and what a switch keeps.

use super::*;
use crate::{
    endpoint::Endpoint,
    session_model::{FolderCheckout, FolderCheckouts},
    state::ConnectionStatus,
};
use sheprd_client::{ClientEvent, ConnectTarget, SshFailure};
use std::sync::Arc;

fn endpoint() -> Endpoint {
    let mut endpoint = Endpoint::new(
        "ssh:box".into(),
        "Box".into(),
        ConnectTarget::Ssh {
            target: TAILSCALE.into(),
            session: "default".into(),
        },
        true,
    );
    let mut routes = three_routes();
    let all = [(LAN, Some(5)), (RELAY, Some(45)), (TAILSCALE, Some(8))];
    probe(&mut routes, &all, Instant::now());
    endpoint.routes = Some(routes);
    endpoint
}

fn active(endpoint: &Endpoint) -> &str {
    &endpoint.routes.as_ref().unwrap().active
}

/// Ends the connection for `failure`, as the worker reports it.
fn refuse(endpoint: &mut Endpoint, failure: SshFailure) {
    endpoint.route_failed = true;
    endpoint
        .connection
        .inbox
        .lock()
        .unwrap()
        .apply(ClientEvent::Disconnected {
            reason: failure.to_string(),
            ssh: Some(failure),
        });
    endpoint.poll(Instant::now());
}

#[test]
fn a_host_without_herdr_1_is_not_chased_over_its_other_routes() {
    let mut endpoint = endpoint();
    for _ in 0..3 {
        refuse(&mut endpoint, SshFailure::HerdrMissing);
        assert_eq!(active(&endpoint), TAILSCALE);
    }
    let routes = endpoint.routes.as_ref().unwrap();
    assert!(routes.answered);
    let now = Instant::now();
    assert!(routes.candidates.iter().all(|entry| entry.eligible(now)));

    // A route that does not reach the host is still left at once.
    refuse(&mut endpoint, SshFailure::Unreachable);
    assert_eq!(active(&endpoint), LAN);
    assert!(!endpoint.routes.as_ref().unwrap().answered);
}

#[test]
fn a_route_is_judged_only_once_the_reason_has_arrived() {
    let mut endpoint = endpoint();
    endpoint
        .connection
        .drained
        .store(false, std::sync::atomic::Ordering::Release);
    endpoint.route_failed = true;
    endpoint.poll(Instant::now());
    assert_eq!(
        active(&endpoint),
        TAILSCALE,
        "the reason is still on its way"
    );
    endpoint
        .connection
        .drained
        .store(true, std::sync::atomic::Ordering::Release);
    refuse(&mut endpoint, SshFailure::HerdrMissing);
    assert_eq!(active(&endpoint), TAILSCALE);
}

#[test]
fn a_switch_keeps_the_folder_grouping_and_reads_as_reconnecting() {
    let mut endpoint = endpoint();
    let found = FolderCheckouts::new([("/repo".to_owned(), FolderCheckout::default())].into());
    endpoint.live.folder_checkouts = found.clone();
    endpoint.live.status = ConnectionStatus::Connected;
    endpoint.live.snapshot = Some(Arc::new(crate::sidebar::layout_tests::snapshot(1)));
    assert!(endpoint.switch_route(LAN.into()));
    assert!(endpoint.outage().is_some(), "not a host never seen before");
    assert!(Arc::ptr_eq(&endpoint.live.folder_checkouts, &found));

    // The dial that follows starts from a fresh state, but for the folders.
    endpoint.connect(Default::default(), false);
    assert!(Arc::ptr_eq(&endpoint.live.folder_checkouts, &found));
}

#[test]
fn switches_between_two_looks_are_followed_from_the_first_route() {
    let mut routes = three_routes();
    routes.switch(RELAY.into());
    routes.switch(LAN.into());
    assert_eq!(routes.take_switch().as_deref(), Some(TAILSCALE));
    assert_eq!(routes.take_switch(), None);
    // There and back again moved nothing.
    routes.switch(RELAY.into());
    routes.switch(LAN.into());
    assert_eq!(routes.take_switch(), None);
}
