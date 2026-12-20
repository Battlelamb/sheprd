//! Shared SSH connections for remote commands, probes, bridges, and port
//! forwards. Each canonical SSH identity (resolved host, port, user, keys,
//! proxy, and host-key verification policy) gets at most one foreground master
//! started on first use and private to this process, so concurrent and repeated
//! commands open channels over one authenticated login instead of triggering
//! repeated FIDO/YubiKey prompts or logins.
//!
//! Ownership. A master never outlives this process and never touches the
//! user's own masters:
//! - its control socket is in an owner-only directory this process created;
//! - `ControlPersist=no` keeps it in the foreground as this process's child;
//! - it runs under a `/bin/sh` watchdog that reads a pipe from this process:
//!   when the pipe closes, because the master is stopped or because this
//!   process exits or crashes, the watchdog ends the master.
//!
//! Windows OpenSSH cannot share connections, so there every command connects
//! directly.
use super::HostKeys;
use std::time::{Duration, Instant};

/// Priority class of a channel on a host's shared SSH master. All lanes for
/// one canonical identity share a single authenticated master so a host never
/// prompts for multiple logins; long-lived `Stream` channels are capped below
/// `MAX_CHANNELS` so `Quick` and `Bulk` commands always retain headroom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    /// Small, latency-sensitive commands: Git reads, probes, short scripts.
    Quick,
    /// Commands that move real data, such as uploads and installs.
    Bulk,
    /// Long-lived interactive streams, such as bridges and chats.
    Stream,
}

/// Channels open at once on one master. sshd's default `MaxSessions` is 10;
/// staying at 8 leaves room for control requests and server overhead, and a
/// burst beyond 8 waits for a freed channel instead of opening a fresh login.
#[cfg(unix)]
const MAX_CHANNELS: usize = 8;

/// Maximum concurrent `Lane::Stream` channels on one shared master. Leaving 2
/// channels reserved ensures `Quick` and `Bulk` commands are never starved by
/// long-lived bridges or chat streams.
#[cfg(unix)]
const MAX_STREAM_CHANNELS: usize = 6;

/// How long a master has to connect and authenticate (including a human FIDO
/// touch). OpenSSH's `ConnectTimeout=10` still fails unreachable hosts in 10 s.
#[cfg(unix)]
const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long [`crate::ssh::shared_script_command`] waits for a shared master:
/// matches [`READY_TIMEOUT`] so callers wait out authentication instead of
/// falling back while a handshake or FIDO touch is still in progress.
pub(crate) const SHARED_WAIT: Duration = Duration::from_secs(30);
/// Alias kept for relay hosts, matching [`READY_TIMEOUT`].
pub(crate) const RELAY_SHARED_WAIT: Duration = SHARED_WAIT;
/// After a master fails to start, background commands report the refusal
/// without re-dialing for this long. Each further failure in a row doubles it
/// up to `MAX_BACKOFF`.
#[cfg(unix)]
const BACKOFF: Duration = Duration::from_secs(60);
#[cfg(unix)]
const MAX_BACKOFF: Duration = Duration::from_secs(30 * 60);
/// Shorter master-start backoff for relay hosts: they always authenticate with
/// Sheprd's own key (never an interactive prompt), and chats on a relay host
/// cannot fall back to direct logins.
#[cfg(unix)]
const RELAY_BACKOFF: Duration = Duration::from_secs(10);
/// The longest a relay host that keeps failing waits. Each start dials every
/// relay the host listens on, and those dials share one limit per network
/// address, so hosts that are off must not use it up for hosts that are on.
#[cfg(unix)]
const MAX_RELAY_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// A master with no channels or forwards open for this long is stopped.
#[cfg(unix)]
const IDLE: Duration = Duration::from_secs(600);

/// How long a command waits for its host's shared master.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Wait {
    pub(crate) until: Instant,
    /// Time the host's login spends waiting for its turn to sign in does
    /// not count: with many hosts starting together, a command waiting the
    /// usual time would otherwise run out while its login has not begun.
    pub(crate) turns_excused: bool,
}

impl Wait {
    /// The usual wait from now, its login's turn excused.
    pub(crate) fn usual() -> Self {
        Self {
            until: Instant::now() + SHARED_WAIT,
            turns_excused: true,
        }
    }
}

/// An explicit budget: everything counts against it.
impl From<Instant> for Wait {
    fn from(until: Instant) -> Self {
        Self {
            until,
            turns_excused: false,
        }
    }
}

/// `remote_command` on `target` over the host's shared master (using `target`'s
/// saved [`HostKeys`] choice), with the channel that must stay alive until the
/// child is reaped; or a direct connection only when riding the user's own
/// live master, on Windows, or when local OpenSSH lacks master support.
pub(crate) fn command(
    target: &str,
    remote_command: &str,
    lane: Lane,
    deadline: impl Into<Wait>,
    cancelled: impl Fn() -> bool,
) -> crate::Result<(std::process::Command, Option<Channel>)> {
    command_with_keys(
        target,
        HostKeys::of(target),
        remote_command,
        lane,
        deadline,
        cancelled,
    )
}

/// [`command`] under an explicit [`HostKeys`] verification policy.
pub(crate) fn command_with_keys(
    target: &str,
    host_keys: HostKeys,
    remote_command: &str,
    lane: Lane,
    deadline: impl Into<Wait>,
    cancelled: impl Fn() -> bool,
) -> crate::Result<(std::process::Command, Option<Channel>)> {
    #[cfg(unix)]
    match shared::registry().open_with_keys(target, host_keys, lane, deadline, cancelled) {
        Open::Shared(channel) => {
            let command =
                shared::channel_command(target, host_keys, remote_command, &channel.socket);
            Ok((command, Some(channel)))
        }
        Open::UserMaster | Open::Direct => {
            Ok((super::command_with(target, remote_command, host_keys), None))
        }
        Open::Refused(failure) => Err(super::Error::Refused(failure).into()),
        Open::Cancelled => Err(super::Error::Cancelled.into()),
        Open::Timeout => Err(super::Error::Timeout.into()),
    }
    #[cfg(not(unix))]
    {
        let _ = (lane, deadline, cancelled);
        Ok((super::command_with(target, remote_command, host_keys), None))
    }
}

/// Whether `target`'s commands ride a master of the user's own rather than one
/// of this process's: connecting directly then opens no new login.
pub(crate) fn rides_user_master(target: &str, lane: Lane) -> bool {
    #[cfg(unix)]
    return shared::registry().rides_user_master(target, lane);
    #[cfg(not(unix))]
    {
        let _ = (target, lane);
        false
    }
}

/// A bridge to `session` on `target` is connecting. When it connected before
/// in this process, this is a reconnect, and the network path may have
/// changed (the user's config can pick a LAN or a VPN address), so the host's
/// current masters are retired: commands already on them finish, and the
/// next one starts a new master. A first connect keeps them, so the master a
/// probe or startup read just opened is reused. A direct host's failure backoff
/// is cleared so the connect tries at once; a relay host's holds, since bridges
/// reconnect on their own every few seconds. See [`forget_failures`].
pub(crate) fn bridge_connecting(target: &str, session: &str) {
    // Without masters, every connect may have taken a new path.
    #[cfg(not(unix))]
    let _ = session;
    #[cfg(not(unix))]
    let reconnect = true;
    #[cfg(unix)]
    let reconnect = shared::registry().bridge_connecting(target, session);
    if reconnect {
        next_generation(target);
    }
}

/// How many times `target`'s shared connections were given up for new ones,
/// on a reconnect or a host key change. A long-lived stream opened under an
/// earlier generation may reach the machine the target used to name, so its
/// owner opens new work on a fresh one.
pub(crate) fn generation(target: &str) -> u64 {
    generations()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(target)
        .copied()
        .unwrap_or(0)
}

fn next_generation(target: &str) {
    let mut generations = generations()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let generation = generations.entry(target.to_owned()).or_default();
    *generation = generation.wrapping_add(1);
}

/// Each target's generation; bounded by the saved hosts.
fn generations() -> &'static std::sync::Mutex<std::collections::HashMap<String, u64>> {
    static GENERATIONS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, u64>>,
    > = std::sync::OnceLock::new();
    GENERATIONS.get_or_init(Default::default)
}

/// A bridge to `target` connected, proving SSH works now. Clears any start
/// backoff so commands and chats do not wait out an earlier outage once the
/// host is reachable again.
pub(crate) fn bridge_connected(target: &str) {
    #[cfg(unix)]
    shared::registry().bridge_connected(target);
    #[cfg(not(unix))]
    let _ = target;
}

/// Clears `target`'s start backoff before a connect with a new reason to work:
/// the user asked for it, or the network came back. Only takes a lock, so the
/// UI thread may call it.
pub fn forget_failures(target: &str) {
    #[cfg(unix)]
    shared::registry().forget_failures(target);
    #[cfg(not(unix))]
    let _ = target;
}

/// Clears any failure backoff for `(target, host_keys)` ahead of an explicit
/// user-initiated probe while keeping any live master intact.
pub(crate) fn clear_failure(target: &str, host_keys: HostKeys) {
    #[cfg(unix)]
    shared::registry().clear_failure(target, host_keys);
    #[cfg(not(unix))]
    let _ = (target, host_keys);
}

/// Whether `target`'s host key is checked has changed, so its masters, opened
/// under the old choice, take no new channels; the next command starts a
/// master that follows the new one.
pub(crate) fn host_keys_changed(target: &str) {
    next_generation(target);
    #[cfg(unix)]
    {
        shared::registry().retire(target);
        shared::registry().bridge_connected(target);
    }
    #[cfg(not(unix))]
    let _ = target;
}

/// A forward lease on `target`'s shared master, starting one if none is up.
#[cfg(unix)]
pub(crate) fn open_forward(
    target: &str,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> OpenForward {
    shared::registry().open_forward(target, deadline, cancelled)
}

#[cfg(unix)]
pub(crate) use shared::{Channel, ForwardLease, Open, OpenForward};

/// No master exists on this platform, so no channel is ever handed out.
#[cfg(not(unix))]
#[derive(Debug)]
pub(crate) enum Channel {}

#[cfg(unix)]
mod identity;
#[cfg(unix)]
mod shared;
