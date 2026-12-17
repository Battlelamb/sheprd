//! Optional, individually approved files. Their contents never enter Git,
//! script arguments, the review model, or a temporary transfer file.
use super::{
    error::{Error, Result, Step, decode},
    host::Host,
};
use serde::{Deserialize, Serialize};
use sheprd_client::shell_quote;
use std::sync::atomic::AtomicBool;
use zeroize::Zeroizing;

const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct File {
    path: String,
    size: usize,
    stamp: [i128; 4],
    #[serde(skip)]
    selected: bool,
}

impl File {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn selected(&self) -> bool {
        self.selected
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Files {
    files: Vec<File>,
    truncated: bool,
}

fn script(mode: &str, checkout: &str) -> String {
    format!(
        "exec python3 -IS -c {} {mode} {}\n",
        shell_quote(include_str!("ignored.py")),
        shell_quote(checkout)
    )
}

impl Files {
    pub fn scan(from: &Host, checkout: &str, to: &Host, cancelled: &AtomicBool) -> Result<Self> {
        to.query(
            Step::Review,
            "python3 -IS -c 'import os, json, subprocess'\n",
            &[],
            cancelled,
        )?;
        let output = from.query(Step::Review, &script("scan", checkout), &[], cancelled)?;
        let files: Self = serde_json::from_slice(&output).map_err(decode(Step::Review))?;
        if files.files.len() > 64
            || files.files.iter().any(|f| {
                f.size > 1024 * 1024 || f.path.len() > 1024 || f.path.chars().any(char::is_control)
            })
        {
            return Err(Error::IgnoredFiles);
        }
        Ok(files)
    }

    pub fn entries(&self) -> &[File] {
        &self.files
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn selected_bytes(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.selected)
            .map(|f| f.size)
            .sum()
    }

    pub fn over_limit(&self) -> bool {
        self.selected_bytes() > MAX_BYTES
    }

    pub fn toggle(&mut self, index: usize) {
        if let Some(file) = self.files.get_mut(index) {
            file.selected = !file.selected;
        }
    }

    pub(super) fn capture(
        &self,
        host: &Host,
        checkout: &str,
        cancelled: &AtomicBool,
    ) -> Result<Option<Transfer>> {
        let selected: Vec<_> = self.files.iter().filter(|f| f.selected).collect();
        if selected.is_empty() {
            return Ok(None);
        }
        if self.over_limit() {
            return Err(Error::IgnoredFiles);
        }
        let mut header = serde_json::to_vec(&selected).map_err(decode(Step::Capture))?;
        header.push(b'\n');
        let data = Zeroizing::new(host.query(
            Step::Capture,
            &script("capture", checkout),
            &header,
            cancelled,
        )?);
        if data.len() != self.selected_bytes() {
            return Err(Error::IgnoredFiles);
        }
        Ok(Some(Transfer { header, data }))
    }
}

pub(super) struct Transfer {
    header: Vec<u8>,
    data: Zeroizing<Vec<u8>>,
}

impl Transfer {
    pub(super) fn install(self, host: &Host, checkout: &str, cancelled: &AtomicBool) -> Result<()> {
        use std::io::Read;
        host.run(
            Step::Restore,
            &script("install", checkout),
            self.header.as_slice().chain(self.data.as_slice()),
            std::io::sink(),
            sheprd_client::ScriptLimits {
                output: 0,
                idle: Host::QUERY_IDLE,
            },
            cancelled,
        )?;
        Ok(())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sheprd_client::ConnectTarget;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn selected_files_cannot_overwrite_escape_or_go_stale() {
        let temp = tempfile::tempdir().unwrap();
        let from = temp.path().join("source's checkout");
        let to = temp.path().join("destination");
        for root in [&from, &to] {
            assert!(
                sheprd_client::new_command("git")
                    .args(["init", "-q"])
                    .arg(root)
                    .status()
                    .unwrap()
                    .success()
            );
            fs::write(root.join(".gitignore"), ".env\nconfig/master.key\n").unwrap();
        }
        fs::write(from.join(".env"), "example").unwrap();
        fs::create_dir(from.join("config")).unwrap();
        fs::write(from.join("config/master.key"), "dummy").unwrap();
        let mut host = Host::new(&ConnectTarget::Local).unwrap();
        host.env
            .push(("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()));
        let cancelled = AtomicBool::new(false);
        let from_path = from.to_str().unwrap();
        let to_path = to.to_str().unwrap();
        let mut files = Files::scan(&host, from_path, &host, &cancelled).unwrap();
        assert_eq!(files.entries().len(), 2);
        assert!(
            files
                .capture(&host, from_path, &cancelled)
                .unwrap()
                .is_none()
        );
        files.toggle(0);
        files.toggle(1);
        let copy = || {
            files
                .capture(&host, from_path, &cancelled)
                .unwrap()
                .unwrap()
                .install(&host, to_path, &cancelled)
        };
        symlink(temp.path(), to.join("config")).unwrap();
        assert!(copy().is_err());
        assert!(!temp.path().join("master.key").exists());
        assert!(!to.join(".env").exists());
        fs::remove_file(to.join("config")).unwrap();
        fs::create_dir(to.join("config")).unwrap();
        let existing = to.join("config/master.key");
        fs::write(&existing, "keep").unwrap();
        assert!(copy().is_err());
        assert_eq!(fs::read(&existing).unwrap(), b"keep");
        assert!(!to.join(".env").exists());
        fs::remove_file(&existing).unwrap();
        copy().unwrap();
        assert_eq!(fs::read(existing).unwrap(), b"dummy");
        assert_eq!(fs::read(to.join(".env")).unwrap(), b"example");
        fs::write(from.join(".env"), "different").unwrap();
        assert!(files.capture(&host, from_path, &cancelled).is_err());
    }
}
