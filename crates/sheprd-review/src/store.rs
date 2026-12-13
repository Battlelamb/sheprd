//! Credential storage for review service sign-ins: OS keyring in release
//! builds (macOS Keychain, Linux Secret Service, Windows Credential Manager)
//! or a private `0600` file via `sheprd-credentials`.
//!
//! Greptile ([`GREPTILE_ID`]) keeps the entry it had before services existed,
//! with `GREPTILE_API_KEY` environment variable precedence, so an older build
//! still finds it. Every other service shares one entry holding a map from
//! service id to credential.

use crate::{Error, Result, config::GREPTILE_ID};
use chrono::Utc;
use secrecy::{ExposeSecret, SecretString};

use sheprd_credentials::{Entry, Store, read_entry, save_entry};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

/// Environment variable checked ahead of saved credentials.
pub const ENV_API_KEY: &str = "GREPTILE_API_KEY";

/// Maximum length of a bare API key or access token.
const MAX_TOKEN_LEN: usize = 8 * 1024;

const ENTRY: Entry<Error> = Entry {
    service: "dev.herdr.gpui.greptile",
    account: "credentials",
    label: "Sheprd Greptile sign-in",
    file: c"greptile-credentials",
    validate: validate_record,
};

const SERVICES_ENTRY: Entry<Error> = Entry {
    service: "dev.herdr.gpui.reviews",
    account: "credentials",
    label: "Sheprd review service sign-ins",
    file: c"review-credentials",
    validate: validate_services_record,
};

/// Credentials of every service but Greptile, by service id.
type ServiceCredentials = BTreeMap<String, SavedCredential>;

pub use sheprd_mcp::client::{SavedCredential, Source};

/// Active credential resolved from the environment or persistent store.
#[derive(Clone)]
pub struct ResolvedCredential {
    pub source: Source,
    pub credential: SavedCredential,
}

impl std::fmt::Debug for ResolvedCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedCredential")
            .field("source", &self.source)
            .field("credential", &self.credential)
            .finish()
    }
}

/// Selects the credential store using `sheprd-credentials` policy.
pub fn select_store(allow_plaintext: bool) -> Store {
    Store::for_policy(allow_plaintext)
}

/// Validates a raw token string (non-empty, bounded, no control chars/whitespace).
pub fn validate_token(raw: &str) -> Result<SecretString> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_TOKEN_LEN
        || trimmed.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return Err(Error::InvalidCredential);
    }
    Ok(SecretString::from(trimmed.to_owned()))
}

fn validate_record(secret: &SecretString) -> Result<()> {
    let raw = secret.expose_secret();
    if raw.len() > sheprd_credentials::LIMIT {
        return Err(Error::InvalidCredential);
    }
    let parsed: SavedCredential =
        serde_json::from_str(raw).map_err(|_| Error::InvalidCredential)?;
    validate_token(parsed.bearer().expose_secret())?;
    Ok(())
}

/// Serializes credential writes in this process, so a token renewal that
/// ends after a sign-out or another sign-in cannot write the old account back.
static WRITES: Mutex<()> = Mutex::new(());

fn write_lock() -> MutexGuard<'static, ()> {
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Holds the credential directory's lock file across processes (the app,
/// `sheprd pr review`, `review-service`), so two read-change-write passes
/// over the shared services entry never lose each other's change. Released
/// when dropped.
fn process_lock(directory: &Path) -> Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join("review-credentials.lock"))
        .map_err(Error::Read)?;
    file.lock().map_err(Error::Read)?;
    Ok(file)
}

fn validate_services_record(secret: &SecretString) -> Result<()> {
    let raw = secret.expose_secret();
    if raw.len() > sheprd_credentials::LIMIT {
        return Err(Error::InvalidCredential);
    }
    let parsed: ServiceCredentials =
        serde_json::from_str(raw).map_err(|_| Error::InvalidCredential)?;
    if parsed.len() > 4 * crate::config::MAX_SERVICES {
        return Err(Error::InvalidCredential);
    }
    for credential in parsed.values() {
        validate_token(credential.bearer().expose_secret())?;
    }
    Ok(())
}

/// Serializes and saves `credential` for `service` (or removes it when
/// `None`) in `store`. Blocks on the OS keyring or disk; call from a
/// background worker.
pub fn save(
    store: Store,
    directory: &Path,
    service: &str,
    credential: Option<&SavedCredential>,
) -> Result<()> {
    let _writing = write_lock();
    let _shared = process_lock(directory)?;
    save_unlocked(store, directory, service, credential)
}

fn save_unlocked(
    store: Store,
    directory: &Path,
    service: &str,
    credential: Option<&SavedCredential>,
) -> Result<()> {
    if let Some(cred) = credential {
        validate_token(cred.bearer().expose_secret())?;
    }
    if service == GREPTILE_ID {
        let encoded = credential
            .map(serde_json::to_string)
            .transpose()?
            .map(SecretString::from);
        return save_entry(store, &ENTRY, directory, encoded.as_ref());
    }
    crate::config::validate_service_id(service)?;
    let mut all = read_services(store, directory)?;
    match credential {
        Some(cred) => {
            all.insert(service.to_owned(), cred.clone());
        }
        None => {
            if all.remove(service).is_none() {
                return Ok(());
            }
        }
    }
    let encoded = if all.is_empty() {
        None
    } else {
        Some(SecretString::from(serde_json::to_string(&all)?))
    };
    save_entry(store, &SERVICES_ENTRY, directory, encoded.as_ref())
}

fn read_services(store: Store, directory: &Path) -> Result<ServiceCredentials> {
    let Some(secret) = read_entry(store, &SERVICES_ENTRY, directory)? else {
        return Ok(ServiceCredentials::new());
    };
    serde_json::from_str(secret.expose_secret()).map_err(|_| Error::InvalidCredential)
}

/// Reads the persisted credential of `service` from `store`, ignoring
/// environment variables.
pub fn read_saved(
    store: Store,
    directory: &Path,
    service: &str,
) -> Result<Option<SavedCredential>> {
    let parsed = if service == GREPTILE_ID {
        let Some(secret) = read_entry(store, &ENTRY, directory)? else {
            return Ok(None);
        };
        serde_json::from_str::<SavedCredential>(secret.expose_secret())
            .map_err(|_| Error::InvalidCredential)?
    } else {
        let Some(found) = read_services(store, directory)?.remove(service) else {
            return Ok(None);
        };
        found
    };
    validate_token(parsed.bearer().expose_secret())?;
    Ok(Some(parsed))
}

/// The environment override for `service`: `GREPTILE_API_KEY`, for Greptile only.
fn env_key(service: &str) -> Option<String> {
    (service == GREPTILE_ID)
        .then(|| std::env::var(ENV_API_KEY).ok())
        .flatten()
}

/// Resolves the active credential of `service`: for Greptile the
/// `GREPTILE_API_KEY` env var first, then the saved credential in `store`.
pub fn resolve(
    store: Store,
    directory: &Path,
    service: &str,
) -> Result<Option<ResolvedCredential>> {
    resolve_with_env(store, directory, service, env_key(service).as_deref())
}

/// [`resolve`], then renews an expiring OAuth access token and saves the
/// renewed credential. A failed renewal keeps the old token, so the caller's
/// request reports the server's answer rather than a refresh error.
///
/// The renewal is saved only while the stored credential is still the one it
/// renewed, so a background request never undoes a sign-out or another
/// sign-in made meanwhile. Nor does it carry on with the new account: the
/// caller's settings may name the old one's server, so a replaced credential
/// is [`Error::CredentialChanged`] and a removed one is `None`.
pub fn resolve_fresh(
    store: Store,
    directory: &Path,
    service: &str,
    custom_server: bool,
) -> Result<Option<ResolvedCredential>> {
    resolve_fresh_with_env(
        store,
        directory,
        service,
        custom_server,
        env_key(service).as_deref(),
    )
}

pub(crate) fn resolve_fresh_with_env(
    store: Store,
    directory: &Path,
    service: &str,
    custom_server: bool,
    env_key: Option<&str>,
) -> Result<Option<ResolvedCredential>> {
    let Some(mut resolved) = resolve_with_env(store, directory, service, env_key)? else {
        return Ok(None);
    };
    if !resolved.credential.needs_refresh(Utc::now()) {
        return Ok(Some(resolved));
    }
    let Ok(refreshed) = crate::oauth::refresh(&resolved.credential, custom_server) else {
        return Ok(Some(resolved));
    };
    let _writing = write_lock();
    let _shared = process_lock(directory)?;
    let renewed = resolved.credential.bearer().expose_secret();
    match read_saved(store, directory, service)? {
        None => return Ok(None),
        Some(saved) if saved.bearer().expose_secret() != renewed => {
            return Err(Error::CredentialChanged);
        }
        Some(_) => {}
    }
    if let Err(error) = save_unlocked(store, directory, service, Some(&refreshed)) {
        tracing::debug!(
            category = "reviews",
            service,
            %error,
            "Renewed review service token could not be saved"
        );
    }
    resolved.credential = refreshed;
    Ok(Some(resolved))
}

/// Testable variant of [`resolve`] taking an explicit environment value.
pub fn resolve_with_env(
    store: Store,
    directory: &Path,
    service: &str,
    env_key: Option<&str>,
) -> Result<Option<ResolvedCredential>> {
    if let Some(raw) = env_key.map(str::trim).filter(|s| !s.is_empty()) {
        let token = validate_token(raw)?;
        return Ok(Some(ResolvedCredential {
            source: Source::Environment,
            credential: SavedCredential::ApiKey {
                token,
                organization: None,
                label: Some(ENV_API_KEY.to_owned()),
                api_url: None,
            },
        }));
    }
    let Some(saved) = read_saved(store, directory, service)? else {
        return Ok(None);
    };
    Ok(Some(ResolvedCredential {
        source: saved.source(),
        credential: saved,
    }))
}
