//! Reading the saved tabs at launch, and the lock that makes this app
//! their only writer while it runs.

use super::{MAX_FILE_BYTES, MAX_TABS, MAX_WORKSPACES, Saved, Store, Tab, closed_projects};
use crate::state_file;
use sheprd_session::SavedWorkspace;
use std::path::PathBuf;

pub(super) fn parse(bytes: &[u8]) -> crate::Result<Saved> {
    let mut saved: Saved = serde_json::from_slice(bytes)?;
    if saved.tabs.len() > MAX_TABS || !saved.tabs.iter().all(Tab::valid) {
        return Err(crate::Error::InvalidBrowserTabs);
    }
    // A damaged workspace costs only itself: its tabs stay with their id.
    saved.workspaces.retain(SavedWorkspace::valid);
    saved.workspaces.truncate(MAX_WORKSPACES);
    Ok(saved)
}

/// How long the app waits at launch for the remote control daemon to finish
/// an edit of the saved tabs it made while the app was closed.
const OWN_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Takes ownership before reading or starting a writer. A slow phone split
/// can outlast the startup budget; failing to acquire must never fall through
/// to unlocked reads/writes that could erase its eventual commit.
pub(super) fn own(
    path: &std::path::Path,
    wait: std::time::Duration,
) -> std::io::Result<std::fs::File> {
    let lock = sheprd_session::saved::lock_path(path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)?;
    let started = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < wait => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    // i18n: data
                    "Saved tabs are being changed by another client; try opening Sheprd again shortly",
                ));
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

impl Store {
    pub(crate) fn path() -> Option<PathBuf> {
        crate::preferences::state_dir().map(|dir| dir.join("browser-tabs.json"))
    }

    /// Called before starting GPUI, like the window state. A missing or
    /// damaged file starts with no tabs.
    /// A secondary app reads them without taking ownership and never saves
    /// them: the primary owns them (see [`crate::instance`]).
    pub(crate) fn load() -> std::io::Result<Self> {
        if crate::instance::is_secondary() {
            return Ok(Self::read_only_at(Self::path()));
        }
        Self::load_at(Self::path(), OWN_WAIT)
    }

    pub(super) fn load_at(
        path: Option<PathBuf>,
        wait: std::time::Duration,
    ) -> std::io::Result<Self> {
        let owner = path.as_deref().map(|path| own(path, wait)).transpose()?;
        Ok(Self::read_at(path, owner))
    }

    /// The tabs at `path` as they are now, kept in memory only: no lock is
    /// taken and nothing is written back.
    pub(super) fn read_only_at(path: Option<PathBuf>) -> Self {
        Self::read_at(path, None)
    }

    /// The tabs at `path`, saved back only while `owner` holds them.
    fn read_at(path: Option<PathBuf>, owner: Option<std::fs::File>) -> Self {
        let owned = owner.is_some();
        let saved = path
            .as_deref()
            .map(|path| {
                state_file::read(path, MAX_FILE_BYTES).and_then(|bytes| {
                    bytes.as_deref().map_or(
                        Ok(Saved {
                            tabs: Vec::new(),
                            workspaces: Vec::new(),
                            synced: Default::default(),
                            mixed: Default::default(),
                        }),
                        parse,
                    )
                })
            })
            .transpose()
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "Cannot restore browser tabs");
                None
            });
        let (tabs, workspaces, synced, mixed) = saved.map_or_else(Default::default, |saved| {
            (saved.tabs, saved.workspaces, saved.synced, saved.mixed)
        });
        let (projects, project_writer, project_owner) =
            closed_projects::load(path.as_deref(), owned.then_some(OWN_WAIT));
        let writer = path.filter(|_| owned).and_then(|path| {
            match state_file::Writer::start("browser-tabs", path) {
                Ok(writer) => Some(writer),
                Err(error) => {
                    tracing::warn!(%error, "Cannot start browser-tab worker");
                    None
                }
            }
        });
        let mut store = Self::with_tabs(tabs, writer);
        store.workspaces = workspaces;
        store.synced = synced;
        store.mixed = mixed;
        store.closed_projects = projects;
        store.closed_project_writer = project_writer;
        store._closed_project_owner = project_owner;
        store._owner = owner;
        store
    }
}
