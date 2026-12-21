//! A fleet host on this computer's network: its direct route comes with its
//! relay route, is proven the same way, and takes over from the relay.

use super::*;

const FLEET_RELAY: &str = "me@r-0123456789abcdef.sheprd.invalid";
const FLEET_DIRECT: &str = "me@d-0123456789abcdef.sheprd.invalid";

#[test]
fn a_direct_fleet_route_is_proven_before_use_then_preferred_over_the_relay() {
    let now = Instant::now();
    let mut routes = HostRoutes::new(FLEET_RELAY);
    let both = [FLEET_RELAY.to_owned(), FLEET_DIRECT.to_owned()];
    routes.sync_fleet_candidates(&both);
    assert_eq!(routes.pending_fleet_targets, vec![FLEET_DIRECT.to_owned()]);
    assert!(
        !routes
            .candidates
            .iter()
            .any(|entry| entry.target == FLEET_DIRECT),
        "not a route until its host keys are checked"
    );

    assert!(routes.add_verified_fleet_route(FLEET_DIRECT.into()));
    let direct = routes
        .candidates
        .iter()
        .find(|entry| entry.target == FLEET_DIRECT)
        .unwrap();
    assert_eq!(direct.kind, RouteKind::Lan);

    // Connected over the relay, the host moves once the direct route has
    // kept answering, whatever either one's ping.
    let answering = [(FLEET_DIRECT, Some(40)), (FLEET_RELAY, Some(20))];
    for _ in 0..2 {
        probe(&mut routes, &answering, now);
        assert_eq!(routes.choose_route(true, now), None);
    }
    probe(&mut routes, &answering, now);
    assert_eq!(
        routes.choose_route(true, now).as_deref(),
        Some(FLEET_DIRECT)
    );
}

#[test]
fn away_from_the_network_the_relay_carries_the_host() {
    let now = Instant::now();
    let mut routes = HostRoutes::new(FLEET_RELAY);
    routes.sync_fleet_candidates(&[FLEET_RELAY.to_owned(), FLEET_DIRECT.to_owned()]);
    routes.add_verified_fleet_route(FLEET_DIRECT.into());
    routes.active = FLEET_DIRECT.into();
    probe(
        &mut routes,
        &[(FLEET_DIRECT, None), (FLEET_RELAY, Some(20))],
        now,
    );
    routes.record_failure(FLEET_DIRECT, false, now);
    assert_eq!(
        routes.choose_route(false, now).as_deref(),
        Some(FLEET_RELAY)
    );

    // Its addresses gone from the host's record, the route goes too.
    routes.active = FLEET_RELAY.into();
    let outcome = routes.sync_fleet_candidates(&[FLEET_RELAY.to_owned()]);
    assert!(outcome.candidates_changed);
    assert!(!outcome.active_removed);
    assert!(
        !routes
            .candidates
            .iter()
            .any(|entry| entry.target == FLEET_DIRECT)
    );
}
