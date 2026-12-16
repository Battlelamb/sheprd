//! Two peers in one process. Without arguments they meet on loopback.
//! With an endpoint, only the listener uses the optional RELAY_LISTEN_TOKEN.

mod support;

use anyhow::{Context, Result, ensure};
use sheprd_relay::{
    Endpoint,
    client_ws::{self, Framed},
    testing::TestRelay,
};
use snow::{Builder, HandshakeState};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(30), run()).await??;
    println!("Authenticated encrypted echo: hello");
    Ok(())
}

async fn run() -> Result<()> {
    let local;
    let (endpoint, token) = match std::env::args().nth(1) {
        Some(url) => {
            let endpoint = Endpoint::parse(&url)?;
            ensure!(
                endpoint.is_secure() || endpoint.hostname() == "127.0.0.1",
                "use HTTPS for a remote relay"
            );
            (endpoint, std::env::var("RELAY_LISTEN_TOKEN").ok())
        }
        None => {
            local = TestRelay::start()?;
            (local.endpoint().clone(), None)
        }
    };
    let guest = support::signing_key()?;
    let mut listener = support::listen(&endpoint, token, client_ws::public(&guest)).await?;
    let route = listener.route();
    println!("Listening on {endpoint}");

    // Simulate pairing: exchange *public* Noise keys over a trusted channel,
    // separate from both the relay and its P-256 admission keys.
    let params: snow::params::NoiseParams = "Noise_KK_25519_ChaChaPoly_SHA256".parse()?;
    let host_key = Builder::new(params.clone()).generate_keypair()?;
    let guest_key = Builder::new(params.clone()).generate_keypair()?;
    let responder = Builder::new(params.clone())
        .local_private_key(&host_key.private)?
        .remote_public_key(&guest_key.public)?
        .prologue(route.as_bytes())?
        .build_responder()?;
    let initiator = Builder::new(params)
        .local_private_key(&guest_key.private)?
        .remote_public_key(&host_key.public)?
        .prologue(route.as_bytes())?
        .build_initiator()?;

    let (dial, incoming) = tokio::join!(
        client_ws::dial(&endpoint, &route, &guest),
        listener.accept()
    );
    let host = incoming.context("listener stopped")??.session;
    tokio::try_join!(
        exchange(host.framed(1024), responder),
        exchange(dial?.framed(1024), initiator)
    )?;
    Ok(())
}

async fn receive(stream: &mut Framed) -> Result<Vec<u8>> {
    stream.recv().await?.context("peer disconnected")
}

async fn exchange(mut stream: Framed, mut handshake: HandshakeState) -> Result<()> {
    let mut buffer = [0; 1024];
    let first = handshake.is_initiator();
    // KK has two messages. Neither carries application data.
    for send in [first, !first] {
        if send {
            let len = handshake.write_message(&[], &mut buffer)?;
            stream.send(&buffer[..len]).await?;
        } else {
            ensure!(handshake.read_message(&receive(&mut stream).await?, &mut buffer)? == 0);
        }
    }
    let mut transport = handshake.into_transport_mode()?;
    let mut message = b"hello".to_vec();
    for send in [first, !first] {
        if send {
            let len = transport.write_message(&message, &mut buffer)?;
            stream.send(&buffer[..len]).await?;
        } else {
            let len = transport.read_message(&receive(&mut stream).await?, &mut buffer)?;
            message = buffer[..len].to_vec();
            ensure!(message == b"hello");
        }
    }
    Ok(())
}
