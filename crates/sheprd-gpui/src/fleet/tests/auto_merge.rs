//! Automatic merging of connected SSH machines into a member's fleet:
//! Sheprd machines in no fleet are invited as members; plain SSH machines
//! without an agent are shared as plain hosts; removed hosts, unchecked
//! targets, and non-members are never auto-merged.

use crate::fleet::tests::*;
use crate::fleet::{
    flows::{InviteCheck, bundle_removed_host, should_auto_invite},
    plain::{PlainCheck, bulk_share_removed, should_auto_share},
};
use sheprd_remote_control::control::fleet::{
    Bundle, Ca, HostId, HostIntro, HostKind, HostView, Kind, MemberView, SelfRecord, Verified,
};

fn ssh(target: &str) -> ConnectTarget {
    ConnectTarget::Ssh {
        target: target.into(),
        session: "default".into(),
    }
}

fn member_view(relays: &[&str]) -> View {
    let mut view = fleet_view(&["h1"]);
    view.me = "me".into();
    view.members.push(MemberView {
        id: "me".into(),
        name: "m4max".into(),
        kind: Kind::Computer,
        admitted_by: None,
    });
    view.hosts.push(HostView {
        direct_target: None,
        id: "me-host".into(),
        name: "m4max".into(),
        kind: HostKind::Member,
        user: "penso".into(),
        added_by: "me".into(),
        grants: Vec::new(),
        relays: relays.iter().map(|url| (*url).to_owned()).collect(),
        target: None,
        ssh_host_keys: Vec::new(),
        rev: 1,
        held: false,
        flagged: false,
    });
    view
}

#[test]
fn auto_invite_requires_live_member_strict_ssh_and_not_removed_or_listed() {
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestAutoInviteMemberHostKey";
    let key_id = HostId::plain(key).to_string();
    let known = vec![key.to_owned()];

    let mut view = member_view(&["https://relay.example"]);
    let target = ssh("penso@mini.local");
    assert_eq!(
        should_auto_invite(&view, true, &target, None, &known, &[]),
        InviteCheck::Invite
    );
    assert_eq!(
        should_auto_invite(&view, false, &target, None, &known, &[]),
        InviteCheck::Skip
    );
    assert_eq!(
        should_auto_invite(
            &view,
            true,
            &target,
            Some("old-host"),
            &known,
            &["old-host".into()]
        ),
        InviteCheck::Removed("old-host".into())
    );
    // A removed member that withholds its probe proof (was == None) is still
    // blocked by matching its known SSH host key against the removed list.
    assert_eq!(
        should_auto_invite(
            &view,
            true,
            &target,
            None,
            &known,
            std::slice::from_ref(&key_id)
        ),
        InviteCheck::Removed(key_id.clone())
    );
    assert_eq!(
        should_auto_invite(&view, true, &ConnectTarget::Local, None, &known, &[]),
        InviteCheck::Skip
    );

    // Unchecked SSH host keys are never auto-invited.
    let unchecked = "penso@unchecked-auto-invite.example";
    sheprd_client::set_host_keys(unchecked, sheprd_client::HostKeys::Skip);
    let check = should_auto_invite(&view, true, &ssh(unchecked), None, &known, &[]);
    sheprd_client::set_host_keys(unchecked, sheprd_client::HostKeys::Verify);
    assert_eq!(check, InviteCheck::Skip);

    // A Nearby-paired machine not yet in view.hosts may be auto-invited,
    // while a target already in view.hosts is skipped.
    let relay_target = "penso@r-0123456789abcdef.sheprd.invalid";
    assert_eq!(
        should_auto_invite(&view, true, &ssh(relay_target), None, &[], &[]),
        InviteCheck::Invite
    );
    view.hosts[0].target = Some(relay_target.into());
    assert_eq!(
        should_auto_invite(&view, true, &ssh(relay_target), None, &[], &[]),
        InviteCheck::Skip
    );

    // A non-member (shared host or removed computer) never auto-invites.
    view.members.clear();
    assert_eq!(
        should_auto_invite(&view, true, &target, None, &known, &[]),
        InviteCheck::Skip
    );
}

#[test]
fn bundle_removed_host_catches_removed_ca_and_ssh_host_keys() {
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestBundleRemovedHostKey";
    let key_id = HostId::plain(key).to_string();
    let ca = Ca {
        certificate: b"removed-member-ca-cert".to_vec(),
        key: [4; 65],
    };
    let ca_id = HostId(ca.fingerprint()).to_string();
    let bundle = Bundle {
        key: [1; 33],
        kind: Kind::Computer,
        name: "bob".into(),
        dial: [2; 33],
        tunnel: [3; 32],
        ssh: None,
        host: Some(HostIntro {
            kind: HostKind::Member,
            name: "bob".into(),
            user: "bob".into(),
            ca: Some(ca),
            record: SelfRecord {
                host: HostId([0; 32]),
                rev: 1,
                route: String::new(),
                relays: Vec::new(),
                identity: String::new(),
                direct: Vec::new(),
                ssh_host_keys: vec![key.to_owned()],
                signed_ms: 0,
            },
            record_signature: None,
            verified: Verified::KnownHosts,
        }),
    };

    assert_eq!(bundle_removed_host(Some(&bundle), &[]), None);
    assert_eq!(
        bundle_removed_host(Some(&bundle), std::slice::from_ref(&ca_id)),
        Some(ca_id)
    );
    assert_eq!(
        bundle_removed_host(Some(&bundle), std::slice::from_ref(&key_id)),
        Some(key_id)
    );
}

#[test]
fn bulk_share_removed_blocks_previously_removed_plain_hosts() {
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestBulkShareRemovedHostKey";
    let key_id = HostId::plain(key).to_string();
    let known = vec![key.to_owned()];

    assert_eq!(bulk_share_removed(None, &known, &[]), None);
    assert_eq!(
        bulk_share_removed(Some("removed-host"), &known, &["removed-host".into()]),
        Some("removed-host".into())
    );
    assert_eq!(
        bulk_share_removed(None, &known, std::slice::from_ref(&key_id)),
        Some(key_id)
    );
}

#[test]
fn auto_share_plain_checks_removed_relays_membership_and_relay_targets() {
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestAutoSharePlainHostKey";
    let key_id = HostId::plain(key).to_string();
    let known = vec![key.to_owned()];

    let mut view = member_view(&["https://relay.example"]);
    assert_eq!(
        should_auto_share(&view, "deploy@build-01", &known, &[]),
        PlainCheck::Share
    );

    // A removed plain host is recognized by its known host key and never re-shared.
    assert_eq!(
        should_auto_share(
            &view,
            "deploy@build-01",
            &known,
            std::slice::from_ref(&key_id)
        ),
        PlainCheck::Removed(key_id.clone())
    );

    // Relay targets, empty known keys, missing relays, already-live hosts,
    // and non-members are skipped.
    assert_eq!(
        should_auto_share(
            &view,
            "deploy@r-0123456789abcdef.sheprd.invalid",
            &known,
            &[]
        ),
        PlainCheck::Skip
    );
    assert_eq!(
        should_auto_share(&view, "deploy@build-01", &[], &[]),
        PlainCheck::Skip
    );

    let no_relays = member_view(&[]);
    assert_eq!(
        should_auto_share(&no_relays, "deploy@build-01", &known, &[]),
        PlainCheck::Skip
    );
    // Even without relays, a removed host is still reported as Removed.
    assert_eq!(
        should_auto_share(
            &no_relays,
            "deploy@build-01",
            &known,
            std::slice::from_ref(&key_id)
        ),
        PlainCheck::Removed(key_id.clone())
    );

    // Already live in the fleet: do not auto-re-share.
    view.hosts.push(HostView {
        direct_target: None,
        id: key_id,
        name: "build-01".into(),
        kind: HostKind::Agent,
        user: "deploy".into(),
        added_by: "me".into(),
        grants: Vec::new(),
        relays: vec!["https://relay.example".into()],
        target: None,
        ssh_host_keys: Vec::new(),
        rev: 1,
        held: false,
        flagged: false,
    });
    assert_eq!(
        should_auto_share(&view, "deploy@build-01", &known, &[]),
        PlainCheck::Skip
    );

    // A failed probe of a CA-identified computer must not create an agent.
    let mut admitted = member_view(&["https://relay.example"]);
    admitted.hosts[0].ssh_host_keys = known.clone();
    assert_eq!(
        should_auto_share(&admitted, "deploy@build-01", &known, &[]),
        PlainCheck::Skip
    );

    // Non-member never auto-shares.
    let mut non_member = member_view(&["https://relay.example"]);
    non_member.members.clear();
    assert_eq!(
        should_auto_share(&non_member, "deploy@build-01", &known, &[]),
        PlainCheck::Skip
    );
}

fn reach_machines(fleet: &mut Fleet, entries: &[(&str, &str)]) {
    let machines = entries
        .iter()
        .map(|(id, target)| {
            (
                (*id).to_owned(),
                Machine {
                    target: ssh(target),
                    label: (*id).to_owned(),
                },
            )
        })
        .collect();
    fleet.windows.insert(
        EntityId::from(1_u64),
        Reached {
            machines,
            at: Instant::now(),
        },
    );
}

#[test]
fn gaining_relays_restarts_only_approved_plain_hosts_waiting_to_merge() {
    let without_relays = member_view(&[]);
    let with_relays = member_view(&["https://relay.example"]);
    let fleet_id = without_relays.fleet.clone();
    let mut fleet = Fleet {
        view: Some(without_relays),
        reads: 1,
        ..Fleet::default()
    };
    reach_machines(
        &mut fleet,
        &[
            ("approved-plain", "deploy@build-01"),
            ("unapproved-plain", "deploy@build-02"),
        ],
    );
    fleet
        .approved_merges
        .insert("deploy@build-01".into(), (fleet_id, Instant::now()));
    let (plain, _) = link(Standing::NoDaemon, Duration::ZERO, &[]);
    let (member, _) = link(Standing::Member, Duration::ZERO, &["h1"]);
    let (removed, _) = link(Standing::Removed, Duration::ZERO, &[]);
    fleet.links.insert("approved-plain".into(), plain.clone());
    fleet.links.insert("unapproved-plain".into(), plain);
    fleet.links.insert("member".into(), member);
    fleet.links.insert("removed".into(), removed);

    fleet.answered(1, Ok(Some(with_relays)));
    assert_eq!(fleet.links["approved-plain"].standing, Standing::Unknown);
    assert_eq!(fleet.links["unapproved-plain"].standing, Standing::NoDaemon);
    assert_eq!(fleet.links["member"].standing, Standing::Member);
    assert_eq!(fleet.links["removed"].standing, Standing::Removed);
}

#[gpui::test]
fn auto_merge_requires_explicit_approval_and_consumes_it_once(cx: &mut gpui::TestAppContext) {
    let view = member_view(&["https://relay.example"]);
    let fleet_id = view.fleet.clone();
    let t1 = ssh("penso@m1");
    let t2 = ssh("penso@m2");
    let t3 = ssh("penso@m3");
    cx.update(|cx| {
        Fleet::install(cx);
        Fleet::set_view(cx, Some(view));
        // Unapproved SSH targets are never auto-merged.
        assert!(!Fleet::begin_auto_merge(cx, "m1", &t1, &fleet_id));
        assert!(!Fleet::begin_auto_merge(
            cx,
            "local",
            &ConnectTarget::Local,
            &fleet_id
        ));

        // Explicit approval allows distinct machines to merge concurrently,
        // and each approval is consumed once started.
        Fleet::approve_merge(cx, "penso@m1".into());
        Fleet::approve_merge(cx, "penso@m2".into());
        assert!(Fleet::begin_auto_merge(cx, "m1", &t1, &fleet_id));
        assert!(Fleet::begin_auto_merge(cx, "m2", &t2, &fleet_id));
        // Cannot start twice or reuse a consumed approval even after acting ends.
        assert!(!Fleet::begin_auto_merge(cx, "m1", &t1, &fleet_id));
        Fleet::set_acting(cx, "m1", false);
        Fleet::set_acting(cx, "m2", false);
        assert!(!Fleet::begin_auto_merge(cx, "m1", &t1, &fleet_id));

        // Wrong fleet is refused; pairing hold blocks until released without
        // consuming the approval.
        Fleet::approve_merge(cx, "penso@m3".into());
        assert!(!Fleet::begin_auto_merge(cx, "m3", &t3, &"0".repeat(64)));
        assert!(Fleet::hold_for_pairing(cx, 7));
        assert!(!Fleet::begin_auto_merge(cx, "m3", &t3, &fleet_id));
        Fleet::release_pairing(cx, 7);
        assert!(Fleet::begin_auto_merge(cx, "m3", &t3, &fleet_id));
        Fleet::set_acting(cx, "m3", false);
    });
}

#[gpui::test]
fn releasing_a_pairing_hold_retries_only_approved_running_syncs(cx: &mut gpui::TestAppContext) {
    let view = member_view(&["https://relay.example"]);
    cx.update(|cx| {
        Fleet::install(cx);
        Fleet::set_view(cx, Some(view));
        let window = EntityId::from(2_u64);
        let reachable = BTreeMap::from([
            ("in-flight".into(), Daemon::Remote(ssh("penso@in-flight"))),
            (
                "in-flight-member".into(),
                Daemon::Remote(ssh("penso@member")),
            ),
            ("unapproved".into(), Daemon::Remote(ssh("penso@unapproved"))),
            ("settled".into(), Daemon::Remote(ssh("penso@settled"))),
        ]);
        Fleet::reach(cx, window, &reachable, &Default::default());
        assert!(Fleet::hold_for_pairing(cx, 9));
        Fleet::approve_merge(cx, "penso@in-flight".into());
        Fleet::approve_merge(cx, "penso@member".into());
        Fleet::approve_merge(cx, "penso@settled".into());
        // Syncs started during the pairing hold (running, still Unknown)
        // and another already settled to Outside.
        Fleet::set_link(cx, "in-flight", |link| {
            link.running = true;
            link.standing = Standing::Unknown;
        });
        Fleet::set_link(cx, "in-flight-member", |link| {
            link.running = true;
            link.standing = Standing::Unknown;
        });
        Fleet::set_link(cx, "unapproved", |link| {
            link.running = true;
            link.standing = Standing::Unknown;
        });
        Fleet::set_link(cx, "settled", |link| {
            link.standing = Standing::Outside;
            link.last = Some(Instant::now());
        });

        Fleet::release_pairing(cx, 9);

        // The already-settled approved link restarted immediately; approved
        // running links keep a pending retry; unapproved running links do not.
        assert_eq!(Fleet::standing(cx, "settled"), Standing::Unknown);
        Fleet::set_link(cx, "unapproved", |link| {
            assert!(!link.retry_merge);
            link.settle(Standing::Outside, Vec::new(), Vec::new(), None);
            assert_eq!(link.standing, Standing::Outside);
        });
        Fleet::set_link(cx, "in-flight", |link| {
            assert!(link.retry_merge);
            link.settle(Standing::Outside, Vec::new(), Vec::new(), None);
            assert_eq!(link.standing, Standing::Unknown);
            assert!(!link.running);
            assert!(!link.retry_merge);
            assert!(link.due("m", &[], Instant::now()).is_some());
        });
        // A running sync that settles to Member clears the retry without restarting.
        Fleet::set_link(cx, "in-flight-member", |link| {
            assert!(link.retry_merge);
            link.settle(
                Standing::Member,
                vec!["h1".into()],
                vec!["h1".into()],
                Some("host-1".into()),
            );
            assert_eq!(link.standing, Standing::Member);
            assert!(!link.retry_merge);
            assert_eq!(link.host.as_deref(), Some("host-1"));
        });
    });
}

#[test]
fn gaining_relays_retries_approved_running_syncs_that_settle_as_plain() {
    let without_relays = member_view(&[]);
    let with_relays = member_view(&["https://relay.example"]);
    let fleet_id = without_relays.fleet.clone();
    let mut fleet = Fleet {
        view: Some(without_relays),
        reads: 1,
        ..Fleet::default()
    };
    reach_machines(
        &mut fleet,
        &[
            ("running-plain", "deploy@build-01"),
            ("unapproved-plain", "deploy@build-02"),
        ],
    );
    fleet
        .approved_merges
        .insert("deploy@build-01".into(), (fleet_id, Instant::now()));
    fleet.links.insert(
        "running-plain".into(),
        Link {
            running: true,
            ..Link::default()
        },
    );
    fleet.links.insert(
        "unapproved-plain".into(),
        Link {
            running: true,
            ..Link::default()
        },
    );
    fleet.answered(1, Ok(Some(with_relays)));
    let approved = fleet.links.get_mut("running-plain").unwrap();
    assert!(approved.retry_merge);
    approved.settle(Standing::NoDaemon, Vec::new(), Vec::new(), None);
    assert_eq!(approved.standing, Standing::Unknown);
    assert!(approved.due("m", &[], Instant::now()).is_some());

    let unapproved = fleet.links.get_mut("unapproved-plain").unwrap();
    assert!(!unapproved.retry_merge);
}
