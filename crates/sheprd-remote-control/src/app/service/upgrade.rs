//! A Linux desktop package and an SSH installation can share the same
//! user service. Keep the newer release until the package catches up.

use super::{
    Host, Manager,
    files::{systemd_definition, systemd_word},
};
use sheprd_client::parse_release_version;
use std::{
    fs,
    path::{Path, PathBuf},
};

const PACKAGE: &str = "/usr/bin/sheprd-remote-control";
const RELEASES: &str = ".local/share/herdr-remote-control/bin";
const DAEMON: &str = "herdr-remote-control";

/// Only accept our unit template, for this state directory. Keep the
/// arguments verbatim: an SSH shell may resolve different socket paths.
fn command<'a>(unit: &'a str, state_dir: &Path) -> Option<(&'a str, &'a str)> {
    let line = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))?;
    if systemd_definition(line) != unit {
        return None;
    }
    let (program, args) = line.split_once(" \"serve\" ")?;
    args.starts_with(&format!(
        "\"--state-dir\" {} ",
        systemd_word(state_dir.to_str()?)
    ))
    .then_some((program, args))
}

fn release_program(home: &Path, version: &str) -> PathBuf {
    home.join(RELEASES).join(version).join(DAEMON)
}

/// The package owns its binary. Only switch the generated user unit, and
/// only for a newer release running from the installer's versioned path.
pub(in crate::app) fn replacement(
    unit: &str,
    home: &Path,
    state_dir: &Path,
    program: &Path,
    release: &str,
    running: &str,
) -> Option<String> {
    if parse_release_version(release)? <= parse_release_version(running)?
        || program != release_program(home, release)
    {
        return None;
    }
    let (old, args) = command(unit, state_dir)?;
    let path = program.to_str()?;
    if old != systemd_word(PACKAGE) || path.contains(['\r', '\n']) {
        return None;
    }
    Some(systemd_definition(&format!(
        "{} \"serve\" {args}",
        systemd_word(path)
    )))
}

fn installed_release<'a>(
    unit: &'a str,
    home: &Path,
    state_dir: &Path,
    version: &str,
) -> Option<&'a str> {
    let (program, _) = command(unit, state_dir)?;
    let (_, tail) = program.rsplit_once("/bin/")?;
    let (installed, _) = tail.split_once('/')?;
    if parse_release_version(installed)? <= parse_release_version(version)? {
        return None;
    }
    (program == systemd_word(release_program(home, installed).to_str()?)).then_some(installed)
}

impl Host {
    /// Keep a newer enrolled daemon when an older desktop reapplies its
    /// settings or restarts. Never select a binary just because it is cached.
    pub fn newer_install(&self, home: &Path) -> Option<Self> {
        if self.manager != Manager::Systemd {
            return None;
        }
        let version = self.release.as_deref()?;
        let program = self.program.as_deref()?;
        if program != Path::new(PACKAGE) && program != release_program(home, version) {
            return None;
        }
        let unit = fs::read_to_string(&self.file).ok()?;
        let newer = installed_release(&unit, home, &self.state_dir, version)?;
        let path = release_program(home, newer);
        path.is_file().then(|| Self {
            program: Some(path),
            release: Some(newer.to_owned()),
            ..self.clone()
        })
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const OLD: &str = "20261213.203";
    const NEW: &str = "20261217.316";

    fn unit(program: &Path) -> String {
        systemd_definition(&format!(
            "{} \"serve\" \"--state-dir\" \"/state\" \"--port\" \"7443\" \"--privacy\" \"generic\" \"--core-session\" \"custom\"",
            systemd_word(program.to_str().unwrap())
        ))
    }

    #[test]
    fn packaged_service_keeps_all_arguments_and_uses_the_enrolled_release() {
        let home = Path::new("/home/100%$ me");
        let path = release_program(home, NEW);
        let state = Path::new("/state");
        let old = unit(Path::new(PACKAGE));
        let updated = replacement(&old, home, state, &path, NEW, OLD).unwrap();
        assert_eq!(updated, unit(&path));
        assert_eq!(installed_release(&updated, home, state, OLD), Some(NEW));
        assert_eq!(installed_release(&updated, home, state, NEW), None);
        assert_eq!(installed_release(&updated, home, state, "20261218.1"), None);
    }

    #[test]
    fn custom_units_and_other_installations_stay_untouched() {
        let home = Path::new("/home/me");
        let path = release_program(home, NEW);
        let state = Path::new("/state");
        let old = unit(Path::new(PACKAGE));
        for other in [
            unit(Path::new("/usr/bin/herdr-remote-control")),
            unit(Path::new("/opt/sheprd-remote-control")),
            old.replace("/state", "/other"),
            old.replace("Restart=on-failure", "Restart=always"),
        ] {
            assert_eq!(replacement(&other, home, state, &path, NEW, OLD), None);
        }
        assert_eq!(
            replacement(&old, home, state, Path::new("/tmp/build"), NEW, OLD),
            None
        );
        for version in [NEW, "20261217.1000", "dev"] {
            assert_eq!(replacement(&old, home, state, &path, NEW, version), None);
        }
    }
}
