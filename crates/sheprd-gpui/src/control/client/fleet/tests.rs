use super::*;
use sheprd_remote_control::control::fleet::{HostView, MemberView};

fn view() -> View {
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
        fleet: "ab".repeat(32),
        me: "a1".into(),
        members: vec![
            MemberView {
                id: "a1".into(),
                name: "studio".into(),
                kind: Kind::Computer,
                admitted_by: None,
            },
            MemberView {
                id: "p2".into(),
                name: "iPhone".into(),
                kind: Kind::Phone,
                admitted_by: Some("a1".into()),
            },
        ],
        hosts: vec![HostView {
            direct_target: None,
            id: "h1".into(),
            name: "build-01".into(),
            kind: HostKind::Agent,
            user: "deploy".into(),
            added_by: "a1".into(),
            grants: vec!["a1".into()],
            relays: Vec::new(),
            target: Some("deploy@r-0011223344556677.sheprd.invalid".into()),
            ssh_host_keys: Vec::new(),
            rev: 1,
            held: false,
            flagged: false,
        }],
        removed: 1,
        equivocating: Vec::new(),
        suspended: Vec::new(),
        pending: 0,
        heads: Vec::new(),
        locators: Vec::new(),
        hosted: None,
    }
}

#[test]
fn status_names_members_and_hosts() {
    let view = view();
    let all = text(&view, Part::All);
    assert!(all.contains("2 members, 1 hosts, 1 removed"), "{all}");
    assert!(
        all.contains("a1  studio  computer  founder  (this computer)"),
        "{all}"
    );
    assert!(
        all.contains("p2  iPhone  phone  admitted by studio"),
        "{all}"
    );
    assert!(all.contains("h1  build-01  agent  added by studio  1 allowed  ssh deploy@r-0011223344556677.sheprd.invalid"), "{all}");
    assert!(!text(&view, Part::Members).contains("build-01"));
    assert!(!text(&view, Part::Hosts).contains("iPhone"));
}

#[test]
fn status_says_when_the_log_is_full() {
    let mut view = view();
    assert!(!text(&view, Part::All).contains("is full"));
    view.full = Some(sheprd_remote_control::control::fleet::FullView {
        since_ms: 0,
        last_ms: 1,
        refusals: 12,
    });
    let all = text(&view, Part::All);
    assert!(
        all.contains("fleet log is full: 12 changes refused"),
        "{all}"
    );
}

#[test]
fn status_says_when_the_fleet_split_or_changes_wait() {
    let mut view = view();
    let all = text(&view, Part::All);
    assert!(!all.contains("split") && !all.contains("waited"), "{all}");
    view.pending = 3;
    view.stuck_since_ms = Some(0);
    view.split = Some(sheprd_remote_control::control::fleet::SplitView {
        since_ms: 0,
        last_ms: 1,
        root: None,
        others: vec!["cd".repeat(32)],
        reason: "it lacks member 0011223344556677".into(),
    });
    let all = text(&view, Part::All);
    assert!(
        all.contains("since 1970-01-01T00:00:00+00:00: it lacks member 0011223344556677"),
        "{all}"
    );
    assert!(
        all.contains("starts from its founding, theirs from cdcdcdcdcdcdcdcd"),
        "{all}"
    );
    assert!(all.contains("3 changes have waited since 1970"), "{all}");
}

#[test]
fn no_fleet_prints_nothing_found() {
    let output = output(
        &Reply::Status {
            view: None,
            error: None,
        },
        Part::All,
    )
    .unwrap();
    assert_eq!(output.text, "This computer is in no fleet");
    assert_eq!(output.status, crate::control::client::exit::NOTHING);
}

#[test]
fn a_daemon_that_cannot_be_read_fails_rather_than_saying_no_fleet() {
    let output = output(
        &Reply::Status {
            view: None,
            error: Some("Connection refused".into()),
        },
        Part::All,
    )
    .unwrap();
    assert_eq!(output.text, "Could not read the fleet: Connection refused");
    assert_eq!(output.status, crate::control::client::exit::REFUSED);
}

#[test]
fn fleet_update_prints_targets_skipped_and_nothing_when_empty() {
    let reply = Reply::Update {
        targets: vec![
            crate::control::protocol::hosts::UpdateTarget {
                host: "Studio".into(),
                local: false,
                current: Some("20261101.1".into()),
                latest: Some("20261109.2".into()),
                offered: true,
            },
            crate::control::protocol::hosts::UpdateTarget {
                host: "MacBook".into(),
                local: true,
                current: Some("20261101.1".into()),
                latest: None,
                offered: false,
            },
        ],
        skipped: vec![crate::control::protocol::hosts::UpdateSkipped {
            host: "Laptop".into(),
            reason: "offline".into(),
        }],
    };
    let out = output(&reply, Part::All).unwrap();
    assert_eq!(out.status, 0);
    assert!(
        out.text.contains("Studio (20261101.1 -> 20261109.2)"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains(
            "MacBook (20261101.1, check and update if newer) [this computer, updates last]"
        ),
        "{}",
        out.text
    );
    assert!(out.text.contains("Laptop: offline"), "{}", out.text);

    let empty = output(
        &Reply::Update {
            targets: Vec::new(),
            skipped: vec![crate::control::protocol::hosts::UpdateSkipped {
                host: "Laptop".into(),
                reason: "offline".into(),
            }],
        },
        Part::All,
    )
    .unwrap();
    assert_eq!(empty.status, crate::control::client::exit::NOTHING);
    assert!(
        empty.text.contains("No Sheprd in the fleet can update"),
        "{}",
        empty.text
    );
}
