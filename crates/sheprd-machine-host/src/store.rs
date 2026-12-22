//! A machine's folder on disk. Everything here reaches the disk, so it runs
//! off the main thread.

use super::{
    Error, Name, Patch, Result, Settings,
    metadata::{self, GuestMetadata, MachineCapabilities},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Write as _},
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};

pub const AUXILIARY: &str = "auxiliary.bin";
pub const DISK: &str = "disk.img";
/// EFI variable store for Linux EFI guests.
pub const EFI_VARS: &str = "efi-vars.bin";
/// Present from a machine's making until its setup guide is closed: the
/// guide shows beside its tab from its first start ([`crate::guide`]). It
/// holds [`FROM_IMAGE`] for a machine made from an image without [`READY`].
pub const GUIDE: &str = "setup-guide";
/// What [`GUIDE`] holds when the machine came from an image that may be set
/// up already: its guide waits for the agent before it shows.
pub const FROM_IMAGE: &[u8] = b"from-image";
/// Guest OS, image provenance, and versioned boot metadata (`guest.json`).
pub const GUEST_METADATA: &str = metadata::FILE;
pub const HARDWARE: &str = "hardware.bin";
pub const IDENTITY: &str = "identity.bin";
/// Present once the machine's Sheprd Agent answered with both permissions:
/// an image saved from it keeps it, and a machine made from that image starts
/// without its setup guide.
pub const READY: &str = "agent-ready";
/// Read-only NoCloud `cidata` ISO for Linux first-boot provisioning and clone
/// identity regeneration.
pub const SEED_ISO: &str = "seed.iso";
/// Optional virtio serial console output log for Linux guests.
pub const SERIAL_LOG: &str = "serial.log";
/// What the user chose, for the next boot.
pub const SETTINGS: &str = "machine.json";
/// Cross-process advisory lock protecting read-modify-write updates to
/// `machine.json` (and sibling boot/profile JSON) between `Sheprd.app` and
/// `sheprd-machine-broker`.
pub const SETTINGS_LOCK_FILE: &str = "machine.json.lock";
/// What the machine last booted with, which a saved state needs again.
const BOOTED: &str = "booted.json";
/// The saved state. It exists only while the machine is suspended: a state
/// resumed once no longer matches the disk.
pub const STATE: &str = "state.vzsave";

/// Held across a change to a machine's settings, so that a read and the write
/// it leads to are one step: the page, the command line, and the external
/// broker all change them. Paired with an advisory `flock` on
/// `<machine>/machine.json.lock` for cross-process exclusion.
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

/// Intra-process mutex + cross-process advisory `flock` guard.
struct SettingsGuard {
    _thread: MutexGuard<'static, ()>,
    _file: Option<fs::File>,
}

/// Acquires both the in-process settings mutex and an exclusive cross-process
/// advisory lock on `<folder>/machine.json.lock`.
fn lock_settings_exclusive(folder: &Path) -> Result<SettingsGuard> {
    let thread = SETTINGS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let lock_path = folder.join(SETTINGS_LOCK_FILE);
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|source| write_error(&lock_path, source))?;
    file.lock()
        .map_err(|source| write_error(&lock_path, source))?;
    Ok(SettingsGuard {
        _thread: thread,
        _file: Some(file),
    })
}

/// Acquires both the in-process settings mutex and an exclusive advisory lock
/// on `<folder>/machine.json.lock`, verifying first (and again under the lock)
/// that the machine is installed so a missing folder never gets a lock file.
fn lock_installed_settings_exclusive(folder: &Path) -> Result<SettingsGuard> {
    let thread = SETTINGS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    if !folder.join(DISK).is_file() {
        return Err(Error::NotInstalled(folder.to_owned()));
    }
    let lock_path = folder.join(SETTINGS_LOCK_FILE);
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|source| write_error(&lock_path, source))?;
    file.lock()
        .map_err(|source| write_error(&lock_path, source))?;
    if !folder.join(DISK).is_file() {
        return Err(Error::NotInstalled(folder.to_owned()));
    }
    Ok(SettingsGuard {
        _thread: thread,
        _file: Some(file),
    })
}

/// Acquires a shared advisory lock if `<folder>/machine.json.lock` already
/// exists, without creating one during read-only listings.
fn lock_settings_shared_if_present(folder: &Path) -> Option<fs::File> {
    let file = fs::File::open(folder.join(SETTINGS_LOCK_FILE)).ok()?;
    file.lock_shared().ok()?;
    Some(file)
}

/// `stat` counts blocks of this size.
const BLOCK_BYTES: u64 = 512;

/// Disk usage threshold below which a sparse disk image displays as `0.0 GB`
/// (i.e. newly created with no OS installed yet).
#[cfg(target_os = "linux")]
pub const EMPTY_DISK_BYTES: u64 = 50_000_000;

/// A machine as its folder describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub name: Name,
    pub guest: GuestMetadata,
    pub settings: Settings,
    /// Whether it is suspended, and resumes where it was. Always `false` for
    /// guests whose backend/config does not support save/restore.
    pub saved: bool,
    /// Whether the machine's agent/desktop has reported ready at least once.
    pub ready: bool,
    /// What it really takes on disk: the disk image is sparse.
    pub disk_bytes: u64,
    /// Attached read-only installer ISO from `qemu.json` for Custom QEMU VMs.
    pub custom_iso: Option<PathBuf>,
}

impl Listing {
    pub fn capabilities(&self) -> MachineCapabilities {
        self.guest.capabilities()
    }
}

/// The folder that holds every machine.
pub fn root() -> Result<PathBuf> {
    let state = sheprd_client::local_path::state_dir().ok_or(Error::NoStateDir)?;
    Ok(state.join("machines"))
}

pub fn folder(name: &Name) -> Result<PathBuf> {
    Ok(root()?.join(name.as_str()))
}

pub fn state_file(name: &Name) -> Result<PathBuf> {
    Ok(folder(name)?.join(STATE))
}

/// Every installed machine, by name.
pub fn list() -> Result<Vec<Listing>> {
    list_in(&root()?)
}

/// Resolve the directory entry's spelling by filesystem identity, including
/// aliases on case-insensitive volumes. Run on a worker, like `list`.
pub fn resolve_name(name: &Name) -> Result<Name> {
    resolve_name_in(&root()?, name)
}

/// Restored tabs may contain old aliases. Refuse to boot a disk under a
/// different live-state key, even when the filesystem accepts the alias.
pub fn require_installed_name(name: &Name) -> Result<()> {
    require_installed_name_in(&root()?, name)
}

fn require_installed_name_in(root: &Path, name: &Name) -> Result<()> {
    let installed = resolve_name_in(root, name)?;
    if installed != *name {
        return Err(Error::NameMismatch {
            requested: name.clone(),
            installed,
        });
    }
    Ok(())
}

fn resolve_name_in(root: &Path, name: &Name) -> Result<Name> {
    let requested = root.join(name.as_str());
    let metadata = fs::metadata(&requested).map_err(|source| read_error(&requested, source))?;
    for entry in fs::read_dir(root).map_err(|source| read_error(root, source))? {
        let entry = entry.map_err(|source| read_error(root, source))?;
        let Some(text) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(installed) = Name::try_from(text) else {
            continue;
        };
        let path = entry.path();
        let candidate = fs::metadata(&path).map_err(|source| read_error(&path, source))?;
        if candidate.dev() == metadata.dev()
            && candidate.ino() == metadata.ino()
            && path.join(DISK).is_file()
        {
            return Ok(installed);
        }
    }
    Err(Error::NotInstalled(requested))
}

fn list_in(root: &Path) -> Result<Vec<Listing>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(read_error(root, source)),
    };
    let mut machines: Vec<Listing> = entries
        .flatten()
        .filter_map(|entry| {
            let name = Name::try_from(entry.file_name().into_string().ok()?).ok()?;
            let folder = entry.path();
            folder
                .join(DISK)
                .is_file()
                .then(|| listing(name, &folder))?
        })
        .collect();
    machines.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    Ok(machines)
}

#[cfg(test)]
pub fn list_in_path(root: &Path) -> Result<Vec<Listing>> {
    list_in(root)
}

fn listing(name: Name, folder: &Path) -> Option<Listing> {
    let guest = match metadata::read_in(folder) {
        Ok(guest) => guest,
        Err(error) => {
            tracing::warn!(%name, %error, "Skipping machine folder with unreadable metadata");
            return None;
        }
    };
    let saved = guest.capabilities().save_restore && folder.join(STATE).is_file();
    let ready = folder.join(READY).is_file();
    #[cfg(target_os = "linux")]
    let custom_iso = if guest.os == metadata::GuestOs::Custom {
        super::backend::kvm::custom::read_in(folder)
            .ok()
            .and_then(|cfg| super::backend::kvm::custom::attached_iso(&cfg).map(PathBuf::from))
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let custom_iso = None;
    let _shared_lock = lock_settings_shared_if_present(folder);
    Some(Listing {
        name,
        guest,
        settings: read_json(&folder.join(SETTINGS)).unwrap_or_default(),
        saved,
        ready,
        disk_bytes: disk_bytes(folder),
        custom_iso,
    })
}

/// Whether the machine folder's allocated disk usage is still effectively empty
/// (`0.0 GB` sparse disk with no OS installed yet).
#[cfg(target_os = "linux")]
pub fn disk_is_empty(folder: &Path) -> bool {
    disk_bytes(folder) < EMPTY_DISK_BYTES
}

/// Attaches or replaces a read-only `.iso` installer drive in Custom QEMU
/// machine `name`'s `qemu.json`, serialized with other settings writes.
#[cfg(target_os = "linux")]
pub fn attach_custom_iso(name: &Name, iso: &Path) -> Result<()> {
    let folder = folder(name)?;
    let _held = lock_installed_settings_exclusive(&folder)?;
    super::backend::kvm::custom::attach_iso_in(&folder, iso).map(|_| ())
}

/// Ejects any attached read-only CD-ROM ISO drives from Custom QEMU machine
/// `name`'s `qemu.json`, serialized with other settings writes.
#[cfg(target_os = "linux")]
pub fn eject_custom_iso(name: &Name) -> Result<()> {
    let folder = folder(name)?;
    let _held = lock_installed_settings_exclusive(&folder)?;
    super::backend::kvm::custom::eject_iso_in(&folder).map(|_| ())
}

/// Returns the path to Custom QEMU machine `name`'s `qemu.json`, checking that
/// the machine folder and file exist.
#[cfg(target_os = "linux")]
pub fn custom_config_path(name: &Name) -> Result<PathBuf> {
    let folder = folder(name)?;
    if !folder.join(DISK).is_file() {
        return Err(Error::NotInstalled(folder));
    }
    let path = folder.join(super::backend::kvm::custom::FILE);
    if !path.is_file() {
        return Err(read_error(
            &path,
            std::io::Error::new(ErrorKind::NotFound, "qemu.json not found"),
        ));
    }
    Ok(path)
}

/// The bytes the folder's files take. Each is listed by `read_dir`, which
/// does not follow links, and a machine's folder holds no subfolders.
pub fn disk_bytes(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .map(|metadata| metadata.blocks().saturating_mul(BLOCK_BYTES))
        .sum()
}

/// Lays `patch` over machine `name`'s settings for its next boot.
fn save_settings(name: &Name, patch: &Patch) -> Result<()> {
    update_settings(name, |settings| Ok(patch.apply(settings))).map(|_| ())
}

/// Changes on their way to disk, merged per machine. One writer drains them,
/// so an older click cannot land after a newer one. There is one queue for the
/// app: a window may close with choices in it, and a new window then adds to
/// the same queue rather than racing it.
#[derive(Debug, Default)]
struct SettingsQueue(Mutex<Queued>);

static QUEUE: LazyLock<SettingsQueue> = LazyLock::new(SettingsQueue::default);

/// Queues `patch` for machine `name`'s next boot. True when no writer runs,
/// so the caller starts [`drain_settings`].
pub fn queue_settings(name: Name, patch: Patch) -> bool {
    QUEUE.push(name, patch)
}

/// What is queued for machine `name` and not yet written, to lay over what
/// its folder says.
pub fn queued_settings(name: &Name) -> Patch {
    QUEUE
        .queued()
        .pending
        .get(name)
        .copied()
        .unwrap_or_default()
}

/// Writes what is queued, and what arrives meanwhile, off the main thread.
pub fn drain_settings() -> Result<()> {
    QUEUE.drain(save_settings)
}

#[derive(Debug, Default)]
struct Queued {
    pending: HashMap<Name, Patch>,
    draining: bool,
}

impl SettingsQueue {
    fn queued(&self) -> MutexGuard<'_, Queued> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues `patch` after what waits already. True when no writer runs, so
    /// the caller starts one.
    fn push(&self, name: Name, patch: Patch) -> bool {
        let mut queued = self.queued();
        let waiting = queued.pending.entry(name).or_default();
        *waiting = waiting.then(patch);
        !std::mem::replace(&mut queued.draining, true)
    }

    /// Writes all that is queued, and what arrives meanwhile, off the main
    /// thread. It returns the last failure, after trying the rest.
    fn drain(&self, mut write: impl FnMut(&Name, &Patch) -> Result<()>) -> Result<()> {
        let mut outcome = Ok(());
        loop {
            let next = {
                let mut queued = self.queued();
                let name = queued.pending.keys().next().cloned();
                let next = name.and_then(|name| {
                    let patch = queued.pending.remove(&name)?;
                    Some((name, patch))
                });
                queued.draining = next.is_some();
                next
            };
            let Some((name, patch)) = next else {
                return outcome;
            };
            if let Err(error) = write(&name, &patch) {
                outcome = Err(error);
            }
        }
    }
}

/// Keeps what `change` makes of machine `name`'s settings for its next boot,
/// and returns it.
pub fn update_settings(
    name: &Name,
    change: impl FnOnce(Settings) -> Result<Settings>,
) -> Result<Settings> {
    update_in(&folder(name)?, change)
}

/// Like [`update_settings`], passing the machine's persisted [`metadata::GuestOs`]
/// so callers validate limits against the right guest OS (e.g. 2 GiB minimum for
/// Linux and Custom guests vs 4 GiB for macOS/Windows).
pub fn update_settings_with_guest(
    name: &Name,
    change: impl FnOnce(metadata::GuestOs, Settings) -> Result<Settings>,
) -> Result<Settings> {
    let folder = folder(name)?;
    let _held = lock_installed_settings_exclusive(&folder)?;
    let guest = metadata::read_in(&folder)?;
    let path = folder.join(SETTINGS);
    let settings = change(guest.os, read_json(&path).unwrap_or_default())?;
    write_json(&path, &settings)?;
    Ok(settings)
}

fn update_in(folder: &Path, change: impl FnOnce(Settings) -> Result<Settings>) -> Result<Settings> {
    let _held = lock_installed_settings_exclusive(folder)?;
    let path = folder.join(SETTINGS);
    let settings = change(read_json(&path).unwrap_or_default())?;
    write_json(&path, &settings)?;
    Ok(settings)
}

/// What machine `name` must boot with now: a saved state resumes only as it
/// was saved, so it keeps the settings it booted with until it next shuts
/// down. Otherwise the user's choice, recorded for a later save.
pub fn boot_settings(folder: &Path, supports_save_restore: bool) -> Result<Settings> {
    let _held = lock_settings_exclusive(folder)?;
    let booted = folder.join(BOOTED);
    if supports_save_restore
        && folder.join(STATE).is_file()
        && let Some(settings) = read_json(&booted)
    {
        return Ok(settings);
    }
    let settings = read_json(&folder.join(SETTINGS)).unwrap_or_default();
    write_json(&booted, &settings)?;
    Ok(settings)
}

/// Records what a machine in `folder` boots with, as when it is made.
pub fn write_settings(folder: &Path, settings: &Settings) -> Result<()> {
    let _held = lock_settings_exclusive(folder)?;
    write_json(&folder.join(SETTINGS), settings)
}

/// Forgets machine `name`'s saved state, so it next boots afresh.
pub fn discard_state(name: &Name) -> Result<()> {
    let state = state_file(name)?;
    match fs::remove_file(&state) {
        Err(source) if source.kind() != ErrorKind::NotFound => Err(Error::Delete {
            path: state,
            source,
        }),
        _ => Ok(()),
    }
}

/// Deletes machine `name` and everything it holds.
pub fn delete(name: &Name) -> Result<()> {
    delete_folder(&folder(name)?)
}

pub fn delete_folder(folder: &Path) -> Result<()> {
    match fs::remove_dir_all(folder) {
        Err(source) if source.kind() != ErrorKind::NotFound => Err(Error::Delete {
            path: folder.to_owned(),
            source,
        }),
        _ => Ok(()),
    }
}

/// Renames machine `name`, which the caller holds so that nothing starts it
/// meanwhile. A suspended one is refused: its saved state names its files.
pub fn rename(name: &Name, new_name: &Name) -> Result<()> {
    rename_in(&root()?, name, new_name)
}

fn rename_in(root: &Path, name: &Name, new_name: &Name) -> Result<()> {
    if root.join(name.as_str()).join(STATE).is_file() {
        return Err(Error::Suspended(name.clone()));
    }
    rename_folder(root, name, new_name)
}

/// Renames what `root` keeps as `name`, never over something else.
pub(crate) fn rename_folder(root: &Path, name: &Name, new_name: &Name) -> Result<()> {
    let (from, to) = (root.join(name.as_str()), root.join(new_name.as_str()));
    if !from.join(DISK).is_file() {
        return Err(Error::NotInstalled(from));
    }
    // On a volume that ignores case, a name that differs only in case is the
    // same folder.
    let same = match (fs::metadata(&from), fs::metadata(&to)) {
        (Ok(from), Ok(to)) => from.dev() == to.dev() && from.ino() == to.ino(),
        _ => false,
    };
    if to.exists() && !same {
        return Err(Error::Exists(new_name.clone()));
    }
    fs::rename(&from, &to).map_err(|source| match source.kind() {
        ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty => Error::Exists(new_name.clone()),
        _ => write_error(&to, source),
    })
}

/// `path` parsed, or `None` for a file missing or damaged: a machine with
/// damaged settings still boots with the defaults.
fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Replaces `path` whole, so a crash leaves the old file or the new one. The
/// temporary file is this write's own: writers cannot meet in it.
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let write_error = |source| Error::Write {
        path: path.to_owned(),
        source,
    };
    let text = serde_json::to_vec_pretty(value).map_err(|source| write_error(source.into()))?;
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    let mut partial = tempfile::NamedTempFile::new_in(folder).map_err(write_error)?;
    partial.write_all(&text).map_err(write_error)?;
    partial
        .persist(path)
        .map(|_| ())
        .map_err(|error| write_error(error.error))
}

/// Notes that machine `name`'s agent is set up, for the images saved from it.
pub fn mark_ready(name: &Name) -> Result<()> {
    let path = folder(name)?.join(READY);
    fs::write(&path, b"").map_err(|source| write_error(&path, source))
}

pub fn write_error(path: &Path, source: std::io::Error) -> Error {
    Error::Write {
        path: path.to_owned(),
        source,
    }
}

pub fn read_error(path: &Path, source: std::io::Error) -> Error {
    Error::Read {
        path: path.to_owned(),
        source,
    }
}

#[cfg(test)]
mod tests;
