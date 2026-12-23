//! The person's settings: kept on disk, changed by people only, and applied to
//! every agent whichever way it reached the broker.

use super::{BrokerEngine, manage::only_a_person, state::LeaseState};
use crate::{Error, Result, auth::replace_private_file, backend::Backend, backend::BackendMachine};
use sheprd_machine_broker_client::protocol::{
    BrokerSettings, CapacityInfo, NewMachineDefaults, Owner, OwnerKind, Reply, SettingsChange,
};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Something the person may keep agents from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Doing {
    MakeMachines,
    /// On a machine that is temporary or not: an agent may always start and
    /// stop its own temporary one.
    Power {
        temporary: bool,
    },
    RunCommands,
}

impl<B: Backend> BrokerEngine<B> {
    /// Keeps the person's settings in the file at `path`. If it cannot be
    /// read, agents get the strictest rules until the person sets them again,
    /// rather than ones the person may have taken away.
    pub fn keep_settings(&self, path: PathBuf) -> Result<()> {
        let (settings, outcome) = match read(&path) {
            Ok(settings) => (settings, Ok(())),
            Err(error) => {
                let strictest = BrokerSettings {
                    agents: sheprd_machine_broker_client::protocol::AgentRules::strictest(),
                    ..BrokerSettings::default()
                };
                (strictest, Err(error))
            }
        };
        let mut state = self.lock_state();
        state.settings = settings;
        state.settings_problem = outcome.as_ref().err().map(ToString::to_string);
        state.settings_path = Some(path);
        outcome
    }

    pub(super) fn settings(&self) -> Reply {
        let state = self.lock_state();
        Reply::BrokerSettings {
            settings: state.settings.clone(),
            problem: state.settings_problem.clone(),
        }
    }

    pub(super) fn update_settings(
        &self,
        owner: Owner,
        change: SettingsChange,
        now: Instant,
    ) -> Result<Reply> {
        only_a_person(&owner, "change the settings")?;
        if let SettingsChange::NewMachines { defaults } = &change {
            check_defaults(defaults)?;
        }
        // One writer at a time, so that an older file never replaces a newer.
        let _writing = self
            .settings_write
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (settings, path) = {
            let state = self.lock_state();
            (
                state.settings.clone().changed(change),
                state.settings_path.clone(),
            )
        };
        // Written first: a rule that would be gone after a restart is not one.
        if let Some(path) = path {
            let json = serde_json::to_vec_pretty(&settings)
                .map_err(|error| Error::Internal(format!("cannot encode settings: {error}")))?;
            replace_private_file(&path, &json)?;
        }
        let mut state = self.lock_state();
        state.settings = settings;
        state.settings_problem = None;
        state.shorten_agent_leases(now);
        state
            .audit
            .record("update_settings", None, Some(owner), "ok");
        drop(state);
        self.notify.notify_all();
        Ok(self.settings())
    }
}

impl LeaseState {
    /// Refuses what the person does not let agents do.
    pub(super) fn may(&self, owner: &Owner, doing: Doing) -> Result<()> {
        if owner.kind == OwnerKind::Human {
            return Ok(());
        }
        let rules = &self.settings.agents;
        let (allowed, what) = match doing {
            Doing::MakeMachines => (rules.make_machines, "make machines or images"),
            Doing::Power { temporary } => (
                rules.power || temporary,
                "start, stop, or change machines they did not make for themselves",
            ),
            Doing::RunCommands => (
                rules.run_commands,
                "run commands, copy files, or use the clipboard; the screen, mouse, and keyboard still work",
            ),
        };
        if allowed {
            return Ok(());
        }
        Err(Error::Unauthorized(format!(
            "the person at this computer does not let agents {what}. They can change that in Sheprd VM's settings"
        )))
    }

    /// `ttl`, or the longest the person lets an agent have.
    pub(super) fn ttl_for(&self, kind: OwnerKind, ttl: Duration) -> Duration {
        if kind == OwnerKind::Human {
            return ttl;
        }
        ttl.min(Duration::from_secs(
            self.settings.agents.longest_lease_seconds,
        ))
    }

    /// Brings agents' leases within a limit the person just lowered.
    fn shorten_agent_leases(&mut self, now: Instant) {
        let longest = Duration::from_secs(self.settings.agents.longest_lease_seconds);
        for lease in self.drivers.values_mut().chain(self.parked.values_mut()) {
            if lease.owner.kind != OwnerKind::Human {
                lease.ttl = lease.ttl.min(longest);
                lease.expires_at = lease.expires_at.min(now + longest);
            }
        }
    }

    /// Whether the slot an agent asks for is the one kept for the person:
    /// agents then have all the others already. With a single slot there is
    /// none to spare, and agents use it.
    pub(super) fn kept_for_person(
        &self,
        kind: OwnerKind,
        machine: Option<&str>,
        capacity: &CapacityInfo,
        machines: &[BackendMachine],
    ) -> bool {
        if kind == OwnerKind::Human
            || !self.settings.agents.keep_slot_for_person
            || capacity.limit < 2
        {
            return false;
        }
        let theirs = |name: &String| {
            self.started_by_agents.contains(name)
                || self.parked.contains_key(name)
                || self
                    .drivers
                    .get(name)
                    .is_some_and(|lease| lease.owner.kind != OwnerKind::Human)
        };
        let held = machines
            .iter()
            .filter(|item| Some(item.name.as_str()) != machine)
            .filter(|item| item.state.is_live() || self.starting_machines.contains(&item.name))
            .filter(|item| theirs(&item.name))
            .count();
        u32::try_from(held).unwrap_or(u32::MAX) >= capacity.limit - 1
    }
}

fn read(path: &Path) -> Result<BrokerSettings> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(BrokerSettings::default());
        }
        Err(error) => return Err(Error::Io(error)),
    };
    serde_json::from_slice::<BrokerSettings>(&bytes)
        .map(BrokerSettings::within_bounds)
        .map_err(|error| {
            Error::Internal(format!(
                "cannot read the settings at {}: {error}",
                path.display()
            ))
        })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn check_defaults(defaults: &NewMachineDefaults) -> Result<()> {
    patch(defaults).map(|_| ())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn check_defaults(_: &NewMachineDefaults) -> Result<()> {
    Ok(())
}

/// `defaults` as a change to a new machine's own settings.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn patch(defaults: &NewMachineDefaults) -> Result<sheprd_machine_host::Patch> {
    Ok(sheprd_machine_host::Patch {
        cpus: defaults.cpus,
        memory_gib: defaults.memory_gib,
        display: defaults.display.as_deref().map(str::parse).transpose()?,
    })
}
