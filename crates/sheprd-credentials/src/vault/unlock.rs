//! Unlocking a desktop vault (`docs/mobile-secret-vault-plan.md`, Unlocking
//! a desktop vault). Each enrolled method wraps the same vault key under a
//! key derived from what that method returns after presence (a Touch ID
//! keychain item, a Windows Hello signature, a FIDO2 `hmac-secret`, a GPG
//! card's decryption, a paired phone's answer), so removing one method
//! leaves the others working. An unlock lasts for one action or a ten
//! minute window, which ends early on any lock event.

use super::{
    Error, Result,
    seal::{VaultKey, open_bytes, seal_random},
    xwing::derive,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    time::{Duration, Instant},
};

/// How long an "Allow for 10 minutes" window lasts.
pub const UNLOCK_WINDOW: Duration = Duration::from_secs(10 * 60);
const WRAP_INFO: &str = "sheprd.vault.unlock.v1";

/// How long an unlock lasts, chosen at the moment of unlocking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnlockDuration {
    /// The key is used for the action that asked and dropped.
    #[default]
    JustOnce,
    /// The key stays in memory for [`UNLOCK_WINDOW`].
    TenMinutes,
}

/// A way to unlock the vault, each wrapping the same vault key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnlockMethod {
    TouchId,
    WindowsHello,
    Fido2 { credential_id: String },
    CardGpg { fingerprint: String },
    PairedPhone { device_id: String },
    PlatformKeyring,
}

impl UnlockMethod {
    fn label(&self) -> String {
        match self {
            Self::TouchId => "touch_id".to_owned(),
            Self::WindowsHello => "windows_hello".to_owned(),
            Self::Fido2 { credential_id } => format!("fido2:{credential_id}"),
            Self::CardGpg { fingerprint } => format!("card_gpg:{fingerprint}"),
            Self::PairedPhone { device_id } => format!("paired_phone:{device_id}"),
            Self::PlatformKeyring => "platform_keyring".to_owned(),
        }
    }

    /// FIDO2 and GPG secrets come from a hardware key; the others from a
    /// platform authenticator or a phone that checks presence itself. The
    /// platform keyring's secret is software, readable by any process of
    /// the user's, so it opens only after a hardware-backed check (a GPG
    /// card, or Windows Hello) confirms the person is there.
    fn needs_hardware(&self) -> bool {
        matches!(
            self,
            Self::Fido2 { .. } | Self::CardGpg { .. } | Self::PlatformKeyring
        )
    }
}

/// What the authenticator reported about the unlock that produced the
/// method's secret.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Presence {
    /// A biometric, a touch, or a phone's approval was given.
    pub user_present: bool,
    /// The secret lives on a hardware token (a smartcard or FIDO2 key),
    /// not in a software keyring.
    pub hardware_backed: bool,
}

impl Presence {
    fn check(self, method: &UnlockMethod) -> Result<()> {
        if !self.user_present || (method.needs_hardware() && !self.hardware_backed) {
            return Err(Error::HardwarePresenceRequired);
        }
        Ok(())
    }
}

/// The vault key wrapped for one method: a random salt and the sealed key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedKey {
    pub method: UnlockMethod,
    /// Standard base64 of the HKDF salt.
    pub salt: String,
    /// Standard base64 of `nonce || AES-256-GCM(vault key) || tag`.
    pub sealed: String,
}

/// Every method enrolled on this desktop.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyWrappers {
    pub wrappers: Vec<WrappedKey>,
}

impl KeyWrappers {
    /// Wraps `key` for `method` with the secret it returned, replacing an
    /// earlier wrapper for the same method. Refuses a secret obtained
    /// without presence, or a FIDO2 or GPG secret from software alone.
    pub fn wrap(
        &mut self,
        key: &VaultKey,
        method: UnlockMethod,
        secret: &[u8],
        presence: Presence,
    ) -> Result<()> {
        presence.check(&method)?;
        let mut salt = [0; 32];
        getrandom::fill(&mut salt).map_err(Error::Random)?;
        let info = info(&method);
        let wrap = derive(&salt, secret, info.as_bytes())?;
        let sealed = seal_random(&wrap, info.as_bytes(), key.expose())?;
        self.wrappers.retain(|w| w.method != method);
        self.wrappers.push(WrappedKey {
            method,
            salt: STANDARD.encode(salt),
            sealed: STANDARD.encode(sealed),
        });
        Ok(())
    }

    /// The vault key, from `method`'s secret.
    pub fn unwrap(
        &self,
        method: &UnlockMethod,
        secret: &[u8],
        presence: Presence,
    ) -> Result<VaultKey> {
        presence.check(method)?;
        let wrapped = self
            .wrappers
            .iter()
            .find(|w| w.method == *method)
            .ok_or(Error::UnknownUnlockMethod)?;
        let salt = STANDARD.decode(&wrapped.salt).map_err(Error::Encoding)?;
        let sealed = STANDARD.decode(&wrapped.sealed).map_err(Error::Encoding)?;
        let info = info(method);
        let wrap = derive(&salt, secret, info.as_bytes())?;
        let key = open_bytes(&wrap, info.as_bytes(), &sealed)?;
        VaultKey::from_slice(&key)
    }

    /// Removes `method`'s wrapper; the others still unlock.
    pub fn remove(&mut self, method: &UnlockMethod) -> bool {
        let before = self.wrappers.len();
        self.wrappers.retain(|w| w.method != *method);
        self.wrappers.len() != before
    }
}

fn info(method: &UnlockMethod) -> String {
    format!("{WRAP_INFO}\0{}", method.label())
}

/// Something that ends an unlock window early.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockEvent {
    ScreenLocked,
    Sleep,
    UserSwitched,
    /// A paired phone was removed; ends a window only that phone granted.
    PhoneRemoved {
        device_id: String,
    },
    Quit,
}

/// The vault key held in memory for one action or one window. Never
/// written; zeroized when it ends.
pub struct UnlockSession {
    key: Option<VaultKey>,
    duration: UnlockDuration,
    deadline: Instant,
    grantor: UnlockMethod,
}

impl fmt::Debug for UnlockSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnlockSession")
            .field("unlocked", &self.key.is_some())
            .field("duration", &self.duration)
            .field("grantor", &self.grantor)
            .finish_non_exhaustive()
    }
}

impl UnlockSession {
    #[must_use]
    pub fn new(
        key: VaultKey,
        duration: UnlockDuration,
        grantor: UnlockMethod,
        now: Instant,
    ) -> Self {
        let deadline = match duration {
            UnlockDuration::JustOnce => now,
            UnlockDuration::TenMinutes => now + UNLOCK_WINDOW,
        };
        Self {
            key: Some(key),
            duration,
            deadline,
            grantor,
        }
    }

    /// Runs `action` with the key. A one-time unlock locks after it; a
    /// window that has run out locks and refuses.
    pub fn with_key<R>(&mut self, now: Instant, action: impl FnOnce(&VaultKey) -> R) -> Result<R> {
        if self.duration == UnlockDuration::TenMinutes && now >= self.deadline {
            self.lock_now();
        }
        let key = self.key.as_ref().ok_or(Error::Locked)?;
        let result = action(key);
        if self.duration == UnlockDuration::JustOnce {
            self.lock_now();
        }
        Ok(result)
    }

    /// The time left, for the status bar countdown; `None` once locked.
    #[must_use]
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.key.as_ref()?;
        match self.duration {
            UnlockDuration::JustOnce => Some(Duration::ZERO),
            UnlockDuration::TenMinutes => self
                .deadline
                .checked_duration_since(now)
                .filter(|d| !d.is_zero()),
        }
    }

    #[must_use]
    pub fn is_unlocked(&self, now: Instant) -> bool {
        self.remaining(now).is_some()
    }

    #[must_use]
    pub fn grantor(&self) -> &UnlockMethod {
        &self.grantor
    }

    /// "Lock now": drops and wipes the key.
    pub fn lock_now(&mut self) {
        self.key = None;
    }

    /// Locks on `event`: true when this session locked.
    pub fn on_lock_event(&mut self, event: &LockEvent) -> bool {
        if self.key.is_none() {
            return false;
        }
        let ends = match event {
            LockEvent::PhoneRemoved { device_id } => {
                matches!(&self.grantor, UnlockMethod::PairedPhone { device_id: granted } if granted == device_id)
            }
            LockEvent::ScreenLocked
            | LockEvent::Sleep
            | LockEvent::UserSwitched
            | LockEvent::Quit => true,
        };
        if ends {
            self.lock_now();
        }
        ends
    }
}
