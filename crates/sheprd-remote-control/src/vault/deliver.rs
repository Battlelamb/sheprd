//! Writing what a phone delivered. Every item must answer a request that is
//! pending here, for the same key, destination, and workspace: a phone
//! writes only where an agent asked.

use super::{
    audit,
    ledger::Entry,
    now_secs, pending,
    receipts::{CommandNote, Note},
    requests::Pending,
};
use crate::{
    control::{
        DeviceId,
        vault::{DeliverItem, DeliverReceipt, Delivered, Refusal, Source},
    },
    web::State,
};
use sheprd_credentials::writer::{
    self, Destination, Error as WriteError, Roots, SecretValue, Tracking,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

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
            let outcome = match write(state, device, &item) {
                Ok((generation, note)) => {
                    let summary = note.text.clone();
                    notes.push(note);
                    Delivered::Written {
                        generation,
                        summary,
                    }
                }
                Err(reason) => Delivered::Refused { reason },
            };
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

fn write(state: &State, device: &DeviceId, item: &DeliverItem) -> Result<(u64, Note), Refusal> {
    writer::validate_key(&item.name).map_err(|error| refusal(&error))?;
    let destination = writer::parse_destination(&item.dest).map_err(|error| refusal(&error))?;
    let secret = SecretValue::from_secret(item.value.clone()).map_err(|error| refusal(&error))?;
    let asked = answered_by(pending(state), item, &destination)?;
    // Nothing gives that file to agents yet, so a value in it would reach
    // nobody.
    if destination == Destination::Env {
        return Err(Refusal::InvalidDestination);
    }
    let worktree = asked.wire.worktree.as_deref().map(PathBuf::from);
    if let Some(relative) = destination.relative() {
        let root = worktree
            .as_deref()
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
    let generation = ledger.reserve().map_err(failed)?;
    let credentials = vault.credentials();
    let roots = Roots {
        workspace: worktree.as_deref(),
        credentials: &credentials,
        store: vault.store,
        env: None,
    };
    let receipt = writer::write(&roots, &item.name, &destination, &secret)
        .map_err(|error| refusal(&error))?;
    vault.mark_answered(&asked.wire.id);
    let command = (asked.wire.source == Source::Command)
        .then(|| {
            vault.commands.answer(&asked.wire.id, &receipt.summary);
            CommandNote::new(state, &asked.wire.pane, &receipt.summary)
        })
        .flatten();
    let recorded = ledger.record(Entry {
        device: device.clone(),
        name: item.name.clone(),
        workspace: asked.wire.workspace,
        // A keychain entry belongs to no worktree.
        worktree: asked.wire.worktree.filter(|_| destination.in_workspace()),
        dest: destination.to_string(),
        generation,
        written: now_secs(),
    });
    // The value is in place: say so, though a later removal will not find it.
    if let Err(error) = recorded {
        failed(error);
    }
    Ok((
        generation,
        Note {
            command,
            request: asked.wire.id,
            pane: asked.wire.pane,
            text: receipt.summary,
        },
    ))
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
