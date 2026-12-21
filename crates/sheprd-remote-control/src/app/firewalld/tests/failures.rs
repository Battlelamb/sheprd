//! What a failure leaves behind: the halves an undone open takes back
//! down, the record a failed change keeps for the next sync, and what
//! the failure says. The mechanics live in [`apply`].

use super::*;
// The rezone tests bind to loopback, which every computer running
// these tests has; the interface's own name is no part of what they
// assert.
use std::net::{IpAddr, Ipv4Addr};

/// A rezone whose old-zone close fails leaves the record naming every zone
/// the rule stands in, under no bind: a later disable takes the rule down
/// in every zone, a port change closes the old port in every zone, and the
/// next sync raises it again — a record naming no bind is raised again —
/// so the unfinished close is retried however the bind and the interfaces
/// stand.
#[test]
fn a_rezone_whose_close_fails_records_every_zone_it_stands_in() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work:192.0.2.7").unwrap();
    // The new zone "home" raises, then the old zone "work" fails to come
    // down: the record names both zones, under no bind.
    let mut script = Script::with(vec![
        (Some(0), "home"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(13), "COMMAND_FAILED: could not remove port 7443/tcp"),
    ]);
    let error = apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Rezone { port: 7443 },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:7443:{}:home,work:", loopback_interfaces()).as_str())
    );
}

/// A rezone whose old zones hold an unnamed entry waits when firewalld
/// will not say its default zone: the old rule raised there cannot be told
/// from the new zones, and raising anyway could take down the rule it just
/// raised or forget the old one. Nothing runs, and the record stands for
/// the next sync.
#[test]
fn a_rezone_waits_when_the_default_zone_cannot_be_had() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443::192.0.2.7").unwrap();
    // The interface's zone is "home", but firewalld will not say its
    // default zone, so the unnamed entry cannot be told apart.
    let mut script = Script::with(vec![
        (Some(0), "home"),
        (Some(1), "failed to get default zone"),
    ]);
    let error = apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Rezone { port: 7443 },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    assert!(
        !script.calls.iter().any(|call| {
            call.iter()
                .any(|arg| arg.starts_with("--add-port=") || arg.starts_with("--remove-port="))
        }),
        "no rule was touched: {:?}",
        script.calls
    );
    assert_eq!(written(&temp).as_deref(), Some("7443::192.0.2.7"));
}

#[test]
fn a_move_failing_to_close_the_old_opens_no_new_port() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    let mut script = Script::with(vec![
        (Some(0), "public"),
        (Some(13), "COMMAND_FAILED: could not remove port 7443/tcp"),
    ]);
    let error = apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    // The old rule's close failed in its permanent half, so the new port was
    // never opened: nothing stands open with no record naming it, which is
    // what would leave a later turn-off closing only the old port and never
    // offering to close the new one. The old rule stands, the record names
    // it, and the next sync retries the move.
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("7443"));
}

/// A move closes the old rule before opening the new one, so a move that
/// fails opening the new port leaves remote control without a port until the
/// next sync retries it, closed rather than stranded, and the record still
/// names the old port, which a turn-off then closes as a no-op.
#[test]
fn a_move_failing_to_open_the_new_keeps_the_record_for_the_retry() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    // The old rule closes in both halves, then the new port fails to open in
    // its permanent half, so its runtime half never runs.
    let mut script = Script::with(vec![
        (Some(0), "public"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(13), "COMMAND_FAILED: could not open port 8443/tcp"),
    ]);
    let error = apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    // The old rule came out, then the new port's permanent half failed: the
    // record still names the old port, and closing a port already gone counts
    // as done, so a turn-off in between is a no-op and the next sync retries.
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec!["--remove-port=7443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--add-port=8443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("7443"));
}

/// A move opens the new port permanent-first, so a move whose runtime half
/// fails after the permanent half landed would otherwise leave the new port
/// standing only in the permanent configuration: a later turn-off removes the
/// record without touching it, and the next reload opens a port nothing
/// tracks. The permanent half is undone, so a failed move leaves no rule
/// behind and the record still names the old port for the next sync.
#[test]
fn a_move_whose_new_port_fails_at_runtime_undoes_its_permanent_half() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    // The old rule closes in both halves, the new port's permanent half lands,
    // then its runtime half fails: the permanent rule is undone.
    let mut script = Script::with(vec![
        (Some(0), "public"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(13), "COMMAND_FAILED: could not open port 8443/tcp"),
    ]);
    let error = apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    // The old rule came out, the new port's permanent half was added then
    // undone when its runtime half failed, and the record still names the old
    // port: nothing is left standing only in the permanent configuration.
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec!["--remove-port=7443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--add-port=8443/tcp".to_owned()
            ],
            vec!["--zone=public".to_owned(), "--add-port=8443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--remove-port=8443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("7443"));
}

/// A run that gives up — a deadline reached, a process that would not run —
/// answers with an error and no exit at all, and the new port's permanent
/// half must be undone just the same: standing in the permanent config alone,
/// it is what a later turn-off forgets and a reload opens.
#[test]
fn a_move_whose_new_port_gives_up_at_runtime_undoes_its_permanent_half() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    // The old rule closes in both halves, the new port's permanent half
    // lands, then its runtime half gives up with an error instead of an exit
    // (the fifth call): the permanent rule is undone even though no exit
    // ever came.
    let mut script = Script::with(vec![(Some(0), "public")]).giving_up(vec![4]);
    let error = apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Process(_)), "{error}");
    // The old rule came out, the new port's permanent half was added then
    // undone when its runtime half gave up, and the record still names the
    // old port: nothing is left standing only in the permanent config.
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec!["--remove-port=7443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--add-port=8443/tcp".to_owned()
            ],
            vec!["--zone=public".to_owned(), "--add-port=8443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--remove-port=8443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("7443"));
}

/// The undo is best effort, but not silently: when it fails too, the port
/// still stands in the permanent configuration, and the error the caller
/// reports names that rather than leaving it stranded for a reload to open.
#[test]
fn a_failed_undo_of_the_permanent_half_is_reported() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    // The new port's runtime half gives up, and the undo of its permanent
    // half gives up too (the fifth and sixth calls): neither the add nor
    // its removal ever lands.
    let mut script = Script::with(vec![(Some(0), "public")]).giving_up(vec![4, 5]);
    let error = apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap_err();
    let Error::Stranded { undo, .. } = &error else {
        panic!("expected a stranded rule, got {error:?}");
    };
    // The error names the stranded rule, and the undo's own failure is
    // what it reports.
    assert!(
        error.to_string().contains("could not be removed"),
        "the error should name the stranded rule: {error}"
    );
    assert!(
        !undo.is_empty(),
        "the error should name the undo's failure: {error}"
    );
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec!["--remove-port=7443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--add-port=8443/tcp".to_owned()
            ],
            vec!["--zone=public".to_owned(), "--add-port=8443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--remove-port=8443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("7443"));
}

/// The undo's own answer counts, not just whether the run errored: a
/// permanent `--remove-port` that exits nonzero did not take the rule down,
/// even though the run itself gave no error, and the surfaced error must
/// still name the stranded rule rather than call the undo a success.
#[test]
fn an_undo_that_exits_nonzero_is_surfaced_too() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    // The new port's runtime half gives up, and the undo of its permanent
    // half runs but exits nonzero (the sixth call): the rule was not taken
    // down, and the error names that.
    let mut script = Script::with(vec![
        (Some(0), "public"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(13), "COMMAND_FAILED: could not remove port 8443/tcp"),
    ])
    .giving_up(vec![4]);
    let error = apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap_err();
    let Error::Stranded { undo, .. } = &error else {
        panic!("expected a stranded rule, got {error:?}");
    };
    assert!(
        error.to_string().contains("could not be removed"),
        "the error should name the stranded rule: {error}"
    );
    // The undo's nonzero exit is what the error reports.
    assert!(
        undo.contains("could not remove port 8443/tcp"),
        "the error should carry the undo's failure: {undo}"
    );
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec!["--remove-port=7443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--add-port=8443/tcp".to_owned()
            ],
            vec!["--zone=public".to_owned(), "--add-port=8443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--remove-port=8443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("7443"));
}

/// A permanent add that gave up at the deadline may still be landing:
/// firewalld finishes a request even when the client that sent it is
/// killed before the reply comes back. The zone it may stand in is
/// recorded under no bind, so the plan raises the rule again and a later
/// turn-off takes it down, instead of leaving a rule that stands with
/// nothing tracking it.
#[test]
fn a_timed_out_open_records_the_zone_it_may_stand_in() {
    let temp = tempfile::TempDir::new().unwrap();
    // The default zone is asked for, and the permanent add then gives up
    // at its deadline (the second call): the runtime half never runs.
    let mut script = Script::with(vec![(Some(0), "public")]).giving_up(vec![1]);
    let error = apply_with_script(&temp, Change::Open { port: 7443 }, &mut script).unwrap_err();
    let Error::Unknown { zone, .. } = &error else {
        panic!("expected an unknown rule, got {error:?}");
    };
    assert_eq!(zone.as_deref(), Some("public"), "{error}");
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
        ]
    );
    // The zone the add may have raised in is named, under no bind: the
    // plan raises the rule again rather than leave it untracked.
    assert_eq!(written(&temp).as_deref(), Some("v2:7443::public:"));
}

/// A timed-out rezone records the old zones and the one the add may have
/// raised in, under no bind: the old rule still stands and the new one may
/// stand too, and the next sync raises the rule again over both.
#[test]
fn a_timed_out_rezone_records_every_zone_the_rule_may_stand_in() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work:192.0.2.7").unwrap();
    // The interface's zone is "home", and the permanent add then gives up
    // at its deadline (the second call).
    let mut script = Script::with(vec![(Some(0), "home")]).giving_up(vec![1]);
    let error = apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Rezone { port: 7443 },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Unknown { .. }), "{error}");
    // The old zone and the uncertain one are both named, under no bind.
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:7443:{}:work,home:", loopback_interfaces()).as_str())
    );
}

/// A timed-out move records the new port in the zone the add may have
/// raised in, under no bind: the old rule is down, and the new port may
/// stand with nothing naming it.
#[test]
fn a_timed_out_move_records_the_new_port_it_may_have_raised() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    // The old rule closes in both halves, and the new port's permanent add
    // then gives up at its deadline (the fourth call).
    let mut script = Script::with(vec![(Some(0), "public")]).giving_up(vec![3]);
    let error = apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Unknown { .. }), "{error}");
    // The new port is named in the zone it may have been raised in, under
    // no bind: the next sync raises it again, and a turn-off takes it down.
    assert_eq!(written(&temp).as_deref(), Some("v2:8443::public:"));
}

/// A permanent rule that already stood before Sheprd's attempt — one the
/// person raised by hand, or one an older run left without a record — is not
/// Sheprd's to erase: a failed open undoes the permanent rule it raised
/// itself, but leaves a rule that stood before it alone.
#[test]
fn a_failed_open_leaves_a_rule_that_stood_before_alone() {
    let temp = tempfile::TempDir::new().unwrap();
    // No record, so the plan asks for an open. The port's permanent rule
    // already stands, so the permanent add reports ALREADY_ENABLED, and the
    // runtime add then fails: the pre-existing rule is left alone, with no
    // undo of the kind a rule this attempt raised would get.
    let mut script = Script::with(vec![
        (Some(0), "public"),
        (Some(ALREADY_ENABLED), "ALREADY_ENABLED"),
        (Some(13), "COMMAND_FAILED: could not open port 8443/tcp"),
    ]);
    let error = apply_with_script(&temp, Change::Open { port: 8443 }, &mut script).unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    // The two halves ran: the permanent add found the rule already
    // standing and the runtime add failed, so no undo removed the rule that
    // stood before Sheprd, and the record was never written.
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--add-port=8443/tcp".to_owned()
            ],
            vec!["--zone=public".to_owned(), "--add-port=8443/tcp".to_owned()],
        ]
    );
    assert_eq!(written(&temp), None);
}

/// A multi-zone open that fails in one zone undoes the zones it already
/// raised, so the failed open leaves nothing behind — the promise a
/// single-zone open keeps — and the record, untouched, still names what
/// stood before for the next sync to retry.
#[test]
fn a_multi_zone_open_failing_part_way_undoes_the_zones_it_raised() {
    let temp = tempfile::TempDir::new().unwrap();
    // eth0 raises in "home", then wlan0's permanent half fails: the home
    // rule comes down again in both halves, and nothing is recorded.
    let mut script = Script::with(vec![
        (Some(0), "home"),
        (Some(0), "docker"),
        (Some(0), "success"),
        (Some(0), "success"),
        (
            Some(13),
            "COMMAND_FAILED: could not open port 7443/tcp in zone docker",
        ),
    ]);
    let error = apply_with(
        temp.path(),
        Change::Open { port: 7443 },
        &["eth0".to_owned(), "wlan0".to_owned()],
        Bind::All,
        |args| script.run(args),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-zone-of-interface=eth0".to_owned()],
            vec!["--get-zone-of-interface=wlan0".to_owned()],
            vec![
                "--zone=home".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
            vec!["--zone=home".to_owned(), "--add-port=7443/tcp".to_owned()],
            vec![
                "--zone=docker".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
            vec![
                "--zone=home".to_owned(),
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec![
                "--zone=home".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp), None);
}

/// A permanent rule that already stood before the open — one the person
/// raised by hand, or one an older run left without a record — is not
/// undone when a later zone fails: a failed multi-zone open undoes only the
/// halves it added itself.
#[test]
fn a_failed_multi_zone_open_leaves_a_rule_that_stood_before_alone() {
    let temp = tempfile::TempDir::new().unwrap();
    // eth0's permanent add reports ALREADY_ENABLED — the permanent rule
    // stood before Sheprd — its runtime add lands, and wlan0's permanent
    // add then fails: the pre-existing permanent rule is left alone, and
    // the runtime half this attempt added comes back down.
    let mut script = Script::with(vec![
        (Some(0), "home"),
        (Some(0), "docker"),
        (Some(ALREADY_ENABLED), "ALREADY_ENABLED"),
        (Some(0), "success"),
        (
            Some(13),
            "COMMAND_FAILED: could not open port 7443/tcp in zone docker",
        ),
    ]);
    let error = apply_with(
        temp.path(),
        Change::Open { port: 7443 },
        &["eth0".to_owned(), "wlan0".to_owned()],
        Bind::All,
        |args| script.run(args),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-zone-of-interface=eth0".to_owned()],
            vec!["--get-zone-of-interface=wlan0".to_owned()],
            vec![
                "--zone=home".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
            vec!["--zone=home".to_owned(), "--add-port=7443/tcp".to_owned()],
            vec![
                "--zone=docker".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
            vec![
                "--zone=home".to_owned(),
                "--remove-port=7443/tcp".to_owned(),
            ],
        ]
    );
    assert_eq!(written(&temp), None);
}

/// A failed open undoes only the halves it added: a runtime-only rule a
/// person raised by hand in a zone is left standing, because taking it
/// down would stop the connections that worked before the attempt.
#[test]
fn a_failed_open_leaves_a_runtime_rule_that_already_stood() {
    let temp = tempfile::TempDir::new().unwrap();
    // "home" already has a runtime-only rule: its permanent add lands and
    // its runtime add reports ALREADY_ENABLED; "docker"'s permanent add
    // then fails, and only the permanent half this attempt added comes
    // back down.
    let mut script = Script::with(vec![
        (Some(0), "home"),
        (Some(0), "docker"),
        (Some(0), "success"),
        (Some(ALREADY_ENABLED), "ALREADY_ENABLED"),
        (
            Some(13),
            "COMMAND_FAILED: could not open port 7443/tcp in zone docker",
        ),
        (Some(0), "success"),
    ]);
    let error = apply_with(
        temp.path(),
        Change::Open { port: 7443 },
        &["eth0".to_owned(), "wlan0".to_owned()],
        Bind::All,
        |args| script.run(args),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Failed { .. }), "{error}");
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-zone-of-interface=eth0".to_owned()],
            vec!["--get-zone-of-interface=wlan0".to_owned()],
            vec![
                "--zone=home".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
            vec!["--zone=home".to_owned(), "--add-port=7443/tcp".to_owned()],
            vec![
                "--zone=docker".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
            vec![
                "--zone=home".to_owned(),
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp), None);
}

/// A record that cannot be written takes its raises back down: a port open
/// with no record naming it is a port a later turn-off never offers to
/// close, standing through reboots in the permanent configuration.
#[test]
fn a_failed_record_write_takes_the_open_back_down() {
    let temp = tempfile::TempDir::new().unwrap();
    // The record path stands as a directory, so the write fails.
    fs::create_dir(record(&temp)).unwrap();
    let mut script = Script::with(vec![(Some(0), "public")]);
    let error = apply_with_script(&temp, Change::Open { port: 7443 }, &mut script).unwrap_err();
    assert!(matches!(error, Error::Io { .. }), "{error}");
    // The rule this attempt raised comes back down, in both halves.
    assert_eq!(
        script.calls,
        vec![
            vec!["--get-default-zone".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
            vec!["--zone=public".to_owned(), "--add-port=7443/tcp".to_owned()],
            vec![
                "--zone=public".to_owned(),
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec![
                "--zone=public".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
        ]
    );
}

/// A move whose final record cannot be written takes the new port back
/// down: the old port is closed and the record still names it, so a new
/// port open with nothing naming it would strand it for a later turn-off
/// to miss.
#[test]
fn a_failed_record_write_takes_a_moved_port_back_down() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    // The record's temporary file stands as a directory: the move reads the
    // record, runs, and its final write fails before the saved record is
    // touched.
    fs::create_dir(temp.path().join(RECORD_TMP)).unwrap();
    let mut script = Script::ok();
    let error = apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Io { .. }), "{error}");
    // The old port came down, and the new port's raises came back down:
    // the record keeps naming the closed old port for the next sync.
    let removed = |port: u16| {
        script
            .calls
            .iter()
            .filter(|call| {
                call.iter()
                    .any(|arg| arg.starts_with(&format!("--remove-port={port}/tcp")))
            })
            .count()
    };
    assert_eq!(
        removed(7443),
        2,
        "the old port came down: {:?}",
        script.calls
    );
    assert_eq!(
        removed(8443),
        2,
        "the new port came back down: {:?}",
        script.calls
    );
    assert_eq!(written(&temp).as_deref(), Some("7443"));
}

/// A rezone whose interim record cannot be written takes the new zones'
/// raises back down and leaves the old ones standing: the record,
/// untouched, still names the old zones, and the next sync raises the rule
/// again.
#[test]
fn a_failed_interim_record_write_takes_a_rezone_back() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work:192.0.2.7").unwrap();
    // The record's temporary file stands as a directory: the interim write
    // fails before the saved record is touched, so the record keeps naming
    // the old zones.
    fs::create_dir(temp.path().join(RECORD_TMP)).unwrap();
    let mut script = Script::with(vec![(Some(0), "home")]);
    let error = apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Rezone { port: 7443 },
        &mut script,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Io { .. }), "{error}");
    // "home" was raised and then taken back down; the old zone "work" was
    // never touched, and the record still names it.
    assert_eq!(
        script.calls,
        vec![
            vec![format!("--get-zone-of-interface={}", loopback_interfaces())],
            vec![
                "--zone=home".to_owned(),
                "--permanent".to_owned(),
                "--add-port=7443/tcp".to_owned()
            ],
            vec!["--zone=home".to_owned(), "--add-port=7443/tcp".to_owned()],
            vec![
                "--zone=home".to_owned(),
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec![
                "--zone=home".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("7443:work:192.0.2.7"));
}

#[test]
fn a_failed_close_keeps_the_record_for_the_next_try() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    let mut script = Script::with(vec![(Some(13), "COMMAND_FAILED: busy")]);
    assert!(apply_with_script(&temp, Change::Close { port: 7443 }, &mut script).is_err());
    assert_eq!(written(&temp).as_deref(), Some("7443"));
}

#[test]
fn a_failure_keeps_what_firewalld_said() {
    let temp = tempfile::TempDir::new().unwrap();
    let said = "x".repeat(MESSAGE_LIMIT + 100);
    let mut script = Script::with(vec![(Some(0), "public"), (Some(13), &said)]);
    let error = apply_with_script(&temp, Change::Open { port: 7443 }, &mut script).unwrap_err();
    let Error::Failed { message, .. } = error else {
        panic!("expected a failure, got {error}");
    };
    assert_eq!(message.chars().count(), MESSAGE_LIMIT);
    assert!(said.starts_with(&message));
}

#[test]
fn a_silent_failure_names_its_exit() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut script = Script::with(vec![(Some(0), "public"), (Some(13), "  \n")]);
    let error = apply_with_script(&temp, Change::Open { port: 7443 }, &mut script).unwrap_err();
    let Error::Failed { message, .. } = error else {
        panic!("expected a failure, got {error}");
    };
    assert_eq!(message, "exited with code 13");
}

#[test]
fn a_stopped_run_names_no_exit() {
    let run = Run {
        code: None,
        text: String::new(),
    };
    assert_eq!(message(&run), "was stopped");
}
