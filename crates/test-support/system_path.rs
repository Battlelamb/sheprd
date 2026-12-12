//! A `PATH` of the system's own tools for tests that run shell scripts as a
//! host would, without the Sheprd or Herdr programs a developer machine may
//! have installed in `/usr/bin`. A script under test that looks a program
//! up on `PATH` must find the test's fixture, or none, never the real one:
//! the installed copy would answer for the fixture, or reach a running
//! daemon.

use std::{
    io,
    path::{Path, PathBuf},
};

/// Whether `name` is one of the programs a test must never reach.
fn installed_program(name: &str) -> bool {
    name.starts_with("sheprd") || name.starts_with("herdr") || name == "hc"
}

/// Links every program in `/usr/bin` and `/bin` except Sheprd's and
/// Herdr's into `root/system-path`, and returns that folder, for `PATH`.
pub(crate) fn without_installed(root: &Path) -> io::Result<PathBuf> {
    let dir = root.join("system-path");
    std::fs::create_dir_all(&dir)?;
    for folder in ["/usr/bin", "/bin"] {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(text) = name.to_str() else {
                continue;
            };
            let link = dir.join(&name);
            if installed_program(text) || link.symlink_metadata().is_ok() {
                continue;
            }
            std::os::unix::fs::symlink(entry.path(), link)?;
        }
    }
    Ok(dir)
}
