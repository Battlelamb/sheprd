//! Restarting local daemons (`sheprd-remote-control`, `herdr-core`), failed
//! relay listeners, and Fleet machines' daemons from Settings.

use super::fleet::{page as fleet_page, serial};
use super::remote_control::{click, draw};
use super::*;
use crate::{
    fleet::{Fleet, Standing, restart::Service},
    remote::{Health, Supervisor},
    settings_window::controls::CoreRestart,
};
use sheprd_client::ConnectTarget;
use sheprd_remote_control::control::{RelayState, RelayStatus};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

static LOCAL_RESTARTS: AtomicUsize = AtomicUsize::new(0);
static CORE_RESTARTS: AtomicUsize = AtomicUsize::new(0);
static FLEET_CALLS: Mutex<Vec<(String, Service)>> = Mutex::new(Vec::new());

fn record_local_restart(
    _: &crate::config::RemoteConfig,
) -> crate::Result<crate::remote::service::Outcome> {
    LOCAL_RESTARTS.fetch_add(1, Ordering::SeqCst);
    Ok(crate::remote::service::Outcome::Started)
}

fn record_local_restart_err(
    _: &crate::config::RemoteConfig,
) -> crate::Result<crate::remote::service::Outcome> {
    LOCAL_RESTARTS.fetch_add(1, Ordering::SeqCst);
    Err(crate::Error::from(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "missing sheprd-remote-control binary",
    )))
}

fn record_core_ok() -> Result<(), crate::core_terminals::Error> {
    CORE_RESTARTS.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

fn record_core_err() -> Result<(), crate::core_terminals::Error> {
    CORE_RESTARTS.fetch_add(1, Ordering::SeqCst);
    Err(crate::core_terminals::Error::NotBundled)
}

fn record_fleet_ok(
    target: &ConnectTarget,
    service: Service,
    _: &AtomicBool,
) -> Result<(), crate::fleet::Error> {
    let label = match target {
        ConnectTarget::Ssh { target, .. } => target.clone(),
        _ => "other".into(),
    };
    FLEET_CALLS.lock().unwrap().push((label, service));
    Ok(())
}

fn record_fleet_err(
    _: &ConnectTarget,
    _: Service,
    _: &AtomicBool,
) -> Result<(), crate::fleet::Error> {
    Err(crate::fleet::Error::NotRunning)
}

#[gpui::test]
fn remote_control_status_row_and_failed_relay_offer_restart(cx: &mut TestAppContext) {
    let _serial = serial();
    LOCAL_RESTARTS.store(0, Ordering::SeqCst);
    let (view, cx, _) = remote_control::page(cx);
    cx.update(|_, cx| {
        cx.global_mut::<Supervisor>()
            .set_restart_for_tests(record_local_restart);
        Supervisor::set_health(cx, Health::NotRunning("refused".into()), None);
    });
    draw(cx);
    assert!(cx.debug_bounds("remote-status-restart").is_some());
    click(cx, "remote-status-restart");
    assert_eq!(LOCAL_RESTARTS.load(Ordering::SeqCst), 1);

    // A failed relay row shows a Reconnect button that restarts the daemon.
    let endpoint = "https://relay.example.org".to_owned();
    view.update(cx, |view, cx| {
        view.config.remote.relays = Some(vec![endpoint.clone().into()]);
        cx.notify();
    });
    let mut status = remote_control::status();
    status.relays.insert(
        endpoint,
        RelayStatus {
            label: Default::default(),
            state: RelayState::Failed {
                error: "the relay answered Forbidden".into(),
            },
            token: false,
            static_share_max_secs: None,
        },
    );
    cx.update(|_, cx| Supervisor::set_health(cx, Health::Running(Box::new(status)), None));
    draw(cx);
    assert!(cx.debug_bounds("remote-relay-0-reconnect").is_some());
    click(cx, "remote-relay-0-reconnect");
    assert_eq!(LOCAL_RESTARTS.load(Ordering::SeqCst), 2);
}

#[gpui::test]
fn configuration_page_restarts_local_daemons_with_immediate_feedback(cx: &mut TestAppContext) {
    let _serial = serial();
    LOCAL_RESTARTS.store(0, Ordering::SeqCst);
    CORE_RESTARTS.store(0, Ordering::SeqCst);
    let (view, cx, _) = remote_control::page(cx);
    cx.update(|_, cx| {
        cx.global_mut::<Supervisor>()
            .set_restart_for_tests(record_local_restart);
    });
    view.update(cx, |view, cx| {
        view.section = Section::Configuration;
        view.controls.core_restart_io = Some(record_core_ok);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("config-daemon-remote-restart").is_some());
    click(cx, "config-daemon-remote-restart");
    assert_eq!(LOCAL_RESTARTS.load(Ordering::SeqCst), 1);

    if !cfg!(feature = "mas") {
        assert!(cx.debug_bounds("config-daemon-core-restart").is_some());
        // Synchronous pending state before background completion.
        view.update(cx, |view, cx| {
            view.restart_core_daemon(cx);
            assert_eq!(view.controls.core_restart, CoreRestart::Restarting);
            // Second trigger while restarting is ignored.
            view.restart_core_daemon(cx);
        });
        cx.run_until_parked();
        assert_eq!(CORE_RESTARTS.load(Ordering::SeqCst), 1);
        assert_eq!(
            view.read_with(cx, |view, _| view.controls.core_restart.clone()),
            CoreRestart::Idle
        );

        // Failure clears pending state and records the error in place.
        view.update(cx, |view, cx| {
            view.controls.core_restart_io = Some(record_core_err);
            view.restart_core_daemon(cx);
        });
        cx.run_until_parked();
        assert!(matches!(
            view.read_with(cx, |view, _| view.controls.core_restart.clone()),
            CoreRestart::Failed(_)
        ));
    }
}

#[gpui::test]
fn fleet_page_restarts_local_down_daemon_and_remote_machines(cx: &mut TestAppContext) {
    let _serial = serial();
    LOCAL_RESTARTS.store(0, Ordering::SeqCst);
    FLEET_CALLS.lock().unwrap().clear();

    let cx = fleet_page(cx, false);
    cx.update(|_, cx| {
        cx.global_mut::<Supervisor>()
            .set_restart_for_tests(record_local_restart);
        Supervisor::set_health(cx, Health::NotRunning("refused".into()), None);
        Fleet::refresh(cx);
    });
    cx.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("fleet-restart-remote").is_some());
    click(cx, "fleet-restart-remote");
    assert_eq!(LOCAL_RESTARTS.load(Ordering::SeqCst), 1);

    // A failed local restart saves Supervisor::failure and Fleet surfaces that
    // reason in the callout instead of hiding it behind Health::NotRunning.
    cx.update(|_, cx| {
        cx.global_mut::<Supervisor>()
            .set_restart_for_tests(record_local_restart_err);
    });
    click(cx, "fleet-restart-remote");
    cx.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("fleet-restart-remote").is_some());
    let description = cx.update(|_, cx| {
        let health = Supervisor::health(cx);
        let failure = Supervisor::failure(cx);
        assert!(failure.is_some());
        pages::fleet::fleet_needs_remote_description(
            &health,
            failure.as_deref(),
            Supervisor::busy(cx),
        )
    });
    let Some(text) = description else {
        panic!("callout should show restart failure");
    };
    assert!(
        text.contains("missing sheprd-remote-control binary"),
        "expected supervisor failure in Fleet callout, got: {text}"
    );
    assert!(
        !text.contains("refused"),
        "supervisor failure should replace generic connection error: {text}"
    );
}

#[gpui::test]
fn fleet_machines_restart_individual_and_all_services(cx: &mut TestAppContext) {
    let _serial = serial();
    FLEET_CALLS.lock().unwrap().clear();
    let (view, cx) = cx.add_window_view(skill_fixture);
    let config = crate::config::RemoteConfig {
        enabled: true,
        ..Default::default()
    };
    cx.update(|_, cx| {
        Supervisor::fixture(cx, config, |_, request| {
            let sheprd_remote_control::control::Request::Fleet(ask) = request else {
                return Ok(sheprd_remote_control::control::Response::Done);
            };
            use sheprd_remote_control::control::fleet::{
                HostKind, HostView, Kind, MemberView, View,
                sync::{Answer, Ask},
            };
            let answer = match ask.as_ref() {
                Ask::Status => Answer::Status {
                    view: Some(Box::new(View {
                        tunneled: Vec::new(),
                        online: Vec::new(),
                        anchor: None,
                        follow_parent: None,
                        followers: Vec::new(),
                        active_relays: Default::default(),
                        full: None,
                        split: None,
                        stuck_since_ms: None,
                        fleet: "f".repeat(64),
                        me: "a".into(),
                        members: vec![MemberView {
                            id: "a".into(),
                            name: "studio".into(),
                            kind: Kind::Computer,
                            admitted_by: None,
                        }],
                        hosts: vec![HostView {
                            id: "ha".into(),
                            name: "studio".into(),
                            kind: HostKind::Member,
                            user: "me".into(),
                            added_by: "a".into(),
                            grants: Vec::new(),
                            relays: Vec::new(),
                            target: None,
                            direct_target: None,
                            ssh_host_keys: Vec::new(),
                            rev: 1,
                            held: false,
                            flagged: false,
                        }],
                        removed: 0,
                        equivocating: Vec::new(),
                        suspended: Vec::new(),
                        pending: 0,
                        heads: vec!["h".into()],
                        locators: Vec::new(),
                        hosted: None,
                    })),
                    me: Some("a".into()),
                },
                Ask::Joins => Answer::Joins { joins: Vec::new() },
                Ask::RemovedHosts | Ask::RemovedMemberHosts => Answer::Hosts { hosts: Vec::new() },
                _ => Answer::Done,
            };
            Ok(sheprd_remote_control::control::Response::Fleet(Box::new(
                answer,
            )))
        });
        Supervisor::set_health(
            cx,
            Health::Running(Box::new(remote_control::status())),
            None,
        );
        Fleet::install(cx);
    });
    view.update_in(cx, |view, window, cx| {
        view.fleet.restart_io = Some(record_fleet_ok);
        view.select_section(Section::Fleet, window, cx);
    });
    cx.simulate_resize(size(px(960.), px(2400.)));
    cx.run_until_parked();
    let owner = view.entity_id();
    let reachable: std::collections::BTreeMap<String, crate::device_tags::Daemon> = [
        (
            "ssh:m4-pro-1".into(),
            crate::device_tags::Daemon::Remote(ConnectTarget::Ssh {
                target: "m4-pro-1".into(),
                session: "default".into(),
            }),
        ),
        (
            "ssh:plain-box".into(),
            crate::device_tags::Daemon::Remote(ConnectTarget::Ssh {
                target: "plain-box".into(),
                session: "default".into(),
            }),
        ),
    ]
    .into_iter()
    .collect();
    cx.update(|_, cx| {
        Fleet::set_standing(cx, "ssh:m4-pro-1", Standing::Member);
        Fleet::set_standing(cx, "ssh:plain-box", Standing::Agent);
        Fleet::reach(cx, owner, &reachable, &std::collections::BTreeMap::new());
    });
    draw(cx);
    assert!(cx.debug_bounds("fleet-machine-0-restart").is_some());
    assert!(cx.debug_bounds("fleet-machine-1-restart").is_some());
    assert!(cx.debug_bounds("fleet-restart-all").is_some());

    click(cx, "fleet-restart-all");
    cx.run_until_parked();
    let calls = FLEET_CALLS.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            ("m4-pro-1".to_owned(), Service::RemoteControl),
            ("plain-box".to_owned(), Service::RelayAgent),
        ]
    );
    draw(cx);
    assert!(cx.debug_bounds("fleet-error").is_none());

    // Failure surfaces on the Fleet page and clears acting state.
    view.update(cx, |view, _| {
        view.fleet.restart_io = Some(record_fleet_err);
    });
    click(cx, "fleet-machine-0-restart");
    cx.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("fleet-error").is_some());
    assert!(!cx.update(|_, cx| Fleet::acting(cx, "ssh:m4-pro-1")));
}
