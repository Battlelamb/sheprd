//! What the apply does against firewalld: the order rules go up and down,
//! and what the record ends up saying afterwards. What a failure leaves
//! behind lives in [`failures`], and the zones a rule lands in are
//! [`interfaces`].

use super::*;
// The zone tests bind to loopback, which every computer running these tests
// has; the interface's own name is no part of what they assert.
use std::net::{IpAddr, Ipv4Addr};

#[test]
fn an_open_opens_both_configurations_and_records() {
    let temp = tempfile::TempDir::new().unwrap();
    // No interface to ask about: the rule goes into firewalld's default
    // zone, which the record names by the zone firewalld answers with.
    let mut script = Script::with(vec![(Some(0), "public")]);
    apply_with_script(&temp, Change::Open { port: 7443 }, &mut script).unwrap();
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
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("v2:7443::public:all"));
}

#[test]
fn a_rule_already_there_counts_as_opened() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut script = Script::with(vec![
        (Some(0), "public"),
        (Some(ALREADY_ENABLED), "ALREADY_ENABLED"),
    ]);
    apply_with_script(&temp, Change::Open { port: 7443 }, &mut script).unwrap();
    assert_eq!(written(&temp).as_deref(), Some("v2:7443::public:all"));
}

#[test]
fn a_move_closes_the_old_before_opening_the_new() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    let mut script = Script::with(vec![(Some(0), "public")]);
    apply_with_script(
        &temp,
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap();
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
        ]
    );
    assert_eq!(written(&temp).as_deref(), Some("v2:8443::public:all"));
}

#[test]
fn a_close_removes_both_and_forgets_the_record() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    let mut script = Script::ok();
    apply_with_script(&temp, Change::Close { port: 7443 }, &mut script).unwrap();
    assert_eq!(
        script.calls,
        vec![
            vec![
                "--permanent".to_owned(),
                "--remove-port=7443/tcp".to_owned()
            ],
            vec!["--remove-port=7443/tcp".to_owned()],
        ]
    );
    assert_eq!(written(&temp), None);
}

#[test]
fn a_rule_already_gone_counts_as_closed() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    let mut script = Script::with(vec![(Some(NOT_ENABLED), "NOT_ENABLED")]);
    apply_with_script(&temp, Change::Close { port: 7443 }, &mut script).unwrap();
    assert_eq!(written(&temp), None);
}

/// A close takes the rule out of the zone it stands in, which the record
/// names: the zone the settings would ask for now need not be the one the
/// rule was raised in, and removing it from the wrong zone leaves it open.
#[test]
fn a_close_takes_the_rule_down_in_the_zone_it_stands_in() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work").unwrap();
    let mut script = Script::ok();
    apply_with_script(&temp, Change::Close { port: 7443 }, &mut script).unwrap();
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=work"))
            .count(),
        2,
        "both halves came out of the zone the record named: {:?}",
        script.calls
    );
    assert_eq!(written(&temp), None);
}

/// A close takes the rule down in every zone it stands in, which the record
/// names: the rule was raised in each of them, and leaving it in any one
/// leaves the port open for a turn-off to have closed.
#[test]
fn a_close_takes_the_rule_down_in_every_zone_it_stands_in() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:home,tailscale").unwrap();
    let mut script = Script::ok();
    apply_with_script(&temp, Change::Close { port: 7443 }, &mut script).unwrap();
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=home"))
            .count(),
        2,
        "the rule came out of the home zone: {:?}",
        script.calls
    );
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=tailscale"))
            .count(),
        2,
        "the rule came out of the tailscale zone: {:?}",
        script.calls
    );
    assert_eq!(written(&temp), None);
}

/// A move takes the old rule out of the zone the record names while the new
/// one goes into the zone asked for now: a bind that moved with the port
/// would otherwise leave the old rule open where it was raised, and no later
/// change would ever take it down.
#[test]
fn a_move_takes_the_old_rule_out_of_the_zone_it_stands_in() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work").unwrap();
    let mut script = Script::with(vec![(Some(0), "home")]);
    apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Move {
            from: 7443,
            to: 8443,
        },
        &mut script,
    )
    .unwrap();
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=home"))
            .count(),
        2,
        "the new rule went into the zone asked for: {:?}",
        script.calls
    );
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=work"))
            .count(),
        2,
        "the old rule came out of the zone it stood in: {:?}",
        script.calls
    );
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:8443:{}:home:127.0.0.1", loopback_interfaces()).as_str())
    );
}

/// A rezone takes the rule out of the zone the record names — not the zone
/// the settings would ask for now, which is the one the rule moves to — and
/// records the new zone beside the new bind.
#[test]
fn a_rezone_takes_the_rule_out_of_the_zone_it_stands_in() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work:192.0.2.7").unwrap();
    let mut script = Script::with(vec![(Some(0), "home")]);
    apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Rezone { port: 7443 },
        &mut script,
    )
    .unwrap();
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=work"))
            .count(),
        2,
        "the old rule came out of the zone it stood in: {:?}",
        script.calls
    );
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=home"))
            .count(),
        2,
        "the rule went into the zone the new traffic arrives in: {:?}",
        script.calls
    );
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:7443:{}:home:127.0.0.1", loopback_interfaces()).as_str())
    );
}

/// A rezone raises the rule in the new zones before it takes it down in the
/// old ones, so the port never goes down mid-change: the rule the phones
/// are using stands while the new one goes up, and only then do the old
/// zones come down.
#[test]
fn a_rezone_raises_before_it_closes_the_old_zones() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work:192.0.2.7").unwrap();
    let mut script = Script::with(vec![(Some(0), "home")]);
    apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Rezone { port: 7443 },
        &mut script,
    )
    .unwrap();
    let raised = script
        .calls
        .iter()
        .position(|call| call.iter().any(|arg| arg.contains("--add-port=")))
        .unwrap();
    let closed = script
        .calls
        .iter()
        .position(|call| call.iter().any(|arg| arg.contains("--remove-port=")))
        .unwrap();
    assert!(
        raised < closed,
        "the rule went up before it came down: {:?}",
        script.calls
    );
}

/// A rezone whose new zones include the ones the record names leaves the
/// rule standing where it already was: the zones in both sets keep it, and
/// taking one of them down would remove the rule the rezone just raised.
#[test]
fn a_rezone_leaves_a_zone_both_sets_name_standing() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:home:192.0.2.7").unwrap();
    let mut script = Script::with(vec![(Some(0), "home")]);
    apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Rezone { port: 7443 },
        &mut script,
    )
    .unwrap();
    assert!(
        !script
            .calls
            .iter()
            .any(|call| call.iter().any(|arg| arg.starts_with("--remove-port="))),
        "no rule was taken down: {:?}",
        script.calls
    );
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:7443:{}:home:127.0.0.1", loopback_interfaces()).as_str())
    );
}

/// A rezone does not take the default zone's rule down when the new zones
/// name that same zone: a bare record's rule stands in firewalld's default
/// zone, and a named zone naming that zone is that one rule — closing the
/// unnamed entry would remove the rule the rezone just raised there, under
/// a record that then says the rule stands while phones are blocked.
#[test]
fn a_rezone_keeps_a_default_zone_rule_the_new_zones_name() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    // The interface's zone is "home", and firewalld's default zone is
    // "home" too: the bare record's rule already stands in "home".
    let mut script = Script::with(vec![(Some(0), "home"), (Some(0), "home")]);
    apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Rezone { port: 7443 },
        &mut script,
    )
    .unwrap();
    assert!(
        !script
            .calls
            .iter()
            .any(|call| call.iter().any(|arg| arg.starts_with("--remove-port="))),
        "the rule that already stood was taken down: {:?}",
        script.calls
    );
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:7443:{}:home:127.0.0.1", loopback_interfaces()).as_str())
    );
}

#[test]
fn a_record_outlives_the_state_directory() {
    let temp = tempfile::TempDir::new().unwrap();
    let nested = temp.path().join("deep");
    let mut script = Script::with(vec![(Some(0), "public")]);
    apply_with(
        &nested,
        Change::Open { port: 7443 },
        &[],
        Bind::All,
        |args| script.run(args),
    )
    .unwrap();
    // The record's directory is created when it does not exist yet.
    assert_eq!(
        fs::read_to_string(nested.join(RECORD)).unwrap(),
        "v2:7443::public:all"
    );
}

/// A record an older Sheprd wrote with an address bind reads as the older
/// form it is: the marker tells the forms apart, so the address's halves
/// never stand in for fields they were not written as — a close that read
/// the address's halves as fields would take the rule down in a zone the
/// address never named, and leave the real opening standing.
#[test]
fn an_older_record_with_an_address_bind_closes_the_zone_it_names() {
    let temp = tempfile::TempDir::new().unwrap();
    // An older record: the port, the zone "work", and the whole address
    // bind — read as the older form, not as fields an address's colons
    // happen to split into.
    fs::write(record(&temp), "7443:work:2001:db8::1").unwrap();
    let mut script = Script::ok();
    apply_with_script(&temp, Change::Close { port: 7443 }, &mut script).unwrap();
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=work"))
            .count(),
        2,
        "the rule came out of the zone the record names: {:?}",
        script.calls
    );
    assert!(
        !script
            .calls
            .iter()
            .any(|call| call.iter().any(|arg| arg == "--zone=2001")),
        "no half of the address stood in for a zone: {:?}",
        script.calls
    );
    assert_eq!(written(&temp), None);
}
