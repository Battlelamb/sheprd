//! Isolated native screenshot fixture for compact merged-hosts sidebar grouping.
use super::*;
use crate::{
    config::{Density, LayoutMode, Style},
    endpoint::Endpoint,
    state::ConnectionStatus,
};
use sheprd_client::ConnectTarget;

fn set_worktree(ws: &mut ClientShellWorkspace, key: &str, label: &str, linked: bool) {
    ws.worktree = serde_json::from_value(serde_json::json!({
        "key": key,
        "label": label,
        "is_linked_worktree": linked,
    }))
    .ok();
}

struct WorkspaceRow<'a> {
    id: &'a str,
    label: &'a str,
    branch: Option<&'a str>,
    repo: Option<(&'a str, &'a str, bool)>,
    status: AgentStatus,
}

fn configure_ws(ws: &mut ClientShellWorkspace, row: WorkspaceRow<'_>) {
    ws.workspace_id = row.id.into();
    ws.label = row.label.into();
    ws.new_workspace_cwd = format!("/src/{}", row.label);
    ws.branch = row.branch.map(Into::into);
    ws.agent_status = row.status;
    ws.worktree = None;
    if let Some((key, repo_label, linked)) = row.repo {
        set_worktree(ws, key, repo_label, linked);
    }
}

fn seed_merged(view: &mut SheprdWindow, mode: crate::config::MergeHosts) {
    view.config.features.moonframe_layouts = true;
    view.config.sidebar_style.merge_hosts = mode;
    view.config.layout.mode = LayoutMode::new(Density::Compact, Style::Flat);
    view.config.show_agents = false;

    view.endpoints.truncate(1);
    view.endpoints[0].connection.target = ConnectTarget::Local;
    view.endpoints[0].live.status = ConnectionStatus::Connected;
    view.live.status = ConnectionStatus::Connected;

    let mut local_snap = sidebar::layout_tests::snapshot(8);
    local_snap.agents.clear();
    let local_rows = [
        WorkspaceRow {
            id: "w-trail",
            label: "trail-tuberose",
            branch: Some("trail-tuberose"),
            repo: None,
            status: AgentStatus::Idle,
        },
        WorkspaceRow {
            id: "w-ms-hub",
            label: "ms-hub",
            branch: Some("main"),
            repo: Some(("/src/ms-hub/.git", "ms-hub", false)),
            status: AgentStatus::Working,
        },
        WorkspaceRow {
            id: "w-write",
            label: "write tools",
            branch: Some("write tools"),
            repo: Some(("/src/ms-hub/.git", "ms-hub", true)),
            status: AgentStatus::Idle,
        },
        WorkspaceRow {
            id: "w-pi",
            label: "pi durable",
            branch: Some("pi durable"),
            repo: Some(("/src/ms-hub/.git", "ms-hub", true)),
            status: AgentStatus::Idle,
        },
        WorkspaceRow {
            id: "w-d1",
            label: "durable-1-interrupted",
            branch: Some("durable-1-interrupted"),
            repo: Some(("/src/ms-hub/.git", "ms-hub", true)),
            status: AgentStatus::Idle,
        },
        WorkspaceRow {
            id: "w-d2",
            label: "durable-2-unsent",
            branch: Some("durable-2-unsent"),
            repo: Some(("/src/ms-hub/.git", "ms-hub", true)),
            status: AgentStatus::Working,
        },
        WorkspaceRow {
            id: "w-d3",
            label: "durable-3-idempotent",
            branch: Some("durable-3-idempotent"),
            repo: Some(("/src/ms-hub/.git", "ms-hub", true)),
            status: AgentStatus::Idle,
        },
        WorkspaceRow {
            id: "w-sheprd-main",
            label: "sheprd",
            branch: Some("main"),
            repo: Some(("/src/sheprd/.git", "sheprd", false)),
            status: AgentStatus::Idle,
        },
    ];
    for (ws, row) in local_snap.workspaces.iter_mut().zip(local_rows) {
        configure_ws(ws, row);
    }
    local_snap.focused_workspace_id = Some("w-ms-hub".into());
    view.live.snapshot = Some(Arc::new(local_snap.clone()));
    view.endpoints[0].live.snapshot = Some(Arc::new(local_snap));

    let h2_ws = |id: &str, label: &str, status: AgentStatus| sheprd_session::Workspace {
        ahead_behind: None,
        branch: Some(label.into()),
        cwd: format!("/src/ms-hub/{id}"),
        custom_label: true,
        id: id.into(),
        keeper: sheprd_session::Keeper::App,
        label: label.into(),
        status,
        tabs: Vec::new(),
        tokens: Vec::new(),
        worktree: Some(sheprd_session::Worktree {
            key: "/src/ms-hub/.git".into(),
            label: "ms-hub".into(),
            linked: true,
        }),
    };
    view.set_core_session_for_test(sheprd_session::Session {
        agents: Vec::new(),
        focused: None,
        workspaces: vec![
            h2_ws(
                "w-h2-1",
                "Would it make sense to add a setting...",
                AgentStatus::Idle,
            ),
            h2_ws(
                "w-h2-2",
                "Look at what orca is doing about...",
                AgentStatus::Working,
            ),
            h2_ws(
                "w-h2-3",
                "Sheprd in ~/code now includes a rail...",
                AgentStatus::Idle,
            ),
        ],
    });

    let mut remote = Endpoint::new(
        "ssh:herdr-2".into(),
        "herdr-2".into(),
        ConnectTarget::Ssh {
            target: "dev@herdr-2.invalid".into(),
            session: "default".into(),
        },
        true,
    );
    remote.live.status = ConnectionStatus::Connected;
    let mut remote_snap = sidebar::layout_tests::snapshot(4);
    remote_snap.agents.clear();
    remote_snap.focused_workspace_id = None;
    let remote_rows = [
        WorkspaceRow {
            id: "w-r-ms-hub",
            label: "ms-hub",
            branch: Some("main"),
            repo: Some(("/home/dev/ms-hub/.git", "ms-hub", false)),
            status: AgentStatus::Idle,
        },
        WorkspaceRow {
            id: "w-r-cal",
            label: "02 Calendar API",
            branch: Some("02 Calendar API"),
            repo: Some(("/home/dev/ms-hub/.git", "ms-hub", true)),
            status: AgentStatus::Working,
        },
        WorkspaceRow {
            id: "w-r-sheprd",
            label: "feat-compact-merged",
            branch: Some("feat-compact-merged"),
            repo: Some(("/home/dev/sheprd/.git", "sheprd", true)),
            status: AgentStatus::Blocked,
        },
        WorkspaceRow {
            id: "w-r-solo",
            label: "remote-notes",
            branch: None,
            repo: None,
            status: AgentStatus::Idle,
        },
    ];
    for (ws, row) in remote_snap.workspaces.iter_mut().zip(remote_rows) {
        configure_ws(ws, row);
    }
    remote.live.snapshot = Some(Arc::new(remote_snap));
    view.endpoints.push(remote);
}

pub(super) async fn run(handle: WindowHandle<SheprdWindow>, cx: &mut AsyncApp) -> Result<()> {
    let modes = [
        (crate::config::MergeHosts::Merged, "compact-merged"),
        (
            crate::config::MergeHosts::HideHost,
            "compact-merged-hide-host",
        ),
    ];
    for (mode, prefix) in modes {
        for (theme, label) in [("Catppuccin Latte", "light"), ("Catppuccin Mocha", "dark")] {
            handle.update(cx, |view, window, cx| -> Result<()> {
                view.config.theme = theme.into();
                view.theme = view.config.theme(label == "light")?;
                seed_merged(view, mode);
                window.resize(size(px(900.), px(620.)));
                cx.notify();
                Ok(())
            })??;
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            AnyWindowHandle::from(handle).update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
            })?;
            #[cfg(feature = "mockup")]
            if let Some(dir) = std::env::var_os("HERDR_TEST_MERGED_HOSTS_CAPTURE") {
                let path = std::path::PathBuf::from(dir).join(format!("{prefix}-{label}.png"));
                if !path.is_absolute() {
                    bail!("capture destination must be absolute");
                }
                let image = AnyWindowHandle::from(handle)
                    .update(cx, |_, window, _| window.render_to_image())??;
                cx.background_executor()
                    .spawn(async move {
                        if let Some(parent) = path.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        image
                            .save(&path)
                            .context("save native merged hosts capture")
                    })
                    .await?;
            }
        }
    }
    Ok(())
}
