//! Loopback interoperability fixture: pass a base64url public dial key.
//! Only echoes one short test message. Never use for private data.

mod support;

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sheprd_relay::{testing::TestRelay, wire::Key};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(20), run()).await?
}

async fn run() -> Result<()> {
    let encoded = std::env::args()
        .nth(1)
        .context("expected a dial public key")?;
    let key = URL_SAFE_NO_PAD.decode(encoded)?;
    let relay = TestRelay::start()?;
    let mut listener =
        support::listen(relay.endpoint(), None, Key::try_from(key.as_slice())?).await?;
    println!("{} {}", relay.endpoint(), listener.route());
    let incoming = listener.accept().await.context("listener stopped")??;
    let mut stream = incoming.session.framed(1024);
    let message = stream.recv().await?.context("missing test message")?;
    stream.send(&message).await?;
    // Keep the in-process relay alive until the client has read its echo.
    let _ = stream.recv().await;
    Ok(())
}
