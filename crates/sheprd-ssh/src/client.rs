//! Async SSH2 transport over `russh`: host-key TOFU probe, pinned host-key
//! verification, key/password/keyboard-interactive authentication, and bounded
//! streaming command execution.

use crate::{
    Error, Result,
    keys::{HostKeyInfo, decode_private_key, format_public_key},
    target::Target,
};
use russh::{
    ChannelMsg, Disconnect,
    client::{self, AuthResult, KeyboardInteractiveAuthResponse},
    keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;
use zeroize::Zeroizing;

/// Default TCP + SSH handshake timeout.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum captured stdout/stderr bytes per exec call (256 KiB).
const MAX_CAPTURE_BYTES: usize = 256 * 1024;

/// Authentication credentials supplied in memory only.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum AuthMethod {
    PrivateKey {
        private_key: String,
        #[serde(default)]
        passphrase: Option<String>,
    },
    Password {
        password: String,
    },
}

/// Result of one remote `/bin/sh` execution.
#[derive(Clone, Debug)]
pub struct ExecOutput {
    pub exit_code: u32,
    pub stdout: String,
    pub stderr: String,
}

/// Connects to `host:port`, performs SSH2 key exchange, captures the server's
/// host key fingerprint, and immediately disconnects without authenticating.
pub async fn probe_host_key(host: &str, port: u16, timeout: Duration) -> Result<HostKeyInfo> {
    crate::target::validate_host(host)?;
    if port == 0 {
        return Err(Error::InvalidTarget("port must be 1..65535".into()));
    }
    let addr = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let captured: Arc<Mutex<Option<HostKeyInfo>>> = Arc::new(Mutex::new(None));
    let handler = ProbeHandler {
        captured: Arc::clone(&captured),
    };
    let config = Arc::new(client_config());
    let connect_result =
        tokio::time::timeout(timeout, client::connect(config, addr, handler)).await;
    if let Ok(mut guard) = captured.lock()
        && let Some(info) = guard.take()
    {
        return Ok(info);
    }
    match connect_result {
        Err(_) => Err(Error::Timeout),
        Ok(Err(err)) => Err(Error::Connect {
            host: host.to_owned(),
            port,
            message: err.to_string(),
        }),
        Ok(Ok(_)) => Err(Error::Connect {
            host: host.to_owned(),
            port,
            message: "server did not present a host key".into(),
        }),
    }
}

/// Connects to `target`, strictly verifies the server's SHA-256 host key
/// matches `expected_fingerprint`, and authenticates using `auth`.
pub async fn connect_and_auth(
    target: &Target,
    auth: &AuthMethod,
    expected_fingerprint: &str,
    timeout: Duration,
) -> Result<client::Handle<PinnedHandler>> {
    target.validate()?;
    let expected = expected_fingerprint.trim();
    if expected.is_empty() {
        return Err(Error::InvalidTarget(
            "expected host key fingerprint is required".into(),
        ));
    }

    let mismatch: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let handler = PinnedHandler {
        expected_fingerprint: expected.to_owned(),
        mismatch: Arc::clone(&mismatch),
    };
    let config = Arc::new(client_config());

    let mut handle = match tokio::time::timeout(
        timeout,
        client::connect(config, target.socket_addr(), handler),
    )
    .await
    {
        Err(_) => return Err(Error::Timeout),
        Ok(Ok(session)) => session,
        Ok(Err(err)) => {
            if let Ok(mut guard) = mismatch.lock()
                && let Some(actual) = guard.take()
            {
                return Err(Error::HostKeyMismatch {
                    host: target.host_key_id(),
                    expected: expected.to_owned(),
                    actual,
                });
            }
            return Err(Error::Connect {
                host: target.host.clone(),
                port: target.port,
                message: err.to_string(),
            });
        }
    };

    authenticate(&mut handle, target, auth, timeout).await?;
    Ok(handle)
}

async fn authenticate(
    handle: &mut client::Handle<PinnedHandler>,
    target: &Target,
    auth: &AuthMethod,
    timeout: Duration,
) -> Result<()> {
    match auth {
        AuthMethod::PrivateKey {
            private_key,
            passphrase,
        } => {
            let key_buf = Zeroizing::new(private_key.clone());
            let pass_buf = passphrase.as_ref().map(|p| Zeroizing::new(p.clone()));
            let decoded = decode_private_key(&key_buf, pass_buf.as_deref().map(String::as_str))?;
            let rsa_hash = if decoded.algorithm().is_rsa() {
                tokio::time::timeout(timeout, handle.best_supported_rsa_hash())
                    .await
                    .map_err(|_| Error::Timeout)?
                    .map_err(|e| Error::Connect {
                        host: target.host.clone(),
                        port: target.port,
                        message: e.to_string(),
                    })?
                    .flatten()
            } else {
                None
            };
            let key_with_hash = PrivateKeyWithHashAlg::new(Arc::new(decoded), rsa_hash);
            let res = tokio::time::timeout(
                timeout,
                handle.authenticate_publickey(target.user.as_str(), key_with_hash),
            )
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|e| Error::Connect {
                host: target.host.clone(),
                port: target.port,
                message: e.to_string(),
            })?;
            if res.success() {
                Ok(())
            } else {
                Err(Error::AuthFailed {
                    user: target.user.clone(),
                    host: target.host.clone(),
                })
            }
        }
        AuthMethod::Password { password } => {
            let pass = Zeroizing::new(password.clone());
            if pass.is_empty() {
                return Err(Error::InvalidAuth("enter a password".into()));
            }
            let res = tokio::time::timeout(
                timeout,
                handle.authenticate_password(target.user.as_str(), pass.as_str()),
            )
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|e| Error::Connect {
                host: target.host.clone(),
                port: target.port,
                message: e.to_string(),
            })?;
            if res.success() {
                return Ok(());
            }
            // Fall back to keyboard-interactive (common on macOS & PAM Linux).
            let ki = tokio::time::timeout(
                timeout,
                handle.authenticate_keyboard_interactive_start(
                    target.user.as_str(),
                    Option::<String>::None,
                ),
            )
            .await
            .map_err(|_| Error::Timeout)?;
            if let Ok(KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. }) = ki {
                let responses: Vec<String> = prompts.iter().map(|_| (*pass).clone()).collect();
                let final_res = tokio::time::timeout(
                    timeout,
                    handle.authenticate_keyboard_interactive_respond(responses),
                )
                .await
                .map_err(|_| Error::Timeout)?;
                if matches!(final_res, Ok(KeyboardInteractiveAuthResponse::Success)) {
                    return Ok(());
                }
            }
            let _ = AuthResult::Failure {
                remaining_methods: russh::MethodSet::empty(),
                partial_success: false,
            };
            Err(Error::AuthFailed {
                user: target.user.clone(),
                host: target.host.clone(),
            })
        }
    }
}

/// Runs `script` via `/bin/sh -c`, optionally writing `stdin_data` then EOF,
/// invoking `on_line` for each line of output, and respecting `cancel`.
pub async fn exec_script<F>(
    handle: &client::Handle<PinnedHandler>,
    script: &str,
    stdin_data: Option<&[u8]>,
    mut on_line: F,
    mut cancel: watch::Receiver<bool>,
) -> Result<ExecOutput>
where
    F: FnMut(&str),
{
    if *cancel.borrow() {
        return Err(Error::Cancelled);
    }
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|e| Error::RemoteFailed(format!("could not open SSH channel: {e}")))?;

    let command = format!("/bin/sh -c {}", crate::scripts::shell_quote(script));
    channel
        .exec(true, command)
        .await
        .map_err(|e| Error::RemoteFailed(format!("could not start remote command: {e}")))?;

    if let Some(input) = stdin_data {
        if !input.is_empty() {
            channel
                .data(input)
                .await
                .map_err(|e| Error::RemoteFailed(format!("could not write stdin: {e}")))?;
        }
        channel
            .eof()
            .await
            .map_err(|e| Error::RemoteFailed(format!("could not close stdin: {e}")))?;
    }

    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    let mut line_acc = String::new();
    let mut exit_code: Option<u32> = None;
    let mut exit_signal: Option<String> = None;

    loop {
        let msg = tokio::select! {
            changed = cancel.changed() => {
                if changed.is_ok() && *cancel.borrow() {
                    let _ = channel.close().await;
                    return Err(Error::Cancelled);
                }
                continue;
            }
            next = channel.wait() => next,
        };
        let Some(msg) = msg else {
            break;
        };
        match msg {
            ChannelMsg::Data { data } => {
                append_bounded(&mut stdout_buf, &data);
                flush_lines(&mut line_acc, &data, &mut on_line);
            }
            ChannelMsg::ExtendedData { data, ext: 1 } => {
                append_bounded(&mut stderr_buf, &data);
                flush_lines(&mut line_acc, &data, &mut on_line);
            }
            ChannelMsg::ExitStatus { exit_status } => {
                exit_code = Some(exit_status);
            }
            ChannelMsg::ExitSignal { signal_name, .. } => {
                exit_signal = Some(format!("{signal_name:?}"));
            }
            ChannelMsg::Eof | ChannelMsg::Close => {}
            _ => {}
        }
    }
    if !line_acc.trim().is_empty() {
        on_line(line_acc.trim());
    }

    if let Some(signal) = exit_signal {
        return Err(Error::RemoteFailed(format!(
            "remote command terminated by signal {signal}"
        )));
    }
    let Some(exit_code) = exit_code else {
        return Err(Error::RemoteFailed(
            "remote command closed without reporting an exit status".into(),
        ));
    };

    Ok(ExecOutput {
        exit_code,
        stdout: String::from_utf8_lossy(&stdout_buf).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_buf).into_owned(),
    })
}

/// Gracefully closes an authenticated SSH session.
pub async fn disconnect(handle: &client::Handle<PinnedHandler>) {
    let _ = handle
        .disconnect(Disconnect::ByApplication, "done", "en")
        .await;
}

fn client_config() -> client::Config {
    client::Config {
        inactivity_timeout: Some(Duration::from_secs(120)),
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 3,
        ..client::Config::default()
    }
}

fn append_bounded(buf: &mut Vec<u8>, chunk: &[u8]) {
    let remaining = MAX_CAPTURE_BYTES.saturating_sub(buf.len());
    if remaining > 0 {
        let take = remaining.min(chunk.len());
        buf.extend_from_slice(&chunk[..take]);
    }
}

fn flush_lines<F: FnMut(&str)>(acc: &mut String, chunk: &[u8], on_line: &mut F) {
    let text = String::from_utf8_lossy(chunk);
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' {
            let trimmed = acc.trim();
            if !trimmed.is_empty() {
                on_line(trimmed);
            }
            acc.clear();
        } else if acc.len() < 1024 {
            acc.push(ch);
        }
    }
}

struct ProbeHandler {
    captured: Arc<Mutex<Option<HostKeyInfo>>>,
}

impl client::Handler for ProbeHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let info = format_public_key(&server_public_key.public_key());
        if let Ok(mut guard) = self.captured.lock() {
            *guard = Some(info);
        }
        // Always reject after capturing so no auth or session proceeds during probe.
        Ok(false)
    }
}

/// Handler that accepts only the exact pinned SHA-256 host key fingerprint.
pub struct PinnedHandler {
    expected_fingerprint: String,
    mismatch: Arc<Mutex<Option<String>>>,
}

impl client::Handler for PinnedHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let info = format_public_key(&server_public_key.public_key());
        if info.fingerprint_sha256 == self.expected_fingerprint {
            Ok(true)
        } else {
            if let Ok(mut guard) = self.mismatch.lock() {
                *guard = Some(info.fingerprint_sha256);
            }
            Ok(false)
        }
    }
}
