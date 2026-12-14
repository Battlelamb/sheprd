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

fn configure_ws(
    ws: &mut ClientShellWorkspace,
    id: &str,
    label: &str,
    branch: Option<&str>,
    repo: Option<(&str, &str, bool)>,
    status: AgentStatus,
) {
    ws.workspace_id = id.into();
    ws.label = label.into();
    ws.new_workspace_cwd = format!("/src/{label}");
    ws.branch = branch.map(Into::into);
    ws.agent_status = status;
    ws.worktree = None;
    if let Some((key, repo_label, linked)) = repo {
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
    let local_rows: [(
        &str,
        &str,
        Option<&str>,
        Option<(&str, &str, bool)>,
        AgentStatus,
    ); 8] = [
        (
            "w-trail",
            "trail-tuberose",
            Some("trail-tuberose"),
            None,
            AgentStatus::Idle,
        ),
        (
            "w-ms-hub",
            "ms-hub",
            Some("main"),
            Some(("/src/ms-hub/.git", "ms-hub", false)),
            AgentStatus::Working,
        ),
        (
            "w-write",
            "write tools",
            Some("write tools"),
            Some(("/src/ms-hub/.git", "ms-hub", true)),
            AgentStatus::Idle,
        ),
        (
            "w-pi",
            "pi durable",
            Some("pi durable"),
            Some(("/src/ms-hub/.git", "ms-hub", true)),
            AgentStatus::Idle,
        ),
        (
            "w-d1",
            "durable-1-interrupted",
            Some("durable-1-interrupted"),
            Some(("/src/ms-hub/.git", "ms-hub", true)),
            AgentStatus::Idle,
        ),
        (
            "w-d2",
            "durable-2-unsent",
            Some("durable-2-unsent"),
            Some(("/src/ms-hub/.git", "ms-hub", true)),
            AgentStatus::Working,
        ),
        (
            "w-d3",
            "durable-3-idempotent",
            Some("durable-3-idempotent"),
            Some(("/src/ms-hub/.git", "ms-hub", true)),
            AgentStatus::Idle,
        ),
        (
            "w-sheprd-main",
            "sheprd",
            Some("main"),
            Some(("/src/sheprd/.git", "sheprd", false)),
            AgentStatus::Idle,
        ),
    ];
    for (ws, (id, label, branch, repo, status)) in local_snap.workspaces.iter_mut().zip(local_rows)
    {
        configure_ws(ws, id, label, branch, repo, status);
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
    let remote_rows: [(
        &str,
        &str,
        Option<&str>,
        Option<(&str, &str, bool)>,
        AgentStatus,
    ); 4] = [
        (
            "w-r-ms-hub",
            "ms-hub",
            Some("main"),
            Some(("/home/dev/ms-hub/.git", "ms-hub", false)),
            AgentStatus::Idle,
        ),
        (
            "w-r-cal",
            "02 Calendar API",
            Some("02 Calendar API"),
            Some(("/home/dev/ms-hub/.git", "ms-hub", true)),
            AgentStatus::Working,
        ),
        (
            "w-r-sheprd",
            "feat-compact-merged",
            Some("feat-compact-merged"),
            Some(("/home/dev/sheprd/.git", "sheprd", true)),
            AgentStatus::Blocked,
        ),
        ("w-r-solo", "remote-notes", None, None, AgentStatus::Idle),
    ];
    for (ws, (id, label, branch, repo, status)) in
        remote_snap.workspaces.iter_mut().zip(remote_rows)
    {
        configure_ws(ws, id, label, branch, repo, status);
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
