use super::*;
use std::net::{Ipv4Addr, Ipv6Addr};

fn home() -> Vec<(IpAddr, IpAddr)> {
    vec![
        (
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
            IpAddr::V4(Ipv4Addr::new(255, 255, 255, 0)),
        ),
        (
            "fd12:3456:789a:1::10".parse().unwrap(),
            "ffff:ffff:ffff:ffff::".parse().unwrap(),
        ),
    ]
}

fn texts(addresses: &[&str]) -> Vec<String> {
    addresses.iter().map(|text| (*text).to_owned()).collect()
}

#[test]
fn only_addresses_on_this_computers_networks_are_tried() {
    let direct = texts(&[
        "10.0.0.5:4443",
        "192.168.1.20:4443",
        "[fd12:3456:789a:1::20]:4443",
        "[fd12:3456:789a:2::20]:4443",
    ]);
    assert_eq!(
        reachable(&direct, &home()),
        vec![
            "192.168.1.20:4443".parse::<SocketAddr>().unwrap(),
            "[fd12:3456:789a:1::20]:4443".parse().unwrap(),
        ]
    );
}

#[test]
fn names_own_addresses_repeats_and_port_zero_are_never_tried() {
    let direct = texts(&[
        "studio.local:4443",
        "192.168.1.10:4443",
        "192.168.1.20:0",
        "192.168.1.20:4443",
        "192.168.1.20:4443",
        "not an address",
    ]);
    assert_eq!(
        reachable(&direct, &home()),
        vec!["192.168.1.20:4443".parse::<SocketAddr>().unwrap()]
    );
}

#[test]
fn away_from_home_nothing_is_tried() {
    let cafe = vec![(
        IpAddr::V4(Ipv4Addr::new(172, 20, 4, 9)),
        IpAddr::V4(Ipv4Addr::new(255, 255, 252, 0)),
    )];
    assert!(reachable(&texts(&["192.168.1.20:4443"]), &cafe).is_empty());
    assert!(reachable(&texts(&["192.168.1.20:4443"]), &[]).is_empty());
}

#[test]
fn a_computer_publishes_its_private_addresses_with_its_https_port() {
    let interfaces = vec![
        ("lo0".to_owned(), IpAddr::V4(Ipv4Addr::LOCALHOST)),
        ("en0".to_owned(), IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))),
        ("en0".to_owned(), "fe80::1".parse().unwrap()),
        ("en0".to_owned(), "fd12:3456:789a:1::20".parse().unwrap()),
        ("en1".to_owned(), IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7))),
        (
            "utun4".to_owned(),
            IpAddr::V4(Ipv4Addr::new(100, 101, 102, 103)),
        ),
        ("utun4".to_owned(), "fd7a:115c:a1e0::1".parse().unwrap()),
        (
            "bridge100".to_owned(),
            IpAddr::V4(Ipv4Addr::new(192, 168, 64, 1)),
        ),
        (
            "docker0".to_owned(),
            IpAddr::V4(Ipv4Addr::new(172, 17, 0, 1)),
        ),
        ("en0".to_owned(), IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))),
        ("lo0".to_owned(), IpAddr::V6(Ipv6Addr::LOCALHOST)),
    ];
    assert_eq!(
        published(&interfaces, 4443),
        texts(&["192.168.1.20:4443", "[fd12:3456:789a:1::20]:4443"])
    );
}

#[test]
fn a_computer_publishes_no_more_addresses_than_its_record_holds() {
    let interfaces: Vec<(String, IpAddr)> = (1..=12)
        .map(|last| ("en0".to_owned(), IpAddr::V4(Ipv4Addr::new(10, 0, 0, last))))
        .collect();
    let addresses = published(&interfaces, 4443);
    assert_eq!(addresses.len(), MAX_ADDRESSES);
    assert_eq!(addresses[0], "10.0.0.1:4443");
}

#[test]
fn the_marker_never_looks_like_tls() {
    assert_ne!(MARKER[0], 0x16);
}
