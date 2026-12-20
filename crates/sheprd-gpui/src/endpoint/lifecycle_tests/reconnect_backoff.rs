use super::*;

#[test]
fn retry_backoff_resets_only_after_sixty_seconds_of_healthy_connection() {
    let (mut endpoint, _server) = connected_endpoint(LOCAL);
    endpoint.attempts = 8;
    let now = Instant::now();
    endpoint.online_since = None;
    endpoint.poll(now);
    endpoint.poll(now + Duration::from_secs(59));
    assert_eq!(endpoint.base_retry_delay(), Duration::from_secs(30));
    endpoint.poll(now + Duration::from_secs(60));
    assert_eq!(endpoint.attempts, 0);
    assert_eq!(endpoint.retry_delay(), Duration::from_millis(500));
    endpoint.connection.handle.as_ref().unwrap().disconnect();
    endpoint.poll(now + Duration::from_secs(61));
    assert_eq!(
        endpoint.retry_at,
        now + Duration::from_secs(61) + Duration::from_millis(500)
    );
    assert!(endpoint.online_since.is_none());
}

#[test]
fn retry_backoff_doubles_from_half_a_second_to_thirty_seconds() {
    let mut endpoint = Endpoint::new(
        LOCAL.into(),
        LOCAL.into(),
        ConnectTarget::Socket("/nonexistent".into()),
        true,
    );
    let delays: Vec<_> = (0..10)
        .map(|attempts| {
            endpoint.attempts = attempts;
            endpoint.base_retry_delay().as_millis()
        })
        .collect();
    assert_eq!(
        delays,
        [
            500, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000, 30000
        ]
    );
    endpoint.attempts = u32::MAX;
    assert_eq!(endpoint.base_retry_delay(), Duration::from_secs(30));
}

#[test]
fn hosts_that_dropped_together_retry_apart() {
    let delays: Vec<Duration> = (0..14)
        .map(|index| {
            let mut endpoint = Endpoint::new(
                format!("ssh:build-{index:02}"),
                "build".into(),
                ConnectTarget::Socket("/nonexistent".into()),
                true,
            );
            endpoint.attempts = 0;
            assert_eq!(
                endpoint.retry_delay(),
                Duration::from_millis(500),
                "the first retry is quick"
            );
            endpoint.attempts = 5;
            let delay = endpoint.retry_delay();
            assert!(
                delay <= endpoint.base_retry_delay() && delay >= Duration::from_secs(12),
                "{delay:?}"
            );
            assert_eq!(delay, endpoint.retry_delay(), "a host keeps its turn");
            delay
        })
        .collect();
    let mut distinct = delays.clone();
    distinct.sort();
    distinct.dedup();
    assert!(distinct.len() >= 10, "{delays:?}");
}

#[test]
fn brief_success_preserves_backoff_and_disconnect_restarts_stability_window() {
    let (mut endpoint, _server) = connected_endpoint(LOCAL);
    endpoint.attempts = 8;
    let now = Instant::now();
    endpoint.online_since = None;
    endpoint.poll(now);
    endpoint.poll(now + Duration::from_secs(59));
    endpoint.connection.handle.as_ref().unwrap().disconnect();
    endpoint.poll(now + Duration::from_secs(59));
    assert_eq!(endpoint.attempts, 8);
    assert!(endpoint.online_since.is_none());
    assert_eq!(
        endpoint.retry_at,
        now + Duration::from_secs(59) + endpoint.retry_delay()
    );
    endpoint.connect(ConnectOptions::default(), false);
    assert_eq!(
        endpoint.attempts, 9,
        "automatic retry must preserve failed attempts"
    );
    assert!(endpoint.online_since.is_none());
}

#[gpui::test]
fn changed_target_and_manual_reconnect_reset_retry_history(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = cx.add_window_view(|window, cx| {
        Fixture(cx.new(|cx| crate::sidebar::layout_tests::fixture_window(window, cx)))
    });
    let view = fixture.update(cx, |fixture, _| fixture.0.clone());
    view.update(cx, |view, cx| {
        let host = SavedHost {
            id: "test".into(),
            label: "Test".into(),
            target: "unused".into(),
            session: "default".into(),
            enabled: true,
        };
        view.reconcile_catalog(vec![host.clone()], Vec::new(), cx);
        view.endpoints[1].attempts = 8;
        view.reconcile_catalog(vec![host.clone()], Vec::new(), cx);
        assert_eq!(
            view.endpoints[1].attempts, 8,
            "unchanged catalog preserves backoff"
        );
        view.reconcile_catalog(
            vec![SavedHost {
                session: "changed".into(),
                ..host
            }],
            Vec::new(),
            cx,
        );
        assert_eq!(view.endpoints[1].attempts, 0);
        assert!(view.endpoints[1].online_since.is_none());
        view.endpoints[0].attempts = 8;
        view.reconnect(cx); // Explicit isolated missing socket, never SSH/discovery.
        assert_eq!(
            view.endpoints[0].attempts, 1,
            "manual reconnect starts a fresh first attempt"
        );
        assert_eq!(view.endpoints[0].base_retry_delay(), Duration::from_secs(1));
    });
}

const RELAY: &str = "user@r-0123456789abcdef.sheprd.invalid";

fn failing_endpoint_with_relay() -> Endpoint {
    let mut endpoint = Endpoint::new(
        "ssh:test".into(),
        "Test".into(),
        ConnectTarget::Ssh {
            target: "user@devbox".into(),
            session: "default".into(),
        },
        true,
    );
    let mut routes = routes::HostRoutes::new("user@devbox");
    routes.sync_fleet_candidates(&[RELAY.to_owned()]);
    assert!(routes.add_verified_fleet_route(RELAY.to_owned()));
    endpoint.routes = Some(routes);
    endpoint.attempts = 8;
    endpoint
}

#[test]
fn failing_over_to_another_route_keeps_the_failed_attempts() {
    let mut endpoint = failing_endpoint_with_relay();
    endpoint.handle_route_failure(Instant::now());
    assert_eq!(
        endpoint.saved_ssh().map(|(target, _)| target),
        Some(RELAY),
        "the live connection moved to the relay"
    );
    assert_eq!(endpoint.attempts, 8);
}

#[test]
fn only_a_route_that_answered_makes_an_unasked_switch_a_fresh_start() {
    for (probe, attempts) in [
        (routes::RouteProbe::Unreachable, 8),
        (routes::RouteProbe::Unknown, 8),
        (routes::RouteProbe::Reachable { rtt_ms: 20 }, 0),
    ] {
        let mut endpoint = failing_endpoint_with_relay();
        let result = routes::ProbeResult {
            target: RELAY.into(),
            probe,
            detail: None,
        };
        let routes = endpoint.routes.as_mut().unwrap();
        routes.apply_probe(vec![result], Instant::now());
        assert!(endpoint.switch_route_unasked(RELAY.into()));
        assert_eq!(endpoint.attempts, attempts, "{probe:?}");
    }
}
