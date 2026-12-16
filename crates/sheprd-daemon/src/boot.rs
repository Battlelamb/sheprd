//! Cross-platform OS boot identifier used to distinguish daemon restarts
//! (same boot, live detached holders) from full OS reboots (different boot,
//! eager revival).

use std::{fmt, str::FromStr, sync::OnceLock};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Maximum accepted boot ID length in bytes.
pub const MAX_BOOT_ID: usize = 128;

/// An opaque, validated identifier for the current OS boot session.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BootId(String);

impl BootId {
    /// Validates and constructs a [`BootId`], trimming surrounding whitespace.
    pub fn new(raw: impl AsRef<str>) -> Result<Self> {
        let trimmed = raw.as_ref().trim();
        if trimmed.is_empty()
            || trimmed.len() > MAX_BOOT_ID
            || trimmed
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(Error::InvalidBootId);
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// Generates a random UUID-backed [`BootId`].
    pub fn random() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }

    /// Returns the raw identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for BootId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BootId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for BootId {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        Self::new(value)
    }
}

impl TryFrom<String> for BootId {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        Self::new(value)
    }
}

impl From<BootId> for String {
    fn from(boot_id: BootId) -> Self {
        boot_id.0
    }
}

/// Returns the current host OS boot identifier, cached for this process.
///
/// - **Linux**: reads `/proc/sys/kernel/random/boot_id`.
/// - **macOS**: queries `sysctl -n kern.bootsessionuuid` once per process.
/// - **Windows**: reads or initializes `HKCU\Volatile Environment\SHEPRD_BOOT_ID`,
///   which Windows automatically clears on logoff or reboot.
pub fn current_boot_id() -> Result<BootId> {
    static CACHED: OnceLock<BootId> = OnceLock::new();
    if let Some(id) = CACHED.get() {
        return Ok(id.clone());
    }
    let detected = detect_boot_id()?;
    let _ = CACHED.set(detected.clone());
    Ok(detected)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_boot_id_file(path: &std::path::Path) -> Result<BootId> {
    let raw = std::fs::read_to_string(path)?;
    BootId::new(raw)
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn parse_sysctl_output(
    stdout: &[u8],
    success: bool,
    code: Option<i32>,
) -> Result<BootId> {
    if !success {
        return Err(Error::BootIdCommand { status: code });
    }
    let text = std::str::from_utf8(stdout).map_err(|_| Error::InvalidBootId)?;
    BootId::new(text)
}

#[cfg(target_os = "linux")]
fn detect_boot_id() -> Result<BootId> {
    read_boot_id_file(std::path::Path::new("/proc/sys/kernel/random/boot_id"))
}

#[cfg(target_os = "macos")]
fn detect_boot_id() -> Result<BootId> {
    let output = sheprd_client::new_command("/usr/sbin/sysctl")
        .args(["-n", "kern.bootsessionuuid"])
        .output()?;
    parse_sysctl_output(
        &output.stdout,
        output.status.success(),
        output.status.code(),
    )
}

/// Windows registry subkey under `HKCU` cleared automatically by the OS on
/// user logoff or reboot.
pub const WINDOWS_VOLATILE_ENV_KEY: &str = "Volatile Environment";
/// Registry value name under [`WINDOWS_VOLATILE_ENV_KEY`] holding the current
/// Windows logon/boot session [`BootId`].
pub const WINDOWS_BOOT_ID_VALUE: &str = "SHEPRD_BOOT_ID";

/// Pure state machine behind Windows `HKCU\Volatile Environment\SHEPRD_BOOT_ID`
/// resolution, serialized across processes with an exclusive lock file so
/// concurrent logon-time callers always agree on a single boot ID.
#[cfg(any(windows, test))]
pub(crate) fn resolve_volatile_boot_id_locked(
    lock_path: &std::path::Path,
    read: impl FnMut() -> Result<Option<String>>,
    write: impl FnMut(&str) -> Result<()>,
) -> Result<BootId> {
    if let Some(parent) = lock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let lock_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    lock_file.lock()?;
    let result = resolve_volatile_boot_id(read, write);
    let _ = lock_file.unlock();
    result
}

/// Pure state machine behind Windows `HKCU\Volatile Environment\SHEPRD_BOOT_ID`
/// resolution (compiled on every platform so Linux/macOS CI exercises all
/// missing, corrupt, error, and persistence paths).
#[cfg(any(windows, test))]
pub(crate) fn resolve_volatile_boot_id(
    mut read: impl FnMut() -> Result<Option<String>>,
    mut write: impl FnMut(&str) -> Result<()>,
) -> Result<BootId> {
    if let Some(existing) = read()?
        && let Ok(boot_id) = BootId::new(existing)
    {
        return Ok(boot_id);
    }

    let generated = BootId::random();
    write(generated.as_str())?;
    Ok(generated)
}

#[cfg(windows)]
fn boot_id_lock_path() -> std::path::PathBuf {
    crate::paths::daemon_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("boot_id.lock")
}

#[cfg(windows)]
fn detect_boot_id() -> Result<BootId> {
    boot_id_in(windows_registry::CURRENT_USER, &boot_id_lock_path())
}

#[cfg(windows)]
fn boot_id_in(root: &windows_registry::Key, lock_path: &std::path::Path) -> Result<BootId> {
    resolve_volatile_boot_id_locked(
        lock_path,
        || match root
            .open(WINDOWS_VOLATILE_ENV_KEY)
            .and_then(|key| key.get_string(WINDOWS_BOOT_ID_VALUE))
        {
            Ok(existing) => Ok(Some(existing)),
            Err(error) if is_registry_missing_or_corrupt(&error) => Ok(None),
            Err(source) => Err(Error::Registry {
                operation: "read",
                source,
            }),
        },
        |value| {
            // Request `REG_OPTION_VOLATILE` when creating so the key is never
            // persisted across OS reboots if `Volatile Environment` is absent.
            let key = root
                .options()
                .read()
                .write()
                .create()
                .volatile()
                .open(WINDOWS_VOLATILE_ENV_KEY)
                .map_err(|source| Error::Registry {
                    operation: "create",
                    source,
                })?;
            key.set_string(WINDOWS_BOOT_ID_VALUE, value)
                .map_err(|source| Error::Registry {
                    operation: "write",
                    source,
                })
        },
    )
}

#[cfg(windows)]
fn is_registry_missing_or_corrupt(error: &windows_result::Error) -> bool {
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA, ERROR_PATH_NOT_FOUND, ERROR_UNSUPPORTED_TYPE,
    };
    windows_result::WIN32_ERROR::from_error(error).is_some_and(|code| {
        [
            ERROR_FILE_NOT_FOUND,
            ERROR_PATH_NOT_FOUND,
            ERROR_INVALID_DATA,
            ERROR_UNSUPPORTED_TYPE,
        ]
        .contains(&code.0)
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn detect_boot_id() -> Result<BootId> {
    Err(Error::BootIdUnsupported)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
