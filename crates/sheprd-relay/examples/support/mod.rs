//! Common setup for the two WebSocket examples.

use anyhow::{Result, ensure};
use p256::ecdsa::SigningKey;
use sheprd_relay::{
    Endpoint,
    client_ws::{Applied, Listener, ListenerConfig, ListenerStatus},
    wire::{Key, Status},
};

pub fn signing_key() -> Result<SigningKey> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(SigningKey::from_slice(&bytes)?)
}

pub async fn listen(endpoint: &Endpoint, token: Option<String>, guest: Key) -> Result<Listener> {
    let mut config = ListenerConfig::new(endpoint.clone(), signing_key()?);
    config.token = token;
    let listener = Listener::spawn(config);
    let state = listener
        .status()
        .wait_for(|s| *s != ListenerStatus::Connecting)
        .await?
        .clone();
    ensure!(state == ListenerStatus::Listening, "listener: {state:?}");
    ensure!(
        listener.set_dial_keys(vec![guest]).await? == Applied::Answered(Status::Ok),
        "relay did not admit the dial key"
    );
    Ok(listener)
}
