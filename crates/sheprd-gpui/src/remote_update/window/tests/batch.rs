//! Batch updates across a whole fleet or every connected machine: planning,
//! fleet matching and route deduplication, local-last ordering, and disconnect
//! cleanup.
use super::*;
use crate::{
    fleet::{Fleet, Standing},
    remote_update::{Phase, Remote, Scope},
};
use sheprd_remote_control::control::fleet::{HostKind, HostView, Kind, MemberView, View};

fn add_ssh(
    view: &mut SheprdWindow,
    id: &str,
    label: &str,
    target: &str,
    read: Result<Remote, Error>,
) -> Machine {
    let connect = ConnectTarget::Ssh {
        target: target.into(),
        session: "default".into(),
    };
    let machine = Machine::of(&connect).unwrap();
    let mut endpoint = Endpoint::new(id.into(), label.into(), connect.clone(), true);
    endpoint.never_connect();
    endpoint.live.status = crate::state::ConnectionStatus::Connected;
    endpoint.live.snapshot = view.live.snapshot.clone();
    view.endpoints.push(endpoint);
    view.remote_updates.install_for_test(
        Wanted {
            machine: machine.clone(),
            label: label.into(),
            endpoint: Some(id.into()),
            host: Host::new(&connect).unwrap(),
        },
        read,
    );
    machine
}

fn fleet_view() -> View {
    let host = |id: &str, name: &str, kind, added_by: &str, target: Option<&str>| HostView {
        id: id.into(),
        name: name.into(),
        kind,
        user: "me".into(),
        added_by: added_by.into(),
        grants: vec!["me-id".into()],
        relays: Vec::new(),
        target: target.map(str::to_owned),
        direct_target: None,
        ssh_host_keys: Vec::new(),
        rev: 1,
        held: false,
        flagged: false,
    };
    View {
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
        me: "me-id".into(),
        members: vec![
            MemberView {
                id: "me-id".into(),
                name: "MacBook".into(),
                kind: Kind::Computer,
                admitted_by: None,
            },
            MemberView {
                id: "studio-member".into(),
                name: "Studio".into(),
                kind: Kind::Computer,
                admitted_by: Some("me-id".into()),
            },
            MemberView {
                id: "phone-id".into(),
                name: "iPhone".into(),
                kind: Kind::Phone,
                admitted_by: Some("me-id".into()),
            },
        ],
        hosts: vec![
            // This computer's own host entry: never treated as a remote host.
            host(
                "aa".repeat(32).as_str(),
                "MacBook",
                HostKind::Member,
                "me-id",
                None,
            ),
            // Reachable fleet computer (will match by target).
            host(
                "bb".repeat(32).as_str(),
                "Studio",
                HostKind::Member,
                "studio-member",
                Some("me@r-studio.sheprd.invalid"),
            ),
            // Offline fleet computer (its own member id owns its HostKind::Member entry).
            host(
                "cc".repeat(32).as_str(),
                "Mini",
                HostKind::Member,
                "mini-member",
                Some("me@r-mini.sheprd.invalid"),
            ),
            // Offline shared Sheprd host added by this computer: must NOT be confused with self.
            host(
                "ee".repeat(32).as_str(),
                "SharedBox",
                HostKind::Sheprd,
                "me-id",
                Some("me@r-shared.sheprd.invalid"),
            ),
            // Plain SSH agent host: runs no Sheprd app, excluded from fleet updates.
            host(
                "dd".repeat(32).as_str(),
                "build-01",
                HostKind::Agent,
                "me-id",
                Some("deploy@r-build.sheprd.invalid"),
            ),
        ],
        removed: 0,
        equivocating: Vec::new(),
        suspended: Vec::new(),
        pending: 0,
        heads: vec!["h".into()],
        locators: Vec::new(),
        hosted: None,
    }
}

#[gpui::test]
fn everywhere_batch_includes_offered_and_current_and_ignores_missing(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    view.update_in(cx, |view, _, cx| {
        add_ssh(
            view,
            "ssh:studio",
            "Studio",
            "me@studio",
            Ok(offered("20261101.1", "20261109.2")),
        );
        add_ssh(
            view,
            "ssh:mini",
            "Mini",
            "me@mini",
            Ok(Remote {
                phase: Phase::Current,
                latest: None,
                current: Some("20261101.1".into()),
                detail: None,
            }),
        );
        // Plain SSH server with no Sheprd: silently ignored in Scope::Everywhere.
        add_ssh(view, "ssh:plain", "Plain", "me@plain", Err(Error::Missing));
        // Machine with Sheprd not open: reported in skipped.
        add_ssh(view, "ssh:off", "Off", "me@off", Err(Error::NotRunning));

        let batch = view.plan_batch_remote_update(Scope::Everywhere, None, cx);
        let labels: Vec<&str> = batch.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["Studio", "Mini"]);
        assert!(batch.items[0].offered);
        assert!(!batch.items[1].offered);
        assert!(batch.skipped.iter().any(|s| s.label == "Off"));
        assert!(!batch.skipped.iter().any(|s| s.label == "Plain"));
    });
}

#[gpui::test]
fn fleet_batch_selects_fleet_hosts_deduplicates_routes_and_lists_offline(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| Fleet::install(cx));
    view.update_in(cx, |view, _, cx| {
        let fleet = fleet_view();
        // Same fleet host reached via relay SSH (offered) and via a second profile.
        let relay_id = format!(
            "ssh:{}",
            crate::fleet::saved::device_id(&"bb".repeat(32)).unwrap()
        );
        add_ssh(
            view,
            &relay_id,
            "Studio",
            "me@r-studio.sheprd.invalid",
            Ok(offered("20261101.1", "20261109.2")),
        );
        // Non-fleet SSH host: must be excluded from Scope::Fleet.
        add_ssh(
            view,
            "ssh:outsider",
            "Outsider",
            "me@outsider",
            Ok(offered("20261101.1", "20261109.2")),
        );
        // Another proven fleet member without a matching saved profile id.
        add_ssh(
            view,
            "ssh:direct-member",
            "DirectMember",
            "me@direct-member",
            Ok(Remote {
                phase: Phase::Current,
                latest: None,
                current: Some("20261101.1".into()),
                detail: None,
            }),
        );
        Fleet::set_standing(cx, "ssh:direct-member", Standing::Member);

        let batch = view.plan_batch_remote_update(Scope::Fleet, Some(&fleet), cx);
        let labels: Vec<&str> = batch.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["Studio", "DirectMember"]);
        // Offline fleet hosts (both Member and Sheprd) are reported; plain agent host and non-fleet host are not.
        assert!(
            batch
                .skipped
                .iter()
                .any(|s| s.label == "Mini" && s.reason == "offline"),
            "{:?}",
            batch.skipped
        );
        assert!(
            batch
                .skipped
                .iter()
                .any(|s| s.label == "SharedBox" && s.reason == "offline"),
            "{:?}",
            batch.skipped
        );
        assert!(!batch.skipped.iter().any(|s| s.label == "build-01"));
        assert!(!batch.skipped.iter().any(|s| s.label == "Outsider"));
    });
}

#[gpui::test]
fn pending_local_waits_for_earlier_single_host_and_other_window_requests(
    cx: &mut gpui::TestAppContext,
) {
    use crate::remote_update::batch::{
        begin_in_flight, in_flight_count, local_update_pending, request_local_when_idle,
    };
    let (win_a, _) = cx.add_window_view(fixture_window);
    let (win_b, cx) = cx.add_window_view(fixture_window);

    // Window A has an earlier single-host install request already in flight.
    let (m1, id1) = cx.update(|_, cx| {
        win_a.update(cx, |view, cx| {
            let m1 = add_ssh(
                view,
                "ssh:studio",
                "Studio",
                "me@studio",
                Ok(offered("20261101.1", "20261109.2")),
            );
            let id1 = begin_in_flight(cx);
            let mut install = Install::new(Some("20261101.1".into()), Instant::now());
            install.request_id = Some(id1);
            view.remote_updates.host_mut(&m1).unwrap().install = Some(install);
            (m1, id1)
        })
    });

    // Window B also has a remote host in flight and requests a local update.
    win_b.update_in(cx, |view, _, cx| {
        let m2 = add_ssh(
            view,
            "ssh:mini",
            "Mini",
            "me@mini",
            Ok(offered("20261101.1", "20261109.2")),
        );
        let id2 = begin_in_flight(cx);
        let mut install = Install::new(Some("20261101.1".into()), Instant::now());
        install.request_id = Some(id2);
        view.remote_updates.host_mut(&m2).unwrap().install = Some(install);
        request_local_when_idle(cx);
        assert_eq!(in_flight_count(cx), 2);
        assert!(local_update_pending(cx));
    });

    // Window B's host is removed: still waiting on Window A's earlier request!
    win_b.update_in(cx, |view, window, cx| {
        view.endpoints.pop();
        view.poll_remote_updates(window, cx);
        assert_eq!(in_flight_count(cx), 1);
        assert!(
            local_update_pending(cx),
            "must still wait for Window A's earlier single-host request"
        );
    });

    // Window A's earlier request finishes: local update now triggers and clears.
    cx.update(|_, cx| {
        win_a.update(cx, |view, cx| {
            view.remote_update_requested(&m1, id1, Ok(offered("20261101.1", "20261109.2")), cx);
            assert_eq!(in_flight_count(cx), 0);
            assert!(!local_update_pending(cx));
        });
    });
}

#[gpui::test]
fn stale_install_answer_finishes_its_own_id_without_clobbering_a_newer_request(
    cx: &mut gpui::TestAppContext,
) {
    use crate::remote_update::batch::{
        begin_in_flight, in_flight_count, local_update_pending, request_local_when_idle,
    };
    let (view, cx) = cx.add_window_view(fixture_window);

    // 1) Host is removed, reconnected, and updated again before the old request returns.
    view.update_in(cx, |view, window, cx| {
        let m = add_ssh(
            view,
            "ssh:studio",
            "Studio",
            "me@studio",
            Ok(offered("20261101.1", "20261109.2")),
        );
        let id1 = begin_in_flight(cx);
        let mut first = Install::new(Some("20261101.1".into()), Instant::now());
        first.request_id = Some(id1);
        first.task = Some(gpui::Task::ready(()));
        view.remote_updates.host_mut(&m).unwrap().install = Some(first);

        // Host removed, then re-added and updated again with id2.
        view.endpoints.pop();
        view.poll_remote_updates(window, cx);
        assert_eq!(in_flight_count(cx), 0);

        add_ssh(
            view,
            "ssh:studio",
            "Studio",
            "me@studio",
            Ok(offered("20261101.1", "20261109.2")),
        );
        let id2 = begin_in_flight(cx);
        let mut second = Install::new(Some("20261101.1".into()), Instant::now());
        second.request_id = Some(id2);
        second.task = Some(gpui::Task::ready(()));
        view.remote_updates.host_mut(&m).unwrap().install = Some(second);
        request_local_when_idle(cx);
        assert_eq!(in_flight_count(cx), 1);
        assert!(local_update_pending(cx));

        // Late answer for id1 must NOT touch id2's state or finish id2.
        view.remote_update_requested(&m, id1, Err(Error::NotRunning), cx);
        let install = view
            .remote_updates
            .host(&m)
            .unwrap()
            .install
            .as_ref()
            .unwrap();
        assert_eq!(install.request_id, Some(id2));
        assert!(install.task.is_some());
        assert!(install.failed.is_none());
        assert_eq!(in_flight_count(cx), 1);
        assert!(local_update_pending(cx));

        // Now id2 returns: clears host install request and unblocks local update.
        view.remote_update_requested(&m, id2, Ok(offered("20261101.1", "20261109.2")), cx);
        let install = view
            .remote_updates
            .host(&m)
            .unwrap()
            .install
            .as_ref()
            .unwrap();
        assert_eq!(install.request_id, None);
        assert!(install.task.is_none());
        assert_eq!(in_flight_count(cx), 0);
        assert!(!local_update_pending(cx));

        // 2) An already-running status read settles host.install = None before id3 returns.
        let id3 = begin_in_flight(cx);
        let mut third = Install::new(Some("20261101.1".into()), Instant::now());
        third.request_id = Some(id3);
        third.task = Some(gpui::Task::ready(()));
        view.remote_updates.host_mut(&m).unwrap().install = Some(third);
        request_local_when_idle(cx);
        assert_eq!(in_flight_count(cx), 1);
        assert!(local_update_pending(cx));

        view.remote_updates.host_mut(&m).unwrap().take(
            Ok(Remote {
                phase: Phase::Current,
                latest: None,
                current: Some("20261109.2".into()),
                detail: None,
            }),
            Instant::now(),
        );
        assert!(view.remote_updates.host(&m).unwrap().install.is_none());

        // When id3 later completes, it still finishes id3 and does not overwrite the settled read.
        view.remote_update_requested(&m, id3, Ok(offered("20261101.1", "20261109.2")), cx);
        assert_eq!(
            view.remote_updates
                .host(&m)
                .unwrap()
                .remote()
                .and_then(|r| r.current.as_deref()),
            Some("20261109.2")
        );
        assert_eq!(in_flight_count(cx), 0);
        assert!(!local_update_pending(cx));
    });
}

#[gpui::test]
fn enter_confirms_non_empty_batch_dialog_and_closes_empty_one(cx: &mut gpui::TestAppContext) {
    use crate::remote_update::{
        Batch, BatchItem,
        batch::{begin_in_flight, local_update_pending},
    };
    let (view, cx) = cx.add_window_view(fixture_window);
    view.update_in(cx, |view, window, cx| {
        // A synthetic in-flight update keeps the local request queued in the fixture.
        begin_in_flight(cx);
        let batch = Batch {
            scope: Scope::Everywhere,
            items: vec![BatchItem {
                machine: Machine::Local,
                label: "Local".into(),
                current: None,
                latest: None,
                offered: false,
            }],
            skipped: Vec::new(),
        };
        assert!(view.open_remote_update_batch(batch, window, cx));
    });
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    crate::sidebar::layout_tests::press_enter(cx);
    view.read_with(cx, |view, cx| {
        assert_eq!(view.menu.page, Some(Page::RemoteUpdate));
        assert!(!local_update_pending(cx));
    });
    cx.simulate_keystrokes("f6");
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    crate::sidebar::layout_tests::press_enter(cx);
    view.update_in(cx, |view, window, cx| {
        assert!(view.menu.page.is_none());
        assert!(local_update_pending(cx));

        // An informational empty batch dialog has only Close, so Enter dismisses it.
        assert!(view.open_remote_update_batch(
            Batch {
                scope: Scope::Everywhere,
                items: Vec::new(),
                skipped: Vec::new(),
            },
            window,
            cx
        ));
        view.remote_update_enter(window, cx);
        assert!(view.remote_updates.dialog.is_none());
        assert!(view.menu.page.is_none());
    });
}

#[gpui::test]
fn batch_dialog_closes_when_every_target_disconnects(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    view.update_in(cx, |view, window, cx| {
        let machine = seed(view, Instant::now());
        let batch = view.plan_batch_remote_update(Scope::Everywhere, None, cx);
        assert_eq!(batch.items.len(), 1);
        assert!(view.open_remote_update_batch(batch, window, cx));
        assert_eq!(view.menu.page, Some(Page::RemoteUpdate));

        view.endpoints[1].live.snapshot = None;
        view.poll_remote_updates(window, cx);
        assert!(view.remote_updates.host(&machine).is_none());
        assert!(view.remote_updates.dialog.is_none());
        assert!(view.menu.page.is_none());
        assert!(view.focus.is_focused(window));
    });
}

#[gpui::test]
fn two_routes_prefer_active_install_and_working_over_stale_offered(cx: &mut gpui::TestAppContext) {
    use crate::remote_update::FleetHostUpdateState;
    use std::time::Duration;
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| Fleet::install(cx));
    view.update_in(cx, |view, _, cx| {
        let fleet = fleet_view();
        let studio_host_id = "bb".repeat(32);
        let relay_id = format!(
            "ssh:{}",
            crate::fleet::saved::device_id(&studio_host_id).unwrap()
        );
        // Route 1 (relay SSH) still holds a stale Phase::Offered read.
        add_ssh(
            view,
            &relay_id,
            "Studio",
            "me@r-studio.sheprd.invalid",
            Ok(offered("20261101.1", "20261109.2")),
        );
        // Route 2 (direct SSH) reaches the same fleet host and has an active install.
        let direct = add_ssh(
            view,
            "ssh:studio-direct",
            "Studio",
            "me@studio.local",
            Ok(offered("20261101.1", "20261109.2")),
        );
        Fleet::set_link_host(cx, "ssh:studio-direct", Some(studio_host_id.clone()));
        view.remote_updates.host_mut(&direct).unwrap().install =
            Some(Install::new(Some("20261101.1".into()), Instant::now()));

        let statuses = view.fleet_host_statuses(&fleet, cx);
        let studio = statuses.get(&studio_host_id).unwrap();
        assert_eq!(studio.state, FleetHostUpdateState::Updating);
        assert_eq!(studio.current.as_deref(), Some("20261101.1"));

        // Batch planning must also see Studio as already updating, not re-offer it via relay.
        let batch = view.plan_batch_remote_update(Scope::Fleet, Some(&fleet), cx);
        assert!(!batch.items.iter().any(|i| i.label == "Studio"));
        assert!(
            batch
                .skipped
                .iter()
                .any(|s| s.label == "Studio" && s.reason == "already updating"),
            "{:?}",
            batch.skipped
        );

        // Even without a local `Install`, a newer `Phase::Working` read on one
        // route beats an older `Phase::Offered` read on the other route — even
        // when the older route has started a refresh (advancing `last` without
        // landing a new answer yet).
        let now = Instant::now();
        let older = now - Duration::from_secs(60);
        let refresh_started = now + Duration::from_secs(5);
        let relay = Machine::Ssh("me@r-studio.sheprd.invalid".into());
        let relay_host = view.remote_updates.host_mut(&relay).unwrap();
        relay_host.read_at = Some(older);
        relay_host.last = Some(refresh_started);
        let host = view.remote_updates.host_mut(&direct).unwrap();
        host.install = None;
        host.last = Some(now);
        host.read_at = Some(now);
        host.read = Some(Ok(Remote {
            phase: Phase::Working,
            latest: Some("20261109.2".into()),
            current: Some("20261101.1".into()),
            detail: None,
        }));
        // A passive Phase::Working host refreshes promptly instead of waiting 30 minutes.
        assert!(!host.due(now + Duration::from_secs(10)));
        assert!(host.due(now + Duration::from_secs(30)));
        let statuses = view.fleet_host_statuses(&fleet, cx);
        let studio = statuses.get(&studio_host_id).unwrap();
        assert_eq!(studio.state, FleetHostUpdateState::Updating);

        // Conversely, a newer `Phase::Offered` answer on the relay route beats
        // an older passive `Phase::Working` answer on the direct route.
        view.remote_updates.host_mut(&direct).unwrap().read_at = Some(older);
        view.remote_updates.host_mut(&relay).unwrap().read_at = Some(now);
        let statuses = view.fleet_host_statuses(&fleet, cx);
        let studio = statuses.get(&studio_host_id).unwrap();
        assert_eq!(studio.state, FleetHostUpdateState::UpdateAvailable);
        assert_eq!(studio.latest.as_deref(), Some("20261109.2"));
        let batch = view.plan_batch_remote_update(Scope::Fleet, Some(&fleet), cx);
        assert!(batch.items.iter().any(|i| i.label == "Studio" && i.offered));
    });
}
