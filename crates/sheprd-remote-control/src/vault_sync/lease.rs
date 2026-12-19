//! Brokered leases (`docs/mobile-secret-vault-plan.md`, Vault-managed
//! brokered leases for rotating OAuth tokens): a member asks the daemon
//! that owns an account's rotating refresh token for a short-lived access
//! token, and never sees the refresh token.
//!
//! The broker keeps one grant per entry in memory. A request reuses it
//! until it nears its end, or until the member says the service refused
//! it (`rejected_token_id`). Refreshes for one entry run one at a time, so
//! peers that all report the same refused token cause one refresh: the
//! first rotates, and the others find a grant newer than what they refused
//! (the MCP gateway's `TokenId` pattern). A grant lasts at most
//! [`MAX_LEASE_SECS`]. Access tokens are never logged.

use crate::control::{fleet::MemberId, vault::lease::LeaseGrant};
use secrecy::{ExposeSecret as _, SecretString};
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock},
};

use super::Members;

/// The longest a grant lasts, whatever the provider says.
pub(crate) const MAX_LEASE_SECS: u64 = 60 * 60;
/// A cached grant this close to its end is renewed rather than handed out.
pub(crate) const RENEW_MARGIN_SECS: u64 = 60;
/// Entries the broker keeps a grant for at most.
const MAX_GRANTS: usize = 1024;

/// A fresh access token from the provider.
pub(crate) struct Fresh {
    pub(crate) access_token: SecretString,
    pub(crate) expires_at_secs: u64,
}

impl std::fmt::Debug for Fresh {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Fresh")
            .field("access_token", &"[redacted]")
            .field("expires_at_secs", &self.expires_at_secs)
            .finish()
    }
}

/// Why the owner could not refresh.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum RefreshError {
    /// The refresh token moved to another device, or the account is gone.
    #[error("this computer no longer owns that sign-in")]
    NotOwner,
    /// The provider refused or could not be reached.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "made by the refresher the daemon plugs in")
    )]
    #[error("the sign-in could not be refreshed")]
    Failed,
}

/// The account side: which entries this daemon refreshes, and the
/// refresh itself. Blocking; the broker calls it on a worker thread.
pub(crate) trait Refresher: Send + Sync {
    /// Whether this daemon is `refresh_owner` for `entry_id`.
    fn owns(&self, entry_id: &str) -> bool;

    /// Whether `requester` (none outside a fleet) is in the entry's scope.
    fn may_lend(&self, _entry_id: &str, _requester: Option<&MemberId>) -> bool {
        true
    }

    /// Rotates the refresh token and returns the new access token. The
    /// implementation seals the replacement before returning.
    fn refresh(&self, entry_id: &str) -> Result<Fresh, RefreshError>;
}

/// Why a lease was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum LeaseError {
    #[error("that lease request is not valid")]
    Invalid,
    /// Not a live fleet member, or out of the entry's scope.
    #[error("this device may not borrow that sign-in")]
    Forbidden,
    /// This daemon does not own the entry's refresh token.
    #[error("not found")]
    NotOwner,
    #[error("the sign-in could not be refreshed")]
    Refresh,
    #[error("too many sign-ins are lent")]
    Busy,
}

/// The cached grant for one entry.
struct Cached {
    access_token: SecretString,
    expires_at_secs: u64,
    token_id: [u8; 32],
}

impl Cached {
    fn grant(&self) -> LeaseGrant {
        LeaseGrant {
            access_token: self.access_token.clone(),
            expires_at_secs: self.expires_at_secs,
            token_id: self.token_id,
        }
    }
}

type Slot = Arc<Mutex<Option<Cached>>>;

/// Lends access tokens for the entries this daemon owns.
#[derive(Default)]
pub(crate) struct LeaseBroker {
    refresher: RwLock<Option<Arc<dyn Refresher>>>,
    /// One slot per entry; its lock serializes that entry's refreshes.
    slots: Mutex<BTreeMap<String, Slot>>,
}

impl LeaseBroker {
    /// Plugs in the account side; `None` lends nothing.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the daemon plugs in a refresher once it owns one")
    )]
    pub(crate) fn set_refresher(&self, refresher: Option<Arc<dyn Refresher>>) {
        *self
            .refresher
            .write()
            .unwrap_or_else(PoisonError::into_inner) = refresher;
        lock(&self.slots).clear();
    }

    fn refresher(&self) -> Option<Arc<dyn Refresher>> {
        self.refresher
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// A grant for `entry_id` to `requester`. With fleet state (`members`),
    /// only a live member may borrow. Blocking: a refresh may reach the
    /// provider.
    pub(crate) fn lease(
        &self,
        entry_id: &str,
        rejected: Option<[u8; 32]>,
        requester: Option<&MemberId>,
        members: Option<&Members>,
        now_secs: u64,
    ) -> Result<LeaseGrant, LeaseError> {
        if let Some(members) = members
            && !requester.is_some_and(|member| members.live.contains(member))
        {
            return Err(LeaseError::Forbidden);
        }
        let refresher = self.refresher().ok_or(LeaseError::NotOwner)?;
        if !refresher.owns(entry_id) {
            return Err(LeaseError::NotOwner);
        }
        if !refresher.may_lend(entry_id, requester) {
            return Err(LeaseError::Forbidden);
        }
        let slot = self.slot(entry_id)?;
        let mut cached = lock(&slot);
        if let Some(grant) = cached.as_ref()
            && reusable(grant, rejected, now_secs)
        {
            return Ok(grant.grant());
        }
        let fresh = match refresher.refresh(entry_id) {
            Ok(fresh) => fresh,
            Err(error) => {
                *cached = None;
                if error == RefreshError::NotOwner {
                    drop(cached);
                    lock(&self.slots).remove(entry_id);
                    return Err(LeaseError::NotOwner);
                }
                tracing::debug!(entry_id, "vault lease refresh failed");
                return Err(LeaseError::Refresh);
            }
        };
        let grant = Cached {
            token_id: token_id(&fresh.access_token),
            expires_at_secs: fresh
                .expires_at_secs
                .min(now_secs.saturating_add(MAX_LEASE_SECS)),
            access_token: fresh.access_token,
        };
        if !grant.grant().valid() || grant.expires_at_secs <= now_secs {
            *cached = None;
            return Err(LeaseError::Refresh);
        }
        tracing::debug!(
            entry_id,
            expires_at_secs = grant.expires_at_secs,
            "vault lease refreshed"
        );
        let issued = grant.grant();
        *cached = Some(grant);
        Ok(issued)
    }

    fn slot(&self, entry_id: &str) -> Result<Slot, LeaseError> {
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.get(entry_id) {
            return Ok(Arc::clone(slot));
        }
        if slots.len() >= MAX_GRANTS {
            return Err(LeaseError::Busy);
        }
        let slot = Slot::default();
        slots.insert(entry_id.to_owned(), Arc::clone(&slot));
        Ok(slot)
    }
}

/// Whether a cached grant may go out again: not near its end, and not the
/// one the member says was refused. A refused id that is not the cached
/// one names an older token, already replaced.
fn reusable(grant: &Cached, rejected: Option<[u8; 32]>, now_secs: u64) -> bool {
    grant.expires_at_secs > now_secs.saturating_add(RENEW_MARGIN_SECS)
        && rejected != Some(grant.token_id)
}

/// The id a grant's token goes by: its SHA-256, never the token.
pub(crate) fn token_id(token: &SecretString) -> [u8; 32] {
    Sha256::digest(token.expose_secret().as_bytes()).into()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
