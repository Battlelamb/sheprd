use super::*;
use sheprd_remote_control::control::fleet::{HostKind, HostView};

fn relays(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_machine_never_offered_hears_at_once() {
    let now = Instant::now();
    assert!(Link::default().due(&relays(&["relay.example.org"]), now));
    // An empty list too: it withdraws what an earlier run shared.
    assert!(Link::default().due(&[], now));
}

#[test]
fn a_change_goes_at_once_and_the_same_list_only_now_and_then() {
    let now = Instant::now();
    let list = relays(&["relay.example.org"]);
    let link = Link {
        sent: Some(list.clone()),
        last: Some(now),
        running: false,
        ..Link::default()
    };
    assert!(!link.due(&list, now));
    assert!(!link.due(&list, now + RETRY));
    assert!(link.due(&list, now + REFRESH));
    assert!(link.due(&relays(&["b.example.org"]), now));
    assert!(link.due(&[], now));
}

#[test]
fn an_empty_list_is_not_offered_again_once_taken() {
    let now = Instant::now();
    let link = Link {
        sent: Some(Vec::new()),
        last: Some(now),
        running: false,
        ..Link::default()
    };
    assert!(!link.due(&[], now + REFRESH * 10));
}

#[test]
fn a_machine_that_did_not_take_them_waits_before_another_try() {
    let now = Instant::now();
    let list = relays(&["relay.example.org"]);
    let link = Link {
        sent: None,
        last: Some(now),
        running: false,
        ..Link::default()
    };
    assert!(!link.due(&list, now + RETRY / 2));
    assert!(link.due(&list, now + RETRY));
}

#[test]
fn one_offer_at_a_time() {
    let link = Link {
        running: true,
        ..Link::default()
    };
    assert!(!link.due(&relays(&["relay.example.org"]), Instant::now()));
}

#[test]
fn the_host_answer_says_whether_it_took_them() {
    assert!(sync::parse(br#"{"relays":["https://relay.example.org"]}"#).unwrap());
    // No program, or one older than shared relays.
    assert!(!sync::parse(b"").unwrap());
    assert!(!sync::parse(b" \n").unwrap());
    assert!(matches!(sync::parse(b"nope"), Err(Error::Answer(_))));
    assert!(sync::SCRIPT.contains("relays --offer"));
}

fn target(host: &str) -> ConnectTarget {
    ConnectTarget::Ssh {
        target: host.into(),
        session: "default".into(),
    }
}

fn reached(hosts: &[&str], at: Instant) -> Reached {
    Reached {
        machines: hosts
            .iter()
            .map(|host| ((*host).to_owned(), target(host)))
            .collect(),
        at,
    }
}

#[test]
fn each_window_counts_and_one_never_hides_another_s_machines() {
    let now = Instant::now();
    let (one, two) = (EntityId::from(1_u64), EntityId::from(2_u64));
    let mut sharing = RelaySharing::default();
    sharing.windows.insert(one, reached(&["ssh:a"], now));
    sharing.windows.insert(two, reached(&["ssh:b"], now));
    sharing.links.insert(
        "ssh:a".into(),
        Link {
            sent: Some(relays(&["relay.example.org"])),
            last: Some(now),
            running: false,
            ..Link::default()
        },
    );
    sharing.forget_unreached(now);
    let machines: Vec<String> = sharing.machines(now).into_keys().collect();
    assert_eq!(machines, ["ssh:a", "ssh:b"]);
    // Window two's report keeps window one's link as it was.
    assert!(sharing.links["ssh:a"].sent.is_some());
}

#[test]
fn a_silent_window_stops_counting_and_its_machines_hear_again_on_return() {
    let start = Instant::now();
    let later = start + WINDOW_SILENCE;
    let (closed, open) = (EntityId::from(1_u64), EntityId::from(2_u64));
    let mut sharing = RelaySharing::default();
    sharing
        .windows
        .insert(closed, reached(&["ssh:a", "ssh:b"], start));
    sharing.windows.insert(open, reached(&[], later));
    for (id, running) in [("ssh:a", false), ("ssh:b", true)] {
        sharing.links.insert(
            id.into(),
            Link {
                sent: Some(Vec::new()),
                last: Some(start),
                running,
                ..Link::default()
            },
        );
    }
    sharing.forget_unreached(later);
    assert!(!sharing.windows.contains_key(&closed));
    assert!(sharing.machines(later).is_empty());
    // A link with an offer running is kept, so it never starts twice.
    assert!(!sharing.links.contains_key("ssh:a"));
    assert!(sharing.links["ssh:b"].running);
}

#[test]
fn a_changed_token_offers_the_same_relays_again_at_once() {
    let now = Instant::now();
    let list = relays(&["relay.example.org"]);
    let link = Link {
        sent: Some(list.clone()),
        last: Some(now),
        resend: true,
        ..Link::default()
    };
    assert!(link.due(&list, now));
    // Never while an offer runs.
    let running = Link {
        running: true,
        ..link
    };
    assert!(!running.due(&list, now));
}

#[gpui::test]
fn a_host_just_paired_is_offered_the_relays_this_computer_lists(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        // Before the settings were read, there is nothing to offer.
        assert_eq!(Shared::current(cx), None);
        cx.set_global(RelaySharing {
            source: "studio".into(),
            relays: Some(Vec::new()),
            ..RelaySharing::default()
        });
        // Nor while the settings list no relay.
        assert_eq!(Shared::current(cx), None);
        cx.global_mut::<RelaySharing>().relays = Some(relays(&["https://relay.example.org"]));
        assert_eq!(
            Shared::current(cx),
            Some(Shared {
                source: "studio".into(),
                relays: relays(&["https://relay.example.org"]),
            })
        );
    });
}

#[gpui::test]
fn a_host_a_pairing_job_offered_relays_hears_the_current_ones_again(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let now = Instant::now();
        let mut sharing = RelaySharing::default();
        sharing
            .windows
            .insert(EntityId::from(1_u64), reached(&["ssh:a", "ssh:b"], now));
        // Both took the list as it stands: nothing is due.
        for id in ["ssh:a", "ssh:b"] {
            sharing.links.insert(
                id.into(),
                Link {
                    sent: Some(Vec::new()),
                    last: Some(now),
                    ..Link::default()
                },
            );
        }
        cx.set_global(sharing);
        // The job for `ssh:a` offered what it read before the user removed
        // the last relay: only that host hears the list again.
        RelaySharing::reoffer(cx, &target("ssh:a"));
        let sharing = cx.global::<RelaySharing>();
        assert!(sharing.links["ssh:a"].resend);
        assert!(sharing.links["ssh:a"].due(&[], now));
        assert!(!sharing.links["ssh:b"].resend);
    });
}

fn fleet_host(id: &str, target: Option<&str>, held: bool) -> HostView {
    HostView {
        id: id.into(),
        name: "studio".into(),
        kind: HostKind::Member,
        user: "penso".into(),
        added_by: "a".into(),
        grants: Vec::new(),
        relays: Vec::new(),
        target: target.map(str::to_owned),
        direct_target: None,
        ssh_host_keys: Vec::new(),
        rev: 1,
        held,
        flagged: false,
    }
}

fn fleet_view(hosts: Vec<HostView>) -> View {
    View {
        fleet: "f".repeat(64),
        me: "a".into(),
        members: Vec::new(),
        hosts,
        removed: 0,
        equivocating: Vec::new(),
        suspended: Vec::new(),
        pending: 0,
        heads: Vec::new(),
        locators: Vec::new(),
        hosted: None,
        tunneled: Vec::new(),
        online: Vec::new(),
        anchor: None,
        follow_parent: None,
        followers: Vec::new(),
        active_relays: Default::default(),
        full: None,
        split: None,
        stuck_since_ms: None,
    }
}

#[test]
fn every_fleet_host_this_computer_may_reach_is_a_machine_to_offer() {
    let reachable = "b".repeat(64);
    let view = fleet_view(vec![
        fleet_host(
            &reachable,
            Some("penso@r-0123456789abcdef.sheprd.invalid"),
            false,
        ),
        // Not allowed here: the fleet gave no target.
        fleet_host(&"c".repeat(64), None, false),
        // Held: withheld.
        fleet_host(
            &"d".repeat(64),
            Some("penso@r-fedcba9876543210.sheprd.invalid"),
            true,
        ),
    ]);
    let hosts = fleet_hosts(Some(&view), &BTreeMap::new()).hosts;
    let id = |c: &str| format!("ssh:{}", c.repeat(32));
    assert_eq!(
        hosts.keys().cloned().collect::<Vec<_>>(),
        [id("b"), id("d")]
    );
    assert_eq!(
        hosts[&id("b")],
        Some(target("penso@r-0123456789abcdef.sheprd.invalid"))
    );
    // Held: withheld, so no window offers it either.
    assert_eq!(hosts[&id("d")], None);
    assert!(fleet_hosts(None, &BTreeMap::new()).hosts.is_empty());
}

#[test]
fn a_flagged_host_or_one_a_distrusted_member_added_hears_no_token() {
    let target = Some("penso@r-0123456789abcdef.sheprd.invalid");
    let mut flagged = fleet_host(&"b".repeat(64), target, false);
    flagged.flagged = true;
    let mut by_suspended = fleet_host(&"c".repeat(64), target, false);
    by_suspended.added_by = "s".into();
    let mut by_equivocating = fleet_host(&"d".repeat(64), target, false);
    by_equivocating.added_by = "e".into();
    let mut view = fleet_view(vec![flagged, by_suspended, by_equivocating]);
    view.suspended = vec!["s".into()];
    view.equivocating = vec!["e".into()];
    let hosts = fleet_hosts(Some(&view), &BTreeMap::new()).hosts;
    assert_eq!(hosts.len(), 3);
    assert!(hosts.values().all(Option::is_none));
}

#[test]
fn a_withheld_fleet_host_hears_nothing_even_open_in_a_window() {
    let now = Instant::now();
    let mut sharing = RelaySharing {
        fleet: FleetHosts::of("f", [("ssh:b".to_owned(), None)]),
        ..RelaySharing::default()
    };
    sharing
        .windows
        .insert(EntityId::from(1_u64), reached(&["ssh:a", "ssh:b"], now));
    let machines: Vec<String> = sharing.machines(now).into_keys().collect();
    assert_eq!(machines, ["ssh:a"]);
}

#[test]
fn a_fleet_host_no_window_opened_is_offered_the_relays() {
    let now = Instant::now();
    let mut sharing = RelaySharing {
        fleet: FleetHosts::of(
            "f",
            [("ssh:b".to_owned(), Some(target("penso@r-b.sheprd.invalid")))],
        ),
        ..RelaySharing::default()
    };
    sharing
        .windows
        .insert(EntityId::from(1_u64), reached(&["ssh:a"], now));
    sharing.forget_unreached(now);
    let machines: Vec<String> = sharing.machines(now).into_keys().collect();
    assert_eq!(machines, ["ssh:a", "ssh:b"]);
    // Every window closed: the fleet host still hears them.
    let later = now + WINDOW_SILENCE;
    sharing.forget_unreached(later);
    let machines: Vec<String> = sharing.machines(later).into_keys().collect();
    assert_eq!(machines, ["ssh:b"]);
}

#[test]
fn a_window_s_target_for_a_fleet_host_wins() {
    let now = Instant::now();
    let mut sharing = RelaySharing {
        fleet: FleetHosts::of(
            "f",
            [("ssh:b".to_owned(), Some(target("penso@r-b.sheprd.invalid")))],
        ),
        ..RelaySharing::default()
    };
    sharing
        .windows
        .insert(EntityId::from(1_u64), reached(&["ssh:b"], now));
    assert_eq!(sharing.machines(now)["ssh:b"], target("ssh:b"));
}

#[gpui::test]
fn a_host_that_joins_the_fleet_is_offered_at_once(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(RelaySharing::default());
        let hosts = FleetHosts::of(
            "f",
            [("ssh:b".to_owned(), Some(target("penso@r-b.sheprd.invalid")))],
        );
        RelaySharing::fleet(cx, hosts.clone());
        assert_eq!(cx.global::<RelaySharing>().fleet, hosts);
        // Leaving the fleet forgets its hosts and their links.
        cx.update_global::<RelaySharing, _>(|this, _| {
            this.links.insert("ssh:b".into(), Link::default());
        });
        RelaySharing::fleet(cx, FleetHosts::default());
        let sharing = cx.global::<RelaySharing>();
        assert!(sharing.fleet.hosts.is_empty());
        assert!(!sharing.links.contains_key("ssh:b"));
    });
}

#[test]
fn a_fleet_host_a_saved_device_covers_is_offered_under_that_device() {
    let view = fleet_view(vec![fleet_host(
        &"b".repeat(64),
        Some("penso@r-0123456789abcdef.sheprd.invalid"),
        false,
    )]);
    let covered = [("b".repeat(32), "mine".to_owned())].into();
    let hosts = fleet_hosts(Some(&view), &covered).hosts;
    assert_eq!(hosts.keys().cloned().collect::<Vec<_>>(), ["ssh:mine"]);
    // Open in a window under that device, it is offered once, there.
    let now = Instant::now();
    let mut sharing = RelaySharing {
        fleet: fleet_hosts(Some(&view), &covered),
        ..RelaySharing::default()
    };
    sharing
        .windows
        .insert(EntityId::from(1_u64), reached(&["ssh:mine"], now));
    let machines = sharing.machines(now);
    assert_eq!(machines.keys().collect::<Vec<_>>(), ["ssh:mine"]);
    assert_eq!(machines["ssh:mine"], target("ssh:mine"));
}

fn took_token() -> Link {
    Link {
        sent: Some(relays(&["https://relay.example.org"])),
        tokens: true,
        ..Link::default()
    }
}

#[test]
fn a_computer_that_took_a_token_and_left_the_fleet_is_reported() {
    let reach = |ids: &[&str]| {
        FleetHosts::of(
            "f",
            ids.iter().map(|id| ((*id).to_owned(), Some(target(id)))),
        )
    };
    let mut sharing = RelaySharing::default();
    sharing.set_fleet(reach(&["ssh:a", "ssh:b", "ssh:c"]));
    sharing.links.insert("ssh:a".into(), took_token());
    // Took the relays, but no token went with them.
    sharing.links.insert(
        "ssh:b".into(),
        Link {
            tokens: false,
            ..took_token()
        },
    );
    sharing.set_fleet(reach(&[]));
    assert_eq!(sharing.departed.iter().collect::<Vec<_>>(), ["ssh:a"]);
}

#[test]
fn a_computer_withheld_after_taking_a_token_is_reported() {
    let mut sharing = RelaySharing::default();
    sharing.set_fleet(FleetHosts::of(
        "f",
        [("ssh:a".to_owned(), Some(target("a")))],
    ));
    sharing.links.insert("ssh:a".into(), took_token());
    sharing.set_fleet(FleetHosts::of("f", [("ssh:a".to_owned(), None)]));
    assert_eq!(sharing.departed.len(), 1);
}

#[test]
fn leaving_the_fleet_oneself_reports_no_one() {
    let mut sharing = RelaySharing::default();
    sharing.set_fleet(FleetHosts::of(
        "f",
        [("ssh:a".to_owned(), Some(target("a")))],
    ));
    sharing.links.insert("ssh:a".into(), took_token());
    // This computer is in no fleet now: its other computers did not leave.
    sharing.set_fleet(FleetHosts::default());
    assert!(sharing.departed.is_empty());
}

#[test]
fn progress_counts_who_took_the_current_list_and_who_is_being_offered() {
    let now = Instant::now();
    let list = relays(&["https://relay.example.org"]);
    let mut sharing = RelaySharing {
        relays: Some(list.clone()),
        fleet: FleetHosts::of(
            "f",
            [
                ("ssh:a".to_owned(), Some(target("a"))),
                ("ssh:b".to_owned(), Some(target("b"))),
                ("ssh:c".to_owned(), Some(target("c"))),
            ],
        ),
        ..RelaySharing::default()
    };
    let link = |sent: Option<Vec<String>>, running| Link {
        sent,
        last: Some(now),
        running,
        ..Link::default()
    };
    sharing
        .links
        .insert("ssh:a".into(), link(Some(list), false));
    sharing.links.insert(
        "ssh:b".into(),
        link(Some(relays(&["old.example.org"])), false),
    );
    sharing.links.insert("ssh:c".into(), link(None, true));
    // A link for a machine no longer reached does not count.
    sharing.links.insert("ssh:gone".into(), link(None, true));
    assert_eq!(
        sharing.progress_at(now),
        Progress {
            machines: 3,
            took: 1,
            running: 1,
        }
    );
}

#[test]
fn share_now_offers_every_machine_again_even_one_that_took_them() {
    let now = Instant::now();
    let list = relays(&["https://relay.example.org"]);
    let mut sharing = RelaySharing {
        relays: Some(list.clone()),
        fleet: FleetHosts::of("f", [("ssh:a".to_owned(), Some(target("a")))]),
        ..RelaySharing::default()
    };
    sharing
        .windows
        .insert(EntityId::from(1_u64), reached(&["ssh:b"], now));
    sharing.links.insert(
        "ssh:a".into(),
        Link {
            sent: Some(list.clone()),
            last: Some(now),
            ..Link::default()
        },
    );
    assert!(!sharing.links["ssh:a"].due(&list, now));
    sharing.mark_all(now);
    assert!(sharing.links["ssh:a"].due(&list, now));
    assert!(sharing.links["ssh:b"].due(&list, now));
}

#[gpui::test]
fn a_host_flagged_in_a_new_view_is_withheld_before_devices_are_saved(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::fleet::Fleet::install(cx);
        cx.set_global(RelaySharing::default());
        let host = fleet_host(&"b".repeat(64), Some("penso@r-b.sheprd.invalid"), false);
        crate::fleet::Fleet::set_view(cx, Some(fleet_view(vec![host.clone()])));
        crate::fleet::Fleet::share_relays(cx);
        let id = format!("ssh:{}", "b".repeat(32));
        assert!(cx.global::<RelaySharing>().fleet.hosts[&id].is_some());
        let flagged = HostView {
            flagged: true,
            ..host
        };
        crate::fleet::Fleet::set_view(cx, Some(fleet_view(vec![flagged])));
        crate::fleet::Fleet::share_relays(cx);
        assert_eq!(cx.global::<RelaySharing>().fleet.hosts[&id], None);
    });
}

#[test]
fn a_held_host_a_saved_device_covers_hears_nothing_through_that_device() {
    let held = fleet_host(&"b".repeat(64), None, true);
    let view = fleet_view(vec![held]);
    let covered = [("b".repeat(32), "mine".to_owned())].into();
    let now = Instant::now();
    let mut sharing = RelaySharing {
        fleet: fleet_hosts(Some(&view), &covered),
        ..RelaySharing::default()
    };
    sharing
        .windows
        .insert(EntityId::from(1_u64), reached(&["ssh:mine", "ssh:a"], now));
    let machines: Vec<String> = sharing.machines(now).into_keys().collect();
    assert_eq!(machines, ["ssh:a"]);
}
