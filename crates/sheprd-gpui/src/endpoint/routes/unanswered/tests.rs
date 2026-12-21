use super::{
    super::{HostRoutes, ProbeResult, RouteProbe, probe::HostProbeRequest, window},
    *,
};

const DIRECT: &str = "user@devbox";
const RELAY: &str = "user@r-0123456789abcdef.sheprd.invalid";

fn request(routes: &HostRoutes, now: Instant) -> HostProbeRequest {
    window::build_probe_request("id".into(), "devbox".into(), None, routes, now)
}

fn check(routes: &mut HostRoutes, probe: RouteProbe, now: Instant) {
    let results = request(routes, now)
        .targets
        .into_iter()
        .map(|target| ProbeResult {
            target,
            probe,
            detail: None,
        })
        .collect();
    routes.apply_probe(results, now);
}

fn with_relay() -> HostRoutes {
    let mut routes = HostRoutes::new(DIRECT);
    routes.sync_fleet_candidates(&[RELAY.to_owned()]);
    assert!(routes.add_verified_fleet_route(RELAY.to_owned()));
    routes
}

#[test]
fn a_silent_relay_route_is_checked_less_and_less_often() {
    let mut routes = with_relay();
    let start = Instant::now();
    let (mut relay, mut direct) = (Vec::new(), 0);
    for round in 0..60u32 {
        let now = start + PROBE_INTERVAL * round;
        let targets = request(&routes, now).targets;
        direct += usize::from(targets.iter().any(|target| target == DIRECT));
        if targets.iter().any(|target| target == RELAY) {
            relay.push(round);
        }
        check(&mut routes, RouteProbe::Unreachable, now);
    }
    assert_eq!(relay, [0, 2, 6, 14, 24, 34, 44, 54]);
    assert_eq!(direct, 60, "direct routes cost the relay nothing");
}

#[test]
fn an_answer_or_a_fresh_start_checks_a_relay_route_every_time() {
    let mut routes = with_relay();
    let now = Instant::now();
    let asked = |routes: &HostRoutes, now| {
        request(routes, now)
            .targets
            .iter()
            .any(|target| target == RELAY)
    };
    check(&mut routes, RouteProbe::Unreachable, now);
    assert!(!asked(&routes, now + PROBE_INTERVAL));
    routes.unanswered.clear();
    assert!(asked(&routes, now));
    check(&mut routes, RouteProbe::Reachable { rtt_ms: 20 }, now);
    assert!(asked(&routes, now + PROBE_INTERVAL));
}

#[test]
fn an_unproven_fleet_route_waits_too() {
    let mut routes = HostRoutes::new(DIRECT);
    routes.sync_fleet_candidates(&[RELAY.to_owned()]);
    let now = Instant::now();
    assert_eq!(request(&routes, now).pending_fleet_targets, [RELAY]);
    routes.unanswered.note(RELAY, false, now);
    let soon = request(&routes, now + PROBE_INTERVAL);
    assert!(soon.pending_fleet_targets.is_empty());
    let later = request(&routes, now + PROBE_INTERVAL * 2);
    assert_eq!(later.pending_fleet_targets, [RELAY]);
}

#[test]
fn a_round_that_skipped_the_relay_does_not_make_its_reading_fresh() {
    let mut routes = with_relay();
    let age = Duration::from_secs(10);
    let start = Instant::now();
    check(&mut routes, RouteProbe::Unreachable, start);
    assert!(routes.freshly_checked(start, age));
    let skipped = start + PROBE_INTERVAL;
    check(&mut routes, RouteProbe::Unreachable, skipped);
    assert!(!routes.freshly_checked(skipped, age));
    routes.unanswered.clear();
    check(&mut routes, RouteProbe::Unreachable, skipped);
    assert!(routes.freshly_checked(skipped, age));
}
