//! Host-side persistence for worktree-scoped right-sidebar panels.
//!
//! Panels live under `<state>/sheprd/chats/worktree-rail/<worktree-uuid>/<id>.json`,
//! one private atomic file per panel, so automations (`sheprd-automate`),
//! agents (`sheprd-acp rail-mcp`), and CLI callers (`sheprd chat rail --worktree`)
//! can publish findings and progress bars concurrently without lock contention,
//! and every chat tab open in the same worktree sees them automatically.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use uuid::Uuid;

use crate::{
    MAX_WORKTREE_RAIL_PANELS, RailError, RailSource, WorktreeRailPanel,
    rail::{MAX_PANEL_BYTES, valid_id},
};

/// Maximum serialized bytes read for one stored [`WorktreeRailPanel`] file
/// (panel body plus metadata fields).
const MAX_STORED_BYTES: u64 = (MAX_PANEL_BYTES + 2048) as u64;
/// Maximum directory entries inspected when listing one worktree's panels.
const MAX_DIR_ENTRIES: usize = MAX_WORKTREE_RAIL_PANELS * 8;
/// Maximum worktree directories scanned when pruning an interrupted run.
const MAX_WORKTREE_DIRS: usize = 512;

/// Why a worktree rail store operation failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    InvalidPanel(#[from] RailError),
    #[error("the worktree already keeps {MAX_WORKTREE_RAIL_PANELS} rail panels")]
    Limit,
    #[error("no state directory is available for worktree rail panels")]
    NoDir,
    #[error("failed to read or write worktree rail state: {0}")]
    Io(#[from] io::Error),
    #[error("failed to encode worktree rail panel: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Change-detection snapshot of one worktree's rail directory.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Fingerprint {
    entries: Vec<EntryStamp>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct EntryStamp {
    name: OsString,
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    ino: u64,
    /// Of the file's bytes: two writes of one length can share a tick of
    /// the clock elsewhere, and no stable file id tells them apart.
    #[cfg(not(unix))]
    hash: u64,
}

/// The private directory holding per-worktree rail panels on this host.
pub fn worktree_rail_dir() -> Option<PathBuf> {
    worktree_rail_dir_with(|name| std::env::var_os(name))
}

/// [`worktree_rail_dir`] with the environment supplied, for tests.
pub fn worktree_rail_dir_with(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name| var(name).filter(|value| !value.is_empty());
    #[cfg(windows)]
    let root = var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| var("LOCALAPPDATA").map(PathBuf::from))
        .or_else(|| {
            var("USERPROFILE").map(|home| PathBuf::from(home).join("AppData").join("Local"))
        })
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local").join("state")));
    #[cfg(not(windows))]
    let root = var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local").join("state")));
    Some(
        crate::state_layout::CHATS
            .resolve(&root?)
            .join("worktree-rail"),
    )
}

/// Resolves `path` to its Git worktree root (the nearest ancestor holding a
/// `.git` directory or linked-worktree `.git` file), or canonicalizes `path`
/// itself when not inside a Git checkout.
pub fn resolve_worktree_root(path: &Path) -> PathBuf {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    for ancestor in canonical.ancestors() {
        if ancestor.join(".git").exists() {
            return ancestor.to_path_buf();
        }
    }
    canonical
}

/// Storage directory under `base` for `worktree_root`.
pub fn worktree_dir(base: &Path, worktree_root: &Path) -> PathBuf {
    let key = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        worktree_root.to_string_lossy().as_bytes(),
    );
    base.join(key.hyphenated().to_string())
}

fn panel_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// Reads a lightweight metadata fingerprint of `worktree_root`'s panels so a
/// chat session can avoid reparsing JSON when nothing changed.
pub fn fingerprint_in(base: &Path, worktree_root: &Path) -> Fingerprint {
    let dir = worktree_dir(base, worktree_root);
    let Ok(read_dir) = fs::read_dir(&dir) else {
        return Fingerprint::default();
    };
    let mut entries = Vec::new();
    for entry in read_dir.flatten().take(MAX_DIR_ENTRIES) {
        let name = entry.file_name();
        if !name.to_string_lossy().ends_with(".json") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        #[cfg(unix)]
        let ino = {
            use std::os::unix::fs::MetadataExt as _;
            meta.ino()
        };
        #[cfg(not(unix))]
        let hash = {
            use std::hash::{DefaultHasher, Hash as _, Hasher as _};
            let mut hasher = DefaultHasher::new();
            // One being replaced has another hash by the next check.
            crate::private::read_up_to(&entry.path(), MAX_STORED_BYTES)
                .unwrap_or_default()
                .hash(&mut hasher);
            hasher.finish()
        };
        entries.push(EntryStamp {
            name,
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            ino,
            #[cfg(not(unix))]
            hash,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Fingerprint { entries }
}

/// Lists all valid worktree panels stored for `worktree_root` under `base`,
/// sorted deterministically (pinned first, then automations, then agents, then
/// by panel id).
pub fn list_in(base: &Path, worktree_root: &Path) -> Result<Vec<WorktreeRailPanel>> {
    let dir = worktree_dir(base, worktree_root);
    let read_dir = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut panels = Vec::new();
    for entry in read_dir.flatten().take(MAX_DIR_ENTRIES) {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = crate::private::read_up_to(&path, MAX_STORED_BYTES) else {
            continue;
        };
        if bytes.len() as u64 > MAX_STORED_BYTES {
            continue;
        }
        let Ok(parsed) = serde_json::from_slice::<WorktreeRailPanel>(&bytes) else {
            continue;
        };
        if parsed.validate().is_err() {
            continue;
        }
        if panels
            .iter()
            .any(|existing: &WorktreeRailPanel| existing.panel.id == parsed.panel.id)
        {
            continue;
        }
        panels.push(parsed);
    }
    panels.sort_by(|a, b| {
        let source_rank = |source: RailSource| match source {
            RailSource::Automation => 0u8,
            RailSource::Agent => 1u8,
        };
        (!a.panel.pinned, source_rank(a.source), &a.panel.id).cmp(&(
            !b.panel.pinned,
            source_rank(b.source),
            &b.panel.id,
        ))
    });
    panels.truncate(MAX_WORKTREE_RAIL_PANELS);
    Ok(panels)
}

/// Acquires an exclusive advisory lock on `dir/.lock` so concurrent writers
/// coordinate the [`MAX_WORKTREE_RAIL_PANELS`] count check and file insertion.
fn lock_worktree_dir(dir: &Path) -> Result<fs::File> {
    lock_in(dir, ".lock")
}

/// Holds off every other caller of this on the host until the returned file
/// is dropped, for one that reads a panel, a chat tab's or a worktree's, and
/// writes it back changed. `base` is [`worktree_rail_dir`], made if missing.
pub fn lock_updates_in(base: &Path) -> Result<fs::File> {
    lock_in(base, ".update.lock")
}

/// Locks the file `name` in the private directory `dir`, making both.
fn lock_in(dir: &Path, name: &str) -> Result<fs::File> {
    crate::private::create_dir(dir)?;
    let lock_path = dir.join(name);
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(&lock_path)?;
    file.lock()?;
    Ok(file)
}

/// Inserts or replaces `entry` for `worktree_root` under `base`.
pub fn upsert_in(base: &Path, worktree_root: &Path, entry: &WorktreeRailPanel) -> Result<()> {
    entry.validate()?;
    let bytes = serde_json::to_vec(entry)?;
    if bytes.len() as u64 > MAX_STORED_BYTES {
        return Err(Error::InvalidPanel(RailError::TooLarge));
    }
    let dir = worktree_dir(base, worktree_root);
    let _lock = lock_worktree_dir(&dir)?;
    let path = panel_path(&dir, &entry.panel.id);
    if !path.exists() {
        let existing = list_in(base, worktree_root)?;
        if existing.len() >= MAX_WORKTREE_RAIL_PANELS {
            return Err(Error::Limit);
        }
    }
    crate::private::write(&dir, &path, &bytes)?;
    Ok(())
}

/// Removes the worktree panel with `panel_id` from `worktree_root` under `base`.
/// Returns `Ok(true)` if a panel file was removed.
pub fn remove_in(base: &Path, worktree_root: &Path, panel_id: &str) -> Result<bool> {
    if !valid_id(panel_id) {
        return Err(Error::InvalidPanel(RailError::InvalidId(
            panel_id.to_owned(),
        )));
    }
    let dir = worktree_dir(base, worktree_root);
    if !dir.exists() {
        return Ok(false);
    }
    let _lock = lock_worktree_dir(&dir)?;
    let path = panel_path(&dir, panel_id);
    match fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Removes transient automation progress panels whose `run_id` is in `run_ids`
/// and whose panel id starts with `id_prefix` across all worktrees under `base`.
pub fn prune_runs_in(base: &Path, run_ids: &[i64], id_prefix: &str) {
    if run_ids.is_empty() {
        return;
    }
    let Ok(worktrees) = fs::read_dir(base) else {
        return;
    };
    for wt in worktrees.flatten().take(MAX_WORKTREE_DIRS) {
        let dir = wt.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(_lock) = lock_worktree_dir(&dir) else {
            continue;
        };
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten().take(MAX_DIR_ENTRIES) {
            let path = file.path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !stem.starts_with(id_prefix)
                || path.extension().and_then(|ext| ext.to_str()) != Some("json")
            {
                continue;
            }
            let Ok(bytes) = crate::private::read_up_to(&path, MAX_STORED_BYTES) else {
                continue;
            };
            let Ok(parsed) = serde_json::from_slice::<WorktreeRailPanel>(&bytes) else {
                continue;
            };
            if parsed.run_id.is_some_and(|id| run_ids.contains(&id)) {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

/// Lists worktree panels using the default host state directory.
pub fn list(path: &Path) -> Result<Vec<WorktreeRailPanel>> {
    let base = worktree_rail_dir().ok_or(Error::NoDir)?;
    let root = resolve_worktree_root(path);
    list_in(&base, &root)
}

/// Upserts a worktree panel using the default host state directory.
pub fn upsert(path: &Path, entry: &WorktreeRailPanel) -> Result<()> {
    let base = worktree_rail_dir().ok_or(Error::NoDir)?;
    let root = resolve_worktree_root(path);
    upsert_in(&base, &root, entry)
}

/// Removes a worktree panel using the default host state directory.
pub fn remove(path: &Path, panel_id: &str) -> Result<bool> {
    let base = worktree_rail_dir().ok_or(Error::NoDir)?;
    let root = resolve_worktree_root(path);
    remove_in(&base, &root, panel_id)
}
