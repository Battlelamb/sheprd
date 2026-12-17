//! Resilient `sheprd-acp ssh <host> [TARGET]` transport over `multiplex` v3.
//!
//! Spawns `ssh -T <host> SHEPRD_CHAT_MUX_VERSION=3 sheprd-acp multiplex`,
//! negotiates `V3Mux::client()`, and pairs with [`super::transport::HostClient`]
//! for exponential-backoff reconnect and `after_seq` catch-up.

use std::{
    process::{Child, Stdio},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use sheprd_daemon::protocol::{EndpointId, MULTIPLEX_V3, TerminalId};

use crate::multiplex::{
    CHAT_MUX_VERSION_ENV,
    v3::{OpenTarget, V3Mux, V3Stream},
};

const SSH_HELLO_TIMEOUT: Duration = Duration::from_secs(15);
const INITIAL_BACKOFF_MS: u64 = 250;
const MAX_BACKOFF_MS: u64 = 10_000;

/// Parsed CLI options for `sheprd-acp ssh <host> [TARGET]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SshOptions {
    pub host: String,
    pub target: Option<String>,
    pub ssh_args: Vec<String>,
}

/// Computes bounded exponential backoff delay for reconnect attempt `attempt` (0-indexed).
pub(crate) fn backoff_delay(attempt: u32) -> Duration {
    let shift = attempt.min(6);
    let ms = INITIAL_BACKOFF_MS
        .saturating_mul(1u64 << shift)
        .min(MAX_BACKOFF_MS);
    Duration::from_millis(ms)
}

/// Builds the argument list passed to `ssh` for launching remote `multiplex` v3.
pub(crate) fn build_ssh_args(options: &SshOptions) -> Vec<String> {
    let mut args = vec!["-T".to_owned()];
    args.extend(options.ssh_args.iter().cloned());
    args.push("--".to_owned());
    args.push(options.host.clone());
    args.push(format!(
        "env {CHAT_MUX_VERSION_ENV}={MULTIPLEX_V3} sheprd-acp multiplex"
    ));
    args
}

/// Live SSH subprocess carrying a `multiplex` v3 client session.
pub(crate) struct SshConnection {
    mux: V3Mux,
    child: Child,
}

impl SshConnection {
    /// Spawns `ssh` and waits for the remote host's `multiplex` v3 `Hello`.
    pub(crate) fn spawn(options: &SshOptions) -> Result<Self> {
        let mut command = sheprd_client::new_command("ssh");
        command
            .args(build_ssh_args(options))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        let mut child = command
            .spawn()
            .with_context(|| format!("failed to spawn `ssh` for host `{}`", options.host))?;

        let child_stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("ssh stdin pipe unavailable"))?;
        let child_stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("ssh stdout pipe unavailable"))?;

        let mux = V3Mux::client();
        let sender = mux.clone();
        thread::Builder::new()
            .name("ssh-mux3-out".to_owned())
            .spawn(move || {
                let _ = sender.send_loop(child_stdin);
                sender.shutdown();
            })
            .context("failed to spawn ssh mux writer thread")?;

        let receiver = mux.clone();
        thread::Builder::new()
            .name("ssh-mux3-in".to_owned())
            .spawn(move || {
                let _ = receiver.receive_loop(child_stdout);
            })
            .context("failed to spawn ssh mux reader thread")?;

        if let Err(err) = mux.wait_hello(SSH_HELLO_TIMEOUT) {
            mux.shutdown();
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!(
                "remote host `{}` did not complete multiplex v3 handshake: {err}",
                options.host
            ));
        }

        Ok(Self { mux, child })
    }

    pub(crate) fn stream_zero(&self) -> V3Stream {
        self.mux.stream_zero()
    }

    pub(crate) fn open_terminal(&self, id: &TerminalId) -> Result<V3Stream> {
        self.mux
            .open(OpenTarget::Terminal(id.clone()))
            .with_context(|| format!("failed to open remote terminal stream `{}`", id.as_str()))
    }

    pub(crate) fn open_chat(&self, id: &EndpointId) -> Result<V3Stream> {
        self.mux
            .open(OpenTarget::Chat(id.clone()))
            .with_context(|| format!("failed to open remote chat stream `{id}`"))
    }
}

impl Drop for SshConnection {
    fn drop(&mut self) {
        self.mux.shutdown();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
