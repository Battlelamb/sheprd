//! Making Linux desktop machines: one install at a time, started and stopped
//! by a human, run on a backend worker, and reported in status replies.

use super::{BrokerEngine, parse_name};
use crate::{Error, Result, backend::Backend, install::Install};
use sheprd_machine_broker_client::protocol::{
    DEFAULT_LINUX_IMAGE, InstallInfo, Owner, OwnerKind, Reply,
};
use sheprd_machine_host::Name;
use std::sync::{Arc, PoisonError};

/// Name a Linux machine gets when the request gives none; later ones are
/// `ubuntu-2` and on.
const DEFAULT_NAME: &str = "ubuntu";
/// Most numbered names tried before giving up.
const MAX_NAME_TRIES: u32 = 999;

/// The install slot: the install and whether its end was audited.
#[derive(Default)]
pub(super) struct Slot {
    current: Option<Arc<Install>>,
    reported: bool,
}

impl<B: Backend> BrokerEngine<B> {
    pub(super) fn create_linux(
        &self,
        owner: Owner,
        name: Option<String>,
        image: Option<String>,
    ) -> Result<Reply> {
        owner.validate()?;
        if owner.kind != OwnerKind::Human {
            return Err(Error::Unauthorized(
                "only a human caller may create a machine".into(),
            ));
        }
        let image = image.unwrap_or_else(|| DEFAULT_LINUX_IMAGE.to_owned());
        let mut slot = self.lock_install();
        if let Some(current) = &slot.current
            && current.info().is_some_and(|info| info.running())
        {
            return Err(Error::Busy(format!(
                "machine {} is being made",
                current.machine()
            )));
        }
        let taken = self
            .backend
            .list_machines()?
            .into_iter()
            .map(|item| item.name)
            .collect::<Vec<_>>();
        let machine = match name {
            Some(raw) => {
                let name = parse_name(&raw)?;
                if taken.iter().any(|item| item == name.as_str()) {
                    return Err(Error::AlreadyExists(format!("machine {name}")));
                }
                name
            }
            None => free_name(&taken)?,
        };
        // The install this one replaces ended; its outcome is logged first.
        self.record_outcome(&mut slot);
        let install = Arc::new(Install::new(machine.clone(), image.clone()));
        self.backend.begin_linux_install(Arc::clone(&install))?;
        let info = install.info();
        *slot = Slot {
            current: Some(install),
            reported: false,
        };
        drop(slot);
        self.lock_state().audit.record(
            "create_linux",
            Some(machine.as_str().to_owned()),
            Some(owner),
            format!("started from {image}"),
        );
        Ok(Reply::Install { install: info })
    }

    pub(super) fn cancel_install(&self, owner: Owner) -> Result<Reply> {
        owner.validate()?;
        if owner.kind != OwnerKind::Human {
            return Err(Error::Unauthorized(
                "only a human caller may stop a machine install".into(),
            ));
        }
        let mut slot = self.lock_install();
        let Some(current) = slot.current.clone() else {
            return Ok(Reply::Install { install: None });
        };
        let running = current.info().is_some_and(|info| info.running());
        if running {
            current.cancel();
        } else {
            self.record_outcome(&mut slot);
            *slot = Slot::default();
        }
        drop(slot);
        self.lock_state().audit.record(
            "cancel_install",
            Some(current.machine().as_str().to_owned()),
            Some(owner),
            if running { "stopping" } else { "dismissed" },
        );
        Ok(Reply::Install {
            install: if running { current.info() } else { None },
        })
    }

    /// The install to report, auditing its end once and forgetting it once
    /// its machine is made.
    pub(super) fn install_info(&self) -> Option<InstallInfo> {
        let mut slot = self.lock_install();
        let current = slot.current.clone()?;
        let info = current.info();
        self.record_outcome(&mut slot);
        if current.finished() {
            *slot = Slot::default();
        }
        info
    }

    /// Audits how an ended install went, so the audit log has it whether or
    /// not anyone polled status before it is read, replaced, or dismissed.
    pub(super) fn settle_install(&self) {
        let mut slot = self.lock_install();
        self.record_outcome(&mut slot);
    }

    /// Records the slot's outcome once, if its install has ended.
    fn record_outcome(&self, slot: &mut Slot) {
        let Some(current) = slot.current.clone() else {
            return;
        };
        let info = current.info();
        let ended = current.finished() || info.as_ref().is_some_and(|info| !info.running());
        if !ended || slot.reported {
            return;
        }
        slot.reported = true;
        let outcome = match &info {
            None => "made".to_owned(),
            Some(info) => match &info.phase {
                sheprd_machine_broker_client::protocol::InstallPhase::Failed { message } => {
                    format!("failed: {message}")
                }
                _ => "ended".to_owned(),
            },
        };
        self.lock_state().audit.record(
            "create_linux",
            Some(current.machine().as_str().to_owned()),
            None,
            outcome,
        );
    }

    fn lock_install(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.install.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `ubuntu`, or the first of `ubuntu-2`, `ubuntu-3`, … no machine has.
fn free_name(taken: &[String]) -> Result<Name> {
    let free = |text: &str| !taken.iter().any(|item| item == text);
    if free(DEFAULT_NAME) {
        return parse_name(DEFAULT_NAME);
    }
    (2..=MAX_NAME_TRIES)
        .map(|number| format!("{DEFAULT_NAME}-{number}"))
        .find(|text| free(text))
        .map_or_else(
            || Err(Error::AlreadyExists("no free machine name".into())),
            |text| parse_name(&text),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_names_skip_taken_ones() {
        let taken = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            free_name(&taken(&[])).map(|n| n.to_string()).ok(),
            Some("ubuntu".into())
        );
        assert_eq!(
            free_name(&taken(&["ubuntu", "ubuntu-2"]))
                .map(|n| n.to_string())
                .ok(),
            Some("ubuntu-3".into())
        );
    }
}
