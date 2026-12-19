//! `herdr-remote-control enroll` and `revoke`, which Sheprd on another
//! computer runs on this host over SSH, so a phone allowed there reaches
//! this host's daemon directly (`control::hosts`).
//!
//! `enroll` reads one [`Input`] from standard input and prints the host's
//! [`Enrolled`] answer as JSON. On the way it:
//! - reads this host's Sheprd settings, refusing ones it could not change;
//! - makes sure the daemon runs: it installs the user service unless one is
//!   installed already, upgrading older Sheprd-managed Linux units;
//! - asks the running daemon to add the phone, so `devices.json` keeps one
//!   writer;
//! - turns on `[remote]` in those settings, creating them when there are
//!   none, so that app, now or once installed, does not stop the daemon.
//!
//! The settings come last on purpose. A running Sheprd follows them and
//! rewrites the service for its own program, restarting the daemon, which
//! must not happen under the steps above; and a pairing that failed must
//! not leave remote control turned on for a later install.
//!
//! No APNs key travels: the host notifies the phone through the push relay,
//! like every computer. Sheprd before that sent its own key as `apns`,
//! which is ignored, and a copy an earlier enroll saved in the host's
//! `apns/` directory is left there unused, since this host cannot tell it
//! from a key its owner put there.

use super::{
    config::RemoteConfig,
    service::{self, Host, Manager},
};
use crate::control::{
    self, ErrorCode, Request, Response,
    hosts::{Enroll, Enrolled},
};
use serde::{Deserialize, Serialize};
use sheprd_client::settings_files::{self, State};
use std::{
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

/// How long `enroll` waits for a daemon it started to answer.
const START_WAIT: Duration = Duration::from_secs(20);
const START_POLL: Duration = Duration::from_millis(250);
/// How long `enroll` waits for Sheprd to finish a save of its settings.
/// With [`START_WAIT`], well inside the idle limit of the SSH job.
const SETTINGS_LOCK_WAIT: Duration = Duration::from_secs(10);
const SETTINGS_LOCK_POLL: Duration = Duration::from_millis(50);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("{} is not valid TOML", path.display())]
    Config {
        path: PathBuf,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("this host has no home directory")]
    NoHome,
    #[error("the remote control daemon on this host did not start")]
    NotStarted(#[source] control::Error),
    #[error("the remote control daemon on this host is older than Sheprd; update it")]
    Outdated,
    #[error("Sheprd on this host kept {} locked", path.display())]
    SettingsLocked { path: PathBuf },
    #[error("the remote control daemon gave an answer of the wrong kind")]
    Unexpected,
    // keep-sorted end
}

/// What Sheprd sends `enroll` on standard input. Unknown fields are
/// ignored, among them `apns`, the key an older Sheprd sent along.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Input {
    #[serde(flatten)]
    pub enroll: Enroll,
}

/// The state directory Sheprd on this host would give the daemon.
pub fn default_state_dir() -> Option<PathBuf> {
    sheprd_client::local_path::state_dir().map(|dir| dir.join("remote"))
}

/// Adds the phone `input` names to this host's daemon, starting the daemon
/// first when it does not run. `program` is this executable, which a new
/// service runs. Blocking.
pub fn enroll(input: &Input, state_dir: &Path, program: PathBuf) -> super::Result<Enrolled> {
    let settings = settings_path();
    enroll_then_keep(
        settings.as_deref(),
        state_dir,
        |config| ensure_running(config, state_dir, program),
        || add_phone(input, state_dir),
    )
}

/// Adds the desktop `input` names to this host's daemon so it can reach this
/// host over SSH through its relays, starting the daemon first when it does
/// not run. Blocking.
pub fn enroll_desktop(
    input: &control::desktop::DesktopEnroll,
    state_dir: &Path,
    program: PathBuf,
) -> super::Result<control::desktop::DesktopEnrolled> {
    match add_desktop(input, state_dir) {
        Ok(enrolled) => return Ok(enrolled),
        Err(super::Error::Control(control::Error::Connect(_))) => {}
        Err(error) => return Err(error),
    }
    let settings = settings_path();
    let plan = settings.as_deref().map(plan_settings).transpose()?;
    match &plan {
        Some(plan) => ensure_running(&plan.config, state_dir, program)?,
        None => ensure_running(&enabled(RemoteConfig::default()), state_dir, program)?,
    }
    let enrolled = add_desktop(input, state_dir)?;
    if let (Some(path), Some(plan)) = (settings.as_deref(), plan)
        && let Err(error) = enable_settings_at(path, SETTINGS_LOCK_WAIT)
        && plan.state != State::Fresh
    {
        return Err(error);
    }
    Ok(enrolled)
}

fn add_desktop(
    input: &control::desktop::DesktopEnroll,
    state_dir: &Path,
) -> super::Result<control::desktop::DesktopEnrolled> {
    let address = control::address(state_dir);
    match control::request(&address, &Request::DesktopEnroll(Box::new(input.clone()))) {
        Ok(Response::DesktopEnrolled(enrolled)) => Ok(enrolled),
        Ok(_) => Err(Error::Unexpected.into()),
        Err(control::Error::NoAnswer | control::Error::Frame(_)) => Err(Error::Outdated.into()),
        Err(error) => Err(error.into()),
    }
}

/// `start`s the daemon with the settings at `path` and `add`s the phone,
/// then turns those settings on. Settings that cannot be changed stop it
/// before anything starts.
fn enroll_then_keep(
    path: Option<&Path>,
    state_dir: &Path,
    start: impl FnOnce(&RemoteConfig) -> super::Result<()>,
    add: impl FnOnce() -> super::Result<Enrolled>,
) -> super::Result<Enrolled> {
    let plan = path.map(plan_settings).transpose()?;
    match &plan {
        Some(plan) => start(&plan.config)?,
        None => start(&enabled(RemoteConfig::default()))?,
    }
    let enrolled = add()?;
    if let (Some(path), Some(plan)) = (path, plan) {
        keep_settings(path, plan.state, state_dir, &enrolled)?;
    }
    Ok(enrolled)
}

fn add_phone(input: &Input, state_dir: &Path) -> super::Result<Enrolled> {
    let address = control::address(state_dir);
    match control::request(&address, &Request::Enroll(input.enroll.clone())) {
        Ok(Response::Enrolled(enrolled)) => Ok(enrolled),
        Ok(_) => Err(Error::Unexpected.into()),
        // A daemon from before `Enroll` closes without answering.
        Err(control::Error::NoAnswer | control::Error::Frame(_)) => Err(Error::Outdated.into()),
        Err(error) => Err(error.into()),
    }
}

/// Turns on the settings at `path` for the phone just `enrolled`. A host
/// with no Sheprd files has no app to stop the daemon, so failing there
/// costs only a later install and the pairing stands. With Sheprd here the
/// daemon would not last: the pairing fails, and the phone, told so, is
/// removed again rather than left behind.
fn keep_settings(
    path: &Path,
    state: State,
    state_dir: &Path,
    enrolled: &Enrolled,
) -> super::Result<()> {
    let Err(error) = enable_settings_at(path, SETTINGS_LOCK_WAIT) else {
        return Ok(());
    };
    if state == State::Fresh {
        tracing::warn!(%error, "Could not turn on remote control in new Sheprd settings");
        return Ok(());
    }
    if let Err(error) = revoke(state_dir, enrolled.device.clone()) {
        tracing::warn!(%error, "Could not remove a phone whose pairing failed");
    }
    Err(error)
}

/// Revokes `device` on this host's daemon; one already gone is fine.
/// Blocking.
pub fn revoke(state_dir: &Path, device: control::DeviceId) -> super::Result<()> {
    let address = control::address(state_dir);
    match control::request(&address, &Request::Revoke { device }) {
        Ok(_)
        | Err(control::Error::Daemon {
            code: ErrorCode::UnknownDevice,
            ..
        }) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn ensure_running(config: &RemoteConfig, state_dir: &Path, program: PathBuf) -> super::Result<()> {
    let manager = Manager::current()?;
    let home = sheprd_client::local_path::home_dir().ok_or(Error::NoHome)?;
    let config_home = sheprd_client::local_var("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let host = Host {
        file: manager.file(&home, &config_home, state_dir),
        manager,
        state_dir: state_dir.to_owned(),
        program: Some(program.clone()),
        // A newer enrolled release may supersede this copy below.
        release: Some(
            option_env!("HERDR_RELEASE_VERSION")
                .unwrap_or(env!("CARGO_PKG_VERSION"))
                .to_owned(),
        ),
    };
    let address = control::address(state_dir);
    let send = |request: &Request| control::request(&address, request);
    let host = host.newer_install(&home).unwrap_or(host);
    let expected = host.release.as_deref();
    if let Ok(unit) = fs::read_to_string(&host.file)
        && !ours(&unit, &program)
    {
        // Start a package service before comparing versions. A custom
        // service stays with its owner even when it runs an older build.
        let running = match send(&Request::Status) {
            Ok(Response::Status(status)) => status.version,
            Ok(_) => return Err(Error::Unexpected.into()),
            Err(_) => {
                for step in host.manager.start(&host.file) {
                    service::run(&step)?;
                }
                wait_for_daemon(&address, None)?
            }
        };
        if host.manager == Manager::Systemd
            && !host.file.is_symlink()
            && let Some(release) = expected
            && let Some(updated) =
                service::upgrade::replacement(&unit, &home, state_dir, &program, release, &running)
        {
            switch_unit(
                &host,
                &unit,
                &updated,
                || service::stop_for_reload(&host, &send),
                service::run,
                || wait_for_daemon(&address, expected).map(drop),
            )?;
        }
        return Ok(());
    }
    service::reconcile(config, &host, send, service::run)?;
    wait_for_daemon(&address, expected).map(drop)
}

/// systemd restarts only this user service. Restore the previous unit on
/// failure so the phone can still reach the machine after a bad update.
fn switch_unit(
    host: &Host,
    original: &str,
    updated: &str,
    mut stop: impl FnMut(),
    mut run: impl FnMut(&service::Step) -> super::Result<()>,
    verify: impl FnOnce() -> super::Result<()>,
) -> super::Result<()> {
    let mut load = |text: &str| -> super::Result<()> {
        settings_files::replace(&host.file, text).map_err(io_error("write", &host.file))?;
        // A manually started daemon can still own the port. Stop it only
        // after the write succeeds, including when restoring the old unit.
        stop();
        for step in host.manager.load(&host.file) {
            run(&step)?;
        }
        Ok(())
    };
    if fs::read_to_string(&host.file).map_err(io_error("read", &host.file))? != original {
        return Err(Error::Outdated.into());
    }
    if let Err(error) = load(updated).and_then(|()| verify()) {
        if fs::read_to_string(&host.file).as_deref().ok() == Some(updated)
            && let Err(rollback) = load(original)
        {
            tracing::warn!(%rollback, "Could not restore the previous remote control service");
        }
        return Err(error);
    }
    Ok(())
}

/// Whether a service file's `text` was written for `program` by Sheprd: it
/// names `program`, or the release folder `program` sits in,
/// `.../herdr-remote-control/bin/VERSION/NAME`, with any release, since a
/// unit an older release wrote names that release's folder. Paths are
/// matched as the service writers escape them.
fn ours(text: &str, program: &Path) -> bool {
    if service::files::mentions(text, &program.to_string_lossy()) {
        return true;
    }
    let Some(bin) = program.parent().and_then(Path::parent) else {
        return false;
    };
    if bin.file_name().is_none_or(|name| name != "bin")
        || bin
            .parent()
            .and_then(Path::file_name)
            .is_none_or(|name| name != "herdr-remote-control")
    {
        return false;
    }
    let mut prefix = bin.to_string_lossy().into_owned();
    prefix.push(std::path::MAIN_SEPARATOR);
    service::files::mentions(text, &prefix)
}

/// Sheprd's settings on this host, `None` when it has no configuration
/// root.
fn settings_path() -> Option<PathBuf> {
    let dir = sheprd_client::local_path::config_dir().ok()?;
    Some(dir.join("config-gpui.toml"))
}

/// If `path` is `<root>/sheprd/config-gpui.toml` and neither it nor its
/// overrides exist yet while `<root>/herdr/` still holds Sheprd settings,
/// target the legacy path so a running older Sheprd sees the change and an
/// upgraded Sheprd migrates it with remote control enabled.
fn effective_settings_path(path: &Path) -> PathBuf {
    let local = settings_files::overrides_path(path);
    if fs::symlink_metadata(path).is_ok() || fs::symlink_metadata(&local).is_ok() {
        return path.to_owned();
    }
    let Some(legacy_dir) = path
        .parent()
        .and_then(sheprd_client::local_path::legacy_config_dir_for)
    else {
        return path.to_owned();
    };
    let legacy = legacy_dir.join("config-gpui.toml");
    let legacy_local = settings_files::overrides_path(&legacy);
    if fs::symlink_metadata(&legacy_local).is_ok() {
        return legacy;
    }
    let has_legacy_non_managed = match settings_files::read(&legacy) {
        Ok(Some(text)) => settings_files::personal(&text).is_some(),
        Ok(None) => fs::symlink_metadata(&legacy).is_ok(),
        Err(_) => true,
    };
    if has_legacy_non_managed {
        legacy
    } else {
        path.to_owned()
    }
}

/// What turning on the settings at a path takes, worked out before any of
/// it is done, so every file is checked before one is written.
#[derive(Debug)]
struct SettingsPlan {
    /// `[remote]` as those settings set it, turned on.
    config: RemoteConfig,
    state: State,
    changes: Vec<SettingsChange>,
}

#[derive(Debug)]
enum SettingsChange {
    Create(PathBuf, String),
    Remove(PathBuf),
    Replace(PathBuf, String),
}

impl SettingsChange {
    fn apply(&self) -> super::Result<()> {
        match self {
            Self::Create(path, text) => {
                settings_files::create(path, text).map_err(io_error("create", path))
            }
            Self::Remove(path) => fs::remove_file(path).map_err(io_error("remove", path)),
            Self::Replace(path, text) => {
                settings_files::replace(path, text).map_err(io_error("write", path))
            }
        }
    }
}

/// [`SettingsPlan`] for Sheprd's settings at `path`, as Sheprd reads them:
/// it rewrites a managed `path` and loads its overrides beside it. Those
/// take the change, seeded as Sheprd's first launch would seed them when
/// missing. A personal `path` from before overrides, which Sheprd moves
/// into them, takes it instead. Writes nothing. Blocking.
fn plan_settings(path: &Path) -> super::Result<SettingsPlan> {
    plan_settings_for(&effective_settings_path(path))
}

fn plan_settings_for(path: &Path) -> super::Result<SettingsPlan> {
    let local = settings_files::overrides_path(path);
    let original = settings_files::read(path).map_err(io_error("read", path))?;
    let personal = original.as_deref().and_then(settings_files::personal);
    let overrides = settings_files::read(&local).map_err(io_error("read", &local))?;
    let state = State::of(personal, overrides.as_deref());
    let personal_on = personal.map(|text| turned_on(path, text)).transpose()?;
    let overrides_on = overrides
        .as_deref()
        .map(|text| turned_on(&local, text))
        .transpose()?;
    let replace = |path: &Path, text| SettingsChange::Replace(path.to_owned(), text);
    let (config, changes) = match (personal_on, overrides_on) {
        (Some((config, changed)), None) => (
            config,
            changed
                .map(|text| replace(path, text))
                .into_iter()
                .collect(),
        ),
        // A copy of `path` Sheprd made and has yet to finish moving. It
        // matches byte for byte, so it is dropped and Sheprd moves `path`
        // again, with the change: stopping between the two steps leaves a
        // move Sheprd starts over, never two files that differ.
        (Some((config, changed)), Some(_)) if state == State::Moving => {
            let changes = match changed {
                Some(text) => vec![SettingsChange::Remove(local), replace(path, text)],
                None => Vec::new(),
            };
            (config, changes)
        }
        // Overrides, and maybe a personal file that differs from them,
        // which Sheprd leaves for a person to settle: both take the change.
        (personal_on, Some((config, changed))) => {
            let personal_changed = personal_on.and_then(|(_, changed)| changed);
            let changes = changed
                .map(|text| replace(&local, text))
                .into_iter()
                .chain(personal_changed.map(|text| replace(path, text)))
                .collect();
            (config, changes)
        }
        (None, None) => {
            let (config, changed) = turned_on(&local, settings_files::OVERRIDES_SEED)?;
            let text = changed.unwrap_or_else(|| settings_files::OVERRIDES_SEED.to_owned());
            (config, vec![SettingsChange::Create(local, text)])
        }
    };
    Ok(SettingsPlan {
        config,
        state,
        changes,
    })
}

/// Turns on the settings at `path`, so Sheprd keeps the daemon running
/// rather than stopping it, including when it is installed here later.
/// Sheprd's own lock, waited for up to `wait`, keeps its saves and moves
/// apart from this. Blocking.
fn enable_settings_at(path: &Path, wait: Duration) -> super::Result<RemoteConfig> {
    let deadline = Instant::now() + wait;
    for _ in 0..4 {
        let effective = effective_settings_path(path);
        let parent = effective.parent().unwrap_or(Path::new("."));
        sheprd_client::config_migration::create_config_dir(parent)
            .map_err(io_error("create", parent))?;
        let lock = lock_settings_until(&effective, deadline)?;
        // Recheck against the canonical `path` under the lock: if Sheprd
        // migrated `herdr/` into `sheprd/` while we waited, retry against the
        // current location instead of creating fresh legacy overrides.
        if effective_settings_path(path) != effective {
            drop(lock);
            continue;
        }
        let plan = plan_settings_for(&effective)?;
        for change in &plan.changes {
            change.apply()?;
        }
        return Ok(plan.config);
    }
    Err(Error::SettingsLocked {
        path: settings_files::lock_path(path),
    }
    .into())
}

/// Takes Sheprd's lock on the settings at `path`, held until the file
/// returned is dropped. Sheprd may be stopped while holding it, so this
/// gives up after `deadline` rather than outlasting the SSH job that ran it.
fn lock_settings_until(path: &Path, deadline: Instant) -> super::Result<fs::File> {
    let lock_path = settings_files::lock_path(path);
    let lock = settings_files::open_lock(&lock_path).map_err(io_error("open", &lock_path))?;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(SETTINGS_LOCK_POLL);
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(Error::SettingsLocked { path: lock_path }.into());
            }
            Err(fs::TryLockError::Error(source)) => {
                return Err(io_error("lock", &lock_path)(source));
            }
        }
    }
}

/// `[remote]` as `text` sets it, turned on, and `text` with `enabled =
/// true` when it does not say so already.
fn turned_on(path: &Path, text: &str) -> super::Result<(RemoteConfig, Option<String>)> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        remote: RemoteConfig,
    }
    let config_error = |source: Box<dyn std::error::Error + Send + Sync>| Error::Config {
        path: path.to_owned(),
        source,
    };
    let file: File = toml::from_str(text).map_err(|error| config_error(Box::new(error)))?;
    if file.remote.enabled {
        return Ok((file.remote, None));
    }
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| config_error(Box::new(error)))?;
    let (key, value) = super::config::Edit::Enabled(true).entry()?;
    let remote = document
        .entry("remote")
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
    if let Some(table) = remote.as_table_like_mut() {
        table.insert(key, toml_edit::Item::Value(value));
    }
    Ok((enabled(file.remote), Some(document.to_string())))
}

fn io_error(operation: &'static str, path: &Path) -> impl FnOnce(io::Error) -> super::Error {
    let path = path.to_owned();
    move |source| super::Error::Io {
        operation,
        path,
        source,
    }
}

fn enabled(config: RemoteConfig) -> RemoteConfig {
    RemoteConfig {
        enabled: true,
        ..config
    }
}

fn checked_version(running: String, expected: Option<&str>) -> super::Result<String> {
    if expected.is_some_and(|version| version != running) {
        return Err(Error::Outdated.into());
    }
    Ok(running)
}

fn wait_for_daemon(address: &Path, expected: Option<&str>) -> super::Result<String> {
    let deadline = Instant::now() + START_WAIT;
    loop {
        match control::request(address, &Request::Status) {
            Ok(Response::Status(status)) => {
                return checked_version(status.version, expected);
            }
            Ok(_) => return Err(Error::Unexpected.into()),
            Err(error) if Instant::now() >= deadline => {
                return Err(Error::NotStarted(error).into());
            }
            Err(_) => thread::sleep(START_POLL),
        }
    }
}

/// Writes `path` readable by this user alone.
pub(super) fn write_private(path: &Path, bytes: &[u8]) -> super::Result<()> {
    let failed = |source| super::Error::Io {
        operation: "write",
        path: path.to_owned(),
        source,
    };
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(failed)?;
    io::Write::write_all(&mut file, bytes).map_err(failed)?;
    // A file that existed keeps its old mode through `open`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(failed)?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
