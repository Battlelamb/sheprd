//! Members on one network: the tunnel a relay would carry, over a direct
//! TCP connection instead. A member reaches SSH as through the relay; a
//! stranger's key, or an address that leads to another machine, gets
//! nothing.

use super::*;
use crate::desktop::{direct, record::Record};

/// Serves `node`'s direct tunnels on loopback, as its HTTPS port does
/// once a connection opened with the marker.
async fn serve_direct(node: &Node) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (relays, state) = (Arc::clone(&node.relays), node.state.clone());
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let (relays, state) = (Arc::clone(&relays), state.clone());
            tokio::spawn(async move {
                let mut marker = [0; direct::MARKER.len()];
                if tcp.read_exact(&mut marker).await.is_ok() && marker == *direct::MARKER {
                    crate::relay::direct::session(&relays, state, tcp).await;
                }
            });
        }
    });
    address
}

/// The id of `node`'s record, as other members keep it.
fn id(node: &Node) -> String {
    let info = node.relays.info().unwrap();
    Record {
        computer: String::new(),
        identity: info.identity,
        relays: info.relays,
        route: info.route,
        fleet: true,
        host: None,
        opening: true,
        direct: Vec::new(),
    }
    .id()
    .unwrap()
}

async fn open(
    from: &Path,
    to: &Node,
    address: SocketAddr,
) -> std::io::Result<sheprd_tunnel::stream::Tunnel> {
    let host = sheprd_client::relay_host::direct_host_name(&id(to));
    direct::open_at(from, &host, |_| vec![address])
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))
}

/// What comes first through a direct tunnel from `from` to `to` at
/// `address`: the SSH server's banner when it lets `from` in.
async fn banner(from: &Path, to: &Node, address: SocketAddr) -> std::io::Result<String> {
    let mut tunnel = open(from, to, address).await?;
    let mut greeting = [0; 14];
    tokio::time::timeout(Duration::from_secs(5), tunnel.io.read_exact(&mut greeting))
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
    Ok(String::from_utf8_lossy(&greeting).into_owned())
}

/// Waits until b keeps records for a and c, as its fleet wrote them.
async fn records(b: &Node) {
    until(10, || {
        b.dir
            .path()
            .join("desktop/hosts")
            .read_dir()
            .is_ok_and(|entries| entries.count() == 2)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_reaches_another_over_ssh_without_a_relay() {
    let (a, b, _c) = three().await;
    until(10, || a.lines().len() == 2).await;
    records(&b).await;
    let address = serve_direct(&a).await;
    let mut reached = None;
    for _ in 0..100 {
        if let Ok(greeting) = banner(b.dir.path(), &a, address).await {
            reached = Some(greeting);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(reached.as_deref(), Some("SSH-2.0-test\r\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_holding_the_record_is_turned_away() {
    let (a, b, _c) = three().await;
    until(10, || a.lines().len() == 2).await;
    records(&b).await;
    let address = serve_direct(&a).await;
    // Everything b knows of a, but none of b's keys: a fresh computer's.
    let stranger = tempfile::tempdir().unwrap();
    until(10, || Record::load(b.dir.path(), &id(&a)).is_ok()).await;
    let record = Record::load(b.dir.path(), &id(&a)).unwrap();
    record.save(stranger.path(), &[]).unwrap();
    assert!(banner(stranger.path(), &a, address).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_that_reaches_another_member_fails_the_handshake() {
    let (a, b, c) = three().await;
    until(10, || a.lines().len() == 2 && c.lines().len() == 2).await;
    records(&b).await;
    // c answers where b looks for a: c does not hold a's identity.
    let elsewhere = serve_direct(&c).await;
    assert!(open(b.dir.path(), &a, elsewhere).await.is_err());
}
