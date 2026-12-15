use super::NOW;
use crate::pod::{Action, Ledger, Match, Member, peers};

fn agent(chat: &str, worktree: &str) -> Member {
    Member {
        host: None,
        agent: "Codex".into(),
        chat: chat.into(),
        branch: worktree.into(),
        worktree: worktree.into(),
    }
}

#[test]
fn coordination_is_direct_and_prefers_symbols_to_weaker_signals() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state/pod.sqlite3");
    let mut db = Ledger::open(&path).unwrap();
    let a = agent("A", "one");
    let b = agent("B", "two");
    let c = agent("C", "three");
    let d = agent("D", "one");
    let timeout = ("src/lib.rs".to_owned(), Some("TIMEOUT".into()));
    let cap = ("src/lib.rs".to_owned(), Some("CAP".into()));
    let menu = ("menu.rs".to_owned(), None);
    db.record(&a, &Action::Plan, std::slice::from_ref(&timeout), NOW)
        .unwrap();
    db.record(&b, &Action::Edit, &[cap.clone(), menu.clone()], NOW)
        .unwrap();
    db.record(&c, &Action::Edit, &[menu], NOW).unwrap();
    db.record(&d, &Action::Edit, &[cap], NOW).unwrap();
    let read = Ledger::open(&path).unwrap();
    let found = peers(&read.recent(NOW).unwrap(), &a);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].activity.member, d);
    assert_eq!(found[0].reason, Match::Worktree);
    db.record(&b, &Action::Edit, &[timeout], NOW + 1).unwrap();
    let found = peers(&read.recent(NOW + 1).unwrap(), &a);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].reason, Match::Symbol);
    assert_eq!(found[0].activity.member, b);
    db.leave(&b.chat).unwrap();
    assert_eq!(peers(&read.recent(NOW + 2).unwrap(), &a).len(), 1);
    assert!(read.recent(NOW + 1000).unwrap().is_empty());
}

#[test]
fn commits_preserve_other_edits_and_a_branch_change_forgets_old_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Ledger::open(&dir.path().join("state/pod.sqlite3")).unwrap();
    let mut a = agent("A", "shared");
    let b = agent("B", "shared");
    let path = [("src/lib.rs".into(), None)];
    for m in [&a, &b] {
        db.record(m, &Action::Edit, &path, NOW).unwrap();
    }
    let commit = Action::Commit("123abcd".into());
    db.record(&a, &commit, &path, NOW + 1).unwrap();
    let events = db.recent(NOW + 1).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(peers(&events, &b)[0].activity.action, commit);
    assert_eq!(peers(&events, &a)[0].activity.action, Action::Edit);
    a.branch = "other".into();
    db.record(&a, &Action::Active, &[(String::new(), None)], NOW + 2)
        .unwrap();
    assert!(
        !db.recent(NOW + 2)
            .unwrap()
            .iter()
            .any(|e| e.action == commit)
    );
    assert!(
        db.record(&a, &Action::Edit, &[("<sheprd>".into(), None)], NOW + 3)
            .is_err()
    );
}

use crate::pod::network::{Exchange, MAX_BYTES, Network};
use uuid::Uuid;

fn connected(dir: &std::path::Path, id: &str, project: Uuid) -> (Ledger, Network) {
    let host = dir.join(id);
    let mut ledger = Ledger::open(&host.join("pod.sqlite3")).unwrap();
    let path = host.join("network.sqlite3");
    ledger.connect(project, Network::at(&path).unwrap());
    (ledger, Network::at(&path).unwrap())
}

#[test]
fn a_desktop_without_a_checkout_connects_matching_remote_work_and_withdraws_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let project = Uuid::new_v4();
    let desktop = Network::at(&dir.join("desktop/network.sqlite3")).unwrap();
    let (mut a, mut host_a) = connected(dir, "A", project);
    let (mut b, mut host_b) = connected(dir, "B", project);
    let (mut c, host_c) = connected(dir, "C", project);
    let (mut fork, fork_host) = connected(dir, "fork", Uuid::new_v4());
    let first = agent("first-private-chat", "one");
    let second = agent("second-private-chat", "private-branch");
    let target = [("private/file.rs".to_string(), Some("IMPORTANT".to_string()))];
    a.record(&first, &Action::Plan, &target, NOW).unwrap();
    b.record(&second, &Action::Edit, &target, NOW).unwrap();
    c.record(
        &agent("third", "three"),
        &Action::Edit,
        &[("private/file.rs".into(), Some("OTHER".into()))],
        NOW,
    )
    .unwrap();
    fork.record(&agent("fourth", "four"), &Action::Edit, &target, NOW)
        .unwrap();
    let router = desktop.snapshot(NOW).unwrap();
    assert!(router.is_empty());
    let left = host_a.snapshot(NOW).unwrap();
    let encoded = Exchange::LocalV1(host_b.snapshot(NOW).unwrap())
        .encode()
        .unwrap();
    for private in [
        "private/file.rs",
        "IMPORTANT",
        "second-private-chat",
        "private-branch",
    ] {
        assert!(!String::from_utf8_lossy(&encoded).contains(private));
    }
    let Exchange::LocalV1(right) = Exchange::decode(&encoded).unwrap() else {
        panic!()
    };
    let third = host_c.snapshot(NOW).unwrap();
    let other = fork_host.snapshot(NOW).unwrap();
    let sources = [&left, &right, &third, &other];
    assert!(router.for_host(&third, sources.into_iter()).is_empty());
    assert!(router.for_host(&other, sources.into_iter()).is_empty());
    let delivery = router.for_host(&left, sources.into_iter());
    host_a.receive(&delivery, NOW).unwrap();
    host_b
        .receive(&router.for_host(&right, sources.into_iter()), NOW)
        .unwrap();
    let left_events = a.recent(NOW).unwrap();
    let right_events = b.recent(NOW).unwrap();
    let grouped = a.groups(&left_events);
    assert_eq!(grouped.len(), 1);
    assert_eq!(grouped[0].members.len(), 2);
    assert_eq!(grouped[0].id, b.groups(&right_events)[0].id);
    let nearby = peers(&left_events, &first);
    assert_eq!(nearby.len(), 1);
    assert!(nearby[0].activity.member.host.is_some());
    assert_eq!(nearby[0].reason, Match::Symbol);
    assert_eq!(peers(&b.recent(NOW).unwrap(), &second).len(), 1);
    assert!(peers(&a.recent(NOW + 61).unwrap(), &first).is_empty());
    b.leave(&second.chat).unwrap();
    let empty = host_b.snapshot(NOW + 1).unwrap();
    assert!(
        empty.is_empty(),
        "a received signal must never be forwarded"
    );
    let next = desktop.snapshot(NOW + 1).unwrap();
    host_a
        .receive(&next.for_host(&left, [&empty].into_iter()), NOW + 1)
        .unwrap();
    host_a.receive(&delivery, NOW + 2).unwrap();
    assert!(peers(&a.recent(NOW + 2).unwrap(), &first).is_empty());
    assert!(a.groups(&a.recent(NOW + 2).unwrap()).is_empty());
}

#[test]
fn local_and_remote_commit_matches_are_scoped_to_observed_files() {
    let tmp = tempfile::tempdir().unwrap();
    let project = Uuid::new_v4();
    let (mut a, mut local) = connected(tmp.path(), "A", project);
    let (mut b, remote) = connected(tmp.path(), "B", project);
    let me = agent("first", "branch");
    let path = ("test.rs".into(), None);
    a.record(&me, &Action::Edit, std::slice::from_ref(&path), NOW)
        .unwrap();
    b.record(
        &agent("second", "branch"),
        &Action::Commit("0123456789abcdef".into()),
        &[path, ("secret.rs".into(), None)],
        NOW - 10,
    )
    .unwrap();
    let router = local.snapshot(NOW).unwrap();
    let matched = router.for_host(&router, [&remote.snapshot(NOW).unwrap()].into_iter());
    local.receive(&matched, NOW).unwrap();
    let events = a.recent(NOW).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].path, "test.rs");
    assert_eq!(events[1].action, Action::Commit("01234567".into()));
    assert_eq!(events[1].at, NOW - 10);
    assert!(Exchange::decode(&vec![0; MAX_BYTES + 1]).is_err());
    assert!(Exchange::decode(br#"{"LocalV1":{"sender":"evil"}}"#).is_err());
    assert!(Exchange::decode(br#""PullV2""#).is_err());
}

#[test]
fn another_clone_on_the_same_host_matches_without_echoing_local_work() {
    let tmp = tempfile::tempdir().unwrap();
    let project = Uuid::new_v4();
    let (mut a, network) = connected(tmp.path(), "A", project);
    let mut b = Ledger::open(&tmp.path().join("clone/pod.sqlite3")).unwrap();
    b.connect(project, network);
    let me = agent("mine", "local");
    a.record(&me, &Action::Edit, &[("test.rs".into(), None)], NOW)
        .unwrap();
    assert_eq!(a.recent(NOW).unwrap().len(), 1);
    b.record(
        &agent("other", "local"),
        &Action::Edit,
        &[("test.rs".into(), Some("foo".into()))],
        NOW,
    )
    .unwrap();
    let events = a.recent(NOW).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(peers(&events, &me)[0].reason, Match::File);
    assert_eq!(
        a.groups(&events)[0].id,
        b.groups(&b.recent(NOW).unwrap())[0].id
    );
}
