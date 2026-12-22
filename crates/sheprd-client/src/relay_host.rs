//! SSH machines reached only through a relay: another computer's Sheprd
//! added over Bluetooth from another network (`docs/relay-plan.md`, Adding
//! a nearby Sheprd from another network).
//!
//! Such a machine is saved as `USER@r-ID.sheprd.invalid`. `.invalid` never
//! resolves (RFC 2606), so nothing but the relay can carry it: every `ssh`
//! this crate starts for such a target gets a `ProxyCommand` that runs
//! `sheprd-remote-control relay-connect`, the identity and known hosts
//! file pairing made, and strict host key checking. The user's
//! `~/.ssh/config` is never edited, and options given on the command line
//! come before it. Reading the proxy never blocks on I/O, so command
//! builders stay safe on the UI thread.
//!
//! The same machine on this computer's local network is also reachable as
//! `USER@d-ID.sheprd.invalid`: `relay-connect` runs the same tunnel over a
//! direct TCP connection to the addresses its signed fleet record lists,
//! never through a relay, and `ssh` checks the same pinned host keys, as
//! `HostKeyAlias` names the relay host's.

use std::{
    path::{Path, PathBuf},
    sync::{PoisonError, RwLock},
    time::Duration,
};

/// The reserved domain relay machines are named under.
pub const DOMAIN: &str = "sheprd.invalid";
/// Hex digits in a machine's id: the start of its route.
pub const ID_LEN: usize = 16;
/// The folder, in the remote control state directory, pairing keeps a
/// desktop's keys, known hosts, and machine records in.
pub const DIRECTORY: &str = "desktop";
/// The SSH key this computer logs in to relay machines with.
pub const IDENTITY: &str = "id_ed25519";
/// The folder of host keys pairing learned: one file per machine, named
/// for its host name, so two pairings finishing at once never write the
/// same file.
pub const KNOWN_HOSTS: &str = "known_hosts.d";
/// How long `ssh` waits for a relay machine's SSH banner. Through a
/// `ProxyCommand`, OpenSSH's `ConnectTimeout` bounds that wait, which
/// starts as the proxy does: `relay-connect` must open the tunnel, through
/// whichever relay answers, early enough for the banner to cross it. It
/// replaces the 10 seconds a direct connection gets.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// The program and state directory `relay-connect` runs with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelayProxy {
    /// `sheprd-remote-control`, beside the app.
    pub program: PathBuf,
    /// The remote control state directory holding [`DIRECTORY`].
    pub state_dir: PathBuf,
}

static PROXY: RwLock<Option<RelayProxy>> = RwLock::new(None);

/// Lets `ssh` reach relay machines through `proxy`; `None` leaves them
/// unreachable, as `.invalid` never resolves.
pub fn set_relay_proxy(proxy: Option<RelayProxy>) {
    *PROXY.write().unwrap_or_else(PoisonError::into_inner) = proxy;
}

/// The currently configured relay proxy, if any.
pub(crate) fn current_proxy() -> Option<RelayProxy> {
    PROXY.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The host name of the machine `id`.
#[must_use]
pub fn host_name(id: &str) -> String {
    format!("r-{id}.{DOMAIN}")
}

/// The host name of the machine `id` reached directly, on the local network.
#[must_use]
pub fn direct_host_name(id: &str) -> String {
    format!("d-{id}.{DOMAIN}")
}

/// The id in a relay machine's host name, `r-ID.sheprd.invalid`.
#[must_use]
pub fn host_id(host: &str) -> Option<&str> {
    prefixed_id(host, "r-")
}

/// The id in a direct machine's host name, `d-ID.sheprd.invalid`.
#[must_use]
pub fn direct_id(host: &str) -> Option<&str> {
    prefixed_id(host, "d-")
}

fn prefixed_id<'a>(host: &'a str, prefix: &str) -> Option<&'a str> {
    let id = host
        .strip_suffix(DOMAIN)?
        .strip_suffix('.')?
        .strip_prefix(prefix)?;
    let valid = id.len() == ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    valid.then_some(id)
}

/// The host part of an SSH target: `[ssh://][USER@]HOST[:PORT]`.
fn target_host(target: &str) -> &str {
    let authority = target.strip_prefix("ssh://").unwrap_or(target);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    host.split_once(':').map_or(host, |(host, _)| host)
}

/// Whether `target` names a relay machine.
#[must_use]
pub fn is_relay_target(target: &str) -> bool {
    host_id(target_host(target)).is_some()
}

/// Whether `target` names a machine reached directly, `d-ID.sheprd.invalid`.
#[must_use]
pub fn is_direct_target(target: &str) -> bool {
    direct_id(target_host(target)).is_some()
}

/// Whether `target` reaches its machine through `relay-connect`'s tunnel,
/// over a relay or directly: the machine's daemon carries the session, so
/// restarting it ends the connection.
#[must_use]
pub fn is_tunneled_target(target: &str) -> bool {
    is_relay_target(target) || is_direct_target(target)
}

/// The relay target for the same machine and user as the direct `target`.
#[must_use]
pub fn relay_target_for_direct(target: &str) -> Option<String> {
    let id = direct_id(target_host(target))?;
    let host = host_name(id);
    let authority = target.strip_prefix("ssh://").unwrap_or(target);
    Some(match authority.rsplit_once('@') {
        Some((user, _)) => format!("{user}@{host}"),
        None => host,
    })
}

/// The direct target for the same machine and user as the relay `target`.
#[must_use]
pub fn direct_target_for_relay(target: &str) -> Option<String> {
    let id = host_id(target_host(target))?;
    let host = direct_host_name(id);
    let authority = target.strip_prefix("ssh://").unwrap_or(target);
    Some(match authority.rsplit_once('@') {
        Some((user, _)) => format!("{user}@{host}"),
        None => host,
    })
}

/// The file holding the host keys of the machine named `host`.
#[must_use]
pub fn known_hosts(state_dir: &Path, host: &str) -> PathBuf {
    directory(state_dir).join(KNOWN_HOSTS).join(host)
}

/// The folder pairing keeps its files in, under `state_dir`.
#[must_use]
pub fn directory(state_dir: &Path) -> PathBuf {
    state_dir.join(DIRECTORY)
}

/// Options placed before every other for `target`, which they override:
/// none unless it names a relay machine and a proxy is set.
pub(crate) fn options(target: &str) -> Vec<String> {
    let host = target_host(target);
    let direct = direct_id(host);
    if host_id(host).is_none() && direct.is_none() {
        return Vec::new();
    }
    let proxy = PROXY.read().unwrap_or_else(PoisonError::into_inner);
    let Some(proxy) = proxy.as_ref() else {
        return Vec::new();
    };
    proxy_options(proxy, direct).unwrap_or_default()
}

/// The options for `proxy`; `None` when a path cannot be written safely in
/// an SSH option. A machine reached directly, `direct` its id, is checked
/// against the host keys kept for its relay name, which it goes by.
fn proxy_options(proxy: &RelayProxy, direct: Option<&str>) -> Option<Vec<String>> {
    let directory = directory(&proxy.state_dir);
    let program = quoted(&proxy.program)?;
    let state_dir = quoted(&proxy.state_dir)?;
    let identity = quoted(&directory.join(IDENTITY))?;
    let folder = quoted(&directory.join(KNOWN_HOSTS))?;
    let (known_hosts, alias) = match direct {
        Some(id) => {
            let relay = host_name(id);
            (
                format!("{}/{relay}\"", folder.strip_suffix('"')?),
                Some(format!("HostKeyAlias={relay}")),
            )
        }
        // `%h` is OpenSSH's token for the host name, added after quoting
        // so it is not escaped as the path's own `%` signs are.
        None => (format!("{}/%h\"", folder.strip_suffix('"')?), None),
    };
    Some(
        alias
            .into_iter()
            .chain([
                format!("ProxyCommand={program} relay-connect --state-dir {state_dir} %h"),
                format!("IdentityFile={identity}"),
                "IdentitiesOnly=yes".to_owned(),
                // The pairing key is a file of Sheprd's own: never offered to,
                // nor added to, the user's agent, which `AddKeysToAgent yes`
                // would do, and an agent such as gpg-agent asks a passphrase
                // to keep it.
                "IdentityAgent=none".to_owned(),
                "AddKeysToAgent=no".to_owned(),
                format!("UserKnownHostsFile={known_hosts}"),
                "GlobalKnownHostsFile=/dev/null".to_owned(),
                "StrictHostKeyChecking=yes".to_owned(),
                "CheckHostIP=no".to_owned(),
                "ProxyJump=none".to_owned(),
                format!("ConnectTimeout={}", CONNECT_TIMEOUT.as_secs()),
                // With a `ControlPath` and `ControlPersist` from the user's
                // config, OpenSSH sends the proxy's stderr to /dev/null, which
                // loses the relay's ban line (`sheprd_relay::ban::LINE_PREFIX`).
                // The app never starts a master (`ControlMaster=no`), so this
                // changes nothing else; an existing master is still used.
                "ControlPersist=no".to_owned(),
            ])
            .flat_map(|option| ["-o".to_owned(), option])
            .collect(),
    )
}

/// `path` in double quotes for an SSH option: OpenSSH splits on spaces and
/// expands `%` tokens even in a command line argument, and runs
/// `ProxyCommand` through the shell, so what the shell expands inside
/// double quotes is refused too.
pub(crate) fn quoted(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if !path.is_absolute() || text.contains(['"', '\n', '\r', '\0', '$', '`', '\\']) {
        return None;
    }
    Some(format!("\"{}\"", text.replace('%', "%%")))
}

#[cfg(test)]
mod tests;
