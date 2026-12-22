//! Local desktop key export (`desktop-keys`) and relay record saving
//! (`desktop-save`) for adding a host discovered via another connected host.
//! Private keys never leave this process; only public keys are printed.

use super::{Error, Keys, Result, files, keys::ssh_public_key, pair::state_dir, record::Record};
use crate::control::desktop::{DesktopEnrolled, DesktopKeys, DesktopSaved};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use p256::ecdsa::SigningKey;
use sheprd_client::relay_host::{self, host_name};
use sheprd_relay::{Endpoint, RouteId, client};
use std::{
    io::{self, Read as _},
    path::Path,
    process::ExitCode,
};

/// Largest `DesktopEnrolled` payload accepted on stdin.
const MAX_INPUT: u64 = 64 * 1024;
/// Maximum number of relays accepted in a saved record.
const MAX_RELAYS: usize = 16;
/// Maximum number of SSH host keys accepted in a saved record.
const MAX_HOST_KEYS: usize = 8;

/// Loads or creates this computer's desktop keys and returns their public
/// halves, plus this computer's own relay host id if a route key already
/// exists in `state_dir`. Blocking.
pub(crate) fn keys(dir: &Path) -> Result<DesktopKeys> {
    let keys = Keys::load_or_create(dir)?;
    let ssh_key = ssh_public_key(dir)?;
    let dial = URL_SAFE_NO_PAD.encode(client::public(&keys.dial));
    let tunnel = URL_SAFE_NO_PAD.encode(keys.tunnel.identity().x25519());
    let self_route_id = existing_route_id(dir);
    Ok(DesktopKeys {
        dial,
        tunnel,
        ssh_key,
        self_route_id,
    })
}

/// Reads this computer's existing relay route key without creating one, and
/// returns its 16-hex-char host id (`r-ID.sheprd.invalid`).
fn existing_route_id(dir: &Path) -> Option<String> {
    let bytes = files::read_bounded(&dir.join("relay").join("route-key.bin"), 64).ok()??;
    let key = SigningKey::from_slice(&bytes).ok()?;
    let route = client::route(&key);
    Some(
        route.as_bytes()[..relay_host::ID_LEN / 2]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// Validates `enrolled` and saves its relay record and SSH host keys under
/// `dir`. Returns the `USER@r-ID.sheprd.invalid` target and label. Blocking.
pub(crate) fn save(dir: &Path, enrolled: &DesktopEnrolled) -> Result<DesktopSaved> {
    if !crate::ssh_access::valid_user(&enrolled.user) {
        return Err(Error::RecordFormat);
    }
    if enrolled.relays.is_empty()
        || enrolled.relays.len() > MAX_RELAYS
        || !enrolled
            .relays
            .iter()
            .all(|relay| Endpoint::parse(relay).is_ok())
    {
        return Err(Error::RelayInfo);
    }
    if enrolled.host_keys.is_empty()
        || enrolled.host_keys.len() > MAX_HOST_KEYS
        || !enrolled.host_keys.iter().all(|key| valid_host_key(key))
    {
        return Err(Error::RecordFormat);
    }
    if RouteId::parse(&enrolled.route).is_none() {
        return Err(Error::RelayInfo);
    }
    let record = Record {
        computer: clean_computer(&enrolled.computer),
        identity: enrolled.identity.clone(),
        relays: enrolled.relays.clone(),
        route: enrolled.route.clone(),
        fleet: false,
        host: None,
        opening: false,
        direct: Vec::new(),
    };
    let _ = record.tunnel_identity()?;
    let id = record.save(dir, &enrolled.host_keys)?;
    Ok(DesktopSaved {
        target: format!("{}@{}", enrolled.user, host_name(&id)),
        label: record.computer,
    })
}

fn valid_host_key(line: &str) -> bool {
    if line.len() > 16 * 1024 || line.chars().any(char::is_control) {
        return false;
    }
    let mut parts = line.split_ascii_whitespace();
    let (Some(kind), Some(blob), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    (kind.starts_with("ssh-") || kind.starts_with("ecdsa-")) && STANDARD.decode(blob).is_ok()
}

fn clean_computer(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Runs `desktop-keys`: prints [`DesktopKeys`] as JSON on stdout.
pub fn run_keys(given: Option<&Path>) -> ExitCode {
    let Some(dir) = state_dir(given) else {
        eprintln!("desktop-keys: this computer has no state directory");
        return ExitCode::from(2);
    };
    match keys(&dir)
        .and_then(|value| serde_json::to_string(&value).map_err(|_| Error::RecordFormat))
    {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("desktop-keys: {}", super::chain(&error));
            ExitCode::FAILURE
        }
    }
}

/// Runs `desktop-save`: reads [`DesktopEnrolled`] JSON from stdin, writes
/// the relay record and known hosts file, and prints [`DesktopSaved`] JSON.
pub fn run_save(given: Option<&Path>) -> ExitCode {
    let Some(dir) = state_dir(given) else {
        eprintln!("desktop-save: this computer has no state directory");
        return ExitCode::from(2);
    };
    let result = (|| -> Result<String> {
        let mut text = String::new();
        io::stdin()
            .take(MAX_INPUT)
            .read_to_string(&mut text)
            .map_err(|_| Error::RecordFormat)?;
        let enrolled: DesktopEnrolled =
            serde_json::from_str(&text).map_err(|_| Error::RecordFormat)?;
        let saved = save(&dir, &enrolled)?;
        serde_json::to_string(&saved).map_err(|_| Error::RecordFormat)
    })();
    match result {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("desktop-save: {}", super::chain(&error));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
