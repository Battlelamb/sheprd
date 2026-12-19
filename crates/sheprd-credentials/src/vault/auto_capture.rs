//! Capture Sheprd sign-ins on the saving worker. The owner keeps the
//! working copy in its usual store. The vault sink never holds a VaultKey.
//!
//! The host registers an [`AutoCaptureSink`] after creating the recipient
//! and installs `Arc::new(capture_agent_api_key)` with the client's
//! `agent_manage::auth::register_api_key_capture`. Pass `None` to both
//! registrations when leaving the profile.

use super::{CredentialOrigin, Entry, Error, Result, Scope, SyncMode, VaultStore, validate_name};
use secrecy::{ExposeSecret as _, SecretString};
use std::{
    path::Path,
    sync::{Arc, PoisonError, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

// V1 entries have a required, non-blank value. For a lease the account and
// broker live in origin and sync. Only this constant occupies the value slot.
pub(super) const LEASE_MARKER: &str = "sheprd.vault.brokered-lease.v1";

impl CredentialOrigin {
    #[must_use]
    pub fn is_agent_offer_allowed(&self) -> bool {
        matches!(self, Self::User)
    }
}

impl Entry {
    #[must_use]
    pub fn is_agent_offer_allowed(&self) -> bool {
        self.origin.is_agent_offer_allowed() && !matches!(self.sync, SyncMode::BrokeredLease { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredentialClass {
    DeviceIdentity,
    RotatingOAuth { refresh_owner: String },
    StaticSecret,
}

impl CredentialClass {
    pub fn sync_mode(&self) -> Result<SyncMode> {
        match self {
            Self::DeviceIdentity => Err(Error::DeviceKeyNotAllowed),
            Self::RotatingOAuth { refresh_owner } => {
                check_metadata(refresh_owner)?;
                Ok(SyncMode::BrokeredLease {
                    refresh_owner: refresh_owner.clone(),
                })
            }
            Self::StaticSecret => Ok(SyncMode::Replicate),
        }
    }
}

/// A feature's binding, independent of the choice of local store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturePolicy {
    pub name: String,
    pub feature: String,
    pub account: String,
    pub class: CredentialClass,
}

fn check_metadata(text: &str) -> Result<()> {
    if text.trim().is_empty() || text.len() > 512 || text.chars().any(char::is_control) {
        return Err(Error::InvalidCredentialMetadata);
    }
    Ok(())
}

impl CapturePolicy {
    fn validate(&self) -> Result<SyncMode> {
        let sync = self.class.sync_mode()?;
        validate_name(&self.name)?;
        check_metadata(&self.feature)?;
        check_metadata(&self.account)?;
        Ok(sync)
    }
}

/// Install after vault setup, and unregister on profile teardown. Locking
/// the vault does not unregister the public-key sink.
#[derive(Clone, Debug)]
pub struct AutoCaptureSink {
    pub store: Arc<VaultStore>,
    pub device_id: String,
}

static SINK: RwLock<Option<AutoCaptureSink>> = RwLock::new(None);

pub fn register_auto_capture(sink: Option<AutoCaptureSink>) {
    *SINK.write().unwrap_or_else(PoisonError::into_inner) = sink;
}

pub(crate) fn registered() -> Option<AutoCaptureSink> {
    SINK.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Record an already committed working copy or sign-out. Also used for
/// imports after the person confirms the discovery list.
pub fn capture_to_vault(
    sink: &AutoCaptureSink,
    policy: &CapturePolicy,
    token: Option<&SecretString>,
) -> Result<()> {
    let sync = policy.validate()?;
    check_metadata(&sink.device_id)?;
    let origin = CredentialOrigin::Sheprd {
        feature: policy.feature.clone(),
        account: policy.account.clone(),
    };
    let Some(value) = token else {
        return sink.store.remove_captured(&policy.name, &origin);
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    sink.store.queue_pending(
        &policy.name,
        value,
        origin,
        Scope::only(&sink.device_id),
        sync,
        now,
    )?;
    Ok(())
}

/// Explicit policy for a feature outside the built-in registry. Validate
/// before touching either store. A queue failure leaves the working copy
/// intact and is returned to the caller.
pub fn capture<E: From<crate::Error> + From<Error>>(
    store: crate::Store,
    entry: &crate::Entry<E>,
    directory: &Path,
    policy: &CapturePolicy,
    token: Option<&SecretString>,
) -> Result<(), E> {
    policy.validate()?;
    let sink = registered();
    crate::save_local(store, entry, directory, token)?;
    if let Some(sink) = sink {
        capture_to_vault(&sink, policy, token)?;
    }
    Ok(())
}

/// Only these reusable sign-ins get implicit policy. Never infer that an
/// unknown keyring entry (including device keys and agent destinations)
/// can be shared. Discovery uses exactly the same bindings.
struct Binding {
    feature: &'static str,
    service: &'static str,
    account: &'static str,
    file: &'static str,
    format: Format,
}

enum Format {
    Static,
    GitHub,
    GitLab,
    Json,
    JsonMap,
}

macro_rules! bindings {
    ($($feature:literal, $service:literal, $account:literal, $file:literal, $format:ident;)*) => {
        const BINDINGS: &[Binding] = &[$(Binding {
            feature: $feature, service: $service, account: $account,
            file: $file, format: Format::$format,
        }),*];
    };
}

bindings! {
    // keep-sorted start
    "azure", "dev.herdr.gpui.azure", "client-secret", "azure-client-secret", Static;
    "azure-devops", "dev.herdr.gpui.azure-devops", "tokens", "azure-devops-credentials", Static;
    "boat", "dev.herdr.gpui.boat", "api-key", "boat-api-key", Static;
    "bots", "org.sheprd.bots", "providers", "bot-providers.json", Static;
    "boxd", "dev.herdr.gpui.boxd", "api-key", "boxd-api-key", Static;
    "coder", "dev.herdr.gpui.coder", "coder", "coder-credentials", Json;
    "coder", "dev.herdr.gpui.coder", "oauth-client-secret", "coder-client-secret", Static;
    "daytona", "dev.herdr.gpui.daytona", "api-key", "daytona-api-key", Static;
    "digitalocean", "so.pen.sheprd.digitalocean", "api-token", "digitalocean-token", Json;
    "github", "dev.herdr.gpui.github", "github.com", "github-credentials", GitHub;
    "gitlab", "dev.herdr.gpui.gitlab", "tokens", "gitlab-credentials", GitLab;
    "greptile", "dev.herdr.gpui.greptile", "credentials", "greptile-credentials", Json;
    "mcp", "org.sheprd.mcp", "servers", "mcp-credentials", JsonMap;
    "opensandbox", "dev.herdr.gpui.opensandbox", "api-key", "opensandbox-api-key", Static;
    "reviews", "dev.herdr.gpui.reviews", "credentials", "review-credentials", JsonMap;
    "sprites", "dev.herdr.gpui.sprites", "api-token", "sprites-api-token", Static;
    "transcription", "org.sheprd.transcription", "active", "transcription-account.json", Static;
    "voice", "org.sheprd.voice", "active", "voice-account.json", Static;
    // keep-sorted end
}

// Inspect only the presence of the refresh field, without copying any
// token into a general-purpose JSON tree. An unrecognized or mixed record
// is brokered as a whole until its owning feature supplies finer metadata.
#[derive(serde::Deserialize)]
struct TokenFields {
    refresh_token: Option<serde::de::IgnoredAny>,
}

impl Format {
    fn brokered(&self, raw: &str) -> bool {
        match self {
            Self::Static => false,
            Self::GitHub => raw.trim_start().starts_with('{'),
            Self::GitLab => raw.lines().any(|line| line.split('\t').count() > 2),
            Self::Json => !serde_json::from_str::<TokenFields>(raw)
                .is_ok_and(|fields| fields.refresh_token.is_none()),
            Self::JsonMap => {
                !serde_json::from_str::<std::collections::BTreeMap<String, TokenFields>>(raw)
                    .is_ok_and(|entries| {
                        entries
                            .values()
                            .all(|fields| fields.refresh_token.is_none())
                    })
            }
        }
    }
}

impl Binding {
    fn policy(&self, account: &str, raw: &str, device_id: &str) -> CapturePolicy {
        use sha2::{Digest as _, Sha256};

        let mut name = format!(
            "SHEPRD_{}",
            self.file.replace(['-', '.'], "_").to_ascii_uppercase()
        );
        if account != self.account {
            // Additional GitHub accounts include arbitrary server names.
            use std::fmt::Write as _;
            name.push('_');
            for byte in Sha256::digest(account.as_bytes()) {
                let _ = write!(name, "{byte:02x}");
            }
        }
        CapturePolicy {
            name,
            feature: self.feature.to_owned(),
            account: account.to_owned(),
            class: if self.format.brokered(raw) {
                CredentialClass::RotatingOAuth {
                    refresh_owner: device_id.to_owned(),
                }
            } else {
                CredentialClass::StaticSecret
            },
        }
    }
}

fn best_effort(sink: &AutoCaptureSink, policy: &CapturePolicy, token: Option<&SecretString>) {
    if capture_to_vault(sink, policy, token).is_err() {
        // Existing callers cannot report a second failure as if the local
        // write failed: in particular they must not retry a spent refresh.
        tracing::warn!("Local credential change succeeded but vault capture failed");
    }
}

const GITHUB_CLI: &str = r#"{"version":1,"source":"github-cli"}"#;

pub(crate) fn saved(
    sink: &AutoCaptureSink,
    service: &str,
    account: &str,
    token: Option<&SecretString>,
) {
    let Some(binding) = BINDINGS.iter().find(|b| {
        b.service == service && (b.account == account || matches!(b.format, Format::GitHub))
    }) else {
        return;
    };
    // Switching to the CLI removes the saved credential.
    let token = token.filter(|secret| {
        !matches!(binding.format, Format::GitHub) || secret.expose_secret().trim() != GITHUB_CLI
    });
    let policy = binding.policy(
        account,
        token.map_or("", SecretString::expose_secret),
        &sink.device_id,
    );
    best_effort(sink, &policy, token);
}

fn agent_policy(agent: &str, variable: &str) -> CapturePolicy {
    CapturePolicy {
        // Two agents can use the same provider, and Pi and OpenCode can
        // each have multiple providers. Keep both parts of the binding.
        name: format!("SHEPRD_AGENT_{}_{variable}", agent.to_ascii_uppercase()),
        feature: "agent".to_owned(),
        account: agent.to_owned(),
        class: CredentialClass::StaticSecret,
    }
}

/// Adapter for `sheprd_client::agent_manage::auth::register_api_key_capture`.
pub fn capture_agent_api_key(agent: &str, variable: &str, value: &str) {
    if let Some(sink) = registered() {
        best_effort(
            &sink,
            &agent_policy(agent, variable),
            Some(&SecretString::from(value)),
        );
    }
}

/// Preview for a one-time import. The caller selects each feature's active
/// store using its plaintext opt-in, and decides when to show the preview.
/// No values escape, no vault writes occur, and no legacy files are copied.
/// Run on a worker since platform keyring reads can block.
pub fn discover_existing_credentials(
    config: &Path,
    device_id: &str,
    store_for: impl Fn(&str) -> crate::Store,
) -> Result<Vec<CapturePolicy>> {
    check_metadata(device_id)?;
    let mut found = Vec::new();
    for binding in BINDINGS {
        let value = match store_for(binding.feature) {
            crate::Store::Environment => continue,
            crate::Store::Keyring => crate::keyring_read(binding.service, binding.account)?,
            crate::Store::File => {
                super::fsio::read_private(&config.join(binding.file), crate::LIMIT)?
                    .map(|bytes| {
                        std::str::from_utf8(&bytes)
                            .map(SecretString::from)
                            .map_err(crate::Error::Encoding)
                    })
                    .transpose()?
            }
        };
        if let Some(value) = value {
            let raw = value.expose_secret().trim();
            if raw.is_empty() || (matches!(binding.format, Format::GitHub) && raw == GITHUB_CLI) {
                continue;
            }
            found.push(binding.policy(binding.account, raw, device_id));
        }
    }
    discover_agents(&config.join("agent-env"), &mut found)?;
    Ok(found)
}

fn discover_agents(dir: &Path, found: &mut Vec<CapturePolicy>) -> Result<()> {
    use std::fs;
    let io = |source| Error::Io {
        path: dir.to_owned(),
        source,
    };
    match fs::symlink_metadata(dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io(error)),
        Ok(meta) if !meta.is_dir() => {
            return Err(Error::Permissions {
                path: dir.to_owned(),
            });
        }
        Ok(_) => {}
    }
    for item in fs::read_dir(dir).map_err(io)?.take(super::MAX_ENTRIES) {
        let path = item.map_err(io)?.path();
        let Some(agent) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".env"))
        else {
            continue;
        };
        if agent.is_empty() || !agent.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        let Some(bytes) = super::fsio::read_private(&path, crate::LIMIT)? else {
            continue;
        };
        let text = std::str::from_utf8(&bytes).map_err(crate::Error::Encoding)?;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if value.trim().is_empty()
                || !matches!(
                    key,
                    "ANTHROPIC_API_KEY"
                        | "GEMINI_API_KEY"
                        | "GITHUB_TOKEN"
                        | "KIMI_API_KEY"
                        | "MUSE_API_KEY"
                        | "OPENAI_API_KEY"
                )
            {
                continue;
            }
            let policy = agent_policy(agent, key);
            policy.validate()?;
            if !found.contains(&policy) {
                if found.len() >= super::MAX_ENTRIES {
                    return Err(Error::TooManyEntries {
                        limit: super::MAX_ENTRIES,
                    });
                }
                found.push(policy);
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(())
}
