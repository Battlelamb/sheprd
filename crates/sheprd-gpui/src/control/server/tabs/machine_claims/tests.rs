use crate::control::server::tabs::machine_claims::*;

fn caller(id: &str) -> Caller {
    Caller {
        terminal_id: Some(id.into()),
        ..Caller::default()
    }
}
fn busy(response: Response) {
    assert!(matches!(
        response,
        Response::Error {
            code: ErrorCode::Busy,
            ..
        }
    ));
}
fn done(response: Response) {
    assert!(matches!(response, Response::Done { .. }));
}

#[test]
fn reservations_exclude_other_panes_and_release_only_the_owner() {
    let mut reservations = Reservations::default();
    let now = Instant::now();
    done(reservations.change(&caller("a"), "one", false, now, Ok(())));
    busy(reservations.change(&caller("b"), "one", false, now, Ok(())));
    busy(reservations.change(&caller("b"), "one", true, now, Ok(())));
    assert!(matches!(
        reservations.check(&caller("b"), "one", now),
        Some(Response::Error {
            code: ErrorCode::Busy,
            ..
        })
    ));
    done(reservations.change(&caller("b"), "two", false, now, Ok(())));
    done(reservations.change(&caller("a"), "one", true, now, Ok(())));
    done(reservations.change(&caller("b"), "one", false, now, Ok(())));
}

#[test]
fn use_renews_and_expiry_allows_recovery_without_stale_release() {
    let mut reservations = Reservations::default();
    let now = Instant::now();
    done(reservations.change(&caller("a"), "one", false, now, Ok(())));
    assert!(
        reservations
            .check(&caller("a"), "one", now + IDLE / 2)
            .is_none()
    );
    busy(reservations.change(&caller("b"), "one", false, now + IDLE, Ok(())));
    done(reservations.change(&caller("b"), "one", false, now + IDLE * 2, Ok(())));
    busy(reservations.change(&caller("a"), "one", true, now + IDLE * 2, Ok(())));
}

#[test]
fn anonymous_callers_cannot_claim_and_daemons_disambiguate_panes() {
    let mut reservations = Reservations::default();
    let now = Instant::now();
    assert!(matches!(
        reservations.change(&Caller::default(), "one", false, now, Ok(())),
        Response::Error {
            code: ErrorCode::InvalidRequest,
            ..
        }
    ));
    let a = caller("same");
    let b = Caller {
        daemon_socket: Some("other".into()),
        ..a.clone()
    };
    done(reservations.change(&a, "one", false, now, Ok(())));
    busy(reservations.change(&b, "one", false, now, Ok(())));
}

#[test]
fn full_capacity_allows_renewal_and_release_but_not_new_or_expired_claims() {
    let mut reservations = Reservations::default();
    let now = Instant::now();
    let full = || {
        Err(crate::machine::Error::Capacity {
            in_use: 2,
            limit: 2,
        })
    };
    done(reservations.change(&caller("a"), "one", false, now, Ok(())));
    done(reservations.change(&caller("a"), "one", false, now + IDLE / 2, full()));
    assert_eq!(reservations.0["one"].until, now + IDLE / 2 + IDLE);
    busy(reservations.change(&caller("b"), "one", false, now + IDLE, full()));
    busy(reservations.change(&caller("b"), "two", false, now + IDLE, full()));
    done(reservations.change(&caller("a"), "one", true, now + IDLE, full()));
    busy(reservations.change(&caller("a"), "one", false, now + IDLE, full()));
    done(reservations.change(&caller("a"), "one", false, now + IDLE, Ok(())));
    busy(reservations.change(&caller("a"), "one", false, now + IDLE * 2, full()));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn remote_lending_admission_checks_setting_and_other_vms(cx: &mut gpui::TestAppContext) {
    use crate::{
        control::protocol::Via, machine::lend::Survey, sidebar::layout_tests::fixture_window,
    };

    let (view, cx) = cx.add_window_view(fixture_window);
    let lent = Caller {
        via: Some(Via::Lend {
            borrower: "workstation".to_owned(),
            owner: "pane:1".to_owned(),
        }),
        ..Caller::default()
    };
    let quiet = Survey {
        vms: 0,
        tart: false,
    };
    let busy_host = Survey {
        vms: 1,
        tart: false,
    };

    cx.cx.update(|cx| {
        assert!(not_lending(&Caller::default(), busy_host, cx).is_none());
        assert!(not_lending(&lent, quiet, cx).is_none());
        assert!(matches!(
            not_lending(&lent, busy_host, cx),
            Some(Response::Error {
                code: ErrorCode::Unsupported,
                ..
            })
        ));
    });

    view.update(cx, |view, _| view.config.machine.lend = false);
    cx.cx.update(|cx| {
        assert!(not_lending(&Caller::default(), quiet, cx).is_none());
        assert!(matches!(
            not_lending(&lent, quiet, cx),
            Some(Response::Error {
                code: ErrorCode::Unsupported,
                ..
            })
        ));
    });
}

fn mcp(session: &str, pane: Option<&str>) -> Caller {
    Caller {
        pane_id: pane.map(str::to_owned),
        via: Some(Via::Mcp {
            client: Some("Cursor".into()),
            session: Some(session.into()),
        }),
        ..Caller::default()
    }
}

#[test]
fn an_mcp_session_owns_its_reservation_apart_from_panes_and_other_sessions() {
    let mut reservations = Reservations::default();
    let now = Instant::now();
    done(reservations.change(&mcp("s1", None), "one", false, now, Ok(())));
    // The same pane through another session, or without MCP, is someone else.
    busy(reservations.change(&mcp("s2", Some("p1")), "one", false, now, Ok(())));
    busy(reservations.change(&caller("p1"), "one", false, now, Ok(())));
    assert!(
        reservations
            .check(&mcp("s1", Some("p1")), "one", now)
            .is_none()
    );
    done(reservations.change(&mcp("s1", None), "one", true, now, Ok(())));
    done(reservations.change(&caller("p1"), "one", false, now, Ok(())));
    busy(reservations.change(&mcp("s1", Some("p1")), "one", false, now, Ok(())));
}

#[test]
fn driving_needs_a_reservation_of_ones_own() {
    let mut reservations = Reservations::default();
    let now = Instant::now();
    assert!(matches!(
        reservations.require(&mcp("s1", None), "one", now),
        Some(Response::Error {
            code: ErrorCode::InvalidRequest,
            ..
        })
    ));
    done(reservations.change(&mcp("s1", None), "one", false, now, Ok(())));
    assert!(reservations.require(&mcp("s1", None), "one", now).is_none());
    assert!(matches!(
        reservations.require(&mcp("s2", None), "one", now),
        Some(Response::Error {
            code: ErrorCode::Busy,
            ..
        })
    ));
    // Expired, it is no one's: reserve again.
    assert!(
        reservations
            .require(&mcp("s1", None), "one", now + IDLE * 2)
            .is_some()
    );
}

#[test]
fn remote_reads_renew_existing_owner_claims_without_creating_or_resurrecting_claims() {
    let mut remote = RemoteReservations::default();
    let now = Instant::now();

    // Unclaimed reader renewing does not create a claim.
    remote.renew("s1", "studio", "dev", now, now);
    assert!(
        remote
            .require(&mcp("s1", None), "studio", "Studio", "dev", now)
            .is_some()
    );

    // Owner claims, then reads at 10m keep the claim alive past the initial 15m TTL.
    remote.record("s1", "studio", "Studio", "dev", now, now);
    let t10 = now + Duration::from_secs(10 * 60);
    remote.renew("s1", "studio", "dev", t10, t10);
    let t20 = now + Duration::from_secs(20 * 60);
    assert!(
        remote
            .require(&mcp("s1", None), "studio", "Studio", "dev", t20)
            .is_none()
    );

    // A 10-minute command dispatched at t20 and completing at t30 keeps local
    // expiry aligned with dispatch time (t20 + 15m = t35), never t30 + 15m = t45.
    let t30 = now + Duration::from_secs(30 * 60);
    remote.renew("s1", "studio", "dev", t20, t30);
    let t36 = now + Duration::from_secs(36 * 60);
    assert!(
        remote
            .require(&mcp("s1", None), "studio", "Studio", "dev", t36)
            .is_some()
    );

    // Another session's read cannot renew s1's lease, and an expired lease cannot be resurrected.
    remote.record("s1", "studio", "Studio", "dev", t36, t36);
    let t46 = now + Duration::from_secs(46 * 60);
    remote.renew("s2", "studio", "dev", t46, t46);
    let t52 = now + Duration::from_secs(52 * 60);
    remote.renew("s1", "studio", "dev", t52, t52);
    assert!(
        remote
            .require(&mcp("s1", None), "studio", "Studio", "dev", t52)
            .is_some()
    );
}
