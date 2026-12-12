//! The web share: what it keeps, the certificates it takes, and a browser
//! reaching the web app through a real relay on loopback, its TLS ended
//! here. The CA is left out: the share's store is given a wildcard from a
//! local authority, as it would hold one from Let's Encrypt.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{TlsCertificate, WebShare, store::Store, store::valid_label};
use crate::control::WebShareState;
use crate::relay::{Relays, tests::served};
use crate::web::tests::state;
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::{CertificateDer, ServerName};
use sheprd_relay::{
    Endpoint, Options as RelayOptions,
    web_share::{HostLabel, Zone, edge},
};
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
};

const ZONE: &str = "fra1.sheprd-relay.dev";

/// A CA these tests never reach: their certificates are already kept.
fn unreachable_ca() -> super::Directory {
    super::Directory {
        url: "https://ca.invalid/directory".into(),
        root: None,
    }
}

/// A local CA's certificate (DER), and a chain and key (PEM) it issued for
/// `names`, valid from `from` for `days`.
fn issued(
    names: &[String],
    from: SystemTime,
    days: u64,
) -> (CertificateDer<'static>, String, String) {
    let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca_key = KeyPair::generate().unwrap();
    let ca_certificate = ca.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca, ca_key);
    let mut leaf = CertificateParams::new(names.to_vec()).unwrap();
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    leaf.not_before = from.into();
    leaf.not_after = (from + Duration::from_secs(days * 24 * 3_600)).into();
    let key = KeyPair::generate().unwrap();
    let certificate = leaf.signed_by(&key, &issuer).unwrap();
    let chain = format!("{}{}", certificate.pem(), ca_certificate.pem());
    (
        CertificateDer::from(ca_certificate.der().to_vec()),
        chain,
        key.serialize_pem(),
    )
}

#[test]
fn the_share_label_is_random_once_then_kept_privately() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let label = store.label().unwrap();
    assert!(valid_label(&label), "{label}");
    assert_eq!(Store::new(dir.path()).label().unwrap(), label);
    let other = tempfile::tempdir().unwrap();
    assert_ne!(Store::new(other.path()).label().unwrap(), label);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("web-share/share.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_certificate_names_what_it_covers_and_when_to_renew() {
    let now = SystemTime::now();
    let names = vec!["*.abcdefghijklmnop.fra1.sheprd-relay.dev".to_owned()];
    let (_, chain, key) = issued(&names, now - Duration::from_secs(3_600), 90);
    let certificate = TlsCertificate::from_pem(&chain, &key).unwrap();
    assert!(certificate.covers(&names[0], now));
    assert!(!certificate.covers("*.other.fra1.sheprd-relay.dev", now));
    assert!(!certificate.covers(&names[0], now + Duration::from_secs(91 * 24 * 3_600)));
    // Renewed with a third of its life left: 60 days in.
    let renew = certificate.renew_at().duration_since(now).unwrap();
    assert!(renew > Duration::from_secs(59 * 24 * 3_600), "{renew:?}");
    assert!(renew < Duration::from_secs(61 * 24 * 3_600), "{renew:?}");
    assert!(TlsCertificate::from_pem("not pem", &key).is_err());
    assert!(TlsCertificate::from_pem(&chain, "not a key").is_err());
}

mod pebble;

/// A relay on loopback offering web shares under [`ZONE`], with its web
/// share port and the zone's DNS: its HTTP, web port, and DNS addresses.
async fn web_relay() -> (SocketAddr, SocketAddr, SocketAddr) {
    let (http, web, dns, _) = web_relay_with_limits(sheprd_relay::Limits::default()).await;
    (http, web, dns)
}

/// DNS answers UDP and TCP on one port, and a port free for UDP may be
/// taken, or reserved by Windows, for TCP: tries others until both are free.
async fn dns_sockets() -> (tokio::net::UdpSocket, TcpListener) {
    let mut refused = None;
    for _ in 0..50 {
        let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        match TcpListener::bind(udp.local_addr().unwrap()).await {
            Ok(tcp) => return (udp, tcp),
            Err(error) => refused = Some(error),
        }
    }
    panic!("no port free for both UDP and TCP: {refused:?}");
}

async fn web_relay_with_limits(
    limits: sheprd_relay::Limits,
) -> (
    SocketAddr,
    SocketAddr,
    SocketAddr,
    Arc<sheprd_relay::hub::Hub>,
) {
    let options = RelayOptions {
        limits,
        metrics: None,
        web_zone: Zone::parse(ZONE),
        ..RelayOptions::default()
    };
    let (endpoint, info) =
        sheprd_relay::bind_quic("127.0.0.1:0".parse().unwrap(), None, None).unwrap();
    let (router, hub) = sheprd_relay::app(&options, Some(info)).unwrap();
    tokio::spawn(sheprd_relay::quic::run(endpoint, Arc::clone(&hub)));
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = tcp.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            tcp,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let web = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web_address = web.local_addr().unwrap();
    let authority = Arc::new(sheprd_relay::web_share::dns::Authority {
        hub: Arc::clone(&hub),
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
    let edge = edge::Edge {
        hub: Arc::clone(&hub),
        zone: Zone::parse(ZONE).unwrap(),
        fallback: None,
    };
    tokio::spawn(edge::run(web, Arc::new(edge)));
    (http, web_address, dns_address, hub)
}

async fn ready(web: &WebShare) -> String {
    ready_within(web, Duration::from_secs(5)).await
}

async fn ready_within(web: &WebShare, limit: Duration) -> String {
    let started = std::time::Instant::now();
    while started.elapsed() < limit {
        if let WebShareState::Ready { url, .. } = web.status() {
            return url;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the web share never got ready: {:?}", web.status());
}

/// Opens TLS to the relay's web port for `name`, trusting `root`.
async fn browse(
    web_port: SocketAddr,
    name: &str,
    root: CertificateDer<'static>,
) -> tokio_rustls::client::TlsStream<TcpStream> {
    browse_at(web_port, name, root).await
}

/// Answers `GET path` with `Connection: close`, as text.
async fn get(
    tls: &mut tokio_rustls::client::TlsStream<TcpStream>,
    name: &str,
    path: &str,
) -> String {
    let request = format!("GET {path} HTTP/1.1\r\nHost: {name}\r\nConnection: close\r\n\r\n");
    tls.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), tls.read_to_end(&mut response)).await;
    String::from_utf8_lossy(&response).into_owned()
}

/// Opens TLS to `address` for `name`, trusting `root`.
async fn browse_at(
    address: impl tokio::net::ToSocketAddrs,
    name: &str,
    root: CertificateDer<'static>,
) -> tokio_rustls::client::TlsStream<TcpStream> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(root).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let tcp = TcpStream::connect(address).await.unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from(name.to_owned()).unwrap(), tcp)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_reaches_the_web_app_through_the_relay_with_tls_ended_here() {
    let (http, web_port, _) = web_relay().await;
    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::parse(&format!("http://{http}")).unwrap();
    let relays = Relays::load(dir.path(), vec![endpoint.into()]).unwrap();
    // The wildcard the CA would have given, kept where the share looks.
    let host = HostLabel::of(&relays.route());
    let zone = Zone::parse(ZONE).unwrap();
    let (root, chain, key) = issued(
        &[zone.wildcard(&host)],
        SystemTime::now() - Duration::from_secs(60),
        90,
    );
    let ca = unreachable_ca();
    Store::new(dir.path())
        .keep_certificate(&ca.url, &chain, &key)
        .unwrap();
    let web = Arc::new(WebShare::load(dir.path(), ca).unwrap());
    let relays = Arc::new(relays.with_web_share(Some(Arc::clone(&web))));
    let mut shared = state(dir.path());
    Arc::get_mut(&mut shared).unwrap().relay = Some(Arc::clone(&relays));
    let (_stop, stopped) = watch::channel(false);
    relays.start(served(dir.path(), &shared).0, stopped);

    let url = ready(&web).await;
    let name = web.name(&zone, &host);
    assert_eq!(url, format!("https://{name}/"));
    // The web app's API calls from the share's origin are its own while it
    // serves, but the origin is not one phones race, pair with, or keep.
    let origin = format!("https://{name}");
    assert!(shared.serves(&origin));
    assert!(!shared.origins().contains(&origin));

    let mut tls = browse(web_port, &name, root.clone()).await;
    let response = get(&mut tls, &name, "/").await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    // What only the network serves is not found through the share.
    for path in crate::web::NOT_ON_WEB_SHARE {
        let mut tls = browse(web_port, &name, root.clone()).await;
        let response = get(&mut tls, &name, path).await;
        assert!(response.starts_with("HTTP/1.1 404"), "{path}: {response}");
    }

    // Another name under the same wildcard reaches the relay's host, but
    // is closed here: only the share's own name is served.
    let mut other = browse(web_port, &zone.share_name("someoneelse", &host), root).await;
    let _ = other.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").await;
    let mut nothing = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), other.read_to_end(&mut nothing)).await;
    assert!(nothing.is_empty(), "{}", String::from_utf8_lossy(&nothing));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_without_a_zone_says_so_and_still_carries_phones() {
    let (http, _, _) = crate::relay::tests::relay().await;
    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::parse(&format!("http://{http}")).unwrap();
    let address = endpoint.to_string();
    let web = Arc::new(WebShare::load(dir.path(), unreachable_ca()).unwrap());
    let relays = Arc::new(
        Relays::load(dir.path(), vec![endpoint.into()])
            .unwrap()
            .with_web_share(Some(Arc::clone(&web))),
    );
    let (_stop, stopped) = watch::channel(false);
    relays.start(served(dir.path(), &state(dir.path())).0, stopped);
    crate::relay::tests::listening(&relays).await;
    assert_eq!(web.status(), WebShareState::NoZone { relay: address });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_relay_keeps_carrying_phones_when_web_shares_are_refused() {
    let (http, _, _, hub) = web_relay_with_limits(sheprd_relay::Limits {
        max_web_hosts: 1,
        ..sheprd_relay::Limits::default()
    })
    .await;
    // Occupy the relay's only web-host slot with another listener.
    let other_dir = tempfile::tempdir().unwrap();
    let other = Relays::load(other_dir.path(), Vec::new()).unwrap();
    let holder = hub
        .register(other.route(), "127.0.0.1".parse().unwrap())
        .unwrap();
    assert_eq!(holder.set_web(true), sheprd_relay::wire::Status::Ok);

    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::parse(&format!("http://{http}")).unwrap();
    let address = endpoint.to_string();
    let web = Arc::new(WebShare::load(dir.path(), unreachable_ca()).unwrap());
    let relays = Arc::new(
        Relays::load(dir.path(), vec![endpoint.into()])
            .unwrap()
            .with_web_share(Some(Arc::clone(&web))),
    );
    let (stop, stopped) = watch::channel(false);
    relays.start(served(dir.path(), &state(dir.path())).0, stopped);
    crate::relay::tests::listening(&relays).await;

    // Web-share refusal is reported on the web share without dropping the
    // paired-device listener.
    for _ in 0..200 {
        if matches!(web.status(), WebShareState::Failed { url: Some(_), .. }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        matches!(web.status(), WebShareState::Failed { url: Some(_), .. }),
        "expected Failed web-share state, got {:?}",
        web.status()
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        matches!(
            relays.status().get(&address).map(|entry| &entry.state),
            Some(crate::relay::Status::Listening { .. })
        ),
        "device listener must stay up when web_share is refused: {:?}",
        relays.status()
    );

    // Stopping the listener clears the failure back to Waiting.
    let _ = stop.send(true);
    waits_for(&web, &WebShareState::Waiting).await;
    drop(holder);
}

/// Shares `endpoints` as another computer would, replacing what it shared.
async fn share(relays: &Arc<Relays>, endpoints: Vec<String>) {
    let relays = Arc::clone(relays);
    tokio::task::spawn_blocking(move || {
        relays.share(crate::control::relays::Offer {
            source: "studio".into(),
            relays: endpoints,
            ..crate::control::relays::Offer::default()
        })
    })
    .await
    .unwrap()
    .unwrap();
}

async fn waits_for(web: &WebShare, wanted: &WebShareState) {
    for _ in 0..200 {
        if web.status() == *wanted {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("expected {wanted:?}, got {:?}", web.status());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_share_follows_the_first_relay_and_goes_down_with_it() {
    let (plain, _, _) = crate::relay::tests::relay().await;
    let (with_zone, _, _) = web_relay().await;
    let dir = tempfile::tempdir().unwrap();
    let relays = Relays::load(dir.path(), Vec::new()).unwrap();
    let host = HostLabel::of(&relays.route());
    let zone = Zone::parse(ZONE).unwrap();
    let (_, chain, key) = issued(
        &[zone.wildcard(&host)],
        SystemTime::now() - Duration::from_secs(60),
        90,
    );
    // Kept in one file per ACME directory, and read back whole.
    let ca = unreachable_ca();
    let store = Store::new(dir.path());
    store.keep_certificate(&ca.url, &chain, &key).unwrap();
    assert_eq!(
        store.certificate(&ca.url).unwrap().names,
        vec![zone.wildcard(&host)]
    );
    let web = Arc::new(WebShare::load(dir.path(), ca).unwrap());
    let relays = Arc::new(relays.with_web_share(Some(Arc::clone(&web))));
    let mut shared = state(dir.path());
    Arc::get_mut(&mut shared).unwrap().relay = Some(Arc::clone(&relays));
    let (_stop, stopped) = watch::channel(false);
    relays.start(served(dir.path(), &shared).0, stopped);

    // The first relay offers no web shares, so the share waits on it.
    let (plain, with_zone) = (format!("http://{plain}"), format!("http://{with_zone}"));
    share(&relays, vec![plain.clone(), with_zone.clone()]).await;
    let plain_endpoint = Endpoint::parse(&plain).unwrap().to_string();
    waits_for(
        &web,
        &WebShareState::NoZone {
            relay: plain_endpoint,
        },
    )
    .await;

    // Once it is withdrawn, the one left is first and serves the share,
    // though it was already listening.
    share(&relays, vec![with_zone.clone()]).await;
    ready(&web).await;
    // The withdrawn relay, restarted as it stopped being first, is not
    // still listed.
    let standing: Vec<String> = relays.status().into_keys().collect();
    assert_eq!(
        standing,
        vec![Endpoint::parse(&with_zone).unwrap().to_string()]
    );
    let origin = format!("https://{}", web.name(&zone, &host));
    assert!(shared.serves(&origin));

    // And when no relay is left, the share is down, not still ready.
    share(&relays, Vec::new()).await;
    waits_for(&web, &WebShareState::Waiting).await;
    assert!(web.tls().is_none());
    assert!(!shared.serves(&origin));
}

#[test]
fn a_listener_that_ended_never_undoes_a_newer_ones_share() {
    let dir = tempfile::tempdir().unwrap();
    let web = WebShare::load(dir.path(), unreachable_ca()).unwrap();
    let names = vec!["*.abcdefghijklmnop.fra1.sheprd-relay.dev".to_owned()];
    let (_, chain, key) = issued(&names, SystemTime::now() - Duration::from_secs(60), 90);
    let certificate = TlsCertificate::from_pem(&chain, &key).unwrap();
    let old = web.begin(WebShareState::Waiting);
    let new = web.begin(WebShareState::Waiting);
    web.install(
        new,
        certificate.clone(),
        "a.abcdefghijklmnop.fra1.sheprd-relay.dev".into(),
    );
    // The old listener's end, and anything it still had in flight, are
    // ignored once a newer one took the share.
    web.stop(old);
    web.install(
        old,
        certificate.clone(),
        "b.abcdefghijklmnop.fra1.sheprd-relay.dev".into(),
    );
    web.clear_with_status(old, WebShareState::Waiting);
    web.record_issue_failure(
        old,
        "https://b.abcdefghijklmnop.fra1.sheprd-relay.dev/".into(),
        "stale error".into(),
        SystemTime::now() + Duration::from_secs(100 * 24 * 3_600),
    );
    assert!(web.tls().is_some());
    assert!(web.serves_name(Some("a.abcdefghijklmnop.fra1.sheprd-relay.dev")));
    assert!(matches!(web.status(), WebShareState::Ready { .. }));
    // The owner's own end takes it down.
    web.stop(new);
    assert!(web.tls().is_none());
    assert_eq!(web.status(), WebShareState::Waiting);
}

#[test]
fn an_expired_certificate_is_cleared_and_reports_renewal_errors() {
    let dir = tempfile::tempdir().unwrap();
    let web = WebShare::load(dir.path(), unreachable_ca()).unwrap();
    let now = SystemTime::now();
    let names = vec!["*.abcdefghijklmnop.fra1.sheprd-relay.dev".to_owned()];
    let (_, chain, key) = issued(&names, now - Duration::from_secs(60), 90);
    let certificate = TlsCertificate::from_pem(&chain, &key).unwrap();
    let name = "a.abcdefghijklmnop.fra1.sheprd-relay.dev";
    let url = format!("https://{name}/");
    let generation = web.begin(WebShareState::Waiting);
    web.install(generation, certificate.clone(), name.into());

    // While the installed certificate is still valid, a renewal failure
    // keeps serving it without hiding its Ready status.
    web.record_issue_failure(generation, url.clone(), "rate limited".into(), now);
    assert!(web.tls().is_some());
    assert!(matches!(web.status(), WebShareState::Ready { .. }));

    // Once past expiry, a failed renewal clears the dead certificate and
    // surfaces the error instead of staying Ready or Issuing.
    let expired = certificate.not_after + Duration::from_secs(1);
    web.record_issue_failure(generation, url.clone(), "rate limited".into(), expired);
    assert!(web.tls().is_none());
    assert!(web.origin().is_none());
    assert_eq!(
        web.status(),
        WebShareState::Failed {
            url: Some(url.clone()),
            error: "rate limited".into(),
        }
    );

    // Moving to Issuing when no valid kept certificate remains also clears
    // any previously installed expired certificate.
    web.install(generation, certificate, name.into());
    web.clear_with_status(generation, WebShareState::Issuing { url: url.clone() });
    assert!(web.tls().is_none());
    assert!(web.origin().is_none());
    assert_eq!(web.status(), WebShareState::Issuing { url });
}

#[test]
fn certificates_are_kept_per_acme_directory() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let now = SystemTime::now();
    let staging = "https://acme-staging-v02.api.letsencrypt.org/directory";
    let production = super::LETS_ENCRYPT;
    let (_, staging_chain, staging_key) = issued(
        &["*.staginghost.fra1.sheprd-relay.dev".to_owned()],
        now - Duration::from_secs(60),
        90,
    );
    let (_, prod_chain, prod_key) = issued(
        &["*.prodhost.fra1.sheprd-relay.dev".to_owned()],
        now - Duration::from_secs(60),
        90,
    );

    store
        .keep_certificate(staging, &staging_chain, &staging_key)
        .unwrap();
    assert!(store.certificate(staging).is_some());
    assert!(
        store.certificate(production).is_none(),
        "production must not reuse a staging certificate"
    );

    store
        .keep_certificate(production, &prod_chain, &prod_key)
        .unwrap();
    assert_eq!(
        store.certificate(staging).unwrap().names,
        vec!["*.staginghost.fra1.sheprd-relay.dev"]
    );
    assert_eq!(
        store.certificate(production).unwrap().names,
        vec!["*.prodhost.fra1.sheprd-relay.dev"]
    );
}

#[test]
fn ct_watch_ignores_known_and_expired_certs_and_flags_unexpected_ones() {
    use super::ct;
    use std::collections::HashSet;

    let host_domain = "abcdefghijklmnop.fra1.sheprd-relay.dev";
    let own_serial = ct::normalize_serial_bytes(&[0x00, 0x0a, 0xbc, 0x01]);
    assert_eq!(own_serial, "abc01");
    let known = HashSet::from([own_serial]);
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_400_000); // 2026-12-04

    let body = serde_json::json!([
        // Our own leaf and precertificate (different hex formatting, same serial).
        {
            "serial_number": "00:0A:BC:01",
            "name_value": "*.abcdefghijklmnop.fra1.sheprd-relay.dev",
            "not_after": "2027-03-01T00:00:00"
        },
        {
            "serial_number": "0abc01",
            "name_value": "*.abcdefghijklmnop.fra1.sheprd-relay.dev",
            "not_after": "2027-03-01T00:00:00Z"
        },
        // Already expired unexpected certificate: ignored.
        {
            "serial_number": "deadbeef",
            "name_value": "*.abcdefghijklmnop.fra1.sheprd-relay.dev",
            "not_after": "2025-01-01T00:00:00"
        },
        // Unrelated host under the same zone: ignored.
        {
            "serial_number": "cafebabe",
            "name_value": "*.otherhostlabel22.fra1.sheprd-relay.dev",
            "not_after": "2027-03-01T00:00:00"
        },
        // Rogue precert + leaf sharing one serial: counted once.
        {
            "serial_number": "00:DE:AD:99",
            "name_value": "*.abcdefghijklmnop.fra1.sheprd-relay.dev",
            "not_after": "2027-03-01T00:00:00"
        },
        {
            "serial_number": "dead99",
            "common_name": "share.abcdefghijklmnop.fra1.sheprd-relay.dev",
            "not_after": "2027-03-01T00:00:00"
        },
        // Unparseable expiry and missing serial fail safe (flagged).
        {
            "name_value": "abcdefghijklmnop.fra1.sheprd-relay.dev",
            "not_after": "not-a-timestamp"
        }
    ]);
    let bytes = serde_json::to_vec(&body).unwrap();
    let unexpected = ct::find_unexpected(&bytes, host_domain, &known, now).unwrap();
    let serials: Vec<&str> = unexpected.iter().map(|item| item.serial.as_str()).collect();
    assert_eq!(serials, vec!["dead99", "unknown"]);
    let warning = ct::format_warning(host_domain, &unexpected).unwrap();
    assert!(warning.contains("2 unexpected certificates") && warning.contains("dead99"));
}

#[tokio::test(flavor = "multi_thread")]
async fn ct_watch_surfaces_warning_when_an_unexpected_certificate_appears_for_this_host() {
    use axum::{Router, http::StatusCode, routing::get};
    use std::sync::Mutex;

    let dir = tempfile::tempdir().unwrap();
    let relays = Relays::load(dir.path(), Vec::new()).unwrap();
    let host = HostLabel::of(&relays.route());
    let zone = Zone::parse(ZONE).unwrap();
    let host_domain = format!("{host}.{zone}");
    let wildcard = zone.wildcard(&host);

    let now = SystemTime::now();
    let (_, chain, key) = issued(
        std::slice::from_ref(&wildcard),
        now - Duration::from_secs(60),
        90,
    );
    let cert = TlsCertificate::from_pem(&chain, &key).unwrap();
    let own_serial = cert.serial.clone();

    // Local mock CT server whose JSON body we update between checks.
    let response_state: Arc<Mutex<(StatusCode, String)>> = Arc::new(Mutex::new((
        StatusCode::OK,
        serde_json::json!([
            {
                "serial_number": own_serial,
                "name_value": wildcard,
                "not_after": "2099-01-01T00:00:00"
            }
        ])
        .to_string(),
    )));
    let ct_state = Arc::clone(&response_state);
    let app = Router::new().route(
        "/",
        get(move || {
            let (status, body) = ct_state.lock().unwrap().clone();
            async move { (status, body) }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ct_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let web = WebShare::load(dir.path(), unreachable_ca())
        .unwrap()
        .with_ct_url(Some(format!("http://{ct_addr}")));
    let generation = web.begin(WebShareState::Waiting);
    let name = web.name(&zone, &host);
    web.install(generation, cert, name);

    // Phase 1: CT lists only our own certificate -> Ready with no warning.
    web.check_ct(generation, &zone, &host).await;
    assert!(matches!(
        web.status(),
        WebShareState::Ready { warning: None, .. }
    ));

    // Phase 2: An unexpected certificate for our host appears in CT -> warned.
    *response_state.lock().unwrap() = (
        StatusCode::OK,
        serde_json::json!([
            {
                "serial_number": own_serial,
                "name_value": wildcard,
                "not_after": "2099-01-01T00:00:00"
            },
            {
                "serial_number": "00:be:ef:42",
                "name_value": format!("*.{host_domain}"),
                "not_after": "2099-01-01T00:00:00"
            }
        ])
        .to_string(),
    );
    web.check_ct(generation, &zone, &host).await;
    match web.status() {
        WebShareState::Ready {
            warning: Some(warning),
            ..
        } => {
            assert!(
                warning.contains("beef42") && warning.contains(&host_domain),
                "unexpected warning text: {warning}"
            );
        }
        other => panic!("expected Ready with CT warning, got {other:?}"),
    }

    // Phase 3: Transient CT outage does not falsely clear an active warning.
    *response_state.lock().unwrap() = (StatusCode::SERVICE_UNAVAILABLE, "busy".to_owned());
    web.check_ct(generation, &zone, &host).await;
    assert!(matches!(
        web.status(),
        WebShareState::Ready {
            warning: Some(_),
            ..
        }
    ));

    // Phase 4: Once no unexpected unexpired certificates remain, warning clears.
    *response_state.lock().unwrap() = (
        StatusCode::OK,
        serde_json::json!([
            {
                "serial_number": own_serial,
                "name_value": wildcard,
                "not_after": "2099-01-01T00:00:00"
            }
        ])
        .to_string(),
    );
    web.check_ct(generation, &zone, &host).await;
    assert!(matches!(
        web.status(),
        WebShareState::Ready { warning: None, .. }
    ));
}
