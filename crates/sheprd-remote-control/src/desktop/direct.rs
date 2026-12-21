//! `relay-connect` for a machine on this computer's local network,
//! `d-ID.sheprd.invalid`: the same tunnel `connect` runs through a relay,
//! against the same pinned identity and with the same fleet opening, over
//! a direct TCP connection to an address the machine's signed fleet record
//! lists. It never falls back to a relay: the relay is a route of its own,
//! which the app moves to when this one stops answering.
//!
//! The machine takes it on its HTTPS port: a connection that starts with
//! [`MARKER`] carries a tunnel instead of TLS (`crate::relay::direct`).
//! Addresses are only hints. One that reaches another machine fails the
//! tunnel's handshake, as that machine does not hold the pinned identity.

use crate::desktop::{Error, Keys, Result, connect, record::Record};
use sheprd_relay::RouteId;
use std::{
    net::{IpAddr, SocketAddr},
    path::Path,
    time::Duration,
};
use tokio::{io::AsyncWriteExt as _, net::TcpStream};

/// What a direct tunnel connection sends before the tunnel's first frame.
/// A TLS connection starts with a handshake record, byte `0x16`, so the
/// two never look alike.
pub(crate) const MARKER: &[u8; 16] = b"sheprd-direct/1\n";
/// The most addresses a machine publishes: what its signed record holds.
pub(crate) const MAX_ADDRESSES: usize = 8;
/// How long connecting to one address and its handshake may take.
const ATTEMPT: Duration = Duration::from_secs(3);
/// How long one address has before the next is tried beside it.
const HEAD_START: Duration = Duration::from_millis(250);
/// How long opening the tunnel may take in all: a machine on the same
/// network answers in milliseconds, and one that does not is reached
/// through its relay route instead.
const DEADLINE: Duration = Duration::from_secs(4);

/// Carries `ssh`'s connection to `host`, `d-ID.sheprd.invalid`, until
/// either side closes.
pub(crate) async fn connect(state_dir: &Path, host: &str) -> Result<()> {
    let tunnel = open(state_dir, host).await?;
    connect::splice_stream(tokio::io::stdin(), tokio::io::stdout(), tunnel)
        .await
        .map_err(Error::Splice)
}

/// The tunnel to `host` over the first of its addresses on this
/// computer's networks that completes the handshake.
async fn open(state_dir: &Path, host: &str) -> Result<sheprd_tunnel::stream::Tunnel> {
    let local = tokio::task::spawn_blocking(local_networks)
        .await
        .map_err(|_| Error::Cancelled)?;
    open_at(state_dir, host, |record| reachable(&record.direct, &local)).await
}

/// The tunnel to `host` over the first of the addresses `addresses` picks
/// from its record that completes the handshake, opened for SSH when the
/// machine reads that.
pub(crate) async fn open_at(
    state_dir: &Path,
    host: &str,
    addresses: impl FnOnce(&Record) -> Vec<SocketAddr>,
) -> Result<sheprd_tunnel::stream::Tunnel> {
    let id = sheprd_client::relay_host::direct_id(host)
        .ok_or_else(|| Error::Record(host.chars().take(80).collect()))?
        .to_owned();
    let state = state_dir.to_owned();
    let (record, keys) = tokio::task::spawn_blocking(move || {
        Ok::<_, Error>((Record::load(&state, &id)?, Keys::load_or_create(&state)?))
    })
    .await
    .map_err(|_| Error::Cancelled)??;
    let addresses = addresses(&record);
    if addresses.is_empty() {
        return Err(Error::NoDirect);
    }
    let identity = record.tunnel_identity()?;
    let route = RouteId::parse(&record.route).ok_or(Error::RelayInfo)?;
    let mut failure = Error::DirectTimeout;
    let opened = connect::race(
        addresses.len(),
        HEAD_START,
        DEADLINE,
        |index| attempt(addresses[index], route, &keys, &identity),
        |_, error| failure = error,
    )
    .await;
    let Some((_, mut tunnel)) = opened else {
        return Err(failure);
    };
    if record.opening {
        connect::write_opening(state_dir, &mut tunnel).await?;
    }
    Ok(tunnel)
}

/// The tunnel to `identity` on `route`, over a TCP connection to `address`.
async fn attempt(
    address: SocketAddr,
    route: RouteId,
    keys: &Keys,
    identity: &sheprd_tunnel::Identity,
) -> Result<sheprd_tunnel::stream::Tunnel> {
    let opened = async {
        let mut stream = TcpStream::connect(address).await.map_err(Error::Direct)?;
        let _ = stream.set_nodelay(true);
        stream.write_all(MARKER).await.map_err(Error::Direct)?;
        let (initiator, first) =
            sheprd_tunnel::Initiator::session(&keys.tunnel, identity, route.as_bytes())?;
        Ok(sheprd_tunnel::stream::connect(stream, initiator, &first, identity.x25519()).await?)
    };
    tokio::time::timeout(ATTEMPT, opened)
        .await
        .unwrap_or(Err(Error::DirectTimeout))
}

/// This computer's networks: each interface address and its netmask.
fn local_networks() -> Vec<(IpAddr, IpAddr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|interface| !interface.is_loopback())
        .map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(v4) => (IpAddr::V4(v4.ip), IpAddr::V4(v4.netmask)),
            if_addrs::IfAddr::V6(v6) => (IpAddr::V6(v6.ip), IpAddr::V6(v6.netmask)),
        })
        .collect()
}

/// The addresses in `direct`, `HOST:PORT` with an IP literal for a host,
/// that lie on one of the `local` networks, in their listed order. Others
/// cannot be on this network: they are never tried, so a computer away
/// from home sends nothing to an address that means another machine here.
pub(crate) fn reachable(direct: &[String], local: &[(IpAddr, IpAddr)]) -> Vec<SocketAddr> {
    let mut found: Vec<SocketAddr> = Vec::new();
    for address in direct.iter().take(MAX_ADDRESSES) {
        let Ok(address) = address.parse::<SocketAddr>() else {
            continue;
        };
        if address.port() != 0
            && !found.contains(&address)
            && local
                .iter()
                .any(|(ip, mask)| same_network(address.ip(), *ip, *mask))
        {
            found.push(address);
        }
    }
    found
}

/// Whether `peer` is on the network of the interface address `ip` with
/// `mask`, and not that address itself.
fn same_network(peer: IpAddr, ip: IpAddr, mask: IpAddr) -> bool {
    match (peer, ip, mask) {
        (IpAddr::V4(peer), IpAddr::V4(ip), IpAddr::V4(mask)) => {
            let mask = u32::from(mask);
            mask != 0 && peer != ip && u32::from(peer) & mask == u32::from(ip) & mask
        }
        (IpAddr::V6(peer), IpAddr::V6(ip), IpAddr::V6(mask)) => {
            let mask = u128::from(mask);
            mask != 0 && peer != ip && u128::from(peer) & mask == u128::from(ip) & mask
        }
        _ => false,
    }
}

/// The addresses this computer publishes for direct tunnels, `HOST:PORT`
/// with its HTTPS `port`: its private IPv4 and unique local IPv6 addresses
/// on `interfaces`, by name, leaving out loopback, link-local, Tailscale,
/// and container or VM bridges, which no other machine reaches it on.
pub(crate) fn published(interfaces: &[(String, IpAddr)], port: u16) -> Vec<String> {
    let mut addresses: Vec<String> = Vec::new();
    for (name, ip) in interfaces {
        let local = match ip {
            IpAddr::V4(ip) => ip.is_private(),
            IpAddr::V6(ip) => {
                ip.is_unique_local() && ip.segments()[..3] != [0xfd7a, 0x115c, 0xa1e0]
            }
        };
        let bridge = [
            "bridge", "br-", "docker", "veth", "vmnet", "vboxnet", "virbr",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix));
        if !local || bridge {
            continue;
        }
        let address = SocketAddr::new(*ip, port).to_string();
        if !addresses.contains(&address) {
            addresses.push(address);
        }
        if addresses.len() == MAX_ADDRESSES {
            break;
        }
    }
    addresses
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
