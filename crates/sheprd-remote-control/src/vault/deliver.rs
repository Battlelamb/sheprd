//! A phone can provision this computer directly. Writes into a workspace
//! always answer a matching request, as does any delivery naming one.

use super::{
    audit, env_file,
    ledger::Entry,
    now_secs, pending,
    receipts::{CommandNote, Note},
    requests::Pending,
};
use crate::{
    control::{
        DeviceId,
        vault::{DeliverItem, DeliverReceipt, Delivered, Refusal, Source, Target},
    },
    web::State,
};
use sheprd_credentials::writer::{
    self, Destination, Error as WriteError, Roots, SecretValue, Tracking,
};
use std::{path::Path, time::Duration};

/// How long Git may take to say whether a path is ignored.
const GIT_LIMIT: Duration = Duration::from_secs(5);

/// Writes each of `items` from `device`, in order, and returns a receipt
/// for each with the notes their chats are to get. Blocking.
pub(crate) fn deliver(
    state: &State,
    device: &DeviceId,
    items: Vec<DeliverItem>,
) -> (Vec<DeliverReceipt>, Vec<Note>) {
    let vault = &state.vault;
    let _changing = vault.changing();
    let mut notes = Vec::new();
    let receipts = items
        .into_iter()
        .map(|item| {
            let outcome = write(state, device, &item, &mut notes)
                .unwrap_or_else(|reason| Delivered::Refused { reason });
            let result = match &outcome {
                Delivered::Written { .. } => None,
                Delivered::Refused { reason } => Some(*reason),
            };
            // The folder is there once anything was written; a refusal
            // before that has nowhere to be logged but the daemon's log.
            if vault.dir.is_dir() {
                audit::append(
                    &vault.dir,
                    &audit::Event {
                        time: now_secs(),
                        action: "deliver",
                        name: audited(&item.name),
                        device: &device.0,
                        target: &item.target,
                        dest: audited(&item.dest),
                        request: item.request.as_deref().map(audited),
                        result: result.map_or(serde_json::json!("written"), |reason| {
                            serde_json::json!(reason)
                        }),
                    },
                );
            }
            DeliverReceipt {
                name: item.name,
                outcome,
            }
        })
        .collect();
    (receipts, notes)
}

/// What a phone sent, short enough for a line of the log.
fn audited(text: &str) -> &str {
    let end = (0..=text.len().min(writer::MAX_DESTINATION))
        .rev()
        .find(|end| text.is_char_boundary(*end));
    &text[..end.unwrap_or(0)]
}

fn write(
    state: &State,
    device: &DeviceId,
    item: &DeliverItem,
    notes: &mut Vec<Note>,
) -> Result<Delivered, Refusal> {
    writer::validate_key(&item.name).map_err(|error| refusal(&error))?;
    let destination = writer::parse_destination(&item.dest).map_err(|error| refusal(&error))?;
    let secret = SecretValue::from_secret(item.value.clone()).map_err(|error| refusal(&error))?;
    if destination == Destination::Env && item.target != Target::Computer {
        return Err(Refusal::InvalidDestination);
    }
    let asked = if item.request.is_some() {
        Some(answered_by(pending(state), item, &destination)?.wire)
    } else if item.target == Target::Computer && !destination.in_workspace() {
        None
    } else {
        return Err(Refusal::UnknownRequest);
    };
    let worktree = asked
        .as_ref()
        .and_then(|request| request.worktree.as_deref())
        .filter(|_| destination.in_workspace());
    if let Some(relative) = destination.relative() {
        let root = worktree
            .map(Path::new)
            .filter(|root| root.is_dir())
            .ok_or(Refusal::NoWorkspace)?;
        if !item.allow_tracked && committable(root, relative) {
            return Err(Refusal::NotIgnored);
        }
    }

    let vault = &state.vault;
    let failed = |error: super::Error| {
        tracing::warn!(%error, "could not record a vault delivery");
        Refusal::WriteFailed
    };
    writer::ensure_private_dir(&vault.dir).map_err(|error| refusal(&error))?;
    let mut ledger = vault.ledger().map_err(failed)?;
    let dest = destination.to_string();
    if let Some(expected) = item.expected_generation {
        let latest = ledger
            .entries()
            .iter()
            .filter(|entry| entry.at(&item.name, item.target.workspace(), &dest))
            .map(|entry| entry.generation)
            .max();
        if latest != Some(expected) {
            return Err(Refusal::Superseded);
        }
    }
    let generation = ledger.reserve().map_err(failed)?;
    let summary = if destination == Destination::Env {
        env_file::upsert(&vault.dir, &item.name, &secret).map_err(|error| refusal(&error))?;
        format!(
            "Saved {} ({} bytes) for agents started on this computer",
            item.name,
            secret.byte_len()
        )
    } else {
        let roots = Roots {
            workspace: worktree.map(Path::new),
            credentials: &vault.credentials(),
            store: vault.store,
            env: None,
        };
        writer::write(&roots, &item.name, &destination, &secret)
            .map_err(|error| refusal(&error))?
            .summary
    };
    let recorded = ledger.record(Entry {
        device: device.clone(),
        name: item.name.clone(),
        workspace: item.target.workspace().map(str::to_owned),
        worktree: worktree.map(str::to_owned),
        dest,
        generation,
        written: now_secs(),
    });
    // The value is in place: say so, though a later removal will not find it.
    if let Err(error) = recorded {
        failed(error);
    }
    if let Some(request) = asked {
        vault.mark_answered(&request.id);
        let command = if request.source == Source::Command {
            vault.commands.answer(&request.id, &summary);
            CommandNote::new(state, &request.pane, &summary)
        } else {
            None
        };
        notes.push(Note {
            command,
            request: request.id,
            pane: request.pane,
            text: summary.clone(),
        });
    }
    Ok(Delivered::Written {
        generation,
        summary,
    })
}

/// The pending request `item` answers.
fn answered_by(
    pending: Vec<Pending>,
    item: &DeliverItem,
    destination: &Destination,
) -> Result<Pending, Refusal> {
    let asked = item
        .request
        .as_deref()
        .and_then(|id| pending.into_iter().find(|one| one.wire.id == id))
        .ok_or(Refusal::UnknownRequest)?;
    if asked.wire.key != item.name
        || asked.destination != *destination
        || asked.wire.workspace.as_deref() != item.target.workspace()
    {
        return Err(Refusal::RequestMismatch);
    }
    Ok(asked)
}

/// Whether `git add .` could take `relative`. A Git that does not answer
/// counts as yes, which the person can still overrule.
fn committable(root: &Path, relative: &Path) -> bool {
    let git = sheprd_client::new_command("git");
    match writer::check_ignored(git, root, relative, GIT_LIMIT) {
        Ok(tracking) => tracking == Tracking::NotIgnored,
        Err(error) => {
            tracing::warn!(%error, "could not ask Git about a secret's destination");
            true
        }
    }
}

/// What a phone is told of `error`; the rest stays in the daemon's log,
/// which no error here puts a value in.
fn refusal(error: &WriteError) -> Refusal {
    match error {
        WriteError::InvalidDestination => Refusal::InvalidDestination,
        WriteError::InvalidKey => Refusal::InvalidName,
        WriteError::PathEscapesRoot | WriteError::SymlinkRefused { .. } => Refusal::OutsideRoot,
        WriteError::SecretTooLarge { .. } => Refusal::TooLarge,
        WriteError::WorkspaceNotFound => Refusal::NoWorkspace,
        error => {
            tracing::warn!(%error, "could not write a delivered secret");
            Refusal::WriteFailed
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::vault::held;
    use secrecy::ExposeSecret as _;

    #[test]
    fn conditional_delivery_requires_the_latest_generation_at_the_same_place() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::web::tests::state(dir.path());
        let first = DeviceId("first".into());
        let second = DeviceId("second".into());
        let write = |phone: &DeviceId, dest: &str, value: &str, expected_generation| {
            let item = DeliverItem {
                name: "API_KEY".into(),
                value: value.into(),
                target: Target::Computer,
                dest: dest.into(),
                expected_generation,
                request: None,
                allow_tracked: false,
            };
            let (mut receipts, _) = deliver(&state, phone, vec![item]);
            receipts.remove(0).outcome
        };
        let superseded = Delivered::Refused {
            reason: Refusal::Superseded,
        };
        assert_eq!(write(&first, "env", "missing", Some(0)), superseded);
        let Delivered::Written {
            generation: old, ..
        } = write(&first, "env", "first", None)
        else {
            panic!("initial delivery refused");
        };
        assert_eq!(
            write(&first, "keychain:test", "other", Some(old)),
            superseded
        );
        let Delivered::Written {
            generation: new, ..
        } = write(&second, " env ", "second", Some(old))
        else {
            panic!("matching replacement refused");
        };
        assert!(new > old);
        assert_eq!(write(&first, "env", "stale", Some(old)), superseded);
        assert!(held(&state, &first).unwrap().is_empty());
        assert_eq!(held(&state, &second).unwrap()[0].generation, new);
        assert_eq!(
            env_file::read(&state.vault.dir).unwrap()[0]
                .1
                .expose_secret(),
            "second"
        );
    }

    #[test]
    fn computer_setup_needs_no_chat_and_records_only_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::web::tests::state(dir.path());
        let phone = DeviceId("phone".into());
        let value = "private-test-value";
        let item = |dest: &str| DeliverItem {
            name: "API_KEY".into(),
            value: value.into(),
            target: Target::Computer,
            dest: dest.into(),
            expected_generation: None,
            request: None,
            allow_tracked: false,
        };
        let (receipts, notes) = deliver(&state, &phone, vec![item("env"), item("keychain:test")]);
        assert!(notes.is_empty());
        assert_eq!(receipts.len(), 2);
        assert!(matches!(receipts[0].outcome, Delivered::Written { .. }));
        // The fixture backs keychain writes with Store::File, which needs
        // Unix permissions. A refused write must never appear as held.
        if cfg!(unix) {
            assert!(matches!(receipts[1].outcome, Delivered::Written { .. }));
        } else {
            assert_eq!(
                receipts[1].outcome,
                Delivered::Refused {
                    reason: Refusal::WriteFailed,
                }
            );
        }
        assert!(!serde_json::to_string(&receipts).unwrap().contains(value));
        let entries = held(&state, &phone).unwrap();
        assert_eq!(entries.len(), if cfg!(unix) { 2 } else { 1 });
        assert!(entries.iter().any(|entry| entry.dest == "env"));
        assert!(
            entries
                .iter()
                .all(|one| one.target == Target::Computer && one.worktree.is_none())
        );
        for file in ["audit.jsonl", "held.json"] {
            let metadata = std::fs::read_to_string(state.vault.dir.join(file)).unwrap();
            assert!(metadata.contains("API_KEY"));
            assert!(!metadata.contains(value));
        }
        let (receipts, _) = deliver(&state, &phone, vec![item("file:somewhere")]);
        assert!(matches!(receipts[0].outcome, Delivered::Refused { .. }));
    }
}
