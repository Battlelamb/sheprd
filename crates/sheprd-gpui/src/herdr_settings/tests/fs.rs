//! `std::fs` for these tests, with what they create made private whatever
//! the umask: loading refuses a config that group or others can write, so a
//! developer shell's umask of 002 would otherwise fail every fixture. The
//! modes are set on the fixtures alone, never on the process.

pub(super) use std::fs::*;
use std::{io, path::Path};

/// Gives `path` `mode` on Unix; Windows has no such bits.
fn private(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        set_permissions(path, Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// [`std::fs::write`], the file then readable and writable by its owner
/// alone, unless it already existed: a test may have set its mode first.
pub(super) fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    let existed = path.exists();
    std::fs::write(path, contents)?;
    if existed {
        Ok(())
    } else {
        private(path, 0o600)
    }
}

/// [`std::fs::create_dir`], the folder its owner's alone. Only Unix tests
/// make folders.
#[cfg(unix)]
pub(super) fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    std::fs::create_dir(&path)?;
    private(path.as_ref(), 0o700)
}

/// [`std::fs::create_dir_all`], each folder it made its owner's alone.
#[cfg(unix)]
pub(super) fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    let made: Vec<&Path> = path
        .ancestors()
        .take_while(|folder| !folder.exists())
        .collect();
    std::fs::create_dir_all(path)?;
    made.into_iter()
        .try_for_each(|folder| private(folder, 0o700))
}
