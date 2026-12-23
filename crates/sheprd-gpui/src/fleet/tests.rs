use super::*;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

mod auto_merge;
mod join;
mod pace;
mod pairing_error;
mod restart;
mod scrub;
mod settle;
mod stuck;

mod plain;

fn link(standing: Standing, ago: Duration, synced: &[&str]) -> (Link, Instant) {
    let now = Instant::now() + Duration::from_secs(7200);
    let link = Link {
        heads: Vec::new(),
        synced: synced.iter().map(|head| (*head).to_owned()).collect(),
        last: Some(now - ago),
        running: false,
        retry_merge: false,
        host: None,
        pull_resume: None,
        standing,
        offer: None,
        failures: 0,
        full: false,
        behind_since: None,
    };
    (link, now)
}

#[test]
fn a_member_syncs_when_this_computer_moved_or_now_and_then() {
    let mine = vec!["h2".to_owned()];
    let (fresh, now) = link(Standing::Member, Duration::from_secs(5), &["h2"]);
    assert!(!fresh.due("m", &mine, now).is_some());
    let (moved, now) = link(Standing::Member, Duration::from_secs(5), &["h1"]);
    assert!(moved.due("m", &mine, now).is_some());
    let (stale, now) = link(
        Standing::Member,
        crate::fleet::pace::REFRESH * 5 / 4,
        &["h2"],
    );
    assert!(stale.due("m", &mine, now).is_some());
}

#[test]
fn machines_outside_the_fleet_are_asked_rarely() {
    let mine = vec!["h1".to_owned()];
    let (outside, now) = link(Standing::Outside, Duration::from_secs(600), &[]);
    assert!(!outside.due("m", &mine, now).is_some());
    let (outside, now) = link(Standing::Outside, OUTSIDE, &[]);
    assert!(outside.due("m", &mine, now).is_some());
    let (failed, now) = link(
        Standing::Failed,
        crate::fleet::pace::RETRY_FIRST * 5 / 4,
        &[],
    );
    assert!(failed.due("m", &mine, now).is_some());
    let (mut running, now) = link(Standing::Unknown, OUTSIDE, &[]);
    running.running = true;
    assert!(!running.due("m", &mine, now).is_some());
    assert!(Link::default().due("m", &mine, now).is_some());
}

#[test]
fn machines_show_their_target() {
    let ssh = ConnectTarget::Ssh {
        target: "me@build-01".into(),
        session: "default".into(),
    };
    assert_eq!(label("id", &ssh), "me@build-01");
    assert_eq!(label("id", &ConnectTarget::Local), "id");
}

#[test]
fn machines_show_by_the_name_devices_gives_them() {
    let relay = ConnectTarget::Ssh {
        target: "penso@r-c122c28593608ee9.sheprd.invalid".into(),
        session: "default".into(),
    };
    let names = BTreeMap::from([
        ("paired".to_owned(), "m4max".to_owned()),
        ("blank".to_owned(), "  ".to_owned()),
    ]);
    assert_eq!(named("paired", &relay, &names), "m4max");
    // A blank or missing name falls back to the target.
    assert_eq!(
        named("blank", &relay, &names),
        "penso@r-c122c28593608ee9.sheprd.invalid"
    );
    assert_eq!(named("other", &ConnectTarget::Local, &names), "other");
}

#[test]
fn a_fleet_host_keeps_one_saved_device_id() {
    let host = "0123456789abcdef0123456789ABCDEF0123456789abcdef0123456789abcdef";
    assert_eq!(
        saved::device_id(host).as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );
    assert_eq!(saved::device_id("short"), None);
}

#[test]
fn an_answer_reads_or_says_why_not() {
    let applied = remote::parse_applied(br#"{"fleet":"f","heads":["h"],"ops":[]}"#).unwrap();
    assert_eq!(applied.fleet, "f");
    assert!(matches!(
        remote::parse_applied(b"nope"),
        Err(Error::Answer(_))
    ));
}

#[test]
fn an_approval_at_pairing_is_used_once_and_expires() {
    use sheprd_remote_control::control::{DeviceId, fleet::Kind, fleet::sync::Join};
    let join = |device: &str| Join {
        member: device.into(),
        name: "phone".into(),
        kind: Kind::Phone,
        bundle: "b".into(),
        signature: "s".into(),
        device: "iPhone".into(),
        device_id: DeviceId(device.into()),
        received_ms: 1,
    };
    let now = Instant::now() + Duration::from_secs(7200);
    let mut expected = HashMap::from([
        (
            DeviceId("fresh".into()),
            ("f1".into(), now - Duration::from_secs(5)),
        ),
        (DeviceId("old".into()), ("f1".into(), now - joins::EXPECT)),
        // Given while this computer was in another fleet.
        (DeviceId("elsewhere".into()), ("f0".into(), now)),
    ]);
    let (admit, rest) = joins::settle(
        &mut expected,
        "f1",
        vec![join("fresh"), join("old"), join("elsewhere"), join("other")],
        now,
    );
    assert_eq!(admit, vec![join("fresh")]);
    assert_eq!(rest, vec![join("old"), join("elsewhere"), join("other")]);
    assert!(expected.is_empty());
}

fn fleet_view(heads: &[&str]) -> View {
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
        me: "a".into(),
        members: Vec::new(),
        hosts: Vec::new(),
        removed: 0,
        equivocating: Vec::new(),
        suspended: Vec::new(),
        pending: 0,
        heads: heads.iter().map(|head| (*head).to_owned()).collect(),
        locators: Vec::new(),
        hosted: None,
    }
}

#[test]
fn an_older_read_never_replaces_a_newer_view() {
    let mut fleet = Fleet {
        reads: 2,
        asking: true,
        ..Fleet::default()
    };
    // The second read answered first; the first answers late.
    assert!(fleet.answered(2, Ok(Some(fleet_view(&["new"])))));
    assert!(!fleet.answered(1, Ok(Some(fleet_view(&["old"])))));
    assert!(!fleet.answered(1, Ok(None)));
    assert_eq!(fleet.view, Some(fleet_view(&["new"])));
    assert!(!fleet.asking);
}

fn host(id: &str, target: &str) -> sheprd_client::SavedHost {
    sheprd_client::SavedHost {
        id: id.into(),
        label: id.into(),
        target: target.into(),
        session: "default".into(),
        enabled: true,
    }
}

fn wanted_host(id: &str, target: &str, user: &str, keys: &[&str]) -> saved::WantedHost {
    saved::WantedHost {
        host: host(id, target),
        user: Some(user.into()),
        ssh_host_keys: keys.iter().map(|key| (*key).to_owned()).collect(),
    }
}

fn saved_identity(user: Option<&str>, keys: &[&str]) -> saved::SavedIdentity {
    saved::SavedIdentity {
        user: user.map(str::to_owned),
        keys: keys.iter().map(|key| (*key).to_owned()).collect(),
    }
}

#[test]
fn a_fleet_host_whose_route_moved_is_saved_again_not_forgotten() {
    let before = BTreeSet::from(["moved".to_owned(), "same".to_owned(), "gone".to_owned()]);
    let saved_now = [
        host("moved", "me@r-old.sheprd.invalid"),
        host("same", "me@r-same.sheprd.invalid"),
        host("gone", "me@r-gone.sheprd.invalid"),
        host("mine", "me@build-01"),
    ];
    let wanted = [
        wanted_host("moved", "me@r-new.sheprd.invalid", "me", &[]),
        wanted_host("same", "me@r-same.sheprd.invalid", "me", &[]),
        wanted_host("new", "me@r-fresh.sheprd.invalid", "me", &[]),
        // A person saved this id: it is left alone.
        wanted_host("mine", "me@r-other.sheprd.invalid", "me", &[]),
    ];
    let plan = saved::plan(&before, &saved_now, &HashMap::new(), &wanted);
    assert_eq!(plan.forget, vec!["moved".to_owned(), "gone".to_owned()]);
    assert_eq!(
        plan.save,
        vec![
            host("moved", "me@r-new.sheprd.invalid"),
            host("new", "me@r-fresh.sheprd.invalid"),
        ]
    );
    assert_eq!(
        plan.kept,
        BTreeSet::from(["moved".to_owned(), "new".to_owned(), "same".to_owned()])
    );
}

#[test]
fn fleet_skips_and_forgets_duplicates_matching_an_existing_ssh_host_key_and_user() {
    let before = BTreeSet::from(["fleet-old".to_owned()]);
    let saved_now = [
        host("ts-1", "m4-pro-1.taile9ca9.ts.net"),
        host("fleet-old", "penso@r-73d6e8be8c302847.sheprd.invalid"),
        host("ts-2", "m4-pro-2.taile9ca9.ts.net"),
    ];
    let saved_identities = HashMap::from([
        (
            "ts-1".to_owned(),
            saved_identity(Some("penso"), &["ssh-ed25519 AAAAkey1"]),
        ),
        (
            "ts-2".to_owned(),
            saved_identity(Some("penso"), &["ssh-ed25519 AAAAkey2"]),
        ),
    ]);
    let wanted = [
        // Existing fleet duplicate whose key and user match ts-1 -> forgotten!
        wanted_host(
            "fleet-old",
            "penso@r-73d6e8be8c302847.sheprd.invalid",
            "penso",
            &["ssh-ed25519 AAAAkey1"],
        ),
        // New fleet host whose key and user match ts-2 -> never saved as duplicate!
        wanted_host(
            "fleet-new-dup",
            "penso@r-6daa517b70c09470.sheprd.invalid",
            "penso",
            &["ssh-ed25519 AAAAkey2"],
        ),
        // Same host key as ts-1, but DIFFERENT SSH account (`bob` != `penso`) -> kept separate!
        wanted_host(
            "fleet-other-user",
            "bob@r-9999999999999999.sheprd.invalid",
            "bob",
            &["ssh-ed25519 AAAAkey1"],
        ),
        // Fleet-only host -> saved normally!
        wanted_host(
            "fleet-unique",
            "penso@r-7e5816f9ebee23fd.sheprd.invalid",
            "penso",
            &["ssh-ed25519 AAAAkey3"],
        ),
    ];
    let plan = saved::plan(&before, &saved_now, &saved_identities, &wanted);
    assert_eq!(plan.forget, vec!["fleet-old".to_owned()]);
    assert_eq!(
        plan.save,
        vec![
            host("fleet-other-user", "bob@r-9999999999999999.sheprd.invalid"),
            host("fleet-unique", "penso@r-7e5816f9ebee23fd.sheprd.invalid"),
        ]
    );
    assert_eq!(
        plan.kept,
        BTreeSet::from(["fleet-other-user".to_owned(), "fleet-unique".to_owned()])
    );
}

#[test]
fn an_older_update_of_the_saved_devices_never_runs_after_a_newer_one() {
    let saving = saved::Saving::default();
    let ran = std::cell::RefCell::new(Vec::new());
    saving.run(2, || ran.borrow_mut().push(2));
    saving.run(1, || ran.borrow_mut().push(1));
    saving.run(3, || ran.borrow_mut().push(3));
    assert_eq!(*ran.borrow(), vec![2, 3]);
}

#[test]
fn leaving_the_fleet_forgets_every_device_it_saved() {
    let before = BTreeSet::from(["one".to_owned(), "two".to_owned()]);
    let saved_now = [
        host("one", "me@r-one.sheprd.invalid"),
        host("two", "me@r-two.sheprd.invalid"),
        host("mine", "me@build-01"),
    ];
    // In no fleet: nothing is wanted.
    let wanted = saved::wanted(None);
    assert!(wanted.is_empty());
    let plan = saved::plan(&before, &saved_now, &HashMap::new(), &wanted);
    assert_eq!(plan.forget, vec!["one".to_owned(), "two".to_owned()]);
    assert!(plan.save.is_empty() && plan.kept.is_empty());
}

#[test]
fn the_first_answer_of_no_fleet_counts_as_a_change() {
    let mut fleet = Fleet {
        reads: 1,
        ..Fleet::default()
    };
    // A failure is no answer.
    assert!(!fleet.answered(1, Err(Some("refused".into()))));
    fleet.reads = 2;
    assert!(fleet.answered(2, Ok(None)));
    fleet.reads = 3;
    assert!(!fleet.answered(3, Ok(None)));
}

#[test]
fn a_removed_host_that_holds_its_removal_is_never_synced_again() {
    let mine = vec!["h1".to_owned()];
    let (removed, now) = link(Standing::Removed, OUTSIDE * 100, &[]);
    assert!(!removed.due("m", &mine, now).is_some());
}

#[test]
fn a_removed_host_shared_again_or_another_fleet_is_synced_again() {
    let mut view = fleet_view(&["h"]);
    let mut fleet = Fleet {
        view: Some(view.clone()),
        reads: 1,
        ..Fleet::default()
    };
    let (mut removed, _) = link(Standing::Removed, Duration::ZERO, &[]);
    removed.host = Some("host-1".into());
    fleet.links.insert("m1".into(), removed.clone());
    // Still removed: the stop stands.
    fleet.answered(1, Ok(Some(view.clone())));
    assert_eq!(fleet.links["m1"].standing, Standing::Removed);
    // Shared again: synced again.
    view.hosts
        .push(sheprd_remote_control::control::fleet::HostView {
            id: "host-1".into(),
            name: "build-01".into(),
            kind: HostKind::Sheprd,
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
        });
    fleet.reads = 2;
    fleet.answered(2, Ok(Some(view)));
    assert_eq!(fleet.links["m1"].standing, Standing::Unknown);
    // Another fleet: nothing a machine said of the old one holds.
    let (member, _) = link(Standing::Member, Duration::ZERO, &["h"]);
    fleet.links.insert("m2".into(), member);
    let mut other = fleet_view(&["x"]);
    other.fleet = "e".repeat(64);
    fleet.reads = 3;
    fleet.answered(3, Ok(Some(other)));
    assert_eq!(fleet.links["m2"].standing, Standing::Unknown);
    assert!(Link::default().due("m", &[], Instant::now()).is_some());
}

#[test]
fn a_successful_read_clears_an_earlier_failure() {
    let mut fleet = Fleet {
        reads: 1,
        ..Fleet::default()
    };
    fleet.answered(1, Err(Some("refused".into())));
    assert_eq!(fleet.error.as_deref(), Some("refused"));
    fleet.reads = 2;
    fleet.answered(2, Ok(None));
    assert_eq!(fleet.error, None);
}

#[test]
fn fleet_plan_drops_already_missing_saved_profiles_without_forgetting_them() {
    let before = BTreeSet::from([
        "already-gone".to_owned(),
        "covered-gone".to_owned(),
        "still-here".to_owned(),
    ]);
    let saved_now = [
        host("ts-1", "studio.example.ts.net"),
        host("still-here", "penso@r-1111111111111111.sheprd.invalid"),
    ];
    let saved_identities = HashMap::from([(
        "ts-1".to_owned(),
        saved_identity(Some("penso"), &["ssh-ed25519 AAAAkey1"]),
    )]);
    let wanted = [
        wanted_host(
            "covered-gone",
            "penso@r-2222222222222222.sheprd.invalid",
            "penso",
            &["ssh-ed25519 AAAAkey1"],
        ),
        wanted_host(
            "still-here",
            "penso@r-1111111111111111.sheprd.invalid",
            "penso",
            &["ssh-ed25519 AAAAkey2"],
        ),
    ];
    let plan = saved::plan(&before, &saved_now, &saved_identities, &wanted);
    assert!(
        plan.forget.is_empty(),
        "profiles already absent from saved must not be passed to forget: {:?}",
        plan.forget
    );
    assert_eq!(plan.kept, BTreeSet::from(["still-here".to_owned()]));
    // The host a person's own device stands for is named, so relay sharing
    // offers it once, under that device.
    assert_eq!(
        plan.covered,
        BTreeMap::from([("covered-gone".to_owned(), "ts-1".to_owned())])
    );
}

#[test]
fn a_held_host_a_person_saved_is_matched_by_user_and_host_key() {
    let saved_identities = HashMap::from([
        (
            "studio".to_owned(),
            saved_identity(Some("penso"), &["ssh-ed25519 AAAAkey1"]),
        ),
        (
            "other".to_owned(),
            saved_identity(Some("root"), &["ssh-ed25519 AAAAkey2"]),
        ),
    ]);
    let held = |id: &str, user: &str, key: &str| saved::HeldHost {
        id: id.to_owned(),
        user: Some(user.to_owned()),
        ssh_host_keys: vec![key.to_owned()],
    };
    let covers = saved::held_covers(
        &saved_identities,
        &[
            held("a", "penso", "ssh-ed25519 AAAAkey1"),
            // Same keys, another account: not the same device.
            held("b", "penso", "ssh-ed25519 AAAAkey2"),
            held("c", "penso", "ssh-ed25519 AAAAkey3"),
        ],
    );
    assert_eq!(
        covers,
        BTreeMap::from([("a".to_owned(), "studio".to_owned())])
    );
}

#[test]
fn mid_sync_remote_errors_do_not_downgrade_a_proven_member_to_outside() {
    use flows::{Asked, follow_up_asked};

    assert!(matches!(
        follow_up_asked(Err(Error::NoProgram), "host-a"),
        Err(Error::NoProgram)
    ));
    assert!(matches!(
        follow_up_asked(Ok(Asked::Unproven), "host-a"),
        Err(Error::Unexpected)
    ));
    assert!(matches!(
        follow_up_asked(Ok(Asked::Fleet(Box::default(), "host-a".into())), "host-a"),
        Ok(Ok(_))
    ));
    assert!(matches!(
        follow_up_asked(Ok(Asked::Fleet(Box::default(), "host-b".into())), "host-a"),
        Ok(Err(Standing::Outside))
    ));
    assert!(matches!(
        follow_up_asked(Err(Error::NotInFleet), "host-a"),
        Ok(Err(Standing::Outside))
    ));
    assert!(matches!(
        follow_up_asked(Err(Error::OtherFleet), "host-a"),
        Ok(Err(Standing::Elsewhere))
    ));
    assert!(matches!(
        follow_up_asked(Ok(Asked::Removed("host-a".into())), "host-a"),
        Ok(Err(Standing::Removed))
    ));
}

#[test]
fn link_clears_pull_resume_on_settle_and_restart() {
    let mut machine = Link {
        pull_resume: Some(("host-a".into(), vec!["a".repeat(64)])),
        ..Link::default()
    };
    machine.settle(
        Standing::Member,
        vec!["b".repeat(64)],
        vec!["c".repeat(64)],
        Some("host-a".into()),
    );
    assert!(machine.pull_resume.is_none());

    machine.pull_resume = Some(("host-a".into(), vec!["d".repeat(64)]));
    machine.restart();
    assert!(machine.pull_resume.is_none());
}
