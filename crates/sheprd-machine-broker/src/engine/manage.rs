//! What only a person does to machines and images: deleting, renaming, and
//! keeping a temporary machine.

use super::{BrokerEngine, Clock, OWNERSHIP_WAIT_TIMEOUT, parse_name};
use crate::{Error, Result, backend::Backend, history::RENAMED_FROM};
use sheprd_machine_broker_client::protocol::{Owner, OwnerKind, Reply};
use sheprd_machine_host::Name;

/// Keeps a machine's names away from every claim while its folder changes.
struct Reserved<'a, B: Backend> {
    engine: &'a BrokerEngine<B>,
    leaving: String,
    coming: Option<String>,
}

impl<B: Backend> Drop for Reserved<'_, B> {
    fn drop(&mut self) {
        let mut state = self.engine.lock_state();
        state.in_progress_deletes.remove(&self.leaving);
        state.pending_deletes.remove(&self.leaving);
        if let Some(coming) = &self.coming {
            state.pending_clones.remove(coming);
        }
        drop(state);
        self.engine.notify.notify_all();
    }
}

impl<B: Backend> BrokerEngine<B> {
    pub(super) fn delete_machine(
        &self,
        owner: Owner,
        machine: &str,
        clock: Clock,
    ) -> Result<Reply> {
        only_a_person(&owner, "delete a machine")?;
        let name = parse_name(machine)?;
        let _gate = self.acquire_machine_gate(name.as_str(), Some(OWNERSHIP_WAIT_TIMEOUT))?;
        let _reserved = self.reserve_idle(&name, None, clock)?;
        self.backend.delete_machine(&name)?;
        let mut state = self.lock_state();
        state.disposable_machines.remove(name.as_str());
        state.started_by_agents.remove(name.as_str());
        state.audit.record(
            "delete_machine",
            Some(name.as_str().to_owned()),
            Some(owner),
            "ok",
        );
        Ok(Reply::Deleted {
            name: name.as_str().to_owned(),
        })
    }

    pub(super) fn rename_machine(
        &self,
        owner: Owner,
        machine: &str,
        new_name: &str,
        clock: Clock,
    ) -> Result<Reply> {
        only_a_person(&owner, "rename a machine")?;
        let name = parse_name(machine)?;
        let new_name = parse_name(new_name)?;
        if name == new_name {
            return Ok(Reply::Machine {
                machine: self.machine_info(name.as_str(), clock.now())?,
            });
        }
        let _gate = self.acquire_machine_gate(name.as_str(), Some(OWNERSHIP_WAIT_TIMEOUT))?;
        {
            let reserved = self.reserve_idle(&name, Some(&new_name), clock)?;
            self.backend.rename_machine(&name, &new_name)?;
            let mut state = self.lock_state();
            if let Some(source) = state.disposable_machines.remove(name.as_str()) {
                state
                    .disposable_machines
                    .insert(new_name.as_str().to_owned(), source);
            }
            state.audit.record(
                "rename_machine",
                Some(new_name.as_str().to_owned()),
                Some(owner),
                format!("{RENAMED_FROM}{name}"),
            );
            drop(state);
            drop(reserved);
        }
        Ok(Reply::Machine {
            machine: self.machine_info(new_name.as_str(), clock.now())?,
        })
    }

    /// Makes a temporary machine permanent. Whoever drives it drives on.
    pub(super) fn keep_machine(&self, owner: Owner, machine: &str, clock: Clock) -> Result<Reply> {
        only_a_person(&owner, "keep a temporary machine")?;
        let name = parse_name(machine)?;
        let name = name.as_str();
        let info = self.machine_info(name, clock.now())?;
        {
            let mut guard = self.lock_state();
            let state = &mut *guard;
            if state.pending_deletes.contains(name) {
                return Err(Error::NotFound(format!("machine {name}")));
            }
            let kept = state.disposable_machines.remove(name).is_some();
            let watchers = state.watchers.get_mut(name).into_iter().flatten();
            for lease in state
                .drivers
                .get_mut(name)
                .into_iter()
                .chain(state.parked.get_mut(name))
                .chain(watchers)
            {
                lease.disposable = false;
            }
            if !kept {
                return Ok(Reply::Machine { machine: info });
            }
            state
                .audit
                .record("keep", Some(name.to_owned()), Some(owner), "ok");
        }
        Ok(Reply::Machine {
            machine: self.machine_info(name, clock.now())?,
        })
    }

    pub(super) fn delete_image(&self, owner: Owner, image: &str) -> Result<Reply> {
        only_a_person(&owner, "delete an image")?;
        let image = self.find_image(image)?;
        self.backend.delete_image(&image)?;
        self.lock_state()
            .audit
            .record("delete_image", None, Some(owner), image.as_str());
        Ok(Reply::Deleted {
            name: image.as_str().to_owned(),
        })
    }

    pub(super) fn rename_image(&self, owner: Owner, image: &str, new_name: &str) -> Result<Reply> {
        only_a_person(&owner, "rename an image")?;
        let image = self.find_image(image)?;
        let new_name = parse_name(new_name)?;
        if image != new_name {
            self.backend.rename_image(&image, &new_name)?;
            self.lock_state().audit.record(
                "rename_image",
                None,
                Some(owner),
                format!("{image} is now {new_name}"),
            );
        }
        let image = self
            .backend
            .list_images()?
            .into_iter()
            .find(|item| item.name == new_name.as_str())
            .ok_or_else(|| Error::NotFound(format!("image {new_name}")))?;
        Ok(Reply::Image { image })
    }

    pub(super) fn find_image(&self, image: &str) -> Result<Name> {
        let name = parse_name(image)?;
        let images = self.backend.list_images()?;
        if images.iter().any(|item| item.name == name.as_str()) {
            Ok(name)
        } else {
            Err(Error::NotFound(format!("image {name}")))
        }
    }

    /// Takes `name`, and the name it is to get, out of everyone's reach.
    /// Refuses a machine that runs or that anyone drives, the caller included:
    /// they let go of it first. The caller holds the machine's gate.
    fn reserve_idle(
        &self,
        name: &Name,
        coming: Option<&Name>,
        clock: Clock,
    ) -> Result<Reserved<'_, B>> {
        let now = clock.now();
        let machine = name.as_str();
        let reserved = {
            let mut state = self.lock_state();
            state.prune_expired(now);
            if let Some(lease) = state.drivers.get(machine) {
                return Err(Error::Busy(format!(
                    "{machine} is held by {}",
                    lease.owner.display_name()
                )));
            }
            if state.is_reserved_or_deleting(machine) || state.has_machine_in_flight(machine) {
                return Err(Error::Busy(format!("{machine} is busy; try again")));
            }
            if let Some(coming) = coming {
                if state.is_reserved_or_deleting(coming.as_str()) {
                    return Err(Error::AlreadyExists(format!("machine {coming}")));
                }
                state.pending_clones.insert(coming.as_str().to_owned());
            }
            // In progress already, so the clean up of temporary machines
            // leaves it alone and a failed delete is not tried again.
            state.pending_deletes.insert(machine.to_owned());
            state.in_progress_deletes.insert(machine.to_owned());
            Reserved {
                engine: self,
                leaving: machine.to_owned(),
                coming: coming.map(|coming| coming.as_str().to_owned()),
            }
        };
        let machines = self.backend.list_machines()?;
        if let Some(coming) = coming
            && machines.iter().any(|item| item.name == coming.as_str())
        {
            return Err(Error::AlreadyExists(format!("machine {coming}")));
        }
        let current = machines
            .iter()
            .find(|item| item.name == machine)
            .ok_or_else(|| Error::NotFound(format!("machine {machine}")))?;
        if current.state.is_live() {
            return Err(Error::MachineRunning(machine.to_owned()));
        }
        Ok(reserved)
    }
}

pub(super) fn only_a_person(owner: &Owner, to: &str) -> Result<()> {
    owner.validate()?;
    if owner.kind != OwnerKind::Human {
        return Err(Error::Unauthorized(format!("only a human caller may {to}")));
    }
    Ok(())
}
