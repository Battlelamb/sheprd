//! Making Linux desktop machines and Macs: one install at a time, started and stopped
//! by a human, run on a backend worker, and reported in status replies.

use super::{BrokerEngine, parse_name};
use crate::{Error, Result, backend::Backend, install::Install};
use sheprd_machine_broker_client::protocol::{
    DEFAULT_LINUX_IMAGE, InstallInfo, MACOS_INSTALL, Owner, OwnerKind, Reply,
};
use sheprd_machine_host::Name;
use std::sync::{Arc, PoisonError};

/// Name a Linux machine gets when the request gives none; later ones are
/// `ubuntu-2` and on.
const LINUX_NAME: &str = "ubuntu";
/// The same for a Mac.
const MACOS_NAME: &str = "mac";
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
        let image = image.unwrap_or_else(|| DEFAULT_LINUX_IMAGE.to_owned());
        if image == MACOS_INSTALL {
            return Err(Error::InvalidRequest("macOS is not a Linux image".into()));
        }
        self.create(owner, name, image)
    }

    pub(super) fn create_macos(&self, owner: Owner, name: Option<String>) -> Result<Reply> {
        self.create(owner, name, MACOS_INSTALL.to_owned())
    }

    fn create(&self, owner: Owner, name: Option<String>, image: String) -> Result<Reply> {
        owner.validate()?;
        if owner.kind != OwnerKind::Human {
            return Err(Error::Unauthorized(
                "only a human caller may create a machine".into(),
            ));
        }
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
            None if image == MACOS_INSTALL => free_name(MACOS_NAME, &taken)?,
            None => free_name(LINUX_NAME, &taken)?,
        };
        // The install this one replaces ended; its outcome is logged first.
        self.record_outcome(&mut slot);
        let defaults = self.lock_state().settings.new_machines.clone();
        let install = Arc::new(Install::new(machine.clone(), image.clone(), defaults));
        if install.is_macos() {
            self.backend.begin_macos_install(Arc::clone(&install))?;
        } else {
            self.backend.begin_linux_install(Arc::clone(&install))?;
        }
        let action = action(&install);
        let info = install.info();
        *slot = Slot {
            current: Some(install),
            reported: false,
        };
        drop(slot);
        self.lock_state().audit.record(
            action,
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
            action(&current),
            Some(current.machine().as_str().to_owned()),
            None,
            outcome,
        );
    }

    fn lock_install(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.install.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the audit log calls making `install`'s machine.
fn action(install: &Install) -> &'static str {
    if install.is_macos() {
        "create_macos"
    } else {
        "create_linux"
    }
}

/// `base`, or the first of `base-2`, `base-3`, … no machine has.
fn free_name(base: &str, taken: &[String]) -> Result<Name> {
    let free = |text: &str| !taken.iter().any(|item| item == text);
    if free(base) {
        return parse_name(base);
    }
    (2..=MAX_NAME_TRIES)
        .map(|number| format!("{base}-{number}"))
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
            free_name(LINUX_NAME, &taken(&[]))
                .map(|n| n.to_string())
                .ok(),
            Some("ubuntu".into())
        );
        assert_eq!(
            free_name(LINUX_NAME, &taken(&["ubuntu", "ubuntu-2"]))
                .map(|n| n.to_string())
                .ok(),
            Some("ubuntu-3".into())
        );
    }
}
