//! The computer-scope environment file, `STATE_DIR/vault/env`: values an
//! `env` delivery saved for agents started on this computer. The daemon,
//! `sheprd-acp`, and `sheprd-remote-control secret exec` read it at spawn
//! and add its values to the child's environment. It is `0600`, owner
//! only, written through the shared confined writer (temporary file,
//! fsync, rename), and read only after checking it is a private regular
//! file. Nothing here logs or echoes a value.

use super::{Error, Result, fsio::read_private};
use crate::writer::{self, Destination, Roots, SecretValue, validate_key};
use secrecy::SecretString;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// The largest environment file read: 1,000 values of 64 KiB, quoted.
const LIMIT: usize = 160 * 1024 * 1024;

/// `STATE_DIR/vault/env`.
#[must_use]
pub fn env_path(state_dir: &Path) -> PathBuf {
    state_dir.join("vault").join("env")
}

/// Every `KEY=value` in the file at `path`, in file order, the last line
/// winning for a repeated key. Empty when there is no file. Lines that are
/// blank, comments, or not a valid `KEY=` are skipped.
pub fn read(path: &Path) -> Result<Vec<(String, SecretString)>> {
    let Some(bytes) = read_private(path, LIMIT)? else {
        return Ok(Vec::new());
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::Permissions {
        path: path.to_path_buf(),
    })?;
    let mut values: Vec<(String, SecretString)> = Vec::new();
    for line in text.lines() {
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        if validate_key(key).is_err() {
            continue;
        }
        let value = parse_value(raw);
        values.retain(|(held, _)| held != key);
        values.push((key.to_owned(), SecretString::from(value.as_str())));
    }
    Ok(values)
}

/// Sets `key` to `value`, replacing its line or adding one.
pub fn upsert(path: &Path, key: &str, value: &SecretValue) -> Result<()> {
    writer::write(&roots(path), key, &Destination::Env, value)?;
    Ok(())
}

/// Removes `key`'s line: false when it had none. A file left empty is
/// deleted.
pub fn remove(path: &Path, key: &str) -> Result<bool> {
    Ok(writer::remove(&roots(path), key, &Destination::Env)?)
}

fn roots(path: &Path) -> Roots<'_> {
    Roots {
        workspace: None,
        // Unused for `env`, which never touches the credential store.
        credentials: path,
        store: crate::Store::Environment,
        env: Some(path),
    }
}

/// A value as the writer formats it: bare, or double-quoted with `\\`,
/// `\"`, `\n`, and `\r` escapes.
fn parse_value(raw: &str) -> Zeroizing<String> {
    let Some(quoted) = raw.strip_prefix('"') else {
        return Zeroizing::new(raw.to_owned());
    };
    let mut out = Zeroizing::new(String::with_capacity(quoted.len()));
    let mut chars = quoted.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => break,
            },
            other => out.push(other),
        }
    }
    out
}
