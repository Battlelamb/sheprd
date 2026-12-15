//! Loopback interoperability fixture: pass a base64url public dial key,
//! and `close` to end the session right after the echo, printing `closed`.
//! Only echoes one short test message. Never use for private data.

mod support;

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sheprd_relay::{testing::TestRelay, wire::Key};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

#[tokio::main]
async fn main() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(20), run()).await?
}

async fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let encoded = args.next().context("expected a dial public key")?;
    let close = args.next().as_deref() == Some("close");
    let key = URL_SAFE_NO_PAD.decode(encoded)?;
    let relay = TestRelay::start()?;
    let mut listener =
        support::listen(relay.endpoint(), None, Key::try_from(key.as_slice())?).await?;
    println!("{} {}", relay.endpoint(), listener.route());
    let incoming = listener.accept().await.context("listener stopped")??;
    let mut stream = incoming.session.framed(1024);
    let message = stream.recv().await?.context("missing test message")?;
    stream.send(&message).await?;
    if close {
        stream.into_inner().shutdown().await?;
        println!("closed");
        // The relay delivers the close; the client kills this process.
        std::future::pending::<()>().await;
    } else {
        // Keep the in-process relay alive until the client has read its echo.
        let _ = stream.recv().await;
    }
    Ok(())
}
