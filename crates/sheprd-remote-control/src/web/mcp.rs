//! Paired phones manage servers on a specific computer. Never send command
//! arguments, environment variables, credentials or authorization links.
pub(super) mod manage;
use super::{ApiError, Device, Shared};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use sheprd_mcp::gateway::{Config, Error, Result};
use uuid::Uuid;

#[derive(Serialize)]
pub(super) struct Status {
    id: Uuid,
    name: String,
    version: String,
    enabled: bool,
    approved: bool,
    shared: bool,
    authentication: bool,
    signed: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    id: Uuid,
    version: String,
    enabled: Option<bool>,
    #[serde(default)]
    forget: bool,
}
fn run(config: &Config, change: Option<Change>) -> Result<Vec<Status>> {
    if let Some(change) = change {
        let current = config.read()?;
        let record = current
            .active()
            .find(|r| r.id == change.id && r.version.to_string() == change.version)
            .ok_or(Error::Changed)?;
        if !current.trusted(record) {
            return Err(Error::Invalid);
        }
        match (change.enabled, change.forget) {
            (Some(enabled), false) => {
                let mut next = record.clone();
                next.server.enabled = enabled;
                config.edit(|s| {
                    if !s.trusted(record) {
                        return Err(Error::Invalid);
                    }
                    s.put(Some(record), next)
                })?;
            }
            (None, true) => config.forget(record)?,
            _ => return Err(Error::Invalid),
        }
    }
    let settings = config.read()?;
    settings
        .active()
        .map(|r| {
            Ok(Status {
                id: r.id,
                name: r.server.name.clone(),
                version: r.version.to_string(),
                enabled: r.server.enabled,
                approved: settings.trusted(r),
                shared: r.shared,
                authentication: r.server.requires_secret(),
                signed: r.server.requires_secret() && config.signed_in(r)?,
            })
        })
        .collect()
}
async fn request(
    state: Shared,
    change: Option<Change>,
) -> std::result::Result<Json<Vec<Status>>, ApiError> {
    if state.demo {
        return Err(ApiError::Invalid("MCP is unavailable in demo mode"));
    }
    tokio::task::spawn_blocking(move || run(&Config::local()?, change))
        .await
        .map_err(|_| ApiError::Invalid("MCP request interrupted"))?
        .map(Json)
        .map_err(|_| ApiError::Invalid("Refresh the MCP list and check the computer’s settings"))
}
pub(super) async fn list(
    State(state): State<Shared>,
    _device: Device,
) -> std::result::Result<Json<Vec<Status>>, ApiError> {
    request(state, None).await
}
pub(super) async fn change(
    State(state): State<Shared>,
    _device: Device,
    Json(change): Json<Change>,
) -> std::result::Result<Json<Vec<Status>>, ApiError> {
    request(state, Some(change)).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sheprd_mcp::gateway::{Record, Server};

    #[test]
    fn mobile_changes_require_approval_and_a_current_version() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::at(dir.path().join("test"));
        let mut r = Record::new(Server {
            name: "local".into(),
            command: Some("test-executable".into()),
            args: vec!["private-argument".into()],
            ..Server::default()
        });
        r.shared = true;
        r.writer = "remote".into();
        r.home = "remote".into();
        config
            .edit(|s| {
                s.member = "local".into();
                s.sync = true;
                s.merge(vec![r.clone()])
            })
            .unwrap();
        let change = |version| {
            Some(Change {
                id: r.id,
                version,
                enabled: Some(true),
                forget: false,
            })
        };
        let rows = run(&config, None).unwrap();
        let text = serde_json::to_string(&rows).unwrap();
        assert!(!text.contains("private-argument"));
        assert!(!text.contains("test-executable"));
        assert!(matches!(
            run(&config, change(rows[0].version.clone())),
            Err(Error::Invalid)
        ));
        config.edit(|s| s.put(Some(&r), r.clone())).unwrap();
        let version = run(&config, None).unwrap()[0].version.clone();
        assert!(run(&config, change(version.clone())).unwrap()[0].enabled);
        assert!(matches!(run(&config, change(version)), Err(Error::Changed)));
    }
}
