//! The providers the user let read another app's Keychain item, such as Zed's
//! sign-in. Reading one makes macOS ask, so nothing asks until the user
//! presses Allow in that provider's usage panel. The answer is kept across
//! launches, so a user who chose "Always Allow" sees numbers at startup
//! without asking again; a denial takes the grant back so a later launch does
//! not ask in the background.

use super::{model::Provider, registry};
use crate::state_file;
use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

const MAX_FILE_BYTES: u64 = 16 * 1024;

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    providers: BTreeSet<String>,
}

#[derive(Default)]
pub(crate) struct KeychainGrants {
    granted: HashSet<Provider>,
    path: Option<PathBuf>,
    /// Changes made here not yet saved, by provider id: granted or not.
    pending: Arc<Mutex<BTreeMap<String, bool>>>,
}

impl Global for KeychainGrants {}

impl KeychainGrants {
    fn path() -> Option<PathBuf> {
        crate::preferences::state_dir().map(|dir| dir.join("usage-keychain.json"))
    }

    /// Called before starting GPUI. A missing or damaged file grants nothing.
    pub(crate) fn load() -> Self {
        let path = Self::path();
        let granted = path
            .as_deref()
            .and_then(|path| match state_file::read(path, MAX_FILE_BYTES) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::warn!(%error, "Cannot read usage Keychain grants");
                    None
                }
            })
            .and_then(|bytes| parse_saved(&bytes).ok())
            .unwrap_or_default();
        Self {
            granted,
            path,
            ..Self::default()
        }
    }

    pub(crate) fn install(self, cx: &mut App) {
        cx.set_global(self);
    }

    pub(crate) fn granted(cx: &App) -> HashSet<Provider> {
        cx.try_global::<Self>()
            .map(|grants| grants.granted.clone())
            .unwrap_or_default()
    }

    pub(crate) fn grant(provider: Provider, cx: &mut App) {
        Self::change(cx, provider, true);
    }

    /// Takes the grant back, from either app: a secondary saves no grant
    /// (see [`crate::instance`]) but still saves a denial, so a later launch
    /// never reads that Keychain item without asking.
    pub(crate) fn revoke(provider: Provider, cx: &mut App) {
        Self::change(cx, provider, false);
    }

    /// Applies the change here, and saves it off the UI thread when it
    /// changed anything.
    fn change(cx: &mut App, provider: Provider, granted: bool) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        let grants = cx.global_mut::<Self>();
        let changed = if granted {
            grants.granted.insert(provider)
        } else {
            grants.granted.remove(&provider)
        };
        if !changed || (granted && crate::instance::is_secondary()) {
            return;
        }
        let Some(path) = grants.path.clone() else {
            return;
        };
        let pending = grants.pending.clone();
        pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(provider.id().to_owned(), granted);
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = save_changes(&path, &pending) {
                    tracing::warn!(%error, "Cannot save usage Keychain grants");
                }
            })
            .detach();
    }
}

/// Applies the changes waiting in `pending` to the grants saved at `path` as
/// they are now, one app at a time: each app saves only what it changed, so
/// neither puts back a grant the other took away. Whichever save runs first
/// takes every change waiting, the newest for each provider. Blocking.
pub(super) fn save_changes(
    path: &Path,
    pending: &Mutex<BTreeMap<String, bool>>,
) -> crate::Result<()> {
    let parent = path.parent().ok_or(crate::Error::MissingStateRoot)?;
    std::fs::create_dir_all(parent)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("json.lock"))?;
    lock.lock()?;
    let changes = std::mem::take(&mut *pending.lock().unwrap_or_else(PoisonError::into_inner));
    if changes.is_empty() {
        return Ok(());
    }
    // A damaged copy grants nothing, as at launch.
    let mut saved: Saved = state_file::read(path, MAX_FILE_BYTES)?
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    for (id, granted) in changes {
        if granted {
            saved.providers.insert(id);
        } else {
            saved.providers.remove(&id);
        }
    }
    state_file::replace(path, &saved)
}

/// Known providers only: an id this build does not have grants nothing.
pub(super) fn parse_saved(bytes: impl AsRef<[u8]>) -> serde_json::Result<HashSet<Provider>> {
    let saved: Saved = serde_json::from_slice(bytes.as_ref())?;
    Ok(saved
        .providers
        .iter()
        .filter_map(|id| registry::find(id))
        .collect())
}
