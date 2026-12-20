//! The system's presence check before the vault key unwraps. A click in
//! Sheprd is never presence: the person must answer an authenticator the
//! operating system or a hardware key runs.
//!
//! - **Windows**: Windows Hello (`UserConsentVerifier`), through
//!   PowerShell's WinRT bridge. A cancelled or failed prompt fails closed;
//!   a machine without Hello falls back to a GPG card.
//! - **macOS and Linux**: a GPG card. A random challenge is encrypted to
//!   the card's encryption key and decrypted by `gpg`, whose agent asks for
//!   the card's PIN and, with a touch policy, a touch. Touch ID needs
//!   `LocalAuthentication`, which has no safe Rust binding yet.
//!
//! With none of these, unlocking fails with
//! [`Error::AuthenticatorRequired`]. Every call blocks on a prompt, so it
//! runs on the vault's background worker.
// Unit tests inject a fixed answer; only the readings test here.
#![cfg_attr(test, allow(dead_code))]

use super::{PresenceAuthenticator, check_card_gpg};
use crate::vault::error::{Error, Result};
use secrecy::zeroize::Zeroizing;
use sheprd_credentials::vault::{Presence, UnlockMethod};
use std::{
    io::Write as _,
    process::{Command, Stdio},
};

/// What a confirmed hardware or platform authenticator reports.
const CONFIRMED: Presence = Presence {
    user_present: true,
    hardware_backed: true,
};

/// The operating system's authenticator, as the module docs describe.
pub(crate) struct SystemPresence;

impl PresenceAuthenticator for SystemPresence {
    fn verify(&self, methods: &[UnlockMethod]) -> Result<Presence> {
        #[cfg(windows)]
        match windows_hello() {
            HelloOutcome::Verified => return Ok(CONFIRMED),
            HelloOutcome::Refused => return Err(Error::PresenceDenied),
            HelloOutcome::Unavailable => {}
        }
        card_presence(methods)
    }
}

/// Decrypts a fresh challenge on the GPG card: the enrolled card's key when
/// one is enrolled, else any card-backed key.
fn card_presence(methods: &[UnlockMethod]) -> Result<Presence> {
    let enrolled = methods.iter().find_map(|method| match method {
        UnlockMethod::CardGpg { fingerprint } => Some(fingerprint.as_str()),
        _ => None,
    });
    let card = check_card_gpg(enrolled).map_err(|error| {
        tracing::debug!(%error, "no GPG card for the vault's presence check");
        Error::AuthenticatorRequired
    })?;
    let mut challenge = Zeroizing::new([0u8; 32]);
    getrandom::fill(challenge.as_mut_slice()).map_err(|_| Error::CorruptKey)?;
    let challenge = Zeroizing::new(hex(challenge.as_slice()));
    let recipient = format!("{}!", card.encryption);
    let ciphertext = gpg(
        &[
            "--trust-model",
            "always",
            "--armor",
            "--encrypt",
            "--recipient",
            &recipient,
        ],
        challenge.as_bytes(),
    )?;
    // The agent asks for the card's PIN (and touch) here.
    let opened = Zeroizing::new(gpg(&["--decrypt"], &ciphertext)?);
    if opened.as_slice() != challenge.as_bytes() {
        return Err(Error::PresenceDenied);
    }
    Ok(CONFIRMED)
}

/// Runs `gpg --batch` with `args`, `input` on stdin; its stdout on success.
fn gpg(args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let mut command: Command = sheprd_client::new_command("gpg");
    let mut child = command
        .args(["--batch", "--quiet", "--no-tty"])
        .args(args)
        .env("PATH", sheprd_client::local_path::local_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            tracing::debug!(%error, "gpg did not start for the vault's presence check");
            Error::AuthenticatorRequired
        })?;
    // The challenge is far smaller than a pipe buffer: written whole, then
    // closed so gpg sees its end.
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).map_err(|_| Error::PresenceDenied)?;
    }
    let output = child
        .wait_with_output()
        .map_err(|_| Error::PresenceDenied)?;
    if !output.status.success() {
        return Err(Error::PresenceDenied);
    }
    Ok(output.stdout)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// What Windows Hello answered.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HelloOutcome {
    Verified,
    /// The person cancelled, or the attempts ran out: fail closed.
    Refused,
    /// No Hello here: another authenticator may answer.
    Unavailable,
}

/// Reads `UserConsentVerificationResult` as PowerShell prints it.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn hello_outcome(printed: &str) -> HelloOutcome {
    match printed.trim() {
        "Verified" => HelloOutcome::Verified,
        "DeviceNotPresent" | "NotConfiguredForUser" | "DisabledByPolicy" => {
            HelloOutcome::Unavailable
        }
        // Canceled, RetriesExhausted, DeviceBusy, and anything unknown.
        _ => HelloOutcome::Refused,
    }
}

/// Asks Windows Hello through PowerShell's WinRT bridge. Blocking.
#[cfg(windows)]
fn windows_hello() -> HelloOutcome {
    // i18n: data
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
  $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
  $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
} | Select-Object -First 1
$null = [Windows.Security.Credentials.UI.UserConsentVerifier, Windows.Security.Credentials.UI, ContentType = WindowsRuntime]
$availability = $asTask.MakeGenericMethod([Windows.Security.Credentials.UI.UserConsentVerifierAvailability]).Invoke($null, @([Windows.Security.Credentials.UI.UserConsentVerifier]::CheckAvailabilityAsync()))
$availability.Wait(-1) | Out-Null
if ($availability.Result -ne 'Available') { 'DeviceNotPresent'; exit 0 }
$operation = [Windows.Security.Credentials.UI.UserConsentVerifier]::RequestVerificationAsync('Unlock the Sheprd vault')
$task = $asTask.MakeGenericMethod([Windows.Security.Credentials.UI.UserConsentVerificationResult]).Invoke($null, @($operation))
$task.Wait(-1) | Out-Null
$task.Result.ToString()
"#;
    let output = sheprd_client::new_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            hello_outcome(&String::from_utf8_lossy(&output.stdout))
        }
        Ok(_) | Err(_) => HelloOutcome::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::{HelloOutcome, hello_outcome, hex};

    #[test]
    fn hello_fails_closed_unless_verified() {
        assert_eq!(hello_outcome("Verified\r\n"), HelloOutcome::Verified);
        for refused in ["Canceled", "RetriesExhausted", "DeviceBusy", "", "garbage"] {
            assert_eq!(hello_outcome(refused), HelloOutcome::Refused, "{refused}");
        }
        for missing in [
            "DeviceNotPresent",
            "NotConfiguredForUser",
            "DisabledByPolicy",
        ] {
            assert_eq!(
                hello_outcome(missing),
                HelloOutcome::Unavailable,
                "{missing}"
            );
        }
    }

    #[test]
    fn challenge_hex_is_lowercase_and_padded() {
        assert_eq!(hex(&[0, 1, 0xab, 0xff]), "0001abff");
    }
}
