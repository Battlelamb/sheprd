//! The unlock window and a revealed value, with the clock passed in so
//! tests drive time. Neither ever touches disk.

use secrecy::SecretString;
use sheprd_credentials::vault::{LockEvent, UnlockDuration, UnlockMethod, UnlockSession, VaultKey};
use std::time::{Duration, Instant};

/// How long a revealed value stays on screen.
pub(crate) const REVEAL_FOR: Duration = Duration::from_secs(30);

/// The vault key held for an "Allow for 10 minutes" window. A "Just this
/// once" unlock never lands here: its key serves the one action and drops.
#[derive(Debug, Default)]
pub(crate) struct Lock {
    session: Option<UnlockSession>,
}

impl Lock {
    /// Keeps `key` for `duration`; a one-time key is not kept.
    pub(crate) fn grant(&mut self, key: VaultKey, duration: UnlockDuration, now: Instant) {
        self.session = match duration {
            UnlockDuration::JustOnce => None,
            UnlockDuration::TenMinutes => Some(UnlockSession::new(
                key,
                duration,
                UnlockMethod::PlatformKeyring,
                now,
            )),
        };
    }

    /// A copy of the window's key for one action, while it lasts. A
    /// window that ran out is wiped here.
    pub(crate) fn key(&mut self, now: Instant) -> Option<VaultKey> {
        let session = self.session.as_mut()?;
        match session.with_key(now, VaultKey::clone) {
            Ok(key) => Some(key),
            Err(_) => {
                self.session = None;
                None
            }
        }
    }

    pub(crate) fn is_unlocked(&self, now: Instant) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.is_unlocked(now))
    }

    /// Whole seconds left, rounded up, for the countdown pill.
    pub(crate) fn remaining_secs(&self, now: Instant) -> Option<u64> {
        let left = self.session.as_ref()?.remaining(now)?;
        Some(left.as_secs() + u64::from(left.subsec_nanos() > 0))
    }

    /// Wipes the key if the window ran out: true when it did.
    pub(crate) fn expire(&mut self, now: Instant) -> bool {
        if self.session.is_some() && !self.is_unlocked(now) {
            self.lock_now();
            return true;
        }
        false
    }

    /// "Lock now".
    pub(crate) fn lock_now(&mut self) {
        if let Some(mut session) = self.session.take() {
            session.lock_now();
        }
    }

    /// Ends the window on `event`: true when it was open.
    pub(crate) fn on_lock_event(&mut self, event: &LockEvent) -> bool {
        let ended = self
            .session
            .as_mut()
            .is_some_and(|session| session.on_lock_event(event));
        if ended {
            self.session = None;
        }
        ended
    }
}

/// A value shown in Settings until `until`.
pub(crate) struct Revealed {
    pub(crate) name: String,
    pub(crate) value: SecretString,
    until: Instant,
}

impl Revealed {
    pub(crate) fn new(name: String, value: SecretString, now: Instant) -> Self {
        Self {
            name,
            value,
            until: now + REVEAL_FOR,
        }
    }

    pub(crate) fn visible(&self, now: Instant) -> bool {
        now < self.until
    }

    /// Whole seconds before it hides.
    pub(crate) fn remaining_secs(&self, now: Instant) -> u64 {
        let left = self.until.saturating_duration_since(now);
        left.as_secs() + u64::from(left.subsec_nanos() > 0)
    }
}

impl std::fmt::Debug for Revealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Revealed")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}
