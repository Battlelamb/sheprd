//! The desktop vault as the app sees it: a global holding what Settings >
//! Vault and the secret card draw (the entries without values, the lock
//! state, a revealed value) and starting each action on a background
//! worker. The UI thread only flips a busy flag, so a click shows at once.

#[cfg(not(test))]
use super::keys::KeyringSource;
use super::{
    Busy,
    backend::{Backend, Snapshot},
    error::{Error, Result},
    matching::find_match,
    session::{Lock, REVEAL_FOR, Revealed},
    sync_service::{Change, SyncUi, push_change},
};
use gpui::{App, BorrowAppContext as _, Global};
use secrecy::SecretString;
use sheprd_credentials::vault::{
    Absorbed, LockEvent, NewEntry, UNLOCK_WINDOW, UnlockDuration, VaultKey,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The desktop vault's state on the UI thread.
#[derive(Default)]
pub(crate) struct DesktopVault {
    /// `None` where Sheprd has no config directory, and in unit tests
    /// unless one installs a backend.
    backend: Option<Arc<Backend>>,
    snapshot: Option<Snapshot>,
    reading: bool,
    /// A change landed while a read ran: read again after it.
    reread: bool,
    busy: Option<Busy>,
    pub(super) error: Option<String>,
    pub(super) notice: Option<String>,
    lock: Lock,
    revealed: Option<Revealed>,
    reveal_seq: u64,
    /// Each worktree's normalized origin, `None` while resolving or when
    /// it has none.
    repositories: HashMap<PathBuf, Option<String>>,
    /// Fleet sync and unlock methods (`super::sync_service`).
    pub(super) sync: SyncUi,
}

impl Global for DesktopVault {}

/// What a finished action reports, besides its error.
pub(super) type Done<T> = Box<dyn FnOnce(&mut DesktopVault, T, &mut App)>;

impl DesktopVault {
    /// Installs the vault on first use and reads its list.
    pub(crate) fn ensure(cx: &mut App) {
        if cx.has_global::<Self>() {
            return;
        }
        cx.set_global(Self {
            backend: default_backend(),
            ..Self::default()
        });
        // Quitting wipes the window's key before the process ends.
        cx.on_app_quit(|cx| {
            Self::on_lock_event(cx, &LockEvent::Quit);
            async {}
        })
        .detach();
        // Screen lock, sleep, and user switch end the window too.
        #[cfg(not(test))]
        if cx.global::<Self>().backend.is_some() {
            super::os_lock::start(cx);
        }
        Self::refresh(cx);
    }

    /// Installs `backend` in place of the user's vault.
    #[cfg(test)]
    pub(crate) fn install_with(backend: Backend, cx: &mut App) {
        cx.set_global(Self {
            backend: Some(Arc::new(backend)),
            ..Self::default()
        });
        Self::refresh(cx);
    }

    /// Installs a vault in `dir` whose keys live in memory.
    #[cfg(test)]
    pub(crate) fn install_for_tests(dir: PathBuf, cx: &mut App) {
        let keys = super::keys::MemorySource::default();
        let presence = super::unlockers::TestPresence::granted();
        Self::install_with(Backend::new(dir, Box::new(keys), presence), cx);
    }

    pub(crate) fn get(cx: &App) -> Option<&Self> {
        cx.try_global::<Self>()
    }

    pub(crate) fn available(&self) -> bool {
        self.backend.is_some()
    }

    pub(crate) fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    pub(crate) fn reading(&self) -> bool {
        self.reading && self.snapshot.is_none()
    }

    pub(crate) fn busy(&self) -> Option<Busy> {
        self.busy
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(crate) fn is_unlocked(&self, now: Instant) -> bool {
        self.lock.is_unlocked(now)
    }

    pub(crate) fn remaining_secs(&self, now: Instant) -> Option<u64> {
        self.lock.remaining_secs(now)
    }

    /// Whether a lock event has anything to end: an open window or a
    /// revealed value.
    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn holds_secret(&self, now: Instant) -> bool {
        self.lock.is_unlocked(now) || self.revealed.is_some()
    }

    /// The value shown for `name`, and the seconds before it hides.
    pub(crate) fn revealed(&self, name: &str, now: Instant) -> Option<(&SecretString, u64)> {
        self.revealed
            .as_ref()
            .filter(|revealed| revealed.name == name && revealed.visible(now))
            .map(|revealed| (&revealed.value, revealed.remaining_secs(now)))
    }

    /// This computer's ids in scopes: its fleet member id first, then the
    /// id the vault made for it.
    pub(crate) fn computers(&self, cx: &App) -> Vec<String> {
        crate::fleet::Fleet::me(cx)
            .into_iter()
            .chain(self.snapshot.as_ref().map(|s| s.device.clone()))
            .collect()
    }

    /// The entry that may answer a request for `key` in the worktree at
    /// `root`, read from the list alone: no unlock.
    pub(crate) fn matching(cx: &App, key: &str, root: Option<&Path>) -> Option<String> {
        let vault = Self::get(cx)?;
        let snapshot = vault.snapshot.as_ref()?;
        let repository = root.and_then(|root| vault.repositories.get(root).cloned().flatten());
        vault.computers(cx).iter().find_map(|computer| {
            find_match(&snapshot.entries, key, computer, repository.as_deref())
                .map(|entry| entry.name.clone())
        })
    }

    /// Starts reading the origin of the worktree at `root`, once.
    pub(crate) fn want_repository(cx: &mut App, root: &Path) {
        let Some(vault) = cx.try_global::<Self>() else {
            return;
        };
        if vault.backend.is_none() || vault.repositories.contains_key(root) {
            return;
        }
        let root = root.to_path_buf();
        cx.update_global::<Self, _>(|vault, _| {
            vault.repositories.insert(root.clone(), None);
        });
        let task = cx.background_executor().spawn({
            let root = root.clone();
            async move { origin(&root) }
        });
        cx.spawn(async move |cx| {
            let origin = task.await;
            if origin.is_some() {
                cx.update(|cx| {
                    cx.update_global::<Self, _>(|vault, _| {
                        vault.repositories.insert(root, origin);
                    });
                    cx.refresh_windows();
                });
            }
        })
        .detach();
    }

    /// Reads the list again.
    pub(crate) fn refresh(cx: &mut App) {
        let Some(backend) = cx.try_global::<Self>().and_then(|v| v.backend.clone()) else {
            return;
        };
        if cx.global::<Self>().reading {
            cx.update_global::<Self, _>(|vault, _| vault.reread = true);
            return;
        }
        cx.update_global::<Self, _>(|vault, _| vault.reading = true);
        let task = cx
            .background_executor()
            .spawn(async move { backend.snapshot() });
        cx.spawn(async move |cx| {
            let snapshot = task.await;
            cx.update(|cx| {
                let again = cx.update_global::<Self, _>(|vault, _| {
                    vault.reading = false;
                    match snapshot {
                        Ok(snapshot) => vault.snapshot = Some(snapshot),
                        Err(error) => vault.error = Some(error.to_string()),
                    }
                    std::mem::take(&mut vault.reread)
                });
                if again {
                    Self::refresh(cx);
                }
                cx.refresh_windows();
            });
        })
        .detach();
    }

    /// Runs `job` on a worker, with the vault key when `needs_key` (the
    /// window's, or a one-time unlock's), then `done` on the UI thread and
    /// a fresh list. False, and nothing runs, while another action does.
    pub(super) fn run<T: Send + 'static>(
        cx: &mut App,
        busy: Busy,
        needs_key: bool,
        job: impl FnOnce(&Backend, Option<VaultKey>) -> Result<T> + Send + 'static,
        done: Done<T>,
    ) -> bool {
        let Some(vault) = cx.try_global::<Self>() else {
            return false;
        };
        let Some(backend) = vault.backend.clone() else {
            return false;
        };
        if vault.busy.is_some() {
            return false;
        }
        let key = cx.update_global::<Self, _>(|vault, _| {
            vault.busy = Some(busy);
            vault.error = None;
            vault.notice = None;
            needs_key.then(|| vault.lock.key(Instant::now())).flatten()
        });
        cx.refresh_windows();
        let task = cx.background_executor().spawn(async move {
            let key = match key {
                Some(key) => Some(key),
                None if needs_key => Some(backend.unlock()?),
                None => None,
            };
            job(&backend, key)
        });
        cx.spawn(async move |cx| {
            let result = task.await;
            cx.update(|cx| {
                let ok = cx.update_global::<Self, _>(|vault, _| {
                    vault.busy = None;
                    match result {
                        Ok(value) => Some(value),
                        Err(error) => {
                            vault.error = Some(error.to_string());
                            None
                        }
                    }
                });
                if let Some(value) = ok {
                    // Takes the global out so `done` may use `cx` too.
                    let mut vault = cx.remove_global::<Self>();
                    done(&mut vault, value, cx);
                    cx.set_global(vault);
                }
                Self::refresh(cx);
                cx.refresh_windows();
            });
        })
        .detach();
        true
    }

    /// Unlocks for `duration` and absorbs Sheprd's waiting credentials.
    pub(crate) fn unlock(cx: &mut App, duration: UnlockDuration) -> bool {
        Self::run(
            cx,
            Busy::Unlocking,
            true,
            |backend, key| {
                let key = key.ok_or(Error::KeyLost)?;
                let absorbed = backend.absorb(&key, unix_now())?;
                Ok((key, absorbed))
            },
            Box::new(move |vault, (key, absorbed), cx| {
                vault.lock.grant(key, duration, Instant::now());
                vault.notice = absorbed_notice(&absorbed);
                if duration == UnlockDuration::TenMinutes {
                    schedule_expiry(cx);
                }
            }),
        )
    }

    /// Absorbs Sheprd's waiting credentials, unlocking once if locked.
    pub(crate) fn absorb(cx: &mut App) -> bool {
        Self::run(
            cx,
            Busy::Absorbing,
            true,
            |backend, key| backend.absorb(&key.ok_or(Error::KeyLost)?, unix_now()),
            Box::new(|vault, absorbed, _| vault.notice = absorbed_notice(&absorbed)),
        )
    }

    /// Saves an entry; `previous` names the one being edited, and `value`
    /// `None` keeps its value. `saved` runs once it is on disk.
    pub(crate) fn save(
        cx: &mut App,
        entry: NewEntry,
        value: Option<SecretString>,
        previous: Option<String>,
        saved: impl FnOnce(&mut App) + 'static,
    ) -> bool {
        let source = cx.try_global::<Self>().and_then(|v| v.sync.source.clone());
        Self::run(
            cx,
            Busy::Saving,
            true,
            move |backend, key| {
                let key = key.ok_or(Error::KeyLost)?;
                let renamed = previous
                    .as_deref()
                    .filter(|previous| *previous != entry.name)
                    .map(|previous| backend.find(previous))
                    .transpose()?
                    .flatten();
                let saved = backend.put(&key, entry, value, previous.as_deref(), unix_now())?;
                if let Some(source) = source {
                    let now = unix_now();
                    // A rename keeps its id, so it is one update; an
                    // entry whose id changed anyway reaches peers as a
                    // deletion.
                    if let Some(old) = renamed.filter(|old| old.id != saved.id) {
                        push_change(backend, &*source, &key, &Change::Delete(old), now);
                    }
                    push_change(backend, &*source, &key, &Change::Upsert(saved), now);
                }
                Ok(())
            },
            Box::new(move |_, (), cx| saved(cx)),
        )
    }

    /// Deletes `name`. While unlocked, the fleet hears of it too; a
    /// locked delete stays on this computer.
    pub(crate) fn delete(cx: &mut App, name: String) -> bool {
        let sync = cx.try_global::<Self>().and_then(|v| v.sync.source.clone());
        let key = match sync {
            Some(_) => cx.update_global::<Self, _>(|vault, _| vault.lock.key(Instant::now())),
            None => None,
        };
        Self::run(
            cx,
            Busy::Deleting,
            false,
            move |backend, _| {
                let entry = backend.find(&name)?;
                backend.remove(&name)?;
                if let (Some(source), Some(key), Some(entry)) = (sync, key, entry) {
                    push_change(backend, &*source, &key, &Change::Delete(entry), unix_now());
                }
                Ok(())
            },
            Box::new(|_, (), _| {}),
        )
    }

    /// Shows `name`'s value for [`REVEAL_FOR`].
    pub(crate) fn reveal(cx: &mut App, name: String) -> bool {
        let shown = name.clone();
        Self::run(
            cx,
            Busy::Revealing,
            true,
            move |backend, key| backend.reveal(&key.ok_or(Error::KeyLost)?, &name),
            Box::new(move |vault, value, cx| {
                vault.revealed = Some(Revealed::new(shown, value, Instant::now()));
                vault.reveal_seq = vault.reveal_seq.wrapping_add(1);
                let seq = vault.reveal_seq;
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(REVEAL_FOR).await;
                    cx.update(|cx| {
                        if cx.try_global::<Self>().is_some_and(|v| v.reveal_seq == seq) {
                            cx.update_global::<Self, _>(|vault, _| vault.revealed = None);
                            cx.refresh_windows();
                        }
                    });
                })
                .detach();
            }),
        )
    }

    pub(crate) fn hide(cx: &mut App) {
        if cx.try_global::<Self>().is_some() {
            cx.update_global::<Self, _>(|vault, _| vault.revealed = None);
            cx.refresh_windows();
        }
    }

    /// Reads `name`'s value for the secret card, unlocking once if locked,
    /// and hands it to `done`; a failure shows in Settings and is passed on.
    pub(crate) fn fill(
        cx: &mut App,
        name: String,
        done: impl FnOnce(std::result::Result<SecretString, String>, &mut App) + 'static,
    ) -> bool {
        let Some(backend) = cx.try_global::<Self>().and_then(|v| v.backend.clone()) else {
            return false;
        };
        let key = cx.update_global::<Self, _>(|vault, _| vault.lock.key(Instant::now()));
        let task = cx.background_executor().spawn(async move {
            let key = match key {
                Some(key) => key,
                None => backend.unlock()?,
            };
            backend.reveal(&key, &name)
        });
        cx.spawn(async move |cx| {
            let value = task.await.map_err(|error| error.to_string());
            cx.update(|cx| done(value, cx));
        })
        .detach();
        true
    }

    /// "Lock now".
    pub(crate) fn lock_now(cx: &mut App) {
        if cx.try_global::<Self>().is_some() {
            cx.update_global::<Self, _>(|vault, _| {
                vault.lock.lock_now();
                vault.revealed = None;
            });
            cx.refresh_windows();
        }
    }

    /// Ends the window on a screen lock, sleep, user switch, a phone's
    /// removal, or quit, and hides a revealed value whatever granted it.
    pub(crate) fn on_lock_event(cx: &mut App, event: &LockEvent) {
        if cx.try_global::<Self>().is_some() {
            let changed = cx.update_global::<Self, _>(|vault, _| vault.lock_event(event));
            if changed {
                cx.refresh_windows();
            }
        }
    }

    /// [`Self::on_lock_event`] on the state alone: true when something
    /// was locked or hidden.
    pub(super) fn lock_event(&mut self, event: &LockEvent) -> bool {
        let hid = self.revealed.take().is_some();
        // A pending hide timer for the old value no longer matches.
        self.reveal_seq = self.reveal_seq.wrapping_add(1);
        let ended = self.lock.on_lock_event(event);
        hid || ended
    }

    /// Ends what a phone that left the fleet's vault sync granted: each id
    /// in `before` missing from `after`.
    pub(super) fn phones_removed(cx: &mut App, before: &[String], after: &[String]) {
        for gone in before.iter().filter(|id| !after.contains(id)) {
            Self::on_lock_event(
                cx,
                &LockEvent::PhoneRemoved {
                    device_id: gone.clone(),
                },
            );
        }
    }
}

/// Wipes the window's key when it runs out, even with nothing drawn.
fn schedule_expiry(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(UNLOCK_WINDOW + Duration::from_millis(100))
            .await;
        cx.update(|cx| {
            if cx.try_global::<DesktopVault>().is_some()
                && cx.update_global::<DesktopVault, _>(|vault, _| vault.lock.expire(Instant::now()))
            {
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

fn absorbed_notice(absorbed: &Absorbed) -> Option<String> {
    let count = absorbed.added.len() + absorbed.updated.len();
    if count == 0 && absorbed.conflicts.is_empty() {
        return None;
    }
    Some(crate::i18n::fl!(
        "settings-vault-absorbed",
        count = count,
        conflicts = absorbed.conflicts.len()
    ))
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(not(test))]
fn default_backend() -> Option<Arc<Backend>> {
    let dir = Backend::default_dir().ok()?;
    let keys = KeyringSource::new(dir.clone());
    let presence = Arc::new(super::unlockers::SystemPresence);
    Some(Arc::new(Backend::new(dir, Box::new(keys), presence)))
}

/// Unit tests never touch the person's keyring or vault.
#[cfg(test)]
fn default_backend() -> Option<Arc<Backend>> {
    None
}

/// The worktree's origin remote, normalized. Blocking.
fn origin(root: &Path) -> Option<String> {
    let output = sheprd_client::new_command("git")
        .arg("-C")
        .arg(root)
        .args(["remote", "get-url", "origin"])
        .env("PATH", sheprd_client::local_path::local_path())
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    super::matching::normalize_repository(std::str::from_utf8(&output.stdout).ok()?)
}
