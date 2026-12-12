//! A phone can lose the HTTP reply after the chat has accepted a prompt.
//! Reserve before forwarding. Even after a daemon restart an unfinished
//! reservation is ambiguous, never permission to forward the prompt again.
use super::{ApiError, Device, Shared, TypedFrom, render::now_ms};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sheprd_chat_protocol::{Command, CommandId, DeliveryTarget, Rejection};
use std::{fs, io, path::PathBuf, sync::Mutex};
use uuid::Uuid;

const KEEP_MS: u64 = 8 * 24 * 60 * 60 * 1000;
const LIMIT: usize = 4096;

pub(crate) struct Receipts {
    path: PathBuf,
    writer: Mutex<()>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("could not read delivery receipts")]
    Read(#[from] io::Error),
    #[error("invalid delivery receipt store")]
    Format(#[from] serde_json::Error),
    #[error("could not save delivery receipts")]
    Write(#[from] crate::auth::Error),
}

#[derive(Deserialize, Serialize)]
struct Record {
    key: [u8; 32],
    digest: [u8; 32],
    created: u64,
    command: CommandId,
    outcome: Outcome,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum Outcome {
    Accepted { command: CommandId },
    Rejected { reason: Rejection },
    Unknown,
    Conflict,
    Full,
    Gone,
    Unsupported,
}

enum Reservation {
    Forward(CommandId),
    Existing(Outcome),
}

impl Receipts {
    pub(crate) fn new(dir: &std::path::Path) -> Self {
        Self {
            path: dir.join("prompt-receipts.json"),
            writer: Mutex::new(()),
        }
    }

    fn read(&self, now: u64) -> Result<Vec<Record>, Error> {
        let mut rows: Vec<Record> = match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        rows.retain(|r| now.saturating_sub(r.created) < KEEP_MS);
        Ok(rows)
    }

    fn save(&self, rows: &[Record]) -> Result<(), Error> {
        crate::auth::devices::write_private(&self.path, &serde_json::to_vec(rows)?)?;
        Ok(())
    }

    fn reserve(&self, key: [u8; 32], digest: [u8; 32], now: u64) -> Result<Reservation, Error> {
        let _guard = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rows = self.read(now)?;
        if let Some(row) = rows.iter().find(|r| r.key == key) {
            return Ok(Reservation::Existing(if row.digest == digest {
                row.outcome
            } else {
                Outcome::Conflict
            }));
        }
        if rows.len() >= LIMIT {
            return Ok(Reservation::Existing(Outcome::Full));
        }
        let command = CommandId::random();
        rows.push(Record {
            key,
            digest,
            command,
            created: now,
            outcome: Outcome::Unknown,
        });
        self.save(&rows)?;
        Ok(Reservation::Forward(command))
    }

    fn finish(
        &self,
        key: [u8; 32],
        command: CommandId,
        outcome: Outcome,
        now: u64,
    ) -> Result<Outcome, Error> {
        let _guard = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rows = self.read(now)?;
        let Some(row) = rows
            .iter_mut()
            .find(|r| r.key == key && r.command == command)
        else {
            return Ok(Outcome::Unknown);
        };
        row.outcome = outcome;
        self.save(&rows)?;
        Ok(outcome)
    }
}

fn identity(device: &Device, pane: &str, id: Uuid) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update((device.0.0.len() as u64).to_be_bytes());
    hash.update(device.0.0.as_bytes());
    hash.update(pane.as_bytes());
    hash.update(id.as_bytes());
    hash.finalize().into()
}

async fn store<T: Send + 'static>(
    state: &Shared,
    op: impl FnOnce(&Receipts) -> Result<T, Error> + Send + 'static,
) -> Result<T, ApiError> {
    let state = state.clone();
    Ok(tokio::task::spawn_blocking(move || op(&state.deliveries))
        .await
        .map_err(|_| ApiError::Invalid("receipt lookup interrupted"))??)
}

pub(super) async fn lookup(
    State(state): State<Shared>,
    device: Device,
    Path((pane, id)): Path<(String, Uuid)>,
) -> Result<Json<Outcome>, ApiError> {
    let key = identity(&device, &pane, id);
    store(&state, move |db| {
        Ok(Json(
            db.read(now_ms())?
                .iter()
                .find(|r| r.key == key)
                .map_or(Outcome::Unknown, |r| r.outcome),
        ))
    })
    .await
}

#[derive(Deserialize, Serialize)]
pub(super) struct Request {
    target: DeliveryTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft_editor: Option<sheprd_chat_protocol::EditorId>,
    prompt: Command,
}

pub(super) async fn deliver(
    State(state): State<Shared>,
    device: Device,
    TypedFrom(origin): TypedFrom,
    Path((pane, id)): Path<(String, Uuid)>,
    Json(request): Json<Request>,
) -> Result<Json<Outcome>, ApiError> {
    let digest: [u8; 32] =
        Sha256::digest(serde_json::to_vec(&request).map_err(Error::Format)?).into();
    let Command::Prompt {
        text,
        attachments,
        origin: claimed,
    } = request.prompt
    else {
        return Err(ApiError::Invalid(
            "only ordinary chat prompts can be delivered",
        ));
    };
    let key = identity(&device, &pane, id);
    let reservation = store(&state, move |db| db.reserve(key, digest, now_ms())).await?;
    let command = match reservation {
        Reservation::Existing(outcome) => return Ok(Json(outcome)),
        Reservation::Forward(command) => command,
    };
    // Keep waiting for the ACP acknowledgement even if the HTTP peer leaves.
    let task = tokio::spawn(async move {
        let outcome = if let Some(chat) = state.hub.chat(&pane) {
            if !chat.read(|t| t.prompt_delivery_v1) {
                Outcome::Unsupported
            } else if let Ok(attachments) = state.uploads.resolve(&attachments, now_ms()) {
                let prompt = Command::DeliverPrompt {
                    target: Box::new(request.target),
                    draft_editor: request.draft_editor,
                    text,
                    attachments,
                    origin: TypedFrom::prompt(origin, claimed.as_ref(), &device.0),
                };
                match chat.command_with_id(command, prompt).await {
                    Ok(None) => Outcome::Accepted { command },
                    Ok(Some(reason)) => Outcome::Rejected { reason },
                    Err(_) => Outcome::Unknown,
                }
            } else {
                Outcome::Rejected {
                    reason: Rejection::UnknownFile,
                }
            }
        } else {
            Outcome::Gone
        };
        store(&state, move |db| db.finish(key, command, outcome, now_ms())).await
    });
    Ok(Json(task.await.map_err(|_| {
        ApiError::Invalid("delivery interrupted")
    })??))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_lost_reply_or_restart_never_replays_a_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let db = Receipts::new(dir.path());
        let key = [1; 32];
        let digest = [2; 32];
        let Reservation::Forward(command) = db.reserve(key, digest, 1).unwrap() else {
            panic!()
        };
        let db = Receipts::new(dir.path());
        assert!(matches!(
            db.reserve(key, digest, 2).unwrap(),
            Reservation::Existing(Outcome::Unknown)
        ));
        assert!(matches!(
            db.reserve(key, [3; 32], 3).unwrap(),
            Reservation::Existing(Outcome::Conflict)
        ));
        db.finish(key, command, Outcome::Accepted { command }, 4)
            .unwrap();
        assert!(
            matches!(db.reserve(key,digest,5).unwrap(),Reservation::Existing(Outcome::Accepted{command:id}) if id==command)
        );
        assert!(db.read(KEEP_MS + 1).unwrap().is_empty());
    }

    #[test]
    fn identical_messages_have_independent_scoped_receipts() {
        let phone = Device(crate::control::DeviceId("phone".into()));
        let other = Device(crate::control::DeviceId("other".into()));
        let id = Uuid::new_v4();
        let key = identity(&phone, "a", id);
        assert_ne!(key, identity(&phone, "b", id));
        assert_ne!(key, identity(&other, "a", id));
        assert_ne!(key, identity(&phone, "a", Uuid::new_v4()));
    }
}
