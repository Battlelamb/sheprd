//! A real ACME order, opt-in: Pebble, Let's Encrypt's test CA, issues the
//! share's wildcard after checking DNS-01 against the relay's own DNS,
//! the value set through this daemon's listener. Run with
//!
//! ```sh
//! SHEPRD_TEST_PEBBLE=/abs/pebble SHEPRD_TEST_PEBBLE_CERTS=/abs/certs \
//!   cargo test -p sheprd-remote-control --lib web_share::tests::pebble -- --ignored
//! ```
//!
//! where the certificates directory holds Pebble's `test/certs`
//! (`pebble.minica.pem`, `localhost/cert.pem`, `localhost/key.pem`).

use super::{ZONE, web_relay};
use crate::relay::{Relays, tests::served};
use crate::web::tests::state;
use crate::web_share::{Directory, WebShare};
use rustls::pki_types::pem::PemObject;
use sheprd_relay::{
    Endpoint,
    web_share::{HostLabel, Zone},
};
use std::{
    path::PathBuf,
    process::{Child, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::watch,
};

/// Pebble, killed and waited for when the test ends, whatever happens.
struct Pebble(Child);

impl Drop for Pebble {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A free loopback port, closed again for Pebble to take.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Only Pebble needs a DNS server. Ask the OS for a TCP port first so
/// Windows skips excluded TCP ranges, then keep it bound while trying UDP.
async fn dns_sockets() -> (UdpSocket, TcpListener) {
    let mut refused = None;
    for _ in 0..50 {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        match UdpSocket::bind(tcp.local_addr().unwrap()).await {
            Ok(udp) => return (udp, tcp),
            Err(error) => refused = Some(error),
        }
    }
    panic!("no port free for both TCP and UDP: {refused:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Pebble: SHEPRD_TEST_PEBBLE and SHEPRD_TEST_PEBBLE_CERTS"]
async fn pebble_issues_the_wildcard_through_the_relays_dns() {
    let binary = PathBuf::from(std::env::var_os("SHEPRD_TEST_PEBBLE").expect("SHEPRD_TEST_PEBBLE"));
    let certs = PathBuf::from(
        std::env::var_os("SHEPRD_TEST_PEBBLE_CERTS").expect("SHEPRD_TEST_PEBBLE_CERTS"),
    );
    assert!(
        binary.is_absolute() && certs.is_absolute(),
        "absolute paths only"
    );
    let (http, web_port, hub) = web_relay().await;
    let authority = Arc::new(sheprd_relay::web_share::dns::Authority {
        hub,
        zone: Zone::parse(ZONE).unwrap(),
        addresses: vec!["127.0.0.1".parse().unwrap()],
    });
    let (dns, dns_tcp) = dns_sockets().await;
    let dns_address = dns.local_addr().unwrap();
    tokio::spawn(sheprd_relay::web_share::dns::serve_udp(
        dns,
        Arc::clone(&authority),
    ));
    tokio::spawn(sheprd_relay::web_share::dns::serve_tcp(dns_tcp, authority));

    let dir = tempfile::tempdir().unwrap();
    let (port, management) = (free_port(), free_port());
    let config = serde_json::json!({
        "pebble": {
            "listenAddress": format!("127.0.0.1:{port}"),
            "managementListenAddress": format!("127.0.0.1:{management}"),
            "certificate": certs.join("localhost/cert.pem"),
            "privateKey": certs.join("localhost/key.pem"),
            "httpPort": free_port(),
            "tlsPort": free_port(),
            "ocspResponderURL": "",
            "externalAccountBindingRequired": false,
            "retryAfter": { "authz": 1, "order": 1 },
            "keyAlgorithm": "ecdsa",
            "profiles": { "default": { "description": "test", "validityPeriod": 7776000 } }
        }
    });
    let config_path = dir.path().join("pebble.json");
    std::fs::write(&config_path, config.to_string()).unwrap();
    let _pebble = Pebble(
        sheprd_client::new_command(&binary)
            .arg("-config")
            .arg(&config_path)
            .arg("-dnsserver")
            .arg(dns_address.to_string())
            .env_clear()
            .env("PEBBLE_VA_NOSLEEP", "1")
            .env("PEBBLE_WFE_NONCEREJECT", "0")
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(dir.path().join("pebble.log")).unwrap())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let state_dir = dir.path().join("daemon");
    let endpoint = Endpoint::parse(&format!("http://{http}")).unwrap();
    let relays = Relays::load(&state_dir, vec![endpoint.into()]).unwrap();
    let host = HostLabel::of(&relays.route());
    let directory = Directory {
        url: format!("https://localhost:{port}/dir"),
        root: Some(certs.join("pebble.minica.pem")),
    };
    let directory_url = directory.url.clone();
    let web = Arc::new(WebShare::load(&state_dir, directory).unwrap());
    let relays = Arc::new(relays.with_web_share(Some(Arc::clone(&web))));
    let (_stop, stopped) = watch::channel(false);
    relays.start(served(&state_dir, &state(&state_dir)).0, stopped);

    let started = std::time::Instant::now();
    let url = loop {
        if let crate::control::WebShareState::Ready { url, .. } = web.status() {
            break url;
        }
        if started.elapsed() > Duration::from_secs(90) {
            let log = std::fs::read_to_string(dir.path().join("pebble.log")).unwrap_or_default();
            panic!("never ready: {:?}\n{log}", web.status());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let zone = Zone::parse(ZONE).unwrap();
    assert_eq!(url, format!("https://{}/", web.name(&zone, &host)));
    // Kept, so a restart serves it without asking again.
    let kept = super::Store::new(&state_dir)
        .certificate(&directory_url)
        .unwrap();
    assert_eq!(kept.names, vec![zone.wildcard(&host)]);

    // A browser that trusts only Pebble's root, as one trusts Let's
    // Encrypt's, loads the web app through the relay.
    let minica = std::fs::read(certs.join("pebble.minica.pem")).unwrap();
    let minica = rustls::pki_types::CertificateDer::from_pem_slice(&minica).unwrap();
    let mut management = super::browse_at(("127.0.0.1", management), "localhost", minica).await;
    let root = super::get(&mut management, "localhost", "/roots/0").await;
    let pem = root.split("\r\n\r\n").nth(1).unwrap();
    let root = rustls::pki_types::CertificateDer::from_pem_slice(pem.as_bytes()).unwrap();
    let name = web.name(&zone, &host);
    let mut browser = super::browse(web_port, &name, root).await;
    let page = super::get(&mut browser, &name, "/").await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
}
