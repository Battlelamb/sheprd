//! Demo mode blocks real Git actions and loopback proxies on the phone API.

use super::{get, post, send, signed_in, state, terminal::authorized};
use crate::{
    hub::{Hub, Layout, Workspace},
    web::{Shared, State},
};
use axum::http::StatusCode;
use serde_json::json;
use sheprd_client::protocol::ClientShellWorktree;
use std::sync::Arc;

fn demo_state(dir: &std::path::Path, project_dir: &std::path::Path) -> Shared {
    let cwd = project_dir.to_string_lossy().into_owned();
    let workspace = Workspace {
        id: "w1".into(),
        label: "demo".into(),
        branch: Some("feat/demo".into()),
        cwd: cwd.clone(),
        worktree: Some(ClientShellWorktree {
            key: cwd,
            label: "demo".into(),
            is_linked_worktree: true,
        }),
        session: None,
        chats: Vec::new(),
        terminals: Vec::new(),
    };
    let layout = Layout {
        connected: true,
        boot: "demo-boot".into(),
        working: 0,
        workspaces: vec![workspace],
    };
    let base = Arc::try_unwrap(state(dir)).ok().unwrap();
    Arc::new(State {
        demo: true,
        hub: Hub::offline(layout),
        ..base
    })
}

#[tokio::test]
async fn demo_mode_refuses_project_cloning_and_creation_without_writing_files() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let existing = projects.join("existing");
    std::fs::create_dir_all(&existing).unwrap();
    let state = demo_state(dir.path(), &existing);
    let (_, token) = signed_in(&state, 11);

    let (status, _, body) = send(
        &state,
        authorized(
            post(
                "/api/v2/projects",
                json!({
                    "clone": "https://example.invalid/org/repo.git",
                    "name": "cloned",
                    "root": projects.to_string_lossy(),
                }),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(!projects.join("cloned").exists());

    let (status, _, body) = send(
        &state,
        authorized(
            post(
                "/api/v2/projects",
                json!({
                    "name": "empty-repo",
                    "root": projects.to_string_lossy(),
                }),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(!projects.join("empty-repo").exists());
}

#[tokio::test]
async fn demo_mode_blocks_git_worktree_actions_and_browser_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let existing = projects.join("existing");
    std::fs::create_dir_all(&existing).unwrap();
    let state = demo_state(dir.path(), &existing);
    let (_, token) = signed_in(&state, 12);

    let (status, _, body) = send(
        &state,
        authorized(
            get(&format!(
                "/api/v2/new/sources?cwd={}",
                existing.to_string_lossy()
            )),
            &token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sources: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        sources,
        json!({ "branches": [], "checkouts": [], "repository": null })
    );

    let (status, _, body) = send(
        &state,
        authorized(
            post(
                "/api/v2/workspaces",
                json!({
                    "agent": "claude",
                    "branch": "feat/new",
                    "cwd": existing.to_string_lossy(),
                }),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _, body) = send(
        &state,
        authorized(
            post(
                "/api/v2/workspaces",
                json!({
                    "agent": "claude",
                    "cwd": existing.to_string_lossy(),
                    "source": { "kind": "pull", "number": 42, "head": "feat/pr" },
                }),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _, body) = send(
        &state,
        authorized(
            post("/api/v2/workspaces/w1/remove-worktree", json!({})),
            &token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _, _) = send(&state, authorized(get("/api/v2/browser/1/page"), &token)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn automation_reads_and_actions_require_a_paired_non_demo_computer() {
    let dir = tempfile::tempdir().unwrap();
    let state = demo_state(dir.path(), dir.path());
    let (_, token) = signed_in(&state, 11);
    let requests = || {
        [
            get("/api/v2/automations"),
            get("/api/v2/automations/runs/42"),
            post(
                "/api/v2/automations/actions",
                json!({
                    "id": uuid::Uuid::new_v4(),
                    "request": {"action": "pause", "script": "example", "hash": "revision"}
                }),
            ),
        ]
    };
    for request in requests() {
        assert_eq!(send(&state, request).await.0, StatusCode::UNAUTHORIZED);
    }
    for request in requests() {
        assert_eq!(
            send(&state, authorized(request, &token)).await.0,
            StatusCode::FORBIDDEN
        );
    }
    assert!(!dir.path().join("automation-receipts").exists());
}
