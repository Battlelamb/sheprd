//! Native Overview captures with synthetic hosts, agents, excerpts, and load
//! samples; never reads a person's real sessions or daemons.

use super::{excerpt::Excerpt, filter::GroupBy, selection::Pick};
use crate::{
    SheprdWindow,
    endpoint::Endpoint,
    sidebar::ActivityPanel,
    state::ConnectionStatus,
    system_load::{Disk, Memory, Sample},
    usage::Host,
};
use anyhow::{Context as _, Result, ensure};
use gpui::{AnyWindowHandle, AsyncApp, WindowHandle, px, size};
use sheprd_client::{
    ConnectTarget,
    protocol::{
        AgentStatus, ClientShellAgent, ClientShellSnapshot, ClientShellWorkspace,
        ClientShellWorktree,
    },
};
use std::{path::PathBuf, sync::Arc, time::Duration};

pub(crate) fn start(handle: WindowHandle<SheprdWindow>, cx: &mut gpui::App) {
    cx.spawn(async move |cx| match run(handle, cx).await {
        Ok(()) => {
            eprintln!("OVERVIEW native PASS");
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("OVERVIEW native FAIL: {error:#}");
            std::process::exit(1);
        }
    })
    .detach();
}

async fn run(handle: WindowHandle<SheprdWindow>, cx: &mut AsyncApp) -> Result<()> {
    // i18n: data
    for (theme, label) in [("Catppuccin Mocha", "dark"), ("Catppuccin Latte", "light")] {
        handle.update(cx, |view, window, cx| -> Result<()> {
            view.config.theme = theme.into();
            view.theme = view.config.theme(label == "light")?;
            view.config.sidebar_style.activity_bar = true;
            seed_overview(view, cx);
            view.show_activity_panel(ActivityPanel::Overview, window, cx);
            view.poll_overview(cx);
            // Seed excerpts after poll_overview so the blocked inline prompt
            // and bottom Peek Drawer show realistic terminal output.
            seed_excerpts(view, cx);
            window.resize(size(px(1280.), px(800.)));
            cx.notify();
            Ok(())
        })??;
        capture(handle, label, cx).await?;
    }

    // A native chat's question, answered from its row or the drawer.
    for (theme, label) in [
        ("Catppuccin Mocha", "answers-dark"),  // i18n: data
        ("Catppuccin Latte", "answers-light"), // i18n: data
        ("Catppuccin Mocha", "sending-dark"),  // i18n: data
        ("Catppuccin Latte", "sending-light"), // i18n: data
    ] {
        handle.update(cx, |view, _, cx| -> Result<()> {
            view.config.theme = theme.into();
            view.theme = view.config.theme(label.ends_with("light"))?;
            view.overview.answers = super::answers::Answers::sample("local", "p1");
            if label.starts_with("sending") {
                view.overview.answers.hold_sample(cx);
            }
            cx.notify();
            Ok(())
        })??;
        capture(handle, label, cx).await?;
    }
    handle.update(cx, |view, _, _| view.overview.answers = Default::default())?;

    // Group by Repo + Host detail popover open on stressed host (dark).
    handle.update(cx, |view, window, cx| -> Result<()> {
        view.config.theme = "Catppuccin Mocha".into(); // i18n: data
        view.theme = view.config.theme(false)?;
        view.overview.group_by = GroupBy::Repo;
        view.overview.host_popover = Some("ssh:m4-pro-2".into());
        view.close_overview_inspector(cx);
        window.resize(size(px(1280.), px(800.)));
        cx.notify();
        Ok(())
    })??;
    capture(handle, "host-popover", cx).await?;

    // Narrow 760x700 window with bottom Peek Drawer open (dark).
    handle.update(cx, |view, window, cx| -> Result<()> {
        view.overview.group_by = GroupBy::Status;
        view.overview.host_popover = None;
        let first = view.overview_rows(cx).into_iter().next();
        if let Some(row) = first {
            view.inspect_overview_row(&row, cx);
        }
        seed_excerpts(view, cx);
        window.resize(size(px(760.), px(700.)));
        cx.notify();
        Ok(())
    })??;
    capture(handle, "narrow", cx).await?;

    Ok(())
}

async fn capture(handle: WindowHandle<SheprdWindow>, label: &str, cx: &mut AsyncApp) -> Result<()> {
    cx.background_executor()
        .timer(Duration::from_millis(250))
        .await;
    AnyWindowHandle::from(handle).update(cx, |root, window, cx| -> Result<()> {
        let view = root
            .downcast::<SheprdWindow>()
            .map_err(|_| anyhow::anyhow!("unexpected root"))?;
        ensure!(view.read(cx).activity_section() == Some(ActivityPanel::Overview));
        window.draw(cx).clear(cx);
        window.refresh();
        Ok(())
    })??;
    cx.background_executor()
        .timer(Duration::from_millis(250))
        .await;
    #[cfg(feature = "mockup")]
    if let Some(path) = std::env::var_os("HERDR_TEST_OVERVIEW_CAPTURE") {
        let path = PathBuf::from(path).with_extension(format!("{label}.png"));
        ensure!(path.is_absolute(), "capture destination must be absolute");
        let image =
            AnyWindowHandle::from(handle).update(cx, |_, window, _| window.render_to_image())??;
        cx.background_executor()
            .spawn(async move {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                image
                    .save(&path)
                    .with_context(|| format!("save native Overview capture {}", path.display()))
            })
            .await?;
    }
    #[cfg(not(feature = "mockup"))]
    let _ = label;
    Ok(())
}

fn seed_overview(view: &mut SheprdWindow, cx: &mut gpui::Context<SheprdWindow>) {
    view.endpoints.truncate(1);
    view.endpoints[0].id = "local".into();
    view.endpoints[0].label = "Local".into(); // i18n: data
    view.endpoints[0].connection.target = ConnectTarget::Local;
    view.endpoints[0].enabled = true;

    let local_snap = make_snapshot(
        "boot-local",
        vec![
            ws(
                "w1",
                "sheprd",
                "/Users/dev/wt/worktree-green-river-41a2", // i18n: data
                "feat/allowlist-agents",
                true,
                Some((3, 0)),
                AgentStatus::Blocked,
            ),
            ws(
                "w2",
                "sheprd",
                "/Users/dev/wt/worktree-quiet-pine-0c1e", // i18n: data
                "fix/relay-connect-race",
                true,
                Some((2, 0)),
                AgentStatus::Done,
            ),
            ws(
                "w3",
                "sheprd",
                "/Users/dev/code/sheprd", // i18n: data
                "feat/shared-main-checkout",
                false,
                Some((1, 0)),
                AgentStatus::Working,
            ),
            ws(
                "w4",
                "notes",
                "/Users/dev/notes", // i18n: data
                "main",
                false,
                None,
                AgentStatus::Idle,
            ),
        ],
        vec![
            agent(
                "p1",
                "w1",
                "pi",
                "Allowlist agents per workspace", // i18n: data
                "Waiting for permission to push branch", // i18n: data
                AgentStatus::Blocked,
            ),
            prompted(
                agent(
                    "p2",
                    "w2",
                    "claude",
                    "Fix relay reconnect race on wake", // i18n: data
                    "Tests pass (38/38); ready for review", // i18n: data
                    AgentStatus::Done,
                ),
                "Commit, push and open a PR if not done yet", // i18n: data
            ),
            agent(
                "p3",
                "w3",
                "pi",
                "Unlinked spaces nest under main checkout", // i18n: data
                "cargo test -p sheprd-gpui shared_checkout", // i18n: data
                AgentStatus::Working,
            ),
            agent(
                "p4",
                "w4",
                "pi",
                "Which repos have stale branches?", // i18n: data
                "Idle at prompt",                   // i18n: data
                AgentStatus::Idle,
            ),
        ],
    );
    view.live.snapshot = Some(Arc::new(local_snap));
    view.live.status = ConnectionStatus::Connected;

    let mut pro1 = Endpoint::new(
        "ssh:m4-pro-1".into(),
        "m4-pro-1".into(),
        ConnectTarget::Ssh {
            target: "dev@m4-pro-1.local".into(),
            session: "default".into(),
        },
        true,
    );
    pro1.live.status = ConnectionStatus::Connected;
    pro1.live.snapshot = Some(Arc::new(make_snapshot(
        "boot-pro1",
        vec![
            ws(
                "w10",
                "ms-hub",
                "/Users/dev/wt/worktree-port-finish-assistant", // i18n: data
                "port/model-failure-recovery",
                true,
                Some((5, 1)),
                AgentStatus::Done,
            ),
            ws(
                "w11",
                "sheprd",
                "/Users/dev/wt/worktree-calm-forest-d1a0", // i18n: data
                "feat/tool-card",
                true,
                None,
                AgentStatus::Working,
            ),
        ],
        vec![
            agent(
                "p10",
                "w10",
                "opencode",
                "Port finish assistant for MS-HUB tasks", // i18n: data
                "Done — 1 lint check failed on CI",       // i18n: data
                AgentStatus::Done,
            ),
            prompted(
                agent(
                    "p11",
                    "w11",
                    "claude",
                    "Improved tool card collapse animation", // i18n: data
                    "Fixing clippy: needless borrow in tool_card.rs", // i18n: data
                    AgentStatus::Working,
                ),
                "Monitor CI and fix any failures", // i18n: data
            ),
        ],
    )));

    let mut pro2 = Endpoint::new(
        "ssh:m4-pro-2".into(),
        "m4-pro-2".into(),
        ConnectTarget::Ssh {
            target: "dev@m4-pro-2.local".into(),
            session: "default".into(),
        },
        true,
    );
    pro2.live.status = ConnectionStatus::Connected;
    pro2.live.snapshot = Some(Arc::new(make_snapshot(
        "boot-pro2",
        vec![
            ws(
                "w20",
                "ms-hub",
                "/Users/dev/wt/worktree-parity-news", // i18n: data
                "port/sharepoint-project-news",
                true,
                None,
                AgentStatus::Working,
            ),
            ws(
                "w21",
                "moonframe",
                "/Users/dev/code/moonframe", // i18n: data
                "release/commonplace",
                false,
                None,
                AgentStatus::Working,
            ),
        ],
        vec![
            agent(
                "p20",
                "w20",
                "opencode",
                "Parity: SharePoint news feed", // i18n: data
                "Mapping SharePoint news API onto feed model", // i18n: data
                AgentStatus::Working,
            ),
            agent(
                "p21",
                "w21",
                "codex",
                "Release commonplace 0.9.0", // i18n: data
                "git cliff --tag v0.9.0 && cargo publish --dry-run", // i18n: data
                AgentStatus::Working,
            ),
        ],
    )));

    let mut studio = Endpoint::new(
        "ssh:studio".into(),
        "studio".into(),
        ConnectTarget::Ssh {
            target: "dev@studio.local".into(),
            session: "default".into(),
        },
        true,
    );
    studio.live.status = ConnectionStatus::Connecting;

    view.endpoints.extend([pro1, pro2, studio]);

    view.system_load.record(
        Host::Local,
        Sample {
            cpu: Some(22.),
            memory: Some(Memory {
                used: 22 << 30,
                total: 32 << 30,
            }),
            disk: Some(Disk {
                available: 184 << 30,
                total: 512 << 30,
            }),
            ..Sample::default()
        },
    );
    view.system_load.record(
        Host::Ssh("dev@m4-pro-1.local".into()),
        Sample {
            cpu: Some(41.),
            memory: Some(Memory {
                used: 26 << 30,
                total: 48 << 30,
            }),
            disk: Some(Disk {
                available: 412 << 30,
                total: 1000 << 30,
            }),
            ..Sample::default()
        },
    );
    view.system_load.record(
        Host::Ssh("dev@m4-pro-2.local".into()),
        Sample {
            cpu: Some(88.),
            memory: Some(Memory {
                used: 38 << 30,
                total: 48 << 30,
            }),
            disk: Some(Disk {
                available: 62 << 30,
                total: 512 << 30,
            }),
            ..Sample::default()
        },
    );
    view.overview.group_by = GroupBy::Status;
    view.overview.host_popover = None;
    view.overview.host_filter = None;
    cx.notify();
}

fn seed_excerpts(view: &mut SheprdWindow, cx: &mut gpui::Context<SheprdWindow>) {
    view.overview.excerpts = vec![Excerpt {
        endpoint: "local".into(),
        pane: "p1".into(),
        lines: vec![
            "test result: ok. 214 passed; 0 failed".into(), // i18n: data
            "Allow bash: git push --force-with-lease origin feat/allowlist-agents? [y/n]".into(), // i18n: data
        ],
    }];
    let first = view.overview_rows(cx).into_iter().next();
    if let Some(row) = first {
        view.overview.inspected = Some(Pick::Pane {
            endpoint: "local".into(),
            pane: "p1".into(),
        });
        view.inspect_overview_row(&row, cx);
    }
}

fn make_snapshot(
    boot: &str,
    workspaces: Vec<ClientShellWorkspace>,
    agents: Vec<ClientShellAgent>,
) -> ClientShellSnapshot {
    ClientShellSnapshot {
        boot_id: boot.into(),
        revision: 1,
        config_diagnostic: None,
        product_announcement: None,
        update_available: None,
        update_install_command: String::new(),
        server_keybindings_toml: None,
        latest_release_notes_available: false,
        integration_updates_available: false,
        worktree_directory: String::new(),
        release_notes: None,
        focused_workspace_id: workspaces.first().map(|w| w.workspace_id.clone()),
        focused_tab_id: None,
        focused_pane_id: None,
        tab_bar_right: Vec::new(),
        tab_bar_right_separator: String::new(),
        agent_view_label: None,
        agent_order: Vec::new(),
        workspaces,
        tabs: Vec::new(),
        panes: Vec::new(),
        agents,
        commands: Vec::new(),
    }
}

fn ws(
    id: &str,
    repo: &str,
    cwd: &str,
    branch: &str,
    linked: bool,
    ahead_behind: Option<(usize, usize)>,
    status: AgentStatus,
) -> ClientShellWorkspace {
    ClientShellWorkspace {
        workspace_id: id.into(),
        active_tab_id: format!("t-{id}"),
        new_workspace_cwd: cwd.into(),
        number: 1,
        label: repo.into(),
        custom_label: false,
        branch: Some(branch.into()),
        git_ahead_behind: ahead_behind,
        tokens: Vec::new(),
        worktree: Some(ClientShellWorktree {
            key: format!("repo:{repo}"),
            label: repo.into(),
            is_linked_worktree: linked,
        }),
        focused: false,
        agent_status: status,
    }
}

/// `agent` with `prompt` as its terminal's title, as a coding agent shows
/// the latest prompt there while its integration keeps the task's title.
fn prompted(mut agent: ClientShellAgent, prompt: &str) -> ClientShellAgent {
    agent.terminal_title = Some(prompt.into());
    agent.terminal_title_stripped = Some(prompt.into());
    agent
}

fn agent(
    pane_id: &str,
    workspace_id: &str,
    kind: &str,
    title: &str,
    doing: &str,
    status: AgentStatus,
) -> ClientShellAgent {
    let status_key = match status {
        AgentStatus::Blocked => "blocked",
        AgentStatus::Working => "working",
        AgentStatus::Done => "done",
        AgentStatus::Idle | AgentStatus::Unknown => "idle",
    };
    ClientShellAgent {
        pane_id: pane_id.into(),
        workspace_id: workspace_id.into(),
        tab_id: format!("t-{workspace_id}"),
        name: Some(kind.into()),
        display_agent: Some(kind.into()),
        agent: Some(kind.into()),
        title: Some(title.into()),
        terminal_title: Some(title.into()),
        terminal_title_stripped: Some(title.into()),
        agent_status: status,
        state_change_seq: 1,
        state_labels: vec![(status_key.into(), doing.into())],
        tokens: Vec::new(),
        focused: false,
    }
}
