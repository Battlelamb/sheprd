//! Read-only context for a phone draft. Never attach to, resize, scroll,
//! mark read or type into the pane. Chat references carry no transcript.
use crate::web::{ApiError, Device, Shared, read_scrolled};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Chat { pane: String },
    Terminal { pane: String, tab: String },
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Answer {
    Chat { epoch: String },
    Terminal { rows: Vec<String> },
}

pub(crate) async fn request(
    State(state): State<Shared>,
    _device: Device,
    Path(workspace): Path<String>,
    Json(request): Json<Request>,
) -> Result<Json<Answer>, ApiError> {
    let layout = state.hub.layout();
    if state.demo || !layout.connected {
        return Err(ApiError::NotFound);
    }
    match request {
        Request::Chat { pane } => {
            let (ws, _) = layout.chat(&pane).ok_or(ApiError::NotFound)?;
            if ws.id != workspace {
                return Err(ApiError::NotFound);
            }
            let cursor = state
                .hub
                .chat(&pane)
                .and_then(|chat| chat.connected_cursor())
                .ok_or(ApiError::NotFound)?;
            Ok(Json(Answer::Chat {
                epoch: cursor.epoch.to_string(),
            }))
        }
        Request::Terminal { pane, tab } => {
            let matches = |snapshot: &crate::hub::Layout| {
                snapshot.connected
                    && snapshot.boot == layout.boot
                    && snapshot
                        .terminal(&pane)
                        .is_some_and(|(ws, term)| ws.id == workspace && term.tab == tab)
            };
            if !matches(&layout) {
                return Err(ApiError::NotFound);
            }
            let screen = read_scrolled(&state, &pane, 0, None).await?;
            if !matches(&state.hub.layout()) {
                return Err(ApiError::NotFound);
            }
            Ok(Json(Answer::Terminal {
                rows: visible_rows(&screen.text)?,
            }))
        }
    }
}

fn visible_rows(text: &str) -> Result<Vec<String>, ApiError> {
    if text.len() > 128 * 1024 || text.lines().count() > 500 {
        return Err(ApiError::Invalid("terminal screen too large"));
    }
    let (_, rows) = super::model::screen(text);
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut line = String::new();
            for run in row {
                if !run.hidden {
                    line.extend(run.text.chars().filter(|c| !c.is_control()));
                }
            }
            line
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_text_can_enter_a_draft() -> Result<(), ApiError> {
        let rows = visible_rows("test\x1b[8mprivate\x1b[0m\n\x1b[31mfailed\x1b[0m")?;
        assert_eq!(rows[0], "test");
        assert_eq!(rows[1], "failed");
        assert!(visible_rows(&"x".repeat(128 * 1024 + 1)).is_err());
        assert!(visible_rows(&"row\n".repeat(501)).is_err());
        Ok(())
    }
}
