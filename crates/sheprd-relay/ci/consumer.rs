//! Compiled outside the workspace by check-package.sh, using only public APIs.

use p256::ecdsa::SigningKey;
use sheprd_relay::{
    client_ws::{self, Applied, Listener, ListenerConfig, ListenerStatus},
    testing::TestRelay,
    wire::Status,
};
use std::{error::Error, time::Duration};

#[tokio::test]
async fn packaged_client_exchanges_a_message() -> Result<(), Box<dyn Error>> {
    tokio::time::timeout(Duration::from_secs(15), exchange()).await?
}

async fn exchange() -> Result<(), Box<dyn Error>> {
    let relay = TestRelay::start()?;
    let endpoint = relay.endpoint();
    let host = SigningKey::from_slice(&[1; 32])?;
    let guest = SigningKey::from_slice(&[2; 32])?;
    let mut listener = Listener::spawn(ListenerConfig::new(endpoint.clone(), host));
    listener
        .status()
        .wait_for(|state| *state == ListenerStatus::Listening)
        .await?;
    let key = client_ws::public(&guest);
    assert_eq!(
        listener.set_dial_keys(vec![key]).await?,
        Applied::Answered(Status::Ok)
    );

    let route = listener.route();
    let (dial, accept) = tokio::join!(client_ws::dial(endpoint, &route, &guest), listener.accept());
    let mut sender = dial?.framed(1024);
    let incoming = accept.ok_or("listener stopped before accepting the dial")??;
    assert_eq!(incoming.key, key);
    let mut receiver = incoming.session.framed(1024);
    sender.send(b"hello").await?;
    assert_eq!(receiver.recv().await?.as_deref(), Some(b"hello".as_slice()));
    Ok(())
}
