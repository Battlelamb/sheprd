//! Fleet metadata and credential delegation. The daemon owns membership checks.
use super::{Auth, Config, Error, Record, Result, Settings};
use crate::client::SavedCredential;
use chrono::{DateTime, Utc};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

/// Identify the exact access token rejected by a resource server without
/// sending the bearer back across the tunnel. Never log the fingerprint.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenId([u8; 32]);
impl TokenId {
    pub(super) fn of(credential: &SavedCredential) -> Self {
        Self(Sha256::digest(credential.bearer().expose_secret().as_bytes()).into())
    }

    pub(super) fn needs_refresh(saved: &SavedCredential, rejected: Option<Self>) -> bool {
        let now = Utc::now();
        match rejected {
            None => saved.needs_refresh(now),
            // A replacement may itself have a lifetime shorter than the
            // proactive refresh window. Reuse it until it actually expires.
            Some(id) => {
                id == Self::of(saved)
                    || matches!(saved,SavedCredential::OAuth{expires_at:Some(exp),..} if *exp<=now)
            }
        }
    }
}

/// An access grant deliberately has no fields for refresh or registration.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    #[serde(serialize_with = "serialize_token")]
    access_token: SecretString,
    expires_at: DateTime<Utc>,
}
fn serialize_token<S: serde::Serializer>(
    token: &SecretString,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(token.expose_secret())
}
pub trait Broker: Send + Sync {
    /// Local observations are transient. They never authorize a connection.
    fn observed(&self, _key: String, _success: bool) {}
    fn recent(&self, _fleet: &str) -> BTreeMap<String, Vec<String>> {
        Default::default()
    }
    fn current(&self, fleet: &str, home: &str) -> bool;
    fn fetch(
        &self,
        fleet: &str,
        home: &str,
        key: String,
        rejected: Option<TokenId>,
    ) -> Result<Grant>;
}
fn newer(next: &Record, old: &Record) -> bool {
    (next.version, &next.writer) > (old.version, &old.writer)
}
impl Settings {
    /// A new fleet or membership must never inherit a previous identity's
    /// exports. Keep local copies for review and require explicit re-sharing.
    pub fn bind_fleet(&mut self, fleet: String, member: String) -> Result<()> {
        if !self.sync || fleet.is_empty() || member.is_empty() {
            return Err(Error::Home);
        }
        if self.fleet == fleet && self.member == member {
            return Ok(());
        }
        self.servers.retain(|r| !r.deleted);
        for r in self.servers.iter_mut().filter(|r| r.shared) {
            if !self.approved.contains(&r.key()?) {
                self.unapproved_local.insert(r.id);
            }
            r.shared = false;
            r.home.clear();
            r.writer.clear();
            // No previous fleet clock can prevent detaching the record.
            r.version = r.version.checked_add(1).unwrap_or(1);
        }
        self.approved.clear();
        self.fleet = fleet;
        self.member = member;
        Ok(())
    }

    pub fn merge(&mut self, records: Vec<Record>) -> Result<()> {
        if !self.sync || records.len() > 256 {
            return Err(Error::Invalid);
        }
        // Select one winner per id before checking names. Process removals
        // first, even at capacity, so they free names for the rest of the batch.
        let mut winners = BTreeMap::<_, Record>::new();
        for next in records {
            if !next.shared
                || next.writer.is_empty()
                || next.home.is_empty()
                || next.version == 0
                || next.server.validate().is_err()
            {
                continue;
            }
            if winners.get(&next.id).is_none_or(|old| newer(&next, old)) {
                winners.insert(next.id, next);
            }
        }
        let mut incoming: Vec<_> = winners.into_values().collect();
        incoming.sort_by_key(|r| (!r.deleted, !self.servers.iter().any(|old| old.id == r.id)));
        for next in incoming {
            let index = self.servers.iter().position(|r| r.id == next.id);
            if let Some(i) = index {
                let old = &self.servers[i];
                if !old.shared || !newer(&next, old) {
                    continue;
                }
            } else if self.servers.len() >= 256 {
                continue;
            }
            // A name already in use belongs to the existing local entry.
            // Don't invent a new tool prefix or publish a synthetic version.
            // Full snapshots let us retry this record on the next exchange.
            if !next.deleted
                && (self
                    .active()
                    .any(|r| r.id != next.id && r.server.name == next.server.name)
                    || (index.is_none_or(|i| self.servers[i].deleted)
                        && self.active().count() >= 32))
            {
                continue;
            }
            if let Some(i) = index {
                // Only an accepted replacement can invalidate local trust.
                let old = &self.servers[i];
                if next.deleted || old.server != next.server || old.home != next.home {
                    self.approved.remove(&old.key()?);
                }
                self.servers[i] = next;
            } else {
                self.servers.push(next);
            }
        }
        self.validate()
    }
}
impl Config {
    pub fn with_broker(mut self, broker: Arc<dyn Broker>) -> Self {
        self.broker = Some(broker);
        self
    }
    pub fn grant(&self, fleet: &str, key: &str, rejected: Option<TokenId>) -> Result<Grant> {
        let settings = self.read()?;
        if !settings.sync || settings.fleet != fleet {
            return Err(Error::Invalid);
        }
        let r = settings
            .active()
            .find(|r| {
                r.shared
                    && r.server.enabled
                    && r.server.auth == Auth::Oauth
                    && r.home == settings.member
                    && settings.trusted(r)
                    && r.key().as_deref().is_ok_and(|k| k == key)
            })
            .ok_or(Error::SignIn)?;
        let credential = self.credential(r, rejected)?.ok_or(Error::SignIn)?;
        // A refresh can outlast a pause or edit.
        let current = self.read()?;
        if !current.sync
            || current.fleet != fleet
            || current.member != r.home
            || current.find(&r.server.name)? != r
            || !current.trusted(r)
        {
            return Err(Error::Changed);
        }
        let SavedCredential::OAuth {
            access_token,
            expires_at: Some(expires_at),
            ..
        } = credential
        else {
            return Err(Error::SignIn);
        };
        let now = Utc::now();
        if expires_at <= now || expires_at > now + chrono::Duration::hours(1) {
            return Err(Error::SignIn);
        }
        Ok(Grant {
            access_token,
            expires_at,
        })
    }
    pub(super) fn borrowed(
        &self,
        s: &Settings,
        r: &Record,
        rejected: Option<TokenId>,
    ) -> Result<SavedCredential> {
        let broker = self.broker.as_ref().ok_or(Error::Home)?;
        if !s.sync || !broker.current(&s.fleet, &r.home) {
            return Err(Error::Home);
        }
        let key = format!("{}-{}-{}", r.key()?, s.fleet, r.home);
        let (_, vault) = self.vault()?;
        let cached = vault.get(&key);
        if let Some(c) = cached
            && !TokenId::needs_refresh(c, rejected)
        {
            return Ok(c.clone());
        }
        // No vault lock during the tunnel request: two computers may each own a sign-in.
        let grant = match broker.fetch(&s.fleet, &r.home, r.key()?, rejected) {
            Ok(g) => g,
            Err(_) if rejected.is_none() && broker.current(&s.fleet, &r.home) => {
                if let Some(
                    c @ SavedCredential::OAuth {
                        expires_at: Some(exp),
                        ..
                    },
                ) = cached
                    && *exp > Utc::now()
                {
                    return Ok(c.clone());
                }
                return Err(Error::Home);
            }
            Err(e) => return Err(e),
        };
        let now = Utc::now();
        if grant.expires_at <= now
            || grant.expires_at > now + chrono::Duration::hours(1)
            || !broker.current(&s.fleet, &r.home)
        {
            return Err(Error::Home);
        }
        let value = SavedCredential::OAuth {
            access_token: grant.access_token,
            expires_at: Some(grant.expires_at),
            refresh_token: None,
            client_id: None,
            token_endpoint: None,
            tenant: None,
            email: None,
            api_url: r.server.url.clone(),
        };
        let _lock = self.lock("mcp.lock")?;
        let latest = self.read()?;
        if !latest.sync
            || latest.fleet != s.fleet
            || latest.member != s.member
            || latest.find(&r.server.name)? != r
            || !latest.trusted(r)
        {
            return Err(Error::Changed);
        }
        let (store, mut vault) = self.vault()?;
        // A concurrent fetch may have installed a newer grant while the
        // tunnel request was outstanding. Don't roll it back.
        if let Some(current) = vault.get(&key)
            && Some(TokenId::of(current)) != cached.map(TokenId::of)
            && !TokenId::needs_refresh(current, cached.map(TokenId::of))
        {
            return Ok(current.clone());
        }
        vault.insert(key, value.clone());
        self.persist(store, vault)?;
        Ok(value)
    }
}
