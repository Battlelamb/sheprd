//! Paired-device Git. All decisions are scoped to a listed checkout. A write
//! requires a short-lived snapshot and consumes one operation id, including after timeout.
mod checkout;
mod error;
mod publish;
mod receipts;
#[cfg(test)]
mod tests;

use crate::web::{ApiError, Device, Shared, now_ms};
use axum::{
    Json,
    extract::{Path, State},
};
use checkout::Checkout;
use error::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sheprd_vcs::git::claim;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Action {
    Status,
    Diff,
    History,
    Detail,
    Preview,
    Receipt,
    Stage,
    Unstage,
    Discard,
    Commit,
    Fetch,
    FastForward,
    Push,
    Publish,
    Create,
}
impl Action {
    fn writes(self) -> bool {
        !matches!(
            self,
            Self::Status
                | Self::Diff
                | Self::History
                | Self::Detail
                | Self::Preview
                | Self::Receipt
        )
    }
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    action: Action,
    #[serde(default)]
    purpose: Option<Action>,
    #[serde(default)]
    id: String,
    #[serde(default)]
    snapshot: String,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    staged: bool,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    message: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    base: String,
    #[serde(default)]
    head: String,
    #[serde(default)]
    guard: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reply {
    #[serde(default)]
    message: String,
    #[serde(default)]
    status: Option<checkout::Status>,
    #[serde(default)]
    history: Vec<checkout::Commit>,
    #[serde(default)]
    preview: Option<publish::Preview>,
    #[serde(default)]
    pull: Option<publish::Pull>,
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    unknown: bool,
}
impl Reply {
    fn text(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }
    fn failure(e: Error) -> Self {
        let unknown = matches!(e, Error::Uncertain | Error::Unconfirmed(_));
        Self {
            failed: true,
            unknown,
            ..Self::text(e.to_string())
        }
    }
}
fn digest(bytes: impl AsRef<[u8]>) -> String {
    base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        Sha256::digest(bytes),
    )
}

pub(crate) async fn handle(
    State(state): State<Shared>,
    Device(device): Device,
    Path(workspace): Path<String>,
    Json(req): Json<Request>,
) -> std::result::Result<Json<Reply>, ApiError> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
    if state.demo {
        return Err(ApiError::NotFound);
    }
    let slot = SLOTS.try_acquire().map_err(|_| ApiError::TooManyStreams)?;
    let dir = state.auth().state_dir().join("mobile-git");
    let scope = digest(
        serde_json::to_vec(&(device.0, &workspace))
            .map_err(|_| ApiError::Invalid("invalid workspace"))?,
    );
    let result = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        run(&state, &workspace, dir, &scope, &req)
    })
    .await
    .map_err(|_| ApiError::Invalid("Check the Git operation before continuing"))?;
    Ok(Json(result.unwrap_or_else(Reply::failure)))
}

fn run(state: &Shared, workspace: &str, dir: PathBuf, scope: &str, r: &Request) -> Result<Reply> {
    if r.action == Action::Receipt {
        return receipts::read(&dir, scope, &r.id);
    }
    let layout = state.hub.layout();
    let item = layout.workspace(workspace).ok_or(Error::Checkout)?;
    let branch = item
        .branch
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Checkout)?;
    if !std::path::Path::new(&item.cwd).is_absolute() {
        return Err(Error::Checkout);
    }
    let resolved = claim::resolve(&item.cwd, branch)?;
    let c = Checkout {
        repo: resolved,
        deadline: Instant::now() + Duration::from_secs(180),
        identity: digest(serde_json::to_vec(&(&layout.boot, scope, &item.cwd))?),
        github: state.github_publish,
    };
    let current = || {
        let latest = state.hub.layout();
        if latest.boot != layout.boot
            || latest
                .workspace(workspace)
                .is_none_or(|w| w.cwd != item.cwd || w.branch != item.branch)
        {
            return Err(Error::Stale);
        }
        Ok(())
    };
    if r.action.writes() {
        return receipts::record(&dir, scope, r, || {
            let _claim = claim::claim(&c.repo)?;
            current()?;
            c.execute(r, &current)
        });
    }
    let reply = c.execute(r, &current)?;
    current()?;
    Ok(reply)
}

impl Checkout {
    fn execute(&self, r: &Request, current: &impl Fn() -> Result<()>) -> Result<Reply> {
        use Action::*;
        let status = self.status()?;
        if r.action == Status {
            return Ok(Reply {
                status: Some(status),
                ..Reply::default()
            });
        }
        status.validate(&r.snapshot)?;
        if r.action.writes() && status.blocked {
            return Err(Error::Conflict);
        }
        current()?;
        match r.action {
            History | Detail | Diff => self.read(r, &status),
            Stage | Unstage | Discard | Commit | FastForward => self.write(r, &status),
            Fetch | Publish | Push | Preview | Create => self.remote(r, &status, current),
            Receipt | Status => Err(Error::Invalid),
        }
    }
}
