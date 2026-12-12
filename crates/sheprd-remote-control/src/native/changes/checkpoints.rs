//! `/api/v2/workspaces/{workspace}/checkpoints`: a workspace's agent
//! checkpoints, listed, taken, and restored here on the host with the same
//! scripts and refs the desktop's checkpoints dialog uses
//! (`sheprd_vcs::checkpoint::direct`), so both always agree.

use super::write::{blocking, resolved};
use crate::web::{ApiError, Device, Shared};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use sheprd_client::ConnectTarget;
use sheprd_vcs::{
    checkpoint::{Checkout, Checkpoint, Error, direct, host_for, valid_id},
    git::claim,
};

/// The longest label a phone may give a checkpoint.
pub(crate) const MAX_LABEL: usize = 200;

/// One checkpoint, newest first in a listing.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) id: String,
    /// Unix seconds, on this computer's clock.
    pub(crate) created: i64,
    pub(crate) label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) branch: Option<String>,
    pub(crate) files: u64,
    pub(crate) additions: u64,
    pub(crate) deletions: u64,
}

impl From<Checkpoint> for Listed {
    fn from(checkpoint: Checkpoint) -> Self {
        Self {
            id: checkpoint.id,
            created: checkpoint.created,
            label: checkpoint.label,
            branch: checkpoint.branch,
            files: checkpoint.diff.files,
            additions: checkpoint.diff.additions,
            deletions: checkpoint.diff.deletions,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Listing {
    pub(crate) checkpoints: Vec<Listed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TakeBody {
    #[serde(default)]
    label: Option<String>,
}

/// A checkpoint taken: `id` is absent when nothing changed since the last.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Taken {
    pub(crate) id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Restored {}

pub(crate) async fn list(
    State(state): State<Shared>,
    _device: Device,
    Path(workspace): Path<String>,
) -> Result<Json<Listing>, ApiError> {
    let checkout = resolved(&state, &workspace).await?;
    let checkpoints =
        blocking(move || direct::list(&checkpoints_of(&checkout)?, direct::here)).await?;
    Ok(Json(Listing {
        checkpoints: checkpoints.into_iter().map(Listed::from).collect(),
    }))
}

pub(crate) async fn take(
    State(state): State<Shared>,
    _device: Device,
    Path(workspace): Path<String>,
    Json(body): Json<TakeBody>,
) -> Result<Json<Taken>, ApiError> {
    let label = body.label.unwrap_or_default();
    if label.len() > MAX_LABEL || label.chars().any(char::is_control) {
        return Err(ApiError::Invalid(
            "a checkpoint label is one line of at most 200 bytes",
        ));
    }
    let label = match label.trim() {
        "" => "From the phone".to_owned(),
        label => label.to_owned(),
    };
    let checkout = resolved(&state, &workspace).await?;
    let id = blocking(move || {
        let _claim = claim::claim(&checkout)?;
        direct::create(&checkpoints_of(&checkout)?, &label, direct::here)
    })
    .await?;
    Ok(Json(Taken { id }))
}

pub(crate) async fn restore(
    State(state): State<Shared>,
    _device: Device,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<Json<Restored>, ApiError> {
    if !valid_id(&id) {
        return Err(ApiError::NotFound);
    }
    let checkout = resolved(&state, &workspace).await?;
    blocking(move || {
        let _claim = claim::claim(&checkout)?;
        direct::restore(&checkpoints_of(&checkout)?, &id, direct::here)
    })
    .await?;
    Ok(Json(Restored {}))
}

/// Use the desktop's local script support check before interpreting Git's
/// common directory as a POSIX path.
fn checkpoints_of(checkout: &claim::Resolved) -> sheprd_vcs::Result<Checkout> {
    let host = host_for(&ConnectTarget::Local, true)
        .ok_or(Error::Script(sheprd_client::Error::ScriptUnsupported))?;
    Checkout::new(host, &checkout.common_dir, Some(&checkout.branch))
        .ok_or_else(|| Error::Checkout.into())
}
