//! Which interfaces a rule goes in, by the bind the settings listen on:
//! the loopback and the bridges joining only the computer's own machines
//! are out, and a bridge with real hardware behind it is in.

use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A bind on every interface is traced to every interface outside traffic
/// can arrive on: loopback is out — firewalld does not filter it, and
/// remote control serves the loopback without a rule — and so is a bridge
/// joining only the computer's own containers and VMs together, since that
/// joins the computer's own machines rather than reaching a phone. A bridge
/// with a physical port behind it connects to the outside network and keeps
/// the rule — the unit test on a laid-out sysfs decides that from the
/// hardware, whatever a bridge is named. Every interface named still has
/// an address.
#[test]
fn an_all_bind_traces_to_the_interfaces_outside_traffic_arrives_on() {
    let interfaces = arrival_interfaces(Bind::All);
    assert!(
        !interfaces.contains(&"lo".to_owned()),
        "loopback is no arrival interface: {interfaces:?}"
    );
    let holding = if_addrs::get_if_addrs().unwrap_or_default();
    assert!(
        interfaces
            .iter()
            .all(|name| holding.iter().any(|interface| &interface.name == name)),
        "every named interface has an address: {interfaces:?}"
    );
}

/// The loopback is no arrival interface: firewalld does not filter it, and
/// remote control serves the loopback without a rule. An interface the
/// kernel says nothing about is left in rather than excluded on a guess —
/// a rule for it can only help.
#[test]
fn the_loopback_is_no_arrival_interface() {
    assert!(!arrives_from_outside("lo"));
    assert!(arrives_from_outside("no-such-interface-xyz"));
}

/// A bridge with real hardware behind it connects to the outside network
/// and keeps the rule; one whose ports are all virtual — a container's
/// veth, a VM's tap — joins the computer's own machines together and does
/// not. The ports are read from sysfs, which the test lays out by hand.
#[test]
fn a_bridge_takes_the_rule_only_when_hardware_sits_behind_it() {
    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path();
    // br0: a bridge with a physical port and a veth beside it.
    fs::create_dir_all(root.join("br0/bridge")).unwrap();
    fs::create_dir_all(root.join("br0/brif/eth0")).unwrap();
    fs::write(root.join("br0/brif/eth0/device"), "").unwrap();
    fs::create_dir_all(root.join("br0/brif/veth7")).unwrap();
    // docker0: a bridge whose ports are all virtual.
    fs::create_dir_all(root.join("docker0/bridge")).unwrap();
    fs::create_dir_all(root.join("docker0/brif/veth3")).unwrap();
    // virbr0: a bridge with no ports at all.
    fs::create_dir_all(root.join("virbr0/bridge")).unwrap();
    fs::create_dir_all(root.join("virbr0/brif")).unwrap();

    assert!(bridge_reaches_outside(&root.join("br0")));
    assert!(!bridge_reaches_outside(&root.join("docker0")));
    assert!(!bridge_reaches_outside(&root.join("virbr0")));
}

/// A bind on an unspecified address — `0.0.0.0` or `::` — listens on every
/// interface, as `all` does: the rule goes in every zone outside traffic
/// arrives in, not only in firewalld's default one.
#[test]
fn a_wildcard_bind_is_served_by_every_interface_all_is() {
    for bind in [
        Bind::Address(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        Bind::Address(IpAddr::V6(Ipv6Addr::UNSPECIFIED)),
    ] {
        assert_eq!(
            arrival_interfaces(bind),
            arrival_interfaces(Bind::All),
            "{bind:?} is served by every outside interface"
        );
    }
}

/// A daemon bound to one address raises its rule in the zone firewalld gives
/// the interface holding that address, rather than in firewalld's default
/// zone, and records the zone so a later close finds the rule where it
/// stands.
#[test]
fn a_bound_address_raises_its_rule_in_the_zone_of_its_interface() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut script = Script::with(vec![(Some(0), "home")]);
    apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Open { port: 7443 },
        &mut script,
    )
    .unwrap();
    assert!(
        script.calls.iter().any(|call| call
            .iter()
            .any(|arg| arg.starts_with("--get-zone-of-interface="))),
        "the zone of the interface holding the address was asked: {:?}",
        script.calls
    );
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=home"))
            .count(),
        2,
        "both halves of the rule went into the zone firewalld named: {:?}",
        script.calls
    );
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:7443:{}:home:127.0.0.1", loopback_interfaces()).as_str())
    );
}

/// An interface firewalld binds to no zone leaves the rule in firewalld's
/// default zone rather than missing: a zone firewalld will not say is no
/// reason to raise no rule. The record names that default zone with the
/// name firewalld answers, so a later change takes the rule down in the
/// zone it actually stands in, even after firewalld's default has moved on.
#[test]
fn an_interface_firewalld_binds_to_no_zone_falls_back_to_the_default() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut script = Script::with(vec![(Some(0), NO_ZONE), (Some(0), "public")]);
    apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Open { port: 7443 },
        &mut script,
    )
    .unwrap();
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=public"))
            .count(),
        2,
        "both halves went into firewalld's default zone: {:?}",
        script.calls
    );
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:7443:{}:public:127.0.0.1", loopback_interfaces()).as_str())
    );
}

/// A zone query that fails leaves the rule in firewalld's default zone as
/// well, named by the answer firewalld gives for it: the change goes ahead
/// as it would have, rather than not at all.
#[test]
fn a_zone_that_cannot_be_asked_for_falls_back_to_the_default() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut script = Script::with(vec![(Some(1), "not allowed"), (Some(0), "public")]);
    apply_with_bind(
        &temp,
        Bind::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Change::Open { port: 7443 },
        &mut script,
    )
    .unwrap();
    assert_eq!(
        written(&temp).as_deref(),
        Some(format!("v2:7443:{}:public:127.0.0.1", loopback_interfaces()).as_str())
    );
}

/// A daemon listening on every interface raises its rule in every zone its
/// interfaces are in, not in one zone alone: traffic from outside arrives on
/// whichever interface a phone's network reaches, and firewalld may give
/// each of them a zone of its own. Two interfaces firewalld puts in one zone
/// take one rule between them.
#[test]
fn a_daemon_on_every_interface_raises_its_rule_in_every_zone() {
    let temp = tempfile::TempDir::new().unwrap();
    // eth0 and wlan0 are in "home", tailscale0 in "tailscale": three
    // interfaces, two zones, two rules.
    let mut script = Script::with(vec![
        (Some(0), "home"),
        (Some(0), "tailscale"),
        (Some(0), "home"),
    ]);
    apply_with(
        temp.path(),
        Change::Open { port: 7443 },
        &[
            "eth0".to_owned(),
            "tailscale0".to_owned(),
            "wlan0".to_owned(),
        ],
        Bind::All,
        |args| script.run(args),
    )
    .unwrap();
    assert!(
        script.calls.iter().any(|call| call
            .iter()
            .any(|arg| arg.starts_with("--get-zone-of-interface="))),
        "the interfaces' zones were asked: {:?}",
        script.calls
    );
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=home"))
            .count(),
        2,
        "the rule went into the home zone once, not twice: {:?}",
        script.calls
    );
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=tailscale"))
            .count(),
        2,
        "the rule went into the tailscale zone as well: {:?}",
        script.calls
    );
    assert_eq!(
        written(&temp).as_deref(),
        Some("v2:7443:eth0,tailscale0,wlan0:home,tailscale:all")
    );
}

/// An interface whose zone firewalld will not name takes the rule in
/// firewalld's default zone as well, so traffic arriving on it finds a rule
/// either way: the interfaces that answer raise their zones, and the one
/// that does not falls back beside them — in the default zone under the
/// name firewalld answers with, so the record names every zone the rule
/// stands in.
#[test]
fn an_interface_whose_zone_cannot_be_asked_falls_back_beside_the_rest() {
    let temp = tempfile::TempDir::new().unwrap();
    // eth0 answers "home"; docker0's zone query fails, and firewalld's
    // default zone is "public".
    let mut script = Script::with(vec![
        (Some(0), "home"),
        (Some(1), "not allowed"),
        (Some(0), "public"),
    ]);
    apply_with(
        temp.path(),
        Change::Open { port: 7443 },
        &["eth0".to_owned(), "docker0".to_owned()],
        Bind::All,
        |args| script.run(args),
    )
    .unwrap();
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=home"))
            .count(),
        2,
        "the rule went into the zone eth0's answer named: {:?}",
        script.calls
    );
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=public"))
            .count(),
        2,
        "docker0's rule went up in the default zone beside it: {:?}",
        script.calls
    );
    assert_eq!(
        written(&temp).as_deref(),
        Some("v2:7443:eth0,docker0:home,public:all")
    );
}

/// A rule raised in firewalld's default zone is recorded under that zone's
/// name, so a later change takes it down where it stands even after
/// firewalld's default has moved on: a record left unnamed would omit
/// `--zone` again, remove the rule from the new default instead, and leave
/// the real opening standing with nothing left to close it.
#[test]
fn a_default_zone_rule_is_recorded_under_its_name() {
    let temp = tempfile::TempDir::new().unwrap();
    // The open goes into the default zone, "public", and records it by name.
    let mut script = Script::with(vec![(Some(0), "public")]);
    apply_with_script(&temp, Change::Open { port: 7443 }, &mut script).unwrap();
    assert_eq!(written(&temp).as_deref(), Some("v2:7443::public:all"));
    // firewalld's default has since moved to "home". A rezone raises in
    // "home" — the zone the traffic now arrives in — and takes "public"
    // back down, the zone the record names the rule standing in.
    let mut script = Script::with(vec![
        (Some(0), "home"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(0), "success"),
        (Some(0), "success"),
    ]);
    apply_with_script(&temp, Change::Rezone { port: 7443 }, &mut script).unwrap();
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--zone=public"))
            .count(),
        2,
        "the rule came out of the zone it was raised in: {:?}",
        script.calls
    );
    assert_eq!(written(&temp).as_deref(), Some("v2:7443::home:all"));
}
