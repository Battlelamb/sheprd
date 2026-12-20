//! Fleet vault sync and unlock-method actions on [`DesktopVault`]: Sync
//! now, pushing each saved or deleted entry while the vault is unlocked,
//! enrolling a paired phone, removing a method, and checking for a GPG
//! card. Each runs on a background worker through `DesktopVault::run`.
//!
//! Who this computer is in the fleet, which members opted in with which
//! X-Wing keys, and how to reach a daemon come from a [`SyncSource`]. With
//! none installed, entries stay on this computer and Sync now says why.

use super::{
    Busy, DesktopVault,
    backend::Backend,
    error::{Error, Result},
    sync_client::{Peer, Recorded, SyncReport, SyncStatus, SyncTransport},
    unlockers::{CardKey, check_card_gpg},
};
use gpui::{App, BorrowAppContext as _};
use sheprd_credentials::vault::{Entry, LockEvent, Member, Role, UnlockMethod, VaultKey};
use std::sync::Arc;

/// Where this computer stands in the fleet's vault sync.
#[derive(Clone)]
pub(crate) struct SyncContext {
    pub(crate) me: Member,
    /// Every opted-in member, this one included or not.
    pub(crate) peers: Vec<Peer>,
    pub(crate) transport: Arc<dyn SyncTransport>,
}

/// Reads the fleet's members and vault keys. Blocking; `None` while this
/// computer is in no fleet or has not turned on Receive the vault.
pub(crate) trait SyncSource: Send + Sync {
    fn context(&self) -> Result<Option<SyncContext>>;
}

/// What Settings shows about sync and unlocking, besides the snapshot.
#[derive(Default)]
pub(crate) struct SyncUi {
    pub(super) source: Option<Arc<dyn SyncSource>>,
    /// From the last sync this session.
    pub(super) status: Option<SyncStatus>,
    /// Opted-in members, from the last read of the source.
    pub(super) peers: usize,
    /// This computer's member id, from the last read of the source.
    pub(super) me: Option<String>,
    /// Opted-in phones, which may enroll to unlock.
    pub(super) phones: Vec<Peer>,
    /// The last GPG card check: the card key, or why there is none.
    pub(super) card: Option<std::result::Result<CardKey, String>>,
}

impl SyncUi {
    pub(crate) fn configured(&self) -> bool {
        self.source.is_some()
    }

    pub(crate) fn status(&self) -> Option<&SyncStatus> {
        self.status.as_ref()
    }

    pub(crate) fn peers(&self) -> usize {
        self.peers
    }

    /// Opted-in phones not yet enrolled among `methods`, by member id.
    pub(crate) fn phones_to_enroll(&self, methods: &[UnlockMethod]) -> Vec<String> {
        self.phones
            .iter()
            .map(|phone| phone.member.id.clone())
            .filter(|id| {
                !methods.iter().any(|method| {
                    matches!(method, UnlockMethod::PairedPhone { device_id } if device_id == id)
                })
            })
            .collect()
    }

    pub(crate) fn card(&self) -> Option<&std::result::Result<CardKey, String>> {
        self.card.as_ref()
    }
}

/// A saved or deleted entry to tell the fleet about.
pub(super) enum Change {
    Upsert(Entry),
    Delete(Entry),
}

/// Records `change` for every member it routes to and posts it. A failure
/// leaves the entry saved here; the queue waits for the next sync.
/// Blocking.
pub(super) fn push_change(
    backend: &Backend,
    source: &dyn SyncSource,
    key: &VaultKey,
    change: &Change,
    now: u64,
) {
    let pushed = (|| -> Result<Recorded> {
        let Some(context) = source.context()? else {
            return Ok(Recorded::LocalOnly);
        };
        let mut client = backend.sync_client(key, context.me.clone())?;
        let recorded = match change {
            Change::Upsert(entry) => client.record_upsert(entry, &context.peers, now)?,
            Change::Delete(entry) => client.record_delete(entry, &context.peers, now)?,
        };
        if matches!(recorded, Recorded::Queued(count) if count > 0) {
            // Posted now if the daemon answers; kept for Sync now if not.
            let _ = client.flush(&*context.transport);
        }
        client.save()?;
        Ok(recorded)
    })();
    if let Err(error) = pushed {
        tracing::debug!(%error, "vault change not queued for sync");
    }
}

fn phone_ids(phones: &[Peer]) -> Vec<String> {
    phones.iter().map(|phone| phone.member.id.clone()).collect()
}

fn phones(peers: &[Peer]) -> Vec<Peer> {
    peers
        .iter()
        .filter(|peer| peer.member.role == Role::Phone)
        .cloned()
        .collect()
}

impl DesktopVault {
    pub(crate) fn sync_ui(&self) -> &SyncUi {
        &self.sync
    }

    /// Installs where sync learns the fleet, and reads it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_sync_source(cx: &mut App, source: Option<Arc<dyn SyncSource>>) {
        Self::ensure(cx);
        cx.update_global::<Self, _>(|vault, _| {
            vault.sync = SyncUi {
                source,
                ..SyncUi::default()
            };
        });
        Self::read_sync_source(cx);
    }

    /// Reads the fleet's opted-in members again, without unlocking.
    pub(crate) fn read_sync_source(cx: &mut App) {
        let Some(source) = cx.try_global::<Self>().and_then(|v| v.sync.source.clone()) else {
            return;
        };
        let task = cx
            .background_executor()
            .spawn(async move { source.context() });
        cx.spawn(async move |cx| {
            let context = task.await;
            cx.update(|cx| {
                if cx.try_global::<Self>().is_none() {
                    return;
                }
                let (before, after) = cx.update_global::<Self, _>(|vault, _| {
                    let before = phone_ids(&vault.sync.phones);
                    match context {
                        Ok(Some(context)) => {
                            vault.sync.peers = context.peers.len();
                            vault.sync.phones = phones(&context.peers);
                            vault.sync.me = Some(context.me.id);
                        }
                        Ok(None) => {
                            vault.sync.peers = 0;
                            vault.sync.phones.clear();
                            vault.sync.me = None;
                        }
                        Err(error) => vault.error = Some(error.to_string()),
                    }
                    (before, phone_ids(&vault.sync.phones))
                });
                // A phone gone from the fleet ends the window it granted.
                Self::phones_removed(cx, &before, &after);
                cx.refresh_windows();
            });
        })
        .detach();
    }

    /// "Sync now": pushes what waits, pulls and merges what came, and
    /// pushes what the pull asked for. Unlocks once if locked.
    pub(crate) fn sync_now(cx: &mut App) -> bool {
        let Some(vault) = cx.try_global::<Self>() else {
            return false;
        };
        let Some(source) = vault.sync.source.clone() else {
            cx.update_global::<Self, _>(|vault, _| {
                vault.error = Some(Error::SyncUnavailable.to_string());
            });
            cx.refresh_windows();
            return false;
        };
        Self::run(
            cx,
            Busy::Syncing,
            true,
            move |backend, key| {
                let key = key.ok_or(Error::KeyLost)?;
                let context = source.context()?.ok_or(Error::SyncUnavailable)?;
                let mut client = backend.sync_client(&key, context.me.clone())?;
                let report = client.sync(
                    &*context.transport,
                    &context.peers,
                    super::service::unix_now(),
                )?;
                Ok((client.status(context.peers.len()), context, report))
            },
            Box::new(
                |vault, (status, context, report): (SyncStatus, SyncContext, SyncReport), _| {
                    let before = phone_ids(&vault.sync.phones);
                    vault.sync.peers = context.peers.len();
                    vault.sync.phones = phones(&context.peers);
                    let after = phone_ids(&vault.sync.phones);
                    for gone in before.iter().filter(|id| !after.contains(id)) {
                        vault.lock_event(&LockEvent::PhoneRemoved {
                            device_id: gone.clone(),
                        });
                    }
                    vault.sync.me = Some(context.me.id);
                    vault.sync.status = Some(status);
                    vault.notice = (!report.pull.conflicts.is_empty()).then(|| {
                        crate::i18n::fl!(
                            "settings-vault-sync-conflicts",
                            names = report.pull.conflicts.join(", ")
                        )
                    });
                },
            ),
        )
    }

    /// Enrolls the opted-in phone `phone_id` to unlock this vault.
    pub(crate) fn enroll_phone(cx: &mut App, phone_id: String) -> bool {
        let Some(vault) = cx.try_global::<Self>() else {
            return false;
        };
        let (Some(me), Some(phone)) = (
            vault.sync.me.clone(),
            vault
                .sync
                .phones
                .iter()
                .find(|phone| phone.member.id == phone_id)
                .cloned(),
        ) else {
            return false;
        };
        Self::run(
            cx,
            Busy::Enrolling,
            true,
            move |backend, key| {
                let key = key.ok_or(Error::KeyLost)?;
                backend.enroll_phone(&key, &me, &phone.member.id, &phone.public)
            },
            Box::new(|_, (), _| {}),
        )
    }

    /// Removes `method`; the last one stays. Removing a paired phone ends
    /// the window it granted.
    pub(crate) fn remove_method(cx: &mut App, method: UnlockMethod) -> bool {
        let removed = method.clone();
        Self::run(
            cx,
            Busy::Removing,
            false,
            move |backend, _| backend.remove_method(&method).map(drop),
            Box::new(move |vault, (), _| {
                if let UnlockMethod::PairedPhone { device_id } = removed {
                    vault.lock_event(&LockEvent::PhoneRemoved { device_id });
                }
            }),
        )
    }

    /// Looks for a GPG key on a smartcard or security key.
    pub(crate) fn check_card(cx: &mut App) -> bool {
        Self::run(
            cx,
            Busy::CheckingCard,
            false,
            |_, _| Ok(check_card_gpg(None).map_err(|error| error.to_string())),
            Box::new(|vault, card, _| vault.sync.card = Some(card)),
        )
    }
}
