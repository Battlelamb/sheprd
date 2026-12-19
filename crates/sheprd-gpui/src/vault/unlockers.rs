//! Unlock methods beyond the keyring (`docs/mobile-secret-vault-plan.md`,
//! Unlocking a desktop vault).
//!
//! **A paired phone.** Enrolling makes a random secret, wraps the vault key
//! under it like any method, and seals the secret to the phone's X-Wing
//! vault key in a sync-v1 envelope from this computer. Unlocking sends
//! that envelope through the tunnel; after Face ID or a fingerprint the
//! phone opens it and returns the secret, and the vault key is unwrapped
//! in memory only. The envelope alone opens nothing here.
//!
//! **A GPG card.** Only a GPG key whose secret part is on a smartcard or a
//! security key may enroll: `gpg --with-colons --list-secret-keys` must show
//! a card serial on it. A software key reduces to a passphrase and is
//! refused.
//!
//! **Presence.** Before any method's secret unwraps the vault key, a
//! [`PresenceAuthenticator`] asks the person to prove they are here; the
//! system one is in [`presence`].

mod presence;

use super::error::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::zeroize::Zeroizing;
use sheprd_credentials::vault::{
    CredentialOrigin, EntryUpdate, Envelope, KeyWrappers, Presence, Recipient, Scope, Sender,
    SyncMode, SyncPayload, SyncValue, UnlockMethod, UpdateBody, VaultKey, Version, XWingPublicKey,
    XWingSecretKey, open_update, seal_update,
};

// Unit tests never ask the system; production installs it.
#[cfg_attr(test, allow(unused_imports))]
pub(crate) use presence::SystemPresence;

/// Confirms the person is at this computer before the vault key unwraps.
/// Blocking: it waits on a biometric, PIN, or touch prompt.
pub(crate) trait PresenceAuthenticator: Send + Sync {
    /// What the authenticator confirmed, given the enrolled `methods`; an
    /// error when the person refused or no authenticator can ask.
    fn verify(&self, methods: &[UnlockMethod]) -> Result<Presence>;
}

/// A fixed answer, for tests.
#[cfg(test)]
pub(crate) struct TestPresence {
    answer: Option<Presence>,
    calls: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl TestPresence {
    /// A hardware-backed approval every time.
    pub(crate) fn granted() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            answer: Some(Presence {
                user_present: true,
                hardware_backed: true,
            }),
            calls: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// No authenticator answers.
    pub(crate) fn denied() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            answer: None,
            calls: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// Answers `presence` as reported, for software-only authenticators.
    pub(crate) fn reporting(presence: Presence) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            answer: Some(presence),
            calls: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
impl PresenceAuthenticator for TestPresence {
    fn verify(&self, _: &[UnlockMethod]) -> Result<Presence> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.answer.ok_or(Error::AuthenticatorRequired)
    }
}

/// The name the phone sees in the unlock request's one update.
pub(crate) const PHONE_UNLOCK_NAME: &str = "SHEPRD_VAULT_UNLOCK";

/// A phone answers with what it opened: it said yes in person.
const PHONE_PRESENCE: Presence = Presence {
    user_present: true,
    hardware_backed: false,
};

/// The entry id of `desktop`'s unlock request, never a real entry.
fn unlock_entry_id(desktop: &str) -> String {
    format!("sheprd-unlock-{desktop}")
}

/// Enrolls the phone `phone_id`: wraps `key` for it in `wrappers` and
/// returns the request it opens to unlock, sealed to `phone_public` from
/// `desktop`.
pub(crate) fn enroll_paired_phone(
    wrappers: &mut KeyWrappers,
    key: &VaultKey,
    desktop: &Sender<'_>,
    phone_id: &str,
    phone_public: &XWingPublicKey,
) -> Result<Envelope> {
    let mut secret = Zeroizing::new([0u8; 32]);
    getrandom::fill(secret.as_mut_slice()).map_err(|_| Error::CorruptKey)?;
    let method = UnlockMethod::PairedPhone {
        device_id: phone_id.to_owned(),
    };
    let payload = SyncPayload {
        entries: vec![EntryUpdate {
            entry_id: unlock_entry_id(desktop.member_id),
            version: Version {
                counter: 1,
                member: desktop.member_id.to_owned(),
            },
            parent: None,
            body: UpdateBody::Upsert {
                name: PHONE_UNLOCK_NAME.to_owned(),
                label: String::new(),
                note: String::new(),
                scope: Scope::only(desktop.member_id),
                default_destination: None,
                origin: CredentialOrigin::default(),
                // Never merged into anyone's vault.
                sync: SyncMode::LocalOnly,
                value: SyncValue::new(Zeroizing::new(STANDARD.encode(*secret))),
            },
        }],
        ..SyncPayload::default()
    };
    let envelope = seal_update(
        desktop,
        1,
        &[Recipient {
            member_id: phone_id,
            public: phone_public,
        }],
        &payload,
    )?;
    wrappers.wrap(key, method, secret.as_slice(), PHONE_PRESENCE)?;
    Ok(envelope)
}

/// What the phone does after its biometric: opens the request from the
/// desktop whose vault key is `desktop_public`, and returns the secret.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn answer_unlock_request(
    request: &Envelope,
    phone_id: &str,
    phone_secret: &XWingSecretKey,
    desktop_public: &XWingPublicKey,
) -> Result<Zeroizing<Vec<u8>>> {
    let payload = open_update(request, phone_id, phone_secret, desktop_public)?;
    let [update] = payload.entries.as_slice() else {
        return Err(Error::CorruptKey);
    };
    match &update.body {
        UpdateBody::Upsert { name, value, .. }
            if name == PHONE_UNLOCK_NAME && update.entry_id == unlock_entry_id(&request.sender) =>
        {
            STANDARD
                .decode(value.expose())
                .map(Zeroizing::new)
                .map_err(|_| Error::CorruptKey)
        }
        _ => Err(Error::CorruptKey),
    }
}

/// The vault key, from the secret the phone `phone_id` returned. The
/// tunnel's unlock exchange calls it with the phone's answer.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn unlock_with_phone(
    wrappers: &KeyWrappers,
    phone_id: &str,
    answer: &[u8],
) -> Result<VaultKey> {
    let method = UnlockMethod::PairedPhone {
        device_id: phone_id.to_owned(),
    };
    if !wrappers
        .wrappers
        .iter()
        .any(|wrapped| wrapped.method == method)
    {
        return Err(Error::NotEnrolled {
            device_id: phone_id.to_owned(),
        });
    }
    Ok(wrappers.unwrap(&method, answer, PHONE_PRESENCE)?)
}

/// A GPG key whose secret part is on a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CardKey {
    /// The primary key's fingerprint, which enrolls as the method.
    pub(crate) fingerprint: String,
    /// The encryption subkey's (or key's) fingerprint.
    pub(crate) encryption: String,
    /// The card's serial number.
    pub(crate) serial: String,
}

/// One `sec` or `ssb` record and the `fpr` after it.
struct Record {
    capabilities: String,
    token: String,
    fingerprint: String,
    primary: String,
}

impl Record {
    fn encrypts(&self) -> bool {
        self.capabilities.contains('e')
    }

    /// GnuPG writes `+` for a secret held on disk and `#` for a stub; a
    /// card's serial otherwise.
    fn on_card(&self) -> bool {
        !self.token.is_empty() && self.token != "+" && self.token != "#"
    }
}

/// Finds the card-backed encryption key in `listing` (the output of
/// `gpg --with-colons --list-secret-keys`), matching `fingerprint` against
/// the primary key or the subkey when given.
pub(crate) fn card_gpg_key(listing: &str, fingerprint: Option<&str>) -> Result<CardKey> {
    let mut records: Vec<Record> = Vec::new();
    let mut primary = String::new();
    let mut awaiting = false;
    for line in listing.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        match fields.first().copied() {
            Some(kind @ ("sec" | "ssb")) => {
                if kind == "sec" {
                    primary.clear();
                }
                records.push(Record {
                    capabilities: fields.get(11).copied().unwrap_or_default().to_owned(),
                    token: fields.get(14).copied().unwrap_or_default().to_owned(),
                    fingerprint: String::new(),
                    primary: primary.clone(),
                });
                awaiting = true;
            }
            Some("fpr") if awaiting => {
                let fpr = fields
                    .get(9)
                    .copied()
                    .unwrap_or_default()
                    .to_ascii_uppercase();
                if let Some(record) = records.last_mut() {
                    if record.primary.is_empty() {
                        primary = fpr.clone();
                        record.primary = fpr.clone();
                    }
                    record.fingerprint = fpr;
                }
                awaiting = false;
            }
            _ => {}
        }
    }
    let wanted = fingerprint.map(|fpr| fpr.trim().replace(' ', "").to_ascii_uppercase());
    let candidates: Vec<&Record> = records
        .iter()
        .filter(|record| record.encrypts() && !record.fingerprint.is_empty())
        .filter(|record| {
            wanted
                .as_deref()
                .is_none_or(|fpr| record.fingerprint == fpr || record.primary == fpr)
        })
        .collect();
    if candidates.is_empty() {
        return Err(Error::GpgNoKey {
            fingerprint: wanted.unwrap_or_default(),
        });
    }
    candidates
        .into_iter()
        .find(|record| record.on_card())
        .map(|record| CardKey {
            fingerprint: record.primary.clone(),
            encryption: record.fingerprint.clone(),
            serial: record.token.clone(),
        })
        .ok_or(Error::GpgNotOnCard)
}

/// Lists this user's GPG secret keys and finds the card-backed one.
/// Blocking: runs `gpg`.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn check_card_gpg(fingerprint: Option<&str>) -> Result<CardKey> {
    let output = sheprd_client::new_command("gpg")
        .args(["--batch", "--with-colons", "--list-secret-keys"])
        .env("PATH", sheprd_client::local_path::local_path())
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(Error::GpgUnavailable)?;
    if !output.status.success() {
        return Err(Error::GpgUnavailable(std::io::Error::other(
            "gpg --list-secret-keys failed",
        )));
    }
    card_gpg_key(&String::from_utf8_lossy(&output.stdout), fingerprint)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
