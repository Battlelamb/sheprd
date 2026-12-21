//! What the plan decides for a config: which change it asks approval for,
//! and when it asks for nothing. The record is read, never written.

use super::*;

#[test]
fn a_firewalld_that_is_not_running_plans_nothing() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut script = Script::stopped();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &[], &mut script).unwrap(),
        Plan::NotApplicable
    );
    // The state check asks systemd, so the plan runs no `firewall-cmd` at
    // all: nothing for polkit to authorize, and no password dialog before
    // Sheprd has said anything.
    assert_eq!(script.calls, Vec::<Vec<String>>::new());
    assert_eq!(written(&temp), None);
}

#[test]
fn turning_on_with_no_record_plans_an_open() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &[], &mut script).unwrap(),
        Plan::Approval(Change::Open { port: 7443 })
    );
}

/// A record matches only while it names the same interfaces the settings'
/// traffic now arrives on: its zones proved where the rule stood when it
/// went up, and the arrival interfaces are what still proves they serve the
/// settings.
#[test]
fn a_matching_record_needs_no_change() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "v2:7443:eth0::all").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &["eth0".to_owned()], &mut script).unwrap(),
        Plan::Unchanged
    );
}

/// The record's port and bind still match, but the settings' traffic now
/// arrives on another interface — a laptop that moved from Wi-Fi to
/// Ethernet: the rule stands where the old traffic arrived, and phones on
/// the new network stay blocked unless the plan raises the rule again. The
/// arrival interfaces are checked before the record's zones are trusted.
#[test]
fn a_record_whose_interfaces_moved_plans_a_rezone() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "v2:7443:eth0::all").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &["eth1".to_owned()], &mut script).unwrap(),
        Plan::Approval(Change::Rezone { port: 7443 })
    );
}

/// The interfaces are the same ones the record names, whatever order each
/// lists them in: the traffic arrives where the rule was raised for it, and
/// nothing changes.
#[test]
fn a_record_matching_whatever_order_it_lists_its_interfaces() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "v2:7443:wlan0,eth0::all").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(
            &temp,
            config(true, 7443),
            &["eth0".to_owned(), "wlan0".to_owned()],
            &mut script
        )
        .unwrap(),
        Plan::Unchanged
    );
}

#[test]
fn a_moved_port_plans_a_move() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 8443), &[], &mut script).unwrap(),
        Plan::Approval(Change::Move {
            from: 7443,
            to: 8443
        })
    );
}

#[test]
fn turning_off_with_a_record_plans_a_close() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(false, 7443), &[], &mut script).unwrap(),
        Plan::Approval(Change::Close { port: 7443 })
    );
}

#[test]
fn turning_off_with_no_record_needs_no_change() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(false, 7443), &[], &mut script).unwrap(),
        Plan::Unchanged
    );
}

#[test]
fn a_record_that_names_no_port_is_ignored() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "nonsense").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &[], &mut script).unwrap(),
        Plan::Approval(Change::Open { port: 7443 })
    );
}

/// A record an older Sheprd wrote names zones but no interfaces: which
/// interfaces its rule serves cannot be told from it, so the plan raises
/// the rule again rather than trust zones the settings' traffic may no
/// longer arrive on.
#[test]
fn a_record_that_cannot_name_its_interfaces_plans_a_rezone() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work,tailscale:all").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &["eth0".to_owned()], &mut script).unwrap(),
        Plan::Approval(Change::Rezone { port: 7443 })
    );
}

/// A record an older Sheprd wrote names no bind: which interface its rule
/// serves cannot be told from it, so the plan raises the rule again rather
/// than guess it already stands where the settings' traffic arrives.
#[test]
fn a_record_naming_no_bind_plans_a_rezone() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:work").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &[], &mut script).unwrap(),
        Plan::Approval(Change::Rezone { port: 7443 })
    );
}

/// A change of the listening interface under a port that stands plans the
/// raise that follows the new traffic: the record names the bind the rule
/// was raised for, and the settings name another.
#[test]
fn a_changed_bind_plans_a_rezone() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(record(&temp), "7443:home:192.0.2.7").unwrap();
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &[], &mut script).unwrap(),
        Plan::Approval(Change::Rezone { port: 7443 })
    );
}

/// A record names the bind last, as an address carries colons of its own:
/// the bind is read back whole, so a record for one address matches that
/// address's settings and nothing else.
#[test]
fn a_record_reading_an_address_bind_back() {
    let temp = tempfile::TempDir::new().unwrap();
    let bound = Bind::Address("2001:db8::1".parse().unwrap());
    fs::write(record(&temp), "v2:7443:eth0:home:2001:db8::1").unwrap();
    let matching = RemoteConfig {
        bind: bound,
        ..config(true, 7443)
    };
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, matching, &["eth0".to_owned()], &mut script).unwrap(),
        Plan::Unchanged
    );
    // The settings on every interface are another bind: the rule is raised
    // again rather than left in the zone of an address it no longer serves.
    let mut script = Script::ok();
    assert_eq!(
        plan_with_script(&temp, config(true, 7443), &["eth0".to_owned()], &mut script).unwrap(),
        Plan::Approval(Change::Rezone { port: 7443 })
    );
}
