//! Taking back what a phone delivered, and telling it what is still here.
//! A phone sees and removes only its own writes.

use super::{Error, audit, env_file, ledger::Entry, now_secs};
use crate::{
    control::{
        DeviceId,
        vault::{Held, RemoveItem, RemoveReceipt, Removed, Target},
    },
    web::State,
};
use sheprd_credentials::writer::{self, Destination, Roots};
use std::path::Path;

/// What this computer holds from `device`. Blocking.
pub(crate) fn held(state: &State, device: &DeviceId) -> Result<Vec<Held>, Error> {
    Ok(state
        .vault
        .ledger()?
        .entries()
        .iter()
        .filter(|entry| entry.device == *device)
        .map(|entry| Held {
            name: entry.name.clone(),
            target: target(entry),
            worktree: entry.worktree.clone(),
            dest: entry.dest.clone(),
            generation: entry.generation,
            written: entry.written,
        })
        .collect())
}

/// Removes what each of `items` wrote, while it is still the latest write
/// there. One that fails stops the rest; asking again is safe. Blocking.
pub(crate) fn remove(
    state: &State,
    device: &DeviceId,
    items: Vec<RemoveItem>,
) -> Result<Vec<RemoveReceipt>, Error> {
    let vault = &state.vault;
    let _changing = vault.changing();
    items
        .into_iter()
        .map(|item| {
            let status = remove_one(state, device, &item)?;
            if status == Removed::Removed {
                audit::append(
                    &vault.dir,
                    &audit::Event {
                        time: now_secs(),
                        action: "remove",
                        name: &item.name,
                        device: &device.0,
                        target: &item.target,
                        dest: &item.dest,
                        request: None,
                        result: status,
                    },
                );
            }
            Ok(RemoveReceipt {
                name: item.name,
                status,
            })
        })
        .collect()
}

fn remove_one(state: &State, device: &DeviceId, item: &RemoveItem) -> Result<Removed, Error> {
    let vault = &state.vault;
    let Ok(destination) = writer::parse_destination(&item.dest) else {
        return Ok(Removed::Absent);
    };
    let dest = destination.to_string();
    let mut ledger = vault.ledger()?;
    let Some(entry) = ledger
        .entries()
        .iter()
        .find(|entry| {
            entry.generation == item.generation
                && entry.device == *device
                && entry.name == item.name
                && entry.dest == dest
                && target(entry) == item.target
        })
        .cloned()
    else {
        let workspace = item.target.workspace();
        return Ok(
            if ledger.superseded(&item.name, workspace, &dest, item.generation) {
                Removed::Superseded
            } else {
                Removed::Absent
            },
        );
    };
    let root = entry.worktree.as_deref().map(Path::new);
    // A deleted worktree took the file with it.
    let gone = root.is_some_and(|root| !root.exists());
    let removed = if destination == Destination::Env {
        env_file::remove(&vault.dir, &item.name)?
    } else {
        !gone
            && writer::remove(
                &Roots {
                    workspace: root,
                    credentials: &vault.credentials(),
                    store: vault.store,
                    env: None,
                },
                &item.name,
                &destination,
            )?
    };
    ledger.forget(entry.generation)?;
    Ok(if removed {
        Removed::Removed
    } else {
        Removed::Absent
    })
}

pub(super) fn target(entry: &Entry) -> Target {
    match &entry.workspace {
        Some(workspace) => Target::Workspace {
            workspace: workspace.clone(),
        },
        None => Target::Computer,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{
        control::vault::{DeliverItem, Delivered},
        vault::deliver,
    };
    use secrecy::ExposeSecret as _;

    #[test]
    fn stale_or_foreign_removals_leave_the_latest_environment_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::web::tests::state(dir.path());
        let phone = DeviceId("phone".into());
        let write = |value: &str| {
            let (receipts, _) = deliver(
                &state,
                &phone,
                vec![DeliverItem {
                    name: "KEY".into(),
                    value: value.into(),
                    target: Target::Computer,
                    dest: "env".into(),
                    request: None,
                    allow_tracked: false,
                }],
            );
            let Delivered::Written { generation, .. } = receipts[0].outcome else {
                panic!("computer delivery refused")
            };
            generation
        };
        let take = |device: &DeviceId, generation| {
            remove(
                &state,
                device,
                vec![RemoveItem {
                    name: "KEY".into(),
                    target: Target::Computer,
                    dest: "env".into(),
                    generation,
                }],
            )
            .unwrap()[0]
                .status
        };
        let old = write("first-secret");
        let new = write("second-secret");
        assert!(new > old);
        assert_eq!(take(&phone, old), Removed::Superseded);
        assert_eq!(take(&DeviceId("other".into()), new), Removed::Absent);
        assert_eq!(
            env_file::read(&state.vault.dir).unwrap()[0]
                .1
                .expose_secret(),
            "second-secret"
        );
        assert_eq!(take(&phone, new), Removed::Removed);
        assert_eq!(take(&phone, new), Removed::Absent);
        assert!(held(&state, &phone).unwrap().is_empty());
        assert!(env_file::read(&state.vault.dir).unwrap().is_empty());
        let log = std::fs::read_to_string(state.vault.dir.join("audit.jsonl")).unwrap();
        assert_eq!(log.lines().count(), 3);
        assert!(log.contains("removed") && !log.contains("-secret"));
    }
}
