//! STATE_DIR/vault/env. Each line is KEY=value, with a JSON string for
//! values containing quotes, backslashes or controls. No shell expansion.
//! Keep the independent reader in sheprd-acp/src/process/vault.rs in sync.

use secrecy::{ExposeSecret as _, SecretString};
use sheprd_credentials::{
    LIMIT,
    writer::{Error, SecretValue, ensure_private_dir, validate_key},
};
use std::{
    fs,
    io::{self, Read as _, Write as _},
    path::Path,
};

/// Read at most LIMIT bytes, even while the file changes. Missing means
/// empty. Refuse links and non-files before opening (including FIFOs).
pub(crate) fn read(dir: &Path) -> Result<Vec<(String, SecretString)>, Error> {
    let path = dir.join("env");
    let failed = |source| Error::Write {
        path: path.clone(),
        source,
    };
    for place in [dir, &path] {
        let meta = match place.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed(error)),
        };
        if meta.is_symlink() {
            return Err(Error::SymlinkRefused {
                path: place.to_owned(),
            });
        }
        if place == path && !meta.is_file() {
            return Err(Error::NotFile {
                path: place.to_owned(),
            });
        }
    }
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.read(true).open(&path).map_err(failed)?;
    let meta = file.metadata().map_err(failed)?;
    if !meta.is_file() {
        return Err(Error::NotFile { path });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if meta.mode() & 0o077 != 0 || meta.uid() != rustix::process::geteuid().as_raw() {
            return Err(failed(io::ErrorKind::PermissionDenied.into()));
        }
    }
    let mut text = String::new();
    file.take(LIMIT as u64 + 1)
        .read_to_string(&mut text)
        .map_err(failed)?;
    let text = SecretString::from(text);
    if text.expose_secret().len() > LIMIT {
        return Err(Error::SecretTooLarge { limit: LIMIT });
    }
    Ok(text
        .expose_secret()
        .lines()
        .filter_map(|line| {
            let (key, raw) = line.split_once('=')?;
            validate_key(key).ok()?;
            let value = if raw.starts_with('"') {
                serde_json::from_str::<String>(raw).ok()?
            } else {
                raw.to_owned()
            };
            if value.is_empty() || value.contains('\0') {
                return None;
            }
            Some((key.to_owned(), SecretString::from(value)))
        })
        .collect())
}

pub(super) fn upsert(dir: &Path, key: &str, value: &SecretValue) -> Result<(), Error> {
    if value.expose().contains('\0') {
        return Err(Error::InvalidDestination);
    }
    edit(dir, key, Some(value)).map(|_| ())
}

pub(super) fn remove(dir: &Path, key: &str) -> Result<bool, Error> {
    edit(dir, key, None)
}

/// The daemon holds Vault::changing across the whole read/modify/write.
fn edit(dir: &Path, key: &str, value: Option<&SecretValue>) -> Result<bool, Error> {
    validate_key(key)?;
    ensure_private_dir(dir)?;
    let mut entries = read(dir)?;
    let before = entries.len();
    entries.retain(|(name, _)| name != key);
    if let Some(value) = value {
        entries.push((key.to_owned(), value.as_secret().clone()));
    } else if entries.len() == before {
        return Ok(false);
    }

    let path = dir.join("env");
    let failed = |source| Error::Write {
        path: path.clone(),
        source,
    };
    // NamedTempFile creates exclusively with mode 0600 on Unix. Persist
    // renames within the same directory and cleans up on failure.
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(failed)?;
    let mut size = 0;
    for (key, value) in entries {
        let raw = value.expose_secret();
        let encoded;
        let raw = if raw.contains(['"', '\\']) || raw.chars().any(char::is_control) {
            encoded = SecretString::from(serde_json::to_string(raw).map_err(|e| failed(e.into()))?);
            encoded.expose_secret()
        } else {
            raw
        };
        size += key.len() + raw.len() + 2;
        if size > LIMIT {
            return Err(Error::SecretTooLarge { limit: LIMIT });
        }
        writeln!(temp, "{key}={raw}").map_err(failed)?;
    }
    temp.as_file().sync_all().map_err(failed)?;
    temp.persist(&path).map_err(|e| failed(e.error))?;
    Ok(true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn updates_are_private_and_one_line_per_key() {
        let state = tempfile::tempdir().unwrap();
        let dir = &state.path().join("vault");
        assert!(read(dir).unwrap().is_empty());
        let set = |key, s: &str| upsert(dir, key, &SecretValue::new(s.into()).unwrap());
        set("A", "old").unwrap();
        set("B", "plain=2").unwrap();
        let multiline = "one\ntwo=2\r\n\"\\$# 🐑";
        set("A", multiline).unwrap();
        let path = dir.join("env");
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert!(remove(dir, "B").unwrap());
        assert!(!remove(dir, "B").unwrap());
        let entries = read(dir).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "A");
        assert_eq!(entries[0].1.expose_secret(), multiline);
        assert!(remove(dir, "A").unwrap());
        assert!(read(dir).unwrap().is_empty());
    }

    #[test]
    fn failed_edits_leave_the_old_file_intact() {
        let dir = tempfile::tempdir().unwrap();
        let set = |key, s: &str| upsert(dir.path(), key, &SecretValue::new(s.into()).unwrap());
        set("A", "old").unwrap();
        assert!(matches!(set("1BAD", "a"), Err(Error::InvalidKey)));
        assert!(set("A", "bad\0value").is_err());
        assert!(matches!(
            set("B", &"b".repeat(LIMIT)),
            Err(Error::SecretTooLarge { .. })
        ));
        assert_eq!(
            fs::read_to_string(dir.path().join("env")).unwrap(),
            "A=old\n"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_a_link_or_import_a_non_private_environment() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("env");
        fs::write(&path, "KEY=value\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read(dir.path()).is_err());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("other", &path).unwrap();
        assert!(matches!(
            remove(dir.path(), "A"),
            Err(Error::SymlinkRefused { .. })
        ));
    }
}
