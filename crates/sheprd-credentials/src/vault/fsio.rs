//! Private files replaced whole: an owner-only directory, an exclusive
//! `0600` temporary file, fsync, rename, and fsync of the directory. Reads
//! refuse symlinks, anything but a regular file, files others can read,
//! and files over a bound, before reading a byte.

use super::{Error, Result};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

/// How many temporary names are tried before giving up.
const TEMP_TRIES: usize = 16;

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Creates `dir` if needed and makes it owner-only, refusing a symlink.
pub(super) fn ensure_private_dir(dir: &Path) -> Result<()> {
    crate::writer::ensure_private_dir(dir).map_err(Error::Writer)
}

/// `path`'s bytes, or `None` when it does not exist. At most `limit`
/// bytes; the buffer is wiped on drop.
pub(super) fn read_private(path: &Path, limit: usize) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(path, source)),
    };
    check_private(path, &meta)?;
    let file = open_no_follow(path).map_err(|source| io_error(path, source))?;
    // The handle's own metadata, in case the path changed since.
    let meta = file.metadata().map_err(|source| io_error(path, source))?;
    check_private(path, &meta)?;
    if meta.len() > limit as u64 {
        return Err(Error::TooLarge {
            path: path.to_path_buf(),
        });
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| io_error(path, source))?;
    if bytes.len() > limit {
        return Err(Error::TooLarge {
            path: path.to_path_buf(),
        });
    }
    Ok(Some(bytes))
}

fn check_private(path: &Path, meta: &fs::Metadata) -> Result<()> {
    let refused = || Error::Permissions {
        path: path.to_path_buf(),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(refused());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        if meta.permissions().mode() & 0o077 != 0
            || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(refused());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_no_follow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    OpenOptions::new()
        .read(true)
        .custom_flags(
            rustix::fs::OFlags::NOFOLLOW.bits() as i32 | rustix::fs::OFlags::NONBLOCK.bits() as i32,
        )
        .open(path)
}

#[cfg(not(unix))]
fn open_no_follow(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Replaces `path` with `bytes`, mode `0600`, through a temporary file in
/// the same directory, which is made owner-only first.
pub(super) fn replace_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| Error::Permissions {
        path: path.to_path_buf(),
    })?;
    ensure_private_dir(dir)?;
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        return Err(Error::Permissions {
            path: path.to_path_buf(),
        });
    }
    let (temp, mut file) = create_temp(dir)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temp, path));
    if let Err(source) = written {
        let _ = fs::remove_file(&temp);
        return Err(io_error(path, source));
    }
    sync_dir(dir);
    Ok(())
}

/// Removes `path`: false when it was not there.
pub(super) fn remove_private(path: &Path) -> Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => {
            if let Some(dir) = path.parent() {
                sync_dir(dir);
            }
            Ok(true)
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_error(path, source)),
    }
}

fn create_temp(dir: &Path) -> Result<(PathBuf, File)> {
    let mut last = None;
    for _ in 0..TEMP_TRIES {
        let temp = dir.join(temp_name());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => last = Some(source),
            Err(source) => return Err(io_error(&temp, source)),
        }
    }
    Err(io_error(
        dir,
        last.unwrap_or_else(|| io::Error::other("no temporary name")),
    ))
}

fn temp_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        ".vault-{}-{nanos}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Makes the rename durable. Best effort: some file systems refuse it.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}
