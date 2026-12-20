//! The daemon's private computer environment. Keep this reader in step with
//! sheprd-remote-control/src/vault/env_file.rs without pulling in the server.

use std::{fs, io::Read as _, path::Path, process::Command};

// sheprd_credentials::LIMIT and writer::MAX_KEY.
const LIMIT: u64 = 64 * 1024;
const MAX_KEY: usize = 128;

/// Read anew for every agent, including switches and restores. Only the
/// child command sees these values, never the chat's launch record.
pub(super) fn inject(command: &mut Command, state_dir: &Path) {
    let dir = state_dir.join("vault");
    let path = dir.join("env");
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        || !path.symlink_metadata().is_ok_and(|m| m.is_file())
    {
        return;
    }
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let Ok(file) = options.read(true).open(path) else {
        return;
    };
    let Ok(meta) = file.metadata() else { return };
    if !meta.is_file() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if meta.mode() & 0o077 != 0 || meta.uid() != rustix::process::geteuid().as_raw() {
            return;
        }
    }
    let mut text = String::new();
    if file.take(LIMIT + 1).read_to_string(&mut text).is_err() || text.len() as u64 > LIMIT {
        return;
    }
    for line in text.lines() {
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        if key.is_empty()
            || key.len() > MAX_KEY
            || !key
                .bytes()
                .enumerate()
                .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
        {
            continue;
        }
        let value = if raw.starts_with('"') {
            let Ok(value) = serde_json::from_str::<String>(raw) else {
                continue;
            };
            value
        } else {
            raw.to_owned()
        };
        if !value.contains('\0') && !value.is_empty() {
            command.env(key, value);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn agent_command_gets_only_valid_entries_from_the_current_file() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("vault");
        let mut command = sheprd_client::new_command("sh");
        inject(&mut command, state.path());
        assert_eq!(command.get_envs().count(), 0);

        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("env"),
            concat!(
                "SHEPRD_TEST_KEY=\"one\\ntwo=2\"\n",
                "1INVALID=x\nBAD-KEY=x\nNUL=\"a\\u0000b\"\n",
                "SHEPRD_OTHER=plain\n"
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let path = dir.join("env");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            inject(&mut command, state.path());
            assert_eq!(command.get_envs().count(), 0);
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        inject(&mut command, state.path());
        assert_eq!(command.get_envs().count(), 2);
        #[cfg(unix)]
        assert!(
            command
                .args([
                    "-c",
                    "test \"$SHEPRD_TEST_KEY\" = 'one\ntwo=2' && test \"$SHEPRD_OTHER\" = plain"
                ])
                .status()
                .unwrap()
                .success()
        );

        fs::write(dir.join("env"), format!("A={}", "a".repeat(LIMIT as usize))).unwrap();
        let mut next = sheprd_client::new_command("sh");
        inject(&mut next, state.path());
        assert_eq!(next.get_envs().count(), 0);
    }
}
