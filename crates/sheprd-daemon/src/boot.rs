//! Cross-platform OS boot identifier used to distinguish daemon restarts
//! (same boot, live detached holders) from full OS reboots (different boot,
//! eager revival).

use std::{
    fmt,
    str::FromStr,
    sync::{Mutex, OnceLock},
};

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
/// - **Windows**: reads or initializes `HKCU\Volatile Environment\SHEPRD_BOOT_ID`
///   under an exclusive cross-process file lock so concurrent processes never
///   mint disagreeing IDs; Windows automatically clears volatile environment
///   values on logoff or reboot.
pub fn current_boot_id() -> Result<BootId> {
    static CACHED: OnceLock<BootId> = OnceLock::new();
    static INIT_LOCK: Mutex<()> = Mutex::new(());
    cached_or_init(&CACHED, &INIT_LOCK, detect_boot_id)
}

/// Serializes first-time initialization across threads and always returns the
/// winning value stored in `cache`.
fn cached_or_init(
    cache: &OnceLock<BootId>,
    init_lock: &Mutex<()>,
    detect: impl FnOnce() -> Result<BootId>,
) -> Result<BootId> {
    if let Some(id) = cache.get() {
        return Ok(id.clone());
    }
    let _guard = init_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(id) = cache.get() {
        return Ok(id.clone());
    }
    let detected = detect()?;
    let _ = cache.set(detected.clone());
    Ok(cache.get().cloned().unwrap_or(detected))
}

#[cfg(any(windows, test))]
struct BootIdLock(std::fs::File);

#[cfg(any(windows, test))]
impl BootIdLock {
    fn acquire(path: &std::path::Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.lock()?;
        Ok(Self(file))
    }
}

#[cfg(any(windows, test))]
impl Drop for BootIdLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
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

#[cfg(windows)]
fn detect_boot_id() -> Result<BootId> {
    let lock_path = windows_boot_lock_path();
    boot_id_in(windows_registry::CURRENT_USER, &lock_path)
}

#[cfg(windows)]
const VOLATILE_ENV_KEY: &str = "Volatile Environment";
#[cfg(windows)]
const BOOT_ID_VALUE: &str = "SHEPRD_BOOT_ID";

#[cfg(windows)]
fn windows_boot_lock_path() -> std::path::PathBuf {
    if let Ok(dir) = crate::paths::daemon_dir()
        && crate::paths::ensure_private_dir(&dir).is_ok()
    {
        return dir.join("boot_id.lock");
    }
    let suffix =
        sheprd_client::private_endpoint::user_sid().unwrap_or_else(|_| "default".to_owned());
    std::env::temp_dir().join(format!("sheprd-boot-id-{suffix}.lock"))
}

#[cfg(windows)]
fn boot_id_in(root: &windows_registry::Key, lock_path: &std::path::Path) -> Result<BootId> {
    // Hold an exclusive OS file lock across read-and-create so simultaneous
    // first callers on a fresh Windows boot never mint disagreeing IDs.
    let _lock = BootIdLock::acquire(lock_path)?;
    match root
        .open(VOLATILE_ENV_KEY)
        .and_then(|key| key.get_string(BOOT_ID_VALUE))
    {
        Ok(existing) => {
            if let Ok(boot_id) = BootId::new(existing) {
                return Ok(boot_id);
            }
        }
        Err(error) if is_registry_missing(&error) => {}
        Err(source) => {
            return Err(Error::Registry {
                operation: "read",
                source,
            });
        }
    }

    let generated = BootId::random();
    let key = root
        .create(VOLATILE_ENV_KEY)
        .map_err(|source| Error::Registry {
            operation: "create",
            source,
        })?;
    key.set_string(BOOT_ID_VALUE, generated.as_str())
        .map_err(|source| Error::Registry {
            operation: "write",
            source,
        })?;
    Ok(generated)
}

#[cfg(windows)]
fn is_registry_missing(error: &windows_result::Error) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
    windows_result::WIN32_ERROR::from_error(error)
        .is_some_and(|code| [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].contains(&code.0))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn detect_boot_id() -> Result<BootId> {
    Err(Error::BootIdUnsupported)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
