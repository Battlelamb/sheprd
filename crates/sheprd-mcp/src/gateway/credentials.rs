//! Refresh under a process lock. Re-read after acquiring it, including on a 401.
use super::{Auth, Config, Error, Record, Result, Settings, TokenId};
use crate::client::{SavedCredential, oauth};
use chrono::Utc;
use secrecy::{ExposeSecret, SecretString};
use sheprd_credentials::{Entry, Store};
use std::collections::BTreeMap;
use uuid::Uuid;

pub struct PendingSignIn {
    record: Record,
    sign_out: Option<Uuid>,
    flow: oauth::PendingOAuth,
}
impl PendingSignIn {
    pub fn authorize_url(&self) -> &str {
        &self.flow.authorize_url
    }
}

type Vault = BTreeMap<String, SavedCredential>;
const ENTRY: Entry<Error> = Entry {
    service: "org.sheprd.mcp",
    account: "servers",
    label: "Sheprd MCP servers",
    file: c"mcp-credentials",
    validate: |raw| {
        if raw.expose_secret().len() <= sheprd_credentials::LIMIT {
            Ok(())
        } else {
            Err(Error::Limit)
        }
    },
};
pub(super) fn check(token: &str) -> Result<()> {
    if token.trim().is_empty() || token.len() > 8192 || token.chars().any(char::is_control) {
        return Err(Error::SignIn);
    }
    Ok(())
}
impl Config {
    pub(super) fn vault(&self) -> Result<(Store, Vault)> {
        let store = Store::for_policy(self.read()?.allow_plaintext);
        let vault = match sheprd_credentials::read_entry(store, &ENTRY, &self.directory)? {
            Some(raw) => serde_json::from_str(raw.expose_secret())?,
            None => Vault::new(),
        };
        Ok((store, vault))
    }
    pub(super) fn persist(&self, store: Store, vault: Vault) -> Result<()> {
        let encoded = if vault.is_empty() {
            None
        } else {
            Some(SecretString::from(serde_json::to_string(&vault)?))
        };
        sheprd_credentials::save_entry(store, &ENTRY, &self.directory, encoded.as_ref())?;
        let _ = sheprd_client::settings_files::replace(&self.directory.join("mcp-revision"), "");
        Ok(())
    }
    pub fn save_secret(&self, r: &Record, secret: SecretString) -> Result<()> {
        r.server.check_command()?;
        if !r.server.secret_env.is_empty() {
            let env: BTreeMap<String, SecretString> = serde_json::from_str(secret.expose_secret())?;
            if env.len() != r.server.secret_env.len() {
                return Err(Error::Invalid);
            }
            for name in &r.server.secret_env {
                check(env.get(name).ok_or(Error::Invalid)?.expose_secret())?;
            }
        } else if !matches!(r.server.auth, Auth::Header | Auth::Bearer) {
            return Err(Error::Invalid);
        } else {
            check(secret.expose_secret())?;
        }
        let _lock = self.lock("mcp.lock")?;
        self.save_locked(
            r,
            SavedCredential::ApiKey {
                token: secret,
                api_url: r.server.url.clone(),
                label: None,
                organization: None,
            },
        )
    }
    pub fn start_sign_in(&self, r: &Record) -> Result<PendingSignIn> {
        let url = r.server.url.as_deref().ok_or(Error::Invalid)?;
        if r.server.auth != Auth::Oauth {
            return Err(Error::Changed);
        }
        let settings = self.require_current(r)?;
        let flow = oauth::start(
            oauth::discover(url)?,
            url,
            true,
            r.server.client_id.as_deref(),
        )?;
        Ok(PendingSignIn {
            record: r.clone(),
            sign_out: settings.sign_outs.get(&r.id).copied(),
            flow,
        })
    }
    pub fn finish_sign_in(
        &self,
        r: &Record,
        pending: PendingSignIn,
        cancel: impl Fn() -> bool,
    ) -> Result<()> {
        if pending.record != *r
            || self.require_current(r)?.sign_outs.get(&r.id).copied() != pending.sign_out
        {
            return Err(Error::Changed);
        }
        let mut credential = pending.flow.wait_and_exchange(&cancel)?;
        check(credential.bearer().expose_secret())?;
        credential.bind(r.server.url.clone().ok_or(Error::Invalid)?);
        let _lock = self.lock("mcp.lock")?;
        let mut settings = self.require_current(r)?;
        if cancel() || settings.sign_outs.get(&r.id).copied() != pending.sign_out {
            return Err(Error::Changed);
        }
        if !r.shared || r.home == settings.member {
            return self.save_locked(r, credential);
        }

        // Validate the transfer first. Publish it only once we have a usable
        // local credential. Both writes and any rollback hold mcp.lock.
        let mut next = r.clone();
        next.home.clone_from(&settings.member);
        settings.put(Some(r), next)?;
        let text = settings.encode()?;
        let (store, previous) = self.vault()?;
        let mut vault = previous.clone();
        let prefix = format!("{}-", r.id);
        vault.retain(|key, _| !key.starts_with(&prefix));
        vault.insert(r.key()?, credential);
        self.persist(store, vault)?;
        if let Err(error) = sheprd_client::settings_files::replace(&self.path(), &text) {
            self.persist(store, previous)?;
            return Err(error.into());
        }
        Ok(())
    }
    fn require_current(&self, r: &Record) -> Result<Settings> {
        let settings = self.read()?;
        if settings.find(&r.server.name)? != r || !settings.trusted(r) {
            return Err(Error::Changed);
        }
        Ok(settings)
    }
    fn save_locked(&self, r: &Record, credential: SavedCredential) -> Result<()> {
        self.require_current(r)?;
        let (store, mut vault) = self.vault()?;
        if !r.server.secret_env.is_empty() {
            self.stop_processes(r.id)?;
        }
        vault.insert(r.key()?, credential);
        self.persist(store, vault)
    }
    // Called under the settings write lock, before publishing the new target.
    // Remove every historical binding and borrowed grant for the affected UUID.
    pub(super) fn purge_changed(&self, before: &Settings, after: &Settings) -> Result<()> {
        let mut purge = Vec::new();
        for old in before.active().filter(|r| r.server.requires_secret()) {
            let new = after.active().find(|r| r.id == old.id);
            let obsolete = match new {
                None => true,
                Some(next) => {
                    old.key()? != next.key()?
                        || (old.shared
                            && old.server.auth == Auth::Oauth
                            // Detaching a home keeps its own sign-in local.
                            // Borrowed grants always belong to the old fleet.
                            && (next.shared || old.home != before.member)
                            && (old.home != next.home
                                || before.fleet != after.fleet
                                || before.member != after.member))
                }
            };
            if !old.server.secret_env.is_empty()
                && (obsolete || new.is_some_and(|r| !r.server.enabled || !after.trusted(r)))
            {
                self.stop_processes(old.id)?;
            }
            if obsolete {
                purge.push(format!("{}-", old.id));
            }
        }
        self.purge(&purge)
    }
    fn purge(&self, prefixes: &[String]) -> Result<()> {
        if prefixes.is_empty() {
            return Ok(());
        }
        let (store, mut vault) = self.vault()?;
        let count = vault.len();
        vault.retain(|key, _| !prefixes.iter().any(|prefix| key.starts_with(prefix)));
        if count != vault.len() {
            self.persist(store, vault)?;
        }
        Ok(())
    }
    pub fn forget(&self, r: &Record) -> Result<()> {
        self.forget_at(r, None)
    }
    pub fn forget_at(&self, r: &Record, revision: Option<&str>) -> Result<()> {
        let _lock = self.lock("mcp.lock")?;
        let settings = self.read()?;
        if let Some(expected) = revision
            && (!settings.trusted(r) || settings.revision(r)? != expected)
        {
            return Err(Error::Changed);
        }
        if settings.find(&r.server.name)? != r {
            return Err(Error::Changed);
        }
        if !r.server.secret_env.is_empty() {
            self.stop_processes(r.id)?;
        }
        if r.server.auth == Auth::Oauth {
            self.edit_locked(|s| {
                s.sign_outs.insert(r.id, Uuid::new_v4());
                if r.shared && r.home != s.member {
                    s.approved.remove(&r.key()?);
                }
                Ok(())
            })?;
        }
        self.purge(&[format!("{}-", r.id)])
    }
    pub fn signed_in(&self, r: &Record) -> Result<bool> {
        if !r.server.requires_secret() {
            return Ok(true);
        }
        let settings = self.read()?;
        let vault = self.vault()?.1;
        if r.shared && r.server.auth == Auth::Oauth && r.home != settings.member {
            let key = format!("{}-{}-{}", r.key()?, settings.fleet, r.home);
            return Ok(
                matches!(vault.get(&key),Some(SavedCredential::OAuth{expires_at:Some(exp),..}) if *exp>Utc::now()),
            );
        }
        Ok(vault.contains_key(&r.key()?))
    }
    pub(super) fn credential(
        &self,
        r: &Record,
        rejected: Option<TokenId>,
    ) -> Result<Option<SavedCredential>> {
        if !r.server.requires_secret() {
            return Ok(None);
        }
        r.server.check_command()?;
        let settings = self.require_current(r)?;
        if r.shared && r.server.auth == Auth::Oauth && r.home != settings.member {
            return self.borrowed(&settings, r, rejected).map(Some);
        }
        // Serialize rotation for this sign-in across daemon and fallback
        // processes, without keeping the settings lock during network I/O.
        let _refresh = if r.server.auth == Auth::Oauth {
            Some(self.lock(&format!("mcp-{}-refresh.lock", r.id))?)
        } else {
            None
        };
        let key = r.key()?;
        let saved = {
            let _lock = self.lock("mcp.lock")?;
            self.require_current(r)?;
            let (_, mut vault) = self.vault()?;
            vault.remove(&key).ok_or(Error::SignIn)?
        };
        if saved.api_url() != r.server.url.as_deref() {
            return Err(Error::SignIn);
        }
        if !TokenId::needs_refresh(&saved, rejected) {
            return Ok(Some(saved));
        }
        if r.server.auth != Auth::Oauth {
            return Err(Error::SignIn);
        }
        let fresh =
            oauth::refresh(&saved, true, r.server.url.as_deref()).map_err(|_| Error::SignIn)?;
        let _lock = self.lock("mcp.lock")?;
        // Preserve a rotated refresh token across a concurrent rename or
        // disable. Sign-out, retargeting and removal erase this binding.
        let (store, mut vault) = self.vault()?;
        let current = vault.get(&key).ok_or(Error::SignIn)?;
        if TokenId::of(current) != TokenId::of(&saved) {
            return Err(Error::Changed);
        }
        vault.insert(key, fresh.clone());
        self.persist(store, vault)?;
        // Never release the result to a caller whose approval changed.
        self.require_current(r)?;
        Ok(Some(fresh))
    }
}

// The saved record is the entry the vault's auto-capture binds: header,
// bearer and env secrets replicate, an OAuth session with a refresh token
// makes the record a brokered lease, and removing every server clears it.
// Discovery uses the same bindings as a registered sink, without the
// process-wide registration other tests share.
#[cfg(all(test, unix))]
mod vault_capture {
    #![allow(clippy::unwrap_used)]
    use super::{Config, SavedCredential, Store, Vault};
    use secrecy::SecretString;
    use sheprd_credentials::vault::auto_capture::{
        CapturePolicy, CredentialClass, discover_existing_credentials,
    };
    use std::os::unix::fs::PermissionsExt as _;

    fn captured(config: &Config) -> Option<CapturePolicy> {
        discover_existing_credentials(&config.directory, "desktop", |_| Store::File)
            .unwrap()
            .into_iter()
            .find(|policy| policy.name == "SHEPRD_MCP_CREDENTIALS")
    }

    #[test]
    fn secrets_replicate_oauth_is_brokered_and_removal_clears() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let config = Config::at(dir.path().to_owned());
        let mut vault = Vault::new();
        vault.insert(
            "bearer".into(),
            SavedCredential::ApiKey {
                token: SecretString::from("static-bearer"),
                organization: None,
                label: None,
                api_url: None,
            },
        );
        config.persist(Store::File, vault.clone()).unwrap();
        let policy = captured(&config).unwrap();
        assert_eq!(policy.feature, "mcp");
        assert_eq!(policy.class, CredentialClass::StaticSecret);

        vault.insert(
            "oauth".into(),
            SavedCredential::OAuth {
                access_token: SecretString::from("access"),
                refresh_token: Some(SecretString::from("refresh")),
                expires_at: None,
                client_id: None,
                token_endpoint: None,
                tenant: None,
                email: None,
                api_url: None,
            },
        );
        config.persist(Store::File, vault).unwrap();
        assert_eq!(
            captured(&config).unwrap().class,
            CredentialClass::RotatingOAuth {
                refresh_owner: "desktop".into(),
            }
        );

        config.persist(Store::File, Vault::new()).unwrap();
        assert!(captured(&config).is_none());
    }
}
